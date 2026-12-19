# Native Linux code-mod ABI

EmblemWeave's code mods use one C ABI on Windows and Linux: the `NxModApi` table in
`engine/fefw-recomp/runtime/include/nxrt/mod_api.h` (version 7). The runtime loads a Windows `.dll` on Windows and an
ELF `.so` on Linux. A Windows DLL is not loadable on Linux; there is no PE emulation or binary translation.

## Layout

A code mod is a folder under `[fs] mods` (default `mods/`):

```
mods/
  MyMod/
    exefs/
      MyMod.so          # Linux native code mod
      MyMod.sites       # optional hook sites, merged into the game build
    plugin.json         # optional metadata
```

On Linux the runtime loads every `*.so` in `exefs/` and in `lib/`. The `lib/` layout is used by Trinity Core's Linux
payload (`TrinityCore/lib/libTrinity.so`). The launcher installs a package's `exefs/*.so` or `lib/*.so` under `exefs/`.
A package may also carry `romfs/` data beside the code.

## Entry points

```c
#include <nxrt/mod_api.h>

extern "C" __attribute__((visibility("default")))
int nxmod_init(const NxModApi* api, const char* mod_dir);

// Optional: called as soon as the library is loaded, before the game is in memory.
extern "C" __attribute__((visibility("default")))
int nxmod_early(const NxModApi* api, const char* mod_dir);

// Optional: called once on the main thread when play mode stops.
extern "C" __attribute__((visibility("default")))
void nxmod_shutdown(void);
```

`nxmod_init` is required. The runtime calls it once at the game's first frame boundary, on the main thread. `mod_dir`
is the mod folder as UTF-8. Return `0` to start; a nonzero value declines the mod and removes its hooks. `nxmod_early`
is optional and runs before the game's file system is set up, so it can register `edit_file` callbacks. Return `0` to
continue; a nonzero value declines the mod before `nxmod_init`.

`nxmod_shutdown` is optional, takes no arguments, and is an EmblemWeave host extension rather than an `NxModApi` table
member (the table stays at version 7). At play mode stop, including window close and the F1 quit path, the runtime calls
it once for every loaded mod whose `nxmod_early` or `nxmod_init` returned `0`, in reverse load order, then removes the
mod's hooks, frame callbacks and panels. Logging and notices remain safe to call inside it. Mods without the export and
mods that never initialized are unaffected, and the library stays loaded.

On Windows the same optional exports use `extern "C" __declspec(dllexport)` with the same signatures.

The runtime checks `api->version` and `api->size`; a mod should do the same before reading newer members. The table
only grows at the end. `get_interface` (version 6) looks up named interface tables such as `nxp.nxmod` and
`nxp.notice`. Version 7 appends `notice(api, level, text)` for host-rendered player notifications: it is thread-safe,
copies the text before returning, and queues it for the overlay on the presenting thread. Mods check the version and
size before using it, or check `get_interface("nxp.notice", 1)`, and fall back to logging when absent. EmblemWeave's
overlay draws notices top-right in the presented frame; no mod renders or hooks Vulkan.

## Build

```sh
clang++ -std=c++20 -shared -fPIC -fvisibility=hidden \
  -I engine/fefw-recomp/runtime/include \
  -I engine/fefw-recomp/recomp/include \
  my_mod.cpp -o MyMod.so
```

The fixtures in `engine/fefw-recomp/runtime/tests/mods/` are complete examples. `nxrt_test_mod` checks the table
layout, `nxrt_test_notice_mod` posts notices from all levels and a worker thread, and `nxrt_test_early_mod`,
`nxrt_test_decline_mod` and `nxrt_test_no_entry_mod` cover `nxmod_early`, declining at load and rejecting a library
without `nxmod_init`; `nxrt_tests mod_api` copies them into temporary mod folders and loads them through the real
loader. Trinity's `examples/notice_demo/` shows capability checks, all notice levels and a joinable background worker.

A mod that depends on another shared library beside it should build with an origin-relative run path, because
`dlopen` receives the library's full path and does not search the mod folder by itself:

```sh
clang++ -std=c++20 -shared -fPIC -fvisibility=hidden \
  -Wl,-rpath,'$ORIGIN' -L. -lmy_dependency \
  -I engine/fefw-recomp/runtime/include \
  -I engine/fefw-recomp/recomp/include \
  my_mod.cpp -o MyMod.so
```

## Notifications and background work

Use `notice` only for player-facing outcomes. Keep detailed progress and diagnostics on `log`; a background worker may
call both, because logging and notices are thread-safe and copy what they keep. Export `void nxmod_shutdown(void)` and
join every worker there when play mode stops, or stop it with an atomic flag before host shutdown; the runtime does not
unload a started library and discards notices submitted during shutdown. Check `api->version`/`api->size` or `nxp.notice` and log a
fallback when the host has no notification service. A working example is in Trinity `examples/notice_demo/`; the
runtime test fixture is `engine/fefw-recomp/runtime/tests/mods/test_notice_mod.cpp`.

## Hook sites

A mod that uses `hook_inline`, `hook_mid` or `hook_entry` must ship `exefs/<name>.sites` with `@nsobid <build id>` and
the site list. The launcher merges installed `.sites` files into the game build. A site that is not in the build is
reported in the log and on screen, and its hook never runs.

## Safety and limits

- A code mod runs with the same rights as the game. Install only mods you trust.
- `[fs] dll_mods = false` disables code-mod loading. Mod safe mode sets `NXRT_FS_DLL_MODS=0` for one launch.
- A loaded library stays loaded for the process lifetime; the runtime calls the optional `nxmod_shutdown` at play mode stop and removes the mod's hooks, callbacks and panels, but does not unload the library.
- The runtime does not load a `.so` that has no `nxmod_init` export; it unloads it and records a failure in `fefw.mods.json`.
- A Windows `.dll` is reported as unsupported on Linux and skipped; the other mods still load.
- A library whose ELF dependencies or architecture do not match the host fails `dlopen`; the reason is logged and recorded in `fefw.mods.json`, and the remaining mods still load.
- Hook sites and the game build still decide whether a mod's hooks can run. A native `.so` does not remove the need to
  rebuild the game after installing a mod with `.sites`.
