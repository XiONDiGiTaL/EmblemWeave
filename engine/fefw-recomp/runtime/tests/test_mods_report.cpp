// SPDX-License-Identifier: GPL-3.0-or-later
// The mods report (<log>.mods.json): the JSON a mod's row becomes, the status the launcher reads, escaping, and the file writer.
// The rows come from the loader (mods_dll.cpp); these tests build them directly, which is what the public struct is for.
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/services_api.h"
#include "test_framework.h"

#include "test_win32.h"

using namespace nxrt;

NXTEST_GROUP(mods_report)

namespace {

services::modapi::ModReportMeta meta() {
    services::modapi::ModReportMeta m;
    m.phase = "started";
    m.game = "fefw";
    m.dll_mods = true;
    m.sites_known = true;
    m.sites = 5441;
    m.api_version = 7;
    m.platform = "linux";
    m.notices = true;
    return m;
}

services::modapi::ModReportRow started_row() {
    services::modapi::ModReportRow r;
    r.folder = "Firebird's Weave - main";
    r.dll = r.folder + "/exefs/G0.dll";
    r.early_rc = 0;
    r.init_rc = 0;
    r.inline_hooks = 4;
    r.mid_hooks = 2;
    r.entry_hooks = 1;
    r.panels = 1;
    r.missing_sites = 0;
    return r;
}

std::string read_file(const std::filesystem::path& p) {
    std::ifstream in(p, std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
}

}  // namespace

NXTEST(a_started_mod_reports_its_hooks_panels_and_sites) {
    const std::string json = services::modapi::mods_report_json(meta(), {started_row()});
    CHECK(json.find("\"phase\":\"started\"") != std::string::npos);
    CHECK(json.find("\"game\":\"fefw\"") != std::string::npos);
    CHECK(json.find("\"dll_mods\":true") != std::string::npos);
    CHECK(json.find("\"sites_known\":true") != std::string::npos);
    CHECK(json.find("\"sites\":5441") != std::string::npos);
    CHECK(json.find("\"api_version\":7") != std::string::npos);
    CHECK(json.find("\"platform\":\"linux\"") != std::string::npos);
    CHECK(json.find("\"notices\":true") != std::string::npos);
    CHECK(json.find("\"folder\":\"Firebird's Weave - main\"") != std::string::npos);
    CHECK(json.find("\"dll\":\"Firebird's Weave - main/exefs/G0.dll\"") != std::string::npos);
    CHECK(json.find("\"status\":\"started\"") != std::string::npos);
    CHECK(json.find("\"early\":0") != std::string::npos);
    CHECK(json.find("\"init\":0") != std::string::npos);
    CHECK(json.find("\"hooks\":{\"inline\":4,\"midhook\":2,\"entryhook\":1}") != std::string::npos);
    CHECK(json.find("\"panels\":1") != std::string::npos);
    CHECK(json.find("\"missing_sites\":0") != std::string::npos);
}

NXTEST(a_mod_that_did_not_start_says_where_it_stopped) {
    services::modapi::ModReportRow load;
    load.folder = "Broken";
    load.dll = "Broken/exefs/Broken.dll";
    load.early_rc = 1;
    load.declined_at_load = true;
    load.missing_sites = -1;

    services::modapi::ModReportRow init;
    init.folder = "OldBuild";
    init.dll = "OldBuild/exefs/OldBuild.dll";
    init.early_rc = 0;
    init.init_rc = 3;
    init.missing_sites = -1;

    services::modapi::ModReportRow waiting;   // nxmod_init has not run: the report written at load
    waiting.folder = "Later";
    waiting.dll = "Later/exefs/Later.dll";
    waiting.missing_sites = 2;

    const std::string json = services::modapi::mods_report_json(meta(), {load, init, waiting});
    CHECK(json.find("\"status\":\"declined-at-load\",\"early\":1") != std::string::npos);
    CHECK(json.find("\"status\":\"declined\",\"early\":0,\"init\":3") != std::string::npos);
    CHECK(json.find("\"status\":\"waiting\",\"early\":null,\"init\":null") != std::string::npos);
    CHECK(json.find("\"missing_sites\":2") != std::string::npos);
}

NXTEST(the_meta_records_the_api_capabilities_the_run_offered) {
    services::modapi::ModReportMeta m = meta();
    m.notices = false;
    m.platform = "windows";
    m.api_version = 6;
    const std::string json = services::modapi::mods_report_json(m, {});
    CHECK(json.find("\"api_version\":6") != std::string::npos);
    CHECK(json.find("\"platform\":\"windows\"") != std::string::npos);
    CHECK(json.find("\"notices\":false") != std::string::npos);
}

NXTEST(a_quote_or_backslash_in_a_name_stays_inside_its_string) {
    services::modapi::ModReportRow r = started_row();
    r.folder = "Bob \"the\" Mod\\x";
    const std::string json = services::modapi::mods_report_json(meta(), {r});
    CHECK(json.find("\"folder\":\"Bob \\\"the\\\" Mod\\\\x\"") != std::string::npos);
    // One mod, one object: the escaped quotes did not end the string early.
    CHECK(json.find("\"status\":\"started\"") != std::string::npos);
}

NXTEST(the_report_file_is_written_where_it_is_asked_for) {
    const std::filesystem::path path = std::filesystem::temp_directory_path() /
                                       ("nxrt-mods-report-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())) + ".json");
    std::error_code ec;
    std::filesystem::remove(path, ec);
    REQUIRE(services::modapi::mods_report_file(path.string(), meta(), {started_row()}));
    const std::string text = read_file(path);
    std::filesystem::remove(path, ec);
    CHECK(!text.empty());
    CHECK(text.find("\"mods\":[{\"folder\":\"Firebird's Weave - main\"") != std::string::npos);
    CHECK(text.back() == '\n');
}

NXTEST(the_report_sits_beside_the_log_with_its_own_extension) {
    const std::filesystem::path log = std::filesystem::temp_directory_path() /
                                     ("nxrt-mods-log-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())) + ".log");
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    log_init(o);
    const std::string want = (log.parent_path() / (log.stem().string() + ".mods.json")).string();
    const std::string got = services::modapi::mods_report_path();
    log_shutdown();
    CHECK_EQ(got, want);   // same folder, same name, .mods.json: the file a reader of fefw.log finds beside it
}

// Issue #151: a code mod nested below the mods folder is reported under its whole folder path, the name the Mods page
// matches the row to. A folder cut at the first '/' ("contents") never matched, so the page showed no last-run status.
NXTEST(a_nested_mods_report_row_names_its_whole_folder) {
#ifdef NXRT_TEST_MOD_PATH
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
                                       ("nxrt-mods-nested-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::error_code ec;
    std::filesystem::remove_all(root, ec);
#ifdef _WIN32
    const std::string ext = ".dll";
#else
    const std::string ext = ".so";
#endif
    const std::filesystem::path mod = root / "mods" / "contents" / "Extra" / "Nested Mod";
    std::filesystem::create_directories(mod / "exefs", ec);
    REQUIRE(!ec);
    std::filesystem::copy_file(std::filesystem::path(std::string(NXRT_TEST_MOD_PATH)), mod / "exefs" / ("Nested" + ext),
                               std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);
    LogOptions o;
    const std::string log_text = (root / "fefw.log").string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const std::string report = read_file(services::modapi::mods_report_path());
    config_set("fs", "mods", saved.c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    log_shutdown();
    std::filesystem::remove_all(root, ec);
    CHECK(report.find("\"folder\":\"contents/Extra/Nested Mod\"") != std::string::npos);
    CHECK(report.find("\"dll\":\"contents/Extra/Nested Mod/Nested" + ext + "\"") != std::string::npos);
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}

NXTEST(a_dll_that_did_not_load_is_a_row_with_its_reason) {
    services::modapi::ModReportRow r;
    r.folder = "Broken";
    r.dll = "Broken/exefs/Broken.dll";
    r.error = "no nxmod_init export";
    const std::string json = services::modapi::mods_report_json(meta(), {r});
    CHECK(json.find("\"status\":\"failed\"") != std::string::npos);
    CHECK(json.find("\"error\":\"no nxmod_init export\"") != std::string::npos);
}
