# Android build and device workflow

**Status (2026-12-31):** milestone B scaffolding, milestone E game-data import, the milestones C/D game runtime
host and the PC-assisted lifted game build are built and packaged. Both APKs use the official EmblemWeave launcher
icons; debug and signed release APK builds are wired. Neither APK has been installed, launched or tested on a
phone yet: the S20 FE 5G is not visible to ADB in this workspace. See [ANDROID_FEASIBILITY.md](ANDROID_FEASIBILITY.md)
for the audit and milestone plan.

## What the APK contains

`com.emblemweave.android` is a `GameActivity` app with two Android ARM64 libraries:

* `libemblemweave_android.so` - the Rust/egui launcher shell (`apps/emblemweave-android` cdylib) using the shared
  `emblemweave` library and its theme, widgets, logo, config and i18n modules.
* `libweavecore.so` - the WeaveCore POSIX platform layer compiled with the Android NDK, plus
  `weavecore_android_platform_report`, the self-check the shell calls at start.

Both APKs also carry the official EmblemWeave launcher icon: adaptive foreground/background layers in
`mipmap-anydpi-v26` and density-specific legacy icons in `mipmap-{mdpi,hdpi,xhdpi,xxhdpi,xxxhdpi}`, generated from
`assets/branding/icon-source.png` by `tools/make_android_icons.py`. The source image is only read; the logo is not
redrawn or cropped.

The shell has four tabs: Home, Storage, Diagnostics and Settings. The Storage tab imports game data through the
Storage Access Framework (shared `SafBridge.java` in `android/shared/src/main/java/com/emblemweave/saf` +
`apps/emblemweave/src/android_saf.rs`). On-device building and the
Vulkan game runtime are not part of this launcher shell. The shared `config.json` lives in the app-private files folder; Android-only
settings (`compile_jobs`, `saved_source`) live in `android-settings.json` next to it. The APK requests no storage
permissions: Android's document picker grants access to the chosen file or folder.

Android outputs are separate from desktop outputs: `android/`, `build/android/` and the
`target/aarch64-linux-android/` cargo target. No desktop build scripts were changed.

## Game runtime host APK (milestones C/D and PC-assisted game)

Milestones C and D add a second, separate Android project: `engine/weavecore/android-game/` (`com.emblemweave.game`,
label `EmblemWeave Runtime`). It does not share the package, Activity, native library or Gradle files of the launcher
shell in `android/`; only the Gradle wrapper files are copies. `scripts/android/build-game.sh` builds it without
touching the launcher scripts.

