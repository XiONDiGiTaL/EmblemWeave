# Cheat System

> **Read this if** you are working on cheat code or debugging cheat behaviour. For the player-facing cheat list, see [CHEATS.md](CHEATS.md).

This document describes the implemented cheat architecture in EmblemWeave: how units are identified, how references are
revalidated and rebound, how persistent switches are enforced, which cheats exist, how configuration and suspension are
stored, and what remains unverified. It does not advertise cheats that the code does not implement.

## Components

- **Launcher (`apps/emblemweave/src/cheats.rs`, `pages/cheats.rs`)**: finds units, shows the unit table, holds the
  per-person switches in the shared file, runs the background enforcement thread, writes metadata and configuration,
  and performs one-shot actions with live identity checks.
- **Engine (`engine/weavecore/runtime/src/units.cpp`, `include/nxrt/units.h`, `src/cheats.cpp`)**: keeps unit rows from
  the game's own record-copy hook and heap walks, enforces Infinite HP and EXP +99, revalidates rows, rebinds relocated
  people, rescans when rows drop, and reads the same shared files as the launcher.
- **Atmosphere code runner**: unchanged. It still runs user supplied cheat code files. This document is about the unit
  cheat system, not arbitrary code files.

## Files in the cheats folder

The folder is `cheats` beside the game's `emblemweave.ini` (normally the game run folder). All are plain text files.

| File | Owner | Format and purpose |
| --- | --- | --- |
| `units.txt` | Launcher and engine | First line `pid <game process id>`. One row per unit: `<address hex> <hp> <max_hp> <level> <exp_total> <infinite_hp 0/1> <quick_exp 0/1> [person_id decimal]`. Rows written by an older build have no person id column and still parse. A file for another process id is ignored. |
| `unit-config.txt` | Launcher and engine | Saved switches keyed by the game's person id. Comment header, then `0x%08x <infinite_hp 0/1> <quick_exp 0/1>` per person with a switch on. A person with both switches off is removed. |
| `suspend.txt` | Launcher and engine | `pid <game process id>` then `suspended <0/1>`. Suspension belongs to that run only. A different process id or a missing file means not suspended. |
| `units-meta.txt` | Launcher | Person id, save maximum HP and display name, collected from the player's saves and game data. Used by the engine to name rows and to know the real maximum HP. |
| `units-scan.txt` | Launcher request, engine consumes | Writing it asks the engine to walk the heap once. The engine polls it twice a second and removes it after starting the scan. |
| `units.txt`, `units-meta.txt`, `units-scan.txt`, `unit-config.txt`, `suspend.txt` case-insensitive names | Launcher file loader and engine code loader | These state files are skipped when loading Atmosphere code files, so they are never shown as broken cheat codes. |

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
links the next member. The engine walks the unit manager's group lists and checks each record against them. Rows are
deduped by person id against those live lists: when a person has a live group-list row, any row for that person that is
not in a live list (the record-copy hook's temporary copy, or a stale address left in `units.txt`) is replaced by the
live row or dropped, and rows that resolve to the same live record are folded into one, before `units.txt` and F1's
list are written. A hook offer for a copy resolves to the live group-list row for the same person id, so a copy offered
first cannot become the table's row. If the manager's lists are partial or not readable, the record's own list membership
is used instead. One-shot actions still write every kept copy with the same person id.

### Group-list discovery

Both sides find units by walking the game's own per-side lists in the unit manager instead of reading the heap. The
layout (live-validated on the 131072 build) is:

- `[main + 0x220A350]` is the unit manager pointer, `[manager + 0x38]` is the unit pool, and `pool + 0x87BE0` is the
  10-entry list table. Each entry is 0x18 bytes: head pointer, tail pointer and the entry's own index (0 to 9).
- Lists 0 to 8 are walked (list 9 holds free placeholders): list 0 player, lists 1 and 2 enemy, list 3 green ally,
  list 4 other NPC. A unit object sits in the pool's 250 slots of 0x8B0 bytes, `object + 0x1B8` is its list header (it
  must equal the table entry being walked), and `object + 0x1B0` links the next member. A walk stops at 64 members.
- Every member must pass the object header, stat block and identity checks above. A unit with no group list (a save copy,
  or a free slot) is never listed.

