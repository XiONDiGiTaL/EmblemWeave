# WeaveCore Android game host (milestones C/D and PC-assisted lifted game)

Separate Gradle project and APK for the WeaveCore runtime on Android (`com.emblemweave.game`). It does not share
package, Activity, native library, staged data or build scripts with the Rust launcher shell in `android/`
(`com.emblemweave.android`). Both Android projects compile the shared Java SAF bridge and storage rules from
`android/shared/src/main/java/com/emblemweave/saf` (`SafBridge.java` and `ImportRules.java`) so Android's picker and
staging behaviour match; the two packages still do not share staged files.

## What it builds

`scripts/android/build-game.sh` runs CMake with the NDK r28c (`28.2.13676358`) toolchain for `arm64-v8a` and then
Gradle:

* `libnxrt.a`, `libnxrt_gfx.a`, `libnxrt_game_fortunesweave.a` and `libSDL3.a` (SDL3 3.4.20 static, Android video/audio/JNI;
  OpenGL ES and the SDL Java copy step are off).
* **PC-assisted lifted game:** when `work/lift/fortunesweave` (or `--lifted DIR`) holds the six generated module folders from
  the PC lifter (`main` 153 translation units, `sdk` 50, `subsdk0` 5, `subsdk1` 14, `subsdk2` 3, `rtld` 1), each
  module is compiled into a static library for the AArch64 baseline and linked with
  `game-build/weavecore/src/weavecore_main.cpp`, `weavecore_cpu.h` (no x86 CPUID check; `WEAVECORE_CPU_NEEDS=0`) and `nxrt_game_fortunesweave`.
  The generated C++ is not committed and no x86 flags (`-mcx16`, FMA/AVX) are passed.
* Without lifted sources the same project builds the milestone C/D graphics-shell test scene; `--scene` forces it.
* `libmain.so`: SDL3 + runtime + graphics shell (+ lifted modules and `weavecore_main.cpp` when present) + `SDL_main` +
  `JNI_OnLoad` + the game APK's `GameDataNative` JNI import helpers (`native/src/import_android.cpp`) + the
  Android-only touch-control `TouchPadNative` JNI functions (`native/src/touch_android.cpp`) + the Android-only GPU /
  Vulkan capability probe (`native/src/gpu_android.cpp`, JNI `GpuCapabilityNative`), stripped and 16 KB page
  aligned.
* Java in `com.emblemweave.game`: `EmblemWeaveImportActivity` (launcher entry and import flow/UI), `GpuStatusSection`
  (GPU probe panel and Start game gate), `TouchSettingsSection` (import-screen touch toggle and reset), `ImportUi`
  (shared colors and view builders), `GameDataNative` (JNI wrappers, including a direct `close` for detached
  descriptors), `TouchControlsConfig` (JSON settings), `TouchControlsView` (overlay, touch handling, settings dialog
  and drag-to-move edit mode), `TouchPadNative` (JNI wrappers), `GpuCapabilityNative` (GPU/Vulkan probe wrapper and
  safe JSON fallback) and `EmblemWeaveGameActivity` (`SDLActivity` host with the GPU gate, overlay and
  physical-controller detection).
* Shared Java in `com.emblemweave.saf` (`android/shared/src/main/java`, compiled into both APKs): `SafBridge`
  (picker, persisted grants, seekable `.nup` descriptor, document-tree scan, folder staging and staged-directory
  swap) and `ImportRules` (512 MiB preflight margin, byte formatting, safe `.nup` link names, `lstat`-based
  symlink-safe tree deletion and the shared staged-directory swap/rollback rule). The margin, preflight arithmetic,
  link-name rules and tree deletion share the launcher's `saf.rs` rules; the game import messages use its own wording.
* `app/build/outputs/apk/{debug,release}/app-debug.apk` / `app-release.apk` (debug/release signed, arm64-v8a only,
  official EmblemWeave launcher icon).

Android-specific CMake settings (`native/CMakeLists.txt`): `NXRT_PLATFORM_ONLY=OFF`, `NXRT_BUILD_GFX=ON`,
`NXRT_BUILD_TESTS=OFF`, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, `NXRT_ASTC2BC7=OFF` (the C++ transcoder is
x86/AVX2/SSE only), `ANDROID_STL=c++_static`, 16 KB `LOAD` alignment (`-Wl,-z,max-page-size=16384`). The runtime's
demo and test executables and the Linux link check are skipped on Android.

