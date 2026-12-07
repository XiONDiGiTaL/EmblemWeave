# Issue #151: cheats, save editing and mods

**Date:** 2026-12-07
**Report:** Find Units returns nothing, another cheat does not work, repeated save edits can make a slot unloadable, installed
mods do not work. The reporter used extracted `romfs`/`exefs` folders rather than a `.nup`, and tested the cheats in a live
battle.

Each symptom was investigated on its own; where one turned out to be a separate defect, it is fixed separately rather than
folded into a single story.

## 1. Find Units (#76)

**What the code did.** The scan has three passes: the heap (`0x78_0000_0000` up), the rest of the guest range, and a
process-wide fallback. All three shared **one** deadline, and a pass only ran at all if the previous one had not timed
out.

**Defect.** A heap pass that spent the whole deadline set `timed_out`, and the guest-range and fallback passes were then
skipped entirely. On a large heap the scanner could therefore only ever report "0 units" — the later passes, which are the
ones that read where the records were in the reporter's build, never ran. Two smaller defects went with it:

- the ground a pass queued counted as "already read" even when it stopped before reading it, so the fallback skipped the
  unread tail of an earlier pass rather than finishing it;
- a pass that spent only its own share of the budget was reported as the whole scan timing out.

**Fix.** Each pass gets its own slice (the heap gets half the deadline) and reports how much it read; the next pass starts
with the remainder of the overall deadline instead of being skipped. Only pieces actually read count as covered. `timed_out`
now means the last pass stopped at the overall deadline without finishing, which is the only case where partial results are
discarded.

**Tests.** `cheats::tests::a_heap_that_outlasts_its_share_still_lets_the_guest_pass_run` (a slow heap no longer hides a
record the guest pass can see), `cheats::tests::a_pass_that_stopped_early_does_not_cover_ground_it_never_read`, plus the
existing cancel, deadline, device-loss, heap-first, fallback-order and reject-tally tests. 43 cheat tests pass.

**Not verified:** no live `fefw.exe` session was available in this checkout, so the scan was not re-run against a battle.
The record heuristic itself (`cheats.rs::unit_reject_reason`) was not changed: the scan now reports which check rejected
its candidates (`find units: pass=…; rejected=… (level 12, EXP 3)`), which is what identifies a layout mismatch in a
reporter's log.

## 2. Save Editor (P0)

**What the code did.** `Slot::save` validated the frame with the game's own zstd decoder and both checksums, wrote a
temporary file and renamed it in. The first save of a slot kept the untouched file as `<slot>.orig`.

**Defects.** Three holes, all of which end in the same place — a slot that looks saved but is damaged, or a good save
silently replaced:

1. **No backup of the state being replaced.** `saves::keep_slot_backup` (`.bak`, `.bak1`, …) existed and is what the Saves
   page lists and restores, but the editor never called it. After the first edit, a second edit replaced the only copy of
   the previous state, so a bad second edit could only be undone by losing every edit.
2. **No check that the file on disk was still the one opened.** A game autosave, or a second editor, between opening and
   saving was overwritten with stale state, and the offsets the open editor held no longer described the file.
3. **No guard on the payload's shape.** Edits are in place by design, but nothing stopped a serialized payload from
   differing in length or from carrying a block table whose regions overlap or fall outside the payload; the game then
   follows pointers into unrelated objects.

**Fix.** `Slot::save` now (a) refuses when the bytes on disk are not the bytes the slot was opened from, (b) refuses a
payload whose length changed or whose block table was intact before the edit and is not now, and (c) keeps every file it
replaces: `.orig` for the first edit, then one numbered `.bak` per save through the existing `keep_slot_backup`. All three
refusals leave the slot and its directory untouched and say why.

**Tests.** `repeated_edits_keep_the_slot_loadable` (six edit/save/reopen cycles: checksums, native decode, length, block
table and value), `every_save_keeps_the_state_it_replaced` (the newest backup is exactly the state the last save
replaced), `an_edit_that_resizes_the_payload_is_refused`, `a_slot_changed_on_disk_is_not_overwritten`,
`block_table_damage_is_reported`. 36 savefile tests pass.

**Real data.** `real_saves_validate_and_survive_repeated_edits` (`#[ignore]`, local save folder) read all eight slots in
the account folder — including one that had already been edited (62,712 bytes vs 24,904 `.orig`) — and every one decoded,
matched both checksums, passed the game's native zstd decoder and kept a consistent 18/19-block table. Three consecutive
gold edits on a copy of that edited slot kept the payload size and block table and left three backups. That is a read-only
check of copies; **the game itself was not launched to load an edited slot.**

## 3. Mods and input format

