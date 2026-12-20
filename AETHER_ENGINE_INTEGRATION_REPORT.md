# AETHER Engine Integration Report

Date: 2026-12-20
Repository: `XiONDiGiTaL/EmblemWeave`
Branch: `main` (local commits only, not pushed)

## 1. Initial engine architecture findings

EmblemWeave runs recompiled AArch64 guest modules of Fire Emblem: Fortune's Weave as native host code through
the `nxrt` runtime in `engine/fefw-recomp/runtime`. The native executable `fefw` links the runtime, the game
module tables, and the lifted code. Windows and Linux share the runtime core and differ only in the platform
backend and host integration.

Key systems found during the investigation:

- **Runtime lifecycle** (`src/core/runtime.cpp`): `runtime::init()` loads configuration, initialises logging and
  diagnostics, raises the main-thread stack limit on Linux, optionally installs symbols and a crash handler, then
  initialises guest memory, services, kernel state, and diagnostics. `runtime::shutdown()` stops services and
  writes the summary.
- **Guest dispatch** (`src/core/dispatch.cpp`): lifted functions are stored in an open-addressing hash table with
  atomic acquire loads and a per-thread 1,024-entry direct-mapped cache. The cache uses the hash set index
  `((addr >> 2) ^ (addr >> 12)) & 1023`. A registration replacement or `fn_clear()` increments an epoch; threads
  clear their cache on the next lookup. Address zero must never be cached.
- **CPU scheduling** (`src/kernel/sched.cpp`): a console-core scheduler models guest thread scheduling, spin
  hints, and console core behaviour. The runtime also uses native background worker pools for non-guest work, but
  those pools are created at start-up by their owning systems.
- **Vulkan renderer** (`src/gfx/vk_device.cpp`, `src/gfx/vk_renderer.cpp`, `src/gfx/extras`): physical device
  selection, device-local heap discovery, VMA allocation, swapchain/headless presentation, TAAU, FSR, NIS, MAKO,
  picture controls, HDR output, and an adaptive mip/status controller in `src/gfx/perf.cpp`. The renderer already
  reports per-frame GPU milliseconds.
- **NVN compatibility and replay graphics** (`src/gfx/nvn/`): the game's NVN calls are replayed on Vulkan.
  Existing systems include the frame limiter integration in `nvn_present.cpp`, pipeline-library shader part
  compilation and `pace_shader_work()` in `nvn_gpl.cpp`, persistent pipeline key prewarm in `nvn_prewarm.cpp`,
  asynchronous texture preparation with a memory budget in `nvn_texprep.cpp`, GPU texture residency and texture
  pools, game submission GPU timing, and replay state caches. The replay layer does not expose scene visibility
  or occlusion data.
- **Platform layer** (`include/nxrt/platform.h`, `src/platform/posix`, `src/platform/win32`): already provided
  physical core count, handheld detection, thread, file, clock, and window helpers, but no host memory or power
  query needed by an automatic hardware policy.
- **Diagnostics and tests** (gauge registry, overlay, `runtime/tests`, `tools/perf/scene_bench.py`,
  `docs/SCENE_BENCHMARK.md`): the gauge registry is lightweight and thread-safe; `nxrt_tests` groups are
  auto-registered; the real-scene benchmark script measures a fixed scripted route around one fixed save using
  existing frame CSV and renderer profiling instrumentation.

Missing or insufficient capabilities at the start:

- No single hardware capability probe, tier classification, or policy source shared across subsystems.
- No per-frame deadline and bottleneck telemetry feeding background work policy.
- No rollback controller for adaptive work throttling.
- The direct-mapped dispatch cache cannot keep common colliding indirect targets together.
- No unified diagnostic summary or JSON snapshot for AETHER state and subsystem status.
- No scene visibility data for Horizon and no measured basis for DrawStream batching or asynchronous compute.

Platform constraints found:

- POSIX memory information is available from `/proc/meminfo` with `sysconf` fallback; battery data is optional and
  depends on `/sys/class/power_supply/BAT0` through `BAT3`.
- Win32 provides `GlobalMemoryStatusEx` and `GetSystemPowerStatus`.
- Dedicated VRAM cannot be assumed on integrated or handheld systems; unified memory must use a shared budget.
- The Windows toolchain and a Windows host were not available in this workspace.

## 2. Existing systems reused

AETHER was integrated with these existing systems rather than duplicating them:

- Runtime init, shutdown, logging, configuration, and summary in `src/core/runtime.cpp`.
- The existing function hash and epoch invalidation in `src/core/dispatch.cpp`.
- Console-core scheduler in `src/kernel/sched.cpp` (unchanged).
- Vulkan device selection, heap discovery, VMA allocator, and renderer GPU timing.
- Existing persistent pipeline key cache and predictive prewarm in `nvn_prewarm.cpp`.
- Existing pipeline-library background shader compilation, urgent-job bypass, and `pace_shader_work()` in
  `nvn_gpl.cpp`.
- Existing asynchronous texture preparation, ASTC conversion, and budget in `nvn_texprep.cpp`.
- Existing GPU texture pool and residency management in `nvn_gpu_texture.cpp`.
- Existing FrameLimiter, presentation path, and frame CSV counters in `nvn_present.cpp`.
- Existing TAAU, FSR, NIS, MAKO, HDR, and picture output code. AETHER does not replace or scale them.
- Existing adaptive mip and overlay status controller in `src/gfx/perf.cpp`.
- Existing gauge registry and overlay reporting.
- Existing platform abstraction and handheld detection.
- Existing test framework and real-scene benchmark workflow.

