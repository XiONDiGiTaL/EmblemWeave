# EmblemWeave 0.1.48-beta.1 release record

Linux x86-64 **prerelease (beta)**, first published 2026-12-19; catalog portability rebuild published 2026-12-20.
This release does not replace stable `v0.1.47` and does not publish or draft Windows `0.1.48`.

- Tag: `v0.1.48-beta.1` -> `7995180dc331718bf22084011ccebf0c21f3648a` (the published tag is not moved).
- Current asset build, launcher and release-manifest source commit:
  `feeba3bc095b408639d4a24184577550fa64dfce` (`main`; parent `69760ac1`; clean working tree for the launcher's
  sources when packaged). The fix commits are `b3232d07` (system appearance and Light scheme), `69760ac1` (Trinity
  Core and metadata for glibc 2.35) and `feeba3bc` (AppImageUpdate information and dependency docs), merged with
  `origin/main` as `6752779c` without rewriting history. Earlier history for `a27486f7`, `9cf67256`, `7dabed7c` and
  the initial tag is summarised below.
- Native engine: built in a clean Ubuntu 22.04.5 (jammy, glibc 2.35) rootfs with clang 14, CMake 3.31.6 and Ninja
  from the current `engine/fefw-recomp` sources (including PR #174, PR #175, the POSIX crash-report change and the
  Vulkan device-lost fallback): 194,465,176 bytes, ELF x86-64 PIE, BuildID
  `cd23d2d1ec23baaafaa622e91084e697dc4d5be6`, SHA-256
  `e0b0793efcf764cb689015088014d42aa6e4d3e213e5616902d35407a962ccdf`; maximum `GLIBC_2.35` and `GLIBCXX_3.4.30`;
  `NEEDED` `libm.so.6`, `libstdc++.so.6`, `libgcc_s.so.1`, `libc.so.6`. `fefw.sites` (11,690 bytes, SHA-256
  `cd0c899d427be5ce60554e19f6be078ed015a29aedf20b8ffe71617ca40fb6ac`) ships beside it.
- Trinity Core: rebuilt in jammy from `XiONDiGiTaL/Trinity` commit
  `b717aa58d5793d0391eb5c21db5c7440f1bf4881` (version 0.3.0, ABI 1): 291,512 bytes, SHA-256
  `38cb4ec1e75e34f5e1989af3e65923aea39b94d47fcff0a8422d4f0ac8956554`; maximum `GLIBC_2.34` and
  `GLIBCXX_3.4.29`; exports the bundled `main` capabilities (`nxp.notice`, `nxp.graphics`).
- Single packaged launcher (staged folder, tarball, AppDir and AppImage): built from `feeba3bc` with the Debian
  bullseye glibc 2.31 sysroot and lld: 68,267,712 bytes, SHA-256
  `b5d765a91106a0a29903305c02143008b536cd669c9c85075bb90dc75d8f214c`, stamp
  `ew-build-commit:feeba3bc095b408639d4a24184577550fa64dfce`, maximum required glibc symbol `GLIBC_2.30`.

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` | 207,432,184 | `22c450b74a4a72b172e1eac41034a2207caf4c6b708cc22f18b9fee8277fc0bc` |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage.zsync` | 354,757 | `c42c22476fc73e9d65e07f030282b0d7b82eea115840a89dd269a3046c307d5d` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,522,464 | `70978a428484c613a6bfaca606a4ceb94588ce9d4027378427792418447bffd1` |
| `release-manifest-linux.json` | 2,323 | `eed3387e844bd8c2300202392cbbbc43f9d26362e31d7fcdf8e78e97c7429276` |
| `recomplauncher.json` | 3,889 | `5d56b6fa1e925957cab6bb71cbe5012ea225898a789aeb532ec5d8449c52afa2` |
| `EmblemWeave-v0.1.48-beta.1-Linux-Install-and-Dependencies.md` | 15,260 | `3a54cd06a41d544ad02297ca444a5389a7182a53fa85342726b9c0042681532e` |

