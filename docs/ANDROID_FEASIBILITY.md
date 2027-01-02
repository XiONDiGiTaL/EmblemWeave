# Android feasibility audit and port plan

**Date:** 2026-12-27 (milestone A deliverable, updated with milestones B, C/D and E).
**Reference device (current assignment, 2026-12-31):** Samsung Galaxy S20 FE 5G (Snapdragon or Exynos variant to
detect over ADB), Android ARM64 (`arm64-v8a`), native `.apk`. The original 2026-12-27 audit targeted the S23 Ultra;
no device test was run for that target either.

This page is the technical assessment requested before committing to a full Android port. It separates what the
existing EmblemWeave code and toolchain can reuse, what needs conditional compilation, what needs an Android-specific
implementation, and what cannot currently run on Android. The evidence levels are kept apart: source compilation and
APK packaging were done in this workspace; installation, device startup, game-data import, building and gameplay
were **not** run on a phone because no Android device was connected during this work. See
[Android development workflow](ANDROID.md) for the build and ADB commands.

## 1. What was built in this change

| Piece | Location | State in this change |
| --- | --- | --- |
| Shared launcher library + thin desktop binary | `apps/emblemweave/src/lib.rs`, `src/main.rs` | Desktop entry unchanged in behavior; Android Activity reuses the same crate |
| Android launcher shell (egui/eframe on GameActivity) | `apps/emblemweave/src/android.rs` | Compiles for `aarch64-linux-android`; four touch tabs: Home, Storage, Diagnostics, Settings. Storage tab imports `.nup` or staged folders through the SAF bridge (milestone E) and runs on-device validation in a background thread |
| Rust Android entry point | `apps/emblemweave-android` | `cdylib` exporting `android_main`; packaged as `libemblemweave_android.so` |
| Dialog abstraction | `apps/emblemweave/src/pickers.rs` | Desktop re-exports `rfd 0.18`; the Android shim still returns a clear problem for the shared desktop pages, while the Android Storage tab uses the SAF bridge (shared `SafBridge.java` in `android/shared/src/main/java/com/emblemweave/saf`, `android_saf.rs`, shared rules in `saf.rs`) |
| Android data root hook | `apps/emblemweave/src/platform.rs` | `Config` and saves resolve under the app-private data folder |
| Native runtime platform layer | `android/native/`, `engine/weavecore/runtime/src/platform/posix/platform_posix.cpp` | NDK r28c build of the POSIX platform layer into `libweavecore.so`, exporting `weavecore_android_platform_report` |
| Gradle project | `android/` | AGP 8.11.1, Gradle 8.14 wrapper, `com.emblemweave.android`, minSdk 26, targetSdk 35, `arm64-v8a` only |
| Build scripts | `scripts/android/build-deps.sh`, `build-apk.sh`, `build-game.sh`, `install-apk.sh` | Reproducible native build, launcher and game APK builds, ADB install/launch workflow (install untested: no device) |
| Built debug APK | `android/app/build/outputs/apk/debug/app-debug.apk` | Debug-signed (APK Signature Scheme v2), 16 KB page-aligned, arm64-v8a libraries only; size recorded under section 9 after the clean milestone E build |
| Game runtime host (milestones C/D + PC-assisted game) | `engine/weavecore/android-game/` (`com.emblemweave.game`), `scripts/android/build-game.sh` | Separate Gradle project + APK: SDL3 3.4.20 static, full `nxrt` + `nxrt_gfx` + `nxrt_game_fortunesweave` and `libmain.so` (`SDL_main`) for `arm64-v8a`, minSdk 26, targetSdk 35. With PC-lifted sources it cross-compiles and links the six lifted modules and runs `weavecore_android_main`; without them it builds the `nxrt_gfx` test scene. Source/APK/ELF verified, no device run |

`libweavecore.so` is the real `nxrt::platform` POSIX implementation compiled for Android Bionic, not a stub. The Rust
shell `dlopen`s it by soname and shows the answer of its self-check (page size, reserve/commit/protect, clock, thread
plus mutex/cond, physical core count, Vulkan loader presence) under Diagnostics. That self-check has **not run on a
device** yet; it runs at shell start on the phone.

The debug APK was inspected with `aapt2`, `apksigner`, `zipalign` and `llvm-readelf`: native code `arm64-v8a` only,
no x86/ARMv7 libraries, both `.so` files `ELF64` AArch64 `DYN`, `android_main` and `weavecore_android_platform_report`
exported, `LOAD` segments aligned to `0x4000` (16 KB). Source compilation and packaging are verified; the APK has
never been installed.

## 2. Launcher (Rust / egui / eframe)

The launcher is about 158,000 lines of Rust. It uses eframe 0.38 (egui + glow/OpenGL ES, winit 0.30) and a large
set of desktop modules: pages, build orchestration, toolchain and dependency management, updater, process helpers,
save editor, mod manager, crash reports.

### Pinned dependency check

* **eframe 0.38 / egui 0.38** support Android through winit's `android-game-activity` backend. Verified in this
  change: `cargo check -p emblemweave -p emblemweave-android --lib --target aarch64-linux-android` passes, and the
  `android-dev` profile builds the real `libemblemweave_android.so` with the full shared launcher crate.
* eframe 0.38's `App` trait calls `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame)` (with an optional
  `logic(ctx, frame)` hook), not the older `update(ctx, frame)` form. The Android shell implements `ui`; panels are
  shown inside the root `Ui`.
* **rfd 0.18** has no Android backend. All 25 `rfd::FileDialog` call sites in 11 files now use
  `crate::pickers::FileDialog`. On desktop this re-exports `rfd` unchanged. On Android it compiles, returns `None`,
  and records why. The Android Storage tab does not use the shim: it calls the dedicated Storage Access Framework
  bridge directly (milestone E).
* `winit` 0.30.13 / `android-activity` 0.6.1 use `androidx.games:games-activity:4.4.0` with Rust-ABI
  `android_main(app: AndroidApp)`. `android_logger 0.14` replaces desktop log sinks.
* `Cargo.lock` is updated for the Android-only dependencies; the locked desktop build still resolves.

### Reuse, conditional compilation, Android-specific code, and desktop-only APIs

