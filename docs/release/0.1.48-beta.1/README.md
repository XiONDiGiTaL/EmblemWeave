# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, published 2026-12-19. This release does not replace stable `v0.1.47` and does not
publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1` -> `7995180dc331718bf22084011ccebf0c21f3648a` (initial release record; the tag is not moved)
- Current asset build, launcher and release-manifest source commit:
  `7dabed7c45c7d595aec5867e032e21ea762c8f11` (`main`; clean working tree for the launcher's sources when packaged).
  The assets were rebuilt and re-uploaded with the same version; the tag stays on the earlier commit because
  published tags are not force-pushed. On 2026-12-19 after the appimage.github.io catalog test (PR #13993), the
  AppImage was rebuilt and re-uploaded as `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` (the old `-Linux-x64` asset
  was removed): the desktop entry now uses `Version=1.0` (`desktop-file-validate` 0.26 rejected `Version=1.5`), the
  launcher was relinked against a glibc 2.31 sysroot so it needs only `GLIBC_2.30` instead of `GLIBC_2.43`, and
  `recomplauncher.json` names the new AppImage. A first retest then failed at startup because the bundled Arch
  `libgcc_s.so.1` required `GLIBC_ABI_DT_RELR` (glibc 2.36+), which Ubuntu 22.04's glibc 2.35 lacks; the AppImage
  was repacked again without bundling `libgcc_s.so.1`. A second retest then failed because Ubuntu 22.04 has no
  `libxkbcommon-x11`; `tools/package_appimage.py` now accepts `--runtime-libs DIR`, and the rebuild bundles Debian
  bullseye copies of `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libxcb-xkb.so.1`, `libxcb.so.1`, `libXau.so.6`,
  `libXdmcp.so.6`, `libbsd.so.0` and `libmd.so.0`. A third retest reached OpenGL setup but Mesa's software driver
  could not load because the bundled Arch `libstdc++.so.6` requires `GLIBC_2.38`; the final rebuild bundles no host
  runtime library and leaves `libstdc++.so.6` to the host, like `libgcc_s.so.1`. A fourth `/retest` of the
  `a4b5e594...` AppImage passed (run `50540582362`; labels `screenshot-ok` and `auto-discovered`). After an audit
  removed dead host-library bundling code and the unused `usr/lib/x86_64-linux-gnu` AppRun search path, the
  AppImage was repacked as `d441fee3...`; a fifth `/retest` of this final AppImage passed (run `50541343815`). The
  tarball, engine and manifest archive pin are unchanged.
- PR integration in this build: local merge commits `d7932707` (PR #176), `e09113a8` (PR #174) and `479a0299`
  (PR #175) are ancestors of `7dabed7c`; `8dc6e64c` carries the main Linux audit fixes, `14aa02c7` the follow-up
  audit fixes and `7dabed7c` the launcher fixes found by the Linux CI test run, all listed below.
- Native engine: rebuilt from the current `engine/fefw-recomp` sources (including PR #174, PR #175, the POSIX
  crash-report change and the Vulkan device-lost fallback), 194,556,192 bytes, ELF x86-64 PIE, BuildID
  `07d21d1e846ed801b1c85c8ab71595513cb69005`, SHA-256
  `f54ea36ea5167dff9547aa4a5091c43c9a8cf2934dc27cad6a2d3a61e5c9c4d6`. `fefw.sites` (11,690 bytes, SHA-256
  `cd0c899d427be5ce60554e19f6be078ed015a29aedf20b8ffe71617ca40fb6ac`) ships beside it.
- Release launcher (tarball): built from `7dabed7c`, 68,371,608 bytes, SHA-256
  `2568dbc215c42bf700a18e8853519a66917dbdfa2cc16b5ad881f025a65affb1`.
- AppImage launcher (relinked for the catalog test, same `7dabed7c` commit stamp): 68,372,416 bytes, SHA-256
  `b0a30387efbf170f214187e3e859e92aac7b352ed584fc032027813bfcc59f81`, maximum required glibc symbol
  `GLIBC_2.30`.

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` | 207,231,480 | `d441fee3895c16cb4983e680a9429871d508b4462ee976c649161fe4c31bc441` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,336,374 | `3319ed5fae724ac49b1af831e1f3526c5bdf6090c7063c64366402b48e0feda5` |
| `release-manifest-linux.json` | 2,012 | `7bf0f9fe521beee4b04b5715824150aec45bdd6476131bd4361011af63851ae9` |
| `recomplauncher.json` | 3,889 | `711832653f0c345c1bf896100b5ac69c673643f00d2d2602f7446d1f2b7dd363` |

