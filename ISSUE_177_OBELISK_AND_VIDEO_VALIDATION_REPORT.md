# Issue #177: Linux Obelisk Crash and Video Validation Report

Issue #177 was not commented on, closed, reopened, edited, labelled, assigned, or otherwise modified.
No replacement issue or pull request was created, and no commit was pushed. All work and commits are local on
branch `main`.

This report replaces neither the earlier crash-only note (`ISSUE_177_LINUX_OBELISK_CRASH_REPORT.md`) nor the
source of truth in the code; it records the complete Issue #177 pass, including the parts that could not be
completed safely.

## 1. Original issue summary

- Affected release: EmblemWeave v0.1.47 (issue build `12346c16`; attached report named launcher
  `0.1.47 (f2148c76)`).
- Platform: native Linux x86_64, CachyOS, external merged `131072` RomFS, Vulkan/NVN, 60 FPS target.
- After completing Dietrich's route, returning to the Obelisk Chamber and committing the `000/Global` and
  `000/Auto` saves, the game process ended abruptly.
- Reloading the save put the player back in the Obelisk Chamber, but interacting with Dietrich's obelisk or
  another obelisk ended the process again immediately.
- The launcher's crash popup said `game/dump/romfs` could not be read even though the configured merged
  RomFS was valid and the game had already been running for almost two minutes.
- The task also required checking Linux video playback against the historical Windows video-lag issue, and
  generating a safe completed-route test save through the existing Save Editor if technically possible.

## 2. Root cause of the crash

### Confirmed source-level defects

1. **Linux host stacks were far smaller than the Windows build.** After the platform split (`288f7892`),
   POSIX guest threads used the default pthread stack (8 MiB on this system) and the main thread inherited
   the shell's soft `RLIMIT_STACK` (8 MiB), while Windows reserves a 128 MiB main stack and a 64 MiB
   per-guest-worker stack by default. Deep lifted event/dialogue/cinematic chains can exhaust 8 MiB.
2. **A stack overflow could not write a crash report on POSIX.** The POSIX crash handler had no per-thread
   alternate signal stack (`sigaltstack` / `SA_ONSTACK`), so a SIGSEGV caused by an exhausted stack could
   not run the handler. Later branch code also wrote no file before `backtrace` and left the default report
   path less useful than the Windows path.
3. **The Linux write-watch page-fault handler was broken and could hide or cause faults.**
   - `write_watch_linux.cpp` used stale heap constants (`0x7100000000`, 4 GiB) while the runtime heap base
     is `0x7800000000` with a 12 GiB heap, so high-heap pages were outside the write-watch bookkeeping.
   - It mixed Windows `PAGE_*` numbers with POSIX `PROT_*` values in its protection checks.
   - It requested `UFFD_FEATURE_EVENT_FORK` with `UFFD_USER_MODE_ONLY`; unprivileged userfaultfd rejects
     that with `EPERM`, so `arm()` failed on default Linux systems.
   - `platform_posix.cpp`'s `parse_maps_query` returned overlapping `PageProtect` flag bits instead of the
     single canonical `PAGE_*`-equivalent value the Windows contract uses.
   - The page-fault handler replaced the SIGSEGV handler rather than chaining unhandled faults to it.
4. **The launcher's RomFS crash diagnostic used stale data.** `fefw_fatal.txt` in the run folder was two
   days old and named the default relative `game/dump/romfs`; it was unrelated to this launch. The old
   diagnostic repeated it instead of reading the configured `[fs] romfs` and the current engine log.

### What is confirmed, probable, and unverified

- Confirmed in source and by synthetic runtime tests: the stack-size reduction, missing alternate signal
  stack, broken Linux write-watch/page-protection handling, handler replacement, and stale RomFS
  diagnostic.
- Strongly supported but not reproduced against the actual game: a deep lifted interaction chain in the
  Obelisk Chamber overflows the reduced Linux host stack and ends the process. The exact guest call chain
  and stack depth were not traced.
- The save file is not established as the cause of the crash. No save corruption or invalid route reference
  was found; the crash happened while interacting with obelisks after the save commit had already worked.
- **The original gameplay crash was not reproduced here.** The completed-route save and an interactive
  route/obelisk session were unavailable, as detailed in sections 5 and 6.

## 3. Exact code changes and affected subsystems

### Earlier Issue #177 commits already in this branch

- `762b4fda8b7bc74c9dbcf50ecb63bfa52b2a2e5d` restored Windows-equivalent host stacks on POSIX (128 MiB main
  default, 64 MiB per guest worker via `pthread_attr_setstacksize`, `[threads] main_stack_mb` /
  `host_stack_mb`), added per-thread alternate signal stacks and early crash-report header writing, chained
  unhandled write-watch faults to the crash handler, and removed stale fatal artifacts at startup.
- `d085161a2a7ba2c6173d0a505b155406ea5ba749` added the launcher RomFS diagnostic section reading
  `[fs] romfs` / `NXRT_FS_ROMSF`, resolving relative paths against the run folder, distinguishing stale
  fatal files and fresh errors, and stopping zero-count progress text or the word `vulkan` from being
  reported as game errors.
- `917c2ea378ae01cd36383292b9021f9ac5c7b8ca` refined readable-versus-valid RomFS reporting and honored the
  per-thread stack override.
