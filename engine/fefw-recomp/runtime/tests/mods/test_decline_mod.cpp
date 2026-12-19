// SPDX-License-Identifier: GPL-3.0-or-later
// A native code-mod fixture that registers a file edit in nxmod_early and then declines at load.
// The runtime must withdraw the edit with the rest of the mod's registrations.
#include <cstddef>
#include <cstdint>
#include <fstream>
#include <string>

#include "nxrt/mod_api.h"

#if defined(_WIN32)
#define TEST_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define TEST_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

std::string g_dir;

void edit_declined(const NxModFile* file, void*) {
    static const char text[] = "must not survive the decline";
    file->replace(file, text, sizeof text - 1);
}

}  // namespace

TEST_MOD_EXPORT int nxmod_early(const NxModApi* api, const char* mod_dir) {
    if (!api || api->version < 3) return 41;
    if (!api->edit_file) return 42;
    if (mod_dir && *mod_dir) g_dir = mod_dir;
    api->edit_file("/gamedata/declined.txt", &edit_declined, nullptr);
    if (api->version >= 7 && api->size >= offsetof(NxModApi, notice) + sizeof(api->notice) && api->notice)
        api->notice(api, 2, "notice from a mod that then declines");
    return 9;
}

TEST_MOD_EXPORT int nxmod_init(const NxModApi*, const char*) { return 0; }

// A declined mod must not get this call; the file would prove the host called it.
TEST_MOD_EXPORT void nxmod_shutdown(void) {
    if (g_dir.empty()) return;
    std::ofstream out(g_dir + "/shutdown-ran.txt", std::ios::binary | std::ios::app);
    if (out) out << 'x';
}
