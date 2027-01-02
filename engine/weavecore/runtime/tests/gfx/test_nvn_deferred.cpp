// SPDX-License-Identifier: GPL-3.0-or-later
// Deferred GPU destruction (src/gfx/nvn/nvn_gpu.cpp: defer_destroy, Frame::defer, the deferred list and retire) on a headless device.
// An object is recorded into a submission, destroyed while that submission is queued or in flight, and the test checks that the
// destructor runs only after the submission's serial has completed on the timeline, that every queued destroy runs exactly once, and
// that nothing is left behind. The window the first test pins down is a submission that is queued (its serial reserved) but not yet
// recorded: a destroy queued after it must wait for that serial too.
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "nvn_gpu.h"
#include "nvn_gpu_internal.h"
#include "nxrt/gauge.h"
#include "nxrt/gfx.h"
#include "test_framework.h"

NXTEST_GROUP(gfx_nvn_deferred)

namespace gpu = nxrt::nvn::be::gpu;
using nxrt::gfx::Buffer;
using nxrt::gfx::Device;
using nxrt::gfx::DeviceDesc;
using nxrt::gfx::MemoryUse;

namespace {

struct Rig {
    std::unique_ptr<Device> dev;
};

bool bring_up(Rig& r) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    std::string err;
    r.dev = Device::create(dd, &err);
    if (!r.dev) {
        std::printf("    device: %s\n", err.c_str());
        return false;
    }
    if (!gpu::init_for_test(*r.dev, nullptr)) {
        std::printf("    back end did not start\n");
        return false;
    }
    gpu::run_frame_sync([](gpu::Frame&) {});   // let the back end make what it makes up front
    return true;
}

void tear_down(Rig& r) {
    if (!r.dev) return;
    gpu::finish();
    gpu::shutdown_for_test();
}

int64_t gauge(const char* name) {
    for (const auto& kv : nxrt::gauge_read_all())
        if (kv.first == name) return kv.second;
    return -1;
}

bool make_buffer(Device& dev, VkDeviceSize size, Buffer* out) {
    return dev.create_buffer(size, VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT, MemoryUse::GpuOnly, out,
                             "deferred destroy test") == VK_SUCCESS &&
           static_cast<bool>(*out);
}

// One submission that copies `src` into `dst`: commands that reference both buffers on the GPU.
uint64_t copy_frame(gpu::Frame& f, const Buffer& src, const Buffer& dst, VkDeviceSize size) {
    VkBufferCopy c{};
    c.size = size;
    vkCmdCopyBuffer(f.cb, src.buffer, dst.buffer, 1, &c);
    return f.serial;
}

}  // namespace

// A submission is queued (its serial taken) before the render thread records it. A destroy queued in that window must wait for the
// queued submission's serial, not only for the last one that was recorded: the queued submission may still read the object.
NXTEST(destroy_waits_for_a_submission_that_is_queued_but_not_recorded) {
    Rig r;
    if (!bring_up(r)) {
        nxtest::skip("no Vulkan device");
        return;
    }
    Buffer src{}, dst{};
    if (!make_buffer(*r.dev, 64ull << 20, &src) || !make_buffer(*r.dev, 64ull << 20, &dst)) {
        CHECK_MSG(false, "the test buffers could not be made");
        tear_down(r);
        return;
    }

    std::atomic<int> ran{0};
    std::atomic<uint64_t> ran_at{0};
    std::atomic<bool> frame_started{false};
    // A frame long enough (a few GiB of copies) to still be on the GPU when the destroy below is queued.
    std::thread slow([&] {
        gpu::run_frame_sync([&](gpu::Frame& f) {
            frame_started = true;
            for (int i = 0; i < 1024; i++) copy_frame(f, src, dst, 64ull << 20);
        });
    });
    while (!frame_started.load()) std::this_thread::sleep_for(std::chrono::microseconds(200));
    std::this_thread::sleep_for(std::chrono::milliseconds(3));
    // The serial of a submission queued by this thread: not recorded yet, and the frame above is still its predecessor.
    const uint64_t queued = gpu::reserve_submission_for_tests();
    REQUIRE(queued > 0);
    gpu::defer_destroy([&] {
        ran_at = gpu::poll_completed();
        ran++;
    });

    // The frame's retire (after its own completion, which is the serial before `queued`) must not release the destroy.
    slow.join();
    r.dev->destroy_buffer(src);
    r.dev->destroy_buffer(dst);
    CHECK_MSG(ran.load() == 0, "the destroy ran before the submission queued ahead of it completed");
    CHECK_MSG(gauge("nvn.deferred_destroy") >= 1, "a waiting destroy is not counted");
    CHECK_MSG(gpu::poll_completed() < queued, "the test's reserved serial completed, so the check above proves nothing");

    // Shutdown drains what is still deferred (the reservation is never recorded; it exists to hold the destroy back).
    tear_down(r);
    CHECK_EQ(ran.load(), 1);
}

