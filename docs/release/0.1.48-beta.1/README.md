# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, published 2026-12-19. This release does not replace stable `v0.1.47` and does not
publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1` -> `7995180dc331718bf22084011ccebf0c21f3648a` (initial release record; the tag is not moved)
- Rebuilt assets, launcher and release manifest source commit: `da6e3a91d4bad929d7d35bef334a6973d369aa03`
  (`main`, clean tree when packaged). The assets were rebuilt after an audit and re-uploaded with the same asset names
  and version; the tag stays on the earlier commit because published tags are not force-pushed.
- Native engine: rebuilt from the tag's `engine/fefw-recomp` sources (unchanged since the tag), 194,556,024 bytes,
  ELF x86-64 PIE, BuildID `ec21f60b3fb431973106cd3d52e242496aa32953`, SHA-256
  `4b3d55d732ae225af2a9759485f57c61637eb2ffa16d983c73f339714751a043`
- Release launcher: built from `da6e3a91`, 68,350,864 bytes, SHA-256
  `d7f9a8a75423c039b8f37a9f55142720773d7d3dcab2b78655cd6fba22674d0b`

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-Linux-x64.AppImage` | 208,001,528 | `bdcec94a74e23ff49ff3c834beb1c9c78c6a53d1ed30bd03f2e87661fc4ae790` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,320,550 | `058caf2686c84be55b3b743b863c01c3e8e8217051ceb9d06efaade1a8e79a16` |
| `release-manifest-linux.json` | 1,465 | `51b3cd111f8c6f803cca53ccc1488182782c55baa1f5760532b4bcf004fad60f` |
| `recomplauncher.json` | 3,892 | `fa6d83164db34b8d7a20a5e6027a64ebea7ea940a1c1cb26f88601445edd03ba` |

`SHA256SUMS` lists every uploaded asset, including the dependency documentation and this verification report.
`release-manifest-linux.json` pins both the tarball (`archive`) and AppImage (`appimage`), with the launcher commit
`da6e3a91d4bad929d7d35bef334a6973d369aa03` and the hashes of the bundled `libstdc++.so.6` and `libgcc_s.so.1`.

## Packaging and environment

- Built on Arch Linux x86-64 (16 cores), Rust 1.100.1, Python 3.14.10, clang 23.1.7, CMake 4.5.2, Ninja 1.13.2.
- Native engine build: `NX_BUILD`/`NX_GAME_BUILD` outside the checkout, `NX_JOBS=16`; ninja finished the lifted
  modules and the 673-step runtime/library build, exit 0. Engine `NEEDED`: `libm.so.6`, `libstdc++.so.6`,
  `libgcc_s.so.1`, `libc.so.6`. Highest symbol version required: `GLIBC_2.43` (matches `system.linux.glibc` in
  `recomplauncher.json`); max `GLIBCXX_3.4.35`, `CXXABI` unchanged from libstdc++. The engine binary is byte-identical
  to the first build of this release because no engine source changed after the tag.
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
  A scan refuses any absolute or escaping symlink in the AppDir.
