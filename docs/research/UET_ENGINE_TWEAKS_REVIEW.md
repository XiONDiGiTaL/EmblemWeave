# UET - Ultimate Engine Tweaks: review for fefw and EmblemWeave

A study of the two Engine.ini presets published as UET (Nexus Mods mod 2349, file 137, 2026-10-02), and of what, if
anything, of them applies to our own engine. Nothing of the presets is shipped: only their ideas were used, and the
archives are not in the repository.

## 1. The archives

| | VRR preset | No-VRR preset |
|---|---|---|
| File | `UET - Ultimate Engine Tweaks - Engine.ini (VRR) 2349 137 2026-10-02T07-22Z pA6Wm9ht0.zip` | `UET - Ultimate Engine Tweaks - Engine.ini (No VRR) 2349 137 2026-10-02T07-22Z nTOxfVR2l.zip` |
| Size | 7,450 bytes | 7,352 bytes |
| SHA-256 | `d532bd8da990d3385cfb416bbfad29757bdcb1d643e4ce9d8802c4715e3dbe8a` | `81fa6efddc32dc43c7242735f69289741759f273a78ebc7cf05d467408eccc0f` |
| Content | one `Engine.ini`, 40,301 bytes, 1,123 lines, 1,030 assignments, 21 sections | one `Engine.ini`, 39,547 bytes, 1,117 lines |
| Other files | none (no readme, no licence text) | none |

Extracted for reading only into `X:\REA\UET\vrr` and `X:\REA\UET\novrr`. The ZIPs stay on the Desktop, unchanged.

**Licence.** The archive carries no licence or permissions text, only Unreal Engine console variables and the author's
comments. Nexus Mods permissions are not machine-readable from the file. Nothing is copied or redistributed: every
setting below is described, not reproduced as a file, and no value of it reaches our code.

## 2. What the files are

Both are drop-in `Engine.ini` replacements for Unreal Engine games: `[/Script/Engine.RendererSettings]` and
`[ConsoleVariables]` (the second repeats the first on purpose, because some games override CVars after reading the
config), plus engine sections for texture streaming, shader compilation, garbage collection, physics, audio, logging
and crash reporting. They are quality-of-life and performance presets for UE4/UE5 titles, not engine code.

## 3. Setting inventory

Assignments per section (both presets, VRR shown):

| Assignments | Section |
|---|---|
| 524 | `[ConsoleVariables]` (the same keys as the sections above, repeated) |
| 260 | `[/Script/Engine.RendererSettings]` |
| 78 | `[Core.Log]` |
| 33 | `[/Script/Engine.StreamingSettings]` |
| 21 | `[/Script/D3D12RHI.D3D12Options]` |
| 13 | `[ShaderPipelineCache]` |
| 11 | `[Physics]` |
| 10 | `[ShaderCompiler]`, `[/Script/Niagara.NiagaraSettings]` |
| 8 | `[Engine.InputSettings]`, `[/Script/Engine.GarbageCollectionSettings]` |
| 7 | `[DevOptions.Shaders]` |
| 6 | `[/Script/Engine.Engine]` |
| 5 | `[RenderingThread]`, `[FATHydraCrashHandler]`, `[Engine.ErrorHandling]`, `[CrashReportClient]`, `[/Script/Engine.AudioSettings]` |
| 4 | `[TextureStreaming]`, `[/Script/WInstrumentedProfilersSettings.WTelemetrySettings]`, `[/Script/AKAudio.AkSettings]` |

The settings that touch timing, presentation, latency, streaming or shader compilation, which are the ones this review
is about:

| Section | Key | Value | What it does | Applies to us? |
|---|---|---|---|---|
| RendererSettings / ConsoleVariables | `r.VSync` | 0 (VRR only) | Engine V-Sync off | Concept: yes (we have it) |
| RendererSettings / ConsoleVariables | `r.D3D12.UseAllowTearing` | 1 (VRR only) | D3D12 present with tearing allowed | Concept: yes (Vulkan present modes) |
| D3D12Options | `D3D12.MaximumFrameLatency` | 1 | Queue depth of the D3D12 swapchain | Concept: yes (`frames_in_flight`) |
| D3D12Options | `D3D12.AFRUseFramePacing` | 1 | AMD frame pacing in D3D12 | Driver/UE specific |
| RendererSettings | `r.GTSyncType` | 2 | UE5 frame-sync mode | UE specific |
| RendererSettings | `RHI.SyncAllowEarlyKick`, `RHI.SyncThreshold` | 1, 512 | UE5 RHI sync points | UE specific |
| RendererSettings | `r.D3D12.GPUTimeout` | 0 | Waits for the GPU instead of resetting the device on a timeout | UE specific, risky |
| RendererSettings | `r.AsyncCompute*` (about 20 keys) | 1 | Async compute per effect | UE specific |
| RendererSettings | `r.Streaming.PoolSize`, `PoolSizeVRAMPercentage` | 70 | Texture streaming pool | Concept: streaming |
| StreamingSettings | `s.AsyncLoadingThreadEnabled`, `s.AsyncLoadingTimeLimit` | 1, 3.0 | Async level loading budget | Concept: streaming |
| ShaderCompiler | `bAllowAsynchronousShaderCompiling`, `NumUnusedShaderCompilingThreads` | 1, 2 | Background shader compile | Concept: our preload/cache |
| ShaderPipelineCache | `r.ShaderPipelineCache.Enabled`, `StartupCache`, `BatchSize`, `BatchTime` | 1, 1, 30, 16 | Pipeline state cache written and batched at runtime | Concept: `VkPipelineCache` |
| DevOptions.Shaders | `bUseBackgroundCompiling`, `bAllowShaderCompilingWorker` | 1, 1 | Compile off the game thread | Concept: our preload |
| Engine.InputSettings | `bRawMouseInput`, `bDisableMouseAcceleration` | 1, 1 | Raw mouse, no smoothing | Yes, independent (we already take raw devices) |
| RenderingThread | `bAllowThreadedRendering`, `bAllowAsyncRenderThreadUpdates` | 1, 1 | Render thread off the game thread | Already implemented |
| Physics, Niagara, GC, Audio | various | - | UE subsystems | No equivalent |

The rest of the 1,030 assignments (Lumen, Nanite, MegaLights, motion blur and film grain, shadow quality, TAA
sharpening, logging verbosity, telemetry, crash handler) change image quality or UE features we do not have.

## 4. VRR preset against No-VRR preset

The whole difference is ten lines in the diff: the VRR preset adds `r.VSync=0` and `r.D3D12.UseAllowTearing=1` to
`[/Script/Engine.RendererSettings]` and repeats both in `[ConsoleVariables]`; each line carries the comment that it is
only for a display with VRR and should be deleted otherwise. Every other setting is identical.

The intent: on a VRR display, do not let the engine hold the picture to the vblank. Present as soon as a frame is
ready, allow tearing so that D3D12's flip model can present without the compositor's wait, and let the display follow
the frame rate instead of the game following the display. With no VRR, the same lines would tear visibly, so the
No-VRR preset leaves the game's own V-Sync alone. The presets do **not** set a frame-rate cap, a frame-rate limit
variable, or queue depth other than `D3D12.MaximumFrameLatency=1` (which applies to both).

Contradictions: `r.VSync=0` with `D3D12.MaximumFrameLatency=1` is consistent (one frame queued, no vblank wait).
`bSmoothFrameRate=0` (both presets) removes UE's smoothed frame cap, so the present rate is whatever the renderer
reaches; with VRR and no cap, the frame rate can exceed the display's VRR window, where tearing returns. That is the
well-known gap in the preset: VRR wants a cap a little under the refresh rate, and neither preset sets one.

## 5. What fefw already does

Checked in `engine/fefw-recomp/runtime`:

| Area | Where | State |
|---|---|---|
| Present modes | `src/gfx/vk_renderer.cpp` (`choose_present_mode`, `present_mode_name`) | FIFO, FIFO-RELAXED, MAILBOX and IMMEDIATE, with a fallback chain and a guard that turns IMMEDIATE into MAILBOX on integrated Intel GPUs |
| Present mode from settings | `src/gfx/play/play.cpp` (`present_mode_for`) | V-Sync off: IMMEDIATE (lowest latency); V-Sync on: FIFO, or MAILBOX when the cap is unlimited |
| V-Sync setting | `[display] vsync` in `controls.ini`, `play_ui.cpp` | On/off, with a tip naming G-Sync/FreeSync |
| Frame limiter | `src/gfx/frame_limiter.cpp` | Sleep-until limiter, game rate and target rate, 1% statistics |
| VRR-friendly cap | `suggest_vrr_cap` (frame_limiter.cpp), "Use VRR cap" in the overlay | Cap = refresh - max(3, refresh^2/3600) |
| Automatic cap | `[display] fps_limit = auto`, `apply_frame_cap` | Follows the display's refresh rate |
| V-Sync pacing | `[latency] vsync_cap` (default on) | Keeps just under the refresh so the present queue stays empty |
| Low latency | `src/gfx/extras/lowlat.cpp`, `[latency] mode`, `frames_ahead`, `gpu_frames_ahead` | Reflex/Anti-Lag pacing, per-frame latency budget |
| Frames in flight | `[gfx] frames_in_flight` (default 3, 1..3) | The queue depth knob behind UET's `MaximumFrameLatency=1` |
| Shader cache and preload | `nvn_shaders.cpp`, `shader_order.txt`, prewarm | Translated SPIR-V, order-file preload, preload pack |
| Pipeline cache | `nvn_pipeline.cpp`, `[nvn] pipeline_cache` | `VkPipelineCache` file, big-cache policy, save failures now logged |
| Raw mouse | platform input sources | Raw relative motion, no OS smoothing |
| Async load / streaming | scene loader, `nvn_astc_gpu`, streaming hooks | Background jobs, budgeted per frame |

