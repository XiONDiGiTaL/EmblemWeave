# Windows 11 reliability initiative

**Status date:** 2026-12-15. This page tracks the work after 0.1.47 that makes EmblemWeave more reliable on Windows 11. It keeps source-level work, automated tests, and real-hardware validation separate. No release version is changed here.

## What already existed in 0.1.47

Do not duplicate these; keep them working:

- Automatic crash reports for an unexpected game exit: `docs/` and `apps/emblemweave/src/crash_report.rs`. They already record the verdict, exit code, Windows exception names, launch and end times, GPU/driver lines, the engine's log, ReShade state, caches, activity, and optional per-user Windows Error Reporting minidumps (`Diagnostics > Turn on Windows crash dumps`).
- Windows Application Error / WER event lookup (`wevtutil`) with the event block quoted in the report.
- Build status and launch status are separate flags; a successful build is not stored as a successful game launch. Recovery uses first-frame evidence before it clears the graphics failure counter.
- A packaged-release verify path already exists: `tools/verify_archive.py`, `tools/verify_install.py`, `tools/release_manifest.py`, and the packaging checks in `tools/package_release.ps1`.
- Save safety: checksum and native-zstd validation, numbered `.orig`/`.bak` copies, read-back verification and atomic replacement in `savefile.rs`; whole-save backups and verified restore in `saves.rs`; read-only pre-Play slot verdicts (`slot_verdicts`, `current_save_check`, `save_check_text`).
- Display-state restore for issue #78 is implemented in the engine (`runtime/src/gfx/play` display-state capture and restore); the launcher does not change global Windows display settings. Forced process termination and OS crashes cannot be guaranteed to restore state.

## Changes in this pass

### Crash report and startup stage tracking (Priority 0)

- **The final engine log is kept when a run writes nothing new.** If `fefw.log` has nothing past the launch offset, the report keeps the whole existing log (up to 128 KiB) or its last 200 lines with a `note:` explaining it predates the launch. GPU lines from a stale log are marked as coming from an earlier run.
- **Exit code 2 has a named reason.** The engine calls `ExitProcess(2)` from `svcBreak` (the guest aborted itself); the report says so instead of using the generic nonzero wording.
- **Last completed startup stage.** `crash_report::last_completed_stage` reads engine-owned markers in order: graphics adapter selected, graphics device created, shader cache loaded, first frame presented, and the first frame with 16+ draws (gameplay scene ready). The report shows this as `last completed startup stage` next to `first frame presented`.
- **Faulting module and exception from the Windows event.** `crash_report::parse_event_fault` extracts the faulting application, faulting module, module path, and exception code from an Application Error event and puts the decoded exception name and module into the incident block (`Windows event fault`).
- **Minidump support is unchanged and remains opt-in** because a dump contains process memory and takes disk space.

### Diagnostic Summary action (Priority 1)

- **Copy diagnostic summary** is on the Diagnostics page. It copies one redacted text block: launcher version and build commit, Windows version, CPU and chosen build, RAM/commit, Vulkan adapters and driver, active graphics configuration, ReShade, caches, game title/version/title ID/build ID, data checks, built-game state, installed and enabled mods, the last completed game startup stage, the last 30 lines of `fefw.log`, the newest launcher log path, and the newest crash report's incident block. It is generated locally and never uploaded.

### Save Health Check (Priority 1)

- **Copy save health check** is on the Saves page's Backups section. `saves::save_health_text` builds a read-only report: every recognized slot with its checksum, structure and native-zstd verdict; backups beside each slot; whole-save and profile backups with slot counts; recoverable saves; leftover interrupted-write markers; and the configured/effective save location status. It never writes, moves, renames or deletes a save.

### Mod safe mode (Priority 2)

- **Per-launch Mod safe mode.** The Mods page has a **Launch mode** section with a **Mod safe mode** toggle. When it is on, Play starts the game with `NXRT_FS_DLL_MODS=0` in the child process environment. The runtime checks that variable before `[fs] dll_mods` in `fefw.ini`, so the run loads no code mod DLL (`exefs/*.dll`), including Trinity Core. Mod folders, enabled/disabled state, `fefw.ini`, archive handling and deterministic name ordering are not changed. RomFS mods and built-in ExeFS patches stay active. Normal Play passes no override, so an existing user `[fs] dll_mods` setting still applies.
- **Clear active mode.** The Mods page shows a `Safe mode: ON` / `Normal mode` pill and how many enabled code mods will be skipped. The Overview hero shows a safe-mode pill and ready text, and the Play toast names the mode. The Diagnostics page shows the launch mode above its tabs. The diagnostic summary and automatic crash reports contain a `[Mods]` / `== mods ==` line with the launch mode; the summary also names the enabled code mods skipped and the latest engine mods report's code-mod state.
- **Regression tests** cover the safe-mode switch and labels, the `NXRT_FS_DLL_MODS=0` launch environment only when selected, config default/round-trip, the diagnostics `[Mods]` line, and that selecting safe mode leaves mod folder names, enabled flags and deterministic order unchanged (RomFS-only, enabled code DLL, disabled code DLL, and Trinity Core fixtures). Archive safety code is unchanged.
- **Limits.** A real Windows game launch with a code mod and with safe mode on was not run in this pass. The runtime side is verified from its source: `config.cpp` puts the environment variable above the INI value, and `mods_dll.cpp` skips all code-mod DLLs when `dll_mods` is false. The switch covers the runtime's `exefs/*.dll` mod loader; code outside that loader is out of scope.

