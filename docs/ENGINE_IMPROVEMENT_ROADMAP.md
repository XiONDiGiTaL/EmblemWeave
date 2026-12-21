# Engine improvement roadmap

Last reviewed: 2026-12-21. Scope: the shipping engine, `engine/fefw-recomp`, used by the launcher's **Build the game**
and **Play** workflows. This is a forward-looking engineering plan. Dated test counts and milestone notes below are
historical snapshots, not current repository-wide totals or claims that every item has been validated in a real game.

The Rust crates (`crates/ew-format`, `ew-lift`, `ew-boot`, `ew-runtime`) and the `ew-run`/`ew-native` path are
research and verification work. They are not a second shipping engine and do not replace fefw-recomp.

## 1. Architecture and boundaries

EmblemWeave is launcher plus shipping engine:

```
apps/emblemweave (launcher)
  data validation, build orchestration, settings, saves, mods, cheats, diagnostics
        |
        v
engine/fefw-recomp/game-build
  configure and build the generated game and runtime checks
        |
        v
engine/fefw-recomp/recomp
  AArch64 decode, function/block recovery, C++ emission, hook-site generation
        |
        v
engine/fefw-recomp/runtime
  loader + ABI glue + dispatch
  kernel: handles, SVCs, guest threads, scheduler, sync
  IPC + HLE services (fs, audio, hid, am, acc, vi/nv, ...)
  memory + memory guard + write watch
  graphics: NVN front end -> Vulkan replay/present
  audio: audren renderer -> host sinks
  mods: NxModApi, interface registry, site hooks
  diagnostics: log, crash, watchdog, snapshots, gauges
```

Important invariants:

- **Windows x64 and native Linux x86-64 are supported engine targets.** Linux has a native POSIX runtime, Vulkan
  graphics path, SDL3 audio sink and ELF game build. The Windows engine can also be launched separately through
  Proton, `umu-run` or Wine. Native Linux and compatibility-mode results must stay separate.
- **Guest pointers are host pointers** in the shipping runtime. The heap is a pagefile-backed section with
  primary and alias views where the platform permits it; under Wine/Proton private memory is used instead.
  Do not treat guest addresses, host pointers, executable addresses and GPU addresses as interchangeable in
  new tooling.
- **NVN is emulated over Vulkan.** Do not replace the replay/present path with a second renderer.
- **Services are HLE.** Unsupported services/commands log and return `kStubService`; they are never silently
  reported as successful.
- **Mod compatibility is a product contract.** Trinity, the existing `NxModApi`, the interface registry and
  the hook-site format must keep working. Extend them; do not replace them.
- **Save layout compatibility is a product contract.** The launcher's Save Editor and existing user saves must
  keep working. The volume already uses a committed folder, a copy-on-write work folder and a decided-commit
  journal with roll-forward recovery.

## 2. Subsystem inventory and maturity

Maturity labels used here:

- **Implemented**: code exists and is exercised by unit/integration tests or a documented boot path.
- **Partial**: works for known cases; unsupported cases are reported or bounded.
- **Experimental**: opt-in, research, or not on the shipping path.
- **Unknown**: not established by this inspection; do not treat as working.