| Area | Existing desktop implementation | Category | What Android needs / what was done |
| --- | --- | --- | --- |
| Theme, widgets, logo, fonts, i18n, config | `theme.rs`, `widgets.rs`, `logo.rs`, `fonts.rs`, `i18n.rs`, `config.rs`, `pages/` | **Reuse unchanged** | Shell uses the same design system and `Config::load/save`; `Config` file format stays compatible |
| egui rendering | eframe + glow over OpenGL on desktop | **Reuse with platform backend** | eframe's `android-game-activity` backend creates a GameActivity and an OpenGL ES surface; the shell compiled without changes |
| Application entry | `main.rs` -> `desktop_main()` | **Conditional / new entry** | `lib.rs` holds the shared app; `main.rs` calls `desktop_main()`; `apps/emblemweave-android` exports `android_main` for the Activity |
| Data root / settings | `platform::data_root()` (portable, XDG, profile paths) | **Android-specific override** | `platform::set_android_data_root()` points `data_root()` at `/data/user/0/com.emblemweave.android/files/EmblemWeave`; `android-settings.json` holds Android-only knobs |
| File and folder pickers | `rfd::FileDialog` (25 sites) | **Android-specific (milestone E bridge added)** | `pickers.rs` abstraction covers the shared desktop pages; the Android Storage tab uses `MainActivity` -> shared `SafBridge.java` through JNI: `ACTION_OPEN_DOCUMENT` / `ACTION_OPEN_DOCUMENT_TREE`, persistable read grants, seekable `.nup` descriptor, folder scan/stage, preflight and clear provider errors. Not yet run on a device |
| Logging | Desktop log files/sinks | **Android-specific** | `android_logger` writes to logcat; file logs can be added under the app data root |
| Process management | `std::process::Command`, toolchain discovery (`vswhere`, `winget`, `dotnet`, `clang`), build job spawns, updaters, `process.rs`, `engine.rs`, `linux.rs` | **Cannot execute on Android as-is** | Android apps cannot spawn desktop tools from app data (see section 4). The shared crate still compiles, but these paths are not reachable from the milestone-B shell and must be replaced by an in-process pipeline (F/G) or driven by PC-assisted builds |
| System diagnostics | `/proc` process lookups, `lspci`, `lsusb`, `vulkaninfo`, OS package checks, SMBIOS | **Conditional / Android-specific** | Shell reports SDK level, ABI, app storage probe, native platform self-check and build identity; desktop diagnostics pages are not wired into the shell |
| Window controls, tray, single instance, drag/resize | Win32/GTK/Wayland specifics in `platform.rs`, `shell.rs`, `desktop_entry.rs` | **Not applicable** | Android uses its own system bars and back navigation; shell reads GameActivity's content rectangle (`AndroidApp::content_rect()`, physical pixels) each frame and pads content in points, because egui-winit 0.38 sets safe-area insets only on iOS and targetSdk 35 draws edge-to-edge |
| Clipboard | eframe clipboard (arboard / platform) | **Reuse** | `ctx.copy_text` is the egui path; eframe's Android clipboard feature is enabled; not yet verified on a device |
| Touch targets / layout | Desktop dense launcher layout | **Android-specific needed** | Shell has a 2-column tab grid, 46 dp minimum buttons, vertical scrolling; full launcher pages have not been adapted to touch or small screens yet |
| Background / resume | Desktop window lifetime | **Android-specific lifecycle work** | winit/GameActivity handle native lifecycle; eframe skips painting while hidden and still calls `logic`. Settings are saved on change, so an in-memory process kill loses nothing but unsaved text. Real background/resume testing requires the phone |

### What the milestone-B shell is and is not

The APK starts one Activity (`com.emblemweave.android.MainActivity`, a `GameActivity` subclass) which loads
`libweavecore.so` (native platform layer) and `libemblemweave_android.so` (Rust launcher). The shell exposes Home,
Storage, Diagnostics and Settings. It runs the storage probe (statvfs, write/read/delete in the app-private folder),
the native platform self-check, theme switching and a persistent compile-jobs setting. It is **not** the complete
launcher UI on Android: the existing full pages (Overview, Build, Play, Mods, Save editor, Requirements, etc.) are
compiled into the shared library but are not yet routed in the Android shell. They depend on milestones E–I to be
meaningful on Android.

## 3. Game runtime (WeaveCore)

### 3.1 Platform abstraction: POSIX layer under Bionic

`runtime/include/nxrt/platform.h` is the contract (memory, threads, synchronisation, clocks, files, sections, named
mutexes, fault handling). The POSIX implementation in `src/platform/posix/platform_posix.cpp` and
`write_watch_linux.cpp` was built with NDK r28c (Clang, API 26, `c++_static`) into `libweavecore.so` (6.56 MB). Two
Bionic differences had to be fixed; everything else compiled as-is:

| Contract area | POSIX implementation | Android / Bionic finding | Category |
| --- | --- | --- | --- |
| Reserve / commit / protect / release | `mmap`/`mprotect`/`munmap` | Same syscalls, page size 16 KB on many arm64 devices; bridge checks page size is a power of two and exercises read/write protection | **Reuse unchanged** |
| Shared sections | `memfd_create` + `mmap(MAP_SHARED)` | Bionic's `memfd_create` wrapper exists only from API 30; the kernel call exists on supported kernels. Android path calls `__NR_memfd_create` via `syscall` | **Conditional compile** |
| Threads and sync | `pthread_create`, mutexes, condvars, TLS | Reuse; `pthread_setname_np(pthread_t, name)` matches Bionic | **Reuse unchanged** |
| Thread affinity | `pthread_setaffinity_np` | **Not in Bionic.** Android path waits for the worker's recorded TID and calls `sched_setaffinity(tid, ...)` | **Conditional compile** |
| Named mutexes (core slot / save commit lock) | `flock` on a file under `$XDG_RUNTIME_DIR` or `/tmp` | Android apps have no `/tmp` and usually no `XDG_RUNTIME_DIR`. `NXRT_RUNTIME_DIR` override added; the Android shell points it at the app-private folder | **Conditional / environment** |
| Clocks, sleep, file descriptors, file I/O | `clock_gettime`, `nanosleep`, POSIX fd calls | Reuse on app-private paths and readable `/proc` entries | **Reuse unchanged** |
| CPU topology / core count | `/proc/cpuinfo`, `/sys/devices/system/cpu` | Some `/sys` topology files are restricted by SELinux; the function falls back to `sysconf(_SC_NPROCESSORS_ONLN)` | **Reuse with fallback** |
| Memory info | `/proc/meminfo` | Readable for the app's own cgroup view; host totals may reflect the whole device | **Reuse; semantics differ** |
| Executable path | `readlink("/proc/self/exe")` | On Android returns the zygote `app_process` path, not the APK or native library | **Android-specific needed** |
| SMBIOS / host power | `/sys/class/dmi`, `/sys/class/power_supply/BAT*` | DMI absent; battery files usually unreadable by apps. Functions return "not present" | **Reuse with fallback** |
| Alternate signal stack | `sigaltstack` + `mmap` | Works, but Android's debuggerd/tombstoned handles native crashes; in-process crash handlers are not a substitute for tombstoned reports | **Reuse with care** |
| Dynamic library loading | `dlopen` + `dlsym` | Android linker namespaces and W^X restrictions block loading mods from app-writable storage (section 6) | **Android-specific needed** |
| Cross-process memory access | `/proc/<pid>/mem`, `/proc/<pid>/maps` | Own-process access is possible; ptrace/attach to other apps is blocked by Android (SELinux, Yama). External-process cheat backends are not portable; in-process memory features may be | **Blocked for other processes** |
| Process spawning | `fork`/`exec` helpers | Apps cannot execute tools from writable app data (targetSdk 29+); only packaged read-only native code or system binaries | **Blocked as a build-tool host** |

The self-check in `libweavecore.so` covers memory, clock, thread+mutex+cond, page size, cores and Vulkan loader
presence. It has not been executed on a device yet.

### 3.2 Full `nxrt` build for Android

Milestone D implements the Android branch in `runtime/CMakeLists.txt` and `cmake/*.cmake`. The full runtime (`nxrt`)
and graphics shell (`nxrt_gfx`) cross-compile for `arm64-v8a` with NDK r28c and link into `libmain.so` of the
separate `engine/weavecore/android-game/` APK (milestone C):

* **Android CMake branch**: Android defaults are platform layer + graphics shell on, tests and demo executables off,
  and the Linux link check off; `scripts/android/build-game.sh` configures `nxrt` + `nxrt_gfx` + `nxrt_game_fortunesweave`
  with `ANDROID_STL=c++_static` and 16 KB `LOAD` alignment. SDL3 3.4.20 is built as a static Android library from
  `sdl_deps.cmake` with OpenGL ES off and its Java sources off (the separate `android-game` project carries SDL's
  Java bridge). zstd cross-compiles with the NDK; volk loads `libvulkan.so.1` then `libvulkan.so` at run time.
