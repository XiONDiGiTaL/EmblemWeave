# Building, testing and project structure

The player release is built from the same tree. This page covers the Rust launcher, the engine build, the verification scripts and the layout of the repository.

## Building from source

| Tool | Version | Used for |
| --- | --- | --- |
| [Rust](https://rustup.rs) | stable, 1.85 or newer | everything |
| Python | 3.10 or newer | the engine's Python build scripts and repository verification tools; end-user ZBIC decoding uses the launcher-managed runtime |
| `ziglang` (Python package) | any recent | optional C compiler for verification and the research pipeline |

```powershell
git clone https://github.com/XiONDiGiTaL/EmblemWeave.git
cd EmblemWeave
cargo build --release -p emblemweave
```

The Windows launcher is `target\release\EmblemWeave.exe`. The command-line tools are
built alongside it:

For a native Linux launcher build, use the target and system dependencies in [Linux build](LINUX_BUILD.md). That guide also covers the native ELF game engine and its separate `build_game.sh` workflow. The PowerShell commands below are Windows-only. The manual `build_weavecore.ps1` flow below is the developer/source build; the release player build compiles lifted code with its managed Zig compiler against the prebuilt runtime and does not need Visual Studio, the Windows SDK, LLVM, CMake or Ninja.

### The engine build without the extra flags

A normal checkout keeps the lifted libraries in
`engine/weavecore/work/build/weavecore`, which is already the engine's default.
Fetch the pinned texture decoder sources before building the game manually.
The launcher fetches them during setup.

```powershell
pwsh -NoProfile -File engine/weavecore/tools/textures/scripts/fetch_third_party.ps1
pwsh -NoProfile -File engine/weavecore/game-build/scripts/build_weavecore.ps1
```

The Windows launcher chooses the engine's compiler concurrency from the machine it is on: it leaves two logical CPUs and
2 GiB of physical memory for Windows and the launcher, then budgets 1.5 GiB per compiler. A 16 GB machine with
8 GiB free therefore uses four jobs even if it has sixteen logical CPUs; a large desktop still reaches its CPU
limit. Set `NX_JOBS` to an integer from 1 to 64 to override that choice for one build (for example
`$env:NX_JOBS = 6`). An invalid value is ignored and named in the build log rather than silently becoming one job.
The chosen count and the reason are written to the job log before the compiler starts.

A build with nothing to do costs about a second: `build_game.cmd` skips the CMake configure when a fingerprint of its
inputs is unchanged (`recomp/scripts/configure_stamp.py`: the CMake files, the toolchain, the compiler and the environment
the game folder reads) and a Ninja dry run then ends the build before the MSVC environment is set up.
`NX_FORCE_CONFIGURE=1` configures anyway. Object caching is sccache: `recomp/scripts/fetch_sccache.ps1` fetches a pinned
release into `tools/sccache` (or use `winget install Mozilla.sccache`); without either the build simply runs without it.

`-LibDir` is only for a checkout whose lifted libraries are somewhere else. The
script now removes inherited `PYTHONPATH` and `PYTHONHOME` and sets
`PYTHONNOUSERSITE=1` before it starts anything, the same environment the
launcher's build uses, so a globally installed Python cannot leak into the
engine's `tools\.venv`. If a build still fails after that, run
`EmblemWeave.exe --check-toolchain` first; it checks the compiler, SDK and
CMake before a twenty-minute build starts.


| Tool | Purpose |
| --- | --- |
| `ew-inspect` | Inspect an ExeFS and RomFS |
| `ew-lift` | Run the recompiler and emit C, verification campaigns and reports |
| `ew-run` | Run the game in the console and print a detailed stop report (`--native` runs the compiled library, `--window` shows its frames) |
| `ew-present` | Exercise the window and swap chain on their own (`ew-present 30` presents 30 frames) |
| `ew-native` | Lift, emit and compile the whole main module into `ew_native.dll` |

For example, to run the game from the command line:

```powershell
target\release\ew-run --module work\decoded\main --romfs <game-dump>\romfs --nacp <game-dump>\data\control\control.nacp
```

The baseline engine in `engine/` is a separate checkout with its own build notes (`engine/weavecore/docs/BUILDING.md`).
It builds `weavecore.exe` with CMake, Ninja and `clang-cl`; when a vcpkg `libvpx:x64-windows-static` install is present
(under `NXRT_LIBVPX_ROOT`, or in a vcpkg installation), the runtime also decodes the title's VP9/VP8 movies on the host.

The engine's source and build path handling is covered without building the whole game:

```powershell
pwsh -NoProfile -File engine/weavecore/recomp/tests/build_paths.ps1
```

It configures and runs a small CMake/Ninja project from folders containing spaces, `&`, parentheses, non-ASCII
text and long names (and combinations of them), using the same `CMAKE_NINJA_FORCE_RESPONSE_FILE=ON` setting as
`build_game.cmd` and `build_weavecore.ps1`. It needs `cmake`, `ninja` and LLVM's `clang-cl`; pass `-ClangCl <path>`
when LLVM is not on `PATH`. This is a path-handling check, not a build of the game.

## Testing and verification

```powershell
cargo test --workspace
```

Two launcher tests drive the real save editor against a real save and the game's own text data:

| Test | Needs |
| --- | --- |
| `pages::saves::layout_tests::the_class_picker_lists_the_save_s_class_and_takes_a_choice` | a class name in `GameData/`, and a unit that carries an item |
| `pages::saves::layout_tests::the_item_picker_lists_the_save_s_items_and_takes_a_choice` | item names, and a unit that carries an item |

They run in the default test run. When the machine has no game data or no save they print one line naming the paths they
looked at, and stop; the CI runners have neither, so they skip there. With both inputs set, a green run means both
pickers were really opened and clicked. They read the ComboBox popup one frame after the click, because egui draws such
a popup a frame later than the click. Set the two variables for your own copy:

```powershell
$env:EMBLEMWEAVE_ROMFS = "<game-dump>/romfs"   # the folder that holds GameData/
$env:EMBLEMWEAVE_SAVE  = "<save folder>/Auto"
cargo test -p emblemweave picker
```

`EMBLEMWEAVE_SAVE` is one `Auto` slot file from the game's save folder. Without the variables the tests look in
the configured game dump's `romfs` folder and in `%APPDATA%/EmblemWeave/save/account/…/Auto`, and print a `SKIP:` line naming each missing path.
The line goes straight to stderr, so it shows in a CI job log without extra flags: a green job says plainly that it did not
drive the pickers.

### Screenshot and capture flags

The launcher can draw a page and save its own rendered frame as a PNG. That is how the Saves page pictures are made, and
it needs no window manager and no mouse:

| Flag | What it does |
| --- | --- |
| `--screenshot PATH` | save the window's own frame as a PNG at PATH, then close |
| `--screenshot-after N` | save at frame N instead of the default 90, for a page that needs longer to settle |
| `--page NAME` | open a page first, for example `--page saves` |
| `--tour` | visit the pages on a timetable; it opens Saves, then loads the account save into the editor at about 5 s |
| `--scroll POINTS` | scroll the page to POINTS before the frame; applied only when `--screenshot` is set |
| `--open-unit N` | draw unit N's "class history, masteries and items" panel open, so the item picker is drawn; applied only when `--screenshot` is set |
| `--hover TITLE` | put the pointer on that mod's title, so its information card is drawn |
| `--hover-into-card` | move the pointer onto that card once it is shown |
| `--confirm TITLE` | show that row's "Install a second copy?" prompt, without clicking Install |
| `--drop PATH` | import a package as if it had been dropped on the Mods page, so the review is drawn |
| `--install PATH` | run the import the review dialog calls, without a click, and open the Mods page |
| `--preview PATH` | print what the launcher makes of a package and exit; no frame is saved |
| `--lab-tab NAME` | show one Performance Lab tab: `benchmark`, `optimization` or `profile` |

`--scroll` and `--open-unit` are capture helpers: a normal launch ignores them, so a later start never lands scrolled or
with a panel forced open. `--hover`, `--hover-into-card` and `--confirm` only place the pointer or open a prompt, and
nothing is clicked for you. `--install` does run the real import, so point it at a copy. `--drop` only queues a package for
the review, and `--preview` prints what the launcher makes of one without drawing it.

A portable install beside a copy of the save, with `data/config.json` naming `paths.romfs`, captures the open editor with
the class and the item pickers in one frame:

```powershell
.\EmblemWeave --tour --open-unit 0 --scroll 2700 --screenshot saves-editor.png --screenshot-after 435
```

The repository also carries end-to-end checks that run on your own game data:

| Script | What it proves |
| --- | --- |
| `tools/verify_cfg.sh` | 400 recovered functions produce identical registers in the interpreter and in the compiled C |
| `tools/verify_simd.sh` | every distinct vector encoding behaves identically in both, across edge-case inputs |
| `tools/oracle_lockstep.py` | the interpreter agrees with an independent CPU model instruction by instruction, from a snapshot taken by `ew-run --snapshot-at` |

The verification tools need `pip install ziglang unicorn`. Gameplay-specific checks (long sessions, battles, audio,
mods and controller input) are the repeatable scenario list in [GAMEPLAY_TESTING.md](GAMEPLAY_TESTING.md); they need a
real dump and hardware and are not run by the unit tests.

## Project structure

```
apps/emblemweave/     the EmblemWeave launcher (egui)
assets/branding/     the EmblemWeave emblem and wordmark sources, masters and theme variants (see docs/BRANDING.md)
crates/ew-format/    container and asset formats (supporting tool)
crates/ew-lift/      decoder, recompiler and reference interpreter (verification)
crates/ew-boot/      experimental runtime work: image, startup, scheduler, host services
crates/ew-gfx/       experimental host Vulkan device and presenter
crates/ew-runtime/   experimental guest memory and service registry
docs/                status, architecture, graphics, legal, upstream, changelog
engine/weavecore/  the integrated primary engine (GPL-3.0, its own license and notices)
tools/               decoding helper, release and verification scripts
```
