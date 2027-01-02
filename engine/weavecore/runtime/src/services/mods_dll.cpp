// SPDX-License-Identifier: GPL-3.0-or-later
// Code mods as native libraries (nxrt/mod_api.h): every *.dll in exefs/ on Windows, and every *.so in exefs/ or lib/ on Linux, of an
// installed mod (installed_mods(), common.cpp) is loaded when play mode starts; its nxmod_init is called with a table of runtime
// functions at the game's first frame boundary (main thread), when the game's modules are mapped and relocated. [fs] dll_mods = false
// turns loading off.
// A DLL may also export nxmod_early, called straight after it is loaded: the place to register file edits (edit_file), which the RomFS
// image applies when it is built (fs.cpp, on the game's first file access, long before the first frame).
#define _SILENCE_CXX20_U8PATH_DEPRECATION_WARNING
#include <algorithm>
#include <chrono>
#include <cstring>
#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <atomic>
#include <exception>
#include <mutex>
#include <set>
#include <string>
#include <utility>
#include <unordered_map>
#include <vector>

#include "nxrt/abi.h"
#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/dispatch.h"
#include "nxrt/game.h"
#include "nxrt/game_identity.h"
#include "nxrt/hooks.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_info.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/mod_notice.h"
#include "nxrt/mod_panels.h"
#include "mod_emblemweave_internal.h"
#include "nxrt/platform.h"
#include "nxrt/services_api.h"
#include "services_internal.h"

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <dlfcn.h>
using HMODULE = void*;
#endif

namespace nxrt::services::modapi {
namespace {

constexpr const char* kTag = "mods";

struct Mod {
    std::string name;            // mod folder below [fs] mods, then the DLL's file name
    NxModApi api{};              // the mod's own copy (log() finds the mod by it)
    HMODULE dll = nullptr;
    NxModInitFn init = nullptr;
    NxModShutdownFn shutdown = nullptr;   // optional nxmod_shutdown export
    std::string dir;             // the mod's folder, UTF-8
    std::vector<uint32_t> hooks; // added during nxmod_init, removed if the mod declines
    bool declined = false;       // nxmod_early returned nonzero, a requirement failed, or nxmod_init returned nonzero
    bool declined_before_start = false;   // declined during load (nxmod_early or dependency resolution): nxmod_init is never called
    bool shutdown_called = false;
    std::string decline_reason;  // why a dependency/early/init check stopped the mod
    int early_rc = -1;           // nxmod_early's answer (-1: the DLL has no nxmod_early)
    int init_rc = -1;            // nxmod_init's answer (-1: not called, or declined at load)
    int hooks_inline = 0;        // registrations, for the mods report: a mod with no hooks and no panels does nothing
    int hooks_mid = 0;
    int hooks_entry = 0;
    int hooks_missing = 0;       // registrations this build has no site for: they never run
    int callback_errors = 0;     // caught C++ exceptions from this mod's runtime callbacks/events
    std::string callback_error;  // the last caught exception text, for status and diagnostics
};
constexpr int kMaxCallbackFailures = 3;

std::string exception_text(const std::exception& e) {
    const char* w = e.what();
    return w && *w ? std::string(w) : std::string("std::exception");
}

void write_mods_report_now(const char* phase);   // the report body (defined with the other report code)
void write_mods_report(const char* phase);        // immediate full report write (load/start/shutdown)
void request_report_update(const char* phase);    // coalesced write after repeated callback failures
void flush_mods_report(bool force);               // write a pending report when due (or when force is set)

struct FrameFn {
    NxModFrameFn fn;
    void* user;
    const Mod* owner;            // the mod whose nxmod_init registered it (removed if that mod declines), or null
    int failures = 0;            // caught exceptions; the callback is disabled at kMaxCallbackFailures
};

// A function a mod gave the game (make_function): the thunk "mod.fn.<n>" runs mod_function, which finds this by the thunk's name.
struct ModFn {
    NxModFunctionFn fn;
    void* user;
    const Mod* owner;            // the mod whose nxmod_init made it (switched off if that mod declines), or null
    int failures = 0;            // caught exceptions; the thunk answers 0 when disabled
};

// A file edit a mod registered (edit_file)
struct Editor {
    std::string key;             // image path, lower case ASCII: "/gamedata/job.bin"
    std::string path;            // as the mod wrote it (handed back in NxModFile::path)
    NxModFileFn fn;
    void* user;
    const Mod* owner;            // the mod whose nxmod_early / nxmod_init registered it, or null
    bool (*match)(const std::string& key) = nullptr;   // a runtime edit (add_runtime_edit): matches by pattern instead of key
    std::string owner_name;      // a runtime edit's owner, for the log
    int failures = 0;            // caught exceptions; the editor is disabled at kMaxCallbackFailures
};

// A panel a mod added to the Mods tab (add_panel, version 4)
struct Panel {
    std::string title;
    NxModPanelFn fn;
    void* user;
    const Mod* owner;            // the mod whose nxmod_init added it (removed if that mod declines), or null
    bool live;                   // shown: added outside nxmod_init, or that nxmod_init has succeeded
    int failures = 0;            // caught exceptions; the panel is disabled at kMaxCallbackFailures
};

// An enabled code mod rejected by manifest compatibility enforcement: no library was loaded and no code ran.
struct Rejection {
    std::string folder;
    std::string id;
    std::string version;
    std::vector<std::string> reasons;   // blocking findings from evaluate_all_manifests(), in its order
};

struct State {
    std::mutex mu;
    std::vector<Panel> panels;
    std::vector<Editor> editors;
    bool edits_closed = false;   // the RomFS image has asked: later edit_file calls are too late
    std::vector<std::string> folders;   // the installed mods' folders (mod_folder), filled on first use
    bool folders_known = false;
    ModCodec codec;
    std::unordered_map<std::string, ModFn> fns;   // by thunk name
    std::vector<Mod*> mods;      // never freed: hooks and frame callbacks may still point into the DLLs
    std::vector<FrameFn> frame;
    Mod* in_init = nullptr;      // the mod whose nxmod_init is running (main thread)
    uint32_t frame_hook = 0;
    uint64_t main_base = 0;
    std::vector<std::string> notices;   // shown on screen at start (notice())
    std::vector<std::pair<std::string, std::string>> failures;   // (mod/folder.dll, why it did not load), for the mods report
    std::vector<Rejection> rejections;   // enabled code mods rejected by manifest compatibility enforcement
    std::vector<Mod*> init_order; // non-declined mods in dependency order (provider before dependent)
    bool ready_emitted = false;   // game.ready event was emitted for this run
    bool loaded = false;
    bool started = false;        // nxmod_init has run (first frame boundary)
    bool shut_down = false;      // shutdown_dll_mods has run
    std::string report_phase;    // last phase written to the mods report ("loaded" / "started"); kept through shutdown
    bool report_dirty = false;   // a callback failure was recorded since the last report write
    std::chrono::steady_clock::time_point last_report_write{};
};
State& st() {
    static State s;
    return s;
}

// Counts a caught callback failure for its mod owner (when there is one) and logs it. Does not hold st().mu while logging.
void note_callback_failure(const char* owner_name, Mod* owner, const char* what, const std::string& detail) {
    int count = 0;
    std::string name = owner_name ? owner_name : "runtime";
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (!owner && owner_name && *owner_name) {
            for (Mod* m : st().mods)
                if (m && m->name == owner_name) { owner = m; break; }
        }
        if (owner) {
            count = ++owner->callback_errors;
            owner->callback_error = std::string(what) + ": " + detail;
            name = owner->name;
        }
    }
    NXLOG_W(kTag, "%s: %s callback threw: %s (caught, failure %d; the game continues)", name.c_str(), what, detail.c_str(), count);
    diag_note_event("mods", (name + ": " + what + " callback exception").c_str());
    std::string phase;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        phase = st().report_phase;
    }
    if (phase.empty()) phase = st().started ? "started" : "loaded";
    request_report_update(phase.c_str());
}

// A hook callback threw a C++ exception. hooks.cpp already caught it and skips the hook; this attributes it to the mod
// that owns it, counts it, and drops the live hook count when hooks.cpp removed the hook after the third failure.
void note_hook_failure(const char* owner_name, const char* kind, uint64_t addr, const char* detail, int failures, bool removed) {
    const std::string k = kind ? kind : "?";
    const std::string d = detail ? detail : "exception";
    std::string name = owner_name && *owner_name ? owner_name : "runtime";
    int count = 0;
    std::string phase;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        Mod* owner = nullptr;
        if (owner_name && *owner_name)
            for (Mod* m : st().mods)
                if (m && m->name == owner_name) { owner = m; break; }
        if (owner) {
            count = ++owner->callback_errors;
            owner->callback_error = "hook_" + k + ": " + d;
            if (removed) {
                if (k == "inline" && owner->hooks_inline > 0) --owner->hooks_inline;
                else if (k == "midhook" && owner->hooks_mid > 0) --owner->hooks_mid;
                else if (k == "entryhook" && owner->hooks_entry > 0) --owner->hooks_entry;
            }
            name = owner->name;
        }
        phase = st().report_phase;
    }
    NXLOG_W(kTag, "%s: %s hook at 0x%016llx threw: %s (caught, failure %d; %s)", name.c_str(), k.c_str(),
            static_cast<unsigned long long>(addr), d.c_str(), failures, removed ? "hook removed" : "the game continues");
    diag_note_event("mods", (name + ": hook " + k + " exception").c_str());
    request_report_update(phase.empty() ? "started" : phase.c_str());
}

bool mods_shut_down() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().shut_down;
}

std::string mod_name(const NxModApi* api) {
    std::lock_guard<std::mutex> lk(st().mu);
    for (const Mod* m : st().mods)
        if (&m->api == api) return m->name;
    return "?";
}

void api_log(const NxModApi* api, int level, const char* text) {
    const std::string name = mod_name(api);
    const char* t = text ? text : "";
    switch (level) {
    case 0: NXLOG_E(kTag, "%s: %s", name.c_str(), t); break;
    case 1: NXLOG_W(kTag, "%s: %s", name.c_str(), t); break;
    case 2: NXLOG_I(kTag, "%s: %s", name.c_str(), t); break;
    default: NXLOG_D(kTag, "%s: %s", name.c_str(), t); break;
    }
}

// NxModApi v7: player-facing notices are separate from log(). The queue copies
// text and never calls back into the mod or the renderer on this thread.
void api_notice(const NxModApi* api, int level, const char* text) {
    const std::string name = mod_name(api);
    ::nxrt::modnotice::post(name.c_str(), level, text);
}

uint32_t track(uint32_t id) {
    if (id && st().in_init) {
        st().in_init->hooks.push_back(id);
        // Attribution for the hook-chain report (hooks.h): a mod's hooks carry its folder name, so two mods at one site are
        // named in the runtime log and the crash report instead of both reading "?".
        hook_set_owner(id, st().in_init->name.c_str());
    }
    return id;
}

// ---- the sites main was lifted with ---------------------------------------------------------------------------------------------------
// Whoever builds weavecore.exe writes the site list main was lifted with next to it, as <exe>.sites: Set up (weavecore_build.py
// write_lifted_sites, with an @nsobid line) or the developer build (game-build/weavecore/CMakeLists.txt, a copy of the list the libraries
// were lifted with). Without the file the list is unknown: hooks are not checked (a midhook only by the "is a lifted function" test).
struct SiteList {
    bool known = false;
    std::string bid;                                 // upper-case hex, "" when the file has no @nsobid line
    std::set<std::pair<std::string, uint64_t>> sites;   // (kind, guest address)
};

std::string upper(std::string t) {
    for (char& ch : t) ch = static_cast<char>(std::toupper(static_cast<unsigned char>(ch)));
    return t;
}

// Reads a site list: `<kind> <address>` lines, `#` comments, `@nsobid <id>`. Every kind is kept (patch lines too).
bool read_site_list(const std::filesystem::path& file, SiteList* out) {
    std::ifstream f(file);
    if (!f) return false;
    std::string line;
    while (std::getline(f, line)) {
        if (const size_t h = line.find('#'); h != std::string::npos) line.resize(h);
        char kind[32] = {}, arg[80] = {};
        if (std::sscanf(line.c_str(), "%31s %79s", kind, arg) != 2) continue;
        if (upper(kind) == "@NSOBID") out->bid = upper(arg);
        else out->sites.insert({kind, std::strtoull(arg, nullptr, 16)});
    }
    out->known = true;
    return true;
}

