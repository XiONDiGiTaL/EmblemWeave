// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER BAR Intelligence: memory capability model, deterministic placement
// policy, transfer telemetry and conservative Oracle feedback. The Vulkan
// device layer remains the sole VMA owner; this module only plans and records.
#include "nxrt/aether_bar.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <mutex>
#include <sstream>
#include <string>

#include "aether_internal.h"
#include "nxrt/gauge.h"
#include "nxrt/log.h"

namespace nxrt::aether {
namespace {

constexpr const char* kTag = "aether";
constexpr std::uint64_t kGiB = 1024ull * 1024ull * 1024ull;

struct State {
    std::mutex mu;
    bool enabled = false;
    bool log = false;
    BarCapabilities caps;
    BarStats stats;
    bool pressure_suppressed = false;
    bool measurement_rollback = false;
    int pressure_windows = 0;
    int calm_windows = 0;
    std::uint64_t direct_sample_ns = 0, direct_sample_bytes = 0, direct_sample_count = 0;
    std::uint64_t staging_sample_ns = 0, staging_sample_bytes = 0, staging_sample_count = 0;
};

State& state() {
    static State s;
    return s;
}

bool type_has(const BarCapabilities& caps, std::uint32_t type, std::uint32_t flag) {
    return type < caps.memory_type_count && type < kBarMaxMemoryTypes &&
           (caps.memory_types[type].flags & flag) != 0;
}

bool type_usable(const BarCapabilities& caps, std::uint32_t type, std::uint32_t required_flags) {
    if (type >= caps.memory_type_count || type >= kBarMaxMemoryTypes) return false;
    const std::uint32_t flags = caps.memory_types[type].flags;
    return (flags & required_flags) == required_flags && !(flags & kBarProtected);
}

BarDecision fallback_decision(const char* reason) {
    BarDecision d;
    d.strategy = MemoryStrategy::Fallback;
    d.reason = reason;
    return d;
}

void update_policy_flags(State& s) {
    s.stats.pressure_suppressed = s.pressure_suppressed;
    s.stats.measurement_rollback = s.measurement_rollback;
    s.stats.direct_allowed = !s.pressure_suppressed && !s.measurement_rollback;
    if (s.direct_sample_bytes > 0)
        s.stats.direct_ns_per_byte = static_cast<double>(s.direct_sample_ns) / static_cast<double>(s.direct_sample_bytes);
    if (s.staging_sample_bytes > 0)
        s.stats.staging_ns_per_byte = static_cast<double>(s.staging_sample_ns) / static_cast<double>(s.staging_sample_bytes);
}

BarCategoryStats& category_stats(State& s, TransferCategory category) {
    switch (category) {
        case TransferCategory::DynamicBuffer: return s.stats.dynamic_buffer;
        case TransferCategory::TextureUpload: return s.stats.texture_upload;
        case TransferCategory::Readback: return s.stats.readback;
        case TransferCategory::Other:
        default: return s.stats.other;
    }
}

void evaluate_measurement_locked(State& s) {
    if (s.measurement_rollback) return;
    if (s.direct_sample_count < 8 || s.staging_sample_count < 8) return;
    if (s.direct_sample_bytes < (1ull << 20) || s.staging_sample_bytes < (1ull << 20)) return;
    const double direct = static_cast<double>(s.direct_sample_ns) / static_cast<double>(s.direct_sample_bytes);
    const double staging = static_cast<double>(s.staging_sample_ns) / static_cast<double>(s.staging_sample_bytes);
    // Only revert direct placement when the measured CPU write cost is
    // materially worse for this workload category. A small margin avoids
    // reacting to host scheduling noise.
    if (!(staging > 0.0) || !(direct > staging * 1.35)) return;
    s.measurement_rollback = true;
    ++s.stats.oracle_decisions;
    ++s.stats.rollbacks;
    update_policy_flags(s);
    if (s.log) {
        NXLOG_I(kTag,
                "BAR Intelligence rollback: measured dynamic buffer writes are slower with direct CPU-visible VRAM (%.2f vs %.2f ns/byte); direct placement is disabled for this session",
                direct, staging);
    }
}

}  // namespace

const char* memory_strategy_name(MemoryStrategy strategy) {
    switch (strategy) {
        case MemoryStrategy::DirectBar: return "direct-bar";
        case MemoryStrategy::Staging: return "staging";
        case MemoryStrategy::GpuLocal: return "gpu-local";
        case MemoryStrategy::HostSystem: return "host-system";
        case MemoryStrategy::ReadbackHost: return "readback-host";
        case MemoryStrategy::Fallback:
        default: return "fallback";
    }
}

const char* transfer_category_name(TransferCategory category) {
    switch (category) {
        case TransferCategory::DynamicBuffer: return "dynamic-buffer";
        case TransferCategory::TextureUpload: return "texture-upload";
        case TransferCategory::Readback: return "readback";
        case TransferCategory::Other:
        default: return "other";
    }
}

std::uint64_t bar_direct_limit_bytes(const BarCapabilities& caps) {
    if (!caps.detected || caps.unified_memory || !caps.cpu_visible_vram_coherent) return 0;
    std::uint64_t largest = 0;
    for (std::uint32_t i = 0; i < caps.heap_count && i < kBarMaxMemoryHeaps; ++i)
        if (caps.heaps[i].device_local) largest = std::max(largest, caps.heaps[i].size_bytes);
    if (largest > 0 && largest <= 4 * kGiB) return 8ull << 20;
    return kBarDirectMaxBytes;
}

BarDecision plan_bar(const BarCapabilities& caps, const BarRequest& request) {
    if (!caps.detected) return fallback_decision("Vulkan BAR capabilities not detected");
    if (caps.rebar_claimed) return fallback_decision("ReBAR configuration is not claimed without independent evidence");

    const bool host_ok = type_usable(caps, caps.host_memory_type, kBarHostVisible | kBarHostCoherent);
    const bool direct_ok = type_usable(caps, caps.direct_memory_type, kBarHostVisible | kBarDeviceLocal | kBarHostCoherent);

    // Readback is a GPU-write, CPU-read transfer: host-cached memory is the
    // right conventional placement even when CPU-visible VRAM exists.
    if (request.host_read && !request.host_write) {
        const std::uint32_t type = caps.readback_memory_type;
        if (!type_usable(caps, type, kBarHostVisible)) return fallback_decision("no host-visible readback memory type");
        BarDecision d;
        d.strategy = MemoryStrategy::ReadbackHost;
        d.memory_type = type;
        d.persistent_map = request.persistent_cpu_access;
        d.coherent = type_has(caps, type, kBarHostCoherent);
        d.flush_required = false;
        d.atom_bytes = caps.non_coherent_atom_bytes;
        d.reason = "readback uses host-visible cached memory";
        return d;
    }

    if (!request.host_write) {
        BarDecision d;
        d.strategy = MemoryStrategy::GpuLocal;
        d.reason = "GPU-only resource stays device-local";
        return d;
    }

    // Large static textures and explicit staging transfers use the existing
    // staging path. Tiled images stay GPU-local and are filled by copies.
    if (request.staging || request.texture) {
        if (!host_ok) return fallback_decision("no host-coherent staging memory type");
        BarDecision d;
        d.strategy = MemoryStrategy::Staging;
        d.memory_type = caps.host_memory_type;
        d.persistent_map = request.persistent_cpu_access;
        d.coherent = true;
        d.flush_required = false;
        d.atom_bytes = caps.non_coherent_atom_bytes;
        d.reason = request.texture ? "texture upload uses staged GPU-local copy" : "staging transfer uses host memory";
        return d;
    }

    // Small, persistent, CPU-written buffers that the GPU reads are the only
    // direct placement candidates. Reject this when the CPU-visible VRAM type
    // is not host-coherent; callers of mapped upload buffers cannot be assumed
    // to issue explicit flushes on every write.
    const std::uint64_t direct_limit = bar_direct_limit_bytes(caps);
    const bool direct_candidate = direct_ok && !caps.unified_memory && request.persistent_cpu_access && request.dynamic &&
                                  request.size_bytes > 0 && request.size_bytes <= direct_limit && !request.memory_pressure &&
                                  !request.direct_disabled && !request.direct_cap_reached;
    if (direct_candidate) {
        BarDecision d;
        d.strategy = MemoryStrategy::DirectBar;
        d.memory_type = caps.direct_memory_type;
        d.persistent_map = true;
        d.coherent = true;
        d.flush_required = false;
        d.atom_bytes = caps.non_coherent_atom_bytes;
        d.reason = "small frequent CPU writes use coherent CPU-visible device-local memory";
        return d;
    }

    if (!host_ok) {
        if (caps.cpu_visible_vram && !caps.cpu_visible_vram_coherent)
            return fallback_decision("CPU-visible device-local memory is not host coherent");
        if (request.memory_pressure || request.direct_disabled || request.direct_cap_reached)
            return fallback_decision("direct placement suppressed but no host-coherent fallback exists");
        return fallback_decision("no host-coherent system memory type");
    }

    BarDecision d;
    d.strategy = MemoryStrategy::HostSystem;
    d.memory_type = caps.host_memory_type;
    d.persistent_map = request.persistent_cpu_access;
    d.coherent = true;
    d.flush_required = false;
    d.atom_bytes = caps.non_coherent_atom_bytes;
    if (request.memory_pressure) d.reason = "memory pressure keeps the buffer in host memory";
    else if (request.direct_disabled) d.reason = "measured rollback keeps the buffer in host memory";
    else if (request.direct_cap_reached) d.reason = "direct placement budget reached; use coherent host memory";
    else if (direct_ok && request.size_bytes > direct_limit) d.reason = "large upload stays out of CPU-visible VRAM";
    else if (!direct_ok && caps.cpu_visible_vram) d.reason = "CPU-visible VRAM is not coherent; use coherent host memory";
    else d.reason = "conventional coherent host memory";
    return d;
}

BarDecision bar_choose(const BarRequest& request) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled || !s.caps.detected) return fallback_decision("AETHER BAR policy inactive");
    bool heap_pressure = false;
    for (std::uint32_t i = 0; i < s.caps.heap_count && i < kBarMaxMemoryHeaps; ++i) {
        const BarHeapInfo& h = s.caps.heaps[i];
        if (h.budget_bytes > 0 && h.usage_bytes * 100 >= h.budget_bytes * 92) heap_pressure = true;
    }
    BarRequest r = request;
    if (s.pressure_suppressed || heap_pressure) r.memory_pressure = true;
    if (s.measurement_rollback) r.direct_disabled = true;
    if (s.stats.direct_active_bytes + r.size_bytes > kBarDirectActiveMaxBytes) r.direct_cap_reached = true;
    return plan_bar(s.caps, r);
}

