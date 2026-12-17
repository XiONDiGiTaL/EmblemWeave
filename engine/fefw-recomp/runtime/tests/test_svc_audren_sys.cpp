// SPDX-License-Identifier: GPL-3.0-or-later
// AudioRenderSystem / AudioRendererManager / AudioProcessor / HostAudioDevice (S3c, top of the audio renderer).
//
// Every expected value below is derived by hand from the C# sources under refs/ryubing/src/Ryujinx.Audio/Renderer (Server/AudioRenderSystem.cs,
// Server/AudioRendererManager.cs, Dsp/AudioProcessor.cs, Dsp/Command/DeviceSinkCommand.cs, Dsp/DataSourceHelper.cs, Common/WorkBufferAllocator.cs,
// Common/NodeStates.cs, Common/EdgeMatrix.cs, Server/Splitter/SplitterContext.cs, Server/Mix/MixInfo.cs, Server/Voice/VoiceInfo.cs,
// Parameter sizes from audren_types.h). The derivations are in the comments. No expected value is copied from running the port.
//
// Element sizes used by the work buffer arithmetic (C# Unsafe.SizeOf<T>, explicit StructLayout sizes):
//   float 4, int 4, MixInfo 0x940 (MixInfo.cs Size = 0x940), MemoryPoolInfo 0x20 (MemoryPoolInfo.cs Size = 0x20),
//   SplitterState 0x20 (SplitterState.cs Size = 0x20), SplitterDestinationVersion1 0xE0 (SplitterDestinationVersion1.cs Size = 0xE0),
//   BiquadFilterState 0x20. Alignments: MixInfo 0x10, MemoryPoolInfo 0x10, SplitterState 0x10, SplitterDestinationVersion1 0x10, VoiceState 0x10.
//   Not restated: VoiceInfo and VoiceChannelResource (0xD0). The two work buffer configurations below have no voices, so these never enter
//   the hand sums. Voices are covered by the session test, where a too small work buffer would make OpenAudioRenderer fail.
//
// Constants (C# Constants.cs): VoiceChannelCountMax 6, VoiceWaveBufferCount 4, TargetSampleCount 240, BufferAlignment 0x40,
// WorkBufferAlignment 0x1000, TargetSampleRate 48000, AudioRendererSessionCountMax 2.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <ctime>
#include <functional>
#include <future>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

#include "../src/services/audren/Server/AudioRendererManager.h"
#include "../src/services/audren/Integration/HostAudioDevice.h"
#include "../src/services/audren/audren_types.h"
#include "nxrt/audio_sink.h"
#include "test_framework.h"

NXTEST_GROUP(svc_audren_sys)

namespace {

using namespace nxrt::audren;

// REV1: BaseRevisionMagic + Revision1 = 'R' 'E' 'V' '0'+1 = 0x31564552. REV2 = 0x32564552. REV10 = 0x3A564552.
const int32_t kRevision1 = BehaviourInfo::BaseRevisionMagic + BehaviourInfo::Revision1;
const int32_t kRevision2 = BehaviourInfo::BaseRevisionMagic + BehaviourInfo::Revision2;
const int32_t kRevision10 = BehaviourInfo::BaseRevisionMagic + BehaviourInfo::Revision10;

// Guest memory (host memory here). Page aligned, because PoolMapper requires 0x1000-aligned cpu addresses for memory pools.
alignas(0x1000) uint8_t gGuest[0x3000];

uint64_t GuestBase() { return static_cast<uint64_t>(reinterpret_cast<uintptr_t>(gGuest)); }

// ---- Work buffer size: two hand-computed configurations ----

// Configuration A (REV1: no splitter, no node states): sample_count 240, mix_buffer_count 4, sub_mix_buffer_count 1 (mixesCount 2),
// sink_count 1, effect_count 0, voice_count 0 (memoryPoolCount 0), splitter 0/0, no performance buffer.
//   Term by term, GetTargetSize<T>(size, count, align) = AlignUp(size, align) + sizeof(T) * count:
//   1. Mix buffers   <float>(0, 240 * (6 + 4) = 2400, 0x10)         = 0 + 4 * 2400                     = 9600
//   2. Upsampler     <float>(9600, 240 * (6 + 4) * (1 + 1) = 4800, 0x10) = 9600 + 4 * 4800              = 28800
//   3. Depop         <float>(28800, AlignUp(4, 0x40) = 64, 0x40)     = AlignUp(28800, 64) + 4 * 64      = 28800 + 256 = 29056
//                    (28800 = 64 * 450, so the alignment adds nothing)
//   4. Voice         <VoiceInfo>, <int>, <VoiceChannelResource>, <VoiceState>, all with count 0:
//                    each adds only AlignUp(29056, 16) = 29056 (29056 = 16 * 1816)
//   5. Mix           <MixInfo>(29056, 2, 0x10)                       = 29056 + 2 * 0x940 = 29056 + 4736 = 33792
//   6. Effect order  <int>(33792, 0 * 2, 0x10)                       = 33792
//   7. Sorted mixes  <int>(33792, 2, 0x10)                           = 33792 + 2 * 4 = 33800
//   8. Splitter: REV1 has no splitter, so no node-state term and SplitterContext.GetWorkBufferSize returns 33800 unchanged.
//   9. Memory pool   <MemoryPoolInfo>(33800, 0, 0x10)                = AlignUp(33800, 16) = 33808 (33800 = 16 * 2112 + 8)
//  10. DSP voice     <VoiceState>(33808, 0, 0x10)                    = 33808
//  11. Performance: none.
//  Result: AlignUp(33808, 0x1000) = 9 * 0x1000 = 36864 = 0x9000.
const uint64_t kExpectedWorkBufferRev1NoVoices = 36864;

// Configuration B (REV2: splitter supported, version 1 destinations, no biquad splitter, no splitter bug fix): sample_count 240,
// mix_buffer_count 6, sub_mix_buffer_count 2 (mixesCount 3), sink_count 2, effect_count 2 (memoryPoolCount 2), voice_count 0,
// splitter_count 1, splitter_destination_count 2, no performance buffer.
//   1. Mix buffers   <float>(0, 240 * (6 + 6) = 2880, 0x10)          = 11520
//   2. Upsampler     <float>(11520, 240 * 12 * (2 + 2) = 11520, 0x10) = 11520 + 46080 = 57600
//   3. Depop         <float>(57600, AlignUp(6, 64) = 64, 0x40)        = 57600 + 256 = 57856 (57600 = 64 * 900)
//   4. Voice         four zero-count terms                             = 57856 (57856 = 16 * 3616)
//   5. Mix           <MixInfo>(57856, 3, 0x10)                         = 57856 + 3 * 0x940 = 57856 + 7104 = 64960
//   6. Effect order  <int>(64960, 2 * 3 = 6, 0x10)                     = 64960 + 24 = 64984
//   7. Sorted mixes  <int>(64984, 3, 0x10)                             = AlignUp(64984, 16) + 12 = 64992 + 12 = 65004
//   8. Node states (splitter supported): NodeStates.GetWorkBufferSize(3) = CalcBufferSize(9) + 0xC * 3 + 2 * EdgeMatrix(3)
//        = 9 * 4 + 36 + 2 * AlignUp(9, 64) = 36 + 36 + 128 = 200
//      EdgeMatrix.GetWorkBufferSize(3) = AlignUp(9, 64) = 64. Sum 264. size += AlignUp(264, 16) = 272 (no pre-alignment of size): 65004 + 272 = 65276
//   9. Memory pool   <MemoryPoolInfo>(65276, 2, 0x10)                  = AlignUp(65276, 16) + 2 * 0x20 = 65280 + 64 = 65344
//  10. Splitter      <SplitterState>(65344, 1, 0x10)                    = 65344 + 0x20 = 65376
//                    <SplitterDestinationVersion1>(65376, 2, 0x10)      = 65376 + 2 * 0xE0 = 65376 + 448 = 65824
//                    (no splitter bug fix below REV5, so no int term; no biquad states below REV12)
//  11. DSP voice     <VoiceState>(65824, 0, 0x10)                       = 65824
//  12. Performance: none.
//  Result: AlignUp(65824, 0x1000) = 17 * 0x1000 = 69632 = 0x11000.
const uint64_t kExpectedWorkBufferRev2Splitter = 69632;

void CheckWorkBufferSizes(AudioRendererConfiguration& config, uint64_t expected) {
    CHECK_EQ(AudioRenderSystem::GetWorkBufferSize(config), expected);
    CHECK_EQ(AudioRendererManager::GetWorkBufferSize(config), expected);
}

// ---- Session test: a PCM16 voice through the whole chain ----

// A sink that keeps what the host receives (NullSink counts frames; this one also keeps the samples).
class CaptureSink : public nxrt::audio::NullSink {
  public:
    std::mutex mutex;
    std::vector<int16_t> samples;  // interleaved, `channels` per frame

