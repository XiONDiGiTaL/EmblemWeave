# Save states: runtime architecture and feasibility audit

EmblemWeave's save-state system is groundwork, not a completed save-state feature. The runtime refuses capture and
restore, stores and validates a versioned container, manages five persistent slots, and shows them in the F1-themed
Save State Manager and the launcher's Save states tab. It cannot yet resume a running Fire Emblem: Fortune's Weave
execution point.

Save states are separate from the game's normal save files and from the Save Editor. Nothing here writes to the
game dump, the installation directory or normal saves.

This page records the 2026-12-27 audit: repository state, runtime architecture, the state inventory, the snapshot
format and its compatibility gate (implemented and tested), the target architecture and lifecycle, the required
runtime changes, what is unsupported, the phased plan, and the assessment.

## 1. Repository and architecture audit

### Repository state at the start of this round

- Branch `main`, HEAD `31d77264` "Add save-state groundwork, F1-themed manager, and launcher slot tab."
  Recent history: `48453e9a` (HDR/F1 work), `c1aaf28b` (save editor and save tools), `de813e8e` (performance
  telemetry), `3c41c379` (Android port), `048d5ee3` (Android SAF), `2eb3a17d` (Android audit).
- 15 tracked files were modified and no files were untracked. All were preserved; nothing was reset, stashed,
  cleaned or overwritten:
  - Save-state work already in progress (9): `apps/emblemweave/src/{ingame.rs, platform.rs, save_states.rs}`,
    `runtime/apps/gfx_demo.cpp`, `runtime/include/nxrt/scene.h`, `runtime/src/gfx/play/play_save_state_ui.cpp`,
    `runtime/src/gfx/scene_runner.cpp`, `runtime/src/save_state/save_state.cpp`,
    `runtime/tests/gfx/test_save_state.cpp`. These contain the F1-themed manager, modifier-aware hotkey routing,
    the demo flag, launcher slot heading fixes and the FNV-1a offset-basis fix (`14695981039346656037`).
  - Performance round (6): `docs/PERFORMANCE.md` and the five NVN pipeline/shader files. Not part of save states.
- This round adds the audit changes on top: `runtime/include/nxrt/save_state.h`, two new source units
  `runtime/src/save_state/snapshot_format.cpp` (manifest, reader support, validation),
  `runtime/src/save_state/capability_matrix.cpp`, `runtime/tests/gfx/test_save_state.cpp` and this document.
  A later round adds `runtime/src/save_state/snapshot_coordinator.cpp` and the coordinator declarations in
  `runtime/include/nxrt/save_state.h`; the following round registers the restricted `guest_memory` v1 and `execution` v1
  subsystems and the cooperative execution barrier (capture and restore in production stay disabled).
  Nothing was committed. `save_state.cpp` keeps the settings, slots and container codec it already owned; the new
  files are picked up by the existing `GLOB_RECURSE CONFIGURE_DEPENDS` source list.

### Existing Save States surfaces

| Surface | Where | What it does today |
| --- | --- | --- |
| Runtime core | `runtime/include/nxrt/save_state.h`, `runtime/src/save_state/{save_state.cpp, snapshot_format.cpp, capability_matrix.cpp, snapshot_coordinator.cpp, runtime_subsystems.cpp}`, `runtime/include/nxrt/execution.h`, `runtime/src/core/execution.cpp` | Honest capability gate, hotkeys and settings, five-slot storage, metadata JSON, versioned checksummed container, manifest and compatibility validator, subsystem capability matrix, snapshot coordinator framework (ordering, versioned chunks, barrier interface, rollback); real restricted `guest_memory` v1 + `execution` v1 subsystems and a cooperative execution barrier for checkpoint-lifted resumable modules (production capture/restore stays disabled). |
| Save State Manager | `runtime/src/gfx/play/play_save_state_ui.cpp`, opened with F6 (configurable) inside the F1 overlay | Shows capability blockers, five slots, metadata, preview, hotkey settings, rebind capture; Save/Load are refused with the precise blocker; Load stays disabled unless a slot is valid and restore is available. |
| F1 overlay and theme | `runtime/src/gfx/overlay.cpp`, `ui_theme.cpp`, `menu_i18n.cpp`, `locales/zh.ini` | ImGui menu on the Vulkan presentation path; the manager is a secondary page in the same overlay and shares palette, fonts, scale and localization. |
| Hotkey routing | `runtime/src/gfx/play/play.cpp` (`handle_event`, `update_hook`, `menu_key`), `overlay.cpp` secondary key | F6/Shift+1..5/Ctrl+1..5 defaults, rebind capture before game/ImGui input, refusal notices when save/load is unavailable. |
| Launcher Save states tab | `apps/emblemweave/src/save_states.rs` (tab), `pages/saves.rs` (offline entry), `ingame.rs` (F10 in-game window) | Reads the slot folders directly, validates the container checksum/schema in Rust, shows thumbnails, metadata, path and status; rename/delete/open folder/copy info; Load is disabled with an explanation. |
| Demo and docs | `runtime/apps/gfx_demo.cpp` (`--save-state-manager`), `docs/F1_MENU_GUIDE.md`, `docs/USAGE.md` | Headless/standalone overlay testing and user documentation. |

No surface writes a fake state, a raw process dump or a "Load" that claims success. The only slot data ever written
today comes from tests or the user's own files.

### Runtime execution model (traced in source)

- **Entry and shutdown.** `game-build/weavecore/src/weavecore_main.cpp::weavecore_run` registers the game, calls `nxrt::init()`
  (`src/core/runtime.cpp`), starts the NVN back end and `play::start`, maps and registers the NSO modules
  (`module_load_nso_file`, `nxmodule_register`), links or protects them, adopts the calling host thread as the
  guest main thread (`kernel::main_thread_adopt`), sets `x1` to its handle and calls `dispatch_call(ctx, entry)`.
  When the entry returns, it runs `play::stop()`, `kernel::main_thread_release()` and `nxrt::shutdown()`. A killed
  process or window close skips most of that path.
- **Lifted code ABI.** `recomp/include/nxrecomp/ctx.h`: AArch64 code is compiled to C++ functions `void f(Ctx*)`.
  `Ctx` holds `x[32]`, `v[32]`, `N/Z/C/V`, `fpcr/fpsr`, `tpidr/tpidrro`, the exclusive monitor and diagnostics.
  Lifted functions call each other as native C++ calls; return addresses, locals and temporaries live on the host
  stack. `dispatch_call` is used for entry and indirect dispatch, not for every call.
- **Guest threads.** `include/nxrt/kernel.h` (`KThread`), `src/kernel/thread.cpp` (`thread_create`,
  `host_thread_main`, `main_thread_adopt`), `src/kernel/svc_thread.cpp`: each guest thread is one host thread that
  runs `dispatch_call(&t->ctx, t->entry)`. Host stack reservation defaults to 64 MiB per guest thread
  (`[threads] host_stack_mb`); the main host stack is 128 MiB (`[threads] main_stack_mb`, `/STACK` on Windows).
  The guest stack is separate: `main_thread_adopt` allocates it in the kernel region and sets `ctx.x[31]`, and
  `nn::os` threads carry guest stack pointers, so guest stack bytes are in guest memory while host C++ frames are
  not. A real 2026-12-27 capture on Windows showed the main thread plus guest worker threads sampled as guest-82,
  guest-83, guest-84, guest-85, guest-106, guest-109, guest-110 and guest-111.
- **Scheduling, waits and time.** Console cores and priorities map to host affinity and priority bands
  (`src/kernel/sched.cpp`); wait primitives (`ArbitrateLock`, `WaitProcessWideKey`, `WaitForAddress`,
  `WaitSynchronization`, sleeps) live in `src/kernel/kernel_sync.cpp` and combine guest memory words with per-thread
  host mutex/condition-variable state in `KThread`. `system_tick()` (`src/kernel/time.cpp`) derives the guest tick
  from the host performance counter. There is no stop-the-world quiesce; `kernel_reset()` exists for tests only.