// The list written next to the running binary, read once.
SiteList exe_site_list() {
    SiteList l;
    const std::string exe = platform::module_path();
    if (exe.empty()) return l;
    const std::filesystem::path file = std::filesystem::u8path(exe).replace_extension(".sites");
    const std::u8string name = file.filename().u8string();
    const char* shown = reinterpret_cast<const char*>(name.c_str());
    if (read_site_list(file, &l)) NXLOG_I(kTag, "this build's hook sites: %zu (%s)", l.sites.size(), shown);
    else NXLOG_I(kTag, "no %s next to the exe: hooks of code mods are not checked against this build's sites", shown);
    return l;
}

// set_lifted_sites_for_tests() replaces the list for a test; until it does, the binary's own is read on first use.
SiteList g_test_sites;
bool g_test_sites_on = false;

const SiteList& lifted_sites() {
    if (g_test_sites_on) return g_test_sites;
    static const SiteList list = exe_site_list();
    return list;
}

// A main.sites build ID against the list's: a prefix of it, the rest zeros (as Set up's bid_matches).
bool same_build(const std::string& mod_bid, const std::string& list_bid) {
    if (list_bid.empty()) return true;               // a developer build's list: assume the same game build
    std::string full = list_bid;
    full.resize(64, '0');
    const std::string t = upper(mod_bid);
    if (t.size() < 16 || t.size() > 64 || full.compare(0, t.size(), t) != 0) return false;
    return full.find_first_not_of('0', t.size()) == std::string::npos;
}

// Whether a hook of this kind at addr can run in this build. Addresses outside main are not checked (sites are main's only).
bool site_ok(const char* kind, uint64_t addr) {
    const uint64_t base = st().main_base;
    if (!addr || !base || addr < base || addr >= base + 0x400000000ull) return true;
    const SiteList& l = lifted_sites();
    if (!l.known) return std::strcmp(kind, "midhook") != 0 || fn_lookup(addr) != nullptr;
    return l.sites.count({kind, addr}) != 0;
}

// False when this build has no such site; the caller counts the registration as missing only when hook_add_* returned an id.
bool check_hook(const char* api_fn, const char* kind, uint64_t addr) {
    if (site_ok(kind, addr)) return true;
    Mod* m = st().in_init;
    NXLOG_W(kTag, "%s: %s(0x%llx): this build has no %s site there, the hook will never run (a mod lists its sites in "
                  "exefs/*.sites; building the game again lifts them in)", m ? m->name.c_str() : "a code mod", api_fn,
            static_cast<unsigned long long>(addr), kind);
    return false;
}

std::string u8(const std::filesystem::path& p);   // defined below, with the other path helpers

// ---- the mods report beside the log ---------------------------------------------------------------------------------------------------
// <the log's name>.mods.json, rewritten when the DLLs are loaded and again after nxmod_init: what each code mod did, so a mod that
// installs and starts but changes nothing (no hooks, no panels) can be told apart from one that never ran, without reading the log.
std::string json_text(const std::string& s) {
    std::string out = "\"";
    for (const unsigned char c : s) {
        switch (c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\b': out += "\\b"; break;
        case '\f': out += "\\f"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (c < 0x20) {
                char esc[8];
                std::snprintf(esc, sizeof esc, "\\u%04x", static_cast<unsigned>(c));
                out += esc;
            } else {
                out += static_cast<char>(c);
            }
        }
    }
    return out + "\"";
}

std::string report_target() {
    const char* path = log_path();
    if (!path || !*path) return {};
    std::filesystem::path file = std::filesystem::u8path(path);
    file.replace_extension();
    file += ".mods.json";
    return u8(file);
}

std::string row_status_text(const ModReportRow& r) {
    if (r.rejected) return "rejected";
    if (!r.error.empty()) return "failed";
    if (r.declined_at_load) return "declined-at-load";
    if (r.declined || r.init_rc > 0) return "declined";
    if (r.init_rc < 0) return "waiting";
    if (r.init_rc != 0) return "declined";
    return "started";
}

std::string row_state_text(const ModReportRow& r) {
    const std::string s = row_status_text(r);
    if (s != "started") return s;
    const int live = std::max(0, r.inline_hooks + r.mid_hooks + r.entry_hooks - r.hooks_missing);
    return live > 0 || r.panels > 0 || r.edits > 0 || r.frames > 0 ? "operational" : "initialized";
}

void fill_manifest_fields(ModReportRow& row, const std::string& mod_dir) {
    const mod_info::InstalledManifest mf = mod_info::installed_manifest(mod_dir);
    if (!mf.id.empty()) row.id = mf.id;
    if (!mf.version.empty()) row.version = mf.version;
    if (!mf.error.empty()) row.manifest_error = mf.error;
}

constexpr auto kReportMinInterval = std::chrono::milliseconds(250);

std::mutex g_report_write_mu;   // serializes whole report builds/writes from callback, frame and shutdown threads

void write_mods_report(const char* phase) {
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().report_phase = phase ? phase : "";
        st().report_dirty = false;
        st().last_report_write = std::chrono::steady_clock::now();
    }
    write_mods_report_now(phase);
}

void request_report_update(const char* phase) {
    bool due = false;
    std::string p;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (phase && *phase) st().report_phase = phase;
        p = st().report_phase.empty() ? (st().started ? "started" : "loaded") : st().report_phase;
        const auto now = std::chrono::steady_clock::now();
        if (st().last_report_write.time_since_epoch().count() == 0 || now - st().last_report_write >= kReportMinInterval) {
            due = true;
            st().report_dirty = false;
            st().last_report_write = now;
        } else {
            st().report_dirty = true;
        }
    }
    if (due) write_mods_report_now(p.c_str());
}

void flush_mods_report(bool force) {
    bool write = false;
    std::string p;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (!st().report_dirty) return;
        p = st().report_phase.empty() ? (st().started ? "started" : "loaded") : st().report_phase;
        const auto now = std::chrono::steady_clock::now();
        if (force || now - st().last_report_write >= kReportMinInterval) {
            write = true;
            st().report_dirty = false;
            st().last_report_write = now;
        }
    }
    if (write && !report_target().empty()) write_mods_report_now(p.c_str());
}

void write_mods_report_now(const char* phase) {
    const std::string path = report_target();
    if (path.empty()) return;
    std::lock_guard<std::mutex> write_lk(g_report_write_mu);
    std::vector<Mod*> mods;
    std::unordered_map<const Mod*, int> panels, edits, frames, cb_errors;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().report_phase = phase ? phase : "";
        mods = st().mods;
        for (const Panel& p : st().panels)
            if (p.live && p.fn) ++panels[p.owner];
        for (const Editor& e : st().editors)
            if (e.owner && e.fn) ++edits[e.owner];
        for (const FrameFn& f : st().frame)
            if (f.owner && f.fn) ++frames[f.owner];
        for (const Mod* m : mods) cb_errors[m] = m->callback_errors;
    }
    std::vector<std::pair<std::string, std::string>> failures;
    std::vector<Rejection> rejections;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        failures = st().failures;
        rejections = st().rejections;
    }
    // Manifest compatibility findings come from mod_info::evaluate_all_manifests(), the same evaluator the F1 Mods page
    // uses, and are attached to discovered[] and the code-mod rows (plus load errors and caught callback errors here).
    const std::vector<InstalledMod> all = all_mods();
    const std::filesystem::path root = std::filesystem::u8path(mods_dir());
    std::unordered_map<std::string, mod_info::InstalledManifest> manifests;
    auto manifest_of = [&](const std::string& folder) -> const mod_info::InstalledManifest& {
        const auto it = manifests.find(folder);
        if (it != manifests.end()) return it->second;
        return manifests.emplace(folder, mod_info::installed_manifest(u8(root / std::filesystem::u8path(folder)))).first->second;
    };
    const mod_info::ManifestLookupFn manifest_lookup = [&](const std::string& folder) -> const mod_info::InstalledManifest& {
        return manifest_of(folder);
    };
    const game_identity::Identity& game_id = game_identity::current();
    const std::map<std::string, mod_info::ManifestEvaluation> eval_all =
        mod_info::evaluate_all_manifests(all, manifest_lookup, NXMOD_API_VERSION, &game_id);
    auto compat_for = [&](const std::string& folder) -> mod_info::ManifestEvaluation {
        const auto it = eval_all.find(folder);
        return it == eval_all.end() ? mod_info::ManifestEvaluation{} : it->second;
    };
    std::vector<ModReportRow> rows;
    rows.reserve(mods.size() + failures.size() + rejections.size());
    // name is "<mod folder>/<file>": cut at the last '/', so a mod nested below the mods folder ("contents/Extra/Name") keeps
    // its whole folder path and matches the installed mod's name in the launcher's Mods page.
    for (const auto& [name, error] : failures) {
        ModReportRow row;
        row.folder = name.substr(0, name.rfind('/'));
        row.dll = name;
        row.error = error;
        fill_manifest_fields(row, u8(root / std::filesystem::u8path(row.folder)));
        mod_info::ManifestEvaluation cf = compat_for(row.folder);
        const size_t dslash = row.dll.rfind('/');
        const std::string leaf = dslash == std::string::npos ? row.dll : row.dll.substr(dslash + 1);
        if (!error.empty()) cf.errors.push_back("load error: " + leaf + ": " + error);
        row.compatibility_errors = std::move(cf.errors);
        row.compatibility_warnings = std::move(cf.warnings);
        rows.push_back(std::move(row));
    }
    for (const Rejection& rj : rejections) {
        ModReportRow row;
        row.folder = rj.folder;
        row.rejected = true;
        row.id = rj.id;
        row.version = rj.version;
        const mod_info::ManifestEvaluation cf = compat_for(rj.folder);
        row.compatibility_errors = cf.errors;
        row.compatibility_warnings = cf.warnings;
        row.manifest_error = manifest_of(rj.folder).error;
        rows.push_back(std::move(row));
    }
    int load_order = 0;
    for (const Mod* m : mods) {
        ModReportRow row;
        row.folder = m->name.substr(0, m->name.rfind('/'));
        row.dll = m->name;
        row.load_order = ++load_order;
        row.early_rc = m->early_rc;
        row.init_rc = m->init_rc;
        row.declined = m->declined;
        row.declined_at_load = m->declined_before_start;
        row.decline_reason = m->decline_reason;
        row.inline_hooks = m->hooks_inline;
        row.mid_hooks = m->hooks_mid;
        row.entry_hooks = m->hooks_entry;
        row.hooks_missing = m->hooks_missing;
        row.missing_sites = sites_missing(m->dir);
        const auto it = panels.find(m);
        row.panels = it == panels.end() ? 0 : it->second;
        const auto eit = edits.find(m);
        row.edits = eit == edits.end() ? 0 : eit->second;
        const auto fit = frames.find(m);
        row.frames = fit == frames.end() ? 0 : fit->second;
        fill_manifest_fields(row, m->dir);
        const std::string declared_id = ::nxrt::services::modext::identity_for(&m->api);
        const uint32_t declared_version = ::nxrt::services::modext::version_for(&m->api);
        if (declared_version != 0) {
            row.id = declared_id;
            row.version = std::to_string(declared_version);
        } else if (row.id.empty()) {
            row.id = declared_id;
        }
        const auto cit = cb_errors.find(m);
        row.callback_errors = (cit == cb_errors.end() ? 0 : cit->second) + ::nxrt::services::modext::callback_errors_for(&m->api);
        {
            mod_info::ManifestEvaluation cf = compat_for(row.folder);
            const size_t dslash = row.dll.rfind('/');
            const std::string leaf = dslash == std::string::npos ? row.dll : row.dll.substr(dslash + 1);
            if (m->declined || m->declined_before_start) {
                const std::string why = !m->decline_reason.empty() ? m->decline_reason : "declined";
                cf.errors.push_back("load error: " + leaf + ": " + why);
            }
            if (row.callback_errors > 0)
                cf.warnings.push_back(leaf + ": " + std::to_string(row.callback_errors) + " callback error(s) caught");
            row.compatibility_errors = std::move(cf.errors);
            row.compatibility_warnings = std::move(cf.warnings);
        }
        rows.push_back(std::move(row));
    }
    ModReportMeta meta;
    meta.phase = phase ? phase : "";
    meta.game = game::info().id ? game::info().id : "";
    meta.dll_mods = config_get_bool("fs", "dll_mods", true);
    const SiteList& sites = lifted_sites();
    meta.sites_known = sites.known;
    meta.sites = static_cast<int>(sites.sites.size());
    meta.api_version = NXMOD_API_VERSION;
#ifdef _WIN32
    meta.platform = "windows";
#else
    meta.platform = "linux";
