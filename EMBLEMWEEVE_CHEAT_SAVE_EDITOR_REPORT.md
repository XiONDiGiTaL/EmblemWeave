# EmblemWeave Cheat System and Save Editor Report

Date: 2026-12-20

This report records the implementation, tests and limits of the cheat reliability and save editor overhaul. Synthetic
tests and builds pass. No live game session or input injection was available in this environment, so in-game gameplay,
turn transition and save reload validation remain **unverified**. Nothing in this report claims live gameplay success.

## 1. Root causes identified

### Find Units and persistent cheats

1. **Rows were keyed by temporary address.** The engine table stored a unit's address and person id, but a hook offer
   for a known person at a new address was discarded as a temporary copy even when the old record no longer validated
   or had left the party list. It waited for a later full heap walk, and that walk did not run when the F1 page was
   closed because enforcement only ran in `[test] units_scan = 1`.
2. **A dropped row did not trigger enforcement rescans.** `refresh_rows` dropped invalid rows and set a signal consumed
   only by the open F1 page. With no menu open, a switched-on unit could stay on a freed address. An empty table with
   saved switches had no automatic walk either.
3. **Rescans and address reuse could lose or leak state.** The scan rebuilt the table from records but switches were not
   stored by person id, so a new session or rebuild had nothing to restore. A reused address could keep the previous
   person's maximum or switch state in some paths. The engine's persistent configuration did not exist.
4. **Production writes checked only the 0x20 block shape.** `apply_unit` in the launcher and the raw action wrapper
   checked HP/level/EXP shape, not the object header or the identity record. The engine's one-shot level actions wrote
   only the selected record, not other kept copies of the same person.
5. **The launcher had no explicit target state, custom values, conflict checks, suspension, persisted switches or unit
   search.** It could not distinguish "configured" from "target acquired and enforced", and an action conflicting with
   an active switch could be silently overwritten on the next tick.
6. **Shared and saved settings were address based.** `units.txt` carried addresses and switches, not person ids, and
   there was no `unit-config.txt`. Relaunching or relocating a unit lost its switches, and the launcher and engine had
   no shared suspension file.

### Save editor

1. `Slot::write_unit` silently clamped `exp` at 99 and a 1-byte `max_hp` at 255, so a value outside the range was
   written as a different value instead of being refused. Level, EXP, HP, stats, masteries, zero ids and unknown ids
   were not all validated before the first write.
2. `Slot::set_story` checked day 1 to 31 without calendar length, so February 31 or April 31 could be written, and the
   header reader also accepted such dates.
3. Saved unit ids were not checked against the loaded game data before staging, so a save from another version or an
   unknown id could be written without a clear refusal.
4. There was no pending-change preview listing saved and proposed values, and no search filter for the unit roster or
   convoy.
5. Several save table headers and the new cheat/save controls had no catalog entries in the nine translation catalogs.
   Some dynamic counts used untranslated `format!` text.
6. The UI did not clearly separate save-file edits from runtime enforcement or state that the save's Max HP is not
   current HP.

## 2. Find Units improvements

- Added `check_live_unit` in the launcher. It checks the 0x20 stat block, the object header (first u64 in the main
  range, self pointer at object + 0x08), and the game's identity record (nonzero person id and a `PID_` string). It
  returns the live person id, HP, level and EXP, or a typed failure: record, object or identity.
- Find units candidates, the shared poll and the unit table now require the full live check. Rows with an unknown or
  changed person id cannot be toggled or edited and show `Target unavailable` or `Failed` in the state column.
- The shared `units.txt` protocol gains an optional eighth column with the decimal person id. Older rows without it
  still parse. The engine writes the person id as well.
- Added `unit-config.txt`, keyed by person id, as the persistent switch store. The launcher reloads it once a second and
  applies saved switches to named rows. The engine reads it at most once a second, on new rows, on rescans and on live
  refresh.
- Added `suspend.txt`, keyed by process id. The launcher Suspend cheats button writes it and updates its thread. The
  engine polls it at most every 250 ms and skips persistent enforcement while suspended for its own run.
- The launcher unit table has a filter by unit name or person id and a State column derived from `unit_cheat_state`.
- Engine `keep` now rebinds a known person to a new record when the old record no longer validates or the table has left
  the party list, preserving the saved max HP and switches. If the old record still validates in the party list, the
  offer remains a copy and is ignored as before.
