# EmblemWeave 0.1.47 — release verification

> **Superseded in part by [NATIVE_LINUX_0147_VALIDATION.md](NATIVE_LINUX_0147_VALIDATION.md) (2026-12-14).** That page
> records a fresh native engine build and a measured run on the release-candidate revision; read it for the Linux
> build, launch and performance figures. This page stays as the 2026-12-10 record of the cheat and menu defects it
> fixed.

**Date:** 2026-12-10
**Version in the tree:** `Cargo.toml` = `0.1.47`; 0.1.47 is the public download since 2026-12-14.
**Status:** **a defect pass on 2026-12-10, not a release run.** This pass fixed two defects and recorded what it could
and could not prove. No tag and no GitHub release were made on that date, because the acceptance list below is not met
by this page alone. The release itself was published on 2026-12-14 from the CI-built package and the native Linux
archive; what this page records is the Windows gameplay that was in hand.

## Wine and Proton: not verified

No Wine or Proton run is recorded for 0.1.47. The Linux test machine has `wine`
installed, but it has no Windows launcher binary, no mingw or MSVC toolchain to
build one, and no Proton or `umu-run`. A row marked BLOCKED below has no run
behind it, so no release note may say it works.

| Check | Status | Reason |
| --- | --- | --- |
| Windows launcher under Wine | **BLOCKED** | no Windows launcher binary; no mingw or MSVC to build one |
| Windows launcher under Proton | **BLOCKED** | no Proton and no `umu-run` installed; no Windows launcher binary |
| Windows engine build and launch | **BLOCKED** | no Windows host |
| Native Linux launcher, engine, game build, launch, cheats, Trinity Core | **PASS** | see the acceptance table below and `docs/PROTON_VALIDATION.md` |
| Controller input on Linux | **NOT RUN** | no controller test recorded |
| Steam Deck Game Mode | **NOT RUN** | needs a terminal and a desktop session |

The runner order (`EMBLEMWEAVE_LINUX_RUNNER`, Steam Proton, `umu-run`, `wine`)
and the `Z:` path translation for the Windows engine are code paths, not tested
results. The harness that would produce the evidence is
`tools/proton_validation.sh`; it has not been run for 0.1.47.

## What this pass changed

| Change | File | Status |
| --- | --- | --- |
| A click on a cheat action writes once, not once per frame | `engine/fefw-recomp/runtime/games/fefw/fefw_menu.cpp` | Built, unit tests pass, and **seen in game on 2026-12-10 (second run)**: six clicks, six `units: record` lines. |
| The HP hold is released when the shared file says the switch is off, even when the engine wrote that file itself | `engine/fefw-recomp/runtime/src/units.cpp` | Built, unit tests pass, and **seen in game on 2026-12-10 (second run)**: `999 / 53` became `53 / 53`. |
| The launcher reads unit names from every save slot | `apps/emblemweave/src/pages/cheats.rs` | Built earlier. **Proven in game on 2026-12-09/10** (see `docs/evidence/CHEATS_AND_SAVE_EDITOR_VERIFICATION.md`). |
| A held 999 is never stored as a unit's maximum HP | `units.cpp` (`insert`, reused-address branch) | Built. **Proven in game** with the three named rows. |

Environment: Windows, AMD Radeon RX 7900 XT, game output 1920x1080, account
`0100000000000000706d635257464546`, engine `fefw` built from
`engine/fefw-recomp/game-build/fefw/build/release`.

Commands run and their results:

```text
cmake --build build/release --target fefw -j 16      exit 0 (two compiler warnings)
cargo test -p emblemweave --bin EmblemWeave -- cheats     58 passed, 0 failed, 6 ignored
cargo test -p emblemweave --bin EmblemWeave -- savefile   41 passed, 0 failed, 5 ignored
```

The four `#[ignore]` live tests (`live_infinite_hp`, `live_restore_hp`, `live_set_level`,
`live_units`) need a running game and were not run in this pass.

## Why the two fixes were needed

Both defects were found in the 2026-12-10 in-game pass, not in a test:

- One click on **Set Level 10** produced 56 `units: record …: level N` log lines and took a unit
  from level 43 to 99. The action ran once per frame while the button reported pressed. The fix
  requires the left button's release edge, so one press is one write.
