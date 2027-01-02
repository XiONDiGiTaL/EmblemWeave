// SPDX-License-Identifier: GPL-3.0-or-later
// A configurable code-mod fixture for runtime exception isolation tests. `mode.txt` in the mod folder selects behavior:
//   init_throw      registers a frame callback and a panel, then throws from nxmod_init
//   early_throw     registers a panel and a file edit, then throws from nxmod_early
//   frame_throw     registers a frame callback that throws on every call
//   panel_throw     adds a panel whose draw function throws on every call
//   edit_throw      registers a file edit that calls replace and then throws (its replacement must be discarded)
//   hook_throw      registers an inline hook at 0x7100000080 that throws on every call
//   shutdown_throw  initializes normally; nxmod_shutdown writes its marker and throws
// Every successfully initialized mod writes `shutdown.txt` into its folder from nxmod_shutdown.
#include <cstdint>
#include <fstream>
#include <stdexcept>
#include <string>

#include "nxrt/mod_api.h"

#if defined(_WIN32)
#define EXC_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define EXC_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

std::string g_dir;

std::string mode_of(const char* dir) {
    if (!dir || !*dir) return {};
    std::ifstream in(std::string(dir) + "/mode.txt");
    std::string mode;
    std::getline(in, mode);
    while (!mode.empty() && (mode.back() == '\r' || mode.back() == ' ' || mode.back() == '\t')) mode.pop_back();
    return mode;
}

void throwing_frame(::Ctx*, void*) {
    throw std::runtime_error("fixture on_frame failure");
}

void throwing_hook(::Ctx*, uint64_t, void*) {
    throw std::runtime_error("fixture hook failure");
}

void throwing_panel(const NxModUi*, void*) {
    throw std::runtime_error("fixture panel failure");
}

void throwing_edit(const NxModFile* file, void*) {
    if (file && file->replace) {
        const char replacement = 'X';
        file->replace(file, &replacement, 1);
    }
    throw std::runtime_error("fixture edit_file failure");
}

int early_impl(const NxModApi* api, const char* dir) {
    const std::string mode = mode_of(dir);
    if (mode == "early_throw") {
        if (api->add_panel) api->add_panel("Early throwing panel", &throwing_panel, nullptr);
        if (api->edit_file) api->edit_file("/gamedata/x.bin", &throwing_edit, nullptr);
        throw std::runtime_error("fixture nxmod_early failure");
    }
    if (mode == "edit_throw") {
        if (api->edit_file) api->edit_file("/gamedata/x.bin", &throwing_edit, nullptr);
    }
    return 0;
}

int init_impl(const NxModApi* api, const char* dir) {
    g_dir = dir ? dir : "";
    const std::string mode = mode_of(dir);
    if (mode == "init_throw") {
        if (api->on_frame) api->on_frame(&throwing_frame, nullptr);
        if (api->add_panel) api->add_panel("Throwing init panel", &throwing_panel, nullptr);
        throw std::runtime_error("fixture nxmod_init failure");
    }
    if (mode == "frame_throw" && api->on_frame) api->on_frame(&throwing_frame, nullptr);
    if (mode == "panel_throw" && api->add_panel) api->add_panel("Throwing panel", &throwing_panel, nullptr);
    if (mode == "hook_throw" && api->hook_inline) api->hook_inline(0x7100000080ull, &throwing_hook, nullptr);
    return 0;
}

void shutdown_impl() {
    if (g_dir.empty()) return;
    {
        std::ofstream marker(g_dir + "/shutdown.txt", std::ios::binary | std::ios::app);
        marker << 'x';
    }
    if (mode_of(g_dir.c_str()) == "shutdown_throw") {
        throw std::runtime_error("fixture nxmod_shutdown failure");
    }
}

}  // namespace

EXC_MOD_EXPORT int nxmod_early(const NxModApi* api, const char* dir) {
    if (!api) return 1;
    return early_impl(api, dir);
}

EXC_MOD_EXPORT int nxmod_init(const NxModApi* api, const char* dir) {
    if (!api) return 1;
    return init_impl(api, dir);
}

EXC_MOD_EXPORT void nxmod_shutdown() {
    shutdown_impl();
}