- `ba634bdacfbf5cd159ffbff0eb31016dc934b634` added the earlier crash report.

### New in this pass

| Subsystem | File(s) | Change |
| --- | --- | --- |
| Linux page-fault write-watch | `runtime/src/platform/posix/write_watch_linux.cpp` | Replaced stale heap constants with `nxrt::mem::kHeapBase` / `kHeapMax`; replaced mixed `PAGE_*` numeric checks with `PROT_*` helpers for retired-page retries, late writes and fault handling; dropped `UFFD_FEATURE_EVENT_FORK`; treated any non-zero protection as mapped for protected pages. |
| POSIX page query | `runtime/src/platform/posix/platform_posix.cpp` | `parse_maps_query` now maps `rwx` permissions to one canonical `PageProtect` value (`ExecuteReadWrite`, `ExecuteRead`, `ReadWrite`, `ReadOnly`, `Execute`, `NoAccess`). |
| Write-watch test seam | `runtime/include/nxrt/write_watch.h` | Declared `late_write_retry_for_test(uint64_t)`. |
| Write-watch regression tests | `runtime/tests/test_write_watch_linux.cpp` | Added three Linux tests: high-heap pages above 4 GiB are tracked and retired, late-write retry covers high-heap pages after read-only/read-write transitions, and import freeze covers high-heap pages with and without the freeze table. |
| Linux AV1 movie decoder | `recomp/scripts/build_game.sh`, `runtime/cmake/media_deps.cmake`, `runtime/src/media/movie_absent_posix.cpp` | Native game build now configures `-DNXRT_DAV1D=ON`; on POSIX the runtime links the distribution's `libdav1d` and defines `NXRT_DAV1D_SYSTEM` (the distribution package provides x86-64 assembly) instead of trying to build the Windows-configured vendored copy. The POSIX stub comment now describes only the FFmpeg/Media Foundation/fence stubs. |
| Movie diagnostics | `runtime/src/media/movie_vdec.cpp` | POSIX banner now labels the decoder `(system library, ...)` and states the thread count, that the decode worker requests its priority on a best-effort basis, and that system libdav1d task threads keep their default priority. A failed `setpriority` logs one warning instead of silently pretending the request succeeded. The Windows banner and priority path are unchanged. |
| Save Editor test path | `apps/emblemweave/src/savefile.rs` | Added the ignored `savefile::edits::make_isolated_editor_test_copy` test: explicit source/destination paths canonically resolved, destination refused when equal to the source, in the source slot folder, or under the configured active save directory; one benign in-place gold edit through `Slot::open`/`set_player`/`save`, reopen and verify checksums, native zstd, structure, payload size and block table, `.orig` matches source, source unchanged. No save format or editing semantics changed. |
| Linux dav1d dependency declaration | `apps/emblemweave/src/deps.rs`, `docs/LINUX_BUILD.md`, `docs/LINUX.md`, `docs/LINUX_DEPENDENCIES.md` | Added a `dav1d` row to the launcher's Linux dependency registry (detected through `pkg-config --modversion dav1d` or `/usr/include/dav1d/dav1d.h`, manual install hint extended with `dav1d`/`libdav1d-dev`/`dav1d-devel`) and documented the required system development package and troubleshooting step. |
| Documentation | `docs/CINEMATIC_PLAYBACK.md`, `docs/LINUX.md`, `docs/LINUX_BUILD.md`, `docs/LINUX_DEPENDENCIES.md`, `docs/SAVE_EDITOR.md`, `runtime/docs/LINUX.md`, `runtime/docs/CONFIG.md` | Documented confirmed defects, Linux dav1d dependency and path, measured playback results (with histogram bounds) and limitations, Save Editor progression limits and test-copy procedure, and the corrected POSIX priority behavior. |

No changes were made to save serialization, save layout, progression flag mappings, route/part writing, or
game progression logic.

## 4. Save Editor changes and verified progression fields

- No Save Editor field mapping was added or changed. The editor still edits only verified, existing fields
  in place: gold, renown, Karma Shards, chapter and date, units and fixed class-history entries, convoy
  quantities, existing support rows, and values of existing named flags.
- Route and part are displayed, not written. Named flags cannot be added or removed, and a byte flag cannot
  be widened to an i32, because those operations would resize a list and move stored pointers.
- No verified mapping from the save's FNV-1 flag hashes to completed-route progression was found. The real
  save inspection found 10 flag maps with 358 flags in `Auto` and 343 in `Chapter_Ism_0_2`; hash matching
  against harvested game-data and file tokens found no verified route/progression mapping. The main NSO
  contains RTTI names such as `ProcHubSeqObeliskCleared` and `Obelisk_DIETRICH`, but no source-level
  progression table was recovered.
- Therefore **no completed-route test save was generated through the Save Editor**. Doing so would require
  fabricating progression state that the editor cannot write and that is not verified. No speculative flag
  or route option was exposed.

## 5. Test-save generation procedure and validation results

### Safe isolated test copy that was possible

The base saves under `target/perf/base/run/save/` were never modified. An isolated account tree was created
under `target/perf/issue177_save_editor/save/` containing copies of `Auto`, `Chapter_Ism_0_2`, `Global`, and
the account `.meta` file. The ignored Save Editor test `make_isolated_editor_test_copy` then produced the
test copy:

```text
EMBLEMWEAVE_TEST_SOURCE=target/perf/base/run/save/account/0100000000000000706d635257464546/000/Chapter_Ism_0_2
EMBLEMWEAVE_TEST_DEST=target/perf/issue177_save_editor/save/account/0100000000000000706d635257464546/000/Chapter_Ism_0_2
cargo test -p emblemweave --bin EmblemWeave savefile::edits::make_isolated_editor_test_copy -- --ignored --nocapture
```

The test copied the source slot, opened it, changed only the player's gold from `0` to `1` through the
existing `set_player` / `save` path, reopened the destination from disk, and required:

- valid slot header and payload checksums;
- identical output from the native zstd decoder used by the game;
- an empty `structure_problems()` result;
- unchanged payload length and block table;
- the edited gold value to read back as `1`;
- the `<dest>.orig` backup to equal the untouched source bytes;
- the source slot to remain byte-identical.

### Observed results

- Test result: `1 passed; 0 failed; 0 ignored` for the ignored test (`gold 0 -> 1`).
- Source `Chapter_Ism_0_2` SHA-256:
  `3ce5a707cb2b9a53d19f89f3c0dcc90d04a5b83918f9aed68af305a70c14d467` (before and after).
- Edited isolated copy SHA-256:
  `50fdc897e13ae29f47c0b3ad92f3cc6ac0f5e302f97a2d5ff70f5586a03cc0ad` (24,356 bytes; source 25,408 bytes;
  the difference is the level-3 zstd recompression of the reserialized payload).
- Isolated `.orig` SHA-256:
  `3ce5a707cb2b9a53d19f89f3c0dcc90d04a5b83918f9aed68af305a70c14d467`.
- Copies of `Auto`, `Global`, and the account `.meta` kept their original hashes
  (`Auto`: `9a4c8631...`, `Global`: `966a4d2b...`, `.meta`: `520ad387...`).
- The test now canonicalizes the source and destination folder before copying and refuses a destination in
  the source slot folder or under `Config::save_dir()`. A fresh guarded run passed at
  `target/perf/issue177_save_editor_guard/save/account/0100000000000000706d635257464546/000/Chapter_Ism_0_2`
  (`gold 0 -> 1`); the earlier copy remains untouched.
- A manifest recording these values is kept at `target/perf/issue177_save_editor/MANIFEST.txt` (ignored build
  artifact tree).
- A short live launch (run7) with `NXRT_FS_SAVE_DIR` pointing to the isolated tree reached the title screen
  (`gfx: first frame presented` at 3.56 s), logged
  `fs: save data opened: account/0100000000000000706d635257464546 ... (4 files in 000, meta present)`,
  and had no fatal/SIGSEGV/crash log. The four files are the three copied slots plus the editor's `.orig`
  backup. The launch did not select or load a slot from the menu.
- The run reached its 10 s boot deadline; the outer 35 s timeout then ended the process during end-of-run
  teardown, so a clean exit code is not claimed for run7.

### What was not validated

- The edited slot was not loaded into active gameplay, so in-game slot loading of an edited save remains
  unverified here.
- It is not a completed-route save and does not change route, part, or progression flags.
- The game's slot menu behavior for the `.orig` backup file in `000` was not inspected.

## 6. Obelisk interaction test results for each tested route or obelisk

**None performed.** No route or obelisk interaction test was run.

Exact blockers:

- No legitimate completed-route save (Dietrich or any route) exists in this workspace; the original
  `Auto`/`Chapter_Ism_0_2` saves are mid-story saves (route 9, part 0, chapter 2, date 12/16/1453 for
  `Chapter_Ism_0_2`).
- The Save Editor cannot synthesize completed-route progression: it cannot add or remove flags, cannot
  write route or part, and has no verified progression-flag hash mapping.
- The lifted game modules execute from the user's dump (`/mnt/WD/FEFW/exefs` and `/mnt/WD/FEFW/romfs` were
  available for boot/video runs), but without a valid completed-route save and verified progression state,
  reaching the Obelisk Chamber, interacting with Dietrich's obelisk or other obelisks, selecting another
  route, re-entering after selection, saving/reloading after interactions, restarting and repeating, or
  triggering associated transitions was not attempted. The task explicitly forbids fabricating a save or
  claiming these results without live evidence.

Consequently, the central acceptance criterion — successful live obelisk interaction on a valid
completed-route save without a crash — is **not met and not claimed**.

## 7. Video playback investigation and historical Windows issue findings

### Repository history inspected

- `1fe710e6` (`movies: a 1 s decode cushion; dav1d threads from the core count`): the historical 1440p
  movie issue had pictures up to 0.9 s behind their sound; the player dropped audio and then stayed out of
  step. The fix raised the decoded cushion to 30 pictures (~1 s) and set worker threads from logical CPUs
  (half, clamped 4 to 8).
- `ef65814e` (`movies: the AV1 decoder threads above normal priority, and visible to diag`): raised the
  decode worker and dav1d task threads above normal for #40 and registered them for diagnostics.
- `a2026395` (`movie: optimize AV1 cutscene decoding, zero-copy delivery, and frame pacing (#40)`): refcounted
  dav1d picture delivery, `max_frame_delay = 0` default, overlapped input queueing, and `movie_clock`
  default **off** for Fortune's Weave because the game's own player paces by `kVfTime`; dropping pictures
  behind its back would stutter or desync audio.
