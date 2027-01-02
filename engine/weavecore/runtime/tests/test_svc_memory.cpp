// SPDX-License-Identifier: GPL-3.0-or-later
// Memory SVC group (src/kernel/svc_memory.cpp), driven through nxrt::svc_dispatch with a local Ctx.
#include "test_framework.h"

#include "nxrt/abi.h"
#include "nxrt/kernel.h"
#include "nxrt/memory.h"
#include "nxrt/svc.h"

#include "test_win32.h"

#include <cstdint>
#include <cstring>
#include <memory>

NXTEST_GROUP(svc_memory)

namespace nxrt {
void svc_memory_reset_for_tests();  // src/kernel/svc_memory.cpp: releases alias windows and the MapMemory list
void svc_memory_set_physical_fail_for_tests(int reserve_at, int commit_at);  // fail the nth host call in MapPhysicalMemory
}

namespace {

namespace mem = nxrt::mem;
namespace kernel = nxrt::kernel;

constexpr uint64_t kPg = 0x1000;
constexpr uint64_t kGranule = 0x10000;
constexpr uint64_t kMiB = 0x100000;
constexpr uint32_t kRcCa01 = 0xCA01, kRcCc01 = 0xCC01, kRcD001 = 0xD001, kRcD401 = 0xD401, kRcD801 = 0xD801, kRcE401 = 0xE401,
                   kRcFA01 = 0xFA01;
constexpr uint32_t kTypeFree = 0x00, kTypeHeap = 0x05, kTypeStack = 0x0B, kTypeTransfer = 0x0D, kTypeAlias = 0x0E;

// Output of the SVC: w0 result and x1.
struct Call {
    uint32_t rc;
    uint64_t x1;
};

// Runs one SVC through the dispatcher. x0..x3 are the inputs in ABI order.
Call svc(uint32_t num, uint64_t x0 = 0, uint64_t x1 = 0, uint64_t x2 = 0, uint64_t x3 = 0) {
    ::Ctx c{};
    c.x[0] = x0;
    c.x[1] = x1;
    c.x[2] = x2;
    c.x[3] = x3;
    nxrt::svc_dispatch(&c, num);
    return Call{static_cast<uint32_t>(c.x[0]), c.x[1]};
}

// MemoryInfo as QueryMemory writes it (0x28 bytes).
struct MemInfo {
    uint64_t base;
    uint64_t size;
    uint32_t type;
    uint32_t attr;
    uint32_t perm;
    uint32_t ipc;
    uint32_t dev;
    uint32_t pad;
};
static_assert(sizeof(MemInfo) == 0x28, "MemoryInfo is 0x28 bytes");

MemInfo query(uint64_t addr) {
    MemInfo mi{};
    svc(0x06, reinterpret_cast<uint64_t>(&mi), 0, addr);
    return mi;
}

// The access itself lives in a non-inlined callee: clang-cl's SEH only models faults at call sites (without
// -fasync-exceptions), so a plain store inside the __try block would not reliably reach the handler.
// A write probe stores back the byte it read, so the contents are unchanged.
__declspec(noinline) void access_byte(uint64_t addr, bool write) {
    if (write) {
        volatile uint8_t* p = reinterpret_cast<volatile uint8_t*>(addr);
        const uint8_t old = *p;
        *p = old;
    } else {
        volatile uint8_t v = *reinterpret_cast<volatile uint8_t*>(addr);
        (void)v;
    }
}

// 1 when one byte at addr can be read (write = false) or written (write = true), 0 when it raises an access violation.
__declspec(noinline) int touch(uint64_t addr, bool write) {
    int ok = 1;
    __try {
        access_byte(addr, write);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        ok = 0;
    }
    return ok;
}

uint32_t* word_at(uint64_t addr) { return reinterpret_cast<uint32_t*>(addr); }

// Each case starts from a fresh memory module, a fresh handle table and fresh SVC state.
void setup() {
    nxrt::svc_memory_reset_for_tests();
    mem::shutdown();
    CHECK(mem::init());
    nxrt::svc_init();
    kernel::handles_reset();
}

void teardown() {
    nxrt::svc_memory_reset_for_tests();
    mem::shutdown();
}

}  // namespace

NXTEST(heap_is_zero_before_first_set) {
    setup();
    CHECK_EQ(nxrt::svc_current_heap_size(), 0ull);
    teardown();
}

NXTEST(set_heap_size_grow_keeps_contents) {
    setup();
    Call r = svc(0x01, 0, 2 * kMiB);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(r.x1, mem::kHeapBase);
    CHECK_EQ(nxrt::svc_current_heap_size(), 2 * kMiB);
    *word_at(mem::kHeapBase) = 0x11223344u;
    *word_at(mem::kHeapBase + 2 * kMiB - 4) = 0x55667788u;

    r = svc(0x01, 0, 6 * kMiB);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(r.x1, mem::kHeapBase);
    CHECK_EQ(nxrt::svc_current_heap_size(), 6 * kMiB);
    CHECK_EQ(*word_at(mem::kHeapBase), 0x11223344u);
    CHECK_EQ(*word_at(mem::kHeapBase + 2 * kMiB - 4), 0x55667788u);
    *word_at(mem::kHeapBase + 6 * kMiB - 4) = 0x99AABBCCu;
    CHECK_EQ(*word_at(mem::kHeapBase + 6 * kMiB - 4), 0x99AABBCCu);
    teardown();
}

