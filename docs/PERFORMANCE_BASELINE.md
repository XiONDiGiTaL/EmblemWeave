# Performance baseline: 2027-01-01 (pre-change)

This record establishes repeatable performance and profiling baselines on Windows and Linux for the current
engine working tree, before engine code changes. It records the exact hardware, binaries, settings, templates,
commands and results. The machine-readable evidence is in
[evidence/performance/baseline-2027-01-01/summary.json](evidence/performance/baseline-2027-01-01/summary.json),
with raw report copies and `MANIFEST.sha256` in the same folder. Large raw captures (logs, CSVs, folded stacks,
staged run folders) stay in the ignored `work/bench/baseline-2027-01-01/` folder.

## Source and build state

| Item | Value |
| --- | --- |
| Git commit | `433ba9ef1c79660e76ce5b3abf78db7543bae344` |
| Runtime source tree | 627 files, SHA-256 `e7c0a05c0780f47f32631568df54918b661db8dbdf4d629b4c418ca96b9d1a26` (identical on Windows and Linux) |
| Windows working tree | dirty, 156 `git status --short` entries before this baseline task |
| Linux working tree | raw `git status` over the WSL `/mnt/c` mount exceeded the 20 s `host_info` git timeout (`dirty: null`); same commit and identical runtime tree hash as Windows |
| Engine source changes for this baseline | none (runtime/ and game-build/ source unchanged) |
| Baseline tooling changes | `engine/weavecore/tools/perf/{baseline_bench.py,scene_bench.py,prof_report.py,csv_linebuf.c,baseline-build-win.cmd,reconfigure-baseline-win.cmd,baseline-stage-wsl.sh,baseline-linux-run.sh,build-baseline-evidence.py,baseline-evidence-2027-01-01.json,test_*.py}`, this record, its evidence folder and the `PERFORMANCE.md` link |

Windows binaries (built from the current tree with clang-cl 23.1.5, CMake 4.4.4, Ninja 1.13.2; build folder
`D:/EmblemWeave-dev/tmp/ew-perf-build`, tests in `D:/EmblemWeave-dev/runtime-build/release`):

| Binary | Bytes | SHA-256 |
| --- | ---: | --- |
| `fefw.exe` (`D:/EmblemWeave-dev/tmp/ew-perf-build/fefw.exe`) | 173,943,808 | `5e94fd6dc34d90de2244402bac104e5d587c6ade023c04af30ce490877e7207e` |
| `nxrt_tests.exe` | 36,846,080 | `06d376969a2098800c332f2442b53c5fbad430a8f0d329bee1ddfb4bc62784d8` |
| `nxrt_gfx_tests.exe` | 35,966,976 | `e0806b5f4c6e71e06ff37369e4206fec7ebc0db2cc89df9bde487993fd487750` |

Linux binaries (WSL2; native Linux build with clang++ 18.1.3, CMake 3.28.3, Ninja 1.11.1; `fefw` built in
`/root/ew-native/build/game` after staging the current `recomp/include`; tests in `/root/ew-build/`):

| Binary | Bytes | SHA-256 |
| --- | ---: | --- |
| `fefw` (`/root/ew-native/build/game/fefw`) | 197,754,488 | `47b151d4e23c0878ef36200195c191b876291d362601fd1ff61001af76e67f66` |
| `nxrt_tests` (`/root/ew-build/runtime-head/nxrt_tests`) | 13,939,968 | `751470bff0d47377794e85df1bfe670b142822b16aa7ec3793c6cf171a214d76` |
| `nxrt_gfx_tests` (`/root/ew-build/runtime-gfx-head/nxrt_gfx_tests`) | 23,989,448 | `710887602ba1cd2489c9d51fcfe2264e0473592515b4afa6a8b4098e6950f446` |

## Hardware and environment

### Windows host (`win-rx7900xt`)

- OS: Microsoft Windows 11 Pro 10.0.26100, build 26100, x64.
- Motherboard: MSI MAG B550 TOMAHAWK (MS-7C91).
- CPU: AMD Ryzen 7 5700X3D 8-Core Processor, 8 cores / 16 logical processors, max clock 3001 MHz.
- RAM: 34,282,000,384 bytes (31.9 GiB).
- GPU: AMD Radeon RX 7900 XT (discrete, vendor 0x1002, device 0x744c, Vulkan 1.4.367, driver 2.0.424
  `amdvlk64.dll`, Windows driver 32.0.32031.5009, 20.0 GiB video memory). A `MuMuPlayer Virtual Display Adapter`
  (driver 22.3.52.447) is also installed and was not used for the capture.
