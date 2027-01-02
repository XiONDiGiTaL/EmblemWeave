// SPDX-License-Identifier: GPL-3.0-or-later
// Display state restore (display_state.h, Issue #78): the snapshot file, and the rule that only settings this run changed
// are put back. A fake backend stands in for the desktop, so every path (unchanged, restored, monitor gone, refused write,
// HDR) runs on a machine with no displays to change.
#include <cstdio>
#include <string>
#include <vector>

#include "test_framework.h"

#include "extras/display_state.h"

NXTEST_GROUP(display_state)

namespace {

namespace ds = nxrt::extras;

struct FakeMonitor {
    std::string device;
    ds::DisplayMode mode;
    bool hdr_supported = false;
    bool hdr_enabled = false;
    bool present = true;
    bool refuse_mode = false;
    bool refuse_hdr = false;
    std::string identity;   // empty: not reported
};

struct FakeBackend final : ds::DisplayBackend {
    std::vector<FakeMonitor> monitors;
    int mode_writes = 0;
    int hdr_writes = 0;

    FakeMonitor* find(const std::string& device) {
        for (FakeMonitor& m : monitors)
            if (m.device == device) return &m;
        return nullptr;
    }
    bool current_mode(const std::string& device, ds::DisplayMode* out, std::string* why) override {
        FakeMonitor* m = find(device);
        if (!m || !m->present) {
            if (why) *why = "not attached";
            return false;
        }
        *out = m->mode;
        return true;
    }
    bool apply_mode(const std::string& device, const ds::DisplayMode& want, std::string* why) override {
        FakeMonitor* m = find(device);
        if (!m || !m->present) {
            if (why) *why = "not attached";
            return false;
        }
        if (m->refuse_mode) {
            if (why) *why = "driver refused";
            return false;
        }
        ++mode_writes;
        m->mode = want;
        return true;
    }
    bool current_hdr(const std::string& device, bool* supported, bool* enabled, std::string* why) override {
        FakeMonitor* m = find(device);
        if (!m || !m->present) {
            if (why) *why = "not attached";
            return false;
        }
        *supported = m->hdr_supported;
        *enabled = m->hdr_enabled;
        return true;
    }
    bool apply_hdr(const std::string& device, bool enable, std::string* why) override {
        FakeMonitor* m = find(device);
        if (!m || !m->present) {
            if (why) *why = "not attached";
            return false;
        }
        if (m->refuse_hdr) {
            if (why) *why = "policy";
            return false;
        }
        ++hdr_writes;
        m->hdr_enabled = enable;
        return true;
    }
    bool monitor_identity(const std::string& device, std::string* id, std::string* why) override {
        FakeMonitor* m = find(device);
        if (!m || !m->present) {
            if (why) *why = "not attached";
            return false;
        }
        if (m->identity.empty()) return false;
        *id = m->identity;
        return true;
    }
};

ds::DisplayMode mode(int w, int h, int hz) {
    ds::DisplayMode m;
    m.width = w;
    m.height = h;
    m.bits = 32;
    m.hz = hz;
    return m;
}

ds::DisplayState two_monitors() {
    ds::DisplayState s;
    s.count = 2;
    s.captured_ms = 1700000000000;
    s.monitors[0].device = "\\\\.\\DISPLAY1";
    s.monitors[0].mode = mode(2560, 1440, 144);
    s.monitors[0].mode_known = true;
    s.monitors[0].hdr_supported = true;
    s.monitors[0].hdr_enabled = true;
    s.monitors[0].hdr_known = true;
    s.monitors[0].sdr_white_nits = 203.f;
    s.monitors[0].primary = true;
    s.monitors[1].device = "\\\\.\\DISPLAY2";
    s.monitors[1].mode = mode(1920, 1080, 60);
    s.monitors[1].mode_known = true;
    s.monitors[1].hdr_known = true;
    return s;
}

FakeBackend backend_for(const ds::DisplayState& s) {
    FakeBackend b;
    for (int i = 0; i < s.count; ++i) {
        FakeMonitor m;
        m.device = s.monitors[i].device;
        m.mode = s.monitors[i].mode;
        m.hdr_supported = s.monitors[i].hdr_supported;
        m.hdr_enabled = s.monitors[i].hdr_enabled;
        b.monitors.push_back(m);
    }
    return b;
}

}  // namespace

