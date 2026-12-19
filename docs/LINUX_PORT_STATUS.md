# Linux and Steam Deck port status

**Branch:** `main` (integrated from `linux/steam-deck`)
**Last updated:** 2026-12-18 (Linux CI compile coverage for MAKO/NIS spatial upscalers; cached system fonts and backend-aware Trinity payload selection)
**Windows status:** unchanged production target; this branch does not alter the
Windows launch command line.

This page is the evidence log for the Linux workstream. A feature moves to
*Implemented* when the code is in the branch, *Build verified* when a command in
this repository passed, *Runtime verified* only after a real Linux desktop run,
and *Steam Deck verified* only after a run on Deck hardware. WSL is used for
compilation and unit tests; it is not a runtime verification.

## Status summary

| Area | Status | Evidence |
|---|---|---|
| Native Linux launcher build | Release verified | `cargo build -p emblemweave --release --locked --target x86_64-unknown-linux-gnu` on Ubuntu 26.04, rustc 1.100.1: 29 MB `ELF 64-bit LSB pie`, links only `libc`/`libm`/`libgcc_s` |
| Linux launcher tests | Release verified | `cargo test -p emblemweave --locked --target x86_64-unknown-linux-gnu` (2026-11-30): 658 passed, 0 failed, 12 ignored |
| Proton discovery and launch | Implemented | `apps/emblemweave/src/linux.rs`: Steam libraries, Proton Experimental/newest, Steam Linux Runtime entry point, `STEAM_COMPAT_*` |
| umu-run / Wine fallback | Implemented | same module; `GAMEID=0` for umu-run |
| Linux run configuration | Implemented | `ensure_run_config` / `rewrite_ini_paths`; host paths written as `Z:` for the Windows runtime |
| Add to Steam | Implemented | binary `shortcuts.vdf` parser/writer, backup, atomic replace, all signed-in accounts, Steam restart |
| Steam Deck Game Mode path | Implemented, not verified | shortcut targets `fefw.exe`; Steam supplies Proton; no Deck hardware run |
| Linux `.tar.gz` packaging | Release verified | 213 files in 29 folders, 110 MB, `verify_archive.py` clean, `sha256sum -c` OK, two runs gave one digest; an engine-backed archive carries the required `tools/proton_validation.sh` |
| Linux launcher on a desktop | Runtime verified (WSLg) | 1440x900 window, `WM_DELETE_WINDOW` close exits 0, `data/config.json` with 24 keys |
| Linux CI job | Launcher, platform, runtime and native game link; MAKO/NIS compile coverage | `.github/workflows/linux.yml` builds/tests the release launcher and packages it, builds the full portable runtime and its tests, and configures/links/runs the native `fefw` with stub module tables (no dump in public CI). The native `fefw` job compiles the MAKO and NIS spatial paths and checks both object files exist; this is compile/link coverage only, with no upscaler runtime or GPU output check |
| Native Linux runtime base | Build, link and tests verified | clang 21.1.8, CMake 4.2.3, Ninja 1.13.2: runtime build, 6.3 MB `libnxrt.a`, 3.9 MB `nxrt_linux_link_check` that initialized ABI 3 and shut down cleanly; 61/61 CTest groups passed after the SDL3 audio group was added (59 before); 65/65 on 2026-12-10. [Pipeline map](LINUX_BUILD_PIPELINE.md) |
| Native lifted modules | Build and link verified | All six modules lifted natively with 0 untranslated instructions; six ELF static archives built by `build_game.sh`; `fefw_link_check` reports every `NxModule` table and ABI 3 `ok` |
| Native Linux graphics | Build and start verified | `nxrt_gfx` and the ASTC-to-BC7 transcoder compile from source with Vulkan; `fefw --list-gpus` enumerates llvmpipe through lavapipe. No real-GPU presentation or frame test |
| Native game executable | Build, link and headless start verified | `fefw` is a 186 MB unstripped ELF PIE; `ldd` has no unresolved library. A headless boot reaches ABI 3, registers 57 SVC handlers and stops at the missing RomFS (no dump on this host). Not a gameplay test |
| Native Linux audio | Build and fallback verified; playback not verified | SDL3 `AudioSink` and device enumeration; 61/61 portable CTest groups pass with `SDL_AUDIODRIVER=dummy`; no-server logs `audio: no audio output device: using the null sink (no sound)`. No PipeWire/PulseAudio/ALSA server or device exists on this host, so real playback, hotplug and 5.1 output were not run |
| Launcher native build mode | Implemented, type-checked | `platform::build_supported()` detects Linux tools; `linux::build_native` runs `build_game.sh`, builds/finds the Linux shader translator, writes `programs.bin` and the SPIR-V cache, writes POSIX `fefw.ini`, and `game_exe`/`exe_defect` accept ELF. `cargo check` and the focused Linux tests pass; the GUI path was not run |
| Native Linux shader cache | Implemented, translation and full validation verified | The Linux translator produced 12,009 SPIR-V modules from the existing 12,088-block corpus (79 unsupported compute blocks), and 222/222 stand-in modules passed `spirv-val`; all 12,009 large-cache modules passed the full `spirv-val` run through `tools/shaders/scripts/validate_cache.py`. The runtime loaded 222/222 from the stand-in cache and `gfx_nvn_program` passed 10/10. The preload pack reads and writes on Linux (round-trip, corrupt-pack recovery and stale-entry invalidation tests passed, `gfx_nvn_shaders` CTest passed). Extraction from a live dump was not run |
| Linux desktop gameplay | Runtime verified (Arch, native, 2026-12-12) | Native `fefw` from the retail dump on a Radeon RX 7900 XT (RADV NAVI31): 57 SVC handlers, six modules at their bases, `gfx: first frame presented: 1280x720`, 12,088-record shader cache with 0 misses, a 70 s run with the guest still running, 0 unknown SVCs. 4.5–7 fps at the boot screen with the default heap, 60 fps with `[memory] heap_import_private = 1`. A play session through the cutscenes, the character creator and the tutorial battle holds 60 fps with the picture correct, 48 kHz audio and 0 dropped voices, and writes `000/Global` and `000/Auto`: see the 2026-12-12 entry |
| Steam Deck gameplay | Not verified | No Deck hardware was available |
| Handheld/SteamOS detection | Implemented, unit verified; Deck hardware unverified | `device.rs`: pure decision over `/etc/os-release`, DMI, Steam environment and paths, Gamescope, DRM mode, mount options and input devices. Synthetic tests cover SteamOS, Steam Deck LCD/OLED, Gaming Mode, other handhelds, desktop, read-only root and missing signals. Actual Arch desktop reports Arch Linux, KDE Plasma, Desktop Mode, 2560×1440, writable root |
| Handheld layout and controller navigation | Implemented, unit and desktop-render verified; Deck hardware unverified | `handheld.rs`, `controller.rs`, `pages/handheld.rs`, handheld Overview and bottom tab bar, focus restore in `widgets::modal`. Arch desktop screenshots at 1280×800, 1280×720 and 960×600 (handheld) and 1280×800 (desktop). Real Steam Input, touch input and physical controller hotplug on a Deck are unverified |
| Steam launcher shortcut | Implemented, unit verified; real Steam write not run | Separate launcher non-Steam shortcut with `%command% --handheld`, backup, removable without touching the game shortcut, unknown shortcut layout refused. Tests use temporary files and parsed VDF; no Steam install was present in the isolated test profile |
| Gamescope helper, handheld profiles and extensions | Implemented, unit verified; Gamescope runtime unverified | `gamescope.rs` advice tests, `handheld.rs` profile/snapshot/restore tests, `extensions.rs` discovery/dependency/error-isolation/log/removal tests. Launcher run on Arch: 1242 passed, 2 pre-existing Trinity catalog failures (missing Trinity checkout), 27 ignored; `nxrt_gfx_tests --all`: 700 passed, 145 skipped |

## 2026-12-17 — Native graphics controls, shader library, layer selection, profiles and analyzer

* **Native post-processing.** The runtime's Vulkan output pass gained native single-pass Retro CRT and Game Boy effects
  ported from the shipped `EW_RetroCRT.fx` / `EW_GameBoy.fx` math, plus temperature, tint, vibrance and sharpen controls.
  The shader generator validates all seven shaders with `spirv-val`; headless Vulkan `extras_output` passed 11/11 and
  `play_config` passed 105/105. HDR scene modes ignore the native effects. No real game window run was made.
* **Launcher Graphics page.** Exposes those controls, a shader library that classifies discovered `.fx` files, a
  Vulkan layer section that sets per-game loader environment switches and a user-level download button for missing
  known layers, and named graphics profiles. The FX library parses metadata and errors per effect; arbitrary `.fx` files
  are not compiled or executed by EmblemWeave. Existing layer manifests are never installed over, removed or rewritten.
* **Trinity analyzer and API.** `trinity-compat graphics FILE [--json]` statically inspects PE/ELF headers, imports,
  exports and DLL dependencies and classifies compatibility with reasons. `nxp.graphics` v1 adds read-only capability,
  presentation-state and frame-timing reporting with no GPU handle; the runtime serves it and Trinity Core's panel
  shows it. CTest 28/28 and runtime `nxmod_nxp` 14/14 passed.
* **Limits.** Frame generation, depth effects, motion-vector access and GPU metrics are not newly implemented or
  claimed; no native Linux game window, Windows rebuild, external layer run or benchmark was available here.
  See `GRAPHICS.md`, `LINUX_COMPATIBILITY_AUDIT.md` section 9 and Trinity `docs/GRAPHICS_COMPAT.md`.

## 2026-12-17 — Handheld mode, SteamOS detection, Steam shortcut, profiles and extensions

* **Device and session detection (`device.rs`).** Reads Linux user-space signals only: `/etc/os-release`,
  DMI vendor/product/board (`Valve Jupiter` = Steam Deck LCD, `Galileo` = OLED), `SteamDeck`/`SteamOS`,
  Steam Gaming Mode and `SteamClientLaunch`, KDE/GNOME/Gamescope desktop identifiers, Steam paths,
  `gamescope` availability, DRM connector mode, `/proc/mounts` root read-only state and readable
  `/dev/input` gamepads. Missing files degrade to unknown fields; detection never writes system files
  and needs no elevation. The Handheld page shows the evidence and a synthetic test suite covers
  SteamOS, Deck models, Gaming Mode, other handhelds, desktop, read-only root and missing data.
