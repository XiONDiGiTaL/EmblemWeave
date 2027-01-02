# Platform support

EmblemWeave has three distinct desktop execution paths. Native Windows and native Linux
both have a launcher and a native game engine build. Linux can also launch the
Windows engine through Wine, Proton or `umu-run`; that compatibility path is
separate from native Linux execution. A native Android port is in early
development and is not a supported release target yet (see the Android section below).

**Development status:** EmblemWeave 0.1.48 is in development as the next planned
full release, targeting Windows x86-64 and the Linux x86-64 AppImage. Both are
official distribution targets; release verification is not complete on either
target.

## Execution matrix

| Capability | Native Windows | Native Linux | Windows engine through Proton/Wine |
| --- | --- | --- | --- |
| Launcher | Supported | Supported | Uses the Linux launcher or Windows launcher |
| Game build | MSVC-compatible clang toolchain, CMake and Ninja | clang/clang++, CMake, Ninja and the POSIX runtime backend | Build the Windows game separately |
| Game runtime | Windows `weavecore.exe` | Linux `weavecore` ELF | Windows `weavecore.exe` inside the compatibility environment |
| Graphics | Vulkan | Vulkan through SDL3 | Vulkan passthrough through the compatibility layer |
| Audio | Windows audio backend | SDL3 audio, selecting an available Linux audio backend | Windows audio backend through Wine/Proton |
| Code mods | Windows PE/DLL payloads | Linux ELF `.so` payloads | Windows PE/DLL payloads |
| Process memory | Win32 process APIs | `/proc/<pid>/mem` and `/proc/<pid>/maps` | Linux process access to the Wine game process |
| Data roots | Portable/RecompLauncher or Windows profile paths | Portable/RecompLauncher or XDG paths | Separate compatibility prefix and data root |
| Validation boundary | Windows build and gameplay evidence is recorded by release | Native desktop gameplay has been exercised on Arch Linux; Steam Deck gameplay is confirmed by a player report for 0.1.47 | Proton/Wine gameplay remains separately unverified |

Linux process-memory access is subject to the host kernel's ptrace access policy
and the permissions of the target process. The launcher does not silently
elevate privileges or bypass those restrictions. If the OS refuses access,
memory-backed features must report the failure rather than claim success.

## Native Linux implementation

The native Linux path is not a launcher-only port:

- The Rust launcher builds for `x86_64-unknown-linux-gnu`.
- The native build workflow checks for the Linux toolchain and uses
  `recomp/scripts/build_game.sh`.
- The recompiler emits ELF game modules and links the native `weavecore` runtime.
- The runtime uses the POSIX platform backend, SDL3 and Vulkan.
- Linux code mods load as ELF `.so` files. Windows-only `.dll` files cannot
  be loaded by the native Linux runtime.
- Process discovery uses `/proc`; the cheat process backend reads and writes
  `/proc/<pid>/mem` and enumerates mapped regions through `/proc/<pid>/maps`.
- Native Linux crash reporting uses the POSIX signal/report path rather than
  Windows dbghelp APIs.
- User data follows portable mode, RecompLauncher-managed storage or the XDG
  directory conventions documented in [Linux architecture](LINUX_ARCHITECTURE.md).

The native desktop gameplay evidence covers the opening cutscenes, character
creator and tutorial battle on Arch Linux. This does not establish support for
every distribution, GPU driver, game build, mod or long-session workload.
Third-party Linux code-mod gameplay remains unverified. Steam Deck gameplay is
confirmed by a player report for the 0.1.47 Linux release (issue #7, 18 December
2026).

## Build dependencies

| Platform | Build path |
| --- | --- |
| Windows release package | The bundled prebuilt game runtime (`tools/build/weavecore.dll`), the pinned Zig compiler the launcher downloads automatically, and its managed Python environment. No Visual Studio or Windows SDK is needed. |
| Windows source checkout | Visual Studio C++ tools and Windows SDK, LLVM/clang-cl, CMake, Ninja and the project-managed supporting tools; only for developer builds from a tree without the prebuilt runtime payload. |
| Linux | clang/clang++, CMake, Ninja, Python and the native dependencies listed in [Linux build](LINUX_BUILD.md) |
| macOS | Unsupported; no native launcher or game release is claimed |

The Linux Requirements page manages supported dependencies. User-local tools
are installed under the managed data directory; system packages are delegated
to the distribution package manager with its normal authorization flow. The
Windows `winget` installer is not used on Linux.

## Android (in development)

A native Android port is in early development for `arm64-v8a` (Android 8.0 / API 26 or newer); its current reference device is the Samsung Galaxy S20 FE 5G (the 2026-12-27 feasibility audit used a Galaxy S23 Ultra). It is a separate execution path, not a wrapper around the Windows or Linux executable, and it is **not** a supported release target yet.