| Subsystem | Key paths | Maturity | Evidence | Main limitation / opportunity |
| --- | --- | --- | --- | --- |
| Runtime lifecycle | `src/core/runtime.cpp` | Implemented | Lifecycle tests; session/breadcrumb integration | Startup/shutdown ordering is centralized; repeated init/shutdown is tested |
| Loader / modules | `src/loader`, `src/core/nxmodule.cpp` | Implemented | Loader fixtures and module tests | Lifted-module ABI version is passed by the caller because `NxModule` carries none |
| Dispatch / ABI glue | `src/core/dispatch.cpp`, `abi_glue.cpp` | Implemented | Runtime/lift tests | Indirect-call behavior is performance- and correctness-sensitive |
| Kernel / scheduler | `src/kernel/sched.cpp`, `thread.cpp`, `time.cpp` | Implemented | Thread, sync, starvation and lifecycle groups | One host thread per guest thread; timing semantics must not change casually |
| Kernel synchronization | `src/kernel/kernel_sync.cpp`, `src/os/sync.cpp` | Implemented | Large `kernel_sync` group, including random-operation stress | No system-wide wait-for graph for deadlock attribution |
| IPC / service routing | `src/ipc`, `src/services` | Implemented | Per-service groups; command tables in `runtime/docs/S3c_commands.md` | Guest-side server ports (`CreatePort`, `ReplyAndReceive`) are not implemented |
| Filesystem / RomFS / saves | `src/services/fs.cpp`, `fs_volume.cpp`, `fs_romfs.cpp` | Implemented | `svc_fs`, `svc_fs_volume`, `svc_fs_romfs` | Fault-injection coverage for interrupted commits should be expanded |
| Audio renderer | `src/services/audren` | Implemented | Many `svc_audren_*` groups | Per-voice lifetime history is not retained for post-mortem diagnosis |
| Audio output | `src/services/audio_out.cpp`, `audio_*` sinks | Implemented | `svc_audio_out`, paced, XAudio2 and SDL3 tests | Device changes/recovery need a dedicated validation matrix |
| HID / input | `src/services/hid.cpp`, `src/gfx/input.cpp`, `src/gfx/play` | Implemented | `svc_hid`, `tt_hid`, input-file tests | Controller hot-plug/reconnect has no dedicated stress test in the inspected tree |
| Memory / heap | `src/mem/memory.cpp`, `write_watch.cpp` | Implemented | `memory`, `write_watch`, `memguard`, memory-snapshot tests | No allocation counts or per-subsystem attribution |
| Memory guard | `src/diag/memguard.cpp` | Implemented | `memguard`; report contains footprint, frame times, gauges | Polling heuristic; no per-resource leak detection |
| NVN front end / Vulkan | `src/gfx/nvn` (90 files) | Implemented | Many `nvn_*` groups and scene oracles; docs/S4d/S4e | Device loss is detected and reported, but automatic recovery is not implemented; GPU lifetime under pending submissions needs explicit tests |
| Shader/pipeline caches | `src/gfx/nvn/nvn_shaders.cpp`, `nvn_pipeline.cpp`, `nvn_gpl.cpp` | Implemented | Cache/prewarm/GPL tests; `[nvn]` cache keys documented | Cache growth and invalidation need routine bounds/measurement |
| Mods / Trinity / hooks | `src/services/mods_dll.cpp`, `mod_interfaces.cpp`, `src/core/hooks.cpp` | Implemented | `mod_api`; interface registry; hook tests | Hook chains have no owner/conflict metadata; removal is by id |
| Overlay / in-game UI | `src/gfx/overlay.cpp`, `src/gfx/play` | Implemented | Graphics/play tests | Must not become a second source of truth for settings |
| Diagnostics | `src/diag` | Implemented | `crash`, `diag_memory`, `watchdog`, `log_config`, `soak` | Text reports with an optional minidump and stable exception names; service result-code adoption and real-game validation remain |
| Build and tests | `runtime/CMakeLists.txt`, `runtime/tests`, `runtime/scripts` | Implemented | Runtime test groups, CTest and lift tests where the relevant toolchain exists | Local build-directory/cache fragility; CI does not replace real-game validation |

Existing infrastructure that must be reused, not duplicated:

- one logger (`src/diag/log.cpp`) with levels, subsystem tags, thread ids and rotation;
- one crash/report path (`crash.cpp`) used by the watchdog, memory guard and fatal service;
- one thread registry and one freeze watchdog;
- one frame/gauge/soak system (`gauge.cpp`, `nxrt/gauge.h`);
- one mod API and one interface registry (`mod_api.h`, `mod_interfaces.h`);
- one hook system (`hooks.h`);
- one NVN replay/graphics backend.

## 3. What is already strong

These are not roadmap gaps and should not be rebuilt:

1. **Evidence-based bring-up.** The runtime has loader fixtures, scene oracles, a large NVN test set, service
   command tests, and independent lift tests where the external toolchain is available.
