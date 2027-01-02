// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER: Adaptive Engine Throughput and Hardware Efficiency Runtime.
//
// AETHER is compiled into the native engine executable and starts from nxrt::init().
// It has no external process, plugin, shared library, launcher step, download or
// mandatory user configuration. All policy values have safe fallbacks.
//
// The runtime core owns one coordinated policy and telemetry window. Existing
// engine systems keep their own responsibilities: FrameLimiter paces frames,
// nvn_prewarm/nvn_gpl cache and prepare pipelines, VMA and nvn_gpu_texture
// manage GPU memory and residency, and the console-core scheduler places guest
// threads. AETHER detects hardware, observes presented frames and feeds safe
// adaptive limits and background-work pacing into those systems.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace nxrt::aether {

constexpr const char* kVersion = "1";

enum class Tier : std::uint8_t { Constrained = 0, Integrated, Balanced, Enthusiast, Handheld };
enum class TechnologyStatus : std::uint8_t { Implemented = 0, Partial, Planned };
enum class Bottleneck : std::uint8_t { None = 0, Cpu, Gpu, Memory, Shader, Streaming, FramePacing };

struct Capabilities {
    std::uint32_t logical_cpus = 0;
    std::uint32_t physical_cores = 0;
    std::uint64_t system_ram_bytes = 0;
    std::uint64_t system_ram_available_bytes = 0;
    bool handheld = false;
    bool battery_present = false;
    bool battery_charging = false;
    int battery_percent = -1;
    char cpu_arch[32] = {};
    std::uint32_t isa_flags = 0;   // bit 0 AVX2, bit 1 AVX-512F, bit 2 NEON/ASIMD
    bool gpu_known = false;
    bool gpu_integrated = false;
    bool gpu_unified_memory = false;
    std::uint32_t gpu_vendor_id = 0;
    std::uint32_t gpu_device_id = 0;
    std::uint32_t gpu_vulkan_api = 0;
    std::uint64_t vram_bytes = 0;
    char gpu_name[128] = {};
    Tier tier = Tier::Balanced;
};

struct GpuInfo {
    const char* name = nullptr;
    std::uint32_t vendor_id = 0;
    std::uint32_t device_id = 0;
    int type = 0;                  // VkPhysicalDeviceType: 1 integrated, 2 discrete, ...
    std::uint64_t vram_bytes = 0;  // device-local heap bytes, 0 when unknown/shared
    std::uint32_t api_version = 0;
};

// Automatic budgets derived from detected capabilities. Explicit user or
// launcher configuration in emblemweave.ini still wins in each consuming subsystem.
struct Policy {
    std::uint32_t background_workers = 2;
    std::uint32_t prewarm_queue_limit = 5000;
    std::uint32_t texture_prep_budget_mb = 1024;
    std::uint32_t shader_backlog_limit = 16;
    std::uint64_t memory_budget_bytes = 0;
    std::uint64_t vram_budget_bytes = 0;
};

// One presented frame. cpu_ms is wall time since the previous present, render_ms
// is the presenting/render thread's own work, pacing_wait_ms is limiter sleep,
// and gpu_ms is retired game GPU time plus present-pass GPU time. target_fps is
// the limiter's effective rate; 0 lets Oracle use the observed steady cadence.
struct FrameSample {
    std::uint64_t frame = 0;
    double frame_ms = 0.0;
    double render_ms = 0.0;
    double gpu_ms = 0.0;
    double pacing_wait_ms = 0.0;
    double present_ms = 0.0;
    double target_fps = 0.0;
    int vram_percent = -1;
    int shader_backlog = 0;
    bool loading = false;
};

struct Stats {
    bool initialized = false;
    bool enabled = false;
    std::uint64_t frames = 0;
    double avg_fps = 0.0;
    double target_ms = 0.0;
    double p50_ms = 0.0;
    double p95_ms = 0.0;
    double p99_ms = 0.0;
    double late_ratio = 0.0;
    double gpu_ms = 0.0;
    double pacing_wait_ms = 0.0;
    double last_frame_ms = 0.0;
    int system_ram_percent = -1;
    int vram_percent = -1;
    int shader_backlog = 0;
    std::uint32_t throttle_ms = 0;
    std::uint64_t decisions = 0;
    std::uint64_t rollbacks = 0;
    std::uint64_t late_frames = 0;   // late frames in the last evaluated window
    Bottleneck bottleneck = Bottleneck::None;
    char action[192] = {};
};

struct SubsystemInfo {
    const char* name = nullptr;
    TechnologyStatus status = TechnologyStatus::Planned;
    const char* note = nullptr;
};

const char* tier_name(Tier tier);
const char* technology_status_name(TechnologyStatus status);
const char* bottleneck_name(Bottleneck bottleneck);

// Pure policy calculation, exposed for tests and diagnostics.
Tier classify_tier(const Capabilities& caps);
Policy compute_policy(const Capabilities& caps);

// Automatic startup and shutdown are called by nxrt::init() and nxrt::shutdown().
// init() is idempotent and reads only optional developer keys [aether] enabled/log.
void init();
void shutdown();
bool initialized();
bool enabled();

// Renderer integration: register the selected Vulkan device once, then report
// each presented frame from the presenting thread.
void register_gpu(const GpuInfo& gpu);
void observe_frame(const FrameSample& sample);

Capabilities capabilities();   // returns a locked copy; GPU registration can update the stored state
Policy policy();
Stats stats();

// Safe fallbacks for existing engine subsystems. When AETHER is not enabled or
// not initialized these return the fallback the engine passed in.
int default_background_workers(int fallback);
int default_prewarm_queue_limit(int fallback);
int default_texture_prep_budget_mb(int fallback);
std::uint32_t speculative_work_delay_ms();

std::size_t subsystem_count();
const SubsystemInfo& subsystem(std::size_t index);

std::string summary();
std::string snapshot_json();

namespace test {
// Reset AETHER state for deterministic tests. The given capabilities replace
// hardware detection and enable the controller without logging or I/O.
void reset(const Capabilities& caps = {});
// Run the real host capability probe without changing the global state.
Capabilities detect_host();
}  // namespace test

namespace bench {
struct CacheResult {
    const char* layout = "";
    std::uint64_t lookups = 0;
    std::uint64_t hits = 0;
    std::uint64_t misses = 0;
    double hit_rate = 0.0;
    double ns_per_lookup = 0.0;   // full cost including backing lookup and insert on miss
    bool correct = false;
};

struct Report {
    const char* version = kVersion;
    Capabilities capabilities;
    Policy policy;
    CacheResult conflict_direct;
    CacheResult conflict_two_way;
    CacheResult conflict_four_way;
    CacheResult spread_direct;
    CacheResult spread_two_way;
    CacheResult spread_four_way;
    std::uint64_t oracle_frames = 0;
    double oracle_ns_per_frame = 0.0;
    std::uint64_t oracle_decisions = 0;
    std::uint64_t oracle_rollbacks = 0;
};

// Deterministic component benchmark for AETHER and its dispatch-cache baseline.
// It does not claim gameplay FPS results; real-scene runs use the existing
// tools/perf/scene_bench.py workflow when game data is available.
Report run();
std::string report_json(const Report& report);
bool write_report_json(const Report& report, const std::string& path);
}  // namespace bench

}  // namespace nxrt::aether
