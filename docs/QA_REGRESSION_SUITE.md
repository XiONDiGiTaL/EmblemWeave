# Real-gameplay regression suite

Repeatable tests that drive the running game with real window input and measure what it does. The tools are in
`tools/qa/`; the save library and the run artifacts are outside the repository. The first automated pass ran on
2026-12-26. This page is that pass's record, and the second-pass section near the end adds the dialogue spike profile
and the 15-cycle soak run from the same day. The third-pass section records the suite and the soak against the
published commit `31d2aaec`, with the engine rebuilt from a clean export; the full record, logs and screenshots are
in [the 0.1.48 gameplay evidence page](evidence/0.1.48/GAMEPLAY_31D2AAEC_EVIDENCE.md). The suite is **not complete**: the long sessions (1 h, 2 h), the Save Editor
copy and the in-game save → relaunch → reload check were not run (see "Not done in this pass").

## Tools

| File | What it does |
| --- | --- |
| `tools/qa/gameplay_suite.py` | Reads a case file (JSON), copies the case's save to the test install's `Auto` slot, launches `weavecore.exe --ini <install>/data/play/emblemweave.ini`, sends real clicks and key events to the game window, waits for log lines, takes screenshots, samples the process every second, and closes the game with `WM_CLOSE`. It keeps the `Auto` that was there before the suite and puts it back at the end. |
| `tools/qa/gpu_sampler.ps1` | Samples `\GPU Engine(*)\Utilization Percentage` (sum of the 3D engines) once a second into a CSV while the game runs. |
| `tools/qa/analyze_gameplay_log.py` | Turns a run's `weavecore.log` plus its CSVs into one block of numbers: load time and load hitches, fps and 10-second windows, 1% low, worst frame, frame spikes with their cause, footprint, RAM, video memory, working set, handles, threads, guest pool census per map load, audio queue/underruns/dropped, CPU per core, GPU present time and utilization, error lines, shutdown lines. `--json` writes the same as JSON. |

Case steps: `wait` (seconds after launch), `rel` (sleep), `click`, `key`, `hold`, `taps`, `wheel`, `until` (wait for a
log line after the last input), `mark` (record the time and name the phase), `shot`, `close`. The driver has no positive
"in play" check: a click that misses the title still ends `ok=True` (as in the `S12` probe), so each run keeps its
loaded screenshot as the check. The case files are in `tools/qa/cases/` (`hub_route_dialogue_battle.json`,
`probe_library.json`, `soak_15cycles.json`); they name the save folders of the library below.

Slow-frame profile: add `[prof] sample_hz = 500` and `hitch_ms = 20` (and `sample_out = <folded file>`) to the install's
`emblemweave.ini`, run one case, then `python engine/weavecore/tools/perf/prof_hitch.py <folded> --log <run log> --map
<weavecore_rt.map> --min-ms 50`. The map comes from a runtime build linked with `/MAP` (`build_weavecore.ps1 ... -Target weavecore_rt
-CMakeArgs '-DCMAKE_SHARED_LINKER_FLAGS=/MAP'`). Samples are 2 ms each at 500 Hz; frames under `hitch_ms` are not
sampled.

```
python tools/qa/gameplay_suite.py --cases cases.json --out <runs dir> [--only ID,ID]
python tools/qa/analyze_gameplay_log.py <run>/<id>.log --meta <run>/<id>.json \
       --gpu <run>/<id>_gpu.csv --procs <run>/<id>_procs.csv --json <run>/<id>_analysis.json
```

The title flow the cases use (measured, not required by the game): at t = 12.8 s click the window centre (window pixel
648,379, on "Press any button"); wait for `fs: save data opened` (Continue gets the cursor, about 0.6 s later); Enter;
wait 2.0 s for the confirm dialog; Enter again (Yes); wait for `nvn.census: loaded`. A second Enter sent 1.0 s after
the first is swallowed by the dialog animation and the dialog stays open (seen in the first probe run).

