// SPDX-License-Identifier: GPL-3.0-or-later
// Display state capture and restoration (display_state.h, Issue #78). A play session records every monitor's desktop mode,
// Windows HDR (advanced colour) state and SDR white level before it changes anything, writes that snapshot beside emblemweave.ini,
// and puts back only what EmblemWeave itself changed:
//
//   * Mode: exclusive fullscreen changed the desktop mode. Only a monitor whose mode differs right after the switch is owned.
//   * HDR: Windows HDR is NEVER touched by default ([display] windows_hdr = preserve). When the player opts in (auto/on),
//     EmblemWeave enables it on the target monitor and records that it owns that change. A mode switch that takes HDR with it
//     also records ownership when the state actually changed.
//
// Ownership is per monitor. Restore queries the current state first and compares it with what EmblemWeave last applied:
// if the value is unchanged from the capture nothing is written; if it differs from what EmblemWeave applied, the user or
// another program changed it, so it is left alone; only a value EmblemWeave applied is put back.
//
// The snapshot outlives a crash. If a restore fails, the pending part stays in the snapshot for a later attempt (up to
// kDisplayRestoreMaxAttempts) instead of being dropped after the first refusal. The restore algorithm and the snapshot file
// are portable and tested with a fake backend (tests/gfx/test_display_state.cpp). Capturing and applying are Windows-only
// (win_display_state.cpp); on other hosts capture() returns false and the session helpers never change anything.
#pragma once

#include <cstdint>
#include <string>

namespace nxrt::extras {

// The desktop mode fields EmblemWeave can change and put back (DEVMODE's dmPelsWidth .. dmDisplayOrientation).
struct DisplayMode {
    int width = 0;
    int height = 0;
    int bits = 0;
    int hz = 0;
    int orientation = 0;   // 0, 90, 180, 270 (DEVMODE dmDisplayOrientation in degrees)
    int x = 0;
    int y = 0;

    bool operator==(const DisplayMode& o) const {
        return width == o.width && height == o.height && bits == o.bits && hz == o.hz && orientation == o.orientation && x == o.x && y == o.y;
    }
    bool operator!=(const DisplayMode& o) const { return !(*this == o); }
};

// One monitor as it was before the session changed anything, plus what EmblemWeave owns on it since.
struct MonitorState {
    std::string device;          // the GDI device name, e.g. \\.\DISPLAY1
    DisplayMode mode;
    bool hdr_supported = false;  // Windows says this monitor supports HDR
    bool hdr_enabled = false;    // the user has HDR on for this monitor (the original state)
    float sdr_white_nits = 0.f;  // Windows "SDR content brightness", 0 when the query failed
    bool primary = false;
    bool mode_known = false;     // EnumDisplaySettingsEx answered
    bool hdr_known = false;      // the CCD query answered
    std::string monitor_path;    // stable CCD monitor device path when known: detects a reused device name

    // Ownership tracked for this session (persisted in the snapshot):
    bool mode_owned = false;           // EmblemWeave changed the desktop mode on this monitor
    DisplayMode mode_applied;          // the mode EmblemWeave's switch left on the monitor
    bool mode_applied_known = false;   // mode_applied is valid (otherwise a changed mode is restored without comparison)
    bool hdr_owned = false;            // EmblemWeave changed Windows HDR on this monitor
    bool hdr_applied = false;          // the HDR value EmblemWeave last set (or observed after its mode switch)
    bool hdr_external = false;         // the user or another program changed HDR during the session: never put it back
};

struct DisplayState {
    std::int64_t captured_ms = 0;   // unix time of the capture, for the log
    int count = 0;
    MonitorState monitors[16];      // more than any desktop this runs on; EnumDisplayMonitors is capped to this
};

// Which captured settings this run may put back. `mode` and `hdr` are the aggregate flags (true when any monitor is owned).
// `per_monitor` marks a snapshot whose MonitorState ownership flags are authoritative; snapshots written before ownership
// tracking (nxdisplay 1) have no flags and fall back to the aggregate behaviour for compatibility. `attempts` counts failed
// restore attempts that kept the snapshot for another try.
struct DisplayChanges {
    bool mode = false;
    bool hdr = false;
    bool per_monitor = false;
    int attempts = 0;
    bool any() const { return mode || hdr; }
};

// The OS side of a restore: current values and the setters. The fake in the tests implements this without a desktop.
struct DisplayBackend {
    virtual ~DisplayBackend() = default;
    // False, with a reason, when the monitor is no longer attached or the OS refuses the query.
    virtual bool current_mode(const std::string& device, DisplayMode* out, std::string* why) = 0;
    virtual bool apply_mode(const std::string& device, const DisplayMode& want, std::string* why) = 0;
    virtual bool current_hdr(const std::string& device, bool* supported, bool* enabled, std::string* why) = 0;
    virtual bool apply_hdr(const std::string& device, bool enable, std::string* why) = 0;
    // A stable identity for the monitor behind `device` (the CCD monitor device path). False when the host cannot tell;
    // a captured monitor with no identity is matched by device name only. Optional so simple backends need not implement it.
    virtual bool monitor_identity(const std::string& device, std::string* id, std::string* why) {
        (void)device;
        (void)id;
        if (why) *why = "monitor identity is not available";
        return false;
    }
};

struct RestoreReport {
    int restored_mode = 0;
    int restored_hdr = 0;
    int unchanged = 0;   // the setting still matched the capture (or was already put back); nothing was written
    int missing = 0;     // the monitor is gone (unplugged, disabled or reassigned); skipped
    int failed = 0;      // the OS refused a write
    int external = 0;    // changed by the user or another program since EmblemWeave applied it; left alone
    int pending = 0;     // monitors whose settings still need another restore attempt
    std::string detail;

