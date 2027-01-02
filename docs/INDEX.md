# Documentation index

Every document in this folder, alphabetical. For task-first player guides, start with [GUIDES.md](GUIDES.md). Current release is 0.1.47; 0.1.48 is in development. Tested game version is Fortune's Weave 1.1.0; update 1.2.0 compatibility is not yet confirmed.

| Document | Description |
| --- | --- |
| [ANDROID.md](ANDROID.md) | Android build and device workflow; in development, not a supported release target. |
| [ANDROID_FEASIBILITY.md](ANDROID_FEASIBILITY.md) | Historical Android feasibility audit and port plan. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | How the launcher, engine, and recompilation pipeline fit together. |
| [BRANDING.md](BRANDING.md) | Logo, icon, and catalog art assets and how they are generated. |
| [BUILDING.md](BUILDING.md) | Building and testing the launcher and engine, and the repository layout. |
| [BUILD_CONCURRENCY.md](BUILD_CONCURRENCY.md) | How parallel build jobs are scheduled and bounded. |
| [BUILD_PROTOCOL.md](BUILD_PROTOCOL.md) | The structured build protocol between launcher and build tools. |
| [BUILD_VERSIONING.md](BUILD_VERSIONING.md) | Build directory versioning and rollback. |
| [CAPABILITIES.md](CAPABILITIES.md) | Capabilities of the separate Rust research recompiler, not the shipping engine path. |
| [CHEATS.md](CHEATS.md) | Player-facing cheat list: what each cheat does and where it lives. |
| [CHEAT_SYSTEM.md](CHEAT_SYSTEM.md) | How cheats are implemented: unit identification, enforcement, and limits. |
| [CINEMATIC_PLAYBACK.md](CINEMATIC_PLAYBACK.md) | How movie playback works and where its limits are. |
| [DEPENDENCY_ADVISORIES.md](DEPENDENCY_ADVISORIES.md) | Known dependency advisories and how each was handled. |
| [DEPENDENCY_LICENSE_AUDIT.md](DEPENDENCY_LICENSE_AUDIT.md) | Dependency inventory and license review. |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Historical development snapshot and measured milestones. |
| [DMCA.md](DMCA.md) | Copyright notices, host DMCA process, and takedown policy. |
| [ENGINE.md](ENGINE.md) | Engine research log and the supporting Rust crates. |
| [F1_MENU_GUIDE.md](F1_MENU_GUIDE.md) | The engine in-game settings overlay, tab by tab, and how it differs from F10. |
| [FEASIBILITY.md](FEASIBILITY.md) | Historical technical feasibility record for the recompilation. |
| [FEATURES.md](FEATURES.md) | Feature Center: the hardware-aware component catalog and installers. |
| [GAMEBANANA_MENU.md](GAMEBANANA_MENU.md) | The opt-in GameBanana main-menu entry. |
| [GAMEPLAY_TESTING.md](GAMEPLAY_TESTING.md) | The repeatable gameplay regression checklist. |
| [GRAPHICS.md](GRAPHICS.md) | Graphics, upscaling, frame generation, and post-processing. |
| [GUIDES.md](GUIDES.md) | Task-first guide hub for players. |
| [INSTALL.md](INSTALL.md) | Download, install, choose your dump, build once, play. |
| [LAUNCHER_GUIDE.md](LAUNCHER_GUIDE.md) | Step-by-step first run, build, Play, saves, mods, and updates. |
| [LEGAL.md](LEGAL.md) | Legal and distribution position; no affiliation with Nintendo or Intelligent Systems. |
| [LIFT_CACHING.md](LIFT_CACHING.md) | How the lift cache is keyed and invalidated. |
| [LINUX.md](LINUX.md) | Native Linux installation, compatibility, and known limitations. |
| [LINUX_ARCHITECTURE.md](LINUX_ARCHITECTURE.md) | The native Linux execution path and how it differs from Windows. |
| [LINUX_BUILD.md](LINUX_BUILD.md) | Developer build commands for the native Linux launcher and engine. |
| [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md) | Map of the native Linux build pipeline. |
| [LINUX_DEPENDENCIES.md](LINUX_DEPENDENCIES.md) | Linux AppImage dependencies and installation for players. |
| [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) | Native Linux compatibility and validation status. |
| [MINGW_FEASIBILITY.md](MINGW_FEASIBILITY.md) | Historical record on removing Visual Studio and the Windows SDK. |
| [MOD_COMPATIBILITY.md](MOD_COMPATIBILITY.md) | Which third-party mods work, and the evidence for each. |
| [MOD_FORMATS.md](MOD_FORMATS.md) | How EmblemWeave recognises a mod from its contents. |
| [MOD_INFO_CARDS.md](MOD_INFO_CARDS.md) | GameBanana hover cards and the local metadata cache. |
| [MOD_INSTALL.md](MOD_INSTALL.md) | Installing mods from archives, folders, and GameBanana. |
| [NATIVE_PLUGIN_ABI.md](NATIVE_PLUGIN_ABI.md) | The code-mod C ABI shared by Windows and Linux. |
| [OVERVIEW.md](OVERVIEW.md) | What EmblemWeave does, the engine underneath, and the feature list. |
| [PACKAGE.md](PACKAGE.md) | What the release zip contains and how it is built. |
| [PATCHES.md](PATCHES.md) | ExeFS code patches and when a rebuild is required. |
| [PERFORMANCE.md](PERFORMANCE.md) | Measured performance, the hardware matrix, and what was not measured. |
| [PLATFORMS.md](PLATFORMS.md) | Platform support across Windows, Linux, Proton, and Android. |
| [PORTABLE_INSTALLATION.md](PORTABLE_INSTALLATION.md) | Folder layout, storage modes, and what to keep across updates. |
| [PRIVACY.md](PRIVACY.md) | What stays on your PC and what a report bundle contains. |
| [PROTON_VALIDATION.md](PROTON_VALIDATION.md) | Validating Play through Proton on a real Steam desktop. |
| [QA_REGRESSION_SUITE.md](QA_REGRESSION_SUITE.md) | Real-gameplay regression tests and how to run them. |
| [REQUIREMENTS.md](REQUIREMENTS.md) | Hardware, Windows and Linux requirements, and build tools. |
| [REWEAVER.md](REWEAVER.md) | ReWeaver integration for game text and asset editing. |
| [ROADMAP.md](ROADMAP.md) | What is planned next, in priority order. |
| [SAVE_EDITOR.md](SAVE_EDITOR.md) | Editable save fields, validation, restore, and known limits. |
| [SAVE_FORMAT.md](SAVE_FORMAT.md) | Which save fields are verified, and which are not. |
| [SAVE_RECOVERY_GUIDE.md](SAVE_RECOVERY_GUIDE.md) | Recovering a save the game does not read. |
| [SAVE_STATES.md](SAVE_STATES.md) | Save State Manager groundwork, slot storage, and current limits. |
| [SCREENSHOTS.md](SCREENSHOTS.md) | Launcher screenshots and which captures predate later UI additions. |
| [SECURITY.md](SECURITY.md) | What the launcher runs and reaches, and how to report a problem. |
| [STATUS.md](STATUS.md) | Current status: what was measured, what works, and what is next. |
| [STEAMDECK.md](STEAMDECK.md) | Steam Deck, SteamOS, and Linux handheld support. |
| [TERMS.md](TERMS.md) | Disclaimer, acceptable use, and contributions. |
| [THIRD_PARTY.md](THIRD_PARTY.md) | Code adapted from other projects and their licenses. |
| [TOOLCHAIN_MANAGEMENT.md](TOOLCHAIN_MANAGEMENT.md) | How build tools are discovered, provisioned, and verified. |
| [TRINITY.md](TRINITY.md) | Trinity Core, the shared code-mod plugin layer. |
| [TROUBLESHOOTING.md](TROUBLESHOOTING.md) | When the build or the game stops, and how to report it. |
| [UNBURGER.md](UNBURGER.md) | The UNBURGER English retranslation and its support status. |
| [UPGRADE_AND_RECOVERY.md](UPGRADE_AND_RECOVERY.md) | In-place updates and recovery from a mixed install. |
| [UPSTREAM.md](UPSTREAM.md) | Where the engine comes from and what was kept from it. |
| [USAGE.md](USAGE.md) | The full page-by-page launcher reference. |
| [INDEX.md](INDEX.md) | This index. |

## Subfolders

| Folder | Contents |
| --- | --- |
| [changelog/](changelog/README.md) | Release notes, newest first. |
| [evidence/](evidence/) | Validation evidence for specific releases. |
| [release/](release/) | Historical per-release index pages. |
| [branding/](branding/) | Branding asset sources and notes. |
| [screenshots/](screenshots/) | Launcher screenshots used by the docs. |
