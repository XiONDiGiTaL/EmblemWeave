# What the release zip contains

Every release zip is built from this repository by `tools/package_release.ps1` on the Windows runner of
`.github/workflows/release.yml`. Nothing else goes in. Packaging downloads only what the script itself runs (`cargo
build`, `dotnet publish` for the shader translator, and the configure check of the extracted zip, which fetches the
pinned texture decoder sources into its temporary extraction; those sources are not added to the zip). The same script
still works locally for a dry run.

Before it builds anything, the package script and the release workflow run `tools/check_release.py`. When packaging, it
fails unless `Cargo.toml`, `docs/release.json`, the download button, the README's current-release line and the changelog
index all name the same version. Run without `--version`, it checks that the published pointers agree and allows
`Cargo.toml` to name one newer development version, provided that version has a draft changelog and an index row. The
version bump and the site stamp are therefore checked together instead of being discovered after the zip is published.

An unpublished candidate can be packed without flipping the public pointers:
`tools/package_release.ps1 -Candidate`. Its check requires the public 0.1.47 pointers to remain agreed, the candidate
changelog and index row to exist, and the site's download button to stay on the always-valid releases page. The
resulting `manifest.json` records `candidate: true`; it is not a publication step and must not be uploaded as a public
release until the publication step updates the pointers.

```
EmblemWeave-vX.Y.Z-windows-x64.zip
release-manifest.json    sidecar: SHA-256 of every file, plus source/build provenance
SHA256SUMS               combined checksums for the zip, translator and manifest
├── EmblemWeave.exe        the launcher (Rust, Release build) - this is the program you run
├── portable.txt           keeps settings, saves, mods and logs in data/ beside the exe
├── recomplauncher.json    how RecompLauncher sets the game up and starts EmblemWeave.exe
├── LICENSE                EmblemWeave's own license
├── README.md              the README from the tag the zip was built from
├── docs/                  every guide page the README links, the changelog and its screenshots
│   ├── PACKAGE.md         this file
│   ├── INSTALL.md, USAGE.md, BUILDING.md, SECURITY.md, TERMS.md, PRIVACY.md, LEGAL.md, DMCA.md
│   ├── PORTABLE_INSTALLATION.md, UPGRADE_AND_RECOVERY.md
│   ├── changelog/         what changed in each release, newest first
│   └── screenshots/       the images the README shows
├── tools/                 offline archive, manifest and install verifiers (Python standard library)
├── upscalers/
│   └── ffmpeg/            the bundled FFmpeg 8.1 DLLs, GPLv3 text, hashes and source notes
└── engine/
    └── weavecore/         the engine, in full source form (GPL-3.0-or-later, its own LICENSE and notices inside)
        ├── LEGAL.md, LICENSE, README.md, SECURITY.md
        ├── docs/          the engine's own documentation, including BUILDING.md and CONFIG.md
        ├── game-build/    the scripts and CMake projects that build weavecore.exe and its shader step
        ├── recomp/        the AArch64 lifter that turns your dump into C++ sources, and its headers
        ├── runtime/       the runtime: Vulkan renderer, audio, HLE services, the F1 menu, the tests
        └── tools/
            ├── shaders/   the shader translator sources, the reference corpus, and
            │   └── prebuilt/win-x64/   the translator, published with its own .NET runtime:
            │       ├── spirv_harness.exe
            │       ├── LICENSE.Ryujinx.MIT.txt
            │       ├── DOTNET-LICENSE.txt
            │       └── DOTNET-THIRD-PARTY-NOTICES.txt
            ├── textures/  the texture transcoders (astc-encoder and bc7enc_rdo are fetched, not shipped; ispc only for -Ispc)
            ├── tiling/    the tiling/layout tools
            └── nso/       the NSO/module helpers
```

`EmblemWeave.exe` also embeds the Trinity Core payload and `trinity-modweave`, the shared-asset composition
engine the Conflicts panel runs. The launcher writes both out on start: Trinity into the play folder's mods, and
`trinity-modweave` into the data folder's `tools` subfolder (`data\tools\trinity-modweave` for a portable copy,
`%APPDATA%\EmblemWeave\tools\trinity-modweave` otherwise). No player needs a Trinity build.