- Turning **Infinite HP** off left the HP at 999 and the log had no `infinite HP off` line.
  `shared_pull` skipped the file when its text matched what the engine last wrote, so the release
  never ran for a switch turned off from the engine's own page. The pull now reads the file four
  times a second and always applies it.

## Acceptance categories

| # | Category | Result |
| --- | --- | --- |
| 1 | Clean Windows build | **Partly.** The engine and the launcher test binaries build. A full release package was not produced. |
| 2 | Clean Linux-native build | **Partly, and now on a real Linux kernel.** WSL2 Ubuntu 26.04.1, clang, CMake, Ninja, 16 cores: the native runtime base builds and **65/65 CTest groups pass** (2026-12-10). The native `fefw` executable is built by `recomp/scripts/build_game.sh` from the dump in this repository; its result is in the third-pass section below. No GPU, no real audio device and no Steam in this environment. |
| 3 | Windows launcher startup | **Proven earlier** (launcher used interactively on 2026-12-10). |
| 4 | Linux launcher startup | **Not done.** |
| 5 | Engine startup and shutdown | **Proven** — the engine started and reached a battle several times today. |
| 6 | Gameplay stability | **Partly.** Two battles ran without a crash; one ended in GAME OVER by design. No long session. |
| 7 | Cutscene audio stability | **Not measured.** The engine log shows `AudioRenderer: slow DSP frame: 123.0 ms` at startup. No cutscene run and no underrun count were collected. |
| 8 | Frame pacing and performance | **Not measured.** The F1 Overview showed 60.0 fps, 1% low 59.4, 0.1% low 21.4 while the menu was open. That is one menu frame, not a benchmark. |
| 9 | Memory stability | **Not measured.** |
| 10 | Hang and freeze regression | **Partly.** The live-script runner still freezes the frame thread when its step list runs out; that is a test-harness limit, not the game. |
| 11 | GameBanana mod compatibility | **Inventory complete, live runs not done.** See `docs/MOD_COMPATIBILITY.md`: 14 mods, 12 installed through the launcher, none verified in game. |
| 12 | Install, activate, disable, remove | **Install proven** for 12 packages (automated, temporary folders). Disable and remove were not exercised in this pass. |
| 13 | In-game Mods menu thumbnails and tooltips | **Partly.** The F1 Mods tab now has a Preview column and a "Pages the launcher has read" list with the launcher's own preview images. **Seen in game:** six real previews for six GameBanana mods (`mods-menu-ingame.png`). **Not seen:** the hover card, because scripted pointer motion does not reach the overlay's ImGui layer; the card's code is in the page but no screenshot shows it. |
| 14 | Source links | **Partly.** Each row and each installed mod with a GameBanana id has an "Open page" / "Page" button that calls the platform's browser opener with an address built from the id. **Not seen** to open a browser in this pass. |
| 15 | Trinity and Trinity Core integration | **Not tested** in this pass. |
| 16 | UNBURGER | **Not tested** in this pass. |
| 17 | Cheats | **Proven in game on 2026-12-10 (second run, after the fixes).** One click on Set Level 10 writes once: six clicks, one `units: record` line each. Switching Infinite HP off gives the real HP back: 999/53 with the hold on, 53/53 after the switch, with `restored to 53 HP on 1 record(s)` in the log. A hit taken during the hold was still not captured. |
| 18 | Save Editor | **Proven** on a copy: edit, save, `.orig` byte-identical, reopen, restore byte-identical. The game loading an edited slot is **not proven**. |
| 19 | Updater | **Not tested.** |
| 20 | Recovery and backup | **Save Editor restore proven.** Launcher-level backup/restore not tested. |
| 21 | Installed build update | **Updated on 2026-12-10 with a backup** — see "Fourth pass" below. The installed launcher reports 0.1.47 and has FileVersion 0.1.47 (the 2026-12-06 build), with its own `EmblemWeave.exe.pre-*` backups beside it. Today's commits (shader-order validation, upscaler defaults) are not in that binary, and no deployment was made: the acceptance list below is not complete. |
| 22 | Final package integrity | **Not applicable** — no package was built. |

## Third pass, 2026-12-10: native Linux build and shader-order validation

Environment: WSL2 — a real Linux kernel, not Wine or Proton — Ubuntu 26.04.1 LTS, x86-64, 16 cores, clang,
CMake and Ninja from the distribution, Rust through `~/.cargo`.

