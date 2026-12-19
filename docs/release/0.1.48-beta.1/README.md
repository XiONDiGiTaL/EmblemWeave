# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, published 2026-12-19. This release does not replace stable `v0.1.47` and does not
publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1`
- Launcher and source commit: `84c7f5830c2df9fd900280efec780f70eca84cb8` (`main`, clean tree when packaged)
- Native engine: rebuilt from that commit's `engine/fefw-recomp` sources, 194,556,024 bytes, ELF x86-64 PIE,
  BuildID `ec21f60b3fb431973106cd3d52e242496aa32953`, SHA-256
  `4b3d55d732ae225af2a9759485f57c61637eb2ffa16d983c73f339714751a043`
- Release launcher: 68,339,016 bytes, SHA-256 `6f64c7ee742b1b57c699831aa17c808cc6a9acb571cf26c7dbdc1d6205c0fb7d`

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-Linux-x64.AppImage` | 207,989,240 | `2d0d88bf04aac0d5f8f93b3d3f83011a6a4b726bd73119a9d5f3ab9ca27bc992` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,300,619 | `e82f8ae7e3203a31643e51c417873f2b2533f658a18b6fe0f0db002e4eb441b5` |
| `release-manifest-linux.json` | 1,465 | `2ff0214a1e9313386e8db9f919a987600f8c6ecc953931c005fa5207897c5180` |
| `recomplauncher.json` | 3,892 | `fa6d83164db34b8d7a20a5e6027a64ebea7ea940a1c1cb26f88601445edd03ba` |

`SHA256SUMS` lists every uploaded asset, including the dependency documentation and this verification report.
`release-manifest-linux.json` pins both the tarball (`archive`) and AppImage (`appimage`), with the launcher commit and
the hashes of the bundled `libstdc++.so.6` and `libgcc_s.so.1`.

## Packaging and environment

- Built on Arch Linux x86-64 (16 cores), Rust 1.100.1, Python 3.14.10, clang 23.1.7, CMake 4.5.2, Ninja 1.13.2.
- Native engine build: `NX_BUILD`/`NX_GAME_BUILD` outside the checkout, `NX_JOBS=16`; ninja finished the lifted
  modules and the 673-step runtime/library build, exit 0. Engine `NEEDED`: `libm.so.6`, `libstdc++.so.6`,
  `libgcc_s.so.1`, `libc.so.6`. Highest symbol version required: `GLIBC_2.43` (matches `system.linux.glibc` in
  `recomplauncher.json`); max `GLIBCXX_3.4.35`, `CXXABI` unchanged from libstdc++.
- AppImage built with official `appimagetool` continuous build, SHA-256
  `e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03`, and official type-2 runtime, SHA-256
  `617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46`; both digests are pinned in
  `tools/package_appimage.py` and verified before execution.
- AppDir: launcher at `usr/bin/emblemweave`, root `AppRun` (executable) sets `APPDIR`, keeps `OWD`/`ARGV0`, unsets
  `APPIMAGE`, prepends `usr/lib` to `LD_LIBRARY_PATH`; root `recomplauncher.json`; `emblemweave.desktop` with
  `Exec=emblemweave %U`, `TryExec=emblemweave`, `Terminal=false`; `emblemweave.png` and `.DirIcon` relative links to
  `usr/share/icons/hicolor/256x256/apps/emblemweave.png`. Only `libstdc++.so.6` and `libgcc_s.so.1` are bundled.
  A scan refuses any absolute or escaping symlink in the AppDir.
