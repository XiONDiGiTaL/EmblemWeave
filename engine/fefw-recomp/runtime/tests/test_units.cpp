// SPDX-License-Identifier: GPL-3.0-or-later
#include "test_framework.h"

#include "nxrt/config.h"
#include "nxrt/memory.h"
#include "nxrt/units.h"

#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <thread>

NXTEST_GROUP(units)

namespace {

namespace fs = std::filesystem;
namespace mem = nxrt::mem;
namespace units = nxrt::units;

constexpr uint64_t kHeapReserve = 16ull << 20;
constexpr uint64_t kCommit = 0x10000;

uint64_t object_at(uint64_t offset) { return mem::kHeapBase + offset; }

void put_u32(uint64_t addr, uint32_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); }
void put_u16(uint64_t addr, uint16_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); }
void put_u64(uint64_t addr, uint64_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); }

/// A unit object whose record passes every check in units.cpp: module pointer and self pointer at the object header, HP, level
/// and EXP in the stat block, an identity record with its own PID_ string, and membership in one party list.
void make_unit(uint64_t object, uint64_t group, uint64_t next, uint64_t identity, uint64_t text, uint32_t pid, uint32_t hp,
               uint8_t level, uint32_t exp, uint16_t person) {
    put_u64(object, mem::kMainBase);
    put_u64(object + 8, object);
    put_u64(object + units::kIdentity, identity);
    put_u64(object + units::kGroup, group);
    put_u64(object + units::kNext, next);
    const uint64_t record = object + units::kRecord;
    put_u32(record + units::kHp, hp);
    put_u32(record + units::kExp, exp);
    std::memcpy(reinterpret_cast<void*>(record + units::kLevel), &level, sizeof level);
    put_u32(identity, pid);
    put_u64(identity + 8, text);
    put_u16(identity + 0x10, person);
    std::memcpy(reinterpret_cast<void*>(text), "PID_theodora", 13);
}

}  // namespace

NXTEST(rescan_keeps_the_highest_hp_seen_for_each_unit) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));

    const uint64_t group = object_at(0x8000);
    const uint64_t identity = object_at(0x9000);
    const uint64_t text = object_at(0x9100);
    const uint64_t first = object_at(0x1000);
    const uint64_t second = object_at(0x2000);
    put_u64(group, first);
    put_u64(group + 8, second);
    // Level 6, EXP 527 (5 * 100 + 27); level 5, EXP 415 (4 * 100 + 15).
    make_unit(first, group, second, identity, text, 42, 80, 6, 527, 1);
    make_unit(second, group, 0, identity + 0x20, text + 0x20, 43, 20, 5, 415, 2);

    const fs::path dir = fs::temp_directory_path() / ("nxrt-units-test-" + std::to_string(static_cast<unsigned long>(std::rand())));
    std::error_code ec;
    fs::create_directories(dir / "cheats", ec);
    const fs::path ini = dir / "fefw.ini";
    {
        std::ofstream f(ini);
        f << "[fefw]\n";
    }
    CHECK(nxrt::config_load_file(ini.string().c_str()));
    units::clear();
    units::note_unit(first, 0x1213ab8);
    units::note_unit(second, 0x1213ab8);
    units::Row before[units::kMax];
    CHECK_EQ(units::list(before, units::kMax), size_t(2));
    uint32_t before_max[2] = {before[0].max_hp, before[1].max_hp};
    for (size_t i = 0; i < 2; ++i) CHECK(before_max[i] == (i == 0 ? 80u : 20u));

    // Damage both units, then walk the heap again. The seen full-health values must survive the rescan, or Restore HP would
    // write the damaged HP back as if it were the maximum.
    put_u32(object_at(0x1000) + units::kRecord + units::kHp, 30);
    put_u32(object_at(0x2000) + units::kRecord + units::kHp, 15);
    CHECK(units::rescan());
    for (int waited = 0; waited < 500 && units::scanning(); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    CHECK(!units::scanning());

    units::Row rows[units::kMax];
    const size_t n = units::list(rows, units::kMax);
    CHECK_EQ(n, size_t(2));
    bool saw_first = false, saw_second = false;
    for (size_t i = 0; i < n; ++i) {
        if (rows[i].record == object_at(0x1000) + units::kRecord) {
            saw_first = true;
            CHECK_EQ(rows[i].hp, 30u);
            CHECK_EQ(rows[i].max_hp, 80u);
        } else if (rows[i].record == object_at(0x2000) + units::kRecord) {
            saw_second = true;
            CHECK_EQ(rows[i].hp, 15u);
            CHECK_EQ(rows[i].max_hp, 20u);
        }
    }
    CHECK(saw_first);
    CHECK(saw_second);

    units::clear();
    nxrt::config_clear();
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(a_repeated_hook_offer_is_answered_from_the_recent_cache) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const uint64_t object = object_at(0x1000);
    const uint64_t identity = object_at(0x9000);
    const uint64_t text = object_at(0x9100);
    make_unit(object, 0, 0, identity, text, 42, 80, 6, 527, 1);
    units::clear();
    units::note_unit(object, 0x1213ab8);
    const uint64_t first = units::notes();
    units::note_unit(object, 0x1213ab8);
    CHECK_EQ(first, uint64_t(1));
    CHECK_EQ(units::notes(), first);
    units::clear();
    mem::shutdown();
}