NXTEST(set_heap_size_shrink_makes_tail_inaccessible) {
    setup();
    CHECK_EQ(svc(0x01, 0, 6 * kMiB).rc, 0u);
    *word_at(mem::kHeapBase + 5 * kMiB) = 0xABCDu;
    CHECK_EQ(touch(mem::kHeapBase + 5 * kMiB, false), 1);

    Call r = svc(0x01, 0, 2 * kMiB);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(nxrt::svc_current_heap_size(), 2 * kMiB);
    CHECK_EQ(touch(mem::kHeapBase + 5 * kMiB, false), 0);  // the tail is decommitted
    CHECK_EQ(touch(mem::kHeapBase, true), 1);              // the kept part still works

    // Growing again commits the tail afresh.
    CHECK_EQ(svc(0x01, 0, 4 * kMiB).rc, 0u);
    CHECK_EQ(touch(mem::kHeapBase + 3 * kMiB, true), 1);
    teardown();
}

NXTEST(set_heap_size_misaligned_gives_0xCA01) {
    setup();
    CHECK_EQ(svc(0x01, 0, 0x200001).rc, kRcCa01);
    CHECK_EQ(svc(0x01, 0, kMiB).rc, kRcCa01);
    CHECK_EQ(nxrt::svc_current_heap_size(), 0ull);
    CHECK(!mem::heap_exists());
    teardown();
}

NXTEST(set_heap_size_too_large_gives_0xD001) {
    setup();
    // past the heap region: refused on every platform (Switch 1 also refuses anything over 4 GiB; Switch 2 heaps are several GiB)
    CHECK_EQ(svc(0x01, 0, mem::kHeapMax + 0x200000ull).rc, kRcD001);
    CHECK_EQ(nxrt::svc_current_heap_size(), 0ull);
    teardown();
}

NXTEST(query_memory_heap_and_gap) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    MemInfo mi{};
    Call r = svc(0x06, reinterpret_cast<uint64_t>(&mi), 0, mem::kHeapBase + 4 * kPg);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(r.x1, 0ull);
    CHECK_EQ(mi.base, mem::kHeapBase);
    CHECK_EQ(mi.size, 2 * kMiB);
    CHECK_EQ(mi.type, kTypeHeap);
    CHECK_EQ(mi.perm, 3u);
    CHECK_EQ(mi.attr, 0u);
    CHECK_EQ(mi.ipc, 0u);
    CHECK_EQ(mi.dev, 0u);

    // Past the end of the heap is a free gap that starts right after it.
    mi = query(mem::kHeapBase + 3 * kMiB);
    CHECK_EQ(mi.base, mem::kHeapBase + 2 * kMiB);
    CHECK_EQ(mi.type, kTypeFree);
    CHECK_EQ(mi.perm, 0u);
    teardown();
}

NXTEST(set_permission_read_only_then_fault) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t base = mem::kHeapBase;
    *word_at(base) = 0x1234u;
    CHECK_EQ(touch(base, true), 1);

    CHECK_EQ(svc(0x02, base, kPg, 1).rc, 0u);  // r--
    CHECK_EQ(query(base).perm, 1u);
    CHECK_EQ(touch(base, false), 1);
    CHECK_EQ(touch(base, true), 0);  // a write now faults
    CHECK_EQ(*word_at(base), 0x1234u);

    CHECK_EQ(svc(0x02, base, kPg, 3).rc, 0u);  // rw- again
    CHECK_EQ(touch(base, true), 1);
    teardown();
}

NXTEST(set_permission_errors) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t base = mem::kHeapBase;
    CHECK_EQ(svc(0x02, base + 1, kPg, 3).rc, kRcCc01);    // misaligned address
    CHECK_EQ(svc(0x02, base, 0, 3).rc, kRcCa01);          // zero size
    CHECK_EQ(svc(0x02, base, 0x800, 3).rc, kRcCa01);      // misaligned size
    CHECK_EQ(svc(0x02, base, kPg, 4).rc, kRcD801);        // execute only
    CHECK_EQ(svc(0x02, base, kPg, 2).rc, kRcD801);        // write only
    CHECK_EQ(svc(0x02, mem::kHeapBase + 4 * kMiB, kPg, 1).rc, kRcD401);  // beyond the committed heap
    CHECK_EQ(svc(0x02, mem::kMainBase, kPg, 3).rc, kRcD401);             // not heap or stack memory
    teardown();
}

