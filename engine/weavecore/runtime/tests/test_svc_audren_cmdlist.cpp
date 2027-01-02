// SPDX-License-Identifier: GPL-3.0-or-later
// CommandList / ICommand / IHardwareDevice: buffer addressing and in-order command execution.
#include <chrono>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

#include "../src/services/audren/Dsp/AudioProcessor.h"
#include "../src/services/audren/Dsp/Command/CommandList.h"
#include "../src/services/audren/Dsp/Command/DeviceSinkCommand.h"
#include "../src/services/audren/Server/Sink/DeviceSink.h"
#include "test_framework.h"

NXTEST_GROUP(svc_audren_cmdlist)

using namespace nxrt::audren;

namespace {
struct AddOne : ICommand {
    int idx;
    std::vector<int>* order;
    int id;
    AddOne(int index, std::vector<int>* o, int i) : idx(index), order(o), id(i) { Enabled = true; }
    int32_t GetNodeId() const override { return id; }
    CommandType GetCommandType() const override { return CommandType::Volume; }
    uint32_t GetEstimatedProcessingTime() const override { return 0; }
    void Process(CommandList& l) override {
        for (float& f : l.GetBuffer(idx)) f += 1.0f;
        order->push_back(id);
    }
};
struct Dev : IHardwareDevice {
    uint32_t channels = 2;
    void SetVolume(float) override {}
    float GetVolume() override { return 1.0f; }
    uint32_t GetSampleRate() override { return 48000; }
    uint32_t GetChannelCount() override { return channels; }
    void AppendBuffer(Span<const int16_t>, uint32_t) override {}
};

struct CaptureDevice : IHardwareDevice {
    uint32_t channels = 2;
    std::vector<int16_t> captured;
    uint32_t capturedChannels = 0;
    void SetVolume(float) override {}
    float GetVolume() override { return 1.0f; }
    uint32_t GetSampleRate() override { return 48000; }
    uint32_t GetChannelCount() override { return channels; }
    void AppendBuffer(Span<const int16_t> data, uint32_t channelCount) override {
        captured.assign(data.Data, data.Data + data.Length);
        capturedChannels = channelCount;
    }
};

struct NullOutputDriver : IHardwareDeviceDriver {
    std::unique_ptr<IHardwareDevice> OpenHardwareDevice(uint32_t, uint32_t) override {
        return std::make_unique<Dev>();
    }
};

struct ReleaseProbe {
    std::mutex mutex;
    bool released = false;
    std::thread::id thread;
};

class ProbeCommand : public ICommand {
  public:
    explicit ProbeCommand(std::shared_ptr<ReleaseProbe> probe) : _probe(std::move(probe)) { Enabled = true; }
    ~ProbeCommand() override {
        std::lock_guard<std::mutex> lock(_probe->mutex);
        _probe->released = true;
        _probe->thread = std::this_thread::get_id();
    }
    int32_t GetNodeId() const override { return 0; }
    CommandType GetCommandType() const override { return CommandType::Volume; }
    uint32_t GetEstimatedProcessingTime() const override { return 0; }
    void Process(CommandList&) override {}

  private:
    std::shared_ptr<ReleaseProbe> _probe;
};
}  // namespace

NXTEST(command_list_runs_enabled_commands_in_order) {
    std::vector<float> mix(4 * 8, 0.0f);   // 4 buffers of 8 samples
    CommandList list(Span<float>(mix), 8, 48000, 3, 1);
    CHECK_EQ(list.BufferCount, 4u);
    std::vector<int> order;
    list.AddCommand(std::make_unique<AddOne>(1, &order, 10));
    list.AddCommand(std::make_unique<AddOne>(1, &order, 11));
    auto off = std::make_unique<AddOne>(2, &order, 12);
    off->Enabled = false;
    list.AddCommand(std::move(off));
    list.AddCommand(std::make_unique<AddOne>(3, &order, 13));
    Dev dev;
    list.Process(&dev);
    CHECK_EQ(order.size(), 3u);
    CHECK_EQ(order[0], 10);
    CHECK_EQ(order[1], 11);
    CHECK_EQ(order[2], 13);
    CHECK_EQ(mix[8], 2.0f);    // buffer 1
    CHECK_EQ(mix[15], 2.0f);
    CHECK_EQ(mix[16], 0.0f);   // buffer 2 untouched (command disabled)
    CHECK_EQ(mix[24], 1.0f);   // buffer 3
    CHECK(list.EndTime >= list.StartTime);
    CHECK(list.OutputDevice == &dev);
}

