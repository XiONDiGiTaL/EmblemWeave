/* SPDX-License-Identifier: GPL-3.0-or-later
 * Code mods as native libraries: the interface between the runtime and a mod (services/mods_dll.cpp loads them).
 *
 * A mod is a folder under [fs] mods in the layout emulators use. Its exefs/ (where an emulator mod keeps IPS patches, which are not
 * applied here because the game code is compiled ahead of time) may also hold native libraries: every *.dll there on Windows, and
 * every *.so in exefs/ or lib/ on Linux, is loaded when play mode starts, in the order of the mods (sorted by name, as for RomFS),
 * and its export
 *
 *     extern "C" __declspec(dllexport) int nxmod_init(const NxModApi* api, const char* mod_dir);   // Windows
 *     extern "C" __attribute__((visibility("default"))) int nxmod_init(const NxModApi* api, const char* mod_dir);   // Linux
 *
 * is called once at the game's first frame boundary, on the main thread, with mod_dir = the mod's folder (UTF-8). By then the game's
 * modules are mapped and relocated, so nxmod_init can check the game's code and data (e.g. a signature check of the build it targets).
 * Nonzero = the mod declines (wrong game build, ...): its hooks are removed and it gets no frame calls. So one mod folder can carry both an emulator's IPS and this runtime's library.
 *
 * EmblemWeave's optional host extension
 *
 *     extern "C" __declspec(dllexport) void nxmod_shutdown(void);   // Windows
 *     extern "C" __attribute__((visibility("default"))) void nxmod_shutdown(void);   // Linux
 *
 * is an export, not a member of this table (the table stays at version 7). It is called once on the main thread when play
 * mode stops (play stop, window close, F1 quit), for each loaded mod whose nxmod_early or nxmod_init returned 0, in reverse
 * load order. Join worker threads there (log and notice remain safe to call). The host then removes the mod's hooks, frame
 * callbacks and panels and keeps the library loaded; mods without the export are unaffected.
 *
 * A Windows DLL is not loadable by the native Linux runtime: Linux loads ELF shared objects built against this same header. The
 * launcher installs a package's `.so` from exefs/ or lib/ under exefs/, and also recognizes an installed lib/ `.so` (Trinity's
 * Linux layout). See docs/NATIVE_PLUGIN_ABI.md for the build command and the layout.
 *
 * Plain C, so a mod can be built with any compiler. The table only grows: a mod checks api->version >= the version it was written for, and
 * api->size before reading a field added later. Guest state is the lifted code's Ctx (recomp/include/nxrecomp/ctx.h).
 *
 * What a mod can do:
 *   - attach to the hook sites the game was lifted with (recomp/games/<game>/main.sites): inline, midhook and entry hooks, the same as
 *     the runtime's own features (nxrt/hooks.h). A site that is not in that list is never reached. A mod that needs sites of its
 *     own lists them beside its library in exefs/<any name>.sites, in the syntax of main.sites with only the kinds inline, midhook and
 *     entryhook, plus a line `@nsobid <main build ID>` (sites for another version are left out):
 *
 *         @nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77
 *         midhook 0x7100e1d03c      # comment
 *
 *     The game build lifts main with main.sites plus the sites of the installed mods (the launcher merges them before the build), so
 *     after installing, updating or removing such a mod the game is built again. A mod switched off keeps its sites (a site with no
 *     hook attached only passes through), so switching it needs only the next start. The build puts the list main was lifted with
 *     next to the exe (weavecore.sites); the runtime checks hook_inline / hook_mid / hook_entry in main against it (a warning in the log
 *     for a site this build lacks) and, at start, the installed mods' .sites files: a mod whose sites are missing is named on screen.
 *   - call any lifted guest function (call_guest) from a hook or the frame callback, on the thread and Ctx it was given.
 *   - read and write guest memory directly: guest addresses are host addresses (main is at main_base); is_mapped checks a range first.
 *   - run once per presented frame (on_frame), on the main thread with its Ctx.
 *   - (version 2) give the game a function of its own to call (make_function): an address that works wherever the game keeps a
 *     function pointer, such as a slot of a vtable copy or a callback. With make_writable, which lifts the write protection of
 *     the game's read-only data, a mod can add entries to the game's own menus without a hook site.
 *
 *   - (version 3) change the game's data files as the game's file system is set up (edit_file): the mod is handed a file's bytes,
 *     the game's or an installed RomFS mod's, and may replace them; several mods can edit the same file in turn, so two mods adding
 *     rows to one table no longer overwrite each other. Because the file system is set up before nxmod_init runs, a mod that edits
 *     files also exports
 *
 *         extern "C" __declspec(dllexport) int nxmod_early(const NxModApi* api, const char* mod_dir);
 *
 *     which is called as soon as the library is loaded. The game is not in memory yet: only log, edit_file and the version 3 helpers
 *     (mod folders, host files, zstd, memory) may be used there. Nonzero = the mod declines, as for nxmod_init.
 *
 *   - (version 6) ask for a named interface table (get_interface): a lookup by name and version, so a feature is discovered
 *     instead of inferred from the API version. Interface tables start with size and version and grow only at the end; names
 *     are ASCII, case-sensitive and owned by a project prefix ("nxp.ui", "obeliskchamber.list"). Version 0 asks for any
 *     compatible version. The shared name "nxp.nxmod" (version 1) answers with this table itself, so a plugin built on a
 *     shared layer reaches hooks, guest calls, memory and file edits on every host that has version 6. Interface names and
 *     registration rules: docs/MOD_INTERFACES.md.
 *
 *   - (EmblemWeave extension, version 7) four owner-bound interfaces through get_interface, declared in nxrt/mod_emblemweave.h:
 *     emblemweave.events (typed events, priority/filter/cancel), emblemweave.mods (identity, dependency resolution and order),
 *     emblemweave.services (versioned inter-mod services with stale-safe handles) and emblemweave.storage (per-mod checked
 *     records with schema versions, atomic writes and backup). They do not change this table. See docs/MOD_INTERFACES.md.
 *
 * Loading can be turned off with [fs] dll_mods = false. A code mod runs with the same rights as the game: install only mods you trust.
 */