## 3. AETHER architecture and integration points

AETHER is a native `nxrt` module in `runtime/include/nxrt/` and `runtime/src/aether/`. Its sources are discovered
by the existing runtime CMake glob and compiled into `libnxrt`, which links into `fefw`. It does not load a
plugin or external library and does not depend on the launcher.

Core pieces:

- **Equilibrium** (`equilibrium.cpp`): probes logical CPUs, physical cores, architecture, AVX2/AVX-512/NEON flags,
  host memory, battery state when present, handheld state, and later the selected Vulkan GPU. Pure
  `classify_tier()` and `compute_policy()` functions produce one of five tiers:
  Handheld, Integrated, Constrained, Balanced, Enthusiast.
- **Policy defaults**:
  - Handheld and Constrained: 1 background worker, prewarm queue 2,500, texture preparation 512 MiB.
  - Integrated: 1 background worker, prewarm queue 4,000, texture preparation 768 MiB.
  - Balanced and Enthusiast: 2 background workers, prewarm queue 5,000, texture preparation 1,024 MiB.
  - Memory budget: 70 percent of system RAM. Unified GPU video budget: 60 percent of that memory budget.
    Dedicated GPU video budget: 80 percent of the largest device-local heap.
  - Explicit configuration keys always override these defaults because AETHER supplies only `config_get_*`
    fallback values.
- **Oracle** (`aether.cpp`): receives one `FrameSample` per real game frame, keeps a fixed 120-sample ring, and
  evaluates every 30 frames and on the first sample. It computes p50, p95, p99, average FPS, GPU milliseconds,
  pacing wait, late ratio, and bottleneck state. Two consecutive pressure windows raise speculative shader delay
  to 1 or 2 ms; two consecutive calm windows roll it back to zero. Neutral windows reset the counters. System RAM
  refreshes at most once per second; video memory percent and shader backlog come from existing engine counters.
- **GuestCore cache** (`aether_guest_cache.h`): `GuestFnCache = BasicGuestFnCache<4, 256>`, 1,024 entries per
  thread (16 KiB entry storage plus 256-byte replacement cursor), set-associative, separate tag and function
  arrays per 64-byte set, way-index selection that compiles to conditional moves with one function load in the
  measured Linux Release build, FIFO-like round-robin replacement per set, in-place refresh, zero-address
  rejection, and clear on epoch change.
- **Benchmark Lab** (`benchmark.cpp`): deterministic conflict and spread cache traces, modeled engine-style
  backing hash, and Oracle transition/overhead trace. JSON report output is available through
  `NXRT_AETHER_BENCH_JSON`. The timed cache segment counts and verifies exactly the measured requests; misses
  include the modeled backing lookup and insert, and the report includes hits, misses, hit rate, and full
  nanoseconds per lookup from the same pass.
- **Diagnostics** (`aether.h`): summary, JSON snapshot with hardware, policy, telemetry, event history, and 13
  subsystem status entries; 11 gauges registered in the existing gauge registry.

Integration points:

| File | Change |
| --- | --- |
| `runtime/include/nxrt/platform.h`, `src/platform/posix/platform_posix.cpp`, `src/platform/win32/platform_win32.cpp` | Added `HostMemoryInfo`, `host_memory_info()`, `HostPowerInfo`, `host_power_info()`. POSIX reads `/proc/meminfo`, `sysconf`, and battery sysfs files. Win32 uses `GlobalMemoryStatusEx` and `GetSystemPowerStatus`. |
| `src/core/runtime.cpp` | Calls `aether::init()` after config, log, stack, and crash setup, before memory and services. Adds `aether::summary()` to runtime summary. Calls `aether::shutdown()` before the shutdown completion event. |
| `src/core/dispatch.cpp` | Replaced direct-mapped `FnCacheEntry t_fn_cache[1024]` with `thread_local aether::GuestFnCache`. Epoch change calls `clear()`. Hit calls cached function; miss resolves through `fn_lookup()`, inserts, and calls. |
| `src/gfx/vk_device.cpp` | After physical device selection and memory heap walk, registers GPU name, vendor/device IDs, device type, device-local heap bytes, and API version with AETHER. |
| `src/gfx/nvn/nvn_present.cpp` | On each non-repeated present after `end_frame()`, sends wall interval, render span, game GPU time plus present GPU time, limiter wait, present call time, the FrameLimiter effective rate (lower of cap and game rate, including frame generation pacing), live video memory percent, and shader backlog. |
| `src/gfx/nvn/nvn_prewarm.cpp` | Uses AETHER defaults for queue limit and worker threads; explicit `[nvn] prewarm_max_queue` and `prewarm_threads` still win. |
| `src/gfx/nvn/nvn_gpl.cpp` | Uses AETHER default for `gpl_threads`; `pace_shader_work()` adds Oracle speculative delay bounded by `[nvn] compile_pace_ms`, with urgent draw-blocking jobs still bypassing sleep. |
| `src/gfx/nvn/nvn_texprep.cpp` | Uses AETHER default for `[nvn] tex_prep_mb`. |

Data flow: hardware/platform probes and Vulkan GPU registration feed Equilibrium; Equilibrium produces policy
defaults consumed by existing pools and telemetry state; presentation produces `FrameSample` records; the ring
and Oracle produce stats, gauges, summary, and the atomic throttle; pipeline-library workers read the throttle
without taking the AETHER mutex. No per-frame heap allocation occurs in the AETHER path.

## 4. Technologies implemented

