// SPDX-License-Identifier: GPL-3.0-or-later
#include "test_framework.h"

#include "nxrt/cheats.h"
#include "nxrt/config.h"

#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>

NXTEST_GROUP(cheats)

namespace {
namespace fs = std::filesystem;
namespace cheats = nxrt::cheats;

void write_text(const fs::path& p, const std::string& text) {
    std::ofstream f(p, std::ios::binary);
    f << text;
}
}  // namespace

NXTEST(unit_state_files_are_not_loaded_as_cheat_codes) {
    const fs::path dir = fs::temp_directory_path() / ("nxrt-cheats-skip-" + std::to_string(static_cast<unsigned long>(std::rand())));
    std::error_code ec;
    fs::create_directories(dir / "cheats", ec);
    write_text(dir / "fefw.ini", "[fefw]\n");
    // The launcher and engine keep these three files beside the cheat codes. units-meta.txt holds hex ids and words, so without a
    // skip rule parse_file turns it into a pseudo-code and the page shows it as an unsupported code type.
    write_text(dir / "cheats" / "units.txt", "# shared unit switches\npid 1\n0x7800000000 10 10 5 4 0 0\n");
    write_text(dir / "cheats" / "units-meta.txt", "# person-id max-hp name\n0x29c382bc 48 Hong Hua\n");
    write_text(dir / "cheats" / "units-scan.txt", "scan\n");
    write_text(dir / "cheats" / "player.txt", "[Keep Unit Alive]\n04000000 00000000 00000001\n");

    const fs::path ini = dir / "fefw.ini";
    CHECK(nxrt::config_load_file(ini.string().c_str()));
    cheats::reload();
    const std::vector<cheats::Code> codes = cheats::codes();
    CHECK_EQ(codes.size(), size_t(1));
    if (!codes.empty()) {
        CHECK_EQ(codes[0].file, std::string("player.txt"));
        CHECK_EQ(codes[0].name, std::string("Keep Unit Alive"));
        CHECK(codes[0].unsupported.empty());
    }

    nxrt::config_clear();
    cheats::reload();
    fs::remove_all(dir, ec);
}
