// SPDX-License-Identifier: GPL-3.0-or-later
// The live unit records, found from the game's own code instead of a heap scan.
//
// The layout below was confirmed against a running battle, not guessed. A unit object holds its stat block at +0x1EC:
//   - main + 0x120b400 is handed `unit + 0x7b0` for both units of a record copy (`add x0, x8, #0x7b0`, `add x1, x9, #0x7b0`, then
//     `bl 0x120b400` at 0x1213ab8), so a unit pointer is that argument minus 0x7b0;
//   - in the battle map the block reads: u32 current HP at +0x1EC (Theodora 34, later 25 after a test write), u16 level at +0x1F2
//     (6), and the u32 EXP total at +0x1F8 (527 = 5 * 100 + 27). A scan of the whole heap found exactly these two copies and no
//     other block with that level and EXP, so the fields are certain.
// Max HP is not stored in the block or anywhere in the unit object: the game computes it (class base plus growth) and only the panel's
// number shows it. The launcher writes `cheats\units-meta.txt` from the save, whose max HP the game itself wrote; this file takes that
// value and raises it to the highest HP seen, so a unit met at full health has its real maximum and a level-up after the save never
// lowers it. The highest HP seen can never be above the real maximum, so the larger of the two is still at most the real maximum.
//
// Identity: a unit object holds a pointer at +0x188 to the game's own identity record. Its +0x00 is the save's person id (u32), +0x08
// points at the game's `PID_<name>` string, and +0x10 holds the person index. A name is shown only when both the pointer and that
// string check; otherwise the row says `Unknown Unit`. HP, level, address proximity and scan order are never used to guess a name.
//
// Group: the player's units on a map share one list. Object + 0x1b8 points at the list header (head, tail), and every member's
// +0x1b0 is the next member. On a live battle the party list held Theodora, Lilian and Lysander; the wolves were in another list.
// The side u32 at +0x568 is per unit, not per team (the selected lord read 2 while his allies read 1), so it cannot select the
// party. A save copy with a valid record shape sits outside a list and is rejected by the list walk.
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>