The mod lifecycle was audited against the code paths named in the report. Discovery, enable/disable, the ExeFS patch
inspection/audit (`patches::inspect`, `apply`, `record`, `is_stale`) and the RomFS overlay identity
(`gamedata::write_romfs_overlay`) already carry the checks the brief asks for: an enabled mod is discovered from the
`mods/` folder, code patches are refused when the target build id does not match, a patch set is recorded after a successful
build so Play can tell a stale executable, and a packed `.nup` overlay is rebuilt when the package's identity changes.

Two limits matter for this report and are documented rather than guessed at:

- **Folder input.** With an extracted `romfs` folder the engine reads the folder directly (`romfs_folder_for_play`
  returns `None`), so no overlay is written and the `.written` identity markers do not apply. The "Game build" check
  compares the ExeFS module hashes against the tested dump and warns when they differ, for folder and `.nup` inputs alike.
- **The reporter's mod.** "Fire Weave Bird" was not identified; no package with that name was found in this repository or
  in the local mod folder, and no GameBanana package was assumed. Reproducing that specific failure needs the mod's name,
  link or `info.json` and the mods page's status text.

No mod-architecture change was made, so nothing here is claimed to be fixed for that package. The NxModApi/Trinity
ownership boundary (shared interfaces in Trinity, host integration in EmblemWeave) was left as it is.

## 3b. Firebird's Weave (HuoLiao406, 1.00.05)

**The package could not be obtained.** A web search and GameBanana's own search return no mod named Firebird's Weave (or
any result for "Firebird") for Fire Emblem: Fortune's Weave, and no modder page for HuoLiao406 is indexed. The package was
neither downloaded nor redistributed, and nothing here is a test result for it.

What was established from this repository and the local install instead:

- **The loader exists and is in the played binary.** `runtime/src/services/mods_dll.cpp` loads every `*.dll` in
  `<mod>/exefs`, requires `nxmod_init`, calls `nxmod_early` at load and `nxmod_init` at the first frame boundary, and
  `add_panel` is how a mod puts a tab in the overlay's Mods area. The binary the launcher plays
  (`<engine>/game-build/fefw/build/release/fefw.exe`, built 2026-12-06) contains the loader's strings; a leftover
  `play/fefw.exe` from 2026-11-15 in the data folder does **not**, but that file is not the one `engine::game_exe`
  returns, so it is not what runs.
- **A mod's hooks only run at sites the build was lifted with.** EmblemWeave merges each mod's `exefs/*.sites` into
  `main.sites` before lifting main (`sites::prepare_at` → `FEFW_SITES`), stamps the merged list beside the exe, and the
  runtime refuses (with a log line and an on-screen notice) a hook whose site this build does not have.
- **The one silent path was a build-ID mismatch.** `sites::collect_from` leaves out a `.sites` file whose `@nsobid` is not
  this dump's build ID — correct, because those addresses are at no instruction this build has — but nothing said so. A mod
  whose only site list is for another game build therefore installed, showed as enabled, rebuilt cleanly, and then had no
  hook and no menu, with no message anywhere. That is the reported shape of the failure.

**Fix.** `sites::wrong_build_for` names the site lists that were skipped for another build, and reports the mod only when
*every* list it carries is for another build (an older list beside a matching one is normal). `sites::wrong_build_note`
turns that into a sentence naming the mod, the build its sites are for and this dump's build, the Overview note shows it
(`installed_note`), and the build log records it next to the hook-site line. Tests:
`a_sites_list_for_another_build_is_reported` and `an_old_list_beside_the_matching_one_is_not_reported`; 9 site tests and
887 launcher tests pass.

**Still needed from the reporter to close this specific case:** the mod's page link or the installed folder (its `info.json`
and the names of its `exefs` files), the launcher's Mods page status for it, and the `find units`/build log excerpt. With the
package, the remaining stages — `nxmod_init` running, `add_panel` being reached, the panel appearing — can be checked one at
a time against the runtime's log lines (`<mod>/<dll>: loaded`, `<mod>: code mod started (N hooks)`).

## 4. What is not claimed

- **No gameplay was run.** No live `fefw.exe` session and no installed build were driven, so "Find Units finds units",
  "the quick cheats apply" and "an edited save loads in the game" are **not** verified here. They remain the reporter's
  step.
- The Find Units record layout is unchanged; if the reporter's build lays records out differently, the new reject tally in
  `launcher.log` will name the field that did not match instead of only "0 units".
- The save fixes protect against the failure modes above; they do not claim that every historical damaged slot can be
  repaired. A slot that already fails `verify()` is refused for editing, and `.orig`/`.bak` restore is the recovery path.