NXTEST(set_memory_attribute_mask_checks) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t base = mem::kHeapBase;
    CHECK_EQ(svc(0x03, base, kPg, 8, 8).rc, 0u);
    CHECK_EQ(svc(0x03, base, kPg, 8, 0).rc, 0u);
    CHECK_EQ(svc(0x03, base, kPg, 1, 0).rc, 0xE801u);      // unsupported bit: InvalidCombination (mesosphere)
    CHECK_EQ(svc(0x03, base, kPg, 8, 1).rc, 0xE801u);      // value outside the mask
    CHECK_EQ(svc(0x03, base, kPg, 16, 0).rc, 0xE801u);     // PermissionLocked can only be set
    CHECK_EQ(svc(0x03, base, kPg, 16, 16).rc, kRcD401);    // ... and only on module .data/.bss, not heap
    CHECK_EQ(svc(0x03, base + 1, kPg, 8, 8).rc, kRcCc01);
    CHECK_EQ(svc(0x03, base, 0, 8, 8).rc, kRcCa01);
    teardown();
}

NXTEST(map_unmap_round_trip) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t src = mem::kHeapBase;
    const uint64_t dst = mem::kStackBase + 0x10000;
    for (uint32_t i = 0; i < 16; i++) word_at(src)[i] = 0xA0000000u + i;

    Call r = svc(0x04, dst, src, 2 * kPg);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(word_at(dst)[0], 0xA0000000u);
    CHECK_EQ(word_at(dst)[15], 0xA000000Fu);
    CHECK_EQ(touch(src, false), 0);  // the source is no-access while mapped
    CHECK_EQ(touch(dst, true), 1);
    word_at(dst)[1] = 0x77777777u;
    CHECK_EQ(query(dst).type, kTypeStack);
    CHECK_EQ(query(dst).perm, 3u);

    r = svc(0x05, dst, src, 2 * kPg);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(touch(src, true), 1);
    CHECK_EQ(word_at(src)[0], 0xA0000000u);
    CHECK_EQ(word_at(src)[1], 0x77777777u);  // the write through dst came back
    CHECK_EQ(touch(dst, false), 0);          // the destination is decommitted again
    CHECK_EQ(query(src).type, kTypeHeap);
    CHECK_EQ(query(dst).type, kTypeFree);
    teardown();
}

// A module's static buffer (state CodeData) mapped as a stack and unmapped again is CodeData afterwards, not heap, and can be mapped again
// (UnmapMemory used to write heap state over any source).
NXTEST(unmap_restores_code_data_source) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t src = mem::kHeapBase + kMiB;
    const uint64_t dst = mem::kStackBase + 0x40000;
    mem::vm_set(src, 2 * kPg, mem::kMemCodeData, 3);
    CHECK_EQ(query(src).type, uint32_t(mem::kMemCodeData));
    CHECK_EQ(svc(0x04, dst, src, 2 * kPg).rc, 0u);
    CHECK_EQ(svc(0x05, dst, src, 2 * kPg).rc, 0u);
    CHECK_EQ(query(src).type, uint32_t(mem::kMemCodeData));
    CHECK_EQ(query(src).perm, 3u);
    CHECK_EQ(touch(src, true), 1);
    CHECK_EQ(svc(0x04, dst, src, 2 * kPg).rc, 0u);   // the same buffer again (a thread made a second time)
    CHECK_EQ(svc(0x05, dst, src, 2 * kPg).rc, 0u);
    CHECK_EQ(query(src).type, uint32_t(mem::kMemCodeData));
    teardown();
}

NXTEST(map_memory_errors) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t src = mem::kHeapBase;
    const uint64_t dst = mem::kStackBase;
    CHECK_EQ(svc(0x04, mem::kHeapBase + kMiB, src, kPg).rc, kRcD401);            // destination not in the stack region
    CHECK_EQ(svc(0x04, dst, mem::kStackBase, kPg).rc, kRcD401);                  // source not in the heap
    CHECK_EQ(svc(0x04, dst, mem::kHeapBase + 4 * kMiB, kPg).rc, kRcD401);        // source beyond the heap
    CHECK_EQ(svc(0x04, mem::kStackBase + mem::kStackSize, src, kPg).rc, kRcD401);  // destination past the stack region
    CHECK_EQ(svc(0x04, dst + 1, src, kPg).rc, kRcCc01);
    CHECK_EQ(svc(0x04, dst, src, 0).rc, kRcCa01);
    CHECK_EQ(svc(0x04, dst, src, 0x800).rc, kRcCa01);
    CHECK_EQ(query(dst).type, kTypeFree);       // nothing was mapped by the failed calls
    CHECK_EQ(touch(src, true), 1);
    teardown();
}

