// SPDX-License-Identifier: GPL-3.0-or-later
// NX_GUEST_PAGED guest address space: a 64 KiB chunk page table over [0x60_0000_0000, 0x80_0000_0000).
//
// The window starts at the runtime's alias region (incl. modules, heap, stacks and kernel) and stays well above the
// wasm64 host heap (at most 8 GiB in the web build), so host and guest pointers cannot overlap.
// Native builds identity-map guest addresses as host pointers. WebAssembly linear memory cannot sit at guest addresses
// such as 0x7100000000, so this backend maps each 64 KiB guest chunk to a 64 KiB-aligned host chunk. Alias views of a
// Section share the same host chunk, so heap_alias / MapMemory / shared-memory views see one physical backing store.
// Every access to guest memory must use nx_guest_host / nx_guest_read / nx_guest_write (or nxrt::guest helpers): casting
// a guest address to a host pointer is invalid under NX_GUEST_PAGED. Read-only views/pages are enforced in the typed guest
// accessors: their page-table entries carry a tag bit and guest stores trap. nx_guest_host() returns the untagged raw base
// for host/service access (raw pointer writes are not intercepted), so a service can keep a writable host view of shared pages.
//
// Concurrency: mapping/unmapping/resolution take g_guest_mu. The hot accessors load a chunk pointer from the page table
// with acquire/release atomics and go straight to the host bytes, without taking the lock. A caller must not unmap or
// release a guest range while another guest thread is still accessing it (the same contract as native page unmapping).
// Page-table publication happens only after the host chunk is initialised, and retraction happens before a chunk can be
// reused, so stale entries cannot observe a freed slab block as an active mapping.
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <mutex>
#include <unordered_map>
#include <vector>

#include <nxrecomp/ctx.h>
#include "nxrt/guest_paged.h"

#if defined(_WIN32)
#include <malloc.h>
#endif

// Native builds use identity-mapped memory; this core is compiled by nxrt_guest_paged_tests and the web target,
// both of which define NX_GUEST_PAGED. Keep the native translation unit empty instead of failing the build.
#if defined(NX_GUEST_PAGED)

#if defined(__EMSCRIPTEN__)
#include <emscripten.h>
#endif

extern "C" {
// 64 KiB chunk table for the guest window [NX_GUEST_PAGE_BASE, NX_GUEST_PAGE_LIMIT). Allocated lazily and published with
// release semantics by ensure_guest_table_locked. Consumers load entries atomically (see nxrecomp/ctx.h).
uint8_t** nx_guest_page_table = nullptr;
}

