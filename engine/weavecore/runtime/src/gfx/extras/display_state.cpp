// SPDX-License-Identifier: GPL-3.0-or-later
// Display state restore, ownership tracking and snapshot file (display_state.cpp), see display_state.h. Portable: the only OS
// calls go through DisplayBackend, so the tests drive every path of the algorithm with a fake desktop.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <mutex>
#include <sstream>
#include <string>
#include <vector>

#include "extras/display_state.h"
#include "nxrt/log.h"

namespace nxrt::extras {
namespace {

constexpr const char* kTag = "display";

// The session snapshot is read-modified-written by the main thread (poll once a second, exit), the overlay's presenting
// thread (F1 Enable/Restore buttons) and recovery. One lock serialises them inside this process; the unique temp name below
// also keeps a launcher --restore-display process from colliding with a stale temp file.
std::recursive_mutex g_file_mutex;
std::atomic<unsigned long long> g_tmp_seq{0};

void note(RestoreReport* report, const std::string& text) {
    if (!report->detail.empty()) report->detail += "; ";
    report->detail += text;
}

std::string describe(const DisplayMode& m) {
    char text[96];
    std::snprintf(text, sizeof text, "%dx%d@%dHz %d-bit orient %d at %d,%d", m.width, m.height, m.hz, m.bits, m.orientation, m.x, m.y);
    return text;
}

// The capture + ownership fields of one monitor need another restore attempt.
bool monitor_pending(const MonitorState& m) { return m.mode_owned || m.hdr_owned; }

void refresh_aggregates(DisplayState* state, DisplayChanges* changed) {
    bool mode = false, hdr = false;
    for (int i = 0; state && i < state->count; ++i) {
        mode = mode || state->monitors[i].mode_owned;
        hdr = hdr || state->monitors[i].hdr_owned;
    }
    if (changed) {
        changed->mode = mode;
        changed->hdr = hdr;
    }
}

int target_monitor(const DisplayState& state, int monitor) {
    if (state.count <= 0) return -1;
    if (monitor > 0 && monitor - 1 < state.count && !state.monitors[monitor - 1].device.empty()) return monitor - 1;
    for (int i = 0; i < state.count; ++i)
        if (state.monitors[i].primary && !state.monitors[i].device.empty()) return i;
    for (int i = 0; i < state.count; ++i)
        if (!state.monitors[i].device.empty()) return i;
    return -1;
}

bool same_identity(DisplayBackend& backend, const MonitorState& m, std::string* why) {
    if (m.monitor_path.empty()) return true;
    std::string id;
    if (!backend.monitor_identity(m.device, &id, why)) return true;   // the host cannot tell: match by device name
    if (id == m.monitor_path) return true;
    if (why) *why = "the device name now belongs to another monitor";
    return false;
}

// The restore itself, also filling `remaining` with the ownership that still needs a later attempt. `remaining` and
// `remaining_changed` may be null when only the report is wanted.
RestoreReport restore_impl(const DisplayState& captured, const DisplayChanges& changed, DisplayBackend& backend, DisplayState* remaining,
                           DisplayChanges* remaining_changed) {
    RestoreReport report;
    const bool legacy = !changed.per_monitor;
    bool work = changed.any();
    for (int i = 0; i < captured.count && !work; ++i) work = monitor_pending(captured.monitors[i]);
    if (!work) {
        report.unchanged = captured.count;
        if (remaining) {
            *remaining = captured;
            for (int i = 0; i < remaining->count; ++i) remaining->monitors[i].mode_owned = remaining->monitors[i].hdr_owned = false;
        }
        if (remaining_changed) {
            *remaining_changed = changed;
            remaining_changed->mode = remaining_changed->hdr = false;
        }
        return report;
    }

    DisplayState rem = captured;
    for (int i = 0; i < rem.count; ++i) rem.monitors[i].mode_owned = rem.monitors[i].hdr_owned = false;
    DisplayChanges rem_ch = changed;
    rem_ch.mode = rem_ch.hdr = false;
    rem_ch.per_monitor = true;

    for (int i = 0; i < captured.count; ++i) {
        const MonitorState& m = captured.monitors[i];
        MonitorState& keep = rem.monitors[i];
        if (m.device.empty()) continue;

        const bool legacy_hdr = legacy && changed.hdr && m.hdr_known;
        const bool mode_owned = m.mode_owned || (legacy && changed.mode && m.mode_known);
        const bool hdr_owned = m.hdr_owned || legacy_hdr;
        if (!mode_owned && !hdr_owned) continue;

        std::string ident_why;
        if (!same_identity(backend, m, &ident_why)) {
            ++report.missing;
            note(&report, m.device + ": " + (ident_why.empty() ? "monitor reassigned" : ident_why));
            continue;
        }

        if (mode_owned && m.mode_known) {
            DisplayMode now;
            std::string why;
            if (!backend.current_mode(m.device, &now, &why)) {
                // Unplugged or disabled: there is nothing to put back, and the next monitor may still need its mode.
                ++report.missing;
                note(&report, m.device + ": mode " + (why.empty() ? "not readable" : why));
                continue;
            }
            if (now != m.mode) {
                const bool ours = legacy || !m.mode_applied_known || now == m.mode_applied;
                if (!ours) {
                    // The user or another program changed the mode after EmblemWeave set it; leave it alone.
                    ++report.external;
                    note(&report, m.device + ": mode changed outside EmblemWeave (left at " + describe(now) + ")");
                } else {
                    std::string err;
                    if (backend.apply_mode(m.device, m.mode, &err)) {
                        ++report.restored_mode;
                        note(&report, m.device + ": mode restored to " + describe(m.mode));
                    } else {
                        ++report.failed;
                        note(&report, m.device + ": mode restore failed (" + (err.empty() ? "refused" : err) + ")");
                        keep.mode_owned = true;
                        keep.mode_applied = now;
                        keep.mode_applied_known = true;
                    }
                }
            } else {
                ++report.unchanged;
            }
        }

        if (hdr_owned && m.hdr_known) {
            bool supported = false, enabled = false;
            std::string why;
            if (!backend.current_hdr(m.device, &supported, &enabled, &why)) {
                ++report.missing;
                note(&report, m.device + ": HDR " + (why.empty() ? "not readable" : why));
                continue;
            }
            if (enabled == m.hdr_enabled) {
                ++report.unchanged;
                if (m.hdr_owned && m.hdr_applied != m.hdr_enabled)
                    note(&report, m.device + ": HDR is already back at its original value");
                continue;
            }
            if (legacy) {
                // An old snapshot has no record of EmblemWeave enabling HDR. The only HDR state it may put back is the one
                // exclusive fullscreen takes away (HDR was on and is now off). Turning HDR on from off is never undone here:
                // that can only be the user's own change, and EmblemWeave must not disable it on exit (#78).
                if (!(m.hdr_enabled && !enabled)) {
                    ++report.external;
                    note(&report, m.device + ": HDR was turned on outside EmblemWeave; left on");
                    continue;
                }
                std::string err;
                if (backend.apply_hdr(m.device, true, &err)) {
                    ++report.restored_hdr;
                    note(&report, m.device + ": HDR on restored");
                } else {
                    ++report.failed;
                    note(&report, m.device + ": HDR restore failed (" + (err.empty() ? "refused" : err) + ")");
                    keep.hdr_owned = true;
                    keep.hdr_applied = false;
                }
                continue;
            }
            if (m.hdr_external || enabled != m.hdr_applied) {
                // Changed by the user or another program after EmblemWeave applied its value: never overwrite it.
                ++report.external;
                keep.hdr_external = true;
                note(&report, m.device + ": HDR changed outside EmblemWeave (left " + std::string(enabled ? "on" : "off") + ")");
                continue;
            }
            std::string err;
            if (backend.apply_hdr(m.device, m.hdr_enabled, &err)) {
                ++report.restored_hdr;
                note(&report, m.device + ": HDR " + std::string(m.hdr_enabled ? "on" : "off") + " restored");
            } else {
                ++report.failed;
                note(&report, m.device + ": HDR restore failed (" + (err.empty() ? "refused" : err) + ")");
                keep.hdr_owned = true;
                keep.hdr_applied = m.hdr_applied;
            }
        }
    }

    for (int i = 0; i < rem.count; ++i)
        if (monitor_pending(rem.monitors[i])) ++report.pending;
    refresh_aggregates(&rem, &rem_ch);
    if (remaining) *remaining = rem;
    if (remaining_changed) *remaining_changed = rem_ch;
    return report;
}

// --- the snapshot file -------------------------------------------------------------------------------------------------

constexpr const char* kHeader = "nxdisplay 2";
constexpr const char* kHeaderV1 = "nxdisplay 1";

std::string state_line(const MonitorState& m) {
    char text[640];
    std::snprintf(text, sizeof text, "mon %s %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d", m.device.c_str(),
                  m.mode.width, m.mode.height, m.mode.bits, m.mode.hz, m.mode.orientation, m.mode.x, m.mode.y,
                  m.hdr_supported ? 1 : 0, m.hdr_enabled ? 1 : 0, static_cast<int>(m.sdr_white_nits * 1000.f + 0.5f), m.primary ? 1 : 0,
                  m.mode_known ? 1 : 0, m.hdr_known ? 1 : 0, m.hdr_owned ? 1 : 0, m.hdr_applied ? 1 : 0, m.hdr_external ? 1 : 0,
                  m.mode_owned ? 1 : 0, m.mode_applied_known ? 1 : 0, m.mode_applied.width, m.mode_applied.height, m.mode_applied.bits,
                  m.mode_applied.hz, m.mode_applied.orientation, m.mode_applied.x);
    std::string line(text);
    char tail[64];
    std::snprintf(tail, sizeof tail, " %d %s", m.mode_applied.y, m.monitor_path.empty() ? "-" : m.monitor_path.c_str());
    line += tail;
    return line;
}

bool write_snapshot(const DisplayState& state, const DisplayChanges& changed, const std::string& path, std::string* err) {
    if (path.empty()) {
        if (err) *err = "no ini path to put the display snapshot beside";
        return false;
    }
    // Write beside the file and rename over it: a crash mid-write leaves either the old snapshot or the new one, never half.
    const unsigned long long tick = static_cast<unsigned long long>(std::chrono::steady_clock::now().time_since_epoch().count());
    const std::string temp = path + ".tmp" + std::to_string(tick) + "_" + std::to_string(g_tmp_seq.fetch_add(1));
    std::FILE* f = std::fopen(temp.c_str(), "wb");
    if (!f) {
        if (err) *err = "cannot open " + temp;
        return false;
    }
    std::string text = std::string(kHeader) + "\n";
    text += "time " + std::to_string(state.captured_ms) + "\n";
    text += std::string("changed ") + (changed.mode ? "1" : "0") + " " + (changed.hdr ? "1" : "0") + " " + (changed.per_monitor ? "1" : "0") + " " +
            std::to_string(std::max(0, changed.attempts)) + "\n";
    for (int i = 0; i < state.count && i < 16; ++i) {
        if (state.monitors[i].device.empty()) continue;
        text += state_line(state.monitors[i]) + "\n";
    }
    const bool wrote = std::fwrite(text.data(), 1, text.size(), f) == text.size();
    const bool closed = std::fclose(f) == 0;
    if (!wrote || !closed) {
        std::remove(temp.c_str());
        if (err) *err = "cannot write " + temp;
        return false;
    }
    std::remove(path.c_str());
    if (std::rename(temp.c_str(), path.c_str()) != 0) {
        std::remove(temp.c_str());
        if (err) *err = "cannot replace " + path;
        return false;
    }
    return true;
}

}  // namespace

RestoreReport restore_display_state(const DisplayState& captured, const DisplayChanges& changed, DisplayBackend& backend) {
    return restore_impl(captured, changed, backend, nullptr, nullptr);
}

std::string display_state_path(const std::string& ini_path) {
    if (ini_path.empty()) return {};
    return ini_path + ".display-state";
}

bool save_display_state(const DisplayState& state, const DisplayChanges& changed, const std::string& path, std::string* err) {
    return write_snapshot(state, changed, path, err);
}

bool load_display_state(DisplayState* state, DisplayChanges* changed, const std::string& path, std::string* err) {
    if (!state) return false;
    *state = DisplayState{};
    *changed = DisplayChanges{};
    std::FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) {
        if (err) *err = "no snapshot at " + path;
        return false;
    }
    std::string text;
    char buf[4096];
    size_t n = 0;
    while ((n = std::fread(buf, 1, sizeof buf, f)) > 0) text.append(buf, n);
    std::fclose(f);

