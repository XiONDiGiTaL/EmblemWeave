# AETHER BAR Intelligence Report

Date: 2026-12-20

## 1. Executive summary

AETHER BAR Intelligence is now implemented inside the native engine and AETHER. The feature queries Vulkan
memory capabilities, keeps ReBAR truthfulness (never claims ReBAR is configured), plans BAR-aware placement
without replacing VMA, applies selected memory types in the existing buffer allocation path with safe
fallbacks, records allocation and transfer telemetry, and participates in AETHER Oracle pressure and measured
rollback policy. Focused tests and a real headless Linux/Vulkan probe passed. Windows build/run and gameplay
performance effects were not measured.

## 2. Scope and constraints

- No separate allocator, upload queue, renderer, plugin, or feature flag was added. The existing Vulkan
  `gfx::Device` and VMA remain the sole allocation and lifetime owners.
- The feature is automatic and transparent when AETHER is enabled; disabled AETHER and shutdown paths return
  to existing behavior.
- No claim is made that Resizable BAR is enabled. Vulkan memory flags prove a CPU-visible device-local
  capability only.
- No measured BAR performance gain is claimed. Theoretical benefits were not recorded as measured results.

## 3. Phase 1 inspection findings: Vulkan and memory code

- `engine/fefw-recomp/runtime/src/gfx/vk_device.cpp` selects a discrete-first Vulkan 1.3 physical device,
  enables `VK_EXT_memory_budget` when available, conditionally enables memory priority, pageable device-local
  memory, and related extensions, creates a VMA allocator, and owns `create_image`, `create_buffer`,
  `destroy_buffer`, `flush_buffer`, and `invalidate_buffer`.
- Existing host-visible buffer paths were `MemoryUse::Upload` (VMA auto, sequential host access), `Staging`
  (auto prefer host, mapped), and `Readback` (host random access, mapped). Existing S34 diagnostics already
  logged whether host-visible buffers landed in device-local memory, but described it loosely as resizable BAR.
- `nvn_texprep.cpp` used `MemoryUse::Upload` for prepared texture staging; `scene.cpp`, `overlay.cpp`, and
  `nvn_gpu_texture.cpp` created transient staging buffers. `nvn_gpu.cpp` owns an 8 MiB slot upload buffer and
  a staging ring; `nvn_gpu_texture.cpp` copies staged data to GPU-local images.
- `nvn_gpu_pool.cpp` imports raw host memory for NVN pools; it is separate from the VMA BAR buffer path.
- Existing AETHER code was in `include/nxrt/aether.h`, `include/nxrt/aether_guest_cache.h`,
  `src/aether/{aether.cpp,equilibrium.cpp,benchmark.cpp}` and tests `test_aether.cpp`, `test_aether_bench.cpp`.
  AETHER already has GPU registration, 120-frame telemetry, Oracle pressure/calm windows, gauges, summary,
  and JSON snapshot output.

## 4. Phase 1 integration points

| Integration point | Purpose |
| --- | --- |
| `runtime/include/nxrt/aether_bar.h` | New public portable BAR capability, policy, stats, and telemetry API. |
| `runtime/src/aether/bar.cpp` | New BAR state, pure policy, counters, gauges, summary/JSON, Oracle feedback. |
| `runtime/src/aether/aether_internal.h` | Internal BAR hooks called by AETHER core. |
| `runtime/src/aether/aether.cpp` | Init/reset/configure, Oracle observation, gauges, summary, JSON, subsystem notes. |
| `runtime/include/nxrt/gfx.h` | `Buffer` gains applied strategy, coherence, and flush-needed facts. |
| `runtime/src/gfx/vk_device.cpp` | Capability query at device creation; VMA memory type steering and fallback in `create_buffer`; allocation, release, flush, and invalidate telemetry; log truthfulness fix. |
| `runtime/src/gfx/nvn/nvn_texprep.cpp`, `nvn_gpu_texture.cpp`, `scene.cpp`, `overlay.cpp` | Staging buffers use `MemoryUse::Staging`; CPU staging writes record transfer samples. |
| `runtime/tests/test_aether_bar.cpp` | New group `aether_bar` covering policy, fallbacks, lifetime, telemetry, and rollback. |
| `docs/AETHER_BAR.md` and five existing `docs/AETHER*.md` files | Dedicated BAR documentation and cross-references. |

## 5. Architecture and ownership

