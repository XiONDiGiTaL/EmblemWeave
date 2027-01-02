// SPDX-License-Identifier: GPL-3.0-or-later
// The mods report (<log>.mods.json): the JSON a mod's row becomes, the status the launcher reads, escaping, and the file writer.
// The rows come from the loader (mods_dll.cpp); these tests build them directly, which is what the public struct is for.
#include <cstdio>
#include <cstring>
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
    m.game = "fortunesweave";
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
    CHECK(json.find("\"game\":\"fortunesweave\"") != std::string::npos);
    CHECK(json.find("\"dll_mods\":true") != std::string::npos);
    CHECK(json.find("\"sites_known\":true") != std::string::npos);
    CHECK(json.find("\"sites\":5441") != std::string::npos);
    CHECK(json.find("\"api_version\":7") != std::string::npos);
    CHECK(json.find("\"platform\":\"linux\"") != std::string::npos);
    CHECK(json.find("\"notices\":true") != std::string::npos);
    CHECK(json.find("\"folder\":\"Firebird's Weave - main\"") != std::string::npos);
    CHECK(json.find("\"dll\":\"Firebird's Weave - main/exefs/G0.dll\"") != std::string::npos);
    CHECK(json.find("\"status\":\"started\"") != std::string::npos);
    CHECK(json.find("\"state\":\"operational\"") != std::string::npos);
    CHECK(json.find("\"early\":0") != std::string::npos);
    CHECK(json.find("\"init\":0") != std::string::npos);
    CHECK(json.find("\"hooks\":{\"inline\":4,\"midhook\":2,\"entryhook\":1}") != std::string::npos);
    CHECK(json.find("\"hooks_missing\":0") != std::string::npos);
    CHECK(json.find("\"panels\":1") != std::string::npos);
    CHECK(json.find("\"edits\":0") != std::string::npos);
    CHECK(json.find("\"frames\":0") != std::string::npos);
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
    CHECK_EQ(got, want);   // same folder, same name, .mods.json: the file a reader of weavecore.log finds beside it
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
    const std::string log_text = (root / "weavecore.log").string();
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
    CHECK(json.find("\"state\":\"failed\"") != std::string::npos);
    CHECK(json.find("\"error\":\"no nxmod_init export\"") != std::string::npos);
}

// The state separates initialized (nxmod_init returned 0, no live effect seen) from operational (a runnable hook, panel, file edit
// or frame callback), and a hook registration whose site this build lacks is not counted as live.
NXTEST(the_state_separates_initialized_from_operational) {
    services::modapi::ModReportRow quiet = started_row();
    quiet.inline_hooks = 0;
    quiet.mid_hooks = 0;
    quiet.entry_hooks = 0;
    quiet.panels = 0;
    std::string json = services::modapi::mods_report_json(meta(), {quiet});
    CHECK(json.find("\"status\":\"started\"") != std::string::npos);
    CHECK(json.find("\"init\":0,\"state\":\"initialized\"") != std::string::npos);

    services::modapi::ModReportRow all_missing = quiet;
    all_missing.inline_hooks = 2;
    all_missing.hooks_missing = 2;
    json = services::modapi::mods_report_json(meta(), {all_missing});
    CHECK(json.find("\"state\":\"initialized\"") != std::string::npos);
    CHECK(json.find("\"hooks_missing\":2") != std::string::npos);

    services::modapi::ModReportRow hooks = quiet;
    hooks.mid_hooks = 2;
    hooks.hooks_missing = 1;   // one runnable site remains
    CHECK(services::modapi::mods_report_json(meta(), {hooks}).find("\"state\":\"operational\"") != std::string::npos);

    // A missing count larger than the registered hooks (a mod from an older/buggy counter) must not make live negative.
    services::modapi::ModReportRow over = quiet;
    over.inline_hooks = 1;
    over.hooks_missing = 2;
    CHECK(services::modapi::mods_report_json(meta(), {over}).find("\"state\":\"initialized\"") != std::string::npos);

    services::modapi::ModReportRow edit = quiet;
    edit.edits = 1;
    CHECK(services::modapi::mods_report_json(meta(), {edit}).find("\"state\":\"operational\"") != std::string::npos);

    services::modapi::ModReportRow frame = quiet;
    frame.frames = 1;
    CHECK(services::modapi::mods_report_json(meta(), {frame}).find("\"state\":\"operational\"") != std::string::npos);

    services::modapi::ModReportRow panel = quiet;
    panel.panels = 1;
    CHECK(services::modapi::mods_report_json(meta(), {panel}).find("\"state\":\"operational\"") != std::string::npos);

    services::modapi::ModReportRow declined;
    declined.folder = "Old";
    declined.dll = "Old/exefs/Old.dll";
    declined.early_rc = 0;
    declined.init_rc = 3;
    declined.declined = true;
    declined.decline_reason = "nxmod_init returned 3";
    json = services::modapi::mods_report_json(meta(), {declined});
    CHECK(json.find("\"status\":\"declined\"") != std::string::npos);
    CHECK(json.find("\"state\":\"declined\"") != std::string::npos);
    CHECK(json.find("\"declined_reason\":\"nxmod_init returned 3\"") != std::string::npos);

    // A mod whose required provider did not start is declined at the first frame boundary, before its own nxmod_init; it is not
    // waiting and not declined-at-load.
    services::modapi::ModReportRow stopped;
    stopped.folder = "Dependent";
    stopped.dll = "Dependent/exefs/Dependent.dll";
    stopped.early_rc = 0;
    stopped.declined = true;
    stopped.decline_reason = "requires fixture.broken >= 1 (provider did not start: nxmod_init returned 9)";
    json = services::modapi::mods_report_json(meta(), {stopped});
    CHECK(json.find("\"status\":\"declined\"") != std::string::npos);
    CHECK(json.find("\"state\":\"declined\"") != std::string::npos);
    CHECK(json.find("provider did not start: nxmod_init returned 9") != std::string::npos);

    // nxmod_init can return a negative failure code; the mod still declined, it is not waiting for nxmod_init.
    services::modapi::ModReportRow negative;
    negative.folder = "Negative";
    negative.dll = "Negative/exefs/Negative.dll";
    negative.early_rc = 0;
    negative.init_rc = -2;
    negative.declined = true;
    negative.decline_reason = "nxmod_init returned -2";
    json = services::modapi::mods_report_json(meta(), {negative});
    CHECK(json.find("\"status\":\"declined\"") != std::string::npos);
    CHECK(json.find("\"state\":\"declined\"") != std::string::npos);
}

