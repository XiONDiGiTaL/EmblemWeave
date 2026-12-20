# AETHER performance

## Measurement status

Three measurement levels exist and must not be confused:

1. **Synthetic component benchmarks**: implemented and run in this repository. They measure the AETHER guest
   cache layouts, modeled backing hash lookups, and Oracle controller overhead on deterministic traces.
2. **Real-scene A/B benchmarks**: run on one Linux host with a legal dump and one fixed save, using the
   `tools/perf/scene_bench.py` report analyzer with the same instrumentation as `capture`. The first compares
   `NXRT_AETHER_ENABLED=0` against `NXRT_AETHER_ENABLED=1` for one idle Chapter 2 scene. The second compares
   the production 4-way GuestCore cache against a legacy direct-mapped 1,024-entry build with AETHER enabled
   in both. Both show no measurable frame-time difference in that scene. Results are in "Real-scene A/B
   benchmark" and "Real-scene GuestCore cache comparison" below.
3. **Broader gameplay performance**: NOT measured beyond those idle fixed-save comparisons. Active combat,
   traversal, other scenes, loading, cold caches, Windows, handheld, integrated GPU, and low-memory systems
   are unmeasured. No general gameplay FPS claim is made.

## AETHER Benchmark Lab

Run from the engine directory (`engine/fefw-recomp`) after building `nxrt_tests`:

```bash
NXRT_AETHER_BENCH_JSON=../../target/tmp/aether_bench_report.json \
  ../../target/engine-build/nxrt-tests/nxrt_tests aether_bench
```

The test validates every result for exact returned function pointers, prints the JSON report, and optionally
writes it to the path in `NXRT_AETHER_BENCH_JSON`. The benchmark source is built only into `nxrt_tests`; the
production `fefw` executable does not link it. The report records:

- hardware probe values used by the benchmark process,
- per-layout lookup count, cache hits, misses, hit rate, nanoseconds per lookup, and correctness,
- Oracle synthetic frame count, nanoseconds per frame, decisions, and rollbacks,
- computed policy defaults.

Method notes:

- Build used: Release (`-O3 -DNDEBUG`), Linux, 16 logical CPUs, 8 physical cores, 33,565,380,608 bytes system
  RAM detected (about 31.3 GiB).
- The benchmark process does not create a Vulkan device, so its hardware `vram_bytes` is 0 and no GPU is
  registered. The full `fefw` startup probe later detected an AMD Radeon RX 7900 XT through RADV NAVI31.
- Both cache traces use 50,000 untimed warm-up requests followed by 1,000,000 measured requests. The timed
  segment contains exactly the measured requests: every request is counted, and every returned function pointer
  is checked against the expected target inside that timed segment.
- `ns_per_lookup` is the full amortized cost of each request. A miss includes the modeled backing-table lookup
  and the cache insert, so the hit-rate gain and the lookup latency cost are measured in the same pass. The
  report also records hits and misses so the tradeoff stays visible.
- All three layouts use the same modeled backing table: 524,288 slots (8 MiB), atomic acquire loads, and the
  engine hash function from `dispatch.cpp`. The table is smaller and hotter than the game process's table with
  138,000 registered functions, so this is a lower bound on miss cost, not an upper bound.
- Conflict trace: 768 targets, three targets forced into each direct-mapped set.
- Spread trace: 350 hot targets selected from 1,500 pseudo-random addresses.
- The 4-way lookup uses separate tag and function arrays in each 64-byte set, computes the matching way index,
  then loads one function pointer. In the measured Linux Release build this compiles to conditional moves
  without per-way scan branches; other compilers or Windows builds may choose a different branch layout.
- Oracle trace: 3,600 frames at 60 fps target, 1,200 calm frames, 1,200 late frames at 25 ms, 1,200 recovered
  frames. The measured time covers `observe_frame()` including periodic evaluation.

## Measured component results

Run date: 2026-12-20. Command above; JSON path is repository-root relative `target/tmp/aether_bench_report.json`.
Values are from that saved report; timings vary with host load and are not a gameplay measurement.

### Guest dispatch cache: conflict trace

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 333,776 | 666,224 | 0.333776 | 6.0690 |
| 2-way, 512 sets | 666,992 | 333,008 | 0.666992 | 6.3265 |
| 4-way, 256 sets (AETHER) | 1,000,000 | 0 | 1.000000 | 2.4990 |