Release URL: `https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.48-beta.1/`. The downloaded
published AppImage and `.zsync` were byte-identical to the local build and their GitHub asset digests match the
hashes above. `.zsync` records `Filename` and `URL` `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage`, `Length`
207,432,184 and SHA-1 `5de2611d737ab2d97a1c8f048fc242c65813e058`. The AppImage embeds
`gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync`; `SHA256SUMS` lists
every uploaded asset except itself (including the verification report and this Linux dependency document).
`release-manifest-linux.json` pins the tarball, AppImage, engine/Trinity metadata, the eight bundled X11/XKB runtime
library hashes (including the general `libxcb.so.1` client library they depend on), the update information and the
`.zsync` name, size and SHA-256. `recomplauncher.json` declares
`system.linux.glibc = "2.35"`.

## Catalog PR #13993 and fixes in this rebuild

The catalog PR was open, not draft and mergeable clean (`discover/EmblemWeave`, head `7b6b974a`) with labels
`screenshot-ok` and `auto-discovered`. Earlier automated runs passed on an older AppImage (`d441fee3...`) but the
latest passing log still reported `references glibc 2.43` and optionally suggested a light default theme and
AppImage update information. Those were the remaining technical findings, not merge blockers in the PR entry:
the entry points at the canonical GitHub release, so the corrected assets are picked up by `/retest`.

This rebuild resolves them:

- **glibc 2.35 baseline.** The engine and Trinity Core had been built on Arch Linux with glibc 2.43/2.44; the
  tarball launcher was also a native Arch build requiring `GLIBC_2.43`. The engine and Trinity Core are now built in
  Ubuntu 22.04 (glibc 2.35), and the same glibc-2.30 launcher is packaged in the staged folder, tarball, AppDir and
  AppImage. No glibc, `libstdc++.so.6`, `libgcc_s.so.1`, GPU, audio or general windowing library is bundled.
- **Light scheme and desktop appearance detection.** Fresh configurations follow the desktop's light/dark
  preference through `GTK_THEME`, the freedesktop.org portal, KDE `kdeglobals`, GNOME/Cinnamon/MATE gsettings,
  Xfce, LXQt, GTK settings files, then `COLORFGBG`, with Light as the fallback. Choosing a scheme in Appearance saves
  an explicit choice; old configs missing `theme_follows_system` keep their saved theme.
- **AppImageUpdate metadata.** The AppImage embeds `gh-releases-zsync` update information and the `.zsync` sidecar is
  published beside it. `appimageupdatetool` `--describe` resolved the sidecar URL, `--check-for-update` reported the
  published copy up to date (exit 0), and an update of a corrupted copy fetched 4,096 bytes, verified the checksum
  and restored the published SHA-256.
- **Link-visible metadata and documentation.** `recomplauncher.json`, `docs/LINUX_DEPENDENCIES.md` (also uploaded
  as the Linux-Install-and-Dependencies asset), `README-LINUX.txt`, the Requirements page and the Linux docs now
  state the glibc 2.35 requirement.

## Packaging and environment

- Engine and Trinity Core were built in a clean Ubuntu 22.04.5 rootfs (`target/compat/jammy-rootfs`) via bwrap with
  clang 14, CMake 3.31.6, Ninja, Mesa 23.2.1 and the SDL/X11/Wayland/audio runtime dependencies. The engine was
  configured with `NXRT_BUILD_GAMES=ON`, `NXRT_PLATFORM_ONLY=OFF`, `NXRT_BUILD_GFX=ON`, `NXRT_ASTC2BC7=ON`,
  `NXRT_PCH=ON`, `FEFW_LIB_DIR=/nx2`, `FEFW_CPU_VARIANT=fma`, tests off, Dav1d/libvpx and optional upscalers off.