* **Optional handheld layout and controller-first navigation (`handheld.rs`, `controller.rs`,
  `pages/overview.rs`, `pages/handheld.rs`, `shell.rs`, `widgets.rs`).** Saved mode Auto/On/Off,
  overridden per run by `--handheld`/`--desktop`. Auto selects the handheld layout on a detected
  handheld or Steam Gaming Mode. The layout keeps the existing pages and visual identity with a
  simplified Home (large Play, Build/engine setup, Device & profiles, status cards, recent activity,
  quick tiles), bottom tabs (Home, Setup, Mods, Graphics, Perf, Controls, Settings, Handheld), large
  touch targets and compact top bar. Default Linux window sizes are 1280×800 on Deck, 1280×720 on
  another handheld layout and 1440×900 on desktop; Linux minimum is 960×600, Windows stays
  1120×720 and 1440×900. Controller input uses the existing Linux gamepad reader through a tested
  state machine: D-pad/left stick focus with hysteresis and repeat, swap-face-buttons option,
  Confirm/Back, LB/RB pages, Start/Menu hub, disconnect notice and reconnect suppression. Dialogs
  take initial focus on their safe Close control and restore the previous focused control when they
  close. This was rendered and screenshotted on the Arch desktop; no physical Deck, touchscreen or
  Steam Input session was available.
* **Steam launcher integration (`linux.rs`).** A separate non-Steam launcher shortcut with
  `%command% --handheld`, written only on user action to each signed-in account with a backup beside
  `shortcuts.vdf` and atomic replace, removable without touching the existing game shortcut or other
  entries; unknown layouts are refused. Tests cover round-trip, update-in-place, removal, backup
  preservation and refusal. No real Steam library was written in this check.
* **Gamescope advice, handheld profiles, lightweight extensions (`gamescope.rs`, `handheld.rs`,
  `extensions.rs`, `pages/handheld.rs`).** Gamescope advice avoids nested wrappers in Gaming Mode or
  an existing Gamescope session, uses detected display size and known Deck panel refresh (60 Hz LCD,
  90 Hz OLED), never assumes refresh on a desktop and never forces VRR/HDR/fullscreen. Profiles
  (Battery Efficiency, Balanced, Performance, Maximum Performance, Custom) only change Graphics and
  Performance fields through normal validation, keep a paired restore snapshot and never touch TDP,
  clocks, fans, refresh, audio, controls, saves or mods. Built-in modules (controller navigation,
  handheld profiles, Steam integration, Gamescope helper) can be switched off; user packs are
  declarative JSON files in `<data>/extensions` that can only patch Graphics/Performance, with API
  version/dependency/range validation, per-entry error isolation, `logs/extensions.log` and clean
  removal. No new crate dependency was added.
* **Documentation.** `STEAMDECK.md` rewritten for the native Linux launcher/handheld workflow while
  keeping the legacy Windows-engine-under-Proton notes; `LINUX.md`, `USAGE.md`, `ROADMAP.md` and
  `THIRD_PARTY.md` updated. Decky Loader is credited as a GPL-2.0 reference for general concepts
  only; no code was copied and it is not a dependency. The implementation was not validated on
  Deck hardware and must not be described as Deck-certified.
* **Review fixes.** A follow-up review found and this pass fixed: a held face button re-firing after
  the swap setting reset the pad state (now resynchronised with a regression test); modal focus
  capture saving the dialog's Close id instead of the opener (the opener is now saved before the
  dialog takes focus, verified by a headless egui pass test, and Overview popups focus their Close
  control too); Steam shortcut buttons staying enabled without a Steam install; restore being
  hidden when an extension profile was applied while the built-in profile module was off; user
  packs with an uppercase `.JSON` extension being listed but not removable; docked display choice
  preferring a disabled internal panel over an active external output; loaded profile snapshots
  bypassing config normalization; and a 20 Hz idle repaint on desktop with a connected gamepad
  (now 4 Hz idle / 1 Hz disconnected on desktop, 20 Hz on handheld or during recent input).
  Controller navigation now defaults on only on Linux; Windows keeps its previous default.
* **Checks on Arch Linux (2026-12-17):** `cargo test --locked -p emblemweave --bin EmblemWeave`:
  1242 passed, 2 failed (pre-existing embedded Trinity catalog/prefix checks that require a Trinity
  checkout at `TRINITY_ROOT`), 27 ignored; `cargo build --locked -p emblemweave --bin EmblemWeave`
  passed; direct `nxrt_gfx_tests --all` in the existing Linux graphics build: 700 passed, 0 failed,
  145 skipped; `rustfmt --check` on all touched Rust files and `git diff --check` clean. Screenshot
  runs of the native launcher with isolated temporary `HOME`/`XDG_CACHE_HOME` rendered Overview and
  Handheld at 1280×800, 1280×720 and 960×600 in handheld mode and 1280×800 in desktop mode on the
  Arch KDE Wayland desktop. The screenshots led to a layout fix for the handheld home cards/tiles.
  A window-manager/display wake issue was environmental (screen idle), not an application error.
  Steam detection reported no Steam install in the isolated profile; Steam shortcut behavior is
  proven by temporary-file tests only.

## 2026-12-18 — Cached system fonts and backend-aware Trinity payloads

* **System font selection is shared by Windows and Linux.** `fonts.rs` enumerates installed families once into a cached `FontCatalog` using fontique's platform provider (DirectWrite on Windows, Fontconfig on Linux). The Appearance interface and Unicode fallback pickers both have a **System** category with `system:<family>` IDs. The selection is persisted, applied at runtime, reset to the bundled defaults, and falls back with a warning when a saved family is missing. Preset families are not listed twice. Discovery is cached, so the picker does not rescan the system on each frame.
* **Windows verification:** `fonts::tests` passed on Windows, covering sorted cached discovery, missing-font fallback for interface and fallback selectors, DirectWrite discovery of `Segoe UI`, real isolated glyph rendering for a discovered family and the full fallback stack, system fonts as the selected Unicode fallback, and the Turkish/CJK/emoji preview scripts. The Appearance UI was not visually inspected.
* **Linux verification pending:** the same discovery path uses Fontconfig through fontique; Linux build and font tests must be confirmed by CI and a real Arch desktop check. Optional `noto-fonts-cjk` / `noto-fonts-emoji` packages remain documented in `LINUX.md`; no package manager is called.
* **Trinity payload follows the active game engine, not the launcher OS.** `trinity_update::payload()` now calls `engine::native_engine()`. Native Linux installs the ELF `.so`; a Linux launcher running a Windows engine through Proton/Wine installs the PE DLL. Linux builds embed both payloads, install the active one at startup and after an engine build, remove the other owned binary, and preserve settings and user files. The Trinity status row names the active binary and backend, and a cached release for the other backend is rejected and refreshed. A late check result for the previous backend is dropped and replaced with a fresh check. Backups and staged updates record their payload path: restore and pending application use only copies for the active backend and leave the other backend's copy in place for when it is active again. A damaged newer active-backend install is reported instead of treated as healthy. Windows unit tests cover payload mapping, the embedded Windows layout, asset mismatch refusal, cross-backend pending/backup handling, newer-copy checks, and payload switching; Linux CI covers both embedded layouts. Real Proton gameplay and switching on a Linux desktop were not run.

## 2026-12-17 — Separate Unicode fallback; Noto Sans default and bundled CJK

* **Selected font and fallback font are separate settings.** `FontSettings` now stores `fallback_font` separately
  from `ui_font` and `mono_font`. Appearance has an **Interface font** picker, a **Unicode fallback** picker and the
  monospace picker, each with a live preview. The default interface font is now bundled Noto Sans (`noto_sans`), and
  the default Unicode fallback is bundled Noto Sans CJK (`fallback_noto_sans_cjk`). Fallback choices are Noto Sans
  CJK, Noto Sans, DejaVu Sans (system) and System fonts, with `fallback_` IDs kept separate from interface IDs;
  missing optional fallbacks stay saved and show a warning.
* **The automatic chain always stays active.** The font family order is the selected interface face, the selected
  fallback, bundled Noto Sans CJK (regional face chosen by UI language from the Noto CJK collection), Noto Sans,
  bundled Noto Sans Symbols 2, bundled Noto Emoji, then egui's built-in faces and the fontique system provider.
  Choosing a fallback never removes coverage; eframe/fontique handles fallback per missing glyph, so Korean, Japanese,
  Chinese and other scripts render without changing the primary face or editing Fontconfig.
* **CJK and emoji now work offline on a fresh install.** Bundled `NotoSansCJK-Regular.ttc` (19.5 MB, proportional and
  monospace faces for KR/JP/SC/TC/HK) and `NotoEmoji.ttf` (1.9 MB, monochrome) are SIL OFL 1.1; their license files
  are under `assets/fonts/licenses/`. Noto CJK came from
  `https://github.com/notofonts/noto-cjk` (`Sans/OTC/NotoSansCJK-Regular.ttc`, commit
  `f8d157532fbfaeda587e826d4cd5b21a49186f7c`, SHA-256 `b76b0433203017ca80401b2ee0dd69350349871c4b19d504c34dbdd80541690a`);
  Noto Emoji came from `google/fonts` (`ofl/notoemoji/NotoEmoji[wght].ttf`, commit
  `731277002495d04cd9790f1ae3eddd88ec55a887`, SHA-256 `de6c18832938afc99caf132b39d6a30a19bac7f2e812e28db2535b4608d27551`).
  A config without `fallback_font` normalizes to the default. Noto Sans CJK stays selectable as an interface font for
  existing configs that chose it (the fallback field remains independent and its automatic chain stays active).
