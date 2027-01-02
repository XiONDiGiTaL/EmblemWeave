// SPDX-License-Identifier: GPL-3.0-or-later
// Local performance-session history for the adaptive controller (WeaveCore).
//
// Each measured game session appends one record to a bounded file beside emblemweave.ini. Records compare against the median of
// up to kBaselineWindow prior sessions with the same effective configuration, render path, GPU and driver, so a regression
// is reported as a measured change rather than a guess and a driver update is not mistaken for one. The data stays on the
// local machine and contains no personal information: session ids are the diagnostic CSPRNG ids, configuration is
// represented by a hash of the ini file, and render details are the sizes, upscaler, GPU and driver that actually ran.
//
// The file is plain UTF-8 text with a format header and an FNV-1a checksum over the payload. Saves write a temporary file,
// flush it to the device and replace the history atomically through the platform layer. A damaged file is never trusted:
// callers can quarantine it as `<path>.corrupt` (then `.corrupt.1` ... `.corrupt.9`) and start a fresh history. A file with
// a newer format version is reported as Unsupported and should be left untouched by an older runtime.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::perf::history {

constexpr int kFormatVersion = 1;
constexpr std::size_t kMaxSessions = 32;     // newest records kept; older records are dropped on append/save
constexpr std::size_t kBaselineWindow = 5;   // prior comparable sessions used for the median baseline
constexpr std::uint64_t kMinFrames = 300;    // a session needs 5 s at 60 fps before it becomes evidence
constexpr std::uint64_t kMinDurationMs = 5000;

enum class LoadStatus { Missing, Loaded, Corrupt, Unsupported };
enum class Kind { None, Stable, Improvement, Regression };

struct Record {
    bool completed = false;                   // true only when the runtime closed the session cleanly
    std::string session_id;
    std::int64_t started_unix = 0;
    std::int64_t updated_unix = 0;
    std::string engine_build;
    std::string config_hash;
    // GPU and driver that produced the session, from the live render device. Empty when no device identity was
    // recorded; records without the same identity never form a baseline together.
    std::string gpu_name;
    std::uint32_t gpu_vendor_id = 0;
    std::uint32_t gpu_device_id = 0;
    std::uint32_t gpu_driver_version = 0;   // raw Vulkan driverVersion
    std::string gpu_driver;                 // vendor-formatted driver version
    std::string mode;
    int target_fps = 60;

    // Render path actually used, from render_status (empty/unknown when the runtime had no evaluation).
    std::string upscaler_configured;
    std::string upscaler;
    bool upscaler_fallback = false;
    std::string framegen;
    int render_w = 0, render_h = 0;
    int output_w = 0, output_h = 0;
    int screen_w = 0, screen_h = 0;
    int upscale_percent = 0;

    std::uint64_t frames = 0;                 // measured gameplay frames (menu frames excluded)
    std::uint64_t duration_ms = 0;            // cumulative active frame time, not idle/menu wall time
    std::uint64_t spikes = 0;
    std::uint64_t adjustments = 0;
    double avg_fps = 0.0, low1_fps = 0.0, low01_fps = 0.0;
    double p50_ms = 0.0, p95_ms = 0.0, p99_ms = 0.0, worst_ms = 0.0;
    double cpu_ms = 0.0, gpu_ms = 0.0, pacing_wait_ms = 0.0;
    int vram_percent_peak = -1;
    int shader_backlog_peak = 0;

    // Comparison against the prior baseline at the time this record was last updated.
    std::string comparison = "none";
    int baseline_count = 0;
    double baseline_avg_fps = 0.0, baseline_low1_fps = 0.0, baseline_p99_ms = 0.0;
    double avg_fps_change_pct = 0.0, low1_fps_change_pct = 0.0, p99_change_pct = 0.0;
};

struct Store {
    std::vector<Record> records;              // oldest first
    std::size_t current = static_cast<std::size_t>(-1);   // index of this run's record, or npos
};

struct LoadResult {
    LoadStatus status = LoadStatus::Missing;
    std::string detail;                       // error text, or a short load note
    std::size_t dropped = 0;                  // records dropped to apply kMaxSessions
};

struct Comparison {
    Kind kind = Kind::None;
    bool available = false;                   // false when the current session or a comparable baseline is missing
    int baseline_count = 0;
    double baseline_avg_fps = 0.0, baseline_low1_fps = 0.0, baseline_p99_ms = 0.0;
    double avg_fps_change_pct = 0.0, low1_fps_change_pct = 0.0, p99_change_pct = 0.0;
    std::string note;
};

const char* load_status_name(LoadStatus status);
const char* kind_name(Kind kind);
Kind kind_from_word(const char* word);

std::uint64_t fnv1a64(const void* data, std::size_t size);
std::string checksum_hex(const std::string& payload);
// FNV-1a of the ini file bytes, "missing", "unreadable" or "too-large" (over 1 MiB).
std::string config_fingerprint(const std::string& path);

// Reads and verifies a history file. `out` is reset on every result; only Loaded fills it.
LoadResult load_file(const std::string& path, Store& out);
// Atomically writes the newest records (at most kMaxSessions). False with *error when the write or replace failed.
bool save_file(const std::string& path, const Store& store, std::string* error = nullptr);
// Moves a damaged history file to the first free `<path>.corrupt`, `.corrupt.1` ... `.corrupt.9`.
bool quarantine_file(const std::string& path, std::string* preserved_as = nullptr);

bool valid_record(const Record& record);
bool eligible(const Record& record);          // enough measured frames/time to serve as a baseline
std::string comparison_key(const Record& record);
// Appends a new current session, dropping the oldest records beyond kMaxSessions. Returns its index, or npos if invalid.
std::size_t append_session(Store& store, const Record& record);
void prune(Store& store, std::size_t keep = kMaxSessions);
// Compares `current` with the median of prior comparable records in `store` (never the record at store.current).
Comparison compare(const Store& store, const Record& current);
void apply_comparison(Record& record, const Comparison& comparison);

}  // namespace nxrt::perf::history
