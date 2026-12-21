# Cheat System

This document describes the implemented cheat architecture in EmblemWeave: how units are identified, how references are
revalidated and rebound, how persistent switches are enforced, which cheats exist, how configuration and suspension are
stored, and what remains unverified. It does not advertise cheats that the code does not implement.

## Components

- **Launcher (`apps/emblemweave/src/cheats.rs`, `pages/cheats.rs`)**: finds units, shows the unit table, holds the
  per-person switches in the shared file, runs the background enforcement thread, writes metadata and configuration,
  and performs one-shot actions with live identity checks.
- **Engine (`engine/fefw-recomp/runtime/src/units.cpp`, `include/nxrt/units.h`, `src/cheats.cpp`)**: keeps unit rows from
  the game's own record-copy hook and heap walks, enforces Infinite HP and EXP +99, revalidates rows, rebinds relocated
  people, rescans when rows drop, and reads the same shared files as the launcher.
- **Atmosphere code runner**: unchanged. It still runs user supplied cheat code files. This document is about the unit
  cheat system, not arbitrary code files.

## Files in the cheats folder

The folder is `cheats` beside the game's `fefw.ini` (normally the game run folder). All are plain text files.

| File | Owner | Format and purpose |
| --- | --- | --- |
| `units.txt` | Launcher and engine | First line `pid <game process id>`. One row per unit: `<address hex> <hp> <max_hp> <level> <exp_total> <infinite_hp 0/1> <quick_exp 0/1> [person_id decimal]`. Rows written by an older build have no person id column and still parse. A file for another process id is ignored. |
| `unit-config.txt` | Launcher and engine | Saved switches keyed by the game's person id. Comment header, then `0x%08x <infinite_hp 0/1> <quick_exp 0/1>` per person with a switch on. A person with both switches off is removed. |
| `suspend.txt` | Launcher and engine | `pid <game process id>` then `suspended <0/1>`. Suspension belongs to that run only. A different process id or a missing file means not suspended. |
| `units-meta.txt` | Launcher | Person id, save maximum HP and display name, collected from the player's saves and game data. Used by the engine to name rows and to know the real maximum HP. |
| `units-scan.txt` | Launcher request, engine consumes | Writing it asks the engine to walk the heap once. The engine polls it twice a second and removes it after starting the scan. |
| `units-meta.txt`, `unit-config.txt`, `suspend.txt`, `units.txt` case-insensitive names | Launcher file loader | These state files are skipped when loading Atmosphere code files, so they are never shown as broken cheat codes. |

While a save is in progress, the writer holds an empty sidecar lock file (`units.txt.lock`, `unit-config.txt.lock`, or
`suspend.txt.lock`). The operating system releases the lock if the process exits. Each target file is replaced in one step
through a temp file. `unit-config.txt` and `units.txt` are read and merged before the new text is written; `suspend.txt`
and `units-meta.txt` are single-writer state files replaced in one step. Named switches in `units.txt` are reconciled
from `unit-config.txt`, so a toggle saved on one side cannot be overwritten by a stale save from the other side.

Configuration is deliberately separate from runtime state. A saved switch in `unit-config.txt` says what should be
enforced when that person is found; it does not mean the target is currently acquired, and the UI shows the actual state.

## Unit identification

A unit record is the 0x20 byte stat block at `object + 0x1EC`. It contains current HP (u32 at `+0x00`), level (one byte
at `+0x06`, the byte at `+0x07` belongs to the game), and the running EXP total (u32 at `+0x0C`, equal to
`(level - 1) * 100 + exp_into_level`). The record checks match the engine: padding zero, HP at most 999, level 1 to 99,
and the EXP total inside the level range.

That shape alone is not an identity. Every cheat read and write in the production paths also checks:

1. **Object header**: at `record - 0x1EC`, the first u64 points inside the main range (`0x71_0000_0000` to
   `0x71_0200_0000`) and the u64 at `+0x08` is the object's own address.
2. **Identity record**: the pointer at `object + 0x188` must be readable, its u32 at `+0x00` must be a nonzero person
   id, and its pointer at `+0x08` must point to a string starting with `PID_`.
3. **Expected person**: when a row already knows its person id, the live person id must still equal it.

The stable key is the game's **person id**. Display names are not used to identify units. Coordinates, HP, level, slot
order and address proximity are not identities. A record that fails a check is rejected, never written.

