// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER core tests: Equilibrium tiers and budgets, guest cache associativity,
// Oracle hysteresis and rollback, safety fallbacks, concurrent observation.
#include "test_framework.h"

#include <atomic>
#include <chrono>
#include <cmath>
#include <limits>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/aether.h"
#include "nxrt/aether_guest_cache.h"

NXTEST_GROUP(aether)

namespace {

using namespace nxrt::aether;

constexpr std::uint64_t kGiB = 1024ull * 1024ull * 1024ull;

Capabilities make_caps(std::uint32_t logical, std::uint32_t physical, std::uint64_t ram, bool gpu_known, bool integrated,
                       std::uint64_t vram, bool handheld = false) {
    Capabilities c;
    c.logical_cpus = logical;
    c.physical_cores = physical;
    c.system_ram_bytes = ram;
    c.system_ram_available_bytes = ram / 2;
    c.handheld = handheld;
    c.gpu_known = gpu_known;
    c.gpu_integrated = integrated;
    c.gpu_unified_memory = integrated;
    c.vram_bytes = vram;
    c.tier = classify_tier(c);
    return c;
}

FrameSample frame(double ms, double target = 60.0, int vram = 50) {
    FrameSample s;
    s.frame_ms = ms;
    s.render_ms = ms - 4.0;
    s.gpu_ms = 12.0;
    s.present_ms = 0.2;
    s.pacing_wait_ms = 4.0;
    s.target_fps = target;
    s.vram_percent = vram;
    s.shader_backlog = 0;
    return s;
}

void feed(int count, double ms, double target = 60.0, int vram = 50) {
    for (int i = 0; i < count; ++i) observe_frame(frame(ms, target, vram));
}

void f_one(::Ctx*) {}
void f_two(::Ctx*) {}
void f_three(::Ctx*) {}
void f_four(::Ctx*) {}
void f_five(::Ctx*) {}

}  // namespace

NXTEST(tier_classification_and_policy) {
    Capabilities handheld = make_caps(8, 8, 16 * kGiB, true, true, 0, true);
    CHECK_EQ(classify_tier(handheld), Tier::Handheld);
    Policy hp = compute_policy(handheld);
    CHECK_EQ(hp.background_workers, 1u);
    CHECK_EQ(hp.prewarm_queue_limit, 2500u);
    CHECK_EQ(hp.texture_prep_budget_mb, 512u);
    CHECK(hp.memory_budget_bytes > 0);
    CHECK(hp.vram_budget_bytes > 0);
    CHECK(hp.vram_budget_bytes <= hp.memory_budget_bytes);

    Capabilities igpu = make_caps(8, 4, 16 * kGiB, true, true, 0);
    CHECK_EQ(classify_tier(igpu), Tier::Integrated);
    Policy ip = compute_policy(igpu);
    CHECK_EQ(ip.background_workers, 1u);
    CHECK_EQ(ip.prewarm_queue_limit, 4000u);
    CHECK_EQ(ip.texture_prep_budget_mb, 768u);
    CHECK_EQ(ip.memory_budget_bytes, static_cast<std::uint64_t>(16 * kGiB) * 70 / 100);
    CHECK_EQ(ip.vram_budget_bytes, ip.memory_budget_bytes * 60 / 100);

    Capabilities low = make_caps(4, 2, 4 * kGiB, false, false, 0);
    CHECK_EQ(classify_tier(low), Tier::Constrained);
    Policy lp = compute_policy(low);
    CHECK_EQ(lp.background_workers, 1u);
    CHECK_EQ(lp.prewarm_queue_limit, 2500u);
    CHECK_EQ(lp.texture_prep_budget_mb, 512u);

    Capabilities balanced = make_caps(8, 4, 16 * kGiB, true, false, 6 * kGiB);
    CHECK_EQ(classify_tier(balanced), Tier::Balanced);
    Policy bp = compute_policy(balanced);
    CHECK_EQ(bp.background_workers, 2u);
    CHECK_EQ(bp.prewarm_queue_limit, 5000u);
    CHECK_EQ(bp.texture_prep_budget_mb, 1024u);
    CHECK_EQ(bp.vram_budget_bytes, static_cast<std::uint64_t>(6 * kGiB) * 80 / 100);

    Capabilities high = make_caps(16, 8, 32 * kGiB, true, false, 12 * kGiB);
    CHECK_EQ(classify_tier(high), Tier::Enthusiast);
    Policy ep = compute_policy(high);
    CHECK_EQ(ep.background_workers, 2u);

    // A strong CPU and 32 GiB RAM cannot keep the Enthusiast tier with a 4 GiB card.
    Capabilities small_vram = make_caps(16, 8, 32 * kGiB, true, false, 4 * kGiB);
    CHECK_EQ(classify_tier(small_vram), Tier::Balanced);
    CHECK_EQ(compute_policy(small_vram).vram_budget_bytes, static_cast<std::uint64_t>(4 * kGiB) * 80 / 100);

    CHECK(std::string(tier_name(Tier::Handheld)) == "Handheld");
    CHECK(std::string(tier_name(Tier::Enthusiast)) == "Enthusiast");
    CHECK(std::string(technology_status_name(TechnologyStatus::Planned)) == "planned");
    CHECK(std::string(bottleneck_name(Bottleneck::FramePacing)) == "frame pacing");
}