namespace nxrt::guestpaged {
using namespace nxrt::platform;
namespace {

constexpr uint64_t kGuestWindowBase = NX_GUEST_PAGE_BASE;
constexpr uint64_t kGuestWindowEnd = NX_GUEST_PAGE_LIMIT;
constexpr size_t kGuestChunkShift = 16;
constexpr uint64_t kGuestChunkSize = 1ull << kGuestChunkShift;
constexpr uint64_t kGuestChunkMask = kGuestChunkSize - 1;
constexpr size_t kGuestTableEntries = static_cast<size_t>((kGuestWindowEnd - kGuestWindowBase) >> kGuestChunkShift);
constexpr uint64_t kGuestPage = 4096;
static_assert(kGuestWindowBase >= 0x200000000ull, "NX_GUEST_PAGED window must stay above the 8 GiB wasm64 host heap");
static_assert(kGuestWindowEnd > kGuestWindowBase, "NX_GUEST_PAGED window must be non-empty");

}  // namespace

struct Section {
    struct Chunk {
        uint8_t* host = nullptr;
        uint16_t valid = 0;  // one bit per 4 KiB page in the chunk
    };
    uint64_t size = 0;
    std::unordered_map<uint64_t, Chunk> chunks;  // materialized section chunk index (offset >> 16) -> chunk
    std::vector<uint64_t> views;                 // guest view base addresses
    std::vector<uint64_t> committed;             // one bit per 4 KiB section page: committed, host chunk allocated lazily
};

namespace {

using SectionChunk = Section::Chunk;

std::atomic<int64_t> g_guest_chunk_bytes{0};
void (*g_unmapped_handler)(uint64_t) = nullptr;

bool section_page_committed(const Section* s, uint64_t page_off) {
    if (page_off >= s->size) return false;
    const uint64_t page = page_off >> 12;
    const size_t word = static_cast<size_t>(page >> 6);
    return word < s->committed.size() && ((s->committed[word] >> (page & 63)) & 1ull) != 0;
}
void section_page_set(Section* s, uint64_t page_off, bool on) {
    if (page_off >= s->size) return;
    const uint64_t page = page_off >> 12;
    const size_t word = static_cast<size_t>(page >> 6);
    if (word >= s->committed.size()) return;
    if (on) s->committed[word] |= 1ull << (page & 63);
    else s->committed[word] &= ~(1ull << (page & 63));
}

struct GuestView {
    Section* sec = nullptr;
    uint64_t base = 0;
    uint64_t offset = 0;
    uint64_t size = 0;
    bool writable = true;
};

struct FixedChunk {
    uint8_t* host = nullptr;
    uint16_t valid = 0;
    uint32_t prot = PROT_NONE;
};

std::recursive_mutex g_guest_mu;
uint64_t g_auto_cursor = kGuestWindowBase;                  // next auto view hint (window base = alias region)
std::map<uint64_t, uint64_t> g_fixed_ranges;               // guest base -> end
std::unordered_map<uint64_t, FixedChunk> g_fixed_chunks;   // guest chunk index -> chunk
std::map<uint64_t, GuestView> g_guest_views;               // guest view base -> view
// Reverse of the chunk table: host chunk base -> guest chunk bases that map it. Used by nx_guest_host_read/write when a
// host pointer (obtained from nx_guest_host for a translated API argument) straddles a 64 KiB chunk boundary.
std::unordered_map<uint64_t, std::vector<uint64_t>> g_host_chunks;

inline bool is_guest_window(uintptr_t a) { return a >= kGuestWindowBase && a < kGuestWindowEnd; }
inline uint64_t chunk_guest(size_t idx) { return kGuestWindowBase + (static_cast<uint64_t>(idx) << kGuestChunkShift); }
inline size_t guest_chunk_index(uint64_t a) { return static_cast<size_t>((a - kGuestWindowBase) >> kGuestChunkShift); }

// Whole 4 KiB pages covering [addr, addr + bytes), with overflow validation. Empty ranges are rejected by callers.
bool page_span(uint64_t addr, size_t bytes, uint64_t* start, uint64_t* end) {
    if (bytes == 0) return false;
    if (addr > UINT64_MAX - bytes) return false;
    const uint64_t last = addr + bytes - 1;
    if (last > UINT64_MAX - (kGuestPage - 1)) return false;
    *start = addr & ~(kGuestPage - 1);
    *end = (last + kGuestPage) & ~(kGuestPage - 1);
    if (*end < *start) return false;
    if (*start < kGuestWindowBase || *end > kGuestWindowEnd) return false;
    return true;
}

// Atomic helpers over the C-compatible table pointer/slots. std::atomic_ref keeps this portable across clang/GCC
// (native Linux and Emscripten) and MSVC (native Windows test target).
uint8_t** load_table_ptr() { return std::atomic_ref<uint8_t**>(nx_guest_page_table).load(std::memory_order_acquire); }
void store_table_ptr(uint8_t** table) { std::atomic_ref<uint8_t**>(nx_guest_page_table).store(table, std::memory_order_release); }
uint8_t** exchange_table_ptr(uint8_t** table) {
    return std::atomic_ref<uint8_t**>(nx_guest_page_table).exchange(table, std::memory_order_acq_rel);
}
inline uint8_t* table_load_entry(size_t idx) {
    uint8_t** table = load_table_ptr();
    if (!table) return nullptr;
    return std::atomic_ref<uint8_t*>(table[idx]).load(std::memory_order_acquire);
}
inline void table_store_entry(size_t idx, uint8_t* host) {
    uint8_t** table = load_table_ptr();
    if (!table) return;
    std::atomic_ref<uint8_t*>(table[idx]).store(host, std::memory_order_release);
}

// Page-table entries point at 64 KiB-aligned host chunks, so bit 0 is free. Set it when the guest mapping is read-only:
// typed guest stores test it and trap, while reads and raw nx_guest_host() pointers mask it. Keeping the bit per guest
// entry (not per host chunk) lets a writable service view and a read-only guest view alias the same section pages.
constexpr uintptr_t kReadOnlyEntryBit = 1u;
uint8_t* entry_host(uint8_t* e) { return reinterpret_cast<uint8_t*>(reinterpret_cast<uintptr_t>(e) & ~kReadOnlyEntryBit); }
bool entry_readonly(uint8_t* e) { return (reinterpret_cast<uintptr_t>(e) & kReadOnlyEntryBit) != 0; }
uint8_t* make_entry(uint8_t* host, bool writable) {
    if (!host) return nullptr;
    return reinterpret_cast<uint8_t*>(reinterpret_cast<uintptr_t>(host) | (writable ? 0u : kReadOnlyEntryBit));
}

// Translate a host pointer inside a tracked guest chunk back to a guest alias that maps that chunk. For a write, a
// read-only guest alias is preferred so nx_guest_write() traps instead of silently landing through a writable service
// view of the same section chunk (service code writes through its own guest-address view, not this reverse lookup). If no
// read-only alias exists, the first alias lets the checked write update the same host chunk. Returns 0 for ordinary host
// memory (host heap objects), which callers copy as-is.
uint64_t host_to_guest(void* p, bool write) {
    if (!p) return 0;
    const uintptr_t addr = reinterpret_cast<uintptr_t>(p);
    const uint64_t base = static_cast<uint64_t>(addr & ~static_cast<uintptr_t>(0xFFFFu));
    const uint64_t off = static_cast<uint64_t>(addr & 0xFFFFu);
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    auto it = g_host_chunks.find(base);
    if (it == g_host_chunks.end() || it->second.empty()) return 0;
    if (write) {
        for (uint64_t g : it->second) {
            uint8_t* e = table_load_entry(static_cast<size_t>((g - kGuestWindowBase) >> kGuestChunkShift));
            if (e && entry_readonly(e)) return g + off;
        }
    }
    return it->second.front() + off;
}

// Guest chunks are carved out of large 64 KiB-aligned slabs (8 MiB = 128 chunks) rather than one posix_memalign per
// chunk: dlmalloc pads every 64 KiB-aligned 64 KiB request by up to another 64 KiB, which doubled the wasm heap footprint
// of the guest address space. Freed chunks return to a free list and are zeroed when reused; slabs stay for the process.
constexpr size_t kGuestChunkSlabChunks = 128;
struct GuestChunkSlab {
    uint8_t* base = nullptr;
    size_t used = 0;
};
std::vector<GuestChunkSlab> g_guest_chunk_slabs;
std::vector<uint8_t*> g_guest_chunk_free;

uint8_t* alloc_guest_chunk() {
    if (!g_guest_chunk_free.empty()) {
        uint8_t* p = g_guest_chunk_free.back();
        g_guest_chunk_free.pop_back();
        std::memset(p, 0, static_cast<size_t>(kGuestChunkSize));
        g_guest_chunk_bytes.fetch_add(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
        return p;
    }
    if (g_guest_chunk_slabs.empty() || g_guest_chunk_slabs.back().used >= kGuestChunkSlabChunks) {
        void* p = nullptr;
        const size_t bytes = static_cast<size_t>(kGuestChunkSize) * kGuestChunkSlabChunks;
#if defined(_WIN32)
        p = _aligned_malloc(bytes, static_cast<size_t>(kGuestChunkSize));
#else
        if (posix_memalign(&p, static_cast<size_t>(kGuestChunkSize), bytes) != 0) p = nullptr;
#endif
        if (!p) return nullptr;
        std::memset(p, 0, bytes);
        GuestChunkSlab s;
        s.base = static_cast<uint8_t*>(p);
        g_guest_chunk_slabs.push_back(s);
    }
    GuestChunkSlab& s = g_guest_chunk_slabs.back();
    uint8_t* p = s.base + s.used * static_cast<size_t>(kGuestChunkSize);
    ++s.used;
    g_guest_chunk_bytes.fetch_add(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
    return p;
}
inline void free_guest_chunk(uint8_t* p) {
    if (!p) return;
    g_guest_chunk_bytes.fetch_sub(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
    g_guest_chunk_free.push_back(p);
}

void ensure_guest_table_locked() {
    if (load_table_ptr()) return;
    auto** table = static_cast<uint8_t**>(std::calloc(kGuestTableEntries, sizeof(uint8_t*)));
    if (!table) std::abort();
    store_table_ptr(table);
}

void untrack_host_chunk_locked(uint8_t* host, uint64_t guest_chunk_start) {
    auto it = g_host_chunks.find(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(host)));
    if (it == g_host_chunks.end()) return;
    auto& v = it->second;
    v.erase(std::remove(v.begin(), v.end(), guest_chunk_start), v.end());
    if (v.empty()) g_host_chunks.erase(it);
}

void set_guest_chunk_host_locked(uint64_t guest_chunk_start, uint8_t* host, bool writable) {
    ensure_guest_table_locked();
    const size_t idx = guest_chunk_index(guest_chunk_start);
    uint8_t* tagged = make_entry(host, writable);
    uint8_t* old = table_load_entry(idx);
    if (old == tagged) return;
    uint8_t* old_host = entry_host(old);
    if (old_host) untrack_host_chunk_locked(old_host, guest_chunk_start);
    table_store_entry(idx, tagged);
    if (host) g_host_chunks[static_cast<uint64_t>(reinterpret_cast<uintptr_t>(host))].push_back(guest_chunk_start);
}

// Re-publish every page-table entry of a view with the view's current permission. Chunks that are not materialised yet
// have a null entry and get the right tag when nx_guest_resolve() later calls refresh_section_chunk_locked().
void refresh_view_entries_locked(const GuestView& v) {
    for (uint64_t k = 0; k < (v.size >> kGuestChunkShift); ++k) {
        auto cit = v.sec->chunks.find((v.offset >> kGuestChunkShift) + k);
        set_guest_chunk_host_locked(v.base + (k << kGuestChunkShift), cit == v.sec->chunks.end() ? nullptr : cit->second.host, v.writable);
    }
}

GuestView* find_view_locked(uint64_t guest) {
    auto it = g_guest_views.upper_bound(guest);
    if (it == g_guest_views.begin()) return nullptr;
    --it;
    if (guest < it->first + it->second.size) return &it->second;
    return nullptr;
}

bool guest_overlap_locked(uint64_t base, uint64_t size) {
    if (size == 0 || base < kGuestWindowBase || base >= kGuestWindowEnd || size > kGuestWindowEnd - base) return true;
    const uint64_t end = base + size;
    for (const auto& kv : g_guest_views)
        if (base < kv.first + kv.second.size && kv.first < end) return true;
    for (const auto& fr : g_fixed_ranges)
        if (base < fr.second && fr.first < end) return true;
    return false;
}

void refresh_section_chunk_locked(Section* s, uint64_t off_chunk_idx) {
    auto cit = s->chunks.find(off_chunk_idx);
    uint8_t* host = cit == s->chunks.end() ? nullptr : cit->second.host;
    const uint64_t off_byte = off_chunk_idx << kGuestChunkShift;
    for (const auto& kv : g_guest_views) {
        const GuestView& v = kv.second;
        if (v.sec != s) continue;
        if (off_byte < v.offset || off_byte >= v.offset + v.size) continue;
        const uint64_t guest = v.base + (off_byte - v.offset);
        set_guest_chunk_host_locked(guest, host, v.writable);
    }
}

bool commit_guest_locked(uint64_t addr, size_t bytes, uint32_t prot) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, bytes, &start, &end)) return false;
    ensure_guest_table_locked();
    for (uint64_t pos = start; pos < end;) {
        const uint64_t cidx = guest_chunk_index(pos);
        const uint64_t cstart = chunk_guest(cidx);
        const uint64_t cend = cstart + kGuestChunkSize;
        const uint64_t seg_end = std::min(end, cend);
        const unsigned p0 = static_cast<unsigned>((pos - cstart) >> 12);
        const unsigned p1 = static_cast<unsigned>((seg_end - cstart + 4095) >> 12);
        const uint16_t mask = static_cast<uint16_t>((((1u << p1) - 1u) & ~((1u << p0) - 1u)) & 0xFFFFu);
        if (GuestView* v = find_view_locked(pos)) {
            const uint64_t off = v->offset + (cstart - v->base);
            Section* sec = v->sec;
            auto cit = sec->chunks.find(off >> kGuestChunkShift);
            for (unsigned p = p0; p < p1; ++p) {
                const uint64_t page_off = off + static_cast<uint64_t>(p) * kGuestPage;
                if (!section_page_committed(sec, page_off)) {
                    section_page_set(sec, page_off, true);
                    if (cit != sec->chunks.end() && cit->second.host) {
                        std::memset(cit->second.host + p * kGuestPage, 0, kGuestPage);
                        cit->second.valid |= static_cast<uint16_t>(1u << p);
                    }
                }
            }
        } else {
            bool reserved = false;
            for (const auto& fr : g_fixed_ranges) {
                if (pos >= fr.first && seg_end <= fr.second) {
                    reserved = true;
                    break;
                }
            }
            if (!reserved) return false;
            FixedChunk& fc = g_fixed_chunks[cidx];
            if (!fc.host) {
                fc.host = alloc_guest_chunk();
                if (!fc.host) return false;
            }
            for (unsigned p = p0; p < p1; ++p)
                if (!(fc.valid & (1u << p))) std::memset(fc.host + p * kGuestPage, 0, kGuestPage);
            fc.valid |= mask;
            fc.prot = prot ? prot : (PROT_READ | PROT_WRITE);
            set_guest_chunk_host_locked(cstart, fc.host, (fc.prot & PROT_WRITE) != 0);
        }
        pos = seg_end;
    }
    return true;
}

bool decommit_guest_locked(uint64_t addr, size_t bytes) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, bytes, &start, &end)) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);  // caller may hold; recursive
    for (uint64_t pos = start; pos < end;) {
        const uint64_t cidx = guest_chunk_index(pos);
        const uint64_t cstart = chunk_guest(cidx);
        const uint64_t cend = cstart + kGuestChunkSize;
        const uint64_t seg_end = std::min(end, cend);
        const unsigned p0 = static_cast<unsigned>((pos - cstart) >> 12);
        const unsigned p1 = static_cast<unsigned>((seg_end - cstart + 4095) >> 12);
        const uint16_t mask = static_cast<uint16_t>((((1u << p1) - 1u) & ~((1u << p0) - 1u)) & 0xFFFFu);
        if (GuestView* v = find_view_locked(pos)) {
            const uint64_t off_chunk = v->offset + (cstart - v->base);
            const uint64_t off_idx = off_chunk >> kGuestChunkShift;
            Section* sec = v->sec;
            for (unsigned p = p0; p < p1; ++p) section_page_set(sec, off_chunk + static_cast<uint64_t>(p) * kGuestPage, false);
            auto cit = sec->chunks.find(off_idx);
            if (cit != sec->chunks.end()) {
                SectionChunk& sc = cit->second;
                if (sc.host)
                    for (unsigned p = p0; p < p1; ++p) std::memset(sc.host + p * kGuestPage, 0, kGuestPage);
                sc.valid &= static_cast<uint16_t>(~mask);
                if (sc.valid == 0) {
                    if (sc.host) free_guest_chunk(sc.host);
                    sc.host = nullptr;
                    refresh_section_chunk_locked(sec, off_idx);
                    sec->chunks.erase(cit);
                }
            }
        } else {
            auto fit = g_fixed_chunks.find(cidx);
            if (fit != g_fixed_chunks.end()) {
                FixedChunk& fc = fit->second;
                if (fc.host) for (unsigned p = p0; p < p1; ++p) std::memset(fc.host + p * kGuestPage, 0, kGuestPage);
                fc.valid &= static_cast<uint16_t>(~mask);
                if (fc.valid == 0) {
                    // Clear both the forward page-table entry and the reverse host-chunk map before the chunk is reused.
                    set_guest_chunk_host_locked(cstart, nullptr, false);
                    if (fc.host) free_guest_chunk(fc.host);
                    g_fixed_chunks.erase(fit);
                }
            }
        }
        pos = seg_end;
    }
    return true;
}