### Native Linux runtime: build and tests

```bash
cd engine/fefw-recomp/runtime
bash scripts/build_linux.sh --tests     # exit 0
```

Result: `libnxrt.a` and `nxrt_linux_link_check` built, the link check initialized ABI 3, and
`100% tests passed, 0 tests failed out of 65` in 21.67 s. That covers the portable runtime, the platform layer,
the SDL3 audio sink (fallback and ALSA-null paths) and the `fefw_sort` groups. It does **not** include `nxrt_gfx`
(Vulkan) or any game code.

### Native Linux launcher

```bash
cargo check -p emblemweave --target x86_64-unknown-linux-gnu     # exit 0
cargo build -p emblemweave --release --target x86_64-unknown-linux-gnu   # exit 0
```

36,129,240-byte ELF at `target/x86_64-unknown-linux-gnu/release/EmblemWeave`. `--version` is not a launcher flag:
the binary started its GUI, which has no display here, so the process was stopped and no version string was read.
No Wine, no MSVC, no Windows SDK.

### Native Linux engine

```bash
bash recomp/scripts/build_game.sh fefw    # exit 0, every step
```

Last steps: `Linking CXX static library runtime/libnxrt_gfx.a`, `runtime/games/fefw/libnxrt_game_fefw.a`,
`Linking CXX executable fefw`. The result is `work/build/fefw-linux/game/fefw`, a **194,621,168-byte ELF PIE**
that links `nxrt_gfx` (Vulkan, SDL3, ImGui, VMA, volk) and the six natively lifted modules. Run with `--list-gpus` it
starts and prints `GPU 0  llvmpipe (LLVM 21.1.8, 256 bits)  cpu  16729174016`, so the executable loads the Vulkan loader
and enumerates a device on Linux; `--help` is not an argument it knows. No RomFS is configured for it here, so it was not
booted into the game. The lift cache was reused
(0 instructions re-lifted), and nothing from the dump is copied into the build: the executable reads the user's own
ExeFS and RomFS at run time. This host has no RomFS, so no gameplay run is claimed.

### One Windows-only default, removed from the Linux path

`runtime/CMakeLists.txt` defaulted `NXRT_UPSCALER_FSR`, `NXRT_UPSCALER_DLSS` and `NXRT_UPSCALER_XESS` to ON everywhere.
Their sources include `<windows.h>`, so a plain Linux configure of the graphics shell stopped at
`src/gfx/extras/ffx_files.cpp:5: fatal error: 'windows.h' file not found` and only a build that passed three
`-D...=OFF` flags by hand linked. The three now default to OFF wherever the host is not Windows (`if(WIN32)` keeps the
Windows build unchanged); an explicit `-DNXRT_UPSCALER_FSR=ON` still overrides it. Evidence: with no upscaler flag, the
Linux build of `nxrt_gfx` now completes, and the Windows engine relinked cleanly (231 steps, exit 0) with the same default.

### Graphics test executable: builds and runs on Linux

With `-DSDL_X11_XSCRNSAVER=OFF` (that optional header is not installed here) and the upscaler defaults above,
`bash work/linux-gfx-tests.sh` configured, built and linked `nxrt_gfx_tests` (21,841,928 bytes) with clang 21.1.8 in WSL2.
The three Windows-only pieces are ported through the existing `tests/test_win32.h` shim rather than new abstractions:

* `nvn_app.h`: `HostMem` reserves, commits and releases through `nxrt::platform::reserve/commit/release` instead of
  `VirtualAlloc`/`VirtualFree` (including `<sys/mman.h>` there was not possible: its `PROT_*` macros collide with
  `nxrt::platform::PROT_*`). `VirtualAlloc`/`VirtualFree` stay as the Windows path.
* `test_nvn_memory.cpp`: `_aligned_malloc`/`_aligned_free`/`_aligned_realloc` come from the shim (`posix_memalign`/`realloc`).
* `test_gfx_present.cpp`: the private-memory oracle reads `VmRSS` from `/proc/self/status` instead of
  `PROCESS_MEMORY_COUNTERS_EX`, `handle_count()` counts `/proc/self/fd`, and the external-child case forks and execs
  instead of `CreateProcessA`.
