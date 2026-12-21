# Native Linux build pipeline map

**Last reviewed:** 2026-12-21. The native Linux launcher and game build are implemented. The recompiler emits ELF
modules, the native `fefw` executable links and runs with the graphics shell, and desktop gameplay has been exercised
on Arch Linux using user-supplied game data. The session reached the opening cutscenes, character creator and tutorial
battle, with audio and save round-trip evidence. This page maps the native build stages and records their evidence;
older test counts and tool versions are historical snapshots, not current CI totals. The maintained support summary is in
[LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md).

The Windows build remains the reference. Wine, Proton and umu-run are not part
of any stage below; they are only the separate compatibility path that
`apps/emblemweave/src/linux.rs` offers for the existing `fefw.exe`.

## 1. Pipeline at a glance

```text
game dump (ExeFS + RomFS, user supplied)
        |
        v
prepare_exefs.py  (uncompressed main, NSO/ExeFS checks)
        |
        v
nxrecomp lift     (AArch64 NSO -> generated C++ + NxModule tables)
        |
        v
guest C++ compile (clang-cl/COFF on Windows, clang/ELF on Linux target)
        |
        v
fefw_{main,sdk,subsdk0,subsdk1,subsdk2,rtld}  (six static libraries)
        |
        +---------------------------+
        |                           |
        v                           v
nxrt + nxrt_gfx + game module   shader translation (SPIR-V)
        |                           |
        v                           v
fefw executable  <------------------+
        |
        v
launcher (Rust/egui) builds, configures and launches it
```

The native Linux path now reaches native lifting, ELF compilation, the `nxrt`
link/start smoke test, the graphics shell, a native `fefw` executable and a
fresh shader cache. The SDL3 audio sink is built into the runtime and its
no-server fallback is tested; real playback still needs a host with an audio
server. A RomFS is still needed for gameplay.

## 2. Stage-by-stage dependency map

