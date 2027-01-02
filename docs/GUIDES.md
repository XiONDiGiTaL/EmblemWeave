# EmblemWeave guides

These are the task-first guides. The [Using EmblemWeave](USAGE.md) page remains the full page-by-page reference; the guides here answer “how do I do this?” without making you read the whole reference first.

| Guide | Use it for |
| --- | --- |
| [Launcher guide](LAUNCHER_GUIDE.md) | First run, build, Play, saves, mods, cheats, graphics/audio, diagnostics and updates. |
| [Feature Center](FEATURES.md) | The hardware-aware component catalog: compatibility rules, statuses, installers and the `--components` command line. |
| [F1 menu guide](F1_MENU_GUIDE.md) | The engine's in-game settings overlay, tab by tab, and how it differs from EmblemWeave's F10 menu. |
| [Install and play](INSTALL.md) | Download, portable storage, game-data formats and the build tools. |
| [Using EmblemWeave](USAGE.md) | The rail, every page, the slot editor, display settings and upscaling. |
| [Save recovery](SAVE_RECOVERY_GUIDE.md) | A save folder that is present but not read, profiles and stamped slots. |
| [Save editor](SAVE_EDITOR.md) | Editable fields, validation, `.orig` restore and known limits. |
| [Save states](SAVE_STATES.md) | The F6 Save State Manager, slot storage and what capture and restore can do today. |
| [Mod installation](MOD_INSTALL.md) | Install RomFS mods from archives, folders and GameBanana, and switch them on or off. |
| [Mod compatibility](MOD_COMPATIBILITY.md) | Which mod kinds and formats work on Windows and native Linux. |
| [Code patches](PATCHES.md) | ExeFS `.ips`, `.ips32` and `.pchtxt` patches and when a rebuild is required. |
| [Reweave](REWEAVER.md) | Reweaving game text and assets into a new RomFS. |
| [Handheld and Steam Deck](STEAMDECK.md) | The controller-first handheld layout, Steam shortcut and Gamescope advice. |
| [Portable installation](PORTABLE_INSTALLATION.md) | Folder layout, storage modes and what to keep across updates. |
| [Upgrade and recovery](UPGRADE_AND_RECOVERY.md) | In-place updates, kept launcher versions and recovery from a mixed install. |
| [Troubleshooting](TROUBLESHOOTING.md) | When the build, the game or a setting stops working. |
| [0.1.47 release notes](changelog/0.1.47.md) | What changed in 0.1.47 and which limitations remain open. |
| [0.1.48-beta.2 development notes](changelog/0.1.48-beta.2.md) | Historical Linux x86-64 development build notes. Not the planned release target. |
| [0.1.48-beta.1 release notes](changelog/0.1.48-beta.1.md) | Historical Linux x86-64 prerelease notes for the build that introduced the AppImage. Not a stable release. |

## Two in-game menus

EmblemWeave has two overlays, and they do different jobs:

- **F1** opens the **engine's settings overlay**. It is the fefw-recomp runtime's own menu: Overview, Graphics, Performance, Upscaling, Pacing, Audio, Mods, Cheats, Advanced (Controls and Game), Diagnostics and System. Settings can apply live or at the next start, depending on the setting.
- **F6** opens the Save State Manager; **F10**, or **Back + RB** on a controller, opens **EmblemWeave's in-game menu**. It pauses the game and offers a screenshot, restart at the title screen, stop and return to the launcher, quick cheats, cheat codes and tables, display settings, the controls in use and the Save states tab.

