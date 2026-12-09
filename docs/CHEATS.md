# Cheats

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
| Find units | Cheats page and F10 → Quick, **Find units** | `scan_helper::scan_units_supervised` → `cheats::scan_units`: heap pass, then guest range, then a fallback pass, 20 s deadline, one idle-priority worker | `fefw.exe` running; a save loaded and a map on screen; re-run after a map load | None: records are found by their shape (5 growth bytes in fives, 3 zero bytes, max HP, HP ≤ max, level 1–40, running EXP), not by a build offset | Wired. Unit-tested including the pass budget; **not verified in a live game** |
| Infinite HP | Cheats page and F10 → Quick, per-unit switch | `cheats::apply_unit` from the cheat thread: re-reads the record, writes HP = max HP | A found record that still validates; any combat state, including 0 HP | Record layout only | Wired, synthetic |
| Quick level-up | Same, per-unit switch | `apply_unit` every 250 ms: level + 1, EXP = (level − 1) × 100, stops at 40 | Found record below level 40 | `unit::MAX_LEVEL` = 40; EXP is the running total the game uses, not a bar | Wired, synthetic. Does **not** synthesize level-up stat gains |
| Max stats (99) | Same, per-unit switch | `apply_unit`: writes 99 to max HP and the eight stat bytes, lowers current HP if above 99 | Found record | `unit::MAX_STAT` = 99 (an earlier build used 200) | Wired, synthetic. One-way: switching off does not restore the old values |
| Restore HP | Cheats page and F10 → Quick, after selecting a unit | `cheats::apply_unit_action(RestoreHp)`: validate, write HP = max HP | Selected record | Record layout | Wired, synthetic |
| Set Level 10 | Same | `apply_unit_action(SetLevel(10))`: level 10, EXP 900 | Selected record | Level/EXP fields as above | Wired, synthetic |
| Reset level & EXP | Same, second click confirms | `apply_unit_action(ResetLevelAndExp)`: level 1, EXP 0 | Selected record | Record layout | Wired, synthetic. Base stats and stat gains are deliberately left alone |
| Item pickup multiplier ×2–9 | Cheats page, Party & free time | `find_item_multiplier` (convoy pattern from the newest save) then `apply_item_multiplier` every tick | Game running **and** the save loaded in game; the newest save must hold a filled convoy row | Convoy row layout from the save; item tags 0x41/0x61; one-per-slot gear ids are excluded | Wired. Every tick re-checks the convoy marker and row count and refuses writes after a save load or map change; synthetic only |
| Hold the free-time clock | Same | `find_clock_freeze` (AOB of the save's clock) then `apply_clock_freeze` every tick | A save with a clock; free time on screen | 7-byte exact match, else 6 bytes (to the minute) when the seconds byte lives elsewhere | Wired. Each tick checks the first four bytes (the date) still match before writing; synthetic only |
| Atmosphere cheat code (each `[name]`) | Cheats page, Cheat codes | `parse_codes` → `codes_to_run` → `cheats::run` (VM) at about 60 Hz while switched on | Game running | Code types 0–9, A and C. Types B, D and above are **not** implemented | Wired for the supported types. A code using an unimplemented type now shows **no switch** and names the type. A code that patches instructions still changes nothing (the game's code is compiled ahead of time) |
| Master code `{name}` | Same | Runs while any code of the same file is on | Game running | As above | Wired |
| Cheat Engine script entry | Cheats page, Cheat Engine tables | `aob_scan_parallel` over the guest range; the switch only finds addresses | Game running; the data the pattern looks for loaded | None: the pattern comes from the table | Wired. `unsupported_script` entries get no switch; a miss reports "pattern not found" |
| Cheat Engine value row | Same | Read every frame; Enter writes; **Freeze** holds the bytes the thread re-writes | Addresses found by the entry's script | Field width from the table; a Byte refuses 256 | Wired. Values, switches and freezes belong to the attached process and are dropped when it changes |
| 99 weapon durability | — | — | — | Durability layout not verified | **Not implemented** (stated on the page and here) |
| Promotion ready | — | — | — | Class eligibility and items unknown | **Not implemented** |
| Move again / movement range / combat resources | — | — | — | Moved-state and action-resource addresses unknown | **Not implemented**; the page says so |
| Cheat Engine table export | — | — | — | Would need verified addresses | **Not implemented**; user `.CT` tables load and run |

The Cheats page and the in-game menu share one implementation: F10 → Quick calls `pages::cheats::quick`, the same
function the page calls, so the unit list, selection and switches are the same state, not a second copy. The in-game menu
is drawn over the running game (`ingame.rs`), and the cheat thread keeps applying switched-on cheats while it is closed.

## Find Units

**Find units** runs the supervised scanner in `scan_helper.rs`. The scan starts
in `HEAP_RANGE` (the engine's 0x78 guest heap), uses one idle-priority worker
and 4 MiB reads, and only scans the rest of the guest range when the heap has no
valid records. Cancel and the 20-second deadline terminate the helper process,
so a blocked `ReadProcessMemory` cannot hold the launcher. Partial results are
discarded after cancel, timeout or game exit.

Each pass has its own share of the deadline (the heap gets half), so a heap that
is larger than the time left cannot use up the whole budget and leave the later
passes unrun: the guest-range and fallback passes start with the rest. A pass
that stopped early also does not mark the ground it never read as covered, so
the fallback finishes that ground instead of skipping it.

Each candidate must pass the unit-record checks: five non-zero growth bytes in
multiples of five, three zero bytes, max HP, current HP no greater than max HP,
level 1–40, and a running EXP total in the valid range. The UI shows the
record's slot, level and current/max HP, and a finished scan names the pass it
ended in plus how many candidates each check rejected: a scan that finds
nothing says which field of the layout did not match instead of only "0
records". The live record does not contain a name
or class id, so those are not invented; use the Save Editor for names and
classes. Records can move when a map loads, so press **Find units** again after
a transition.

## The in-game unit list (F1 → Cheats)

The F1 Cheats page reads units without the launcher: `nxrt::units` walks the
committed heap in a background thread, once when the page opens and again when
the last walk ended 30 seconds ago, so the rows follow the map on screen. The
rows are selectable, and four buttons act on the selected row inside the engine:
**Restore HP**, **Level +1**, **Set Level 10** and **Reset Level and EXP**. Each
press re-reads the block first, refuses a level outside 1–99, and writes only
HP (+0), level (+6) and the EXP total (+0xC); the updated row is stored and the
write is logged.

Status: on a loaded battle the walk kept 26 records, among them three with
different levels and HP (43/53, 42/48, 45/57). The same shape also matched runs
that are not units: 19 blocks of level 2 with HP 128, and four blocks around
`0x79d…`. The list is therefore wired but **not verified**: the shape check
does not yet separate units from those runs.

The page lists and gives switches to the first 40 records a scan finds. When a scan finds more, it says how many: those
beyond the first 40 are not listed, and a cheat cannot be switched on for them.

## Per-unit toggles

| Cheat | Behaviour | Verified |
| --- | --- | --- |
| Infinite HP | Holds current HP at the record's max HP every 8 ms while active; works from 0 HP. | Synthetic memory tests only; no game session in this change. |
| Quick level-up | Adds one level every 250 ms and writes the matching running EXP total, stopping at level 40. | Synthetic memory tests only. It does **not** synthesize level-up stat gains; the game's own level-up routine remains the authority. |
| Max stats (99) | Writes 99 to max HP and the eight stat bytes. If current HP was above 99 it is lowered to 99 as well, because HP above max is not a valid record; no other field is touched. | Synthetic memory tests only. |

The cheat thread stops writing when the game changes process, when a record is no longer valid, or when the toggle is switched off. Each tick re-reads the
record and refuses a stale one (counting it as a refused write) before any field is changed. It does not keep a worker
per unit or per cheat. Switching a cheat off stops holding it; it does not restore values it already wrote (Max stats
leaves the 99s in place). When the game stops, the page drops the found records and turns these switches off instead
of showing a switch that no thread is applying.

## Save editing

The Saves page's editor writes in place and refuses anything that would change
the save's shape: a payload whose length changed, a block table that was intact
before the edit and is not now, or a slot file that changed on disk after the
editor opened it (a game autosave, or a second editor) is refused with the reason
and nothing is written. Every save keeps the file it replaces, so repeated edits
stay reversible: `.orig` for the first edit of a slot, then one numbered `.bak`
per later save, listed and restorable on the Saves page.

## Selected-unit actions

Select a unit with the **Unit N** button, then use:

| Action | Behaviour |
| --- | --- |
| Restore HP | Reads the record, validates it, and writes current HP = max HP. |
| Set Level 10 | Validates the record, then writes level 10 and EXP 900 (the running total for 0 EXP into level 10). |
| Reset level & EXP | Requires a second **Confirm reset** click, then writes level 1 and EXP 0. It deliberately leaves current HP and stat gains alone. |

Reset does **not** restore per-character base stats. The live record does not
carry the character's base-stat table or a replayable level-up history, and
subtracting estimated growths would corrupt a legitimate character. A true
stat reset needs the game's base-stat data and has not been implemented.

## Cheat Engine tables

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
ticked, so it is listed **without a switch**, with the type named next to it — the same rule Cheat Engine tables already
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
Windows build is the only one that can read or write the game process. Linux
returns a disconnected result.

## Diagnostics

The Find Units status text reports completed/total pieces, units found,
candidates rejected, regions examined, MiB read and elapsed time. The detailed
measurement history and root-cause analysis are in
[FIND_UNITS_DIAGNOSTICS.md](FIND_UNITS_DIAGNOSTICS.md) and
[FIND_UNITS_HELPER.md](FIND_UNITS_HELPER.md).
