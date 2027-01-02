// SPDX-License-Identifier: GPL-3.0-or-later
// Shared-engine hardening guards and diagnostics. The pure functions here are
// deterministic and unit-tested with synthetic data; runtime hooks call them
// where a guard must not silently return.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::hardening {

// ---- Priority 1: long-session growth and residency telemetry --------------------------------
// Warns when video memory stays at or above `threshold_percent` for `warn_after_ms` while no
// texture demotion has happened. The warning repeats only after a reset (drop below threshold or
// a demotion). Returns true once when a new warning is produced.
struct ResidencyTelemetry {
    int threshold_percent = 82;
    uint64_t warn_after_ms = 30000;
    uint64_t above_since_ms = 0;
    uint64_t last_demotions = 0;
    bool above = false;
    bool warned = false;

    bool update(uint64_t now_ms, int vram_percent, uint64_t total_demotions, std::string* warning = nullptr);
    void reset();
};

// One JSON line for the soak log. The caller appends a newline.
std::string soak_json_line(uint64_t t_ms, uint64_t rss_bytes, uint64_t vram_bytes, uint64_t vram_budget_bytes,
                           int vram_percent, uint64_t demotions, const char* scene, uint64_t audio_batches);

// ---- Priority 2: save timestamp clock audit --------------------------------------------------
// The save header time must come from the host wall clock, never from the steady/uptime clock.
int64_t save_header_timestamp(int64_t wall_unix_seconds, int64_t uptime_seconds);

struct SaveTimestampAudit {
    bool wall_clock = false;
    int64_t header_unix = 0;
    int64_t wall_unix = 0;
    int64_t delta_seconds = 0;
    std::string reason;
};

SaveTimestampAudit audit_save_timestamp(int64_t header_unix, int64_t wall_unix_seconds, int64_t uptime_seconds);

// ---- Priority 3: DLC/update layout validation ------------------------------------------------
enum class DlcLayoutStatus {
    Ok,
    MissingRomfs,
    EmptyRomfs,
    PartialRomfs,
    UnsupportedNup,
    InvalidId,
};

struct DlcEntry {
    uint64_t data_id = 0;
    uint32_t index = 0;
    std::string romfs;
};

struct DlcDiagnostic {
    std::string path;
    DlcLayoutStatus status = DlcLayoutStatus::Ok;
    std::string reason;
};

struct DlcScan {
    std::vector<DlcEntry> entries;
    std::vector<DlcDiagnostic> diagnostics;
};

const char* dlc_status_name(DlcLayoutStatus status);
// Supported layouts: <root>/<16-hex id>/romfs and <root>/<16-hex id>/<numeric n>/romfs.
// A missing/empty/partial romfs, a .nup archive (NUP-embedded DLC), or a folder whose id is not
// an add-on content id of base_app_id produces a diagnostic with a named reason.
DlcScan scan_dlc_layout(const std::string& root, uint64_t base_app_id);

// ---- Priority 4: device-lost diagnostics -----------------------------------------------------
struct SubmissionRecord {
    std::string where;
    uint64_t frame = 0;
    std::string detail;
};

struct DeviceLostBundle {
    std::string where;
    int result = 0;
    uint64_t frames = 0;
    std::string scene;
    std::string gpu;
    std::string driver;
    std::vector<SubmissionRecord> last_submissions;
    std::string breadcrumbs;
    std::vector<std::string> notes;
};

void note_submission(const char* where, uint64_t frame, const char* detail = "");
std::vector<SubmissionRecord> recent_submissions();
void clear_submissions_for_tests();
void set_scene_label(const char* scene);
std::string scene_label();
std::string format_device_lost_bundle(const DeviceLostBundle& bundle);

// CPU-visible stage breadcrumbs plus the optional VK_AMD_buffer_marker availability marker.
void set_breadcrumb_backend(bool requested, bool available);
bool breadcrumb_requested();
bool breadcrumb_available();
void breadcrumb_marker(const char* stage);
std::string breadcrumb_text();

// ---- Priority 5: shader cache completeness ---------------------------------------------------
struct ShaderCompleteness {
    size_t expected = 0;
    size_t present = 0;
    size_t missing = 0;
    std::vector<std::string> missing_hashes;
};

ShaderCompleteness check_shader_completeness(const std::vector<std::string>& expected,
                                             const std::vector<std::string>& present);