- Display: 1920x1080 window, 180 Hz display, immediate present, 4 images, 3 frames in flight, pacing to 180 fps.
- Toolchain: clang-cl 23.1.5, CMake 4.4.4, Ninja 1.13.2, Python 3.14.7.
- Noise: WMI CPU load was observed at 54–71% during the runs (Freebuff, svchost, explorer background work).

### Linux host (`linux-wsl-llvmpipe`)

- Environment: WSL2 distro `ew-accept`, Ubuntu 24.04 LTS (Noble), kernel `6.6.87.2-microsoft-standard-WSL2`.
- CPU: AMD Ryzen 7 5700X3D 8-Core Processor, 8 cores / 16 logical CPUs exposed to WSL2.
- RAM: 16,729,178,112 bytes (16 GB VM limit).
- GPU: none passed to WSL. Vulkan device: `llvmpipe (LLVM 20.1.2, 256 bits)`, deviceType
  `PHYSICAL_DEVICE_TYPE_CPU`, Mesa 25.2.8-0ubuntu0.24.04.5, Vulkan 1.4.318, driverID
  `DRIVER_ID_MESA_LLVMPIPE`. **This is a software-renderer baseline, not desktop-GPU gameplay.**
- Display: WSLg X11 display 60 Hz, 1280x720 window, FIFO vsync on, 4 images, 3 frames in flight, pacing to
  59.9 fps; log TAAU first evaluation `1280x720 -> 2560x1440`.
- Toolchain: clang++ 18.1.3, CMake 3.28.3, Ninja 1.11.1, gcc 13.3.0 (for the CSV preload helper),
  Python 3.12.3.

## Scenarios

| Scenario | Platform | Driver | Measurement window | Repeats |
| --- | --- | --- | --- | ---: |
| `aether_bench` | Windows, Linux | `nxrt_tests aether_bench` | synthetic cache hit-rate/lookup and oracle microbenchmark | 3 each |
| `gfx_nvn_scene_stress` | Windows, Linux | `nxrt_gfx_tests gfx_nvn_scene_stress` | 30 frames x 3,000 draws (90,000 counted draws), descriptor sets 0 | 3 each |
| Windows scene | Windows | `scene_bench.py capture` script markers | template `work/bench/spin-stats`, route `profile.nxs`: 32 s pre-roll, `BENCH` 30 s window, then `@pass` | 3 |
| Windows sampler | Windows | same as Windows scene plus `NXRT_PROF_SAMPLE_HZ=200`, label `BENCH` | same 30 s `BENCH` window, RunList folded stacks | 1 |
| Linux scene | Linux/WSL | `scene_bench.py capture --wall-start 45 --wall-end 75` | template `/root/ew-native/run`, fixed log-time window 45–75 s of an 85 s run | 3 |

Both scene templates are staged fresh per repeat: `baseline_bench.py` copies the fixed files and a fresh copy of
the save, rewrites only `save_dir` to the staged save and `[log] path = benchmark.log`, and leaves other settings
unchanged. The Linux run uses the capture-only `LD_PRELOAD` helper `tools/perf/csv_linebuf.c` (compiled to
`work/bench/csv-linebuf.so`) so CSV rows are flushed before the engine's deadline `_Exit(124)`. No engine code was
changed for this.

### Windows template and settings

