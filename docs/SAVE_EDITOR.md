# Save Editor

The Saves page edits the game's own slot files in place. It reads the slot
header, the native zstd frame and the game payload directly; names come from
the user's game data, not from a bundled ID table.

## What can be edited

| Area | Fields |
| --- | --- |
| Player | Gold, renown, Karma Shards |
| Story | Chapter and in-game date; the route and the part are shown, not written |
| Unit | Level, experience, max HP, the eight stat gains, current class, registered class history |
| Unit equipment | Weapon mastery values, item slots, spell slots |
| Convoy | Quantity of each existing stack |
| Supports | Points for each existing support pair in `GameUserData` |
| Flags | Value of each existing named flag in `GameUserData` |

Class editing changes the current class id. The unit's registered class
history is a separate fixed-length list; the editor shows each existing entry
and can swap an id in place, but never inserts or removes one. Class skills and
weapon compatibility are not recomputed, and the UI says so. Convoy rows are
fixed-size list nodes; the editor changes quantities but never inserts or
removes a row, because that would move every pointer after it.

Named flags are the save's `GameUserData` lists. The editor shows every entry
it can validate (hash, list, byte or wide i32) and edits values in place. A
byte flag accepts 0-254; a wide flag accepts the full i32 range. Adding or
removing a flag would resize its list and move every stored pointer after it,
so the editor does not offer that.

Support points are a dense table of 12-byte rows in `GameUserData`: a pair
hash, the points, and an extra word the editor never writes. The pair keys and
names are derived from the user's `GameData/Reliance.bin`; no bundled pair or
name table is used. A pair key is the 32-bit FNV-1 hash of
`RID_<first>_RID_<second>` in the file's canonical order. The editor accepts
the table only when all pairs for the loaded `Reliance.bin` are present in one
contiguous run, so a partial match is not offered. Points are limited to
0-3200; the editor shows the level and the next threshold. Only existing rows
are changed, in place, so the table cannot grow, shrink or move.

## Chapter and the in-game date

The `Header` block carries the story the slot resumes at. Three bytes after the
fixed `0f 02 00 00` marker are the route, the part and the chapter, and five
bytes further on are the year (u16), the month and the day. Checked against the
real saves in one account:

| Save | Route | Part | Chapter | Date |
| --- | --- | --- | --- | --- |
| `Chapter_Seo_1_1` … `_1_4` | 3 | 1 | 1 … 4 | 2/1/1446, 2/13/1446, 2/4/1449, 3/1/1449 |
| `Chapter_Ism_0_2`, `_0_3` | 9 | 0 | 2, 3 | 12/16/1453, 12/20/1453 |
| `Auto`, `Route_Ism` | 3 / 9 | 1 / 0 | 4 / 3 | 3/1/1449, 12/20/1453 |

The three numbers are the three the game itself writes in the chapter file
names, and the save the game's own slot card showed as Chapter 4, 3/1/1449 is
the save whose bytes read 4, 3/1/1449. No other offset in any of those files
holds the chapter byte.

Only the chapter and the date are written. The date is stored twice, in the
header and at +5 of `GameSchedule`; the editor refuses to write when the two
copies differ, and writes both when they agree. The fifth date byte, the route
and the part are left exactly as the game wrote them. A chapter or a date edit
moves neither the party, the convoy nor the flags, so the game may refuse a
chapter its own state does not match; the page says so.

The previous build read bytes 12-15 of the payload as "playthrough, mode and
difficulty". Every real save carries `0f 02 00 00` there, so those three values
were the same on every slot and the reading is gone.

## Write safety

`Slot::save` performs these steps in order:

1. On the first write, copy the untouched slot to `<slot>.orig`.
2. Compress the payload into a zstd frame (level 3) and rebuild both slot
   checksums (header FNV-1a and payload FNV-1). The game refuses a frame made
   of uncompressed (raw) blocks and returns to the title screen; a level-3
   frame loads, which a live save test confirmed.
3. Parse the exact bytes again with `Slot::from_bytes`, check both checksums,
   and decode the frame with the native zstd decoder.
