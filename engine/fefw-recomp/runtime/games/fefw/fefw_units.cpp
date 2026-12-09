// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave, the live unit records (nxrt/units.h). A unit object keeps its stat record inline at +0x7B0: current HP
// at +0x7BC (main + 0x165b1f0 subtracts one from it and checks zero, the damage tick), level at +0x7E1, the EXP total at +0x7E2 and
// max HP at +0x7E6 (main + 0x120b400 copies exactly those fields between two objects + 0x7B0).
//
// Only the four sites where a pointer is certainly a unit are hooked. Each offers that pointer to nxrt::units::note, which keeps it
// only when the record at +0x7B0 passes the field checks. That finds the units the game is working on, in the game's own code,
// without a heap scan: the launcher's Find Units scan used other offsets (0x20 / 0x26 / 0x2C), which is why it returned nothing for
// this build (issues 151 and 76).
//
// Every hook returns 0: the lifted function then runs as it always did.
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

// Offsets from main, kept in one place so a later build is one edit.
constexpr uint64_t kSetLevel = 0x2af820;     // `ldrb w8, [x0, #0x30]; strb w1, [x0, #0x31]`: x0 is the record
constexpr uint64_t kUnitCopy = 0x1213ab0;    // `add x0, x8, #0x7b0; add x1, x9, #0x7b0` before the record copy: x8 / x9 are units
constexpr uint64_t kDamageTick = 0x165b1f0;  // `ldr w8, [x0, #0x7bc]; sub; str`: x0 is the unit
constexpr uint64_t kHpCondition = 0x12b4b20; // a skill condition that reads [x0, #0x7bc]: x0 is the unit

// Every hook holds the candidate unit object in x0 when its function is entered; `user` is the site, for the log line.
int hook_unit(::Ctx* c, uint64_t, void* user) {
    units::note(c->x[0], reinterpret_cast<uintptr_t>(user));
    return 0;
}

// main + 0x2af820 is handed the stat record itself.
int hook_set_level(::Ctx* c, uint64_t, void* user) {
    units::note_record(c->x[0], reinterpret_cast<uintptr_t>(user));
    return 0;
}

// main + 0x1213ab0: two units are about to have their records copied; x8 and x9 are those units.
void hook_unit_copy(::Ctx* c, uint64_t, void* user) {
    units::note(c->x[8], reinterpret_cast<uintptr_t>(user));
    units::note(c->x[9], reinterpret_cast<uintptr_t>(user));
}

}  // namespace

void units_install(uint64_t base) {
    const bool known = services::modapi::site_list_known();
    size_t n = 0, missing = 0;
    struct Site {
        uint64_t off;
        const char* kind;
        SiteHookFn entry;
        InlineHookFn inline_fn;
    } const sites[] = {
        {kSetLevel, "entryhook", &hook_set_level, nullptr},        // x0 is the stat record
        {kUnitCopy, "inline", nullptr, &hook_unit_copy},           // x8 and x9 are the two units
        {kDamageTick, "entryhook", &hook_unit, nullptr},           // x0 is the unit (its HP is read at +0x7bc)
        {kHpCondition, "entryhook", &hook_unit, nullptr},          // x0 is the unit (same field)
    };
    for (const Site& s : sites) {
        if (known && !services::modapi::site_in_build(base, s.kind, base + s.off)) {
            ++missing;
            continue;
        }
        void* user = reinterpret_cast<void*>(static_cast<uintptr_t>(s.off));
        n += hook_owned(s.entry ? hook_add_entry(base + s.off, s.entry, user) : hook_add_inline(base + s.off, s.inline_fn, user),
                        "game:units") ? 1 : 0;
    }
    if (missing)
        NXLOG_E(kTag, "%zu unit site(s) are missing from this build's fefw.sites, so no unit record will be found through them; "
                      "rebuild with recomp/games/fefw/main.sites",
                missing);
    NXLOG_I(kTag, "%zu unit hook(s): the live unit objects are taken from the game's own HP, level and EXP code", n);
}

}  // namespace nxrt::games::fefw