`work/bench/spin-stats`:

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `fefw.ini` | 1,885 | `becc3ca1eeca08c12a5d29a35091681e64f0e58684ecc93501d28773e6cb1f85` |
| `controls.ini` | 4,709 | `65e173eb17a75e5e71015a0265be508ac72c13dfaf02328beab70dac866658ca` |
| `profile.nxs` | 108 | `6a067ac168ec8b0e8c24da1cccc6c3e0a791946aa3daec690a581053ae347791` |
| `pipeline_cache.bin` | 39,347,876 | `f68a8dd0cb3784632e1947a7407d6ba6187ad5ddb6a20da3ccfcc766b2059f7c` |
| `pipeline_keys.bin` | 535,968 | `7b36ce8bc7353b7d91708f0ea5834daeaa35b46faf6b9e509528f4388746cdb6` |
| `pipeline_keys.usage.bin` | 6,240 | `d8990fd8a42a603821bdf185121e72b38a70a8fe9b8ed9d6b833a217c30138d3` |
| `shader_order.txt` | 17,731 | `8d4de5b4f9ae02d29455292e7d3404a35d2cb2db596c11f8eb349d4dbd3614ed` |
| `save/` | 27 files, 878,542 B | `Profile 1/000/Auto` MD5 `065d430f9a9c090b6b521381a63f974a`; `Profile 2/000/Auto` MD5 `8128696e1e799bad1c6e3b6c1fb3b18a` |

Route `profile.nxs`: `@sleep 32000`, `@log SCENE start BENCH`, `@log BENCH start`, `@sleep 30000`,
`@log BENCH end`, `@log SCENE end BENCH`, `@pass`.

Settings and log facts:

- Display: windowed 1920x1080, `vsync = 0`, `fps_cap = 0`, `fps_limit = 180`, `render_scale = 100`,
  `dynamic_resolution = 0`, `quality_preset = switch2`, `astc_quality = high`.
- Upscale: requested `fsr4` / `quality`, `scene_scale = 100`, `sharpness = 0.8`, `frame_generation = 0`.
  FSR4/FSR3 DLLs were missing, so the built-in TAAU ran: log `render config 0: output 1920x1080 from 960x540,
  shadow 2048` and `taau (built-in temporal) 960x540 -> 1920x1080`.
- NVN: `tex_prep_threads = 0`, `tex_prep_mb = 1024`, `tex_prep = 1`, `staging_ring_mb = 256`, `prewarm = 1`,
  `pool_upload_ms = 6`, `lean_draws = 1`, `gpl = 1`, `compile_priority = below`, `compile_eco = 1`.
- Perf: `target_fps = 179`, `stability = 1`, `scene_profiles = 1`, `scene_override = auto`, `mode = automatic`,
  `max_mip_bias = 0.75`, `enabled = 1`, `adaptive_mip = 0`; `[fefw] output = 1080p`, `fps60 = 1`, `fps120 = 1`.
- Startup: shader pack `preload.pack` has 12,009 shaders (684 MiB SPIR-V in 176 MiB); pipeline cache loaded
  39,347,876 bytes in 88.8–107.9 ms; 1,763 recorded pipelines; 389 usage keys loaded.

### Linux template and settings

`/root/ew-native/run`:

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `fefw.ini` | 867 | `638b0011b51224cfbc4895d049c64773e4d20e07b267de30d72645b508892263` |
| `controls.ini` | 4,463 | `aea14eff0c96bc40bd8e7eaef977cbe85451de066e28bb3e86d0e4b4bc0c7268` |
| `pipeline_cache.bin` | 32 | `b6222fdc09df78be050f20328ced8329d0fe9161ac307999bea14063febd1c48` |
| `pipeline_keys.bin` | 72,368 | `961115fec2a9bcbaa7e2228400e061d32586f0cf2a154cd1813b1c31810130c1` |
| `shader_order.txt` | 18,071 | `fab78d04e2e14aa5956dc9487bbe3d006bc97273108d59d06b381481d8fa5d97` |
| `save/` | 17 files, 521,655 B | `account/.../000/Auto` MD5 `b735a148b495846dbac017363772ab67` |

Settings and log facts:

- Display: windowed 1280x720, `vsync = 1`, `fps_limit = 60`, `render_scale = 50`, `dynamic_resolution = 0`,
  `quality_preset = switch2`, `astc_quality = fast`; `[upscale] mode = off`, `quality = native`,
  `scene_scale = 100`, `frame_generation = 0`; `[fefw] output = console`, `fps60 = 1`.
- NVN: `tex_prep_threads = 0`, `tex_prep_mb = 1024`, `tex_prep = 1`, `staging_ring_mb = 256`,
  `shader_preload_threads = 2`, `prewarm_threads = 2`, `prewarm = 1`, `pool_upload_ms = 6`, `lean_draws = 1`,
  `gpl_threads = 2`, `gpl = 1`, `compile_priority = idle`, `compile_eco = 1`; `[diag] watchdog_seconds = 30`;
  `[audio] sink = auto` (SDL/ALSA opened no device in WSL; warnings only, rendering continued).
