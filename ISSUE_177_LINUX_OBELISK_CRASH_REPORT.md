# Issue #177: Native Linux Obelisk Interaction Crash Report

GitHub issue #177 was not commented on, closed, reopened, labelled, edited, assigned, or otherwise modified.
No new issue or pull request was created, and no branch was merged or pushed.

## Original symptoms

- Affected release: EmblemWeave v0.1.47 (issue build `12346c16`; the attached report names launcher `0.1.47 (f2148c76)`).
- Platform: native Linux x86_64, CachyOS, external merged `131072` RomFS (252,686 files), Vulkan/NVN, 60 FPS target, 1280x720 internal / 2560x1440 output, TAAU on, ReShade off.
- After completing Dietrich's route, returning to the Obelisk Chamber and committing `000/Global` and `000/Auto` saves, the game crashed.
- Reloading the save in the Obelisk Chamber worked, but interacting with Dietrich's obelisk or another obelisk crashed again immediately.
- The launcher crash popup claimed that `game/dump/romfs` could not be read even though the configured merged RomFS was valid and the game had been running for almost two minutes.

## Reproduction results

### Gameplay reproduction: not available

The route-completion, chamber and obelisk interaction sequence could not be reproduced or interactively validated here.
The workspace has no usable Fortune's Weave dump (no ExeFS or RomFS; only the small repository test fixture `tiny.nup`) and no save data containing a completed route (`000/Global`, `000/Auto`) to load.
The lifted game code does not have editable obelisk or dialogue handler source in this checkout; those paths execute inside the lifted game modules and game data.

Consequently, the exact guest call chain and event/dialogue tables touched by an obelisk interaction were not traced at run time.
No claim of successful gameplay verification is made.

### What was run instead

- The full native Linux `fefw` executable was built.
- The executable was launched from a temporary run folder with a deliberately missing RomFS to exercise runtime start-up, the main-stack log line, stale fatal cleanup, the resolved RomFS path in `fefw_fatal.txt`, and the early missing-RomFS exit path. This is runtime launch validation, not gameplay validation.
- Synthetic runtime tests exercised real worker stack allocation, real main-stack raising, a real worker stack overflow writing a crash report from the alternate signal stack, and a real unhandled `SIGSEGV` passing through the write-watch page-fault handler.

## Crash-log findings

The attached crash log was inspected locally as `EmblemWeave_Crash_2026-12-19_20-28-55.log` (375 lines; local copy `target/issue177-crash.log`).

- Launcher: EmblemWeave 0.1.47 (`f2148c76`), Linux, release build, x86_64.
- Incident: launched 2026-12-19 20:27:03, ended 20:28:55, run time 1 min 52 s, phase "gameplay, after the first presented frame".
- Exit code: `(not available)`. Crash file written by this run: `no`.
- Verdict reason: "the game process ended without a readable exit code; its log has an error in the final lines".
- Game log: 190,144 bytes. The last lines are normal NVN/gfx activity, ending at about 109.49 s with:
  `nvn.prewarm: prewarm so far: ... (0 failed) ...`
  There is no fatal error message in the game log and no `fefw_crash.txt`.
- The `fefw_fatal.txt` section quoted:
  `fefw cannot find the game's files.` / `The game's files (the RomFS folder of your dump) cannot be read: game/dump/romfs`
  The file timestamp was 2026-12-17 01:25:10 (289 bytes), more than two days before this launch. It was stale output from an earlier run, not evidence from this crash.
- The issue body also records a longer run (around 6,288 s) that abruptly stopped after normal NVN/gfx lines following the `000/Global` and `000/Auto` save commit.
- The v0.1.47 report lacks Unix signal classification and still prints Windows-only sections; later commits already in this branch (`0981ae5f`, `8dc6e64c`) added Unix signal reporting, stale-artifact filtering and a default POSIX crash path. The work here extends those fixes.

## Root-cause investigation

### Confirmed source-level defects