* **Checks on Arch Linux, rustc 1.100.1:** `fonts::tests` (16 passed), `config::tests` (13 passed),
  `pages::appearance::tests` (3 passed), debug build, and release build (`cargo build --release --locked -p emblemweave
  --bin EmblemWeave`). The new `bundled_chain_covers_the_preview_without_any_system_fonts` test builds the launcher
  fonts with system font discovery disabled and no egui font provider, and finds zero missing glyphs across the full
  preview, including Korean Hangul, Japanese kana/kanji, Chinese and emoji.
  `unicode_fallback_is_separate_from_the_interface_font` also renders the full preview with Inter as the interface
  font and each bundled fallback choice under the same no-system-fonts conditions. `system_default_is_unavailable_without_system_fonts` checks
  that “System default” and “System fonts” report unavailable when no system fonts exist, while bundled fallbacks
  stay available. `cjk_fallback_face_follows_the_ui_language`, `every_selectable_fallback_keeps_the_automatic_chain`
  and `font_changes_apply_at_runtime_and_survive_a_restart` also pass. The release binary is 64 MB with the 21 MB
  bundled Noto CJK and emoji payload included (`ls -lh target/release/EmblemWeave`); Linux archive packaging was not
  rerun.
* **Actual launcher check:** 1440×1500 screenshot runs of the native launcher on Appearance with a fresh config and
  an empty `FONTCONFIG_FILE` (no system fonts) showed the Noto Sans interface, the separate Noto Sans CJK fallback
  picker, and the full preview with Korean, Japanese, Chinese, symbols and emoji rendered without tofu. A second run
  with `ui_font = "inter"` and `fallback_font = "fallback_noto_sans"` showed Inter as the interface font, Noto Sans as the
  fallback, and CJK preview lines still rendered through the automatic bundled chain. The window was not clicked
  through by hand.

## 2026-12-17 — Priority 3 validation: mod loader, preload-pack recovery, AMD gating

* **Native loader integration tests cover real fixtures end to end.** `nxrt_tests mod_api` (15/15) now runs
  `linux_loader_handles_early_edits_declines_and_bad_libraries`: it copies real `.so` fixtures into temporary mod
  folders and checks `nxmod_early` + `edit_file`, a nonzero early/decline return, a library with no `nxmod_init`, a
  missing library and a Windows `.dll`, while the remaining mods still load. `nxrt_tests mods_report` passed 6/6.
  No real game session was driven with a native mod; this is loader-level verification only.
* **Preload-pack recovery and invalidation are tested.** `nvn_shaders.cpp` writes through a per-process
  `<cache>.preload.pack.new.tmp.<pid>` file and replaces `.new` atomically, so two writers cannot corrupt each other's
  temporary file. `gfx_nvn_shaders` CTest passed; the individual tests
  `preload_pack_synthetic_round_trip`, `preload_pack_recovers_from_corrupt_pack` (corrupt `.pack`, leftover `.tmp`,
  `.spv` fallback, fresh pack used next start) and `preload_pack_invalidates_changed_results` (a changed
  `results.tsv` line reads the new `.spv` and the rebuilt pack serves it) all passed. The real-cache pack tests remain
  skipped because this host has no `work/shader_cache`; no real-cache timing or gameplay measurement was made.
* **AMD private-heap advice is vendor- and driver-aware.** `linux_private_heap_applies` requires Linux, vendor
  `0x1002`, a discrete or integrated AMD GPU, and the setting off; the reason names RADV and the setting row says
  driver. `labb::tests::linux_private_heap_recommendation_checks_vendor_driver_and_setting` passed for AMD
  discrete/iGPU/proprietary, NVIDIA, Intel, software and no-GPU profiles, setting on/off, Windows and an applied
  change. `labb::tests::linux_recommendations_skip_windows_only_settings` also passed. AMDVLK, iGPU and Steam Deck
  hardware were not run.
* **Launcher text fix.** The portable-storage refusal and About page now use `EmblemWeave` on Linux instead of
  asking Linux users to start `EmblemWeave.exe`; `platform::tests::portable_storage_refuses_to_touch_a_launcher_managed_copy`
  checks the Linux wording.

## 2026-12-17 — Performance Lab recommends the private heap on AMD Linux

* **Hardware-aware recommendation.** `labb::recommend` now proposes enabling `[memory] heap_import_private` when the
  active Vulkan device is AMD (`vendor_id 0x1002`) on Linux and the setting is off. The reason names the measured
  RADV behavior (section heaps fall back to copied pools, 4-7 fps instead of 60 on the RX 7900 XT), the trade-off
  names the private-heap limits (no alias/private views, no pool mirroring), and the proposal requires a restart.
  It is a proposal only; the user still approves it and the launcher writes a backup first.
* **Tested.** `labb::tests::linux_recommends_private_heap_for_amd_when_disabled` passed on Arch Linux; the existing
  Linux recommendation test still confirms no Windows-only setting is proposed.

## 2026-12-17 — Native shader preload pack on Linux

* **The preload pack now works on Linux.** `ShaderCache::pack_open`, `pack_read`, `pack_prefetch` and `pack_build` in
  `src/gfx/nvn/nvn_shaders.cpp` use POSIX file descriptors, `pread`, `fsync` and atomic `rename` instead of the
  Windows `HANDLE` path. The pack format is unchanged, so a `spirv.preload.pack` written on one platform is read by
  the other. Linux now reads the order file's shaders from the pack at boot and writes `<cache>.preload.pack.new` in
  the background after a preload, as Windows does; `[nvn] shader_pack = 0` still disables it.
* **The background writer is low priority on Linux.** The pack builder sets its own thread's nice value to 19 and
  waits for the boot preload before reading the separate `.spv` files, matching the Windows background-mode intent.
* **Verified by a self-contained round trip.** `gfx_nvn_shaders.preload_pack_synthetic_round_trip` creates 40
  synthetic shaders with a minimal valid SPIR-V module, builds the pack, removes the `.spv` files, serves all 40
  from the pack, then adds 32 more to force a rebuild that reuses the old frames through `pread` and serves all 72.
  It passed on Arch Linux with clang. The existing real-cache pack tests remain skipped on a host without a shader
  cache. This is build and test verified, not a gameplay run.

## 2026-12-17 — Native Linux `.so` code mods

* **The runtime loads ELF `.so` code mods.** `mods_dll.cpp` now scans `exefs/*.so` and `lib/*.so` on Linux, opens them
  with `platform::library_open` (`dlopen`), resolves `nxmod_init` / `nxmod_early` with `dlsym`, and uses the same
  `NxModApi` version 6 table as Windows. Windows keeps its `LoadLibraryExW`/`GetProcAddress` path and still scans only
  `exefs/*.dll`. A Windows DLL on Linux is still refused, with a message that points to a Linux `.so` build.
* **`lib/` is a code-mod folder on Linux.** `installed_mods()` and `all_mods()` recognize a mod folder whose `lib/`
  holds a `.so`, so Trinity's Linux payload (`TrinityCore/lib/libTrinity.so`) is discovered and loaded. The runtime
  scans both `exefs/` and `lib/` for a mod that has both.
* **The launcher classifies and installs `.so` code mods.** `modclass.rs` accepts `exefs/*.so` and `lib/*.so` with an
  `nxmod_init`/`nxmod_early`/`nxp_get_plugin` entry point; `mods.rs` reads `.so` API strings, installs a package's
  `lib/*.so` under `exefs/`, lists an installed `lib/*.so` as code, and includes `.so` in code-clash checks. The Mods
  page text now says "code mod" / "library" instead of DLL-only wording.
* **The test fixture builds as a `.so` on Linux.** `nxrt_test_mod` is built on every platform; `test_mod_api.cpp`
  loads it with `dlopen`/`dlsym` and adds `a_linux_so_mod_loads_through_the_loader`, which copies the fixture into
  `mods/SoMod/exefs/SoMod.so` and `mods/LibMod/lib/LibMod.so`, runs `load_dll_mods`, and checks the `.mods.json` rows
  are `waiting` with no error.
* **Checks on Arch Linux, clang 23, rustc 1.100.1:** runtime `nxrt_tests mod_api` (14 passed) and `mods_report`
  (6 passed); launcher `modclass::tests` (14 passed), `mods::tests` (116 passed, 8 ignored), `pages::mods::tests`
  (22 passed). No real game session with a native mod was run.
* **Limits:** Windows DLLs are not loadable on Linux; there is no PE emulation or binary translation. A native `.so`
  still needs its `.sites` merged into the game build for hook sites. `modclass.rs` is mirrored in Trinity; the
  external mirror needs the same `.so` change when that repository is updated.

## 2026-12-18 — Linux CI compiles MAKO and NIS spatial upscalers (compile-only)

* **Compile and link coverage:** `.github/workflows/linux.yml` configures the native `fefw` job with
  `-DNXRT_UPSCALER_NIS=ON -DNXRT_UPSCALER_MAKO=ON` and fails if `nis_spatial.cpp.o` or `mako_spatial.cpp.o` was not
  built. This checks that both spatial upscaler paths compile and link on Linux. It does not create a Vulkan context,
  run a compute pass, or verify upscaled output on a GPU; the separate `fefw --list-gpus` smoke step is not an
  upscaler runtime test.

## 2026-12-17 — Linux Graphics page: show only native runtime features

* **Advanced upscaling is limited to compiled backends on Linux.** `pages/media.rs` now offers Off, FSR 1.0,
  NVIDIA Image Scaling and MAKO (spatial) outside Windows. FSR 4.1.2 / 3.1, DLSS/DLAA and XeSS need Windows
  DLLs that `NXRT_UPSCALER_FSR/DLSS/XESS` leave out of the Linux CMake build, so they are no longer choices on
  the Linux page. A stored Windows-only value is still shown in the combo with a note that the native runtime
  falls back to its own scaling instead of silently dropping it.
* **Windows-only rendering controls are hidden on Linux.** Temporal "Upscaler quality", AMD preset, frame
  generation and DLSS replacement are Windows-only rows; Linux shows that temporal DLL upscalers and frame
  generation are not part of the native build. Video decode is shown as fixed dav1d (CPU); the FFmpeg/D3D11VA
  drawer and download are not rendered. Windows efficiency mode (EcoQoS) and the debug-console toggle are hidden,
  and the Win32 present-guard help no longer reads as a Linux instruction.