* **Platform gaps found and fixed during the port**: Bionic has no `<execinfo.h>` backtrace (`diag_posix.cpp`);
  NDK libc++ lacks `std::atomic_ref` (`hid.cpp`, `nvn/api_device.cpp` use `__atomic_*` builtins);
  `FloatingPointHelper.h` had an x86-only SSE2 guard; NVN spin loops and timestamps use AArch64 `yield` and the
  virtual counter (`nvn_cpu.h`).
* **Still off on Android**: `libvpx` (vcpkg, desktop only), dav1d (`NXRT_DAV1D=OFF`; no Android package wired in
  yet), ASTC-to-BC7 (`NXRT_ASTC2BC7=OFF`; the C++ transcoder is x86/AVX2/SSE only, so ASTC textures are not
  prepared on Android), and vendor upscaler SDKs (desktop only).
* **Game executable (updated 2026-12-31)**: the PC-assisted Android build now cross-compiles the six lifted module
  archives for `aarch64-linux-android` and links them with `weavecore_main.cpp` and `nxrt_game_fortunesweave` into `libmain.so`
  (`android-game/native/CMakeLists.txt`, `scripts/android/build-game.sh`). Without generated sources the APK still
  builds the graphics-shell test scene. The lifted path is link-checked on the PC only; it has not been run on a device.
* **Audio**: the SDL3 audio sink builds for Android (SDL selects AAudio/OpenSL ES). Background/foreground lifecycle
  pauses output and clears sinks. Audio focus and call interruptions are not handled separately, and the audio path
  is untested on a device.
* **Unverified**: whether every service (`fs_volume` locking, IPC, movie decode, loader) behaves under Android
  SELinux/seccomp, and whether the Android `nxrt` build runs correctly. Compilation is proven; execution is not.

### 3.3 Graphics and Vulkan

The existing renderer is the production `nxrt_gfx`: SDL3 window/input, Vulkan 1.3 through volk (runtime-loaded
loader), VMA, ImGui overlay, NVN front end. Findings:

* **Hard requirement:** Vulkan 1.3. `vk_device.cpp` rejects a loader below 1.3 and marks devices below 1.3
  ineligible. The device chain enables `dynamicRendering` and `synchronization2` (Vulkan 1.3 core) unconditionally
  for eligible devices. Other features come from device support: timeline semaphores, descriptor indexing,
  `textureCompressionBC/ASTC_LDR/ETC2`, subgroup size control, extended dynamic state 3, fragment shader interlock,
  robustness 2, and others; `robustBufferAccess` is the fallback when pipeline robustness is absent.
* **Runtime capability detection (implemented, unverified on device):** an Android-only probe
  (`android-game/native/src/gpu_android.cpp`, `GpuCapabilityNative`) loads `libvulkan.so`/`libvulkan.so.1`, checks
  the loader version, enumerates every physical device and applies the pre-surface device rules (API >= 1.3,
  dynamic rendering, synchronization2, `VK_KHR_swapchain`, graphics+compute queue). It shows the diagnostic on the
  import screen, disables Start game, shows a dialog in `EmblemWeaveGameActivity`, and gates `SDL_main` (logcat,
  `nxrt_android_error.txt`, exit code 3). Surface presentation is still verified by `vk_device.cpp` once the window
  exists. This probe has been compiled, linked and packaged only; no device ran it.
* **Vulkan below 1.3 (investigated, not implemented):** the smallest plausible fallback is Vulkan 1.2 plus
  `VK_KHR_dynamic_rendering` and `VK_KHR_synchronization2` on devices that also have timeline semaphores,
  swapchain and a graphics+compute queue (the probe reports these as `fallback12Candidate`). It is not a switch:
  `vk_device.cpp` chains `VkPhysicalDeviceVulkan13Features`, queries `VkPhysicalDeviceVulkan13Properties`, passes
  API 1.3 to VMA, the overlay backend hardcodes API 1.3, and the renderer/NVN/overlay call core 1.3 commands. A
  safe change would split those to the KHR feature/property structs and promoted entry points, lower the manifest
  `uses-feature` version, and validate rendering and shaders on hardware. Vulkan 1.1 or 1.0 would require
  replacing dynamic rendering and synchronization2 with render passes and legacy barriers/submits across the
  renderer and NVN backend, which is a large rewrite and not a safe small fallback. Keep below 1.3 unsupported with
  the clear diagnostic until a 1.2 path can be tested on device.
* **Device expectation, not evidence:** the renderer rejects loaders and devices below Vulkan 1.3. The S20 FE 5G's
  Snapdragon 865 (Adreno 650) or Exynos 990 (Mali-G77) variant may report Vulkan 1.1 or 1.2 depending on firmware;
  this has not been checked on the device in this work. The exact loader version, device API version, enabled feature
  bits and compressed texture format support must be recorded over ADB. Do not assume either variant exposes 1.3.
* **Surface and swapchain (milestone C, source only so far):** `create_vulkan_surface()` uses
  `SDL_Vulkan_CreateSurface(window, instance, ...)`, which on Android creates a `VK_KHR_android_surface` from SDL's
  `ANativeWindow`. Implemented: (a) the SDL3 `SDLActivity` host in `engine/weavecore/android-game/` with a static
  SDL3 and a `SDL_main` entry (`libmain.so`); (b) backgrounding destroys the swapchain and then releases the
  `VkSurfaceKHR` via `Device::release_surface()` while the native window is still valid, and pauses audio;
  foregrounding creates a new `VkSurfaceKHR` from SDL's current native window via `Device::recreate_surface()` and
  rebuilds the swapchain (`Renderer::suspend_surface()`, `begin_frame()`, `scene_runner.cpp`). SDL3 delivers the
  lifecycle events only to event watchers, so `platform.cpp` registers one with `SDL_AddEventWatch` (with
  `SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0`); `platform::app_active()`/`platform::surface_available()` guard the renderer.
  (c) resize/pixel-size events and
  `VK_ERROR_OUT_OF_DATE_KHR` recreate the swapchain, and `VK_ERROR_SURFACE_LOST_KHR` during acquire/present/query
  marks the surface for recreation on the next frame; (d) surface-lost during surface recreation is retried on the
  next frame. Not implemented: (e) pipeline cache storage under the app cache directory keyed by driver/device, and
  (f) in-process device-loss recovery (device loss keeps the existing report and exit code 5). None of this has run
  on a device yet.
* **Shader and pipeline caches:** the existing shader cache is SPIR-V produced at build time; pipeline caches must
  be per driver/device and stored in app-private storage. The build-time cache path itself is part of the build
  pipeline problem (section 4).
* **Shaders/upscalers:** only SPIR-V translation is required for gameplay; vendor upscalers stay optional and
  desktop-only. Android validation must not assume a vendor upscaler works.
* **Loader lookup:** volk (fetched from Vulkan-Headers/volk 1.4.363) chooses the loader at run time. Android's
  loader is `libvulkan.so`; the runtime probe tries `libvulkan.so` then `libvulkan.so.1` with `dlopen` and reports a
  missing loader as a diagnostic. Verify volk's choice and the probe on device and keep the rule "do not link the
  loader into the executable; a missing loader must be a diagnostic, not a load-time failure".

### 3.4 Window/Activity integration and lifecycle

The launcher shell already proves the GameActivity + Rust path. For the game runtime, two options exist:

