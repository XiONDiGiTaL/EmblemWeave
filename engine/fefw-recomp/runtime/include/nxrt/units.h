// SPDX-License-Identifier: GPL-3.0-or-later
// The live unit records, found from the game's own code instead of a heap scan.
//
// A unit holds its stat record inline 0x7B0 bytes into the object. That came from main itself, not from a guess:
//   - main + 0x120b400 copies the record field by field (a u32 at +0x08, nine stat bytes at +0x0C..+0x14, the level byte at +0x31,
//     the EXP total at +0x32, max HP at +0x36), and its caller at 0x1213ab8 passes `x8 + 0x7b0` and `x9 + 0x7b0` to it, where x8
//     and x9 are the two units of the copy;
//   - main + 0x2af820 sets a level with `strb w1, [x0, #0x31]`, so x0 there is the record itself.
// The record holds current HP at +0x0C (the first of the nine stat bytes; the save editor says the first stat is HP), the level byte
// at +0x31, the EXP total as a u16 at +0x32, and max HP at +0x36.
//
// The pointers come from entry hooks on the game's own unit code (runtime/games/fefw/fefw_units.cpp), never from a scan. An offered
// pointer is kept only when the record it leads to passes the field checks: level 1-99, max HP 1-199, current HP no higher than max HP,
// and the EXP total equal to (level - 1) * 100 plus 0..99. That last check is what tells a real record from a heap object that happens
// to hold small numbers.
#pragma once
#include <cstddef>
#include <cstdint>

namespace nxrt::units {

// Offsets inside a unit (kRecord from the unit object, the rest from the record).
constexpr uint64_t kRecord = 0x7b0;   // the stat record starts here, inside the unit object
constexpr uint64_t kHp = 0x0c;        // u8 current HP (the first stat byte; the damage tick works on the word here)
constexpr uint64_t kLevel = 0x31;     // u8
constexpr uint64_t kExp = 0x32;       // u16 running total, (level - 1) * 100 + exp into the level
constexpr uint64_t kMaxHp = 0x36;     // u8
constexpr size_t kMax = 128;          // records kept; a party and its copies are far fewer

struct Row {
    uint64_t record = 0;   // where the record starts (unit object + kRecord)
    uint32_t hp = 0;
    uint8_t level = 0;
    uint8_t max_hp = 0;
};

/// Called by the hooks with the function's x0, which must be a unit object, and the site it came from. Cheap on a repeat.
void note(uint64_t candidate, uint64_t site);
/// Called by the level setter, which is handed the stat record itself, not the unit object.
void note_record(uint64_t record, uint64_t site);

/// The records found so far, newest last. Returns how many were written (at most `cap`).
size_t list(Row* out, size_t cap);

/// Infinite HP: every kept record stays at its max HP. The switch is [cheats] infinite_hp in fefw.ini, set from the F1 Cheats page;
/// the frame tick calls fill_hp() while it is on.
bool infinite_hp();
void set_infinite_hp(bool on);

/// Writes each record's max HP (the byte at +0x36) into its current HP byte (+0x0C). Returns how many records were written. A record
/// that is already full is left alone. Records that no longer read as a unit are skipped, so a stale pointer cannot write anywhere.
size_t fill_hp();

/// Reads a record again. False when the pointer no longer points at a unit record.
bool read(uint64_t record, Row* out);

/// How many records are kept and how many offers arrived in total (the ratio shows the hooks are running).
size_t count();
uint64_t notes();

/// Forgets every record: the game was left, or the pointers of an earlier session are stale.
void clear();

}  // namespace nxrt::units