The launcher and the F1 menu share the same `fefw.ini` and `controls.ini` keys. Change a setting in either place and the other reads it back where the engine supports it; see the [F1 menu guide](F1_MENU_GUIDE.md#how-f1-and-the-launcher-share-settings).

## Release material for 0.1.47

**EmblemWeave 0.1.48 is in development** as the next planned full release, targeting Windows x86-64 and the Linux x86-64 AppImage. The historical Linux x86-64 [0.1.48-beta.1 prerelease](changelog/0.1.48-beta.1.md) introduced the AppImage path, and 0.1.48-beta.2 was a later development build; neither is the current planned release target. **0.1.47 is the current stable public download**, for Windows and native Linux. Release verification for 0.1.48 is not complete. The [0.1.47 notes](changelog/0.1.47.md) cover RecompLauncher build output and caches under `{data}`, the hook-site marker fix that ends the repeated rebuild prompt a code mod could get after a build it had already had (Bust Slider, GameBanana 743476), the notice that now names Rebuild, `nxp.host`, and a defined order for two mods at one hook site. The guides do not claim that an open issue is fixed unless the evidence says so.

## More guides and references

| Guide | Use it for |
| --- | --- |
| [Cheats](CHEATS.md) | What each cheat does, where it lives, and what it needs to run. |
| [Cheat system](CHEAT_SYSTEM.md) | How cheats are implemented: unit identification, enforcement, and limits. |
| [Mod formats](MOD_FORMATS.md) | How EmblemWeave recognises a mod from its contents, wherever it came from. |
| [Save format](SAVE_FORMAT.md) | Which save fields are verified, and which are not. |
| [Cinematic playback](CINEMATIC_PLAYBACK.md) | How movie playback works and where its limits are. |
| [Linux port status](LINUX_PORT_STATUS.md) | Native Linux compatibility and validation status. |
| [Upstream](UPSTREAM.md) | Where the engine comes from and what was kept from it. |
| [Branding](BRANDING.md) | Logo, icon, and catalog art assets and how they are generated. |
| [Dependency advisories](DEPENDENCY_ADVISORIES.md) | Known dependency advisories and how each was handled. |
| [Documentation index](INDEX.md) | Every document in this folder, alphabetical, with a one-line description. |

## Contributor and internal references

These pages are working references for development, testing, and release
engineering. They are kept current with the tree but are not player guides.

| Document | Covers |
| --- | --- |
| [Build concurrency](BUILD_CONCURRENCY.md) | How parallel build jobs are scheduled and bounded. |
| [Build protocol](BUILD_PROTOCOL.md) | The structured build protocol between launcher and build tools. |
| [Build versioning](BUILD_VERSIONING.md) | Build directory versioning and rollback. |
| [Dependency and licensing audit](DEPENDENCY_LICENSE_AUDIT.md) | Dependency inventory and license review. |
| [Gameplay testing](GAMEPLAY_TESTING.md) | The repeatable gameplay regression checklist. |
| [Lift caching](LIFT_CACHING.md) | How the lift cache is keyed and invalidated. |
| [Linux architecture](LINUX_ARCHITECTURE.md) | The native Linux execution path and how it differs from Windows. |
| [Linux build](LINUX_BUILD.md) | Developer build commands for the native Linux launcher and engine. |
| [Linux build pipeline](LINUX_BUILD_PIPELINE.md) | Map of the native Linux build pipeline. |
| [Native plugin ABI](NATIVE_PLUGIN_ABI.md) | The code-mod C ABI shared by Windows and Linux. |
| [Package contents](PACKAGE.md) | What the release zip contains and how it is built. |
| [QA regression suite](QA_REGRESSION_SUITE.md) | Real-gameplay regression tests and how to run them. |
| [Toolchain management](TOOLCHAIN_MANAGEMENT.md) | How build tools are discovered, provisioned, and verified. |
| [UNBURGER](UNBURGER.md) | The UNBURGER English retranslation and its support status. |
| [Android feasibility](ANDROID_FEASIBILITY.md) | Historical Android feasibility audit and port plan. |
| [Feasibility](FEASIBILITY.md) | Historical technical feasibility record for the recompilation. |
| [MinGW feasibility](MINGW_FEASIBILITY.md) | Historical record on removing Visual Studio and the Windows SDK. |
