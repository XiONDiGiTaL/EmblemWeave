// SPDX-License-Identifier: GPL-3.0-or-later
// Diagnostic session and breadcrumb ring (declared in nxrt/diag.h).
//
// A crash report is most useful when it can be tied to one run and to the last few things the runtime did. The session id
// is generated once per process from the OS CSPRNG, so reports and logs from different runs can be matched without any
// personal information. The breadcrumb ring is deliberately small and only records important state changes, not every log
// line: allocating and formatting on every frame would make the diagnostic tooling part of the performance problem.
//
// This file is portable: it uses platform::random_bytes, platform::now_ns, platform::thread_id and platform::process_id,
// so the same implementation runs in the Windows runtime and in a full POSIX build.
#include "nxrt/diag.h"

#include <array>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

#include "nxrt/platform.h"

namespace nxrt {
namespace {

constexpr size_t kEventRing = 32;
constexpr size_t kMaxSubsystem = 32;
constexpr size_t kMaxText = 240;

struct Event {
    uint64_t seq = 0;
    int64_t ms = 0;   // milliseconds since the session's epoch
    uint32_t tid = 0;
    std::string subsystem;
    std::string text;
};

std::mutex g_mu;
std::array<Event, kEventRing> g_events;
size_t g_next = 0;
size_t g_count = 0;
uint64_t g_seq = 0;
int64_t g_epoch_ns = 0;
std::string g_session_id;
std::once_flag g_session_once;

// Truncate on a UTF-8 boundary; event text is usually ASCII, but mod names and paths need not be.
std::string bounded(const char* s, size_t cap) {
    if (!s) return {};
    std::string out(s);
    for (char& c : out)
        if (c == '\n' || c == '\r') c = ' ';
    if (out.size() > cap) {
        out.resize(cap);
        while (!out.empty() && (static_cast<unsigned char>(out.back()) & 0xC0) == 0x80) out.pop_back();
        out += "...";
    }
    return out;
}

void ensure_session_locked() {
    if (!g_session_id.empty()) return;
    unsigned char bytes[8] = {};
    if (!platform::random_bytes(bytes, sizeof bytes)) {
        // The platform's CSPRNG is unavailable (or this is a test double): a process/timestamp mix still separates runs.
        const uint64_t mixed = static_cast<uint64_t>(platform::now_ns()) ^
                               (static_cast<uint64_t>(platform::process_id()) << 32) ^
                               static_cast<uint64_t>(platform::thread_id());
        std::memcpy(bytes, &mixed, sizeof mixed);
    }
    char text[sizeof bytes * 2 + 1] = {};
    for (size_t i = 0; i < sizeof bytes; ++i)
        std::snprintf(text + i * 2, sizeof text - i * 2, "%02x", static_cast<unsigned>(bytes[i]));
    g_session_id.assign(text, sizeof bytes * 2);
    g_epoch_ns = platform::now_ns();
}

void ensure_session() {
    std::call_once(g_session_once, [] {
        std::lock_guard<std::mutex> lk(g_mu);
        ensure_session_locked();
    });
}

}  // namespace

void diag_session_begin() {
    ensure_session();
    std::lock_guard<std::mutex> lk(g_mu);
    g_next = g_count = 0;
    g_seq = 0;
    g_epoch_ns = platform::now_ns();
}

const char* diag_session_id() {
    ensure_session();
    return g_session_id.c_str();  // generated once and never changed, so the pointer stays valid for the process
}

void diag_note_event(const char* subsystem, const char* text) {
    if ((!subsystem || !*subsystem) && (!text || !*text)) return;
    ensure_session();
    const uint32_t tid = platform::thread_id();
    const int64_t now = platform::now_ns();
    std::string sub = bounded(subsystem && *subsystem ? subsystem : "runtime", kMaxSubsystem);
    std::string body = bounded(text ? text : "", kMaxText);
    std::lock_guard<std::mutex> lk(g_mu);
    Event& e = g_events[g_next];
    e.seq = ++g_seq;
    e.ms = now >= g_epoch_ns ? (now - g_epoch_ns) / 1000000 : 0;
    e.tid = tid;
    e.subsystem = std::move(sub);
    e.text = std::move(body);
    g_next = (g_next + 1) % kEventRing;
    if (g_count < kEventRing) ++g_count;
}

std::vector<std::string> diag_recent_events() {
    ensure_session();
    std::lock_guard<std::mutex> lk(g_mu);
    std::vector<std::string> out;
    out.reserve(g_count);
    const size_t start = (g_next + kEventRing - g_count) % kEventRing;
    for (size_t i = 0; i < g_count; ++i) {
        const Event& e = g_events[(start + i) % kEventRing];
        char prefix[96];
        std::snprintf(prefix, sizeof prefix, "[%9.3f tid=%lu %s] ", static_cast<double>(e.ms) / 1000.0,
                      static_cast<unsigned long>(e.tid), e.subsystem.c_str());
        out.emplace_back(std::string(prefix) + e.text);
    }
    return out;
}

void diag_clear_events() {
    ensure_session();
    std::lock_guard<std::mutex> lk(g_mu);
    g_next = g_count = 0;
    g_seq = 0;
}

}  // namespace nxrt