    std::istringstream in(text);
    std::string line;
    int version = 0;
    if (std::getline(in, line)) {
        if (line == kHeader) version = 2;
        else if (line == kHeaderV1) version = 1;
    }
    if (version == 0) {
        if (err) *err = "not a display snapshot: " + path;
        return false;
    }
    int monitors = 0;
    while (std::getline(in, line)) {
        std::istringstream ls(line);
        std::string tag;
        ls >> tag;
        if (tag == "time") {
            ls >> state->captured_ms;
        } else if (tag == "changed") {
            int mode = 0, hdr = 0, per = 0, attempts = 0;
            ls >> mode >> hdr;
            changed->mode = mode != 0;
            changed->hdr = hdr != 0;
            if (ls >> per) {
                changed->per_monitor = per != 0;
                if (ls >> attempts) changed->attempts = std::max(0, attempts);
            }
        } else if (tag == "mon" && monitors < 16) {
            MonitorState m;
            int supported = 0, enabled = 0, white_milli = 0, primary = 0, mode_known = 0, hdr_known = 0;
            if (!(ls >> m.device >> m.mode.width >> m.mode.height >> m.mode.bits >> m.mode.hz >> m.mode.orientation >> m.mode.x >> m.mode.y >>
                  supported >> enabled >> white_milli >> primary >> mode_known >> hdr_known))
                continue;   // a truncated line is ignored; the rest of the file still describes the other monitors
            m.hdr_supported = supported != 0;
            m.hdr_enabled = enabled != 0;
            m.sdr_white_nits = static_cast<float>(white_milli) / 1000.f;
            m.primary = primary != 0;
            m.mode_known = mode_known != 0;
            m.hdr_known = hdr_known != 0;
            if (version >= 2) {
                int hdr_owned = 0, hdr_applied = 0, hdr_external = 0, mode_owned = 0, mode_applied_known = 0;
                DisplayMode applied;
                if (ls >> hdr_owned >> hdr_applied >> hdr_external >> mode_owned >> mode_applied_known >> applied.width >> applied.height >>
                    applied.bits >> applied.hz >> applied.orientation >> applied.x >> applied.y) {
                    m.hdr_owned = hdr_owned != 0;
                    m.hdr_applied = hdr_applied != 0;
                    m.hdr_external = hdr_external != 0;
                    m.mode_owned = mode_owned != 0;
                    m.mode_applied_known = mode_applied_known != 0;
                    m.mode_applied = applied;
                    std::string rest;
                    std::getline(ls, rest);
                    const size_t first = rest.find_first_not_of(" \t");
                    if (first != std::string::npos) {
                        rest.erase(0, first);
                        if (rest == "-") rest.clear();
                        m.monitor_path = rest;
                    }
                }
            }
            state->monitors[monitors++] = m;
        }
    }
    state->count = monitors;
    if (monitors == 0) {
        if (err) *err = "snapshot lists no monitor: " + path;
        return false;
    }
    return true;
}

