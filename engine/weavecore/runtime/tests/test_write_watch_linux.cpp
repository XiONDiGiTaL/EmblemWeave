// SPDX-License-Identifier: GPL-3.0-or-later
// Linux write-watch regressions: heap pages above the old 4 GiB limit, late writes after an ImportFreeze, and the
// page_query path with the heap page table bypassed.
#ifndef _WIN32

#include <atomic>
#include <chrono>
#include <cstdint>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/memory.h"
#include "nxrt/platform.h"
#include "nxrt/write_watch.h"
#include "test_framework.h"

NXTEST_GROUP(write_watch_linux)

namespace {

namespace mem = nxrt::mem;
namespace ww = nxrt::mem::ww;
constexpr uint64_t kPg = 4096;
constexpr uint64_t kHeap = 6ull << 30;
constexpr uint64_t kHighOff = 5ull << 30;   // above the old 4 GiB constant
constexpr uint32_t kProtRead = 1u, kProtWrite = 2u;

uint32_t prot_of(uint64_t addr) {
    return nxrt::platform::page_protect(addr) & 0xFFu;
}

uint64_t setup_high_heap() {
    mem::shutdown();
    if (!mem::init() || !mem::heap_create(kHeap)) return 0;
    if (!mem::heap_commit(kHighOff, 4 * kPg)) return 0;
    return mem::kHeapBase + kHighOff;
}

}  // namespace

NXTEST(high_heap_pages_above_4gib_are_tracked_and_retired) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    ww::Region* r = ww::region_create(base, 4 * kPg, "high heap test");
    REQUIRE(r != nullptr);
    REQUIRE(ww::arm(r, 0, 4));
    CHECK_EQ(prot_of(base + 2 * kPg), kProtRead);

    const uint64_t faults0 = ww::faults();
    *reinterpret_cast<volatile uint32_t*>(base + 2 * kPg) = 0x1234u;
    CHECK_EQ(*reinterpret_cast<volatile uint32_t*>(base + 2 * kPg), 0x1234u);
    CHECK_EQ(ww::faults(), faults0 + 1);
    CHECK(!ww::page_valid(r, 2));
    CHECK_EQ(prot_of(base + 2 * kPg), kProtRead | kProtWrite);
    std::vector<uint64_t> written;
    ww::take_written(r, written);
    CHECK(written.size() == 1 && written[0] == 2);

    CHECK(!ww::is_retired_page(base + 2 * kPg));
    REQUIRE(ww::arm(r, 2, 1));   // arm it again so region_destroy has a page to retire
    ww::region_destroy(r);
    CHECK(ww::is_retired_page(base + 2 * kPg));
    CHECK(ww::describe_page(base + 2 * kPg).find("retired-page history=1") != std::string::npos);
    mem::shutdown();
}

NXTEST(late_write_retry_covers_high_heap_pages) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    CHECK(ww::late_write_retry_for_test(base));
    REQUIRE(mem::protect(base, kPg, mem::Prot::R));
    CHECK(!ww::late_write_retry_for_test(base));
    REQUIRE(mem::protect(base, kPg, mem::Prot::RW));
    CHECK(ww::late_write_retry_for_test(base));
    mem::shutdown();
}

NXTEST(import_freeze_covers_high_heap_pages_with_and_without_table) {
    for (const char* table : {"1", "0"}) {
        nxrt::config_set("memory", "freeze_table", table);
        const uint64_t page = setup_high_heap();
        REQUIRE(page != 0);
        const uint64_t hits0 = ww::freeze_table_hits();
        std::atomic<bool> wrote{false};
        std::thread writer;
        {
            const ww::ImportFreeze fz(reinterpret_cast<void*>(page), kPg);
            CHECK_EQ(prot_of(page), kProtRead);
            writer = std::thread([&] {
                *reinterpret_cast<volatile uint8_t*>(page) = 0x5a;
                wrote.store(true);
            });
            std::this_thread::sleep_for(std::chrono::milliseconds(50));
            CHECK(!wrote.load());
        }
        writer.join();
        CHECK(wrote.load());
        CHECK_EQ(*reinterpret_cast<volatile uint8_t*>(page), 0x5au);
        CHECK_EQ(prot_of(page), kProtRead | kProtWrite);
        CHECK_EQ(ww::freeze_table_hits() - hits0, std::string(table) == "1" ? 1ull : 0ull);
        mem::shutdown();
    }
    nxrt::config_set("memory", "freeze_table", "1");
}

