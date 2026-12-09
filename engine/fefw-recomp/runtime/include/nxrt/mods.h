// SPDX-License-Identifier: GPL-3.0-or-later
// The mods the runtime loads, for the menu and for any code that must show the same list the loader applies.
//
// RomFS mods under [fs] mods (default "mods"), the layout emulators use, so mods made for them work as they are: any folder below it (up to
// 4 levels) holding romfs/ or exefs/ is a mod ("mods/<name>/romfs", "mods/contents/<title id>/<name>/romfs"). A folder whose name starts
// with '-', '_' or '.' is off, and so is a folder named by another title's id. Sorted by their path below the mods folder, ignoring case:
// when two mods have the same file, the one sorted last wins (01-..., 02-...). exefs/ (code patches) is not applied, since the code is
// compiled ahead of time; such mods report has_exefs (exefs/*.dll code mods are loaded by mods_dll.cpp instead, nxrt/mod_api.h). The
// layout and rules follow Hookshot host/mods.c (NotRexed/Hookshot, GPL-3.0-or-later; from SkyboundTotk's loader), so a mods folder works
// the same in both.
#pragma once
#include <string>
#include <vector>

namespace nxrt {

struct InstalledMod {
    std::string name;    // path below the mods folder, '/'-separated
    std::string romfs;   // host folder of romfs/, empty when the mod has none
    bool has_exefs = false;
    std::string exefs;   // host folder of exefs/, empty when the mod has none
};

/// [fs] mods, the folder installed_mods() reads (default "mods"; a relative path is taken from the exe's folder).
std::string mods_root();

/// The mods the runtime loaded, in the order they are applied.
std::vector<InstalledMod> installed_mods();

}  // namespace nxrt