bool protect_guest_locked(uint64_t addr, size_t bytes, uint32_t prot) {
    uint64_t start = 0, end = 0;
    if (bytes == 0) return true;
    if (!page_span(addr, bytes, &start, &end)) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    for (auto& kv : g_guest_views) {
        if (kv.first < end && start < kv.first + kv.second.size) {
            kv.second.writable = (prot & PROT_WRITE) != 0;
            refresh_view_entries_locked(kv.second);
        }
    }
    for (uint64_t pos = start; pos < end; pos += kGuestPage) {
        auto fit = g_fixed_chunks.find(guest_chunk_index(pos));
        if (fit != g_fixed_chunks.end()) {
            fit->second.prot = prot;
            if (fit->second.host)
                set_guest_chunk_host_locked(chunk_guest(guest_chunk_index(pos)), fit->second.host, (prot & PROT_WRITE) != 0);
        }
        if (pos + kGuestPage < pos) break;
    }
    return true;
}

uint32_t guest_page_protect_locked(uint64_t addr) {
    if (GuestView* v = find_view_locked(addr)) {
        const uint64_t page_off = v->offset + (addr - v->base);
        if (!section_page_committed(v->sec, page_off)) return 0;
        return v->writable ? (PROT_READ | PROT_WRITE) : PROT_READ;
    }
    for (const auto& fr : g_fixed_ranges) {
        if (addr >= fr.first && addr < fr.second) {
            auto fit = g_fixed_chunks.find(guest_chunk_index(addr));
            if (fit != g_fixed_chunks.end() && fit->second.host) return fit->second.prot;
            return PROT_NONE;
        }
    }
    return 0;
}