namespace nxrt::units {

// Offsets from the unit object (kRecord) and inside that block.
constexpr uint64_t kRecord = 0x1ec;      // the stat block starts here
constexpr uint64_t kHp = 0x00;           // u32 current HP
constexpr uint64_t kLevel = 0x06;        // u16 level (1-99)
constexpr uint64_t kExp = 0x0c;          // u32 running total, (level - 1) * 100 + exp into the level
constexpr uint64_t kCopyBase = 0x7b0;    // the copy routine's argument is the unit + this
constexpr uint64_t kIdentity = 0x188;    // unit object + this is a pointer to the identity record
constexpr uint32_t kInfiniteHp = 999;     // held current HP; the u32 field and the panel take 999 (shown as 999/34) without truncation
constexpr uint64_t kGroup = 0x1b8;       // unit object + this is its list header: +0 head, +8 tail, members linked at +0x1b0
constexpr uint64_t kNext = 0x1b0;        // unit object + this is the next member of the same list
constexpr size_t kGroupMax = 32;         // a deployment is far smaller; a longer walk means the header is not a unit list
// The u32 at +0x568 is a per-unit marker, not a team: a selected lord read 2 while his allies read 1, and enemies read 4. It is not
// used to pick the party; the list is.
constexpr uint64_t kGainedHp = 0x1d4;    // 9 x i16 gained stats; the first is gained HP (signed: 0xFFFF is -1)
constexpr uint64_t kTeamMarker = 0x568;   // u32: 1 player party, 4 enemy; 0 on green allied and other NPC lists
constexpr uint64_t kBaseHp = 0x1c2;       // the identity record's base stat table: first u16 is base HP
constexpr uint32_t kSideUnknown = 0, kSidePlayer = 1, kSideEnemy = 2, kSideAlly = 3, kSideNeutral = 4;
constexpr size_t kMax = 128;             // records kept; a party and its copies are far fewer
constexpr size_t kName = 56;             // display name (side prefix included), including the terminating zero

struct Row {
    uint64_t record = 0;   // the stat block (unit object + kRecord)
    uint64_t group = 0;    // the unit list header this object belongs to (object + kGroup)
    uint32_t hp = 0;
    uint32_t max_hp = 0;   // the best known maximum: the save's max HP, the base+gained formula, raised to the highest HP seen
    uint32_t level = 0;
    uint32_t side = 0;        // kSide* from the unit's list index and marker
    uint32_t group_index = 0; // 0 player, 1-2 enemy, 3 green ally, 4 other NPC
    uint32_t team_marker = 0; // the raw u32 at +0x568
    uint32_t formula_max_hp = 0; // base HP (identity +0x1C2) plus signed gained HP; 0 when unknown
    // The two switches, as the shared state file holds them (see shared_pull).
    bool infinite_hp = false;
    bool quick_level = false;
    // Identity, re-read with the block every time: a reused record cannot keep the old name.
    uint32_t pid = 0;        // the save's person id; 0 when the identity record did not check
    uint16_t person = 0;     // the game's person index from identity + 0x10
    uint32_t save_max_hp = 0;  // the save's maximum HP for this person; 0 when the save does not list it
    uint8_t source = 0;      // 1 = the game's own hook offered it, 2 = heap scan only, 3 = unit list walk
    uint16_t copies = 0;     // how many listed rows share this pid (0 when the pid is unknown)
    uint16_t copy_no = 0;    // this row's 1-based place among them
    char name[kName] = {};   // display name, or "Unknown Unit"
};

/// Side of a unit from its list index (0 player, 1-2 enemy, 3 green ally, 4 and up other NPC list) and its team marker
/// (+0x568: 1 player party, 4 enemy, 0 or other on the green allied and other NPC lists). The marker is checked first, so a
/// selected or temporary copy keeps its side; HP, level and sprite colour are never used. The launcher's classify_side applies
/// the same rule and both sides share the kSide* numbers.
uint32_t side_for_group(uint64_t group_index, uint32_t marker);

/// Display label of a side ("Player", "Enemy", "Ally", "Neutral"); empty for kSideUnknown.
const char* side_name(uint32_t side);

/// Display label of a row's source: "game" (1, the game's hook offered it), "list" (3, the walk of the unit manager's
/// lists) or "scan" (2, the heap scan; also any unknown value).
const char* source_name(uint8_t source);

// ---- the state the launcher's Cheats page shares --------------------------------------------------------------
// The launcher and this page must agree on the switches, or a cheat switched on in one looks off in the other. Both read and
// write one small text file, `cheats\units.txt` beside emblemweave.ini: the game's pid, then one unit per line with its address, HP,
// max HP, level, EXP and the two switches. Each side writes it when its own state changes and reads it back a few times a
// second. A file written for another pid is ignored: its addresses came from another run of the game.

/// Which switch `set_switch` changes.
enum Switch { InfiniteHp = 0, QuickLevel = 1 };

/// Reads the shared file when it changed since the last read and takes its switches: units this engine keeps get their flags,
/// units only the launcher found are kept in a second list (see shared_extra) so this page can show them and their switches.
void shared_pull();

/// Writes the shared file (a temp file renamed over it) when its text differs from what this engine last read or wrote.
/// False when there is no ini path or the write fails.
bool shared_push();

/// Sets one switch on one record, then writes the shared file. Returns false when the record is in neither list.
bool set_switch(uint64_t record, Switch which, bool on);

/// The switch a record has in the shared state, for a record this engine keeps or one only the launcher found.
bool shared_switch(uint64_t record, Switch which);

/// A unit only the launcher found: this engine cannot check its record (its object header does not match), so it shows the
/// row and its switches but writes nothing to it; the launcher runs those that it found.
struct SharedRow {
    uint64_t record = 0;
    uint32_t hp = 0;
    uint32_t max_hp = 0;
    uint32_t level = 0;
    uint32_t exp = 0;
    bool infinite_hp = false;
    bool quick_level = false;
    uint32_t pid = 0;   // person id when the launcher or engine knows it; 0 for a row written by an older build
};

/// The rows only the launcher found, newest last. Returns how many were written (at most `cap`).
size_t shared_extra(SharedRow* out, size_t cap);

/// Applies the per-unit switches to the rows this engine keeps: Infinite HP holds each flagged character at 999 HP (the game still
/// applies the damage, and a hit of 999 or more can defeat the unit), and Quick EXP adds 99 EXP every 250 ms, up to the end of the
/// current level, without writing the level. Called every frame; the flags come from the shared file.
void tick_switches();

/// Called by the hooks with a pointer that is certainly a unit object. The block at +kRecord is read and kept when its fields agree.
void note_unit(uint64_t unit, uint64_t site);

/// Diagnostic only, for `[test] damage_log = 1`: dumps the first few arguments the game's damage code receives, with the candidate
/// unit fields at each plausible base, so the damage path can be measured before any protection is claimed. Writes nothing.
void note_damage(uint64_t candidate, uint64_t site);

/// The records found so far, newest last, as they were when found. Returns how many were written (at most `cap`). A list drawn
/// from this shows a unit's HP as it was at the last scan; use `list_live` for anything a person reads.
size_t list(Row* out, size_t cap);

/// The same list, but every record is read again first: each row carries the current HP and level, its max HP rises to the
/// highest HP seen, and a row whose record no longer checks is dropped. Costs one small read per row, so a page calls it per
/// frame and shows the game's real HP instead of the value the last scan saw.
size_t list_live(Row* out, size_t cap);

/// Reads a record again. False when the pointer no longer points at a unit record.
bool read(uint64_t record, Row* out);

/// Infinite HP: every kept record stays at its max HP. The switch is [cheats] infinite_hp in emblemweave.ini, set from the F1 Cheats page;
/// the frame tick calls fill_hp() while it is on. This is damage correction, not damage prevention; see docs/CHEATS.md.
bool infinite_hp();
void set_infinite_hp(bool on);

/// Writes 999 into each protected character's HP field. Protection follows the person id when the identity is known, so every copy of
/// that character is held and no other unit is touched. Returns how many records are at the target; a record already at 999 is left
/// alone, and one that no longer reads as a unit is skipped, so a stale pointer cannot write anywhere. This is extra HP, not immunity.
size_t fill_hp();

/// How many records are kept and how many offers arrived in total (the ratio shows the hooks are running).
size_t count();
uint64_t notes();

/// Starts one background scan of the game's heap for records, when no scan has run yet. A loaded battle does not call the
/// record copy the hook watches, so the hooks alone can leave the list empty; the scan finds the same blocks the launcher's
/// Find Units proved. Returns whether a scan is running (now or already).
bool scan_heap_async();

/// Called every game frame: starts a scan while no record is known, at most once every 15 seconds. A map loaded after an
/// empty scan is found this way without opening the overlay.
void tick();

/// True while the background scan runs.
bool scanning();

/// Throws the table away and walks the heap again: the map changed, or the rows came from another screen. Returns whether a
/// scan is running.
bool rescan();

/// Called by the F1 page on every frame it draws. It walks the heap once when the page opens (a gap since the last call) and again
/// when the map changes: the game's unit hook saw a new party list or a new list head/tail, or a kept record stopped validating. A
/// page left open does not scan on a timer.
bool rescan_if_stale();

/// The unit cheats the F1 page runs on one kept record. Only fields the live block proved are written (HP, level, EXP);
/// max stats are not offered because the stat fields are not verified in this block.
enum class UnitAction {
    RestoreHp,   // HP back to the highest seen
    LevelUp,     // level + 1, EXP total set to the start of the new level
    SetLevel10,  // level 10, EXP total 900
    ResetLevel,  // level 1, EXP total 0
};

/// Applies `what` to record `index` (as `list` returned it). The block is re-read and re-checked first, so a stale pointer is
/// refused instead of written. Level and EXP actions write every kept copy of the same person id, after checking each
/// copy's block and identity. False with `err` set when the record is gone, the level would leave 1-99, or a write is refused.
bool apply(size_t index, UnitAction what, std::string* err);

/// Sets current HP (0-999) on every kept copy of the record's character. No maximum is invented. Checks each record first.
bool set_hp(uint64_t record, uint32_t hp, std::string* err);

/// Sets a level (1-99) and its EXP into the level (0-99); the total written is `(level - 1) * 100 + exp_into_level`, the
/// running-total form the game uses. Writes every kept copy of the same character.
bool set_level(uint64_t record, uint32_t level, uint32_t exp_into_level, std::string* err);

/// Sets EXP into the record's current level (0-99) without changing the level. Writes every kept copy of the character.
bool set_exp(uint64_t record, uint32_t exp_into_level, std::string* err);

/// True while the launcher's Suspend switch is on for this run (`cheats/suspend.txt`). Persistent enforcement skips all
/// writes while suspended; settings, targets and saved configuration stay intact. `cheats::tick` checks this before writes.
bool suspended();

/// Turns suspension on or off for this run and writes `cheats/suspend.txt`, so the launcher and engine agree.
void set_suspended(bool on);

/// Restores HP to the best known maximum for the character of record `record`. Every kept row with the same person id is written, so a
/// duplicate copy cannot leave the visible unit at its old HP. Refused when the character has no reliable maximum. Returns how many
/// records were written, or 0 with `err` set.
size_t restore_hp(uint64_t record, std::string* err);

/// Forgets every record: the game was left, or the pointers of an earlier session are stale.
void clear();

}  // namespace nxrt::units