NXTEST(a_session_that_changed_nothing_writes_nothing) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].mode = mode(800, 600, 60);   // the user changed it during play; not ours to undo
    const ds::RestoreReport r = ds::restore_display_state(captured, ds::DisplayChanges{}, backend);
    CHECK_EQ(backend.mode_writes, 0);
    CHECK_EQ(backend.hdr_writes, 0);
    CHECK_EQ(r.restored_mode, 0);
    CHECK(r.ok());
}

NXTEST(a_changed_mode_is_put_back_and_reported) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].mode = mode(1920, 1080, 120);   // what exclusive fullscreen picked
    ds::DisplayChanges changed;
    changed.mode = true;
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(backend.mode_writes, 1);
    CHECK(backend.monitors[0].mode == captured.monitors[0].mode);
    CHECK(backend.monitors[1].mode == captured.monitors[1].mode);   // untouched monitor: no write
    CHECK_EQ(r.restored_mode, 1);
    CHECK_EQ(r.unchanged, 1);   // DISPLAY2 already matched
    CHECK(r.ok());
    CHECK(r.detail.find("DISPLAY1: mode restored") != std::string::npos);
}

NXTEST(hdr_is_restored_only_when_the_mode_change_took_it) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].hdr_enabled = false;   // the mode switch turned HDR off
    ds::DisplayChanges changed;
    changed.mode = changed.hdr = true;
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(backend.hdr_writes, 1);
    CHECK(backend.monitors[0].hdr_enabled);
    CHECK_EQ(r.restored_hdr, 1);
}

NXTEST(hdr_is_left_alone_when_this_run_did_not_change_it) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].hdr_enabled = false;
    ds::DisplayChanges changed;
    changed.mode = true;   // mode only, so HDR is not ours
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(backend.hdr_writes, 0);
    CHECK_EQ(r.restored_hdr, 0);
    CHECK(!backend.monitors[0].hdr_enabled);
}

NXTEST(a_monitor_that_is_gone_is_skipped_not_failed) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].present = false;
    ds::DisplayChanges changed;
    changed.mode = true;
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(r.missing, 1);
    CHECK_EQ(r.failed, 0);
    CHECK(r.ok());   // an unplugged monitor is not a restore failure
    CHECK_EQ(backend.mode_writes, 0);
}

NXTEST(a_refused_write_does_not_stop_the_other_monitor) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].mode = mode(1280, 720, 60);
    backend.monitors[0].refuse_mode = true;
    backend.monitors[1].mode = mode(1024, 768, 60);
    ds::DisplayChanges changed;
    changed.mode = true;
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(r.failed, 1);
    CHECK_EQ(r.restored_mode, 1);
    CHECK(!r.ok());
    CHECK(backend.monitors[1].mode == captured.monitors[1].mode);
    CHECK(r.detail.find("DISPLAY1: mode restore failed") != std::string::npos);
}

NXTEST(a_refused_hdr_write_is_reported) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].hdr_enabled = false;
    backend.monitors[0].refuse_hdr = true;
    ds::DisplayChanges changed;
    changed.hdr = true;
    const ds::RestoreReport r = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(r.failed, 1);
    CHECK(!r.ok());
}

NXTEST(a_second_restore_writes_nothing) {
    const ds::DisplayState captured = two_monitors();
    FakeBackend backend = backend_for(captured);
    backend.monitors[0].mode = mode(800, 600, 60);
    backend.monitors[0].hdr_enabled = false;
    ds::DisplayChanges changed;
    changed.mode = changed.hdr = true;
    ds::restore_display_state(captured, changed, backend);
    const int modes = backend.mode_writes, hdrs = backend.hdr_writes;
    const ds::RestoreReport again = ds::restore_display_state(captured, changed, backend);
    CHECK_EQ(backend.mode_writes, modes);
    CHECK_EQ(backend.hdr_writes, hdrs);
    CHECK_EQ(again.restored_mode, 0);
    CHECK_EQ(again.restored_hdr, 0);
    CHECK_EQ(again.unchanged, 4);   // two monitors x two settings
}

