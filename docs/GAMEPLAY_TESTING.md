# Gameplay verification

This is the repeatable regression checklist for the integrated WeaveCore engine. It is a test plan, not a compatibility
claim: a successful compile, a boot to the title screen, or a short menu session is not a stable game. Selected interactive
gameplay has been verified on Windows (2026-12-09/10) and native Linux desktop (2026-12-12/14); this does not mean every
scenario below has passed on both platforms. A 2026-12-26 WSL2 run of the 0.1.48 development tree on the software
Vulkan device `llvmpipe` reached the title menu, the save card and the start of the save load, but not gameplay; see
[the WSL runtime evidence record](evidence/0.1.48/NATIVE_LINUX_WSL_RUNTIME_EVIDENCE.md).

**Tested game build: 1.1.0 only.** A run on 1.1.1 is recorded as unverified even
when it launches. A decrypted tree labeled 1.1.1 that was checked carries the
same seven ExeFS modules as the 1.1.0 manifest (`main` `616e7d90…`), so a 1.1.1
dump with those hashes runs the supported code and is still tested here as its
own build. The engine's own build and module checks are in
[STATUS.md](STATUS.md); this page covers what a person does with the game.

## Starting and checking from a command line

The Play button needs a click. A session that cannot be driven by input injection (a
Wayland session with no `ydotool` or `wtype`, a remote shell, a scripted check) can start
the game and read the first result from the launcher itself instead:

```
EmblemWeave --play
EmblemWeave --play --game "<game-dump>" --play-wait 240 --play-report /tmp/play.log
EmblemWeave --play --play-cheat-wait 300 --play-report /tmp/play.log
```

`--game PATH` starts that dump, the way Game Setup takes it: a folder, a `.nup` dump or a
package. It works when nothing was chosen in the launcher, and it replaces a saved choice
for this run only. Without it the saved game is used. A path that is not there, or that
holds no ExeFS and RomFS, is refused with the reason.

`--play` makes the same call the Play button makes (`engine::play`), so every pre-flight
runs: the graphics settings, the ini files, the save preflight, the patch state. The
launcher stays the game's parent, which the kernel's ptrace scope requires for cheat
memory to be readable. The command then waits for the engine's own once-a-second
`gfx: fps N` line and opens the game's memory, and prints `key=value` lines:

| Line | Meaning |
| --- | --- |
| `pid`, `alive` | The game process, and whether it was still there at the end |
| `frames_logged`, `fps` | How many frame-rate lines this launch wrote, and the newest rate |
| `attach` | `ok`, or the reason the memory could not be opened |
| `guest_regions`, `guest_mib`, `read` | The guest memory the cheat backend sees, and whether a page read back |
| `host_import` | `available` when the driver took a host pointer, `refused` when it did not (every pool is then copied), `extension-missing`, or `unknown` before the engine's line |
| `host_import_note` | What that answer means for the run, in one sentence |
| `cheat_write` | `yes` when a cheat write was made and put back, otherwise `no` |
| `cheat_unit`, `cheat_before`, `cheat_written`, `cheat_after`, `cheat_restored` | The unit record, its HP before the write, the value written, the value read back, and the HP after the old value was written again |
| `cheat_note` | Why no cheat write was made, when one was not |
| `problem` | One line per check that did not hold |
| `result` | `pass` when a frame was presented, the memory is readable, and the cheat write held |

`--play-wait` sets the seconds to wait for a frame (default 180). `--play-cheat-wait`
sets the seconds to wait for the unit record the cheat write needs (default 120). The engine
publishes the party in `cheats/units.txt` when the game reaches its field or a battle, and the
launcher asks the engine for a walk of the heap when nothing arrives; a run that finds no unit
either way reports `cheat_write=no` with the reason instead of a value.

The cheat write is one unit's HP: it is set to the highest value the field holds, read
back, and put back before the report, so the run proves the write path and the game keeps
its own value. No other value is written and no code is switched on. The report is written
to the launcher's `logs` folder as `play-<stamp>.log` unless `--play-report` names a file.
Exit codes: 0 every check held, 1 a check failed, 2 the game could not be started (the
reason is printed). The game keeps running after the report, so a person can then look at
it.

## Before a run

- Use a retail 1.1.0 dump and the engine built from this tree; record the
  launcher version, engine commit and `main` module hash.
- Record the GPU, driver version, Windows build, installed RAM, pagefile size
  and whether the GPU shares system memory.
- Start from a fresh `weavecore.log`; keep `weavecore_freeze.txt` and the launcher's
  exported diagnostics beside each result.