BarCapabilities bar_capabilities() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.caps;
}

BarStats bar_stats() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    update_policy_flags(s);
    return s.stats;
}

bool bar_active() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.enabled && s.caps.detected;
}

bool bar_direct_available() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.enabled && s.caps.detected && s.caps.cpu_visible_vram_coherent && !s.caps.unified_memory &&
           type_usable(s.caps, s.caps.direct_memory_type, kBarHostVisible | kBarDeviceLocal | kBarHostCoherent);
}

void register_bar_capabilities(const BarCapabilities& caps) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    s.caps = caps;
    s.caps.rebar_claimed = false;   // never inferred from memory type flags
    if (s.caps.detected && s.caps.memory_type_count > 0) {
        // Canonical capability derivation lives here so the Vulkan layer only
        // supplies raw memory types/heaps and device-type facts.
        s.caps.heap_count = std::min(s.caps.heap_count, kBarMaxMemoryHeaps);
        s.caps.memory_type_count = std::min(s.caps.memory_type_count, kBarMaxMemoryTypes);
        std::uint64_t largest_device_local = 0;
        for (std::uint32_t i = 0; i < s.caps.heap_count; ++i)
            if (s.caps.heaps[i].device_local) largest_device_local = std::max(largest_device_local, s.caps.heaps[i].size_bytes);
        s.caps.unified_memory = s.caps.unified_memory || largest_device_local == 0;
        s.caps.host_visible = s.caps.host_coherent = s.caps.host_cached = false;
        s.caps.cpu_visible_vram = s.caps.cpu_visible_vram_coherent = false;
        s.caps.direct_memory_type = kBarInvalidType;
        s.caps.host_memory_type = kBarInvalidType;
        s.caps.readback_memory_type = kBarInvalidType;
        std::uint64_t direct_heap = 0;
        bool direct_coherent = false;
        bool have_host_system = false;
        int readback_score = -1;
        for (std::uint32_t i = 0; i < s.caps.memory_type_count; ++i) {
            const std::uint32_t flags = s.caps.memory_types[i].flags;
            const bool visible = (flags & kBarHostVisible) != 0;
            const bool coherent = (flags & kBarHostCoherent) != 0;
            const bool cached = (flags & kBarHostCached) != 0;
            const bool device_local = (flags & kBarDeviceLocal) != 0;
            const bool protected_mem = (flags & kBarProtected) != 0;
            if (visible) {
                s.caps.host_visible = true;
                s.caps.host_coherent = s.caps.host_coherent || coherent;
                s.caps.host_cached = s.caps.host_cached || cached;
            }
            if (!visible || protected_mem) continue;
            const std::uint32_t heap_index = s.caps.memory_types[i].heap_index;
            const std::uint64_t heap_size = heap_index < s.caps.heap_count ? s.caps.heaps[heap_index].size_bytes : 0;
            if (device_local) {
                s.caps.cpu_visible_vram = true;
                if (coherent) s.caps.cpu_visible_vram_coherent = true;
                if (s.caps.direct_memory_type == kBarInvalidType || (coherent && !direct_coherent) ||
                    (coherent == direct_coherent && heap_size > direct_heap)) {
                    s.caps.direct_memory_type = i;
                    direct_heap = heap_size;
                    direct_coherent = coherent;
                }
            } else if (coherent && !have_host_system) {
                s.caps.host_memory_type = i;
                have_host_system = true;
            }
            const int score = (cached ? 2 : 0) + (coherent ? 1 : 0);
            if (score > readback_score) {
                s.caps.readback_memory_type = i;
                readback_score = score;
            }
        }
        // Prefer non-device-local coherent memory; fall back to any coherent
        // host-visible type only when no system-memory type is coherent.
        if (s.caps.host_memory_type == kBarInvalidType) {
            for (std::uint32_t i = 0; i < s.caps.memory_type_count; ++i) {
                if (type_usable(s.caps, i, kBarHostVisible | kBarHostCoherent)) {
                    s.caps.host_memory_type = i;
                    break;
                }
            }
        }
        // cpu_visible_vram_coherent is true only when the selected direct
        // type itself (the coherent winner when one exists) is coherent.
        s.caps.cpu_visible_vram_coherent =
            s.caps.direct_memory_type != kBarInvalidType && type_has(s.caps, s.caps.direct_memory_type, kBarHostCoherent);
    }
    update_policy_flags(s);
    if (s.enabled && s.log) {
        const std::uint64_t limit = bar_direct_limit_bytes(s.caps);
        NXLOG_I(kTag,
                "BAR Intelligence: detected %s, CPU-visible VRAM capability %s (coherent %s, type %u), host-visible %s, host-coherent %s, memory budget %s, PCI bus info %s, unified memory %s, direct limit %llu KiB; ReBAR configuration not claimed",
                s.caps.detected ? "yes" : "no", s.caps.cpu_visible_vram ? "yes" : "no",
                s.caps.cpu_visible_vram_coherent ? "yes" : "no", s.caps.direct_memory_type,
                s.caps.host_visible ? "yes" : "no", s.caps.host_coherent ? "yes" : "no",
                s.caps.memory_budget_available ? "yes" : "no", s.caps.pci_bus_info_available ? "yes" : "no",
                s.caps.unified_memory ? "yes" : "no", static_cast<unsigned long long>(limit >> 10));
    }
}

