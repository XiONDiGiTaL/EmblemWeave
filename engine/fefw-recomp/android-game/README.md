# fefw-recomp Android game host (milestones C and D)

Separate Gradle project and APK for the fefw-recomp runtime on Android (`com.emblemweave.game`). It does not share
code, package, Activity, native library or build scripts with the Rust launcher shell in `android/`
(`com.emblemweave.android`).

## What it builds

`scripts/android/build-game.sh` runs CMake with the NDK r28c (`28.2.13676358`) toolchain for `arm64-v8a` and then
Gradle:

* `libnxrt.a`, `libnxrt_gfx.a`, `libnxrt_game_fefw.a` (the fefw game module library compiles, but the lifted `fefw`
  executable and its six lifted module archives are not built for Android).
* `libSDL3.a` (SDL3 3.4.20 static, Android video/audio/JNI; OpenGL ES and the SDL Java copy step are off).
* `libmain.so` (about 18.2 MB): SDL3 + `nxrt` + `nxrt_gfx` + `nxrt_imgui` + `SDL_main` + `JNI_OnLoad`, stripped.
* `app/build/outputs/apk/debug/app-debug.apk` (debug-signed, about 18.3 MB).

Android-specific CMake settings (`native/CMakeLists.txt`): `NXRT_PLATFORM_ONLY=OFF`, `NXRT_BUILD_GFX=ON`,
`NXRT_BUILD_TESTS=OFF`, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, `NXRT_ASTC2BC7=OFF` (the C++ transcoder is
x86/AVX2/SSE only), `ANDROID_STL=c++_static`, 16 KB `LOAD` alignment (`-Wl,-z,max-page-size=16384`). The runtime's
demo and test executables and the Linux link check are skipped on Android.

## What runs

`native/src/main_android.cpp` is `SDL_main`. It sets up logging to logcat tag `EmblemWeaveGame` and to
`files/nxrt_android.log`, installs the NVN front end, and runs `nxrt::gfx::run_scene` with the built-in test scene
(1280x720, FIFO, overlay off, unlimited frames) until SDL reports quit/terminate. That exercises the SDL3 Android
window, Vulkan surface, Vulkan 1.3 device, swapchain and present path of the graphics shell. It is not the game.

## Android lifecycle

* `SDL_HINT_ANDROID_BLOCK_ON_PAUSE=0` is set before SDL init so the event loop keeps running while paused.
* SDL3 delivers `WILL/DID_ENTER_BACKGROUND`, `WILL/DID_ENTER_FOREGROUND` and `TERMINATING` only to event watchers; it
  does not queue them. `platform.cpp` registers `lifecycle_watch` with `SDL_AddEventWatch`. The watcher stores the
  desired state in atomics (`app_active()`, audio suspend); the main thread calls `set_sdl_output_suspended()` and
  logs the transition after the event pump, outside SDL's watcher lock. `platform::surface_available()` reports
  whether SDL's Android window property still has an `ANativeWindow`.
* On background, `run_scene` calls `Renderer::suspend_surface()`: it waits for the GPU, destroys the swapchain and
  then releases the `VkSurfaceKHR` through `Device::release_surface()` while the native window is still valid; audio
  sinks are paused and their cleared streams drop writes. `run_scene` waits in a low-frequency pump loop instead of
  presenting.
* On foreground, `Device::recreate_surface()` creates a new `VkSurfaceKHR` from SDL's current native window (the old
  one is already released) and the renderer rebuilds the swapchain at the current pixel size in `begin_frame`.
* `VK_ERROR_OUT_OF_DATE_KHR` / `VK_ERROR_SURFACE_LOST_KHR` (and a failed swapchain/surface query) trigger the same
  suspend/rebuild path; a lost surface is released and recreated on the next frame. Resize/pixel-size events
  recreate the swapchain at the new size (rotation, multi-window). Minimize/restore and quit still go through the
  SDL event queue and `platform::translate()`.
* Audio focus and call interruptions are not handled separately; background/foreground suspension is the only
  audio pause path in this host.

## Commands

```bash
export ANDROID_SDK_ROOT="$PWD/tmp/android-sdk"   # or android-game/local.properties with sdk.dir=...
scripts/android/build-game.sh                    # native libraries + debug APK
scripts/android/build-game.sh --native-only      # libmain.so only
# install and log on a connected device (not run in this milestone: no device was attached)
"$ANDROID_SDK_ROOT/platform-tools/adb" install -r engine/fefw-recomp/android-game/app/build/outputs/apk/debug/app-debug.apk
"$ANDROID_SDK_ROOT/platform-tools/adb" shell am start -n com.emblemweave.game/.EmblemWeaveGameActivity
"$ANDROID_SDK_ROOT/platform-tools/adb" logcat -s EmblemWeaveGame SDL
```

## Verified in this milestone

* Full `nxrt`, `nxrt_gfx`, `nxrt_imgui`, SDL3-static and `libmain.so` cross-compile for `arm64-v8a` (API 26,
  Release). The Android build log shows only pre-existing unused-variable warnings (`nvn_replay.cpp`, `haptic.cpp`);
  no new warning comes from the Android/lifecycle changes. `libmain.so` is ELF64 AArch64, its three `LOAD` segments align
  to `0x4000`, and it exports `SDL_main`, `JNI_OnLoad` and `SDL_Vulkan_CreateSurface`, with NEEDED `libm.so`,
  `libOpenSLES.so`, `liblog.so`, `libandroid.so`, `libdl.so`, `libc.so` (Vulkan is loaded at run time).
* `app-debug.apk`: `com.emblemweave.game`, label `EmblemWeave Runtime`, minSdk 26, targetSdk 35, only
  `arm64-v8a` (`libmain.so` stored uncompressed, 16 KB aligned), `uses-feature android.hardware.vulkan.version`
  1.3; `zipalign -c -P 16` passes; APK Signature Scheme v2 valid (debug key); DEX contains
  `EmblemWeaveGameActivity`, `org.libsdl.app.SDLActivity` and `org.libsdl.app.SDL`.
* Desktop regression: the Windows `fefw` target (clang-cl, Ninja) rebuilds and links; `cargo check -p emblemweave
  --all-targets` and the 22 focused launcher tests pass.

## Not verified / not implemented

* No Android device or emulator was attached (`adb devices` was empty). Installation, startup, `SDL_main`, Vulkan
  device creation, first frame, swapchain recreation, background/resume, rotation, audio suspend/resume, logcat
  output and stability are **not run-tested**. Compilation and APK packaging do not prove device behaviour.
* No playable game: the six lifted fefw module archives are absent for Android, so only the runtime and graphics
  shell run (test scene), not `fefw.exe`.
* ASTC textures are not transcoded on Android (`NXRT_ASTC2BC7=OFF`); dav1d and libvpx are off.
* No touch controls, on-screen menus, gamepad UI or mod support.
* Pipeline cache persistence under the app cache directory is not added. Device loss still stops with the existing
  report and exit code 5; it does not recover in-process.
