// SPDX-License-Identifier: GPL-3.0-or-later
// The audio renderer's host output device (src/services/audren/Integration/HostAudioDevice.cpp): it scales each rendered frame by the
// renderer's volume and maps its channels to the device's before handing it to the host sink. No output device is opened.
#include <cstdint>
#include <memory>
#include <vector>

#include "../src/services/audren/Integration/HostAudioDevice.h"
#include "nxrt/audio_sink.h"
#include "test_framework.h"

NXTEST_GROUP(audren_host_device)

using namespace nxrt;

namespace {

// A sink that keeps every sample written to it, so the mapping and the gain can be checked sample by sample.
class CaptureSink final : public audio::AudioSink {
public:
    bool open(uint32_t, uint32_t ch) override {
        channels = ch;
        return true;
    }
    void close() override {}
    uint32_t write(const int16_t* pcm, uint32_t frames) override {
        pcm_out.insert(pcm_out.end(), pcm, pcm + static_cast<size_t>(frames) * channels);
        return frames;
    }
    uint32_t queued_frames() override { return 0; }
    const char* name() const override { return "capture"; }
    audio::SinkStats stats() override {
        audio::SinkStats s;
        s.underruns = reported_underruns;
        return s;
    }

    uint32_t channels = 2;
    uint64_t reported_underruns = 0;
    std::vector<int16_t> pcm_out;
};

CaptureSink* use_capture_sink() {
    auto s = std::make_shared<CaptureSink>();
    CaptureSink* raw = s.get();
    audio::set_sink(s);
    return raw;
}

}  // namespace

NXTEST(host_device_scales_frames_by_the_renderer_volume) {
    CaptureSink* sink = use_capture_sink();
    audren::HostAudioDevice dev(48000, 2);
    CHECK_EQ(dev.GetVolume(), 1.0f);

    // Unit volume is a copy: every sample reaches the sink unchanged, including the extremes of int16.
    const std::vector<int16_t> quiet = {1000, -1000, 32767, -32768, 0, 7};
    dev.AppendBuffer(audren::Span<const int16_t>(quiet), 2);
    REQUIRE(sink->pcm_out.size() == quiet.size());
    for (size_t i = 0; i < quiet.size(); i++) CHECK_EQ(sink->pcm_out[i], quiet[i]);

    // Half volume is a linear gain with saturation (PcmHelper::Saturate), so a fade the game applies is heard at the device.
    sink->pcm_out.clear();
    dev.SetVolume(0.5f);
    CHECK_EQ(dev.GetVolume(), 0.5f);
    const std::vector<int16_t> loud = {1000, -1000, 2000, -2000, 32767, -32768};
    dev.AppendBuffer(audren::Span<const int16_t>(loud), 2);
    REQUIRE(sink->pcm_out.size() == loud.size());
    CHECK_EQ(sink->pcm_out[0], 500);
    CHECK_EQ(sink->pcm_out[1], -500);
    CHECK_EQ(sink->pcm_out[2], 1000);
    CHECK_EQ(sink->pcm_out[3], -1000);
    CHECK_EQ(sink->pcm_out[4], 16383);     // 32767 * 0.5 truncated toward zero
    CHECK_EQ(sink->pcm_out[5], -16384);
}

NXTEST(host_device_exposes_the_sink_underrun_counter) {
    auto sink = std::make_shared<CaptureSink>();
    sink->reported_underruns = 7;
    audio::set_sink(sink);
    audren::HostAudioDevice dev(48000, 2);
    CHECK_EQ(dev.GetUnderrunCount(), 0ull);   // no sink opened yet
    const std::vector<int16_t> frame = {1, 2};
    dev.AppendBuffer(audren::Span<const int16_t>(frame), 2);
    CHECK_EQ(dev.GetUnderrunCount(), 7ull);
}

NXTEST(host_device_maps_six_channel_frames_to_the_device) {
    CaptureSink* sink = use_capture_sink();
    audren::HostAudioDevice dev(48000, 2);   // a stereo device: the renderer works in 5.1 (or stereo) and the device takes the first two

    // Two 6-channel frames: FRONT_LEFT, FRONT_RIGHT, FRONT_CENTER, LFE, BACK_LEFT, BACK_RIGHT.
    const std::vector<int16_t> frame = {100, 200, 300, 400, 500, 600, 110, 210, 310, 410, 510, 610};
    dev.AppendBuffer(audren::Span<const int16_t>(frame), 6);
    REQUIRE(sink->pcm_out.size() == 4);
    CHECK_EQ(sink->pcm_out[0], 100);
    CHECK_EQ(sink->pcm_out[1], 200);
    CHECK_EQ(sink->pcm_out[2], 110);
    CHECK_EQ(sink->pcm_out[3], 210);
    CHECK_EQ(sink->channels, 2u);
}
