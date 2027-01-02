// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER runtime core: one shared telemetry window, deterministic Oracle policy
// with hysteresis and rollback, and safe defaults consumed by existing engine
// subsystems. No per-frame heap allocation; evaluated percentiles every 30 frames.
#include "nxrt/aether.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <sstream>
#include <string>

#include "aether_internal.h"
#include "nxrt/config.h"
#include "nxrt/gauge.h"
#include "nxrt/log.h"
#include "nxrt/platform.h"

namespace nxrt::aether {
namespace {

constexpr const char* kTag = "aether";
constexpr std::size_t kWindow = 120;
constexpr int kEvaluateEvery = 30;
constexpr std::uint64_t kGiB = 1024ull * 1024ull * 1024ull;

struct WindowSample {
    double frame_ms = 0.0;
    double gpu_ms = 0.0;
    double pacing_ms = 0.0;
    int shader_backlog = 0;
};

struct State {
    std::mutex mu;
    bool initialized = false;
    bool enabled = true;
    bool log = true;
    Capabilities caps;
    Policy policy;
    Stats stats{};
    std::array<WindowSample, kWindow> ring{};
    std::size_t head = 0;
    std::size_t count = 0;
    int since_eval = 0;
    int bad_windows = 0;
    int good_windows = 0;
    std::uint32_t throttle_ms = 0;
    double target_fps = 0.0;
    int sysram_percent = -1;
    std::chrono::steady_clock::time_point last_mem{};
    char events[8][192]{};
    int event_count = 0;
    std::uint64_t decisions = 0;
    std::uint64_t rollbacks = 0;
};

State& state() {
    static State s;
    return s;
}

std::atomic<bool> g_enabled{false};
std::atomic<std::uint32_t> g_throttle_ms{0};

void copy_text(char* dst, std::size_t bytes, const char* src) {
    if (!dst || bytes == 0) return;
    std::snprintf(dst, bytes, "%s", src ? src : "");
}

void push_event(State& s, const char* text) {
    if (!text || !*text) return;
    for (int i = 7; i > 0; --i) std::memcpy(s.events[i], s.events[i - 1], sizeof s.events[i]);
    copy_text(s.events[0], sizeof s.events[0], text);
    s.event_count = std::min(s.event_count + 1, 8);
}

void publish_action(State& s, const char* text) {
    copy_text(s.stats.action, sizeof s.stats.action, text);
    push_event(s, text);
}

void reset_state(State& s) {
    s.caps = Capabilities{};
    s.policy = Policy{};
    s.stats = Stats{};
    s.ring = {};
    s.head = 0;
    s.count = 0;
    s.since_eval = 0;
    s.bad_windows = 0;
    s.good_windows = 0;
    s.throttle_ms = 0;
    s.target_fps = 0.0;
    s.sysram_percent = -1;
    s.last_mem = std::chrono::steady_clock::now();
    std::memset(s.events, 0, sizeof(s.events));
    s.event_count = 0;
    s.decisions = 0;
    s.rollbacks = 0;
}

void apply_throttle(State& s, std::uint32_t wanted_ms, const char* why) {
    if (wanted_ms == s.throttle_ms) return;
    const std::uint32_t old = s.throttle_ms;
    s.throttle_ms = wanted_ms;
    g_throttle_ms.store(wanted_ms, std::memory_order_relaxed);
    ++s.decisions;
    char line[192];
    if (wanted_ms == 0 && old > 0) {
        ++s.rollbacks;
        std::snprintf(line, sizeof line, "Oracle rollback: frame pacing recovered; speculative background delay cleared");
    } else if (wanted_ms > 0) {
        std::snprintf(line, sizeof line, "Oracle: background work delayed %u ms (%s)", wanted_ms, why ? why : "pressure");
    } else {
        std::snprintf(line, sizeof line, "Oracle: background delay cleared");
    }
    publish_action(s, line);
    if (s.log) NXLOG_I(kTag, "%s", line);
}

double percentile(const double* sorted, std::size_t n, double q) {
    if (n == 0) return 0.0;
    const std::size_t i = std::min(n - 1, static_cast<std::size_t>(std::ceil(q * static_cast<double>(n))) - 1);
    return sorted[i];
}

void refresh_memory(State& s) {
    const auto now = std::chrono::steady_clock::now();
    if (now - s.last_mem < std::chrono::seconds(1) && s.sysram_percent >= 0) return;
    s.last_mem = now;
    platform::HostMemoryInfo mem;
    if (!platform::host_memory_info(&mem) || mem.total_bytes == 0) {
        s.sysram_percent = -1;
        return;
    }
    s.caps.system_ram_bytes = mem.total_bytes;
    s.caps.system_ram_available_bytes = mem.available_bytes;
    const std::uint64_t used = mem.available_bytes >= mem.total_bytes ? 0 : mem.total_bytes - mem.available_bytes;
    s.sysram_percent = static_cast<int>(std::min<std::uint64_t>(100, (used * 100) / mem.total_bytes));
}

void evaluate(State& s) {
    const std::size_t n = s.count;
    if (n == 0) return;
    double ft[kWindow];
    double gpu_sum = 0.0, pacing_sum = 0.0;
    int max_backlog = 0;
    for (std::size_t i = 0; i < n; ++i) {
        const WindowSample& w = s.ring[(s.head + kWindow - n + i) % kWindow];
        ft[i] = w.frame_ms;
        gpu_sum += w.gpu_ms;
        pacing_sum += w.pacing_ms;
        max_backlog = std::max(max_backlog, w.shader_backlog);
    }
    std::sort(ft, ft + n);
    double sum = 0.0;
    for (std::size_t i = 0; i < n; ++i) sum += ft[i];
    const double mean = sum / static_cast<double>(n);
    s.stats.p50_ms = percentile(ft, n, 0.50);
    s.stats.p95_ms = percentile(ft, n, 0.95);
    s.stats.p99_ms = percentile(ft, n, 0.99);
    s.stats.avg_fps = mean > 0.0 ? 1000.0 / mean : 0.0;
    s.stats.gpu_ms = gpu_sum / static_cast<double>(n);
    s.stats.pacing_wait_ms = pacing_sum / static_cast<double>(n);
    s.stats.shader_backlog = max_backlog;

    double target_ms = s.target_fps > 0.0 ? 1000.0 / s.target_fps : 0.0;
    if (!(target_ms > 0.0)) target_ms = s.stats.p50_ms > 0.0 ? s.stats.p50_ms : (1000.0 / 60.0);
    s.stats.target_ms = target_ms;
    std::size_t late = 0;
    const double late_limit = target_ms * 1.15;
    for (std::size_t i = 0; i < n; ++i) {
        if (ft[i] > late_limit) ++late;
    }
    s.stats.late_frames = late;
    s.stats.late_ratio = static_cast<double>(late) / static_cast<double>(n);
    s.stats.system_ram_percent = s.sysram_percent;
    const bool memory_pressure = (s.stats.vram_percent >= 92) || (s.sysram_percent >= 95);
    s.stats.bottleneck = Bottleneck::None;
    if (memory_pressure) s.stats.bottleneck = Bottleneck::Memory;
    else if (max_backlog >= 16) s.stats.bottleneck = Bottleneck::Shader;
    else if (s.stats.gpu_ms > target_ms * 0.90) s.stats.bottleneck = Bottleneck::Gpu;
    else if ((mean - s.stats.pacing_wait_ms) > target_ms * 0.90) s.stats.bottleneck = Bottleneck::Cpu;
    else if (s.stats.late_ratio >= 0.25) s.stats.bottleneck = Bottleneck::FramePacing;

    // A window is bad only when sustained p95 and late-frame ratio agree, or
    // memory pressure is high. One spike or one isolated window cannot trigger.
    const bool frame_pressure = s.stats.p95_ms > target_ms * 1.15 && s.stats.late_ratio >= 0.25;
    const bool pressure = frame_pressure || memory_pressure;
    const bool calm = !memory_pressure && s.stats.p95_ms < target_ms * 1.08 && s.stats.late_ratio < 0.08;
    detail::bar_oracle_observe(memory_pressure, calm);
    if (pressure) {
        ++s.bad_windows;
        s.good_windows = 0;
    } else if (calm) {
        ++s.good_windows;
        s.bad_windows = 0;
    } else {
        s.bad_windows = 0;
        s.good_windows = 0;
    }

    if (s.bad_windows >= 2) {
        s.bad_windows = 0;
        s.good_windows = 0;
        const std::uint32_t wanted = (memory_pressure || s.stats.late_ratio >= 0.40 || s.stats.p95_ms > target_ms * 1.35) ? 2u : 1u;
        apply_throttle(s, wanted, memory_pressure ? "memory pressure" : "late frames");
    } else if (s.good_windows >= 2) {
        s.good_windows = 0;
        s.bad_windows = 0;
        if (s.throttle_ms > 0) apply_throttle(s, 0, "recovered");
        else if (s.stats.action[0] == '\0') publish_action(s, "Oracle: within frame deadline; observing");
    }

    s.stats.throttle_ms = s.throttle_ms;
    s.stats.decisions = s.decisions;
    s.stats.rollbacks = s.rollbacks;
    if (s.stats.action[0] == '\0') publish_action(s, "Oracle: observing; no background delay");
}

const SubsystemInfo kSubsystems[] = {
    {"Equilibrium", TechnologyStatus::Implemented,
     "runtime CPU, memory, power, GPU and BAR memory capability detection with automatic tier and budget selection"},
    {"GuestCore", TechnologyStatus::Implemented,
     "four-way per-thread indirect dispatch cache with epoch invalidation; 1,024 entries per thread, benchmarked against the legacy direct-mapped cache"},
    {"Adaptive CPU Scheduler", TechnologyStatus::Partial,
     "keeps the console-core scheduler unchanged; supplies hardware-derived background worker and queue limits"},
    {"GPU Intelligence", TechnologyStatus::Partial,
     "collects frame GPU time, bottleneck state and BAR placement and transfer telemetry; no asynchronous compute path is introduced without measurements"},
    {"Forge", TechnologyStatus::Implemented,
     "integrates the existing persistent pipeline cache and predictive key prewarm with AETHER worker limits, queue limits and Oracle throttling"},
    {"Vault", TechnologyStatus::Partial,
     "computes memory budgets, monitors RAM and live VRAM pressure, and applies BAR-aware placement through the existing VMA allocator"},
    {"Stream", TechnologyStatus::Partial,
     "reuses asynchronous texture preparation and packed RomFS caches; applies AETHER memory budgets and BAR staging policy; predictive asset prefetch is not added"},
    {"Vision", TechnologyStatus::Partial,
     "monitors GPU workload and leaves existing TAAU, FSR, NIS, MAKO and adaptive mip controls in place; automatic resolution scaling is off"},
    {"DrawStream", TechnologyStatus::Planned,
     "the NVN replay layer keeps its existing state caches; no draw batching or submission optimization is added yet"},
    {"Horizon", TechnologyStatus::Planned,
     "the NVN replay layer does not expose reliable scene visibility, so culling is not implemented"},
    {"TextureCore", TechnologyStatus::Partial,
     "reuses the GPU texture pool, upload preparation and ASTC conversion; keeps tiled textures GPU-local and applies BAR staging policy"},
    {"Pulse", TechnologyStatus::Partial,
     "combines the existing FrameLimiter with AETHER frame deadline statistics, bottleneck telemetry and background-work throttling"},
    {"Oracle", TechnologyStatus::Implemented,
     "deterministic frame, memory and BAR policy with hysteresis, measured rollback and action history"},
};

constexpr std::size_t kSubsystemCount = sizeof(kSubsystems) / sizeof(kSubsystems[0]);

void register_gauges() {
    static std::once_flag once;
    std::call_once(once, [] {
        gauge_register("aether.frames", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.frames);
        });
        gauge_register("aether.frame_ms_p95_x100", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.p95_ms * 100.0);
        });
        gauge_register("aether.late_ratio_ppm", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.late_ratio * 1000000.0);
        });
        gauge_register("aether.throttle_ms", [] { return static_cast<int64_t>(g_throttle_ms.load(std::memory_order_relaxed)); });
        gauge_register("aether.decisions", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.decisions);
        });
        gauge_register("aether.rollbacks", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.rollbacks);
        });
        gauge_register("aether.sysram_percent", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.sysram_percent);
        });
        gauge_register("aether.vram_percent", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.stats.vram_percent);
        });
        gauge_register("aether.tier", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.caps.tier);
        });
        gauge_register("aether.background_workers", [] {
            State& s = state();
            std::lock_guard<std::mutex> lk(s.mu);
            return static_cast<int64_t>(s.policy.background_workers);
        });
        gauge_register("aether.guest_cache_ways", [] { return 4; });
        detail::bar_register_gauges();
    });
}

