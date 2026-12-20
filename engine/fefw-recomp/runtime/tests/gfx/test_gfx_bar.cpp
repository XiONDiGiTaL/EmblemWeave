// SPDX-License-Identifier: GPL-3.0-or-later
// Vulkan device integration for AETHER BAR Intelligence: real memory type
// detection, VMA strategy application, lifetime counters, and pressure fallback.
#include <cstring>
#include <string>

#include "nxrt/aether.h"
#include "nxrt/aether_bar.h"
#include "nxrt/gfx.h"
#include "test_framework.h"

NXTEST_GROUP(gfx_bar)

namespace {

nxrt::aether::FrameSample pressure_frame(int vram_percent) {
    nxrt::aether::FrameSample s;
    s.frame_ms = 1000.0 / 60.0;
    s.gpu_ms = 5.0;
    s.pacing_wait_ms = 1.0;
    s.target_fps = 60.0;
    s.vram_percent = vram_percent;
    return s;
}

}  // namespace

NXTEST(real_device_bar_allocation_lifetime_and_pressure) {
    using namespace nxrt;
    aether::test::reset();
    gfx::DeviceDesc desc;
    desc.headless = 1;
    desc.validation = 0;
    std::string err;
    auto dev = gfx::Device::create(desc, &err);
    REQUIRE(dev != nullptr);

    const aether::BarCapabilities caps = aether::bar_capabilities();
    CHECK(caps.detected);
    CHECK(!caps.rebar_claimed);
    CHECK(caps.rebar_claimed == false);

    gfx::Buffer upload, stat, staging, readback;
    CHECK(dev->create_buffer(64 * 1024, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, gfx::MemoryUse::Upload, &upload, "gfx bar upload") ==
          VK_SUCCESS);
    CHECK(dev->create_buffer(64 * 1024, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, gfx::MemoryUse::UploadStatic, &stat, "gfx bar static") ==
          VK_SUCCESS);
    CHECK(dev->create_buffer(64 * 1024, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, gfx::MemoryUse::Staging, &staging, "gfx bar staging") ==
          VK_SUCCESS);
    if (!upload || !stat || !staging) {
        aether::shutdown();
        return;
    }

    const bool can_direct = aether::bar_direct_available();
    CHECK(upload.mapped != nullptr);
    CHECK(upload.host_coherent);
    CHECK(can_direct ? upload.aether_strategy == aether::MemoryStrategy::DirectBar
                     : upload.aether_strategy != aether::MemoryStrategy::DirectBar);
    CHECK(stat.aether_strategy != aether::MemoryStrategy::DirectBar);
    CHECK(staging.aether_strategy != aether::MemoryStrategy::DirectBar);
    if (caps.host_memory_type != aether::kBarInvalidType) {
        CHECK(stat.aether_strategy == aether::MemoryStrategy::HostSystem);
        CHECK(staging.aether_strategy == aether::MemoryStrategy::Staging);
    }

    CHECK(dev->create_buffer(64 * 1024, VK_BUFFER_USAGE_TRANSFER_DST_BIT, gfx::MemoryUse::Readback, &readback, "gfx bar readback") ==
          VK_SUCCESS);
    if (readback) {
        CHECK(readback.mapped != nullptr);
        CHECK(readback.aether_strategy != aether::MemoryStrategy::DirectBar);
        dev->invalidate_buffer(readback);
    }

    std::memset(upload.mapped, 0x5a, 4096);
    dev->flush_buffer(upload);
    const aether::BarStats busy = aether::bar_stats();
    CHECK_EQ(busy.direct_active_count, upload.aether_strategy == aether::MemoryStrategy::DirectBar ? 1ull : 0ull);
    CHECK(busy.allocations >= 4u);
    CHECK_EQ(busy.staging_active_bytes, 64ull * 1024ull);
    CHECK(busy.flush_calls >= 1u);
    CHECK(busy.invalidate_calls >= 1u);

    dev->destroy_buffer(upload);
    dev->destroy_buffer(stat);
    dev->destroy_buffer(staging);
    dev->destroy_buffer(readback);
    const aether::BarStats done = aether::bar_stats();
    CHECK_EQ(done.direct_active_count, 0u);
    CHECK_EQ(done.direct_active_bytes, 0u);
    CHECK_EQ(done.staging_active_bytes, 0u);

    if (can_direct) {
        gfx::Buffer calm_direct;
        CHECK(dev->create_buffer(4096, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, gfx::MemoryUse::Upload, &calm_direct, "gfx bar calm") == VK_SUCCESS);
        CHECK(calm_direct.aether_strategy == aether::MemoryStrategy::DirectBar);
        if (calm_direct) dev->destroy_buffer(calm_direct);

        for (int i = 0; i < 90; ++i) aether::observe_frame(pressure_frame(95));
        gfx::Buffer pressured;
        CHECK(dev->create_buffer(4096, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, gfx::MemoryUse::Upload, &pressured, "gfx bar pressured") == VK_SUCCESS);
        CHECK(pressured.aether_strategy != aether::MemoryStrategy::DirectBar);
        if (pressured) dev->destroy_buffer(pressured);

        for (int i = 0; i < 90; ++i) aether::observe_frame(pressure_frame(50));
        gfx::Buffer restored;
        CHECK(dev->create_buffer(4096, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, gfx::MemoryUse::Upload, &restored, "gfx bar restored") == VK_SUCCESS);
        CHECK(restored.aether_strategy == aether::MemoryStrategy::DirectBar);
        if (restored) dev->destroy_buffer(restored);
    }
    CHECK_EQ(aether::bar_stats().direct_active_bytes, 0u);
    aether::shutdown();
}