// The report lists every discovered mod folder with its enabled state, so a disabled folder is visibly discovered and skipped,
// not missing from the report or confused with a folder whose code failed to load.
NXTEST(the_report_lists_discovered_mods_with_enabled_state) {
    services::modapi::ModReportMeta m = meta();
    services::modapi::ModDiscovered on;
    on.folder = "On";
    on.enabled = true;
    on.has_romfs = true;
    on.validated = true;
    on.eligible = true;
    services::modapi::ModDiscovered off;
    off.folder = "_Off";
    off.enabled = false;
    off.has_romfs = true;
    off.has_code = true;
    m.discovered = {on, off};
    const std::string json = services::modapi::mods_report_json(m, {});
    const std::string first = "\"discovered\":[{\"folder\":\"On\",\"enabled\":true,\"has_romfs\":true,\"has_code\":false,\"validated\":true,\"eligible\":true,\"rejected\":false}";
    const std::string second = "{\"folder\":\"_Off\",\"enabled\":false,\"has_romfs\":true,\"has_code\":true,\"validated\":false,\"eligible\":false,\"rejected\":false}]";
    CHECK(json.find(first) != std::string::npos);
    CHECK(json.find(second) != std::string::npos);
    CHECK(json.find("\"mods\":[],\"discovered\":") != std::string::npos);
}

NXTEST(the_report_carries_game_identity_and_rejected_rows) {
    services::modapi::ModReportMeta m = meta();
    m.game_build = "nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
    m.game_version = "131072";
    m.game_build_source = "nso-header";
    services::modapi::ModReportRow rejected;
    rejected.folder = "BadApi";
    rejected.rejected = true;
    rejected.compatibility_errors = {"requires NxModApi nxmod:1-3; this runtime provides NxModApi 7"};
    const std::string json = services::modapi::mods_report_json(m, {rejected});
    CHECK(json.find("\"game_build\":\"nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\"") != std::string::npos);
    CHECK(json.find("\"game_version\":\"131072\"") != std::string::npos);
    CHECK(json.find("\"game_build_source\":\"nso-header\"") != std::string::npos);
    CHECK(json.find("\"status\":\"rejected\"") != std::string::npos);
    CHECK(json.find("\"rejected\":true") != std::string::npos);
    CHECK(json.find("\"state\":\"rejected\"") != std::string::npos);
    CHECK(json.find("requires NxModApi nxmod:1-3") != std::string::npos);
}