- The launcher was built with
  `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/ew-link-oldglibc.sh cargo build -p emblemweave --release --bin EmblemWeave --target x86_64-unknown-linux-gnu`
  (Debian bullseye sysroot, clang, lld). `tools/package_linux.py` staged the folder and built the tarball from that
  launcher with the new engine, Trinity Core, metadata and docs. `tools/package_appimage.py` then built the AppDir,
  AppImage and `.zsync` from the same staged folder, pinned `appimagetool`/type-2 runtime and
  `/tmp/ew-extralibs/lib`; it verified `extracted_runs`, `appimage_unset` and `moved_folder_runs`. Packaging used
  `TMPDIR=target/tmp` because the host `/tmp` tmpfs was nearly full.
- AppDir layout: launcher at `usr/bin/emblemweave`, root `AppRun` (executable) setting `APPDIR`, keeping
  `OWD`/`ARGV0`, recording `EMBLEMWAVE_APPIMAGE_MOUNTED=1` before unsetting `APPIMAGE`, prepending `usr/lib` to
  `LD_LIBRARY_PATH`, and starting `usr/bin/emblemweave`; root `recomplauncher.json`; `emblemweave.desktop` with
  `Version=1.0`, `Exec=emblemweave %U`, `TryExec=emblemweave`, `Terminal=false`; relative `emblemweave.png` and
  `.DirIcon` links; eight Debian bullseye X11/XKB runtime libraries in `usr/lib`, including the general
  `libxcb.so.1` client library they depend on (maximum `GLIBC_2.25`). All AppDir links are relative and stay inside
  the AppDir.
- ELF audit of all 15 ELF files in the AppDir: **no ELF above `GLIBC_2.35`**. Engine `GLIBC_2.35`/`GLIBCXX_3.4.30`;
  Trinity `GLIBC_2.34`/`GLIBCXX_3.4.29`; launcher `GLIBC_2.30`; `spirv_harness` `GLIBC_2.27`/`GLIBCXX_3.4.22`;
  bundled X11/XKB runtime libraries (including `libxcb.so.1`) at most `GLIBC_2.25`.
- Tarball: 1,818 files in 222 directories inside the prefix, built from the same launcher/engine/Trinity and
  source tree; `tools/verify_archive.py` reported `ok, 1818 files in 223 folders, launcher built from
  feeba3bc095b408639d4a24184577550fa64dfce`.

