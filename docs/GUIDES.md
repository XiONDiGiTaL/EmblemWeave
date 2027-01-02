# 📚 EmblemWeave guides

Start with the task you want to do. This hub groups every top-level document by audience and job; [INDEX.md](INDEX.md) is the alphabetical lookup for the same set.

| | |
| --- | --- |
| ✅ **Current release** | 0.1.47 for Windows and native Linux. |
| 🚧 **In development** | 0.1.48, targeting Windows x86-64 and the Linux x86-64 AppImage. Release verification is not complete. |
| 🎲 **Game version** | Tested with Fortune's Weave 1.1.0. Compatibility with update 1.2.0 and Wave 2 is not yet confirmed. |
| 📝 **Release notes** | [0.1.47](changelog/0.1.47.md) · [0.1.48-beta.1](changelog/0.1.48-beta.1.md) · [0.1.48-beta.2](changelog/0.1.48-beta.2.md) · [Full changelog](changelog/README.md) |

## 🧭 Choose a path

| I want to... | Start with |
| --- | --- |
| Install and play | [Install and play](INSTALL.md), then the [Launcher guide](LAUNCHER_GUIDE.md). |
| Fix a build or launch problem | [Troubleshooting](TROUBLESHOOTING.md). |
| Use mods or cheats | [Mod installation](MOD_INSTALL.md) or [Cheats](CHEATS.md). |
| Recover or edit a save | [Save recovery](SAVE_RECOVERY_GUIDE.md) or the [Save editor](SAVE_EDITOR.md). |
| Play on Linux or Steam Deck | [Linux](LINUX.md) or [Handheld and Steam Deck](STEAMDECK.md). |
| Build from source or contribute | [Building from source](BUILDING.md) and [Architecture](ARCHITECTURE.md). |
| Check what is current or planned | [Status](STATUS.md) and the [Roadmap](ROADMAP.md). |
| Find a document by name | [Documentation index](INDEX.md). |

## 🚀 Start here

New players and first setup.

| Document | Use it for |
| --- | --- |
| [Overview](OVERVIEW.md) | What EmblemWeave does, the engine underneath, and the feature list. |
| [Naming standard](NAMING.md) | EmblemWeave and WeaveCore identity, compatibility exceptions and the naming check. |
| [Guides hub](GUIDES.md) | Task-first guide hub for players. |
| [Documentation index](INDEX.md) | Every document in this folder, alphabetical, with a one-line description. |
| [Install](INSTALL.md) | Download, portable storage, game-data formats and the build tools. |
| [Requirements](REQUIREMENTS.md) | Hardware, Windows and Linux requirements, and build tools. |
| [Launcher guide](LAUNCHER_GUIDE.md) | First run, build, Play, saves, mods, cheats, graphics/audio, diagnostics and updates. |
| [Usage](USAGE.md) | The rail, every page, the slot editor, display settings and upscaling. |
| [Portable installation](PORTABLE_INSTALLATION.md) | Folder layout, storage modes and what to keep across updates. |
| [Upgrade and recovery](UPGRADE_AND_RECOVERY.md) | In-place updates, kept launcher versions and recovery from a mixed install. |
| [Troubleshooting](TROUBLESHOOTING.md) | When the build, the game or a setting stops working. |

## 🎮 Play and features

Launcher pages, in-game menus, graphics, and playback.

| Document | Use it for |
| --- | --- |
| [F1 menu guide](F1_MENU_GUIDE.md) | The engine's in-game settings overlay, tab by tab, and how it differs from EmblemWeave's F10 menu. |
| [Features](FEATURES.md) | The hardware-aware component catalog: compatibility rules, statuses, installers and the `--components` command line. |
| [Graphics](GRAPHICS.md) | Graphics, upscaling, frame generation, and post-processing. |
| [Performance](PERFORMANCE.md) | Measured performance, the hardware matrix, and what was not measured. |
| [Performance baseline](PERFORMANCE_BASELINE.md) | The dated pre-change Windows and Linux benchmark baseline and its evidence. |
| [Cinematic playback](CINEMATIC_PLAYBACK.md) | How movie playback works and where its limits are. |
| [Screenshots](SCREENSHOTS.md) | Launcher screenshots and which captures predate later UI additions. |