NXTEST(host_capabilities_detected) {
    Capabilities h = test::detect_host();
    CHECK(h.logical_cpus >= 1);
    CHECK(h.physical_cores >= 1);
    CHECK(h.physical_cores <= h.logical_cpus);
    CHECK(h.cpu_arch[0] != '\0');
    CHECK(h.logical_cpus >= 1 && static_cast<int>(h.tier) >= static_cast<int>(Tier::Constrained) &&
          static_cast<int>(h.tier) <= static_cast<int>(Tier::Handheld));
    CHECK(h.system_ram_bytes > 0);   // /proc/meminfo or sysconf on Linux, GlobalMemoryStatusEx on Windows
    CHECK(h.system_ram_available_bytes <= h.system_ram_bytes);
    CHECK(!h.gpu_known);             // no Vulkan device exists in this unit test process
}

NXTEST(guest_cache_associativity_and_capacity) {
    BasicGuestFnCache<4, 256> cache;
    CHECK_EQ(cache.entries(), static_cast<std::size_t>(1024));
    CHECK_EQ(cache.ways(), static_cast<std::size_t>(4));
    CHECK(cache.lookup(0) == nullptr);
    cache.insert(0, &f_one);
    CHECK(cache.lookup(0) == nullptr);   // address zero is never cached
    CHECK(!cache.insert(0x1000, nullptr));

    // Five addresses that all map to set 0: (u << 2) + (v << 12) with u == v gives ((addr>>2)^(addr>>12)) & 255 == 0.
    std::uint64_t b[5];
    for (std::uint64_t i = 1; i <= 5; ++i) b[i - 1] = (i << 2) + (i << 12);

    BasicGuestFnCache<1, 1024> direct;
    direct.insert(b[0], &f_one);
    direct.insert(b[1], &f_two);
    CHECK(direct.lookup(b[0]) == nullptr);   // direct-mapped: second insert evicts the first
    CHECK(direct.lookup(b[1]) == &f_two);

    cache.insert(b[0], &f_one);
    cache.insert(b[1], &f_two);
    cache.insert(b[2], &f_three);
    cache.insert(b[3], &f_four);
    CHECK(cache.lookup(b[0]) == &f_one);
    CHECK(cache.lookup(b[1]) == &f_two);
    CHECK(cache.lookup(b[2]) == &f_three);
    CHECK(cache.lookup(b[3]) == &f_four);
    cache.insert(b[4], &f_five);   // fifth entry evicts one way, never leaves a wrong mapping
    int present = 0;
    nxrt::GuestFn expected[5] = {&f_one, &f_two, &f_three, &f_four, &f_five};
    for (int i = 0; i < 5; ++i) {
        nxrt::GuestFn got = cache.lookup(b[i]);
        if (got) {
            ++present;
            CHECK(got == expected[i]);
        }
    }
    CHECK_EQ(present, 4);
    // Negative lookups on a populated set, including address zero, miss cleanly.
    const std::uint64_t absent = (100000ull << 2) + (100000ull << 12);
    CHECK(cache.lookup(absent) == nullptr);
    CHECK(cache.lookup(0) == nullptr);

    // The two-way layout keeps both colliding entries and misses cleanly.
    BasicGuestFnCache<2, 512> pair;
    pair.insert(b[0], &f_one);
    pair.insert(b[1], &f_two);
    CHECK(pair.lookup(b[0]) == &f_one);
    CHECK(pair.lookup(b[1]) == &f_two);
    CHECK(pair.lookup(absent) == nullptr);
    CHECK(pair.lookup(0) == nullptr);

    // Full capacity: 1,024 distinct addresses spread across all 256 sets.
    cache.clear();
    CHECK(cache.lookup(b[0]) == nullptr);
    for (std::uint64_t i = 0; i < 1024; ++i) {
        const std::uint64_t addr = 0x100000000ull + (i << 2);
        cache.insert(addr, (i & 1) ? &f_one : &f_two);
    }
    for (std::uint64_t i = 0; i < 1024; ++i) {
        const std::uint64_t addr = 0x100000000ull + (i << 2);
        CHECK(cache.lookup(addr) == ((i & 1) ? &f_one : &f_two));
    }
    // Refreshing a present address updates the function without using a new way.
    cache.insert(0x100000000ull, &f_three);
    CHECK(cache.lookup(0x100000000ull) == &f_three);
}