- **Equilibrium**: Implemented. Real capability detection, five tiers, unified/dedicated memory handling,
  automatic budgets, GPU registration update, tests for boundaries and real host probe.
- **GuestCore**: Implemented. Four-way 1,024-entry dispatch cache wired into every indirect guest dispatch,
  preserving exact semantics and epoch invalidation; associativity, capacity, update, zero-address, and full
  cache tests. Synthetic benchmark shows conflict hit rate rising from 33.4 percent to 100 percent and spread hit
  rate from 85.4 percent to 99.4 percent. After optimizing the lookup path, the synthetic full cost per lookup
  falls from 6.0690 ns to 2.4990 ns on the conflict trace and from 2.9743 ns to 2.5479 ns on the spread trace.
  It does not claim gameplay FPS from the synthetic trace; the real-scene A/B in section 12 shows no
  measurable difference between AETHER runtime hooks enabled and disabled, and does not toggle this compiled
  cache layout.
- **Oracle**: Implemented. Deterministic pressure and recovery windows, hysteresis, bounded 0/1/2 ms speculation
  delay, rollback counting, event history, memory pressure handling, invalid sample filtering, concurrent
  reader/writer tests. Average observed overhead in the synthetic trace was 34.73 ns per frame on this host.
- **Forge**: Implemented through existing engine systems. Existing persistent pipeline cache, predictive key
  prewarm, and pipeline-library workers remain the implementation; AETHER supplies hardware-derived worker and
  queue defaults and Oracle throttles speculative shader work under sustained pressure while urgent work keeps
  priority.

## 5. Technologies partially implemented

- **Adaptive CPU Scheduler**: Partial. Console-core scheduler and thread-affinity rules are untouched. AETHER
  supplies hardware-derived background worker limits to existing worker pools at start-up. No dynamic work
  stealing or live pool resizing is added.
- **GPU Intelligence**: Partial. Samples per-frame GPU time and reports bottleneck state. No asynchronous compute
  or command submission path is introduced because there is no measured basis yet.
- **Vault**: Partial. Computes memory budgets, samples system RAM and live VRAM pressure, and feeds pressure into
  Oracle. VMA and NVN texture pools still own actual allocation and eviction; budgets are advisory, not hard caps.
- **Stream**: Partial. Reuses existing packed RomFS caches and asynchronous texture preparation; applies AETHER
  texture preparation budget defaults. No predictive asset prefetch or load cancellation is added.
- **Vision**: Partial. Observes GPU workload and leaves TAAU, FSR, NIS, MAKO, HDR, and adaptive mip controls
  unchanged. AETHER does not alter internal resolution or visual quality settings.
- **TextureCore**: Partial. Reuses existing texture pool, upload preparation, ASTC conversion, and residency
  handling; applies AETHER texture preparation budget defaults. No new upload scheduling path is added.
- **Pulse**: Partial. Combines the existing FrameLimiter with AETHER deadline, p95, fps, late-frame, pacing wait,
  and bottleneck telemetry. Oracle throttles speculative background shader work on sustained pressure. Frame
  limiter algorithm and presentation mode handling are unchanged.

## 6. Technologies not yet implemented and why

- **DrawStream**: Planned. Existing NVN replay state caches remain in use. No draw batching, descriptor reuse
  rewrite, or command-buffer reuse is added. The command stream is replayed at a layer where batching compatible
  draws needs ordering and state proof, and no measured submission bottleneck was available without gameplay.
- **Horizon**: Planned. The NVN replay layer does not expose a reliable scene visibility graph, occlusion
  information, or object metadata. Implementing culling from invented assumptions could cull gameplay-relevant
  objects or effects, so it was not attempted.

## 7. Files and subsystems modified

Runtime core and platform:

- `engine/fefw-recomp/runtime/include/nxrt/aether.h` (new public AETHER API)
- `engine/fefw-recomp/runtime/include/nxrt/aether_guest_cache.h` (new dispatch cache)
- `engine/fefw-recomp/runtime/include/nxrt/platform.h` (host memory and power declarations)
- `engine/fefw-recomp/runtime/src/aether/aether_internal.h` (new internal probe declaration)
- `engine/fefw-recomp/runtime/src/aether/equilibrium.cpp` (new capability detection and policy)
- `engine/fefw-recomp/runtime/src/aether/aether.cpp` (new core, Oracle, telemetry, gauges, JSON)
- `engine/fefw-recomp/runtime/src/aether/benchmark.cpp` (new component benchmark lab)
- `engine/fefw-recomp/runtime/src/platform/posix/platform_posix.cpp` (POSIX memory and power backend)
- `engine/fefw-recomp/runtime/src/platform/win32/platform_win32.cpp` (Win32 memory and power backend)

Engine hooks:

- `engine/fefw-recomp/runtime/src/core/runtime.cpp`
- `engine/fefw-recomp/runtime/src/core/dispatch.cpp`
- `engine/fefw-recomp/runtime/src/gfx/vk_device.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_present.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_prewarm.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_gpl.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_texprep.cpp`

Tests:

- `engine/fefw-recomp/runtime/tests/test_aether.cpp` (new group `aether`)
- `engine/fefw-recomp/runtime/tests/test_aether_bench.cpp` (new group `aether_bench`)

Documentation:

- `engine/fefw-recomp/docs/AETHER.md`
- `engine/fefw-recomp/docs/AETHER_ARCHITECTURE.md`
- `engine/fefw-recomp/docs/AETHER_PERFORMANCE.md`
- `engine/fefw-recomp/docs/AETHER_COMPATIBILITY.md`
- `engine/fefw-recomp/docs/AETHER_DEVELOPMENT.md`
- `AETHER_ENGINE_INTEGRATION_REPORT.md` (this report)