- **Memory.** `src/mem/memory.cpp` and `include/nxrt/memory.h`: fixed identity-mapped layout (main at
  `0x7100000000`, remote region `0x7200000000`, heap section view at `0x7800000000` with 6 GiB default and 12 GiB
  maximum, alias views at `0x6000000000`, guest stack region `0x7C00000000`, kernel region `0x7E00000000`).
  Heap views are aliases of one pagefile-backed section; `svc_memory.cpp` maps shared and transfer memory; a
  Horizon-style vm map and a write tracker sit beside the real mappings.
- **Frame boundary and graphics.** `play::start` installs `update_hook` as an entry hook on the game's frame-update
  function (`src/gfx/play/play.cpp`, `fortunesweave_game` offset `gp->frame_update`). It runs on the guest main thread at a
  frame boundary and pumps window events, input, settings and the overlay. NVN is an HLE front end: guest threads
  record commands into submission slots and queue them to the render thread (`src/gfx/nvn/nvn_gpu.cpp`: one
  `std::thread`, job queue, submission slots, swapchain, present). `nvn_cmdq.cpp` can add one recording worker
  thread (default `replay_threads = 2`: one worker plus the render thread on CPUs with at least 8 logical
  processors). Guest NVN handles refer to host objects (`nvn_objects.cpp`, `nvn_cmd_handles.cpp`) over Vulkan
  resources (`vk_device.cpp`, `vk_renderer.cpp`). Shader translation/caches (`nvn_shaders.cpp`),
  pipelines (`nvn_pipeline.cpp`), prewarm (`nvn_prewarm.cpp`) and texture preparation (`nvn_texprep.cpp`) have
  their own workers and host caches.
- **Services and background threads.** Audio: audren renderer state, DSP and host sink threads
  (`src/services/audio.cpp`, `audren/`, `audio_xaudio2.cpp`, `audio_sdl.cpp`, `audio_paced.cpp`, `audio_wav.cpp`).
  Input: `src/services/hid.cpp` (200 Hz sampling thread), `src/gfx/input.cpp`, `play.cpp` `PlaySource`.
  Files: `src/services/fs.cpp` and `fs_volume.cpp` (commit + copy-on-write work folder + two-phase `.journal` /
  `.commit` with roll-forward). Mods: `mods_dll.cpp` loads code-mod DLLs at play start and calls `nxmod_init` at
  the first frame boundary; `src/core/hooks.cpp` holds inline/mid/entry hook chains; `mod_nxp_host.cpp` exposes
  the NXP host to Trinity plugins; static mod libraries register through `mod_*` services. Diagnostics: watchdog,
  memory guard, sampler, soak and hitch loggers run host threads.
- **Screenshots.** `Renderer::capture_next_frame` (`vk_renderer.cpp`) copies the next presented frame through the
  render thread, and `save_png_rgba` writes PNG. `request_screenshot(path, include_overlay=false)` and
  `capture_next_frame(..., include_overlay=false)` skip the overlay hook for the capture frame; a clean request
  raised from inside the overlay hook is deferred to the next frame so F1/F6 are never baked into the image. The
  default screenshot path still includes the overlay. `tests/gfx/test_gfx_overlay.cpp` covers both paths.
- **Launcher boundary.** The launcher is a separate process. The F10 in-game window reads the runtime log, config
  and slot files from disk; its only process control is `ingame.rs::session::set_paused` / `stop` (Windows
  `SuspendThread`/`ResumeThread`/`TerminateProcess`) for pause and restart. There is no runtime RPC and no save/load
  command channel. Suspending every host thread from outside pauses the process, but it is not a checkpoint: no
  register, stack, GPU or service state is captured, and the launcher must never serialize game memory. A future
  launcher request must go through a runtime-owned control interface (section 4).

### State ownership summary

| State | Owner and implementation | Lifetime |
| --- | --- | --- |
| Guest registers, TLS, exclusive monitor | `KThread::ctx`, `KThread::tls/tp_block` (`kernel.h`, `thread.cpp`) | Per guest thread, host heap |
| Guest stacks and heap | `mem::alloc_kernel`, NSO heap (`memory.cpp`, `svc_memory.cpp`) | Guest memory, identity mapped |
| Module images and identities | `game-build/weavecore/src/weavecore_main.cpp`, `loader/module.cpp` | Process lifetime; no content hash stored yet |
| Kernel handles, events, waits | `src/kernel/handles.cpp`, `kernel_sync.cpp`, `KEvent` | Process lifetime; waits also in host mutex/cond |
| NVN objects and GPU device | `src/gfx/nvn/nvn_objects.cpp`, `nvn_gpu.cpp`, `vk_device.cpp`, `vk_renderer.cpp` | Device/process lifetime |
| Audio, input, files, mods | `src/services/audio*`, `hid.cpp`, `fs*.cpp`, `mods_dll.cpp`, `mod_nxp_host.cpp` | Process lifetime; guest buffers in guest memory |
| Overlay, manager, hotkeys | `src/gfx/overlay.cpp`, `play_save_state_ui.cpp`, `save_state.cpp` | Host only; recreated on demand |

## 2. What must be captured: subsystem capability matrix

Classes: **1** directly serializable once quiesced; **2** reconstructible from other captured data or live
devices; **3** requires subsystem quiescence or synchronization; **4** requires explicit reinitialization after
load; **5** unsupported or unsafe to restore with the current architecture.

The same rows are returned by `nxrt::save_state::subsystem_matrix()` (`src/save_state/capability_matrix.cpp`); every
row still has `restorable_today = false`, and production `capabilities()` returns `capture = false`, `restore = false`,
because full-game capture and restore are not enabled. The restricted checkpoint path described below registers only
the `guest_memory` v1 and `execution` v1 subsystems and the cooperative execution barrier; it is exercised by fixture
and checkpoint-lifted module tests, not as a production save-state path.