// --- portable session operations ----------------------------------------------------------------------------------------

RestoreReport restore_display_session(const std::string& ini_path, DisplayBackend& backend) {
    return end_display_session(ini_path, backend);
}

RestoreReport end_display_session(const std::string& ini_path, DisplayBackend& backend) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    RestoreReport out;
    const std::string path = display_state_path(ini_path);
    if (path.empty()) return out;
    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) return out;   // nothing was captured (or it is already repaired)
    DisplayState remaining;
    DisplayChanges remaining_changed;
    out = restore_impl(state, changed, backend, &remaining, &remaining_changed);
    if (out.pending > 0 && out.failed > 0) {
        const int next = changed.attempts + 1;
        if (next < kDisplayRestoreMaxAttempts) {
            remaining_changed.attempts = next;
            remaining_changed.per_monitor = true;
            std::string werr;
            if (write_snapshot(remaining, remaining_changed, path, &werr))
                NXLOG_W(kTag, "display restore incomplete (%d pending, attempt %d of %d); kept %s for another try: %s", out.pending, next,
                        kDisplayRestoreMaxAttempts, path.c_str(), out.detail.c_str());
            else
                NXLOG_W(kTag, "display restore incomplete and the snapshot could not be kept: %s", werr.c_str());
        } else {
            NXLOG_W(kTag, "display restore failed after %d attempts; dropping %s (remaining: %s)", next, path.c_str(), out.detail.c_str());
            std::remove(path.c_str());
        }
    } else {
        std::remove(path.c_str());
    }
    if (out.restored_mode || out.restored_hdr || out.missing || out.failed || out.external || !out.detail.empty())
        NXLOG_I(kTag, "display restore: mode %d, HDR %d, unchanged %d, missing %d, failed %d, external %d%s%s", out.restored_mode, out.restored_hdr,
                out.unchanged, out.missing, out.failed, out.external, out.detail.empty() ? "" : ": ", out.detail.c_str());
    return out;
}