NXTEST(a_snapshot_round_trips_through_the_file) {
    const ds::DisplayState captured = two_monitors();
    ds::DisplayChanges changed;
    changed.mode = changed.hdr = true;
    const std::string path = "display_state_test.snapshot";
    std::string err;
    REQUIRE(ds::save_display_state(captured, changed, path, &err));

    ds::DisplayState loaded;
    ds::DisplayChanges loaded_changes;
    REQUIRE(ds::load_display_state(&loaded, &loaded_changes, path, &err));
    CHECK_EQ(loaded.count, 2);
    CHECK_EQ(loaded.captured_ms, captured.captured_ms);
    CHECK(loaded_changes.mode && loaded_changes.hdr);
    CHECK_EQ(loaded.monitors[0].device, std::string("\\\\.\\DISPLAY1"));
    CHECK(loaded.monitors[0].mode == captured.monitors[0].mode);
    CHECK(loaded.monitors[0].hdr_enabled);
    CHECK(loaded.monitors[0].primary);
    CHECK_EQ(loaded.monitors[0].sdr_white_nits, 203.f);
    CHECK(loaded.monitors[1].hdr_known);
    CHECK(!loaded.monitors[1].hdr_enabled);
    std::remove(path.c_str());
}

NXTEST(a_truncated_monitor_line_does_not_hide_the_others) {
    const std::string path = "display_state_test_truncated.snapshot";
    std::FILE* f = std::fopen(path.c_str(), "wb");
    REQUIRE(f != nullptr);
    std::fputs("nxdisplay 1\ntime 12\nchanged 0 0\nmon \\\\.\\DISPLAY1 1 2\n"
               "mon \\\\.\\DISPLAY2 1920 1080 32 60 0 0 0 0 0 203000 0 1 1\n",
               f);
    std::fclose(f);
    ds::DisplayState state;
    ds::DisplayChanges changed;
    std::string err;
    REQUIRE(ds::load_display_state(&state, &changed, path, &err));
    CHECK_EQ(state.count, 1);   // the truncated line is dropped, the good one stays
    CHECK_EQ(state.monitors[0].device, std::string("\\\\.\\DISPLAY2"));
    std::remove(path.c_str());
}

NXTEST(a_file_that_is_not_a_snapshot_is_refused) {
    const std::string path = "display_state_test_bad.snapshot";
    std::FILE* f = std::fopen(path.c_str(), "wb");
    REQUIRE(f != nullptr);
    std::fputs("something else\n", f);
    std::fclose(f);
    ds::DisplayState state;
    ds::DisplayChanges changed;
    std::string err;
    CHECK(!ds::load_display_state(&state, &changed, path, &err));
    CHECK(!err.empty());
    std::remove(path.c_str());
}

NXTEST(a_missing_snapshot_is_reported_without_reading_anything) {
    ds::DisplayState state;
    ds::DisplayChanges changed;
    std::string err;
    CHECK(!ds::load_display_state(&state, &changed, "display_state_test_absent.snapshot", &err));
    CHECK(!err.empty());
}

NXTEST(the_snapshot_path_sits_beside_the_ini) {
    CHECK_EQ(ds::display_state_path("emblemweave.ini"), std::string("emblemweave.ini.display-state"));
    CHECK_EQ(ds::display_state_path(""), std::string(""));
}

// --- the real desktop ------------------------------------------------------------------------------------------------
// These touch the machine's display APIs, so they only run when NXRT_DISPLAY_LIVE_TEST=1. Both write only the value that is
// already there: the mode setter is asked for the current mode and the HDR setter for the current HDR state, so a passing run
// proves the calls are accepted without changing what anyone sees.

namespace {

bool live_enabled() {
    const char* v = std::getenv("NXRT_DISPLAY_LIVE_TEST");
    return v && *v && std::string(v) != "0";
}

}  // namespace

