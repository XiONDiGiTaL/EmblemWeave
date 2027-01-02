// SPDX-License-Identifier: GPL-3.0-or-later
// The live unit records behind the engine's unit cheats (nxrt/units.h). The game's own record-copy code names its units; this file checks
// the stat block behind each pointer and keeps it, so no heap scan and no guessed address is involved.
//
// A block is kept only when its own fields agree: level 1-99 at +0x06, current HP 1-999 at +0x00, and the u32 EXP total at +0x0C equal to
// (level - 1) * 100 + 0..99. That EXP relation is what tells a real block from a heap object that happens to hold small numbers: on the
// battle map it matched exactly two addresses in the whole heap, and both were the same unit's block.
#include "nxrt/units.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "cheat_files.h"
#include "nxrt/config.h"
#include "nxrt/guest_memory.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"
#include "nxrt/platform.h"

namespace nxrt::units {
namespace {

constexpr const char* kTag = "units";
constexpr uint64_t kRecordInObject = 0x1EC;   // where the stat block sits inside the unit object
constexpr size_t kSpan = 0x20;      // bytes of the block read for the checks
constexpr size_t kLogFirst = 6;     // records dumped in full; later ones only count
constexpr size_t kRecent = 16;      // pointers remembered without the lock; the same unit is offered over and over
constexpr size_t kSites = 8;        // call sites tracked
constexpr size_t kDumpPerSite = 2;  // offers dumped byte for byte at each site
namespace fs = std::filesystem;

struct SiteStat {
    uint64_t site = 0;
    uint64_t offers = 0;
    uint64_t kept = 0;
    uint64_t dumps = 0;
};

struct State {
    std::mutex mu;
    Row rows[kMax];
    size_t n = 0;
    // Units only the launcher found: this engine cannot check their record, so it shows them but writes nothing to them.
    SharedRow extra[kMax];
    size_t nx = 0;
    // The shared file's text as this engine last read or wrote it: equal text means no pull or push is needed.
    std::string shared_text;
    uint64_t seen = 0;
    uint64_t logged = 0;
    SiteStat sites[kSites];
    size_t nsites = 0;
    std::atomic<uint64_t> last[kRecent] = {};
    std::atomic<uint32_t> next_last{0};
    // The launcher's name and maximum HP table, keyed by person id, and when it was last read. Guarded by `mu` like the rows, so a
    // row and its name always come from one consistent read of the table; the file is tiny and read at most once a second.
    std::unordered_map<uint32_t, std::pair<std::string, uint32_t>> meta;
    int64_t meta_ms = 0;
    std::string meta_path;
    // Saved switches keyed by person id (bit 0 Infinite HP, bit 1 EXP +99). Kept in cheats/unit-config.txt so a
    // named person's switches return in a later session, when the game has allocated that person at a new address.
    std::unordered_map<uint32_t, uint8_t> persisted;
    int64_t persisted_ms = 0;
    std::string persisted_path;
};

std::atomic<int> g_suspended{0};

State& st() {
    static State s;
    return s;
}

/// Set by `list_live` when it dropped a record. The page then walks the heap once, so a transition that invalidated some rows
/// and left others rebuilds the whole list instead of showing a partial one.
std::atomic<int> g_dropped{0};
/// The list header of the player's party on this map. The scan picks the list with the most save-known people; a hook offer may set
/// it first. Rows outside it are other teams (enemies, story units) and are not kept.
std::atomic<uint64_t> g_player_group{0};
/// Base of the unit manager's 10-entry list table on the current map (0 until a group walk reads it). Row +kGroup is an
/// entry in it; the entry's index is the unit's side list (0 player, 1-2 enemy, 3 green ally, 4 other NPC).
std::atomic<uint64_t> g_group_table{0};

}  // namespace

/// Side of a unit from the game's own fields. The per-unit marker at +0x568 is checked first: 1 is the player's party and 4 an
/// enemy on live battles, so a selected or temporary copy keeps its side even when it sits in another list. With marker 0 (green
/// allied and other NPC lists) or any other value, the list index names the side: 0 player, 1-2 enemy, 3 green ally, 4 and up
/// other NPC. HP, level and sprite colour are never used.
uint32_t side_for_group(uint64_t group_index, uint32_t marker) {
    if (marker == 1) return kSidePlayer;
    if (marker == 4) return kSideEnemy;
    switch (group_index) {
        case 0: return kSidePlayer;
        case 1: case 2: return kSideEnemy;
        case 3: return kSideAlly;
        default: return group_index >= 4 ? kSideNeutral : kSideUnknown;
    }
}

/// Label of a side for display names ("[Player] Name") and logs; empty for kSideUnknown.
const char* side_name(uint32_t side) {
    switch (side) {
        case kSidePlayer: return "Player";
        case kSideEnemy: return "Enemy";
        case kSideAlly: return "Ally";
        case kSideNeutral: return "Neutral";
        default: return "";
    }
}

const char* source_name(uint8_t source) {
    switch (source) {
        case 1: return "game";
        case 3: return "list";
        default: return "scan";
    }
}

namespace {
// A real map signal from the game's own unit hook: the party list a unit arrives in differs from the list the table was built from, or
// the known list's head/tail changed. The page asks for a scan when this is set, so a new map with reused record addresses still
// refreshes the table. `g_dropped` alone only fires when an old row stops validating.
std::atomic<int> g_map_changed{0};
std::atomic<uint64_t> g_party_head{0};
std::atomic<uint64_t> g_party_tail{0};
/// When the game's own unit hook last offered a checked record (for the log), and whether the table holds at least one person the
/// save names. A walk taken on the title screen keeps a roster the save does not name; the party is built later. While the table is
/// unnamed the walk is repeated, and it stops as soon as a save-known person is in the table.
std::atomic<int64_t> g_offer_ms{0};
std::atomic<int> g_named{0};
/// How many of those repeats this run has made; a scan request or a map change starts the count again.
std::atomic<int> g_unnamed_tries{0};

bool recently_noted(uint64_t p) {
    for (const std::atomic<uint64_t>& a : st().last)
        if (a.load(std::memory_order_relaxed) == p) return true;
    return false;
}

void remember(uint64_t p) {
    st().last[st().next_last.fetch_add(1, std::memory_order_relaxed) % kRecent].store(p, std::memory_order_relaxed);
}

/// A read a hot path can afford. nxrt::cheats::read_bytes asks VirtualQuery, and VirtualQuery walks every page of the run of identical pages
/// after the address: on this game's 10+ GB heap that is tens of milliseconds, and the first version of this file froze the game for 10 s
/// with it. The heap's own page table answers in a few steps; only an address outside the primary heap view falls back to VirtualQuery.
bool peek(uint64_t addr, void* out, size_t n) {
    if (!addr || !n || addr + n < addr) return false;
    const int r = mem::heap_rw_pages(addr, n);
    if (r == 0) return false;                       // inside the heap view, but not committed read-write
    if (r < 0 && !mem::is_mapped(addr, n)) return false;
    nxrt::guest::read(addr, out, n);
    return true;
}

/// The write side of peek: the same page check, then the store.
bool poke(uint64_t addr, const void* in, size_t n) {
    if (!addr || !n || addr + n < addr) return false;
    const int r = mem::heap_rw_pages(addr, n);
    if (r == 0) return false;
    if (r < 0 && !mem::is_mapped(addr, n)) return false;
    nxrt::guest::write(addr, in, n);
    return true;
}

int64_t steady_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

/// Reads the game's identity record for a unit object. The pointer at +0x188 must be readable, its person id nonzero, and the pointer
/// at +0x08 must name a `PID_` string: that string is the game's own, so a random heap pointer cannot pass. Nothing is guessed from HP,
/// level, address or scan order.
bool read_identity(uint64_t object, uint32_t* pid, uint16_t* person) {
    uint64_t id = 0, text = 0;
    if (!peek(object + kIdentity, &id, 8) || id < 0x1000) return false;
    uint32_t p = 0;
    if (!peek(id, &p, 4) || !p) return false;
    if (!peek(id + 8, &text, 8) || text < 0x1000) return false;
    char tag[4] = {};
    if (!peek(text, tag, 4) || std::memcmp(tag, "PID_", 4) != 0) return false;
    uint16_t idx = 0;
    if (!peek(id + 0x10, &idx, 2)) return false;
    *pid = p;
    *person = idx;
    return true;
}

/// `cheats\units-meta.txt` beside the ini: the launcher writes it from the save, whose max HP the game itself wrote, with the
/// person id and display name it read from the same save and game data.
fs::path meta_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "units-meta.txt";
}

/// `cheats/unit-config.txt`: one line per person with a switch on, keyed by the game's person id. This is the persistent
/// configuration; `units.txt` is only the per-process view of addresses and live values.
fs::path config_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "unit-config.txt";
}

/// Clears the in-memory table when the game's ini moved to another folder (a test or a second profile), so switches
/// saved for one run folder can never leak into another.
void config_sync_path_locked() {
    const std::string ps = config_path().string();
    if (ps != st().persisted_path) {
        st().persisted_path = ps;
        st().persisted.clear();
        st().persisted_ms = 0;
    }
}

std::unordered_map<uint32_t, uint8_t> parse_unit_config(const std::string& text) {
    std::unordered_map<uint32_t, uint8_t> out;
    std::istringstream in(text);
    std::string line;
    while (std::getline(in, line)) {
        const size_t b = line.find_first_not_of(" \t\r");
        if (b == std::string::npos || line[b] == '#') continue;
        std::istringstream ls(line.substr(b));
        std::string id_text;
        unsigned inf = 0, quick = 0;
        if (!(ls >> id_text >> inf >> quick)) continue;
        char* end = nullptr;
        const unsigned long pid = std::strtoul(id_text.c_str(), &end, 16);
        if (!pid || pid > 0xFFFFFFFFul || (end && *end)) continue;
        const uint8_t flags = static_cast<uint8_t>((inf ? 1u : 0u) | (quick ? 2u : 0u));
        if (flags) out[static_cast<uint32_t>(pid)] = flags;
    }
    return out;
}

/// Reads the newest saved-switch table. A missing file is an empty table; an unreadable file or folder is an error so a
/// writer does not replace it with a partial table.
bool read_unit_config(const fs::path& p, std::unordered_map<uint32_t, uint8_t>* out) {
    out->clear();
    if (p.empty()) return true;
    std::string text;
    const auto status = cheat_files::read(p, &text);
    if (status == cheat_files::ReadStatus::Missing) return true;
    if (status != cheat_files::ReadStatus::Ok) return false;
    *out = parse_unit_config(text);
    return true;
}

std::string encode_unit_config(const std::unordered_map<uint32_t, uint8_t>& map) {
    std::vector<std::pair<uint32_t, uint8_t>> rows;
    rows.reserve(map.size());
    for (const auto& [pid, flags] : map)
        if (flags) rows.push_back({pid, flags});
    std::sort(rows.begin(), rows.end());
    std::ostringstream out;
    out << "# EmblemWeave saved unit switches, keyed by the game's person id.\n# person-id infinite-hp quick-exp\n";
    char line[64];
    for (const auto& [pid, flags] : rows) {
        std::snprintf(line, sizeof line, "0x%08x %d %d\n", pid, (flags & 1) ? 1 : 0, (flags & 2) ? 1 : 0);
        out << line;
    }
    return out.str();
}

void config_refresh_locked(int64_t now) {
    config_sync_path_locked();
    if (now - st().persisted_ms < 1000) return;
    st().persisted_ms = now;
    std::unordered_map<uint32_t, uint8_t> map;
    if (read_unit_config(config_path(), &map)) st().persisted = std::move(map);
    else st().persisted.clear();
}

/// Applies the saved switches to named rows, and leaves an unnamed row's flags from the shared file alone until its
/// identity is readable. Called with the row lock held.
template <class R>
void apply_config_locked(R* rows, size_t n) {
    config_refresh_locked(steady_ms());
    for (size_t i = 0; i < n; ++i) {
        if (!rows[i].pid) continue;
        const auto it = st().persisted.find(rows[i].pid);
        const uint8_t flags = it == st().persisted.end() ? 0 : it->second;
        rows[i].infinite_hp = (flags & 1) != 0;
        rows[i].quick_level = (flags & 2) != 0;
    }
}

bool has_persisted_locked() {
    config_refresh_locked(steady_ms());
    return !st().persisted.empty();
}

/// Merges one switch for `pid` into the newest saved table under its lock. Other people's entries and the other switch
/// are kept, so a concurrent save on the launcher side cannot be overwritten. A person with both switches off is removed,
/// so turning a cheat off stays off after the next launch. Called with the row lock held.
void config_set_switch_locked(uint32_t pid, Switch which, bool on) {
    if (!pid) return;
    config_sync_path_locked();
    const fs::path p = config_path();
    if (p.empty()) return;
    std::unordered_map<uint32_t, uint8_t> updated;
    const bool saved = cheat_files::update(
        p,
        [&](const std::string& current, std::string* next) {
            std::unordered_map<uint32_t, uint8_t> map = parse_unit_config(current);
            uint8_t flags = 0;
            const auto it = map.find(pid);
            if (it != map.end()) flags = it->second;
            if (which == Switch::InfiniteHp) {
                if (on)
                    flags |= 1u;
                else
                    flags &= static_cast<uint8_t>(~1u);
            } else {
                if (on)
                    flags |= 2u;
                else
                    flags &= static_cast<uint8_t>(~2u);
            }
            if (flags)
                map[pid] = flags;
            else
                map.erase(pid);
            *next = encode_unit_config(map);
            updated = std::move(map);
            return cheat_files::UpdateAction::Write;
        },
        nullptr);
    if (!saved) {
        NXLOG_W(kTag, "could not update the saved unit switches at %s", p.string().c_str());
        return;
    }
    st().persisted = std::move(updated);
    st().persisted_ms = steady_ms();
}

