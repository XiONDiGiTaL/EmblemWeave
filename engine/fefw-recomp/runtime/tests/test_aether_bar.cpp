// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER BAR Intelligence tests: capability model, ReBAR limitations, memory
// type selection, fallbacks, allocation lifetime, telemetry and Oracle policy.
#include "test_framework.h"

#include <cmath>
#include <string>

#include "nxrt/aether.h"
#include "nxrt/aether_bar.h"

NXTEST_GROUP(aether_bar)

namespace {

using namespace nxrt::aether;

constexpr std::uint64_t kGiB = 1024ull * 1024ull * 1024ull;
constexpr std::uint64_t kMiB = 1024ull * 1024ull;

BarCapabilities make_caps(bool coherent_vram = true, bool with_host_coherent = true, bool unified = false,
                          std::uint64_t vram = 12 * kGiB) {
    BarCapabilities c;
    c.detected = true;
    c.source[0] = '\0';
    std::snprintf(c.source, sizeof c.source, "test-memory-properties2");
    c.heap_count = 2;
    c.heaps[0].size_bytes = vram;
    c.heaps[0].device_local = true;
    c.heaps[1].size_bytes = 32 * kGiB;
    c.heaps[1].device_local = false;
    c.memory_type_count = 3;
    c.memory_types[0].heap_index = 0;
    c.memory_types[0].flags = kBarHostVisible | kBarDeviceLocal | (coherent_vram ? kBarHostCoherent : 0);
    c.memory_types[1].heap_index = 1;
    c.memory_types[1].flags = kBarHostVisible | (with_host_coherent ? kBarHostCoherent : 0);
    c.memory_types[2].heap_index = 1;
    c.memory_types[2].flags = kBarHostVisible | kBarHostCached | (with_host_coherent ? kBarHostCoherent : 0);
    c.host_visible = true;
    c.host_coherent = coherent_vram || with_host_coherent;
    c.host_cached = true;
    c.cpu_visible_vram = true;
    c.cpu_visible_vram_coherent = coherent_vram;
    c.unified_memory = unified;
    c.direct_memory_type = 0;
    c.host_memory_type = with_host_coherent ? 1 : kBarInvalidType;
    c.readback_memory_type = 2;
    c.non_coherent_atom_bytes = 256;
    return c;
}

BarRequest upload_request(std::uint64_t bytes) {
    BarRequest r;
    r.size_bytes = bytes;
    r.host_write = true;
    r.gpu_read = true;
    r.persistent_cpu_access = true;
    r.dynamic = true;
    return r;
}

BarRequest texture_request(std::uint64_t bytes, bool staging = false) {
    BarRequest r;
    r.size_bytes = bytes;
    r.host_write = true;
    r.gpu_read = true;
    r.persistent_cpu_access = true;
    r.texture = true;
    r.staging = staging;
    return r;
}

FrameSample frame(double ms, int vram) {
    FrameSample s;
    s.frame_ms = ms;
    s.gpu_ms = 5.0;
    s.pacing_wait_ms = 1.0;
    s.target_fps = 60.0;
    s.vram_percent = vram;
    return s;
}

}  // namespace

