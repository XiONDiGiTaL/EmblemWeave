// SPDX-License-Identifier: GPL-3.0-or-later
#include "test_framework.h"
#include "test_win32.h"

#include "nxrt/config.h"
#include "nxrt/memory.h"
#include "nxrt/platform.h"
#include "nxrt/units.h"

#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#ifndef _WIN32
#include <csignal>
#include <sys/wait.h>
#include <unistd.h>
#endif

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
fs::path make_dir(const char* tag) {
    static unsigned next = 0;
    const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
    const fs::path dir = fs::temp_directory_path() /
                          (std::string("nxrt-") + tag + "-" + std::to_string(stamp) + "-" + std::to_string(next++));
    std::error_code ec;
    fs::create_directories(dir / "cheats", ec);
    {
        std::ofstream f(dir / "emblemweave.ini");
        f << "[fortunesweave]\n";
    }
    CHECK(nxrt::config_load_file((dir / "emblemweave.ini").string().c_str()));
    units::clear();
    return dir;
}

void wait_scan() {
    for (int waited = 0; waited < 2000 && units::scanning(); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    CHECK(!units::scanning());
}

void write_meta(const fs::path& dir, const char* text) {
    std::ofstream f(dir / "cheats" / "units-meta.txt");
    f << text;
}

/// Number of rows for `pid` in the shared `units.txt` file.
size_t count_pid_rows(const fs::path& dir, uint32_t pid) {
    std::ifstream f(dir / "cheats" / "units.txt");
    std::string line;
    size_t count = 0;
    while (std::getline(f, line)) {
        const size_t b = line.find_first_not_of(" \t\r");
        if (b == std::string::npos || line[b] == '#') continue;
        std::istringstream ls(line.substr(b));
        std::string head;
        ls >> head;
        if (head == "pid") continue;
        unsigned hp = 0, mx = 0, lv = 0, ex = 0, inf = 0, qk = 0, row_pid = 0;
        if (!(ls >> hp >> mx >> lv >> ex >> inf >> qk >> row_pid)) continue;
        if (row_pid == pid) ++count;
    }
    return count;
}

/// Writes a shared `units.txt` file for this process with rows in the given order, all at level 6 / 34 HP / 527 EXP.
void write_shared_file(const fs::path& dir, uint32_t self, uint32_t pid, const std::vector<uint64_t>& records) {
    std::ofstream f(dir / "cheats" / "units.txt", std::ios::trunc);
    f << "# unit file\npid " << self << "\n";
    for (const uint64_t record : records)
        f << "0x" << std::hex << record << " 34 34 6 527 0 0 " << std::dec << pid << "\n";
}

/// Number of rows for `pid` in `units.txt` whose address is exactly `record`.
size_t count_pid_record_rows(const fs::path& dir, uint32_t pid, uint64_t record) {
    std::ifstream f(dir / "cheats" / "units.txt");
    std::string line;
    size_t count = 0;
    while (std::getline(f, line)) {
        const size_t b = line.find_first_not_of(" \t\r");
        if (b == std::string::npos || line[b] == '#') continue;
        std::istringstream ls(line.substr(b));
        std::string head;
        ls >> head;
        if (head == "pid") continue;
        unsigned hp = 0, mx = 0, lv = 0, ex = 0, inf = 0, qk = 0, row_pid = 0;
        if (!(ls >> hp >> mx >> lv >> ex >> inf >> qk >> row_pid)) continue;
        char* end = nullptr;
        const unsigned long long row_record = std::strtoull(head.c_str(), &end, 0);
        if (row_pid == pid && row_record == record) ++count;
    }
    return count;
}

uint32_t get_u32(uint64_t addr) {
    uint32_t v = 0;
    std::memcpy(&v, reinterpret_cast<void*>(addr), sizeof v);
    return v;
}

uint8_t get_u8(uint64_t addr) {
    uint8_t v = 0;
    std::memcpy(&v, reinterpret_cast<void*>(addr), sizeof v);
    return v;
}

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

// A child process spawned for a focused test; POSIX uses fork/execv, Windows CreateProcessA so the test runs on both.
struct ChildProcess {
#ifdef _WIN32
    PROCESS_INFORMATION pi{};
    bool started = false;
#else
    pid_t pid = -1;
#endif
};

bool start_child_process(const char* mode, ChildProcess* out) {
    char exe[MAX_PATH * 4] = {};
    if (GetModuleFileNameA(nullptr, exe, sizeof exe) == 0) return false;
#ifdef _WIN32
    const std::string cmd = std::string("\"") + exe + "\" --child " + mode;
    std::vector<char> cmdline(cmd.begin(), cmd.end());
    cmdline.push_back('\0');
    STARTUPINFOA si{};
    si.cb = sizeof si;
    out->started = CreateProcessA(exe, cmdline.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &out->pi) != 0;
    return out->started;
#else
    const pid_t pid = fork();
    if (pid < 0) return false;
    if (pid == 0) {
        char* const argv[] = {exe, const_cast<char*>("--child"), const_cast<char*>(mode), nullptr};
        execv(exe, argv);
        _exit(127);
    }
    out->pid = pid;
    return true;
#endif
}

int wait_child_process(ChildProcess* child) {
#ifdef _WIN32
    if (!child->started) return -1;
    const DWORD waited = WaitForSingleObject(child->pi.hProcess, 60000);
    DWORD code = 1;
    if (waited == WAIT_OBJECT_0) GetExitCodeProcess(child->pi.hProcess, &code);
    else TerminateProcess(child->pi.hProcess, 1);
    CloseHandle(child->pi.hThread);
    CloseHandle(child->pi.hProcess);
    child->started = false;
    return waited == WAIT_OBJECT_0 ? static_cast<int>(code) : -1;
#else
    if (child->pid <= 0) return -1;
    int status = 0;
    for (int waited_ms = 0; waited_ms < 60000; waited_ms += 100) {
        const pid_t done = waitpid(child->pid, &status, WNOHANG);
        if (done == child->pid) {
            child->pid = -1;
            return WIFEXITED(status) ? WEXITSTATUS(status) : -1;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
    kill(child->pid, SIGKILL);
    waitpid(child->pid, &status, 0);
    child->pid = -1;
    return -1;
#endif
}

constexpr const char* kProcessMergeEnv = "NXRT_UNITS_PROC_CHILD_INI";

void setup_process_merge_units() {
    const uint64_t group = object_at(0x8c00);
    const uint64_t a_obj = object_at(0x1800);
    const uint64_t b_obj = object_at(0x2800);
    put_u64(group, a_obj);
    put_u64(group + 8, b_obj);
    make_unit(a_obj, group, b_obj, object_at(0x9c00), object_at(0x9d00), 52, 30, 6, 527, 1);
    make_unit(b_obj, group, 0, object_at(0x9e00), object_at(0x9f00), 53, 25, 5, 415, 2);
    units::clear();
    units::note_unit(a_obj, 0x1213ab8);
    units::note_unit(b_obj, 0x1213ab8);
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
    const fs::path ini = dir / "emblemweave.ini";
    {
        std::ofstream f(ini);
        f << "[fortunesweave]\n";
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
    const fs::path ini = dir / "emblemweave.ini";
    {
        std::ofstream f(ini);
        f << "[fortunesweave]\n";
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
        std::ofstream f(dir / "emblemweave.ini");
        f << "[fortunesweave]\n";
    }
    {
        // The launcher's table gives Theodora the save's maximum HP (34) under her person id (0x2a).
        std::ofstream f(dir / "cheats" / "units-meta.txt");
        f << "# person-id max-hp name\n0x2a 34 Theodora\n";
    }
    CHECK(nxrt::config_load_file((dir / "emblemweave.ini").string().c_str()));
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

NXTEST(a_relocated_person_rebinds_without_losing_switches_or_max_hp) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("relocate");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    const uint64_t old_group = object_at(0x8000);
    const uint64_t new_group = object_at(0x8400);
    const uint64_t old = object_at(0x1000);
    const uint64_t relocated = object_at(0x2000);
    put_u64(old_group, old);
    put_u64(old_group + 8, old);
    make_unit(old, old_group, 0, object_at(0x9000), object_at(0x9100), 42, 30, 6, 527, 1);
    units::clear();
    units::note_unit(old, 0x1213ab8);
    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].max_hp, 34u);
    const uint64_t old_record = old + units::kRecord;
    CHECK(units::set_switch(old_record, units::InfiniteHp, true));
    units::tick_switches();
    CHECK_EQ(get_u32(old_record + units::kHp), units::kInfiniteHp);

    // The game rebuilt the unit at a new address, in a new party list; the old object no longer checks.
    std::memset(reinterpret_cast<void*>(old), 0, 0x40);
    put_u64(new_group, relocated);
    put_u64(new_group + 8, relocated);
    make_unit(relocated, new_group, 0, object_at(0x9200), object_at(0x9300), 42, 30, 6, 527, 1);
    // White-box reset of the offer cache is not available; sleep past the cache window is not needed because the new record is a new
    // address, so note_unit keeps it and keep() rebinds the known pid.
    units::note_unit(relocated, 0x1213ab8);
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, relocated + units::kRecord);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK_EQ(rows[0].max_hp, 34u);
    CHECK(rows[0].infinite_hp);
    CHECK_EQ(rows[0].group, new_group);
    units::tick_switches();
    CHECK_EQ(get_u32(relocated + units::kRecord + units::kHp), units::kInfiniteHp);

    std::string config;
    {
        // Close the reader before the switch write: Windows cannot replace a file that still has an open handle.
        std::ifstream cf(dir / "cheats" / "unit-config.txt");
        config.assign((std::istreambuf_iterator<char>(cf)), std::istreambuf_iterator<char>());
    }
    CHECK(config.find("0x0000002a 1 0") != std::string::npos);

    // Switching off restores the real maximum on the new record and removes the saved switch.
    CHECK(units::set_switch(relocated + units::kRecord, units::InfiniteHp, false));
    CHECK_EQ(get_u32(relocated + units::kRecord + units::kHp), 34u);
    std::ifstream cf2(dir / "cheats" / "unit-config.txt");
    const std::string config2((std::istreambuf_iterator<char>(cf2)), std::istreambuf_iterator<char>());
    CHECK(config2.find("0x0000002a") == std::string::npos);
    cf2.close();
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(a_reused_address_does_not_inherit_switches_and_reloads_saved_config) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("reuse");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    const uint64_t group = object_at(0x8000);
    const uint64_t object = object_at(0x1000);
    put_u64(group, object);
    put_u64(group + 8, object);
    make_unit(object, group, 0, object_at(0x9000), object_at(0x9100), 42, 30, 6, 527, 1);
    units::clear();
    units::note_unit(object, 0x1213ab8);
    CHECK(units::set_switch(object + units::kRecord, units::InfiniteHp, true));
    units::tick_switches();
    CHECK_EQ(get_u32(object + units::kRecord + units::kHp), units::kInfiniteHp);

    // The address is reused by another person (0x63). A rescan must not carry pid 0x2a's maximum or switch to the new owner.
    make_unit(object, group, 0, object_at(0x9000), object_at(0x9100), 99, 20, 3, 234, 2);
    CHECK(units::rescan());
    wait_scan();
    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].pid, 99u);
    CHECK_EQ(rows[0].max_hp, 20u);
    CHECK(!rows[0].infinite_hp);
    CHECK(!rows[0].quick_level);

    // A saved switch for the new person is read from disk on the next refresh, without a launcher write.
    {
        std::ofstream cf(dir / "cheats" / "unit-config.txt");
        cf << "# person-id infinite-hp quick-exp\n0x00000063 0 1\n";
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(1100));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK(rows[0].quick_level);
    CHECK(!rows[0].infinite_hp);
    units::tick_switches();
    // Level 3 starts at 200; 234 plus 99 is capped at the end of the level (299), never a level write.
    CHECK_EQ(get_u32(object + units::kRecord + units::kExp), 299u);
    CHECK_EQ(get_u8(object + units::kRecord + units::kLevel), 3u);
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(unit_layout_constants_match_the_live_build) {
    // The offsets the launcher's discover_units and the engine's list walk share, pinned as literals: the fake-guest tests
    // build their layouts from the same constants, so only checks like these would catch a changed or mistyped value.
    CHECK_EQ(units::kRecord, 0x1ecu);
    CHECK_EQ(units::kHp, 0x00u);
    CHECK_EQ(units::kLevel, 0x06u);
    CHECK_EQ(units::kExp, 0x0cu);
    CHECK_EQ(units::kIdentity, 0x188u);
    CHECK_EQ(units::kGroup, 0x1b8u);
    CHECK_EQ(units::kNext, 0x1b0u);
    CHECK_EQ(units::kTeamMarker, 0x568u);
    CHECK_EQ(units::kGainedHp, 0x1d4u);
    CHECK_EQ(units::kBaseHp, 0x1c2u);
    CHECK_EQ(units::kInfiniteHp, 999u);
    CHECK_EQ(units::kGroupMax, size_t(32));
}

