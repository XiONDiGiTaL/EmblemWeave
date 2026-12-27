# EmblemWeave 0.1.48 published commit 31d2aaec: Windows gameplay suite and soak record, 2026-12-26

**Source:** `31d2aaec2f319e5bb035c854bda21d5db71b7bba` (the last code commit before the 0.1.48 release train;
23 commits after the beta.2 engine `34f9c701`), exported with `git archive` and built outside the repository.
**Status:** gameplay regression suite **PASS** on the third full run (4 of 4 cases, all steps, 0 error lines and
clean shutdown in each log); the 15-cycle soak **PASS** in steps, audio and shutdown, with frame spikes that limit
what its frame-rate numbers show. Two limits stay open: an intermittent host crash in `DLG_advance` (1 of 3
launches of that case on this build) and frame spikes in the run 3 `DAG_warm` and in the soak, in a session where
other desktop applications were active.

This page records real-gameplay evidence for the published commit: hub routes, Base Map, Base Menu, Adventure
Guide, dialogue advance, battle resume and the F1 overlay, plus the 15-cycle soak, driven by
`tools/qa/gameplay_suite.py` with real window input and measured by `tools/qa/analyze_gameplay_log.py`. The tool
descriptions, case steps, save library and the earlier passes on the installed beta.2 files are in
[QA_REGRESSION_SUITE.md](../../QA_REGRESSION_SUITE.md). This is **not** a long-session record: no 1 h or 2 h
session was run; issue #37 stays open.

## 1. Build and install

### 1.1 Export and build

* `git archive 31d2aaec` was extracted to `D:/EmblemWeave-dev/tmp/qa/accept-31d2aaec/src`; the untracked build
  inputs (`tools/cache/deps`, `tools/textures/third_party`) were copied beside it. The `units.cpp` MD5 of the
  export (`780da9d3b0d9818b6b98ef14d1f1b6df`) equals the commit's file.
* Runtime, from the export: `game-build/scripts/build_fefw.ps1 -Config Release -BuildDir <out>/build/rtdll -Target
  fefw_rt -CMakeArgs '-DFEFW_RT_DLL=ON' -Jobs 16` — exit 0 after 671 build steps; the ASTC transcoder was built
  from source.
* Player, from the export: `fefw_build.py --emblemweave --exefs <install>/engine/fefw-recomp/game/dump/exefs
  --sites <merged main.sites> --plain <main.plain> --out <out>/fefw.exe --work <out> --zig <install>/engine/fefw-recomp/tools/bin/zig.exe
  --cpu v3 --jobs 16 --keep` — exit 0 after 850 s (lift 232.8 s, compile 500.9 s, link 116.5 s), with the Python
  3.13.17 embeddable and the `requirements-player.txt` wheels, and the install's Zig 0.17.0.
* The hook-site files were prepared the way the launcher prepares them for this modded install: `main.sites` is
  the commit's `games/fefw/main.sites` plus the 158 hook-site lines of the Chore-less `Customizer.sites`, with
  duplicates against the base dropped; the merge logic was checked byte-identical against the installed beta.2
  merged `main.sites` (same mod lines, earlier base). `main.plain` is the install's `main.plain` (mod-patched
  ranges, unchanged).
* The built files were copied into the test install (`Z:/EW-Accept/r2-34f9c701/EmblemWeave-v0.1.48-beta.2`). The
  beta.2 files were backed up first and restored after the runs; the restored MD5s match the backups
  (`fefw.exe` `619c6847…`, `fefw_rt.dll` `54807043…` in both places, `fefw.sites` `48cb604d…`, `main.sites`
  `c3648aeb…`, `main.plain` `375b546f…`). The launcher `EmblemWeave.exe`, `data/` (dump, saves, mods,
  `fefw.ini`, `controls.ini`) were not changed and not rebuilt.