The 4-way layout removes all modeled backing-table lookups on this conflict trace after warm-up. Its hit rate is
three times the direct-mapped hit rate, and its full cost per lookup is about 2.4 times lower (2.4990 ns versus
6.0690 ns). The 2-way layout recovers two thirds of the hits but its extra lookup work and remaining misses keep
its full cost close to the direct cache on this trace.

### Guest dispatch cache: spread trace

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 854,301 | 145,699 | 0.854301 | 2.9743 |
| 2-way, 512 sets | 951,284 | 48,716 | 0.951284 | 2.8075 |
| 4-way, 256 sets (AETHER) | 994,329 | 5,671 | 0.994329 | 2.5479 |

AETHER raises the hit rate from 85.4 percent to 99.4 percent on the spread hot set, and its full cost per lookup
is about 14.3 percent lower than the direct cache (2.5479 ns versus 2.9743 ns). The 2-way layout has fewer misses
than the direct cache; its full cost was lower than direct on this run but higher than 4-way, and its margin
varies between runs. On both synthetic traces, the 4-way hit-rate gain beats its lookup latency cost under the
modeled backing table. The table is smaller and hotter than the real game function table, so real misses may
cost more and change the balance. The AETHER enabled/disabled A/B below does not toggle the compiled cache
layout; the separate "Real-scene GuestCore cache comparison" varies it directly and found no measurable
frame-time difference or stable whole-process CPU difference in the idle Chapter 2 scene.

Production keeps the 4-way layout only while a rerun with the same build and host keeps its full cost at or
below the direct cache on both synthetic traces. If a rerun reverses that result, re-optimize the lookup or
switch `GuestFnCache` to the cheaper layout instead of tuning from hit rate alone. Repeated runs on the test
host kept 4-way below direct on both traces (conflict 2.45 to 2.67 ns versus direct 5.97 to 6.63 ns; spread
2.42 to 2.64 ns versus direct 2.84 to 3.02 ns).

### Oracle controller overhead

| Metric | Value |
| --- | ---: |
| Frames observed | 3,600 |
| Decisions | 2 |
| Rollbacks | 1 |
| Average cost per `observe_frame()` | 35.6889 ns |

This is about 0.0000357 ms per frame on the test host, excluding lock contention from other threads. The
concurrent test with four writer threads and a reader thread completed 6,000 frames without deadlock or
oscillation. The cost is far below a frame interval, but it is still reported separately from game timing.

## AETHER BAR Intelligence measurements

Run date: 2026-12-20. BAR Intelligence has deterministic policy and telemetry unit tests and one real headless
startup probe; it does not yet have a gameplay A/B performance measurement.

- `nxrt_tests aether_bar`: 7 passed, 0 failed, 0 skipped. Tests cover capability normalization, ReBAR truthfulness,
  direct limit rules and the 64 MiB total active direct budget, texture/staging/readback/GPU-local/static-upload
  strategy selection, non-coherent and unified fallbacks, missing optional extensions, heap pressure,
  allocation/flush/invalidate/transfer counters, JSON/summary, Oracle pressure recovery, measured rollback, and
  shutdown fallback. These are correctness tests, not frame-rate benchmarks.
- Real-device `gfx_bar` test: 1 passed, 0 failed, 0 skipped, compiled and linked against the game build libraries
  with the test harness. It verified real VMA placement (`Upload` -> `direct-bar`, `UploadStatic` ->
  `host-system`, `Staging` -> `staging`, `Readback` -> `readback-host`), flush/invalidate counters, destroy
  release, and Oracle pressure suppression/recovery on the RX 7900 XT.
- Real headless probe on the Linux host with AMD Radeon RX 7900 XT (RADV NAVI31, Vulkan 1.4.363): device
  creation logged `BAR Intelligence: detected yes, CPU-visible VRAM capability yes (coherent yes, type 3),
  host-visible yes, host-coherent yes, memory budget yes, PCI bus info yes, unified memory no, direct limit
  16384 KiB; ReBAR configuration not claimed`. With debug logging, 8 of the 36 per-slot `nvn upload` buffers
  (64 MiB) were placed as `AETHER direct-bar` and the remaining 28 as `AETHER host-system`, confirming the
  active direct budget. The probe reached `device ready`, offscreen targets, and the NVN back end, then stopped
  at the expected missing `rtld` module with an empty temporary RomFS/ExeFS. It did not run a game frame or
  measure BAR throughput.
- No measured claim is made that direct BAR placement improves FPS, upload latency, or frame time. No comparison
  between ReBAR-enabled and ReBAR-disabled firmware configurations was performed. Transfer sample collection is
  wired into CPU staging/texture paths and into NVN dynamic upload writes in `nvn_replay.cpp`; real gameplay
  measured-rollback behavior and performance conclusions still require validation on target hardware.

