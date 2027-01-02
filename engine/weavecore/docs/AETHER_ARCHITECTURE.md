# AETHER architecture

## Engine context

EmblemWeave runs recompiled AArch64 guest modules (`rtld`, `main`, and SDK libraries) as native host code.
`nxrt` is the runtime library shared by the native Windows and Linux builds. The relevant existing systems are:

- `runtime/src/core/runtime.cpp`: global init and shutdown, summary text.
- `runtime/src/core/dispatch.cpp`: lifted-function registration and indirect dispatch. It uses an
  open-addressing function hash with atomic acquire loads and a per-thread cache in front of it.
- `runtime/src/kernel/sched.cpp`: console-core scheduler for guest threads. It is not replaced by AETHER.
- `runtime/src/gfx/vk_device.cpp`: Vulkan device selection, VMA allocator, memory heap discovery.
- `runtime/src/gfx/vk_renderer.cpp`: renderer, per-frame GPU timing, presentation.
- `runtime/src/gfx/nvn/nvn_present.cpp`: NVN presentation, FrameLimiter interaction, per-frame counters.
- `runtime/src/gfx/nvn/nvn_gpl.cpp`: background pipeline-library shader part compilation and
  `pace_shader_work()`.
- `runtime/src/gfx/nvn/nvn_prewarm.cpp`: persistent pipeline key queue and background prewarm workers.
- `runtime/src/gfx/nvn/nvn_texprep.cpp`: asynchronous texture upload preparation and its memory budget.
- `runtime/src/gfx/nvn/nvn_gpu_texture.cpp`, `nvn_gpu.cpp`: texture residency and game GPU timing.
- `runtime/include/nxrt/platform.h` and `runtime/src/platform/{posix,win32}`: OS abstraction.
- `runtime/src/gfx/perf.cpp`: existing adaptive mip and overlay status controller. AETHER does not replace it.
- `runtime/src/gfx/overlay.cpp` and `runtime/src/gfx/gauge.cpp`: existing overlay and gauge reporting.
- Existing TAAU, FSR, NIS, and MAKO code in `runtime/src/gfx/extras`: unchanged by AETHER.

AETHER adds a shared core in `runtime/include/nxrt/aether.h`, `runtime/include/nxrt/aether_guest_cache.h`,
`runtime/include/nxrt/aether_bar.h`, and `runtime/src/aether/`. Its core source files are compiled directly into `libnxrt` and the native game
executable. `src/aether/benchmark.cpp` is test infrastructure: CMake excludes it from production `nxrt` and
builds it into `nxrt_tests` only. There is no shared-library loading, plugin interface, background process, or
launcher call.

## Modules

### `equilibrium.cpp`

Detects capabilities through the platform layer and classifies a tier. It does not keep a hardware model-name
database. Inputs are:

- `std::thread::hardware_concurrency()` and `platform::physical_core_count()`,
- `platform::host_memory_info()`,
- `platform::host_power_info()` when present,
- `host_is_handheld()`,
- CPU architecture macros and AVX2/AVX-512/NEON feature detection,
- category bits and compile-time architecture macros.

Pure functions `classify_tier()` and `compute_policy()` are tested directly. Order of tier precedence is:
Handheld, Integrated, Constrained, Enthusiast, Balanced.

| Tier | Typical trigger | Background workers | Prewarm queue limit | Texture prep budget |
| --- | --- | --- | --- | --- |
| Handheld | handheld device detected | 1 | 2500 | 512 MiB |
| Integrated | integrated or CPU Vulkan device | 1 | 4000 | 768 MiB |
| Constrained | at most 4 logical CPUs or less than 8 GiB RAM | 1 | 2500 | 512 MiB |
| Balanced | everything else | 2 | 5000 | 1024 MiB |
| Enthusiast | at least 8 logical and 6 physical CPUs, at least 24 GiB RAM, and at least 8 GiB dedicated VRAM | 2 | 5000 | 1024 MiB |

