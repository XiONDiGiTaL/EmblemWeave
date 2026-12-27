# Android build and device workflow

**Status (2026-12-27):** milestone B scaffolding, milestone E game-data import and the milestones C/D game runtime
graphics-shell APK are built and packaged. Neither APK has been installed, launched or tested on a phone yet. See
[ANDROID_FEASIBILITY.md](ANDROID_FEASIBILITY.md) for the audit and milestone plan.

## What the APK contains

`com.emblemweave.android` is a `GameActivity` app with two Android ARM64 libraries:

* `libemblemweave_android.so` - the Rust/egui launcher shell (`apps/emblemweave-android` cdylib) using the shared
  `emblemweave` library and its theme, widgets, logo, config and i18n modules.
* `libfefw_rt.so` - the fefw-recomp POSIX platform layer compiled with the Android NDK, plus
  `fefw_android_platform_report`, the self-check the shell calls at start.

The shell has four tabs: Home, Storage, Diagnostics and Settings. The Storage tab imports game data through the
Storage Access Framework (`SafBridge.java` + `apps/emblemweave/src/android_saf.rs`). On-device build and the Vulkan
game runtime are not present yet. The shared `config.json` lives in the app-private files folder; Android-only
settings (`compile_jobs`, `saved_source`) live in `android-settings.json` next to it. The APK requests no storage
permissions: Android's document picker grants access to the chosen file or folder.

Android outputs are separate from desktop outputs: `android/`, `build/android/` and the
`target/aarch64-linux-android/` cargo target. No desktop build scripts were changed.

## Game runtime host APK (milestones C and D)

Milestones C and D add a second, separate Android project: `engine/fefw-recomp/android-game/` (`com.emblemweave.game`,
label `EmblemWeave Runtime`). It does not share the package, Activity, native library or Gradle files of the launcher
shell in `android/`; only the Gradle wrapper files are copies. `scripts/android/build-game.sh` builds it without
touching the launcher scripts.

* **Native library:** `libmain.so` (about 18.2 MB) statically links SDL3 3.4.20, the full `nxrt` runtime,
  `nxrt_gfx` + `nxrt_imgui` and `SDL_main`. `EmblemWeaveGameActivity` extends `org.libsdl.app.SDLActivity` (SDL3's
  Java bridge, checked in under `android-game/app/src/main/java/org/libsdl/app/`) and loads only `main`.
* **What runs:** the built-in `nxrt_gfx` test scene through `nxrt::gfx::run_scene` (FIFO, 1280x720 logical size,
  real surface pixels) until quit. It is a runtime/graphics shell, not the lifted game: the six lifted fefw module
  archives are absent for Android, so `fefw.exe` is not built. `nxrt_game_fefw` does compile as a static library.
* **Android CMake branch:** the runtime defaults on Android are platform + graphics shell on, tests/demo executables
  off; SDL3 is built static with Android Java sources off and OpenGL ES off; volk loads `libvulkan.so.1` then
  `libvulkan.so`; `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, `NXRT_ASTC2BC7=OFF` (the C++ transcoder is x86-only).
  Bionic/arm64 fixes: no `<execinfo.h>` backtrace in `diag_posix.cpp`, non-SSE2 rounding in
  `FloatingPointHelper.h`, `__atomic_*` builtins instead of libc++ `std::atomic_ref` in `hid.cpp` and
  `nvn/api_device.cpp`, and AArch64 `yield`/virtual-counter helpers in `nvn_cpu.h`.
* **Lifecycle:** `SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0` keeps the event loop running while paused. SDL3 sends the
  background/foreground/terminating events only to event watchers, so `platform.cpp` registers one with
  `SDL_AddEventWatch`. Background pauses SDL audio output, clears sinks, waits for the GPU, destroys the swapchain
  and then releases the `VkSurfaceKHR` through `Device::release_surface()`; foreground creates a new `VkSurfaceKHR`
  from SDL's current `ANativeWindow` and rebuilds the swapchain. Out-of-date/surface-lost results and
  resize/pixel-size events recreate the swapchain; a lost surface is released and recreated on the next frame.
* **Outputs:** `engine/fefw-recomp/android-game/app/src/main/jniLibs/arm64-v8a/libmain.so` and
  `engine/fefw-recomp/android-game/app/build/outputs/apk/debug/app-debug.apk` (debug-signed, about 18.3 MB,
  arm64-v8a only, `libmain.so` stored uncompressed and 16 KB aligned). Logs go to logcat tag `EmblemWeaveGame` and
  `files/nxrt_android.log` in the app's private files folder.

```bash
export ANDROID_SDK_ROOT="$PWD/tmp/android-sdk"
scripts/android/build-game.sh                # libmain.so + debug APK
scripts/android/build-game.sh --native-only  # libmain.so only
# on a connected device (not yet done):
"$ANDROID_SDK_ROOT/platform-tools/adb" install -r engine/fefw-recomp/android-game/app/build/outputs/apk/debug/app-debug.apk
"$ANDROID_SDK_ROOT/platform-tools/adb" shell am start -n com.emblemweave.game/.EmblemWeaveGameActivity
"$ANDROID_SDK_ROOT/platform-tools/adb" logcat -s EmblemWeaveGame SDL
```

See `engine/fefw-recomp/android-game/README.md` for the verified build facts and the list of unverified behaviour.

## Prerequisites

* Android SDK at `ANDROID_SDK_ROOT` or `ANDROID_HOME` (or `sdk.dir` in `android/local.properties`):
  platform `android-35`, build-tools `35.0.0`, platform-tools, and NDK `28.2.13676358` (NDK r28c; any r28+ that
  supports 16 KB alignment should work).
* JDK 17 or newer (JDK 19 was used here).
* Rust with the `aarch64-linux-android` target (`rustup target add aarch64-linux-android`), CMake 3.22+, Ninja,
  Bash.
* `android/local.properties` must name the SDK (`sdk.dir=...`, ignored by git) or the scripts read the environment.
* The Gradle wrapper (`android/gradlew`, `gradlew.bat`, `gradle/wrapper/`) is committed; it uses Gradle 8.14 and AGP
  8.11.1. On first use it downloads Gradle/AGP and `androidx` dependencies from Google Maven.

## Build

```sh
# native libraries only: libfefw_rt.so + libemblemweave_android.so into jniLibs/arm64-v8a
scripts/android/build-deps.sh

