# Save Editor

The Saves page edits the game's own slot files in place. It reads the slot
header, the native zstd frame and the game payload directly; names come from
the user's game data, not from a bundled ID table.

## What can be edited

| Area | Fields |
| --- | --- |
| Player | Gold, renown, Karma Shards |
| Story | Chapter and in-game date; the route and the part are shown, not written |
| Unit | Level, experience, max HP, the nine stat gains, current class, registered class history |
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
byte flag accepts 0-254; a wide flag accepts 0 to i32::MAX. Adding or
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
bytes further on are the year (u16), the month and the day. The field layout
has been checked against the game's save format and slot metadata.

Only the chapter and the date are written. The date is stored twice, in the
header and at +5 of `GameSchedule`; the editor refuses to write when the two
copies differ, and writes both when they agree. The fifth date byte, the route
and the part are left exactly as the game wrote them. A chapter or a date edit
moves neither the party, the convoy nor the flags, so the game may refuse a
chapter its own state does not match; the page says so.

The previous build read bytes 12-15 of the payload as "playthrough, mode and
difficulty". Every real save carries `0f 02 00 00` there, so those three values
were the same on every slot and the reading is gone.

## Route progression limits and safe testing

The editor cannot synthesize a completed route save. It only edits verified
fields and existing mapped flags. It does not add or remove flags, write the
route or part bytes, or change the block list in `GameUserData`. No verified
mapping from save flag hashes to route-completion progression is available.
Exposing guessed route flags as editable options could create invalid
progression, so route and part remain read-only in the Story row.

The test suite includes an ignored isolated-copy test for file-level
validation. It requires explicit source and destination paths, refuses a
destination that overlaps the source slot or the configured active save
directory, edits only the isolated copy, reopens it, and verifies checksums,
native zstd decoding, structure, payload length, block table, and source
preservation. The save path also keeps an untouched `.orig` backup.

These checks validate file serialization and round-tripping. They do not
establish that an edited slot will load or that fabricated route progression
is valid in the game.

## Validation and dependent values

The editor validates every field before the first byte changes. A rejected edit leaves the slot payload and the
file untouched, and no value is silently clamped to fit.

- Unit level is 1 to 99. Experience into the level is 0 to 99. The stored experience total is computed as
  `(level - 1) * 100 + exp`, so the level and experience stay a valid pair after a write and the record still
  passes the reader's layout check.
- Max HP accepts 5 to 999 for 4-byte and 2-byte HP fields, and 5 to 255 for a 1-byte HP field. The minimum is the
  reader's proven unit signature range; an unsupported HP width is refused with a clear error instead of being
  written as a truncated byte. The save's Max HP field is the unit's maximum HP, not current HP.
- Stats accept 0 to 255. Mastery experience accepts 0 to 9999. A class id, item id, spell id or registered class
  id of 0 is refused.
- When the game data maps were loaded, every class id, registered class id, item id and spell id in a unit is checked
  against the loaded game data before staging. Spells are checked against the item-id map, the same namespace the
  save parser reads and the editor picker uses. An id from a different game version or a hand-edited unknown id is
  refused. When the game data maps are empty because a RomFS was not available, this cross-check is skipped so an
  unrelated edit is not blocked; the page already reports that the names are unavailable.
- Story chapter is 1 to 99, year 1000 to 3000, month 1 to 12. Day is checked against the real length of that month
  and year, including leap years: February 29 is valid in a leap year and refused in a common year; February 31,
  April 31 and day 0 are refused. The header reader also treats an impossible calendar date as unknown. The two
  stored copies of the date must agree before either is written, and both are written.
- Unit stat selection and class selection are in-place changes. Adding or removing slots, class-history entries,
  convoy rows, flags or support rows is not supported because those operations would resize a list and move stored
  pointers.

## Pending changes, filters and save versus runtime

While the session has unsaved edits, a collapsible **Pending changes** list shows each edit with the saved value and
proposed value (player fields, name, story chapter and date, every unit field, convoy quantities, flags and support
points). The preview updates as fields change and is recomputed from the session baseline. **Save changes** then runs
the full validation and writes the slot; **Restore original** asks first and preserves the edited file as
`.pre-restore`. **Undo**, **Redo** and per-field **Revert** apply to the preview as well as to the fields.

The unit roster has a filter matching unit name, localized class name, class id in hex and record offset. The convoy
has a filter matching localized item name, item id in hex and row number. Filtering only hides rows; edits and reverts
still use the original unit, convoy, flag and support indices, so a filtered edit cannot land on the wrong record.

Save-file edits and runtime cheats are deliberately separate:

1. **Save-file modifications** change the slot on disk. Nothing in a running battle changes until the game loads that
   save again.
2. **Active runtime memory modifications** are one-shot writes to a live unit record through the Cheats page. They are
   not stored in the save unless the game writes its own save afterwards.
3. **Persistent runtime enforcement** holds Infinite HP or adds EXP +99 while switched on and suspended at will. It is
   configuration keyed by person id, not a save edit.
4. **Values recalculated by the game** can overwrite a save or runtime value, for example stat gains on level-up, max
   HP from class and growth, or chapter state checks. The editor validates what it can verify, not the game's own
   recalculation rules.