The launcher's `check_live_unit` implements steps 1 and 2 and returns the live person id, HP, level and EXP. The engine's
`read_block` plus its identity check implements the same rules and names a row from the save and message data only when
the identity has checked. The person id is also added to the shared row so both sides can compare intent with the live
record.

### Copies and the party list

Player units on a map share a linked list: object `+0x1B8` points to the list header (head, tail), and object `+0x1B0`
links the next member. The engine uses the list with the most save-known people to select the party. Temporary copies,
such as the level-up screen's copy, are not kept while the original record still checks and remains in the party list.
A heap scan can keep both copies if both are in the scanned list, and one-shot actions write every kept copy with the
same person id.

## Dynamic references and turn transitions

An address is treated as a cache of the person's current record, never as the identity itself.

- **Hook offer for a known person at a new address**: if the old record still checks and the table is still in the
  party list, the offer is logged as a temporary copy and ignored. If the old object no longer checks or has left the
  party list, the row is **rebound** to the new record in place. The saved maximum HP, the saved switches for that person
  and the row's list group are carried over, and the party list head/tail and chosen group are updated. No full heap walk
  is needed for this case.
- **Address reused by another person**: when a live read shows a different person id at the same address, the old
  maximum HP and both switches are cleared. The new person gets only their own saved configuration. Values from the old
  owner are never carried to the new owner.
- **Stale row detection**: `refresh_rows` re-reads each row once a second, drops records that no longer validate, and
  raises the dropped signal. `tick_switches` consumes that signal and asks for a fresh heap walk even when neither the
  launcher page nor the F1 page is open.
- **Empty table with saved switches**: when no rows are kept but `unit-config.txt` has saved switches, `tick_switches`
  asks for a walk at most every 20 seconds. This restores named cheats after loading a save without opening a menu.
- **Launcher Find units**: candidates are filtered with the full live check, not only the 0x20 record shape. The shared
  poll validates rows against the expected person id. A row whose live identity differs is ignored and its switch state
  is not trusted.
- **One-shot actions**: every action re-reads the record, object header and person id before the first write. Level and
  EXP actions target every listed copy with the same person id, and each copy is re-checked before it is written. A
  stale row is refused rather than written under another character.

Turn transitions, combat, level-up copies, class changes and map changes are handled by the rules above: the game may
move or rebuild the record, and the next hook offer, live refresh or heap walk resolves the person again. This behavior
is covered by synthetic engine tests; it has not been validated in a live gameplay session in this work.

## Persistent enforcement

| Switch | Enforcement | Details |
| --- | --- | --- |
| Infinite HP | Continuous hold | Every enforcement tick writes 999 current HP to each protected record that is below 999. The game still applies damage first; this is damage correction, not immunity, and a single hit of 999 or more can still defeat the unit. Switching it off restores the real maximum HP when known (save maximum, otherwise highest HP seen before the hold); 999 is never treated as a maximum. |
| EXP +99 | Periodic | Adds 99 EXP every 250 ms, capped at the end of the current level (`base + 99`). It never writes the level; the game's own level-up routine moves the level. |

The launcher thread and the engine both run their enforcement only after a live check. A refused write increments the
rejection counter; the launcher reports how many live writes were refused instead of pretending the switch still works.
The engine logs the held and gained counts when they change.

Suspension is a global runtime pause for persistent enforcement. The launcher writes `suspend.txt` and sets its own
thread's suspended flag. The engine polls the same file every 250 ms; `cheats::tick` skips `fill_hp` and
`tick_switches` while the file says suspended for its own process id. Saved switches, unit rows and targets remain in
memory and on disk, so resuming continues with the same settings. One-shot buttons still call their explicit action;
suspension is about automatic enforcement.

### Cheat states

`unit_cheat_state` derives a state for each row from the live record and the configured switches:

| State | Meaning |
| --- | --- |
| Disabled | Both switches are off. |
| Suspended | A switch is on, but suspension is active. |
| Target unavailable | A switch is on and the live record or identity is not currently available. |
| Failed | The live check failed after the target had been acquired, or a write was refused. |
| Applying | The target is valid and at least one enabled value is below its enforced target (HP below 999 or EXP below the level cap). |
| Enforcing | The target is valid and all enabled values already meet their enforced target. |

