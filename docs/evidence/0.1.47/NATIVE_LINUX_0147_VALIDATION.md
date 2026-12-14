# EmblemWeave 0.1.47 — native Linux build and run, 2026-12-14

**Source:** `a12af4de` (`fix(trinity): make the asset-selection test pass on a Windows host`), the commit the launcher
and the engine below were built from.
**Status:** build **PASS**, launch and rendering **PASS**. Interactive gameplay was **not repeated in this pass**,
because this machine has no input-injection tool; gameplay was already observed on native Linux on 2026-12-12 and on
Windows on 2026-12-09/10, and both records are named in §3.3. Mods on native Linux are **BLOCKED by a documented
limitation**. Nothing here is a release: no tag, no GitHub release and no published binary was made.

This page records what was actually executed on this machine on 2026-12-14. It replaces the 2026-12-10 note's
unqualified "launches at 60 fps" line, which this run does not reproduce (see *Performance*). It does not replace the
earlier gameplay records, and it does not withdraw them.

## Machine

| | |
| --- | --- |
| OS | Arch Linux, kernel `7.3.8-arch1-1`, x86-64 |
| CPU | 16 threads |
| GPU | AMD Radeon RX 7900 XT (RADV NAVI31), Mesa 26.3.1 |
| Compilers | clang 23.1.7, cmake 4.5.1, ninja 1.13.2, Python 3.14.10 |
| Rust | rustc / cargo 1.100.1 |
| Game data | `/mnt/Samsung870/FEFW/FEFW ROM/131072` (ExeFS + RomFS), update 131072 |

No Windows, no Wine, no Proton and no MSVC was used for anything on this page.

## 1. Launcher

```
CARGO_TARGET_DIR=/home/xiondigital/ew-0147/launcher-target cargo build -p emblemweave --release --locked
```

* exit 0, `Finished release profile [optimized] target(s) in 1m 35s`
* `EmblemWeave` = 39,339,720 bytes, `--build-commit` = `a12af4def11cf83203bdde39bbb7e0ea5edc1673`
* `cargo test -p emblemweave` on the same revision: **1074 passed, 0 failed, 34 ignored** (Linux host; the same suite
  runs on `windows-latest` in CI, see §6)

## 2. Native engine build

A clean build directory was used; nothing was reused from an earlier tree except the lift cache, which is the
project's own input, not a build product.

```
cd engine/fefw-recomp
NX_BUILD=/home/xiondigital/ew-0147/build-fefw-0147 NX_JOBS=16 bash recomp/scripts/build_game.sh fefw
```

* exit 0 after 669 ninja steps; the script reprinted its disclaimer:
  *"It reads the ExeFS and RomFS of your own dump at run time; nothing from the dump is copied into the build."*
* output `/home/xiondigital/ew-0147/build-fefw-0147/game/fefw`, 194,400,816 bytes:
  `ELF 64-bit LSB pie executable, x86-64, dynamically linked, interpreter /lib64/ld-linux-x86-64.so.2, BuildID[sha1]=cfdaf45e1191a816014281c008b9e8ee4def6005, for GNU/Linux 4.4.0, not stripped`
* the build compiles the lifter, the CMake project and the runtime with clang against the host libc; it needs no
  Windows executable, no Wine and no compatibility layer.

### Path independence

* the build ran with `NX_BUILD` pointing outside the checkout, so no intermediate file lives in the repository;
* the run below used a portable install whose `engine/fefw-recomp` is a symlink to the checkout, and whose game data
  is the dump path above, written into `data/play/fefw.ini` by the launcher;
* the packaged archive (§5) carries no absolute path from this machine; the launcher writes `fefw.ini` itself.

## 3. Launch and run

Two runs, both against the same `fefw` built in §2.

### 3.1 Launcher `--play` probe

```
~/ew-verify/portable/EmblemWeave --play --game "/mnt/Samsung870/FEFW/FEFW ROM/131072" \
    --play-wait 180 --play-report /tmp/play-report-0147.txt
```

Report (`/tmp/play-report-0147.txt`, reproduced verbatim):

```
pid=1146153
alive=yes
frames_logged=1
fps=4.5
waited_seconds=7
attach=ok
guest_regions=19
guest_mib=10599
read=yes
host_import=available
host_import_note=AMD Radeon RX 7900 XT (RADV NAVI31) takes the game's memory directly, so memory pools stay zero-copy
cheat_write=yes
cheat_unit=0x7806e3a1ec
cheat_before=42
cheat_written=999
cheat_after=999
cheat_restored=42
cheat_note=
log=/home/xiondigital/ew-verify/portable/data/play/fefw.log
result=pass
```