No existing AETHER files existed before this work. The unrelated untracked file
`EmblemWeave_AppImage_Catalog_PR13993_Resolution_Report.txt` was left untouched. Previous issue 177 commits were
left intact.

## 8. Windows build and test results

Status: **not compiled and not tested**. This workspace runs Linux and has no Windows compiler or Windows host.
The shared C++ core is platform-neutral and the Win32 backend additions use standard Windows APIs
(`GlobalMemoryStatusEx`, `GetSystemPowerStatus`), but they have not been compiled or executed here. Windows
compatibility is therefore unverified and requires a native Windows build, `nxrt_tests aether`, `aether_bench`,
`runtime_e2e`, `svc_fs`, `nxrt_platform_selftest`, and `fefw` startup testing on Windows.

## 9. Linux build and test results

Host: Linux x86_64, 16 logical CPUs, 8 physical cores, about 31.3 GiB system RAM detected. Vulkan device found:
AMD Radeon RX 7900 XT through RADV NAVI31, discrete, 21,458,059,264-byte device-local heap.

Compilation validation:

- `ninja -C target/engine-build/nxrt-tests nxrt_tests -j2`: succeeded, Release build.
- `ninja -C target/engine-build/game fefw -j2`: succeeded, full native `fefw` executable linked.

Unit and integration test validation:

- `nxrt_tests aether`: 10 passed, 0 failed, 0 skipped.
- `nxrt_tests aether_bench`: 1 passed, 0 failed, 0 skipped, benchmark JSON written.
- `nxrt_tests runtime_e2e`: 1 passed, 0 failed, 0 skipped.
- `nxrt_tests svc_fs`: 19 passed, 0 failed, 0 skipped.
- `nxrt_platform_selftest`: 0 failures.

Test groups `aether` and `aether_bench` were registered by the existing CMake test discovery after a configure
refresh; no manual test target edit was required.

Real-scene benchmark runs: the same `fefw` executable booted the legal dump, loaded the fixed save, and
completed all captures described in sections 10 and 12.

## 10. Actual runtime validation

Runtime startup validation was performed first with the built Linux `fefw` executable. Real gameplay validation
followed with a legal dump and a fixed save.

- `fefw --list-gpus` exited 0 and printed:
  `GPU 0  AMD Radeon RX 7900 XT (RADV NAVI31)  discrete  21458059264`.
- `NXRT_LOG_LEVEL=info fefw --romfs target/tmp/aether_empty_romfs --max-seconds 2` initialised the runtime and
  logged:
  - `aether: AETHER active: tier Enthusiast, 16 logical / 8 physical CPUs, 31.3 GiB RAM, GPU pending; policy 2
    background workers, queue 5000, texture prep 1024 MiB, memory budget 21.9 GiB`
  - after Vulkan device setup: `aether: AETHER Equilibrium: GPU AMD Radeon RX 7900 XT (RADV NAVI31)
    (dedicated memory), tier Enthusiast, 2 background workers, memory budget 21.9 GiB`
  - startup then stopped with exit code 1 at the expected error `boot: module file game/dump/exefs/rtld not
    found` because that probe used an empty RomFS folder.
- Real gameplay with a legal dump:
  - Dump: `/mnt/WD/FEFW` (`exefs`, `romfs`, `dlc`). Fixed save copy from `target/perf/base/run/save`, slot
    `Chapter_Ism_0_2` (Prologue: Descent, Chapter 2 "The Ruined Land").
  - Route: title screen, Continue, confirm fixed save, Chapter 2 load, idle standing, clean window close.
    Native Linux disables scripted test tooling (`runtime/src/core/tt_posix.cpp`), so the route was driven by
    a virtual Xbox 360 pad and keyboard through `/dev/uinput`, not by a `.nxs` script.
  - Confirmation: probe screenshots show the Chapter 2 scene with 387 to 394 draws and 60 fps. Benchmark logs
    show 387 draws/frame, GPU about 5.2 to 5.3 ms/frame, and 60 fps. `NXRT_NVN_RT_CHECK=0` was set for timing
    runs, so these are performance captures, not a frame-by-frame correctness comparison.
  - Captures: one warm-up plus seven measured 60 s captures (`off1`, `on1`, `off2`, `on2`, `off3`, `on3`,
    `off4`). All runs exited 0, each log had exactly one start marker (`play: fps counter off (l3_r3)`) and
    one end marker (`play: ending the process (pass): window closed`), and all save file SHA-256 hashes were
    unchanged.
  - AETHER state: disabled runs logged `[aether] enabled = false (env)` and `AETHER disabled`; enabled runs
    logged `[aether] enabled = true (env)`, `AETHER active`, and `AETHER Equilibrium` for the AMD GPU. Enabled
    runs logged an Oracle 2 ms delay during loading and a rollback before the measured interval.
  - Reports: `tools/perf/scene_bench.py report` generated `benchmark.json` and `benchmark.md` for every run
    under the ignored `target/perf/aether_scene/runs/` tree.

Validation levels not performed: Windows runtime, integrated GPU, handheld, low-memory hardware, cold-cache
gameplay, active combat or traversal scenes, and frame-by-frame render comparisons.

## 11. Benchmark methodology

Component benchmark command:

```bash
NXRT_AETHER_BENCH_JSON="$PWD/target/tmp/aether_bench_report.json" \
  target/engine-build/nxrt-tests/nxrt_tests aether_bench
```