The launcher's **Find units** button calls `cheats::discover_units` in `cheats.rs`. It reads the manager, the list table
and one object per unit (about 15 KB for a nine-unit battle, a few milliseconds) and returns every unit on every walked
list with its side, list index, team marker, person id, HP, level, EXP and maximum HP. The maximum HP is the identity
record's base HP (identity + 0x1C2) plus the signed gained HP (object + 0x1D4); it is 0 when that sum is outside 1 to
999. The status line names the count per side and the walk time, for example `Found 9 unit(s): 3 player, 3 enemy, ...
walked the game's unit lists in 0.3 ms, no heap scan`. When the manager is not loaded, the table is not ready, the lists
are empty or a read fails, the button shows that reason and keeps the earlier list. The heap scan (`cheats::scan_units`,
with the supervised helper process in `scan_helper.rs`) still exists: the playtest command calls it directly and the
scanner's own tests cover it, but the Find units button does not call it.

The engine's `scan_run` also walks the same table (`walk_groups`) whenever the heap reservation is larger than 256 MiB,
that is on the real game. The full heap scan remains only for the small synthetic heaps of the unit tests. Rows carry a
source: `1` (`game`) when the game's hook offered the row, `3` (`list`) when this walk found it, `2` (`scan`) for the
heap scan. `insert()` keeps the value it is given and defaults to 2 only when none is given; `units::source_name()`
gives the label the F1 Cheats tab shows. The walk
keeps the units of every side; the list with the most save-known people is recorded only as the player's party list for
the hook's map-change signal. `read_live_roster` repeats the same walk without storing rows; it is authoritative only
when all nine entries read cleanly and every non-empty list is valid and closed. If the table is partial, callers fall
back to the record's own list header (`unit_group`).

### Side classification

The launcher's `classify_side` and the engine's `side_for_group` apply the same rule to the team marker (u32 at
`object + 0x568`) and the list index:

| Team marker | List index | Side |
| --- | --- | --- |
| 1 | any | Player (1) |
| 4 | any | Enemy (2) |
| anything else | 0 | Player (1) |
| anything else | 1 or 2 | Enemy (2) |
| anything else | 3 | Ally (3), the green allied list |
| anything else | 4 and up | Neutral (4), other NPCs |

The marker is checked first so a selected or temporary copy keeps its side in another list. On live battles the player's
party reads 1 and enemies read 4; green allied and other NPC lists read 0, so their side comes from the list index. A
selected lord read 2 while his allies read 1, so the marker alone is not a team. HP, level, address and sprite colour
are never used. A record with no list header has side Unknown (0) in the engine and is not returned by the launcher's
walk. The numbers 0 to 4 and the labels `Player`, `Enemy`, `Ally` and `Neutral` are shared: the engine prefixes a row's
name with `[Player]` and so on (`side_name`); the launcher shows the label per row (`side_label`, unknown shows `NPC`).

### Allied restore and player-only EXP

- **Restore HP works for allied rows too.** It is identity-based and not limited to the player's party: the launcher
  keeps the Restore HP button enabled for every selected row, including green allies and other NPCs; the click checks
  the person id and a known maximum and refuses without them. The maximum is the higher of the save's value (when the
  save lists the person) and the formula base HP plus gained HP, which is a true maximum for units no save lists
  (allies and enemies). The highest HP seen is the last fallback (the launcher uses it whenever it is higher). Restore
  HP only raises, never lowers, a unit above its maximum. In the engine, `restore_hp` writes every kept copy of the
  person id and has no side restriction.
