// SPDX-License-Identifier: GPL-3.0-or-later
// The live unit records behind the engine's unit cheats (nxrt/units.h). The game's own unit code offers its x0 to the entry hooks in
// runtime/games/fefw/fefw_units.cpp; this file checks the record behind that pointer and keeps it, so no heap scan and no guessed
// address is involved.
//
// A record is kept only when its own fields agree: level 1-99, max HP 1-199, current HP no higher than max HP, and the EXP total equal
// to (level - 1) * 100 + 0..99. The first run of this capture kept five heap objects that merely held small numbers at those offsets;
// the EXP check rejects exactly those. A near miss (plausible level and max HP, wrong EXP) is logged once, so a wrong offset is visible
// in the log instead of leaving an empty list with no reason.
#include "nxrt/units.h"

#include <atomic>
#include <cstdio>
#include <cstring>
#include <mutex>

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"

namespace nxrt::units {
namespace {

constexpr const char* kTag = "units";
constexpr size_t kSpan = 0x40;      // bytes of the record read for the field checks
constexpr size_t kLogFirst = 6;     // records dumped in full; later ones only count
constexpr size_t kLogWeak = 4;      // near misses logged
constexpr size_t kRecent = 16;      // pointers remembered without the lock; a map update offers the same units over and over
constexpr size_t kSites = 8;        // call sites tracked; the game has four
constexpr size_t kDumpPerSite = 2;  // offers dumped byte for byte at each site

// What one call site did, so the log says which hook ran even when it never kept a record.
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
    uint64_t seen = 0;
    uint64_t logged = 0;
    uint64_t weak = 0;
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

/// A read a hot path can afford. nxrt::cheats::read_bytes asks VirtualQuery, and VirtualQuery walks every page of the run of identical
/// pages after the address: on this game's 10+ GB heap that is tens of milliseconds, and the first version of this file froze the game
/// for 10 s with it. The heap's own page table answers in a few steps; only an address outside the primary heap view (a stack object,
/// an alias view) falls back to VirtualQuery.
bool peek(uint64_t addr, void* out, size_t n) {
    if (!addr || !n || addr + n < addr) return false;
    const int r = mem::heap_rw_pages(addr, n);
    if (r == 0) return false;                       // inside the heap view, but not committed read-write
    if (r < 0 && !mem::is_mapped(addr, n)) return false;
    std::memcpy(out, reinterpret_cast<const void*>(addr), n);
    return true;
}

/// The write side of peek: the same page check, then the store. Used by the unit cheats, which run every frame and must not walk the
/// whole heap with VirtualQuery.
bool poke(uint64_t addr, const void* in, size_t n) {
    if (!addr || !n || addr + n < addr) return false;
    const int r = mem::heap_rw_pages(addr, n);
    if (r == 0) return false;
    if (r < 0 && !mem::is_mapped(addr, n)) return false;
    std::memcpy(reinterpret_cast<void*>(addr), in, n);
    return true;
}

unsigned u16_at(const uint8_t* b, size_t at) { return static_cast<unsigned>(b[at]) | (static_cast<unsigned>(b[at + 1]) << 8); }

uint32_t u32_at(const uint8_t* b, size_t at) {
    return static_cast<uint32_t>(u16_at(b, at)) | (static_cast<uint32_t>(u16_at(b, at + 2)) << 16);
}

/// Checks the record at `record` and fills `out`. False when the page is not readable or the values cannot be a unit's.
bool read_fields(uint64_t record, uint8_t* b, Row* out, bool* weak = nullptr) {
    if (!record || (record & 3)) return false;
    if (!peek(record, b, kSpan)) return false;
    out->record = record;
    out->hp = u32_at(b, kHp);
    out->level = b[kLevel];
    out->max_hp = b[kMaxHp];
    const unsigned exp = u16_at(b, kExp);
    if (!out->level || out->level > 99 || out->max_hp < 5 || out->max_hp > 199) return false;
    if (out->hp < 1 || out->hp > out->max_hp) return false;
    // The nine stat bytes (HP first) are single bytes in this build: a value over 99 is not a stat.
    for (uint64_t i = 0; i < 9; ++i)
        if (b[kHp + i] > 99) return false;
    const unsigned base = (out->level - 1u) * 100u;
    if (exp < base || exp > base + 99) {
        if (weak) *weak = true;
        return false;
    }
    return true;
}

void dump(const Row& r) {
    uint8_t b[kSpan] = {};
    if (!peek(r.record, b, sizeof b)) return;
    char hex[kSpan * 3 + 1] = {};
    for (size_t i = 0; i < kSpan; ++i) std::snprintf(hex + i * 3, 4, "%02x ", b[i]);
    NXLOG_I(kTag, "record 0x%llx: level %u max HP %u hp %u exp %u | %s", static_cast<unsigned long long>(r.record),
            static_cast<unsigned>(r.level), static_cast<unsigned>(r.max_hp), r.hp,
            u16_at(b, kExp), hex);
}

/// Prints 0x40 bytes at `addr`. Used by the per-site dumps: when a site offers a pointer that is not a unit record, these bytes say
/// whether the offset is wrong (the values are there, a little earlier or later) or the hook is wrong (the pointer is not an object).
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

struct Offer {
    size_t slot = 0;
    uint64_t offers = 0;
    bool dump_now = false;
};

/// Counts one offer from a site and decides whether to dump it. `site` is a main offset (0 for an unknown caller).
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

void offer_kept(size_t slot) {
    std::lock_guard<std::mutex> lk(st().mu);
    if (slot < st().nsites) ++st().sites[slot].kept;
}

/// One line per site at 1, 100, 1,000 and then every 100,000 offers: proves the hook runs, and how much it keeps.
void offer_log(const Offer& o, bool was_unit) {
    const bool say = o.offers == 1 || o.offers == 100 || o.offers == 1000 || o.offers % 100000 == 0;
    if (!say) return;
    uint64_t kept = 0;
    uint64_t site = 0;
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

/// Keeps one checked record; `offered` names the pointer and site for the log line.
void keep(uint64_t offered, uint64_t site, const Row& r) {
    bool dump_it = false;
    size_t kept = 0;
    {
        std::lock_guard<std::mutex> lk(st().mu);
        ++st().seen;
        for (size_t i = 0; i < st().n; ++i)
            if (st().rows[i].record == r.record) return;
        if (st().n == kMax) return;
        st().rows[st().n++] = r;
        kept = st().n;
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
    if (kept == kLogFirst) NXLOG_I(kTag, "%zu unit record(s) found from the game's own unit code", kept);
}

}  // namespace

void note(uint64_t candidate, uint64_t site) {
    const Offer o = offer_begin(site);
    if (!candidate || (candidate & 3)) return;
    if (o.dump_now) {
        NXLOG_I(kTag, "main + 0x%llx offered 0x%llx (offer %llu): the bytes at the pointer and at pointer + 0x%llx",
                static_cast<unsigned long long>(site), static_cast<unsigned long long>(candidate),
                static_cast<unsigned long long>(o.offers), static_cast<unsigned long long>(kRecord));
        dump_hex("unit", candidate);
        dump_hex("record", candidate + kRecord);
    }
    if (recently_noted(candidate)) return offer_log(o, false);
    uint8_t b[kSpan] = {};
    Row r;
    bool weak = false;
    if (read_fields(candidate + kRecord, b, &r, &weak)) {
        offer_kept(o.slot);
        offer_log(o, true);
        return keep(candidate, site, r);
    }
    if (weak) {
        bool log_it = false;
        {
            std::lock_guard<std::mutex> lk(st().mu);
            if (st().weak < kLogWeak) {
                ++st().weak;
                log_it = true;
            }
        }
        if (log_it) dump(r);   // near miss: level and max HP fit, the EXP total does not
    }
    offer_log(o, false);
}

void note_record(uint64_t record, uint64_t site) {
    const Offer o = offer_begin(site);
    if (!record || (record & 3)) return;
    if (o.dump_now) {
        NXLOG_I(kTag, "main + 0x%llx offered record 0x%llx (offer %llu): the bytes at the record and 0x%llx before it",
                static_cast<unsigned long long>(site), static_cast<unsigned long long>(record),
                static_cast<unsigned long long>(o.offers), static_cast<unsigned long long>(kRecord));
        dump_hex("record", record);
        dump_hex("minus", record - kRecord);
    }
    if (recently_noted(record)) return offer_log(o, false);
    uint8_t b[kSpan] = {};
    Row r;
    bool weak = false;
    if (read_fields(record, b, &r, &weak)) {
        offer_kept(o.slot);
        offer_log(o, true);
        return keep(record, site, r);
    }
    if (weak) dump(r);
    offer_log(o, false);
}

size_t list(Row* out, size_t cap) {
    if (!out || !cap) return 0;
    std::lock_guard<std::mutex> lk(st().mu);
    const size_t n = st().n < cap ? st().n : cap;
    std::memcpy(out, st().rows, n * sizeof *out);
    return n;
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
        const uint8_t max_hp = b[kMaxHp];
        if (!max_hp) continue;                       // no max HP at that offset: not a record any more
        if (b[kHp] == max_hp) {
            ++written;
            continue;                                // already full
        }
        const uint8_t hp = max_hp;
        if (poke(rows[i].record + kHp, &hp, 1)) ++written;
    }
    static size_t logged = 0;
    if (written && logged != written) {
        logged = written;
        NXLOG_I(kTag, "infinite HP: %zu record(s) held at full HP", written);
    }
    return written;
}

bool read(uint64_t record, Row* out) {
    if (!out) return false;
    uint8_t b[kSpan] = {};
    return read_fields(record, b, out);
}

size_t count() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().n;
}

uint64_t notes() {
    std::lock_guard<std::mutex> lk(st().mu);
    return st().seen;
}

void clear() {
    std::lock_guard<std::mutex> lk(st().mu);
    st().n = 0;
    st().logged = 0;
    st().seen = 0;
    st().weak = 0;
    st().nsites = 0;
    for (SiteStat& s : st().sites) s = SiteStat{};
    for (std::atomic<uint64_t>& a : st().last) a.store(0, std::memory_order_relaxed);
}

}  // namespace nxrt::units
