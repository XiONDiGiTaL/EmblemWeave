# Portable installation

EmblemWeave is distributed as a folder, not an MSI or an installer. There is no machine-wide registration and nothing is
written outside the folders below unless the user chooses profile storage.

## What is in the release

```text
EmblemWeave-vX.Y.Z/
├── EmblemWeave.exe        launcher; the program to run
├── portable.txt           keep settings, saves, mods and logs in data/ beside the exe
├── LICENSE
├── README.md
├── docs/                  guides, changelog and screenshots
├── tools/                 offline archive/manifest/install verifiers (Python standard library)
├── upscalers/ffmpeg/      pinned FFmpeg shared libraries and their licenses
└── engine/weavecore/    engine sources, runtime, game-build projects and tools
```

The archive has one top-level `EmblemWeave-vX.Y.Z/` folder. Do not flatten it into an existing install; unzip it as a
sibling first, or overlay it deliberately as described below.

## First install

1. Download the Windows zip and its `release-manifest.json`.
2. Check the zip before extracting:

   ```powershell
   python tools/verify_archive.py EmblemWeave-vX.Y.Z-windows-x64.zip --extract verify
   python tools/release_manifest.py verify --archive EmblemWeave-vX.Y.Z-windows-x64.zip --manifest release-manifest.json
   ```

   The verifier scripts are in the release zip under `tools/`; run them from the repository or from an already
   extracted copy. Use a new empty `verify` folder.
3. Extract into a folder of its own, for example `<install-folder>`.
4. Run `EmblemWeave.exe`.
5. On **Game Setup**, choose your dump. On **Overview**, press **Play**: the first launch builds the game from your dump automatically and starts it.

On Windows, release packages carry the prebuilt game runtime (`tools\build\weavecore.dll` and its import library) and the
launcher downloads, verifies and manages the pinned Zig compiler and Python into `engine\weavecore\tools` when needed,
keeping the checked archives for offline repair. A player build compiles only the lifted game code with Zig and links it
against that runtime, so Visual Studio C++ tools, the Windows SDK, LLVM, CMake, Ninja and NASM are not needed. They are
only checked by a developer build from a source checkout without the prebuilt payload. The shader translator ships in
the zip and carries its own .NET runtime; the .NET SDK is not required to play.

## Portable and profile storage

`portable.txt` beside `EmblemWeave.exe` selects portable mode:

| Data | Portable mode | Profile mode (no marker) |
| --- | --- | --- |
| Settings, saves, mods, logs | `<install>\data\` | `%APPDATA%\EmblemWeave\` (Windows) or `$XDG_CONFIG_HOME/EmblemWeave/` (Linux) |
| Built game and engine output | `<install>\engine\weavecore\game-build\weavecore\build\` and `work\` | Same, beside the engine checkout |
| Game dump | The folder chosen on Game Setup; never copied into the release | Same |
| Fetched tools/third-party sources | `engine\weavecore\tools\` | Same |

### RecompLauncher storage

When RecompLauncher starts EmblemWeave it sets `RECOMPLAUNCHER_DATA` to the game's `recompdata` folder, and settings,
saves, mods and logs go there whether or not `portable.txt` is present. RecompLauncher moves, backs up and removes that
folder with the game.

Under RecompLauncher, **About > Storage** shows the actual `{data}` folder and marks it **RecompLauncher-managed**. The
portable switch is not offered, and `--portable` refuses with a nonzero exit status, because neither can change the
folder the launcher uses. In 0.1.47 and later, output goes to `{data}\build` (lifted libraries, the weavecore
build folders and the merged site list when mods add sites) and sccache to `{data}\cache\sccache`; the engine checkout is
only read. An independent install keeps the compiled game in the engine checkout; under RecompLauncher it lives in
`{data}\build`. On Windows a build path that is too long fails instead
of using the external build fallback; use a shorter library path or enable long paths. A native Linux release uses its packaged ELF engine from the install tree; source builds use the launcher-managed
build path when configured. The `{data}/proton` folder belongs only to the optional Windows-engine compatibility
mode, not to native Linux gameplay.

An existing save is not moved automatically. It stays at `%APPDATA%\EmblemWeave\save`, `data\save` beside the old
executable, or the Linux profile folder. Move that `save` folder into `recompdata\save`, or restore it from
RecompLauncher's **Saves** tab. The old folder is left as it is.

Do not move `data/` while the launcher is running.

## What must never be deleted during an update

- `data\` (in a portable install): saves, settings, profiles, mods, logs, decoded modules.
- `engine\weavecore\game\` or a separately chosen game folder: the user's own dump. The release never contains it.
- `engine\weavecore\work\`: lifted and decoded output.
- `engine\weavecore\game-build\weavecore\build\`: the compiled game and `weavecore.exe` in an independent install.
- `{data}\build\` and `{data}\cache\sccache`: the compiled game and build caches in a RecompLauncher-managed install (0.1.47 and later).
- `engine\weavecore\tools\.venv`, `tools\bin`, `tools\download`, `tools\cache\deps`, `tools\textures\third_party`,
  `tools\shaders\third_party`, `tools\shaders\build`: fetched or generated tools and validated archives; expensive to
  recreate and used for offline repair.
- `Old versions\` (Linux: `Old versions/`): previous launcher executables kept by the updater. Save and profile backups live under the save folder's `backups\`.
- `upscalers\` files the player supplied (DLSS/FSR/XeSS DLLs are not all shipped).
- `portable.txt`: its presence or absence is the user's storage choice.

An update replaces the launcher, docs and engine **sources**; it must not remove the list above. The launcher updater
skips `data`, `portable.txt`, the executable and the generated engine paths. See
[UPGRADE_AND_RECOVERY.md](UPGRADE_AND_RECOVERY.md).

## Updating

Use the launcher's update action on Overview or **About > Updates > Download and install**. In-place updates are not available for mounted or unpacked AppImages or RecompLauncher-managed copies. It downloads the release,
writes the new launcher, docs and engine sources over the install, keeps the built game and user data, and restarts once.
A launcher version change alone does not force a rebuild; the existing build is recorded as carried forward.
Quiver Launcher also installs by merging a release into the existing folder. It keeps the compiled game, and the
launcher recognizes Quiver's `installed-build.txt`/`version.txt` record on the next start and records the same carry,
so a Quiver update does not present the kept build as a mixed folder that needs rebuilding.

Do not use a generic zip updater that deletes the install folder first. If updating by hand:

- Unzip the new release into the existing folder, allowing it to replace `EmblemWeave.exe`, `docs/` and
  `engine/weavecore/` sources.
- Do **not** delete `data/`, the built game, `work/`, fetched tools or the game dump.
- Or unpack the new release into a fresh folder and keep the old `data/` and `engine/` as described in
  [INSTALL.md](INSTALL.md).

## Verifying an installed copy

If the release manifest is available:

```powershell
python tools\verify_install.py --root "<install-folder>" --manifest release-manifest.json
```

The verifier checks every file in the manifest and reports extra files. User data and generated build trees are ignored;
unknown extra source/docs files are warnings unless `--strict` is used. Missing or changed release files always fail.
Use this after a manual overlay, a failed update or a support report.

## Windows path notes

- The archive verifier rejects backslashes, drive letters, `..`, exact duplicates, case/Unicode collisions,
  Windows-reserved names, trailing dots/spaces and characters Win32 cannot create. A zip that passes can be extracted
  on a normal Windows filesystem without producing a flat or truncated tree.
- Spaces, ampersands and Unicode in the install path are supported by the launcher and engine. The build path has
  special handling for `& | < > ^ ( ) %`; see [BUILDING.md](BUILDING.md) and [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
- Very long paths can still hit the Windows 260-character default in third-party tools. Keep the install path moderate
  (for example `<install-folder>`), or enable long-path support in Windows.
- Do not put the install under a synced folder that rewrites timestamps or locks files during an update.

## Safety

The release tools never delete user data. They verify and report; they do not clean an install. If a check reports a
missing or changed release file, repair it by overlaying the same release or reinstalling the launcher, not by deleting
`data/` or the build.

On a shared or managed PC, coordinate before changing a testing installation that another process is using. Check for a
running `EmblemWeave.exe` and active builds first; replacing a running launcher fails by design.
