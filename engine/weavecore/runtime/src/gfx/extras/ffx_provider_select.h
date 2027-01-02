// SPDX-License-Identifier: GPL-3.0-or-later
// Pure FidelityFX provider selection for temporal_ffx.cpp. Kept free of Windows and Vulkan headers so the rules can
// be tested without the AMD DLL: only [upscale] mode = fsr4 may pin FSR 4; every other mode pins FSR 3 (or the newest
// non-FSR 4 provider) and refuses an FSR-4-only provider list.
#pragma once
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::extras::ffx_select {

struct Version {
    uint64_t id = 0;
    std::string name;
};

struct Choice {
    enum class Kind {
        None,             // no provider list (legacy DLL or query failed): let the provider default decide, then verify
        Pinned,           // create with ffxOverrideVersion pinned to id
        FallbackNewest,   // FSR 4 was asked for but not listed: create unpinned (the newest listed provider)
        RejectOnlyFsr4,   // FSR 4 is not asked for and is the only provider listed: do not create a context
    };
    Kind kind = Kind::None;
    uint64_t id = 0;
    std::string name;   // the pinned provider, or the FSR 4 provider named in a rejection
};

inline bool major_is(const std::string& name, char major) {
    if (name.rfind("FSR ", 0) == 0)
        return name.size() > 4 && name[4] == major && (name.size() == 5 || name[5] == '.' || name[5] == ' ');
    return name.size() >= 2 && name[0] == major && (name.size() == 2 || name[1] == '.' || name[1] == ' ');
}

inline Choice choose(const std::vector<Version>& versions, bool wants_fsr4) {
    if (wants_fsr4) {
        for (const Version& v : versions)
            if (major_is(v.name, '4')) return {Choice::Kind::Pinned, v.id, v.name};
        return {Choice::Kind::FallbackNewest, 0, {}};
    }
    for (const Version& v : versions)
        if (major_is(v.name, '3')) return {Choice::Kind::Pinned, v.id, v.name};
    for (const Version& v : versions)
        if (!major_is(v.name, '4')) return {Choice::Kind::Pinned, v.id, v.name};
    if (!versions.empty()) return {Choice::Kind::RejectOnlyFsr4, 0, versions.front().name};
    return {Choice::Kind::None, 0, {}};
}

}  // namespace nxrt::extras::ffx_select