2. **Graphics maturity.** NVN device, pools, block-linear textures, ASTC transcoding, shader translation,
   persistent shader/pipeline caches, GPL parts and prewarm, texture residency and pool mirroring are all
   implemented and documented. The opportunity is bounded lifetime and validation, not a new renderer.
3. **Save resilience.** The filesystem volume already has a decided-commit journal, roll-forward recovery,
   copy-on-write work data, tombstones and a cross-process lock.
4. **Mod capability discovery.** `NxModApi` version 7 exposes `get_interface`, with a canonical name/version
   registry and duplicate registration refusal. Extend this rather than inventing a parallel capability service.
5. **Existing diagnostics.** Crash reports, freeze dumps, memory-limit reports, memory snapshots, gauges, soak
   sampling and a sampling profiler already exist. Milestone 1 extends them with a session id and breadcrumbs.
6. **Kernel stress coverage.** Synchronization includes randomized-operation stress, starvation, busy-mutex and
   lifecycle tests.

## 4. Priority weaknesses and risks

### P0: diagnostic gaps that make field reports hard to use

1. **Crash artifacts are platform-limited.** An optional Windows minidump writer exists and is disabled by default;
   Linux uses its POSIX crash-report path. A consistent, safely captured crash artifact across both platforms and
   a privacy review of opt-in dump contents remain open. A dump must never be required for the text report to work.
2. **No generic structured error code.** Service results are numeric result codes; the logger has severity,
   subsystem and thread, but no stable `error=...` field shared by runtime, graphics, audio, FS and mods.
   Correlating failures currently depends on message text.
3. **Handler re-entrancy and allocation.** The crash handler uses host APIs and formatted strings. The new
   session id is generated before installation and breadcrumbs are bounded, but a damaged heap can still break
   report generation. This is documented, not solved.
4. **Build reproducibility.** `runtime/build/release` was found configured with a bare `clang-cl` that is not on
   the shell PATH. The working local build is `build_v6_clang`. A clean configure path must be deterministic.
5. **No checked-in performance baseline.** The repository has frame timing, hitch counters, gauges and a soak
   format, but no baseline artifact tied to a game build, GPU, driver and settings.

### P1: reliability and resource lifetime

6. **No system-wide deadlock graph.** Individual waits have timeouts and the watchdog dumps stacks on a frame
   stall, but there is no graph naming waiters, owners and dependency cycles across mutexes/events/semaphores.
7. **No allocation attribution.** The memory guard reports process footprint and peaks, not allocation counts,
   subsystem ownership, or leaks at shutdown. Pools and GPU resources have gauges, but not a unified lifetime
   ledger.
8. **GPU resource lifetime.** The replay path tracks pending submissions and deferred destruction, and device
   loss is detected and reported, but there is no dedicated stress test for destroying pools/textures/pipelines
   while commands still reference them, and device-loss recovery is absent.
9. **Audio voice lifetime.** Renderer queues, underruns and drops are measured, but a failed voice release or a
   buffer that never completes is hard to trace after the fact.
10. **Hook ownership and conflicts.** Multiple hooks at one address are intentional and run in order, but the
    API has no owner label, conflict report, or duplicate-registration warning. A mod can silently change the
    chain for another mod.
11. **Input hot-plug.** Controller disconnect/reconnect and focus changes are not covered by a dedicated test
    matrix; the runtime must not leave a guest pad stuck.

### P2: validation and platform coverage

12. **Save fault injection.** The journal design is sound; tests should kill/abort at each commit phase and prove
    recovery, including a full disk and a read-only folder.
13. **Path confinement.** Guest paths must be proven unable to escape their mount, including `..`, symlinks and
    alternate separators on Windows.
14. **Cross-platform runtime parity.** The native Linux engine is implemented and has been exercised in desktop
    gameplay. Continue measuring platform-specific memory, write-watch, GPU imports, audio devices, shutdown and
    long-session behavior. Validate Proton as a separate Windows-engine compatibility path rather than treating it
    as the native Linux implementation.
15. **Real-game regression matrix.** Unit tests cannot prove the retail game still boots, renders, plays audio and
    saves. A small repeatable session script is needed for release validation.