#endif
    meta.notices = true;
    meta.game_build = game_id.build;
    meta.game_version = game_id.version;
    meta.game_build_source = game_id.source;
    // Every mod folder found, enabled or not: the report says what the runtime discovered and what it was allowed to load.
    for (const InstalledMod& im : all_mods()) {
        ModDiscovered d;
        d.folder = im.folder.empty() ? im.name : im.folder;
        d.enabled = im.enabled;
        std::error_code ec;
        const std::filesystem::path dir = std::filesystem::u8path(mods_dir()) / std::filesystem::u8path(d.folder);
        d.has_romfs = std::filesystem::is_directory(dir / "romfs", ec);
        ec.clear();
        d.has_code = std::filesystem::is_directory(dir / "exefs", ec);
        if (!d.has_code) {
            ec.clear();
            d.has_code = std::filesystem::is_directory(dir / "lib", ec);
        }
        const mod_info::InstalledManifest mf = mod_info::installed_manifest(u8(dir));
        d.id = mf.id;
        d.version = mf.version;
        d.manifest_error = mf.error;
        const mod_info::ManifestEvaluation cf = compat_for(d.folder);
        d.validated = !cf.invalid_manifest;
        d.eligible = im.enabled && cf.eligible();
        d.rejected = im.enabled && !cf.eligible();
        d.compatibility_errors = cf.errors;
        d.compatibility_warnings = cf.warnings;
        meta.discovered.push_back(std::move(d));
    }
    if (mods_report_file(path, meta, rows)) NXLOG_I(kTag, "mods report: %s", path.c_str());
}

// The two lines a clash produces, from names and the target only: no logging, no state, so a test asserts the wording itself
// instead of capturing a log sink. `owners` come from hook_owners_at before the new hook is installed.
ModHookClash hook_clash_text_impl(uint32_t id, uint64_t addr, const char* kind, const std::string& mod_name,
                                  const std::string& owners) {
    ModHookClash out;
    if (!id || owners.empty()) return out;   // no registration, no site: nothing to report
    // A mod that hooks one site twice makes a chain of its own labels; that is its business, not a clash between mods.
    bool other_mod = false;
    for (size_t at = 0; at < owners.size();) {
        const size_t next = owners.find(" -> ", at);
        const std::string name = owners.substr(at, next == std::string::npos ? std::string::npos : next - at);
        if (name != mod_name) other_mod = true;
        if (next == std::string::npos) break;
        at = next + 4;
    }
    if (!other_mod) return out;
    char target[32];
    std::snprintf(target, sizeof target, "0x%llx", static_cast<unsigned long long>(addr));
    const std::string k = kind ? kind : "?";
    out.clash = true;
    out.log = mod_name + ": also hooks " + target + " (" + k + "), which another mod took first: " + owners +
              ". They run in mod folder order; an " + k + " that returns nonzero ends the chain, so the first mod decides.";
    out.notice = owners + " -> " + mod_name + " both hook " + target + " (" + k + "); they run in that order";
    return out;
}

// Two mods at one site: report the clash while the mods load, before either hook can run, naming the target and both owners in the
// log and in the start-up notice. The order that decides is the registration order, and it is deterministic here: installed_mods()
// sorts by folder name (case-insensitive) and a mod registers its hooks in its own nxmod_init. An entry or midhook that returns
// nonzero ends the chain, so the first-loaded mod owns the decision; inline hooks all run, in that same order.
void note_hook_clash(uint32_t id, uint64_t addr, const char* kind_name, const char* owners) {
    const Mod* m = st().in_init;
    if (!m) return;   // the runtime's own hooks are labelled where they are added, not here
    const ModHookClash text = hook_clash_text_impl(id, addr, kind_name, m->name, owners ? owners : "");
    if (!text.clash) return;
    NXLOG_W(kTag, "%s", text.log.c_str());
    std::lock_guard<std::mutex> lk(st().mu);
    st().notices.push_back(text.notice);
}

// The site is described before the hook goes in (so the chain names the other mods and not this one twice) and reported only
// after the registration succeeded: a hook that failed to register (a null function) never runs, so it is not a clash.
uint32_t api_hook_inline(uint64_t addr, NxModInlineFn fn, void* user) {
    if (!fn || mods_shut_down()) return 0;   // no invalid callback, and nothing new after shutdown
    const bool site_present = check_hook("hook_inline", "inline", addr);
    char owners[4 * ::nxrt::kHookOwnerMax] = {};
    ::nxrt::hook_owners_at(addr, ::nxrt::HookKind::Inline, owners, sizeof owners);
    const uint32_t id = track(hook_add_inline(addr, fn, user));
    if (id) {
        if (Mod* m = st().in_init) {
            ++m->hooks_inline;
            if (!site_present) ++m->hooks_missing;   // only a registration that exists can never run
        }
    }
    note_hook_clash(id, addr, "inline", owners);
    return id;
}
uint32_t api_hook_mid(uint64_t addr, NxModSiteFn fn, void* user) {
    if (!fn || mods_shut_down()) return 0;
    const bool site_present = check_hook("hook_mid", "midhook", addr);
    char owners[4 * ::nxrt::kHookOwnerMax] = {};
    ::nxrt::hook_owners_at(addr, ::nxrt::HookKind::Mid, owners, sizeof owners);
    const uint32_t id = track(hook_add_mid(addr, fn, user));
    if (id) {
        if (Mod* m = st().in_init) {
            ++m->hooks_mid;
            if (!site_present) ++m->hooks_missing;
        }
    }
    note_hook_clash(id, addr, "midhook", owners);
    return id;
}
uint32_t api_hook_entry(uint64_t addr, NxModSiteFn fn, void* user) {
    if (!fn || mods_shut_down()) return 0;
    const bool site_present = check_hook("hook_entry", "entryhook", addr);
    char owners[4 * ::nxrt::kHookOwnerMax] = {};
    ::nxrt::hook_owners_at(addr, ::nxrt::HookKind::Entry, owners, sizeof owners);
    const uint32_t id = track(hook_add_entry(addr, fn, user));
    if (id) {
        if (Mod* m = st().in_init) {
            ++m->hooks_entry;
            if (!site_present) ++m->hooks_missing;
        }
    }
    note_hook_clash(id, addr, "entryhook", owners);
    return id;
}
int api_hook_remove(uint32_t id) { return hook_remove(id) ? 1 : 0; }

int api_is_function(uint64_t addr) { return addr && (fn_lookup(addr) || hle_is_thunk(addr)) ? 1 : 0; }

uint64_t api_call_guest(::Ctx* c, uint64_t addr, const uint64_t* args, int nargs) {
    if (!c || !addr) return 0;
    if (!api_is_function(addr)) {   // the runtime would trap (and end the game) on a call to an address that is not a lifted function
        NXLOG_W(kTag, "call_guest(0x%llx): not a lifted function, not called (returns 0)", static_cast<unsigned long long>(addr));
        return 0;
    }
    const ::Ctx saved = *c;
    for (int i = 0; i < 8; ++i) c->x[i] = (args && i < nargs) ? args[i] : 0;
    // below the caller's stack, 16-byte aligned (the stack the hook was given stays as it was)
    sp(c) = (sp(c) - 0x100) & ~uint64_t{0xF};
    call_indirect(c, addr);
    const uint64_t result = c->x[0];
    *c = saved;
    return result;
}

int api_is_mapped(uint64_t addr, uint64_t size) { return addr && mem::is_mapped(addr, size) ? 1 : 0; }

void api_on_frame(NxModFrameFn fn, void* user) {
    if (!fn) return;
    bool rejected = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (st().shut_down) rejected = true;
        else st().frame.push_back({fn, user, st().in_init, 0});
    }
    if (rejected) NXLOG_W(kTag, "on_frame: ignored, mods have shut down");
}

// The handler of every make_function thunk: the runtime names the thunk it is running (hle_current_name), the name finds the mod's
// function. A function of a mod that declined, or an unknown name, answers 0. A throwing function is isolated and disabled after 3.
void mod_function(::Ctx* c) {
    ModFn f{};
    std::string thunk;
    if (const char* name = hle_current_name()) {
        thunk = name;
        std::lock_guard<std::mutex> lk(st().mu);
        if (auto it = st().fns.find(name); it != st().fns.end()) f = it->second;
    }
    if (!f.fn) {
        c->x[0] = 0;
        return;
    }
    std::string thrown;
    try {
        f.fn(c, f.user);
    } catch (const std::exception& e) {
        thrown = exception_text(e);
    } catch (...) {
        thrown = "unknown C++ exception";
    }
    if (thrown.empty()) return;
    int failures = 0;
    bool disabled = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (!thunk.empty()) {
            const auto it = st().fns.find(thunk);
            if (it != st().fns.end() && it->second.fn == f.fn && it->second.user == f.user) {
                failures = ++it->second.failures;
                if (failures >= kMaxCallbackFailures) {
                    it->second.fn = nullptr;
                    disabled = true;
                }
            }
        }
    }
    note_callback_failure(f.owner ? f.owner->name.c_str() : "runtime", const_cast<Mod*>(f.owner), "mod function", thrown);
    if (disabled) NXLOG_W(kTag, "%s: mod function %s disabled after %d exceptions", f.owner ? f.owner->name.c_str() : "runtime", thunk.c_str(), failures);
    c->x[0] = 0;   // a throwing guest helper returns 0 instead of a half-written result
}

uint64_t api_make_function(NxModFunctionFn fn, void* user) {
    if (!fn || mods_shut_down()) return 0;
    std::string name;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        name = "mod.fn." + std::to_string(st().fns.size());
        st().fns.emplace(name, ModFn{fn, user, st().in_init, 0});
    }
    const uint64_t addr = hle_register(name.c_str(), &mod_function);
    if (!addr) {   // out of thunks (logged by the runtime)
        std::lock_guard<std::mutex> lk(st().mu);
        st().fns[name].fn = nullptr;
    }
    return addr;
}

int api_make_writable(uint64_t addr, uint64_t size) {
    if (!addr || !size || !mem::is_mapped(addr, size)) return 0;
    const uint64_t first = addr & ~uint64_t{mem::kPage - 1};
    const uint64_t end = (addr + size + mem::kPage - 1) & ~uint64_t{mem::kPage - 1};
    return mem::protect(first, end - first, mem::Prot::RW) ? 1 : 0;
}

// ---- version 3: file edits and helpers ---------------------------------------------------------------------------------------------
std::string edit_key(const char* path) {
    std::string k = path ? path : "";
    std::replace(k.begin(), k.end(), '\\', '/');
    while (!k.empty() && k.front() == '/') k.erase(k.begin());
    for (char& ch : k)
        if (ch >= 'A' && ch <= 'Z') ch = static_cast<char>(ch + 32);
    return k.empty() ? k : "/" + k;
}

int api_edit_file(const char* path, NxModFileFn fn, void* user) {
    const std::string key = edit_key(path);
    if (key.empty() || !fn) return 0;
    std::lock_guard<std::mutex> lk(st().mu);
    if (st().shut_down) {
        NXLOG_W(kTag, "edit_file(%s): refused, mods have shut down", path);
        return 0;
    }
    if (st().edits_closed) {
        NXLOG_W(kTag, "edit_file(%s): too late, the game's file system is already set up (register it from nxmod_early)", path);
        return 0;
    }
    st().editors.push_back({key, path, fn, user, st().in_init});
    return 1;
}

uint32_t api_mod_count() {
    std::lock_guard<std::mutex> lk(st().mu);
    if (!st().folders_known) {
        st().folders_known = true;
        namespace stdfs = std::filesystem;
        const stdfs::path root = stdfs::u8path(mods_dir());
        for (const RomfsMod& m : installed_mods()) {
            const std::u8string s = (root / stdfs::u8path(m.name)).lexically_normal().u8string();
            st().folders.emplace_back(reinterpret_cast<const char*>(s.data()), s.size());
        }
    }
    return static_cast<uint32_t>(st().folders.size());
}
const char* api_mod_folder(uint32_t index) {
    const uint32_t n = api_mod_count();
    std::lock_guard<std::mutex> lk(st().mu);
    return index < n ? st().folders[index].c_str() : nullptr;   // the strings are never changed once filled
}

int64_t api_read_file(const char* path, void* buf, uint64_t cap) {
    if (!path || !*path) return -1;
    std::error_code ec;
    const std::filesystem::path p = std::filesystem::u8path(path);
    if (!std::filesystem::is_regular_file(p, ec)) return -1;
    std::ifstream f(p, std::ios::binary | std::ios::ate);
    if (!f) return -1;
    const int64_t size = static_cast<int64_t>(f.tellg());
    if (size < 0) return -1;
    const uint64_t n = std::min<uint64_t>(static_cast<uint64_t>(size), buf ? cap : 0);
    if (n) {
        f.seekg(0);
        f.read(static_cast<char*>(buf), static_cast<std::streamsize>(n));
        if (static_cast<uint64_t>(f.gcount()) != n) return -1;
    }
    return size;
}