## Real-scene A/B benchmark

### Setup and method

Host and inputs:

- Linux x86_64, 16 logical CPUs, 8 physical cores, 31.3 GiB RAM detected.
- AMD Radeon RX 7900 XT through RADV NAVI31, discrete, 21,458,059,264-byte device-local heap, KDE Wayland.
- Release build at `target/engine-build/game/fefw` from the current working tree.
- Legal dump at `/mnt/WD/FEFW` (`exefs`, `romfs`, `dlc`).
- Fixed save copy from `target/perf/base/run/save`: slot `Chapter_Ism_0_2` (Prologue: Descent, Chapter 2
  "The Ruined Land", 12/16/1453). SHA-256 of every save file was identical before and after every run.
- Fixed settings: 1280x720 window, vsync on, 60 fps cap (`controls.ini` `fps_limit = 60`, `fefw.ini`
  `[perf] target_fps = 60` and `[fefw] fps60 = 1`), identical `fefw.ini` and `controls.ini` for all runs.
  The FPS overlay was off for the measured interval.

Route:

The native Linux runtime disables the scripted test tooling (`runtime/src/core/tt_posix.cpp`;
`src/testtools/tt_*.cpp` are excluded on non-Windows). `.nxs` `@mash`, `@run`, `@log`, and `@shot` commands
therefore do not execute on Linux. The route was driven through `/dev/uinput` with a virtual Xbox 360 pad and
virtual keyboard:

1. Boot the title screen.
2. Press A on the title screen, press A to keep Continue, press A to confirm the fixed save.
3. Wait for the Chapter 2 load and settle.
4. Press pad L3+R3 to show the FPS overlay, then L3+R3 again to hide it.
5. Wait 60 s without movement.
6. Press Alt+F4 to close the window.

The measured window starts at the runtime log line `play: fps counter off (l3_r3)` and ends at
`play: ending the process (pass): window closed`. Each run has exactly one of each line and exits with status 0.
The capture sets the same instrumentation variables as `scene_bench.py capture` (`NXRT_LOG_LEVEL=info`,
`NXRT_BOOT_GFX=window`, `NXRT_NVN_REPLAY_STATS=60`, `NXRT_NVN_FRAME_CSV`, `NXRT_NVN_RENDER_PREP=0`,
`NXRT_NVN_RT_CHECK=0`, `NXRT_NVN_LEAN_AB=0`, `NXRT_NVN_OUT_PROG_AB=0`, `NXRT_PROF_RENDERER_PROFILING=1`,
`NXRT_PROF_RENDERER_CSV`, `NXRT_PROF_GPU_STATS=60`, `NXRT_PROF_GPU_PASSES=0`, `NXRT_TEST_OUT`,
`NXRT_TEST_FRAME_SOURCE=tick`, `NXRT_TEST_WALL_TIMEOUT_S=190`, `NXRT_TEST_DETERMINISTIC=0`,
`NXRT_FS_SAVE_DIR`, `NXRT_NVN_PIPELINE_CACHE`) and toggles AETHER only with `NXRT_AETHER_ENABLED=0` or `1`.
`NXRT_TEST_SCRIPT` is not set. Reports were produced with
`scene_bench.py report` using the two markers and `--log-name benchmark.log`.

Caches and run order:

- A warm-up capture with AETHER disabled loaded the fixed scene and produced a shared warm pipeline cache
  (11,344,720 bytes, 1,042 keys). Its report recorded 3,599 presents, 60.00 mean FPS, 59.94 1% low, 59.85
  0.1% low, 2.257 ms render CPU, 0.092 ms renderer replay, 5.306 ms GPU average, 36 cache misses, and
  0 graphics pipelines created.
- Each measured run copied that cache and key file. All runs shared the warm shader and BC7 caches under
  `target/perf/base/`.
- Run order: warmup, off1, on1, off2, on2, off3, on3, off4. Primary comparison is `on1`, `on2`, `on3` against
  `off2`, `off3`, `off4`.

AETHER state and configuration:

- `NXRT_AETHER_ENABLED=0` logs `[aether] enabled = false (env)` and `aether: AETHER disabled...`; AETHER
  telemetry and Oracle throttling are inactive.
- `NXRT_AETHER_ENABLED=1` logs `[aether] enabled = true (env)`, `aether: AETHER active...`, and `aether:
  AETHER Equilibrium: GPU AMD Radeon RX 7900 XT (RADV NAVI31) (dedicated memory), tier Enthusiast, 2 background
  workers, memory budget 21.9 GiB`.
