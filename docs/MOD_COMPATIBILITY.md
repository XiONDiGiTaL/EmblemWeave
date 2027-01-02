# Third-party mod compatibility

What this covers: every GameBanana mod for Fire Emblem: Fortune's Weave that mentions EmblemWeave, **what was
actually verified**, and where the limits of that verification are. The inventory is the complete result set of the
GameBanana search for "EmblemWeave" in game 26274 (14 mods, one page) plus the Character Loader it belongs to. Two
mods outside that inventory, Firebird's Weave (issue #151) and Chore-less (GameBanana 756081), are recorded separately
below.

Last tested: **2026-12-26** · EmblemWeave **0.1.48-beta.2** · bundled Trinity **0.4.0**
(`assets/trinity/emblemweave.json`) · game update **131072**, main build ID
`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`.

Native Linux re-check: **2026-12-17**. The native Linux runtime now loads ELF `.so` code mods from `exefs/` and `lib/`
(see *Native Linux* below and `docs/NATIVE_PLUGIN_ABI.md`). It still cannot load a Windows code-mod DLL, so **no Windows
DLL mod in this table can be verified on native Linux yet**. The rows below are launcher-level results on the Windows
runtime and still stand.

Latest in-game check (Windows): **2026-12-26** · EmblemWeave **0.1.48-beta.2** (installed Windows build) · game
update **131072** · Chore-less **V1.5** (GameBanana 756081). That check covers Chore-less, a package outside the 14-mod
inventory; see *Chore-less (mod 756081, V1.5)* below. The previous check, **2026-12-23** · EmblemWeave
**0.1.48-beta.1** (commit `9965e66c`) · Firebird's Weave **1.00.05**, covers Firebird's Weave (issue #151), also outside
the inventory; see *Firebird's Weave (issue #151)* below. No mod in the inventory has an in-game result yet.

## Chore-less (mod 756081, V1.5): IPS32 patch in-game check, 2026-12-26

**Compatible in the tested flow, with one crash.** The launcher applies Chore-less's IPS32 code patch to `main` and
lifts the patched code into the rebuilt game. The built game loads the mod and its Customizer, and the mod's own "how
to see that it worked" check passes in play: in Dagsion free time, holding + opens the **Quick Menu**. The Pale Raven's
Perch menu lists **Boons of Salvation**; the combined list opens, its toggles work and one rule's effect is visible in
the hub. **The Customizer's editor UI (Inventory → Customize) crashes the game** (2 of 2 runs, see below). The pre-mod
save resumes in both the Chore-less build and the unmodified baseline.

Chore-less is not in the 14-mod inventory above: its page does not mention EmblemWeave. It is tested here because it is
the primary target of the IPS/IPS32 compatibility work (GameBanana [756081](https://gamebanana.com/mods/756081),
package `v15_obelisk.zip`, 202,456,117 bytes, MD5 `a3b6bb5c8860ad4fdff085637480c805`, `README.txt` and `PATCHNOTES.txt`
dated 2026-12-18, "FEFW Chore-less V1.5"). The archive was read only for testing; it is not redistributed and no
Chore-less file is in this repository.

| Property | Result |
| --- | --- |
| Package | `mods/Chore-less/exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips` (391,019 bytes; IPS32 records under the `.ips` name; SHA-256 `2dc33ce1…a670f13`), `exefs/Customizer.dll` (648,704 bytes), `exefs/Customizer.sites` (3,601 bytes; 158 sites: 152 midhook, 6 entryhook), `romfs/` (4,784 files: Character, Customizer, GameData, Layout, Msg, Script). |
| Install | Installed through the launcher's Mods page as `Chore-less`: one IPS patch for build `DB93…FE77`, one code-mod DLL with its `.sites` file, and the RomFS overlay. |
| Patch audit (`data/play/patch-audit.json`) | 1 patch, `name: Chore-less`, `format: IPS32`, `build_id` matches `main`, **39,101 ranges**, `status: applied`, **`conflicts: []`** (0). `original_sha256 980c9be0…a2a3736` → `patched_sha256 f70b5537…d8e07e4`. |
| Patch landing (unit test, 2026-12-26) | `engine::tests::real_ips32_lands_on_the_lifted_copy_word_for_word` run with the real IPS32 and the original `main` (SHA-256 `980c9be0…`): the IPS32 has 39,101 records, all 4-byte words inside the text, rodata and data segments; `apply` wrote all 39,101 records, 8,132 merged word ranges, and the lifted copy matched the expected words byte for byte with SHA-256 `f70b5537…d8e07e4`, the same as the copy the launcher built and played. |
| Rebuild (launcher build log, 2026-12-25 20:23–20:48) | `game\dump\exefs ready + 39101 patch record(s)`; 8,132 ranges in `work/build/weavecore-mod-sites/main.plain` (functions holding patched bytes are lifted without the flags/tregs optimizations); merged hook sites 130 engine + 158 Chore-less = **288** (`weavecore.sites`); `weavecore.exe` 174,056,960 bytes (MD5 `619c6847…`); `weavecore.exe is ready (1373 s)` logged at 20:46:53, `build_completed` at 20:48:43; a second build at 20:50:13–20:50:44 (31 s) reused the lift. |
| Mod load (log, `weavecore.mods.json`) | `mods folder …: 2 installed`; `mods: Chore-less: exefs patches are left out (the game code is compiled ahead of time)`; `mod 'Chore-less': 4784 file(s) from RomFS`; `Customizer: Tables.bin loaded and verified`; `Customizer Regular (FEFW only): 74 hooks and 10 callbacks ready, combined Variable.bin`; `code mod started (74 hooks)`. `weavecore.mods.json`: Chore-less `status: started`, `midhook 68`, `entryhook 6`, `missing_sites 0`; TrinityCore 0.4.0 `panel 1`. |
| Save resume | The pre-mod save (`save-before-choreless/Auto`, 207,107 bytes) resumes to the Ch.4 "Unlikely Allegiances" battle map at Dagsion in both builds (3 enemies, 5 party units). The title screen resumes an `Auto` save only after a mouse click on the window; keys at the "press any button" prompt only cycle the class-reel screen. The baseline behaved the same way. |

**What was exercised in the Chore-less build (Windows, 2026-12-26; two sessions with the same build, 2026-12-25
20:50).**

| Check | Result |
| --- | --- |
| Battle map and unit action menu | Resumed battle map; Theodora (Soldier Lv 6, HP 34/34) selected; action menu: **Blaze Arts, Gambit, Items, Storage, Combat Arts (dimmed), Wait**. |
| Items and Blaze Arts lists | Items screen (Mahadu's Spear 20/20, Bronze Spear 15/15, Unequip popup); Blaze Arts list (Earthen Throw, HP cost 4, Phys 35, Hit 87, Rng 1–5, Blaze 2); Battle Settings pane opens, adjusts and closes (earlier session, same build). |
| Storage (Convoy) | The Storage screen (subtitle "Rearrange your inventory.") opens from the unit menu: Theodora's items on the left (Mahadu's Spear 20/20, Bronze Spear 15/15), convoy panel `0/999` on the right; item popup **Store / Trade / Unequip**. After the test sequence, Theodora's item list showed Mahadu's Spear only. |
| Battle resolution | The battle then resolved as in the baseline: EXP ticks, unit count 8 → 7 → 6 → 5 on the map, new enemy record level 1 HP 20, Theodora Lv 6 (34/34) → Lv 7 (35/35) on the map panel; `Begin Free Time` (Goal: Fight in the first qualifier, Left 24 turns) → tutorials → hub dialogue → `Gained funds Gold 3,000` → post-battle dialogue → Dagsion free-time hub (1449 3/1 Thu 16:00; "Fight in the first qualifier. Left: 24 turn(s). Location Dagsion. Deadline 3/7 Wed 12:00"). |
| Autosave | At battle end the game rewrote `Auto`: 207,107 → 55,951 bytes (2026-12-26 04:24), the free-time state. |
| **Dagsion Quick Menu (README check)** | **Opens on hold +**: `Quick Menu` with Main Quest, Shops, Facilities, Temples, Exploration; footer `Pin 5/5`, `R Toggle Info`, `C Base Menu`. The patch note's "how to see that it worked" test passes. |
| Base Map and Base Menu | Releasing + shows the Base Map (Arena Plaza, Upper Temple Row, Lower Temple Row, Hightown, Saramis Guesthouse, Entertainment District, Jurah's Temple; facilities Arena, Dungeon Guide, Main Quest, Clashes). The Base Menu (ZR) lists Inventory, Reclass, Information, Map, Navigate, Save, Tutorials, System; header Divine Sand 100 / Gold 9,999,999 / Renown Lv 12★. |
| Pale Raven's Perch | The Perch menu lists Feed Pale Raven, Foresight, **Obelisk Chamber** (starts Fortuna's dialog and warps to the Obelisk Chamber map; see the follow-up sessions below), Notable Deeds, **Boons of Salvation**, Restart Chapter; Karma Shards 99,999. `Feed Pale Raven` ally picker lists the party: Theodora Soldier Lv 8, HP 36/36, Mov 4, Phys 29, Hit 100, Prt 11, Rsl 7; Lilian Hunter Lv 6, HP 25/25, Phys 13, Hit 87, Prt 6, Rsl 6. |

**Baseline comparison (same save, 2026-12-26).** The engine build saved before the Chore-less install
(`fortunesweave.baseline.exe`, 171,386,368 bytes, 2026-12-25 20:16, built without the patch) was put back, the `Chore-less`
folder was moved out of `mods/` (only `TrinityCore` left), and the same `save-before-choreless` save was restored.

| Check | Baseline (no Chore-less) | Chore-less build |
| --- | --- | --- |
| Mods at start (`weavecore.mods.json`) | `mods folder …: 1 installed`; only `TrinityCore` (0.4.0, panel 1) | `2 installed`: Chore-less + TrinityCore |
| Patch records | None: the build was made before the patch | 39,101 IPS32 records applied; 158 hook sites merged |
| Save resume and flow | Same: Ch.4 battle map → battle resolves (8 → 7 → 6 → 5 units, new record level 1 HP 20, same save writes) → Begin Free Time → Gold 3,000 → dialogue → Dagsion hub (1449 3/1 Thu) | Same flow; Theodora Lv 6 34/34 on the map → Lv 7 35/35 |
| Dagsion menus | Base Menu (8 entries: Inventory, Reclass, Information, Map, Navigate, Save, Tutorials, System); Reclass screen Theodora Soldier Lv 8 36/36, Phys 29, Hit 100, Prt 11, Rsl 7, Mahadu's Spear 20/20. No Chore-less entry was present on the screens checked (the Perch menu and the Quick Menu were not opened in the baseline run) | Base Menu: the same 8 entries; Perch menu adds `Boons of Salvation`; hold + opens the Quick Menu; the Perch ally data matches (Theodora Lv 8 36/36, Phys 29, Hit 100, Prt 11, Rsl 7) |
| Log note | The baseline run's log line `this build's hook sites: 288 (weavecore.sites)` reads the `weavecore.sites` file left beside the exe, not the baseline exe | 288 merged sites in the rebuilt exe and its `weavecore.sites` |

### Follow-up sessions in the same installed build (runs 10–12, 2026-12-26)

The same installed Windows build (`weavecore.exe` MD5 `619c6847…`), the same save and the same mods were used. Run 10
(crashed at 06:53:03, 1,423.7 s into the session) and run 11 (06:53:52–07:01:52, 479.9 s) reproduced one crash; run 12
(07:01:54–08:03:20, 3,686 s = 61 min 26 s) was the extended session. Screenshots and logs are kept in the test folder (`run10`/`run11` crash logs, `run12` log
`play-choreless-run12-soak.log`).

| Check | Result |
| --- | --- |
| **Inventory → Customize** | **Crash, 2 of 2 runs.** Base Menu → Inventory (cloud view) → Theodora → the unit rows are Items, Trade, Abilities, Combat Arts, Assign, Customize. The cursor wraps from Assign to Items and never selects the Customize row. A on the Assign row (the banner reads "Battalion", Novice Hunters) starts the Customizer, not the battalion screen, and 0.28 s (run 11) and 0.79 s (run 10) after the last Customizer line the game stops with `HOST EXCEPTION 0xC0000005` at `weavecore.exe+0x45f2bd4`, reading address `0x18`, thread main; guest stack top `f_710149bf30` (callers `f_710149f780`, `f_7101430640`, `f_71013b7000`, `f_7100c296e0`); host stack `+0x45f2bd4, +0x4616f5f, +0x44986d5, +0x433f3bb, +0x2c3a85b, +0x86bf3ef, … weavecore.dll+0x5950db`. The last log lines are `Customizer: menu callback 27b8 reached`, `6344be0 reached`, `6344c78 reached`. The Customizer's editor UI therefore does not open in this runtime; the cause was not identified. |
| Inventory screens | Inventory opens (Base Menu → Inventory): unit page (HP, Lv, Mov, Bld, Phys/Mys, Hit, Prt, Rsl, equipped and held items), unit strip of 5, X Store All, Z Optimize for All, R Stats, C Toggle Display. C switches to the table view with tabs Status, Skills, Combat Stats, Basic Stats (Q/E switch pages). Party at this save: Theodora Soldier Lv 8, Lilian Hunter Lv 6, Lysander Ornius Rider Lv 6, Bonaventure Noble Lv 5, Tobias Noble Lv 5. |
| Trade between units | **Works.** Theodora → Trade → partner list (E cycles the 5 deployed units; no convoy row) → Lilian → item pick Bronze Spear → target slot in Lilian's list. Result: Theodora had Mahadu's Spear only; Lilian had Bronze Bow 15/15 and Bronze Spear 15/15. The change was still there after leaving and reopening Inventory. |
| X Store All | Pressed on Lilian's Items page with the cursor on the unit strip; no visible change. |
| Quick Menu submenus | Quick Menu (hold +) opened with Main Quest, Shops, Facilities, Temples, Exploration. Facilities opened a scrollable list (Arena, Exam Proctor, City Inn, Theater, Thermae, Farmer, Fisherman, more below the scrollbar). Only opened; no facility was entered. |
| **Boons of Salvation list** | **Opens.** Perch → Boons of Salvation: header "Boons of Salvation" with the prompt "Select a boon to receive.", columns Name, Karma Shards, Status; Karma Shards 99,999; every row shows `Received`; 44 rows: 6 boons, 22 banes, 9 rules, 7 cheats. R flips the selected row, a slider row shows `L / R choose the value` (no slider value was changed), and the mouse wheel scrolls one row per notch. |
| List contents | Names are given without the repeated `Bane of`, `Rule:` and `Cheat:` prefixes. **Boons (6):** Increased Exp 50%, Increased Weapon Exp +3, Increased Skill Exp +3, Weapons Discount 30%, Items Discount 30%, Gifts Discount 30%. **Banes (22):** Thin Purse, Slow Learning, Empty Shelves, Obscurity, Dagsion Bankruptcy, Expensive Certifications, Amateur Gambler, Greedy Questgivers, Ungrateful Questgivers, Meager Supplies, No Salvation Guard, No Salvation Assist, Stronger Bosses, Competitive Clashes, Enemy Weapons +1, Afraid of Weakness, Afraid of Normalcy, Afraid of Excellence, Persistent Deaths, Lesser Blessings, Powercrept Enemies (+5% shown; slider), Skilled Enemies. **Rules (9):** Clash to Skirmishes, Divine classes unlocked, early Aswan and Tahonia, free Part 3 recruits, Klapka and Tahonia unlocked, Part 3 chapter deployments, Part 3 section deployments, route classes unlocked, undeploy guests. **Cheats (7):** All units available, Facilities open all day, Free blessings, Horselover, Mind over Matter, More class and weapon EXP (x2/x3/x5 slider), More EXP. The patch notes' **Bane of Skill Mayhem** and **Weightless Rings** cheat were not found among the 44 rows. |
| Toggles and persistence | Rule: Clash to Skirmishes, Bane of Skilled Enemies, Rule: undeploy guests, Cheat: All units available (OFF then ON) and Cheat: Mind over Matter each changed between `OFF` and `ON` in the list. No confirmation dialog appeared when a Rule, a Cheat or the Bane were switched on. The states persisted through the game's autosave on the Obelisk Chamber warp and the hub reload: after the first reload the Clash rule, undeploy guests, All units available and Skilled Enemies were still on; after toggling the Clash rule off and enabling Mind over Matter, a second warp and reload kept undeploy guests, All units available and Mind over Matter on and the Clash rule off. The game rewrote `Auto` on each warp (35,375 bytes at 07:50; 57,195 bytes at 08:00, MD5 `b735a148…`). |
| Rule: Clash to Skirmishes effect | **Visible in the hub.** Chapter tasks on the hub: **Clashes 3** with the rule off and **Clashes 4** with it on; toggled on → 4, off → 3, reload with it off → 3. The Skirmish battles themselves were not entered and the clash list was not opened. |
| Cheat: Mind over Matter effect | **Not visible.** Bonaventure (Noble; Magic 14, Str 7) shows Bld 1 with the cheat off and still Bld 1 with it on, before and after a save/reload. No change was seen in the Inventory stat panel; the battle-time effect was not tested. |
| Other toggles | Boons, the other banes (including the Powercrept Enemies slider), the other rules and cheats were only seen as OFF/ON states; their effects were not tested. |
| **Obelisk Chamber** | Perch → Obelisk Chamber opens Fortuna's dialog ("Oh? Would you like to return to the Obelisk Chamber?" Yes/No). Yes → "Very well. Come with me." → the **Obelisk Chamber map loads**: the party stands at the Wolf Obelisk, Fortuna stands to the right, prompts `Wolf Obelisk A` and `Eagle Obelisk`. A at the Wolf Obelisk opens the route page titled "Wolf Obelisk" and "Theodora, Breaker of Armies", with the options "Resume Theodora's Path" and "Replay from Any Chapter". W/A/S/D holds did not move the character there. No separate Boons/Banes/Cheats/Rules list menu was seen in the chamber. Resume Theodora's Path → "Resume from Chapter 4?" → Yes reloads the Dagsion hub from the autosave, so the warp is reversible. The runtime's accepted prefix `obeliskchamber.ui.panel` is a TrinityCore panel prefix; no separate Obelisk Chamber host is installed. |
| Extended session (run 12) | 61 min 26 s (3,686 s), 16,901 log lines, **0 host exception lines**, no crash file written. `gfx: fps 60.0` in 3,560 of 3,647 fps lines (60.1 ×28, 59.9 ×17, 59.8/59.7/59.4 ×2 each); lower lines at start-up and the hub load (18.8 at t=4.2 s, 49.7 at t=26.5 s, 26.2–40.9 at t=114–117 s) and at the map changes (49.6 at t=2,842 s; 49.7 and 49.6 at t=3,397–3,398 s; 12.0 at t=3,534 s); 365 hitch lines: mean fps median 60.0 (lowest 48.7; 4 lines below 55, during start-up and loads), 1% low mean 53.5 fps (highest 57.6; one 6.2 at start-up), worst frame 650.5 ms at t=4.0 s during start-up. Memory at the last sample: footprint 4.66 GB, peak 5.14 GB; working set 7.4–8.8 GB (tasklist). Closed through the window close: `platform: the window was closed: ending the game` → `play: ending the process (pass): window closed` → `TrinityCore/Trinity.dll: nxmod_shutdown`, `shutdown`, `stopped`. |
| Trinity startup in run 12 | `Trinity Core 0.4.0 on emblemweave (nxmod-api-7), host prefix emblemweave., capabilities 0x000077ff`; `nxp.notice available: host-rendered player notices enabled`; `prefix accepted: trinity.core.panel`, `nxp.ui`, `emblemweave.ui.panel`, `fefw-recomp.ui.panel`, `obeliskchamber.ui.panel`; `prefix rejected: other.ui.panel`; `published trinity.compat v1`; `panel registered`; `code mod started (0 hooks)`. `weavecore.mods.json`: Chore-less `started` (midhook 68, entryhook 6, missing sites 0), TrinityCore `started` (panel 1, missing sites 0), api 7, 288 sites. |

### Dagsion walk and menu check (run 13, 2026-12-26)

The same installed Windows build, the same `Auto` save and the same two mods. Run 13 ran 08:26:00–08:45:57 (1,197 s =
19 min 57 s). The title was passed as above; the map load ran t=367.4–369.3 s (08:32:07–08:32:09) and 13 min 47 s of
the session were in the hub, and the game was closed through the window close: `platform: the window was closed: ending the game` →
`play: ending the process (pass): window closed` → `TrinityCore/Trinity.dll: nxmod_shutdown`, `stopped`. 0 error lines, no
crash file. `Auto` was not rewritten (still 57,195 bytes, MD5 `b735a148…`). Screenshots `af01`–`ak14` and
`run13-notes.txt` are in the test folder (`drive/`), log `play-choreless-run13-walk.log`.

| Check | Result |
| --- | --- |
| Movement in the hub | W, A, S and D move the character. One key press gives one 450 ms stick pulse (`W = move_forward tap 450` in `controls.ini`), so a held key moves one step (7 s of W: about one pace). Repeated taps (16–24 taps, 70 ms down, 130 ms apart) walked across the town: to the parapet at the Perch, back (S ×12), west along the street to a stone arcade (A ×20, W ×24, 08:36:49–08:37:16), then nine rounds of S ×10, D ×16, W ×16, A ×16 (08:37:39–08:41:01, 3 min 22 s). |
| Places reached and seen | The Perch terrace; a street with a stone arcade (beacon 179–186 m); an arched gate with the sunset and two standing townspeople; a stone corridor with a red column; a temple front with red flower pots and steps; a garden courtyard; a plaza with blue banners; a garden with topiary and an NPC in a brown dress; the **Saramis Guesthouse** door with its prompt and a "Transport Chief" prompt nearby. |
| Frame pacing in the hub | 13 min 47 s in the hub (t = 370–1,197 s): 819 `gfx: fps` lines, 816 at 60.0 (the other three: 50.3 in the first second after the load, 57.5 and 59.7 at 08:36:57–59). 82 ten-second hitch windows: mean fps 60.0 in 81 and 49.6 in the one that holds the end of the load; 1% low median 51.3 fps (lowest 38.7 without that window); worst frame median 20.7 ms. |
| Walk frame times | 6 min 49 s of walking (08:34:12–08:41:01, t = 492–901 s): 405 fps lines, 403 at 60.0, lowest 57.5 at 08:36:57. 41 hitch windows: mean fps 59.7–60.0, 1% low 48.1–54.9 (median 50.5), worst frame median 20.8 ms, and one 70.9 ms frame (t = 657.1 s, 08:36:57, in the leg along the west street): `pool_mirror_copied_kb +2816, write_faults +5, pipelines_created +4, pipeline_compiles_in_flight =3`, render thread replay 60.0 ms, page faults +891. No later leg had a frame over 40 ms. |
| Memory | `memory: footprint` 4.50 GB while idle at the Perch (08:32–08:36), 4.62 GB from 08:37:01 (the west street, first visit), 4.64 GB from 08:39:31, 4.65 GB from 08:41:02 to the last sample at 08:45:32 (10 samples, 270 s); peak 4.74 GB throughout. The +150 MB step came with that first visit; footprint stayed flat through the next 7 areas and the menus. |
| Audio | `xaudio2` queue average 41.9–42.3 ms in every 10 s line, **0 underruns, 0 dropped** for the whole session, including the load, the 6 min 49 s walk and the menus. |
| Menu checks after walking | C opens the **Base Map** (areas Arena Plaza … Jurah's Temple; Arena Plaza facilities Arena, Dungeon Guide, Main Quest, Clashes; people strip; town map with the player marker) and Esc closes it. Tab opens the **Base Menu** (Inventory, Reclass, Information, Map, Navigate, Save, Tutorials, System; Divine Sand 100, Gold 9,999,999, Renown Lv 12★; card showing "Part I: Theodora's Path", "Chapter 4", "Unlikely Allegiances" and "Dagsion") and Esc closes it. R opens the **Adventure Guide** (tips such as "Get a discount on training!" and "Gambits are where battalions shine!"; Renown Lv 12★) and Esc closes it. Each screen was opened and closed once after the walk. |
| Hub interaction not opened | The Saramis Guesthouse prompt was visible, but Enter (A), a mouse click on the prompt, d-pad up (`1`) and W into the door did not open it; its glyph is a round icon with an up arrow, not one of the keys tried. A mouse click on the window switches the prompts to mouse glyphs; key `1` switches them back. No dialogue or facility was entered. |
| Not in run 13 | No battle, cutscene, dialogue, shop, facility, save write or chapter transition; menus other than the three above were not opened. |

### Battle resume and F1 Cheats list (run 14, 2026-12-26)

The same installed Windows build and the same two mods, with the battle save `save-keep/Auto.choreless-battle` (245,799
bytes) copied to `Auto` for the run and the hub `Auto` (MD5 `b735a148…`) put back afterwards. Run 14 ran
08:50:42–08:58:39 (478 s = 7 min 58 s). The title menu opened at t≈15 s (a mouse click at the title prompt before the
attract reel starts; a later click at that prompt plays the class reel). Continue → card titled "Part I: Theodora's Path", "Chapter 4", "Unlikely Allegiances", "3/1/1449" and "Dagsion During Battle" → Yes → the battle map at t≈46.9 s. Closed through
the window close at t=478.3 s with the same shutdown lines as run 13; 0 error lines, no crash file. Log
`play-choreless-run14-battle-f1.log`, `units-run14-20168.txt` (`cheats/units.txt` of this run), screenshots `la01`–`la10`,
`lb*`, `lc*` in `drive/`.

| Check | Result |
| --- | --- |
| Battle map | Dagsion battle map: 3 Striped Wolves above 4 party units; battle map loaded about 1 s after Yes (load t=45.9–46.9 s; `loading end` t=46.9 s, 651 draws); two frames of the load took 136.4 and 118.4 ms. |
| **F1 → Cheats tab** | Opens over the battle. Header: **"9 player unit(s) on this map with a level, HP and EXP block (found without the launcher)."** Rows seen on screen: `[Player] Theodora 34/34 6 scan 0x00780804d1ec` (EXP +99 checked), `[Player] Lilian 25/25 5 scan 0x00780804da9c` (EXP +99 checked), `[Enemy] Striped Wolf (1) 14/14 1`, `[Enemy] Striped Wolf (2) 15/15 4`, `[Enemy] Striped Wolf (3) 15/15 4` (last three with both switches clear). Buttons Restore HP, Level +1, Set Level 10, Reset Level and EXP above the table; the table shows about 2.5 rows at this window size, so the other rows were read from `units.txt`. |
| Rows in `units.txt` (pid 20168, 08:52) | 9 rows: Theodora 34/34 Lv 6 EXP 599 (EXP +99 on), Lilian 25/25 Lv 5 EXP 499 (on), Lysander 28/28 Lv 5 EXP 499 (on), Striped Wolf (1) 14/14 Lv 1 EXP 0, Striped Wolf (2) 15/15 Lv 4 EXP 300, Striped Wolf (3) 15/15 Lv 4 EXP 300, **Citizen 999/4 Lv 1 EXP 0 (Infinite HP on)**, Bonaventure 27/27 Lv 5 EXP 413, Tobias 31/31 Lv 5 EXP 492. The side split (5 player, 3 enemy, 1 neutral) comes from the person ids and names in `units.txt` / `units-meta.txt`; the screen showed the `[Player]` and `[Enemy]` prefixes on the rows named above. |
| EXP +99 and Infinite HP in the records | The three player rows with EXP +99 on sit at EXP 599 (Lv 6), 499 (Lv 5) and 499 (Lv 5): the last EXP of their level in this one snapshot. The Citizen row is held at 999 HP (max 4, Lv 1) by the Infinite HP switch kept in `cheats/unit-config.txt` (`0x2d72f85d 1 0`) from an earlier session; both switches are off on the wolves. |
| Unit walk at overlay open | At t=89.70 s (08:52:12): `units: heap scan: looking for unit records (one walk of the committed heap)` (render thread) then `units: unit list walk: 9 unit(s) from 9 lists (5 with save names)` 0.23 ms later on its own thread; `scan_run` then took the list walk because the heap is larger than 256 MiB. The 10 s window with the open had 60.0 fps mean and a 26.9 ms worst frame: no stutter from the walk. |
| Battle frame pacing | t=47–478 s: 427 `gfx: fps` lines, 422 at 60.0 (lowest 52.8 in the first second after the load; the rest 59.7–60.3); 43 ten-second hitch windows, mean fps 60.0 in 42 and 57.8 in the load window; worst frame median 28.5 ms, max 136.4 ms (end of the load); 1% low median 37.9 fps while the F1 overlay was drawn over the battle (08:51:57–08:58:32). |
| Text defects found in the F1 Cheats tab | (1) The header said **"9 player unit(s)"** for a list that holds every side (5 player, 3 enemy, 1 neutral). (2) Every row read **Source `scan`** although the rows came from the unit walk, not the heap scan; the help text also said `scan` means a heap scan. (3) The "From the launcher: %d unit(s)…" line passed the count to a `%s` format, so `%d` would print as text. Fixed in commits `35b5dd54` and `d35b8a09`: the walk sets source 3 and `insert()` / `list_live()` keep it, `units::source_name()` prints `game`, `list` or `scan`, the count says "unit(s)", the help text says the list holds every side, and the launcher line formats its count. `nxrt_tests units` passed 19 of 19 on Windows and on Linux (WSL), including `the_unit_list_walk_stores_source_list_and_the_hook_stores_game`; `nxrt_gfx_tests` built on Windows (the `fortunesweave_menu` group passes `l_and_r_walk_every_tab`, then stops at the existing `header_draws_the_logo_image` validation-layer assertion). Not re-run in the game after the fix (the installed `weavecore.exe` was not rebuilt). |
| Not in run 14 | No turn was played, no hit was taken and no cheat button or switch was pressed; Restore HP, Level +1, Set Level 10, Reset Level and EXP on this battle were not exercised. The launcher's Cheats page was not part of the run. |

### Post-change test suites (2026-12-26, commits `df63a573` and `6024660d`)

| Suite | Result |
| --- | --- |
| Windows `cargo test --workspace` | Main crate 1,517 passed, **2 failed**, 39 ignored (76.88 s); all other crates passed. The 2 failures are the Trinity drift tests against the stale sibling checkout (`../Trinity` 0.3.0). Re-run with `TRINITY_ROOT` set to a Trinity v0.4.0 checkout (`869f78e90e47…`, tag `v0.4.0`): `pages::trinity::tests` **5 passed, 0 failed**. |
| Linux `cargo test --workspace` (WSL) | 1,552 passed, **4 failed**, 31 ignored (13.95 s). Failures: the two Trinity drift tests (same cause; pass with `TRINITY_ROOT` at v0.4.0: 5 passed), `gamedata::tests::translate_missing_shaders_refreshes_a_missing_romfs_overlay` and `toolchain::tests::a_player_build_never_probes_clang_or_visual_studio_for_its_path` (Windows-toolchain and shader-harness assumptions). All other crates passed. |
| Windows runtime `ctest` | 184 of 197 passed, 13 failed, none in a code path changed by the two commits: `svc_audren_sys` (real-time queue timing), `write_watch_linux` (Linux-only list entry), `extras_output` (11 cases; the failing check is `r.dev->validation_enabled()`), `gfx_device` (`validation_layer_really_reports_errors`: the Khronos validation layer is not installed), `gfx_nvn_gpl` (timeout 300 s), `gfx_nvn_layered_target` (2 cases fail their checks), `gfx_nvn_prepare` (7 cases fail; these tests print the `shader_order.txt: 222 entries are not in this cache` warning), `gfx_nvn_mask_clear`, `gfx_nvn_present_pass`, `gfx_nvn_subgroup`, `gfx_nvn_texdata`, `fortunesweave_menu` (`0xc0000409`, ImGui assertion in `header_draws_the_logo_image`; the test sets `dd.validation = 1`), `launcher_pad_capture`. `mod_api`, `mod_extensions`, `loader`, `units`, `native_mouse`, `native_mouse_live`, `fortunesweave_mouse` passed. |
| Linux runtime `ctest` | 79 of 79 passed (26.54 s). |
| Linux recompiler | `recomp/tests/test_plain.py` 6 of 6 passed (plain ranges from patched bytes, flags kept for modded functions, no fuse, temporary-register sync). |
| Linux with Chore-less | Not runnable: the package ships a Windows DLL (`Customizer.dll`) and an IPS32 patch for the Windows build. On native Linux only the patch pipeline was verified by tests: IPS32 parse, validation, plain-range generation and the recompiler's handling of mod-patched bytes and non-ABI siblings. The full package is not native-Linux verified. |
| Trinity review | **No shared implementation change is required.** The bundled payload is Trinity 0.4.0 (`869f78e`); its `trinity.compat` v1 runtime interface is published by TrinityCore 0.4.0 in the run-12 log, and the launcher's embedded `trinity-compat` answers match the v0.4.0 shared files (catalog and prefix registry tests pass). Patch application, plain-range generation and lifting stay host-side; there is no runtime IPS loader and nothing in the Chore-less results needs a shared patch-metadata ABI. One mirror lag was found: Trinity v0.4.0's `integrations/launcher-plugins/mod_compat.rs` does not yet carry EmblemWeave's `73dfab4a` change (a padded 64-digit `@nsobid-` PCHTXT build ID), reported by `tools/check_mod_compat.py --trinity <v0.4.0 checkout>`. That is a Trinity-side copy sync, not a change to the runtime or to the IPS32 work. |

**Not verified (stated plainly).**

- **Customize:** the editor UI crashes (2 of 2 runs), so appearance customization is unverified and unusable in this runtime. The Customizer is otherwise verified only as loaded (`Tables.bin loaded and verified`, 74 hooks, combined Variable.bin).
- **Obelisk Chamber split lists:** the chamber map loads, but no Boons, Banes, Cheats or Rules list was opened there; the "lists stay split" patch note was not checked. Movement in the chamber was not achieved with W/A/S/D.
- **Toggles:** only the Clash to Skirmishes count (hub) and the Mind over Matter display value (unchanged) were looked for in play. Weightless Rings, Skill Mayhem (neither found in the 44-row Perch list), the other cheats, the other banes (including the Powercrept Enemies slider), and all other rules were not tested for effect. The Bane warning text was not seen.
- **Not entered:** Clash and Skirmish battles, shops, temples, Facilities entries (Arena, Inn, Theater, Thermae, Farmer, Fisherman, …), the Convoy page, Reclass in the Chore-less build, Squad Officer, Bond endings, Retreat in a Clash and Restart from before Battle in a Skirmish, and player-commanded move and attack in battle. The EmblemWeave F1 cheat panel was not exercised in these sessions.
- **Stability:** one 61-minute single-map session (run 12) with menus, a save/reload cycle and two map changes, plus the 33-minute run 9; no multi-battle or 90-minute session was run.
- **How the sessions were driven:** real mouse clicks and key presses at the game window. Mouse clicks were reliable on the
  Perch prompt and the Perch menu but not on the Base Map or the list toggles (R was used for the toggles); some screens
  were captured as screenshots instead of completed flows. In run 13, at the title's "press any button" prompt the first
  input played a class reel (Brigand, Rogue, Armored Knight, …) that ran about 8 minutes and went back to the prompt by
  itself; the next input then opened the title menu, and Continue → Yes loaded the `Auto` save.

## Firebird's Weave (issue #151): in-game check, 2026-12-23

**Incompatible as shipped: `G0.dll` fails to load with Windows error 126 because it imports `weavecore.dll`, which this
build does not ship. In the test run, the mod's RomFS overlay loaded without the DLL and the game crashed at the title
screen.**

Firebird's Weave is not in the 14-mod inventory above: its GameBanana page does not mention EmblemWeave, and it was
reported separately in issue #151 (the mod menu did not appear after a Mods menu install and rebuild).
[Listing](https://gamebanana.com/mods/750206), author HuoLiao406 (Huoniao), package `fortunesweave_hn406_mod_10005_recomp.zip`
(1.00.05, MD5 `619d3e371d011a431abb15bc3b89ce49`, 24,247,909 bytes).

| Property | Result |
| --- | --- |
| Package | Combined mod: `exefs/G0.dll` (3,376,640 bytes; exports `nxmod_early` and `nxmod_init`), `exefs/G0.sites` (5,439 sites: 640 entryhook, 4,156 inline, 643 midhook, `@nsobid db93…fe77`), and `g0-data/` (installed as `romfs/`, 158 files logged at start). |
| Install and build | Installed through the Mods page as `fortunesweave_hn406_mod_10005_recomp - main`; **Build the game** merged its hook sites. The built engine reported `mods: this build's hook sites: 5568 (weavecore.sites)`: 5,439 from the mod plus 129 without it. |
| DLL load | **Failed.** Log: `mods: fortunesweave_hn406_mod_10005_recomp - main/G0.dll: cannot be loaded (Windows error 126)` at t=1.53 s. `weavecore.mods.json` records `status: "failed"`, `error: "Windows error 126"`; the Mods page shows `last run: failed to load: Windows error 126`. Error 126 is `ERROR_MOD_NOT_FOUND`. `G0.dll`'s import table names `weavecore.dll` (one imported symbol, `call_indirect`). This build links the runtime into `weavecore.exe` (`WEAVECORE_RT_DLL=OFF`) and ships no `weavecore.dll`, so Windows cannot resolve that import and refuses the DLL. |
| RomFS overlay | **Loaded without the DLL.** Log: `mods: mod 'fortunesweave_hn406_mod_10005_recomp - main': 158 file(s) from RomFS` and `mods: 1 installed RomFS mod(s), 158 file(s) from mods`. |
| Game run | **Crash at the title screen.** `HOST EXCEPTION 0xC0000005` at `weavecore.exe+0x3be1541` (`f_710138a080+0xb1`), reading address `0x28`, at t=107.98 s, during the title-screen load (the log never reaches `nvn.replay: startup ready`). 289 frames presented in all; the launcher recorded exit code 4. |
| Restored state | After the mod was removed and the engine, hook sites, config and mods were restored (only `TrinityCore` left): `mods: this build's hook sites: 129 (weavecore.sites)`. The title screen was reached (`nvn.replay: startup ready: first frame with 64+ draws (present 857, 547 draws)`) at 60 fps, with no crash lines up to the end of the log at 291 s. The screen showed "FIRE EMBLEM FORTUNE'S WEAVE", "PRESS ANY BUTTON" and "Ver. 131072". |
| Status | **Incompatible.** The in-game Mod menu and features cannot run, because `G0.dll` never loads. The test run, with the mod's merged hook sites and RomFS overlay present and the DLL not loaded, crashed at the title screen; the restored build did not. |

**Launcher review.** The launcher adds its own finding to Trinity's answer for a package: a selected `exefs/*.dll`
whose import table names `weavecore.dll` is listed as unsupported (`unsupported on this host`, class `its code cannot be
used`) with the reason `imports weavecore.dll, which this single-executable build does not ship ... (Windows error
126)`, directly under the review's Trinity line. The install review warns that building the game will not make the mod
work, instead of saying the game needs building again. For an installed mod, the launcher reads the DLL's import table
itself and leaves the mod's hook sites out of the merged build site list and the page's build prompts. This check was
added after the in-game check above; it is covered by launcher unit tests and the `--compat` output, not by a new
in-game run.

**Update, 2026-12-27 (runtime DLL and activation).** The error 126 above is specific to a single-executable developer
build: a Windows release package carries the prebuilt runtime under `engine/weavecore/tools/build/` (`weavecore.dll`,
`sdk/weavecore.lib`, the stub sources), and **Build the game** produces a player build whose `weavecore.exe` imports
`weavecore.dll` and which the launcher copies beside it (`player_build::stage_runtime`). That DLL exports the runtime
interface of `game-build/weavecore/src/weavecore_rt.def`, including `call_indirect` (`void call_indirect(Ctx*, uint64_t)`, the
same signature as `recomp/include/nxrecomp/ctx.h`). Verified on 2026-12-27 with the exact 1.00.05 package (MD5
`619d3e371d011a431abb15bc3b89ce49`): `LoadLibraryExW(G0.dll, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR |
LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)` fails with error 126 when no `weavecore.dll` is beside it, and succeeds with
EmblemWeave's built `weavecore.dll` beside it; `nxmod_init`, `nxmod_early` and `weavecore.dll!call_indirect` resolve, and
`SHELL32.dll` (`CommandLineToArgvW`) is the only other import. The runtime also leaves a mod's RomFS overlay out when
its code mod failed to load or declined at load (`code_mod_inactive`, `runtime/docs/MOD_INTERFACES.md`, test
`svc_fs_romfs.romfs_overlay_of_an_inactive_code_mod_is_left_out`), so the partial activation seen in the 2026-12-23 run
(overlay active, no DLL, no hooks) cannot recur on any build. **Not re-run in game yet:** the title screen, mod menu and
mod features with the player build and the merged 5,439 sites; the run above had no `weavecore.dll` beside `weavecore.exe`.

## 2026-12-17 API, Linux and audit update

- **Inventory scope.** The GameBanana audit covers the 14 exact `EmblemWeave` listings in game 26274 (IDs 745342,
  744264, 744023, 741943, 745602, 743199, 743629, 742827, 744008, 749630, 743476, 744205, 748445, 745461) plus related
  searches (`fefw-recomp` 32 results, `ObeliskChamber` 6, `Trinity` 1). Classification is by package contents and source
  or binary inspection, never by DLL/`.sites` presence alone. Twelve target EmblemWeave; #13 and #14 target other
  launchers. The launcher keeps GameBanana links, original author metadata and user-initiated downloads/updates, and no
  third-party binary or source is redistributed in this repository. Fields a listing did not expose (such as an
  explicit supported game version, a public source link, or install steps beyond drop-in/rebuild instructions) are
  recorded as not stated rather than guessed; the detailed per-mod findings and evidence are in the sections below.
- **NxModApi 7 notices.** The runtime appends `notice(api, level, text)` and exposes `nxp.notice` version 1. Trinity's
  adapter forwards both, advertises `NXP_CAP_NOTICE` only when the host provides it, and falls back to logging when it
  does not. Existing NxModApi 3–6 mods keep their ABI. Queue policy, UTF-8/line limits, thread safety and shutdown are
  documented in `engine/weavecore/runtime/docs/MOD_INTERFACES.md` and Trinity `docs/NXP.md`/
  `docs/DEVELOPING.md`; the overlay draws notices in the presented frame and pauses expiry while the F1 menu is open.
- **Linux source ports.** Trinity `ports/` contains eight upstream NxModApi mods built as ELF `.so` modules
  (One Tend, Inventory 9,999, Just Take Me There, Please No More Clicking, Carry Weight, Quick Save, Turn Control,
  Level-Up Reroll) under their upstream licenses (GPL-3.0-or-later, except Level-Up Reroll MIT). Windows-only DLLs
  without source (Bust Slider) and the Windows GUI/COM wardrobe remain unported; PE execution on Linux is not claimed.
- **What was run on 2026-12-17 (Linux x64, headless).** Runtime `nxrt_tests`: `mod_notice` 10/10, `nxmod_nxp` 12/12,
  `mod_api` 16/16 plus one skip, and `mods_report` 7/7. With `NXRT_TEST_REAL_PORT` set to each of the eight Linux
  ports, `mod_api` ran 17/17 each time: each real port was copied into a mod folder, loaded through the real
  `dlopen` loader, recorded in `weavecore.mods.json` as loaded/waiting with no error, and cleaned up. The gfx overlay test
  `gfx_overlay` ran 8/8, including a real `make_mod_api` notice drawn into the presented frame (15,379 changed pixels,
  all in the top-right card area). Launcher `cargo test --release -p emblemweave` with `TRINITY_ROOT` set: 1,261
  passed, 0 failed, 27 ignored, plus 2 integration tests; Python packaging/release tests: 111 passed. Trinity CTest:
  27/27 at that time, including `notice_demo_host_test`, `notice_demo_fallback_host_test` and `nxmod_adapter_api3`–`api7`
  (the Linux suite now has 34 tests after adding `modweave_byte_cli`).
- **Not verified.** No decoded game data or engine build exists on the audit machine, so no mod is gameplay-verified,
  and no live window/exclusive-fullscreen notice was observed. Both checked-in 0.3.0 payloads,
  `assets/trinity/Trinity.dll` and `assets/trinity/libTrinity.so`, carry the version marker and API 7 notice support.
  The Windows DLL was not rebuilt or runtime-tested on this machine because no Windows SDK/compiler is available here.
  The Mods page improvements are covered by parser/unit tests and compilation, not by viewing the page.

| Evidence level | Where it applies here |
| --- | --- |
| Source inspected | All published mod sources read earlier; inventory table below. |
| Compiled | Trinity Linux core, examples, eight Linux ports; runtime tests/fixtures. Windows build not done here. |
| Packaged | Both bundled Trinity 0.4.0 payloads are validated by package tests; Windows runtime execution was not tested here. |
| Detected | Launcher scans and compatibility tool inspect installed/package folders. |
| Loaded | Eight real Linux port `.so` files loaded by the runtime loader test; test fixtures loaded in runtime tests. |
| Initialized | Notice fixture and test mods returned from `nxmod_init` in runtime tests; real ports loaded/waiting only (init not invoked by the loader test). |
| Rendered | Notice card drawn in the headless overlay frame test; not observed in a live game window. |
| Functionally exercised | Notice queue/priority/coalescing/shutdown, adapter forwarding, packaging validation, parser tests. |
| Gameplay verified | **None.** No decoded game data or engine build on the audit machine. |

## Links in the F1 menu

The Mods tab opens a source link for a mod that has one. GameBanana installs link to their mod page; the mods that do not
come from that page link to their own project, and the menu checks the address first (https on github.com or
gamebanana.com only):

| Mod | Link |
|---|---|
| Trinity Core (installed as `TrinityCore`) | https://github.com/XiONDiGiTaL/Trinity, from the `source` in its own `emblemweave.json` |
| Trinity | the same repository, its authoritative source |
| UNBURGER (`_FEFW-UNBURGER-Honorifics`, `_FEFW-UNBURGER-No-Honorifics`) | https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger, named in the engine because the install records an empty source |
| Any mod whose record names another host | no link: the address is refused rather than opened |

Runtime test group `svc_mod_info` covers these rules; whether the button is on screen was not observed yet (the F1 menu
did not open in the attract/story states used on 2026-12-10).

## Package compatibility classes

`apps/emblemweave/src/modmanifest.rs` reads a package's unified manifest
(`emblemweave.json`, with `plugin.json` as a legacy fallback; see
[MOD_FORMATS.md](MOD_FORMATS.md#unified-manifest-and-compatibility-classification))
and classifies it over the existing package detection in
`apps/emblemweave/src/modclass.rs`. It does not replace the inventory below,
Trinity's compatibility tool, or gameplay verification. `--preview PATH`
prints the class and its reasons for each choice.

| Class | What it means |
| --- | --- |
| **Directly compatible** | Detected parts are installable and all stated requirements that the host could check are met, with no adaptation outstanding. |
| **Needs filesystem or asset adaptation** | Package detection used an existing layout adaptation: `g0-data/` or a bare RomFS folder installed as `romfs/`, `lib/*.so` or `exefs_patches/` installed as `exefs/`. |
| **Needs patch conversion** | The package holds a patch for another game build than the host's `main` build, with no other installable part. The patch needs conversion before it applies. |
| **Needs an API compatibility layer** | Code targets the NXP/Trinity compatibility API (NXP version 1 on this host). NxModApi code is not put in this class. |
| **Needs runtime hook adaptation** | Code ships hook sites (`*.sites`) that the game build must merge before the hooks work. |
| **Partially compatible** | At least one part is installable, but unsupported files remain, a declared package part is missing, a patch for another build sits beside working parts, or code for another platform sits beside RomFS content. |
| **Fundamentally incompatible without porting** | No supported part is detected, a native library is built for another platform (for example a Windows DLL on Linux), or a stated requirement cannot be met on this host: platform, game version, runtime, API, required capability, missing dependency or active conflict. |

The classifier uses the host facts in `modmanifest::Host`. `Host::current()`
reports the current platform, the EmblemWeave runtime's own API facts (its
NxModApi table version 7 with the append-only older versions 1–7, NXP version
1), the `emblemweave` runtime ID, and the capabilities the runtime serves
(`nxp.host`, `nxp.nxmod`, `nxp.notice`, `nxp.graphics`). These are local host
facts, not a claim of official upstream NxModApi 7 certification. Package
preparation adds the user's extracted `main` build ID and the platform of each
accepted native library (`.dll` is `windows`, `.so` is `linux`) when they are
available.

`--preview` and package preparation check the platform, runtime, API,
capabilities, detected code platform, and current `main` build ID. They do not
read the installed mods folder or the game update version, so dependencies,
conflicts and update-version constraints are reported as not checked there. A
caller with those facts fills `Host::active_mods` and `Host::game_versions` to
check them.

- Supported game versions, APIs and runtimes are alternatives: one match is
  enough. All dependencies and required capabilities must be present, and no
  declared conflict may be active. IDs and names match without regard to case.
- A check is skipped with a reason when the host does not know the fact:
  game version/build, capabilities, or the active mod list. The classifier does
  not guess a missing fact or fail a mod for it.
- If several classes apply, blockers come first, then partial compatibility,
  then patch mismatch. Otherwise the adaptation order is runtime hook, API
  layer, asset layout; every applicable reason is still listed.

The tests are the `modmanifest::tests` cases in
`apps/emblemweave/src/modmanifest.rs` and the prepared-package cases in
`mods::tests`. They cover legacy manifests, unified fields, `plugin.json`
fallback, malformed input, every class, requirement blockers, skipped checks,
detected code platforms and per-choice manifests. Classification is
package-level evidence, not a gameplay test: it does not establish that a mod
runs, behaves correctly with other mods, or is stable in the game.

Package preparation fills `Host::active_mods` from the enabled installed mods
(`modmanifest::active_mod_identities(root)`) so declared dependencies and
conflicts are checked against what will actually load at the next start.
Disabled folders (leading `-` or `_`) are excluded. This is still an
install-time check: a manifest can be incomplete or wrong about its own code,
so the runtime's F1 Mods page and mods report also show live load state,
manifest errors, API range mismatches and compatibility problems from the
loaded runtime (see [MOD_INTERFACES.md](../engine/weavecore/runtime/docs/MOD_INTERFACES.md)).

Runtime compatibility failures are enforced before code libraries load, not
silently skipped: invalid manifests show `invalid manifest: <file>: <reason>`;
API range mismatches show `requires NxModApi <tokens>; this runtime provides
NxModApi 7` or the matching message for `nxp:`; a missing required runtime or
capability, missing or ambiguous dependency, active conflict (both sides),
duplicate identifier, dependency cycle, transitively rejected dependency and
incompatible game build each reject the mod with their own reason in F1 and in
the mods report's `compatibility_errors` array. A manifest without an `nxmod:`
token does not constrain the NxModApi version. A stated
`supported_game_version` is checked against the authoritative ExeFS main NSO
build ID when available; a mismatch rejects the mod, while an unknown build or
the labeled exefs fingerprint is shown as the unverified warning `game version
requirement not checked by the runtime...`. Optional capabilities not provided
and folders with no manifest (the explicit legacy policy) produce warnings and
the mod stays eligible. The full policy is in
[MOD_INTERFACES.md](../engine/weavecore/runtime/docs/MOD_INTERFACES.md).

## Status vocabulary

| Status | Meaning here |
|---|---|
| **Verified** | The mod's actual functionality was exercised in the running game. |
| **Automated** | Launcher-level or harness tests passed on the real package; the game was not run. |
| **Partially Verified** | Source or package inspection established specific properties; no install or run. |
| **Untested** | No meaningful check yet. |
| **Incompatible** | A reproducible incompatibility exists. |
| **Blocked** | Testing cannot proceed for a stated missing requirement. |
| *n/a* (Trinity column only) | The mod has no Trinity or NXP dependency, so there is nothing to be compatible with. |

**Live in-game verification: Blocked for every mod in the 14-mod inventory.** The 2026-12-04/06 audit machine had no
decoded game data and no engine build, and obtaining or copying a dump was out of scope. No inventory mod is called
Verified, no inventory mod's gameplay behavior was observed, and no claim is made about runtime stability, memory,
input, rendering or save data for them.

**Update 2026-12-17:** the native Linux runtime now loads native `.so` code mods, and the launcher installs `.so` packages
and recognizes Trinity's `lib/libTrinity.so`. A Windows DLL still does not load on Linux. The runtime still has no way
to drive the game from the title screen on the test machine (no input-injection tool), so a live mod run is not yet
verified. See *Native Linux* below.

**Update 2026-12-23:** an in-game check ran on Windows for Firebird's Weave, a mod reported in issue #151 that is not
in the inventory. Its result is **Incompatible**: the DLL failed to load and the game crashed at the title screen with
the overlay loaded. The restored build reached the title screen with no crash. See *Firebird's Weave (issue #151)*
above. The inventory mods remain without an in-game result.

**Update 2026-12-26:** an in-game check ran on Windows for Chore-less V1.5 (GameBanana 756081), also outside the
inventory, on EmblemWeave 0.1.48-beta.2. Its IPS32 patch was built into the game, the mod and Customizer load, the
Dagsion Quick Menu opens on hold +, the Perch menu lists Boons of Salvation, and the combined list opens with working
toggles (one rule changes the hub's Clash count); the same save was also run in the unmodified baseline. Inventory →
Customize crashes the game (2 of 2 runs). See *Chore-less (mod 756081, V1.5)* above. The inventory mods remain
without an in-game result.

## Native Linux

**Native ELF `.so` code mods load on Linux; Windows code-mod DLLs do not.** The runtime loads every `*.so` in a mod's
`exefs/` or `lib/` folder with `dlopen`/`dlsym` and calls its `nxmod_init` (and optional `nxmod_early`) through the same
`NxModApi` version 7 table as Windows (`runtime/src/services/mods_dll.cpp`). A Windows `.dll` is still refused with
`Windows code-mod DLLs cannot be loaded by the native Linux runtime; install a Linux .so build` and stays listed but
inert. The launcher classifies `exefs/*.so` and `lib/*.so` as code mods, installs a package's `lib/*.so` under `exefs/`,
and recognizes an installed `lib/libTrinity.so` (Trinity's Linux payload). See `docs/NATIVE_PLUGIN_ABI.md`.

Consequences for this inventory:

- **The eleven Windows code mods (#1–#3, #5–#10, #12, and the DLL in #11) still cannot run on a native Linux build as
  shipped.** Their install path works, but the game never loads a Windows DLL. A Linux build of the same mod (`.so`
  against `nxrt/mod_api.h`) loads through the new path; none of these packages ships one yet. Do not read a Linux run of
  EmblemWeave as evidence for any of them.
- **RomFS-only content and `.ips` / `.ips32` / `.pchtxt` patches are not affected by the DLL limit** (#4 PlayStation
  Prompts is the only pure-RomFS entry here). None was installed in the 2026-12-14 run, so that is the code path, not a
  tested result.
- **Hook sites still need a rebuild.** A native `.so` that uses `hook_inline`, `hook_mid` or `hook_entry` needs its
  `exefs/*.sites` merged into the game build, as on Windows. The loader names missing sites in the log and on screen.
- **The native loader is build- and test-verified, not gameplay-verified.** `nxrt_tests mod_api` loads a real `.so`
  fixture from `exefs/` and `lib/` on Linux; no real game session with a native mod has been driven past the title
  screen yet.
- **Windows stays the platform to verify the existing DLL mods on.** The Windows runtime loads those DLLs; the Windows
  side of 0.1.47 is CI-verified for compilation and packaging only (no host for a run).

**What would move a row from Automated to Verified on Linux:** the mod ships an ELF `.so` build, the game is built with
its sites merged, and the game is driven past the title screen by hand or by tooling that can inject input.

## Inventory and status

| # | Mod | Author | Version | Structure | EmblemWeave | Trinity / NXP | Evidence |
|---|---|---|---|---|---|---|---|
| 1 | [Carry Weight - Better Build & Build+](https://gamebanana.com/mods/745342) (745342) | ebo900 | 1.0.0 | Code mod: `nxmod_early` + `edit_file("GameData/Skill.bin")`; no hook sites | Automated | n/a | Real package installed through `prepare`/`finish` (`exefs` only, no build). Source read: NxModApi v3 (`edit_file`/`alloc`/`free_mem`), SHA-256 of the stock table plus four 16-byte code guards, declines cleanly when they do not match |
| 2 | [One Tend Max Mount Affinity](https://gamebanana.com/mods/744264) (744264) | javado | not stated | Code mod, declares "DLL mod API v2 or later"; the package carries `source/one_tend.cpp` | Automated | n/a | Real package installed (`exefs` only, no build). Source read, and the shipped 3.5 KB DLL matches it: mod API ≥ 2 with `size ≥ 0x70`, an 8-byte Stable signature, then a command-table patch; see the static inspection section |
| 3 | [Inventory 9,999](https://gamebanana.com/mods/744023) (744023) | ebo900 | 1.0.0 | Code mod | Automated | n/a | Real package installed (`exefs` only, no build). DLL read: only `nxmod_init`; requires mod API ≥ 2 and `size ≥ 0x70`, matches `game_id` against `fefw`, checks five addresses with `is_function`, then patches a vtable slot with `make_function`/`make_writable` |
| 4 | [FEFW PlayStation Prompts](https://gamebanana.com/mods/741943) (741943) | Dallon Avery | 1.0 | Asset-only RomFS, 12 variants | Automated | n/a | Real package: 12 choices recognized as platform builds, so the launcher picked the recommended one (`1 - Button Prompts / Cross confirms (EmblemWeave) / PS Prompts - DS4 Dark, Label [Cross]`) and installed it; RomFS only, no build |
| 5 | [Quicksave](https://gamebanana.com/mods/745602) (745602) | dg^ | 1.0.0 | Code mod (input, save file); source shipped | Automated | n/a | Real package installed (`exefs` only, no build). Source read (460 lines): mod API ≥ 2 gate, `Auto` identity check plus six `is_function` checks, Shift-held keys, settings and quick file beside the mod, no shutdown export |
| 6 | [Universal in game Wardrobe & Appearance Editor](https://gamebanana.com/mods/743199) (743199) | ebo900 | 4.0.7 | Code mod (F8) | Automated | n/a | Real package installed (`exefs` only, no build). DLL read: exports **`nxmod_early` and `nxmod_init`**; early needs mod API ≥ 3 and `size ≥ 0xb8` plus six members; it registers **no site hooks at all** and hooks by vtable patch instead (`make_function` + `make_writable`); F8 and compatibility notes below |
| 7 | [No More Clicking!](https://gamebanana.com/mods/743629) (743629) | ebo900 | 2.0.0 | Code mod: vtable hooks, no hook sites | Automated | n/a | Real package installed (`exefs` only, no build). Source read (2137 lines): NxModApi v2+ checked against `sizeof(NxModApi)`, `game_id == "fefw"`, instruction signatures plus vtable/RTTI validation, every failure path declines cleanly before patching |
| 8 | [Turn Control](https://gamebanana.com/mods/742827) (742827) | dg^ | 0.3.0 | Code mod (input, menu); source shipped | Automated | n/a | Real package installed (`exefs` only, no build). Source read (909 lines): mod API ≥ 1 gate, schedule-RTTI build check, panel needs ≥ 4 and a big enough table, ignores keys while Shift is held, no shutdown export |
| 9 | [Just Take Me There!](https://gamebanana.com/mods/744008) (744008) | ebo900 | 2.1.0 | Code mod | Automated | n/a | Real package installed (`exefs` only, no build). DLL read: only `nxmod_init`; requires mod API ≥ 2 but checks **no `size`**, null-checks five members one by one, then `is_function` × 24 and `make_function` × 14 to hook three gmap descriptor tables |
| 10 | [FE3H Characters (+ Character Loader)](https://gamebanana.com/mods/749630) (749630) | dg^ | 1.2.0 | Loader DLL + `.sites`; character packs are RomFS + `charloader/` data | Automated | n/a (see below) | Loader and the real Edelgard 1.2.0 pack installed through `mods::prepare_dir` + `finish`: `.sites` parse, 465-file install, `charloader/` kept |
| 11 | [Bust Slider](https://gamebanana.com/mods/743476) (743476) | saere | 1 | Code mod + one `entryhook 0x71010a2280` for build `DB93…FE77`; DLL only, no source | Automated | n/a | Real archive; site merged into the build list, prompt clears when the built marker carries it, stays clear on rescan; DLL read: only `nxmod_init`, `hook_entry` at the same address, panel only at mod API ≥ 4 |
| 12 | [Level-Up Reroll](https://gamebanana.com/mods/744205) (744205) | javado | 1.1 | Runtime patcher, needs a rebuild | Automated | n/a | Real package installed and reported `needs_build = true` (2 files: DLL + `.sites`). DLL read: only `nxmod_init`; rejects version 0 and `size < 0x60`, then verifies the 4-byte signature at both of its `.sites` addresses before registering two `hook_inline` callbacks |
| 13 | [Increased skill limit](https://gamebanana.com/mods/748445) (748445) | dg^ | 1.0 | Targets fefw-recomp / Obelisk only | Blocked | n/a | No EmblemWeave package exists to test; the author states a pull request for EmblemWeave is planned |
| 14 | [Appearance Studio](https://gamebanana.com/mods/745461) (745461) | Faendra | 1.2.1 | Targets Obelisk Chamber 0.3.2+ | Blocked | n/a | No EmblemWeave package exists to test; its own instructions require disabling the F8 wardrobe (#6) |

Twelve of the fourteen target EmblemWeave, and all twelve now install through the launcher. #13 and #14 are included
because the search matched them, not because they run here.

### Install results (2026-12-04)

Every playable download went through `prepare` and then `finish`, the way the Mods page does, with the launcher's own
variant choice. Nothing was written to a game folder: each install went to its own temporary `mods/` directory, read
back with `list`, and was deleted afterwards.

| Package | Choices | Picked | Result |
|---|---|---|---|
| `carryweight-v100.zip` | 1 | n/a | Installed; `exefs` only, no build |
| `onetend-v100.zip` | 1 | n/a | Installed; its source and README kept as extras |
| `inventory9999-v100.zip` | 1 | n/a | Installed; no build |
| `psprompts-v100.zip` | 12 | `1 - Button Prompts / Cross confirms (EmblemWeave) / PS Prompts - DS4 Dark, Label [Cross]` | Installed; the 12 variants are platform builds, so one was selected rather than all |
| `wardrobe-v407.zip` | 1 | n/a | Installed; no build |
| `nomoreclicking-v200.zip` | 1 | n/a | Installed; no build |
| `autotravel-v210.zip` | 1 | n/a | Installed; no build |
| `levelupreroll-v110.zip` | 1 | n/a | Installed; `needs_build = true` |
| `bustscaler-ew-1911859.zip` | 1 | n/a | Installed; `needs_build = true` |
| `charloader-1.2.0.zip` | 1 | n/a | Installed; `needs_build = true` |
| `cl-file-1918728.zip` (Claude pack) | 1 | n/a | Installed; RomFS and `charloader/` data |
| `cl-file-1918729.zip` (Edelgard pack) | 1 | n/a | Installed; RomFS and `charloader/` data |
| `turncontrol-030-1904422.zip` | 1 | n/a | Installed; no build |
| `quicksave-100-1904415.zip` | 1 | n/a | Installed; no build |

**Failures: none among the packages the launcher offers.** The only two archives that fail are the source-only
downloads, and they fail by design: `carryweight-1.0.0-src.zip` and `nomoreclicking-2.0.0-src.zip` are refused by
`prepare` with `no romfs folder, patches or game files were found in it`. The launcher already filters those out of a
mod's download list (`GbFile::source_only`), so this shows the same decision holds one layer lower rather than
a defect. A third archive tried earlier, the Character Loader source set, behaves the same way.

### Why the Trinity column is empty

Trinity 0.4.0 serves `trinity.registry` v1 and the NXP host table, but **no mod in this inventory uses either at run
time**. Since 2026-12-06 the game runtime also answers `nxp.host` v1 through `get_interface` (it was documented as
available but registered by nothing, so it returned NULL): a code mod can now name the host it runs in (a game build reports the launcher's product, `emblemweave`; the id is a build
input, so the same runtime built for another host names that host),
read the `NxModApi` and NXP ABI versions and see which capabilities are advertised. The table carries the
appended `game_language` member, Trinity's canonical BCP-47 tag for the game's configured language (`en-US`, `ja-JP`,
`zh-Hant`, …), with `NXP_CAP_GAME_LANGUAGE` set; a build whose profile names no language publishes the short table
instead, and a mod then uses its own default. Eleven are NxModApi DLLs or `.sites` hooks, one is asset-only, two target other launchers.

The one exception is worth stating precisely: the **Character Loader 1.2.0** package ships `source/trinity/registry.h`
and `source/trinity/registry_client.h`, but **no source file in the package includes them**: its `char_loader.cpp`
never calls `provide`, `lookup` or `trinity_get_interface`. The shipped `char_loader.dll` therefore does not touch the
registry, and works with Trinity present, absent, or switched off. That is a package-level fact, not an assumption: the
two headers are the only files in `source/` that mention "registry".

## Canonical `trinity.registry` and the fork divergence

**Trinity 0.4.0 as built from this repository is the canonical `trinity.registry`.** The published v1 is:

```c
TrinityRegistryEntry:  size, version, provider, name, interface_version, table
TrinityRegistryApi:    size, version,
                       provide, lookup, withdraw, list, generation, result_text, check_name,
                       withdraw_provider            /* appended after v1 was proposed */
```

`TRINITY_REGISTRY_ENTRY_V1_SIZE` ends at `table`; `TRINITY_REGISTRY_API_V1_SIZE` ends at `withdraw_provider`. Members
grow only by appending. `tests/registry_test.cpp` pins this order, those two sizes and the interface string, both with
`static_assert` and at run time, so a drift in this header cannot pass the build or `ctest`.

**Documented divergence, not supported.** Mikel's fork of Trinity (committed before upstream added its own registry)
publishes a different layout under the *same* interface name and *same* version 1:

| | Trinity 0.4.0 (canonical) | Mikel's fork |
|---|---|---|
| Interface / version | `trinity.registry`, `1u` | `trinity.registry`, `1u` |
| Entry fields | `size, version, provider, name, interface_version, table` | `size, version, name, provider, interface_version, order, table` |
| Entry size macro | 40 bytes on x64 (`table` at +32) | 48 bytes (`table` at +40) |
| Error codes | negative (`-1`…`-8`), `0` is OK | positive (`1`…`6`), `0` is OK |
| API members | the eight above | the first seven; no `withdraw_provider` |

What that means in practice: `provide`, `lookup`, `withdraw`, `generation` and `check_name` sit at identical offsets
with identical signatures, so a consumer built against the fork's header can publish and look up tables against our
runtime. `list()` cannot: the entry layouts swap `provider`/`name`, the fork's stride is 48 while ours writes 40 bytes
per entry, and an `order` field reads the table pointer. `result_text()` receives positive codes it does not know.

This launcher and Trinity **will not** serve a second layout, add an alias, or accept a shim for the fork's v1: one
interface name at one version has one ABI here, and the fork is the party that diverged. The remediation belongs to the
consumer: compile against this header, or publish under its own name (for example `mikel.charloader.registry`). No
mod in the inventory is affected today, because the only package that carries those headers never includes them.

## Dependencies and version requirements

| Requirement | Where it comes from | What EmblemWeave does |
|---|---|---|
| EmblemWeave version | mod pages state 0.1.41–0.1.46 | Not enforced for local archives: no page metadata. GameBanana installs read the page. |
| NxModApi version | DLLs check `api->version` themselves (`>= 2` or `>= 3`) | Runtime is **7**; members are appended only, so v2/v3 mods work. |
| Trinity | Character Loader needs it if it used the registry (it does not) | Trinity 0.4.0 is bundled and updated by the launcher. |
| Hook sites | `exefs/*.sites` with `@nsobid` | A site for another build ID is ignored; a site outside `main`'s code stops the build with file and line. |
| Game update / build ID | stated on most pages (131072) | Read from `game/dump/exefs/main`; mismatched `@nsobid` sites are filtered, not applied. |
| Rebuild | mods with `.sites`, patches, or a runtime patcher | `needs_build` at install, then `weavecore.sites` vs the merged list on the Mods and Overview pages. |

## Documented conflicts between mods

These are stated by the authors, not observed here (live testing is Blocked):

- **Quicksave (#5) and Turn Control (#8)** both use **F5**. Turn Control 0.3.0's source ignores any key while Shift is held (`turn_control.cpp:246`) and Quick Save requires Shift, so the two as shipped do not collide; the Quick Save README tells users with an older Turn Control to re-download it.
- **F8** is claimed by the wardrobe (#6), by Turn Control's panel (#8) and by the appearance workflow (#10 needs
  "F8 Appearance Compat" with the 4.0.7 wardrobe, otherwise it reports "Editing is disabled").
- **Wardrobe (#6) and Appearance Studio (#14)** are mutually exclusive; #14 requires disabling #6.
- **#10 ships its own F8 handling** and needs the mod order described in its README when combined with #6.
- **#6 warns not to run the old `EmblemWeaveAppearance` mod** alongside it.
- **RNC Edelgard** conflicts are reported by #10's author for the Edelgard character pack.

None of these combinations was run. Treat them as author statements until someone plays them.

## Static inspection: Turn Control, Quick Save, Bust Slider

Read on 2026-12-04. Turn Control 0.3.0 and Quick Save 1.0.0 both ship `src/` in their archives, so those findings
come from their own code at the line numbers given. Bust Slider ships only a DLL, so its findings come from the PE
export/import/string tables and from reading the `nxmod_init` prologue at RVA 0x1000 by hand. Nothing was installed or
run for this section.

### Turn Control 0.3.0: `turn_control.cpp`

| Area | Finding |
|---|---|
| Version guard | `nxmod_init` declines with `-3` when the API is null, `version < 1`, or `log`/`is_mapped`/`on_frame` are missing (line 876). Settings need `version >= 3` and `write_file` (882); the panel needs `version >= 4` **and** `size >= offsetof(panel_visible) + 8` (898); the Obelisk list screen additionally needs the process to be `ObeliskChamber.exe` **and** `version >= 4` (675). On 0.3.0 (version 7, `size = sizeof(NxModApi)`) every gate passes and the Obelisk union member is never read, because `on_obelisk()` is false for `weavecore.exe`. |
| Build guard | `known_build()` accepts the image only if `main+kScheduleVtable-8` points at `main+kScheduleTypeinfo` and that typeinfo's name is the string `N4game12_GLOBAL__N_14ImplE` (131-139), otherwise `nxmod_init` returns `-2`. This is a real guard, but it checks **one** RTTI name; the other hard-coded offsets (clock `+0x30`, `fnVarFind`, facility records, and the `kVtSystem`/`kVtMouseGuide` vtable slots used by the System sub-menu) are trusted once it passes. |
| Hard-coded paths | None absolute: `settings.ini` is `"%s/settings.ini"` under `mod_dir` (885), and XInput comes from `xinput1_4/1_3/9_1_0.dll` by bare name (268-275). No `%APPDATA%`, no writes outside the mod folder and the game's own heap. |
| Hook conflicts | No inline hooks on our runtime. Keys are polled with `GetAsyncKeyState`, only while the window has focus, only while the Mods panel is closed, and **ignored entirely while Shift is held** (246), which is what keeps F5 clear of Quick Save. The controller combo (LT+RT + D-pad) is read through XInput directly. The only patching is the System-menu vtable wrap (691-700), and that path is skipped whenever a panel exists (900), i.e. always on EmblemWeave. |
| Teardown | No `nxmod_shutdown`; it registers one `on_frame` callback and one panel and never unregisters. Every decline path returns before either registration (876-895), so the host never holds a callback into a half-initialized module. Acceptable because EmblemWeave never unloads a module that started (see below); a future live-disable feature would need a shutdown export. |
| Residual risk | The runtime is identified by exe filename and version number only, and "version ≥ 4 means the panel table" is assumed to hold across runtimes. A renamed exe or a fork with a different v4 table would be treated as EmblemWeave. On 131072 with `weavecore.exe` this does not fire. |

### Quick Save 1.0.0: `quick_save.cpp`

| Area | Finding |
|---|---|
| Version guard | The strongest of the three: `-3` unless `version >= 2` and `call_guest`, `is_function`, `is_mapped`, `on_frame` and `make_writable` are all present and the table is long enough (429); settings need version ≥ 3 plus `read_file`/`write_file` (446); the panel needs version ≥ 4 (≥ 5 on Obelisk) with `add_panel` non-null (453). |
| Build guard | `-2` unless `*(main+kTypeNameAuto) == main+kAutoStr`, the bytes there read `Auto`, and six specific addresses pass `is_function` (434-441). Then `make_writable` on the save-name table must succeed (445). This ties every offset it uses to an identity check, which is stronger than Turn Control's single RTTI name. |
| Hard-coded paths | Save folder is discovered by walking up from `mod_dir` (`\..\..`, `\..\..\..`, `\..`) with `FindFirstFileA`; nothing absolute, and if the walk fails it logs `save folder not found` instead of guessing. `settings.ini` sits in the mod folder. |
| Hook conflicts | Requires Shift for both keys (271), skips input while the panel is open or the window is unfocused, and reads the pad itself. Combined with Turn Control's Shift rule, the F5/F9 pair is conflict-free as shipped. |
| Teardown | No `nxmod_shutdown`; patches only the `Quick`/`000/Quick` save-name strings via `make_writable`, registers `on_frame` after all guards. Nothing needs restoring at process end. |
| Save-data note | It calls the game's own save routine and rewrites the small `Global` save counter, in the game's save folder. Back up saves before use; this is the one mod here that writes player data by design. |

### Bust Slider 1: `BustScaler.dll`

| Area | Finding |
|---|---|
| Exports | `nxmod_init` only. No `nxmod_early`, no `nxmod_shutdown`. |
| Version guard | RVA 0x1000 rejects a null API, `api->version == 0`, a null `game_id`, and each of three `is_function(main+…)` checks; the panel is added only when `version >= 4` and the `add_panel` slot is non-null (`cmp dword [rsi],4` at 0x10c2, null test at 0x10d0). It never checks `api->size`, so a runtime that reports a version but a shorter table would be read past the struct. On 0.3.0 the offsets it uses (`main_base` 0x10, `log` 0x18, `hook_entry` 0x30, `is_function` 0x58, `add_panel` 0xb8) match the header and are in bounds. |
| Hook | It calls `hook_entry(main+0x10a2280, …)` at runtime, the same address its `.sites` declares as `entryhook`. This is a pair, not a conflict: our host's `check_hook` requires the address in the mod's own site list, so the site is the build-time declaration and the runtime call registers the callback; when the build did not include the site, `hook_entry` fails and the DLL logs `failed to hook 0x71010a2280 (run Build the game)` and returns 1 (declined). |
| Hard-coded paths | `"%s/config.txt"` under `mod_dir` only. |
| Teardown | None; the runtime hook is removed by the host only if the mod later declines. No inline patch of its own was found: `VirtualProtect` is imported, but the only visible patch path is `hook_entry`. |
| Unresolved | `GetAsyncKeyState` is imported and no key names appear in the strings, so which key (if any) it polls cannot be established without disassembling further. Treat any key claim about this mod as unverified. |

### Across all three

- **Vendored headers are correct for us.** Turn Control and Quick Save each ship their own `mod_api.h`. I compared
  their `NxModApi` member order against `nxrt/mod_api.h`: identical through `panel_visible`, and ours only appends
  `get_interface` (v6) and `notice` (v7). Their `offsetof` guards therefore describe our table, and their "version ≥ 4" test is the only thing
  standing between them and a runtime with a shorter table.
- **No teardown is not a defect here.** None of the three exports `nxmod_shutdown`, but EmblemWeave only calls
  `FreeLibrary` for a DLL that has no `nxmod_init` export; a module that started stays loaded until the process ends.
  At play mode stop (including window close and F1 quit) the runtime now calls the optional `void nxmod_shutdown(void)`
  export of EmblemWeave's host extension once for every mod whose `nxmod_early` or `nxmod_init` returned 0, in reverse
  load order, then removes its hooks, callbacks and panels; a mod without the export or one that never initialized is
  unaffected. Declining is handled: hooks are removed and the module stays resident.
- **What this does not establish.** That the panel works, that the clock/date writes are correct, that quick save
  produces a loadable save, or that Bust Slider's lift is applied on 131072. All of that needs a game run, which is
  Blocked.

## Static inspection: the remaining code mods

**Sources, up front.** Four of these five ship **no source**: Inventory 9,999, Just Take Me There, the wardrobe and
Level-Up Reroll. One Tend is the exception: its download carries `source/one_tend.cpp` (the page says "Includes source
and README" and the archive contains it), so javado publishes One Tend's code but not Level-Up Reroll's. One Tend's
findings come from that code, cross-checked against its DLL; everything in the table below is binary-only.

For the four binary-only mods, the PE read is the same as Bust Slider's: exports, imports, strings, the entry prologue
decoded by hand, and the call sites immediately around it. That can prove:

- which exports exist (`nxmod_init`, `nxmod_early`, `nxmod_shutdown`) and therefore how the host will start them;
- which `NxModApi` members are called, and the version/`size` floor the mod checks before calling them;
- which game addresses the mod validates, how (a `size` check, `is_function`, an instruction signature), and what it
  logs when a check fails;
- which files and inputs it touches, from the import table and the strings.

It **cannot** prove: what a patched vtable slot or command pointer means to the game, that a signature still matches a
build the author never tested, that the mod behaves as its strings claim, or that the shipped DLL corresponds to any
source. Those limits apply to every finding marked binary-only below, and none of these mods was run.

The four DLL-only packages, read at the PE level:

| DLL | Version gate | API members it reaches | Other static findings |
|---|---|---|---|
| `Inventory9999.dll` (18.9 KB) | `api->version >= 2` **and** `api->size >= 0x70` (112) before anything else; declines with 1 | `call_guest` 0x40, `on_frame` 0x50, `is_function` 0x58 ×5, `make_function` 0x60 ×3, `make_writable` 0x68 ×3 | Compares `api->game_id` with the literal `fefw`; verifies six game addresses with `is_function` (`main+0x652310`, `+0x1a42840`, `+0x8a3300`, `+0x8a95c0`, `+0x65ec20`, `+0x661370`); builds callbacks with `make_function` and unlocks vtable slots with `make_writable`; strings show a fallback (`Failed to allocate expanded Convoy slot buffer; keeping vanilla 999 slots`) and clean aborts (`make_function failed; aborting cleanly`, `Failed to patch vtable slot`) |
| `NativeAppearance.dll` (5.9 MB) | `nxmod_early`: `api->version >= 3` **and** `api->size >= 0xb8` (184), with `edit_file`, `read_file`, `write_file`, `on_frame`, `is_mapped` and `log` all non-null; `nxmod_init` then checks `call_guest`/`is_function` and 16-byte instruction signatures | `log`, `call_guest` 0x40, `is_mapped` 0x48, `on_frame` 0x50, `is_function` 0x58, `make_function` 0x60, `make_writable` 0x68, `edit_file` 0x70, `read_file` 0x88, `write_file` 0x90 | The strongest gate here: it refuses to start on a runtime below version 3 or with a table shorter than `add_panel`. It imports `CreateThread` and `bcrypt`, creates windows, and writes `/native_appearance.settings` beside the mod. **It makes no calls through any hook slot**: `hook_inline`, `hook_mid`, `hook_entry` and `hook_remove` appear zero times in `.text`, directly or via a loaded pointer, so its missing `.sites` costs nothing; it hooks by replacing one vtable slot with `make_function`/`make_writable`. `add_panel` is never called either: the editor is its own window |
| `AutoTravel.dll` (78 KB) | `api->version >= 2`; **no `size` check**; instead null-checks `call_guest`, `is_mapped`, `on_frame`, `is_function`, `make_function` one by one | `is_mapped` 0x48 ×11, `on_frame` 0x50, `is_function` 0x58 ×24, `make_function` 0x60 ×14 | Compares `game_id` with `fefw`; validates six descriptor-table addresses with `is_function` (`main+0x14f4b30`, `+0x14f76c0`, `+0x14f8240`, `+0x14f8700`, `+0x14f88c0`, `+0x14f8be0`) and hooks three of them (`ProcGmapPhaseSeq`, `ProcGmapSelectMove`, `ProcGmapMove`) through `make_function`; asks a Yes/No question with a native dialog built by guest calls, logs `failed to create native Yes/No dialog` if that fails, and declines with `required NxModApi callbacks missing` when a member is absent |
| `level_up_reroll.dll` (146 KB) | Rejects only `version == 0` and `api->size < 0x60` (96) | `hook_inline` 0x20, `call_guest` 0x40, `is_mapped` 0x48, `on_frame` 0x50, `is_function` 0x58 | The tightest build coupling: before hooking it reads four bytes at `main+0x177acf8` and `main+0x177c1bc` through `is_mapped` and compares them with `62 9e bd 97` and `68 b2 43 b9`, i.e. exactly the two addresses its `.sites` declares; it also verifies four more functions with `is_function` (`+0x6e2680`, `+0x6df410`, `+0x77cbc0`, `+0x77cde0`). Its floor is the weakest version gate of the four: anything above 0 is accepted, but the signature check compensates. Imports `GetAsyncKeyState`, `VirtualProtect` and file APIs (`CreateFileW`, `WriteFile`, `FindFirstFileExW`), presumably for its reroll key and a trace file; which key and which path are not visible in the strings, and nothing here proves the trace file is written |

What this establishes and what it does not:

- **Establishes:** every DLL checks the runtime before touching it, the four that compare it match `api->game_id`
  against `fefw`, and none requires a member we do not serve. Each either checks `size` far enough to cover what it calls
  (Inventory 9,999, the wardrobe, Level-Up Reroll, and One Tend at `0x70`) or null-checks the member it uses first (Just
  Take Me There), so none would call past the table end on 0.3.0.
- **Does not establish:** that any of them works in play, that the wardrobe's vtable patch lands on a slot the game
  uses as expected, or what the patched code does.
- **None of these five exports `nxmod_shutdown`**, and none unregisters what it registers (the wardrobe also starts a
  thread). That is harmless under the current host, which never unloads a module that started.

### One Tend Max Mount Affinity 1.0.0: source, cross-checked against its DLL

The only one of the five with code to read, and the binary agrees with it: `one_tend.dll` is 3.5 KB, exports only
`nxmod_init`, contains the 8-byte signature `0x17fffbef9102e000` and the four log strings, and its prologue is the
source's guard (`version >= 2`, `size >= 0x70`, then `is_mapped(main+0x1989a00, 8)`). The findings below are therefore
source-level, not inferred.

| Area | Finding |
|---|---|
| Version gate | `api->version < 2`, or a table shorter than `offsetof(make_writable) + 8`, returns 1 without logging |
| Build gate | Reads eight bytes at `main+0x1989a00` and requires `0x17fffbef9102e000`, then `is_function` on `main+0x1989a00` (the vanilla Tend), `+0x93da00` (bond writer) and `+0x9482f0` (ride-pool store); on any miss it logs `One Tend expects the Fortune's Weave 1.1.0 Stable routine` and declines |
| Attachment | `make_function` builds a guest callback; `on_frame` retries until the Stable's command table is built (lazy-init byte `& 1`, opcode `0x0d` at `main+0x22abb98+0x480`, slot at `+0x490` holding `main+0x1989a00`), then `make_writable(slot, 8)` and the callback is written into the table. No code patch, no site hooks, no `.sites` |
| What it does | Calls the vanilla Tend first (the food is consumed normally), then reads the unit's bond points by walking a sentinel-terminated tree (depth limit 16), compares against the last entry of a thresholds table at `main+0x2219a38` (capped at level 5), and if the value differs calls the bond writer and re-stores the ride in its pool, then writes the total gain into the scene's result field |
| Paths / input | None: no file I/O, no key polling, no windows. It reads and writes only guest memory it validated first |
| Teardown | No `nxmod_shutdown`; the command-table pointer stays until the process ends. The README says a restart is required to install or remove it |
| Honest limits | The single signature proves one function, not the whole command-table layout or the thresholds table; those are checked by the mod's own guards at run time (`One Tend found an unexpected Stable callback.`), never here. The README also states that OpenAI Codex wrote the code, which is a provenance fact, not a compatibility one |

### What the wardrobe depends on, and what the missing sites do not break

Correction to an earlier revision of this document: it said the wardrobe calls `hook_inline`, `hook_mid` and
`hook_entry` and that those calls must fail for lack of sites. That was wrong. The claim came from a byte scan of the
whole file, where data sections happened to contain the call encoding; scanning `.text` alone finds **zero** calls
through slots `0x20`, `0x28` or `0x30`, and zero loads of those slots followed by an indirect call. There is nothing
to fail, so no feature is lost to a missing site.

What its features actually rest on, from its own log strings and the call sites behind them:

| Feature | Mechanism on 0.3.0 | Works? |
|---|---|---|
| F8 desktop Wardrobe window (`F8 opens desktop Wardrobe`, `Native Appearance 4.0.7 (Wardrobe) initialized`) | Its own Win32 windows (`CreateWindowExW`), `GetAsyncKeyState`, one `on_frame` callback | Yes: no host hook involved |
| Five Wardrobe scopes replacing the game's context selector (`native context selector replaced tiers with 5 Wardrobe scopes`) | Single vtable slot patch at RVA `0x287af`: `is_function(slot value)` → `make_function` → `make_writable(slot, 8)` → write the replacement | Yes: all three calls are served |
| Reclass Studio 3D preview, Hub decorations (`Reclass Studio and Hub decorations ready`) | 16-byte instruction signatures compared in `nxmod_init`; on a miss it logs `Reclass Studio guard failed. F8 remains available.` and keeps the F8 path | Build-dependent, not hook-dependent |
| Applying an appearance to the character | `call_guest` (70 call sites) plus `edit_file` (8) on the appearance tables | Yes |
| Settings and favorites (`/native_appearance.settings`, `.wardrobe-favorites`) | `read_file`/`write_file` beside the mod | Yes |
| Mods-window integration | None: `add_panel` and `panel_visible` are never called | Not offered by this build |
## What was actually run

| Check | Result |
|---|---|
| `cargo test --release -p emblemweave` (launcher) | **831 passed, 0 failed, 27 ignored** |
| Real packages through `prepare`/`finish` (`EW_MOD_PACKAGES=<downloads>`) | **14/14 installed**, 2 source-only archives skipped, exit 0 |
| Real Character Loader pack + Edelgard 1.2.0 install through `prepare_dir`/`finish` | Passed; 465 files, `charloader/` retained, `Kind::RomFs` |
| Real Bust Slider archive: `.sites` merge and prompt lifecycle | Passed; `entryhook 0x71010a2280` merged, prompt clears after the marker matches, clear on rescan |
| Archive listing checks (traversal, drive letter, links, 60k entries, 8 GiB) | Passed |
| Trinity `ctest -R registry_state_machine` | **1/1 passed**, including the new ABI pins |
| Static read of #5, #8, #11 (source, headers, PE tables) | Done; nothing executed. Findings in the sections above. |
| Static read of #2 (source + DLL cross-check), #3, #6, #9, #12 (DLL exports, imports, strings, entry prologues) | Done; nothing executed |
| Game run, any inventory mod (2026-12-04/06 audit) | **Blocked**: no decoded data or engine build on the audit machine |
| Game run, Firebird's Weave 1.00.05 (Windows, EmblemWeave 0.1.48-beta.1, 2026-12-23) | **Incompatible**: `G0.dll` failed to load (Windows error 126; imports `weavecore.dll`); crash at the title screen with the 158-file RomFS overlay loaded without the DLL; the restored build reaches the title screen with no crash |
| Game run, Chore-less V1.5 (Windows, EmblemWeave 0.1.48-beta.2, 2026-12-26) | **Compatible in the tested flow, with one crash**: 39,101 IPS32 records applied with 0 conflicts, 288 merged hook sites, mod and Customizer load with 0 missing sites, Quick Menu opens on + in Dagsion, Perch menu lists Boons of Salvation, the Boons of Salvation list opens and its toggles persist (Clash to Skirmishes changes the hub Clash count 3 ↔ 4), Obelisk Chamber and Trade work, 61-minute session with a clean shutdown, Dagsion walked across the town for 6 min 49 s at 60.0 fps with 0 audio underruns, Ch.4 battle resumes (5 player, 3 enemy, 1 neutral unit listed in F1 → Cheats), pre-mod save resumes; **Inventory → Customize crashes (2 of 2)**; other cheat/rule/banes effects, Obelisk Chamber split lists, hub interactions and Retreat untested (see the Chore-less section) |

Package hashes used: Character Loader 1.2.0 `5aea091fcb3587306fec962e3b726746`; Claude pack (1918728)
`b5053ceec546d8b6a8a9ddf107268cb8`; Edelgard pack (1918729) `0a6ce2e6433816057ac6522ad04e8637`; Bust Slider
EmblemWeave file (1911859) `2223e8215ca37c9fddcd53c1025dd57c`; No More Clicking source `e83736723778d5e4277f74386091d931`;
Carry Weight source `ccd682493104d7f45b619e90f93451ef`; Turn Control 0.3.0 `119a663375f15f1fdda4df7d2398d6fc`; Quick Save 1.0.0
`85f67bd76f40a2d672d1a0f7d978f4fe`; Bust Slider DLL `167424` bytes inside `bustscaler-ew-1911859.zip`; Firebird's Weave
1.00.05 `fortunesweave_hn406_mod_10005_recomp.zip` `619d3e371d011a431abb15bc3b89ce49`.

## Method and limits

Method: archives were treated as data. They were downloaded, listed and unpacked only to read them; no third-party
binary was executed outside the game. Sources were read directly where published; for Bust Slider, which ships no source,
the DLL's export and import tables, strings and `nxmod_init` prologue were read. Launcher-level verification used the
real packages against `mods::prepare`/`finish` and the site/build-state functions in tests, not against a live game.
On 2026-12-23 the real Firebird's Weave package was installed through the launcher and launched in the game on Windows;
the engine, hook sites, config and mods were restored afterwards. On 2026-12-26 the real Chore-less V1.5 package was
installed through the launcher's Mods page, the launcher rebuilt the game with its IPS32 patch, and the game was played
on Windows; the same save was then run in the build saved before the install, with Chore-less removed, for the baseline
comparison. The acceptance install was restored afterwards (Chore-less build, both mods, the saved battle state, factory
`controls.ini`).

Limits, stated plainly:

- **No in-game verification of any inventory mod.** Functionality, menus, saves, input interference, rendering and
  long-session stability are all unobserved for the 14-mod inventory. A mod marked Automated is installable and
  API-compatible by test; it is not known to work in play. The 2026-12-23 Firebird's Weave run and the 2026-12-26
  Chore-less run are the in-game results; both are outside the 14-mod inventory. Firebird's Weave's menu and features
  remain unverified; the Chore-less result is limited to the checks listed in its section.
- **No combination testing.** Conflicts above are author claims.
- **Binary reading stops at exports, imports, strings and entry prologues.** That covers Bust Slider, Inventory 9,999,
  the wardrobe, Just Take Me There and Level-Up Reroll. What runs past those prologues (hook callbacks, patched code,
  input handling such as Bust Slider's unresolved `GetAsyncKeyState`) is not analyzed. The remaining code mods
  (Carry Weight, No More Clicking, Turn Control, Quick Save, One Tend, Character Loader) publish sources and were read
  there instead.
- Trinity's NXP paths (input ownership, capture, notices) were not exercised by any mod in the GameBanana inventory;
  they are exercised by Trinity/runtime test plugins and fixtures, not by third-party gameplay.

Next steps that would move a row from Automated to Verified: build the game once, install one mod, run it, and record the log
line `mods: this build's hook sites: N (weavecore.sites)` against the mod's `.sites`; then repeat per mod, then per
documented pair.