NXTEST(live_capture_reads_this_desktop) {
    if (!live_enabled()) {
        std::printf("display_state: live test skipped (NXRT_DISPLAY_LIVE_TEST is not set)\n");
        return;
    }
    ds::DisplayState state;
    std::string err;
    REQUIRE(ds::capture_display_state(&state, &err));
    CHECK(state.count >= 1);
    CHECK(state.captured_ms > 0);
    for (int i = 0; i < state.count; ++i) {
        const ds::MonitorState& m = state.monitors[i];
        std::printf("display_state: %s %dx%d@%dHz %d-bit primary=%d mode_known=%d hdr_supported=%d hdr_enabled=%d sdr_white=%.1f\n",
                    m.device.c_str(), m.mode.width, m.mode.height, m.mode.hz, m.mode.bits, m.primary ? 1 : 0, m.mode_known ? 1 : 0,
                    m.hdr_supported ? 1 : 0, m.hdr_enabled ? 1 : 0, static_cast<double>(m.sdr_white_nits));
        CHECK(!m.device.empty());
        CHECK(m.mode_known);
        CHECK(m.mode.width > 0 && m.mode.height > 0);
    }
}

NXTEST(live_setters_accept_the_current_values) {
    if (!live_enabled()) {
        std::printf("display_state: live test skipped (NXRT_DISPLAY_LIVE_TEST is not set)\n");
        return;
    }
    ds::DisplayState state;
    std::string err;
    REQUIRE(ds::capture_display_state(&state, &err));
    ds::DisplayBackend* backend = ds::win_display_backend();
    REQUIRE(backend != nullptr);
    CHECK_EQ(ds::restore_display_state(state, ds::DisplayChanges{}, *backend).restored_mode, 0);

    int checked = 0;
    for (int i = 0; i < state.count && checked < 1; ++i) {
        const ds::MonitorState& m = state.monitors[i];
        if (!m.mode_known) continue;
        ds::DisplayMode now;
        std::string why;
        REQUIRE(backend->current_mode(m.device, &now, &why));
        // Same mode, written back: proves ChangeDisplaySettingsExW accepts what we captured, with no visible change.
        const bool applied = backend->apply_mode(m.device, now, &why);
        std::printf("display_state: %s mode write of the current mode: %s%s%s\n", m.device.c_str(), applied ? "accepted" : "refused",
                    applied ? "" : ": ", applied ? "" : why.c_str());
        CHECK_MSG(applied, why);
        ++checked;
    }
    CHECK_EQ(checked, 1);
}

NXTEST(live_hdr_setter_accepts_the_current_state) {
    if (!live_enabled()) {
        std::printf("display_state: live test skipped (NXRT_DISPLAY_LIVE_TEST is not set)\n");
        return;
    }
    ds::DisplayState state;
    std::string err;
    REQUIRE(ds::capture_display_state(&state, &err));
    ds::DisplayBackend* backend = ds::win_display_backend();
    REQUIRE(backend != nullptr);
    int checked = 0;
    for (int i = 0; i < state.count && checked < 1; ++i) {
        const ds::MonitorState& m = state.monitors[i];
        if (!m.hdr_known || !m.hdr_supported) continue;
        bool supported = false, enabled = false;
        std::string why;
        REQUIRE(backend->current_hdr(m.device, &supported, &enabled, &why));
        if (!supported) continue;
        // The value it already has, so nothing changes on screen: this only proves the OS accepts the call.
        const bool applied = backend->apply_hdr(m.device, enabled, &why);
        std::printf("display_state: %s HDR write of the current state (%d): %s%s%s\n", m.device.c_str(), enabled ? 1 : 0,
                    applied ? "accepted" : "refused", applied ? "" : ": ", applied ? "" : why.c_str());
        CHECK_MSG(applied, why);
        ++checked;
    }
    std::printf("display_state: HDR write checked on %d monitor(s)\n", checked);
}

// --- live HDR control for the display harness -------------------------------------------------------------------------
// These change the desktop, so they need NXRT_DISPLAY_LIVE_TEST=1 *and* their own variable. The setter leaves the value it
// was asked for on purpose; the harness that calls it must set it back. The round trip restores the original value itself.

