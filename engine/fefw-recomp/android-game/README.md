# fefw-recomp Android game host (milestones C/D and PC-assisted lifted game)

Separate Gradle project and APK for the fefw-recomp runtime on Android (`com.emblemweave.game`). It does not share
package, Activity, native library, staged data or build scripts with the Rust launcher shell in `android/`
(`com.emblemweave.android`). Its import screen's Java SAF bridge and storage rules are adapted copies of the
launcher's `SafBridge.java` and `saf.rs` so Android's picker and staging behaviour match; the two packages still do
not share staged files.

## What it builds

`scripts/android/build-game.sh` runs CMake with the NDK r28c (`28.2.13676358`) toolchain for `arm64-v8a` and then
Gradle:

* `libnxrt.a`, `libnxrt_gfx.a`, `libnxrt_game_fefw.a` and `libSDL3.a` (SDL3 3.4.20 static, Android video/audio/JNI;
  OpenGL ES and the SDL Java copy step are off).
* **PC-assisted lifted game:** when `work/lift/fefw` (or `--lifted DIR`) holds the six generated module folders from
  the PC lifter (`main` 153 translation units, `sdk` 50, `subsdk0` 5, `subsdk1` 14, `subsdk2` 3, `rtld` 1), each
  module is compiled into a static library for the AArch64 baseline and linked with
  `game-build/fefw/src/fefw_main.cpp`, `fefw_cpu.h` (no x86 CPUID check; `FEFW_CPU_NEEDS=0`) and `nxrt_game_fefw`.
  The generated C++ is not committed and no x86 flags (`-mcx16`, FMA/AVX) are passed.
* Without lifted sources the same project builds the milestone C/D graphics-shell test scene; `--scene` forces it.
* `libmain.so`: SDL3 + runtime + graphics shell (+ lifted modules and `fefw_main.cpp` when present) + `SDL_main` +
  `JNI_OnLoad` + the game APK's `GameDataNative` JNI import helpers (`native/src/import_android.cpp`), stripped and
  16 KB page aligned.
* Java in `com.emblemweave.game`: `EmblemWeaveImportActivity` (launcher entry and import UI), `SafBridge` (picker,
  persisted grants, seekable `.nup` descriptor, document-tree scan and folder staging, adapted from the launcher),
  `ImportRules` (512 MiB preflight margin, byte formatting, safe `.nup` link names and `lstat`-based
  symlink-safe tree deletion, ported from the launcher's `saf.rs`), `GameDataNative` (JNI wrappers, including a
  direct `close` for detached descriptors) and `EmblemWeaveGameActivity` (`SDLActivity` host).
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
links the selected data into the app-private layout, validates it and then starts the lifted game.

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

### Lifted game (PC-assisted)

`native/src/main_android.cpp` (`SDL_main`) locates staged game data in the app-private internal or app-specific
external files folder. It checks `EmblemWeave/source/game`, `EmblemWeave/game`, `EmblemWeave` and the folder itself;
`FEFW_ANDROID_GAME_DIR` overrides the search when set. The folder must contain `exefs/` and one of `romfs/`
(directory), `romfs` (file) or `romfs.nup` (file). The runtime reads a `.nup` package directly as the RomFS image.
`exefs/main` must be the uncompressed NSO, not the dump's ZBIC-compressed copy.