Each package also carries the tested Trinity Core for its platform under `TrinityCore/`:

```text
# Windows zip (EmblemWeave-v<version>/)
TrinityCore/exefs/Trinity.dll
TrinityCore/plugin.json
TrinityCore/emblemweave.json

# Linux archive (EmblemWeave-v<version>/)
TrinityCore/lib/libTrinity.so
TrinityCore/plugin.json
TrinityCore/emblemweave.json
```

The launcher uses that payload as an external fallback and installs the same bundled release into
`<profile>/play/mods/TrinityCore/`, which remains the one authoritative live location. `tools/package_release.ps1`
and `tools/package_linux.py` validate the binary format, architecture, exports, version marker and ABI metadata
before writing the archive, and each release manifest records the bundled Trinity `version`, `abi`, `binary`,
`platform` and `sha256` under a `trinity` object. The bundled release is pinned to the tested Trinity `0.4.0`
(ABI `1`) payload; see [TRINITY.md](TRINITY.md).

The engine tree is not a filesystem copy. `tools/package_release.ps1` asks `tools/verify_engine_tree.py` for the
`git ls-files` list, copies exactly those files, adds only the generated Windows shader translator with its notices and
the prebuilt game runtime (`tools/build/weavecore.dll`, `tools/build/sdk/weavecore.lib` and the stub sources), and then
verifies the copied tree has no untracked extras. The dump, `work`, `.github`, fetched texture/shader/download trees and the Linux
translator are not part of that list. A local object file or experimental source file therefore cannot enter a release
even when it sits in `engine/weavecore`; new releases stage the engine at `engine/weavecore`. The generated translator is accompanied by its Ryujinx MIT notice and the
Microsoft .NET redistribution notices; all three are required by archive verification.

## Deliberately not in the zip

| Left out | Why |
| --- | --- |
| `game/`, `work/` | Your dump and everything generated from it. Never shipped, never uploaded. |
| `game-build/**/build/`, any `*.obj`, `*.pdb` under `engine/`, and `*.lib` outside `tools/build/sdk/` | Build output. The zip's only executables are `EmblemWeave.exe` and the translator above; `tools/build/weavecore.dll` (the prebuilt runtime) and `tools/build/sdk/` (its import library and stub sources) are the one deliberate engine build payload, compiled by the release process and required by the player build. |
| `tools/textures/third_party/`, `tools/shaders/third_party/`, `work/refs/` (not `runtime/third_party/`, which the build needs) | Fetched from their upstreams during **Build the game**, pinned by URL and hash in `runtime/cmake/gfx_deps.cmake` and `tools/textures/scripts/fetch_third_party.ps1`. |
| `node_modules/`, `dist/`, `.git/`, `.github/`, editor folders | Development leftovers, never part of a player package. `.github/` holds the engine's issue templates, which belong to the repository, not to a download. |
| `.venv/`, `__pycache__/`, `*.pyc`, `.pytest_cache/` | The engine's Python environment and byte-compiled caches, created on your PC by **Build the game**. |

`upscalers\ffmpeg` is the only vendor-DLL folder in the zip. It carries `avcodec-62.dll`, `avutil-60.dll` and
`swresample-6.dll` so the optional movie decoder works without a separate download; the AMD, NVIDIA and Intel upscaler
DLLs are still the player's to obtain. The launcher finds the shipped folder beside `EmblemWeave.exe` and writes its path
into `[media] ffmpeg_dir`; `upscalers\ffmpeg\README.md` records the version, hashes, license and source links, and
`SHA256SUMS` is checked by the packaging script before it writes the zip.

`engine/weavecore/game-build/release/BUNDLED_TOOLS.txt` describes the tool bundle the engine's own build ships (Zig, an
embedded Python, a prebuilt lifter). EmblemWeave does not use that bundle and does not ship those tools; the file is kept
because it travels with the engine sources and states, correctly, that none of them contains game code.

Nothing else is filtered: the zip is the source tree as it is in the repository, so a file that is in the repository
but not in the zip is one of the rows above.

## Nothing personal, nothing from the dump

