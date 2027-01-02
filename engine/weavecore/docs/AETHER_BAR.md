# AETHER BAR Intelligence

AETHER BAR Intelligence is the BAR-aware memory capability, placement, and transfer policy inside the
EmblemWeave native engine. It is part of `libnxrt` and starts with AETHER; there is no separate feature flag,
service, allocator, or plugin. The existing Vulkan device layer (`runtime/src/gfx/vk_device.cpp`) and VMA stay
the sole owners of allocation and resource lifetime.

## Scope and truthfulness

BAR Intelligence reports and uses **CPU-visible device-local memory capability**. Vulkan memory type flags
can show that a memory type is both host-visible and device-local. They do not prove that Resizable BAR is
enabled in firmware, that the BAR aperture covers the whole VRAM heap, or that this placement is faster on a
given system. For that reason:

- `BarCapabilities::rebar_claimed` is always `false`;
- JSON reports `"rebar_claimed": false` and `"rebar_status": "not-claimed"`;
- logs say `ReBAR configuration not claimed`;
- no GPU name, PCI bus number, or driver string is used to infer a ReBAR configuration;
- direct placement is an optional strategy that can be rolled back by telemetry, not a claimed feature state.

## Capability discovery

During `gfx::Device` creation, after device creation and extension negotiation, `vk_device.cpp` queries:

- `vkGetPhysicalDeviceMemoryProperties2` for all memory types and heaps;
- `VK_EXT_memory_budget` (`VkPhysicalDeviceMemoryBudgetPropertiesEXT`) when the device extension is enabled;
- `VK_EXT_pci_bus_info` (`VkPhysicalDevicePCIBusInfoPropertiesEXT`) when the device extension is available;
- existing feature flags for memory priority, pageable device-local memory, and buffer device address;
- `limits.nonCoherentAtomSize`.

The result is converted to the portable `BarCapabilities` structure in `include/nxrt/aether_bar.h` and
registered with `aether::register_bar_capabilities()`. Missing optional extensions leave false flags and zero
values; they do not block device startup. The model classifies CPU-visible VRAM as present only when a
non-protected memory type has both host-visible and device-local flags. Coherence is tracked separately.

## Placement policy

`plan_bar(caps, request)` is a pure function. `bar_choose(request)` adds runtime state: AETHER enabled state,
Oracle pressure suppression, measured rollback, and heap budget pressure (at least 92 percent used when
budget data exists). The device layer applies the selected strategy through VMA memory type bits:

| Strategy | Use |
| --- | --- |
| `DirectBar` | Small, persistent, dynamically updated, host-written buffers that the GPU reads, placed in coherent CPU-visible device-local memory. |
| `Staging` | Conventional host-visible staging transfers and texture uploads. |
| `GpuLocal` | Devices and images that the GPU reads/writes without CPU mapping; tiled textures stay GPU-local. |
| `HostSystem` | Coherent host memory used directly by the GPU: uploads when direct placement is unavailable or not beneficial. |
| `ReadbackHost` | Host-visible cached memory for GPU-write, CPU-read transfers. |
| `Fallback` | Leave the existing VMA path unchanged. |

Direct placement is deliberately narrow:

- the direct memory type must be host-visible, device-local, and host-coherent;
- memory must not be unified/integrated or CPU-type;
- the request must be persistent, dynamic, host-written, and non-texture;
- size must be greater than zero and at most 16 MiB, or at most 8 MiB when the largest device-local heap is
  at most 4 GiB;
- total active direct placement is capped at 64 MiB; requests beyond the cap use coherent host memory;
- AETHER must not be under memory pressure, measured rollback, or heap-budget pressure;
- all texture requests, staging requests, large uploads, readback, non-coherent VRAM, and GPU-only resources
  use the non-direct paths.

If selected VMA memory type info is incompatible, if VMA buffer creation fails, or if the actual allocated
memory properties do not match the selected direct/host strategy, `create_buffer()` falls back to the original
VMA allocator path and records a fallback. `Buffer` stores the applied strategy, `host_coherent`, and
`needs_flush` facts. `flush_buffer()` and `invalidate_buffer()` call VMA when required and update BAR counters.

## Transfer and texture policy

- Prepared texture staging buffers in `nvn_texprep.cpp`, transient texture staging in `scene.cpp`,
  `overlay.cpp`, and `nvn_gpu_texture.cpp`, use `MemoryUse::Staging` so they follow the conventional host path.
- Texture uploads record CPU staging write bytes and elapsed time as `BarTransferSample` with category
  `TextureUpload`. The texture destination remains GPU-local and receives copies through existing staging ring
  or staging buffer paths.
