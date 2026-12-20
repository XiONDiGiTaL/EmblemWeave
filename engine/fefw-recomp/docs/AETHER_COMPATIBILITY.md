# AETHER compatibility

## Platform summary

| Platform | Shared AETHER core | OS backend | Build status here | Runtime status here |
| --- | --- | --- | --- | --- |
| Linux x86_64 | Yes | POSIX memory and power files, `host_is_handheld()` | Built `nxrt_tests` and full `fefw` Release | Unit, integration, startup, GPU registration, BAR capability detection and one fixed-save idle gameplay scene benchmark verified; broader gameplay unverified |
| Windows x86_64 | Yes | `GlobalMemoryStatusEx`, `GetSystemPowerStatus` | Not compiled here (no Windows compiler or host) | Not run |
| Windows ARM64 | Shared code has ARM detection | Same Win32 APIs | Not compiled | Not run |

The shared core is in `runtime/src/aether/` and uses no platform-specific graphics or threading API. Only the
OS data queries in `platform_posix.cpp` and `platform_win32.cpp` differ. Linux is a first-class native path, not a
compatibility translation layer. No Wine, Proton, external runtime, or installed package is needed.

## CPU coverage

- Logical CPU count comes from the standard C++ hardware concurrency query.
- Physical cores use `platform::physical_core_count()` where implemented, with a safe fallback.
- Architecture strings cover x86_64, x86, aarch64, arm, riscv64, and ppc64 compile targets.
- ISA detection sets flags for AVX2 and AVX-512 on x86 builds and NEON on ARM builds. Current AETHER policy uses
  core, memory, and GPU capability data; ISA flags are reported for diagnostics and future CPU-specific work.
- Low CPU systems (4 logical CPUs or fewer) and low RAM systems (under 8 GiB) receive the Constrained tier with
  one background worker, a 2,500-entry prewarm queue limit, and a 512 MiB texture preparation budget.
- The console-core scheduler remains responsible for guest thread placement. AETHER does not move thread-affine
  work between cores.

## Memory and GPU coverage

- System memory uses `/proc/meminfo` with `sysconf` fallback on POSIX, and `GlobalMemoryStatusEx` on Windows.
  If the query fails, memory budgets remain zero and policy safe defaults still apply.
- Video memory comes from the selected Vulkan device's largest device-local memory heap. If there is no dedicated
  heap, or the device is integrated or CPU type, the device is treated as unified memory and receives a shared
  budget estimate instead of a dedicated VRAM assumption.
- Integrated graphics receive one background worker, a 4,000-entry prewarm limit, and a 768 MiB texture
  preparation budget. Their video budget is 60 percent of the system memory budget.
- Dedicated graphics receive an 80 percent video budget of the reported device-local heap.
- GPU vendor databases and model-name allow lists are not used for policy. A GPU name is logged and reported for
  diagnostics only.
- Current AETHER work does not force asynchronous compute, replace VMA, or change TAAU/FSR/NIS/MAKO settings.
- BAR Intelligence reads memory types and heaps from Vulkan `vkGetPhysicalDeviceMemoryProperties2`. Optional
  `VK_EXT_memory_budget` and `VK_EXT_pci_bus_info` data is used when the device exposes it; missing extensions
  leave zero values and false flags without blocking startup. CPU-visible device-local memory is a capability
  only; the engine does not claim that Resizable BAR is enabled. Neither GPU names nor PCI bus numbers are used
  to infer firmware or BAR aperture configuration.
- BAR placement falls back to host memory or the existing VMA path on non-coherent VRAM, unified/integrated
  memory, memory pressure, measured regression, unsupported memory types, or allocation failure. Direct
  placement is limited to small persistent host-written buffers; textures and tiled images remain GPU-local.
- Headless software Vulkan devices and systems without CPU-visible VRAM keep the existing allocation behavior.

## Handheld devices

Handheld detection reuses the existing engine `host_is_handheld()` logic, which is based on platform capability
and device identifiers already maintained by the engine. Handheld systems receive the Handheld tier regardless of
core count: one background worker, a 2,500-entry prewarm queue limit, a 512 MiB texture preparation budget, and
unified memory budgeting.

