# Cheats and Save Editor: verification record

**Date:** 2026-12-10
**Issues:** [#151](https://github.com/XiONDiGiTaL/EmblemWeave/issues/151), [#76](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76)
**Build under test:** local debug build of the launcher (`apps/emblemweave`) and a local release build of `fefw` from `engine/fefw-recomp`, run on the machine that holds the real save folder.

This page records only what was seen on this machine. Each claim has a status:

- **Proven**: a screenshot, a log line, or a file hash shows it.
- **Not proven**: the check did not run, or the result did not settle the question.

Nothing here is committed. The working tree holds uncommitted edits in
`apps/emblemweave/src/pages/cheats.rs` and
`engine/fefw-recomp/runtime/src/units.cpp`.

## Related GitHub Issues and Verification

This work answers two open reports. Each report gets its own list of what this pass proved and
what it did not.

### Issue #151: cheats, save editing and mods

<https://github.com/XiONDiGiTaL/EmblemWeave/issues/151>

**Functionality or defect.** The report says Find Units returns no units, another cheat does
not work, repeated save edits can make a slot unloadable, and installed mods do not work. The
reporter used extracted `romfs`/`exefs` folders and tested the cheats during a live battle.

**What this pass covers in that issue:**

| Part of #151 | Implementation | Evidence | Status |
| --- | --- | --- | --- |
| The Cheats tab lists the real party | `engine/fefw-recomp/runtime/src/units.cpp`, `apps/emblemweave/src/pages/cheats.rs` | [Named party list](cheats/01-cheats-tab-named-party.png), engine log line `units: heap scan: 3 of 3 record(s) are people the save names` | Proven in a running game |
| Infinite HP holds 999 | `units.cpp` hold path, shared `play/cheats/units.txt` | [999 on every row](cheats/02-infinite-hp-999.png) and the `units.txt` lines in Part 1.2 | Proven in a running game |
| Switching Infinite HP off gives the real HP back | `release_hold_locked` in `units.cpp` | `units.txt` keeps 999 with the switch at `0`; no `infinite HP off` log line | **Failed** in a running game |
| Set Level 10 sets level 10 | `apply()` in `units.cpp`, action row in `fefw_menu.cpp` | 56 `units: record …: level N` log lines for one click; level went 43 to 99 | **Failed** in a running game |
| A unit with Infinite HP on takes a hit | n/a | n/a | **Not proven**: no frame captured |
| The Save Editor writes a slot the game can load again | `apps/emblemweave/src/pages/saves.rs`, `savefile.rs` | `save-editor/01` to `save-editor/06`, the round trip in Part 2, the `.orig` hash `4e55a53f…` | Edit and read-back **proven**; the game loading the edited copy **not proven** |
| Mods install and show their menu | n/a | n/a | **Not tested in this pass.** The `g0-data` overlay fix is older work and this pass did not run a mod. |

**Only build- and unit-tested, not seen in the game:** the 56 save-editor tests and the 58
cheat tests pass, and the engine and launcher build. Passing tests do not show the two failed
cheats working, and they do not show the game loading an edited slot.

**Open on #151 after this pass:** the switch-off release, the Set Level action, a hit taken
with Infinite HP on, and the in-game load of an edited save. The issue cannot be closed on
this evidence.

### Issue #76: Find Units returns no units and stutters audio and video

<https://github.com/XiONDiGiTaL/EmblemWeave/issues/76>

**Functionality or defect.** Find Units reported no unit rows, and the scan made the game's
audio and video stutter. The earlier source work split the scan's deadline between its passes
so a slow heap pass no longer skips the later passes.

**What this pass covers in that issue:**

| Part of #76 | Implementation | Evidence | Status |
| --- | --- | --- | --- |
| Find Units finds the live party | `units.cpp` heap scan, `cheats.rs` fast path | [Named party list](cheats/01-cheats-tab-named-party.png), log line `3 of 3 record(s) are people the save names`, three rows with record addresses | Proven in a running game |
| The name table comes from every save slot, not `Auto` only | `start_meta_load` in `cheats.rs` | The same screenshot: the loaded chapter slot is named (Eshmel, Hong Hua, Troy) | Proven in a running game |
| The scan no longer stutters audio or video | n/a | n/a | **Not measured.** This pass took no frame-time or audio measurement during a scan. |

**Open on #76 after this pass:** the stutter claim needs a measurement, for example frame
times during a scan on a full map. The "finds no units" part is proven on this machine.

## Summary

| Check | Status |
| --- | --- |
| F1 Cheats tab lists the party by name | **Proven** |
| Infinite HP holds 999 on every listed unit | **Proven** |
| Turning the Infinite HP switch off gives the real HP back | **Failed** (HP stays 999) |
| Set Level 10 sets level 10 | **Failed** (the action re-fires and reaches level 99) |
| A hit taken by a unit with Infinite HP on | **Not proven** (no frame captured) |
| Save Editor edits a copy and reads the edit back | **Proven** |
| Save Editor keeps the untouched slot byte for byte | **Proven** |
| Save Editor restores the original byte for byte | **Proven** |
| The game loads the edited copy | **Not proven** |

## Part 1: F1 Cheats tab

### Setup

- The engine ran with the real save folder and the game reached a battle map.
- The F1 overlay reads `play/cheats/units.txt` and `play/cheats/units-meta.txt`.
- The name table now comes from every slot in the account folder, not from `Auto` only.

### 1.1 Named party list: Proven

Engine log line, from a scan of the live heap:

```text
units: heap scan: 3 of 3 record(s) are people the save names
```

![F1 Cheats tab with a named party](cheats/01-cheats-tab-named-party.png)

The tab shows three rows with names, each with its record address, level and HP:

| Unit | HP | Level |
| --- | --- | --- |
| Eshmel | 53 / 53 | 43 |
| Hong Hua | 48 / 48 | 42 |
| Troy | 57 / 57 | 45 |

Before the fix the same rows showed record addresses without names.

### 1.2 Infinite HP at 999: Proven

I clicked the per-row **Infinite HP** switch on all three rows. The switch field is the last
number on each line of `units.txt`; `1` means on.

```text
# EmblemWeave unit cheats. The launcher and the engine both read and write this file.
pid 6848
0x7806d601ec 999 53 43 4256 1 0
0x7806d60a9c 999 48 42 4115 1 0
0x7806d6134c 999 57 45 4431 1 0
```

![F1 Cheats tab with 999 HP on every row](cheats/02-infinite-hp-999.png)

The tab shows 999/53, 999/48 and 999/57 with all three switches checked. The save's own
maximum HP stays in its column, so the held 999 does not become the maximum.

### 1.3 Switch off: Failed

I clicked the same three switches again. The switch field went back to `0` on all three rows,
but the HP stayed 999:

```text
0x7806fde1ec 999 53 99 9800 0 0
0x7806fdea9c 999 48 42 4115 0 0
0x7806fdf34c 999 57 45 4431 0 0
```

The level 99 on the first line comes from the failed Set Level click in 1.4, not from this
step.

The engine log has no `infinite HP off` line after the click, so the release path
(`release_hold_locked`) never ran. The file the engine itself wrote is the same text the
engine last read, so `shared_pull` returns early and skips the release.

There is no screenshot for this state. The failing evidence is the `units.txt` content above
and the missing log line.

### 1.4 Set Level 10: Failed

I selected Theodora (later: Eshmel) and clicked the action row once. The engine log shows the
action applied about once per frame instead of once per click. On Eshmel this took the unit
from level 43 to level 99:

```text
units: record 0x7806d961ec: level 95, HP 999, EXP total set
units: record 0x7806d961ec: level 96, HP 999, EXP total set
units: record 0x7806d961ec: level 97, HP 999, EXP total set
units: record 0x7806d961ec: level 98, HP 999, EXP total set
units: record 0x7806d961ec: level 99, HP 999, EXP total set
```

`grep -c` found 56 such lines for one click. The class of the click did not match the label
either: the same single click landed on **Level +1**, not on **Set Level 10**.

There is no screenshot for this state, because the result is not the advertised behavior.

### 1.5 Hit taken: Not proven

The battle ends when the Citizen NPC falls, and that ended the map before a frame showed a
unit taking a hit while Infinite HP was on. No usable frame was captured. This check needs a
map where the player's units take a hit early, or a way to keep the NPC alive.

### 1.6 Related fix made during this pass

A held 999 was adopted as the unit's maximum HP in two paths of
`engine/fefw-recomp/runtime/src/units.cpp`: `insert()` and the "reused address" branch.
The table then showed 999/999, and **Restore HP** wrote 999. Both paths now skip 999, the
same rule `refresh_rows()` already used. The engine rebuilt with exit 0 and the log above
(`3 of 3 record(s) are people the save names`) comes from that binary.

## Part 2: Save Editor

### Setup

- The launcher's **Saves** page read the account folder
  `save/account/0100000000000000706d635257464546/000` (8 slots, 245 KB).
- I copied the whole folder to `work/save-verify/account-backup-20261210-080703/` and the slot
  `Chapter_Seo_1_4` to `work/save-verify/save-editor/Chapter_Seo_1_4.copy`.
- Copy hash before any edit: `4e55a53ffdf8605ebba2c5fe7ab3cb23b1894e8f60e68d4f09cdfb775c1b147d`.

![Saves page with the slot list](save-editor/01-slot-list.png)

### 2.1 Open a slot in the editor: Proven

![Save Editor on Chapter_Seo_1_4](save-editor/02-editor-opened.png)

The editor read the slot and showed gold, renown, Karma Shards, chapter 4, in-game date
3/1/1449, and the unit table (Theodora, Bonaventure, Tobias) with level, experience,
max HP, HP and the eight stat gains.

### 2.2 Change a value: Proven

![Editor with unsaved changes](save-editor/03-edited-unsaved.png)

I dragged Theodora's HP cell. The title changed to show **EDITING CHAPTER_SEO_1_4** and
**UNSAVED CHANGES**. The slot file was not touched at this point.

Input limits seen here: typing into a number field does not reach the launcher, so only a
mouse drag changes a value; a drag can land on a neighboring cell, so I checked each value
on screen before I saved.

### 2.3 Save: Proven

![After Save changes](save-editor/04-saved.png)

**Save changes** wrote the slot and showed:

> The file it replaced is kept beside it: `.orig` on the first edit of a slot, then a numbered `.bak` copy on every later one.

On disk:

```text
Chapter_Seo_1_4   25,885 bytes  08:13   (edited)
Chapter_Seo_1_4.orig 25,845 bytes  01:47
```

The editor's `.orig` hashes to `4e55a53f…`, the same value as the copy I made before the
edit. The untouched slot is therefore kept byte for byte.

### 2.4 Read the edit back: Proven

![Editor reopened on the saved slot](save-editor/05-reopened-round-trip.png)

I closed the editor and opened the slot again. The table showed the saved values, read from
the file on disk. This is the round trip: open, edit, save, reopen.

### 2.5 Restore the original: Proven

![Restore original prompt](save-editor/06-restore-prompt.png)

**Restore original** asks first and states that the edited file is kept as `.pre-restore`.
After I confirmed, the slot hashed to `4e55a53f…` again (the same bytes as the copy), and
the folder holds `Chapter_Seo_1_4.pre-restore` (25,885 bytes, the edited state).

`Auto` still hashes to `ba8bcb1b…`, the value in the backup taken before this pass. So the
real save folder holds the same data it held before the test, plus the editor's own
`.pre-restore` file.

### 2.6 The game loads the edited copy: Not proven

This was not shown.

- The game resumes its own autosave. The battle it resumed showed Theodora at 34/34 HP,
  while the edited slot held 5/34. So either the game restores HP when a battle starts, or
  it loaded another slot.
- I could not open the game's load menu. `Tab` (the Plus button) and numpad `+` do nothing;
  only `Return` and `Space` reach the A button.
- The engine log names the account folder (`fs: save data opened: account/… (13 files in 000, meta present)`)
  but not the slot file.

I deleted the game frame I had taken. It does not prove that the edited file loaded, and the
claim "the game loads an edited save" stays open.

To close it, the next pass needs one of these: a keyboard binding that opens the menu
(`Tab`/`Plus`), a controller, or a launcher step that starts the game on a chosen slot.

## Files referenced

- `cheats/01-cheats-tab-named-party.png`
- `cheats/02-infinite-hp-999.png`
- `save-editor/01-slot-list.png` … `save-editor/06-restore-prompt.png`

Working files (not in the repository) are under `work/save-verify/`:
`account-backup-20261210-080703/`, `save-editor/Chapter_Seo_1_4.copy`,
`save-editor/Chapter_Seo_1_4.orig`, `save-editor/Chapter_Seo_1_4.edited`,
`evout/shots/` (raw 1920x1080 and 1936x1119 captures).
