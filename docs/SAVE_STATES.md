# Save states

EmblemWeave's save-state system is partly groundwork and not a completed true save-state feature. The runtime can
refuse capture and restore honestly, store and validate versioned state containers, manage five persistent slots, and
show them in the F1-themed Save State Manager and the launcher's Save states tab. It cannot yet resume a running
Fortune's Weave execution point. This page records the feasibility audit, what exists now, and what is missing.

Save states are separate from the game's normal save files and from the Save Editor. Nothing here writes to or replaces
normal saves, the game dump, or the installation directory.

## Feasibility assessment

The integrated runtime is an AOT recompiler: AArch64 guest code is lifted to C++ functions (`nxrecomp::Ctx*`), and the
game runs on native host threads with native call stacks. Guest memory is identity-mapped host memory (main module,
12 GiB heap view with an alias, stack and kernel ranges). F1 and the overlays are ImGui on the Vulkan presentation path.
The runtime has no stop-the-world quiesce and no way to save or re-enter a host call stack.

| Component | Classification | Why |
| --- | --- | --- |
| Guest memory regions (main, heap view + alias, stack, kernel) | Directly serializable once quiesced | Identity-mapped host pointers with known ranges; need a stop point and region descriptors. |
| Per-thread guest register context (`Ctx`: x/v registers, NZCV, FP control, TLS, exclusives) | Directly serializable once quiesced | Plain data in `KThread::ctx`; only valid if the thread is frozen at a known function boundary. |
| Loaded module list, executable identity/hash, game version | Directly serializable | Read from the loader's main/ExeFS records and NSO identities. |
| Runtime configuration and mod load list/fingerprint | Directly serializable | Keys, resolved values and the loaded mod set can be recorded and compared on load. |
| Game-level metadata (scene/chapter, playtime, frame number) | Directly serializable when exposed | Needs game hooks that publish a stable scene identifier and session playtime. |
| Guest thread native stacks and continuation points | Must be quiesced, currently **unsupported** | Lifted C++ calls leave return addresses, locals and caller frames on host call stacks. Copying `Ctx` and memory cannot rebuild them. |
| Guest thread scheduling, wait queues and wait state | Must be quiesced, currently **unsupported** | Host mutexes, condition variables and wait timeouts in `KThread`/sync objects are host state, not guest memory; raw copying is unsafe. |
| Timer and clock state | Must be quiesced, reconstructible | Tick counters, frame limiter and pacing schedule can be rebased if every waiter is suspended. |
| Input device state | Reconstructible | Pad/keyboard/mouse state is re-sampled from devices; transient presses can be dropped at the capture boundary. |
| NVN resources, pipelines, descriptors, GPU pools | Must be reinitialized after restore | Guest-side NVN objects reference host Vulkan objects and caches; only guest-visible definitions can be serialized and replayed. |
| Vulkan device, queues, swapchain, in-flight command buffers | Must be reinitialized after restore, **unsupported** | Handles, allocated images/buffers and submitted queues are device-lifetime objects. They cannot be copied; pending work must be drained and rebuilt. |
| Audio device, sink, ring buffer and playback position | Reconstructible after reinitializing the sink | Device handles do not survive; the decoded stream/guest audio commands must be replayed and playback resumes approximately. |
| Open files, save journal and asset/streaming requests | Reconstructible / must be drained | Pending I/O must complete or be cancelled; files can be reopened by path, with care for the save journal's atomicity. |
| Shader-compile workers, PNG writer, HID/audio threads, frame limiter | Must be quiesced | Background host threads have their own queues and state that must be synchronized before capture. |
| Host C++ runtime, allocator and static/global state, code-mod native objects | **Unsupported** | Static objects, plugin runtime state and thread-local host state are not part of guest memory and cannot be copied safely. |
| Network services | Not used (offline by default) | `[net] offline = true`; no external service state is part of a state. |