- In all enabled runs the Oracle logged `background work delayed 2 ms (late frames)` during loading (7.5 to
  8.8 s log time) and `Oracle rollback: frame pacing recovered; speculative background delay cleared` before
  the start marker (10.8 to 12.7 s). No Oracle delay event was logged after that rollback; the idle scene
  did not show pressure that re-engaged it.
- On this Enthusiast host the AETHER policy values and existing fallbacks match for this configuration
  (2 background workers, queue 5000, texture preparation 1024 MiB). `fefw.ini` also sets
  `prewarm_threads = 2`, `shader_preload_threads = 2`, and `gpl_threads = 2` explicitly. Startup logs show
  the same 2 prewarm workers (max 2, queue 5000), 2 GPL background threads plus 2 urgent threads, and
  5 texture preparation threads with a 1024 MB budget in both modes. This A/B therefore compares AETHER
  telemetry, Oracle throttling, and policy hooks against the disabled fallback, not a change in worker counts.
  The 4-way GuestCore dispatch cache is compiled into both modes and is not toggled by `NXRT_AETHER_ENABLED`;
  the separate real-scene GuestCore comparison below varies the cache layout directly.

### Results

Values are medians with the run range in parentheses. The log marker span is 60.03 to 60.05 s per run. Flushed
frame CSV rows cover 58.93 to 59.95 s because the frame CSV flushes every 256 presents and the clean Alt+F4 exit
does not flush the tail.

| Metric | AETHER disabled (3 runs) | AETHER enabled (3 runs) |
| --- | ---: | ---: |
| Presents captured | 3577 (3537 to 3596) | 3594 (3590 to 3598) |
| Mean FPS | 60.000 (59.730 to 60.000) | 60.000 (60.000 to 60.000) |
| 1% low FPS | 59.907 (41.159 to 59.967) | 59.905 (59.858 to 59.957) |
| 0.1% low FPS | 59.861 (12.441 to 59.884) | 59.804 (59.726 to 59.881) |
| Frame time p50 (ms) | 16.667 (16.667 to 16.667) | 16.667 (16.667 to 16.667) |
| Frame time p95 (ms) | 16.669 (16.669 to 16.689) | 16.669 (16.669 to 16.669) |
| Frame time p99 (ms) | 16.671 (16.671 to 16.691) | 16.673 (16.671 to 16.684) |
| Frame time p99.9 (ms) | 16.693 (16.684 to 31.193) | 16.712 (16.696 to 16.739) |
| Frame time max (ms) | 16.740 (16.707 to 185.636) | 16.732 (16.703 to 16.745) |
| Render CPU (ms/frame) | 2.254 (2.254 to 2.259) | 2.257 (2.256 to 2.259) |
| Renderer replay (ms/frame) | 0.084 (0.084 to 0.097) | 0.083 (0.082 to 0.090) |
| nvn.rstats replay (ms/frame) | 0.940 (0.925 to 0.970) | 0.940 (0.930 to 0.950) |
| GPU average (ms/frame) | 5.245 (5.227 to 5.275) | 5.265 (5.257 to 5.287) |
| GPU p99 (ms/frame) | 5.280 (5.280 to 5.340) | 5.330 (5.330 to 5.350) |
| GPU max (ms/frame) | 5.390 (5.380 to 5.430) | 5.460 (5.460 to 5.500) |
| Draws per frame | 387 | 387 |
| VRAM total at end (MB) | 3155.6 (3095.5 to 3162.6) | 3196.1 (3162.6 to 3431.0) |
| Pipeline cache misses | 13 (11 to 36) | 13 (13 to 36) |

Per-run results:

| Run | AETHER | Start marker (s) | Presents | Mean FPS | 1% low | 0.1% low | p99 (ms) | Max (ms) | Render CPU (ms/f) | GPU avg (ms/f) | Cache misses |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| off2 | off | 34.967 | 3537 | 60.000 | 59.907 | 59.884 | 16.691 | 16.707 | 2.259 | 5.245 | 11 |
| off3 | off | 32.565 | 3577 | 59.730 | 41.159 | 12.441 | 16.671 | 185.636 | 2.254 | 5.275 | 13 |
| off4 | off | 32.164 | 3596 | 60.000 | 59.967 | 59.861 | 16.671 | 16.740 | 2.254 | 5.227 | 36 |
| on1 | on | 34.174 | 3594 | 60.000 | 59.957 | 59.881 | 16.671 | 16.703 | 2.257 | 5.287 | 13 |
| on2 | on | 33.967 | 3598 | 60.000 | 59.858 | 59.726 | 16.684 | 16.745 | 2.256 | 5.257 | 13 |
| on3 | on | 32.974 | 3590 | 60.000 | 59.905 | 59.804 | 16.673 | 16.732 | 2.259 | 5.265 | 36 |

