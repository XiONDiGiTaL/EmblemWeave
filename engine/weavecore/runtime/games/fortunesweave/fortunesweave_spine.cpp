// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave, talk portraits (Spine): the AnimationStateData destructor guard. The talk portrait destructor
// f_7101947ba0 (x0 = the portrait) loads the AnimationStateData block at portrait + 0x78 and calls its deleting destructor through
// the vtable's +8 slot (an indirect call through dispatch_call). A valid block has the AnimationStateData vtable
// (base + 0x1f8dd20) at +0, and that vtable's +8 slot holds the deleting destructor (base + 0x12740).
//
// The vtable lives in the main image's data. The 0.1.48-beta.2 Continue-load GUEST TRAP (EmblemWeave_Crash_2026-12-23_23-41-54)
// came from a mod patch that wrote a code cave over the vtable: its +8 slot held 0xb400031217f16ed8 after relocation, which
// dispatch_call refused when the HR_044 / AE_044F talk event destroyed its portrait. That is the one known crash site this guard
// covers; it is not a defense against a corrupt image in general. The same overwritten data holds other pointer slots that the
// same destructor (and other code) calls through, so a dump whose data was corrupted still traps elsewhere. The corrupt patch is
// the thing to fix or remove; the launcher's patch step (patches.rs) refuses patches that break these relocated pointers.
//
// The midhook right before the field is loaded (0x1947bd8, `ldr x0, [x19, #0x78]`; x19 = the portrait) validates the block:
// readable, vtable == base + 0x1f8dd20, vtable + 8 == base + 0x12740. A valid block is left alone. When a check fails the field
// is cleared, so the destructor loads 0 and skips the call, and a warning names the block and the values found. An unreadable
// block, vtable or field is never dereferenced: every read checks mem::is_mapped first. The hook returns 0 (not handled), so the
// lifted destructor runs as it always did. The lifted destructor reaches 0x1947bd8 on every path to the +0x78 load (the direct
// branch and the return from the +0x68 member's destroy), so this one site covers the call.
#include "fortunesweave_game.h"

#include <cstdint>
#include <cstring>

#include "nxrt/abi.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"

namespace nxrt::games::fortunesweave {
namespace {

constexpr const char* kTag = "WeaveCore";
constexpr uint64_t kAnimField = 0x78;
constexpr uint64_t kAnimVtable = 0x1f8dd20;   // spine::AnimationStateData vtable: base + 0x1f8dd20
constexpr uint64_t kAnimDtor = 0x12740;       // its deleting destructor: vtable slot +8, base + 0x12740

bool read64(uint64_t addr, uint64_t* out) {
    if (!addr || !mem::is_mapped(addr, sizeof *out)) return false;
    std::memcpy(out, reinterpret_cast<const void*>(addr), sizeof *out);
    return true;
}

}  // namespace

bool check_talk_portrait_anim(uint64_t base, uint64_t self) {
    if (!self) return true;                                             // no portrait: nothing to check
    uint64_t block = 0;
    if (!read64(self + kAnimField, &block) || !block) return true;      // no readable block: nothing to skip
    uint64_t vtable = 0, dtor = 0;
    const uint64_t expected_vtable = base + kAnimVtable;
    const uint64_t expected_dtor = base + kAnimDtor;
    const bool valid = read64(block, &vtable) && vtable == expected_vtable && read64(vtable + 8, &dtor) && dtor == expected_dtor;
    if (valid) return true;
    const uint64_t zero = 0;
    std::memcpy(reinterpret_cast<void*>(self + kAnimField), &zero, sizeof zero);   // the field was read as mapped above
    NXLOG_W(kTag, "talk portraits: skipped the destructor of the block at 0x%llx in the portrait at 0x%llx (vtable 0x%llx, slot +8 0x%llx; expected 0x%llx and 0x%llx)",
            static_cast<unsigned long long>(block), static_cast<unsigned long long>(self),
            static_cast<unsigned long long>(vtable), static_cast<unsigned long long>(dtor),
            static_cast<unsigned long long>(expected_vtable), static_cast<unsigned long long>(expected_dtor));
    return false;
}

int talk_portrait_anim_guard(::Ctx* c, uint64_t addr, void* user) {
    (void)user;
    check_talk_portrait_anim(addr - kTalkPortraitAnimSite, c->x[19]);
    return 0;
}

}  // namespace nxrt::games::fortunesweave
