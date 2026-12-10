# EmblemWeave 0.1.47 — release verification

**Date:** 2026-12-10
**Version in the tree:** `Cargo.toml` = `0.1.47`; the public download is still 0.1.46.
**Status:** **not a release.** This pass fixed two defects and recorded what it could and could not
prove. No tag, no GitHub release and no E: drive update were made, because the acceptance list
below is not met. Nothing in this page claims otherwise.

## What this pass changed

| Change | File | Status |
| --- | --- | --- |
| A click on a cheat action writes once, not once per frame | `engine/fefw-recomp/runtime/games/fefw/fefw_menu.cpp` | Built. Unit tests pass. **Not re-tested in game.** |
| The HP hold is released when the shared file says the switch is off, even when the engine wrote that file itself | `engine/fefw-recomp/runtime/src/units.cpp` | Built. Unit tests pass. **Not re-tested in game.** |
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
| 17 | Cheats | **Partly.** Names, 999 hold and the 999-max fix proven in game. Switch-off and Set Level had failed and are fixed in source but not yet re-run. A hit taken was never captured. |
| 18 | Save Editor | **Proven** on a copy: edit, save, `.orig` byte-identical, reopen, restore byte-identical. The game loading an edited slot is **not proven**. |
| 19 | Updater | **Not tested.** |
| 20 | Recovery and backup | **Save Editor restore proven.** Launcher-level backup/restore not tested. |
| 21 | E: drive installation | **Not updated.** `E:\EmblemWeave` still holds its previous build. |
| 22 | Final package integrity | **Not applicable** — no package was built. |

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
