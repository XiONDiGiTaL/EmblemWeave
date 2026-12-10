// SPDX-License-Identifier: GPL-3.0-or-later
// The live unit records behind the engine's unit cheats (nxrt/units.h). The game's own record-copy code names its units; this file checks
// the stat block behind each pointer and keeps it, so no heap scan and no guessed address is involved.
//
// A block is kept only when its own fields agree: level 1-99 at +0x06, current HP 1-999 at +0x00, and the u32 EXP total at +0x0C equal to
// (level - 1) * 100 + 0..99. That EXP relation is what tells a real block from a heap object that happens to hold small numbers: on the
// battle map it matched exactly two addresses in the whole heap, and both were the same unit's block.
#include "nxrt/units.h"

#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/config.h"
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
};

State& st() {
    static State s;
    return s;
}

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
    std::memcpy(out, reinterpret_cast<const void*>(addr), n);
    return true;
}

/// The write side of peek: the same page check, then the store.
bool poke(uint64_t addr, const void* in, size_t n) {
    if (!addr || !n || addr + n < addr) return false;
    const int r = mem::heap_rw_pages(addr, n);
    if (r == 0) return false;
    if (r < 0 && !mem::is_mapped(addr, n)) return false;
    std::memcpy(reinterpret_cast<void*>(addr), in, n);
    return true;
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
    // A record with level 1 and no HP was seen in the hundreds of zero-ish runs of the title screen's heap; every record of
    // the battle the launcher proved was level 2 or above with HP to spare.
    if (level < 2 || level > 99) return false;
    if (!hp || hp > 999) return false;
    const uint32_t base = (level - 1u) * 100u;
    if (exp < base || exp > base + 99u) return false;
    out->record = record;
    out->hp = hp;
    out->level = level;
    return true;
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

/// Keeps one checked record, or raises its max HP when the same record offers a higher HP. `offered` and `site` are for the log line.
void keep(uint64_t offered, uint64_t site, const Offer& o, const Row& r) {
    bool dump_it = false;
    bool is_new = false;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        ++st().seen;
        if (o.slot < st().nsites) ++st().sites[o.slot].kept;
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != r.record) continue;
            if (r.hp > st().rows[i].max_hp) st().rows[i].max_hp = r.hp;
            st().rows[i].hp = r.hp;
            st().rows[i].level = r.level;
            return;
        }
        if (st().n == kMax) return;
        st().rows[st().n] = r;
        st().rows[st().n].max_hp = r.hp;
        ++st().n;
        is_new = true;
        if (st().logged < kLogFirst) {
            ++st().logged;
            dump_it = true;
        }
    }
    remember(offered);
    if (dump_it) {
        NXLOG_I(kTag, "record 0x%llx from main + 0x%llx (offered 0x%llx)", static_cast<unsigned long long>(r.record),
                static_cast<unsigned long long>(site), static_cast<unsigned long long>(offered));
        dump(r);
    }
    if (is_new) NXLOG_I(kTag, "%zu unit record(s) found from the game's own unit code", count());
}

}  // namespace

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
        offer_log(o, true);
        return keep(unit, site, o, r);
    }
    offer_log(o, false);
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
    NXLOG_I(kTag, "infinite HP %s", on ? "on: every kept record is held at its max HP" : "off");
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
        uint8_t b[kSpan] = {};
        if (!peek(rows[i].record, b, sizeof b)) continue;
        uint32_t hp = 0;
        std::memcpy(&hp, b + kHp, 4);
        const uint32_t want = rows[i].max_hp > hp ? rows[i].max_hp : hp;   // never lower a unit that is above the max seen
        if (hp == want) {
            ++written;
            continue;
        }
        if (poke(rows[i].record + kHp, &want, 4)) ++written;
    }
    static size_t logged = 0;
    if (written && logged != written) {
        logged = written;
        NXLOG_I(kTag, "infinite HP: %zu record(s) held at full HP", written);
    }
    return written;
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
    uint32_t hp = cur.hp;
    bool write_exp = true;
    switch (what) {
        case UnitAction::RestoreHp:
            hp = row.max_hp > cur.hp ? row.max_hp : cur.hp;
            write_exp = false;
            break;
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
    const uint8_t lv = static_cast<uint8_t>(level);
    const uint32_t exp = (level - 1u) * 100u;
    bool ok = poke(cur.record + kHp, &hp, 4);
    if (ok && write_exp) ok = poke(cur.record + kLevel, &lv, 1) && poke(cur.record + kExp, &exp, 4);
    if (!ok) {
        if (err) *err = "the write was refused: the block is outside the heap's writable pages";
        return false;
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != row.record) continue;
            st().rows[i].hp = hp;
            st().rows[i].level = level;
            if (hp > st().rows[i].max_hp) st().rows[i].max_hp = hp;
            break;
        }
    }
    NXLOG_I(kTag, "record 0x%llx: level %u, HP %u%s", static_cast<unsigned long long>(cur.record), level, hp,
            write_exp ? ", EXP total set" : "");
    return true;
}

