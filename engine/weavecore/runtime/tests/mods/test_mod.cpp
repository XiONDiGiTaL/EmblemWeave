// SPDX-License-Identifier: GPL-3.0-or-later
// A code mod built against nxrt/mod_api.h, loaded by tests/test_mod_api.cpp through the same table load_dll_mods builds.
// It is deliberately small: each export checks the contract from the mod's side and returns 0, or the number of the check
// that failed. nxmod_init is an ordinary version-4 mod; nxmod_init_v3 only touches version-3 members.
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>

#include "nxrt/mod_api.h"

#if defined(_WIN32)
#define TEST_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define TEST_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

// Byte layout of NxpNoticeApi v1, mirrored so the fixture needs only mod_api.h.
struct NxpNoticeMirror {
    uint32_t size;
    uint32_t version;
    void (*post)(int level, const char* text);
};

int check_v3(const NxModApi* api) {
    if (!api) return 1;
    if (api->version < 3) return 2;
    if (api->size < offsetof(NxModApi, free_mem) + sizeof(api->free_mem)) return 3;
    if (!api->log || !api->hook_inline || !api->hook_mid || !api->hook_entry || !api->hook_remove) return 4;
    if (!api->call_guest || !api->is_mapped || !api->on_frame || !api->is_function) return 5;
    if (!api->edit_file || !api->mod_count || !api->mod_folder) return 6;
    if (!api->read_file || !api->write_file || !api->zstd_decompress || !api->zstd_compress) return 7;
    if (!api->alloc || !api->free_mem) return 8;
    return 0;
}

}  // namespace

// A version-3 mod: it never reads a member added after free_mem.
TEST_MOD_EXPORT int nxmod_init_v3(const NxModApi* api, const char*) { return check_v3(api); }

// A version-4 mod: the members it uses are exactly the ones EmblemWeave exposed before version 6, and none moved.
TEST_MOD_EXPORT int nxmod_init(const NxModApi* api, const char*) {
    const int rc = check_v3(api);
    if (rc) return rc;
    if (api->version < 4) return 10;
    if (api->size < offsetof(NxModApi, panel_visible) + sizeof(api->panel_visible)) return 11;
    if (!api->add_panel || !api->panel_visible) return 12;
    return 0;
}

// A version-6 mod: the appended lookup, the bridge back to this table, and the names this host does not own.
TEST_MOD_EXPORT int nxmod_init_v6(const NxModApi* api, const char*) {
    const int rc = check_v3(api);
    if (rc) return rc;
    if (api->version < 6) return 20;
    if (api->size < offsetof(NxModApi, get_interface) + sizeof(api->get_interface)) return 21;
    if (!api->get_interface) return 22;
    if (api->get_interface(api, "nxp.nxmod", 0) != api) return 23;
    if (api->get_interface(api, "nxp.nxmod", 1) != api) return 24;
    if (api->get_interface(api, "nxp.nxmod", 2) != nullptr) return 25;
    if (api->get_interface(api, "obeliskchamber.list", 0) != nullptr) return 26;
    if (api->get_interface(api, "fefw-recomp.sites", 1) != nullptr) return 27;
    if (api->get_interface(api, "NXP.nxmod", 0) != nullptr) return 28;
    if (api->get_interface(api, "", 0) != nullptr) return 29;
    if (api->get_interface(api, nullptr, 0) != nullptr) return 30;
    return 0;
}

// A version-7 mod: the appended notice member and the NXP bridge to it. It does
// not post here so the layout fixture stays quiet; test_notice_mod does.
TEST_MOD_EXPORT int nxmod_init_v7(const NxModApi* api, const char*) {
    const int rc = check_v3(api);
    if (rc) return rc;
    if (api->version < 7) return 40;
    if (api->size < offsetof(NxModApi, notice) + sizeof(api->notice)) return 41;
    if (!api->notice) return 42;
    const void* raw = api->get_interface(api, "nxp.notice", 1);
    if (!raw) return 43;
    const auto* table = static_cast<const struct NxpNoticeMirror*>(raw);
    if (table->size < 16 || table->version != 1 || !table->post) return 44;
    if (api->get_interface(api, "nxp.notice", 2) != nullptr) return 45;
    return 0;
}

// Optional shutdown export. A test points NXRT_TEST_SHUTDOWN_MARKER at a file to detect an unexpected call (for example
// a mod that never initialized); a normal mod run has no marker variable and does nothing here.
TEST_MOD_EXPORT void nxmod_shutdown(void) {
    const char* path = std::getenv("NXRT_TEST_SHUTDOWN_MARKER");
    if (!path || !*path) return;
    std::ofstream out(path, std::ios::binary | std::ios::app);
    if (out) out << 'x';
}