- `nvn_gpu.cpp` keeps its staging ring and slot upload ownership unchanged. No second upload queue or
  allocator is added.
- Readback buffers use host-visible cached memory when available.
- Large and static uploads (`MemoryUse::UploadStatic`: shader constant data, dummy data, transform-feedback counters, and similar one-time or infrequent uploads) stay out of CPU-visible VRAM and use coherent host memory or the existing allocator path. Only `MemoryUse::Upload` buffers, such as the per-slot NVN upload ring, are eligible for direct placement.
- NVN dynamic upload writes in `nvn_replay.cpp` record `DynamicBuffer` transfer samples around the actual host memory writes with the strategy of the backing upload allocation. This gives the Oracle measured direct-versus-staging CPU write samples on real engine paths. Static and large upload buffers record no direct dynamic samples.

## Oracle feedback and rollback

BAR Intelligence shares AETHER Oracle's evaluation cadence and memory-pressure windows:

1. Two consecutive pressure windows suppress new direct allocations. Existing direct buffers remain valid
   until the normal owner destroys them; new requests use coherent host memory.
2. Two consecutive calm windows clear pressure suppression unless measured rollback is active.
3. Transfer feedback compares measured dynamic-buffer CPU writes: once there are at least 8 samples and at
   least 1 MiB on both direct and staging sides, direct placement is permanently disabled for the session if
   direct cost is at least 1.35 times staging cost. Direct cost is computed as total CPU nanoseconds per byte.
   A rollback increments rollback counters and logs once.

Pressure suppression and measured rollback are reported in summary/JSON. Rollback is conservative: it disables
direct placement for the session rather than re-enabling it automatically after a noisy sample.

## Telemetry and diagnostics

- Gauges: `aether.bar.direct_active_mb`, `aether.bar.direct_active_allocs`, `aether.bar.direct_alloc_mb`,
  `aether.bar.staging_bytes`, `aether.bar.transfer_bytes`, `aether.bar.transfer_ns`, `aether.bar.flush_count`,
  `aether.bar.rollbacks`, `aether.bar.cpu_visible_vram`, `aether.bar.direct_limit_mb`.
- `aether::summary()` includes a `, BAR direct ...` segment on the AETHER line.
- `aether::snapshot_json()` includes a `bar` object with capabilities, memory type indices, optional extension
  flags, PCI bus fields, policy flags, allocation/flush/invalidate/transfer counters, category counters, and
  rollback state.
- Device log line: `BAR Intelligence: detected ..., CPU-visible VRAM capability ..., direct limit ...; ReBAR
  configuration not claimed`.

## Tests and validation

`runtime/tests/test_aether_bar.cpp` (group `aether_bar`) covers:

- capability model and ReBAR claim separation;
- direct limit (16 MiB, 8 MiB for 4 GiB-class heaps) and the 64 MiB total active direct budget;
- capability normalization from raw memory types in `register_bar_capabilities()`;
- texture, staging, readback, GPU-local, static-upload, and dynamic-upload strategy selection;
- non-coherent VRAM, no CPU-visible VRAM, unified memory, undetected capabilities, missing optional
  extensions, and heap-pressure fallbacks;
- allocation/release lifetime, flush/invalidate counters, transfer counters, JSON and summary fields,
  subsystem notes;
- Oracle pressure suppression/recovery and measured session rollback;
- disabled AETHER and shutdown fallback without recording allocations.

`runtime/tests/gfx/test_gfx_bar.cpp` (group `gfx_bar`) is the real Vulkan device integration test: device
creation and capability detection, ReBAR truthfulness, `Upload`/`UploadStatic`/`Staging`/`Readback` VMA
placement, flush/invalidate counters, destroy/release lifetime, and Oracle pressure fallback through actual
allocations. It requires a Vulkan-capable host and the `nxrt_gfx_tests` target (or an equivalent harness).

Run:

```bash
target/engine-build/nxrt-tests/nxrt_tests aether_bar
target/engine-build/nxrt-tests/nxrt_tests aether
```

Real headless probe with empty temporary RomFS/ExeFS (device creation still runs; the process stops later at
the expected missing `rtld` module):

```bash
mkdir -p /tmp/bar_romfs /tmp/bar_exefs
target/engine-build/game/weavecore --headless --romfs /tmp/bar_romfs --exefs /tmp/bar_exefs \
  --max-seconds 1 --log /tmp/bar_probe.log
```

The probe is a capability and startup integration check, not a gameplay or performance measurement. Windows
build/run, other GPU vendors, and ReBAR-enabled versus ReBAR-disabled performance comparisons remain
unverified. See the AETHER architecture, compatibility, development, and performance documents in
this directory for the maintained design and validation guidance.