int api_write_file(const char* path, const void* data, uint64_t size) {
    if (!path || !*path || (size && !data)) return 0;
    const std::filesystem::path p = std::filesystem::u8path(path);
    std::filesystem::path tmp = p;
    tmp += ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        if (!f) return 0;
        if (size) f.write(static_cast<const char*>(data), static_cast<std::streamsize>(size));
        f.flush();
        if (!f) return 0;
    }
    std::error_code ec;
    std::filesystem::rename(tmp, p, ec);
    if (ec) {
        std::filesystem::remove(tmp, ec);
        return 0;
    }
    return 1;
}

int64_t api_zstd_decompress(const void* src, uint64_t src_size, void* dst, uint64_t cap) {
    return st().codec.zstd_decompress && src ? st().codec.zstd_decompress(src, src_size, dst, cap) : -1;
}
int64_t api_zstd_compress(const void* src, uint64_t src_size, void* dst, uint64_t cap, int level) {
    return st().codec.zstd_compress && (src || !src_size) ? st().codec.zstd_compress(src, src_size, dst, cap, level) : -1;
}

// ---- version 4: panels in the overlay's Mods tab ---------------------------------------------------------------------------------
std::atomic<bool> g_panel_visible{false};

// The mod whose nxmod_early / nxmod_init is running on this thread, or null. add_panel may be called from any thread, so it goes by
// this and not by State::in_init: another thread's panel is not the starting mod's (fefw-recomp 3d83bb5).
thread_local const Mod* t_starting = nullptr;

int api_add_panel(const char* title, NxModPanelFn fn, void* user) {
    // ObeliskChamber's version 4 has open_list(Ctx* c, item, list) in this slot, and a mod built for it calls it with its game
    // thread's Ctx, which arrives here as the title. Refused, so the mod sees that no screen opened: taken as a panel, the menu item
    // (a guest address) would be called as the panel's function (fefw-recomp 55adca2).
    if (title && static_cast<const void*>(title) == static_cast<const void*>(kernel::current_ctx())) {
        NXLOG_W(kTag, "a code mod called open_list (ObeliskChamber's list screen), which this runtime does not have");
        return 0;
    }
    if (!title || !*title || !fn) return 0;
    // added from nxmod_early / nxmod_init: kept back until it returns 0, so the overlay never calls into a mod that is still starting
    // or declined
    const Mod* owner = t_starting;
    bool started = false;
    bool rejected = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (st().shut_down) rejected = true;
        else {
            st().panels.push_back({title, fn, user, owner, owner == nullptr, 0});
            started = st().started;
        }
    }
    if (rejected) {
        NXLOG_W(kTag, "add_panel(%s): refused, mods have shut down", title);
        return 0;
    }
    if (started) request_report_update("started");   // coalesced: a mod adding panels in a loop does not rewrite the report each time
    return 1;
}
int api_panel_visible() { return g_panel_visible.load(std::memory_order_relaxed) ? 1 : 0; }

void* api_alloc(uint64_t size) { return std::calloc(1, static_cast<size_t>(size ? size : 1)); }
void api_free(void* p) { std::free(p); }

// What NxModFile::replace writes to: the public part first, so the mod's pointer is this object's.
struct FileCall {
    NxModFile pub;
    std::vector<uint8_t> next;
    bool replaced = false;
};
void file_replace(const NxModFile* file, const void* data, uint64_t size) {
    if (!file || (size && !data)) return;
    FileCall* call = reinterpret_cast<FileCall*>(const_cast<NxModFile*>(file));
    const uint8_t* b = static_cast<const uint8_t*>(data);
    std::vector<uint8_t> copy(b, b + size);   // data may point into the file's current content or into an earlier replace
    call->next = std::move(copy);
    call->replaced = true;
}

// Takes back what a declining mod registered: its hooks, frame callbacks, functions and file edits.
void withdraw(Mod* m) {
    ::nxrt::services::modext::withdraw(&m->api);
    ::nxrt::modnotice::release_owner(m->name);
    for (uint32_t id : m->hooks) hook_remove(id);
    m->hooks.clear();
    std::lock_guard<std::mutex> lk(st().mu);
    std::erase_if(st().frame, [m](const FrameFn& f) { return f.owner == m; });
    std::erase_if(st().editors, [m](const Editor& e) { return e.owner == m; });
    std::erase_if(st().panels, [m](const Panel& p) { return p.owner == m; });
    for (auto& [name, f] : st().fns)   // the thunks stay (the game may hold their addresses): they answer 0 from now on
        if (f.owner == m) f.fn = nullptr;
}

// nxmod_init of every runnable mod in dependency order: at the first frame boundary, once the game's modules are mapped and relocated
void start_all() {
    std::vector<Mod*> mods;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        mods = st().init_order.empty() ? st().mods : st().init_order;
    }
    uint32_t started_count = 0;
    for (Mod* m : mods) {
        if (m->declined) continue;
        std::string why;
        if (!::nxrt::services::modext::deps_ready(&m->api, &why)) {
            m->declined = true;
            m->decline_reason = why;
            ::nxrt::services::modext::mark_declined(&m->api, why);
            withdraw(m);
            NXLOG_W(kTag, "%s: declined (dependencies not started): %s", m->name.c_str(), why.c_str());
            diag_note_event("mods", (m->name + ": declined: " + why).c_str());
            continue;
        }
        st().in_init = m;
        t_starting = m;
        int rc = -2;
        std::string thrown;
        try {
            rc = m->init(&m->api, m->dir.c_str());
        } catch (const std::exception& e) {
            thrown = exception_text(e);
        } catch (...) {
            thrown = "unknown C++ exception";
        }
        m->init_rc = rc;
        t_starting = nullptr;
        st().in_init = nullptr;
        ::nxrt::services::modext::mark_started(&m->api, rc);
        if (!thrown.empty()) {
            m->declined = true;
            m->decline_reason = "nxmod_init threw: " + thrown;
            ::nxrt::services::modext::mark_declined(&m->api, m->decline_reason);
            withdraw(m);   // remove partial hooks, panels, edits and callbacks
            NXLOG_E(kTag, "%s: nxmod_init threw (%s); its registrations are removed", m->name.c_str(), thrown.c_str());
            diag_note_event("mods", (m->name + ": nxmod_init threw: " + thrown).c_str());
            continue;
        }
        if (rc != 0) {
            m->declined = true;
            m->decline_reason = "nxmod_init returned " + std::to_string(rc);
            withdraw(m);
            NXLOG_W(kTag, "%s: declined to start (nxmod_init returned %d); its hooks are removed", m->name.c_str(), rc);
            diag_note_event("mods", (m->name + ": declined at nxmod_init").c_str());
            continue;   // the DLL stays loaded: it may still own memory the runtime saw
        }
        ++started_count;
        {
            std::lock_guard<std::mutex> lk(st().mu);
            for (Panel& p : st().panels)
                if (p.owner == m) p.live = true;
        }
        NXLOG_I(kTag, "%s: code mod started (%zu hooks)", m->name.c_str(), m->hooks.size());
        diag_note_event("mods", (m->name + ": started").c_str());
    }
    write_mods_report("started");
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().ready_emitted = true;
    }
    ::nxrt::services::modext::emit_game_ready(started_count);
}

// the game's frame boundary (GamePlay::frame_update, also play mode's own hook): never "handled", the game's function runs as usual
int frame_hook(::Ctx* c, uint64_t, void*) {
    if (!st().started) {
        st().started = true;
        start_all();
    }
    std::vector<FrameFn> fns;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        fns = st().frame;
    }
    for (const FrameFn& f : fns) {
        if (!f.fn) continue;
        std::string thrown;
        try {
            f.fn(c, f.user);
        } catch (const std::exception& e) {
            thrown = exception_text(e);
        } catch (...) {
            thrown = "unknown C++ exception";
        }
        if (thrown.empty()) continue;
        int failures = 0;
        bool disabled = false;
        {
            std::lock_guard<std::mutex> lk(st().mu);
            for (FrameFn& live : st().frame) {
                if (live.fn == f.fn && live.user == f.user && live.owner == f.owner) {
                    failures = ++live.failures;
                    if (failures >= kMaxCallbackFailures) {
                        live.fn = nullptr;
                        disabled = true;
                    }
                    break;
                }
            }
        }
        note_callback_failure(f.owner ? f.owner->name.c_str() : "runtime", const_cast<Mod*>(f.owner), "on_frame", thrown);
        if (disabled) NXLOG_W(kTag, "%s: frame callback disabled after %d exceptions", f.owner ? f.owner->name.c_str() : "runtime", failures);
    }
    flush_mods_report(false);
    return 0;
}

std::string u8(const std::filesystem::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

bool has_extension(const std::filesystem::path& p, const char* want) {
    std::string ext = u8(p.extension());
    std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return ext == want;
}

#ifdef _WIN32
std::wstring widen(const std::string& s) {
    if (s.empty()) return {};
    const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    if (n <= 0) return {};
    std::wstring w(static_cast<size_t>(n), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), w.data(), n);
    return w;
}

std::string narrow(const wchar_t* w, int n) {
    if (!w || n <= 0) return {};
    const int len = WideCharToMultiByte(CP_UTF8, 0, w, n, nullptr, 0, nullptr, nullptr);
    if (len <= 0) return {};
    std::string s(static_cast<size_t>(len), '\0');
    WideCharToMultiByte(CP_UTF8, 0, w, n, s.data(), len, nullptr, nullptr);
    return s;
}

// The system message of a Win32 error code, on one line, with %1 replaced by the file name. Empty when Windows has no message.
std::string win_error_text(unsigned long code, const std::string& file) {
    wchar_t* buf = nullptr;
    const DWORD n = FormatMessageW(FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                                   nullptr, static_cast<DWORD>(code), 0, reinterpret_cast<LPWSTR>(&buf), 0, nullptr);
    if (!n || !buf) return {};
    std::string text = narrow(buf, static_cast<int>(n));
    LocalFree(buf);
    if (const size_t p = text.find("%1"); p != std::string::npos) text.replace(p, 2, file);
    while (!text.empty() && (text.back() == '\n' || text.back() == '\r' || text.back() == ' ' || text.back() == '\t')) text.pop_back();
    if (!text.empty() && text.back() == '.') text.pop_back();
    return text;
}

// ---- why LoadLibraryExW refused a code-mod DLL ------------------------------------------------------------------------------------
// Windows error 126 (module not found) and 127 (procedure not found) do not say which DLL or symbol is missing. Read the DLL's own
// PE import table and name them: a mod that imports weavecore.dll on a single-executable build fails with 126, and the log and report
// should say so. Modules are mapped with DONT_RESOLVE_DLL_REFERENCES (no DllMain, no import resolution), so the check has no side effects.
struct PeImport {
    std::string dll;
    std::vector<std::string> symbols;   // named imports only; ordinals carry no name
};

uint16_t rd16(const std::vector<uint8_t>& b, size_t o) {
    return o + 2 <= b.size() ? static_cast<uint16_t>(b[o] | (static_cast<uint16_t>(b[o + 1]) << 8)) : 0;
}
uint32_t rd32(const std::vector<uint8_t>& b, size_t o) {
    return o + 4 <= b.size() ? static_cast<uint32_t>(b[o]) | (static_cast<uint32_t>(b[o + 1]) << 8) |
                                   (static_cast<uint32_t>(b[o + 2]) << 16) | (static_cast<uint32_t>(b[o + 3]) << 24)
                             : 0;
}

