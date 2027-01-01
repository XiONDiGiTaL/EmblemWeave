// SPDX-License-Identifier: GPL-3.0-or-later
// Inert guest write-watch / read-guard backend for the WebAssembly platform.
//
// Native write-watch arms guest heap pages read-only and catches the first write through a page-fault handler (Windows
// VEH / Linux userfaultfd) so the NVN GPU pools know which pages changed. WebAssembly has no page protection or SIGSEGV
// delivery into guest code, so nothing can be armed, guarded or faulted here. The API is kept link-compatible and
// conservative: region_create returns a region, arm()/guard()/all_valid() report failure (so callers fall back to
// copy/upload paths instead of trusting a stale cache), every statistics/retired-page query answers 0/false.
#include "nxrt/write_watch.h"

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <string>
#include <vector>

namespace nxrt::mem::ww {

struct Region {
    uint64_t base = 0;
    uint64_t npages = 0;
    uint64_t nwords = 0;
    std::unique_ptr<std::atomic<uint64_t>[]> valid;
    std::string owner;
};

Region* region_create(uint64_t addr, uint64_t size, const char* owner) {
    if (size == 0) return nullptr;
    auto* r = new Region;
    r->base = addr & ~uint64_t{0xFFF};
    const uint64_t end = (addr + size + 0xFFF) & ~uint64_t{0xFFF};
    r->npages = (end - r->base) >> 12;
    r->nwords = (r->npages + 63) / 64;
    r->valid = std::make_unique<std::atomic<uint64_t>[]>(r->nwords ? r->nwords : 1);
    for (uint64_t i = 0; i < r->nwords; ++i) r->valid[i].store(0, std::memory_order_relaxed);
    r->owner = owner ? owner : "unspecified";
    return r;
}

std::string describe_page(uint64_t addr) {
    char buf[64];
    std::snprintf(buf, sizeof buf, "write-watch unavailable (web): 0x%llx", static_cast<unsigned long long>(addr));
    return buf;
}

void region_destroy(Region* r) { delete r; }
uint64_t region_base(const Region* r) { return r ? r->base : 0; }
uint64_t region_pages(const Region* r) { return r ? r->npages : 0; }

bool arm(Region*, uint64_t, uint64_t) { return false; }
bool all_valid(const Region*, uint64_t, uint64_t) { return false; }
bool page_valid(const Region*, uint64_t) { return false; }
const std::atomic<uint64_t>* valid_bitmap(const Region* r) { return r ? r->valid.get() : nullptr; }
bool any_valid(const Region*, uint64_t, uint64_t) { return false; }
bool page_banned(const Region*, uint64_t) { return false; }
void invalidate(Region*, uint64_t, uint64_t) {}
void take_written(Region*, std::vector<uint64_t>& out) { out.clear(); }
uint64_t write_seq() { return 0; }

void before_os_write(const void*, uint64_t) {}
OsWriteScope::OsWriteScope(const void*, uint64_t) {}
OsWriteScope::~OsWriteScope() {}
uint64_t freeze_table_hits() { return 0; }
bool any_guarded(uint64_t, uint64_t) { return false; }
ImportFreeze::ImportFreeze(const void*, uint64_t) {}
ImportFreeze::~ImportFreeze() {}
void before_os_read(const void*, uint64_t) {}
OsReadScope::OsReadScope(const void*, uint64_t) {}
OsReadScope::~OsReadScope() {}
void forget(uint64_t, uint64_t, bool) {}
void ban_section(uint64_t, uint64_t) {}

void set_guard_handler(GuardHandler) {}
bool guard(Region*, uint64_t, uint64_t) { return false; }
void unguard(Region*, uint64_t, uint64_t) {}
bool all_armed(const Region*, uint64_t, uint64_t) { return false; }
bool all_valid_or_armed(const Region*, uint64_t, uint64_t, const std::atomic<uint64_t>*) { return false; }
uint64_t guard_faults() { return 0; }
uint64_t faults() { return 0; }
uint64_t fault_waits() { return 0; }
bool late_write_retry_for_test(uint64_t) { return false; }
bool is_retired_page(uint64_t) { return false; }
void clear_retired_page(uint64_t) {}

}  // namespace nxrt::mem::ww
