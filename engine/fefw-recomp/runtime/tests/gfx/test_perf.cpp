// SPDX-License-Identifier: GPL-3.0-or-later
// The adaptive performance controller: measurement, classification and the one
// live action it owns (the sampler mip-bias offset).
#include "test_framework.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

#include "nxrt/audio_sink.h"
#include "nxrt/config.h"
#include "nxrt/gfx_tuning.h"
#include "nxrt/perf.h"

NXTEST_GROUP(gfx_perf)

namespace {

namespace perf = nxrt::perf;

void policy(const char* mode = "automatic", bool adaptive_mip = false, const char* scene = "auto") {
    nxrt::config_clear();
    nxrt::config_set("perf", "enabled", "1");
    nxrt::config_set("perf", "mode", mode);
    nxrt::config_set("perf", "target_fps", "60");
    nxrt::config_set("perf", "stability", "1");
    nxrt::config_set("perf", "scene_profiles", "1");
    nxrt::config_set("perf", "scene_override", scene);
    nxrt::config_set("perf", "adaptive_mip", adaptive_mip ? "1" : "0");
    nxrt::config_set("perf", "max_mip_bias", "0.75");
    perf::test::reset();
    perf::reload();
}

void feed(int frames, double cpu_ms, double gpu_ms, int vram = 50, int backlog = 0, double upload_ms = 0.0, bool menu = false,
          double pacing_wait_ms = 0.0, double game_gpu_ms = 0.0, double present_gpu_ms = 0.0) {
    double upload_total = 0.0;
    for (int i = 0; i < frames; ++i) {
        perf::Sample s;
        s.cpu_ms = cpu_ms;
        s.gpu_ms = gpu_ms;
        s.game_gpu_ms = game_gpu_ms;
        s.present_gpu_ms = present_gpu_ms;
        s.pacing_wait_ms = pacing_wait_ms;
        s.vram_percent = vram;
        s.shader_backlog = backlog;
        s.menu_open = menu;
        upload_total += upload_ms;
        s.upload_total_ms = upload_total;
        perf::frame(s);
    }
}

}  // namespace

NXTEST(words_round_trip) {
    CHECK_EQ(std::string(perf::mode_name(perf::Mode::Aggressive)), std::string("Aggressive"));
    CHECK(perf::mode_from_word("manual") == perf::Mode::Manual);
    CHECK(perf::mode_from_word("CONSERVATIVE") == perf::Mode::Conservative);
    CHECK(perf::mode_from_word("nonsense") == perf::Mode::Automatic);
    CHECK(perf::scene_from_word("crowded") == perf::Scene::Crowded);
    CHECK(perf::scene_from_word("") == perf::Scene::Exploration);
}

NXTEST(percentiles_and_lows) {
    policy("manual");
    // 297 steady frames and three 50 ms hitches: P50 stays 16.67, P99 reaches
    // the hitches, and the 1% low is 20 fps.
    double upload = 0;
    for (int i = 0; i < 300; ++i) {
        perf::Sample s;
        s.cpu_ms = (i == 50 || i == 150 || i == 250) ? 50.0 : 1000.0 / 60.0;
        s.gpu_ms = 15.0;
        s.upload_total_ms = upload;
        perf::frame(s);
    }
    const perf::Status st = perf::status();
    CHECK(st.loaded);
    CHECK_MSG(std::fabs(st.p50_ms - 1000.0 / 60.0) < 0.05, "P50 must be the steady frame time");
    CHECK_MSG(st.p99_ms > 40.0, "P99 must see the hitches");
    CHECK_MSG(std::fabs(st.low1_fps - 20.0) < 0.1, "the 1% low must be about 20 fps");
    CHECK_MSG(st.low01_fps > 0.0 && st.low01_fps <= 20.0, "0.1% low must not exceed the 1% low");
    CHECK(st.spikes >= 3);
    CHECK_EQ(st.frame_history_count, perf::kFrameHistory);
    CHECK_MSG(std::fabs(st.frame_history_ms[perf::kFrameHistory - 1] - 1000.0 / 60.0) < 0.05, "the history ends with the newest frame");
    float worst_history = 0;
    for (int i = 0; i < st.frame_history_count; ++i) worst_history = std::max(worst_history, st.frame_history_ms[i]);
    CHECK_MSG(worst_history > 40.0, "the history keeps the recent hitch, in presentation order");
}