Saving a cheat configuration directly into a save, exporting or importing unit configurations, and comparing saved
values against live runtime values are not implemented. The two systems share person identity and unit knowledge, but a
save edit is never silently applied to memory and a runtime cheat is never silently written into a save.

## Localization sources

Names for characters, classes, items, skills and supports come from the player's game data and message files, with the
raw game id as fallback when a name is missing. The language picker at the top of the editor selects which of the
game's message folders (`Msg/EUen`, `USen`, `EUde`, `EUes`, `USes`, `EUfr`, `USfr`, `EUit`, `JPja`, `CNzh`; `KRko` and
`TWzh` are recognized by the loader) supplies those names. English names are retained for reference matching when a
non-English language is active. The editor's own labels, headers, hints, counts, pending preview headings, status
states, new tool labels and new cheat controls use the existing EmblemWeave catalogs for German, Spanish, French,
Italian, Japanese, Portuguese, Russian, Turkish and Chinese. Missing keys fall back to the English source string rather
than an empty label or a raw internal key. Internal ids and save offsets stay untranslated and separate from display
names. Some deeply formatted save validation detail messages, reference values and the plain-text comparison output
remain English source text with English fallback.

## Save tools, game-name languages, bulk edit and Advanced Data

The top of the editor has a **Game names language** picker. Changing it switches
the interface language without a restart and reloads the game's own message
files for that language. English, German, Spanish, French, Italian, Japanese
and Simplified Chinese have game message folders; Russian, Portuguese and
Turkish have none, so game names stay in English for those interface
languages. Edits made before the switch are kept: only the display names of
units, classes and support pairs change, and the saved baseline and undo
history move with them so no false unsaved change appears. English names are
kept beside a non-English display language so reference lookups still match.

**Export JSON report** writes a pretty-printed JSON file of the slot as saved on
disk: integrity state, blocks (including unnamed ones), story, player, units
with their item and spell entries and `0x61` state bytes (`state_hex`), convoy
rows, named flags, supports and the full field schema. The file says
`"kind": "EmblemWeave save report"` and `"game_save": false`; it is not a game
save and exporting it writes nothing else. **Compare with another save…**
opens a second slot read-only and lists differences in recognized fields
(player, story, name, units, convoy rows, flags, supports) under a collapsible
result panel. The comparison does not modify either save. Its plain-text lines
are English.

**Bulk edit selected units** ticks any number of units and applies one field
(level, experience, max HP, one of the nine stat gains or class) to all of
them. Every value is validated with the same limits as a single edit. Press
**Preview changes** first: the plan lists each unit's old and new value, and
**Apply to selected units** writes only the previewed plan into the editor
session. Applied changes are ordinary session edits, so they join **Pending
changes** and the undo history; nothing touches the file until **Save
changes**. Changing the selection, field or value clears the preview.

**Advanced Data** is read-only. It lists every block (name, hash, offset, size,
known or unnamed) and the field schema with location, kind, range, confidence
level (Verified, Strongly supported, Partially understood, Unknown), editable
state and evidence, filtered by any of those words. Unknown and unmapped data
are never offered for editing here.

**Game reference (offline)** is a searchable view over the tables in
`src/savefile/reference.rs`: 58 classes in five tiers with licence, level and
renown requirements; 48 characters with availability, likes and interests;
and 8 routes and arcs. It works without a network connection. Facts are
normalized from Game8 and cross-checked against the fefw decompilation; no
guide text or images are included. See [SAVE_FORMAT.md](SAVE_FORMAT.md) for the
confidence registry, source list and known gaps.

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

## UI behavior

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
and point writes, and malformed-name rejection. `savefile::report::tests`
covers the schema rules (only verified fields are editable, unknown fields are
read-only), JSON report shape, unit/convoy/flag/support differences and the
unknown-block report; `savefile::reference::tests` checks class, character and
route tables and search. `pages::saves::bulk_tests` covers bulk validation,
preview-and-apply and keeping edits through a language reload. The ignored
development probes `savefile::probe::probe_report_compare` and
`probe_roundtrip_copy` run the report, comparison and an edited-copy round trip
against the local real saves without writing to them.
`savefile::edits` has the ignored `make_isolated_editor_test_copy` path
described above, and copies a real Auto slot to a temporary folder,
edits gold, Karma Shards, a mastery, an item, an existing class-history entry,
a convoy quantity, an existing flag and an existing support row, saves,
reopens, rechecks every value and rechecks the original via
`restore_original`. The support check requires the
real 2,628-row table from `Reliance.bin`, changes one row's points to 3200,
and verifies the pair hash and value after reopening. Those are file-level
checks. They prove the edited file round-trips through EmblemWeave's reader
and native decoder; they do not prove every edit is visible in a running game.

## Verification evidence

The screenshots illustrate the editor workflow. They do not establish that every edited value is accepted by the game at runtime. The retained steps are:
[the slot open in the editor](evidence/save-editor/02-editor-opened.png),
[unsaved changes](evidence/save-editor/03-edited-unsaved.png),
[the values read back](evidence/save-editor/05-reopened-round-trip.png) and
[the restore prompt](evidence/save-editor/06-restore-prompt.png).

File-level tests cover the reader, writer, checksums, native decoding,
backup and restore behavior. They do not prove that every possible edit is
accepted by the game at runtime. In-game loading and progression behavior must
be validated separately before being claimed as supported.
