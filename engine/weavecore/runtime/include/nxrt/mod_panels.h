// SPDX-License-Identifier: GPL-3.0-or-later
// The code mods' panels (mod API version 4, nxrt/mod_api.h add_panel): services/mods_dll.cpp keeps them, the F1 menu draws them in its
// Mods tab (gfx/overlay.cpp, draw_mod_panels).
#pragma once
#include <string>
#include <vector>

#include "nxrt/mod_api.h"

namespace nxrt::services::modapi {

struct PanelInfo {
    std::string title;           // as the mod gave it
    std::string mod;             // the mod that added it (folder/dll), for the tooltip
    NxModPanelFn fn = nullptr;
    void* user = nullptr;
};

// The panels of the mods that started, in the order added (a copy: any thread)
std::vector<PanelInfo> panels();

// Calls one panel's draw function with C++ exception isolation for C++ exceptions. False when it threw (and was counted;
// repeated failures disable the panel). Access violations and other hardware faults are not caught: the runtime is not a sandbox.
bool invoke_panel(const PanelInfo& panel, const NxModUi* ui);

// The in-memory runtime registration status of code libraries in `folder` (the folder relative to [fs] mods, as in ModReportRow).
// Empty when no library from that folder is loaded or failed to load in this run. Fields match the mods report row, without the
// filesystem scan for missing .sites files. Any thread.
struct ModRuntimeInfo {
    std::string folder;
    std::string dll;
    std::string status;       // started, waiting, declined, declined-at-load or failed
    std::string state;        // operational, initialized, waiting, declined, declined-at-load or failed
    std::string reason;       // decline/init failure reason, or load error
    int load_order = 0;
    int early_rc = -1;
    int init_rc = -1;
    int inline_hooks = 0;
    int mid_hooks = 0;
    int entry_hooks = 0;
    int hooks_missing = 0;
    int panels = 0;
    int edits = 0;
    int frames = 0;
    int callback_errors = 0;
};
std::vector<ModRuntimeInfo> runtime_status(const std::string& folder);

// The overlay says whether its Mods tab is on screen (api->panel_visible)
void set_panel_visible(bool visible);

}  // namespace nxrt::services::modapi