NXTEST(classifies_gpu_cpu_vram_shader_streaming) {
    policy("manual");
    feed(120, 16.0, 25.0);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Gpu);

    policy("manual");
    feed(120, 26.0, 8.0);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Cpu);

    policy("manual");
    feed(120, 16.0, 18.0, 95);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Vram);

    policy("manual");
    feed(120, 16.0, 18.0, 50, 24);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Shader);

    policy("manual");
    feed(120, 16.0, 18.0, 50, 0, 6.0);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Streaming);
}

NXTEST(pacing_wait_is_not_cpu_time) {
    policy("manual");
    // A 60 fps limiter waiting 8 ms of a 16.67 ms frame leaves under 9 ms of CPU work: not a CPU bottleneck.
    feed(120, 16.6667, 4.0, 50, 0, 0.0, false, 8.0);
    perf::Status st = perf::status();
    CHECK_MSG(std::fabs(st.cpu_ms - 8.6667) < 0.2, "CPU time must subtract the pacing wait");
    CHECK_MSG(std::fabs(st.pacing_wait_ms - 8.0) < 0.01, "the snapshot must report the pacing wait");
    CHECK_MSG(st.bottleneck != perf::Bottleneck::Cpu, "a limiter wait must not classify as CPU-bound");
    CHECK_MSG(std::fabs(st.p50_ms - 16.6667) < 0.05, "frame-interval percentiles stay wall time");

    policy("manual");
    // Overrun: 25 ms wall with 5 ms of limiter wait still leaves 20 ms of CPU work, over budget.
    feed(120, 25.0, 4.0, 50, 0, 0.0, false, 5.0);
    st = perf::status();
    CHECK_MSG(std::fabs(st.cpu_ms - 20.0) < 0.05, "CPU time after a partial limiter wait");
    CHECK(st.bottleneck == perf::Bottleneck::Cpu);
}

NXTEST(total_gpu_time_combines_game_and_present) {
    policy("manual");
    // Overlay-style sample: game submissions dominate the frame while the present pass is tiny.
    feed(120, 16.6667, 0.0, 50, 0, 0.0, false, 0.0, 25.0, 0.03);
    perf::Status st = perf::status();
    CHECK_MSG(std::fabs(st.gpu_ms - 25.03) < 0.05, "GPU time must include game submissions and the present pass");
    CHECK_MSG(std::fabs(st.game_gpu_ms - 25.0) < 0.01, "game GPU breakdown");
    CHECK_MSG(std::fabs(st.present_gpu_ms - 0.03) < 0.005, "present pass GPU breakdown");
    CHECK(st.bottleneck == perf::Bottleneck::Gpu);

    policy("manual");
    // Same total with an explicit gpu_ms (callers that do not provide the breakdown).
    feed(120, 16.6667, 25.0);
    CHECK(perf::status().bottleneck == perf::Bottleneck::Gpu);
}

NXTEST(scene_profiles_and_override) {
    policy("manual", false, "combat");
    feed(120, 16.0, 18.0);
    CHECK(perf::status().scene == perf::Scene::Combat);
    CHECK_MSG(perf::status().scene_manual, "an explicit override must be reported as manual");

    policy("manual", false, "auto");
    feed(120, 30.0, 12.0);
    CHECK(perf::status().scene == perf::Scene::Crowded);
}

NXTEST(adaptive_mip_rises_under_gpu_pressure_and_is_released) {
    policy("aggressive", true);
    feed(180, 16.0, 28.0);
    const perf::Status hot = perf::status();
    CHECK_MSG(hot.mip_bias > 0.1f, "sustained GPU pressure must move the mip offset");
    CHECK_MSG(hot.adjustments > 0, "the controller must report that it acted");
    CHECK_MSG(std::fabs(nxrt::gfx::tuning().lod_bias_auto.load()) - hot.mip_bias < 0.001f, "the sampler must receive the offset");

    // A long cool window brings the offset back to zero: the 5 s classification ring must decay, then
    // release_hold_ms passes, then the offset falls one 0.10 step per adjust_interval_ms. The user's own
    // lod_bias is never touched; only the controller-owned offset moves.
    feed(720, 16.0, 8.0);
    CHECK_MSG(std::fabs(perf::status().mip_bias) < 0.01f, "the offset must return to zero once pressure ends");
    CHECK_MSG(std::fabs(nxrt::gfx::tuning().lod_bias_auto.load()) < 0.01f, "the sampler offset must be released");
}