Memory budgets are 70 percent of total system RAM. For unified or integrated GPUs the video budget is 60 percent
of that memory budget; for dedicated GPUs it is 80 percent of the reported device-local heap. Before a Vulkan
device is registered, an Enthusiast classification is provisional when CPU and RAM are strong. Registering an
integrated GPU changes the tier to Integrated; registering a discrete GPU recalculates it.

### `aether.cpp`

Owns global state behind one mutex, the fixed 120-sample ring, the Oracle controller, telemetry gauges, summary
and JSON output, and the default helper functions used by existing worker pools. It uses fixed arrays and no
per-frame heap allocation. Telemetry is evaluated on the frame thread every 30 observed frames (and on the first
sample). Frame path work per sample is a lock, a few scalar updates, one fixed ring write, and periodic percentile
sorting of at most 120 doubles.

`speculative_work_delay_ms()` reads an atomic so background shader threads do not take the state mutex.

### `bar.cpp` and `aether_bar.h`

BAR Intelligence has a small portable capability model and a pure policy function `plan_bar()`, plus runtime
state in `bar.cpp` behind its own mutex. `vk_device.cpp` queries `vkGetPhysicalDeviceMemoryProperties2`,
optional `VK_EXT_memory_budget` heap budget/usage and `VK_EXT_pci_bus_info`, and registers those facts with
`register_bar_capabilities()`. Memory type flags that include host-visible and device-local bits are reported
as CPU-visible VRAM capability. ReBAR configuration is never inferred: `rebar_claimed` is always false and
`rebar_status` is `not-claimed`.

The policy only suggests where a host-visible buffer should live; the Vulkan device layer still owns every
allocation through VMA. Direct placement is limited to coherent `HOST_VISIBLE | DEVICE_LOCAL` memory, small
persistent dynamically updated buffers (at most 16 MiB, or 8 MiB when the largest device-local heap is at most
4 GiB, with total active direct placement capped at 64 MiB), non-unified memory, and no pressure or measured
rollback. Textures and tiled images stay GPU-local;
texture staging, large uploads, readback, non-coherent VRAM, allocation failures, and incompatible memory types
fall back to coherent host memory or the existing VMA path. The Oracle observes the same AETHER memory-pressure
windows and can roll back direct placement after two pressure windows; two calm windows restore it. Measured
dynamic-buffer transfer samples can also disable direct placement for the session when direct writes are at
least 1.35 times slower than staging with at least 8 samples and 1 MiB on each side.

### `benchmark.cpp`

Deterministic component benchmark used only by the `aether_bench` test group and developer runs. It measures:

- three cache layouts over a conflict trace: 768 targets, three targets per direct-mapped set;
- the same layouts over a spread trace: 350 hot targets selected from 1,500 random addresses;
- Oracle controller overhead and policy transitions over 3,600 synthetic frames (calm, sustained late, recovered).

All layouts use the same modeled backing hash (524,288 slots, atomic acquire loads, engine hash function) and the
same 50,000-request warm-up plus 1,000,000-request measured trace, so differences come from cache layout. The
timed segment counts and verifies exactly the measured requests. A miss includes the modeled backing lookup and
the cache insert in the elapsed time, so `ns_per_lookup` reports full cost per lookup and is shown together
with hits, misses, and hit rate. The benchmark is synthetic and does not report gameplay FPS.

### `aether_guest_cache.h`

`BasicGuestFnCache<Ways, Sets>` is a templated fixed-size cache. `GuestFnCache` is
`BasicGuestFnCache<4, 256>`: 1,024 entries in 256 sets of 64 bytes, 16 KiB of entry storage plus a 256-byte
replacement cursor per thread. Each set stores four tags and four function pointers in separate arrays. The hash
is `((addr >> 2) ^ (addr >> 12)) & (Sets - 1)`. Address zero is never cached, and empty tags are zero, so a
lookup of address zero misses without a separate test and a matching address always holds a non-null function.
Replacement within a full set uses a per-set round-robin cursor. Inserting an existing address updates its
function in place. The 4-way lookup compares all four tags, computes the matching way index, and loads one
function pointer from the set. In the measured Linux Release build this compiles to conditional moves without
per-way scan branches; other compilers or Windows builds may choose a different branch layout. `lookup()` is
specialized for one, two, and four ways.