#ifndef NXRT_MOD_API_H
#define NXRT_MOD_API_H

#include <stdint.h>

#include <nxrecomp/ctx.h>

#ifdef __cplusplus
extern "C" {
#endif

#define NXMOD_API_VERSION 7u

typedef void (*NxModInlineFn)(Ctx* c, uint64_t addr, void* user);
typedef int (*NxModSiteFn)(Ctx* c, uint64_t addr, void* user);   /* midhook / entry hook: nonzero = handled (nxrt/hooks.h) */
typedef void (*NxModFrameFn)(Ctx* c, void* user);
typedef void (*NxModFunctionFn)(Ctx* c, void* user);   /* a function the game calls: arguments in c->x[0..7], the result goes in c->x[0] */

/* (version 6) Looks up a named interface table. `version` is the interface version the caller was written for; 0 asks for any
 * compatible version. Answers the table (at the requested version or a compatible later one), or NULL when this runtime does
 * not provide that name at a compatible version. Names are ASCII and case-sensitive; tables start with size and version and
 * grow only at the end (docs/MOD_INTERFACES.md). */
typedef const void* (*NxModGetInterfaceFn)(const struct NxModApi* api, const char* name, uint32_t version);


/* A game data file being set up (version 3, edit_file). data/size is the content as it stands: the game's file, or the file an
 * installed RomFS mod put in its place, after the editors registered earlier. replace() hands back new content (copied before it
 * returns; calling it again replaces the earlier call's). Not calling it leaves the file as it is. */
typedef struct NxModFile {
    const char* path;            /* as registered: "GameData/Job.bin" */
    const uint8_t* data;
    uint64_t size;
    void (*replace)(const struct NxModFile* file, const void* data, uint64_t size);
} NxModFile;
typedef void (*NxModFileFn)(const NxModFile* file, void* user);

/* (version 4) A mod's panel in the F1 menu's Mods tab. The tab lists every mod's panel as a section that folds
 * open; the panel function draws the section's contents with these widgets, each frame the tab is open.
 *
 * The panel function runs on the thread that presents frames, NOT the game's main thread, while the game keeps running. It may read
 * guest memory (check is_mapped first) and change the mod's own variables, but it must not call call_guest or change game state that
 * the game could be using at that moment: set a flag and do the work in on_frame instead.
 *
 * Labels are UTF-8. Two widgets of one panel need different labels; text after "##" is not shown but makes a label unique
 * ("Go back##1"). The functions that return int answer 1 when the player changed the value or pressed the button this frame. */
typedef struct NxModUi {
    uint32_t size;                                            /* sizeof(NxModUi) of the runtime */
    void (*text)(const char* text);
    void (*text_disabled)(const char* text);                  /* greyed out: hints, units, state */
    void (*text_colored)(uint32_t rgba, const char* text);    /* 0xRRGGBBAA */
    int (*checkbox)(const char* label, int* value);           /* value 0 / 1 */
    int (*slider_float)(const char* label, float* value, float min, float max, const char* format);   /* format NULL = "%.2f" */
    int (*slider_int)(const char* label, int* value, int min, int max, const char* format);           /* format NULL = "%d" */
    int (*button)(const char* label);
    void (*same_line)(void);                                  /* the next widget goes on the same line */
    void (*separator)(const char* label);                     /* a line across, with the label in it; NULL = a plain line */
    void (*begin_disabled)(int disabled);                     /* widgets up to end_disabled are greyed out and ignore input */
    void (*end_disabled)(void);
    int (*tree_node)(const char* label, int default_open);    /* 1 = open: draw the children, then call tree_pop */
    void (*tree_pop)(void);
    void (*tooltip)(const char* text);                        /* shown while the mouse is on the widget drawn just before */
} NxModUi;
typedef void (*NxModPanelFn)(const NxModUi* ui, void* user);

typedef struct NxModApi {
    uint32_t version;            /* NXMOD_API_VERSION of the runtime */
    uint32_t size;               /* sizeof(NxModApi) of the runtime */
    const char* game_id;         /* published compatibility game id ("fefw") expected by existing code mods */
    uint64_t main_base;          /* guest address of main's image */

    /* a log line under the tag "mod", naming the mod: pass the api pointer the mod was given (each mod gets its own table).
     * level 0 error, 1 warning, 2 info, 3 debug */
    void (*log)(const struct NxModApi* api, int level, const char* text);

    /* hooks at lifted sites (absolute guest addresses); each returns an id, 0 on failure. All of a mod's hooks are removed if it declines.
     * Two mods may hook one site, and the outcome is defined: hooks run in the order their mods loaded (mod folder name order,
     * case-insensitive, the same on every start), and a hook_entry or hook_mid that returns nonzero ends the chain, so the
     * earliest-loaded mod decides; hook_inline hooks all run, in that order. When a second mod registers at a site another mod
     * already took, the host reports it once, naming the target and both mods, in the log and in the start-up notice. */
    uint32_t (*hook_inline)(uint64_t addr, NxModInlineFn fn, void* user);
    uint32_t (*hook_mid)(uint64_t addr, NxModSiteFn fn, void* user);
    uint32_t (*hook_entry)(uint64_t addr, NxModSiteFn fn, void* user);
    int (*hook_remove)(uint32_t id);

    /* Calls the lifted function at addr with x0..x7 = args[0..nargs-1] and returns x0. Every register of c is as it was afterwards (the
     * call runs below c's stack pointer). Only from a hook or on_frame, with the Ctx they were given. An address that is not a lifted
     * function (is_function) is not called: a warning is logged and 0 returned. The function must return normally: a guest C++
     * exception that escapes it is not caught here. */
    uint64_t (*call_guest)(Ctx* c, uint64_t addr, const uint64_t* args, int nargs);

    /* 1 when every byte of [addr, addr + size) is mapped */
    int (*is_mapped)(uint64_t addr, uint64_t size);

    /* fn(c, user) once per presented frame on the main thread (the game's frame boundary), in the order registered */
    void (*on_frame)(NxModFrameFn fn, void* user);

    /* 1 when addr is the entry of a lifted guest function (or a host import thunk), i.e. something call_guest can call */
    int (*is_function)(uint64_t addr);

    /* ---- version 2 (check api->version >= 2 before use) ---- */

    /* Makes fn callable by the game and returns its guest address, 0 on failure (the runtime has a fixed number of these). When the
     * game calls that address, fn(c, user) runs on the calling thread with the guest registers in c: the arguments are c->x[0..7],
     * the function answers by writing c->x[0] and returning. It may use call_guest. The address stays valid for the whole run; if the
     * mod declines in nxmod_init, calls to it do nothing and answer 0. */
    uint64_t (*make_function)(NxModFunctionFn fn, void* user);

    /* Lifts the write protection of the pages holding [addr, addr + size) of guest memory (the game's vtables and other constant
     * data are read-only). 1 on success, 0 when the range is not mapped or the protection cannot be changed. */
    int (*make_writable)(uint64_t addr, uint64_t size);

    /* ---- version 3 (check api->version >= 3 before use). All of these may be called from nxmod_early. ---- */

    /* fn(file, user) is called for the game data file at `path` when the game's file system is set up: once per start, before the
     * game reads anything, on the thread that sets it up. path is the file's path in the game's data ("GameData/Job.bin", '/'
     * separated, ASCII case ignored). A file that does not exist is not created, and files over 256 MiB are not offered. Editors run
     * in the order registered (mods in name order). Returns 1, or 0 when it is too late (the file system is already set up: call
     * this from nxmod_early) or an argument is missing. Compressed files (.zst) arrive compressed: see zstd_*. */
    int (*edit_file)(const char* path, NxModFileFn fn, void* user);

    /* The installed mods, in the order they are applied: mod_count() folders, mod_folder(i) = the folder of mod i (UTF-8, no trailing
     * separator; NULL past the end). For a mod that reads files other mods ship beside their romfs/ and exefs/. */
    uint32_t (*mod_count)(void);
    const char* (*mod_folder)(uint32_t index);

    /* Host files by UTF-8 path. read_file copies up to cap bytes into buf and returns the file's whole size (so a result over cap
     * means the buffer was too small; buf may be NULL with cap 0 to ask for the size), -1 when the file cannot be read.
     * write_file replaces the file (through a temporary file beside it) and returns 1, 0 on failure. */
    int64_t (*read_file)(const char* path, void* buf, uint64_t cap);
    int (*write_file)(const char* path, const void* data, uint64_t size);

    /* zstd, for the game's .zst files. zstd_decompress returns the decompressed size, or -1 (bad data, or dst too small); with dst
     * NULL it returns the size the frame declares (-1 when it declares none). zstd_compress returns the compressed size, or -1; with
     * dst NULL it returns the largest size the result can have. level 0 = the library's default. */
    int64_t (*zstd_decompress)(const void* src, uint64_t src_size, void* dst, uint64_t cap);
    int64_t (*zstd_compress)(const void* src, uint64_t src_size, void* dst, uint64_t cap, int level);

    /* Memory for mods built without a C runtime: alloc returns size zeroed bytes (NULL on failure), free_mem releases them. */
    void* (*alloc)(uint64_t size);
    void (*free_mem)(void* p);

    /* ---- version 4 (check api->version >= 4 before use) ---- */

    /* Adds a section titled `title` to the F1 menu's Mods tab (see NxModUi): fn(ui, user) draws its contents each frame the tab is open
     * and the section is unfolded. From nxmod_init or later. Returns 1, 0 when an argument is missing. Without an overlay (headless
     * runs, or the overlay switched off) the panel is never drawn. */
    int (*add_panel)(const char* title, NxModPanelFn fn, void* user);

    /* 1 while the Mods tab is on screen (the game gets no input meanwhile). Any thread. */
    int (*panel_visible)(void);

    /* ---- version 6 (check api->version >= 6 before use) ---- */

    /* The interface table named `name` (docs/MOD_INTERFACES.md), or NULL. Version 0 asks for any compatible version; a version
     * newer than the table this runtime provides is NULL. `get_interface(api, name, 0) != NULL` is how a mod asks whether an
     * interface exists. The shared name "nxp.nxmod" (version 1) answers `api` itself: this table, not a copy, so its own
     * `version` and `size` fields apply (this table keeps its version-then-size order; it is the one bridged table, not a new
     * interface structure). May be called from nxmod_early and from any thread; a returned table stays valid for the run. */
    NxModGetInterfaceFn get_interface;

    /* ---- version 7 (check api->version >= 7 before use) ---- */

    /* Displays a non-interactive on-screen notification that disappears after a host-defined duration. The host owns rendering,
     * styling, placement, queueing, expiry and duplicate handling; a mod never draws anything itself. Text is UTF-8, copied and
     * sanitised before this returns, so the caller may free or reuse the buffer at once and a null pointer is ignored.
     *
     * Thread-safe: may be called from any thread, including background workers and nxmod_init. Rendering happens later on the
     * host's presentation thread, never on the calling thread. `level` uses the logging severity values (0 error, 1 warning,
     * 2 info, 3 debug) plus 4 for success; unknown values are shown as information. Hosts may cap the text length and line count,
     * coalesce identical notices, drop excess notices and prioritise errors; calls after host shutdown are safe no-ops. */
    void (*notice)(const struct NxModApi* api, int level, const char* text);
} NxModApi;

typedef int (*NxModInitFn)(const NxModApi* api, const char* mod_dir);
typedef int (*NxModEarlyFn)(const NxModApi* api, const char* mod_dir);   /* optional export nxmod_early (version 3) */
typedef void (*NxModShutdownFn)(void);   /* optional export nxmod_shutdown: joins workers at play mode stop */

#ifdef __cplusplus
}
#endif

#endif /* NXRT_MOD_API_H */