* **Upscaler files drawer explains the native build instead of Windows paths.** On Linux it reports "Native
  upscalers · built in" and lists the three spatial scalers; no `upscalers\\...` DLL instructions or vendor
  download guide are shown.
* **ReShade has a Linux-native status path.** `engine::reshade_status` scans `~/.local/share/vulkan/` and the
  system `/usr/share/vulkan`, `/usr/local/share/vulkan`, `/etc/vulkan` implicit/explicit layer folders for a
  JSON manifest whose name, filename or library path mentions ReShade and whose library exists. The Linux
  drawer explains that ReShade is user-installed, keeps the Load ReShade switch (which the native launch maps
  to `DISABLE_VK_LAYER_reshade_1` / `DISABLE_VK_LAYER_reshade` for the game process only), and shows
  ReShade.ini/ReShade.log controls without `%ProgramData%` or Windows setup instructions.
* **Memory and audio text is platform-aware.** The Low Memory pressure card, missing-facts card, shader
  compile preset tooltips and Audio output description no longer tell Linux users to manage a Windows page file
  or follow a Windows default.
* **Performance Lab proposals skip Windows-only settings on Linux.** `labb::recommend` no longer proposes
  frame-generation changes or CompileEco (EcoQoS) on Linux; the CPU recommendation still proposes one idle
  compile worker and idle priority. Recommendation reason text for video decoder pressure is platform-neutral.
* **Checks on Arch Linux, rustc 1.100.1:** `cargo test -p emblemweave --locked media::tests` (5 passed),
  `linux_reshade_manifest_requires_reshade_name_and_existing_library` (1 passed),
  `linux_recommendations_skip_windows_only_settings` (1 passed), and `labb::tests::` (22 passed, 1 ignored).
  The launcher binary/test targets compiled. No GUI click-through was run in this entry; Windows UI code paths
  were kept behind `cfg!(windows)` runtime branches and were not compiled on Windows here.

## 2026-12-17 — Native Linux hardware profile and Vulkan device enumeration

* **Vulkan devices now enumerate on Linux.** The launcher previously returned an empty GPU list outside Windows.
  `gpu.rs` now opens `libvulkan.so.1` (falling back to `libvulkan.so`) with `dlopen`, resolves the same Vulkan 1.3
  entry points used on Windows, and reports driver properties through `vkGetPhysicalDeviceProperties2`
  (`radv · Mesa 26.3.1-arch1.3` on this host). The instance is created with API 1.3, so `VK_EXT_memory_budget`
  heaps report real budget and usage instead of zero. Windows still loads `vulkan-1.dll` and keeps its old
  driver-version formatting.
* **CPU topology is read from Linux.** `labb.rs` parses unique `(physical id, core id)` pairs from
  `/proc/cpuinfo`, with a `/sys/devices/system/cpu/cpu*/topology` fallback. On the Ryzen 7 5700X3D it reports
  8 physical cores and 16 logical threads instead of "the Windows processor-topology call was unavailable".
* **Memory comes from `/proc/meminfo`.** `memory.rs` reports installed/total physical RAM from `MemTotal` and
  available RAM from `MemAvailable` (falling back to `MemFree + Buffers + Cached` on old kernels). Linux commit
  fields stay unknown and the UI says Linux uses overcommit accounting rather than inventing a Windows-style commit
  limit. Values on this host: 32010 MB total, about 7.7 GB available.
* **Display and storage are native.** `primary_display` parses `kscreen-doctor -o` on KDE Plasma Wayland (stripping
  its ANSI colour escapes), including the primary output, current mode, VRR state and HDR state, and falls back to
  DRM connector sysfs if KScreen is absent. On the test host it reports `DP-1`, `2560x1440 @ 180 Hz`, VRR
  `Automatic`, HDR off. `storage_facts` uses `statvfs` and the longest matching mount point from
  `/proc/self/mountinfo` (`/home`: 51.6 GB free of 113 GB).
* **Performance Lab text names the actual platform.** Unavailable reasons now select Linux wording for CPU
  topology, memory, commit, display, refresh and storage instead of printing Windows API names.
* **Checks on Arch Linux, rustc 1.100.1:** `cargo test -p emblemweave --locked linux_memory_tests` (3 passed),
  `kscreen_parser` (3 passed), `linux_cpuinfo_counts_unique_cores_not_smt_siblings` (1 passed),
  `mountinfo_uses_the_longest_matching_mount_and_unescapes_spaces` (1 passed), and the ignored live probes
  `gpu::tests::lists_vulkan_profile_detail` / `prints_linux_system_profile` both passed against the real
  RX 7900 XT, RADV and KDE session. The full launcher suite and a GUI screenshot were not run in this entry.

## 2026-12-17 — Linux file-manager actions and platform-clean instructions

* **Every folder and reveal button now uses the platform file manager.** `platform::open_folder` runs
  `xdg-open` on Linux and Explorer on Windows, quotes whole paths for Explorer so commas in mod folders do
  not split the argument, and `platform::open_path` opens a mod settings file in its default application.
  `platform::reveal_file` selects the file in Explorer on Windows and opens its folder on Linux. The
  Diagnostics, Troubleshooter, Report an Issue, Saves, Setup, Cheats, Graphics, Recompile, Mods and crash
  notice buttons no longer call `explorer` directly, so they work on a native Linux desktop instead of
  failing silently.
* **Linux-visible dependency text no longer names Windows installers.** An incomplete Linux Python row now
  tells the user to install Python 3 with `venv`/`pip` (and `python3-venv` on Debian/Ubuntu) instead of
  `winget` and `EmblemWeave.exe --fetch-tools`. The Linux engine venv path (`tools/.venv/bin/python`) is now
  recognized as the venv itself, so it cannot stand in for a system interpreter that creates or repairs it.
  The Overview's winget install button is hidden unless `platform::install_supported()` is true, and a new
  test checks every Linux dependency row for `winget`, PowerShell, `python.exe`, `%APPDATA%` and
  `EmblemWeave.exe`.
* **Troubleshooter, controls, diagnostics and reports speak about the actual platform.** The Windows-only
  Intel `#72` section is hidden on Linux. The present-guard memory text says system memory/commit limit
  rather than Windows' commit limit. The report redaction note names `/home/<user>` on Linux and
  `%USERPROFILE%` on Windows. Issue reports use the actual platform and neutral compatibility wording.
  Crash reports omit the Windows event log and minidump sections on Linux and show a `crash evidence`
  section with the non-Windows note instead.
* **Checks on Arch Linux, rustc 1.100.1:** `cargo test -p emblemweave --locked --bin EmblemWeave`
  filters `deps::tests::` (21 passed), `platform::tests::` (9 passed), `issue_report::tests` (27 passed),
  `crash_report::tests` (35 passed), `report::tests` (68 passed), `pages::report_issue::` (1 passed) and
  `pages::` (66 passed; 2 `pages::trinity::tests` failures are pre-existing because no Trinity checkout is
  present at `../../../Trinity/shared/catalog.json`). The launcher test target compiled with
  `cargo test -p emblemweave --locked --no-run`. No GUI click-through was run in this entry; the
  buttons were verified by build and unit tests only.

## 2026-12-17 — Decode main module on Linux: always reachable, validated, and reversible

* **The Game Setup control is no longer hidden before a decode.** The launcher only showed the **Decoded module**
  drawer when decoded segment files already existed. Segment checks are now created as missing whenever the ExeFS
  has a `main` module, so a clean dump shows `0/3 segments` and an enabled **Decode main module** button. The
  Overview card offers the same action whenever decoding is needed, not only when another error raises the card to
  "Incomplete". An uncompressed `main` still requires the three segment files.
* **Decoding uses the launcher's Linux Python environment.** `linux::decode_python` prefers the documented build
  venv and then the managed `$XDG_CONFIG_HOME/EmblemWeave/tools/pyenv` environment. It creates the environment and
  installs `zbic` from the packaged wheels when present, falling back to the package index only when the wheels do
  not fit the interpreter. Linux error text names Python and `python3-venv` packages; it never prints `winget` or
  `py -3`.
* **Existing files are preserved.** The bridge decodes into `work/decoded-staging-<pid>`. The job reads the real
  `main` header sizes, checks `text.bin`, `rodata.bin` and `data.bin` on disk, and only then moves the staged folder
  into place. Old segments are renamed aside first and restored if the move fails. A request to replace existing
  files requires the **Replace decoded segments?** confirmation; the job also refuses an unconfirmed replacement.
  The help text names the real output folder instead of `%APPDATA%`.
* **Checks run on Arch Linux, rustc 1.100.1:** `cargo test -p emblemweave --locked decode_` (2 passed),
  `segment_checks_compare_the_files_with_the_header` (1 passed), and
  `installing_decoded_segments_keeps_old_files_on_failure` (1 passed). The full launcher suite and a GUI click-through
  were not run in this entry.

## 2026-12-13 — the host-import probe: one line instead of a failed import per pool

The `-1000072003` (`VK_ERROR_INVALID_EXTERNAL_HANDLE`) failures that held a section-heap run at about 10 fps came
from the pool import path, not from the extension: `VK_EXT_external_memory_host` is present on RADV and the driver
still refuses the section's `memfd` pages. The engine now asks the driver once, with one page of the memory it is
about to import (`Device::probe_host_import`, called from `nvn_gpu_pool.cpp` before the first import), and keeps the
answer in `DeviceFeatures::host_import_ok`. A refused probe stops every later import attempt, so a driver that says
no costs one line and the copy fallback instead of an error, a buffer and an allocation attempt per pool.

Measured on the same binary, dump and ini (Radeon RX 7900 XT, RADV NAVI31, 70 s windowed runs):

* `[memory] heap_import_private = 0` (section heap): `host import probe: this driver refused a host pointer
  (-1000072003) ... set [memory] heap_import_private = 1 (Graphics > Private game heap)`, 1 line with that code in
  the whole run, 0 `importing pool ... failed` lines, 0 `vk.memory: allocation failed` lines, 9.1 fps (the copy
  fallback, as before).