#ifdef _WIN32
namespace {

// A PE32+ image with one import descriptor: `dll` importing the named symbols. Enough for the import reader in mods_dll.cpp.
std::vector<uint8_t> pe_with_import(const std::string& dll, const std::vector<std::string>& symbols) {
    const size_t PE = 0x40, OPT = PE + 24, OPT_SIZE = 0xf0, SECTION = OPT + OPT_SIZE, RAW = 0x200, RDATA = 0x1000;
    std::vector<uint8_t> b(RAW + RDATA, 0);
    auto w16 = [&](size_t o, uint16_t v) { b[o] = static_cast<uint8_t>(v); b[o + 1] = static_cast<uint8_t>(v >> 8); };
    auto w32 = [&](size_t o, uint32_t v) {
        for (int i = 0; i < 4; ++i) b[o + static_cast<size_t>(i)] = static_cast<uint8_t>(v >> (8 * i));
    };
    b[0] = 'M';
    b[1] = 'Z';
    w32(0x3c, static_cast<uint32_t>(PE));
    b[PE] = 'P'; b[PE + 1] = 'E';
    w16(PE + 4, 0x8664);
    w16(PE + 6, 1);
    w16(PE + 20, static_cast<uint16_t>(OPT_SIZE));
    w16(PE + 22, 0x2022);
    w16(OPT, 0x20b);
    // Import directory: one descriptor plus the null terminator.
    w32(OPT + 112 + 8, 0x2000);
    w32(OPT + 112 + 12, 40);
    b[SECTION] = '.'; b[SECTION + 1] = 'r'; b[SECTION + 2] = 'd'; b[SECTION + 3] = 'a';
    b[SECTION + 4] = 't'; b[SECTION + 5] = 'a';
    w32(SECTION + 8, RDATA);
    w32(SECTION + 12, 0x2000);
    w32(SECTION + 16, RDATA);
    w32(SECTION + 20, static_cast<uint32_t>(RAW));
    const size_t thunk = 8;
    const auto rva = [&](size_t raw) { return static_cast<uint32_t>(0x2000 + (raw - RAW)); };
    const size_t ilt = RAW + 40;                            // ILT after the two descriptors, null-terminated
    const size_t dll_raw = ilt + (symbols.size() + 1) * thunk;
    size_t sym_raw = (dll_raw + dll.size() + 2) & ~size_t{1};
    w32(RAW + 12, rva(dll_raw));                            // Name
    w32(RAW + 0, rva(ilt));                                 // OriginalFirstThunk
    w32(RAW + 16, rva(ilt));                                // FirstThunk
    std::memcpy(&b[dll_raw], dll.data(), dll.size());
    for (size_t i = 0; i < symbols.size(); ++i) {
        w32(ilt + i * thunk, rva(sym_raw));
        b[sym_raw] = 0;
        b[sym_raw + 1] = 0;
        std::memcpy(&b[sym_raw + 2], symbols[i].data(), symbols[i].size());
        sym_raw += 2 + symbols[i].size() + 1;
        sym_raw = (sym_raw + 1) & ~size_t{1};
    }
    return b;
}

}  // namespace

// Windows error 126 and 127 do not name what is missing; the loader's message names the imported DLL or symbol from the PE import table.
NXTEST(windows_load_failure_names_the_missing_dll_or_symbol) {
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
                                       ("nxrt-load-diag-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::error_code ec;
    std::filesystem::create_directories(root, ec);
    REQUIRE(!ec);
    const std::filesystem::path missing_dll = root / "MissingImport.dll";
    {
        std::ofstream out(missing_dll, std::ios::binary | std::ios::trunc);
        const std::vector<uint8_t> pe = pe_with_import("weavecore_rt_test_absent_9f3c.dll", {"call_indirect"});
        out.write(reinterpret_cast<const char*>(pe.data()), static_cast<std::streamsize>(pe.size()));
    }
    const std::string dll_text = services::modapi::windows_load_failure_text_for_tests(missing_dll.string(), 126);
    CHECK(dll_text.find("Windows error 126") != std::string::npos);
    CHECK_MSG(dll_text.find("missing imported DLL weavecore_rt_test_absent_9f3c.dll") != std::string::npos, dll_text);

    const std::filesystem::path missing_symbol = root / "MissingSymbol.dll";
    {
        std::ofstream out(missing_symbol, std::ios::binary | std::ios::trunc);
        const std::vector<uint8_t> pe = pe_with_import("kernel32.dll", {"nxmod_symbol_that_does_not_exist"});
        out.write(reinterpret_cast<const char*>(pe.data()), static_cast<std::streamsize>(pe.size()));
    }
    const std::string symbol_text = services::modapi::windows_load_failure_text_for_tests(missing_symbol.string(), 127);
    CHECK(symbol_text.find("Windows error 127") != std::string::npos);
    CHECK_MSG(symbol_text.find("missing imported symbol 'nxmod_symbol_that_does_not_exist' from 'kernel32.dll'") != std::string::npos,
              symbol_text);
    std::filesystem::remove_all(root, ec);
}
#endif