NXTEST(oracle_requires_sustained_pressure_and_rolls_back) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, false, 8 * kGiB));
    feed(300, 1000.0 / 60.0);
    Stats st = stats();
    CHECK_EQ(st.frames, static_cast<std::uint64_t>(300));
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK_EQ(st.decisions, static_cast<std::uint64_t>(0));
    CHECK_EQ(speculative_work_delay_ms(), 0u);
    CHECK(st.p95_ms > 16.0 && st.p95_ms < 17.5);
    CHECK(st.late_ratio < 0.05);
    CHECK(st.bottleneck == Bottleneck::None);

    // One short spike (half of one 120-frame window) must not trigger the controller.
    feed(15, 30.0);
    feed(150, 1000.0 / 60.0);
    st = stats();
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK_EQ(st.decisions, static_cast<std::uint64_t>(0));

    // Sustained late frames (two consecutive bad evaluation windows) raise the throttle.
    feed(90, 25.0);
    st = stats();
    CHECK(st.throttle_ms > 0);
    CHECK_EQ(st.throttle_ms, speculative_work_delay_ms());
    CHECK(st.decisions >= 1);
    CHECK(st.bottleneck == Bottleneck::FramePacing || st.bottleneck == Bottleneck::Gpu || st.bottleneck == Bottleneck::Cpu);
    CHECK(std::string(st.action).find("Oracle") != std::string::npos);

    // Recovery: two clean evaluation windows after the ring no longer holds late frames roll back.
    feed(180, 1000.0 / 60.0);
    st = stats();
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK_EQ(speculative_work_delay_ms(), 0u);
    CHECK(st.rollbacks >= 1);
    CHECK(std::string(st.action).find("rollback") != std::string::npos);
    CHECK(snapshot_json().find("\"rollbacks\"") != std::string::npos);
}

NXTEST(oracle_uses_configured_frame_cap) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, false, 8 * kGiB));
    // A game running at 60 fps with a 30 fps cap presents about every 33.3 ms. That is on time, not late.
    feed(300, 1000.0 / 30.0, 30.0);
    Stats st = stats();
    CHECK(st.target_ms > 33.0 && st.target_ms < 33.5);
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK(st.late_ratio < 0.05);
    feed(90, 40.0, 30.0);   // 40 ms is over 1.15 times 33.3 ms: sustained pressure raises throttle
    st = stats();
    CHECK(st.throttle_ms > 0);
    feed(240, 1000.0 / 30.0, 30.0);
    st = stats();
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK(st.rollbacks >= 1);
}

