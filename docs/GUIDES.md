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

**EmblemWeave 0.1.48 is in development** as the next planned full release, targeting Windows x86-64 and the Linux x86-64 AppImage. The historical Linux x86-64 [0.1.48-beta.1 prerelease](changelog/0.1.48-beta.1.md) introduced the AppImage path, and 0.1.48-beta.2 was a later development build; neither is the current planned release target. **0.1.47 is the current stable public download**, for Windows and native Linux. Release verification for 0.1.48 is not complete. The [0.1.47 notes](changelog/0.1.47.md) cover RecompLauncher build output and caches under `{data}`, the hook-site marker fix that ends the repeated rebuild prompt a code mod could get after a build it had already had (Bust Slider, GameBanana 743476), the notice that now names Rebuild, `nxp.host`, and a defined order for two mods at one hook site. The [0.1.43 notes](changelog/0.1.43.md) and the [0.1.45 notes](changelog/0.1.45.md) cover the preceding ASTC and release-gate work. The guides do not claim that an open issue is fixed unless the evidence says so.