/// Re-reads the launcher's table at most once a second. Called with the row lock held; the file is small, and a missing file simply
/// leaves every row as `Unknown Unit` (an explicit fallback, never a guess).
void meta_refresh_locked(int64_t now) {
    const fs::path p = meta_path();
    const std::string ps = p.string();
    if (ps != st().meta_path) {
        st().meta_path = ps;
        st().meta.clear();
        st().meta_ms = 0;
    }
    if (now - st().meta_ms < 1000) return;
    st().meta_ms = now;
    st().meta.clear();
    if (p.empty()) return;
    std::string text;
    if (cheat_files::read(p, &text) != cheat_files::ReadStatus::Ok) return;
    std::istringstream f(text);
    std::string line;
    while (std::getline(f, line)) {
        const size_t b = line.find_first_not_of(" \t\r");
        if (b == std::string::npos || line[b] == '#') continue;
        std::istringstream ls(line.substr(b));
        std::string id_text;
        unsigned max_hp = 0;
        if (!(ls >> id_text >> max_hp)) continue;
        char* end = nullptr;
        const unsigned long pid = std::strtoul(id_text.c_str(), &end, 0);
        // Maximum 0 is allowed: the launcher writes every game-data person with its name, and the save adds a maximum
        // only where it is trustworthy. Names must resolve for enemies and allies that are in no save.
        if (!pid || pid > 0xFFFFFFFFul || (end && *end) || max_hp > 999) continue;
        std::string name;
        std::getline(ls, name);
        const size_t nb = name.find_first_not_of(" \t");
        if (nb == std::string::npos) continue;
        name = name.substr(nb);
        if (name.size() > kName - 20) name.resize(kName - 20);
        st().meta[static_cast<uint32_t>(pid)] = {name, max_hp};
    }
}

/// Names and raises the maximum of `n` rows from the table. Called with the row lock held. A row whose identity did not check says
/// `Unknown Unit` and keeps only the highest HP seen.
void apply_names_locked(Row* rows, size_t n) {
    meta_refresh_locked(steady_ms());
    for (size_t i = 0; i < n; ++i) {
        Row& r = rows[i];
        const auto it = r.pid ? st().meta.find(r.pid) : st().meta.end();
        const std::string base = it == st().meta.end()
            ? (r.pid ? "Unidentified unit (pid 0x" + [&] { char h[16]; std::snprintf(h, sizeof h, "%08x", r.pid); return std::string(h); }() + ")"
                     : std::string("Unidentified unit (identity unreadable)"))
            : it->second.first;
        const char* side = side_name(r.side);
        if (side[0])
            std::snprintf(r.name, sizeof r.name, "[%s] %s", side, base.c_str());
        else
            std::snprintf(r.name, sizeof r.name, "%s", base.c_str());
        r.save_max_hp = it == st().meta.end() ? 0 : it->second.second;
        if (r.save_max_hp < kInfiniteHp && r.save_max_hp > r.max_hp) r.max_hp = r.save_max_hp;
        if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > r.max_hp) r.max_hp = r.formula_max_hp;
    }
    apply_config_locked(rows, n);
}

void dump_hex(const char* what, uint64_t addr) {
    uint8_t b[kSpan] = {};
    if (!peek(addr, b, sizeof b)) {
        NXLOG_I(kTag, "  %s 0x%llx: not readable", what, static_cast<unsigned long long>(addr));
        return;
    }
    char hex[kSpan * 3 + 1] = {};
    for (size_t i = 0; i < kSpan; ++i) std::snprintf(hex + i * 3, 4, "%02x ", b[i]);
    NXLOG_I(kTag, "  %s 0x%llx: %s", what, static_cast<unsigned long long>(addr), hex);
}

/// A read of a page the heap table may not list as a committed read-write page. The list header is readable but the fast page table
/// refused it, so these reads ask the mapping itself. Only the scan and the hook use this, not the per-frame row refresh.
bool raw_read(uint64_t addr, void* out, size_t n) {
    if (!addr || !n || addr + n < addr || !mem::is_mapped(addr, n)) return false;
    nxrt::guest::read(addr, out, n);
    return true;
}

/// True when `object` is a member of the list whose header is at `object + kGroup`. The header holds the head and tail, and every
/// member's +kNext points at the next member. A save copy has the record shape but no such list, so it is refused here.
bool unit_group(uint64_t object, uint64_t* out) {
    uint64_t group = 0;
    // The heap view is 0x7800000000 and up; the upper bound used to be written with one zero less, so every real list header was
    // refused and the party list was never found. Keep both bounds at the full width.
    if (!raw_read(object + kGroup, &group, 8) || group < 0x7800000000ull || group >= 0x7c00000000ull) return false;
    uint64_t head = 0;
    if (!raw_read(group, &head, 8) || head < 0x7800000000ull || head >= 0x7c00000000ull) return false;
    uint64_t o = head;
    for (size_t i = 0; i < kGroupMax && o; ++i) {
        if (o == object) {
            if (out) *out = group;
            return true;
        }
        uint64_t next = 0;
        if (!raw_read(o + kNext, &next, 8)) return false;
        o = (next >= 0x7800000000ull && next < 0x7c00000000ull) ? next : 0;
    }
    return false;
}

/// Checks the block at `record` and fills `out`. False when the page is not readable or the values cannot be a unit's.
bool read_block(uint64_t record, Row* out) {
    if (!record || (record & 3)) return false;
    uint8_t b[kSpan] = {};
    if (!peek(record, b, sizeof b)) return false;
    // The block sits inside a unit object: object + 0 is a pointer into the game's main module and object + 8 points at the
    // object itself. The live battle held three such objects 0x8B0 apart (records at 0x…1ec, 0x…a9c, 0x…134c); the runs the
    // shape alone also matched (0x7803…, 0x79d…) do not have this header.
    if (record < kRecordInObject) return false;
    const uint64_t object = record - kRecordInObject;
    uint64_t first = 0, self = 0;
    if (!peek(object, &first, 8) || !peek(object + 8, &self, 8)) return false;
    if (first < 0x7100000000ull || first >= 0x7200000000ull || self != object) return false;
    // The group is filled by the scan and the hook (unit_group), not here: this runs for every row every frame, and the list walk
    // asks the mapping. A record whose list cannot be read keeps group 0.
    // The block has two padding runs: +4..+6 and +8..+0xC are zero in every copy found on a battle map. Without this check the
    // HP/level/EXP shape alone matches tens of thousands of zero-ish heap runs.
    if (b[4] || b[5] || b[8] || b[9] || b[10] || b[11]) return false;
    uint32_t hp = 0, exp = 0;
    uint16_t level = 0;
    std::memcpy(&hp, b + kHp, 4);
    // The level is one byte at +6. The byte at +7 is not part of it: one live record held 0x0206 there while its level was 6 and
    // its EXP total was 543, which only the byte read fits. A two-byte read turned that unit into level 518 and dropped it.
    level = b[kLevel];
    std::memcpy(&exp, b + kExp, 4);
    // Level 1 and 0 HP are real unit states: Reset level writes level 1, and a defeated unit can sit on the map at 0 HP. Empty
    // placeholder blocks also have that shape (level 1, HP 0, EXP 0), so these states require the game's identity record; real
    // units have it, while the placeholders fail read_identity. The old blanket level-2/HP-1 rule dropped real defeated or reset
    // units; the shape alone admitted 128 placeholders in a live battle.
    if (level < 1 || level > 99) return false;
    if (hp > 999) return false;
    const uint32_t base = (level - 1u) * 100u;
    if (exp < base || exp > base + 99u) return false;
    uint32_t pid = 0;
    uint16_t person = 0;
    const bool has_identity = read_identity(object, &pid, &person);
    if ((level < 2 || hp == 0) && !has_identity) return false;
    out->record = record;
    out->group = 0;
    out->hp = hp;
    out->level = level;
    // The identity is read with the block every time, so a reused record cannot show the name of the unit it replaced.
    out->pid = pid;
    out->person = person;
    out->source = 0;
    // Side marker, gained HP and the identity's base HP give the side and the real maximum HP even for units that are
    // in no save (green allies, enemies, reinforcements). A failed read leaves them 0, never a guess.
    uint32_t marker = 0;
    int16_t gained = 0;
    uint16_t base_hp = 0;
    if (peek(object + kTeamMarker, &marker, 4)) out->team_marker = marker;
    if (peek(object + kGainedHp, &gained, 2) && has_identity) {
        uint64_t idp = 0;
        if (peek(object + kIdentity, &idp, 8) && idp >= 0x1000 && peek(idp + kBaseHp, &base_hp, 2)) {
            const int32_t f = static_cast<int32_t>(base_hp) + static_cast<int32_t>(gained);
            if (f >= 1 && f <= 999) out->formula_max_hp = static_cast<uint32_t>(f);
        }
    }
    // Side stays unknown until the unit's list header names its group: a synthetic record without a list (the unit test
    // fixtures) must not pick a side from unrelated bytes at +0x568. The list walk and the hook set the side from the
    // group index and marker together.
    out->side = kSideUnknown;
    std::snprintf(out->name, sizeof out->name, "Unidentified unit");
    return true;
}

/// A unit object the unit manager currently lists in one of its group lists. `record` is object + kRecordInObject; `group` is the
/// list header (object + kGroup) and `group_index` is the header's index in the manager's 10-entry list table.
struct LiveUnit {
    uint64_t record = 0;
    uint64_t group = 0;
    uint32_t group_index = 0;
};

/// The live group lists as the game's unit manager holds them. Empty (and not authoritative) outside a battle or in the synthetic
/// heaps of the unit tests; callers then fall back to checking each record's own list membership with `unit_group`.
struct LiveRoster {
    bool authoritative = false;
    std::vector<LiveUnit> units;

    bool contains(uint64_t record) const {
        for (const LiveUnit& u : units)
            if (u.record == record) return true;
        return false;
    }
};

LiveRoster read_live_roster() {
    LiveRoster out;
    constexpr uint64_t kManagerGlobal = 0x7100000000ull + 0x220a350ull;
    constexpr uint64_t kSlotStride = 0x8b0ull;
    constexpr uint64_t kSlotCount = 250ull;
    uint64_t manager = 0, pool = 0;
    if (!raw_read(kManagerGlobal, &manager, 8) || manager < 0x7800000000ull || manager >= 0x7c00000000ull) return out;
    if (!raw_read(manager + 0x38, &pool, 8) || pool < 0x7800000000ull || pool >= 0x7c00000000ull) return out;
    const uint64_t table = pool + 0x87be0ull;
    if (table + 10 * 0x18 >= 0x7c00000000ull) return out;
    const uint64_t lo = pool, hi = pool + kSlotCount * kSlotStride;
    bool complete = true;
    for (uint32_t gi = 0; gi < 9; ++gi) {
        const uint64_t e = table + gi * 0x18;
        uint64_t head = 0, tail = 0, idx = 0;
        if (!raw_read(e, &head, 8) || !raw_read(e + 8, &tail, 8) || !raw_read(e + 16, &idx, 8)) {
            complete = false;
            continue;
        }
        if (!head && !tail) continue;   // an empty list slot
        if (!head || !tail) {
            complete = false;
            continue;
        }
        if (idx != gi) {
            complete = false;
            continue;
        }
        uint64_t o = head;
        bool closed = false;
        for (size_t step = 0; step < 64 && o; ++step) {
            if (o < lo || o >= hi || (o - lo) % kSlotStride != 0) break;
            uint64_t grp = 0;
            if (!raw_read(o + kGroup, &grp, 8) || grp != e) break;
            Row r;
            if (!read_block(o + kRecordInObject, &r)) break;
            out.units.push_back({o + kRecordInObject, e, gi});
            uint64_t next = 0;
            if (!raw_read(o + kNext, &next, 8)) break;
            if (!next || next == head) {
                closed = true;
                break;
            }
            if (next < lo || next >= hi || (next - lo) % kSlotStride != 0) break;
            o = next;
        }
        if (!closed) complete = false;
    }
    // A partially walked table could classify later members as stale; leave the caller on the per-record list check instead.
    if (!complete) out.units.clear();
    out.authoritative = complete && !out.units.empty();
    return out;
}

/// True when `record` is in a live group list. The manager's lists are authoritative when the game has deployed units; otherwise
/// the object's own list header is walked (the small synthetic heaps in the tests). A record-copy temporary is in no list.
bool record_in_live_group(uint64_t record, const LiveRoster& roster) {
    if (roster.authoritative) return roster.contains(record);
    if (record < kRecordInObject) return false;
    uint64_t group = 0;
    return unit_group(record - kRecordInObject, &group);
}

/// The list group and side of the person now at `record`. A reused address holds a new person, so the former owner's group and
/// side are cleared first. The live roster names the group and side when it holds the record; otherwise the record's own list
/// header does, and its table index names the side when a group walk has read the table base. Neither known leaves the side
/// unknown, never a guess.
void resolve_live_group(uint64_t record, uint32_t marker, Row* row) {
    row->group = 0;
    row->group_index = 0;
    row->side = kSideUnknown;
    const LiveRoster roster = read_live_roster();
    for (const LiveUnit& u : roster.units) {
        if (u.record != record) continue;
        row->group = u.group;
        row->group_index = u.group_index;
        row->side = side_for_group(u.group_index, marker);
        return;
    }
    if (roster.authoritative || record < kRecordInObject) return;
    uint64_t group = 0;
    if (!unit_group(record - kRecordInObject, &group)) return;
    row->group = group;
    const uint64_t tb = g_group_table.load(std::memory_order_relaxed);
    if (tb && group >= tb && (group - tb) % 0x18 == 0 && (group - tb) / 0x18 < 9) {
        row->group_index = static_cast<uint32_t>((group - tb) / 0x18);
        row->side = side_for_group(row->group_index, marker);
    }
}

