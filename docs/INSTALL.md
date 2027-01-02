# Installation, portable storage and game data

Release packages include the launcher and the platform-specific runtime assets. Game data is supplied by the user; build dependencies vary by platform. Start with the quick steps below; this page has the full storage layouts and game-data guidance.

Managed installs are also available through
[RecompLauncher](https://recomplauncher.com/game/emblemweave) and
[Quiver Launcher](https://quiverlauncher.com/apps/fire-emblem-fortune-s-weave-emblemweave),
which download EmblemWeave from the GitHub releases and keep it updated.
Under Quiver, saves are backed up from `data/save` beside the executable, or
`%APPDATA%\EmblemWeave\save` on older profile installs.

## Quick start

1. Download `EmblemWeave-<version>-windows-x64.zip` from the [releases page](https://github.com/XiONDiGiTaL/EmblemWeave/releases) and unzip it anywhere.
2. Run `EmblemWeave.exe`. A fresh release is **portable by default**: settings, saves, mods and logs stay in `data` beside the executable, so the whole folder can be moved as one piece.
3. On **Game Setup**, choose your own dump: a `.nup`, `.nx`, plaintext `.nsp`, plaintext `.xci`, or an extracted folder.
4. Press **Play**. The first launch builds the game from your dump automatically and starts it; later launches reuse the build and only redo what changed.

On Windows, release packages carry the prebuilt game runtime (`weavecore.dll`, compiled when the release was made) and the launcher downloads, verifies and manages the pinned Zig compiler and Python itself. A player does not need Visual Studio, the Windows SDK, LLVM, CMake, Ninja or NASM: the player build compiles only the lifted game code with Zig and links it against the bundled runtime. Visual Studio 2022 Build Tools with the C++ workload and the Windows SDK are only needed by a developer build from a source checkout (an engine tree without `tools/build`); the launcher then checks them and names any missing component. The shader translator ships in the zip with its own runtime, so the .NET SDK is not needed.

## Setup types at a glance

A setup type is **Supported** only where a test or a release run covers it. Everything else says what is missing
rather than implying it was tried.

| Setup type | Status | Evidence and limits |
| --- | --- | --- |
| Standard Windows release zip (portable, `portable.txt` beside the exe) | Supported | 0.1.47 stable Windows release; portable marker and data-folder tests. Settings, saves, mods and logs stay in `data` beside the executable |
| RecompLauncher-managed install (`RECOMPLAUNCHER_DATA`) | Supported | 0.1.47 release; storage-mode and portable-refusal tests. Settings, saves, mods and logs use the launcher's `{data}` folder; **About > Storage** names it and `--portable` refuses there |
| Windows profile install (`%APPDATA%\EmblemWeave`) | Supported | `platform::data_root` tests. Used by a copy made before portable-by-default, or one whose marker was removed |
| Custom folder, secondary drive, or a path containing `&` | Supported | The launcher writes no fixed paths, and an end-to-end CMake/Ninja build from a path containing `&` is a test (`engine::tests::a_cmake_ninja_build_runs_from_a_folder_cmd_would_split`) |
| Reusing an existing engine build from **Engine folder** | Supported | `engine::remember_in` tests. A fresh copy offers a discovered build on Overview instead of compiling |
| Two copies side by side | Supported | Sibling-discovery tests; a portable copy keeps its own settings, saves and build |
| A non-ASCII install or game path (for example a CJK user folder) | Not verified | The code uses Windows UTF-16 paths throughout, but no test or release run exercises one. Not claimed either way |
| Linux launcher with Windows engine through Proton | Experimental compatibility path | This is separate from native Linux gameplay. Proton/Wine play validation remains unverified; see [PROTON_VALIDATION.md](PROTON_VALIDATION.md). The Windows game engine must be built separately. |
| Linux x86-64 AppImage (published example: `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage`) | Official Linux distribution format; 0.1.48 release verification in progress | The historical 0.1.48-beta.1 prerelease introduced the AppImage path. AppImage layout, mounted/unpacked `AppRun` isolation and symlink runs are checked by `tools/tests/test_package_appimage.py`; dependencies install inside the launcher without terminal windows. Needs glibc 2.35+ (Ubuntu 22.04 or newer), a Vulkan 1.3 driver and loader, and `curl` (Python is not required; the launcher supplies its own runtime when the system has none), and FUSE or the `--appimage-extract-and-run`/unpacked fallback. The first window launch registers the desktop entry and icons. See [LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) |
| Linux native package: launcher **and** native engine, no Proton, no Wine | Official distribution target; gameplay verified for 0.1.47 on desktop and Steam Deck | 0.1.47 includes the native Linux engine. Arch Linux gameplay reached the opening cutscenes, character creator and tutorial battle, with audio and save round-trip evidence. Steam Deck gameplay is confirmed by a player report on 0.1.47 ([issue #7](https://github.com/XiONDiGiTaL/EmblemWeave/issues/7), 18 December 2026), with occasional pixelated textures and faces noted. Broad cross-distribution validation is still limited. Windows-only code-mod DLLs do not load. See [Linux status](LINUX_PORT_STATUS.md). |
| Linux launcher-only CI artifact (not a published game package) | CI-only | Used for launcher/package checks. It is not the stable Linux download and does not include the native game engine. |
| Steam shortcut and Game Mode | Implemented; desktop and synthetic tests pass; Steam Deck gameplay confirmed by a player report | `shortcuts.vdf` parser/writer, backup and atomic replace, **Add to Steam**; apenguin44 reported the 0.1.47 Linux release working on Steam Deck (issue #7, 18 December 2026). The shortcut, Game Mode helpers and handheld profiles are covered by desktop and synthetic tests. |
| macOS | Unsupported | No build, no release and no claim |

## Install the release

Download `EmblemWeave-<version>-windows-x64.zip` from the [releases page](https://github.com/XiONDiGiTaL/EmblemWeave/releases),
unzip it anywhere and run `EmblemWeave.exe`. **Development status:** EmblemWeave 0.1.48 is in development as the next
planned full release, targeting Windows x86-64 and the Linux x86-64 AppImage; both are official distribution targets.
On Linux, the official format is the AppImage. The historical `0.1.48-beta.1` prerelease introduced the AppImage path
and published `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` with a backup `.tar.gz`; the 0.1.47 stable Linux download
is still the older `.tar.gz` archive. Release verification for 0.1.48 is not complete. Make the AppImage executable,
run it directly, or use `--appimage-extract-and-run` when FUSE is unavailable; see
[LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) and [LINUX.md](LINUX.md). A new install opens in **Standard** mode, which keeps the everyday pages in
front; **Appearance → Interface** switches to Advanced without moving files. Choose your game on **Game Setup**, then press
**Play** on the Overview page: the first launch builds the game from your dump automatically and starts it, and later
launches only redo what changed. **Build the game** stays available for manual rebuilds. To build the launcher
yourself, see [docs/BUILDING.md](BUILDING.md).

A release zip contains `portable.txt`, so its settings, decoded modules, mods, logs and saves start in `data` beside
`EmblemWeave.exe`; your game folder is never written to. A copy made before portable-by-default, or one whose marker was
removed, uses `%APPDATA%\EmblemWeave` (Windows) or `$XDG_CONFIG_HOME/EmblemWeave` (Linux) instead. A mounted AppImage
and an unpacked AppImage folder always use `$XDG_CONFIG_HOME/EmblemWeave` (usually `~/.config/EmblemWeave`): they
never write portable files inside the package, and an unpacked AppImage folder refuses new portable switches. A fresh
backup tarball copy keeps portable-on-first-run behavior. The launcher's **About > Storage** page shows which folder is in use.

When RecompLauncher starts EmblemWeave, `RECOMPLAUNCHER_DATA` names the game's `{data}` folder and takes precedence over
portable mode: settings, saves, mods and logs go there, **About > Storage** marks it RecompLauncher-managed, and
`--portable` refuses instead of creating a second storage location. In 0.1.47 the compiled engine build and its caches
live under `{data}\build` and `{data}\cache\sccache`; an independent install keeps the engine checkout.

The zip and what it deliberately leaves out are listed in [PACKAGE.md](PACKAGE.md), and
`tools/package_release.ps1` builds it reproducibly.

## Install on Linux (AppImage)

The official Linux x86-64 format is the AppImage, and the Linux x86-64 AppImage is an official distribution target
for the next planned full release, EmblemWeave 0.1.48. The historical 0.1.48-beta.1 prerelease introduced the format
and published `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` with a backup `.tar.gz`; 0.1.47 stable remains the older
Linux tarball. No 0.1.48 package has been published yet. The commands below use the published 0.1.48-beta.1
AppImage; the 0.1.48 release will use the same AppImage layout.

```sh
chmod +x EmblemWeave-v0.1.48-beta.1-x86_64.AppImage
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage

# FUSE unavailable: extract and run without mounting
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage --appimage-extract-and-run

# Or unpack once and start AppRun from any writable folder
./EmblemWeave-v0.1.48-beta.1-x86_64.AppImage --appimage-extract
mv squashfs-root ~/EmblemWeave
~/EmblemWeave/AppRun
```

`AppRun` resolves its own folder, works through a symlink and after moving, and ignores `APPDIR`, `OWD`, `ARGV0`,
`LD_LIBRARY_PATH` or `APPIMAGE` inherited from another AppImage or parent launcher. The first window launch registers
the application menu entry and icons for this user: a mounted AppImage's entry launches the AppImage file itself (not
the temporary mount), and an unpacked AppImage folder's entry launches its `AppRun`. No portable files are written
inside an AppDir.

The AppImage bundles the launcher and native engine plus the X11 keyboard libraries winit needs. It still relies on
the host for glibc 2.35+ (Ubuntu 22.04 or newer), the Vulkan loader and a Vulkan 1.3 graphics driver, SDL3/Wayland/
X11/audio libraries, and `curl` for downloads. Its Python packages are provisioned automatically, and a pinned
Python runtime is downloaded when the host has no usable Python 3.10+; **Requirements** can install missing `curl`,
SPIRV-Tools and other packages for you. You also supply your own legally obtained game dump. Choose it on
**Game Setup**, then press **Play**; the package carries the native engine, so there is no build step. See
[LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) for the inventory and troubleshooting.

AppImages and unpacked AppImage folders do not self-update in place. Replace the AppImage file with a new download, use
an AppImageUpdate-compatible tool with the published `.zsync` sidecar, or let RecompLauncher manage a
RecompLauncher copy. The tarball and ordinary independent installs keep the in-place updater. The same native
engine limits apply: Windows code mods (DLLs) cannot load; RomFS mods and `.ips` or `.pchtxt` patches do. See
[LINUX.md](LINUX.md), [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) and
[MOD_COMPATIBILITY.md](MOD_COMPATIBILITY.md#native-linux).

## Updating

**Use the launcher's updater.** When a newer release is published, Overview shows **Update available**; **About > Updates** offers **Download and install**. The launcher downloads the release, writes the new launcher, docs and engine
sources over this install, and restarts once. `data\` (saves, settings, decoded modules and logs), the built game in
`engine\weavecore\game-build`, the fetched build tools and the third-party sources are kept. The updater records the
existing build as carried forward, so after an in-place update the restarted launcher opens ready to play: a launcher
version change alone does not make Overview ask for Repair or Rebuild. It never adds or removes
`portable.txt`, so a portable install stays portable and a profile install stays a profile install. An update started by a
launcher older than this one leaves the rest of the release in the download cache; the new launcher writes it on first
start, so those engine sources catch up without another download.

The launcher checks at startup; **About > Updates** can turn that off or check by hand. If a release has no Windows download,
the update card links to its release page instead of trying to install it. A failed executable swap starts the old launcher
and writes the reason to `logs\update.log`.

On Linux, the in-place updater is for the tarball and ordinary folder installs only. A mounted AppImage or unpacked
AppDir shows how to replace the package instead and keeps your profile data (`~/.config/EmblemWeave` or
`$XDG_CONFIG_HOME/EmblemWeave`). Close the launcher before replacing an AppImage file or running an external
AppImageUpdate tool.

The launcher is the small part; the engine build and the fetched build tools are the expensive part, and a new release zip is
mostly a new launcher and engine sources. There is no need to delete the old folder and start again. The exact layout,
preserved folders, verification command and recovery steps are in [PORTABLE_INSTALLATION.md](PORTABLE_INSTALLATION.md)
and [UPGRADE_AND_RECOVERY.md](UPGRADE_AND_RECOVERY.md).

**Updating by hand.** This is the fallback when the launcher cannot update itself, for example on a read-only folder:

- **Unzip the new release into the same folder.** It replaces the launcher, docs and engine sources, and leaves `data\` and
  the built game alone: your saves, settings, decoded modules, build output and the game itself keep working.
- **If you would rather unpack into a fresh folder**, keep these two from the old one and move them across:
  - `data\`: in a portable install this is where your saves (`data\save`), settings, mods and decoded modules live;
  - `engine\`: the engine checkout and the built `weavecore.exe`, plus the tools fetched into `engine\weavecore\tools`.

  Copy them in before the first launch and the new copy is the old one with a newer launcher.
- **Or keep the engine anywhere at all.** A fresh copy that cannot find an engine asks for one on **Game Setup > Engine
  folder**: press **Use another engine folder…** and choose the old copy's `engine\weavecore` (or the old copy itself). The
  launcher remembers it and plays the existing build. This is the one to use when the old build lives on another drive, or when
  the old folder is kept as a backup.
- **On first run it looks for you.** A copy with no build of its own checks `engine.txt` in its settings, in the profile
  settings folder and in the `data` folder of any EmblemWeave copy beside it, and looks for a built engine in those siblings.
  When it finds one, the Overview page opens with **A build is already on this PC** and a **Use this build** button; **Not now**
  declines that one until you say otherwise, and nothing is compiled before you answer.

Saves are not touched by any of this: in a portable install they are in `data\save`, and in a profile install in
`%APPDATA%\EmblemWeave\save` (Windows) or `$XDG_CONFIG_HOME/EmblemWeave/save` (Linux). **About > Storage** says which one
this copy uses.

## The build tools, and making them the release's job

The launcher manages the build toolchain itself. In a release package the player build runs the engine's own release
path (`game-build/release/weavecore_build.py --emblemweave`): the release carries the runtime compiled from the runtime sources
at release time (`tools/build/weavecore.dll`, `tools/build/sdk/weavecore.lib` and the stub sources), and the launcher
downloads and verifies the pinned Zig compiler (`portable::PIECES`, key `zig`) and Python automatically. It lifts the
prepared ExeFS, compiles the lifted game code with `zig c++ -target x86_64-windows-gnu` and links `weavecore.exe` against the
prebuilt runtime library, then copies `weavecore.dll` and the fonts beside the executable. The launcher's managed Python
environment (`{data}/tools/pyenv`) supplies capstone, lz4, zbic and zstandard; no Visual Studio, Windows SDK, LLVM,
CMake, Ninja or NASM is installed or used.

Visual Studio's C++ tools and the Windows 10/11 SDK are only needed by the developer/source build from a checkout that
has no prebuilt runtime. That build still uses the carried LLVM `clang-cl`/`lld-link`, CMake, Ninja, NASM, Python and
the pinned CMake source archives, and installs the lifter packages into `tools\.venv` on the first build. Optional tools
such as PowerShell 7, `uv` and the .NET SDK are not required for a player build.

`FireEmblemEngage-EngagePCRecomp` is the clearest comparison, because it is installed here and can be measured. Its
`START-HERE.txt` lists four requirements: Windows 10/11 x64, an AVX2 CPU, a Vulkan 1.3 driver, 40 GiB free, and no
build tools at all. Its folder carries `llvm/` (316 MB: clang and the MinGW-w64 target), `python/` (101 MB, a relocatable
interpreter with its packages), `bin/ninja.exe` (0.6 MB), its extractor and its translator. The player runs the setup,
points it at their dump, and waits. NX2navi does the same thing in the other direction: its launcher "downloads the build
tools" into its own folder and the setup .exe is the only file the player handles.

So the way to make EmblemWeave's setup one step is not to remove steps from the engine; it is to stop asking the
player to install what the zip can carry:

| Piece | Size | Can the release carry it? | Effect |
| --- | ---: | --- | --- |
| LLVM `clang-cl` + `lld-link` | about 250 MB unpacked | yes, LLVM's own license allows redistribution | removes the LLVM install |
| CMake | about 60 MB unpacked | yes, BSD-3-Clause | removes the CMake install |
| Ninja | under 1 MB | yes, Apache-2.0 | removes the Ninja install |
| Python + `zbic`, `capstone`, `lz4`, `zstandard` | about 120 MB | yes, PSF license plus wheel licenses | removes the Python install and the pip step; the carried interpreter is a full CPython with `venv` and pip |
| PowerShell 7, `uv`, Git, .NET SDK | 0 to 300 MB | already optional or replaced by the bundled translator | nothing to remove |
| Visual Studio C++ tools and the Windows SDK | 2 to 6 GB | the headers and import libraries are Microsoft's, and redistributing them is not ours to do | not needed for a player build: the release carries the prebuilt runtime and Zig compiles the lifted code; only a source checkout needs them, where the launcher's one-button `winget` line still runs |

The launcher now does that itself (`apps/emblemweave/src/portable.rs`). `toolchain::tool_path` puts
`engine/weavecore/tools\bin` first on the PATH every probe and every build step uses, so a piece that lands there is
found before anything installed on the PC, and the Requirements page reports it as **Carried** rather than installed.
For a developer/source build, the toolchain fetch gets **only the pieces the PC does not already have**: LLVM 23, CMake 3.25+, Ninja, NASM 2.14+ and a Python that can create a virtual environment are checked first, so a machine that already has usable copies downloads nothing. The release player build does not fetch LLVM, CMake, Ninja or NASM; it fetches only the pinned Zig compiler and its managed Python. A Python is only accepted when it can actually import `venv`, `ensurepip` and `ssl`; a 3.12 whose version looks
right but cannot build the environment is reported as **Incomplete** instead of **Ready**. `EmblemWeave.exe --fetch-tools`
forces the pinned pieces into the foreground, which is what a build machine should run. Progress from the automatic fetch goes
to `tools\fetch.log` and is shown in the setup guide and on Requirements while it runs.

| Piece | Archive | Pinned SHA-256 |
| --- | --- | --- |
| LLVM `clang-cl`, `lld-link`, `llvm-rc` 23.1.5 | `clang+llvm-23.1.5-x86_64-pc-windows-msvc.tar.zst` (264 MB) | `b2be3338…5029d7` |
| CMake 3.31.6 | `cmake-3.31.6-windows-x86_64.zip` (46 MB) | `d163cd3a…e4f836` |
| Ninja 1.13.1 | `ninja-win.zip` (0.3 MB) | `26a40fa8…74ae25bf` |
| Python 3.12.8 (full CPython) | `python.3.12.8.nupkg` (14 MB) | `406856be…faec049d` |
| NASM 3.02 (win64) | `nasm-3.02-win64.zip` (0.6 MB) | `161d0bfa…a19aee7` |

A developer/source first run downloads about **364 MB** when it needs every piece, including the six CMake sources, instead of the 1 GB the old full LLVM `.tar.xz` cost. Each archive is checked against the hash pinned in the table before it is unpacked, so a truncated or substituted
download stops with a message instead of filling `tools\bin` with something that half works. Anything that fails the
check is deleted and fetched again on the next run. The executables are linked into `tools\bin` (a hard link, which is
instant and costs no extra space) with LLVM's `lib` and CMake's `share` beside it, because both look for their files next
to their own `bin`. Only the LLVM files the build invokes are unpacked (about 320 MB instead of 3.4 GB). Checked archives
stay in `tools\download` after a successful install, so Repair can reuse them offline; older archives from previous pins
are removed. Older full LLVM installs are trimmed on the next start; CMake, Python, Ninja and NASM are left alone.

Downloads use `tools\download\*.part` and curl's resume support. A pause, dropped connection or closed launcher keeps the
partial file, and the next attempt continues it instead of downloading the whole archive again. The finished file is
always verified against its pinned SHA-256; a stale partial that resumes to the wrong bytes is discarded and fetched once
from the start. A lock file (`tools\.toolchain.lock`) uses an operating-system file lock to stop two launcher operations
from unpacking into the same folder. The lock belongs to the running operation and is released automatically when it
finishes or its process exits, so a multi-hour download stays locked and a killed process does not leave the toolchain
blocked; the file itself stays on disk for diagnostics. If the first-run fetch or a repair is still running, **Build the
game** stays available. A build started then waits on its own job thread until the fetch or repair finishes and releases
the tools lock. It shows the fetch progress as its current step, and logs `Waiting for another build-tool operation to
finish…` while a repair holds the lock. It then continues in the same run instead of racing the files. The wait can be
canceled. It stops with a message after 30 minutes. If an automatic fetch fails, the build logs why and retries the
missing tools in its own stages; the Requirements page shows **Retry download** and **Check again** also retries it. A
damaged carried tool is reported on Requirements and Overview with a **Repair build tools** button that downloads only the
damaged pieces.

For developer/source builds, the six CMake `FetchContent` archives (SDL3, zstd, ImGui, Vulkan-Headers, volk and VMA, 25 MB) are prepared by the toolchain fetch and by `EmblemWeave.exe --fetch-tools`, and are also checked by the build before its CMake configure. They live in `tools\cache\deps`, which the build passes as `NXRT_DEPS_DIR`, so a configure verifies the pinned hashes and extracts local files instead of downloading from GitHub; a machine that ran `--fetch-tools` or completed the toolchain fetch can build with the network disconnected. The release player build compiles with Zig and does not use these CMake archives. The texture build no longer fetches ISPC: the player build uses the
translated C++ encoder (`A2B_BC7E=cpp`); ISPC (158 MB) is only fetched by `fetch_third_party.ps1 -Ispc` for the developer
build.

The `.tar.zst` is decoded by the launcher itself (`zstd` + `tar`), so no 7-Zip, `zstd` or other program is needed. The
LLVM release uses a 1 GiB zstd window; unpacking it briefly uses about 1 GB of memory, then that memory is released.

Players no longer need Visual Studio at all: the runtime is compiled with the MSVC ABI at release time, and only the
lifted game code is compiled on the player's PC, with Zig against the prebuilt runtime's import library. Removing Visual
Studio from the developer/source build as well is a separate, bigger job: it means building the runtime and every static
dependency with clang against MinGW-w64 or libc++, which is the same ABI change a Linux build needs ([LINUX.md](LINUX.md)
phase 3). The smaller `llvm-mingw` compiler used by Hookshot cannot replace the source toolchain by itself: it ships
`clang`/`clang++` and `ld.lld`, but not the `clang-cl` driver or `lld-link` that the engine's MSVC ABI and CMake
toolchain use. Recompia's Zig toolchain avoids Visual Studio because its runtime is built for the MinGW ABI; that is the
same port, not a drop-in package swap. The exact blockers found in this
tree and the isolated experimental toolchain file are in [MINGW_FEASIBILITY.md](MINGW_FEASIBILITY.md).

## Portable mode

Every current release is portable by default: `portable.txt` ships beside `EmblemWeave.exe`, so the launcher keeps
`play` (the run folder and its `emblemweave.ini`), `work` (decoded modules), `save` and `logs` in `data`
beside the executable. Unzip it anywhere, carry it on a stick, and the whole thing moves as one piece with its saves and
build cache. A copy that already has a `%APPDATA%\EmblemWeave` profile and no marker keeps using that profile until you
switch it.

The switch is **About > Storage > Keep everything in this folder**: it writes the marker, creates `data` and copies
your saves across, and later runs and builds use the new data folder. Delete `portable.txt` to go back to the
profile folder. The game's own dump is read where it is, in either mode.

## Where the folder can live

Spaces are fine, including in a folder named after the game: a build was run from a path with spaces to check it. An
apostrophe and a non-ASCII character each used to be a trap for the shader translator, which MSBuild builds with item
transforms written as `@(Item->'…')`; when the path has either, the launcher builds the translator from a copy under its
own work folder and copies the result back, so the folder can be named anything without being renamed. Long paths, past
about 120 characters, still make CMake warn about object file paths; a shorter folder avoids the question.

## Preparing your game data

The simplest way is a **`.nup` dump** of your own copy of the game. On the
**Game Setup** page, choose **Choose package…** and select the file. EmblemWeave
then does the rest:

- it checks the container's table of contents and every file it reads against
  their SHA-256 hashes, so a damaged dump is reported rather than used;
- it copies the small ExeFS (about 70 MB) once into its work folder;
- it reads the RomFS (26 GB) **in place** from the `.nup`, so nothing has to be
  extracted, and it takes the title and version from the dump's own metadata.

The `.nup` is only ever read.

A **`.nx` archive** (NXFormat) works the same way. Its catalog, manifest and
block index are checked against the SHA-256 values in the archive's own header,
the ExeFS is copied out once, and the engine serves the RomFS straight from the
archive: each block is decompressed and its 16 KiB slices checked with CRC-32C
as the game reads them. Point **Choose package…** at the `.nx`; nothing is
extracted and the file is only ever read.

**Which build your copy is.** Game Setup also hashes your ExeFS modules against
the manifest the engine was tested with, taken from the preserved fefw-recomp
0.2.0 package: update 131072, `main` build `db93b0125f48…`. If all seven hashes
agree the check says so; a different build is reported as such, and still
recompiles, since the pipeline works from your own modules. The label on the
folder does not decide this: a tree labeled 1.1.1 that carries these same
seven modules is the supported build, while a folder renamed to look newer but
holding different bytes is reported as the different build it is.

An **`.nsp` package** works too, when it is a plaintext repack: one written
without keys, as unsigned program, control and meta NCAs. Pick it with
**Choose package…** as well. EmblemWeave unpacks it itself, once, into
the launcher's `work\nsp` folder, then uses that folder like an extracted dump,
so the game boots from it and the recompiler reads it. The unpack is repeated
only when the package's size or modification time changes, and the folder can be
deleted to reclaim the space.

A plaintext **`.xci` game card** is accepted the same way. EmblemWeave reads
the card's HFS0 root, opens its `secure` partition, and unpacks the program and
control NCAs into `work\xci`; the game and the recompiler then use that folder
like an extracted dump. Retail cartridge images keep their NCAs encrypted, so
they are refused with the name of the first NCA that needs a console key. A
decrypted XCI created by your own dump tool is what this path reads. EmblemWeave never asks for keys and cannot decrypt a retail image.

You can also use an extracted copy. EmblemWeave then needs:

| Item | What it is | Where it usually is |
| --- | --- | --- |
| ExeFS | The game's executable modules (`main`, `sdk`, `main.npdm`, ...) | `exefs\` |
| RomFS | The game's assets (`Fs.bin.zst` and the asset folders) | `romfs\` |
| `control.nacp` | Title metadata, including the version | `data\control\control.nacp` in an NSP extraction |

Choose the containing folder with **Folder…** on Game Setup. Plain dumps and NSP
extractions are both detected automatically, and every location can be set
individually. A retail NSP stays encrypted with the console's own keys, which
EmblemWeave neither has nor asks for, so only plaintext repacks are unpacked.

The game's `main` module is compressed with ZBIC, a Zstandard variant. Decode it
once with **Decode main module** on Game Setup. The launcher carries the bridge,
creates its managed Python environment at `{data}/tools/pyenv` automatically
(on Linux it downloads a pinned Python runtime when the system has none),
verifies every wheel against `SHA256SUMS` or the pinned SHA-256 of the `zbic`
wheel, and tests a compress/decompress roundtrip before decoding. No manual
Python or `pip install` is needed. Even if `main` is already uncompressed, the launcher still needs the
three segment files (`text.bin`, `rodata.bin`, `data.bin`), and **Decode main
module** extracts them.

Decoding writes to a staging folder and replaces existing decoded files only
after every segment matches the `main` header and you confirm the replacement.
