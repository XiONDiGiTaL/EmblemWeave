// SPDX-License-Identifier: GPL-3.0-or-later
// f_710124f480's insert-after path (issue #143). A self-referencing record (its `next` key resolves to its own object) for the
// list's tail is unlinked first: the head's last node becomes the object's predecessor, so the tail check does not match,
// 0x124f5d0 clears the object's next, 0x124f600 loads 0 into x13, and 0x124f60c would store at [0 + 0x1a8]. The guard at
// 0x124f5f8 points the predecessor at the head's last node so the append path runs instead.
#include <cstdint>
#include <cstring>

#include "fortunesweave_game.h"
#include "nxrt/abi.h"
#include "nxrt/memory.h"
#include "test_framework.h"

NXTEST_GROUP(fortunesweave_sort)

namespace {

constexpr uint64_t kBaseA = nxrt::mem::kMainBase + 0x10000000;   // free main-module space, away from the lifted image
constexpr uint64_t kBaseB = nxrt::mem::kMainBase + 0x20000000;
constexpr uint64_t kSize = 0x10000;

constexpr uint64_t kHead = 0x100;
constexpr uint64_t kPrev = 0x1000;
constexpr uint64_t kNext = 0x1800;
constexpr uint64_t kObj = 0x2000;

constexpr uint64_t kHeadFirst = 0x0;
constexpr uint64_t kHeadLast = 0x8;
constexpr uint64_t kObjPrev = 0x1a8;
constexpr uint64_t kObjNext = 0x1b0;
constexpr uint64_t kObjHead = 0x1b8;
constexpr uint64_t kSite = 0x710124f5f8;

template <class T> void put(uint64_t addr, const T& v) {
    std::memcpy(reinterpret_cast<void*>(addr), &v, sizeof v);
}

template <class T> T get(uint64_t addr) {
    T v{};
    std::memcpy(&v, reinterpret_cast<const void*>(addr), sizeof v);
    return v;
}

}  // namespace

NXTEST(self_referencing_tail_record_does_not_store_through_null) {
    using namespace nxrt::games::fortunesweave;
    REQUIRE(nxrt::mem::init());
    REQUIRE(nxrt::mem::reserve_fixed(kBaseA, kSize, "fortunesweave_sort_test"));
    REQUIRE(nxrt::mem::commit(kBaseA, kSize, nxrt::mem::Prot::RW));

    const uint64_t h = kBaseA + kHead;
    const uint64_t p = kBaseA + kPrev;
    const uint64_t a = kBaseA + kObj;

    // Two nodes: H -> P -> A (tail), A -> P. This is the state after the self-record's unlink path: the head's last node is P,
    // P's next is 0, and A's own links were cleared at 0x124f5d0.
    put<uint64_t>(h + kHeadFirst, p);
    put<uint64_t>(h + kHeadLast, p);
    put<uint64_t>(p + kObjPrev, 0);
    put<uint64_t>(p + kObjNext, 0);
    put<uint64_t>(a + kObjPrev, 0);
    put<uint64_t>(a + kObjNext, 0);
    put<uint64_t>(a + kObjHead, h);

    ::Ctx c{};
    c.x[13] = h;   // the group head
    c.x[14] = a;   // the record's object
    c.x[15] = a;   // the record's `next` key resolved to the object itself
    c.x[16] = p;   // the head's last node after the unlink
    c.x[17] = h;   // the group head stored at 0x124f5f4

    // The condition the old insert-after path dereferenced: predecessor->next is 0, so 0x124f600 would put 0 in x13 and
    // 0x124f60c would store x14 at [0 + 0x1a8].
    CHECK_EQ(get<uint64_t>(c.x[15] + kObjNext), 0);
    CHECK(c.x[16] != c.x[15]);   // the tail check did not match, so the old path was taken
    const uint64_t unguarded_next = get<uint64_t>(c.x[15] + kObjNext);
    CHECK_EQ(unguarded_next + kObjPrev, 0x1a8ull);

    sort_tail_guard(&c, kSite, nullptr);

    // The guard points x15 at the head's last node, so `cmp x16, x15` takes the append path at 0x124f614.
    CHECK_EQ(c.x[15], p);
    CHECK_EQ(c.x[16], c.x[15]);

    // The append path (0x124f614-0x124f624) puts the object back at the tail.
    const uint64_t tail = get<uint64_t>(c.x[13] + kHeadLast);
    CHECK_EQ(tail, p);
    put<uint64_t>(tail + kObjNext, a);
    put<uint64_t>(a + kObjPrev, tail);
    put<uint64_t>(c.x[13] + kHeadLast, a);

    CHECK_EQ(get<uint64_t>(h + kHeadFirst), p);
    CHECK_EQ(get<uint64_t>(h + kHeadLast), a);
    CHECK_EQ(get<uint64_t>(p + kObjNext), a);
    CHECK_EQ(get<uint64_t>(a + kObjPrev), p);
    CHECK_EQ(get<uint64_t>(a + kObjNext), 0);

    nxrt::mem::release_fixed(kBaseA);
}

NXTEST(normal_predecessor_is_left_alone) {
    using namespace nxrt::games::fortunesweave;
    REQUIRE(nxrt::mem::init());
    REQUIRE(nxrt::mem::reserve_fixed(kBaseB, kSize, "fortunesweave_sort_test"));
    REQUIRE(nxrt::mem::commit(kBaseB, kSize, nxrt::mem::Prot::RW));

    const uint64_t h = kBaseB + kHead;
    const uint64_t p = kBaseB + kPrev;
    const uint64_t q = kBaseB + kNext;
    const uint64_t a = kBaseB + kObj;

    put<uint64_t>(p + kObjNext, q);   // the predecessor has a next: the insert-after path is safe

    ::Ctx c{};
    c.x[13] = h;
    c.x[14] = a;
    c.x[15] = p;
    c.x[16] = a;   // the head's last node
    c.x[17] = h;

    sort_tail_guard(&c, kSite, nullptr);

    CHECK_EQ(c.x[15], p);
    CHECK(c.x[16] != c.x[15]);

    nxrt::mem::release_fixed(kBaseB);
}