bool recover_display_session(const std::string& ini_path, DisplayBackend& backend, RestoreReport* report) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    RestoreReport dummy;
    RestoreReport& out = report ? *report : dummy;
    const std::string path = display_state_path(ini_path);
    if (path.empty()) return true;
    std::FILE* probe = std::fopen(path.c_str(), "rb");
    if (!probe) return true;   // no snapshot: nothing to recover
    std::fclose(probe);

    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) {
        std::remove(path.c_str());   // an unreadable leftover is never applied; keeping it would retry it forever
        NXLOG_W(kTag, "dropped an unreadable display snapshot: %s", err.c_str());
        note(&out, err);
        return true;
    }
    DisplayState remaining;
    DisplayChanges remaining_changed;
    out = restore_impl(state, changed, backend, &remaining, &remaining_changed);
    bool resolved = true;
    if (out.pending > 0 && out.failed > 0) {
        const int next = changed.attempts + 1;
        if (next < kDisplayRestoreMaxAttempts) {
            remaining_changed.attempts = next;
            remaining_changed.per_monitor = true;
            std::string werr;
            if (write_snapshot(remaining, remaining_changed, path, &werr)) {
                resolved = false;   // still pending: kept for another attempt
            } else {
                NXLOG_W(kTag, "cannot keep the rest of the display snapshot: %s", werr.c_str());
                std::remove(path.c_str());
                resolved = true;
            }
            NXLOG_W(kTag, "recovered part of a display snapshot from an earlier session (attempt %d of %d): pending %d, failed %d%s%s", next,
                    kDisplayRestoreMaxAttempts, out.pending, out.failed, out.detail.empty() ? "" : "; ", out.detail.c_str());
        } else {
            NXLOG_W(kTag, "dropping a display snapshot from an earlier session after %d failed restore attempts: %s", next, out.detail.c_str());
            std::remove(path.c_str());
        }
    } else {
        std::remove(path.c_str());
    }
    return resolved;
}