NXTEST(live_hdr_setter_can_set_a_session_value) {
    const char* want = std::getenv("NXRT_DISPLAY_SET_HDR");
    if (!live_enabled() || !want || !*want) {
        std::printf("display_state: HDR setter skipped (NXRT_DISPLAY_SET_HDR is not set)\n");
        return;
    }
    ds::DisplayState state;
    std::string err;
    REQUIRE(ds::capture_display_state(&state, &err));
    ds::DisplayBackend* backend = ds::win_display_backend();
    REQUIRE(backend != nullptr);
    const bool target = std::string(want) != "0";
    for (int i = 0; i < state.count; ++i) {
        const ds::MonitorState& m = state.monitors[i];
        if (!m.hdr_known || !m.hdr_supported) continue;
        bool supported = false, enabled = false;
        std::string why;
        REQUIRE(backend->current_hdr(m.device, &supported, &enabled, &why));
        if (!supported) continue;
        const bool applied = backend->apply_hdr(m.device, target, &why);
        std::printf("display_state: %s HDR set to %d: %s%s%s\n", m.device.c_str(), target ? 1 : 0,
                    applied ? "accepted" : "refused", applied ? "" : ": ", applied ? "" : why.c_str());
        CHECK_MSG(applied, why);
        bool after_supported = false, after = false;
        REQUIRE(backend->current_hdr(m.device, &after_supported, &after, &why));
        CHECK_EQ(after, target);
        return;
    }
    std::printf("display_state: HDR setter skipped (no monitor reports HDR support)\n");
}

NXTEST(live_hdr_toggle_round_trips) {
    if (!live_enabled() || !std::getenv("NXRT_DISPLAY_TOGGLE_HDR")) {
        std::printf("display_state: HDR toggle skipped (NXRT_DISPLAY_TOGGLE_HDR is not set)\n");
        return;
    }
    ds::DisplayState state;
    std::string err;
    REQUIRE(ds::capture_display_state(&state, &err));
    ds::DisplayBackend* backend = ds::win_display_backend();
    REQUIRE(backend != nullptr);
    for (int i = 0; i < state.count; ++i) {
        const ds::MonitorState& m = state.monitors[i];
        if (!m.hdr_known || !m.hdr_supported) continue;
        bool supported = false, original = false;
        std::string why;
        REQUIRE(backend->current_hdr(m.device, &supported, &original, &why));
        if (!supported) continue;
        REQUIRE(backend->apply_hdr(m.device, !original, &why));
        bool s1 = false, toggled = false;
        REQUIRE(backend->current_hdr(m.device, &s1, &toggled, &why));
        CHECK_EQ(toggled, !original);
        REQUIRE(backend->apply_hdr(m.device, original, &why));
        bool s2 = false, back = false;
        REQUIRE(backend->current_hdr(m.device, &s2, &back, &why));
        CHECK_EQ(back, original);
        std::printf("display_state: %s HDR toggled %d -> %d -> %d\n", m.device.c_str(), original ? 1 : 0,
                    toggled ? 1 : 0, back ? 1 : 0);
        return;
    }
    std::printf("display_state: HDR toggle skipped (no monitor reports HDR support)\n");
}

// --- ownership, Windows HDR management and crash recovery (fake desktop) -----------------------------------------------

namespace {

// A snapshot of two monitors with per-monitor ownership tracking, as the session helpers write it.
ds::DisplayState owned_state() {
    ds::DisplayState s = two_monitors();
    s.monitors[0].hdr_enabled = false;   // user had HDR off on the primary monitor
    s.monitors[1].hdr_supported = true;
    s.monitors[1].hdr_enabled = true;    // user had HDR on on the second monitor
    s.monitors[0].monitor_path = "path-primary";
    s.monitors[1].monitor_path = "path-second";
    return s;
}

FakeBackend owned_backend(const ds::DisplayState& s) {
    FakeBackend b = backend_for(s);
    for (size_t i = 0; i < b.monitors.size(); ++i) b.monitors[i].identity = s.monitors[i].monitor_path;
    return b;
}

// Returns the ini path; the snapshot itself sits beside it at display_state_path(ini).
std::string write_state(const char* name, const ds::DisplayState& s, const ds::DisplayChanges& c) {
    const std::string ini = std::string("display_state_") + name + ".ini";
    std::string err;
    if (!ds::save_display_state(s, c, ds::display_state_path(ini), &err)) std::printf("display_state: cannot write test snapshot: %s\n", err.c_str());
    return ini;
}

bool snapshot_exists(const std::string& path) {
    std::FILE* f = std::fopen(path.c_str(), "rb");
    if (f) std::fclose(f);
    return f != nullptr;
}

}  // namespace

