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

#endif  // !_WIN32