* `[memory] heap_import_private = 1` (private heap): `host import probe: a heap page imports, so pools stay
  zero-copy`, 0 lines with that code, 60.0 fps.

The probe imports the heap's own first page, not a fresh private mapping: a private mapping imports on a driver that
refuses the section, which would answer for the wrong memory. Not verified: a driver other than RADV.

## 2026-12-12 — Arch Linux desktop: native build, first real frames, and the host-import limit

The first run of this workstream on the project's own hardware: Arch Linux x86-64, Ryzen 7 5700X3D, Radeon RX 7900
XT (Mesa RADV 26.3.1), 32 GB, with the retail dump present at `/mnt/WD/FEFW/{exefs,romfs}` (28 GB RomFS). No
WSL, Wine, Proton or Windows tool took part. Versions: clang 23.1.5, CMake 4.5.1, Ninja 1.13.2, rustc 1.100.1,
SDL3 3.4.22.

* **The launcher builds and runs on Arch.** `cargo check` and `cargo build -p emblemweave --release --locked` exit
  0 (224 warnings, none of them errors) and produce a 36 MB `ELF 64-bit LSB pie` with no unresolved library. Started
  on the KDE Wayland session it opens its window, holds three `/dev/dri/renderD128` descriptors and its Wayland
  socket, runs 17 threads at 104 MB RSS, and prints nothing to stderr.
* **The runtime base builds and passes.** `build_linux.sh --tests`: `100% tests passed out of 66` in 9.9 s. The first
  attempt failed to compile `src/diag/diag_posix.cpp`, which called `::syscall(SYS_gettid)` without
  `<sys/syscall.h>`: glibc never pulled it in transitively, so `SYS_gettid` was undeclared. The include is now
  guarded by `__linux__`, and the non-Linux branch of `host_tid()` returns 0, which is what
  `platform_posix.cpp::thread_id()` already did. Windows is unaffected (the file is `#ifndef _WIN32`).
* **The native game links from the real dump.** `build_game.sh fefw` reused the existing lift
  (`work/lift/fefw`, 2.5 GB, 0 untranslated instructions) and built all six ELF archives plus a 194 MB
  `fefw` in a fresh build directory, exit 0, `ldd` clean.
* **It starts the actual game on the actual GPU.** `fefw --ini <native ini>` on the retail dump loads `rtld`, `main`,
  `sdk` and the three `subsdk` modules at their bases, registers 57 SVC handlers, creates the NVN back end on
  `AMD Radeon RX 7900 XT (RADV NAVI31)` with 24 device extensions, and logs `gfx: first frame presented: 1280x720`;
  a later line reports `first frame with 16+ draws (present 8, 35 draws)`. A 70 s windowed run ends only because
  `max_seconds` was reached: `the guest is still running`. The run summary shows 202,075 SVC calls in 27 ids with
  **0 unknown**, 6 lifted modules and 41,395 registry imports. Runs without a shader cache skip every draw
  (`no translated shader for block ...`); pointed at the existing `work/shaders/spirv` (12,088 records) the count is
  0 misses.
* **Audio plays on a real server.** The SDL3 sink reports `written 2030640, accepted 2030640, dropped 0, underruns 0`,
  so PipeWire accepted frames for the whole run. This is the playback the earlier entries could not test.
* **The open runtime problem was 4.5 fps where Windows gets 60: the guest-memory import, now ended by
  `[memory] heap_import_private = 1`.** The present pass cost 0.03 ms of GPU time and `top -H` put ~94% of one core
  in the `nvn-render` thread, so the cost was CPU-side. `nvn.pool` asked for `VK_EXT_external_memory_host` and the
  driver answered `VK_ERROR_INVALID_EXTERNAL_HANDLE` (printed as `-1000072003`) 13–16 times in the first seconds,
  after which the engine fell back to synchronized copies. Three requirements of AMD's RADV were measured with small
  Vulkan probes on this device (a `vkAllocateMemory` of a
  `VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT` import): the pages must be `MAP_PRIVATE` anonymous memory
  (a `memfd` mapping, `MAP_SHARED` anonymous memory and a `memfd` `MAP_PRIVATE` view are all refused); every page of
  the range must be committed (`PROT_NONE` anywhere in the range refuses the whole import); and the CPU mapping must
  be read-write at the moment of the pin (`PROT_READ` refused, `PROT_READ|PROT_WRITE` accepted, with no `mlock` at
  all, so the 8 MiB `RLIMIT_MEMLOCK` is not the limit). The default heap is a `memfd` section, and every import ran
  under the import freeze, which makes those pages read-only: no import could ever succeed.
* **The flag, and the before/after measurement.** `[memory] heap_import_private = 1` (on by default on Linux since
  2026-12-12; off on Windows, where the section heap imports; `NXRT_MEMORY_HEAP_IMPORT_PRIVATE`) makes `heap_create`
  use private memory, commits the range a pool import covers
  before the pin, and leaves the import freeze out of that pin. Same binary, same dump, same ini, 60 s windowed
  runs: **off — 16 refused imports, 5 copy fallbacks, 4.4–7.1 fps; on — 0 refused imports, 0 fallbacks, 60.0 fps from
  the second sample, and 60.0 fps minimum across a 100 s run** (5,815 presents, 289,983 draws, 193 pipelines, 2,911
  textures, 0 error lines, 4.7 M audio frames accepted with 0 underruns). The game now reaches its own 60 fps cap.
  Not measured: a longer session, a scene-for-scene comparison against the Windows build, and whether the skipped
  freeze can lose a guest write during a pin (issue 97). In this mode the driver pins the guest's own pages, so
  there is no separate copy for a write to land beside, but only a play session can prove that. The freeze is therefore
  left out on AMD only (`vendorID 0x1002`, RADV); NVIDIA, Intel and every other driver keep it, because they accept the
  read-only mapping and the freeze is their defense against that write. Those drivers were not measured.
* **The launcher writes the flag, so Play needs no hand-edited ini.** Graphics → Engine memory → **Private game heap**
  (`Graphics::heap_import_private`) is on by default on Linux and off on Windows. The native build writes
  `[memory] heap_import_private` into the `fefw.ini` it creates, Play rewrites the key into an ini an older build
  left behind, and the Proton path keeps its section heap. A run folder made before this change gets the key at the
  next Play; no rebuild is needed.
* **A play session through the tutorial holds 60 fps, with the right picture, clean audio and working saves.** The
  same native binary and dump ran past the boot screen into the opening cutscenes, the character creator and the
  tutorial battle. The picture was correct in all three: no missing or wrong textures, no swapped colors, no black
  frames. The frame rate stayed at 60 fps. Audio ran at 48 kHz with 0 dropped voices. The first cold run logged
  1,069 underruns, where the sink starved while the shader cache filled; no run after it logged one. The game wrote
  its saves as `save/account/.../000/Global` and `000/Auto`, and read them back, with the same names the Windows
  build uses.
* **Not verified:** mods, the controller, the Proton path (no Steam installation is present on this host), ReShade,
  upscalers, Deck hardware, and a scene-for-scene comparison against the Windows build. The launcher's **Build the
  game** button was not clicked; its steps were run by hand from the shell.

## 2026-12-10 — re-verified end to end, and the shader order file

Re-run on the same host (WSL2, Ubuntu 26.04.1, clang 21.1.8, CMake, Ninja, 16 cores) to confirm the 0.1.47 tree still
builds natively after the cheat and overlay work:

* **Runtime base:** `bash runtime/scripts/build_linux.sh --tests` exited 0 and `100% tests passed, 0 tests failed out of 65`
  in 21.67 s (61 before the SDL3 audio group and the sort groups were added). No Windows tool, SDK or Wine is involved.
* **Launcher:** `cargo check` and `cargo build -p emblemweave --release --target x86_64-unknown-linux-gnu` both exited 0;
  the binary is a 36 MB ELF in `target/x86_64-unknown-linux-gnu/release/EmblemWeave`. `--version` is not a launcher flag:
  it started the GUI, which has no display here, so the process was stopped and no version string was observed.
* **Engine:** `bash recomp/scripts/build_game.sh fefw` exited 0 and linked `work/build/fefw-linux/game/fefw`, a
  194,621,168-byte ELF PIE. The six lifted modules were reused from the lift cache; nothing from the dump is copied into
  the build. This is a build and link result, not a gameplay run: this host still has no RomFS.
* **Graphics shell and test executable:** SDL's configure needs `-DSDL_X11_XSCRNSAVER=OFF` here (an optional header SDL
  wants is absent), and the three Windows-SDK upscalers (`NXRT_UPSCALER_FSR/DLSS/XESS`) now default to OFF outside Windows,
  so `nxrt_gfx` compiles on this host with no upscaler flag. `nxrt_gfx_tests` now builds and links too: `nvn_app.h` maps its
  NVN memory through `nxrt::platform::reserve/commit`, `_aligned_malloc` and the `PROCESS_MEMORY_COUNTERS`/
  `CreateProcessA` oracles come from `tests/test_win32.h` and `/proc`, and only the Windows-only HDR test
  (`test_win_display.cpp`) and the priority boost stay guarded. `gfx_nvn_shaders` runs here: 11 passed, 0 failed, 2 skipped
  with the repository cache, the 2 pack tests being Windows-only because `ShaderCache::pack_build`/`pack_open` are still
  `#ifndef _WIN32` no-ops.
* **Shader order file:** `runtime/shader_order.txt` is runtime output (one 16-hex hash per line, appended by the engine,
  read at boot to preload the shaders and to seed the pack). It is now validated on read, stale hashes no longer enter
  the pack list, and the runtime copy is ignored by git next to the root copy. See
  [the 0.1.47 evidence](evidence/0.1.47/RELEASE_VERIFICATION.md).

## 2026-12-03 — native shader translation and cache generation

