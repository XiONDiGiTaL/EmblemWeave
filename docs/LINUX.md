# Linux, SteamOS and the Steam Deck

EmblemWeave has a native Linux x86-64 launcher and a native Linux build of the
shipping `WeaveCore` game runtime. The native path uses the POSIX platform
backend, SDL3, Vulkan and ELF game binaries. It does not require Wine or Proton.

**Release status:** The AppImage is the official Linux x86-64 distribution
format. EmblemWeave 0.1.48 is the next planned full release and targets both
Windows x86-64 and the Linux x86-64 AppImage. Linux AppImage support was
introduced by the historical 0.1.48-beta.1 prerelease, which published
`EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` with a backup tarball; 0.1.47 is
the latest stable release and carries the earlier native Linux archive.
Release verification for 0.1.48 is still in progress, and wider distribution,
GPU, long-session and handheld coverage remains under validation.

## Choose an execution path

| Path | What runs | When to use it |
| --- | --- | --- |
| Native Linux | Linux launcher and Linux `weavecore` ELF runtime | Recommended path for Linux desktop testing and use |
| Proton compatibility | Windows launcher/engine under Proton, `umu-run` or Wine | Compatibility option for an existing Windows game build or workflow |

These paths use separate runtime environments and data roots. Do not treat a
Proton session as native Linux execution. See
[Linux architecture](LINUX_ARCHITECTURE.md) and
[Proton validation](PROTON_VALIDATION.md).

## Installation

1. Download the Linux x86-64 AppImage from the
   [GitHub releases](https://github.com/XiONDiGiTaL/EmblemWeave/releases). The
   published AppImage example in this guide is the historical
   `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage`; use the file name of the
   release you choose.
2. Make it executable and run it:

   ```sh
   chmod +x EmblemWeave-v0.1.48-beta.1-x86_64.AppImage
   ./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage
   ```

   Replace the file name in these commands when you use a different
   EmblemWeave version. If FUSE is unavailable, run it with
   `--appimage-extract-and-run` (or `APPIMAGE_EXTRACT_AND_RUN=1`). You can
   also unpack it with `--appimage-extract`, move `squashfs-root` anywhere
   writable and start
   `AppRun`; an unpacked folder keeps working when moved or started through a
   symlink.
3. The first window launch registers the application menu entry and icons in
   `$XDG_DATA_HOME` (usually `~/.local/share`). A mounted AppImage's entry
   launches the AppImage file itself, not its temporary mount point.
4. In Game Setup, select the game data you legally obtained. EmblemWeave does
   not include copyrighted game data.
5. Check **Requirements** and install or repair any missing dependencies.
6. Once Game Setup finishes validating the dump, open **Overview** and press
   **Play**. The Linux package includes the engine. On first launch, the
   launcher prepares the main module and shaders from your dump.

The [0.1.48-beta.1 prerelease](https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.48-beta.1)
was the historical Linux x86-64 prerelease that introduced the AppImage and a
backup `.tar.gz`. EmblemWeave 0.1.48 is the next planned full release, and the
AppImage is its official Linux x86-64 distribution target. 0.1.47 remains the
latest stable release and its Linux download is an archive. Data for a mounted
AppImage or unpacked AppImage folder stays in the per-user profile (`~/.config/EmblemWeave` or
`$XDG_CONFIG_HOME/EmblemWeave`), never inside the package folder. A mounted
AppImage and an unpacked AppDir do not self-update: replace the AppImage file,
use an AppImageUpdate-compatible tool with the published `.zsync` sidecar, or
let RecompLauncher manage a RecompLauncher install. The in-place updater
remains for the backup tarball and ordinary independent installs.

AppImage requirements beyond what is bundled: x86-64 Linux with glibc 2.35+
(Ubuntu 22.04 or newer), a Vulkan 1.3 driver and Vulkan loader, `curl`, and
FUSE for direct mounting. Python 3.10+ is used when the host has a usable copy;
otherwise the launcher downloads and verifies its own CPython runtime.
**Requirements** can install a missing `curl`. X11/Wayland and audio libraries
remain host-supplied. The AppImage
bundles the `libdav1d.so.7` AV1 movie decoder; the tarball and source builds
need the host to provide it (for example `dav1d` on Arch or `libdav1d7` on
newer Debian/Ubuntu).

The Requirements page includes a dependency manager with per-component
Install, Update and Repair actions, Install All Required, optional components,
rechecks and diagnostics. User-local tools are installed under the managed
data directory without root access. System packages are handled through the
distribution package manager and its authorization dialog.

See [Linux dependencies](LINUX_DEPENDENCIES.md) for the dependency inventory,
minimum versions, integrity checks and troubleshooting.

## Native Linux capabilities

- The launcher builds and runs as a native Linux executable.
- The game build pipeline compiles the lifted modules for ELF and links the
  native `weavecore` runtime.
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

- Steam Deck gameplay is confirmed by a player report for the 0.1.47 Linux
  release (issue #7, 18 December 2026); the report notes occasional pixelated
  textures, mouths and facial features. Other handheld hardware, touch,
  suspend/resume and battery runtime have no separate measurements.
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
and offers a controller-first layout. Steam Deck gameplay is confirmed by a
player report for the 0.1.47 Linux release (issue #7, 18 December 2026). Follow
[Steam Deck guidance](STEAMDECK.md) for the current behavior, setup notes and
reported limits.

## Repeatable validation

Use [gameplay testing](GAMEPLAY_TESTING.md) for the native game session
checklist and [Linux status](LINUX_PORT_STATUS.md) for evidence levels. Report
native Linux and Proton results separately, include the game build and GPU
driver, and distinguish a successful build or test run from actual gameplay.
