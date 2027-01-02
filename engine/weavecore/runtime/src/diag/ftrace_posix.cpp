// SPDX-License-Identifier: GPL-3.0-or-later
// Frame trace (ftrace) on POSIX platforms: the clock and the zone names are real, the recorder is absent.
//
// src/diag/ftrace.cpp is Windows-only because its writer thread, its crash-safe file handle and its stall sampler are built on Win32.
// The portable half that callers depend on is kept here so that zone macros stay no-ops instead of failing to link:
//
//   * now_ns() is the monotonic clock (platform::now_ns), the same base the frame limiter uses;
//   * zone_id() interns a name once, so a future recorder needs no change at the call sites;
//   * g_on stays false, so Scope never reads the clock and nothing is recorded.
//
// Absent: NXRT_PROF_TRACE produces no file and [prof] trace is ignored. tools/prof/ftrace_report.py has nothing to read on Linux.
// docs/LINUX.md lists this with the other absent diagnostics.
#ifndef _WIN32

#include <atomic>
#include <cstdint>
#include <mutex>
#include <string>
#include <unordered_map>

#include "nxrt/ftrace.h"
#include "nxrt/platform.h"

namespace nxrt::ft {

std::atomic<bool> g_on{false};

uint64_t now_ns() { return static_cast<uint64_t>(platform::now_ns()); }

uint16_t zone_id(const char* name) {
    if (name == nullptr || *name == '\0') return 0;
    static std::mutex mu;
    static std::unordered_map<std::string, uint16_t> ids;
    std::lock_guard<std::mutex> lk(mu);
    auto it = ids.find(name);
    if (it != ids.end()) return it->second;
    const uint16_t id = static_cast<uint16_t>(ids.size());
    ids.emplace(name, id);
    return id;
}

void event(uint16_t, uint64_t, uint64_t, uint32_t) {}
void mark(const char*, uint32_t) {}
void frame() {}
void start_from_config() {}
void stop() {}
bool running() { return false; }

}  // namespace nxrt::ft

#endif  // !_WIN32
