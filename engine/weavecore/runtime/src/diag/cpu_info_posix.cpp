// SPDX-License-Identifier: GPL-3.0-or-later
// The host processor on POSIX: /proc/cpuinfo and /proc/stat for the model, the core count, the clock and load, CPUID for the
// instruction-set flags. This is the source src/diag/cpu_info.cpp is on Windows.
#ifndef _WIN32

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <unistd.h>
#include <vector>

#ifdef __x86_64__
#include <cpuid.h>
#endif

#include "nxrt/cpu_info.h"

namespace nxrt::cpu {
namespace {

uint64_t meminfo_kb(const char* key) {
    std::ifstream f("/proc/meminfo");
    std::string name, unit;
    uint64_t value = 0;
    while (f >> name >> value >> unit) {
        if (name == key) return value;
        f.ignore(4096, '\n');
    }
    return 0;
}

void cpu_id(int* b, int leaf) {
#ifdef __x86_64__
    unsigned eax = 0, ebx = 0, ecx = 0, edx = 0;
    __get_cpuid(static_cast<unsigned>(leaf), &eax, &ebx, &ecx, &edx);
    b[0] = static_cast<int>(eax);
    b[1] = static_cast<int>(ebx);
    b[2] = static_cast<int>(ecx);
    b[3] = static_cast<int>(edx);
#else
    (void)b;
    (void)leaf;
#endif
}

void cpu_id_count(int* b, int leaf, int subleaf) {
#ifdef __x86_64__
    unsigned eax = 0, ebx = 0, ecx = 0, edx = 0;
    __cpuid_count(static_cast<unsigned>(leaf), static_cast<unsigned>(subleaf), eax, ebx, ecx, edx);
    b[0] = static_cast<int>(eax);
    b[1] = static_cast<int>(ebx);
    b[2] = static_cast<int>(ecx);
    b[3] = static_cast<int>(edx);
#else
    (void)b;
    (void)leaf;
    (void)subleaf;
#endif
}

std::string trim(std::string s) {
    const size_t b = s.find_first_not_of(" \t\r\n");
    if (b == std::string::npos) return {};
    const size_t e = s.find_last_not_of(" \t\r\n");
    return s.substr(b, e - b + 1);
}

struct ProcTicks {
    uint64_t total = 0, idle = 0, self = 0;
    bool valid = false;
};

ProcTicks read_ticks() {
    ProcTicks t;
    {
        std::ifstream f("/proc/stat");
        std::string cpu;
        uint64_t user = 0, nice = 0, system = 0, idle = 0, iowait = 0, irq = 0, softirq = 0, steal = 0;
        if (!(f >> cpu >> user >> nice >> system >> idle >> iowait >> irq >> softirq >> steal) || cpu != "cpu") return t;
        t.idle = idle + iowait;
        t.total = user + nice + system + idle + iowait + irq + softirq + steal;
    }
    {
        std::ifstream f("/proc/self/stat");
        std::string line;
        std::getline(f, line);
        const size_t close = line.rfind(')');
        if (close == std::string::npos) return t;
        std::istringstream rest(line.substr(close + 1));
        std::vector<std::string> fields;
        std::string field;
        while (rest >> field) fields.push_back(field);
        // The fields after the command start at state (field 3); utime/stime are fields 14 and 15, i.e. indexes 11 and 12 here.
        if (fields.size() < 13) return t;
        t.self = std::strtoull(fields[11].c_str(), nullptr, 10) + std::strtoull(fields[12].c_str(), nullptr, 10);
    }
    t.valid = true;
    return t;
}

}  // namespace

const Static& info() {
    static const Static s = [] {
        Static out;
        out.logical = static_cast<int>(std::thread::hardware_concurrency());
        out.ram_total = meminfo_kb("MemTotal:") * 1024;
        {
            std::ifstream f("/proc/cpuinfo");
            std::string line;
            while (std::getline(f, line)) {
                const size_t colon = line.find(':');
                if (colon == std::string::npos) continue;
                const std::string key = trim(line.substr(0, colon));
                const std::string value = trim(line.substr(colon + 1));
                if (key == "model name" && out.brand.empty()) out.brand = value;
                else if (key == "vendor_id" && out.vendor.empty()) out.vendor = value;
                else if (key == "cpu cores" && out.cores == 0) out.cores = std::atoi(value.c_str());
                else if (key == "cpu MHz" && out.base_mhz == 0) out.base_mhz = static_cast<int>(std::atof(value.c_str()) + 0.5);
            }
        }
        if (out.cores <= 0) out.cores = out.logical;
        int b[4] = {};
        cpu_id(b, 0);
        const int max_leaf = b[0];
        if (max_leaf >= 1) {
            cpu_id(b, 1);
            const unsigned ecx = static_cast<unsigned>(b[2]);
            out.sse42 = (ecx >> 20) & 1;
            out.popcnt = (ecx >> 23) & 1;
            out.cx16 = (ecx >> 13) & 1;
            out.avx = (ecx >> 28) & 1;
            out.fma = (ecx >> 12) & 1;
            if (max_leaf >= 7) {
                int l7[4] = {};
                cpu_id_count(l7, 7, 0);
                const unsigned ebx = static_cast<unsigned>(l7[1]);
                out.avx2 = (ebx >> 5) & 1;
                out.bmi2 = (ebx >> 8) & 1;
                out.avx512f = (ebx >> 16) & 1;
            }
        }
        return out;
    }();
    return s;
}

std::string features_text(const Static& s) {
    std::string out;
    auto add = [&](bool on, const char* name) {
        if (!on) return;
        if (!out.empty()) out += ", ";
        out += name;
    };
    add(s.sse42, "SSE4.2");
    add(s.avx, "AVX");
    add(s.avx2, "AVX2");
    add(s.fma, "FMA3");
    add(s.bmi2, "BMI2");
    add(s.avx512f, "AVX-512");
    return out.empty() ? "unknown" : out;
}

std::string summary_line() {
    const Static& s = info();
    char buf[512];
    std::snprintf(buf, sizeof buf, "%s; %d cores / %d threads; L2 %d KB, L3 %d KB; %d MHz; %s; %.1f GB RAM",
                  s.brand.empty() ? "unknown CPU" : s.brand.c_str(), s.cores, s.logical, s.l2_kb, s.l3_kb, s.base_mhz,
                  features_text(s).c_str(), static_cast<double>(s.ram_total) / (1024.0 * 1024.0 * 1024.0));
    return buf;
}

namespace {
std::mutex g_build_mu;
std::string g_game_build;
ProcTicks g_prev;
}  // namespace

void set_game_build(const char* text) {
    std::lock_guard<std::mutex> lk(g_build_mu);
    g_game_build = text != nullptr ? text : "";
}

const char* game_build() {
    std::lock_guard<std::mutex> lk(g_build_mu);
    return g_game_build.empty() ? nullptr : g_game_build.c_str();
}

Load sample() {
    static std::mutex mu;
    static ProcTicks prev_ticks;
    std::lock_guard<std::mutex> lk(mu);

    Load out;
    const ProcTicks now = read_ticks();
    const int logical = std::max(1, info().logical);
    if (now.valid && prev_ticks.valid) {
        const uint64_t dt = now.total - prev_ticks.total;
        const uint64_t ds = now.self - prev_ticks.self;
        if (dt > 0) {
            out.valid = true;
            out.system_pct = 100.0 * static_cast<double>(dt - (now.idle - prev_ticks.idle)) / static_cast<double>(dt);
            out.process_pct = 100.0 * static_cast<double>(ds) / static_cast<double>(dt);
            out.process_threads = out.process_pct / 100.0 * static_cast<double>(logical);
        }
    }
    if (now.valid) prev_ticks = now;

    std::ifstream statm("/proc/self/statm");
    uint64_t size = 0, resident = 0;
    if (statm >> size >> resident) {
        const long page = ::sysconf(_SC_PAGESIZE);
        out.working_set = resident * static_cast<uint64_t>(page > 0 ? page : 4096);
    }
    out.committed = out.working_set;
    out.ram_avail = meminfo_kb("MemAvailable:") * 1024;
    out.handles = 0;
    return out;
}

std::vector<ThreadLoad> thread_loads(size_t) { return {}; }

}  // namespace nxrt::cpu

#endif  // !_WIN32