## Save-state library

Copies only, under `<qa-work>/saves/<id>/Auto` on the test machine; the original `Auto` slot was copied to
`saves/_account_snapshot/` first. Twelve of the thirteen copies loaded into the state shown (probe case: Continue, two
screenshots at loaded + 2.5 s and + 8.5 s, clean window close); `S12` did not pass the title and is not validated.

| Save id | MD5 (first 8) | Bytes | Source | What loads | Covers |
| --- | --- | --- | --- | --- | --- |
| `S01_hub_ch4_dagsion` | `b735a148` | 57,195 | installed `Auto` (= `save-keep-run13/Auto`) | Dagsion hub, Ch.4 "Unlikely Allegiances", 1449 3/1 Thu 17:59, 24 turns left, at the Perch; Base Menu gold 9,999,999, Divine Sand 100, Renown Lv 12★ | Dagsion exploration, cold/warm route |
| `S02_dagsion_obelisk_hall` | `4c47cf12` | 35,500 | account slot `Route_Ism` | Dagsion obelisk hall, player before the "Wolf Obelisk" with Troy beside it | Dagsion, other location |
| `S03_battle_ch4_mid` | `1db2f2a9` | 245,799 | `save-keep/Auto.choreless-battle` (same as `save-current-battle-2/Auto`) | Ch.4 battle in progress, 9 units, mid-fight; F1 Cheats tab 9 rows | battle, F1 overlay |
| `S04_battle_ch4_start` | `5f0ba323` | 207,107 | `backup/save-before-choreless/.../Auto` | The same Ch.4 battle at turn 1, player phase, pre-mod; Theodora Lv 6 34/34, threat ranges shown | battle start |
| `S05_dialogue_dagsion_base` | `6483d2ea` | 55,951 | `save-keep/save-choreless-run9-dagsion/Auto` | Dagsion Base courtyard, Tobias speaking at once (portrait, text box, 4 NPCs, player), Auto-Advance prompt | dialogue sequence |
| `S06_early_palace_1446` | `7704e5fe` | 28,189 | account `Auto.bak` | Palace hall, 1446 2/1 Sun, objective "Head to King Sergio's room.", NPCs Hover, Kunnos, Bonaventure, Tobias with lines | early game, several speakers |
| `S07_early_desert_1453` | `a768c311` | 22,775 | account `Chapter_Ism_0_2` | Red desert ruins, 1453 12/16 Fri, "Examine" prompt, objective "Investigate places of interest." | early game, other location |
| `S08_dialogue_troy_desert` | `47af568f` | 25,474 | account `Chapter_Ism_0_3` | Troy speaking in the dark hall, choice "What is this place?" on screen | dialogue with a choice |
| `S09_storybook_troy` | `c9061131` | 23,426 | account `Chapter_Seo_1_1` | Illustrated storybook narration (Troy, "the dragon called Dagda the Great ... cracked the desert egg") | narrated story scene |
| `S10_dialogue_theodora_field` | `3275ffaf` | 24,467 | account `Chapter_Seo_1_2` | Theodora in a grassy field, text typing out | dialogue |
| `S11_cutscene_balcony` | `2244c42e` | 25,845 | account `Chapter_Seo_1_4` | Wide cinematic shot of a pillared building, figure on the balcony, on-screen narration "Fourteen centuries have passed now ..." | cutscene |
| `S12_chapter_bookmark_1_3` | `b8fd9579` | 62,712 | account `Chapter_Seo_1_3` | Not classified: the probe missed the title menu (screenshot showed "Press any button") | to retry |
| `S13_alias_battle_mid` | `1db2f2a9` | 245,799 | duplicate of `S03` | same as `S03` | alias, not a separate state |

`Route_Seo` (56,653 bytes) loaded to the same Perch state as `S01` and was not kept as a separate entry. The editor was
not used for the library: it edits existing rows in place only and cannot create new progression states (see
[SAVE_EDITOR.md](SAVE_EDITOR.md) and the doc comment on `make_isolated_editor_test_copy`).

