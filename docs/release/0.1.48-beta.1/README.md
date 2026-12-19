# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, published 2026-12-19. This release does not replace stable `v0.1.47` and does not
publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1` -> `7995180dc331718bf22084011ccebf0c21f3648a` (initial release record; the tag is not moved)
- Current asset build, launcher and release-manifest source commit:
  `14aa02c73442585a8e28a4ffa95893768406caf1` (`main`; clean working tree for the launcher's sources when packaged).
  The assets were rebuilt and re-uploaded with the same asset names and version; the tag stays on the earlier commit
  because published tags are not force-pushed.
- PR integration in this build: local merge commits `d7932707` (PR #176), `e09113a8` (PR #174) and `479a0299`
  (PR #175) are ancestors of `14aa02c7`; `8dc6e64c` carries the main Linux audit fixes and `14aa02c7` carries the
  follow-up audit fixes listed below.
- Native engine: rebuilt from the current `engine/fefw-recomp` sources (including PR #174, PR #175, the POSIX
  crash-report change and the Vulkan device-lost fallback), 194,556,192 bytes, ELF x86-64 PIE, BuildID
  `07d21d1e846ed801b1c85c8ab71595513cb69005`, SHA-256
  `f54ea36ea5167dff9547aa4a5091c43c9a8cf2934dc27cad6a2d3a61e5c9c4d6`. `fefw.sites` (11,690 bytes, SHA-256
  `cd0c899d427be5ce60554e19f6be078ed015a29aedf20b8ffe71617ca40fb6ac`) ships beside it.
- Release launcher: built from `14aa02c7`, 68,371,288 bytes, SHA-256
  `c2da6cc95a7ddd84795c32adf632216c4e3785fdc6b00f290395597ac5ce8feb`.

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-Linux-x64.AppImage` | 208,013,816 | `f4725ad484c627872c0a179bdc9820e64e864ef1963f4bbf82ee403fa037d3e9` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,335,692 | `b8d3277a32b8f7ba245eeecaea90ca4f5de47d7309f7c2cff1dc90578cbcee3b` |
| `release-manifest-linux.json` | 1,465 | `a3a66e68cec691b66d555baf6e72948727ba4fb417cad8eb3be96741336321fe` |
| `recomplauncher.json` | 3,892 | `fa6d83164db34b8d7a20a5e6027a64ebea7ea940a1c1cb26f88601445edd03ba` |

`SHA256SUMS` lists every uploaded asset except itself, including the dependency documentation and this verification
report. `release-manifest-linux.json` pins both the tarball (`archive`) and AppImage (`appimage`), with the launcher
commit `14aa02c73442585a8e28a4ffa95893768406caf1` and the hashes of the bundled `libstdc++.so.6` and
`libgcc_s.so.1`.

## Packaging and environment

- Built on Arch Linux x86-64 (16 cores), Rust 1.100.1, Python 3.14.10, clang 23.1.7, CMake 4.5.2, Ninja 1.13.2.
- Native engine build: configured from `engine/fefw-recomp/game-build/fefw` into
  `/home/xiondigital/ew-0147/build-fefw-0148/game` (outside the checkout) with clang/clang++, `-DFEFW_LIB_DIR` pointing
  at the lifted libraries in `/home/xiondigital/ew-0147/nx2`, `-DFEFW_CPU_VARIANT=fma`, `NXRT_BUILD_GFX=ON`,
  `NXRT_ASTC2BC7=ON`, NIS/MAKO/FSR2/DLSS/XeSS off, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, ccache wrappers. Ninja
  finished the 673-step runtime/library build, exit 0, plus a 4-step incremental rebuild of `vk_renderer.cpp` for
  commit `14aa02c7`. Engine `NEEDED`: `libm.so.6`, `libstdc++.so.6`, `libgcc_s.so.1`, `libc.so.6`. The engine source
  includes the merged PR #174 and #175 runtime changes, the POSIX crash-report default and the device-lost fallback.