| Install path (under `engine/fefw-recomp/`) | Bytes | MD5 | SHA-256 / note |
| --- | ---: | --- | --- |
| `game-build/fefw/build/release/fefw.exe` | 174,058,496 | `5f589766abe3e69b861ce6bd09101ed2` | `1381e6923954c49e20245e1b100bed1a26fef75020330f10270769ec1c7a78be` |
| `game-build/fefw/build/release/fefw_rt.dll` | 17,070,592 | `92ced041edd922e9740d8949837a0604` | `125f851d6acd06c86a34e517ad7500df324f68afb277144010e815a9d81c4d37` |
| `tools/build/fefw_rt.dll` | 17,070,592 | `92ced041edd922e9740d8949837a0604` | same file |
| `game-build/fefw/build/release/fefw.sites` | 23,742 | `b45ead637f0416b9a67619560692d560` | hook sites for the runtime; log: `this build's hook sites: 294 (fefw.sites)` |
| `work/build/fefw-mod-sites/main.sites` | 23,693 | `8c8e27512d9ccef4916d1bf1b7faee8b` | base + 158 mod lines |
| `work/build/fefw-mod-sites/main.plain` | 119,955 | `375b546f750845f312c94950338e74de` | unchanged from beta.2 |

### 1.2 Run setup

| | |
| --- | --- |
| Host | Windows 11, AMD Ryzen 7 5700X3D (8 cores, 16 threads), 31.9 GB RAM, AMD Radeon RX 7900 XT (19.2 GB budget) |
| Install | `Z:/EW-Accept/r2-34f9c701/EmblemWeave-v0.1.48-beta.2` (beta.2 package, engine files from 31d2aaec as above) |
| Game data | Own dump, 1.1.0, `X:/FEFW/FEFW ROM/131072/romfs`; ExeFS from the install's `game/dump/exefs` |
| Mods | Chore-less (`Chore-less/Customizer.dll`, 74 hooks) and TrinityCore 0.4.0 (`TrinityCore/Trinity.dll`); log: `2 installed` |
| Saves | Library copies from `D:/EmblemWeave-dev/tmp/qa/saves` copied into `000/Auto` per case: `S01_hub_ch4_dagsion` (DAG), `S05_dialogue_dagsion_base` (DLG), `S03_battle_ch4_mid` (BAT) |
| Window | 1280x720 windowed, 60 fps (install `controls.ini`/`fefw.ini`) |
| Launch | `fefw.exe --ini <install>/data/play/fefw.ini`, real clicks and keys to the game window, `WM_CLOSE` to end |
| Case files | `tools/qa/cases/hub_route_dialogue_battle.json` (DAG_cold, DAG_warm, DLG_advance, BAT_resume), `tools/qa/cases/soak_15cycles.json` (SOAK_long) |
| Desktop load | Other desktop applications were open during the run, and in front of the game at the soak screenshots of cycles 5, 10, 15; CPU samples show the machine 30% busy on average and up to 74% of its 16 processors during the soak (the game process alone: mean 189%, max 241% of one core) |

## 2. Suite runs

Three runs of `hub_route_dialogue_battle.json` were made with the same case files. They are all listed because
the first two did not give a clean full result.

| Run | DAG_cold | DAG_warm | DLG_advance | BAT_resume |
| --- | --- | --- | --- | --- |
| 1 (`attempt1-suite`), first launch after the file swap | failed, 7/45 steps: title flow ran (`fs: save data opened` at 12.6 s), load reached `loading end` at 43.0 s, but no `nvn.census: loaded` line came before the wait timed out (53.4 s) | pass, 45/45 (117.7 s) | failed, 2/51 steps: `until timed out: fs: save data opened` (20.9 s) | failed, 2/18 steps: `until timed out: fs: save data opened` (20.9 s) |
| 2 (`suite`) | pass, 45/45 (120.1 s) | pass, 45/45 (120.3 s) | **host crash** at t=47.68 s; harness 51/51 (93.8 s), exit code 4 | pass, 18/18 (54.2 s) |
| 3 (`suite2`), final | pass, 45/45 (118.2 s) | pass, 45/45 (111.8 s) | pass, 51/51 (91.3 s) | pass, 18/18 (55.4 s) |