## Cases and results (2026-12-26)

Build: local development package `EmblemWeave-v0.1.48-beta.2` (not a published release; `<accept-root>/r2-34f9c701`, `weavecore.exe` MD5 `619c6847…`), test commit
`bba2dc18` plus this tool change (no runtime code changed). 1.1.0 dump, Chore-less and TrinityCore mods on, AMD Radeon
RX 7900 XT (19.2 GB budget), 16 cores, 32 GB RAM, Windows. Every case ended with `ok=True`, `closed_by_window=True`,
`0` error lines and the shutdown lines (`the window was closed`, `ending the process (pass)`, `Trinity ... stopped`).

| ID | Save | Actions | Expected | Actual | Result |
| --- | --- | --- | --- | --- | --- |
| `PROBE_*` (11 runs) | S02, S03, S04, S05, S06…S12, `Route_Seo` | title flow, 2 shots, close | the copy loads into a game state | 10 of 11 classified as in the library table; `S12` probe invalid (title not passed) | pass (10), retry (1) |
| `DAG_cold` | S01 | load; 3 s idle; route: W×14, S×12, A×20, W×24, (S×10, D×16, W×16, A×16)×2, D×16, W×20 (42.6 s); C/Esc, Tab/Esc, R/Esc; W×16, A×16, D×16, S×16; 3 s; close | walk the town, all three menus open and close, steady 60 fps | map loaded t=42.3 s; shots show Perch, Base Menu, walked to the horned woman; 4238 frames, 71 of 72 fps lines at 60.0 | pass |
| `DAG_warm` | S01 | same steps, second launch | same result, no higher memory | 4234 frames, 72 of 72 at 60.0; same footprint and video memory | pass |
| `DLG_advance` | S05 | load; Enter ×30 at 1.0 s; shots at 0, 6, 12, 18, 24, 30; close | dialogue advances through voices/camera; scene changes after it | shots: press 0 = Tobias's portrait and text; press 12 = courtyard view, no text box, UI prompts only (talk over); press 18 and later = the Foresight "Main Battle" panel. The panel replaced the scene between press 13 and press 18, and presses up to 30 stay on it (it needs Esc/M) | pass (part) |
| `BAT_resume` | S03 | load; F1; 3 s; Esc; close | battle resumes; F1 Cheats tab opens over it | battle map with wolves and party; F1 list visible; 604 frames at 60.0 of 60.0 | pass |

### Measurements