void mark_display_session_exclusive(const std::string& ini_path, DisplayBackend& backend) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    const std::string path = display_state_path(ini_path);
    if (path.empty()) return;
    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) return;

    bool dirty = false;
    changed.per_monitor = true;
    for (int i = 0; i < state.count; ++i) {
        MonitorState& m = state.monitors[i];
        if (m.device.empty()) continue;
        if (!same_identity(backend, m, nullptr)) continue;
        if (m.mode_known) {
            DisplayMode now;
            if (backend.current_mode(m.device, &now, nullptr) && now != m.mode) {
                // Only a monitor whose mode actually moved after the switch is ours.
                m.mode_owned = true;
                m.mode_applied = now;
                m.mode_applied_known = true;
                dirty = true;
                NXLOG_I(kTag, "%s: exclusive fullscreen changed the desktop mode to %s (will restore)", m.device.c_str(), describe(now).c_str());
            }
        }
        if (m.hdr_known) {
            bool supported = false, enabled = false;
            if (backend.current_hdr(m.device, &supported, &enabled, nullptr)) {
                if (m.hdr_owned && !m.hdr_external) {
                    if (enabled != m.hdr_applied) {
                        if (enabled != m.hdr_enabled) {
                            // The mode switch moved HDR away from the original: that change is ours to put back.
                            m.hdr_applied = enabled;
                            dirty = true;
                            NXLOG_I(kTag, "%s: exclusive fullscreen changed Windows HDR to %s (will restore)", m.device.c_str(), enabled ? "on" : "off");
                        } else {
                            // It is back at the original value: the user or the OS reverted it.
                            m.hdr_owned = false;
                            m.hdr_external = true;
                            dirty = true;
                        }
                    }
                } else if (!m.hdr_external && enabled != m.hdr_enabled) {
                    // HDR actually differs from the capture right after the mode switch: record the value we observed.
                    m.hdr_owned = true;
                    m.hdr_applied = enabled;
                    dirty = true;
                    NXLOG_I(kTag, "%s: exclusive fullscreen changed Windows HDR to %s (will restore)", m.device.c_str(), enabled ? "on" : "off");
                }
            }
        }
    }
    if (dirty) {
        refresh_aggregates(&state, &changed);
        if (!write_snapshot(state, changed, path, &err)) NXLOG_W(kTag, "cannot mark the display snapshot: %s", err.c_str());
    }
}

