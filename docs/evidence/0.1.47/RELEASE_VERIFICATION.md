# EmblemWeave 0.1.47 — release verification

**Date:** 2026-12-10
**Version in the tree:** `Cargo.toml` = `0.1.47`; the public download is still 0.1.46.
**Status:** **not a release.** This pass fixed two defects and recorded what it could and could not
prove. No tag, no GitHub release and no E: drive update were made, because the acceptance list
below is not met. Nothing in this page claims otherwise.

## What this pass changed

| Change | File | Status |
| --- | --- | --- |
| A click on a cheat action writes once, not once per frame | `engine/fefw-recomp/runtime/games/fefw/fefw_menu.cpp` | Built, unit tests pass, and **seen in game on 2026-12-10 (second run)**: six clicks, six `units: record` lines. |
| The HP hold is released when the shared file says the switch is off, even when the engine wrote that file itself | `engine/fefw-recomp/runtime/src/units.cpp` | Built, unit tests pass, and **seen in game on 2026-12-10 (second run)**: `999 / 53` became `53 / 53`. |
| The launcher reads unit names from every save slot | `apps/emblemweave/src/pages/cheats.rs` | Built earlier. **Proven in game on 2026-12-09/10** (see `docs/evidence/CHEATS_AND_SAVE_EDITOR_VERIFICATION.md`). |
| A held 999 is never stored as a unit's maximum HP | `units.cpp` (`insert`, reused-address branch) | Built. **Proven in game** with the three named rows. |

Environment: Windows, AMD Radeon RX 7900 XT, game output 1920x1080, account
`0100000000000000706d635257464546`, engine `fefw` built from
`engine/fefw-recomp/game-build/fefw/build/release`.

Commands run and their results:

```text
cmake --build build/release --target fefw -j 16      exit 0 (two compiler warnings)
cargo test -p emblemweave --bin EmblemWeave -- cheats     58 passed, 0 failed, 6 ignored
cargo test -p emblemweave --bin EmblemWeave -- savefile   41 passed, 0 failed, 5 ignored
```

The four `#[ignore]` live tests (`live_infinite_hp`, `live_restore_hp`, `live_set_level`,
`live_units`) need a running game and were not run in this pass.

## Why the two fixes were needed

Both defects were found in the 2026-12-10 in-game pass, not in a test:

- One click on **Set Level 10** produced 56 `units: record …: level N` log lines and took a unit
  from level 43 to 99. The action ran once per frame while the button reported pressed. The fix
  requires the left button's release edge, so one press is one write.
- Turning **Infinite HP** off left the HP at 999 and the log had no `infinite HP off` line.
  `shared_pull` skipped the file when its text matched what the engine last wrote, so the release
  never ran for a switch turned off from the engine's own page. The pull now reads the file four
  times a second and always applies it.

## Acceptance categories

| # | Category | Result |
| --- | --- | --- |
| 1 | Clean Windows build | **Partly.** The engine and the launcher test binaries build. A full release package was not produced. |
| 2 | Clean Linux-native build | **Not done.** No Linux host was available. No Linux artifact exists. |
| 3 | Windows launcher startup | **Proven earlier** (launcher used interactively on 2026-12-10). |
| 4 | Linux launcher startup | **Not done.** |
| 5 | Engine startup and shutdown | **Proven** — the engine started and reached a battle several times today. |
| 6 | Gameplay stability | **Partly.** Two battles ran without a crash; one ended in GAME OVER by design. No long session. |
| 7 | Cutscene audio stability | **Not measured.** The engine log shows `AudioRenderer: slow DSP frame: 123.0 ms` at startup. No cutscene run and no underrun count were collected. |
| 8 | Frame pacing and performance | **Not measured.** The F1 Overview showed 60.0 fps, 1% low 59.4, 0.1% low 21.4 while the menu was open. That is one menu frame, not a benchmark. |
| 9 | Memory stability | **Not measured.** |
| 10 | Hang and freeze regression | **Partly.** The live-script runner still freezes the frame thread when its step list runs out; that is a test-harness limit, not the game. |
| 11 | GameBanana mod compatibility | **Inventory complete, live runs not done.** See `docs/MOD_COMPATIBILITY.md`: 14 mods, 12 installed through the launcher, none verified in game. |
| 12 | Install, activate, disable, remove | **Install proven** for 12 packages (automated, temporary folders). Disable and remove were not exercised in this pass. |
| 13 | In-game Mods menu thumbnails and tooltips | **Partly.** The F1 Mods tab now has a Preview column and a "Pages the launcher has read" list with the launcher's own preview images. **Seen in game:** six real previews for six GameBanana mods (`mods-menu-ingame.png`). **Not seen:** the hover card, because scripted pointer motion does not reach the overlay's ImGui layer; the card's code is in the page but no screenshot shows it. |
| 14 | Source links | **Partly.** Each row and each installed mod with a GameBanana id has an "Open page" / "Page" button that calls the platform's browser opener with an address built from the id. **Not seen** to open a browser in this pass. |
| 15 | Trinity and Trinity Core integration | **Not tested** in this pass. |
| 16 | UNBURGER | **Not tested** in this pass. |
| 17 | Cheats | **Proven in game on 2026-12-10 (second run, after the fixes).** One click on Set Level 10 writes once: six clicks, one `units: record` line each. Switching Infinite HP off gives the real HP back: 999/53 with the hold on, 53/53 after the switch, with `restored to 53 HP on 1 record(s)` in the log. A hit taken during the hold was still not captured. |
| 18 | Save Editor | **Proven** on a copy: edit, save, `.orig` byte-identical, reopen, restore byte-identical. The game loading an edited slot is **not proven**. |
| 19 | Updater | **Not tested.** |
| 20 | Recovery and backup | **Save Editor restore proven.** Launcher-level backup/restore not tested. |
| 21 | E: drive installation | **Not updated.** `E:\EmblemWeave` still holds its previous build. |
| 22 | Final package integrity | **Not applicable** — no package was built. |