`SHA256SUMS` lists every uploaded asset except itself, including the dependency documentation and this verification
report. `release-manifest-linux.json` pins both the tarball (`archive`) and AppImage (`appimage`), with the launcher
commit `7dabed7c45c7d595aec5867e032e21ea762c8f11` and the hashes of the eight bundled X11 keyboard runtime
libraries.

## Packaging and environment

- Built on Arch Linux x86-64 (16 cores), Rust 1.100.1, Python 3.14.10, clang 23.1.7, CMake 4.5.2, Ninja 1.13.2.
- Native engine build: configured from `engine/fefw-recomp/game-build/fefw` into
  `/home/xiondigital/ew-0147/build-fefw-0148/game` (outside the checkout) with clang/clang++, `-DFEFW_LIB_DIR` pointing
  at the lifted libraries in `/home/xiondigital/ew-0147/nx2`, `-DFEFW_CPU_VARIANT=fma`, `NXRT_BUILD_GFX=ON`,
  `NXRT_ASTC2BC7=ON`, NIS/MAKO/FSR2/DLSS/XeSS off, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, ccache wrappers. Ninja
  finished the 673-step runtime/library build, exit 0, plus a 4-step incremental rebuild of `vk_renderer.cpp` for
  commit `14aa02c7` (unchanged by the launcher-only `7dabed7c`). Engine `NEEDED`: `libm.so.6`, `libstdc++.so.6`, `libgcc_s.so.1`, `libc.so.6`. The engine source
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
  root `recomplauncher.json`; `emblemweave.desktop` with `Version=1.0`, `Exec=emblemweave %U`,
  `TryExec=emblemweave`, `Terminal=false`; `emblemweave.png` and `.DirIcon` relative links to
  `usr/share/icons/hicolor/256x256/apps/emblemweave.png`. Only the X11 keyboard runtime libraries are bundled;
  `libstdc++.so.6`, `libgcc_s.so.1` and the other runtime libraries come from the host. A scan refuses any absolute
  or escaping symlink in the AppDir. The engine tree in the AppDir includes `fefw.sites` next to `fefw`.