- Log: presentation `fifo, vsync on, 4 image(s), 3 frames in flight, pacing to 59.9 fps, display 60 Hz`; window
  `1280x720`; TAAU first evaluation `colour R11G11B10F 1280x720 -> output R11G11B10F 2560x1440`.
- Scene: the hub NPC model limit line was logged at 13.2–15.8 s across the three runs. In run 1, the first
  30-frame `nvn.rstats` window at 49.6 s shows 359 draws/frame and the 30-frame `nvn.gpustats` window at 57.4 s
  shows 451 draws/frame; the game clock runs at 0.026x real time (0.7–0.8 fps). Cache: 32-byte template cache
  loaded in 1.9–2.1 ms; 238 recorded keys; 3,456–3,552 hits and 0 misses in the captured windows; 0 created.

## Results

### Microbenchmarks

`aether_bench`, medians of 3 runs (ns per lookup; hit rate in parentheses):

| Cache | Variant | Windows | Linux/WSL |
| --- | --- | ---: | ---: |
| Conflict | direct | 30.7882 (0.333776) | 6.6181 (0.333776) |
| Conflict | two-way | 25.1344 (0.666992) | 7.5246 (0.666992) |
| Conflict | four-way | 18.0285 (1.0) | 3.2723 (1.0) |
| Spread | direct | 13.8542 (0.854301) | 3.7368 (0.854301) |
| Spread | two-way | 16.894 (0.951284) | 3.3803 (0.951284) |
| Spread | four-way | 15.5153 (0.994329) | 2.6741 (0.994329) |
| Oracle | ns per frame | 97.8333 | 44.5603 |

Raw repeats: Windows conflict four-way 18.6075 / 18.0285 / 17.3564 ns, oracle 103.3333 / 97.3056 / 97.8333 ns;
Linux conflict four-way 4.6275 / 3.2723 / 3.2367 ns, oracle 44.5603 / 46.5083 / 40.9661 ns. The tool labels
this a synthetic component microbenchmark, not gameplay FPS.

`gfx_nvn_scene_stress`, 30 frames x 3,000 draws = 90,000 counted draws, descriptor sets 0:

| Metric | Windows median | Windows repeats | Linux median | Linux repeats |
| --- | ---: | --- | ---: | --- |
| Replay ms/frame | 1.72 | 1.72 / 1.76 / 1.66 | 1.95 | 2.01 / 1.95 / 1.46 |
| Replay us/draw | 0.57 | 0.57 / 0.59 / 0.55 | 0.65 | 0.67 / 0.65 / 0.49 |
| Wall ms/frame | 2.72 | 2.74 / 2.72 / 2.60 | 14.92 | 14.96 / 14.92 / 13.04 |

### Windows scene (3 clean runs, scripted `BENCH` window)

| Metric | Run 1 | Run 2 | Run 3 | Median |
| --- | ---: | ---: | ---: | ---: |
| Capture window (log seconds) | 44.919–74.905 | 36.418–66.420 | 36.439–66.440 | — |
| Presents / intervals | 3140 / 3139 | 3529 / 3528 | 3556 / 3555 | — |
| Mean FPS | 105.28 | 117.787 | 119.156 | 117.787 |
| 1% low FPS | 8.203 | 41.606 | 69.129 | 41.606 |
| 0.1% low FPS | 1.936 | 9.657 | 18.227 | 9.657 |
| Frame ms p50 / p95 | 8.333 / 8.334 | 8.333 / 8.334 | 8.333 / 8.334 | 8.333 |
| Frame ms p99 / p99.9 | 15.081 / 249.359 | 8.497 / 25.645 | 8.396 / 15.962 | 8.497 |
| Frame ms max | 1192.891 | 170.515 | 143.548 | — |
| Render-thread work p99 ms | 7.1 | 6.2 | 5.9 | 6.2 |
| GPU avg / p99 / max ms | 2.579 / 3.44 / 125.14 | 2.904 / 3.48 / 11.2 | 2.731 / 3.27 / 13.46 | 2.731 |
| GPU draws/frame | 704 | 772 | 757 | 757 |
| Renderer CPU ms/frame | 1.310 | 1.202 | 1.191 | 1.202 |
| Renderer replay ms/frame | 0.332 | 0.390 | 0.409 | 0.390 |
| `nvn.rstats` replay ms / draws | 2.42 / 706 | 2.56 / 770 | 2.71 / 758 | 2.56 / 758 |
| VRAM total peak MB | 4744.741 | 4839.731 | 4758.135 | 4758.135 |
| Pipeline cache hits / misses | 221666 / 214 | 331625 / 92 | 339280 / 92 | — |
| Pipeline cache hit rate | 0.999 | 1.0 | 1.0 | 1.0 |
| Pipeline cache created / prewarm waited | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| Cache load ms (bytes) | 107.4 (39,347,876) | 107.9 (39,347,876) | 88.8 (39,347,876) | — |