1. **Linux host stack provisioning was much smaller than the Windows build.**
   - Windows `fefw` links with `/STACK:134217728`, reserving a 128 MiB main-thread stack. The guest-worker stack setting `[threads] host_stack_mb` (default 64 MiB) was documented in `runtime/docs/CONFIG.md`, but after the platform split commit `288f7892` the guest-thread start path no longer passed any stack size to the platform layer.
   - On POSIX, `thread_start` called `pthread_create(..., nullptr, ...)`, which creates the default pthread stack (8 MiB on this system), and the main thread inherited the shell's soft `RLIMIT_STACK` (also 8 MiB here). This was a Linux-only reduction: Windows had a 128 MiB main stack and a much larger guest-worker reservation.
   - Lifted guest threads map one-to-one to host threads (`runtime/src/kernel/thread.cpp`), and lifted calls execute C++ host frames on that thread's host stack. Deeply nested event, dialogue or cinematic calls that fit Windows' larger stacks can exhaust the 8 MiB Linux stack. A 12.5 MiB recursion probe crashed a default pthread with exit status 139 (SIGSEGV); the same probe passed after requesting a 16 MiB pthread stack or raising `RLIMIT_STACK`.
   - This is the best-supported explanation for the reported obelisk/chamber crash: the game ran normally until an interaction that pushes a deep lifted call chain, then ended abruptly with no exit code and no crash file. It remains unverified against the actual game because the route/obelisk sequence could not be run here.

2. **A host stack overflow could not produce a crash report on POSIX.**
   - The POSIX crash handler had no per-thread alternate signal stack (`sigaltstack`) and did not use `SA_ONSTACK`. A SIGSEGV caused by stack overflow cannot execute a handler on the exhausted stack, so the process died without reaching the handler.
   - In v0.1.47 `diag_posix.cpp` also left the default report path empty unless one was passed explicitly, and wrote stderr and host backtrace before the file. Later branch code added a default path, but the handler still wrote no file before backtrace and had no alternate stack.

3. **The write-watch page-fault handler replaced the crash SIGSEGV handler.**
   - `runtime/src/platform/posix/platform_posix.cpp` installed `sigsegv_handler` for write tracking, replacing the crash handler installed earlier. When the write-watch handler rejected a fault, it reset SIGSEGV to `SIG_DFL` and re-raised it, so the original crash handler was bypassed and no crash report was written. This affects ordinary guest page faults during gameplay, not only stack overflows.

4. **Stale fatal files were presented as current and the log error matcher had false positives.**
   - v0.1.47 quoted any existing `fefw_fatal.txt` without checking its timestamp. The game engine also did not remove an old `fefw_fatal.txt` at startup.
   - In v0.1.47 the launcher's game-error matcher searched the log for `"vulkan"` and for `"failed"` without excluding zero-count statistics. The attached log's final line contains `(0 failed)`, and normal Vulkan lines appear throughout the log, so the report said "its log has an error in the final lines" even though the quoted lines were normal progress output. It also scanned all text since launch rather than the final tail.

5. **Save commit is not shown to be causal.**
   - The runtime save path and save formats were not changed. The log shows the commit and then continued normal NVN/gfx work for several seconds before the abrupt stop. Existing FS save tests (open, commit, guard, layout, account save, multi-commit manager) pass. Save compatibility is preserved. It may simply be the point in the route flow where the deep interaction occurs, but this is not confirmed without gameplay reproduction.

### RomFS diagnostic defect (confirmed)

The v0.1.47 report quoted the stale `game/dump/romfs` fatal file verbatim and had no section showing the configured `[fs] romfs` value or its actual state. In this crash the game had already booted and rendered, so an unrelated gameplay crash was presented with an old RomFS installation error. The configured external path was not checked or reported at all.

## Fixes implemented

### Runtime stack provisioning and crash reporting

- `engine/fefw-recomp/runtime/include/nxrt/platform.h`
  - Added `stack_bytes` to `thread_start` (default 0 preserves existing callers).
  - Added `ensure_main_stack_limit(bytes, actual)` and `install_signal_stack()`.
- `engine/fefw-recomp/runtime/src/platform/posix/platform_posix.cpp`
  - `thread_start` now calls `pthread_attr_setstacksize` when a stack size is requested and uses that attribute for `pthread_create`.
  - `ensure_main_stack_limit` raises the soft `RLIMIT_STACK` up to the requested size, respecting the hard limit and reporting the resulting value.
  - `install_signal_stack` allocates a 512 KiB alternate signal stack per thread with `sigaltstack`; release is handled when a platform worker exits.
  - The write-watch `sigsegv_handler` now chains an unhandled fault to the previous handler with the original `siginfo` and `ucontext` instead of resetting to SIG_DFL, preserving fault address and guest registers.
