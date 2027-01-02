# 🔎 Documentation index

Every top-level document in this folder, alphabetical. For task-first navigation by audience, start with [GUIDES.md](GUIDES.md).

| | |
| --- | --- |
| ✅ **Current release** | 0.1.47 for Windows and native Linux. |
| 🚧 **In development** | 0.1.48, targeting Windows x86-64 and the Linux x86-64 AppImage. |
| 🎲 **Game version** | Tested with Fortune's Weave 1.1.0; update 1.2.0 and Wave 2 compatibility is not yet confirmed. |

## 🗂️ Categories

| Category | Covers |
| --- | --- |
| [🚀 Start here](GUIDES.md#-start-here) | New players and first setup. |
| [🎮 Play and features](GUIDES.md#-play-and-features) | Launcher pages, in-game menus, graphics, and playback. |
| [💾 Saves](GUIDES.md#-saves) | Save profiles, recovery, editing, states, and format reference. |
| [🧩 Mods, patches, and cheats](GUIDES.md#-mods-patches-and-cheats) | Installing and understanding mods, code patches, Trinity, and cheats. |
| [🐧 Platforms](GUIDES.md#-platforms) | Windows, native Linux, Steam Deck, Proton, and Android status. |
| [📊 Status, roadmap, and history](GUIDES.md#-status-roadmap-and-history) | Current state first, then plans and dated records. |
| [🛠️ Build and development](GUIDES.md#-build-and-development) | Source builds, architecture, testing, packaging, and internal references. |
| [🐧 Linux development](GUIDES.md#-linux-development) | Native Linux architecture, build pipeline, and code-mod ABI. |
| [⚖️ Project, legal, and security](GUIDES.md#-project-legal-and-security) | Licensing, privacy, security, upstream history, and project assets. |

## 🔤 Alphabetical index

| Document | Category | Description |
| --- | --- | --- |
| [ANDROID.md](ANDROID.md) | 🐧 Platforms | Android build and device workflow; in development, not a supported release target. |
| [ANDROID_FEASIBILITY.md](ANDROID_FEASIBILITY.md) | 📊 Status, roadmap, and history | Historical Android feasibility audit and port plan. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | 🛠️ Build and development | How the launcher, engine, and recompilation pipeline fit together. |
| [BRANDING.md](BRANDING.md) | ⚖️ Project, legal, and security | Logo, icon, and catalog art assets and how they are generated. |
| [BUILDING.md](BUILDING.md) | 🛠️ Build and development | Building and testing the launcher and engine, and the repository layout. |
| [BUILD_CONCURRENCY.md](BUILD_CONCURRENCY.md) | 🛠️ Build and development | How parallel build jobs are scheduled and bounded. |
| [BUILD_PROTOCOL.md](BUILD_PROTOCOL.md) | 🛠️ Build and development | The structured build protocol between launcher and build tools. |
| [BUILD_VERSIONING.md](BUILD_VERSIONING.md) | 🛠️ Build and development | Build directory versioning and rollback. |
| [CAPABILITIES.md](CAPABILITIES.md) | 🛠️ Build and development | Capabilities of the separate Rust research recompiler, not the shipping engine path. |
| [CHEATS.md](CHEATS.md) | 🧩 Mods, patches, and cheats | Player-facing cheat list: what each cheat does and where it lives. |
| [CHEAT_SYSTEM.md](CHEAT_SYSTEM.md) | 🧩 Mods, patches, and cheats | How cheats are implemented: unit identification, enforcement, and limits. |
| [CINEMATIC_PLAYBACK.md](CINEMATIC_PLAYBACK.md) | 🎮 Play and features | How movie playback works and where its limits are. |
| [DEPENDENCY_ADVISORIES.md](DEPENDENCY_ADVISORIES.md) | ⚖️ Project, legal, and security | Known dependency advisories and how each was handled. |
| [DEPENDENCY_LICENSE_AUDIT.md](DEPENDENCY_LICENSE_AUDIT.md) | ⚖️ Project, legal, and security | Dependency inventory and license review. |
| [DEVELOPMENT.md](DEVELOPMENT.md) | 📊 Status, roadmap, and history | Historical development snapshot and measured milestones. |
| [DMCA.md](DMCA.md) | ⚖️ Project, legal, and security | Copyright notices, host DMCA process, and takedown policy. |
| [ENGINE.md](ENGINE.md) | 🛠️ Build and development | Engine research log and the supporting Rust crates. |
| [F1_MENU_GUIDE.md](F1_MENU_GUIDE.md) | 🎮 Play and features | The engine in-game settings overlay, tab by tab, and how it differs from F10. |
| [FEASIBILITY.md](FEASIBILITY.md) | 📊 Status, roadmap, and history | Historical technical feasibility record for the recompilation. |
| [FEATURES.md](FEATURES.md) | 🎮 Play and features | Feature Center: the hardware-aware component catalog and installers. |
| [GAMEBANANA_MENU.md](GAMEBANANA_MENU.md) | 🧩 Mods, patches, and cheats | The opt-in GameBanana main-menu entry. |
| [GAMEPLAY_TESTING.md](GAMEPLAY_TESTING.md) | 🛠️ Build and development | The repeatable gameplay regression checklist. |
| [GRAPHICS.md](GRAPHICS.md) | 🎮 Play and features | Graphics, upscaling, frame generation, and post-processing. |
| [GUIDES.md](GUIDES.md) | 🚀 Start here | Task-first guide hub for players. |
| [INDEX.md](INDEX.md) | 🚀 Start here | Alphabetical lookup for every top-level document. |
| [INSTALL.md](INSTALL.md) | 🚀 Start here | Download, install, choose your dump, build once, play. |
| [LAUNCHER_GUIDE.md](LAUNCHER_GUIDE.md) | 🚀 Start here | Step-by-step first run, build, Play, saves, mods, and updates. |
| [LEGAL.md](LEGAL.md) | ⚖️ Project, legal, and security | Legal and distribution position; no affiliation with Nintendo or Intelligent Systems. |
| [LIFT_CACHING.md](LIFT_CACHING.md) | 🛠️ Build and development | How the lift cache is keyed and invalidated. |
| [LINUX.md](LINUX.md) | 🐧 Platforms | Native Linux installation, compatibility, and known limitations. |
| [LINUX_ARCHITECTURE.md](LINUX_ARCHITECTURE.md) | 🐧 Linux development | The native Linux execution path and how it differs from Windows. |
| [LINUX_BUILD.md](LINUX_BUILD.md) | 🐧 Linux development | Developer build commands for the native Linux launcher and engine. |
| [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md) | 🐧 Linux development | Map of the native Linux build pipeline. |
| [LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) | 🐧 Platforms | Linux AppImage dependencies and installation for players. |
| [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) | 🐧 Platforms | Native Linux compatibility and validation status. |
| [MIGRATION.md](MIGRATION.md) | 🛠️ Build and development | The WeaveCore migration inventory, staged cleanup and recovery behaviour. |
| [MINGW_FEASIBILITY.md](MINGW_FEASIBILITY.md) | 📊 Status, roadmap, and history | Historical record on removing Visual Studio and the Windows SDK. |
| [MOD_COMPATIBILITY.md](MOD_COMPATIBILITY.md) | 🧩 Mods, patches, and cheats | Which third-party mods work, and the evidence for each. |
| [MOD_FORMATS.md](MOD_FORMATS.md) | 🧩 Mods, patches, and cheats | How EmblemWeave recognises a mod from its contents. |
| [MOD_INFO_CARDS.md](MOD_INFO_CARDS.md) | 🧩 Mods, patches, and cheats | GameBanana hover cards and the local metadata cache. |
| [MOD_INSTALL.md](MOD_INSTALL.md) | 🧩 Mods, patches, and cheats | Installing mods from archives, folders, and GameBanana. |
| [NAMING.md](NAMING.md) | ⚖️ Project, legal, and security | EmblemWeave and WeaveCore naming standard, compatibility exceptions and naming check. |
| [NATIVE_PLUGIN_ABI.md](NATIVE_PLUGIN_ABI.md) | 🐧 Linux development | The code-mod C ABI shared by Windows and Linux. |
| [OVERVIEW.md](OVERVIEW.md) | 🚀 Start here | What EmblemWeave does, the engine underneath, and the feature list. |
| [PACKAGE.md](PACKAGE.md) | 🛠️ Build and development | What the release zip contains and how it is built. |
| [PATCHES.md](PATCHES.md) | 🧩 Mods, patches, and cheats | ExeFS code patches and when a rebuild is required. |
| [PERFORMANCE.md](PERFORMANCE.md) | 🎮 Play and features | Measured performance, the hardware matrix, and what was not measured. |
| [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md) | 🎮 Play and features | The dated pre-change Windows and Linux benchmark baseline and its evidence. |
| [PLATFORMS.md](PLATFORMS.md) | 🐧 Platforms | Platform support across Windows, Linux, Proton, and Android. |
| [PORTABLE_INSTALLATION.md](PORTABLE_INSTALLATION.md) | 🚀 Start here | Folder layout, storage modes, and what to keep across updates. |
| [PRIVACY.md](PRIVACY.md) | ⚖️ Project, legal, and security | What stays on your PC and what a report bundle contains. |
| [PROTON_VALIDATION.md](PROTON_VALIDATION.md) | 🐧 Platforms | Validating Play through Proton on a real Steam desktop. |
| [QA_REGRESSION_SUITE.md](QA_REGRESSION_SUITE.md) | 🛠️ Build and development | Real-gameplay regression tests and how to run them. |
| [REQUIREMENTS.md](REQUIREMENTS.md) | 🚀 Start here | Hardware, Windows and Linux requirements, and build tools. |
| [REWEAVER.md](REWEAVER.md) | 🧩 Mods, patches, and cheats | ReWeaver integration for game text and asset editing. |
| [ROADMAP.md](ROADMAP.md) | 📊 Status, roadmap, and history | What is planned next, in priority order. |
| [SAVE_EDITOR.md](SAVE_EDITOR.md) | 💾 Saves | Editable save fields, validation, restore, and known limits. |
| [SAVE_FORMAT.md](SAVE_FORMAT.md) | 💾 Saves | Which save fields are verified, and which are not. |
| [SAVE_RECOVERY_GUIDE.md](SAVE_RECOVERY_GUIDE.md) | 💾 Saves | Recovering a save the game does not read. |
| [SAVE_STATES.md](SAVE_STATES.md) | 💾 Saves | Save State Manager groundwork, slot storage, and current limits. |
| [SCREENSHOTS.md](SCREENSHOTS.md) | 🎮 Play and features | Launcher screenshots and which captures predate later UI additions. |
| [SECURITY.md](SECURITY.md) | ⚖️ Project, legal, and security | What the launcher runs and reaches, and how to report a problem. |
| [STATUS.md](STATUS.md) | 📊 Status, roadmap, and history | Current status: what was measured, what works, and what is next. |
| [STEAMDECK.md](STEAMDECK.md) | 🐧 Platforms | Steam Deck, SteamOS, and Linux handheld support. |
| [TERMS.md](TERMS.md) | ⚖️ Project, legal, and security | Disclaimer, acceptable use, and contributions. |
| [THIRD_PARTY.md](THIRD_PARTY.md) | ⚖️ Project, legal, and security | Code adapted from other projects and their licenses. |
| [TOOLCHAIN_MANAGEMENT.md](TOOLCHAIN_MANAGEMENT.md) | 🛠️ Build and development | How build tools are discovered, provisioned, and verified. |
| [TRINITY.md](TRINITY.md) | 🧩 Mods, patches, and cheats | Trinity Core, the shared code-mod plugin layer. |
| [TROUBLESHOOTING.md](TROUBLESHOOTING.md) | 🚀 Start here | When the build or the game stops, and how to report it. |
| [UNBURGER.md](UNBURGER.md) | 🧩 Mods, patches, and cheats | The UNBURGER English retranslation and its support status. |
| [UPGRADE_AND_RECOVERY.md](UPGRADE_AND_RECOVERY.md) | 🚀 Start here | In-place updates and recovery from a mixed install. |
| [UPSTREAM.md](UPSTREAM.md) | ⚖️ Project, legal, and security | Where the engine comes from and what was kept from it. |
| [USAGE.md](USAGE.md) | 🚀 Start here | The full page-by-page launcher reference. |

## 🗂️ Subfolders

| Folder | Contents |
| --- | --- |
| [changelog/](changelog/README.md) | Release notes, newest first. Historical prerelease entries do not describe the current release target. |
| [evidence/](evidence/) | Dated validation evidence for specific releases and features. |
| [release/](release/) | Historical per-release index pages. |
| [branding/](branding/) | Branding asset sources. |
| [screenshots/](screenshots/) | Launcher screenshots used by the documentation. |
