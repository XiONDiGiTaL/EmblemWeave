// SPDX-License-Identifier: GPL-3.0-or-later
// The talk portrait AnimationStateData destructor guard (fortunesweave_spine.cpp; the 0.1.48-beta.2 Continue-load GUEST TRAP). The
// destructor f_7101947ba0 loads the block at portrait + 0x78 and calls the vtable's +8 slot through dispatch_call. A block whose
// vtable is the AnimationStateData vtable (base + 0x1f8dd20) with the deleting destructor at +8 (base + 0x12740) is left alone.
// A stale vtable, an unreadable block, or a bad +8 slot (the crash's relocated 0xb400031217f16ed8) clears the field instead, so
// the destructor loads 0 and never makes the call. The midhook reads x19 and derives the base from its own site address.
#include <cstdint>
#include <cstring>

#include "fortunesweave_game.h"
#include "nxrt/abi.h"
#include "nxrt/memory.h"
#include "test_framework.h"

NXTEST_GROUP(fortunesweave_spine)

namespace {

using namespace nxrt::games::fortunesweave;

constexpr uint64_t kBase = nxrt::mem::kMainBase;
constexpr uint64_t kVtableRegion = kBase + 0x1f80000;      // covers the AnimationStateData vtable at base + 0x1f8dd20
constexpr uint64_t kObjectRegion = kBase + 0x11000000;     // free main-module space, away from the lifted image
constexpr uint64_t kRegionSize = 0x10000;
constexpr uint64_t kVtable = kBase + 0x1f8dd20;
constexpr uint64_t kDtor = kBase + 0x12740;
constexpr uint64_t kCrashDtor = 0xb400031217f16ed8ull;     // the incident's +8 slot, relocated
constexpr uint64_t kAnimField = 0x78;
constexpr uint64_t kPortraitA = kObjectRegion + 0x1000;
constexpr uint64_t kPortraitB = kObjectRegion + 0x2000;
constexpr uint64_t kBlockA = kObjectRegion + 0x3000;
constexpr uint64_t kBlockB = kObjectRegion + 0x4000;
constexpr uint64_t kUnmapped = kBase + 0x30000000;

template <class T> void put(uint64_t addr, const T& v) { std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v); }
template <class T> T get(uint64_t addr) {
    T v{};
    std::memcpy(&v, reinterpret_cast<const void*>(addr), sizeof v);
    return v;
}

// Two mapped regions: the vtable image page and a portrait/block area. Released after each case; the contents start zeroed.
struct Arena {
    bool ok = false;
    Arena() {
        ok = nxrt::mem::init() && nxrt::mem::reserve_fixed(kVtableRegion, kRegionSize, "fortunesweave_spine_test_vtable") &&
             nxrt::mem::commit(kVtableRegion, kRegionSize, nxrt::mem::Prot::RW) &&
             nxrt::mem::reserve_fixed(kObjectRegion, kRegionSize, "fortunesweave_spine_test_objects") &&
             nxrt::mem::commit(kObjectRegion, kRegionSize, nxrt::mem::Prot::RW);
        if (ok) {
            std::memset(reinterpret_cast<void*>(kVtableRegion), 0, kRegionSize);
            std::memset(reinterpret_cast<void*>(kObjectRegion), 0, kRegionSize);
        }
    }
    ~Arena() {
        nxrt::mem::release_fixed(kObjectRegion);
        nxrt::mem::release_fixed(kVtableRegion);
    }
};

// A portrait whose +0x78 points at `block`; `vtable` is the block's first word and `dtor` the vtable's +8 slot.
void make_portrait(uint64_t portrait, uint64_t block, uint64_t vtable, uint64_t dtor) {
    put<uint64_t>(portrait + kAnimField, block);
    put<uint64_t>(block, vtable);
    if (vtable == kVtable) put<uint64_t>(kVtable + 8, dtor);
}