Capabilities default_test_caps() {
    Capabilities c;
    c.logical_cpus = 8;
    c.physical_cores = 4;
    c.system_ram_bytes = 16 * kGiB;
    c.system_ram_available_bytes = 8 * kGiB;
    c.gpu_known = true;
    c.gpu_integrated = false;
    c.gpu_unified_memory = false;
    c.vram_bytes = 8 * kGiB;
    c.tier = classify_tier(c);
    return c;
}

std::string escape_json(const char* text) {
    std::string out;
    if (!text) return out;
    for (const unsigned char* p = reinterpret_cast<const unsigned char*>(text); *p; ++p) {
        switch (*p) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (*p < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", static_cast<unsigned>(*p));
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(*p));
                }
        }
    }
    return out;
}

}  // namespace

std::string summary_locked(const State& s);

void init() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (s.initialized) return;
    reset_state(s);
    register_gauges();
    s.enabled = config_get_bool("aether", "enabled", true);
    s.log = config_get_bool("aether", "log", true);
    detail::bar_reset();
    detail::bar_configure(s.enabled, s.log);
    s.caps = detail::detect_capabilities();
    s.caps.tier = classify_tier(s.caps);
    s.policy = compute_policy(s.caps);
    refresh_memory(s);
    s.initialized = true;
    s.stats.initialized = true;
    s.stats.enabled = s.enabled;
    g_enabled.store(s.enabled, std::memory_order_relaxed);
    g_throttle_ms.store(0, std::memory_order_relaxed);
    publish_action(s, s.enabled ? "AETHER active; automatic policy in use" : "AETHER disabled by configuration");
    if (s.log) {
        NXLOG_I(kTag,
                "AETHER %s: tier %s, %u logical / %u physical CPUs, %.1f GiB RAM%s, GPU pending; policy %u background workers, queue %u, texture prep %u MiB, memory budget %.1f GiB",
                s.enabled ? "active" : "disabled", tier_name(s.caps.tier), s.caps.logical_cpus, s.caps.physical_cores,
                static_cast<double>(s.caps.system_ram_bytes) / static_cast<double>(kGiB), s.caps.handheld ? ", handheld" : "",
                s.policy.background_workers, s.policy.prewarm_queue_limit, s.policy.texture_prep_budget_mb,
                static_cast<double>(s.policy.memory_budget_bytes) / static_cast<double>(kGiB));
    }
}

