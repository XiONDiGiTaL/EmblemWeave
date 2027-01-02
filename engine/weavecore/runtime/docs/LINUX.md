# Native Linux and SteamOS

This is the port of the nxrt runtime (and through it EmblemWeave) from Windows to Linux, with SteamOS and the
Steam Deck as first-class targets. The Windows build stays the regression configuration: every change here is
expected to keep the Windows build working.

The goal is a native Linux executable that uses Vulkan, SDL3 and the host's audio device directly. Wine and Proton may
remain a way to run the Windows build, but they are not this port.

## Early port status (2026-12-03)

This section records the initial native port bring-up on 2026-12-03. Current Linux
support, 0.1.48 AppImage status and gameplay evidence are maintained in
`docs/LINUX_PORT_STATUS.md` at the repository root.

What was verified in this initial port snapshot:

- **POSIX platform layer**: `src/platform/posix` (memory reservation, threads, mutexes/conditions, clocks, sleeps, files,
  page protection and fault handling, named sections, affinities) builds with Clang 21 and passes
  `nxrt_platform_selftest` on Linux (WSL2, Ubuntu 26.04). GCC was not available in the 2026-12-03 test image.
- **Native Linux link/start**: `nxrt_linux_link_check` is a 3.9 MB ELF linked from the full portable `libnxrt.a`; it
  initialises the runtime with Windows-only diagnostics disabled, prints ABI 3 and shuts down cleanly. This proves
  the portable runtime links; it is not a game executable.
- **Native game executable**: the full runtime, `nxrt_gfx`, the SDL3 audio sink, the ASTC-to-BC7 transcoder and the six
  lifted archives link into `weavecore` (186 MB ELF64 PIE on WSL2/clang 21). It starts headlessly, enumerates Vulkan through
  lavapipe and reaches runtime boot; a real RomFS is still needed for gameplay.
- **Native audio**: `AudioSink` now has an SDL3 backend (`src/services/audio_sdl.cpp`) with SDL playback-device
  enumeration, device selection by id or name, 2/6 channels, the master volume and limiter, a bounded queue, drop and
  underrun counters, and the same device clock the renderer paces against. SDL chooses PipeWire, PulseAudio or ALSA.
  With no audio server SDL's dummy/disk drivers are rejected, the audio service keeps the null sink, and only a warning
  is logged. Build and fallback tests pass; real-server playback has not been run on this host.
- **Linux build configuration**: CMake no longer returns early on non-Windows hosts. `-DNXRT_PLATFORM_ONLY=OFF`
  configures the rest of the runtime; `-DNXRT_BUILD_GFX=ON` adds the graphics shell.
- **Windows**: the whole runtime still builds (`nxrt`, `nxrt_gfx` and the test executables).

Ported to the platform boundary and linked into the runtime base:

- dispatch table allocation and the executable base anchor (`platform::module_base`);
- guest abort paths (`platform::process_exit`, Windows keeps `RaiseException`);
- log time base, line timestamps and thread names (`platform::now_ns`, `pthread_setname_np`);
- frame pacing (`platform::sleep_ns`, `platform::yield_cpu`);
- host device / Steam Deck detection (DMI files and `SteamDeck=1` instead of the registry);
- thread affinity parse (`std::strtoull`), the WAV writer's path (`fopen` with UTF-8), the video decoder's timing
  (`platform::now_ns`) and priority, and the audio renderer's thread boost (nice instead of MMCSS);
- the UI language from the process locale and the `controls.ini` lookup without `GetPrivateProfileStringA`;
- guest sync objects (`src/os/sync.cpp`) on `platform::Mutex` / `platform::Cond` / `platform::RWLock` (the Windows `sync`
  test group still passes all 17 cases after the change);
- the volume and RomFS file services (`services/fs_volume.cpp`, `services/fs_romfs.cpp`) on `platform::File` with positioned
  reads and writes, truncate, `file_sync`/`file_rename` and `file_times`, and the save-folder lock on `named_mutex_*`
  (`svc_fs`, `svc_fs_volume` and `svc_fs_romfs` pass on Windows, and the platform self-test covers the new calls on both
  backends);