## 💾 Saves

Save profiles, recovery, editing, states, and format reference.

| Document | Use it for |
| --- | --- |
| [Save recovery](SAVE_RECOVERY_GUIDE.md) | A save folder that is present but not read, profiles and stamped slots. |
| [Save editor](SAVE_EDITOR.md) | Editable fields, validation, `.orig` restore and known limits. |
| [Save states](SAVE_STATES.md) | The F6 Save State Manager, slot storage and what capture and restore can do today. |
| [Save format](SAVE_FORMAT.md) | Which save fields are verified, and which are not. |

## 🧩 Mods, patches, and cheats

Installing and understanding mods, code patches, Trinity, and cheats.

| Document | Use it for |
| --- | --- |
| [Mod installation](MOD_INSTALL.md) | Install RomFS mods from archives, folders and GameBanana, and switch them on or off. |
| [Mod compatibility](MOD_COMPATIBILITY.md) | Which mod kinds and formats work on Windows and native Linux. |
| [Mod formats](MOD_FORMATS.md) | How EmblemWeave recognises a mod from its contents, wherever it came from. |
| [Mod information cards](MOD_INFO_CARDS.md) | GameBanana hover cards and the local metadata cache. |
| [Patches](PATCHES.md) | ExeFS `.ips`, `.ips32` and `.pchtxt` patches and when a rebuild is required. |
| [ReWeaver](REWEAVER.md) | Reweaving game text and assets into a new RomFS. |
| [GameBanana main-menu entry](GAMEBANANA_MENU.md) | The opt-in GameBanana main-menu entry. |
| [Trinity](TRINITY.md) | Trinity Core, the shared code-mod plugin layer. |
| [Cheats](CHEATS.md) | What each cheat does, where it lives, and what it needs to run. |
| [Cheat system](CHEAT_SYSTEM.md) | How cheats are implemented: unit identification, enforcement, and limits. |
| [UNBURGER](UNBURGER.md) | The UNBURGER English retranslation and its support status. |

## 🐧 Platforms

Windows, native Linux, Steam Deck, Proton, and Android status.

| Document | Use it for |
| --- | --- |
| [Platforms](PLATFORMS.md) | Platform support across Windows, Linux, Proton, and Android. |
| [Linux](LINUX.md) | Native Linux installation, compatibility, and known limitations. |
| [Linux dependencies](LINUX_DEPENDENCIES.md) | Linux AppImage dependencies and installation for players. |
| [Linux port status](LINUX_PORT_STATUS.md) | Native Linux compatibility and validation status. |
| [Handheld and Steam Deck](STEAMDECK.md) | The controller-first handheld layout, Steam shortcut and Gamescope advice. |
| [Proton validation](PROTON_VALIDATION.md) | Validating Play through Proton on a real Steam desktop. |
| [Android (in development)](ANDROID.md) | Android build and device workflow; in development, not a supported release target. |

## 📊 Status, roadmap, and history

Current state first, then plans and dated records.

| Document | Use it for |
| --- | --- |
| [Status](STATUS.md) | Current status: what was measured, what works, and what is next. |
| [Roadmap](ROADMAP.md) | What is planned next, in priority order. |
| [Development snapshot (historical)](DEVELOPMENT.md) | Historical development snapshot and measured milestones. |
| [Feasibility (historical)](FEASIBILITY.md) | Historical technical feasibility record for the recompilation. |
| [Android feasibility (historical)](ANDROID_FEASIBILITY.md) | Historical Android feasibility audit and port plan. |
| [MinGW feasibility (historical)](MINGW_FEASIBILITY.md) | Historical record on removing Visual Studio and the Windows SDK. |

## 🛠️ Build and development

Source builds, architecture, testing, packaging, and internal references.