NXTEST(map_partial_unmap_and_unknown_pair) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t src = mem::kHeapBase;
    const uint64_t dst = mem::kStackBase + 0x20000;
    CHECK_EQ(svc(0x04, dst, src, 2 * kPg).rc, 0u);

    // No mapping of this pair: an unknown pair, and a middle piece that is neither a prefix nor a suffix.
    CHECK_EQ(svc(0x05, mem::kStackBase + 0x80000, mem::kHeapBase + 0x10000, kPg).rc, kRcD401);
    CHECK_EQ(svc(0x05, dst + kPg, src, kPg).rc, kRcD401);

    // The last page first (suffix), then the first page (prefix). The record shrinks each time.
    CHECK_EQ(svc(0x05, dst + kPg, src + kPg, kPg).rc, 0u);
    CHECK_EQ(touch(src + kPg, true), 1);
    CHECK_EQ(touch(src, false), 0);  // the first page is still mapped
    CHECK_EQ(svc(0x05, dst, src, kPg).rc, 0u);
    CHECK_EQ(touch(src, true), 1);
    CHECK_EQ(svc(0x05, dst, src, kPg).rc, kRcD401);  // already unmapped
    teardown();
}

NXTEST(shared_memory_create_map_unmap_keeps_content) {
    setup();
    Call r = svc(0x50, 0, 0x2000, 3, 3);  // x1 size, w2 owner perm, w3 remote perm
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    CHECK(h != 0);
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    REQUIRE(s != nullptr);
    CHECK_EQ(s->size, 0x2000ull);
    uint32_t* host = reinterpret_cast<uint32_t*>(s->host);
    host[0] = 0xCAFE0001u;
    host[1024] = 0x1111u;  // offset 0x1000

    const uint64_t addr = mem::kAliasBase + 0x10000;
    r = svc(0x13, h, addr, 0x2000, 3);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(word_at(addr)[0], 0xCAFE0001u);  // the guest sees what the service wrote
    CHECK_EQ(word_at(addr)[1024], 0x1111u);
    word_at(addr)[1025] = 0x2222u;            // the guest writes
    CHECK_EQ(query(addr).type, 0x06u);

    r = svc(0x14, h, addr, 0x2000);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(touch(addr, false), 0);          // the view is gone again
    CHECK_EQ(s->host, reinterpret_cast<uint64_t>(host));
    CHECK_EQ(host[1025], 0x2222u);            // the guest's write is in the object
    CHECK_EQ(host[0], 0xCAFE0001u);
    teardown();
}

NXTEST(create_shared_memory_zero_size) {
    setup();
    CHECK_EQ(svc(0x50, 0, 0, 3, 3).rc, kRcCa01);
    teardown();
}

NXTEST(create_shared_memory_validates_size_and_permissions) {
    setup();
    CHECK_EQ(svc(0x50, 0, 0x1001, 3, 3).rc, kRcCa01);       // size is not page aligned
    CHECK_EQ(svc(0x50, 0, 0x1000, 0, 3).rc, kRcD801);       // owner None is invalid
    CHECK_EQ(svc(0x50, 0, 0x1000, 2, 3).rc, kRcD801);       // owner write-only is invalid
    CHECK_EQ(svc(0x50, 0, 0x1000, 3, 2).rc, kRcD801);       // remote write-only is invalid
    CHECK_EQ(svc(0x50, 0, 0x1000, 3, 0).rc, 0u);            // remote DontCare is valid
    teardown();
}

NXTEST(shared_memory_checks_and_multiple_views) {
    setup();
    Call r = svc(0x50, 0, 0x2000, 3, 3);
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    REQUIRE(s != nullptr);
    const uint64_t host = s->host;
    const uint64_t a = mem::kAliasBase + 0x30000;
    const uint64_t b = mem::kAliasBase + 0x40000;

    // KSharedMemory::Map maps the whole page group. No partial or oversized view is accepted.
    CHECK_EQ(svc(0x13, h, a, 0x1000, 3).rc, kRcCa01);
    CHECK_EQ(svc(0x13, h, a, 0x3000, 3).rc, kRcCa01);
    // Only Read and ReadWrite are valid, and the owner permission must match.
    CHECK_EQ(svc(0x13, h, a, 0x2000, 0).rc, kRcD801);
    CHECK_EQ(svc(0x13, h, a, 0x2000, 2).rc, kRcD801);
    CHECK_EQ(svc(0x13, h, a, 0x2000, 4).rc, kRcD801);
    CHECK_EQ(s->host, host);
    CHECK_EQ(s->view_count, 0u);

    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);
    // A second simultaneous view is allowed and shares the same pages.
    CHECK_EQ(svc(0x13, h, b, 0x2000, 3).rc, 0u);
    CHECK_EQ(s->view_count, 2u);
    CHECK_EQ(svc(0x14, h, a, 0x1000).rc, kRcCa01);       // unmap requires the object's whole size
    CHECK_EQ(s->view_count, 2u);
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    CHECK_EQ(s->view_count, 1u);
    CHECK_EQ(svc(0x14, h, b, 0x2000).rc, 0u);
    CHECK_EQ(s->host, host);
    CHECK_EQ(svc(0x13, h, b, 0x2000, 3).rc, 0u);        // a new view is allowed after the unmap
    CHECK_EQ(svc(0x14, h, b, 0x2000).rc, 0u);

    // A guest-created Read-only object refuses a ReadWrite map.
    Call ro = svc(0x50, 0, 0x1000, 1, 3);
    CHECK_EQ(ro.rc, 0u);
    const uint32_t roh = static_cast<uint32_t>(ro.x1);
    CHECK_EQ(svc(0x13, roh, a, 0x1000, 3).rc, kRcD801);
    CHECK_EQ(svc(0x13, roh, a, 0x1000, 1).rc, 0u);
    CHECK_EQ(svc(0x14, roh, a, 0x1000).rc, 0u);

    // A service-created object maps with DontCare as remote, so Read and ReadWrite both work (also at the same time).
    auto service = std::make_shared<kernel::KSharedMemory>();
    service->size = 0x1000;
    REQUIRE(service->create_backing());
    const uint32_t sh = kernel::handle_add(service);
    REQUIRE(sh != 0);
    CHECK_EQ(svc(0x13, sh, a, 0x1000, 1).rc, 0u);
    CHECK_EQ(svc(0x14, sh, a, 0x1000).rc, 0u);
    CHECK_EQ(svc(0x13, sh, a, 0x1000, 3).rc, 0u);
    CHECK_EQ(svc(0x13, sh, b, 0x1000, 1).rc, 0u);
    CHECK_EQ(query(a).perm, 3u);
    CHECK_EQ(query(b).perm, 1u);
    uint32_t* shost = reinterpret_cast<uint32_t*>(service->host);
    shost[0] = 0x55667788u;
    CHECK_EQ(word_at(a)[0], 0x55667788u);
    CHECK_EQ(word_at(b)[0], 0x55667788u);
    word_at(a)[1] = 0x99AABBCCu;
    CHECK_EQ(word_at(b)[1], 0x99AABBCCu);
    CHECK_EQ(shost[1], 0x99AABBCCu);
    CHECK_EQ(touch(b, true), 0);  // the Read-only view keeps its write protection
    CHECK_EQ(svc(0x14, sh, b, 0x1000).rc, 0u);
    CHECK_EQ(svc(0x14, sh, a, 0x1000).rc, 0u);
    CHECK_EQ(shost[1], 0x99AABBCCu);
    teardown();
}