# debug APK (runs build-deps.sh first)
scripts/android/build-apk.sh
```

Outputs:

* `android/app/src/main/jniLibs/arm64-v8a/libfefw_rt.so` (gitignored)
* `android/app/src/main/jniLibs/arm64-v8a/libemblemweave_android.so` (gitignored)
* `android/app/build/outputs/apk/debug/app-debug.apk` (gitignored)
* native CMake build tree: `build/android/native/` (gitignored)
* Rust output: `target/aarch64-linux-android/android-dev/` (gitignored)

`build-deps.sh` uses the NDK CMake toolchain with `ANDROID_ABI=arm64-v8a`, `ANDROID_PLATFORM=android-26`,
`ANDROID_STL=c++_static` and builds target `fefw_rt`. The Rust shell uses the `android-dev` Cargo profile (release
optimization, no LTO, 16 codegen units) so a rebuild takes minutes instead of a full LTO release build. Override
`NX_ANDROID_PROFILE=release` for a full release-profile library, `JOBS` for native parallelism, and `GRADLE` to
choose a Gradle executable.

The scripts expect a POSIX shell (Git Bash on Windows or any Linux/macOS shell). They select the NDK's
`aarch64-linux-androidNN-clang(.cmd)` wrappers as `CC`/`CXX`/linker for Cargo.

## Install and launch over ADB

```sh
# connect the S23 Ultra with USB debugging enabled, then check the device
adb devices -l

# installs the debug APK and starts com.emblemweave.android/.MainActivity
scripts/android/install-apk.sh

# or manually
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
adb shell am start -n com.emblemweave.android/.MainActivity

# logs (the Rust shell logs through android_logger with the tag EmblemWeave)
adb logcat -s EmblemWeave
```

If no device is attached, `install-apk.sh` prints `adb devices -l` and exits non-zero. It has not been run against
a device in this change.

### ADB measurement and transfer commands

These cover the device workflow requested for the S23 Ultra. Use `adb shell getprop ro.product.model`, `ro.build.version.release` and `ro.build.version.sdk` to record the device before interpreting any result.

```sh
# process memory (PSS/RSS) and runtime
adb shell dumpsys meminfo com.emblemweave.android
adb shell ps -A | grep emblemweave

# CPU time per thread and device thermal state
adb shell top -H -p $(adb shell pidof com.emblemweave.android)
adb shell dumpsys thermalservice

# GPU and Vulkan facts (device dependent; some OEMs restrict these)
adb shell dumpsys SurfaceFlinger | grep -i -E 'GLES|Vulkan|GPU'
adb shell getprop ro.hardware.vulkan

# storage on the data and external volumes
adb shell df -h /data /storage/emulated/0
adb shell run-as com.emblemweave.android du -sh files cache

# crashes and tombstones
adb shell dumpsys dropbox --print data_app_crash
adb logcat -b crash -d

