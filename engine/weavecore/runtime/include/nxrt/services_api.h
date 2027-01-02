// SPDX-License-Identifier: GPL-3.0-or-later
// Cross-service and host-facing entry points of the service library (S3c): what one service asks of another, and what the PC
// layers (window focus, settings UI) call to change console state. Implemented in the .cpp of the service named in each comment.
#pragma once
#include <cstdint>
#include <functional>
#include <string>
#include <vector>

struct NxModFile;    // nxrt/mod_api.h
struct NxModApi;     // nxrt/mod_api.h

namespace nxrt::services {

// ---- fs (fs.cpp): save data backend used by am (EnsureSaveData ...) and the fsp-srv commands ---------------------------------------
// A user id is the 128-bit nn::account::Uid as two u64 halves in memory order: the first u64 (uid[0]) is "hi", the second is "lo" (profile().user_uid_hi / _lo).
// Results are Horizon result codes (0 = success; the module-2 fs results otherwise).
namespace fsapi {
// Creates the account save data of the title for `uid` when it does not exist (size and journal from the profile). *created tells which.
uint32_t ensure_account_save(uint64_t uid_hi, uint64_t uid_lo, bool* created);
// Size and journal size of the account save data (the values nn::fs::GetSaveDataSize reports); the fs "path not found" result when absent.
uint32_t account_save_size(uint64_t uid_hi, uint64_t uid_lo, int64_t* size, int64_t* journal);
}  // namespace fsapi

// ---- am (am.cpp): console state changes from the host --------------------------------------------------------------------------------
// Each call queues the matching AppletMessage for the guest (it sees them through ICommonStateGetter::ReceiveMessage, with the message
// event signalled) and updates the state the getters report.
namespace amctl {
void set_docked(bool docked);          // OperationModeChanged (30) + PerformanceModeChanged (31); GetOperationMode/GetPerformanceMode follow
void set_focus(bool in_focus);         // FocusStateChanged (15); GetCurrentFocusState: 1 = InFocus, 2 = OutOfFocus
bool docked();
bool in_focus();
}  // namespace amctl

// ---- the software keyboard library applet (am.cpp, swkbd_prompt.cpp) ---------------------------------------------------------------
// Where the keyboard's text comes from, in order: [applet] swkbd_text when set (test runs: NXRT_APPLET_SWKBD_TEXT); else the on-screen
// keyboard when enabled (drawn by the overlay inside the game window; the play layer enables it when there is an overlay); else the initial
// text the game gave; else "Player".
namespace swkbdui {
struct Request {
    std::string title;        // the window title (the game's name)
    std::string header, sub, guide, ok_text, initial;   // UTF-8, from the keyboard config and work buffer
    uint32_t max_len = 0;     // characters, 0 = no limit
    uint32_t min_len = 0;
    bool password = false;
};
void enable_prompt(bool on);
bool prompt_enabled();
// Posts the question and waits until the keyboard answers it. True with *text set on OK, false on cancel. Any thread but the one drawing.
bool ask(const Request& r, std::string* text);
// For the keyboard: the open question's id (0 = none), with *r set when there is one; answer() closes it (a stale id is ignored).
uint64_t pending(Request* r);
void answer(uint64_t id, bool ok, const std::string& text);
}  // namespace swkbdui

// ---- vi (vi_nv.cpp)----------------------------------------------------------------------------------------------------------------
namespace viapi {
// A new readable handle of the display's 60 Hz vsync event (starts the vsync thread on first use); 0 when no handle is left. For the
// Switch 2 nn::vi functions that answer on the host (core/switch2.cpp).
uint32_t display_vsync_handle();
}

// ---- code mods (mods_dll.cpp, nxrt/mod_api.h) ------------------------------------------------------------------------------------
namespace modapi {
// The table a code mod is given (version 6, every function pointer): what load_dll_mods passes to nxmod_init and nxmod_early.
// main_base is main's guest address. Exposed so tests can build the loader's exact table without a game running.
void make_mod_api(::NxModApi* api, uint64_t main_base);
// The warning and the start-up notice for two mods at one hook site, as the text a user and the log read. `id` is what the
// registration returned: 0 means it failed, and a hook that cannot run is not a clash. `owners` is hook_owners_at's answer for
// the site just before the new hook went in ("Alpha -> Beta", without the joining mod); `mod_name` is the mod joining. A
// site only that same mod already hooked is its own chain, not a clash. Pure: no logging, no state, so the wording itself is
// what a test asserts. clash is false and both strings are empty when nothing is due.
struct ModHookClash {
    bool clash = false;
    std::string log;
    std::string notice;
};
ModHookClash mod_hook_clash_text(uint32_t id, uint64_t addr, const char* kind, const std::string& mod_name,
                                 const std::string& owners);
// Tests: calls fn with the loader's "a mod's nxmod_init is running" state set to a synthetic mod named `name`, which is what
// the notice path and track() read, and restores the previous state afterwards (even if fn throws). This runs the real
// registration path (api_hook_*, the clash check, the log line and the notice entry) without a DLL on disk. Hooks the
// synthetic mod registers stay registered, as a real mod's would until it is removed or declines.
void with_init_mod_for_tests(const char* name, const std::function<void()>& fn);
// Tests: the start-up notices (notice()) one entry at a time, so a test can name the line it expects instead of matching a
// joined string; and a clear for a test that starts from nothing.
std::vector<std::string> notices_for_tests();
void clear_notices_for_tests();
// Tests: points "the hook sites this build was lifted with" at a file of the same format as <exe>.sites instead of the one next
// to the running binary, so load_dll_mods()'s start-up pass (and the notice a code mod with missing sites gets) can run
// without a built game next to the test binary. Null restores the default.
void set_lifted_sites_for_tests(const char* sites_path);
// Tests: forgets that load_dll_mods() already ran, so a test can run that start-up pass again.
void reset_loader_for_tests();
// Loads the exefs/*.dll (Windows) or exefs/*.so and lib/*.so (Linux) of the installed mods and calls their nxmod_init (once; later calls do nothing). base = main's guest address,
// frame_update = the game's frame boundary relative to base (GamePlay::frame_update; 0 = no frame calls). Play mode start, main thread.
void load_dll_mods(uint64_t base, uint64_t frame_update);
// Stops the loaded code mods at play mode end: calls the optional `nxmod_shutdown(void)` export of every mod whose nxmod_early
// or nxmod_init returned 0 and did not decline, once, in reverse load order on the calling (main) thread, then removes their
// hooks, frame callbacks and panels. Mods that never initialized are skipped. Later calls do nothing. Libraries stay loaded.
void shutdown_dll_mods();
// The file edits code mods registered (edit_file), for the RomFS image as it is built (fs.cpp). wants: some mod edits this image path
// ("/GameData/Job.bin"). edit: runs the editors on the file's bytes; true when one of them replaced them. The first call of either
// closes registration: edit_file answers 0 afterwards.
// zstd for the mods (zstd_decompress / zstd_compress of the interface): the library is linked with the graphics half, which hands its
// functions over before load_dll_mods. Signatures as in nxrt/mod_api.h. Without them the two interface functions answer -1.
struct ModCodec {
    int64_t (*zstd_decompress)(const void* src, uint64_t src_size, void* dst, uint64_t cap) = nullptr;
    int64_t (*zstd_compress)(const void* src, uint64_t src_size, void* dst, uint64_t cap, int level) = nullptr;
};
void set_codec(const ModCodec& c);
// nxp.input optional readers: play mode publishes the current keyboard and merged pad snapshot here; nxp.input.pad and
// nxp.input.key_down read it. The snapshot is process-wide, locked, and independent of the mod input gate.
void input_snapshot_key(uint32_t sdl_scancode, bool down);
void input_snapshot_pad(uint32_t buttons, const int16_t axes[6], bool connected);
void input_snapshot_clear();
bool input_snapshot_key_down(uint32_t sdl_scancode);
bool input_snapshot_pad(uint32_t* buttons, int16_t axes[6]);
// Closes registration (as the first wants / edit call does) and says whether any mod registered an edit: with none, the RomFS image
// is built without the two, so its ~250k files are not each looked up.
bool file_edits_close();
bool file_edit_wanted(const std::string& image_path);
// True when a code mod of the installed mod `mod_name` did not become active: its library failed to load (missing runtime DLL,
// bad image, missing nxmod_init) or it declined at load (nxmod_early answered nonzero, a requirement or an identity clashed).
// `why` gets the reason. The RomFS overlay of such a mod is left out (fs.cpp): a mod whose code never ran must not change the
// game's files without its hooks (issue #151). A data-only mod (no code mod) answers false.
bool code_mod_inactive(const std::string& mod_name, std::string* why);
// Hook sites (a mod's exefs/*.sites, built in by Set up): how many sites the mod in mod_dir lists for this game build that the running
// weavecore.exe was not lifted with (0 = all there); -1 when the build's own list (<exe>.sites) is unknown. Any thread.
int sites_missing(const std::string& mod_dir);
// The running game exe's own <exe>.sites: true when it was read. When false, site_in_build cannot answer (it says true).
bool site_list_known();
// Whether that list has a hook site of this kind ("inline", "midhook", "entryhook") at addr, a guest address in main. True when the list is
// unknown or addr is outside main (nothing to check against). Any thread.
bool site_in_build(uint64_t main_base, const char* kind, uint64_t addr);
// The runtime's mods report: <the log's name>.mods.json beside the runtime log, one row per loaded code-mod library, written when they are
// loaded and again after nxmod_init. It is what the launcher's Mods page shows, so a mod that installs and starts but changes nothing
// (no hooks, no panels) is visible without reading the log. A row says what each mod did: early/init are nxmod_early's and
// nxmod_init's answers (-1: not called), missing_sites is sites_missing(folder) (-1: unknown), panels is the panels the mod added.
// status is "started", "waiting" (loaded, nxmod_init not run yet), "declined", "declined-at-load" or "failed" (the library did
// not load; `error` says why). state separates the activation stages: "operational" (nxmod_init returned 0 and the mod has a live
// effect: a hook registration at a site this build has, a panel, a file edit or a frame callback), "initialized" (nxmod_init
// returned 0, no live effect seen), "waiting" (loaded, not initialized), "declined", "declined-at-load" or "failed".
// The meta also records the NxModApi version, host platform and whether host-rendered notices are available, so the launcher can
// tell which capabilities a run had, and every mod folder discovered under [fs] mods with whether it was enabled in that run.
// One mod folder under [fs] mods: discovered, and whether its name let this run enable it.
struct ModDiscovered {
    std::string folder;  // relative folder below [fs] mods, with any disabled prefix
    bool enabled = true; // false: the folder name starts with '-' or '_' and the loader skipped it
    bool has_romfs = false;
    bool has_code = false; // exefs/ or a lib/ folder with a code library
    std::string id;      // manifest id when a manifest gives one
    std::string version; // manifest version when a manifest gives one
    std::string manifest_error; // manifest parse/type problem when one was found
    bool validated = false;        // manifest read and valid (or legacy no-manifest policy applied)
    bool eligible = false;         // enabled and evaluate_all_manifests() has no blocking finding
    bool rejected = false;         // enabled and rejected by compatibility enforcement (code library not loaded)
    std::vector<std::string> compatibility_errors;   // blocking manifest/API/runtime/game/dependency/conflict findings
    std::vector<std::string> compatibility_warnings; // non-blocking findings: optional capabilities, unverified requirements, legacy policy, notes
};
struct ModReportMeta {
    std::string phase;   // "loaded" or "started"
    std::string game;    // the game id (nxrt/game.h)
    std::string game_build;   // game identity: "nso:<40 hex>", "exefs-fnv1a64:<16 hex>", or empty when unknown
    std::string game_version; // game version for a listed build; empty when unknown/unlisted
    std::string game_build_source; // "nso-header", "exefs-fingerprint", or empty
    bool dll_mods = true;
    bool sites_known = false;
    int sites = 0;       // sites in this build's list
    int api_version = 0; // NxModApi version the runtime offered (7 when notice is present; 0 in older reports)
    std::string platform; // "windows" or "linux" (empty in older reports)
    bool notices = false; // the NxModApi notice entry point and nxp.notice are available in this runtime
    std::vector<ModDiscovered> discovered; // every mod folder found under [fs] mods, enabled or not
};
struct ModReportRow {
    std::string folder;  // the installed mod's folder
    std::string dll;     // folder/exefs/Name.dll, folder/exefs/Name.so or folder/lib/Name.so, as the log names it
    int early_rc = -1;
    int init_rc = -1;
    int inline_hooks = 0;
    int mid_hooks = 0;
    int entry_hooks = 0;
    int hooks_missing = 0; // of the registrations above: this build has no such site, so they never run
    int panels = 0;
    int edits = 0;       // file edits the mod still has registered (edit_file)
    int frames = 0;      // frame callbacks the mod registered (on_frame)
    int missing_sites = -1;
    bool declined = false;       // stopped: nxmod_early, a requirement/identity check, or nxmod_init
    bool declined_at_load = false; // stopped before any nxmod_init call, during load (nxmod_early or dependency resolution)
    bool rejected = false;       // rejected by manifest compatibility enforcement: no library was loaded and no code ran
    std::string decline_reason; // why a requirement, cycle, early or init check stopped it (optional)
    std::string error;   // why the DLL could not be loaded at all (empty: it was); names the missing DLL or symbol when known
    std::string id;      // declared mod id, or the manifest id when the mod declared none
    std::string version; // declared mod version (as text), or the manifest version
    int load_order = 0;  // 1-based library load order; 0 for a load failure
    int callback_errors = 0; // runtime callback/event exceptions caught for this mod
    std::string manifest_error; // manifest parse/type problem when one was found
    std::vector<std::string> compatibility_errors;   // manifest/API/runtime/dependency/conflict/load findings
    std::vector<std::string> compatibility_warnings; // unchecked requirements, manifest notes and caught callback errors
};
// The report's JSON text (promised fields above; strings escaped).
std::string mods_report_json(const ModReportMeta& meta, const std::vector<ModReportRow>& rows);
// The JSON written to `path`: the writer the runtime uses, false when the file cannot be written.
bool mods_report_file(const std::string& path, const ModReportMeta& meta, const std::vector<ModReportRow>& rows);
// Where the runtime writes it: the log's path with `.mods.json` in place of `.log` (empty until the log is set).
std::string mods_report_path();
// The text load_one records for a Windows load failure at `error` (a Win32 error code): the system message and, when the import
// table allows it, the missing imported DLL or symbol. On other platforms it returns "Windows error <n>". For tests and diagnostics.
std::string windows_load_failure_text_for_tests(const std::string& dll_path, unsigned long error);
// What the overlay shows on screen at start about code mods (installed mods whose sites are missing): lines, "" for nothing.
std::string notice();
// Deterministic identity of the enabled mod configuration in load order, format "mods:v2:<16 lowercase hex>": "mods:none" when
// no mods are enabled. The hash (FNV-1a 64, a compatibility identifier and not a security signature) covers each enabled folder
// (load order), its manifest/plugin files, its code libraries, its RomFS path/size/content tree, its root-level configuration
// files (presentation files such as images/docs are skipped) and its mod-owned `.emblemweave-storage` tree. Disabled mods and
// file modification times do not affect it. Used by the save-state gate; safe on any thread.
std::string mod_fingerprint();
bool file_edit_run(const std::string& image_path, std::vector<uint8_t>& data);
// A file edit of the runtime or the game module itself (not a mod), with the same NxModFile interface: match gets the image path in lower
// case ("/graphics/settings/x.set") and says whether fn edits it. Runs before the code mods' edits of the same file. Register before the
// RomFS image is built (play mode install); false when it is too late.
bool add_runtime_edit(const char* owner, bool (*match)(const std::string& key), void (*fn)(const NxModFile* file, void* user), void* user);
}  // namespace modapi

// ---- acc (acc.cpp) ----------------------------------------------------------------------------------------------------------------
namespace accapi {
void user_uid(uint64_t* hi, uint64_t* lo);   // the one local user (profile())
}

}  // namespace nxrt::services
