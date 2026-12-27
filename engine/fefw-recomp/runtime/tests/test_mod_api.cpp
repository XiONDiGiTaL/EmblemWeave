// SPDX-License-Identifier: GPL-3.0-or-later
// NxModApi version 6: the appended get_interface member, its registry, and the layout every existing mod relies on.
// The fixture DLL (tests/mods/test_mod.cpp) is the other side of the boundary: a real mod binary built against this
// header, called with the same table load_dll_mods builds.
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>

#include "nxrt/config.h"
#include "nxrt/hooks.h"
#include "nxrt/log.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/platform.h"
#include "nxrt/services_api.h"
#include "test_framework.h"

#include "test_win32.h"

NXTEST_GROUP(mod_api)

namespace {

// The version-5 table: every member EmblemWeave exposed before v6, in the same order. These assertions are the
// compatibility test an existing mod binary relies on: version 6 appends one pointer and moves nothing.
struct NxModApiV5 {
    uint32_t version;
    uint32_t size;
    const char* game_id;
    uint64_t main_base;
    void (*log)(const NxModApi*, int, const char*);
    uint32_t (*hook_inline)(uint64_t, NxModInlineFn, void*);
    uint32_t (*hook_mid)(uint64_t, NxModSiteFn, void*);
    uint32_t (*hook_entry)(uint64_t, NxModSiteFn, void*);
    int (*hook_remove)(uint32_t);
    uint64_t (*call_guest)(Ctx*, uint64_t, const uint64_t*, int);
    int (*is_mapped)(uint64_t, uint64_t);
    void (*on_frame)(NxModFrameFn, void*);
    int (*is_function)(uint64_t);
    uint64_t (*make_function)(NxModFunctionFn, void*);
    int (*make_writable)(uint64_t, uint64_t);
    int (*edit_file)(const char*, NxModFileFn, void*);
    uint32_t (*mod_count)();
    const char* (*mod_folder)(uint32_t);
    int64_t (*read_file)(const char*, void*, uint64_t);
    int (*write_file)(const char*, const void*, uint64_t);
    int64_t (*zstd_decompress)(const void*, uint64_t, void*, uint64_t);
    int64_t (*zstd_compress)(const void*, uint64_t, void*, uint64_t, int);
    void* (*alloc)(uint64_t);
    void (*free_mem)(void*);
    int (*add_panel)(const char*, NxModPanelFn, void*);
    int (*panel_visible)();
};

#define SAME_OFFSET(field) static_assert(offsetof(NxModApi, field) == offsetof(NxModApiV5, field), #field " must not move")
SAME_OFFSET(version);
SAME_OFFSET(size);
SAME_OFFSET(game_id);
SAME_OFFSET(main_base);
SAME_OFFSET(log);
SAME_OFFSET(hook_inline);
SAME_OFFSET(hook_mid);
SAME_OFFSET(hook_entry);
SAME_OFFSET(hook_remove);
SAME_OFFSET(call_guest);
SAME_OFFSET(is_mapped);
SAME_OFFSET(on_frame);
SAME_OFFSET(is_function);
SAME_OFFSET(make_function);
SAME_OFFSET(make_writable);
SAME_OFFSET(edit_file);
SAME_OFFSET(mod_count);
SAME_OFFSET(mod_folder);
SAME_OFFSET(read_file);
SAME_OFFSET(write_file);
SAME_OFFSET(zstd_decompress);
SAME_OFFSET(zstd_compress);
SAME_OFFSET(alloc);
SAME_OFFSET(free_mem);
SAME_OFFSET(add_panel);
SAME_OFFSET(panel_visible);
#undef SAME_OFFSET

// The version-6 table: every member through get_interface. Version 7 appends
// notice and moves nothing an existing mod reads.
struct NxModApiV6 {
    NxModApiV5 v5;
    NxModGetInterfaceFn get_interface;
};
static_assert(sizeof(NxModApiV5) == offsetof(NxModApi, get_interface),
              "get_interface must be appended directly after panel_visible");
static_assert(sizeof(NxModApiV6) == offsetof(NxModApi, notice),
              "notice must be appended directly after get_interface");
static_assert(sizeof(NxModApi) == offsetof(NxModApi, notice) + sizeof(void (*)(const NxModApi*, int, const char*)),
              "notice is the last member of version 7");
static_assert(NXMOD_API_VERSION == 7, "this build implements version 7");

struct TestTable {
    uint32_t size;
    uint32_t version;
    uint64_t value;
};

TestTable g_table_v1{sizeof(TestTable), 1, 0x1111};
TestTable g_table_v2{sizeof(TestTable), 2, 0x2222};
TestTable g_table_v3{sizeof(TestTable), 3, 0x3333};

}  // namespace

NXTEST(version_and_layout) {
    CHECK_EQ(NXMOD_API_VERSION, 7u);
    CHECK_EQ(sizeof(NxModApi), offsetof(NxModApi, notice) + sizeof(void (*)(const NxModApi*, int, const char*)));
    CHECK_EQ(offsetof(NxModApi, get_interface), sizeof(NxModApiV5));
    CHECK_EQ(offsetof(NxModApi, notice), sizeof(NxModApiV6));
    // The version-4 tail is still where existing mods read it.
    CHECK_EQ(offsetof(NxModApi, add_panel), offsetof(NxModApiV5, add_panel));
    CHECK_EQ(offsetof(NxModApi, panel_visible), offsetof(NxModApiV5, panel_visible));
}

