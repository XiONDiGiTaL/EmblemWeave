# Native Linux code-mod ABI

EmblemWeave's code mods use one C ABI on Windows and Linux: the `NxModApi` table in
`engine/fefw-recomp/runtime/include/nxrt/mod_api.h` (version 6). The runtime loads a Windows `.dll` on Windows and an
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
```

`nxmod_init` is required. The runtime calls it once at the game's first frame boundary, on the main thread. `mod_dir`
is the mod folder as UTF-8. Return `0` to start; a nonzero value declines the mod and removes its hooks. `nxmod_early`
is optional and runs before the game's file system is set up, so it can register `edit_file` callbacks. Return `0` to
continue; a nonzero value declines the mod before `nxmod_init`.

The runtime checks `api->version` and `api->size`; a mod should do the same before reading newer members. The table
only grows at the end. `get_interface` (version 6) looks up named interface tables such as `nxp.nxmod`.

## Build

```sh
clang++ -std=c++20 -shared -fPIC -fvisibility=hidden \
  -I engine/fefw-recomp/runtime/include \
  -I engine/fefw-recomp/recomp/include \
  my_mod.cpp -o MyMod.so
```

The fixture in `engine/fefw-recomp/runtime/tests/mods/test_mod.cpp` is a complete example. `nxrt_test_mod` builds it
as `libnxrt_test_mod.so` on Linux, and `nxrt_tests mod_api` loads it through the real loader.

## Hook sites

A mod that uses `hook_inline`, `hook_mid` or `hook_entry` must ship `exefs/<name>.sites` with `@nsobid <build id>` and
the site list. The launcher merges installed `.sites` files into the game build. A site that is not in the build is
reported in the log and on screen, and its hook never runs.

## Safety and limits

- A code mod runs with the same rights as the game. Install only mods you trust.
- `[fs] dll_mods = false` disables code-mod loading. Mod safe mode sets `NXRT_FS_DLL_MODS=0` for one launch.
- A loaded library stays loaded for the process lifetime; the runtime does not unload a mod after it starts.
- The runtime does not load a `.so` that has no `nxmod_init` export; it records a failure in `fefw.mods.json`.
- Hook sites and the game build still decide whether a mod's hooks can run. A native `.so` does not remove the need to
  rebuild the game after installing a mod with `.sites`.