16. **Documentation drift.** `runtime/README.md` described services as stubs and audio as out of scope long after
    both were implemented; `docs/ARCHITECTURE.md` presented the Rust research path as the architecture. Both are
    corrected with this roadmap.

## 5. Milestone 1 delivered in this change

### 5.1 Bounded, numbered log rotation

- Added `LogOptions::max_mb` (default 64) and `LogOptions::backups` (default 2), with config keys
  `[log] max_mb` / `NXRT_LOG_MAX_MB` and `[log] backups` / `NXRT_LOG_BACKUPS`.
- The log rotates `<path>.<backups>` ... `<path>.1` when the next line would exceed the cap; `backups = 0`
  discards rotated data; `max_mb = 0` disables size rotation; backups are clamped to 0..32.
- The existing `<path>.prev` behavior is preserved and documented as separate from numbered backups.
- Cost: a size check per line; rotation only when the cap is crossed.

### 5.2 Runtime session identity and breadcrumbs

- Added `src/diag/context.cpp` with:
  - a random 16-hex-digit per-process session id, generated from `platform::random_bytes`;
  - `diag_session_begin`, `diag_note_event`, `diag_recent_events`, `diag_clear_events`;
  - a fixed 32-entry ring with subsystem, host thread id, milliseconds since session start and bounded text.
- `runtime::init` starts the session and records initialization; shutdown, memory-init failure, mod load/decline/
  start, module mapping, watchdog fire/dump and fatal-service requests add breadcrumbs.
- The crash report, watchdog freeze/thread dump, memory-limit report, memory snapshot and fatal report include
  `runtime session:` and the recent events.
- The crash handler's session id is materialised in `crash_install`, so the handler does not allocate it while
  the heap may be damaged.
- Cost: one mutex and a 32-entry ring; events are lifecycle-only, not per-frame.

### 5.3 Tests and documentation

- `tests/test_log_config.cpp`: bounded numbered rotation, zero-backup discard.
- `tests/test_crash.cpp`: session/event lines and the 32-entry bound.
- `tests/test_watchdog.cpp`: session and breadcrumb sections.
- `tests/test_diag_memory.cpp`: session and breadcrumb sections.
- `runtime/docs/CONFIG.md`: new keys, rotation semantics, sample ini; malformed direct-environment rows moved to
  the direct-environment table.
- `runtime/README.md`: diagnostic layout, status/gaps corrected, test-group count corrected.
- `docs/ARCHITECTURE.md`: shipping engine made primary; Rust path marked research-only.
- This roadmap.

Historical verification snapshot for this milestone: `nxrt_tests.exe --all` in the Release `build_v6_clang` tree
reported `1026 passed, 0 failed, 29 skipped (of 1055)` on 2026-12-01. This is not the current test count. The
focused diagnostic groups were also run directly after their edits. CTest, the graphics test binary and a retail game session were not run for this
milestone, so no game-compatibility or performance claim is made.

Not done in Milestone 1: minidump, allocation attribution, hook ownership, device-loss recovery, real-game run,
performance measurement.

## 6. Prioritized implementation plan

Each item lists a dependency and the evidence required before it is called done.

### P0-1: Crash artifact and structured errors

**Work**

- Add an optional Windows minidump writer (`MiniDumpWriteDump` from `dbghelp`) behind a config key; write it
  after the text report, before termination, from a path that is validated at installation.
- Add a stable log field for service/runtime error codes without changing the existing line format that tests
  depend on (append-only or a new event record; do not rewrite the logger).
- Add a small catalog of diagnostic event names and document ownership.

**Depends on:** crash handler; session/breadcrumb work above.

**Tests:** child-process crash modes (`crash_av`, `crash_trap`, `crash_stackoverflow`), a handler that fails to
write its primary report, and a check that no personal data is collected.

**Measurable outcome:** a developer can open one dump and see the session, exception, thread and module state
without a debugger; report generation still succeeds for the existing crash modes.

**Risk:** minidump writing allocates and may deadlock in a damaged process. Keep it optional, time-bounded and
outside the gameplay path; never make the text report depend on it.

