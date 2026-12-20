# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, published 2026-12-19. This release does not replace stable `v0.1.47` and does not
publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1` -> `7995180dc331718bf22084011ccebf0c21f3648a` (initial release record; the tag is not moved)
- Current asset build, launcher and release-manifest source commit:
  `a27486f77fd337e46e66900f461f1365ece7b9ce` (`main`; parent `47dc008b`; clean working tree for the launcher's
  sources when packaged). This update-channel rebuild adds the `a27486f7` beta feed and saved-channel migration fix
  (`fix(updates): follow the GitHub releases feed on beta builds`), rebuilds both launchers, the staged folder,
  tarball, unpacked AppDir and AppImage, and refreshes `release-manifest-linux.json`, this report and
  `SHA256SUMS` under the same version and with the same engine. The tag stays on its earlier commit because
  published tags are not force-pushed. Earlier on 2026-12-19 the catalog rebuild (PR #13993) renamed the AppImage
  to `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage`, fixed the desktop entry, relinked the AppImage launcher for glibc
  2.30+, and passed the fifth appimage.github.io `/retest` (run `50541343815`) as `d441fee3...`; those packaging
  settings (pinned `appimagetool` and type-2 runtime, `Version=1.0`, glibc 2.30 launcher and the eight bundled X11
  keyboard libraries) are retained in this rebuild. The earlier update-guidance rebuild (`9cf67256`) repackaged the
  AppImage with updated `tools/package_appimage.py` (working-tree change) to embed AppImageUpdate update information
  and produce the `.zsync` sidecar; this rebuild keeps that metadata. The current AppImage is the `d66e...` file
  below.
- PR integration in this build: local merge commits `d7932707` (PR #176), `e09113a8` (PR #174) and `479a0299`
  (PR #175) are ancestors of `9cf67256` and `a27486f7`; `8dc6e64c` carries the main Linux audit fixes, `14aa02c7`
  the follow-up audit fixes, `7dabed7c` the launcher fixes found by the Linux CI test run, `9cf67256` the
  AppImage/AppDir update-guidance fixes, and `a27486f7` the beta releases-feed and saved-channel migration fix, all
  listed below.
- Native engine: unchanged from the prior rebuild, built from the current `engine/fefw-recomp` sources (including
  PR #174, PR #175, the POSIX crash-report change and the Vulkan device-lost fallback), 194,556,192 bytes, ELF
  x86-64 PIE, BuildID `07d21d1e846ed801b1c85c8ab71595513cb69005`, SHA-256
  `f54ea36ea5167dff9547aa4a5091c43c9a8cf2934dc27cad6a2d3a61e5c9c4d6`. `fefw.sites` (11,690 bytes, SHA-256
  `cd0c899d427be5ce60554e19f6be078ed015a29aedf20b8ffe71617ca40fb6ac`) ships beside it.
- Release launcher (staged folder and tarball): built normally from `a27486f7`, 68,393,240 bytes, SHA-256
  `f4610812cc4ac0febfe5efaa1aabdcbfb80e98c0fcde311b5d642bcda2b98892`.
- AppImage and AppDir launcher (relinked for glibc 2.30 compatibility, same `a27486f7` commit stamp): 68,399,712
  bytes, SHA-256 `5f6ede4dcb921ad90a47b5f3332fbb49458211e103bd66bf1cfa01896a20632c`, maximum required glibc symbol
  `GLIBC_2.30`.

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` | 207,247,864 | `d66e27fee99c5bc2ca6f5919d0021de749f0e4531d5b3a98f975288e21c9fc39` |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage.zsync` | 354,442 | `3bde7b2f215fb0fc4df75920db3b2ef21d81d18118c936a733b89bca3cfe882d` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,348,229 | `3c205324f5ccca0b42bd9bc49b1cf298b7bca86afa93ad7ed5a9b0681aa16861` |
| `release-manifest-linux.json` | 2,323 | `04a697b05e7717fd4a3f17726db2cbe94f30b9993aeb53508a08295ef8661c04` |
| `recomplauncher.json` | 3,889 | `711832653f0c345c1bf896100b5ac69c673643f00d2d2602f7446d1f2b7dd363` |

`SHA256SUMS` lists every uploaded asset except itself, including the AppImage `.zsync` sidecar, the dependency
documentation and this verification report. `release-manifest-linux.json` pins both the tarball (`archive`) and
AppImage (`appimage`), with the launcher commit `a27486f77fd337e46e66900f461f1365ece7b9ce`, the hashes of the eight
bundled X11 keyboard runtime libraries, the embedded `update_information`, and the `.zsync` name, size and SHA-256.
The `.zsync` file is generated locally beside the AppImage and must be uploaded to the GitHub release with it for
AppImageUpdate to find the update; no upload was done in this pass.

## Packaging and environment

- Built on Arch Linux x86-64 (16 cores), Rust 1.100.1, Python 3.14.10, clang 23.1.7, CMake 4.5.2, Ninja 1.13.2.
- Native engine build: configured from `engine/fefw-recomp/game-build/fefw` into
  `/home/xiondigital/ew-0147/build-fefw-0148/game` (outside the checkout) with clang/clang++, `-DFEFW_LIB_DIR` pointing
  at the lifted libraries in `/home/xiondigital/ew-0147/nx2`, `-DFEFW_CPU_VARIANT=fma`, `NXRT_BUILD_GFX=ON`,
  `NXRT_ASTC2BC7=ON`, NIS/MAKO/FSR2/DLSS/XeSS off, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, ccache wrappers. Ninja
  finished the 673-step runtime/library build, exit 0, plus a 4-step incremental rebuild of `vk_renderer.cpp` for
  commit `14aa02c7` (unchanged by the later launcher-only work in `7dabed7c`, `9cf67256` and `a27486f7`). Engine `NEEDED`: `libm.so.6`, `libstdc++.so.6`, `libgcc_s.so.1`, `libc.so.6`. The engine source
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
- Earlier AppImage catalog rebuild (PR #13993, commit `7dabed7c`): the AppDir was rebuilt from the existing staged release with the fixed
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
- Update-channel rebuild (`a27486f7`): the normal release launcher and the glibc-2.30 AppImage/AppDir launcher
  were built from the clean committed source and packaged with `package_linux.py` and `package_appimage.py` using
  the same engine, pinned `appimagetool`/type-2 runtime and `--runtime-libs /tmp/ew-extralibs/lib`. The refreshed
  `release-manifest-linux.json` names commit `a27486f7...` (`dirty: false`) with tarball SHA-256 `3c205324...` and
  AppImage SHA-256 `d66e27fe...`; the bundled library hashes are unchanged. The AppImage embeds
  `gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync` and its `.zsync`
  sidecar is 354,442 bytes, SHA-256 `3bde7b2f...`, with `Length` 207,247,864 and matching SHA-1
  `877a745f4de2a82fffc211559d873e1a99c0d477`. The manifest's `dirty: false` records the clean launcher source check;
  the AppImageUpdate work in `tools/package_appimage.py` and `tools/tests/test_package_appimage.py` remains an
  uncommitted working-tree change outside the launcher sources. The engine binary and `fefw.sites` are unchanged.
- Earlier update-guidance rebuild (`9cf67256`): the normal release launcher was built from the clean committed source and
  packaged with `package_linux.py` for the staged folder and tarball. The AppImage/AppDir launcher was built from
  the same commit with the existing Debian bullseye glibc 2.31 sysroot and packaged with `package_appimage.py`
  using the same pinned `appimagetool`, type-2 runtime and `--runtime-libs /tmp/ew-extralibs/lib`. The refreshed
  `release-manifest-linux.json` names commit `9cf67256...` (`dirty: false`) and the new tarball and AppImage hashes;
  the bundled library hashes are unchanged. The engine binary and `fefw.sites` are unchanged.
- Earlier update-guidance rebuild (`9cf67256`) AppImageUpdate metadata: `tools/package_appimage.py` now embeds
  `gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync` with `appimagetool -u`,
  runs the tool from the output folder so appimagetool writes the `.zsync` sidecar beside the AppImage, and verifies
  the ELF `.upd_info` string plus the `.zsync` filename, length, URL and SHA-1. The manifest records the update
  information and sidecar hash. The AppImage was rebuilt from the same staged launcher and engine: 207,211,000 bytes,
  SHA-256 `c510c557...`; the `.zsync` is 354,379 bytes, SHA-256 `63e4c2a9...`. `latest-all` lets this beta copy find
  newer betas and the stable release that replaces them. `--update-information ""` omits the feed.
- Tarball: 1,818 files, 222 directories inside the prefix; carries `recomplauncher.json`,
  `engine/fefw-recomp/wheels` with `SHA256SUMS` for capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.26.0
  (cp314), desktop files, `README-LINUX.txt` (diagnostics paths corrected for `RECOMPLAUNCHER_DATA` / `data/` /
  `~/.config/EmblemWeave`), `fefw.sites` beside the engine, the engine sources (including
  `runtime/tests/test_posix_crash.cpp`) and the build trees under `engine/fefw-recomp`. `tools/verify_archive.py`
  passed against the launcher stamp `a27486f77fd337e46e66900f461f1365ece7b9ce`, and packaging refuses a native package
  without the hook-site list.
  A fresh extracted copy becomes portable on first run (`portable.txt` and `data/` beside the launcher).

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 (rechecked on `a27486f7`) |
| Update-channel rebuild (`a27486f7`): normal launcher build | `cargo build -p emblemweave --release --bin EmblemWeave` exit 0; pre-existing warnings only; binary stamp `ew-build-commit:a27486f77fd337e46e66900f461f1365ece7b9ce`, 68,393,240 bytes, SHA-256 `f4610812cc4ac0febfe5efaa1aabdcbfb80e98c0fcde311b5d642bcda2b98892`; staged in the tarball and unpacked staged folder |
| Update-channel rebuild (`a27486f7`): AppImage/AppDir launcher build | `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/ew-link-oldglibc.sh cargo build -p emblemweave --release --bin EmblemWeave --target x86_64-unknown-linux-gnu` exit 0; binary stamp `a27486f7...`, 68,399,712 bytes, SHA-256 `5f6ede4dcb921ad90a47b5f3332fbb49458211e103bd66bf1cfa01896a20632c`, maximum undefined `GLIBC_2.30`; used in the AppDir and AppImage |
| Update-channel rebuild (`a27486f7`): focused launcher tests | `cargo test -p emblemweave --release --bin EmblemWeave update` 99 passed, 0 failed, 3 ignored (includes `config::tests::update_channel_defaults_to_the_build_channel_and_keeps_a_saved_choice` and `updater::tests::the_release_feed_respects_the_stable_and_beta_channels`); `config::tests::an_old_beta_config_moves_to_the_beta_channel_but_a_chosen_opt_out_is_kept` 1 passed; the release-feed channel test reran 1 passed |
| Update-channel rebuild (`a27486f7`): staged folder, tarball and manifest | `python3 tools/package_linux.py --version 0.1.48-beta.1 --launcher target/release/EmblemWeave --engine engine/fefw-recomp --native --lifter-wheels /home/xiondigital/ew-0147/wheels --out-dir target/pkg-linux --manifest target/pkg-linux/release-manifest-linux.json` exit 0; archive verified with 1,818 files; manifest written with commit `a27486f7...` (dirty false) and tarball SHA-256 `3c205324...`; `verify_archive.py --expect-commit a27486f7...` ok, 1,818 files in 223 folders, launcher built from `a27486f7...` |
| Update-channel rebuild (`a27486f7`): AppDir and AppImage | `python3 tools/package_linux.py --stage-only --version 0.1.48-beta.1 --launcher target/x86_64-unknown-linux-gnu/release/EmblemWeave --engine engine/fefw-recomp --native --lifter-wheels /home/xiondigital/ew-0147/wheels --out-dir target/ew-appimage-stage-a27486f7` exit 0, then `python3 tools/package_appimage.py --stage target/ew-appimage-stage-a27486f7/EmblemWeave-v0.1.48-beta.1-linux-x64 --version 0.1.48-beta.1 --out-dir target/pkg-linux --runtime-libs /tmp/ew-extralibs/lib --manifest target/pkg-linux/release-manifest-linux.json --appimagetool target/appimage-tools/appimagetool-x86_64.AppImage --runtime target/appimage-tools/runtime-x86_64` exit 0; internal check `{"extracted_runs": true, "version": "0.1.48-beta.1", "appimage_unset": true, "moved_folder_runs": true}`; final AppImage SHA-256 `d66e27fe...`, 207,247,864 bytes |
| Update-channel rebuild (`a27486f7`): release checks and metadata | `tools/check_linux_release.py --manifest target/pkg-linux/release-manifest-linux.json --archive EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz --sha256 3c205324... --commit a27486f7...` exit 0; `desktop-file-validate target/pkg-linux/EmblemWeave-v0.1.48-beta.1.AppDir/emblemweave.desktop` exit 0; AppDir and tarball `--version` printed `EmblemWeave 0.1.48-beta.1 (linux-x64)`, AppImage direct `--version` printed the same, AppDir launcher SHA-256 `5f6ede4d...`; engine `fefw` SHA-256 `f54ea36e...` and `fefw.sites` unchanged; `readelf -p .upd_info` shows `gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync`; `.zsync` is 354,442 bytes, SHA-256 `3bde7b2f...`, with `Filename` matching the AppImage, `Length` 207,247,864 and matching SHA-1; `python3 -m unittest tools.tests.test_package_appimage` 12/12 passed; `release_sums.py verify` passed after refresh |
| Update-channel rebuild (`a27486f7`): live GitHub feed and saved-channel migration GUI check | Packaged AppDir, AppImage and tarball launcher ran on local X11 with fresh XDG directories and `EMBLEMWAVE_RELEASES_API` unset (live GitHub releases API: `v0.1.48-beta.1` prerelease, `v0.1.47` stable, no `0.2.0`). Screenshots of About > Updates showed header `UPDATE latest`, `You are on the newest release`, `No newer release than this build was found (newest checked: v0.1.48-beta.1)`, no `0.2.0` update, and `Include beta and prerelease updates` on. A beta config saved with `"prerelease": false` and no `prerelease_chosen` marker (copied fixture, AppDir run) opened with the same result and toggle on, so it moved to the beta channel. Screenshot mode skips config writes and the exit save, so the copied fixture file still shows `"prerelease": false` and no marker afterward; persistence is covered by unit tests, not a normal GUI save/reload. Screenshots are under `/tmp/ew-live-a27486f7/`; the run did not click through other controls. |
| **Earlier update-guidance rebuild (`9cf67256`; kept as history)** | **The rows below record the earlier `9cf67256` update-guidance rebuild; current-artifact results are in the rows above.** |
| `cargo fmt --all -- --check` | exit 0 (rechecked on `9cf67256`) |
| Update-guidance rebuild (`9cf67256`): normal launcher build | `cargo build -p emblemweave --release --bin EmblemWeave` exit 0; pre-existing warnings only; binary stamp `ew-build-commit:9cf67256f8ab2b9e70fc6512074c774655fb114f`, 68,380,376 bytes, SHA-256 `7115dba5d7163889a010f2bc6fb763f57373015131a9681d38a599774a3f2c41`; staged in the tarball and unpacked staged folder |
| Update-guidance rebuild (`9cf67256`): AppImage/AppDir launcher build | `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/ew-link-oldglibc.sh cargo build -p emblemweave --release --bin EmblemWeave --target x86_64-unknown-linux-gnu` exit 0; binary stamp `9cf67256...`, 68,386,848 bytes, SHA-256 `6d496b91a37295aede9ff6eca0f20599c3a908725801f0fd7db61d4507df4324`, maximum undefined `GLIBC_2.30`; used in the AppDir and AppImage |
| Update-guidance rebuild (`9cf67256`): focused launcher tests | `cargo test -p emblemweave --release --bin EmblemWeave update` 94 passed, 0 failed, 3 ignored (includes `pages::setup::tests::an_unsupported_copy_is_not_told_to_use_in_place_update_controls`, `shell::tests::a_ready_update_chip_opens_the_about_update_card`, `tests::an_unsupported_copy_gets_a_plain_update_toast_without_the_install_action` and `tests::a_ready_update_toast_offers_install_only_with_an_asset_and_supported_install`); `every_shipped_catalog_covers_the_shared_ui` 1 passed |
| Update-guidance rebuild (`9cf67256`): staged folder, tarball and manifest | `python3 tools/package_linux.py --version 0.1.48-beta.1 --launcher target/release/EmblemWeave --engine engine/fefw-recomp --native --lifter-wheels /home/xiondigital/ew-0147/wheels --out-dir target/pkg-linux` exit 0; archive verified with 1,818 files; manifest written with commit `9cf67256...` (dirty false) and tarball SHA-256 `463d4af5...`; `verify_archive.py --expect-commit 9cf67256...` ok, 1,818 files in 223 folders, launcher built from `9cf67256...` |
| Update-guidance rebuild (`9cf67256`): AppDir and AppImage | `python3 tools/package_appimage.py --stage target/ew-appimage-stage-9cf67256 --version 0.1.48-beta.1 --out-dir target/pkg-linux --runtime-libs /tmp/ew-extralibs/lib --manifest target/pkg-linux/release-manifest-linux.json --appimagetool target/appimage-tools/appimagetool-x86_64.AppImage --runtime target/appimage-tools/runtime-x86_64` exit 0; internal check `{"extracted_runs": true, "version": "0.1.48-beta.1", "appimage_unset": true, "moved_folder_runs": true}`; final AppImage SHA-256 `88f432f6...`, 207,211,000 bytes |
| Update-guidance rebuild (`9cf67256`): release checks and metadata | `tools/check_linux_release.py --manifest target/pkg-linux/release-manifest-linux.json --archive EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz --sha256 463d4af5... --commit 9cf67256...` exit 0; `desktop-file-validate target/pkg-linux/EmblemWeave-v0.1.48-beta.1.AppDir/emblemweave.desktop` exit 0; extracted AppImage moved folder `AppRun --version` printed `EmblemWeave 0.1.48-beta.1 (linux-x64)`, launcher SHA-256 `6d496b91...`, engine `fefw` SHA-256 `f54ea36e...` and `fefw.sites` present; `release_sums.py verify` passed after refresh |
| AppImageUpdate metadata rebuild (`9cf67256` launcher): package, ELF and sidecar | `python3 tools/package_appimage.py --stage ... --version 0.1.48-beta.1 --out-dir target/pkg-linux --runtime-libs /tmp/ew-extralibs/lib --manifest target/pkg-linux/release-manifest-linux.json --appimagetool ... --runtime ...` exit 0; internal check `{"extracted_runs": true, "version": "0.1.48-beta.1", "appimage_unset": true, "moved_folder_runs": true}`; `readelf -p .upd_info` shows `gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync`; `.zsync` is 354,379 bytes, SHA-256 `63e4c2a9...`, with `Filename` matching the AppImage, `Length` 207,211,000 and matching SHA-1; `python3 -m unittest tools.tests.test_package_appimage` 12/12 passed (includes update-information, ELF reader, zsync sidecar and manifest tests); `release_sums.py verify` passed with 7 entries |
| Update-guidance rebuild (`9cf67256`): live GUI check on mounted AppImage and unpacked AppDir | Both launched on local X11 with fresh XDG directories and a local mock release API (`EMBLEMWAVE_RELEASES_API`, fake test tag `v0.2.0`, not a real release; recognized `-linux-x64.tar.gz` asset). Overview showed the ready `UPDATE v0.2.0` chip; the 5-second toast read `EmblemWeave v0.2.0 is available; open About > Updates to update this copy` with no `Update now` action. A synthetic X11 click on the UPDATE chip opened About (ABOUT highlighted) on both copies. The click opened About at its top; the Updates card below was not scrolled into view. This was a mock feed, not the live GitHub API; screenshots are under `/tmp/ew-verify-9cf/` |
| `cargo clippy -p emblemweave --all-targets --locked -- -D clippy::suspicious -D clippy::perf` | exit 0 after fixing the two clippy errors (`large_enum_variant` on the mods `Step` payload, `double_ended_iterator_last` in `vk_layer_download`) |
| **Earlier build checks (before the `9cf67256` update-guidance rebuild; kept as history)** | **The rows below record the earlier `7dabed7c` rebuild and checks; current-artifact results are in the rows above.** |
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

### Defects found and fixed in this build (`8dc6e64c`, `14aa02c7`, `7dabed7c`, `9cf67256` and `a27486f7`)

- **Beta builds stayed on the stable release and kept an old stable-looking saved setting (`a27486f7`).** A
  prerelease build now follows the GitHub releases list by default: it can see newer betas and the stable release
  that replaces them, while stable builds request only the latest stable release. A stable-only release list is
  filtered out for beta builds, and a saved config from an earlier beta with `prerelease: false` and no
  `prerelease_chosen` marker is migrated once to the beta channel; a saved toggle choice after that is kept.
  Covered by `config::tests::update_channel_defaults_to_the_build_channel_and_keeps_a_saved_choice`,
  `config::tests::an_old_beta_config_moves_to_the_beta_channel_but_a_chosen_opt_out_is_kept`,
  `updater::tests::the_release_feed_respects_the_stable_and_beta_channels`, and the live packaged GUI check above.

- **Update guidance on AppImage and AppDir copies (`9cf67256`).** On a mounted AppImage or unpacked AppDir, the
  in-place updater cannot replace the running copy. The ready-update toast now reads `EmblemWeave <version> is
  available; open About > Updates to update this copy` and has no `Update now` action for these copies; the UPDATE
  chip opens About; and Game Setup explains that this copy cannot update itself in place and points to
  About > Updates for the manual download. The same guidance applies to installs without a matching release asset.
  Unit tests cover the chip target, toast policy, Game Setup guidance and all nine locale catalogs; live X11 checks
  on the rebuilt AppImage and unpacked AppDir confirmed the toast and About navigation.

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
- **Light mode default was not added.** The appimage.github.io bot suggested a light default when the system is not
  dark. All six schemes in `theme.rs` are dark palettes (`apply()` always sets `dark_mode = true`) and there is no
  light palette or logo colourway. Adding one needs a new design, not a packaging change; the launcher keeps XiØN as
  its default. AppImageUpdate metadata was added instead; it needs the `.zsync` asset uploaded with the GitHub
  release, and no live AppImageUpdate request against GitHub was run in this pass.
- **GUI click-through was limited to the update views.** On 2026-12-20 the packaged `a27486f7` AppDir, AppImage and
  tarball launcher were run on local X11 against the live GitHub releases API with fresh XDG directories, and
  screenshots of About > Updates confirmed no `0.2.0` update and newest checked `v0.1.48-beta.1`; the AppDir run
  with an old beta config confirmed the one-time move to the beta channel (beta toggle on). On 2026-12-19 the
  rebuilt mounted AppImage and unpacked AppDir were also run with a mock release feed (fake test tag `v0.2.0`, not a
  real release) where Overview showed the ready UPDATE chip and toast and a synthetic X11 click on the chip opened
  About on both. Other GUI pages, the Cancel button wiring and full interactive gameplay were not exercised
  end-to-end; those remain covered by unit and packaging tests where noted.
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
- **Prerelease update channel selection and live feed:** unit tests cover channel defaults, stable-only
  filtering, prerelease ordering and the one-time old-beta migration. The packaged `a27486f7` AppDir, AppImage and
  tarball launcher were run against the live GitHub releases API with `EMBLEMWAVE_RELEASES_API` unset and fresh XDG
  directories; About > Updates reported newest checked `v0.1.48-beta.1` and no `0.2.0` update. Screenshot mode
  writes no config and skips the exit save, so the migrated fixture (`"prerelease": false`, no marker) was observed
  in memory only; a normal-run save/reload through the packaged GUI was not exercised. Live release metadata was not
  modified. `v0.1.47` remains the latest stable release and the draft `v0.1.48` was not modified.
- **Tag vs assets:** the published tag `v0.1.48-beta.1` points to `7995180d` (initial release record) while the
  rebuilt assets and manifest name `a27486f7`; the tag was left in place because published tags are not force-pushed.
  The `a27486f7` rebuild commit is local in this checkout and was not pushed; CI was not run on it, so the checks
  listed for this rebuild were run locally.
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
