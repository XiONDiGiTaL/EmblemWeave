# Fortune's Weave save format: what is verified and what is not

This page records how the Save Editor's field map is established. The code that
implements it lives in `apps/emblemweave/src/savefile.rs`, with the field schema
in `src/savefile/report.rs` (`SAVE_SCHEMA`) and the offline reference tables in
`src/savefile/reference.rs`. The schema table is the single source for the
editor's Advanced Data view and the JSON report.

Confidence levels used everywhere:

| Level | Meaning |
| --- | --- |
| Verified | Confirmed against real saves and the game's own files, names or checks. These are the fields the editor writes. |
| Strongly supported | Two independent sources agree (real save bytes and the fefw decompilation). Editing has not been tried in a running game, so the field stays read-only. |
| Partially understood | Some fields or relationships are known; the editor shows or lists it and never writes it. |
| Unknown | Not understood. Preserved byte for byte and never exposed for editing. |

Nothing in this format was validated in a running game as part of this work.
File-level checks (checksums, native zstd decode, structure checks, read-back,
and a round-trip with a real save copy) are not in-game validation.

## Sources

1. Real saves in the local account folder (`%APPDATA%/EmblemWeave/save/...`),
   read without modification. Observed slots: `Auto` (36086 bytes, payload
   215724 bytes), `Chapter_Seo_1_3.orig`, `Chapter_Seo_1_4`, `Chapter_Ism_0_3`
   (route 9, part 0, chapter 3) and the rest of the profile.
2. EmblemWeave's existing parser and its writer tests.
3. The external fefw decompilation, <https://github.com/vexcited/fefw> (read
   2026-12-27): `include/game/game_save_const.hpp`, `game_mode_data.hpp`,
   `unit.hpp`, `unit_item.hpp`, `game_side_story_data.hpp`, `game_hub_data.hpp`
   and the README. fefw states that its code is behavior-verified, not
   byte-matched to the retail executable. Its layouts are therefore supporting
   evidence, not proof of save offsets.
4. Game8's Fortune's Weave wiki, <https://game8.co/games/Fire-Emblem-Fortunes-Weave>
   (facts read 2026-12-27): class tiers and requirements, character
   availability, Likes and Interests, route chapter counts. Only normalized
   facts are stored; no guide prose or images are copied. Game8 began returning
   HTTP 403 during the work, so only facts already captured were used and
   entries that could not be read are left empty.

## Container (verified)

| Part | Location | Notes |
| --- | --- | --- |
| Header | file `0x000..0x124` | `u32` magic `0xCDEFBCDD` at 0, FNV-1a header checksum over `0x1F..0xFF`, `u32` frame length at `0x108`, `u32` payload FNV-1 at `0x10C`, frame type at `0x110` (`3`, zstd, in the real saves; only this type is supported). |
| zstd frame | file `0x124..` | Level-3 frame written by `Slot::save`. The game's native decoder rejects raw frames (the game returned to the title screen with one). |
| Payload | unpacked | Holds the block table and blocks; capped at the game's 64 MiB save buffer. |

`GameSaveConst::Serializer` in fefw writes chunks as a 32-bit name hash, one
version byte and the serialized body. The retail saves here instead carry a
single pointer-linked block tree: the first `u32` of the payload is the block
table pointer, table entries are `[u32 FNV-1 32 of the block name][u32 block
pointer]`, and a block starts with a `u32` end pointer. Stored pointers are the
payload offset plus 32, masked to 24 bits. No per-block version byte was found
in the real saves; the fefw chunk-version architecture is not mapped onto the
retail slot bytes, so compatibility is checked by structure, bounds, checksums
and the game's own zstd decoder instead of by a version number.

The editor reconstructs the frame, keeps payload length, block order and every
unlisted byte unchanged, and runs the full read-back check before replacing a
file. A slot whose structure or checksums do not pass is refused for writing.

## Blocks

The 20 known block names (FNV-1 32 of the name): `Header`, `GameSound`,
`GameSchedule`, `GameUserData`, `HubData`, `GmapSpotMgr`, `GmapTroopMgr`,
`GameGmapData`, `GameRestartData`, `SubquestData`, `SideStoryData`, `Calendar`,
`RecommendData`, `Random`, `UnitPool`, `RidePool`, `LegionPool`, `Transporter`,
`HubSeq` and `Data`. A block whose hash is not in that list is listed as
`#XXXXXXXX` and preserved byte for byte. The local `Auto` save has one such
block, `#33BD31C2` at payload `0x345D8..0x349C4` (1004 bytes).

## Verified fields (editable)

- **Header story**: marker `0F 02 00 00` at `Header + 8`; route, part and
  chapter at `+0x0C..+0x0E`; year (`u16`), month and day at `+0x16..+0x1A`.
  Route and part are shown only. Chapter 1-99, real calendar dates only.
- **Story date copy**: `GameSchedule + 5..+9`. Written together with the Header
  copy; the editor refuses when the two disagree.
- **Player name**: fixed fields tagged `[03 09 00 len]`, each rewritten with
  space padding; the length never changes.
- **Gold, Renown, Karma Shards**: `GameUserData + 4` is the `0x17` record
  marker; gold at `+6`, renown at `+10`, Karma Shards at `+15`. Caps 9,999,999 /
  999,999 / 9,999,999. Gold's cap agrees with fefw's `AddGold` clamp.