void poll_display_session(const std::string& ini_path, DisplayBackend& backend) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    const std::string path = display_state_path(ini_path);
    if (path.empty()) return;
    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) return;
    bool dirty = false;
    for (int i = 0; i < state.count; ++i) {
        MonitorState& m = state.monitors[i];
        if (m.device.empty()) continue;
        if ((!m.mode_owned && !m.hdr_owned) || !same_identity(backend, m, nullptr)) continue;
        if (m.mode_owned && m.mode_applied_known) {
            DisplayMode now;
            if (backend.current_mode(m.device, &now, nullptr) && now != m.mode_applied) {
                m.mode_owned = false;
                dirty = true;
                NXLOG_I(kTag, "%s: mode changed outside EmblemWeave during the session (%s); it will be left alone", m.device.c_str(),
                        describe(now).c_str());
            }
        }
        if (m.hdr_owned) {
            bool supported = false, enabled = false;
            if (backend.current_hdr(m.device, &supported, &enabled, nullptr) && (m.hdr_external || enabled != m.hdr_applied)) {
                m.hdr_owned = false;
                m.hdr_external = true;
                dirty = true;
                NXLOG_I(kTag, "%s: Windows HDR changed outside EmblemWeave during the session (now %s); it will be left alone",
                        m.device.c_str(), enabled ? "on" : "off");
            }
        }
    }
    if (dirty) {
        refresh_aggregates(&state, &changed);
        changed.per_monitor = true;
        if (!write_snapshot(state, changed, path, &err)) NXLOG_W(kTag, "cannot update the display snapshot: %s", err.c_str());
    }
}

DisplayHdrStatus display_hdr_status(const std::string& ini_path, int monitor, DisplayBackend& backend) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    DisplayHdrStatus out;
    const std::string path = display_state_path(ini_path);
    if (path.empty()) {
        out.reason = "no active display snapshot";
        return out;
    }
    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) {
        out.reason = "no active display snapshot";
        return out;
    }
    const int idx = target_monitor(state, monitor);
    if (idx < 0) {
        out.reason = "no monitor in the display snapshot";
        return out;
    }
    const MonitorState& m = state.monitors[idx];
    out.device = m.device;
    out.originally_enabled = m.hdr_enabled;
    out.owned = m.hdr_owned;
    out.applied = m.hdr_owned ? m.hdr_applied : m.hdr_enabled;
    out.externally_changed = m.hdr_external;
    std::string why;
    if (!same_identity(backend, m, &why)) {
        out.reason = why.empty() ? "the monitor is no longer attached" : why;
        return out;
    }
    bool supported = false, enabled = false;
    if (!backend.current_hdr(m.device, &supported, &enabled, &why)) {
        out.reason = why.empty() ? "Windows HDR state is not readable" : why;
        return out;
    }
    out.available = true;
    out.supported = supported;
    out.enabled = enabled;
    if (!supported) out.reason = "this monitor does not support Windows HDR";
    else if (m.hdr_external) out.reason = "changed outside EmblemWeave during this session; it will be left alone";
    else if (m.hdr_owned) out.reason = std::string("EmblemWeave turned Windows HDR ") + (m.hdr_applied ? "on" : "off") + "; it will restore the original state on exit";
    return out;
}