Cache state:

- Every primary run loaded the same 11,344,720-byte cache with 1,042 keys, created 0 graphics pipelines
  (0 failed, 0 linked from parts), had 0 prewarm waits, and recorded 0.0 ms prewarm wait time. Cache hit
  rate was 99.9% to 100% in every run.
- `off1`, the first baseline capture after warm-up, created 1 graphics pipeline during the measured window
  (43 cache misses) and was replaced by `off4` so all compared runs used the same fully warm pipeline cache.
  Its saved result is 59.997 mean FPS, 59.361 1% low, 55.867 0.1% low, 21.447 ms max, 2.319 ms render CPU,
  5.251 ms GPU average, and 43 cache misses.

### Interpretation

- Both modes held the 60 fps cap. Mean FPS was 60.000 in five of the six primary runs; `off3` averaged 59.730
  because of the stall described below. Median p50 frame time was 16.667 ms in both modes.
- Median differences between enabled and disabled are small compared with the run ranges: mean FPS 0.000,
  p50 0.000 ms, p99 0.002 ms, p99.9 0.019 ms, renderer CPU +0.003 ms (+0.1%), renderer replay -0.001 ms,
  and GPU average +0.020 ms (+0.4%). This scene shows no measured speedup and no measured overhead from
  enabling AETHER on this host. Three runs per side and a 60 fps cap with about 11 to 14 ms of limiter wait can
  hide small render-cost changes.
- The Oracle delayed speculative work by 2 ms during loading and rolled back before measurement. No Oracle
  delay event was logged after the rollback; this idle scene did not show pressure that re-engaged it.
  Explicit `fefw.ini` worker settings and matching fallback/policy values kept worker counts equal.
- `off3` has an unexplained stall cluster during log time 40.87 to 41.06 s: one present call took 183.8 ms
  and the frame interval was 185.6 ms. Earlier present calls took 38.7 ms near 40.42 s and 58.2 ms near
  40.81 s. Near 73.53 s a present call took 35.1 ms, followed by a 25.5 ms frame interval near 73.57 s. The
  10 s game clock line at 45.50 s reported 0.986x real time. No warning or error was logged during the window.
  The stalls occurred in one AETHER-disabled run; none of the enabled runs or the other primary disabled runs
  showed them. The sample is too small to assign the cause (host scheduling, driver, or game activity) or to
  attribute it to AETHER.
- Enabled runs have slightly lower 0.1% low FPS (median 59.804 versus 59.861). This is within the p99.9 range
  and below 0.1 ms of frame time, so it is not a demonstrated effect.

### Reproduce and artifacts

Run reports from the captured run directories (repository root):

```bash
cd engine/fefw-recomp
python3 -I tools/perf/scene_bench.py report \
  --run-dir ../../target/perf/aether_scene/runs/on1 \
  --log-name benchmark.log \
  --start-marker "fps counter off (l3_r3)" \
  --end-marker "ending the process (pass): window closed" \
  --tag aether-on-1
```

Replace `on1` with `warmup`, `off1`, `off2`, `off3`, `off4`, `on2`, or `on3` and set `--tag` to match.
Captures, reports, and the route helper are in `target/perf/aether_scene/` (`runs/`, `bench_route.py`,
`uinput_vpad`), which is ignored by git. Fixed save and config inputs are in `target/perf/base/run/`.

### Limitations

- This is one Linux host (KDE Wayland, Mesa RADV, RX 7900 XT), one Release build, one fixed save, and one
  idle Chapter 2 scene with no movement, combat, traversal, menus, or shader compilation work. Vsync and the
  60 fps cap limit headroom.
- Only 3 primary runs per side were measured. One disabled run had a large stall; no statistical significance
  or causal claim is possible.
- `NXRT_AETHER_ENABLED=0` disables AETHER policy hooks, telemetry, and Oracle throttling, but the 4-way
  GuestCore dispatch cache is compiled into both modes, so this A/B does not isolate the cache layout. The
  separate real-scene GuestCore comparison below varies the cache layout directly and also found no measurable
  frame-time difference in this scene.