NXTEST(oracle_memory_pressure_triggers_and_recovers) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, false, 8 * kGiB));
    feed(90, 1000.0 / 60.0, 60.0, 95);
    Stats st = stats();
    CHECK(st.throttle_ms > 0);
    CHECK_EQ(st.throttle_ms, speculative_work_delay_ms());
    CHECK(st.bottleneck == Bottleneck::Memory);
    CHECK(st.decisions >= 1);
    const std::uint64_t decisions_at_throttle = st.decisions;
    feed(300, 1000.0 / 60.0, 60.0, 95);   // steady pressure must not keep counting decisions
    st = stats();
    CHECK_EQ(st.decisions, decisions_at_throttle);

    feed(240, 1000.0 / 60.0, 60.0, 50);   // memory pressure clears, then clean windows roll back
    st = stats();
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK_EQ(speculative_work_delay_ms(), 0u);
    CHECK(st.rollbacks >= 1);

    // If the live VRAM sampler becomes unavailable (-1), stale high pressure must not persist.
    test::reset(make_caps(8, 4, 16 * kGiB, true, false, 8 * kGiB));
    feed(90, 1000.0 / 60.0, 60.0, 95);
    CHECK(stats().throttle_ms > 0);
    feed(240, 1000.0 / 60.0, 60.0, -1);
    st = stats();
    CHECK_EQ(st.vram_percent, -1);
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK_EQ(speculative_work_delay_ms(), 0u);
    CHECK(st.rollbacks >= 1);
}

NXTEST(invalid_samples_and_disabled_fallbacks) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, true, 0));
    const Policy p = policy();
    CHECK_EQ(default_background_workers(7), static_cast<int>(p.background_workers));
    CHECK_EQ(default_prewarm_queue_limit(123), static_cast<int>(p.prewarm_queue_limit));
    CHECK_EQ(default_texture_prep_budget_mb(999), static_cast<int>(p.texture_prep_budget_mb));

    FrameSample bad;
    bad.frame_ms = 0.0;
    observe_frame(bad);
    bad.frame_ms = -5.0;
    observe_frame(bad);
    bad.frame_ms = std::numeric_limits<double>::quiet_NaN();
    observe_frame(bad);
    bad.frame_ms = 100000.0;
    observe_frame(bad);
    CHECK_EQ(stats().frames, static_cast<std::uint64_t>(0));

    feed(90, 25.0);   // raise a throttle before shutdown
    const std::uint64_t frames_before_shutdown = stats().frames;
    CHECK(stats().throttle_ms > 0);
    shutdown();
    CHECK(!initialized());
    CHECK(!enabled());
    CHECK_EQ(stats().throttle_ms, 0u);
    CHECK_EQ(default_background_workers(7), 7);
    CHECK_EQ(default_prewarm_queue_limit(123), 123);
    CHECK_EQ(default_texture_prep_budget_mb(999), 999);
    CHECK_EQ(speculative_work_delay_ms(), 0u);
    observe_frame(frame(16.67));
    CHECK_EQ(stats().frames, frames_before_shutdown);
    const std::string stopped = snapshot_json();
    CHECK(stopped.find("\"initialized\":false") != std::string::npos);
    CHECK(stopped.find("\"throttle_ms\":0") != std::string::npos);
    CHECK(stopped.find("AETHER stopped") != std::string::npos);
    test::reset();
}