// The controller's hysteresis is wall-time based: a raise waits adjust_interval_ms of pressure, and the mip
// bias only starts to come back after release_hold_ms without pressure, one step per interval.
NXTEST(adjust_interval_and_release_hold_use_wall_time) {
    policy("aggressive", true);
    nxrt::config_set("perf", "adjust_interval_ms", "1000");
    nxrt::config_set("perf", "release_hold_ms", "3000");
    perf::test::reset();
    perf::reload();

    feed(220, 16.0, 28.0);   // about 3.5 s of GPU pressure: one 0.05 step per second
    const float hot = perf::status().mip_bias;
    CHECK_MSG(hot >= 0.10f && hot <= 0.25f, "about three one-second steps of 0.05 under sustained pressure");

    // The classification ring lags the workload: feed 3.2 s of cool frames so the pressure flag has cleared,
    // then record where the offset settled (it keeps the accumulated calm window from there).
    feed(200, 16.0, 8.0);
    const float peak = perf::status().mip_bias;
    CHECK_MSG(peak >= hot - 0.001f, "the offset must not come down while pressure is still classified");

    // 2.4 s of calm: under the 3 s hold, the offset must not move yet.
    feed(150, 16.0, 8.0);
    CHECK_MSG(std::fabs(perf::status().mip_bias - peak) < 0.001f, "an easing window shorter than release_hold_ms must hold");

    // Another 1.5 s: the hold has passed, so the offset comes down.
    feed(95, 16.0, 8.0);
    CHECK_MSG(perf::status().mip_bias < peak - 0.02f, "the offset must be released after the hold");

    // A short pressure pulse shorter than the interval must not move the offset at all once it is zero.
    policy("aggressive", true);
    feed(20, 16.0, 28.0);
    feed(5, 16.0, 28.0);
    CHECK_MSG(std::fabs(perf::status().mip_bias) < 0.001f, "a pressure pulse shorter than adjust_interval_ms must not act");
}

NXTEST(status_reports_displayed_fps_and_vram_bytes) {
    policy("manual");
    double upload = 0.0;
    for (int i = 0; i < 60; ++i) {
        perf::Sample s;
        s.cpu_ms = 1000.0 / 60.0;
        s.gpu_ms = 4.0;
        s.vram_percent = 25;
        s.vram_used_bytes = 2ull * 1024 * 1024 * 1024;
        s.vram_budget_bytes = 8ull * 1024 * 1024 * 1024;
        s.frame_gen_ratio = 2.0f;
        upload += 0.1;
        s.upload_total_ms = upload;
        perf::frame(s);
    }
    perf::Status st = perf::status();
    CHECK_MSG(std::fabs(st.avg_fps - 60.0) < 0.1, "avg_fps stays the native rendered rate");
    CHECK_MSG(std::fabs(st.displayed_fps - 120.0) < 0.2, "displayed_fps includes generated frames");
    CHECK_MSG(std::fabs(st.frame_gen_ratio - 2.0f) < 0.001f, "frame_gen_ratio is displayed / rendered");
    CHECK_MSG(std::fabs(st.vram_used_mb - 2048.0) < 0.01, "vram_used_mb from bytes");
    CHECK_MSG(std::fabs(st.vram_budget_mb - 8192.0) < 0.01, "vram_budget_mb from bytes");

    // Without frame generation the ratio is 0 (or 1) and displayed equals rendered.
    policy("manual");
    for (int i = 0; i < 60; ++i) {
        perf::Sample s;
        s.cpu_ms = 1000.0 / 60.0;
        s.gpu_ms = 4.0;
        s.frame_gen_ratio = 0.0f;
        upload += 0.1;
        s.upload_total_ms = upload;
        perf::frame(s);
    }
    st = perf::status();
    CHECK_MSG(std::fabs(st.displayed_fps - st.avg_fps) < 0.001, "displayed equals rendered when frame generation is off");
    CHECK_MSG(st.vram_used_mb == 0.0 && st.vram_budget_mb == 0.0, "unknown VRAM telemetry stays zero");
}

NXTEST(manual_mode_and_menu_never_act) {
    policy("manual", true);
    feed(180, 16.0, 28.0);
    CHECK_MSG(std::fabs(perf::status().mip_bias) < 0.001f, "Manual mode must not act");

    policy("aggressive", true);
    feed(180, 16.0, 28.0, 50, 0, 0.0, true);
    CHECK_MSG(std::fabs(perf::status().mip_bias) < 0.001f, "an open menu must pause adaptive changes");
    CHECK(perf::status().scene == perf::Scene::Menu);
}