* **Built and packaged:** debug and signed release launcher APKs (`com.emblemweave.android`, `versionName 0.1.48-android.1`) with the Rust/egui launcher shell (`libemblemweave_android.so`) and the WeaveCore POSIX platform layer compiled by the NDK into `libweavecore.so`, plus Gradle and script-based build workflows under `android/` and `scripts/android/`.
* **Game-data import (milestone E, source and packaging only):** the launcher shell has a Storage Access Framework bridge for `.nup` packages (seekable descriptor, read in place, saved URI permission) and extracted folders (document-tree scan, free-space preflight, staging in app-private storage, saved staging record), plus background game-data validation. It is compiled and packaged, but not yet run on a device.
* **Game runtime host (milestones C/D and PC-assisted lifted build):** a separate APK (`com.emblemweave.game`, `engine/weavecore/android-game/`, built by `scripts/android/build-game.sh`) statically links SDL3 3.4.20, the full `nxrt` runtime and the `nxrt_gfx` graphics shell into `libmain.so`. With PC-lifted module sources it cross-compiles and links all six lifted modules and runs `weavecore_android_main()`; without them it builds the graphics-shell test scene. Debug and signed release APKs exist (`versionCode 1`). Its launcher entry is `EmblemWeaveImportActivity`, which reuses the launcher's SAF storage rules (seekable `.nup` descriptor, persisted grant, scan/preflight/1 MiB folder staging, 512 MiB margin, `source/game` layout) and validates staged data with native `nxrt::nup` and NSO header checks before **Start game** opens `EmblemWeaveGameActivity`. A `.nup` is read in place through a `/proc/self/fd` live link with its ExeFS copied to app storage; a dump folder is copied to app storage. The host cannot decode ZBIC on the device, so validation blocks the ZBIC-compressed `exefs/main` of the reference `.nup` and raw dump and names the PC `prepare_exefs.py` step. **Choose prepared ExeFS folder** then pairs a PC-prepared ExeFS folder with the imported `.nup` or staged dump by swapping only `source/game/exefs`, keeping the live `.nup` link or `romfs` folder; a prepared dump folder also works directly. It includes background/foreground surface and swapchain suspend/recreate, resize/out-of-date/surface-lost handling and audio suspend/resume hooks. An Android-only runtime GPU/Vulkan capability probe (`native/src/gpu_android.cpp`, `GpuCapabilityNative`) checks the loader, physical devices, Vulkan 1.3 features, swapchain and queue before startup, shows a clear diagnostic on the import screen and in the game Activity, disables **Start game**, and gates `SDL_main` with a logcat/file error instead of a generic graphics failure; below Vulkan 1.3 stays unsupported, and the Vulkan 1.2 KHR dynamic-rendering/synchronization2 fallback path is investigated in `engine/weavecore/android-game/README.md` but not implemented. Android-only configurable on-screen touch controls (`TouchControlsView`, `TouchControlsConfig`, `TouchPadNative`, `native/src/touch_android.cpp`) drive an SDL virtual Xbox-layout gamepad and hide/detach it while a physical controller is connected; settings (enable, size, opacity, dead zone, mirror, D-pad, L3/R3 and drag-to-move positions) persist in `files/EmblemWeave/touch-controls.json`. Shared runtime and desktop builds are unchanged. ASTC-to-BC7, dav1d and libvpx are off, and the runtime requires Vulkan 1.3.
* **Packaging limit:** the launcher and game APKs are separate packages (`com.emblemweave.android` and `com.emblemweave.game`), so data staged by the launcher is still not visible to the game APK. The game APK now has its own in-app import screen and does not depend on launcher staging; sharing one package or one staged-data location remains future work.
* **Not verified:** no APK has been installed, launched, backgrounded/resumed or tested on a device; Storage Access Framework import in either APK and the game host's Vulkan rendering, swapchain recreation, lifecycle and audio have not been exercised on a device. The game APK's import screen, folder staging, `.nup` live link, prepared-ExeFS pairing, validation display and Start game handover are compiled and packaged only. The GPU/Vulkan capability probe, its import-screen panel and diagnostic text, the game Activity's unsupported-GPU dialog and the native startup gate are also compiled and packaged only: none has run on a device or emulator. The on-screen touch controls (overlay, settings dialog and persistence, virtual-pad attach/detach, physical-controller hide and reattach, pause/focus release, safe-area handling) are also compiled and packaged only: none has run on a device or emulator. There is no on-device game build, no Android gameplay and no Android mod support yet.
* **Feasibility:** the [Android feasibility audit](ANDROID_FEASIBILITY.md) records what can be reused, what needs an Android-specific implementation, and why complete on-device building is blocked today by the missing Android-hosted compiler, Python and .NET shader-translator toolchains. [Android workflow](ANDROID.md) has the build, APK and ADB commands.

## Compatibility mode

The Linux launcher can start the Windows engine through Proton, `umu-run` or
Wine when the required compatibility environment is available. This is not
native Linux gameplay. Keep its prefix, Windows binaries, logs and validation
results separate from the native Linux path. See
[Proton validation](PROTON_VALIDATION.md) for the current test status.

## Current evidence and limitations

- [Linux compatibility and validation status](LINUX_PORT_STATUS.md) is the
  maintained summary of build, runtime, gameplay and hardware evidence.
- [Linux installation and usage](LINUX.md) covers release packages and user
  setup.
- [Linux build guide](LINUX_BUILD.md) covers native developer builds.
- [Steam Deck guidance](STEAMDECK.md) documents the handheld UI, Steam Deck
  usage and reported limits.
- [Gameplay testing](GAMEPLAY_TESTING.md) separates build success, boot checks
  and interactive gameplay.

Do not infer feature parity from a shared source tree. Verify each backend
independently and label build tests, automated tests, desktop runtime checks,
interactive gameplay and handheld validation as separate evidence levels.
