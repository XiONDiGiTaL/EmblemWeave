# AETHER development and maintenance

## Source layout

| Path | Purpose |
| --- | --- |
| `runtime/include/nxrt/aether.h` | Public API: capabilities, policy, frame samples, stats, helpers, subsystem list, JSON, test reset, benchmark entry points. |
| `runtime/include/nxrt/aether_guest_cache.h` | Header-only fixed-size `BasicGuestFnCache<Ways, Sets>` and `GuestFnCache` alias. |
| `runtime/include/nxrt/aether_bar.h` | Portable BAR capability, policy, strategy, transfer sample, and stats API. |
| `runtime/src/aether/aether_internal.h` | Internal capability probe and BAR hook declarations. |
| `runtime/src/aether/equilibrium.cpp` | Hardware probe, tier classification, policy computation. |
| `runtime/src/aether/aether.cpp` | Shared state, Oracle controller, telemetry, gauges, summary, JSON, subsystem table. |
| `runtime/src/aether/bar.cpp` | BAR capability normalization, pure placement policy, runtime stats, gauges, JSON, Oracle pressure and measured rollback. |
| `runtime/src/aether/benchmark.cpp` | Deterministic cache and Oracle microbenchmarks and JSON report writer. |
| `runtime/tests/test_aether.cpp` | Group `aether`: deterministic unit, fallback, and concurrency tests. |
| `runtime/tests/test_aether_bar.cpp` | Group `aether_bar`: BAR capability, policy, fallback, lifetime, telemetry, pressure, and rollback tests. |
| `runtime/tests/gfx/test_gfx_bar.cpp` | Group `gfx_bar`: real Vulkan device BAR placement, lifetime, telemetry, and pressure fallback test. |
| `runtime/tests/test_aether_bench.cpp` | Group `aether_bench`: benchmark correctness test and JSON output. |

`runtime/CMakeLists.txt` discovers core sources through its existing glob rules and compiles them into `libnxrt`.
It excludes `src/aether/benchmark.cpp` from production `nxrt` and adds that file to `nxrt_tests` only, so the
game executable does not carry benchmark infrastructure. No separate library, package, or feature flag is
required.

## Build

Configure the runtime and game using the repository's normal CMake/Ninja build instructions. The following
commands assume that `<build-dir>` is the configured build directory containing the test executable:

```bash
cmake --build <build-dir> --target nxrt_tests
cmake --build <build-dir> --target weavecore
```

The repository build system remains the source of truth for Windows and Linux configuration. Windows builds use
the same `nxrt` sources and the `platform_win32.cpp` backend. A Windows support claim requires a successful
native Windows build and relevant runtime validation.

## Tests and checks

Run the focused AETHER groups and relevant runtime regression tests from the configured build directory:

```bash
<build-dir>/nxrt_tests aether
<build-dir>/nxrt_tests aether_bar
<build-dir>/nxrt_tests aether_bench
<build-dir>/nxrt_tests runtime_e2e
<build-dir>/nxrt_tests svc_fs
<build-dir>/nxrt_platform_selftest
```

Benchmark JSON:

```bash
NXRT_AETHER_BENCH_JSON=/path/to/aether_bench_report.json \
  <build-dir>/nxrt_tests aether_bench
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
- `component_benchmarks_are_correct_and_deterministic`: all function pointers exact in the timed segment, hit,
  miss, and hit-rate fields consistent, expected hit-rate ordering, Oracle decisions and rollback, benchmark JSON
  scope string, misses and hit-rate fields present.
- `aether_bar` group: ReBAR claim separation and capability limits; 64 MiB total active direct budget;
  capability normalization; texture/staging/readback/GPU-local/static-upload selection; non-coherent, unified,
  undetected, missing-extension, and heap-pressure fallbacks; allocation/release/flush/invalidate/transfer
  counters and JSON; subsystem notes; Oracle pressure suppression/recovery and measured session rollback;
  disabled/shutdown fallback.
- `gfx_bar` group (real Vulkan device): BAR detection, ReBAR truthfulness, direct/static/staging/readback VMA
  placement, flush/invalidate counters, destroy release accounting, and Oracle pressure suppression/recovery.

## Runtime diagnostics

- Log tag: `aether`. Startup logs tier, CPU counts, RAM, policy, and enabled state. GPU registration logs the
  selected device and updated tier. Oracle throttle changes and rollbacks log once per decision.
- `aether::summary()` is appended to `runtime::summary()` and logged at shutdown when logging is enabled.
- `aether::snapshot_json()` includes version, initialisation and enabled flags, tier, hardware fields, policy,
  telemetry, last eight event strings, and all 13 subsystem entries with status and note.
- Gauges: `aether.frames`, `aether.frame_ms_p95_x100`, `aether.late_ratio_ppm`, `aether.throttle_ms`,
  `aether.decisions`, `aether.rollbacks`, `aether.sysram_percent`, `aether.vram_percent`, `aether.tier`,
  `aether.background_workers`, `aether.guest_cache_ways`, and `aether.bar.*` counters.
- BAR logging: device creation logs capability detection (CPU-visible VRAM, coherence, optional extensions,
  direct limit) and explicitly states that ReBAR configuration is not claimed. Allocation failures fall back with
  a warning. BAR JSON is available at `aether::snapshot_json()` under `"bar"`.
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

## BAR Intelligence development notes

- `aether_bar.h` must stay portable and independent of Vulkan headers so policy tests do not need a GPU.
- `vk_device.cpp` remains the only owner of VMA allocations and memory type selection. BAR only plans and
  records. Never add a second allocator or call VMA from `bar.cpp`.
- Keep `rebar_claimed` false. Memory type flags, PCI bus info, and GPU names do not prove ReBAR configuration.
- Keep direct placement limited to host-coherent CPU-visible VRAM for small persistent host-written buffers.
  Non-coherent memory needs explicit flush/range handling and must not be assumed safe on mapped upload paths.
- Preserve fallbacks: incompatible memory type masks, VMA creation failure, missing detection, disabled AETHER,
  pressure, and measured rollback must all use the existing allocator or coherent host memory.
- Run `nxrt_tests aether_bar` and `nxrt_tests aether` after policy changes. Run `nxrt_gfx_tests gfx_bar`
  when the graphics test target is configured. The real headless probe is `weavecore --headless --romfs <empty dir>
  --exefs <empty dir> --log <file>`; it should log BAR capabilities after `device ready` and stop at the
  expected missing `rtld` file.

## Maintenance rules

- Do not add non-atomic global state on the frame path. AETHER state is protected by one mutex; background reads
  of the throttle use an atomic.
- Keep `GuestFnCache` lookup correctness independent of hash collisions. Never return a function if the stored
  address differs from the requested address.
- Keep the cache benchmark honest: the timed loop must count and verify exactly the measured requests after
  warm-up, and a miss must include the modeled backing lookup and insert. Report hit rate, hits, misses, and
  full `ns_per_lookup` from the same timed run. Do not tune layout from hit rate alone.
- Keep the production cache choice tied to measured full cost: the 4-way layout stays only while its full
  `ns_per_lookup` is at or below the direct cache on both synthetic traces with the same build. If a rerun
  reverses that, re-optimize the lookup or switch `GuestFnCache` to the cheaper layout.
- Keep memory budgets explicitly advisory unless an owning allocator consumes them. Do not describe computed
  budgets as hard allocation caps.
- Do not use model-name tables for hardware policy. Prefer capability probes and runtime measurements.
- Do not add third-party dependencies for AETHER. Standard library and existing `nxrt` facilities are enough.
- Keep documentation ASCII-friendly and avoid em dashes in prose.

## Roadmap priorities

1. **Gameplay validation**: the first Linux fixed-save idle Chapter 2 benchmarks (AETHER enabled against
   disabled, plus 4-way GuestCore against a legacy direct-mapped build) are recorded in `AETHER_PERFORMANCE.md`.
   Both found no measurable frame-time difference under the 60 fps cap; the GuestCore comparison also found no
   stable whole-process CPU difference. Extend them to Windows, active combat and
   traversal scenes, cold caches, loading, and Oracle throttle behavior under active shader work before
   expanding policy aggressiveness.
2. **Windows validation**: compile and run `nxrt_tests`, `aether`, and `weavecore` startup on Windows, including Win32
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
