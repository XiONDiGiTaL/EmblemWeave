<p align="center">
  <img src="assets/branding/logo-xion.png" alt="EmblemWeave" width="560">
</p>

<p align="center">
  <strong>A feature-rich recompilation launcher for <em>Fire Emblem: Fortune's Weave</em>, with integrated mod management and in-game enhancements.</strong><br>
  Recompiled ahead of time, and played natively with no emulator.<br>
  Built by <a href="https://github.com/XiONDiGiTaL">XiØN</a>.
</p>

<p align="center">
  <a href="https://xiondigital.net/EmblemWeave/">Site</a> ·
  <a href="https://github.com/XiONDiGiTaL/EmblemWeave/releases">Releases</a> ·
  <a href="docs/GUIDES.md">Guides</a> ·
  <a href="https://github.com/XiONDiGiTaL/EmblemWeave/wiki">Wiki</a> ·
  <a href="https://gitlab.com/XiONDiGiTaL/emblemweave">GitLab</a> ·
  <a href="https://gitgud.io/xiondigital/EmblemWeave">GitGud</a> ·
  <a href="https://gitflic.ru/project/xiondigital-mirror/emblemweave">GitFlic</a> ·
  <a href="https://sourcecraft.dev/xiondigital/emblemweave">SourceCraft</a> ·
  <a href="https://git.disroot.org/XiONDiGiTaL/EmblemWeave">Disroot</a> ·
  <a href="https://emblemweave.xiondigital.workers.dev">Fallback</a>
</p>

<p align="center">
  <a href="https://recomplauncher.com/game/emblemweave"><picture><source media="(prefers-color-scheme: dark)" srcset="https://recomplauncher.com/assets/press/launcher/badge-light.svg"><img alt="Get it on RecompLauncher" src="https://recomplauncher.com/assets/press/launcher/badge-dark.svg" height="48"></picture></a>
  <a href="https://quiverlauncher.com/apps/fire-emblem-fortune-s-weave-emblemweave"><img alt="Get it on Quiver Launcher" src="https://quiverlauncher.com/badges/available-on-quiver-compact.png" height="48"></a>
</p>

<p align="center">
  <img alt="Release" src="https://img.shields.io/github/v/release/XiONDiGiTaL/EmblemWeave?label=release&color=3F80FF">
  <a href="https://github.com/XiONDiGiTaL/EmblemWeave/releases"><img alt="Total downloads" src="https://img.shields.io/github/downloads/XiONDiGiTaL/EmblemWeave/total?label=downloads&color=3F80FF"></a>
  <img alt="Status: playable" src="https://img.shields.io/badge/status-playable-2EA043">
  <img alt="Platform: Windows x64" src="https://img.shields.io/badge/platform-Windows%20x64-121923">
  <img alt="Platform: Linux x64" src="https://img.shields.io/badge/platform-Linux%20x64-121923">
  <img alt="Language: Rust" src="https://img.shields.io/badge/language-Rust-C9A227">
  <img alt="License: GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-252F3E">
</p>

---

EmblemWeave is a feature-rich recompilation launcher for *Fire Emblem: Fortune's
Weave*, built on the **WeaveCore** engine. It builds the game ahead of time from your own dump and plays it natively
on Windows and Linux with no emulator, and it gathers everything around that into one
application: integrated mod management, save profiles and a save editor,
an in-game menu, and a recompilation pipeline you can watch run.

You supply the game from your own legally obtained copy. EmblemWeave contains no
game code, no assets and no keys, and it only ever reads your files.