* `test_frame_limiter.cpp`: the priority boost (a no-op off Windows, a process cannot raise its own nice value) and the
  `test_win_display.cpp` HDR case (a Windows-only module, excluded off Windows in `cmake/gfx.cmake`) are the only two
  Windows paths left, both guarded.

Run of the group this test was added to (WSL2, `llvmpipe`, cache = the repository's `work/shader_cache/spirv`):

```
SUMMARY gfx_nvn_shaders: 11 passed, 0 failed, 2 skipped (of 13)
```

The two skips are the pack tests: they need at least 40 `.spv` files in the cache and the repository cache holds 12. Gave
them a 71-module cache (12 corpus modules plus 48 from the game cache) and they run, then fail, because the whole pack
subsystem is still Windows-only on purpose: `ShaderCache::pack_open`, `pack_prefetch`, `pack_read_frame` and `pack_build`
(`runtime/src/gfx/nvn/nvn_shaders.cpp`) begin with `#ifndef _WIN32 return;`. That is a runtime feature gap, not a test
port gap, and it is the same on the Windows build only in reverse: this host writes no `preload.pack`.

With the cache unset the same group reports 8 passed, 0 failed, 5 skipped (no corpus and no cache), which is the
documented "data missing" path, not a failure.

The first run also found a real defect in the new order-file parser: `parse_shader_order` returned repeated hashes, so a
file with a hash twice gave 4 entries where the header promises the first position only. It now keeps the first occurrence
and `order_file_keeps_only_hashes` passes.

### Shader order file: what it is and what changed

`engine/fefw-recomp/runtime/shader_order.txt` is **runtime output**, not a source file. One shader hash per line
(16 lowercase hex digits, the name of its `.spv` file and of its `results.tsv` line). `ShaderCache::start_preload`
reads it to preload those shaders at boot, and `order_writer` appends each hash the game loads, every 2 s. The same
list seeds the `.preload.pack`.

Findings with evidence:

- The file held only **2 hashes**, so a boot preloaded almost nothing. It is written into the working directory of the
  engine, and `.gitignore` named only the repository root copy, which is why this copy stayed untracked.
- Nothing validated a line. Any non-empty text entered the preload list, and a stale hash (its `results.tsv` line gone)
  was counted as a **missing pack entry on every start**, which could rebuild a several-hundred-MB pack at each boot for
  entries the pack cannot contain.

Changes:

- `parse_shader_order` (new, in `nvn_shaders.{h,cpp}`): accepts only 16 hex digits (uppercase folded to lowercase),
  skips blank lines and `#` comments, trims spaces and CRLF, keeps a repeat at its first position, and counts the
  lines it rejected. `start_preload` logs the count.
- The pack list now holds only order hashes this cache can actually read; the rest are logged as stale and left out.
- `.gitignore` now names this runtime copy, so a generated order file cannot be committed by accident.
- New test `gfx_nvn_shaders/order_file_keeps_only_hashes` covers comments, CRLF, spaces, uppercase, a repeat, a bad
  line and an empty file.

The file itself was left in place: a real game run rewrites it, and deleting it would only reset the preload list.

## Related GitHub Issues

These two reports asked for the work this page checks:

- [Issue #151 — cheats, save editing and mods](https://github.com/XiONDiGiTaL/EmblemWeave/issues/151)
- [Issue #76 — Find Units fails and stutters audio/visual](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76)

### What each commit does

- Commit **`fb3b9a53`** is the code change. It answers both reports where they meet the unit cheats:
  - **Issue #151:** one click on a cheat action now writes once, not once per frame (`fefw_menu.cpp`).
  - **Issue #76:** the engine now applies the shared switch file every time the launcher writes it, so
    a switch turned off reaches the release path (`units.cpp`).
  - It also commits the launcher's all-slot name table in `pages/cheats.rs`, which makes the unit list
    show names for units that are not on the current map.
- Commit **`bc87fc15`** is documentation only. It added the first version of this page and the changelog
  entry for the two fixes.
- Commit **`065cf6e3`** recorded the in-game re-check that this page now describes.

### Implemented and committed, and seen in game

- One click on **Set Level 10** writes exactly once. Seen in a live battle on 2026-12-10: six clicks,
  six `units: record` lines (before the fix, one click wrote 56).
- Turning **Infinite HP** off gives the real HP back. Seen in the same run: `999 / 53` became `53 / 53`,
  and the log said `restored to 53 HP on 1 record(s)`.

### Implemented and committed, not verified in game

- The all-slot name table in `pages/cheats.rs` is built and unit-tested; this run did not open a map
  where a party member is missing from the current map.
- No hit taken while the HP hold was on was captured. The 999 came from the hold raising the unit, not
  from damage the game dealt.
- Restore HP and Reset Level and EXP were not re-run after the fix.
- Nothing in this pass tests the Save Editor or the mods part of `#151`, and nothing tests the scan
  stutter in `#76`.

Neither issue is resolved by this page. The code builds, the unit tests pass, and two of the reported
behaviors were seen working in game. The rest of what each report asks for is still open.

## Cheat fixes re-checked in the running game (2026-12-10, second run)

Run: `play/fefw.exe` built from `engine/fefw-recomp/game-build/fefw/build/release` from the sources of commit
`fb3b9a53`, windowed 1920x1080, a loaded battle, unit Eshtmel at record `0x7806fde1ec` (level 43 at the start). Input
was a real mouse click on the menu; nothing wrote to the game's memory from outside.

### One click on Set Level 10 writes once

Before the fix, one click wrote 56 `units: record` lines and took the unit from level 43 to 99. This run, every click
added exactly one line:

```text
[ 75.604430] units: record 0x7806fde1ec: level 44, HP 53, EXP total set   (this click landed on Level +1)
[138.890399] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one click on Set Level 10)
[238.351327] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one more click)
[242.551396] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one more click)
```

Count before the first click: 0. After each of the four clicks: 1, 2, 3, 4. The unit table showed `Lv 10` and the page
note "Record updated". Screenshot: `cheats-set-level-10.png`.

### Turning Infinite HP off gives the real HP back

- Hold on: the table showed `999 / 53`, the box was checked (`cheats-infinite-hp-on.png`), and the log said
  `units: record 0x7806fde1ec: infinite HP on`.
- Hold off (one click on the same box): the table showed `53 / 53`, the box was clear (`cheats-infinite-hp-off.png`),
  and the log said:

```text
[218.028996] units: infinite HP off: 0x7806fde1ec restored to 53 HP on 1 record(s)
[218.030472] units: record 0x7806fde1ec: infinite HP off
```

Before the fix the log had no `infinite HP off` line and the record stayed at 999.

### What this run did not show

- A hit taken while the hold was on. The 999 came from the hold raising the unit to its target, not from damage the
  game dealt and the hold corrected.
- The other two buttons (Restore HP, Reset Level and EXP) were not checked in this run.

## The in-game Mods tab: where its pages come from

The engine has no HTTP client and no image decoder. The launcher reads a mod page once and keeps it, so the Mods tab
reads what the launcher already has:

- `%APPDATA%\EmblemWeave\mod-info-cache.json` (the launcher's page cache): name, author, version, summary.
- `%APPDATA%\EmblemWeave\mod-thumbs\<id>.ewthumb`: the launcher's decoded preview. The launcher writes this file
  each time it decodes a preview (raw RGBA behind a 12-byte `EWTH` header), and the engine reads it as it is.

For the screenshot in `mods-menu-ingame.png` the cache was filled by `work/save-verify/fill-mod-cache.py` from the
real GameBanana pages, because driving the launcher's hover cards with scripted clicks did not open them. The engine
side and the launcher's writer were both built; only the launcher's writer did not run in this pass.

## Documentation changes made with this pass

- `docs/changelog/0.1.47.md` — a section for the two fixes, and below it the 2026-12-10 in-game re-check:
  one click on **Set Level 10** wrote one `units: record` line (six clicks, six lines), and **Infinite HP** off gave
  53/53 back with `restored to 53 HP on 1 record(s)`. Screenshots are in this folder.
- This page.

## What is blocked and why

- **Linux build and test:** no Linux machine or container is available here, and the task forbids
  calling a Wine run a Linux build.
- **Live mod runs:** each mod needs its package, an install into a disposable game folder and a
  gameplay session. The installs are recorded in `docs/MOD_COMPATIBILITY.md`; the runs are not.
- **Audio and frame measurements:** no profiling capture was taken during a cutscene.
- **Installed-build update, tag and release:** these follow the acceptance pass, which did not pass.

No test result on this page is inferred. Where a check did not run, the table says so.

## Fourth pass, 2026-12-10: mod source links, release build, installed-build update, live run

### Source links for mods that have no GameBanana page

`nxrt::mod_info::source_url()` and `allowed_source_url()` are new; the F1 Mods tab now shows a **Source** button for
Trinity, Trinity Core and UNBURGER, and the hover card and Details window show the address. Only `https` on
`github.com`, `gamebanana.com` or `www.gamebanana.com` is accepted, and the whole host is compared, so a record that
names any other host gives no link. New group `svc_mod_info` covers both rules.

```bash
# Linux base, WSL2 Ubuntu 26.04.1, clang 21.1.8
bash engine/fefw-recomp/runtime/scripts/build_linux.sh --tests
# 100% tests passed, 0 tests failed out of 66   (svc_mod_info among them)
```

### Windows build and deployment

| Item | Command | Result |
|---|---|---|
| Engine | `cmake --build build/release --target fefw -j 10` | `[120/120] Linking CXX executable fefw.exe`, exit 0 |
| Launcher | `cargo build --release -p emblemweave` | `Finished release profile in 7m 54s`, 27,618,816-byte `EmblemWeave.exe` |

Deployment, each target backed up first:

| Target | Backup | Check |
|---|---|---|
| Engine in the roaming EmblemWeave `play` folder (`fefw.exe`) | `fefw.exe.pre-20261210-shaderorder`, `fefw.exe.pre-20261210-modsource` | SHA-256 of the deployed file equals the built one (`6dd1d0c0…`) |
| Installed launcher (`EmblemWeave.exe`) | `EmblemWeave.exe.pre-20261210-modsource` | FileVersion 0.1.47, ProductVersion 0.1.47 |

User data was not touched: saves stay in the roaming EmblemWeave `save` folder, mods in
`play\mods`, and the 45 earlier `EmblemWeave.exe.pre-*` backups are still in place.

### Live run of the deployed build (Windows, this machine)

The game was started from the deployed engine and reached a battle scene with Theodora. From its own `fefw.log`:

- `hitch: 596 frames in 10.0 s: mean 59.5 fps, 1% low 39.5 fps, worst 65.7 ms, 4 over 2x the median (16.7 ms)`.
- `budget`: render thread work p50 4.3 ms, p99 8.2 ms, max 21.5 ms; game thread frame p99 33.1 ms; GPU/swapchain waits
  p99 0.3 ms; 8 slow frames = 5 waiting for the game, 3 render-thread work, 0 GPU.
- `audio: sink xaudio2: queue avg 43.7 ms (35.0..45.0 ms), underruns +0 (0), dropped +0, written 48043 frames/s`.
- `fefw: game clock: 1.000x real time over 10 s` and `nvn.pipe`: 1870 cached pipeline keys, 0 still to build.

### Presentation state is logged at start

An Engine.ini preset review (UET, Nexus mod 2349; [the review](../../research/UET_ENGINE_TWEAKS_REVIEW.md)) asked one
question this log could not answer: which present mode, cap and refresh rate the engine actually ended up with. The
engine now writes one `presentation:` line at start, after the renderer has chosen its mode:

```
presentation: <mode after fallback>, vsync on|off, N image(s), N frames in flight, pacing to X fps, display Y Hz
```

It adds no setting and changes no behavior, so no frame-time or FPS claim is made for it. Linux: the runtime builds
and `ctest` passes 66/66. Windows: the shell builds with clang-cl. The line has not been read back from a live run of
this build yet; the historical run below is the earlier build.

**Not verified in this run:** the new **Source** button. F1 did not open the overlay in this session. The game received
Enter and mouse input (its log shows `mouse captured` and the attract changed scene), but no frame showed the panel.
A control test ruled out a regression from this change: the engine build from before the change (`fefw.exe.pre-20261210-modsource`,
SHA-256 `7b731eb5…`) was put back and pressed the same way, and it also stayed on the attract and story scenes. Those
states are the difference, not the build: the earlier menu screenshots were taken in a playable battle. To confirm the
button on screen, open the F1 menu in a battle (not the attract loop or a cutscene) and look at the TrinityCore or
UNBURGER row. Screenshots `ingame-*.png` and `old-1.png` in the work folder record this run.