* **Native library and Java import screen:** `libmain.so` statically links SDL3 3.4.20, the full `nxrt` runtime,
  `nxrt_gfx` + `nxrt_imgui`, `nxrt_game_fortunesweave`, `SDL_main`, the game APK's `GameDataNative` import helper
  (`android-game/native/src/import_android.cpp`), the Android-only `TouchPadNative` virtual-gamepad JNI functions
  (`android-game/native/src/touch_android.cpp`) and the Android-only GPU / Vulkan capability probe
  (`android-game/native/src/gpu_android.cpp`, JNI `GpuCapabilityNative`). `EmblemWeaveImportActivity` (a plain
  `Activity` and the manifest's launcher entry) owns the import flow and calls the shared `SafBridge`/`ImportRules`
  and `GameDataNative`; `GpuStatusSection` owns the GPU panel/start gate and `TouchSettingsSection` owns the touch
  toggle/reset panel. `EmblemWeaveGameActivity` extends
  `org.libsdl.app.SDLActivity` (SDL3's Java bridge, checked in under `android-game/app/src/main/java/org/libsdl/app/`),
  loads only `main`, and stays exported for adb and direct launches when data is already staged. It checks GPU
  capability in `onCreate` and, when Vulkan 1.3 is unavailable, shows a diagnostic dialog and overrides the small
  `SDLActivity.canStartNativeThread()` hook to return false so SDL never starts a native thread (normal Activity
  lifecycle callbacks still run). Otherwise it adds `TouchControlsView` above `SDLSurface` and hides it while a
  physical controller is connected.
* **PC-assisted lifted game:** when `engine/weavecore/work/lift/fortunesweave` (or the directory passed with `--lifted DIR`)
  holds the six generated module folders from the PC lifter, CMake cross-compiles all 226 generated shards and six
  module descriptor files for arm64-v8a with NDK clang and links them with `game-build/weavecore/src/weavecore_main.cpp`,
  `import_android.cpp` and `nxrt_game_fortunesweave` into `libmain.so`. `main_android.cpp` then enters `weavecore_android_main()` instead of the test scene. The generated sources
  and archives are never committed. Without lifted sources the same APK builds the graphics-shell test scene
  (`nxrt::gfx::run_scene`); `--scene` forces that fallback, and `--lifted DIR` requires the lifted sources.
* **Data layout and in-app import:** `main_android.cpp` passes `--exefs`, `--romfs`, `--ini` and `--log` to
  `weavecore_run`. It searches the app-private internal files folder and the app-specific external files folder for
  `EmblemWeave/source/game`, `EmblemWeave/game`, `EmblemWeave`, then the folder itself. The game folder must contain
  `exefs/` and one of `romfs/` (directory), `romfs` (file) or `romfs.nup` (file); the runtime reads a `.nup` package
  directly as the RomFS image. If no data is found, the host logs every checked path to logcat and writes
  `files/EmblemWeave/nxrt_android_error.txt`.
  `EmblemWeaveImportActivity` uses the shared SAF storage rules in `android/shared/src/main/java/com/emblemweave/saf`
  (`SafBridge.java` for the seekable descriptor check, persisted read grant where allowed, tree scan/staging and
  shared swap; `ImportRules.java` for the 512 MiB preflight margin, preflight arithmetic, safe link names,
  `lstat`-based symlink-safe tree deletion and staged-directory swap/rollback, with the same margin/arithmetic and
  name/deletion rules as the launcher's `saf.rs` and import-screen message wording): `source/game` staging,
  `source/game.partial`/`source/game.old` swaps, `live/<safe-name>.nup` symlinks and a direct JNI `close` for
  detached descriptors.
  **Choose .nup package** opens `ACTION_OPEN_DOCUMENT`, checks for a seekable descriptor, opens the package with
  `nxrt::nup` (table of contents SHA-256 and folder tree checked), checks free space for the ExeFS plus the 512 MiB
  margin, copies the ExeFS into `source/game.partial/exefs`, atomically swaps it into `source/game`, creates
  `live/<safe-name>.nup -> /proc/self/fd/<N>` and `source/game/romfs.nup -> ../../live/<safe-name>.nup`, keeps the
  descriptor open in the app process, and writes `import-settings.json`. **Choose prepared ExeFS folder** opens
  `ACTION_OPEN_DOCUMENT_TREE`, scans and preflights the selected PC-prepared folder, copies it into
  `source/exefs-staged`, then swaps only `source/game/exefs` (old `exefs` to `exefs.old`, the staged `exefs/`
  subfolder or direct `main` modules into place) and validates again; `romfs/`, `romfs.nup` and the live `.nup`
  link stay untouched. **Choose extracted dump folder** opens `ACTION_OPEN_DOCUMENT_TREE`, scans counts, bytes and
  unknown sizes, applies the same preflight, copies with a 1 MiB buffer and Cancel into `source/game.partial`,
  swaps it into `source/game`, writes `source/game.staged.json`, and closes any `.nup` descriptor. On a fresh process
  the saved `.nup` URI is reopened, its links are recreated and any paired `exefs` is kept before Start game; a
  saved folder is reused only when `source/game.staged.json` matches its URI and staged path. Legacy adb-staged data
  under `source/game` is still detected and validated.
  Native validation (`import_android.cpp`) reports the six required ExeFS modules (`main`, `rtld`, `sdk`, `subsdk0`,
  `subsdk1`, `subsdk2`), NSO0 headers, ZBIC flags, the `main` build ID (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`,
  version 131072) and the RomFS (extracted `romfs/` folder or `romfs.nup`). Start game is enabled only when the
  checks pass. **ZBIC limit and PC pairing:** the reference `.nup` and a raw dump store the same ZBIC-compressed
  `exefs/main` (NSO flags `0xbf`); the host cannot decode ZBIC on the device, so validation shows a blocking error
  naming `tools/nso/prepare_exefs.py`. Run that script on the PC and press **Choose prepared ExeFS folder** to pair
  the uncompressed ExeFS with the imported `.nup` or staged dump; only `exefs` is replaced, so the dump is not
  copied again. A prepared dump folder with `exefs/` and `romfs/` also imports and validates directly. ZBIC decoding
  on the device is not implemented. The launcher and game APKs remain separate packages and do not share staged
  data.
* **Android CMake branch:** the runtime defaults on Android are platform + graphics shell on, tests/demo executables
  off; SDL3 is built static with Android Java sources off and OpenGL ES off; volk loads `libvulkan.so.1` then
  `libvulkan.so`; `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, `NXRT_ASTC2BC7=OFF` (the C++ transcoder is x86-only).
  Bionic/arm64 fixes: no `<execinfo.h>` backtrace in `diag_posix.cpp`, non-SSE2 rounding in
  `FloatingPointHelper.h`, `__atomic_*` builtins instead of libc++ `std::atomic_ref` in `hid.cpp` and
  `nvn/api_device.cpp`, and AArch64 `yield`/virtual-counter helpers in `nvn_cpu.h`. The lifted modules skip the
  x86-only `-mcx16`/FMA/AVX flags and the x86 CPUID check (see `weavecore_cpu.h`), and build for the AArch64 baseline.
* **On-screen touch controls:** Android-only and configurable; shared runtime and desktop builds are unchanged.
  `TouchControlsView` draws left/right sticks, A/B/X/Y, ZL/L/R/ZR, `-`/`+`, a `TOUCH` settings pill and optional
  D-pad/L3/R3 controls over `SDLSurface`; touches outside a control return `false` so SDL receives them. The overlay
  drives `TouchPadNative` (`native/src/touch_android.cpp`), which attaches an SDL virtual Xbox-layout gamepad
  (`0x045e:0x028e`, `EmblemWeave Touch`) after `platform::init()` has initialized SDL joystick/gamepad (`SDL_WasInit`
  check with a 150 ms Java retry; the host never initializes SDL itself, and touch state recorded before the attach
  is kept and applied when the pad attaches). Existing gamepad polling, `pad_map.cpp`
  mappings, prompt style and `[pad]` dead zone then apply. `EmblemWeaveGameActivity` listens to `InputManager`
  `InputDeviceListener` and scans `getInputDeviceIds()` for `SOURCE_GAMEPAD` or `SOURCE_CLASS_JOYSTICK`; a connected
  physical controller hides the overlay and closes/detaches the virtual pad, and disconnect reattaches it. Pause
  detaches the pad, resume reattaches it when wanted, and focus loss, controller changes, dialogs and disable/edit
  changes release all held input. Tapping `TOUCH` opens a dialog for enable, size (70-150%), opacity (20-100%), touch
  dead zone (0-35%), left-handed mirror, D-pad, L3/R3 clicks, **Move controls...** drag-to-reposition edit mode and
  **Reset defaults**. Settings persist in `files/EmblemWeave/touch-controls.json`; the import screen's
  `TouchSettingsSection` has an enable checkbox and reset button and reloads the file on resume. Safe-area insets (system bars and display cutout) keep
  controls and drag clamping inside the usable rectangle. ZL/ZR are digital full-press triggers; there is no virtual
  rumble/haptic feedback.
* **Lifecycle:** `SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0` keeps the event loop running while paused. SDL3 sends the
  background/foreground/terminating events only to event watchers, so `platform.cpp` registers one with
  `SDL_AddEventWatch`. Background pauses SDL audio output, clears sinks, waits for the GPU, destroys the swapchain
  and then releases the `VkSurfaceKHR` through `Device::release_surface()`; foreground creates a new `VkSurfaceKHR`
  from SDL's current `ANativeWindow` and rebuilds the swapchain. Out-of-date/surface-lost results and
  resize/pixel-size events recreate the swapchain; a lost surface is released and recreated on the next frame.
* **Outputs (2026-12-31 PC-assisted build with the import screen, GPU capability check and touch controls):**
  `engine/weavecore/android-game/app/src/main/jniLibs/arm64-v8a/libmain.so` is 172,851,664 bytes (ELF64 AArch64,
  16 KB `LOAD` alignment, exports `SDL_main`, `weavecore_android_main`, `JNI_OnLoad`, the four
  `Java_com_emblemweave_game_GameDataNative_*` JNI functions (`inspectNup`, `extractNupExefs`, `validateGameData`,
  `closeFd`), the five `Java_com_emblemweave_game_TouchPadNative_*` functions (`nativeIsReady`, `nativeSetActive`,
  `nativeSetButton`, `nativeSetStick`, `nativeReset`), `Java_com_emblemweave_game_GpuCapabilityNative_nativeProbe`,
  all six `nxmod_*` descriptors and `nx_hle_zstd_multiframe`).
  `app/build/outputs/apk/debug/app-debug.apk` (173,323,448 bytes) and
  `app/build/outputs/apk/release/app-release.apk` (173,289,262 bytes) are `com.emblemweave.game`, versionCode 1,
  versionName `0.1.48-android.1`, arm64-v8a only, `libmain.so` stored uncompressed and 16 KB aligned, with the
  official launcher icon. `aapt2` reports `EmblemWeaveImportActivity` as the launchable activity and
  `EmblemWeaveGameActivity` exported without a launcher filter. `zipalign -c -P 16 4` and `apksigner verify` pass for
  both debug and release; the release APK was signed with a local development key (`CN=EmblemWeave Development`), not
  an official release key. Release signing must be configured as described below. `build-game.sh` runs Gradle
  `clean`, so a later variant build removes the other APK unless the other Gradle task is run without `clean`.
  Logs go to logcat tag `EmblemWeaveGame` and `files/EmblemWeave/nxrt_android.log` (test-scene builds use
  `files/nxrt_android.log`).

```bash
export ANDROID_SDK_ROOT="$PWD/tmp/android-sdk"
scripts/android/build-game.sh                    # native + debug APK (lifted when work/lift/fortunesweave exists)
scripts/android/build-game.sh --native-only      # libmain.so only
scripts/android/build-game.sh --scene            # force the graphics-shell test scene
scripts/android/build-game.sh --lifted DIR       # require generated sources in DIR
scripts/android/build-game.sh --release          # signed release APK (needs release signing env/properties)

# Normal import path: install the game APK, open EmblemWeave Runtime (the import screen), choose
# a .nup package or an extracted dump folder with Android's picker, check validation, press Start game.
ADB="$ANDROID_SDK_ROOT/platform-tools/adb"
"$ADB" install -r engine/weavecore/android-game/app/build/outputs/apk/debug/app-debug.apk
"$ADB" shell am start -n com.emblemweave.game/.EmblemWeaveImportActivity
# Direct host launch (data must already be staged; useful for legacy checks):
"$ADB" shell am start -n com.emblemweave.game/.EmblemWeaveGameActivity
"$ADB" logcat -s EmblemWeaveGame SDL
# Saved touch-control settings (enable, size, opacity, dead zone, D-pad, mirror, positions).
# run-as works with the debug APK only; the signed release APK is not debuggable.
"$ADB" exec-out run-as com.emblemweave.game cat files/EmblemWeave/touch-controls.json

# PC-assisted ExeFS preparation. Import the .nup or dump folder in the app first, then run
# this and choose the output folder with Choose prepared ExeFS folder (the app swaps only
# exefs). A prepared dump folder (uncompressed exefs/main plus romfs/) can also be imported
# with Choose extracted dump folder.
pip install zbic lz4
python -I engine/weavecore/tools/nso/prepare_exefs.py \
    --exefs "X:/Dump/FortunesWeave/131072/exefs" --out tmp/fortunesweave-exefs --game fortunesweave

# Legacy manual ADB staging (kept for debugging; not needed with the in-app import screen):
"$ADB" shell mkdir -p /sdcard/Android/data/com.emblemweave.game/files/EmblemWeave/source/game
"$ADB" push tmp/fortunesweave-exefs /sdcard/Android/data/com.emblemweave.game/files/EmblemWeave/source/game/exefs
"$ADB" push "X:/Dump/Fire Emblem Fortune's Weave + Update 1.1.1.nup" \
    /sdcard/Android/data/com.emblemweave.game/files/EmblemWeave/source/game/romfs.nup
```

The game APK's import screen, runtime GPU/Vulkan capability check and configurable on-screen touch controls are
implemented and packaged but have not been run on a device. The `.nup` file is never placed in an APK or Git. See
`engine/weavecore/android-game/README.md` for the verified build facts, the Vulkan 1.2 fallback investigation and
the full list of unverified behaviour.

**GPU/Vulkan capability check that still needs device testing (no device or emulator was attached):**

1. Launch `EmblemWeaveImportActivity` and watch the **GPU and Vulkan check** section: it first shows
   `Checking GPU and Vulkan support`, then `Vulkan 1.3 GPU ready` or `Vulkan 1.3 GPU unavailable` with the full
   diagnostic (loader name/version, each GPU name, API version, driver version, memory, feature/extension flags and
   reasons). Compare it with `adb shell getprop ro.hardware.vulkan`, `adb shell dumpsys SurfaceFlinger | grep -i -E
   'GLES|Vulkan|GPU'` and `adb logcat -s EmblemWeaveGame | grep -E 'GPU capability|GPU startup check'`.
2. On a Vulkan 1.3 device, confirm Start game is enabled only after both the GPU check and game-data validation pass,
   and that a direct `EmblemWeaveGameActivity` launch logs `GPU capability:` and enters the host without a GPU gate
   error.
3. On a device or emulator below Vulkan 1.3 (if one is available), confirm the panel stays red and names the exact
   shortfall (`the Vulkan loader offers Vulkan ...`, `Vulkan 1.3 is not supported (device reports ...)`, missing
   dynamic rendering / synchronization2 / swapchain / queue), Start game stays disabled, a direct
   `EmblemWeaveGameActivity` launch shows the **Cannot start the game** dialog without starting SDL, and
   `files/EmblemWeave/nxrt_android_error.txt` contains the same diagnostic. Record whether the probe reports
   `Vulkan 1.2 KHR dynamic rendering + synchronization2 candidate`; the 1.2 fallback is investigated only and must
   not start the game in this build.
4. Confirm the probe does not crash or hang when `libvulkan.so` is missing or broken (emulator image without Vulkan)
   and that the wrapper returns an unavailable report instead of throwing.

**Touch controls that still need device testing (no device or emulator was attached):**

1. Overlay drawing over the Vulkan surface in landscape and portrait, label legibility, default layout on a 16:9 and
   a 20:9 screen, and system bar/display cutout safe-area insets.
2. Touch hit testing for every control, multi-touch use of move stick + look stick + face buttons + shoulders +
   D-pad together, slide-off button release, and touches outside controls reaching `SDLSurface` unchanged.
3. Virtual gamepad attach after `platform::init()` (`touch pad attached` in logcat; no attach failure after the 150 ms
   retries), gamepad `ADDED` handling, in-game movement/look/aim with both sticks, every face/shoulder/trigger/menu
   button, optional D-pad (including diagonals) and L3/R3, and the game's prompt style and dead-zone settings.
4. `TOUCH` dialog: enable toggle, size, opacity, dead-zone slider, mirror, D-pad, L3/R3, **Move controls...** drag and
   `DONE`, **Reset defaults**; persistence across an app restart; import-screen checkbox/reload/reset not overwriting
   in-game changes.
5. Behaviour when the overlay is disabled: hidden and no touches consumed; re-enable from the import screen or
   `touch-controls.json`.
6. Physical controller rule with Bluetooth and USB gamepads: overlay hides and virtual pad detaches on connect
   (`touch pad detached`, `Physical controller connected`), game uses only the physical pad, and overlay/virtual pad
   return on disconnect. Check that InputManager reports the device as `SOURCE_GAMEPAD`/`SOURCE_CLASS_JOYSTICK`.
7. Pause/background/resume: input released, virtual pad detached on pause and reattached on resume, no stuck button
   or stick, no crash on activity destroy, and all input released when a dialog or system window takes focus.
8. Input latency, frame-time impact of touch moves, logs for `touch pad` attach/detach failures, and behaviour with
   SDL joystick init delayed or unavailable.

PC ExeFS staging was verified on 2026-12-31 with Python 3.14, `zbic 1.0.1.post1` and `lz4 4.4.5`: the command above
reported build `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77` (version 131072) and wrote `tmp/fortunesweave-exefs/main` as an
uncompressed 35,345,176-byte NSO (`NSO0` header) from the dump's 12,025,628-byte `main`. Pushing data to the device,
using the import screen and launching the APK were not run because ADB listed no device.

## Prerequisites

* Android SDK at `ANDROID_SDK_ROOT` or `ANDROID_HOME` (or `sdk.dir` in `android/local.properties`):
  platform `android-35`, build-tools `35.0.0`, platform-tools, and NDK `28.2.13676358` (NDK r28c; any r28+ that
  supports 16 KB alignment should work).
* JDK 17 or newer (JDK 19 was used here).
* Rust with the `aarch64-linux-android` target (`rustup target add aarch64-linux-android`), CMake 3.25+ (the runtime and game host require 3.25; the launcher's native module accepts 3.22), Ninja,
  Bash, and (for PC staging of the dump's compressed `main`) the Python packages `zbic` and `lz4`
  (`pip install zbic lz4`).
* `android/local.properties` must name the SDK (`sdk.dir=...`, ignored by git) or the scripts read the environment.
* The Gradle wrapper (`android/gradlew`, `gradlew.bat`, `gradle/wrapper/`) is committed; it uses Gradle 8.14 and AGP
  8.11.1. On first use it downloads Gradle/AGP and `androidx` dependencies from Google Maven.

## Build

```sh
# Regenerate the official launcher icons (only needed after the branding source changes)
python tools/make_android_icons.py

# native libraries only: libweavecore.so + libemblemweave_android.so into jniLibs/arm64-v8a
scripts/android/build-deps.sh

# debug APK (runs build-deps.sh first)
scripts/android/build-apk.sh

# signed release APK (release signing must be configured, see below)
scripts/android/build-apk.sh --release
```

Outputs:

* `android/app/src/main/jniLibs/arm64-v8a/libweavecore.so` (gitignored)
* `android/app/src/main/jniLibs/arm64-v8a/libemblemweave_android.so` (gitignored)
* `android/app/build/outputs/apk/debug/app-debug.apk` (32,916,001 bytes with the current 2026-12-31 build; gitignored)
* `android/app/build/outputs/apk/release/app-release.apk` (signed; 31,263,645 bytes with the current 2026-12-31 build; gitignored)
* native CMake build tree: `build/android/native/` (gitignored)
* Rust output: `target/aarch64-linux-android/android-dev/` (gitignored)

`build-deps.sh` uses the NDK CMake toolchain with `ANDROID_ABI=arm64-v8a`, `ANDROID_PLATFORM=android-26`,
`ANDROID_STL=c++_static` and builds target `weavecore`. The Rust shell uses the `android-dev` Cargo profile (release
optimization, no LTO, 16 codegen units) so a rebuild takes minutes instead of a full LTO release build. Override
`NX_ANDROID_PROFILE=release` for a full release-profile library, `JOBS` for native parallelism, and `GRADLE` to
choose a Gradle executable.

The scripts expect a POSIX shell (Git Bash on Windows or any Linux/macOS shell). They select the NDK's
`aarch64-linux-androidNN-clang(.cmd)` wrappers as `CC`/`CXX`/linker for Cargo.

## Release signing and versioning

Neither project stores a signing key or password in Git. Release builds read the keystore from environment
variables (or from an ignored `keystore.properties` file in `android/` or `engine/weavecore/android-game/` with
keys `storeFile`, `storePassword`, `keyAlias`, `keyPassword`):

```sh
export EMBLEMWAVE_KEYSTORE=/absolute/path/to/emblemweave-release.jks
export EMBLEMWAVE_KEYSTORE_PASSWORD='…'
export EMBLEMWAVE_KEY_ALIAS='…'
export EMBLEMWAVE_KEY_PASSWORD='…'
scripts/android/build-apk.sh --release
scripts/android/build-game.sh --release
```

A release task fails immediately with a clear message when this configuration is missing. Keep the keystore and
passwords outside the repository and back them up: Android only accepts an update whose signing certificate matches
the installed app. Both APKs use `versionCode 1` and `versionName 0.1.48-android.1`; increment `versionCode` for every
published update. The keystore used for a local test build is a development key, not an official EmblemWeave release
key. The game APK remains a separate package (`com.emblemweave.game`) until the launcher and game are unified.

## Install and launch over ADB

```sh
# connect the S20 FE 5G with USB debugging enabled, then check the device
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

These cover the S20 FE 5G workflow. Detect the actual model and chipset variant before interpreting any result; S20 FE
5G units ship with either Snapdragon 865 (`kona`) or Exynos 990 (`universal990`/`exynos990`), and their Vulkan feature
sets can differ.

```sh
# device identity, Android version and ABI
adb shell getprop ro.product.model
adb shell getprop ro.product.board
adb shell getprop ro.board.platform
adb shell getprop ro.hardware
adb shell getprop ro.soc.model 2>/dev/null || true
adb shell getprop ro.build.version.release
adb shell getprop ro.build.version.sdk
adb shell getprop ro.product.cpu.abilist
# RAM, storage, display refresh rate
adb shell cat /proc/meminfo | head -5
adb shell df -h /data /storage/emulated/0
adb shell wm size
adb shell dumpsys display | grep -i -E 'fps|mode|refresh|resolution'
# controllers / input devices
adb shell dumpsys input | grep -i -E 'gamepad|joystick|keyboard|Touchscreen' | head -20

# process memory (PSS/RSS) and runtime
adb shell dumpsys meminfo com.emblemweave.android
adb shell ps -A | grep emblemweave

# CPU time per thread and device thermal state
adb shell top -H -p $(adb shell pidof com.emblemweave.android)
adb shell dumpsys thermalservice

# GPU and Vulkan facts (device dependent; some OEMs restrict these)
adb shell dumpsys SurfaceFlinger | grep -i -E 'GLES|Vulkan|GPU'
adb shell getprop ro.hardware.vulkan
# The runtime logs the Vulkan instance/device API version and the reason for any device rejection.
# The game APK's capability probe logs one summary line and one line per GPU under the same tag.
adb logcat -s EmblemWeaveGame | grep -E 'GPU capability|GPU startup check'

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

`MainActivity` forwards `embSaf*` JNI calls to the shared `SafBridge.java`
(`android/shared/src/main/java/com/emblemweave/saf/SafBridge.java`). The bridge keeps one JSON status object that the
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
2. **Home:** Storage and Native runtime lines should be green if the probe and `libweavecore.so` self-check pass. If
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

9. **Game host APK import screen and host (PC-assisted lifted game):** install `com.emblemweave.game`, start
   `EmblemWeaveImportActivity`, and capture `adb logcat -s EmblemWeaveGame SDL`. Check **Choose .nup package** with the
   reference `.nup` in local storage: the picker, seekable-descriptor check, persisted-grant line, package summary,
   ExeFS copy, validation list and the blocking ZBIC error on `exefs/main` should appear; confirm Start game stays
   disabled. Check a non-seekable provider gets the local-storage message. Check **Choose extracted dump folder** with a
   small prepared dump folder: scan counts, preflight numbers, Cancel during staging (partial copy removed), complete
   staging, saved-folder marker reuse after killing the app, validation passing for an uncompressed `main`, and Start
   game opening `EmblemWeaveGameActivity`. Also check a raw dump folder is blocked by the same ZBIC error, a revoked
   grant shows the re-pick message, and a saved `.nup` reopens after process death. Check **Choose prepared ExeFS
   folder** with the reference `.nup` and the PC `tmp/fortunesweave-exefs` folder: only `source/game/exefs` should change, the
   RomFS link should remain, validation should pass, Start game should open the host, and the pair should survive a
   fresh process. Check the same pairing on a staged raw dump folder. Check the title and Start button clear the
   status and navigation bars in portrait and landscape (edge-to-edge insets), and check a missing or mismatched
   `game.staged.json` keeps the saved folder from being auto-accepted. The **GPU and Vulkan check** section must
   show `Vulkan 1.3 GPU ready` before Start game can be enabled; record its loader/GPU lines and compare them with
   `GPU capability:` logcat lines and `nxrt_android_error.txt`. If it shows `Vulkan 1.3 GPU unavailable`, that
   diagnostic is the expected gate (Start stays disabled and a direct host launch shows the dialog and returns exit
   code 3); the renderer still requires Vulkan 1.3 and the 1.2 fallback is not implemented. A test-scene build logs
   `SDL_main starting` and presents the graphics-shell scene; a lifted game build logs
   `PC-assisted lifted game starting: exefs=... romfs=...` and then the `boot` lines from `weavecore_run`. If data is
   missing, fix the paths named in `nxrt_android_error.txt`. Press Home, open from recents, lock/unlock, rotate, and
   change split-screen/multi-window state; check the log for swapchain creates/out-of-date counts and that rendering
   resumes at the new size. Kill the process and pull `files/EmblemWeave/nxrt_android.log` with `run-as` or
   `adb shell run-as com.emblemweave.game`. Import picking, staging, restore, validation, Start game, installation,
   startup, Vulkan device creation, game loading, audio, lifecycle and stability are all unverified until this is
   recorded.

Record the results as device evidence. Do not treat a successful install or shell start as validation of the game
runtime, storage import, building or gameplay.

## Native diagnostics details

`weavecore_android_platform_report` in `android/native/android_bridge.cpp` checks:

* page size is a power of two >= 4096;
* reserve/commit/protect/release of four pages and read/write protection transitions;
* clock advances across a 2 ms sleep;
* a worker thread sets a flag, signals a condition variable, and joins;
* physical core count from the platform layer;
* presence of Android's Vulkan loader (`libvulkan.so`) and `vkEnumerateInstanceVersion`.

A failed check appears as `FAILED` in the report. The bridge is packaged as `libweavecore.so`; the Rust shell loads
it with `dlopen("libweavecore.so")` in the app's linker namespace.

## Known limits in this milestone

* SAF import is implemented in source and packaged in both APKs, but picking, persistent URI grants, provider
  behaviour, folder staging, live `.nup` descriptors, saved-source restore and validation have **not** been run on a
  device yet. The game APK's import screen, native `.nup`/ExeFS/RomFS checks (including the ZBIC block), prepared-ExeFS
  pairing, saved-folder marker check, edge-to-edge insets and Start game handover are compiled and packaged only.
* Folder staging copies the whole dump into app-private storage; a virtual document-tree file layer is not
  implemented. In the game APK a `.nup` is never copied for random access; its ExeFS is copied into `source/game/exefs`
  and its RomFS is served in place through `source/game/romfs.nup` and `live/<name>.nup`. The game APK's validator
  does not stage add-on packs. zstd-packed RomFS entries are reported as a build-time note and are not unpacked
  during validation; the on-device build is not implemented yet.
* The game host can build as a PC-assisted lifted game (`scripts/android/build-game.sh` with `work/lift/fortunesweave`), but
  that build has only been compile/link checked on the PC. Gameplay, input, audio, saves, lifecycle, performance and
  thermal behaviour on the S20 FE 5G are **not verified**. The reference `.nup` and a raw dump have a ZBIC-compressed
  `exefs/main`; the host cannot decode ZBIC on the device, so the game APK's validator blocks that source and asks for
  a PC-prepared ExeFS (`tools/nso/prepare_exefs.py`), paired with the imported `.nup` or dump through **Choose
  prepared ExeFS folder** (or a prepared dump folder). That pairing has not run on a device. Configurable on-screen
  touch controls are compiled and packaged (see above) but have not run on a device; there are no on-screen game
  menus or mods yet, and the virtual pad has no rumble/haptic feedback. Backgrounding suspends presentation and audio
  writes, but the lifted game loop keeps running; guest execution is not paused. The runtime GPU/Vulkan capability
  probe gates startup and gives a clear diagnostic when Vulkan 1.3 is unavailable, but it has not run on a device;
  the renderer still requires Vulkan 1.3, the S20 FE 5G variant's Vulkan version has not been read over ADB, and the
  Vulkan 1.2 KHR dynamic-rendering/synchronization2 fallback path is investigated only (not implemented; see
  `engine/weavecore/android-game/README.md`).
* `NXRT_ASTC2BC7=OFF`: ASTC textures are not transcoded to BC7 on Android yet; the full game may need that path
  ported for correct textures.
* Full desktop launcher pages are compiled into the shared library but not routed in the Android shell.
* `rfd` dialogs are replaced by the picker shim; desktop builds are unaffected.