NXTEST(shared_memory_multiple_views_are_coherent) {
    setup();
    Call r = svc(0x50, 0, 0x2000, 3, 3);
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    REQUIRE(s != nullptr);
    const uint64_t host = s->host;
    uint32_t* hw = reinterpret_cast<uint32_t*>(host);
    const uint64_t a = mem::kAliasBase + 0x70000;
    const uint64_t b = mem::kAliasBase + 0x80000;

    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);
    CHECK_EQ(svc(0x13, h, b, 0x2000, 3).rc, 0u);
    CHECK_EQ(query(a).type, 0x06u);
    CHECK_EQ(query(b).type, 0x06u);
    word_at(a)[0] = 0x11111111u;
    CHECK_EQ(word_at(b)[0], 0x11111111u);          // guest view A -> guest view B
    CHECK_EQ(hw[0], 0x11111111u);                   // guest view A -> service host view
    hw[1] = 0x22222222u;
    CHECK_EQ(word_at(a)[1], 0x22222222u);           // service host view -> both guest views
    CHECK_EQ(word_at(b)[1], 0x22222222u);
    word_at(b)[1024] = 0x33333333u;
    CHECK_EQ(word_at(a)[1024], 0x33333333u);        // guest view B -> guest view A
    CHECK_EQ(hw[1024], 0x33333333u);

    // Unmapping one view leaves the other view and the backing section intact.
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    CHECK_EQ(touch(a, false), 0);
    CHECK_EQ(word_at(b)[0], 0x11111111u);
    word_at(b)[2] = 0x44444444u;
    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);    // remap one view while the other stays mapped
    CHECK_EQ(word_at(a)[2], 0x44444444u);

    CHECK_EQ(svc(0x14, h, b, 0x2000).rc, 0u);
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);
    CHECK_EQ(word_at(a)[2], 0x44444444u);           // content survives all views being unmapped
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    CHECK_EQ(hw[2], 0x44444444u);
    CHECK_EQ(s->host, host);
    teardown();
}

