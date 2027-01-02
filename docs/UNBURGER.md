# UNBURGER English retranslation

Status: 9 December 2026. **Supported in EmblemWeave 0.1.47.** This page
describes the `v0.1.0` release of
[Fire Emblem: Fortune's Weave UNBURGER](https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger)
and what EmblemWeave does with it. The release was inspected, installed,
built into the game and run in a window in this tree; its text was seen on
screen (see [Verification](#verification)).

## What the release is

An English retranslation and restoration patch made from the original Japanese
script. It is published in two variants:

| Variant | What it is |
| --- | --- |
| Honorifics | The canonical version. It keeps Japanese honorifics and relationship forms of address. |
| No Honorifics | The same translation, with honorifics and forms of address adapted or removed. |

Both variants hold the same names, terminology, story content and character
relationships. They replace the same game files and **must not be installed at
the same time**. The release targets the supported game build (update 131072, shown as version 1.1.0 in current release notes; the mod page calls it 1.0).

## Support status

EmblemWeave 0.1.47 supports this release. The support covers:

| What | State |
| --- | --- |
| Install from the published archive | Supported: each variant installs as one `RomFS + code` mod through the normal dialog. |
| Detection and variant record | Supported: the variant is read from the archive and kept in the mod's `emblemweave.json`. |
| Both variants on | Supported: one warning names both copies and the shared files, with a button per variant. |
| Switching variants | Supported: the page's button leaves one variant on and the other out of play. |
| The ExeFS patch | Supported: applied to the supported build (update 131072) only; another build is refused with both IDs. |
| In-game text | Supported: the retranslation's text was seen in the running game with each variant (see [Verification](#verification)). |

Not covered: a dialogue line, where the two variants differ in wording, was not
reached. Trinity has no part in this mod; its runtime is not claimed here.

## What the archives contain

One ZIP per variant. Both have the same structure and the same file names; only
their text differs.

```text
FEFW-UNBURGER-<variant>/
  romfs/Msg/USen/*.msbt.zst           519 message tables
  romfs/Layout/Textures/Common.arc.zst   the layout archive the longer text needs
  romfs/Sound/V_EN.bin                 the Japanese voice table
  exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips
```

- The archive holds one folder, and that folder is a normal mod: `romfs/` over
  the game's files and `exefs/` for game code.
- The RomFS files use the names and the zstd frames the game stores its own
  files in (`Msg/USen/Chapter.msbt.zst`), so every one replaces a game file at
  the same path. The patch adds no new paths.
- `exefs/` holds one code patch in IPS32 format, named after the game's main
  build ID. Its three records are applied to the launcher's own uncompressed
  copy of `main` before the game code is lifted.
- There is no manifest, no version file inside the archive and no GameBanana
  metadata. The variant is only in the name: `Honorifics` or
  `No-Honorifics`.

## Install

1. Install the supported game build (update 131072) and complete game setup, so
   `game/dump/exefs/main` is that build (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`).
2. Open **Mods → From archive…** and pick one archive, or drop it on the page.
   The dialog shows one mod; install it. The launcher records which variant it
   installed in the mod's `emblemweave.json`, so a later rename of the folder
   or title does not lose it.
3. Build the game again. The ExeFS patch is applied during the build, so the
   build is required before the patch takes effect.

Install **one** variant. If both are installed and switched on, the Mods page
says so and offers a button for each variant; the button switches the other copy
off.

## What EmblemWeave checks

`apps/emblemweave/src/retranslation.rs` recognizes the patch from its files, not
from a version string:

- a RomFS whose files are mostly message tables (`Msg/<language>/*.msbt` or
  `*.msbt.zst`), with no code DLL, and
- an ExeFS patch named after a game build.

When it recognizes a copy, the Mods page's **Conflicts** section reports:

| Situation | What the page says |
| --- | --- |
| Both variants switched on | Both replace the same files (519 message tables, the layout and the voice table). The later folder wins, so the text is a mix. A button switches to either variant. No Trinity ModWeave composition starts for these files: they are the same paths with different text, so only a switch can decide them. |
| The same variant installed twice | Both copies replace the same files; remove one. |
| The release names neither variant | The launcher cannot tell which version it is, or warn when the other one is installed. |
| The patch is for another game build | The release supports update 131072 only. The code patch is not applied to another build. |
| Message tables without the ExeFS patch | The release's code patch is missing; install the whole archive again. |

The ExeFS patch is also checked at build time: `patches.rs` refuses an IPS file
whose name does not match `main`'s build ID, so a patch for another game build
stops the build with both build IDs in the message instead of being applied at
the wrong offsets.

Switching variants renames each copy's own folder (the engine skips a folder
whose name starts with `_`), so the copy that is off contributes no RomFS file
and no code patch. The next build then uses only the variant that is on.

## Supported format and future releases

The detection reads the layout above, not a version string or a fixed file list.
A later release that keeps this layout (message tables under `romfs/Msg/`, an
archive under `Layout/`, and one ExeFS patch named after the game build) is
recognized the same way. A release that changes the layout, adds a manifest or
ships unpatchable code is not claimed to work; the installer still tries the
archive as a normal mod, and the page reports what it found.

## Known limitations

- **A dialogue line was not reached.** The title screen, the main menu and the
  Continue card were seen in the running game with each variant, and the
  chapter name on that card changes with the mod. A story scene, where the two
  variants differ in wording, was not reached: the reached screens use tables
  the variants share. Whether the longer strings fit every layout is the
  release's own question.
- **The variant comes from the name at install time.** The two variants differ
  in their text, not in their paths, and the launcher does not decode the
  message tables. It reads the variant from the archive, folder or title when it
  installs a recognized copy, and writes it to `emblemweave.json`; a later
  rename keeps it. A copy installed by an older launcher, or renamed before that
  record existed, is not identified and its folder is used as it is.
- **Version 1.0 only.** The upstream release states this, and its code patch is
  named after that build. Another game build is reported, not supported.
- **Upstream calls `v0.1.0` a test release.** Translation and layout problems
  are theirs to fix. EmblemWeave supports the file handling and the in-game
  text described above; it does not vouch for the translation's wording.
- Only the `USen` message folder was inspected; no other language folder is
  claimed.

## Verification

Run in this tree on 9 December 2026 with the two published archives and the
user's extracted RomFS (`<game-dump>/romfs`).

### Automated tests

- `cargo test -p emblemweave --bin EmblemWeave -- retranslation::`: 14
  passed, 0 failed. With `EW_UNBURGER_HONORIFICS`, `EW_UNBURGER_NOHONORIFICS`
  and `EW_FORTUNESWEAVE_ROMFS` set, the suite covers:
  - each variant alone is identified, on, and produces no warning;
  - the build its patch names is the required build, and another build is
    reported with both IDs;
  - both variants on is one warning that counts the 521 shared files, and the
    pair names the two switch targets;
  - each switch leaves only its own variant on, the other folder renamed with
    `_`, and no finding behind;
  - the same variant twice, an unnamed copy, and a copy that says UNBURGER but
    does not hold the release layout are each reported as what they are;
  - message tables without the ExeFS patch are reported as incomplete;
  - a mod that is not a retranslation is left alone;
  - the real archives install as one `RomFS + code` mod each, record their
    variant, replace 519 message tables, and their IPS32 parses to three
    records, is accepted for build `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`
    and refused for another build.
- `cargo test -p emblemweave --bin EmblemWeave -- pages::mods::tests`: 18
  passed, 0 failed, including the new check that a variant pair is not listed
  file by file.
- `cargo test -p emblemweave --bin EmblemWeave -- mods::tests`: 73 passed,
  0 failed, 7 ignored.
- `cargo build -p emblemweave --bin EmblemWeave`: exit 0.

### Launcher UI

The real launcher was run with `--page Mods` and `--scroll`; each image is the
window's own rendered frame (`--screenshot`), 1440x900.

| Image | What it shows |
| --- | --- |
| [launcher-honorifics-on.png](screenshots/unburger/launcher-honorifics-on.png) | Honorifics installed and switched on; No Honorifics installed and switched off; each row names its variant. |
| [launcher-conflict-both.png](screenshots/unburger/launcher-conflict-both.png) | Both variants on: one warning names both copies and the 521 shared files, with **Use Honorifics** and **Use No Honorifics**. |
| [launcher-switched-list.png](screenshots/unburger/launcher-switched-list.png) | After clicking **Use No Honorifics** in the running window: No Honorifics on, Honorifics off. |
| [launcher-switched-conflicts.png](screenshots/unburger/launcher-switched-conflicts.png) | The same run's Conflicts section: "No file is replaced twice". |

The switch was a click on the page's own button, not a rename by hand: the
folders on disk changed from `FEFW-UNBURGER-Honorifics` to
`_FEFW-UNBURGER-Honorifics` while the launcher was running.

### In-game

The game was started normally, in a window, from `%APPDATA%\EmblemWeave\play`
with the built game and the mods folder. Scripted key input
(`NXRT_PLAY_SELFTEST`) pressed Return to leave the title screen and open the
Continue prompt; the engine wrote each presented frame itself
(`[boot] screenshot_at` / `screenshot_every`), so no other window can appear in
an image. The game build carries the release's code patch (both variants ship
the same IPS32), so the baseline below removes only the RomFS text.

| Image | What it shows |
| --- | --- |
| [game-honorifics-title.png](screenshots/unburger/game-honorifics-title.png) | Honorifics on: the title screen, with the release's own label. |
| [game-honorifics-continue.png](screenshots/unburger/game-honorifics-continue.png) | Honorifics on: the Continue card names the chapter **Strange Comrades-in-Arms**. |
| [game-no-honorifics-title.png](screenshots/unburger/game-no-honorifics-title.png) | No Honorifics on: the same title screen. |
| [game-no-honorifics-continue.png](screenshots/unburger/game-no-honorifics-continue.png) | No Honorifics on: the same card, same chapter name. |
| [game-baseline-title.png](screenshots/unburger/game-baseline-title.png) | Both variants off: the same title screen. |
| [game-baseline-continue.png](screenshots/unburger/game-baseline-continue.png) | Both variants off: the same card names the chapter **Unlikely Allegiances**. |

The difference is the mod's text, not another source: the game's own
`Msg/USen/Chapter.msbt.zst` holds "Unlikely Allegiances", and the release's copy
of that table holds "Strange Comrades-in-Arms". The card, its date and its
progress are the same in all three runs.

### Not verified

- **A dialogue line.** The reached screens use tables the two variants share
  (`System.msbt.zst` and `System_Hub.msbt.zst` are byte-identical), so they
  cannot show the wording that differs between Honorifics and No Honorifics.
  315 of the 519 message tables do differ; a story scene was not reached in
  this run.
- **Trinity.** Trinity was not exercised for this work. These images and tests
  say nothing about Trinity's runtime behavior.

### Build and headless run (earlier evidence)

- A real build with the Honorifics variant installed ran the launcher's own
  build job (`--build-engine`, 924 s, exit 0). `patch-audit.json` and
  `patch-state.json` name `FEFW-UNBURGER-Honorifics`, format `IPS32`, three
  ranges and status `applied`, with `patched_sha256` `7ed3cbee…`; the patched
  `game/dump/exefs/main` hashes to the same value, so the code the build lifted
  is the patched code.
- That build's game ran headless for 40 seconds (`weavecore.exe --headless
  --max-seconds 40`, 12,282 frames). `weavecore.log` names the mod's RomFS and reports
  `1 installed RomFS mod(s), 521 file(s) from mods`; the same log says the mod's
  `exefs` patches are left out at run time, which is correct because the build
  applied them.
- The engine's RomFS overlay tests (`romfs_overlays_replace_and_add`,
  `romfs_nup_overlay_replaces_packed_file`) already cover a mod file replacing a
  game file at the same path, including a packed one. They were not re-run for
  this change.