bool read_live_unit(const LiveUnit& u, Row* out) {
    Row r;
    if (!read_block(u.record, &r)) return false;
    r.group = u.group;
    r.group_index = u.group_index;
    r.side = side_for_group(u.group_index, r.team_marker);
    *out = r;
    return true;
}

bool find_live_unit_for_pid(uint32_t pid, uint64_t exclude_record, const LiveRoster& roster, LiveUnit* out) {
    if (!pid || !roster.authoritative) return false;
    for (const LiveUnit& u : roster.units) {
        if (u.record == exclude_record) continue;
        Row r;
        if (!read_block(u.record, &r) || r.pid != pid) continue;
        if (out) *out = u;
        return true;
    }
    return false;
}

bool has_live_row_for_pid(const Row* rows, size_t n, uint32_t pid, const LiveRoster& roster) {
    if (!pid) return false;
    for (size_t i = 0; i < n; ++i)
        if (rows[i].pid == pid && record_in_live_group(rows[i].record, roster)) return true;
    return false;
}

/// Folds a duplicate of the same live record into the row that is kept: switches and the best-known maximum survive.
void merge_duplicate_row(Row& to, const Row& from) {
    if (from.max_hp < kInfiniteHp && from.max_hp > to.max_hp) to.max_hp = from.max_hp;
    if (from.save_max_hp > to.save_max_hp) to.save_max_hp = from.save_max_hp;
    to.infinite_hp = to.infinite_hp || from.infinite_hp;
    to.quick_level = to.quick_level || from.quick_level;
    if (!to.group && from.group) {
        to.group = from.group;
        to.group_index = from.group_index;
        to.side = from.side;
    }
    if (!to.source && from.source) to.source = from.source;
}

/// Drops stale duplicates of a person that is already in a live group list. A stale row (a record-copy temporary or a row left in
/// units.txt at an older address) is replaced by the manager's live group-list row for the same person id when there is one, and
/// otherwise dropped. Duplicate rows that resolve to the same live record are folded into one, so a stale row offered before the
/// live row cannot leave two live rows for the same person. Rows with no live group-list row are left alone, so several listed
/// copies still keep every copy. Called with the row lock held; does not lock or apply names.
size_t drop_stale_copies(Row* rows, size_t n, bool log) {
    if (!rows || !n) return n;
    const LiveRoster roster = read_live_roster();
    if (roster.authoritative) {
        for (size_t i = 0; i < n; ++i) {
            if (!rows[i].pid || record_in_live_group(rows[i].record, roster)) continue;
            LiveUnit lu;
            if (!find_live_unit_for_pid(rows[i].pid, rows[i].record, roster, &lu)) continue;
            Row live_row;
            if (!read_live_unit(lu, &live_row)) continue;
            const uint32_t keep_max = rows[i].max_hp;
            live_row.max_hp = std::max(live_row.max_hp, keep_max < kInfiniteHp ? keep_max : 0u);
            if (live_row.hp < kInfiniteHp && live_row.hp > live_row.max_hp) live_row.max_hp = live_row.hp;
            live_row.save_max_hp = rows[i].save_max_hp;
            live_row.infinite_hp = rows[i].infinite_hp;
            live_row.quick_level = rows[i].quick_level;
            live_row.source = rows[i].source ? rows[i].source : 2;
            rows[i] = live_row;
        }
    }
    bool live_row[kMax] = {};
    uint32_t live_pids[kMax] = {};
    size_t nlive = 0;
    for (size_t i = 0; i < n; ++i) {
        live_row[i] = rows[i].pid && record_in_live_group(rows[i].record, roster);
        if (!live_row[i]) continue;
        if (std::find(live_pids, live_pids + nlive, rows[i].pid) == live_pids + nlive && nlive < kMax) live_pids[nlive++] = rows[i].pid;
    }
    if (!nlive && n < 2) return n;
    size_t w = 0, dropped = 0;
    for (size_t i = 0; i < n; ++i) {
        const uint32_t pid = rows[i].pid;
        if (pid && !live_row[i] && std::find(live_pids, live_pids + nlive, pid) != live_pids + nlive) {
            ++dropped;
            continue;
        }
        if (live_row[i]) {
            bool merged = false;
            for (size_t k = 0; k < w; ++k) {
                if (rows[k].pid != pid || rows[k].record != rows[i].record) continue;
                merge_duplicate_row(rows[k], rows[i]);
                ++dropped;
                merged = true;
                break;
            }
            if (merged) continue;
        }
        rows[w++] = rows[i];
    }
    if (dropped && log)
        NXLOG_I(kTag, "dedupe: dropped %zu stale or duplicate row(s)", dropped);
    return w;
}

/// Re-reads every kept record once a second, so the shared file carries the HP, level and identity the game plays from right now even
/// while no page is open. The game reuses a record's address when a new map deploys units (the roster kept on the title screen became
/// the party of this map), and a reused address is a new person: its old maximum is dropped. A record that no longer checks is dropped
/// here, which is the signal that asks for a fresh walk. Returns true when anything changed. Call it without the lock.
bool refresh_rows() {
    bool changed = false;
    std::lock_guard<std::mutex> lk(st().mu);
    size_t w = 0;
    int named = 0;
    for (size_t i = 0; i < st().n; ++i) {
        Row& old = st().rows[i];
        Row r;
        if (!read_block(old.record, &r)) {
            changed = true;
            g_dropped.store(1, std::memory_order_relaxed);
            continue;
        }
        if (r.pid != old.pid || r.hp != old.hp || r.level != old.level) changed = true;
        const bool same_person = r.pid == old.pid || !r.pid || !old.pid;
        old.hp = r.hp;
        old.level = r.level;
        old.pid = r.pid;
        old.person = r.person;
        // The formula maximum and the team marker belong to the record read now, not to the row's former owner: the title roster
        // of this game puts its class-showcase units at the addresses the map later gives the party, and the old formula (50 for
        // Theodora's address) raised the new person's maximum HP above her real 34.
        old.formula_max_hp = r.formula_max_hp;
        old.team_marker = r.team_marker;
        // A held 999 is not a maximum, and a maximum seen under another person id belongs to nobody. Switches belong to the
        // person too: an address reused by another character must not inherit the previous character's cheats, list group or side.
        if (!same_person) {
            old.max_hp = r.hp < kInfiniteHp ? r.hp : 0;
            old.infinite_hp = false;
            old.quick_level = false;
            resolve_live_group(old.record, old.team_marker, &old);
        } else if (r.hp < kInfiniteHp && r.hp > old.max_hp) {
            old.max_hp = r.hp;
        }
        apply_names_locked(&old, 1);
        if (old.save_max_hp) ++named;
        st().rows[w++] = old;
    }
    const size_t before_dedupe = w;
    w = drop_stale_copies(st().rows, w, true);
    if (w != before_dedupe) changed = true;
    if (w) apply_names_locked(st().rows, w);
    st().n = w;
    if (named) g_named.store(1, std::memory_order_relaxed);
    else if (w == 0 || !g_named.load(std::memory_order_relaxed)) g_named.store(0, std::memory_order_relaxed);
    return changed;
}

void dump(const Row& r) {
    uint8_t b[kSpan] = {};
    if (!peek(r.record, b, sizeof b)) return;
    char hex[kSpan * 3 + 1] = {};
    for (size_t i = 0; i < kSpan; ++i) std::snprintf(hex + i * 3, 4, "%02x ", b[i]);
    NXLOG_I(kTag, "record 0x%llx: level %u HP %u (max seen %u) | %s", static_cast<unsigned long long>(r.record),
            static_cast<unsigned>(r.level), r.hp, r.max_hp, hex);
}

struct Offer {
    size_t slot = 0;
    uint64_t offers = 0;
    bool dump_now = false;
};

/// Counts one offer from a site and decides whether to dump it. `site` is a main offset.
Offer offer_begin(uint64_t site) {
    Offer o;
    std::lock_guard<std::mutex> lk(st().mu);
    SiteStat* s = nullptr;
    for (size_t i = 0; i < st().nsites; ++i)
        if (st().sites[i].site == site) s = &st().sites[i];
    if (!s && st().nsites < kSites) s = &st().sites[st().nsites++];
    if (!s) return o;
    s->site = site;
    ++s->offers;
    o.slot = static_cast<size_t>(s - st().sites);
    o.offers = s->offers;
    if (s->dumps < kDumpPerSite) {
        ++s->dumps;
        o.dump_now = true;
    }
    return o;
}

/// One line per site at 1, 100, 1,000 and then every 100,000 offers: proves the hook runs, and how much it keeps.
void offer_log(const Offer& o, bool was_unit) {
    const bool say = o.offers == 1 || o.offers == 100 || o.offers == 1000 || o.offers % 100000 == 0;
    if (!say) return;
    uint64_t kept = 0, site = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (o.slot < st().nsites) {
            kept = st().sites[o.slot].kept;
            site = st().sites[o.slot].site;
        }
    }
    NXLOG_I(kTag, "main + 0x%llx: %llu offer(s), %llu kept%s", static_cast<unsigned long long>(site),
            static_cast<unsigned long long>(o.offers), static_cast<unsigned long long>(kept), was_unit ? " (unit)" : "");
}

/// True when every row the hook kept is still a member of the party list. The game also copies a unit for the level-up screen; that copy
/// is not a member, and the real units stay in the list, so this guard keeps such a copy from asking for a walk. Call it with the lock held.
bool table_in_party_list_locked() {
    const uint64_t g = g_player_group.load(std::memory_order_relaxed);
    if (!g) return true;
    uint64_t node = 0;
    if (!raw_read(g, &node, 8)) return false;   // the list this table was built from is gone
    uint64_t members[64] = {};
    size_t n = 0;
    for (int i = 0; node && i < 64; ++i) {
        members[n++] = node + kRecordInObject;
        uint64_t next = 0;
        if (!raw_read(node + kNext, &next, 8)) break;
        node = next;
    }
    for (size_t i = 0; i < st().n; ++i) {
        const Row& row = st().rows[i];
        if (row.source != 1 || row.group != g) continue;
        bool found = false;
        for (size_t j = 0; j < n; ++j)
            if (members[j] == row.record) found = true;
        if (!found) return false;
    }
    return true;
}

/// The same guard for a caller that holds no lock.
bool table_in_party_list() {
    std::lock_guard<std::mutex> lk(st().mu);
    return table_in_party_list_locked();
}

