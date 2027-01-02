# WeaveCore hardening pass

This page records the shared-engine hardening pass: exposure verdict, change,
regression coverage and limits for each item. Tests here use synthetic data or
the user's own files only; no game code, assets, firmware, keys or dumps are
part of the repository or tests. Results were produced locally with clang-cl and
Ninja; no CI run is included in this record.

The deterministic guards and their tests live in:
- `include/nxrt/hardening.h`
- `src/diag/hardening.cpp`
- `tests/test_hardening.cpp` (group `hardening`, 22 tests)

## Priority 1: Long-session memory growth and residency telemetry

**Exposure verdict:** exposed. The tree already demotes unused CPU-filled
textures when the VRAM budget is crossed (`nvn_resid_pressure.h`,
`nvn_gpu_texture.cpp`, gauges `nvn.resid.*`), but it had no warning when VRAM
stayed above the threshold with no demotion and no repeatable long-session
harness that records RAM, VRAM and residency together. **Status:** telemetry,
counters and the harness are in place; no memory growth source was identified
or fixed. The pure guard functions are local to the runtime module and are not
wired into every host or subsystem; see the wiring notes per item below.

**Change:**
- `ResidencyTelemetry` warns once after VRAM stays at or above 82% for 30 s
  while total demotions do not move; the warning resets below the threshold or
  after a demotion. Wired to `tex_residency_tick()` before the demotion-on
  early return, so it also runs with `residency = off` (for example Intel Arc
  `igpu_compat`), and uses the highest of live VRAM, OS VRAM and shared-memory
  usage. Config keys `[gfx] residency_warn_percent` (default 82) and
  `residency_warn_s` (default 30). Logs and notes a diagnostic event; gauge
  `nvn.resid.telemetry_warnings`.
- Gauge `nvn.resid.demotions` remains the cumulative demotion count.
- ASTC prep counters: `nvn.texprep.calls`, `nvn.texprep.unchanged_repeats`
  (same content hash prepared again where a hash is available) and
  `nvn.texprep.bc5_fallbacks` in `nvn_gpu_texture.cpp`; all render-thread and
  trace-dump `prepare_texture()` call sites increment the call counter, and
  the BC5 fallback count increments at the remade path.
- `tools/qa/soak_harness.py` builds a single-process long case from
  `soak_15cycles.json` (cycles repeat the existing scene-transition input
  steps; the game loads the audio batches for those transitions, and the
  harness adds `audio_batch_load_N` markers for reporting), sets
  `NXRT_DIAG_SOAK_CSV` / `NXRT_DIAG_SOAK_INTERVAL_S`, runs the existing
  gameplay suite, and analyzes the runtime JSONL for RSS growth, slope per
  hour, VRAM percent, demotions, prep repeats and warnings.
  `--synthetic-smoke` exercises the harness and analyzer without a game.

**Test result:** `hardening` group 22/22 passed, including residency warning
window/reset, soak JSON fields, prep counter repeats and BC5 fallback counters.
Synthetic harness smoke passed with a flat synthetic RSS curve (60 rows,
120 s, 5 MB first-to-last). **Not verified:** the 2-hour real-game soak and the
real growth source(s); no game run or real VRAM measurement was made in this
pass. The acceptance bar (flat curve over 2 hours or a named bounded cache)
remains open until that run is done.

## Priority 2: Save timestamp clock audit

**Exposure verdict:** not exposed by code inspection of the runtime clock
sources: the runtime time service returns host wall-clock time (`host_unix_ns()`
in `src/services/time.cpp` uses `system_clock`), while steady/monotonic clock
calls use the kernel tick, and no save-header writer path was found in the
runtime that mixes uptime into the timestamp. This is an inspection verdict,
not a save-path measurement: the game creates the save header bytes through
the FS service, and no end-to-end save-header hook or real-save test was run.

**Change:** `save_header_timestamp()` explicitly selects the wall clock;
`audit_save_timestamp()` compares a header timestamp with host wall time and
uptime and names an uptime/steady-clock mismatch. **Limitation:** these are
pure guard functions with synthetic tests only; no production save writer calls
them yet.

**Test result:** `save_header_timestamp_uses_wall_clock_after_long_uptime` and
`save_timestamp_audit_rejects_an_uptime_based_header` pass. In the test a save
timestamp after a mocked 12-hour uptime equals wall time; an uptime-offset
header is rejected with a reason naming uptime. Not exercised with a real game
save or end-to-end save path.

## Priority 3: DLC/update layout validation