| Subsystem | Class | Implementation path (owner) | Why / what restore needs |
| --- | --- | --- | --- |
| `guest.memory`: guest memory regions and mappings | 1 | `src/mem/memory.cpp`; `src/kernel/svc_memory.cpp` | Identity-mapped regions with known bases; needs every writer stopped, committed-page/protection descriptors and alias pages recorded once. |
| `guest.context`: per-thread guest registers (`Ctx`) | 1 | `include/nxrt/kernel.h`; `src/kernel/thread.cpp` (`host_thread_main`) | Plain data in `KThread::ctx`; only valid when the thread is frozen at a known point. |
| `guest.threads`: thread objects, TLS, stacks, priorities | 1 | `src/kernel/thread.cpp` (`thread_create`); `src/kernel/svc_thread.cpp` | Names, priorities, core masks, entry arguments, TLS blocks and guest stack ranges live in `KThread` and guest memory. |
| `guest.modules`: module list and executable identity | 1 | `game-build/weavecore/src/weavecore_main.cpp`; `src/loader/module.cpp` | Bases and `NxModule` ABI are known; no ExeFS content identity is computed or stored yet. |
| `runtime.config`: configuration and mod list | 1 | `src/diag/config.cpp`; `src/services/mods_dll.cpp`; `mod_info.cpp` | Resolved values are readable; `modapi::mod_fingerprint()` publishes a deterministic identity of the enabled mods in loader order for the snapshot gate. |
| `game.metadata`: scene, chapter, map, playtime, frame | 1 | `games/fortunesweave/*.cpp` (no publication path yet) | Needs a game hook that publishes a stable scene id and session playtime; slot metadata fields are never filled today. |
| `thread.host_stacks`: native stacks and lifted continuations | 5 | `src/kernel/thread.cpp` (`host_thread_main`); `src/platform/win32/platform_win32.cpp` and `src/platform/posix/platform_posix.cpp` (`thread_start`) | Lifted C++ calls nest on 64 MiB host stacks (128 MiB main) with return addresses and locals; copying `Ctx` and memory cannot rebuild them. |
| `thread.sync`: wait state, events, mutex words, handle table | 3 | `src/kernel/kernel_sync.cpp`; `handles.cpp`; `kernel.h` | Waiters sit on host condition variables and mutexes with guest-memory words; a stop-the-world barrier must park every waiter and rebuild host waits. |
| `time.clocks`: tick, timers, sleeps, frame limiter | 3 | `src/kernel/time.cpp` (`system_tick`); `kernel_sync.cpp` (`block_on_wake`); `src/gfx/frame_limiter.cpp` | The host monotonic clock feeds the guest tick; pending sleeps and pacing must be rebased from the captured tick. |
| `input.state`: devices, held buttons, pending events | 2 | `src/services/hid.cpp`; `src/gfx/input.cpp`; `play.cpp` (`PlaySource`) | Sampled from live devices at 200 Hz; transient edges are dropped at the capture boundary and held state is re-read. |
| `gpu.device`: Vulkan device, queues, swapchain, in-flight work | 4 | `src/gfx/vk_device.cpp`; `vk_renderer.cpp`; `nvn_gpu.cpp` | Device-lifetime handles and submitted work cannot be copied; capture must drain them, restore creates a new device, queues and swapchain. |
| `gpu.nvn_objects`: NVN objects, textures, buffers, pipelines | 4 | `src/gfx/nvn/nvn_objects.cpp`; `nvn_cmd_handles.cpp`; `nvn_gpu_texture.cpp`; `nvn_pipeline.cpp`; `nvn_shaders.cpp` | Guest-visible definitions reference host pools and caches; definitions and pool bytes must be replayed; shader/pipeline/prewarm caches are rebuildable. |
| `gpu.submission`: command queue, replay worker, render thread | 3 | `src/gfx/nvn/nvn_cmdq.cpp` (`worker_main`); `nvn_gpu.cpp` render thread; `nvn_replay.cpp` | Queues are host memory; worker and render thread must drain before capture. |
| `audio.state`: renderers, voices, wave buffers, position | 4 | `src/services/audio.cpp`; `audren/`; `audio_sink.cpp`; `audio_xaudio2.cpp`; `audio_sdl.cpp` | Wave buffers are in guest memory, but renderer objects, DSP threads and the host device do not survive; playback resumes approximately after rebuild. |
| `fs.handles`: open files, save volume, save journal | 3 | `src/services/fs.cpp`; `src/services/fs_volume.cpp` | Handles are service state; pending I/O must finish, files reopen by path, and the copy-on-write save journal must be consistent on disk. |
| `io.streaming`: texture prep, shader compile, preload pack, prewarm | 3 | `src/gfx/nvn/nvn_texprep.cpp`; `nvn_prewarm.cpp`; `nvn_shaders.cpp` (`pack_build`) | Background queues and caches must drain; pending work is dropped or re-queued after restore, never serialized. |
| `mods.hooks`: code mods (DLL), hook chains, NXP/Trinity plugins | 5 | `src/services/mods_dll.cpp`; `mod_nxp_host.cpp`; `src/core/hooks.cpp` | Hook registrations follow deterministic load order; the snapshot mod fingerprint covers each enabled mod's folder, manifests, code bytes and RomFS file bytes, but native plugin objects, heaps and captured interfaces are host memory and cannot be copied. |
| `runtime.globals`: host statics, allocator, C++ runtime, TLS | 5 | `src/**` (host static and thread-local storage) | Process-lifetime C++ objects and allocator/TLS state are not guest memory; only a fresh process with rebuilt subsystems is safe. |
| `presentation.overlay`: F1 overlay, manager, ImGui state | 4 | `src/gfx/overlay.cpp`; `play_save_state_ui.cpp`; `ui_theme.cpp` | Host-only UI state, recreated after restore; capture screenshots need an overlay-free frame. |

The launcher window and its F10 in-game menu are outside the runtime and never part of a state. Network services are
offline by default (`[net] offline = true`) and carry no state.

## 3. Snapshot format and compatibility gate

### Slot storage

- Default folder: `SaveStates/` under the launcher data folder (`%APPDATA%\EmblemWeave\SaveStates` on Windows,
  `$XDG_CONFIG_HOME/EmblemWeave/SaveStates` or `~/.config/EmblemWeave/SaveStates` on Linux). Override order:
  `NXRT_SAVE_STATE_DIR` environment variable, `storage_dir` in `save_states.ini` (`NXRT_SAVE_STATE_SETTINGS`
  overrides that file), `[save_state] storage_dir` in `emblemweave.ini`, then the default. The launcher resolves the same
  order.
- Slot folders `slot1`..`slot5` (the scanner takes a count, so storage is extensible): `state.ewstate`,
  `screenshot.png`, `thumbnail.jpg` (documented layout; the manager downsamples `screenshot.png` in software and
  no code writes `thumbnail.jpg` yet), `metadata.json`.
- Metadata JSON: schema, slot, name, `saved_at`, `last_loaded`, scene, game build, runtime version, mod
  fingerprint, playtime, captured frame, sizes, screenshot dimensions, checksum, `capture_complete`, `blocker`,
  `compatible` (always `false`: a valid container is not semantic compatibility), format `ewstate`.
- Slot statuses: Empty, Ok ("Valid container", structural only), Missing metadata, Missing screenshot, Corrupted,
  Incompatible, Incomplete. Scan validates the container checksum/schema, the capture-complete flag and that the
  PNG header is readable.

### Container `state.ewstate` (schema 1)

```
"EWSTATE1" | u32 schema | u32 section_count | section_count x (u8 tag_len | tag | u64 data_len)
| u64 checksum | concatenated payload bytes
```

Little-endian. Limits: 64 sections, tag 1..32 bytes, 16 GiB total. Checksum is FNV-1a 64 over all payload bytes.
Writes go to a temporary file in the same folder and replace the target atomically (`MoveFileExW` with replace on
Windows, `rename` on POSIX), so a failed write leaves the old slot intact. `read_container` verifies magic,
schema, table bounds, exact size and checksum and reports `BadMagic`, `UnsupportedSchema`, `Truncated`, `Corrupt`,
`TooLarge`, `TooManySections` or `Io`.

### Required manifest section (`manifest`, bytes `EWMF`)

Every loadable state must carry exactly one section tagged `manifest`. The codec and the gate live in
`src/save_state/snapshot_format.cpp`. Layout (little-endian):

```
"EWMF" | u32 format_version (=1) | u32 runtime_abi | u64 captured_frame | u64 captured_tick | u8 capture_complete (0/1)
u16 len + runtime_version | u16 len + game_id | u16 len + game_build | u16 len + platform | u16 len + mod_fingerprint
u16 feature_count | feature_count x (u16 len + feature)
u16 section_count | section_count x (u16 tag_len + tag | u8 required | u64 size | u64 checksum)
```

Rules enforced by `encode_manifest` / `decode_manifest`: identity strings are non-empty and at most 512 bytes;
features are 1..96 bytes, unique, at most 64; sections are at most 64, tags 1..32 bytes, unique, never `manifest`;
the whole manifest is at most 64 KiB; no trailing or missing bytes. Each section entry carries its size and
FNV-1a 64 checksum, so an optional section can be skipped without reading it and a present one is checked on its
own. FNV checks detect corruption and mismatch, not deliberate tampering; a cryptographic hash and signature are
out of scope for this round.