Run 1 started its `BENCH` window later (44.9 s; run 2/3 at 36.4 s) and contains a 1192.891 ms frame hitch. The
median includes all three runs. Frame pacing varies with the observed Windows background load; use the per-run
values and the evidence for comparison rather than a single number.

### Windows sampling profile (200 Hz, label `BENCH`)

The sampled scene run (1 repeat) measured: window 36.459–66.461 s, 3517 presents / 3516 intervals, mean
119.38 fps, 1% low 77.777 fps, 0.1% low 23.476 fps, p50 8.333 ms, p99 8.398 ms, max 100.116 ms, GPU 2.932 ms,
773.5 draws/frame, renderer CPU 1.193 ms/frame, renderer replay 0.393 ms/frame, `nvn.rstats` 2.62 ms
(768 draws/frame), VRAM peak 4821.84 MB, cache hits 323236 / misses 96 (rate 1.0), prewarm waited 0.

Folded stack file: 15,151,914 bytes in the raw capture; `prof_report.py --label BENCH --top 15` reports 5,981 samples
across 35 threads. Each sample records a state for every thread: 9,505 running thread-samples and 199,830
waiting thread-samples (total 209,335; 95.46% waiting). Waiting samples include blocked/idle threads, so the
shares below include wait frames.

Top self frames across all threads:

| Rank | Self frame | Samples | Share |
| ---: | --- | ---: | ---: |
| 1 | `nvn::be::cmdq::worker_main` | 1049 | 11.04% |
| 2 | `ntdll.dll!+0x6e000` | 489 | 5.14% |
| 3 | `ntdll.dll!+0x59000` | 329 | 3.46% |
| 4 | `f_71019730e0` | 288 | 3.03% |
| 5 | `nxrt::FrameLimiter::Impl::wait_until` | 204 | 2.15% |
| 6 | `nvn::be::cmdq::do_sync` | 195 | 2.05% |
| 7 | `f_7101980580` | 184 | 1.94% |
| 8 | `nvn::be::gpu::run_list` | 182 | 1.91% |
| 9 | `nxrt::dispatch_call` | 175 | 1.84% |
| 10 | `nvn::be::gpu::build_set_impl` | 172 | 1.81% |
| 11 | `nvn::be::gpu::begin_draw` | 162 | 1.70% |