## What runs

### Import screen and game-data layout

`EmblemWeaveImportActivity` is the launcher entry (`MAIN`/`LAUNCHER`); `EmblemWeaveGameActivity` remains exported
for adb and is started by the **Start game** button. The import screen owns Android's document pickers, copies or
links the selected data into the app-private layout, validates it and then starts the lifted game. `GpuStatusSection`
and `TouchSettingsSection` own the separate GPU check and touch-controls panels, so the Activity only calls their
probe/readiness and resume hooks.

* **`.nup` package:** **Choose .nup package** uses `ACTION_OPEN_DOCUMENT` (`*/*`, openable, read and persistable
  grant). The descriptor must be seekable (`lseek`); a pipe or streaming provider gets the launcher's clear error
  that asks for local device storage. The bridge takes a persistable read grant where the provider allows it.
  `GameDataNative.inspectNup` opens the package with the runtime's `nxrt::nup` reader, which verifies the table of
  contents SHA-256 and the folder tree, and reports the package version along with ExeFS and RomFS counts. The
  screen applies the launcher's validation preflight (ExeFS bytes plus a 512 MiB working margin free), copies the
  ExeFS with `nxrt::nup::read_file` into `source/game.partial/exefs`, atomically swaps it into `source/game`, and
  creates `live/<safe-name>.nup -> /proc/self/fd/<N>` plus `source/game/romfs.nup -> ../../live/<safe-name>.nup`.
  The descriptor is kept open process-wide so the SDL game Activity can read the `.nup` in place as its RomFS.
  `import-settings.json` records the URI, display name, access persistence and link name. If `exefs/main` is
  ZBIC-compressed, validation blocks it and **Choose prepared ExeFS folder** can pair a PC-prepared ExeFS.
* **Extracted dump folder:** **Choose extracted dump folder** uses `ACTION_OPEN_DOCUMENT_TREE`. The bridge scans the
  tree for file count, folders, reported bytes and files with unknown size, rejects unsafe names and repeated
  document IDs, and applies the launcher's staging preflight (reported bytes plus a 512 MiB margin free in app
  storage). **Stage folder into app storage** copies with a 1 MiB buffer, reports progress, supports Cancel, writes
  into `source/game.partial`, removes the partial copy on cancel or error, renames the previous `source/game` to
  `source/game.old`, swaps the new copy into `source/game`, restores the old copy if the rename fails, and writes
  `source/game.staged.json`. The old `.nup` descriptor and live link are closed and cleared after the swap.
* **Prepared ExeFS pairing:** **Choose prepared ExeFS folder** uses `ACTION_OPEN_DOCUMENT_TREE`, scans and
  preflights the selected folder, and copies it into `source/exefs-staged` with the same Cancel flow. A worker then
  swaps only `source/game/exefs` (old `exefs` to `exefs.old`, the staged `exefs/` subfolder or a folder with direct
  `main` modules into place, delete the backup) and validates again. It leaves `source/game/romfs`, `romfs` or the
  live `source/game/romfs.nup` link untouched. Choose the folder `tools/nso/prepare_exefs.py` wrote (it contains
  `main`, `rtld`, `sdk`, `subsdk0`, `subsdk1` and `subsdk2` directly), or a folder that has `exefs/main`. The button
  is enabled when staged game data exists, so a `.nup` import or a raw dump folder import can be paired without
  copying the whole dump again.
* **Saved source restore:** on a fresh process a saved `.nup` URI is reopened through its persisted grant, the live
  link and `source/game/romfs.nup` are recreated from the new descriptor, the paired `source/game/exefs` is kept, and
  validation runs again. A saved folder is reused from `source/game` only when `source/game.staged.json` matches the
  saved URI and staged path. Legacy data staged by adb under `source/game` is detected and validated without a saved
  import record. A lost or revoked permission shows a clear message and re-pick path.