NXTEST(capability_model_keeps_rebar_claim_separate) {
    nxrt::aether::test::reset();
    BarCapabilities caps = make_caps();
    CHECK_EQ(bar_direct_limit_bytes(caps), kBarDirectMaxBytes);
    CHECK(!caps.rebar_claimed);
    CHECK(caps.cpu_visible_vram);
    CHECK(caps.cpu_visible_vram_coherent);

    BarDecision d = plan_bar(caps, upload_request(64 * 1024));
    CHECK(d.strategy == MemoryStrategy::DirectBar);
    CHECK_EQ(d.memory_type, 0u);
    CHECK(d.persistent_map);
    CHECK(d.coherent);
    CHECK(!d.flush_required);
    CHECK_EQ(d.atom_bytes, 256u);
    CHECK(std::string(d.reason).find("coherent") != std::string::npos);

    // Vulkan memory flags never turn into a ReBAR claim in the model.
    register_bar_capabilities(caps);
    CHECK(!bar_capabilities().rebar_claimed);
    CHECK(bar_direct_available());
    CHECK(snapshot_json().find("\"rebar_claimed\":false") != std::string::npos);
    CHECK(snapshot_json().find("\"rebar_status\":\"not-claimed\"") != std::string::npos);

    // Small cards get a lower direct threshold; larger buffers use host memory.
    BarCapabilities four_gib = make_caps(true, true, false, 4 * kGiB);
    CHECK_EQ(bar_direct_limit_bytes(four_gib), 8 * kMiB);
    CHECK(plan_bar(four_gib, upload_request(4 * kMiB)).strategy == MemoryStrategy::DirectBar);
    BarDecision large_small_card = plan_bar(four_gib, upload_request(16 * kMiB));
    CHECK(large_small_card.strategy == MemoryStrategy::HostSystem);
    CHECK(large_small_card.coherent);

    BarDecision large = plan_bar(caps, upload_request(32 * kMiB));
    CHECK(large.strategy == MemoryStrategy::HostSystem);
    CHECK_EQ(large.memory_type, 1u);
}

NXTEST(strategy_selection_for_textures_staging_readback_and_gpu_local) {
    BarCapabilities caps = make_caps();
    BarDecision texture = plan_bar(caps, texture_request(64 * 1024));
    CHECK(texture.strategy == MemoryStrategy::Staging);
    CHECK_EQ(texture.memory_type, 1u);
    CHECK(!texture.flush_required);

    BarDecision staging = plan_bar(caps, texture_request(4 * kMiB, true));
    CHECK(staging.strategy == MemoryStrategy::Staging);

    BarRequest readback;
    readback.size_bytes = 1 * kMiB;
    readback.host_read = true;
    readback.gpu_write = true;
    readback.persistent_cpu_access = true;
    BarDecision rb = plan_bar(caps, readback);
    CHECK(rb.strategy == MemoryStrategy::ReadbackHost);
    CHECK_EQ(rb.memory_type, 2u);
    CHECK(rb.coherent);

    BarRequest gpu_only;
    gpu_only.size_bytes = 128 * kMiB;
    gpu_only.gpu_read = true;
    gpu_only.gpu_write = true;
    BarDecision gpu = plan_bar(caps, gpu_only);
    CHECK(gpu.strategy == MemoryStrategy::GpuLocal);

    // Unified memory is CPU-visible by architecture, not a BAR placement win.
    BarCapabilities unified = make_caps(true, true, true, 0);
    BarDecision integrated = plan_bar(unified, upload_request(64 * 1024));
    CHECK(integrated.strategy == MemoryStrategy::HostSystem);
    CHECK_EQ(bar_direct_limit_bytes(unified), 0u);
}