- Engine `refresh_rows` and `insert` clear max HP and switches when an address is reused by another person id. Path
  changes for metadata and saved configuration clear cached maps, so one run folder cannot leak state into another.
- `tick_switches` now triggers a heap walk when a kept row drops, even with both menus closed. An empty table with saved
  switches triggers a walk at most every 20 seconds.

## 3. Persistent enforcement implementation

- **Infinite HP**: continuous validated hold at 999 current HP, with a live check before each write. Switching off
  restores the real maximum HP (save maximum first, else highest seen), never 999.
- **EXP +99**: every 250 ms adds 99 EXP capped at the end of the current level. The level byte is never written by this
  switch.
- The launcher runner poll revalidates the object header, identity and expected person id on each tick. Refused writes
  increment a rejection counter shown in the page.
- The engine `cheats::tick` calls `shared_pull` and skips `fill_hp` and `tick_switches` while `units::suspended()` is
  true.
- Added `UnitAction::SetHp` and `UnitAction::SetExp` in the launcher and `set_hp`, `set_level` and `set_exp` in the
  engine. Engine level, EXP and custom HP writes require a nonzero person id on the source and update only kept
  copies whose live record reads back that same nonzero id. A copy with a zero or unreadable identity is never
  written. Engine `apply` LevelUp, SetLevel10 and ResetLevel share that multi-copy writer.
- Launcher one-shot actions use the checked path and apply to every listed copy with the selected person id.
- Added `CheatState` values Disabled, Waiting for target, Target acquired, Applying, Enforcing, Suspended, Target
  unavailable and Failed with a label and a live state function.

## 4. Cheats added or repaired

### Repaired

- Find units now rejects lookalike records without a valid object header or identity.
- Infinite HP and EXP +99 keep working across rescans and relocated records through person-id configuration.
- One-shot Restore HP, Level +1, Set Level 10 and Reset level and EXP now require checked identity and target all copies.
- Unit switches no longer inherit a previous person's state when an address is reused.
- Launcher and engine values no longer rely on a stale address being the target; a failed live check refuses the write.

### Added

- Custom current HP, custom level and custom EXP into the level in the launcher, validated to HP 0 to 999, level 1 to
  99 and EXP 0 to 99.
- Suspend cheats and Resume cheats controls in the launcher, shared with the engine through `suspend.txt`.
- Persisted switches by person id across launcher and game restarts.
- Unit search by name or person id.
- Three presets with a confirmation step: Faster progression (EXP +99 for named listed units, other switches kept),
  Player advantage (Infinite HP for named listed units, other switches kept), Turn off listed unit cheats.
- Conflict refusal:
  - Infinite HP blocks Restore HP and Set HP with a reason.
  - EXP +99 blocks Set EXP with a reason.
  - The user resolves the conflict by switching the persistent switch off; the refused action writes nothing.

### Still not implemented

Runtime custom stats, growth control, combat cheats, durability and inventory cheats, movement and extra action
cheats, gold and resource cheats, unlocks and animation speed are not implemented. The proven unit record only has
current HP, level and EXP; the game computes stats elsewhere and those fields are not verified in this block. The page
does not offer buttons for those categories and the docs do not advertise them.

## 5. Save editor corrections

- `Slot::write_unit` validates level 1 to 99, EXP into level 0 to 99, max HP 5 to 999 for width 4 or 2 and 5 to 255 for
  width 1, rejects unsupported HP widths, rejects stat values over 255, mastery values over 9999, class id 0 and zero
  item, spell or class-history ids. All validation runs before the first byte write and no input is clamped. The
  experience total is computed as `(level - 1) * 100 + exp`.
- Added `Slot::validate_unit_ids(&Ids)` and call it before staging unit writes. Class, registered class, item and spell
  ids are checked against the loaded game data maps when those maps are present. Spells use the item-id map, the same
  namespace as the parser and the editor picker. Empty maps (no RomFS loaded) skip the cross-check so unrelated edits
  are not blocked.
- Range checks for every target offset run before the first write, so a bad offset in a later field cannot leave the
  payload partly changed. The editor's Max HP field starts at 5, matching the writer and reader.
