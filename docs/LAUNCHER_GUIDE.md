# Launcher guide

This is the short, task-first path through EmblemWeave. For every page and control, see [Using EmblemWeave](USAGE.md); for the download and build-tool details, see [Install and play](INSTALL.md).

## Before you start

- Windows 10/11 x64 or Linux x86-64. macOS is not supported.
- Your own legally obtained copy of *Fire Emblem: Fortune's Weave*. EmblemWeave does not include game code, assets, firmware or keys.
- On Windows, a release package builds the game with its bundled prebuilt runtime, the pinned Zig compiler and its managed Python; no Visual Studio, Windows SDK, LLVM, CMake or Ninja is needed. Only a developer build from a source checkout needs Visual Studio C++ tools, the Windows SDK, LLVM, CMake and Ninja. The stable native Linux package includes its ELF game engine and does not require a local compiler toolchain to play. A Linux source build needs clang/clang++, CMake and Ninja; the launcher supplies Python automatically. The **Requirements** page checks the active platform and shows the appropriate install path. See [Linux installation](LINUX.md) and [Linux build](LINUX_BUILD.md).

A Windows release zip is portable by default: `portable.txt` keeps settings, saves, mods and logs in `data` beside `EmblemWeave.exe`. **About > Storage** shows which folder the running copy uses, including a profile install under `%APPDATA%\EmblemWeave`. When RecompLauncher starts EmblemWeave, its `{data}` folder takes precedence and is marked RecompLauncher-managed; `--portable` refuses there.

When RecompLauncher provides your game dump, pressing **Play** in RecompLauncher uses **Straight to Game**: EmblemWeave receives `--game <your dump>` with `RECOMPLAUNCHER=1` and starts the game directly, without opening the launcher or asking for a second Play press. RecompLauncher's setup step validates the dump, builds or prepares the game, and reports a bad or incomplete dump. If direct startup cannot start (for example the dump is an unsupported format, is missing `exefs`/`romfs` or `main`, or preparation fails), EmblemWeave opens **Game Setup** with the reason, keeps the saved game selection and logs the error in `{data}/logs/launcher.log`; it does not open an empty game session.

Launching `EmblemWeave.exe` or the AppImage normally, without RecompLauncher's automatic-start request, keeps the normal launcher, saved settings, game selection, mods, saves and manual **Play** button. `--game <path>` alone only selects a dump for that launcher session. Supported inputs are a `.nup`, `.nx`, plaintext `.nsp`, plaintext `.xci` or an extracted folder with valid `exefs` and `romfs`. The startup and manifest paths are covered by automated tests; full gameplay through a RecompLauncher launch with a real dump is still pending verification on Windows and Linux.

The native Linux archive uses Linux profile/XDG data-root rules; **About > Storage** shows the active location. The Windows `portable.txt` and `%APPDATA%` examples above apply to Windows installs.

## First run in five steps

1. **Install the release** into a writable folder and run `EmblemWeave.exe` on Windows or `./EmblemWeave` on Linux.
2. Open **Game Setup** and choose your dump: a `.nup`, `.nx`, plaintext `.nsp`, plaintext `.xci` or an extracted folder. The launcher validates the container and the build identity; it only reads your dump.
3. If you chose a format that needs it, use **Decode main module** once. The launcher prepares its managed Python environment and `zbic` package automatically from verified wheels (downloading its own Python runtime on Linux when needed); it keeps the old segment files if decoding fails, and asks before replacing existing files.
4. Open **Overview** and press **Play**. On Windows or in a source checkout that needs a local engine build, Play builds the game from your dump automatically and starts it when the build finishes; later builds reuse what is still valid and only redo what changed. The published native Linux package already includes its ELF engine, so it goes straight to preparing the game.
5. The game runs from the launcher's play folder, not from your dump. Native Linux launches the packaged ELF engine; the optional Proton route is a separate Windows-engine compatibility mode. **Build the game** remains available on Overview for a manual rebuild.

If the build stops, read the failed stage and the command output in the status bar and **Diagnostics** (the activity log and last task log), then open **Troubleshooter**. The [Troubleshooting](TROUBLESHOOTING.md) page maps the common failures to the page that fixes them.

## The rail

A new installation starts in **Standard** mode and follows the desktop's light or dark appearance (falling back to Light when no preference is reported); choosing a scheme in **Appearance** keeps that choice. **Appearance > Interface > Advanced** adds the engineering pages without moving files or changing settings.