NXTEST(fallbacks_without_rebar_noncoherent_or_optional_extensions) {
    nxrt::aether::test::reset();
    // No CPU-visible device-local memory: conventional coherent host memory.
    BarCapabilities no_bar = make_caps();
    no_bar.cpu_visible_vram = false;
    no_bar.cpu_visible_vram_coherent = false;
    no_bar.memory_types[0].flags = kBarHostVisible;   // system memory only
    no_bar.direct_memory_type = kBarInvalidType;
    BarDecision d = plan_bar(no_bar, upload_request(64 * 1024));
    CHECK(d.strategy == MemoryStrategy::HostSystem);
    CHECK_EQ(d.memory_type, 1u);
    CHECK_EQ(bar_direct_limit_bytes(no_bar), 0u);

    // A CPU-visible VRAM type that is not host-coherent must not receive
    // unflushed mapped writes. Coherent host memory is the safe placement.
    BarCapabilities noncoherent = make_caps(false, true);
    BarDecision nc = plan_bar(noncoherent, upload_request(64 * 1024));
    CHECK(nc.strategy == MemoryStrategy::HostSystem);
    CHECK(nc.coherent);
    CHECK(std::string(nc.reason).find("coherent") != std::string::npos);

    // If no coherent host fallback exists either, leave the existing path alone.
    BarCapabilities no_coherent = make_caps(false, false);
    BarDecision nc_none = plan_bar(no_coherent, upload_request(64 * 1024));
    CHECK(nc_none.strategy == MemoryStrategy::Fallback);
    CHECK(std::string(nc_none.reason).find("not host coherent") != std::string::npos);
    CHECK(plan_bar(no_coherent, texture_request(64 * 1024)).strategy == MemoryStrategy::Fallback);

    // Static uploads (written once or infrequently) do not use direct BAR placement.
    BarRequest static_upload = upload_request(64 * 1024);
    static_upload.dynamic = false;
    CHECK(plan_bar(make_caps(), static_upload).strategy == MemoryStrategy::HostSystem);

    // Registering raw memory types derives placement/coherence fields in one place.
    BarCapabilities raw = make_caps();
    raw.host_visible = raw.host_coherent = raw.host_cached = false;
    raw.cpu_visible_vram = raw.cpu_visible_vram_coherent = false;
    raw.direct_memory_type = kBarInvalidType;
    raw.host_memory_type = kBarInvalidType;
    raw.readback_memory_type = kBarInvalidType;
    register_bar_capabilities(raw);
    const BarCapabilities derived = bar_capabilities();
    CHECK(derived.host_visible);
    CHECK(derived.host_coherent);
    CHECK(derived.host_cached);
    CHECK(derived.cpu_visible_vram);
    CHECK(derived.cpu_visible_vram_coherent);
    CHECK_EQ(derived.direct_memory_type, 0u);
    CHECK_EQ(derived.host_memory_type, 1u);
    CHECK_EQ(derived.readback_memory_type, 2u);
    CHECK(!derived.unified_memory);
    CHECK(!derived.rebar_claimed);

    // Missing optional extensions are represented by false flags and zero data.
    BarCapabilities minimal = make_caps();
    minimal.memory_budget_available = false;
    minimal.pci_bus_info_available = false;
    minimal.memory_priority_available = false;
    minimal.pageable_device_local_available = false;
    minimal.buffer_device_address_available = false;
    BarDecision minimal_decision = plan_bar(minimal, upload_request(64 * 1024));
    CHECK(minimal_decision.strategy == MemoryStrategy::DirectBar);

    BarCapabilities undetected;
    CHECK(plan_bar(undetected, upload_request(64 * 1024)).strategy == MemoryStrategy::Fallback);

    // Budget pressure removes direct placement even with coherent VRAM.
    BarCapabilities tight = make_caps();
    tight.memory_budget_available = true;
    tight.heaps[0].budget_bytes = 8 * kGiB;
    tight.heaps[0].usage_bytes = 8 * kGiB;   // 100 percent of budget
    register_bar_capabilities(tight);
    BarDecision tight_decision = bar_choose(upload_request(64 * 1024));
    CHECK(tight_decision.strategy == MemoryStrategy::HostSystem);
    CHECK(std::string(tight_decision.reason).find("pressure") != std::string::npos);
}