Scope statement recorded in the JSON report: `synthetic component microbenchmark; not gameplay FPS`. The
benchmark source is built into `nxrt_tests` only; the production `fefw` executable does not link it.

- Build and host: Release, Linux, 16 logical CPUs, 8 physical cores, 33,565,380,608 bytes RAM.
- The benchmark process has no Vulkan device, so its hardware `vram_bytes` is 0 and no GPU is registered.
- Cache traces: 50,000 untimed warm-up requests, then 1,000,000 measured requests. The timed segment covers
  exactly those measured requests. Each request is an indirect function lookup whose returned function pointer
  is checked for exact equality during the timed segment.
- Per-lookup timing includes the modeled backing-table lookup and cache insert on every miss, so the reported
  nanoseconds per lookup is the full amortized cost of that layout, not a hit-only latency.
- Conflict trace: 768 unique targets, three targets per direct-mapped set.
- Spread trace: 350 hot targets chosen from 1,500 pseudo-random addresses.
- Layouts compared: direct-mapped 1,024 entries (legacy), 2-way 512 sets, 4-way 256 sets (AETHER).
- Backing model shared by all layouts: 524,288 slots (8 MiB), atomic acquire loads, and the engine hash from
  `dispatch.cpp`. This is smaller and hotter than the real game table of about 138,000 functions, so miss cost is
  a lower bound.
- Oracle trace: 3,600 synthetic frames at a 60 fps target, 1,200 calm frames, 1,200 late frames at 25 ms, and
  1,200 recovered frames. Timed region is `observe_frame()` including periodic evaluation.
- Timing is host steady clock; results vary with host load and are not a gameplay measurement.

Real-scene benchmark method:

- Dump, save, and settings: legal dump `/mnt/WD/FEFW`, fixed save `Chapter_Ism_0_2`, 1280x720 window, vsync
  on, 60 fps cap, identical `fefw.ini` and `controls.ini`, FPS overlay off during measurement.
- Route: virtual Xbox 360 pad through `/dev/uinput` (title, Continue, confirm save, idle Chapter 2 for 60 s,
  Alt+F4). Linux has no scripted test tooling (`tt_posix.cpp`), so no `.nxs` route runs. Markers are the
  runtime log lines `play: fps counter off (l3_r3)` and
  `play: ending the process (pass): window closed`.
- Instrumentation: same instrumentation variables as `scene_bench.py capture` (log level info, window boot, NVN
  replay stats every 60 frames, frame CSV, renderer profiling CSV, GPU stats every 60 frames, render prep off,
  rt_check off, lean/out-prog A/B off, test output dir, frame source tick, wall timeout, and determinism key
  set; `NXRT_TEST_SCRIPT` unset), plus per-run save dir, pipeline cache path, and `NXRT_AETHER_ENABLED=0` or 1.
- Caches: one AETHER-disabled warm-up capture produced a shared 11,344,720-byte pipeline cache with 1,042
  keys; every measured run copied that cache and shared the warm shader and BC7 caches. All primary runs
  created 0 graphics pipelines and had 0 prewarm waits.
- Order and repetition: warmup, off1, on1, off2, on2, off3, on3, off4. `off1` created one pipeline during the
  measured window and was replaced by `off4`; primary comparison is `on1`, `on2`, `on3` against `off2`, `off3`,
  `off4` (three runs per side).
- Analysis: `python3 -I tools/perf/scene_bench.py report --run-dir <dir> --log-name benchmark.log
  --start-marker "fps counter off (l3_r3)" --end-marker "ending the process (pass): window closed" --tag <tag>`.
  Marker span is about 60.03 to 60.05 s; frame CSV flushes every 256 presents, so flushed frame rows cover
  58.93 to 59.95 s.
- Scope caution: `NXRT_AETHER_ENABLED` toggles AETHER telemetry, Oracle throttling, and policy defaults, but
  the 4-way GuestCore dispatch cache remains compiled in both modes. This method compares enabled against
  disabled AETHER runtime hooks, not the legacy direct-mapped cache; a separate comparison in section 12
  varies the cache layout directly.
- GuestCore layout comparison method: same host, save, settings, route, markers, instrumentation, and warm
  pipeline cache, with `NXRT_AETHER_ENABLED=1` in both binaries. The current binary uses
  `BasicGuestFnCache<4, 256>`; the legacy binary uses `BasicGuestFnCache<1, 1024>` and was relinked with only
  `dispatch.cpp` recompiled against a copied header. One shared warm-up preceded seven interleaved measured
  runs per side.

## 12. Before-and-after performance measurements

### Guest dispatch cache: conflict trace

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Before: direct-mapped 1,024 | 333,776 | 666,224 | 0.333776 | 6.0690 |
| After: 4-way AETHER | 1,000,000 | 0 | 1.000000 | 2.4990 |

### Guest dispatch cache: spread trace

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Before: direct-mapped 1,024 | 854,301 | 145,699 | 0.854301 | 2.9743 |
| After: 4-way AETHER | 994,329 | 5,671 | 0.994329 | 2.5479 |