* **The native build no longer depends on a cache made elsewhere.** `linux::build_native` now runs the two shader
  stages it used to skip. It uses `tools/shaders/prebuilt/linux-x64/spirv_harness` when present; otherwise it
  stages the pinned Ryujinx sources with the new POSIX `setup_ryujinx.sh` and publishes the same self-contained
  ELF as the release workflow with `dotnet publish -r linux-x64`. It then extracts `work/shaders/corpus` from the
  user's RomFS, writes `work/shaders/programs.bin`, and translates the missing blocks into
  `work/shaders/spirv`, which is the path already written into `fefw.ini`. The completion check is the same as
  Windows: every block in `unique.tsv` needs an `ok` record in `results.tsv` **and** its `.spv`; a report that
  says `ok` after the file was deleted is treated as missing work.
* **Corpus reuse is keyed to the dump.** A `.romfs` stamp makes a second build skip extraction; a different
  RomFS path (or a missing `programs.bin`) re-extracts. `extract_corpus.py --programs-bin` writes the runtime's
  `MPRPRG01` program list beside the cache, so shader preparation has a list even on a machine that never ran the
  Windows launcher.
* **Measured with the stand-in Maxwell corpus.** The published Linux ELF (`.NET 10`, `linux-x64`, self-contained,
  41 MB) translated `tools/shaders/corpus/sascha_dksh` after `dksh_to_corpus.py`: **289 programs, 222 distinct
  code blocks, 222 `ok`, 222 `.spv`**. `spirv-val --target-env vulkan1.3` accepted all 222. The Windows runtime
  test executable then loaded that cache: `gfx_nvn_program` **10/10 passed**, including
  `set_shaders_vertex_and_fragment_from_cache`, and `gfx_nvn_shaders.corpus_all_blocks_through_shader_cache`
  found all **289 manifest rows** and loaded **222 distinct cache entries, 0 missing**. Its reflection-name
  assertion still fails for this corpus because the deko3d-built DKSH shaders bind `fp_c2`/`vp_c2` names, not
  NVN's; that is the corpus caveat already documented in `tools/shaders/README.md`, not a cache-completeness
  failure.
* **Also re-translated the existing large corpus.** `work/shaders/corpus` (12,088 distinct code blocks extracted
  earlier from the game, not generated in this session) was translated by the same Linux ELF into a separate
  output folder with `--no-val`: **12,009 `ok`, 79 unsupported compute blocks, 12,009 `.spv`**, the same counts as
  the older cache. All 12,009 modules in that output passed the full `spirv-val` validation step; the older cache
  differs on 4,538 modules because it predates the current translator, while a block translated by the current
  Windows and Linux ELFs was byte-identical. Extraction from a live RomFS and the runtime load of the large cache
  were not repeated.
* **No live dump was available:** the native GUI build was not run, extraction from a RomFS was not exercised,
  and the ASTC upload remains unverified. The core Rust report logic is covered by
  `engine::tests::the_shader_report_counts_work_not_just_files`; the Linux launcher compiles with `cargo check`
  and its 8 tests pass, including the new `linux::tests::the_translator_is_made_executable`.

## 2026-12-03 — native SDL3 audio sink and no-server fallback

* **The Linux runtime now has a real output sink.** `src/services/audio_sdl.cpp` implements the existing `AudioSink`
  contract on SDL3: a bounded stream queue (65536 source frames; drop-newest when full), the device queue as the clock,
  accepted/dropped/underrun counters, low/high queue watermarks, 2- and 6-channel formats, master volume and the same
  >100% software-gain/peak-limiter path as XAudio2. It follows the default device, reopens after device loss and asks
  SDL for the caller's rate as interleaved S16, so SDL converts to the device's format and PipeWire, PulseAudio or ALSA
  handles the host side.
* **With no audio server the game is silent, not broken.** SDL's `dummy` and `disk` drivers are rejected as playback
  devices: `auto` falls back to the null sink and logs `audio: no audio output device: using the null sink (no sound)`;
  an explicit `sdl` sink reports `audio: SDL3 audio has no output server: using the null sink (no sound)` and does the
  same. Opening the sink directly logs `audio: SDL3 audio has no output server (driver dummy): no sound` before it
  returns false. The renderer keeps running against the null sink's clock. Device enumeration returns an empty list, so
  the launcher's device menu stays empty instead of offering fake endpoints.