void bar_record_allocation(MemoryStrategy strategy, std::uint64_t bytes) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled) return;
    ++s.stats.allocations;
    s.stats.allocation_bytes += bytes;
    switch (strategy) {
        case MemoryStrategy::DirectBar:
            ++s.stats.direct_allocations;
            s.stats.direct_alloc_bytes += bytes;
            ++s.stats.direct_active_count;
            s.stats.direct_active_bytes += bytes;
            break;
        case MemoryStrategy::Staging:
            ++s.stats.staging_allocations;
            s.stats.staging_alloc_bytes += bytes;
            s.stats.staging_active_bytes += bytes;
            break;
        case MemoryStrategy::HostSystem:
            ++s.stats.host_allocations;
            s.stats.host_alloc_bytes += bytes;
            break;
        case MemoryStrategy::Fallback:
            ++s.stats.fallback_allocations;
            s.stats.fallback_alloc_bytes += bytes;
            break;
        default: break;
    }
}

void bar_record_release(MemoryStrategy strategy, std::uint64_t bytes) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled) return;
    if (strategy == MemoryStrategy::DirectBar) {
        s.stats.direct_active_count = s.stats.direct_active_count > 0 ? s.stats.direct_active_count - 1 : 0;
        s.stats.direct_active_bytes = s.stats.direct_active_bytes > bytes ? s.stats.direct_active_bytes - bytes : 0;
    } else if (strategy == MemoryStrategy::Staging) {
        s.stats.staging_active_bytes = s.stats.staging_active_bytes > bytes ? s.stats.staging_active_bytes - bytes : 0;
    }
}

