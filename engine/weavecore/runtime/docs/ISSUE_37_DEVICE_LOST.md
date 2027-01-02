# Issue #37: a lost device stops the process

**Status:** implemented and tested. This document records behaviour, not a fix for the
long-session device loss itself.

## What happens on `VK_ERROR_DEVICE_LOST`

The engine does **not** recover from a lost Vulkan device, and it does not try to
present a frozen window while it decides what to do. Every wait, submit and present
on a lost device either fails or hangs, so `device_lost()`:

1. wins a one-shot latch (later callers sleep instead of writing a second report);
2. builds the report described below;
3. writes every line to the log as `E` and the whole text to `crash_report_path()`;
4. flushes the log and all stdio streams;
5. ends the process with **exit code 5** (`TerminateProcess` on Windows, `_Exit`
   elsewhere).

On Windows it deliberately uses `TerminateProcess` rather than a normal exit: DLL
detach runs driver threads on a device the driver has already removed, and that can
hang the shutdown. The cost is that no destructors run and no Vulkan object is
destroyed; there is nothing left to destroy on a lost device.

**There is no in-process recovery, device recreation, save-state, or automatic
restart.** A new process is the only recovery. The launcher sees exit code 5 and can
start the game again; the module does not pretend the lost device came back.

## Where the loss is detected

`engine/weavecore/runtime/src/gfx/vk_renderer.cpp`:

| Call site | Vulkan call |
|---|---|
| `vkWaitForFences (frame slot)` | the frame's fence never signals because the device is gone |
| `vkAcquireNextImageKHR` | image acquisition fails with `VK_ERROR_DEVICE_LOST` |
| `vkQueueSubmit2 (present)` / `(present stand-in)` | the presentation submission fails |
| `vkQueuePresentKHR` | presentation fails |

Each one calls the same `device_lost()`; there is no second policy.

## What the report contains

The text starts with the reason, the call site and the number of presented frames,
then adds:

- the GPU (vendor/device id, discrete or integrated, driver version, Vulkan version),
  window mode, swapchain size, image count, present mode, output encoding and how many
  swapchains were made;
- the current performance scene label, CPU stage breadcrumbs, the optional
  `VK_AMD_buffer_marker` state and last GPU marker (1 present start, 2 picture
  recorded, 3 frame generation recorded), and the recent submission ring
  (present, NVN batch/split/debug submits with frame/serial detail);
- `Video memory:`: budget, use and live use, or `budget unknown` without
  `VK_EXT_memory_budget`;
- the GPU/Vulkan object gauges that matter for a loss: `nvn.deferred_destroy`,
  `vk.memory_allocs`, `vk.memory_bytes`, `vk.images`, `vk.buffers`, `vk.pipelines`,
  `vk.descriptor_sets`, `vk.command_pools`, `vk.fences`, `vk.semaphores`,
  `vma.pressure_percent`, `vma.live_pressure_percent`;
- the memory snapshot (`diag_memory_snapshot.cpp`): working set and peak, private or
  pagefile commit, system RAM and commit, **every registered gauge**, VMA budget/use,
  the thread registry, the recent-file ring and the recent lifecycle events;
- the full thread dump with guest call stacks and the host call stack.

The hardening pass documented in `docs/HARDENING.md` adds the scene label,
recent submissions and breadcrumb fields without removing any existing field.

This is the evidence a #37 report needs: whether memory was climbing before the loss,
what the GPU budget looked like, and what the game had just opened. It does not by
itself prove a cause.

## Forcing the loss in a test

Two test entry points are declared in `include/nxrt/gfx.h`:

- `device_lost_report(where, result, frames)` returns the report text without
  terminating, so its contents can be asserted without a GPU.
- `device_lost_stop(where, result, frames)` runs the whole path, including the exit.

The **real detection path** is forced with an environment switch:

```
NXRT_GFX_FORCE_DEVICE_LOST=<presented frames>
```

After that many frames have been submitted, the frame-slot fence wait reports
`VK_ERROR_DEVICE_LOST`, and the normal handling takes over. `0` or unset disables it;
the value is read once per process, like the other environment switches.

The test is `nxrt_gfx_tests gfx_present.a_forced_device_lost_stops_the_process_and_reports_the_gauges`.
It starts the same executable as:

```
nxrt_gfx_tests --child gfx_forced_device_lost "<temp report path>"
```

with `NXRT_GFX_FORCE_DEVICE_LOST=20`. The child runs a 320x180 headless scene; the
parent asserts that the child exited with **5** (rather than returning normally) and
that the report names the loss, the presented frames, `vk.memory_bytes`, `vk.images`
and the VMA section. On a host without a Vulkan device the child returns 91 and the
parent skips.

## Bounded soak with memory and GPU gauges

`nxrt_gfx_tests gfx_present.bounded_soak_records_memory_and_gpu_gauges` runs 180
headless frames at 60 fps with the soak sampler enabled:

```ini
[diag]
soak_csv = <temp>.jsonl
soak_interval_s = 0.5
```

Each line is one JSON object: `t`, `frame`, `win_frames`, frame-time percentiles
(`ft_p50`, `ft_p99`, `ft_max`), `ws`, `private`, `private_fallback`, `peak_ws`,
`pagefile`, `handles`, `threads`, `gdi`, `user`, `cpu_ms`, and **every registered
gauge**: including `vk.memory_bytes` and `vk.images` while the device is alive.

The test bounds the run by frames and by sample count (at least 3, at most 20 lines),
then asserts the last line carries the process memory fields and the GPU gauges, and
that at least one sample saw a non-zero `vk.images`. That is a repeatable check that
the soak records what a long session needs; it is not a multi-hour stability run.

For a real long session, set the same two keys in `emblemweave.ini` (or
`NXRT_DIAG_SOAK_CSV` / `NXRT_DIAG_SOAK_INTERVAL_S`) and read the file with
`soak_report.py`. A device loss writes the final snapshot into the crash report even
when the soak file is not enabled.

## What is not claimed

- No automatic recovery, restart, or device recreation is implemented or planned in
  this change.
- This does not fix the long-session device loss reported in #37. It makes the
  failure explicit, testable and well-instrumented.
- The soak test is bounded to seconds and does not replace a multi-hour session on
  the reporter's hardware.

## Running the tests

```bat
cmake --build build --config Release --target nxrt_gfx_tests
build\Release\nxrt_gfx_tests.exe gfx_present
```

The whole `gfx_present` group also contains the existing swapchain-recreation soak
(700 frames, handle/private-byte growth bounds).