NXTEST(region_create_refuses_outside_ranges_and_wraparound) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    const uint64_t reserved = mem::heap_reserved();
    CHECK(ww::region_create(0, kPg, "zero page") == nullptr);
    CHECK(ww::region_create(base, 0, "empty") == nullptr);
    CHECK(ww::region_create(mem::kHeapBase - kPg, kPg, "below the heap") == nullptr);
    CHECK(ww::region_create(mem::kHeapBase + reserved, kPg, "past the heap") == nullptr);
    CHECK(ww::region_create(mem::kHeapBase + reserved - kPg, 2 * kPg, "crosses the heap end") == nullptr);
    // Ranges whose size wraps addr + size (and the old addr + size + kPage - 1) must be refused, not rounded into a
    // region that starts at a huge page-aligned address.
    CHECK(ww::region_create(UINT64_MAX - 10, 64, "wraps at the top") == nullptr);
    CHECK(ww::region_create(UINT64_MAX - kPg + 1, kPg, "wraps at a page end") == nullptr);
    CHECK(ww::region_create(UINT64_MAX - 2 * kPg + 1, 2 * kPg, "wraps while rounding") == nullptr);
    ww::Region* rounded = ww::region_create(base + 1, kPg, "unaligned start");
    REQUIRE(rounded != nullptr);
    CHECK_EQ(ww::region_base(rounded), base);
    CHECK_EQ(ww::region_pages(rounded), 2ull);
    ww::region_destroy(rounded);
    ww::Region* tail = ww::region_create(mem::kHeapBase + reserved - 1, 1, "last heap byte");
    REQUIRE(tail != nullptr);
    CHECK_EQ(ww::region_base(tail), mem::kHeapBase + reserved - kPg);
    CHECK_EQ(ww::region_pages(tail), 1ull);
    ww::region_destroy(tail);
    mem::shutdown();
}

NXTEST(page_query_maps_each_protection_transition_to_one_page_protect_value) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    using nxrt::platform::PageProtect;
    using nxrt::platform::PageState;
    auto query = [](uint64_t addr, PageState& state, PageProtect& protect, uint64_t& region_base, uint64_t& region_size) {
        state = PageState::Free;
        protect = PageProtect::NoAccess;
        region_base = region_size = 0;
        return nxrt::platform::page_query(addr, &state, &protect, &region_base, &region_size);
    };
    PageState state;
    PageProtect protect;
    uint64_t region_base = 0, region_size = 0;
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(state == PageState::Commit);
    CHECK(protect == PageProtect::ReadWrite);
    CHECK(region_base <= base && base < region_base + region_size);
    REQUIRE(mem::protect(base, kPg, mem::Prot::R));
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(protect == PageProtect::ReadOnly);
    CHECK_EQ(prot_of(base), kProtRead);
    REQUIRE(mem::protect(base, kPg, mem::Prot::RX));
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(protect == PageProtect::ExecuteRead);
    CHECK_EQ(prot_of(base), kProtRead | 0x4u);
    REQUIRE(nxrt::platform::protect(reinterpret_cast<void*>(base), kPg, nxrt::platform::PROT_EXEC));
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(protect == PageProtect::Execute);
    CHECK_EQ(prot_of(base), 0x4u);
    REQUIRE(nxrt::platform::protect(reinterpret_cast<void*>(base), kPg, nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE | nxrt::platform::PROT_EXEC));
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(protect == PageProtect::ExecuteReadWrite);
    REQUIRE(mem::protect(base, kPg, mem::Prot::None));
    REQUIRE(query(base, state, protect, region_base, region_size));
    CHECK(protect == PageProtect::NoAccess);
    CHECK_EQ(prot_of(base), 0u);
    REQUIRE(mem::protect(base, kPg, mem::Prot::RW));
    // Unmapped addresses report failure, and an unaligned address resolves to the mapping that holds its page.
    CHECK(!query(0, state, protect, region_base, region_size));
    CHECK(!query(UINT64_MAX - 1, state, protect, region_base, region_size));
    CHECK(query(base + kPg / 2, state, protect, region_base, region_size));
    CHECK(region_base <= base + kPg / 2 && base + kPg / 2 < region_base + region_size);
    mem::shutdown();
}