NXTEST(status_json_carries_audio_telemetry) {
    const std::filesystem::path dir = std::filesystem::temp_directory_path() /
        ("ew-perf-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    std::filesystem::create_directories(dir);
    const std::filesystem::path ini = dir / "fefw.ini";
    nxrt::config_load_file(ini.string().c_str());
    policy("manual");

    auto paced = nxrt::audio::make_paced_sink();
    nxrt::audio::set_sink(paced);
    REQUIRE(paced->open(48000, 2));
    std::vector<int16_t> pcm(2400 * 2, 0);   // 50 ms queued
    CHECK_EQ(paced->write(pcm.data(), 2400), 2400u);
    nxrt::audio::reset_dsp_frames();
    nxrt::audio::note_dsp_frame(25'500'000);
    nxrt::audio::note_dsp_frame(2'000'000);

    perf::Sample sample;
    sample.cpu_ms = 16.0;
    sample.gpu_ms = 8.0;
    sample.vram_percent = 50;
    perf::frame(sample);

    std::ifstream f(dir / "perf_status.json");
    REQUIRE(f.good());
    const std::string json((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    CHECK_MSG(json.find("\"audio_sink\":\"paced\"") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"audio_sample_rate\":48000") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"audio_underruns\":0") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"audio_queue_ms\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"audio_slow_dsp_frames\":1") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"audio_longest_dsp_ms\":25.5") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"pacing_wait_ms\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"game_gpu_ms\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"present_gpu_ms\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"vram_used_mb\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"vram_budget_mb\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"displayed_fps\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"frame_gen_ratio\":") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"adjust_interval_ms\":500") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\"release_hold_ms\":2000") != std::string::npos, json.c_str());
    // avg_fps is rendered FPS and must be emitted once (displayed_fps is the generated-inclusive value).
    CHECK_EQ(json.find("\"avg_fps\":"), json.rfind("\"avg_fps\":"));

    // The shutdown flush writes immediately: a slow DSP frame in the final second before exit must reach the snapshot.
    nxrt::audio::note_dsp_frame(31'000'000);
    perf::flush_status();
    std::ifstream flush_f(dir / "perf_status.json");
    REQUIRE(flush_f.good());
    const std::string flushed((std::istreambuf_iterator<char>(flush_f)), std::istreambuf_iterator<char>());
    CHECK_MSG(flushed.find("\"audio_slow_dsp_frames\":2") != std::string::npos, flushed.c_str());
    CHECK_MSG(flushed.find("\"audio_longest_dsp_ms\":31") != std::string::npos, flushed.c_str());

    nxrt::audio::reset_dsp_frames();
    nxrt::audio::set_sink(std::make_shared<nxrt::audio::NullSink>());
    nxrt::config_load_file("");
    std::error_code ec;
    std::filesystem::remove_all(dir, ec);
}

namespace {
class QuotedNameSink final : public nxrt::audio::AudioSink {
public:
    bool open(uint32_t, uint32_t) override { return true; }
    void close() override {}
    uint32_t write(const int16_t*, uint32_t frames) override { return frames; }
    uint32_t queued_frames() override { return 0; }
    const char* name() const override { return "speaker \"left\"\\path\nnext"; }
};
}  // namespace

NXTEST(status_json_escapes_sink_text_and_replaces_snapshot) {
    const std::filesystem::path dir = std::filesystem::temp_directory_path() /
        ("ew-perf-escape-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    std::filesystem::create_directories(dir);
    const std::filesystem::path ini = dir / "fefw.ini";
    nxrt::config_load_file(ini.string().c_str());
    policy("manual");

    auto sink = std::make_shared<QuotedNameSink>();
    nxrt::audio::set_sink(sink);
    REQUIRE(sink->open(48000, 2));
    perf::Sample sample;
    sample.cpu_ms = 16.0;
    sample.gpu_ms = 8.0;
    sample.vram_percent = 50;
    perf::frame(sample);
    perf::flush_status();   // replaces the file written by frame()

    std::ifstream f(dir / "perf_status.json");
    REQUIRE(f.good());
    const std::string json((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    CHECK_MSG(json.find("\"audio_sink\":\"speaker \\\"left\\\"\\\\path\\nnext\"") != std::string::npos, json.c_str());
    CHECK_MSG(json.find("\\nnext\"") != std::string::npos, "newline in the sink name must be escaped, not raw");
    CHECK_MSG(!std::filesystem::exists(dir / "perf_status.json.tmp"), "temporary snapshot must be renamed away");

    nxrt::audio::set_sink(std::make_shared<nxrt::audio::NullSink>());
    nxrt::config_load_file("");
    std::error_code ec;
    std::filesystem::remove_all(dir, ec);
}
