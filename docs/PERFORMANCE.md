# Performance

What the build does to make the game cheap to run, what was measured rather than assumed, and what was read from
other recompilation projects and deliberately not copied.

## Measured

| Change | Before | After | How it was measured |
| --- | ---: | ---: | --- |
| `/OPT:REF /OPT:ICF` on the `fefw.exe` link (`game-build/fefw/CMakeLists.txt`) | 173,405,696 bytes | 168,420,352 bytes | Relink only (`cmake --build . --target fefw`, 22 s), then a 50 s play run that presented frames and logged 55 fps lines. |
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
| `nvn.cmdq` steady wait for the worker | 122.50–129.87 ms/s (about 2.0–2.16 ms/frame) | 10.59–11.37 ms/s (about 0.18–0.19 ms/frame) | six steady 10 s `nvn.cmdq: deferred recording` windows in `fefw.log` per side (the startup window excluded); about 4,200 waits per 10 s in both |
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
| `FpsStats::snapshot()` (`engine/fefw-recomp/runtime/src/gfx/fps_stats.cpp`) | a fresh `std::vector` for up to 5 s of frames, allocated and filled every 250 ms while the counter is shown | the same buffer, kept per thread and refilled | `gfx_fps_stats` tests cover every number it reports; the allocation removal is not a gameplay FPS claim |
| F1 counter (`engine/fefw-recomp/runtime/src/gfx/overlay.cpp`) | the most detailed view filled five lines into a four-float array | the array is sized for all five lines | code inspection; the fifth line only appears with frame generation on |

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
| Launcher/F1 mapping | one key map (`src/performance.rs`), adopted back from `fefw.ini` | launcher tests cover keys, labels and clamping; engine tests cover the write/adopt path |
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

These are in `engine/fefw-recomp/runtime` and are on by default; `runtime/docs/CONFIG.md` has every key.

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
| GPU breadcrumbs (`VK_AMD_buffer_marker`) | yes, on by default | no | Diagnostics, not speed. Useful for the "device lost" reports; cheap to add behind an option. |
| Mesh shaders, per-draw fragment shading rate | yes | no | Not applicable: those are properties of NX2navi's own renderer, not of the NVN draws this engine replays. |
| 1 ms timer kept while the window is not in front | yes | high-resolution waitable timer, no `timeBeginPeriod` | Equivalent result, better mechanism. Nothing to do. |

## Reproducing a number

1. Build the game, then run it for a fixed time and capture the engine log (`NXRT_GFX_LOG_FPS=1` gives one line per
   second with the presented rate).
2. For a link-only comparison, change the link flags and rebuild the `fefw` target; only the link reruns.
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
sink; FEFW's retail logs open only `audren` (`sinks 1`), so the shared sink does not affect the reported dialogue path.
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
available here, so no in-game dialogue crackle reproduction, no Windows driver measurement and no FEFW-Recomp frame-rate
comparison could be run. The existing `tools/perf/scene_bench.py` route remains the tool for a real comparison on a
machine with the game dump and save; it must be run on both engines with the same scene, resolution, settings and cap.
The Windows audio thread boost (MMCSS Pro Audio) and XAudio2 underrun callback were not changed or measured on Windows.

## Second-generation audit: usage-driven prewarm, hysteresis, advisor, regression compare

This section reviews the work above after the fact and records the next round. It separates what was built and
tested from what was not measured.

### What the audit had to work with

- The only real-game performance snapshot available in this workspace was `perf_status.json` from a 2026-12-23
  run of an older build (`H:/FEFW` dump, Radeon RX 7900 XT): 60.0001 average fps, total GPU 2.805 ms (game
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
| Regression comparison | `scene_bench.py compare --baseline A --candidate B [--tolerances file] [--json-out] [--md-out] [--no-fail]`: compares 13 metrics; non-finite values (NaN, infinity) count as missing, never as an improvement (mean FPS, 1% and 0.1% lows, P50/P99 frame time, render-thread P99, renderer CPU and replay per frame, `nvn.rstats` replay, GPU ms, VRAM total and GPU peak, pipeline cache hit rate). Default tolerance is percent of baseline plus an absolute floor; overridable per metric or by `default`; missing metrics do not fail; exits 1 on a regression and 2 on bad input. | `python -m unittest discover engine/fefw-recomp/tools/perf -p 'test_scene_bench.py'`: 7 tests passed (noise, regression, improvement, tolerance override, missing data, JSON/Markdown output, exit codes). No real capture pair was available to compare. |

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