void shutdown() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized) return;
    if (s.log && s.enabled) NXLOG_I(kTag, "%s", summary_locked(s).c_str());
    detail::bar_configure(false, s.log);
    g_enabled.store(false, std::memory_order_relaxed);
    g_throttle_ms.store(0, std::memory_order_relaxed);
    s.throttle_ms = 0;
    s.stats.throttle_ms = 0;
    s.stats.initialized = false;
    s.stats.enabled = false;
    copy_text(s.stats.action, sizeof s.stats.action, "AETHER stopped");
    s.initialized = false;
    s.enabled = false;
}

bool initialized() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.initialized;
}

bool enabled() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.initialized && s.enabled;
}

void register_gpu(const GpuInfo& gpu) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized) return;
    s.caps.gpu_known = true;
    s.caps.gpu_integrated = gpu.type == 1 || gpu.type == 4;   // integrated or CPU device: no dedicated VRAM assumption
    // No device-local heap also means there is no dedicated VRAM to assume, even for an other/discrete type report.
    s.caps.gpu_unified_memory = s.caps.gpu_integrated || gpu.vram_bytes == 0;
    s.caps.gpu_vendor_id = gpu.vendor_id;
    s.caps.gpu_device_id = gpu.device_id;
    s.caps.gpu_vulkan_api = gpu.api_version;
    s.caps.vram_bytes = gpu.vram_bytes;
    copy_text(s.caps.gpu_name, sizeof s.caps.gpu_name, gpu.name ? gpu.name : "unknown");
    const Tier old = s.caps.tier;
    s.caps.tier = classify_tier(s.caps);
    s.policy = compute_policy(s.caps);
    char line[192];
    std::snprintf(line, sizeof line, "AETHER Equilibrium: GPU %s (%s), tier %s%s, %u background workers, memory budget %.1f GiB",
                  s.caps.gpu_name, s.caps.gpu_unified_memory ? "unified memory" : "dedicated memory", tier_name(s.caps.tier),
                  old != s.caps.tier ? " (updated)" : "", s.policy.background_workers,
                  static_cast<double>(s.policy.memory_budget_bytes) / static_cast<double>(kGiB));
    push_event(s, line);
    if (s.log && s.enabled) NXLOG_I(kTag, "%s", line);
}