- Linux scripted test tooling is disabled (`tt_posix.cpp`), so the route is not a `.nxs` script and does not
  use `scene_bench.py capture`, `@mash`, `@run`, `@log`, or `@shot`. The run uses `/dev/uinput` virtual input,
  runtime FPS-combo and Alt+F4 log markers, and `scene_bench.py report`. The marker pair is one FPS toggle and
  the window-close exit, not route-defined game events.
- The capture driver, cache, and run directories live under ignored `target/perf/aether_scene/`, so they are not
  tracked by git. `scene_bench.py report` does not write `capture_meta`, so `benchmark.json` has no command,
  exit code, or executable/config hashes; the logs, marker lines, and configuration lines remain in each run
  directory.
- Alt+F4 calls `exit_process`, which ends with `_Exit(0)`. It flushes the pipeline cache and log but skips the
  runtime shutdown summary, so `aether::summary()` counters are not in the logs. Only startup, Equilibrium,
  and Oracle event lines are available.
- The frame CSV writer flushes every 256 presents. Flushed frame rows end 0.08 to 1.10 s before the end marker.
- VRAM end values differ by run (3095.5 to 3431.0 MB total) with no controlled allocation workload and are not
  an A/B memory measurement.
- Windows, handheld, integrated GPU, low-memory systems, other drivers, other resolutions, cold caches, load
  times, and active gameplay remain unmeasured.

## Real-scene GuestCore cache comparison

Run date: 2026-12-20. This comparison uses the same host, fixed save, settings, route, markers, instrumentation,
and warm pipeline-cache setup as "Real-scene A/B benchmark" above. Both executables run with
`NXRT_AETHER_ENABLED=1`; the only measured variable is the GuestCore dispatch cache layout.

### Setup and method

- Current build: `target/perf/guestcore/bin/fefw-guestcore`, 4-way 256-set `BasicGuestFnCache<4, 256>` (1,024
  entries per thread), SHA-256 `068c449bff6d7b37b844973d4b8023591774aef1759056abd5bf87a1d5b6dade`.
- Legacy build: `target/perf/guestcore/bin/fefw-legacy-direct`, direct-mapped 1,024-entry
  `BasicGuestFnCache<1, 1024>`, SHA-256
  `0054d7ca3909ef89a9e369eeb03ae0afcf8952eeb83600337a4630f136b7f7fb`.
- Both binaries come from the same worktree on commit `ebc07b0bc1` and share identical objects except
  `dispatch.cpp.o`. The legacy binary was produced without tracked source edits: a copied
  `aether_guest_cache.h` changed only the `GuestFnCache` alias to `<1, 1024>`, only `dispatch.cpp` was
  recompiled against it, that object replaced `dispatch.cpp.o` in a copy of `libnxrt.a`, and the existing link
  command relinked the executable. Disassembly confirmed four tag comparisons in `dispatch_call` for the
  current build and one masked compare for the legacy build.
- One shared warm-up was followed by 14 measured runs, seven per side, in interleaved order. Every measured
  run booted the fixed `Chapter_Ism_0_2` save, followed the same route settle steps, hid the FPS overlay at
  the start marker, held 60 s idle, and closed through the end marker. Every run exited 0 with one start marker
  and one end marker; save SHA-256 was unchanged; AETHER was active on Enthusiast; draws per frame were 387.
- Warm cache: each run copied the same 11,344,720-byte `pipeline_cache.bin` with 1,042 keys. Every run loaded
  it from file with 0 new keys, 0 pipelines created, 0 prewarm waits, and 13 or 36 pipeline cache misses on
  both sides.
- Process CPU time: `getrusage(RUSAGE_CHILDREN)` around the game process was captured for the last three pairs
  (`legacy5` to `legacy7`, `guest5` to `guest7`) because the 60 fps cap hides CPU work in frame pacing.
  These values cover the full 90.17 to 90.37 s process lifetime, including startup and loading, not only the
  60 s marker window.

### Results

Values are medians with the run range in parentheses for seven runs per side.

