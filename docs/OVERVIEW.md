# What EmblemWeave does

EmblemWeave is a launcher first, and the engine underneath it is WeaveCore: the recompiler, build system and runtime
in `engine/weavecore` (GPL-3.0, with its own license and notices in that folder). It plays *Fire Emblem: Fortune's
Weave* natively on Windows and Linux, without an emulator. The engine translates the game's code to C++, compiles it
into `weavecore.exe` on Windows or an ELF `weavecore` executable on Linux, renders with Vulkan, and uses the platform's audio
and movie-decoding backends. EmblemWeave is the application around it: it finds and checks your dump, drives the build,
keeps your saves (including imports from Switch emulators), manages your mods, starts the game and shows what happened
when something fails.

| Stage | What happens |
| --- | --- |
| **Validate** | Your dump is located and checked against the title's module hashes and build ID. |
| **Prepare** | The console's compressed `main` is unpacked, and the RomFS is served from a folder, a plaintext `.nsp` or `.xci`, an `.nx`, or a `.nup`. |
| **Recompile** | WeaveCore's lifter decodes every AArch64 instruction, recovers functions and control flow, and emits C++ for each of the six modules. |
| **Compile and link** | The platform toolchain compiles the emitted code and links it with the runtime, producing the native Windows `weavecore.exe` or Linux `weavecore` ELF for the processor and hook-site list this PC needs. Release player builds compile with the managed Zig compiler against a prebuilt runtime; developer builds use clang-cl on Windows or clang on Linux. |
| **Run** | The runtime maps the modules, starts them the way the console SDK does, serves their system calls natively, and drives NVN on the host GPU. |

The launcher wraps all of this in one application: it shows exactly what is
ready, what is running and where the runtime stops, and it never presents a
feature as working before it is.

## Features

| | |
| --- | --- |
| **Play natively** | Windows users build from their own dump. The published native Linux package already includes its ELF engine; source checkouts can build locally on either platform. Play with sound and cutscenes, windowed or full screen. Performance depends on hardware, driver and settings. |
| **In-game enhancements** | F10 or Back + RB opens EmblemWeave's menu: pause, screenshot, restart, stop and return, display settings and cheats. F1 opens the engine's own settings overlay for graphics, performance, upscaling, pacing, audio, controls and diagnostics; see the [F1 menu guide](F1_MENU_GUIDE.md). |
| **Saves** | Save profiles to switch between, imports saves from Switch emulators, and a save editor: gold, renown, level, experience, max HP, stat gains, classes, weapon masteries, items and spells, plus convoy quantities. Every write is validated with the game's checksums and native zstd decoder, and the untouched original is kept for restore. |
| **Mods** | Install RomFS mods from GameBanana (browse the game's list or paste a link), a .zip, .7z or .rar archive, or a folder, and switch each on or off. Hover an installed mod to see its GameBanana thumbnail, author, description, version and page link; Trinity Core has its own first-party card. Mods are made by their authors and hosted by GameBanana; EmblemWeave does not review or host them. |
| **Cheats** | Quick per-unit cheats (infinite HP, EXP +99, max stats, plus selected-unit actions), Atmosphere cheat codes, and Cheat Engine tables with live, editable, freezable values. |
| **Feature Center and performance** | A hardware-aware catalog of optional components (FSR, DLSS, XeSS, frame generation, ReShade, FFmpeg decode and built-in features) with compatibility checks and installers. The Performance and Performance Lab pages expose the performance controller and measurements. |
| **Save states (inspection only)** | The F6 Save State Manager keeps five slots and lets you rename, delete and manage them. Capture and restore are not available in the current runtime; the page states the blockers. |
| **Launcher** | A custom shell with its own window controls, a rail of grouped pages, a status column that says where the game, the recompiler and the runtime stand, a live Game Log you can pop out, liquid-glass controls and sliders that take the color and glow of the scheme, eight schemes (XiØN, Arcade, FE, Ember, Verdant, Frost, RecompLauncher, Light), Feature Center, diagnostics, and the experimental recompilation pipeline you can watch run. |
| **Troubleshooter** | Re-runs the real game-data and toolchain checks, offers the safe repairs the launcher already knows (rebuild, reset graphics, open logs), and creates one timestamped `.zip` with settings, logs, the game log and any freeze report to attach to an issue. |

## The engine underneath

The engine underneath is **WeaveCore**, maintained by the EmblemWeave project. Its code lineage began in [fefw-recomp](https://github.com/Goldoire/fefw-recomp) by Goldoire and its contributors; after that repository was removed, [Obersteinn](https://github.com/Obersteinn) preserved the final 0.2.0 release with its build tools and tested-dump manifest. WeaveCore is maintained here as EmblemWeave's own engine, and [UPSTREAM.md](UPSTREAM.md) records the historical attribution and what was kept.
