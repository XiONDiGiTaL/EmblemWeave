# AETHER development and maintenance

## Source layout

| Path | Purpose |
| --- | --- |
| `runtime/include/nxrt/aether.h` | Public API: capabilities, policy, frame samples, stats, helpers, subsystem list, JSON, test reset, benchmark entry points. |
| `runtime/include/nxrt/aether_guest_cache.h` | Header-only fixed-size `BasicGuestFnCache<Ways, Sets>` and `GuestFnCache` alias. |
| `runtime/src/aether/aether_internal.h` | Internal capability probe declaration. |
| `runtime/src/aether/equilibrium.cpp` | Hardware probe, tier classification, policy computation. |
| `runtime/src/aether/aether.cpp` | Shared state, Oracle controller, telemetry, gauges, summary, JSON, subsystem table. |
| `runtime/src/aether/benchmark.cpp` | Deterministic cache and Oracle microbenchmarks and JSON report writer. |
| `runtime/tests/test_aether.cpp` | Group `aether`: deterministic unit, fallback, and concurrency tests. |
| `runtime/tests/test_aether_bench.cpp` | Group `aether_bench`: benchmark correctness test and JSON output. |

`runtime/CMakeLists.txt` discovers core sources through its existing glob rules and compiles them into `libnxrt`.
It excludes `src/aether/benchmark.cpp` from production `nxrt` and adds that file to `nxrt_tests` only, so the
game executable does not carry benchmark infrastructure. No separate library, package, or feature flag is
required.

## Build

Linux from the repository root (paths used in this workspace):

```bash
ninja -C target/engine-build/nxrt-tests nxrt_tests -j2
ninja -C target/engine-build/game fefw -j2
```

The repository build system remains the source of truth for normal Windows and Linux configuration. Windows
builds use the same `nxrt` sources and `platform_win32.cpp` overlay; Windows compilation was not available in this
workspace and must be checked on a Windows host before claiming Windows support is validated.

## Tests and checks

```bash
target/engine-build/nxrt-tests/nxrt_tests aether
target/engine-build/nxrt-tests/nxrt_tests aether_bench
target/engine-build/nxrt-tests/nxrt_tests runtime_e2e
target/engine-build/nxrt-tests/nxrt_tests svc_fs
target/engine-build/nxrt-tests/nxrt_platform_selftest
```

Benchmark JSON:

```bash
NXRT_AETHER_BENCH_JSON="$PWD/target/tmp/aether_bench_report.json" \
  target/engine-build/nxrt-tests/nxrt_tests aether_bench
```

What the tests cover:

- `tier_classification_and_policy`: all five tiers, precedence, worker limits, queue limits, texture budgets,
  unified versus dedicated video budgets.
- `host_capabilities_detected`: real host probe returns sane CPU, memory, architecture, and tier values.
- `guest_cache_associativity_and_capacity`: address zero rejection, direct-mapped eviction comparison, four-way
  collision retention, full 1,024-entry capacity, in-place function refresh, clear semantics.
- `oracle_requires_sustained_pressure_and_rolls_back`: steady state creates no decisions, one short spike does not
  trigger, sustained late frames raise delay, calm windows roll back delay.
- `oracle_memory_pressure_triggers_and_recovers`: video pressure triggers even with on-time frames, steady
  pressure does not keep emitting decisions, recovery clears throttle and increments rollbacks.
- `invalid_samples_and_disabled_fallbacks`: invalid samples ignored, helpers return configured policy when active,
  shutdown restores fallback values and ignores frames.
- `gpu_registration_updates_tier_and_escapes_json`: integrated then discrete registration updates tier and policy;
  JSON escapes quotes in GPU names.
- `zero_configuration_defaults_and_summary`: enabled by default in test state, summary and JSON fields, 13
  subsystems with correct Horizon and GuestCore statuses, unknown subsystem fallback.
- `concurrent_observation_and_readers`: four writers, one reader of JSON/summary/helpers, exact frame count, no
  oscillation.
- `component_benchmarks_are_correct_and_deterministic`: all function pointers exact, expected hit-rate ordering,
  Oracle decisions and rollback, benchmark JSON scope string.

## Runtime diagnostics