- Added `days_in_month` and `is_leap_year`. `set_story` and the header `story()` reader now reject impossible calendar
  dates such as February 29 in a common year, February 31 and April 31.
- Added `pending_changes(saved, now)` and a collapsible Pending changes panel listing saved and proposed values for
  player fields, name, story, every unit field, convoy quantities, flags and support points. The existing explicit Save
  changes confirmation and full validation remain; the panel updates from the session baseline.
- Added unit and convoy filters that match localized names, ids in hex and record or row numbers. Editing uses original
  indices so a filtered row keeps its own revert and undo identity.
- Added clear save-versus-runtime notes in the editor and docs: save changes take effect on reload, runtime cheats live
  in memory, persistent enforcement is configuration keyed by person, and the game can recalculate values.
- Preserved existing `.orig`, `.bak`, `.pre-restore`, checksum, staged-copy, read-back verification and restore
  behavior.

## 6. Localization changes

- Added catalog entries in all nine catalogs (de, es, fr, it, ja, pt, ru, tr, zh) for new cheat and save editor
  strings, including save table headers and stat names, cheat states, custom value labels, suspend/resume, presets,
  confirmation questions, pending changes, filters, counts, conflict/state notes and the save-versus-runtime note.
- Long save validation detail messages remain English source text with English fallback; this is recorded as a
  limitation.
- Character, class, item, skill and support display names still come from the player's game data and message files,
  with raw id fallback when a name is missing. Internal ids and offsets stay separate from display names.
- Catalog JSON was validated by reloading all nine files and running the i18n test suite.

## 7. Tests executed

All commands ran on Linux x64 in this workspace. Results are from this pass.

### Engine

Build:

```
ninja -C target/engine-build/nxrt-tests nxrt_tests -j2
```

Result: exit 0, executable linked.

Tests:

```
target/engine-build/nxrt-tests/nxrt_tests units
target/engine-build/nxrt-tests/nxrt_tests cheats
```

- `units`: **9 passed, 0 failed, 0 skipped**. Existing tests: rescan high-HP persistence, defeated and level-one units,
  held 999 never recorded as maximum, repeated hook offer cache. New tests: relocated person rebind keeps switches and
  max HP and updates party group, address reuse does not inherit switches and saved config reloads from disk, custom
  HP/level/EXP bounds and writes to both copies, dropped rows trigger rescan and saved switch reaches the new record,
  suspension file parsing for own and other processes.
- `cheats`: **1 passed, 0 failed** (state files are not loaded as cheat codes).

### Launcher, Rust

Build/check:

```
cargo test -p emblemweave --bin EmblemWeave --no-run
cargo check -p emblemweave --bin EmblemWeave
```

Result: both exit 0. Warnings are pre-existing warnings in other modules; no compile errors.

Focused suites (each run with `-- --test-threads=1`):

| Suite | Result |
| --- | --- |
| `cheats::tests` | 51 passed, 0 failed, 3 ignored |
| `pages::cheats::tests` | 7 passed, 0 failed |
| `savefile::tests` | 39 passed, 0 failed |
| `pages::saves::editor_tests` | 10 passed, 0 failed |
| `i18n::tests` | 9 passed, 0 failed |

The 3 ignored `cheats::tests` remain environment-dependent live-process tests that need a running game and are not
reported as passed.

### Shared-state contention follow-up (2026-12-20)

Commit `ebc07b0b` added cross-process sidecar locks, atomic replacement and newest-state merging for
`units.txt`, `unit-config.txt` and `suspend.txt`. This follow-up adds and runs contention validation:

- `target/engine-build/nxrt-tests/nxrt_tests units`: **12 passed, 0 failed, 0 skipped** (previously 9).
  The cross-process test now uses `fork`/`execv` on POSIX and `CreateProcessA` on Windows, and checks
  that no temporary file remains, that the sidecar lock files exist and that every switch and person
  survives.
- `cargo test -p emblemweave --test shared_cheats_processes`: **1 passed, 0 failed** (0.21 s). A real
  `EmblemWeave` process and a real `fefw` process run 101 rounds of concurrent shared writes with a
  midpoint handshake. The test verifies both processes exit 0, 202 shared rows and 202 saved switch
  entries survive, the engine pid is preserved, no `.tmp` file remains, all three sidecar locks exist,
  and `suspend.txt` is complete and belongs to the engine process.