1. **SDL3's Android support (preferred for milestone C):** the runtime owns an `SDLActivity`/native Activity with
   SDL's Java classes and `SDL_main` entry, so SDL creates the window, input, audio and the Android surface. This
   matches the existing SDL3 + Vulkan renderer closely.
2. **GameActivity hosting SDL's native window:** the existing `MainActivity` (or a game Activity) passes its
   `ANativeWindow` to SDL with `SDL_ANDROID_*` / `SDL_CreateWindowFrom` or a native-window hook, keeping one Activity
   class for shell and game.

Either way the Activity must handle: startup, backgrounding (pause rendering, release swapchain, stop audio),
foregrounding (recreate surface, swapchain, reload pipeline state), screen lock, configuration changes/activity
recreation (declared `configChanges` currently avoids recreation for rotation/size; verify all cases), memory
pressure callbacks, and termination. Audio interruptions and focus must pause/resume the SDL audio device. Touch and
controller input need a touch control scheme and on-screen menus; the desktop UI cannot simply be scaled down
(milestone H). Milestone C now includes configurable on-screen touch controls that drive an SDL virtual gamepad and
hide when a physical controller is connected; game on-screen menus remain future work.

**Milestone C implementation:** option 1 was taken. `EmblemWeaveGameActivity` extends SDL3's `SDLActivity` in the
separate `com.emblemweave.game` package (`engine/weavecore/android-game/`); SDL3 is static inside `libmain.so`.
`SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0` is set before SDL init so the event loop keeps running while paused. SDL3
3.4.20 sends `WILL/DID_ENTER_BACKGROUND`, `WILL/DID_ENTER_FOREGROUND` and `TERMINATING` only to event watchers (its
`SDL_SendAppEvent` does not queue them), so `platform.cpp` registers an event watch: the callback records
`app_active()` and the desired audio state, and the main thread applies `set_sdl_output_suspended(true/false)`
(pauses/resumes the SDL audio stream and drops writes while backgrounded) after the event pump. `run_scene` waits
instead of rendering while `app_active()` is false or `surface_available()` is false, calls
`Renderer::suspend_surface()` before waiting, and lets `begin_frame()` recreate the surface and swapchain on
foreground. The manifest declares `configChanges` for
orientation/screen size and layout so rotation does not recreate the Activity; `singleInstance`,
`alwaysRetainTaskState` and `preferMinimalPostProcessing` are set. Memory-pressure callbacks and audio-focus/call
handlers are not added beyond SDL's own defaults. As with every item in this document, none of this has been
observed on a device.

## 4. Build pipeline audit

The Linux pipeline (`docs/LINUX_BUILD_PIPELINE.md`) is the reference. Every executable, script and dependency is
mapped below against what can run on Android.

| # | Stage | Current tooling | Can it run on Android today? | Notes / replacement path |
|---:|---|---|---|---|
| 0 | Game-data preparation | `tools/nso/prepare_exefs.py`, `tools/nso/nso_unpack.py`, pure Python | **No Python runtime shipped in app** | Scripts are pure Python; either embed CPython for Android (cross-built) or port the small NSO header/ExeFS checks to Rust/C++. The game APK now has native ExeFS/RomFS/NSO-header checks, blocks a ZBIC-compressed `main`, and can pair a PC-prepared ExeFS folder with an imported `.nup` or dump; ZBIC decoding itself still needs the Python/PC step (`tools/nso/prepare_exefs.py`) |
| 1 | NSO/ExeFS handling in the lifter | `engine/weavecore/recomp/nxrecomp/nso.py` + `capstone==5.0.9`, `lz4==4.4.5`, `zbic==1.0.1.post1` | **Blocked** | No official Android ARM64 wheels for this pinned set; needs CPython for Android plus cross-built wheels, or a native port of decoding/compression |
| 2 | `.nup` / dump validation | Launcher Rust crate `ew-format` (`ew_format::nup::Nup`) + game APK native `import_android.cpp` (`nxrt::nup`, NSO header checks) | **Reuse with storage layer** | Launcher: pure Rust, compiles for Android. Milestone E adds the storage layer: `.nup` is read in place through a seekable descriptor exposed by an app-private `/proc/self/fd/<N>` symlink; extracted folders are staged in app-private storage. Validation runs `gamedata::detect_with` in a background thread on both source kinds. Game APK: `EmblemWeaveImportActivity` uses the shared `SafBridge`/`ImportRules` storage rules and validates `.nup` ExeFS extraction or a staged dump folder with `nxrt::nup` and NSO checks; **Choose prepared ExeFS folder** can replace only `source/game/exefs` with a PC-prepared uncompressed ExeFS while keeping the live `.nup` link or `romfs` folder. Both on-device runs still unverified |
| 3 | Shader corpus extraction | `tools/shaders/ampere/extract_corpus.py`, `zstandard==0.25.0` | **No** (Python) | Reads RomFS and `main`; could be ported to Rust/C++ using existing zstd |
| 4 | Shader translation | .NET 10 `SpirvHarness` (`tools/shaders/harness`), self-contained `win-x64` / `linux-x64` publish | **Blocked** | .NET 10 has no Android runtime or Android-hosted console target. Must be replaced by an Android-native reimplementation/port of the NVN shader translator, or the APK must carry a prebuilt shader cache only (not viable as the sole model if the translator is needed per game/update). This is the hardest single replacement after the compiler toolchain |
| 5 | ASTC/BC7 texture transcoding | C++ path via `runtime/cmake/a2b_cpp.cmake` (no ISPC) | **Portable in principle** | Cross-compiles with the NDK; needs wiring into the Android runtime/build |
| 6 | AArch64 -> C++ lifting | Python `nxrecomp` (`capstone` decode), invoked per module through `NxRecomp.cmake` | **Blocked today** | CPU/RAM-heavy Python. Options: CPython embed (slow, memory pressure), or port/rewrite the lifter to native code. Must be measured before committing (milestone F) |
| 7 | Build configuration | CMake + Ninja (`recomp/scripts/build_game.sh`, `NxRecomp.cmake`) | **No official Android-hosted binaries** | Could be replaced by an in-app scheduler generating the same compile commands and build fingerprints (CMake is used as generator only); still requires a compiler on device |
| 8 | Guest C++ compile | clang/clang++ (desktop), NDK clang (PC cross-compile) | **Blocked on device** | NDK toolchains are PC-host binaries; they do not run on Android. LLVM/Clang can be cross-built for Android arm64 (Termux proves this is possible) but is not an officially supported NDK host toolchain and is large; executing bundled compiler helpers from app storage is restricted (see below). Must be reviewed as a bundled-toolchain project: package read-only executables as native libs, embed resource headers, replace the driver script logic |
| 9 | Archiving / linking modules | `llvm-ar`, `ld.lld`, clang driver | **Blocked on device** (same as 8) | Same bundled-toolchain question; NDK has `llvm-ar`/`lld` for PC host only |
| 10 | Runtime and game executable | CMake + Ninja + clang + `nxrt` + `nxrt_gfx` + six module archives | **Android runtime + graphics shell + PC-assisted lifted game cross-compile (C/D); not run on device** | Android CMake branch (section 3.2), the separate `android-game` SDL3 host and `libmain.so` exist. On a PC with generated lift sources, `android-game/native/CMakeLists.txt` compiles the six modules for `aarch64-linux-android` and links `weavecore_main.cpp` into `libmain.so`. On-device lifting/compiling (milestones F/G) is still not implemented |
| 11 | Launch and packaging | Launcher launches a `weavecore` ELF on desktop | **Android-specific** | Android starts an Activity, not a console executable. The game runtime and modules must be loaded inside an app process (native libs or packaged app update). The launcher cannot exec an app-private binary |