// Many objects, four threads, mixed defer_destroy (any thread, next to a recorded submission) and Frame::defer (inside the frame):
// every destructor runs exactly once, never before its own submission completed, and the device is back to its baseline afterwards.
NXTEST(destroyed_resources_survive_deferred_destruction_under_load) {
    Rig r;
    if (!bring_up(r)) {
        nxtest::skip("no Vulkan device");
        return;
    }
    constexpr int kThreads = 4, kPerThread = 25;
    constexpr VkDeviceSize kSize = 96 * 1024;

    struct Ran {
        uint64_t id = 0, serial = 0, at = 0;
    };
    std::mutex mu;
    std::vector<Ran> ran;
    std::atomic<int> frame_defers{0}, noop_defers{0};

    std::vector<std::thread> ts;
    for (int t = 0; t < kThreads; t++) {
        ts.emplace_back([&] {
            for (int i = 0; i < kPerThread; i++) {
                Buffer src{}, dst{};
                if (!make_buffer(*r.dev, kSize, &src) || !make_buffer(*r.dev, kSize, &dst)) {
                    if (src) r.dev->destroy_buffer(src);
                    return;
                }
                static std::atomic<uint64_t> next_id{0};
                const uint64_t id = next_id.fetch_add(1);
                // Record a submission that reads src and writes dst, and defer both destructions.
                uint64_t serial = 0;
                gpu::run_frame_sync([&](gpu::Frame& f) {
                    serial = copy_frame(f, src, dst, kSize);
                    f.defer([&frame_defers] { frame_defers++; });
                    f.defer([&noop_defers] { noop_defers++; });   // a second closure of the same submission: the drain must run both
                });
                gpu::defer_destroy([&, src, dst, serial, id]() mutable {
                    const uint64_t at = gpu::poll_completed();
                    r.dev->destroy_buffer(src);
                    r.dev->destroy_buffer(dst);
                    std::lock_guard<std::mutex> lk(mu);
                    ran.push_back({id, serial, at});
                });
            }
        });
    }
    for (auto& th : ts) th.join();

    gpu::finish();
    gpu::run_frame_sync([](gpu::Frame&) {});   // retire what is left

    const int total = kThreads * kPerThread;
    CHECK_EQ(static_cast<int>(ran.size()), total);
    CHECK_EQ(frame_defers.load(), total);
    CHECK_EQ(noop_defers.load(), total);
    size_t early = 0;
    for (const Ran& x : ran)
        if (x.at < x.serial) early++;
    CHECK_MSG(early == 0, "a destructor ran before its submission completed on the timeline");
    CHECK_EQ(static_cast<int64_t>(gauge("nvn.deferred_destroy")), 0);

    tear_down(r);
    CHECK_EQ(static_cast<int64_t>(gauge("nvn.deferred_destroy")), 0);
    CHECK_EQ(r.dev->memory_stats().allocations, 0ull);   // every test buffer and the back end's own released
}

// The controller's game-frame GPU time is published when submission slots retire, a few frames behind the newest frame. The
// back end's timestamps must support a positive value on a working device, and an unsupported or absent timestamp pool must
// leave the accessor at zero (the stub and the no-qpool path).
NXTEST(game_frame_gpu_time_is_published_when_slots_retire) {
    Rig r;
    if (!bring_up(r)) {
        nxtest::skip("no Vulkan device");
        return;
    }
    Buffer src{}, dst{};
    constexpr VkDeviceSize kSize = 1ull << 20;
    if (!make_buffer(*r.dev, kSize, &src) || !make_buffer(*r.dev, kSize, &dst)) {
        CHECK_MSG(false, "the test buffers could not be made");
        tear_down(r);
        return;
    }
    const double before = gpu::game_frame_gpu_ms();
    CHECK_MSG(before == 0.0, "no frame has retired before the loop");
    // More than kSlots submissions over several simulated game frames, so the first slots retire and publish their frame sums.
    constexpr int kFrames = 12, kSubsPerFrame = 4;
    for (int frame = 0; frame < kFrames; ++frame) {
        gpu::counters().presents.fetch_add(1, std::memory_order_relaxed);
        for (int j = 0; j < kSubsPerFrame; ++j)
            gpu::run_frame_sync([&](gpu::Frame& f) { copy_frame(f, src, dst, kSize); });
    }
    const double ms = gpu::game_frame_gpu_ms();
    std::printf("    game_frame_gpu_ms (last retired frame): %.4f ms\n", ms);
    CHECK_MSG(ms > 0.0, "a retired frame with GPU work must publish a positive GPU time");
    CHECK_MSG(ms < 1000.0, "the game-frame GPU time must be bounded");
    r.dev->destroy_buffer(src);
    r.dev->destroy_buffer(dst);
    tear_down(r);
    CHECK_MSG(gpu::game_frame_gpu_ms() == 0.0, "the accessor is zero without a back end");
}