# push a test package or dump to the device and pull results back
adb push test.nup /sdcard/Download/test.nup
adb pull /sdcard/Android/data/com.emblemweave.android/files/EmblemWeave/report.txt .
```

`run-as` works only for debuggable builds. On-device thermal throttling, peak memory and build duration need a
finished on-device build (milestones F/G); until then these commands only measure the shell.

## Storage Access Framework import (milestone E)

`MainActivity` forwards `embSaf*` JNI calls to `SafBridge.java`. The bridge keeps one JSON status object that the
Rust shell polls each frame; folder scans and copies run on Java worker threads.

* **Picker:** `ACTION_OPEN_DOCUMENT` (`*/*`, openable, read + persistable grant) chooses a `.nup` package;
  `ACTION_OPEN_DOCUMENT_TREE` chooses an extracted folder. The bridge calls
  `takePersistableUriPermission(uri, FLAG_GRANT_READ_URI_PERMISSION)` and records whether the provider granted it.
  The Storage tab says whether access is kept across restarts or applies to this session only. **Forget saved
  source**, discarding an unsaved pending folder, replacing a saved source, and a failed `.nup` open release the
  persisted grant again (`releasePersistableUriPermission`), so grants do not pile up against Android's cap.
* **Seekable `.nup` access:** the bridge opens the document with `ContentResolver.openFileDescriptor(uri, "r")`,
  tests seekability with `lseek(fd, 0, SEEK_CUR)`, detaches the descriptor and returns its number and the size.
  Rust takes ownership of the descriptor (closing it when the source is replaced or forgotten), checks `lseek` and
  `fstat`, and creates an app-private symlink `live/<safe-name>.nup` to `/proc/self/fd/<N>`. The existing
  `ew_format::nup::Nup` and `gamedata::detect_with` readers use that path unchanged, and the archive is **not**
  copied. A provider that returns a pipe or another non-seekable descriptor gets a clear error that asks the user
  to put the `.nup` in local storage (for example `Download`) and choose it there.
* **Folder staging:** the bridge walks the document tree with `DocumentsContract.buildChildDocumentsUriUsingTree`
  (document ID, display name, MIME type, size), rejects unsafe names (`/`, `\`, NUL, `.`, `..`, empty) and repeated
  document IDs, and counts files, folders, reported bytes and files with unknown size. Every scan or stage request
  gets a new request number and the folder URI in the poll result; the shell ignores results for another folder or
  an older request. The Storage tab shows the count and the staging preflight: known bytes + a 512 MiB working
  margin must fit in app storage; files without a reported size are named in the warning and staging stops with an
  error if storage runs out. The user starts the copy with **Stage folder into app storage**. The bridge copies
  with a 1 MiB buffer into `source/game.partial`, reports progress and supports Cancel. The partial folder is
  removed on cancel or error (if removal fails, the message says so and the next attempt removes it). On success
  the old `source/game` is first renamed to `source/game.old`, the partial folder is renamed to `source/game`, and
  the old copy is deleted afterwards; a failed rename restores the old copy. Rust writes
  `source/game.staged.json` and saves the source in `android-settings.json`.
* **Persistent state:** a saved `.nup` is reopened through its saved URI on start. A saved folder is used from
  `source/game` only when the folder and `source/game.staged.json` match the saved URI; otherwise the shell scans
  the saved tree again and asks for staging, or shows the provider error so the user can choose the folder again.
  A missing or revoked permission shows a clear message and a re-pick path.
* **Validation:** after a source is ready (and on **Validate again**), a background thread runs the existing
  `gamedata::detect_with` on the source and sends an owned summary back over a channel. A generation counter drops
  stale results when the source changes. The result shows the title, title ID, readability, bootable inputs, and
  every check with its severity. For `.nup` files the shell reads the package table, sums the program ExeFS files
  and the add-on packs for this title, and requires that working size plus the 512 MiB margin free before it
  validates. The existing validator copies the ExeFS and unpacks the add-on packs into the app work folder. The
  validation thread has a cancel flag that is set when the source is forgotten or replaced.
* **Storage preflight fails clearly:** free space unknown, too little free space (the message names the folder
  size, the margin and the free bytes), non-seekable provider, folder with no files, unsafe names, and copy or
  provider failures all appear as status lines in the Storage tab and in the copyable Diagnostics report.

`source/`, `live/` and the validator work folder are all inside the app-private files directory. Folder staging
duplicates the dump (about 27 GiB for the reference dump); a virtual document-tree file layer is not implemented.

## Device checks to run on the phone

1. **Install and launch:** install, start, and confirm the EmblemWeave shell draws with the logo and four tabs. Take
   a screenshot and record device model, Android version and SDK level (the Diagnostics tab shows the SDK).
2. **Home:** Storage and Native runtime lines should be green if the probe and `libfefw_rt.so` self-check pass. If
   the native bridge fails, copy the Diagnostics report; it names the missing library or failed check.
3. **Storage workspace:** check the app-private path, free space and the probe result. This only tests
   app-private storage, not SAF.
4. **Settings:** change the theme, change compile jobs, press "Save settings now", kill the app with
   `adb shell am force-stop com.emblemweave.android`, reopen it, and confirm both persisted (they are stored in
   `android-settings.json` and `config.json` in the app files folder).
5. **Background and resume:** press Home, reopen from recents, lock and unlock the screen, rotate, and check for
   redraw or a crash. Capture `adb logcat` and any tombstone (`adb shell dumpsys dropbox --print data_app_crash`).
6. **Diagnostics:** press "Copy diagnostics" and paste the report into the test record. It should include the build
   version, commit, target `android-aarch64`, SDK level, the Activity content rectangle in pixels and the safe-area
   insets in points, data/external paths, storage probe, native platform report and config warning. The content
   rectangle and insets are read every frame from GameActivity; check that the header clears the status bar and
   camera cutout in portrait and landscape, and that the bottom tab content clears the gesture bar.

7. **SAF `.nup` import:** push a test `.nup` with `adb push test.nup /sdcard/Download/test.nup`. Open Storage,
   press "Choose .nup package", choose the file from Android's picker, and check that the package line shows the
   size, "read in place" and whether access is kept across restarts. Confirm the validation result appears and
   names the game. Kill and reopen the app: the saved `.nup` must reopen without a new pick if the provider kept
   the grant. If a provider (for example a cloud or streaming provider) returns a non-seekable descriptor, check
   that the error is clear and names local storage as the fix. Revoke the grant or remove the file and check that
   the app shows a permission error and lets the user choose again.
8. **SAF folder staging:** press "Choose extracted game folder", choose the extracted dump folder, and check the
   scan counts, known size, unknown-size warning (if any) and the free-space preflight. Press "Stage folder into
   app storage" and watch the progress bar; confirm `source/game` appears under the app files folder and
   `source/game.partial` is gone. Test Cancel during a copy and confirm the partial folder is removed. If space is
   short, confirm the preflight blocks staging and names the numbers. After staging, confirm validation runs on the
   staged folder. Kill and reopen the app and confirm the staged folder is reused from the staging record. Record
   `adb shell run-as com.emblemweave.android du -sh files/EmblemWeave files/EmblemWeave/source` for a small test
   folder only; never copy the full 27 GiB dump in a test unless the phone has space.

9. **Game host APK (milestones C/D):** install `com.emblemweave.game`, start `EmblemWeaveGameActivity`, and
   capture `adb logcat -s EmblemWeaveGame SDL`. Confirm `SDL_main starting`, a Vulkan GPU line, the test scene
   presenting frames, and no validation errors. Press Home, open from recents, lock/unlock, rotate, and change
   split-screen/multi-window state; check the log for swapchain creates/out-of-date counts and that the scene
   redraws at the new size. Kill the process and check `adb shell run-as com.emblemweave.game cat files/nxrt_android.log`.
   Installation, startup, rendering, lifecycle, audio and stability are all unverified until this is recorded.

Record the results as device evidence. Do not treat a successful install or shell start as validation of the game
runtime, storage import, building or gameplay.

## Native diagnostics details

`fefw_android_platform_report` in `android/native/android_bridge.cpp` checks:

* page size is a power of two >= 4096;
* reserve/commit/protect/release of four pages and read/write protection transitions;
* clock advances across a 2 ms sleep;
* a worker thread sets a flag, signals a condition variable, and joins;
* physical core count from the platform layer;
* presence of Android's Vulkan loader (`libvulkan.so`) and `vkEnumerateInstanceVersion`.

A failed check appears as `FAILED` in the report. The bridge is packaged as `libfefw_rt.so`; the Rust shell loads
it with `dlopen("libfefw_rt.so")` in the app's linker namespace.

## Known limits in this milestone

* SAF import is implemented in source and packaged, but picking, persistent URI grants, provider behaviour, folder
  staging and validation have **not** been run on a device yet.
* Folder staging copies the whole dump into app-private storage; a virtual document-tree file layer is not
  implemented. A `.nup` is never copied for random access, but validation copies the ExeFS and unpacks add-on
  packs into the work folder. zstd-packed RomFS entries are reported as a build-time note and are not unpacked
  during validation; the on-device build is not implemented yet.
* The milestones C/D game host runs only the graphics-shell test scene, not the lifted game; no game build, no
  PC-assisted game build, no gameplay, no touch controls and no mods. It has not been run on a device.
* Full desktop launcher pages are compiled into the shared library but not routed in the Android shell.
* `rfd` dialogs are replaced by the picker shim; desktop builds are unaffected.