HdrChangeResult set_display_session_hdr(const std::string& ini_path, int monitor, bool enable, DisplayBackend& backend) {
    std::lock_guard<std::recursive_mutex> lock(g_file_mutex);
    HdrChangeResult out;
    const std::string path = display_state_path(ini_path);
    if (path.empty()) {
        out.reason = "no active display snapshot";
        return out;
    }
    DisplayState state;
    DisplayChanges changed;
    std::string err;
    if (!load_display_state(&state, &changed, path, &err)) {
        out.reason = "no active display snapshot";
        return out;
    }
    const int idx = target_monitor(state, monitor);
    if (idx < 0) {
        out.reason = "no monitor in the display snapshot";
        return out;
    }
    MonitorState& m = state.monitors[idx];
    out.device = m.device;
    std::string why;
    if (!same_identity(backend, m, &why)) {
        out.reason = why.empty() ? "the monitor is no longer attached" : why;
        return out;
    }
    bool supported = false, enabled = false;
    if (!backend.current_hdr(m.device, &supported, &enabled, &why)) {
        out.reason = why.empty() ? "Windows HDR state is not readable" : why;
        return out;
    }
    out.supported = supported;
    if (!supported) {
        out.reason = "this monitor does not support Windows HDR";
        return out;
    }

    // Ownership is saved BEFORE the OS write. If saving fails, nothing is changed; if the write then fails, the saved
    // ownership is rolled back. That way a successful OS change can never be left unowned (and unrestored on exit) by a
    // snapshot write error. A crash between the pre-write and the OS call leaves a snapshot whose applied value differs
    // from the current state, which restore treats as an external change and leaves alone.
    auto save_now = [&]() -> bool {
        refresh_aggregates(&state, &changed);
        changed.per_monitor = true;
        return write_snapshot(state, changed, path, &err);
    };
    const bool old_owned = m.hdr_owned, old_applied = m.hdr_applied, old_external = m.hdr_external;

    if (enable) {
        if (enabled) {
            out.ok = true;
            out.already = true;
            out.owned = m.hdr_owned && m.hdr_applied;
            out.reason = out.owned ? "Windows HDR is already on (EmblemWeave enabled it for this session)" : "Windows HDR is already on (the user's own setting; left unchanged)";
            return out;
        }
        m.hdr_owned = true;
        m.hdr_applied = true;
        m.hdr_external = false;
        if (!save_now()) {
            m.hdr_owned = old_owned;
            m.hdr_applied = old_applied;
            m.hdr_external = old_external;
            out.reason = "cannot save the display snapshot before enabling HDR: " + err;
            return out;
        }
        if (!backend.apply_hdr(m.device, true, &why)) {
            m.hdr_owned = old_owned;
            m.hdr_applied = old_applied;
            m.hdr_external = old_external;
            if (!save_now()) NXLOG_W(kTag, "cannot roll back the display snapshot: %s", err.c_str());
            out.reason = "Windows refused to enable HDR: " + (why.empty() ? std::string("refused") : why);
            return out;
        }
        bool sup2 = false, on2 = false;
        if (!backend.current_hdr(m.device, &sup2, &on2, &why)) {
            // Keep the saved ownership: if the OS did turn HDR on, exit or recovery still restores it.
            out.reason = "HDR was requested but the new state could not be verified (the saved snapshot will restore it on exit): " + (why.empty() ? std::string("query failed") : why);
            return out;
        }
        if (!on2) {
            m.hdr_owned = old_owned;
            m.hdr_applied = old_applied;
            m.hdr_external = old_external;
            if (!save_now()) NXLOG_W(kTag, "cannot roll back the display snapshot: %s", err.c_str());
            out.reason = "Windows accepted the request but HDR stayed off";
            return out;
        }
        out.ok = true;
        out.changed = true;
        out.owned = true;
        out.reason = "Windows HDR is now on; the original state will be restored on exit";
        return out;
    }

    if (!m.hdr_owned) {
        out.reason = "Windows HDR is not managed by EmblemWeave on this monitor; it is never turned off on exit";
        return out;
    }
    if (m.hdr_external) {
        out.reason = "Windows HDR was changed outside EmblemWeave; it will be left alone";
        return out;
    }
    if (!enabled) {
        m.hdr_owned = false;
        m.hdr_external = false;
        m.hdr_applied = m.hdr_enabled;
        out.ok = save_now();
        if (!out.ok) out.reason = "Windows HDR is off, but the display snapshot could not be saved: " + err;
        else {
            out.already = true;
            out.owned = false;
            out.reason = "Windows HDR is already at its original state";
        }
        return out;
    }
    if (enabled != m.hdr_applied) {
        m.hdr_owned = false;
        m.hdr_external = true;
        out.ok = save_now();
        if (!out.ok) out.reason = "the display snapshot could not be saved: " + err;
        else out.reason = "Windows HDR was changed outside EmblemWeave; left as it is";
        return out;
    }
    // Restore: save the cleared ownership first, then write the original state. On failure put the ownership back.
    m.hdr_owned = false;
    m.hdr_external = false;
    m.hdr_applied = m.hdr_enabled;
    if (!save_now()) {
        m.hdr_owned = old_owned;
        m.hdr_applied = old_applied;
        m.hdr_external = old_external;
        out.reason = "cannot save the display snapshot before restoring HDR: " + err;
        return out;
    }
    if (!backend.apply_hdr(m.device, m.hdr_enabled, &why)) {
        m.hdr_owned = old_owned;
        m.hdr_applied = old_applied;
        m.hdr_external = old_external;
        if (!save_now()) NXLOG_W(kTag, "cannot roll back the display snapshot: %s", err.c_str());
        out.reason = "Windows refused to restore HDR: " + (why.empty() ? std::string("refused") : why);
        return out;
    }
    bool sup2 = false, on2 = true;
    if (!backend.current_hdr(m.device, &sup2, &on2, &why) || on2 != m.hdr_enabled) {
        m.hdr_owned = old_owned;
        m.hdr_applied = old_applied;
        m.hdr_external = old_external;
        if (!save_now()) NXLOG_W(kTag, "cannot roll back the display snapshot: %s", err.c_str());
        out.reason = "HDR restore could not be verified: " + (why.empty() ? std::string("the state did not change as requested") : why);
        return out;
    }
    out.ok = true;
    out.changed = true;
    out.owned = false;
    out.reason = "Windows HDR is restored to its original state";
    return out;
}