| Metric | DAG_cold | DAG_warm | DLG_advance | BAT_resume |
| --- | --- | --- | --- | --- |
| Map load (`fs: save data opened` → `nvn.census: loaded`) | 24.17 s (t=18.1 → 42.3 s) | 23.94 s (t=17.8 → 41.8 s) | 24.00 s (t=18.1 → 42.1 s) | 21.10 s (t=19.5 → 40.6 s) |
| Load hitch frames / longest | 5 / 757 ms (t=21.4 s) | 5 / 726 ms (t=21.1 s) | 5 / 751 ms (t=21.4 s) | 1 / 118 ms (t=20.8 s) |
| Frames in play window | 4238 | 4234 | 2411 | 604 |
| fps lines / at 60.0 (min) | 72 / 71 (59.0) | 72 / 72 (60.0) | 44 / 39 (55.9) | 14 / 14 (60.0) |
| 10 s windows / below 59 fps | 7 / 0 | 7 / 0 | 4 / 0 | 1 / 0 |
| 1% low: median (min) | 51.4 (50.5) | 50.4 (49.5) | 53.0 (50.8) | 52.8 |
| Worst frame in windows: median / max | 21.9 / 46.3 ms | 21.4 / 24.9 ms | 33.4 / 65.9 ms | 20.5 ms |
| Guest footprint | 4.52 → 4.59 GB (peak 5.02) | 4.51 → 4.52 GB (peak 5.01) | 4.39 GB (peak 4.92) | 4.38 GB (peak 4.61) |
| System RAM free | 10.0 → 10.1 GB | 10.1 GB | 10.5 GB | 11.7 GB |
| Video memory in use | 5.82 → 6.07 GB | 5.82 → 6.07 GB | 5.57 GB | 3.32 GB |
| Process working set | 8080 → 8193 MB | 8085 → 8128 MB | 7565 → 7582 MB | 5653 → 5654 MB |
| Handles / threads | 1310 → 1298 / 88 → 84 | 1310 → 1298 / 88 → 84 | 1311 → 1299 / 88 → 84 | 1299 / 89 |
| Audio queue avg; underruns; dropped | 41.9–42.2 ms; 0; 0 | 41.8–42.3 ms; 0; 0 | 42.0–42.2 ms; 0; 0 | 42.0–42.1 ms; 0; 0 |
| Audio written | 47,990–48,032 frames/s | 47,975–48,016 frames/s | 47,974–48,043 frames/s | 47,990–48,014 frames/s |
| CPU: process % of one core (max); machine busy | 173.9% (194%); 23% | 173.6% (195%); 20.6% | 150.2% (198%); 18.2% | 116% (one sample) |
| GPU present pass; 3D engine utilization mean / max / p95 | 0.033 ms; 35.0% / 51.1% / 38.8% | 0.033 ms; 35.2% / 48.8% / 39.4% | 0.035 ms; 22.4% / 36.0% / 34.9% | 0.041 ms; 39.4% / 45.6% |
| Map census: guest pools; images | 1 load; 1495 MiB (+621); 7157 MiB | 1 load; 1495 MiB (+662); 7157 MiB | 1 load; 1335 MiB (+453); 6842 MiB | 1 load; 627 MiB (−4); 4524 MiB |
| Error lines | 0 | 0 | 0 | 0 |

Frame spikes in `DLG_advance` (play window): 63.6 ms at t=51.0 s (hitch line: nothing tracked), 60.9 ms at t=52.0 s
(`pool_mirror_copied_kb +5464`, `write_faults +36`, `pipelines_created +11`), 64.0 ms at t=56.6 s (`pool_mirror_copied_kb
+212`, `write_faults +6`), 65.9 ms at t=57.6 s (`pool_mirror_copied_kb +44000`, `write_faults +177`,
`pipelines_created +18`), 57.9 ms at t=59.4 s (`pool_mirror_copied_kb +1172`, `write_faults +13`,
`pipelines_created +2`). Render-thread idle is 42–49 ms in all of them. Four of the five copy pool mirror bytes; the
largest copy (44 MB) is on the 65.9 ms frame. These five are the only hitch lines between the play window start
(t=42.1 s) and the close at 86.5 s.

### What this pass shows

- Audio stayed continuous in every case: one sink line per 10 s without gaps, 0 underruns, 0 dropped, 47,974–48,043
  frames written per second against a 48,000 rate. This measures the sink; it does not prove lip sync, which needs a
  listening check.
- Cold and warm launches of the same route give the same numbers within noise: same video memory steps (5.82 →
  6.07 GB in both), footprint 4.52 → 4.59 GB cold and 4.51 → 4.52 GB warm, working set within 70 MB. The route did
  not run long enough to tell a plateau from slow growth.
- Loading the hub copies 621–662 MB of guest pools and about 7.2 GB of images; the battle starts smaller (627 MiB /
  4.5 GB images). The census per load is the number to watch for retention on repeated transitions.
- Handles and threads fall at the end of each run (teardown), not grow.

## Not done in this pass

- **Long sessions**: the 1 h and ≥2 h sessions with repeated transitions were not run in this time box. The 15-cycle
  `SOAK_long` case (9.5 minutes in one hub, no map transitions) ran in the second and third passes below; it is not
  the 1 h or 2 h test. Issue #37 stays open.
