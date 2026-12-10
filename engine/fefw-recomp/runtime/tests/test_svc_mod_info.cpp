// SPDX-License-Identifier: GPL-3.0-or-later
// The Mods tab's source links (src/services/mod_info.cpp): the address check, and where an installed mod's page comes from.
// The menu opens a browser with these addresses, and a mod's own `emblemweave.json` is data the menu does not control, so
// the allowlist is the security boundary this file covers.
#include <chrono>
#include <filesystem>
#include <fstream>
#include <string>

#include "nxrt/mod_info.h"
#include "test_framework.h"
NXTEST_GROUP(svc_mod_info)

namespace fs = std::filesystem;

namespace {

// A folder for one test, removed afterwards even when an assertion fails.
struct TempDir {
    fs::path path;
    TempDir() {
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        path = fs::temp_directory_path() / ("nxrt_mod_info_" + std::to_string(stamp));
        fs::create_directories(path);
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
};

void write_file(const fs::path& path, const std::string& text) {
    std::ofstream out(path, std::ios::binary);
    out << text;
}

}  // namespace

NXTEST(source_url_allows_only_https_gamebanana_and_github) {
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger"));
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com/XiONDiGiTaL/Trinity"));
    CHECK(nxrt::mod_info::allowed_source_url("https://gamebanana.com/mods/745342"));
    CHECK(nxrt::mod_info::allowed_source_url("https://www.gamebanana.com/mods/745342"));
    CHECK(nxrt::mod_info::allowed_source_url("https://GitHub.com/XiONDiGiTaL/Trinity"));   // the host is not case sensitive
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com:443/x/y"));
    CHECK(nxrt::mod_info::allowed_source_url("https://user@github.com/x/y"));
    // Anything that is not https on one of those two hosts is refused: a plain http link, another host, a host that only
    // starts with the name, user information that hides the real host, and a scheme that is not https at all.
    CHECK(!nxrt::mod_info::allowed_source_url("http://github.com/x/y"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://github.com.example/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://evil.example/github.com"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://github.com@evil.example/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://notgithub.com/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("file:///C:/Windows/System32/cmd.exe"));
    CHECK(!nxrt::mod_info::allowed_source_url("javascript:alert(1)"));
    CHECK(!nxrt::mod_info::allowed_source_url(""));
    CHECK(!nxrt::mod_info::allowed_source_url("https://"));
}

NXTEST(source_url_prefers_the_gamebanana_page_and_reads_a_mods_own_source) {
    // A GameBanana id always wins: the page is built from the id, never from the folder.
    CHECK_EQ(nxrt::mod_info::source_url("/nowhere", 745342), std::string("https://gamebanana.com/mods/745342"));
    // The Trinity bundle records its repository in its own emblemweave.json.
    TempDir trinity;
    write_file(trinity.path / "emblemweave.json", R"({"title":"Trinity Core","source":"https://github.com/XiONDiGiTaL/Trinity"})");
    CHECK_EQ(nxrt::mod_info::source_url(trinity.path.string(), 0), std::string("https://github.com/XiONDiGiTaL/Trinity"));
    // A record that points somewhere else gives no link, and the install itself is still usable.
    TempDir hostile;
    write_file(hostile.path / "emblemweave.json", R"({"title":"x","source":"https://evil.example/payload"})");
    CHECK(nxrt::mod_info::source_url(hostile.path.string(), 0).empty());
    // No record at all: UNBURGER is the one project named here, by the folder the launcher gives it.
    TempDir unburger;
    const fs::path folder = unburger.path / "UNBURGER";
    fs::create_directories(folder);
    CHECK_EQ(nxrt::mod_info::source_url(folder.string(), 0),
             std::string("https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger"));
    TempDir other;
    const fs::path other_folder = other.path / "Some Mod";
    fs::create_directories(other_folder);
    CHECK(nxrt::mod_info::source_url(other_folder.string(), 0).empty());
    CHECK(nxrt::mod_info::source_url("", 0).empty());
}