BAR Intelligence is advisory to the device layer. `bar.cpp` has its own mutex and fixed-size state. AETHER
calls internal BAR hooks while holding its state lock, so lock order is AETHER then BAR. Device code calls BAR
functions without holding the AETHER lock. `plan_bar()` is pure; `bar_choose()` adds AETHER enabled state,
Oracle pressure/rollback, and optional heap budget pressure.

`vk_device.cpp` maps selected strategies to VMA memory type bits via `vmaFindMemoryTypeIndexForBufferInfo`
and `VmaAllocationCreateInfo.memoryTypeBits`. After `vmaCreateBuffer`, it checks the actual VMA memory
properties and classifies mismatches as fallback. If type selection or buffer creation fails, it retries the
original VMA path. Images and texture destinations are not redirected.

## 6. Capability detection and ReBAR truthfulness

At device creation `vk_device.cpp` queries:

- `vkGetPhysicalDeviceMemoryProperties2` for heaps and all memory types;
- `VkPhysicalDeviceMemoryBudgetPropertiesEXT` when `VK_EXT_memory_budget` is enabled;
- `VkPhysicalDevicePCIBusInfoPropertiesEXT` when `VK_EXT_pci_bus_info` is available;
- memory priority, pageable device-local, buffer device address flag state, and `nonCoherentAtomSize`.

CPU-visible VRAM is recorded only if a non-protected type is both host-visible and device-local. Coherence
is tracked separately. Capability normalization (direct/host/readback type selection, coherence and unified
classification) is owned by `register_bar_capabilities()` in `bar.cpp`; `vk_device.cpp` only supplies raw
memory types/heaps and device-type facts. `register_bar_capabilities()` forces `rebar_claimed = false`; JSON reports
`"rebar_claimed":false` and `"rebar_status":"not-claimed"`. The existing host-visible buffer diagnostic was
updated to say device-local is a capability, not proof of ReBAR configuration.

## 7. Memory placement policy

- `DirectBar`: coherent host-visible device-local memory for persistent, dynamically updated, host-written,
  non-texture buffers up to 16 MiB (8 MiB when the largest device-local heap is at most 4 GiB), with total
  active direct placement capped at 64 MiB.
- `Staging`: host-visible staging for explicit staging and texture uploads.
- `GpuLocal`: GPU-only resources and images; textures remain GPU-local.
- `HostSystem`: coherent host memory for uploads when direct placement is unavailable or not selected.
- `ReadbackHost`: host-visible cached memory for GPU-write/CPU-read transfers.
- `Fallback`: leave the existing VMA path unchanged.

Direct placement is rejected for unified/integrated/CPU devices, non-coherent VRAM, undetected capabilities,
memory pressure, measured rollback, total direct budget exhaustion, heap budget usage of at least 92 percent,
and buffer creation failures. Non-coherent CPU-visible VRAM is never selected for assumed-unflushed mapped
uploads. Static upload buffers use `MemoryUse::UploadStatic` and do not enter the direct path; only dynamic
`MemoryUse::Upload` buffers such as the per-slot NVN upload buffer are eligible.

## 8. Texture, staging, readback, and transfer telemetry

Prepared texture staging (`nvn_texprep.cpp`) and transient staging (`scene.cpp`, `overlay.cpp`) now use
`MemoryUse::Staging`. Direct texture upload writes in `nvn_gpu_texture.cpp` record CPU staging time and bytes
as `TextureUpload` samples; prepared staging records the same category in `nvn_texprep.cpp`. Static upload
buffers (`nvn c1`/`nvn c0`, dummy buffer, transform-feedback counters, ASTC test input) use
`MemoryUse::UploadStatic` so they stay out of direct placement. NVN dynamic upload writes in `nvn_replay.cpp`
record `DynamicBuffer` samples around the actual host memory writes with the strategy of the backing upload
allocation, giving Oracle real direct-versus-staging CPU write data. The staging ring and slot upload ownership
in `nvn_gpu.cpp` were preserved. Pre-existing texture preparation and staging systems are reused; no new upload
queue was introduced. `Buffer::needs_flush` and `host_coherent` gate the VMA flush call; `flush_buffer()` and
`invalidate_buffer()` keep calling VMA when required and update BAR counters.

## 9. Oracle feedback and rollback

BAR shares AETHER Oracle's evaluation cadence:

- two consecutive memory-pressure windows suppress new direct allocations; two calm windows restore them;
- heap budget pressure directly adds memory pressure for a request;
- measured feedback compares dynamic-buffer CPU write cost per byte. With at least 8 samples and at least
  1 MiB on both direct and staging sides, direct writes at least 1.35 times slower than staging permanently
  disable direct placement for the session and increment rollback counters;
- rollback and recovery decisions are logged, counted, and included in summary/JSON.

## 10. Telemetry, diagnostics, and configuration

- BAR gauges: `aether.bar.direct_active_mb`, `direct_active_allocs`, `direct_alloc_mb`, `staging_bytes`,
  `transfer_bytes`, `transfer_ns`, `flush_count`, `rollbacks`, `cpu_visible_vram`, `direct_limit_mb`.
- `aether::summary()` appends BAR direct/staging/transfer/rollback counters to the existing AETHER line.
- `aether::snapshot_json()` includes a `bar` object with capabilities, memory type indices, optional extension
  flags, PCI bus fields, stats, categories, pressure/rollback flags, and ns-per-byte measurements.
- Logs include capability detection with `ReBAR configuration not claimed`, allocation fallback warnings, and
  Oracle pressure/rollback decisions.
- Existing `[aether] enabled` and `[aether] log` keys and environment forms control the feature; no BAR-only
  user setting was added. Subsystem notes for Vault, GPU Intelligence, TextureCore, Stream, and Oracle mention
  the BAR integration while the subsystem count remains 13.

## 11. Implementation changes

Created:

- `engine/fefw-recomp/runtime/include/nxrt/aether_bar.h`
- `engine/fefw-recomp/runtime/src/aether/bar.cpp`
- `engine/fefw-recomp/runtime/tests/test_aether_bar.cpp`
- `engine/fefw-recomp/runtime/tests/gfx/test_gfx_bar.cpp`
- `engine/fefw-recomp/docs/AETHER_BAR.md`
- `AETHER_BAR_INTELLIGENCE_REPORT.md`

Modified:

- `engine/fefw-recomp/runtime/src/aether/aether_internal.h`
- `engine/fefw-recomp/runtime/src/aether/aether.cpp`
- `engine/fefw-recomp/runtime/include/nxrt/gfx.h`
- `engine/fefw-recomp/runtime/src/gfx/vk_device.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_gpu_internal.h`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_gpu.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_replay.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_pipeline.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_gpu_pool.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_astc_gpu.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_texprep.cpp`
- `engine/fefw-recomp/runtime/src/gfx/nvn/nvn_gpu_texture.cpp`
- `engine/fefw-recomp/runtime/src/gfx/scene.cpp`
- `engine/fefw-recomp/runtime/src/gfx/overlay.cpp`
- `engine/fefw-recomp/docs/AETHER.md`
- `engine/fefw-recomp/docs/AETHER_ARCHITECTURE.md`
- `engine/fefw-recomp/docs/AETHER_COMPATIBILITY.md`
- `engine/fefw-recomp/docs/AETHER_DEVELOPMENT.md`
- `engine/fefw-recomp/docs/AETHER_PERFORMANCE.md`

## 12. Tests and validation

Checked in this workspace:

- `cmake --build target/engine-build/nxrt-tests --target nxrt_tests -j 4`: exit 0.
- `target/engine-build/nxrt-tests/nxrt_tests aether_bar`: 7 passed, 0 failed, 0 skipped.
- `target/engine-build/nxrt-tests/nxrt_tests aether`: 10 passed, 0 failed, 0 skipped.
- `target/engine-build/nxrt-tests/nxrt_tests aether_bench`: 1 passed, 0 failed, 0 skipped.
- `cmake --build target/engine-build/game --target fefw -j 4`: exit 0.
- `fefw --list-gpus`: exit 0, listed AMD Radeon RX 7900 XT (RADV NAVI31), discrete, 21,458,059,264 bytes.
- Real headless BAR probe with empty temporary RomFS/ExeFS: `fefw --headless --romfs <temp> --exefs <temp>
  --max-seconds 1 --log <temp log>` created the Vulkan device, renderer, and NVN back end, logged BAR
  capability detection, then stopped with the expected missing `rtld` module error. It did not run game frames.
- Focused real-device test `runtime/tests/gfx/test_gfx_bar.cpp` (group `gfx_bar`): compiled and linked against the
  game build libraries with the test harness and run on the real headless device; 1 passed, 0 failed, 0 skipped.
  It verified detection, ReBAR truthfulness, `Upload` -> `direct-bar`, `UploadStatic` -> `host-system`, `Staging`
  -> `staging`, `Readback` -> `readback-host`, flush/invalidate counters, destroy/release lifetime, and Oracle
  pressure suppression/recovery through real VMA allocations. The `nxrt_gfx_tests` CMake target itself was not
  configured in the existing build directories (tests off in the game build); the test was compiled and linked
  manually against the same libraries, so Windows/CI build of that target remains to be checked.

BAR unit tests cover capability normalization, ReBAR truthfulness, direct limits and active budget, texture/
staging/readback/GPU-local selection, non-coherent/unified/undetected/missing-extension/heap-pressure fallbacks,
allocation and release lifetime, flush/invalidate/transfer counters, JSON/summary/notes, Oracle pressure
suppression and recovery, measured session rollback, and disabled/shutdown fallback. The `gfx_bar` test covers
the real VMA application path.

## 13. Actual hardware and runtime probe

Host: Linux x86_64, 16 logical CPUs, 8 physical CPUs, 31.3 GiB host RAM, AMD Radeon RX 7900 XT through Mesa
RADV NAVI31, Vulkan 1.4.363, driver 26.3.2, 20.0 GiB reported video heap (21,458,059,264 bytes).

Probe log excerpt:

```text
aether: BAR Intelligence: detected yes, CPU-visible VRAM capability yes (coherent yes, type 3),
host-visible yes, host-coherent yes, memory budget yes, PCI bus info yes, unified memory no,
direct limit 16384 KiB; ReBAR configuration not claimed
gfx: device ready: AMD Radeon RX 7900 XT (RADV NAVI31) ... headless
vk: host-visible buffer nvn upload: 8192 KiB in device-local memory (flags 0x7, AETHER direct-bar)
nvn.gpu: NVN back end up on AMD Radeon RX 7900 XT (RADV NAVI31)
```

With final-policy debug logging, 8 of the 36 per-slot `nvn upload` buffers (64 MiB total) were placed as
`AETHER direct-bar` in device-local memory and the remaining 28 (224 MiB) as `AETHER host-system` in system
memory, confirming the active direct budget in the real engine startup path. The focused `gfx_bar` device test
confirms the final strategy paths. This confirms capability detection and startup integration on this host; it
does not confirm a gameplay speedup or ReBAR firmware state.

## 14. Linux and Windows build/test results

| Platform | Build | Tests | Runtime probe |
| --- | --- | --- | --- |
| Linux x86_64 | `nxrt_tests` and full `fefw` built successfully | `aether_bar` 7/7, `aether` 10/10, `aether_bench` 1/1, `gfx_bar` 1/1 passed | Headless device/renderer/NVN probe reached BAR log and stopped at expected missing `rtld`; real-device `gfx_bar` test passed |
| Windows x86_64 | Not built (no Windows compiler/host used) | Not run | Not run |
| Windows ARM64 | Not built | Not run | Not run |

The Windows path uses the same shared BAR source and Vulkan calls, but Windows compilation, linking, and
driver behavior remain unverified. No Windows claim is made.

## 15. Regressions, limitations, and remaining work

- No regressions observed in focused builds or the existing `aether` test group.
- The full `nxrt_gfx_tests` CMake target was not configured in the existing build directories used here
  (`NXRT_BUILD_TESTS=OFF` in the graphics build). The new `tests/gfx/test_gfx_bar.cpp` was compiled, linked
  with the test harness against the game build libraries, and run successfully on the real headless device;
  the normal CMake target build of all gfx tests remains unverified here.
- Gameplay performance, upload latency, and frame-time effects were not measured. ReBAR-enabled versus
  ReBAR-disabled comparisons were not performed.
- Dynamic upload write timing is now collected in `nvn_replay.cpp` around host writes with the backing
  allocation strategy; real gameplay runs that exercise measured rollback behavior were not available here.
- The 64 MiB total active direct cap is confirmed by the policy test, the real-device `gfx_bar` test, and the
  final headless startup probe (8 slot upload buffers direct, 28 host-system).
- Windows, integrated GPU, handheld, NVIDIA, Intel, other AMD stacks, software Vulkan, and low-memory systems
  remain unvalidated for BAR behavior.