/// Keeps one checked record, or raises its max HP when the same record offers a higher HP. `offered` and `site` are for the log line.
void keep(uint64_t offered, uint64_t site, const Offer& o, Row r) {
    // The hook may see any unit the game copies (a forecast can name an enemy). Once the party's list is known, a row from another
    // list is not kept; the scan's named-list choice replaces it when names are available.
    const uint64_t known_group = g_player_group.load(std::memory_order_relaxed);
    // Save-known people arriving together in a list the table is not on: the game has deployed the party there, and the rows the
    // table holds came from an earlier scene (an intro roster, whose people the save does not name). Two of them ask for a rescan;
    // that walk keeps the list with the most save-known people, so it lands on the deployed party instead of the old list.
    if (r.group && r.pid && known_group && r.group != known_group && (r.side == kSideUnknown || r.side == kSidePlayer)) {
        std::lock_guard<std::mutex> lk(st().mu);
        meta_refresh_locked(steady_ms());
        if (st().meta.count(r.pid)) {
            static uint64_t cand_group = 0;
            static size_t cand_known = 0;
            static int64_t cand_ms = 0;
            const int64_t now = steady_ms();
            if (cand_group != r.group || now - cand_ms > 8000) {
                cand_group = r.group;
                cand_known = 0;
            }
            cand_ms = now;
            ++cand_known;
            if (cand_known >= 2 && !g_map_changed.exchange(1, std::memory_order_relaxed))
                NXLOG_I(kTag, "map change: list 0x%llx holds %zu save-known unit(s); the deployed party is there",
                        static_cast<unsigned long long>(r.group), cand_known);
        }
    }
    if (r.group && (r.side == kSideUnknown || r.side == kSidePlayer)) {
        bool stale_relocation = false;
        if (known_group && r.group != known_group) {
            // A character the table already keeps arrives in another list: the game rebuilt its deployment. Enemies are never a kept
            // character, so an enemy list does not raise this. If the table's old record for that same person no longer checks (the
            // game freed it), this is a relocation: fall through and let the person-id rebind below move the row and its switches.
            bool party_pid = false;
            {
                std::lock_guard<std::mutex> lk(st().mu);
                for (size_t i = 0; i < st().n; ++i)
                    if (r.pid && st().rows[i].pid == r.pid) {
                        party_pid = true;
                        Row old_cur;
                        if (!read_block(st().rows[i].record, &old_cur) || old_cur.pid != r.pid) stale_relocation = true;
                    }
            }
            if (party_pid && !stale_relocation) {
                if (!table_in_party_list() && !g_map_changed.exchange(1, std::memory_order_relaxed))
                    NXLOG_I(kTag, "map change: party unit 0x%llx arrived in list 0x%llx, not 0x%llx",
                            static_cast<unsigned long long>(offered), static_cast<unsigned long long>(r.group),
                            static_cast<unsigned long long>(known_group));
                return;
            }
        }
        if (!known_group || stale_relocation) g_player_group.store(r.group, std::memory_order_relaxed);
        uint64_t head = 0, tail = 0;
        if (raw_read(r.group, &head, 8) && raw_read(r.group + 8, &tail, 8)) {
            const uint64_t ph = g_party_head.load(std::memory_order_relaxed);
            if (ph && (head != ph || tail != g_party_tail.load(std::memory_order_relaxed)) && !table_in_party_list() &&
                !g_map_changed.exchange(1, std::memory_order_relaxed))
                NXLOG_I(kTag, "map change: party list 0x%llx now runs 0x%llx..0x%llx", static_cast<unsigned long long>(r.group),
                        static_cast<unsigned long long>(head), static_cast<unsigned long long>(tail));
            g_party_head.store(head, std::memory_order_relaxed);
            g_party_tail.store(tail, std::memory_order_relaxed);
        }
    }
    // A person the table already keeps arriving at a new address means the game rebuilt or relocated the unit (a new map,
    // a turn transition or a class change). If the old object still checks and is still in the party list, this offer is
    // only a temporary copy (the level-up screen makes one), so the table stays on the live object. If the old object no
    // longer checks or left the party list, rebind the row to the new object here, carrying its saved maximum and its
    // switches by person id. That keeps enforcement on the unit without waiting for a full heap walk.
    if (r.pid) {
        std::lock_guard<std::mutex> lk(st().mu);
        const LiveRoster roster = read_live_roster();
        bool new_live = record_in_live_group(r.record, roster);
        // A record-copy temporary can be offered before the live unit or in place of it. Resolve it to the live group-list unit of
        // the same person id before it can become (or replace) a table row.
        if (!new_live && roster.authoritative) {
            LiveUnit lu;
            if (find_live_unit_for_pid(r.pid, r.record, roster, &lu)) {
                Row live_row;
                if (read_live_unit(lu, &live_row)) {
                    NXLOG_I(kTag, "unit 0x%llx for pid 0x%x is outside the live group lists; using live group unit 0x%llx",
                            static_cast<unsigned long long>(r.record), r.pid, static_cast<unsigned long long>(lu.record));
                    r = live_row;
                    new_live = true;
                }
            }
        }
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].pid != r.pid || st().rows[i].record == r.record) continue;
            Row old_cur;
            const bool old_live = read_block(st().rows[i].record, &old_cur) && old_cur.pid == r.pid;
            const bool old_in_live = record_in_live_group(st().rows[i].record, roster);
            const bool in_party = table_in_party_list_locked();
            if (new_live && !old_in_live) {
                NXLOG_I(kTag, "stale copy 0x%llx for pid 0x%x is replaced by live group unit 0x%llx",
                        static_cast<unsigned long long>(st().rows[i].record), r.pid, static_cast<unsigned long long>(r.record));
                // fall through to the rebind below
            } else if (old_in_live && !new_live) {
                NXLOG_I(kTag, "unit 0x%llx is a copy for pid 0x%x (was 0x%llx); the live group list holds the table, no scan",
                        static_cast<unsigned long long>(r.record), r.pid, static_cast<unsigned long long>(st().rows[i].record));
                return;
            } else if (old_live && in_party) {
                NXLOG_I(kTag, "unit 0x%llx is a copy for pid 0x%x (was 0x%llx); the party list still holds the table, no scan",
                        static_cast<unsigned long long>(r.record), r.pid, static_cast<unsigned long long>(st().rows[i].record));
                return;
            }
            Row rebound = r;
            const uint32_t seen = r.hp < kInfiniteHp ? r.hp : 0;
            rebound.max_hp = std::max(st().rows[i].max_hp, seen);
            rebound.save_max_hp = st().rows[i].save_max_hp;
            rebound.infinite_hp = st().rows[i].infinite_hp;
            rebound.quick_level = st().rows[i].quick_level;
            rebound.source = 1;
            const uint64_t previous = st().rows[i].record;
            st().rows[i] = rebound;
            apply_names_locked(st().rows + i, 1);
            if (r.group && (!g_player_group.load(std::memory_order_relaxed) || !in_party)) {
                g_player_group.store(r.group, std::memory_order_relaxed);
                uint64_t head = 0, tail = 0;
                if (raw_read(r.group, &head, 8) && raw_read(r.group + 8, &tail, 8)) {
                    g_party_head.store(head, std::memory_order_relaxed);
                    g_party_tail.store(tail, std::memory_order_relaxed);
                }
            }
            remember(r.record);
            NXLOG_I(kTag, "re-bound pid 0x%x: record 0x%llx -> 0x%llx (HP %u, level %u, switches kept)", r.pid,
                    static_cast<unsigned long long>(previous), static_cast<unsigned long long>(r.record), r.hp, r.level);
            return;
        }
    }
    bool dump_it = false;
    bool is_new = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        ++st().seen;
        if (o.slot < st().nsites) ++st().sites[o.slot].kept;
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != r.record) continue;
            // The address can be reused by another unit (a class intro becomes a battle): a highest HP seen for the previous
            // person is not this person's maximum. Only the same person id may raise the stored maximum, and a held 999 is not
            // a maximum: the hook can offer a copy while the switch holds the unit there.
            const uint32_t seen = r.hp < kInfiniteHp ? r.hp : 0;
            const bool new_person = st().rows[i].pid != r.pid && r.pid != 0;
            if (new_person) {
                st().rows[i].max_hp = seen;
                st().rows[i].infinite_hp = false;
                st().rows[i].quick_level = false;
                // The previous owner's list group and side are not this person's; take the new person's own.
                resolve_live_group(r.record, r.team_marker, &st().rows[i]);
            }
            if (seen > st().rows[i].max_hp) st().rows[i].max_hp = seen;
            st().rows[i].hp = r.hp;
            st().rows[i].level = r.level;
            st().rows[i].pid = r.pid;
            st().rows[i].person = r.person;
            st().rows[i].source = 1;
            if (!new_person) {
                st().rows[i].side = r.side;
                st().rows[i].group = r.group ? r.group : st().rows[i].group;
            }
            st().rows[i].team_marker = r.team_marker;
            st().rows[i].formula_max_hp = r.formula_max_hp;
            if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > st().rows[i].max_hp)
                st().rows[i].max_hp = r.formula_max_hp;
            apply_names_locked(st().rows + i, 1);
            return;
        }
        if (st().n == kMax) return;
        st().rows[st().n] = r;
        st().rows[st().n].max_hp = r.hp < kInfiniteHp ? r.hp : 0;
        if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > st().rows[st().n].max_hp)
            st().rows[st().n].max_hp = r.formula_max_hp;
        st().rows[st().n].source = 1;
        ++st().n;
        apply_names_locked(st().rows + st().n - 1, 1);
        is_new = true;
        if (st().logged < kLogFirst) {
            ++st().logged;
            dump_it = true;
        }
    }
    remember(r.record);
    if (dump_it) {
        NXLOG_I(kTag, "record 0x%llx from main + 0x%llx (offered 0x%llx)", static_cast<unsigned long long>(r.record),
                static_cast<unsigned long long>(site), static_cast<unsigned long long>(offered));
        dump(r);
    }
    if (is_new) NXLOG_I(kTag, "%zu unit record(s) found from the game's own unit code", count());
}

}  // namespace

/// Defined with the scan: one more walk of the heap while the table names nobody.
void retry_unnamed();

void note_unit(uint64_t unit, uint64_t site) {
    const Offer o = offer_begin(site);
    if (!unit || (unit & 3)) return;
    const uint64_t record = unit + kRecord;
    if (o.dump_now) {
        NXLOG_I(kTag, "main + 0x%llx offered unit 0x%llx (offer %llu): the block at +0x%llx", static_cast<unsigned long long>(site),
                static_cast<unsigned long long>(unit), static_cast<unsigned long long>(o.offers),
                static_cast<unsigned long long>(kRecord));
        dump_hex("unit", unit);
        dump_hex("block", record);
    }
    if (recently_noted(record)) return offer_log(o, false);
    Row r;
    if (read_block(record, &r)) {
        unit_group(unit, &r.group);
        const uint64_t tb = g_group_table.load(std::memory_order_relaxed);
        if (r.group && tb && r.group >= tb && (r.group - tb) % 0x18 == 0 && (r.group - tb) / 0x18 < 9)
            r.side = side_for_group(static_cast<uint32_t>((r.group - tb) / 0x18), r.team_marker);
        g_offer_ms.store(steady_ms(), std::memory_order_relaxed);
        offer_log(o, true);
        return keep(unit, site, o, r);
    }
    offer_log(o, false);
}

void note_damage(uint64_t candidate, uint64_t site) {
    static std::atomic<int> calls{0};
    const int n = calls.fetch_add(1, std::memory_order_relaxed);
    if (n >= 24) return;
    NXLOG_I(kTag, "damage probe %d: main + 0x%llx x0=0x%llx", n, static_cast<unsigned long long>(site),
            static_cast<unsigned long long>(candidate));
    // The same pointer is checked as a unit object, as a record, and 0x5D0 below the record (the HP field the damage code's own
    // disassembly names at +0x7BC). One of these bases will show a known person id and HP; nothing here writes.
    const uint64_t bases[3] = {candidate, candidate >= kRecordInObject ? candidate - kRecordInObject : 0, candidate >= 0x5D0 ? candidate - 0x5D0 : 0};
    for (uint64_t object : bases) {
        if (!object) continue;
        Row r;
        if (!read_block(object + kRecordInObject, &r)) continue;
        NXLOG_I(kTag, "  object 0x%llx: pid 0x%x person %u HP %u level %u record 0x%llx", static_cast<unsigned long long>(object), r.pid,
                static_cast<unsigned>(r.person), r.hp, r.level, static_cast<unsigned long long>(r.record));
    }
    uint32_t at7bc = 0, at1ec = 0;
    uint64_t id = 0;
    if (peek(candidate + 0x7BC, &at7bc, 4)) NXLOG_I(kTag, "  [x0+0x7BC] = %u", at7bc);
    if (peek(candidate + 0x1EC, &at1ec, 4)) NXLOG_I(kTag, "  [x0+0x1EC] = %u", at1ec);
    if (peek(candidate + kIdentity, &id, 8)) NXLOG_I(kTag, "  [x0+0x188] = 0x%llx", static_cast<unsigned long long>(id));
}

size_t list(Row* out, size_t cap) {
    if (!out || !cap) return 0;
    std::lock_guard<std::mutex> lk(st().mu);
    const size_t n = st().n < cap ? st().n : cap;
    std::memcpy(out, st().rows, n * sizeof *out);
    return n;
}

bool read(uint64_t record, Row* out) {
    if (!out) return false;
    Row r;
    if (!read_block(record, &r)) return false;
    *out = r;
    return true;
}

bool infinite_hp() { return config_get_bool("cheats", "infinite_hp", false); }

void set_infinite_hp(bool on) {
    std::string err;
    if (!config_write("cheats", "infinite_hp", on ? "1" : "0", &err))
        NXLOG_W(kTag, "could not save the infinite HP switch: %s", err.c_str());
    NXLOG_I(kTag, "infinite HP %s", on ? "on: every kept record is held at 999 HP" : "off");
}

/// Holds one character at the high HP target: every kept row with the same person id (or, when the identity is unknown, this record
/// alone) is written when the game has lowered it. Never lowers a unit that is above the target. Returns how many rows are at the
/// target after the call.
size_t hold_character(const Row* rows, size_t n, const Row& who) {
    uint64_t targets[kMax];
    size_t nt = 0;
    // The target is the held HP, not the save's maximum: a critical hit can exceed a small maximum, and the game keeps and draws a
    // u32 current HP above the maximum (a live panel showed 999/34). Max HP is computed by the game and is not in the unit object,
    // so only current HP can be raised. A hit of 999 or more can still defeat the unit; this is extra HP, not immunity.
    const uint32_t want = kInfiniteHp;
    for (size_t j = 0; j < n; ++j) {
        const bool same = rows[j].record == who.record || (who.pid && rows[j].pid == who.pid);
        if (!same) continue;
        bool seen = false;
        for (size_t k = 0; k < nt; ++k)
            if (targets[k] == rows[j].record) seen = true;
        if (!seen && nt < kMax) targets[nt++] = rows[j].record;
    }
    size_t held = 0;
    for (size_t k = 0; k < nt; ++k) {
        uint8_t b[kSpan] = {};
        if (!peek(targets[k], b, sizeof b)) continue;
        uint32_t hp = 0;
        std::memcpy(&hp, b + kHp, 4);
        if (hp >= want) {
            ++held;   // never lower a unit that is above the known maximum
            continue;
        }
        if (poke(targets[k] + kHp, &want, 4)) ++held;
    }
    return held;
}

/// True when an earlier flagged row already covers this character, so a duplicate copy is not written twice per frame.
bool first_protected(const Row* rows, size_t n, size_t i) {
    for (size_t k = 0; k < i; ++k) {
        if (!rows[k].infinite_hp) continue;
        if (rows[k].record == rows[i].record) return false;
        if (rows[i].pid && rows[k].pid == rows[i].pid) return false;
    }
    return true;
}

size_t fill_hp() {
    Row rows[kMax];
    size_t n = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        n = st().n;
        std::memcpy(rows, st().rows, n * sizeof *rows);
    }
    size_t written = 0;
    for (size_t i = 0; i < n; ++i) {
        if (!rows[i].infinite_hp || !first_protected(rows, n, i)) continue;
        written += hold_character(rows, n, rows[i]);
    }
    static size_t logged = 0;
    if (written && logged != written) {
        logged = written;
        NXLOG_I(kTag, "infinite HP: %zu record(s) held at %u HP", written, kInfiniteHp);
    }
    return written;
}

