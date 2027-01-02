# Web runtime (Chrome, wasm64 + WebGPU)

Experimental browser runtime for *Fire Emblem: Fortune's Weave*: the fefw-recomp
runtime is compiled to wasm64 with Emscripten pthreads and renders through a C++
WebGPU NVN backend (`nvn_gpu_webgpu.cpp`) and a page-side presenter
(`web/c2/presenter.js`). Audio uses SDL, AV1 movies decode through WebCodecs in a
dedicated worker, saves are mirrored to IndexedDB, and keyboard/gamepad input
and display settings are configurable in the page shell.

The build is Windows-only for now and needs your own legally obtained dump
(`exefs` + `romfs`, update 131072). Built output goes to the gitignored `work/`
folders and contains game-derived code; do not redistribute it.

## Layout

| Path | Purpose |
| --- | --- |
| `web/c0/serve.py` | Local COOP/COEP static server (also serves `/__romfs/*` and `/__shadercache/*`). |
| `web/c1/` | Lifting, wasm64 compilation, linking and launch scripts. |
| `web/c2/` | Runtime glue: page shell, presenter, WebGPU pre/post JS, save persistence, movie workers, wasm chunk loader. |
| `play.bat` | One-click local launch from the repo root. |

## Requirements

- Windows 10/11 x64 with PowerShell 5.1.
- [Emscripten SDK](https://emscripten.org/docs/getting_started/downloads.html) 7.0.5 (emcc 7.0.5).
  Scripts look at `$env:EMSDK` (or `%USERPROFILE%\emsdk`) and accept `-Emsdk <folder>`.
- Python 3 (the Emscripten SDK bundles one) with a virtualenv in `work\web-c0\venv`.
- Desktop Chrome with WebGPU (tested on Chrome 159) and Node.js (used by the headless probe).
- A decrypted dump of *Fire Emblem: Fortune's Weave*, update 131072
  (`exefs\{main,sdk,subsdk0,subsdk1,subsdk2,rtld}` and `romfs\`).
- Internet access for the first build (pip packages; CMake fetches SDL3 and zstd;
  `compile_nvn_web.py` downloads `volk.h` and Vulkan-Headers).

## Build

Run from the repository root in PowerShell:

```powershell
# 1. Python virtualenv with the lifter packages and CMake/Ninja
<emsdk>\python\<version>\python.exe -m venv work\web-c0\venv
work\web-c0\venv\Scripts\python.exe -m pip install -r engine\fefw-recomp\recomp\requirements-player.txt
work\web-c0\venv\Scripts\python.exe -m pip install cmake ninja

# 2. Prepare the ExeFS (uncompressed main + the other modules)
work\web-c0\venv\Scripts\python.exe -I engine\fefw-recomp\tools\nso\prepare_exefs.py `
  --exefs <dump>\exefs --out work\web-c0\exefs --game fefw

# 3. Lift all six modules to C++
powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\lift_all.ps1 -Jobs 8

# 4. Compile the lifted C++ to wasm64 objects
powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\compile_lifted_all.ps1 -Jobs 8

# 5. Build libnxrt.a + zstd + SDL3 for wasm64
powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\build_nxrt_wasm64.ps1 -Jobs 8

# 6. Compile the NVN/WebGPU front end (needs the deps fetched in step 5)
work\web-c0\venv\Scripts\python.exe web\c1\compile_nvn_web.py --jobs 8

# 7. Link work\web-c1\nxrt_lifted_boot.{html,js,wasm,data}
powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\run_nxrt_lifted_boot.ps1 `
  -SkipBuild -LinkOnly -RomfsDir <dump>\romfs
```

(If the SDK is not under `$env:EMSDK` / `%USERPROFILE%\emsdk`, pass `-Emsdk <folder>`
to the PowerShell scripts and set `$env:EMSDK` for the Python compilers.)

## Run

Double-click `play.bat` in the repo root, or:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\play_emblemweave.ps1 `
  -RomfsDir <dump>\romfs
```

The script starts the COOP/COEP server on `http://127.0.0.1:9390`, opens Chrome
with WebGPU and high-performance GPU flags, and relinks from existing objects if
the shell or presenter changed. Options: `-AutoStart` (skip the launcher via
`?autostart=1`), `-Port`, `-DebugPort`, `-Chrome`, `-Emsdk`, `-ProfileDir`,
`-RomfsDir`, `-Rebuild`. Query flags such as `?autostart=1`, `?skipmovie=1`,
`?autoa=1` work on the page URL.

Shader cache: the local server also serves `work\shaders\cache_web` at
`/__shadercache/`; populate it with the translated `.spv`/`.wgsl` cache (or copy
it from an existing build) to avoid missing shaders. The launcher's settings
modal (F1 / Menu) holds keyboard bindings, gamepad options, fullscreen, FPS
counter, TAAU toggle and the diagnostic log drawer.

## Notes

- Build order matters: step 5 creates the SDL3/zstd trees under
  `work\web-c1\cmake-runtime64\_deps` that step 6 includes.
- `web\c1\web.ini` is the default runtime config preloaded as `/tmp/nxrt-web.ini`
  (`max_seconds = 1800`, `astc_quality = uncompressed`, `stats_detail = 0`).
- The save tree is mirrored to IndexedDB (`emblemweave-saves`, key `current`) by
  `web\c2\save_persist.js`; `node web\c2\save_persist_test.mjs` runs the Node
  unit test.
- Lifted modules marked `NX_GUEST_PAGED` access guest memory through
  `engine/fefw-recomp/runtime/src/platform/web/platform_web.cpp`; the page loads
  the wasm through `web/c2/wasm_parts_pre.js`.
