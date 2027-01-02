# Performance

What the build does to make the game cheap to run, what was measured rather than assumed, and what was read from
other recompilation projects and deliberately not copied.

## Baseline (2027-01-01, pre-change)

[PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md) records the repeatable Windows and Linux performance and
profiling baseline measured on the working tree before engine changes: exact hardware, binaries, scenarios,
templates, commands, results and limitations. Machine-readable reports are in
[docs/evidence/performance/baseline-2027-01-01/](evidence/performance/baseline-2027-01-01/summary.json).

## Measured

| Change | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| `/OPT:REF /OPT:ICF` on the `weavecore.exe` link (`game-build/weavecore/CMakeLists.txt`) | 173,405,696 bytes | 168,420,352 bytes | Relink only (`cmake --build . --target weavecore`, 22 s), then a 50 s play run that presented frames and logged 55 fps lines. |
| SSE4.2 CRC-32C in the `.nx` readers (instead of the scalar table) | 0.48 GB/s | 9.91 GB/s | CRC microbenchmark, 64 MiB buffer, 32 passes per path on a test PC; both paths produced the same checksum. Single-threaded integrity-check rate, not a whole-game frame rate. |

`/DEBUG` leaves `/OPT:REF` and `/OPT:ICF` off unless they are named, and the recompiled code repeats the same small
helpers in every translation unit. Naming them folds those copies: 4.9 MB less to page in, and a smaller
instruction-cache footprint for the same code. It is a small win, measured rather than claimed.

The build also removes the `RCX*.tmp` scratch files lld leaves behind when a link is interrupted. One build folder had
eight of them, 1.2 GB in total, none of them ever read again.

## Deferred recording wake and frame-time accounting

A warm real-game run on native Linux showed two shared-engine measurement problems rather than a GPU limit:

- The deferred command-recording worker (`runtime/src/gfx/nvn/nvn_cmdq.cpp`) slept with `sleep_for(1 ms)` on Linux
  while `wake_worker()` notified unconditionally. The render thread waited ~2 ms per frame for the worker (122–132 ms/s
  waited across ~4,200 waits/10 s; worker busy 36–37 ms/s), even though the GPU work itself was small.
- The adaptive controller (`runtime/src/gfx/perf.cpp`) received only the present pass's GPU time (~0.03 ms) and
  treated the wall frame interval, including the 60 fps limiter's sleep, as CPU time. A capped, pacing-waiting frame
  therefore classified as CPU-bound and the game's own GPU work was invisible to it.

Changes:

- `nvn_cmdq.cpp`: the Linux worker now waits on the queue's C++20 atomic `pub.wait(t)`, guarded by a sequence-consistent
  `sleeping` flag; `wake_worker()` notifies only when the worker is sleeping; `Scope` uses `wake_worker()` on both
  platforms. `shutdown()` also changes `pub` to a sentinel and notifies, so a wake racing with wait arming cannot be lost;
  the worker checks `stop` before reading or processing the sentinel. The Windows `WaitOnAddress`/`WakeByAddressSingle`
  timeout and wake primitive are kept; the shutdown sentinel and worker stop checks are shared by both platforms.
- `nvn_gpu.cpp`: the two-timestamp query pool (top/bottom of each submission) is now created whenever the NVN back end
  is up and the queue family supports timestamps (`Device::timestamps_supported()`, positive `timestampPeriod`), not only
  for frame trace, `[prof] gpu_stats` or a soak; unsupported devices skip timestamp recording and report 0. When a slot
  retires, its timestamp delta is added to a controller-owned frame accumulator, separate from the optional `GpuStats`
  profiler state; the completed frame's sum is published atomically and `nxrt::nvn::game_frame_gpu_ms()`
  (`nxrt/nvn_backend.h`) exposes it. Because slots retire in queue order, the value lags the newest frame by a few
  frames. The `[prof] gpu_stats` logging, pass profiler and soak counters keep their existing switches.