namespace {

/// Writes one level and its EXP-into-level value to every kept copy of the same character, after checking each copy's
/// own block and identity. A copy whose address no longer matches the character is skipped, never written under
/// another person's identity.
bool write_level_and_exp(uint64_t record, uint32_t level, uint32_t exp_into, std::string* err) {
    if (level < 1 || level > 99 || exp_into > 99) {
        if (err) *err = "level must be between 1 and 99 and EXP into the level between 0 and 99";
        return false;
    }
    Row cur;
    if (!read_block(record, &cur)) {
        if (err) *err = "the record is no longer a unit; look for units again";
        return false;
    }
    if (!cur.pid) {
        if (err) *err = "the unit has no verified person identity; find units again";
        return false;
    }
    // read_block clears the side (it never guesses one from the record alone); the row the engine keeps carries the side from
    // the unit's list. A record the table does not hold counts as unknown and is allowed, as before.
    const auto kept_side = [](uint64_t rec) -> uint32_t {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].record == rec) return st().rows[i].side;
        return kSideUnknown;
    };
    const uint32_t side = kept_side(record);
    if (side != kSideUnknown && side != kSidePlayer) {
        if (err) *err = "experience and level changes apply only to player-controlled units";
        return false;
    }
    uint64_t targets[kMax];
    size_t nt = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n && nt < kMax; ++i) {
            const Row& r = st().rows[i];
            if (r.record == record || r.pid == cur.pid) targets[nt++] = r.record;
        }
    }
    if (!nt) targets[nt++] = record;
    const uint8_t lv = static_cast<uint8_t>(level);
    const uint32_t total = (level - 1u) * 100u + exp_into;
    size_t done = 0;
    for (size_t k = 0; k < nt; ++k) {
        Row t;
        if (!read_block(targets[k], &t)) continue;
        // A known source person id requires every target copy to read back the same nonzero id; an unreadable or
        // zero identity is never written under this person's action. A copy on a non-player side is never written.
        if (t.pid != cur.pid) continue;
        const uint32_t copy_side = kept_side(targets[k]);
        if (copy_side != kSideUnknown && copy_side != kSidePlayer) continue;
        if (!poke(targets[k] + kLevel, &lv, 1) || !poke(targets[k] + kExp, &total, 4)) continue;
        ++done;
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != targets[k]) continue;
            st().rows[i].level = level;
            break;
        }
    }
    if (!done) {
        if (err) *err = "the write was refused: the block is outside the heap's writable pages";
        return false;
    }
    NXLOG_I(kTag, "pid 0x%x: level %u, EXP total %u on %zu record(s)", cur.pid, level, total, done);
    return true;
}

}  // namespace

bool set_hp(uint64_t record, uint32_t hp, std::string* err) {
    if (hp > 999) {
        if (err) *err = "current HP must be between 0 and 999";
        return false;
    }
    Row cur;
    if (!read_block(record, &cur)) {
        if (err) *err = "the record is no longer a unit; look for units again";
        return false;
    }
    if (!cur.pid) {
        if (err) *err = "the unit has no verified person identity; find units again";
        return false;
    }
    uint64_t targets[kMax];
    size_t nt = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n && nt < kMax; ++i) {
            const Row& r = st().rows[i];
            if (r.record == record || r.pid == cur.pid) targets[nt++] = r.record;
        }
    }
    if (!nt) targets[nt++] = record;
    size_t done = 0;
    for (size_t k = 0; k < nt; ++k) {
        Row t;
        if (!read_block(targets[k], &t)) continue;
        if (t.pid != cur.pid) continue;
        if (!poke(targets[k] + kHp, &hp, 4)) continue;
        ++done;
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record == targets[k]) {
                st().rows[i].hp = hp;
                break;
            }
        }
    }
    if (!done) {
        if (err) *err = "the write was refused: the block is outside the heap's writable pages";
        return false;
    }
    NXLOG_I(kTag, "pid 0x%x: current HP set to %u on %zu record(s)", cur.pid, hp, done);
    return true;
}

bool set_level(uint64_t record, uint32_t level, uint32_t exp_into_level, std::string* err) {
    return write_level_and_exp(record, level, exp_into_level, err);
}

bool set_exp(uint64_t record, uint32_t exp_into_level, std::string* err) {
    if (exp_into_level > 99) {
        if (err) *err = "EXP into the current level must be between 0 and 99";
        return false;
    }
    Row cur;
    if (!read_block(record, &cur)) {
        if (err) *err = "the record is no longer a unit; look for units again";
        return false;
    }
    return write_level_and_exp(record, cur.level, exp_into_level, err);
}

bool apply(size_t index, UnitAction what, std::string* err) {
    Row row;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (index >= st().n) {
            if (err) *err = "the record is no longer in the list; look for units again";
            return false;
        }
        row = st().rows[index];
    }
    Row cur;
    if (!read_block(row.record, &cur)) {
        if (err) *err = "the record is no longer a unit; look for units again";
        return false;
    }
    unsigned level = cur.level;
    switch (what) {
        case UnitAction::RestoreHp:
            // Restore HP is identity-based: it writes every kept copy of this character, never a look-alike.
            return restore_hp(row.record, err) != 0;
        case UnitAction::LevelUp:
            if (level >= 99) {
                if (err) *err = "the unit is already at level 99";
                return false;
            }
            ++level;
            break;
        case UnitAction::SetLevel10:
            level = 10;
            break;
        case UnitAction::ResetLevel:
            level = 1;
            break;
    }
    return write_level_and_exp(row.record, level, 0, err);
}

size_t restore_hp(uint64_t record, std::string* err) {
    Row cur;
    if (!read_block(record, &cur)) {
        if (err) *err = "the record is no longer a unit; look for units again";
        return 0;
    }
    uint32_t want = 0;
    bool from_save = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        meta_refresh_locked(steady_ms());
        // The save's maximum is authoritative. A highest HP seen is only a fallback for a unit the save does not list: a record's
        // address can be reused by another character, and its old "seen" value must never become this character's maximum.
        if (cur.pid) {
            const auto it = st().meta.find(cur.pid);
            if (it != st().meta.end()) {
                from_save = true;
                want = it->second.second;
            }
        }
        // The game's base HP plus gained HP is a true maximum for every unit, including green allies and enemies that no
        // save lists. The save's value can be higher (story bonuses); the highest HP seen is the last fallback.
        if (cur.formula_max_hp < kInfiniteHp && cur.formula_max_hp > want) want = cur.formula_max_hp;
        if (!from_save) {
            if (cur.max_hp > want && cur.max_hp < kInfiniteHp) want = cur.max_hp;
            for (size_t i = 0; i < st().n; ++i) {
                if (st().rows[i].record != record && !(cur.pid && st().rows[i].pid == cur.pid)) continue;
                if (st().rows[i].max_hp > want && st().rows[i].max_hp < kInfiniteHp) want = st().rows[i].max_hp;
            }
        }
    }
    if (!want || want >= kInfiniteHp) {
        if (err) *err = "the maximum HP of this unit is not known; the game's base HP did not read and the save has no maximum";
        return 0;
    }
    if (want < cur.hp) want = cur.hp;   // never lower a character that is above its saved maximum (a level-up after the save)
    if (!from_save && want <= cur.hp) {
        if (err) *err = "the maximum HP of this unit is not known: only " + std::to_string(cur.hp) + " HP has been seen, which is not a maximum";
        return 0;
    }
    uint64_t targets[kMax];
    size_t nt = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            const bool same = st().rows[i].record == record || (cur.pid && st().rows[i].pid == cur.pid);
            if (same && nt < kMax) targets[nt++] = st().rows[i].record;
        }
    }
    if (!nt) targets[nt++] = record;
    size_t done = 0;
    for (size_t i = 0; i < nt; ++i) {
        Row r;
        if (!read_block(targets[i], &r)) continue;   // a stale duplicate is skipped, not written
        if (cur.pid && r.pid && r.pid != cur.pid) continue;   // the record was reused for another character
        if (r.hp == want) {
            ++done;
            continue;
        }
        if (!poke(targets[i] + kHp, &want, 4)) continue;
        // Confirm the game's memory holds the restored value before reporting success.
        uint32_t back = 0;
        if (peek(targets[i] + kHp, &back, 4) && back == want) ++done;
    }
    if (!done) {
        if (err) *err = "the write was refused or did not read back at the target HP";
        return 0;
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            bool hit = false;
            for (size_t k = 0; k < nt; ++k)
                if (st().rows[i].record == targets[k]) hit = true;
            if (!hit) continue;
            st().rows[i].hp = want;
            if (want < kInfiniteHp && want > st().rows[i].max_hp) st().rows[i].max_hp = want;
        }
    }
    NXLOG_I(kTag, "restore HP: record 0x%llx (pid 0x%x, %s) from %u to %u on %zu record(s)",
            static_cast<unsigned long long>(record), cur.pid, cur.name, cur.hp, want, done);
    return done;
}

// ---- the state the launcher's Cheats page shares -------------------------------------------------------------------

namespace {

/// `cheats\units.txt` beside the ini: the launcher builds the same path from the game's run folder.
fs::path shared_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "units.txt";
}

fs::path suspend_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "suspend.txt";
}

/// Reads `cheats/suspend.txt`: `pid <run pid>` then `suspended <0|1>`. A file for another run, or a missing file,
/// means not suspended. The launcher writes it when Suspend is pressed, and the same file survives a restart.
void poll_suspend() {
    const fs::path p = suspend_path();
    if (p.empty()) {
        g_suspended.store(0, std::memory_order_relaxed);
        return;
    }
    std::string text;
    if (cheat_files::read(p, &text) != cheat_files::ReadStatus::Ok) {
        g_suspended.store(0, std::memory_order_relaxed);
        return;
    }
    const uint32_t own = platform::process_id();
    bool mine = false, suspended = false, have_value = false;
    std::istringstream f(text);
    std::string line;
    while (std::getline(f, line)) {
        std::istringstream ls(line);
        std::string head;
        if (!(ls >> head)) continue;
        if (head == "pid") {
            uint32_t p = 0;
            if (ls >> p) mine = p == own;
        } else if (head == "suspended") {
            int v = 0;
            if (ls >> v) {
                suspended = v != 0;
                have_value = true;
            }
        }
    }
    g_suspended.store(mine && have_value && suspended ? 1 : 0, std::memory_order_relaxed);
}

uint32_t exp_of(uint64_t record) {
    uint8_t b[kSpan] = {};
    if (!peek(record, b, sizeof b)) return 0;
    uint32_t e = 0;
    std::memcpy(&e, b + kExp, 4);
    return e;
}

struct Entry {
    uint64_t record = 0;
    uint32_t hp = 0, max_hp = 0, level = 0, exp = 0;
    bool infinite_hp = false, quick_level = false;
    uint32_t pid = 0;   // optional eighth column; 0 when an older launcher wrote the row
};

/// Applies the same live-group dedupe to shared-file entries after the three-way merge, so a stale copy row an older build or the
/// launcher left in units.txt is not written back.
std::vector<Entry> drop_stale_entries(std::vector<Entry> entries) {
    if (entries.size() < 2) return entries;
    const LiveRoster roster = read_live_roster();
    std::vector<uint32_t> live_pids;
    for (const Entry& e : entries) {
        if (!e.pid || !record_in_live_group(e.record, roster)) continue;
        if (std::find(live_pids.begin(), live_pids.end(), e.pid) == live_pids.end()) live_pids.push_back(e.pid);
    }
    if (live_pids.empty()) return entries;
    const size_t before = entries.size();
    entries.erase(std::remove_if(entries.begin(), entries.end(),
                                 [&](const Entry& e) {
                                     return e.pid && std::find(live_pids.begin(), live_pids.end(), e.pid) != live_pids.end() &&
                                            !record_in_live_group(e.record, roster);
                                 }),
                  entries.end());
    if (entries.size() != before)
        NXLOG_I(kTag, "dedupe: dropped %zu stale copy row(s) from the shared unit file", before - entries.size());
    return entries;
}

/// The file's text. A row this engine keeps has no EXP field of its own (the scan reads it from the block), so it is read here.
/// A stale copy of a person the live group list already holds is never written.
std::string encode_shared(uint32_t pid, const Row* rows, size_t n, const SharedRow* extra, size_t nx) {
    const LiveRoster roster = read_live_roster();
    std::vector<uint32_t> live_pids;
    const auto note_live = [&](uint64_t record, uint32_t entry_pid) {
        if (!entry_pid || !record_in_live_group(record, roster)) return;
        if (std::find(live_pids.begin(), live_pids.end(), entry_pid) == live_pids.end()) live_pids.push_back(entry_pid);
    };
    for (size_t i = 0; i < n; ++i) note_live(rows[i].record, rows[i].pid);
    for (size_t i = 0; i < nx; ++i) note_live(extra[i].record, extra[i].pid);
    const auto stale_copy = [&](uint64_t record, uint32_t entry_pid) {
        return entry_pid && std::find(live_pids.begin(), live_pids.end(), entry_pid) != live_pids.end() &&
               !record_in_live_group(record, roster);
    };
    std::ostringstream o;
    o << "# EmblemWeave unit cheats. The launcher and the engine both read and write this file.\n";
    o << "pid " << pid << "\n";
    char line[192];
    for (size_t i = 0; i < n; ++i) {
        if (stale_copy(rows[i].record, rows[i].pid)) continue;
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d %u\n", static_cast<unsigned long long>(rows[i].record), rows[i].hp,
                      rows[i].max_hp < kInfiniteHp ? rows[i].max_hp : 0, rows[i].level, exp_of(rows[i].record), rows[i].infinite_hp ? 1 : 0,
                      rows[i].quick_level ? 1 : 0, rows[i].pid);
        o << line;
    }
    for (size_t i = 0; i < nx; ++i) {
        if (stale_copy(extra[i].record, extra[i].pid)) continue;
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d %u\n", static_cast<unsigned long long>(extra[i].record), extra[i].hp,
                      extra[i].max_hp < kInfiniteHp ? extra[i].max_hp : 0, extra[i].level, extra[i].exp, extra[i].infinite_hp ? 1 : 0,
                      extra[i].quick_level ? 1 : 0, extra[i].pid);
        o << line;
    }
    return o.str();
}

