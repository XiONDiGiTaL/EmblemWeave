// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER Benchmark Lab: deterministic component microbenchmarks.
//
// These results measure AETHER's own cache and policy paths on synthetic
// workloads. They are not gameplay FPS measurements. Real-scene comparisons
// use the existing scene_bench.py harness with a legal game dump and save.
#include "nxrt/aether.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <string>
#include <vector>

#include "nxrt/aether_guest_cache.h"

namespace nxrt::aether::bench {
namespace {

constexpr std::uint64_t kConflictFunctions = 768;
constexpr std::uint64_t kSpreadFunctions = 1500;
constexpr std::size_t kWarmup = 50000;
constexpr std::size_t kMeasure = 1000000;

void dummy_a(::Ctx*) {}
void dummy_b(::Ctx*) {}
void dummy_c(::Ctx*) {}
void dummy_d(::Ctx*) {}

GuestFn dummy_for(std::uint64_t index) {
    switch (index & 3) {
        case 0: return &dummy_a;
        case 1: return &dummy_b;
        case 2: return &dummy_c;
        default: return &dummy_d;
    }
}

struct Target {
    std::uint64_t addr = 0;
    GuestFn fn = nullptr;
};

// Models the engine's open-addressing function hash: 524,288 slots (8 MiB),
// atomic acquire loads and the same hash as dispatch.cpp. That table is the
// real structure the cache sits in front of, so both cache layouts in a
// comparison pay the same miss cost. The benchmark table holds fewer keys than
// the game table, so it is a lower bound on the miss cost.
class BackingTable {
public:
    static constexpr std::size_t kSlots = 1u << 19;
    BackingTable() : slots_(kSlots) {}
    void insert(std::uint64_t addr, GuestFn fn) {
        std::size_t h = hash(addr) & (kSlots - 1);
        while (slots_[h].addr.load(std::memory_order_relaxed)) h = (h + 1) & (kSlots - 1);
        slots_[h].fn.store(fn, std::memory_order_relaxed);
        slots_[h].addr.store(addr, std::memory_order_relaxed);
    }
    GuestFn find(std::uint64_t addr) const {
        std::size_t h = hash(addr) & (kSlots - 1);
        for (;;) {
            const std::uint64_t a = slots_[h].addr.load(std::memory_order_acquire);
            if (a == addr) return slots_[h].fn.load(std::memory_order_acquire);
            if (!a) return nullptr;
            h = (h + 1) & (kSlots - 1);
        }
    }

private:
    struct Slot {
        std::atomic<std::uint64_t> addr{0};
        std::atomic<GuestFn> fn{nullptr};
    };
    static std::size_t hash(std::uint64_t a) {
        return static_cast<std::size_t>(((a >> 2) * 0x9E3779B97F4A7C15ull) >> 24);
    }
    std::vector<Slot> slots_;
};

std::vector<Target> conflict_targets() {
    std::vector<Target> out;
    out.reserve(kConflictFunctions);
    for (std::uint64_t s = 0; s < 256; ++s) {
        for (std::uint64_t k = 0; k < 3; ++k) {
            const std::uint64_t v = k;
            const std::uint64_t u = s ^ v;
            const std::uint64_t addr = 0x100000000ull + (u << 2) + (v << 12);
            out.push_back({addr, dummy_for(out.size())});
        }
    }
    return out;
}

std::vector<Target> spread_targets() {
    std::vector<Target> out;
    out.reserve(kSpreadFunctions);
    std::uint64_t state = 0x9E3779B97F4A7C15ull;
    for (std::uint64_t i = 0; i < kSpreadFunctions; ++i) {
        state = state * 6364136223846793005ull + 1442695040888963407ull;
        const std::uint64_t addr = 0x200000000ull + ((state >> 24) << 2);
        bool duplicate = false;
        for (const Target& t : out) {
            if (t.addr == addr) {
                duplicate = true;
                break;
            }
        }
        if (duplicate) {
            --i;
            continue;
        }
        out.push_back({addr, dummy_for(i)});
    }
    return out;
}

std::vector<std::size_t> make_sequence(std::size_t count, std::size_t hot_count) {
    std::vector<std::size_t> out;
    out.reserve(count);
    std::uint64_t state = 0xD1B54A32D192ED03ull;
    for (std::size_t i = 0; i < count; ++i) {
        state = state * 6364136223846793005ull + 1442695040888963407ull;
        const std::size_t r = static_cast<std::size_t>((state >> 32) % hot_count);
        out.push_back(r);
    }
    return out;
}

template <class Cache>
CacheResult measure(const char* layout, const std::vector<Target>& targets, const std::vector<std::size_t>& sequence, BackingTable& table) {
    CacheResult result;
    result.layout = layout;
    Cache cache;
    bool correct = true;
    // Untimed warm-up fills the cache before the measured segment.
    for (std::size_t i = 0; i < kWarmup; ++i) {
        const Target& t = targets[sequence[i]];
        GuestFn fn = cache.lookup(t.addr);
        if (!fn) {
            fn = table.find(t.addr);
            if (fn) cache.insert(t.addr, fn);
        }
    }
    // Timed measured segment: every request is counted and every returned
    // function pointer is verified. Misses include the modeled backing-table
    // lookup and insert, so ns_per_lookup is the full cost of this layout.
    const auto t0 = std::chrono::steady_clock::now();
    std::uint64_t hits = 0;
    for (std::size_t i = kWarmup; i < sequence.size(); ++i) {
        const Target& t = targets[sequence[i]];
        GuestFn fn = cache.lookup(t.addr);
        const bool cache_hit = fn != nullptr;
        if (!fn) {
            fn = table.find(t.addr);
            if (fn) cache.insert(t.addr, fn);
        }
        if (cache_hit) ++hits;
        if (fn != t.fn) correct = false;
    }
    const auto t1 = std::chrono::steady_clock::now();
    const double full_ns = std::chrono::duration<double, std::nano>(t1 - t0).count();
    result.lookups = sequence.size() > kWarmup ? static_cast<std::uint64_t>(sequence.size() - kWarmup) : 0;
    result.hits = hits;
    result.misses = result.lookups - hits;
    result.hit_rate = result.lookups ? static_cast<double>(result.hits) / static_cast<double>(result.lookups) : 0.0;
    result.ns_per_lookup = result.lookups ? full_ns / static_cast<double>(result.lookups) : 0.0;
    result.correct = correct;
    return result;
}

void run_cache_family(const std::vector<Target>& targets, std::size_t hot_count, CacheResult& direct, CacheResult& two_way, CacheResult& four_way) {
    BackingTable table;
    for (const Target& t : targets) table.insert(t.addr, t.fn);
    const std::vector<std::size_t> sequence = make_sequence(kWarmup + kMeasure, hot_count);
    direct = measure<BasicGuestFnCache<1, 1024>>("direct-mapped 1024", targets, sequence, table);
    two_way = measure<BasicGuestFnCache<2, 512>>("2-way 512 sets", targets, sequence, table);
    four_way = measure<BasicGuestFnCache<4, 256>>("4-way 256 sets (AETHER)", targets, sequence, table);
}

}  // namespace

Report run() {
    Report r;
    r.capabilities = test::detect_host();
    r.policy = compute_policy(r.capabilities);

    const std::vector<Target> conflict = conflict_targets();
    run_cache_family(conflict, conflict.size(), r.conflict_direct, r.conflict_two_way, r.conflict_four_way);
    const std::vector<Target> spread = spread_targets();
    run_cache_family(spread, 350, r.spread_direct, r.spread_two_way, r.spread_four_way);

    // Oracle overhead and policy transitions over a deterministic frame trace.
    Capabilities caps = r.capabilities;
    if (caps.logical_cpus == 0) {
        caps.logical_cpus = 8;
        caps.physical_cores = 4;
        caps.system_ram_bytes = 16ull << 30;
    }
    test::reset(caps);
    const auto t0 = std::chrono::steady_clock::now();
    FrameSample sample;
    sample.target_fps = 60.0;
    sample.gpu_ms = 12.0;
    sample.present_ms = 0.2;
    sample.vram_percent = 50;
    sample.shader_backlog = 0;
    std::uint64_t f = 0;
    auto feed = [&](int count, double frame_ms) {
        sample.frame_ms = frame_ms;
        sample.render_ms = frame_ms - 4.0;
        sample.pacing_wait_ms = 4.0;
        for (int i = 0; i < count; ++i) {
            sample.frame = ++f;
            observe_frame(sample);
        }
    };
    feed(1200, 1000.0 / 60.0);   // calm baseline
    feed(1200, 25.0);            // sustained late frames: Oracle raises throttle
    feed(1200, 1000.0 / 60.0);   // recovery: Oracle rolls the throttle back
    const auto t1 = std::chrono::steady_clock::now();
    const Stats st = stats();
    r.oracle_frames = st.frames;
    r.oracle_decisions = st.decisions;
    r.oracle_rollbacks = st.rollbacks;
    const double ns = std::chrono::duration<double, std::nano>(t1 - t0).count();
    r.oracle_ns_per_frame = st.frames ? ns / static_cast<double>(st.frames) : 0.0;
    return r;
}

std::string report_json(const Report& r) {
    char buf[4096];
    auto write_result = [&](const char* name, const CacheResult& c) {
        std::snprintf(buf, sizeof buf,
                      "\"%s\":{\"layout\":\"%s\",\"lookups\":%llu,\"hits\":%llu,\"misses\":%llu,\"hit_rate\":%.6f,\"ns_per_lookup\":%.4f,\"correct\":%s}",
                      name, c.layout, static_cast<unsigned long long>(c.lookups), static_cast<unsigned long long>(c.hits),
                      static_cast<unsigned long long>(c.misses), c.hit_rate, c.ns_per_lookup, c.correct ? "true" : "false");
        return std::string(buf);
    };
    std::string o = "{";
    o += "\"version\":\"" + std::string(kVersion) + "\",";
    o += "\"scope\":\"synthetic component microbenchmark; not gameplay FPS\",";
    o += "\"hardware\":{\"logical_cpus\":" + std::to_string(r.capabilities.logical_cpus) +
         ",\"physical_cores\":" + std::to_string(r.capabilities.physical_cores) +
         ",\"system_ram_bytes\":" + std::to_string(r.capabilities.system_ram_bytes) +
         ",\"vram_bytes\":" + std::to_string(r.capabilities.vram_bytes) +
         ",\"tier\":\"" + tier_name(r.capabilities.tier) + "\"},";
    o += "\"conflict_cache\":{";
    o += write_result("direct", r.conflict_direct) + ",";
    o += write_result("two_way", r.conflict_two_way) + ",";
    o += write_result("four_way", r.conflict_four_way) + "},";
    o += "\"spread_cache\":{";
    o += write_result("direct", r.spread_direct) + ",";
    o += write_result("two_way", r.spread_two_way) + ",";
    o += write_result("four_way", r.spread_four_way) + "},";
    std::snprintf(buf, sizeof buf,
                  "\"oracle\":{\"frames\":%llu,\"ns_per_frame\":%.4f,\"decisions\":%llu,\"rollbacks\":%llu},\"policy\":{\"background_workers\":%u,\"prewarm_queue_limit\":%u,\"texture_prep_budget_mb\":%u}}",
                  static_cast<unsigned long long>(r.oracle_frames), r.oracle_ns_per_frame, static_cast<unsigned long long>(r.oracle_decisions),
                  static_cast<unsigned long long>(r.oracle_rollbacks), r.policy.background_workers, r.policy.prewarm_queue_limit,
                  r.policy.texture_prep_budget_mb);
    o += buf;
    return o;
}

bool write_report_json(const Report& report, const std::string& path) {
    std::ofstream f(path, std::ios::binary | std::ios::trunc);
    if (!f) return false;
    f << report_json(report) << "\n";
    return static_cast<bool>(f);
}

}  // namespace nxrt::aether::bench
