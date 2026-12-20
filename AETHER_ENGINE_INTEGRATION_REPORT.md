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
  thread (16 KiB entry storage plus 256-byte replacement cursor), set-associative, FIFO-like round-robin
  replacement per set, in-place refresh, zero-address rejection, and clear on epoch change.
- **Benchmark Lab** (`benchmark.cpp`): deterministic conflict and spread cache traces, modeled engine-style
  backing hash, and Oracle transition/overhead trace. JSON report output is available through
  `NXRT_AETHER_BENCH_JSON`.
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
  rate from 85.3 percent to 99.4 percent. It does not claim gameplay FPS.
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

## 10. Actual runtime validation

Runtime startup validation was performed with the built Linux `fefw` executable. It is not gameplay.

- `fefw --list-gpus` exited 0 and printed:
  `GPU 0  AMD Radeon RX 7900 XT (RADV NAVI31)  discrete  21458059264`.
- `NXRT_LOG_LEVEL=info fefw --romfs target/tmp/aether_empty_romfs --max-seconds 2` initialised the runtime and
  logged:
  - `aether: AETHER active: tier Enthusiast, 16 logical / 8 physical CPUs, 31.3 GiB RAM, GPU pending; policy 2
    background workers, queue 5000, texture prep 1024 MiB, memory budget 21.9 GiB`
  - after Vulkan device setup: `aether: AETHER Equilibrium: GPU AMD Radeon RX 7900 XT (RADV NAVI31)
    (dedicated memory), tier Enthusiast, 2 background workers, memory budget 21.9 GiB`
  - startup then stopped with exit code 1 at the expected error `boot: module file game/dump/exefs/rtld not
    found`.
- No game code, simulation, shader replay, rendering frame, or interactive gameplay ran because the workspace
  has no game dump (`game/dump/exefs`, `game/dump/main`, `game/dump/romfs`) and no route save.

Validation levels not performed: actual interactive gameplay, in-game rendering correctness, scene benchmark
capture, Windows runtime startup, integrated GPU startup, handheld startup, and hardware other than the single
Linux RADV host.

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
- Cache traces: 50,000 warm-up requests, then 200,000 measured requests. Each request is an indirect function
  lookup whose returned function pointer is checked for exact equality.
- Conflict trace: 768 unique targets, three targets per direct-mapped set.
- Spread trace: 350 hot targets chosen from 1,500 pseudo-random addresses.
- Layouts compared: direct-mapped 1,024 entries (legacy), 2-way 512 sets, 4-way 256 sets (AETHER).
- Backing model shared by all layouts: 524,288 slots (8 MiB), atomic acquire loads, and the engine hash from
  `dispatch.cpp`. This is smaller and hotter than the real game table of about 138,000 functions, so miss cost is
  a lower bound.
- Oracle trace: 3,600 synthetic frames at a 60 fps target, 1,200 calm frames, 1,200 late frames at 25 ms, and
  1,200 recovered frames. Timed region is `observe_frame()` including periodic evaluation.
- Timing is host steady clock; results vary with host load and are not a gameplay measurement.

Real gameplay methodology (not run here): the existing `tools/perf/scene_bench.py` workflow in
`docs/SCENE_BENCHMARK.md` uses a legal dump, fixed save, fixed scripted route, identical warm pipeline and shader
caches, and captures frame intervals, p50/p95/p99/p99.9/max, 1 percent and 0.1 percent lows, render CPU, GPU
milliseconds, draws, VRAM, and pipeline cache activity. The planned A/B comparison is `[aether] enabled=false`
against `[aether] enabled=true` with repeated runs and variance checks. No frame generation is counted.

## 12. Before-and-after performance measurements

### Guest dispatch cache: conflict trace

| Layout | Cache hits | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: |
| Before: direct-mapped 1,024 | 66,756 | 0.333780 | 6.8131 |
| After: 4-way AETHER | 200,000 | 1.000000 | 8.5096 |

### Guest dispatch cache: spread trace

| Layout | Cache hits | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: |
| Before: direct-mapped 1,024 | 170,669 | 0.853345 | 3.3947 |
| After: 4-way AETHER | 198,880 | 0.994400 | 7.8872 |

Measured benefit: the AETHER cache removes modeled backing-table lookups on colliding and spread hot targets,
raising hit rates to 100 percent and 99.4 percent. Measured tradeoff: the synthetic per-hit scan is slower in
nanoseconds than a single direct compare, so the synthetic ns per lookup is not uniformly better. Real game
speedup cannot be claimed without gameplay measurement against the real function table and real call mix.

### Oracle controller: synthetic transition trace

| Metric | Result |
| --- | ---: |
| Frames observed | 3,600 |
| Decisions | 2 |
| Rollbacks | 1 |
| Average cost per frame sample | 34.7333 ns |

Policy comparison before and after on this host:

- Legacy background fallback was `clamp(hw / 8, 1, 2)` workers, queue 5,000, texture preparation 1,024 MiB.
- AETHER keeps 2 workers, queue 5,000, and 1,024 MiB on Enthusiast and Balanced desktop systems, matching the
  startup probe on this host.
- AETHER reduces to 1 worker, queue 2,500 to 4,000, and 512 to 768 MiB on handheld, integrated, and constrained
  systems. Those changes were verified by unit tests, not by hardware measurements.

Real gameplay before-and-after measurements: **not measured**. Average FPS, 1 percent low, 0.1 percent low,
frame-time distributions, gameplay CPU/GPU execution time, shader compilation duration, RAM and VRAM consumption,
asset loading duration, memory allocation activity, synchronization stalls, and real dispatch cache effect are
unavailable because no legal dump, route save, or interactive session exists in this workspace.

## 13. Known limitations and regressions

- No gameplay validation, rendering comparison, or gameplay performance measurement was possible here.
- Windows build and runtime testing were not possible here; Win32 backend changes are uncompiled and untested.
- Integrated GPU, unified-memory, handheld, low-RAM, and low-core hardware paths are covered by policy unit tests
  only, not hardware runs.
- Memory budgets are advisory policy values. VMA and texture pools still make allocation decisions; AETHER does
  not enforce hard RAM or VRAM caps.
- AETHER cache hit rate improves on synthetic conflict traces, but per-hit scan cost is higher than the direct
  cache in the synthetic microbenchmark; net gameplay effect is unmeasured.
- Oracle throttling can delay speculative shader work by up to 2 ms under sustained pressure. Jobs that draws wait
  for bypass the delay, and explicit `compile_pace_ms = 0` disables pacing, but cold speculative pipeline prep
  could take longer while pressure lasts.
- AETHER computes live memory pressure from `gfx::video_live_percent()` and `/proc/meminfo` equivalents; on
  systems where these are missing or unreliable, pressure detection depends on frame timing only.
- No thermal sensor access is implemented. Battery fields are reported for diagnostics and future policy.
- Scene visibility and draw batching remain unimplemented by design because the replay layer lacks the required
  data guarantees.
- No functional test regression was observed in the Linux checks listed above. That is not a substitute for
  gameplay and Windows validation.

## 14. Remaining roadmap and recommended priorities

1. Run real-scene benchmarks on Linux and Windows with a legal dump and save, comparing `[aether] enabled=false`
   and `true` across repeated runs. Measure actual dispatch cache effect and background throttle effect.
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
    or replacement further.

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