### Android-specific compilation requirements found

* **Target is `aarch64-linux-android` (API 26+, Bionic libc, NDK clang).** The guest flags in `NxRecomp.cmake`
  include `-mcx16`, an x86-64 atomic flag. It must be removed or replaced for AArch64. Generated code uses
  `__int128` and 16-byte atomics (`__atomic_compare_exchange_n` in `recomp/include/nxrecomp/ctx.h`); on AArch64 these
  either lower to LSE/outline atomics or call `libatomic`, so the Android link must be tested with real generated
  code. `__attribute__((noescape))` is clang-only and fine.
* **x86-64-only compiler flags and host assumptions** in `NxRecomp.cmake`, `fortunesweave_link_check` and the game link must
  be reviewed for a non-MSVC, non-x86 target; `build_game.sh` and `NxRecomp.cmake` currently assume a POSIX desktop
  host.
* **No console executable model:** the finished game must be an Android Activity + native library (`arm64-v8a`),
  not `weavecore` started as a child process.
* **Deterministic fingerprints and incremental builds** exist on desktop (build versioning, lift cache, object
  store, pipeline cache); on Android the same fingerprints can be kept if the same lift/compile steps are reproduced
  in-app. Incremental reuse is essential because full re-lifts are largest on the phone.
* **On-device code execution restriction:** with targetSdk 29+ (this app targets 35), Android forbids executing
  files in app-writable storage (W^X). A bundled compiler must live in read-only native-library storage or another
  supported location; whether Clang/lld/Python can be run this way is unproven for this app and is a milestone-F
  experiment, not an assumption.

### Complete on-device building: current verdict

**Complete on-device building is not practical with the current toolchain today.** The blockers, in order of
severity:

1. **No Android-hosted C/C++ compiler toolchain is supplied.** Clang/LLD/llvm-ar must be cross-built for Android
   arm64 and packaged read-only; CMake and Ninja are unavailable as Android-hosted tools (orchestration must be
   replaced by an in-app scheduler).
2. **The shader translator is a .NET 10 program** with no Android runtime; it must be replaced by an Android-native
   implementation or an embedded alternative before a full build can translate shaders on the phone.
3. **The lifter and corpus tools are Python programs** with compiled wheels (`capstone`, `lz4`, `zbic`, `zstandard`)
   that have no official Android ARM64 builds. They need an embedded CPython and cross-built extensions, or a native
   port.
4. **Execution, lifecycle and resource limits:** apps cannot exec tools from app data; long compiles need a
   foreground service, wakelock and thermal management; per-app memory limits and Android's low-memory killer are
   real constraints for compiling very large generated translation units; the 27 GiB dump plus generated sources,
   objects and archives must fit in app-accessible storage. No on-device build has been measured yet.

Resource-management requirements that milestones F/G must implement and measure (none exist yet beyond the
compile-jobs setting):

* **Concurrency bound:** configurable compile jobs, default 2, bounded by measured peak RSS; lower the limit or stop
  with a clear low-memory diagnostic instead of letting Android kill the app silently.
* **Cancellation:** a running build must stop at the next safe step, kill helper processes, keep the app responsive
  and release locks; cancellation must not leave a half-linked artifact marked complete.
* **Recovery after interrupted builds:** builds interrupted by cancellation, process death, background kill or
  reboot must resume from verified completed steps, not from zero, and must detect and discard incomplete outputs.
* **Incremental reuse and cache limits:** reuse lifted sources, object files and pipeline caches keyed by the
  existing build fingerprints; let the user see cache size, set a limit and clear generated intermediates when space
  is low. Cache cleanup must never touch the user's game data.
* **Progress and diagnostics:** per-stage progress (prepare, lift, compile, link, shaders, package), stage logs, and
  explicit failure messages for low storage, low memory, thermal shutdown and provider loss.

This is a feasibility conclusion, not a claim that it is impossible. Termux and other Android-native toolchains show
that Android-hosted Clang, Python and CMake can be made to work in a Unix-userland environment. Embedding a supported
subset inside this APK is a large, unproven project. Milestone F is the gate: demonstrate **one small representative
stage** (for example, compiling a small lifted module such as `rtld`, 44 functions / 2,404 instructions, or a
synthetic generated module, and loading the result into the Android runtime) and measure duration, peak RSS, peak
storage, thermal behaviour and artifact correctness. Only if F passes should G be attempted.

### PC-assisted Android build (secondary path)

The PC can build Android ARM64 artifacts with the NDK toolchain: lift modules on the PC, compile generated C++ with
NDK clang for `aarch64-linux-android`, link the runtime, and push the package to the device with ADB. This is
**PC-assisted building** and must be labelled that way everywhere; it is not the standalone Android workflow. It is
the recommended way to validate the Android runtime (milestones C/D/H) while F/G are unresolved. Since 2026-12-31
this path is implemented: `android-game/native/CMakeLists.txt` compiles `work/lift/fortunesweave/<module>` (226 generated
C++ translation units) with NDK r28c for the AArch64 baseline (no `-mcx16`, FMA/AVX flags or x86 CPUID check),
links the six archives with `weavecore_main.cpp`/`nxrt_game_fortunesweave` into `libmain.so`, and `main_android.cpp` locates staged
`exefs` and `romfs`/`romfs.nup` data in app storage before entering `weavecore_android_main()`. The host also retains the
test scene when no lifted sources are present. The separate game APK now packages its own import screen
(`EmblemWeaveImportActivity`, shared `SafBridge`/`ImportRules`, native `import_android.cpp`) so it no longer depends
on adb staging or the launcher's storage. It can pair a PC-prepared uncompressed ExeFS folder with an imported `.nup`
or staged dump by swapping only `source/game/exefs`, so the reference ZBIC-compressed `main` can be replaced without
copying the whole dump again (the flow has not run on a device). The game APK also packages Android-only configurable
on-screen touch controls (`TouchControlsView`, `TouchControlsConfig`, `TouchPadNative`, `native/src/touch_android.cpp`)
that drive an SDL virtual gamepad and hide/detach it while a physical controller is connected; shared runtime and
desktop builds are unchanged, and none of this has run on a device. Still missing for a usable PC-assisted build:
device verification, a shared storage/package between the launcher and game APKs, on-device ZBIC decoding, on-screen
game menus, ASTC texture preparation, and a Vulkan fallback for devices below 1.3.

## 5. Storage, `.nup` handling and SAF

Android scoped storage does not give normal filesystem paths for user-selected documents or folders. The current
launcher and runtime use `Path`/POSIX paths throughout.

**Milestone E implements the first storage path on this table:** shared `SafBridge.java` owns the picker, URI grants,
descriptor handover and folder workers; `android_saf.rs` wraps the JNI calls; `saf.rs` holds the shared preflight
and link-name rules; `android.rs` is the UI and state machine. A `.nup` descriptor is tested with `lseek`, handed
to Rust, and exposed to the existing path-based readers through `files/EmblemWeave/live/<safe>.nup` ->
`/proc/self/fd/<N>`; the archive is never copied for random access. Extracted folders are scanned for file count,
known bytes and unknown sizes, checked against free space minus a 512 MiB margin, copied into
`files/EmblemWeave/source/game.partial` with a 1 MiB buffer and Cancel support, then renamed to `source/game` and
recorded in `source/game.staged.json`; success renames the old folder to `source/game.old` first and restores it if the
new rename fails. Grant release uses `releasePersistableUriPermission` when the user forgets or replaces a source.
Folder poll results carry the folder URI and a request counter so stale results cannot be paired with a new folder
or retry. The virtual document-tree file layer is not implemented; a non-seekable `.nup` provider gets a clear error
that asks for local device storage. For `.nup`, `gamedata::use_nup` copies the program ExeFS and unpacks this
title's add-on packs into the app work folder during validation; the shell sums those sizes from the `.nup` table
and requires them plus the 512 MiB margin free before validating. zstd-packed RomFS files are reported as a
build-time note and are not unpacked during validation.