std::string encode_entries(uint32_t pid, const std::vector<Entry>& entries) {
    std::ostringstream o;
    o << "# EmblemWeave unit cheats. The launcher and the engine both read and write this file.\n";
    o << "pid " << pid << "\n";
    char line[192];
    for (const Entry& e : entries) {
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d %u\n", static_cast<unsigned long long>(e.record), e.hp, e.max_hp, e.level,
                      e.exp, e.infinite_hp ? 1 : 0, e.quick_level ? 1 : 0, e.pid);
        o << line;
    }
    return o.str();
}

/// False when the text carries no pid line, or one for another run of the game (its addresses mean nothing here).
bool decode_shared(const std::string& text, uint32_t pid, std::vector<Entry>* out) {
    out->clear();
    std::istringstream in(text);
    std::string line;
    bool have_pid = false;
    while (std::getline(in, line)) {
        const size_t b = line.find_first_not_of(" \t\r");
        if (b == std::string::npos || line[b] == '#') continue;
        std::istringstream ls(line.substr(b));
        std::string head;
        ls >> head;
        if (head == "pid") {
            uint32_t p = 0;
            ls >> p;
            have_pid = true;
            if (p != pid) return false;
            continue;
        }
        if (head.rfind("0x", 0) != 0) continue;
        Entry e;
        e.record = std::strtoull(head.c_str() + 2, nullptr, 16);
        unsigned hp = 0, mx = 0, lv = 0, ex = 0, inf = 0, qk = 0, pid_col = 0;
        if (!(ls >> hp >> mx >> lv >> ex >> inf >> qk)) continue;
        if (!(ls >> pid_col)) pid_col = 0;
        if (!e.record || (e.record & 3) || lv < 1 || lv > 99 || hp > 999 || mx > 999) continue;
        e.pid = pid_col;
        e.hp = hp;
        e.max_hp = mx < kInfiniteHp ? mx : 0;   // 999 is the hold value, never a maximum
        e.level = lv;
        e.exp = ex;
        e.infinite_hp = inf != 0;
        e.quick_level = qk != 0;
        out->push_back(e);
    }
    return have_pid;
}

const Entry* find_entry(const std::vector<Entry>& entries, uint64_t record) {
    for (const Entry& e : entries)
        if (e.record == record) return &e;
    return nullptr;
}

bool same_entry_fields(const Entry& a, const Entry& b) {
    return a.record == b.record && a.hp == b.hp && a.max_hp == b.max_hp && a.level == b.level && a.exp == b.exp &&
           a.infinite_hp == b.infinite_hp && a.quick_level == b.quick_level && a.pid == b.pid;
}

void merge_entry_fields(Entry& out, const Entry& base, const Entry& local) {
    if (local.hp != base.hp) out.hp = local.hp;
    if (local.max_hp != base.max_hp) out.max_hp = local.max_hp;
    if (local.level != base.level) out.level = local.level;
    if (local.exp != base.exp) out.exp = local.exp;
    if (local.pid != base.pid) out.pid = local.pid;
    if (local.infinite_hp != base.infinite_hp) out.infinite_hp = local.infinite_hp;
    if (local.quick_level != base.quick_level) out.quick_level = local.quick_level;
}

/// Three-way merge of the shared row list: local changes from `baseline` are applied to the newest file, rows only the
/// other side knows are kept, and saved switches by person id are reconciled from `unit-config.txt` so a concurrent
/// toggle cannot be reverted.
std::vector<Entry> merge_entries(const std::vector<Entry>& baseline, const std::vector<Entry>& local,
                                 const std::vector<Entry>& latest, const std::unordered_map<uint32_t, uint8_t>& config) {
    std::vector<Entry> out = latest;
    for (const Entry& l : local) {
        Entry* slot = nullptr;
        for (Entry& o : out) {
            if (o.record == l.record) {
                slot = &o;
                break;
            }
        }
        const Entry* b = find_entry(baseline, l.record);
        if (slot) {
            if (!b)
                *slot = l;
            else
                merge_entry_fields(*slot, *b, l);
        } else if (!b || !same_entry_fields(*b, l)) {
            out.push_back(l);
        }
    }
    std::vector<uint64_t> omitted;
    for (const Entry& b : baseline) {
        bool in_local = false;
        for (const Entry& l : local)
            if (l.record == b.record) {
                in_local = true;
                break;
            }
        if (in_local) continue;
        for (Entry& o : out)
            if (o.record == b.record) {
                if (b.infinite_hp) o.infinite_hp = false;
                if (b.quick_level) o.quick_level = false;
                omitted.push_back(b.record);
                break;
            }
    }
    for (Entry& o : out) {
        if (!o.pid) continue;
        const auto it = config.find(o.pid);
        const uint8_t flags = it == config.end() ? 0 : it->second;
        o.infinite_hp = (flags & 1) != 0;
        o.quick_level = (flags & 2) != 0;
    }
    // A row this side omitted because both switches are off is dropped, unless the other side or saved config kept it on.
    if (!omitted.empty()) {
        out.erase(std::remove_if(out.begin(), out.end(),
                                 [&](const Entry& e) {
                                     return !e.infinite_hp && !e.quick_level &&
                                            std::find(omitted.begin(), omitted.end(), e.record) != omitted.end();
                                 }),
                  out.end());
    }
    return out;
}

/// Adds 99 EXP, up to the end of the current level. The level is never written: the game moves it. The cap keeps the level/EXP
/// relation that every other check relies on, so a full bar stays a valid record instead of an invented level.
bool add_exp_record(uint64_t record) {
    Row cur;
    if (!read_block(record, &cur)) return false;
    if (cur.side != kSideUnknown && cur.side != kSidePlayer) return false;
    const uint32_t base = (cur.level - 1u) * 100u;
    uint32_t exp = 0;
    if (!peek(record + kExp, &exp, 4)) return false;
    const uint32_t next = exp + 99u > base + 99u ? base + 99u : exp + 99u;
    if (next == exp) return false;
    return poke(record + kExp, &next, 4);
}

}  // namespace

void release_hold_locked(uint64_t record, uint32_t pid);   // defined with set_switch; shared_pull needs it for a switch turned off there

void shared_pull() {
    const fs::path path = shared_path();
    if (path.empty()) return;
    // Four reads a second, not one per frame: the page calls this every frame, and the file is the only place a switch set in
    // the launcher is visible. Skipping the read when the text matched what this engine last wrote hid a switch-off an engine
    // path had written itself, so the HP hold was never released; the throttle keeps the cost bounded instead.
    static int64_t last_read = 0;
    const int64_t now = steady_ms();
    if (now - last_read < 250) return;
    last_read = now;
    poll_suspend();
    std::string text;
    if (cheat_files::read(path, &text) != cheat_files::ReadStatus::Ok) return;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().shared_text = text;
    }
    std::vector<Entry> ents;
    if (!decode_shared(text, platform::process_id(), &ents)) return;

    std::lock_guard<std::mutex> lk(st().mu);
    const auto find = [&](uint64_t a) -> const Entry* {
        for (const Entry& e : ents)
            if (e.record == a) return &e;
        return nullptr;
    };
    // The file gives live HP, level and EXP for its own addresses. An entry that names a person id must match the live
    // identity: a stale address that now holds another character is ignored rather than trusted for its switches.
    const LiveRoster roster = read_live_roster();
    std::vector<std::pair<uint64_t, uint32_t>> held_records;
    for (size_t i = 0; i < st().n; ++i) {
        if (st().rows[i].infinite_hp) held_records.push_back({st().rows[i].record, st().rows[i].pid});
        const Entry* e = find(st().rows[i].record);
        if (e && e->pid && st().rows[i].pid && e->pid != st().rows[i].pid) e = nullptr;
        st().rows[i].infinite_hp = e && e->infinite_hp;
        st().rows[i].quick_level = e && e->quick_level;
        if (e && e->pid && !st().rows[i].pid) st().rows[i].pid = e->pid;
    }
    st().nx = 0;
    for (const Entry& e : ents) {
        bool local = false;
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].record == e.record) local = true;
        if (local) continue;
        // A stale copy row in units.txt must not join a person the live group list already holds, nor become a launcher-only row.
        if (e.pid && has_live_row_for_pid(st().rows, st().n, e.pid, roster) && !record_in_live_group(e.record, roster)) continue;
        Row r;
        if (read_block(e.record, &r)) {
            if (e.pid && r.pid && e.pid != r.pid) continue;   // stale address, another character now
            // A record this engine had not seen: its HP now is the highest HP seen, or infinite HP would have nothing to hold. A held
            // 999 is not a maximum.
            r.max_hp = r.hp < kInfiniteHp ? r.hp : 0;
            r.infinite_hp = e.infinite_hp;
            r.quick_level = e.quick_level;
            r.source = 2;
            if (st().n < kMax) {
                st().rows[st().n] = r;
                apply_names_locked(st().rows + st().n, 1);
                ++st().n;
            }
            continue;
        }
        if (st().nx < kMax) {
            SharedRow s;
            s.record = e.record;
            s.hp = e.hp;
            s.max_hp = e.max_hp;
            s.level = e.level;
            s.exp = e.exp;
            s.infinite_hp = e.infinite_hp;
            s.quick_level = e.quick_level;
            s.pid = e.pid;
            st().extra[st().nx++] = s;
        }
    }
    st().n = drop_stale_copies(st().rows, st().n, true);
    if (st().n) apply_names_locked(st().rows, st().n);
    // A launcher-only row that shares a person id with a live engine row is the same stale duplicate.
    size_t wx = 0;
    for (size_t i = 0; i < st().nx; ++i) {
        const SharedRow& s = st().extra[i];
        if (s.pid && has_live_row_for_pid(st().rows, st().n, s.pid, roster)) continue;
        st().extra[wx++] = s;
    }
    st().nx = wx;
    // Saved switches by person id are the persistent truth for named rows; the units file is only this run's view.
    apply_config_locked(st().rows, st().n);
    apply_config_locked(st().extra, st().nx);
    // The switch can be turned off from the launcher or the saved configuration; give the HP back here, not on a button press.
    std::vector<std::pair<uint64_t, uint32_t>> to_release;
    for (const auto& h : held_records) {
        for (size_t i = 0; i < st().n; ++i) {
            const Row& row = st().rows[i];
            if (row.infinite_hp) continue;
            if (row.record != h.first && !(h.second && row.pid == h.second)) continue;
            const std::pair<uint64_t, uint32_t> target{row.record, row.pid};
            if (std::find(to_release.begin(), to_release.end(), target) == to_release.end()) to_release.push_back(target);
            break;
        }
    }
    for (const auto& target : to_release) release_hold_locked(target.first, target.second);
}

bool shared_push() {
    const fs::path path = shared_path();
    if (path.empty()) return false;
    const uint32_t self = platform::process_id();
    std::string local_text;
    std::vector<Entry> baseline;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        local_text = encode_shared(self, st().rows, st().n, st().extra, st().nx);
        if (local_text == st().shared_text) return true;
        std::vector<Entry> old;
        if (decode_shared(st().shared_text, self, &old)) baseline = std::move(old);
    }
    std::vector<Entry> local;
    if (!decode_shared(local_text, self, &local)) return false;
    std::string out_text;
    const bool saved = cheat_files::update(
        path,
        [&](const std::string& latest_text, std::string* next) {
            std::vector<Entry> latest;
            if (!latest_text.empty() && !decode_shared(latest_text, self, &latest)) latest.clear();
            std::unordered_map<uint32_t, uint8_t> config;
            if (!read_unit_config(config_path(), &config)) {
                NXLOG_W(kTag, "could not read the saved unit switches while saving the shared state");
                return cheat_files::UpdateAction::Error;
            }
            const std::vector<Entry> merged = drop_stale_entries(merge_entries(baseline, local, latest, config));
            out_text = encode_entries(self, merged);
            *next = out_text;
            return cheat_files::UpdateAction::Write;
        },
        nullptr);
    if (!saved) {
        NXLOG_W(kTag, "could not replace the shared unit switches at %s", path.string().c_str());
        return false;
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().shared_text = out_text;
    }
    return true;
}

/// Gives every record of this character its real maximum HP back after the hold is turned off: the save's maximum when the save
/// knows it, otherwise the best maximum seen while the hold was not writing. 999 is never restored: it is the held value, not a
/// maximum. Called with the lock held.
void release_hold_locked(uint64_t record, uint32_t pid) {
    uint32_t mx = 0;
    for (size_t i = 0; i < st().n; ++i) {
        const Row& r = st().rows[i];
        if (r.record != record && !(pid && r.pid == pid)) continue;
        if (r.save_max_hp > mx) mx = r.save_max_hp;
        else if (r.max_hp > mx && r.max_hp < kInfiniteHp) mx = r.max_hp;
    }
    if (!mx || mx >= kInfiniteHp) return;
    size_t n = 0;
    for (size_t i = 0; i < st().n; ++i) {
        Row& r = st().rows[i];
        if (r.record != record && !(pid && r.pid == pid)) continue;
        if (poke(r.record + kHp, &mx, 4)) {
            r.hp = mx;
            ++n;
        }
    }
    if (n)
        NXLOG_I(kTag, "infinite HP off: 0x%llx restored to %u HP on %zu record(s)", static_cast<unsigned long long>(record), mx, n);
}

/// The launcher's request file: writing it asks this engine for a walk of the heap, so its Find units never needs a
/// cross-process walk of its own (that walk is what stalled the game's audio, issue #76). Removed when read.
fs::path scan_request_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "units-scan.txt";
}