void bar_record_transfer(const BarTransferSample& sample) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled || sample.bytes == 0) return;
    ++s.stats.transfers;
    s.stats.transfer_bytes += sample.bytes;
    s.stats.transfer_cpu_ns += sample.cpu_ns;
    if (sample.batched) ++s.stats.batched_transfers;
    BarCategoryStats& c = category_stats(s, sample.category);
    ++c.transfers;
    c.bytes += sample.bytes;
    c.cpu_ns += sample.cpu_ns;
    if (sample.strategy == MemoryStrategy::DirectBar) {
        ++s.stats.direct_transfers;
        s.stats.direct_transfer_bytes += sample.bytes;
        ++c.direct_transfers;
        c.direct_bytes += sample.bytes;
    } else if (sample.strategy == MemoryStrategy::Staging) {
        ++s.stats.staging_transfers;
        s.stats.staging_transfer_bytes += sample.bytes;
        ++c.staging_transfers;
        c.staging_bytes += sample.bytes;
    }
    if (sample.category == TransferCategory::TextureUpload) {
        ++s.stats.texture_transfers;
        s.stats.texture_bytes += sample.bytes;
        s.stats.texture_cpu_ns += sample.cpu_ns;
    }
    if (sample.category == TransferCategory::DynamicBuffer && sample.cpu_ns > 0) {
        if (sample.strategy == MemoryStrategy::DirectBar) {
            ++s.direct_sample_count;
            s.direct_sample_ns += sample.cpu_ns;
            s.direct_sample_bytes += sample.bytes;
        } else if (sample.strategy == MemoryStrategy::Staging) {
            ++s.staging_sample_count;
            s.staging_sample_ns += sample.cpu_ns;
            s.staging_sample_bytes += sample.bytes;
        }
    }
    update_policy_flags(s);
    evaluate_measurement_locked(s);
}