Measured benefit: the AETHER cache raises hit rates from 33.4 percent to 100 percent on the conflict trace and
from 85.4 percent to 99.4 percent on the spread trace. Its full cost per lookup, including modeled backing
lookups on misses, falls from 6.0690 ns to 2.4990 ns on the conflict trace and from 2.9743 ns to 2.5479 ns on
the spread trace. The lookup path was optimized from a branch scan to separate tag and function arrays with a
way index that compiles to conditional moves in the measured Linux Release build and one function load. On both
synthetic traces the hit-rate gain now beats the lookup latency cost. The modeled backing table is smaller and hotter than the real game table, so real misses
may cost more and change the balance. The enabled/disabled gameplay A/B keeps the compiled 4-way cache in both
modes; the separate real-scene GuestCore comparison later in this section varies the cache layout directly and
found no measurable gameplay difference in the idle Chapter 2 scene.

### Oracle controller: synthetic transition trace

| Metric | Result |
| --- | ---: |
| Frames observed | 3,600 |
| Decisions | 2 |
| Rollbacks | 1 |
| Average cost per frame sample | 35.6889 ns |

Policy comparison before and after on this host:

- Legacy background fallback was `clamp(hw / 8, 1, 2)` workers, queue 5,000, texture preparation 1,024 MiB.
- AETHER keeps 2 workers, queue 5,000, and 1,024 MiB on Enthusiast and Balanced desktop systems, matching the
  startup probe on this host.
- AETHER reduces to 1 worker, queue 2,500 to 4,000, and 512 to 768 MiB on handheld, integrated, and constrained
  systems. Those changes were verified by unit tests, not by hardware measurements.

### Real-scene A/B: AETHER enabled and disabled

Host: Linux x86_64, 16 logical CPUs, 8 physical cores, 31.3 GiB RAM, AMD Radeon RX 7900 XT (RADV NAVI31,
discrete), KDE Wayland, Release build. Scene: fixed Chapter 2 "The Ruined Land" save, idle 60 s, 1280x720,
vsync on, 60 fps cap. Values are medians with the run range in parentheses for three runs per side.

| Metric | AETHER disabled (3 runs) | AETHER enabled (3 runs) |
| --- | ---: | ---: |
| Mean FPS | 60.000 (59.730 to 60.000) | 60.000 (60.000 to 60.000) |
| 1% low FPS | 59.907 (41.159 to 59.967) | 59.905 (59.858 to 59.957) |
| 0.1% low FPS | 59.861 (12.441 to 59.884) | 59.804 (59.726 to 59.881) |
| Frame time p50 / p99 / p99.9 / max (ms) | 16.667 / 16.671 / 16.693 / 16.740 | 16.667 / 16.673 / 16.712 / 16.732 |
| Render CPU (ms/frame) | 2.254 (2.254 to 2.259) | 2.257 (2.256 to 2.259) |
| Renderer replay (ms/frame) | 0.084 (0.084 to 0.097) | 0.083 (0.082 to 0.090) |
| GPU average / p99 / max (ms/frame) | 5.245 / 5.280 / 5.390 | 5.265 / 5.330 / 5.460 |
| Draws per frame | 387 | 387 |
| Pipeline cache | 11,344,720 bytes, 1,042 keys, 0 created, 13 misses median | same |

Run order: warmup, off1, on1, off2, on2, off3, on3, off4. `off1` created one graphics pipeline during its
measured window (43 cache misses) and was replaced by `off4` so all compared runs used the same fully warm
cache. The primary comparison is `on1`, `on2`, `on3` against `off2`, `off3`, `off4`; per-run reports are under
the ignored `target/perf/aether_scene/runs/` tree.

Findings:

- Both modes held the 60 fps cap. Mean FPS was 60.000 in five of six primary runs; `off3` averaged 59.730
  because of a stall. Median p50 frame time was 16.667 ms in both modes.
- Median differences are small compared with run ranges: p99 0.002 ms, p99.9 0.019 ms, render CPU +0.003 ms
  (+0.1%), renderer replay -0.001 ms, GPU average +0.020 ms (+0.4%). The scene shows no measured speedup and
  no measured overhead from enabling AETHER. A 60 fps cap with about 11 to 14 ms of limiter wait limits
  sensitivity to small render-cost changes.
- Enabled runs logged Oracle 2 ms speculative work delay during loading (7.5 to 8.8 s) and rollback before the
  start marker (10.8 to 12.7 s). No Oracle delay event was logged after that rollback; the idle scene did not
  show pressure that re-engaged it. Explicit `fefw.ini` worker settings (`prewarm_threads = 2`,
  `shader_preload_threads = 2`, `gpl_threads = 2`) and matching fallback/policy values kept worker counts
  equal.
- One AETHER-disabled run, `off3`, had an unexplained 185.6 ms frame interval across log time 40.87 to
  41.06 s with 183.8 ms in one present call, smaller present-call stalls near 40.4 to 40.8 s and 73.5 s, and a
  25.5 ms frame interval near 73.6 s. The game clock line at 45.50 s reported 0.986x real time. No warning or
  error was logged during the window. No enabled run and no other primary disabled run showed it. Three runs
  per side cannot assign the cause or link it to AETHER.
- `NXRT_AETHER_ENABLED=0` disables AETHER telemetry, Oracle throttling, and policy helpers, but the compiled
  4-way GuestCore dispatch cache remains active in both modes. This A/B does not measure GuestCore against
  the legacy direct-mapped cache; the separate comparison below does.

### Real-scene comparison: GuestCore 4-way against legacy direct-mapped