- **EXP +99 and level changes are for player-controlled units only.** The allowed sides are Player and Unknown (a record
  whose side was never established is treated as the selected person's, as before). The engine enforces the rule for
  its own rows: `tick_switches` adds EXP only for rows whose side is Player or Unknown (`exp_allowed`), `walk_groups`
  clears a carried-over EXP +99 switch on any other side, and `write_level_and_exp` refuses level and EXP writes when
  the kept row for the record, or for a copy, is not on the player side ("experience and level changes apply only to
  player-controlled units"). Infinite HP has no side restriction. On the launcher the rule is a page rule: the EXP +99
  switch is shown only on player-controlled rows; any other row shows no EXP +99 control, with the reason "EXP +99 applies only to
  player-controlled units. Restore HP works for allied units." and the level and EXP buttons are greyed out with
  "Level and EXP actions apply to player-controlled units only; Restore HP is available for allied units." The Faster
  progression and Player advantage presets skip other rows; the turn-off preset still turns both switches off for
  every listed row. The launcher's background cheat thread applies the flags it is handed (and Find units inserts the
  saved `unit-config.txt` flags for the row's person id), so the thread does not check sides itself: a saved EXP +99
  flag for a person now on another side is still applied by the launcher after Find units, until the engine's walk
  clears the flag in the shared file.

## Dynamic references and turn transitions

An address is treated as a cache of the person's current record, never as the identity itself.

- **Hook offer for a known person at a new address**: if the old record still checks and the table is still in the
  party list, the offer is logged as a temporary copy and ignored. If the old object no longer checks or has left the
  party list, the row is **rebound** to the new record in place. The saved maximum HP, the saved switches for that person
  and the row's list group are carried over, and the party list head/tail and chosen group are updated. No full heap walk
  is needed for this case.
- **Address reused by another person**: when a live read shows a different person id at the same address (the title
  screen's class-showcase roster sits at the addresses the map later gives the party), the old maximum HP and both
  switches are cleared, and the refresh takes the formula maximum HP and team marker of the record it reads now. The new
  person gets only their own saved configuration, their own base+gained maximum (Theodora 34, not the 50 of the title
  unit at that address) and their live list side. The same rule runs in the hook offer, in the once-a-second refresh
  (`refresh_rows`) and in the per-frame list refresh (`list_live`), through one helper (`resolve_live_group`): it reads
  the live roster first and falls back to the record's own list header. Values from the old owner are never carried to the
  new owner.
- **Stale row detection**: `refresh_rows` re-reads each row once a second, drops records that no longer validate, and
  raises the dropped signal. `tick_switches` consumes that signal and asks for a fresh heap walk even when neither the
  launcher page nor the F1 page is open.
- **Empty table with saved switches**: when no rows are kept but `unit-config.txt` has saved switches, `tick_switches`
  asks for a walk at most every 20 seconds. This restores named cheats after loading a save without opening a menu.
- **Launcher Find units**: `discover_units` walks the unit manager's group lists; a member must pass the object header,
  stat block, list-header match, slot alignment and identity checks before it is returned with its side. The shared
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
| EXP +99 | Periodic | Adds 99 EXP every 250 ms, capped at the end of the current level (`base + 99`). It never writes the level; the game's own level-up routine moves the level. Player-controlled rows only: `tick_switches` applies it only when the row's side is Player or Unknown (`exp_allowed`), and `walk_groups` clears the flag on any other side. |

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
| Find units | Discovery | Units on every side from the unit manager's group lists (heap scan only for the tests' small heaps) | none | Group-list walk (`discover_units` in the launcher, `walk_groups` in the engine); full live check | Launcher tests (fake guest and Linux `/proc` walk) and engine tests pass; live gameplay unverified |
| Infinite HP | Unit statistics | Selected person, every kept copy | on/off | Continuous validated hold at 999, restore real max on off | Engine tests cover hold, identity refusal, relocation, config reload; full live turn/combat validation unverified |
| EXP +99 | Progression | Player-controlled person (side Player or Unknown), every kept copy | on/off | Periodic +99 capped at level end, never writes level; skipped on every other side | Engine tests cover cap, config reload, address reuse; live level-up display validation unverified |
| Restore HP | Unit statistics | Selected person, every copy (any side; allied units included) | target HP: higher of save max and base + gained formula; seen max as fallback | One-shot, refuses lowering and conflicts | Launcher logic tests; live unverified |
| Level +1 / Set level / Set Level 10 | Progression | Player-controlled person (side Player or Unknown), every copy | level 1 to 99 | One-shot write of level byte and consistent EXP total; refused on other sides | Engine and launcher tests; live level-up/stat recalculation unverified |
| Reset level and EXP | Progression | Player-controlled person (side Player or Unknown), every copy | none | One-shot level 1, EXP 0, stat gains untouched | Existing tests; live unverified |
| Set current HP | Unit statistics | Selected person, every copy | 0 to 999 | One-shot validated write, refuses when Infinite HP is on | Launcher and engine tests |
| Set EXP into level | Progression | Selected person, every copy | 0 to 99 | One-shot validated write, refuses when EXP +99 is on | Launcher and engine tests |
| Suspend / Resume | Control | Whole run | on/off | Shared per-process suspension file | Engine test covers own-process parsing and resume; launcher compiles |
| Presets | Control | Listed named units | three fixed choices | Confirm before applying; touches one switch per choice and preserves other switches | Code review; UI not exercised during validation |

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
- **Faster progression** preset turns on EXP +99 for every named listed player-controlled unit (side Player or Unknown)
  and preserves other switches; rows of other sides are skipped.
- **Player advantage** preset turns on Infinite HP for every named listed player-controlled unit and preserves other
  switches; rows of other sides are skipped.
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
  `/proc/<pid>/mem` and `/proc/<pid>/maps` on native Linux, subject to ptrace permissions. On Linux the nxrt runtime
  builds with clang and its unit tests pass (`units` and `cheats` groups), the launcher builds, and Find units
  (`discover_units`) is covered by a test that walks the unit lists of a real second process through
  `/proc/<pid>/mem`. Those checks use a guest-shaped test process, not the game; no live game session on Linux has
  been checked for cheat enforcement. The supervised scanner helper is Windows-specific; do not assume its
  cancellation and timeout guarantees apply to Linux.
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

- `target/engine-build/nxrt-tests/nxrt_tests units` (17 tests): rescan maximum persistence, defeated and level-one units,
  held 999 never treated as maximum, relocation rebind with switch and max preservation, address reuse with saved-config
  reload, address reuse that drops the old owner's formula maximum HP and list group, unit layout constants pinned to
  literals, side classification from the team marker and the list index (`side_for_group`, `side_name`), custom
  HP/level/EXP bounds and multi-copy writes, dropped-row rescan with saved switch reapplication, suspension
  file parsing for own and other processes, recent-offer cache, concurrent config-save merge, shared-push merge with a
  launcher row and saved switch, and concurrent switches across processes.
- `target/engine-build/nxrt-tests/nxrt_tests cheats` (1 test): state files are not loaded as cheat codes.
- Native Linux (`engine/weavecore/runtime/scripts/build_linux.sh --tests`, clang + CMake + Ninja): builds the runtime
  and runs the full ctest suite, including `nxrt_tests units` (17 tests) and `nxrt_tests cheats` (1 test).
- `cargo test -p emblemweave --bin EmblemWeave -- cheats::tests::classify_side`: side classification from the team
  marker first (1 Player, 4 Enemy in any list) and then the list index (0 Player, 1-2 Enemy, 3 Ally, 4 and up
  Neutral), any other marker falling back to the index, plus the shared side numbers and labels.
- `cargo test -p emblemweave --bin EmblemWeave -- cheats::tests::discover_units`: direct group-list discovery through a
  fake guest memory: lists 0, 1, 3 and 4 in link order with side, marker, group index, person id, HP, base plus gained
  maximum HP, level and EXP; skipped units with a wrong self pointer, nonzero padding, bad `PID_` string, EXP outside
  the level range, wrong list header, wrong table index or unaligned head; list 9 not walked; the error messages for a
  missing manager, missing pool, unreadable table and empty lists; and the group-list layout constants pinned to
  literal values (`MANAGER_GLOBAL` 0x710220A350, `POOL_GROUP_TABLE` 0x87BE0, `SLOT_STRIDE` 0x8B0, and the rest).
- `cargo test -p emblemweave --bin EmblemWeave cheats::tests::find_units -- --nocapture` (Linux): Find units walks the
  unit lists of a real second process through `/proc/<pid>/mem`: two player units in list 0 and one enemy in list 1,
  checked for person id, side, group index, HP, base plus gained maximum HP, level and EXP.
- `cargo test -p emblemweave --bin EmblemWeave cheats::unit_config::tests -- --test-threads=1` (includes concurrent
  switch saves across threads and processes).
- `cargo test -p emblemweave --bin EmblemWeave cheats::shared::tests -- --test-threads=1` (includes concurrent saves
  from both sides and removal of off rows).
- `cargo test -p emblemweave --bin EmblemWeave pages::cheats::tests`
- `cargo test -p emblemweave --bin EmblemWeave savefile::tests`
- `cargo test -p emblemweave --bin EmblemWeave pages::saves::editor_tests`