NXTEST(gpu_registration_updates_tier_and_escapes_json) {
    Capabilities caps = make_caps(16, 8, 32 * kGiB, false, false, 0);
    test::reset(caps);
    CHECK_EQ(policy().background_workers, 2u);
    CHECK_EQ(capabilities().tier, Tier::Enthusiast);

    GpuInfo igpu;
    igpu.name = "Integrated \"Test\" GPU";
    igpu.vendor_id = 0x1002;
    igpu.device_id = 0x1234;
    igpu.type = 1;
    igpu.vram_bytes = 512ull << 20;
    igpu.api_version = 4200000;
    register_gpu(igpu);
    CHECK_EQ(capabilities().tier, Tier::Integrated);
    CHECK_EQ(policy().background_workers, 1u);
    CHECK_EQ(policy().prewarm_queue_limit, 4000u);
    CHECK_EQ(policy().texture_prep_budget_mb, 768u);
    CHECK(capabilities().gpu_integrated);
    CHECK_EQ(capabilities().vram_bytes, static_cast<std::uint64_t>(512ull << 20));
    const std::string json = snapshot_json();
    CHECK(json.find("Integrated \\\"Test\\\" GPU") != std::string::npos);
    CHECK(json.find("\"gpu_unified_memory\":true") != std::string::npos);

    GpuInfo dgpu;
    dgpu.name = "Discrete Test GPU";
    dgpu.type = 2;
    dgpu.vram_bytes = 12 * kGiB;
    register_gpu(dgpu);
    CHECK_EQ(capabilities().tier, Tier::Enthusiast);
    CHECK_EQ(policy().background_workers, 2u);
    CHECK(!capabilities().gpu_integrated);
    CHECK(snapshot_json().find("Discrete Test GPU") != std::string::npos);

    // A device reported without a device-local heap has no dedicated VRAM and gets unified-memory policy.
    GpuInfo no_heap;
    no_heap.name = "No Heap GPU";
    no_heap.type = 2;
    no_heap.vram_bytes = 0;
    register_gpu(no_heap);
    CHECK(capabilities().gpu_unified_memory);
    CHECK(!capabilities().gpu_integrated);
    CHECK_EQ(capabilities().tier, Tier::Integrated);
    CHECK_EQ(policy().background_workers, 1u);
    CHECK(snapshot_json().find("No Heap GPU") != std::string::npos);
}

NXTEST(zero_configuration_defaults_and_summary) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, true, 0));
    CHECK(initialized());
    CHECK(enabled());
    const std::string sum = summary();
    CHECK(sum.find("tier Integrated") != std::string::npos);
    CHECK(sum.find("AETHER test state") != std::string::npos);
    const std::string json = snapshot_json();
    CHECK(json.find("\"version\":\"1\"") != std::string::npos);
    CHECK(json.find("\"enabled\":true") != std::string::npos);
    CHECK(json.find("\"subsystems\":[") != std::string::npos);
    CHECK(json.find("\"technology\"") == std::string::npos);   // status key is "status", not an invented synonym
    CHECK_EQ(subsystem_count(), static_cast<std::size_t>(13));
    bool saw_horizon = false, saw_guest = false;
    for (std::size_t i = 0; i < subsystem_count(); ++i) {
        const SubsystemInfo& info = subsystem(i);
        CHECK(info.name && info.name[0] != '\0');
        CHECK(info.note && info.note[0] != '\0');
        if (std::string(info.name) == "Horizon") {
            saw_horizon = true;
            CHECK(info.status == TechnologyStatus::Planned);
        }
        if (std::string(info.name) == "GuestCore") {
            saw_guest = true;
            CHECK(info.status == TechnologyStatus::Implemented);
        }
    }
    CHECK(saw_horizon);
    CHECK(saw_guest);
    CHECK(subsystem(99).status == TechnologyStatus::Planned);
}

NXTEST(concurrent_observation_and_readers) {
    test::reset(make_caps(8, 4, 16 * kGiB, true, false, 8 * kGiB));
    constexpr int kWriters = 4;
    constexpr int kPerWriter = 1500;
    std::atomic<int> ready{0};
    std::vector<std::thread> writers;
    for (int t = 0; t < kWriters; ++t) {
        writers.emplace_back([&, t] {
            ++ready;
            while (ready.load() < kWriters) std::this_thread::yield();
            for (int i = 0; i < kPerWriter; ++i) {
                FrameSample s = frame(1000.0 / 60.0);
                s.frame = static_cast<std::uint64_t>(t * kPerWriter + i + 1);
                observe_frame(s);
            }
        });
    }
    std::atomic<bool> stop{false};
    std::atomic<int> reads{0};
    std::thread reader([&] {
        while (!stop.load()) {
            const std::string j = snapshot_json();
            if (j.size() > 100) ++reads;
            (void)summary();
            (void)speculative_work_delay_ms();
            (void)default_background_workers(1);
            std::this_thread::yield();
        }
    });
    for (auto& th : writers) th.join();
    stop.store(true);
    reader.join();
    CHECK(reads.load() > 0);
    Stats st = stats();
    CHECK_EQ(st.frames, static_cast<std::uint64_t>(kWriters * kPerWriter));
    CHECK_EQ(st.throttle_ms, 0u);
    CHECK(st.decisions <= 2);   // steady 60 fps must not oscillate
}