- Tarball: 1,814 files, 222 directories inside the prefix; carries `recomplauncher.json`,
  `engine/fefw-recomp/wheels` with `SHA256SUMS` for capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0
  (cp314), desktop files, `README-LINUX.txt` and the warm build trees under `engine/fefw-recomp`.
  `tools/verify_archive.py` passed against the launcher stamp `da6e3a91d4bad929d7d35bef334a6973d369aa03`.
  A fresh extracted copy becomes portable on first run (`portable.txt` and `data/` beside the launcher).

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo build -p emblemweave --release --bin EmblemWeave` | exit 0; only the pre-existing warnings; binary stamp `ew-build-commit:da6e3a91d4bad929d7d35bef334a6973d369aa03` |
| `cargo test -p emblemweave --bin EmblemWeave -- dep_manager:: updater::` | 36 passed, 0 failed, 1 ignored |
| `cargo test -p emblemweave --bin EmblemWeave -- linux:: engine::tests::playtest` | 23 passed (focused suites only) |
| `python3 -m unittest tools.tests.test_package_appimage tools.tests.test_package_linux tools.tests.test_check_linux_release tools.tests.test_release_validation` | 61 passed, 0 failed |
| `python3 tools/check_release.py` | exit 0: published release metadata agrees on 0.1.47 (v0.1.47); 0.1.48-beta.1 is unreleased development |
| `python3 tools/check_release.py --candidate --version 0.1.48-beta.1` | exit 0: candidate packable, public metadata still 0.1.47 |
| `python3 tools/package_linux.py --native ... --lifter-wheels ...` | exit 0; archive verified; manifest written with commit `da6e3a91` and tarball SHA-256 `058caf26...` |
| `python3 tools/package_appimage.py ... --manifest ...` | exit 0; extraction, `env -u APPIMAGE AppRun --version` from another cwd, and run after moving the extracted folder all verified; AppImage SHA-256 `bdcec94a...` |
| AppImage internal verification (`verify_appimage`) | `extracted_runs: true`, `appimage_unset: true`, `moved_folder_runs: true`, version `0.1.48-beta.1` |
| Direct FUSE mount run (`EmblemWeave-...AppImage --version`) | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)` |
| Extracted AppRun marker | packaged `AppRun` contains the `EMBLEMWAVE_APPIMAGE_MOUNTED` lines; shell test `test_apprun_marks_a_mounted_launch_and_hides_appimage_from_the_app` passes (marker set and `APPIMAGE` hidden from the app when `APPIMAGE` is set; neither when unset) |
| Unpacked AppRun, fresh data, offline bundled wheels install | exit 0; log: `bundled wheels: 4 file(s) verified against SHA256SUMS in /tmp/ew-final2/appdir/engine/fefw-recomp/wheels`; `{data}/tools/pyenv` created; installed and verified `capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0` |
| Tampered bundled wheel (`SHA256SUMS` hash changed, final AppRun) | exit 1; message names `capstone-5.0.9-...whl` with its computed and pinned SHA-256; `{data}/tools` left with **0** pyenv or staging entries |
| Final tarball extraction + `EmblemWeave --version` + offline bundled wheels install | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)`; launcher stamp `da6e3a91...`; log under the adopted `data/logs/dependencies.log`: `bundled wheels: 4 file(s) verified against SHA256SUMS`; `data/tools/pyenv` created |
| Managed `spirv-tools` install on the final artifact (`--deps-install spirv-tools`, isolated `RECOMPLAUNCHER_DATA`) | exit 0; Arch package `spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst` cached under `{data}/cache/deps/...`, `pacman-key --verify: exit 0` (`Good signature from "Robin Candau <antiz@archlinux.org>"`), `staged spirv-val version: 2026.5`, installed and verified (`SPIRV-Tools v2026.5`) |
| Optional validation layer on the final artifact (`--deps-install vulkan-validation-layer`) | exit 0; existing system layer already present, reported installed and verified |
| Broken `SPIRV_VAL=/definitely/missing` with a working managed validator in `{data}/tools/spirv-tools` | `--deps-json` through the final AppRun lists 15 rows; `spirv-tools` is `Installed`, action `Repair`, path `{data}/tools/spirv-tools/bin/spirv-val`, detail says `ignored broken override: SPIRV_VAL is set to /definitely/missing...`; debug binary built from `da6e3a91` reports `--deps-check` exit 0 |
| Development-only rows (final AppRun) | 15 rows total; `Development only` rows: `git` Installed, `rust` Incomplete (`cargo at /home/xiondigital/.cargo/bin/cargo printed no readable version: error: rustup could not choose a version of cargo...` in the isolated test HOME), `dotnet` Missing, `unicorn` Missing; all have install method `manual` and an empty action (no button) |
| Cross-process install lock (debug binary built from `da6e3a91`) | with `{data}/tools/.install.lock` held by a live PID, `--deps-install python-packages` exits 1 with `Another EmblemWeave dependency operation is already running (lock file .../tools/.install.lock). Wait for it to finish before starting another.`; lock stays held and no staging folder is created. Unit test also covers release cleanup and takeover of a lock whose PID is gone (`u32::MAX`) |
| AppRun `--play --game /mnt/WD/FEFW --play-wait 70` via final unpacked AppDir with `RECOMPLAUNCHER=1`, `RECOMPLAUNCHER_DATA=<tmp>` | exit 0, report `result=pass`, `alive=yes`, `frames_logged=1`, `fps=5.9`, `waited_seconds=8`, `attach=ok`, `host_import=available`, `host_import_note=AMD Radeon RX 7900 XT (RADV NAVI31)...`, `cheat_write=yes` (wrote 999 and restored 0); engine log: RADV NAVI31 Vulkan 1.4.363 driver 26.3.2, `nvn: shader cache /tmp/ew-final2/data-play/cache/shaders/spirv: 12088 records`, `first frame presented: 2560x1440, format 44, present mode fifo, frame 1` at 5.98 s, `audren: audio renderer manager up (host sink, 2 channels)`, **0** ` E [` lines |
| Engine process cleanup | The engine PID from the `--play` probe ignored SIGTERM (`the game keeps running`), so it was killed with `kill -9` by PID; `pgrep -f '[f]efw --ini'` then counted 0 leftover engine processes |
| Terminal windows | No terminal emulator command exists in `apps/emblemweave/src` (no xterm/gnome-terminal/konsole; desktop entry `Terminal=false`); dependency, update and build child processes run directly with captured output |
| Earlier checks on unchanged paths (launcher commit `84c7f583`, before the tag) | PyPI fallback without bundled wheels exit 0; failed repair kept the sentinel `pyenv` and removed staging; offline install with dead proxies exited 1 and left `{data}/tools` empty; managed-download failure fell back to `/usr/bin/pkexec /usr/bin/pacman -S --needed --noconfirm spirv-tools` (package already current, exit 0); `fefw.ini` cache paths under `{data}/cache` |

### Defects found and fixed during verification

1. **A refused bundled-wheel checksum left `.pyenv-staging-*` behind** because the verification error returned early
   before the staging cleanup branch. Commit `c8b7a3a3` adds a drop guard that removes the staging folder on every
   early return (Python and spirv-tools), checks the staged `spirv-val` minimum before swapping, and keeps the
   previous `spirv-tools` folder until the installed validator verifies. Re-tested through AppRun: refusal leaves
   no pyenv or staging folder.
2. **The native `fefw.ini` pointed `[nvn] shader_cache` at the install folder** even under RecompLauncher, so the
   first `--play` probe found no `results.tsv` in the bundle and reported `result=fail` (black picture, audio
   playing) while the translation had been written to `{data}/cache/shaders/spirv`. Commit `84c7f583` makes the
   native ini writers and the path reconciler use `linux::shader_paths`/`bc7_cache_dir`; the re-run through AppRun
   reports `result=pass` and the engine loads 12,088 shader records from `{data}/cache/shaders/spirv`.
3. **Audit fixes in `da6e3a91` (assets rebuilt and re-uploaded):**
   - `AppRun` unset `APPIMAGE` before the launcher could see it, so the mounted-AppImage self-update guard was dead,
     and an unpacked AppDir could try to update into the AppDir layout. `AppRun` now records a mount marker before it
     clears `APPIMAGE`; `updater::install_supported()` and the desktop-entry install guard return false for both a
     mounted AppImage and an unpacked AppDir layout (`running_appimage()`, `unpacked_appimage_layout()`,
     `appdir_launcher_layout()`), showing the releases page instead. Unit tests cover both layouts and the AppRun
     shell test covers the marker. The tarball and ordinary independent installs keep the in-place updater.
   - A broken `SPIRV_VAL`/`NXRT_SPIRV_VAL` override used to return `Incomplete` before other candidates were checked,
     so **Install All Required** could reinstall the managed validator and the row stayed broken. `detect_spirv` now
     records the broken override, skips it, evaluates valid override, managed, `VULKAN_SDK` and PATH candidates,
     prefers the first working validator over an older one, reports `Outdated` when no working validator exists, and
     keeps the broken override text in the row detail and resolution. Tested with `SPIRV_VAL=/definitely/missing`
     plus a working managed validator (above).
   - `Development only` was defined but unused by the inventory. Four real manual rows were added: Git, Rust toolchain
     (`cargo`, `rustc`), .NET SDK 10 (minimum 10) and Unicorn Engine (Python); detected on PATH/Python and shown under
     **Development-only tools**; the launcher never installs, updates or requires them.
   - Cross-process concurrent installs were possible. `InstallLock` now holds `{data}/tools/.install.lock` (PID inside,
     `create_new`) for `start_install` and CLI `--deps-install`; a second launcher window or CLI run is refused, and a
     lock whose owning process is gone is removed and taken over. Unit test and live CLI refusal check pass.
   - Documentation no longer claims every row has an action button: missing/outdated/broken installable rows show
     Install/Update/Repair, a working managed row offers Repair, satisfied system rows and manual rows show none;
     every row has **View diagnostic details**. The earlier claim that the unpacked AppDir self-updates was removed
     from the changelog and Linux docs.

## Limitations and what was not tested

- **No interactive gameplay** was played on this beta build. The `--play` probe proves engine boot, shader cache
  load, first frame, audio startup and the live-process attach/cheat probe; it injects no input. Earlier gameplay
  records (2026-12-12 native Linux) belong to their own build.
- **GUI pages were not visually inspected this round.** The Linux Requirements page and the update/desktop-entry
  cards are compiled and covered by unit tests and packaging shell tests, but no screenshot or click-through of the
  page was taken. In particular, the mounted-AppImage and unpacked-AppDir self-update refusal is verified by unit
  tests and the AppRun shell test, not by observing the update card or clicking it. Layout and interaction should be
  checked on the desktop before relying on the visual result.
- **System package installation that actually installs a package was not exercised.** The polkit path ran once as
  the fallback after a simulated download failure, but the host package was already current. No package was newly
  installed and no package-manager command was run as root directly.
- **No root access used**; `pkexec` authorization behaviour on other desktops/polkit agents is unverified.
- **One machine, one GPU, one driver:** AMD Radeon RX 7900 XT (RADV NAVI31), Arch Linux, kernel/driver of
  2026-12-19. NVIDIA, Intel, other Mesa versions, Wayland vs X11 variations and Steam Deck hardware were not tested.
- **glibc 2.43 or newer is required** by this build (built on glibc 2.44); older distributions are not supported by
  this beta package. The AppImage does not bundle libc, Vulkan, audio or windowing libraries.
- **No RecompLauncher application was run.** Compatibility is checked by following the unpacked-execution guide and
  by running the AppImage, its unpacked `AppRun`, and a moved extracted folder with `RECOMPLAUNCHER=1` and
  `RECOMPLAUNCHER_DATA`. `recomplauncher.json` is validated by `check_release.py` tests and included at the AppDir
  root, release top and tarball root.
- **Prerelease update channel selection** is covered by unit tests (`is_newer_than`, `latest_for_channel`,
  `newest_from_list_json`) and live metadata is untouched; the GitHub API was not mocked end-to-end in a running
  GUI this round. `v0.1.47` remains the latest stable release and the draft `v0.1.48` was not modified.
- **Tag vs assets:** the published tag `v0.1.48-beta.1` points to `7995180d` (initial release record) while the
  rebuilt assets and manifest name `da6e3a91`; the tag was left in place because published tags are not force-pushed.
- **Windows 0.1.48** is not built, published or implied by this prerelease.