- the Opus decoder's FFmpeg load and the `csrng` service (`services/misc.cpp`) on `library_open`/`library_symbol`,
  `module_path` and `random_bytes`;
- host thread placement and the starvation guard (`kernel/host_place.cpp`, `kernel/starvation_guard.cpp`) on
  `process_thread_ids`, `host_thread_*`, `physical_core_mask` and `host_snapshot` (NtQuerySystemInformation on Windows,
  `/proc` on Linux).

No source file is left that includes `windows.h` outside that Windows-only list. The full runtime base builds on Linux
and now links into `nxrt_linux_link_check`; that smoke ELF starts and shuts down the runtime (ABI 3), and all 61
portable CTest groups pass. The link deliberately starts with the Windows-only diagnostics and media disabled, so it
does not resolve those subsystems. The remaining frontier is not the runtime base: it is the graphics shell, a native
audio sink and the game entry/module link.

Linux has POSIX implementations for the diagnostics and services that the game calls: the gauge ring and frame
summaries, `diag_progress`/watchdog parsing, `/proc` memory guard and RSS, `/proc` CPU/load information, mod-API
stubs, the SDL3 audio sink and device enumeration, and the test-tool stubs. The sampling profiler is implemented on
Linux (`src/diag/sampler_posix.cpp`: `SIGPROF`/`tgkill`, glibc `backtrace()`, ELF `.symtab`/`.dynsym` symbols; wall-window
and label config keys are in `docs/CONFIG.md`). Still Windows-only or absent on Linux: the
crash/minidump writer's full fidelity, the Windows linker-map symbol stack walks, the Media Foundation and FFmpeg movie backends, COM album
encoding, mod DLL loading, guest SEH protection, and the typewriter probe. The Switch 2 AV1 movie decoder itself runs
on Linux with the system `libdav1d` (`build_game.sh` passes `-DNXRT_DAV1D=ON`); its task threads stay at default
priority because system libdav1d does not call the dav1d thread hook, while the decode worker requests the configured
nice value on a best-effort basis. `CMakeLists.txt` lists each exclusion in
`_nxrt_windows_only_sources`; `docs` and the list must stay in sync. The audio sink is implemented and fallback-tested,
but a real PipeWire/PulseAudio/ALSA playback run is still needed before a Linux run can be called playable.

Still incomplete:

- presentation has been compiled and Vulkan enumeration runs, but no real GPU window/frame has been captured;
  `src/gfx/extras` keeps DLSS/FFX/XeSS, the Win32 display-mode helper and Windows crash shortcuts on their Windows
  branches;
- real audio playback through PipeWire/PulseAudio/ALSA on a desktop and Deck (the sink and no-server fallback build
  and pass tests; this host has no audio server);
- the launcher's native build path is implemented (`platform::build_supported` detects the Linux tools and
  `linux::build_native` runs `build_game.sh`); the GUI path and a full dump build still need a desktop run;
- packaging (`.desktop`, icons, AppImage or tar, Steam library entry) and the Steam Runtime build.

## Architecture

Two processes make up a running installation:

- **EmblemWeave** (`apps/emblemweave`, Rust + egui) is the launcher and tool UI. Its OS questions go through
  `apps/emblemweave/src/platform.rs` (data folder, process list, dependency installers, engine build support, platform
  name). That module is already written per platform; the Linux branches are exercised by its unit tests.
  `build_supported` is true when clang, CMake, Ninja, bash and Python are installed; the native build runs
  `recomp/scripts/build_game.sh` and the Proton path remains available for a shipped `weavecore.exe`.
- **The runtime** (`engine/weavecore/runtime`, C++20) is the recompiled game: the NVN front end, the Horizon kernel
  and services, the SDL3/Vulkan graphics shell and the game module.

The runtime's OS boundary is `include/nxrt/platform.h`: memory (reserve/commit/protect/query), threads, mutexes and
conditions, read-write locks, clocks and sleeps, files, page-fault handlers, sections, affinity and priorities, and
process exit. `src/platform/win32` answers with VirtualAlloc/pthread-equivalents of Win32, `src/platform/posix` with
mmap/pthreads/clock_gettime/file descriptors. Nothing above that header includes `windows.h` by design; a Windows call
in a portable file is a bug.