// ---- the state the launcher's Cheats page shares -------------------------------------------------------------------

namespace {

namespace fs = std::filesystem;

/// `cheats\units.txt` beside the ini: the launcher builds the same path from the game's run folder.
fs::path shared_path() {
    const std::string ini = config_file_path();
    if (ini.empty()) return {};
    return fs::path(ini).parent_path() / "cheats" / "units.txt";
}

int64_t steady_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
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
};

/// The file's text. A row this engine keeps has no EXP field of its own (the scan reads it from the block), so it is read here.
std::string encode_shared(uint32_t pid, const Row* rows, size_t n, const SharedRow* extra, size_t nx) {
    std::ostringstream o;
    o << "# EmblemWeave unit cheats. The launcher and the engine both read and write this file.\n";
    o << "pid " << pid << "\n";
    char line[160];
    for (size_t i = 0; i < n; ++i) {
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d\n", static_cast<unsigned long long>(rows[i].record), rows[i].hp,
                      rows[i].max_hp, rows[i].level, exp_of(rows[i].record), rows[i].infinite_hp ? 1 : 0,
                      rows[i].quick_level ? 1 : 0);
        o << line;
    }
    for (size_t i = 0; i < nx; ++i) {
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d\n", static_cast<unsigned long long>(extra[i].record), extra[i].hp,
                      extra[i].max_hp, extra[i].level, extra[i].exp, extra[i].infinite_hp ? 1 : 0, extra[i].quick_level ? 1 : 0);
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
        unsigned hp = 0, mx = 0, lv = 0, ex = 0, inf = 0, qk = 0;
        if (!(ls >> hp >> mx >> lv >> ex >> inf >> qk)) continue;
        if (!e.record || (e.record & 3) || lv < 1 || lv > 99 || hp > 999 || mx > 999) continue;
        e.hp = hp;
        e.max_hp = mx;
        e.level = lv;
        e.exp = ex;
        e.infinite_hp = inf != 0;
        e.quick_level = qk != 0;
        out->push_back(e);
    }
    return have_pid;
}

/// Adds a level with the EXP total that goes with it. False at level 99 or when the block cannot be read or written.
bool level_up_record(uint64_t record) {
    Row cur;
    if (!read_block(record, &cur) || cur.level >= 99) return false;
    const uint8_t lv = static_cast<uint8_t>(cur.level + 1);
    const uint32_t exp = static_cast<uint32_t>(lv - 1) * 100u;
    // One byte: the byte at +7 is the game's, and a two-byte write would clear it.
    return poke(record + kLevel, &lv, 1) && poke(record + kExp, &exp, 4);
}

}  // namespace