NXTEST(source_label_names_the_hook_the_list_walk_and_the_scan) {
    // The F1 Cheats tab shows this label in its Source column. The unit list walk (walk_groups) is the normal path in a real
    // battle, so it must not read "scan" (the heap scan) any more.
    CHECK_EQ(std::string(units::source_name(1)), std::string("game"));
    CHECK_EQ(std::string(units::source_name(3)), std::string("list"));
    CHECK_EQ(std::string(units::source_name(2)), std::string("scan"));
    CHECK_EQ(std::string(units::source_name(0)), std::string("scan"));
    CHECK_EQ(std::string(units::source_name(9)), std::string("scan"));
}

NXTEST(the_unit_list_walk_stores_source_list_and_the_hook_stores_game) {
    // walk_groups() is the normal path in a real battle (the heap is larger than 256 MiB), so its rows must reach the F1
    // Cheats tab as "list" (3). insert() used to force every stored row to 2 (the heap scan).
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(257ull << 20));   // above 256 MiB: scan_run takes the list walk, not the heap scan
    CHECK(mem::heap_commit(0, 0x120000));
    const fs::path dir = make_dir("walk-source");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    constexpr uint64_t kManagerGlobal = 0x7100000000ull + 0x220a350ull;
    const uint64_t manager_page = kManagerGlobal & ~uint64_t(0xffff);
    CHECK(mem::reserve_fixed(manager_page, 0x10000, "units-test-manager"));
    CHECK(mem::commit(manager_page, 0x10000));
    const uint64_t manager = object_at(0x70000);
    const uint64_t pool = object_at(0x80000);
    const uint64_t table = pool + 0x87be0;
    const uint64_t live = pool;
    put_u64(kManagerGlobal, manager);
    put_u64(manager + 0x38, pool);
    put_u64(table, live);
    put_u64(table + 8, live);
    put_u64(table + 16, 0);
    make_unit(live, table, 0, object_at(0x110000), object_at(0x111000), 42, 34, 6, 527, 1);
    const uint64_t live_record = live + units::kRecord;
    units::Row rows[units::kMax];

    // The walk of the unit manager's lists stores its row with source 3, and list_live() keeps it.
    units::clear();
    CHECK(units::rescan());
    wait_scan();
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK_EQ(rows[0].source, uint8_t(3));
    CHECK_EQ(std::string(units::source_name(rows[0].source)), std::string("list"));

    // A row the game's own hook offers is "game" (1).
    units::clear();
    units::note_unit(live, 0x1213ab8);
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK_EQ(rows[0].source, uint8_t(1));
    CHECK_EQ(std::string(units::source_name(rows[0].source)), std::string("game"));

    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::release_fixed(manager_page);
    mem::shutdown();
}