Host stack provisioning matches the Windows build at run time: Linux starts with the shell's soft `RLIMIT_STACK`
(often 8 MiB), so `nxrt::init` raises it for the main thread from `[threads] main_stack_mb` (default 128 MiB, the
same reserve as `/STACK:134217728`) and each guest worker thread gets `[threads] host_stack_mb` (default 64 MiB) via
`pthread_attr_setstacksize`. The runtime logs the resulting main-stack limit; if the system hard limit is lower, the
soft limit stays at that hard limit and the log says so. A higher hard limit is set by the environment, for example
`ulimit -Hs unlimited` in the shell that starts the game.

The POSIX crash handler runs on a per-thread alternate signal stack (`sigaltstack`, 512 KiB, installed lazily for
the main thread and at the start of every worker). It writes the crash file header (signal, fault address, host
thread id, host stack pointer, guest registers, hints including a host stack-exhaustion classification) before it
calls `backtrace`, so a damaged or exhausted stack can still leave a report. When the write-watch page-fault handler
is active it chains an unhandled fault to the previous crash handler with the original `siginfo` and `ucontext`
instead of resetting to SIG_DFL; this keeps fault addresses and crash files working during gameplay. The Linux
write-watch uses the runtime's real heap bounds (`kHeapBase`/`kHeapMax`, 12 GiB) instead of stale 4 GiB constants,
POSIX `PROT_*` checks instead of Windows `PAGE_*` values, and no longer requests `UFFD_FEATURE_EVENT_FORK`, which
unprivileged userfaultfd rejects with `EPERM`; `tests/test_write_watch_linux.cpp` covers the high-heap pages, late
writes and import freeze.

## Building

Windows (the reference configuration, unchanged):

```bat
cmake --build build\release --target nxrt nxrt_gfx_tests -j
ctest --test-dir build\release --output-on-failure
```

Linux (Ubuntu 24.04/26.04 or a SteamOS desktop session; WSL2 works for compilation and tests):

```sh
sudo apt install clang lld cmake ninja-build git
cd engine/weavecore/runtime
bash scripts/build_linux.sh --tests
```

The script configures the full portable runtime with `NXRT_BUILD_GFX=OFF`, builds `nxrt_linux_link_check`, runs it,
and executes every portable CTest group. Use `--no-tests` to build only the runtime and smoke ELF, or
`--build-dir DIR` to choose the output directory.

The runtime base needs Vulkan and a display only for the graphics shell. `NXRT_BUILD_GFX` defaults to ON on Windows
and OFF in `build_linux.sh`; the native game build sets it ON and links SDL3/Vulkan. SDL3 is also built with the
runtime base, with only its audio subsystem, so native sound exists without a graphics shell. `NXRT_BUILD_TESTS` is on
in the script; the Windows-only sources and test sources are excluded explicitly, not stubbed.

Third-party sources (zstd, SDL3, and Vulkan/volk/VMA/ImGui when the shell is on) are fetched at configure time into
`$XDG_CACHE_HOME/nxrt/deps` (or `~/.cache/nxrt/deps`), `%LOCALAPPDATA%\nxrt\deps` on Windows, and pinned by URL hash.
On Linux install `libasound2-dev` (and optionally `libpulse-dev` or `libpipewire-0.3-dev`) before configuring so SDL
builds a real audio driver; the runtime-only configuration disables SDL video so no X11/Wayland headers are needed.

## Steam Deck and SteamOS

- **Architecture**: x86-64, the same build as a desktop; no cross-compilation. Guest code is AArch64 and is lifted.
- **Filesystem**: case-sensitive. Paths that the Windows build resolved case-insensitively must be matched exactly;
  archive extraction and the RomFS reader must not rely on case folding. This is a porting bug to fix, not a Wine
  workaround.