bool guest_page_query_locked(uint64_t addr, platform::PageState* state, platform::PageProtect* prot,
                             uint64_t* region_base, uint64_t* region_size) {
    if (GuestView* v = find_view_locked(addr)) {
        const uint64_t page_off = v->offset + (addr - v->base);
        const bool committed = section_page_committed(v->sec, page_off);
        *state = committed ? platform::PageState::Commit : platform::PageState::Reserve;
        *prot = committed ? (v->writable ? platform::PageProtect::ReadWrite : platform::PageProtect::ReadOnly)
                          : platform::PageProtect::NoAccess;
        *region_base = v->base;
        *region_size = v->size;
        return true;
    }
    for (const auto& fr : g_fixed_ranges) {
        if (addr >= fr.first && addr < fr.second) {
            auto fit = g_fixed_chunks.find(guest_chunk_index(addr));
            const bool committed = fit != g_fixed_chunks.end() && fit->second.host &&
                                   (fit->second.valid & (1u << ((addr & kGuestChunkMask) >> 12)));
            *state = committed ? platform::PageState::Commit : platform::PageState::Reserve;
            const uint32_t p = committed && fit != g_fixed_chunks.end() ? fit->second.prot : PROT_NONE;
            if (p & PROT_WRITE) *prot = platform::PageProtect::ReadWrite;
            else if (p & PROT_READ) *prot = platform::PageProtect::ReadOnly;
            else *prot = platform::PageProtect::NoAccess;
            *region_base = fr.first;
            *region_size = fr.second - fr.first;
            return true;
        }
    }
    return false;
}

}  // namespace