NXTEST(side_classification_reads_the_marker_first_then_the_list_index) {
    // The per-unit marker at +0x568 is checked first: 1 is the player's party and 4 an enemy, whatever list the unit is in.
    for (uint64_t gi = 0; gi < 9; ++gi) {
        CHECK_EQ(units::side_for_group(gi, 1), units::kSidePlayer);
        CHECK_EQ(units::side_for_group(gi, 4), units::kSideEnemy);
    }
    // With marker 0 the list index names the side: 0 player, 1-2 enemy, 3 green ally, 4 and up other NPC.
    CHECK_EQ(units::side_for_group(0, 0), units::kSidePlayer);
    CHECK_EQ(units::side_for_group(1, 0), units::kSideEnemy);
    CHECK_EQ(units::side_for_group(2, 0), units::kSideEnemy);
    CHECK_EQ(units::side_for_group(3, 0), units::kSideAlly);
    CHECK_EQ(units::side_for_group(4, 0), units::kSideNeutral);
    CHECK_EQ(units::side_for_group(8, 0), units::kSideNeutral);
    // Any other marker value falls back to the list index: the marker alone is not a team (a selected lord read 2 while his allies
    // read 1 and enemies read 4).
    CHECK_EQ(units::side_for_group(0, 2), units::kSidePlayer);
    CHECK_EQ(units::side_for_group(1, 2), units::kSideEnemy);
    CHECK_EQ(units::side_for_group(3, 2), units::kSideAlly);
    CHECK_EQ(units::side_for_group(3, 7), units::kSideAlly);
    // The numbers and labels the launcher's classify_side / side_label and the shared units file use.
    CHECK_EQ(units::kSideUnknown, 0u);
    CHECK_EQ(units::kSidePlayer, 1u);
    CHECK_EQ(units::kSideEnemy, 2u);
    CHECK_EQ(units::kSideAlly, 3u);
    CHECK_EQ(units::kSideNeutral, 4u);
    CHECK(std::strcmp(units::side_name(units::kSidePlayer), "Player") == 0);
    CHECK(std::strcmp(units::side_name(units::kSideEnemy), "Enemy") == 0);
    CHECK(std::strcmp(units::side_name(units::kSideAlly), "Ally") == 0);
    CHECK(std::strcmp(units::side_name(units::kSideNeutral), "Neutral") == 0);
    CHECK(std::strcmp(units::side_name(units::kSideUnknown), "") == 0);
}