void run_mid(uint64_t portrait) {
    ::Ctx c{};
    c.x[19] = portrait;
    CHECK_EQ(talk_portrait_anim_guard(&c, kBase + kTalkPortraitAnimSite, nullptr), 0);
    CHECK_EQ(c.x[19], portrait);   // a validation hook, not a handled function
}

}  // namespace

NXTEST(valid_anim_state_data_is_left_alone) {
    Arena a;
    REQUIRE(a.ok);
    make_portrait(kPortraitA, kBlockA, kVtable, kDtor);
    put<uint64_t>(kPortraitA + 0x70, 0x1111111111111111ull);
    put<uint64_t>(kPortraitA + 0x80, 0x2222222222222222ull);

    CHECK(check_talk_portrait_anim(kBase, kPortraitA));
    run_mid(kPortraitA);

    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), kBlockA);
    CHECK_EQ(get<uint64_t>(kBlockA), kVtable);
    CHECK_EQ(get<uint64_t>(kVtable + 8), kDtor);
    CHECK_EQ(get<uint64_t>(kPortraitA + 0x70), 0x1111111111111111ull);
    CHECK_EQ(get<uint64_t>(kPortraitA + 0x80), 0x2222222222222222ull);
}

NXTEST(bad_destructor_slot_clears_the_field) {
    Arena a;
    REQUIRE(a.ok);
    make_portrait(kPortraitA, kBlockA, kVtable, kCrashDtor);

    CHECK(!check_talk_portrait_anim(kBase, kPortraitA));
    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), 0);   // the destructor loads 0 and skips the call
    CHECK_EQ(get<uint64_t>(kBlockA), kVtable);              // the block itself is not touched
    CHECK_EQ(get<uint64_t>(kVtable + 8), kCrashDtor);
}

NXTEST(stale_vtable_and_unreadable_block_clear_the_field) {
    Arena a;
    REQUIRE(a.ok);
    // The block at +0x78 is something else: its first word is not the AnimationStateData vtable.
    make_portrait(kPortraitA, kBlockA, kBase + 0x1f8dd00, 0);
    CHECK(!check_talk_portrait_anim(kBase, kPortraitA));
    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), 0);

    // The field points at a page that is not committed: no read faults, the field is cleared.
    put<uint64_t>(kPortraitB + kAnimField, kUnmapped);
    CHECK(!nxrt::mem::is_mapped(kUnmapped, 8));
    CHECK(!check_talk_portrait_anim(kBase, kPortraitB));
    CHECK_EQ(get<uint64_t>(kPortraitB + kAnimField), 0);
}

NXTEST(no_portrait_or_no_block_is_left_alone) {
    Arena a;
    REQUIRE(a.ok);
    put<uint64_t>(kPortraitA + kAnimField, 0);
    CHECK(check_talk_portrait_anim(kBase, kPortraitA));
    CHECK(check_talk_portrait_anim(kBase, 0));     // no portrait: nothing to check, nothing read
    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), 0);
}

NXTEST(midhook_reads_x19_and_its_own_site) {
    Arena a;
    REQUIRE(a.ok);
    // x19 is the portrait: it is cleared; x0 (a portrait with the same bad slot) is not the midhook's portrait and stays.
    make_portrait(kPortraitA, kBlockA, kVtable, kCrashDtor);
    make_portrait(kPortraitB, kBlockB, kVtable, kCrashDtor);
    ::Ctx c{};
    c.x[0] = kPortraitB;
    c.x[19] = kPortraitA;
    CHECK_EQ(talk_portrait_anim_guard(&c, kBase + kTalkPortraitAnimSite, nullptr), 0);
    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), 0);
    CHECK_EQ(get<uint64_t>(kPortraitB + kAnimField), kBlockB);

    // A valid block named by x19 is left alone; the base comes from the site address (this fails if it does not).
    make_portrait(kPortraitA, kBlockA, kVtable, kDtor);
    run_mid(kPortraitA);
    CHECK_EQ(get<uint64_t>(kPortraitA + kAnimField), kBlockA);
}