bool contains(uint64_t addr) { return is_guest_window(static_cast<uintptr_t>(addr)); }

Section* section_create(uint64_t size) {
    if (size == 0 || (size & kGuestChunkMask) != 0 || size > (kGuestWindowEnd - kGuestWindowBase)) return nullptr;
    auto* s = new Section;
    s->size = size;
    s->committed.assign(static_cast<size_t>(((size >> 12) + 63) / 64), 0);
    return s;
}

uint64_t section_map_view(Section* s, uint64_t addr, uint64_t offset, uint64_t size, bool write) {
    if (!s || size == 0 || (offset & kGuestChunkMask) != 0 || (size & kGuestChunkMask) != 0) return 0;
    if (offset > s->size || size > s->size - offset) return 0;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    ensure_guest_table_locked();
    uint64_t base = addr;
    if (base == 0) {
        // Auto views start at the window base (the alias region in the guest layout). Always start from the cursor:
        // starting at 0 would place a view below the guest window and index the page table out of bounds.
        if (g_auto_cursor < kGuestWindowBase || g_auto_cursor >= kGuestWindowEnd ||
            (g_auto_cursor & kGuestChunkMask) != 0)
            g_auto_cursor = kGuestWindowBase;
        base = g_auto_cursor;
        bool wrapped = false;
        for (;;) {
            if (base < kGuestWindowBase || base > kGuestWindowEnd || size > kGuestWindowEnd - base) {
                if (wrapped) return 0;
                wrapped = true;
                base = kGuestWindowBase;
                continue;
            }
            if (!guest_overlap_locked(base, size)) break;
            base += kGuestChunkSize;
            if (base >= kGuestWindowEnd) base = kGuestWindowEnd;
        }
        g_auto_cursor = base + size;
        if (g_auto_cursor >= kGuestWindowEnd) g_auto_cursor = kGuestWindowBase;
    } else {
        if (!is_guest_window(static_cast<uintptr_t>(base)) || (base & kGuestChunkMask) != 0) return 0;
        if (size > kGuestWindowEnd - base) return 0;
        if (guest_overlap_locked(base, size)) return 0;
    }
    GuestView v;
    v.sec = s;
    v.base = base;
    v.offset = offset;
    v.size = size;
    v.writable = write;
    g_guest_views[base] = v;
    s->views.push_back(base);
    for (uint64_t k = 0; k < (size >> kGuestChunkShift); ++k) {
        const uint64_t off_idx = (offset >> kGuestChunkShift) + k;
        auto cit = s->chunks.find(off_idx);
        set_guest_chunk_host_locked(base + (k << kGuestChunkShift), cit == s->chunks.end() ? nullptr : cit->second.host, write);
    }
    return base;
}