bool read_pe_imports(const std::filesystem::path& file, std::vector<PeImport>& out) {
    out.clear();
    std::ifstream f(file, std::ios::binary | std::ios::ate);
    if (!f) return false;
    const std::streamoff size = f.tellg();
    if (size < 0x40 || size > (256 << 20)) return false;
    std::vector<uint8_t> b(static_cast<size_t>(size));
    f.seekg(0);
    f.read(reinterpret_cast<char*>(b.data()), size);
    if (static_cast<std::streamoff>(f.gcount()) != size) return false;
    if (b[0] != 'M' || b[1] != 'Z') return false;
    const size_t pe = rd32(b, 0x3c);
    if (pe + 24 > b.size() || std::memcmp(b.data() + pe, "PE\0\0", 4) != 0) return false;
    const size_t nsec = rd16(b, pe + 6);
    const size_t optsz = rd16(b, pe + 20);
    const size_t opt = pe + 24;
    if (nsec == 0 || nsec > 256 || opt + optsz > b.size() || optsz < 2) return false;
    const uint16_t magic = rd16(b, opt);
    size_t dirs = 0, thunk = 0;
    if (magic == 0x10b) {
        dirs = 96;
        thunk = 4;
    } else if (magic == 0x20b) {
        dirs = 112;
        thunk = 8;
    } else {
        return false;
    }
    if (optsz < dirs + 8) return false;
    const uint32_t import_rva = rd32(b, opt + dirs + 8);
    if (!import_rva) return false;
    const size_t sec = opt + optsz;
    if (sec + nsec * 40 > b.size()) return false;
    const auto rva_to_off = [&](uint32_t rva, size_t span, size_t* off) -> bool {
        for (size_t i = 0; i < nsec; ++i) {
            const size_t s = sec + i * 40;
            const uint32_t vsize = rd32(b, s + 8), va = rd32(b, s + 12), rsize = rd32(b, s + 16), raw = rd32(b, s + 20);
            const uint32_t mapped = std::max(vsize, rsize);
            if (rva < va || rva - va >= mapped) continue;
            const uint64_t delta = rva - va;
            if (delta + span > rsize) return false;
            const uint64_t at = raw + delta;
            if (at + span > b.size()) return false;
            *off = static_cast<size_t>(at);
            return true;
        }
        return false;
    };
    const auto cstr = [&](size_t off, size_t limit) {
        std::string s;
        for (size_t i = off; i < b.size() && s.size() < limit && b[i]; ++i) s.push_back(static_cast<char>(b[i]));
        return s;
    };
    size_t desc = 0;
    if (!rva_to_off(import_rva, 20, &desc)) return false;
    for (size_t i = 0; i < 512; ++i, desc += 20) {
        if (desc + 20 > b.size()) break;
        const uint32_t name_rva = rd32(b, desc + 12);
        if (!name_rva) break;
        const uint32_t oft = rd32(b, desc), ft = rd32(b, desc + 16);
        PeImport imp;
        size_t noff = 0;
        if (rva_to_off(name_rva, 1, &noff)) imp.dll = cstr(noff, 256);
        if (imp.dll.empty()) continue;
        const uint32_t lookup = oft ? oft : ft;
        size_t toff = 0;
        if (lookup && rva_to_off(lookup, thunk, &toff)) {
            for (size_t k = 0; k < 4096; ++k, toff += thunk) {
                if (toff + thunk > b.size()) break;
                const uint64_t val = thunk == 8 ? static_cast<uint64_t>(rd32(b, toff)) | (static_cast<uint64_t>(rd32(b, toff + 4)) << 32)
                                                : rd32(b, toff);
                if (!val) break;
                const bool by_ordinal = thunk == 8 ? (val >> 63) != 0 : (val >> 31) != 0;
                if (by_ordinal) continue;
                size_t soff = 0;
                if (rva_to_off(static_cast<uint32_t>(val), 2, &soff)) {
                    const std::string sym = cstr(soff + 2, 256);
                    if (!sym.empty()) imp.symbols.push_back(sym);
                }
            }
        }
        out.push_back(std::move(imp));
    }
    return !out.empty();
}

// Maps a DLL without running DllMain or resolving its imports; null when Windows cannot find or map it.
HMODULE open_for_check(const std::string& name, const std::filesystem::path& loader_dir, bool* temporary) {
    *temporary = false;
    const std::wstring wn = widen(name);
    if (wn.empty()) return nullptr;
    if (HMODULE loaded = GetModuleHandleW(wn.c_str())) return loaded;
    HMODULE h = nullptr;
    std::error_code ec;
    const std::filesystem::path beside = loader_dir / std::filesystem::u8path(name);
    if (std::filesystem::is_regular_file(beside, ec)) h = LoadLibraryExW(beside.wstring().c_str(), nullptr, DONT_RESOLVE_DLL_REFERENCES);
    if (!h) h = LoadLibraryExW(wn.c_str(), nullptr, DONT_RESOLVE_DLL_REFERENCES | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if (!h) h = LoadLibraryExW(wn.c_str(), nullptr, DONT_RESOLVE_DLL_REFERENCES);
    if (h) *temporary = true;
    return h;
}

void scan_missing_dlls(const std::filesystem::path& file, const std::filesystem::path& loader_dir, int depth,
                       std::set<std::string>& checked, std::vector<std::string>& missing) {
    if (depth > 2) return;
    std::vector<PeImport> imports;
    if (!read_pe_imports(file, imports)) return;
    for (const PeImport& imp : imports) {
        if (!checked.insert(upper(imp.dll)).second) continue;
        bool temporary = false;
        HMODULE hm = open_for_check(imp.dll, loader_dir, &temporary);
        if (!hm) {
            missing.push_back(imp.dll);
            continue;
        }
        if (depth < 2) {
            wchar_t buf[32768];
            const DWORD n = GetModuleFileNameW(hm, buf, 32768);
            if (n && n < 32768) scan_missing_dlls(std::filesystem::path(std::wstring(buf, n)), loader_dir, depth + 1, checked, missing);
        }
        if (temporary) FreeLibrary(hm);
    }
}

void scan_missing_symbols(const std::filesystem::path& file, const std::filesystem::path& loader_dir, std::vector<std::string>& missing) {
    std::vector<PeImport> imports;
    if (!read_pe_imports(file, imports)) return;
    for (const PeImport& imp : imports) {
        bool temporary = false;
        HMODULE hm = open_for_check(imp.dll, loader_dir, &temporary);
        if (hm) {
            for (const std::string& sym : imp.symbols)
                if (!GetProcAddress(hm, sym.c_str())) missing.push_back("'" + sym + "' from '" + imp.dll + "'");
        }
        if (temporary) FreeLibrary(hm);
    }
}

std::string join_names(const std::vector<std::string>& names, size_t max) {
    std::string out;
    for (size_t i = 0; i < names.size() && i < max; ++i) {
        if (i) out += ", ";
        out += names[i];
    }
    if (names.size() > max) out += " (+ " + std::to_string(names.size() - max) + " more)";
    return out;
}

// What load_one records when LoadLibraryExW fails: the error code, its system message, and the missing imported DLL or symbol the
// import table names when the error is 126 or 127.
std::string describe_windows_load_failure(const std::filesystem::path& path, unsigned long code) {
    std::string text = "Windows error " + std::to_string(code);
    const std::string msg = win_error_text(code, u8(path.filename()));
    if (!msg.empty()) text += " (" + msg + ")";
    const std::filesystem::path loader_dir = path.parent_path();
    if (code == 126) {
        std::vector<std::string> missing;
        std::set<std::string> checked;
        checked.insert(upper(u8(path.filename())));
        scan_missing_dlls(path, loader_dir, 0, checked, missing);
        if (!missing.empty())
            text += ": missing imported DLL " + join_names(missing, 3);
        else
            text += ": an imported DLL or one of its dependencies is missing";
    } else if (code == 127) {
        std::vector<std::string> missing;
        scan_missing_symbols(path, loader_dir, missing);
        if (!missing.empty())
            text += ": missing imported symbol " + join_names(missing, 3);
        else
            text += ": an imported symbol is missing";
    }
    return text;
}
#endif

void load_one(const std::string& mod, const std::filesystem::path& mod_dir, const std::filesystem::path& file, uint64_t base) {
    const std::string name = mod + "/" + u8(file.filename());
#ifndef _WIN32
    if (has_extension(file, ".dll")) {
        NXLOG_W(kTag, "%s: Windows code-mod DLLs cannot be loaded by the native Linux runtime; install a Linux .so build", name.c_str());
        diag_note_event("mods", (name + ": Windows DLL unsupported on Linux").c_str());
        {
            std::lock_guard<std::mutex> lk(st().mu);
            st().failures.emplace_back(name, "Windows DLLs cannot be loaded by the native Linux runtime; use a Linux .so build");
        }
        return;
    }
#endif
    // A full path is required: [fs] mods may be relative, and dlopen/LoadLibraryExW search rules differ for a bare name.
    std::error_code ec;
    const std::filesystem::path full = std::filesystem::absolute(file, ec);
    const std::filesystem::path load_path = ec ? file : full;
    HMODULE dll = nullptr;
    std::string load_error;
#ifdef _WIN32
    dll = LoadLibraryExW(load_path.wstring().c_str(), nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if (!dll) load_error = describe_windows_load_failure(load_path, static_cast<unsigned long>(GetLastError()));
#else
    dll = platform::library_open(u8(load_path).c_str());
    if (!dll) {
        const char* err = dlerror();
        load_error = err && *err ? err : "dlopen failed";
    }
#endif
    if (!dll) {
        NXLOG_E(kTag, "%s: cannot be loaded (%s)", name.c_str(), load_error.c_str());
        diag_note_event("mods", (name + ": load failed").c_str());
        {
            std::lock_guard<std::mutex> lk(st().mu);
            st().failures.emplace_back(name, load_error);
        }
        return;
    }
    const auto init = reinterpret_cast<NxModInitFn>(platform::library_symbol(dll, "nxmod_init"));
    if (!init) {
        NXLOG_W(kTag, "%s: no nxmod_init export, not a code mod: unloaded", name.c_str());
        diag_note_event("mods", (name + ": no nxmod_init export").c_str());
        {
            std::lock_guard<std::mutex> lk(st().mu);
            st().failures.emplace_back(name, "no nxmod_init export");
        }
        platform::library_close(dll);
        return;
    }
    Mod* m = new Mod;
    m->name = name;
    m->dll = dll;
    make_mod_api(&m->api, base);
    ::nxrt::services::modext::bind_owner(&m->api, name, u8(mod_dir));
    m->init = init;
    m->shutdown = reinterpret_cast<NxModShutdownFn>(platform::library_symbol(dll, "nxmod_shutdown"));
    m->dir = u8(mod_dir);
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().mods.push_back(m);
    }
    NXLOG_I(kTag, "%s: loaded, starts at the first frame", name.c_str());
    diag_note_event("mods", (name + ": loaded").c_str());
    // nxmod_early (optional): before the game's file system is set up, so the mod can register file edits
    if (const auto early = reinterpret_cast<NxModEarlyFn>(platform::library_symbol(dll, "nxmod_early"))) {
        st().in_init = m;
        t_starting = m;
        int rc = -2;
        std::string thrown;
        try {
            rc = early(&m->api, m->dir.c_str());
        } catch (const std::exception& e) {
            thrown = exception_text(e);
        } catch (...) {
            thrown = "unknown C++ exception";
        }
        m->early_rc = rc;
        t_starting = nullptr;
        st().in_init = nullptr;
        ::nxrt::services::modext::mark_early(&m->api, rc);
        if (rc != 0) {
            m->declined = true;
            m->declined_before_start = true;
            m->decline_reason = thrown.empty() ? "nxmod_early returned " + std::to_string(rc)
                                                : "nxmod_early threw: " + thrown;
            if (!thrown.empty()) ::nxrt::services::modext::mark_declined(&m->api, m->decline_reason);
            withdraw(m);   // remove edits/hooks/panels registered before the exception
            if (!thrown.empty()) {
                NXLOG_E(kTag, "%s: nxmod_early threw (%s): not started", name.c_str(), thrown.c_str());
                diag_note_event("mods", (name + ": nxmod_early threw: " + thrown).c_str());
            } else {
                NXLOG_W(kTag, "%s: declined at load (nxmod_early returned %d): not started", name.c_str(), rc);
                diag_note_event("mods", (name + ": declined at nxmod_early").c_str());
            }
        }
    }
}

}  // namespace

void make_mod_api(::NxModApi* out, uint64_t base) {
    if (!out) return;
    ::NxModApi api{};
    api.version = NXMOD_API_VERSION;
    api.size = sizeof(::NxModApi);
    // External code mods compiled against NxModApi compare `game_id` with the
    // published token "fefw" (docs/MOD_COMPATIBILITY.md). Keep that compatibility
    // value at the external API boundary; internal identity is game::info().id.
    api.game_id = "fefw";
    api.main_base = base;
    api.log = &api_log;
    api.hook_inline = &api_hook_inline;
    api.hook_mid = &api_hook_mid;
    api.hook_entry = &api_hook_entry;
    api.hook_remove = &api_hook_remove;
    api.call_guest = &api_call_guest;
    api.is_mapped = &api_is_mapped;
    api.on_frame = &api_on_frame;
    api.is_function = &api_is_function;
    api.make_function = &api_make_function;
    api.make_writable = &api_make_writable;
    api.edit_file = &api_edit_file;
    api.mod_count = &api_mod_count;
    api.mod_folder = &api_mod_folder;
    api.read_file = &api_read_file;
    api.write_file = &api_write_file;
    api.zstd_decompress = &api_zstd_decompress;
    api.zstd_compress = &api_zstd_compress;
    api.alloc = &api_alloc;
    api.free_mem = &api_free;
    api.add_panel = &api_add_panel;
    api.panel_visible = &api_panel_visible;
    api.get_interface = &::nxrt::nxmod::get_interface;
    api.notice = &api_notice;
    // Build the registry now rather than on the first get_interface: the line it logs then is how a run says which
    // optional interfaces this build serves (nxp.input, nxp.capture, nxp.render, nxp.notice, nxp.graphics), and a mod that never asks would
    // otherwise leave that question answered by the binary's strings alone.
    (void)::nxrt::nxmod::interfaces();
    *out = api;
}

