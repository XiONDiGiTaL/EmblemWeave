# Real-scene benchmark

`test_nvn_scene_stress.cpp` measures 3,000 repeated draws. It is useful for a descriptor-path microbenchmark, but it
is not gameplay. This benchmark captures a fixed scripted route around one fixed save and reduces the runtime's
existing instrumentation to one report:

- per-present frame intervals, p50/p95/p99/p99.9/max, and 1% / 0.1% lows;
- render-thread work and CPU distributions, replay time and per-frame render CPU;
- GPU ms/frame and draws per frame;
- total, device-local and host-visible VRAM;
- pipeline-cache hits, misses, builds, links, prewarm activity and cache file size.

The tool is `tools/perf/scene_bench.py`. It does not add a second profiler and does not change the NVN replay path.

## 1. Prepare a fixed run

Use one dedicated run folder (for example `work/bench/dagsion`) with:

- `emblemweave.ini` and `controls.ini` for the build under test;
- the save the route starts from;
- a warm shader / BC7 / pipeline cache. Run the route once without capture, then keep that cache for the
  comparison runs.

Keep the same GPU, driver, resolution, frame cap, route and save for every run. If the cap changes, frame intervals
change even when the renderer does not. Use `--fps-cap 0` when the goal is CPU/GPU headroom rather than pacing at 60.
The route still runs at the game's own logic rate. Point `--save-dir` at a disposable copy when the route can write to
its save; otherwise the run starts from whatever save `emblemweave.ini` names.

## 2. Add markers to the route

The route must load the scene, settle, then mark the measured interval with `@log`:

```text
# Replace the ids and position with the fixed scene you use.
@mash A 1000 area <area-guid> timeout=600000
@pos <x> <y> <z> 60
@sleep 3000
@log BENCH start
@run 60 timeout=7200
@log BENCH end
@pass
```

`@run 60` waits for 60 seconds of in-game time, so loading stalls and the front end are outside the measured
interval. `@sleep 3000` gives the renderer and caches three seconds to settle after the scene appears. The marker
text is configurable, but the start and end markers must both be present and in that order.

## 3. Capture

From the engine checkout:

```bash
python -I tools/perf/scene_bench.py capture \
  --run-dir work/bench/dagsion \
  --exe Game/weavecore.exe \
  --script work/bench/dagsion/hub.nxs \
  --tag dagsion-hub \
  --fps-cap 0 \
  --size 1920x1080 \
  --max-seconds 180
```

The capture command sets the instrumentation through `NXRT_*` variables, so it does not rewrite `emblemweave.ini`:

- `[nvn] replay_stats`, `frame_csv`, `rt_check = 0`;
- `[prof] renderer_profiling`, `renderer_csv`, `gpu_stats`, `gpu_passes = 0`;
- `[test] script`, `out`, `frame_source = tick`, wall timeout.

It writes `benchmark.log`, `frames.csv`, `renderer.csv`, `benchmark.json` and `benchmark.md` into the run folder.
`rt_check` is a correctness check and would add overhead to the baseline.

To re-parse an existing capture without launching the game:

```bash
python -I tools/perf/scene_bench.py report --run-dir work/bench/dagsion
```

Use `--start-marker` / `--end-marker` if the route uses different marker text.

On native Linux the `[test]` script runner is a Windows-only build, so a route cannot place markers. Pass
`--wall-start S --wall-end S` (in log seconds from process start) instead of `--script`:

```bash
python3 -I tools/perf/scene_bench.py capture --run-dir /root/run --exe /root/weavecore \
  --max-seconds 85 --wall-start 45 --wall-end 75 --tag linux-wall
```

The window must end before `--max-seconds`; the game stops at the limit and writes its logs, CSVs and caches.
The report records `capture.capture_mode = "wall"` and the window in `capture.wall_start_s` / `wall_end_s`.
A fixed wall window measures whatever the game shows in that time, so check the log's scene load and draw
counts before comparing it with a scripted route capture. `baseline_bench.py --scene-mode wall` uses this mode
for the Linux baseline.