void observe_frame(const FrameSample& sample) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized || !s.enabled) return;
    if (!(sample.frame_ms > 0.0) || !(sample.frame_ms < 10000.0)) return;
    ++s.stats.frames;
    s.target_fps = sample.target_fps > 0.0 ? sample.target_fps : 0.0;
    // A negative value means the live VRAM sampler is unavailable: clear stale pressure instead of reusing it.
    s.stats.vram_percent = sample.vram_percent >= 0 ? sample.vram_percent : -1;
    s.stats.shader_backlog = sample.shader_backlog;
    s.stats.last_frame_ms = sample.frame_ms;
    WindowSample w;
    w.frame_ms = sample.frame_ms;
    w.gpu_ms = sample.gpu_ms;
    w.pacing_ms = sample.pacing_wait_ms;
    w.shader_backlog = sample.shader_backlog;
    s.ring[s.head] = w;
    s.head = (s.head + 1) % kWindow;
    if (s.count < kWindow) ++s.count;
    ++s.since_eval;
    if (s.since_eval >= kEvaluateEvery || s.count == 1) {
        s.since_eval = 0;
        refresh_memory(s);
        evaluate(s);
    }
}

Capabilities capabilities() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.caps;
}

Policy policy() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.policy;
}

Stats stats() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return s.stats;
}