The launcher table shows this state in a separate column from the switch. Toggling a switch fails closed when the row has
no checked person id.

## Supported cheats and metadata

Category, target, parameters and enforcement strategy for the implemented cheats:

| Cheat | Category | Target | Parameters | Strategy | Verification |
| --- | --- | --- | --- | --- | --- |
| Find units | Discovery | Player party rows from hook and heap scan | none | Hook offers plus heap walk; full live check | Launcher and engine tests pass; live gameplay unverified in this pass |
| Infinite HP | Unit statistics | Selected person, every kept copy | on/off | Continuous validated hold at 999, restore real max on off | Engine tests cover hold, identity refusal, relocation, config reload; full live turn/combat validation unverified |
| EXP +99 | Progression | Selected person, every kept copy | on/off | Periodic +99 capped at level end, never writes level | Engine tests cover cap, config reload, address reuse; live level-up display validation unverified |
| Restore HP | Unit statistics | Selected person, every copy | target HP from save or seen max | One-shot, refuses lowering and conflicts | Launcher logic tests; live unverified |
| Level +1 / Set level / Set Level 10 | Progression | Selected person, every copy | level 1 to 99 | One-shot write of level byte and consistent EXP total | Engine and launcher tests; live level-up/stat recalculation unverified |
| Reset level and EXP | Progression | Selected person, every copy | none | One-shot level 1, EXP 0, stat gains untouched | Existing tests; live unverified |
| Set current HP | Unit statistics | Selected person, every copy | 0 to 999 | One-shot validated write, refuses when Infinite HP is on | Launcher and engine tests |
| Set EXP into level | Progression | Selected person, every copy | 0 to 99 | One-shot validated write, refuses when EXP +99 is on | Launcher and engine tests |
| Suspend / Resume | Control | Whole run | on/off | Shared per-process suspension file | Engine test covers own-process parsing and resume; launcher compiles |
| Presets | Control | Listed named units | three fixed choices | Confirm before applying; touches one switch per choice and preserves other switches | Code review; UI not run in this pass |

Explicitly **not implemented**: custom runtime stats (Strength, Magic, Skill, Speed, Luck, Defense, Resistance,
Movement, constitution, proficiency), growth control, combat cheats (guaranteed hit, critical, survival, one-hit defeat,
damage modifiers), durability and inventory cheats, movement or extra action cheats, gold or resource cheats, and
unlock or animation speed cheats. The proven runtime record exposes current HP, level and EXP only; the game computes
stats elsewhere and those fields are not verified in this block. The page states this instead of offering buttons that
guess. Custom stat or growth fields are therefore not advertised as functional.

The "unit can move again" option remains unavailable because the moved flag's location has not been verified.

## Configuration, presets and conflicts

- `unit-config.txt` stores per-person switches across launcher and game restarts. On the launcher, a row's switches are
  loaded from this file for the row's live person id. On the engine, named rows read the same file, including when a
  person is first found by a new heap walk.
- **Faster progression** preset turns on EXP +99 for every named listed unit and preserves other switches.
- **Player advantage** preset turns on Infinite HP for every named listed unit and preserves other switches.
- **Turn off listed unit cheats** turns both switches off for the listed units.
- Every preset asks for a second press (`Confirm preset`) and lists what it will change. It does not touch unnamed rows or
  persons not currently listed.
- Ranges: current HP 0 to 999, level 1 to 99, EXP into the level 0 to 99, and EXP total is computed from the level so
  the pair stays a valid record. Invalid values are refused before a write.
- Conflicts are detected and refused with a reason:
  - Infinite HP with **Restore HP** or **Set HP**: the next hold tick would overwrite the value, so the user must switch
    Infinite HP off first.
  - EXP +99 with **Set EXP**: the next tick would add 99 on top of the custom value, so the user must switch EXP +99
    off first.
  - Switching a conflicting persistent switch off is the deterministic resolution; the refused action writes nothing
    and leaves the previous configuration intact.
- Level actions do not conflict with EXP +99 because changing the level also recalculates the EXP total to the start of
  the new level, which is a valid state for the periodic cap.

## UI summary

The Cheats page and the in-game F10 Quick tab share `pages::cheats::quick`. The unit panel provides:

- Find units (or Look for units again) and the scan diagnostics.
- A filter by unit name or person id.
- A table with unit, level, current HP, EXP total, state and the two switch columns.
- Suspend cheats / Resume cheats with a visible suspended warning.
- Selected-unit one-shot actions: Restore HP, Level +1, Set Level 10, Reset level and EXP, plus custom current HP,
  level and EXP controls.
- Preset buttons with confirmation.
- Persisted switches and a clear error line if the config or shared file cannot be written.

The engine F1 and F10 views read the same shared state and config. Their older row actions still exist; they now use the
persisted per-person switches and full live checks. The launcher is the interface that exposes suspension, presets and
custom values.

## Performance and stability

- No full heap walk runs on a timer while rows are valid. A walk is requested by the launcher, by a dropped row, by a
  detected map change, or by the empty-table saved-config retry (at most once per 20 seconds).
- The engine reads the shared units file and suspension file at most every 250 ms. Saved switches and name metadata are
  read at most once per second. Row live refresh runs once per second. The hold and EXP routines touch only kept records,
  at most 128.
- All memory access goes through the existing heap page table checks and the runtime's guarded read/write path. No
  arbitrary memory scanning is used as a substitute for the record layout and identity checks.
- Config, shared-state and suspension access uses the shared cheat-file helper on the engine side and the matching
  Rust shared-file implementation in the launcher. Operations take a sidecar file lock, read and merge the newest
  file, and replace it through a temporary file. This prevents launcher/engine updates from silently overwriting one
  another; malformed input is handled at the affected line or record.

## Known limitations

- **Live gameplay coverage is limited, not absent**: the 0.1.47 Windows release verification includes selected live
  checks for Infinite HP restoration and level-action input/write behavior (see
  [release verification](evidence/0.1.47/RELEASE_VERIFICATION.md)). Those checks do not establish complete behavior
  across turns, combat, animations, class changes, map and chapter transitions, save reload or every current code path.
  The latest shared-file refactor is covered by automated tests; it has not been represented as a full live gameplay pass.
- **Linux process access is implemented, but Linux cheat gameplay is not yet validated.** The launcher uses
  `/proc/<pid>/mem` and `/proc/<pid>/maps` on native Linux, subject to ptrace permissions. The supervised scanner helper
  is Windows-specific; do not assume its cancellation and timeout guarantees apply to Linux.
- **Runtime stat fields are not verified** in the unit record, so custom stats and most of the proposed categories are
  intentionally absent.
- **The engine hook keeps one row per person while the original remains live**; duplicate copies come from heap walks.
  A copy created solely by a game API that never offers through the hook and is outside the walk is not tracked.
- **Suspend is enforced for persistent switches**, not for explicit one-shot button presses.
- **F1/F10 engine views do not expose the new custom-value or preset controls**; the launcher page does.
- **Class and save-driven max HP changes**: the engine refreshes metadata at most once per second; a very recent save
  maximum update can take up to that interval to raise the remembered maximum.
- **Fully localized validation details**: new UI labels and messages have catalog entries in all nine languages, but
  some deeply formatted save validation detail strings remain English source text with English fallback.

## Test coverage

Run from the repository root:

- `target/engine-build/nxrt-tests/nxrt_tests units` (12 tests): rescan maximum persistence, defeated and level-one units,
  held 999 never treated as maximum, relocation rebind with switch and max preservation, address reuse with saved-config
  reload, custom HP/level/EXP bounds and multi-copy writes, dropped-row rescan with saved switch reapplication, suspension
  file parsing for own and other processes, recent-offer cache, concurrent config-save merge, shared-push merge with a
  launcher row and saved switch, and concurrent switches across processes.
- `target/engine-build/nxrt-tests/nxrt_tests cheats` (1 test): state files are not loaded as cheat codes.
- `cargo test -p emblemweave --bin EmblemWeave cheats::unit_config::tests -- --test-threads=1` (includes concurrent
  switch saves across threads and processes).
- `cargo test -p emblemweave --bin EmblemWeave cheats::shared::tests -- --test-threads=1` (includes concurrent saves
  from both sides and removal of off rows).
- `cargo test -p emblemweave --bin EmblemWeave pages::cheats::tests`
- `cargo test -p emblemweave --bin EmblemWeave savefile::tests`
- `cargo test -p emblemweave --bin EmblemWeave pages::saves::editor_tests`