## Integration points

| File | Integration |
| --- | --- |
| `runtime/src/core/runtime.cpp` | Calls `aether::init()` after config, logging, stack setup, and crash handler installation, before memory and services initialise. Adds `aether::summary()` to runtime summary. Calls `aether::shutdown()` before the shutdown completion event. |
| `runtime/src/core/dispatch.cpp` | Replaces the direct-mapped 1,024-entry thread cache with `thread_local aether::GuestFnCache`. An epoch change clears it before the next lookup. A hit calls the cached function; a miss uses the existing `fn_lookup()`, inserts the result, and calls it. |
| `runtime/src/gfx/vk_device.cpp` | After physical device selection and memory heap discovery, sends name, vendor and device IDs, Vulkan device type, device-local heap size, and API version to `aether::register_gpu()`. Queries BAR capabilities and optional extension data into `aether::register_bar_capabilities()`. In `create_buffer()`, asks `aether::bar_choose()` for host-visible buffers, restricts VMA memory type bits when a strategy is selected, verifies the actual VMA memory properties, records allocation/release/flush/invalidate telemetry, and retries the existing VMA path on failure. `Buffer` carries `aether_strategy`, `host_coherent`, and `needs_flush`. |
| `runtime/src/gfx/nvn/nvn_present.cpp` | On each real game frame (`!again`) after `end_frame()`, sends `FrameSample`: wall interval since the previous real frame, render span, game submission GPU time plus present GPU time, FrameLimiter wait, present call time, game frame rate target, live video memory percent, and shader backlog. |
| `runtime/src/gfx/nvn/nvn_prewarm.cpp` | Default prewarm queue limit uses `aether::default_prewarm_queue_limit(5000)` when `[nvn] prewarm_max_queue` is not set. Default worker count uses `aether::default_background_workers(clamp(hw / 8, 1, 2))` when `[nvn] prewarm_threads` is not set. |
| `runtime/src/gfx/nvn/nvn_gpl.cpp` | Default `gpl_threads` uses `aether::default_background_workers(clamp(hw / 8, 1, 2))`. `pace_shader_work()` applies `aether::speculative_work_delay_ms()` as an additional delay for speculative work, still bounded by `[nvn] compile_pace_ms`, still skipped when urgent draw-blocking work is queued, and disabled when `compile_pace_ms = 0`. |
| `runtime/src/gfx/nvn/nvn_texprep.cpp` | Default `tex_prep_mb` uses `aether::default_texture_prep_budget_mb(1024)` when the key is not set. Prepared upload staging buffers use `MemoryUse::Staging` and record CPU staging write bytes/time as `BarTransferSample` (`TextureUpload`). |
| `runtime/src/gfx/nvn/nvn_gpu_texture.cpp`, `scene.cpp`, `overlay.cpp` | Transient and menu texture upload staging buffers use `MemoryUse::Staging`; direct texture upload paths record CPU staging write bytes/time. `nvn_gpu.cpp` keeps its staging ring and slot uploads unchanged in ownership. |
| `runtime/include/nxrt/platform.h`, `src/platform/posix/platform_posix.cpp`, `src/platform/win32/platform_win32.cpp` | Adds `HostMemoryInfo`, `host_memory_info()`, `HostPowerInfo`, and `host_power_info()` to the platform layer. |

All explicit user or launcher configuration keys still win over AETHER defaults because AETHER supplies only the
fallback passed to `config_get_*`. Worker pools read their configuration at start-up; AETHER policy changes after
start-up affect telemetry and the Oracle throttle, not resizing of live thread pools.

BAR Intelligence follows the same lock order as AETHER: AETHER calls internal BAR hooks while holding its state
lock, and BAR takes its own mutex inside those hooks. Device code calls BAR functions without holding the
AETHER lock. Allocation policy is advisory to `vk_device.cpp`; if VMA rejects the selected memory type or a
buffer creation fails, the original VMA path runs and the fallback is counted.

## Data flow