bool site_list_known() { return lifted_sites().known; }

bool site_in_build(uint64_t main_base, const char* kind, uint64_t addr) {
    if (!addr || !main_base || addr < main_base || addr >= main_base + 0x400000000ull) return true;
    const SiteList& l = lifted_sites();
    if (!l.known) return true;
    return l.sites.count({kind, addr}) != 0;
}

int sites_missing(const std::string& mod_dir) {
    namespace stdfs = std::filesystem;
    const SiteList& l = lifted_sites();
    if (!l.known || mod_dir.empty()) return -1;
    std::error_code ec;
    int missing = 0;
    for (const stdfs::directory_entry& e : stdfs::directory_iterator(stdfs::u8path(mod_dir) / "exefs", ec)) {
        if (!e.is_regular_file(ec) || !has_extension(e.path(), ".sites")) continue;
        SiteList want;
        if (!read_site_list(e.path(), &want) || want.bid.empty() || !same_build(want.bid, l.bid)) continue;
        for (const auto& s : want.sites) missing += l.sites.count(s) == 0;
    }
    return missing;
}

std::string notice() {
    std::lock_guard<std::mutex> lk(st().mu);
    std::string out;
    for (const std::string& n : st().notices) out += (out.empty() ? "" : "\n") + n;
    return out;
}

// The test seam for the notice path (services_api.h): a synthetic mod in the state nxmod_init leaves behind, so api_hook_*
// reports exactly as it does for a real mod, and the notices become readable one entry at a time.
void with_init_mod_for_tests(const char* name, const std::function<void()>& fn) {
    Mod mod;
    mod.name = name ? name : "";
    struct Restore {
        Mod* prev;
        ~Restore() { st().in_init = prev; }
    } restore{st().in_init};
    st().in_init = &mod;
    if (fn) fn();
}

std::vector<std::string> notices_for_tests() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().notices;
}

void clear_notices_for_tests() {
    std::lock_guard<std::mutex> lk(st().mu);
    st().notices.clear();
}

void set_lifted_sites_for_tests(const char* sites_path) {
    g_test_sites = SiteList{};
    if (sites_path) read_site_list(std::filesystem::u8path(sites_path), &g_test_sites);
    g_test_sites_on = sites_path != nullptr;
}

void reset_loader_for_tests() {
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().loaded = false;
        st().started = false;
        st().shut_down = false;
        st().in_init = nullptr;
        st().mods.clear();
        st().frame.clear();
        st().editors.clear();
        st().panels.clear();
        st().folders.clear();
        st().folders_known = false;
        st().edits_closed = false;
        st().frame_hook = 0;
        st().init_order.clear();
        st().ready_emitted = false;
        st().failures.clear();
        st().rejections.clear();
        st().report_phase.clear();
        st().report_dirty = false;
        st().last_report_write = {};
    }
    ::nxrt::services::modext::reset_for_tests();
}

void set_codec(const ModCodec& c) { st().codec = c; }

bool file_edits_close() {
    std::lock_guard<std::mutex> lk(st().mu);
    st().edits_closed = true;
    return !st().editors.empty();
}

bool editor_matches(const Editor& e, const std::string& key) { return e.match ? e.match(key) : e.key == key; }

bool code_mod_inactive(const std::string& mod_name, std::string* why) {
    if (mod_name.empty()) return false;
    const std::string prefix = mod_name + "/";
    std::lock_guard<std::mutex> lk(st().mu);
    for (const auto& [name, error] : st().failures) {
        if (name.compare(0, prefix.size(), prefix) != 0) continue;
        if (why) *why = error.empty() ? "load failed" : error;
        return true;
    }
    for (const Rejection& rj : st().rejections) {
        if (rj.folder != mod_name) continue;
        if (why) {
            *why = "rejected by compatibility check";
            for (size_t i = 0; i < rj.reasons.size(); ++i) *why += (i == 0 ? ": " : "; ") + rj.reasons[i];
        }
        return true;
    }
    for (const Mod* m : st().mods) {
        if (!m || !m->declined || m->name.compare(0, prefix.size(), prefix) != 0) continue;
        if (why) *why = m->decline_reason.empty() ? "declined at load" : m->decline_reason;
        return true;
    }
    return false;
}

bool file_edit_wanted(const std::string& image_path) {
    const std::string key = edit_key(image_path.c_str());
    std::lock_guard<std::mutex> lk(st().mu);
    st().edits_closed = true;
    return std::any_of(st().editors.begin(), st().editors.end(), [&](const Editor& e) { return e.fn && editor_matches(e, key); });
}

bool add_runtime_edit(const char* owner, bool (*match)(const std::string& key), void (*fn)(const NxModFile* file, void* user), void* user) {
    if (!match || !fn) return false;
    std::lock_guard<std::mutex> lk(st().mu);
    if (st().edits_closed) {
        NXLOG_W(kTag, "%s: file edit registered too late, the game's file system is already set up", owner ? owner : "?");
        return false;
    }
    Editor e;
    e.fn = fn;
    e.user = user;
    e.owner = nullptr;
    e.match = match;
    e.owner_name = owner ? owner : "runtime";
    // runtime edits first: a code mod's edit of the same file sees the result
    const auto it = std::find_if(st().editors.begin(), st().editors.end(), [](const Editor& x) { return !x.match; });
    st().editors.insert(it, std::move(e));
    return true;
}

bool file_edit_run(const std::string& image_path, std::vector<uint8_t>& data) {
    const std::string key = edit_key(image_path.c_str());
    std::vector<Editor> run;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().edits_closed = true;
        for (const Editor& e : st().editors)
            if (e.fn && editor_matches(e, key)) run.push_back(e);
    }
    bool changed = false;
    for (const Editor& e : run) {   // each editor sees what the one before it left
        const std::string owner_name = e.owner ? e.owner->name : (!e.owner_name.empty() ? e.owner_name : std::string("?"));
        FileCall call;
        call.pub.path = e.match ? image_path.c_str() : e.path.c_str();
        call.pub.data = data.data();
        call.pub.size = data.size();
        call.pub.replace = &file_replace;
        std::string thrown;
        try {
            e.fn(&call.pub, e.user);
        } catch (const std::exception& ex) {
            thrown = exception_text(ex);
        } catch (...) {
            thrown = "unknown C++ exception";
        }
        if (!thrown.empty()) {
            int failures = 0;
            bool disabled = false;
            {
                std::lock_guard<std::mutex> lk(st().mu);
                for (Editor& live : st().editors) {
                    if (live.fn == e.fn && live.user == e.user && live.owner == e.owner && live.path == e.path && live.match == e.match) {
                        failures = ++live.failures;
                        if (failures >= kMaxCallbackFailures) {
                            live.fn = nullptr;
                            disabled = true;
                        }
                        break;
                    }
                }
            }
            note_callback_failure(owner_name.c_str(), const_cast<Mod*>(e.owner), "edit_file", thrown);
            if (disabled) NXLOG_W(kTag, "%s: file edit callback disabled after %d exceptions", owner_name.c_str(), failures);
            continue;   // this editor changed nothing; later editors still run on the unchanged bytes
        }
        if (!call.replaced) continue;
        NXLOG_I(kTag, "%s: %s edited (%zu -> %zu bytes)", owner_name.c_str(), image_path.c_str(), data.size(), call.next.size());
        data = std::move(call.next);
        changed = true;
    }
    return changed;
}

void load_dll_mods(uint64_t base, uint64_t frame_update) {
    if (st().loaded) return;
    hook_set_failure_handler(&note_hook_failure);
    st().loaded = true;
    st().shut_down = false;
    st().main_base = base;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().rejections.clear();
        st().report_dirty = false;
        st().last_report_write = {};
    }
    // Manifest evaluation happens before any code library is loaded: only eligible mods reach the loader.
    const std::vector<InstalledMod> all = all_mods();
    const std::filesystem::path root_dir = std::filesystem::u8path(mods_dir());
    std::unordered_map<std::string, mod_info::InstalledManifest> manifest_cache;
    auto manifest_of = [&](const std::string& folder) -> const mod_info::InstalledManifest& {
        const auto it = manifest_cache.find(folder);
        if (it != manifest_cache.end()) return it->second;
        return manifest_cache.emplace(folder, mod_info::installed_manifest(u8(root_dir / std::filesystem::u8path(folder)))).first->second;
    };
    const mod_info::ManifestLookupFn manifest_lookup = [&](const std::string& folder) -> const mod_info::InstalledManifest& {
        return manifest_of(folder);
    };
    const game_identity::Identity& game_id = game_identity::current();
    const std::map<std::string, mod_info::ManifestEvaluation> manifest_evals =
        mod_info::evaluate_all_manifests(all, manifest_lookup, NXMOD_API_VERSION, &game_id);
    auto rejection_of = [&](const std::string& folder) -> const mod_info::ManifestEvaluation* {
        const auto it = manifest_evals.find(folder);
        return it == manifest_evals.end() ? nullptr : &it->second;
    };
    NXLOG_I(kTag, "game build: %s", game_identity::describe(game_id).c_str());
    namespace stdfs = std::filesystem;
    // Compatibility enforcement covers every enabled mod, not only code mods: a rejected data-only mod leaves its RomFS
    // overlay out as well (code_mod_inactive() reports it), and a rejected code mod's library is never loaded below.
    for (const RomfsMod& mod : installed_mods()) {
        const std::string folder = mod.folder.empty() ? mod.name : mod.folder;
        const mod_info::ManifestEvaluation* ev = rejection_of(folder);
        if (!ev || ev->eligible()) continue;
        const mod_info::InstalledManifest mf = mod_info::installed_manifest(u8(root_dir / stdfs::u8path(folder)));
        bool first = false;
        {
            std::lock_guard<std::mutex> lk(st().mu);
            const bool seen = std::any_of(st().rejections.begin(), st().rejections.end(),
                                          [&](const Rejection& r) { return r.folder == folder; });
            if (!seen) {
                st().rejections.push_back({folder, mf.id, mf.version, ev->errors});
                first = true;
            }
        }
        if (first) {
            std::string joined;
            for (size_t i = 0; i < ev->errors.size(); ++i) joined += (i == 0 ? "" : "; ") + ev->errors[i];
            const bool is_code = !mod.exefs.empty() || !mod.lib.empty();
            NXLOG_W(kTag, "%s: rejected by compatibility check (%s)%s", folder.c_str(), joined.c_str(),
                    is_code ? "; its code library is not loaded" : "; its RomFS overlay is left out");
            diag_note_event("mods", (folder + ": rejected by compatibility check").c_str());
        }
    }
    // a mod whose hook sites this build was not lifted with: say so on screen as well as in the log, since its hooks would never run
    for (const RomfsMod& mod : installed_mods()) {
        if (mod.exefs.empty()) continue;
        const std::string folder = mod.folder.empty() ? mod.name : mod.folder;
        if (const mod_info::ManifestEvaluation* ev = rejection_of(folder); ev && !ev->eligible()) continue;
        const int missing = sites_missing(u8(std::filesystem::u8path(mod.exefs).parent_path()));
        if (missing <= 0) continue;
        NXLOG_W(kTag, "%s: %d of its hook sites (exefs/*.sites) are not in this build: its hooks will not run. Build the game "
                       "again in the launcher (EmblemWeave: Rebuild).",
                mod.name.c_str(), missing);
        std::lock_guard<std::mutex> lk(st().mu);
        st().notices.push_back(mod.name + ": rebuild the game (its hook sites are not in this build)");
    }
    if (!config_get_bool("fs", "dll_mods", true)) {
        NXLOG_I(kTag, "code mods are off ([fs] dll_mods = false)");
        write_mods_report("loaded");
        return;
    }
    for (const RomfsMod& mod : installed_mods()) {
        if (mod.exefs.empty() && mod.lib.empty()) continue;
        const std::string folder = mod.folder.empty() ? mod.name : mod.folder;
        if (const mod_info::ManifestEvaluation* ev = rejection_of(folder); ev && !ev->eligible()) continue;
        std::error_code ec;
        std::vector<stdfs::path> libs;
#ifndef _WIN32
        std::vector<stdfs::path> dlls;   // Windows artifacts in a multi-platform package: ignored when a Linux .so exists
#endif
        auto scan = [&](const std::string& dir) {
            if (dir.empty()) return;
            for (const stdfs::directory_entry& e : stdfs::directory_iterator(stdfs::u8path(dir), ec)) {
                if (!e.is_regular_file(ec)) continue;
#ifdef _WIN32
                if (has_extension(e.path(), ".dll")) libs.push_back(e.path());
#else
                if (has_extension(e.path(), ".so")) libs.push_back(e.path());
                else if (has_extension(e.path(), ".dll")) dlls.push_back(e.path());
#endif
            }
        };
        scan(mod.exefs);
#ifndef _WIN32
        scan(mod.lib);
        if (libs.empty()) {
            libs = std::move(dlls);   // DLL-only package: report why it cannot load on Linux
        } else {
            for (const auto& dll : dlls) {
                NXLOG_I(kTag, "%s/%s: Windows DLL kept but not loaded; this package provides a Linux .so",
                        mod.name.c_str(), u8(dll.filename()).c_str());
                diag_note_event("mods", (mod.name + "/" + u8(dll.filename()) + ": Windows artifact not selected on Linux").c_str());
            }
        }
#endif
        std::sort(libs.begin(), libs.end());
        const stdfs::path mod_dir = stdfs::u8path(!mod.exefs.empty() ? mod.exefs : mod.lib).parent_path();
        for (const stdfs::path& p : libs) load_one(mod.name, mod_dir, p, base);
    }
    // Resolve declared identities and requirements before any mod starts. A failed requirement, identity clash or
    // dependency cycle declines only the affected mods; the mods that remain runnable start providers first.
    std::vector<Mod*> loaded_mods;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        loaded_mods = st().mods;
    }
    std::unordered_map<const NxModApi*, Mod*> by_api;
    for (Mod* m : loaded_mods) by_api.emplace(&m->api, m);
    const auto resolved = ::nxrt::services::modext::resolve_dependencies();
    for (const auto& [api, reason] : resolved.declined) {
        const auto it = by_api.find(api);
        if (it == by_api.end() || !it->second) continue;
        Mod* m = it->second;
        if (m->declined) continue;
        m->declined = true;
        m->declined_before_start = true;
        m->decline_reason = reason;
        withdraw(m);
        NXLOG_W(kTag, "%s: declined (%s): %s", m->name.c_str(), ::nxrt::services::modext::identity_for(api).c_str(),
                reason.c_str());
        diag_note_event("mods", (m->name + ": declined: " + reason).c_str());
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().init_order.clear();
        for (const NxModApi* api : resolved.order) {
            const auto it = by_api.find(api);
            if (it != by_api.end() && it->second) st().init_order.push_back(it->second);
        }
    }
    bool any = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        any = !st().mods.empty();
        if (any && frame_update) {
            st().frame_hook = hook_add_entry(base + frame_update, &frame_hook);
            hook_set_owner(st().frame_hook, "runtime:mods");
        }
    }
    if (any && !frame_update) NXLOG_W(kTag, "the game names no frame boundary: code mods are loaded but never started");
    write_mods_report("loaded");
}