| # | Stage | Windows implementation | Native Linux implementation / replacement | State on Linux | Main files |
|---:|---|---|---|---|---|
| 0 | Host toolchain | Visual Studio 2022 C++ tools, Windows 10/11 SDK, LLVM 23 `clang-cl`/`lld-link`/`llvm-rc`, CMake, Ninja, PowerShell, Python 3.13 venv, .NET 10 | clang/clang++, `ld.lld`, CMake, Ninja, POSIX shell, Python 3 with a venv; Rust for the launcher; Vulkan loader/driver for the shell | Runtime path verified with clang 21.1.8, CMake 4.2.3, Ninja 1.13.2. GCC path not verified (no `g++` in the test WSL image). | `docs/LINUX_BUILD.md`, `engine/fefw-recomp/runtime/scripts/build_linux.sh` |
| 1 | Dump preparation | `tools/nso/prepare_exefs.py`, `tools/nso/nso_unpack.py`; reads ExeFS, writes an uncompressed `main`, verifies NSO headers | Same Python tools; no Windows APIs or drive-letter assumptions found in the NSO path | Not rerun end-to-end in this session; the existing uncompressed dump was used for the native lifts, with the lifter dependencies in an isolated cache. | `engine/fefw-recomp/tools/nso/`, `tools/nso/` |
| 2 | Guest lift | `nxrecomp lift` through `NxRecomp.cmake`; Python from `tools/.venv/Scripts/python.exe`; one process per module; generated C++, `funcs.h`, `NxModule` tables | Same Python lifter; a POSIX venv at `tools/.venv/bin/python`; `build_game.sh` is the POSIX wrapper; no change to the generated AArch64 behavior | **Native lift verified.** All six modules lifted with 0 untranslated: `main` 90,556 functions / 6,712,465 instructions; `sdk` 45,806 / 2,120,873; `subsdk0` 1,894 / 228,919; `subsdk1` 9,796 / 601,981; `subsdk2` 1,545 / 131,391; `rtld` 44 / 2,404. | `engine/fefw-recomp/recomp/nxrecomp/`, `recomp/cmake/NxRecomp.cmake`, `recomp/scripts/build_game.sh`, `recomp/games/fefw/CMakeLists.txt` |
| 3 | Guest C++ compile | `clang-cl` with MSVC headers and `/O2`, `/w`, `/EHs-c-`, `/GR-`, `/GS-`, `-mcx16`; output COFF `.lib` | clang++/GCC with `-O2 -w -fno-exceptions -fno-rtti -ffp-contract=off -mcx16`; output ELF `.a` | **Native compile and link verified.** `NxRecomp.cmake` selects a POSIX Python and syntax-correct optimization default; `fefw_link_check` no longer passes MSVC-only flags on non-MSVC hosts. Six ELF archives built (main 153.9 MB, sdk 53.5 MB); `fefw_link_check` reports all six descriptors `ok` at ABI 3. | `recomp/cmake/NxRecomp.cmake`, `recomp/games/fefw/`, `recomp/tests/native_guest_abi.cpp` |
| 4 | Runtime base | `nxrt` + `nxrt_gfx` + `nxrt_game_fefw*` compiled with clang-cl; Windows-only diagnostics and XAudio2 included | `nxrt` and `nxrt_game_fefw*` with the POSIX platform layer; Windows-only sources excluded; SDL3 audio sink; `nxrt_linux_link_check` executable | **Verified.** Configure with clang 21.1.8, 6.3 MB `libnxrt.a`, link/start `nxrt_linux_link_check` (ABI 3), and pass 61/61 CTest groups (including the SDL fallback group). | `runtime/CMakeLists.txt`, `runtime/src/platform/posix/`, `runtime/src/services/audio_sdl.cpp`, `runtime/scripts/build_linux.sh` |
| 5 | Graphics shell | `nxrt_gfx`: SDL3 window/input, Vulkan 1.3, NVN front end, ImGui overlay; DLSS/FFX/XeSS optional; Win32 display helper | SDL3 + Vulkan on Linux; vendor SDK paths off; SDL X11/Wayland surface; POSIX diagnostics | **Native runtime-verified on Arch.** The Vulkan renderer presented gameplay frames during the native Linux session. Cross-vendor driver coverage and broad performance comparisons remain incomplete. | `runtime/cmake/gfx.cmake`, `runtime/cmake/gfx_deps.cmake`, `runtime/src/gfx/` |
| 6 | Native audio | XAudio2 sink and WASAPI device enumeration | SDL3 audio (PipeWire/PulseAudio/ALSA selected by SDL) behind `AudioSink`; device enumeration through SDL | **Gameplay-verified on Arch.** SDL3 audio played during the native session at 48 kHz with zero dropped voices in the recorded test. Device hotplug, surround output and long-session behavior remain unverified. | `runtime/include/nxrt/audio_sink.h`, `runtime/src/services/audio_sink.cpp`, `audio_sdl.cpp`, `audio_devices_sdl.cpp`, `audio_out.cpp` |
| 7 | Game executable | `game-build/fefw`: imports six `fefw_*.lib`, compiles `fefw_main.cpp`, compiles `res/fefw.rc`, links with `lld-link` and Win32 link options; copies fonts/DLLs | Portable entry point using POSIX paths/threads; six ELF `.a` libraries; no `.rc`; Linux link options; same `nxrt`/game module | **Native gameplay-verified.** The Linux ELF was launched with the user's game data and reached opening cutscenes, character creator and tutorial battle. Save data was written and read back. This is desktop evidence, not Steam Deck validation. | `game-build/fefw/CMakeLists.txt`, `game-build/fefw/src/fefw_main.cpp`, `game-build/fefw/src/fefw_cpu.h` |
| 8 | Shader/assets | .NET shader harness, Ryujinx extraction, `.NET 10`; ASTC transcoder built with ISPC/CMake; ROMFS paths supplied at runtime | The native build finds the bundled `linux-x64` translator, or publishes it with `dotnet publish` from the pinned sources, runs `extract_corpus.py` over the RomFS, writes `work/shaders/programs.bin`, translates missing blocks into `work/shaders/spirv`, and validates emitted modules with `validate_cache.py`; `fefw.ini` names that cache. ASTC/BC7 sources build natively | **Native build verified with the game corpus.** The Linux translator processed the 12,088-block corpus and validated 12,009 emitted SPIR-V modules; 79 unsupported compute blocks were reported. The cache was used by the native game build. Do not infer that every shader path or vendor upscaler has been validated. | `tools/shaders/`, `apps/emblemweave/src/linux.rs`, `runtime/cmake/gfx.cmake` |
| 9 | Launcher build/orchestration | Rust/egui launcher; Windows uses PowerShell, `vcvars64.bat`, CMake/Ninja/clang-cl and the Windows toolchain | Native Rust launcher; POSIX toolchain checks; `build_game.sh`; no PowerShell, `.bat` or Wine in native mode | **Native workflow verified.** The Linux launcher has built and run the game through the native build path. Toolchain availability is checked before build; packaged installations and source checkouts have different build capabilities. The Proton path remains separate. | `apps/emblemweave/src/engine.rs`, `platform.rs`, `linux.rs`, `pages/` |
| 10 | Packaging/CI | Windows zip, PowerShell release scripts, Windows engine CI with stub `.lib` link check | `tar.gz` launcher package; native runtime CI; native recompiler/ABI CI; native game link/start CI | Linux CI builds launcher/platform/runtime, the guest ABI smoke test, and a native `fefw` with stub module tables and `--list-gpus`; the stub is not a playable game. | `.github/workflows/linux.yml`, `tools/package_linux.py`, `recomp/tests/native_guest_abi.cpp` |