| Manifest field | Source today | Compatibility rule |
| --- | --- | --- |
| `format_version` | `kManifestFormat = 1` | Must equal 1; any other value is `UnsupportedManifest`. |
| `runtime_abi` | `kSnapshotAbi = 1` | Must equal the reader's snapshot ABI. |
| `runtime_version` | `current_support()`: host id + build commit (`NXRT_HOST_ID`, `NXRT_BUILD_COMMIT`; `+unknown` when unset) | Exact match. |
| `game_id` | `nxrt::game::info().id` (`fortunesweave`) | Exact match; a legacy snapshot with `fefw` is accepted when the game build matches. |
| `game_build` | `game_identity::current().build`: the authoritative 20-byte NSO build ID from the ExeFS `main` header at `0x40:0x54` (`NSO0` magic) as `nso:<40 upper hex>`; or, when `main` is not an NSO binary, the clearly labeled deterministic fingerprint `exefs-fnv1a64:<16 lowercase hex>` over the sorted ExeFS files; empty when no exefs main is configured or found (unknown). The game module lists supported build IDs and their game versions (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77` = `131072`). No game file is written. The fallback fingerprint cache is reused only when the exefs path, file list, sizes and modification times all validate. | Exact match. An empty reader `game_build` returns `GameBuildUnknown`, never a pass: unknown is not compatible. A different known build returns `GameMismatch`. |
| `platform` | Compile target (`windows-x64`, `linux-x86_64`, ...) | Exact match. |
| `mod_fingerprint` | `modapi::mod_fingerprint()`, format `mods:v2:<16 lowercase hex digits>`: FNV-1a 64 over the enabled mods in `installed_mods()` load order, each folder name, `emblemweave.json`/`plugin.json` contents, code tree (relative path, size and file bytes), RomFS tree (relative path, size and file bytes), every other mod-owned file outside `exefs/`, `lib/`, `romfs/` and `.emblemweave-storage/` (root or nested configuration and data files; excluding the manifests, `.emblemweave-*` launcher metadata and presentation files: images, `.md`, `.rtf`, `.pdf`) and the mod-owned `.emblemweave-storage/` tree (paths, sizes, bytes). `mods:none` when no mod is enabled; `mods:unreadable` when the walk fails. Disabled folders (leading `-` or `_`) are excluded. FNV-1a is a compatibility identifier, not cryptographic integrity protection. | Exact match, reject-only: enabling, disabling, reordering, updating, adding a mod, or changing a manifest, code library, RomFS file, any other mod configuration/data file or `.emblemweave-storage/` state by even one byte with the same size changes the fingerprint and rejects the snapshot with `ModMismatch`. There is no override path in `validate_snapshot()` / `validate_slot_state()`; a future loader must never silently restore under a different fingerprint, and any explicit override would have to be a separate, clearly labeled user action. Older `mods:<16 hex>` fingerprints never match the v2 format. |
| `captured_frame`, `captured_tick` | Capture layer (not implemented) | Recorded for restore rebase and diagnostics; not compatibility keys. |
| `capture_complete` | Capture layer | Must be true; false is `IncompleteCapture`. |
| `required_features` | Capture layer (`memory.regions.v1`, `contexts.v1`, ...) | Every listed feature must be implemented by the reader; none are implemented today. |
| `sections` | Capture layer | Each non-manifest section listed with `required`, size and checksum. |

### Validation and rejection

`validate_snapshot(sections, reader)` is the single gate a loader must call after `read_container` and before any
runtime mutation. `current_support()` builds the reader side. Checks run in this order and return the first
failure with a readable reason:

| Order | Reject code | Condition |
| --- | --- | --- |
| 1 | `MissingManifest` | No section tagged `manifest`. |
| 2 | `BadManifest` | Two manifest sections; manifest bytes are not `EWMF`; truncated, trailing or malformed manifest; empty identity field. |
| 3 | `UnsupportedManifest` | Manifest format is not 1. |
| 4 | `BadManifest` | Two non-manifest sections share one tag. |
| 5 | `UnlistedSection` | The container has a section the manifest does not declare. |
| 6 | `IncompleteCapture` | `capture_complete` is false. |
| 7 | `UnsupportedPlatform` | Platform string differs. |
| 8 | `RuntimeAbiMismatch` | Snapshot ABI differs. |
| 9 | `RuntimeVersionMismatch` | Runtime build string differs. |
| 10 | `GameBuildUnknown` | The reader's game build identity is empty (unknown); unknown is not compatible. |
| 11 | `GameMismatch` | Game id or executable identity differs. |
| 12 | `ModMismatch` | Mod fingerprint differs (reject-only; no override). |
| 13 | `MissingRequiredFeature` | The manifest needs a semantic feature the reader does not implement. |
| 14 | `UnsupportedRequiredSection` | The manifest marks a section required that the reader does not know. |
| 15 | `MissingRequiredSection` | A section marked required is absent. |
| 16 | `SectionMismatch` | A present section's size or checksum differs from its manifest entry. |
| 17 | `MissingRequiredSection` | A section the reader itself needs is absent, whichever way the manifest marked it. |

Unknown **optional** sections are allowed: if omitted they are skipped; if present their size/checksum is still
checked and their bytes are never interpreted. Unknown **required** features or sections are refused, so a newer
writer cannot be read as if it were older. `Reject::None` is returned only when every check passes.

`validate_slot_state(storage_dir, slot, reader)` is the slot-level wrapper: it scans the slot, reads
`state.ewstate` and runs `validate_snapshot`. An empty slot returns `EmptySlot`; a missing, truncated, bad-magic,
wrong-schema or bad-checksum container returns `InvalidContainer` before the manifest checks run. It never modifies
the slot. It is the function a loader or the F6 manager will call; the UI does not call it yet because restore
does not exist.

`current_support()` reports `runtime_abi = 1`, the platform, the runtime build string, the registered game id,
the game build identity from `game_identity::current().build` (`nso:<40 hex>`, the labeled `exefs-fnv1a64:<16 hex>`
fingerprint, or empty when unknown) and the mod fingerprint (`mods:none` with no enabled mods, otherwise
`mods:v2:<16 hex>` from `modapi::mod_fingerprint()`). It still leaves the features and required-section lists empty,
because no snapshot feature is implemented yet. Therefore validation refuses every real snapshot this build could
produce; that is deliberate and matches `capabilities()`. The validator, manifest codec, game identity, mod
fingerprint gate and matrix are real, tested groundwork for the future capture/restore serializer, not a loadable
feature. Snapshot validation tests cover an unchanged mod configuration, a changed one (`ModMismatch`), a known game
build (`GameMismatch` on another build) and an unknown game build (`GameBuildUnknown`; empty is never a pass).
FNV-1a 64 checks and fingerprints detect accidental mismatch only; they are not cryptographic integrity or
anti-tamper protection.

## 4. Architecture: ownership and modules

```
+------------------------------- Runtime process (weavecore.exe) ---------------------------------+
|  guest threads: lifted C++ on host stacks      render thread (nvn_gpu)   cmdq worker       |
|        |  frame boundary: update_hook (play.cpp)       ^  NVN submissions                   |
|        |                                               |                                    |
|        v                                               |                                    |
|  +------------------------------- nxrt::save_state (runtime owns all state I/O) ---------+  |
|  | existing: container codec, manifest, validate_snapshot, slots, metadata, hotkeys    |  |
|  | existing: F6 Save State Manager, F1 overlay theme/localization, capability gate     |  |
|  | FRAMEWORK: SnapshotCoordinator (ordering, chunks, barrier interface, rollback)       |  |
|  | TO BUILD: runtime subsystems + stop-the-world barrier (quiesce -> capture/restore)   |  |
|  | TO BUILD: restore path in a fresh process (validate -> rebuild subsystems -> resume) |  |
|  | TO BUILD: runtime control interface (local request/result; session-scoped)          |  |
|  +----------------------------------------------------------------------------------------+  |
+----------------------^-----------------------------------------------------------------------+
                       |  requests (save/load/status); results; never process memory
+----------------------+------------------- Launcher process (emblemweave) ------------------+
|  Save states tab (save_states.rs): list slots, thumbnails, metadata, rename, delete,        |
|  open folder; reads files only; Load disabled until runtime reports restore available        |
|  F10 in-game window (ingame.rs): display; pause = SuspendThread/ResumeThread (not a state)   |
+----------------------------------------------------------------------------------------------+
```

Ownership boundaries:

- **Runtime snapshot serialization** (runtime, `src/save_state/`): `SnapshotCoordinator` supplies the registry,
  dependency-ordered capture/restore, versioned subsystem chunks, an `ExecutionBarrier` interface, validation before
  mutation, busy rejection and rollback, and `capture_slot()` commits through `commit_slot()`.
  `register_runtime_checkpoint_subsystems()` registers real `guest_memory` v1 and `execution` v1 subsystems and the
  runtime execution barrier. They work only in `[execution] mode = resumable` with checkpoint-lifted modules; the
  production capability gate stays closed because checked-in game modules are not checkpoint-lifted and GPU, audio,
  filesystem, input, package, timer and mod state are not yet restore-capable. No production path calls the
  restricted runtime capture/restore path or writes `state.ewstate` and `metadata.json`.
- **Runtime snapshot restoration** (runtime, new-process boot path): validates with `validate_slot_state` (slot scan + container
  checksum + `validate_snapshot`), recreates host subsystems in dependency order, and reports success or failure.
  Fresh-process restoration of the restricted `guest_memory` + `execution` subsystem pair is implemented and tested
  for eligible lifted modules; the full new-process runtime boot path and launcher supervisor are not implemented.
  The launcher never restores state.
- **Launcher save-state management** (`apps/emblemweave/src/save_states.rs`, `pages/saves.rs`, `ingame.rs`):
  browsing, renaming, deleting, opening folders, copying info, showing status and thumbnails. It validates the
  container structure/checksum in Rust to flag corrupt slots, and requests save/load only through the future
  runtime control interface.
- **Slot metadata and screenshots**: `metadata.json` and `screenshot.png` are written by the runtime at capture;
  the launcher reads them. `thumbnail.jpg` is a planned slot file, generated at capture (or lazily by the runtime
  and launcher cache); the manager currently downsamples `screenshot.png` at display time.
- **Persistent storage** (`save_state.cpp`): per-slot folders under the launcher data folder, atomic temp+replace
  writes, no writes outside the storage folder. Each slot is independent; delete removes only that slot folder;
  rename rewrites only that slot's metadata atomically and refuses unsupported metadata schemas. `commit_slot()`
  writes a complete payload into `slotN.tmp-<pid>-<token>/`, verifies it, then swaps it in with two same-volume
  directory renames under a per-slot lock; `recover_slots()` (called at `play::start`) restores a missing slot from
  a single `slotN.old-*` backup, removes superseded backups, and removes staging folders left by dead processes.
  The capture coordinator that would supply the payload is still not implemented.
- **Hotkeys and input** (`save_state.cpp`, `play.cpp`, `overlay.cpp`, `play_save_state_ui.cpp`): SDL scancodes
  plus Shift/Ctrl/Alt bits, persisted in `save_states.ini`, rebind capture consumes key edges before the game,
  conflict rules include reserved keys (F1/F2/F9 bare, F3/F4/F10/F11/F12), repeat and release handling, and
  suppression while the overlay or a text field owns input.
- **Compatibility and integrity** (`save_state.cpp`, `snapshot_format.cpp`): container checksum (structural
  integrity), manifest (semantic compatibility), `validate_snapshot` and the slot-level `validate_slot_state`.
  The F6 manager and the launcher keep saying "Valid container" for a structurally valid slot and never present
  it as loadable.

## 5. Lifecycle and failure behaviour (target design)

### Save

1. A request comes from the in-process F6 manager/hotkey, or later from the launcher through the runtime control
   interface. The runtime owns the operation and reports progress and the final result.
2. The runtime waits for a safe point: the game's frame boundary (`update_hook` on the guest main thread), with no
   modal input/on-screen keyboard open. The screenshot is requested for the first frame after the capture point
   with overlays suppressed (`request_screenshot(..., false)` is implemented). A cooperative runtime checkpoint
   barrier now exists for eligible resumable modules (park every registered guest thread at a checkpoint, with
   busy/timeout/unsafe/shutting-down/unavailable outcomes); frame-boundary orchestration, host-worker drain and the
   screenshot request are not yet connected to it.
3. Quiesce in a fixed order: stop admitting new guest work at the checkpoint; drain the NVN recording worker and
   render thread to an idle presented frame; drain pending file I/O and quiesce the save volume (commit or
   roll-forward the journal); park audio renderers; drain texture-prep, prewarm, shader-pack and pipeline workers;
   park every guest thread at a defined checkpoint. Only the guest-thread checkpoint barrier exists (restricted
   resumable mode); NVN recording/render, audio, filesystem, texture/prewarm/shader workers and diagnostics are not
   yet covered.
4. Serialize into a staging folder `slotN.tmp-<pid>-<token>/` beside the slot: compute each section checksum,
   write `state.ewstate`, `screenshot.png` and `metadata.json` with `capture_complete = false`, flush every file,
   rewrite metadata with `capture_complete = true`, flush again. Commit under a per-slot lock with two same-volume
   directory renames: rename `slotN` to `slotN.old-<token>` if it exists, rename the staging folder to `slotN`,
   then remove the old folder. Files are never replaced one by one inside a live slot, so a failed or cancelled
   save leaves the previous slot intact. Recovery at next start or scan: if `slotN` is missing and exactly one
   `slotN.old-*` exists, rename it back to `slotN`; delete `slotN.tmp-<deadpid>-*` leftovers (the staging name
   carries the PID, the same rule as the shader-pack temp cleanup). **Step 4 is implemented as `commit_slot()` and
   `recover_slots()` (tested in `test_save_state.cpp`). The `SnapshotCoordinator` framework calls `commit_slot()` from
   `capture_slot()` after capture and manifest validation (also tested); restricted runtime subsystems and the
   execution barrier exist, but `capabilities()` stays false and no production path calls `capture_slot()`.**
5. Resume: release the barriers, resume audio/render and guest threads. Any failure or timeout deletes the staging
   folder and leaves the old slot intact. A slot-level lock plus a runtime-wide "operation in progress" flag makes
   a second save or load return busy instead of overlapping.

### Load

1. Validate first: read the container, run `validate_snapshot`, check that every required subsystem reports
   restore support. Refuse with the exact reason before touching the running game.
2. **Do not restore in place.** Pause the running process for the whole attempt (no guest execution, no file
   writes, so the save volume lock and save files cannot change) and start a fresh runtime process
   (`weavecore.exe --load-state <slot>`, new flag) that boots from the snapshot and must present a restored frame before
   reporting ready. The paused old process stays alive until the new process reports ready; it then stops cleanly.
   If validation or any restore step fails, the new process exits, the old process resumes unchanged, and the
   failure is reported. Keeping the old process paused is required: a running process could change save data or
   hold the per-folder save lock (`fs_volume.h` `save_folder_lock_name`). This is the only design that guarantees
   "a failed load never leaves a partially restored runtime" with the current host-thread architecture; an
   in-place restore would have to undo arbitrary host state on failure and is rejected.
3. Restore order in the new process, by dependency: configuration/log/diagnostics; fixed guest address space
   reservations; graphics device, queues and swapchain; module images (identity verified against the manifest);
   guest memory regions and aliases; guest threads/TLS/guest stacks and captured contexts at the checkpoint;
   kernel handles, events, mutex words and waits; clocks and timers rebased from `captured_tick`; NVN objects and
   GPU pool data replayed over new Vulkan objects; audio renderers and sinks; input state; file handles reopened
   by path; mods/hooks and game hooks registered in deterministic order; overlay and window created; first frame
   presented; guest execution released.
4. A failure at any step aborts the new process and reports which step failed. The snapshot file is read-only and
   never modified by a load. A crash during load affects only the new process.

## 6. Required runtime changes

Ordered by dependency; the execution checkpoint is the hard blocker.

1. **Execution checkpoint model (R1).** Lifted code must stop leaving guest-live state on host call stacks:
   either lifted functions run with guest-visible stacks (locals, return chains and callee-saved state in guest
   memory, host stack used only as scratch), or execution moves to a resumable dispatcher whose continuation is a
   guest `(function, pc, ctx)` tuple. Add a checkpoint hook at a defined function entry so a guest thread can park
   with a restorable continuation. Files: `recomp/include/nxrecomp/ctx.h`, the lifter in `recomp/`,
   `src/core/dispatch.cpp`, `src/kernel/thread.cpp`.
   *Restricted implementation (done for eligible lifted modules):* opt-in `[execution] mode = resumable` lifts an
   eligible module with `GameConfig.checkpoint` (`recomp/nxrecomp/config.py`), entry and post-call (BL/BLR/SVC return)
   `nx_checkpoint_site` polls (`recomp/include/nxrecomp/ctx.h`, `opt.py`, `program.py`), generated `u_<fn>(c,
   resume_pc)` resume cases and `nxckpt_<name>` descriptors. At capture, active `Ctx` plus guest memory are recorded
   and outer guest frames are reconstructed from generated CFI/unwind tables; no native host stack is serialized.
   Restore dispatches each stored guest frame to `f_` (Entry) or `u_<fn>` (Call) and returns through native
   epilogues (`runtime/src/core/execution.cpp`). Checked-in game modules are still legacy-lifted and are rejected;
   `thread.host_stacks` remains class 5 for them, and whole-game re-lifting is outstanding.
2. **Stop-the-world coordinator (R2).** A runtime-owned barrier that parks all guest threads at checkpoints and
   drains/parks every host worker: NVN recording worker (`nvn_cmdq.cpp`), render thread (`nvn_gpu.cpp`), audio
   sinks/DSP, filesystem, texture prep (`nvn_texprep.cpp`), prewarm (`nvn_prewarm.cpp`), shader-pack write
   (`nvn_shaders.cpp`), pipeline compile workers, diagnostics. Verify quiescence (counts, queues empty, no thread
   inside lifted code or a hook) before capture and after restore. Files: `kernel_sync.cpp`, `thread.cpp`,
   `nvn_cmdq.cpp`, `nvn_gpu.cpp`, audio/fs/nvn worker files. OS-level thread suspension is not acceptable: a
   thread may hold runtime locks or sit inside a C++ call.
   *Restricted implementation (guest threads only):* real barrier in `execution.cpp` distinguishes Quiesced,
   Busy, TimedOut, Unsafe, ShuttingDown and Unavailable; polls park at safe sites, kernel waits and host imports
   reject as unsafe, module registration/descriptor/FDE consistency is validated. Host workers (NVN, audio, FS,
   texture/prewarm/shader, diagnostics) are not yet part of the barrier.
3. **Memory serialization (R3).** Region descriptors from `mem/memory.cpp`: committed pages, protections, vm-map
   states, kernel region (TLS blocks, main stack), heap alias views and shared memory deduplicated to one copy;
   streaming reader/writer with bounds checks and layout validation on load (`svc_memory.cpp`).
   *Restricted implementation:* `guest_memory` v1 captures tracked committed fixed segments, heap page bitmap,
   classes and bytes, heap aliases, VM metadata blocks and the kernel heap cursor, validates before mutation and
   restores with rollback support; it does not yet cover every guest memory/service region.
4. **Executable and mod identity (R4).** `current_support()` now copies `game_build` from
   `game_identity::current()` (NSO build ID from the ExeFS main header, or the labeled exefs fingerprint, or empty
   when unknown) and `mod_fingerprint` from `modapi::mod_fingerprint()` (v2: enabled folders in load order, manifests,
   code bytes, RomFS path/size/content, other mod configuration/data files and `.emblemweave-storage/` state). A separate NXP
   plugin identity and a full multi-module cryptographic ExeFS hash remain future work; every real state is still
   refused because capture/restore features are not implemented and `required_features`/sections are empty. Any future
   `publish_identity(game_build, mod_fingerprint)` path stays compatibility-gated and reject-only. Files:
   `services/game_identity.cpp`, `save_state/snapshot_format.cpp`, `mods_dll.cpp`, `mod_nxp_host.cpp`, `hooks.cpp`.
5. **Game metadata and host-side game state (R5).** A game hook that publishes scene/chapter/map id, playtime and
   frame at the frame boundary, and a reset path for game-module statics after restore (for example the input
   caches in `fortunesweave_game.cpp`, `fortunesweave_filecache.cpp`, prompt/menu state). Files: `games/fortunesweave/*.cpp`.
6. **NVN/Vulkan rebuild (R6).** Enumerate live NVN objects and guest-visible definitions (`nvn_objects.cpp`,
   `nvn_cmd_handles.cpp`, `nvn_gpu_texture.cpp`, `nvn_pipeline.cpp`), capture guest pool backing bytes, and recreate
   Vulkan pools, images, buffers, descriptors and pipelines after restore (`nvn_gpu.cpp`, `vk_device.cpp`,
   `vk_renderer.cpp`). Shader/pipeline/prewarm caches are keyed host caches and may be reused by content hash;
   they are never serialized as device objects. Recreate swapchain and presentation state.
7. **Audio, input, files, timers (R7).** Rebuild audren renderers and host sinks, re-queue wave buffers from
   guest memory, resample input, drain and reopen files, and rebase the guest tick/deadlines from `captured_tick`.
   Files: `services/audio*.cpp`, `audren/`, `hid.cpp`, `fs.cpp`, `fs_volume.cpp`, `kernel/time.cpp`,
   `kernel_sync.cpp`.
8. **Mods and Trinity policy (R8).** Re-run deterministic mod loading and hook registration after restore. Because
   native code-mod and NXP plugin state is host memory (class 5), a load must be refused when a stateful code mod
   or plugin is active unless that mod declares itself stateless; the manifest mod fingerprint already forces the
   same mod set. Files: `mods_dll.cpp`, `mod_nxp_host.cpp`, `hooks.cpp`.
9. **Runtime control interface and supervisor flow (R9).** A runtime-owned local endpoint or request file
   (session id, command, slot, result, error) that the launcher can call for save/load/status. It must be
   authenticated to the running session and must never accept memory addresses or raw bytes from the launcher.
   Interface shape: a local endpoint (named pipe on Windows, Unix domain socket on Linux) named by the session id,
   with a random per-launch token given only to the launcher that started the process. One JSON line per request
   `{id, cmd: "save"|"load"|"status", slot}` and one response `{id, ok, code, message}`; the payload is limited to
   the command and slot number. The runtime main thread owns the operation: a request while another save or load
   runs returns `busy`; save is refused with the `capabilities()` blocker; load is refused unless
   `validate_slot_state` returns `None`. The launch path gains `--load-state` and the "start new process, stop old
   only on ready" supervisor. Files: new `src/save_state/control.cpp`, `weavecore_main.cpp`, the launcher's runtime
   launcher and `ingame.rs`.
10. **Overlay-free screenshot and slot extras (R10).** Overlay suppression for the capture frame is implemented
    (`request_screenshot` / `capture_next_frame` with `include_overlay=false`, tested). Still open: generate
    `thumbnail.jpg`; fill scene/playtime/game metadata; add progress/cancel UI only after capture works. Files:
    `vk_renderer.cpp`, `gfx.h`, `tests/gfx/test_gfx_overlay.cpp`, `play_save_state_ui.cpp`.

## 7. Unsupported or unresolved subsystems

- **Legacy game lifted modules and continuations** (class 5): the main blocker for full game states. Checked-in
  game modules are legacy-lifted (native host call stacks, return chains, locals and callee-saved state); raw stack
  copies contain host code addresses, C++ objects, host heap pointers and Vulkan handles and cannot be relocated or
  re-entered. Only checkpoint-lifted modules in `resumable` mode are eligible; the full game is not yet re-lifted.
- **Kernel waits and host service calls at checkpoints**: a guest parked in a kernel wait or host import is
  rejected as Unsafe; wait/SVC continuations are not implemented (`execution_records` WaitRecord/EhRecord arrays
  are zero in format v1).
- **Graphics, audio, filesystem, input, package, timers and mod state**: no capture/restore callbacks or
  reconstruction ordering exist yet for NVN/Vulkan objects, audren/sinks, open files/save volume, HID state,
  mounted packages, clocks/timers or code mods/plugins.
- **Native host wait state** in `KThread` (`cv`, wait flags), C++ exception/unwind state, thread-local host
  storage and statics, allocator state (class 5).
- **Code mods, NXP/Trinity plugin state** (class 5): hooks are reproducible, plugin native state is not.
- **Vulkan device, queues, swapchain and in-flight work** (class 4): rebuilt from definitions, never copied.
- **Audio device/sink and DSP state** (class 4): rebuilt; playback position is approximate.
- **In-place restore**: rejected; restore must run in a fresh process.
- **Timer exactness**: waits rebase to the captured tick; gameplay should stay frame-driven, and timer-sensitive
  behavior needs testing.
- **Linux**: the POSIX save-state paths (transaction renames, stale-PID cleanup, fsync, atomic replace) compile
  and the `save_state` and `gfx_overlay` test groups pass in the WSL Linux build; live display behavior, Linux
  AppImage packaging and game capture/restore are not verified.
- **Launcher pause** (`ingame.rs::session::set_paused`): an external pause only, Windows-only, not a checkpoint
  and not usable for save states.

## 8. Phased implementation plan

| Phase | Goal | Exit criterion |
| --- | --- | --- |
| 0. Groundwork (done) | Audit, container, manifest and validator, capability matrix, slots, hotkeys, manager, honest gate, tests. | Tests pass; `validate_snapshot` classifies every incompatible/incomplete case; capture/restore still refused. |
| 1. Identity and metadata | ExeFS module hash, mod fingerprint, game metadata hook, reset of game statics, overlay-free screenshot (done), `thumbnail.jpg`. | `current_support()` reports real build/mod identities; manifest fields filled in a dry-run (capture still disabled); no game behavior change. |
| 2. Execution checkpoint | R1 and R2: guest-stack or resumable lifted ABI, checkpoint hook, stop-the-world barrier covering all guest threads and host workers. | A headless scripted route can stop at a checkpoint, capture guest memory/contexts, and restore into a fresh process to the same guest state; no host-stack dependency remains. **Restricted part done:** checkpoint lift mode, cooperative guest-thread barrier, CFI frame reconstruction and fresh-process restore verified with lifted fixture tests. **Open:** full-game re-lift, kernel-wait continuations and host-worker barriers. |
| 3. Kernel and host state | Memory descriptors, threads, kernel objects, sync, timers, files/save volume, input, mods re-registration (R3, R5, R7, R8). | Save, quit, load in a fresh process and continue the same route on Windows; corruption and failure tests show old state untouched. |
| 4. GPU and audio | NVN/Vulkan rebuild and audio rebuild (R6, R7); rendered frame comparison. | Restored frame matches the reference within a pixel tolerance; VRAM and GPU time within budget; gameplay continues past the load point. |
| 5. Productization | Launcher control interface and supervisor flow (R9), progress/cancel (R10), compression/streaming, Linux, long-session and cross-build tests. | Launcher Save/Load works only through the runtime interface; F6 Save/Load unlock automatically when `capabilities()` reports both; Linux and soak results recorded. |

No phase enables the Load UI or `capabilities()` before the runtime path exists and is tested. Phase 1 can start
without the execution model change because it is independently useful and testable.

## 9. Tests for the groundwork

C++ (`runtime/tests/gfx/test_save_state.cpp`, group `save_state`, `nxrt_gfx_tests`):

- Existing: capabilities, hotkeys and conflicts, settings round trip, metadata JSON, container round trip and
  corruption, atomic writes, five-slot status classification, rename/delete isolation, hotkey dispatch, headless
  manager UI with blockers.
- Added in this round:
  - `capability_matrix_lists_every_class_and_reports_nothing_restorable`: unique ids, all five classes present,
    no row claims restorability, `current_support()` reports ABI/platform and no invented build/mod identity
    (an unknown game build stays empty; the mod fingerprint is the real enabled-mod scan).
  - `manifest_round_trips_and_rejects_invalid_fields`: encode/decode round trip; rejects empty identity fields,
    duplicate/self/oversize section tags, duplicate/empty/too many features, more than 64 sections; decode rejects
    bad magic, truncation, trailing bytes and unsupported format; incomplete flag round-trips.
  - `validation_accepts_matching_snapshot_and_handles_optional_sections`: matching snapshot passes; unknown
    optional section absent or present is accepted; unknown required section is refused; reader-required section
    marked optional still must be present.
  - `validation_rejects_incompatible_incomplete_and_corrupt_snapshots`: every reject code is produced by its
    condition (missing/bad/duplicate/unsupported manifest, incomplete capture, platform, ABI, runtime build,
    game id/build, mods, missing feature, unknown required section, missing required section, unlisted section,
    size/checksum mismatch, duplicate container section).
  - `manifest_survives_container_round_trip_and_byte_tampering_is_caught`: manifest state written and read through
    the container validates; a flipped container byte fails the container checksum as `Corrupt`.
  - `manifest_wire_layout_matches_golden_bytes`: a hand-computed EWMF byte vector checks field order, little-endian
    encoding and lengths against the documented layout, and decodes back to the same fields.
  - `manifest_boundaries_accept_exact_limits_and_refuse_one_more`: 512-byte identity, 96-byte feature, 64 features,
    32-byte section tag and 64 sections are accepted; one byte or one item more is refused.
  - `validate_slot_state_checks_slots_and_refuses_incompatible_ones`: a real slot folder passes; an empty slot gives
    `EmptySlot`; a mod mismatch gives `ModMismatch`; `current_support()` refuses the readable slot because it has no
    identity yet; a flipped state byte gives `InvalidContainer`.
  - `commit_slot_writes_verified_slot_and_overwrites_atomically`: commits a manifest-valid slot with matching
    metadata, checksum and screenshot; rejects invalid payloads without touching the existing slot; overwrites with
    backup cleanup and leaves other slots untouched.
  - `recover_slots_repairs_interrupted_commit_and_cleans_stale_folders`: restores a slot from a single `.old-*`
    backup after an interrupted swap, removes dead-PID/malformed staging folders and superseded backups, and refuses
    ambiguous backups instead of guessing.
  - `concurrent_commits_to_one_slot_stay_consistent`: two threads commit to the same slot; both succeed under the
    per-slot lock and the surviving slot is internally consistent.
  - Coordinator framework tests (`src/save_state/snapshot_coordinator.cpp`): dependency ordering and invalid
    registries/cycles/unknown dependencies; capture/restore of emulated memory plus host-side reconstructed resources
    through an `ExecutionBarrier` (quiesce before capture/restore, resume on every path, including refused quiesce);
    rejection before quiesce for incompatible, incomplete, truncated, missing, unknown-version and corrupt subsystem
    data with no state mutation; rollback of partially applied restores, including callback exceptions
    (`std::bad_alloc`), a failing rollback reporting `RollbackFailed`, and recovery on the next restore; capture
    failures; `capture_slot()`/`restore_slot()` round trips over repeated cycles with manifest-derived metadata,
    transactional old-slot preservation on failure, refusal of non-`Ok` slots (corrupt metadata, missing screenshot),
    and busy rejection for overlapping operations across threads.
- `tests/gfx/test_gfx_overlay.cpp` (`gfx_overlay` group) adds
  `clean_capture_omits_the_open_overlay_and_defers_requests_from_inside_it`: an ordinary capture includes the open
  overlay, an `include_overlay=false` capture is pixel-identical to the overlay-free baseline and skips the overlay
  draw, and a clean request made from inside the overlay hook is deferred to the next frame.
- Rust launcher tests (`apps/emblemweave/src/save_states.rs`) are unchanged and still cover slot scanning,
  container verification, rename/delete and storage resolution. The launcher does not parse the manifest yet.

Restricted runtime checkpoint tests (`runtime/tests/test_checkpoint_runtime.cpp`, group `checkpoint_runtime`,
`nxrt_tests`; fixture generated by `recomp/tools/gen_checkpoint_fixture.py` into
`runtime/tests/fixtures/checkpoint_guest.inc` with real lifted `entry`/`mid`/`leaf` functions and CFI tables):

- `end_to_end_capture_continue_and_fresh_restore`: starts a real lifted guest thread, advances state, captures
  through `SnapshotCoordinator` + real runtime execution barrier/registered `guest_memory` + `execution` subsystems,
  continues guest execution, captures again, serializes an `EWSC` container, launches a fresh child process that
  restores through the runtime and resumes to advance the guest counter further.
- `multi_thread_barrier_and_fresh_restore`: two real lifted guest threads are quiesced and captured together, then
  restored and resumed in a fresh child with both thread objects and their guest stacks intact.
- `barrier_rejects_loaded_legacy_module`, `barrier_distinguishes_unavailable_busy_and_wrong_mode`,
  `barrier_times_out_for_non_polling_thread`, `barrier_rejects_kernel_wait_as_unsafe`,
  `barrier_rejects_non_thread_kernel_object_handle`: every barrier outcome (Quiesced, Busy, TimedOut, Unsafe,
  ShuttingDown, Unavailable) and rejection of legacy/uncovered modules, wrong execution mode, kernel waits and
  non-thread kernel object handles are exercised.
- `barrier_ownership_and_closed_thread_admission`: destroying a barrier object that only saw Busy does not release the
  operation that owns the barrier, and guest thread creation is refused with `kInvalidState` while the barrier is held
  (the pending thread can start after resume).
- `malformed_subsystem_payloads_rejected`: malformed `EWMM` (guest memory) and `EWEX` (execution) payloads (trailing
  bytes, bad magic, truncation) are rejected before mutation.
- `failed_capture_resumes_execution`, `corrupted_snapshot_rejected_without_mutation`,
  `runtime_shutdown_during_pending_quiesce`: failure paths release the barrier, validate before mutation and do not
  wedge guest execution. The child fixture also injects a marker failure after memory/execution restoration to
  verify rollback (`restored previous subsystem state`) and exit cleanly.
- `execution_records` (`runtime/tests/test_execution_records.cpp`) still covers the fixed layout/validators of the
  stage-1 `ExecFrame`/`WaitRecord`/`EhRecord` records (7 tests).
- Not tested: live gameplay save/continue/load/restore, host-worker quiescence (GPU/audio/FS), full game module
  re-lift, launcher/runtime supervisor flow, memory overhead and frame-time impact.

Build and run result (2026-12-29, after the audit fixes): Windows Release (clang-cl) `nxrt_tests checkpoint_runtime`
**12 passed, 0 failed, 0 skipped**; `nxrt_tests execution_records` **7 passed, 0 failed, 0 skipped**; `nxrt_gfx_tests
save_state` **34 passed, 0 failed, 0 skipped**; `nxrt_gfx_tests gfx_overlay` **9 passed, 0 failed, 0 skipped**. Linux
(WSL `ew-accept`, clang 18, Ninja Release, headless Vulkan) `nxrt_tests checkpoint_runtime` **12 passed, 0 failed,
0 skipped**; `execution_records` **7 passed, 0 failed, 0 skipped**; `nxrt_gfx_tests save_state` **34 passed, 0 failed,
0 skipped**; `gfx_overlay` **9 passed, 0 failed, 0 skipped**.

Measured on the synthetic lifted fixture (not a game; do not extrapolate to frame time): Windows single-thread capture
0.45-1.10 ms total including 0.005-0.073 ms quiesce, resume 0.004-0.006 ms, serialization 2.5-4.5 ms, container
about 83.5-83.6 KB (section payloads about 83.4-83.5 KB), fresh-child restore 0.50-0.74 ms, start-to-advance
0.17-6.4 ms (host-scheduler dependent); two-thread capture 1.0-1.1 ms, restore 0.84-1.09 ms, start-to-advance
0.19-0.29 ms; a 120 ms timeout returned after 124.4-124.9 ms. Linux: capture 0.27-0.47 ms (quiesce 0.003-0.016 ms,
resume 0.019-0.021 ms), serialization 8.5-8.6 ms, container 83,594 bytes, fresh-child restore 0.37-0.47 ms,
start-to-advance 1.3 ms; two-thread capture 0.58-0.79 ms, restore 0.53 ms, start-to-advance 0.29-0.35 ms; timeout
120.1 ms for a 120 ms setting. State size is dominated by the fixture's mapped fixed/heap regions; real-game size and
frame-time/memory overhead are not measured.

## 10. Assessment

Full-game save-state restoration is **still architecturally blocked**, but a restricted checkpoint path is now
implemented and verified. The checked-in game executes as legacy-native C++ on one host thread per guest thread;
guest-live return chains, locals and callee-saved values sit on host call stacks, and kernel waits, GPU objects,
audio devices, file handles, package state and plugin state are not guest memory. For those modules, copying guest
memory and `Ctx` would not produce a resumable state, and suspending threads from the launcher captures nothing.

The implemented smallest viable architecture is restricted cooperative checkpoints: opt-in checkpoint lifting adds
entry/post-call polls, safe boundaries park every guest thread through a real barrier, guest frames are reconstructed
from CFI tables instead of host stacks, and a fresh runtime process restores guest memory plus execution state and
dispatches continuation frames through generated resume cases. This is verified end-to-end by lifted fixture tests on
Windows and Linux, including two guest threads, repeated capture, failure rollback, timeouts and fresh-process
restart. It is **not** a full game save state: the game modules are not re-lifted in checkpoint mode, kernel waits and
host imports are rejected as unsafe rather than continued, and graphics/audio/filesystem/input/timer/mod subsystem
capture and reconstruction are not implemented. `capabilities()` remains false and the launcher has no runtime
control channel, so Save/Load stay refused. Full save states require Phase 2 completion (full-game re-lift plus
wait/SVC continuations and host-worker barriers) followed by the Phase 3-4 subsystem rebuild work; that remains a
major multi-phase effort with real risk.

## 11. Windows / Linux compatibility and earlier notes

- Storage paths use the runtime's launcher data folder convention (`%APPDATA%\EmblemWeave` on Windows,
  `$XDG_CONFIG_HOME`/`~/.config/EmblemWeave` on Linux) and `std::filesystem`; atomic replace exists for both
  `MoveFileExW` (Windows) and `rename` (POSIX). `current_support()` emits `windows-x64`/`windows-arm64` or
  `linux-x86_64`/`linux-aarch64`.
- All new code is portable C++20; the `save_state`, `gfx_overlay`, `execution_records` and `checkpoint_runtime`
  test groups pass on Windows (clang-cl Release) and Linux (WSL clang Release, headless Vulkan). Live display
  behavior, Linux AppImage packaging, file-manager integration and live gameplay checkpointing were not verified in
  this environment.
- Hotkeys: F6 manager (default), Shift+1..5 save, Ctrl+1..5 load; F1 overlay, F2 FPS counter and F9 trace are
  reserved bare; F3/F4 (ReShade), F10 (launcher menu), F11 and F12 are reserved with any modifiers. See
  `docs/F1_MENU_GUIDE.md` and `runtime/docs/CONFIG.md`.
- Performance and storage: capture/restore timing cannot be measured because capture and restore are not
  implemented. The container was exercised with an 8 MiB synthetic section in tests; the format is sectioned so a
  future serializer can compress or stream each region independently. No compression is implemented.
