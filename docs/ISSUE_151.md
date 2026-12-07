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

Listing: <https://gamebanana.com/mods/750206> (Fire Emblem: Fortune's Weave, Other/Misc). Author: HuoLiao406 (Huoniao).
Version on the page and in the package: **1.00.05**, game update 131072.

**The package.** `fefw_hn406_mod_10005_recomp.zip`, 24,247,909 bytes,
MD5 `619d3e371d011a431abb15bc3b89ce49` (matches GameBanana's own checksum; AV state clean). It is the native
fefw-recomp build; a separate `..._emulator.zip` (MD5 `c4c58eb5c13741695779ba34a4b01ec2`) and two optional
appearance/color packs are other downloads. The archive is not committed or redistributed here; the MD5 is recorded so
the tests below are reproducible.

**What it actually is.** Not a DLL-only code mod, and not a plain RomFS mod:

```
mods/FEFW_HN406_Mod/exefs/G0.dll          3,376,640 B   exports nxmod_init and nxmod_early
mods/FEFW_HN406_Mod/exefs/G0.sites          116,984 B   @nsobid db93b0125f4850601d61c3edde012f8eb2ecfe77
                                                       640 entryhook + 4,156 inline + 643 midhook = 5,439 sites
mods/FEFW_HN406_Mod/g0-data/               24 MB       GameData, Layout, Msg (CNzh/EUde/EUen/...), plans, resources.bin
mods/FEFW_HN406_Mod/mod.json, catalog.json, resource-manifest.json, README-English.txt, source/, source/
mods/FEFW_HN406_Mod/skill-data/{experimental,fodlan}/g0-data/   optional skill packs
source/EnableRmap.cs, 可选修复/...zip                            extra top-level entries
```

Its README says to merge `mods/FEFW_HN406_Mod` into the fefw-recomp installation and that "features are configured
through the in-game Mod menu" — the menu labels and layout are the `Msg`/`Layout` files in `g0-data`, and the behaviour is
the 5,439 hooks in `G0.sites` plus `G0.dll`.

**The cause of the missing menu.** The overlay is wrapped in `g0-data/`, the game image's root folder name, not in
`romfs/`. `mods::analyse` found only `romfs` folders, so it saw this package as `exefs`-only: the installer copied
`G0.dll` and `G0.sites` (about 3.5 MB) and **dropped the entire 24 MB `g0-data` tree**, and the runtime's mod layer only
mounts `<mod>/romfs` (`services/common.cpp::find_mods`). The mod therefore installed, showed as enabled, rebuilt cleanly,
loaded its DLL — and had no data, no layout and no menu text. Two hypotheses were checked and ruled out against the
package: the build ID is not a mismatch (the mod's `@nsobid` is this dump's own `db93b0…`, the same ID this repository's
fixtures use), and the sites are not rejected (all 5,439 are 4-aligned and inside main's code, text size 0x1a452f0, so
`sites::parse`/`merged` accept every one).

**Fix.** `mods::analyse` treats a `g0-data` folder as a RomFS root, exactly like `romfs/`: the installer copies it in as
`<mod>/romfs`, which is the layout the runtime and the Mods page already understand, so no second convention is added
anywhere else. A mod folder's label is taken from the folder that holds the wrapper, so the main mod reads
"Firebird's Weave - main" rather than "… - g0-data". `mods::romfs_of` also looks for `g0-data` so a mod installed before
this rule is recognised without reinstalling. Nothing about this mod's names, addresses or menu is special-cased.

**Measured with the real package** (`mods::tests::real_firebird_package_installs_with_its_overlay`, ignored by default,
`EW_FIREBIRD_PACKAGE=<extracted archive>`): one main mod plus the two optional skill packs, **44,693,763 bytes**
installed for the main mod, `Kind::Combined`, `has_code`, `romfs = <mod>/romfs`, with `romfs/GameData/Person.bin`,
`romfs/Msg/EUen/System.msbt.zst`, `romfs/Layout/CommonMenu.arc.zst`, `romfs/plans/Common.arc.g0ap`, `exefs/G0.dll` and
`exefs/G0.sites` all present. All three replace `resources.bin`, so the installer treats them as variants: the main mod is
on and the optional skill packs come in switched off, to be turned on one at a time.

**Still not verified.** The game itself was not launched: the menu appearing, its controls and its features are
**untested**. What is verified is everything up to that point — the package installs with both halves, its `@nsobid`
matches this dump, all 5,439 sites pass the launcher's checks and are merged into the list handed to `FEFW_SITES`, and
`G0.dll` exports the `nxmod_init`/`nxmod_early` the loader requires.

## 4. What is not claimed

- **No gameplay was run.** No live `fefw.exe` session and no installed build were driven, so "Find Units finds units",
  "the quick cheats apply" and "an edited save loads in the game" are **not** verified here. They remain the reporter's
  step.
- The Find Units record layout is unchanged; if the reporter's build lays records out differently, the new reject tally in
  `launcher.log` will name the field that did not match instead of only "0 units".
- The save fixes protect against the failure modes above; they do not claim that every historical damaged slot can be
  repaired. A slot that already fails `verify()` is refused for editing, and `.orig`/`.bak` restore is the recovery path.