**Exposure verdict:** exposed. The previous `installed_aoc()` scan silently
skipped a missing `romfs`, a `.nup` file, an invalid id and partial numbered
folders, so a wrong-path DLC appeared as no DLC.

**Change:** `scan_dlc_layout()` validates the tree and returns entries plus
named diagnostics (`dlc_status_name`: `missing_romfs`, `empty_romfs`,
`partial_romfs`, `nup_embedded_dlc_unsupported`, `invalid_dlc_id`). `common.cpp`
logs every diagnostic with path and reason instead of skipping silently; blank
names are never produced and no bare error code is used.

**Supported layouts (exact):**
- `<aoc dir>/<16-hex add-on id>/romfs`
- `<aoc dir>/<16-hex add-on id>/<numeric n>/romfs` (highest numeric `n` with a
  `romfs` folder wins)
- The 16-hex id must be in the add-on range for the base program id
  (`base_program_id + 0x1000 + 1 .. + 0xFFF`).
- A `.nup` embedded DLC is **not** extracted or mounted; it is reported with
  `nup_embedded_dlc_unsupported`.
- Missing, empty or partial RomFS is rejected with its own reason; no wrong
  path is mounted.

**Test result:** three synthetic tree tests pass (direct and numbered layout
with highest `n` selection; missing/partial/empty/invalid id each produce a
named diagnostic; `.nup` produces the named unsupported diagnostic).

## Priority 4: Device-lost diagnostics and breadcrumbs

**Exposure verdict:** partly exposed. `device_lost_text()` already contained
call site, GPU/driver, window mode, memory and gauges, but no current scene,
recent submissions or breadcrumb state. No GPU marker writes were enabled.

**Change:**
- `[gfx] breadcrumbs` (default on) enables `VK_AMD_buffer_marker` when the
  device offers it. The device creates a small host-visible marker buffer and
  records markers into the present command buffer: `1` present start, `2`
  picture recorded, `3` frame generation recorded. Reading the marker
  invalidates its mapped allocation first. The device-lost report includes the
  last GPU marker, CPU stage breadcrumbs, the current scene label (`perf.cpp`
  scene classification), and recent queue submissions capped by
  `recent_submissions()` (`note_submission` from present and NVN batch/split/
  debug submits). A device without the extension falls back to CPU stage
  breadcrumbs and logs that fact. The report text is built inline in
  `vk_renderer.cpp`; `format_device_lost_bundle()` remains a pure formatter for
  hosts/tests and is not called there.
- QA note: a Cetus battle-animation regression scene is added to the QA
  regression suite documentation (see `docs/QA_REGRESSION_SUITE.md`); the
  vendor matrix covers Intel Arc, AMD iGPU/RADV and NVIDIA.

**Test result:** device-lost bundle test checks scene, GPU, driver, recent
submissions and notes; breadcrumb state test checks requested/available/last
stage; both pass. The Android/Linux build path is unchanged by the guarded
marker code (compiled on Windows only in this local run). **Not verified:**
real GPU device loss, actual marker visibility after a driver reset, and the
Cetus scene/vendor matrix (no hardware run in this pass).

## Priority 5: Shader cache completeness and pipeline compilation

**Exposure verdict:** exposed for completeness; partly protected for
blocking. `ShaderCache::open()` logged the record count and had a `missing_`
gauge, but no startup expected-vs-present self-check or named missing count in
the log/UI. Background pipeline work already exists: prewarm workers, GPL
pipeline-library threads (`gpl_async`), `prewarm_wait = false` skips draws
while their build runs, bounded prewarm queue (`prewarm_max_queue`) and
`compute_async = prebuild`; a synchronous fallback still exists when frames
are not flowing or a backend is unavailable.

**Change:**
- `ShaderCache::open()` scans translated `results.tsv` rows, counts modules
  with a nonzero SPIR-V size column, and marks each present when it has a
  usable `preload.pack` entry or a non-empty `<hash>.spv` whose first word is
  the SPIR-V magic `0x07230203`. It calls
  `check_shader_completeness`, logs the named missing count and first missing
  hashes with a rebuild hint, notes a diagnostic event and registers gauges
  `nvn.shaders.cache_expected` and `nvn.shaders.cache_incomplete`.
- Rebuild path: the log names the missing count and hashes and the hint
  "rebuild the shader cache with EmblemWeave's Rebuild or shader preparation
  action, or point `[nvn] shader_cache` at a complete cache". The launcher UI
  was not wired to show this count in this pass; the count is in the log,
  diagnostic event and gauges `nvn.shaders.cache_expected` /
  `cache_incomplete`.