void bar_record_flush(std::uint64_t bytes) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled) return;
    ++s.stats.flush_calls;
    s.stats.flush_bytes += bytes;
}

void bar_record_invalidate(std::uint64_t bytes) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled) return;
    ++s.stats.invalidate_calls;
    s.stats.invalidate_bytes += bytes;
}

namespace detail {

void bar_reset() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    s.caps = BarCapabilities{};
    s.stats = BarStats{};
    s.pressure_suppressed = false;
    s.measurement_rollback = false;
    s.pressure_windows = 0;
    s.calm_windows = 0;
    s.direct_sample_ns = s.direct_sample_bytes = s.direct_sample_count = 0;
    s.staging_sample_ns = s.staging_sample_bytes = s.staging_sample_count = 0;
}

void bar_configure(bool enabled, bool log) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    s.enabled = enabled;
    s.log = log;
    if (!enabled) {
        s.pressure_windows = 0;
        s.calm_windows = 0;
    }
}

void bar_oracle_observe(bool memory_pressure, bool calm) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.enabled) return;
    if (memory_pressure) {
        ++s.pressure_windows;
        s.calm_windows = 0;
        if (s.pressure_windows >= 2 && !s.pressure_suppressed) {
            s.pressure_windows = 0;
            s.pressure_suppressed = true;
            ++s.stats.oracle_decisions;
            ++s.stats.rollbacks;
            update_policy_flags(s);
            if (s.log) NXLOG_I(kTag, "BAR Intelligence rollback: memory pressure suppresses new direct BAR allocations");
        }
    } else if (calm) {
        ++s.calm_windows;
        s.pressure_windows = 0;
        if (s.calm_windows >= 2 && s.pressure_suppressed && !s.measurement_rollback) {
            s.calm_windows = 0;
            s.pressure_suppressed = false;
            ++s.stats.oracle_decisions;
            update_policy_flags(s);
            if (s.log) NXLOG_I(kTag, "BAR Intelligence: memory pressure cleared; direct BAR allocations available again");
        }
    } else {
        s.pressure_windows = 0;
        s.calm_windows = 0;
    }
    update_policy_flags(s);
}