    uint32_t write(const int16_t* pcm, uint32_t frames) override {
        {
            std::lock_guard<std::mutex> guard(mutex);
            samples.insert(samples.end(), pcm, pcm + static_cast<size_t>(frames) * channels);
        }
        return NullSink::write(pcm, frames);
    }
};

// Wraps the real paced sink and can stall one write on demand. A stall longer than the queued audio lets the simulated device drain
// dry, so the paced sink itself counts a real underrun (not a synthetic counter).
class StallableSink final : public nxrt::audio::AudioSink {
  public:
    explicit StallableSink(std::shared_ptr<nxrt::audio::AudioSink> inner) : inner_(std::move(inner)) {}

    void ArmWriteStall(std::chrono::milliseconds delay) {
        stall_ns_.store(std::chrono::duration_cast<std::chrono::nanoseconds>(delay).count(), std::memory_order_release);
    }

    bool open(uint32_t sample_rate, uint32_t channels) override { return inner_->open(sample_rate, channels); }
    void close() override { inner_->close(); }
    uint32_t write(const int16_t* pcm, uint32_t frames) override {
        const int64_t stall_ns = stall_ns_.exchange(0, std::memory_order_acq_rel);
        if (stall_ns > 0) std::this_thread::sleep_for(std::chrono::nanoseconds(stall_ns));
        return inner_->write(pcm, frames);
    }
    uint32_t queued_frames() override { return inner_->queued_frames(); }
    bool has_device_clock() const override { return inner_->has_device_clock(); }
    const char* name() const override { return inner_->name(); }
    nxrt::audio::SinkStats stats() override { return inner_->stats(); }

  private:
    std::shared_ptr<nxrt::audio::AudioSink> inner_;
    std::atomic<int64_t> stall_ns_{0};
};

// Polls `done` every 2 ms until it is true or `limit` passes.
bool WaitFor(const std::function<bool()>& done, std::chrono::milliseconds limit) {
    const auto deadline = std::chrono::steady_clock::now() + limit;
    while (std::chrono::steady_clock::now() < deadline) {
        if (done()) return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
    }
    return done();
}

// Restores the default sink when a test returns, including early REQUIRE exits.
struct RestoreNullSink {
    ~RestoreNullSink() { nxrt::audio::set_sink(std::make_shared<nxrt::audio::NullSink>()); }
};

// A session event that counts Signal and Clear calls.
class CountingEvent : public IWritableEvent {
  public:
    std::atomic<int> signals{0};
    std::atomic<int> clears{0};