- `.github/workflows/engine-windows.yml` has a `units` job that builds `nxrt_tests` with pinned
  `clang-cl` 23.1.5 and runs the Windows `units` group. It passed **12/12** on 2026-12-20 (commit
  `db1def31`, run `50693893316`), covering the Windows `LockFileEx` / `MoveFileExW` branch that
  Linux cannot compile or run. That Windows run also caught and drove the fix for an open-reader
  handle held across `MoveFileExW` in `shared_push()`, plus a test reader held open across a config
  replace.
- The Rust integration test now runs with `EW_REQUIRE_FEFW=1` in the Linux `contention` CI job using
  the `linux-native-game` stub `fefw` artifact; it passed on commit `db1def31`. On Windows,
  `cargo test -p emblemweave` compiles and runs the Rust suite, but `shared_cheats_processes`
  self-skips unless a `fefw` binary is supplied; do not treat that green run alone as Rust↔C++
  contention coverage.
- Windows atomic replaces now retry transient sharing violations for a bounded time in both the C++
  runtime and Rust launcher writers; failed shared pushes are logged instead of silently returning.
- The manual Python contention harness was also run against the built binaries and matched every Rust
  test assertion; it is a temporary validation aid and is not part of the repository.

### Shared-file ownership and test-support probes (2026-12-21)

Shared cheat-file ownership is consolidated without changing the on-disk contract:

- The workspace crate `crates/ew-cheats-shared` now owns the shared file formats, per-path
  in-process mutexes, sidecar `<file>.lock`, `<file>.tmp` atomic replacement with the 20 × 5 ms
  Windows sharing-violation retry, read/merge/write transactions, `units-meta.txt` and the scan
  request. The launcher modules in `apps/emblemweave/src/cheats.rs` are thin wrappers that keep
  their existing unit tests; direct page, playtest and suspend/meta callers use the crate.
- The native runtime's `runtime/src/cheat_files.{h,cpp}` is the single owner for the C++ side.
  `units.cpp` no longer defines its own lock/replacement helpers and no longer opens the shared
  files directly; `shared_pull`, `shared_push`, `poll_suspend`, `meta_refresh_locked`,
  `read_unit_config`, `config_set_switch_locked`, `poll_scan_request` and `set_suspended` all go
  through `cheat_files`. Both languages use `<file>.lock`, `<file>.tmp`, the same retry policy and
  per-path in-process locking, so a `units.txt` transaction that reads `unit-config.txt` cannot
  self-deadlock.