```text
platform backends + hardware probes + Vulkan device registration
        |
        v
Equilibrium: capabilities -> tier -> policy budgets and defaults
        |                                      |
        |                                      +--> prewarm workers / queue
        |                                      +--> pipeline-library worker count
        |                                      +--> texture preparation budget
        v
FrameSample from nvn_present (one per real game frame)
        |
        v
120-frame ring -> evaluation every 30 frames
        |
        +--> stats: p50/p95/p99, fps, late ratio, GPU and pacing averages, bottleneck, action
        +--> gauges, runtime summary, snapshot_json
        |
        v
Oracle: pressure and recovery windows with hysteresis
        |
        +--> memory-pressure observation --> BAR pressure suppression / calm recovery
        |                                       |
        |                                       v
        |                         bar_choose() --> vk_device create_buffer (VMA)
        |                                       +--> allocation/flush/transfer stats, JSON, gauges
        +--> atomic speculative delay (0, 1, or 2 ms)
                    |
                    v
        pace_shader_work() in pipeline-library workers (urgent jobs bypass)
```

## Oracle policy

A sample is late when its frame time is over 1.15 times the target interval. The target interval comes from the
FrameLimiter effective rate, which is the lower of the configured frame cap and the game rate (including frame
generation pacing); when no rate is known it is the window p50. This keeps a 30 fps cap on a 60 fps game from
being classified as late every frame.

- A **pressure** window has memory pressure (live video memory at least 92 percent or system RAM at least
  95 percent) or late-frame pressure (p95 over 1.15 times target and late ratio at least 0.25).
- A **calm** window has no memory pressure, p95 under 1.08 times target, and late ratio under 0.08.
- A neutral window resets both consecutive-window counters. This prevents unrelated windows from accumulating
  into a false trigger.
- Two consecutive pressure windows raise speculative shader delay to 2 ms when memory pressure, late ratio of at
  least 0.40, or p95 over 1.35 times target holds; otherwise they raise it to 1 ms.
- Two consecutive calm windows clear the delay. Clearing a non-zero delay counts as a rollback and is logged.
- The delay never exceeds 2 ms and never exceeds the existing `[nvn] compile_pace_ms` cap in `pace_shader_work`.
- During the initial window, if the limit is reached in the first 30 frames, decisions are bounded by the 30-frame
  evaluation period. Steady pressure does not create repeated decisions once the delay is unchanged.

`system_ram_percent` refreshes at most once per second. Video memory percent comes from the existing
`gfx::video_live_percent()` sampler. Shader backlog comes from the existing pipeline-library queue counter.

## Safety and fallbacks

- AETHER is optional at every call site. Missing init, disabled state, shutdown, or no GPU registration returns
  safe defaults or zero throttle.
- Invalid frame samples (non-positive, NaN, or 10,000 ms or more) are ignored.
- Guest dispatch caching preserves exact function semantics: only the registered function for an exact address
  is returned; address zero is never cached; epoch changes clear stale entries; a registration replacement
  updates the cached pointer in place.
- Existing worker thread-affinity rules, console-core scheduler, rendering quality settings, and FrameLimiter
  targets are not changed.
- No scene visibility, resolution scaling, or asynchronous compute changes are made without data from the engine.
- BAR direct placement requires host-coherent CPU-visible device-local memory; non-coherent VRAM, unified
  memory, memory pressure, measured rollback, incompatible memory types, and VMA failure fall back safely.
  Textures stay GPU-local and readback uses host-visible cached memory. No ReBAR configuration is claimed.
- Tests cover fallback after shutdown, invalid samples, concurrent writers and readers, memory pressure recovery,
  cache associativity and capacity, and BAR capability, policy, pressure, rollback, lifetime, and telemetry
  behavior.

## Platform boundary

The shared core uses only `nxrt` platform functions for OS data. POSIX reads `/proc/meminfo` (with `sysconf`
fallback) and `/sys/class/power_supply/BAT0` through `BAT3` capacity and status files. Windows uses
`GlobalMemoryStatusEx` and `GetSystemPowerStatus`. Missing files or absent batteries produce a safe "not
present" result. No thermal sensor is assumed. The core does not use OS-specific threads or graphics calls
outside the existing platform and Vulkan abstractions.