    void Signal() override { signals++; }
    void Clear() override { clears++; }
};

// Counts of the test session. Sizes follow the C# structs (see the header of the file for the names).
const uint32_t kPoolCount = 8;      // effect_count 0 + voice_count 2 * VoiceWaveBufferCount 4
const uint32_t kVoiceCount = 2;
const uint32_t kMixCount = 2;       // sub_mix_buffer_count 1 + 1
const uint32_t kSinkCount = 1;

// Output layout of the first Update (see the derivation in BuildInput): header 0x40, pools 8 * 0x10, voices 2 * 0x10, effects 0,
// sink 0x20, performance 0x10, behaviour 0xB0, render info 0x10.
//   0x40 + 0x80 + 0x20 + 0x20 + 0x10 + 0xB0 + 0x10 = 0x1D0
const uint64_t kExpectedOutputSize = 0x1D0;

// Input layout (C# call order). Section sizes:
//   UpdateDataHeader                 0x40
//   BehaviourParameter               0x10
//   MemoryPoolInParameter x 8        8 * 0x20 = 0x100
//   VoiceChannelResourceInParameter x 2   2 * 0x70 = 0xE0
//   VoiceInParameter1 x 2            2 * 0x170 = 0x2E0
//   effects                          0 (effect_count 0)
//   MixInParameterDirtyOnlyUpdate    0x20, then MixParameter x 2 = 2 * 0x930 = 0x1260: 0x1280
//   splitter                         0 (splitter_count 0; the splitter update consumes nothing)
//   SinkInParameter x 1              0x140
//   PerformanceInParameter           0x10
//   total: 0x40 + 0x10 + 0x100 + 0xE0 + 0x2E0 + 0x1280 + 0x140 + 0x10 = 0x18E0
const uint64_t kExpectedInputSize = 0x18E0;

// Samples per update (sample_count) and the constant value of the PCM16 voice.
const int16_t kPcmValue = 1000;

std::vector<uint8_t> BuildInput(bool voiceIsNew, bool sentToServer) {
    std::vector<uint8_t> input;

    UpdateDataHeader header{};
    header.revision = kRevision10;
    header.behaviour_size = static_cast<uint32_t>(sizeof(BehaviourParameter));
    header.memory_pools_size = kPoolCount * static_cast<uint32_t>(sizeof(MemoryPoolInParameter));
    header.voices_size = kVoiceCount * static_cast<uint32_t>(sizeof(VoiceInParameter1));
    header.voice_resources_size = kVoiceCount * static_cast<uint32_t>(sizeof(VoiceChannelResourceInParameter));
    header.effects_size = 0;
    header.mixes_size = static_cast<uint32_t>(sizeof(MixInParameterDirtyOnlyUpdate) + kMixCount * sizeof(MixParameter));
    header.sinks_size = kSinkCount * static_cast<uint32_t>(sizeof(SinkInParameter));
    header.performance_buffer_size = static_cast<uint32_t>(sizeof(PerformanceInParameter));
    header.splitter_size = 0;
    header.render_info_size = 0;
    header.total_size = static_cast<uint32_t>(kExpectedInputSize);

    auto append = [&input](const auto& value) {
        size_t offset = input.size();
        input.resize(offset + sizeof(value));
        std::memcpy(input.data() + offset, &value, sizeof(value));
    };

    append(header);

    BehaviourParameter behaviour{};
    behaviour.user_revision = kRevision10;
    behaviour.flags = 0;
    append(behaviour);

    // Pool 0 asks for an attach of the first 0x2000 bytes of guest memory (the samples live inside it). Pools 1..7 are Invalid: no change.
    MemoryPoolInParameter pool0{};
    pool0.cpu_address = GuestBase();
    pool0.size = 0x2000;
    pool0.state = MemoryPoolUserState::RequestAttach;
    append(pool0);
    for (uint32_t i = 1; i < kPoolCount; i++) {
        MemoryPoolInParameter none{};
        none.state = MemoryPoolUserState::Invalid;
        append(none);
    }

    // Channel resources 0 and 1, both used. Resource 0 sends the voice to mix buffers 0 and 1 (the two channels of the stereo device) at 1.0.
    for (uint32_t id = 0; id < kVoiceCount; id++) {
        VoiceChannelResourceInParameter resource{};
        resource.id = id;
        resource.is_used = true;
        if (id == 0) {
            resource.mix[0] = 1.0f;
            resource.mix[1] = 1.0f;
        }
        append(resource);
    }

    // Voice 0: PCM16, mono, 48000 Hz, Start, unit volume and pitch, one wave buffer at guest +0x1000 (0x1000 bytes), samples [0, 240),
    // looping. The decoding flag SkipPitchAndSampleRateConversion copies the decoded samples straight to the output: DataSourceHelper.cs
    // `outputBuffer[j] = tempBuffer[j]`. Without it the default-quality resampler runs, whose first phase taps sum to 32635 / 32768, so
    // a constant 1000 would come out near 995. Voice 1 is not in use (all zero).
    VoiceInParameter1 voice0{};
    voice0.id = 0;
    voice0.node_id = 5;
    voice0.is_new = voiceIsNew;
    voice0.in_use = true;
    voice0.play_state = PlayState::Start;
    voice0.sample_format = SampleFormat::PcmInt16;
    voice0.sample_rate = 48000;
    voice0.priority = 8;
    voice0.sorting_order = 1;
    voice0.channel_count = 1;
    voice0.pitch = 1.0f;
    voice0.volume = 1.0f;
    voice0.wave_buffers_count = 1;
    voice0.wave_buffers_index = 0;
    voice0.data_source_state_address = 0;
    voice0.data_source_state_size = 0;
    voice0.mix_id = 0;
    voice0.splitter_id = Constants::UnusedSplitterId;
    voice0.wave_buffers[0].address = GuestBase() + 0x1000;
    voice0.wave_buffers[0].size = 0x1000;
    voice0.wave_buffers[0].start_sample_offset = 0;
    voice0.wave_buffers[0].end_sample_offset = 240;
    voice0.wave_buffers[0].should_loop = true;
    voice0.wave_buffers[0].loop_count = -1;
    voice0.wave_buffers[0].loop_first_sample_offset = 0;
    voice0.wave_buffers[0].loop_last_sample_offset = 240;
    voice0.wave_buffers[0].sent_to_server = sentToServer;
    for (int k = 1; k < 4; k++) {
        voice0.wave_buffers[k].sent_to_server = true;
    }
    voice0.channel_resource_ids[0] = 0;
    voice0.decoding_behaviour_flags = DecodingBehaviour::SkipPitchAndSampleRateConversion;
    voice0.src_quality = SampleRateConversionQuality::Default;
    append(voice0);

    VoiceInParameter1 voice1{};
    append(voice1);

    // Mixes (dirty-only form, mix_count 2). Mix 0 is the final mix: unit volume, 2 buffers, no destination. Mix 1 is not used.
    MixInParameterDirtyOnlyUpdate dirty{};
    dirty.magic = 0;
    dirty.mix_count = kMixCount;
    append(dirty);

    MixParameter mix0{};
    mix0.volume = 1.0f;
    mix0.sample_rate = 48000;
    mix0.buffer_count = 2;
    mix0.is_used = true;
    mix0.mix_id = 0;
    mix0.effect_count = 0;
    mix0.node_id = 0;
    mix0.destination_mix_id = Constants::UnusedMixId;
    mix0.destination_splitter_id = Constants::UnusedSplitterId;
    append(mix0);

    MixParameter mix1{};
    mix1.mix_id = 1;
    mix1.node_id = 1;
    mix1.destination_mix_id = Constants::UnusedMixId;
    mix1.destination_splitter_id = Constants::UnusedSplitterId;
    append(mix1);

    // Sink 0: device, used, two input channels read from final mix buffers 0 and 1, no down-mix.
    DeviceParameter device{};
    device.input_count = 2;
    device.input[0] = 0;
    device.input[1] = 1;
    device.down_mix_parameter_enabled = false;
    SinkInParameter sink{};
    sink.type = SinkType::Device;
    sink.is_used = true;
    sink.magic = 0xCAFE;
    sink.node_id = 7;
    std::memcpy(sink.specific_data, &device, sizeof(device));
    append(sink);

    // Performance: no manager is attached, so the history is 0. The 0x10-byte section must still be present.
    PerformanceInParameter performance{};
    performance.target_node_id = 0;
    append(performance);

    return input;
}

// Read a struct at a byte offset of an output buffer.
template <class T>
const T* At(const std::vector<uint8_t>& buffer, size_t offset) {
    return reinterpret_cast<const T*>(buffer.data() + offset);
}

// Runs fn on a helper thread and waits at most `limit`. Returns false on a timeout (the helper is then detached).
bool RunWithWatchdog(std::function<void()> fn, std::chrono::seconds limit) {
    auto done = std::make_shared<std::promise<void>>();
    std::future<void> finished = done->get_future();

    std::thread helper([fn, done] {
        fn();
        done->set_value();
    });

    if (finished.wait_for(limit) == std::future_status::ready) {
        helper.join();
        return true;
    }

    helper.detach();
    return false;
}

constexpr int64_t kMsNs = 1'000'000;
constexpr int64_t kTestDecayWindowMs = 400;
constexpr int64_t kTestDecayWindowNs = kTestDecayWindowMs * kMsNs;

// Fills the first voice's 240-sample wave buffer with a constant PCM16 value, so the looping voice keeps the sink fed.
void PreparePacedVoice() {
    int16_t* samples = reinterpret_cast<int16_t*>(gGuest + 0x1000);
    for (int i = 0; i < 240; i++) samples[i] = kPcmValue;
}

// Common setup for the paced-sink renderer cases: one real manager, driver, event set and renderer with a looping PCM16
// voice. The test installs the sink before OpenAndStart() and calls Close() when done; Close() joins the renderer with a
// watchdog and stops it first if it is still active. The destructor restores the null sink for later tests, including after
// an early REQUIRE exit.
struct PacedRendererHarness {
    RestoreNullSink restore_sink;   // declared before manager: restored after the renderer and processor stop
    CountingEvent events[4];
    HostAudioDeviceDriver driver;
    AudioRendererManager manager;
    std::unique_ptr<AudioRenderSystem> renderer;
    std::vector<uint8_t> output = std::vector<uint8_t>(0x1000, 0xAA);
    std::vector<uint8_t> performanceOutput = std::vector<uint8_t>(0x10, 0xAA);