| Group | Pages | What they are for |
| --- | --- | --- |
| Home | Overview | Play, build, readiness, recent activity and next steps. |
| Game | Game Setup, Requirements | Choose and validate the dump; check the build tools. |
| Library | Saves, Mods, Cheats | Profiles and the slot editor; RomFS/code mods; quick and table cheats. |
| Runtime | Graphics, Feature Center, Performance, Performance Lab, Audio, Controls | Presets, resolution, upscaling; the hardware-aware component catalog; performance controller and measurements; volume/equalizer and controller bindings. |
| System | Handheld, Troubleshooter | Handheld layout and Steam Deck preparation; real checks, safe repairs and a diagnostic ZIP. |
| Settings | Appearance, About | Interface mode, color scheme, storage, version and updates. |
| Advanced | Recompilation, Diagnostics, Game Log | Pipeline detail, stop diagnostics and the live engine log. |

## Build and play

1. Choose the dump on **Game Setup** and wait for the validation line to finish.
2. Press **Play** on **Overview**. On Windows or when building the engine from source, the first Play runs the build automatically with live progress and continues into the game when it finishes. The native Linux package prepares the main module and shaders from your dump instead.
3. **Stop** returns to the launcher; closing the game window does the same. A failed build shows its reason and a Build again action without restarting the whole setup.
4. After changing mods, code patches, the engine revision or the toolchain, the launcher marks the build stale and asks for a rebuild.

The built game is under `engine\weavecore\game-build\weavecore\build\release\weavecore.exe` in a source checkout; in a normal Windows install the launcher owns that `engine` folder, and a RecompLauncher-managed install keeps the build under `{data}\build` (0.1.47 and later). Do not edit the built executable; change settings in the launcher or F1 instead.

## Saves and profiles

- **Saves** lists the slots in the current save and opens the slot editor (gold, renown, level, experience, stats, items and spells). Names come from your own game data.
- **Create New Profile** keeps an independent copy without changing the current save. **Load Profile** copies a profile into the account folder and moves the replaced save to `backups\<stamp>` first.
- A folder that is on disk but not at the account path is listed as an orphan; **Use this save** copies it into place after backing up the current one. The old folder is only read.
- A file moved back under a backup name (`<stamp>-Auto`, `<stamp>-Route_*`, `<stamp>-Chapter_*`) can be copied to the name the game opens with **Recover** or `EmblemWeave.exe --recover-saves`. The stamped file is left untouched.
- Import and profile loads have a rollback path on an error, but they are not crash-atomic between the backup rename and the copy. Keep `save\backups` until the game has loaded the save and a restart has kept it.

The complete walkthrough, including the account-folder layout, is in [Save recovery](SAVE_RECOVERY_GUIDE.md).

## Mods

1. Open **Mods** and choose **From archive…** or **From folder…**, paste a GameBanana link, or browse the game's GameBanana list. Archives can be `.zip`, `.7z` or `.rar`.
2. When a page offers several files and versions, the launcher asks which to install and marks the build that fits this PC. Install one variant of a mutually exclusive set; optional parts can be installed together.
3. Switch a mod on or off with its toggle. A mod with settings files gets **Settings**; the launcher opens the file in the app Windows associates with it and does not edit it itself.
4. ExeFS code patches live under `mods/<name>/exefs` and are applied to the launcher's copy of `main` before the lift. Rebuild after changing the active set.
5. With more than one mod installed, the list carries a search box (title, folder, author, version, kind or API), a kind filter (All, Code, RomFS, Patches, Other) and an order (name, newest, oldest). It states how many rows it kept of the total; a combined mod counts as Code, and the controls only choose which rows are drawn, so a toggle still switches the mod it is drawn for.

Trinity Core has its own expandable section under the installed list. It shows the installed version, checks the official releases, and can update, reinstall or verify the payload; the section keeps `.nxp-settings.ini` and user files and never reports a file check as runtime success. See [Trinity Core](TRINITY.md).

Mods are made and hosted by their authors. EmblemWeave does not review or host them; install only what you trust.

## Cheats

- **Quick cheats** are per-unit switches for the units found in memory: infinite HP, EXP +99 and max stats. Search again after a map loads.
- **Mod switches in the game**: the F1 menu's Mods tab lists every installed mod, off ones included, with an on/off switch. A switch renames the mod's folder (a leading `-` or `_` means off) and takes effect at the next start; the tab then offers **Reload game**, which starts the game again for you.
- **Atmosphere codes** can be pasted or imported as `.txt`; each is switched on or off and applied while the game runs. Data writes, pointer chains, conditionals, loops and button tests work; instruction patches do not.
- **Cheat Engine tables** (`.CT`) support `aobscan`/`aobscanregion`; their values are live, editable and freezable.