Every case in the suite summaries has `closed_by_window=True`; for the run 2 `DLG_advance` crash the harness
saw the window already gone and still reported `ok=True` (§2.3). Run 1 ran directly after the six engine files
were replaced. In `DLG_advance` and `BAT_resume` the title flow missed: no `fs: save data opened` line came
after the click, and the harness closed the window at 18.6 s (2 steps done). In `DAG_cold` the title flow ran
(`fs: save data opened` at 12.6 s), but the load was late (`nvn.census: load start 1` at 40.5 s,
`nvn.replay: loading end` at 43.0 s; in run 3 `loading end` is at 21.7 s and `nvn.census: loaded` at 42.5 s),
and the wait for `nvn.census: loaded` timed out before the harness closed the window at 50.9 s (7 steps done). A
single `DAG_cold` probe after run 1 passed 45/45, and runs 2 and 3 passed the title flow and reached
`nvn.census: loaded` in all cases. The cause of run 1's misses was not identified further (Z: is a slow drive
and the freshly written `fefw.exe` was cold).

### 2.1 Run 3 (`suite2`): phases

| Case | Steps | Duration | Marks (s) |
| --- | --- | ---: | --- |
| DAG_cold | 45/45 | 118.24 | loaded 43.907, route_start 49.013, route_end 89.855, menus_done 100.545, route2_end 112.188, close 116.26 |
| DAG_warm | 45/45 | 111.76 | loaded 38.921, route_start 42.999, route_end 83.716, menus_done 94.223, route2_end 105.812, close 109.891 |
| DLG_advance | 51/51 | 91.26 | loaded 42.333, dlg_start 45.448, dlg_end 84.694, close 88.603 |
| BAT_resume | 18/18 | 55.4 | loaded 40.849, battle_start 44.904, close 54.352 |

Each of the four run 3 logs has 0 `E` lines, 0 `HOST EXCEPTION` lines, and the shutdown lines (`the window was
closed`, `ending the process (pass)`, `Trinity ... stopped`).

### 2.2 Run 3 (`suite2`): measurements

| Metric | DAG_cold | DAG_warm | DLG_advance | BAT_resume |
| --- | --- | --- | --- | --- |
| Map load (`fs: save data opened` → `nvn.census: loaded`) | 24.21 s | 24.05 s | 24.01 s | 21.09 s |
| Load hitch frames / longest | 6 / 847.8 ms | 6 / 847.1 ms | 5 / 760.3 ms | 2 / 132.7 ms |
| Frames in play window | 4234 | 4150 | 2404 | 1211 |
| fps lines; at exactly 60.0; within 59.5–60.5 (min) | 73; 69; 73 (59.9) | 71; 51; 52 (50.9) | 46; 39; 41 (55.5) | 15; 15; 15 (60.0) |
| 10 s windows / below 59 fps | 7 / 0 | 7 / 2 | 4 / 1 | 2 / 0 |
| 1% low: median (min) | 51.2 (50.2) | 49.9 (12.0) | 51.3 (43.6) | 52.6 (51.5) |
| Worst frame in windows: median / max | 21.3 / 25.1 ms | 25.5 / 87.8 ms | 35.5 / 70.3 ms | 20.9 / 22.2 ms |
| Guest footprint | 4.44 → 4.44 GB (peak 4.94) | 4.57 → 4.58 GB (peak 4.90) | 4.49 GB (peak 5.08) | 4.39 GB (peak 4.60) |
| System RAM free | 15.6 → 15.6 GB | 15.5 GB | 15.8 GB | 17.0 GB |
| Video memory in use | 5.82 → 6.07 GB | 6.10 → 6.10 GB | 5.60 GB | 3.35 GB |
| Process working set | 8066.8 → 8108.2 MB | 8071.9 → 8259.5 MB | 7667.3 → 7684.7 MB | 5573.3 → 5574.5 MB |
| Private bytes | 10,486 → 10,766 MB (max 10,894) | 10,446 → 10,938 MB (max 10,997) | 10,329 → 10,593 MB | 7930 → 7933 MB |
| Handles / threads | 1291 → 1286 / 87 → 84 | 1293 → 1298 / 87 → 85 | 1291 → 1286 / 87 → 84 | 1280 → 1280 / 88 → 88 |
| Audio queue avg; underruns; dropped | 41.8–42.2 ms; 0; 0 | 41.9–42.1 ms; 0; 0 | 41.9–42.0 ms; 0; 0 | 41.7–41.9 ms; 0; 0 |
| Audio written | 47,994–48,013 frames/s | 47,954–48,035 frames/s | 47,975–48,021 frames/s | 47,989–48,006 frames/s |
| CPU: process % of one core mean (max); machine busy mean (max) | 169% (193%); 22.9% (25%) | 191.7% (252%); 23.6% (29%) | 158.5% (207%); 21.2% (24%) | 119% (121%); 19% (21%) |
| GPU present pass mean / max; 3D engine utilization mean / max / p95 | 0.029 / 0.039 ms; 28.2% / 32.8% / 32.3% | 0.029 / 0.036 ms; 28.1% / 35.2% / 33.6% | 0.032 / 0.038 ms; 20.2% / 30.1% / 29.7% | 0.036 / 0.046 ms; 39.7% / 40.9% / 40.9% |
| Map census: guest pools; images | 1 load; 1495 MiB; 7157 MiB | 1 load; 1495 MiB; 7157 MiB | 1 load; 1335 MiB; 6842 MiB | 1 load; 627 MiB; 4524 MiB |
| Error lines | 0 | 0 | 0 | 0 |