**Status (2026-12-01):** implemented in `eede03f9`. `[diag] minidump` (default off) derives `<report>.dmp` at
install, writes it after the text report on a helper thread with a 5 s bound, and only logs a warning on failure.
Reports carry `structured error: error=windows_exception:0x... name=...`, with the stable names in
`crash_error_name`; `log_errorf` appends ` error=<domain>:0x<code>` without changing existing log lines. Tests
cover `crash_av`, `crash_trap`, `crash_stackoverflow`, a locked dump path whose text report still succeeds, the
install-time path check, and the unchanged logger format (crash 24/24, log_config 27/27, full suite 1034 passed /
29 skipped). Still open: service call sites adopting `log_errorf`, real-game validation, and a privacy review of
opt-in dump contents.

### P0-2: Reproducible build and test entry point

**Work**

- Make the configure path independent of a shell PATH that lacks `clang-cl`; fail with an actionable message.
- Document one clean build command and one focused test command.
- Record the toolchain, CMake cache and test count in the build output.

**Depends on:** none.

**Tests:** clean configure in a new build directory, then build and run the diagnostic groups.

**Measurable outcome:** a fresh checkout reaches a passing focused test run without hand-editing a CMake cache.

### P1-1: Wait-for graph and deadlock report

**Work**

- Extend the existing kernel synchronization bookkeeping with owner/waiter edges (mutex owner, event/semaphore
  waiter, queue waiter) and expose a read-only snapshot to the watchdog.
- On a freeze, print waiters, owners, primitive address/type and wait duration; detect cycles explicitly.
- Do not report a deadlock from elapsed time alone. A long but progressing wait must remain a stall warning.

**Depends on:** kernel sync, thread registry, watchdog.

**Tests:** two-thread cycle, three-thread cycle, timed wait that expires, condition-variable wake, and a
false-positive case with a slow but live thread. Run under the existing synchronization stress test.

**Measurable outcome:** a freeze dump names the cycle and the owners; no new false deadlock reports in the
stress and starvation groups.

### P1-2: Allocation and resource lifetime ledger

**Work**

- Add optional allocation counters (count, bytes, peak) and per-subsystem tags where ownership is already known.
- Track module/mod ownership of hooks and key resources so unload can report leaks.
- Reuse the gauge registry for live counts; do not add a second statistics service.
- Keep the ledger off in normal play unless a config key or development build enables it.

**Depends on:** memory allocator, mod registry, gauge registry.

**Tests:** repeated init/shutdown, mod load/unload, texture/pool creation and destruction; assert counters return
to baseline in a development run.

**Measurable outcome:** a long-session soak can distinguish a real leak from high-water caching; shutdown reports
outstanding owned resources by subsystem.

### P1-3: GPU lifetime and device-loss handling

**Work**

- Add a stress test that records commands referencing a texture/pool/pipeline, then destroys the object before
  submission completion; assert deferred destruction waits for the fence.
- Audit NVN object destruction against replay pending submissions, descriptor sets and pipeline caches.
- Add a bounded cache-growth report; do not change cache formats without a migration.
- **A lost device stops the process.** `device_lost()` (`vk_renderer.cpp`) writes one report to the crash report
  path and ends the process with exit code 5; there is no in-process recovery, device recreation or automatic
  restart. Every detection site (fence wait, acquire, submit and present) takes that one path. The report carries
  the GPU/driver/swapchain context, video-memory budget and use, the Vulkan/NVN gauges, the process and system
  memory snapshot and the thread dump. See `engine/fefw-recomp/runtime/docs/ISSUE_37_DEVICE_LOST.md`.
- The loss is forced in tests with `NXRT_GFX_FORCE_DEVICE_LOST=<presented frames>` through the real fence-wait
  detection, and `gfx_present` checks that the process exits 5 and writes the report. A bounded 3 s soak
  (`gfx_present.bounded_soak_records_memory_and_gpu_gauges`) records `ws`, `private`, `vk.memory_bytes` and
  `vk.images` at 0.5 s intervals. Long-session recovery or restart, if ever wanted, remains a separate design.

**Depends on:** NVN replay, object registry, crash/diagnostic path.