- Log tag: `aether`. Startup logs tier, CPU counts, RAM, policy, and enabled state. GPU registration logs the
  selected device and updated tier. Oracle throttle changes and rollbacks log once per decision.
- `aether::summary()` is appended to `runtime::summary()` and logged at shutdown when logging is enabled.
- `aether::snapshot_json()` includes version, initialisation and enabled flags, tier, hardware fields, policy,
  telemetry, last eight event strings, and all 13 subsystem entries with status and note.
- Gauges: `aether.frames`, `aether.frame_ms_p95_x100`, `aether.late_ratio_ppm`, `aether.throttle_ms`,
  `aether.decisions`, `aether.rollbacks`, `aether.sysram_percent`, `aether.vram_percent`, `aether.tier`,
  `aether.background_workers`, `aether.guest_cache_ways`.
- Developer configuration: `[aether] enabled=false` disables hooks; `[aether] log=false` silences AETHER info
  logs including Oracle decisions and rollbacks. Environment equivalents are `NXRT_AETHER_ENABLED` and
  `NXRT_AETHER_LOG`.

## Adding or extending a subsystem

1. Decide whether the capability already exists in the engine. Reuse it rather than adding a second renderer,
   allocator, upscaler, scheduler, or shader cache.
2. Add any new policy fields to `Policy` in `aether.h`, compute them in `compute_policy()` from capabilities, and
   add a test for each tier or boundary that matters.
3. Consume AETHER values as fallbacks in existing `config_get_*` calls, or through a cheap atomic helper if the
   consumer is a background thread. Never require AETHER state to be valid for the existing path to work.
4. Keep telemetry fixed-size and allocation-free on the frame path. Evaluate expensive aggregates only at the
   existing 30-frame cadence or slower.
5. Update the subsystem table in `aether.cpp` with the real status (`Implemented`, `Partial`, or `Planned`) and a
   short factual note. Do not mark planned work implemented.
6. Add failure, fallback, pressure, and concurrency tests where applicable. Run the focused groups above and the
   full build.
7. Update the five AETHER docs and the integration report with measured results and limitations.

## Maintenance rules

- Do not add non-atomic global state on the frame path. AETHER state is protected by one mutex; background reads
  of the throttle use an atomic.
- Keep `GuestFnCache` lookup correctness independent of hash collisions. Never return a function if the stored
  address differs from the requested address.
- Keep memory budgets explicitly advisory unless an owning allocator consumes them. Do not describe computed
  budgets as hard allocation caps.
- Do not use model-name tables for hardware policy. Prefer capability probes and runtime measurements.
- Do not add third-party dependencies for AETHER. Standard library and existing `nxrt` facilities are enough.
- Keep documentation ASCII-friendly and avoid em dashes in prose.

## Roadmap priorities

1. **Gameplay validation**: run the real-scene benchmark with AETHER enabled and disabled on Linux and Windows
   using a legal dump and save. Measure dispatch cache effect, Oracle throttle effect, and background worker
   behaviour before expanding policy aggressiveness.
2. **Windows validation**: compile and run `nxrt_tests`, `aether`, and `fefw` startup on Windows, including Win32
   memory and power queries.
3. **Vault**: connect memory budgets and pressure signals to VMA pool sizing and texture residency where safe,
   with allocation and VRAM tests.
4. **Stream and TextureCore**: feed AETHER pressure into texture preparation priority and residency demotion;
   investigate predictive prefetch only when scene loading data is observable.
5. **Vision and GPU Intelligence**: add opt-in measurement of GPU passes and frame-time response before any
   adaptive quality or asynchronous compute path. Do not compete with existing TAAU, FSR, NIS, or MAKO controls.
6. **Pulse**: correlate missed deadlines with FrameLimiter wait and presentation queue state; improve pacing
   diagnostics without changing correctness or frame generation accounting.
7. **DrawStream**: require replay-level evidence of repeated redundant state or descriptor work before batching.
8. **Horizon**: blocked until the replay layer exposes trustworthy visibility and scene workload data.
9. **Adaptive CPU Scheduler**: evaluate worker batch tuning and contention data from existing work queues under
   real gameplay before changing scheduling.