NXTEST(registry_add_and_find) {
    nxrt::nxmod::InterfaceRegistry reg;
    CHECK(reg.empty());
    CHECK(reg.add("emblemweave.test", 2, &g_table_v2));
    CHECK_EQ(reg.count(), 1u);

    CHECK(reg.find("emblemweave.test", 2, nullptr) == &g_table_v2);
    CHECK(reg.find("emblemweave.test", 0, nullptr) == &g_table_v2);   // 0 = any
    CHECK(reg.find("emblemweave.test", 1, nullptr) == &g_table_v2);   // an older request gets the newer table
    CHECK(reg.find("emblemweave.test", 3, nullptr) == nullptr);       // that version does not exist
    CHECK(reg.find("emblemweave.other", 0, nullptr) == nullptr);
    CHECK(reg.find("EmblemWeave.test", 0, nullptr) == nullptr);       // case-sensitive
    CHECK(reg.find("", 0, nullptr) == nullptr);
    CHECK(reg.find(nullptr, 0, nullptr) == nullptr);
}

NXTEST(registry_version_compatibility) {
    nxrt::nxmod::InterfaceRegistry reg;
    CHECK(reg.add("obeliskchamber.list", 3, &g_table_v3));
    CHECK(reg.find("obeliskchamber.list", 1, nullptr) == &g_table_v3);
    CHECK(reg.find("obeliskchamber.list", 2, nullptr) == &g_table_v3);
    CHECK(reg.find("obeliskchamber.list", 3, nullptr) == &g_table_v3);
    CHECK(reg.find("obeliskchamber.list", 4, nullptr) == nullptr);
}

NXTEST(registry_rejects_bad_registrations) {
    nxrt::nxmod::InterfaceRegistry reg;
    CHECK(!reg.add(nullptr, 1, &g_table_v1));
    CHECK(!reg.add("", 1, &g_table_v1));
    CHECK(!reg.add("nxp", 1, &g_table_v1));           // one segment
    CHECK(!reg.add("nxp.", 1, &g_table_v1));          // trailing dot
    CHECK(!reg.add(".nxp.ui", 1, &g_table_v1));       // leading dot
    CHECK(!reg.add("nxp..ui", 1, &g_table_v1));       // empty segment
    CHECK(!reg.add("NXP.ui", 1, &g_table_v1));        // upper-case
    CHECK(!reg.add("nxp.-ui", 1, &g_table_v1));       // segment starts with '-'
    CHECK(!reg.add("nxp.ui_", 1, &g_table_v1));       // not a segment character
    CHECK(!reg.add("nxp/ui", 1, &g_table_v1));
    CHECK(!reg.add("nxp ui", 1, &g_table_v1));
    CHECK(!reg.add("nxp.ui", 0, &g_table_v1));        // interface versions start at 1
    CHECK(!reg.add("nxp.ui", 1, nullptr));            // a table is required
    CHECK(!reg.add_resolver("nxp.ui", 1, nullptr));   // a resolver is required
    CHECK(reg.empty());

    std::string at_limit(120, 'a');
    at_limit += ".b";                                 // 122 bytes: still valid
    CHECK(nxrt::nxmod::valid_name(at_limit.c_str()));
    std::string too_long(127, 'a');
    too_long += ".b";                                 // 129 bytes: over the limit
    CHECK(!nxrt::nxmod::valid_name(too_long.c_str()));
}

NXTEST(registry_refuses_duplicates) {
    nxrt::nxmod::InterfaceRegistry reg;
    CHECK(reg.add("emblemweave.dup", 1, &g_table_v1));
    CHECK(!reg.add("emblemweave.dup", 1, &g_table_v1));   // same table is still a second registration
    CHECK(!reg.add("emblemweave.dup", 2, &g_table_v2));   // never replace the first table
    CHECK_EQ(reg.count(), 1u);
    CHECK(reg.find("emblemweave.dup", 0, nullptr) == &g_table_v1);
}

NXTEST(registry_resolver) {
    nxrt::nxmod::InterfaceRegistry reg;
    CHECK(reg.add_resolver("nxp.nxmod", 1, [](const void* context, void*) { return context; }));
    int sentinel = 0;
    CHECK(reg.find("nxp.nxmod", 0, &sentinel) == &sentinel);
    CHECK(reg.find("nxp.nxmod", 1, &sentinel) == &sentinel);
    CHECK(reg.find("nxp.nxmod", 2, &sentinel) == nullptr);
    CHECK(reg.find("nxp.nxmod", 1, nullptr) == nullptr);
}

NXTEST(bridge_nxp_nxmod) {
    NxModApi api{};
    api.version = NXMOD_API_VERSION;
    api.size = sizeof(NxModApi);
    CHECK(api.version >= 6);

    // The bridge answers the caller's own table, not a copy.
    CHECK(nxrt::nxmod::get_interface(&api, nxrt::nxmod::kNativeApi, 0) == &api);
    CHECK(nxrt::nxmod::get_interface(&api, nxrt::nxmod::kNativeApi, 1) == &api);
    CHECK(nxrt::nxmod::get_interface(&api, nxrt::nxmod::kNativeApi, 2) == nullptr);
    CHECK(nxrt::nxmod::get_interface(nullptr, nxrt::nxmod::kNativeApi, 0) == nullptr);

    // A host-specific name is not synthesized by this host.
    CHECK(nxrt::nxmod::get_interface(&api, "obeliskchamber.list", 0) == nullptr);
    CHECK(nxrt::nxmod::get_interface(&api, "fefw-recomp.sites", 1) == nullptr);
    CHECK(nxrt::nxmod::get_interface(&api, "NXP.nxmod", 0) == nullptr);
    CHECK(nxrt::nxmod::get_interface(&api, "", 0) == nullptr);
    CHECK(nxrt::nxmod::get_interface(&api, nullptr, 0) == nullptr);

    // A table registered by the host is reachable through the same lookup.
    CHECK(nxrt::nxmod::interfaces().add("emblemweave.probe", 2, &g_table_v2));
    CHECK(nxrt::nxmod::get_interface(&api, "emblemweave.probe", 0) == &g_table_v2);
    CHECK(nxrt::nxmod::get_interface(&api, "emblemweave.probe", 3) == nullptr);
}

