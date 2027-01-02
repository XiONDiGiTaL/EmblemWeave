// SPDX-License-Identifier: GPL-3.0-or-later
// Native tests for the NX_GUEST_PAGED guest address space (src/mem/guest_paged.cpp).
// The same translation unit is compiled with -DNX_GUEST_PAGED and linked with nxrt::guest helpers, so this exercises the
// exact code path the wasm64 web build uses, without requiring Emscripten or a browser.
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/guest_memory.h"
#include "nxrt/guest_paged.h"
#include "nxrt/memory.h"
#include "nxrt/platform.h"

extern "C" void nx_guest_host_read(const void* p, void* dst, size_t n);
extern "C" void nx_guest_host_write(void* p, const void* src, size_t n);

namespace gp = nxrt::guestpaged;
namespace guest = nxrt::guest;

namespace {

struct Unmapped : std::runtime_error {
    explicit Unmapped(uint64_t a) : std::runtime_error("unmapped " + std::to_string(a)) {}
};

int failures = 0;
#define CHECK_TRUE(x)                                                                   \
    do {                                                                                \
        if (!(x)) {                                                                     \
            std::fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #x);           \
            ++failures;                                                                 \
        }                                                                               \
    } while (0)
#define CHECK_EQ(a, b)                                                                  \
    do {                                                                                \
        auto _a = (a);                                                                  \
        auto _b = (b);                                                                  \
        if (!(_a == _b)) {                                                              \
            std::fprintf(stderr, "FAIL %s:%d: %s == %s\n", __FILE__, __LINE__, #a, #b); \
            ++failures;                                                                 \
        }                                                                               \
    } while (0)

constexpr uint64_t kWasm64HostMemoryLimit = 0x200000000ull;  // 8 GiB host memory ceiling in web/c1 (MAXIMUM_MEMORY)
static_assert(NX_GUEST_PAGE_BASE >= kWasm64HostMemoryLimit, "guest window must be above the wasm64 host heap");
static_assert(NX_GUEST_PAGE_BASE <= nxrt::mem::kAliasBase, "guest window must cover the alias region");
static_assert(NX_GUEST_PAGE_LIMIT >= nxrt::mem::kKernelBase + nxrt::mem::kKernelSize,
              "guest window must cover the stack/kernel address space");
constexpr uint64_t kFixed = NX_GUEST_PAGE_BASE + 0x1000000000ull;  // 64 GiB into the window
constexpr uint64_t kPage = 4096;
constexpr size_t kChunk = 65536;

void throw_unmapped(uint64_t a) { throw Unmapped(a); }

template <typename Fn>
bool throws_unmapped(Fn fn) {
    try {
        fn();
    } catch (const Unmapped&) {
        return true;
    }
    return false;
}

// ---- fixed (stack/kernel-like) reservation tests ---------------------------------------------------------------
void test_fixed_commit_access_cross_chunk() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    void* r = gp::reserve_fixed(reinterpret_cast<void*>(kFixed), 4 * kChunk);
    CHECK_TRUE(r == reinterpret_cast<void*>(kFixed));
    // Overlapping reservation is refused.
    CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(kFixed + kChunk), kChunk) == nullptr);
    // Uncommitted access traps; commit state is Reserve.
    nxrt::platform::PageState st{};
    nxrt::platform::PageProtect pr{};
    uint64_t rb = 0, rs = 0;
    CHECK_TRUE(gp::page_query(kFixed, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Reserve);
    CHECK_TRUE(throws_unmapped([] { (void)nx_guest_ld64(kFixed); }));

    CHECK_TRUE(gp::commit(kFixed + kChunk - kPage, 2 * kPage, nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE));
    CHECK_TRUE(gp::page_query(kFixed + kChunk - kPage, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Commit);
    CHECK_TRUE(pr == nxrt::platform::PageProtect::ReadWrite);
    // Host pointer must be in host memory, not the guest address (the window is above the host heap).
    void* host = nx_guest_host(kFixed + kChunk - kPage);
    CHECK_TRUE(reinterpret_cast<uintptr_t>(host) != kFixed + kChunk - kPage);
    CHECK_TRUE((reinterpret_cast<uintptr_t>(host) & (kChunk - 1)) <= kChunk - 8);  // points into a 64 KiB host chunk

    const uint8_t pattern[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    guest::write_from_host(kFixed + kChunk - 4, pattern, sizeof pattern);  // crosses 64 KiB chunk boundary
    uint8_t back[8] = {};
    guest::read_to_host(kFixed + kChunk - 4, back, sizeof back);
    CHECK_EQ(std::memcmp(pattern, back, sizeof pattern), 0);

    // Cross-chunk copy/fill, including overlapping memmove semantics.
    const uint64_t a = kFixed + kChunk - kPage;
    guest::fill(a, 0xA5, 2 * kPage);
    CHECK_EQ(guest::load<uint8_t>(a), 0xA5u);
    CHECK_EQ(guest::load<uint8_t>(a + 2 * kPage - 1), 0xA5u);
    for (size_t i = 0; i < 2 * kPage; ++i) guest::store<uint8_t>(a + i, static_cast<uint8_t>(i * 7 + 3));
    guest::copy_guest_to_guest(a + 1, a, 2 * kPage - 1);  // overlapping, forward by 1, crosses chunk
    for (size_t i = 0; i < 2 * kPage - 1; ++i)
        CHECK_EQ(guest::load<uint8_t>(a + 1 + i), static_cast<uint8_t>(i * 7 + 3));
    guest::copy_guest_to_guest(a, a + 1, 2 * kPage - 1);  // overlapping, backward by 1
    for (size_t i = 0; i < 2 * kPage - 1; ++i)
        CHECK_EQ(guest::load<uint8_t>(a + i), static_cast<uint8_t>(i * 7 + 3));
    std::string cs = guest::cstr(a, 16);
    CHECK_TRUE(cs.size() <= 16);

    // Invalid ranges / overflow never touch memory.
    CHECK_TRUE(!gp::commit(UINT64_MAX - 0xFFF, 0x2000, 3));
    CHECK_TRUE(gp::commit(kFixed, 0, 3));  // empty commit is a no-op
    CHECK_TRUE(!gp::commit(kFixed + 3 * kChunk, 2 * kChunk, 3));  // extends past the fixed reservation
    CHECK_TRUE(!gp::decommit(UINT64_MAX - 0xFFF, 0x2000));
    CHECK_TRUE(gp::decommit(kFixed, 0));
    CHECK_TRUE(!gp::protect(UINT64_MAX - 0xFFF, 0x2000, 1));
    CHECK_TRUE(!gp::reserve_fixed(reinterpret_cast<void*>(0x1000), kChunk));
    CHECK_TRUE(!gp::release_fixed(reinterpret_cast<void*>(kFixed), 0));
    CHECK_TRUE(!gp::release_fixed(reinterpret_cast<void*>(kFixed), static_cast<size_t>(UINT64_MAX)));
    CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(kFixed + kChunk), kChunk) == nullptr);  // huge release must not erase range
    CHECK_TRUE(!guest::copy_checked(0x1000, a, 8));  // below the paged guest window
    CHECK_TRUE(!guest::copy_checked(UINT64_MAX - 4, NX_GUEST_PAGE_BASE, 16));
    CHECK_TRUE(guest::copy_checked(a, a, 16));  // empty/no-op is valid

    // Decommit clears and uncommits; commit again yields zero pages.
    CHECK_TRUE(gp::decommit(a, 2 * kPage));
    CHECK_TRUE(throws_unmapped([] { (void)nx_guest_ld32(kFixed + kChunk - kPage); }));
    CHECK_TRUE(gp::commit(a, 2 * kPage, 3));
    for (uint64_t off = 0; off < 2 * kPage; off += 8) CHECK_EQ(nx_guest_ld64(a + off), 0ull);

    // Repeated reserve/commit/decommit/release cycles keep chunk accounting balanced.
    for (int i = 0; i < 100; ++i) {
        const uint64_t addr = kFixed + kChunk * (i % 3);
        CHECK_TRUE(gp::commit(addr, kPage, 3));
        guest::store<uint64_t>(addr, static_cast<uint64_t>(i));
        CHECK_EQ(guest::load<uint64_t>(addr), static_cast<uint64_t>(i));
        CHECK_TRUE(gp::decommit(addr, kPage));
    }
    CHECK_TRUE(gp::release_fixed(reinterpret_cast<void*>(kFixed), 4 * kChunk));
    CHECK_TRUE(gp::chunk_bytes() == 0);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Guest window is disjoint from the wasm64 host heap, so host and guest pointers cannot overlap --------------
void test_guest_window_disjoint_from_host_heap() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    const uint64_t host_addrs[] = {0, 0x1000, 0x100000000ull, 0x180000000ull,
                                   kWasm64HostMemoryLimit - kChunk, kWasm64HostMemoryLimit - 1};
    uint8_t buf[16] = {};
    for (uint64_t h : host_addrs) {
        CHECK_TRUE(!gp::contains(h));
        CHECK_TRUE(!guest::range_sane(h, sizeof buf));
        CHECK_TRUE(throws_unmapped([&] { (void)nx_guest_host(h); }));
        CHECK_TRUE(throws_unmapped([&] { nx_guest_read(h, buf, sizeof buf); }));
        CHECK_TRUE(throws_unmapped([&] { nx_guest_write(h, buf, sizeof buf); }));
    }
    // The range below the guest window (including the old 4 GiB base) is never translated; the base itself is valid.
    CHECK_TRUE(!gp::contains(NX_GUEST_PAGE_BASE - 1));
    CHECK_TRUE(throws_unmapped([&] { (void)nx_guest_host(NX_GUEST_PAGE_BASE - 1); }));
    CHECK_TRUE(gp::contains(NX_GUEST_PAGE_BASE));
    CHECK_TRUE(!gp::contains(NX_GUEST_PAGE_LIMIT));

    // Host-pointer helpers keep treating host buffers (including chunk-straddling ones) as host memory: no host
    // address may be mistaken for a tracked guest chunk while the ranges are disjoint.
    std::vector<uint8_t> host(2 * kChunk, 0x5A);
    host[kChunk - 8] = 0xA5;
    uint8_t out[16] = {};
    nx_guest_host_read(host.data() + kChunk - 8, out, sizeof out);
    CHECK_EQ(out[0], 0xA5u);
    CHECK_EQ(out[8], 0x5Au);
    const uint8_t pattern[16] = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    nx_guest_host_write(host.data() + kChunk - 8, pattern, sizeof pattern);
    CHECK_EQ(host[kChunk - 8], 0u);
    CHECK_EQ(host[kChunk], 8u);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Out-of-window bounds and reverse host-chunk mappings after chunk reuse --------------------------------------
void test_out_of_window_and_reverse_mapping() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    uint8_t buf[16] = {};
    const uint64_t end = NX_GUEST_PAGE_LIMIT;
    CHECK_TRUE(throws_unmapped([&] { nx_guest_read(end, buf, 8); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_read(end + kChunk, buf, 8); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_read(UINT64_MAX - 3, buf, 8); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_write(end, buf, 8); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_write(end - 4, buf, 8); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_read(NX_GUEST_PAGE_BASE - 8, buf, 8); }));

    auto exercise = [&](bool viaDecommit) {
        gp::reset_for_tests();
        gp::set_unmapped_handler(throw_unmapped);
        const uint64_t A = kFixed;
        CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(A), kChunk) != nullptr);
        CHECK_TRUE(gp::commit(A, kChunk, 3));
        uint8_t* hostA = static_cast<uint8_t*>(nx_guest_host(A));
        CHECK_TRUE(hostA != nullptr);
        if (viaDecommit) CHECK_TRUE(gp::decommit(A, kChunk));
        CHECK_TRUE(gp::release_fixed(reinterpret_cast<void*>(A), kChunk));

        // The freed slab chunk is reused for a new guest chunk B. The old host pointer must now resolve through B, not
        // through a stale reverse-map entry for A (which is unmapped and would trap).
        const uint64_t B = kFixed + 0x40000000ull;  // 1 GiB above kFixed, still inside the window
        CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(B), 2 * kChunk) != nullptr);
        CHECK_TRUE(gp::commit(B, 2 * kChunk, 3));
        uint8_t* hostB = static_cast<uint8_t*>(nx_guest_host(B));
        CHECK_EQ(hostB, hostA);
        const uint8_t pat[16] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16};
        guest::write_from_host(B + kChunk - 8, pat, sizeof pat);
        uint8_t out[16] = {};
        nx_guest_host_read(hostA + kChunk - 8, out, sizeof out);
        CHECK_EQ(std::memcmp(out, pat, sizeof pat), 0);
        const uint8_t pat2[16] = {16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1};
        nx_guest_host_write(hostA + kChunk - 8, pat2, sizeof pat2);
        guest::read_to_host(B + kChunk - 8, out, sizeof out);
        CHECK_EQ(std::memcmp(out, pat2, sizeof pat2), 0);
        CHECK_TRUE(gp::release_fixed(reinterpret_cast<void*>(B), 2 * kChunk));
        CHECK_TRUE(gp::chunk_bytes() == 0);
    };
    exercise(false);
    exercise(true);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Section views (heap_alias / MapMemory-like) ---------------------------------------------------------------