- Tarball: 1,813 files, 221 folders; carries `recomplauncher.json`, `engine/fefw-recomp/wheels` with `SHA256SUMS`
  for capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0 (cp314), desktop files, `README-LINUX.txt`
  and the warm build trees under `engine/fefw-recomp`. `tools/verify_archive.py` passed against the launcher stamp.

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 (fixed the pre-existing `diagnostics.rs` format drift) |
| `cargo check -p emblemweave` / release build | exit 0; only the pre-existing warnings |
| `cargo test -p emblemweave --bin EmblemWeave -- dep_manager:: updater::` | 33 passed, 0 failed, 1 ignored |
| `cargo test -p emblemweave --bin EmblemWeave -- linux:: engine::tests::playtest` | 23 passed (plus earlier 33; focused suites only) |
| `python3 -m unittest tools.tests.test_package_appimage tools.tests.test_package_linux` | 17 passed |
| `python3 -m unittest tools.tests.test_check_linux_release` | 8 passed |
| `python3 -m unittest tools.tests.test_release_validation` | 35 passed |
| `python3 tools/check_release.py` | exit 0: public metadata agrees on 0.1.47 |
| `python3 tools/check_release.py --candidate --version 0.1.48-beta.1` | exit 0: candidate packable, public metadata still 0.1.47 |
| `python3 tools/package_linux.py --native ... --lifter-wheels ...` | exit 0; archive verified; manifest written |
| `python3 tools/package_appimage.py ... --manifest ...` | exit 0; extraction, `env -u APPIMAGE AppRun --version` from another cwd, and run after moving the extracted folder all verified |
| AppImage internal verification (`verify_appimage`) | `extracted_runs: true`, `appimage_unset: true`, `moved_folder_runs: true`, version `0.1.48-beta.1` |
| Direct FUSE mount run (`EmblemWeave-...AppImage --version`) | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)` |
| Unpacked AppRun, fresh data, offline bundled wheels install | exit 0; log: `bundled wheels: 4 file(s) verified against SHA256SUMS in .../wheels`; `{data}/tools/pyenv` imports all four |
| Tampered bundled wheel (`SHA256SUMS` hash zeroed, offline) | exit 1; message names the wheel, got and expected SHA-256; `{data}/tools` left with **0** entries (no `.pyenv-staging-*`) after the staging cleanup fix in `c8b7a3a3` |
| Tarball extraction + `env -u APPIMAGE EmblemWeave --version` + offline bundled wheels install | exit 0; wheels verified; `shader-translator` resolves to the extracted archive |
| Managed `spirv-tools` install (`--deps-install spirv-tools`, isolated `RECOMPLAUNCHER_DATA`) | exit 0; Arch package `spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst` downloaded, `pacman-key --verify` exit 0 (`Good signature from "Robin Candau <antiz@archlinux.org>"`), staged `spirv-val 2026.5` run, installed at `{data}/tools/spirv-tools/bin/spirv-val`, verified |
| PyPI fallback (`--deps-install python-packages` with no bundled wheels beside the workspace launcher) | exit 0; installed from PyPI over HTTPS; record shows capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0 |
| Failed repair rollback (sentinel in working pyenv, unreachable `PIP_INDEX_URL`) | exit 1; old `pyenv` intact (`SENTINEL` present, imports succeed); no staging leftovers; `pip` output in log |
| Offline fresh `python-packages` install (dead proxies) | exit 1; error summary and log written; `{data}/tools` left empty; `--deps-check` exits 1 |
| Managed download failure fallback (`HTTPS_PROXY=127.0.0.1:1`, `--deps-install spirv-tools`) | managed download failed, logged, tried system package through `/usr/bin/pkexec /usr/bin/pacman -S --needed --noconfirm spirv-tools`; package was already current, exit 0, verified 2026.5. No package was newly installed by this check |
| Optional validation layer (`--deps-install vulkan-validation-layer`) | exit 0; existing system layer already present, reported installed and verified |
| AppRun `--play --game /mnt/WD/FEFW --play-wait 70` via unpacked AppImage with `RECOMPLAUNCHER=1`, `RECOMPLAUNCHER_DATA=<tmp>` | exit 0, report `result=pass`, `alive=yes`, `attach=ok`, `host_import=available`, `cheat_write=yes` (wrote 999 and restored 0); 1 frame logged; engine log: RADV NAVI31, `nvn: shader cache .../rl-data/cache/shaders/spirv: 12088 records`, presentation fifo 60 fps pacing, host audio sink up, `first frame presented: 2560x1440 ... frame 1` at 12.4 s, no ` E [` lines |
| Cache location under RecompLauncher | `fefw.ini` now has `shader_cache = {data}/cache/shaders/spirv` and `bc7_cache = {data}/cache/bc7`; shader translation wrote `{data}/cache/shaders/spirv/results.tsv`; the engine read it (`12088 records`) |
| Terminal windows | No terminal emulator command exists in `apps/emblemweave/src` (no xterm/gnome-terminal/konsole; desktop entry `Terminal=false`); dependency, update and build child processes run directly with captured output |
| Engine process cleanup | The `--play` probe leaves the game running by design; the test engine process was stopped by PID after each probe and no leftover `fefw` process remained |

### Defects found and fixed during verification

1. **A refused bundled-wheel checksum left `.pyenv-staging-*` behind** because the verification error returned early
   before the staging cleanup branch. Commit `c8b7a3a3` adds a drop guard that removes the staging folder on every
   early return (Python and spirv-tools), checks the staged `spirv-val` minimum before swapping, and keeps the
   previous `spirv-tools` folder until the installed validator verifies. Re-tested through AppRun: refusal leaves
   `{data}/tools` with 0 entries.
2. **The native `fefw.ini` pointed `[nvn] shader_cache` at the install folder** even under RecompLauncher, so the
   first `--play` probe found no `results.tsv` in the bundle and reported `result=fail` (black picture, audio
   playing) while the translation had been written to `{data}/cache/shaders/spirv`. Commit `84c7f583` makes the
   native ini writers and the path reconciler use `linux::shader_paths`/`bc7_cache_dir`; the re-run through AppRun
   reports `result=pass`, the engine loads 12,088 shader records from `{data}/cache/shaders/spirv`, presents a
   2560x1440 frame, and audio comes up.

## Limitations and what was not tested

- **No interactive gameplay** was played on this beta build. The `--play` probe proves engine boot, shader cache
  load, first frame, audio startup and the live-process attach/cheat probe; it injects no input. Earlier gameplay
  records (2026-12-12 native Linux) belong to their own build.
- **GUI pages were not visually inspected this round.** The Linux Requirements page is compiled and covered by the
  release validation and unit tests, but no screenshot or click-through of the page was taken. Its layout and
  interaction should be checked on the desktop before relying on the visual result.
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
- **Windows 0.1.48** is not built, published or implied by this prerelease.