- **Save Editor copy**: no save was generated or edited with the editor. The headless path is the ignored cargo test
  `make_isolated_editor_test_copy` (`EMBLEMWEAVE_TEST_SOURCE`/`EMBLEMWEAVE_TEST_DEST`, gold +1); it needs a launcher
  build that was not in the budget.
- **Save integrity (E)**: no in-game save, relaunch and reload was done. What is proven is that every library copy
  loads and that the installed `Auto` is restored after the suite (MD5 `b735a148…` checked after the runs).
- Only the probe screenshots exist for S02, S04, S06–S12: their dialogue/cutscene sequences were not advanced.
- The 65 ms spikes during the dialogue end and the 740–757 ms load hitch are recorded here; the second pass below
  profiles both. Neither is fixed.

## Second pass (2026-12-26, later): dialogue spikes, load stall and soak

Build: the runtime was rebuilt from `main` (`182c2733`; `weavecore.dll` 17,070,592 bytes, MD5 `7ed23fe2…`, linked with
`/MAP` from `game-build/weavecore/build/rtdll`) and copied over the installed beta.2 `weavecore.dll` for the profiled run; the
rest of the install, its mods (Chore-less, TrinityCore) and the save library are unchanged. The soak ran on the original
installed files.

### `DLG_advance` spikes (profile)

