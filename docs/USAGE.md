# Using EmblemWeave

The rail groups pages by what you are doing. This page is the full tour: every page, the display settings, upscaling files, and the in-game menu.

> Looking for a task-based walkthrough? Start with the [Documentation hub](GUIDES.md), the [Launcher guide](LAUNCHER_GUIDE.md) and the [F1 menu guide](F1_MENU_GUIDE.md). The rest of this page is the full page reference.

A new installation starts in **Standard** mode. It has **Home** (Overview), **Game** (Game Setup, Requirements), **Library**
(Saves, Mods, Cheats), **Runtime** (Graphics, Feature Center, Performance, Performance Lab, Audio, Controls), **System** (Handheld,
Troubleshooter) and **Settings** (Appearance, About). On Linux, a detected handheld or Steam Gaming Mode can use the optional controller-first handheld layout instead of the desktop rail; see [STEAMDECK.md](STEAMDECK.md). **Appearance → Interface → Advanced** adds **Recompilation**, **Diagnostics** and **Game Log** without moving files
or changing any setting; a configuration from an older release stays in Advanced. A direct Build details, Diagnostics or
Game Log link reveals Advanced automatically. The choice is saved.

The top strip is the launcher's own shell, with the window controls, version and build revision; the strip along the bottom
carries the current job and the readiness line.

## In-game menus

- **F1** opens the engine's settings overlay: Overview, Graphics, Performance, Upscaling, Pacing, Audio, Mods, Cheats, Advanced (Controls / Game), Diagnostics and System.
- **F6** opens the Save State Manager, a dedicated page that reuses the F1 theme and controller navigation. It lists the five save-state slots and their screenshots/metadata, and lets you rename, delete and rebind hotkeys. Capture and restore are not yet available in this runtime build, so the page and hotkeys explain the blocker and refuse Save/Load; see [SAVE_STATES.md](SAVE_STATES.md). F6 is configurable in `save_states.ini`.
- **F10** (or **Back + RB**) opens EmblemWeave's in-game menu: pause/resume, a screenshot, restart at the title screen, stop and return to the launcher, quick cheats, cheat codes/tables, display settings, the controls in use and the **Save states** tab (reads the runtime's slot storage; offline rename/delete/open folder; Load stays disabled with an explanation). The **Save states...** button on the launcher's **Saves** page opens that same tab without a running game.

The menus share the same `emblemweave.ini`, `controls.ini` and F1 theme; see the [F1 menu guide](F1_MENU_GUIDE.md) for the tab-by-tab walkthrough.

## The rail and the pages

The rail groups the pages by mode. **Standard** has **Home** (Overview), **Game** (Game Setup, Requirements), **Library**
(Saves, Mods, Cheats), **Runtime** (Graphics, Feature Center, Performance, Performance Lab, Audio, Controls), **System** (Handheld,
Troubleshooter) and **Settings** (Appearance, About). **Advanced** restores **Recompilation**, **Diagnostics** and **Game Log**; a direct link to one of those pages
reveals Advanced automatically. The strip along the top carries
the wordmark, the page you are on, and the version with the build revision; the strip along the bottom carries the current
job's progress or the readiness line, and the last thing the launcher did. On **Overview**, the column on the right shows
where the game data, the recompiler and the runtime stand, and what the launcher has just done.

The desktop launcher opens at 1440×900 (Windows minimum 1120×720; Linux minimum 960×600). On Linux with the handheld
layout active it opens at 1280×800 on a detected Steam Deck or 1280×720 on another handheld, with a bottom tab bar and the
same pages and settings. The page column stops at a fixed measure and is centered, so a wide window does not stretch the
text; below 1240 wide the status column steps aside so the page keeps its width; the rail scrolls when the window is too
short for every page; and the lists inside pages grow and shrink with the window. Every button is the same size, and every
control (buttons, sliders, switches, cards) is one liquid-glass material that takes the chosen scheme's accent, glow and
rim.