- `engine/fefw-recomp/runtime/src/platform/win32/platform_win32.cpp`
  - Restored the requested stack reserve for `_beginthreadex` worker threads and added no-op Windows implementations for the new platform calls.
- `engine/fefw-recomp/runtime/src/kernel/thread.cpp`
  - Reads `[threads] host_stack_mb` (default 64 MiB, values below 1 become 64, values above 2048 are clamped), stores the requested size on each guest thread (honoring a non-zero `ThreadParams::host_stack_bytes` override when one is set), and passes it to `platform::thread_start`.
- `engine/fefw-recomp/runtime/src/core/runtime.cpp`
  - Reads `[threads] main_stack_mb` (default 128 MiB, values below 1 become 128, values above 4096 are clamped), requests the main-thread stack limit at `nxrt::init`, logs the resulting limit, and warns when the system hard limit prevents the request.
- `engine/fefw-recomp/runtime/src/diag/diag_posix.cpp`
  - Installs handlers with `SA_ONSTACK`, handles `SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGFPE`, `SIGABRT`, `SIGTRAP` and `SIGSYS`, and ensures the calling thread has an alternate signal stack.
  - Builds and writes the basic report (signal, fault address, host thread id, host stack pointer, guest registers, hints) to the crash file before calling `backtrace`, so a damaged stack cannot leave an empty report.
  - Adds a host stack-exhaustion classification when the fault address is next to host `rsp`, while keeping existing memory and setup hints.
- `engine/fefw-recomp/game-build/fefw/src/fefw_main.cpp`
  - Removes a stale `fefw_fatal.txt` from the working folder and executable folder at startup.
  - Missing-RomFS fatal text now shows the path resolved against the working folder when it differs from the configured relative value.
- `engine/fefw-recomp/game-build/fefw/CMakeLists.txt`
  - Corrected the Linux linker comment to describe runtime host-stack provisioning instead of implying the guest stack is the host stack.
- `engine/fefw-recomp/runtime/docs/CONFIG.md` and `runtime/docs/LINUX.md`
  - Documented `[threads] main_stack_mb`, restored `host_stack_mb` behavior, runtime stack limits, alternate signal stacks and page-fault handler chaining.

### Launcher crash diagnostics

- `apps/emblemweave/src/crash_report.rs`
  - Added a `RomFS diagnostic` section that reads `[fs] romfs` from `fefw.ini` using the runtime parser's quoting and comment rules, resolves relative paths against the run folder, and reports the configured value and resolved path.
  - Reads `NXRT_FS_ROMSF` first and falls back to `[fs] romfs` from `fefw.ini`, matching the runtime's environment-over-ini precedence, and shows which source supplied the value.
  - Classifies the filesystem state as missing, inaccessible, invalid, incomplete (empty folder or engine file-count warning), or readable (non-empty folder, or a `.nup` file with the `NUP\x01` header). A readable folder or package is not called valid by the filesystem probe alone; validity comes from the engine's file-count check or successful mount evidence.
  - Reads engine RomFS log lines from this run and reports successful mounting, "cannot be served" failures and file-count warnings; fresh `fefw_fatal.txt` warnings about RomFS are preserved, while an unrelated fresh fatal error is explicitly marked as not a RomFS error.
  - Stale `fefw_fatal.txt` content remains omitted with an explicit note; the diagnostic shows the actual current state instead, and the report states that a gameplay crash is not treated as a RomFS failure.
  - All report paths pass through existing `redact()` handling (`/home/<user>`), and tests verify a home path is redacted.
- `apps/emblemweave/src/engine.rs`
  - The game-log error matcher now inspects only the last 80 lines, recognizes engine `E` log levels and genuine failure words, strips zero-count progress clauses such as `(0 failed)`, `0 link failures` and `failed 0`, and no longer treats the word `vulkan` by itself as an error.