**Tests:** object-lifetime stress, cache growth over repeated loads, forced `VK_ERROR_DEVICE_LOST` in a test
harness where the driver permits it.

**Measurable outcome:** no use-after-free in the lifetime stress; the existing device-loss report remains
actionable and carries the session/breadcrumbs. Automatic recovery remains unsupported until separately designed
and tested.

### P1-4: Audio voice lifecycle diagnostics

**Work**

- Keep a bounded per-voice history (allocated, started, buffers queued/completed, released, failed) and expose
  it in the memory/freeze report and a gauge.
- Add explicit counters for failed submissions and buffers that never complete.
- Validate device open/close/reopen and shutdown with pending voices.

**Depends on:** audren renderer, sinks, gauge registry.

**Tests:** repeated voice allocation/release, buffer completion, underrun, device close with pending buffers.

**Measurable outcome:** a stuck voice can be attributed to a voice id and lifecycle stage; no audio thread is
terminated by a watchdog threshold.

### P1-5: Hook ownership and conflict reporting

**Work**

- Extend the existing hook registration path with an optional owner/mod label and a conflict query; keep existing
  function signatures or add a compatible variant.
- Log duplicate/overlapping registrations by owner and address. Do not silently reorder or overwrite hooks.
- Preserve registration order and the current "first nonzero entry hook wins" behavior.
- Report original-instruction restoration and hook removal in diagnostics.

**Depends on:** hooks API, mod loader identity.

**Tests:** multiple hooks at one site, removal order, a mod unloading with live hooks, duplicate registration.

**Measurable outcome:** a mod conflict is visible before it becomes a gameplay bug; existing mods and Trinity
continue to load unchanged.

### P1-6: Input hot-plug and focus matrix

**Work**

- Exercise controller connect/disconnect/reconnect, multiple pads, keyboard focus loss and overlay capture.
- Ensure a disconnected pad releases held buttons and does not leave a guest pad stuck.
- Validate dead zones and trigger ranges against the game's controls without adding a new abstraction layer.

**Depends on:** SDL3 platform input, HID service.

**Tests:** scripted input-file tests and a manual device matrix; record which parts are mock-only.

**Measurable outcome:** disconnect during play does not leave a stuck input; focus changes do not inject input
into the game.

### P2-1: Save and filesystem fault injection

**Work**

- Add tests that abort at each commit phase, leave a partial journal, fill the disk, and make the folder
  read-only; verify roll-forward or a clear refusal without data loss.
- Add path-confinement tests for `..`, absolute paths, symlinks and Windows separators.
- Keep the save layout and Save Editor compatibility unchanged.

**Depends on:** volume journal, test fixtures.

**Tests:** fault-injection matrix; repeated mount/unmount; recovery after abnormal shutdown.

**Measurable outcome:** every interrupted commit either completes on the next mount or is refused with the
decided marker preserved; no guest path escapes its mount.

### P2-2: Platform validation and real-game regression

**Work**

- Maintain separate Windows and Proton result tables.
- Run a scripted retail session: boot, title, first map, audio, save, reload, exit.
- Capture frame-time percentiles, memory, GPU memory, audio underruns and startup time with the same game build,
  GPU, driver and settings.
- Check device loss, alt-tab/focus, resolution change and controller reconnect where hardware permits.

**Depends on:** all reliability items above; a test machine and retail data.

**Measurable outcome:** a release candidate has a repeatable pass/fail record, not a single anecdotal play test.

## 7. Testing requirements

### Unit and integration

- Every change gets a focused test in the owning group; do not add a parallel test framework.
- Crash/watchdog/memory-report changes use child-process modes so a fault does not take down the suite.
- Service changes keep command-table tests and `kStubService` behavior.
- Mod changes run `mod_api` and an existing third-party/Trinity compatibility check where available.
- Graphics changes run the relevant NVN group and a scene oracle; shader/cache changes must state whether a cold
  or warm cache was used.

### Stress and soak

- `kernel_sync` random operations and starvation groups.
- `runtime_lifecycle` repeated init/shutdown and handle baseline.
- `soak` sampler and gauges.
- New: GPU object lifetime, repeated mod load/unload, audio voice churn, save fault injection.
- Long sessions must use `[diag] soak_csv` and report the sample interval, duration and game scene.