| Document | Use it for |
| --- | --- |
| [Building](BUILDING.md) | Building and testing the launcher and engine, and the repository layout. |
| [Architecture](ARCHITECTURE.md) | How the launcher, engine, and recompilation pipeline fit together. |
| [Engine](ENGINE.md) | Engine research log and the supporting Rust crates. |
| [Capabilities](CAPABILITIES.md) | Capabilities of the separate Rust research recompiler, not the shipping engine path. |
| [Build concurrency](BUILD_CONCURRENCY.md) | How parallel build jobs are scheduled and bounded. |
| [Build protocol](BUILD_PROTOCOL.md) | The structured build protocol between launcher and build tools. |
| [Build versioning](BUILD_VERSIONING.md) | Build directory versioning and rollback. |
| [Lift caching](LIFT_CACHING.md) | How the lift cache is keyed and invalidated. |
| [Toolchain management](TOOLCHAIN_MANAGEMENT.md) | How build tools are discovered, provisioned, and verified. |
| [Package](PACKAGE.md) | What the release zip contains and how it is built. |
| [Migration](MIGRATION.md) | The WeaveCore migration inventory, staged cleanup and recovery behaviour. |
| [Gameplay testing](GAMEPLAY_TESTING.md) | The repeatable gameplay regression checklist. |
| [QA regression suite](QA_REGRESSION_SUITE.md) | Real-gameplay regression tests and how to run them. |

## 🐧 Linux development

Native Linux architecture, build pipeline, and code-mod ABI.

| Document | Use it for |
| --- | --- |
| [Linux architecture](LINUX_ARCHITECTURE.md) | The native Linux execution path and how it differs from Windows. |
| [Linux build](LINUX_BUILD.md) | Developer build commands for the native Linux launcher and engine. |
| [Linux build pipeline](LINUX_BUILD_PIPELINE.md) | Map of the native Linux build pipeline. |
| [Native plugin ABI](NATIVE_PLUGIN_ABI.md) | The code-mod C ABI shared by Windows and Linux. |

## ⚖️ Project, legal, and security

Licensing, privacy, security, upstream history, and project assets.

| Document | Use it for |
| --- | --- |
| [Legal](LEGAL.md) | Legal and distribution position; no affiliation with Nintendo or Intelligent Systems. |
| [Terms](TERMS.md) | Disclaimer, acceptable use, and contributions. |
| [Copyright and takedown](DMCA.md) | Copyright notices, host DMCA process, and takedown policy. |
| [Privacy](PRIVACY.md) | What stays on your PC and what a report bundle contains. |
| [Security](SECURITY.md) | What the launcher runs and reaches, and how to report a problem. |
| [Third-party code](THIRD_PARTY.md) | Code adapted from other projects and their licenses. |
| [Upstream](UPSTREAM.md) | Where the engine comes from and what was kept from it. |
| [Branding](BRANDING.md) | Logo, icon, and catalog art assets and how they are generated. |
| [Dependency advisories](DEPENDENCY_ADVISORIES.md) | Known dependency advisories and how each was handled. |
| [Dependency and licensing audit](DEPENDENCY_LICENSE_AUDIT.md) | Dependency inventory and license review. |

## 🎮 Two in-game menus

| Menu | Job |
| --- | --- |
| **F1** | The engine settings overlay: Overview, Graphics, Performance, Upscaling, Pacing, Audio, Mods, Cheats, Advanced, Diagnostics, and System. |
| **F6** | The Save State Manager. |
| **F10** or **Back + RB** | EmblemWeave's in-game menu: screenshot, restart, stop, quick cheats, display settings, controls, and Save states. |

The launcher and F1 share the same `emblemweave.ini` and `controls.ini` keys where the engine supports them. See [How F1 and the launcher share settings](F1_MENU_GUIDE.md#how-f1-and-the-launcher-share-settings).

## 🗂️ Subfolders

| Folder | Contents |
| --- | --- |
| [changelog/](changelog/README.md) | One release-notes file per version, newest first. |
| [evidence/](evidence/) | Dated validation evidence for specific releases and features. |
| [release/](release/) | Historical per-release index pages. |
| [branding/](branding/) | Branding asset sources. |
| [screenshots/](screenshots/) | Launcher screenshots used by the documentation. |