No save format, save serialization, or save migration code was changed.

## Regression tests added

### POSIX runtime tests (`runtime/tests/test_posix_crash.cpp`)

- `a_requested_worker_stack_holds_deep_lifted_recursion`: requests a 16 MiB worker stack and performs about 12 MiB of real 64 KiB-frame recursion. This would overflow the default 8 MiB pthread stack.
- `the_main_stack_limit_can_be_raised_for_deep_recursion`: raises the main soft stack limit to 20 MiB and performs the same recursion on the main thread, or verifies the hard-limit fallback when the system forbids the raise.
- `a_worker_stack_overflow_writes_the_crash_report_from_the_alt_stack`: forks a real child, starts a 2 MiB worker, overflows its stack with about 4 MiB of recursion, and checks that the crash file exists with the signal, stack-exhaustion hint, host thread id, host stack pointer and host frames.
- `an_unhandled_page_fault_still_reaches_the_crash_reporter`: installs a rejecting write-watch page-fault handler after the crash handler, triggers a real page fault, and checks that the original crash handler still writes the report with the original fault address (`fault 0x10`).

### Launcher and log tests

- `romfs_check_reports_the_configured_external_path_and_a_successful_mount`: configured external path from `fefw.ini` is resolved and reported, mounted state is recognized from the engine log, and the default `game/dump/romfs` is not substituted.
- `romfs_check_distinguishes_missing_empty_invalid_and_inaccessible_paths`: absent key falls back to the named engine default; missing relative path resolves against the run folder; empty folder is incomplete; regular non-NUP file is invalid; `NUP\x01` package is reported readable (not yet content-validated); unreadable folder is inaccessible (when the test user can observe permission denial); unrelated fresh fatal error does not become a RomFS error.
- `a_stale_romfs_fatal_is_ignored_and_a_fresh_one_is_reported`: stale `game/dump/romfs` fatal text is omitted and the actual external folder is reported as valid; a fresh incomplete-files fatal file is quoted and classified as incomplete.
- `romfs_check_marks_an_engine_incomplete_count_and_redacts_the_home_path`: log file-count warning marks the diagnostic incomplete and keeps the mount line; `/home/<user>/romfs` is redacted in the full report.
- `zero_failure_counts_and_vulkan_info_are_not_game_errors`: healthy NVN statistics and Vulkan lines are not errors, while a real `E` line is detected.
- `an_old_error_outside_the_final_tail_is_not_the_reason_the_game_stopped`: an error outside the final 80 lines is not returned as the stop reason.

### Existing coverage run for save and runtime compatibility

- `svc_fs` (19 tests): RomFS storage access, missing folder handling, save open/create/write/commit, disk layout, save guard validation, save info, account saves and multi-commit manager.
- `savefile` (39 tests): launcher save parsing and round-trip editing.
- No game-specific route-completion, obelisk interaction, progression/unlock or event-reference tests were added, because those handlers and data are not available in this checkout. Those items remain unverified.

## Test commands and actual results

All commands were run from the repository root on Linux x86_64. `TMPDIR` was set to `$PWD/target/tmp`.

| Check | Command | Result |
| --- | --- | --- |
| Runtime test build | `ninja -C target/engine-build/nxrt-tests nxrt_tests nxrt_platform_selftest -j2` | PASS |
| POSIX crash group | `target/engine-build/nxrt-tests/nxrt_tests posix_crash` | PASS: 7 passed, 0 failed, 0 skipped |
| Platform self-test | `target/engine-build/nxrt-tests/nxrt_platform_selftest` | PASS: 0 failure(s) |
| FS/save group | `target/engine-build/nxrt-tests/nxrt_tests svc_fs` | PASS: 19 passed, 0 failed |
| Runtime end-to-end | `target/engine-build/nxrt-tests/nxrt_tests runtime_e2e` | PASS: 1 passed, 0 failed |
| Unit group | `target/engine-build/nxrt-tests/nxrt_tests units` | PASS: 9 passed, 0 failed |
| Crash report tests | `cargo test -p emblemweave --bin EmblemWeave crash_report::tests::` | PASS: 42 passed, 0 failed |
| Launcher savefile tests | `cargo test -p emblemweave --bin EmblemWeave savefile::tests::` | PASS: 39 passed, 0 failed |
| Log matcher tests | `cargo test -p emblemweave --bin EmblemWeave zero_failure_counts`, `an_old_error_outside`, `the_last_error_is_the_newest_failure_line` | PASS: 1 each |
| Full native `fefw` build | `ninja -C target/engine-build/game fefw -j2` | PASS |
| Launcher build | `cargo build -p emblemweave --bin EmblemWeave` | PASS |