    explicit PacedRendererHarness(int64_t decay_window_ns = 0) {
        std::vector<IWritableEvent*> eventPointers = {&events[0], &events[1], &events[2], &events[3]};
        manager.Initialize(eventPointers, &driver);
        if (decay_window_ns > 0) manager.Processor.SetPacingDecayForTests(decay_window_ns);   // before Register() starts the processor
    }

    bool OpenAndStart() {
        AudioRendererConfiguration config{};
        config.sample_rate = 48000;
        config.sample_count = 240;
        config.mix_buffer_count = 4;
        config.sub_mix_buffer_count = 1;
        config.voice_count = kVoiceCount;
        config.sink_count = kSinkCount;
        config.effect_count = 0;
        config.performance_metric_frames_count = 0;
        config.voice_drop_enabled = false;
        config.rendering_device = server::AudioRendererRenderingDevice::Dsp;
        config.execution_mode = server::AudioRendererExecutionMode::Auto;
        config.splitter_count = 0;
        config.splitter_destination_count = 0;
        config.revision = kRevision10;

        const uint64_t workBufferSize = AudioRendererManager::GetWorkBufferSize(config);
        ResultCode open = manager.OpenAudioRenderer(renderer, config, 0, GuestBase(), workBufferSize, 0x1234);
        if (open != ResultCode::Success || !renderer) return false;

        std::vector<uint8_t> input = BuildInput(true, false);
        ResultCode updated = renderer->Update(Span<uint8_t>(output.data(), output.size()),
                                              Span<uint8_t>(performanceOutput.data(), performanceOutput.size()),
                                              Span<const uint8_t>(input.data(), input.size()));
        if (updated != ResultCode::Success) return false;
        renderer->Start();
        return true;
    }

    void Stop() {
        if (renderer) renderer->Stop();
    }