    bool ok() const { return failed == 0; }
};

// Puts back only what the captured session owns. Every monitor is independent: a monitor that is gone is skipped, a refused
// write does not stop the others, a value that already matches the capture is never written, and a value changed outside
// EmblemWeave since it was applied is left untouched. A legacy snapshot (per_monitor false) keeps the old aggregate rule.
RestoreReport restore_display_state(const DisplayState& captured, const DisplayChanges& changed, DisplayBackend& backend);

// The snapshot file beside emblemweave.ini. A single line per monitor, so a half-written file is detected instead of applied.
// The current format is nxdisplay 2; nxdisplay 1 snapshots still load.
bool save_display_state(const DisplayState& state, const DisplayChanges& changed, const std::string& path, std::string* err);
bool load_display_state(DisplayState* state, DisplayChanges* changed, const std::string& path, std::string* err);

// Windows: captures every attached monitor. False when nothing could be read (the caller keeps running without a snapshot).
bool capture_display_state(DisplayState* out, std::string* err = nullptr);

// The sidecar path for an ini: "<ini>.display-state", or "" when there is no ini.
std::string display_state_path(const std::string& ini_path);

// How many times a failed restore keeps the snapshot before it is dropped as unrecoverable.
inline constexpr int kDisplayRestoreMaxAttempts = 3;

// What the F1 page and the log report about Windows HDR on a monitor.
struct DisplayHdrStatus {
    std::string device;
    bool available = false;          // a monitor was found and its HDR state could be read
    bool supported = false;          // Windows reports HDR support on the monitor
    bool enabled = false;            // Windows HDR is on now
    bool originally_enabled = false; // the state captured when the session started
    bool owned = false;              // EmblemWeave changed it in this session
    bool applied = false;            // the value EmblemWeave last applied (valid when owned)
    bool externally_changed = false; // changed outside EmblemWeave since it was applied
    std::string reason;              // why the state is not available / what was detected
};

// Result of an explicit Windows HDR change for the session (F1 button or startup management).
struct HdrChangeResult {
    bool ok = false;
    bool supported = false;
    bool already = false;   // the monitor already had the requested state; nothing was written
    bool changed = false;   // the OS accepted the write and the new state was verified
    bool owned = false;     // EmblemWeave now owns the change and will restore the original state on exit
    std::string device;
    std::string reason;
};

// Portable session operations. Each has an overload that takes a backend (tests use a fake desktop) and one that uses the
// real Windows backend (a no-op off Windows).
RestoreReport restore_display_session(const std::string& ini_path, DisplayBackend& backend);   // alias of end_display_session(ini, backend)
RestoreReport end_display_session(const std::string& ini_path, DisplayBackend& backend);
// Restores a snapshot left by an earlier session (crash, kill, power loss). Returns true when the file is resolved (removed);
// false when failures kept it for another attempt. Unreadable left-overs are dropped so they are not retried forever.
bool recover_display_session(const std::string& ini_path, DisplayBackend& backend, RestoreReport* report = nullptr);
// Marks exclusive fullscreen's real changes: only monitors whose mode actually changed right after the switch become owned,
// and HDR is owned only where the state actually changed from the capture.
void mark_display_session_exclusive(const std::string& ini_path, DisplayBackend& backend);
// Watches the owned values for outside changes (called about once a second): a value the user changed is released from
// ownership (hdr_external / mode no longer owned) and never put back.
void poll_display_session(const std::string& ini_path, DisplayBackend& backend);
// Windows HDR management on the session's target monitor (1-based [display] monitor, 0 = primary). Enabling a monitor that
// was already on, or disabling one EmblemWeave does not own, never changes the user's state.
HdrChangeResult set_display_session_hdr(const std::string& ini_path, int monitor, bool enable, DisplayBackend& backend);
DisplayHdrStatus display_hdr_status(const std::string& ini_path, int monitor, DisplayBackend& backend);

// The same operations with the real Windows backend. They do nothing (and report why) off Windows.
RestoreReport restore_display_session(const std::string& ini_path);
RestoreReport end_display_session(const std::string& ini_path);
bool recover_display_session(const std::string& ini_path, RestoreReport* report = nullptr);
void mark_display_session_exclusive(const std::string& ini_path);
void poll_display_session(const std::string& ini_path);
HdrChangeResult set_display_session_hdr(const std::string& ini_path, int monitor, bool enable);
DisplayHdrStatus display_hdr_status(const std::string& ini_path, int monitor);

// Windows-only: begins a session. Recovers a stale snapshot first (before capturing a new session); if a failed recovery keeps
// the old snapshot, the new session does not overwrite it. Then captures the desktop and writes a fresh snapshot. No-op when
// there is no ini path or capture is unavailable.
void begin_display_session(const std::string& ini_path);

// The real Windows backend and a factory for it. Off Windows the factory returns nullptr.
DisplayBackend* win_display_backend();

}  // namespace nxrt::extras