int default_background_workers(int fallback) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized || !s.enabled) return fallback;
    return static_cast<int>(std::max<std::uint32_t>(1, s.policy.background_workers));
}

int default_prewarm_queue_limit(int fallback) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized || !s.enabled) return fallback;
    return static_cast<int>(std::max<std::uint32_t>(256, s.policy.prewarm_queue_limit));
}

int default_texture_prep_budget_mb(int fallback) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.initialized || !s.enabled) return fallback;
    return static_cast<int>(std::max<std::uint32_t>(64, s.policy.texture_prep_budget_mb));
}

std::uint32_t speculative_work_delay_ms() {
    if (!g_enabled.load(std::memory_order_relaxed)) return 0;
    return g_throttle_ms.load(std::memory_order_relaxed);
}

std::size_t subsystem_count() { return kSubsystemCount; }

const SubsystemInfo& subsystem(std::size_t index) {
    static const SubsystemInfo fallback{"unknown", TechnologyStatus::Planned, "no description"};
    return index < kSubsystemCount ? kSubsystems[index] : fallback;
}

std::string summary() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    return summary_locked(s);
}

std::string summary_locked(const State& s) {
    char line[512];
    std::snprintf(line, sizeof line,
                  "aether: %s, tier %s, frames %llu, %.1f fps, p50 %.2f ms, p95 %.2f ms, p99 %.2f ms, late %.1f%%, gpu %.2f ms, "
                  "pacing wait %.2f ms, throttle %u ms, decisions %llu, rollbacks %llu, bottleneck %s: %s",
                  !s.initialized ? "stopped" : (s.enabled ? "active" : "disabled"), tier_name(s.caps.tier),
                  static_cast<unsigned long long>(s.stats.frames), s.stats.avg_fps, s.stats.p50_ms, s.stats.p95_ms, s.stats.p99_ms,
                  s.stats.late_ratio * 100.0, s.stats.gpu_ms, s.stats.pacing_wait_ms, s.throttle_ms,
                  static_cast<unsigned long long>(s.decisions), static_cast<unsigned long long>(s.rollbacks),
                  bottleneck_name(s.stats.bottleneck), s.stats.action);
    std::string out = line;
    out += detail::bar_summary();
    out += '\n';
    return out;
}

