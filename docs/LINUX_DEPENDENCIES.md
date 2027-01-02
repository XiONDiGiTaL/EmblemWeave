# EmblemWeave Linux dependencies and installation

> **Read this if** you are installing or running the Linux AppImage as a player. For building from source, see [LINUX_BUILD.md](LINUX_BUILD.md).

This document covers the Linux x86-64 AppImage, an official distribution target
for the next planned full release, EmblemWeave 0.1.48. Linux AppImage support was
introduced by the historical 0.1.48-beta.1 prerelease. The published example
used in the commands below is `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage`; the
backup package is `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz`. Both contain the
same application. Replace the file name when you use a different EmblemWeave
version; 0.1.48 is in development and is not published yet.

## Quick start

### AppImage

```sh
chmod +x EmblemWeave-v0.1.48-beta.1-x86_64.AppImage

# Run directly (needs FUSE) ...
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage

# ... or extract and run when FUSE is unavailable (no mount needed):
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage --appimage-extract-and-run
# Same fallback as an environment variable:
APPIMAGE_EXTRACT_AND_RUN=1 ./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage

# ... or unpack it and run AppRun from any writable folder:
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage --appimage-extract
mv squashfs-root ~/EmblemWeave
cd /tmp
~/EmblemWeave/AppRun
```

`AppRun` works when the folder is moved or started through a symlink. It resolves its own folder, ignores any
`APPDIR`, `OWD`, `ARGV0`, `LD_LIBRARY_PATH` or `APPIMAGE` inherited from another AppImage or a parent launcher, sets
`APPDIR` to its own folder, sets `OWD` to the current directory, sets `ARGV0` to `AppRun`, sets `LD_LIBRARY_PATH` to
`$APPDIR/usr/lib` only, and starts `usr/bin/emblemweave`. For a real mounted AppImage it records the AppImage file
path in `EMBLEMWAVE_APPIMAGE_PATH` and sets `EMBLEMWAVE_APPIMAGE_MOUNTED=1` (used only for the self-update guard
and the desktop entry), then unsets `APPIMAGE`. No path inside the temporary mount point is used for data or in the
desktop entry.

On first window launch the launcher writes its menu entry and hicolor icons to `$XDG_DATA_HOME` (usually
`~/.local/share`). A mounted AppImage's entry starts the AppImage file itself, not the temporary mount; an unpacked
AppDir's entry starts its `AppRun`; an ordinary folder install's entry starts its executable. RecompLauncher copies
are left alone.

A mounted AppImage and an unpacked AppDir keep data in the per-user profile (`~/.config/EmblemWeave`, or
`$XDG_CONFIG_HOME/EmblemWeave`), not inside the package. An unpacked AppDir is never switched to portable mode on
first run and refuses new portable switches; an existing `portable.txt` from an older version is still honored and
can be turned off. The tarball remains portable on first run as described below.

RecompLauncher installs the AppImage by unpacking it and starting `AppRun` with `RECOMPLAUNCHER=1` and
`RECOMPLAUNCHER_DATA={data}`. The launcher then keeps settings, saves, logs, caches and managed tools in `{data}`
(caches under `{data}/cache`), leaves updates to RecompLauncher, and does not write into the AppImage mount.

A mounted AppImage and an unpacked AppDir do not self-update: their update card explains how to replace the
package, because the in-place updater expects the tarball layout. Update a mounted AppImage by replacing the file
with the new AppImage from the releases page, or with an AppImageUpdate-compatible tool and the published `.zsync`
file. Update an unpacked AppDir by replacing its folder (or through RecompLauncher). The tarball and an ordinary
independent install keep the in-place updater.

The AppImage also carries AppImageUpdate update information
(`gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync`), and the build writes
the matching `.zsync` sidecar beside it; the release publishes that sidecar next to the AppImage. The embedded
update information and sidecar follow the AppImageUpdate `gh-releases-zsync` format; the launcher's own in-place
updater does not replace a mounted AppImage or unpacked AppDir. Close the launcher before updating the file with an
external tool.

### Tarball (backup format)

```sh
mkdir -p ~/EmblemWeave && tar -xzf EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz -C ~/EmblemWeave --strip-components=1
~/EmblemWeave/EmblemWeave
```