- **Named flag lists**: `[u32 next][u8 0][u16 count]`, entries
  `[u32 FNV-1 32 name][u8 value]` or `[0xFF][i32]`. Existing values are edited
  in place (byte 0-254, wide 0 to i32::MAX). No verified hash-to-meaning table exists, so
  flags are shown by list number and hash.
- **Support points**: dense 12-byte rows `[u32 pair hash][u32 points][u32
  extra]` in `GameUserData`. Pair hashes come from the user's
  `GameData/Reliance.bin`: FNV-1 32 of `RID_<a>_RID_<b>` in file order. Only a
  complete table for the loaded file is accepted; points 0-3200, `extra`
  untouched.
- **Units**: person and class ids (`FNV-1 64` of `PID_`/`JID_`, low 32 bits),
  level and experience (`(level - 1) * 100 + exp` total), max HP (u32, u16 or
  u8 record width), nine `u16` stat gains, weapon and movement masteries
  (`u8` key, `u16` cumulative experience), a fixed-length registered-class list
  and fixed item/spell lists. Ids are checked against the loaded game data
  before a write; lists are never resized.
- **Convoy quantities**: `Transporter` rows `[u16 quantity][item tag, id]`,
  quantity 1-9999. Rows are never added or removed.

## Strongly supported, read-only

- **Route lord byte**: `GameUserData` user record `+3`. Values 1 Cai, 2
  Dietrich, 3 Theodora, 4 Leda, 9 Eshmel agree between real saves (Theodora
  route 3, Eshmel route 9) and fefw's `GameModeData::chapter_kind`.
- **Eshmel profile id**: three male and three female portrait profile ids in
  the player record select the Eshmel body. Read only.
- **Carried item state after a `0x61` entry**: `0x41` entries are a tag and a
  `u32` item id (5 bytes); `0x61` entries are a tag, a `u32` id and 8 state
  bytes. The state matches fefw's `UnitItem`: `u16` row index, `u8` uses, `u8`
  flags (equipped `0x01`, discarded `0x02`, full `0x08`, locked `0x10`, broken
  `0x20`), `u32` bitfield count:4 | level:10 | unknown:18. Real saves show
  e.g. the first seven state bytes of `Mahadu's Spear` are `80 00 00 01 01 00
  00` (index 0x0080, uses 0, equipped) and of `Bronze Axe` `DE 00 02 01 01 00
  00` (index 0x00DE, uses 2, equipped); the eighth byte was not shown by the
  probe printout. Convoy `0x61` rows carry the same state. The state is
  included in the JSON report as `state_hex` and is never written; its meaning
  is not yet validated in a running game.

## Partially understood and unknown (read-only)

- `GameSchedule` free-time clock (`+5..+12`): year (`u16`), month, day, hour,
  minute, second. Shown in the report; the write rules are not verified.
- Other `GameUserData` records, `HubData`, `Gmap*`, `SubquestData`,
  `SideStoryData`, `Calendar`, `RecommendData`, `Random`, `RidePool`,
  `LegionPool`, `UnitPool`, `GameRestartData`, `GameSound`, `HubSeq` and the
  unnamed block: offsets and sizes are listed, contents are preserved byte
  for byte.
- Unit skill lists, current HP and mount state: fefw describes the runtime
  structures, but the save copy is not mapped.
- A runtime value in fefw is not treated as a save field. In particular
  `MiracleState`, unit restriction flags, hub activities and derived battle
  stats are not exposed.

## Reference tables (offline, not save data)

`src/savefile/reference.rs` holds:

- 58 classes in five tiers (Beginner 5, Specialty 12, Advanced 17, Master 16,
  Divine 8), with licence, ideal level, renown level and the per-class unlock
  notes that the guide states.
- 48 playable characters: availability by path and chapter, plus Likes and
  Interests where the guide row was captured. Rows for Part II, Part III and
  DLC characters have only their name and availability; their preference
  lists are empty because the guide data was not captured, not because they
  have none.
- 8 routes and arcs with save codes 1-4 and 9, chapter counts where the guide
  states them, and a note for Eshmel's route whose total is not confirmed.

The tables are English because they are keyed by the game's English names.
When the editor's game-name language is set to German, Spanish, French,
Italian, Japanese or Chinese, the class, item, character and support names
come from the user's own `Msg/<language>` files; English names are kept beside
them so reference and diagnostics still match. Russian, Portuguese and Turkish
have no game message folders, so game names stay English for those interface
languages. The Save Editor's own labels and the reference field labels are
translated in the nine EmblemWeave catalogs; reference values, character
preferences and the plain-text comparison output remain English source text.

## Known limits

- No in-game load test was run for any new field; the previously documented
  live test covers a level-3 zstd frame only.
- Inventory add/remove/reorder, skill and equipped-skill editing, progression
  flag semantics and a generic global-variable editor are not implemented.
- The comparison output is English text. Its values and field names are not
  translated.
- Run `python tools/check_i18n.py` for the current UI key gap count (140 keys were
  missing from at least one catalog at the time of this audit); none are Save
  Editor keys. The Save Editor keys are present in all nine catalogs (checked with
  `python tools/check_i18n.py`).