* **Validation:** the native validator in `native/src/import_android.cpp` checks the staged `source/game`:
  the six ExeFS modules the lifted runtime loads (`main`, `rtld`, `sdk`, `subsdk0`, `subsdk1`, `subsdk2`), NSO0
  headers, ZBIC flags (bit 7 of the NSO flags word), the `main` build ID against the lifted build
  (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`, version 131072), and the RomFS (extracted `romfs/` folder with the
  launcher's `Fs.bin.zst` content-index warning, or `romfs.nup` opened with `nxrt::nup` and a non-empty RomFS tree).
  **Start game** is enabled only when the staged data is bootable. **Validate again** reruns the checks.
* **ZBIC limit and PC pairing:** the reference `.nup` and the raw dump store the same ZBIC-compressed `exefs/main`
  (NSO flags `0xbf`, 12,025,628 bytes in the reference package). The game host cannot decode ZBIC on the device, and
  the GPL-2.0 Python `zbic` package is not shipped or linked. Validation reports a blocking ExeFS error naming
  `tools/nso/prepare_exefs.py`. The supported workaround is PC-assisted: import the `.nup` in place (or stage a raw
  dump folder), run `prepare_exefs.py` on the PC, press **Choose prepared ExeFS folder**, choose the folder it wrote,
  and let the app pair that uncompressed ExeFS with the already staged RomFS. The pairing keeps the live `.nup`
  descriptor or staged `romfs` folder intact, so the whole dump is not copied again. Importing a prepared dump folder
  (uncompressed `exefs/` plus `romfs/`) also validates without a separate pairing step.

### Runtime GPU and Vulkan capability check

Before any runtime or game initialization, the game host checks the device's Vulkan loader, physical devices and
Vulkan 1.3 features. The probe is Android-only (`native/src/gpu_android.cpp`, JNI wrapper
`GpuCapabilityNative.java`); desktop builds are unchanged.

* **Probe:** `dlopen` loads `libvulkan.so`, then `libvulkan.so.1`. It resolves `vkGetInstanceProcAddr` and its own
  function pointers (it does not touch volk's globals and does not create a logical device), reads
  `vkEnumerateInstanceVersion`, creates a probe instance, enumerates every physical device and applies the same
  pre-surface rules as `runtime/src/gfx/vk_device.cpp`: device API version at least 1.3, core `dynamicRendering` and
  `synchronization2` features, `VK_KHR_swapchain`, and a graphics+compute queue family. Presentation support needs
  the real window surface, so `vk_device.cpp` still checks `vkGetPhysicalDeviceSurfaceSupportKHR` later. On a 1.2
  device the probe queries the KHR dynamic-rendering and synchronization2 feature structs and timeline semaphores
  only to report whether a future 1.2 compatibility path could apply; it does not enable that path.
* **Clear diagnostic:** the report is JSON with loader name/version, per-device name, vendor/device IDs, API version,
  driver version, memory, feature/extension flags, eligibility and the failing reasons. The readable `diagnostic`
  text names the loader shortfall (`the Vulkan loader offers Vulkan 1.2.0, but this build requires Vulkan 1.3`), a
  failed Vulkan 1.3 instance (it falls back to a lower instance only to enumerate devices for the diagnostic, saves
  the original `VkResult`, and still reports the device as unavailable), or each rejected GPU with its reasons
  (`Vulkan 1.3 is not supported (device reports 1.2.0)`, `dynamic rendering is missing`, `synchronization2 is
  missing`, `VK_KHR_swapchain is missing`, `no graphics+compute queue family`, or `Vulkan 1.3 feature query
  unavailable` when the diagnostic instance is below 1.1), plus the fallback note described below.
* **Import screen:** `GpuStatusSection` shows a **GPU and Vulkan check** section with `Checking GPU and Vulkan
  support`, then either `Vulkan 1.3 GPU ready` (green, with the GPU summary) or `Vulkan 1.3 GPU unavailable` (red,
  with the full diagnostic). The probe runs on the import worker, never on the UI thread. **Start game** stays
  disabled until the probe reports a usable GPU, and `startGame()` rechecks the result through the section's
  `startBlockedMessage()`. Probe/library failures are returned as an unavailable report instead of throwing into the UI.
* **Game Activity:** `EmblemWeaveGameActivity` probes again in `onCreate` after `SDLActivity` loads `libmain.so`. If
  no Vulkan 1.3 GPU is usable, it shows a non-cancelable **Cannot start the game** dialog with the diagnostic, returns
  `false` from the `SDLActivity.canStartNativeThread()` hook so `SDLActivity` never starts the SDL native thread
  (normal Activity lifecycle callbacks still run), does not attach touch controls, and closes on **Close**.
* **Native host gate:** `SDL_main` in `native/src/main_android.cpp` calls `android_gpu_ready()` before any runtime,
  log or lifted-game initialization. On failure it logs `GPU startup check failed:` with the full diagnostic to
  logcat tag `EmblemWeaveGame`, writes `files/EmblemWeave/nxrt_android_error.txt` (overwriting an older error file)
  and returns exit code 3. This covers direct `EmblemWeaveGameActivity` or adb launches that bypass the import
  screen. Probe results are also logged as `GPU capability:` lines (loader summary and one line per GPU).
* **Manifest:** `android.hardware.vulkan.version` `0x00403000` remains `required=true`; the build still requires
  Vulkan 1.3 and the runtime check supplies the device-level reason when an install or launch reaches an unsupported
  device.

### Vulkan below 1.3: fallback investigation

No fallback below Vulkan 1.3 is enabled in this build. The investigation found:

* **Current dependency is broad:** `vk_device.cpp` rejects a loader or device below 1.3, creates the instance and
  device for 1.3, chains `VkPhysicalDeviceVulkan13Features` unconditionally, queries
  `VkPhysicalDeviceVulkan13Properties` and sets VMA's `vulkanApiVersion` to 1.3. The ImGui overlay backend also
  hardcodes `ApiVersion = VK_API_VERSION_1_3`. The renderer, scene, overlay and NVN backend call the Vulkan 1.3 core
  commands `vkCmdBeginRendering`, `vkCmdPipelineBarrier2` and `vkQueueSubmit2` in many places (including NVN replay,
  present pass and mask clear).
* **Safe candidate: Vulkan 1.2 plus `VK_KHR_dynamic_rendering` and `VK_KHR_synchronization2`.** A 1.2 device that
  exposes both extensions with their features, core timeline semaphores, `VK_KHR_swapchain` and a graphics+compute
  queue is reported by the probe as `fallback12Candidate`. Supporting it needs a separate device-layer change: use
  the KHR feature structs instead of `VkPhysicalDeviceVulkan13Features`, query the 1.3-promoted property structs
  through their extensions (for example subgroup size control and `maintenance4`), enable the KHR extensions and
  call their promoted entry points where a 1.2 driver does not expose the core name, pass the real API version to
  VMA and the ImGui backend, lower the manifest `uses-feature` version to 1.2, and validate shaders and rendering on
  hardware. None of that is enabled: there is no device to test it on, and an untested path could corrupt rendering
  or crash instead of stopping cleanly. `vk_device.cpp` still rejects the device before device creation.
* **Vulkan 1.1 or 1.0 is not a safe small fallback:** replacing core dynamic rendering and synchronization2 with
  render passes and legacy barriers/submits touches the renderer, NVN replay/present/mask-clear, overlay and test
  scene and is a large renderer rewrite. The recommendation is to keep pre-1.2 devices unsupported with the clear
  diagnostic and consider only the 1.2 KHR-extension path if device coverage justifies it. The probe's fallback note
  says explicitly when a device is a 1.2 candidate and when no device has the required extension pair.
* **Loader version matters too:** the probe reads the loader version separately from the physical-device API
  version. A device with a capable GPU behind a loader below 1.3 is reported as a loader shortfall, not as a GPU
  feature failure.

### On-screen touch controls

The game host shows a configurable touch gamepad over `SDLSurface` when no physical controller is connected. The
implementation is Android-only: the shared runtime, desktop CMake and desktop builds are unchanged.

* **Controls:** left stick (move), right stick (look/camera), A/B/X/Y face buttons (A south, B east, X west, Y north),
  ZL/L/R/ZR shoulder pills, `-` (Back/Minus) and `+` (Start/Plus), a `TOUCH` settings pill at bottom center, and two
  optional groups: D-pad (8-way, single pointer) and L3/R3 stick-click buttons. A stick sends a clamped analog vector
  after the configurable touch dead zone; the game's existing `[pad]` dead zone and mappings then apply.
* **Virtual gamepad:** `native/src/touch_android.cpp` attaches an SDL virtual Xbox-layout gamepad (vendor `0x045e`,
  product `0x028e`, name `EmblemWeave Touch`; SDL face labels A/B/X/Y) and sets its buttons and axes through
  `SDL_SetJoystickVirtualButton` / `SDL_SetJoystickVirtualAxis`. The existing `platform.cpp` gamepad poll, `pad_map.cpp`,
  prompt style and pad settings therefore work without a parallel input path. ZL/ZR are full-press trigger axes
  (`-32768` rest, `32767` pressed).
* **Attach timing:** the overlay asks `TouchPadNative.setActive(true)` and retries every 150 ms until SDL reports both
  joystick and gamepad subsystems initialized (`SDL_WasInit`); it never initializes SDL itself, so the runtime's
  `platform::init()` hint order and joystick/gamepad setup are unchanged. The virtual pad is attached after that point;
  button and stick state recorded while the attach is still pending is kept and applied when the pad attaches.
* **Physical controllers:** `EmblemWeaveGameActivity` listens to `InputManager` `InputDeviceListener` add/remove/change
  events and scans `InputManager.getInputDeviceIds()` for a device with `SOURCE_GAMEPAD` or `SOURCE_CLASS_JOYSTICK`.
  While one is connected the overlay is set `GONE`, all touch input is released, and the virtual pad is closed and
  detached so the game sees only the physical controller. When the controller disconnects, the overlay returns and the
  virtual pad is attached again. The app's virtual pad is native SDL state, not an Android `InputDevice`, so it never
  triggers this check.
* **Lifecycle and focus:** the overlay is hidden and the virtual pad detached on activity pause (for example when the
  game is backgrounded), and reattached on resume when still wanted. All held buttons/sticks are released on pause,
  window focus loss, controller connection, opening the settings dialog, and disable/edit-mode changes. Touches that
  start outside a control return `false` from the overlay so `SDLSurface` below receives them unchanged; a touch that
  starts on a control is tracked by pointer id (multi-touch sticks, buttons and D-pad work together) and buttons
  release if the finger slides off.
* **Settings:** tap `TOUCH` to open the in-game dialog: enable/disable the overlay, size (70-150%), opacity (20-100%),
  touch dead zone (0-35%), mirror layout for left-handed play, show D-pad, show L3/R3 stick clicks, **Move controls...**
  (drag controls to new positions, then tap `DONE`), and **Reset defaults**. Changes apply live and are saved to
  `files/EmblemWeave/touch-controls.json` (the same folder as `import-settings.json`). The import screen's
  `TouchSettingsSection` shows the **Touch controls** section with the enable checkbox and **Reset touch controls to
  defaults**, and reloads the file on resume so changes made in game are not overwritten. If the overlay is disabled (or hidden by a connected
  controller), use the import screen or edit the JSON file to enable it again.
* **Configuration file:** `touch-controls.json` contains `enabled` (default `true`), `opacity` (default `0.60`),
  `scale` (default `1.00`), `mirror` (default `false`), `showDpad` (default `false`), `showStickClicks` (default
  `false`), `deadZone` (default `0.05`) and `positions` (keys `move`, `look`, `face`, `zl`, `l`, `r`, `zr`, `minus`,
  `plus`, `dpad`, `l3`, `r3`, each `{ "x": 0..1, "y": 0..1 }` inside the safe area). Out-of-range or non-finite
  values fall back or clamp to these limits. Defaults: left stick `(0.150, 0.680)`, look stick `(0.840, 0.700)`,
  face cluster `(0.840, 0.320)`, ZL/L/R/ZR at `y=0.095` (`x=0.080/0.200/0.800/0.920`), minus/plus
  `(0.445/0.555, 0.085)`, D-pad `(0.385, 0.720)`, L3/R3 `(0.070/0.930, 0.885)`.
* **Safe areas:** the overlay applies system bar and display cutout insets (API 30+ `WindowInsets.Type.systemBars() |
  WindowInsets.Type.displayCutout()`, older `getSystemWindowInset*` fallback) and lays controls out inside that padded
  rectangle; dragging clamps each control's half extent inside the safe area.
* **Not included:** no rumble/haptic feedback from the virtual pad to the phone, no analog trigger travel (ZL/ZR are
  digital), and no game on-screen menus beyond the touch settings dialog.

### Lifted game (PC-assisted)

`native/src/main_android.cpp` (`SDL_main`) locates staged game data in the app-private internal or app-specific
external files folder. It checks `EmblemWeave/source/game`, `EmblemWeave/game`, `EmblemWeave` and the folder itself;
`WEAVECORE_ANDROID_GAME_DIR` overrides the search when set. The folder must contain `exefs/` and one of `romfs/`
(directory), `romfs` (file) or `romfs.nup` (file). The runtime reads a `.nup` package directly as the RomFS image.
`exefs/main` must be the uncompressed NSO, not the dump's ZBIC-compressed copy.

`SDL_main` builds the command line `weavecore --exefs <dir>/exefs --romfs <dir>/romfs[.nup] --ini <app files>/EmblemWeave/emblemweave.ini
--log <app files>/EmblemWeave/nxrt_android.log` and installs the logcat sink before calling `weavecore_android_main()`;
`weavecore_android_log_hook()` reapplies it after `nxrt::init()` opens the log file, so init and fatal-boot lines reach
logcat tag `EmblemWeaveGame` as well as the file. If no data is found, the host logs every checked path and writes
`files/EmblemWeave/nxrt_android_error.txt`; it does not run the test scene as a silent fallback.

The dump source is still read on the PC for the initial ExeFS preparation: `tools/nso/prepare_exefs.py` writes an
uncompressed `main` (needs Python `zbic` and `lz4`). The import screen can pair that prepared folder with an imported
`.nup` or staged raw dump through **Choose prepared ExeFS folder**, or the user can stage a prepared dump folder
(`exefs/` plus `romfs/`) directly. The old PC staging plus adb push workflow remains available for manual testing;
the in-app import screen is the normal path. The launcher's SAF-staged `source/game` belongs to
`com.emblemweave.android` and is not visible to `com.emblemweave.game`.

### Graphics-shell test scene (no lifted sources)

If lifted sources are absent (or `--scene` is used), `SDL_main` installs the NVN front end and runs
`nxrt::gfx::run_scene` with the built-in test scene (1280x720, FIFO, unlimited frames) until SDL reports
quit/terminate. That exercises the SDL3 Android window, Vulkan surface, device, swapchain and present path, not the
game.

## Android lifecycle

* `SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0` is set before SDL init so the event loop keeps running while paused.
* SDL3 delivers `WILL/DID_ENTER_BACKGROUND`, `WILL/DID_ENTER_FOREGROUND` and `TERMINATING` only to event watchers; it
  does not queue them. `platform.cpp` registers `lifecycle_watch` with `SDL_AddEventWatch`. The watcher stores the
  desired state in atomics (`app_active()`, audio suspend); the main thread calls `set_sdl_output_suspended()` and
  logs the transition after the event pump, outside SDL's watcher lock. `platform::surface_available()` reports
  whether SDL's Android window property still has an `ANativeWindow`.
* On background, the graphics path calls `Renderer::suspend_surface()`: waits for the GPU, destroys the swapchain
  and then releases the `VkSurfaceKHR` through `Device::release_surface()` while the native window is still valid;
  audio sinks are paused and cleared streams drop writes. On foreground, `Device::recreate_surface()` creates a new
  `VkSurfaceKHR` from SDL's current native window and the renderer rebuilds the swapchain at the current pixel size.
* `VK_ERROR_OUT_OF_DATE_KHR` / `VK_ERROR_SURFACE_LOST_KHR` (and a failed swapchain/surface query) trigger the same
  suspend/rebuild path; a lost surface is released and recreated on the next frame. Resize/pixel-size events
  recreate the swapchain at the new size (rotation, multi-window). Minimize/restore and quit go through the SDL
  event queue and `platform::translate()`.
* Audio focus and call interruptions are not handled separately; background/foreground suspension is the only audio
  pause path in this host. The lifted game loop keeps running while backgrounded (presentation and audio writes are
  suspended); guest execution is not paused.

## Official launcher icon

Both this project and the launcher use `tools/make_android_icons.py` output generated from
`assets/branding/icon-source.png`: adaptive foreground/background layers (`mipmap-anydpi-v26`, background `#081838`,
60 dp artwork: about 0.16% of opaque pixels fall outside the 72 dp circular mask and about 2% outside the 66 dp
safe circle at the outer wing tips) and density-specific legacy icons (`mipmap-*`). The manifests declare
`android:icon="@mipmap/ic_launcher"` and `android:roundIcon="@mipmap/ic_launcher_round"`. The source logo is only read.