NXTEST(app_owned_hdr_is_restored_when_the_user_did_not_change_it) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;   // EmblemWeave enabled it
    b.monitors[1].hdr_enabled = true;   // user's own HDR, untouched
    const ds::RestoreReport r = ds::restore_display_state(s, c, b);
    CHECK_EQ(b.hdr_writes, 1);
    CHECK(!b.monitors[0].hdr_enabled);   // put back to the captured state (off)
    CHECK(b.monitors[1].hdr_enabled);    // the user's second monitor is never touched
    CHECK_EQ(r.restored_hdr, 1);
    CHECK(r.ok());
}

NXTEST(user_enabled_hdr_is_never_disabled_by_a_legacy_snapshot) {
    // An nxdisplay 1 snapshot with changed 1 1 around a monitor that started SDR. Even if HDR is now on, that can only be
    // the user's own change: the old restore turned it off; the fixed rule leaves it on.
    ds::DisplayState s = two_monitors();
    s.monitors[0].hdr_enabled = false;
    ds::DisplayChanges c;
    c.mode = true;
    c.hdr = true;   // per_monitor false: legacy snapshot
    FakeBackend b = backend_for(s);
    b.monitors[0].hdr_enabled = true;
    const ds::RestoreReport r = ds::restore_display_state(s, c, b);
    CHECK_EQ(b.hdr_writes, 0);
    CHECK(b.monitors[0].hdr_enabled);
    CHECK_EQ(r.external, 1);
}

NXTEST(a_user_change_during_play_is_left_alone) {
    const std::string path = write_state("user_change", owned_state(), ds::DisplayChanges{});
    FakeBackend b = owned_backend(owned_state());
    ds::HdrChangeResult on = ds::set_display_session_hdr(path, 0, true, b);
    CHECK(on.ok);
    CHECK(on.changed);
    CHECK(on.owned);
    CHECK(b.monitors[0].hdr_enabled);
    ds::DisplayHdrStatus st = ds::display_hdr_status(path, 0, b);
    CHECK(st.available);
    CHECK(st.enabled);
    CHECK(st.owned);
    // The user turns HDR off in Windows while the game runs.
    b.monitors[0].hdr_enabled = false;
    ds::poll_display_session(path, b);
    st = ds::display_hdr_status(path, 0, b);
    CHECK(!st.owned);
    CHECK(st.externally_changed);
    const int writes = b.hdr_writes;
    ds::end_display_session(path, b);
    CHECK_EQ(b.hdr_writes, writes);   // nothing written at exit
    CHECK(!b.monitors[0].hdr_enabled);
    CHECK(!snapshot_exists(ds::display_state_path(path)));   // end removes the resolved snapshot
}

