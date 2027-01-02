// SPDX-License-Identifier: GPL-3.0-or-later
// Shared testable core of the NX_GUEST_PAGED guest address space (wasm64 / Emscripten and native unit tests).
// Guest addresses are never host pointers here: every translation goes through the 64 KiB chunk table.
// Read-only protection is enforced for typed guest accessors (nx_guest_st*, nx_guest_write, and the lifted rd/wr helpers):
// a write through a read-only section view/page calls the fault handler and traps, while reads still work. nx_guest_host()
// returns the raw host pointer and is not checked, so host/service code can keep writable host views of the same pages.
#pragma once

#include <cstddef>
#include <cstdint>

#include "nxrt/platform.h"

namespace nxrt::guestpaged {

struct Section;

bool contains(uint64_t addr);

Section* section_create(uint64_t size);
uint64_t section_map_view(Section* s, uint64_t addr, uint64_t offset, uint64_t size, bool write);
bool section_unmap_view(uint64_t addr, uint64_t size);
void section_destroy(Section* s);
bool section_protect(uint64_t addr, uint64_t size, bool writable);

void* reserve_fixed(void* addr, std::size_t bytes);
bool release_fixed(void* addr, std::size_t bytes);

bool commit(uint64_t addr, std::size_t bytes, uint32_t prot);
bool decommit(uint64_t addr, std::size_t bytes);
bool protect(uint64_t addr, std::size_t bytes, uint32_t prot);
uint32_t page_protect(uint64_t addr);
bool page_query(uint64_t addr, platform::PageState* state, platform::PageProtect* protect, uint64_t* region_base,
                uint64_t* region_size);

// Test support: number of materialised 64 KiB guest chunks, and release every slab/table. No live view may remain.
std::size_t chunk_bytes();
void reset_for_tests();
// Diagnostics hook: called for an unmapped/invalid guest address (including a write to a read-only view/page) before the
// default abort. Tests may throw from it.
void set_unmapped_handler(void (*handler)(uint64_t));

}  // namespace nxrt::guestpaged