The tarball has the same layout, desktop files, `recomplauncher.json`, offline wheels, shader tools and engine.
`README-LINUX.txt` inside the archive repeats the short instructions. On first run a fresh tarball copy becomes
portable (`portable.txt` appears beside the launcher) and keeps settings, logs and managed tools in `data` beside
the launcher unless a per-user profile already exists; **About → Storage** can switch it.

### After the first start

On a fresh configuration EmblemWeave follows the desktop's light or dark appearance (freedesktop.org portal, KDE, GNOME/GTK, Xfce or LXQt). When no preference can be determined it uses the Light scheme. Choosing a scheme in **Appearance** keeps that explicit choice.

Open **Requirements** in the launcher. Press **Install All Required** for anything missing. Each row shows its
state and version; missing, outdated or broken launcher-managed dependencies have their own **Install**, **Update**
or **Repair** button (a working managed dependency offers **Repair**), while satisfied system rows and manual rows
show no action button. Every row has expandable **View diagnostic details**, and the page has **Recheck installed
dependencies** and a **Retry** button after a failure. Operations run in the background with progress and an outcome
panel; full output goes to `{data}/logs/dependencies.log` (`RECOMPLAUNCHER_DATA` under RecompLauncher, `data/`
beside the launcher for the portable tarball, or `~/.config/EmblemWeave` otherwise).

No terminal window opens. Launcher-managed tools install for the current user and need no password. A system package
uses the distribution's package manager with non-interactive arguments and the desktop's polkit authorization
dialog.

## Dependency inventory