**`DAG_warm` spikes in run 3.** Run 3 `DAG_warm` has 17 hitch lines in the play window. The first (frame
2480 at t=48.8 s, 83.0 ms) is a pool-mirror copy frame (`pool_mirror_copied_kb +2500`, replay 71.5 ms, render
thread idle 0.0 ms, game gap between presents 21.3 ms). The other 16 are texture-upload frames of 79.4–87.8 ms
between t=49.8 s and t=79.0 s (0.5–2.0 MB each: `rt_prep_kb` / `rt_untile_kb` / `texture_upload_kb` +512 to
+2048 KB, 1–4 uploads; the analyzer's spike list shows the top 12). In frame 3284 (t=62.3 s, 86.1 ms) the render
thread was idle 69.0 ms, the game thread spent 82.6 ms on the CPU with 257 page faults. This gives 2 windows
below 59 fps, a 1% low minimum of 12.0 and a working set of 8071.9 → 8259.5 MB (private 10,446 → 10,938 MB).
Run 2 `DAG_warm` had none of this: 74 fps lines (72 at exactly 60.0, min 60.0), 0 windows below 59, no hitch
line, 1% low 51.0 (min 49.3), worst frame 26.7 ms, working set 7995.7 → 8043.1 MB, private 10,454 → 10,740 MB.
The same texture-upload frame pattern appears in run 2 `DLG_advance` at t=46.6 s (83.2 ms, `rt_prep_kb +1536`)
and in the soak below. Why it appears in some runs and not others is not identified.

**Other cases.** `DAG_cold` in run 3 matches run 2 and the beta.2 pass (load 24.21 s, 0 windows below 59 fps,
1% low 51.2, audio continuous). `DLG_advance` in run 3 has 5 spike frames (worst 70.3 ms) and 1 window below
59 fps, the dialogue-end pattern recorded in the first and second passes; it reached the Foresight "Main
Battle" panel (screenshot below) and closed cleanly. `BAT_resume` resumed the battle and opened and closed the
F1 overlay with no hitch line.

### 2.3 The `DLG_advance` host crash in run 2

In run 2, `DLG_advance` loaded at 43.45 s, started the dialogue key presses at 46.50 s, and crashed on the
main thread at 47.68 s (process exit code 4, recorded in `DLG_advance.json`). The end of the log:

```
[ 47.681716 E t21256 main] crash: HOST EXCEPTION 0xC0000005 at host address 0x7ff79c8f3c86 on thread main (tid 21256)
[ 47.681740 E t21256 main] crash:   in fefw.exe+0x8973c86
[ 47.681754 E t21256 main] crash:   reading address 0xffffffffffffffff
[ 47.681773 E t21256 main] crash: last guest function entered: f_750084c7a0
[ 47.681944 E t21256 main] crash: guest call stack (innermost first): f_750084c7a0 f_7101940d60 f_710161aa60 f_71019e00c4 f_710171ce30 f_710171d040 f_7101710720 f_71006585c0 f_710066bd40 f_710180ad60 f_7100657620 f_7101940d60
```

* The faulting RVA on the built `fefw.exe` (`llvm-objdump -d --start-address=0x148973c70
  --stop-address=0x148973ca0`, image base `0x140000000`) is `mov rdx, qword ptr [rax]`; the instruction
  before loads `rax` from `[rsi]`, and the read of `[rax]` is at `0xffffffffffffffff`, so `rax` was -1. The
  release exe has no symbols or PDB, so the function at `fefw.exe+0x8973c86` is not named.
* The analyzer reads 144 `E` lines and no shutdown lines for this run (the log ends at the crash dump). The
  harness still reported `ok=True`, `closed=True`, 51/51 steps because the remaining key presses and `WM_CLOSE`
  found the process already gone; the log, not the harness result, shows the crash.
* Frequency: 1 crash in 3 launches of `DLG_advance` on this build (run 2 crashed; the `DAG_cold` probe did not
  run it; a separate `DLG_advance` re-run passed 51/51 in 95.0 s, and run 3 passed 51/51). No earlier beta.2
  `DLG_advance` launch crashed (first pass, second-pass profiled run). The cause is not identified. 31d2aaec is
  23 commits after the beta.2 runtime (`34f9c701`); `engine/fefw-recomp/runtime` differs by 30 files
  (+4819/−114), and the commit adds 6 mouse-related hook sites; nothing links the crash to either. The crash
  log is kept as [gameplay-31d2aaec-DLG_advance-run2-crash.log.gz](gameplay-31d2aaec-DLG_advance-run2-crash.log.gz).

## 3. Soak (`SOAK_long`, 15 cycles in the hub)

`tools/qa/cases/soak_15cycles.json` (`S01`, 15 cycles of about 35 s): `ok=True`, 153/153 steps, closed by the
window, 597.34 s in all; marks loaded 45.776 s, soak_start 49.774 s, soak_end 591.06 s, close 594.346 s; 8
screenshots (cycles 5, 10, 15; F1 at 4, 8, 12; start and end). Log: 0 `E` lines, clean shutdown.

* **Load:** 24.4 s; 6 load hitch frames, longest 805.6 ms at t=21.5 s (the same modded-load stall as in the
  earlier passes).
* **Play window** (`nvn.census: loaded` at 42.6 s to close): 32,442 frames; 546 fps lines (471 at exactly
  60.0, 499 within 59.5–60.5, 18 below 59, min 14.2); 54 ten-second windows, 6 below 59 fps; 1% low median
  50.6 (min 22.4); worst frame 892.9 ms; 17 hitch lines over 50 ms.
* **Audio:** 56 sink lines, queue 41.6–42.1 ms, 0 underruns, 0 dropped, 47,959–48,062 frames/s written, no gap
  over 15 s.
* **Memory:** guest footprint 4.38 → 4.52 GB (max 4.52, peak 4.95); video memory 5.82 → 6.07 GB; guest pools
  1495 MiB and images 7157 MiB after the one map load; system RAM free 15.0 → 15.5 GB (min 10.9). Working set
  7940 → 8062 MB (max 8087); private bytes 10,442 → 10,840 MB (max 10,843); handles 1281 → 1270; threads
  87 → 80.
* **CPU / GPU:** process mean 189%, max 241% of one core; machine busy mean 30%, max 74% of 16 processors.
  GPU present pass 0.032 ms mean (max 0.053); 3D engine utilization mean 31.6%, max 39.6%, p95 37.1%.

**Frame spikes (17 frames over 50 ms in the play window):**

* 1 frame: 67.8 ms at t=46.6 s, early in the play window (4 s after `nvn.census: loaded`).
* 7 frames between t=150.5 and 283.2 s: 420.1 ms (t=150.5), 132.2 (151.5), 821.3 (152.5), 537.6 (174.4),
  61.8 (175.4), 119.8 (281.7), 892.9 (283.2). The 821.3 ms and 892.9 ms frames changed no tracked counter;
  the render thread was idle 804 ms and 877 ms of them and the game thread's gap between presents was 829 ms
  and 908 ms. The 537.6 ms frame is present back pressure (525.5 ms in `end/queue present`); the 132.2 and
  119.8 ms frames are `acquire` waits (114 and 102 ms). The 10-second budget lines at t=151.3, 161.3 and
  171.3 s show the machine 53%, 74% and 64% busy across 16 processors while the game used 187–241% of one
  core, so other processes were using about 7–9 cores in that period.
* 9 frames of 80.5–90.4 ms between t=381.3 and 487.5 s: texture upload frames (`rt_prep_kb` / `rt_untile_kb` /
  `texture_upload_kb` +512 to +1536 KB, 1–3 uploads per frame, render thread idle 64.6–71.7 ms), the same
  pattern as the run 3 `DAG_warm` texture-upload frames.

The soak is therefore **not** a clean 60 fps soak in this session. The earlier beta.2 soak (second pass) had
520 fps lines (517 at 60.0, the others 59.9–60.1), 0 windows below 59 fps, 0 hitch lines, 1% low median 50.9
(min 46.8) and worst frame 29.9 ms, with the machine 20.4% busy on average (max 28%). In this session the
desktop was in use: the cycle 5, 10 and 15 screenshots show other application windows in front of the game
(not kept here), and only the cycle 8 F1 screenshot is included. Frame rate and spikes of this soak are not
directly comparable with the beta.2 soak because of that load; audio, guest footprint, video memory and
shutdown are. Private bytes did not settle here either: 10,442 → 10,840 MB (+398 MB; beta.2 soak 10,440 →
10,725 MB), while working set, footprint and video memory did not rise with it.

## 4. Screenshots

All from run 3 (`suite2`) and the soak; 1280x720, 60 fps window.

![Dagsion hub at the Perch](gameplay-31d2aaec-hub.png)

*`DAG_cold` loaded: Dagsion hub at the Perch (Ch.4 "Unlikely Allegiances", 1449 3/1 Thu 17:59), Chapter tasks
panel, Menu / Dash / C Map prompts.*

![Base Map](gameplay-31d2aaec-base-map.png)

*`DAG_warm` Base Map: Dagsion, Arena Plaza areas and facilities, minimap and world-map prompts.*

![Tobias dialogue](gameplay-31d2aaec-dialogue.png)

*`DLG_advance` press 0: Tobias's portrait and text ("Guess we all oughta be workin' on passing our certification
exams before the match."), Text Log / Hide UI / Auto-Advance prompts.*

![Foresight panel](gameplay-31d2aaec-foresight.png)

*`DLG_advance` press 18: the dialogue has ended and the Foresight "Main Battle" panel replaced the scene
(Ideal Lv 6, Deployed You 5 Guests 4, Dagsion map), as in the first pass.*

![Battle resumed](gameplay-31d2aaec-battle.png)

*`BAT_resume` after load: Ch.4 battle map with the party and wolves, grid, movement range and unit info.*

![F1 overlay in the soak](soak-31d2aaec-f1-cycle8.png)

*`SOAK_long` cycle 8: F1 overlay (Overview: 60.0 fps, 1% low 59.5 / 0.1% low 59.3, CPU / GPU frame 4.48 /
4.24 ms, 1280x723 fifo, RX 7900 XT).*

## 5. What this shows, and limits

**Shows:**

* The engine files built from a clean export of `31d2aaec` run the full suite on Windows: hub routes with
  Base Map, Base Menu and Adventure Guide, dialogue advance to the Foresight panel, and battle resume with
  the F1 overlay. In run 3 all steps ran, every log has 0 error lines and a clean shutdown, and the
  screenshots show the expected game states.
* The 15-cycle soak ran to the end and closed cleanly (153/153 steps; same guest footprint, video memory and
  one-map-load census as before).
* Audio stayed continuous in every run (0 underruns, 0 dropped, 47,954–48,062 frames/s written against a
  48,000 rate). This measures the sink; it does not prove lip sync.

**Limits:**

* **Install mix:** the beta.2 package with the six engine files replaced; the launcher was not rebuilt from
  31d2aaec, and the runs used the beta.2 `data/` (dump, save library copies, both mods, shader cache from the
  beta.2 install). This is the engine of `31d2aaec` in the beta.2 package, not a rebuilt installer.
* **Intermittent crash:** `DLG_advance` crashed once on the host (`0xC0000005`, `fefw.exe+0x8973c86`,
  `rax` = -1) in 3 launches on this build; two re-runs passed. Not fixed, cause not identified.
* **Frame spikes:** run 3 `DAG_warm` had 17 frames over 50 ms (one 83.0 ms pool-mirror copy frame and 16
  texture-upload frames of 79–88 ms) and 2 windows below 59 fps; run 2 `DAG_warm` had none. The soak had 17
  frames over 50 ms (largest 892.9 ms) while the machine was busy up to 74% with other desktop programs.
  Neither is fixed; the frame-rate numbers of the soak are not comparable with the clean beta.2 soak.
* **Run 1 and harness flags:** run 1, right after the file swap, missed in 3 of 4 cases: two timed out at the
  title (`fs: save data opened`) and `DAG_cold` timed out at `nvn.census: loaded` after a late load; runs 2
  and 3 passed. The harness has no positive in-play check and reported `ok=True` for the crashed run 2
  `DLG_advance`; the logs and screenshots are the evidence, not the harness flags alone.
* **Mods on:** both QA mods were loaded (`Chore-less/Customizer.dll` 74 hooks, `TrinityCore/Trinity.dll`), so
  the 760–848 ms load hitch and the modded-state numbers belong to the modded setup; the game was not run
  unmodded.
* **Not done:** no 1 h or 2 h session with scene transitions (issue #37 stays open; this soak is 9.5 minutes in
  one hub), no in-game save → relaunch → reload, no Save Editor copy, no physical controller, no resolution
  or upscaler change, one configuration only (1280x720 windowed, 60 fps).

## 6. Artifacts and reproduce

Beside this page: the full engine logs of run 3 ([DAG_cold](gameplay-31d2aaec-DAG_cold.log.gz),
[DAG_warm](gameplay-31d2aaec-DAG_warm.log.gz), [DLG_advance](gameplay-31d2aaec-DLG_advance.log.gz),
[BAT_resume](gameplay-31d2aaec-BAT_resume.log.gz)), the run 2 crash log
([DLG_advance](gameplay-31d2aaec-DLG_advance-run2-crash.log.gz)), the soak log
([SOAK_long](soak-31d2aaec-SOAK_long.log.gz)), and the screenshots above.

The commands are the ones in [QA_REGRESSION_SUITE.md](../../QA_REGRESSION_SUITE.md):

```
# 1. Build (outside the repository)
git archive 31d2aaec | tar -x -C <src>
#    runtime: build_fefw.ps1 -Config Release -BuildDir <out>/rtdll -Target fefw_rt -CMakeArgs '-DFEFW_RT_DLL=ON'
#    player:  fefw_build.py --emblemweave --exefs <install>/.../game/dump/exefs --sites <merged>/main.sites \
#             --plain <merged>/main.plain --out <out>/fefw.exe --zig <install>/.../tools/bin/zig.exe --cpu v3
# 2. Copy fefw.exe, fefw_rt.dll, fefw.sites into the install (back up the beta.2 files first)
# 3. Run and analyze
python tools/qa/gameplay_suite.py --cases tools/qa/cases/hub_route_dialogue_battle.json --out <runs>/suite2
python tools/qa/gameplay_suite.py --cases tools/qa/cases/soak_15cycles.json --out <runs>/soak
python tools/qa/analyze_gameplay_log.py <runs>/suite2/<id>.log --meta <runs>/suite2/<id>.json \
       --gpu <runs>/suite2/<id>_gpu.csv --procs <runs>/suite2/<id>_procs.csv --json <runs>/suite2/<id>_analysis.json
```