* **Device selection and channels:** `src/services/audio_devices_sdl.cpp` lists SDL playback devices with decimal ids,
  marks the default, and matches `[audio] device` by id or by case-insensitive part of the name (including the default
  device's name). `2` and `6` channels open; a device that refuses the format logs the failure and the audio service
  keeps running silently. The sink logs `sdl: opened <rate> Hz, <channels> channels ...` when it starts.
* **Build:** SDL3 is now a runtime dependency even with `NXRT_BUILD_GFX=OFF`. `cmake/sdl_deps.cmake` shares one pinned
  FetchContent definition between the graphics shell and the audio sink; the audio-only configuration turns off video,
  joystick, haptic, sensor, camera and dialog so a headless Linux build needs no X11/Wayland headers. Windows keeps
  XAudio2 and does not compile the SDL files. `libasound2-dev` (or `libpulse-dev`/`libpipewire-0.3-dev`) should be
  installed before configuring so SDL has a real driver to build; without them it builds dummy/disk only and the
  no-server fallback is what remains.
* **Tests:** `test_svc_sdl.cpp` covers the no-server fallback (auto and explicit `sdl`), open/close and device listing.
  CTest keeps `svc_audio_sdl` under `SDL_AUDIODRIVER=dummy` for the fallback, and adds
  `svc_audio_sdl_alsa_null`, which forces `SDL_AUDIODRIVER=alsa` with
  `ALSA_CONFIG_PATH=runtime/tests/alsa-null.conf` (the checked-in configuration whose default PCM is `type null`).
  `test_audio_sink_opts.cpp` now runs on Linux too. Result: **61/61 portable CTest groups pass** in
  `<build-dir>` (clang 21.1.8, CMake 4.2.3, Ninja 1.13.2, WSL2 Ubuntu 26.04); the dummy
  entry reports 4 passed and 3 skipped (the three device tests skip under dummy), and the ALSA-null entry reports
  5 passed and 2 skipped (the dummy-specific fallback checks skip).
* **Device path without a server:** ALSA's built-in `null` PCM gives SDL a real playback device with no sound server
  or hardware. `svc_audio_sdl_alsa_null` runs this in CI: stereo accepted-frame accounting, overfill/drop accounting
  when the null backend does not drain the queue instantly, and the 6-channel reopen all pass. Only the dummy-specific
  fallback checks skip. This exercises the SDL device open/resume and queue path, not physical output. The native `fefw`
  target also relinked with SDL3.
* **Still not verified:** actual sound (this WSL host has no PipeWire/PulseAudio/ALSA server and no device), device
  hotplug/recovery, 5.1 output, and gameplay audio through RomFS. Those need a desktop or Deck run with a real server.
  The old entries below that say "no native sink" describe the state before this change.

## 2026-12-03 — native fefw executable, launcher native mode and CI link gate

* **The native executable now links and starts.** `game-build/fefw` was ported (`fefw_main.cpp`, `fefw_cpu.h`),
  `nxrt_gfx` built, and the six native archives linked into `fefw`: 186 MB, ELF 64-bit PIE, not stripped.
  `ldd` lists only `libc`, `libm`, `libstdc++`, `libgcc_s` and the loader. `./fefw --list-gpus` exits 0 and prints
  `GPU 0 llvmpipe (LLVM 21.1.8, 256 bits) cpu ...`.
* **Headless boot reaches the runtime.** The log records ABI 3, `svc: 57 SVC handlers registered`, the Switch 2
  platform boot and an FMA3 build. It then stops at `boot: RomFS folder 'game/dump/romfs' cannot be read` because this
  host has no RomFS. That is a missing-input result, not a linker or startup failure.
* **The launcher has a real native mode.** `platform::build_supported()` checks clang, CMake, Ninja, bash and Python;
  `engine::build_steps` returns to `linux::build_native` before the MSVC/carried-toolchain path. The native build
  runs `recomp/scripts/build_game.sh fefw`, prefers the documented `tools/.venv` that contains `lz4`/`capstone`, and
  writes `fefw.ini` with real paths. `game_exe_at` prefers the ELF, `exe_defect` validates ELF64/x86-64, and `play`
  starts it directly. The Proton branch remains for a Windows `fefw.exe`.
* **CI now links the deliverable.** The `game` job creates empty `libfefw_*.a` fixtures (the lifted code is the user's
  dump and is not public), configures `NXRT_BUILD_GFX=ON` with the ASTC transcoder, links `fefw`, validates the ELF
  and run `--list-gpus`. It is a link/start gate, not a gameplay or dump test. The workflow was not executed on GitHub
  in this session.
* **Linux launcher checks:** `cargo check` exits 0 with 199 warnings; `cargo test --bin EmblemWeave linux::tests::`
  reports 7 passed, 0 failed. Windows `cargo check` also exits 0 after the shared `engine.rs`/`exe_defect` changes.
* **Still not verified:** real GPU presentation, windowing, real audio playback (the SDL3 sink is built and its no-server
  fallback is tested), controller, saves in the game, Steam/Proton, Deck hardware, and a full GUI native build. The headless run proves linking, ELF loading, Vulkan
  enumeration and runtime initialization only.

## 2026-12-03 — native recompiler wrapper and ELF guest code

* **The recompiler now runs natively.** `recomp/scripts/build_game.sh` is the POSIX counterpart to
  `build_game.cmd`: it configures CMake/Ninja with clang, selects a POSIX Python, and builds the lifted
  static archives without `vcvars64.bat`, PowerShell, clang-cl, Wine or Proton.
* **All six modules were lifted on Linux.** `main` 90,556 functions / 6,712,465 instructions; `sdk`
  45,806 / 2,120,873; `subsdk0` 1,894 / 228,919; `subsdk1` 9,796 / 601,981; `subsdk2` 1,545 /
  131,391; `rtld` 44 / 2,404. Every module reported 0 untranslated instructions.
* **The six native archives link.** `libfefw_main.a` (153.9 MB), `libfefw_sdk.a` (53.5 MB),
  `libfefw_subsdk0.a`, `libfefw_subsdk1.a`, `libfefw_subsdk2.a` and `libfefw_rtld.a` are ELF archives.
  `fefw_link_check` is a native ELF and prints `ok` for all six module descriptors at ABI 3, including
  90,556 `main` functions and 45,806 `sdk` functions. The check provides a stub for the runtime HLE
  routine `nx_hle_zstd_multiframe`; that routine is not yet linked into a native game runtime.
* **The guest ABI is a CI gate.** `recomp/tests/native_guest_abi.cpp` compiles and runs with the same
  C++20, `-mcx16`, no-exceptions/no-RTTI flags as lifted code. It checks ABI 3 and the `NxModule` layout.
* **CMake no longer assumes Windows on POSIX.** `NX_PYTHON` selects `tools/.venv/bin/python` or the
  interpreter CMake finds, `NX_OPT` defaults by compiler family, and `fefw_link_check` uses C++ flags
  rather than `/w /EHs-c- /GR-` on non-MSVC hosts.
* **What is still absent:** `nxrt_gfx`, a native audio sink, the real runtime HLE zstd integration, a
  portable game entry point and a `fefw` executable. The recompiler result is not a game launch or
  gameplay test; `platform::build_supported()` remains false on Linux.

## 2026-12-03 — native runtime link smoke, full portable tests and a pipeline map

* **The runtime now links into a native ELF and starts.** `runtime/tools/linux_link_check.cpp` forces the full
  portable runtime through the linker, calls `nxrt::init()` with the Windows-only diagnostics disabled and shuts it
  down. It is a link/start smoke test, not a game entry point: it does not open a window, create a Vulkan device,
  play audio, load a dump or execute guest code.
* **The reproducible Linux build script is in the tree.** `engine/fefw-recomp/runtime/scripts/build_linux.sh
  --tests` configures and builds the full runtime base and runs every portable CTest group. It refuses to describe
  its output as a game build.
* **Results (WSL2 Ubuntu 26.04, clang 21.1.8, CMake 4.2.3, Ninja 1.13.2, x86-64):** configure succeeded; 118
  build steps produced `libnxrt.a` (6.3 MB) and `nxrt_linux_link_check` (3.9 MB); the smoke ELF printed
  `runtime linked and initialized (recomp/include/nxrecomp/ctx.h, ABI version 3)`; 59/59 CTest groups passed in
  15.68 s. The groups include the platform self-test, runtime E2E, EH, loader, IPC, services and `fefw_sort`.
* **What is still absent:** `nxrt_gfx` is not in the Linux build, there is no SDL3 audio sink, the six lifted
  libraries are still COFF/MSVC objects, `fefw_main.cpp` is Win32-only, and the launcher still refuses native
  builds. The pipeline map with every stage and blocker is [LINUX_BUILD_PIPELINE.md](LINUX_BUILD_PIPELINE.md).
* **Windows is untouched by the code change:** the new executable target and test are guarded by `if(NOT WIN32)`.
  Windows CI was not run in this session, so no Windows regression result is claimed here.

## 2026-11-30 — setup no longer dead-ends, and the native runtime links

* **The Linux first-run guide no longer stops on a screen it cannot complete.** It used to force the Windows
  "Install the build tools" step whenever the dependency report had blocking rows — which on Linux is every row,
  because the detectors are Windows tools — so `Continue` could never enable. The guide now skips that screen on a
  host that cannot build (`platform::build_supported()`), carries a stored Windows step to the engine screen, and
  explains that the engine is built on Windows and pointed at here. The Overview setup list shows the compatibility
  runner instead of a "Build tools" row that could never be true. `guide_step`/`screen_number` are pure functions
  with unit tests; one of them also pins that a built, validated install is never sent back by a stale tools report.
* **The launcher knows when the game is running on Linux.** `cheats::process::find` reads `/proc`: the game's
  `comm`, or a Wine/Proton wrapper whose arguments name `fefw.exe`. The answer is cached for 500 ms because several
  pages ask every frame. This restores the "close the game first" guard on the Saves and Mods pages, and the
  running state on Overview. Tests use a fake `/proc` tree and cover the Proton wrapper, the launcher itself and
  non-numeric entries. Memory reading is still Windows-only, as documented.
* **Free space is real on Unix.** `storage_manager` returned `u64::MAX` for every Unix path, silently disabling
  every low-space check. It now uses `statvfs` (through `libc`) and resolves a not-yet-created folder to its
  nearest existing parent. The `ew-storage` console prints free and total space from the same function. Tests cover
  both.
* **`crash_set_memory_hint` exists on POSIX.** `mem/memory.cpp` calls it on every platform, but only the Win32
  diagnostic source defined it, so `nxrt_tests` failed to link on Linux. `diag/diag_posix.cpp` now keeps a memory
  hint in its own buffer and writes it into the signal-handler report before the setup hint. With that, the full
  runtime — not just the platform layer — links.
* **One launcher test assumed Windows wording.** `a_damaged_executable_is_refused_before_launch` required "Build the
  game" in a message that says "rebuild it" on Linux, where the launcher cannot build. It now expects each host's
  actual recovery action.

Evidence (Ubuntu 26.04 under WSL2, clang 21.1.8, rustc 1.100.1):

```
cargo test -p emblemweave --locked                    658 passed, 0 failed, 12 ignored
cmake -S engine/fefw-recomp/runtime -B build -G Ninja \
      -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
      -DNXRT_PLATFORM_ONLY=OFF                        configured
cmake --build build -j                                215 targets, exit 0
ctest                                                 51/55 groups passed
python3 tools/package_linux.py --version 0.1.43 \
      --launcher target/release/EmblemWeave \
      --out-dir dist                                 200 files, 14 folders, verify ok
```

The archive is launcher-only: CI cannot build a playable engine (it is compiled from the player's own dump), so
`--engine` is how an engine-backed archive is made on a machine that has one.

## Milestone A — native launcher with Proton compatibility

### What changed

* `apps/emblemweave/src/linux.rs` (new)
  * Detects Steam under `~/.local/share/Steam`, `~/.steam/steam`,
    `~/.steam/root` and the Flatpak path; reads `libraryfolders.vdf` for extra
    libraries.
  * Picks Proton Experimental, else the newest numbered Proton, with
    `PROTON_DIR` as an explicit override.
  * Uses the Steam Linux Runtime `_v2-entry-point` when the Proton
    `toolmanifest.vdf` requires it, then `proton waitforexitandrun`.
  * Falls back to `umu-run` (with `GAMEID=0`) and then `wine`.
  * Builds `STEAM_COMPAT_DATA_PATH` under
    `$XDG_DATA_HOME/EmblemWeave/proton` and passes
    `STEAM_COMPAT_CLIENT_INSTALL_PATH`.
  * Computes `STEAM_COMPAT_MOUNTS` for dumps outside the home folder, `/mnt`,
    `/media` and `/run/media`; a path containing `:` is refused.
  * Writes/repairs `fefw.ini` with `Z:` paths, the launcher save folder and the
    shader caches, so a game folder copied from Windows does not keep
    `C:/Users/...` paths.
  * Adds `fefw.exe` to every signed-in Steam account by editing binary
    `shortcuts.vdf`; it refuses unknown layouts, keeps a
    `.vdf.emblemweave-backup`, writes a temporary file and renames it, and asks
    a running Steam to quit first.
* `apps/emblemweave/src/engine.rs`
  * `play` prepares the Linux run configuration, rewrites paths after the save
    reconciliation, and starts through `linux::start`.
  * The Windows command construction is unchanged and remains in the
    `#[cfg(not(target_os = "linux"))]` branch.
  * `ready()` on Linux accepts a built `fefw.exe`; the run configuration is
    written from the chosen dump on the first Play.
* `apps/emblemweave/src/pages/overview.rs`
  * Linux shows the Proton compatibility target and an **Add to Steam** button.
* `apps/emblemweave/src/platform.rs`
  * The unsupported-build message now names the prebuilt-engine/Proton route
    instead of saying Linux is merely "planned".
* `tools/package_linux.py` (new)
  * Stages the native launcher, the prebuilt `fefw.exe` and its DLLs, shader
    caches, ReShade presets and a Linux README into a deterministic `.tar.gz`.
  * Sets the launcher executable bit, uses only `/` separators, and runs
    `tools/verify_archive.py` before reporting success.
* `tools/tests/test_package_linux.py` (new)
  * Builds a synthetic archive and asserts POSIX names, the engine binary and
    the executable bit.
* `.github/workflows/linux.yml` (new)
  * Runs the native launcher tests, the POSIX platform self-test, and the Linux
    archive checks on Ubuntu. It does not publish a release.

### Architectural decisions

* The first release uses the **Windows engine through Proton**, matching the
  reference project's model. This is not a native Linux engine and is not
  described as one.
* The launcher stays native Linux. Running the old Windows launcher under
  Proton was not chosen: it still reaches Windows-only setup paths (`winget`,
  `vcvars64.bat`) that cannot work in a Proton prefix.
* The Steam shortcut targets `fefw.exe`, not the launcher. Steam then applies
  its own Proton compatibility tool, which is the path that works in Game Mode;
  the launcher's own Play path uses the detected Proton for Desktop Mode.
* `Z:` paths are generated at launch. The runtime is a Windows program and
  expects Windows path syntax even when the host is Linux.

### Tests executed in this session

| Command | Result |
|---|---|
| `cargo check -p emblemweave --target x86_64-unknown-linux-gnu` (WSL Ubuntu) | exit 0 |
| `cargo test -p emblemweave --target x86_64-unknown-linux-gnu --bin EmblemWeave` | 438 passed, 0 failed, 7 ignored |
| `cargo test -p emblemweave --bin EmblemWeave` (Windows) | 443 passed, 0 failed, 13 ignored |
| `cargo check -p emblemweave` (Windows) | exit 0 |
| `python3 -m unittest tools.tests.test_package_linux -v` | 1 passed |
| `tools/package_linux.py --version 0.1.42 --launcher <Linux ELF> --engine <built checkout>` | archive created; `tools/verify_archive.py` reports 188 files in 23 folders |
| CMake POSIX platform build + `ctest` | 1/1 `platform` passed |

The launcher test suite as a whole was not run on Linux in this session; the
filtered runner/VDF/path tests were. The full Windows suite was run after these
changes and passed.

### Not verified

* No real Linux desktop launch: no Steam installation, Proton prefix, Vulkan
  driver or game dump was exercised in this environment.
* No Proton compatibility run; WSL does not provide the Steam Linux Runtime.
* No Steam shortcut was written to a real `shortcuts.vdf`; the parser and
  writer are tested against synthetic binary data and a byte-for-byte round
  trip.
* No Steam Deck, Game Mode, gamescope, suspend/resume, controller, audio or
  shader-cache verification.
* No native Linux engine build. The POSIX platform layer is still the only part
  of `nxrt` that builds on Linux.

### Known limitations

* The Linux package must contain a prebuilt `fefw.exe`. There is no Linux-side
  compiler for the Windows engine, and this branch does not add one.
* Translated shaders are produced from the player's own dump, so a public
  archive does not ship them. `tools/package_linux.py --include-caches` creates
  a private archive with a Windows build's shader cache; without it the Linux
  launcher still has no `Prepare shaders` step. That step is the next usability
  gap before a fresh Deck install can play without copying a Windows folder.
* Add to Steam writes the game executable, not the launcher. Changing launcher
  settings after adding the shortcut does not change the shortcut; the runtime
  reads `fefw.ini` from the run folder at every start.
* Flatpak Steam needs filesystem overrides for folders outside its sandbox;
  the status message does not yet print the exact `flatpak override` command.
* The shortcut writer requires Steam to be closed. The launcher asks it to
  quit and restarts it, but a Steam that takes longer than 45 seconds is
  reported rather than forced.
* AppImage packaging is not implemented. The tar.gz is the reproducible format
  in this branch.

## Milestone B — native Linux engine

### First pass — 2026-11-29

The host-call move has started and the runtime library now compiles on Linux.

* `src/eh/unwind.cpp` and `src/host_device.cpp` are on `nxrt::platform`. The unwinder ends the process through
  `platform::process_exit` instead of `TerminateProcess(GetCurrentProcess(), …)`; the handheld check reads SMBIOS through a
  new `platform::smbios_string` (the registry's BIOS key on Windows, `/sys/class/dmi/id` on POSIX) and the environment through
  `std::getenv`. Neither file has a `_WIN32` branch or a `windows.h` include left, and both compile and link on Linux.
* `third_party/dav1d/config/config.h` had every aligned allocator switched off — it is a Windows-only generated config — so
  `mem.h` stopped the build with `#error No aligned allocation functions are available`. POSIX builds use `posix_memalign` now.
* `src/media/movie_vdec.cpp` uses `platform::tick_count_ms` and `platform::ThreadPriority` in place of `GetTickCount64` and
  `THREAD_PRIORITY_*`; `src/media/movie_stats.cpp` answers with zeroed counters where no movie decoder is built, so
  `timestep.cpp` links without the Windows-only movie backends.
* `tests/test_win32.h` gives the test sources the eight Win32 names they use (sleep, process and thread ids, aligned malloc,
  `VirtualAlloc`/`VirtualFree`/`VirtualProtect`/`VirtualQuery`, the environment, the temp path) in terms of the platform layer.
  20 test sources that drive `CreateProcess`, affinity masks, SEH, `CreateFileW`, or a Windows-only subject are listed in
  `CMakeLists.txt` and left out of the Linux build, with their CTest groups.

Measured on Ubuntu 26.04, clang 21, Release: `ninja nxrt` links `libnxrt.a`; all 64 test sources compile; `nxrt_tests` links
with no undefined symbols, through one `*_posix.cpp` per Windows-only area (ftrace, gauge/hitch, diag/crash/watchdog/symbols,
memguard, the FFmpeg movie backend, modapi/XAudio2, test tooling, the HDR note); each states what works and what is
absent. logfault is a real implementation on both platforms now (`platform::module_path` / `platform::process_exit`), so `lm`,
`fatal:u` and `fatal:p` are served on Linux too. `ctest`: 55 entries, all pass (a build without `NDEBUG`, so the ported
debug assertions are live); `tests/lift` is off on non-Windows because its guest ELFs need the Windows LLVM toolchain.

The four groups that used to fail are now fixed rather than excluded:

* `svc_audren_gen` and `svc_audren_srva`: two ported C# `Debug.Assert`s that a non-NDEBUG build enforces.
  `BehaviourInfo::AppendError` asserted `ErrorCode == Success`, which every call site contradicts (each one only appends a
  non-success code), and the generator's circular-buffer case created a sink that had never run `Update`, so its
  `AddressInfo` was empty and the command asserted a zero buffer address. The assert now checks the intended non-success
  invariant, and the test attaches the sink to a mapped `MemoryPoolInfo` first.
* `svc_misc`: `caps:su` was Windows-only because `album.cpp` used WIC and `_WIN32` path/clock calls. `album.cpp` now builds
  everywhere: `platform::module_path` and `localtime_r` replace the Win32 calls, WIC still encodes on Windows, and other
  platforms use a small PNG encoder (8-bit truecolor, stored deflate) with no extra dependency. The test also checks the PNG
  signature and IHDR size now.
* `svc_time`: `alias_free` called `platform::release_fixed(base, 0)`. `VirtualFree` ignores the length, but `munmap` rejects
  zero with `EINVAL`, so the view stayed mapped; the test's next map at the same address then failed with `0xD401`. The alias
  reservation now records its full length and passes it to `release_fixed`.

`svc_timezone` builds the host rule from the host zoneinfo database, sharing the table-packing and validity code with the
Windows branch, and the two host-clock cases pass because the test client copies a service's buffer writes back when the
call returns instead of waiting for the request object to die. `loader` used to fail one page-protection case because the
test-side `VirtualQuery` shim named protections in Windows `PAGE_*` values while the `PAGE_*` macros here are `PROT_*`; the
loader itself applied the right flags.

The lifted libraries are still MSVC objects, and audio is still XAudio2, so this is a compile milestone, not a playable one.

## Integration onto `main` — 2026-11-29

The launcher half of this workstream is no longer a branch experiment. `linux.rs`, the `engine.rs` Linux launch
path, the Overview integration, `tools/package_linux.py` and the Linux workflow were applied onto `main`; the
stalled engine-side commits stayed on `linux/steam-deck`, because a half-ported `nxrt` is not something `main`
should carry.

| Check | Command | Result |
|---|---|---|
| Windows suite, after the merge | `cargo test -p emblemweave` (windows) | 614 passed, 0 failed, 22 ignored |
| Release launcher, Linux | `cargo build -p emblemweave --release --locked --target x86_64-unknown-linux-gnu` | 3m58s, 29 MB ELF |
| Shared library closure | `ldd target/.../release/EmblemWeave` | `libc`, `libm`, `libgcc_s`; no unresolved entry |
| Packaging tests | `python3 -m unittest tools.tests.test_package_linux` | 2 passed (engine and launcher-only forms) |
| Archive | `tools/package_linux.py --engine …` | 213 files / 29 folders / 110 MB, `verify_archive.py` clean |
| Checksums | `sha256sum -c SHA256SUMS` | OK |
| Reproducibility | two independent packages | identical digest `976ae8cb…` |
| Fresh extraction | untar into a new folder, run it there | window opened, `data/engine.txt` found the bundled engine |
| Shutdown | ICCCM `WM_DELETE_WINDOW` | exit 0; no abort |
| Persistence | after that close | `data/config.json`, valid JSON, 24 keys |

The Linux suite also found a real portability bug: `settings_files` walked a folder with `read_dir` and kept the
filesystem's order, so a mod update named the same two changed files in the opposite order on ext4 and on NTFS.
It now sorts. The failing test is the regression test; the Windows suite stayed at 614 passed, 0 failed.

Two findings from those runs are worth keeping:

* Building the archive on a Windows filesystem loses the launcher's executable bit, because NTFS reports mode
  `0666`. `pack()` now sets that entry's mode explicitly, so the archive is correct wherever it is built.
* `xdotool windowclose` destroys the X window and winit 0.30.13 then panics on `TranslateCoordinates`; the ICCCM
  client message a desktop sends exits cleanly. The abort was the test harness, not the launcher.

### Distribution format

`tar.gz` is the chosen format. It preserves POSIX modes, needs nothing beyond the distribution's libraries, works
from any writable folder, and matches the Windows zip's unpack-and-run model. The alternatives were evaluated and
rejected for now:

* **AppImage** would add a FUSE runtime dependency and a per-launch extraction step, and it still cannot supply the
  engine, because the engine is the Windows build started by Steam's Proton, which lives outside the image.
* **Flatpak** is the strongest sandbox and the worst fit: the launcher must read a dump anywhere on disk, create a
  Proton prefix, and write Steam's `shortcuts.vdf` under `~/.local/share/Steam`. Inside the sandbox that needs broad
  filesystem overrides, and it needs a shared-module runtime build the project does not produce.
* **`.deb`/`.rpm`** would suit a prebuilt engine; today the payload is a launcher plus an engine the player builds,
  and a system package fights the portable first-run behavior.

## Blockers requiring intervention

1. **A real Linux desktop with Steam and Proton.** Needed to verify Play,
   prefix creation, Vulkan presentation, audio, and the Add to Steam flow.
2. **A Steam Deck or Bazzite installation.** Needed for Game Mode, gamescope,
   controller, suspend/resume and performance claims. WSL cannot stand in.
3. **A prebuilt engine artifact in CI.** The Linux package needs `fefw.exe`;
   the current Windows release workflow packages sources, not a built engine.
   Producing that artifact is a release-engineering decision.

## Next concrete task

Run the native launcher on a Linux desktop with Steam + Proton Experimental and
a real dump, capture `fefw.ini`, the launcher log and the first-frame line from
`fefw.log`, then repeat from Game Mode through the generated shortcut. Any
failure in runner discovery, `STEAM_COMPAT_MOUNTS` or `shortcuts.vdf` should be
fixed on this branch before the package is called release-ready.