// --- real-backend wrappers ------------------------------------------------------------------------------------------------

namespace {
DisplayBackend* real_backend() { return win_display_backend(); }
}  // namespace

RestoreReport restore_display_session(const std::string& ini_path) {
    DisplayBackend* b = real_backend();
    return b ? end_display_session(ini_path, *b) : RestoreReport{};
}

RestoreReport end_display_session(const std::string& ini_path) {
    DisplayBackend* b = real_backend();
    return b ? end_display_session(ini_path, *b) : RestoreReport{};
}

bool recover_display_session(const std::string& ini_path, RestoreReport* report) {
    DisplayBackend* b = real_backend();
    if (!b) return true;
    return recover_display_session(ini_path, *b, report);
}

void mark_display_session_exclusive(const std::string& ini_path) {
    if (DisplayBackend* b = real_backend()) mark_display_session_exclusive(ini_path, *b);
}

void poll_display_session(const std::string& ini_path) {
    if (DisplayBackend* b = real_backend()) poll_display_session(ini_path, *b);
}

HdrChangeResult set_display_session_hdr(const std::string& ini_path, int monitor, bool enable) {
    DisplayBackend* b = real_backend();
    if (!b) {
        HdrChangeResult r;
        r.reason = "Windows HDR management is only available on Windows (Windows 11 24H2 or later to switch HDR)";
        return r;
    }
    return set_display_session_hdr(ini_path, monitor, enable, *b);
}

DisplayHdrStatus display_hdr_status(const std::string& ini_path, int monitor) {
    DisplayBackend* b = real_backend();
    if (!b) {
        DisplayHdrStatus s;
        s.reason = "Windows HDR management is only available on Windows";
        return s;
    }
    return display_hdr_status(ini_path, monitor, *b);
}

}  // namespace nxrt::extras
