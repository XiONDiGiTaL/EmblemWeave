// SPDX-License-Identifier: GPL-3.0-or-later
// Test-support probe for apps/emblemweave/tests/shared_cheats_processes.rs.
// It is built as its own executable and is not linked into weavecore or weavecore.dll.
// It uses the runtime's production units.cpp shared-file owner against a
// launcher probe process on one sandboxed cheats folder.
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
#include <string>
#include <thread>

namespace {

namespace fs = std::filesystem;

fs::path path_from_utf8(const std::string& text) {
#if defined(__cpp_char8_t)
    return fs::path(std::u8string(reinterpret_cast<const char8_t*>(text.data()), text.size()));
#else
    return fs::u8path(text);
#endif
}

int run_probe(const char* ini_path, int rounds, const std::string& gate) {
    // Keep in sync with ew_shared_cheats_probe and tests/shared_cheats_processes.rs.
    constexpr uint64_t kObjectBase = 0x1000;
    constexpr uint64_t kObjectStride = 0x300;
    constexpr uint64_t kGroupBase = 0x20000;
    constexpr uint64_t kIdentityBase = 0x30000;
    constexpr uint64_t kIdentityStride = 0x40;
    constexpr uint32_t kPersonBase = 0x1000;
    if (!ini_path || !*ini_path || !nxrt::config_load_file(ini_path)) {
        std::fprintf(stderr, "weavecore-shared-cheats-probe: needs a readable --ini file\n");
        return 1;
    }
    if (rounds <= 0 || static_cast<size_t>(rounds) > nxrt::units::kMax) {
        std::fprintf(stderr, "weavecore-shared-cheats-probe: round count is out of range\n");
        return 1;
    }
    nxrt::mem::shutdown();
    if (!nxrt::mem::init() || !nxrt::mem::heap_create(16ull << 20) || !nxrt::mem::heap_commit(0, 0x40000)) {
        std::fprintf(stderr, "weavecore-shared-cheats-probe: could not create its test heap\n");
        return 1;
    }
    auto put_u16 = [](uint64_t addr, uint16_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); };
    auto put_u32 = [](uint64_t addr, uint32_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); };
    auto put_u64 = [](uint64_t addr, uint64_t v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); };
    // One valid unit object and identity record per round, each with a fresh
    // person id, matching runtime/tests/test_units.cpp's record shape.
    nxrt::units::clear();
    for (int i = 0; i < rounds; ++i) {
        const uint64_t object = nxrt::mem::kHeapBase + kObjectBase + static_cast<uint64_t>(i) * kObjectStride;
        const uint64_t group = nxrt::mem::kHeapBase + kGroupBase + static_cast<uint64_t>(i) * 0x10;
        const uint64_t identity = nxrt::mem::kHeapBase + kIdentityBase + static_cast<uint64_t>(i) * kIdentityStride;
        const uint64_t text = identity + 0x18;
        std::memset(reinterpret_cast<void*>(object), 0, 0x220);
        put_u64(group, object);
        put_u64(group + 8, object);
        put_u64(object, nxrt::mem::kMainBase);
        put_u64(object + 8, object);
        put_u64(object + nxrt::units::kIdentity, identity);
        put_u64(object + nxrt::units::kGroup, group);
        put_u64(object + nxrt::units::kNext, 0);
        const uint64_t record = object + nxrt::units::kRecord;
        put_u32(record + nxrt::units::kHp, 30);
        put_u32(record + nxrt::units::kExp, 527);
        put_u16(record + nxrt::units::kLevel, 6);
        put_u32(identity, kPersonBase + static_cast<uint32_t>(i));
        put_u64(identity + 8, text);
        put_u16(identity + 0x10, static_cast<uint16_t>(i + 1));
        std::memcpy(reinterpret_cast<void*>(text), "PID_probe", sizeof "PID_probe");
        nxrt::units::note_unit(object, 0x1213ab8);
    }
    if (nxrt::units::count() != static_cast<size_t>(rounds)) {
        std::fprintf(stderr, "weavecore-shared-cheats-probe: did not keep all %d test units\n", rounds);
        return 1;
    }

    auto write_marker = [](const fs::path& path, const char* what) {
        std::ofstream out(path, std::ios::binary | std::ios::trunc);
        out << "ready\n";
        if (!out) {
            std::fprintf(stderr, "weavecore-shared-cheats-probe: cannot write %s file %s\n", what, path.string().c_str());
            return false;
        }
        return true;
    };
    auto wait_marker = [](const fs::path& path, const char* what) {
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(30);
        std::error_code ec;
        while (!fs::exists(path, ec)) {
            if (std::chrono::steady_clock::now() >= deadline) {
                std::fprintf(stderr, "weavecore-shared-cheats-probe: timed out waiting for %s %s\n", what,
                             path.string().c_str());
                return false;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
        return true;
    };
    const fs::path gate_path = path_from_utf8(gate);
    fs::path ready_path = gate_path;
    ready_path += ".engine.ready";
    if (!write_marker(ready_path, "ready") || !wait_marker(gate_path, "start gate")) return 1;
    fs::path mid_path = gate_path;
    mid_path += ".engine.mid";
    fs::path other_mid = gate_path;
    other_mid += ".launcher.mid";
    for (int round = 0; round < rounds; ++round) {
        // Each round turns on quick-EXP for a fresh person id. The launcher
        // sets infinite-HP for the same person and adds its own fresh person in
        // parallel; neither side ever rewrites an older id, so a lost update
        // stays lost and the test can detect it.
        const uint64_t object = nxrt::mem::kHeapBase + kObjectBase + static_cast<uint64_t>(round) * kObjectStride;
        const uint64_t record = object + nxrt::units::kRecord;
        if (!nxrt::units::set_switch(record, nxrt::units::Switch::QuickLevel, true)) {
            std::fprintf(stderr, "weavecore-shared-cheats-probe: switch save failed at round %d\n", round);
            return 1;
        }
        nxrt::units::set_suspended((round % 2) == 1);
        // Meet the launcher halfway so the second half starts together and the
        // test can prove both write loops were active concurrently.
        if (round + 1 == rounds / 2) {
            if (!write_marker(mid_path, "midpoint") || !wait_marker(other_mid, "launcher midpoint")) return 1;
        }
    }
    nxrt::units::clear();
    nxrt::config_clear();
    nxrt::mem::shutdown();
    return 0;
}

}  // namespace

int main(int argc, char** argv) {
    const char* ini = nullptr;
    const char* gate = nullptr;
    long rounds = 0;
    for (int i = 1; i < argc; ++i) {
        auto arg = [&](const char* name) { return !std::strcmp(argv[i], name) && i + 1 < argc; };
        if (arg("--ini")) {
            ini = argv[++i];
        } else if (arg("--gate")) {
            gate = argv[++i];
        } else if (arg("--rounds")) {
            char* end = nullptr;
            rounds = std::strtol(argv[++i], &end, 10);
            if (rounds <= 0 || rounds > 100000 || (end && *end)) {
                std::fprintf(stderr, "weavecore-shared-cheats-probe: --rounds needs a positive number\n");
                return 2;
            }
        } else {
            std::fprintf(stderr, "weavecore-shared-cheats-probe: unknown argument %s\n", argv[i]);
            return 2;
        }
    }
    if (!ini || !*ini || !gate || !*gate || rounds <= 0) {
        std::fprintf(stderr, "weavecore-shared-cheats-probe: --ini PATH --rounds N --gate PATH are required\n");
        return 2;
    }
    return run_probe(ini, static_cast<int>(rounds), gate);
}