## Commands

```bash
export ANDROID_SDK_ROOT="$PWD/tmp/android-sdk"   # or android-game/local.properties with sdk.dir=...
scripts/android/build-game.sh                    # native + debug APK (lifted when work/lift/fortunesweave exists)
scripts/android/build-game.sh --native-only      # libmain.so only
scripts/android/build-game.sh --scene            # force the graphics-shell test scene
scripts/android/build-game.sh --lifted DIR       # require generated sources in DIR
JOBS=10 scripts/android/build-game.sh            # parallel native build (default JOBS=4)

# release signing: set EMBLEMWAVE_KEYSTORE, EMBLEMWAVE_KEYSTORE_PASSWORD, EMBLEMWAVE_KEY_ALIAS,
# EMBLEMWAVE_KEY_PASSWORD (or an ignored android-game/keystore.properties), then:
scripts/android/build-game.sh --release

# install/log on a connected device (not run: no device was attached)
scripts/android/install-apk.sh --game            # opens EmblemWeaveImportActivity
"$ANDROID_SDK_ROOT/platform-tools/adb" logcat -s EmblemWeaveGame SDL
# inspect the saved touch settings (debug build only; the release APK is not debuggable)
"$ANDROID_SDK_ROOT/platform-tools/adb" exec-out run-as com.emblemweave.game \
    cat files/EmblemWeave/touch-controls.json
```