### Reproducible Windows release validation (Priority 0)

- **`tools/validate_windows_release.ps1`** checks an extracted release:
  - extracts the zip into a path containing spaces;
  - locates `EmblemWeave.exe`;
  - when `release-manifest.json` is present, checks the zip SHA-256 and every listed file's size and SHA-256;
  - runs the packaged `EmblemWeave.exe --print-requirements` as a read-only smoke test;
  - prints PASS/FAIL lines and exits non-zero on a failure.
- **`.github/workflows/release-validation.yml`** parses the new script with the other release scripts and has a `windows-package` job on `windows-latest`. That job stages the pinned shader-translator sources, runs `tools/package_release.ps1 -RequireConfigureCheck` to build the real release zip, and runs `tools/validate_windows_release.ps1 -Zip target/pkg/EmblemWeave-v<version>-windows-x64.zip -Manifest target/pkg/release-manifest.json` without `-SkipLauncherSmoke`. It checks the manifest, extracts the zip into a path with spaces, and runs the packaged `--print-requirements` smoke test.
- The clean-machine scenarios below still require a real Windows 11 machine or VM and a legal game dump. See the manual procedure.

## Manual Windows 11 validation procedure

Run this on a clean Windows 11 x64 install or VM with a standard (non-administrator) account. Keep a copy of the original save folder and its hashes before the session. Do not use a real save as the only copy.

1. **Prepare the release.** Download `EmblemWeave-vX.Y.Z-windows-x64.zip`, `release-manifest.json`, and `SHA256SUMS` from the release page. Record their SHA-256 values.
2. **Static package check.** Extract the zip into `<install-folder-with-spaces>\EmblemWeave-vX.Y.Z` (spaces in the path). Run:
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File tools\validate_windows_release.ps1 `
       -Zip "<path>\EmblemWeave-vX.Y.Z-windows-x64.zip" -KeepExtracted
   ```
   Pass: the script exits 0; manifest hash checks and `--print-requirements` pass. Save the output.
3. **Long path check.** Copy the extracted folder to a path of at least 200 characters (for example under `<install-folder-with-spaces>\<long repeated folder name>\EmblemWeave`). Run `validate_windows_release.ps1 -InstallRoot "<that path>" -SkipExtract -KeepExtracted`. Pass: exit 0. Record the path length and whether Windows long-path support is on.
4. **First launch with missing tools.** Run `EmblemWeave.exe` as the standard user with a PATH that has no Visual Studio, CMake, Ninja, Python, or NASM (or on a machine where they are absent). Open Requirements. Pass: the launcher opens; missing tools are named with install hints; no crash report is written.
5. **Dependency discovery and toolchain setup.** Use the launcher's toolchain/dependency actions. Pass: every tool is found or installed and verified with its version; `--check-toolchain` reports the same state. Save its output. Do not change system settings outside the documented toolchain folders.
6. **First-time compilation.** Point Game Setup at the test dump. Press **Build the game**. Pass: the build finishes with all stages complete; the log file is written under the data `logs` folder; the result says the build succeeded, **not** that the game launched. Save the final job log.
7. **Incremental compilation.** Press **Build the game** again with no changes, then after enabling or disabling one RomFS-only mod. Pass: no full rebuild happens; only the needed files are rebuilt; the result is consistent.
8. **Game startup.** Press **Play**. Pass: the first frame is presented, the window shows the game, and `data\play\fefw.log` contains the startup stages. If startup fails, check that a crash report exists with the incident, `last completed startup stage`, faulting module (if Windows logged one), and the engine log section.
9. **Game shutdown.** Quit from the game menu, then close the launcher. Pass: no crash report is written; display state (HDR, resolution, refresh rate) matches the state recorded before launch; no `fefw.exe` process remains. Record before/after display settings.
10. **Save preservation.** Before Play, hash every file in the save folder. Load a test save, make a small permitted change or autosave, quit, and hash again. Pass: the original files not written by the game are unchanged; the game's own writes are readable; backups exist where expected; the Save Health Check reports the same slots. Never test on the only copy.
11. **Log generation.** Confirm the build log, `fefw.log`, and the diagnostic summary are present and redact the Windows user folder. Pass: no secrets or account names are copied into the summary.
12. **Packaged executable vs development build.** Steps 2, 4, 8 and 11 must use the extracted zip's `EmblemWeave.exe`, not `target\debug` or `target\release` builds.