- **Steam Runtime**: link only what the runtime provides (SDL3 and Vulkan are loaded through the runtime's own
  copies/loader; libc must be built against the oldest supported runtime, which is the packaging step).
- **Vulkan**: the Steam Deck's RADV driver is the primary target. The device layer already selects a queue family and
  surface from SDL3's extensions; presentation goes through `SDL_Vulkan_CreateSurface`, so X11/Wayland/Game Mode are
  handled by SDL.
- **Controllers and Steam Input**: SDL3's gamepad layer, already used by `src/gfx/input.cpp` and
  `platform::gamepad_poll`; Steam Input presents an Xbox-layout pad, which is the layout the runtime maps.
- **Game Mode**: the window is SDL3 + borderless/fullscreen; no exclusive-mode or desktop-resolution assumptions in the
  portable paths. Display scaling uses `pixel_size` (drawable pixels), not window coordinates.
- **Audio**: the SDL3 sink (PipeWire on SteamOS, PulseAudio/ALSA elsewhere) uses the existing `AudioSink` interface, so
  the audio services and tests do not change. It reads the device queue as its clock and rejects SDL's dummy/disk
  drivers, which is what keeps a headless launch silent instead of pretending to play.
- **Memory**: the guest address space lives at fixed low addresses; Linux allows the same `mmap(MAP_FIXED)` layout.
  `vm.max_map_count` and overcommit settings must be documented for Deck users if the heap aliasing needs them.
- **Handheld detection**: `host_device.cpp` reads `/sys/class/dmi/id/product_name` and `SteamDeck=1`, which is what
  SteamOS sets in Game Mode, so Deck tuning works without the registry.

## Verification

| Check | Windows | Linux |
| --- | --- | --- |
| Platform layer builds | yes | yes (Clang 21, WSL2 Ubuntu 26.04; GCC path not re-run) |
| Platform self-test | yes | yes (including the file, library and scheduler calls) |
| Core runtime builds | yes | yes (`libnxrt.a`, no `windows.h` outside the Windows-only list) |
| Runtime tests | yes | 61/61 groups; link/start smoke passes (WSL2, Clang 21) |
| Window + Vulkan | yes | builds and enumerates a device; no presented window/frame yet |
| Audio device | yes (XAudio2) | SDL3 sink; no-server fallback tested, real playback not run |
| Guest execution | yes | six modules link into `weavecore`; headless boot stops at the missing RomFS |

"Compiles" is not "works": a subsystem is called working here only after it has run. Steam Deck gameplay is
confirmed by a player report for the 0.1.47 Linux release (apenguin44, issue #7, 18 December 2026), with occasional
pixelated textures, mouths and facial features noted. The table above records the earlier WSL2 build pass, not a
per-feature Steam Deck matrix.

## Roadmap

1. **Core link on Linux**: done; the portable runtime, `nxrt_gfx`, the ASTC transcoder and the six lifted archives
   link into `weavecore`. The test suite runs, and a headless start reaches the RomFS check.
2. **Graphics shell**: the shell and SDL3/Vulkan surface compile; the remaining work is a real window/frame capture,
   the Linux display-mode/crash-shortcut equivalents, and vendor upscaler gating.
3. **Audio**: SDL3 `AudioSink`, device selection, SDL device enumeration and the XAudio2 queue/underrun contract are
   implemented and fallback-tested. Remaining: a real PipeWire/PulseAudio/ALSA playback run on desktop and Deck.
4. **Launcher**: native build mode is implemented and type-checked; the GUI run with a dump and a real desktop session
   is still needed. Data folder is already `$XDG_CONFIG_HOME/EmblemWeave`.
5. **SteamOS/Deck**: Steam Deck gameplay is confirmed by a player report for the 0.1.47 release (issue #7,
   18 December 2026); the report notes occasional pixelated textures, mouths and facial features. Game Mode launch,
   controller-only navigation, 1280x800 and 1920x1080 scaling and performance defaults have no separate per-feature
   measurements.
6. **Packaging**: `.desktop` file, icon, a self-contained directory or AppImage built in the Steam Runtime, and a
   Steam shortcut manifest.

Each step lands on `main` with the Windows build kept green.