| Metric | Legacy direct-mapped (7 runs) | GuestCore 4-way (7 runs) |
| --- | ---: | ---: |
| Presents captured | 3567 (3558 to 3575) | 3566 (3561 to 3571) |
| Mean FPS | 60.000 (60.000 to 60.000) | 60.000 (60.000 to 60.000) |
| 1% low FPS | 59.783 (59.620 to 59.857) | 59.787 (59.567 to 59.895) |
| 0.1% low FPS | 58.505 (57.284 to 59.279) | 58.565 (57.010 to 59.534) |
| Frame time p50 (ms) | 16.667 (16.667 to 16.667) | 16.667 (16.667 to 16.667) |
| Frame time p95 (ms) | 16.670 (16.670 to 16.679) | 16.670 (16.669 to 16.670) |
| Frame time p99 (ms) | 16.673 (16.672 to 16.681) | 16.673 (16.672 to 16.673) |
| Frame time p99.9 (ms) | 16.720 (16.703 to 16.831) | 16.711 (16.707 to 16.834) |
| Frame time max (ms) | 17.676 (17.229 to 18.655) | 17.512 (16.863 to 18.521) |
| Limiter wait mean (ms) | 14.666 (14.619 to 14.715) | 14.660 (14.617 to 14.713) |
| Render CPU (ms/frame) | 2.255 (2.252 to 2.262) | 2.255 (2.250 to 2.271) |
| Renderer replay (ms/frame) | 0.111 (0.103 to 0.118) | 0.112 (0.101 to 0.122) |
| nvn.rstats replay (ms/frame) | 1.165 (1.140 to 1.190) | 1.160 (1.150 to 1.210) |
| GPU average (ms/frame) | 5.263 (5.240 to 5.304) | 5.252 (5.223 to 5.275) |
| GPU p99 (ms/frame) | 5.340 (5.280 to 5.360) | 5.320 (5.250 to 5.345) |
| GPU max (ms/frame) | 5.460 (5.400 to 5.520) | 5.460 (5.400 to 5.500) |
| VRAM peak (MB) | 3061.928 (3061.928 to 3061.928) | 3061.928 (3061.928 to 3330.363) |
| Pipeline cache misses | 36 (13 to 36) | 36 (13 to 36) |
| Draws per frame | 387 | 387 |

Process CPU time for the last three pairs:

| Run pair | Legacy direct-mapped total CPU (s) | GuestCore 4-way total CPU (s) | GuestCore minus legacy (s) |
| --- | ---: | ---: | ---: |
| 5 | 70.349 | 70.683 | +0.334 |
| 6 | 71.454 | 70.375 | -1.079 |
| 7 | 70.501 | 71.297 | +0.796 |
| Median (range) | 70.501 (70.349 to 71.454) | 70.683 (70.375 to 71.297) | n/a |

### Interpretation

- Both builds held the 60 fps cap. Mean FPS was 60.000 in all 14 measured runs; median p50, p95, and p99 frame
  times were 16.667, 16.670, and 16.673 ms for both builds. Median p99.9 was 16.720 ms for legacy and
  16.711 ms for GuestCore; median max was 17.676 ms and 17.512 ms, with overlapping ranges. This scene shows no
  measurable frame-time or FPS benefit and no measurable regression from the 4-way GuestCore cache.
- Median differences are small compared with run ranges: renderer CPU 0.000 ms, renderer replay +0.001 ms,
  nvn.rstats replay -0.005 ms, GPU average -0.011 ms, and limiter wait -0.006 ms. Both builds had about
  14.66 ms of limiter wait in a 16.67 ms frame, so the 60 fps cap and the idle scene limit sensitivity to small
  dispatch-cost changes.
- Whole-process CPU time was 70.501 s median for legacy and 70.683 s for GuestCore. Paired differences were
  +0.334, -1.079, and +0.796 s, with mixed signs and ranges that overlap. Three pairs and a measurement that
  includes startup and loading cannot separate cache cost from host noise; no stable total CPU difference was
  measured.
- The 4-way cache therefore has no measurable real gameplay benefit over the legacy direct-mapped cache in
  this fixed-save idle Chapter 2 scene on this host. Runtime GuestCore hit/miss counters are not logged, so
  the scene hit rate and effect in active gameplay, loading, cold caches, or other hardware remain
  unmeasured. Synthetic trace results remain synthetic evidence.

### Reproduce and artifacts

Re-run a report from an existing capture (repository root):

```bash
cd engine/fefw-recomp
python3 -I tools/perf/scene_bench.py report \
  --run-dir ../../target/perf/guestcore/runs/<run> \
  --log-name benchmark.log \
  --start-marker "fps counter off (l3_r3)" \
  --end-marker "ending the process (pass): window closed" \
  --tag <run>
```

Use `legacy1` to `legacy7` or `guest1` to `guest7` for `<run>`. Captures, reports, and `bench_route.py` are in
`target/perf/guestcore/`; binaries, object copies, build logs, and the legacy compile/link scripts
(`compile_legacy_dispatch.sh` and `link_legacy_fefw.sh` in `logs/`) are under that directory.
An exploratory pre-warmup `guest_pre` capture is present under `runs/` and is excluded from all results. Fixed
save and configuration inputs are in `target/perf/base/run/`; the shared warm cache is in
`target/perf/aether_scene/cache/warm/`. These paths are ignored by git.