    bool Close() {
        if (!renderer) return true;
        if (renderer->IsActive()) renderer->Stop();
        return RunWithWatchdog([this] { renderer.reset(); }, std::chrono::seconds(5));
    }
};

// Checks observed target changes: every value is a 5 ms step between the baseline and ceiling, the sequence starts above
// the baseline and ends at it, and downward changes cover at least the decay from the first observed target. Downward
// steps are summed so a scheduler stall that skips a transition still passes, and a very busy machine that causes another
// real underrun can add rises without hiding the decay.
struct TargetDecayCheck {
    bool valid = false;
    bool covered = false;
};

TargetDecayCheck CheckTargetDecay(const std::vector<int64_t>& targets) {
    TargetDecayCheck check;
    const int64_t base = AudioQueuePacing::kBaseTargetNs;
    const int64_t max = AudioQueuePacing::kMaxTargetNs;
    const int64_t step = AudioQueuePacing::kDecayStepNs;
    int64_t decayed_steps = 0;
    check.valid = !targets.empty() && targets.front() > base && targets.back() == base;
    for (size_t i = 0; i < targets.size(); i++) {
        const int64_t target = targets[i];
        if (target < base || target > max || (target - base) % step != 0) check.valid = false;
        if (i > 0 && targets[i] < targets[i - 1]) decayed_steps += (targets[i - 1] - targets[i]) / step;
    }
    check.covered = !targets.empty() && decayed_steps * step >= targets.front() - base;
    if (!check.valid || !check.covered) {
        std::printf("    queue targets:");
        for (int64_t target : targets) std::printf(" %.1f", static_cast<double>(target) / 1e6);
        std::printf(" ms (decayed steps %lld)\n", static_cast<long long>(decayed_steps));
    }
    return check;
}

// Sleeps 100 ms so pacing can settle, then returns the average queue level over the next 200 ms in milliseconds.
double SettledQueueMs(const std::shared_ptr<nxrt::audio::AudioSink>& sink) {
    std::this_thread::sleep_for(std::chrono::milliseconds(100));
    double sum_ms = 0.0;
    constexpr int kSamples = 20;
    for (int i = 0; i < kSamples; i++) {
        sum_ms += static_cast<double>(sink->queued_frames()) * 1000.0 / 48000.0;
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    return sum_ms / kSamples;
}

}  // namespace

NXTEST(work_buffer_size_rev1_without_voices) {
    AudioRendererConfiguration config{};
    config.sample_rate = 48000;
    config.sample_count = 240;
    config.mix_buffer_count = 4;
    config.sub_mix_buffer_count = 1;
    config.voice_count = 0;
    config.sink_count = 1;
    config.effect_count = 0;
    config.splitter_count = 0;
    config.splitter_destination_count = 0;
    config.performance_metric_frames_count = 0;
    config.rendering_device = server::AudioRendererRenderingDevice::Dsp;
    config.execution_mode = server::AudioRendererExecutionMode::Auto;
    config.revision = kRevision1;

    CheckWorkBufferSizes(config, kExpectedWorkBufferRev1NoVoices);
}

NXTEST(work_buffer_size_rev2_with_splitter) {
    AudioRendererConfiguration config{};
    config.sample_rate = 48000;
    config.sample_count = 240;
    config.mix_buffer_count = 6;
    config.sub_mix_buffer_count = 2;
    config.voice_count = 0;
    config.sink_count = 2;
    config.effect_count = 2;
    config.splitter_count = 1;
    config.splitter_destination_count = 2;
    config.performance_metric_frames_count = 0;
    config.rendering_device = server::AudioRendererRenderingDevice::Dsp;
    config.execution_mode = server::AudioRendererExecutionMode::Auto;
    config.revision = kRevision2;

    CheckWorkBufferSizes(config, kExpectedWorkBufferRev2Splitter);
}

NXTEST(session_plays_pcm16_voice_to_device_sink) {
    // The guest samples: 240 PCM16 values of 1000 at guest +0x1000.
    int16_t* samples = reinterpret_cast<int16_t*>(gGuest + 0x1000);
    for (int i = 0; i < 240; i++) {
        samples[i] = kPcmValue;
    }

    auto capture = std::make_shared<CaptureSink>();
    nxrt::audio::set_sink(capture);

    CountingEvent events[4];
    std::vector<IWritableEvent*> eventPointers = {&events[0], &events[1], &events[2], &events[3]};

    HostAudioDeviceDriver driver;
    AudioRendererManager manager;
    manager.Initialize(eventPointers, &driver);

    AudioRendererConfiguration config{};
    config.sample_rate = 48000;
    config.sample_count = 240;
    config.mix_buffer_count = 4;
    config.sub_mix_buffer_count = 1;
    config.voice_count = kVoiceCount;
    config.sink_count = kSinkCount;
    config.effect_count = 0;
    config.performance_metric_frames_count = 0;
    config.voice_drop_enabled = false;
    config.rendering_device = server::AudioRendererRenderingDevice::Dsp;
    config.execution_mode = server::AudioRendererExecutionMode::Auto;
    config.splitter_count = 0;
    config.splitter_destination_count = 0;
    config.revision = kRevision10;

    std::unique_ptr<AudioRenderSystem> renderer;
    const uint64_t workBufferSize = AudioRendererManager::GetWorkBufferSize(config);
    REQUIRE(workBufferSize == AudioRenderSystem::GetWorkBufferSize(config));

    ResultCode open = manager.OpenAudioRenderer(renderer, config, 0, GuestBase(), workBufferSize, 0x1234);
    REQUIRE(open == ResultCode::Success);
    REQUIRE(renderer != nullptr);

    // First update, renderer not started: the voice is new and in use. The voice has not been played yet, so played_sample_count is 0.
    std::vector<uint8_t> input = BuildInput(true, false);
    CHECK_EQ(input.size(), kExpectedInputSize);

    std::vector<uint8_t> output(0x1000, 0xAA);
    std::vector<uint8_t> performanceOutput(0x10, 0xAA);
    ResultCode update = renderer->Update(Span<uint8_t>(output.data(), output.size()), Span<uint8_t>(performanceOutput.data(), performanceOutput.size()),
                                         Span<const uint8_t>(input.data(), input.size()));
    REQUIRE(update == ResultCode::Success);

    const UpdateDataHeader* outHeader = At<UpdateDataHeader>(output, 0);
    CHECK_EQ(outHeader->total_size, static_cast<uint32_t>(kExpectedOutputSize));
    CHECK_EQ(outHeader->revision, kRevision10);
    CHECK_EQ(outHeader->memory_pools_size, 0x80u);
    CHECK_EQ(outHeader->voices_size, 0x20u);
    CHECK_EQ(outHeader->sinks_size, 0x20u);
    CHECK_EQ(outHeader->performance_buffer_size, 0x10u);
    CHECK_EQ(outHeader->behaviour_size, 0xB0u);
    CHECK_EQ(outHeader->render_info_size, 0x10u);
    // Voice 0's status is at 0x40 + 0x80 = 0xC0.
    CHECK_EQ(At<VoiceOutStatus>(output, 0xC0)->played_sample_count, 0ull);

    // Start the renderer: frames are generated and processed every 5 ms.
    renderer->Start();
    std::this_thread::sleep_for(std::chrono::milliseconds(100));

    // The system event is signalled once per generated frame.
    CHECK(events[0].signals.load() >= 10);

    // Stop sending new frames.
    renderer->Stop();
    CHECK(!renderer->IsActive());

    // Every sample the device received: stereo, 1000 in both channels, with unit volumes. The expected count is at least 10 frames of 240
    // samples per channel (the frames are generated while the renderer is active).
    std::vector<int16_t> received;
    {
        std::lock_guard<std::mutex> guard(capture->mutex);
        received = capture->samples;
    }
    CHECK_EQ(capture->channels, 2u);
    CHECK_EQ(capture->rate, 48000u);
    CHECK(received.size() >= static_cast<size_t>(10) * 240 * 2);
    CHECK_EQ(received.size() % 2, static_cast<size_t>(0));
    size_t mismatches = 0;
    for (int16_t sample : received) {
        if (sample != kPcmValue) {
            mismatches++;
        }
    }
    CHECK_MSG(mismatches == 0, "some device samples are not 1000");

    // Second update, renderer stopped: the voice is not new any more. The played-sample counter has advanced: the output status is
    // read from the CPU copy of the voice state, which is refreshed each frame, so it lags at most one frame. It counts 240 samples per
    // processed frame.
    std::vector<uint8_t> input2 = BuildInput(false, true);
    ResultCode update2 = renderer->Update(Span<uint8_t>(output.data(), output.size()), Span<uint8_t>(performanceOutput.data(), performanceOutput.size()),
                                          Span<const uint8_t>(input2.data(), input2.size()));
    REQUIRE(update2 == ResultCode::Success);
    uint64_t played = At<VoiceOutStatus>(output, 0xC0)->played_sample_count;
    CHECK(played >= static_cast<uint64_t>(9) * 240);
    CHECK_EQ(played % 240, 0ull);

    // Close the renderer. Its destruction disposes it, unregisters it, and stops the worker and the processor: the join must not hang.
    bool closed = RunWithWatchdog([&renderer] { renderer.reset(); }, std::chrono::seconds(5));
    CHECK_MSG(closed, "closing the renderer did not finish within 5 s (worker thread join hang)");

    // Restore the default sink for later tests in the same process.
    nxrt::audio::set_sink(std::make_shared<nxrt::audio::NullSink>());
}

// #70: the guest enables voice dropping for the console's DSP, whose frame is a fixed 5.76 ms, and the command estimator is calibrated to
// that DSP. On a PC the estimate can call a frame too long while the host has time to spare; dropping on the estimate alone mutes
// dialogue in a busy cutscene, so the renderer drops voices only when its processor really fell behind (the previous command list was
// still waiting). The four cases are the whole policy: only both together may mute a voice.
NXTEST(voices_are_dropped_only_when_the_host_dsp_is_behind) {
    using nxrt::audren::AudioRenderSystem;
    CHECK(!AudioRenderSystem::MayDropVoices(false, false));   // the guest never asked for voice dropping
    CHECK(!AudioRenderSystem::MayDropVoices(false, true));    // the host is behind, but the guest did not ask
    CHECK(!AudioRenderSystem::MayDropVoices(true, false));    // the console estimate alone must not mute a voice
    CHECK(AudioRenderSystem::MayDropVoices(true, true));      // both: shed voices as the guest intends
}

// Repeatable paced-renderer health case (also a small regression benchmark): a real AudioRendererManager drives a looping voice
// into the simulated device-clock sink for 1.2 s. It must keep a healthy queue margin without underruns, and the printed CPU time
// shows the cost of the pacing waits (a fixed 1 ms poll wakes the renderer's worker thread about 200 times a second; a computed wait
// wakes it only when the queue reaches its target).
NXTEST(paced_renderer_holds_queue_without_underruns) {
    PreparePacedVoice();
    auto paced = nxrt::audio::make_paced_sink();
    nxrt::audio::set_sink(paced);
    PacedRendererHarness h;
    REQUIRE(h.OpenAndStart());

    const auto wall0 = std::chrono::steady_clock::now();
    const std::clock_t cpu0 = std::clock();
    std::this_thread::sleep_for(std::chrono::milliseconds(1200));
    h.Stop();
    const double wall_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - wall0).count();
    const double cpu_ms = static_cast<double>(std::clock() - cpu0) * 1000.0 / CLOCKS_PER_SEC;

