# Cheats

The launcher's **Cheats** page and the in-game **F10 → Quick** tab call the same
`pages::cheats::quick` function. They therefore show the same unit list,
selection and toggle state; there is no second implementation behind F10.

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
values it already changed. The runner implements data writes, pointer reads, loops, conditions, register arithmetic,
static registers and button tests. Code types it does not implement are skipped, so a code that patches the game's
instructions changes nothing in the recompiled game; the page's note says instruction patches do not work here.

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