Expected target families include Steam Deck, ROG Ally, Lenovo Legion Go, and other Windows or Linux handheld PCs.
None of these devices were available for validation in this workspace. On Linux handhelds, battery capacity is
read from `/sys/class/power_supply/BAT0` through `BAT3` when those files exist. On Windows,
`GetSystemPowerStatus` reports AC or battery state when supported. Missing battery or thermal information is
normal and never blocks AETHER. No thermal sensor or fan control API is accessed.

## Graphics and driver coverage

- AETHER uses the Vulkan device selected by the existing renderer. It does not add a graphics API or driver
  dependency.
- Vulkan startup was verified on one Linux host with Mesa RADV and an AMD Radeon RX 7900 XT (discrete,
  21,458,059,264-byte device-local heap). The policy classified Enthusiast and logged 2 background workers. A
  single fixed-save Chapter 2 idle-scene A/B benchmark ran on this host; see `AETHER_PERFORMANCE.md`. A later
  headless startup probe logged BAR capability detection: coherent CPU-visible VRAM type 3, memory budget and
  PCI bus info available, unified memory false, direct limit 16 MiB, ReBAR configuration not claimed. The probe
  created the device, renderer, and NVN back end, then stopped at the expected missing `rtld` module. No BAR
  performance gain was measured in gameplay.
- NVIDIA, Intel, other AMD driver stacks, software Vulkan devices, and multi-GPU selection were not tested.
- Headless/no-GPU processes are supported: GPU registration is skipped and AETHER keeps its CPU/RAM based
  provisional policy. Unit tests use this path.
- The `gfx::video_live_percent()` sampler supplies live video memory pressure. If it returns a negative value
  (unavailable), Oracle ignores the video pressure term instead of treating it as full.

## Power and thermal reporting

`HostPowerInfo` reports battery presence, charging state, and percentage when the OS supplies them. It does not
claim that power or thermal data exists on every machine. Current policy does not change clocks, process
priority, or GPU power limits. Battery fields are reported in the JSON snapshot for diagnostics and future
adaptive work.

## Preserved engine behaviour

- Existing configuration keys override AETHER defaults.
- `[aether] enabled=false` returns every helper to its existing fallback and stops telemetry and throttling.
- Existing renderer, upscaler, shader cache, VMA, texture pool, console scheduler, and frame limiter remain the
  owners of their respective behaviour.
- No save format, mod layout, game data, or security check is changed.

## BAR Intelligence compatibility

BAR Intelligence uses standard Vulkan 1.3 memory property queries plus optional device extensions already
enabled by the renderer. Linux and Windows share the same source and policy; no OS-specific API is used. The
following cases are explicitly supported by policy and unit tests:

- no CPU-visible device-local memory or no coherent fallback: use existing VMA path;
- non-coherent CPU-visible VRAM: never selected for mapped uploads, use coherent host memory;
- unified/integrated GPU: direct placement disabled;
- missing `VK_EXT_memory_budget` or `VK_EXT_pci_bus_info`: startup continues with false flags and zero data;
- memory pressure, 4 GiB-class small heaps, large buffers, textures, staging, and readback: safe policy paths;
- disabled AETHER or shutdown: BAR returns fallback and records no allocations.

Native Windows compilation and Windows Vulkan driver behavior remain unverified. Other GPU vendors and
software Vulkan implementations were not exercised for BAR placement, and no ReBAR-enabled vs ReBAR-disabled
performance comparison has been made.

## Still requires validation

- Native Windows build and test run, including Win32 memory and power queries.
- Integrated GPU and shared-memory systems.
- Handheld devices on Windows and Linux.
- Low-memory and 4-core systems.
- NVIDIA and Intel Vulkan drivers.
- Gameplay beyond the single Linux Chapter 2 idle-scene benchmark, including Windows gameplay, render
  comparisons, active combat and traversal scenes, and performance measurement on other hardware.