NXTEST(already_enabled_user_hdr_is_not_adopted_or_disabled) {
    ds::DisplayState s = owned_state();
    const std::string path = write_state("already_on", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    ds::HdrChangeResult r = ds::set_display_session_hdr(path, 2, true, b);   // monitor 2 has HDR on (the user's)
    CHECK(r.ok);
    CHECK(r.already);
    CHECK(!r.changed);
    CHECK(!r.owned);
    CHECK_EQ(b.hdr_writes, 0);
    ds::end_display_session(path, b);
    CHECK(b.monitors[1].hdr_enabled);   // still on: EmblemWeave never owned it
    CHECK_EQ(b.hdr_writes, 0);
}

NXTEST(explicit_enable_then_restore_now) {
    ds::DisplayState s = owned_state();
    const std::string path = write_state("restore_now", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    ds::HdrChangeResult on = ds::set_display_session_hdr(path, 1, true, b);
    CHECK(on.ok && on.changed && on.owned);
    CHECK_EQ(b.hdr_writes, 1);
    ds::HdrChangeResult off = ds::set_display_session_hdr(path, 1, false, b);
    CHECK(off.ok && off.changed && !off.owned);
    CHECK(!b.monitors[0].hdr_enabled);
    CHECK_EQ(b.hdr_writes, 2);
    ds::DisplayHdrStatus st = ds::display_hdr_status(path, 1, b);
    CHECK(st.available && !st.enabled && !st.owned);
    std::remove(path.c_str());
}

NXTEST(an_unowned_monitor_is_never_turned_off) {
    ds::DisplayState s = owned_state();
    const std::string path = write_state("unowned_off", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    ds::HdrChangeResult r = ds::set_display_session_hdr(path, 2, false, b);
    CHECK(!r.ok);
    CHECK_EQ(b.hdr_writes, 0);
    CHECK(b.monitors[1].hdr_enabled);
    std::remove(path.c_str());
}

NXTEST(unsupported_or_refused_hdr_write_reports_failure_and_owns_nothing) {
    ds::DisplayState s = owned_state();
    const std::string path = write_state("refused_set", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    b.monitors[0].refuse_hdr = true;
    ds::HdrChangeResult r = ds::set_display_session_hdr(path, 1, true, b);
    CHECK(!r.ok);
    CHECK(!r.owned);
    CHECK(!r.changed);
    CHECK(r.reason.find("policy") != std::string::npos);
    CHECK(!b.monitors[0].hdr_enabled);
    ds::DisplayState loaded;
    ds::DisplayChanges c;
    std::string err;
    REQUIRE(ds::load_display_state(&loaded, &c, ds::display_state_path(path), &err));
    CHECK(!loaded.monitors[0].hdr_owned);
    CHECK(!c.hdr);
    std::remove(path.c_str());
}

NXTEST(mode_switch_marks_only_monitors_that_really_changed) {
    ds::DisplayState s = owned_state();
    const std::string path = write_state("mark", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    b.monitors[0].mode = mode(1920, 1080, 120);   // exclusive fullscreen moved only DISPLAY1
    ds::mark_display_session_exclusive(path, b);
    ds::DisplayState loaded;
    ds::DisplayChanges c;
    std::string err;
    REQUIRE(ds::load_display_state(&loaded, &c, ds::display_state_path(path), &err));
    CHECK(c.per_monitor);
    CHECK(c.mode);
    CHECK(loaded.monitors[0].mode_owned);
    CHECK(loaded.monitors[0].mode_applied == mode(1920, 1080, 120));
    CHECK(!loaded.monitors[1].mode_owned);
    CHECK(!c.hdr);   // HDR did not move, so EmblemWeave owns nothing to restore
    CHECK(!loaded.monitors[0].hdr_owned);
    ds::end_display_session(path, b);
    CHECK(b.monitors[0].mode == s.monitors[0].mode);
}

NXTEST(a_mode_switch_that_turns_hdr_off_is_owned_and_restored) {
    ds::DisplayState s = owned_state();
    s.monitors[1].hdr_enabled = true;
    const std::string path = write_state("mode_hdr", s, ds::DisplayChanges{});
    FakeBackend b = owned_backend(s);
    b.monitors[1].mode = mode(1280, 720, 60);
    b.monitors[1].hdr_enabled = false;   // the switch took HDR with it
    ds::mark_display_session_exclusive(path, b);
    ds::DisplayState loaded;
    ds::DisplayChanges c;
    std::string err;
    REQUIRE(ds::load_display_state(&loaded, &c, ds::display_state_path(path), &err));
    CHECK(loaded.monitors[1].hdr_owned);
    CHECK(!loaded.monitors[1].hdr_applied);
    CHECK(!loaded.monitors[0].hdr_owned);
    const ds::RestoreReport r = ds::end_display_session(path, b);
    CHECK_EQ(r.restored_hdr, 1);
    CHECK(b.monitors[1].hdr_enabled);
    CHECK(b.monitors[1].mode == s.monitors[1].mode);
}

NXTEST(a_reassigned_or_missing_monitor_is_skipped_safely) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    s.monitors[1].hdr_owned = true;
    s.monitors[1].hdr_applied = false;
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;
    b.monitors[0].identity = "different-monitor";   // same device name, another panel
    b.monitors[1].hdr_enabled = false;
    b.monitors[1].present = false;                  // unplugged
    const ds::RestoreReport r = ds::restore_display_state(s, c, b);
    CHECK_EQ(b.hdr_writes, 0);
    CHECK_EQ(r.missing, 2);
    CHECK_EQ(r.failed, 0);
    CHECK(r.ok());
}

NXTEST(a_failed_restore_keeps_the_snapshot_and_retries) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    const std::string path = write_state("retry", s, c);
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;
    b.monitors[0].refuse_hdr = true;
    const ds::RestoreReport first = ds::end_display_session(path, b);
    CHECK_EQ(first.failed, 1);
    CHECK_EQ(first.pending, 1);
    ds::DisplayState kept;
    ds::DisplayChanges kc;
    std::string err;
    REQUIRE(ds::load_display_state(&kept, &kc, ds::display_state_path(path), &err));   // still there for the next attempt
    CHECK_EQ(kc.attempts, 1);
    CHECK(kept.monitors[0].hdr_owned);
    CHECK(kc.hdr);
    // The second attempt succeeds once the OS accepts the write.
    b.monitors[0].refuse_hdr = false;
    const ds::RestoreReport second = ds::end_display_session(path, b);
    CHECK(second.ok());
    CHECK_EQ(second.restored_hdr, 1);
    CHECK(!b.monitors[0].hdr_enabled);
    CHECK(!snapshot_exists(ds::display_state_path(path)));   // resolved: snapshot removed
}

NXTEST(an_unrecoverable_restore_is_dropped_after_the_last_attempt) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    c.attempts = ds::kDisplayRestoreMaxAttempts - 1;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    const std::string path = write_state("giveup", s, c);
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;
    b.monitors[0].refuse_hdr = true;
    const ds::RestoreReport r = ds::end_display_session(path, b);
    CHECK_EQ(r.failed, 1);
    CHECK(!snapshot_exists(ds::display_state_path(path)));   // not retried forever
}

NXTEST(crash_recovery_restores_then_removes_the_snapshot) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    const std::string path = write_state("crash", s, c);
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;
    ds::RestoreReport report;
    CHECK(ds::recover_display_session(path, b, &report));
    CHECK_EQ(report.restored_hdr, 1);
    CHECK(!b.monitors[0].hdr_enabled);
    CHECK(b.monitors[1].hdr_enabled);
    CHECK(!snapshot_exists(ds::display_state_path(path)));
}

NXTEST(crash_recovery_keeps_the_snapshot_when_the_os_refuses) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.hdr = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    const std::string path = write_state("crash_fail", s, c);
    FakeBackend b = owned_backend(s);
    b.monitors[0].hdr_enabled = true;
    b.monitors[0].refuse_hdr = true;
    ds::RestoreReport report;
    CHECK(!ds::recover_display_session(path, b, &report));   // still pending, snapshot kept
    CHECK_EQ(report.failed, 1);
    ds::DisplayChanges kept;
    ds::DisplayState st;
    std::string err;
    REQUIRE(ds::load_display_state(&st, &kept, ds::display_state_path(path), &err));
    CHECK_EQ(kept.attempts, 1);
    b.monitors[0].refuse_hdr = false;
    CHECK(ds::recover_display_session(path, b, &report));
    CHECK(!b.monitors[0].hdr_enabled);
    CHECK(!snapshot_exists(ds::display_state_path(path)));
}