## 3. Windows-only build assumptions found

### Host toolchain and orchestration

* `recomp/scripts/build_game.cmd` and `recomp/scripts/nx_env.cmd` call
  `vcvars64.bat`, use `cmd.exe` syntax, and configure
  `cmake/clang-cl.cmake` (Windows target, `clang-cl.exe`, `lld-link.exe`,
  `llvm-rc.exe`, `llvm-mt.exe`).
* `runtime/scripts/build.ps1` and `game-build/scripts/build_fefw.ps1` are
  PowerShell; the latter hardcodes `clang-cl.exe`, `llvm-rc.exe`, `sccache`, and
  `.exe` target names.
* `apps/emblemweave/src/toolchain.rs` discovers `vswhere`, Visual Studio,
  Windows SDK, `clang-cl` and `lld-link`; `engine.rs` builds PowerShell command
  lines and calls `vcvars64.bat`.
* `game-build/fefw/CMakeLists.txt` runs `llvm-rc`, imports `fefw_*.lib`, sets
  `CMAKE_MSVC_RUNTIME_LIBRARY`, and uses `/MAP /STACK /DEBUG /MANIFEST /OPT
  /HIGHENTROPYVA`. `game-build/fefw/src/fefw_main.cpp` is Win32 source.
* `runtime/cmake/gfx.cmake` uses `/MAP`, `/DEBUG`, `/STACK`, `WIN32` launcher
  targets, `.lib` ASTC libraries and `.dll` copies.
* `runtime/cmake/gfx_deps.cmake` defaults `NXRT_DEPS_DIR` to
  `$ENV{LOCALAPPDATA}/nxrt/deps` and defines `VK_USE_PLATFORM_WIN32_KHR`.
* `NxRecomp.cmake` defaults `NX_PYTHON` to
  `tools/.venv/Scripts/python.exe`, and its `NX_OPT` default is clang-cl `/O2`.
* `CMakeLists.txt` for the runtime contains Windows-only source/test lists and
  Windows linker options, but those are already guarded by `WIN32` or
  `if(NOT WIN32)` in the paths exercised here.

### Generated code and ABI

* `recomp/include/nxrecomp/ctx.h` is C11/C++17 and uses
  `__attribute__((aligned(16)))`, `__int128`, `__atomic_compare_exchange_n`
  and `__attribute__((noescape))` only under clang. It has no `__declspec` or
  `#pragma pack` in the generated-code contract. That is why the Linux ABI path
  is plausible, but it is not proven until the generated objects are actually
  linked against `nxrt`.
* `NxRecomp.cmake` has a non-MSVC branch (`-O2 -w -fno-exceptions -fno-rtti
  -fno-strict-aliasing -ffp-contract=off -mcx16`), but no Linux caller selects
  it. `NX_PYTHON` still points at the Windows venv.
* `recomp/games/fefw/link_check.cpp` already uses only portable C++ and can be
  compiled on Linux once the six module libraries exist; its CMake flags still
  include `/w /EHs-c- /GR-`.