NXTEST(command_list_buffer_helpers) {
    std::vector<float> mix(3 * 4, 5.0f);
    CommandList list(Span<float>(mix), 4, 48000, 2, 1);
    list.ClearBuffer(1);
    CHECK_EQ(mix[3], 5.0f);
    CHECK_EQ(mix[4], 0.0f);
    CHECK_EQ(mix[7], 0.0f);
    CHECK_EQ(mix[8], 5.0f);
    list.GetBuffer(0).Fill(2.0f);
    list.CopyBuffer(2, 0);
    CHECK_EQ(mix[11], 2.0f);
    CHECK(list.GetBuffer(3).IsEmpty());   // out of range: empty span
    list.ClearBuffers();
    CHECK_EQ(mix[0], 0.0f);
    CHECK_EQ(mix[11], 0.0f);
    Dev d;
    d.channels = 6;
    CHECK(!d.NeedDownmixing());
    d.channels = 2;
    CHECK(d.NeedDownmixing());
}

NXTEST(device_sink_handles_mono_and_5_1_output_layouts) {
    constexpr int32_t kSamples = Constants::TargetSampleCount;
    std::vector<float> mix(5 * kSamples, 0.0f);
    CommandList list(Span<float>(mix), kSamples, 48000, 5, 0);
    CaptureDevice dev;
    list.OutputDevice = &dev;
    std::vector<int16_t> sinkScratch;
    list.SinkScratch = &sinkScratch;

    DeviceSink sink;
    sink.Parameter.input_count = 1;
    sink.Parameter.input[0] = 2;   // buffer offset 1 + 2 = buffer 3

    for (int32_t j = 0; j < kSamples; ++j) {
        mix[static_cast<size_t>(3) * kSamples + static_cast<size_t>(j)] = static_cast<float>(1000 + j);
    }
    {
        // A new command per frame, as CommandBuffer generates in production.
        DeviceSinkCommand mono;
        mono.Initialize(1, sink, 0, Span<float>(mix), 7);
        mono.Process(list);
    }
    REQUIRE(dev.captured.size() == static_cast<size_t>(kSamples));
    CHECK_EQ(dev.capturedChannels, 1u);
    CHECK_EQ(sinkScratch.size(), static_cast<size_t>(kSamples));   // the supplied scratch was used
    CHECK_EQ(dev.captured[0], int16_t{1000});
    CHECK_EQ(dev.captured[static_cast<size_t>(kSamples - 1)], static_cast<int16_t>(1000 + kSamples - 1));

    // A second frame of silence with a fresh command must clear the shared scratch, not leave the previous frame behind.
    std::fill(mix.begin(), mix.end(), 0.0f);
    {
        DeviceSinkCommand mono;
        mono.Initialize(1, sink, 0, Span<float>(mix), 7);
        mono.Process(list);
    }
    REQUIRE(dev.captured.size() == static_cast<size_t>(kSamples));
    for (int16_t sample : dev.captured) CHECK_EQ(sample, int16_t{0});

    // A stereo sink on a 5.1 device upmixes to six channels; channels 2-5 are silence.
    dev.channels = 6;
    sink.Parameter.input_count = 2;
    sink.Parameter.input[0] = 2;   // buffer 3
    sink.Parameter.input[1] = 3;   // buffer 4
    for (int32_t j = 0; j < kSamples; ++j) {
        mix[static_cast<size_t>(3) * kSamples + static_cast<size_t>(j)] = static_cast<float>(100 + j);
        mix[static_cast<size_t>(4) * kSamples + static_cast<size_t>(j)] = static_cast<float>(-(100 + j));
    }
    {
        DeviceSinkCommand surround;
        surround.Initialize(1, sink, 0, Span<float>(mix), 7);
        surround.Process(list);
    }
    REQUIRE(dev.captured.size() == static_cast<size_t>(6 * kSamples));
    CHECK_EQ(dev.capturedChannels, 6u);
    CHECK_EQ(sinkScratch.size(), static_cast<size_t>(6 * kSamples));
    for (int32_t j = 0; j < kSamples; j += 79) {
        const size_t base = static_cast<size_t>(j) * 6;
        CHECK_EQ(dev.captured[base + 0], static_cast<int16_t>(100 + j));
        CHECK_EQ(dev.captured[base + 1], static_cast<int16_t>(-(100 + j)));
        for (int c = 2; c < 6; ++c) CHECK_EQ(dev.captured[base + static_cast<size_t>(c)], int16_t{0});
    }

    // Zero sink inputs on a stereo device must return without calling AppendBuffer with zero channels.
    dev.channels = 2;
    sink.Parameter.input_count = 0;
    dev.captured.assign(1, int16_t{123});
    DeviceSinkCommand empty;
    empty.Initialize(1, sink, 0, Span<float>(mix), 7);
    empty.Process(list);
    REQUIRE(dev.captured.size() == 1u);
    CHECK_EQ(dev.captured[0], int16_t{123});
}