- Contention probe scaffolding is removed from `EmblemWeave` (`main.rs`) and `fefw`
  (`fefw_main.cpp`). The probes are separate test-support executables: `ew_shared_cheats_probe`
  (package binary using `ew-cheats-shared`) and `fefw_shared_cheats_probe` (CMake target with
  `EXCLUDE_FROM_ALL`, using the runtime's production `units.cpp`/`cheat_files.cpp`). They take
  `--cheats-dir` / `--ini`, `--rounds` and `--gate` arguments. The integration test uses
  `EW_FEFW_PROBE_BIN` and `EW_REQUIRE_FEFW_PROBE`; the Linux `contention` CI job builds and uploads
  both binaries and runs the test against the probe.
- Checks: `cmake --build ... --target fefw fefw_shared_cheats_probe` and `nxrt_tests units`
  (**12 passed, 0 failed, 0 skipped**); the contention test **1 passed, 0 failed**; the retained
  launcher `cheats::` unit tests and `cargo fmt --check`/`cargo check --locked --bins --tests`/
  `cargo clippy -p emblemweave -p ew-cheats-shared --bins --tests --locked -- -D clippy::suspicious
  -D clippy::perf` are recorded in `AUTONOMOUS_DEVELOPMENT_PROGRESS.md`. Windows runtime compile
  coverage comes from the existing `nxrt_tests` CI job; the Windows `fefw_shared_cheats_probe`
  executable itself was not built or run in this environment.

### Test matrix

| Feature | Build | Automated tests | In-game validation | Turn transition | Save/reload |
| --- | --- | --- | --- | --- | --- |
| Find Units | Passed | Engine and launcher tests passed | Unverified | Engine synthetic rebind/rescan tests passed; game unverified | Engine config reload test passed; game unverified |
| Infinite HP | Passed | Hold, identity, relocation, config tests passed | Unverified | Synthetic relocation test passed; game unverified | Config reload synthetic test passed; game unverified |
| Quick EXP (+99) | Passed | Cap, config reload, custom EXP tests passed | Unverified | Engine tick test passed; game unverified | Config reload synthetic test passed; game unverified |
| Infinite Movement | Not implemented | Not applicable | Unverified | Unverified | Not applicable |
| Infinite Items | Not implemented | Not applicable | Unverified | Unverified | Not applicable |
| Save Editor | Passed | 39 savefile tests and 10 editor tests passed | Unverified | Not applicable | File round-trip tests passed; game load unverified |

## 8. Actual gameplay results

No game session was started for this pass. This environment has no verified input injection or interactive game
session available, so the following were **not** observed in the game:

- Find Units after movement, combat, enemy turn, player turn, level-up, class change, deployment, map transition,
  chapter transition, save and reload, or repeated sessions.
- Infinite HP across combat and turns, or restoring real HP when switched off in game.
- EXP +99 across combat, level-up or class change.
- Custom level, EXP, current HP, presets, suspension or conflict buttons in the live UI.
- The save editor opening a real save, writing it and loading it in the game.

Earlier historical verification in `docs/evidence/CHEATS_AND_SAVE_EDITOR_VERIFICATION.md` remains the reference for
earlier live checks; it does not cover these new changes.

## 9. Performance observations

No benchmark was run, so no speedup is claimed. Code-level controls put in place:

- Shared files and suspension are polled at most every 250 ms; metadata and saved switch files at most once a second.
- Row live refresh runs once a second. No heap walk runs on a timer while rows are valid. Empty-table walks are limited
  to one per 20 seconds; dropped rows trigger one walk, and `rescan()` coalesces concurrent requests.
- A single enforcement pass touches only the kept rows (at most 128) and writes only values that differ from the
  enforced target.
- Config and shared state writes use a temporary file and rename; a malformed config line is skipped without
  discarding the rest of the file. Follow-up commit `ebc07b0b` added sidecar lock files and newest-state
  merging so the launcher and engine do not drop each other's concurrent switch changes; the contention
  tests above now cover that path.

## 10. Outstanding limitations

- No live gameplay validation of turn transitions, combat, animations, class changes, map or chapter transitions, or
  save reload in this pass.
- Runtime stat fields are not verified in the unit block, so custom stats and most of the requested cheat categories
  are absent.
- The engine hook deduplicates offers for the same person while the original remains live; duplicate copies come from
  heap scans. A copy created outside the hook and outside the scanned heap pages is not tracked.
- Suspension pauses persistent enforcement, not explicit one-shot button presses.
- The engine F1/F10 unit views do not expose the new custom-value, preset or suspend controls; the launcher page does.
  Engine F1 switch toggles now persist by person id.
- Save editor import/export of unit configurations, comparing saved values to runtime values and direct cheat-to-save
  application are not implemented.
- Some detailed save validation messages remain English only.
- A pre-existing untracked file `EmblemWeave_AppImage_Catalog_PR13993_Resolution_Report.txt` was left untouched.
- At the time of the original pass, changes were local only. Follow-up contention validation and the
  commit/push state are tracked in `AUTONOMOUS_DEVELOPMENT_PROGRESS.md`.

## 11. Recommended next steps

1. Run a real gameplay pass with input control: activate Infinite HP and EXP +99, complete a combat, advance through
   enemy and player turns, level up, change class, move to a new map and reload a save. Record results in the matrix.
2. Verify the launcher Suspend/Resume control and unit filter in a running session, and confirm that the engine F1 view
   shows the same persisted switch state after restart.
3. Open, edit and save an isolated copy of a real slot with the new pending preview and validation, then load it in the
   game.
4. If a reliable session is available, expand live tests to the remaining proposed categories only after locating and
   verifying their structures (stats, durability, inventory, movement, gold).
5. Add translated message templates for the remaining save validation details and run a visual localization pass on the
   longest labels in each language.