The `fps=4.5` figure is the first second of presentation, during shader and texture warm-up; §3.2 measures the steady
state. The probe also wrote and restored a guest value (42 → 999 → 42) in the running game, which is the launcher's
cheat write path working against a live process — not a claim that a cheat row changes a unit (issue #151 stays open).

First attempt without `--game` is worth recording because it is a real user path:

```
--play: Choose your extracted game folder on Game Setup first: the run configuration needs ExeFS and RomFS.
```

The launcher refuses to start the engine without a dump and says why. That is the expected behavior, not a defect.

The launcher leaves the game process running when the probe ends (`alive=yes` and the pid was still present
afterwards). The next direct run then waited at boot behind it; it was stopped by hand.

### 3.2 Direct engine run, 120 s of samples

The launcher's own environment for a native engine was reproduced exactly (`NXRT_LAUNCHER_DIR`,
`NXRT_DIAG_WATCHDOG_SECONDS=30`, `NXRT_GFX_LOG_FPS=1`, ReShade layer disabled), cwd `data/play`:

```
NXRT_LAUNCHER_DIR=$HOME/ew-verify/portable NXRT_DIAG_WATCHDOG_SECONDS=30 NXRT_GFX_LOG_FPS=1 \
DISABLE_VK_LAYER_reshade_1=1 DISABLE_VK_LAYER_reshade=1 \
  setsid .../data/build/native-fefw/game/fefw --ini .../data/play/fefw.ini
```

Observed in `data/play/fefw.log`:

| | |
| --- | --- |
| Loader | `rtld`, `main`, `sdk`, `subsdk0..2` registered as lifted modules; every module reports "N of N functions" |
| First present | `gfx: first frame presented: 1280x720, format 44, present mode fifo, frame 1` at t=3.46 s |
| Startup ready | `nvn.replay: startup ready: first frame with 64+ draws (present 48, 202 draws)` at t=5.97 s |
| Video | `play: presentation: fifo, vsync on, 4 image(s), 3 frames in flight, pacing to 60.0 fps, display 180 Hz` |
| Audio | `audren: audio renderer manager up (host sink, 2 channels)`, `OpenAudioRenderer: rate 48000, samples 240, mixbuffers 30, voices 64, sinks 1, effects 14, revision REV16` |
| GPU | `gfx: using GPU 0: AMD Radeon RX 7900 XT (RADV NAVI31) (default rule)` |
| Textures | 3077 registered (astc 60 / 69 MiB, compressed 1820 / 227 MiB, plain 1086 / 269 MiB) |
| Errors | none (`grep " E \["` finds no line) |

Warnings, complete list of distinct kinds:

* `sched: process_set_priority_class failed` (one line, at start)
* `AudioRenderer: slow DSP frame: 29.2 ms` (one line, at start; no repeat over 120 s)
* `movie: built without dav1d (NXRT_HAVE_DAV1D): movies are skipped` — this build has no dav1d, so the game's movie
  playback is skipped by design of this build configuration, not by a failure at run time
* `nvn.gpu: not implemented, skipped: statistics counters …` (one line)
* `mods: birb/BirdTimeHelper.dll: Windows code-mod DLLs cannot be loaded by the native Linux runtime yet` and
  `mods: birb: 5 of its hook sites (exefs/*.sites) are not in this build` — see §4
* `fefw.twprobe: the typewriter probe uses Windows memory watchpoints; disabled in native Linux builds`

### 3.3 Gameplay observed before this pass, not repeated here

The 2026-12-14 run above is an automated startup, package and CI check. Interactive gameplay was tested earlier, on
the project's own hardware, and this pass did not repeat that work. These are the records:

* **Native Linux, 2026-12-12.** The native engine ran a play session past the boot screen into the opening
  cutscenes, the character creator and the tutorial battle, on this same class of machine (Arch Linux, Radeon
  RX 7900 XT, RADV NAVI31). The evidence log
  [LINUX_PORT_STATUS.md](../../LINUX_PORT_STATUS.md#2026-12-12--arch-linux-desktop-native-build-first-real-frames-and-the-host-import-limit)
  records the result: 60 fps held, the picture correct in all three scenes with no missing or wrong textures and no
  black frames, audio at 48 kHz with 0 dropped voices, and saves written to and read back from
  `save/account/.../000/Global` and `000/Auto`. The same entry lists that day's limits — no mods, no controller, no
  Proton, no scene-for-scene comparison with Windows. No screenshot or recording of that session is stored in this
  repository, so the record is the written log from the run.
* **Windows, 2026-12-09 and 2026-12-10.** The Windows build was played on the project's Windows machine: battle maps
  loaded, the F1 Cheats tab listed the party by name, and the two unit-cheat fixes were re-checked in a live battle.
  Screenshots are in this repository: `cheats-set-level-10.png`, `cheats-infinite-hp-on.png` and
  `cheats-infinite-hp-off.png` beside this page, plus `../cheats/01-cheats-tab-named-party.png` and
  `../cheats/02-infinite-hp-999.png`. The written record is [RELEASE_VERIFICATION.md](RELEASE_VERIFICATION.md) and
  [CHEATS_AND_SAVE_EDITOR_VERIFICATION.md](../CHEATS_AND_SAVE_EDITOR_VERIFICATION.md). A live Windows run logged
  `hitch: 596 frames in 10.0 s: mean 59.5 fps, 1% low 39.5 fps, worst 65.7 ms` in a battle scene.

What separates these records from the numbers above: they were made by hand on earlier revisions (the Linux session
on the 2026-12-12 tree, the Windows sessions on the engine from `fb3b9a53` and the build deployed on 2026-12-10),
not on this candidate revision. They show the game can be played on both platforms. They are not a measurement of
the candidate, and the candidate was not played: the packages in §5 were built after those sessions and were only
started.

## 4. What was not run

* **Interactive gameplay in this pass.** This machine has no `ydotool`, `wtype` or `xdotool`, so no key or menu input
  could be injected and nothing could be driven from the title screen: no chapter load, no world or level load, no
  character movement, no camera use, no save or load, no return to the title, no clean in-game quit. The run was
  stopped with `SIGKILL` after 120 s (`SIGTERM` deliberately no longer ends the game, see the quit-signal change in
  `runtime/src/gfx/platform.cpp`), so *a clean exit was not observed*. The earlier gameplay sessions in §3.3 did
  load, save and quit; this pass simply did not repeat them.
* **Mods on native Linux.** A Windows code-mod DLL cannot load into the native runtime at all
  (`runtime/src/services/mods_dll.cpp:669`). The only installed mod here, `birb`, is such a DLL. Twelve of the
  fourteen mods in `MOD_COMPATIBILITY.md` are code mods, so **none of them can be verified on a native Linux build
  today**; RomFS-only mods and `.ips` patches are unaffected by that limit but were not installed either. The 14-mod
  evidence in that document remains a launcher-level result from 2026-12-06.
* **Windows gameplay in this pass.** No Windows host. Windows gameplay itself was observed on 2026-12-09/10 (§3.3);
  for the candidate revision the Windows evidence is CI only (§6).
* **Controller, Steam Deck, Game Mode, HDR, ultrawide.** Not run.

## 5. Package for Linux

```
python3 tools/package_linux.py --native --version 0.1.47 \
  --launcher /home/xiondigital/ew-0147/launcher-target/release/EmblemWeave \
  --engine engine/fefw-recomp \
  --lifter-wheels /home/xiondigital/ew-0147/wheels \
  --commit <HEAD> --out-dir /home/xiondigital/ew-0147/pkg-0147 \
  --sums /home/xiondigital/ew-0147/pkg-0147/SHA256SUMS \
  --manifest /home/xiondigital/ew-0147/pkg-0147/release-manifest-linux.json
```

* `EmblemWeave-v0.1.47-linux-x64.tar.gz`, 1865 files in 240 folders, launcher stamped from the same commit the
  archive names; `tools/verify_archive.py` accepted it
* `--lifter-wheels` carried capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1 and zstandard 0.26.0 for CPython 3.14, which
  is this machine's Python. On a machine with another minor version pip skips those files and asks the package index,
  so the offline first build is only offline on 3.14
* extraction into an empty folder, `sha256sum -c SHA256SUMS` and the launcher's `--build-commit` were checked (§ final
  report). `--version` is not a launcher flag: the binary opens its window instead, which is why that command was
  stopped by hand

## 6. CI at the same revision

`gh api .../commits/<sha>/check-runs`, revision `a12af4de`:

| Check | Result |
| --- | --- |
| rustfmt | success |
| clippy suspicious and perf | success |
| cargo test -p emblemweave (windows-latest) | success |
| Native launcher build and tests | success |
| Native game executable (stub lifted modules) | success |
| Native recompiler and guest ABI | success |
| Native runtime link check and tests | success |
| POSIX platform self-test | success |
| Linux archive checks | success |

Two checks were red on the revision this pass inherited and are green now: `rustfmt` (drift in 13 files, commit
`3a8ef623`) and `deps::tests::the_first_build_row_does_not_block`, which panicked only on Windows because the
`python-reqs` row exists only in the Linux list (commit `5576c455`). A third Windows-only failure in a test committed
by this pass (`trinity_update::tests::selects_the_runtime_asset_for_this_system` asserted the Linux suffix and digest
on every host) was fixed in `a12af4de`.

## 7. Performance measurements

Sampled every 5 s for 120 s while the title scene ran, from `/sys/class/drm/card*/device/gpu_busy_percent` and
`ps -o %cpu=,rss=`:

| Metric | Value |
| --- | --- |
| FPS samples | 120 one-second samples: **mean 19.8, min 17.5, max 19.8** |
| First frame → steady state | 3.46 s to first present, 5.97 s to "startup ready" |
| GPU busy | 11–13 % |
| Process CPU | 148 % at t=5 s, settling to 49 % at t=120 s |
| Resident memory | 2.91 GB at t=5 s, 3.07 GB from t=10 s, flat for the rest of the run |

Reading: the scene is capped and light — GPU use at 11 % with CPU near half a core means neither is saturated, so the
19.8 fps plateau is frame pacing or a wait in the frame loop, not a graphics bottleneck. The ini asks for
`[perf] target_fps = 60` with vsync on a 180 Hz display, and the run did not reach it. **This is a title-scene
measurement on this machine only.** No gameplay FPS was measured, no frame-time histogram was produced (the engine
logs one FPS line per second and no per-frame trace in this configuration), and no comparison between configurations
was run, so nothing here supports or refutes a performance claim for 0.1.47.