- `ca383be7:docs/audits/CUTSCENE_DECODE_BENCHMARK.md` (Windows 11, Ryzen 7 5700X3D, RX 7900 XT, dav1d
  1.5.1, 1080p output, opening `MV00_00.webm`):
  - dav1d x86-64 assembly: 30.00 fps in all runs, 0 late skips, decode mean 8.87 ms/packet, 500/4963
    (10.1%) acquire gaps over 50 ms, p95/p99 66.7/66.7 ms, max 108.9 ms.
  - C-only: 28.31 fps mean, 64 late skips, 27.9% gaps over 50 ms, p95/p99 150/150 ms.

### Relationship to the current branch

- `a2026395`, `1fe710e6`, and `ef65814e` are **not ancestors of the current `main` HEAD** (verified with
  `git merge-base --is-ancestor`, which returned non-zero). Current `main`'s `movie_vdec.cpp` still has
  `max_frame_delay = 1`, `movie_clock` default `true`, the 30-picture cushion and priority handling mapped
  through the platform layer.
- This is a real historical divergence: the repository history contains the newer Windows #40 changes, but
  they are not present in this branch's runtime sources. No #40 port was attempted here because no
  reproducible Linux decoder-starvation defect was observed in the live measurements (section 8), and a
  timing/default change would alter shared runtime behavior without Linux evidence requiring it.
- Before this pass, the native Linux build set `-DNXRT_DAV1D=OFF` in `build_game.sh`, so the native game
  reported `built without dav1d` and skipped movies. The vendor build in `media_deps.cmake` is configured
  for Windows x64 and should not be built on Linux. This pass enables the system libdav1d path instead.
- Linux/Windows backend differences after the fix:
  - Windows: vendored dav1d 1.5.1 with NASM assembly, `dav1d_nxrt_thread_hook` sets task-thread priority
    and registers diagnostics; banner says `N threads at above normal priority`.
  - Linux: distribution `libdav1d` (1.5.5 on this host) with its own x86-64 assembly; it does not call
    `dav1d_nxrt_thread_hook`, so task threads keep default priority. The decode worker requests its
    configured nice value through `platform::thread_set_priority` on a best-effort basis. Raising above
    nice 0 requires `CAP_SYS_NICE` or a negative `RLIMIT_NICE`; this host has `Max nice priority 0` and no
    capability, so `movie-vdec` and `dav1d-worker` threads stayed at nice 0.

## 8. Linux playback measurements and results

### Test conditions

- Host: Linux x86_64 (CachyOS/Arch family), kernel `7.3.8-arch1-1` as reported by the test build, AMD
  Radeon RX 7900 XT (RADV NAVI31), 16 logical / 8 physical CPUs, 31.3 GiB RAM.
- Game data: `/mnt/WD/FEFW/exefs`, `/mnt/WD/FEFW/romfs` (merged 131072 folder), `/mnt/WD/FEFW/dlc`; dump
  read-only. Native executable `target/engine-build/game/fefw`.
- Movie: opening 1440p AV1 movie `MV00_00.webm` (2560x1440 NV12 frames, luma 3,686,400 bytes, chroma
  1,843,200 bytes), 3,301 pictures, ~110 s playback window starting around 19.8 s.
- Decoder: dav1d 1.5.5 (system `libdav1d`, x86-64 assembly), 8 task threads, 30 pictures ahead,
  `max_frame_delay = 1`, verbose decoder logging enabled, 60 fps target.
- Audio: SDL sink active with `NXRT_AUDIO_VOLUME=0` (silent output), so audio queue behavior was measured
  but audible synchronization was not.
- Runs: `target/perf/issue177_live/run5` (live menu navigation and movie, older diagnostics banner) and
  `run6` (verbose acquire/release instrumentation and resource sampling). Screenshots were captured with
  direct KWin `ScreenShot2.CaptureWindow`; files are under each run's `shots/` folder (`run5/shots/03_movie_late.png`,
  `04_after_wait.png`; `run6/shots/01_title.png`, `02_movie.png`).

### Video decode and presentation

- Run6 log: 3,302 successful `AcquireVideoFrame` calls and 3,301 `ReleaseVideoFrame` calls for the
  3,301-picture stream; first/last acquire at 19.8438 s / 129.7886 s; EOS frame acquired at the end.
- **0 late pictures skipped** in every 5 s stats window and in the end-of-run summary; queue stayed
  bounded at 64 packets; the feed thread blocked as designed to provide backpressure (no packet drops).
- Decode time across 22 five-second windows: **4.65-12.34 ms/packet, mean 7.28 ms/packet**; slowest packet
  in a window was 50.6 ms (run5 similarly showed 4.09-12.21 ms/packet, mean 7.27 ms/packet, slowest up to
  53.1 ms). Decode was faster than the 33.3 ms frame interval on average and did not starve the player.
- Acquire cadence from verbose timestamps: mean **33.31 ms** over 3,301 intervals, with a repeating
  4-frame pattern of roughly 16.7 / 33.3 / 33.3 / 50.0 ms. Runtime histogram at the last 5 s window
  (125.2 s): p95 <= 50.0 ms, p99 <= 66.7 ms, max 92.3 ms, **129 of 3,164 gaps over 50 ms (4.1%)**. Direct
  host-clock parsing of all 3,301 intervals found 124 over 50 ms (3.8%), p95 49.9 ms, p99 52.3 ms, max
  92.3 ms. The difference comes from histogram bucket bounds, log timestamp precision, and the final
  seconds after the last stats line.