Thread detail (running samples of each thread's 5,981 samples, and its own top self frames):

- `nvn-render`: 2,854 running (47.72%); self top: `ntdll.dll!+0x6e000` 13.49%, `wait_until` 7.15%,
  `do_sync` 6.83%, `run_list` 6.38%, `build_set_impl` 6.03%, `begin_draw` 5.68%, `amdvlk` 3.15%,
  `resolve_read` 2.87%, `resolve_in_pool` 2.35%, `resolve_texture_raw` 1.37%.
- `nvn-rec`: 2,036 running (34.04%); `cmdq::worker_main` 51.52% self.
- `audio-dsp`: 379 running (6.34%); top self `Reverb3dCommand::ProcessReverb3dGeneric` 20.32%.
- `guest-100`: 0 running (all waiting).
- `main`: 1,718 running (28.72%); top self `dispatch_call` 6.58%.
- Full thread list and inclusive frames are in `windows-prof-report.json`.

Linux has no folded profile: POSIX `tt_posix.cpp`/`diag_posix.cpp` stubs disable the sampler
(`prof_sampler_start()` is a no-op) and the test script runner is Windows-only.

### Linux scene (3 repeats, wall window 45–75 s, llvmpipe)

| Metric | Run 1 | Run 2 | Run 3 | Median |
| --- | ---: | ---: | ---: | ---: |
| Frame range in window | 88–110 | 76–98 | 76–99 | — |
| Presents / intervals | 23 / 22 | 23 / 22 | 24 / 23 | — |
| Mean FPS | 0.771 | 0.760 | 0.776 | 0.771 |
| 1% low FPS | 0.702 | 0.644 | 0.705 | 0.702 |
| 0.1% low FPS | 0.702 | 0.644 | 0.705 | 0.702 |
| Frame ms p50 | 1290.806 | 1303.449 | 1283.928 | 1290.806 |
| Frame ms p95 | 1412.775 | 1480.844 | 1351.877 | — |
| Frame ms p99 | 1422.292 | 1537.634 | 1403.470 | 1422.292 |
| Frame ms max | 1424.380 | 1552.057 | 1417.863 | — |
| Renderer CPU ms/frame | 184.678 | 187.932 | 186.722 | 186.722 |
| Renderer replay ms/frame | 0.919 | 0.961 | 1.031 | 0.961 |
| `nvn.rstats` replay ms / draws | 26.99 / 359 | 13.81 / 462 | 13.08 / 462 | 13.81 / 462 |
| GPU avg / p99 / max ms | 1053.32 / 3131.23 / 3131.23 | 1275.68 / 1509.33 / 1509.33 | 1268.70 / 1625.52 / 1625.52 | 1268.70 |
| GPU draws/frame | 451 | 463 | 463 | 463 |
| VRAM total peak MB | 3313.197 | 3313.197 | 3313.197 | 3313.197 |
| Pipeline cache hits / misses | 3552 / 0 | 3504 / 0 | 3456 / 0 | — |
| Pipeline cache hit rate | 1.0 | 1.0 | 1.0 | 1.0 |
| Pipeline cache created / prewarm waited | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| Cache load ms (bytes) | 1.9 (32) | 2.1 (32) | 1.9 (32) | — |

The window contains only 22–23 frame intervals, so the 1% and 0.1% lows both equal the slowest interval. The
render-thread hitch windows are 0 in the report (`work_p99_ms = null`). These numbers describe llvmpipe software
Vulkan on WSL2, not a hardware GPU. The engine exited with code 124 (deadline teardown) in all runs; this is
expected, and `scene_bench.py capture` produced reports with capture exit code 0.

## Reproduce

The 2027-01-01 capture used local scripts in `work/bench/`. The reusable baseline build and evidence scripts are now
tracked in `engine/weavecore/tools/perf/`, so future runs do not depend on those ignored files. The recorded command
blocks below keep capture-time binary names and paths (`fefw.exe`/`fefw`); current builds produce `weavecore.exe` /
`weavecore`.

### Commands used

Windows clean baseline (from `engine/weavecore`):

```bash
python -I tools/perf/baseline_bench.py \
  --label win-rx7900xt --out-dir ../../work/bench/baseline-2027-01-01/win \
  --project-root . --repo-root ../.. \
  --nxrt-tests D:/EmblemWeave-dev/runtime-build/release/nxrt_tests.exe \
  --gfx-tests D:/EmblemWeave-dev/runtime-build/release/nxrt_gfx_tests.exe \
  --micro-repeats 3 \
  --scene-exe D:/EmblemWeave-dev/tmp/ew-perf-build/fefw.exe \
  --scene-template ../../work/bench/spin-stats \
  --scene-route ../../work/bench/spin-stats/profile.nxs \
  --scene-repeats 3 --scene-tag win-scene --sampler-hz 0
```

Windows sampler run (one scene repeat, 200 Hz folded stacks):

```bash
python -I tools/perf/baseline_bench.py \
  --label win-rx7900xt-sampler --out-dir ../../work/bench/baseline-2027-01-01/win-sampler \
  --project-root . --repo-root ../.. --skip-micro \
  --scene-exe D:/EmblemWeave-dev/tmp/ew-perf-build/fefw.exe \
  --scene-template ../../work/bench/spin-stats \
  --scene-route ../../work/bench/spin-stats/profile.nxs \
  --scene-repeats 1 --scene-tag win-sample \
  --sampler-hz 200 --sampler-label BENCH
```

Linux/WSL baseline (from `engine/weavecore`; compile the CSV line-buffer helper first):

```bash
cc -shared -fPIC -O2 tools/perf/csv_linebuf.c -o ../../work/bench/csv-linebuf.so -ldl
LD_PRELOAD=$PWD/../../work/bench/csv-linebuf.so python3 -I tools/perf/baseline_bench.py \
  --label linux-wsl-llvmpipe --out-dir ../../work/bench/baseline-2027-01-01/linux-wsl \
  --project-root . --repo-root ../.. \
  --nxrt-tests /root/ew-build/runtime-head/nxrt_tests \
  --gfx-tests /root/ew-build/runtime-gfx-head/nxrt_gfx_tests \
  --micro-repeats 3 \
  --scene-mode wall --scene-max-seconds 85 \
  --scene-wall-start 45 --scene-wall-end 75 \
  --scene-exe /root/ew-native/build/game/fefw \
  --scene-template /root/ew-native/run \
  --scene-repeats 3 --scene-tag linux-scene
```

Single-tool re-parse and summary commands:

```bash
python -I tools/perf/scene_bench.py report --run-dir ../../work/bench/baseline-2027-01-01/win/runs/win-scene-2
python -I tools/perf/scene_bench.py report --run-dir ../../work/bench/baseline-2027-01-01/linux-wsl/runs/linux-scene-1 \
  --wall-start 45 --wall-end 75
python -I tools/perf/prof_report.py ../../work/bench/baseline-2027-01-01/win-sampler/runs/win-sample/prof_samples.folded \
  --label BENCH --top 15 --json ../../work/bench/baseline-2027-01-01/win-sampler/runs/win-sample/prof-report.json
```

### Reusable scripts

The baseline build and evidence scripts are tracked in `engine/weavecore/tools/perf/`:

| Script | Purpose |
| --- | --- |
| `baseline-build-win.cmd` | Build the configured Windows game target and runtime test binaries. |
| `reconfigure-baseline-win.cmd` | Configure `engine/weavecore/game-build/weavecore` and `engine/weavecore/runtime`, then build the game target. |
| `baseline-stage-wsl.sh` | Copy current `recomp/include` into the staged WSL source tree and build the native game target. |
| `baseline-linux-run.sh` | Compile `csv_linebuf.c` and run the Linux/WSL baseline capture. |
| `build-baseline-evidence.py` | Copy raw reports and rebuild `summary.json` and `MANIFEST.sha256`. |

Each script resolves the repository root from its own location or uses `REPO_ROOT`. Override defaults with
environment variables:

- Windows builds: `GAME_SOURCE_DIR`, `GAME_BUILD_DIR` (`FEFW_BUILD_DIR` is accepted as an old alias),
  `RUNTIME_SOURCE_DIR`, `RUNTIME_BUILD_DIR`, `LOG_DIR`, `CMAKE`, `VCVARS64`, `JOBS`, `GAME_TARGET` (default `weavecore`),
  `RUNTIME_TARGETS`, `CMAKE_CONFIGURE_ARGS`, `RUNTIME_CONFIGURE_ARGS`. `reconfigure-baseline-win.cmd` configures both
  build directories; defaults use ignored `build/baseline/*` build directories and `work/bench/logs` logs.
- WSL build: `SOURCE_DIR`, `WSL_ROOT` (default `$HOME/ew-native`), `BUILD_DIR`, `STAGE_SRC`, `BACKUP_INCLUDE`,
  `GAME_TARGET`, `JOBS`, `LOG_FILE`. The staged source defaults to the source directory in the build's
  `CMakeCache.txt`, or `$WSL_ROOT/src-weavecore` when no cache exists.
- WSL capture: `WSL_ROOT`, `ENGINE_DIR`, `OUT_DIR`, `LABEL`, `CSV_SO`, `CC`, `PYTHON`, `NXRT_TESTS`, `GFX_TESTS`,
  `SCENE_EXE`, `SCENE_TEMPLATE`, `SCENE_TAG`, `MICRO_REPEATS`, `SCENE_REPEATS`, `MAX_SECONDS`, `WALL_START`,
  `WALL_END`, `EXTRA_ARGS`. Defaults use `$HOME/ew-native` and `$HOME/ew-build`; default output is
  `work/bench/baseline-<date>/linux-wsl`.
- Evidence: `build-baseline-evidence.py` accepts `--baseline`, `--config`, `--raw-dir`, `--out-dir`, `--tools-dir`,
  `--template-dir`, `--csv-so` and `--expect-*-repeat` overrides. Relative paths are from the repository root.
  Baseline-specific report metadata lives in `baseline-evidence-<date>.json` next to the script (for example
  `baseline-evidence-2027-01-01.json`); copy and adjust that file for another baseline instead of editing the script.

Examples (from the repository root; the Windows commands can also run from `engine/weavecore` as
`tools\perf\<script>`):

```bat
rem Windows: configure and build with ignored default build directories, or set the build-dir variables first
engine\weavecore\tools\perf\reconfigure-baseline-win.cmd
engine\weavecore\tools\perf\baseline-build-win.cmd
```

```bash
# Linux/WSL: output to the ignored baseline area and run the full capture
OUT_DIR="$PWD/work/bench/baseline-2027-01-01/linux-wsl" \
  sh engine/weavecore/tools/perf/baseline-linux-run.sh

# Rebuild the curated evidence folder from the raw captures
python -I engine/weavecore/tools/perf/build-baseline-evidence.py
```

The 2027-01-01 Windows binary was built with the earlier local `reconfigure-baseline-win.cmd` and
`baseline-build-win.cmd` copies. The Linux binary was built after staging `recomp/include` into
`/root/ew-native/src-weavecore` (now automated by `baseline-stage-wsl.sh`) and building the `weavecore` target.
The WSL runner is `baseline-linux-run.sh`.

### Evidence files

`docs/evidence/performance/baseline-2027-01-01/`:

- `summary.json`: hardware, source/build state, tool hashes, scenario settings, templates, all per-repeat scene
  reports, micro medians, profiler samples/top frames/threads and limitations.
- `windows-host.json`, `windows-micro.json`, `windows-scene.json`.
- `windows-sampler-host.json`, `windows-sampler-scene.json`, `windows-prof-report.json`.
- `linux-host.json`, `linux-micro.json`, `linux-scene.json`, `linux-baseline.json` (includes Linux `micro` and
  `scene` together).
- `MANIFEST.sha256`: SHA-256 of every evidence file except the manifest itself.

### Limitations and noise

- Windows run 1 includes a 1192.891 ms hitch and began its window at 44.9 s instead of 36.4 s; the 3-run medians
  include it. Run-to-run Windows spread is large (mean 105.28–119.156 fps).
- The Windows host was dirty (156 entries) before the baseline task; the runtime tree hash is identical on both
  platforms. Linux raw git dirty state is `null` because `git status` timed out over the WSL `/mnt/c` mount.
- FSR4 was requested on Windows but unavailable, so the built-in TAAU path ran. FSR/uupscaler comparisons need
  the DLLs installed.
- The Windows sampler is a 200 Hz RunList stack sampler on one repeat; 95.46% of thread-sample states are waiting,
  and sample counts are not wall-time percentages. No Linux sampler exists in this tree (POSIX stub).
- The Linux baseline is WSL2 llvmpipe CPU Vulkan with 16 GB VM RAM, 60 Hz FIFO vsync and render scale 50. It is
  not comparable to physical-GPU gameplay and is not the prior bare-metal Arch+RADV setup described elsewhere in
  `PERFORMANCE.md`.
- Linux scene uses a fixed 45–75 s log-time wall window (no marker script), so draw counts vary across windows
  (359–463 draws/frame in stats) and only 22–23 intervals are captured. The 1% and 0.1% lows equal the slowest
  frame.
- Linux engine deadline teardown uses `_Exit(124)` and skips stdio flushes; `csv_linebuf.c` is a capture-only
  preload helper that keeps `frames.csv`/`renderer.csv` rows up to the deadline. Audio warnings about the missing
  ALSA device are expected in WSL and do not stop the run.
- Microbenchmarks are synthetic component tests, not gameplay FPS.