## Checks run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 on `feeba3bc` |
| Focused launcher tests on the final source | `cargo test -p emblemweave --release --bin EmblemWeave <filter>`: `theme::tests` 10 passed, `config::tests` 18 passed, `pages::appearance::tests` 5 passed, `logo::tests` 4 passed; 0 failed (session output; no test log file was saved) |
| Full debug test run before formatting | 1,401 passed, 5 failed, 28 ignored. The five failures were local-environment/concurrency only: two `pages::trinity` tests require a separate `TRINITY_ROOT` checkout, two `engine::tests` token races under concurrent `XDG_CONFIG_HOME` changes, and `vk_layer_download::tests::arch_signature_check_forces_c_locale` hit `ETXTBSY`; no theme/config test failed. |
| Packaging and branding tests | `python3 -m unittest tools.tests.test_package_appimage tools.tests.test_package_linux` 23/23 passed (run with `TMPDIR=target/tmp`); `tools.tests.test_branding_assets` 7/7 passed; `tools/check_linux_release.py` on the final manifest/archive/commit exit 0; `release_sums.py verify` passed |
| Desktop entry validation | `desktop-file-validate` 0.29 on the host and 0.26 in jammy on the AppDir `emblemweave.desktop`: exit 0 |
| AppImage metadata and sidecar | `readelf -p .upd_info` shows the `gh-releases-zsync` string; `.zsync` `Filename`/`URL`/`Length`/`SHA-1` match the AppImage; manifest and `recomplauncher.json` declare glibc 2.35; `package_appimage.py` internal check `{"extracted_runs": true, "appimage_unset": true, "moved_folder_runs": true}` |
| Clean Ubuntu 22.04.5 offline session | bwrap rootfs with `--unshare-net` (no network, no session D-Bus, no tray), Xvfb 1440×900 + Openbox, Mesa 23.2.1 llvmpipe OpenGL 4.5 and Vulkan 1.3.255 (llvmpipe). Direct FUSE mount was blocked by `/dev/fuse` permission in the user namespace, so the published AppImage was run through its official runtime `APPIMAGE_EXTRACT_AND_RUN=1`; extracted/moved `AppRun` was tested separately, and the catalog retest launched the published AppImage on Ubuntu 22.04. |
| Published AppImage version and dependency inventory (offline) | `--version` exit 0, `EmblemWeave 0.1.48-beta.1 (linux-x64)`; `--deps-json` exit 0, 15 rows, 9 installed |
| Main window and Game Setup (offline, no tray) | Normal run rendered the main window under Xvfb/Openbox; `--page Overview --screenshot` exit 0 (1440×900 PNG, mean 0.9204, light fallback); `--page "Game Setup" --screenshot` re-run in the same clean jammy environment: exit 0, `target/clean-test/out/published-game-setup.png` (1440×900, mean 0.94142, 594,210 bytes, SHA-256 `8904b49a86317159aaf7c7ab223c86880c3a52a9a965f6234a0c2384197c01c4`, empty log); the earlier unsaved 0.9561 figure is superseded |
| Theme detection live checks | Fresh home: light fallback mean 0.9204; KDE `kdeglobals` `ColorScheme=BreezeDark` mean 0.0760; `GTK_THEME=Adwaita:dark` mean 0.0760; `GTK_THEME=Adwaita` mean 0.9204; all screenshots 1440×900 and exit 0 |
| XDG profile config save, restart and explicit preference (published AppImage) | Fresh profile: normal run exit 0 saved `$XDG_CONFIG_HOME/EmblemWeave/config.json` with `theme=light`, `theme_follows_system=true`; restart exit 0 loaded the same; KDE dark profile saved `theme=xion`, `theme_follows_system=true`; old config with explicit `theme=light` and no `theme_follows_system` under KDE dark took the light screenshot (mean 0.9204), exited 0 and saved `theme=light`, `theme_follows_system=false` |
| RecompLauncher unpacked execution (published AppImage) | `--appimage-extract` exit 0, folder moved, `AppRun --version` with `RECOMPLAUNCHER=1`, `RECOMPLAUNCHER_DATA=/state/cases/rl/data` exit 0 and `APPIMAGE` unset; Overview screenshot exit 0 (mean 0.9205); normal run exit 0; `config.json`, logs and `tools/trinity-compat/trinity-compat` created under `{data}`; 0 files created or changed inside the moved AppDir; `recomplauncher.json` has `start.program` list starting with `EmblemWeave-x86_64.AppImage` and glibc 2.35; `AppRun` executable |
| Tarball in clean jammy | `--version` exit 0; Overview screenshot exit 0 (mean 0.9204); normal run exit 0 created `portable.txt` and `data/config.json` beside the launcher with `theme=light`, `theme_follows_system=true` |
| Engine in the packaged environment | `fefw --list-gpus` exit 0: `GPU 0 llvmpipe (LLVM 15.0.7, 256 bits) cpu 33565380608`. Windowed run (`--window --max-seconds 1`, llvmpipe): saved log shows `gfx: GPU 0 llvmpipe ... Vulkan 1.3.255`, `gfx: device ready ... window surface`, `boot: NVN back end running on llvmpipe ... (window)`, `play: play mode started (window, overlay on ...)`; the log and stdout then end with `boot: module file .../game/dump/exefs/rtld not found`, because the packaged sample ExeFS is not a complete user dump and no full RomFS is shipped. The earlier harness's `engine_window_exit=127` in `full-suite.log` came from running `timeout` on a shell function, not from the engine, so no reliable engine exit code was recorded; the direct run was not repeated. No guest frame or gameplay is claimed. |
| AppImageUpdate CLI against the published release | `appimageupdatetool-x86_64.AppImage` version 2.0.0-alpha-1-20251018 (SHA-256 `8d17a50e2f7502edacab48216d1b491de3669935858591ea0026cc2db375967c`): `--describe` exit 0, resolved `https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.48-beta.1/EmblemWeave-v0.1.48-beta.1-x86_64.AppImage.zsync`; `--check-for-update` on the published copy exit 0 (up to date); corrupted copy (one byte flipped at offset 150,000,000): check exit 1 changes available, `-O` update exit 0, `zsync2: checksum matches OK`, fetched 4,096 bytes using 207,429,632 local bytes and restored SHA-256 `22c450b7...` (the tool prints `Validation warning: AppImage not signed`; the AppImage is not GPG-signed) |
| Published artifact download verification | `curl` from the release URL returned byte-identical AppImage, `.zsync` and tarball matching local hashes and GitHub asset digests above |
| appimage.github.io catalog `/retest` | [run 50573524692](https://github.com/AppImage/appimage.github.io/actions/runs/50573524692): `test` **pass** (2m8s), comment posted 2026-12-20 03:05:51 UTC with a main-window screenshot (796×570 trimmed, light scheme, Overview visible); PR comment compatibility line: `not self-contained: uses the C library of the system; references glibc 2.35`; log: `X-AppImage-Glibc-Required=GLIBC_2.35`, `UPDATE_INFORMATION='gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync'`; no glibc 2.43, dark-theme or update-information warnings remain; remaining informational warnings: no AppStream appdata file, blacklisted bundled `libxcb.so.1` (the general XCB client library required by the bundled X11/XKB keyboard libraries) |
| PR state after retest | PR #13993 is **OPEN**, not draft, `mergeable: MERGEABLE`, `mergeStateStatus: CLEAN`, labels `screenshot-ok`, `auto-discovered`, `reviewDecision` empty. The viewer account has read-only repository permission (`push: false`, `maintainer_can_modify: false`); maintainer approval/merge action is still required. |

## Defects found and fixed in this rebuild

- **glibc 2.43 references (engine, Trinity Core, tarball launcher, metadata).** Fixed by building the engine and
  Trinity Core in clean Ubuntu 22.04 (glibc 2.35/2.34) and packaging the glibc-2.30 bullseye launcher in every
  artifact, including the tarball; `recomplauncher.json` now declares 2.35. The former Arch-built engine
  (`f54ea36e...`, max glibc 2.43), Trinity (`e629a9e0...`, max glibc 2.43) and tarball launcher (`f4610812...`, max
  glibc 2.43) are replaced.
- **System theme and light fallback.** Added `Scheme::Light`, a light wordmark (`assets/branding/logo-light.png`),
  light card shadows, startup scheme resolution, desktop environment probes and the Appearance "System appearance"
  controls, with tests for config migration and explicit preference preservation.
- **AppImageUpdate metadata.** Embedded the GitHub Releases zsync update string, generate and verify the `.zsync`
  sidecar, and validate it against the live release with `appimageupdatetool`, including an actual repair.
- **Supporting fixes retained from earlier rebuilds:** desktop entry `Version=1.0`; bundle only the eight X11
  keyboard runtime libraries; remove bundled `libgcc_s.so.1` (formerly `GLIBC_ABI_DT_RELR`) and `libstdc++.so.6`
  (formerly `GLIBC_2.38`), which caused the historical load/GLX/swrast failures; update-guidance for AppImage/AppDir
  copies; beta update-channel feed handling; `fefw.sites` packaging; Linux Cancel and crash-report fixes.

## Earlier rebuild history (summary)

- `a27486f7` (2026-12-19): beta update-channel feed and saved-channel migration; asset hashes `d66e27fe...`
  (AppImage), `3bde7b2f...` (`.zsync`), `3c205324...` (tarball), engine `f54ea36e...`, Trinity `e629a9e0...`,
  launchers `f4610812...` (normal) and `5f6ede4d...` (glibc 2.30). Earlier AppImage catalog runs: desktop entry
  `Version=1.5` rejected by validator 0.26; bundled `libgcc_s.so.1` failed with `GLIBC_ABI_DT_RELR`; missing
  `libxkbcommon-x11.so` (fixed by bundling eight bullseye keyboard libraries); bundled `libstdc++.so.6` failed with
  `GLIBC_2.38` causing `MESA-LOADER: failed to open swrast` / `GLXBadFBConfig` (fixed by removing bundled
  libstdc++); then catalog run `50541343815` passed on `d441fee3...` with informational glibc 2.43/theme/update
  suggestions. The tarball and engine were not rebuilt in `7dabed7c` or `a27486f7`.
- Initial tag `7995180d` (2026-12-19): first Linux x86-64 beta prerelease; stable `v0.1.47` remains the public
  Windows and stable Linux release.

## Limitations and what was not tested

- **No full interactive gameplay was played on this exact build or on an older glibc distribution.** The packaged
  engine was started in clean Ubuntu 22.04 with llvmpipe: Vulkan device ready on a window surface, NVN backend
  running and play mode started, then it stopped because the packaged sample ExeFS lacks `rtld` and a complete
  RomFS is not shipped; the user supplies their own game dump. No guest frame was presented in this validation.
  Earlier full `--play` runs (RADV, 12,088 shaders, first frame) belong to the earlier engine build recorded in the
  project history; Windows code mods do not load on the native Linux engine.
- **Direct FUSE mounting was not available inside the clean bwrap user namespace** (`/dev/fuse` open was denied).
  Clean-jammy checks ran the published AppImage through its official runtime's extract-and-run mode and separately
  tested extraction, moved `AppRun` and RecompLauncher data execution. The catalog retest launched the published
  AppImage on Ubuntu 22.04 and captured the main window. The extracted temp folder is writable, so a fresh
  extract-and-run copy adopts portable mode inside that temp folder; an existing XDG profile or RecompLauncher data
  folder behaves as documented and was verified.
- **System theme probes:** live checks covered the no-desktop Light fallback, KDE `kdeglobals` and `GTK_THEME`
  dark/light; portal/gsettings/Xfce/LXQt parser paths are covered by unit tests, not by a real GNOME/KDE/Xfce/LXQt
  desktop session (no session bus/portal was available in the clean rootfs).
- **AppImageUpdate:** update checks and a real zsync repair succeeded against the published release; the AppImage
  is not GPG-signed, so the tool prints `Validation warning: AppImage not signed`. No `.zsync` signing or delta
  test from an older version was performed.
- **One software graphics stack in the clean environment:** Mesa 23.2.1 llvmpipe OpenGL 4.5/Vulkan 1.3.255 under
  Xvfb/Openbox. NVIDIA, Intel, other Mesa versions, Wayland sessions and Steam Deck hardware were not tested in
  this rebuild.
- **No RecompLauncher application GUI was run:** compatibility was checked by extracting the published AppImage,
  moving the folder, and running `AppRun` with `RECOMPLAUNCHER=1` and `RECOMPLAUNCHER_DATA`; no files were written
  into the moved AppDir and settings/logs landed under `{data}`. `recomplauncher.json` is checked by packaging and
  release tests.
- **The catalog PR still needs maintainer action:** PR #13993 is open and mergeable clean, but the viewer account
  has read-only permission and the PR carries the `auto-discovered` label, so it cannot be merged by the author.
  The tag `v0.1.48-beta.1` remains on its initial commit; assets and manifest name `feeba3bc`.
- **Windows 0.1.48** is not built, published or implied by this Linux prerelease.
