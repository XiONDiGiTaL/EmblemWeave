# Native Linux build and validation

> **Read this if** you are building the native Linux launcher or engine yourself. For how the pipeline fits together, see [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md); for player installation, see [LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md).

This page provides developer build commands for the native Linux launcher and engine. Use a writable build directory outside the source tree. The support and validation boundaries are summarized in [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md); the stage-by-stage dependency map is [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md).

## 1. Host requirements

Set a build root outside the repository before running the commands below:

```bash
export BUILD_ROOT="${BUILD_ROOT:-$HOME/.cache/emblemweave-build}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$BUILD_ROOT/cargo-target}"
mkdir -p "$BUILD_ROOT"
```


* Ubuntu 26.04 (tested), Ubuntu 24.04 or Debian 13 should work with the same package names.
* x86-64. AArch64 is not claimed.
* For the platform layer: no GPU is required. For the engine: a Vulkan 1.3 driver (Mesa RADV, NVIDIA, Intel).
* For Proton mode: a real Steam installation with the Proton Hotfix installed. WSL is not a supported host for it.

## 1.1 Arch Linux

Arch reports different package names, and the distribution's `rust` package is split from `rustup`. Install the set
below on a fresh Arch system; nothing here needs the AUR.

```bash
sudo pacman -S --needed clang lld cmake ninja pkg-config vulkan-icd-loader vulkan-headers \
                   vulkan-radeon spirv-tools sdl3 libpipewire alsa-lib python python-pip dav1d \
                   git tar zip unzip glibc zlib
# the launcher links X11, Wayland and the GL stack:
sudo pacman -S --needed libxkbcommon wayland libx11 libxcursor libxi libxrandr mesa
# Rust, without root, into ~/.cargo:
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
```

`vulkan-radeon` is the open driver for AMD cards (RADV); `spirv-tools` provides `spirv-val`, which the shader-cache
validation step requires. The header package is `vulkan-headers` (there is no `libvulkan-dev`).

One Arch detail matters when you build in a checkout that was copied from Windows:

Keep generated files outside the source tree where practical. If an existing checkout contains build-directory symlinks, inspect them before building and set the build output variables explicitly.

A native Linux desktop build and gameplay run have been recorded; see [the validation record](evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md).
The 0.1.48 development tree built the same way and ran in WSL2 on software Vulkan (`llvmpipe`); that run records
startup, title and the start of the save load, but no gameplay: [WSL runtime evidence, 2026-12-26](evidence/0.1.48/NATIVE_LINUX_WSL_RUNTIME_EVIDENCE.md).

## 2. Dependency manifest

