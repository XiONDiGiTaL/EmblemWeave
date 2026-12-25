# EmblemWeave 0.1.48-beta.1

Historical Linux x86-64 **prerelease (beta)**, first published 2026-12-19; catalog portability rebuild published
2026-12-20. This prerelease introduced the Linux AppImage distribution path; it is not the current planned release
target. EmblemWeave 0.1.48 is the next planned full release, targeting Windows x86-64 and the Linux x86-64 AppImage.
This prerelease does not replace stable `v0.1.47` and does not publish or draft Windows `0.1.48`.

## Source and build

- The tag `v0.1.48-beta.1` remains on its initial commit `7995180dc331718bf22084011ccebf0c21f3648a`.
- The current assets, launcher and release manifest identify source commit `feeba3bc095b408639d4a24184577550fa64dfce`.
- Engine: built in Ubuntu 22.04.5 (jammy) with clang 14, CMake 3.31.6 and Ninja; maximum `GLIBC_2.35` and
  `GLIBCXX_3.4.30`.
- Trinity Core 0.3.0 (ABI 1): rebuilt in jammy; maximum `GLIBC_2.34` and `GLIBCXX_3.4.29`; exports `nxp.notice` and
  `nxp.graphics`.
- Launcher: built with the Debian bullseye glibc 2.31 sysroot and lld; maximum required glibc symbol `GLIBC_2.30`.

## Assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage` | 207,432,184 | `22c450b74a4a72b172e1eac41034a2207caf4c6b708cc22f18b9fee8277fc0bc` |
| `EmblemWeave-v0.1.48-beta.1-x86_64.AppImage.zsync` | 354,757 | `c42c22476fc73e9d65e07f030282b0d7b82eea115840a89dd269a3046c307d5d` |
| `EmblemWeave-v0.1.48-beta.1-linux-x64.tar.gz` | 218,522,464 | `70978a428484c613a6bfaca606a4ceb94588ce9d4027378427792418447bffd1` |
| `release-manifest-linux.json` | 2,323 | `eed3387e844bd8c2300202392cbbbc43f9d26362e31d7fcdf8e78e97c7429276` |
| `recomplauncher.json` | 3,889 | `5d56b6fa1e925957cab6bb71cbe5012ea225898a789aeb532ec5d8449c52afa2` |
| `EmblemWeave-v0.1.48-beta.1-Linux-Install-and-Dependencies.md` | 15,260 | `3a54cd06a41d544ad02297ca444a5389a7182a53fa85342726b9c0042681532e` |

Release URL: `https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.48-beta.1/`.

`SHA256SUMS` lists every uploaded asset except itself. `.zsync` records the AppImage filename, length and SHA-1; the
AppImage embeds `gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync`.
`release-manifest-linux.json` pins the tarball, AppImage, engine and Trinity metadata, the eight bundled X11/XKB
runtime library hashes (including the general `libxcb.so.1` client library), the update information and the `.zsync`
metadata. `recomplauncher.json` declares `system.linux.glibc = "2.35"`.

## Changes in the catalog portability rebuild

- **glibc 2.35 baseline.** The engine, Trinity Core and tarball launcher are built on Ubuntu 22.04 (glibc 2.35) and
  Debian bullseye (glibc 2.31), so the packages no longer require glibc 2.43. No glibc, `libstdc++.so.6`,
  `libgcc_s.so.1`, GPU, audio or general windowing library is bundled.
- **Light scheme and desktop appearance detection.** Fresh configurations follow the desktop's light/dark preference
  through `GTK_THEME`, the freedesktop.org portal, KDE `kdeglobals`, GNOME/Cinnamon/MATE gsettings, Xfce, LXQt, GTK
  settings files, then `COLORFGBG`, with Light as the fallback. Choosing a scheme in Appearance saves an explicit
  choice; old configs missing `theme_follows_system` keep their saved theme.
- **AppImageUpdate metadata.** The AppImage embeds `gh-releases-zsync` update information and the `.zsync` sidecar is
  published beside it. Update checks and a zsync repair were verified against the published release.
- **Link-visible metadata and documentation.** `recomplauncher.json`, `docs/LINUX_DEPENDENCIES.md` (also uploaded as
  the Linux-Install-and-Dependencies asset), `README-LINUX.txt`, the Requirements page and the Linux docs state the
  glibc 2.35 requirement.
- **AppDir layout.** Launcher at `usr/bin/emblemweave`; root `AppRun` sets `APPDIR`, keeps `OWD`/`ARGV0`, records
  `EMBLEMWAVE_APPIMAGE_MOUNTED=1` before unsetting `APPIMAGE`, prepends `usr/lib` to `LD_LIBRARY_PATH` and starts
  `usr/bin/emblemweave`. `emblemweave.desktop` uses `Version=1.0` and `Exec=emblemweave %U`. Eight Debian bullseye
  X11/XKB runtime libraries are bundled in `usr/lib`; all AppDir links are relative and stay inside the AppDir.
- **ELF audit.** No ELF file in the AppDir requires glibc above 2.35: engine 2.35, Trinity 2.34, launcher 2.30,
  `spirv_harness` 2.27 and bundled X11/XKB libraries at most 2.25.

## Verification and limits

The published packages were checked in a clean Ubuntu 22.04 environment (Xvfb/Openbox, Mesa 23.2.1 llvmpipe OpenGL
4.5 and Vulkan 1.3.255, no network) and on the host:

- Launcher unit tests, packaging tests, branding asset tests, `desktop-file-validate`, manifest/archive checks and
  `release_sums.py verify` passed.
- The AppImage and tarball start, render the main window and Game Setup, follow the system light/dark preference, and
  save an explicit theme preference across restarts. Theme parser paths for GNOME/KDE/Xfce/LXQt beyond `GTK_THEME` and
  KDE `kdeglobals` are covered by unit tests only.
- AppImage extraction, a moved `AppRun`, `RECOMPLAUNCHER=1` data execution and `--appimage-extract` were checked; no
  files were written into the moved AppDir.
- `appimageupdatetool` resolved the `.zsync` sidecar, reported the published copy up to date, and repaired a corrupted
  copy after fetching the changed bytes. The AppImage is not GPG-signed, so the tool prints `Validation warning:
  AppImage not signed`.
- Published downloads matched the hashes and GitHub asset digests above, and the appimage.github.io catalog portability
  test passed for glibc 2.35.
- No full interactive gameplay was played on this exact build or on an older glibc distribution. The packaged engine
  starts under llvmpipe and reaches play mode, then stops because the packaged sample ExeFS lacks `rtld` and no RomFS
  is shipped; the user supplies their own game dump.
- Direct FUSE mounting was not available in the clean rootfs user namespace (`/dev/fuse` permission), so the AppImage
  was run through `APPIMAGE_EXTRACT_AND_RUN=1` and extraction was tested separately. Only llvmpipe was used; NVIDIA,
  Intel, Wayland and Steam Deck were not tested. No RecompLauncher application GUI was run.
- Windows 0.1.48 is not built, published or implied by this Linux prerelease.