- Comparison: the historical Windows assembly benchmark had 9.2-11.1% gaps over 50 ms with p95/p99
  66.7 ms, yet also held 30 fps with 0 late skips. This Linux run is better on that cadence metric and
  shows no Linux decoder-starvation defect. It does not show perfectly uniform cadence, and no A/V
  lip-sync or drift verification is claimed.

### Resource and audio observations (run6, 20-130 s window)

- Process CPU: mean 63.5%, p95 87.2%, max 103.0% (measurement relative to one CPU as reported by the
  sampler; startup/teardown samples excluded).
- GPU busy: mean 14.9%, p95 19.0%, max 24.0% (overall run including after-movie samples: mean 21.0%,
  max 59.0%). VRAM mean 4,246 MiB, p95 4,535 MiB; GTT mean 1,569 MiB, p95 1,589 MiB.
- Threads: 8 `dav1d-worker` threads at nice 0, mean ~3.73% CPU each; `movie-vdec` at nice 0, mean ~2.67%.
- Game rendering after the movie: 60.0 / 59.9 fps logs through 140.8 s, then a single transition dip to
  51.3 fps at 141.8 s while returning to the title/menu scene.
- Audio: SDL sink ended with `written 11421600, accepted 11421600, dropped 0, underruns 0`, and no
  audio underrun/dropped lines were emitted during the movie. Audio was silent by configuration, so this
  proves queue health, not audible synchronization or lip-sync.

### Diagnostics verification on the rebuilt binary

- Runs 7, 8 and 9 (pre-audit binary) launched the rebuilt executable with the isolated save tree and
  logged the earlier `with x86-64 assembly` wording. Run10 (final rebuilt binary, fresh run-local save
  directory) logged the system-library label:

  `movie::VideoDecoder on the host: AV1 through dav1d 1.5.5 (system library, 8 threads; decode worker requests above normal priority (best effort), system dav1d task threads keep their default priority, 30 pictures ahead), 24 imports routed`

- Run7 also logged the 128 MiB main-stack limit and the isolated account open (`4 files in 000, meta
  present`), then presented its first frame at 3.56 s with no fatal/SIGSEGV/crash output. Run10 logged the
  same 128 MiB main-stack limit, reached its 10 s boot deadline, and was ended by the outer timeout
  (exit 124, no fatal/SIGSEGV/crash output).
- The one-time `video_decoder_priority` failure warning was compiled into the rebuilt binary but was not
  captured in a live log: the short verification launches did not reach movie playback before being ended
  (run7/run10 reached their boot deadline and were ended by the outer timeout; runs 8 and 9 were stopped
  after sampling the title screen). The failure itself was measured earlier in run6 thread samples (all
  movie threads at nice 0). The full movie measurement was taken in run6, whose binary had the same dav1d
  path but the older banner text.

## 9. Any video playback fixes implemented

- **Linux decoder enablement:** `recomp/scripts/build_game.sh` now passes `-DNXRT_DAV1D=ON`, and
  `runtime/cmake/media_deps.cmake` links system `libdav1d` on POSIX, defining `NXRT_DAV1D_SYSTEM`
  (asserting `libdav1d` headers and library at configure time) while keeping the vendored dav1d build
  unchanged on Windows. This fixed native Linux movies being skipped with `built without dav1d`.
- **Accurate POSIX diagnostics:** `movie_vdec.cpp` labels the POSIX decoder `(system library, ...)` and
  no longer claims system libdav1d task threads run at above-normal priority; it reports the real
  best-effort worker request, logs one warning when `setpriority` fails, and keeps the Windows banner
  unchanged.
- **Not changed:** decode timing, frame skipping policy, `movie_clock` default (`true` on this branch),
  `max_frame_delay` (`1`), video resolution/quality, and the picture-ahead cushion. No frame dropping or
  quality reduction was introduced to hide a problem; no Linux decoder-starvation defect was reproduced to
  justify changing timing logic. The residual cadence pattern and the `#40` divergence are documented
  instead of being papered over.

## 10. Automated test results

All commands were run from the repository root on Linux x86_64 unless noted; `TMPDIR` was set to
`$PWD/target/tmp` for Cargo tests.