- Translator-version migration: the shader cache is keyed per translator
  identity; after a translator update, expect a fresh cache and use the
  completeness line to confirm all translated modules are present. The preload
  pack is rewritten when it lacks enough entries; a corrupt or incomplete pack
  is ignored and `.spv` files are read for that boot.

**Test result:** completeness tests pass for a cache with named missing
modules and a complete cache (no warning). Existing prewarm/GPL code was not
changed; its existing tests were not re-run in this pass. **Not verified:** a
real cache with 40 missing modules, UI display (no launcher UI integration in
this pass), and 180-320 ms block measurements on real hardware.

## Later guards

- **ASTC:** exposed; prep counters (`nvn.texprep.calls`,
  `unchanged_repeats` where hashed, `bc5_fallbacks`) are wired at all
  `prepare_texture()` call sites; the BC5 remake path and ASTC policy were
  already present. `PrepCounter` itself is a pure helper tested synthetically
  and is not the runtime implementation. Real Deck/RADV handoff and
  cleared-BC5 reproduction were not run.
- **Low VRAM:** `low_vram_plan()` caps one demotion pass at 512 MiB and
  targets return to the threshold for 4 GB and 6 GB budgets; existing
  residency code uses bounded 512 MiB passes. The pure helper is tested
  synthetically and is not called by the renderer yet; 4/6 GB hardware runs
  were not done.
- **Frame pacing / present cap / upscaler fallback:** existing `frame_csv`
  trace covers present scheduling; `summarize_present_trace()` is a pure test
  helper (not wired to a trace parser) that checks 60 and 120 Hz implied rates
  and dropped-above-cap counts. `present_cap_fps()` caps loads/movies to 30
  fps and `nvn_present.cpp` applies it with a one-time log line when the perf
  scene is `Loading` or `Cinematic`; that scene label is a frame-time heuristic,
  not a direct movie/load flag, so it can miss a load/movie or cap an unusual
  gameplay scene. This needs a game run before trusting it. Temporal fallback
  now emits one explicit warning and diagnostic event naming requested mode,
  actual backend (`taau`) and reason. Not verified on real 60/120 Hz displays
  or in-game movies.
- **Code-mod safety:** exposure is limited because this runtime does not apply
  IPS/segment patches; however `.sites` parsing and menu text overrides exist.
  `menu_entry_collisions()` rejects duplicate ids, empty ids and blank labels,
  and `gamebanana.cpp` now checks its menu replacement table before patching.
  `validate_patch_placement()` rejects alignment gaps, outside-segment targets
  and non-executable segments, but is a pure guard only: no runtime patch
  writer calls it and it is not applied to the external Trinity patch tool
  (separate repository). Tested synthetically.
- **Ultrawide:** `ultrawide_layout()` is a pure helper showing a centred 16:9
  UI rectangle inside 21:9 and 32:9 windows; it is not called by the runtime.
  The present path still controls picture aspect through `keep_aspect` (the
  configured stretch/letterbox behaviour); no HUD safe-area change was made.
  No screenshot sweep was run (needs a GPU and game).
- **Controller focus after load:** `FocusAfterLoad` is a pure state helper
  that allows input only when loaded, focused and connected; it has no
  production input caller and no delay/hysteresis beyond those three flags.
  Tested synthetically; no real controller was exercised.
- **Audio Alt-Tab / 5.1:** `AudioFocusClock` is a pure helper that rebases the
  queue target on focus loss/return, accepts 1/2/6-channel layouts and counts a
  focus-loss drain as an underrun (an overgrown queue is rebased without an
  underrun count). It has no production audio-sink caller; device-clock sinks
  and real 5.1 hardware were not run.
- **HDR:** `hdr_target_plan()` selects the preferred monitor, reports multiple
  monitors, enables OS HDR only on a capable target, turns the float16 scene
  promotion off for Intel/Mesa and names the `[gfx] float16_scene = off` escape
  hatch (also in `docs/CONFIG.md`). It is a pure helper only; existing display
  lifecycle code is unchanged and multi-monitor HDR hardware was not tested.
- **Old CPU:** `old_cpu_refusal()` gives a clear message naming SSE4.2, POPCNT
  and CMPXCHG16B when missing; test passes. It is a pure helper with no runtime
  caller; the launcher already has its own old-CPU refusal path and tests
  (`apps/emblemweave/src/cpu.rs`).

## Soak harness

```
python tools/qa/soak_harness.py --out <dir> --duration-s 7200 --interval-s 10
python tools/qa/soak_harness.py --out <dir> --synthetic-smoke
```

