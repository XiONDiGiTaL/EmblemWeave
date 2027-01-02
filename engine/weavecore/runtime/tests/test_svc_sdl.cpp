// SPDX-License-Identifier: GPL-3.0-or-later
// The SDL3 host sink (src/services/audio_sdl.cpp) and the service's fallback when no audio server is available. The
// svc_audio_sdl CTest entry sets SDL_AUDIODRIVER=dummy so the no-server cases are deterministic; device cases skip when
// open() has no endpoint. The svc_audio_sdl_alsa_null entry forces SDL_AUDIODRIVER=alsa with tests/alsa-null.conf, whose
// default PCM is ALSA's null plugin, so the device queue, overfill and 6-channel cases run without a sound server.
#ifndef _WIN32

#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <memory>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/audio_sink.h"
#include "test_framework.h"

NXTEST_GROUP(svc_audio_sdl)

using namespace nxrt;

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr uint32_t kRate = 48000;
constexpr uint32_t kPieceFrames = kRate / 100;   // 10 ms

void fill_sine(std::vector<int16_t>& out, uint32_t frames, uint32_t channels, double& phase) {
    out.resize(static_cast<size_t>(frames) * channels);
    const double step = 2.0 * kPi * 440.0 / kRate;
    for (uint32_t i = 0; i < frames; i++) {
        const int16_t v = static_cast<int16_t>(std::sin(phase) * 0.05 * 32767.0);
        for (uint32_t c = 0; c < channels; c++) out[static_cast<size_t>(i) * channels + c] = v;
        phase += step;
    }
}

bool dummy_driver_forced() {
    const char* driver = std::getenv("SDL_AUDIODRIVER");
    return driver && std::string(driver) == "dummy";
}

}  // namespace

NXTEST(sdl_factory_returns_sink) {
    std::shared_ptr<audio::AudioSink> s = audio::make_sdl_sink();
    CHECK(s != nullptr);
    if (s) CHECK_EQ(std::string(s->name()), std::string("sdl"));
}

NXTEST(sdl_no_server_falls_back_to_null) {
    if (!dummy_driver_forced()) {
        nxtest::skip("set SDL_AUDIODRIVER=dummy to exercise the no-server path");
        return;
    }
    // Replace whatever an earlier test installed; sink() then chooses from the environment.
    audio::set_sink(nullptr);
    auto s = audio::sink();
    REQUIRE(s != nullptr);
    CHECK_EQ(std::string(s->name()), std::string("null"));
    CHECK_EQ(audio::list_output_devices().size(), 0u);
    CHECK(audio::default_output_id().empty());
    audio::stop_periodic_stats();
}

NXTEST(sdl_open_without_server_fails_cleanly) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    if (s->open(kRate, 2)) {
        nxtest::skip("an audio server is available");
        s->close();
        return;
    }
    CHECK_EQ(s->queued_frames(), 0u);
    CHECK_EQ(s->stats().sample_rate, 0u);
    s->close();   // double close, including after a failed open
    s->close();
    CHECK_EQ(s->queued_frames(), 0u);
}

NXTEST(sdl_rejects_bad_channel_count) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    CHECK(!s->open(kRate, 4));
    CHECK_EQ(s->write(nullptr, 0), 0u);
    s->close();
}

NXTEST(sdl_stereo_100ms_queues_and_accepts_all) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    if (!s->open(kRate, 2)) {
        nxtest::skip("no audio device");
        return;
    }
    double phase = 0.0;
    std::vector<int16_t> piece;
    uint32_t offered = 0, accepted = 0;
    for (int i = 0; i < 10; i++) {
        fill_sine(piece, kPieceFrames, 2, phase);
        accepted += s->write(piece.data(), kPieceFrames);
        offered += kPieceFrames;
    }
    CHECK_EQ(offered, 4800u);
    CHECK_EQ(accepted, offered);
    // A fast backend (ALSA's null plugin, for instance) may have already drained the queue; that is not a failure.
    CHECK(s->queued_frames() <= offered);
    const audio::SinkStats st = s->stats();
    CHECK_EQ(st.frames_written, 4800ull);
    CHECK_EQ(st.frames_accepted, 4800ull);
    s->close();
    CHECK_EQ(s->queued_frames(), 0u);
}

NXTEST(sdl_overfill_drops_and_does_not_crash) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    if (!s->open(kRate, 2)) {
        nxtest::skip("no audio device");
        return;
    }
    double phase = 0.0;
    std::vector<int16_t> piece;
    fill_sine(piece, kPieceFrames, 2, phase);
    uint64_t offered = 0, accepted = 0;
    // 2 s written with no waiting: the bounded stream queue must drop the rest.
    for (int i = 0; i < 200; i++) {
        accepted += s->write(piece.data(), kPieceFrames);
        offered += kPieceFrames;
    }
    CHECK(accepted > 0);
    if (accepted == offered) {
        // A backend that drains faster than this loop can fill 64 Ki frames never overflows. The drop path needs a
        // device that does not drain instantly; this is not a sink failure.
        nxtest::skip("the audio device drained every write (no overflow)");
        s->close();
        return;
    }
    CHECK(accepted < offered);
    CHECK_EQ(s->stats().frames_dropped, offered - accepted);
    s->close();
}

NXTEST(sdl_callback_counts_underrun_after_the_stream_runs_dry) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    if (!s->open(kRate, 2)) {
        nxtest::skip("no audio device");
        return;
    }
    double phase = 0.0;
    std::vector<int16_t> piece;
    fill_sine(piece, kPieceFrames, 2, phase);
    CHECK_EQ(s->write(piece.data(), kPieceFrames), kPieceFrames);   // 10 ms; the ALSA null backend drains it at once
    std::this_thread::sleep_for(std::chrono::milliseconds(150));
    const uint64_t first = s->stats().underruns;
    CHECK_MSG(first >= 1, "the SDL get callback did not report the empty stream");

    // A new write ends the dry stretch; after this one drains too, one more underrun is counted.
    fill_sine(piece, kPieceFrames, 2, phase);
    if (s->write(piece.data(), kPieceFrames) == kPieceFrames) {
        std::this_thread::sleep_for(std::chrono::milliseconds(150));
        CHECK_MSG(s->stats().underruns > first, "a second dry stretch was not counted");
    }
    s->close();
}

NXTEST(sdl_reopen_six_channels) {
    auto s = audio::make_sdl_sink();
    REQUIRE(s != nullptr);
    if (!s->open(kRate, 2)) {
        nxtest::skip("no audio device");
        return;
    }
    s->close();
    if (!s->open(kRate, 6)) {
        nxtest::skip("the device refused 5.1");
        return;
    }
    double phase = 0.0;
    std::vector<int16_t> piece;
    fill_sine(piece, kPieceFrames, 6, phase);
    CHECK_EQ(s->write(piece.data(), kPieceFrames), kPieceFrames);
    CHECK(s->queued_frames() <= kPieceFrames);   // a fast backend may already have drained it
    s->close();
}

#endif  // !_WIN32