### Limitations

- One Linux host (KDE Wayland, Mesa RADV, RX 7900 XT), one Release build, one fixed save, and one idle Chapter 2
  scene with a 60 fps cap and about 14.66 ms limiter wait per frame. Seven runs per side reduce noise but do
  not cover active combat, traversal, loading, cold caches, other settings, or other hardware.
- The legacy binary is a reconstructed direct-mapped build made by changing the cache template alias in a
  copied header and replacing one object in a copy of `libnxrt.a`; it is not a separate historical revision.
  Both binaries use the same worktree and commit and differ only in the dispatch cache object.
- Process CPU time covers the whole process lifetime for only the last three pairs. It includes startup,
  loading, and host contention; it is not an in-window per-thread CPU measurement.
- GuestCore runtime hit/miss counts are not present in the benchmark logs, so this comparison measures frame
  and CPU outcomes only. It cannot say how often either cache missed in this scene or what the cache would do
  under a CPU-bound or cold-cache workload.

## Validation performed in this workspace

- `nxrt_tests aether`: 10 passed, 0 failed, 0 skipped.
- `nxrt_tests aether_bar`: 7 passed, 0 failed, 0 skipped.
- Real-device `gfx_bar` test (manual harness against game build libraries): 1 passed, 0 failed, 0 skipped.
- `nxrt_tests aether_bench`: 1 passed, 0 failed, 0 skipped.
- `nxrt_tests runtime_e2e`: 1 passed, 0 failed.
- `nxrt_tests svc_fs`: 19 passed, 0 failed.
- `nxrt_platform_selftest`: 0 failures.
- Full Linux `fefw` build: succeeded.
- Real-scene benchmark: legal dump `/mnt/WD/FEFW`, fixed save `Chapter_Ism_0_2`, one warm-up and seven
  measured captures (`off1`, `on1`, `off2`, `on2`, `off3`, `on3`, `off4`). All runs exited 0, each had one
  start marker and one end marker, and all save hashes matched before and after. Primary results are above;
  artifacts are under `target/perf/aether_scene/runs/`.
- Real-scene GuestCore comparison: same host, save, settings, route, and warm pipeline cache as above; one
  warm-up and 14 valid measured captures (seven legacy direct-mapped, seven 4-way GuestCore), interleaved.
  All runs exited 0 with one start marker and one end marker, unchanged save hashes, AETHER active, 387 draws
  per frame, the same loaded warm cache, 0 created pipelines, and 0 prewarm waits. Results are above;
  artifacts are under `target/perf/guestcore/`.
- Earlier runtime startup probe with an empty RomFS folder: AETHER initialised, detected 16 logical / 8
  physical CPUs and 31.3 GiB RAM, classified Enthusiast, detected the Vulkan GPU (AMD Radeon RX 7900 XT, RADV
  NAVI31, dedicated memory, 21,458,059,264 bytes heap), and logged the updated policy. It stopped at the
  expected missing `game/dump/exefs/rtld` error. The full `fefw` was later run with the legal dump for the
  benchmark above.
- `fefw --list-gpus` exited 0 and listed the same GPU.
- Later BAR headless probe (empty temporary RomFS/ExeFS, `--headless --max-seconds 1`): logged BAR capability
  detection on the same GPU (coherent CPU-visible VRAM type 3, memory budget and PCI bus info available, direct
  limit 16 MiB, ReBAR configuration not claimed), created the device, renderer, and NVN back end, then stopped
  at the expected missing `rtld` module. Full Linux `fefw` rebuild succeeded.
- Windows compile and Windows runtime validation were not performed in this workspace.

## Unmeasured items

- Active gameplay scenes: movement, combat, battles, traversal, menus, fast travel, and scene transitions.
- Asset loading duration, shader compilation duration, cold-cache runs, and allocation activity.
- GuestCore cache effect in active combat, traversal, loading, cold-cache, and other hardware scenarios, and
  runtime GuestCore hit/miss counts during gameplay; only the idle Chapter 2 fixed-save comparison above was
  measured.
- Oracle throttle effect during active shader compilation or other background work.
- Frame-by-frame render correctness comparison for the benchmark scene (`rt_check` was off for timing).
- Windows, integrated GPU, handheld, low-memory, and other Vulkan driver behavior.
- BAR placement throughput and frame-time effect in real gameplay, including ReBAR-enabled versus disabled
  firmware configurations; only policy/correctness tests and capability detection were run for BAR Intelligence.
