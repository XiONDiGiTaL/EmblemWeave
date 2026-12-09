# UNBURGER English retranslation

Status: 8 December 2026. This page describes the `v0.1.0` public test release of
[Fire Emblem: Fortune's Weave UNBURGER](https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger)
and what EmblemWeave does with it. The release was inspected, installed,
built into the game and run headless in this tree; its translated text was
**not** seen in a window (see [Verification](#verification)).

## What the release is

An English retranslation and restoration patch made from the original Japanese
script. It is published in two variants:

| Variant | What it is |
| --- | --- |
| Honorifics | The canonical version. It keeps Japanese honorifics and relationship forms of address. |
| No Honorifics | The same translation, with honorifics and forms of address adapted or removed. |

Both variants hold the same names, terminology, story content and character
relationships. They replace the same game files and **must not be installed at
the same time**. The release requires game version 1.0.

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

1. Install game version 1.0 and let Set up finish, so `game/dump/exefs/main` is
   the 1.0 build (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`).
2. Open **Mods → Install mods** and pick one archive, or drop it on the page.
   The dialog shows one mod; install it. The launcher records which variant it
   installed in the mod's `emblemweave.json`, so a later rename of the folder
   or title does not lose it.
3. Build the game again. The ExeFS patch is applied during the build, so the
   build is required before the patch takes effect.

Install **one** variant. If both are installed and switched on, the Mods page
says so and offers a button for each variant; the button switches the other copy
off.

## What EmblemWeave checks

`apps/emblemweave/src/retranslation.rs` recognises the patch from its files, not
from a version string:

- a RomFS whose files are mostly message tables (`Msg/<language>/*.msbt` or
  `*.msbt.zst`), with no code DLL, and
- an ExeFS patch named after a game build.

When it recognises a copy, the Mods page's **Conflicts** section reports:

| Situation | What the page says |
| --- | --- |
| Both variants switched on | Both replace the same files (519 message tables, the layout and the voice table). The later folder wins, so the text is a mix. A button switches to either variant. No Trinity ModWeave composition starts for these files: they are the same paths with different text, so only a switch can decide them. |
| The same variant installed twice | Both copies replace the same files; remove one. |
| The release names neither variant | The launcher cannot tell which version it is, or warn when the other one is installed. |
| The patch is for another game build | The release supports version 1.0 only. The code patch is not applied to another build. |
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
A later release that keeps this layout — message tables under `romfs/Msg/`, an
archive under `Layout/`, and one ExeFS patch named after the game build — is
recognised the same way. A release that changes the layout, adds a manifest or
ships unpatchable code is not claimed to work; the installer still tries the
archive as a normal mod, and the page reports what it found.

## Known limitations

- **Not seen in a window.** The build applied the code patch and the headless
  run served the patch's 521 RomFS files, but no window was opened and no
  translated line was read on screen. Whether the longer strings fit every
  layout is the release's own question.
- **The variant comes from the name at install time.** The two variants differ
  in their text, not in their paths, and the launcher does not decode the
  message tables. It reads the variant from the archive, folder or title when it
  installs a recognised copy, and writes it to `emblemweave.json`; a later
  rename keeps it. A copy installed by an older launcher, or renamed before that
  record existed, is not identified and its folder is used as it is.
- **Version 1.0 only.** The upstream release states this, and its code patch is
  named after that build. Another game build is reported, not supported.
- **Public test release.** Upstream calls `v0.1.0` a test release; translation
  and layout problems are theirs to fix. This page only describes the file
  handling.
- Only the `USen` message folder was inspected; no other language folder is
  claimed.

## Verification

Run in this tree on 8 December 2026 with the two published archives and the
user's extracted RomFS (`E:\FEFW\romfs`):

- `cargo test -p emblemweave --bin EmblemWeave -- retranslation::` — 11
  passed, 0 failed.
- The same suite with `EW_UNBURGER_HONORIFICS`, `EW_UNBURGER_NOHONORIFICS` and
  `EW_FEFW_ROMFS` set installs both real archives and checks:
  - each archive gives one mod, `RomFS + code`, and needs a build;
  - 519 message tables, the layout archive, the voice table and
    `exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips` are installed;
  - every installed path already exists in the game's RomFS, so each replaces a
    game file and none is added;
  - both variants switched on report the shared paths, and the switch leaves
    one copy on;
  - the real IPS32 parses to three records, is accepted for build `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`
    and refused for another build.
- A real build with the Honorifics variant installed ran the launcher's own
  build job (`--build-engine`, 924 s, exit 0). `patch-audit.json` and
  `patch-state.json` name `FEFW-UNBURGER-Honorifics`, format `IPS32`, three
  ranges and status `applied`, with `patched_sha256` `7ed3cbee…`; the patched
  `game/dump/exefs/main` hashes to the same value, so the code the build lifted
  is the patched code.
- That build's game ran headless for 40 seconds (`fefw.exe --headless
  --max-seconds 40`, 12,282 frames). `fefw.log` names the mod's RomFS and reports
  `1 installed RomFS mod(s), 521 file(s) from mods`; the same log says the mod's
  `exefs` patches are left out at run time, which is correct because the build
  applied them.
- The engine's RomFS overlay tests (`romfs_overlays_replace_and_add`,
  `romfs_nup_overlay_replaces_packed_file`) already cover a mod file replacing a
  game file at the same path, including a packed one. They were not re-run for
  this change.