void shared_pull() {
    const fs::path path = shared_path();
    if (path.empty()) return;
    std::ifstream f(path);
    if (!f) return;
    const std::string text((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    {
        std::lock_guard<std::mutex> lk(st().mu);
        if (text == st().shared_text) return;   // nothing new since this engine read or wrote it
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
    // The file is the truth for its own units; a record the file does not list has both switches off.
    for (size_t i = 0; i < st().n; ++i) {
        const Entry* e = find(st().rows[i].record);
        st().rows[i].infinite_hp = e && e->infinite_hp;
        st().rows[i].quick_level = e && e->quick_level;
    }
    st().nx = 0;
    for (const Entry& e : ents) {
        bool local = false;
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].record == e.record) local = true;
        if (local) continue;
        Row r;
        if (read_block(e.record, &r)) {
            // A record this engine had not seen: its HP now is the highest HP seen, or infinite HP would have nothing to hold.
            r.max_hp = r.hp;
            r.infinite_hp = e.infinite_hp;
            r.quick_level = e.quick_level;
            if (st().n < kMax) st().rows[st().n++] = r;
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
            st().extra[st().nx++] = s;
        }
    }
}

bool shared_push() {
    const fs::path path = shared_path();
    if (path.empty()) return false;
    std::string text;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        text = encode_shared(platform::process_id(), st().rows, st().n, st().extra, st().nx);
        if (text == st().shared_text) return true;
    }
    std::error_code ec;
    fs::create_directories(path.parent_path(), ec);
    fs::path tmp = path;
    tmp += ".tmp";
    {
        std::ofstream o(tmp, std::ios::binary | std::ios::trunc);
        if (!o) return false;
        o << text;
        if (!o) return false;
    }
    fs::remove(path, ec);
    fs::rename(tmp, path, ec);
    if (ec) {
        fs::remove(tmp, ec);
        return false;
    }
    std::lock_guard<std::mutex> lk(st().mu);
    st().shared_text = text;
    return true;
}

bool set_switch(uint64_t record, Switch which, bool on) {
    {
        std::lock_guard<std::mutex> lk(st().mu);
        bool found = false;
        for (size_t i = 0; i < st().n; ++i) {
            if (st().rows[i].record != record) continue;
            (which == Switch::InfiniteHp ? st().rows[i].infinite_hp : st().rows[i].quick_level) = on;
            found = true;
        }
        for (size_t i = 0; i < st().nx; ++i) {
            if (st().extra[i].record != record) continue;
            (which == Switch::InfiniteHp ? st().extra[i].infinite_hp : st().extra[i].quick_level) = on;
            found = true;
        }
        if (!found) return false;
    }
    shared_push();
    NXLOG_I(kTag, "record 0x%llx: %s %s", static_cast<unsigned long long>(record),
            which == Switch::InfiniteHp ? "infinite HP" : "quick level-up", on ? "on" : "off");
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
    const size_t n = st().nx < cap ? st().nx : cap;
    std::memcpy(out, st().extra, n * sizeof *out);
    return n;
}

void tick_switches() {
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
    for (size_t i = 0; i < n; ++i)
        if (rows[i].quick_level) quick_any = true;
    const bool quick_due = quick_any && now - last_quick >= 250;
    size_t held = 0, levelled = 0;
    for (size_t i = 0; i < n; ++i) {
        if (rows[i].infinite_hp) {
            uint8_t b[kSpan] = {};
            if (peek(rows[i].record, b, sizeof b)) {
                uint32_t hp = 0;
                std::memcpy(&hp, b + kHp, 4);
                const uint32_t want = rows[i].max_hp > hp ? rows[i].max_hp : hp;
                if (hp == want || poke(rows[i].record + kHp, &want, 4)) ++held;
            }
        }
        if (quick_due && rows[i].quick_level && level_up_record(rows[i].record)) {
            ++levelled;
            std::lock_guard<std::mutex> lk(st().mu);
            for (size_t k = 0; k < st().n; ++k)
                if (st().rows[k].record == rows[i].record && st().rows[k].level < 99) ++st().rows[k].level;
        }
    }
    if (quick_due) last_quick = now;
    static size_t said = 0;
    if ((held || levelled) && held + levelled != said) {
        said = held + levelled;
        NXLOG_I(kTag, "shared switches: %zu record(s) held at full HP, %zu levelled this tick", held, levelled);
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
        if (!read_block(snap[i].record, &r)) continue;
        r.max_hp = snap[i].max_hp > r.hp ? snap[i].max_hp : r.hp;
        r.infinite_hp = snap[i].infinite_hp;
        r.quick_level = snap[i].quick_level;
        live[kept++] = r;
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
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
        st().rows[i].hp = r.hp;
        if (r.hp > st().rows[i].max_hp) st().rows[i].max_hp = r.hp;
        return;
    }
    st().rows[st().n] = r;
    st().rows[st().n].max_hp = r.hp;
    ++st().n;
}