The separate game APK (`com.emblemweave.game`) now has its own import screen (`EmblemWeaveImportActivity`) using the
shared `SafBridge.java` and `ImportRules.java` from `android/shared/src/main/java/com/emblemweave/saf` (seekable
descriptor check, 512 MiB margin, safe link names, `source/game.partial`/`source/game.old` swaps and rollback; the
margin, arithmetic, link-name and deletion rules follow `saf.rs`, with import-screen message wording). Native helpers in
`android-game/native/src/import_android.cpp` open a `.nup` with `nxrt::nup` (table of contents SHA-256 and folder
tree), copy its ExeFS into `source/game/exefs`, expose its RomFS in place through `source/game/romfs.nup` ->
`live/<safe>.nup` -> `/proc/self/fd/<N>`, and validate six ExeFS modules (`main`, `rtld`, `sdk`, `subsdk0`,
`subsdk1`, `subsdk2`), NSO0 headers, the build ID (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`, version 131072) and
RomFS. A selected dump folder is scanned, preflighted, copied with a 1 MiB buffer and Cancel, swapped into
`source/game` and recorded in `source/game.staged.json`. The game's **Start game** button opens
`EmblemWeaveGameActivity` only when validation passes. On-device ZBIC decoding is still absent (`zbic` is GPL-2.0 and
not shipped or linked), so the reference `.nup` and raw dump store the same ZBIC-compressed `exefs/main` (flags
`0xbf`) and the validator reports a blocking error naming `tools/nso/prepare_exefs.py`. **Choose prepared ExeFS
folder** copies the PC-prepared folder into `source/exefs-staged`, swaps only `source/game/exefs` (keeping the live
`.nup` link or staged `romfs/`), and validates again; a prepared dump folder with uncompressed `exefs/` plus `romfs/`
also works. The new flow is compiled and packaged only, not run on a device.

| Need | Android mechanism | Design consequence |
| --- | --- | --- |
| Pick a `.nup` file | SAF `ACTION_OPEN_DOCUMENT` (`*/*` or MIME filters; `.nup` has no registered MIME type) + `takePersistableUriPermission` | Store the URI string in `AndroidSettings`, reopen with `ContentResolver.openFileDescriptor(uri, "r")` |
| Pick an extracted dump folder | SAF `ACTION_OPEN_DOCUMENT_TREE` + persistable permission on the tree URI | Directory is a `DocumentsContract` tree, not a path; nested folders are document IDs |
| Random access to a large `.nup` | `openFileDescriptor` gives a seekable fd for local providers; `/proc/self/fd/<fd>` can be used by native code for that fd | Stored `.nup` entries can be read in place without copying the archive; each access needs dup/pread. Providers that return pipes/non-seekable descriptors must be detected and reported, with a staged-copy fallback |
| Extracted folder trees | Document tree traversal is per-document; no single fd | Either stage/copy into app-private workspace (duplicates up to 27 GiB, and document-provider copying can be slow) or add a virtual file layer in the Rust/C++ runtime that resolves per-document fds. Staging with preflight space checks is the simpler first path; avoid duplicating `.nup` where possible |
| zstd-packed `.nup` RomFS | Existing `gamedata::unpack_packed_romfs` decompresses zstd entries; one frame per file, no random access | Must decompress into the app-private workspace; this is unavoidable and must be covered by the storage preflight |
| Workspace for build and shader caches | `Context.getFilesDir()` / `getCacheDir()` (`/data/user/0/com.emblemweave.android/...`) | `platform::set_android_data_root` already uses the files dir; caches, staged files, locks and generated objects stay app-private |
| Persistent access | `takePersistableUriPermission` where the provider grants it | Reopen on launch; handle revoked/expired permissions with a clear message and a re-pick button |
| Validation before build | Existing `.nup`/dump validation in Rust | Wrap path-based checks with the fd/virtual tree layer; check free space, provider availability and entry readability first |

The app currently has no storage permissions in its manifest (it uses SAF, which needs none). It must not request
legacy broad storage access as a shortcut. A user-supplied dump is normally placed on the device by the user (for
example over USB/MTP into `Download/` or the app's external files area); the app-visible 27 GiB dump and the build
workspace must both fit. If the dump is in a location the app can already read (for example the app-specific external
directory), a direct local path can be used without SAF overhead; that optimisation is not implemented yet.

Encrypted game content and console keys are out of scope, as on desktop. The importer must reject encrypted content
with a clear message; no key extraction or circumvention is added.

## 6. Mods and Trinity on Android

Existing code mods are platform-specific binaries: Windows PE/DLL payloads for the Windows runtime and Linux x86-64
ELF `.so` payloads for the native Linux runtime (see `docs/MOD_COMPATIBILITY.md`, `docs/NATIVE_PLUGIN_ABI.md`).

* **Windows DLLs are never Android-compatible.**
* **Linux x86-64 `.so` mods are not Android-compatible**: different architecture, Bionic vs glibc, different
  dynamic dependencies. A Linux mod that happens to contain AArch64 code is still not enough; it must be built
  against the Android NDK and the runtime's mod ABI.
* **Android-native code mods** must be `arm64-v8a` ELF shared objects built with the NDK. The launcher must
  distinguish them by declared platform/ABI metadata and by ELF inspection (machine `AArch64`, Android notes,
  dependencies on Bionic libs), not by file extension.
* **Loading restriction:** Android's linker namespace and W^X policy block `dlopen` of libraries from app-writable
  storage. Android-native mods therefore need a delivery model that fits Android: packaged as native libs in the
  app/APK or an app-update payload and loaded at startup, rather than dropped into a writable mods folder. This
  differs from the desktop mod folder workflow and must be designed in milestone I.
* **NxModApi / Trinity ABI and symbols:** pointer widths and calling conventions match on arm64, but any Linux- or
  Windows-specific imports, optional interfaces, and host callbacks must be audited. Failed initialization must
  leave no active hooks or stale callbacks, as on desktop.
* **Compatibility reporting:** Android mod management must report Android-compatible, Linux-only, Windows-only, no
  declared platform, missing dependency, and unsupported optional interface. It must not try to load incompatible
  binaries.
* **Current state:** nothing in this change validates Android mods. The runtime shell does not load mods. Milestone
  I remains research and implementation work.

## 7. Expected resource, storage and processing requirements

Measured facts and estimates are separated below. Only the game-data figures and desktop artifact sizes were
measured; on-device numbers must come from the S20 FE 5G (Stage 4, milestone F/J).

| Item | Value | Status |
| --- | --- | --- |
| Extracted dump | 252,686 files, 27.0 GiB | Measured on the user's dump |
| Lift scale | 6 modules: `main` 90,556 functions / 6,712,465 instructions; `sdk` 45,806 / 2,120,873; `subsdk0` 1,894 / 228,919; `subsdk1` 9,796 / 601,981; `subsdk2` 1,545 / 131,391; `rtld` 44 / 2,404 | Measured on desktop Linux lifts |
| Lifted static archives | `fortunesweave_main` 153.9 MB, `fortunesweave_sdk` 53.5 MB (Linux x86-64 ELF `.a`) | Measured on desktop Linux |
| Generated C++ sources and object files | Not measured in this audit; expect several GB (estimate) | Estimate; measure in F |
| Free space for a staged dump + full build | Plan for at least ~2x–3x the dump (roughly 60–80 GB) unless `.nup` is read in place and zstd entries are bounded; exact figure from F | Estimate / preflight target |
| RAM | The S20 FE 5G has 6 GB or 8 GB depending on the variant, but an app is subject to Android per-app limits, graphics memory and LMK | Device spec to record; build RSS to measure in F |
| Compile jobs | Default 2 on Android, user-adjustable 1–8 in the shell; must be bounded by measured memory | Implemented as setting only |
| Shader corpus | 12,088 blocks -> 12,009 validated SPIR-V modules, 79 unsupported compute blocks on desktop | Desktop measurement; no Android translation path yet |
| Build time and thermals | Unknown on device; desktop lift/compile is minutes-scale per module, on-device will be slower and thermally limited | Must be measured in F/J |

A 256 GB phone may hold the 27 GiB dump plus a 30–50 GB workspace only if little else is stored; a 512 GB or 1 TB
model gives practical headroom. The app must show free space and refuse to start a build that cannot fit, and
should clean or let the user clean generated intermediates.

## 8. Milestones and gates

| Milestone | Deliverable | Status in this change |
| --- | --- | --- |
| A | Android architecture and feasibility audit | This document; runtime platform layer ported and compiled; pipeline audited |
| B | Installable Rust/egui launcher APK | Source compile, native libs, debug and signed release APKs built and inspected with the official adaptive/legacy launcher icon. Installation, startup, storage probe, diagnostics and background/resume on the S20 FE 5G are **not yet verified** |
| C | SDL3 Android Activity and Vulkan presentation | Implemented in source and packaged in the separate `com.emblemweave.game` APK: SDL3 3.4.20 static + `SDLActivity` host (`EmblemWeaveGameActivity`) + `EmblemWeaveImportActivity` launcher/import screen + `libmain.so` (PC-assisted lifted game when lift sources exist, otherwise the `nxrt_gfx` test scene); background/foreground surface + swapchain suspend/recreate, out-of-date/surface-lost handling, resize recreation, audio suspend/resume, and Android-only configurable on-screen touch controls (`TouchControlsView`/`TouchControlsConfig`/`TouchPadNative`/`touch_android.cpp`) driving an SDL virtual gamepad and hidden/detached while a physical controller is connected. ELF (16 KB aligned), APK (`zipalign -P 16`, v2 signature, arm64-v8a only), official launcher icon and DEX inspected. Installation, import screen, startup, rendering, lifecycle, audio, touch controls, controller hide/reattach and stability are **not yet verified on a device**; pipeline cache storage and in-process device-loss recovery are not implemented |
| D | Native C++ runtime compiling for Android ARM64 | Full `nxrt` + `nxrt_gfx` + `nxrt_imgui` + SDL3 + `nxrt_game_fortunesweave` cross-compile and link into `libmain.so` for `arm64-v8a`; the PC-assisted build also compiles the six lifted modules for the AArch64 baseline and links `weavecore_main.cpp`. Android branch excludes tests/demo executables and the Linux link check; ASTC-to-BC7, dav1d and libvpx are off. Desktop Windows `weavecore.exe` rebuild and launcher Cargo checks are separate. No runtime execution on Android yet |
| E | Android storage and `.nup`/dump import | Implemented in the launcher and packaged: SAF picker bridge, persistent URI grants with release on forget/replace, seekable `.nup` descriptor with `/proc/self/fd` symlink, document-tree scan and app-private folder staging with cancel and safer replacement, URI/request-tagged folder poll results, storage preflight (folder sizes and `.nup` ExeFS + add-on working sizes, each with a 512 MiB margin) with clear errors, saved-source restore, cancellable background validation. The separate game APK now also packages its own import screen (`EmblemWeaveImportActivity`, shared `SafBridge`/`ImportRules`, native `import_android.cpp`) with `.nup` ExeFS extraction, live RomFS link, folder staging, prepared-ExeFS pairing, NSO/ExeFS/RomFS validation, saved-folder marker check and Start game gating; a ZBIC-compressed `main` is blocked until paired with a PC-prepared ExeFS. Desktop unit tests and Android compile pass; picking, provider behaviour, staging, restore, validation and Start game are **not yet verified on a device** |
| F | Representative on-device build experiment | Not started. Gate: compile a small generated module (e.g. `rtld`) on device, measure and load it |
| G | Complete Android game-building pipeline | Not started; only if F passes |
| H | Native game launch and interactive gameplay | Not started |
| I | Android mod compatibility and Trinity validation | Not started |
| J | Performance, lifecycle and extended stability testing | Not started |

PC-assisted Android builds may be used to validate C/D/H earlier, but they must be reported as PC-assisted and do
not satisfy G.

## 9. Evidence levels and non-claims

Verified for the milestone E snapshot (2026-12-27); later Android work through 2026-12-31 is recorded in [ANDROID.md](ANDROID.md):

* Android-target Rust compilation (`cargo check` for `aarch64-linux-android`, launcher + Android crate) and the
  `android-dev` build of `libemblemweave_android.so` (42.8 MB).
* Milestone E desktop checks: `cargo check -p emblemweave --locked --all-targets`; focused tests for `saf::tests`
  (source kind, preflight arithmetic including overflow, unknown free space and unknown file sizes, link names,
  byte formatting), `platform::tests`, `config::tests::config_round_trips`, `pickers::tests` (22 tests total);
  Android `cargo check` for launcher + Android crate. Gradle compiled `MainActivity.java` and `SafBridge.java`
  into the debug APK. These checks cover compilation, packaging and the pure Rust rules only; they do not execute
  the picker, provider calls, folder copy or validation.
* NDK r28c build of the POSIX platform layer and bridge into `libweavecore.so` (6.56 MB); ELF inspection confirms
  AArch64, exported `android_main` and `weavecore_android_platform_report`, 16 KB segment alignment.
* Debug APK packaging after the milestone E clean Gradle build: 32,538,018 bytes (about 31.0 MiB; current debug APK size is 32,916,001 bytes in [ANDROID.md](ANDROID.md)), arm64-v8a
  libraries only (`libemblemweave_android.so` 43.6 MB, `libweavecore.so` 6.6 MB), `classes.dex` + `classes2.dex` +
  `classes3.dex`; the third dex holds the compiled `SafBridge`/`MainActivity` JNI methods; signed with the debug key
  (v2 scheme), `zipalign -P 16` pass, `aapt2` badging shows `com.emblemweave.android`, minSdk 26, targetSdk 35,
  launchable `MainActivity`.
* Milestones C/D Android build (2026-12-27): `scripts/android/build-game.sh` built `libnxrt.a`, `libnxrt_gfx.a`,
  `libnxrt_imgui.a`, `libnxrt_game_fortunesweave.a`, `libSDL3.a` and `libmain.so` (18,193,440 bytes) for `arm64-v8a` with
  NDK r28c. `llvm-readelf` shows ELF64 AArch64, three `LOAD` segments aligned `0x4000`, exports `SDL_main`,
  `JNI_OnLoad`, `SDL_Vulkan_CreateSurface`, and NEEDED `libm.so`, `libOpenSLES.so`, `liblog.so`, `libandroid.so`,
  `libdl.so`, `libc.so` (no link-time Vulkan loader). The Android build log shows only pre-existing unused-variable
  warnings in `nvn_replay.cpp` and `haptic.cpp`; no new warning comes from the Android/lifecycle changes.
* Milestones C/D APK: `engine/weavecore/android-game/app/build/outputs/apk/debug/app-debug.apk` (18,264,805 bytes,
  about 17.4 MiB), `com.emblemweave.game`, label `EmblemWeave Runtime`, minSdk 26, targetSdk 35, only
  `arm64-v8a`, `uses-feature android.hardware.vulkan.version` 1.3 required, `libmain.so` stored uncompressed and
  16 KB aligned; `zipalign -c -P 16` passes; APK Signature Scheme v2 valid with the debug key; DEX contains
  `com.emblemweave.game.EmblemWeaveGameActivity`, `org.libsdl.app.SDLActivity` and `org.libsdl.app.SDL`.
* Game APK import screen and touch-control build (2026-12-31): the final native build linked `import_android.cpp`,
  `touch_android.cpp` and the `closeFd` helper into `libmain.so` (172,818,232 bytes), with four
  `Java_com_emblemweave_game_GameDataNative_*` JNI exports (`inspectNup`, `extractNupExefs`, `validateGameData`,
  `closeFd`) and five `Java_com_emblemweave_game_TouchPadNative_*` exports (`nativeIsReady`, `nativeSetActive`,
  `nativeSetButton`, `nativeSetStick`, `nativeReset`). All game Java sources compiled; Gradle `assembleRelease`
  (clean) followed by `assembleDebug` without `clean` produced debug APK 173,290,016 bytes and signed release APK
  173,255,826 bytes (`com.emblemweave.game`, versionCode 1, `0.1.48-android.1`, arm64-v8a only, `zipalign -c -P 16 4`
  and APK Signature Scheme v2 pass, local development release key `CN=EmblemWeave Development`). `aapt2` reports
  `EmblemWeaveImportActivity` launchable and `EmblemWeaveGameActivity` exported; both APKs contain the import and
  touch-control classes, uncompressed 16 KB-aligned `libmain.so`. This rebuild includes `TouchControlsView`,
  `TouchControlsConfig`, `TouchPadNative`, overlay/controller wiring in `EmblemWeaveGameActivity`, the touch-controls
  section in `EmblemWeaveImportActivity`, `lstat`-based symlink-safe deletion, saved-folder marker checks,
  edge-to-edge insets and prepared-ExeFS pairing. These verify compilation, packaging and signing only; the import
  flow and all touch-control paths have not run on a device. No desktop CMake, scripts or shared runtime sources were
  changed for touch controls.
* Game APK GPU/Vulkan capability probe build (2026-12-31): `gpu_android.cpp` and the GPU gate in `main_android.cpp`
  link into `libmain.so` (172,851,664 bytes) with the new export
  `Java_com_emblemweave_game_GpuCapabilityNative_nativeProbe`; PE/ELF `LOAD` alignment stays 0x4000 for every segment.
  All game Java sources compile with JDK 19 `javac`; Gradle `assembleRelease` (clean, local development key) and
  `assembleDebug` (without clean) produce debug APK 173,323,448 bytes and signed release APK 173,289,262 bytes
  (`com.emblemweave.game`, versionCode 1, `0.1.48-android.1`, arm64-v8a only, `zipalign -c -P 16 4` and APK Signature
  Scheme v2 pass, `aapt2` shows `uses-feature android.hardware.vulkan.version` 1.3 required). Release and debug DEX
  contain `GpuCapabilityNative`; the probe JNI export is present in `libmain.so`. This verifies compilation,
  packaging, signing and the presence of the probe code only: no device ran the probe, its diagnostic screen, the
  disabled Start button or the native startup gate. No desktop build scripts, desktop CMake or shared runtime sources
  were changed for the probe.
* Desktop regression after the C/D runtime edits: the Windows `weavecore` target (clang-cl, Ninja) rebuilt and linked
  (`weavecore.exe`, 17,260,032 bytes); `cargo check -p emblemweave --locked --all-targets` and the 22 focused launcher
  tests (`saf::tests`, `platform::tests`, `config::tests::config_round_trips`, `pickers::tests`) pass. Desktop build
  outputs and scripts are unchanged; Android outputs live under `android/`, `engine/weavecore/android-game/`,
  `build/android/` and the Android Cargo target.

Not verified (no Android device was connected; `adb devices` was empty):

* APK installation, launch, first frame, UI appearance, touch input, safe-area insets, and the launcher shell's
  storage probe and native platform self-check on the S20 FE 5G.
* Background/resume, screen lock, rotation, process death and Activity recreation.
* The game host APK (`com.emblemweave.game`): installation, import screen UI, `.nup` and dump-folder picking,
  persisted URI grants, non-seekable provider errors, document-tree scan, folder staging/cancel/preflight, swaps,
  `/proc/self/fd` live symlinks, `.nup` ExeFS extraction, prepared-ExeFS pairing and its `exefs` swap, saved-folder
  marker checks, saved-source reopen after process death, validation display, edge-to-edge insets, ZBIC block and
  Start game handover, `SDL_main`, SDL window/native window handover, Vulkan 1.3 device creation on
  the Adreno GPU, first frame, test-scene visuals and frame pacing, logcat/file logs, background/foreground
  `VkSurfaceKHR` + swapchain recreation, out-of-date/surface-lost handling, rotation and multi-window resize, audio
  output and its pause/resume, screen lock, process death, and stability. None of the import or C/D lifecycle code
  has executed on a device or emulator.
* On-screen touch controls (compiled and packaged only): overlay drawing and safe-area placement, touch hit testing,
  multi-touch stick/button/D-pad use, touch pass-through to `SDLSurface`, slide-off release, `TOUCH` settings dialog
  and live changes, `Move controls...` drag edit, `touch-controls.json` save/load and import-screen reload/toggle/reset,
  the 150 ms virtual-pad attach retry and `SDL_WasInit` gating after `platform::init()`, gamepad `ADDED` handling,
  virtual pad detach/reattach on pause/resume and focus loss, physical controller detection/hiding and disconnect
  reattach (Bluetooth/USB), button/stick/trigger values reaching the game, input latency and frame impact. None of
  these paths has run on a device or emulator; see [ANDROID.md](ANDROID.md) for the device-test checklist.
* Touch-control limits: no virtual rumble/haptic feedback, ZL/ZR are digital full-press triggers only, and no game
  on-screen menus beyond the touch settings dialog.
* Any Vulkan presentation, swapchain recreation, device loss recovery, pipeline cache persistence or audio on Android.
* Running `nxrt_game_fortunesweave` or a lifted game on Android.
* SAF picking, persistent URI access across restarts, provider document-tree traversal, seekable descriptor
  handover, folder staging/cancel, staged-folder restore, or validation on Android in either the launcher or the game
  APK. The Java bridge's worker code paths (tree walk, copy, delete, rename, live-link creation, descriptor close and
  prepared-ExeFS swap) have only been compiled, not run on a device. A `.nup` or raw dump with the ZBIC-compressed
  reference `main` is blocked by validation until an uncompressed `main` is prepared on a PC and paired through
  **Choose prepared ExeFS folder** (or imported as a prepared dump folder).
* On-device compilation, build timings, memory, storage and thermal behaviour, and any PC-assisted Android game
  build.
* Android gameplay, saves and mods/Trinity on Android; touch controls, import and lifecycle paths have not been run.

No Android feature is claimed as working on the basis of compilation or APK packaging alone.