bool section_unmap_view(uint64_t addr, uint64_t size) {
    if (addr == 0) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    auto it = g_guest_views.find(addr);
    if (it == g_guest_views.end()) return false;
    if (size != 0 && size != it->second.size) return false;
    GuestView v = it->second;
    for (uint64_t k = 0; k < (v.size >> kGuestChunkShift); ++k)
        set_guest_chunk_host_locked(v.base + (k << kGuestChunkShift), nullptr, false);
    auto& bases = v.sec->views;
    bases.erase(std::remove(bases.begin(), bases.end(), addr), bases.end());
    g_guest_views.erase(it);
    return true;
}

void section_destroy(Section* s) {
    if (!s) return;
    {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        for (uint64_t base : s->views) {
            auto it = g_guest_views.find(base);
            if (it == g_guest_views.end()) continue;
            const uint64_t size = it->second.size;
            for (uint64_t k = 0; k < (size >> kGuestChunkShift); ++k)
                set_guest_chunk_host_locked(base + (k << kGuestChunkShift), nullptr, false);
            g_guest_views.erase(it);
        }
        for (auto& kv : s->chunks)
            if (kv.second.host) free_guest_chunk(kv.second.host);
    }
    delete s;
}

bool section_protect(uint64_t addr, uint64_t size, bool writable) {
    if (size == 0 || addr > UINT64_MAX - size) return false;
    const uint64_t end = addr + size;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    bool found = false;
    for (auto& kv : g_guest_views) {
        if (kv.first + kv.second.size > addr && kv.first < end) {
            kv.second.writable = writable;
            refresh_view_entries_locked(kv.second);
            found = true;
        }
    }
    return found;
}

void* reserve_fixed(void* addr, std::size_t bytes) {
    const uint64_t a = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(addr));
    if (bytes == 0 || !is_guest_window(static_cast<uintptr_t>(a)) || bytes > kGuestWindowEnd - a) return nullptr;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    for (const auto& fr : g_fixed_ranges)
        if (a < fr.second && fr.first < a + bytes) return nullptr;
    for (const auto& kv : g_guest_views)
        if (a < kv.first + kv.second.size && kv.first < a + bytes) return nullptr;
    ensure_guest_table_locked();
    g_fixed_ranges[a] = a + bytes;
    return reinterpret_cast<void*>(static_cast<uintptr_t>(a));
}

bool release_fixed(void* addr, std::size_t bytes) {
    const uint64_t a = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(addr));
    // Reject a size that wraps past the guest window before computing a + bytes: otherwise a huge size is clamped to
    // kGuestWindowEnd, the fixed range is erased, and chunks beyond the wrapped end are leaked.
    if (bytes == 0 || !is_guest_window(static_cast<uintptr_t>(a)) || static_cast<uint64_t>(bytes) > kGuestWindowEnd - a)
        return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    auto rit = g_fixed_ranges.find(a);
    if (rit == g_fixed_ranges.end()) return false;
    const uint64_t end = std::min(a + bytes, kGuestWindowEnd);
    g_fixed_ranges.erase(rit);
    for (uint64_t c = a & ~kGuestChunkMask; c < end; c += kGuestChunkSize) {
        const size_t idx = guest_chunk_index(c);
        auto fit = g_fixed_chunks.find(idx);
        if (fit == g_fixed_chunks.end()) continue;
        // Drop the reverse host-chunk mapping too: a freed slab chunk can be handed to another guest address later.
        set_guest_chunk_host_locked(c, nullptr, false);
        if (fit->second.host) free_guest_chunk(fit->second.host);
        g_fixed_chunks.erase(fit);
        if (c + kGuestChunkSize < c) break;  // overflow guard
    }
    return true;
}

bool commit(uint64_t addr, std::size_t bytes, uint32_t prot) {
    if (bytes == 0) return true;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    return commit_guest_locked(addr, bytes, prot);
}

bool decommit(uint64_t addr, std::size_t bytes) {
    if (bytes == 0) return true;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    return decommit_guest_locked(addr, bytes);
}

bool protect(uint64_t addr, std::size_t bytes, uint32_t prot) { return protect_guest_locked(addr, bytes, prot); }

uint32_t page_protect(uint64_t addr) {
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    return guest_page_protect_locked(addr);
}

bool page_query(uint64_t addr, platform::PageState* state, platform::PageProtect* protect_out, uint64_t* region_base,
                uint64_t* region_size) {
    if (!state || !protect_out || !region_base || !region_size) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    return guest_page_query_locked(addr, state, protect_out, region_base, region_size);
}

