# fefw-recomp Android game host (milestones C/D and PC-assisted lifted game)

Separate Gradle project and APK for the fefw-recomp runtime on Android (`com.emblemweave.game`). It does not share
code, package, Activity, native library or build scripts with the Rust launcher shell in `android/`
(`com.emblemweave.android`).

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
  `JNI_OnLoad`, stripped and 16 KB page aligned.
* `app/build/outputs/apk/{debug,release}/app-debug.apk` / `app-release.apk` (debug/release signed, arm64-v8a only,
  official EmblemWeave launcher icon).

Android-specific CMake settings (`native/CMakeLists.txt`): `NXRT_PLATFORM_ONLY=OFF`, `NXRT_BUILD_GFX=ON`,
`NXRT_BUILD_TESTS=OFF`, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, `NXRT_ASTC2BC7=OFF` (the C++ transcoder is
x86/AVX2/SSE only), `ANDROID_STL=c++_static`, 16 KB `LOAD` alignment (`-Wl,-z,max-page-size=16384`). The runtime's
demo and test executables and the Linux link check are skipped on Android.

## What runs

### Lifted game (PC-assisted)

`native/src/main_android.cpp` (`SDL_main`) locates staged game data in the app-private internal or app-specific
external files folder. It checks `EmblemWeave/source/game`, `EmblemWeave/game`, `EmblemWeave` and the folder itself;
`FEFW_ANDROID_GAME_DIR` overrides the search when set. The folder must contain `exefs/` and one of `romfs/`
(directory), `romfs` (file) or `romfs.nup` (file). The runtime reads a `.nup` package directly as the RomFS image.
`exefs/main` must be the uncompressed NSO, not the dump's ZBIC-compressed copy.

`SDL_main` builds the command line `fefw --exefs <dir>/exefs --romfs <dir>/romfs[.nup] --ini <app files>/EmblemWeave/fefw.ini
--log <app files>/EmblemWeave/nxrt_android.log` and installs the logcat sink before calling `fefw_android_main()`;
`fefw_android_log_hook()` reapplies it after `nxrt::init()` opens the log file, so init and fatal-boot lines reach
logcat tag `EmblemWeaveGame` as well as the file. If no data is
found, the host logs every checked path and writes `files/EmblemWeave/nxrt_android_error.txt`; it does not run the
test scene as a silent fallback.

The dump source is read in place on the PC; the ExeFS is prepared with the existing
`tools/nso/prepare_exefs.py` (which writes an uncompressed `main`) and copied to the game APK's files folder with ADB.
The launcher's SAF-staged `source/game` folder belongs to `com.emblemweave.android` and is not visible to the
separate `com.emblemweave.game` package, so staging is manual today.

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
scripts/android/install-apk.sh --game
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

## Not verified / not implemented

* No Android device or emulator is attached (`adb devices` is empty). Installation, startup, Vulkan device creation,
  first frame, game boot, gameplay, swapchain recreation, background/resume, rotation, audio suspend/resume, logcat
  output, saves and stability are **not run-tested**. Compilation and APK packaging do not prove device behaviour.
* The PC-assisted lifted build has only been compile/link checked on the host. It needs staged game data and is not a
  standalone import workflow yet.
* The renderer still requires Vulkan 1.3 (`vk_device.cpp` checks the loader and device API version). The S20 FE 5G
  variant's Vulkan version has not been read over ADB; if the Snapdragon or Exynos variant reports below 1.3, the
  runtime rejects it until a capability fallback is implemented.
* ASTC textures are not transcoded on Android (`NXRT_ASTC2BC7=OFF`); dav1d and libvpx are off. The full game may need
  the ASTC path for correct textures.
* No touch controls, on-screen menus, gamepad UI, mods, SAF import in the game APK, or shared storage with the
  launcher.
* Pipeline cache persistence under the app cache directory is not added. Device loss still stops with the existing
  report and exit code 5; it does not recover in-process.
