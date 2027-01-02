// SPDX-License-Identifier: GPL-3.0-or-later
// The memory guard on POSIX platforms: the host RAM figures the runtime asks for, without the Windows commit limit.
//
// src/diag/memguard.cpp reads PrivateUsage/PagefileUsage through GetProcessMemoryInfo and terminates the process past a commit
// limit. Linux has no per-process commit figure that matches it: /proc/self/status reports VmRSS and VmSwap, and overcommit makes
// VmSize meaningless as a limit, so the guard thread itself stays off here. What remains is real: the system RAM percentage the
// Vulkan device asks for unified-memory decisions, and this process's resident footprint for the F1 menu and the crash report.
//
// docs/LINUX.md lists the absent commit guard with the other absent diagnostics.
#ifndef _WIN32

#include <atomic>
#include <cstdint>
#include <cstdlib>
#include <fstream>
#include <string>
#include <unistd.h>

#include "nxrt/memguard.h"

namespace nxrt {
namespace {

uint64_t meminfo_kb(const char* key) {
    std::ifstream f("/proc/meminfo");
    std::string name;
    uint64_t value = 0;
    std::string unit;
    while (f >> name >> value >> unit) {
        if (name == key) return value;
        f.ignore(4096, '\n');
    }
    return 0;
}

uint64_t resident_bytes() {
    std::ifstream f("/proc/self/statm");
    uint64_t size = 0, resident = 0;
    if (!(f >> size >> resident)) return 0;
    const long page = ::sysconf(_SC_PAGESIZE);
    return resident * static_cast<uint64_t>(page > 0 ? page : 4096);
}

std::atomic<uint64_t (*)()> g_discount{nullptr};
std::atomic<void (*)(MemGuardVideo*)> g_video{nullptr};
std::atomic<uint64_t> g_peak{0};

}  // namespace

int memguard_sysram_usage_percent() {
    const uint64_t total = meminfo_kb("MemTotal:");
    const uint64_t avail = meminfo_kb("MemAvailable:");
    if (total == 0 || avail > total) return -1;
    return static_cast<int>((total - avail) * 100 / total);
}

uint64_t memguard_footprint() {
    const uint64_t now = resident_bytes();
    uint64_t peak = g_peak.load(std::memory_order_relaxed);
    while (now > peak && !g_peak.compare_exchange_weak(peak, now, std::memory_order_relaxed)) {}
    return now;
}

void memguard_set_discount(uint64_t (*gpu_bytes)()) { g_discount.store(gpu_bytes, std::memory_order_relaxed); }

void memguard_set_video(void (*fn)(MemGuardVideo*)) { g_video.store(fn, std::memory_order_relaxed); }

bool memguard_video(MemGuardVideo* out) {
    if (out == nullptr) return false;
    if (void (*fn)(MemGuardVideo*) = g_video.load(std::memory_order_relaxed)) {
        MemGuardVideo v{};
        fn(&v);
        *out = v;
        return true;
    }
    return false;
}

uint64_t memguard_footprint_host() {
    const uint64_t footprint = memguard_footprint();
    if (uint64_t (*discount)() = g_discount.load(std::memory_order_relaxed)) {
        const uint64_t gpu = discount();
        return footprint > gpu ? footprint - gpu : 0;
    }
    return footprint;
}

double memguard_limit_gb(const char* env_text) {
    if (env_text != nullptr && *env_text != '\0') {
        char* end = nullptr;
        const double v = std::strtod(env_text, &end);
        if (end != env_text && v > 0.0) return v;
    }
    return 8.0;
}

void memguard_start(const MemGuardOptions&) {}
void memguard_stop() {}
bool memguard_running() { return false; }
uint64_t memguard_peak() { return g_peak.load(std::memory_order_relaxed); }
bool memguard_tripped() { return false; }

}  // namespace nxrt

#endif  // !_WIN32