std::string snapshot_json() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    std::ostringstream o;
    o << "{\"version\":\"" << kVersion << "\",\"initialized\":" << (s.initialized ? "true" : "false")
      << ",\"enabled\":" << (s.initialized && s.enabled ? "true" : "false") << ",\"tier\":\"" << tier_name(s.caps.tier) << "\"";
    o << ",\"hardware\":{\"logical_cpus\":" << s.caps.logical_cpus << ",\"physical_cores\":" << s.caps.physical_cores
      << ",\"system_ram_bytes\":" << s.caps.system_ram_bytes << ",\"system_ram_available_bytes\":" << s.caps.system_ram_available_bytes
      << ",\"handheld\":" << (s.caps.handheld ? "true" : "false") << ",\"battery_present\":" << (s.caps.battery_present ? "true" : "false")
      << ",\"battery_percent\":" << s.caps.battery_percent << ",\"cpu_arch\":\"" << escape_json(s.caps.cpu_arch) << "\",\"isa_flags\":"
      << s.caps.isa_flags << ",\"gpu_known\":" << (s.caps.gpu_known ? "true" : "false") << ",\"gpu_name\":\""
      << escape_json(s.caps.gpu_name) << "\",\"gpu_integrated\":" << (s.caps.gpu_integrated ? "true" : "false")
      << ",\"gpu_unified_memory\":" << (s.caps.gpu_unified_memory ? "true" : "false") << ",\"vram_bytes\":" << s.caps.vram_bytes << "}";
    o << ",\"policy\":{\"background_workers\":" << s.policy.background_workers << ",\"prewarm_queue_limit\":" << s.policy.prewarm_queue_limit
      << ",\"texture_prep_budget_mb\":" << s.policy.texture_prep_budget_mb << ",\"shader_backlog_limit\":" << s.policy.shader_backlog_limit
      << ",\"memory_budget_bytes\":" << s.policy.memory_budget_bytes << ",\"vram_budget_bytes\":" << s.policy.vram_budget_bytes << "}";
    o << ",\"bar\":" << detail::bar_json();
    o << ",\"telemetry\":{\"frames\":" << s.stats.frames << ",\"avg_fps\":" << s.stats.avg_fps << ",\"target_ms\":" << s.stats.target_ms
      << ",\"p50_ms\":" << s.stats.p50_ms << ",\"p95_ms\":" << s.stats.p95_ms << ",\"p99_ms\":" << s.stats.p99_ms
      << ",\"late_ratio\":" << s.stats.late_ratio << ",\"late_frames\":" << s.stats.late_frames << ",\"gpu_ms\":" << s.stats.gpu_ms
      << ",\"pacing_wait_ms\":" << s.stats.pacing_wait_ms << ",\"system_ram_percent\":" << s.sysram_percent
      << ",\"vram_percent\":" << s.stats.vram_percent << ",\"shader_backlog\":" << s.stats.shader_backlog
      << ",\"throttle_ms\":" << s.throttle_ms << ",\"decisions\":" << s.decisions << ",\"rollbacks\":" << s.rollbacks
      << ",\"bottleneck\":\"" << bottleneck_name(s.stats.bottleneck) << "\",\"action\":\"" << escape_json(s.stats.action) << "\"}";
    o << ",\"events\":[";
    const int events = std::min(s.event_count, 8);
    for (int i = 0; i < events; ++i) {
        if (i) o << ',';
        o << '"' << escape_json(s.events[i]) << '"';
    }
    o << "],\"subsystems\":[";
    for (std::size_t i = 0; i < kSubsystemCount; ++i) {
        if (i) o << ',';
        o << "{\"name\":\"" << escape_json(kSubsystems[i].name) << "\",\"status\":\"" << technology_status_name(kSubsystems[i].status)
          << "\",\"note\":\"" << escape_json(kSubsystems[i].note) << "\"}";
    }
    o << "]}";
    return o.str();
}

namespace test {

void reset(const Capabilities& caps) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    reset_state(s);
    s.initialized = true;
    s.enabled = true;
    s.log = false;
    s.caps = caps.logical_cpus > 0 ? caps : default_test_caps();
    s.caps.tier = classify_tier(s.caps);
    s.policy = compute_policy(s.caps);
    s.stats.initialized = true;
    s.stats.enabled = true;
    s.last_mem = std::chrono::steady_clock::now();
    g_enabled.store(true, std::memory_order_relaxed);
    g_throttle_ms.store(0, std::memory_order_relaxed);
    detail::bar_reset();
    detail::bar_configure(true, false);
    publish_action(s, "AETHER test state");
}

Capabilities detect_host() { return detail::detect_capabilities(); }

}  // namespace test
}  // namespace nxrt::aether
