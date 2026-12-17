// SPDX-License-Identifier: GPL-3.0-or-later
// A native code-mod fixture whose optional nxmod_early entry registers a file edit before the RomFS
// image is built, then lets nxmod_init succeed at the first frame boundary.
#include <cstddef>
#include <cstdint>

#include "nxrt/mod_api.h"

#if defined(_WIN32)
#define TEST_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define TEST_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

void edit_gamedata(const NxModFile* file, void*) {
    static const char text[] = "edited by nxmod_early";
    file->replace(file, text, sizeof text - 1);
}

}  // namespace

TEST_MOD_EXPORT int nxmod_early(const NxModApi* api, const char* mod_dir) {
    if (!api || api->version < 3) return 31;
    if (!api->edit_file) return 32;
    if (!mod_dir || !*mod_dir) return 33;
    return api->edit_file("/gamedata/early.txt", &edit_gamedata, nullptr) ? 0 : 34;
}

TEST_MOD_EXPORT int nxmod_init(const NxModApi*, const char*) { return 0; }