- AppImage catalog rebuild (PR #13993): the AppDir was rebuilt from the existing staged release with the fixed
  desktop entry and the relinked launcher, the AppImage was repacked with the same pinned `appimagetool` and
  type-2 runtime, and `recomplauncher.json` was updated to `EmblemWeave-x86_64.AppImage`. The AppImage is now
  named `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` per the catalog naming rule (no `Linux` in the AppImage file
  name). The launcher was built from a detached `7dabed7c` worktree with a Debian bullseye glibc 2.31 sysroot
  (`libc6`, `libc6-dev`, `libgcc-s1` 2.31/10.2.1) and `clang --sysroot` + `lld`; the build stamp is still
  `ew-build-commit:7dabed7c45c7d595aec5867e032e21ea762c8f11`. The embedded desktop entry and the AppDir/desktop
  file use `Version=1.0`. After the first `/retest` showed a startup error from the bundled Arch `libgcc_s.so.1`
  (`GLIBC_ABI_DT_RELR` not found on glibc 2.35), `libgcc_s.so.1` was removed from the bundle and the AppImage was
  repacked without it. After a second `/retest` failed on the missing `libxkbcommon-x11.so`, the `--runtime-libs`
  option was added and the AppImage was built with the Debian bullseye X11 keyboard libraries from
  `/tmp/ew-extralibs/lib` (extracted from `libxkbcommon0`, `libxkbcommon-x11-0`, `libxcb1`, `libxcb-xkb1`, `libxau6`,
  `libxdmcp6`, `libbsd0` and `libmd0` 1.0.3/1.14/1.0.9/1.1.2/0.11.3/1.0.3 packages; maximum required glibc symbol
  `GLIBC_2.25`). After a third `/retest` failed with `libGL error: MESA-LOADER: failed to open swrast` because the
  bundled Arch `libstdc++.so.6` requires `GLIBC_2.38`, `BUNDLED_LIBS` became empty and the final AppImage was
  repacked with only the eight X11 keyboard runtime libraries. The engine needs glibc 2.43, so hosts that can run
  it supply a matching `libstdc++.so.6`. An audit then removed the empty `BUNDLED_LIBS`/`ALLOWED_BUNDLED`
  host-library code, the `ldd`-based helper and two tautological tests, and dropped the unused
  `usr/lib/x86_64-linux-gnu` entry from AppRun's `LD_LIBRARY_PATH`; the AppImage was repacked with the same size
  and SHA-256 `d441fee3...`. The tarball and engine were not rebuilt.
- Tarball: 1,818 files, 222 directories inside the prefix; carries `recomplauncher.json`,
  `engine/fefw-recomp/wheels` with `SHA256SUMS` for capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0
  (cp314), desktop files, `README-LINUX.txt` (diagnostics paths corrected for `RECOMPLAUNCHER_DATA` / `data/` /
  `~/.config/EmblemWeave`), `fefw.sites` beside the engine, the engine sources (including
  `runtime/tests/test_posix_crash.cpp`) and the build trees under `engine/fefw-recomp`. `tools/verify_archive.py`
  passed against the launcher stamp `7dabed7c45c7d595aec5867e032e21ea762c8f11`, and packaging refuses a native package
  without the hook-site list.
  A fresh extracted copy becomes portable on first run (`portable.txt` and `data/` beside the launcher).

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy -p emblemweave --all-targets --locked -- -D clippy::suspicious -D clippy::perf` | exit 0 after fixing the two clippy errors (`large_enum_variant` on the mods `Step` payload, `double_ended_iterator_last` in `vk_layer_download`) |
| `cargo build -p emblemweave --release --bin EmblemWeave` | exit 0; pre-existing warnings only; binary stamp `ew-build-commit:7dabed7c45c7d595aec5867e032e21ea762c8f11`, 68,371,608 bytes, SHA-256 `2568dbc215c42bf700a18e8853519a66917dbdfa2cc16b5ad881f025a65affb1` |
| Full `cargo test -p emblemweave --release --bin EmblemWeave` | 1,380+ passed; the Linux CI failures were fixed and rerun with the focused tests below. In this local checkout the two `pages::trinity` tests fail only because the separate Trinity checkout is absent; the earlier CI run showed those two passing. |
| Focused launcher tests (`build_notes::tests::the_running_launcher_finds_its_own_shipped_notes`, `engine::tests::stale_paths_from_a_moved_install_are_repaired_before_play`, `engine::tests::valid_custom_paths_are_preserved_while_stale_paths_are_repaired`) | 1/1, 1/1 and 1/1 passed after `7dabed7c` |
| Runtime tests against the merged runtime (`kernel_wait_hook`, `play_fastboot`, `play_config`) | `kernel_wait_hook` 3/3 passed; `play_fastboot` 4/4 passed (including new `language_names_and_codes`) after rebuilding `nxrt_gfx_tests` from the final `14aa02c7` runtime; `play_config` 105/105 passed |
| Runtime POSIX crash tests (`nxrt_tests posix_crash`) | 3/3 passed: default path ends in `_crash.txt` next to the test executable, explicit path kept, empty path disables the file |
| `cargo test -p emblemweave --release --bin EmblemWeave kill_tree_tests` | 1/1 passed; cancellation stopped the shell and its background `sleep` grandchild within the test deadline |
| `cargo test -p emblemweave --release --bin EmblemWeave linux::tests` | 24/24 passed, including live-output cancellation of `run_logged` and the run-configuration files (fresh and rewritten) carrying `[fatal] report_path` |
| `cargo test ... engine::tests::the_ini_points_at` and `engine::tests::play_applies_game_setup_language_and_respects_later_f1_changes` | 2/2 and 1/1 passed |
| `python3 -m unittest tools.tests.test_package_linux` | 11/11 passed, including the new hook-site-list test (fallback from `recomp/games/fefw/main.sites`, preference for release `fefw.sites`, refusal when neither exists, README `data/` text) |
| `python3 -m unittest tools.tests.test_package_appimage tools.tests.test_branding_assets tools.tests.test_release_validation tools.tests.test_check_linux_release` | 58/58 passed (branding test from PR #176 passes against the existing PNG) |
| `python3 tools/check_release.py` and `--candidate --version 0.1.48-beta.1` | both exit 0; public metadata agrees on 0.1.47, candidate 0.1.48-beta.1 packable |
| `python3 tools/package_linux.py --native ... --lifter-wheels ...` | exit 0; archive verified with 1,818 files; manifest written with commit `7dabed7c` (clean) and tarball SHA-256 `3319ed5f...`; verify_archive required `fefw.sites` |
| `python3 tools/package_appimage.py ... --manifest ... --runtime-libs /tmp/ew-extralibs/lib` (catalog rebuild) | exit 0; internal check `extracted_runs: true`, `appimage_unset: true`, `moved_folder_runs: true`, version `0.1.48-beta.1`; final AppImage SHA-256 `d441fee3...`; earlier rebuilds were `a4b5e594...`, `678f025c...`, `55dfaf3b...` and `4b7f2a6d...`, old pre-rebuild AppImage `cc64d448...` |
| appimage.github.io retest of the `4b7f2a6d...` rebuild | desktop-file-validate and AppImage name checks passed; the launcher then exited because the bundled Arch `libgcc_s.so.1` required `GLIBC_ABI_DT_RELR` (glibc 2.36+), which Ubuntu 22.04's glibc 2.35 lacks; fixed by not bundling `libgcc_s.so.1` |
| appimage.github.io retest of the `55dfaf3b...` rebuild | launcher started under glibc 2.35, then panicked with `Library libxkbcommon-x11.so could not be loaded` because Ubuntu 22.04 has no `libxkbcommon-x11`; fixed by bundling the eight X11 keyboard runtime libraries with `--runtime-libs` |
| appimage.github.io retest of the `678f025c...` rebuild | launcher started and reached GLX setup, then `libGL error: MESA-LOADER: failed to open swrast` / `Error: Glutin(... GLXBadFBConfig)` because the bundled Arch `libstdc++.so.6` requires `GLIBC_2.38`, which Ubuntu 22.04's glibc 2.35 lacks; fixed by not bundling `libstdc++.so.6` |
| appimage.github.io retest of the `a4b5e594...` rebuild | run `50540582362` passed; PR labels `screenshot-ok`, `auto-discovered`; bot posted `Test passed` with the screenshot and noted the AppImage uses the system C library (references glibc 2.43); optional suggestions: light default theme, update information |
| appimage.github.io retest of the final `d441fee3...` rebuild | run `50541343815` passed; PR labels `screenshot-ok`, `auto-discovered` |
| Direct FUSE AppImage run (`EmblemWeave-...x86_64.AppImage --version`) | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)` (before the rebuild: `EmblemWeave-...Linux-x64.AppImage`, also exit 0) |
| AppImage extraction and moved folder | AppImage `--appimage-extract` exit 0; extracted folder moved to `/tmp/ew-post-final/moved-appdir`; `AppRun --version` run from `/tmp` with `APPIMAGE` unset printed `EmblemWeave 0.1.48-beta.1 (linux-x64)`; `fefw` and `fefw.sites` present under the AppDir engine release folder |
| `desktop-file-validate` (0.29 and Ubuntu 22.04's 0.26) on `packaging/linux/emblemweave.desktop` and the extracted AppImage entry | both exit 0 after changing `Version=1.5` to `Version=1.0`; 0.26 had rejected the old file with `value "1.5" for key "Version" ... is not a known version` |
| appimage.github.io `code/appdir-lint.sh` on the final AppDir with the 0.26 validator | exit 0, `Lint found no fatal issues`; only warnings for the icon MIME check, no appdata file and `Blacklisted file libxcb.so.1 found` |
| appimage.github.io `code/check-name.sh --appimage EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` | no `Linux` warning and no output (the old `-Linux-x64.AppImage` name triggered the warning) |
| Rebuilt AppImage launcher glibc requirement | `objdump -T` max undefined `GLIBC_2.30` (was `GLIBC_2.43`); `--version` exit 0 with the native glibc 2.44 loader and with the Debian bullseye glibc 2.31 loader; the engine `fefw` still needs `GLIBC_2.43`; the eight bundled X11 keyboard libraries require `GLIBC_2.25` or older; extracted AppImage libs match the AppDir hashes |
| Final AppImage screenshot mode on local X11 (`--page Overview --screenshot ...`) | exit 0; PNG 624,880 bytes; `--version` exit 0 under the native loader and the Debian bullseye glibc 2.31 loader |
| Unpacked moved AppRun, fresh `RECOMPLAUNCHER_DATA`, offline bundled wheels install | exit 0; log: `bundled wheels: 4 file(s) verified against SHA256SUMS in /tmp/ew-post-final/moved-appdir/engine/fefw-recomp/wheels`; `{data}/tools/pyenv` created; `verified: Python packages (capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0)` |
| Tarball extraction + `EmblemWeave --version` + offline bundled wheels install | exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)`; fresh copy adopted `data/` beside the launcher; `bundled wheels: 4 file(s) verified against SHA256SUMS`; `data/tools/pyenv` created and packages verified |
| Managed `spirv-tools` install on the final artifact (`--deps-install spirv-tools`, fresh `{data}`) | exit 0; Arch package `spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst` cached under `{data}/cache/deps/...`; `pacman-key --verify: exit 0` (`gpg: Good signature from "Robin Candau <antiz@archlinux.org>" [full]`); `staged spirv-val version: 2026.5`; installed and verified `SPIRV-Tools v2026.5 v2026.5-0-g340b4c41f` |
| Broken `SPIRV_VAL=/definitely/missing` with a working managed validator in `{data}/tools/spirv-tools` | `--deps-json` through the final AppRun lists 15 rows; `spirv-tools` is installed, action `Repair`, path `{data}/tools/spirv-tools/bin/spirv-val`, detail `spirv-val 2026.5 (launcher-managed) ... ignored broken override: SPIRV_VAL is set to /definitely/missing...`; development-only rows (`git`, `rust`, `dotnet`, `unicorn`) use `install_method: manual` with an empty action |
| Fresh-data `--play` probe on `14aa02c7` (same engine binary as the final assets) | Preparation created `{data}/tools/pyenv`, copied ExeFS, extracted the shader corpus, translated 12,088 shaders in 22.2 s and validated the cache, then the engine started. Report: `result=pass`, `alive=yes`, `frames_logged=1`, `fps=6.9`, `waited_seconds=8`, `attach=ok`, `host_import=available`, `cheat_write=yes`. Engine log: RADV NAVI31, Vulkan 1.4.363, driver 26.3.2; `nvn: shader cache .../cache/shaders/spirv: 12088 records`; **`mods: this build's hook sites: 129 (fefw.sites)`**; **`frame-rate fixes ([fefw] frame_fixes = 1): 61 hooks, 62 sites checked`** with **no** `no fefw.sites` warning; `audren: audio renderer manager up (host sink, 2 channels)`; `first frame presented: 2560x1440, format 44, present mode fifo, frame 1` at 5.76 s; **0** ` E [` lines; run config contains `[fatal] report_path = {data}/play/fefw_fatal.txt` |
| Final `7dabed7c` artifact warm `--play` probe on prepared `RECOMPLAUNCHER_DATA` (new AppDir extracted into the same path) | `result=pass`, `alive=yes`, `frames_logged=1`, `fps=5.8`, `waited_seconds=8`, `attach=ok`, `host_import=available`, `cheat_write=yes`; `nvn: shader cache ...: 12088 records`; `mods: this build's hook sites: 129 (fefw.sites)`; `frame-rate fixes ... 61 hooks, 62 sites checked`; no `no fefw.sites` warning; audio up; first frame 2560x1440 at 6.66 s; **0** ` E [` lines; run config contains `[fatal] report_path = {data}/play/fefw_fatal.txt` |
| Engine process cleanup | The `--play` engine ignored SIGTERM and was killed by PID with SIGKILL; `pgrep -f '[f]efw --ini'` then counted 0 leftover engine processes |
| Terminal windows | No terminal emulator command exists in `apps/emblemweave/src` (no `xterm`/`gnome-terminal`/`konsole`); packaged desktop entry has `Terminal=false`; dependency, update and build child processes run directly with captured output |
| Earlier checks on unchanged paths (launcher commits `84c7f583`, `da6e3a91`, before this build) | Tampered bundled wheel refused with no staging left; offline install with dead proxies left `{data}/tools` empty; failed repair kept the previous `pyenv`; AppImage mounted/unpacked self-update guard covered by unit and shell tests; install lock refusal verified live; no package was installed as root |

### Defects found and fixed in this build (`8dc6e64c`, `14aa02c7` and `7dabed7c`)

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
- **Launcher fixes found by the CI test run (`7dabed7c`).** The rebuild-notes comparison now accepts prerelease
  changelog versions (`0.1.48-beta.1`), so the running launcher finds its shipped notes. Outside RecompLauncher,
  `reconcile_run_paths` keeps a valid custom `shader_cache`/`bc7_cache` and repairs only stale paths (under
  RecompLauncher the cache paths are still pointed at the launcher-owned `{data}/cache`). The two clippy `perf`
  errors were fixed by boxing the large `Step::Choose` payload and using `next_back()`. Covered by the focused
  launcher tests and the clippy run.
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
  10.01 s warm (fps 22.1), the `14aa02c7` build (same engine as the final assets) measured a 5.76 s first frame with
  6.9 fps on a fresh cold preparation (shader translation took 22.2 s from corpus to translated records), and the
  final `7dabed7c` warm probe measured a 6.66 s first frame with 5.8 fps. Run conditions (cold shader/pipeline
  caches, background load) were not controlled, so no speedup is claimed and no frame-pacing or CPU/GPU utilization
  benchmark was run. The measurable fixes in this build are correctness/robustness (missing hook-site validation,
  cancellation, crash-report destination, valid custom Linux cache preservation, prerelease changelog lookup) and
  a small package-size change from the updated launcher and engine.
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
- **glibc 2.43 or newer is required to play** by this build (the engine was built on glibc 2.44); older
  distributions cannot start the game. The rebuilt AppImage launcher itself is linked for glibc 2.30+ so the
  appimage.github.io catalog test (Ubuntu 22.04, glibc 2.35) can start it, but no full game run was made on an older
  glibc. The AppImage does not bundle libc, `libstdc++.so.6`, `libgcc_s.so.1`, Vulkan, audio or general windowing
  libraries; it bundles only the X11 keyboard runtime libraries.
- **No RecompLauncher application was run.** Compatibility is checked by following the unpacked-execution guide and
  by running the AppImage, its unpacked `AppRun`, and a moved extracted folder with `RECOMPLAUNCHER=1` and
  `RECOMPLAUNCHER_DATA`. `recomplauncher.json` is validated by `check_release.py` tests and included at the AppDir
  root, release top and tarball root.
- **Prerelease update channel selection** is covered by unit tests and live metadata is untouched; the GitHub API was
  not mocked end-to-end in a running GUI this round. `v0.1.47` remains the latest stable release and the draft
  `v0.1.48` was not modified.
- **Tag vs assets:** the published tag `v0.1.48-beta.1` points to `7995180d` (initial release record) while the
  rebuilt assets and manifest name `7dabed7c`; the tag was left in place because published tags are not force-pushed.
- **PRs on GitHub:** the three PRs are merged on GitHub with merge commits `d7932707`, `e09113a8` and `479a0299`
  after `main` was pushed (the PR branches had no CI checks).
- **CI on the pushed commits:** on `7dabed7c`, `Linux native build checks` passed (including the full
  `cargo test -p emblemweave` and release launcher build) and `Lint` passed. `Launcher Rust tests` still fails only
  on two pre-existing Windows `vk_layer_download` path-separator tests (1,356 passed). `Release validation` was not
  run for that launcher-only push, but on the previous push (`13feb590`) it failed because
  `tools/package_release.ps1` rejects the prerelease version `0.1.48-beta.1` ("is not major.minor.patch"), a
  pre-existing Windows prerelease packaging limitation. `Engine Windows (ASTC2BC7)` passed on `13feb590`, which
  contains the engine changes.
- **Windows 0.1.48** is not built, published or implied by this prerelease.