void bar_register_gauges() {
    static std::once_flag once;
    std::call_once(once, [] {
        gauge_register("aether.bar.direct_active_mb", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.direct_active_bytes >> 20);
        });
        gauge_register("aether.bar.direct_active_allocs", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.direct_active_count);
        });
        gauge_register("aether.bar.direct_alloc_mb", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.direct_alloc_bytes >> 20);
        });
        gauge_register("aether.bar.staging_bytes", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.staging_active_bytes);
        });
        gauge_register("aether.bar.transfer_bytes", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.transfer_bytes);
        });
        gauge_register("aether.bar.transfer_ns", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.transfer_cpu_ns);
        });
        gauge_register("aether.bar.flush_count", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.flush_calls);
        });
        gauge_register("aether.bar.rollbacks", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.rollbacks);
        });
        gauge_register("aether.bar.cpu_visible_vram", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.caps.cpu_visible_vram ? 1 : 0);
        });
        gauge_register("aether.bar.direct_limit_mb", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(bar_direct_limit_bytes(s.caps) >> 20);
        });
    });
}

std::string bar_summary() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    update_policy_flags(s);
    char line[256];
    std::snprintf(line, sizeof line,
                  ", BAR direct %llu MiB active (%llu allocs), staging %llu MiB active, transfers %llu (%llu MiB), rollbacks %llu",
                  static_cast<unsigned long long>(s.stats.direct_active_bytes >> 20),
                  static_cast<unsigned long long>(s.stats.direct_allocations),
                  static_cast<unsigned long long>(s.stats.staging_active_bytes >> 20),
                  static_cast<unsigned long long>(s.stats.transfers),
                  static_cast<unsigned long long>(s.stats.transfer_bytes >> 20),
                  static_cast<unsigned long long>(s.stats.rollbacks));
    return line;
}