`build-game.sh` runs Gradle `clean` before its selected APK task, so a later build removes the other variant's APK.
To keep both APKs under `app/build/outputs/apk/`, run the other variant's Gradle task without `clean` afterwards.

## Verified

* PC-assisted lifted build with touch controls and GPU capability check (2026-12-31, NDK r28c, `JOBS=10`): all
  six lifted modules (226 shards + 6 module descriptors) compile for `arm64-v8a` and link with `weavecore_main.cpp`,
  `import_android.cpp`, `touch_android.cpp`, `gpu_android.cpp` and `nxrt_game_fortunesweave` into `libmain.so` (172,851,664
  bytes). It is ELF64 AArch64 `DYN`, every `LOAD` segment is 0x4000 (16 KB) aligned, and it exports `SDL_main`,
  `weavecore_android_main`, `weavecore_android_log_hook`, `JNI_OnLoad`, the four `Java_com_emblemweave_game_GameDataNative_*`
  functions, the five `Java_com_emblemweave_game_TouchPadNative_*` functions (`nativeIsReady`, `nativeSetActive`,
  `nativeSetButton`, `nativeSetStick`, `nativeReset`), `Java_com_emblemweave_game_GpuCapabilityNative_nativeProbe`,
  `nx_hle_zstd_multiframe` and all six `nxmod_*` descriptors and `nxmod_*_abi` values. The build log ends with
  `Linking CXX shared library` and `native library ready`.