void test_section_views_aliases_and_restore() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    const uint64_t sec_size = 4 * kChunk;
    gp::Section* sec = gp::section_create(sec_size);
    CHECK_TRUE(sec != nullptr);
    CHECK_TRUE(gp::section_create(0) == nullptr);
    CHECK_TRUE(gp::section_create(kPage) == nullptr);  // must be 64 KiB aligned
    const uint64_t view = NX_GUEST_PAGE_BASE;
    CHECK_TRUE(gp::section_map_view(sec, view, 0, sec_size, true) == view);
    // Overlap is rejected, unaligned offset/size rejected, out-of-range rejected.
    CHECK_TRUE(gp::section_map_view(sec, view + kPage, 0, kPage, true) == 0);
    CHECK_TRUE(gp::section_map_view(sec, 0, kPage, kChunk, true) == 0);
    CHECK_TRUE(gp::section_map_view(sec, 0, 0, sec_size + kChunk, true) == 0);
    nxrt::platform::PageState st{};
    nxrt::platform::PageProtect pr{};
    uint64_t rb = 0, rs = 0;
    CHECK_TRUE(gp::page_query(view, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Reserve);
    CHECK_TRUE(throws_unmapped([] { (void)nx_guest_ld32(view); }));

    // Commit a range crossing a 64 KiB chunk boundary; first access materialises the shared chunk lazily.
    const uint64_t off = kChunk - kPage;
    CHECK_TRUE(gp::commit(view + off, 2 * kPage, 3));
    nx_guest_st64(view + off, 0x1122334455667788ull);
    CHECK_EQ(nx_guest_ld64(view + off + kPage), 0ull);
    nx_guest_st64(view + off + kPage, 0xCAFEBABED00DFEEDull);
    CHECK_EQ(nx_guest_ld64(view + off), 0x1122334455667788ull);

    // Second alias view of the same section pages shares the materialised host chunk.
    const uint64_t view2 = NX_GUEST_PAGE_BASE + 0x200000000ull;
    CHECK_TRUE(gp::section_map_view(sec, view2, 0, sec_size, true) == view2);
    CHECK_EQ(nx_guest_ld64(view2 + off), 0x1122334455667788ull);
    nx_guest_st32(view2 + off, 0xAABBCCDDu);
    CHECK_EQ(nx_guest_ld32(view + off), 0xAABBCCDDu);
    // Uncommitted pages within the materialised chunk remain logically uncommitted in page_query.
    CHECK_TRUE(gp::page_query(view + 0x1000, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Reserve);

    // Unmapping one view removes only its translations; the other view keeps working.
    CHECK_TRUE(gp::section_unmap_view(view, sec_size));
    CHECK_TRUE(throws_unmapped([] { (void)nx_guest_ld32(view + kChunk - kPage); }));
    CHECK_EQ(nx_guest_ld32(view2 + off), 0xAABBCCDDu);
    CHECK_TRUE(!gp::section_unmap_view(view, sec_size));  // already gone
    CHECK_TRUE(gp::section_protect(view2, sec_size, false));
    CHECK_TRUE(gp::page_query(view2 + off, &st, &pr, &rb, &rs));
    CHECK_TRUE(pr == nxrt::platform::PageProtect::ReadOnly);
    CHECK_TRUE(gp::section_protect(view2, sec_size, true));

    // Decommit zeroes and releases the chunk when its last page goes away; recommit is zero again.
    CHECK_TRUE(gp::decommit(view2 + off, 2 * kPage));
    CHECK_TRUE(throws_unmapped([] { (void)nx_guest_ld64(view2 + kChunk - kPage); }));
    CHECK_TRUE(gp::page_query(view2 + off, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Reserve);
    CHECK_TRUE(gp::chunk_bytes() == 0);
    CHECK_TRUE(gp::commit(view2 + off, 2 * kPage, 3));
    CHECK_EQ(nx_guest_ld64(view2 + off), 0ull);
    CHECK_EQ(nx_guest_ld64(view2 + off + kPage), 0ull);

    // Repeated map/unmap cycles do not leak chunks.
    for (int i = 0; i < 200; ++i) {
        const uint64_t v = NX_GUEST_PAGE_BASE + 0x400000000ull + static_cast<uint64_t>(i % 4) * kChunk * 8;
        CHECK_TRUE(gp::section_map_view(sec, v, 0, kChunk, true) == v);
        CHECK_TRUE(gp::commit(v + 0x1000, kPage, 3));
        nx_guest_st32(v + 0x1000, static_cast<uint32_t>(i));
        CHECK_EQ(nx_guest_ld32(v + 0x1000), static_cast<uint32_t>(i));
        CHECK_TRUE(gp::decommit(v + 0x1000, kPage));
        CHECK_TRUE(gp::section_unmap_view(v, kChunk));
    }
    gp::section_destroy(sec);
    CHECK_TRUE(gp::chunk_bytes() == 0);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Read-only shared-memory views trap guest writes while the writable service view still updates the pages -----------
void test_readonly_shared_view_faults_while_service_writes() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    const uint64_t sec_size = 2 * kChunk;
    gp::Section* sec = gp::section_create(sec_size);
    CHECK_TRUE(sec != nullptr);
    const uint64_t ro = NX_GUEST_PAGE_BASE + 0x600000000ull;
    const uint64_t svc = ro + 0x400000000ull;
    CHECK_TRUE(gp::section_map_view(sec, ro, 0, sec_size, false) == ro);
    CHECK_TRUE(gp::commit(ro, sec_size, 3));

    // A write to a read-only view faults even before its chunk is materialised (the lazy resolve path).
    const uint8_t buf[16] = {};
    CHECK_TRUE(throws_unmapped([&] { (void)nx_guest_host_w(ro); }));   // first touch, before any read
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st64(ro, 0x1111222233334444ull); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_write(ro + 4, buf, sizeof buf); }));
    CHECK_EQ(nx_guest_ld64(ro), 0ull);   // materialised through the read-only view: reads still work

    // Map a writable service view of the same section pages after the read-only chunk is materialised.
    CHECK_TRUE(gp::section_map_view(sec, svc, 0, sec_size, true) == svc);
    nx_guest_st64(svc, 0x1122334455667788ull);
    CHECK_EQ(nx_guest_ld64(ro), 0x1122334455667788ull);   // guest reads see service writes

    // Every guest store size/helper faults through the read-only view and leaves the bytes untouched.
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st64(ro, 0xDEADBEEFCAFEBABEull); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st32(ro + 4, 0xDEADBEEFu); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st16(ro + 5, 0xBEEFu); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st8(ro + 6, 0xABu); }));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_write(ro, buf, sizeof buf); }));
    CHECK_TRUE(throws_unmapped([&] { guest::store<uint32_t>(ro, 0x01020304u); }));