NXTEST(allocation_lifetime_flush_and_json_telemetry) {
    nxrt::aether::test::reset();
    BarCapabilities caps = make_caps();
    caps.memory_budget_available = true;
    caps.pci_bus_info_available = true;
    caps.pci_domain = 0;
    caps.pci_bus = 3;
    caps.pci_device = 0;
    caps.pci_function = 0;
    caps.heaps[0].budget_bytes = 10 * kGiB;
    caps.heaps[0].usage_bytes = 2 * kGiB;
    register_bar_capabilities(caps);

    BarDecision d = bar_choose(upload_request(1 * kMiB));
    CHECK(d.strategy == MemoryStrategy::DirectBar);
    bar_record_allocation(d.strategy, 1 * kMiB);
    bar_record_allocation(MemoryStrategy::Staging, 2 * kMiB);
    BarStats st = bar_stats();
    CHECK_EQ(st.allocations, 2u);
    CHECK_EQ(st.direct_allocations, 1u);
    CHECK_EQ(st.direct_active_count, 1u);
    CHECK_EQ(st.direct_active_bytes, 1 * kMiB);
    CHECK_EQ(st.staging_active_bytes, 2 * kMiB);

    bar_record_release(MemoryStrategy::DirectBar, 1 * kMiB);
    bar_record_release(MemoryStrategy::Staging, 2 * kMiB);
    st = bar_stats();
    CHECK_EQ(st.direct_active_count, 0u);
    CHECK_EQ(st.direct_active_bytes, 0u);
    CHECK_EQ(st.staging_active_bytes, 0u);

    bar_record_flush(4096);
    bar_record_invalidate(8192);
    st = bar_stats();
    CHECK_EQ(st.flush_calls, 1u);
    CHECK_EQ(st.flush_bytes, 4096u);
    CHECK_EQ(st.invalidate_calls, 1u);
    CHECK_EQ(st.invalidate_bytes, 8192u);

    BarTransferSample sample;
    sample.category = TransferCategory::TextureUpload;
    sample.strategy = MemoryStrategy::Staging;
    sample.bytes = 1 * kMiB;
    sample.cpu_ns = 500000;
    sample.batched = true;
    bar_record_transfer(sample);
    st = bar_stats();
    CHECK_EQ(st.transfers, 1u);
    CHECK_EQ(st.transfer_bytes, 1 * kMiB);
    CHECK_EQ(st.texture_transfers, 1u);
    CHECK_EQ(st.batched_transfers, 1u);
    CHECK_EQ(st.texture_upload.transfers, 1u);

    const std::string json = snapshot_json();
    CHECK(json.find("\"bar\":{") != std::string::npos);
    CHECK(json.find("\"direct_active_bytes\":0") != std::string::npos);
    CHECK(json.find("\"pci_bus\":3") != std::string::npos);
    CHECK(json.find("\"memory_budget_available\":true") != std::string::npos);
    CHECK(json.find("\"texture_transfers\":1") != std::string::npos);
    CHECK(json.find("\"rebar_claimed\":false") != std::string::npos);
    CHECK(summary().find("BAR direct") != std::string::npos);
    bool saw_vault = false, saw_gpu = false, saw_texture = false, saw_stream = false, saw_oracle = false;
    for (std::size_t i = 0; i < subsystem_count(); ++i) {
        const SubsystemInfo& info = subsystem(i);
        CHECK(info.note && info.note[0] != '\0');
        if (std::string(info.name) == "Vault") saw_vault = std::string(info.note).find("BAR") != std::string::npos;
        if (std::string(info.name) == "GPU Intelligence") saw_gpu = std::string(info.note).find("BAR") != std::string::npos;
        if (std::string(info.name) == "TextureCore") saw_texture = std::string(info.note).find("BAR") != std::string::npos;
        if (std::string(info.name) == "Stream") saw_stream = std::string(info.note).find("BAR") != std::string::npos;
        if (std::string(info.name) == "Oracle") saw_oracle = std::string(info.note).find("BAR") != std::string::npos;
    }
    CHECK(saw_vault);
    CHECK(saw_gpu);
    CHECK(saw_texture);
    CHECK(saw_stream);
    CHECK(saw_oracle);
}