bool poll_scan_request() {
    const fs::path p = scan_request_path();
    if (p.empty()) return false;
    // A walk already in progress may be reading the map the request is about to replace. Leave the file for the next poll so the
    // request starts a fresh walk after it finishes instead of being consumed with no effect.
    if (scanning()) return false;
    if (!cheat_files::remove(p)) return false;
    NXLOG_I(kTag, "scan request: the launcher asked for a walk of the heap");
    g_unnamed_tries.store(0, std::memory_order_relaxed);
    rescan();
    return true;
}

bool set_switch(uint64_t record, Switch which, bool on) {
    bool persisted_named = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        bool found = false;
        uint32_t pid = 0;
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].record == record && st().rows[i].pid) pid = st().rows[i].pid;
        if (!pid) {
            for (size_t i = 0; i < st().nx; ++i)
                if (st().extra[i].record == record && st().extra[i].pid) pid = st().extra[i].pid;
        }
        // Every kept copy of the same person carries the same switch, and the switch is saved by person id, not address.
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != record && !(pid && st().rows[i].pid == pid)) continue;
            (which == Switch::InfiniteHp ? st().rows[i].infinite_hp : st().rows[i].quick_level) = on;
            found = true;
        }
        for (size_t i = 0; i < st().nx; ++i) {
            if (st().extra[i].record != record && !(pid && st().extra[i].pid == pid)) continue;
            (which == Switch::InfiniteHp ? st().extra[i].infinite_hp : st().extra[i].quick_level) = on;
            found = true;
        }
        if (!found) return false;
        if (pid) {
            config_set_switch_locked(pid, which, on);
            persisted_named = true;
        }
        // Turning the hold off gives the character its real maximum back; leaving 999 in place would keep the extra HP for the
        // rest of the battle while the switch says off. The save's maximum is the authority when it is known.
        if (which == Switch::InfiniteHp && !on) release_hold_locked(record, pid);
    }
    shared_push();
    NXLOG_I(kTag, "record 0x%llx: %s %s%s", static_cast<unsigned long long>(record),
            which == Switch::InfiniteHp ? "infinite HP" : "quick EXP", on ? "on" : "off", persisted_named ? " (saved by person id)" : "");
    return true;
}

bool shared_switch(uint64_t record, Switch which) {
    std::lock_guard<std::mutex> lk(st().mu);
    for (size_t i = 0; i < st().n; ++i)
        if (st().rows[i].record == record) return which == Switch::InfiniteHp ? st().rows[i].infinite_hp : st().rows[i].quick_level;
    for (size_t i = 0; i < st().nx; ++i)
        if (st().extra[i].record == record) return which == Switch::InfiniteHp ? st().extra[i].infinite_hp : st().extra[i].quick_level;
    return false;
}

size_t shared_extra(SharedRow* out, size_t cap) {
    if (!out || !cap) return 0;
    std::lock_guard<std::mutex> lk(st().mu);
    // The F1 Cheats tab asks every frame while it is open. With no launcher rows
    // there is nothing to filter, so skip the live roster walk (#76).
    if (st().nx == 0) return 0;
    const LiveRoster roster = read_live_roster();
    size_t n = 0;
    for (size_t i = 0; i < st().nx && n < cap; ++i) {
        const SharedRow& s = st().extra[i];
        if (s.pid && has_live_row_for_pid(st().rows, st().n, s.pid, roster)) continue;
        out[n++] = s;
    }
    return n;
}

void tick_switches() {
    static int64_t last_refresh = 0;
    const int64_t refreshed_at = steady_ms();
    if (refreshed_at - last_refresh >= 1000) {
        last_refresh = refreshed_at;   // the file the launcher reads carries live values, page open or closed
        refresh_rows();
    }
    Row rows[kMax];
    size_t n = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        n = st().n;
        std::memcpy(rows, st().rows, n * sizeof *rows);
    }
    static int64_t last_quick = 0;
    const int64_t now = steady_ms();
    bool quick_any = false;
    const auto exp_allowed = [](const Row& r) { return r.side == kSideUnknown || r.side == kSidePlayer; };
    for (size_t i = 0; i < n; ++i)
        if (rows[i].quick_level && exp_allowed(rows[i])) quick_any = true;
    const bool quick_due = quick_any && now - last_quick >= 250;
    size_t held = 0, gained = 0;
    for (size_t i = 0; i < n; ++i) {
        if (rows[i].infinite_hp && first_protected(rows, n, i)) held += hold_character(rows, n, rows[i]);
        if (quick_due && rows[i].quick_level && exp_allowed(rows[i]) && add_exp_record(rows[i].record)) ++gained;
    }
    if (quick_due) last_quick = now;
    // The launcher's Cheats page lists units from this file. Pushing it while the rows are known means its Find units can
    // read the party list instead of walking the whole heap, which is what stalled the game's audio (issue #76).
    static int64_t last_push = 0;
    if (n && now - last_push >= 1000) {
        last_push = now;
        shared_push();
    }
    static int64_t last_poll = 0;
    if (now - last_poll >= 500) {
        last_poll = now;
        poll_scan_request();
    }
    // A row that stopped validating asks for a fresh walk even when the launcher page and the F1 page are closed. Without this
    // an active switch stayed on the old address after a map change until somebody opened a menu. Empty tables with saved
    // switches also get a walk, at most every 20 seconds, so loading a save restores named cheats without any page open.
    const bool dropped = g_dropped.exchange(0, std::memory_order_relaxed) != 0;
    static int64_t last_empty_scan = 0;
    bool have_saved = false;
    if (n == 0) {
        std::lock_guard<std::mutex> lk(st().mu);
        have_saved = has_persisted_locked();
    }
    if (!scanning() && (dropped || (n == 0 && have_saved && now - last_empty_scan >= 20000))) {
        if (!dropped) last_empty_scan = now;
        NXLOG_I(kTag, "heap scan: %s", dropped ? "a kept unit record stopped validating; looking again"
                                                    : "no rows yet but saved unit switches exist; looking for their units");
        rescan();
    }
    // A real map change asks for a fresh walk even with the page closed: the launcher lists units from the shared file, so the
    // file has to name the party on this map before anyone opens the page. `rescan` returns at once while a walk is running, and
    // the only thing that raises this signal is a real change (see `keep`), never a level-up copy.
    if (g_map_changed.exchange(0, std::memory_order_relaxed)) {
        g_unnamed_tries.store(0, std::memory_order_relaxed);
        rescan();
    }
    // The table names nobody yet: this is the roster the title screen held, and the map's party was built after that walk.
    if (!g_named.load(std::memory_order_relaxed)) retry_unnamed();
    static size_t said = 0;
    if ((held || gained) && held + gained != said) {
        said = held + gained;
        NXLOG_I(kTag, "shared switches: %zu record(s) held at full HP, %zu given EXP this tick", held, gained);
    }
}

size_t list_live(Row* out, size_t cap) {
    if (!out || !cap) return 0;
    Row snap[kMax];
    size_t n = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        n = st().n;
        std::memcpy(snap, st().rows, n * sizeof *snap);
    }
    Row live[kMax];
    size_t kept = 0;
    for (size_t i = 0; i < n && kept < cap; ++i) {
        Row r;
        // The record behind the row is checked again here: a map change or a freed unit must not keep a stale row on screen.
        // A row that no longer checks is dropped, and one that does shows the HP and level the game plays from right now.
        if (!read_block(snap[i].record, &r)) {
            g_dropped.store(1, std::memory_order_relaxed);
            continue;
        }
        // A record's address can be reused by another character. A maximum seen under another person id is not this one's, so only
        // a row with the same identity (or one where both identities are unknown) carries its maximum forward.
        const bool same_person = r.pid == snap[i].pid || !r.pid || !snap[i].pid;
        // A held 999 is not a maximum: the remembered maximum must stay the unit's real HP, or turning the switch off would put 999 back.
        const uint32_t seen = r.hp < kInfiniteHp ? r.hp : 0;
        r.max_hp = same_person && snap[i].max_hp > seen ? snap[i].max_hp : seen;
        r.infinite_hp = snap[i].infinite_hp;
        r.quick_level = snap[i].quick_level;
        r.source = snap[i].source ? snap[i].source : 2;
        // The group and the save's maximum come from the kept row: read_block knows neither, and this refresh used to wipe the group
        // on every frame, which left the scan's party choice at 0 while the page was open.
        r.group = snap[i].group;
        r.group_index = snap[i].group_index;
        if (r.group) r.side = side_for_group(r.group_index, r.team_marker);
        // A record whose address now holds another person takes that person's own list group and side, not the former owner's.
        // This runs before the once-a-second refresh, which would then see the new person id already stored and keep a stale side.
        if (!same_person) resolve_live_group(r.record, r.team_marker, &r);
        r.save_max_hp = snap[i].save_max_hp;
        if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > r.max_hp) r.max_hp = r.formula_max_hp;
        live[kept++] = r;
    }
    kept = drop_stale_copies(live, kept, false);
    {
        std::lock_guard<std::mutex> lk(st().mu);
        // The name comes from the identity just read, never from the row's previous owner; the table's max HP raises the seen one.
        apply_names_locked(live, kept);
        // Three enemies can share one localized name. Give distinct people a stable ordinal within the displayed list so
        // the F1 rows can be told apart without reading addresses.
        char base_names[kMax][kName] = {};
        for (size_t i = 0; i < kept; ++i) std::snprintf(base_names[i], kName, "%s", live[i].name);
        for (size_t i = 0; i < kept; ++i) {
            if (!live[i].pid) continue;
            bool shared = false;
            for (size_t j = 0; j < kept; ++j)
                if (std::strcmp(base_names[j], base_names[i]) == 0 && live[j].pid && live[j].pid != live[i].pid) shared = true;
            if (!shared) continue;
            std::vector<uint32_t> pids;
            for (size_t j = 0; j < kept; ++j) {
                if (std::strcmp(base_names[j], base_names[i]) != 0 || !live[j].pid) continue;
                if (std::find(pids.begin(), pids.end(), live[j].pid) == pids.end()) pids.push_back(live[j].pid);
            }
            const size_t pos = static_cast<size_t>(std::find(pids.begin(), pids.end(), live[i].pid) - pids.begin()) + 1;
            std::snprintf(live[i].name, sizeof live[i].name, "%s %zu", base_names[i], pos);
        }
        // Duplicates are the same person id, not the same HP or a nearby address.
        for (size_t i = 0; i < kept; ++i) live[i].copies = 0, live[i].copy_no = 0;
        for (size_t i = 0; i < kept; ++i) {
            if (!live[i].pid) continue;
            uint16_t count = 0, index = 0;
            for (size_t j = 0; j < kept; ++j) {
                if (live[j].pid != live[i].pid) continue;
                if (j <= i) ++index;
                ++count;
            }
            live[i].copies = count;
            live[i].copy_no = index;
        }
        std::memcpy(st().rows, live, kept * sizeof *live);
        st().n = kept;
    }
    std::memcpy(out, live, kept * sizeof *out);
    return kept;
}

size_t count() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().n;
}

namespace {

/// 0 = a scan may start, 1 = running, 2 = finished.
std::atomic<int> g_scan{0};
/// A rescan asked for while a walk was running: another walk starts as soon as the current one finishes.
std::atomic<int> g_rescan_pending{0};
/// Milliseconds (steady clock) when the last scan ended, for the once-per-15-seconds retry while nothing is known.
std::atomic<int64_t> g_done_ms{0};

int64_t now_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

/// Keeps a record found by the scan. The same block is stored once; a higher HP raises the max seen.
void insert(const Row& r) {
    std::lock_guard<std::mutex> lk(st().mu);
    if (st().n == kMax) return;
    for (size_t i = 0; i < st().n; ++i) {
        if (st().rows[i].record != r.record) continue;
        if (st().rows[i].pid != r.pid && r.pid != 0) {   // a reused address is a new character
            st().rows[i].max_hp = r.hp < kInfiniteHp ? r.hp : 0;
            st().rows[i].infinite_hp = false;
            st().rows[i].quick_level = false;
        }
        st().rows[i].hp = r.hp;
        // 999 is the held value of the infinite HP switch, not the unit's maximum: the same rule refresh_rows keeps.
        if (r.hp < kInfiniteHp && r.hp > st().rows[i].max_hp) st().rows[i].max_hp = r.hp;
        st().rows[i].pid = r.pid;
        st().rows[i].person = r.person;
        if (r.group) st().rows[i].group = r.group;   // a hook row kept before the list was readable gets its group here
        // Keep the caller's source (3 for the unit list walk, 1 for the hook); 2 only when none was given.
        if (!st().rows[i].source) st().rows[i].source = r.source ? r.source : 2;
        if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > st().rows[i].max_hp)
            st().rows[i].max_hp = r.formula_max_hp;
        apply_names_locked(st().rows + i, 1);
        return;
    }
    st().rows[st().n] = r;
    st().rows[st().n].max_hp = r.hp < kInfiniteHp ? r.hp : 0;
    if (r.formula_max_hp < kInfiniteHp && r.formula_max_hp > st().rows[st().n].max_hp)
        st().rows[st().n].max_hp = r.formula_max_hp;
    st().rows[st().n].source = r.source ? r.source : 2;   // 3 from walk_groups, 2 from the heap scan
    apply_names_locked(st().rows + st().n, 1);
    ++st().n;
}