| Dependency | Classification | Needed for | How the launcher handles it |
| --- | --- | --- | --- |
| Python 3.10+ with `venv`/`ensurepip` | Required as a base when available; supplied by the launcher when missing | Launcher's shader and game-preparation tools; source builds | A system Python 3.10+ with `venv`, `ensurepip` and `ssl` is used as the base when present. When it is missing or incomplete, the launcher downloads the pinned python-build-standalone CPython 3.12.16 runtime over HTTPS, verifies its SHA-256, extracts it into `{data}/tools/python`, and probes it; the system Python is never changed. `--deps-install python` and the Requirements Python row prepare the same launcher-managed environment through this provisioner. |
| Python packages: capstone, lz4, zbic, zstandard | Required | Decoding the game, shader preparation, source builds | Installed automatically into a launcher-managed environment at `{data}/tools/pyenv`. Bundled wheels are verified against `SHA256SUMS`; `zbic` falls back to the pinned wheel from `files.pythonhosted.org` (size and SHA-256 verified, cached in `{data}/cache/deps/wheels`); the other packages use PyPI over HTTPS. The environment is built in a hidden staging folder, health-checked (imports plus a ZBIC compress/decompress roundtrip), then swapped in by rename. A system Python that already imports all four is reused. |
| `curl` | Required | HTTPS downloads for updates, mods, managed tools and the Vulkan layer | Detected on PATH. Most desktop systems ship it; when missing, the Requirements row explains it and **Install** uses the distribution package manager (package `curl`). The inventory row and download errors name `curl` when a download cannot start. |
| `spirv-val` (SPIRV-Tools, minimum 1.4.290 or 2023.1+) | Required | Shader validation before the engine loads shaders | Accepted from `SPIRV_VAL`, `NXRT_SPIRV_VAL`, `VULKAN_SDK`, `{data}/tools/spirv-tools` or PATH. Install downloads the official Arch Linux `spirv-tools` package, verifies its signature with `pacman-key --verify`, extracts only `spirv-val` and `libSPIRV-Tools`, checks the staged binary, then swaps it in. On distributions without `pacman-key`, the system package is offered instead. A broken `SPIRV_VAL`/`NXRT_SPIRV_VAL` override is reported, but a working launcher-managed or PATH validator is still used, so a bad override never blocks **Install All Required**. |
| Shader translator (`spirv_harness`) | Required | Translating the game's shaders to SPIR-V | Bundled in the package at `engine/weavecore/tools/shaders/prebuilt/linux-x64/spirv_harness`. No download; a missing copy means an incomplete package. |
| Vulkan loader (`libvulkan.so.1`) | Required | Finding the GPU driver | Detected in the standard library folders. Install uses the distribution's package manager (for example `vulkan-icd-loader`, `libvulkan1`). |
| Vulkan 1.3 graphics driver (Mesa RADV, Intel ANV, NVIDIA) | Required | Rendering | **Manual.** Follows the Vulkan loader search order: `VK_DRIVER_FILES`, `VK_ICD_FILENAMES`, `VK_ADD_DRIVER_FILES`, the XDG configuration and data folders, `/usr/local/etc/vulkan/icd.d`, `/etc/vulkan/icd.d`, `/usr/local/share/vulkan/icd.d` and `/usr/share/vulkan/icd.d`. Each manifest's `library_path` is checked, and broken manifests are listed with the reason. A manifest path is attached only when one manifest has the unique highest API version, so a tie across drivers does not imply which GPU is active. The launcher reports the driver's API version and explains what to install; it never installs or replaces GPU drivers. |
| Khronos Vulkan validation layer | Optional | Diagnosing rendering problems | Installed only on request: the launcher downloads the distribution package without root, checks Arch packages against the pacman keyring, and extracts only the layer manifest and library into the current user's Vulkan layer folder. Existing system files are never changed. Not part of Install All Required. |
| `dav1d` 1.x development files (`dav1d/dav1d.h`, `libdav1d.so.7`) | Conditional | Rebuilding the native game from source (AV1 movie decoding) | Detected through `pkg-config --modversion dav1d`, with `/usr/include/dav1d/dav1d.h` as a fallback. Listed with the native build tools; install it with the distribution package manager where the distribution ships dav1d 1.x (`dav1d` on Arch, `libdav1d-dev` on newer Debian/Ubuntu, `dav1d-devel` on Fedora). Ubuntu 22.04's stock `libdav1d-dev` is 0.9.2 and provides only `libdav1d.so.5`; building the engine there needs a dav1d 1.x development install (the packaged engine uses dav1d 1.5.5 installed under `/usr/local`). The launcher does not install it automatically. The native package builders (`package_linux.py` and `package_appimage.py`) also refuse an engine that does not link `libdav1d.so` or links a soname the AppImage does not bundle, because Fortune's Weave's Obelisk Chamber crashes when its AV1 movie cannot open (#177). |
| `libdav1d.so.7` (the dav1d 1.x runtime library) | Host runtime for the tarball and source builds; bundled in the AppImage | AV1 movie decoding (Obelisk Chamber movies and cutscenes) | The native engine links it (`NXRT_DAV1D=ON` in `build_game.sh`). The AppImage bundles a glibc 2.34 build of `libdav1d.so.7` and puts it on its loader path, so it runs on Ubuntu 22.04 hosts whose system package is the older `libdav1d.so.5`. The tarball leaves `libdav1d.so.7` to the host: install `libdav1d7` or `dav1d` (newer Debian/Ubuntu, Arch, Fedora); on Ubuntu 22.04 the stock `libdav1d-dev` package provides only the older `libdav1d.so.5`, so a build host there needs a dav1d 1.x development install (the packaged engine was built with dav1d 1.5.5 under `/usr/local`). Without it the engine does not start; a build without dav1d cannot open the obelisk movie and crashes. |
| bash 4+, clang/clang++ 16+, CMake 3.25+, Ninja 1.10+ | Conditional | Rebuilding the native engine from source | Listed separately and never installed by Install All Required. Install uses the system package manager with polkit authorization. The packaged engine runs without them. |
| glibc 2.35+ (Ubuntu 22.04 or newer), `libstdc++.so.6` with `GLIBCXX_3.4.30`, SDL3, X11/Wayland, audio stack (PipeWire/PulseAudio/ALSA), fontconfig | Host runtime | Running the launcher and engine | Supplied by the host. The engine is built in Ubuntu 22.04 (glibc 2.35) with libstdc++ 12.3 (`GLIBCXX_3.4.30`); the launcher needs at most `GLIBC_2.30` and Trinity Core at most `GLIBC_2.34`. SDL3 is linked into the engine; `libstdc++.so.6`, `libgcc_s.so.1` and the other runtime libraries come from the host. The AppImage bundles the eight X11/XKB keyboard runtime libraries (`libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libxcb-xkb.so.1`, the general XCB client library `libxcb.so.1` they depend on, `libXau.so.6`, `libXdmcp.so.6`, `libbsd.so.0`, `libmd.so.0`) and the AV1 decoder `libdav1d.so.7`. No GPU, audio, C++ runtime or libc libraries are bundled. |
| Git | Development only | Source checkouts, packaging and release tools | Shown under Development-only tools; detected on PATH, never installed or updated by the launcher. Not needed to run EmblemWeave. |
| Rust toolchain (cargo, rustc) | Development only | Building the launcher from source | Shown under Development-only tools; detected on PATH, never installed or updated by the launcher. |
| .NET SDK 10 | Development only | Rebuilding the shader translator from source | Shown under Development-only tools; detected on PATH, never installed or updated by the launcher. The release carries the prebuilt translator. |
| Unicorn Engine (Python) | Development only | Independent CPU verification tests | Shown under Development-only tools; detected through Python, never installed or updated by the launcher. Not needed to play or build the game. |
| User-supplied extras: FFmpeg (`upscalers/ffmpeg`), Python build tools, appimagetool/runtime for packaging | Not in the launcher inventory | Optional AV1 movie decoding; building release artifacts | FFmpeg is an optional folder you supply and is not needed for play. Packaging tools are for maintainers only; appimagetool and the AppImage runtime are verified against pinned SHA-256 digests before use. |
| Windows code-mod DLLs / Proton or Wine | Compatibility path | Running the Windows engine and DLL code mods | Not used by the native Linux engine. Native ELF plugins are supported through the existing loader; Windows DLL code mods do not load in the native runtime. |

