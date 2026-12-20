# AETHER performance

## Measurement status

Two measurement levels exist and must not be confused:

1. **Synthetic component benchmarks**: implemented and run in this repository. They measure the AETHER guest
   cache layouts, modeled backing hash lookups, and Oracle controller overhead on deterministic traces.
2. **Real gameplay FPS and frame-time comparison**: NOT measured. This workspace has no legal game dump
   (`game/dump/exefs/rtld` and `game/dump/romfs` are missing), no complete route save, and no interactive game
   session. `tools/perf/scene_bench.py` requires a dump, a fixed save, and a scripted route. No gameplay FPS claim
   is made.

The engine executable was also started for runtime startup validation. Startup is not gameplay and produces no
FPS number.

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
- per-layout lookup count, cache hits, hit rate, nanoseconds per lookup, and correctness,
- Oracle synthetic frame count, nanoseconds per frame, decisions, and rollbacks,
- computed policy defaults.

Method notes:

- Build used: Release (`-O3 -DNDEBUG`), Linux, 16 logical CPUs, 8 physical cores, 33,565,380,608 bytes system
  RAM detected (about 31.3 GiB).
- The benchmark process does not create a Vulkan device, so its hardware `vram_bytes` is 0 and no GPU is
  registered. The full `fefw` startup probe later detected an AMD Radeon RX 7900 XT through RADV NAVI31.
- Both cache traces use 50,000 warm-up requests followed by 200,000 measured requests.
- All three layouts use the same modeled backing table: 524,288 slots (8 MiB), atomic acquire loads, and the
  engine hash function from `dispatch.cpp`. The table is smaller and hotter than the game process's table with
  138,000 registered functions, so this is a lower bound on miss cost, not an upper bound.
- Conflict trace: 768 targets, three targets forced into each direct-mapped set.
- Spread trace: 350 hot targets selected from 1,500 pseudo-random addresses.
- Oracle trace: 3,600 frames at 60 fps target, 1,200 calm frames, 1,200 late frames at 25 ms, 1,200 recovered
  frames. The measured time covers `observe_frame()` including periodic evaluation.

## Measured component results

Run date: 2026-12-20. Command above; JSON path is repository-root relative `target/tmp/aether_bench_report.json`.
Values are from that saved report; timings vary with host load and are not a gameplay measurement.

### Guest dispatch cache: conflict trace

| Layout | Cache hits | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 66,756 | 0.333780 | 6.8131 |
| 2-way, 512 sets | 133,180 | 0.665900 | 9.9487 |
| 4-way, 256 sets (AETHER) | 200,000 | 1.000000 | 8.5096 |

The 4-way layout removes all modeled backing-table lookups on this conflict trace after warm-up. Its hit rate is
three times the direct-mapped hit rate. Its per-hit scan is slower than a single direct-mapped compare in this
small synthetic loop, so the synthetic nanoseconds per lookup is not uniformly better. The trace shows the
expected benefit: on conflicting call sites AETHER turns two thirds of direct-mapped misses into cache hits.
Whether that reduces real game CPU time depends on the real function table miss cost and the call mix, which the
unavailable gameplay benchmark must measure.

### Guest dispatch cache: spread trace

| Layout | Cache hits | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 170,669 | 0.853345 | 3.3947 |
| 2-way, 512 sets | 190,165 | 0.950825 | 4.9918 |
| 4-way, 256 sets (AETHER) | 198,880 | 0.994400 | 7.8872 |

AETHER raises the hit rate from 85.3 percent to 99.4 percent on the spread hot set. The extra compares cost more
nanoseconds in this warm synthetic loop than the avoided backing lookups save there. Real gameplay measurement is
required before claiming an end-to-end speedup.

### Oracle controller overhead

| Metric | Value |
| --- | ---: |
| Frames observed | 3,600 |
| Decisions | 2 |
| Rollbacks | 1 |
| Average cost per `observe_frame()` | 34.7333 ns |

This is about 0.000036 ms per frame on the test host, excluding lock contention from other threads. The
concurrent test with four writer threads and a reader thread completed 6,000 frames without deadlock or
oscillation. The cost is far below a frame interval, but it is still reported separately from game timing.

## Real-scene benchmark procedure for gameplay validation

The existing workflow in `docs/SCENE_BENCHMARK.md` and `tools/perf/scene_bench.py` is the reference for a real
comparison once a dump and save are available. It captures a fixed scripted route around one save and reports:

- per-present frame intervals, p50/p95/p99/p99.9/max, 1 percent and 0.1 percent lows;
- render-thread work, replay time, per-frame render CPU;
- GPU milliseconds per frame, draws per frame;
- total, device-local, and host-visible VRAM;
- pipeline cache hits, misses, builds, links, prewarm activity, and cache file size.

Recommended A/B method:

1. Use one fixed run folder, save, route, resolution, frame cap, GPU, driver, and build type.
2. Warm shader, BC7, and pipeline caches once, then keep them identical for both runs. Record cold-cache runs
   separately.
3. Capture a baseline with `[aether] enabled=false` (or the pre-AETHER commit) using
   `python -I tools/perf/scene_bench.py capture ...`.
4. Capture with AETHER enabled and the same settings and route.
5. Repeat each run at least three times. Treat differences within run-to-run variance as no measured change.
6. Keep `rt_check` off for timing and verify rendering correctness in a separate run.

The AETHER build adds an `aether:` line to runtime shutdown/summary and gauges under `aether.*`. The frame CSV
and renderer profiling paths remain the primary capture sources. No frame generation or interpolation is counted
as rendering performance.

## Validation performed in this workspace

- `nxrt_tests aether`: 10 passed, 0 failed, 0 skipped.
- `nxrt_tests aether_bench`: 1 passed, 0 failed, 0 skipped.
- `nxrt_tests runtime_e2e`: 1 passed, 0 failed.
- `nxrt_tests svc_fs`: 19 passed, 0 failed.
- `nxrt_platform_selftest`: 0 failures.
- Full Linux `fefw` build: succeeded.
- Runtime startup probe with an empty RomFS folder and log level info: AETHER initialised, detected 16 logical /
  8 physical CPUs and 31.3 GiB RAM, classified Enthusiast, then detected the Vulkan GPU (AMD Radeon RX 7900 XT,
  RADV NAVI31, dedicated memory, 21,458,059,264 bytes heap) and logged the updated policy. Startup then stopped at
  the expected missing `game/dump/exefs/rtld` error. No game code ran.
- `fefw --list-gpus` exited 0 and listed the same GPU.
- Windows compile and Windows runtime validation were not performed in this workspace.

## Unmeasured items

- Average FPS, 1 percent low, 0.1 percent low, and frame-time distributions during gameplay.
- Gameplay CPU execution time, GPU time, shader compile duration, RAM and VRAM consumption.
- Asset loading duration and allocation activity.
- Real synchronization stalls and real dispatch cache effect.
- Integrated GPU, handheld, low-memory, and Windows hardware behaviour.