* Java compile (2026-12-31): all game APK Java sources compile with `javac -source 17 -target 17` against the
  Android 35 platform jar, and Gradle `compileDebugJavaWithJavac` / `assembleDebug` / `assembleRelease` pass. The
  GPU-check rebuild includes `GpuCapabilityNative`, the **GPU and Vulkan check** section (now `GpuStatusSection`) and
  the unsupported-GPU dialog/startup gate in `EmblemWeaveGameActivity`; release DEX inspection confirms
  `GpuCapabilityNative` is packaged (debug APK stores Java classes in `classes2.dex`/`classes3.dex`).
* Refactor (2027-01-01): `GpuStatusSection`, `TouchSettingsSection` and `ImportUi` are split from
  `EmblemWeaveImportActivity`, and `SafBridge`/`ImportRules` now live once in `android/shared/src/main/java` for both
  the launcher and game APKs. Gradle `:app:compileDebugJavaWithJavac` passes for both Android projects.
* `app-debug.apk` (173,323,448 bytes) and `app-release.apk` (173,289,262 bytes) (`com.emblemweave.game`,
  versionCode 1, versionName `0.1.48-android.1`): only `arm64-v8a`, `lib/arm64-v8a/libmain.so` (172,851,664 bytes)
  stored uncompressed and 16 KB aligned, `zipalign -c -P 16 4` passes, and both verify with APK Signature Scheme v2
  (debug key for debug; the local development release key `CN=EmblemWeave Development`, SHA-256
  `1dbd8982f4e225b03abc0c22abb6a9985ef42194853e469f6219c852bb2e7bcb`, for release). `aapt2` reports
  `EmblemWeaveImportActivity` as the launchable activity, `EmblemWeaveGameActivity` exported without a launcher
  filter, the manifest icon and the `arm64-v8a` native code. The release build fails with a clear Gradle error when
  release signing is not configured. `--release` ran with Gradle `clean`; `assembleDebug` then ran without `clean` so
  both APKs remain. No desktop build scripts, desktop CMake or shared runtime sources were changed for touch controls
  or the Android-only GPU capability check.