### Checks run for this pass (2026-12-15)

- `cargo test -p emblemweave --bin EmblemWeave mod_safe_mode`: **3 passed, 0 failed** (config default/round-trip, launch environment switch, and safe-mode skipping without folder or order changes).
- `cargo test -p emblemweave --bin EmblemWeave`: **1086 passed, 0 failed, 34 ignored** (latest run; the new mod and config tests passed).
- `cargo test -p emblemweave --bin EmblemWeave crash_report::`: **37 passed, 0 failed**.
- `cargo test -p emblemweave --bin EmblemWeave report::`: **70 passed, 0 failed** (includes `report::`, `issue_report::` and `runtime_report::` tests).
- `cargo test -p emblemweave --bin EmblemWeave saves::tests::a_save_health_check`: **1 passed, 0 failed**.
- `cargo fmt --all -- --check`: passed.
- `cargo clippy -p emblemweave --all-targets --locked -- -D clippy::suspicious -D clippy::perf`: passed (existing repository warnings remain; no denied lint fired).
- PowerShell syntax parse of `tools/validate_windows_release.ps1`: passed. A synthetic release zip with spaces in its path passed the manifest checks, and a corrupted manifest hash produced exit code 1. This tests the validator logic, not the packaged launcher.

### Automated CI limits

`windows-latest` parses the PowerShell scripts, runs `cargo test -p emblemweave`, and the `windows-package` job builds the release zip and runs `validate_windows_release.ps1` against it, including the packaged `--print-requirements` smoke test. It still cannot provide a clean user profile, a non-administrator desktop session, real display hardware with HDR, a Vulkan driver reset, or a legal game dump. Those rows stay manual and must not be reported as automated. The new job is configured locally but had not run in GitHub Actions when this page was updated.

## Known limitations and open issues

- A clean Windows 11 non-administrator machine with real display hardware was not available for this pass. The validation workflow and script are added and their syntax and local checks are tested; the full scenario matrix remains unverified on hardware. The new `windows-package` CI job has not yet run on GitHub from this checkout.
- The engine's exit-code-2 meaning comes from `engine/fefw-recomp` source (`svc_break` calls `process_exit(2)`); no retail startup failure was reproduced locally.
- Issue #160 (startup crash on 0.1.46) is not closed. The report defects it exposed are fixed; the reporter's own Vulkan/ARM64-DLSS/cache causes remain unconfirmed.
- `#143` (near-null crash, Chapter 6), `#121` (shader/ReShade startup crash), and `#77` (return-to-title crash with a damaged save) are separate failures and are not claimed fixed by the reporting changes.
- `#78` is closed in the tracker; display restore is implemented in the engine, but forced termination or an OS crash cannot guarantee restoration.
- Runtime stability items (`#37`, `#76`, `#70`, `#75`) need instrumentation and long runs on real hardware; no leak or intermittent crash is claimed fixed.
- **Save Health Check** is added as a read-only clipboard report on the Saves page (`saves::save_health_text`): recognized slots with checksum/structure/native-zstd verdicts, per-slot and whole-save/profile backups, recoverable saves, interrupted-write markers, and configured/effective location status. It does not modify saves. Timestamped profile snapshots beyond the existing backup rotations and one-click rollback beyond the existing verified restore are not added in this pass.
- Mod safe mode is added as a launch-time switch (see above). Mod compatibility/dependency declarations are not added in this pass; existing archive safety and deterministic name ordering are unchanged.
- Build pipeline items (`#128`, `#115`) are not changed in this pass.

## Recommended next steps

1. Run the manual matrix on a clean Windows 11 VM/profile and record results in `docs/evidence/`.
2. Run the new `windows-package` job on GitHub Actions and fix any runner-only packaging or smoke-test failures it reports.
3. Add timestamped profile snapshots plus verified one-click rollback that builds on the existing read-only Save Health Check and backup rotations.
4. Add engine-side startup-stage markers for the build-to-first-frame path (shader translation, pipeline prewarm, device creation) and feed them into the same report field.
5. Add soak instrumentation for #37/#76 (RAM/commit, VRAM budget, audio allocations/underruns, frame-time percentiles) and run 30/60/120-minute sessions.