### Real game

Unit success is not game compatibility. A release check must state:

- game build/update and module hashes;
- Windows version, GPU, driver, Vulkan version;
- whether the run was native Windows or Proton;
- the scene, duration and whether audio/video were actually observed;
- crashes, device loss, save/reload result and frame-time distribution.

## 8. Performance measurement protocol

No performance improvement is claimed in this change.

Before optimizing, capture a baseline with the same machine and content:

| Metric | Source |
| --- | --- |
| Average FPS, 1% low, frame-time p50/p95/p99 | existing frame timing / gauges / soak JSON |
| CPU frame time and submission time | existing hitch/phase timers and profiling |
| GPU time | `nvn.cnt.gpu_us` from the soak sampler |
| Process private commit, working set, peak | memory guard, soak |
| Video memory budget/use and live objects | VMA gauges, NVN gauges, `nvn.census` |
| Shader/pipeline cache hits and compile time | `nvn` counters and logs |
| Audio queue, underruns, drops | audio sink stats and soak gauges |
| Startup and resource-load time | log timestamps and hitch counters |

Rules:

- Compare like with like: same game build, scene, settings, GPU, driver, resolution and cache state.
- Report variance and the number of runs; do not optimize for average FPS alone.
- A cache-warm result is not a cold-start result.
- If a change cannot be measured in the available environment, say so and leave the optimization unclaimed.

## 9. Dependencies and sequencing

```
P0-1 crash artifact ───────┐
P0-2 reproducible build ───┼─> reliable field reports
P1-1 wait graph ───────────┘
P1-2 allocation ledger ────┬─> leak/ownership claims
P1-3 GPU lifetime ─────────┘
P1-4 audio lifecycle ──────> device/shutdown validation
P1-5 hook ownership ───────> mod conflict handling
P1-6 input hot-plug ───────> platform matrix
P2-1 save fault injection ─> release confidence
P2-2 platform/real game ───> final acceptance
```

Do not start graphics performance work before P0-2 (reproducible build) and the measurement protocol are in
place. Do not add a second logger, mod registry, capability registry, renderer or save system to satisfy a
roadmap item.

## 10. Risks and guardrails

- **Diagnostics can cause the failure they diagnose.** Locking, allocating or formatting inside a crash handler
  can deadlock. The session id is pre-generated and events are bounded; future work must preserve that rule.
- **False watchdog positives.** Long texture transcodes and shader compiles are legitimate. Use progress
  heartbeats (`diag_progress`) and report stalls; never kill gameplay threads on a threshold alone.
- **Pooling is not free.** Do not add object pools without a measured allocation rate and a demonstrated frame
  benefit; pools can hide retention and add synchronization.
- **Timing semantics.** Scheduler and frame-limiter changes need correctness tests before performance claims.
- **Mod API compatibility.** Additive interfaces only; preserve `NxModApi` versions, Trinity behavior and the
  existing interface registry.
- **Save compatibility.** No format change without necessity and a migration; the Save Editor is a consumer.
- **Platform claims.** Windows native, Proton and native Linux are separate rows in every result table.
- **Cache state.** Shader/pipeline caches materially change startup and hitch results; always state cold/warm.
- **No fake success.** Unsupported services remain logged and return the documented stub result. Do not convert
  them into silent successes to make a test pass.

## 11. Immediate next milestone

Recommended next milestone: **P0/P1 reliability**, in this order:

1. Minidump plus structured error field (P0-1).
2. Reproducible clean build/test command (P0-2).
3. Wait-for graph in the watchdog (P1-1).
4. Allocation/resource ledger for mods and GPU objects (P1-2).
5. GPU lifetime stress and clean device-loss reporting (P1-3).
6. Audio voice history (P1-4).
7. Hook ownership/conflict reporting (P1-5).

Then run the save fault matrix (P2-1) and a scripted retail session on Windows, with a separate Proton run
(P2-2). Each item should be an independently revertible commit with its focused tests and an honest note about
what was not exercised.