#if defined(NX_INLINE_MEM)
    CHECK_TRUE(throws_unmapped([&] { wr32(ro, 0x01020304u); }));   // inline fast-store path
#endif
    CHECK_TRUE(throws_unmapped([&] { (void)nx_guest_host_w(ro); }));   // atomic/exclusive store path
    CHECK_TRUE(throws_unmapped([&] { nx_guest_host_write(nx_guest_host(ro), buf, sizeof buf); }));   // NVN host-pointer write
    CHECK_EQ(nx_guest_ld64(ro), 0x1122334455667788ull);
    CHECK_TRUE(throws_unmapped([&] { nx_guest_write(ro + kChunk - 8, buf, sizeof buf); }));   // cross-chunk

    // Service writes keep working: through its writable view, through guest helpers on that view, and through a raw host
    // pointer (nx_guest_host masks the read-only tag by design).
    nx_guest_st32(svc + kPage, 0xAABBCCDDu);
    CHECK_EQ(nx_guest_ld32(ro + kPage), 0xAABBCCDDu);
    const uint64_t host_word = 0xCAFEBABED00DFEEDull;
    std::memcpy(nx_guest_host(svc), &host_word, sizeof host_word);
    CHECK_EQ(nx_guest_ld64(ro), host_word);

    // Reprotecting one view changes only its page-table entries; the service view stays writable.
    CHECK_TRUE(gp::section_protect(ro, sec_size, true));
    nx_guest_st64(ro, 0x0102030405060708ull);
    CHECK_EQ(nx_guest_ld64(svc), 0x0102030405060708ull);
    CHECK_TRUE(gp::section_protect(ro, sec_size, false));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st64(ro, 0ull); }));
    nx_guest_st64(svc, 0x5555666677778888ull);
    CHECK_EQ(nx_guest_ld64(ro), 0x5555666677778888ull);

    CHECK_TRUE(gp::section_unmap_view(ro, sec_size));
    CHECK_TRUE(gp::section_unmap_view(svc, sec_size));
    gp::section_destroy(sec);
    CHECK_TRUE(gp::chunk_bytes() == 0);

    // Fixed (stack/kernel/MapSharedMemory-copy-like) reservations use the same permission tag.
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(kFixed), kChunk) != nullptr);
    CHECK_TRUE(gp::commit(kFixed, kChunk, nxrt::platform::PROT_READ));
    CHECK_EQ(nx_guest_ld32(kFixed), 0u);
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st32(kFixed, 0x12345678u); }));
    CHECK_TRUE(gp::protect(kFixed, kPage, nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE));
    nx_guest_st32(kFixed, 0x01020304u);
    CHECK_EQ(nx_guest_ld32(kFixed), 0x01020304u);
    CHECK_TRUE(gp::protect(kFixed, kPage, nxrt::platform::PROT_READ));
    CHECK_TRUE(throws_unmapped([&] { nx_guest_st32(kFixed, 0x05060708u); }));
    CHECK_EQ(nx_guest_ld32(kFixed), 0x01020304u);
    CHECK_TRUE(gp::release_fixed(reinterpret_cast<void*>(kFixed), kChunk));
    CHECK_TRUE(gp::chunk_bytes() == 0);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Auto view allocation (addr == 0) must stay inside the guest window and never underflow the page table ------