### Native Linux launch validation

- `target/engine-build/game/fefw --bogus` run in a temporary folder containing a stale `fefw_fatal.txt`: exited with code 2 and removed the stale file.
- `target/engine-build/game/fefw --ini <temp>/fefw.ini --log <temp>/fefw.log --headless` with `[fs] romfs = game/dump/romfs` and no such folder: exited with code 1; `fefw.log` contained `runtime: host main-thread stack limit: 128 MiB`; the fresh `fefw_fatal.txt` reported the configured path and `resolved against the working folder` with the resolved `<temp>/game/dump/romfs` path.
- This is start-up validation only. It did not load game modules, create a graphics device, execute gameplay, or touch saves.

### Native Linux gameplay validation

Not performed. The required dump, save data and interactive session were unavailable. The requested validation sequence was not run: complete Dietrich's route, return to the Obelisk Chamber, confirm save commits, interact with Dietrich's obelisk and other obelisks, save/reload and repeat.

### Windows validation

Not performed. No Windows build environment or Windows host was available in this workspace. The `platform_win32.cpp` changes are limited to restoring `_beginthreadex` stack size and adding no-op implementations for the new platform functions; Windows compilation and runtime behavior remain unverified here.

## Remaining limitations and unverified behavior

- The reported obelisk crash is not directly reproduced. The Linux stack-provisioning defect and the POSIX crash-reporting defects are confirmed in source and verified with synthetic tests; the conclusion that guest stack exhaustion causes the reported obelisk crash is strongly supported by the platform difference and log behavior, but it is not live-confirmed for the actual game.
- The exact guest event/dialogue/obelisk call chain and its maximum host stack depth were not traced because the game data and save are unavailable.
- Native Linux gameplay after the fix (route completion, chamber reload, Dietrich's obelisk, other obelisks, repeated interactions) has not been tested.
- Windows build and Windows regression tests were not run.
- POSIX host frames are module offsets rather than symbolized names; use `addr2line` as before.
- If the process hard `RLIMIT_STACK` is lower than `[threads] main_stack_mb`, the runtime cannot raise it; it logs a warning and keeps the hard limit. Setting `ulimit -Hs unlimited` in the launching environment is required in that case.
- The launcher diagnostic reads `NXRT_FS_ROMSF` from the environment first, then `[fs] romfs` from `fefw.ini` in the run folder, and resolves relative paths against that folder, matching the launcher's launch working directory. Manual launches from another directory with a relative `[fs] romfs` can resolve differently in the engine's own fatal message; the diagnostic shows the run-folder resolution used by the launcher. A folder or package that is readable but not confirmed by a log line or fresh fatal file is reported as readable, not as validated.
- `[threads] host_stack_mb` and `[threads] main_stack_mb` parsing to `platform::thread_start` and `ensure_main_stack_limit` is covered by `posix_crash.main_and_host_stack_config_reach_runtime_requests`. The test runs `runtime::init` and a guest thread with custom values, and checks the resulting main stack limit, runtime log line, and actual pthread stack size. The platform stack primitives themselves are also tested with real recursion.

## Commit hashes and messages

- `762b4fda8b7bc74c9dbcf50ecb63bfa52b2a2e5d` - `fix(linux): restore host stack provisioning and crash reports`
- `d085161a2a7ba2c6173d0a505b155406ea5ba749` - `fix(launcher): report real RomFS state in crash diagnostics`
- `917c2ea378ae01cd36383292b9021f9ac5c7b8ca` - `fix: refine RomFS status and honor thread stack override`

The focused runtime and crash-report checks were rerun after the final refinement commit and passed. This report is committed in the documentation commit after the three fix commits. Issue #177 remains open and untouched on GitHub.