/// Direct discovery from the game's own unit manager: `[main + 0x220a350]` -> manager, `[manager + 0x38]` -> pool, and
/// `pool + 0x87be0` is the 10-entry list table (0 player, 1-2 enemy, 3 green ally, 4 other NPC, 9 free placeholders).
/// Walking nine short lists reads about 15 KB for a full battle and completes in milliseconds, so it replaces the heap walk
/// that stalled audio and frames (issue #76). Every candidate still passes read_block and is checked against its list header.
bool walk_groups() {
    constexpr uint64_t kManagerGlobal = 0x7100000000ull + 0x220a350ull;
    constexpr uint64_t kSlotStride = 0x8b0ull;
    constexpr uint64_t kSlotCount = 250ull;
    uint64_t manager = 0, pool = 0;
    if (!raw_read(kManagerGlobal, &manager, 8) || manager < 0x7800000000ull || manager >= 0x7c00000000ull) return false;
    if (!raw_read(manager + 0x38, &pool, 8) || pool < 0x7800000000ull || pool >= 0x7c00000000ull) return false;
    const uint64_t table = pool + 0x87be0ull;
    if (table + 10 * 0x18 >= 0x7c00000000ull) return false;
    g_group_table.store(table, std::memory_order_relaxed);
    std::vector<Row> prev;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        prev.assign(st().rows, st().rows + st().n);
        st().n = 0;
    }
    const uint64_t lo = pool, hi = pool + kSlotCount * kSlotStride;
    size_t found = 0;
    for (uint64_t gi = 0; gi < 9; ++gi) {
        const uint64_t e = table + gi * 0x18;
        uint64_t head = 0, tail = 0, idx = 0;
        if (!raw_read(e, &head, 8) || !raw_read(e + 8, &tail, 8) || !raw_read(e + 16, &idx, 8)) continue;
        if (!head || !tail || idx != gi) continue;
        uint64_t o = head;
        for (size_t step = 0; step < 64 && o; ++step) {
            if (o < lo || o >= hi || (o - lo) % kSlotStride != 0) break;
            Row r;
            if (!read_block(o + kRecordInObject, &r)) break;
            uint64_t grp = 0;
            if (!raw_read(o + kGroup, &grp, 8) || grp != e) break;
            r.group = e;
            r.group_index = static_cast<uint32_t>(gi);
            r.side = side_for_group(gi, r.team_marker);
            r.source = 3;   // the walk of the unit manager's lists, not the hook and not the heap scan
            insert(r);
            ++found;
            uint64_t next = 0;
            if (!raw_read(o + kNext, &next, 8) || next == head) break;
            o = next;
        }
    }
    if (!found) return false;
    size_t named = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            Row& cur = st().rows[i];
            for (const Row& p : prev) {
                if (p.record != cur.record || (p.pid != cur.pid && p.pid && cur.pid)) continue;
                if (p.max_hp < kInfiniteHp && p.max_hp > cur.max_hp) cur.max_hp = p.max_hp;
                cur.infinite_hp = p.infinite_hp;
                cur.quick_level = p.quick_level;
            }
            if (cur.side != kSidePlayer && cur.side != kSideUnknown) cur.quick_level = false;
            apply_names_locked(st().rows + i, 1);
            if (cur.save_max_hp) ++named;
        }
        g_named.store(named ? 1 : 0, std::memory_order_relaxed);
        NXLOG_I(kTag, "unit list walk: %zu unit(s) from %llu lists (%zu with save names)", found,
                static_cast<unsigned long long>(9), named);
    }
    return true;
}

/// One walk of the heap's primary view. Only pages the heap page table says are committed read-write are read, and every
/// record is checked with the same padding, HP, level and EXP rules the hook path uses.
void scan_run() {
    // A real game heap is gigabytes; the direct group walk answers from the unit manager in milliseconds. The old heap walk
    // remains only for the small synthetic heaps of the unit tests.
    if (mem::heap_reserved() > 256ull * 1024ull * 1024ull) {
        if (!walk_groups()) NXLOG_I(kTag, "unit list walk: no deployed units (no active battle or the unit manager is not loaded)");
        return;
    }
    // Each scan rebuilds the table: the blocks of a title screen or an earlier map are not units of the map now loaded. The
    // highest HP seen for a record is carried over, though: a scan taken while a unit is damaged must not lower its max seen,
    // or Restore HP would have only the damaged HP to write back.
    std::vector<Row> prev;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        prev.assign(st().rows, st().rows + st().n);
        st().n = 0;
    }
    const uint64_t lo = mem::kHeapBase;
    const uint64_t hi = lo + mem::heap_reserved();
    uint64_t pages = 0;
    size_t shaped = 0;   // candidates that passed the cheap HP/level/EXP gate and reached the full record check
    const size_t before = prev.size();
    for (uint64_t page = lo; page < hi; page += 0x1000) {
        if (mem::heap_rw_pages(page, 0x1000) != 1) continue;
        ++pages;
        // The heap is gigabytes and the game must keep running and playing audio during the walk
        // (issue #76). Offer the CPU every 64 committed pages so the game's threads never wait
        // behind a long scan quantum, even where the lowest priority still shares the CPU.
        if ((pages & 63u) == 0) platform::yield_cpu();
        uint8_t pagebuf[0x1000];
        nxrt::guest::read(page, pagebuf, sizeof pagebuf);
        const uint8_t* p = pagebuf;
        for (size_t i = 0; i + kSpan <= 0x1000; i += 4) {
            const uint8_t* b = p + i;
            if (b[4] || b[5] || b[8] || b[9] || b[10] || b[11]) continue;
            uint32_t hp = 0, exp = 0;
            // One byte, as in `read_block`: a two-byte read here skipped every record whose +7 byte the game had set.
            const uint16_t level = b[kLevel];
            std::memcpy(&hp, b + kHp, 4);
            std::memcpy(&exp, b + kExp, 4);
            if (hp > 999 || level < 1 || level > 99) continue;
            const uint32_t base = (level - 1u) * 100u;
            if (exp < base || exp > base + 99u) continue;
            ++shaped;
            Row r;
            if (read_block(page + i, &r)) {
                unit_group(page + i - kRecordInObject, &r.group);
                insert(r);
            }
        }
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i)
            for (const Row& p : prev)
                if (p.record == st().rows[i].record && (p.pid == st().rows[i].pid || !p.pid || !st().rows[i].pid) &&
                    p.max_hp > st().rows[i].max_hp)
                    st().rows[i].max_hp = p.max_hp;
    }
    // The player's party is the list with the most save-known people; then the longest list. Enemies and story units form other lists,
    // and a save copy belongs to none, so this keeps the table on the units the player has on this map.
    uint64_t chosen = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        size_t best_known = 0, best_n = 0;
        for (size_t i = 0; i < st().n; ++i) {
            const uint64_t g = st().rows[i].group;
            if (!g) continue;
            size_t known = 0, cnt = 0;
            for (size_t j = 0; j < st().n; ++j)
                if (st().rows[j].group == g) {
                    ++cnt;
                    if (st().rows[j].save_max_hp) ++known;
                }
            if (known > best_known || (known == best_known && cnt > best_n)) {
                best_known = known;
                best_n = cnt;
                chosen = g;
            }
        }
        // All sides stay listed now. The chosen group is only recorded as the player's list for the hook's map-change signal.
        if (chosen) g_player_group.store(chosen, std::memory_order_relaxed);
    }
    const size_t now = count();
    {
        std::lock_guard<std::mutex> lk(st().mu);
        int named = 0;
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].save_max_hp) ++named;
        g_named.store(named ? 1 : 0, std::memory_order_relaxed);
        NXLOG_I(kTag, "heap scan: %d of %zu record(s) are people the save names", named, st().n);
    }
    NXLOG_I(kTag, "heap scan: %llu committed page(s), %zu shaped, %zu party record(s) now (was %zu), group 0x%llx",
            static_cast<unsigned long long>(pages), shaped, now, before, static_cast<unsigned long long>(chosen));
    Row rows[kMax];
    const size_t n = list(rows, kMax);
    for (size_t i = 0; i < n && i < 40; ++i)
        NXLOG_I(kTag, "scan record 0x%llx: level %u HP %u", static_cast<unsigned long long>(rows[i].record), rows[i].level, rows[i].hp);
    // A scan that found rows writes them for the launcher at once, so its Find units needs no walk of its own.
    shared_push();
}

}  // namespace

bool scan_heap_async() {
    const int state = g_scan.load(std::memory_order_acquire);
    if (state == 1) return true;
    if (state == 2) {
        // A finished scan that kept nothing may run again while it still knows of no record; a scan that found records is not
        // repeated until the player asks for it.
        if (count() != 0) return false;
        if (now_ms() - g_done_ms.load(std::memory_order_relaxed) < 5000) return false;
    }
    int expected = state;
    if (!g_scan.compare_exchange_strong(expected, 1, std::memory_order_acq_rel)) return expected == 1;
    NXLOG_I(kTag, "heap scan: looking for unit records (one walk of the committed heap)");
    std::thread([] {
        // The walk reads the whole committed heap; run it at the lowest priority so it cannot
        // starve the game's guest threads or the audio thread (issue #76).
        platform::thread_set_priority(platform::thread_self(), platform::ThreadPriority::Lowest);
        scan_run();
        g_done_ms.store(now_ms(), std::memory_order_relaxed);
        g_scan.store(2, std::memory_order_release);
        if (g_rescan_pending.exchange(0, std::memory_order_acq_rel)) rescan();
    }).detach();
    return true;
}

bool scanning() { return g_scan.load(std::memory_order_relaxed) == 1; }

/// One more walk while the table names nobody: the party of a map is built after the walk the title screen caused, and only a walk
/// sees it. The lull is the same 20 s every other walk keeps, the game must still be offering units, and the launcher must have
/// written its name table, or nothing could be named at all. Six tries cover the title screen, the intro scene and the map load; a
/// scene that never names its units does not keep walking the heap.
void retry_unnamed() {
    const int64_t now = now_ms();
    if (g_named.load(std::memory_order_relaxed)) {
        g_unnamed_tries.store(0, std::memory_order_relaxed);
        return;
    }
    if (scanning() || count() == 0) return;   // `tick` owns the empty table
    if (now - g_done_ms.load(std::memory_order_relaxed) < 20000) return;
    // No gate on the unit hook: on the map this game copies no unit through it, so a table kept on the title screen never
    // refreshed while a page was closed. The launcher's name table is the gate that matters, checked below.
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (st().meta.empty()) return;   // the launcher's name table is missing: no walk can name a row
    }
    const int tries = g_unnamed_tries.load(std::memory_order_relaxed);
    if (tries >= 6) return;
    g_unnamed_tries.store(tries + 1, std::memory_order_relaxed);
    NXLOG_I(kTag, "heap scan: no save-known unit yet (try %d of 6); the party of this map is built after the title screen", tries + 1);
    rescan();
}

bool rescan() {
    if (scanning()) {
        g_rescan_pending.store(1, std::memory_order_release);
        return true;
    }
    // Clear the finished state only when no walk is running, so two callers cannot race one walk into existence. `scan_run`
    // snapshots and clears the rows itself; clearing them here emptied the table before a new scan could read it, which lost
    // the highest HP seen for every unit on the map.
    int expected = g_scan.load(std::memory_order_acquire);
    for (;;) {
        if (expected == 1) {
            g_rescan_pending.store(1, std::memory_order_release);
            return true;
        }
        if (g_scan.compare_exchange_weak(expected, 0, std::memory_order_acq_rel, std::memory_order_acquire)) break;
    }
    return scan_heap_async();
}

void tick() {
    if (count() != 0) return;   // rows are known: never throw them away and re-walk the heap on a timer
    if (scanning()) return;
    if (now_ms() - g_done_ms.load(std::memory_order_relaxed) < 15000) return;
    rescan();
}

bool rescan_if_stale() {
    // The page calls this on every frame it draws. A long gap since the last call means the page was closed and has opened again:
    // that is the one time to walk the heap. The gap is seconds, not frames, because the game can hitch (and a walk can stall the
    // page) without the page ever closing; a short gap must not start another multi-second walk.
    static int64_t last_call = 0;
    const int64_t now = now_ms();
    const bool opened = last_call == 0 || now - last_call > 5000;
    last_call = now;
    if (scanning()) return false;
    // One walk at most every 20 s, whether it was asked for by an open or by a map change: a record that keeps dropping out must
    // not turn into a scan every frame.
    const bool quiet = now - g_done_ms.load(std::memory_order_relaxed) >= 250;
    // A map change reaches the page two ways: the game's unit hook saw a new party list or a new list head/tail (g_map_changed),
    // or a kept record stopped validating and was dropped (g_dropped). Either one asks for a fresh walk.
    const bool dropped = g_dropped.exchange(0, std::memory_order_relaxed) != 0;
    if (g_map_changed.exchange(0, std::memory_order_relaxed) | dropped) {
        if (!quiet) {   // too soon after the last walk: keep the signal for the next call
            if (dropped) g_dropped.store(1, std::memory_order_relaxed);
            return false;
        }
        return rescan();
    }
    if (!opened || !quiet) return false;
    return rescan();
}

uint64_t notes() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().seen;
}

bool suspended() {
    return g_suspended.load(std::memory_order_relaxed) != 0;
}

void set_suspended(bool on) {
    g_suspended.store(on ? 1 : 0, std::memory_order_relaxed);
    const fs::path p = suspend_path();
    if (p.empty()) return;
    std::ostringstream out;
    out << "pid " << platform::process_id() << "\nsuspended " << (on ? 1 : 0) << "\n";
    cheat_files::write(p, out.str());
}

void clear() {
    g_scan.store(0, std::memory_order_release);
    g_rescan_pending.store(0, std::memory_order_release);
    std::lock_guard<std::mutex> lk(st().mu);
    st().n = 0;
    st().logged = 0;
    st().seen = 0;
    st().nsites = 0;
    for (SiteStat& s : st().sites) s = SiteStat{};
    for (std::atomic<uint64_t>& a : st().last) a.store(0, std::memory_order_relaxed);
}

}  // namespace nxrt::units
