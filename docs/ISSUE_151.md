
# Issue #151: cheats, save editing and mods

**Status date:** 2026-12-07 (a native Linux run on 2026-12-14 changed none of it, see the last section)  
**Related issue:** [#76 – Find Units fails and stutters audio/visual](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76)

**Reported symptoms:** Find Units returns no units, another cheat does not work, repeated save edits can make a slot unloadable, and installed mods do not work. The reporter used extracted `romfs`/`exefs` folders rather than a `.nup`, and tested the cheats during a live battle.

This document records the investigation and code-level fixes completed so far. It deliberately separates source-level evidence from installed-build and live-gameplay verification. A passing unit test, successful build, completed memory scan, or successful mod installation is not proof that the corresponding feature works in-game.

## 0. The 2026-12-14 native Linux run

A native Linux engine built and ran on the test machine on 2026-12-14
([evidence](evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md)). It does not close either issue and is recorded here so
nobody reads that run as verification:

* the launcher's `--play` probe wrote and restored one guest value (42 → 999 → 42) in the live process, which proves the
  write-and-restore path and nothing about a cheat row's effect;
* Find Units was never opened, because the machine has no way to inject input;
* the run logged one `AudioRenderer: slow DSP frame: 29.2 ms` line at start and no repeat over 120 s, which is not the
  reported stutter;
* a Windows code-mod DLL cannot load into the native Linux runtime at all, so the "mods do not work" part of the report
  has a separate, documented cause on that platform.

## 1. Find Units (#76)

**Original behavior.** The scan has three passes: the heap (`0x78_0000_0000` up), the rest of the guest range, and a process-wide fallback. All three shared one deadline, and a pass only ran if the previous pass had not timed out.

**Defect.** A heap pass that spent the whole deadline set `timed_out`, causing the guest-range and fallback passes to be skipped. On a large heap, the scanner could therefore report zero units even when later passes could read the records in the reporter's build. Two additional defects compounded this:

- The ground a pass queued counted as "already read" even when the pass stopped before reading it. The fallback could consequently skip the unread tail of an earlier pass.
- A pass that spent only its own time slice was reported as though the entire scan had timed out.

**Source-level fix.** Each pass now receives its own time slice (the heap receives half the deadline) and reports how much memory it actually read. The next pass starts with the remaining overall deadline rather than being skipped. Only pieces actually read count as covered. `timed_out` now means the final pass reached the overall deadline without finishing, which is the condition under which partial results are discarded.

**Automated tests.** The following regression tests were added:

- `cheats::tests::a_heap_that_outlasts_its_share_still_lets_the_guest_pass_run`
- `cheats::tests::a_pass_that_stopped_early_does_not_cover_ground_it_never_read`

The existing cancellation, deadline, device-loss, heap-first, fallback-order, and reject-tally tests were also run. **43 cheat tests passed** in the recorded test run.

**Diagnostics.** The unit-record heuristic (`cheats.rs::unit_reject_reason`) was not changed by this fix. The scan now reports which checks rejected candidates, for example `find units: pass=…; rejected=… (level 12, EXP 3)`. This should help distinguish a scan-coverage problem from a unit-layout or candidate-validation mismatch.

**Still requires live verification.** The time-slicing fix addresses a scan-control-flow defect, but does not establish that the current game build's unit-record layout is correctly identified or that the cheat's intended gameplay effect is applied. The installed application must be tested against a real battle map. See Section 4.

## 2. Save Editor (P0)

**Original behavior.** `Slot::save` validated the frame with the game's zstd decoder and both checksums, wrote a temporary file, and renamed it into place. The first save of a slot retained the untouched file as `<slot>.orig`.

**Defects.** Three gaps could leave a slot damaged or silently replace a good save:

1. **No backup of the state being replaced.** `saves::keep_slot_backup` (`.bak`, `.bak1`, …) existed and was used by the Saves page, but the editor did not call it. After the first edit, a second edit replaced the previous edited state, so a bad second edit could only be undone by losing intervening edits.
2. **No check that the file on disk was still the one opened.** A game autosave or another editor operating between open and save could be overwritten with stale state, even though the offsets held by the open editor no longer described the current file.
3. **No guard on the payload's shape.** Edits are in place by design, but the editor did not prevent a serialized payload from changing length or carrying a block table whose regions overlap or fall outside the payload.

**Source-level fix.** `Slot::save` now:

- Refuses to save if the bytes on disk differ from the bytes the editor opened.
- Refuses a payload whose length changed, or whose previously valid block table is no longer valid after the edit.
- Preserves every replaced state: `.orig` for the first edit, followed by a numbered `.bak` for each subsequent save through `keep_slot_backup`.

Each refusal leaves the slot and its directory untouched and reports the reason.

**Automated tests.** The recorded test run passed **36 savefile tests**, including:

- `repeated_edits_keep_the_slot_loadable` — six edit/save/reopen cycles checking checksums, native decode, length, block table, and edited value.
- `every_save_keeps_the_state_it_replaced` — verifies the newest backup is exactly the state replaced by the last save.
- `an_edit_that_resizes_the_payload_is_refused`
- `a_slot_changed_on_disk_is_not_overwritten`
- `block_table_damage_is_reported`

**Real-save inspection.** The ignored test `real_saves_validate_and_survive_repeated_edits` (`#[ignore]`, local save folder) read all eight slots in the inspected account folder. This included a previously edited slot (62,712 bytes versus 24,904 bytes for its `.orig`). Every inspected slot decoded, matched both checksums, passed the game's native zstd decoder, and had a consistent 18/19-block table. Three consecutive gold edits on a copy of the already-edited slot preserved payload size and block-table structure and produced three backups.

This was a read-only inspection of copies. **The game was not launched to load an edited slot.** It does not establish that every historical damaged save can be repaired.

## 3. Mods and input format

The mod lifecycle was audited against the code paths relevant to the report. Discovery, enable/disable, ExeFS patch inspection/audit (`patches::inspect`, `apply`, `record`, `is_stale`), and RomFS overlay identity (`gamedata::write_romfs_overlay`) already contain several relevant checks:

- Enabled mods are discovered from the `mods/` folder.
- Code patches are refused when the target build ID does not match.
- A successful build records the patch set so Play can identify a stale executable.
- A packed `.nup` overlay is rebuilt when the package identity changes.

**Extracted-folder input.** With an extracted `romfs` folder, the engine reads the folder directly (`romfs_folder_for_play` returns `None`), so no overlay is written and the `.written` identity markers do not apply. The "Game build" check compares ExeFS module hashes against the tested dump and warns when they differ, for both folder and `.nup` inputs.

### 3.1 Firebird's Weave (HuoLiao406, 1.00.05)

**Listing:** [GameBanana – Firebird's Weave](https://gamebanana.com/mods/750206)  
**Author:** HuoLiao406 (Huoniao)  
**Reported/package version:** 1.00.05  
**Game update recorded in package:** 131072

The reporter later identified the mod as **Firebird's Weave**, correcting the earlier informal description "Fire Weave Bird".

**Package inspected.** `fefw_hn406_mod_10005_recomp.zip`, 24,247,909 bytes, MD5 `619d3e371d011a431abb15bc3b89ce49` (matching the GameBanana checksum). The archive is not committed or redistributed in this repository. A separate `..._emulator.zip` (MD5 `c4c58eb5c13741695779ba34a4b01ec2`) and two optional appearance/color packs are separate downloads.

**Package structure.** This is a native fefw-recomp mod. It is neither a DLL-only code mod nor a plain RomFS mod:

```text
mods/FEFW_HN406_Mod/exefs/G0.dll
    3,376,640 bytes; exports nxmod_init and nxmod_early

mods/FEFW_HN406_Mod/exefs/G0.sites
    116,984 bytes
    @nsobid db93b0125f4850601d61c3edde012f8eb2ecfe77
    640 entryhook + 4,156 inline + 643 midhook = 5,439 sites

mods/FEFW_HN406_Mod/g0-data/
    approximately 24 MB
    GameData, Layout, Msg (CNzh/EUde/EUen/...), plans, resources.bin

mods/FEFW_HN406_Mod/mod.json
mods/FEFW_HN406_Mod/catalog.json
mods/FEFW_HN406_Mod/resource-manifest.json
mods/FEFW_HN406_Mod/README-English.txt
mods/FEFW_HN406_Mod/source/

mods/FEFW_HN406_Mod/skill-data/{experimental,fodlan}/g0-data/
    optional skill packs
```

The mod README says to merge `mods/FEFW_HN406_Mod` into the fefw-recomp installation and that features are configured through the in-game Mod menu. The menu labels/layout are supplied by the `Msg` and `Layout` files in `g0-data`; behavior is implemented by the 5,439 hooks in `G0.sites` and `G0.dll`.

**Root cause of the missing menu.** The overlay is packaged in a `g0-data/` directory, named after the game image's root folder, rather than in a `romfs/` directory. `mods::analyze` originally recognized only `romfs` folders. It therefore treated this package as ExeFS-only. The installer copied `G0.dll` and `G0.sites` (approximately 3.5 MB) but dropped the entire approximately 24 MB `g0-data` tree. The runtime mod layer only mounted `<mod>/romfs` (`services/common.cpp::find_mods`). Consequently, the mod could appear installed and enabled, rebuild successfully, and load its DLL while still lacking the data, layout, and menu text needed for the in-game menu.

Two alternative explanations were checked against the inspected package and dump:

- **Build-ID mismatch:** not supported by the inspected data. The mod's `@nsobid` matches this dump's `db93b0…` ID, which is also used by this repository's fixtures.
- **Rejected hook sites:** not supported by the parser checks. All 5,439 sites are 4-byte aligned and within main's code range (text size `0x1a452f0`), and `sites::parse`/`merged` accepted them.

**Source-level fix.** `mods::analyze` now treats `g0-data` as a RomFS root, like `romfs`. The installer copies it into `<mod>/romfs`, which is the layout already understood by the runtime and Mods page. The mod folder label is taken from the folder containing the wrapper, so the main mod is labeled "Firebird's Weave - main", not "... - g0-data". `mods::romfs_of` also recognizes `g0-data`, allowing an installation created before this rule to be recognized without reinstalling. No mod-specific names, addresses, or menu behavior are hardcoded.

**Real-package installation test.** The ignored test `mods::tests::real_firebird_package_installs_with_its_overlay` (`EW_FIREBIRD_PACKAGE=<extracted archive>`) was run against the real package. It installed the main mod and two optional skill packs. The main mod installation measured 44,693,763 bytes and was classified as `Kind::Combined`, with `has_code` and `romfs = <mod>/romfs`. The test verified the presence of:

- `romfs/GameData/Person.bin`
- `romfs/Msg/EUen/System.msbt.zst`
- `romfs/Layout/CommonMenu.arc.zst`
- `romfs/plans/Common.arc.g0ap`
- `exefs/G0.dll`
- `exefs/G0.sites`

All three packages replace `resources.bin`, so the installer treats them as variants. The main mod is enabled and the optional skill packs are initially disabled; they should be enabled one at a time.

**Mods report.** The runtime now writes `fefw.mods.json` beside `fefw.log` (`docs/MOD_INSTALL.md`), and the Mods page reads it. After a launch it names this mod's DLL with its hook counts, panels and missing sites, so a menu that still fails can be traced to the mod's own hooks rather than to a missing install or a stale build.

**Still requires in-game verification.** The game was not launched for this package test. The menu appearing, its controls, and its features remain untested. The verified boundary is package inspection and installation: both halves are present, the inspected `@nsobid` matches the dump, all 5,439 sites pass the launcher's checks and are merged into the list passed to `FEFW_SITES`, and `G0.dll` exports the `nxmod_init`/`nxmod_early` symbols required by the loader.

## 4. Installed build and live gameplay validation

This section tracks the remaining end-to-end verification. The current source-level fixes must be validated in the actual installed application, not inferred from development builds or automated tests.

### 4.1 Deploy the latest verified changes

The installed application at `D:\EmblemWeave` must be brought up to date with the latest verified EmblemWeave source changes before gameplay testing.

Record:

- Development repository commit and working-tree state used for the build.
- Installed application revision/build identity before deployment, if available.
- Installed application revision/build identity after deployment.
- Build and deployment results.
- Confirmation that the installed executable and engine files are the intended versions.
- Confirmation that the application launches.

Deployment must be targeted and preserve existing user data, including saves, backups, mods, Photo Studio, configurations, game data, custom paths, logs, and preferences. Do not wholesale replace the installation directory or delete existing data.

### 4.2 Theodora save: controlled gameplay fixture

Use the existing Theodora save, which is expected to load to the **Battle Preparations** screen.

Before testing:

1. Locate and positively identify the Theodora save and the correct slot.
2. Record its original file size, timestamp, and cryptographic hash.
3. Make and verify a separate test copy.
4. Ensure the game is configured to load the test copy, not the original.
5. Load the test copy and confirm that it reaches Battle Preparations and shows the expected battle and units.

Do not edit, overwrite, or experiment on the only original save. If the expected save cannot be identified or does not reach Battle Preparations, stop and investigate without modifying the original.

### 4.3 Live Find Units test

From the verified Battle Preparations screen, start the battle using the test copy. Wait for the battle map to initialize and confirm that real units are present.

Open the F1 cheats interface and execute Find Units through the actual in-game UI. Record the full operation and its results.

The test must distinguish these separate outcomes:

1. The scan started.
2. The scan completed.
3. Units were identified.
4. The returned results correspond to actual units on the current battle map.
5. The intended cheat operation was applied to those units.
6. The advertised effect was directly observed in gameplay.

A completed scan that returns zero units is not a successful test. A nonzero result is not sufficient unless the results correspond to real units. Finding units is not sufficient unless the cheat's intended effect is applied and observed.

If the scan returns zero, preserve the scan diagnostics, including pass coverage, reject tallies, candidate counts, and timeout/cancellation state. Determine whether the remaining failure is scan coverage, record-layout detection, result mapping, or the application stage.

### 4.4 Related cheats and stability

Identify and test the other cheats that depend on Find Units or its results. For each, record the advertised behavior, whether it was activated, whether it obtained valid unit data, whether its effect was applied, and whether that effect was visible in gameplay.

During testing, monitor scan duration, CPU and memory usage, frame time, audio, UI responsiveness, worker activity, cancellation, and game stability. Specifically check for the audio/visual stuttering originally reported in issue #76.

Run the relevant automated regression suites against the current source after any fixes. Report exact test names and results. Do not claim a test passed if it was not run.

### 4.5 Save integrity after testing

After gameplay testing:

- Verify the original Theodora save hash still matches the pre-test hash.
- Keep the test copy separate from the original.
- Record whether the game modified the test copy during normal gameplay.
- Do not copy the test save over the original.
- Confirm the installed application still launches.

### 4.6 Runtime verification status

**Pending until supported by an actual test report.** No result is recorded here yet confirming that the latest application has been deployed to `D:\EmblemWeave`, that the Theodora test save reached Battle Preparations, that a battle map was entered, or that Find Units identified real units and applied its intended effect.

Update this subsection only with observed results and reproducible evidence. If any step cannot be completed, record the exact blocker and leave the corresponding result unverified.

## 5. What is and is not established

### Established by the recorded source-level and automated tests

- The Find Units scanner's shared-deadline/pass-coverage defects were fixed and 43 cheat tests passed in the recorded run.
- Save Editor stale-file, payload-shape, and backup gaps were fixed and 36 savefile tests passed in the recorded run.
- Eight local save slots passed the recorded read-only validation; repeated edits were performed on a copy, not on the original files.
- Firebird's Weave was identified from its GameBanana listing and its real package was inspected.
- The Firebird package's `g0-data` overlay omission was identified and fixed in the installer.
- The real-package installation test verified the expected combined ExeFS/RomFS installation layout and files.

### Not established until live testing is completed

- That Find Units identifies real units in the current installed game build.
- That Find Units applies its intended effect to those units.
- That other cheats work in live gameplay.
- That the Save Editor can edit a save and have the game successfully load the edited save.
- That Firebird's Weave displays its in-game Mod menu or that its hooks and features function during gameplay.
- That the latest source changes have been deployed correctly to `D:\EmblemWeave`.
- That the Theodora save loads to Battle Preparations and can enter a battle map in the installed build.

The save protections address the identified failure modes; they do not prove that every historically damaged slot can be repaired. A slot that already fails `verify()` is refused for editing, and `.orig`/`.bak` restoration remains the recovery path.

## 6. Evidence and maintenance requirements

For each subsequent update to this document:

- Preserve the distinction between source inspection, automated tests, package-level tests, installed-build tests, and live gameplay tests.
- Record exact commits, test commands, test counts, and relevant log locations when available.
- Record the exact game build and input format used (extracted folders or `.nup`).
- Do not treat a mod as working merely because it is installed, enabled, included in a build, or its DLL loads.
- Do not treat a cheat as working merely because its scan completes or returns candidate addresses.
- Do not claim save compatibility merely because a file passes structural checks; the game must successfully load the edited test copy.
- Never include proprietary game dumps, save files, private mod archives, credentials, or other restricted assets in the repository.

The goal of issue #151 is to resolve the reported user-visible failures and provide reproducible evidence for each one, not merely to make the corresponding code paths compile.