std::size_t chunk_bytes() { return static_cast<std::size_t>(g_guest_chunk_bytes.load(std::memory_order_relaxed)); }

void set_unmapped_handler(void (*handler)(uint64_t)) { g_unmapped_handler = handler; }

[[noreturn]] void guest_fault(uint64_t a, const char* what) noexcept(false) {
    if (g_unmapped_handler) g_unmapped_handler(a);
    std::fprintf(stderr, "nxrt guest memory: %s 0x%llx\n", what, (unsigned long long)a);
#if defined(__EMSCRIPTEN__)
    char cs[4096];
    int n = emscripten_get_callstack(EM_LOG_C_STACK | EM_LOG_JS_STACK, cs, sizeof cs);
    if (n > 0) std::fprintf(stderr, "callstack:\n%s\n", cs);
#endif
    std::abort();
}

void reset_for_tests() {
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    g_fixed_ranges.clear();
    g_auto_cursor = kGuestWindowBase;
    g_fixed_chunks.clear();
    g_guest_views.clear();
    g_host_chunks.clear();
    g_guest_chunk_free.clear();
    for (auto& s : g_guest_chunk_slabs) {
#if defined(_WIN32)
        _aligned_free(s.base);
#else
        std::free(s.base);
#endif
    }
    g_guest_chunk_slabs.clear();
    g_guest_chunk_bytes.store(0, std::memory_order_relaxed);
    auto** table = exchange_table_ptr(nullptr);
    std::free(table);
}

}  // namespace nxrt::guestpaged

// ---- guest accessors referenced by nxrecomp/ctx.h and nxrt/guest_memory.h ------------------------------------------------
namespace nxrt::guestpaged {
extern "C" {

void nx_guest_unmapped(uint64_t a) noexcept(false) { guest_fault(a, "unmapped guest address"); }
void nx_guest_readonly(uint64_t a) noexcept(false) { guest_fault(a, "write to read-only guest address"); }

uint8_t* nx_guest_resolve(uint64_t a) noexcept(false) {
    using namespace nxrt::guestpaged;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    ensure_guest_table_locked();
    if (!is_guest_window(static_cast<uintptr_t>(a))) nx_guest_unmapped(a);
    const size_t cidx = guest_chunk_index(a);
    if (uint8_t* p = entry_host(table_load_entry(cidx))) return p;
    GuestView* v = find_view_locked(a);
    if (!v) nx_guest_unmapped(a);
    Section* sec = v->sec;
    const uint64_t sec_page = v->offset + (a - v->base);
    if (!section_page_committed(sec, sec_page)) nx_guest_unmapped(a);
    const uint64_t guest_chunk = a & ~kGuestChunkMask;
    const uint64_t sec_chunk = v->offset + (guest_chunk - v->base);
    const uint64_t chunk_idx = sec_chunk >> kGuestChunkShift;
    SectionChunk& sc = sec->chunks[chunk_idx];
    if (!sc.host) {
        sc.host = alloc_guest_chunk();
        if (!sc.host) nx_guest_unmapped(a);
        sc.valid = 0;
    }
    for (unsigned p = 0; p < 16; ++p) {
        const uint64_t page_off = sec_chunk + static_cast<uint64_t>(p) * kGuestPage;
        if (section_page_committed(sec, page_off) && !(sc.valid & (1u << p))) {
            std::memset(sc.host + p * kGuestPage, 0, kGuestPage);
            sc.valid |= static_cast<uint16_t>(1u << p);
        }
    }
    refresh_section_chunk_locked(sec, chunk_idx);
    uint8_t* p = entry_host(table_load_entry(cidx));
    if (!p) nx_guest_unmapped(a);
    return p;
}

uint64_t nx_guest_ld64(uint64_t a) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 8) {
        const uint8_t* p = entry_host(table_load_entry(off >> 16));
        if (p) {
            uint64_t v;
            std::memcpy(&v, p + static_cast<size_t>(off & 0xFFFFu), sizeof v);
            return v;
        }
    }
    uint64_t v;
    nx_guest_read(a, &v, sizeof v);
    return v;
}
uint32_t nx_guest_ld32(uint64_t a) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 4) {
        const uint8_t* p = entry_host(table_load_entry(off >> 16));
        if (p) {
            uint32_t v;
            std::memcpy(&v, p + static_cast<size_t>(off & 0xFFFFu), sizeof v);
            return v;
        }
    }
    uint32_t v;
    nx_guest_read(a, &v, sizeof v);
    return v;
}
uint16_t nx_guest_ld16(uint64_t a) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 2) {
        const uint8_t* p = entry_host(table_load_entry(off >> 16));
        if (p) {
            uint16_t v;
            std::memcpy(&v, p + static_cast<size_t>(off & 0xFFFFu), sizeof v);
            return v;
        }
    }
    uint16_t v;
    nx_guest_read(a, &v, sizeof v);
    return v;
}
uint8_t nx_guest_ld8(uint64_t a) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase)) {
        const uint8_t* p = entry_host(table_load_entry(off >> 16));
        if (p) return p[static_cast<size_t>(off & 0xFFFFu)];
    }
    uint8_t v;
    nx_guest_read(a, &v, sizeof v);
    return v;
}
void nx_guest_st64(uint64_t a, uint64_t v) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 8) {
        uint8_t* e = table_load_entry(off >> 16);
        if (e) {
            if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
            std::memcpy(entry_host(e) + static_cast<size_t>(off & 0xFFFFu), &v, sizeof v);
            return;
        }
    }
    nx_guest_write(a, &v, sizeof v);
}
void nx_guest_st32(uint64_t a, uint32_t v) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 4) {
        uint8_t* e = table_load_entry(off >> 16);
        if (e) {
            if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
            std::memcpy(entry_host(e) + static_cast<size_t>(off & 0xFFFFu), &v, sizeof v);
            return;
        }
    }
    nx_guest_write(a, &v, sizeof v);
}
void nx_guest_st16(uint64_t a, uint16_t v) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase) && (off & 0xFFFFu) <= 0x10000u - 2) {
        uint8_t* e = table_load_entry(off >> 16);
        if (e) {
            if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
            std::memcpy(entry_host(e) + static_cast<size_t>(off & 0xFFFFu), &v, sizeof v);
            return;
        }
    }
    nx_guest_write(a, &v, sizeof v);
}
void nx_guest_st8(uint64_t a, uint8_t v) noexcept(false) {
    const uint64_t off = a - kGuestWindowBase;
    if (off < (kGuestWindowEnd - kGuestWindowBase)) {
        uint8_t* e = table_load_entry(off >> 16);
        if (e) {
            if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
            entry_host(e)[static_cast<size_t>(off & 0xFFFFu)] = v;
            return;
        }
    }
    nx_guest_write(a, &v, sizeof v);
}