* PC ExeFS staging (2026-12-31): `prepare_exefs.py --exefs "X:/Dump/FortunesWeave/131072/exefs" --out tmp/fortunesweave-exefs
  --game fortunesweave` with Python 3.14, `zbic 1.0.1.post1` and `lz4 4.4.5` exited 0, reported build
  `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77` (version 131072), and wrote an uncompressed `main` of 35,345,176 bytes
  starting with `NSO0` (the source `main` is 12,025,628 bytes).
* The import screen's native `.nup`/ExeFS/RomFS validation helpers, Java bridge, folder staging, live-link setup,
  prepared-ExeFS pairing, saved-folder marker check, edge-to-edge insets, saved-source restore and Start game flow
  have been compiled and packaged only. `ew-nup` inspected the reference
  `.nup` on the PC (28,946,251,968 bytes, update 131072, six ExeFS entries and 252,686 RomFS files; `exefs/main` is
  the 12,025,628-byte stored copy of the ZBIC-compressed NSO). No device or emulator ran the APK; ADB lists no
  device.

## Not verified / not implemented

* No Android device or emulator is attached (`adb devices` is empty). Installation, launch, UI appearance, Vulkan
  device creation, first frame, game boot, gameplay, swapchain recreation, background/resume, rotation, audio
  suspend/resume, logcat output, saves and stability are **not run-tested**. Compilation and APK packaging do not
  prove device behaviour.