- Runtime test build: fresh CMake/Ninja build in `/tmp/ew-rt-tests` with clang, ccache, `NXRT_BUILD_TESTS=ON`,
  `NXRT_BUILD_GFX=ON`, `NXRT_GAMES=fefw`, ASTC2BC7 on and the four optional upscalers/dav1d/libvpx off; exit 0.
- AppImage built with official `appimagetool` continuous build, SHA-256
  `e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03`, and official type-2 runtime, SHA-256
  `617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46`; both digests are pinned in
  `tools/package_appimage.py` and verified before execution.
- AppDir: launcher at `usr/bin/emblemweave`, root `AppRun` (executable) sets `APPDIR`, keeps `OWD`/`ARGV0`, records
  whether the AppImage runtime started it in `EMBLEMWAVE_APPIMAGE_MOUNTED=1` before it unsets `APPIMAGE` (the marker is
  used only by the self-update and desktop-entry guard, never for paths), prepends `usr/lib` to `LD_LIBRARY_PATH`;
  root `recomplauncher.json`; `emblemweave.desktop` with `Exec=emblemweave %U`, `TryExec=emblemweave`,
  `Terminal=false`; `emblemweave.png` and `.DirIcon` relative links to
  `usr/share/icons/hicolor/256x256/apps/emblemweave.png`. Only `libstdc++.so.6` and `libgcc_s.so.1` are bundled.
  A scan refuses any absolute or escaping symlink in the AppDir. The engine tree in the AppDir includes
  `fefw.sites` next to `fefw`.