**Conclusion:** exact mid-execution restoration is not achievable in the current AOT host-thread architecture without a
major execution-model change (for example, guest-visible continuations or a cooperative dispatch-level checkpoint with
dedicated guest stacks, plus full GPU/audio reconstruction). Copying process memory or raw handles would violate the
runtime's safety rules and would not produce a resumable state. Capture and restore are therefore disabled and reported
as unavailable; no incomplete state is presented as loadable.

## What is implemented

### Versioned container and storage

- Module: `engine/fefw-recomp/runtime/include/nxrt/save_state.h` and `src/save_state/save_state.cpp`.
- Default storage: `SaveStates/` under EmblemWeave's launcher data folder:
  - Windows: `%APPDATA%\EmblemWeave\SaveStates`
  - Linux: `$XDG_CONFIG_HOME/EmblemWeave/SaveStates`, else `~/.config/EmblemWeave/SaveStates`
- Override order: `NXRT_SAVE_STATE_DIR` environment variable, `storage_dir` in `save_states.ini`
  (`NXRT_SAVE_STATE_SETTINGS` overrides the file path), `[save_state] storage_dir` in `fefw.ini`, then the default folder.
  The launcher resolves the same order.
- Layout per slot (`slot1` .. `slot5`): `state.ewstate`, `screenshot.png`, `thumbnail.jpg`, `metadata.json`.
- Container format (`state.ewstate`): `EWSTATE1` magic, little-endian schema version (`1`), section count (max 64),
  per-section tag (max 32 bytes) and length, FNV-1a 64 checksum over concatenated payloads, then payload bytes. The
  reader validates magic, schema, table bounds, exact length and checksum, and reports `BadMagic`, `UnsupportedSchema`,
  `Truncated`, `Corrupt`, `TooLarge` or `Io` separately.
- Writes use a temporary file in the same folder and an atomic replace (`MoveFileExW` with replace on Windows, `rename`
  on POSIX), so a failed write never destroys an existing valid slot.
- Metadata JSON records schema, slot, custom name, timestamps, playtime, scene, game build, runtime version, mod
  fingerprint, captured frame, sizes, screenshot dimensions, checksum, capture-complete flag, blocker text and a
  `compatible` flag. Because no semantic compatibility validation exists yet, `compatible` is always written as `false`;
  a valid container is not proof that a state matches this game build or runtime.
- Slot scanning distinguishes Empty, Valid container (`Ok`, shown as "Valid container" in the UI), Missing metadata,
  Missing screenshot, Corrupted, Incompatible and Incomplete. Checksums and schema checks guard integrity and container
  readability only; they never establish semantic compatibility. Five slots are shown by default, while the scanner
  takes a slot count so the storage is extensible.
- Rename rewrites metadata atomically and refuses metadata whose schema is newer/unsupported (it does not silently
  upgrade it to schema 1). Delete removes only the target slot folder. `thumbnail.jpg` is part of the documented slot
  layout, but no runtime code generates it yet: the manager downsamples `screenshot.png` in software for list rows.

### Capture/restore capabilities

`nxrt::save_state::capabilities()` reports `capture = false`, `restore = false` and the blocking reasons. The Save State
Manager, hotkeys (when a Load is attempted) call this API. Save and Load are refused with the precise blocker; a state is
never written from partial data. `Renderer::capture_next_frame` can read back a presented frame, but it does **not**
exclude ImGui overlays as written: the overlay hook runs before the screenshot readback. Excluding F1 and the manager
would need capture-time overlay suppression, which is not implemented. Capture is unavailable because there is no
synchronized state to attach a frame to.

### Save State Manager (runtime overlay)

- Dedicated page in the existing ImGui overlay, opened with **F6** by default (configurable). It shares the overlay's
  input capture, controller navigation (d-pad/stick, A, B, L/R) and mounts inside the same frame, so the game gets no
  input while it is open.
- Reuses the F1 theme through the shared `ui_theme::MenuStyleScope` and `ui_theme` tokens (palette, accent hue, light/dark
  scheme, fonts, UI scale, radii, spacing, hover/selection colours). Theme changes saved from F1 apply automatically.
  Static labels use the F1 localization system (`nxrt::gfx::tr` / `locales/zh.ini`) with English fallback.
