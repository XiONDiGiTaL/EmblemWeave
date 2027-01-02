# Cheats

> **Read this if** you want to use cheats: what each one does and where it lives. For how cheats are implemented, see [CHEAT_SYSTEM.md](CHEAT_SYSTEM.md).

See [CHEAT_SYSTEM.md](CHEAT_SYSTEM.md) for the current architecture, unit identification rules, persistent enforcement,
configuration files, cheat states, conflicts, supported cheats and verified limitations. This page keeps the historical
inventory and verification record.

The launcher's **Cheats** page and the in-game **F10 → Quick** tab call the same
`pages::cheats::quick` function. They therefore show the same unit list,
selection and toggle state; there is no second implementation behind F10.

## Cheat inventory

Every cheat the launcher offers, where it is switched, what applies it, what the game must be doing for it to work, and
how far it has been verified. "Wired" means the switch reaches code that writes to the game's memory, not that the value
it writes is the right one for every map; "synthetic" means it is exercised against an in-memory record in tests, not in
a running game.

| Cheat | Entry point | Implementation | Required game state | Version dependency | Status |
| --- | --- | --- | --- | --- | --- |
| Find units | Cheats page and F10 → Quick, **Find units** | `cheats::discover_units`: walks the game's unit manager lists (pointer at main + 0x220A350, pool at manager + 0x38, list table at pool + 0x87BE0) and reads only the units on lists 0 to 8. The heap scan (`cheats::scan_units`, with the supervised helper in `scan_helper.rs`) remains for the playtest command and the scanner's tests; the button does not call it. | `weavecore.exe` on Windows or `weavecore` on native Linux; a battle deployed (manager and list table loaded); re-run after a map load | Manager, pool and list table layout; list entry 0x18 bytes (head, tail, index); object slots of 0x8B0 in the pool; record shape plus object header, list header at object + 0x1B8, identity and `PID_` string; side from the team marker at +0x568 then the list index; max HP = identity base HP (+0x1C2) + gained HP (+0x1D4). The record shape: u32 current HP at +0, level byte at +6, u32 EXP total at +0xC in a 0x20-byte block, padding at +4..+6 and +8..+0xC zero, level 1–99, EXP = (level − 1) × 100 to +99 | Wired. Automated tests cover the walk (fake guest memory, pinned layout constants, `/proc/<pid>/mem` on Linux) and engine side classification and layout constants; the offsets were proven against a running battle |
| Infinite HP | Cheats page and F10 → Quick, per-unit switch | `cheats::apply_unit` from the cheat thread and `nxrt::units::tick_switches` in the engine: every record of the protected person id is held at 999 current HP. This is extra HP, not damage prevention. Switching it off writes the real maximum back: the save's max HP, or the highest HP seen before the hold. | A found record that still validates; any combat state, including 0 HP | Record layout plus the identity pointer; the u32 HP field takes 999 and the panel draws it | Wired; 999 seen on a live panel. live verification on 2026-12-10 showed that disabling the hold restored 53/53 HP; see the 0.1.47 release verification record |
| EXP +99 | Same, per-unit switch | `apply_unit` / `nxrt::units::add_exp_record` every 250 ms: EXP total + 99, capped at the end of the current level | Found player-controlled record (side Player, or Unknown when no side is known); the launcher shows the switch only on those rows and the engine skips other rows | EXP is the running total (level − 1) × 100 + 0..99; the cap keeps the record valid | Wired, synthetic. Player-controlled units only. Never writes the level or synthesizes level-up stat gains |
| Restore HP | Cheats page and F10 → Quick, after selecting a unit | `cheats::apply_unit_action(RestoreHp)` / `nxrt::units::restore_hp`: validate the identity, take the higher of the save's maximum HP and the base + gained HP formula (or a higher HP the unit was seen at), write every copy of that person. No side restriction: allied units and other NPCs can be restored too. | Selected record with a known maximum | Record layout plus `cheats\units-meta.txt` from the save and base HP + gained HP; the higher of the two wins, and the formula is a true maximum for a unit no save lists | Wired; in-game evidence below |
| Level +1 | Same | `apply_unit_action(LevelUp)`: reads the level byte at +6, writes the next level and its EXP total | Selected player-controlled record below level 99 (side Player or Unknown) | Record layout | Wired, synthetic. Player-controlled units only |
| Set Level 10 | Same | `apply_unit_action(SetLevel(10))`: level 10, EXP 900 | Selected player-controlled record (side Player or Unknown) | Level/EXP fields as above | Wired, synthetic. Player-controlled units only. Live verification after the input-edge fix showed one write per click (six clicks, six writes); see the 0.1.47 release verification record |
| Reset level & EXP | Same, second click confirms | `apply_unit_action(ResetLevelAndExp)`: level 1, EXP 0 | Selected player-controlled record (side Player or Unknown) | Record layout | Wired, synthetic. Player-controlled units only. Base stats and stat gains are deliberately left alone |
| Item pickup multiplier ×2–9 | Cheats page, Party & free time | `find_item_multiplier` (convoy pattern from the newest save) then `apply_item_multiplier` every tick | Game running **and** the save loaded in game; the newest save must hold a filled convoy row | Convoy row layout from the save; item tags 0x41/0x61; one-per-slot gear ids are excluded | Wired. Every tick re-checks the convoy marker and row count and refuses writes after a save load or map change; synthetic only |
| Hold the free-time clock | Same | `find_clock_freeze` (AOB of the save's clock) then `apply_clock_freeze` every tick | A save with a clock; free time on screen | 7-byte exact match, else 6 bytes (to the minute) when the seconds byte lives elsewhere | Wired. Each tick checks the first four bytes (the date) still match before writing; synthetic only |
| Atmosphere cheat code (each `[name]`) | Cheats page, Cheat codes | `parse_codes` → `codes_to_run` → `cheats::run` (VM) at about 60 Hz while switched on | Game running | Code types 0–9, A and C. Types B, D and above are **not** implemented | Wired for the supported types. A code using an unimplemented type now shows **no switch** and names the type. A code that patches instructions still changes nothing (the game's code is compiled ahead of time) |
| Master code `{name}` | Same | Runs while any code of the same file is on | Game running | As above | Wired |
| Cheat Engine script entry | Cheats page, Cheat Engine tables | `aob_scan_parallel` over the guest range; the switch only finds addresses | Game running; the data the pattern looks for loaded | None: the pattern comes from the table | Wired. `unsupported_script` entries get no switch; a miss reports "pattern not found" |
| Cheat Engine value row | Same | Read every frame; Enter writes; **Freeze** holds the bytes the thread re-writes | Addresses found by the entry's script | Field width from the table; a Byte refuses 256 | Wired. Values, switches and freezes belong to the attached process and are dropped when it changes |
| 99 weapon durability | n/a | n/a | n/a | Durability layout not verified | **Not implemented** (stated on the page and here) |
| Promotion ready | n/a | n/a | n/a | Class eligibility and items unknown | **Not implemented** |
| Move again / movement range / combat resources | n/a | n/a | n/a | Moved-state and action-resource addresses unknown | **Not implemented**; the page says so |
| Cheat Engine table export | n/a | n/a | n/a | Would need verified addresses | **Not implemented**; user `.CT` tables load and run |

The Cheats page and the in-game menu share one implementation: F10 → Quick calls `pages::cheats::quick`, the same
function the page calls, so the unit list, selection and switches are the same state, not a second copy. The in-game menu
is drawn over the running game (`ingame.rs`), and the cheat thread keeps applying switched-on cheats while it is closed.

## Find Units

**Find units** walks the game's own unit lists. The unit manager holds one linked list per side, so the walk reads the
manager pointer, the list table and one object per unit (about 15 KB for a nine-unit battle) and finishes in a few
milliseconds without reading the heap.

- `[main + 0x220A350]` is the unit manager pointer, `[manager + 0x38]` the unit pool, and `pool + 0x87BE0` the 10-entry
  list table. Each entry is 0x18 bytes: head pointer, tail pointer and the entry's own index. Lists 0 to 8 are walked
  (list 9 holds free placeholders): 0 player, 1 and 2 enemy, 3 green ally, 4 other NPC. A unit object is in the pool's
  250 slots of 0x8B0 bytes, `object + 0x1B8` is its list header (it must equal the list entry), and `object + 0x1B0`
  links the next member. A list walk stops at 64 members.
- The launcher's `cheats::discover_units` walks those lists. A unit is returned only when its object header (first word
  in the main module range, second word its own address), stat block, list header and identity check pass and the
  object sits at a real slot address of the walked list. A unit with no list (a save copy, or a free slot) is skipped.
  Each unit object is read once into one reused 0x570-byte buffer (its next pointer is inside that block), so a unit
  costs one read and no allocation. The status line names the count per side and the time, for example `Found 9
  unit(s): 3 player, 3 enemy, ... walked the game's unit lists in 0.3 ms, no heap scan`. The same result is written to
  `launcher.log` as `find units: pass=unit list walk; found=...; heap scanned=none; elapsed=... ms`. When the manager
  is not loaded, the table is not ready, the lists are empty or a read fails, the button shows that reason and keeps
  the earlier list. A test against the fake guest counts reads and bytes: 15 units read less than 32 KiB and at most
  98 reads, while the mock heap is 2 MiB.
- **Side classification**: the team marker (u32 at `object + 0x568`) is checked first. Marker 1 is Player and marker 4
  is Enemy, whatever list the unit is in, so a selected or temporary copy keeps its side. Any other marker falls back
  to the list index: 0 Player, 1 or 2 Enemy, 3 Ally (the green list), 4 and up Neutral (other NPCs). The launcher
  (`classify_side`) and the engine (`side_for_group`) apply the same rule and share the numbers 0 Unknown, 1 Player,
  2 Enemy, 3 Ally, 4 Neutral and the labels `Player`, `Enemy`, `Ally`, `Neutral`. HP, level, address and sprite colour
  are never used. A record with no list header stays Unknown in the engine and is not returned by the launcher's walk.
- **Maximum HP** comes from the game's own data: the identity record's base HP (`identity + 0x1C2`) plus the signed
  gained HP (`object + 0x1D4`). That sum is a true maximum for every unit, including allies and enemies that no save
  lists. When the save lists the person, the higher of the save's maximum from `cheats\units-meta.txt` and the formula
  is used.

The supervised heap scanner in `scan_helper.rs` (`scan_units_supervised` → `cheats::scan_units`) is no longer called
by the Find units button; the playtest command still calls `cheats::scan_units` directly and the scanner's own tests
still cover it. On the engine side, the F1 Cheats tab asks `nxrt::units::shared_extra` every frame while it is open;
that call now returns before reading the live unit roster when there are no launcher rows to filter (#76). The scan starts in
`HEAP_RANGE` (the engine's 0x78 guest heap), uses one idle-priority worker and 4 MiB reads, and only scans the rest of
the guest range when the heap has no valid records. Cancel and the 20-second deadline terminate the helper process,
so a blocked Windows `ReadProcessMemory` call cannot hold the launcher. The supervised helper is Windows-specific;
Linux uses the native `/proc` process-memory backend, with host permission checks. Partial results are discarded after
cancel, timeout or game exit. Each pass has its own share of the deadline (the heap gets half), so a heap that is
larger than the time left cannot use up the whole budget and leave the later passes unrun: the guest-range and
fallback passes start with the rest. A pass that stopped early also does not mark the ground it never read as
covered, so the fallback finishes that ground instead of skipping it.

Each candidate must pass the unit-record checks: a u32 current HP at +0, a u16
level at +6, a u32 running EXP total at +0xC, the padding at +4..+6 and +8..+0xC
zero, current HP no greater than 999, level 1–99, and an EXP total in
`(level − 1) × 100` to `+ 99`. The UI shows the record's slot, level, current HP
and EXP, and a finished scan names the pass it
ended in plus how many candidates each check rejected: a scan that finds
nothing says which field of the layout did not match instead of only "0
records". The record has no name of its own, but the unit object around it holds a
pointer at +0x188 to the game's identity record: +0x00 is the save's person id,
+0x08 the game's `PID_<name>` string and +0x10 the person index. The launcher
reads that id from each found record, resolves the English name from the save
and the game data, and writes `cheats\units-meta.txt` with the person's maximum
HP. The list shows the name; a record whose identity does not check says
`Unknown Unit`, and a name is never taken from HP, level, address or scan order.
The class is still not resolved at runtime. Records can move when a map loads;
the F1 list walks the unit lists again when a row stops checking, and **Find units**
(or **Look for units again**) forces a walk.

## The in-game unit list (F1 → Cheats)

The F1 Cheats page reads units without the launcher: `nxrt::units` walks the
unit manager's group lists (`walk_groups`) in a background thread when the list is empty and again when a row stops
checking (a map or unit transition), so the rows follow the map on screen without walking on a timer. On the real game
heap this short list walk replaces the heap scan; the heap scan remains only for the small synthetic heaps of the unit
tests. The rows are selectable, and four buttons act on the selected row inside the engine: **Restore HP**,
**Level +1**, **Set Level 10** and **Reset Level and EXP**. Each press re-reads the block and its identity first,
refuses a level outside 1–99, and writes only HP (+0), level (+6) and the EXP total (+0xC); the updated row is stored
and the write is logged. Level and EXP buttons refuse rows that are not player-controlled (see below).

The engine lists the units of every side. The lists are the ones the launcher walks: list 0 player, lists 1–2 enemy,
list 3 green ally, list 4 other NPC (lists 0 to 8 are walked). Each row gets its side from the team marker then the
list index and is labelled with a side prefix, `[Player]`, `[Enemy]`, `[Ally]` or `[Neutral]`. On a live battle the
party list held Theodora, Lilian and Lysander; the wolves were in another list with marker 4. Members link through
object + 0x1B0 with the header at object + 0x1B8. A save copy can have the same record shape but has no such list, so it
is rejected. The list with the most save-known people, then the longest list, is still recorded as the player's party
list for the hook's map-change signal. The u32 at +0x568 is per unit, not per team (the selected lord read 2 while his
allies read 1 and enemies read 4), so the list index is the base of the side and the marker refines it.

The columns are **Unit**, **HP**, **Lv**, **Source**, **Record** and the two
switches. The unit's name is the primary label, with a copy number while more
than one record carries the same person id (`Theodora (copy 2/2)`). The address
stays as secondary diagnostic information. **Source** is `game` when the game's
own record copy offered the row, `list` when the engine's walk of the unit
manager's lists found it (the normal case in a real battle) and `scan` when the
heap walk found it. The header gives the count of all rows, every side included,
for example `9 unit(s) on this map`.

What each column means, and what the buttons change, in the record's own terms
(proven on a live battle, Theodora's save):

- **HP** is the current HP the game plays from: writing it changes the HP the
  unit panel shows on the next frame. A damaged unit's row reads its damage.
  The list used to show the value from the last scan, so a unit at 30 HP could
  read 34 for up to thirty seconds; every row is now re-read before it is
  drawn (`list_live`), and a row whose record no longer checks is dropped.
- **Max** is the save's maximum HP for that person, raised to the highest HP
  the record has held during play. The block has no max HP field and the
  object around it holds none either (a search of the whole object found the
  current HP only), so the game computes it; the save is the only place the
  game records the value. A higher HP actually observed is also valid, because
  the game caps current HP at the real maximum. Restore HP refuses when neither
  source exists: it never writes 999 or the damaged value as a substitute.
- **Level** is one byte at +6. The byte at +7 is the game's: one live record
  held `06 02` there with level 6 and EXP 543. Reading the level as a u16 made
  that unit level 518 and dropped it from the list; the level is now read, and
  written, as one byte, and +7 is left alone.
- A level change is in the record at once, and the F1 row shows it at once,
  but the game's own unit panel keeps the level and stats it was built with:
  on a live battle, a 7 → 8 write left the panel on Lv 7 until the cursor moved
  off Theodora and back. The page says this after a level action instead of
  implying the panel already changed.
- One unit can have more than one block in memory. On the Theodora save the
  page listed nine records for seven units, and two of them were the same
  level-6 unit with the same HP. All of them pass the object check, so all of
  them are real copies; only the copy the game plays from changes when the unit
  takes damage. A write into a copy the panel does not use changes that copy and
  nothing on screen, which is what "Restore HP does nothing" looked like.
  Copies are now found by the person id in the identity record, not by HP or a
  nearby address: they share the name and are numbered. Restore HP and Infinite
  HP act on every record with that person id, so the copy the game plays from is
  always included. A record whose identity does not check is never treated as a
  copy of a named character.
- The click rule: the buttons and switches on this page act only on a real
  pointer click. The overlay turns on keyboard and gamepad navigation, and a
  focused button fired on the pad's A while a player was only advancing
  dialogue: a fresh run had `record 0x…: level 10, EXP total set` at 36 s with no
  click on the page.

Status: the walk also requires the block to sit inside a unit object: the
record is 0x1EC bytes into an object whose first word is a pointer into the
game's main module and whose second word points at the object itself. With that
check, a run on the class intro kept three records at levels 43, 42 and 45 and
no other; the 19 level-2/HP-128 runs and the four around `0x79d…` that the
shape alone matched are gone. On the Theodora save's battle map the walk keeps
the party and the enemies: seven rows, Theodora's own among them at her real
level and HP (the row for `0x7806d601ec` read level 7, HP 34 at load, and 30
after a 30 was written into her record).

## One state with the launcher

The F1 tab and the launcher's Cheats page used to keep their own unit lists and
their own switches, so a cheat switched on in one showed off in the other. They
now share one file, `cheats/units.txt` beside `emblemweave.ini`. Its first data line is
the game's process id; then one line per unit: address, HP, max HP, level, EXP
and the two switches. Each side writes it when a person changes a switch on its own page, and reads it four times a second, so a switch set in one shows in the
other within a quarter of a second. Saves take a sidecar lock and merge with the newest file, and named switches are reconciled
from `unit-config.txt`, so simultaneous toggles on both sides do not drop each other. A file written for another run of the game
is ignored, because its addresses belong to another process.

Both sides read and write these shared files (`units.txt`, `units-meta.txt`, `unit-config.txt`,
`suspend.txt` and `units-scan.txt`) through one owner per language: `crates/ew-cheats-shared` for
the Rust launcher and `runtime/src/cheat_files.{h,cpp}` for the C++ runtime. Every read, merge and
write holds the same `<file>.lock` sidecar, and replacement goes through `<file>.tmp` with a bounded
Windows retry, so neither side observes a partial file. The contention probes are separate
test-support executables, `ew_shared_cheats_probe` and `weavecore_shared_cheats_probe`, not part of
`EmblemWeave` or `weavecore`.

The F1 tab lists its own records and, in a second table, the units only the
launcher found. The engine cannot check those records (its check needs the unit
object's header), so it shows their switches and leaves the writes to the
launcher's cheat thread. The launcher lists its scan results and any unit the
file names that it can read as a record.

Status: the file round-trip is unit-tested on the launcher side and the engine
builds with the shared code, but a run with both pages open was not done, so a
switch crossing from one to the other has not been seen yet.

The launcher's page lists and gives switches to the first 40 records a scan finds. When a scan finds more, it says how many: those
beyond the first 40 are not listed, and a cheat cannot be switched on for them.

## Per-unit toggles

| Cheat | Behaviour | Verified |
| --- | --- | --- |
| Infinite HP | After the game applies damage, writes the person's maximum HP back into every copy of its record (every 8 ms in the launcher, every frame in the engine). It does not stop the damage calculation and does not claim immunity; it also holds a unit at 0 HP alive by restoring the maximum. | Wired; in-game verification described below. |
| EXP +99 | Adds 99 EXP every 250 ms, capped at the end of the current level. It never writes the level. Player-controlled rows only (side Player or Unknown): the launcher shows the switch only there; the engine skips other rows. | Synthetic memory tests only. It does **not** synthesize level-up stat gains; the game's own level-up routine remains the authority. |

A third switch, "max stats", is gone: the record has no stat field, so it could only write HP once, which Infinite HP already does every tick. Infinite HP is not damage prevention: a hit is still calculated, logged and animated, and the HP is corrected before the next draw. Damage types that kill through a path that does not write HP (a scripted removal, for example) are not covered by this mechanism; none has been observed, and none is claimed to be prevented.

The cheat thread stops writing when the game changes process, when a record is no longer valid, or when the toggle is switched off. Each tick re-reads the
record and refuses a stale one (counting it as a refused write) before any field is changed. It does not keep a worker
per unit or per cheat. Switching a cheat off stops holding it; it does not restore values it already wrote. When the game
stops, the page drops the found records and turns these switches off instead
of showing a switch that no thread is applying.

## Save editing

The Saves page's editor writes in place and refuses anything that would change
the save's shape: a payload whose length changed, a block table that was intact
before the edit and is not now, or a slot file that changed on disk after the
editor opened it (a game autosave, or a second editor) is refused with the reason
and nothing is written. Every save keeps the file it replaces, so repeated edits
stay reversible: `.orig` for the first edit of a slot, then one numbered `.bak`
per later save, listed and restorable on the Saves page.

## Allied restore and player-only EXP

- **Restore HP works for allied units too.** Restore HP is identity-based and has no side restriction. The launcher
  keeps the Restore HP button enabled for every selected row, including green allies and other NPCs; the click checks
  the person id and a known maximum and refuses without them. The maximum is the higher of the save's value (when the
  save lists the person) and the base HP plus gained HP formula; the formula is a true maximum for units the save does
  not list, such as allies and enemies. When the save does not list the person, the highest HP seen is the fallback
  (the launcher uses it whenever it is higher). Restore HP only raises, never lowers, a unit that is above its maximum.
  The engine's `restore_hp` writes every kept copy of the person id and applies to any side.
- **EXP +99 and level changes apply only to player-controlled units.** Player-controlled means side Player, or side
  Unknown when no side was established. The engine enforces the rule for its own rows: `tick_switches` adds EXP only
  for rows whose side is Player or Unknown (`exp_allowed`), a unit-list walk clears EXP +99 on any other side, and
  `write_level_and_exp` refuses level and EXP writes when the kept row for the record (or for a copy) is not on the
  player side ("experience and level changes apply only to player-controlled units"). Infinite HP has no side
  restriction. On the launcher the rule is a page rule: the EXP +99 switch appears only on those rows; any other row
  shows no EXP +99 control, with the tooltip "EXP +99 applies only to player-controlled units. Restore HP works for allied units." The
  level and EXP buttons (Level +1, Set Level 10, Reset level & EXP, Set level, Set EXP) are disabled with the note
  "Level and EXP actions apply to player-controlled units only; Restore HP is available for allied units." The Faster
  progression and Player advantage presets skip other rows; the turn-off preset still turns both switches off for every
  listed row. The launcher's background cheat thread applies the flags it is handed and does not check sides itself: a
  saved EXP +99 flag for a person now on another side is still applied by the launcher after Find units, until the
  engine's unit-list walk clears the flag in the shared file.

## Selected-unit actions

Select a unit by its name in the list, then use:

| Action | Behaviour |
| --- | --- |
| Restore HP | Reads the record and its identity, takes the higher of the save's maximum HP and the base plus gained HP formula (or a higher HP the unit was seen at), and writes it to every copy of that person. Works for allied units and other NPCs too. Refuses when no maximum is known. |
| Level +1 | Reads the level byte at +6, refuses a record already at 99, then writes the next level and its running EXP total. Player-controlled units only. |
| Set Level 10 | Validates the record, then writes level 10 and EXP 900 (the running total for 0 EXP into level 10). Player-controlled units only. |
| Reset level & EXP | Requires a second **Confirm reset** click, then writes level 1 and EXP 0. It deliberately leaves current HP and stat gains alone. Player-controlled units only. |
| Set HP | Writes the entered current HP (0 to 999) to every copy of the selected unit. Refused while Infinite HP is on. |
| Set level | Validates the entered level (1 to 99), writes it, and sets the running EXP total to 100 × (level - 1). Player-controlled units only. |
| Set EXP | Writes the entered EXP into the current level (0 to 99) as part of the running total. Refused while EXP +99 is on. Player-controlled units only. |

Three presets apply to every named listed unit and need a second confirmation click: **Faster progression** turns on EXP +99, **Player advantage** turns on Infinite HP, and **Turn off listed unit cheats** turns every switch off. The first two keep other switches as they are and skip units that are not player-controlled.

**Suspend cheats** keeps the selected settings and targets but stops all writes to the game until **Resume cheats** is pressed. The suspension is shared with the engine's F1 Cheats tab.

Reset does **not** restore per-character base stats. The live record does not
carry the character's base-stat table or a replayable level-up history, and
subtracting estimated growths would corrupt a legitimate character. A true
stat reset needs the game's base-stat data and has not been implemented.

### Stat model and HP limits

A GameFAQs thread (board 559193, topic 81204307, "Maxing character stats to 99") was read in full. It is about level-up RNG and
stat maxing, not about critical hits or a damage formula.

Confirmed by that thread and by the game's own data:

- Nine stats: HP, Strength, Magic, Speed, Dexterity, Defense, Resistance, Luck, Charm. The game's own stat labels and the save
  layout use the same order.
- Trained stats top out at 99 (the thread writes 99★). The runtime level is 1–99 and the engine's level writes refuse outside it.
- A level-up rolls one number per stat from a fixed per-character table. A stat gains +1 when the roll is below
  `personal growth + class growth + mount growth`; the table step advances on a level or a certification exam, and the game
  forces at least two stat gains on a step that would otherwise give none. This is a gameplay mechanic; no cheat changes it.
- The save holds each character's maximum HP, and `cheats\units-meta.txt` carries it to the runtime. The launcher's stat checks
  accept current HP and the save's maximum in 1–999 and a level in 1–99; EXP +99 stops at the level's end.

HP findings from a live battle (Theodora, 30/34):

- Current HP is a u32 at record + 0. Writing 99 and then 999 kept the value, and the unit panel drew **999 / 34** with no
  truncation or clipping. The current HP is therefore not limited to the maximum and is not clamped while the game is paused.
- Maximum HP is not stored in the unit object. A search of the whole object found no field equal to 34; the panel computes it.
  A runtime write can raise current HP but not the displayed maximum, so 999/34 is the honest result.
- A 90-damage critical hit against 999 HP leaves 909 and cannot defeat the unit. A single hit of 999 or more can still defeat it;
  true damage prevention needs the damage path and is not implemented. The damage site at main + 0x165b1f0 is only probed today,
  and it is not proven to be the only place that lowers HP.
- Infinite HP holds 999 instead of the maximum, and writes the real maximum back when the switch is turned off.

# Cheat Engine tables

`aobscan*` scripts find their symbols in the game's memory; `registersymbol` is accepted and code injection is not.
An entry whose script uses commands EmblemWeave cannot run shows the warning and has no switch, rather than a switch
that only ends in "pattern not found". A typed value is written only when it fits the field's width (a Byte refuses
256 instead of writing 0), and **Freeze** is available only for a value that was read successfully, so an unreadable
address is never held at zeros. Symbols, switched-on scripts and frozen values belong to the attached process and are
dropped when it changes, so nothing found in one run is applied to the next one.

## Party & free time

The item pickup multiplier multiplies the quantity a pickup adds to an existing stack of 2 or more; new rows and
one-per-slot gear (weapons, tomes, staves, shields) are left alone. The live convoy is located from the current save;
every tick its marker and row count are checked before any row is written, so a save load or map change that moves
the convoy makes the watch count a refused write instead of multiplying whatever now sits at the old address. Switch
the multiplier off and on again after loading a save. The factor multiplies each pickup (a gain of 2 at x3 becomes 6).

The free-time hold keeps the date and clock at the save's value, so the six-hour turn boundaries do not pass. It
writes only the bytes that matched in memory: date through the minute when the seconds field is kept elsewhere, or
through the second when the whole clock was found. Each tick also checks that the address still holds the found date
before writing, so a reused address is refused instead of corrupted. Switching it off releases the clock; it does not
rewind anything that was already spent.

## Cheat codes

Atmosphere codes are run repeatedly while switched on. Turning one off stops further writes but does not undo the
values it already changed. The runner implements data writes (types 0 and A), conditions (1, 2, C), loops (3), register
loads and pointer reads (4, 5, 9), arithmetic (6, 7) and button tests (8).

A code whose words use a type the runner has no case for (B, or D and above) changes nothing however often it is
ticked, so it is listed **without a switch**, with the type named next to it, the same rule Cheat Engine tables already
follow for script entries EmblemWeave cannot run. A code that patches the game's instructions still changes nothing: the
game's code is compiled ahead of time, so the page says so above the list. `codes_to_run` is what hands the thread its
work, and it never passes a code the runner cannot execute.

## Not implemented

These are visible limitations, not hidden toggles:

- **99 weapon durability**: the live inventory/durability layout has not been
  verified well enough to write safely. The existing RomFS "Weapon Durability"
  mod is separate from EmblemWeave's cheats.
- **Promotion ready**: Fortune's Weave's class eligibility, items and
  prerequisites have not been established, so no button claims to grant it.
- **Move again / movement range / combat resources**: the moved-state and
  action-resource addresses are unknown.
- **Cheat Engine table export**: user `.CT` tables still load and run through
  the existing parser. EmblemWeave does not generate a table from unverified
  addresses.

## Compatibility

Cheat addresses are live-process values found by the scanner, not hard-coded
Fortune's Weave build offsets. The scan is limited to the current process and
is re-run by the user; no Three Houses address or structure is used. The
Windows reads and writes the game process through Win32 process APIs. Native Linux uses `/proc/<pid>/mem` for memory
access and `/proc/<pid>/maps` for mapped-region discovery. Linux access is subject to the host's ptrace policy and
process permissions; a denied access must be reported rather than bypassed. The optional supervised Find Units helper
is Windows-specific, so its timeout/isolation behavior should not be assumed to be identical on Linux.

## Related GitHub Issues and Verification

Related issues:

- **[Issue #151: cheats, save editing and mods](https://github.com/XiONDiGiTaL/EmblemWeave/issues/151).**
  Covers Find Units returning nothing, another cheat not working, repeated save edits
  damaging a slot, and installed mods not working. The cheat fixes and the Save Editor work
  below belong to this report.
- **[Issue #76: Find Units fails and stutters audio/visual](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76).**
  Covers the scanner returning no units and the scan stuttering the game. The unit scan and
  the name table in this page belong to this report.

The selected live checks are summarized in [the 0.1.47 release verification record](evidence/0.1.47/RELEASE_VERIFICATION.md).
The two cheat screenshots are
[the named party list](evidence/cheats/01-cheats-tab-named-party.png) and
[999 HP on every row](evidence/cheats/02-infinite-hp-999.png).

Seen in a running game: the named party list, Infinite HP at 999, the Save Editor round trip
on a copy, and the byte-identical restore. On 2026-12-26 the F1 → Cheats tab was opened on a
live Ch.4 battle (run 14, `docs/MOD_COMPATIBILITY.md`): it listed 9 units from the unit
manager's lists, 5 player (Theodora, Lilian, Lysander, Bonaventure, Tobias), 3 enemy
(Striped Wolf 1–3) and 1 neutral (Citizen, held at 999/4 HP by Infinite HP), with three of the
heroes at EXP 599/499/499 (Lv 6 / Lv 5 / Lv 5 in that one snapshot) held by the EXP
+99 switch. The walk took 0.23 ms; the game stayed
at 60.0 fps with a 26.9 ms worst frame in that window. That run also showed that the tab
called every row "player" and every list-walk row `scan`; that text is corrected in commit
`35b5dd54` and `d35b8a09` (not yet seen in a rebuilt game). Seen only in tests or a build: the other cheat
paths. Still open: the Infinite HP switch-off, Set Level 10, a hit taken with Infinite HP
on, the game loading an edited slot, and a live run of the launcher's Find units button.
None of the failed checks is claimed as fixed.

## Diagnostics

The Find Units status text reports completed/total pieces, units found,
candidates rejected, regions examined, MiB read and elapsed time.