- Tarball: 1,818 files, 222 directories inside the prefix; carries `recomplauncher.json`,
  `engine/fefw-recomp/wheels` with `SHA256SUMS` for capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0
  (cp314), desktop files, `README-LINUX.txt` (diagnostics paths corrected for `RECOMPLAUNCHER_DATA` / `data/` /
  `~/.config/EmblemWeave`), `fefw.sites` beside the engine, the engine sources (including
  `runtime/tests/test_posix_crash.cpp`) and the build trees under `engine/fefw-recomp`. `tools/verify_archive.py`
  passed against the launcher stamp `14aa02c73442585a8e28a4ffa95893768406caf1`, and packaging refuses a native package
  without the hook-site list.
  A fresh extracted copy becomes portable on first run (`portable.txt` and `data/` beside the launcher).

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo build -p emblemweave --release --bin EmblemWeave` | exit 0; pre-existing warnings only; binary stamp `ew-build-commit:14aa02c73442585a8e28a4ffa95893768406caf1`, 68,371,288 bytes, SHA-256 `c2da6cc95a7ddd84795c32adf632216c4e3785fdc6b00f290395597ac5ce8feb` |
| Runtime tests against the merged runtime (`kernel_wait_hook`, `play_fastboot`, `play_config`) | `kernel_wait_hook` 3/3 passed; `play_fastboot` 4/4 passed (including new `language_names_and_codes`) after rebuilding `nxrt_gfx_tests` from the final `14aa02c7` runtime; `play_config` 105/105 passed |
| Runtime POSIX crash tests (`nxrt_tests posix_crash`) | 3/3 passed: default path ends in `_crash.txt` next to the test executable, explicit path kept, empty path disables the file |
| `cargo test -p emblemweave --release --bin EmblemWeave kill_tree_tests` | 1/1 passed; cancellation stopped the shell and its background `sleep` grandchild within the test deadline |
| `cargo test -p emblemweave --release --bin EmblemWeave linux::tests` | 24/24 passed, including live-output cancellation of `run_logged` and the run-configuration files (fresh and rewritten) carrying `[fatal] report_path` |
| `cargo test ... engine::tests::the_ini_points_at` and `engine::tests::play_applies_game_setup_language_and_respects_later_f1_changes` | 2/2 and 1/1 passed |
| `python3 -m unittest tools.tests.test_package_linux` | 11/11 passed, including the new hook-site-list test (fallback from `recomp/games/fefw/main.sites`, preference for release `fefw.sites`, refusal when neither exists, README `data/` text) |
| `python3 -m unittest tools.tests.test_package_appimage tools.tests.test_branding_assets tools.tests.test_release_validation tools.tests.test_check_linux_release` | 58/58 passed (branding test from PR #176 passes against the existing PNG) |
| `python3 tools/check_release.py` and `--candidate --version 0.1.48-beta.1` | both exit 0; public metadata agrees on 0.1.47, candidate 0.1.48-beta.1 packable |
| `python3 tools/package_linux.py --native ... --lifter-wheels ...` | exit 0; archive verified with 1,818 files; manifest written with commit `14aa02c7` (clean) and tarball SHA-256 `b8d3277a...`; verify_archive required `fefw.sites` |
| `python3 tools/package_appimage.py ... --manifest ...` | exit 0; internal check `extracted_runs: true`, `appimage_unset: true`, `moved_folder_runs: true`, version `0.1.48-beta.1`; AppImage SHA-256 `f4725ad4...` |
| Direct FUSE AppImage run (`EmblemWeave-...AppImage --version`) | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)` |
| AppImage extraction and moved folder | AppImage `--appimage-extract` exit 0; extracted folder moved to `/tmp/ew-post-final/moved-appdir`; `AppRun --version` run from `/tmp` with `APPIMAGE` unset printed `EmblemWeave 0.1.48-beta.1 (linux-x64)`; `fefw` and `fefw.sites` present under the AppDir engine release folder |
| Unpacked moved AppRun, fresh `RECOMPLAUNCHER_DATA`, offline bundled wheels install | exit 0; log: `bundled wheels: 4 file(s) verified against SHA256SUMS in /tmp/ew-post-final/moved-appdir/engine/fefw-recomp/wheels`; `{data}/tools/pyenv` created; `verified: Python packages (capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0)` |
| Tarball extraction + `EmblemWeave --version` + offline bundled wheels install | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)`; fresh copy adopted `data/` beside the launcher; `bundled wheels: 4 file(s) verified against SHA256SUMS`; `data/tools/pyenv` created and packages verified |
| Managed `spirv-tools` install on the final artifact (`--deps-install spirv-tools`, fresh `{data}`) | exit 0; Arch package `spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst` cached under `{data}/cache/deps/...`; `pacman-key --verify: exit 0` (`gpg: Good signature from "Robin Candau <antiz@archlinux.org>" [full]`); `staged spirv-val version: 2026.5`; installed and verified `SPIRV-Tools v2026.5 v2026.5-0-g340b4c41f` |
| Broken `SPIRV_VAL=/definitely/missing` with a working managed validator in `{data}/tools/spirv-tools` | `--deps-json` through the final AppRun lists 15 rows; `spirv-tools` is installed, action `Repair`, path `{data}/tools/spirv-tools/bin/spirv-val`, detail `spirv-val 2026.5 (launcher-managed) ... ignored broken override: SPIRV_VAL is set to /definitely/missing...`; development-only rows (`git`, `rust`, `dotnet`, `unicorn`) use `install_method: manual` with an empty action |
| AppRun `--play --game /mnt/WD/FEFW --play-wait 70` via moved extracted AppDir with `RECOMPLAUNCHER=1`, fresh `RECOMPLAUNCHER_DATA` | Preparation created `{data}/tools/pyenv`, copied ExeFS, extracted the shader corpus, translated 12,088 shaders and validated the cache, then the engine started. Report: `result=pass`, `alive=yes`, `frames_logged=1`, `fps=6.9`, `waited_seconds=8`, `attach=ok`, `host_import=available`, `cheat_write=yes`. Engine log: RADV NAVI31, Vulkan 1.4.363, driver 26.3.2; `nvn: shader cache .../cache/shaders/spirv: 12088 records`; **`mods: this build's hook sites: 129 (fefw.sites)`**; **`frame-rate fixes ([fefw] frame_fixes = 1): 61 hooks, 62 sites checked`** with **no** `no fefw.sites` warning; `audren: audio renderer manager up (host sink, 2 channels)`; `first frame presented: 2560x1440, format 44, present mode fifo, frame 1` at 5.76 s; **0** ` E [` lines; run config contains `[fatal] report_path = {data}/play/fefw_fatal.txt` |
| Engine process cleanup | The `--play` engine ignored SIGTERM and was killed by PID with SIGKILL; `pgrep -f '[f]efw --ini'` then counted 0 leftover engine processes |
| Terminal windows | No terminal emulator command exists in `apps/emblemweave/src` (no `xterm`/`gnome-terminal`/`konsole`); packaged desktop entry has `Terminal=false`; dependency, update and build child processes run directly with captured output |
| Earlier checks on unchanged paths (launcher commits `84c7f583`, `da6e3a91`, before this build) | Tampered bundled wheel refused with no staging left; offline install with dead proxies left `{data}/tools` empty; failed repair kept the previous `pyenv`; AppImage mounted/unpacked self-update guard covered by unit and shell tests; install lock refusal verified live; no package was installed as root |