- Note the shader cache state (cold, warm) and the Graphics profile (default or
  Low Memory). Do not change either during a scenario.
- Use the same save for before/after comparisons where possible. Back it up;
  the test must not be the only copy.

## Scenarios

Run them in order on one session when practical, then repeat the long session
separately.

1. **Launch and title screen.** Start from the launcher, reach the title, leave
   it idle for two minutes. Check input, audio device and the first frame time.
2. **Opening movie and cutscenes.** Watch the opening movie through to gameplay.
   Record decoder messages, frame-time p99 during video, and whether audio and
   video stay in sync.
3. **Save load and save.** Load an existing save, save to a new slot, return to
   the title and load the new slot. Verify the save is unchanged outside the
   game and that the second load succeeds.
4. **Hub and town exploration.** Walk through the busiest hub area, open menus,
   and move the camera for five minutes.
5. **Battle transition.** Enter and leave a battle from the map at least three
   times, including one transition after a long dialogue.
6. **Large battle.** Play a battle with many characters and effects through at
   least three turns. Record p50/p95/p99 frame time, not only average FPS.
7. **Audio-heavy dialogue.** Play a voiced scene with music and effects, then
   skip and replay part of it. Listen for dropped or repeated voice lines and
   check the log for decoder or voice-allocation errors.
8. **Extended scene transitions.** After 30 minutes, change maps and open the
   preparation and support screens. Watch process working set, private commit,
   guest heap and Vulkan budget around each transition.
9. **Shader compilation and texture streaming.** Start with a cold shader cache
   and enter a new area. Confirm compilation finishes, the hitch report names
   the work, and no pipeline or texture upload stays queued indefinitely.
10. **Repeated restarts.** Close and restart the game five times without
    rebuilding. Check that settings, saves, mods and the shader cache survive.
11. **Mod activation and deactivation.** Enable one RomFS mod, verify its file
    wins over the base and package copies, disable it, and verify the base file
    returns. Repeat with two mods in their documented order.
12. **Graphics and resolution changes.** Change resolution, render scale and
    upscaler, restart as the UI requires, and return to the previous settings.
    Confirm audio, controls, saves and mods were not touched.
13. **Controller and menu interaction.** Use a physical controller for menus,
    camera, confirm/cancel and rumble. Disconnect and reconnect it while the
    game is running.

## What to record

| Measurement | Where it comes from | Why |
| --- | --- | --- |
| Frame time p50 / p95 / p99 and longest hitch | engine hitch lines and GPU timestamps | Averages hide the stutters players feel |
| Working set, peak, private commit, pagefile | `memory` lines and `weavecore_freeze.txt` | Distinguishes a leak from a temporary spike |
| Guest heap and Vulkan budget/usage | `memory` and `nvn.census` lines | Shows whether the failure is guest, system or video memory |
| Audio voices, buffers, decoder activity | audio and movie lines | Separates a mixer defect from resource exhaustion |
| Pipeline queue depth and shader compiles | hitch lines and `nvn` lines | Identifies a compile storm |
| Device-loss / out-of-memory result | `vkQueueSubmit2`, `vkDeviceWaitIdle` and driver messages | A device loss is not a game crash and needs its own diagnosis |
| Time since last present, frame count | freeze report | Tells a stalled render thread from a dead process |

## Pass criteria

A scenario passes only when all of these hold:

- the process does not exit unexpectedly and no freeze report is written;
- no Vulkan device-loss or out-of-memory error appears in the log;
- p99 frame time and the longest hitch stay in the range recorded on the
  known-good Windows machine for that scene, and do not grow across repetitions;
- private commit and guest heap plateau instead of rising with each repetition;
- saves load, audio stays in sync, and the controller still works; and
- disabling a mod restores the underlying file.

## Long-session run

After the scenarios, leave the game in a hub or battle for at least 90 minutes,
then perform one scene transition every ten minutes. Save before the run and
again after it. Attach the complete log, the freeze report if one exists, the
diagnostics export and a note of the exact point where frame time or memory
changed. Do not describe a run as stable from a boot-only or 15-minute session.

## Not performed here

A real game dump and selected gameplay sessions have been used for Windows and native Linux validation. The full scenario
matrix above has not been completed end-to-end on every platform. Steam Deck gameplay is confirmed by a player report for
the 0.1.47 Linux release (issue #7, 18 December 2026); a separate 1.1.1 compatibility run remains outstanding. The
scenarios above are the procedure for repeatable testing; parser and unit tests do not replace them.