void shutdown_dll_mods() {
    std::vector<Mod*> mods;
    uint32_t frame_hook = 0;
    bool ready_emitted = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (st().shut_down) return;
        st().shut_down = true;
        st().started = false;
        mods = st().init_order.empty() ? st().mods : st().init_order;
        frame_hook = st().frame_hook;
        st().frame_hook = 0;
        st().init_order.clear();
        ready_emitted = st().ready_emitted;
        st().ready_emitted = false;
    }
    if (frame_hook) hook_remove(frame_hook);
    if (ready_emitted) {
        uint32_t started = 0;
        for (Mod* m : mods)
            if (m && !m->declined && m->init_rc == 0) ++started;
        ::nxrt::services::modext::emit_game_shutdown(started);
    }
    // Reverse initialization order: a mod that depends on an earlier one tears down first. Declined mods are skipped, and so is a mod
    // whose nxmod_early or nxmod_init never succeeded (it was loaded but not started). The callback runs without any state
    // lock held so it may log, post notices or call free_mem safely.
    for (auto it = mods.rbegin(); it != mods.rend(); ++it) {
        Mod* m = *it;
        if (!m || m->declined) continue;
        const bool initialized = m->early_rc == 0 || m->init_rc == 0;
        if (!initialized) {
            m->shutdown_called = true;
            withdraw(m);
            continue;
        }
        if (m->shutdown && !m->shutdown_called) {
            m->shutdown_called = true;
            NXLOG_I(kTag, "%s: nxmod_shutdown", m->name.c_str());
            std::string thrown;
            try {
                m->shutdown();
            } catch (const std::exception& e) {
                thrown = exception_text(e);
            } catch (...) {
                thrown = "unknown C++ exception";
            }
            if (!thrown.empty()) {
                note_callback_failure(m->name.c_str(), m, "nxmod_shutdown", thrown);
                NXLOG_W(kTag, "%s: nxmod_shutdown threw; cleanup continues", m->name.c_str());
                diag_note_event("mods", (m->name + ": nxmod_shutdown threw: " + thrown).c_str());
            } else {
                NXLOG_I(kTag, "%s: stopped", m->name.c_str());
                diag_note_event("mods", (m->name + ": shut down").c_str());
            }
        } else {
            m->shutdown_called = true;
        }
        withdraw(m);   // remove this mod's hooks, frame callbacks, editors, panels and functions
    }
    flush_mods_report(true);
}

// ---- the Mods tab's panels (mod API version 4) ----
std::vector<PanelInfo> panels() {
    std::lock_guard<std::mutex> lk(st().mu);
    std::vector<PanelInfo> out;
    out.reserve(st().panels.size());
    for (const Panel& p : st().panels)
        if (p.live && p.fn) out.push_back({p.title, p.owner ? p.owner->name : std::string(), p.fn, p.user});
    return out;
}

bool invoke_panel(const PanelInfo& panel, const NxModUi* ui) {
    if (!panel.fn) return false;
    std::string thrown;
    try {
        panel.fn(ui, panel.user);
        return true;
    } catch (const std::exception& e) {
        thrown = exception_text(e);
    } catch (...) {
        thrown = "unknown C++ exception";
    }
    int failures = 0;
    bool disabled = false;
    Mod* owner = nullptr;
    std::string name = panel.mod.empty() ? "runtime" : panel.mod;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (Panel& p : st().panels) {
            if (p.fn == panel.fn && p.user == panel.user && p.title == panel.title &&
                (p.owner ? p.owner->name : std::string()) == panel.mod) {
                failures = ++p.failures;
                if (failures >= kMaxCallbackFailures) {
                    p.fn = nullptr;
                    p.live = false;
                    disabled = true;
                }
                owner = const_cast<Mod*>(p.owner);
                if (p.owner) name = p.owner->name;
                break;
            }
        }
    }
    note_callback_failure(name.c_str(), owner, "panel", thrown);
    if (disabled) NXLOG_W(kTag, "%s: panel '%s' disabled after %d exceptions", name.c_str(), panel.title.c_str(), failures);
    return false;
}

std::vector<ModRuntimeInfo> runtime_status(const std::string& folder) {
    struct Counts {
        int panels = 0;
        int edits = 0;
        int frames = 0;
    };
    std::vector<Mod*> mods;
    std::vector<std::pair<std::string, std::string>> failures;
    std::vector<Rejection> rejections;
    std::unordered_map<const Mod*, Counts> counts;
    std::unordered_map<const Mod*, int> cb_errors;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        mods = st().mods;
        failures = st().failures;
        rejections = st().rejections;
        for (const Panel& p : st().panels)
            if (p.owner && p.live && p.fn) ++counts[p.owner].panels;
        for (const Editor& e : st().editors)
            if (e.owner && e.fn) ++counts[e.owner].edits;
        for (const FrameFn& f : st().frame)
            if (f.owner && f.fn) ++counts[f.owner].frames;
        for (const Mod* m : mods) cb_errors[m] = m->callback_errors;
    }
    std::vector<ModRuntimeInfo> out;
    for (const Rejection& rj : rejections) {
        if (rj.folder != folder) continue;
        ModRuntimeInfo i;
        i.folder = rj.folder;
        i.status = "rejected";
        i.state = "rejected";
        for (size_t k = 0; k < rj.reasons.size(); ++k) i.reason += (k == 0 ? "" : "; ") + rj.reasons[k];
        out.push_back(std::move(i));
    }
    for (const auto& [name, error] : failures) {
        const std::string f = name.substr(0, name.rfind('/'));
        if (f != folder) continue;
        ModRuntimeInfo i;
        i.folder = f;
        i.dll = name;
        i.status = "failed";
        i.state = "failed";
        i.reason = error;
        out.push_back(std::move(i));
    }
    int order = 0;
    for (const Mod* m : mods) {
        ++order;
        const std::string f = m->name.substr(0, m->name.rfind('/'));
        if (f != folder) continue;
        ModReportRow row;
        row.folder = f;
        row.dll = m->name;
        row.early_rc = m->early_rc;
        row.init_rc = m->init_rc;
        row.declined = m->declined;
        row.declined_at_load = m->declined_before_start;
        row.inline_hooks = m->hooks_inline;
        row.mid_hooks = m->hooks_mid;
        row.entry_hooks = m->hooks_entry;
        row.hooks_missing = m->hooks_missing;
        const auto cit = counts.find(m);
        if (cit != counts.end()) {
            row.panels = cit->second.panels;
            row.edits = cit->second.edits;
            row.frames = cit->second.frames;
        }
        const auto bit = cb_errors.find(m);
        row.callback_errors = (bit == cb_errors.end() ? 0 : bit->second) + ::nxrt::services::modext::callback_errors_for(&m->api);
        ModRuntimeInfo i;
        i.folder = f;
        i.dll = m->name;
        i.status = row_status_text(row);
        i.state = row_state_text(row);
        i.reason = !m->decline_reason.empty() ? m->decline_reason : m->callback_error;
        i.load_order = order;
        i.early_rc = row.early_rc;
        i.init_rc = row.init_rc;
        i.inline_hooks = row.inline_hooks;
        i.mid_hooks = row.mid_hooks;
        i.entry_hooks = row.entry_hooks;
        i.hooks_missing = row.hooks_missing;
        i.panels = row.panels;
        i.edits = row.edits;
        i.frames = row.frames;
        i.callback_errors = row.callback_errors;
        out.push_back(std::move(i));
    }
    return out;
}

void set_panel_visible(bool visible) { g_panel_visible.store(visible, std::memory_order_relaxed); }