NXTEST(mod_binaries) {
#ifdef NXRT_TEST_MOD_PATH
    NxModApi api{};
    nxrt::services::modapi::make_mod_api(&api, 0x7100000000ull);
    CHECK_EQ(api.version, NXMOD_API_VERSION);
    CHECK_EQ(api.size, sizeof(NxModApi));
    CHECK(api.game_id != nullptr);
    CHECK(api.log && api.hook_inline && api.hook_mid && api.hook_entry && api.hook_remove);
    CHECK(api.call_guest && api.is_mapped && api.on_frame && api.is_function);
    CHECK(api.make_function && api.make_writable);
    CHECK(api.edit_file && api.mod_count && api.mod_folder);
    CHECK(api.read_file && api.write_file && api.zstd_decompress && api.zstd_compress);
    CHECK(api.alloc && api.free_mem && api.add_panel && api.panel_visible);
    CHECK(api.get_interface != nullptr);
    CHECK(api.notice != nullptr);

    const std::filesystem::path path(std::string(NXRT_TEST_MOD_PATH));
#ifdef _WIN32
    HMODULE dll = LoadLibraryExW(path.wstring().c_str(), nullptr,
                                 LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    CHECK_MSG(dll != nullptr, "LoadLibraryExW failed: " + std::to_string(GetLastError()));
#else
    void* dll = nxrt::platform::library_open(path.string().c_str());
    CHECK_MSG(dll != nullptr, "dlopen failed: " + path.string());
#endif
    REQUIRE(dll != nullptr);

    using InitFn = int (*)(const NxModApi*, const char*);
#ifdef _WIN32
    const auto v3 = reinterpret_cast<InitFn>(GetProcAddress(dll, "nxmod_init_v3"));
    const auto v4 = reinterpret_cast<InitFn>(GetProcAddress(dll, "nxmod_init"));
    const auto v6 = reinterpret_cast<InitFn>(GetProcAddress(dll, "nxmod_init_v6"));
    const auto v7 = reinterpret_cast<InitFn>(GetProcAddress(dll, "nxmod_init_v7"));
#else
    const auto v3 = reinterpret_cast<InitFn>(nxrt::platform::library_symbol(dll, "nxmod_init_v3"));
    const auto v4 = reinterpret_cast<InitFn>(nxrt::platform::library_symbol(dll, "nxmod_init"));
    const auto v6 = reinterpret_cast<InitFn>(nxrt::platform::library_symbol(dll, "nxmod_init_v6"));
    const auto v7 = reinterpret_cast<InitFn>(nxrt::platform::library_symbol(dll, "nxmod_init_v7"));
#endif
    CHECK(v3 != nullptr);
    CHECK(v4 != nullptr);
    CHECK(v6 != nullptr);
    CHECK(v7 != nullptr);
    if (v3) CHECK_EQ(v3(&api, ""), 0);   // a version-3 mod sees its members where it left them
    if (v4) CHECK_EQ(v4(&api, ""), 0);   // a version-4 mod never reads the new member
    if (v6) CHECK_EQ(v6(&api, ""), 0);   // a version-6 mod gets the bridge and only this host's names
    if (v7) CHECK_EQ(v7(&api, ""), 0);   // a version-7 mod gets notice and nxp.notice
#ifdef _WIN32
    FreeLibrary(dll);
#else
    nxrt::platform::library_close(dll);
#endif
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}

// Issue #151: a code mod that failed to load or declined at load marks its whole mod folder inactive, which is what
// fs.cpp uses to leave that mod's RomFS overlay out. A loaded code mod and a folder without code stay active.
NXTEST(code_mod_inactive_names_failed_and_declined_folders_only) {
#ifdef NXRT_TEST_MOD_PATH
    using namespace nxrt;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
                                       ("nxrt-mod-inactive-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::filesystem::remove_all(root, ec);
#ifdef _WIN32
    const std::string ext = ".dll";
#else
    const std::string ext = ".so";
#endif
    const std::filesystem::path mods = root / "mods";
    std::filesystem::create_directories(mods / "Failed Mod" / "exefs", ec);
    std::filesystem::create_directories(mods / "Declined Mod" / "exefs", ec);
    std::filesystem::create_directories(mods / "Good Mod" / "exefs", ec);
    std::filesystem::create_directories(mods / "Data Only" / "romfs", ec);
    std::filesystem::create_directories(mods / "_Off Mod" / "romfs", ec);
    REQUIRE(!ec);
    // A broken image in exefs: .dll on Windows, .so on Linux (a .dll-only folder is a failed code mod on Linux too).
    std::ofstream(mods / "Failed Mod" / "exefs" / ("Bad" + ext), std::ios::binary) << "MZ not a library\n";
    std::filesystem::copy_file(std::filesystem::path(std::string(NXRT_TEST_DECLINE_MOD_PATH)),
                               mods / "Declined Mod" / "exefs" / ("Decline" + ext),
                               std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);
    std::filesystem::copy_file(std::filesystem::path(std::string(NXRT_TEST_MOD_PATH)),
                               mods / "Good Mod" / "exefs" / ("Good" + ext),
                               std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);

    LogOptions o;
    const std::string log_text = (root / "fefw.log").string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", mods.string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);

    std::string why;
    CHECK(services::modapi::code_mod_inactive("Failed Mod", &why));
    CHECK(!why.empty());
    why.clear();
    CHECK(services::modapi::code_mod_inactive("Declined Mod", &why));
    CHECK(!why.empty());
    CHECK(!services::modapi::code_mod_inactive("Good Mod", &why));
    CHECK(!services::modapi::code_mod_inactive("Data Only", &why));
    CHECK(!services::modapi::code_mod_inactive("", &why));

    // The report separates what was discovered and enabled from what loaded: the disabled folder is listed as discovered and
    // disabled, the loaded mod is waiting for nxmod_init, and the broken one failed with its reason.
    {
        std::ifstream in(services::modapi::mods_report_path(), std::ios::binary);
        const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        const std::string failed_discovered = "{\"folder\":\"Failed Mod\",\"enabled\":true";
        const std::string off_discovered = "{\"folder\":\"_Off Mod\",\"enabled\":false,\"has_romfs\":true";
        const std::string good_waiting = "\"folder\":\"Good Mod\",\"dll\":\"Good Mod/Good" + ext + "\",\"status\":\"waiting\"";
        const std::string failed_row = "\"folder\":\"Failed Mod\",\"dll\":\"Failed Mod/Bad" + ext + "\",\"status\":\"failed\"";
        const std::string waiting_state = "\"init\":null,\"state\":\"waiting\"";
        const std::string failed_state = "\"init\":null,\"state\":\"failed\"";
        CHECK(report.find(failed_discovered) != std::string::npos);
        CHECK(report.find(off_discovered) != std::string::npos);
        CHECK(report.find(good_waiting) != std::string::npos);
        CHECK(report.find(failed_row) != std::string::npos);
        CHECK(report.find(waiting_state) != std::string::npos);
        CHECK(report.find(failed_state) != std::string::npos);
    }

    config_set("fs", "mods", saved.c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    log_shutdown();
    std::filesystem::remove_all(root, ec);
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}

#ifndef _WIN32
// The Linux loader path end to end: a real .so built against nxrt/mod_api.h is discovered in a mod's exefs/,
// opened with dlopen, and its nxmod_init export is found. The fixture's nxmod_init is called directly in
// mod_binaries above; here the loader's own scan and report are checked.
NXTEST(a_linux_so_mod_loads_through_the_loader) {
#ifdef NXRT_TEST_MOD_PATH
    using namespace nxrt;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
        ("nxrt-so-mod-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::filesystem::remove_all(root, ec);
    const std::filesystem::path exefs = root / "mods" / "SoMod" / "exefs";
    const std::filesystem::path lib = root / "mods" / "LibMod" / "lib";
    std::filesystem::create_directories(exefs, ec);
    std::filesystem::create_directories(lib, ec);
    REQUIRE(!ec);
    const std::filesystem::path fixture(std::string(NXRT_TEST_MOD_PATH));
    std::filesystem::copy_file(fixture, exefs / "SoMod.so", std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);
    std::filesystem::copy_file(fixture, lib / "LibMod.so", std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);

    const std::filesystem::path log = root / "fefw.log";
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const std::string report_path = services::modapi::mods_report_path();
    std::ifstream in(report_path, std::ios::binary);
    const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    config_set("fs", "mods", saved_mods.c_str());
    log_shutdown();
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    std::filesystem::remove_all(root, ec);

    CHECK(report.find("\"folder\":\"SoMod\"") != std::string::npos);
    CHECK(report.find("\"dll\":\"SoMod/SoMod.so\"") != std::string::npos);
    CHECK(report.find("\"folder\":\"LibMod\"") != std::string::npos);
    CHECK(report.find("\"dll\":\"LibMod/LibMod.so\"") != std::string::npos);
    CHECK(report.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(report.find("\"error\"") == std::string::npos);
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}

// Optional integration check: stage a real source-ported Trinity module through the same loader path as an installed
// mod. Set NXRT_TEST_REAL_PORT=/path/to/port_one_tend.so when a Trinity build is available; normal CI skips it.
NXTEST(a_real_ported_mod_loads_through_the_loader) {
#ifdef NXRT_TEST_MOD_PATH
    const char* port_path = std::getenv("NXRT_TEST_REAL_PORT");
    if (!port_path || !*port_path) {
        nxtest::skip("NXRT_TEST_REAL_PORT is not set");
        return;
    }
    using namespace nxrt;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
        ("nxrt-real-port-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::filesystem::remove_all(root, ec);
    const std::filesystem::path exefs = root / "mods" / "OneTend" / "exefs";
    std::filesystem::create_directories(exefs, ec);
    REQUIRE(!ec);
    std::filesystem::copy_file(port_path, exefs / "OneTend.so", std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);

    const std::filesystem::path log = root / "fefw.log";
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const std::string report_path = services::modapi::mods_report_path();
    std::ifstream in(report_path, std::ios::binary);
    const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    config_set("fs", "mods", saved_mods.c_str());
    log_shutdown();
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    std::filesystem::remove_all(root, ec);

    CHECK(report.find("\"folder\":\"OneTend\"") != std::string::npos);
    CHECK(report.find("\"dll\":\"OneTend/OneTend.so\"") != std::string::npos);
    CHECK(report.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(report.find("\"error\"") == std::string::npos);
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}

// A package with both a Windows DLL and a Linux .so selects the .so on Linux: the DLL is kept in the package but not
// failed or loaded. A DLL-only package still reports the Linux refusal (covered below).
NXTEST(a_linux_so_wins_over_dll_in_the_same_mod) {
#ifdef NXRT_TEST_MOD_PATH
    using namespace nxrt;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
        ("nxrt-dual-mod-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::filesystem::remove_all(root, ec);
    const std::filesystem::path exefs = root / "mods" / "DualMod" / "exefs";
    std::filesystem::create_directories(exefs, ec);
    REQUIRE(!ec);
    const std::filesystem::path fixture(std::string(NXRT_TEST_MOD_PATH));
    std::filesystem::copy_file(fixture, exefs / "DualMod.so", std::filesystem::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);
    {
        std::ofstream dll(exefs / "DualMod.dll", std::ios::binary);
        dll << "MZ not a Linux library";
    }

    const std::filesystem::path log = root / "fefw.log";
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const std::string report_path = services::modapi::mods_report_path();
    std::ifstream in(report_path, std::ios::binary);
    const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    config_set("fs", "mods", saved_mods.c_str());
    log_shutdown();
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    std::filesystem::remove_all(root, ec);

    CHECK(report.find("\"folder\":\"DualMod\"") != std::string::npos);
    CHECK(report.find("\"dll\":\"DualMod/DualMod.so\"") != std::string::npos);
    CHECK(report.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(report.find("DualMod.dll") == std::string::npos);
    CHECK(report.find("\"status\":\"failed\"") == std::string::npos);
#else
    nxtest::skip("NXRT_TEST_MOD_PATH is not defined");
#endif
}
#endif

namespace {

int clash_site_a(::Ctx*, uint64_t, void*) { return 1; }   // the first mod handles the site
int clash_site_b(::Ctx*, uint64_t, void*) { return 0; }   // the second one would only run if the first passes

}  // namespace

// Two code mods at one ExeFS site: the host builds the warning and the start-up notice while the mods load, before either hook
// can run, naming the target and both mods. The text is a pure function (services_api.h), so this asserts the wording a user
// reads rather than a log sink; the mod layer labels a hook with its mod's folder name exactly as these labels do
// (mods_dll.cpp track()).
NXTEST(two_mods_at_one_site_are_reported_before_they_run) {
    using namespace nxrt;
    hooks_clear();
    const uint64_t site = 0x71010a2280ull;

    const uint32_t a = hook_owned(hook_add_entry(site, &clash_site_a, nullptr), "Alpha");
    REQUIRE(a != 0);

    // The site as the second mod finds it, before its own hook goes in.
    char owners[256] = {};
    CHECK_EQ(hook_owners_at(site, HookKind::Entry, owners, sizeof owners), 1u);
    CHECK_EQ(std::string(owners), std::string("Alpha"));
    const auto text = services::modapi::mod_hook_clash_text(1, site, "entryhook", "Beta", owners);
    CHECK(text.clash);
    CHECK(text.log.find("Beta") != std::string::npos);
    CHECK(text.log.find("Alpha") != std::string::npos);
    CHECK(text.log.find("0x71010a2280") != std::string::npos);
    CHECK(text.log.find("entryhook") != std::string::npos);
    CHECK_EQ(text.notice, std::string("Alpha -> Beta both hook 0x71010a2280 (entryhook); they run in that order"));
    CHECK_EQ(hook_calls(a), 0u);   // the clash is known before either hook has run

    const uint32_t b = hook_owned(hook_add_entry(site, &clash_site_b, nullptr), "Beta");
    REQUIRE(b != 0);
    CHECK_EQ(hook_calls(b), 0u);

    // The diagnostics report names the same target, kind and order.
    char report[512] = {};
    REQUIRE(hook_conflict_report(report, sizeof report) > 0);
    CHECK(std::string(report).find("site 0x00000071010a2280 entry, 2 hooks: Alpha -> Beta") != std::string::npos);

    // A different kind at the same address is a separate chain, not a clash.
    CHECK_EQ(hook_owners_at(site, HookKind::Inline, owners, sizeof owners), 0u);
    CHECK_EQ(std::string(owners), std::string(""));
    CHECK(!services::modapi::mod_hook_clash_text(1, site, "inline", "Gamma", owners).clash);

    hooks_clear();
}

// A registration that failed is not a clash: a null function never installs, so it can never meet another mod at the site. A mod
// that hooks one site twice is not a clash between two mods either: the chain holds only its own label.
NXTEST(a_failed_hook_registration_is_not_a_clash) {
    using namespace nxrt;
    hooks_clear();
    const uint64_t site = 0x71010a2290ull;
    REQUIRE(hook_owned(hook_add_entry(site, &clash_site_a, nullptr), "Alpha") != 0);

    // What api_hook_entry does with a null function: the registration returns 0 and no text is due though the site is taken.
    ::NxModApi api{};
    services::modapi::make_mod_api(&api, 0x7100000000ull);
    CHECK_EQ(api.hook_entry(site, nullptr, nullptr), 0u);
    const auto failed = services::modapi::mod_hook_clash_text(0, site, "entryhook", "Beta", "Alpha");
    CHECK(!failed.clash);
    CHECK(failed.log.empty());
    CHECK(failed.notice.empty());

    const uint32_t mine = hook_owned(hook_add_entry(site, &clash_site_b, nullptr), "Beta");
    REQUIRE(mine != 0);
    CHECK(!services::modapi::mod_hook_clash_text(mine, site, "entryhook", "Beta", "Beta").clash);

    hooks_clear();
}

// The whole clash path, not just the text helper: a synthetic mod in the loader's nxmod_init state registers two hooks at one
// site through the real table, and both the warning line and the start-up notice entry are observed.
NXTEST(a_hook_clash_warns_and_notices_end_to_end) {
    using namespace nxrt;
    hooks_clear();
    services::modapi::clear_notices_for_tests();
    const uint64_t site = 0x71010a2280ull;

    struct Lines {
        std::vector<std::string> warn;
    };
    Lines logged;
    log_set_sink([](LogLevel level, const char* line, void* user) {
        if (level == LogLevel::Warn) static_cast<Lines*>(user)->warn.emplace_back(line);
    }, &logged);

    ::NxModApi api{};
    services::modapi::make_mod_api(&api, 0x7100000000ull);
    services::modapi::with_init_mod_for_tests("Alpha", [&] { REQUIRE(api.hook_entry(site, &clash_site_a, nullptr) != 0); });
    const auto first = services::modapi::notices_for_tests();

    bool beta_ok = false;
    services::modapi::with_init_mod_for_tests("Beta", [&] { beta_ok = api.hook_entry(site, &clash_site_b, nullptr) != 0; });
    const auto notices = services::modapi::notices_for_tests();

    log_set_sink(nullptr, nullptr);   // before any assertion, so a failure cannot leave the sink installed for other tests

    CHECK(first.empty());   // the first mod at the site has nothing to report
    REQUIRE(beta_ok);
    REQUIRE(notices.size() == 1u);
    CHECK_EQ(notices[0], std::string("Alpha -> Beta both hook 0x71010a2280 (entryhook); they run in that order"));

    const auto clash = std::find_if(logged.warn.begin(), logged.warn.end(), [](const std::string& l) {
        return l.find("also hooks") != std::string::npos;
    });
    REQUIRE(clash != logged.warn.end());
    CHECK(clash->find("Beta") != std::string::npos);
    CHECK(clash->find("Alpha") != std::string::npos);
    CHECK(clash->find("0x71010a2280") != std::string::npos);
    CHECK(clash->find("entryhook") != std::string::npos);

    hooks_clear();
    services::modapi::clear_notices_for_tests();
}

// The other start-up notice: a code mod whose hook sites this build was not lifted with. The same seam supplies the site list the
// loader reads, so load_dll_mods() runs its real start-up pass over a mods folder that holds only a .sites file, and the entry a
// player sees (and the warning beside it) is asserted from the notice list.
NXTEST(a_code_mod_with_missing_sites_is_noticed_at_start_up) {
    using namespace nxrt;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::temp_directory_path() /
        ("nxrt-mod-notice-" + std::to_string(static_cast<unsigned long>(GetCurrentProcessId())));
    std::filesystem::remove_all(root, ec);
    std::filesystem::create_directories(root / "mods" / "BustScaler" / "exefs", ec);
    {
        std::ofstream out(root / "mods" / "BustScaler" / "exefs" / "BustScaler.sites");
        out << "@nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\nentryhook 0x71010a2280\n";
    }
    {
        std::ofstream out(root / "fefw.sites");   // this build's list: no @nsobid line, so the mod's build ID is accepted
        out << "inline 0x7100000200\n";
    }

    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::set_lifted_sites_for_tests((root / "fefw.sites").string().c_str());

    struct Lines {
        std::vector<std::string> warn;
    };
    Lines logged;
    log_set_sink([](LogLevel level, const char* line, void* user) {
        if (level == LogLevel::Warn) static_cast<Lines*>(user)->warn.emplace_back(line);
    }, &logged);

    services::modapi::clear_notices_for_tests();
    services::modapi::reset_loader_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const auto notices = services::modapi::notices_for_tests();

    log_set_sink(nullptr, nullptr);
    config_set("fs", "mods", saved_mods.c_str());
    services::modapi::set_lifted_sites_for_tests(nullptr);
    services::modapi::reset_loader_for_tests();

    REQUIRE(notices.size() == 1u);   // one entry per mod, not one per missing site
    CHECK_EQ(notices[0], std::string("BustScaler: rebuild the game (its hook sites are not in this build)"));
    const auto line = std::find_if(logged.warn.begin(), logged.warn.end(), [](const std::string& l) {
        return l.find("not in this build") != std::string::npos;
    });
    REQUIRE(line != logged.warn.end());
    CHECK(line->find("BustScaler") != std::string::npos);
    CHECK(line->find("1 of its hook sites") != std::string::npos);
    CHECK(line->find("Rebuild") != std::string::npos);

    std::filesystem::remove_all(root, ec);
    services::modapi::clear_notices_for_tests();
}

// The other half of the clash rule, end to end: a second mod whose hook function is null registers at a site another mod already
// took. hook_add refuses it (id 0), so there is nothing that runs and nothing to warn about: no log line and no notice entry.
NXTEST(a_null_hook_at_a_taken_site_is_not_logged_or_noticed) {
    using namespace nxrt;
    hooks_clear();
    services::modapi::clear_notices_for_tests();
    const uint64_t site = 0x71010a2280ull;

    struct Lines {
        std::vector<std::string> warn;
    };
    Lines logged;
    log_set_sink([](LogLevel level, const char* line, void* user) {
        if (level == LogLevel::Warn) static_cast<Lines*>(user)->warn.emplace_back(line);
    }, &logged);

    ::NxModApi api{};
    services::modapi::make_mod_api(&api, 0x7100000000ull);
    services::modapi::with_init_mod_for_tests("Alpha", [&] { REQUIRE(api.hook_entry(site, &clash_site_a, nullptr) != 0); });

    uint32_t beta = 1;
    services::modapi::with_init_mod_for_tests("Beta", [&] { beta = api.hook_entry(site, nullptr, nullptr); });
    const auto notices = services::modapi::notices_for_tests();

    log_set_sink(nullptr, nullptr);   // before any assertion, so a failure cannot leave the sink installed for other tests

    char owners[4 * ::nxrt::kHookOwnerMax] = {};
    ::nxrt::hook_owners_at(site, ::nxrt::HookKind::Entry, owners, sizeof owners);

    CHECK(beta == 0);                      // refused, as registering no function always is
    CHECK(logged.warn.empty());            // nothing to say: no clash warning, and nothing else warns here
    REQUIRE(notices.empty());              // and no start-up entry asking for a rebuild
    CHECK(std::strstr(owners, "Alpha") != nullptr);
    CHECK(std::strstr(owners, "Beta") == nullptr);   // the refused hook did not take an owner slot

    hooks_clear();
    services::modapi::clear_notices_for_tests();
}

#if defined(NXRT_TEST_EARLY_MOD_PATH) && defined(NXRT_TEST_NO_ENTRY_MOD_PATH) && defined(NXRT_TEST_DECLINE_MOD_PATH)
// The complete native-loader path through real shared libraries: folder order, nxmod_early
// registering a file edit, a declining mod's edits being withdrawn, an unrelated library without
// nxmod_init being unloaded and reported, and a garbage file (plus a Windows .dll on Linux) being
// reported without stopping the other mods.
NXTEST(linux_loader_handles_early_edits_declines_and_bad_libraries) {
    using namespace nxrt;
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path root = fs::temp_directory_path() /
        ("nxrt-mod-loader-" + std::to_string(static_cast<unsigned long>(platform::process_id())));
    fs::remove_all(root, ec);
    const fs::path mods = root / "mods";
    const fs::path early_src(std::string(NXRT_TEST_EARLY_MOD_PATH));
    const fs::path no_entry_src(std::string(NXRT_TEST_NO_ENTRY_MOD_PATH));
    const fs::path decline_src(std::string(NXRT_TEST_DECLINE_MOD_PATH));
#ifdef _WIN32
    constexpr const char* kExt = "dll";
#else
    constexpr const char* kExt = "so";
#endif
    auto place = [&](const char* folder, const fs::path& src, const char* name, bool in_lib = false) {
        const fs::path dir = mods / folder / (in_lib ? "lib" : "exefs");
        fs::create_directories(dir, ec);
        if (!ec) fs::copy_file(src, dir / name, fs::copy_options::overwrite_existing, ec);
        REQUIRE(!ec);
    };
    place("A_Early", early_src, (std::string("early.") + kExt).c_str());
    {
        const fs::path dir = mods / "B_Garbage" / "exefs";
        fs::create_directories(dir, ec);
        REQUIRE(!ec);
        std::ofstream(dir / (std::string("broken.") + kExt), std::ios::binary) << "not a shared library\n";
    }
    place("C_NoEntry", no_entry_src, (std::string("noentry.") + kExt).c_str());
    place("D_Decline", decline_src, (std::string("decline.") + kExt).c_str());
    place("E_SecondEarly", early_src, (std::string("second.") + kExt).c_str());
#ifndef _WIN32
    place("F_LibMod", early_src, "libmod.so", true);
    place("G_WindowsDll", early_src, "windows.dll");
#endif

    const fs::path log = root / "fefw.log";
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", mods.string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    std::ifstream in(services::modapi::mods_report_path(), std::ios::binary);
    const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());

    // The early mod's file edit is active; the declining mod's edit was withdrawn with it.
    std::vector<uint8_t> early_data = {'x'};
    const bool early_changed = services::modapi::file_edit_run("/gamedata/early.txt", early_data);
    std::vector<uint8_t> declined_data = {'z'};
    const bool declined_changed = services::modapi::file_edit_run("/gamedata/declined.txt", declined_data);

    config_set("fs", "mods", saved_mods.c_str());
    log_shutdown();
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    fs::remove_all(root, ec);

    auto row = [&](const std::string& folder) {
        const size_t at = report.find("\"folder\":\"" + folder + "\"");
        if (at == std::string::npos) return std::string();
        const size_t next = report.find("{\"folder\":", at + 1);
        return report.substr(at, next == std::string::npos ? std::string::npos : next - at);
    };
    const auto earlier = [&](const std::string& a, const std::string& b) {
        const size_t pa = report.find("\"folder\":\"" + a + "\"");
        const size_t pb = report.find("\"folder\":\"" + b + "\"");
        return pa != std::string::npos && pb != std::string::npos && pa < pb;
    };

    const std::string a = row("A_Early");
    CHECK(a.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(a.find("\"early\":0") != std::string::npos);
    CHECK(a.find("\"error\"") == std::string::npos);
    CHECK(early_changed);
    CHECK_EQ(std::string(early_data.begin(), early_data.end()), std::string("edited by nxmod_early"));

    const std::string b = row("B_Garbage");
    CHECK(b.find("\"status\":\"failed\"") != std::string::npos);
    CHECK(b.find("\"error\":\"") != std::string::npos);

    const std::string c = row("C_NoEntry");
    CHECK(c.find("\"status\":\"failed\"") != std::string::npos);
    CHECK(c.find("\"error\":\"no nxmod_init export\"") != std::string::npos);

    const std::string d = row("D_Decline");
    CHECK(d.find("\"status\":\"declined-at-load\"") != std::string::npos);
    CHECK(d.find("\"early\":9") != std::string::npos);
    CHECK(d.find("\"init\":null") != std::string::npos);
    CHECK(!declined_changed);
    CHECK_EQ(declined_data.size(), size_t(1));

    const std::string e = row("E_SecondEarly");
    CHECK(e.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(e.find("\"early\":0") != std::string::npos);

    // Mods start in sorted folder order; failed files do not stop the ones after them.
    CHECK(earlier("A_Early", "E_SecondEarly"));
#ifndef _WIN32
    const std::string f = row("F_LibMod");
    CHECK(f.find("\"status\":\"waiting\"") != std::string::npos);
    CHECK(f.find("\"early\":0") != std::string::npos);
    CHECK(earlier("E_SecondEarly", "F_LibMod"));
    const std::string g = row("G_WindowsDll");
    CHECK(g.find("\"status\":\"failed\"") != std::string::npos);
    CHECK(g.find("Windows DLLs cannot be loaded") != std::string::npos);
#endif
}
#else
NXTEST(linux_loader_handles_early_edits_declines_and_bad_libraries) {
    nxtest::skip("native code-mod fixture paths are not defined");
}
#endif

// The optional nxmod_shutdown export: called once for loaded mods that did not decline, in reverse load order, and the mod's
// registered hooks/frame callbacks/panels are removed afterwards. A declined mod's export is not called.
NXTEST(shutdown_runs_optional_export_once_in_reverse_load_order_and_skips_declined_mods) {
#if defined(NXRT_TEST_EARLY_MOD_PATH) && defined(NXRT_TEST_DECLINE_MOD_PATH)
    using namespace nxrt;
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path root = fs::temp_directory_path() /
        ("nxrt-mod-shutdown-" + std::to_string(static_cast<unsigned long>(platform::process_id())));
    fs::remove_all(root, ec);
    const fs::path mods = root / "mods";
#ifdef _WIN32
    constexpr const char* kExt = "dll";
#else
    constexpr const char* kExt = "so";
#endif
    auto place = [&](const char* folder, const fs::path& src, const char* name) {
        const fs::path dir = mods / folder / "exefs";
        fs::create_directories(dir, ec);
        REQUIRE(!ec);
        fs::copy_file(src, dir / name, fs::copy_options::overwrite_existing, ec);
        REQUIRE(!ec);
    };
    place("A_First", fs::path(std::string(NXRT_TEST_EARLY_MOD_PATH)), (std::string("early.") + kExt).c_str());
    place("B_Second", fs::path(std::string(NXRT_TEST_EARLY_MOD_PATH)), (std::string("early.") + kExt).c_str());
    place("C_Decline", fs::path(std::string(NXRT_TEST_DECLINE_MOD_PATH)), (std::string("decline.") + kExt).c_str());

    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", mods.string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);

    const fs::path first_marker = mods / "A_First" / "shutdown-ran.txt";
    const fs::path second_marker = mods / "B_Second" / "shutdown-ran.txt";
    const fs::path declined_marker = mods / "C_Decline" / "shutdown-ran.txt";
    CHECK(!fs::exists(first_marker));
    CHECK(!fs::exists(second_marker));

    std::vector<std::string> stopped;
    log_set_sink([](LogLevel, const char* line, void* user) {
        if (line && std::strstr(line, "nxmod_shutdown")) static_cast<std::vector<std::string>*>(user)->emplace_back(line);
    }, &stopped);
    services::modapi::shutdown_dll_mods();
    log_set_sink(nullptr, nullptr);

    const bool first_ran = fs::exists(first_marker);
    const bool second_ran = fs::exists(second_marker);
    const auto marker_size = first_ran ? fs::file_size(first_marker) : 0;
    services::modapi::shutdown_dll_mods();   // a second stop must not call the export again
    const auto marker_size_after = fs::exists(first_marker) ? fs::file_size(first_marker) : 0;
    const bool declined_ran = fs::exists(declined_marker);
    // Shutdown withdraws what the mods registered: the early file edit no longer runs.
    std::vector<uint8_t> data = {'z'};
    const bool edited_after_shutdown = services::modapi::file_edit_run("/gamedata/early.txt", data);

    config_set("fs", "mods", saved_mods.c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    fs::remove_all(root, ec);

    CHECK(first_ran);
    CHECK(second_ran);
    CHECK_EQ(static_cast<unsigned long long>(marker_size), 1ULL);
    CHECK_EQ(static_cast<unsigned long long>(marker_size_after), 1ULL);
    CHECK(!declined_ran);
    CHECK(!edited_after_shutdown);
    CHECK_EQ(data.size(), size_t(1));
    REQUIRE(stopped.size() == 2u);
    CHECK(stopped[0].find("B_Second") != std::string::npos);
    CHECK(stopped[1].find("A_First") != std::string::npos);
#else
    nxtest::skip("native code-mod fixture paths are not defined");
#endif
}

// A mod loaded without a frame boundary never ran nxmod_init (and has no nxmod_early): stopping play must not call its
// shutdown export, because its init has not prepared anything yet.
NXTEST(shutdown_skips_a_mod_that_never_initialized) {
#ifdef NXRT_TEST_MOD_PATH
    using namespace nxrt;
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path root = fs::temp_directory_path() /
        ("nxrt-mod-unstarted-" + std::to_string(static_cast<unsigned long>(platform::process_id())));
    fs::remove_all(root, ec);
    const fs::path mods = root / "mods";
#ifdef _WIN32
    constexpr const char* kExt = "dll";
#else
    constexpr const char* kExt = "so";
#endif
    const fs::path dir = mods / "Unstarted" / "exefs";
    fs::create_directories(dir, ec);
    REQUIRE(!ec);
    fs::copy_file(fs::path(std::string(NXRT_TEST_MOD_PATH)), dir / (std::string("late.") + kExt),
                  fs::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);
    const fs::path marker = root / "unstarted-shutdown.txt";
    const std::string marker_text = marker.string();
#ifdef _WIN32
    _putenv_s("NXRT_TEST_SHUTDOWN_MARKER", marker_text.c_str());
#else
    setenv("NXRT_TEST_SHUTDOWN_MARKER", marker_text.c_str(), 1);
#endif

    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", mods.string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);   // no frame boundary: nxmod_init did not run
    services::modapi::shutdown_dll_mods();
    const bool ran = fs::exists(marker);

    config_set("fs", "mods", saved_mods.c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::clear_notices_for_tests();
#ifdef _WIN32
    _putenv_s("NXRT_TEST_SHUTDOWN_MARKER", "");
#else
    unsetenv("NXRT_TEST_SHUTDOWN_MARKER");
#endif
    fs::remove_all(root, ec);
    CHECK(!ran);
#else
    nxtest::skip("native code-mod fixture paths are not defined");
#endif
}