| Check | Command | Result |
| --- | --- | --- |
| Runtime test build | `ninja -C target/engine-build/nxrt-tests nxrt_tests -j2` | PASS (built `nxrt_tests`, including new `test_write_watch_linux.cpp`) |
| Linux write-watch group | `target/engine-build/nxrt-tests/nxrt_tests write_watch_linux` | PASS: 3 passed, 0 failed, 0 skipped |
| Launcher dependency registry tests | `cargo test -p emblemweave --bin EmblemWeave deps::tests:: -- --test-threads=4` | PASS: 21 passed, 0 failed (including native-tool-only and docs-table checks with the `dav1d` row) |
| New Save Editor copy test | `EMBLEMWEAVE_TEST_SOURCE=... EMBLEMWEAVE_TEST_DEST=... cargo test -p emblemweave --bin EmblemWeave savefile::edits::make_isolated_editor_test_copy -- --ignored --nocapture` | PASS: 1 passed, 0 failed (`gold 0 -> 1`, both before and after the destination guard) |
| Save Editor core tests | `cargo test -p emblemweave --bin EmblemWeave savefile::tests:: -- --test-threads=4` | PASS: 39 passed, 0 failed |
| Synthetic edit round trip | `cargo test -p emblemweave --bin EmblemWeave savefile::edits::synthetic_edits_survive_a_save` | PASS: 1 passed, 0 failed |
| Native Linux game rebuild | `ninja -C target/engine-build/game fefw -j2` | PASS (rebuilt `movie_vdec.cpp` with `NXRT_DAV1D_SYSTEM` and relinked `fefw`) |
| Earlier regression groups from the earlier Issue #177 pass | `posix_crash` (7), `nxrt_platform_selftest`, `svc_fs` (19), `runtime_e2e` (1), `units` (9), `crash_report::tests::` (42), launcher `savefile::tests::` (39) | PASS as recorded in `ISSUE_177_LINUX_OBELISK_CRASH_REPORT.md` |

Traceability re-check on 2026-12-20:

| Check | Command | Result |
| --- | --- | --- |
| Linux write-watch regression group re-run | `./target/engine-build/nxrt-tests/nxrt_tests write_watch_linux` | PASS: 3 passed, 0 failed, 0 skipped |
| Launcher Cargo test re-run | `TMPDIR=$PWD/target/tmp cargo test -p emblemweave --bin EmblemWeave deps::tests:: -- --test-threads=4` | Not completed: the build did not finish within the 295 s command limit on the loaded host; earlier recorded Cargo results above remain the validation evidence |

Limitations of the automated coverage:

- `test_movie_vdec.cpp` is excluded from the Linux `nxrt_tests` build by `CMakeLists.txt` as a
  Windows-only test source, so the `media_vdec` group was not available on Linux. The movie decoder changes
  in this pass are diagnostics and CMake/build wiring; the Linux game build and startup banner were
  verified live, but a dedicated Linux `media_vdec` unit run was not performed.
- No Windows build or Windows test run was available; see section 12.
- No automated test can cover the obelisk chamber interaction without a valid completed-route save and
  reachable game progression; those tests were not added or run.

## 11. Native Linux build and live gameplay results

- `target/engine-build/game/fefw` rebuilt successfully with system dav1d; `ldd` resolves
  `libdav1d.so.7`, and the final startup log reports
  `dav1d 1.5.5 (system library, 8 threads; ...)`.
- Earlier Issue #177 live runs on the native game: run4 exercised menu navigation; run5 navigated to the
  movie and confirmed the opening 1440p movie plays with no `built without dav1d` line and no userfaultfd
  errors. The pool-import diagnostics reported no stale/foreclosed alias: `mem: heap: private memory of
  12288 MiB at 7800000000, no section ([memory] heap_import_private): no alias views, pools import at
  their own address`, followed by `nvn.pool: slow pool import: 0x7a4cd03000, 496 MiB (flags 0x22, whole
  0 of 1, at its own address): 41.4 ms ... on the import worker`. Run5/run6 logs show the movie playing
  and ending, with screenshots at `target/perf/issue177_live/run5/shots/03_movie_late.png`,
  `run5/shots/04_after_wait.png`, `run6/shots/01_title.png`, and `run6/shots/02_movie.png` (the last shows
  the `5/1/1450` date card during the title sequence).
- Run7 (this pass, rebuilt binary): launched against the isolated Save Editor copy tree, presented the
  title screen at 3.56 s, opened the isolated account with 4 files, logged the corrected movie banner,
  and wrote no fatal or crash output. It did not select a save slot or enter gameplay. Run10 (final binary
  with system-library label) reached its 10 s boot deadline and logged no fatal or crash output.
- **Live gameplay result for the original Issue #177 behavior: not validated.** No completed-route save
  existed, no obelisk interaction was reproduced, no route selection was exercised, and no gameplay
  save/reload after obelisk interaction was tested. The crash fixes are supported by source inspection and
  synthetic regression tests, not by a successful live obelisk session.

## 12. Windows build and runtime results

- **Windows build: not run.** No Windows compiler or build host was available in this workspace.
- **Windows runtime/gameplay: not run.** No Windows gameplay, obelisk interaction, or Windows movie
  playback was performed.
- Source compatibility checked by inspection:
  - `media_deps.cmake` keeps the existing `WIN32` branch (vendored dav1d + `NXRT_DAV1D_ASM`); the
    `else()` POSIX branch defines `NXRT_DAV1D_SYSTEM` instead.
  - `movie_vdec.cpp` keeps the Windows `SetThreadPriority` / power-throttling path and produces the same
    Windows banner text (`#elif NXRT_DAV1D_ASM`) through `thread_note`; the POSIX warning is compiled
    only outside `_WIN32`.
  - `write_watch_linux.cpp` is POSIX-only; `platform_posix.cpp` changes are POSIX-only.
  - The Save Editor test is Rust and platform-neutral; it is ignored unless both environment variables
    are set.
- The historical Windows findings in section 7 come from repository history and the committed benchmark
  document, not from a Windows run in this task. No Windows regression is claimed to have been tested.

## 13. All commit hashes and messages referencing `#177`