NXTEST(arm_refuses_out_of_range_uncommitted_and_read_only_pages) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    ww::Region* r = ww::region_create(base, 4 * kPg, "arm bounds");
    REQUIRE(r != nullptr);
    CHECK(!ww::arm(nullptr, 0, 1));
    CHECK(!ww::arm(r, 0, 0));
    CHECK(!ww::arm(r, 0, 5));
    CHECK(!ww::arm(r, 4, 1));
    CHECK(!ww::arm(r, 3, 2));
    // Pages that were never committed cannot be armed, and the failed arm leaves them untouched.
    ww::Region* spare = ww::region_create(base + 4 * kPg, 2 * kPg, "uncommitted pages");
    REQUIRE(spare != nullptr);
    CHECK(!ww::arm(spare, 0, 1));
    CHECK_EQ(prot_of(base + 4 * kPg), 0u);
    CHECK(!ww::all_armed(spare, 0, 1));
    ww::region_destroy(spare);
    // A read-only heap page belongs to its caller, not to write-watch: arming it must fail rather than turn its
    // write faults into write-watch faults.
    REQUIRE(mem::protect(base, kPg, mem::Prot::R));
    CHECK(!ww::arm(r, 0, 1));
    CHECK_EQ(prot_of(base), kProtRead);
    CHECK(!ww::all_armed(r, 0, 1));
    REQUIRE(mem::protect(base, kPg, mem::Prot::RW));
    // A valid sub-range arms only its own pages.
    REQUIRE(ww::arm(r, 1, 2));
    CHECK(ww::all_armed(r, 1, 2));
    CHECK(!ww::all_armed(r, 0, 3));
    CHECK_EQ(prot_of(base), kProtRead | kProtWrite);
    CHECK_EQ(prot_of(base + kPg), kProtRead);
    CHECK_EQ(prot_of(base + 2 * kPg), kProtRead);
    CHECK_EQ(prot_of(base + 3 * kPg), kProtRead | kProtWrite);
    ww::region_destroy(r);
    CHECK_EQ(prot_of(base + kPg), kProtRead | kProtWrite);
    CHECK_EQ(prot_of(base + 2 * kPg), kProtRead | kProtWrite);
    mem::shutdown();
}

NXTEST(late_write_retry_accepts_only_writable_heap_pages) {
    const uint64_t base = setup_high_heap();
    REQUIRE(base != 0);
    CHECK(!ww::late_write_retry_for_test(0));
    CHECK(!ww::late_write_retry_for_test(mem::kHeapBase - 1));
    CHECK(!ww::late_write_retry_for_test(mem::kHeapBase + mem::heap_reserved()));
    CHECK(!ww::late_write_retry_for_test(UINT64_MAX));
    CHECK(!ww::late_write_retry_for_test(base + 4 * kPg));   // inside the heap but not committed
    CHECK(ww::late_write_retry_for_test(base));               // committed read-write heap page
    REQUIRE(mem::protect(base, kPg, mem::Prot::R));
    CHECK(!ww::late_write_retry_for_test(base));
    REQUIRE(mem::protect(base, kPg, mem::Prot::RW));
    CHECK(ww::late_write_retry_for_test(base));
    mem::shutdown();
}

#endif  // !_WIN32