NXTEST(transfer_memory_validates_size_permission_and_single_view) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t owner = mem::kHeapBase + 0x1000;

    CHECK_EQ(svc(0x15, 0, owner + 1, 0x1000, 3).rc, kRcCc01);
    CHECK_EQ(svc(0x15, 0, owner, 0, 3).rc, kRcCa01);
    CHECK_EQ(svc(0x15, 0, owner, 0x1000, 2).rc, kRcD801);
    CHECK_EQ(svc(0x15, 0, owner, 0x1000, 4).rc, kRcD801);
    CHECK_EQ(svc(0x15, 0, mem::kHeapBase + 2 * kMiB, 0x1000, 3).rc, kRcD401);  // owner range is not mapped

    Call r = svc(0x15, 0, owner, 0x2000, 3);
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    const uint64_t a = mem::kAliasBase + 0x50000;
    const uint64_t b = mem::kAliasBase + 0x60000;

    // KTransferMemory::Map maps the whole object and requires the creation permission.
    CHECK_EQ(svc(0x51, h, a, 0x1000, 3).rc, kRcCa01);
    CHECK_EQ(svc(0x51, h, a, 0x2000, 1).rc, kRcFA01);
    CHECK_EQ(svc(0x51, h, a, 0x2000, 2).rc, kRcFA01);
    CHECK_EQ(svc(0x51, h, a, 0x2000, 3).rc, 0u);
    CHECK_EQ(svc(0x51, h, b, 0x2000, 3).rc, kRcFA01);    // already mapped
    CHECK_EQ(svc(0x52, h, a, 0x1000).rc, kRcCa01);       // unmap requires the whole size
    CHECK_EQ(svc(0x52, h, a, 0x2000).rc, 0u);
    CHECK_EQ(svc(0x52, h, a, 0x2000).rc, kRcD401);       // already unmapped
    CHECK_EQ(svc(0x51, h, b, 0x2000, 3).rc, 0u);         // a new view is allowed after the unmap
    CHECK_EQ(svc(0x52, h, b, 0x2000).rc, 0u);
    teardown();
}

NXTEST(transfer_memory_create_map_unmap) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t owner = mem::kHeapBase + 0x1000;
    word_at(owner)[0] = 0xD00D0001u;

    Call r = svc(0x15, 0, owner, 0x1000, 3);  // x1 addr, x2 size, w3 perm
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    CHECK(h != 0);

    const uint64_t addr = mem::kAliasBase + 0x20000;
    r = svc(0x51, h, addr, 0x1000, 3);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(word_at(addr)[0], 0xD00D0001u);
    CHECK_EQ(touch(addr, true), 1);
    CHECK_EQ(query(addr).type, kTypeTransfer);

    word_at(addr)[1] = 0xFEEDu;
    r = svc(0x52, h, addr, 0x1000);
    CHECK_EQ(r.rc, 0u);
    CHECK_EQ(word_at(owner)[1], 0xFEEDu);  // copied back to the owner
    CHECK_EQ(word_at(owner)[0], 0xD00D0001u);
    CHECK_EQ(touch(addr, false), 0);
    teardown();
}

NXTEST(invalid_handles_and_unmapped_views) {
    setup();
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    const uint64_t addr = mem::kAliasBase + 0x10000;
    CHECK_EQ(svc(0x13, 0xDEAD, addr, 0x1000, 3).rc, kRcE401);
    CHECK_EQ(svc(0x14, 0xDEAD, addr, 0x1000).rc, kRcE401);
    CHECK_EQ(svc(0x51, 0xDEAD, addr, 0x1000, 3).rc, kRcE401);

    // A transfer-memory handle is not a shared-memory handle.
    Call r = svc(0x15, 0, mem::kHeapBase, 0x1000, 3);
    CHECK_EQ(r.rc, 0u);
    const uint32_t th = static_cast<uint32_t>(r.x1);
    CHECK_EQ(svc(0x13, th, addr, 0x1000, 3).rc, kRcE401);
    CHECK_EQ(svc(0x52, th, addr, 0x1000).rc, kRcD401);  // never mapped
    teardown();
}

NXTEST(map_physical_memory_commit_write_unmap) {
    setup();
    const uint64_t addr = mem::kAliasBase + 0x40000;
    CHECK_EQ(svc(0x2C, addr, 0x2000).rc, 0u);
    *word_at(addr) = 0x5A5Au;
    *word_at(addr + kPg) = 0xA5A5u;
    CHECK_EQ(*word_at(addr), 0x5A5Au);
    CHECK_EQ(*word_at(addr + kPg), 0xA5A5u);
    MemInfo mi = query(addr);
    CHECK_EQ(mi.type, kTypeAlias);
    CHECK_EQ(mi.size, 0x2000ull);

    CHECK_EQ(svc(0x2C, addr, 0x2000).rc, 0u);       // a fully mapped range maps again as a no-op (mesosphere; nn::os VAMM relies on it)
    CHECK_EQ(*word_at(addr), 0x5A5Au);             // and keeps its contents
    CHECK_EQ(svc(0x2D, addr, 0x2000).rc, 0u);
    CHECK_EQ(touch(addr, false), 0);

    CHECK_EQ(svc(0x2C, addr, 0x2000).rc, 0u);  // the range can be mapped again after the unmap
    CHECK_EQ(svc(0x2D, addr, 0x2000).rc, 0u);
    teardown();
}

NXTEST(map_physical_memory_errors) {
    setup();
    const uint64_t addr = mem::kAliasBase + 0x40000;
    CHECK_EQ(svc(0x2C, addr + 1, kPg).rc, kRcCc01);
    CHECK_EQ(svc(0x2C, addr, 0).rc, kRcCa01);
    CHECK_EQ(svc(0x2C, addr, 0x800).rc, kRcCa01);
    CHECK_EQ(svc(0x2C, mem::kHeapBase, kPg).rc, kRcD401);  // outside the alias region
    CHECK_EQ(svc(0x2D, addr, kPg).rc, 0u);                 // never mapped: unmap releases only mapped pages, here none
    teardown();
}