- `perf.h`, `perf.cpp`, `overlay.cpp`: `perf::Sample` and `perf::Status` add `game_gpu_ms`, `present_gpu_ms` and
  `pacing_wait_ms`. `cpu_ms` is active CPU time (wall interval minus the clamp of the frame limiter's last wait);
  `gpu_ms` is total GPU time, computed in `perf` as `max(sample.gpu_ms, game_gpu_ms + present_gpu_ms)` so callers may
  provide either the breakdown or one total. Average FPS, percentiles and `frame_history_ms` stay wall-time intervals.
  `perf_status.json` gains the three additive fields; the F1 and launcher labels now say active CPU and total GPU, and
  snapshots that ignore unknown fields still load. `CONFIG.md` documents the field meanings.
- Tests: `gfx_perf` adds `pacing_wait_is_not_cpu_time` and `total_gpu_time_combines_game_and_present`, plus checks
  that the new JSON fields are present. `gfx_nvn_deferred` covers deferred recording and clean shutdown and adds
  `game_frame_gpu_time_is_published_when_slots_retire`, which retires slots over simulated frames and checks the
  published value and the zero result without a back end.

Measured on the real game with the installed launcher, using the same save (verified byte-identical before and after),
settings and scene: Arch Linux, kernel 7.3.8-arch1-1, AMD Ryzen 7 5700X3D, AMD Radeon RX 7900 XT (RADV, Mesa
26.3.1), 1280x720, FIFO vsync, `[perf] target_fps = 60`, scene Crowded. One warm steady run each (~70 s), baseline at
commit 638f41e1 (`b4909068…`) and after at commit 2b80e2d4 (`9e9a6a08…`; the final validated build `371e3f35…` keeps
the same waiting and recording path and adds the timestamp capability guard and split accumulator described above):

| Measurement | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| `nvn.cmdq` steady wait for the worker | 122.50–129.87 ms/s (about 2.0–2.16 ms/frame) | 10.59–11.37 ms/s (about 0.18–0.19 ms/frame) | six steady 10 s `nvn.cmdq: deferred recording` windows in `weavecore.log` per side (the startup window excluded); about 4,200 waits per 10 s in both |
| `nvn.cmdq` worker busy | 36.3–37.4 ms/s | 35.0–37.6 ms/s | same lines; the worker's own busy time is unchanged, the render thread's wait moved off its critical path |
| Replay time per frame | 8.1286 ms | 5.8746 ms | `replay_ms` in `perf_status.json` (render thread recording/submission phase); −2.25 ms (−27.7%); one warm run per side |
| Active CPU per frame | not split before (wall 16.6666 ms) | 6.9127 ms | wall minus limiter wait; `pacing_wait_ms` 9.7540 ms, and 6.9127 + 9.7540 = 16.6667 ms wall |
| Total GPU per frame | present pass only: 0.0289 ms | 4.7043 ms = 4.6740 game + 0.0303 present | new `game_gpu_ms` + `present_gpu_ms`; the old controller could not see the game submissions |
| Average FPS / 1% low | 60.0001 / 59.8291 fps | 59.9999 / 59.9411 fps | capped at 60 fps, so average FPS is not a useful headroom comparison |
| Frame-time p50 / p95 / p99 | 16.6664 / 16.6990 / 16.7143 ms | 16.6666 / 16.6764 / 16.6830 ms | wall intervals; one run per side, so the small p99/p95 differences are not claimed as a demonstrated win |
| Bottleneck classification | CPU-bound | No dominant bottleneck | 60 fps frame with 6.91 ms active CPU and 4.70 ms total GPU; before, the limiter sleep was counted and GPU was 0.03 ms |

The average frame rate is limited by the 60 fps cap on both sides, so no average-FPS improvement is claimed. The
repeated steady-window evidence is the `nvn.cmdq` wait drop (same record and wait counts, about 91% less wait); replay,
active CPU and GPU accounting come from one warm run per side and should be repeated interleaved on other hardware before
claiming more than that. The scene label `Crowded` describes the workload shape (replay-heavy) and is independent of the
bottleneck label; after the fix the scene remains replay-heavy while neither CPU nor GPU is near the 16.67 ms budget.
`gfx_perf` passes 10/10 and `gfx_nvn_deferred` passes 3/3 (repeated to check the shutdown wake path).
`gfx_nvn_scene_stress` remains unavailable in this environment because the installed game shader corpus lacks the Metroid
fixture shader blobs; no Windows build/run and no physical handheld run were done, so those paths remain unvalidated here.

## Submission allocations and a game-sourced frame-time graph

Two render-thread allocations were removed from the present path. `Renderer::end_frame` and
`nvn::gpu::flush_batch` each built a `std::vector<VkCommandBufferSubmitInfo>` for every `vkQueueSubmit2`, including
the normal single-frame case. Both now fill a 64-entry stack array and allocate only when a submission really has more
than 64 command buffers. The array is 2 KiB of stack in a function that already waits on the queue; it replaces a heap
allocation and a free per submit. This is a structural CPU-overhead reduction, not a frame-rate claim.

The adaptive controller's 30-frame refresh in `gfx/perf.cpp` used to allocate six vectors and walk them again for each
mean. It now uses one fixed 300-entry window, accumulates every mean in the same pass that copies the frame times, and
sorts only the frame-time window for the percentiles. The same refresh keeps the newest 120 times in presentation order.
`perf_status.json` publishes them as `frame_history_ms`; the launcher reads the field with a serde default so an older
runtime snapshot still loads, and the Performance page draws the runtime's samples instead of estimating a graph from
aggregates. The samples are wall time between presented frames; menu frames are excluded by the controller.

| Change | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| `nxrt_gfx_demo`, headless, 3840x2160, immediate, 120k frames | 15,614 fps median (11,337–16,623 over six runs) | 15,906 fps median (13,756–16,493 over six runs) | six alternating baseline/after runs on the same RX 7900 XT; the 1.9% median difference is inside the observed 11,337–16,623 fps run-to-run range, so no FPS improvement is claimed |
| Submit-info allocation per `vkQueueSubmit2` | one `std::vector` allocation and free | none for submissions of 64 or fewer command buffers | code-level; the demo has too few submissions to isolate the allocator |
| Controller refresh allocations | six vectors every 30 frames | none | `gfx_perf`; the controller tests cover the percentiles, lows, classification and history order |

`gfx_perf` (6/6), `gfx_fps_stats` (8/8), `gfx_pacing` (5/5), `gfx_present` (5/5), `gfx_present_policy` (9/9) and
`gfx_renderer_profiling` (4/4) pass. The full `nxrt_gfx_tests --all` run is 636 passed and 20 failed; the same 20
fail on the unmodified baseline in this environment (missing Vulkan validation layer, shader corpus and test INI), so
they are not regressions from these changes. `cargo test -p emblemweave` is 664 passed and 2 failed for the same reason as
before: both failures need the external `Trinity/shared` checkout.

No gameplay FPS number is claimed. The shipping replay path needs a game dump and its shader cache, neither of which is
present here; the demo is one draw per frame and cannot show a replay-submission win. The next useful measurement is the
`gfx_nvn_scene_stress` benchmark on a machine with the game shader cache.

## The launcher's caption and the frame counters

| Change | Before | After | How it was measured |
| --- | --- | --- | --- |
| Maximized launcher caption drag (`apps/emblemweave/src/platform.rs`) | 0 px of window movement through a 1.9 s drag on the caption: winit starts a move only for a restored borderless window, so a maximized launcher sat still until it was restored by hand | restores under the pointer 40 ms after the press, then tracks the cursor with 0 px lag | A scripted Win32 probe (`SetCursorPos` + `mouse_event`, `GetWindowRect` at every step) against the installed launcher; the same probe on the restored path measures 0 px lag and a first move after 36 ms |
| `Frames::stats()` (`apps/emblemweave/src/perf.rs`) | three copies of the last 900 frame times, each sorted, on every call the Diagnostics page and overview graph made | one copy, one sort, every number read from that order | `perf::tests`; the sort count is structural, not an FPS claim |
| `FpsStats::snapshot()` (`engine/weavecore/runtime/src/gfx/fps_stats.cpp`) | a fresh `std::vector` for up to 5 s of frames, allocated and filled every 250 ms while the counter is shown | the same buffer, kept per thread and refilled | `gfx_fps_stats` tests cover every number it reports; the allocation removal is not a gameplay FPS claim |
| F1 counter (`engine/weavecore/runtime/src/gfx/overlay.cpp`) | the most detailed view filled five lines into a four-float array | the array is sized for all five lines | code inspection; the fifth line only appears with frame generation on |

No gameplay FPS number is claimed: none of these changes was measured on the game with a capture.

## Borderless edges and the last caption slide

The previous caption fix stopped a maximized launcher sitting still, but the restore itself was still a window-manager
transition. `ShowWindow(SW_RESTORE)`, and later `SetWindowPlacement`, both animate the restore; the move loop
anchors on an intermediate frame, so the first pointer movement jumped the window (14 px with the intermediate
`SetWindowPlacement` build). The launcher now clears `WS_MAXIMIZE` and sets the rect with `SetWindowPos`
directly, which has no transition, and asks DWM to disable its transitions for the window. The borderless edges
start in `WM_NCHITTEST`, the same pass as the caption, instead of waiting for `ViewportCommand::BeginResize`
after the frame; Windows owns the sizing loop and the resize cursors. The caption band is measured from the
shell each frame instead of fixed at 270/330 px: at 1440 wide the old band covered the Game/Build/Tools chips
and the right-hand actions, so a press there could start a window move. The band is now the non-interactive
logo/title strip after the rail toggle and the empty strip between the chips and the right-hand actions.

| Change | Before | After | How it was measured |
| --- | --- | --- | --- |
| Maximized caption press | 182,182 -> 307,0 -> 321,0 -> 328,0 over ~50 ms with no pointer movement (the OS restore animation) | 301,0 1440x900 as the drag starts, with no transition frame | scripted Win32 probe, `GetWindowRect` with the launcher forced to the foreground |
| Caption hit-test band | 270-1110 px at 1440 wide, covering the chips and right actions | 44-240 px (logo/title) and 572-896 px (center) at 1440 wide; the rail toggle, the chips through x=568 and the right actions at 900-1432 are client | `WM_NCHITTEST` scan every 4 px at y=20 against the installed launcher |
| Dragging on from that same press | 14 px jump when the move loop anchored on an intermediate `SetWindowPlacement` frame | 0 px settled lag over 80 one-pixel steps | the same probe, 1 px steps with a 20 ms settle |
| Restored caption drag | an injected event of catch-up in the old probe | 0 px settled lag over 40 one-pixel steps, from the brand strip (x=100) and the center (x=700) | the same probe, 1 px steps with a 20 ms settle |
| Left and right borderless edges | `BeginResize` was sent after the frame that saw the press | 0-1 px settled lag; the left edge 300->200 grew the window 1440->1540 and stayed there; a second run 340->280 grew it 1440->1500; the right edge tracked to 1620 | the same probe, 1 px steps with a 20 ms settle |
| Resize cursors | egui set its own icon | Windows' hit-test cursors: WE on left/right, NS on top/bottom, NWSE/NESW on the corners | `GetCursorInfo` after moving the real pointer to each band |
| Hit-test codes | caption only | caption 2; left 10, right 11, top 12, bottom 15, top-left 13, bottom-right 17 | `WM_NCHITTEST` sent at each band |

A minimize/restore after a dragged restore came back at the same rect with the placement at normal (`showCmd` 1),
so clearing `WS_MAXIMIZE` did not leave a maximized placement behind.

The probe above uses synthetic Win32 input, so it measures the window manager's response, not a physical
mouse. The section below covers the released-drag test that found the remaining glide.

## An injected window-arrangement mod, not launcher interpolation

The remaining post-release glide was not in EmblemWeave. A caller stack captured in
`WM_WINDOWPOSCHANGING` during a controlled release named the mover:

```
USER32.dll <- COMCTL32.dll <- COMCTL32.dll <- slick-window-arrangement_1.0.2_229520.dll
<- COMCTL32.dll <- COMCTL32.dll <- USER32.dll <- USER32.dll <- USER32.dll <- ntdll.dll
```

That DLL is Windhawk's **Slick Window Arrangement 1.0.2**, injected into every process. Its
`WM_EXITSIZEMOVE` handler computes the release velocity and starts a 10 ms timer that calls `SetWindowPos` for up to
50 frames, which is exactly the observed glide. The launcher's own move is the native `DefWindowProc` loop; it does no
window-position interpolation. Reapplying `DwmSetWindowAttribute(DWMWA_TRANSITIONS_FORCEDISABLED)` to the visible
HWND and bypassing winit's dummy `WM_MOUSEMOVE` both left the glide in place, because neither is the mover.

`platform.rs` now registers the mod's own `Windhawk_Unsubclass_slick-window-arrangement` message and sends it to the
launcher HWND when `WM_ENTERSIZEMOVE` arrives. The mod removes only this window's subclass for that drag; Windows' native
move loop, `WS_THICKFRAME`, hit testing, restore path, DPI handling and Snap behavior are not replaced. If the mod is
absent, the message is an inert registered message.

| Measurement | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| Restored drag, post-release drift | `472 -> 487 -> 500 -> 511 -> 521 -> 535 -> 541 -> 554` over ~800 ms (82 px) | `862` at release and `862` through 800 ms (0 px) | Drag probe logs, `GetWindowRect` every 16–100 ms after the synthetic button-up |
| Short drag (`1,2,4,8` px) | not previously measured after release | window left follows each pointer step 1:1; `870` at release and `870` through 800 ms | Short-drag probe log, physical-mouse shield installed |
| Rapid drag (`5,25,80,180` px) | not previously measured after release | same 1:1 tracking; `1050` at release and `1050` through 800 ms | Rapid-drag probe log |
| Slow drag (40 steps of 4 px) | not previously measured after release | 1:1 tracking throughout; `1006` at release and `1006` through 800 ms | Slow-drag probe log, same fixed build |
| Maximized caption press | restore transition and post-release motion | first 2 px stay maximized; the 5 px sample restores under the pointer, then tracks 1:1; `206` at release and `206` through 800 ms | Maximize-press probe log |
| DWM transitions | `DwmSetWindowAttribute` result was not recorded | `hr=0x00000000 (success)` for `DWMWA_TRANSITIONS_FORCEDISABLED`, and `0x00000000` for the corner preference | Launcher runtime log written at install |
| Content versus HWND | n/a | a 240×28 client-relative top-bar crop before and after a 40 px drag had `mean_abs_rgb=0.00`, `0/6720` changed pixels while the HWND moved `206 -> 246` | screen capture with `CopyFromScreen`, same client-relative coordinates |

`DwmGetWindowAttribute` returns `0x80070057` for `DWMWA_TRANSITIONS_FORCEDISABLED` on this system; the probe reports
that query but it is not a useful success signal. The install log records the actual `DwmSetWindowAttribute` result.

The final runs used synthetic `SendInput` with a low-level hook that blocks physical pointer motion, not a physical
mouse. The short, rapid, slow and restored samples all tracked 1:1 at the sampled positions. A true Windows-arranged
state could not be produced in the test environment: `SnapAssist=0` and `IsWindowArranged` stayed false after the tested keyboard
and edge-drag attempts, so the snapped-state check remains unverified rather than passed. No launcher style or native
Snap handling was changed, but that is a code-preservation argument, not a snapped-state measurement.

No gameplay FPS number is claimed: these changes affect the launcher frame, not the engine.

## No redraws inside a window move

The launcher still felt slow to move on the reporter's Windows 11 machine even after the caption and arrangement
fixes (issue #59). Their observation made the mechanism visible: CPU rose while the window moved and fell when it
stopped.

On Windows, dragging a caption runs a modal move loop inside `DefWindowProc`. That loop dispatches `WM_PAINT`.
winit 0.30.13 answers each paint with `RedrawRequested`; eframe draws a frame on the same thread, and if egui asks
for another frame, winit's paint handler posts another `WM_PAINT` with `RedrawWindow(RDW_INTERNALPAINT)`. The loop
then follows the pointer only as fast as the launcher can draw, once per move step. This is
[winit#4708](https://github.com/rust-windowing/winit/issues/4708); an application that idles between events is
not affected, which is why the launcher only showed it during a drag and why a faster GPU did not remove it.

`platform.rs` already subclasses the launcher window for the native caption and edges. It now records that a
non-client press was on `HTCAPTION`, arms the guard when `WM_ENTERSIZEMOVE` follows, and sends `WM_PAINT` to
`DefWindowProcW` during that move. Windows validates the paint region, and DWM carries the last presented frame;
no frame is drawn and no next paint is posted. A press on an edge does not arm the guard, `WM_SIZING` clears it
again, and `WM_EXITSIZEMOVE` invalidates once so a window restored from maximized is repainted at its final size.
Live resizing keeps its frames.

| Measurement | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| Restored caption drag, launcher CPU | 2.484 s over 3.005 s (82.7% of one core) | 0.156 s over 3.002 s (5.2%) | Win32 drag probe, installed pre-fix build then rebuilt release, 1440x900, synthetic `SendInput` caption drag with 92–95 move steps over 3 s |
| Window following the pointer during that drag | 1:1, max sampled lag 0 px | 1:1, max sampled lag 0 px | `GetWindowRect` after every 20 ms drag step |
| Idle CPU before the drag | 0.141 s over 2.004 s (7.0%) | 0.172 s over 2.012 s (8.5%) | same probe, five seconds after the window settled; both builds are idle-reactive, the difference is run-to-run background work |

A second post-fix run measured 0.000 s of CPU over a 3.006 s drag; the residual in the table is background work,
not the move loop. A maximized caption press restored under the pointer and then dragged with 0 px sampled lag
(0.172 s over 3.031 s, 5.7%), and a right-edge resize grew the window 1200 -> 1280 px, so live resizing still
paints.

The probe is a scripted Win32 drag, not a physical mouse, and it ran on a test PC with a discrete NVIDIA
GPU, not the reporter's machine. No claim is made for their frame rate. The mechanism removed here is one frame per
`WM_PAINT` in the OS move loop, independent of the renderer, so it applies to the same winit code on any GPU.

A first probe run pressed 6 px below the window top: that is the `HTTOP` resize band, not the caption, so it
armed a resize and measured 103.6% CPU with the guard correct. The probe now starts at least 15 px below the top;
the table uses only the runs whose rect tracked the cursor.

No gameplay FPS number is claimed: these changes affect the launcher frame, not the engine.

## The interface's own per-frame cost

With the move loop fixed, the launcher still cost most of a core while the pointer moved across it. A temporary
probe that timed each part of `update` (top bar, status strip, rail, page, overlays) put the page at 14.3 ms and
each 40-pixel strip at about 2 ms, for a 20.6 ms frame at 61 frames a second: layout work, not the GPU. Two of
those costs were filesystem calls disguised as getters.

`engine::root()` (through `engine::ready()`) read `engine.txt`, walked the executable's ancestors and stat-ed a
dozen candidate folders. `platform::data_root()` (through `Config::dir()` and `run_dir()`) called `current_exe`
and then *listed* the launcher's folder to look for `portable.txt`. Both were called several times per frame by
the top bar's build chip, the status strip's readiness line and the Overview, so every redraw repeated the same
forty-odd filesystem operations. Each answer is now resolved once per process and invalidated when it can
change (`remember_root` after picking a checkout, `set_portable` after switching storage).

The rest of the frame was redundant work:

* `widgets::tracked` laid out **every character separately** to add letter spacing. It is now one `LayoutJob`
  with `extra_letter_spacing`, shaped and cached once per label.
* `widgets::backdrop` rebuilt a 400-vertex radial mesh (and, for Arcade, over a thousand grid lines) every
  frame. The finished shape is cached per size and colourway.
* The Log page rebuilt its filtered row list (up to 50,000 lines, with a lower-case copy of each while
  searching) on every frame. It is rebuilt only when new lines arrive or a filter changes.
* The Controls page asked for a frame every 20 ms for a still picture; it now follows the pad at 4 frames a
  second and only speeds up while a binding is being captured. The Cheats page asks for nothing unless a game is
  attached, and the About marquee runs at 20 rather than 30 frames a second.
* egui asks for the next frame as soon as a hover animation is live. With no vsync that ran the window at 151
  frames a second (the monitor is 144 Hz) for an interface with nothing to show between 60 and 144. `update` now
  sleeps out the rest of a 16 ms interval. A frame that already took longer is never delayed further.

| Measurement (1440x900) | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| Pointer sweep across the Overview, launcher CPU | 97.3% of one core | 15.9% and 24.9% in two runs | Launcher CPU probe, 6 s of `SendInput` moves on a 25 ms step around the page center |
| Time to build one frame of UI | 20.6 ms | 2.7 ms | same probe's temporary per-section instrumentation, 370 then 908 frames |
| Game Log idle, no game running | 52.8% | 0.0% | `-Page Log`, 6 s with no pointer movement |
| Game Log after a sweep settles | 29.2% | 0.0% | 4 s after the sweep, tooltips gone |
| Game Log pointer sweep | 98.6% | 22.3% | same sweep as the Overview row |
| Windows drawn per second during the sweep | 61 | 49 | frames counted by the probe; the 16 ms cap plus the monitor's vsync grid settles just under 60 |

Idle CPU with nothing animating was already 0% once the start-up tool check finished, before and after: these changes
affect the cost of drawing, not the decision to stop drawing. The two sweep figures for the Overview are the same
binary measured twice; the spread is background work (the build-tool check running at start-up), and both are far
below the 97% before it. The 49 frames a second figure is the deliberate trade for that: hover transitions still
run well above the rate at which a 0.18 s fade can look stepped.

No GPU-side claim is made. The probe measures the launcher's process CPU time, not frame presentation, and it ran
on a test PC, not the reporter's machine.

## The Yenilume typefaces and a softer surface

The launcher's type came from whichever Segoe UI a machine had. It now carries its own pair, the one the xiØN
front end (Yenilume) sets its pages in: **Baloo 2** for display (titles, the wordmark, card values) and
**Nunito** for everything read at length. Both are bundled as TrueType (converted from the Google Fonts release),
SIL Open Font License 1.1, with `OFL.txt` beside them; Segoe stays behind them for glyphs neither face carries, and
Chinese and Japanese keep their own fallback chain. The look no longer depends on the machine.

With the new faces came the rest of that design language: card corners at 18 px and controls at 11 px instead of
16 and 10 (Yenilume's panels use 28 px; a desktop window reads better a step tighter), the product name set in
Baloo 2 rather than spaced capitals, and page and dialog titles given the slight negative tracking the site uses
so a heading reads as one phrase. Body text moved up half a point, because Nunito runs smaller than Segoe at the
same size.

The result was checked in the launcher's own `--screenshot` output at 1440x900, on the Overview, Appearance and
Controls pages. Nothing was checked at another DPI or in another language; the bundled faces carry Latin, Latin
Extended and Cyrillic, and the CJK and symbol fallbacks are the system's as before.

## The adaptive controller and the XiØN interface

The controller (`runtime/src/gfx/perf.cpp`) is a measurement and policy layer over systems that already existed. It
classifies CPU, GPU, VRAM, streaming, shader, scheduling and synchronization pressure from a 300-frame ring, reports
P50/P95/P99 and both lows, selects a workload-shaped scene profile, and writes a once-a-second `perf_status.json`
for the launcher. The only visual setting it changes live is a sampler LOD offset (`lod_bias_auto`), and only when
Adaptive texture detail is explicitly enabled. It never rewrites the user's `[nvn] lod_bias`; disabling the switch
releases the offset to zero.

The optimization controls are mappings onto working subsystems, not duplicates: `tex_prep`/`tex_prep_threads`/
`tex_prep_mb` (background texture preparation), `staging_ring_mb` (reusable upload ring), `pool_upload_ms` (per-frame
upload budget), `residency`/`residency_percent` (VRAM demotion), `lean_draws`, `prewarm`/`prewarm_threads` and
`gpl`/`gpl_threads` (pipeline work), and `[perf]` (controller policy). The F1 menu and launcher share the same keys.

| Area | Result | Evidence |
| --- | --- | --- |
| Controller measurement | 300-frame ring; P50/P95/P99, 1 % and 0.1 % lows, CPU/GPU/upload/replay split, bottleneck and scene classification | `gfx_perf` tests: percentiles, every bottleneck class, scene override, mip-offset rise/release, manual and menu hold |
| Mip-bias action | applied only under GPU/VRAM pressure, stepped, capped, released when pressure ends | `gfx_perf` tests read both the controller status and `gfx::tuning().lod_bias_auto` |
| Launcher/F1 mapping | one key map (`src/performance.rs`), adopted back from `emblemweave.ini` | launcher tests cover keys, labels and clamping; engine tests cover the write/adopt path |
| ReShade overlay | supported `[STYLE]` custom style only (`StyleIndex=4`, `Col*` keys), with a `.xion-backup` | inspected ReShade's `runtime_gui.cpp` style switch; no binary modification |
| XiØN UI | shared `nxrt/ui_theme.h`; Sora ships as the Latin face; F1 has 9 tabs and all native overlays use the same tokens | runtime targets compile; visual inspection through the game was **not** performed |

**No gameplay FPS improvement is claimed.** The controller's effect is conditional by design, and no
representative scene capture (crowded city, village, colosseum, combat, dungeon, cinematic, transitions) was run here.
The correct A/B procedure is the one below: same scene, alternating windows, `[perf] adaptive_mip` on and off, with
the reported 1 % low and P99 as the primary numbers. Until those runs exist, the controller is infrastructure and
visibility, not a promised speedup.

Geometry LOD, GPU occlusion culling, adaptive shadow/effect resizing, dynamic resolution, GPU-driven indirect draws
and object batching are marked unsupported in the F1/launcher pages. The game chooses render targets, shadow maps
and scene traversal before the replay path can see a draw; changing them live would be a renderer rewrite. Dynamic
resolution remains a start-up render-scale choice, distinct from the upscaler.

## What the engine already does

These are in `engine/weavecore/runtime` and are on by default; `runtime/docs/CONFIG.md` has every key.

- **Pipeline prewarm.** Pipelines met at a draw are recorded in `pipeline_keys.bin`; the next start builds them on
  worker threads before the draw asks (`prewarm_threads`).
- **Graphics pipeline library.** A draw whose pipeline is still building gets a fast-linked one from separately
  compiled parts; a background thread replaces it with the whole pipeline and the next lookup swaps it in
  (`gpl`, `gpl_upgrade`).
- **Pipeline cache.** `pipeline_cache.bin`, written while new pipelines appear and at shutdown, with the save and the
  compiles taking turns rather than blocking the render thread (`pipeline_cache`, `pipeline_cache_lock`).
- **Frame limiter on a high-resolution waitable timer**, not `timeBeginPeriod` plus `Sleep(1)`.
- **Compile threads below idle and in Windows efficiency mode**, so a burst of shader work does not take the fast
  cores from the game (`compile_priority`, `compile_eco`).
- **Pool mirrors** for buffers on a discrete GPU: the log's `nvn.pool: pool mirrors` line reports how much is mirrored
  and how many binds were served from the copy.
- **Per-program derived state.** The stage-set to pipeline-layout lookup has a direct-mapped cache, and each layout's
  alpha-test/HDR variant and whether its shaders write storage are worked out once, not on every draw (`layout_cache`,
  `alpha_cache`, `ProgLayout::writes_storage`).

## Read from NX2navi, and what happened to it

[NX2navi](https://github.com/tangerineturtle1/NX2navi) is another Switch→PC static recompilation, for *Ocarina of
Time*. Its source is public to read, but its additions are **all rights reserved**: `LICENSE-ADDITIONS` says no part of
them may be copied or published without written permission, and it is not compatible with this project's GPL-3.0. So
nothing was copied. What follows is what its own log and documentation show it doing, compared with this engine, and
whether the idea is worth pursuing here independently.

| Technique | NX2navi | This engine | Verdict |
| --- | --- | --- | --- |
| Pipeline library with a fast-linked stand-in, replaced in the background | yes | yes: `gpl`, `gpl_upgrade` (`whole` or `lto`) | Already here, with a measurement switch (`gpl_ab`) to compare. |
| Prewarm from a recorded key file | yes | yes: `pipeline_keys.bin`, `prewarm_threads` | Already here. |
| Pipeline cache that survives a translator change | carries translations from the previous translator | shader cache is keyed per translator identity | Worth checking: a translator update currently costs a fresh compile of everything. This is the most useful idea on the list. |
| A new VMA block allocated ahead of time on a background thread (`VRAM_HEADROOM`) | yes | no | Candidate, but it must be measured: an extra block is memory held away from the game. The engine's own `tools/perf` scripts can compare a run with it on and off. |
| `SignedZeroInfNanPreserve` on every stage | yes | no | Candidate, and a correctness question before a speed one: if the translated SPIR-V assumes IEEE denormals, preserving them can be *slower* and more correct. Test against the shader corpus, not by feel. |
| GPU breadcrumbs (`VK_AMD_buffer_marker`) | yes, on by default | yes, on by default (`[gfx] breadcrumbs`, when the device offers the extension; CPU stage breadcrumbs otherwise) | Diagnostics, not speed: present command-buffer markers 1/2/3 go into the device-lost report with scene label and recent submissions. See `runtime/docs/HARDENING.md`. Hardware device-loss runs were not done. |
| Mesh shaders, per-draw fragment shading rate | yes | no | Not applicable: those are properties of NX2navi's own renderer, not of the NVN draws this engine replays. |
| 1 ms timer kept while the window is not in front | yes | high-resolution waitable timer, no `timeBeginPeriod` | Equivalent result, better mechanism. Nothing to do. |

## Reproducing a number

1. Build the game, then run it for a fixed time and capture the engine log (`NXRT_GFX_LOG_FPS=1` gives one line per
   second with the presented rate).
2. For a link-only comparison, change the link flags and rebuild the `weavecore` target; only the link reruns.
3. `runtime/scripts/prof/prof_run.py` runs the executable with a frame cap, a duration and a tag, and writes what the
   run reported. `tools/perf` holds the report scripts.

A change is only recorded above once a run has produced the number.

## Graphics enhancement cost and measurement limits

The native picture pass is one full-screen fragment shader in the existing output path; when every control is neutral and
`effect = none`, the pass is skipped. The new controls (temperature, tint, vibrance, sharpen) and effects (Retro CRT,
Game Boy) add fragment work only when enabled, and HDR scene output ignores the native effects. No frame-time measurement
of the new profiling in a real game window was made in this environment, so no millisecond or percentage cost is claimed here.

To measure it on real hardware, use the existing frame-time capture route with a neutral profile as the A/B baseline and
the effect or controls enabled on the other run, at more than one resolution. `nxp.graphics` reports the host's recent
presented-frame average, worst, FPS and 1 % low when a host serves it; GPU time is not exposed and remains 0. No GPU
utilisation or VRAM figure is reported by `nxp.graphics` yet, and no launcher benchmark table is filled from synthetic
tests.

## Audio queue pacing and reliability diagnostics

### What the pipeline does

The game uses `audren` voices. The renderer's DSP worker thread mixes one command list per session every 5 ms into a
PCM16 frame and `HostAudioDevice` passes it to the active host sink: XAudio2 on Windows, SDL3 on Linux (PipeWire,
PulseAudio or ALSA). Both sinks expose a device clock, so `AudioProcessor::Wait` keeps a safety queue on the device
instead of pacing by the host clock. `audout` streams, used by simple applications or mods, write to the same host
sink; the game's retail logs open only `audren` (`sinks 1`), so the shared sink does not affect the reported dialogue path.
The shared sink remains a known limitation for software that opens both services at once.

Before these changes the renderer's manager worker thread kept a fixed 40 ms queue and polled it with `sleep_for(1 ms)` until
it fell to the target. That meant up to 200 wakeups a second, a fixed margin that could be consumed whole by a CPU stall
(first-run shader compilation, asset loading, a busy cutscene), and no automatic recovery margin. The SDL3 sink counted an underrun only
when renderer/UI code happened to poll `queued_frames()` while the queue was empty, so a device starvation could be
missed between polls. No audio telemetry reached `perf_status.json` or the launcher's diagnostic report.

### Changes

- `AudioQueuePacing` (new, `runtime/src/services/audren/Dsp/AudioQueuePacing.h`) keeps the 40 ms base target, raises it
  in 20 ms steps up to 80 ms when the sink reports an underrun, and lowers it 5 ms per clean 30 s. `AudioProcessor`
  logs the underrun and the new target, computes each wait from the queue level instead of polling every millisecond,
  and records slow DSP frames (count and longest, over 15 ms) in the stop log and the process-wide audio snapshot.
- `SdlSink` installs SDL's stream get callback and counts one underrun per dry stretch on SDL's own audio thread using
  atomics only (no lock shared with `write()`). The old polling check was removed; queue high/low watermarks remain.
- `HostAudioDevice` exposes the sink's underrun count to the renderer; `nxrt::audio::snapshot()` provides a copy of
  the sink name, counters and current queue for the once-a-second status file.
- `perf_status.json` now includes `audio_sink`, `audio_sample_rate`, `audio_underruns`, `audio_dropped_frames`,
  `audio_queue_ms`, `audio_queue_low_ms`, `audio_queue_peak_ms`, `audio_slow_dsp_frames` and
  `audio_longest_dsp_ms`. Play mode flushes a final snapshot when it stops or exits, so a slow DSP frame in the last
  second before exit is kept. The Performance page shows the live values; the Diagnostics page keeps showing the
  last run's snapshot after exit, marked `Game runtime (last run)`. Both diagnostic reports include audio settings
  and the audio queue, underrun, drop and slow-DSP state. Reports and the bundle's `report.txt` use the live
  snapshot while the game runs, then the last snapshot left in the run folder after it exits; zip bundles include
  `perf_status.json`. Older snapshots still load because the launcher fields have serde defaults.
- Profiles gain a **Quality** setting: 60 fps cap, native 1.0× render scale, upscaling off, High texture quality and
  sharpening, 100% scene scale. It changes real graphics/performance keys and keeps the restore snapshot path.
- Regression tests: `gfx_limiter` gains a 30 fps rate case; `audio_pacing` covers target raise/decay, wait math,
  the shortened test decay window and DSP telemetry; `svc_audren_sys` drives a real renderer against the paced sink
  for 1.2 s and prints CPU time, underruns and queue margin. One case forces a real paced-sink underrun and checks
  that the queue target rises from 40 to 60 ms, holds a larger queue and decays back to 40 ms. A second case repeats
  forced underruns to the 80 ms ceiling; at the ceiling it checks a queue margin above 75 ms, forces one more real
  underrun and checks that the target stays at 80 ms for a fresh clean window and the queue refills to the same
  margin, then checks decay back to 40 ms (the tests shorten the clean window; `audio_pacing` covers the 30 s
  default and the ceiling rule). `svc_audio_sdl` (ALSA null CTest entry) checks that the SDL callback counts a dry
  stream; `gfx_perf` checks the status JSON audio fields, including slow DSP frames and longest DSP time;
  `audren_host_device` checks the underrun counter is exposed.

### Measurements

| Measurement | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| Paced renderer, 1.2 s, process CPU | 9.0 ms (one run) | 6.8 ms median of 3 runs (6.0, 6.8, 7.3) | `nxrt_tests svc_audren_sys` (`paced_renderer_holds_queue_without_underruns`), release build; includes the test thread and simulated sink, not gameplay |
| Paced renderer queue low watermark | 37.3 ms | 39.7 ms median of 3 runs (39.9, 39.6, 39.7) | release build; underruns 0 in all runs |
| Frame limiter 30 fps, 90 frames | not covered | 29.9994 fps, P99 deviation 0.058 ms, max interval 33.392 ms | `nxrt_gfx_tests gfx_limiter` (new `rate_30fps` case) |
| Frame limiter 60/120/240 fps | passed | passed | same group, 13/13 passed; 60 fps P99 deviation 0.015 ms in the after run |

These numbers are synthetic pacing checks. No game dump, Windows machine, NVIDIA or Intel GPU, or real audio device was
available here, so no in-game dialogue crackle reproduction, no Windows driver measurement and no earlier-engine frame-rate
comparison could be run. The existing `tools/perf/scene_bench.py` route remains the tool for a real comparison on a
machine with the game dump and save; it must be run on both engines with the same scene, resolution, settings and cap.
The Windows audio thread boost (MMCSS Pro Audio) and XAudio2 underrun callback were not changed or measured on Windows.

## Second-generation audit: usage-driven prewarm, hysteresis, advisor, regression compare

This section reviews the work above after the fact and records the next round. It separates what was built and
tested from what was not measured.

### What the audit had to work with

- The only real-game performance snapshot available in this workspace was `perf_status.json` from a 2026-12-23
  run of an older build (`H:/game-dump`, Radeon RX 7900 XT): 60.0001 average fps, total GPU 2.805 ms (game
  2.771 + present 0.034), active CPU 3.138 ms, pacing wait 13.53 ms, VRAM 20% of budget, TAAU 960x540 to
  1920x1080, class "No dominant bottleneck". It was not produced by the changes below and was not re-run.
- No new in-game run was made for this round on Windows or Linux. The evidence for the changes below is focused
  unit tests (`gfx_perf`, `gfx_nvn_cache_lifecycle`, launcher `performance::tests`, `test_scene_bench.py`).
  No frame-rate, latency or VRAM delta is claimed from those tests.

### Remaining bottlenecks the audit found

- **No GPU bottleneck to attack in the one snapshot.** 2.8 ms of GPU work in a 16.7 ms frame does not justify a
  render-graph rewrite, GPU-driven culling or indirect drawing: the NVN replay path has no per-object LOD hook,
  hierarchy/visibility pass or indirect submission path, and there is no measured draw-submission cost to justify
  building one. A profiler capture from a heavier scene is the prerequisite.
- **CPU cost is mostly outside the renderer's submission path.** The snapshot shows 3.1 ms active CPU and
  13.5 ms pacing wait; nothing in the replay path is the limiter. Batching and draw management stay as they are
  until a scenario measures otherwise.
- **Shader/pipeline preparation had no cross-session memory.** The prewarm queue sorted by first-use order or by
  live request counts, but a new session started cold and sorted on every presented frame while pressure lasted.
- **Adaptive adjustments were frame-counted and had no release hold.** A 15-frame interval changed with frame
  rate, and the mip offset could move back down on a single quiet refresh, which risks visible pumping.
- **The controller snapshot did not distinguish generated frames** and had no absolute VRAM figures, so the
  launcher could not show native, generated and displayed FPS separately or VRAM use against budget.
- **Regressions were compared by eye.** `scene_bench.py` could produce reports but not compare two with noise
  tolerances.
- **Disabling `[nvn] gpl` without a device reached into `device()`** while initialising, which crashed the new
  no-GPU prewarm test. Fixed in `nvn_gpl.cpp` (config off returns before any device call).

### Completed in this round

| Area | Change | Evidence |
| --- | --- | --- |
| Pipeline usage database | `[nvn] pipeline_usage` (default `auto`, `<pipeline_keys>.usage.bin`): 16-byte records (digest, count, age), bounded to 65536 entries (1 MiB), loaded before the boot queue sort, saved every 10 s after changes and at shutdown via tmp+rename, corrupt/foreign files ignored. The boot queue now sorts by requests x recency; untouched keys keep first-use order. | `gfx_nvn_cache_lifecycle` 4/4 passed, including persistence across a simulated restart, corrupt-file fallback and save-tmp cleanup. No in-game prewarm timing measured. |
| Throttled prewarm re-sort | The live sort now runs at most once per 60 presented frames, only when a draw asked for a key since the last sort, and reuses one scratch vector; previously it allocated and sorted on every present. | Same group; queue-order checks cover the interval and the reorder. Not a frame-time measurement. |
| Controller hysteresis | `perf.adjust_interval_ms` (500 ms, 100..5000) and `perf.release_hold_ms` (2000 ms, 0..10000) use wall time. Raise steps need the interval under pressure; release steps wait for the hold and then need the interval between steps. Existing defaults are clamped and logged. | `gfx_perf` 12/12 passed; new `adjust_interval_and_release_hold_use_wall_time` covers pressure shorter than the interval, the hold and a release. The existing release test now feeds a longer cool window (the 5 s classification ring decays, then the hold, then release steps). |
| Frame-generation and VRAM telemetry | One throttled `video_memory_snapshot()` (usage bytes, budget bytes, raw percent, live percent; at most one VMA query per 250 ms) now feeds the overlay, controller, residency code and diagnostics instead of per-frame queries; `vram_percent` and the byte figures come from the same sample. `perf_status.json` gains `vram_used_mb`, `vram_budget_mb`, `frame_gen_ratio`, `displayed_fps`, `adjust_interval_ms`, `release_hold_ms`. `avg_fps` stays rendered FPS; generated FPS is displayed minus rendered. The launcher shows VRAM use/budget, the game/present GPU split, and Rendered/Generated/Displayed pills only when frame generation is active (`ratio > 1.05`). | `gfx_perf` checks the JSON keys and single `avg_fps`; launcher tests cover the ratio math and old snapshots without the fields (serde defaults). Launcher UI was compiled by the test build but not viewed interactively. |
| Performance advisor | Launcher Performance page: recommendations derived only from the live snapshot and current policy (GPU/VRAM pressure -> adaptive texture detail; VRAM pressure + residency on -> lower threshold by 10 points, floor 50%; CPU-bound -> lean draws / background texture prep; Streaming -> texture prep or +2 ms upload budget capped at 12 ms; shader backlog -> prewarm, then GPL; spikes -> stability optimizer). Each shows its live numbers, the exact change and a "Measured" or "Likely" confidence. Manual mode is named in the adaptive-detail change text and Apply switches it to Automatic, because Manual never actuates; a zero mip ceiling suppresses that suggestion. Nothing applies without pressing Apply; one backup of the previous Performance settings enables Restore. | Launcher `performance::tests`: 9 passed, including evidence text, confidence, apply effects, floors/caps and healthy-snapshot emptiness. UI clicks were not exercised. |
| Regression comparison | `scene_bench.py compare --baseline A --candidate B [--tolerances file] [--json-out] [--md-out] [--no-fail]`: compares 13 metrics; non-finite values (NaN, infinity) count as missing, never as an improvement (mean FPS, 1% and 0.1% lows, P50/P99 frame time, render-thread P99, renderer CPU and replay per frame, `nvn.rstats` replay, GPU ms, VRAM total and GPU peak, pipeline cache hit rate). Default tolerance is percent of baseline plus an absolute floor; overridable per metric or by `default`; missing metrics do not fail; exits 1 on a regression and 2 on bad input. | `python -m unittest discover engine/weavecore/tools/perf -p 'test_scene_bench.py'`: 7 tests passed (noise, regression, improvement, tolerance override, missing data, JSON/Markdown output, exit codes). No real capture pair was available to compare. |

### Not done, and why

- **Live dynamic internal resolution**: render targets, the upscaler and the scene size are fixed at start-up;
  changing them live is not safe in this renderer, so it remains a start-up setting and is not exposed as an
  adaptive control. Only the sampler mip offset moves live.
- **GPU-driven culling / indirect draws, object batching, shadow or effects resizing**: no such path exists in
  the replay renderer and no measurement shows a benefit worth the risk.
- **Render graph rewrite, descriptor/pipeline-layout rework**: the one snapshot shows no GPU pressure; rewriting
  without a profile would risk correctness and mod compatibility.
- **Recompiler PGO / block specialisation**: not started; no safe profile-collection path was established, and
  the recompiler's generated code and hook/patch machinery were left untouched.
- **Asset prefetch prediction beyond the existing texture preparation**: not added; the existing stand-in/tex_prep
  path remains conservative under memory pressure and no measured loading stall justified a predictive system.
- **Frame generation changes**: vendor paths (DLSS-G / FSR3) are unchanged; this round only reports rendered,
  generated and displayed FPS separately.
- **Linux and long-session runs**: not run in this round. The changes use shared runtime code only; no
  Windows-specific assumption was added.

### Recommended next steps

1. Run `scene_bench.py capture` twice on the same route and GPU (warm cache) and use `compare` with the default
   tolerances to get a real noise floor before changing renderer code; repeat on Linux.
2. Capture a heavier combat/crowded scene with `nvn.rstats` and `nvn.gpustats` to see whether draw submission or
   upload work is the next real CPU limit before considering batching or a visibility pass.
3. Compare prewarm build counts and first-minute hitches with and without `pipeline_usage` across 3-5 launches.
4. Re-run the 30-minute stability check with scene changes and cache invalidation once a build with these changes
   is installed and played; verify `pipeline_keys.usage.bin` growth stops at the key count and stays bounded.
5. If dynamic resolution becomes a requirement, design it around the fixed-size render targets and upscaler
   contract first; do not expose it as a live switch until the renderer can recreate targets safely.
## Measurement round, 2026-12-27: real-game profile, warm-cache GPL A/B, pipeline-digest fast slot, stale pack cleanup

This round measured the real game through `scene_bench.py capture` and changed two things the profile and cache
inspection justified. All runs are from one Windows machine; no Linux run exists.

### Environment and method

- Windows PC, AMD Radeon RX 7900 XT (driver 32.0.32031.5009, `amdvlk64.dll`), 16 logical processors, 180 Hz
  display, shared background load (machine busy 31-47% of 16 processors during runs).
- `weavecore.exe` built from this tree in Release (`D:/EmblemWeave-dev/tmp/ew-perf-build/weavecore.exe`).
- Route `hub.nxs`: `@sleep 32000`, `@log BENCH start`, `@sleep 60000`, `@log BENCH end`, `@pass`. Window
  1920x1080, `[fortunesweave] fps60=1 fps120=1` (cap 120), `[perf] target_fps=179`, present mode immediate, 4 images,
  frozen save (27 files), `[nvn] prewarm=1 gpl=1 compile_priority=below compile_eco=1 lean_draws=1`, sampler at
  200 Hz (`NXRT_PROF_SAMPLE_HZ=200`). Warm pipeline cache and keys were copied from `work/bench/base-current`
  (cache 39,341,248 bytes, 1763 keys).
- Frame statistics cover the 60 s bench window (`frame.*` in `benchmark.json`); GPU statistics cover 250 ms
  windows (`gpu.*`). The scene inside the fixed route is not identical across runs: draws per frame in the 60 s
  window ranged 478-764 with the same save. Treat frame-rate deltas as indicative; sampler counts and
  `nvn.rstats` per-draw costs are the direct evidence for the code change. Report fields computed from
  `renderer.csv` (`cpu.renderer.*`, `vram.*`, `pipeline_cache.hits/misses/created`) in the original reports did
  not cover the bench window because of a selector defect described in the noise-floor section. The
  `base-current` and `opt-r2` reports were re-reported with the fixed selector; corrected values are used below
  and the comparison is recorded after the `opt-r2` table. The `ab-nogpl` and `ab-gpl` reports were not
  re-reported, and any old-selector renderer fields for them are not used.

### Baseline: `base-current` (old binary, partial 17 MB cache, 60 s window 37.45-97.45 s)

| Metric | Value |
| --- | --- |
| Mean / 1% low / 0.1% low | 119.117 fps / 67.53 / 16.426 |
| Frame p50 / p95 / p99 / p99.9 / max | 8.333 / 8.334 / 8.452 / 13.226 / 191.962 ms |
| GPU avg / p99 / max, draws/frame | 2.829 / 3.41 / 9.91 ms, 761.5 |
| VRAM last (host-visible), allocations | 4757.6 MB (2006.7 MB), 81 |
| Pipeline cache | loaded 17,073,745 B in 40.8 ms (log) |
| Prewarm | 1763 keys built in about 90 s, 0 draws waited; 386 keys used by draws |
| GPL | 2284 parts built in 68,758 ms on workers; 1 pipeline linked |
| CPU budget (10 s windows) | process 238-357% of one core |
| `nvn.rstats` (30 frames) | replay 2.55 ms/frame = draw setup 1.78 + call 0.06 + out 0.15 + dispatch 0.21 + rest 0.35; 637 draws/frame; sets 1.12, pipe 0.55, prep 0.36, vb 0.24, out 0.23 us/draw |

Sampler (`samples-report.txt`, 200 Hz): `nvn-render` self top entries were `ntdll.dll!+0x6e000` 898 (frame-limiter
timer wait inside present), `do_sync` 627, `FrameLimiter::Impl::wait_until` 500, `run_list` 539,
`build_set_impl` 508, `mirror_begin_submit` 503, `begin_draw` 423, `digest_of` 269 (3.0% of render self),
`resolve_read` 188, `resolve_in_pool` 139, `note_gpu_write` 126, `out_cache_snap_fill` 95, `rec_of` 84 (0.9%).
Inclusive samples in the pipeline key path on `nvn-render`: `graphics_pipeline` 593, `prewarm_note_key_request`
423, `digest_of` 269, `rec_of` 95 (1380 of 18,823 `nvn-render` samples, 7.3%). `nvn-rec` spent 3953 of 6742
running samples (58.6%) in `cmdq::worker_main`. The `nvn-pack-write` thread took 13-17% of a core rebuilding a
stale preload pack. Mirror copies were real work: 2,574,065 hot pages in 94,922 submissions for 19,796,xxx binds
(pool mirrors 156, 356 MiB).

### Warm-cache GPL A/B (old binary, full 39 MB cache)

| Run | Mean fps | 1% low | 0.1% low | GPU avg ms | Draws/frame | GPL parts |
| --- | --- | --- | --- | --- | --- | --- |
| `ab-nogpl` (`gpl=0`) | 119.496 | 82.51 | 26.685 | 2.944 | 760.0 | 0 |
| `ab-gpl` (`gpl=1`) | 119.034 | 65.779 | 14.475 | 3.034 | 478.0 | 2153 parts, 406 ms worker |

Prewarm finished all 1763 keys in 5.49 s. Draws per frame differed (760 vs 478) even
with identical saves, so the frame percentiles are not comparable. In the warm state, GPL on/off showed no
measurable stall difference; GPL cost appears on cold pipelines only, where it runs on workers while prewarm
covers draws. No default was changed.

### Changes

1. **Prewarm key digest cached in the pipeline fast slot** (`src/gfx/nvn/nvn_prewarm.cpp`, `nvn_pipeline.h`,
   `nvn_pipeline.cpp`).
   Problem: `graphics_pipeline()` called `prewarm_note_key_request(key)` on every draw, including fast-slot hits,
   which ran `rec_of` and the byte-wise FNV `digest_of` over the whole `GraphicsKey` (269 + 84 self samples in
   `base-current`). Change: new `prewarm_key_digest(const GraphicsKey&)` and `prewarm_note_digest(uint64_t)`;
   `prewarm_note_key_request` wraps both; `GfxFastSlot` stores `prewarm_digest`. On a miss the digest is computed
   once and stored with the slot; a fast hit calls `prewarm_note_digest(fast.prewarm_digest)`. Key values, prewarm
   queue order, counts and the usage database are unchanged. Checked with `gfx_nvn_cache_lifecycle` (4/4),
   `gfx_nvn_prewarm` (4/4), `gfx_nvn_prewarm_record` (3/3) on the rebuilt `nxrt_gfx_tests.exe`.
2. **Stale preload-pack temporary cleanup** (`src/gfx/nvn/nvn_shaders.cpp`, `tests/gfx/test_nvn_shaders.cpp`).
   Problem: a pack build cut off by a killed process left `<cache>.preload.pack.tmp.<pid>` forever (five files of
   14-183 MB, about 545 MB, from earlier captures). Change: `pack_remove_stale_temps()` runs at
   `ShaderCache::pack_open()` and removes only `*.preload.pack.tmp.<digits>` files whose PID is not alive
   (`OpenProcess`, with `ERROR_ACCESS_DENIED` treated as alive, on Windows; `kill(pid, 0)` with `EPERM` on POSIX);
   a live writer's temporary stays. The existing `preload_pack_recovers_from_corrupt_pack` test now also checks
   that a dead-PID temporary is removed at open and the current process's temporary is kept. `gfx_nvn_shaders`
   ran 14 passed, 0 failed, 2 skipped (the real-cache tests skip without a corpus). In the real run the five
   orphan files (~545 MB) were gone after start-up; the run's own temporary became `preload.pack.new` when its
   rebuild completed, and no temporary file remained afterwards.

The same run completed the background pack rebuild: `preload.pack.new` was written in 41.3 s (12,009 shaders:
1819 from the old pack, 10,190 compressed; 684 MiB of SPIR-V in 176 MiB; 185,319,515 bytes) and a `.skip` marker
was created. The old pack held 1819 shaders (19 MiB). The rebuild took about 42% of one core in a 10 s window at
low priority. The pack activation check below loaded the 176 MiB pack from `.preload.pack.new` with no
rebuild.

### After: `opt-r2` (new binary, warm 39 MB cache, 60 s window 36.14-96.13 s; single run, not a frame-rate claim)

| Metric | `base-current` (old, partial cache) | `ab-nogpl` (old, warm) | `opt-r2` (new, warm; one run) |
| --- | --- | --- | --- |
| Mean / 1% low / 0.1% low fps | 119.117 / 67.53 / 16.426 | 119.496 / 82.51 / 26.685 | 119.731 / 95.256 / 43.636 |
| GPU avg / p99 / max ms | 2.829 / 3.41 / 9.91 | 2.944 / 3.44 / 16.31 | 2.728 / 3.16 / 14.30 |
| Draws/frame | 761.5 | 760.0 | 758.0 |
| Pipeline cache load ms (log) | 40.8 | 82.8 | 84.9 |
| VRAM last (host), allocations (`renderer.csv`; `base-current` and `opt-r2` re-reported) | 4757.6 (2006.7), 81 | not re-reported (old selector, not used) | 4822.1 (2005.3), 94 |
| Process CPU % (10 s windows) | 238-357 | 234-256 | 210-271 |
| `nvn-render` key-path samples | 1380 of 18823 (7.3%) | not sampled | 298 of 18548 (1.6%) |
| `digest_of` / `rec_of` samples | 269 / 95 | not sampled | 9 / 5 |
| `nvn.rstats` pipe / sets us per draw | 0.55 / 1.12 | not sampled | 0.26 / 1.09 |
| `nvn.rstats` replay ms/frame | 2.55 (637 draws) | not sampled | 2.59 (738 draws) |

`opt-r2` details: cache loaded in 84.9 ms (log); sampler key path =
`graphics_pipeline` 221 (was 593), `prewarm_note_key_request` 0 (was 423), `prewarm_note_digest` 48,
`prewarm_key_digest` 15, `digest_of` 9 (was 269), `rec_of` 5 (was 95). `nvn-render` running samples 9026 -> 8286;
`nvn-rec` running samples 6742 -> 5775, with `cmdq::worker_main` 3302 of 5775 (57.2%). No large present stalls
appeared in this window (max frame 14.3 ms). Remaining `nvn-render` self costs: `ntdll.dll!+0x6e000` 1309 and
`FrameLimiter::wait_until` 592 (the 120 fps cap on a 180 Hz display), `do_sync` 596, `run_list` 471,
`mirror_begin_submit` 466, `build_set_impl` 462, `begin_draw` 358.

What the numbers support: the pipeline key path dropped from 7.3% to 1.6% of `nvn-render` samples, and `pipe`
cost went from 0.55 to 0.26 us per draw in `nvn.rstats`, which matches the estimated ~0.17 ms/frame of
render-thread work (about 450-525 pipeline-hitting draws per frame). The three-run old/new test below repeats
the direct CPU reduction (`nvn.rstats` replay 2.54 -> 2.36 ms/frame) but does not repeat a mean, 1% low or
0.1% low FPS gain. The frame percentiles in the table above are one-run observations only; no frame-rate gain
is kept from `opt-r2`. VRAM and allocation-count differences are run variance (corrected peak 4757.6 MB in
`base-current`, 4838.9 MB in `opt-r2`; allocations 81 vs 94).

Re-reporting `base-current` and `opt-r2` with the fixed selector changes no earlier conclusion:

- Full-window render frames are 50,635 and 50,803 (old reports selected 7,357 and 8,435).
- Render CPU is 1.189 and 1.183 ms/frame (-0.5%, unchanged; tolerance ±0.37 ms). Renderer replay is 0.448
  and 0.377 ms/frame (-15.8%, unchanged; tolerance ±0.29 ms). Replay stays lower for `opt-r2`, in the same
  direction as the old-selector values (0.333 and 0.217), but the gap is smaller. Renderer pipeline phase is
  0.045 and 0.014 ms/frame (not a compare metric), also lower with `opt-r2`; both support the key-path drop,
  but neither is a frame-rate measurement.
- VRAM last/peak is 4757.6/4757.6 MB (host-visible 2006.7 MB), 81 allocations for `base-current` and
  4822.1/4838.9 MB (host-visible 2005.3 MB), 94 allocations for `opt-r2` (+1.7% peak; unchanged, tolerance
  ±491.8 MB). The small VRAM and allocation-count differences remain run variance.
- Pipeline cache hit rate is 1.000 both (143 vs 141 misses; `base-current` created 535 pipelines, `opt-r2`
  created 0; prewarm taken 139 vs 137; waited 0 both). The old reports showed 0 misses, 0 prewarm taken and
  293 creations for `base-current` because they sampled the wrong rows. The corrected rows confirm the warm
  full-cache state of `opt-r2` and do not change the cache conclusion.

With the corrected values, `scene_bench.py compare` flags only 1%/0.1% low as improvements (the single-run
observations already discounted above); all renderer-derived compare metrics are unchanged within tolerance.

An earlier capture (`opt-r1`) was discarded: the sampler path was relative and wrote no samples, and the run had
repeated 260-792 ms present stalls with the render thread idle. It is not used as evidence.

### Noise-floor validation: three captures each of old and new

Goal: before keeping any frame-rate claim from `opt-r2`, run three old and three new captures with the same
warm cache and shader pack, then use `scene_bench.py compare` to measure the run-to-run noise floor.

- Binaries: old is a clean `HEAD` (`31d77264`) build (SHA-256 `4688068a...`, no `prewarm_key_digest` symbol);
  new is the current working tree (SHA-256 `bc037ade...`, has `prewarm_key_digest`). Both use clang-cl 23.1.5
  under VS 2022 BuildTools 14.44, Release, Ninja, FMA variant, `-mcx16`.
- Warm state: `spirv.preload.pack` 185,319,515 bytes, 12,009 shaders (684 MiB SPIR-V in 176 MiB), SHA-256
  `d51de8ad...`; pipeline cache 39,341,248 bytes (`af9d7b1a...`), `pipeline_keys.bin` `7b36ce8b...`,
  `pipeline_keys.usage.bin` `141a31e4...`. A warm-up launch renamed `.preload.pack.new` to `.preload.pack`;
  all six runs loaded that pack in 0.0-0.1 s with no rebuild.
- Runs: six fresh copies of the same warm template (`work/bench/opt-r2` save, cache, keys, usage database,
  `hub.nxs`, `controls.ini` with 1920x1080, cap off, vsync off; `emblemweave.ini` with `prewarm=1 gpl=1`, only
  `save_dir` changed). Command: `python -I engine/weavecore/tools/perf/scene_bench.py capture --run-dir
  work/bench/noise-floor/<run> --exe <old|new>/weavecore.exe --script <run>/hub.nxs --max-seconds 112
  --timeout-pad 30 --link rtld --replay-stats 30 --gpu-stats 30 --tag <run>`. Order: old-1, new-1, old-2,
  new-2, old-3, new-3; all exited 0. Route: 32 s pre-roll, 60 s `BENCH start`..`BENCH end` window. Each run
  logged 1,763 keys loaded from file, 1,763 built ahead, 0 failed, 0 new keys and 0 draws waited. Draws/frame
  were 758-765.
- Tool caveat at the time of these runs: `scene_bench.py` selected `renderer.csv` rows for the window by
  comparing `rt_frames` with presented frame numbers from `frames.csv`. These are different counters, so the
  original reports covered only about 7.6k-8.4k render frames instead of the full 60 s bench window. The
  selector now uses `timestamp_s` relative to frame CSV time zero. All six archived captures were re-reported
  with the fixed tool (`work/bench/noise-floor/rerun-report.log`) and all 15 compare pairs regenerated
  (`work/bench/noise-floor/rerun-compare.log`); the table and frame/log findings below are unchanged, and the
  renderer-derived check is added after the compare bullets. The rerun overwrote the pre-fix compare files; the
  pre-fix verdict and flagged-metric lists were recorded in the session log and match the regenerated lists for
  all 15 pairs. The reports keep the original capture metadata (binary, route, hashes and run settings).

| Run | Mean fps | 1% low | 0.1% low | P99 frame ms | Max frame ms | GPU avg ms | Draws/frame | `nvn.rstats` replay ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| old-1 | 117.848 | 42.149 | 7.036 | 8.432 | 911.302 | 2.883 | 761.0 | 2.54 |
| old-2 | 119.932 | 110.769 | 79.749 | 8.408 | 14.178 | 2.939 | 758.0 | 2.535 |
| old-3 | 119.770 | 98.290 | 46.452 | 8.408 | 52.810 | 2.902 | 762.5 | 2.505 |
| new-1 | 117.326 | 36.526 | 5.886 | 8.437 | 621.088 | 2.741 | 761.0 | 2.36 |
| new-2 | 117.839 | 41.987 | 7.056 | 8.399 | 874.492 | 2.750 | 764.0 | 2.36 |
| new-3 | 117.577 | 39.093 | 6.510 | 8.404 | 240.669 | 2.918 | 765.0 | 2.35 |

`scene_bench.py compare` (default tolerances: mean fps 5% + 0.5; 1% low 8% + 0.5; 0.1% low 10% + 0.5; P99
frame 10% + 0.5; GPU 10% + 0.25; JSON/Markdown for all 15 pairs in `work/bench/noise-floor/compare/`):

- Mean fps: all 15 comparisons are "unchanged". Old-vs-old deltas are +1.8%, +1.6% and -0.1% (2.084 fps
  spread, 1.77%). New-vs-new deltas are +0.4%, +0.2% and -0.2%. Old-vs-new deltas are -0.4% to -2.2%
  (medians 119.770 vs 117.577; ranges 117.848-119.932 and 117.326-117.839). The old-vs-new difference is the
  same size as the old-vs-old spread; three runs per side cannot resolve a mean-FPS effect of this size.
- 1% and 0.1% lows: default tolerances are tighter than the observed noise. Old-vs-old pairs are flagged
  "improvement" (+162.8% and +133.2% for 1% low; +1033.4% and +560.2% for 0.1% low) and "regression" (-11.3%
  and -41.8%). New-vs-new pairs are "unchanged" except new-1 -> new-2 (+15.0% 1% low, +19.9% 0.1% low).
  Old-vs-new pairs flag 1% low regression in 7 of 9 (six against old-2/old-3, plus old-1 -> new-1 at -13.3%)
  and 0.1% low regression in 6 of 9 (all against old-2/old-3). The lows are not a usable frame-rate claim.
- P50/P99 frame time and GPU average: no old-vs-new comparison is flagged; P99 delta -0.4% to +0.3%, GPU
  average -6.7% to +1.2%. All within tolerance.
- Direct counter that repeats: `nvn.rstats` replay is 2.505-2.540 ms/frame (median 2.535) old and
  2.35-2.36 ms/frame (median 2.360) new, a median drop of 0.175 ms/frame (-6.9%; mean 2.527 -> 2.357, -6.7%),
  with similar draws/frame. This matches the ~0.17 ms/frame estimate from the key-path change. It is a
  render-thread CPU counter, not a frame-rate gain.
- Renderer.csv metrics after the selector fix: all 15 pair verdicts and flagged-metric lists are identical to
  the pre-fix comparison. Renderer fields now cover the bench window (49.4k-50.9k render frames vs 7.6k-8.4k
  in the old reports). Metrics marked not a compare metric come from report JSON only (`compare` ignores them):

| Renderer metric | old median (range) | new median (range) | Old-vs-new compare result |
| --- | ---: | ---: | --- |
| Renderer frames | 50,824 (49,923-50,901) | 49,832 (49,438-50,068) | -2.0% median; not a compare metric |
| Render CPU ms/frame | 1.183 (1.182-1.184) | 1.182 (1.181-1.185) | unchanged; pair deltas -0.25% to +0.25% |
| Renderer replay ms/frame | 0.376 (0.375-0.381) | 0.351 (0.350-0.353) | unchanged; -5.9% to -8.1% (0.022-0.031 ms) |
| Renderer pipeline ms/frame | 0.040 (0.040-0.040) | 0.013 (0.013-0.014) | not a compare metric; -67% median |
| VRAM total/GPU peak MB | 4,795.5 (4,759.8-4,861.6) | 4,814.2 (4,746.5-4,865.9) | unchanged; pair deltas -2.4% to +2.2% |
| Pipeline cache hit rate / misses | 1.000 (174/141/141) | 1.000 (176/138/138) | unchanged; 0 created both, prewarm taken 137-169 vs 134-170 |

  The corrected renderer replay and pipeline times are lower for new in all nine old-vs-new pairs, in the same
  direction as the direct `nvn.rstats` replay drop, but both are inside compare tolerance and do not change a
  verdict. VRAM peak, allocation count (median 81 vs 83), and cache hit rate show no old-vs-new difference.
  Limiter wait (`limiter_ms_per_frame`, not a compare metric) is 0.632 old vs 0.655 ms/frame new.

Stalls: each new run had at least one present gap above 100 ms (max frame 621, 874 and 241 ms); old-1 had one
911 ms gap, old-2 and old-3 had max frames 14 and 53 ms. In the hitch lines the render thread was idle for
most of these gaps (for example 907.8 of 916.3 ms in old-1, 870.0 of 878.5 ms in new-2) and little tracked
work changed. Shared machine load is the likely cause, not proven; the stalls cannot be assigned to either
binary.

Decision: no mean FPS, 1% low or 0.1% low gain is kept. `opt-r2` was one run; its +0.5% mean over
`base-current` is smaller than the 1.77% old-vs-old spread, the three new runs average 1.35% lower than the
three old runs, and the new runs did not reproduce the `opt-r2` lows (95.256 / 43.636). The direct counters
stand: key-path sample share 7.3% -> 1.6% in the sampled pair, `nvn.rstats` pipe 0.55 -> 0.26 us/draw, and
replay 2.535 -> 2.360 ms/frame median over these three runs each. Re-running the reports with the corrected
`renderer.csv` window selector leaves all 15 verdicts unchanged; it confirms a small renderer replay and
pipeline-time drop for new, but no new old-vs-new regression or improvement.

### Pack activation and boot-time check (176 MiB `preload.pack.new`)

To check the real activation path, the 176 MiB `spirv.preload.pack` was moved back to `spirv.preload.pack.new`
with the `.skip` marker kept, and one launch was made with the new binary (`bc037ade...`) from a fresh copy of
the warm `opt-r2` template in `work/bench/boot-pack` (save, cache, keys, usage database, `hub.nxs`,
`controls.ini`, `shader_order.txt`, `emblemweave.ini` with only `save_dir` changed; route `sleep 10000`, 1 s bench
markers, pass). Exit code 0.

- Rename and load: after the launch `.preload.pack.new` was gone; `.preload.pack` existed with 185,319,515
  bytes and SHA-256 `d51de8ad...`; `.skip` was unchanged. The log says
  `shader pack: preload.pack has 12009 shaders (684 MiB of SPIR-V in 176 MiB)` and
  `read 176 MiB in 0.1 s (3030 MB/s), kept in memory`.
- No rebuild: the log has no `preload.pack.new` message, no `could not replace`, no `not a pack this runtime
  reads`, no `writing/wrote preload.pack.new`, no `nvn-pack-write` thread and no `*.tmp.*` file. The boot
  shader preload read all 1043 listed shaders from the pack in 0.1 s (`done after 0.1 s`).

| Marker | Old 19 MiB pack, 4 earlier logs (min / median / max) | New 176 MiB pack, fresh launch |
| --- | ---: | ---: |
| Pack opened and indexed (`preload.pack has`) | 0.777 / 0.839 / 1.268 s | 0.796 s |
| Pack read complete (`read ... kept in memory`) | 0.789 / 0.855 / 1.277 s | 0.864 s |
| Boot shader preload done | 0.864 / 0.922 / 0.948 s (3 logs) | 0.888 s |
| Entering rtld | 0.999 / 1.080 / 1.528 s | 1.064 s |
| Prewarm start | 3.128 / 3.499 / 4.781 s | 3.375 s |
| Pipeline cache loaded | 3.214 / 3.584 / 4.823 s | 3.461 s |
| First frame presented | 3.798 / 4.313 / 5.565 s | 4.045 s |
| Startup ready (64+ draws) | 6.525 / 6.699 / 8.912 s | 6.377 s |

Old-pack values come from the earlier `base-current`, `ab-nogpl`, `ab-gpl` and `opt-r2` logs (same route and
settings; the 19 MiB pack is no longer on disk, so this is a log comparison, not a fresh old-pack A/B).
`opt-r2` is the closest comparator (new binary, old 19 MiB pack): fresh pack read 0.864 vs 0.842 s, first
frame 4.045 vs 4.161 s, startup ready 6.377 vs 6.525 s. The other three logs used earlier binaries
(`base-current` also used a partial 17 MB pipeline cache) and are older-binary context.
First-frame and startup-ready spread across runs is 1.8-2.4 s, larger than the fresh launch's difference from
the old median (0.27 s earlier to first frame, 0.32 s earlier to startup ready). The pack read marker moved
only +0.009 s from the 19 MiB median to 176 MiB. Within this run-to-run variation, the 176 MiB pack adds no
measurable boot-time penalty.

### Render-thread and `cmdq` worker profile (fresh capture)

The earlier `opt-r2` sampler report came from a different binary and had no bench-window label. A fresh 30 s
steady-state capture was made with the current new binary (`bc037ade...`) in `work/bench/profile-r` (copy of the
`opt-r2` warm template, route `profile.nxs`: 32 s pre-roll, `@log SCENE start BENCH`, `@log BENCH start`, 30 s
sleep, `@log BENCH end`, `@log SCENE end BENCH`, `@pass`; `scene_bench.py capture` with
`NXRT_PROF_SAMPLE_HZ=200`, `NXRT_PROF_SAMPLE_OUT=<run>/prof_samples.folded`, and
`NXRT_PROF_SAMPLE_OFFSETS` for `do_sync` and `worker_main`). Exit 0; 3595 frames, mean 119.86 fps. The `BENCH`
label covers 36.838-66.838 s (30.000 s). At 200 Hz each sample is 5 ms of one thread's wall time (5936 samples
per thread in the window). `nvn-render` had 2973 running and 2963 waiting samples (50.1% running); `nvn-rec` had
2191 running and 3745 waiting (36.9% running).

| Cost | Thread | Running self / inclusive | Waiting | Share: run / wait | Per frame | Other evidence |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `do_sync` | `nvn-render` | 150 / 151 | 36 | 2.54% / 0.61% | 0.26 ms incl. wait | 9577-9609 waits per 10 s (~8/frame); `nvn.cmdq` waited 11.02-15.94 ms/s (mean 13.28, 0.11 ms/frame) |
| `build_set_impl` | `nvn-render` | 200 / 589 | 1 | 9.92% / 0.02% | 0.82 ms | `nvn.rstats` medians over 120 lines: sets 0.96 us/draw, 1366 sets/frame (27.0% cached, 4897 writes/frame), 765 draws/frame |
| `mirror_begin_submit` | `nvn-render` | 161 / 194 | 10 | 3.27% / 0.17% | 0.28 ms | 7180-7198 submissions per 10 s (~6/frame); walks 145 mirrors per submission; 28 samples in `take_written` |
| `cmdq::worker_main` | `nvn-rec` | 1314 / 2191 | 3745 | 36.9% / 63.1% | 3.05 ms CPU | spin loop 1205 samples (20.3% of one core, 1.68 ms/frame); useful replay 877 samples (14.8%, 1.22 ms/frame); `nvn.cmdq` worker busy 133.8-144.2 ms/s |

`build_set_impl` inclusive samples include the child calls: `resolve_read` 115, `note_gpu_write` 53,
`std::minmax` 33, `tex_bind_sampled` 32, `dummy_buffer` 20, `resolve_texture_ref` 20, `vkUpdateDescriptorSets`
13. `mirror_begin_submit` self time is inside the function and its inlined loops over the 145 mirrors (clearing
`tv_list`, `absorb_writes`, `sig_pages` checks); `out_retire`/`out_log` and texture checks add only a few
samples.

The offset frames show where the spin time is:

- `worker_main+0x2a2` 711 samples and `+0x2b6` 401 samples. Disassembly at RVA `0x7328120`-`0x732813b` is the
  spin loop: `rdtsc`, shift/or/subtract against the limit (`0x61A80` = 400000 ticks with `active` set, 40000
  without), `pause`, load `pub`, compare with `tail`, branch back. The loop offsets `+0x2a0`..`+0x2bb` total
  1205 of 1314 worker self samples (20.3% of one core; 1.68 ms/frame), against 877 samples of called command
  work (14.8%; 1.22 ms/frame). The other worker self samples are outside the loop: `+0x237` 27 (outer stop
  check), `+0x413` 44 (command dispatch loop), and smaller outer checks. The earlier `opt-r2` capture agrees:
  `worker_main` self was 3302 of 5775 worker running samples (57.2%) against 60.0% here (1314/2191).
- `do_sync+0x174` 111 samples and `+0x172` 31 samples. Disassembly at RVA `0x7328880`-`0x7328896` is the
  tail-load pause loop (`i < 4000` before `SwitchToThread`).
- Tool caveat: `[prof] sample_offsets` splits its value on commas, so functions whose demangled signature has a
  comma (`build_set_impl`, `mirror_begin_submit`) did not get `+0x` frames in this capture. Fixed afterwards;
  see the `build_set_impl` offset profile below.

The `cmdq` worker spin was the first candidate: its 20.3% of one core is larger than the worker's useful replay
work (14.8%) and larger than any render-thread item above. `active` stays set for the whole `Scope`, so the
worker polls up to 400000 ticks (~100 us) in a tight `rdtsc` loop at every gap before it sleeps. The first
capture with the spin counters (`work/bench/spin-stats`, 3550 frames, mean 119.89 fps; rebuilt binary SHA-256
`9f313bff...`) has three 10 s stats lines in the BENCH window: 428k-489k spin episodes (420k-482k active) and
8.0k-8.3k spin timeouts (258-293 active). Active spins reach the 400000-tick budget only ~0.06% of the time;
inactive episodes (~7.7k-8.0k) almost all reach the 40000-tick budget before sleep. The same lines show
`nvn.cmdq` waited 11.2-12.8 ms/s and worker busy 133-152 ms/s.

### Active-scope spin-budget experiment

`work/bench/spin-tune` ran fresh copies of the `spin-stats` template with the same warm cache and route
(`profile.nxs`: 32 s pre-roll, 30 s BENCH). `prepare.py` builds the run folders and `analyze.py` parses the
table. The active budget was read through a temporary `NXRT_NVN_ACTIVE_SPIN_TICKS` override (removed after the
experiment; runtime source is unchanged at 400000/40000 ticks). Three runs were made at each of 400000
(current), 200000, 100000, 50000 and 25000 ticks; all captures exited 0. The table uses the three 10 s
`nvn.cmdq: deferred recording` lines whose timestamps fall inside BENCH (the first covers up to about 2 s of
pre-roll because the stats cadence starts at startup), the two full 10 s `hitch: budget` CPU lines inside BENCH,
and the report frame metrics:

| Active budget | Runs | Active episodes /10s | Active timeouts /10s (share) | `nvn.cmdq` waited ms/s | Worker busy ms/s | `nvn-rec` CPU (% one core) | Spin CPU (CPU - busy/10) | Mean fps | P99 frame ms |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 400000 (current) | 3 | 438k | 265 (0.060%) | 14.74 | 167.1 | 37.3 | 20.6% | 119.30 | 8.416 |
| 200000 | 3 | 443k | 598 (0.135%) | 14.69 | 169.3 | 36.8 | 19.9% | 119.89 | 8.392 |
| 100000 | 3 | 441k | 2,021 (0.459%) | 14.65 | 167.8 | 36.3 | 19.6% | 119.59 | 8.425 |
| 50000 | 3 | 439k | 14,176 (3.23%) | 16.36 | 172.6 | 36.3 | 19.1% | 119.69 | 8.431 |
| 25000 | 3 | 424k | 36,670 (8.65%) | 17.72 | 174.4 | 34.7 | 17.2% | 119.60 | 8.433 |

Spin CPU is derived as `nvn-rec` CPU minus useful worker busy (ms/s / 10), from different 10 s log windows;
compare budgets, not absolute values.

Decision: keep the 400000-tick active-scope budget. A change is kept only if it cuts `nvn-rec` CPU by at least
2 points of one core (about 10% of the worker's 20.6-point spin cost) with no increase in `nvn.cmdq` waited
time beyond the run-to-run spread (about ±0.6 ms/s at 400000 ticks) and active timeouts below 1%. No tested
budget meets that bar: 200000 and 100000 ticks keep waited time at baseline (14.69 and 14.65 ms/s; active
timeouts 0.135% and 0.459%) but save only 0.5 and 1.0 point of worker CPU (spin CPU -0.7 and -1.0 point).
50000 and 25000 ticks reach 1.0 and 2.6 points of worker CPU saving (spin CPU -1.5 and -3.4 points) but raise
active timeouts to 3.23% and 8.65% and waited time to 16.36 and 17.72 ms/s (+11% and +20%). Mean fps and P99
overlap across all budgets (118.88-119.93 fps, P99 8.385-8.472 ms); frame lows vary too widely within budgets
(for example 1% low 61-110 fps) to resolve a difference with three short runs, and no frame-time gain is shown
to offset extra sleep/wake risk. No spin-budget change was kept.

Why not the others first:

- `build_set_impl` is the largest render-thread cost (0.88 ms/frame in the current capture; 0.81 ms/frame in
  the earlier one; instruction-level profile below). Most of it is the write-building loop that runs for every
  built set; the cache-miss core is ~5-7% (0.045-0.056 ms/frame). The "27% cached" counter is hits over all built
  sets, including set-0 push-descriptor sets that skip the cache (split below). Changes touch descriptor
  correctness; it is the next candidate only if more render-thread headroom is needed.
- `mirror_begin_submit` loops all 145 mirrors on every submission. An active-mirror list could skip idle mirrors,
  but it touches write-watch and mirror validity rules and is capped at under 3.5% of one core.
- `do_sync` is mostly waiting for the worker to drain the queue, about 8 waits/frame. Faster replay or fewer sync
  points would reduce it; shortening the spin alone is not the target.

### Inside `build_set_impl` (instruction-level offset capture)

`[prof] sample_offsets` splits its value on commas, so functions whose demangled signature has a comma
(`build_set_impl`, `mirror_begin_submit`) could not be matched by full signature. `src/diag/sampler.cpp` now
also accepts a plain function name: an entry `o` matches symbols equal to `o`, or containing `"::" + o + "("`
or `" " + o + "("` (the same rule as `ObeliskChamber-src/runtime/src/diag/sampler.cpp`);
`runtime/docs/CONFIG.md` documents it. The incremental build compiled only `sampler.cpp` and relinked
`weavecore.exe` (SHA-256 `4278b99b...`); that sampler-fix build did not change replay code. All five target names (`build_set_impl`,
`mirror_begin_submit`, `resolve_read`, `note_gpu_write`, `w_vkUpdateDescriptorSets`) got `+0x` frames.

Capture: `work/bench/profile-r3` (current binary SHA-256 `4d4a1519...`; fresh warm `spin-stats` template
made by `work/bench/profile-r3-prepare.py`; same 32 s pre-roll + 30 s BENCH route; offsets
`build_set_impl,mirror_begin_submit,resolve_read,note_gpu_write,w_vkUpdateDescriptorSets`; `--replay-stats 30
--gpu-stats 30`; `NXRT_PROF_SAMPLE_HZ=200`). Exit 0; 3580 frames, mean 119.50 fps; BENCH window
36.371-66.371 s (30.0 s); 5437 samples per thread (≈5.52 ms/sample, so 1 sample ≈ 1.54 us/frame). `nvn-render`
2747 running / 2690 waiting (50.5% running); `nvn-rec` 2105 running / 3332 waiting. Map addresses (Rva+Base):
`build_set_impl` 0x1472f06f0, `resolve_read` 0x14730f840, `note_gpu_write` 0x147310db0,
`w_vkUpdateDescriptorSets` 0x147327860. Analysis scripts and disassembly are in `work/bench/profile-r3/`
(`analyze.py`, `classify.py`, `parse_rstats.py`, and the four `*_asm.txt` files); the folder setup script is
`work/bench/profile-r3-prepare.py`. The earlier `profile-r2` capture (binary `4278b99b...`, 5865 samples per
thread) has the same shape: `build_set_impl` 562 inclusive / 175 self (9.58% core, 0.805 ms/frame) = 499 shared
+ 39 miss (38 miss core + 1 miss record/guard) + 13 `rs_on` + 8 cache lookup/hit + 3 epilogue; its call counts
are also close (`resolve_read` 126 / 35 self, `note_gpu_write` 52 / 51, `w_vkUpdateDescriptorSets` 6 / 5,
worker `x_Update` 23, `alloc_set` 22).

Counters (119 `nvn.rstats` lines in the window; means so the parts add up): 1487.4 sets/frame, 5197.3
writes/frame, 849.6 draws/frame, sets 1.14 us/draw (median 1.12; `alloc+update` 0.07 us/draw). The `cached`
field (27.27% mean, 26.90% median) divides hits by **all** built sets; set-0 push-descriptor sets (`is_push0`)
return before the cache check and still increment `g_rs.sets`. The split is 405.3 cache hits (27.2% of sets),
334.8 cache misses (22.5%) and 747.3 push0 sets (50.2%) that skip the cache. Misses are 45.1% of the 740.1
cache-checked sets (54.9% hits). Miss reasons per frame (means): new layout or submission 42.3, textures
182.1, other 110.8, uniform offsets/buffers 0; these sum to 334.8 misses. The median line has 1344
sets/frame and the same ratios (44.9% of cache-checked sets miss, 22.1% of all sets miss, push0 49.8%). The
earlier "73% cache-miss path" wording counted push0 sets as misses and is wrong: `1 - 27% cached` is the
share that did not return a hit, but half of all sets never enter the cache lookup. The earlier `profile-r2`
capture gives the same split: 1488.7 sets/frame = 405.3 hits + 335.5 misses + 747.9 push0, with 45.2% of
cache-checked sets missing.

| Item | Samples | Share of one core | ms/frame |
| --- | ---: | ---: | ---: |
| `build_set_impl` inclusive | 570 | 10.48% | 0.879 |
| self | 184 | 3.38% | 0.284 |
| shared write-building path (setup, loop, copy, case bodies, non-miss children) | 512 | 9.42% | 0.789 |
| cache-miss core only (excluding `rs_on` stats block) | 29 | 0.53% | 0.045 |
| `rs_on` miss-reason stats block (self; no helper samples this run) | 14 | 0.26% | 0.022 |
| cache lookup/probe (14; no hit-return samples) + epilogue (1) | 15 | 0.28% | 0.023 |

The shared write-building path is 512 of 570 samples (89.8%, 0.789 ms/frame): the per-binding loop and `writes`
case bodies run for every built set, before the cache check, including push0 sets. Shared self samples (151):
`writes.push_back` 64-byte copy 32 at +0x875..+0x888 (+0x87c 17, +0x875 9, +0x880 3, +0x884 2, +0x888 1;
0.049 ms/frame, 17% of self); case bodies 63 (0.097 ms/frame); loop head/switch dispatch 26 (+0x8d5 6,
+0x999 6, +0x8c8 3, +0x935 3, +0x906 2; 0.040 ms/frame); setup/prologue 28 (prologue 3, setup 25; 0.043
ms/frame); cache/push0 boundary +0x3ccc 2. Cache lookup/probe self 14: +0x3d8c 12 (probe compare branch), +0x3d7d 1
(final hash mix), +0x3d1e 1 (cache slot load); no hit-return sample this run. `rs_on()` stats block self 14 (only
when `replay_stats` is on): +0x41c9 4, +0x41dd 2, +0x41b9 1 in the `last[]` unordered_map lookup/hash and
+0x4884 5, +0x48c3 1, +0x48ea 1 in the write-list comparison loop; no `l.assign` memcpy helper sample this run.
Miss core self 4: +0x4b44 2 (`RsScope` `rdtsc` start), +0x4bd2 1, +0x4c0d 1; epilogue +0x4c37 1.

Direct children (inclusive, 386 samples): `resolve_read` 110, `note_gpu_write` 58, `tex_bind_sampled` 39,
`make_request` 28, `__std_minmax_disp` initializer-list helper 21 + `__std_min_8u` 1, `held_or_pool` 18,
`dummy_buffer` 17, `w_vkUpdateDescriptorSets` 13, `tsr_jitter` 10, `shadow_of` 10, `resolve_texture_ref` 9,
`alloc_set` 7, `tex_sampled_view` 7, `is_color_feedback` 6, `out_add` 5, `SetCache::put` 5, and 9 more children
22 (`out_lazy` 4, `out_overlaps` 4, `resolve_buffer` 3, `constant_data_buffer` 3, `upscale_temporal` 3,
`out_draw_read` 2, and 1 each `sampler_for`, `MoveWithYMM`, `device`).

Miss path: 29 samples (0.045 ms/frame, 0.53% of one core, 5.1% of `build_set_impl` inclusive): `alloc_set` 7
inclusive (self 1, amdvlk64 driver 6), `w_vkUpdateDescriptorSets` 13 inclusive (render-side wrapper, below),
`SetCache::put` 5 self, plus miss-core self 4 (+0x4b44 2 `RsScope` timer, +0x4bd2 1, +0x4c0d 1). The 25
operation samples (0.039 ms/frame) are in the same range as the direct `kRsAlloc` counter: median 0.07 us/draw
× median 765 draws/frame = 54 us/frame (0.054 ms/frame), ~0.18 us per miss (median per line). The `rs_on` stats
block adds 14 samples (0.022 ms/frame; all self here) only when `replay_stats` is on. The whole miss branch is
43 samples (7.5% of inclusive) including stats and 29 samples (5.1%) without. So the cache-miss branch is not
where most of `build_set_impl` goes; 89.8% is shared write building.

Calls in focus:

- `resolve_read`: 110 inclusive under `build_set_impl` (19.3% of it; 0.170 ms/frame; 2.02% of one core; 245
  inclusive across all callers, 135 of them outside `build_set_impl`), self 32, children 78. Children:
  `resolve_in_pool` 59 inclusive (self 28, `pool_chunk` 20, `pool_lookup` 8, `pool_gen` 3), `mirror_chunk` 10,
  `range_valid` 4, `mirror_for` 3, `hot_copy_on` 2. Both call sites are in the shared write loop (+0x2b79 104,
  +0x3279 6). Self hot spots: success path 13 samples at +0x229..+0x4f0 (out fields +0x27c 2, +0x29a 1;
  single-page used-bit or `bit_put` +0x2b1 1, +0x2c4 2; `hot_copy` `sig_pages` per-page byte loop +0x4c2 1,
  +0x4d7 2, +0x4df 1, +0x4f0 1; +0x4ab 1); single-page validity/prechecks 10 at +0x119 3, +0x12b 1, +0x13c 1,
  +0x163 1, +0x172 2, +0x17c 1, +0x183 1; entry/setup 8 (+0x42, +0x59, +0x5e, +0x78, +0x7f, +0x8e, +0x90 2);
  return-path check +0x1cf 1.
- `note_gpu_write`: 58 inclusive under `build_set_impl` (10.2% of it; 0.089 ms/frame; 1.07% of one core), self
  56, children 2 (`any_valid`); called from the shared write loop at +0x38ce 54 and +0x3300 4. 52 of 56 self
  samples (92.9%) are in the unrolled per-page loop setting `m.gpu_inv` bits at +0x17a..+0x1aa (+0x18a 29,
  +0x1a3 11, +0x186 4, +0x1aa 3, +0x192 2, +0x17a 1, +0x17f 1, +0x198 1); 4 are in the later word-mask
  `want`/`tv` loop (+0x1cd, +0x1d4, +0x1f0, +0x20a). The page-by-page `gpu_inv` loop is the cost; the
  word-wise `want`/`tv` loop is small.
- `vkUpdateDescriptorSets`: render side `w_vkUpdateDescriptorSets` 13 inclusive under `build_set_impl` (2.3% of
  it; 0.020 ms/frame; 0.24% of one core): self 7 (`writes_plain` check +0xc6 1, `writes_size` +0x12c 1,
  `q_begin` setup +0x15f 1, `writes_copy` loop +0x311/+0x318/+0x31f 3, `q_commit` batch counter check +0x35a 1) and
  children 6 (`MoveAbove15` 2, `q_begin` 2, `MoveAbove32` 1, memcpy helper 1). No driver samples appear on the
  render thread in this capture (the log shows 0 direct calls; the wrapper falls back to
  `real_vkUpdateDescriptorSets` there only for unplain writes). The cmdq worker runs the real call in
  `x_Update`: 33 inclusive on `nvn-rec` (0.61% of one core; 0.051 ms/frame; 1 self, 32 in `amdvlk64.dll`).
  Both sides are cheap in this scene.

Small sample counts (1-7 samples) are approximate (±1.54 us/frame per sample); the large totals above
(`resolve_read` 110 under `build_set_impl` / 245 overall, `note_gpu_write` 58, `tex_bind_sampled` 39,
`make_request` 28, `std::min` helpers 22) are the solid findings. `alloc_set` and `w_vkUpdateDescriptorSets`
counts vary between captures (`alloc_set` 22 in `profile-r2`, 7 here) but stay small in both.

### Shared write-building reduction (profile-driven, scene_bench A/B)

The profile above named three removable costs in the shared write-building path (512 of 570 samples):

- `writes.push_back(w)` copied the 64-byte `VkWriteDescriptorSet` from the stack into the scratch vector on
  every binding: 32 self samples at +0x875..+0x888 (0.049 ms/frame).
- `VkDescriptorBufferInfo bi = {dummy_buffer(), 0, 65536}` called `dummy_buffer()` (a `std::call_once`
  guard) at the start of every buffer binding before the switch overwrote it: 17 child samples (0.026 ms/frame).
- Two `std::min<VkDeviceSize>({...})` initializer-list calls in the uniform-block range clamps went through
  the `__std_minmax_disp` helper: 21 + 1 child samples (0.034 ms/frame).

`nvn_replay.cpp` now fills the write in place (`writes.emplace_back()`, with `writes.pop_back()` on the two
`continue` paths that leave the binding unwritten), calls `dummy_buffer()` only when no buffer source assigned
a buffer (`bi_set`), and uses a two-argument `min3` lambda for the two range clamps. Descriptor fields, ordering
and fallback values are unchanged. Build exit 0 (only the three existing warnings in `nvn_replay.cpp`); optimized
binary SHA-256 `6ea912d5...`.

Measurement: `work/bench/buildset-ab`, three fresh warm copies of the `spin-stats` template per binary,
alternating baseline (`4d4a1519...`, saved before the change) and optimized, same `profile.nxs` 32 s pre-roll +
30 s BENCH route. Both binaries ran from identical clean folders containing only `weavecore.exe`, the same
`weavecore.sites` (SHA-256 `42d57e96...`) and the same `fonts/` files (the first attempt ran the baseline from a
folder without `weavecore.sites` or `fonts/`, which changed the hook/site checks; those captures were discarded).
`scene_bench.py capture --max-seconds 100 --timeout-pad 20 --link rtld --replay-stats 30 --gpu-stats 30`;
order base-1, opt-1, base-2, opt-2, base-3, opt-3; all six exited 0 (67.0-69.0 s). Both sides loaded the same
124 hook sites and 62 hooks (63 sites checked); all six logs contain the same three pre-existing `E` lines (the
shared `weavecore.sites` lacks the unit record copy and one midhook site, also seen in the `profile-r3` and `opt-r2`
logs) and no unit hook. Values are means over 120 `nvn.rstats` main lines per run in the BENCH window ± SD of
the three run means:

| Metric | Baseline | Optimized | Delta |
| --- | ---: | ---: | ---: |
| `sets` us/draw (mean) | 1.0784 ± 0.0188 | 0.9968 ± 0.0036 | −0.0816 (−7.6%) |
| `sets` ms/frame (mean) | 0.8989 ± 0.0219 | 0.8269 ± 0.0033 | −0.0719 (−8.0%) |
| draw setup ms/frame (mean) | 2.037 ± 0.057 | 1.956 ± 0.021 | −0.081 (−4.0%) |
| `nvn.rstats` replay ms/frame (mean) | 2.950 ± 0.081 | 2.854 ± 0.028 | −0.097 (−3.3%) |
| `nvn.rstats` replay ms/frame (run median) | 2.823 ± 0.063 | 2.695 ± 0.030 | −0.128 (−4.5%) |
| renderer `replay_ms_per_frame` | 0.422 ± 0.011 | 0.408 ± 0.004 | −0.014 (−3.2%) |
| render-thread work p50 ms | 3.633 ± 0.153 | 3.567 ± 0.058 | −0.067 (−1.8%) |
| mean fps | 119.84 ± 0.08 | 119.86 ± 0.05 | +0.01% |
| frame p99 ms | 8.412 ± 0.018 | 8.406 ± 0.012 | −0.08% |

Per-pair `sets` ms/frame deltas are −0.0974, −0.0706 and −0.0478 ms/frame; `nvn.rstats` replay mean deltas are
−0.193, −0.105 and +0.008 ms/frame (pair 3 flat; run-median deltas −0.215, −0.070 and −0.100).
`scene_bench.py compare` gives unchanged (pair 1), improvement (pair 2: 1% and 0.1% low FPS), and regression
(pair 3: 0.1% low FPS only); the low-FPS metrics are skewed by a few slow frames in the 30 s window (baseline
0.1% low 44-70 fps, optimized 48-67 fps) and do not track the CPU change. Counters match within sampling drift
(draws/frame 850.3 vs 848.5, sets/frame 1485.9 vs 1483.9, writes/frame 5190.5 vs 5184.4, cached 27.29% both).
All six runs had pipeline cache hit rate 1.00, 0 failed builds, 0 created pipelines and 92-97 misses; all exited
0. Runtime descriptor checking was off (`rt_check 0 checked` in all six). Keep: all three pairs reduce `sets`
us/draw and `sets` ms/frame, and the run-median replay falls in all three pairs, while mean FPS stays at the
120 fps limiter. Artifacts: `work/bench/buildset-ab/analysis.txt`, `summarize.py`, `analyze_ab.py`,
`compare/pair-{1,2,3}.md`.

### Word-wise `gpu_inv` update in `note_gpu_write`

The `profile-r3` capture put 58 of `note_gpu_write`'s inclusive samples inside `build_set_impl` (0.089 ms/frame;
1.07% of one core): 56 self, with 52 in the compiler's 2× unrolled per-page `bit_put(m.gpu_inv, p, true)` loop
(+0x17a..+0x1aa; +0x18a 29, +0x1a3 11, +0x186 4, +0x1aa 3, +0x192 2, +0x17a 1, +0x17f 1, +0x198 1) and 4 in
the following word-mask loop that cleared `want` and `tv`.

`nvn_gpu_pool.cpp` now uses one word loop for all three bitmaps: it builds the same mask per 64-page word, sets
`gpu_inv |= mask`, and clears `want &= ~mask` and `tv &= ~mask`; local data pointers hoist the three vector bases
out of the loop. `mem::ww::any_valid` and `mem::ww::invalidate` (the read-validity tracking) are unchanged. The
new disassembly (`work/bench/gpuinv-ab/note_gpu_write_new_asm.txt`) loads the three bitmap pointers once before
the loop and has one mask per word; the per-page branch and unrolled bit shifts are gone.

Checks: `mask_check.py` compares the word mask with page-wise `gpu_inv` set and `want`/`tv` clear for 1,550
boundary ranges over 1..1025 pages and 1,400 random ranges over 1..1000 pages; all results are equal (a property
check of the loop formula, not a C++ unit test). Build exit 0 (one existing warning in `nvn_gpu_pool.cpp`);
optimized binary SHA-256 `79734201...`.

Measurement: `work/bench/gpuinv-ab`, three fresh warm `spin-stats` copies per binary, alternating baseline
(`6ea912d5...`, previous `build_set_impl` reduction) and optimized; same `profile.nxs` 32 s pre-roll + 30 s BENCH
route. Both ran from identical clean folders with `weavecore.exe`, the same `weavecore.sites` and fonts; both loaded 124
hook sites and 62 hooks (63 sites checked), all six logs have the same three pre-existing `E` lines and no unit
hook. `scene_bench.py capture --max-seconds 100 --timeout-pad 20 --link rtld --replay-stats 30 --gpu-stats 30`;
order base-1, opt-1, base-2, opt-2, base-3, opt-3; all six exited 0 (67.1-68.7 s). Values are means over
119-120 `nvn.rstats` main lines per run in the BENCH window ± SD of the three run means:

| Metric | Baseline | Optimized | Delta |
| --- | ---: | ---: | ---: |
| `sets` us/draw (mean) | 0.9814 ± 0.0127 | 0.8889 ± 0.0062 | −0.0925 (−9.4%) |
| `sets` ms/frame (mean) | 0.8147 ± 0.0073 | 0.7350 ± 0.0067 | −0.0797 (−9.8%) |
| draw setup ms/frame (mean) | 1.915 ± 0.016 | 1.845 ± 0.010 | −0.070 (−3.6%) |
| `nvn.rstats` replay ms/frame (mean) | 2.798 ± 0.021 | 2.733 ± 0.015 | −0.065 (−2.3%) |
| `nvn.rstats` replay ms/frame (run median) | 2.693 ± 0.080 | 2.607 ± 0.006 | −0.087 (−3.2%) |
| renderer `replay_ms_per_frame` | 0.400 ± 0.004 | 0.390 ± 0.001 | −0.009 (−2.3%) |
| render-thread work p50 ms | 3.533 ± 0.058 | 3.533 ± 0.058 | 0.00% |
| mean fps | 119.76 ± 0.17 | 119.87 ± 0.03 | +0.09% |
| frame p99 ms | 8.399 ± 0.013 | 8.388 ± 0.011 | −0.13% |

Per-pair `sets` ms/frame deltas are −0.0715, −0.0736 and −0.0939 ms/frame; `nvn.rstats` replay mean deltas are
−0.039, −0.059 and −0.095 ms/frame (run-median deltas −0.025, −0.060 and −0.175). `scene_bench.py compare` gives
improvement (pair 1 and pair 2: both low-FPS metrics) and regression (pair 3: 0.1% low FPS only); the low-FPS
metrics are skewed by slow-frame outliers (baseline 0.1% low 30.5-72.0 fps, optimized 56.6-70.7 fps) and do not
track the CPU change. Counters match within sampling drift (draws/frame 849.2 vs 847.4, sets/frame 1484.6 vs
1482.4, writes/frame 5186.5 vs 5181.4, cached 27.29% vs 27.25%). All six runs had pipeline cache hit rate 1.00,
0 failed builds, 0 created pipelines and 92-97 misses; runtime descriptor checking was off (`rt_check 0 checked`
in all six).

Offset profile `work/bench/profile-r4` (optimized binary, `NXRT_PROF_SAMPLE_OFFSETS=note_gpu_write`, 200 Hz; 3570
frames, 5473 samples per thread, 1 sample ≈ 1.535 us/frame) confirms the loop cost fell: `note_gpu_write` is 10
inclusive / 6 self overall (9 inclusive / 5 self under `build_set_impl`), versus 58 / 56 under `build_set_impl`
in `profile-r3`. The new disassembly has no per-page loop; `profile-r4` has only two loop self samples, at +0x177
(`tv` clear in the word loop). The drop of about 50 self samples (≈0.077 ms/frame) agrees with the A/B `sets`
saving (0.080 ms/frame). Keep: all three pairs reduce `sets` time and total replay. Artifacts:
`work/bench/gpuinv-ab/analysis.txt`, `mask_check.py`, `compare/pair-{1,2,3}.md`, `profile-r4/analysis.txt`.

### Targeted offset capture (`build_set_impl`, `mirror_begin_submit`)

A 30 s capture used two `NXRT_PROF_SAMPLE_OFFSETS` entry forms: the plain name `build_set_impl`, and the full
demangled `mirror_begin_submit` name with its comma escaped (`\,`). `work/bench/offsets-r4` (current binary
SHA-256 `6e54554f...`, exit 0; 3511 frames, mean 118.69 fps; BENCH 36.863-66.869 s, 30.006 s) got 5914 samples
per thread (≈5.07 ms/sample, so 1 sample ≈ 1.45 us/frame at 3511 frames); `nvn-render` had 3324 running /
2590 waiting (56.2% running). Both entries resolved to `+0x` frames in every sample line: `build_set_impl`
636 inclusive / 203 self across 122 offsets (10.75% of one core, 0.919 ms/frame; top offsets: +0x87c 12 and
+0x875 8 are the 64-byte `writes.push_back` copy, +0x3d8c 9 is the cache probe, +0x8c8 4 is the per-binding
lookup `d.shader->refl.bindings[d.index]`; children `resolve_read` 112, `note_gpu_write` 50, `tex_bind_sampled`
41). An earlier plain-name capture (`work/bench/offsets-r3`, binary `9f313bff...`) gave `mirror_begin_submit`
201 inclusive / 153 self, so both entry forms work.

`mirror_begin_submit` (base 0x147310fe0, disassembly in `work/bench/offsets-r4/`): 237 inclusive, 192 self,
45 children; 4.01% of one core, 0.342 ms/frame inclusive (0.277 ms/frame self). Children:
`mem::ww::take_written` 23, `arm_timed` 14, `std::sort` (`_Sort_unchecked`) 4, and four 1-sample calls
(`pool_chunk`, `w_vkCmdPipelineBarrier2`, `w_vkCmdCopyBuffer`, `memory_barrier`). Self samples: 178 (92.7%) are
in the hot-copy `m.sig_pages` scan/filter loop at +0xe10..+0xec2 (`for (uint32_t p : m.sig_pages) { if
(!m.sig[p]) continue; ... }`): +0xe33 82 (jump when `!m.sig[p]`), +0xe40 19 (`keep++`), +0xe14 12 (loop
compare), +0xe4f 11 (`test sb`), +0xe51 11 (skip when `!(m.sig[p] & sb)`), +0xe20 9 (load `m`), +0xe4a 7 (load
`m.sig[p]`), +0xe2e 7 (first `m.sig[p]` zero check); the other 20 loop samples cover `sig_pages[keep++] = p`,
`p` advance, pointer loads and the filter bit tests (`page_valid`, `new_get`, `hot_until`, `page_banned`). The
remaining 14 self samples are spread: `take_written` call setup at +0xb3e 5, `tv_list` clear loop at +0xa63 2
and +0xa73 1, and six 1-sample spots (+0x42, +0xb70, +0xd77, +0xf21, +0x156f, +0x2108; the resize/want-loop
and other setup).

### Hot-copy scan optimization in `mirror_begin_submit`

The hot-copy scan walked `m.sig_pages`, which keeps every page ever read from host memory; over a session it grows
far beyond the few hundred pages that are hot at one time. Only pages with `m.hot_until[p] > now` could pass
the filter, so `Mirror` now also keeps `hot_pages`: `absorb_writes` prunes expired entries at each submission and
pushes a page once when it becomes hot, and `mirror_begin_submit` scans only `hot_pages` with the same
`sig & sb`, `page_valid`, `new_get`, `hot_until` and `page_banned` checks. `cand` is sorted and made unique
before copy ranges are built; `sig_pages` stays for the `resolve_read` fast path.

Two `scene_bench.py capture` runs used the same warm template and route (`profile.nxs`: 32 s pre-roll, 30 s
BENCH) at `NXRT_PROF_SAMPLE_HZ=500` with `NXRT_PROF_SAMPLE_OFFSETS=mirror_begin_submit`, `--replay-stats 30`
and `--gpu-stats 30`. Both exited 0:

- Baseline `work/bench/mirror-base` (binary SHA-256 `6e54554f...`): 3522 frames, mean 118.871 fps; BENCH
  38.775-68.774 s (29.998 s); 13740 samples per thread (≈2.183 ms/sample, 0.620 us/frame at 3522 frames);
  `nvn-render` 7606 running / 6134 waiting (55.4% running). `mirror_begin_submit` had 621 inclusive / 495 self
  samples, 126 children (4.52% of one core; 0.385 ms/frame inclusive, 0.307 ms/frame self); 460 self samples
  were in the `sig_pages` loop (top: +0xe33 219, +0xe40 44, +0xe4f 40, +0xe14 29, +0xe2e 26, +0xe51 20, +0xe27 17,
  +0xe20 16).
- Optimized `work/bench/mirror-opt` (binary SHA-256 `89e5b29c...`): 3577 frames, mean 119.611 fps; BENCH
  36.309-66.303 s (29.994 s); 13556 samples per thread (≈2.213 ms/sample, 0.619 us/frame at 3577 frames);
  `nvn-render` 7061 running / 6495 waiting (52.1% running). `mirror_begin_submit` had 164 inclusive / 46 self
  samples, 118 children (1.21% of one core; 0.101 ms/frame inclusive, 0.028 ms/frame self). This is -90.7% self
  samples and -0.279 ms/frame self time; the `sig_pages` loop offsets are gone. The remaining self samples are
  spread: +0xf4a 7 and +0xf4c 3 (the `sig & sb` test in the `hot_pages` loop), +0x178f 4, +0xf90 2
  (`new_get` bit test), and small setup/clear-loop spots.

`scene_bench.py compare --baseline work/bench/mirror-base/benchmark.json --candidate
work/bench/mirror-opt/benchmark.json`: mean FPS 118.87 to 119.61 (+0.6%, unchanged within tolerance), P99 frame
8.44 to 8.46 ms (unchanged), render-thread work P99 7.20 to 6.50 ms (-9.7%, unchanged within tolerance),
renderer CPU per frame 1.19 ms (unchanged), nvn.rstats replay 3.10 to 3.13 ms (unchanged), GPU ms/frame 2.49 to
2.55 (unchanged). The 1% low (60.44 to 87.59 fps) and 0.1% low (16.07 to 36.88 fps) improved beyond tolerance
in this single pair; treat the low-percentile change as unconfirmed because the capture pair is one run each.
Behavior check from the same logs at the last cumulative stats lines (~59k submissions): hot-copy pages
1,381,235 vs 1,388,660 (+0.5%), hot-copy submissions 59,127 vs 59,005 (-0.2%), binds served from them
10,628,709 vs 10,580,600 (-0.5%), over the budget 0 in both.

### What was not done, and why

- **Runtime changes from the profile**: the `mirror_begin_submit` hot-copy scan change above (a `hot_pages` list
  instead of scanning `sig_pages`). The cmdq worker-spin budget experiment above found no supported change:
  the active budget stays at 400000 ticks. The diagnostic changes are the profiling tool's `sample_offsets`
  matching (`src/diag/sampler.cpp`, `runtime/docs/CONFIG.md`) and the `nvn.cmdq` spin counters.
- **Linux**: not run, and not compiled here; the POSIX branch of `pack_remove_stale_temps` is untested on this
  machine.
- **Long sessions**: no 30-60 minute soak after the change. The 3-run old/new noise-floor captures are
  recorded above.
- **Recompiler, scheduler, memory allocator, audio/video, asset streaming, mod hooks, launcher UI**: profiled
  where data existed, otherwise inspected only; no change was made because the measurements did not justify one.
- **GPL and prewarm defaults**: unchanged; the warm-cache A/B showed no measurable stall difference.
- **Pack rebuild policy**: unchanged; the rebuild completed and a `.skip` marker exists. The pack activation
  check above loaded the 176 MiB pack from `.preload.pack.new` in 0.1 s with no rebuild.
- **Frame limiter / `cmdq` waits**: left alone; the largest render-thread waits are the intended 120 fps limiter.

### Recommended next steps

1. Launch once with the new 176 MiB `preload.pack.new` and check that it is renamed, loads without a rebuild, and
   compare boot time with the 19 MiB pack. Done in the pack activation check above: it was renamed to
   `preload.pack`, loaded 12,009 shaders with no rebuild, and matched or slightly beat the old logs (startup
   ready 6.377 s vs old minimum 6.525 s).
2. Run three captures of old and new binaries with the same warmed pack and use `scene_bench.py compare` to set a
   noise floor before claiming frame-rate effects. Done above: no mean, 1% low or 0.1% low frame-rate gain
   survived the noise floor; only the direct render-thread counters did.
3. Profile the remaining `nvn-render` costs: `cmdq` (`do_sync`, `q_begin`), descriptor sets (`build_set_impl`,
   1.09 us/draw), `mirror_begin_submit`, `out_cache_snap_fill`. Check why `cmdq::worker_main` spins for 57% of
   `nvn-rec` running samples. Done above: the worker spin is the first cost to change; `build_set_impl` was then
   profiled at instruction level (below): its cost is mostly the shared write-building path, not the cache-miss
   branch.
4. Measure spin timeouts/episodes (now counted in the `nvn.cmdq` stats line), then try a shorter active-scope spin
   budget and compare noise-floor captures plus `nvn.cmdq` waited ms/s and worker busy before keeping the change.
   Done above: the active-scope spin budget stays at 400000 ticks; see the experiment table.
5. Repeat on Arch Linux and run a 30-minute soak with scene changes.