* **Game APK import is unverified on device:** `.nup` and folder picking, persisted URI grants, non-seekable
  provider errors, document-tree scan, progress/cancel, free-space preflight, `source/game` swaps, `/proc/self/fd`
  live symlinks, `.nup` ExeFS extraction, prepared-ExeFS pairing and its `exefs` swap, the saved-folder marker check,
  saved-source reopen after process death, validation display, edge-to-edge insets and the Start game handover have
  not been executed. The only compiled evidence is the Java/Gradle build and the native link.
* The lifted game host has only been compile/link checked on the host. It needs staged game data; the reference
  `.nup` and a raw dump have a ZBIC-compressed `main`, which the host cannot decode on the device. A PC-prepared
  ExeFS folder paired with the imported `.nup` or dump is the intended runnable path, but the pairing flow has not
  been run on a device.
* **GPU/Vulkan capability check is unverified on device:** the probe, its JNI JSON report, the import-screen panel,
  disabled **Start game**, game-Activity dialog, native `SDL_main` gate and `nxrt_android_error.txt` write have
  only been compiled, linked and packaged. No device ran them; loader lookup, device/extension/feature queries and
  the Vulkan-1.3 test itself still need on-device confirmation. The renderer still requires Vulkan 1.3, and the S20
  FE 5G variant's Vulkan version has not been read over ADB; if it reports below 1.3, the probe should reject it with
  the diagnostic, and the 1.2 KHR-extension fallback path is only investigated, not implemented.
* ASTC textures are not transcoded on Android (`NXRT_ASTC2BC7=OFF`); dav1d and libvpx are off. The full game may need
  the ASTC path for correct textures.
* **Touch controls are unverified on device:** no Android device or emulator ran the overlay. Not yet exercised:
  overlay drawing and labels over the Vulkan surface, touch hit testing, multi-touch sticks/buttons/D-pad together,
  non-control touches passing through to `SDLSurface`, slide-off release, settings dialog rendering and live changes,
  `Move controls...` drag edit + `DONE`, `touch-controls.json` save/load and import-screen reload/toggle/reset, safe-area
  insets/cutouts in landscape and portrait, 150 ms virtual-pad attach retry after `platform::init()`, `SDL_WasInit`
  gating, gamepad `ADDED` handling and prompt style, stick/button/trigger values reaching the game, virtual pad detach
  on pause and reattach on resume, all-input release on window focus loss, physical controller detection/hiding and
  reattach on disconnect (Bluetooth and USB), and any input latency or frame impact. These paths are compile, link and
  APK-packaging checked only.
* **Touch-control limits:** no rumble/haptic feedback from the virtual pad, ZL/ZR are digital full-press triggers only,
  and there are no game on-screen menus beyond the touch settings dialog. Physical-controller detection relies on
  Android `InputManager` reporting `SOURCE_GAMEPAD`/`SOURCE_CLASS_JOYSTICK`; a controller that Android does not list
  there cannot hide the overlay through this rule.
* No on-screen game menus, mods, add-on content staging in the import screen, ZBIC decoding on the device, or shared
  storage with the launcher (the APKs have separate packages).
* Pipeline cache persistence under the app cache directory is not added. Device loss still stops with the existing
  report and exit code 5; it does not recover in-process.
