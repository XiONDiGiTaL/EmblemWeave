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
| Max stats (99) | Writes 99 to max HP and the eight stat bytes. It never writes outside those fields. | Synthetic memory tests only. |

The cheat thread stops writing when the game changes process, when a record is
no longer valid, or when the toggle is switched off. It does not keep a worker
per unit or per cheat.

## Selected-unit actions

Select a unit with the **Unit N** button, then use:

| Action | Behaviour |
| --- | --- |
| Restore HP | Reads the record, validates it, and writes current HP = max HP. |
| Set Level 10 | Validates the record, then writes level 10 and EXP 900 (the running total for 0 EXP into level 10). |
| Reset level & EXP | Requires a second **Confirm reset** click, then writes level 1 and EXP 0 and restores HP. It deliberately leaves stat gains alone. |

Reset does **not** restore per-character base stats. The live record does not
carry the character's base-stat table or a replayable level-up history, and
subtracting estimated growths would corrupt a legitimate character. A true
stat reset needs the game's base-stat data and has not been implemented.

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