Generated documentation and examples use portable placeholders or standard system paths (`C:\Program Files\LLVM\bin`, `<game-dump>\…`), never
a contributor's personal folders, and the package carries no credentials, no `.env`, no keys and no logs. The two test
`.elf` fixtures and `recomp/oracle/difftest/corpus.json` are synthetic (hand-built instruction fixtures and AArch64 instruction
encodings), and `tools/shaders/corpus/sascha_dksh/` is Sascha Willems' MIT-licensed Vulkan sample shaders
rewritten into the Maxwell dialect, shipped with its license. `runtime/assets/prompts/prompt_icons.pak` is built from
Kenney's CC0 Input Prompts by `runtime/scripts/build_prompt_pack.py`, again with its license beside it. No file in the
zip is derived from a game dump: those live in `game/` and `work/` and never leave your PC.

## The Linux translator

`EmblemWeave-vX.Y.Z-shader-translator-linux-x64.tar.gz` (about 41 MB) holds `linux-x64/spirv_harness`, the same sources
published for `linux-x64`. It is not inside the Windows zip because a Windows player cannot run it: 41 MB of ELF would
double the download for nothing. The launcher looks for the translator under `tools/shaders/prebuilt/<platform>/` -
`win-x64` on Windows (including Wine and Proton, which run the Windows binary) and `linux-x64` elsewhere - so untarring
the asset into `engine/weavecore/tools/shaders/prebuilt/` is all a Linux build needs. It is built and archived on an
Ubuntu runner by `.github/workflows/release.yml`, so the executable bit is recorded and checked by
`tools/verify_archive.py`; if a copy somehow loses it, `chmod +x linux-x64/spirv_harness`.

## Linux packages

There are three Linux artifacts:

- **Native game package:** `EmblemWeave-vX.Y.Z-linux-x64.tar.gz` includes the native Linux launcher and the built `weavecore` ELF engine, shader tools and runtime assets. This is the playable Linux tarball package. Stable 0.1.47 was published in this form; the tarball remains the backup and non-AppImage install.
- **Linux AppImage:** `EmblemWeave-vX.Y.Z-x86_64.AppImage` with a `.zsync` sidecar is the official Linux x86-64 distribution target for EmblemWeave 0.1.48 and was introduced by the historical 0.1.48-beta.1 prerelease. It bundles the launcher and native engine and is built by `tools/package_appimage.py`. It does not self-update in place: replace it, use an AppImageUpdate-compatible tool with the sidecar, or let RecompLauncher manage a copy.
- **Launcher-only CI artifact:** `EmblemWeave-vX.Y.Z-linux-x64-launcher.tar.gz` contains the launcher, docs and
  presets, but no game engine. It is a CI/package-verification artifact, not the published Linux game download. It
  carries no `recomplauncher.json`, so RecompLauncher cannot treat it as an installable backup.

The public CI runner cannot build the native game engine because it has no user-supplied game dump, lifted modules or
translated shader cache. A machine with those inputs creates the playable package with
`tools/package_linux.py --native --engine …`.

The native package carries the shader tools beside the engine: `tools/shaders/ampere/extract_corpus.py`, the cache
validator, the published `linux-x64/spirv_harness` with its notices, and `recomp/requirements-player.txt`. It does not
carry the recompiler, so **Build the game** there translates the dump's shaders into `work/shaders/spirv` and writes the
run configuration, and reports the five compiling stages as skipped. `EmblemWeave --build-shaders` runs the same job
from a terminal. The first press of **Play** on a fresh extraction does that preparation on its own (the uncompressed
`main` and the shader cache) and then starts the game, so a new install never reaches the black-window state that a
missing cache causes.

## The native Linux archive and its manifest

CI cannot build this one either: the native engine needs the game's own files. A machine that has them builds it with
`tools/package_linux.py --native --engine …`, which writes
`EmblemWeave-vX.Y.Z-linux-x64.tar.gz` **and** `release-manifest-linux.json` beside it. The manifest names the archive,
its SHA-256, its size, the source commit and the commit its launcher was built from. A launcher-only archive gets no
release manifest, because no update can install it.

