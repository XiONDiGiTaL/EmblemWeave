# AETHER

AETHER is the Adaptive Engine Throughput and Hardware Efficiency Runtime of the EmblemWeave native engine.
It is compiled into `libnxrt` and linked into the game executable (`fefw` on Windows and Linux). It is not a
separate application, plugin, injected library, downloadable module, or launcher feature. It starts with normal
runtime initialisation, works without user setup, and falls back to existing engine behaviour when a capability
is unavailable.

## Why it is inside the engine

The engine already owns the recompiled guest execution path, the console-core scheduler, the Vulkan renderer,
the NVN replay backend, the shader prewarm and pipeline-library workers, texture preparation, the VMA allocator,
and the frame limiter. AETHER coordinates those systems with shared telemetry and policy instead of copying them.
Building it into the native executable also avoids external injection, extra processes, runtime dependencies, and
launcher-controlled optimisation.

## Automatic operation

When `runtime::init()` runs, AETHER:

1. reads `[aether] enabled` and `[aether] log` (both default to true),
2. probes CPU topology, instruction sets, host memory, battery state when present, and handheld state,
3. classifies a hardware tier and computes initial worker, queue, and texture preparation budgets,
4. starts frame telemetry and the Oracle controller once the render path presents real game frames,
5. updates its policy when `gfx::Device` registers the selected Vulkan GPU.

No user action is required. Normal gameplay never depends on an AETHER feature being enabled; if AETHER is off
or a subsystem is not implemented, the existing engine path continues.

Developer keys (optional, not required for normal play):

| Key | Default | Effect |
| --- | --- | --- |
| `[aether] enabled` | `true` | Disables all AETHER hooks when false; existing engine defaults apply. |
| `[aether] log` | `true` | Writes AETHER startup, GPU, decision, rollback, and shutdown lines. |

The standard configuration environment form also works: `NXRT_AETHER_ENABLED` and `NXRT_AETHER_LOG`.

## Integrated technologies and current status

Status terms are used strictly:

- **Implemented**: working AETHER functionality is integrated into engine execution and covered by tests.
- **Partial**: a real integration or policy exists, but major parts of the objective still belong to existing
  engine code or remain future work.
- **Planned**: no AETHER implementation exists yet; the repository either has no required data or keeps the
  existing behaviour unchanged.

| Technology | Status | What exists now |
| --- | --- | --- |
| Equilibrium | Implemented | Runtime CPU, ISA, memory, power, handheld, and GPU detection; automatic tier and budgets. |
| GuestCore | Implemented | Four-way per-thread indirect dispatch cache with epoch invalidation, replacing the direct-mapped cache in `dispatch.cpp`. Synthetic conflict and spread benchmarks included. |
| Oracle | Implemented | Deterministic frame and memory controller with a 120-frame window, hysteresis, bounded background delay, rollback, decision history, and JSON snapshot. |
| Forge | Implemented | Uses the existing persistent pipeline cache, predictive key prewarm, and pipeline-library workers; AETHER supplies hardware-derived worker and queue defaults and an Oracle throttle for speculative shader work. |
| Adaptive CPU Scheduler | Partial | Keeps the existing console-core scheduler and thread-affine rules. Supplies hardware-derived background worker limits to existing worker pools. |
| GPU Intelligence | Partial | Samples per-frame GPU time and reports bottleneck state. No asynchronous compute or submission rewrite is added without measurements. |
| Vault | Partial | Computes system and video memory budgets, samples system RAM and live VRAM pressure, and feeds pressure into Oracle. VMA and NVN pools still own allocation. |
| Stream | Partial | Reuses existing asynchronous texture preparation and packed RomFS caches. Applies AETHER texture preparation budget defaults. No predictive asset prefetch is added. |
| Vision | Partial | Observes GPU workload and leaves TAAU, FSR, NIS, MAKO, and adaptive mip controls in place. AETHER does not change internal resolution. |
| TextureCore | Partial | Reuses the GPU texture pool, upload preparation, and ASTC conversion; applies AETHER texture preparation budget defaults. |
| Pulse | Partial | Combines the existing FrameLimiter with AETHER deadline, p95, update pacing, and bottleneck statistics; Oracle throttles speculative shader work on sustained pressure. |
| DrawStream | Planned | Existing NVN replay state caches remain unchanged. No draw batching or submission optimisation is added. |
| Horizon | Planned | The replay layer does not expose reliable scene visibility, so culling is not implemented. |

## Documentation map

- `docs/AETHER_ARCHITECTURE.md`: modules, data flow, integration points, policy rules, platform backends.
- `docs/AETHER_PERFORMANCE.md`: Benchmark Lab, measured synthetic results, real-scene baseline method.
- `docs/AETHER_COMPATIBILITY.md`: Windows, Linux, GPU, CPU, handheld, and power reporting support.
- `docs/AETHER_DEVELOPMENT.md`: build, test, diagnostics, maintenance, and roadmap.
- `AETHER_ENGINE_INTEGRATION_REPORT.md` at the repository root: integration report, validation levels,
  limitations, and commit hashes.

## Diagnostics

AETHER publishes gauges through the existing gauge registry: `aether.frames`, `aether.frame_ms_p95_x100`,
`aether.late_ratio_ppm`, `aether.throttle_ms`, `aether.decisions`, `aether.rollbacks`, `aether.sysram_percent`,
`aether.vram_percent`, `aether.tier`, `aether.background_workers`, and `aether.guest_cache_ways`.
`runtime::summary()` includes one `aether:` line. `aether::snapshot_json()` returns the same state as JSON for
future launcher diagnostics; the launcher is not required for AETHER to run.