Host, fixed save, settings, route, markers, instrumentation, and warm pipeline-cache setup are identical to
the AETHER enabled/disabled A/B above. Both binaries set `NXRT_AETHER_ENABLED=1` and come from the same worktree
on commit `ebc07b0bc1`, sharing identical objects except `dispatch.cpp.o`. The current binary uses 4-way
256-set `BasicGuestFnCache<4, 256>` (1,024 entries per thread, SHA-256
`068c449bff6d7b37b844973d4b8023591774aef1759056abd5bf87a1d5b6dade`); the legacy binary uses direct-mapped
1,024-entry `BasicGuestFnCache<1, 1024>` (SHA-256
`0054d7ca3909ef89a9e369eeb03ae0afcf8952eeb83600337a4630f136b7f7fb`). The legacy binary was produced without
tracked source edits: only the `GuestFnCache` alias changed in a copied `aether_guest_cache.h`, only
`dispatch.cpp` was recompiled, that object replaced `dispatch.cpp.o` in a copy of `libnxrt.a`, and the
existing link command relinked the executable. Disassembly confirmed four tag comparisons in `dispatch_call`
for the current build and one masked compare for the legacy build.

One shared warm-up was followed by 14 valid measured runs, seven per side, interleaved. Every run exited 0 with
one start marker and one end marker, unchanged save hashes, AETHER active on Enthusiast, and 387 draws per
frame. Every run loaded the same 11,344,720-byte, 1,042-key pipeline cache from file with 0 new keys, 0
created pipelines, 0 prewarm waits, and 13 or 36 cache misses on both sides.

Values are medians for seven runs per side. Combined rows show medians only; run ranges for every metric are
in `engine/fefw-recomp/docs/AETHER_PERFORMANCE.md`.

| Metric | Legacy direct-mapped (7 runs) | GuestCore 4-way (7 runs) |
| --- | ---: | ---: |
| Mean FPS | 60.000 (60.000 to 60.000) | 60.000 (60.000 to 60.000) |
| 1% low FPS | 59.783 (59.620 to 59.857) | 59.787 (59.567 to 59.895) |
| 0.1% low FPS | 58.505 (57.284 to 59.279) | 58.565 (57.010 to 59.534) |
| Frame time p50 / p95 / p99 (ms) | 16.667 / 16.670 / 16.673 | 16.667 / 16.670 / 16.673 |
| Frame time p99.9 / max (ms) | 16.720 / 17.676 | 16.711 / 17.512 |
| Limiter wait mean (ms) | 14.666 (14.619 to 14.715) | 14.660 (14.617 to 14.713) |
| Render CPU (ms/frame) | 2.255 (2.252 to 2.262) | 2.255 (2.250 to 2.271) |
| Renderer replay (ms/frame) | 0.111 (0.103 to 0.118) | 0.112 (0.101 to 0.122) |
| nvn.rstats replay (ms/frame) | 1.165 (1.140 to 1.190) | 1.160 (1.150 to 1.210) |
| GPU average / p99 / max (ms/frame) | 5.263 / 5.340 / 5.460 | 5.252 / 5.320 / 5.460 |
| VRAM peak (MB) | 3061.928 (3061.928 to 3061.928) | 3061.928 (3061.928 to 3330.363) |
| Pipeline cache misses | 36 (13 to 36) | 36 (13 to 36) |
| Draws per frame | 387 | 387 |

Whole-process CPU time captured with `getrusage(RUSAGE_CHILDREN)` for the last three pairs: legacy median
70.501 s (70.349 to 71.454), GuestCore median 70.683 s (70.375 to 71.297), paired GuestCore minus legacy
differences +0.334, -1.079, and +0.796 s. These values cover the full 90.17 to 90.37 s process lifetime and are
noise dominated.

Findings:

- Both builds held the 60 fps cap. Mean FPS was 60.000 in all 14 runs, median p50/p95/p99 frame times were
  identical to 0.001 ms, and p99.9 and max ranges overlap. Median renderer CPU was 2.255 ms/frame in both,
  renderer replay 0.111 against 0.112 ms, nvn.rstats replay 1.165 against 1.160 ms, and GPU average 5.263
  against 5.252 ms. No measurable frame-time benefit or regression from GuestCore appeared in this scene.
- The limiter wait of about 14.66 ms in a 16.67 ms frame and the idle workload limit sensitivity. Paired
  process CPU differences had mixed signs (+0.334, -1.079, +0.796 s); three pairs including startup and
  loading show no stable total CPU effect.
- This is the direct real-scene cache-layout comparison: the 4-way cache shows no measurable gameplay gain
  over the legacy direct-mapped cache in the idle Chapter 2 scene. Runtime GuestCore hit/miss counters are
  not logged, so actual scene hit rate and effects in active gameplay, loading, cold caches, and other
  hardware remain unmeasured.

Remaining unmeasured gameplay metrics: active combat and traversal scenes, cold-cache loading, shader
compilation duration, GuestCore cache effect in those workloads and runtime cache hit/miss counts, Oracle
throttle effect under active shader work, frame-by-frame render correctness, Windows, integrated GPU,
handheld, low-memory, and other GPU hardware.

## 13. Known limitations and regressions

- Real gameplay measurement covers one Linux host, one fixed save, one idle Chapter 2 scene, warm caches, and
  a 60 fps cap. The AETHER enabled/disabled A/B used three runs per side and the GuestCore cache-layout
  comparison used seven runs per side; both show no measurable frame-time difference. They do not cover
  active combat, traversal, loading, cold caches, Windows, handheld, integrated GPU, low-memory systems, or
  other GPUs.
- The Linux route uses `/dev/uinput` virtual input and runtime log markers because POSIX scripted test tooling
  is disabled. It does not use a `.nxs` route or `scene_bench.py capture`. The marker pair is an FPS overlay
  toggle and window close, not game-defined route events.
