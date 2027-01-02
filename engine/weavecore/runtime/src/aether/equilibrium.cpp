// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER Equilibrium: capability detection, tier classification and automatic
// budgets. Hardware identity is based on actual capabilities, not model tables.
#include "aether_internal.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <thread>

#include "nxrt/host_device.h"
#include "nxrt/platform.h"

#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
#include <intrin.h>
#endif

namespace nxrt::aether {
namespace {

constexpr std::uint64_t kGiB = 1024ull * 1024ull * 1024ull;
constexpr std::uint32_t kIsaAvx2 = 1u << 0;
constexpr std::uint32_t kIsaAvx512 = 1u << 1;
constexpr std::uint32_t kIsaNeon = 1u << 2;

void set_arch(Capabilities& caps) {
    const char* arch = "unknown";
#if defined(__x86_64__) || defined(_M_X64)
    arch = "x86_64";
#elif defined(__i386__) || defined(_M_IX86)
    arch = "x86";
#elif defined(__aarch64__) || defined(_M_ARM64)
    arch = "aarch64";
#elif defined(__arm__) || defined(_M_ARM)
    arch = "arm";
#elif defined(__riscv)
    arch = "riscv64";
#elif defined(__powerpc64__)
    arch = "ppc64";
#endif
    std::snprintf(caps.cpu_arch, sizeof caps.cpu_arch, "%s", arch);
}

void detect_isa(Capabilities& caps) {
    std::uint32_t flags = 0;
#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
    int regs[4] = {};
    __cpuid(regs, 0);
    if (regs[0] >= 7) {
        __cpuidex(regs, 7, 0);
        if (regs[1] & (1 << 5)) flags |= kIsaAvx2;
        if (regs[1] & (1 << 16)) flags |= kIsaAvx512;
    }
#elif (defined(__x86_64__) || defined(__i386__)) && (defined(__GNUC__) || defined(__clang__))
    __builtin_cpu_init();
    if (__builtin_cpu_supports("avx2")) flags |= kIsaAvx2;
    if (__builtin_cpu_supports("avx512f")) flags |= kIsaAvx512;
#elif defined(__ARM_NEON) || defined(__ARM_NEON__) || defined(__aarch64__)
    flags |= kIsaNeon;
#endif
    caps.isa_flags = flags;
}

}  // namespace

const char* tier_name(Tier tier) {
    switch (tier) {
        case Tier::Constrained: return "Constrained";
        case Tier::Integrated: return "Integrated";
        case Tier::Balanced: return "Balanced";
        case Tier::Enthusiast: return "Enthusiast";
        case Tier::Handheld: return "Handheld";
    }
    return "Balanced";
}

const char* technology_status_name(TechnologyStatus status) {
    switch (status) {
        case TechnologyStatus::Implemented: return "implemented";
        case TechnologyStatus::Partial: return "partial";
        case TechnologyStatus::Planned: return "planned";
    }
    return "planned";
}

const char* bottleneck_name(Bottleneck b) {
    switch (b) {
        case Bottleneck::Cpu: return "CPU";
        case Bottleneck::Gpu: return "GPU";
        case Bottleneck::Memory: return "memory";
        case Bottleneck::Shader: return "shader preparation";
        case Bottleneck::Streaming: return "streaming";
        case Bottleneck::FramePacing: return "frame pacing";
        default: return "none";
    }
}

Tier classify_tier(const Capabilities& caps) {
    // Handhelds and integrated GPUs have shared memory and a tight power budget,
    // so they get conservative background budgets even when the CPU has many cores.
    if (caps.handheld) return Tier::Handheld;
    if (caps.gpu_known && (caps.gpu_integrated || caps.gpu_unified_memory)) return Tier::Integrated;
    if ((caps.logical_cpus > 0 && caps.logical_cpus <= 4) ||
        (caps.system_ram_bytes > 0 && caps.system_ram_bytes < 8 * kGiB))
        return Tier::Constrained;
    const bool strong_cpu = caps.logical_cpus >= 8 && caps.physical_cores >= 6;
    const bool enough_ram = caps.system_ram_bytes >= 24 * kGiB;
    const bool enough_vram = !caps.gpu_known || caps.vram_bytes >= 8 * kGiB;
    if (strong_cpu && enough_ram && enough_vram) return Tier::Enthusiast;
    return Tier::Balanced;
}

Policy compute_policy(const Capabilities& caps) {
    Policy p;
    switch (caps.tier) {
        case Tier::Handheld:
            p.background_workers = 1;
            p.prewarm_queue_limit = 2500;
            p.texture_prep_budget_mb = 512;
            break;
        case Tier::Constrained:
            p.background_workers = 1;
            p.prewarm_queue_limit = 2500;
            p.texture_prep_budget_mb = 512;
            break;
        case Tier::Integrated:
            p.background_workers = 1;
            p.prewarm_queue_limit = 4000;
            p.texture_prep_budget_mb = 768;
            break;
        case Tier::Balanced:
        case Tier::Enthusiast:
        default:
            p.background_workers = 2;
            p.prewarm_queue_limit = 5000;
            p.texture_prep_budget_mb = 1024;
            break;
    }
    if (caps.system_ram_bytes > 0) p.memory_budget_bytes = caps.system_ram_bytes * 70 / 100;
    if (caps.gpu_unified_memory || caps.gpu_integrated) {
        // No dedicated VRAM budget: the shared system memory estimate is the pool.
        p.vram_budget_bytes = p.memory_budget_bytes > 0 ? p.memory_budget_bytes * 60 / 100 : 0;
    } else if (caps.vram_bytes > 0) {
        p.vram_budget_bytes = caps.vram_bytes * 80 / 100;
    }
    p.shader_backlog_limit = 16;
    return p;
}

namespace detail {

Capabilities detect_capabilities() {
    Capabilities caps;
    unsigned logical = std::thread::hardware_concurrency();
    caps.logical_cpus = logical > 0 ? logical : 1;
    int physical = platform::physical_core_count();
    if (physical <= 0) physical = static_cast<int>(std::max(1u, caps.logical_cpus / 2));
    caps.physical_cores = static_cast<std::uint32_t>(std::min<int>(physical, static_cast<int>(caps.logical_cpus)));

    platform::HostMemoryInfo mem;
    if (platform::host_memory_info(&mem)) {
        caps.system_ram_bytes = mem.total_bytes;
        caps.system_ram_available_bytes = mem.available_bytes;
    }
    platform::HostPowerInfo power;
    if (platform::host_power_info(&power)) {
        caps.battery_present = power.present;
        caps.battery_charging = power.charging;
        caps.battery_percent = power.battery_percent;
    }
    caps.handheld = host_is_handheld();
    set_arch(caps);
    detect_isa(caps);
    caps.tier = classify_tier(caps);
    return caps;
}

}  // namespace detail
}  // namespace nxrt::aether