std::string shader_completeness_log(const ShaderCompleteness& completeness, const std::string& cache_dir);
std::string shader_cache_rebuild_hint();

// ---- Later guards ----------------------------------------------------------------------------
struct PrepCounter {
    uint64_t calls = 0;
    uint64_t unchanged_repeats = 0;
    uint64_t bc5_fallbacks = 0;
    bool last_valid = false;
    std::string last_hash;

    // Returns true when this preparation repeats the same content hash unchanged.
    bool record(const std::string& content_hash, bool bc5_fallback = false);
    void reset();
};

struct PresentSample {
    uint64_t at_ms = 0;
    double interval_ms = 0;
};

struct PresentTraceSummary {
    size_t samples = 0;
    double mean_interval_ms = 0;
    double p99_interval_ms = 0;
    double implied_fps = 0;
    int dropped_above_cap = 0;
};

PresentTraceSummary summarize_present_trace(const std::vector<PresentSample>& samples, double cap_fps);

// During loads and movies presents are capped to a lower rate. Returns the active cap in fps
// (0 = no cap). `loading_or_movie` is true while a load/movie is active.
int present_cap_fps(bool loading_or_movie);

std::string upscaler_fallback_log(const char* requested, const char* actual, const char* reason);

// Low VRAM budget policy: target amount of video memory to give back when over threshold.
// The result is capped so one demotion pass cannot stall for seconds.
struct LowVramPlan {
    bool demote = false;
    uint64_t target_bytes = 0;
    uint64_t max_pass_bytes = 0;
};

LowVramPlan low_vram_plan(uint64_t usage_bytes, uint64_t budget_bytes, int threshold_percent);

struct BufferRange {
    uint64_t offset = 0;
    uint64_t size = 0;
    bool executable = false;
};

enum class PatchPlacementStatus {
    Ok,
    OutsideSegments,
    AlignmentGap,
    NotExecutable,
};

struct PatchPlacement {
    bool ok = false;
    PatchPlacementStatus status = PatchPlacementStatus::OutsideSegments;
    std::string reason;
};

PatchPlacement validate_patch_placement(uint64_t offset, uint64_t size, const std::vector<BufferRange>& segments);

struct MenuEntry {
    std::string id;
    std::string label;
};

// Duplicate ids or blank labels. Returns one description per collision/invalid entry.
std::vector<std::string> menu_entry_collisions(const std::vector<MenuEntry>& entries);

struct AspectRect {
    double x = 0;
    double y = 0;
    double w = 0;
    double h = 0;
};

struct UltrawideLayout {
    AspectRect picture;
    AspectRect ui_16_9;   // centred 16:9 UI/HUD area inside the picture
    double hud_scale = 1.0;
};

// Maps a wider-than-16:9 window to a picture rect and the centred 16:9 UI area kept at 16:9.
UltrawideLayout ultrawide_layout(int window_w, int window_h);

// Controller focus after a load transition: input is ignored until the load has ended,
// the window has focus and the controller is connected.
struct FocusAfterLoad {
    bool loaded = true;
    bool focused = true;
    bool controller_connected = true;
    bool input_allowed = false;

    void on_focus(bool has_focus);
    void on_controller(bool connected);
    void on_load_start();
    void on_load_end();
    bool update();
};

// Audio focus recovery for device-clock sinks (including 5.1): after focus loss the queue is
// rebased instead of letting the sink drain or accumulate stale latency.
struct AudioFocusClock {
    bool focused = true;
    bool rebase_needed = false;
    uint64_t queue_ms = 0;
    uint64_t underruns = 0;

    // Returns the adjusted queue target in milliseconds.
    uint64_t update(bool has_focus, uint64_t current_queue_ms, uint64_t base_target_ms, uint64_t channels);
};

struct HdrTargetPlan {
    int target_index = 0;
    bool multiple_monitors = false;
    bool enable_os_hdr = false;
    bool use_float16_scene = false;
    std::string note;
};

HdrTargetPlan hdr_target_plan(const std::vector<bool>& monitor_hdr_capable, int preferred_index, bool game_hdr_on,
                              bool intel_mesa_gpu);

// A clear refusal message for CPUs missing the baseline instruction set.
std::string old_cpu_refusal(bool sse42, bool popcnt, bool cx16);

}  // namespace nxrt::hardening