- The capture drivers and run artifacts live under ignored `target/perf/aether_scene/` and
  `target/perf/guestcore/` and are not tracked by git. `scene_bench.py report` writes no `capture_meta`, so
  benchmark JSON has no command, exit code, or executable/config hashes; logs and marker lines remain in each
  run directory.
- In the enabled/disabled A/B both modes contain the compiled 4-way GuestCore cache. The separate real-scene
  comparison varies the cache layout directly and found no measurable difference in the idle scene, but it
  does not cover active gameplay, cold caches, loading, or other hardware, and runtime GuestCore hit/miss
  counters are not logged.
- One AETHER-disabled run had a 185.6 ms frame stall with 183.8 ms in one present call. No warning or error was
  logged and the cause was not identified. Three runs per side cannot separate a rare stall from noise.
- Enabled runs logged Oracle 2 ms throttling only during loading; no Oracle delay event was logged after the
  rollback in the idle measured window, so the throttle effect on active shader compilation remains unmeasured.
- Alt+F4 exits through `exit_process` with `_Exit(0)`, so the runtime shutdown summary with `aether::summary()`
  counters is not present in the benchmark logs; startup, Equilibrium, and Oracle event lines are present.
- Frame CSV flushes every 256 presents; flushed frame rows cover 58.93 to 59.95 s of the 60.03 to 60.05 s
  marker span.
- Windows build and runtime testing were not possible here; Win32 backend changes are uncompiled and untested.
- Integrated GPU, unified-memory, handheld, low-RAM, and low-core hardware paths are covered by policy unit tests
  only, not hardware runs.
- Memory budgets are advisory policy values. VMA and texture pools still make allocation decisions; AETHER does
  not enforce hard RAM or VRAM caps.
- The AETHER cache improves hit rate and full cost per lookup on both synthetic traces, but those traces use a
  small hot modeled backing table. The fixed-save real-scene comparison found no measurable gameplay
  difference in the idle Chapter 2 scene; real miss cost, call-site conflict rates, and net effect in active
  gameplay remain unmeasured. The 2-way layout has lower hit rate than 4-way and its full cost was close to
  direct on the conflict trace and between direct and 4-way on the spread trace in the saved run; the 4-way
  layout is the production choice.
- Oracle throttling can delay speculative shader work by up to 2 ms under sustained pressure. Jobs that draws wait
  for bypass the delay, and explicit `compile_pace_ms = 0` disables pacing, but cold speculative pipeline prep
  could take longer while pressure lasts.
- AETHER computes live memory pressure from `gfx::video_live_percent()` and `/proc/meminfo` equivalents; on
  systems where these are missing or unreliable, pressure detection depends on frame timing only.
- No thermal sensor access is implemented. Battery fields are reported for diagnostics and future policy.
- Scene visibility and draw batching remain unimplemented by design because the replay layer lacks the required
  data guarantees.
- No functional test regression was observed in the Linux checks listed above. That is not a substitute for
  broader gameplay and Windows validation.

## 14. Remaining roadmap and recommended priorities

1. Extend real-scene benchmarks beyond the Linux fixed-save idle Chapter 2 comparisons in section 12 (AETHER
   enabled/disabled and GuestCore 4-way against legacy direct-mapped): Windows, active combat and traversal
   scenes, cold caches, loading, and Oracle throttle behavior under active shader work.
2. Build and test the native Windows executable and `nxrt_tests`, including Win32 memory and power queries.
3. Validate integrated graphics, handheld devices, low-memory systems, and additional Vulkan drivers.
4. Extend Vault by connecting memory budgets and pressure signals to VMA pool sizing and texture residency where
   safe, with allocation tests.
5. Extend Stream and TextureCore with pressure-aware preparation priority and residency demotion once loading
   data is observable.
6. Extend GPU Intelligence and Vision only after per-pass GPU measurement supports a change, preserving existing
   TAAU, FSR, NIS, and MAKO controls.
7. Improve Pulse diagnostics for missed deadlines and presentation queue behavior without changing frame
   generation accounting.
8. Investigate DrawStream only with replay evidence of redundant state, descriptor, or submission work.
9. Implement Horizon only after the replay layer exposes trustworthy scene visibility information.
10. Revisit cache layout latency and real call-site conflict data from gameplay before tuning associative layout
    or replacement further. The fixed-save comparison against the legacy direct-mapped build found no
    measurable gameplay difference under the 60 fps cap; collect runtime hit/miss data from active scenes
    before further layout changes.

## 15. Commit hashes

All commits were created locally on `main` with author and committer
`XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`. No AI attribution or co-author trailers were
added. No push, merge, pull request, or GitHub issue modification was performed.

| Commit | Subject |
| --- | --- |
| `e03bf756c9ad7ffecad38cf5954a32652938e1e8` | perf(aether): add core runtime, equilibrium, oracle and guest cache |
| `e6ba7856a1adc84fd70d2e800905e1e96a8fd228` | perf(aether): wire runtime, dispatch and NVN graphics hooks |
| `0795c53ee6b8ecc7d0a1c75f789a0ac288d68951` | docs(aether): document architecture, performance, compatibility and development |
| `1f1ab26c` | docs(aether): add engine integration report |

This report was committed after the three implementation and documentation commits above. A follow-up review fix
commit corrects the capped-FPS Oracle target, unavailable VRAM handling, shutdown throttle state, unified-memory
zero-heap handling, log suppression, benchmark build separation, and documentation paths. Earlier issue 177
commits (`762b4fda`, `d085161a`, `917c2ea3`, `ba634bda`) remain intact and were not modified.