NXTEST(map_physical_memory_partial_failure_rolls_back) {
    setup();
    const uint64_t base = mem::kAliasBase + 0x40000;

    // A commit failure in the second granule releases the first granule's pages and both reservations.
    nxrt::svc_memory_set_physical_fail_for_tests(0, 2);
    CHECK_EQ(svc(0x2C, base, 2 * kGranule).rc, kRcD001);
    nxrt::svc_memory_set_physical_fail_for_tests(0, 0);  // off before the retry
    CHECK_EQ(query(base).type, kTypeFree);
    CHECK_EQ(query(base + kGranule).type, kTypeFree);
    CHECK_EQ(touch(base, false), 0);
    CHECK_EQ(touch(base + kGranule, false), 0);
    CHECK_EQ(svc(0x2C, base, 2 * kGranule).rc, 0u);  // the reservations were released: retry succeeds
    CHECK_EQ(svc(0x2D, base, 2 * kGranule).rc, 0u);

    // A failure on the first commit releases the only reservation.
    nxrt::svc_memory_set_physical_fail_for_tests(0, 1);
    CHECK_EQ(svc(0x2C, base, kGranule).rc, kRcD001);
    nxrt::svc_memory_set_physical_fail_for_tests(0, 0);
    CHECK_EQ(query(base).type, kTypeFree);
    CHECK_EQ(touch(base, false), 0);
    CHECK_EQ(svc(0x2C, base, kGranule).rc, 0u);
    CHECK_EQ(svc(0x2D, base, kGranule).rc, 0u);

    // A reserve failure in the second granule rolls back the first granule too.
    nxrt::svc_memory_set_physical_fail_for_tests(2, 0);
    CHECK_EQ(svc(0x2C, base, 2 * kGranule).rc, kRcD001);
    nxrt::svc_memory_set_physical_fail_for_tests(0, 0);
    CHECK_EQ(query(base).type, kTypeFree);
    CHECK_EQ(query(base + kGranule).type, kTypeFree);
    CHECK_EQ(touch(base, false), 0);
    CHECK_EQ(svc(0x2C, base, 2 * kGranule).rc, 0u);
    CHECK_EQ(svc(0x2D, base, 2 * kGranule).rc, 0u);

    // A commit failure inside a granule that already has mapped pages keeps those pages and rolls back only the new ones.
    const uint64_t addr = mem::kAliasBase + 0x60000;
    CHECK_EQ(svc(0x2C, addr, kPg).rc, 0u);
    CHECK_EQ(svc(0x2C, addr + 2 * kPg, kPg).rc, 0u);
    *word_at(addr) = 0xBEEFu;
    *word_at(addr + 2 * kPg) = 0xCAFEu;
    nxrt::svc_memory_set_physical_fail_for_tests(0, 2);  // page 1 commits; the run from page 3 fails
    CHECK_EQ(svc(0x2C, addr, kGranule).rc, kRcD001);
    nxrt::svc_memory_set_physical_fail_for_tests(0, 0);
    CHECK_EQ(query(addr).type, kTypeAlias);
    CHECK_EQ(query(addr + kPg).type, kTypeFree);
    CHECK_EQ(query(addr + 2 * kPg).type, kTypeAlias);
    CHECK_EQ(query(addr + 3 * kPg).type, kTypeFree);
    CHECK_EQ(word_at(addr)[0], 0xBEEFu);
    CHECK_EQ(word_at(addr + 2 * kPg)[0], 0xCAFEu);
    CHECK_EQ(touch(addr + kPg, false), 0);
    CHECK_EQ(svc(0x2C, addr, kGranule).rc, 0u);  // the existing granule kept its reservation: retry succeeds
    CHECK_EQ(query(addr + kPg).type, kTypeAlias);
    CHECK_EQ(query(addr + 3 * kPg).type, kTypeAlias);
    CHECK_EQ(touch(addr + kPg, true), 1);
    CHECK_EQ(touch(addr + 3 * kPg, true), 1);
    word_at(addr + kPg)[0] = 0x1111u;
    word_at(addr + 3 * kPg)[0] = 0x2222u;
    CHECK_EQ(word_at(addr + kPg)[0], 0x1111u);
    CHECK_EQ(word_at(addr + 3 * kPg)[0], 0x2222u);
    CHECK_EQ(word_at(addr)[0], 0xBEEFu);
    CHECK_EQ(word_at(addr + 2 * kPg)[0], 0xCAFEu);
    CHECK_EQ(svc(0x2D, addr, kGranule).rc, 0u);

    // A reserve failure in the next granule rolls back new pages committed into an existing granule.
    CHECK_EQ(svc(0x2C, addr, kPg).rc, 0u);
    *word_at(addr) = 0x1357u;
    nxrt::svc_memory_set_physical_fail_for_tests(1, 0);
    CHECK_EQ(svc(0x2C, addr, 2 * kGranule).rc, kRcD001);
    nxrt::svc_memory_set_physical_fail_for_tests(0, 0);
    CHECK_EQ(query(addr).type, kTypeAlias);
    CHECK_EQ(word_at(addr)[0], 0x1357u);
    CHECK_EQ(query(addr + kPg).type, kTypeFree);
    CHECK_EQ(touch(addr + kPg, false), 0);
    CHECK_EQ(query(addr + kGranule).type, kTypeFree);
    CHECK_EQ(svc(0x2D, addr, kPg).rc, 0u);
    teardown();
}