The Linux launcher reads that manifest first (`release-manifest.json` is the Windows one). It downloads the archive,
checks the SHA-256 and size the manifest pins, unpacks it, and reads the `ew-build-commit` stamp from the launcher
inside. A stamp that disagrees with the commit the manifest names stops the update before anything is written.

Upload both files to the release with:

```text
python3 tools/publish_linux_native.py --tag vX.Y.Z \
    --archive dist/EmblemWeave-vX.Y.Z-linux-x64.tar.gz \
    --manifest dist/release-manifest-linux.json
```

The script checks the pair (name, SHA-256, size, and the stamp against the commit) then uploads the archive, the
manifest and an updated `SHA256SUMS`. `--dry-run` prints the upload and changes nothing.

## What the publish job does with a release that already exists

The publish job in `.github/workflows/release.yml` creates a missing release as a draft, and updates a draft as a
draft. It publishes a draft once the Linux archive and its manifest are on it. A release that is already live keeps
the files it has, because the builds are not byte-for-byte repeatable and a replacement would change what people
already downloaded. A file the live release does not have yet is added, so a run that stopped partway can finish, and
`SHA256SUMS` then gains a line for that file. The merged checksum file keeps every line it already had, so the archive
lines on the release stay as they are. It is the one file a live release can be given again, and only when the added
file is not in it yet. No archive on a live release is ever replaced: a file that must change needs a new release. The
step log names the files it kept and the files it uploaded. The title and the notes of a live release are left as they
are too, because they may have been written by hand; to have this run's generated notes replace them, set the
repository variable `REFRESH_RELEASE_NOTES` to `true`, re-run the publish job, and unset it again afterwards.

## Size

The engine sources and the shader translator are most of the download; the translator is published as a single
self-contained executable so the build needs no .NET SDK and no .NET runtime. The launcher itself is about 14 MB. The three
FFmpeg DLLs add about 35 MB compressed; the package built while adding them measured 112.5 MB.

## Extracting on Linux or macOS

The archive is a plain zip: every entry is a relative path with forward slashes, and everything sits inside one
`EmblemWeave-vX.Y.Z/` folder, as every release has since 0.1.5. Extract it anywhere; the folder becomes the install
folder, with `EmblemWeave.exe` beside the `docs/` and `engine/` folders it expects.

Two things keep it that way, and both run on every release:

* `tools/package_release.ps1` writes the zip entry by entry instead of handing the folder to a compressor. Each
  name is built with `/`, each folder gets its own entry, and the tree's executable bits are set on the entries
  that need them. It then runs the verifier below against the file it just wrote and fails the release if the
  verifier does. Once the zip, release manifest and manifest are final, it replaces `SHA256SUMS` through
  `tools/release_sums.py`: the exact artifact set is checked, a missing or extra file fails, and an entry for
  `SHA256SUMS` itself or a duplicate is refused.