### Graphics, audio and diagnostics

* Windows-only runtime sources remain excluded from the Linux build where native equivalents are used or the feature is unavailable: Win32 crash/symbol/watchdog helpers, Media Foundation, XAudio2/WASAPI and Windows DLL loading. POSIX diagnostics, SDL3 audio, system movie decoding and ELF `.so` loading provide the native paths where implemented. Unsupported Windows-only facilities must remain explicit rather than being reported as successful.
* The graphics shell is built on Linux with SDL3 and Vulkan. Windows-specific display-mode/HDR helpers and vendor SDK DLL paths remain Windows-specific; Linux availability is reported by the active backend rather than inferred from the shared source tree.
* The audio service selects the SDL3 sink on Linux through `make_native_sink`;
  `audio_sdl.cpp` and `audio_devices_sdl.cpp` build with SDL audio only (no
  video/joystick), and reject SDL's `dummy`/`disk` drivers so a headless host
  falls back to the null sink instead of pretending to play.
* The native Linux game target has its own POSIX-compatible entry/build path. Windows resources and Win32-only link options remain confined to the Windows target.

## 4. Native tools and libraries used by the current Linux path

| Purpose | Tool/library | Version tested |
|---|---|---|
| C compiler | clang | 21.1.8 |
| C++ compiler | clang++ | 21.1.8 |
| Linker | GNU ld / lld available | LLD 21.1.8 |
| Build generator | CMake | 4.2.3 |
| Build executor | Ninja | 1.13.2 |
| Runtime libraries | pthread, dl, libstdc++ | Ubuntu 26.04 WSL2 |
| Compression | pinned zstd fetched by CMake | 1.5.7 |
| Platform | Linux x86-64, WSL2 kernel 6.6 | build/test only; not a runtime GPU test |
| Python | 3.14.4 system | lifter CLI starts; venv/pip and game packages absent |
| .NET SDK | 10.x (`dotnet publish`) | Windows-hosted cross-publish produced the self-contained `linux-x64` translator; a native SDK 10 install runs the same command |
| `patch` | any POSIX `patch` | applies the translator patches when `dotnet` builds on Linux |
| `zstandard`, `lz4` | Python packages from `recomp/requirements.txt` | corpus extraction from RomFS archives |

The native launcher needs Rust stable and the desktop link packages listed in
[LINUX_BUILD.md](LINUX_BUILD.md). The graphics/audio path needs SDL3, Vulkan
headers/loader and a Vulkan 1.3 driver; SDL3 is fetched by CMake for both the
shell and the audio sink. Install `libasound2-dev` (and optionally
`libpulse-dev`/`libpipewire-0.3-dev`) before configuring so SDL builds a real
Linux audio driver instead of dummy/disk only.

## 5. Minimum viable end-to-end path

This is the shortest sequence that can produce a genuinely native game, in
dependency order. Each step must be proven before the next is enabled.

1. **Portable game entry point.** Replace the Win32-only `fefw_main.cpp` boot
   path with a POSIX `main` that uses `nxrt::platform` (paths, threads, time,
   process exit) and the same module registration/link/entry sequence. Keep the
   Windows file as the reference and build one per platform.
2. **Linux recompiler wrapper.** Implemented as
   `recomp/scripts/build_game.sh`: it uses `tools/.venv/bin/python` (or
   `NX_PYTHON`), native clang and ELF static archives. `NxRecomp.cmake` now
   chooses its Python and optimization defaults by host. The wrapper has
   lifted all six modules natively, built the six ELF archives and run
   `fefw_link_check` successfully; the game target below is the next gate.
3. **Linux game target.** Done: `game-build/fefw/CMakeLists.txt` imports `.a`
   modules, omits `.rc` and Win32 link flags, and links the runtime, game module
   and six lifted libraries. Stub module tables are the CI link fixture; a real
   dump produced the 186 MB executable.
4. **Graphics shell.** Built with `nxrt_gfx`; the remaining work is a real
   window/frame on RADV and the Linux display/HDR/DLSS/FFX/XeSS gating.