std::string mods_report_json(const ModReportMeta& meta, const std::vector<ModReportRow>& rows) {
    std::string out = "{\"phase\":" + json_text(meta.phase) + ",\"game\":" + json_text(meta.game) +
                      ",\"game_build\":" + json_text(meta.game_build) +
                      ",\"game_version\":" + json_text(meta.game_version) +
                      ",\"game_build_source\":" + json_text(meta.game_build_source) +
                      ",\"dll_mods\":" + (meta.dll_mods ? "true" : "false") +
                      ",\"sites_known\":" + (meta.sites_known ? "true" : "false") +
                      ",\"sites\":" + std::to_string(meta.sites) +
                      ",\"api_version\":" + std::to_string(meta.api_version) +
                      ",\"platform\":" + json_text(meta.platform) +
                      ",\"notices\":" + (meta.notices ? "true" : "false") + ",\"mods\":[";
    auto json_strings = [](const std::vector<std::string>& v) {
        std::string s = "[";
        for (size_t i = 0; i < v.size(); ++i) {
            if (i) s += ',';
            s += json_text(v[i]);
        }
        return s + "]";
    };
    for (size_t i = 0; i < rows.size(); ++i) {
        const ModReportRow& r = rows[i];
        if (i) out += ',';
        out += "{\"folder\":" + json_text(r.folder) + ",\"dll\":" + json_text(r.dll) + ",\"status\":\"" + row_status_text(r) +
               "\"" + (r.rejected ? ",\"rejected\":true" : "") + ",\"early\":" + (r.early_rc < 0 ? "null" : std::to_string(r.early_rc)) +
               ",\"init\":" + (r.init_rc < 0 ? "null" : std::to_string(r.init_rc)) +
               ",\"state\":\"" + row_state_text(r) +
               "\",\"hooks\":{\"inline\":" + std::to_string(r.inline_hooks) + ",\"midhook\":" + std::to_string(r.mid_hooks) +
               ",\"entryhook\":" + std::to_string(r.entry_hooks) + "},\"hooks_missing\":" + std::to_string(r.hooks_missing) +
               ",\"panels\":" + std::to_string(r.panels) + ",\"edits\":" + std::to_string(r.edits) +
               ",\"frames\":" + std::to_string(r.frames) +
               ",\"missing_sites\":" + std::to_string(r.missing_sites) +
               ",\"callback_errors\":" + std::to_string(r.callback_errors) +
               (r.load_order > 0 ? ",\"order\":" + std::to_string(r.load_order) : "") +
               (r.id.empty() ? "" : ",\"id\":" + json_text(r.id)) +
               (r.version.empty() ? "" : ",\"version\":" + json_text(r.version)) +
               (r.manifest_error.empty() ? "" : ",\"manifest_error\":" + json_text(r.manifest_error)) +
               (r.compatibility_errors.empty() ? "" : ",\"compatibility_errors\":" + json_strings(r.compatibility_errors)) +
               (r.compatibility_warnings.empty() ? "" : ",\"compatibility_warnings\":" + json_strings(r.compatibility_warnings)) +
               (r.decline_reason.empty() ? "" : ",\"declined_reason\":" + json_text(r.decline_reason)) +
               (r.error.empty() ? "" : ",\"error\":" + json_text(r.error)) + "}";
    }
    // After the code-mod rows, so a reader that scans the text for the first row of a folder still finds the code-mod row.
    out += "],\"discovered\":[";
    for (size_t i = 0; i < meta.discovered.size(); ++i) {
        const ModDiscovered& d = meta.discovered[i];
        if (i) out += ',';
        out += "{\"folder\":" + json_text(d.folder) + ",\"enabled\":" + (d.enabled ? "true" : "false") +
               ",\"has_romfs\":" + (d.has_romfs ? "true" : "false") + ",\"has_code\":" + (d.has_code ? "true" : "false") +
               ",\"validated\":" + (d.validated ? "true" : "false") + ",\"eligible\":" + (d.eligible ? "true" : "false") +
               ",\"rejected\":" + (d.rejected ? "true" : "false") +
               (d.id.empty() ? "" : ",\"id\":" + json_text(d.id)) +
               (d.version.empty() ? "" : ",\"version\":" + json_text(d.version)) +
               (d.manifest_error.empty() ? "" : ",\"manifest_error\":" + json_text(d.manifest_error)) +
               (d.compatibility_errors.empty() ? "" : ",\"compatibility_errors\":" + json_strings(d.compatibility_errors)) +
               (d.compatibility_warnings.empty() ? "" : ",\"compatibility_warnings\":" + json_strings(d.compatibility_warnings)) + "}";
    }
    return out + "]}";
}

std::string mods_report_path() {
    flush_mods_report(true);
    return report_target();
}

bool mods_report_file(const std::string& path, const ModReportMeta& meta, const std::vector<ModReportRow>& rows) {
    const std::string body = mods_report_json(meta, rows) + '\n';
    const std::filesystem::path target = std::filesystem::u8path(path);
    std::filesystem::path tmp = target;
    tmp += ".tmp";
    {
        std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
        if (!out) return false;
        out << body;
        out.flush();
        if (!out.good()) return false;
    }
    std::error_code ec;
    std::filesystem::rename(tmp, target, ec);
    if (!ec) return true;
    // A filesystem that cannot replace the target by rename: fall back to writing it in place.
    std::error_code ignore;
    std::filesystem::remove(tmp, ignore);
    std::ofstream out(target, std::ios::binary | std::ios::trunc);
    if (!out) return false;
    out << body;
    return out.good();
}

std::string windows_load_failure_text_for_tests(const std::string& dll_path, unsigned long error) {
#ifdef _WIN32
    return describe_windows_load_failure(std::filesystem::u8path(dll_path), error);
#else
    (void)dll_path;
    return "Windows error " + std::to_string(error);
#endif
}

// The pure half of the clash report (services_api.h explains the arguments): the anonymous helper above builds it, this puts it
// on the module's boundary so a test reads the exact wording a user and the log get.
ModHookClash mod_hook_clash_text(uint32_t id, uint64_t addr, const char* kind, const std::string& mod_name,
                                 const std::string& owners) {
    return hook_clash_text_impl(id, addr, kind, mod_name, owners);
}

std::string mod_fingerprint() {
    // Deterministic identity of the enabled mod configuration in loader order. FNV-1a 64 is enough for a compatibility tag:
    // it is not a security signature, and a snapshot gate also compares game/runtime identity.
    struct Hasher {
        uint64_t h = 14695981039346656037ull;
        void bytes(const void* p, size_t n) {
            const unsigned char* b = static_cast<const unsigned char*>(p);
            for (size_t i = 0; i < n; ++i) {
                h ^= b[i];
                h *= 1099511628211ull;
            }
        }
        void u64(uint64_t v) {
            unsigned char b[8];
            for (int i = 0; i < 8; ++i) b[i] = static_cast<unsigned char>((v >> (8 * i)) & 0xFF);
            bytes(b, sizeof b);
        }
        void str(const std::string& s) {
            u64(s.size());
            bytes(s.data(), s.size());
        }
    };
    const auto file_bytes = [](Hasher& h, const std::filesystem::path& p, const char* label) {
        h.str(label);
        std::error_code ec;
        if (!std::filesystem::is_regular_file(p, ec)) {
            h.str("<absent>");
            return;
        }
        std::ifstream f(p, std::ios::binary);
        if (!f) {
            h.str("<unreadable>");
            return;
        }
        const uint64_t size = std::filesystem::file_size(p, ec);
        h.str("<file>");
        h.u64(ec ? UINT64_MAX : size);
        char buf[16384];
        while (f) {
            f.read(buf, sizeof buf);
            const std::streamsize n = f.gcount();
            if (n > 0) h.bytes(buf, static_cast<size_t>(n));
        }
        if (f.bad()) h.str("<read-error>");
    };
    const auto tree = [&](Hasher& h, const std::filesystem::path& dir, const char* label, bool content) {
        h.str(label);
        std::error_code ec;
        if (dir.empty() || !std::filesystem::is_directory(dir, ec)) {
            h.str("<absent>");
            return;
        }
        struct Entry {
            std::string rel;
            bool dir = false;
            uint64_t size = 0;
        };
        std::vector<Entry> entries;
        try {
            std::filesystem::recursive_directory_iterator it(dir, std::filesystem::directory_options::skip_permission_denied, ec);
            const std::filesystem::recursive_directory_iterator end;
            for (; it != end; it.increment(ec)) {
                if (ec) break;
                const std::filesystem::directory_entry& de = *it;
                std::error_code e2;
                const std::filesystem::path relp = de.path().lexically_relative(dir);
                const std::u8string relu = relp.generic_u8string();
                Entry e;
                e.rel.assign(reinterpret_cast<const char*>(relu.data()), relu.size());
                if (de.is_directory(e2)) {
                    e.dir = true;
                } else if (de.is_regular_file(e2)) {
                    const uint64_t sz = de.file_size(e2);
                    e.size = e2 ? 0 : sz;
                } else {
                    continue;   // symlinks and special files do not have a stable readable content identity here
                }
                entries.push_back(std::move(e));
            }
        } catch (const std::exception&) {
            h.str("<walk-error>");
        }
        std::sort(entries.begin(), entries.end(), [](const Entry& a, const Entry& b) { return a.rel < b.rel; });
        h.u64(entries.size());
        for (const Entry& e : entries) {
            h.str(e.rel);
            h.u64(e.dir ? 1 : 2);
            if (e.dir) continue;
            h.u64(e.size);
            if (content) file_bytes(h, dir / std::filesystem::u8path(e.rel), "content");
        }
    };
    try {
        const std::vector<RomfsMod> mods = installed_mods();
        if (mods.empty()) return "mods:none";
        Hasher h;
        h.str("emblemweave-mods-v2");
        const std::filesystem::path root = std::filesystem::u8path(mods_dir());
        for (const RomfsMod& m : mods) {
            h.str("mod");
            h.str(m.name);
            const std::filesystem::path dir = root / std::filesystem::u8path(m.name);
            file_bytes(h, dir / "emblemweave.json", "manifest");
            file_bytes(h, dir / "plugin.json", "plugin");
            if (!m.exefs.empty()) tree(h, std::filesystem::u8path(m.exefs), "exefs", true);
            else h.str("exefs:<absent>");
            if (!m.lib.empty()) tree(h, std::filesystem::u8path(m.lib), "lib", true);
            else h.str("lib:<absent>");
            if (!m.romfs.empty()) tree(h, std::filesystem::u8path(m.romfs), "romfs", true);
            else h.str("romfs:<absent>");
            // Other mod-owned files outside exefs/, lib/, romfs/ and .emblemweave-storage/ (root or nested config,
            // settings or data files) can affect gameplay: hash every regular one. Manifests, launcher metadata
            // (.emblemweave-*) and presentation files (images, documents) are not behaviour state.
            {
                h.str("other-files");
                std::error_code ec;
                if (!std::filesystem::is_directory(dir, ec)) {
                    h.str("<absent>");
                } else {
                    struct OtherEntry {
                        std::string rel;
                        uint64_t size = 0;
                    };
                    std::vector<OtherEntry> entries;
                    const auto lower_of = [](const std::string& s) {
                        std::string out = s;
                        for (char& c : out) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
                        return out;
                    };
                    try {
                        std::filesystem::recursive_directory_iterator it(
                            dir, std::filesystem::directory_options::skip_permission_denied, ec);
                        const std::filesystem::recursive_directory_iterator end;
                        for (; it != end; it.increment(ec)) {
                            if (ec) break;
                            const std::filesystem::directory_entry& de = *it;
                            std::error_code e2;
                            const std::filesystem::path relp = de.path().lexically_relative(dir);
                            const std::u8string relu = relp.generic_u8string();
                            const std::string rel(reinterpret_cast<const char*>(relu.data()), relu.size());
                            if (rel.empty()) continue;
                            const size_t slash = rel.find('/');
                            const size_t leaf_at = rel.rfind('/');
                            const std::string first = lower_of(slash == std::string::npos ? rel : rel.substr(0, slash));
                            const std::string leaf = lower_of(leaf_at == std::string::npos ? rel : rel.substr(leaf_at + 1));
                            if (de.is_directory(e2)) {
                                const bool root_dir = slash == std::string::npos;
                                const bool semantic = root_dir && (first == "exefs" || first == "lib" || first == "romfs" ||
                                                                   first == ".emblemweave-storage");
                                if (semantic || first.rfind(".emblemweave-", 0) == 0 || leaf.rfind(".emblemweave-", 0) == 0)
                                    it.disable_recursion_pending();
                                continue;
                            }
                            if (!de.is_regular_file(e2)) continue;
                            if (slash == std::string::npos && (first == "emblemweave.json" || first == "plugin.json")) continue;
                            if (first.rfind(".emblemweave-", 0) == 0 || leaf.rfind(".emblemweave-", 0) == 0) continue;
                            const size_t dot = leaf.rfind('.');
                            const std::string suffix = dot == std::string::npos ? std::string() : leaf.substr(dot);
                            const bool presentational = suffix == ".png" || suffix == ".jpg" || suffix == ".jpeg" ||
                                                        suffix == ".webp" || suffix == ".gif" || suffix == ".bmp" ||
                                                        suffix == ".ico" || suffix == ".svg" || suffix == ".md" ||
                                                        suffix == ".rtf" || suffix == ".pdf";
                            if (presentational) continue;
                            OtherEntry oe;
                            oe.rel = rel;
                            const uint64_t sz = de.file_size(e2);
                            oe.size = e2 ? 0 : sz;
                            entries.push_back(std::move(oe));
                        }
                    } catch (const std::exception&) {
                        h.str("<walk-error>");
                    }
                    std::sort(entries.begin(), entries.end(), [](const OtherEntry& a, const OtherEntry& b) { return a.rel < b.rel; });
                    h.u64(entries.size());
                    for (const OtherEntry& e : entries) {
                        h.str(e.rel);
                        h.u64(e.size);
                        file_bytes(h, dir / std::filesystem::u8path(e.rel), "file");
                    }
                }
            }
            // Mod-owned runtime storage (saved state, generated caches under .emblemweave-storage/).
            tree(h, dir / ".emblemweave-storage", "storage", true);
        }
        char out[40];
        std::snprintf(out, sizeof out, "mods:v2:%016llx", static_cast<unsigned long long>(h.h));
        return out;
    } catch (const std::exception& e) {
        NXLOG_W(kTag, "mod fingerprint could not be computed: %s", e.what());
        return "mods:unreadable";
    }
}

}  // namespace nxrt::services::modapi