The same quick switches appear in EmblemWeave's in-game menu on **F10**; the engine's own **F1** menu is separate and does not replace F10. Use cheats in single-player and back up your save first.

## Feature Center

**Feature Center** lists every optional enhancement EmblemWeave manages (
FSR, DLSS, XeSS, frame generation, ReShade, the FFmpeg/D3D11VA movie decoder and
the built-in performance features) for the hardware it detected. Each card
shows its status (Compatible, Installed, Enabled, Active, Not applicable,
Unsupported configuration, Driver update required, Unavailable, Update
available, Verification failed or Installation failed), the reason, and only
the actions that apply. **Install** starts the same download-and-verify job the
Graphics page uses; **Configure** opens the page that owns the switches.
The catalog, the compatibility rules and the `--components` command line are
described in [Feature Center](FEATURES.md).

## Graphics and audio

1. On **Graphics**, choose a preset (Performance, Balanced or Quality) or set resolution, display mode, VSync, frame cap, render scale, upscaling and sharpening yourself.
2. Vendor upscalers (FSR 4.1.2/3.1, DLSS/DLAA, XeSS) are not shipped. In **Advanced** mode, use **Download** on the **Upscaler files** card to fetch and verify the official files, or put them in the folders the page names or use **Look for the files**; the page lists exactly what is found and what is missing. In Standard mode, press **Show advanced graphics** first.
3. On **Audio**, set the master volume (up to 200%) and the ten-band equalizer. The full F1 Audio panel applies the same master gain, presets and band sliders live.
4. Both pages read the files back. **What the game will start with** names the values that will be in force on the next start and those still waiting for it.

The engine's **F1** overlay holds the in-game versions of these controls. See the [F1 menu guide](F1_MENU_GUIDE.md) and [Graphics](GRAPHICS.md) for the file layouts.

## Diagnostics and reporting

1. **Troubleshooter** re-runs the real game-data and toolchain checks and offers the safe repairs it knows (rebuild, reset graphics, open logs).
2. Open **Troubleshooter > Report An Issue** and press **Create diagnostic ZIP**. It writes a timestamped ZIP under the launcher's `reports` folder: settings, logs, the game log and any freeze/crash report. It does not upload anything.
3. The same drawer opens a prefilled GitHub issue after you describe what happened. Attach the ZIP yourself.
4. **Diagnostics** and **Game Log** (Advanced) give the stop reason, guest threads, host events and the engine log for a deeper report.

## Updates

- When a newer release is published, **Overview** shows **Update available** and **Update now**; **About > Updates** offers **Download and install**.
- The updater replaces the launcher, docs and engine sources, keeps `data\`, the built game and fetched tools, and restarts once. It never adds or removes `portable.txt`. In-place updates are not available for mounted or unpacked AppImages or RecompLauncher-managed copies; replace the AppImage or let RecompLauncher update its copy.
- To update by hand, unzip the new release into the same folder (keeping `data\` and `engine\`), or point a fresh copy at the old engine folder on **Game Setup > Engine folder**. The exact layouts are in [Portable installation](PORTABLE_INSTALLATION.md) and [Upgrade and recovery](UPGRADE_AND_RECOVERY.md).

## If something goes wrong

- **The build stops:** read the failed stage in the status bar and **Diagnostics** (activity log and last task log), then open **Troubleshooter**; the log bundle is under `logs`.
- **The game does not see a save:** close the game, open **Saves**, compare **Save folder** with **Effective (emblemweave.ini)**, and follow [Save recovery](SAVE_RECOVERY_GUIDE.md).
- **A setting does not apply:** check **What the game will start with**; some values need the next start. The F1 overlay and the launcher write the same keys.
- **The launcher will not start or build:** run `EmblemWeave.exe --verify-tools` on Windows or `./EmblemWeave --verify-tools` on Linux, check **Requirements**, and read the newest log under `logs`.

## Related

- [Documentation hub](GUIDES.md)
- [Feature Center](FEATURES.md)
- [F1 menu guide](F1_MENU_GUIDE.md)
- [Using EmblemWeave](USAGE.md)
- [Save recovery](SAVE_RECOVERY_GUIDE.md)
- [Troubleshooting](TROUBLESHOOTING.md)
- [0.1.47 stable release notes](changelog/0.1.47.md)
- [0.1.48-beta.2 historical development notes](changelog/0.1.48-beta.2.md)
- [0.1.48-beta.1 historical prerelease notes](changelog/0.1.48-beta.1.md)