std::string bar_json() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    update_policy_flags(s);
    std::ostringstream o;
    o << "{\"version\":\"" << kBarVersion << "\""
      << ",\"capabilities\":{\"detected\":" << (s.caps.detected ? "true" : "false")
      << ",\"cpu_visible_vram\":" << (s.caps.cpu_visible_vram ? "true" : "false")
      << ",\"cpu_visible_vram_coherent\":" << (s.caps.cpu_visible_vram_coherent ? "true" : "false")
      << ",\"host_visible\":" << (s.caps.host_visible ? "true" : "false")
      << ",\"host_coherent\":" << (s.caps.host_coherent ? "true" : "false")
      << ",\"host_cached\":" << (s.caps.host_cached ? "true" : "false")
      << ",\"unified_memory\":" << (s.caps.unified_memory ? "true" : "false")
      << ",\"memory_budget_available\":" << (s.caps.memory_budget_available ? "true" : "false")
      << ",\"pci_bus_info_available\":" << (s.caps.pci_bus_info_available ? "true" : "false")
      << ",\"memory_priority_available\":" << (s.caps.memory_priority_available ? "true" : "false")
      << ",\"pageable_device_local_available\":" << (s.caps.pageable_device_local_available ? "true" : "false")
      << ",\"buffer_device_address_available\":" << (s.caps.buffer_device_address_available ? "true" : "false")
      << ",\"rebar_claimed\":" << (s.caps.rebar_claimed ? "true" : "false")
      << ",\"rebar_status\":\"not-claimed\""
      << ",\"direct_memory_type\":" << s.caps.direct_memory_type
      << ",\"host_memory_type\":" << s.caps.host_memory_type
      << ",\"readback_memory_type\":" << s.caps.readback_memory_type
      << ",\"non_coherent_atom_bytes\":" << s.caps.non_coherent_atom_bytes
      << ",\"heap_count\":" << s.caps.heap_count
      << ",\"memory_type_count\":" << s.caps.memory_type_count
      << ",\"pci_domain\":" << s.caps.pci_domain << ",\"pci_bus\":" << s.caps.pci_bus
      << ",\"pci_device\":" << s.caps.pci_device << ",\"pci_function\":" << s.caps.pci_function
      << ",\"direct_limit_bytes\":" << bar_direct_limit_bytes(s.caps);
    const char* src = s.caps.source[0] ? s.caps.source : "";
    o << ",\"source\":\"";
    for (const char* p = src; *p; ++p) {
        if (*p == '"' || *p == '\\') o << '\\';
        o << *p;
    }
    o << "\"},\"stats\":{\"allocations\":" << s.stats.allocations
      << ",\"allocation_bytes\":" << s.stats.allocation_bytes
      << ",\"direct_allocations\":" << s.stats.direct_allocations
      << ",\"direct_alloc_bytes\":" << s.stats.direct_alloc_bytes
      << ",\"direct_active_count\":" << s.stats.direct_active_count
      << ",\"direct_active_bytes\":" << s.stats.direct_active_bytes
      << ",\"staging_allocations\":" << s.stats.staging_allocations
      << ",\"staging_alloc_bytes\":" << s.stats.staging_alloc_bytes
      << ",\"staging_active_bytes\":" << s.stats.staging_active_bytes
      << ",\"host_allocations\":" << s.stats.host_allocations
      << ",\"host_alloc_bytes\":" << s.stats.host_alloc_bytes
      << ",\"fallback_allocations\":" << s.stats.fallback_allocations
      << ",\"fallback_alloc_bytes\":" << s.stats.fallback_alloc_bytes
      << ",\"flush_calls\":" << s.stats.flush_calls << ",\"flush_bytes\":" << s.stats.flush_bytes
      << ",\"invalidate_calls\":" << s.stats.invalidate_calls << ",\"invalidate_bytes\":" << s.stats.invalidate_bytes
      << ",\"transfers\":" << s.stats.transfers << ",\"transfer_bytes\":" << s.stats.transfer_bytes
      << ",\"transfer_cpu_ns\":" << s.stats.transfer_cpu_ns
      << ",\"direct_transfers\":" << s.stats.direct_transfers << ",\"direct_transfer_bytes\":" << s.stats.direct_transfer_bytes
      << ",\"staging_transfers\":" << s.stats.staging_transfers << ",\"staging_transfer_bytes\":" << s.stats.staging_transfer_bytes
      << ",\"texture_transfers\":" << s.stats.texture_transfers << ",\"texture_bytes\":" << s.stats.texture_bytes
      << ",\"texture_cpu_ns\":" << s.stats.texture_cpu_ns << ",\"batched_transfers\":" << s.stats.batched_transfers
      << ",\"oracle_decisions\":" << s.stats.oracle_decisions << ",\"rollbacks\":" << s.stats.rollbacks
      << ",\"direct_allowed\":" << (s.stats.direct_allowed ? "true" : "false")
      << ",\"pressure_suppressed\":" << (s.stats.pressure_suppressed ? "true" : "false")
      << ",\"measurement_rollback\":" << (s.stats.measurement_rollback ? "true" : "false")
      << ",\"direct_ns_per_byte\":" << s.stats.direct_ns_per_byte
      << ",\"staging_ns_per_byte\":" << s.stats.staging_ns_per_byte
      << ",\"categories\":{\"dynamic_buffer\":{\"transfers\":" << s.stats.dynamic_buffer.transfers
      << ",\"bytes\":" << s.stats.dynamic_buffer.bytes << ",\"cpu_ns\":" << s.stats.dynamic_buffer.cpu_ns
      << ",\"direct_transfers\":" << s.stats.dynamic_buffer.direct_transfers
      << ",\"direct_bytes\":" << s.stats.dynamic_buffer.direct_bytes
      << ",\"staging_transfers\":" << s.stats.dynamic_buffer.staging_transfers
      << ",\"staging_bytes\":" << s.stats.dynamic_buffer.staging_bytes << "}"
      << ",\"texture_upload\":{\"transfers\":" << s.stats.texture_upload.transfers
      << ",\"bytes\":" << s.stats.texture_upload.bytes << ",\"cpu_ns\":" << s.stats.texture_upload.cpu_ns << "}"
      << ",\"readback\":{\"transfers\":" << s.stats.readback.transfers << ",\"bytes\":" << s.stats.readback.bytes << "}"
      << ",\"other\":{\"transfers\":" << s.stats.other.transfers << ",\"bytes\":" << s.stats.other.bytes << "}}}";
    return o.str();
}

}  // namespace detail
}  // namespace nxrt::aether