void nx_guest_read(uint64_t a, void* dst, size_t n) noexcept(false) {
    if (n == 0) return;
    if (a < kGuestWindowBase || a >= kGuestWindowEnd || n > kGuestWindowEnd - a) nx_guest_unmapped(a);
    if (n <= 0x10000u) {
        const size_t in = static_cast<size_t>(a & kGuestChunkMask);
        if (n <= 0x10000u - in) {
            const uint8_t* p = entry_host(table_load_entry((a - kGuestWindowBase) >> 16));
            if (p) {
                std::memcpy(dst, p + in, n);
                return;
            }
        }
    }
    auto* d = static_cast<uint8_t*>(dst);
    while (n > 0) {
        const size_t in_chunk = 0x10000u - static_cast<size_t>(a & 0xFFFFu);
        const size_t take = n < in_chunk ? n : in_chunk;
        std::memcpy(d, nx_guest_host(a), take);
        d += take;
        a += take;
        n -= take;
    }
}

void nx_guest_write(uint64_t a, const void* src, size_t n) noexcept(false) {
    if (n == 0) return;
    if (a < kGuestWindowBase || a >= kGuestWindowEnd || n > kGuestWindowEnd - a) nx_guest_unmapped(a);
    if (n <= 0x10000u) {
        const size_t in = static_cast<size_t>(a & kGuestChunkMask);
        if (n <= 0x10000u - in) {
            uint8_t* e = table_load_entry((a - kGuestWindowBase) >> 16);
            if (e) {
                if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
                std::memcpy(entry_host(e) + in, src, n);
                return;
            }
        }
    }
    auto* s = static_cast<const uint8_t*>(src);
    while (n > 0) {
        const size_t in_chunk = 0x10000u - static_cast<size_t>(a & 0xFFFFu);
        const size_t take = n < in_chunk ? n : in_chunk;
        uint8_t* hp = static_cast<uint8_t*>(nx_guest_host(a));   // resolves a lazily materialised chunk
        uint8_t* e = table_load_entry((a - kGuestWindowBase) >> 16);
        if (!e) nx_guest_unmapped(a);
        if (entry_readonly(e)) guest_fault(a, "write to read-only guest address");
        std::memcpy(hp, s, take);
        s += take;
        a += take;
        n -= take;
    }
}

size_t nx_guest_chunk_bytes() { return nxrt::guestpaged::chunk_bytes(); }

// Host-pointer variants for the NVN front end. These write guest-owned memory, so every access into a tracked guest
// chunk (wholly in-chunk or straddling) goes through the checked nx_guest_write() path: a pointer that came from a
// read-only guest view traps even when the same host chunk also has a writable service view. Only untracked host memory
// (host heap objects) is copied directly.
void nx_guest_host_read(const void* p, void* dst, size_t n) {
    if (n == 0) return;
    const uintptr_t v = reinterpret_cast<uintptr_t>(p);
    const size_t off = static_cast<size_t>(v & 0xFFFFu);
    if (n <= 0x10000u - off) {
        std::memcpy(dst, p, n);
        return;
    }
    const uint64_t g = nxrt::guestpaged::host_to_guest(const_cast<void*>(p), false);
    if (!g) {
        std::memcpy(dst, p, n);
        return;
    }
    nx_guest_read(g, dst, n);
}
void nx_guest_host_write(void* p, const void* src, size_t n) {
    if (n == 0) return;
    const uint64_t g = nxrt::guestpaged::host_to_guest(p, true);
    if (!g) {
        std::memcpy(p, src, n);
        return;
    }
    nx_guest_write(g, src, n);
}

}  // extern "C"
}  // namespace nxrt::guestpaged
#endif  // NX_GUEST_PAGED