`SDL_main` builds the command line `fefw --exefs <dir>/exefs --romfs <dir>/romfs[.nup] --ini <app files>/EmblemWeave/fefw.ini
--log <app files>/EmblemWeave/nxrt_android.log` and installs the logcat sink before calling `fefw_android_main()`;
`fefw_android_log_hook()` reapplies it after `nxrt::init()` opens the log file, so init and fatal-boot lines reach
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
scripts/android/build-game.sh                    # native + debug APK (lifted when work/lift/fefw exists)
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
```

## Verified

* PC-assisted lifted build (2026-12-31, NDK r28c, `JOBS=10`): all six lifted modules (226 shards + 6 module
  descriptors) compile for `arm64-v8a` and link with `fefw_main.cpp`/`nxrt_game_fefw` into `libmain.so`
  (172,762,168 bytes). It is ELF64 AArch64 `DYN`, every `LOAD` segment is 0x4000 (16 KB) aligned, and it exports
  `SDL_main`, `fefw_android_main`, `fefw_android_log_hook`, `nx_hle_zstd_multiframe` and all six `nxmod_*`
  descriptors and `nxmod_*_abi` values. NEEDED: `libm.so`, `libOpenSLES.so`, `liblog.so`, `libandroid.so`, `libdl.so`,
  `libc.so` (Vulkan is loaded at run time). The build log ends with `[471/472] Linking CXX shared library` and
  `native library ready`.
* `app-debug.apk` (173,168,372 bytes) and `app-release.apk` (173,150,570 bytes) (`com.emblemweave.game`,
  versionCode 1, versionName `0.1.48-android.1`): only `arm64-v8a`, `lib/arm64-v8a/libmain.so` stored uncompressed
  and 16 KB aligned,
  `zipalign -c -P 16 4` passes, and both verify with APK Signature Scheme v2 (debug key for debug; the local
  development release key `CN=EmblemWeave Development` for release). The manifest declares
  `android:icon="@mipmap/ic_launcher"`, `android:roundIcon="@mipmap/ic_launcher_round"`, and the debug APK packages
  all 12 adaptive/legacy launcher resources. `aapt2` reports the manifest icon and the `arm64-v8a` native code.
* The release build fails with a clear Gradle error when release signing is not configured. The launcher project also
  builds debug and signed release APKs with the same icon resource set and signing logic.
* PC ExeFS staging (2026-12-31): `prepare_exefs.py --exefs "X:/FEFW/FEFW ROM/131072/exefs" --out tmp/fefw-exefs
  --game fefw` with Python 3.14, `zbic 1.0.1.post1` and `lz4 4.4.5` exited 0, reported build
  `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77` (version 131072), and wrote an uncompressed `main` of 35,345,176 bytes
  starting with `NSO0` (the source `main` is 12,025,628 bytes). Device transfer and launch remain unverified: ADB lists
  no device.
* The lifted-game host has **not** been executed, on a device or otherwise; only compilation, linking and APK
  inspection are verified.
* The import screen's native `.nup`/ExeFS/RomFS validation helpers, Java bridge, folder staging, live-link setup,
  prepared-ExeFS pairing, saved-folder marker check, edge-to-edge insets, saved-source restore and Start game flow
  have been compiled and packaged only. `ew-nup` inspected the reference
  `.nup` on the PC (28,946,251,968 bytes, update 131072, six ExeFS entries and 252,686 RomFS files; `exefs/main` is
  the 12,025,628-byte stored copy of the ZBIC-compressed NSO). No device or emulator ran the APK; ADB lists no
  device.

## Not verified / not implemented

* No Android device or emulator is attached (`adb devices` is empty). Installation, startup, Vulkan device creation,
  first frame, game boot, gameplay, swapchain recreation, background/resume, rotation, audio suspend/resume, logcat
  output, saves and stability are **not run-tested**. Compilation and APK packaging do not prove device behaviour.
* **Game APK import is unverified on device:** `.nup` and folder picking, persisted URI grants, non-seekable
  provider errors, document-tree scan, progress/cancel, free-space preflight, `source/game` swaps, `/proc/self/fd`
  live symlinks, `.nup` ExeFS extraction, prepared-ExeFS pairing and its `exefs` swap, the saved-folder marker check,
  saved-source reopen after process death, validation display, edge-to-edge insets and the Start game handover have
  not been executed. The only compiled evidence is the Java/Gradle build and the native link.
* The lifted game host has only been compile/link checked on the host. It needs staged game data; the reference
  `.nup` and a raw dump have a ZBIC-compressed `main`, which the host cannot decode on the device. A PC-prepared
  ExeFS folder paired with the imported `.nup` or dump is the intended runnable path, but the pairing flow has not
  been run on a device.
* The renderer still requires Vulkan 1.3 (`vk_device.cpp` checks the loader and device API version). The S20 FE 5G
  variant's Vulkan version has not been read over ADB; if the Snapdragon or Exynos variant reports below 1.3, the
  runtime rejects it until a capability fallback is implemented.
* ASTC textures are not transcoded on Android (`NXRT_ASTC2BC7=OFF`); dav1d and libvpx are off. The full game may need
  the ASTC path for correct textures.
* No touch controls, on-screen game menus, gamepad UI, mods, add-on content staging in the import screen, ZBIC
  decoding on the device, or shared storage with the launcher (the APKs have separate packages).
* Pipeline cache persistence under the app cache directory is not added. Device loss still stops with the existing
  report and exit code 5; it does not recover in-process.