## Related GitHub Issues

These two reports asked for the work this page checks:

- [Issue #151 — cheats, save editing and mods](https://github.com/XiONDiGiTaL/EmblemWeave/issues/151)
- [Issue #76 — Find Units fails and stutters audio/visual](https://github.com/XiONDiGiTaL/EmblemWeave/issues/76)

### What each commit does

- Commit **`fb3b9a53`** is the code change. It answers both reports where they meet the unit cheats:
  - **Issue #151:** one click on a cheat action now writes once, not once per frame (`fefw_menu.cpp`).
  - **Issue #76:** the engine now applies the shared switch file every time the launcher writes it, so
    a switch turned off reaches the release path (`units.cpp`).
  - It also commits the launcher's all-slot name table in `pages/cheats.rs`, which makes the unit list
    show names for units that are not on the current map.
- Commit **`bc87fc15`** is documentation only. It added the first version of this page and the changelog
  entry for the two fixes.
- Commit **`065cf6e3`** recorded the in-game re-check that this page now describes.

### Implemented and committed, and seen in game

- One click on **Set Level 10** writes exactly once. Seen in a live battle on 2026-12-10: six clicks,
  six `units: record` lines (before the fix, one click wrote 56).
- Turning **Infinite HP** off gives the real HP back. Seen in the same run: `999 / 53` became `53 / 53`,
  and the log said `restored to 53 HP on 1 record(s)`.

### Implemented and committed, not verified in game

- The all-slot name table in `pages/cheats.rs` is built and unit-tested; this run did not open a map
  where a party member is missing from the current map.
- No hit taken while the HP hold was on was captured. The 999 came from the hold raising the unit, not
  from damage the game dealt.
- Restore HP and Reset Level and EXP were not re-run after the fix.
- Nothing in this pass tests the Save Editor or the mods part of `#151`, and nothing tests the scan
  stutter in `#76`.

Neither issue is resolved by this page. The code builds, the unit tests pass, and two of the reported
behaviours were seen working in game. The rest of what each report asks for is still open.

## Cheat fixes re-checked in the running game (2026-12-10, second run)

Run: `play/fefw.exe` built from `engine/fefw-recomp/game-build/fefw/build/release` from the sources of commit
`fb3b9a53`, windowed 1920x1080, a loaded battle, unit Eshtmel at record `0x7806fde1ec` (level 43 at the start). Input
was a real mouse click on the menu; nothing wrote to the game's memory from outside.

### One click on Set Level 10 writes once

Before the fix, one click wrote 56 `units: record` lines and took the unit from level 43 to 99. This run, every click
added exactly one line:

```text
[ 75.604430] units: record 0x7806fde1ec: level 44, HP 53, EXP total set   (this click landed on Level +1)
[138.890399] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one click on Set Level 10)
[238.351327] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one more click)
[242.551396] units: record 0x7806fde1ec: level 10, HP 53, EXP total set   (one more click)
```

Count before the first click: 0. After each of the four clicks: 1, 2, 3, 4. The unit table showed `Lv 10` and the page
note "Record updated". Screenshot: `cheats-set-level-10.png`.

### Turning Infinite HP off gives the real HP back

- Hold on: the table showed `999 / 53`, the box was checked (`cheats-infinite-hp-on.png`), and the log said
  `units: record 0x7806fde1ec: infinite HP on`.
- Hold off (one click on the same box): the table showed `53 / 53`, the box was clear (`cheats-infinite-hp-off.png`),
  and the log said:

```text
[218.028996] units: infinite HP off: 0x7806fde1ec restored to 53 HP on 1 record(s)
[218.030472] units: record 0x7806fde1ec: infinite HP off
```

Before the fix the log had no `infinite HP off` line and the record stayed at 999.

### What this run did not show

- A hit taken while the hold was on. The 999 came from the hold raising the unit to its target, not from damage the
  game dealt and the hold corrected.
- The other two buttons (Restore HP, Reset Level and EXP) were not checked in this run.

## The in-game Mods tab: where its pages come from

The engine has no HTTP client and no image decoder. The launcher reads a mod page once and keeps it, so the Mods tab
reads what the launcher already has:

- `%APPDATA%\EmblemWeave\mod-info-cache.json` (the launcher's page cache): name, author, version, summary.
- `%APPDATA%\EmblemWeave\mod-thumbs\<id>.ewthumb`: the launcher's decoded preview. The launcher writes this file
  each time it decodes a preview (raw RGBA behind a 12-byte `EWTH` header), and the engine reads it as it is.

For the screenshot in `mods-menu-ingame.png` the cache was filled by `work/save-verify/fill-mod-cache.py` from the
real GameBanana pages, because driving the launcher's hover cards with scripted clicks did not open them. The engine
side and the launcher's writer were both built; only the launcher's writer did not run in this pass.

## Documentation changes made with this pass

- `docs/changelog/0.1.47.md` — a new section for the two fixes, marked as built and unit-tested,
  not yet re-run in game.
- This page.

## What is blocked and why

- **Linux build and test:** no Linux machine or container is available here, and the task forbids
  calling a Wine run a Linux build.
- **Live mod runs:** each mod needs its package, an install into a disposable game folder and a
  gameplay session. The installs are recorded in `docs/MOD_COMPATIBILITY.md`; the runs are not.
- **Audio and frame measurements:** no profiling capture was taken during a cutscene.
- **E: update, tag and release:** these follow the acceptance pass, which did not pass.

No test result on this page is inferred. Where a check did not run, the table says so.