| Package | Why | Upstream license |
| --- | --- | --- |
| `clang`, `lld` | C/C++ compiler and linker for the runtime | Apache-2.0 WITH LLVM-exception |
| `cmake` (≥ 3.25) | build configuration | BSD-3-Clause |
| `ninja-build` | build executor | Apache-2.0 |
| `pkg-config` | library discovery for SDL3 and friends | GPL-2.0-or-later (pkgconf: ISC) |
| `libvulkan-dev` | Vulkan headers and loader soname | Apache-2.0 / MIT |
| `libzstd-dev`, `zlib1g-dev` | shader pack and RomFS compression | BSD-3-Clause / Zlib |
| `dav1d` 1.x (`libdav1d-dev` on Debian/Ubuntu releases that ship dav1d 1.x; Ubuntu 22.04's package is 0.9.2 / `libdav1d.so.5`, so build dav1d 1.x there) | system AV1 decoder linked by the native Linux game build | BSD-2-Clause |
| `libsdl3-dev` (optional; CMake can fetch) | window, gamepad, Vulkan surface | Zlib |
| `libpipewire-0.3-dev`, `libasound2-dev` | audio backend (P4) | MIT / LGPL-2.1 |
| `libavcodec-dev`, `libavformat-dev`, `libavutil-dev`, `libswresample-dev` | video/audio decode path (P4) | LGPL-2.1-or-later |
| `rustup` + stable Rust | launcher | MIT / Apache-2.0 |
| `dotnet-sdk-10.0` (optional) | shader translator from source; releases ship a prebuilt ELF | MIT |
| `patch` | applies the translator's patches when it is published on Linux | GPL-3.0-or-later |

The native shader-cache build also needs `spirv-val` from the Vulkan SDK or the `spirv-tools` package. It is
discovered through `SPIRV_VAL`, `NXRT_SPIRV_VAL`, `VULKAN_SDK`, or `PATH`; the cache validation step fails rather than
skipping validation when it is unavailable.

`libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`, `libxcursor-dev`, `libxi-dev`, `libxrandr-dev`,
`libegl1-mesa-dev`, `wayland-protocols` are needed to **link** the launcher on a desktop; they are not needed for
`cargo check`.

Install:

```bash
sudo apt update
sudo apt install -y clang lld cmake ninja-build pkg-config \
                    libvulkan-dev libzstd-dev zlib1g-dev spirv-tools dav1d \
                    libsdl3-dev libpipewire-0.3-dev libasound2-dev
# desktop link only:
sudo apt install -y libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
                    libxi-dev libxrandr-dev libegl1-mesa-dev wayland-protocols
```

## 3. Platform layer: build, test, probe

Build outside the repository so no artifact lands in the tree:

```bash
W=$PWD/engine/weavecore/runtime
cmake -S "$W" -B "$BUILD_ROOT/platform" -G Ninja \
      -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
      -DCMAKE_BUILD_TYPE=Release
cmake --build "$BUILD_ROOT/platform"
ctest --test-dir "$BUILD_ROOT/platform" --output-on-failure
```

Expected: `1/1 Test #1: platform ... Passed`. The platform-only build prints
`nxrt: platform layer only (.../src/platform/posix)`.

### 3.1 Full runtime base and native link/start smoke

`build_linux.sh` configures the full portable runtime with CMake/Ninja, builds
`nxrt_linux_link_check`, runs it, then builds and runs the tests. The smoke ELF
forces the runtime through the linker and starts `nxrt::init()`; it is **not a
game** (no graphics shell, dump or guest code). It does link the SDL3 audio sink,
so the runtime build now needs SDL3's Linux audio development headers.

```bash
cd engine/weavecore/runtime
bash scripts/build_linux.sh --tests
```

Use `--no-tests` for only the runtime and link check, or
`--build-dir "$BUILD_ROOT/runtime"`. Historical WSL2 Ubuntu 26.04 reference run (tool versions and counts are a dated snapshot, not minimum requirements):
clang 21.1.8, CMake 4.2.3 and Ninja 1.13.2:

```text
nxrt_linux_link_check: runtime linked and initialized (recomp/include/nxrecomp/ctx.h, ABI version 3)
100% tests passed, 0 tests failed out of 61
```

That command validates the portable runtime link/start smoke target only; it is not the native game executable.
The complete native game build and launcher workflow are covered in section 3.2 and in
[LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md).

Audio uses SDL3, which selects PipeWire, PulseAudio or ALSA at run time; `libasound2-dev` is enough to build a working ALSA driver, and the audio-only SDL
configuration does not need X11/Wayland headers. The sink is selected with
`[audio] sink=auto` (or `sdl` explicitly), `[audio] device=default` and
`[audio] channels=2` (or `6`); see the Audio rows of
[runtime/docs/CONFIG.md](../engine/weavecore/runtime/docs/CONFIG.md). On a
host with no audio server the engine logs `audio: no audio output device: using
the null sink (no sound)` and keeps running. Live SDL3 playback was also
verified during native Arch Linux gameplay at 48 kHz with zero dropped voices
in the recorded session. Hotplug, surround output and long-session behavior
remain separate validation tasks.

### 3.2 Native lifted modules and link check

The recompiler is the same Python lifter the Windows build uses. On Linux,
`recomp/scripts/build_game.sh fortunesweave` configures CMake/Ninja with native clang,
lifts the user's own NSOs into `work/lift/fortunesweave`, compiles the generated C++ into
ELF static archives, then builds and links the native `weavecore` executable. It is
the POSIX counterpart of `build_game.cmd`; it does not call `vcvars64.bat`,
PowerShell, clang-cl, Wine or Proton.

The launcher prepares the lifter's Python packages automatically in its managed environment at
`{data}/tools/pyenv` (capstone, lz4, zbic and zstandard from SHA-256-verified wheels; when the host has no
usable Python 3.10+ the launcher downloads its pinned Python 3.12 runtime). No manual Python, pip or
`python3-venv` setup is required. For a manual build outside the launcher, point `NX_PYTHON` at an interpreter
that has `recomp/requirements-player.txt` installed (creating a local venv with `python3-venv` is one option):

```bash
python3 -m venv engine/weavecore/tools/.venv
engine/weavecore/tools/.venv/bin/pip install -r engine/weavecore/recomp/requirements-player.txt
export NX_PYTHON="$PWD/engine/weavecore/tools/.venv/bin/python"
```

With the user's dump at `engine/weavecore/game/dump/exefs/{main,sdk,subsdk0,subsdk1,subsdk2,rtld}`:

```bash
engine/weavecore/recomp/scripts/build_game.sh fortunesweave
```

The script defaults to `work/build/weavecore-linux`, builds all six module libraries,
runs `fortunesweave_link_check`, and then builds the native executable at
`work/build/weavecore-linux/game/weavecore`. The link check prints each `NxModule`
descriptor; it does **not** run game code. Use `--no-link-check` for only the
libraries, `--no-game` for the libraries and link check, or set `NX_PYTHON`,
`NX_BUILD`, `NX_GAME_BUILD`, `NX_JOBS`, `WEAVECORE_GEN` or `WEAVECORE_LIFT_JOBS` to
override the defaults.

The launcher uses this same script. On Linux, **Build the game** detects clang,
CMake and Ninja; it provisions the Python packages automatically (reusing an
existing `tools/.venv` or the launcher-managed `{data}/tools/pyenv` that passes
the health check, or creating and verifying the managed environment), sets
`NX_PYTHON` to that interpreter, runs the script and then writes a native run
configuration with real Linux paths. Without a dump the build cannot start; CI
exercises the executable link and `--list-gpus` with empty fixture archives.

After the executable links, the same job builds the shader cache. It uses
`tools/shaders/prebuilt/linux-x64/spirv_harness` when the release or a previous
build put it there; otherwise it stages the pinned Ryujinx sources with
`tools/shaders/scripts/setup_ryujinx.sh` and publishes the self-contained ELF
with `dotnet publish`. It then runs `tools/shaders/ampere/extract_corpus.py`
against the RomFS and prepared ExeFS, writes `work/shaders/programs.bin`, and
translates every missing block into `work/shaders/spirv`. The stage fails if a
block has neither a `.spv` nor a translator result, because a partial cache
presents black frames; `results.tsv` is the report. The cache is reused when its
`.romfs` stamp still names the same RomFS, so a rebuild translates only what is
missing.

A packaged install carries the engine executable, the shader extractor and the published
translator, but not the recompiler's sources. There **Build the game** runs the shader half only:
the five stages that compile the game report as skipped with the engine they would have produced,
then the corpus is extracted, the cache translated and the whole cache validated. The same job
runs without the window:

```bash
./EmblemWeave --build-shaders                    # the saved game
./EmblemWeave --build-shaders --game /dumps/131072
```

It prints each stage result and exits 0 only when the cache is complete and validated. Without a
built engine beside it, or without the extractor, the validator and the translator, it says which
of them is missing instead of starting.

**Play** on a freshly extracted package does the same work once, before the first start: it writes
the uncompressed `main` the engine reads and translates the dump's shaders into
`work/shaders/spirv`, then starts the game by itself. The steps show in the Activity panel, and a
later press of Play starts at once because the cache is complete. `--play` runs the same
preparation when it is needed, before it starts the game, and prints the same report lines.

The Windows build and the Proton path are unchanged.

### 3.3 Shader cache on its own

The launcher performs these steps; for a direct build or diagnosis, run them by
hand after staging the translator:

```bash
cd engine/weavecore
tools/shaders/scripts/setup_ryujinx.sh
DOTNET_CLI_TELEMETRY_OPTOUT=1 dotnet publish tools/shaders/harness/SpirvHarness.csproj \
  -c Release -r linux-x64 --self-contained true \
  -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true \
  -p:EnableCompressionInSingleFile=true -p:DebugType=None \
  -o tools/shaders/prebuilt/linux-x64

${XDG_CONFIG_HOME:-$HOME/.config}/EmblemWeave/tools/pyenv/bin/python -I tools/shaders/ampere/extract_corpus.py \
  --romfs /path/to/romfs --main game/dump/exefs/main --exefs game/dump/exefs \
  --out work/shaders/corpus --jobs 4 --programs-bin work/shaders/programs.bin
tools/shaders/prebuilt/linux-x64/spirv_harness --batch work/shaders/corpus \
  --out work/shaders/spirv --jobs 4 --no-val
${XDG_CONFIG_HOME:-$HOME/.config}/EmblemWeave/tools/pyenv/bin/python -I tools/shaders/scripts/validate_cache.py \
  --cache work/shaders/spirv --jobs 4
```

`work/shaders/programs.bin` is the runtime's program list for
`--prepare-shaders`; `work/shaders/spirv/results.tsv` is the translator's
per-block report. The launcher writes the cache path into the run configuration,
and the runtime finds `programs.bin` beside that cache folder.
The validation step runs `spirv-val --target-env vulkan1.3` over every emitted
module and fails on missing, extra, invalid, or duplicate modules. It finds
`spirv-val` through `SPIRV_VAL`, `NXRT_SPIRV_VAL`, `VULKAN_SDK`, or `PATH`;
pass `--spirv-val` when it is elsewhere. The native launcher runs the same
validator after translating, so a cache build cannot silently fall back to a
sample.
The stand-in corpus check (`tools/shaders/corpus/sascha_dksh`) translated 289
programs / 222 distinct blocks; all 222 modules passed `spirv-val`, and the
runtime's `gfx_nvn_program` group loaded the generated cache 10/10. The same
ELF also translated the existing 12,088-block corpus into 12,009 modules (79
unsupported compute blocks); all 12,009 modules passed the full `spirv-val`
run.

Run the diagnostic:

```bash
"$BUILD_ROOT/platform"/nxrt_linux_probe
```

Expected shape (the device differs by host):

```
nxrt linux probe
kernel: Linux ... x86_64
page size: 4096
cores: 8 physical, 16 online
config root: $XDG_CONFIG_HOME/EmblemWeave (or ~/.config/EmblemWeave when unset)
cache root: $XDG_CACHE_HOME/EmblemWeave (or ~/.cache/EmblemWeave when unset)
vulkan loader: libvulkan.so.1 opened
loader api version: 1.4.341
vulkan devices: 1
  [0] <device> | discrete | api 1.3.xxx | driver 0x... | vendor 0x... device 0x...
```

Exit codes: `0` loader and at least one device, `1` loader but no device, `2` loader missing, `3` instance/entry
points failed.

### 3.4 Graphics tests: a validation layer and a video-capable SDL3

`scripts/build_linux.sh` configures the runtime with `-DNXRT_BUILD_GFX=OFF`, so no graphics test is in its run. If you build the graphics targets yourself (`nxrt nxrt_gfx nxrt_tests nxrt_gfx_tests`), the graphics groups in `tests/gfx` need two host pieces that a plain install does not have:

* **The Khronos validation layer.** Many `gfx_*` and `gfx_nvn_*` tests assert `validation_enabled()`. Without `VK_LAYER_KHRONOS_validation` they log `gfx: validation requested but VK_LAYER_KHRONOS_validation is not installed (Vulkan SDK): continuing without` and the group fails. On Arch: `sudo pacman -S --needed vulkan-validation-layers` (Ubuntu: `vulkan-validationlayers`). The layer appears in `/usr/share/vulkan/explicit_layer.d`; the Mesa device-select layer alone is not enough.
* **SDL3 built with video support.** The window, present and pacing tests stop at `SDL_Init failed: SDL not built with video support`, which a build made with `-DSDL_VIDEO=OFF` cannot avoid. Build SDL3 with its video backends, and run these tests in a desktop session.

Measured on Arch Linux x86-64, 2026-12-13, with the graphics targets built and the two pieces above missing: 134 of 153 groups passed. The 13 failures were all in that graphics set, and their messages name the two causes above. The six `launcher_*` groups report Not Run in the same run, because their test binary (`mpr_launcher_tests`) includes `windows.h` and cannot be built on Linux.

## 4. Launcher: type-check and build

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
source ~/.cargo/env
rustup target add x86_64-unknown-linux-gnu      # native; harmless if already present
CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
  cargo check -p emblemweave --target x86_64-unknown-linux-gnu
```

Expected: `Finished dev profile ...`, exit 0. This is verified on Ubuntu 26.04 with rustc 1.100.0.

Link and run (verified under WSLg, debug profile):

```bash
CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
  cargo build -p emblemweave --target x86_64-unknown-linux-gnu
"$CARGO_TARGET_DIR"/x86_64-unknown-linux-gnu/debug/EmblemWeave
```

On WSLg the window opened on both backends. If the default GL stack prints `ZINK: failed to choose pdev`, force the
software renderer or X11:

```bash
LIBGL_ALWAYS_SOFTWARE=1 MESA_LOADER_DRIVER_OVERRIDE=llvmpipe ./EmblemWeave   # llvmpipe
unset WAYLAND_DISPLAY DISPLAY=:0 ./EmblemWeave                              # force X11
```

This WSLg window smoke test is not a gameplay test. Separately, the native Linux launcher has been exercised on an
Arch desktop with the user's dump: Build/Play prepared and launched the ELF game, and the session reached opening
cutscenes, character creator and tutorial battle. A machine without the native build toolchain can still use an
already packaged native engine; Proton remains an optional, separate Windows-engine compatibility path.

## 5. Release archive: build, package, verify

The release build is the same command at `--release`; packaging is one script. Verified on Ubuntu 26.04
(rustc 1.100.1, clang 21.1.8, CMake 4.2.3, Ninja 1.13.2):

```bash
cargo build -p emblemweave --release --locked --target x86_64-unknown-linux-gnu
file target/x86_64-unknown-linux-gnu/release/EmblemWeave
# ELF 64-bit LSB pie executable, x86-64 ... dynamically linked
VERSION=0.1.47
python3 tools/package_linux.py \
  --version "$VERSION" \
  --native \
  --launcher target/x86_64-unknown-linux-gnu/release/EmblemWeave \
  --engine /path/to/engine/weavecore \
  --out-dir target/pkg-linux \
  --sums target/pkg-linux/SHA256SUMS
(cd target/pkg-linux && sha256sum -c SHA256SUMS)
```

`--engine` is optional. Without it the archive is launcher-only, and CI uses that form because a public runner has no
user dump, lifted modules or translated shader cache to package. A machine with those inputs can create the playable
native package by passing both `--native` and `--engine`. The packager refuses a native engine whose ELF does not link
`libdav1d.so`, because Fortune's Weave's Obelisk Chamber crashes when its AV1 movie cannot open (#177); rebuild the
engine with `recomp/scripts/build_game.sh fortunesweave` after installing the dav1d development package. The archive always
carries the native launcher, `LICENSE`, `README-LINUX.txt`, the docs and the upscaler presets; an engine-backed archive
also carries the Proton Play test at
`tools/proton_validation.sh` (mode `0755`, and `verify_archive.py` requires it).

The launcher-only archive's name ends in `-launcher` on purpose: a package built here without `--engine` is not a
game, and the artifact is named so nobody downloads it expecting one. It also carries no `recomplauncher.json`:
without an engine it cannot run, so RecompLauncher must not treat it as an installable backup. Only the engine-backed
form of this archive carries the RecompLauncher manifest. Verified for 0.1.43 with `--engine`: 213 files in 29
folders, 110 MB; `ldd` lists only `libc`, `libm` and `libgcc_s` with no
unresolved entries; the launcher extracts with mode `0755`; two independent runs produced the identical SHA-256
`976ae8cbeb552f0dc59f8a4567d2e9891e565c406dfd5e42e4a6e66bb108bf1c`, because the tar is written with a fixed
`SOURCE_DATE_EPOCH`. Packaging on a Windows filesystem is not equivalent: NTFS reports `0666` for the launcher and
the archive loses its executable bit, which is why `pack()` sets that entry's mode explicitly.

Test the archive from a fresh extraction, never from the build folder:

```bash
mkdir -p ~/fresh && tar -xzf EmblemWeave-v0.1.47-linux-x64.tar.gz -C ~/fresh
~/fresh/EmblemWeave-v0.1.47-linux-x64/EmblemWeave
```

A fresh extraction adopts portable mode on first run: it writes `portable.txt` and keeps `data/` (config, logs,
saves) beside the launcher, so the folder can be moved as one piece. A normal window close exits 0 and leaves
`data/config.json` behind; the extracted copy also writes `data/engine.txt` naming the bundled engine folder, which
is how Play finds it without a build step.

## 6. Proton compatibility mode

The native Linux launcher now starts `weavecore.exe` itself through the first runner it finds: Steam's Proton
(Experimental, else the newest numbered Proton), then `umu-run`, then `wine`. The run configuration is written
with `Z:` paths, `STEAM_COMPAT_MOUNTS` is set for dumps outside the Steam Linux Runtime's shared folders, and
**Add to Steam** on Overview writes a non-Steam shortcut that Steam starts with Proton. This code is build-verified
on Linux but has not been runtime-verified on a real Steam installation; see
[LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md).

Use the Proton that Steam installed; do not copy or rebuild it. In Steam:

1. Add the Windows launcher (`EmblemWeave.exe`) as a non-Steam game, or launch the installed build if it is already in
   the library.
2. Properties → Compatibility → Force the use of a specific Steam Play compatibility tool → **Proton Hotfix**.
3. Launch from the library. No terminal is required.

The manual equivalent, for diagnosis only, needs the variables Steam sets:

```bash
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$HOME/.steam/steam"
export STEAM_COMPAT_DATA_PATH="$HOME/.steam/steam/steamapps/compatdata/<appid>"
export STEAM_COMPAT_APP_ID=<appid>
"$HOME/.steam/steam/steamapps/common/Proton Hotfix/proton" run /path/to/EmblemWeave.exe
```

Notes:

* `proton` expects the Steam Linux Runtime (pressure-vessel); outside Steam it exits or hangs during prefix setup.
* `PROTON_LOG=1` writes a log; `PROTON_LOG_DIR` chooses the directory.
* Wine's XAudio2 and Media Foundation are what make audio and cinematics work in this mode. DXVK/VKD3D are not used by
  EmblemWeave's Vulkan renderer.
* This path has **not** been verified in this workstream: no run through a real Steam installation exists yet.
  `tools/proton_validation.sh` is the test that closes it: one desktop session that records `emblemweave.ini`, the
  first-frame line from `weavecore.log` and a save round-trip. [PROTON_VALIDATION.md](PROTON_VALIDATION.md) is the
  checklist a tester follows.

## 7. Troubleshooting

| Symptom | Check |
| --- | --- |
| `no Vulkan loader found` | `ldconfig -p \| grep libvulkan.so.1`; install `libvulkan1` |
| Loader present, no device | `vulkaninfo --summary`; install the Mesa/NVIDIA ICD for the GPU |
| Probe reports llvmpipe only | The host has no GPU driver; software Vulkan is not a gameplay target |
| Native game configure stops for missing system dav1d | Install a dav1d 1.x development package (`dav1d` on Arch, `libdav1d-dev` on newer Debian/Ubuntu; Ubuntu 22.04's `libdav1d-dev` is 0.9.2 and links `libdav1d.so.5`, so build dav1d 1.x and pass `-DNXRT_DAV1D_INCLUDE_DIR=... -DNXRT_DAV1D_LIBRARY=...`); check `pkg-config --modversion dav1d` |
| `cargo check` fails on a system library | Install the desktop `-dev` packages above; check `pkg-config --modversion xkbcommon` |
| Proton prefix hangs | Expected outside Steam; use a real Steam installation |
| CMake reports Windows-only flags | Use `recomp/scripts/build_game.sh` or the launcher's native build; the game CMake selects ELF archives and Linux link flags when `WIN32` is false |
| Native build stops on `No module named 'lz4'` | Press Repair on Requirements (or run `EmblemWeave --provision-zbic`) so the launcher rebuilds its verified Python environment; for a manual build outside the launcher, set `NX_PYTHON` to an interpreter with `recomp/requirements-player.txt` installed (section 3.2) |

## 8. What is deliberately not here

No Proton fork, no bundled Wine, no DXVK/VKD3D dependency, no second engine, no launch script that hides a failure.
The native path builds from the user's dump; no game code, NSO, RomFS or shader corpus is committed or uploaded. The
remaining limitations include third-party Linux code-mod gameplay, broader test-tool coverage, the typewriter probe,
guest SEH and expanded audio-device validation. Windows DLLs remain unsupported by the native Linux loader; native
ELF `.so` loading is implemented. See [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md).