On Linux the deadline teardown exits with `_Exit(124)` (the engine's normal deadline code), which skips stdio
buffer flushes. Without help, `frames.csv` stops at the last full stdio buffer and a window late in the run can
look empty. Build and preload the small capture-only helper before running (it changes no engine code):

```bash
cc -shared -fPIC -O2 tools/perf/csv_linebuf.c -o /tmp/ew-csv-linebuf.so -ldl
LD_PRELOAD=/tmp/ew-csv-linebuf.so python3 -I tools/perf/scene_bench.py capture \
  --run-dir /root/run --exe /root/weavecore --max-seconds 85 --wall-start 45 --wall-end 75 --tag linux-wall
```

The helper line-buffers `.csv` files opened for writing by the capture process. The report's
`capture.exit_code = 124` is expected in wall mode; `scene_bench.py capture` still exits 0 when the report was
written.

## 4. Read the report

`benchmark.json` is the comparison artifact. The fields that matter most:

| Area | Field | Meaning |
|---|---|---|
| Frame pacing | `frame.fps_1pct_low`, `frame.fps_0_1pct_low` | Mean of the slowest 1% / 0.1% frame intervals, as FPS |
| Frame pacing | `frame.frame_ms_1pct_low`, `frame.frame_ms_0_1pct_low` | The same lows as milliseconds |
| Frame pacing | `frame.frame_ms.p50` … `p99.9`, `max` | Full interval distribution |
| CPU | `cpu.render_thread.work_p50_ms` … `work_p99_ms` | Hitch budget's render-thread work |
| CPU | `cpu.renderer.render_cpu_ms_per_frame` | Renderer CSV delta: total render-thread CPU per frame |
| CPU | `cpu.renderer.replay_ms_per_frame` | Renderer CSV delta: replay per frame |
| CPU | `cpu.nvn_replay.replay_ms` | `nvn.rstats` replay average |
| GPU | `gpu.avg_ms`, `gpu.p50_ms` … `gpu.max_ms` | GPU submission time |
| GPU | `gpu.draws_per_frame` | Draws per frame from the GPU stats line |
| VRAM | `vram.total_mb_peak`, `vram.total_mb_last` | Total allocated GPU memory |
| VRAM | `vram.dev_local_mb_last`, `vram.host_visible_mb_last` | Memory by heap type |
| Pipeline | `pipeline_cache.hits`, `misses`, `hit_rate` | Runtime pipeline-cache lookups during the capture |
| Pipeline | `pipeline_cache.created`, `linked_from_parts` | Pipelines built or linked during the capture |
| Pipeline | `pipeline_cache.prewarm_taken`, `prewarm_waited` | Background-pipeline use |
| Pipeline | `pipeline_cache.file_bytes`, `loaded_bytes`, `load_ms` | Cache file and startup load |
| Pipeline | `pipeline_cache.keys`, `background_builds` | End-of-run key and background-build counts |

The 1% low is `1000 / mean(slowest ceil(N / 100) intervals)`; the 0.1% low uses
`ceil(N / 1000)`. The values are frame intervals from consecutive `start_ms` entries, so a 60 FPS cap produces
60 FPS lows even if the renderer has headroom. Present-call time and limiter wait are reported separately.

## 5. Compare changes

Run the same route at least three times before and after a change, ideally on an idle machine. Compare the JSON
files, not a single FPS number:

- frame pacing: `fps_1pct_low`, `fps_0_1pct_low`, `frame_ms.p99`;
- CPU: `render_thread.work_p50_ms`, `renderer.render_cpu_ms_per_frame`, `renderer.replay_ms_per_frame`;
- GPU: `avg_ms`, `p99_ms`, `draws_per_frame`;
- VRAM: `total_mb_peak`, `dev_local_mb_last`;
- pipeline: `hit_rate`, `created`, `prewarm_waited`, `file_bytes`.

A change that only improves the synthetic stress test but not these gameplay numbers is not a gameplay win. A
change that improves replay time while GPU time is unchanged is a CPU-side win; a change that moves frame lows
without moving CPU or GPU averages is a pacing result.

## Limitations

- `renderer.csv` is written once a second and its counters are cumulative. CPU deltas are therefore coarser than
  per-present frame times, especially for captures shorter than a few seconds.
- `frame_csv` is only produced by a windowed run; a headless run has no limiter and no frame CSV.
- Pipeline-cache counters describe what happened during the capture. They do not prove that the cache was fully
  warm before it started; warm it once and keep the same cache file across comparison runs.
- The capture does not automate a GPU/driver/account setup. A run without the game build, save or route cannot
  produce a real-scene result.