// Windows file views need 64 KiB alignment, so a page-aligned address below that keeps the documented single-view copy fallback.
NXTEST(shared_memory_unaligned_view_uses_copy_fallback) {
    setup();
    Call r = svc(0x50, 0, 0x2000, 3, 3);
    CHECK_EQ(r.rc, 0u);
    const uint32_t h = static_cast<uint32_t>(r.x1);
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    REQUIRE(s != nullptr);
    const uint64_t host = s->host;
    uint32_t* hw = reinterpret_cast<uint32_t*>(host);
    hw[0] = 0xABCDEF01u;
    const uint64_t a = mem::kAliasBase + 0x11000;  // page aligned, not 64 KiB aligned
    const uint64_t b = mem::kAliasBase + 0x20000;
    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);
    CHECK_EQ(word_at(a)[0], 0xABCDEF01u);
    CHECK_EQ(svc(0x13, h, b, 0x2000, 3).rc, kRcFA01);  // the fallback stays single-view
    word_at(a)[1] = 0x12345678u;
    kernel::with_shared_memory_host(*s, [&](uint64_t p) { reinterpret_cast<uint32_t*>(p)[2] = 0xCAFEBABEu; });
    CHECK_EQ(word_at(a)[2], 0xCAFEBABEu);  // services write into the active copy view
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    CHECK_EQ(s->host, host);
    CHECK_EQ(hw[1], 0x12345678u);  // the copy view's writes came back into the section
    CHECK_EQ(hw[2], 0xCAFEBABEu);
    CHECK_EQ(svc(0x13, h, a, 0x2000, 3).rc, 0u);
    CHECK_EQ(svc(0x14, h, a, 0x2000).rc, 0u);
    teardown();
}

NXTEST(shared_memory_views_reject_wrong_object_and_overlap) {
    setup();
    Call r1 = svc(0x50, 0, 0x20000, 3, 3);
    Call r2 = svc(0x50, 0, 0x20000, 3, 3);
    REQUIRE(r1.rc == 0u && r2.rc == 0u);
    const uint32_t h1 = static_cast<uint32_t>(r1.x1);
    const uint32_t h2 = static_cast<uint32_t>(r2.x1);
    const uint64_t a = mem::kAliasBase + 0x30000;
    CHECK_EQ(svc(0x13, h1, a, 0x20000, 3).rc, 0u);
    CHECK_EQ(svc(0x13, h2, a, 0x20000, 3).rc, kRcD401);          // same address is occupied
    CHECK_EQ(svc(0x13, h2, a + 0x10000, 0x20000, 3).rc, kRcD401);  // overlapping range is refused
    CHECK_EQ(svc(0x14, h2, a, 0x20000).rc, kRcD401);               // another object cannot unmap this view
    CHECK_EQ(query(a).type, 0x06u);
    CHECK_EQ(svc(0x14, h1, a, 0x20000).rc, 0u);
    CHECK_EQ(touch(a, false), 0);
    teardown();
}

NXTEST(shared_memory_backing_released_on_destruction) {
    setup();
    uint64_t host = 0;
    {
        auto s = std::make_shared<kernel::KSharedMemory>();
        s->size = 0x1000;
        REQUIRE(s->create_backing());
        host = s->host;
        REQUIRE(host != 0);
        nxrt::platform::PageState st{};
        nxrt::platform::PageProtect pr{};
        uint64_t rb = 0, rs = 0;
        CHECK(nxrt::platform::page_query(host, &st, &pr, &rb, &rs));
        CHECK(st == nxrt::platform::PageState::Commit);
    }
    nxrt::platform::PageState st{};
    uint64_t rb = 0, rs = 0;
    const bool ok = nxrt::platform::page_query(host, &st, nullptr, &rb, &rs);
    CHECK(!ok || st == nxrt::platform::PageState::Free);  // the host view is gone after the object dies
    teardown();
}

NXTEST(flush_calls_return_zero) {
    setup();
    CHECK_EQ(svc(0x2A).rc, 0u);
    CHECK_EQ(svc(0x2B, mem::kHeapBase, kPg).rc, 0u);
    teardown();
}

NXTEST(svc_call_count_counts_memory_calls) {
    setup();
    const uint64_t before = nxrt::svc_call_count(0x01);
    CHECK_EQ(svc(0x01, 0, 2 * kMiB).rc, 0u);
    CHECK_EQ(svc(0x01, 0, 4 * kMiB).rc, 0u);
    CHECK_EQ(nxrt::svc_call_count(0x01) - before, 2ull);
    teardown();
}