/// One walk of the heap's primary view. Only pages the heap page table says are committed read-write are read, and every
/// record is checked with the same padding, HP, level and EXP rules the hook path uses.
void scan_run() {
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
    const size_t before = count();
    for (uint64_t page = lo; page < hi; page += 0x1000) {
        if (mem::heap_rw_pages(page, 0x1000) != 1) continue;
        ++pages;
        const uint8_t* p = reinterpret_cast<const uint8_t*>(page);
        for (size_t i = 0; i + kSpan <= 0x1000; i += 4) {
            const uint8_t* b = p + i;
            if (b[4] || b[5] || b[8] || b[9] || b[10] || b[11]) continue;
            uint32_t hp = 0, exp = 0;
            // One byte, as in `read_block`: a two-byte read here skipped every record whose +7 byte the game had set.
            const uint16_t level = b[kLevel];
            std::memcpy(&hp, b + kHp, 4);
            std::memcpy(&exp, b + kExp, 4);
            if (hp > 999 || level < 2 || level > 99) continue;
            const uint32_t base = (level - 1u) * 100u;
            if (exp < base || exp > base + 99u) continue;
            Row r;
            if (read_block(page + i, &r)) insert(r);
        }
    }
    {
        std::lock_guard<std::mutex> lk(st().mu);
        for (size_t i = 0; i < st().n; ++i)
            for (const Row& p : prev)
                if (p.record == st().rows[i].record && p.max_hp > st().rows[i].max_hp) st().rows[i].max_hp = p.max_hp;
    }
    const size_t now = count();
    NXLOG_I(kTag, "heap scan: %llu committed page(s), %zu record(s) now (was %zu)", static_cast<unsigned long long>(pages), now, before);
    Row rows[kMax];
    const size_t n = list(rows, kMax);
    for (size_t i = 0; i < n && i < 40; ++i)
        NXLOG_I(kTag, "scan record 0x%llx: level %u HP %u", static_cast<unsigned long long>(rows[i].record), rows[i].level, rows[i].hp);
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
        scan_run();
        g_done_ms.store(now_ms(), std::memory_order_relaxed);
        g_scan.store(2, std::memory_order_release);
    }).detach();
    return true;
}

bool scanning() { return g_scan.load(std::memory_order_relaxed) == 1; }

bool rescan() {
    if (scanning()) return true;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        st().n = 0;
    }
    g_scan.store(0, std::memory_order_release);
    return scan_heap_async();
}

void tick() {
    if (scanning()) return;
    if (now_ms() - g_done_ms.load(std::memory_order_relaxed) < 15000) return;
    rescan();
}

bool rescan_if_stale(int seconds) {
    if (scanning()) return false;
    if (now_ms() - g_done_ms.load(std::memory_order_relaxed) < static_cast<int64_t>(seconds) * 1000) return false;
    return rescan();
}

uint64_t notes() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().seen;
}

void clear() {
    g_scan.store(0, std::memory_order_release);
    std::lock_guard<std::mutex> lk(st().mu);
    st().n = 0;
    st().logged = 0;
    st().seen = 0;
    st().nsites = 0;
    for (SiteStat& s : st().sites) s = SiteStat{};
    for (std::atomic<uint64_t>& a : st().last) a.store(0, std::memory_order_relaxed);
}

}  // namespace nxrt::units