### Defects found and fixed in this build (`8dc6e64c` and `14aa02c7`)

- **Missing `fefw.sites` in the package.** The previous engine rebuild left `fefw.sites` out of the release folder,
  so the packaged engine logged `mods: no fefw.sites next to the exe: hooks of code mods are not checked against this
  build's sites` and `frame-rate fixes: no fefw.sites next to the exe`, disabling hook-site checks. Packaging now
  stages the release folder's `fefw.sites` or falls back to `recomp/games/fefw/main.sites` and refuses a native
  package that has neither; the rebuilt engine ships its generated `fefw.sites` (129 sites). The final `--play` log
  shows `mods: this build's hook sites: 129 (fefw.sites)` and no missing-sites warning.
- **Cancel did nothing on Linux builds.** `engine::kill_tree` always called Windows `taskkill`, and Linux
  `run_logged` used blocking `Command::output()`. On Unix, build/tool commands are now started in their own process
  group with `PR_SET_PDEATHSIG=SIGTERM`; `run_logged` streams stdout/stderr live and polls for cancellation;
  `kill_tree` sends SIGTERM to the group and every descendant found in `/proc`, waits up to 600 ms, then SIGKILLs
  what remains and waits briefly for teardown. Covered by `kill_tree_tests` and
  `linux::tests::run_logged_streams_output_and_cancels_the_whole_command_tree`.
- **POSIX crash/fatal reports had no run-folder destination.** The POSIX signal handler wrote no file when
  `report_path` was null, and the fatal report defaulted beside the executable, which is read-only inside an
  AppImage/AppDir. `crash_install` now defaults to `<exe>_crash.txt` next to the executable (as on Windows) and
  falls back to `fefw_crash.txt` in the working folder when that path cannot be opened; the launcher writes
  `[fatal] report_path = <run folder>/fefw_fatal.txt` into `fefw.ini`. Covered by `posix_crash` tests and the
  run-configuration tests.
- **Packaged README named the wrong diagnostics folder.** `README-LINUX.txt` now explains `RECOMPLAUNCHER_DATA`
  (`{data}`), portable `data/` beside the launcher, and `~/.config/EmblemWeave` otherwise, with `play/fefw.log`,
  `play/fefw.ini` and `logs/dependencies.log` relative to it. Covered by the packaging test.
- **Follow-up audit fixes (`14aa02c7`).** A canceled or failed shader repair now removes its staging folders and
  never copies a partial module set into the live cache, and cancellation passes through without misleading
  recovery hints. `/proc` process-tree scanning is Linux-only with a non-Linux Unix fallback, the zombie-state
  helper is shared with the tests, and the Vulkan device-lost path falls back to `fefw_crash.txt` in the working
  folder when the executable-side path cannot be opened. The engine was rebuilt for the fallback; `--play` and
  unit tests passed again on the final artifacts.
- **PR integration.** PR #176 (wordmark pixel comparison), PR #174 (Game Setup language applied at launch through
  `tweaks.language`, later F1 changes kept) and PR #175 (blocked-hook callback keeps the on-screen keyboard
  responsive during guest waits) were reviewed, merged without conflicts and included in the rebuilt launcher and
  engine. The PR branches had no CI checks configured; their code was validated by the focused tests listed above.