- Five-slot scrollable list with status, name, timestamp, playtime, small row thumbnails (downsampled from
  `screenshot.png`), a larger preview, detailed metadata, checksum, sizes, game/runtime/mod identifiers and storage path.
  Missing or unreadable screenshots show an explicit warning and an empty frame, never a fake preview.
- Actions: Save State, Load State, Overwrite, Delete, Rename, Copy info, Refresh, Open folder, Reset hotkeys and confirm
  load toggle. Overwrite and Delete require confirmation. Load is disabled unless the slot is a valid container *and*
  restore is available, with a hover explanation instead of a dead-end confirmation. There is no capture/restore progress
  indicator because no long capture or restore operation exists yet; errors appear in the status area and notices. The
  capability banner lists the blockers.
- The slot list is scanned only when the manager opens, when Refresh is pressed, or after a manager action; it is not
  re-checksummed every second. The header and footer show the current configured manager key, not a hardcoded F6.
- Hotkeys are configured in `<launcher data>/save_states.ini` (override path with `NXRT_SAVE_STATE_SETTINGS`):
  `menu_key`, `confirm_load`, `storage_dir`, `save_1..save_5`, `load_1..load_5`. Defaults: **F6** manager,
  **Shift+1..5** save, **Ctrl+1..5** load. Settings values are validated through the same hotkey parser on load.
- Rebind capture intercepts the next physical key edge before the game, ImGui and mod input snapshots, keeps modifier
  state, rejects modifier-only presses, accepts function keys, numpad and number-row keys, uses SDL scancodes, ignores
  key repeat, and cancels on Escape. Conflict detection rejects bindings owned by another save-state action. F3/F4
  (ReShade), F10 (launcher menu), F11 (full-screen convention) and F12 (Windows debugger) are reserved with any
  modifiers; F1 (overlay), F2 (FPS counter) and F9 (trace) are reserved bare only. Shift+F2 and Ctrl+F1 are distinct
  allowed combinations. Conflict rules are checked against the game's controls too.
- Modifier-aware routing matches those rules: the F1 overlay toggle, its trace key and the F2 FPS counter act only with
  no Shift/Ctrl/Alt held, and the overlay's secondary manager page opens only on the exact configured scancode+modifier
  combination. Conflicting chords therefore do not get swallowed by global handlers.
- Hotkey dispatch runs on key-down edges, consumes matching releases and repeats without firing, is suppressed while the
  overlay/menu, on-screen keyboard or a control rebinding owns input, and currently refuses save/load with a notice
  naming the blocker. The manager itself does not consume inputs while closed.

### Launcher integration

The existing **Save states** tab in the launcher's F10 in-game menu reads the runtime's five-slot storage directly:
it shows storage location, slot thumbnails/previews, timestamps, playtime, scene, sizes, hashes, build/runtime/mod
metadata and status ("Valid container" for a structurally valid file; integrity only, not semantic compatibility). It
supports Refresh, Open storage folder, Open slot folder, Copy path, Copy info, Rename (inline edit) and Delete
(confirmed), and it validates the container checksum/schema in Rust so corrupt or incompatible slots are flagged.

To open the same tab when no game is running, use the **Save states...** button on the launcher's **Saves** page. It opens
the existing in-game window straight on the Save states tab in offline mode: only the Save states view is shown and no
game-memory or session controls are used. The launcher never reconstructs or restores a state: **Load State** is disabled
with an explanation that loading requires a compatible running game session with runtime restore, and the launcher never
reads another process's memory.

## Key audit

| Key | Use |
| --- | --- |
| F1 | Runtime settings overlay (configurable `[gfx] overlay_key`). |
| F2 | Frame-rate counter toggle (configurable `[fps] key`). |
| F3 / F4 | ReShade next/previous preset when ReShade is installed. |
| F9 | Optional frame trace key (`[gfx] trace_key`, off by default). |
| F10 | EmblemWeave in-game menu (Back + RB on a controller). |
| F5, F6, F7, F8 | Not bound. **F6** was selected for the Save State Manager. |
| F11, F12 | Not bound by EmblemWeave; treated as reserved conventions in conflict checks. |