All Issue #177 task commits in this section are on local branch `main`, authored and committed as
`XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`. The repository has no Git signing
configuration (`commit.gpgsign`, `tag.gpgsign` and `gpg.format` are unset), so the existing unsigned
configuration was left unchanged. Nothing was pushed, and Issue #177 was not modified remotely.
The unrelated tag-only NVN commits listed at the end of this section have different authorship and
are not on this branch; see that subsection for their verified metadata. Git history remains the
authoritative record.

### Earlier Issue #177 commits from prior passes (preserved as-is)

These earlier local commits were made before the explicit `#177` token requirement. They are retained
unchanged, without rewriting historical authorship or messages:

- `762b4fda8b7bc74c9dbcf50ecb63bfa52b2a2e5d`
  ```text
  fix(linux): restore host stack provisioning and crash reports

  Request the Windows-equivalent host stacks on POSIX (128 MiB main, 64 MiB per guest worker by default) so deep lifted event and cinematic nesting no longer overflows an 8 MiB stack. Run the POSIX crash handler on per-thread alternate signal stacks, write the basic report before backtrace, chain unhandled write-watch faults to it, and remove stale fatal files at startup.
  ```
- `d085161a2a7ba2c6173d0a505b155406ea5ba749`
  ```text
  fix(launcher): report real RomFS state in crash diagnostics

  Add a RomFS diagnostic section that reads [fs] romfs from fefw.ini, resolves it against the run folder, and reports missing, inaccessible, invalid, incomplete, readable, and successfully mounted states without blaming an unrelated crash. Ignore stale fatal files, preserve fresh warnings, and stop treating zero failure counts or Vulkan log lines as game errors.
  ```
- `917c2ea378ae01cd36383292b9021f9ac5c7b8ca`
  ```text
  fix: refine RomFS status and honor thread stack override

  Report a readable RomFS folder or package without claiming its contents are valid before the engine checks them, and honor NXRT_FS_ROMSF ahead of fefw.ini as the runtime does. Store the requested host stack size on each guest thread and use the ThreadParams override when present.
  ```
- `ba634bdacfbf5cd159ffbff0eb31016dc934b634`
  ```text
  docs: add issue 177 Linux obelisk crash report

  Record the crash log findings, confirmed Linux stack and crash-reporting defects, probable unverified gameplay cause, RomFS diagnostic correction, tests, validation limits and blockers for issue 177.
  ```

### Issue #177 commits created in the main pass (all contain literal `#177`)

1. `b24a9de58d338404eb138f2281f023aa56815301`
   ```text
   fix(linux): repair page-fault write-watch and PageProtect parsing (#177)

   Use the runtime's real 12 GiB heap bounds and POSIX PROT_* masks in the Linux write-watch, drop UFFD_FEATURE_EVENT_FORK which unprivileged userfaultfd rejects, and make page_query return one canonical PageProtect value. Add high-heap, late-write and import-freeze regression tests.
   ```
2. `f61355294a30400c63318ef94c7a5682cdc2c43f`
   ```text
   fix(linux): enable system dav1d and accurate movie priority diagnostics (#177)

   Link the distribution libdav1d for the native Linux game build instead of the Windows-configured vendored dav1d, report the POSIX priority behavior accurately in the movie decoder banner, and log once when setpriority cannot raise the decode worker. Keep the Windows banner and vendored path unchanged.
   ```
3. `ecf9c13e4f8f19463f77643956dfeb320339d39d`
   ```text
   test(save-editor): add isolated test copy generation path (#177)

   Add an ignored test that copies a source slot to an explicit destination, applies one benign in-place player edit through the Save Editor save path, reopens it, and verifies checksums, native zstd decoding, structure, payload length and block table while leaving the source untouched. Document that completed-route synthesis is not supported without a verified progression mapping.
   ```
4. `6bc95233b56e8c2c3f19b515fe7f8dc1c0edb6f3`
   ```text
   docs: add Issue 177 validation report and playback docs (#177)

   Record the obelisk crash investigation limits, Save Editor test copy validation, historical Windows video findings, Linux playback measurements, diagnostics changes and remaining blockers. Update cinematic playback and Linux documentation to describe the system libdav1d path and best-effort POSIX priority accurately.
   ```
5. `fa83dbaa96c8f7862f0cfa00ad2698a26801bb20`
   ```text
   fix(linux): declare system dav1d dependency and align Issue 177 docs (#177)

   Add a dav1d build dependency row to the Linux launcher registry and
   document the required system development package. Split the POSIX
   system-library banner macro from the Windows NASM macro, harden the
   isolated Save Editor copy destination guard, and correct the Issue 177
   report and playback documentation details found in review.
   ```
6. `f3dd697c80c0d4037e2d162dfe3ccae34e8ff1d6`
   ```text
   docs: record complete Issue 177 commit traceability (#177)

   Record the full SHA and complete commit message of every Issue #177 commit
   in the validation report, list the preserved earlier commits and unrelated
   pre-existing #177 references, note that the write-watch regression group
   passed on re-check while the launcher Cargo re-run timed out, and record the
   remaining uncommitted unrelated work and no-push state.
   ```

### Final traceability correction commit