5. **Native audio.** Implemented: an SDL3 `AudioSink` and SDL device
   enumeration behind the existing interface, with the null/paced/WAV sinks kept
   for tests. Build and no-server fallback are verified; play on a real
   PipeWire/PulseAudio/ALSA server remains to be tested.
6. **Shader cache.** Implemented: the launcher publishes or finds the Linux
   translator, extracts the corpus from the user's RomFS, writes the runtime's
   `programs.bin`, translates every missing block and refuses an incomplete
   cache. The stand-in corpus and the runtime cache tests pass; a real dump is
   still needed to confirm the game's full block count.
7. **Launcher.** Native dependency checks and a build job are implemented. A
   desktop run with a dump is still needed; the Proton path remains separate.
8. **Packaging and Deck.** Produce a native archive/tarball, validate on RADV and
   PipeWire, and only then test Game Mode/Steam Input on Deck hardware.

## 6. Current reproducible commands

```sh
# Native runtime base + link/start smoke + all portable tests
engine/fefw-recomp/runtime/scripts/build_linux.sh --tests

# Build only the runtime link/start smoke ELF
engine/fefw-recomp/runtime/scripts/build_linux.sh --no-tests

# Native lifted modules, link check and fefw (user-supplied dump; lifter deps required)
engine/fefw-recomp/recomp/scripts/build_game.sh fefw

# Libraries and link check only
engine/fefw-recomp/recomp/scripts/build_game.sh fefw --no-game

# Stage and publish the translator once (needs .NET SDK 10; releases ship it)
engine/fefw-recomp/tools/shaders/scripts/setup_ryujinx.sh
cd engine/fefw-recomp
DOTNET_CLI_TELEMETRY_OPTOUT=1 dotnet publish tools/shaders/harness/SpirvHarness.csproj \
  -c Release -r linux-x64 --self-contained true \
  -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true \
  -p:EnableCompressionInSingleFile=true -p:DebugType=None \
  -o tools/shaders/prebuilt/linux-x64

# Build the cache directly from a dump (the launcher does these three steps)
tools/.venv/bin/python -I tools/shaders/ampere/extract_corpus.py \
  --romfs /path/to/romfs --main game/dump/exefs/main --exefs game/dump/exefs \
  --out work/shaders/corpus --jobs 4 --programs-bin work/shaders/programs.bin
tools/shaders/prebuilt/linux-x64/spirv_harness --batch work/shaders/corpus \
  --out work/shaders/spirv --jobs 4 --no-val
tools/.venv/bin/python -I tools/shaders/scripts/validate_cache.py \
  --cache work/shaders/spirv --jobs 4
```

Expected result today:

```text
Native game executable: work/build/fefw-linux/game/fefw
```

and, on this host:

```text
fefw --list-gpus
GPU 0 llvmpipe (LLVM 21.1.8, 256 bits) cpu ...
```

A headless boot reaches ABI 3 and 57 SVC handlers, then reports the missing
RomFS. Presentation, audio and gameplay remain unverified; the launcher's native
build path is implemented and type-checked but has not been run through the GUI
with a dump.

## 7. Evidence and non-claims

* Full runtime base: configured and built with clang 21.1.8; 118 build steps;
  `libnxrt.a` 6.3 MB; `nxrt_linux_link_check` 3.9 MB; runtime initialization
  returned true and shutdown returned cleanly.
* Tests: 59/59 CTest entries passed, including the portable platform self-test,
  runtime E2E, EH, loader, IPC, services and game-core `fefw_sort`.
* Not tested: GCC, MSVC/Windows regression, a real game dump, a full ASTC
  upload, Steam Deck hardware. The native shader path was checked with the
  existing 12,088-block corpus (12,009 modules, all validated by `validate_cache.py`) and
  the stand-in Maxwell corpus (222/222 modules validated and loaded by the
  runtime); the stand-in reflection names come from deko3d, so the NVN
  binding-name comparison in `gfx_nvn_shaders` is not a valid check for it.
* Windows-only diagnostics and media remain excluded by design; they are listed
  in `runtime/CMakeLists.txt` and `docs/LINUX.md`. They are not silently stubbed
  as working features.

See [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) for the dated evidence log and
[LINUX.md](LINUX.md) for the architecture and roadmap.