* `tools/verify_archive.py` reads an archive back and refuses it when an entry is absolute (`/x`, `C:/x`), carries
  a drive letter, climbs out with `..`, starts with `./` or `.\`, uses a backslash, contains a control character,
  or collides with another entry's name or case (which is how a Windows build produces a zip that drops a file on
  Linux). With `--require` it also checks that the files a player needs are at the paths the launcher reads:
  `docs/PACKAGE.md`, `docs/changelog/`, `engine/weavecore/`, `tools/` and the translator. Official packages contain only
  WeaveCore engine files; the README-only `engine/fefw-recomp/README-LEGACY.txt` marker is kept for older launchers and is
  removed by startup migration. With `--extract` it
  unpacks the archive into a temporary folder, checks nothing landed outside it, and checks the executable bit.
  It runs on Windows and on Linux with only the Python standard library, so a Linux user can check a download
  before extracting it:

```sh
python3 tools/verify_archive.py EmblemWeave-vX.Y.Z-windows-x64.zip --require EmblemWeave-vX.Y.Z/docs/PACKAGE.md
```

```sh
unzip -q EmblemWeave-vX.Y.Z-windows-x64.zip -d EmblemWeave
python3 -c "import zipfile;print(zipfile.ZipFile('EmblemWeave-vX.Y.Z-windows-x64.zip').namelist()[:3])"
```

Before it publishes, `tools/package_release.ps1` also extracts the zip and runs the engine's own CMake configure
from the extracted tree: the first step a missing source folder kills, and the one that caught the release without
`runtime/third_party`. It needs the developer Visual Studio C++ tools and LLVM (the release player game build uses Zig against the prebuilt runtime), and fetches the graphics dependencies a build fetches (into `%LOCALAPPDATA%\nxrt\deps`, so only the first run needs
the network). It skips, with that reason, when those tools are absent, and `-SkipConfigureCheck` turns it off.

Both print names like `EmblemWeave-vX.Y.Z/docs/PACKAGE.md` with `/`.

The symptom of files landing in one flat pile with `\` in their names comes
from re-packing the folder on Windows with a tool that writes backslashes (Windows PowerShell 5.1's `Compress-Archive`
does; `pwsh` 7 and Explorer do not). If you see it, check the archive's `sha256` against the release notes - if it differs,
you are extracting a re-zipped copy, not the download.

The Windows release workflow builds and verifies the Windows zip on its Windows runner. The native Linux archive is
built from a machine with the user's game data and published with its Linux manifest; the launcher-only Linux artifact
is used for CI checks. The standalone Linux shader-translator asset is built on Ubuntu, so its executable mode is
preserved by the Linux archive writer.

The `.exe` in the Windows package is a Windows program and runs natively on Windows or through Wine/Proton. The Linux
package contains a native ELF launcher and engine and does not need Wine or Proton. The optional Windows-engine
compatibility route is documented in [STEAMDECK.md](STEAMDECK.md).

## Verifying a download

Each release note carries the `sha256` of its zip. On Windows:

```powershell
Get-FileHash EmblemWeave-vX.Y.Z-windows-x64.zip -Algorithm SHA256
```

Compare it with the value in the release notes. The release also publishes `release-manifest.json`, which lists every
file and its own SHA-256, plus a combined `SHA256SUMS`. The zip carries the same verifiers under `tools/`:

```powershell
python tools\verify_archive.py EmblemWeave-vX.Y.Z-windows-x64.zip
python tools\release_manifest.py verify --archive EmblemWeave-vX.Y.Z-windows-x64.zip --manifest release-manifest.json
python tools\verify_install.py --root . --manifest ..\release-manifest.json
```

The last command checks an unpacked install against the manifest; user data and generated build output are ignored. The source for the tag is public, so the strongest
check is to build the launcher yourself (`cargo build --release -p emblemweave`) and compare behavior.

**`release-manifest.json` and `SHA256SUMS` describe the published archive only.** A clean extraction of the zip matches them; a folder stops being that extraction once it is played, updated, hotfixed or used as a working tree, so do not expect `verify_install.py` to pass there and do not edit the sidecars to make it. `sha256sum -c SHA256SUMS` also needs the published archives beside it, so it cannot succeed inside an extracted folder.

## Rebuilding the package

```powershell
pwsh -File tools/package_release.ps1 -Version 0.1.12
```

The script reads the version from `Cargo.toml` when `-Version` is omitted, builds the launcher and the translator if
they are missing, then stages the prebuilt game runtime under `engine/weavecore/tools/build/` (`weavecore.dll`,
`sdk/weavecore.lib` and the `weavecore_stub.cpp`/`weavecore_rt_api.h`/`weavecore_fma.c`/`weavecore.rc`/`weavecore.manifest`/`weavecore.ico` files).
The runtime comes from `-RuntimeDir` (default `engine\weavecore\game-build\weavecore\build\rtdll`) and is built
beforehand with `pwsh engine\weavecore\game-build\scripts\build_weavecore.ps1 -Target weavecore_rt -BuildDir build\rtdll
-CMakeArgs '-DWEAVECORE_RT_DLL=ON'`; the release workflow does this on its Windows runner. The zip carries that payload so a
player build compiles only the lifted game code with the managed Zig compiler and never needs Visual Studio, the Windows
SDK, LLVM, CMake or Ninja. The script copies the tree above, writes `target/pkg/EmblemWeave-vX.Y.Z-windows-x64.zip`,
and prints its `sha256`.