A real run needs a configured install and the save library expected by
`tools/qa/gameplay_suite.py` (`--install`, `--saves`). The runtime sampler writes
`runtime_soak.jsonl` with `t`, `ws`, `private`, frame stats and every gauge;
the harness writes `soak_analysis.json` and `soak_meta.json`. The analysis is
flat when RSS growth and least-squares slope stay inside the configured limits
(default 256 MB total and 32 MB/hour). Adjust the limits only with a named
bounded-cache reason.

## Follow-up: audio renderer real-time allocations and sink layout

**Exposure verdict:** exposed by inspection of the audren path. `DeviceSinkCommand::Process` allocated a `std::vector<int16_t>` for
every 5 ms DSP frame, `MixContext::Sort` allocated a scratch vector whenever mix configuration was dirty (not on every renderer
update), and `AudioProcessor::Work` destroyed the processed `CommandList` (and every command object in it) on the DSP thread
straight after the timed `Process` call. The sink packing also used the device channel count as the interleave stride; a mono sink
on a stereo device produced a 240-sample output but wrote at stride 2, out of bounds in a release build (asserted in debug).

**Change:**
- `DeviceSinkCommand` packs into a PCM16 scratch buffer owned by `AudioProcessor` and supplied through `CommandList::Process`;
  `resize()` keeps the capacity, the full-output path overwrites every sample without a zero fill, and an upmix zero-fills its silent
  channels. Commands are created again every frame, so the scratch lives with the DSP worker rather than a command member. The sink
  packing uses the output channel count as the interleave stride and returns without writing when the sink has zero inputs. Direct
  callers without a supplied scratch get a local buffer.
- `MixContext` owns its sort scratch vector and reuses its capacity across dirty mix updates.
- `AudioProcessor` moves a processed session into a finished slot; `Wait()` releases it on the command-generating caller thread, so
  destructor work leaves the timed DSP window. Total audio-path work is not reduced, only moved to the command-generating audio
  worker. `Send()`, `Wait()`, `Stop()` and `DiscardSession()` share one locked cleanup helper.
- The base Graphics page shows the legacy `[display] dynamic_resolution` setting as an unavailable, disabled control with an inline
  explanation instead of a writable checkbox; the key is still parsed and saved for configuration compatibility (see `CONFIG.md`).

**Test result:** `svc_audren_cmdlist` adds `device_sink_handles_mono_and_5_1_output_layouts` (fresh command per frame, supplied
scratch is used, mono sink into a stereo device writes 240 mono frames without the old stride overrun, repeated silence clears stale
samples, a stereo sink into a 5.1 device fills channels 0-1 with silence in channels 2-5, and zero inputs do not write),
`audio_processor_releases_commands_on_the_calling_thread`, and `audio_processor_discard_and_stop_release_commands_on_the_calling_thread`.
Fresh Windows clang-cl builds passed; rerun groups: `svc_audren_cmdlist` 5/5, `svc_audren_sys` 7/7, `svc_audren_mix` 14/14,
`svc_audren_gen` 7/7, `audio_pacing` 5/5, `svc_audio_paced` 5/5, `audren_host_device` 3/3, `play_config` 106/106 and
`play_ui` 11/11. The settings-page child test checks that the unavailable dynamic-resolution label and inline explanation draw on the
Graphics page; the control itself was not clicked or viewed on a screen.

**Limits:** no real audio device or game was run. A temporary synthetic benchmark (fresh `DeviceSinkCommand` per frame, 2,000,000
frames, clang-cl `/O2`, Windows) measured 2.000 -> 1.000 heap allocations per frame (4,000,000 -> 2,000,000 total) for stereo
packing; per-frame time overlapped (old runs 508-565 ns, new runs 539-570 ns), so no timing improvement is claimed from it. The bulk
allocation of command objects in `CommandBuffer` remains (the C# object pools are still not ported). Queue pacing, XAudio2/SDL
behavior and focus handling are unchanged.

## Local test record

- Build: `cmake` configure with clang-cl/Ninja, `NXRT_BUILD_GFX=ON`,
  `NXRT_ASTC2BC7=OFF`, `NXRT_DAV1D=OFF`, `NXRT_LIBVPX=OFF`, games/tests on;
  `ninja nxrt_tests` passed (no compile errors).
- `nxrt_tests.exe hardening`: 22 passed, 0 failed, 0 skipped.
- `soak_harness.py --synthetic-smoke`: passed with flat synthetic curve.
- `git diff --check`: clean.
- CI: not run.