`DLG_advance` (case `S05`) ran again with the sampling profiler on in the install's `emblemweave.ini` (`[prof] sample_hz =
500`, `hitch_ms = 20`, `sample_out` in the run folder), analysed with `prof_hitch.py <folded> --log <log> --map
weavecore_rt.map --min-ms 50`. One sample is 2 ms, so a 60–70 ms frame has about 20–26 main-thread samples. The run passed
(`ok=True`, 51/51 steps), 49 fps lines in the play window (lowest 55.3), 1% low median 51.7, 0 error lines, 0 audio
underruns, footprint 4.38 GB, guest pools 1335 MiB, images 6842 MiB, as in the first pass. It reproduced the spikes:
six frames of 50 ms or more in the play window (65.5 ms at t=52.7 s, 63.7 at 52.8 s, 70.6 at 58.4 s, 70.7 at 58.5 s,
59.9 at 61.2 s, 50.0 at 63.8 s), the largest pool mirror copy 43.3 MB, the render thread idle 46–54 ms in five of the
six (33 ms in the 50.0 ms frame).

| Thread | Samples in the six frames | Where the samples are |
| --- | ---: | --- |
| `main` (game thread) | 131: 122 busy, 9 waiting | Busy: 107 samples in lifted game code (`f_71…`), 15 in runtime or host code (`dispatch_call` 5, `import_resolve_named` 3, `count_import` 2, mod DLL `Customizer.dll` 1, `block_on_wake` 1, `host_import` 1, `run_chain` 1, exe trampoline 1). Waiting: `cond_wait_ms` 5, `Customizer.dll` 3, `block_on_wake` 1 |
| all other threads | 4,454: 4,371 waiting, 83 at short work | waiting in `_Cnd_wait`, `wait_synchronization`, `block_on_wake`; the 83 other samples are short work between waits (largest: lifted code 11, NVN command-queue worker 9) |

The game thread is the slow frame: in 6 of the 32 dialogue key presses it is busy in its own lifted code (the dialogue
and scene setup), and the render thread waits for its next submission. The pool mirror copy is a symptom of the same frame,
not its cause: the new scene's draws want those pages, the copy runs on the render thread (`mirror_begin_submit`
samples are all on `nvn-render`), and its replay takes 10.9 ms on the largest copy (3.8–5.9 ms on the other five)
against a 46–54 ms main-thread stall. The samples show no runtime lock, HLE call or audio wait holding the game
thread (the 9 wait samples are 18 ms). The recompiler's own share is 15 of the 122 busy samples (12 %), with
`dispatch_call` (5) the largest runtime item. Cutting these six spikes needs a faster main thread or less work on it.

The 740 ms load frame (frame 724, t=19.7 s) profiled as the game thread on the CPU for 718 ms with 37,023 page
faults: 49% of its samples are waits entered through the Chore-less mod's `Customizer.dll` (74 hooks), the rest is guest
load code and runtime pool imports (25.3 ms). That stall is in the modded load, not in a runtime wait.

### `SOAK_long` (15 cycles in the hub)

`tools/qa/cases/soak_15cycles.json` (`S01`, 15 cycles of ~35 s, 519 s of play: walk, Base Map, Base Menu and Adventure
Guide every third cycle, F1 overlay every fourth, shots at cycles 5, 10 and 15 and F1 at 4, 8 and 12) ran on the
installed beta.2 files: `ok=True`, 153/153 steps, closed by the window, 569.5 s in all, 8 screenshots (the hub at cycle
15; the F1 Overview at cycle 12 shows 60.0 fps and 59.6 fps 1% low).

- Play window 41.9–567.7 s: 31,468 frames, 520 fps lines (517 at 60.0, two at 59.9, one at 60.1), 52 ten-second
  windows, none below 59 fps; 1% low median 50.9 (min 46.8); worst frame in the windows 29.9 ms at most; no hitch line
  over 50 ms.
- Audio: 53 sink lines, 0 underruns, 0 dropped, 47,956–48,040 frames/s written, no gap over 15 s.
- Guest footprint 4.39 → 4.40 GB (max 4.40, peak 4.70); video memory 5.82 → 6.07 GB (max 6.07); guest pools
  1495 MiB and images 7157 MiB after the one map load.
- Working set 8056 → 8100 MB (max 8157); mean of cycles 1–3 8075 MB, of cycles 12–15 8100 MB (+25 MB). Handles
  1310 → 1283 (max 1311), threads 88 → 79 (max 88). No error line; clean shutdown (`the window was closed`, `ending the
  process (pass)`, `Trinity ... stopped`).
- Private bytes are the one number that did not settle: 10,440 → 10,725 MB. The baseline is 10,450–10,468 MB; cycles
  carry short humps of about 55 MB. From cycle 9 (t≈330 s) the humps reach 10,724 MB, in cycle 12 and late in cycle 15
  they reach 10,853 MB, and from t=541 s to the close the process holds 10,725 MB (+256 MB over the mid-run baseline).
  Working set, guest footprint and video memory did not rise with it. The cause is not identified; this is the number
  to watch in the 1–2 h run.

This is 9.5 minutes in one hub with no map transition: frame rate, audio, working set, footprint and video memory are
flat across the 15 cycles within the noise above, and the run gives no sign of the two-hour growth issue #37
describes. It does not replace the 1 h and ≥2 h sessions with repeated scene transitions; #37 stays open.

## Third pass (2026-12-26, later): suite and soak on the published commit 31d2aaec

Build: `31d2aaec` exported with `git archive` and built outside the repository: runtime `weavecore.dll` 17,070,592
bytes MD5 `92ced041…` (671 build steps), player `weavecore.exe` 174,058,496 bytes MD5 `5f589766…` (built with the
install's Zig 0.17.0, 850 s), `main.sites` = the commit's file plus the 158 Chore-less hook lines (MD5
`8c8e2751…`), `main.plain` = the install's (MD5 `375b546f…`). Those engine files were swapped into the beta.2
install for the runs and restored afterwards (MD5s match the backups: `weavecore.exe` `619c6847…`, `weavecore.dll`
`54807043…`); launcher, data, mods (Chore-less 74 hooks, TrinityCore 0.4.0) and the save library are the beta.2
ones. Full record, logs and screenshots: [GAMEPLAY_31D2AAEC_EVIDENCE.md](evidence/0.1.48/GAMEPLAY_31D2AAEC_EVIDENCE.md).

`hub_route_dialogue_battle.json` ran three times. Run 1 (first launch after the swap): `DAG_warm` passed 45/45;
`DLG_advance` and `BAT_resume` timed out at the title (`fs: save data opened` after the click, 2 steps done);
`DAG_cold` ran the title flow, reached `nvn.replay: loading end` at 43.0 s (run 3: 21.7 s, `nvn.census: loaded`
42.5 s), and timed out waiting for `nvn.census: loaded`. Run 2 passed in steps for all four cases, but
`DLG_advance` crashed on the host at t=47.68 s (`HOST EXCEPTION 0xC0000005`, `weavecore.exe+0x8973c86`, reading
`0xffffffffffffffff`, last guest function `f_750084c7a0`, exit code 4, 144 `E` lines, no shutdown lines). Run 3
is the clean full result: 0 error lines, 0 `HOST EXCEPTION` and clean shutdown in all four logs.

| ID | Steps | Duration | Result |
| --- | --- | ---: | --- |
| `DAG_cold` | 45/45 | 118.24 s | pass; shots of the Perch hub, Base Map, Base Menu, Adventure Guide |
| `DAG_warm` | 45/45 | 111.76 s | pass; 17 frames over 50 ms (16 texture uploads, 1 pool-mirror copy), 2 windows below 59 fps |
| `DLG_advance` | 51/51 | 91.26 s | pass; Tobias dialogue → Foresight "Main Battle" panel; 5 spikes (worst 70.3 ms) |
| `BAT_resume` | 18/18 | 55.4 s | pass; battle resumed; F1 overlay opened and closed |

| Run 3 metric | DAG_cold | DAG_warm | DLG_advance | BAT_resume |
| --- | --- | --- | --- | --- |
| Map load | 24.21 s | 24.05 s | 24.01 s | 21.09 s |
| Load hitch frames / longest | 6 / 847.8 ms | 6 / 847.1 ms | 5 / 760.3 ms | 2 / 132.7 ms |
| Frames in play window | 4234 | 4150 | 2404 | 1211 |
| fps lines / at exactly 60.0 (min; 59.5–60.5 count) | 73 / 69 (59.9; 73) | 71 / 51 (50.9; 52) | 46 / 39 (55.5; 41) | 15 / 15 (60.0; 15) |
| 10 s windows / below 59 fps | 7 / 0 | 7 / 2 | 4 / 1 | 2 / 0 |
| 1% low: median (min) | 51.2 (50.2) | 49.9 (12.0) | 51.3 (43.6) | 52.6 (51.5) |
| Worst frame in windows: median / max | 21.3 / 25.1 ms | 25.5 / 87.8 ms | 35.5 / 70.3 ms | 20.9 / 22.2 ms |
| Guest footprint | 4.44 GB | 4.57 → 4.58 GB | 4.49 GB | 4.39 GB |
| Video memory | 5.82 → 6.07 GB | 6.10 GB | 5.60 GB | 3.35 GB |
| Working set | 8067 → 8108 MB | 8072 → 8260 MB | 7667 → 7685 MB | 5573 → 5575 MB |
| Private bytes | 10,486 → 10,766 MB | 10,446 → 10,938 MB | 10,329 → 10,593 MB | 7930 → 7933 MB |
| Audio underruns; dropped | 0; 0 | 0; 0 | 0; 0 | 0; 0 |

Run 2 `DAG_warm` had no hitch line (74 fps lines, 72 at exactly 60.0, worst frame 26.7 ms, working set
7996 → 8043 MB). Run 3 `DAG_warm` has 17 frames over 50 ms: frame 2480 at t=48.8 s (83.0 ms) is a pool-mirror
copy (`pool_mirror_copied_kb +2500`, replay 71.5 ms); the other 16 are texture-upload frames of 79.4–87.8 ms
(0.5–2.0 MB, 1–4 uploads; e.g. frame 3284 at t=62.3 s, 86.1 ms, game thread on the CPU 82.6 ms, render thread
idle 69.0 ms, 257 page faults). The `DLG_advance` crash was seen once in 3 launches of that case on this build
(a separate re-run and run 3 passed 51/51); it is not fixed and its cause is not identified.

### `SOAK_long` (15 cycles)

`soak_15cycles.json`: `ok=True`, 153/153 steps, closed by the window, 597.34 s, 0 error lines, clean shutdown;
load 24.4 s (longest load hitch 805.6 ms). The desktop was in use: other application windows cover the game at
the cycle 5, 10 and 15 screenshots.

- Play window 42.6–594.3 s (log time): 32,442 frames, 546 fps lines (471 at exactly 60.0, 499 within
  59.5–60.5, 18 below 59, min 14.2), 54 windows, 6 below 59 fps, 1% low median 50.6 (min 22.4), worst frame
  892.9 ms, 17 hitch lines over 50 ms.
- Spikes: 67.8 ms at t=46.6 s, early in the play window; 7 frames of 420.1, 132.2, 821.3, 537.6, 61.8, 119.8 and 892.9 ms between t=150.5
  and 283.2 s (the two largest changed no tracked counter, render thread idle 804 and 877 ms; machine busy
  53–74% of 16 processors in that period against 187–241% of one core for the game); 9 texture-upload frames of
  80.5–90.4 ms between t=381.3 and 487.5 s.
- Audio: 56 lines, 0 underruns, 0 dropped, 47,959–48,062 frames/s, no gap over 15 s. Footprint 4.38 → 4.52 GB
  (peak 4.95), video memory 5.82 → 6.07 GB, pools 1495 MiB / images 7157 MiB after one load. Working set
  7940 → 8062 MB (max 8087); private bytes 10,442 → 10,840 MB (max 10,843); handles 1281 → 1270; threads
  87 → 80. CPU: process mean 189% (max 241%), machine mean 30% (max 74%); GPU present 0.032 ms, 3D utilization
  31.6% mean.
- The earlier beta.2 soak (second pass) was clean: 520 fps lines (517 at 60.0), 0 windows below 59, no hitch
  line, worst frame 29.9 ms, machine 20.4% busy. The frame numbers of this soak are not comparable with it;
  audio, footprint, video memory and shutdown are. Private bytes did not settle: +398 MB (beta.2 soak +285 MB).

This adds engine evidence for the published commit, not a new long session: no 1 h or 2 h run, no in-game save,
no Save Editor copy, no controller, one 1280x720 windowed configuration. The launcher was not rebuilt from
31d2aaec (beta.2 launcher and data), both QA mods were on, and the `DLG_advance` crash and the frame spikes stay
open.
## Hardening pass: Cetus animation scene and vendor matrix (not yet run)

The shared-engine hardening pass adds two QA items that still need real hardware
runs. They are recorded here so the next gameplay pass can execute them without
changing the existing cases:

- **Cetus-animation regression scene:** a battle on the Cetus map, loaded from
  a save with the Cetus battle animation, observed until the animation ends and
  the map returns. Capture the log (with `NXRT_GFX_LOG_FPS=1`), the device-lost
  report if one occurs, and `docs/PERFORMANCE.md` gauges. Repeat on Intel Arc,
  AMD iGPU/RADV and NVIDIA. The device-lost report now names the perf scene,
  last GPU marker, CPU breadcrumbs and recent submissions
  (`runtime/docs/HARDENING.md`). This scenario has not been run in this pass.
- **Vendor matrix:** record GPU, driver version, Vulkan version, window mode,
  HDR on/off and whether device loss occurred for each of:
  - Intel Arc (integrated and discrete);
  - AMD iGPU / RADV (including Steam Deck/RADV handoff);
  - NVIDIA (Windows driver).
  No vendor hardware was available for this pass; all hardening guards are
  covered only by synthetic tests.

The 2-hour soak harness for scene transitions and audio batch loads is
`tools/qa/soak_harness.py` (`runtime/docs/HARDENING.md`). Its synthetic smoke
mode was run locally; the real 2-hour run and its memory-curve acceptance remain
open.