Earlier rebuild records for commits `c8b7a3a3`, `84c7f583` and `da6e3a91` remain in the project history (staging
cleanup, `{data}/cache` shader paths, mounted/unpacked self-update guard, broken `SPIRV_VAL` fallback, development-only
rows and install lock).

## Limitations and what was not tested

- **No interactive gameplay** was played on this build. The `--play` probe proves engine boot, shader cache load,
  first frame, audio startup and the live-process attach/cheat probe; it injects no input. The fresh-data probe also
  ran the full ExeFS copy, shader corpus extraction, translation of 12,088 shaders and cache validation. Earlier
  gameplay records (2026-12-12 native Linux) belong to their own build.
- **Performance numbers are observations, not a controlled benchmark.** On this machine the prior release record
  listed a 5.98 s first frame on a prepared data folder; an earlier build of this pass measured 9.48 s cold and
  10.01 s warm (fps 22.1), and the final `14aa02c7` build measured a 5.76 s first frame with 6.9 fps reported by the
  probe on a fresh cold preparation (shader translation took 22.2 s from corpus to translated records). Run
  conditions (cold shader/pipeline caches, background load) were not controlled, so no speedup is claimed and no
  frame-pacing or CPU/GPU utilization benchmark was run. The measurable fixes in this build are
  correctness/robustness (missing hook-site validation, cancellation, crash-report destination) and a small
  package-size change from the updated launcher and engine.
- **GUI pages were not visually inspected this round** and no interactive build was started to click Cancel. The
  build-cancellation fix is verified by unit tests at the process/runner level; the GUI Cancel button wiring was not
  exercised end-to-end. The Requirements/update cards remain compiled and covered by unit and packaging tests, not
  by screenshots or click-through.
- **Crash and fatal report files were not induced in a full game run.** The default path, explicit path, empty-path
  disable, run-folder `report_path` and the device-lost fallback compile are covered by tests and the engine build,
  but no deliberate engine crash or Vulkan device loss was triggered in the packaged AppImage to observe a written
  `fefw_crash.txt` or `fefw_fatal.txt`.
- **System package installation that actually installs a package was not exercised** in this pass; no package was
  installed and no package-manager command was run as root. **No root access was used**; `pkexec` authorization
  behaviour on other desktops/polkit agents is unverified.
- **One machine, one GPU, one driver:** AMD Radeon RX 7900 XT (RADV NAVI31), Arch Linux, kernel/driver of
  2026-12-19. NVIDIA, Intel, other Mesa versions, Wayland vs X11 variations and Steam Deck hardware were not tested.
- **glibc 2.43 or newer is required** by this build (built on glibc 2.44); older distributions are not supported by
  this beta package. The AppImage does not bundle libc, Vulkan, audio or windowing libraries.
- **No RecompLauncher application was run.** Compatibility is checked by following the unpacked-execution guide and
  by running the AppImage, its unpacked `AppRun`, and a moved extracted folder with `RECOMPLAUNCHER=1` and
  `RECOMPLAUNCHER_DATA`. `recomplauncher.json` is validated by `check_release.py` tests and included at the AppDir
  root, release top and tarball root.
- **Prerelease update channel selection** is covered by unit tests and live metadata is untouched; the GitHub API was
  not mocked end-to-end in a running GUI this round. `v0.1.47` remains the latest stable release and the draft
  `v0.1.48` was not modified.
- **Tag vs assets:** the published tag `v0.1.48-beta.1` points to `7995180d` (initial release record) while the
  rebuilt assets and manifest name `14aa02c7`; the tag was left in place because published tags are not force-pushed.
- **PRs on GitHub:** after the local merges the three PRs have merge commits `d7932707`, `e09113a8` and
  `479a0299` on `main`; GitHub's own PR state follows the push of `main` (the PR branches had no CI checks).
- **Windows 0.1.48** is not built, published or implied by this prerelease.