    const nxrt::audio::SinkStats st = paced->stats();
    std::printf("    paced renderer: wall %.0f ms, process CPU %.1f ms, underruns %llu, queue low %u frames (%.1f ms), peak %u frames\n",
                wall_ms, cpu_ms, static_cast<unsigned long long>(st.underruns), st.queued_low_frames,
                st.sample_rate ? st.queued_low_frames * 1000.0 / st.sample_rate : 0.0, st.queued_peak_frames);
    CHECK_EQ(st.underruns, 0ull);
    CHECK_MSG(st.queued_low_frames > 0, "the paced queue drained to empty");
    CHECK(h.events[0].signals.load() >= 150);
    CHECK_EQ(h.renderer->IsActive(), false);

    bool closed = h.Close();
    CHECK_MSG(closed, "closing the paced renderer did not finish within 5 s");
}

// Adaptive queue pacing end to end: a real AudioRendererManager drives a looping voice into the real paced sink. A stalled write lets
// the sink queue drain dry, so the sink counts an underrun; the renderer must raise its target from 40 to 60 ms and hold more audio
// queued, then clean playback must decay the target in 5 ms steps back to 40 ms. The clean window is shortened through the test seam so
// the case runs in a few seconds; the 30 s default window is covered by the audio_pacing unit case.
NXTEST(paced_renderer_raises_and_decays_queue_target_after_a_real_underrun) {
    PreparePacedVoice();

    constexpr int64_t kBaseTargetNs = AudioQueuePacing::kBaseTargetNs;
    constexpr int64_t kRaisedTargetNs = kBaseTargetNs + AudioQueuePacing::kRaiseStepNs;

    auto paced = nxrt::audio::make_paced_sink();
    auto sink = std::make_shared<StallableSink>(paced);
    nxrt::audio::set_sink(sink);
    PacedRendererHarness h(kTestDecayWindowNs);
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);
    REQUIRE(h.OpenAndStart());

    // Wait for the baseline 40 ms queue to fill before forcing the fault.
    CHECK_MSG(WaitFor([&] { return paced->queued_frames() >= 48000u * 30u / 1000u; }, std::chrono::milliseconds(2000)),
              "the paced renderer did not fill its baseline queue");
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);
    CHECK_EQ(paced->stats().underruns, 0ull);

    // Stall one write longer than the queue holds: the real paced sink drains dry and counts one underrun on its own.
    sink->ArmWriteStall(std::chrono::milliseconds(150));

    const bool raised = WaitFor([&] { return h.manager.Processor.QueueTargetNanoseconds() > kBaseTargetNs; }, std::chrono::milliseconds(2000));
    CHECK_MSG(raised, "the queue target did not rise above 40 ms after the forced sink underrun");
    const int64_t raised_target = h.manager.Processor.QueueTargetNanoseconds();
    CHECK_MSG(raised_target >= kRaisedTargetNs && raised_target <= AudioQueuePacing::kMaxTargetNs,
              "the queue target after the forced underrun is not a valid raised step");
    CHECK_MSG(paced->stats().underruns >= 1ull, "the real paced sink did not count the forced underrun");

    // Follow the target back to the baseline. The raise must reach the real queue: with a raised target the sink holds more audio
    // than the 40 ms baseline allowed (~45 ms peak). A very busy machine can cause another real underrun during the clean window;
    // accept that, and require that observed targets are valid 5 ms steps and the target decays by at least the initial rise.
    const uint32_t raisedPeakFrames = 48000u * 55u / 1000u;   // 2640 frames = 55 ms
    std::vector<int64_t> targets{h.manager.Processor.QueueTargetNanoseconds()};
    bool raised_peak = false;
    const bool decayed = WaitFor(
        [&] {
            const int64_t target = h.manager.Processor.QueueTargetNanoseconds();
            if (targets.back() != target) targets.push_back(target);
            if (paced->stats().queued_peak_frames >= raisedPeakFrames) raised_peak = true;
            return target == kBaseTargetNs;
        },
        std::chrono::milliseconds(8000));
    CHECK_MSG(raised_peak, "the queued audio did not grow to the raised target");
    CHECK_MSG(decayed, "the queue target did not decay back to the 40 ms baseline after clean playback");

    const TargetDecayCheck check = CheckTargetDecay(targets);
    CHECK_MSG(check.valid, "the queue target left the valid 40..80 ms range or was not a 5 ms step");
    CHECK_MSG(check.covered, "the observed target changes did not cover the raised amount in 5 ms decay steps");
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);
    CHECK_MSG(paced->stats().underruns >= 1ull, "the paced sink lost the forced underrun");

    // After the decay the queue settles back around the 40 ms baseline, not the raised target.
    const double avg_queued_ms = SettledQueueMs(paced);
    CHECK_MSG(avg_queued_ms > 30.0 && avg_queued_ms < 50.0,
              "the queue did not settle back to the 40 ms baseline after the target decayed");

    bool closed = h.Close();
    CHECK_MSG(closed, "closing the adaptive pacing renderer did not finish within 5 s");
}