NXTEST(ownership_and_monitor_identity_round_trip_in_the_snapshot) {
    ds::DisplayState s = owned_state();
    ds::DisplayChanges c;
    c.per_monitor = true;
    c.mode = c.hdr = true;
    c.attempts = 2;
    s.monitors[0].mode_owned = true;
    s.monitors[0].mode_applied = mode(1920, 1080, 120);
    s.monitors[0].mode_applied_known = true;
    s.monitors[0].hdr_owned = true;
    s.monitors[0].hdr_applied = true;
    s.monitors[1].hdr_external = true;
    const std::string path = write_state("v2", s, c);
    ds::DisplayState loaded;
    ds::DisplayChanges lc;
    std::string err;
    REQUIRE(ds::load_display_state(&loaded, &lc, ds::display_state_path(path), &err));
    CHECK(lc.per_monitor);
    CHECK_EQ(lc.attempts, 2);
    CHECK(loaded.monitors[0].mode_owned);
    CHECK(loaded.monitors[0].mode_applied == s.monitors[0].mode_applied);
    CHECK(loaded.monitors[0].hdr_owned && loaded.monitors[0].hdr_applied);
    CHECK(loaded.monitors[0].monitor_path == std::string("path-primary"));
    CHECK(loaded.monitors[1].hdr_external);
    CHECK(loaded.monitors[1].monitor_path == std::string("path-second"));
    std::remove(path.c_str());
}