F6 is also checked against the game's controls and the same conflict rules apply when the manager key is rebound.

## Tests

- C++ (`tests/gfx/test_save_state.cpp`, group `save_state`, run with `nxrt_gfx_tests`): capabilities, default hotkeys,
  parser (function keys, numpad, modifiers), conflict detection and reserved keys, settings file round-trip and bad-value
  fallback, metadata JSON round-trip/escapes/schema, container round-trip (empty, minimal, 8 MiB), corruption/truncation/
  trailing bytes/bad magic/unsupported schema, atomic replace with no temp leftovers, five independent slots and
  extensible scan, all slot statuses, rename/delete isolation, hotkey dispatch (modifiers, repeat, overlay block, rebind
  capture and conflict rejection), and headless Save State Manager rendering through the real overlay (title, capability
  banner and blockers, five slots, hotkey section, F6 open/close with modifier-aware matching, F1/F6 switching).
- Rust (`apps/emblemweave/src/save_states.rs` tests): five-slot scan and status classification, container checksum/
  schema/truncation/magic/trailing-byte validation, corrupt metadata and unsupported schema, offline rename/delete
  isolation, storage resolution order including `save_states.ini`/`fefw.ini` parsing, copyable info text.
- Not tested: actual capture/restore against the game (not implemented), gameplay validation, native Linux build/run.

## Performance and storage

Capture and restore performance cannot be measured because capture and restore are not implemented; there is no state
file produced from a running game. The container and slot storage were exercised with a synthetic 8 MiB guest-memory
section in the native C++ test and a 4 KiB section in the Rust test, which verifies streaming checksum and exact-size
handling. No compression is attempted yet; the format has independent sections so a future serializer can compress or
stream individual regions without making one slot depend on another.

## Windows / Linux compatibility

- Storage paths use the runtime's existing launcher data folder convention (`%APPDATA%\EmblemWeave` on Windows,
  `$XDG_CONFIG_HOME`/`~/.config/EmblemWeave` on Linux) and `std::filesystem`; atomic replace is implemented for both
  `MoveFileExW` (Windows) and `rename` (POSIX).
- The runtime's Open folder button uses `SDL_OpenURL` with a `file://` URL; the launcher uses `std::fs`, `image`, and the
  existing platform file-manager helpers (`explorer`, `xdg-open`).
- All code is in portable C++20/Rust; the new CMake sources are picked up by the existing globs. Only Windows was built
  and tested in this environment; native Linux compilation, display/HDR behaviour and file-manager integration are not
  verified here.
- AMD/Vulkan hardware behaviour is not exercised by capture/restore tests because no capture/restore path exists.

## Remaining limitations and next steps

1. Implement a real execution checkpoint mechanism: quiesce every guest/runtime thread at a consistent dispatch or
   frame boundary with guest-visible continuation state and dedicated guest stacks, or redesign lifted calls so return
   chains and locals live in serializable guest state.
2. Serialize guest memory regions with descriptors (base/size/permissions/alias deduplication) and validate the loaded
   memory layout and executable identity.
3. Reconstruct host-side subsystems after restore: Vulkan device/queue/swapchain and NVN objects from definitions,
   audio sink/playback, input, timers, file handles and shader workers.
4. Build transactional restore: validate everything, capture a rollback point or restart cleanly on failure, verify the
   runtime stays operational, and report partially restored components.
5. Enable capture/restore in `capabilities()` only after these exist; then synchronize a capture-time overlay-free frame
   grab with the captured point, generate `thumbnail.jpg`, add the missing progress UI and compression/streaming, and run
   the full gameplay, corruption, Windows and native Linux test matrix. Until then, Save/Load remain refused by design.