NXTEST(a_reused_address_drops_the_old_owners_formula_max_hp) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("formula");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    const uint64_t group = object_at(0x8000);
    const uint64_t object = object_at(0x1000);
    put_u64(group, object);
    put_u64(group + 8, object);
    // A title-screen roster unit at this address: 53 HP, identity base HP 50 + gained 0 = 50; the save does not name pid 99.
    make_unit(object, group, 0, object_at(0x9000), object_at(0x9100), 99, 53, 43, 4256, 2);
    put_u16(object_at(0x9000) + units::kBaseHp, 50);
    units::clear();
    units::note_unit(object, 0x1213ab8);
    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].formula_max_hp, 50u);
    CHECK_EQ(rows[0].max_hp, 53u);
    CHECK_EQ(rows[0].group, group);

    // The map deploys Theodora into the same address, now in another list: 34 HP, base 30 + gained 4 = 34. The old owner's formula
    // (50) must not raise her maximum: the once-a-second refresh takes the formula of the record it reads now and the new owner's
    // own list group. The test heap has no live roster or group table index, so her side stays unknown, never the old owner's.
    const uint64_t new_group = object_at(0x8400);
    put_u64(new_group, object);
    put_u64(new_group + 8, object);
    make_unit(object, new_group, 0, object_at(0x9000), object_at(0x9100), 42, 34, 6, 527, 1);
    put_u16(object_at(0x9000) + units::kBaseHp, 30);
    put_u16(object + units::kGainedHp, 4);
    std::this_thread::sleep_for(std::chrono::milliseconds(1100));   // tick_switches refreshes rows at most once a second
    units::tick_switches();
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].pid, 42u);
    CHECK_EQ(rows[0].hp, 34u);
    CHECK_EQ(rows[0].formula_max_hp, 34u);
    CHECK_EQ(rows[0].max_hp, 34u);
    CHECK_EQ(rows[0].group, new_group);
    CHECK_EQ(rows[0].side, units::kSideUnknown);
    CHECK(std::strstr(rows[0].name, "Theodora") != nullptr);
    // The shared file the launcher and F1 read carries 34 as the maximum HP, not 50.
    std::string shared;
    {
        std::ifstream f(dir / "cheats" / "units.txt");
        std::string line;
        while (std::getline(f, line)) shared += line + "\n";
    }
    CHECK(shared.find(" 34 34 6 527 ") != std::string::npos);

    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(custom_values_check_bounds_and_write_every_copy_of_a_person) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("custom");
    const uint64_t group = object_at(0x8000);
    const uint64_t a = object_at(0x1000);
    const uint64_t b = object_at(0x2000);
    const uint64_t c = object_at(0x3000);
    put_u64(group, a);
    put_u64(group + 8, c);
    make_unit(a, group, b, object_at(0x9000), object_at(0x9100), 42, 30, 6, 527, 1);
    make_unit(b, group, c, object_at(0x9200), object_at(0x9300), 42, 25, 6, 527, 1);
    // A same-list lookalike whose identity is zero. Shape checks accept it because its HP and level are above the
    // placeholder threshold, so the copy-write path must refuse it by identity even though it shares the group.
    make_unit(c, group, 0, object_at(0x9400), object_at(0x9500), 0, 20, 4, 300, 3);
    units::clear();
    // A heap walk keeps both copies of the same person; the hook dedupes offers, so the scan gives the table the copy pair.
    CHECK(units::rescan());
    wait_scan();
    units::Row rows[units::kMax];
    CHECK_EQ(units::list(rows, units::kMax), size_t(3));
    std::string err;

    CHECK(units::set_hp(a + units::kRecord, 777, &err));
    CHECK_EQ(get_u32(a + units::kRecord + units::kHp), 777u);
    CHECK_EQ(get_u32(b + units::kRecord + units::kHp), 777u);
    CHECK_EQ(get_u32(c + units::kRecord + units::kHp), 20u);   // zero identity is never written
    CHECK(!units::set_hp(c + units::kRecord, 50, &err));
    CHECK(err.find("identity") != std::string::npos);
    // Corrupt one kept copy's identity after the table was built: the action must skip that copy, not write a record
    // whose person id no longer matches the source.
    put_u32(object_at(0x9200), 0);
    CHECK(units::set_hp(a + units::kRecord, 555, &err));
    CHECK_EQ(get_u32(a + units::kRecord + units::kHp), 555u);
    CHECK_EQ(get_u32(b + units::kRecord + units::kHp), 777u);
    CHECK_EQ(get_u32(c + units::kRecord + units::kHp), 20u);
    put_u32(object_at(0x9200), 42);
    CHECK(!units::set_hp(a + units::kRecord, 1000, &err));
    CHECK(err.find("999") != std::string::npos);

    CHECK(units::set_level(a + units::kRecord, 12, 34, &err));
    CHECK_EQ(get_u8(a + units::kRecord + units::kLevel), 12u);
    CHECK_EQ(get_u8(b + units::kRecord + units::kLevel), 12u);
    CHECK_EQ(get_u32(a + units::kRecord + units::kExp), 1134u);
    CHECK_EQ(get_u32(b + units::kRecord + units::kExp), 1134u);
    CHECK_EQ(get_u8(c + units::kRecord + units::kLevel), 4u);
    CHECK_EQ(get_u32(c + units::kRecord + units::kExp), 300u);
    CHECK(!units::set_level(c + units::kRecord, 5, 0, &err));
    CHECK(!units::set_level(a + units::kRecord, 0, 0, &err));
    CHECK(!units::set_level(a + units::kRecord, 100, 0, &err));
    CHECK(!units::set_level(a + units::kRecord, 5, 100, &err));
    CHECK_EQ(get_u8(a + units::kRecord + units::kLevel), 12u);

    CHECK(units::set_exp(b + units::kRecord, 99, &err));
    CHECK_EQ(get_u32(a + units::kRecord + units::kExp), 1199u);
    CHECK_EQ(get_u32(b + units::kRecord + units::kExp), 1199u);
    CHECK_EQ(get_u32(c + units::kRecord + units::kExp), 300u);
    CHECK(!units::set_exp(a + units::kRecord, 100, &err));
    CHECK(!units::set_hp(0, 1, &err));

    // The one-shot LevelUp action also writes both copies, using the same identity check.
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(3));
    CHECK(units::apply(0, units::UnitAction::LevelUp, &err));
    CHECK_EQ(get_u8(a + units::kRecord + units::kLevel), 13u);
    CHECK_EQ(get_u8(b + units::kRecord + units::kLevel), 13u);
    CHECK_EQ(get_u32(a + units::kRecord + units::kExp), 1200u);
    CHECK_EQ(get_u32(b + units::kRecord + units::kExp), 1200u);
    CHECK_EQ(get_u8(c + units::kRecord + units::kLevel), 4u);
    CHECK_EQ(get_u32(c + units::kRecord + units::kExp), 300u);
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(record_copy_hook_copy_leaves_one_live_theodora_row) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("copyhook");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    const uint64_t group = object_at(0x8000);
    const uint64_t live = object_at(0x1000);
    const uint64_t copy = object_at(0x2000);
    put_u64(group, live);
    put_u64(group + 8, live);
    make_unit(live, group, 0, object_at(0x9000), object_at(0x9100), 42, 34, 6, 527, 1);
    // The record-copy destination: same person id and a valid block/identity, but in no group list.
    make_unit(copy, 0, 0, object_at(0x9200), object_at(0x9300), 42, 34, 6, 527, 1);
    units::Row rows[units::kMax];

    // The hook offers the temporary copy first, then the live party unit.
    units::clear();
    units::note_unit(copy, 0x1213ab8);
    units::note_unit(live, 0x1213ab8);
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live + units::kRecord);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK(std::strstr(rows[0].name, "Theodora") != nullptr);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    // The live unit is offered first; the later copy must not join the table.
    units::clear();
    units::note_unit(live, 0x1213ab8);
    units::note_unit(copy, 0x1213ab8);
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live + units::kRecord);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    // A heap scan that sees both objects keeps both rows in the table; F1's live list and units.txt keep only the live one.
    units::clear();
    CHECK(units::rescan());
    wait_scan();
    CHECK_EQ(units::list(rows, units::kMax), size_t(2));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live + units::kRecord);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    // A stale copy row in units.txt does not enter the table or F1, and shared_push leaves one row in the file.
    units::clear();
    const uint32_t self = nxrt::platform::process_id();
    {
        std::ofstream f(dir / "cheats" / "units.txt", std::ios::trunc);
        f << "# unit file\npid " << self << "\n";
        f << "0x" << std::hex << (live + units::kRecord) << " 34 34 6 527 0 0 " << std::dec << 42u << "\n";
        f << "0x" << std::hex << (copy + units::kRecord) << " 34 34 6 527 0 0 " << std::dec << 42u << "\n";
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(300));   // shared_pull reads at most four times a second
    units::shared_pull();
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live + units::kRecord);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(live_manager_roster_dedupes_stale_copy_rows) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, 0x120000));
    const fs::path dir = make_dir("roster");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");

    constexpr uint64_t kManagerGlobal = 0x7100000000ull + 0x220a350ull;
    const uint64_t manager_page = kManagerGlobal & ~uint64_t(0xffff);
    CHECK(mem::reserve_fixed(manager_page, 0x10000, "units-test-manager"));
    CHECK(mem::commit(manager_page, 0x10000));
    const uint64_t manager = object_at(0x70000);
    const uint64_t pool = object_at(0x80000);
    const uint64_t table = pool + 0x87be0;
    const uint64_t live = pool;
    const uint64_t copy = object_at(0x2000);
    const uint64_t copy2 = object_at(0x3000);
    put_u64(kManagerGlobal, manager);
    put_u64(manager + 0x38, pool);
    put_u64(table, live);
    put_u64(table + 8, live);
    put_u64(table + 16, 0);
    make_unit(live, table, 0, object_at(0x110000), object_at(0x111000), 42, 34, 6, 527, 1);
    make_unit(copy, 0, 0, object_at(0x9000), object_at(0x9100), 42, 34, 6, 527, 1);
    make_unit(copy2, 0, 0, object_at(0x9200), object_at(0x9300), 42, 34, 6, 527, 1);
    const uint64_t live_record = live + units::kRecord;
    const uint32_t self = nxrt::platform::process_id();
    units::Row rows[units::kMax];

    // The manager's live roster is authoritative: a hook copy offered first resolves to the live group-list row.
    units::clear();
    units::note_unit(copy, 0x1213ab8);
    units::note_unit(live, 0x1213ab8);
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK_EQ(rows[0].group, table);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));
    CHECK_EQ(count_pid_record_rows(dir, 42, live_record), size_t(1));

    // Stale copies listed before the live row in units.txt collapse to the single live row, not duplicate live rows.
    units::clear();
    write_shared_file(dir, self, 42, {copy + units::kRecord, copy2 + units::kRecord, live_record});
    std::this_thread::sleep_for(std::chrono::milliseconds(300));   // shared_pull reads at most four times a second
    units::shared_pull();
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));
    CHECK_EQ(count_pid_record_rows(dir, 42, live_record), size_t(1));

    // A lone stale row in units.txt is replaced by the live manager row.
    units::clear();
    write_shared_file(dir, self, 42, {copy + units::kRecord});
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    units::shared_pull();
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    // A live row followed by stale copies in units.txt keeps one live row.
    units::clear();
    write_shared_file(dir, self, 42, {live_record, copy + units::kRecord, copy2 + units::kRecord});
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    units::shared_pull();
    CHECK_EQ(units::list(rows, units::kMax), size_t(1));
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, live_record);
    CHECK(units::shared_push());
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));

    // shared_push's three-way merge drops a stale copy the latest file still carries.
    units::clear();
    units::note_unit(live, 0x1213ab8);
    write_shared_file(dir, self, 42, {live_record, copy + units::kRecord});
    CHECK(units::set_switch(live_record, units::InfiniteHp, true));
    CHECK_EQ(count_pid_rows(dir, 42), size_t(1));
    CHECK_EQ(count_pid_record_rows(dir, 42, live_record), size_t(1));
    CHECK(units::set_switch(live_record, units::InfiniteHp, false));

    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::release_fixed(manager_page);
    mem::shutdown();
}

