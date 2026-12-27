# Android build and device workflow

**Status (2026-12-27):** milestone B scaffolding is built and the debug APK is packaged. It has **not** been
installed, launched or tested on a phone yet. See [ANDROID_FEASIBILITY.md](ANDROID_FEASIBILITY.md) for the audit and
milestone plan.

## What the APK contains

`com.emblemweave.android` is a `GameActivity` app with two Android ARM64 libraries:

* `libemblemweave_android.so` - the Rust/egui launcher shell (`apps/emblemweave-android` cdylib) using the shared
  `emblemweave` library and its theme, widgets, logo, config and i18n modules.
* `libfefw_rt.so` - the fefw-recomp POSIX platform layer compiled with the Android NDK, plus
  `fefw_android_platform_report`, the self-check the shell calls at start.

The shell has four tabs: Home, Storage, Diagnostics and Settings. It reports honest milestone status: the SAF
picker, on-device build and Vulkan game runtime are not present yet. The shared `config.json` lives in the
app-private files folder; Android-only settings (`compile_jobs`, future selected source) live in
`android-settings.json` next to it.

Android outputs are separate from desktop outputs: `android/`, `build/android/` and the
`target/aarch64-linux-android/` cargo target. No desktop build scripts were changed.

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

## Milestone-B checks to run on the phone

1. **Install and launch:** install, start, and confirm the EmblemWeave shell draws with the logo and four tabs. Take
   a screenshot and record device model, Android version and SDK level (the Diagnostics tab shows the SDK).
2. **Home:** Storage and Native runtime lines should be green if the probe and `libfefw_rt.so` self-check pass. If
   the native bridge fails, copy the Diagnostics report; it names the missing library or failed check.
3. **Storage:** check the app-private path, free space and the probe result. This only tests app-private storage,
   not SAF.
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

* No Storage Access Framework picker yet (milestone E). "Choose .nup package" and "Choose extracted game folder"
  only report that the picker is not connected.
* No game build, no PC-assisted game build, no Vulkan game runtime, no gameplay, no touch controls, and no mods.
* Full desktop launcher pages are compiled into the shared library but not routed in the Android shell.
* `rfd` dialogs are replaced by the picker shim; desktop builds are unaffected.