4. Require the decoded payload to equal the edited payload.
5. Write `<slot>.tmp` and rename it over the slot only after all checks pass.
6. Read the file back from disk, parse it again, and require its checksums, its
   native decode and its payload to agree with the edit. Those checks in step 3
   ran on the bytes in memory; a short write, a failing disk or another program
   touching the file would not show up there. If the read-back fails, the bytes
   from before the save are put back, so a save either lands verified or leaves
   the slot as it was.

A failed check leaves the slot untouched and returns the reason to the page.
`Slot::restore_original` validates the `.orig` copy the same way, copies the
current slot to `<slot>.pre-restore`, and then replaces it. Restoring is
therefore reversible too.

## UI behaviour

- Current and proposed values are separate; **Revert** puts every field back
  to its saved value.
- **Save changes** stays disabled when nothing changed and reports validation
  errors.
- **Restore original** asks first and reopens the slot afterward.
- A malformed slot, a failed checksum or a frame the game's decoder rejects is
  shown as an error instead of being written.

## Undo, redo and a field's own revert

Every edit is a step in a session history: **Undo** and **Redo** walk it, and
Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y do the same from the keyboard. A run of values
from one drag joins one step, so a held number is one undo, not one per frame.
A new edit after an undo drops the redo steps. **Save changes** writes the file
and starts the history over from what it wrote; nothing else in the session
touches the slot.

Each editable value has its own **Revert**: a small button next to the player
fields, the name, a convoy quantity, a support pair and a flag, and a
right-click menu on each unit level, experience, max HP and stat cell. It puts
back only that one value, taken from the last save, and joins the undo history
like any other edit.

The editor title and a line above the fields say **unsaved changes** while the
session differs from the last save. **Close** then asks before it throws the
session away; the slot file is not touched either way.

`pages::saves::editor_tests` covers the history: the dirty state against the
saved values, undo and redo order, one drag as one step, a new edit clearing the
redo steps, and a single-field revert leaving every other field alone.

## Tests

`savefile::tests` covers checksums, frame decoding, names, convoy quantities,
class-id placement, fixed-size class-history parsing and writes, flag scanning
and in-place flag writes, support pair hashing, dense support-table scanning
and point writes, and malformed-name rejection. `savefile::edits` copies a real Auto slot to a temporary folder,
edits gold, Karma Shards, a mastery, an item, an existing class-history entry,
a convoy quantity, an existing flag and an existing support row, saves,
reopens, rechecks every value and rechecks the original via
`restore_original`. The support check requires the
real 2,628-row table from `Reliance.bin`, changes one row's points to 3200,
and verifies the pair hash and value after reopening. Those are file-level
checks. They prove the edited file round-trips through EmblemWeave's reader
and native decoder; they do not prove every edit is visible in a running game.

## Related GitHub Issues and Verification

- **[Issue #151 — cheats, save editing and mods](https://github.com/XiONDiGiTaL/EmblemWeave/issues/151).**
  Part 2 of that report is the Save Editor: repeated edits could make a slot unloadable. This
  page describes the editor that report asks about.
- **[Issue #76 — Find Units fails and stutters audio/visual](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76).**
  This report is about the unit scan, not the Save Editor. It does not cover this work.

The live checks and the screenshots are in
[evidence/CHEATS_AND_SAVE_EDITOR_VERIFICATION.md](evidence/CHEATS_AND_SAVE_EDITOR_VERIFICATION.md),
Part 2. The steps are:
[the slot list](evidence/save-editor/01-slot-list.png),
[the slot open in the editor](evidence/save-editor/02-editor-opened.png),
[unsaved changes](evidence/save-editor/03-edited-unsaved.png),
[saved](evidence/save-editor/04-saved.png),
[the values read back](evidence/save-editor/05-reopened-round-trip.png) and
[the restore prompt](evidence/save-editor/06-restore-prompt.png).

What the 2026-12-10 pass saw on a copy of the real `Chapter_Seo_1_4` slot:

- **Proven:** the edit saved, the editor's `.orig` is byte-identical to the copy taken before
  the edit (sha256 `4e55a53f…`), reopening the slot shows the saved values, and
  **Restore original** put the slot back to the same bytes while keeping `.pre-restore`.
- **Not proven:** that the game loads an edited slot. The game resumed its own autosave, and
  its slot menu could not be opened with the input available, so the claim stays open.

The 56 file-level tests listed above cover the reader, the writer and the backups. They do not
show a game load, and they are not a substitute for the missing check.