NXTEST(dropped_rows_trigger_a_rescan_and_saved_switch_reaches_the_new_record) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("dropped");
    write_meta(dir, "# person-id max-hp name\n0x2a 34 Theodora\n");
    const uint64_t old_group = object_at(0x8000);
    const uint64_t new_group = object_at(0x8400);
    const uint64_t old = object_at(0x1000);
    const uint64_t next = object_at(0x2000);
    put_u64(old_group, old);
    put_u64(old_group + 8, old);
    make_unit(old, old_group, 0, object_at(0x9000), object_at(0x9100), 42, 30, 6, 527, 1);
    units::clear();
    units::note_unit(old, 0x1213ab8);
    CHECK(units::set_switch(old + units::kRecord, units::InfiniteHp, true));
    units::tick_switches();
    CHECK_EQ(get_u32(old + units::kRecord + units::kHp), units::kInfiniteHp);

    // A map change frees the old object and builds the same person at a new address; no hook offer arrives.
    std::memset(reinterpret_cast<void*>(old), 0, 0x40);
    put_u64(new_group, next);
    put_u64(new_group + 8, next);
    make_unit(next, new_group, 0, object_at(0x9200), object_at(0x9300), 42, 30, 6, 527, 1);
    units::Row rows[units::kMax];
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(0));   // sets g_dropped
    units::tick_switches();
    wait_scan();
    CHECK_EQ(units::list_live(rows, units::kMax), size_t(1));
    CHECK_EQ(rows[0].record, next + units::kRecord);
    CHECK_EQ(rows[0].pid, 42u);
    CHECK(rows[0].infinite_hp);
    units::tick_switches();
    CHECK_EQ(get_u32(next + units::kRecord + units::kHp), units::kInfiniteHp);
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(suspension_is_read_from_its_own_run_file) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("suspend");
    const uint32_t own = nxrt::platform::process_id();
    units::set_suspended(false);
    CHECK(!units::suspended());
    units::set_suspended(true);
    CHECK(units::suspended());
    {
        std::ifstream f(dir / "cheats" / "suspend.txt");
        const std::string text((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
        CHECK(text.find("pid " + std::to_string(own)) != std::string::npos);
        CHECK(text.find("suspended 1") != std::string::npos);
    }
    units::set_suspended(false);
    CHECK(!units::suspended());

    // The launcher writes the file: its suspension is picked up by the engine's shared poll for this pid only.
    const fs::path sp = dir / "cheats" / "suspend.txt";
    {
        std::ofstream f(sp);
        f << "pid " << own << "\nsuspended 1\n";
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    units::shared_pull();
    CHECK(units::suspended());
    {
        std::ofstream f(sp);
        f << "pid " << (own + 1) << "\nsuspended 1\n";
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    units::shared_pull();
    CHECK(!units::suspended());
    std::error_code ec;
    fs::remove(sp, ec);
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    units::shared_pull();
    CHECK(!units::suspended());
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

NXTEST(concurrent_config_saves_keep_the_launcher_entry) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("cfgmerge");
    const uint64_t group = object_at(0x8400);
    const uint64_t object = object_at(0x1000);
    put_u64(group, object);
    put_u64(group + 8, object);
    make_unit(object, group, 0, object_at(0x9400), object_at(0x9500), 42, 30, 6, 527, 1);
    units::clear();
    units::note_unit(object, 0x1213ab8);
    const uint64_t record = object + units::kRecord;

    CHECK(units::set_switch(record, units::InfiniteHp, true));
    // The launcher saves another person while this engine still has the old table in memory.
    {
        std::ofstream cf(dir / "cheats" / "unit-config.txt", std::ios::binary | std::ios::trunc);
        cf << "# EmblemWeave saved unit switches, keyed by the game's person id.\n# person-id infinite-hp quick-exp\n";
        cf << "0x0000002a 1 0\n0x0000002b 0 1\n";
    }
    // The engine turns its own switch off: the newest file is merged, so the launcher's entry is kept.
    CHECK(units::set_switch(record, units::InfiniteHp, false));
    std::ifstream cf(dir / "cheats" / "unit-config.txt");
    const std::string text((std::istreambuf_iterator<char>(cf)), std::istreambuf_iterator<char>());
    CHECK(text.find("0x0000002b 0 1") != std::string::npos);
    CHECK(text.find("0x0000002a") == std::string::npos);
    cf.close();
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

NXTEST(shared_push_keeps_the_launcher_row_and_saved_switch) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("pushmerge");
    const uint64_t group = object_at(0x8800);
    const uint64_t object = object_at(0x3400);
    put_u64(group, object);
    put_u64(group + 8, object);
    make_unit(object, group, 0, object_at(0x9800), object_at(0x9900), 44, 30, 6, 527, 1);
    units::clear();
    units::note_unit(object, 0x1213ab8);
    const uint64_t record = object + units::kRecord;

    CHECK(units::set_switch(record, units::InfiniteHp, true));
    const uint64_t other_record = object_at(0x4400) + units::kRecord;
    const uint32_t self = nxrt::platform::process_id();
    // The launcher adds another person's row and saved switch while the engine baseline holds only its own unit.
    {
        std::ofstream cf(dir / "cheats" / "unit-config.txt", std::ios::binary | std::ios::trunc);
        cf << "# EmblemWeave saved unit switches, keyed by the game's person id.\n# person-id infinite-hp quick-exp\n";
        cf << "0x0000002c 1 0\n0x0000002d 0 1\n";
    }
    {
        std::ofstream uf(dir / "cheats" / "units.txt", std::ios::binary | std::ios::trunc);
        uf << "# EmblemWeave unit cheats. The launcher and the engine both read and write this file.\n";
        uf << "pid " << self << "\n";
        char line[192] = {};
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d %u\n", static_cast<unsigned long long>(record), 30u, 34u, 6u,
                      527u, 1, 0, 44u);
        uf << line;
        std::snprintf(line, sizeof line, "0x%llx %u %u %u %u %d %d %u\n", static_cast<unsigned long long>(other_record), 25u, 30u,
                      5u, 415u, 0, 1, 45u);
        uf << line;
    }
    // Turning on the engine unit's other switch writes the shared file. The launcher row and switch must survive.
    CHECK(units::set_switch(record, units::QuickLevel, true));
    std::ifstream uf(dir / "cheats" / "units.txt");
    const std::string shared((std::istreambuf_iterator<char>(uf)), std::istreambuf_iterator<char>());
    CHECK(shared.find(" 1 1 44") != std::string::npos);
    CHECK(shared.find(" 0 1 45") != std::string::npos);
    std::ifstream cf(dir / "cheats" / "unit-config.txt");
    const std::string config((std::istreambuf_iterator<char>(cf)), std::istreambuf_iterator<char>());
    CHECK(config.find("0x0000002c 1 1") != std::string::npos);
    CHECK(config.find("0x0000002d 0 1") != std::string::npos);
    uf.close();
    cf.close();
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}

// Child of concurrent_switches_across_processes_keep_every_person_and_switch: rebuilds the same fake units, waits for the
// parent's go marker, then toggles its own switches while the parent toggles others. On Windows this runs the LockFileEx
// and MoveFileExW branch; on POSIX it runs the flock and rename branch.
NXTEST_CHILD(units_process_merge_child) {
    const char* ini = std::getenv(kProcessMergeEnv);
    if (!ini || !*ini) return 2;
    const fs::path dir = fs::path(ini).parent_path();
    mem::shutdown();
    if (!mem::init() || !mem::heap_create(kHeapReserve) || !mem::heap_commit(0, kCommit)) return 3;
    if (!nxrt::config_load_file(ini)) return 4;
    setup_process_merge_units();
    {
        std::ofstream ready(dir / "child.ready", std::ios::binary | std::ios::trunc);
        ready << "ready";
        ready.close();
        if (!ready) return 5;
    }
    const fs::path go = dir / "child.go";
    for (int waited = 0; waited < 10000 && !fs::exists(go); ++waited)
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    if (!fs::exists(go)) return 6;
    const uint64_t a_record = object_at(0x1800) + units::kRecord;
    const uint64_t b_record = object_at(0x2800) + units::kRecord;
    for (int i = 0; i < 31; ++i) {   // odd count: ends on the alternating true state checked below
        const bool on = (i & 1) == 0;
        if (!units::set_switch(a_record, units::QuickLevel, on)) return 7;
        if (!units::set_switch(b_record, units::InfiniteHp, on)) return 8;
    }
    return 0;
}

NXTEST(concurrent_switches_across_processes_keep_every_person_and_switch) {
    mem::shutdown();
    CHECK(mem::init());
    CHECK(mem::heap_create(kHeapReserve));
    CHECK(mem::heap_commit(0, kCommit));
    const fs::path dir = make_dir("procmerge");
    setup_process_merge_units();
    const uint64_t a_record = object_at(0x1800) + units::kRecord;
    const fs::path ini = dir / "emblemweave.ini";

    CHECK(SetEnvironmentVariableA(kProcessMergeEnv, ini.string().c_str()));
    ChildProcess child{};
    const bool spawned = start_child_process("units_process_merge_child", &child);
    CHECK(spawned);
    SetEnvironmentVariableA(kProcessMergeEnv, nullptr);
    bool child_ready = false;
    if (spawned) {
        for (int waited = 0; waited < 10000; ++waited) {
            if (fs::exists(dir / "child.ready")) {
                child_ready = true;
                break;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
        CHECK(child_ready);
        std::ofstream go(dir / "child.go", std::ios::binary | std::ios::trunc);
        go << "go";
        go.close();
        CHECK(go.good());
    }
    bool parent_ok = false;
    int child_code = -1;
    if (spawned) {
        parent_ok = true;
        for (int i = 0; i < 31; ++i) {
            const bool on = (i & 1) == 0;
            if (!units::set_switch(a_record, units::InfiniteHp, on)) parent_ok = false;
        }
        child_code = wait_child_process(&child);
    }
    CHECK(parent_ok);
    CHECK_EQ(child_code, 0);

    std::ifstream cf(dir / "cheats" / "unit-config.txt");
    const std::string config((std::istreambuf_iterator<char>(cf)), std::istreambuf_iterator<char>());
    CHECK(config.find("0x00000034 1 1") != std::string::npos);
    CHECK(config.find("0x00000035 1 0") != std::string::npos);
    std::ifstream uf(dir / "cheats" / "units.txt");
    const std::string shared((std::istreambuf_iterator<char>(uf)), std::istreambuf_iterator<char>());
    CHECK(shared.find(" 1 1 52") != std::string::npos);
    CHECK(shared.find(" 1 0 53") != std::string::npos);
    CHECK(!fs::exists(dir / "cheats" / "unit-config.tmp"));
    CHECK(!fs::exists(dir / "cheats" / "units.tmp"));
    CHECK(fs::exists(dir / "cheats" / "unit-config.txt.lock"));
    CHECK(fs::exists(dir / "cheats" / "units.txt.lock"));
    cf.close();
    uf.close();
    units::clear();
    nxrt::config_clear();
    std::error_code ec;
    fs::remove_all(dir, ec);
    mem::shutdown();
}
