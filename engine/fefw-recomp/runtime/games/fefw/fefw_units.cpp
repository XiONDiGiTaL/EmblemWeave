// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave, the live unit records (nxrt/units.h). The one anchor is the record copy, main + 0x120b400: its caller at
// 0x1213ab8 passes `unit + 0x7b0` for both units (`add x0, x8, #0x7b0`, `add x1, x9, #0x7b0`), so subtracting 0x7b0 gives the two unit
// objects. A unit keeps its stat block at +0x1EC: u32 HP at +0, u16 level at +6, u32 EXP total at +0xC, all confirmed on a battle map.
//
// The level setter (0x2af820) and the getter at 0x2af810 look like unit code but are not: on a loaded battle they are handed UI nodes whose
// "+0x30/+0x31" bytes are state flags, and the unit panel builder at 0x1702420 never runs for the side panel. Those three hooks are gone
// rather than left to add noise and false offers.
//
// The hook returns 0: the lifted function then runs as it always did.
#include "fefw_game.h"

#include <cstdint>
#include <cstddef>

#include "nxrt/abi.h"
#include "nxrt/hooks.h"
#include "nxrt/log.h"
#include "nxrt/services_api.h"
#include "nxrt/units.h"

namespace nxrt::games::fefw {
namespace {

constexpr const char* kTag = "units";
constexpr uint64_t kRecordCopy = 0x120b400;  // copies a record field by field: x0 and x1 are unit + 0x7b0
constexpr uint64_t kCopyBase = 0x7b0;        // what the copy is handed above the unit

// x0 and x1 are `unit + 0x7b0`; the destructive copy writes into x0, so both units are re-read before the call.
int hook_record_copy(::Ctx* c, uint64_t, void* user) {
    const uint64_t site = reinterpret_cast<uintptr_t>(user);
    if (c->x[0] > kCopyBase) units::note_unit(c->x[0] - kCopyBase, site);
    if (c->x[1] > kCopyBase) units::note_unit(c->x[1] - kCopyBase, site);
    return 0;
}

}  // namespace

void units_install(uint64_t base) {
    const bool known = services::modapi::site_list_known();
    if (known && !services::modapi::site_in_build(base, "entryhook", base + kRecordCopy)) {
        NXLOG_E(kTag, "the unit record copy (main + 0x%llx) is missing from this build's fefw.sites, so no unit record will be found; "
                      "rebuild with recomp/games/fefw/main.sites",
                static_cast<unsigned long long>(kRecordCopy));
        return;
    }
    const size_t n = hook_owned(
        hook_add_entry(base + kRecordCopy, &hook_record_copy, reinterpret_cast<void*>(static_cast<uintptr_t>(kRecordCopy))),
        "game:units") ? 1 : 0;
    NXLOG_I(kTag, "%zu unit hook(s): the units come from the game's own record copy, and their blocks sit at unit + 0x%llx", n,
            static_cast<unsigned long long>(units::kRecord));
}

}  // namespace nxrt::games::fefw