**Quick start:** download the [current release](https://github.com/XiONDiGiTaL/EmblemWeave/releases),
unzip it into a folder of its own, run EmblemWeave, choose your dump, build
once, then play. Prefer a managed install? EmblemWeave is also available
through [RecompLauncher](https://recomplauncher.com/game/emblemweave) and
[Quiver Launcher](https://quiverlauncher.com/apps/fire-emblem-fortune-s-weave-emblemweave).
Full steps: [Install and play](docs/INSTALL.md).

<p align="center">
  <img src="docs/screenshots/overview.png" alt="EmblemWeave launcher Overview page" width="860">
</p>

## 📊 Status

| | |
| --- | --- |
| 🚧 **In development** |  |
| EmblemWeave 0.1.48 | Next planned full release. Two official distribution targets: Windows x86-64 and Linux x86-64 through an AppImage. Release verification is not complete. See [Linux dependencies](docs/LINUX_DEPENDENCIES.md) and the [roadmap](docs/ROADMAP.md). |
| 0.1.48 betas | beta.1 introduced Linux AppImage support, beta.2 was a later development build. Neither is a stable release. [beta.1 changelog](docs/changelog/0.1.48-beta.1.md) · [beta.2 changelog](docs/changelog/0.1.48-beta.2.md) |
| ✅ **Current release: 0.1.47** | Windows and native Linux packages together: [`EmblemWeave-v0.1.47-windows-x64.zip`](https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.47/EmblemWeave-v0.1.47-windows-x64.zip) · [`EmblemWeave-v0.1.47-linux-x64.tar.gz`](https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.47/EmblemWeave-v0.1.47-linux-x64.tar.gz) |
| 🎲 **Game version** | Tested with Fortune's Weave 1.1.0. Compatibility with update 1.2.0 and Wave 2 is not yet confirmed; reports from players already on 1.2.0 are welcome in [Issues](https://github.com/XiONDiGiTaL/EmblemWeave/issues). No game files or keys change hands. |
| 🐧 **Native Linux validation** | 2026-12-14: engine built and ran, first frame at 3.5 s, title scene at 19.8 fps, audio up, no engine errors. The [validation page](docs/evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md) says so line by line. Read [docs/LINUX.md](docs/LINUX.md) before using the Linux build. |
| 🎮 **Gameplay records** | Verified earlier on both platforms and not repeated on this revision, so the records stand for the builds that were played: native Linux 2026-12-12 (cutscenes, character creator, tutorial battle, saves), Windows 2026-12-09/10 (battles, cheats). |
| 🧩 **Code mods on Linux** | Windows DLL code mods still cannot load into the native Linux runtime. Packages can carry a Linux `.so` selected automatically, and [Trinity](https://github.com/XiONDiGiTaL/Trinity) ships an inspector plus eight Linux source ports, but live gameplay with a ported code mod has not been verified yet. |
| ⚠️ **Known limitations** | Field limitations from 0.1.42 for [#37](https://github.com/XiONDiGiTaL/EmblemWeave/issues/37), [#41](https://github.com/XiONDiGiTaL/EmblemWeave/issues/41), [#75](https://github.com/XiONDiGiTaL/EmblemWeave/issues/75), [#77](https://github.com/XiONDiGiTaL/EmblemWeave/issues/77), [#78](https://github.com/XiONDiGiTaL/EmblemWeave/issues/78) and [#79](https://github.com/XiONDiGiTaL/EmblemWeave/issues/79) remain documented in the changelog. The [#117](https://github.com/XiONDiGiTaL/EmblemWeave/issues/117) replay chapter-select back-out is still untested. |
| 🤖 **Android** | In development and not a supported release target. Build workflow, APK layout, PC-assisted lifted game build and verification limits: [docs/ANDROID.md](docs/ANDROID.md) and [docs/PLATFORMS.md](docs/PLATFORMS.md#android-in-development). |

## 🗞️ Changelog

| | |
| --- | --- |
| 📝 **Latest entries** | What changed, release by release. Downloads and release channels are in GitHub's Releases panel. |
| [0.1.48-beta.1](docs/changelog/0.1.48-beta.1.md) | Linux AppImage distribution and in-launcher dependency management. |
| [0.1.47](docs/changelog/0.1.47.md) | RecompLauncher `{data}` build output, hook-site rebuild fix, `nxp.host`. |
| [0.1.46](docs/changelog/0.1.46.md) | NASM discovery from the persistent PATH and known install folders. |
| [0.1.45](docs/changelog/0.1.45.md) | ASTC transcoder required in playable builds, release gated on the full engine link. |
| [Full changelog](docs/changelog/README.md) | Every entry, newest first. |

## 📚 Documentation

| | |
| --- | --- |
| 🧭 **Find a document** | [Guides hub](docs/GUIDES.md) groups every document by audience and task. [Documentation index](docs/INDEX.md) is the alphabetical lookup. |
| 🚀 **Start here** |  |
| [Overview](docs/OVERVIEW.md) | What EmblemWeave does, the engine underneath, and the feature list. |
| [Install and play](docs/INSTALL.md) | Download, unzip, choose your dump, build once, play. |
| [System requirements](docs/REQUIREMENTS.md) | Hardware, Windows and Linux requirements, and the build tools the game needs. |
| [Launcher guide](docs/LAUNCHER_GUIDE.md) | Step-by-step first run, build, Play, saves, mods and updates. |
| [Using EmblemWeave](docs/USAGE.md) | The rail of pages and the full page-by-page guide. |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | When the build or the game stops, and how to report it. |
| 🎮 **Play and features** |  |
| [F1 menu guide](docs/F1_MENU_GUIDE.md) | The engine's in-game settings overlay, tab by tab, and how it differs from F10. |
| [Feature Center](docs/FEATURES.md) | The hardware-aware component catalog: compatibility rules, statuses, installers and the `--components` command line. |
| [Graphics](docs/GRAPHICS.md) | Upscalers, frame generation and ReShade. |
| [Performance](docs/PERFORMANCE.md) | Measured performance and the hardware matrix. |
| [Screenshots](docs/SCREENSHOTS.md) | The launcher's pages, with notes on which captures predate later UI additions. |
| 💾 **Saves** |  |
| [Save recovery](docs/SAVE_RECOVERY_GUIDE.md) | An old save the game does not read: use it, keep it as a profile, or recover a stamped slot. |
| [Save editor](docs/SAVE_EDITOR.md) | Editable fields, checksum and native-frame validation, `.orig` restore and known limits. |
| [Save states](docs/SAVE_STATES.md) | The F6 Save State Manager, slot storage and what capture and restore can do today. |
| 🧩 **Mods and cheats** |  |
| [Mod installation](docs/MOD_INSTALL.md) | Install RomFS mods from archives, folders and GameBanana, and switch them on or off. |
| [Mod compatibility](docs/MOD_COMPATIBILITY.md) | Which mod kinds and formats work on Windows and native Linux. |
| [Mod information cards](docs/MOD_INFO_CARDS.md) | GameBanana hover cards, the local metadata cache, Trinity's bundled card and fallbacks. |
| [Cheats](docs/CHEATS.md) | What each cheat does, where it lives, and what it needs to run. |
| [Trinity Core](docs/TRINITY.md) | The managed plugin layer, in-launcher updates, verification and runtime evidence. |
| [GameBanana main-menu entry](docs/GAMEBANANA_MENU.md) | The opt-in main-menu entry, the DLC/eShop text and the browser action. |
| 🐧 **Platforms** |  |
| [Platform support](docs/PLATFORMS.md) | Native Windows, native Linux, Proton and Android, kept as separate execution paths. |
| [Linux](docs/LINUX.md) | Native Linux installation, compatibility, and known limitations. |
| [Linux dependencies](docs/LINUX_DEPENDENCIES.md) | Linux AppImage dependencies and installation for players. |
| [Handheld and Steam Deck](docs/STEAMDECK.md) | The controller-first handheld layout, Steam shortcut and Gamescope advice. |
| [Proton validation](docs/PROTON_VALIDATION.md) | The Steam-desktop test for Play through Proton, and the evidence it collects. |
| [Android (in development)](docs/ANDROID.md) | Build workflow, APK layout and verification limits. Not a supported release target. |
| 📊 **Status and history** |  |
| [Current status](docs/STATUS.md#current-status) | The game is playable, and this page covers what was measured and what is next. |
| [Roadmap](docs/ROADMAP.md) | What is planned next, in priority order. |
| [Changelog](docs/changelog/README.md) | What changed in each release, newest first. |
| [Development snapshot](docs/DEVELOPMENT.md) | Historical playable-build measurements, engine integration and earlier limitations. |
| 🛠️ **Build and reference** |  |
| [Building from source](docs/BUILDING.md) | The launcher, the command-line tools and the engine build. |
| [How the recompilation works](docs/ARCHITECTURE.md#how-the-recompilation-works) | The pipeline, the stages and what each piece owns. |
| [Engine](docs/ENGINE.md) | The engine research log and the supporting Rust crates. |
| [Key capabilities](docs/CAPABILITIES.md) | Technical capabilities of the separate Rust research recompiler and runtime, not the shipping WeaveCore engine path. |
| [Naming standard](docs/NAMING.md) | EmblemWeave and WeaveCore identity, compatibility exceptions and the naming check. |
| ⚖️ **Project and legal** |  |
| [Legal](docs/LEGAL.md) | Not affiliated with Nintendo or Intelligent Systems; no game code, assets or keys. |
| [Terms](docs/TERMS.md) | Disclaimer, acceptable use and contributions. |
| [Copyright and takedown](docs/DMCA.md) | Copyright notices, the host DMCA process and the project's takedown policy. |
| [Privacy](docs/PRIVACY.md) | What stays on your PC and what the report bundle contains. |
| [Security](docs/SECURITY.md) | What the launcher runs and reaches, and how to report a problem. |
| [Third-party code](docs/THIRD_PARTY.md) | Code adapted from other projects and their licenses. |
| [Credits](#-credits) | The people and projects behind EmblemWeave. |

## 📁 Project copies

The canonical repository and releases are on GitHub. The other repositories are source mirrors; the fallback is a static copy of the project site. Releases are published on GitHub.

| Where | What it is |
| --- | --- |
| [GitHub](https://github.com/XiONDiGiTaL/EmblemWeave) | Canonical source, releases and issue tracker. |
| [GitLab](https://gitlab.com/XiONDiGiTaL/emblemweave) | Source mirror. |
| [GitGud](https://gitgud.io/xiondigital/EmblemWeave) | Source mirror. |
| [SourceCraft](https://sourcecraft.dev/xiondigital/emblemweave) | Source mirror. |
| [Disroot](https://git.disroot.org/XiONDiGiTaL/EmblemWeave) | Source mirror. |
| [GitFlic](https://gitflic.ru/project/xiondigital-mirror/emblemweave) | Source mirror. |
| [Project site](https://xiondigital.net/EmblemWeave/) | Project page and release links. |
| [Fallback site](https://emblemweave.xiondigital.workers.dev) | Static copy of the project page outside GitHub. |
| [Releases](https://github.com/XiONDiGiTaL/EmblemWeave/releases) | Windows and Linux x64 downloads, prereleases and release notes. |

## ⚖️ Disclaimer

EmblemWeave contains no game code, no game assets, no firmware and no keys, and downloads none of them. It does not provide decryption keys, circumvention instructions or links to game content. You need your own legally obtained copy of the game, and you are responsible for using it lawfully where you live. It is not affiliated with, endorsed by or supported by Nintendo or Intelligent Systems; the names identify the software it interoperates with. The launcher is GPL-3.0-only; the engine keeps its own GPL-3.0 license and notices, and third-party components keep theirs. See [Legal](docs/LEGAL.md), [Terms](docs/TERMS.md) and [Copyright and takedown](docs/DMCA.md). This documentation is not legal advice.

## 👑 Credits

| | |
| --- | --- |
| 👑 **Creator** |  |
| [XiØN](https://github.com/XiONDiGiTaL) | Creator, Project Lead, Architecture, Design & Direction. |
| 🛠️ **Assists** | People who have directly contributed code, fixes, features, or other development work to EmblemWeave. |
| [ranbinrang-rgb](https://github.com/ranbinrang-rgb) | Code Mods API and loader. |
| [Mi-Kel](https://github.com/Mi-Kel) | Code Mods API V4, F1 Mods interface & various PR additions/fixes. |
| [moistman7](https://github.com/moistman7) | HDR, engine integration, rendering improvements & various PR additions/fixes. |
| [mmkzer0](https://github.com/mmkzer0) | Launcher fixes, build improvements and Vulkan integration. |
| [tchaikov](https://github.com/tchaikov) | Various PR additions/fixes for Linux. |
| 🤝 **Kudos** | Individuals whose work, preservation efforts, or continued development helped make EmblemWeave possible. |
| [Goldoire](https://github.com/Goldoire) | Original creator of fefw-recomp. |
| [Obersteinn](https://github.com/Obersteinn) | Preserved the final original fefw-recomp release and its supporting files. |
| [metrist38](https://github.com/metrist38/fefw-recomp) | [fefw-recomp](https://github.com/metrist38/fefw-recomp), A continuation of the original source with further improvements. [Trinity](https://github.com/XiONDiGiTaL/Trinity) collaborative partner. |
| [xinthefreefallxai](https://github.com/xinthefreefallxai/ObeliskChamber) | [ObeliskChamber](https://github.com/xinthefreefallxai/ObeliskChamber), based on the same original source with further improvements. [Trinity](https://github.com/XiONDiGiTaL/Trinity) collaborative partner. |
| [Xarishark](https://github.com/Xarishark) | [RecompLauncher](https://recomplauncher.com/game/emblemweave) integration. |
| 🧩 **Resources** | Projects, libraries, frameworks and tools that make EmblemWeave possible. |
| [Ryujinx](https://git.ryujinx.app/ryubing/ryujinx) | Shader translation. |
| [egui](https://github.com/emilk/egui) | Launcher interface. |
| [dav1d](https://code.videolan.org/videolan/dav1d) | AV1 video decoding. |
| [libvpx](https://chromium.googlesource.com/webm/libvpx) | Video decoding support. |
| [FFmpeg](https://ffmpeg.org/) | Optional AV1 movie decoding. |
| [Unicorn](https://www.unicorn-engine.org) | Independent CPU emulation for development verification. |
| [roxmltree](https://github.com/RazrFalcon/roxmltree) | XML parsing. |
| [windows-sys](https://github.com/microsoft/windows-rs) | Windows API bindings. |
| [lz4_flex](https://github.com/PSeitz/lz4_flex) / [ruzstd](https://github.com/KillingSpark/zstd-rs) | Decompression. |
| [libm](https://github.com/rust-lang/libm) | Mathematical functions. |
| [zbic](https://github.com/kinnay/zbic) | ZBIC decoding. |
| [RenHDrum](https://github.com/trzz1214/RenHDrum) | HD Rumble by trzz1214 (Three-Dola). |
| [ReShade](https://github.com/crosire/reshade) | Post-processing injector. |
| [MAKO](https://github.com/eugeniosegala/MAKO) | Spatial upscaling algorithm by Eugenio Segala and contributors, adapted as EmblemWeave’s Vulkan compute upscaler. |
| [GameBanana](https://gamebanana.com/mods/games/26274) | Mod discovery and hosting. |


Copyright © 2026-2027 [XiØN](https://github.com/XiONDiGiTaL). EmblemWeave is free software under the GNU General Public License,
version 3 ([LICENSE](LICENSE)). Third-party code
keeps its own license; [docs/THIRD_PARTY.md](docs/THIRD_PARTY.md) lists it.