## Downloads, integrity and rollback

- **Bundled wheels:** `tools/package_linux.py` writes `engine/weavecore/wheels/SHA256SUMS` beside the wheels. The
  launcher verifies every wheel against it before running pip; a missing or mismatched hash, or an unlisted wheel,
  stops the bundled install and the launcher uses its verified downloads instead.
- **Pinned `zbic` wheel and cache:** when the packaged wheels do not apply, the launcher downloads
  `zbic==1.0.1.post1` from `files.pythonhosted.org` over HTTPS, checks the published size and the SHA-256 pinned in
  `apps/emblemweave/src/provision.rs` for this Python tag and CPU architecture, and only then hands the wheel to pip
  (`--no-index --no-deps`). The verified wheel stays in `{data}/cache/deps/wheels`, so a later repair works offline.
  An interrupted or tampered download never reaches the cache. Python 3.9 and 3.15 are not in the pinned table; pip
  installs the exact version from PyPI over HTTPS (TLS) and the health check still verifies the result.
- **Standalone Python runtime (Linux):** when no system Python 3.10+ with `venv`, `ensurepip` and `ssl` is usable,
  the launcher downloads `cpython-3.12.16+20261215-*-unknown-linux-gnu-install_only_stripped.tar.gz` from the
  `astral-sh/python-build-standalone` release over HTTPS, checks its pinned SHA-256 and size, extracts it in a hidden
  staging folder (the tar reader refuses entries outside the folder), verifies `venv`/`ensurepip`/`ssl`, and swaps it
  into `{data}/tools/python`. The archive stays in `{data}/cache/deps/python`. The system Python is never modified.
- **spirv-tools:** the launcher reads the package name, version, size and file name from the official Arch package
  API (`archlinux.org/packages/extra/x86_64/spirv-tools/json/`), downloads the package and its `.sig` from the
  official Arch mirror over HTTPS, checks the expected size, and verifies the package signature with
  `pacman-key --verify` against the pacman keyring before unpacking. It refuses an unverified package. It never
  claims a SHA-256 that it did not compute or a signature that it did not check.
- **Vulkan validation layer:** downloads the distribution package without root (Arch packages are verified
  against the pacman keyring), extracts only the layer's manifest and library into the user's XDG Vulkan layer
  folder, and leaves existing system files unchanged.
- **System packages:** the package manager checks repository signatures itself; the launcher passes
  non-interactive arguments and never pipes a script to a shell.
- **Staging and rollback:** Python environments, the standalone Python runtime and spirv-tools are built in hidden
  staging folders under `{data}/tools`, verified by running the staged interpreter/validator (including the
  `zbic` compress/decompress roundtrip and the spirv-val minimum version), and only then swapped in by rename. The
  old copy is kept until the new one is in place and restored if the rename or the final health check fails. Every
  early return removes its staging folder, so a failed install leaves no half-built tool and the previous working
  copy untouched.
- **Verification before success:** after every install the launcher re-detects the dependency. A package manager
  that exits successfully but leaves the tool missing is reported as a failure, not as installed.
- **Records:** installed versions, source and path are recorded in `{data}/tools/dependencies.json`; every command,
  download address, verification result and error is appended to `{data}/logs/dependencies.log`.