So the two ideas UET is built around (V-Sync off with tearing allowed for VRR; one frame queued) are already
implementable and implemented, and go further than the presets: the cap under the refresh rate, which the presets
lack, exists here.

## 6. What was rejected, and why

| Setting group | Verdict |
|---|---|
| `r.VSync`, `r.D3D12.UseAllowTearing` | Not copied: our equivalents are `[display] vsync` and the present mode, which already cover VRR and non-VRR |
| `D3D12.MaximumFrameLatency=1` | A D3D12 queue setting. Our `[gfx] frames_in_flight` does the same; forcing 1 by default would cost CPU/GPU overlap, so it stays a choice |
| `r.GTSyncType`, `RHI.SyncThreshold`, `RHI.SyncAllowEarlyKick` | Unreal Engine 5 RHI internals, no equivalent |
| `D3D12.AFRUseFramePacing`, `r.D3D12.GPUTimeout=0` | Driver/UE specific; forcing a GPU timeout off hides hangs and risks device loss |
| Async compute keys | UE feature switches; our renderer decides its own queue use per pass |
| Shader compile keys | Ours preloads and caches translated shaders; UE's compile thread policy does not map |
| Streaming pool percentage | UE's texture pool model; ours is explicit residency, `PoolSizeVRAMPercentage=70` would be a blanket VRAM cut |
| Lumen, Nanite, Niagara, GC, physics, audio, logging | No equivalent in fefw |
| Any INI value transplanted | Refused: UE CVars are read by UE subsystems that fefw does not contain |

None of the settings is "harmful" in itself; the risk is in transplanting them, where a key would be ignored at best
and mislead at worst. `r.D3D12.GPUTimeout=0` is the one that would be harmful if our engine had such a switch.

## 7. Implemented

One change, in `src/gfx/play/play.cpp`: at start, after the renderer has chosen its present mode, the engine logs one
`presentation:` line with the mode after fallback, the image count, the frames in flight, the rate the limiter paces
to, and the display's refresh rate (or "refresh rate unknown").

Why: during this review the review could not tell, from an existing log, which present mode the engine actually used
after fallback, what the cap resolved to, or whether the refresh rate was known at all. Every VRR question ("is V-Sync
really off?", "did it pick mailbox or immediate?", "is the cap under the refresh?") needed exactly this line. It adds
no setting and changes no behaviour.

## 8. Baseline and measurements

The previous live run of the deployed engine (0.1.47, `%APPDATA%\EmblemWeave\play`, the user's own game files) gave:
mean 59.5 fps, 1% low 39.5 fps, worst frame 65.7 ms, render-thread p99 8.2 ms, audio underruns +0, clock 1.000x.

That is a reference, not a controlled benchmark: it was one run, on one scene, with no repetition and no recorded
scene, duration or display state. This review did not add a benchmark harness, so it makes **no before/after
performance claim**. The one change is a log line and cannot change timing; it is verified to compile and to keep the
existing tests green, not to be faster.

## 9. Verification run

* Linux (WSL2, clang 21.1.8): `build_linux.sh --tests` builds the change; `ctest` 66/66 pass.
* Windows (clang-cl 23): the runtime shell builds. (The first Windows attempt in this session used a script that
  stopped at its junction check, so the earlier note about a Windows rebuild was premature; the shell build is redone
  and reported in the evidence file.)
* Display state: this machine has the ASUS XG27ACS and the RX 7900 XT, but nothing in the session can show whether
  Windows has VRR/FreeSync on for that monitor, or which refresh rate the game's window was given. The engine can now
  print the refresh rate it reads and the mode it presents with; the new line has not yet been read back from a live
  run in this session.

## 10. Still uncertain

* Whether the monitor's Adaptive Sync is on in the AMD driver and in Windows, and whether the game window runs
  fullscreen or borderless. The new log line answers the second half from the engine's side.
* Whether a VRR cap helps this game in practice: the game runs at 60 fps, the display is much faster, so the cap is
  inert unless the renderer is uncapped.
* UE's `MaximumFrameLatency=1` trade on AMD: not measurable here without a UE title and a frame-time capture tool.
