# Platforms

EmblemWeave has three execution paths: native Windows, the Windows launcher under Wine or Proton, and the
native Linux launcher with the native Linux engine. This page is the audit of what ties the project to Windows,
what has been separated out so a build for another system cannot do the Windows thing by accident, and what is
still Windows-only. The plan for Linux, including what has been built and run already and what has not, is
[LINUX.md](LINUX.md).

The launcher builds and its full test suite runs on Linux (`cargo test -p emblemweave --locked`, 658 passed on
rustc 1.100.1). The native Linux engine also builds and the game runs from it: on the Linux test machine the
first `--play` prepared the ExeFS, translated and validated 12,088 shader blocks, started the game and presented
frames at 60 fps. The Wine and Proton path has no recorded run; see the status table in
[PROTON_VALIDATION.md](PROTON_VALIDATION.md#status-on-0147-what-is-verified-and-what-is-blocked).

## What the launcher asks the operating system for

| Question | Windows answer | Where it lives now | Off Windows |
| --- | --- | --- | --- |
| Is the game running? | `CreateToolhelp32Snapshot` over the process list, `OpenProcess` for memory | `cheats::process` | `/proc`: the game's `comm`, or a Wine/Proton wrapper whose arguments name `fefw.exe`. `platform::game_running()` works; the Cheats page still cannot read memory, because `ReadProcessMemory` has no equivalent here |
| May the launcher install build tools? | `winget` lines run from an install `.cmd` | `engine::start_install_lines` guards with `platform::install_supported()` | refused, with a sentence naming the platform and pointing at the distribution's packages |
| Can this platform build the game? | Visual Studio's `clang-cl` through `vcvars64.bat`, CMake, Ninja | `engine::build` guards with `platform::build_supported()` | refused before the job starts, not ninety steps later |
| Where does the launcher keep its data? | `%APPDATA%\EmblemWeave` | `platform::data_root()`, used by `Config::dir()` | `$XDG_CONFIG_HOME/EmblemWeave`, else `$HOME/.config/EmblemWeave` |
| Which Vulkan loader? | `vulkan-1.dll`, installed by the graphics driver and found through the system search path; the engine's own loader opens it, and a missing one shows in its log as "no Vulkan loader" | nothing in the launcher: the name is only prose, because the launcher never loads Vulkan itself | `libvulkan.so.1` from the distribution's loader package (macOS would be `libvulkan.1.dylib`), in `ld.so`'s path |
| What is this platform called? | "Windows" | `platform::name()` | "Linux", "macOS" |

`docs/LINUX.md` says what each of these still needs before a native build exists. Nothing in the table is a
feature: three of the six are refusals with an explanation, which is the point of doing the audit before the port.

## The audit

Counts are from the tree at this commit, so they can be checked with the command beside them.

### Process creation

`Command::new` appears 28 times in `apps/emblemweave/src` (`grep -rc Command::new apps/emblemweave/src/*.rs`):
`jobs.rs` 9, `engine.rs` 6, `toolchain.rs` 6, `updater.rs` 4, `mods.rs` 2, `deps.rs` 1. The programs are the
build's own tools (`pwsh`, `cmake`, `ninja`, `clang-cl`, `dotnet`, `git`, `robocopy`) plus desktop conveniences
also reachable from a cross-platform build (`explorer` 7, `notepad` 2), and two Windows-only queries (`tasklist`,
`taskkill`). `jobs.rs` is where a step's command line becomes a child process, and it is also where
`CREATE_NO_WINDOW` and the log redirection live.

What changed: the two entry points that *act* on the system without the player pressing anything else, the
dependency installer and the game build, refuse off Windows. What did not change: the command lines themselves
are still written in Windows terms (`pwsh -File ...`, `cmake --build ...`). A Linux port replaces the shell and
the compiler in `jobs.rs`, not the steps; that is phase 2 in [LINUX.md](LINUX.md).

### Windows-specific paths

`%APPDATA%` and `%LOCALAPPDATA%` appear in `config.rs` (4), `engine.rs` (5), `jobs.rs` (4), `saves.rs` (3),
`mods.rs` (2), `main.rs` (2), `gamedata.rs` (1), `snapshots.rs` (1), `toolchain.rs` (1). They are three kinds:

* the launcher's own folder, which is now `platform::data_root()` in one place (`Config::dir()`), the same
  `%APPDATA%\EmblemWeave` on Windows as before;
* the engine's own caches (shader SPIR-V, the BC7/ASTC texture cache), which are *the engine's* folders and are
  passed to it as paths in `fefw.ini`, so a port gives it the port's cache folders;
* prose in messages, which now goes through `platform::NO_DATA_DIR` where it is an error and is written out in full
  where it is a sentence.

### Registry and Visual Studio discovery

`toolchain.rs` is the Windows toolchain's map: `vswhere.exe`, `VC\Tools\MSVC`, `Windows Kits\10`, the SDK's
`um\windows.h` and `x64\kernel32.lib`, LLVM's `clang-cl.exe` and `lld-link.exe`, and the probes that decide
whether a version is new enough (`28` references in `grep -c "Visual Studio\|Windows Kits\|vswhere"`). None of it
reads the registry directly: it asks `vswhere`, which is the documented way, and falls back to the usual folders.

What changed: no code moved, because nothing off Windows calls it now. `engine::build` and the Requirements page
are its only callers in a path that starts a job, and the build refuses first. The Requirements page still shows
the probes on another platform, which is honest: it lists what the Windows build needs, and the page's heading
says the build is Windows-only.

### `winget`

38 references in `apps/emblemweave/src`, all from one registry: `deps.rs` gives each dependency an `Install`
(`Winget` line, `Manual` text, or a pip command), and `docs/TROUBLESHOOTING.md` and `README.md` print the same
table (`deps::markdown()` has a test that fails if the docs and the registry disagree). Two things changed:

* `engine::start_install_lines`, the only place that runs them, refuses when `platform::install_supported()` is
  false. That covers the Overview button, `--install` style entry points and anything else that calls it.
* The launcher never runs an install line implicitly: only that one function does, and only when the button is
  pressed.

### Windows-only APIs

| API | Used for | File | Off Windows |
| --- | --- | --- | --- |
| `ReadProcessMemory`, `WriteProcessMemory`, `VirtualQueryEx`, `OpenProcess`, the process snapshot | cheats and the save editor's live values | `cheats.rs` | stub `process` module: `find` returns none, so nothing is written |
| `XInputGetState` | the Controls page's live pad and its button test | `pad.rs` | `poll()` returns none; the page says no pad is connected |
| `LoadLibraryExW`, `FindResourceW`, `SHChangeNotify` | the icon `Build the game` writes into `fefe.exe` | `exe_icon.rs` | the module is `#[cfg(windows)]`; the build's icon step is skipped |
| `GetKeyState` | cheat codes that test a button | `cheats::held_keys` | returns 0, so a button reads as up |
| dbghelp and the process list | the crash report | `crash.rs` | the report is skipped; the log still has the error |

The engine is a separate story and the bigger one: 69 files under `engine/fefw-recomp/runtime/src` include
`<windows.h>`, with `VirtualAlloc` (14), `CreateThread` (15), `CreateFileW` (7), `GetModuleHandleW` (3) and
`QueryPerformanceCounter` (28) at the top. Its window is SDL3 (`gfx/platform.cpp`), which is already portable;
its memory, threads, files and clock are not.

### Vulkan loader and driver discovery

The engine loads Vulkan itself (the `volk`-style loader in `src/gfx/vk_device.cpp`): `vulkan-1.dll` from the
system search path, then the instance and physical-device enumeration, then the log lines this project's
diagnostics read (`GPU 0: ... vendor 0x10de, device ...`, `device ready: ...`). The launcher does not load
Vulkan; it reads the engine's log (`engine::live()`) and lists `upscalers\` DLLs next to the game. Off Windows
the loader file name is `libvulkan.so.1` (`platform::vulkan_loader_file()`), which a distribution's
`libvulkan1`/`vulkan-loader` package provides; whether the engine's loader can be built against it is phase 2.

### External commands

The build's steps call `pwsh`, `cmake`, `ninja`, `clang-cl`, `lld-link`, `dotnet`, `git`, `robocopy` and `tar`
(`tools/package_release.ps1`). The Windows half of release packaging is PowerShell, run on the Windows job;
the Linux translator has its own Ubuntu job, and both call the same `tools/verify_archive.py`, which is the part
that has to agree between the two.

## What is verified, and what is not

* Verified here: `cargo test -p emblemweave` on Windows (136 passed, 10 ignored), and `cargo check -p emblemweave --target
  x86_64-unknown-linux-gnu` exiting 0. The Linux check compiles the launcher including `eframe`, so the
  separation is real code, not a comment.
* Verified here: the packaged translator builds for Linux (`dotnet publish -r linux-x64`) as an ELF binary and
  runs under WSL Ubuntu 26.04 (`spirv_harness --help`prints its usage), and the release zip extracts under Linux
  with both `unzip` and Python's `zipfile` with every nested path intact (see [PACKAGE.md](PACKAGE.md)).
* Verified since: the release launcher builds natively on Ubuntu 26.04 and runs (a 1440x900 window, a normal
  close, and `data/config.json` written); the Linux archive is packaged, checksum-verified, reproducibly built and
  re-run from a fresh extraction.
* Verified on the Linux test machine: the native engine builds as an ELF x86-64 binary; the game builds from the
  provided files (ExeFS, shader corpus, 12,088 blocks translated and validated); it launches and presents frames
  at 60 fps; cheats write and restore a value; the Trinity Core ELF payload loads.
* **BLOCKED:** the Windows launcher under Wine and under Proton. The test machine has `wine`, but no Windows
  launcher binary, no mingw or MSVC toolchain to build one, and no Proton or `umu-run`. No run is recorded, so no
  page may say it works.
* Verified earlier, not in this pass: Windows gameplay on 2026-12-09/10 (battle maps, the F1 Cheats tab, the two
  unit-cheat fixes, with screenshots in [evidence/0.1.47](evidence/0.1.47/RELEASE_VERIFICATION.md)) and native Linux
  gameplay on 2026-12-12 (cutscenes, character creator, tutorial battle, saves, in
  [LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md#2026-12-12--arch-linux-desktop-native-build-first-real-frames-and-the-host-import-limit)).
* **BLOCKED:** a native Windows build and launch of the candidate revision. No Windows host was available for it.
* Not run: controller input on Linux, SteamOS and Steam Deck Game Mode, and a long-session frame-pacing test.
* Not claimed: Wine or Proton compatibility for 0.1.47. The runner order and the `Z:` path translation are code
  paths, not tested results.