NXTEST(audio_processor_releases_commands_on_the_calling_thread) {
    NullOutputDriver driver;
    AudioProcessor processor;
    processor.Start(&driver);
    processor.Wait();   // consume the initial RenderEnd that AudioRendererManager::SendCommandsWorker also waits for

    auto probe = std::make_shared<ReleaseProbe>();
    std::vector<float> mix(2 * Constants::TargetSampleCount, 0.0f);
    auto commands = std::make_unique<CommandList>(Span<float>(mix), Constants::TargetSampleCount, 48000, 1, 1);
    commands->AddCommand(std::make_unique<ProbeCommand>(probe));
    processor.Send(0, std::move(commands), 0, 0);
    processor.Signal();
    processor.Wait();

    {
        std::lock_guard<std::mutex> lock(probe->mutex);
        CHECK(probe->released);
        CHECK(probe->thread == std::this_thread::get_id());
    }
    processor.Stop();
}

NXTEST(audio_processor_discard_and_stop_release_commands_on_the_calling_thread) {
    NullOutputDriver driver;
    AudioProcessor processor;
    processor.Start(&driver);
    processor.Wait();

    auto probe = std::make_shared<ReleaseProbe>();
    std::vector<float> mix(2 * Constants::TargetSampleCount, 0.0f);
    auto commands = std::make_unique<CommandList>(Span<float>(mix), Constants::TargetSampleCount, 48000, 1, 1);
    commands->AddCommand(std::make_unique<ProbeCommand>(probe));
    processor.Send(0, std::move(commands), 0, 0);
    processor.Signal();
    for (int i = 0; i < 2000 && processor.HasRemainingCommands(0); ++i) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    CHECK(!processor.HasRemainingCommands(0));
    {
        std::lock_guard<std::mutex> lock(probe->mutex);
        CHECK(!probe->released);   // the finished slot still owns it until Wait or discard
    }
    processor.DiscardSession(0);
    {
        std::lock_guard<std::mutex> lock(probe->mutex);
        CHECK(probe->released);
        CHECK(probe->thread == std::this_thread::get_id());
    }
    processor.Wait();   // consume RenderEnd from the discarded frame

    auto pending = std::make_shared<ReleaseProbe>();
    auto pendingCommands = std::make_unique<CommandList>(Span<float>(mix), Constants::TargetSampleCount, 48000, 1, 1);
    pendingCommands->AddCommand(std::make_unique<ProbeCommand>(pending));
    processor.Send(0, std::move(pendingCommands), 0, 0);
    processor.Stop();   // no Signal: Stop releases the pending list on this thread
    {
        std::lock_guard<std::mutex> lock(pending->mutex);
        CHECK(pending->released);
        CHECK(pending->thread == std::this_thread::get_id());
    }
}