NXTEST(oracle_pressure_and_measured_rollback) {
    nxrt::aether::test::reset();
    register_bar_capabilities(make_caps());
    CHECK(bar_choose(upload_request(64 * 1024)).strategy == MemoryStrategy::DirectBar);

    // Two AETHER memory-pressure evaluation windows suppress direct placement.
    for (int i = 0; i < 90; ++i) observe_frame(frame(1000.0 / 60.0, 95));
    BarStats pressured = bar_stats();
    CHECK(pressured.pressure_suppressed);
    CHECK(!pressured.direct_allowed);
    CHECK(pressured.rollbacks >= 1);
    BarDecision suppressed = bar_choose(upload_request(64 * 1024));
    CHECK(suppressed.strategy == MemoryStrategy::HostSystem);
    CHECK(std::string(suppressed.reason).find("pressure") != std::string::npos);

    // Two calm windows make direct placement available again.
    for (int i = 0; i < 90; ++i) observe_frame(frame(1000.0 / 60.0, 50));
    BarStats recovered = bar_stats();
    CHECK(!recovered.pressure_suppressed);
    CHECK(recovered.direct_allowed);
    CHECK(recovered.oracle_decisions > pressured.oracle_decisions);
    CHECK(bar_choose(upload_request(64 * 1024)).strategy == MemoryStrategy::DirectBar);

    // Measured feedback: direct writes materially slower than staging for the
    // same workload category cause a conservative session rollback.
    BarTransferSample direct_slow;
    direct_slow.category = TransferCategory::DynamicBuffer;
    direct_slow.strategy = MemoryStrategy::DirectBar;
    direct_slow.bytes = 1 * kMiB;
    direct_slow.cpu_ns = 10 * 1000 * 1000;   // 10 ns/byte
    BarTransferSample staging_fast;
    staging_fast.category = TransferCategory::DynamicBuffer;
    staging_fast.strategy = MemoryStrategy::Staging;
    staging_fast.bytes = 1 * kMiB;
    staging_fast.cpu_ns = 1 * 1000 * 1000;   // 1 ns/byte
    for (int i = 0; i < 8; ++i) bar_record_transfer(direct_slow);
    BarStats before = bar_stats();
    CHECK(!before.measurement_rollback);
    CHECK(before.transfers >= 8u);
    for (int i = 0; i < 8; ++i) bar_record_transfer(staging_fast);
    BarStats rolled_back = bar_stats();
    CHECK(rolled_back.measurement_rollback);
    CHECK(!rolled_back.direct_allowed);
    CHECK(rolled_back.rollbacks > recovered.rollbacks);
    CHECK(rolled_back.direct_ns_per_byte > rolled_back.staging_ns_per_byte);
    BarDecision after_rollback = bar_choose(upload_request(64 * 1024));
    CHECK(after_rollback.strategy == MemoryStrategy::HostSystem);
    CHECK(std::string(after_rollback.reason).find("rollback") != std::string::npos);
    CHECK(snapshot_json().find("\"measurement_rollback\":true") != std::string::npos);
}

NXTEST(direct_active_budget_caps_total_placement) {
    nxrt::aether::test::reset();
    register_bar_capabilities(make_caps());
    bar_record_allocation(MemoryStrategy::DirectBar, kBarDirectActiveMaxBytes);
    BarDecision capped = bar_choose(upload_request(64 * 1024));
    CHECK(capped.strategy == MemoryStrategy::HostSystem);
    CHECK(std::string(capped.reason).find("budget") != std::string::npos);
    CHECK(bar_choose(texture_request(64 * 1024)).strategy == MemoryStrategy::Staging);
    bar_record_release(MemoryStrategy::DirectBar, kBarDirectActiveMaxBytes);
    CHECK(bar_choose(upload_request(64 * 1024)).strategy == MemoryStrategy::DirectBar);
}

NXTEST(disabled_and_shutdown_paths_return_to_existing_allocator) {
    nxrt::aether::test::reset();
    register_bar_capabilities(make_caps());
    CHECK(bar_active());
    CHECK(bar_direct_available());
    shutdown();
    CHECK(!bar_active());
    CHECK(!bar_direct_available());
    BarDecision d = bar_choose(upload_request(64 * 1024));
    CHECK(d.strategy == MemoryStrategy::Fallback);
    const BarStats before = bar_stats();
    bar_record_allocation(MemoryStrategy::DirectBar, 4096);
    bar_record_release(MemoryStrategy::DirectBar, 4096);
    const BarStats after = bar_stats();
    CHECK_EQ(after.allocations, before.allocations);
    CHECK_EQ(after.direct_active_bytes, before.direct_active_bytes);
    nxrt::aether::test::reset();
}