void test_section_auto_view_allocation() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    gp::Section* sec = gp::section_create(2 * kChunk);
    CHECK_TRUE(sec != nullptr);
    const uint64_t a = gp::section_map_view(sec, 0, 0, kChunk, true);
    CHECK_TRUE(a >= NX_GUEST_PAGE_BASE && a < NX_GUEST_PAGE_LIMIT);
    CHECK_TRUE((a & (kChunk - 1)) == 0);
    const uint64_t b = gp::section_map_view(sec, 0, kChunk, kChunk, true);
    CHECK_TRUE(b >= NX_GUEST_PAGE_BASE && b < NX_GUEST_PAGE_LIMIT);
    CHECK_TRUE(b != 0 && b != a && (b & (kChunk - 1)) == 0);
    // Commit and touch both auto views: this would index far out of bounds if a view landed below the window.
    CHECK_TRUE(gp::commit(a + kPage, kPage, 3));
    nx_guest_st64(a + kPage, 0x1122334455667788ull);
    CHECK_EQ(nx_guest_ld64(a + kPage), 0x1122334455667788ull);
    CHECK_TRUE(gp::commit(b + kPage, kPage, 3));
    nx_guest_st32(b + kPage, 0xAABBCCDDu);
    CHECK_EQ(nx_guest_ld32(b + kPage), 0xAABBCCDDu);
    // The two auto views map different parts of the same section, so their committed pages are independent.
    nxrt::platform::PageState st{};
    nxrt::platform::PageProtect pr{};
    uint64_t rb = 0, rs = 0;
    CHECK_TRUE(gp::page_query(a + kPage, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Commit);
    CHECK_TRUE(gp::page_query(b, &st, &pr, &rb, &rs));
    CHECK_TRUE(st == nxrt::platform::PageState::Reserve);
    CHECK_TRUE(gp::section_unmap_view(a, kChunk));
    CHECK_TRUE(gp::section_unmap_view(b, kChunk));
    gp::section_destroy(sec);
    CHECK_TRUE(gp::chunk_bytes() == 0);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

// ---- Concurrency: lazy resolve + atomic page-table publication + map/unmap churn -------------------------------
void test_concurrent_resolve_and_churn() {
    gp::reset_for_tests();
    gp::set_unmapped_handler(throw_unmapped);
    // Stable fixed region read by all threads while other threads publish/retract mappings elsewhere.
    constexpr uint64_t kStable = kFixed + 0x10000000ull;
    CHECK_TRUE(gp::reserve_fixed(reinterpret_cast<void*>(kStable), 2 * kChunk) != nullptr);
    CHECK_TRUE(gp::commit(kStable, 2 * kChunk, 3));
    constexpr uint64_t kSentinel = 0x5A5A1234DEADBEEFull;
    guest::store<uint64_t>(kStable, kSentinel);
    guest::store<uint64_t>(kStable + kChunk - 8, kSentinel);

    // Concurrent first-touch of one lazily materialised section chunk.
    gp::Section* sec = gp::section_create(2 * kChunk);
    constexpr uint64_t kConcurrentView = NX_GUEST_PAGE_BASE + 0x300000000ull;
    CHECK_TRUE(gp::section_map_view(sec, kConcurrentView, 0, 2 * kChunk, true) == kConcurrentView);
    CHECK_TRUE(gp::commit(kConcurrentView, kChunk, 3));

    std::atomic<bool> stop{false};
    std::atomic<int> errors{0};
    std::vector<std::thread> threads;
    for (int t = 0; t < 8; ++t) {
        threads.emplace_back([&, t] {
            for (int i = 0; i < 3000; ++i) {
                // Lazily resolve and write disjoint words in the same chunk.
                const uint64_t a = kConcurrentView + static_cast<uint64_t>((t * 32 + (i & 31)) * 8);
                const uint64_t v = (static_cast<uint64_t>(t) << 32) | static_cast<uint32_t>(i);
                nx_guest_st64(a, v);
                if (nx_guest_ld64(a) != v) errors.fetch_add(1);
                // Stable cross-chunk reads must never see a stale/retracted table entry.
                if (nx_guest_ld64(kStable) != kSentinel) errors.fetch_add(1);
                if (nx_guest_ld64(kStable + kChunk - 8) != kSentinel) errors.fetch_add(1);
            }
        });
    }
    // Churn independent fixed reservations: reserve/commit/decommit/release while readers use other addresses.
    for (int t = 0; t < 2; ++t) {
        threads.emplace_back([&, t] {
            for (int i = 0; i < 120; ++i) {
                const uint64_t base = kFixed + 0x20000000ull + static_cast<uint64_t>(t) * 16 * kChunk;
                if (!gp::reserve_fixed(reinterpret_cast<void*>(base), 4 * kChunk)) {
                    errors.fetch_add(1);
                    continue;
                }
                for (int c = 0; c < 4; ++c) {
                    const uint64_t a = base + static_cast<uint64_t>(c) * kChunk + kPage;
                    if (!gp::commit(a, 2 * kPage, 3)) errors.fetch_add(1);
                    nx_guest_st32(a, static_cast<uint32_t>(i + c));
                    if (nx_guest_ld32(a) != static_cast<uint32_t>(i + c)) errors.fetch_add(1);
                    if (!gp::decommit(a, 2 * kPage)) errors.fetch_add(1);
                }
                if (!gp::release_fixed(reinterpret_cast<void*>(base), 4 * kChunk)) errors.fetch_add(1);
            }
        });
    }
    (void)stop;
    for (auto& th : threads) th.join();
    CHECK_EQ(errors.load(), 0);

    // Check concurrent view map/unmap churn for distinct views on the same section.
    std::vector<std::thread> churn;
    for (int t = 0; t < 4; ++t) {
        churn.emplace_back([&, t] {
            for (int i = 0; i < 200; ++i) {
                const uint64_t v = NX_GUEST_PAGE_BASE + 0x500000000ull + static_cast<uint64_t>(t) * 8 * kChunk + static_cast<uint64_t>(i % 4) * 2 * kChunk;
                if (gp::section_map_view(sec, v, 0, kChunk, true) != v) {
                    errors.fetch_add(1);
                    continue;
                }
                nx_guest_st32(v, static_cast<uint32_t>(t * 1000 + i));  // view already committed via the shared first chunk
                if (gp::section_unmap_view(v, kChunk) == false) errors.fetch_add(1);
            }
        });
    }
    for (auto& th : churn) th.join();
    CHECK_EQ(errors.load(), 0);

    gp::section_destroy(sec);
    CHECK_TRUE(gp::release_fixed(reinterpret_cast<void*>(kStable), 2 * kChunk));
    CHECK_TRUE(gp::chunk_bytes() == 0);
    gp::set_unmapped_handler(nullptr);
    gp::reset_for_tests();
}

}  // namespace

int main() {
    test_fixed_commit_access_cross_chunk();
    test_guest_window_disjoint_from_host_heap();
    test_out_of_window_and_reverse_mapping();
    test_section_views_aliases_and_restore();
    test_readonly_shared_view_faults_while_service_writes();
    test_section_auto_view_allocation();
    test_concurrent_resolve_and_churn();
    if (failures) {
        std::fprintf(stderr, "guest_paged tests: %d failure(s)\n", failures);
        return 1;
    }
    std::printf("guest_paged tests: PASS\n");
    return 0;
}