- **Downloads and retries:** curl retries transient failures three times. A failed or incomplete download is
  removed; the next attempt starts clean. An incomplete file whose size does not match the published size is
  rejected before unpacking. A failed job offers **Retry** in its outcome panel.

## Distribution-specific system packages

| Distribution family | Package manager command (non-interactive) | Examples |
| --- | --- | --- |
| Arch and derivatives | `pacman -S --needed --noconfirm` | vulkan-icd-loader, spirv-tools, clang, cmake, ninja, bash, dav1d |
| Debian/Ubuntu and derivatives | `env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends` | libvulkan1, spirv-tools, clang, cmake, ninja-build, bash, libdav1d-dev (dav1d 1.x; Ubuntu 22.04's package is 0.9.2 / `libdav1d.so.5`, so build dav1d 1.x there) |
| Fedora and derivatives | `dnf install -y` | vulkan-loader, spirv-tools, clang, cmake, ninja-build, bash, dav1d-devel |
| openSUSE | `zypper --non-interactive install` | libvulkan1, spirv-tools, clang, cmake, ninja, bash, libdav1d-devel |
| Void Linux | `xbps-install -Sy` | vulkan-loader, SPIRV-Tools, clang, cmake, ninja, bash, dav1d-devel |
| Alpine | `apk add` | vulkan-loader, spirv-tools, clang, cmake, ninja, bash, dav1d-dev |

When the user is not root, the package manager is started through polkit's `pkexec`, which opens the desktop's own
authorization dialog. If authorization is canceled, the launcher reports that nothing was installed. If no polkit
agent or `pkexec` is available, the launcher prints the exact command to run and keeps the requirement listed.

## Processes and logs

- Ordinary operations use direct process execution with `stdin` closed and stdout/stderr captured; no command is
  built through a shell, and no terminal emulator is started.
- The dependency operation runs on a background thread. The window stays responsive and can be used on other pages.
  At most one dependency operation runs at a time: `{data}/tools/.install.lock` refuses a second operation from
  another window or a CLI run while one is running, and a lock whose owning process is gone is removed automatically.
  Python environment provisioning uses its own operating-system file lock, `{data}/tools/.provision.lock`; a second
  caller (for example Decode main module pressed while the startup check is still running) waits for it, then reuses
  the environment if the first caller succeeded. The lock is released automatically when its process exits.
- Child processes are waited for; a process that runs past its time limit is killed and its pipes are closed.
- Logs: `{data}/logs/dependencies.log` (dependency operations), `{data}/logs/update.log` (launcher updates), and the
  engine log under `{data}/play/weavecore.log`.
- For RecompLauncher, `{data}` is the folder passed in `RECOMPLAUNCHER_DATA`. A fresh tarball copy becomes portable on
  first run and keeps `{data}` in `data/` beside the launcher; a mounted AppImage or unpacked AppDir always uses the
  per-user configuration folder (`~/.config/EmblemWeave` or `$XDG_CONFIG_HOME/EmblemWeave`; see the launcher's
  **About > Storage** for the exact path).

## Command-line equivalents

The same checks and installs are available for scripts and diagnostics:

```sh
EmblemWeave --deps-list [--json] [--online]     # inventory and status; --online checks for a newer spirv-tools
EmblemWeave --deps-check [--json]               # exit 0 when all required dependencies are ready, 1 otherwise
EmblemWeave --deps-install required             # Install All Required
EmblemWeave --deps-install optional             # install missing optional components
EmblemWeave --deps-install spirv-tools          # install or repair one dependency
EmblemWeave --provision-status                  # print the managed Python environment state, log and record paths; exit 0 when ready
EmblemWeave --provision-zbic                    # prepare and verify the launcher's Python and ZBIC environment now
EmblemWeave --version                           # print the launcher version
```

`--deps-install` accepts `required`, `optional`, `all`, or a comma-separated list of dependency ids
(`python`, `python-packages`, `curl`, `spirv-tools`, `vulkan-loader`, `vulkan-validation-layer`, `bash`, `clang`,
`cmake`, `ninja`, `dav1d`). The native-build `dav1d` row has no automatic installer; it reports the manual package hint. The output is also written to the dependency log. Development-only tools (`git`, `rust`, `dotnet`, `unicorn`)
appear in `--deps-list` for information but are never installed by the launcher.
