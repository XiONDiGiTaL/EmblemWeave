# AETHER performance

## Measurement status

AETHER performance evidence is separated into three categories:

1. **Synthetic component benchmarks** measure deterministic GuestCore cache traces and Oracle controller
   overhead. They isolate component behavior and are not game-performance measurements.
2. **Real-scene A/B measurements** have been run for a limited idle scene on Linux. The AETHER enabled/disabled
   comparison and a GuestCore cache-layout comparison found no measurable frame-time difference in that scene.
3. **Broader gameplay performance** has not been established. Active combat, traversal, additional scenes,
   loading, cold caches, Windows, handhelds, integrated GPUs, and low-memory systems require separate testing.

No general FPS uplift is claimed.

## AETHER Benchmark Lab

Build `nxrt_tests` using the repository's normal runtime build instructions, then run:

```bash
NXRT_AETHER_BENCH_JSON=/path/to/aether_bench_report.json \
  <build-dir>/nxrt_tests aether_bench
```

The benchmark validates returned function pointers and reports:

- cache layout, lookup count, hits, misses, hit rate, and nanoseconds per lookup;
- Oracle synthetic frame count, time per frame, decisions, and rollbacks;
- hardware capability values and computed policy defaults.

The benchmark implementation is included in the test executable, not the production `weavecore` runtime.

### Guest dispatch cache methodology

The cache comparison uses the same modeled backing table for each layout, with atomic acquire loads and the
engine hash function. Each trace includes a warm-up phase followed by one million measured requests. Every
measured request checks the returned function pointer against its expected target.

The conflict trace deliberately maps three hot targets to each direct-mapped set. The spread trace uses a
larger pseudo-random address set. A miss includes the modeled backing-table lookup and cache insertion, so
hit rate and lookup cost are measured together.

### Reference synthetic results

These values are a reference run of the deterministic synthetic benchmark. They are not a promise of equivalent
results on other processors, compilers, operating systems, or game workloads.

**Conflict trace**

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 333,776 | 666,224 | 0.333776 | 6.0690 |
| 2-way, 512 sets | 666,992 | 333,008 | 0.666992 | 6.3265 |
| 4-way, 256 sets (AETHER) | 1,000,000 | 0 | 1.000000 | 2.4990 |

**Spread trace**

| Layout | Cache hits | Misses | Hit rate | ns per lookup |
| --- | ---: | ---: | ---: | ---: |
| Direct-mapped 1,024 (legacy) | 854,301 | 145,699 | 0.854301 | 2.9743 |
| 2-way, 512 sets | 951,284 | 48,716 | 0.951284 | 2.8075 |
| 4-way, 256 sets (AETHER) | 994,329 | 5,671 | 0.994329 | 2.5479 |

The four-way layout improves hit rate in both synthetic traces. Its measured lookup cost was lower in this
reference run, but production policy must continue to be based on complete lookup cost rather than hit rate
alone. Synthetic cache behavior does not establish an improvement to overall game performance.

### Oracle controller overhead

A deterministic 3,600-frame trace exercised calm, late, and recovered periods. The reference run recorded two
decisions and one rollback, with average `observe_frame()` cost of approximately 35.7 ns. This microbenchmark
does not include contention from arbitrary game workloads or establish a frame-time improvement.

## BAR Intelligence validation

The BAR policy and telemetry tests cover capability normalization, ReBAR claim separation, placement limits,
fallbacks, allocation lifetime, flush/invalidate and transfer counters, memory pressure, and rollback.

A real Vulkan device test exercises VMA placement and lifetime behavior. A headless startup probe verifies
capability detection and safe initialization. These checks establish behavior of the capability and allocation
paths, not a gameplay performance gain.

No claim is made that direct BAR placement improves FPS, upload latency, or frame time. No controlled
Resizable BAR enabled/disabled firmware comparison has been completed. Real gameplay measurements are required
before making a performance claim.

## Real-scene benchmarking requirements

For meaningful A/B comparisons:

- use the same build configuration, game data, save, scene, route, graphics settings, and frame cap;
- use separate runs with AETHER enabled and disabled;
- include warm-up and repeated captures;
- record frame-time distributions, average FPS, 1% and 0.1% lows, CPU/GPU frame time, and relevant subsystem
  telemetry;
- record memory use and asset/shader preparation costs when those are part of the tested change;
- report variance and test conditions without publishing personal save data, account identifiers, or local paths;
- distinguish a build/test pass from an actual gameplay run.

The scene benchmark tooling and its capture format are documented by the engine performance tools. Benchmark
outputs should remain local or in CI artifacts unless a deliberately curated, reproducible result is suitable
for publication.

## Unmeasured areas

The following areas require additional controlled measurements before performance claims are made:

- active combat, traversal, cutscenes, and additional game scenes;
- cold-start and shader-cache behavior;
- Windows runtime and Windows Vulkan drivers;
- NVIDIA and Intel drivers and additional AMD configurations;
- integrated GPUs, unified memory, handhelds, and low-memory systems;
- BAR transfer throughput and ReBAR firmware comparisons;
- interaction between AETHER policies and other renderer/upscaler configurations.
