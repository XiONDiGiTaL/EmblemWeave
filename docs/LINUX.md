# Linux, SteamOS and the Steam Deck

EmblemWeave has a native Linux x86-64 launcher and a native Linux build of the
shipping `fefw-recomp` game runtime. The native path uses the POSIX platform
backend, SDL3, Vulkan and ELF game binaries. It does not require Wine or Proton.

**Release status:** 0.1.47 is the latest stable release and includes a native
Linux archive. 0.1.48-beta.1 is a separate Linux x86-64 prerelease with an
AppImage and backup tarball. Linux support remains experimental while
distribution, GPU, long-session and handheld coverage is expanded.

## Choose an execution path

| Path | What runs | When to use it |
| --- | --- | --- |
| Native Linux | Linux launcher and Linux `fefw` ELF runtime | Recommended path for Linux desktop testing and use |
| Proton compatibility | Windows launcher/engine under Proton, `umu-run` or Wine | Compatibility option for an existing Windows game build or workflow |

These paths use separate runtime environments and data roots. Do not treat a
Proton session as native Linux execution. See
[Linux architecture](LINUX_ARCHITECTURE.md) and
[Proton validation](PROTON_VALIDATION.md).

## Installation

1. Download the Linux x86-64 archive from the
   [GitHub releases](https://github.com/XiONDiGiTaL/EmblemWeave/releases).
2. Extract it to a user-writable directory.
3. Run `./EmblemWeave`.
4. In Game Setup, select the game data you legally obtained. EmblemWeave does
   not include copyrighted game data.
5. Check **Requirements** and install or repair any missing dependencies.
6. Once Game Setup finishes validating the dump, open **Overview** and press
   **Play**. The native Linux package includes the engine. On first launch,
   the launcher prepares the main module and shaders from your dump.

The stable 0.1.47 Linux archive is the stable download. The
[0.1.48-beta.1 prerelease](https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.48-beta.1)
ships `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` and a backup `.tar.gz`.
The beta AppImage can also be unpacked and moved. Mounted or unpacked AppImage
installs do not self-update; when launched by RecompLauncher, updates are
managed by RecompLauncher.

The beta Requirements page includes a dependency manager with per-component
Install, Update and Repair actions, Install All Required, optional components,
rechecks and diagnostics. User-local tools are installed under the managed
data directory without root access. System packages are handled through the
distribution package manager and its authorization dialog.

See [Linux dependencies](LINUX_DEPENDENCIES.md) for the dependency inventory,
minimum versions, integrity checks and troubleshooting.

## Native Linux capabilities

- The launcher builds and runs as a native Linux executable.
- The game build pipeline compiles the lifted modules for ELF and links the
  native `fefw` runtime.
- The native runtime uses Vulkan for graphics, SDL3 for windowing, input and
  audio output, and the system `libdav1d` path for supported movie decoding.
- Native Linux code mods use ELF `.so` files. Windows-only `.dll` code mods
  cannot be loaded by the native runtime. If a package contains both formats,
  the native loader selects the Linux artifact.
- Trinity Core is bundled with the Linux launcher. Its installed payload is
  selected for the active native or compatibility backend.
- RomFS mods and user-provided game data remain subject to game-version and
  mod-specific compatibility.

Native gameplay has been exercised on an Arch Linux desktop, including opening
cutscenes, the character creator and the tutorial battle. This does not establish
compatibility with every distribution, GPU driver, game build or mod. A third-
party Linux code mod has passed loader and harness checks, but gameplay with
that mod has not yet been verified.

The current evidence and limitations are maintained in
[Linux compatibility and validation status](LINUX_PORT_STATUS.md).

## Known limitations

- Steam Deck hardware, SteamOS Gaming Mode and physical handheld controls have
  not been independently validated. Desktop Arch testing and synthetic
  SteamOS detection tests are not Deck validation.
- Windows `.dll` code mods are not loadable by the native Linux runtime.
  Linux code mods need an ELF `.so` build.
- Third-party Linux code-mod gameplay remains unverified.
- Vulkan behavior across NVIDIA, Intel and additional AMD driver versions
  needs broader hardware testing.
- Audio hotplug, surround configurations, long-session stability, A/V
  synchronization and long-duration drift need broader validation.
- Vendor SDK upscalers distributed as Windows DLLs are not automatically
  available to the native Linux runtime. The Graphics page reports backend
  availability; do not assume feature parity between native Linux and Windows.

## Build from source

Use the maintained [Linux build guide](LINUX_BUILD.md), which covers the
launcher, native game build, toolchain and validation commands. The
[Linux build pipeline](LINUX_BUILD_PIPELINE.md) describes the stages and
[Linux architecture](LINUX_ARCHITECTURE.md) documents the platform boundary.

## SteamOS and handheld use

The launcher can detect SteamOS, Gaming Mode and handheld-like environments
and offers a controller-first layout. This is preparation support, not a claim
that the game has been validated on Steam Deck hardware. Follow
[Steam Deck guidance](STEAMDECK.md) for the current behavior, setup notes and
known limitations.

## Repeatable validation

Use [gameplay testing](GAMEPLAY_TESTING.md) for the native game session
checklist and [Linux status](LINUX_PORT_STATUS.md) for evidence levels. Report
native Linux and Proton results separately, include the game build and GPU
driver, and distinguish a successful build or test run from actual gameplay.
