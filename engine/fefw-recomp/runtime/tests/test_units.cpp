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

NXTEST(find_units_keeps_a_defeated_unit_and_a_level_one_unit) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));

    const uint64_t group = object_at(0x8000);
    const uint64_t first = object_at(0x1000);
    const uint64_t second = object_at(0x2000);
    // A placeholder block with the same level-1/0-HP shape but no valid identity must stay out of the table.
    const uint64_t placeholder = object_at(0x3000);
    put_u64(group, first);
    put_u64(group + 8, placeholder);
    // The defeated unit is level 6 with 527 EXP (5 * 100 + 27); the level-1 unit has 0 EXP, as after Reset level.
    make_unit(first, group, second, object_at(0x9000), object_at(0x9100), 42, 0, 6, 527, 1);
    make_unit(second, group, placeholder, object_at(0x9200), object_at(0x9300), 43, 12, 1, 0, 2);
    make_unit(placeholder, group, 0, object_at(0x9900), object_at(0x9a00), 0, 0, 1, 0, 0);

    const fs::path dir = fs::temp_directory_path() / ("nxrt-units-zero-" + std::to_string(static_cast<unsigned long>(std::rand())));
    std::error_code ec;
    fs::create_directories(dir / "cheats", ec);
    const fs::path ini = dir / "fefw.ini";
    {
        std::ofstream f(ini);
        f << "[fefw]\n";
    }
    CHECK(nxrt::config_load_file(ini.string().c_str()));
    units::clear();
    CHECK(units::rescan());
    for (int waited = 0; waited < 1000 && units::scanning(); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    CHECK(!units::scanning());

    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(2));
    bool saw_defeated = false, saw_level_one = false;
    size_t defeated_index = 0;
    for (size_t i = 0; i < 2; ++i) {
        if (rows[i].record == first + units::kRecord) {
            saw_defeated = true;
            defeated_index = i;
            CHECK_EQ(rows[i].hp, 0u);
            CHECK_EQ(rows[i].level, 6u);
        } else if (rows[i].record == second + units::kRecord) {
            saw_level_one = true;
            CHECK_EQ(rows[i].hp, 12u);
            CHECK_EQ(rows[i].level, 1u);
            CHECK_EQ(rows[i].pid, 43u);
        }
    }
    CHECK(saw_defeated);
    CHECK(saw_level_one);

    // The live refresh must keep both rows, and Reset level must stay in the list after it writes level 1 and 0 EXP.
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(2));
    std::string err;
    CHECK(units::apply(defeated_index, units::UnitAction::ResetLevel, &err));
    const size_t live = units::list_live(rows, units::kMax);
    CHECK_EQ(live, size_t(2));
    bool reset_seen = false;
    for (size_t i = 0; i < live; ++i) {
        if (rows[i].record == first + units::kRecord) {
            reset_seen = true;
            CHECK_EQ(rows[i].level, 1u);
            CHECK_EQ(rows[i].hp, 0u);
        }
    }
    CHECK(reset_seen);

    units::clear();
    nxrt::config_clear();
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(a_held_999_is_never_recorded_as_maximum_hp) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));

    const uint64_t group = object_at(0x8000);
    const uint64_t first = object_at(0x1000);
    make_unit(first, group, 0, object_at(0x9000), object_at(0x9100), 42, 34, 6, 527, 1);
    const uint64_t record = first + units::kRecord;

    const fs::path dir = fs::temp_directory_path() / ("nxrt-units-hold-" + std::to_string(static_cast<unsigned long>(std::rand())));
    std::error_code ec;
    fs::create_directories(dir / "cheats", ec);
    {
        std::ofstream f(dir / "fefw.ini");
        f << "[fefw]\n";
    }
    {
        // The launcher's table gives Theodora the save's maximum HP (34) under her person id (0x2a).
        std::ofstream f(dir / "cheats" / "units-meta.txt");
        f << "# person-id max-hp name\n0x2a 34 Theodora\n";
    }
    CHECK(nxrt::config_load_file((dir / "fefw.ini").string().c_str()));
    units::clear();
    CHECK(units::rescan());
    for (int waited = 0; waited < 1000 && units::scanning(); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    CHECK(!units::scanning());

    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].max_hp, 34u);

    // Hold the unit at 999, as infinite HP does. The hook can offer it and an action can re-read it while held; neither may raise
    // the remembered maximum to 999, or turning the switch off later would write 999 back as HP.
    CHECK(units::set_switch(record, units::InfiniteHp, true));
    put_u32(record + units::kHp, units::kInfiniteHp);
    units::tick_switches();
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].hp, units::kInfiniteHp);
    CHECK_EQ(rows[0].max_hp, 34u);

    units::note_unit(first, 0x1213ab8);
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].max_hp, 34u);

    CHECK(units::rescan());
    for (int waited = 0; waited < 1000 && units::scanning(); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    CHECK(!units::scanning());
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].hp, units::kInfiniteHp);
    CHECK_EQ(rows[0].max_hp, 34u);

    std::string err;
    CHECK(units::apply(0, units::UnitAction::LevelUp, &err));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].max_hp, 34u);

    // Switching off restores the real 34 HP, and the shared file carries 34 as the maximum, never 999.
    CHECK(units::set_switch(record, units::InfiniteHp, false));
    uint32_t hp = 0;
    std::memcpy(&hp, reinterpret_cast<void*>(record + units::kHp), 4);
    CHECK_EQ(hp, 34u);
    std::string shared;
    {
        std::ifstream f(dir / "cheats" / "units.txt");
        std::string line;
        while (std::getline(f, line)) shared += line + "\n";
    }
    CHECK(shared.find(" 999 ") == std::string::npos);
    CHECK(shared.find(" 34 34 7 ") != std::string::npos);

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