// Repeated adaptive queue pacing end to end: each stalled write lets the real paced sink drain dry and count an underrun.
// Two forced underruns step the queue target 40 -> 60 -> 80 ms, and each step must raise the target by one bounded step.
// With the 80 ms target the real queue must hold a larger margin (average over 75 ms while the target stays at the
// ceiling); one more forced underrun at the ceiling must leave the target at 80 ms and let the queue refill to the same
// margin, then clean playback must decay the target in 5 ms steps back to the 40 ms baseline. The clean window is shortened
// through the test seam; audio_pacing covers the 30 s default window and the unit-level ceiling rule.
NXTEST(paced_renderer_reaches_queue_target_ceiling_and_decays_after_repeated_real_underruns) {
    PreparePacedVoice();

    constexpr int64_t kBaseTargetNs = AudioQueuePacing::kBaseTargetNs;
    constexpr int64_t kMaxTargetNs = AudioQueuePacing::kMaxTargetNs;
    constexpr int64_t kCeilingDwellToleranceMs = 50;
    constexpr uint32_t kSampleRate = 48000;
    constexpr double kCeilingMarginMs = 75.0;

    auto paced = nxrt::audio::make_paced_sink();
    auto sink = std::make_shared<StallableSink>(paced);
    nxrt::audio::set_sink(sink);
    PacedRendererHarness h(kTestDecayWindowNs);
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);
    REQUIRE(h.OpenAndStart());

    // Wait for the baseline 40 ms queue to fill before forcing the faults.
    CHECK_MSG(WaitFor([&] { return paced->queued_frames() >= kSampleRate * 30u / 1000u; }, std::chrono::milliseconds(2000)),
              "the paced renderer did not fill its baseline queue");
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);
    CHECK_EQ(paced->stats().underruns, 0ull);

    // Each 150 ms write stall is longer than the sink queue's 120 ms capacity, so the real paced sink drains dry and counts one
    // underrun. Repeat until the policy reaches its 80 ms ceiling; let the queue fill each raised step before the next fault.
    constexpr int kMaxForcedStalls = 4;
    int forced_stalls = 0;
    for (int attempt = 0; attempt < kMaxForcedStalls && h.manager.Processor.QueueTargetNanoseconds() < kMaxTargetNs; ++attempt) {
        const int64_t target_before = h.manager.Processor.QueueTargetNanoseconds();
        const uint64_t underruns_before = paced->stats().underruns;
        sink->ArmWriteStall(std::chrono::milliseconds(150));
        const bool raised = WaitFor([&] { return h.manager.Processor.QueueTargetNanoseconds() > target_before; }, std::chrono::milliseconds(2000));
        const bool real_underrun = paced->stats().underruns > underruns_before;
        CHECK_MSG(raised, "the queue target did not rise after a forced real sink underrun");
        CHECK_MSG(real_underrun, "the forced sink write stall did not cause a real underrun");
        if (!raised) break;
        const int64_t target_after = h.manager.Processor.QueueTargetNanoseconds();
        CHECK_MSG(target_after <= kMaxTargetNs, "the queue target rose above the 80 ms ceiling");
        ++forced_stalls;
        if (target_after < kMaxTargetNs) {
            const uint32_t fill_frames = kSampleRate * static_cast<uint32_t>(target_after / kMsNs - 10) / 1000u;
            CHECK_MSG(WaitFor([&] { return paced->queued_frames() >= fill_frames; }, std::chrono::milliseconds(2000)),
                      "the queue did not fill to the raised target margin before the next forced underrun");
        }
    }
    CHECK_MSG(forced_stalls >= 2, "the target reached the ceiling without repeated forced stalls");
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kMaxTargetNs);

    // Fill the queue to the 80 ms margin, then force one more real underrun while the target is already at the ceiling.
    const uint32_t ceilingFrames = kSampleRate * static_cast<uint32_t>(kCeilingMarginMs) / 1000u;
    const bool prefill = WaitFor(
        [&] { return h.manager.Processor.QueueTargetNanoseconds() != kMaxTargetNs || paced->queued_frames() >= ceilingFrames; },
        std::chrono::milliseconds(2000));
    CHECK_MSG(prefill && h.manager.Processor.QueueTargetNanoseconds() == kMaxTargetNs,
              "the queue did not fill to the 80 ms ceiling margin before the extra underrun");

    const uint64_t underruns_before_ceiling_fault = paced->stats().underruns;
    bool ceiling_target_stable = true;
    std::chrono::steady_clock::time_point ceiling_underrun_at{};
    sink->ArmWriteStall(std::chrono::milliseconds(150));
    const bool ceiling_underrun = WaitFor(
        [&] {
            if (h.manager.Processor.QueueTargetNanoseconds() != kMaxTargetNs) ceiling_target_stable = false;
            if (paced->stats().underruns <= underruns_before_ceiling_fault) return false;
            ceiling_underrun_at = std::chrono::steady_clock::now();
            return true;
        },
        std::chrono::milliseconds(2000));
    CHECK_MSG(ceiling_underrun, "the forced stall at the 80 ms ceiling did not cause a real underrun");
    CHECK_MSG(ceiling_target_stable && h.manager.Processor.QueueTargetNanoseconds() == kMaxTargetNs,
              "the queue target changed from 80 ms during the forced underrun at the ceiling");

    // The target must still be at 80 ms after the ceiling underrun. Once the queue refills to the 75 ms threshold while the
    // target stays at the ceiling, sample every 2 ms until the first decay step and require the average to stay above 75 ms.
    // The ceiling underrun must also restart the shortened clean window, so the first decay step cannot come sooner than that
    // window (minus a tolerance) after the sink counted the underrun. The same loop records the target transitions.
    std::vector<int64_t> targets{h.manager.Processor.QueueTargetNanoseconds()};
    bool ceiling_filled = false;
    double ceiling_sum_ms = 0.0;
    int ceiling_samples = 0;
    std::chrono::steady_clock::time_point first_decay_at{};
    const bool held_until_decay = WaitFor(
        [&] {
            const int64_t target = h.manager.Processor.QueueTargetNanoseconds();
            if (targets.back() != target) targets.push_back(target);
            if (target != kMaxTargetNs) {
                first_decay_at = std::chrono::steady_clock::now();
                return true;
            }
            const double queued_ms = static_cast<double>(paced->queued_frames()) * 1000.0 / kSampleRate;
            if (!ceiling_filled) {
                if (queued_ms < kCeilingMarginMs) return false;
                ceiling_filled = true;
            }
            ceiling_sum_ms += queued_ms;
            ceiling_samples++;
            return false;
        },
        std::chrono::milliseconds(4000));
    const double ceiling_avg_ms = ceiling_samples > 0 ? ceiling_sum_ms / ceiling_samples : 0.0;
    const int64_t ceiling_dwell_ms =
        ceiling_underrun && held_until_decay
            ? std::chrono::duration_cast<std::chrono::milliseconds>(first_decay_at - ceiling_underrun_at).count()
            : 0;
    if (!held_until_decay || ceiling_samples < 10 || ceiling_avg_ms <= kCeilingMarginMs ||
        ceiling_dwell_ms < kTestDecayWindowMs - kCeilingDwellToleranceMs) {
        std::printf("    ceiling queue: %d samples, average %.1f ms, dwell %lld ms, target %.1f ms\n", ceiling_samples,
                    ceiling_avg_ms, static_cast<long long>(ceiling_dwell_ms),
                    static_cast<double>(h.manager.Processor.QueueTargetNanoseconds()) / 1e6);
    }
    CHECK_MSG(held_until_decay, "the queue target did not leave the 80 ms ceiling for decay");
    CHECK_MSG(ceiling_samples >= 10 && ceiling_avg_ms > kCeilingMarginMs,
              "the queue did not hold the 80 ms ceiling margin while the target stayed there");
    CHECK_MSG(ceiling_dwell_ms >= kTestDecayWindowMs - kCeilingDwellToleranceMs,
              "the ceiling underrun did not restart the clean decay window");

    const bool decayed = WaitFor(
        [&] {
            const int64_t target = h.manager.Processor.QueueTargetNanoseconds();
            if (targets.back() != target) targets.push_back(target);
            return target == kBaseTargetNs;
        },
        std::chrono::milliseconds(12000));
    CHECK_MSG(decayed, "the queue target did not decay back to the 40 ms baseline after clean playback");

    const TargetDecayCheck check = CheckTargetDecay(targets);
    CHECK_MSG(check.valid, "the queue target left the valid 40..80 ms range or was not a 5 ms step");
    CHECK_MSG(check.covered, "the queue target did not decay in 5 ms steps from the ceiling to the 40 ms baseline");
    CHECK_MSG(paced->stats().underruns >= static_cast<uint64_t>(forced_stalls) + 1ull,
              "the paced sink lost the forced or ceiling underruns");
    CHECK_EQ(h.manager.Processor.QueueTargetNanoseconds(), kBaseTargetNs);

    // After the decay the queue settles back around the 40 ms baseline, not the 80 ms ceiling margin.
    const double avg_queued_ms = SettledQueueMs(paced);
    CHECK_MSG(avg_queued_ms > 30.0 && avg_queued_ms < 50.0,
              "the queue did not settle back to the 40 ms baseline after the ceiling decay");

    bool closed = h.Close();
    CHECK_MSG(closed, "closing the ceiling pacing renderer did not finish within 5 s");
}
