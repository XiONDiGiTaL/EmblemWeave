# Linux, SteamOS and the Steam Deck

**Status: native launcher, native runtime, graphics shell, SDL3 audio, native shader translation, a native `fefw` link/start and an optional handheld/controller-first launcher mode, experimental.**
EmblemWeave builds and runs as a native Linux launcher and starts the Windows engine through Proton, `umu-run` or
Wine. The portable runtime base builds, links, starts and passes its tests natively; the graphics shell and SDL3
audio sink are built, and a native `fefw` executable links and starts headlessly. Real GPU presentation, audio
playback with a live server and gameplay were verified later: the native engine presented frames on 2026-12-12 and
played through the opening cutscenes, the character creator and the tutorial battle on that day
([LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md#2026-12-12-arch-linux-desktop-native-build-first-real-frames-and-the-host-import-limit)).
The native runtime loads ELF `.so` code mods from `exefs/` and `lib/`; when a package has both a `.so` and a `.dll`,
the `.so` is selected and the Windows artifact is kept but not loaded. Windows `.dll` code mods remain unsupported on
their own by the native runtime. Trinity's `trinity-compat` inspector (bundled with the launcher and rebuilt for this
change) reports platform, architecture, portability and the selected artifact, and Trinity's `ports/` provides eight
real mods rebuilt from source against its POSIX Win32 shim. Loader-level integration tests use real ELF fixtures and
the synthetic-host port harness entered all eight ports, but a real gameplay session with a third-party Linux mod has
not yet been verified. The Linux launcher package bundles the native x86-64 Trinity Core as
`TrinityCore/lib/libTrinity.so` and the launcher embeds the same ELF payload;
on first start it installs or repairs `<profile>/play/mods/TrinityCore/lib/libTrinity.so`,
which is the authoritative copy the runtime resolves. No separate Trinity
download, root access or internet connection is needed for normal use; the
Mods page reports the installed release and NXP ABI separately and can stage
verified updates for the next launcher restart. Mods that use hook sites still require a game rebuild. Steam Deck hardware is untested, and
Linux release archives remain labeled experimental. The current evidence and exact verification levels are maintained
in [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md).

## 0.1.48-beta.1 beta package: AppImage, dependency manager and no terminal windows

The 0.1.48-beta.1 Linux x86-64 prerelease ships as `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` with a backup
`.tar.gz`. The AppImage is RecompLauncher-compatible: its root `AppRun` sets `APPDIR`, keeps `OWD` and `ARGV0`,
unsets `APPIMAGE` and runs from a mounted image or an unpacked, moved folder; `recomplauncher.json` is embedded at
the AppDir root and at the release top. With `RECOMPLAUNCHER_DATA` set, settings, saves, logs, caches and managed
tools stay in `{data}` (caches under `{data}/cache`); a mounted AppImage and an unpacked AppDir do not
self-update, and a RecompLauncher start leaves updates to RecompLauncher.

The Linux **Requirements** page is now a dependency manager. It lists each dependency's purpose, classification,
installed and minimum version, update and install status, with per-row Install/Update/Repair buttons,
**Install All Required**, optional components, **Recheck installed dependencies**, progress and expandable
diagnostics. User-local installs go to `{data}/tools` (Python environment and signed `spirv-val`) and need no
password; genuine system packages use the distribution's package manager through the polkit dialog. Nothing opens
a terminal window, and every step logs to `{data}/logs/dependencies.log`.

See [LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) for the full inventory, integrity rules, rollback behaviour and
command-line switches, and [changelog/0.1.48-beta.1.md](changelog/0.1.48-beta.1.md) for the release notes.

The package ships `fefw.sites` beside the engine so hook-site validation and code-mod site checks stay on. Linux
builds and shader/tool commands stream their output live and are started as their own process group; Cancel stops the
whole tree with SIGTERM followed by SIGKILL, and build tools end with the launcher. A canceled shader repair
discards its staging output instead of copying partial modules into the cache. The POSIX crash handler writes
`fefw_crash.txt` next to the executable by default, falling back to the working folder (the run folder when started
by the launcher) on read-only AppImage/AppDir mounts, and the Vulkan device-lost report uses the same fallback;
`[fatal] report_path` in `fefw.ini` points at the run folder.

## Handheld launcher and Steam Deck preparation

On Linux the launcher detects desktop versus SteamOS/Gaming Mode/handheld conditions from ordinary
user-readable signals (`/etc/os-release`, DMI, Steam environment and paths, Gamescope, DRM display
mode, input devices and mount options) and can switch to a controller-first handheld layout. No
root rights, system package installs, Decky Loader, read-only bypass or background daemon are used.
`--handheld` and `--desktop` override the saved mode per run; the Handheld page holds the device
evidence, Steam launcher shortcut workflow, Gamescope advice, hardware-aware performance profiles
and lightweight declarative extensions. `[STEAMDECK.md](STEAMDECK.md)` documents the user-facing
behaviour, safety boundaries and what remains unverified without Steam Deck hardware. The launcher
adds no new crate dependencies for this work.

## Fonts and multilingual fallback

Appearance has an **Interface font** picker with bundled fonts, **System
default**, **System fonts**, and a **Unicode fallback** picker. Both pickers
include a **System** category with installed font families discovered once
through fontique (Fontconfig on Linux, DirectWrite on Windows) and cached in
the launcher's font catalog, so opening a picker does not scan the system
again. A selection is saved as `system:<family>` and survives restarts. If a
saved family disappears, the launcher keeps the setting, shows a warning and
uses the active fallback chain instead. Reset returns to the bundled defaults.

The launcher bundles its Latin, Greek/Cyrillic and common-symbol faces. Korean,
Japanese, Chinese and emoji fallback uses bundled Noto CJK, Symbols 2 and Emoji
plus the operating system's font provider; the launcher does not silently
install system fonts. On Arch Linux, install `noto-fonts-cjk` and
`noto-fonts-emoji` if system CJK or emoji faces are missing. Verify discovery
with `fc-match "Noto Sans CJK"` and `fc-match emoji`. The Linux CI installs the
corresponding Noto packages so the multilingual coverage tests exercise a real
Fontconfig fallback rather than an empty minimal-runner font set. Any installed
family can be selected for the interface or Unicode fallback; missing glyphs
continue through the automatic fallback chain without changing the selected
face.

> **Update 2026-12-14: a native build was built and run.** On an Arch Linux machine with a Radeon RX 7900 XT, a clean
> native engine build produced a working `fefw` ELF that boots the player's own dump, presents frames (first frame at
> 3.5 s), brings audio up on the host sink and holds a title scene at 19.8 fps with no engine error line. That pass
> did not drive interactive gameplay (no input-injection tool); a native play session on 2026-12-12 had already
> reached the cutscenes, the character creator and the tutorial battle at 60 fps with sound and working saves, as
> [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md#2026-12-12-arch-linux-desktop-native-build-first-real-frames-and-the-host-import-limit)
> records. Windows code-mod DLLs still cannot load into the native runtime; Linux `.so` mods load through the native
> loader, but gameplay with a ported code mod is not yet verified. Steam Deck hardware is still untested. The
> commands, logs and measurements of the 2026-12-14 pass are in
> [evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md](evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md).

> **The native Linux launcher is on `main`.** `apps/emblemweave/src/linux.rs` starts the existing Windows engine
> through Proton, `umu-run` or Wine, and can add `fefw.exe` to Steam for Desktop Mode and Game Mode. The launcher
> itself is a native ELF; the engine it launches is still the Windows build, and that is what "compatibility"
> means here. [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) carries the evidence, the exact commands and the
> remaining blockers. The audit and the native-engine plan are
> [LINUX_COMPATIBILITY_AUDIT.md](LINUX_COMPATIBILITY_AUDIT.md),
> [LINUX_ARCHITECTURE.md](LINUX_ARCHITECTURE.md) and [LINUX_IMPLEMENTATION_PLAN.md](LINUX_IMPLEMENTATION_PLAN.md).
> The exact stage-by-stage dependency map is [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md); build commands
> are in [LINUX_BUILD.md](LINUX_BUILD.md). The POSIX platform layer builds and passes its self-test, the launcher's
> full test suite runs on Linux, and the runtime base builds, links into `nxrt_linux_link_check` and passes 61/61
> portable tests. That smoke ELF is not a game: the graphics shell is off in that build. Gameplay was tested on the
> native game target instead, not through this smoke binary. The native game target, with the shell and SDL3 audio,
> links separately and starts headlessly.

## What already works on Linux

These are not plans: each was built or run on this machine while writing the page, and the command is here so it
can be repeated.

1. **The launcher builds and runs for Linux.**
   `cargo build -p emblemweave --release --locked --target x86_64-unknown-linux-gnu` produces a 29 MB
   `ELF 64-bit LSB pie executable` that links only `libc`, `libm` and `libgcc_s`: X11, Wayland and the XDG portal
   are opened at runtime, so the binary does not pin a desktop toolkit. On Ubuntu 26.04 under WSLg it opens a
   1440x900 window, writes `data/config.json` with 24 keys on a normal close, and exits 0.
   `python3 -m unittest tools.tests.test_package_linux` passes, and `tools/package_linux.py` produces a tar.gz that
   `tools/verify_archive.py` accepts. The release workflow builds the same thing on `ubuntu-latest`.
2. **The shader translator builds and runs for Linux.**
   `dotnet publish engine/fefw-recomp/tools/shaders/harness/SpirvHarness.csproj -c Release -r linux-x64
   --self-contained true -p:PublishSingleFile=true` produces a self-contained ELF binary; run under WSL
   Ubuntu 26.04 it prints its usage. The release already ships it as
   `EmblemWeave-v<version>-shader-translator-linux-x64.tar.gz`, with the executable bit set and verified by
   `tools/verify_archive.py`. The native build uses that ELF, or publishes it from the pinned sources when the
   source tree has no `prebuilt/linux-x64` copy. It then extracts the dump's shader corpus, writes
   `work/shaders/programs.bin`, translates every missing block into `work/shaders/spirv`, and writes those paths
   into `fefw.ini`. On the stand-in Maxwell corpus it translated 289 programs / 222 distinct blocks; all 222
   modules passed `spirv-val`, and the runtime cache/program tests loaded all 222. It also translated the
   existing 12,088-block corpus into 12,009 SPIR-V modules (79 unsupported compute blocks); all 12,009 modules
   passed the full `spirv-val` validation step (`tools/shaders/scripts/validate_cache.py`).
3. **The corpus extractor is pure Python** (`tools/shaders/ampere/extract_corpus.py`) and needs only `lz4` and
   `zstandard`, both of which build on Linux. It walks a RomFS folder, which is the same on both systems.
4. **The release archive is Linux-safe.** The zip has 1287 files in 131 folders, no backslashes and no absolute
   names, and extracts under Linux with `unzip` and with Python's `zipfile` with `docs/PACKAGE.md`,
   `docs/changelog/` and `engine/fefw-recomp/...` at the paths the launcher looks for. That check is automated:
   `tools/verify_archive.py`, run by `tools/package_release.ps1` and again by `.github/workflows/release.yml`.
5. **The window layer is SDL3.** `engine/fefw-recomp/runtime/src/gfx/platform.cpp` creates its window and its
   surface through SDL, which is why the graphics shell is the part of the engine closest to portable. The
   Vulkan side is ordinary Vulkan 1.3 with no Windows-specific extensions in the required set (`VK_KHR_swapchain`
   and `VK_EXT_full_screen_exclusive`; the latter is optional and Windows-only by nature, so a port must treat it
   as absent rather than required).
6. **The runtime base builds, links and starts natively.** `engine/fefw-recomp/runtime/scripts/build_linux.sh
   --tests` configures with clang 21, builds the full portable runtime, links `nxrt_linux_link_check` and runs the
   test suite. The smoke ELF starts `nxrt::init()` with the Windows-only diagnostics disabled and shuts down; the
   run is not a game. The script produced a 6.3 MB `libnxrt.a`, a 3.9 MB smoke ELF and 61/61 passing CTest groups
   under WSL2 Ubuntu 26.04. The graphics shell (`NXRT_BUILD_GFX=OFF`) and lifted game executable are not part of this
   build; the SDL3 audio sink is, and its no-server fallback is one of the tested groups. Real playback was not run
   because this host has no audio server.
7. **The native game target links and plays the AV1 movies (Issue #177).** `recomp/scripts/build_game.sh` sets
   `-DNXRT_DAV1D=ON`; the runtime links the system `libdav1d` (1.5.5 on the validation host, with x86-64 assembly)
   instead of the vendored Windows dav1d. Live runs on 2026-12-20 played the 1440p opening movie at 30 fps with
   0 late pictures skipped and 0 audio underruns/dropped. The decode worker's requested above-normal nice value
   cannot be applied without `CAP_SYS_NICE` or a negative `RLIMIT_NICE`, and system libdav1d's task threads keep
   their default priority; the runtime banner and one-time warning state this. Residual acquire-gap cadence and
   the lack of A/V lip-sync verification are recorded in
   [ISSUE_177_OBELISK_AND_VIDEO_VALIDATION_REPORT.md](../ISSUE_177_OBELISK_AND_VIDEO_VALIDATION_REPORT.md).

One path is deliberately absent from that list: pressing **Play** and getting the game up through Proton. It needs
Steam, a Proton prefix and a GPU driver, none of which the machine that built this port has. The test for it is
written and repeatable: `tools/proton_validation.sh` on a Steam desktop records the run configuration, the
`gfx: first frame presented` line and a save round-trip. Until someone runs it and attaches the report, Play
stays unproven. [PROTON_VALIDATION.md](PROTON_VALIDATION.md) is the checklist.

## What blocks it

1. **The remaining Win32-only runtime sources.** The platform layer itself is native POSIX (memory, threads,
   synchronisation, clocks, files, page protection). `CMakeLists.txt` names 19 sources still built only on
   Windows: the Win32 diagnostics (crash handler, watchdog, symbols, sampler, stack walk, memguard, registry,
   ftrace, cpu/gauge), the Media Foundation and FFmpeg movie backends, the album, Windows audio-device/XAudio2 sinks and the Windows-only test tools. The Switch 2 AV1 movie decoder does build and run on Linux with the system `libdav1d`. The code-mod loader now has a POSIX
   `dlopen` path for ELF `.so` files, preferring them over Windows `.dll` files in a multi-platform package; `.dll`-only
   mods remain unsupported by the native runtime, while dual-platform archives, compatibility classification and
   eight Linux source ports are now provided through Trinity. The portable
   runtime base and graphics shell build natively, and SDL3 provides the Linux audio sink. Real Arch gameplay with
   native audio has been exercised; see [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) for the exact evidence and
   remaining limits.
2. **The native lifted-module path is implemented.** The Linux build recompiles the generated C++ with clang for
   ELF and produces native module archives; the six lifted modules have been built and linked into the native game
   executable. CI also links and starts a stub-module executable. Remaining work is parity validation against fresh
   game data, broader gameplay coverage, and keeping the Windows and Linux build outputs aligned.
3. **The Windows pipeline is still Windows-shaped.** `engine::build` runs `pwsh`, `vcvars64.bat`, CMake with
   Ninja and `clang-cl`, then `dotnet build`/`publish` and `pwsh` scripts. Native Linux has its own path
   (`linux::build_native`): `build_game.sh`, a POSIX translator staging script and `dotnet publish`, with the
   shader corpus and cache built from the user's dump. The Windows-only detection is not used on Linux.
4. **NVIDIA's and AMD's extras are Windows DLLs.** DLSS through Streamline (`sl.interposer.dll`,
   `nvngx_dlss.dll`) and FSR 3 through the FidelityFX DLLs are Windows binaries. On Linux the FSR 1/NIS/MAKO
   spatial paths compile into the engine, and Linux CI checks MAKO/NIS compilation and linking only, not runtime GPU
   output. The NVN-level DLSS replacement (`[dlss] upscaler = taau`) remains available; the vendor SDK upscalers do
   not, and the Graphics page has to say so.
5. **Cheats and the live save editor** read another process's memory. That is `ReadProcessMemory` today; the
   Linux equivalent is `process_vm_readv`/`/proc/<pid>/maps` and is a later phase, not part of "the game runs".
6. **Crash reporting** uses `dbghelp`. A Linux port uses a signal handler and `backtrace`/`libunwind`.
7. **Launcher shell integration is platform-routed.** Folder opening, file reveal and mod-settings actions use the
   native platform helpers rather than direct Windows Explorer calls. Treat regressions in these paths as bugs;
   they are not outstanding port work.

## The Windows calls, counted

`python tools/port/win32_audit.py` reads `runtime/src` and `runtime/include`, counts what each subsystem calls, and
prints this table. It is generated rather than estimated, so a phase that lands can be re-measured with one command.
Counts are from the tree at this commit.

| Subsystem | Files | Calls | Replace with | Most used |
|---|---:|---:|---|---|
| Threads | 31 | 130 | pthreads | `GetCurrentThreadId`, `GetCurrentThread`, `SetThreadPriority`, `YieldProcessor` |
| Memory | 16 | 78 | mmap/mprotect | `VirtualFree`, `VirtualProtect`, `VirtualAlloc`, `VirtualQuery` |
| Sync | 11 | 147 | pthreads/futex | `ReleaseSRWLockExclusive`, `AcquireSRWLockExclusive`, `ReleaseSRWLockShared`, `WaitForSingleObject` |
| Time | 21 | 82 | clock_gettime/timerfd | `Sleep`, `QueryPerformanceCounter`, `QueryPerformanceFrequency`, `GetTickCount64` |
| Files | 28 | 122 | POSIX file API | `CloseHandle`, `GetProcAddress`, `GetFileAttributesW`, `CreateFileW` |
| Registry | 1 | 3 | config files instead | `RegOpenKeyExW`, `RegEnumValueW`, `RegCloseKey` |
| Window | 1 | 2 | SDL3 window | `MonitorFromWindow`, `GetMonitorInfoW` |
| Input | 0 | 0 | SDL3 gamepad | n/a |
| Audio | 4 | 16 | PipeWire/ALSA | `CoInitializeEx`, `CoUninitialize`, `CoCreateInstance` |
| Media | 1 | 3 | FFmpeg/libvpx | `MFCreateMediaType`, `MFStartup`, `MFCreateSourceReaderFromURL` |
| Console/diag | 43 | 150 | POSIX equivalent | `GetCurrentProcess`, `GetLastError`, `WideCharToMultiByte`, `TerminateProcess` |
| **Total** | **68** | **733** | | |

The shape of the port is in that table. **Threads, sync, memory, time and files are 559 of the 733 calls**, and they
are the five things the lifted code touches on almost every call it makes, so they are the interface phase 2 has to
get right. The window is not a project: it is already SDL3, and two monitor queries are the whole of it. Input does
not appear because SDL's gamepad API already does that job. Audio is four files and thirteen COM calls (XAudio2),
media is three Media Foundation calls, and one file reads three values from the registry. The 150 calls under
*Console/diag* are process ids, last-error text and UTF-16 conversion: a header and an `#if` each, not a subsystem.

The files that carry the most of it are the ones to open first: `src/diag/crash.cpp` (six subsystems),
`src/mem/write_watch.cpp`, `src/testtools/tt_core.cpp`, `src/services/audio_xaudio2.cpp` (five each),
`src/kernel/thread.cpp`, `src/kernel/host_place.cpp`, `src/kernel/starvation_guard.cpp`, `src/mem/memory.cpp` and
`src/gfx/nvn/nvn_gpu.cpp` (four each).

## What a Linux build needs

Verified on the machine this page was written on, where marked:

| Piece | Version | Verified |
| --- | --- | --- |
| Rust | 1.98.1, target `x86_64-unknown-linux-gnu` | yes: launcher `cargo check` passes |
| .NET SDK | 10.0.404 (only to build the translator; the release ships it published) | yes: `-r linux-x64` publish produces a running ELF; the native build uses it only when no bundled ELF is present |
| C/C++ compiler | clang 18 or newer with `lld` (`clang`, `lld`) | not yet: a stock Ubuntu 26.04 image has neither |
| CMake | 3.25 or newer (`cmake`) | not yet (not installed in the image used) |
| Ninja | any recent (`ninja-build`) | not yet |
| Vulkan loader | `libvulkan.so.1` (`libvulkan1` / `vulkan-loader`) | present in the image (9 `ldconfig` entries) |
| Vulkan driver | Mesa RADV or `nvidia` | present in the image; not exercised by the engine |
| SDL3 | fetched by the engine's CMake (`cmake/gfx_deps.cmake`) | not yet |
| dav1d | 1.5.5 (`dav1d` / `libdav1d-dev`) | yes: native game built with `-DNXRT_DAV1D=ON` linked system `libdav1d` and played the opening movie |
| Python | 3.13 or newer with `lz4`, `zstandard`; `tools/.venv` is created with `uv` | not yet on Linux |

The engine's CMake asks for the Windows SDK and MSVC-specific flags today; the port's first commit has to teach
`cmake/` a second toolchain file rather than patching the flags at each target.

What to install in a WSL Ubuntu (or any Ubuntu 26.04) to build and test the platform layer here:

```bash
sudo apt update
sudo apt install -y clang lld cmake ninja-build pkg-config \
                    libvulkan-dev libzstd-dev zlib1g-dev libdav1d-dev \
                    python3 python3-venv python3-pip
# only if the distribution has no SDL3 package yet; the engine's cmake/gfx_deps.cmake can also fetch it
sudo apt install -y libsdl3-dev || true
```

Then, from the repository root:

```bash
cmake -S engine/fefw-recomp/runtime -B build-linux -G Ninja \
      -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++
cmake --build build-linux
ctest --test-dir build-linux --output-on-failure     # one entry: platform
```

`runtime/CMakeLists.txt` builds only the platform layer there (`NXRT_PLATFORM_ONLY` is forced on when the host is not
Windows), because the rest of nxrt (the graphics shell, the game module, the lifted code) still asks for Windows
headers. Nothing else in the tree is needed for that build, and nothing in it writes to the Windows side of the tree.

## SteamOS and the Steam Deck

The Deck is Linux x86-64 with an immutable root and gamescope. Nothing above gets easier, and three things are
specific:

* **The build happens elsewhere.** A Deck player cannot run MSVC, so the release for a Deck would ship a prebuilt
  engine and the player would only run the launcher, the translator (Linux ELF, already verified) and the game
  data. That changes `Build the game` from "compile on the player's PC" to "verify and install the prebuilt",
  which is a different job flow and has to be designed, not bolted on.
* **gamescope is the compositor.** A fullscreen window goes through it; the Vulkan path only has to present to an
  `SDL_WINDOW_VULKAN` window, and `VK_EXT_full_screen_exclusive` must not be required. Frame pacing (the engine's
  limiter) and the Deck's 40/60 Hz profiles need testing there.
* **The controller is Steam Input's.** SDL's gamepad API and the engine's existing pad map cover it; XInput in the
  launcher's Controls page gets a Linux implementation (SDL or evdev) or the page says it cannot show a pad.
* **The filesystem is case-sensitive and read-only outside the prefix.** The save folder, the shader cache and
  the per-game data live under the Proton prefix or `$XDG_DATA_HOME`, and every path the launcher writes has to
  come from `platform.rs`, which is what that module is for.

## Phases

Each phase ends with something that was built and run, not something that was designed.

1. **Launcher on Linux.** A window opens, Game Setup reads a folder, Requirements explains that the build is
   Windows-only, Play is refused with the same sentence. Done when `cargo build --target
   x86_64-unknown-linux-gnu` links and the window runs on this machine. Most of it exists: the check passes.
2. **Engine platform layer.** *Started.* `runtime/include/nxrt/platform.h` now carries the host interface (memory,
   threads, synchronisation, time and files) with `src/platform/win32` (VirtualAlloc, `_beginthreadex`, SRW locks,
   QueryPerformanceCounter, the high-resolution waitable timer, CreateFileW) and `src/platform/posix` (mmap, pthreads,
   clock_gettime, nanosleep, file descriptors) behind it. The time subsystem (`kernel/time.cpp`) is the first call site
   moved: it no longer includes `<windows.h>`, and on Windows the tick and the sleep are the same calls as before.
   `tests/platform_selftest.cpp` exercises all five groups and builds and passes on Windows today; on Linux it builds
   from the same CMake file with `NXRT_PLATFORM_ONLY`.
   `kernel/time.cpp`, `src/eh/unwind.cpp` and `src/host_device.cpp` are moved: none of them includes `<windows.h>` any more.
   The unwinder terminates through `platform::process_exit`, and the handheld check reads SMBIOS through
   `platform::smbios_string` (the registry's BIOS key on Windows, `/sys/class/dmi/id` on POSIX) and the environment
   through `std::getenv`, so it has no `_WIN32` branch left at all.

   Measured on Ubuntu 26.04 with clang 21, Release: `ninja nxrt` links `libnxrt.a`, all 64 test sources compile, and
   `nxrt_tests` links with no undefined symbols. The Windows-only modules are answered by one `*_posix.cpp` per area, each
   stating what is real and what is absent:

   * `src/diag/ftrace_posix.cpp`: real monotonic clock and zone names, no recorder (`NXRT_PROF_TRACE` writes nothing).
   * `src/diag/gauge_posix.cpp`: real gauge registry, hitch phase timers and ticks; no soak CSV and no hitch log.
   * `src/diag/diag_posix.cpp`: real thread registry, recent-file ring, frame counter and freeze watchdog (no host stacks);
     crash_install is a POSIX signal handler that writes a text report (no unwinding, no symbols) to `<exe>_crash.txt`
     next to the executable by default, or `fefw_crash.txt` in the working folder when that path is read-only; the MSVC
     map loader and the sampling profiler are absent.
   * `src/diag/memguard_posix.cpp`: absent, because Linux has no per-process commit figure to compare with the limit.
   * `src/media/movie_absent_posix.cpp`: FFmpeg answers unavailable, `install_movie_hle()` false, the NVN fence reports
     `serial_done()` true (nothing to wait for), and the dav1d thread hook is a null pointer. The native game build enables
     `NXRT_DAV1D=ON`, which links the system `libdav1d` for `src/media/movie_vdec.cpp`; because that library does not call
     `dav1d_nxrt_thread_hook`, its task threads stay at default priority and only the decode worker requests the configured
     nice value (best effort).
   * `src/services/services_posix.cpp`: mod file edits and the XAudio2 sink are absent. `src/services/album.cpp` (the
     `caps:su` screenshot app) builds everywhere: WIC encodes the PNG on Windows and an internal stored-deflate encoder does
     it elsewhere. logfault is not a fallback: `src/services/logfault.cpp` builds on every platform now (module path through `platform::module_path`, exit
     through `platform::process_exit`), and the POSIX diagnostics supply the thread dump and the file ring its fatal report
     prints.
   * `src/core/tt_posix.cpp`: test tooling disabled (`init()` false, host clock, OS entropy).
   * `src/core/extras_posix.cpp`: the HDR luminance note is a no-op (no swapchain).

   `ctest` on that build: 55 entries, all pass. The four groups that used to fail were fixed, not skipped. `svc_audren_gen`
   and `svc_audren_srva` tripped ported C# `Debug.Assert`s that a build without `NDEBUG` keeps: `BehaviourInfo::AppendError`
   asserted the inverted `ErrorCode == Success`, which no caller can satisfy, and the generator test built a circular-buffer
   sink without attaching it to a memory pool, so its buffer address was zero. `svc_misc` needed a portable `caps:su`
   (WIC on Windows, an internal stored-deflate PNG writer elsewhere), and `svc_time`'s remap case exposed `alias_free`
   passing a zero length to `munmap`: the host view stayed mapped, and the next `MapSharedMemory` at that address returned
   `0xD401`. `tests/lift` is off on non-Windows: its guest ELFs are built by `tests/tools/guest_build.py`, which drives
   the Windows LLVM install.

   The host time-zone rule comes from the host's zoneinfo database on Linux (`$TZ`, else what `/etc/localtime` points at):
   `localtime_r` is sampled every six hours over 1970..2038, each change of offset, DST flag or abbreviation is narrowed to
   the second, and the transitions fill the same tzif-shaped rule the Windows branch gets from
   `GetTimeZoneInformationForYear`. Both platforms share the packing, default-type and validity checks.

   The Win32 `VirtualQuery` shim reports platform `PROT_*` flags, not Windows' `PAGE_*` numbers: the loader applies the right
   protections on Linux, but the shim was naming them in the Windows vocabulary while this port's `PAGE_*` macros are
   `PROT_*`. That cost `loader` one case (page protections) until the shim translated them.
   Done when `nxrt_gfx_tests` builds and passes on Linux, and the six groups above are resolved (they are the existing,
   game-independent tests).
3. **Lifted code for Linux.** The recompiler emits C++ that clang links for ELF; `fefw_*.lib` becomes
   `libfefw_*.a`. Done when `fefw` boots to its first frame with the test dump.
4. **Play on Linux.** Input, audio, saves, mods, screenshots, the F1 menu. Done when a full play session happens
   on a Linux desktop, with the frame captured and compared as the Windows tests do.
5. **Deck.** Prebuilt engine path in the launcher, gamescope present, controller through SDL, a `.tar.gz` release
   asset checked by `tools/verify_archive.py`, and a run on real hardware.
6. **Only then**: a release note that says Linux is supported.

## What this page does not promise

No date, no branch, and no support claim. Issues asking for a Linux build get this page until phase 4 has been
run on real hardware; a launcher that compiles is not a game that plays.