| Page | Purpose |
| --- | --- |
| **Overview** | **Play** prepares the game when needed and starts it: the first launch builds it from your dump automatically, and later launches only redo what changed. **Build the game** remains for manual rebuilds. Load a save profile and jump to the save editor, mods and cheats. Also readiness, the boot test of the Rust runtime, next steps, and recent activity. |
| **Handheld** | Linux handheld and Steam Deck preparation: detected device, session, Gamescope and controller evidence; Auto/On/Off handheld layout and controller navigation options; the explicit, reversible **Add EmblemWeave to Steam** launcher shortcut; Gamescope launch advice; Battery Efficiency, Balanced, Performance, Maximum Performance and Custom profiles with a restore snapshot; and lightweight built-in or user JSON extension packs. Never changes TDP, clocks, refresh, system files, saves or mods. |
| **Game Setup** | Choose and validate your game data (a `.nup`, `.nx`, `.nsp` package, a plaintext `.xci` game card or a folder) and set the language and profile. |
| **Saves** | Save profiles: keep the current save under a name and load any profile later (the save it replaces goes to the backups folder). Each profile card's automatic portrait follows the save's route lord (Cai, Dietrich, Theodora, Leda, or Eshmel (F)/(M) from the save's own portrait profile id); the pencil in a card's top-right opens the portrait picker directly. The **Slots in the current save** drawer starts collapsed and lists the slots when opened, with an editor for gold, renown and each unit's level, experience, max HP, stat gains, class, weapon masteries, items and spells, plus convoy quantities; names come from your own game data. The editor shows current and changed values, keeps the previous values for **Revert**, and writes only after validating the game's checksums and native zstd frame. **Restore original** recovers the first pre-edit copy (`.orig`) and keeps the replaced file as `.pre-restore`; a save that fails validation is not written. Imports saves from yuzu, suyu, sudachi, Citron, Eden, torzu, Ryujinx-yuzu, lichii and fritchii, from any folder, and exports to the emulator layout. |
| **Mods** | Installed RomFS mods, switched on and off with a toggle. Hovering or keyboard-focusing a mod shows a small information card with its GameBanana thumbnail, title, author, description, version and page link; Trinity Core gets its official logo, XiØN credit and bundled description instead of invented GameBanana metadata. A mod with settings files has a **Settings** button: Trinity Core's **Trinity Settings** opens a native dialog for its supported settings (`trinity.enabled` and `trinity.prefix_guard`) with validation, safe reset and an optional advanced INI editor; every other mod's button opens the file in the app Windows uses for it, or, when the mod has several or an update put the new version's default beside one, lists them by path (the default as `<file>.new (new default)`, under its file) with **Open mod folder**; the launcher does not edit them itself. Installs from a .zip, .7z or .rar archive, a folder, a GameBanana link, or the game's GameBanana list browsed in the launcher. When a mod's page offers several files, the launcher asks which ones, with old versions and source-code-only downloads hidden and the file that fits this PC build recommended and ticked; each file ticked is installed into its own folder. When a download holds several versions or parts of the mod, it asks which to install and installs only those: builds for different platforms (Switch, emulator, PC, Obelisk, recomp), and variants that replace the same files (a light and a dark theme), exclude each other, so of several picked only one is switched on: the recommended one, or the first picked when the recommended one is not among them; variants whose files are all different are optional parts, all switched on. Several installs can run at once, each file ticked in the file picker is one of them, and their questions wait in turn; files of the same mod (one file family, a mod's builds) install one after another, the one that fits this PC build first, so it comes in switched on and the others as second copies, switched off, which the picker says before you install. When a page's files you have or tick are of more than one mod, each folder's name adds its file's family (`Two Mods - manualstacking`). On a mod you already have, the GameBanana list offers **Install another file** once the launcher has read its page this session (installing from it, or **Check for updates**, since the list was last refreshed) and found more than one current file: it opens the file picker, where files of a family you have are marked *(installed)* and not ticked. Otherwise it offers **Install again**, which asks first (**Install a second copy?**) and then installs the file, or opens the picker when the page has several. A second copy of a mod that is switched on (a file of the same family from the same GameBanana page, as a page can hold two mods, or a code mod with a DLL of the same name) is installed switched off, and the message names the copy that is on; the Conflicts card lists switched-on code mods that ship a DLL of the same name. Mods installed from GameBanana are checked for updates with **Check for updates** (or, with the page's **Check automatically** switch on, off by default, when the page first opens after the launcher starts): a newer upload, even under the same version number, shows an **Update** button that puts the new version in the mod's place, keeps its on/off state and load order, carries its settings over, and moves the old copy to `mods-removed`; **Update all** downloads up to three at a time. When the launcher can't tell which upload follows the installed one, the file picker asks for one file, as an update replaces one copy. Settings files are `.ini`, `.cfg`, `.toml`, `.conf` and `.settings` files, and `.json`, `.txt`, `.yaml`, `.csv` or `.tsv` files with `settings`, `config` or `favorite` in the name, outside `romfs/` and `src/`; code, game data and manifests (`plugin.*`, `manifest.*`, `mod.toml`, `emblemweave.json`) never count. The launcher records what each download shipped (`shipped` in `emblemweave.json`), and an update carries a settings file over only when the mod wrote it at run time or you changed it; a default left as shipped gives way to the new version's. For a mod installed before that record existed, every settings file is carried over, so a default you never changed keeps its old values for the keys it already has. A carried file the new version ships with different contents is never just copied over it: an `.ini` is merged (your file stays as it is, with your values, comments, order, line endings and any keys you added or the new version removed; each new key is added with its default, and the comment lines just above it in the new version, at the end of its section, and each new section at the end of the file; names match in any case). A key you deleted from the shipped default counts as new and comes back with its default. Any other file, or an `.ini` that is not UTF-8 text (UTF-16, say) or ends its lines with a carriage return alone, stays yours with the new version's default beside it as `<name>.new`. The update message lists the entries added and the `.new` files. A settings file you changed that the new version no longer ships (renamed or dropped) is kept in the mod folder, and the update message says so. **Skip** hides that upload; `"no_updates": true` in a mod's `emblemweave.json` turns the check off for it. While the game runs, **Update** and **Update all** are unavailable ("Close the game to update"), and code mods cannot be switched on or off: a switched-on one cannot be switched off or removed, because Windows keeps a running mod's DLL locked, and one switched on would only load when the game starts. A switched-off code mod can still be removed. Applying a profile leaves such mods as they are and says so, and a mod it cannot switch does not stop the rest; a profile applied only in part is not marked as applied. Code mods made for the engine (a DLL in the mod's `exefs`, `engine/weavecore/runtime/include/nxrt/mod_api.h`) are installed and load when the game starts; one that brings hook sites (`exefs/*.sites`) asks for Build the game once after it is installed, updated or removed. Patch-only mods with `.ips`, `.ips32` or IPSwitch `.pchtxt` files are installed and applied to the launcher's uncompressed copy of `main` before lifting, so they also need a build; the [ExeFS code patches](PATCHES.md) page has the naming, syntax, conflict and rebuild rules. Patch support has shipped since 0.1.37. |
| **Cheats** | Atmosphere cheat codes, pasted or imported as `.txt`, each switched on and off and applied about 60 times a second while the game runs (data writes, pointer chains, conditionals, loops and controller-button tests work; instruction patches do not). Cheat Engine tables (`.CT`): `aobscan`/`aobscanregion` entries search the game's memory, and the values below them show live, can be typed in, and can be frozen. |
| **In-game menu** | While the game runs, F10 (or Back + RB on a controller) opens EmblemWeave's menu on top of it: pause and resume, a screenshot of the game window (saved to Pictures\EmblemWeave), restart at the title screen, stop and return to the launcher, quick cheats, cheat codes and tables, display settings (window mode, picture size, frame rate counter), the controls in use, and the installed mods with an on/off switch for each. The game loads mods only at start, so the Mods tab marks a change as needing a restart and offers **Reload game**, which starts the game again with the switches as they are. |
| **Quick cheats** | Per-unit switches for the units found in the game's memory, using the record layout of the community Cheat Engine tables (stats are single bytes, experience is a running total): infinite HP (current HP held at the unit's max HP every 8 ms, including from 0 HP), EXP +99 (+99 EXP every quarter second, up to the end of the current level; it never writes the level) and max stats (max HP and every stat set to 99). Select a unit for one-shot **Restore HP**, **Set Level 10** and a confirmed **Reset level & EXP**; reset does not invent stat gains. The same state is on the launcher's Cheats page and the in-game menu's Quick tab (F10); search again after a map loads. Find Units checks the heap first with one idle-priority worker and 4 MiB reads, then falls back to the rest of the guest range only when it finds nothing. The **Party & free time** section adds an item pickup multiplier for convoy stacks (only an existing stack of 2+ is multiplied; new rows and one-slot gear such as weapons, tomes, staves and shields are left alone) and **Hold the free-time clock**, which keeps the current date and time so its six-hour turn boundaries do not pass. |
| **Recompilation** | Run the separate Rust research pipeline (parse, decompress, decode, recover, analyze, emit C, compile, verify, prepare) with live progress. The supported game build runs automatically on the first **Overview > Play**, and **Build the game** can run it manually; its eight stages report in the status bar and in **Diagnostics**. |
| **Feature Center** | Hardware-aware catalog of optional components: compatibility rules, statuses, install and configure actions, and the `--components` command line; see [FEATURES.md](FEATURES.md). |
| **Performance** | The adaptive performance controller's page: status, modes and live diagnostics. |
| **Performance Lab** | Measurement and comparison tools for performance work; see [PERFORMANCE.md](PERFORMANCE.md). |
| **Graphics, Audio, Controls** | In **Standard**, **Graphics** offers Performance, Balanced and Quality presets plus resolution, display mode, VSync, frame cap, render scale, FSR 1.0 or native upscaling, sharpening and shader precompiling. It writes the settings the engine can act on into `emblemweave.ini` before every start; only values that changed since the last start are written, so a setting changed in the game's own F1 menu stands until you change it here. **Advanced** restores the full page, including FSR 4.1.2 / 3.1, NVIDIA Image Scaling, DLSS/DLAA, XeSS, frame generation, ReShade, upscaler DLL folders, the **GPU** picker and shader-compile tuning. The GPU picker lists each Vulkan 1.3 adapter this PC reports by name, type and video memory; choosing one writes its full name to `[gfx] gpu` for the engine. **Audio**'s master volume goes to `[audio] volume` in `controls.ini` and can now go to 200% (above 100% is a limited boost that applies immediately; the engine's limiter prevents digital clipping), while **Buffer** writes the engine's output latency margin to `[audio] out_latency_ms` in `emblemweave.ini` (0 to 200 ms); the ten-band **Equalizer** offers eight presets (Flat, Bass, Treble, Vocal, Warm, V-Shape, Night and Headphones Boost) plus a Custom curve from the F1 menu. Advanced Graphics and Audio panels fold into drawers with a one-line summary, and **Controls** draws ZL/ZR travel as bars and edits the game's `[padmap]` bindings: one row per physical control (the four face buttons by position, both shoulders, both triggers, Start, Back, both stick clicks and the four D-pad arms), each set to a game-pad button, **Default** for the built-in mapping, or **Nothing**. The page writes the same `controls.ini` the engine reads before every start, so a choice here is the mapping the game uses; a combination the engine's own F1 menu wrote (`A+B`) is kept until it is changed. While playing, display settings are in the in-game menu. |
| **Appearance** | **Interface** switches between Standard and Advanced at any time; both modes use the same installation and settings. Choose between the [XiØN](https://github.com/XiONDiGiTaL) scheme (XiØN's own palette, from xiondigital.net), Arcade (a retro video-game palette of hot pink, arcade yellow and cyan on violet, over a neon grid), FE (gold, white silver and royal blue), Ember (ember orange and molten gold over oxblood steel), Verdant (emerald and pale gold over moss-black), Frost (glacier blue and ice silver over midnight), RecompLauncher and Light. The logo artwork is recoloured to match each scheme, and every control takes its accent, its glow and its rim from it. **Fonts** chooses the interface font (Noto Sans by default), a separate Unicode fallback (Noto Sans CJK by default), a monospace font, font size, UI scale and optional imported font files, with a live multilingual preview. The fallback is used only when the selected face lacks a glyph; the automatic chain behind it stays active: bundled Noto Sans CJK, Noto Sans, Noto Sans Symbols 2 and Noto Emoji, then the system font backend. |
| **Diagnostics** | Stop reason, guest threads, host events, imports reached and the final events before a stop, with search and export. Its **Log** tab lists the log files: every task writes its own under the launcher's `logs` folder (`data\logs` in a portable install), with the compiler or script it ran, that tool's whole output, and why it stopped, so a failure can be sent on instead of described. |
| **Troubleshooter** | The real game-data and build-tool checks in one place, the safe repairs the launcher can run (rebuild, reset graphics, open the logs), a plain explanation of long-session memory use, and an **Report An Issue** drawer. Its **Create diagnostic ZIP** button writes a real `.zip` under the launcher's `reports` folder with settings, logs, the game log and any freeze or crash report; nothing is uploaded. The drawer also opens a prefilled GitHub issue after you write what happened. |
| **Requirements** | Every build dependency, what it is used for, whether it is installed, the official install command, and a **Check again** button. The bundled shader translator removes the .NET SDK requirement. **Updates and existing builds** names the settings/saves/mods, engine/build and game-run folders, and explains that updates keep them and Build reuses a valid build unless the engine revision, toolchain or settings changed. |
| **Game Log** | The game engine's log, followed live while the game runs: info, warnings and errors (each counted and filterable), search, copy, this run or the previous one, and **Pop out** to keep it in a window of its own. |
| **About** | Version, build revision, what each runtime is, credits and legal information. |

Press <kbd>Ctrl</kbd> + <kbd>1</kbd> to <kbd>9</kbd> to jump between pages. From the command line,
`EmblemWeave.exe --page Diagnostics` opens a page, `--game <path>` uses that dump (a package or an extracted folder) as if it had been chosen on Game Setup, `--build-engine` builds the game as soon as your game data is detected,
`--boot-test` runs the boot test, `--handheld` or `--desktop` overrides the saved handheld layout mode for that run, `--screenshot <file.png>` saves the launcher's own frame and closes, `--play` starts the game as Play does and then prints whether it presented a frame, whether cheat memory is readable, and whether a cheat write holds (a unit's HP raised, read back and put back; see [Gameplay verification](GAMEPLAY_TESTING.md)), and `--tour` walks through the features by itself (for recording showcase footage; it never saves settings).

Under RecompLauncher (`RECOMPLAUNCHER=1`), `--game <path>` starts directly into gameplay without opening EmblemWeave's launcher, and `--prepare --game <path>` validates and prepares the dump for RecompLauncher's setup step. A missing, unsupported or incomplete dump is reported with the reason and opens **Game Setup** with the saved game selection kept. Standalone `--game <path>` without RecompLauncher only selects the dump for the launcher session; explicit `--direct` starts without the launcher window using the command-line or saved dump. Automated tests cover the startup path; full gameplay with a real dump remains pending verification on Windows and Linux.

The game runs from the launcher's run folder (`data\play` in a portable install, `%APPDATA%\EmblemWeave\play` in a Windows profile install, `{data}\play` under RecompLauncher, and `$XDG_CONFIG_HOME/EmblemWeave/play` on Linux),
where the launcher writes its `emblemweave.ini`. RomFS mods go in that folder's `mods` folder, one folder per mod holding
`romfs/` (the layout emulators use). Every engine option is described in
`engine/weavecore/runtime/docs/CONFIG.md`.

## Handheld layout and controller navigation

On Linux the saved **Handheld** mode is **Auto** by default: a detected handheld or Steam Gaming Mode uses the
controller-first layout, while a desktop keeps the rail. Choose **On** to use the handheld layout on any Linux desktop
with a gamepad, or **Off** to keep the desktop rail on a handheld. The handheld layout has a simplified Home with large
Play, Build and Device buttons, status cards and quick page tiles, plus a bottom tab bar for Home, Setup, Mods, Graphics,
Perf, Controls, Settings and Handheld; every other page remains in the Handheld page's page grid. Controller input works
without a keyboard or mouse: D-pad or left stick moves focus, the bottom face button confirms, the right face button
goes back and closes dialogs, LB/RB change page and Start/Menu opens the Handheld hub. Face buttons can be swapped on the
Handheld page. Dialogs take focus when opened and return focus to the control that opened them. Touchscreen taps use the
normal pointer path; text fields need Steam's on-screen keyboard or a physical keyboard. See [STEAMDECK.md](STEAMDECK.md)
for detection signals, profile details, the extension JSON format and the Steam/Gamescope workflows.

## ExeFS code patches

Code patches are installed like any other mod, as `mods/<mod name>/exefs/*.ips`,
`*.ips32` or `*.pchtxt`. They are **not** applied to your game dump and they are
not applied by the engine at run time. After **Build the game** has copied and
uncompressed `main` into the launcher's `game/dump/exefs`, the launcher validates
the active patch files, applies them to that copy, and only then starts the
lifter. The built `weavecore.exe` therefore contains the patched code. A change to the
active set makes Play unavailable until the game is built again.

Only `main` is supported. The other ExeFS modules are refused because the build
pipeline does not write them uncompressed. An `.ips`/`.ips32` file must be named
with the 40-hex build ID of `main` (a 32-hex prefix is also accepted); a generic
`main.ips` is refused because it cannot be tied to a build. A `.pchtxt` must
start with `@nsobid-<build id>` and may use `@enabled` / `@disabled`, `@stop`,
comments and `@flag offset_shift`. Full syntax, the conflict rules and the
troubleshooting table are in [docs/PATCHES.md](PATCHES.md).

The game must be rebuilt after installing, editing, enabling, disabling or
removing a patch. The Mods page shows the patch state, the build reason and any
conflict before Play. This support has shipped since 0.1.37; the game version 1.1.1 is not verified.

## Display settings

**Graphics** also carries the display options the game takes from its own files. **Resolution** sets the window and the
picture the game renders (1280×720 to 3840×2160, or *Native display* to keep the game's own console size), **Render
scale** the picture relative to it (0.50× to 2.00×, with the upscaler filling the rest), **Display mode** the window
mode, **Aspect ratio** the shape the game renders, **VSync** the presentation sync, and **Frame-rate limit** the
presentation cap. They are written to `controls.ini` (and the picture size to `[fortunesweave] output` in `emblemweave.ini`) before
each start, so they apply the next time the game opens. **Audio**'s **Master** volume goes to `[audio] volume` in
`controls.ini`, **Buffer** goes to `[audio] out_latency_ms` in `emblemweave.ini` (0 to 200 ms, the margin audout keeps ahead of playback), and the ten-band **Equalizer** goes to `[audio] eq`, `eq_preset`, `eq_preamp` and `eq_bands`. In the game, **F1 > Audio > Audio Enhancements** opens the glass panel and applies the master gain, presets and band sliders live.

**Graphics > GPU** lists the Vulkan 1.3 adapters the loader reports, with their type and video memory, plus
**Automatic**, **Discrete** and **Integrated**. Selecting a device stores its full name in `[gfx] gpu`; the engine
matches that name case-insensitively and logs the adapter it opened. **Automatic** keeps the engine's own rule (the
discrete adapter with the most video memory). If a saved device is no longer installed, the dropdown shows it as not
detected and the engine logs the fallback to its default.

Both pages read the files back. A **What the game will start with** panel lists what the engine will actually do on
the next start (upscaler, output, window and picture size, frame limit, vsync and aspect ratio on **Graphics**; master
volume, output buffer latency and equalizer on **Audio**) and names the settings still waiting for that start, so a value changed after the last run
is never mistaken for one already in force, and a setting the game's own F1 menu changed since is taken back onto
the page, so the two always agree unless you have changed the page yourself and not started the game yet.

## Upscaling

The engine upscales the picture itself, and **Graphics > Upscaling** chooses how: **FSR 1.0** (AMD's spatial upscaler,
any GPU), **NVIDIA Image Scaling** (spatial, any GPU, up to 2× per side), **MAKO (spatial)** (spatial, any GPU and any
scale, a single-pass sharpened-cubic filter), **FSR 4.1.2 / FSR 3.1** (AMD's temporal upscaler through the FidelityFX API;
FSR 4.1.2 on supported Radeon GPUs, FSR 3.1 otherwise), **DLSS**
/ **DLAA** (NVIDIA's temporal upscaler through Streamline) and **XeSS** (Intel's temporal upscaler, on any GPU with
DP4a). The launcher writes the choice, and the folder it found the DLLs in, into the run
folder's `emblemweave.ini` before it starts the game, so it applies at the game's next start.

**Graphics > Sharpening** sets how crisp the final picture is: **Off**, **Low**, **Default** (the engine's own 0.8) or
**High**. It is the engine's `[upscale] sharpness`, it applies live rather than at the next start, and the game's own
F1 menu sees the same value.

AMD's, NVIDIA's and Intel's files cannot be shipped, so those upscalers need you to add them, in the run folder, beside the game, or in an `upscalers` or `upscaler` folder anywhere from the game executable up through the engine checkout:

- **FSR 4.1.2 / FSR 3.1**: `amd_fidelityfx_loader_vk.dll` and `amd_fidelityfx_upscaler_vk.dll` from the FidelityFX SDK
  (v2.4.0, Vulkan), in the play folder's `upscalers\fsr` (an `fsr3` folder is read as well). The SDK 2.4 provider
  exposes FSR 4.1.2 on supported Radeon GPUs and FSR 3.1 on older ones; the Graphics page has a mode for each. FSR 3
  frame generation needs the v1.1.4 `amd_fidelityfx_vk.dll` there too, so the loader pair alone cannot make frames.
- **DLSS / DLAA**: `sl.interposer.dll`, `sl.common.dll`, `sl.dlss.dll` and `nvngx_dlss.dll` from NVIDIA's
  [Streamline SDK](https://github.com/NVIDIAGameWorks/Streamline) release `bin/x64`, in
  the play folder's `upscalers\streamline`. DLSS Frame Generation adds `sl.dlss_g.dll`, `sl.reflex.dll`,
  `sl.pcl.dll`, `nvngx_dlssg.dll` and `NvLowLatencyVk.dll` to the same folder, and wants an RTX 40 class GPU and
  Windows' hardware-accelerated GPU scheduling.
- **XeSS**: `libxess.dll` from Intel's XeSS SDK, in   the play folder's `upscalers\xess`, with the Visual C++
  2015-2022 runtime installed.

**Graphics > Upscaler files** shows one row per upscaler: the folder its files were found in, or the exact files that are
missing. **Download** fetches that vendor's official files over HTTPS, checks the pinned SHA-256 of every file and
installs them into the play folder. **Open the upscalers folder** creates those three folders and opens them; **Look for
the files** searches the launcher's folder, the engine folder, Downloads and the Desktop one folder deep, copies what it
finds into the run folder and says what is still missing, so a ZIP that landed in Downloads does not have to be arranged
by hand. For scripts, `EmblemWeave.exe --install-upscalers fsr` (also `dlss`, `dlss-fg` or `xess`) runs the same
download, verification and install without opening the window. The game's
own F1 menu, Graphics tab, reports the same under `Files found`; at startup the runtime also walks the folders above
`weavecore.exe`, so a folder left in `engine/weavecore/upscaler` works without moving it (#26). **FSR 4.1.2** is now
integrated through that native Vulkan FidelityFX provider; it was verified on the RX 7900 XT with Adrenalin 26.10.1,
and FSR 3.1 is the automatic fallback when the driver does not expose 4.x. The separate DX12 FSR 4 shader-override
builds, INT8 model swaps and **OptiScaler** still cannot drive this renderer: they hook DirectX or replace a DX12 DLL,
while this engine calls its own FidelityFX, Streamline and XeSS interfaces over Vulkan. [GRAPHICS.md](GRAPHICS.md)
records that boundary.

The optional FFmpeg movie runtime works differently: the release includes `avcodec-62.dll`, `avutil-60.dll` and
`swresample-6.dll` in `upscalers\ffmpeg` beside the launcher, and the Graphics page's **Hardware video decode (D3D11VA,
optional)** card reports whether the selected GPU advertises AV1 decode. **Use D3D11VA for this system** writes
`media.movie_decoder = ffmpeg` and `media.movie_hwaccel = 1`; turning it off restores dav1d and `0`. If the folder is
missing or damaged, the card's download button fetches the exact pinned FFmpeg 8.1 build and checks every SHA-256 before
installing it. The files are loaded at run time; `upscalers\ffmpeg\README.md` records the build, hashes, license and source
links. You can replace them with another matching FFmpeg 8.x shared build.

For **AMD Fluid Motion Frames 2.1**, add `weavecore.exe` to AMD Software: Adrenalin Edition (Gaming > Add) and enable AFMF
in the driver. AFMF works with Vulkan on RX 7000 series in borderless fullscreen, needs Adrenalin 25.3.1 or newer, and
requires VSync off in both the game and the driver. The launcher cannot toggle a driver-side feature, but the Graphics
page's note repeats the setup. FSR 4.1.2, FSR 3.1, DLSS / DLAA and XeSS are the temporal upscalers the engine runs
itself.
