// SPDX-License-Identifier: GPL-3.0-or-later
// Gauges, the soak sampler and the hitch log on POSIX platforms.
//
// src/diag/gauge.cpp is Windows-only because the sampler reads Win32 process counters (handles, GDI/USER objects, pagefile) and the
// hitch log writes through the Windows logger. What is real here:
//
//   * the gauge registry: registration, replacement by name, removal, and a sorted snapshot, so code that reports counters
//     (nvn.*, vk.*, the loader, ...) compiles and answers correctly;
//   * hitch_ticks() and the phase totals: a monotonic nanosecond clock and per-phase counters, so timing scopes measure real time;
//   * hitch_add_counter() and the render-thread / game-present thread flags.
//
// Absent: the soak CSV (`[diag] soak_csv`) and the periodic hitch summary. soak_start/stop do nothing, and the hitch line is never
// logged. A run on Linux therefore has gauges but no soak file; docs/LINUX.md lists this with the other absent diagnostics.
#ifndef _WIN32

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <map>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

#include "nxrt/gauge.h"
#include "nxrt/platform.h"

namespace nxrt {
namespace {

std::mutex& gauge_mu() {
    static std::mutex mu;
    return mu;
}

std::map<std::string, std::function<int64_t()>>& gauges() {
    static std::map<std::string, std::function<int64_t()>> map;
    return map;
}

thread_local bool t_on_render_thread = false;
thread_local bool t_on_game_present_thread = false;

std::atomic<uint64_t> g_phase_ticks[kHpCount] = {};

// The presented-frame ring behind the F1 menu's graph and the crash report's summary. diag_frame_tick (diag_posix.cpp)
// calls posix_note_frame; the Windows gauge.cpp fills its own ring from hitch_on_frame.
constexpr size_t kFrameRing = 8192;
std::mutex g_frame_mu;
std::atomic<uint64_t> g_frame_count{0};
std::atomic<uint64_t> g_last_frame_ns{0};
float g_frame_ms[kFrameRing] = {};
size_t g_frame_pos = 0;   // next slot
size_t g_frame_have = 0;  // valid entries (up to kFrameRing)

std::mutex& counter_mu() {
    static std::mutex mu;
    return mu;
}

std::vector<std::pair<std::string, uint64_t (*)()>>& counters() {
    static std::vector<std::pair<std::string, uint64_t (*)()>> list;
    return list;
}

}  // namespace

void gauge_register(const char* name, std::function<int64_t()> fn) {
    if (name == nullptr || !fn) return;
    std::lock_guard<std::mutex> lk(gauge_mu());
    gauges()[name] = std::move(fn);
}

void gauge_unregister(const char* name) {
    if (name == nullptr) return;
    std::lock_guard<std::mutex> lk(gauge_mu());
    gauges().erase(name);
}

std::vector<std::pair<std::string, int64_t>> gauge_read_all() {
    std::lock_guard<std::mutex> lk(gauge_mu());
    std::vector<std::pair<std::string, int64_t>> out;
    out.reserve(gauges().size());
    for (auto& [name, fn] : gauges()) out.emplace_back(name, fn ? fn() : 0);
    return out;  // std::map keeps the names sorted
}

GaugeCounter::GaugeCounter(const char* name) : name_(name != nullptr ? name : "") {
    gauge_register(name_.c_str(), [this] { return v_.load(std::memory_order_relaxed); });
}

GaugeCounter::~GaugeCounter() { gauge_unregister(name_.c_str()); }

void soak_start() {}
void soak_stop() {}
void soak_note_frame() {}

// Called by diag_frame_tick on POSIX (declared in diag_posix.cpp): one presented frame at `now_ns`.
void posix_note_frame(uint64_t now_ns) {
    const uint64_t prev = g_last_frame_ns.exchange(now_ns, std::memory_order_relaxed);
    g_frame_count.fetch_add(1, std::memory_order_relaxed);
    if (prev == 0 || now_ns <= prev) return;
    const float ms = static_cast<float>(now_ns - prev) / 1.0e6f;
    std::lock_guard<std::mutex> lk(g_frame_mu);
    g_frame_ms[g_frame_pos] = ms;
    g_frame_pos = (g_frame_pos + 1) % kFrameRing;
    if (g_frame_have < kFrameRing) ++g_frame_have;
}

size_t frame_times_recent(float* ms, size_t n) {
    if (ms == nullptr || n == 0) return 0;
    std::lock_guard<std::mutex> lk(g_frame_mu);
    const size_t have = std::min(n, g_frame_have);
    for (size_t i = 0; i < have; ++i) {
        const size_t slot = (g_frame_pos + kFrameRing - have + i) % kFrameRing;
        ms[i] = g_frame_ms[slot];
    }
    return have;
}

double hitch_phase_total_ms(int phase) {
    if (phase < 0 || phase >= kHpCount) return 0.0;
    return static_cast<double>(g_phase_ticks[phase].load(std::memory_order_relaxed)) / 1.0e6;
}

bool hitch_frame_age(uint64_t* frames, double* age_ms) {
    const uint64_t n = g_frame_count.load(std::memory_order_relaxed);
    if (n == 0) return false;
    if (frames != nullptr) *frames = n;
    if (age_ms != nullptr) {
        const uint64_t last = g_last_frame_ns.load(std::memory_order_relaxed);
        *age_ms = last == 0 ? 0.0 : static_cast<double>(platform::now_ns() - last) / 1.0e6;
    }
    return true;
}

std::string frame_times_summary(double window_s) {
    const size_t want = window_s > 0.0 ? static_cast<size_t>(std::min(30.0, window_s) * 1000.0) : 1000;
    std::vector<float> times(want);
    const size_t n = frame_times_recent(times.data(), times.size());
    if (n == 0) return "frames: none yet\n";
    double sum = 0.0;
    float worst = 0.0f;
    for (size_t i = 0; i < n; ++i) {
        sum += times[i];
        worst = std::max(worst, times[i]);
    }
    const double mean = sum / static_cast<double>(n);
    char line[256];
    std::snprintf(line, sizeof line, "frames: %zu, mean %.1f ms (%.1f fps), worst %.1f ms\n", n, mean, mean > 0.0 ? 1000.0 / mean : 0.0,
                  static_cast<double>(worst));
    return line;
}

void hitch_add_counter(const char* label, uint64_t (*fn)()) {
    if (label == nullptr || fn == nullptr) return;
    std::lock_guard<std::mutex> lk(counter_mu());
    for (auto& [name, existing] : counters()) {
        if (name == label) {
            existing = fn;
            return;
        }
    }
    counters().emplace_back(label, fn);
}

void hitch_add_level(const char*, int64_t (*)()) {}
void hitch_start() {}
void hitch_stop() {}

uint64_t hitch_ticks() { return static_cast<uint64_t>(platform::now_ns()); }

void hitch_phase_add(int phase, uint64_t ticks) {
    if (phase < 0 || phase >= kHpCount) return;
    g_phase_ticks[phase].fetch_add(ticks, std::memory_order_relaxed);
}

void hitch_set_render_thread() { t_on_render_thread = true; }
bool hitch_on_render_thread() { return t_on_render_thread; }
void hitch_note_game_present() { t_on_game_present_thread = true; }
bool hitch_on_game_present_thread() { return t_on_game_present_thread; }

}  // namespace nxrt

#endif  // !_WIN32