- Subject: `docs: correct Issue 177 traceability scope (#177)`
- Changes only `ISSUE_177_OBELISK_AND_VIDEO_VALIDATION_REPORT.md`: it corrects the section's
  scope/authorship statement, records the verified third-party authorship of the two tag-only NVN
  commits, and adds `f3dd697c80c0d4037e2d162dfe3ccae34e8ff1d6` with its complete message above.
- A file cannot contain the SHA of the commit that creates it without rewriting history. The exact
  SHA and complete message of this final correction commit are reported in the task response and are
  visible as `HEAD` in `git log`.

### Other pre-existing repository commits that contain `#177`

These predate the Obelisk/video investigation and are not part of this task; they were preserved
untouched:

- `89d7e690e13761dca264d14ae7e7d24640155fb3` (2026-11-27; authored and committed by
  `XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`; ancestor of this branch and release
  tags) — `nvn: remake BC5 image when rewritten with uncached ASTC content (#177)`, body
  `(cherry picked from commit 1e0c4c00509620e18275f26a59cbd069382e0552)`.
- `1c2e1aa976fe7f4997338360ee98120e8430a08e` and `0a216d46a5b7f2eb671c88223dfc1fa25ce0a72d`
  (2026-11-26; authored and committed by `metrist38 <github.com.lullaby986@passmail.com>`;
  reachable only from older release tags such as `v0.4.0`, `v0.4.1`, `v0.5.0` and `v0.5.1`, not from
  this branch) — `nvn: remake BC5 image when rewritten with uncached ASTC content (#177)`.

### Working tree and push status after the traceability commits

- All completed Issue #177 implementation, regression-test, Save Editor and documentation changes are
  committed; no Issue #177 work remains uncommitted.
- Pre-existing unrelated local work was deliberately left uncommitted and untouched. It predates the
  Issue #177 commits and belongs to separate tasks:
  - Modified: `.github/workflows/engine-windows.yml`, `apps/emblemweave/src/main.rs`,
    `engine/fefw-recomp/game-build/fefw/src/fefw_main.cpp`,
    `engine/fefw-recomp/runtime/tests/test_units.cpp` (shared-cheats cross-process probe and Windows
    unit-test CI work).
  - Untracked: `apps/emblemweave/tests/shared_cheats_processes.rs` (same shared-cheats work).
  - Untracked: `EmblemWeave_AppImage_Catalog_PR13993_Resolution_Report.txt` (earlier AppImage report).
  - Untracked: `EMBLEMWEAVE_CANONICAL_DOCS_CORRECTION.patch` and
    `EMBLEMWEAVE_MIRROR_SYNCHRONIZATION_REPORT.md` (separate mirror synchronization work).
- No push was run. Local `main` remains local; the commits are ready for review and a later authorized
  push.


## 14. Remaining limitations and unresolved risks

- **Obelisk crash fix is not live-confirmed.** The original crash was not reproduced, the exact guest call
  chain and stack depth were not traced, and no live obelisk interaction, route selection, chamber
  re-entry, save/reload, or restart-after-interaction test was run.
- **No completed-route save exists and the Save Editor cannot create one.** Route/part are read-only,
  flags cannot be added or removed, no verified progression-flag mapping is known, and no legitimate
  completed-route save was available. Any claim of having a valid completed-route test save would be false.
- **The isolated Save Editor test copy is only file-level and account-open validated.** It was not loaded
  into active gameplay; the engine counted the `.orig` backup as a fourth file in `000` and did not error,
  but slot-menu behavior with that backup was not inspected.
- **Linux video playback has residual cadence and no A/V lip-sync measurement.** The run held 30 fps with
  0 late skips and 0 audio underruns/dropped, but acquire gaps repeated a 16.7/33.3/33.3/50.0 ms pattern
  (~4% over 50 ms). Audio output was muted by configuration, so synchronization between visible pictures
  and audible sound was not verified. No in-game story cutscene triggered by an obelisk was tested.
- **Linux priority is best-effort only.** System libdav1d task threads stayed at nice 0, and `movie-vdec`
  could not raise above nice 0 without `CAP_SYS_NICE`; this was measured in run6 and is now stated in the
  banner and documentation. The one-time warning emitted when `setpriority` fails is compiled in but was
  not captured live in a movie run; only the resulting nice 0 values were observed in run6 thread samples.
  A scheduler under heavier host load could behave differently.
- **System dav1d development package is a manual build prerequisite.** The launcher reports it and gives
  the package hint, but does not install it automatically; native Linux game builds require it
  (`-DNXRT_DAV1D=ON` fails at configure time without headers and `libdav1d`).
- **Branch/version divergence from Windows `#40`.** The current `main` runtime does not contain
  `a2026395`/`1fe710e6`/`ef65814e` (they are not ancestors of HEAD). This pass did not port them; the
  Linux measurements showed no late-skip defect, but a future merge or port should revisit `movie_clock`
  default and frame-delay choices for Fortune's Weave.
- **Windows remains unvalidated.** Compilation is inferred from source-level `#ifdef` preservation only;
  no Windows build, test, or runtime session was run.
- **Run7/8/9 teardown was externally terminated.** The short launches reached their title/boot deadline and
  were stopped by the outer timeout; no clean process exit code or end-of-run teardown result is claimed
  for those diagnostic runs.
- **Linux `media_vdec` group not run.** `test_movie_vdec.cpp` is excluded from the Linux test build; the
  Linux movie path is covered by the live run logs and build wiring rather than that unit group.
