// SPDX-License-Identifier: GPL-3.0-or-later
// WebAssembly/Emscripten backend of nxrt/platform.h host services (C1 step for the Chrome port).
//
// Implemented with Emscripten pthreads, clock_gettime/nanosleep and the Emscripten virtual filesystem (MEMFS/IDBFS).
// Deliberate limits at this stage:
//   * reserve/commit/protect are emulated over aligned heap allocations with a software page table: there is no OS page
//     protection in WebAssembly. reserve_fixed and Section views (guest heap aliasing / MapMemory) are not implemented
//     yet; the guest memory subsystem replacement (translated arena / copy-on-alias) belongs to the next C1 step.
//   * named mutexes coordinate threads in one page instance only (no cross-tab/cross-process host object yet).
//   * dlsym-style library loading is unavailable; open_url is a placeholder until the page-level bridge exists.
#include <emscripten.h>

#include <fcntl.h>
#include <pthread.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "nxrt/platform.h"

#if defined(NX_GUEST_PAGED)
#include <nxrecomp/ctx.h>
#endif

EM_JS(int, nx_web_hardware_concurrency, (), {
    return (typeof navigator !== 'undefined' && navigator.hardwareConcurrency) ? navigator.hardwareConcurrency : 1;
});

EM_JS(int, nx_web_random_bytes, (unsigned char* dst, int n), {
    if (typeof crypto === 'undefined' || !crypto.getRandomValues) return 0;
    // Under memory64 pointers arrive as BigInt; normalize to a Number linear-memory offset.
    const base = Number(dst);
    // crypto.getRandomValues rejects views over SharedArrayBuffer; fill a temporary ArrayBuffer view and copy in.
    let off = 0;
    while (off < n) {
        const len = Math.min(65536, n - off);
        const tmp = new Uint8Array(len);
        crypto.getRandomValues(tmp);
        HEAPU8.set(tmp, base + off);
        off += len;
    }
    return 1;
});

EM_JS(double, nx_web_device_memory_gb, (), {
    return (typeof navigator !== 'undefined' && navigator.deviceMemory) ? navigator.deviceMemory : 0;
});

EM_JS(int, nx_web_open_url, (const char* url), {
    try {
        if (typeof window === 'undefined' || !url) return 0;
        const href = UTF8ToString(Number(url));
        window.open(href, '_blank', 'noopener');
        return 1;
    } catch (e) { return 0; }
});

// Synchronous HTTP Range GET from the local agent (dedicated worker safe). Used by the web RomFS backend: files live in
// the user's local dump folder outside the browser and are fetched on demand. `dst` is a wasm linear-memory pointer.
EM_JS(int, nx_web_http_get_range, (const char* url, double offset, double len, void* dst), {
    try {
        if (!url || len <= 0) return 0;
        const href = UTF8ToString(Number(url));
        const xhr = new XMLHttpRequest();
        xhr.open('GET', encodeURI(href), false);
        xhr.responseType = 'arraybuffer';
        xhr.setRequestHeader('Range', 'bytes=' + offset + '-' + (offset + len - 1));
        xhr.send(null);
        if (xhr.status !== 206) return -xhr.status;
        const ab = xhr.response;
        if (!ab) return -1;
        const src = new Uint8Array(ab);
        const n = Math.min(src.length, len);
        if (n <= 0) return 0;
        HEAPU8.set(src.subarray(0, n), Number(dst));
        return n;
    } catch (e) {
        return -1;
    }
});

extern "C" {
// 64 KiB chunk table for the paged guest address-space window [0x100000000, 0x8000000000), consumed by
// nxrecomp/ctx.h generated code when compiled with NX_GUEST_PAGED. Allocated lazily by ensure_guest_table_locked.
uint8_t **nx_guest_page_table = nullptr;
void nx_guest_unmapped(uint64_t a) {
    std::fprintf(stderr, "nxrt guest memory: unmapped guest address 0x%llx\n", (unsigned long long)a);
    char cs[4096];
    int n = emscripten_get_callstack(EM_LOG_C_STACK | EM_LOG_JS_STACK, cs, sizeof cs);
    if (n > 0) std::fprintf(stderr, "callstack:\n%s\n", cs);
    std::abort();
}
}

#if defined(NX_GUEST_PAGED)
// Out-of-line chunk-aware guest memory accessors (declared in nxrecomp/ctx.h). One wasm call per lifted load/store instead of
// inlining the page-table walk at every site. The fast path covers the common case (a single chunk inside the mapped guest
// window whose 64 KiB chunk is already materialised): one range check, the chunk table load and the value copy. Out-of-window
// pointers, chunk crossings and lazily committed chunks fall into the slow path.
namespace {
constexpr uint64_t kGuestLo = NX_GUEST_PAGE_BASE;
constexpr uint64_t kGuestHi = NX_GUEST_PAGE_LIMIT;
constexpr uint64_t kGuestSpan = kGuestHi - kGuestLo;
#if defined(__GNUC__) || defined(__clang__)
#define NX_MEM_SLOW __attribute__((noinline))
#define NX_MEM_LIKELY(x) __builtin_expect(!!(x), 1)
#else
#define NX_MEM_SLOW
#define NX_MEM_LIKELY(x) (x)
#endif
template <typename T>
NX_MEM_SLOW T guest_ld_slow(uint64_t a) {
    T v;
    nx_guest_read(a, &v, sizeof(T));
    return v;
}
template <typename T>
NX_MEM_SLOW void guest_st_slow(uint64_t a, T v) {
    nx_guest_write(a, &v, sizeof(T));
}
template <typename T>
inline T guest_ld(uint64_t a) {
    const uint64_t off = a - kGuestLo;
    if (NX_MEM_LIKELY(off < kGuestSpan && (off & 0xFFFFu) <= 0x10000u - sizeof(T))) {
        const uint8_t *p = nx_guest_page_table[off >> 16];
        if (NX_MEM_LIKELY(p != nullptr)) {
            T v;
            std::memcpy(&v, p + static_cast<size_t>(off & 0xFFFFu), sizeof(T));
            return v;
        }
    }
    return guest_ld_slow<T>(a);
}
template <typename T>
inline void guest_st(uint64_t a, T v) {
    const uint64_t off = a - kGuestLo;
    if (NX_MEM_LIKELY(off < kGuestSpan && (off & 0xFFFFu) <= 0x10000u - sizeof(T))) {
        uint8_t *p = nx_guest_page_table[off >> 16];
        if (NX_MEM_LIKELY(p != nullptr)) {
            std::memcpy(p + static_cast<size_t>(off & 0xFFFFu), &v, sizeof(T));
            return;
        }
    }
    guest_st_slow<T>(a, v);
}
}  // namespace

std::atomic<int64_t> g_guest_chunk_bytes{0};
extern "C" {
uint64_t nx_guest_ld64(uint64_t a) { return guest_ld<uint64_t>(a); }
uint32_t nx_guest_ld32(uint64_t a) { return guest_ld<uint32_t>(a); }
uint16_t nx_guest_ld16(uint64_t a) { return guest_ld<uint16_t>(a); }
uint8_t nx_guest_ld8(uint64_t a) { return guest_ld<uint8_t>(a); }
void nx_guest_st64(uint64_t a, uint64_t v) { guest_st<uint64_t>(a, v); }
void nx_guest_st32(uint64_t a, uint32_t v) { guest_st<uint32_t>(a, v); }
void nx_guest_st16(uint64_t a, uint16_t v) { guest_st<uint16_t>(a, v); }
void nx_guest_st8(uint64_t a, uint8_t v) { guest_st<uint8_t>(a, v); }
// Single-chunk fast path: NEON structure loads/stores and the NVN binding/vertex copies are mostly small copies that
// stay inside one materialised 64 KiB chunk, so skip the chunk loop and nx_guest_host's lazy-resolve path for them.
void nx_guest_read(uint64_t a, void *dst, size_t n) {
    if (n == 0) return;
    if (NX_MEM_LIKELY(n <= 0x10000u)) {
        const uint64_t off = a - kGuestLo;
        const size_t in = static_cast<size_t>(off & 0xFFFFu);
        if (NX_MEM_LIKELY(off < kGuestSpan && n <= 0x10000u - in)) {
            const uint8_t *p = nx_guest_page_table[off >> 16];
            if (NX_MEM_LIKELY(p != nullptr)) {
                // The lifted NEON/vector path calls this for whole registers (n = 4/8/16); specialize those sizes so
                // the compiler emits direct unaligned moves instead of a runtime-size libc memcpy call.
                const uint8_t *src = p + in;
                uint8_t *d = static_cast<uint8_t *>(dst);
                switch (n) {
                case 16: {
                    uint64_t lo, hi;
                    std::memcpy(&lo, src, 8); std::memcpy(&hi, src + 8, 8);
                    std::memcpy(d, &lo, 8); std::memcpy(d + 8, &hi, 8);
                    return;
                }
                case 8: { uint64_t v; std::memcpy(&v, src, 8); std::memcpy(d, &v, 8); return; }
                case 4: { uint32_t v; std::memcpy(&v, src, 4); std::memcpy(d, &v, 4); return; }
                case 2: { uint16_t v; std::memcpy(&v, src, 2); std::memcpy(d, &v, 2); return; }
                case 1: *d = *src; return;
                default: std::memcpy(d, src, n); return;
                }
            }
        }
    }
    auto *d = static_cast<uint8_t *>(dst);
    while (n > 0) {
        const size_t in_chunk = 0x10000u - static_cast<size_t>(a & 0xFFFFu);
        const size_t take = n < in_chunk ? n : in_chunk;
        std::memcpy(d, nx_guest_host(a), take);
        d += take; a += take; n -= take;
    }
}
size_t nx_guest_chunk_bytes() { return static_cast<size_t>(g_guest_chunk_bytes.load(std::memory_order_relaxed)); }
void nx_guest_write(uint64_t a, const void *src, size_t n) {
    if (n == 0) return;
    if (NX_MEM_LIKELY(n <= 0x10000u)) {
        const uint64_t off = a - kGuestLo;
        const size_t in = static_cast<size_t>(off & 0xFFFFu);
        if (NX_MEM_LIKELY(off < kGuestSpan && n <= 0x10000u - in)) {
            uint8_t *p = nx_guest_page_table[off >> 16];
            if (NX_MEM_LIKELY(p != nullptr)) {
                uint8_t *dst = p + in;
                const uint8_t *s = static_cast<const uint8_t *>(src);
                switch (n) {
                case 16: {
                    uint64_t lo, hi;
                    std::memcpy(&lo, s, 8); std::memcpy(&hi, s + 8, 8);
                    std::memcpy(dst, &lo, 8); std::memcpy(dst + 8, &hi, 8);
                    return;
                }
                case 8: { uint64_t v; std::memcpy(&v, s, 8); std::memcpy(dst, &v, 8); return; }
                case 4: { uint32_t v; std::memcpy(&v, s, 4); std::memcpy(dst, &v, 4); return; }
                case 2: { uint16_t v; std::memcpy(&v, s, 2); std::memcpy(dst, &v, 2); return; }
                case 1: *dst = *s; return;
                default: std::memcpy(dst, s, n); return;
                }
            }
        }
    }
    auto *s = static_cast<const uint8_t *>(src);
    while (n > 0) {
        const size_t in_chunk = 0x10000u - static_cast<size_t>(a & 0xFFFFu);
        const size_t take = n < in_chunk ? n : in_chunk;
        std::memcpy(nx_guest_host(a), s, take);
        s += take; a += take; n -= take;
    }
}
}  // extern "C"
#endif

// Emscripten does not provide pthread_setname_np; the runtime's logging asks for a thread name as a diagnostic nicety.
extern "C" int pthread_setname_np(pthread_t, const char *) { return 0; }

namespace nxrt::platform {

// Guest shared-memory section: chunks are allocated on commit and mapped by one or more guest views (aliases).
struct Section {
    struct Chunk {
        uint8_t *host = nullptr;
        uint16_t valid = 0;   // one bit per 4 KiB page in the chunk
    };
    uint64_t size = 0;
    std::unordered_map<uint64_t, Chunk> chunks;   // materialized section chunk index (offset >> 16) -> chunk
    std::vector<uint64_t> views;                  // guest view base addresses
    std::vector<uint64_t> committed;              // one bit per 4 KiB section page: committed, host chunk allocated lazily
};

// --- paged guest address space (wasm64; 64 KiB chunk table) ---------------------------------------------------------
//
// Native builds identity-map guest addresses as host pointers. WebAssembly linear memory cannot sit at guest addresses
// such as 0x7100000000, so the web backend keeps a 64 KiB-chunk page table covering the guest window
// [0x100000000, 0x8000000000) (host pointers stay below 4 GiB; alias, modules, heap, stacks, kernel are all above
// 4 GiB; see nxrt/memory.h) and maps guest chunks to
// aligned host chunks. Alias views of a Section share the same host chunk, so heap_alias/MapMemory semantics (one
// physical page seen at several guest addresses) work. Access to guest memory must go through nx_guest_host()
// (NX_GUEST_PAGED in recomp/include/nxrecomp/ctx.h) or nxrt::guest helpers; raw casts of guest addresses are not valid.

namespace {

constexpr uint64_t kGuestWindowBase = 0x100000000ull;
constexpr uint64_t kGuestWindowEnd = 0x8000000000ull;
constexpr size_t kGuestChunkShift = 16;
constexpr uint64_t kGuestChunkSize = 1ull << kGuestChunkShift;
constexpr uint64_t kGuestChunkMask = kGuestChunkSize - 1;
constexpr size_t kGuestTableEntries = static_cast<size_t>((kGuestWindowEnd - kGuestWindowBase) >> kGuestChunkShift);
constexpr uint64_t kGuestPage = 4096;

using SectionChunk = Section::Chunk;

bool section_page_committed(const Section *s, uint64_t page_off) {
    if (page_off >= s->size) return false;
    const uint64_t page = page_off >> 12;
    const size_t word = static_cast<size_t>(page >> 6);
    return word < s->committed.size() && ((s->committed[word] >> (page & 63)) & 1ull) != 0;
}
void section_page_set(Section *s, uint64_t page_off, bool on) {
    if (page_off >= s->size) return;
    const uint64_t page = page_off >> 12;
    const size_t word = static_cast<size_t>(page >> 6);
    if (word >= s->committed.size()) return;
    if (on) s->committed[word] |= 1ull << (page & 63);
    else s->committed[word] &= ~(1ull << (page & 63));
}

struct GuestView {
    Section *sec = nullptr;
    uint64_t base = 0;
    uint64_t offset = 0;
    uint64_t size = 0;
    bool writable = true;
};

struct FixedChunk {
    uint8_t *host = nullptr;
    uint16_t valid = 0;
    uint32_t prot = PROT_NONE;
};

std::recursive_mutex g_guest_mu;
std::map<uint64_t, uint64_t> g_fixed_ranges;                  // guest base -> end
std::unordered_map<uint64_t, FixedChunk> g_fixed_chunks;      // guest chunk index -> chunk
std::map<uint64_t, GuestView> g_guest_views;                  // guest view base -> view
// Reverse of the chunk table: host chunk base -> guest chunk bases that map it. Used by nx_guest_host_read/write when a
// host pointer (obtained from nx_guest_host for a translated API argument) straddles a 64 KiB chunk boundary.
std::unordered_map<uint64_t, std::vector<uint64_t>> g_host_chunks;

inline bool is_guest_addr(uintptr_t a) { return a >= kGuestWindowBase && a < kGuestWindowEnd; }
inline uint64_t chunk_guest(size_t idx) { return kGuestWindowBase + (static_cast<uint64_t>(idx) << kGuestChunkShift); }
inline size_t guest_chunk_index(uint64_t a) { return static_cast<size_t>((a - kGuestWindowBase) >> kGuestChunkShift); }

// Guest chunks are carved out of large 64 KiB-aligned slabs (8 MiB = 128 chunks) rather than one posix_memalign per
// chunk: dlmalloc pads every 64 KiB-aligned 64 KiB request by up to another 64 KiB, which doubled the wasm heap footprint
// of the guest address space. Freed chunks return to a free list and are zeroed when reused; slabs stay for the process.
constexpr size_t kGuestChunkSlabChunks = 128;
struct GuestChunkSlab {
    uint8_t *base = nullptr;
    size_t used = 0;
};
std::vector<GuestChunkSlab> g_guest_chunk_slabs;
std::vector<uint8_t *> g_guest_chunk_free;

uint8_t *alloc_guest_chunk() {
    if (!g_guest_chunk_free.empty()) {
        uint8_t *p = g_guest_chunk_free.back();
        g_guest_chunk_free.pop_back();
        std::memset(p, 0, static_cast<size_t>(kGuestChunkSize));
        g_guest_chunk_bytes.fetch_add(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
        return p;
    }
    if (g_guest_chunk_slabs.empty() || g_guest_chunk_slabs.back().used >= kGuestChunkSlabChunks) {
        void *p = nullptr;
        const size_t bytes = static_cast<size_t>(kGuestChunkSize) * kGuestChunkSlabChunks;
        if (posix_memalign(&p, static_cast<size_t>(kGuestChunkSize), bytes) != 0 || !p) return nullptr;
        std::memset(p, 0, bytes);
        GuestChunkSlab s;
        s.base = static_cast<uint8_t *>(p);
        g_guest_chunk_slabs.push_back(s);
    }
    GuestChunkSlab &s = g_guest_chunk_slabs.back();
    uint8_t *p = s.base + s.used * static_cast<size_t>(kGuestChunkSize);
    ++s.used;
    g_guest_chunk_bytes.fetch_add(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
    return p;
}
inline void free_guest_chunk(uint8_t *p) {
    if (!p) return;
    g_guest_chunk_bytes.fetch_sub(static_cast<int64_t>(kGuestChunkSize), std::memory_order_relaxed);
    g_guest_chunk_free.push_back(p);
}

void ensure_guest_table_locked() {
    if (nx_guest_page_table) return;
    nx_guest_page_table = static_cast<uint8_t **>(std::calloc(kGuestTableEntries, sizeof(uint8_t *)));
    if (!nx_guest_page_table) std::abort();
}

void untrack_host_chunk_locked(uint8_t *host, uint64_t guest_chunk_start) {
    auto it = g_host_chunks.find(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(host)));
    if (it == g_host_chunks.end()) return;
    auto &v = it->second;
    v.erase(std::remove(v.begin(), v.end(), guest_chunk_start), v.end());
    if (v.empty()) g_host_chunks.erase(it);
}

void set_guest_chunk_host_locked(uint64_t guest_chunk_start, uint8_t *host) {
    ensure_guest_table_locked();
    const size_t idx = guest_chunk_index(guest_chunk_start);
    uint8_t *old = nx_guest_page_table[idx];
    if (old == host) return;
    if (old) untrack_host_chunk_locked(old, guest_chunk_start);
    nx_guest_page_table[idx] = host;
    if (host) g_host_chunks[static_cast<uint64_t>(reinterpret_cast<uintptr_t>(host))].push_back(guest_chunk_start);
}

GuestView *find_view_locked(uint64_t guest) {
    auto it = g_guest_views.upper_bound(guest);
    if (it == g_guest_views.begin()) return nullptr;
    --it;
    if (guest < it->first + it->second.size) return &it->second;
    return nullptr;
}

bool guest_overlap_locked(uint64_t base, uint64_t size) {
    const uint64_t end = base + size;
    for (const auto &kv : g_guest_views)
        if (base < kv.first + kv.second.size && kv.first < end) return true;
    for (const auto &fr : g_fixed_ranges)
        if (base < fr.second && fr.first < end) return true;
    return false;
}

void refresh_section_chunk_locked(Section *s, uint64_t off_chunk_idx) {
    auto cit = s->chunks.find(off_chunk_idx);
    uint8_t *host = cit == s->chunks.end() ? nullptr : cit->second.host;
    const uint64_t off_byte = off_chunk_idx << kGuestChunkShift;
    for (const auto &kv : g_guest_views) {
        const GuestView &v = kv.second;
        if (v.sec != s) continue;
        if (off_byte < v.offset || off_byte >= v.offset + v.size) continue;
        const uint64_t guest = v.base + (off_byte - v.offset);
        set_guest_chunk_host_locked(guest, host);
    }
}

bool commit_guest_locked(uint64_t addr, size_t bytes, uint32_t prot) {
    if (bytes == 0) return true;
    uint64_t start = addr & ~(kGuestPage - 1);
    uint64_t end = (addr + bytes + kGuestPage - 1) & ~(kGuestPage - 1);
    if (start < kGuestWindowBase || end > kGuestWindowEnd || end < start) return false;
    ensure_guest_table_locked();
    for (uint64_t pos = start; pos < end;) {
        const uint64_t cidx = guest_chunk_index(pos);
        const uint64_t cstart = chunk_guest(cidx);
        const uint64_t cend = cstart + kGuestChunkSize;
        const uint64_t seg_end = std::min(end, cend);
        const unsigned p0 = static_cast<unsigned>((pos - cstart) >> 12);
        const unsigned p1 = static_cast<unsigned>((seg_end - cstart + 4095) >> 12);
        const uint16_t mask = static_cast<uint16_t>((((1u << p1) - 1u) & ~((1u << p0) - 1u)) & 0xFFFFu);
        if (GuestView *v = find_view_locked(pos)) {
            const uint64_t off = v->offset + (cstart - v->base);
            Section *sec = v->sec;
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
            for (const auto &fr : g_fixed_ranges) {
                if (pos >= fr.first && seg_end <= fr.second) { reserved = true; break; }
            }
            if (!reserved) return false;
            FixedChunk &fc = g_fixed_chunks[cidx];
            if (!fc.host) {
                fc.host = alloc_guest_chunk();
                if (!fc.host) return false;
            }
            for (unsigned p = p0; p < p1; ++p)
                if (!(fc.valid & (1u << p))) std::memset(fc.host + p * kGuestPage, 0, kGuestPage);
            fc.valid |= mask;
            fc.prot = prot ? prot : (PROT_READ | PROT_WRITE);
            set_guest_chunk_host_locked(cstart, fc.host);
        }
        pos = seg_end;
    }
    return true;
}

bool decommit_guest_locked(uint64_t addr, size_t bytes) {
    if (bytes == 0) return true;
    uint64_t start = addr & ~(kGuestPage - 1);
    uint64_t end = (addr + bytes + kGuestPage - 1) & ~(kGuestPage - 1);
    if (start < kGuestWindowBase || end > kGuestWindowEnd) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);   // caller may hold; recursive
    for (uint64_t pos = start; pos < end;) {
        const uint64_t cidx = guest_chunk_index(pos);
        const uint64_t cstart = chunk_guest(cidx);
        const uint64_t cend = cstart + kGuestChunkSize;
        const uint64_t seg_end = std::min(end, cend);
        const unsigned p0 = static_cast<unsigned>((pos - cstart) >> 12);
        const unsigned p1 = static_cast<unsigned>((seg_end - cstart + 4095) >> 12);
        const uint16_t mask = static_cast<uint16_t>((((1u << p1) - 1u) & ~((1u << p0) - 1u)) & 0xFFFFu);
        if (GuestView *v = find_view_locked(pos)) {
            const uint64_t off_chunk = v->offset + (cstart - v->base);
            const uint64_t off_idx = off_chunk >> kGuestChunkShift;
            Section *sec = v->sec;
            for (unsigned p = p0; p < p1; ++p) section_page_set(sec, off_chunk + static_cast<uint64_t>(p) * kGuestPage, false);
            auto cit = sec->chunks.find(off_idx);
            if (cit != sec->chunks.end()) {
                SectionChunk &sc = cit->second;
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
                FixedChunk &fc = fit->second;
                if (fc.host) for (unsigned p = p0; p < p1; ++p) std::memset(fc.host + p * kGuestPage, 0, kGuestPage);
                fc.valid &= static_cast<uint16_t>(~mask);
                if (fc.valid == 0) {
                    if (nx_guest_page_table && nx_guest_page_table[cidx] == fc.host) set_guest_chunk_host_locked(cstart, nullptr);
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
    if (!is_guest_addr(addr)) return false;
    const uint64_t end = addr + bytes;
    for (auto &kv : g_guest_views) {
        if (kv.first < end && addr < kv.first + kv.second.size) kv.second.writable = (prot & PROT_WRITE) != 0;
    }
    for (uint64_t pos = addr & ~(kGuestPage - 1); pos < end; pos += kGuestPage) {
        auto fit = g_fixed_chunks.find(guest_chunk_index(pos));
        if (fit != g_fixed_chunks.end()) fit->second.prot = prot;
        if (pos + kGuestPage < pos) break;
    }
    return true;
}

uint32_t guest_page_protect_locked(uint64_t addr) {
    if (GuestView *v = find_view_locked(addr)) {
        const uint64_t page_off = v->offset + (addr - v->base);
        if (!section_page_committed(v->sec, page_off)) return 0;
        return v->writable ? (PROT_READ | PROT_WRITE) : PROT_READ;
    }
    for (const auto &fr : g_fixed_ranges) {
        if (addr >= fr.first && addr < fr.second) {
            auto fit = g_fixed_chunks.find(guest_chunk_index(addr));
            if (fit != g_fixed_chunks.end() && fit->second.host) return fit->second.prot;
            return PROT_NONE;
        }
    }
    return 0;
}

bool guest_page_query_locked(uint64_t addr, PageState *state, PageProtect *prot, uint64_t *region_base, uint64_t *region_size) {
    if (GuestView *v = find_view_locked(addr)) {
        const uint64_t page_off = v->offset + (addr - v->base);
        const bool committed = section_page_committed(v->sec, page_off);
        *state = committed ? PageState::Commit : PageState::Reserve;
        *prot = committed ? (v->writable ? PageProtect::ReadWrite : PageProtect::ReadOnly) : PageProtect::NoAccess;
        *region_base = v->base;
        *region_size = v->size;
        return true;
    }
    for (const auto &fr : g_fixed_ranges) {
        if (addr >= fr.first && addr < fr.second) {
            auto fit = g_fixed_chunks.find(guest_chunk_index(addr));
            const bool committed = fit != g_fixed_chunks.end() && fit->second.host &&
                                   (fit->second.valid & (1u << ((addr & kGuestChunkMask) >> 12)));
            *state = committed ? PageState::Commit : PageState::Reserve;
            *prot = committed ? PageProtect::ReadWrite : PageProtect::NoAccess;
            *region_base = fr.first;
            *region_size = fr.second - fr.first;
            return true;
        }
    }
    return false;
}

}  // namespace

#if defined(NX_GUEST_PAGED)
extern "C" uint8_t *nx_guest_resolve(uint64_t a) {
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    ensure_guest_table_locked();
    if (a < kGuestWindowBase || a >= kGuestWindowEnd) nx_guest_unmapped(a);
    const size_t cidx = guest_chunk_index(a);
    if (uint8_t *p = nx_guest_page_table[cidx]) return p;
    GuestView *v = find_view_locked(a);
    if (!v) nx_guest_unmapped(a);
    Section *sec = v->sec;
    const uint64_t sec_page = v->offset + (a - v->base);
    if (!section_page_committed(sec, sec_page)) nx_guest_unmapped(a);
    const uint64_t guest_chunk = a & ~kGuestChunkMask;
    const uint64_t sec_chunk = v->offset + (guest_chunk - v->base);
    const uint64_t chunk_idx = sec_chunk >> kGuestChunkShift;
    SectionChunk &sc = sec->chunks[chunk_idx];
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
    uint8_t *p = nx_guest_page_table[cidx];
    if (!p) nx_guest_unmapped(a);
    return p;
}

// Host-pointer variants of nx_guest_read/write for the NVN front end: the API thunks hand out host pointers into one guest
// chunk (nvn_host_ptr), and a small NVN struct on a guest stack or heap can sit at the end of a 64 KiB chunk and continue in the
// next one. Accesses wholly inside the chunk copy straight from the host pointer; an access that straddles the chunk edge is
// translated through the reverse chunk map and split across guest chunks like nx_guest_read/write. Pointers that are not inside
// a tracked guest chunk (host heap objects) are copied as-is (linear memory is contiguous there).
extern "C" void nx_guest_host_read(const void *p, void *dst, size_t n) {
    if (n == 0) return;
    const uintptr_t v = reinterpret_cast<uintptr_t>(p);
    const size_t off = static_cast<size_t>(v & 0xFFFFu);
    if (off + n <= 0x10000u) {
        std::memcpy(dst, p, n);
        return;
    }
    uint64_t g = 0;
    {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        auto it = g_host_chunks.find(static_cast<uint64_t>(v & ~static_cast<uintptr_t>(0xFFFFu)));
        if (it != g_host_chunks.end() && !it->second.empty()) g = it->second.front() + off;
    }
    if (!g) {
        std::memcpy(dst, p, n);
        return;
    }
    nx_guest_read(g, dst, n);
}
extern "C" void nx_guest_host_write(void *p, const void *src, size_t n) {
    if (n == 0) return;
    const uintptr_t v = reinterpret_cast<uintptr_t>(p);
    const size_t off = static_cast<size_t>(v & 0xFFFFu);
    if (off + n <= 0x10000u) {
        std::memcpy(p, src, n);
        return;
    }
    uint64_t g = 0;
    {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        auto it = g_host_chunks.find(static_cast<uint64_t>(v & ~static_cast<uintptr_t>(0xFFFFu)));
        if (it != g_host_chunks.end() && !it->second.empty()) g = it->second.front() + off;
    }
    if (!g) {
        std::memcpy(p, src, n);
        return;
    }
    nx_guest_write(g, src, n);
}
#endif

// --- memory (host low allocations plus the paged guest address space) ------------------------------------------------

namespace {

struct MemRegion {
    uintptr_t base = 0;
    std::size_t size = 0;
    uint32_t prot = PROT_NONE;
    bool committed = false;
};

std::mutex g_mem_mu;
std::vector<MemRegion> g_mem_regions;

MemRegion* find_region_locked(uintptr_t addr) {
    for (auto& r : g_mem_regions)
        if (addr >= r.base && addr < r.base + r.size) return &r;
    return nullptr;
}

}  // namespace

std::size_t page_size() {
    // The guest runtime uses 4 KiB guest pages; WebAssembly's own 64 KiB pages are an implementation detail of the arena.
    return 4096;
}

void* reserve(std::size_t bytes) {
    if (bytes == 0) return nullptr;
    const std::size_t page = page_size();
    const std::size_t rounded = (bytes + page - 1) & ~(page - 1);
    void* p = nullptr;
    if (posix_memalign(&p, page, rounded) != 0 || !p) return nullptr;
    std::memset(p, 0, rounded);
    std::lock_guard<std::mutex> lk(g_mem_mu);
    g_mem_regions.push_back(MemRegion{reinterpret_cast<uintptr_t>(p), rounded, PROT_NONE, false});
    return p;
}

bool commit(void* p, std::size_t bytes) {
    if (!p) return false;
    if (is_guest_addr(reinterpret_cast<uintptr_t>(p))) {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        return commit_guest_locked(reinterpret_cast<uintptr_t>(p), bytes, PROT_READ | PROT_WRITE);
    }
    std::lock_guard<std::mutex> lk(g_mem_mu);
    const uintptr_t a = reinterpret_cast<uintptr_t>(p);
    for (auto& r : g_mem_regions)
        if (a >= r.base && a < r.base + r.size) {
            r.committed = true;
            r.prot = PROT_READ | PROT_WRITE;
            return true;
        }
    return true;   // untracked host memory is always writable in wasm
}

bool decommit(void* p, std::size_t bytes) {
    if (!p) return false;
    if (is_guest_addr(reinterpret_cast<uintptr_t>(p))) {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        return decommit_guest_locked(reinterpret_cast<uintptr_t>(p), bytes);
    }
    std::memset(p, 0, bytes);
    std::lock_guard<std::mutex> lk(g_mem_mu);
    const uintptr_t a = reinterpret_cast<uintptr_t>(p);
    for (auto& r : g_mem_regions)
        if (a >= r.base && a < r.base + r.size) {
            r.committed = false;
            r.prot = PROT_NONE;
            break;
        }
    return true;
}

void release(void* p, std::size_t bytes) {
    if (!p) return;
    if (is_guest_addr(reinterpret_cast<uintptr_t>(p))) {
        release_fixed(p, bytes);   // native release() unmaps any reservation, fixed or not
        return;
    }
    {
        std::lock_guard<std::mutex> lk(g_mem_mu);
        const uintptr_t a = reinterpret_cast<uintptr_t>(p);
        g_mem_regions.erase(
            std::remove_if(g_mem_regions.begin(), g_mem_regions.end(), [a](const MemRegion& r) { return r.base == a; }),
            g_mem_regions.end());
    }
    std::free(p);
}

bool protect(void* p, std::size_t bytes, uint32_t prot) {
    if (!p) return false;
    if (is_guest_addr(reinterpret_cast<uintptr_t>(p))) {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        return protect_guest_locked(reinterpret_cast<uintptr_t>(p), bytes, prot);
    }
    (void)bytes;
    std::lock_guard<std::mutex> lk(g_mem_mu);
    const uintptr_t a = reinterpret_cast<uintptr_t>(p);
    for (auto& r : g_mem_regions)
        if (a >= r.base && a < r.base + r.size) {
            r.prot = prot;
            r.committed = (prot & PROT_READ) != 0;
            break;
        }
    return true;   // access is not enforced in wasm; tracked for page_query
}

uint32_t page_protect(uint64_t addr) {
    if (is_guest_addr(static_cast<uintptr_t>(addr))) {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        return guest_page_protect_locked(addr);
    }
    std::lock_guard<std::mutex> lk(g_mem_mu);
    const MemRegion* r = find_region_locked(static_cast<uintptr_t>(addr));
    if (!r) return 0;
    return r->prot;
}

bool page_query(uint64_t addr, PageState* state, PageProtect* protect_out, uint64_t* region_base, uint64_t* region_size) {
    if (!state || !protect_out || !region_base || !region_size) return false;
    if (is_guest_addr(static_cast<uintptr_t>(addr))) {
        std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
        if (guest_page_query_locked(addr, state, protect_out, region_base, region_size)) return true;
        *state = PageState::Free;
        *protect_out = PageProtect::NoAccess;
        *region_base = 0;
        *region_size = 0;
        return false;
    }
    std::lock_guard<std::mutex> lk(g_mem_mu);
    const MemRegion* r = find_region_locked(static_cast<uintptr_t>(addr));
    if (!r) {
        *state = PageState::Free;
        *protect_out = PageProtect::NoAccess;
        *region_base = 0;
        *region_size = 0;
        return false;
    }
    *state = r->committed ? PageState::Commit : PageState::Reserve;
    if (r->prot & PROT_WRITE) *protect_out = PageProtect::ReadWrite;
    else if (r->prot & PROT_READ) *protect_out = PageProtect::ReadOnly;
    else *protect_out = PageProtect::NoAccess;
    *region_base = r->base;
    *region_size = r->size;
    return true;
}

bool page_fault_handler_install(PageFaultHandler) {
    return false;   // WebAssembly traps cannot be intercepted to make a page accessible
}

void page_fault_handler_remove() {}

// --- threads -------------------------------------------------------------------------------------------------------

namespace {

thread_local uint32_t t_thread_id = 0;
std::atomic<uint32_t> g_next_thread_id{1};

uint32_t ensure_thread_id() {
    if (t_thread_id == 0) t_thread_id = g_next_thread_id.fetch_add(1, std::memory_order_relaxed);
    return t_thread_id;
}

}  // namespace

struct Thread {
    pthread_t thread{};
    uint32_t id = 0;
    ThreadFn fn = nullptr;
    void* arg = nullptr;
};

namespace {

void* thread_trampoline(void* p) {
    auto* t = static_cast<Thread*>(p);
    t->id = ensure_thread_id();
    try {
        t->fn(t->arg);
    } catch (const std::exception& e) {
        std::fprintf(stderr, "[thread] uncaught C++ exception in worker thread: %s\n", e.what());
        std::fflush(stderr);
        std::abort();
    } catch (...) {
        std::fprintf(stderr, "[thread] uncaught non-standard C++ exception in worker thread\n");
        std::fflush(stderr);
        std::abort();
    }
    return nullptr;
}

}  // namespace

Thread* thread_start(const char* name, ThreadFn fn, void* arg, std::size_t stack_bytes) {
    (void)name;
    if (!fn) return nullptr;
    auto* t = new Thread;
    t->fn = fn;
    t->arg = arg;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    // Emscripten pthread stacks are sized by the link's -sSTACK_SIZE; custom stack sizes are not required for the
    // host-services selftest. Ignore stack_bytes rather than failing the thread.
    (void)stack_bytes;
    const int rc = pthread_create(&t->thread, &attr, &thread_trampoline, t);
    pthread_attr_destroy(&attr);
    if (rc != 0) {
        delete t;
        return nullptr;
    }
    return t;
}

void thread_join(Thread* t) {
    if (!t) return;
    pthread_join(t->thread, nullptr);
    delete t;
}

void thread_detach(Thread* t) {
    if (!t) return;
    pthread_detach(t->thread);
    delete t;
}

uint32_t thread_id() { return ensure_thread_id(); }

Thread* thread_self() {
    static thread_local Thread self;
    self.thread = pthread_self();
    self.id = ensure_thread_id();
    self.fn = nullptr;
    self.arg = nullptr;
    return &self;
}

uint64_t thread_cpu_time(Thread*) { return 0; }

Thread* thread_current_handle() { return thread_self(); }

void* thread_native_handle(Thread* t) {
    return t ? reinterpret_cast<void*>(t->thread) : nullptr;
}

void yield_cpu() {
#if defined(__EMSCRIPTEN__)
    // Kernel spin loops (30 us lock/cv polls) call this every iteration. Emscripten's sched_yield() maps to an
    // emscripten_thread_sleep(0) JS round trip with its own timer read, which cost more than the spin itself. Guest threads
    // are separate Web Workers, so yielding the JS event loop does not run another guest thread; a tiny local backoff
    // (plus a cheaper clock-check interval in the callers) avoids the JS call without burning time in the spin loop.
    for (volatile int spin = 0; spin < 2; ++spin) {}
#else
    std::this_thread::yield();
#endif
}

bool ensure_main_stack_limit(std::size_t, std::size_t* actual) {
    if (actual) *actual = 0;
    return false;   // WebAssembly stacks are fixed by the module/link settings
}

void install_signal_stack() {}

// --- synchronisation -----------------------------------------------------------------------------------------------

struct Mutex {
    pthread_mutex_t m{};
};
struct Cond {
    pthread_cond_t c{};
};

Mutex* mutex_create() {
    auto* m = new Mutex;
    pthread_mutex_init(&m->m, nullptr);
    return m;
}
void mutex_destroy(Mutex* m) {
    if (!m) return;
    pthread_mutex_destroy(&m->m);
    delete m;
}
void mutex_lock(Mutex* m) { pthread_mutex_lock(&m->m); }
void mutex_unlock(Mutex* m) { pthread_mutex_unlock(&m->m); }
bool mutex_trylock(Mutex* m) { return pthread_mutex_trylock(&m->m) == 0; }

Cond* cond_create() {
    auto* c = new Cond;
    pthread_cond_init(&c->c, nullptr);
    return c;
}
void cond_destroy(Cond* c) {
    if (!c) return;
    pthread_cond_destroy(&c->c);
    delete c;
}
void cond_wait(Cond* c, Mutex* m) { pthread_cond_wait(&c->c, &m->m); }
bool cond_wait_ms(Cond* c, Mutex* m, uint32_t ms) {
    timespec ts{};
    clock_gettime(CLOCK_REALTIME, &ts);
    ts.tv_sec += static_cast<time_t>(ms / 1000);
    ts.tv_nsec += static_cast<long>(ms % 1000) * 1000000L;
    if (ts.tv_nsec >= 1000000000L) {
        ts.tv_sec++;
        ts.tv_nsec -= 1000000000L;
    }
    return pthread_cond_timedwait(&c->c, &m->m, &ts) == 0;
}
void cond_signal(Cond* c) { pthread_cond_signal(&c->c); }
void cond_broadcast(Cond* c) { pthread_cond_broadcast(&c->c); }

// --- time ----------------------------------------------------------------------------------------------------------

uint64_t clock_hz() { return 1000000000ull; }
uint64_t clock_ticks() {
    timespec ts{};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<uint64_t>(ts.tv_sec) * 1000000000ull + static_cast<uint64_t>(ts.tv_nsec);
}
int64_t now_ns() { return static_cast<int64_t>(clock_ticks()); }
uint64_t tick_count_ms() { return clock_ticks() / 1000000ull; }
void sleep_ns(int64_t ns) {
    if (ns <= 0) return;
    timespec ts;
    ts.tv_sec = static_cast<time_t>(ns / 1000000000ll);
    ts.tv_nsec = static_cast<long>(ns % 1000000000ll);
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {
    }
}

// --- files (Emscripten VFS over POSIX calls) -----------------------------------------------------------------------

struct File {
    int fd = -1;
    bool remote = false;      // /__romfs/...: fetched on demand from the local agent with HTTP Range requests
    std::string url;
};

File* file_open(const char* path_utf8, bool write) {
    if (!path_utf8) return nullptr;
    if (!write && std::strncmp(path_utf8, "/__romfs/", 9) == 0) {
        auto* f = new File;
        f->remote = true;
        f->url = path_utf8;
        return f;
    }
    const int fd = write ? ::open(path_utf8, O_WRONLY | O_CREAT | O_TRUNC, 0644) : ::open(path_utf8, O_RDONLY);
    if (fd < 0) return nullptr;
    auto* f = new File;
    f->fd = fd;
    return f;
}
void file_close(File* f) {
    if (!f) return;
    if (!f->remote && f->fd >= 0) ::close(f->fd);
    delete f;
}
std::size_t file_read(File* f, void* buf, std::size_t bytes) {
    if (!f || f->remote || f->fd < 0 || (!buf && bytes)) return 0;
    auto* p = static_cast<unsigned char*>(buf);
    std::size_t at = 0;
    while (at < bytes) {
        const ssize_t got = ::read(f->fd, p + at, bytes - at);
        if (got < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (got == 0) break;
        at += static_cast<std::size_t>(got);
    }
    return at;
}
std::size_t file_write(File* f, const void* buf, std::size_t bytes) {
    if (!f || f->fd < 0 || (!buf && bytes)) return 0;
    const auto* p = static_cast<const unsigned char*>(buf);
    std::size_t at = 0;
    while (at < bytes) {
        const ssize_t put = ::write(f->fd, p + at, bytes - at);
        if (put < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (put == 0) break;
        at += static_cast<std::size_t>(put);
    }
    return at;
}
bool file_seek(File* f, int64_t offset) {
    return f && f->fd >= 0 && ::lseek(f->fd, static_cast<off_t>(offset), SEEK_SET) >= 0;
}
int64_t file_size(File* f) {
    if (!f || f->fd < 0) return -1;
    struct stat st{};
    if (::fstat(f->fd, &st) != 0) return -1;
    return static_cast<int64_t>(st.st_size);
}
bool file_exists(const char* path_utf8) {
    if (!path_utf8) return false;
    struct stat st{};
    return ::stat(path_utf8, &st) == 0;
}
bool file_mkdirs(const char* path_utf8) {
    if (!path_utf8 || !*path_utf8) return false;
    std::string path(path_utf8);
    std::string cur;
    std::size_t i = 0;
    if (path[0] == '/') {
        cur = "/";
        i = 1;
    }
    while (i <= path.size()) {
        const std::size_t slash = path.find('/', i);
        const std::string part = path.substr(i, slash == std::string::npos ? std::string::npos : slash - i);
        if (!part.empty()) {
            if (cur.empty() || cur.back() != '/') cur.push_back('/');
            cur += part;
            if (::mkdir(cur.c_str(), 0777) != 0 && errno != EEXIST) return false;
        }
        if (slash == std::string::npos) break;
        i = slash + 1;
    }
    struct stat st{};
    return ::stat(cur.c_str(), &st) == 0 && S_ISDIR(st.st_mode);
}
bool file_read_at(File* f, int64_t offset, void* buf, std::size_t bytes, std::size_t* done) {
    if (done) *done = 0;
    if (!f || offset < 0 || (!buf && bytes)) return false;
    if (f->remote) {
        if (bytes == 0) return true;
        const int n = nx_web_http_get_range(f->url.c_str(), static_cast<double>(offset), static_cast<double>(bytes), buf);
        if (n <= 0) return false;
        if (done) *done = static_cast<std::size_t>(n);
        return true;
    }
    if (f->fd < 0) return false;
    auto* p = static_cast<unsigned char*>(buf);
    std::size_t at = 0;
    while (at < bytes) {
        const ssize_t got = ::pread(f->fd, p + at, bytes - at, static_cast<off_t>(offset + static_cast<int64_t>(at)));
        if (got < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (got == 0) break;
        at += static_cast<std::size_t>(got);
    }
    if (done) *done = at;
    return true;
}
bool file_write_at(File* f, int64_t offset, const void* buf, std::size_t bytes) {
    if (!f || f->fd < 0 || offset < 0) return false;
    const auto* p = static_cast<const unsigned char*>(buf);
    std::size_t at = 0;
    while (at < bytes) {
        const ssize_t put = ::pwrite(f->fd, p + at, bytes - at, static_cast<off_t>(offset + static_cast<int64_t>(at)));
        if (put < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (put == 0) return false;
        at += static_cast<std::size_t>(put);
    }
    return true;
}
bool file_truncate(File* f, int64_t size) {
    return f && f->fd >= 0 && size >= 0 && ::ftruncate(f->fd, static_cast<off_t>(size)) == 0;
}
bool file_flush(File* f) {
    if (!f || f->fd < 0) return false;
    if (::fsync(f->fd) == 0) return true;
    // MEMFS has no backing device; fsync reports EINVAL/ENOSYS there. Treat it as flushed for the virtual filesystem.
    return errno == EINVAL || errno == ENOSYS || errno == ENOTSUP;
}
File* file_open_update(const char* path_utf8) {
    if (!path_utf8) return nullptr;
    const int fd = ::open(path_utf8, O_RDWR);
    if (fd < 0) return nullptr;
    auto* f = new File;
    f->fd = fd;
    return f;
}
File* file_create_new(const char* path_utf8) {
    if (!path_utf8) return nullptr;
    const int fd = ::open(path_utf8, O_RDWR | O_CREAT | O_EXCL, 0644);
    if (fd < 0) return nullptr;
    auto* f = new File;
    f->fd = fd;
    return f;
}
bool file_sync(const char* path_utf8) {
    if (!path_utf8) return false;
    const int fd = ::open(path_utf8, O_RDONLY);
    if (fd < 0) return false;
    const int rc = ::fsync(fd);
    const int err = errno;
    ::close(fd);
    if (rc == 0) return true;
    return err == EINVAL || err == ENOSYS || err == ENOTSUP;
}
bool file_rename(const char* from_utf8, const char* to_utf8, bool replace) {
    if (!from_utf8 || !to_utf8) return false;
    if (!replace && file_exists(to_utf8)) return false;
    return ::rename(from_utf8, to_utf8) == 0;
}
bool file_times(const char* path_utf8, FileTimes* out) {
    if (!out) return false;
    *out = FileTimes{};
    if (!path_utf8) return false;
    struct stat st{};
    if (::stat(path_utf8, &st) != 0) return false;
    out->created = 0;
    out->modified = static_cast<int64_t>(st.st_mtime);
    out->accessed = static_cast<int64_t>(st.st_atime);
    return true;
}
std::string host_path(const char* path_utf8) { return path_utf8 ? std::string(path_utf8) : std::string(); }

// --- named mutex (single page instance; cross-tab host object comes later) -----------------------------------------

namespace {

struct NamedState {
    bool locked = false;
    void* owner = nullptr;
    int handles = 0;
};
struct NamedHandle {
    std::string name;
};

std::mutex g_named_mu;
std::condition_variable g_named_cv;
std::unordered_map<std::string, NamedState> g_named;

}  // namespace

void* named_mutex_create(const char* name, bool* already_exists) {
    if (!name) return nullptr;
    std::lock_guard<std::mutex> lk(g_named_mu);
    NamedState& s = g_named[name];
    const bool existed = s.locked;
    s.handles++;
    if (already_exists) *already_exists = existed;
    auto* h = new NamedHandle;
    h->name = name;
    return h;
}
bool named_mutex_lock(void* handle) {
    auto* h = static_cast<NamedHandle*>(handle);
    if (!h) return false;
    std::unique_lock<std::mutex> lk(g_named_mu);
    NamedState& s = g_named[h->name];
    if (s.locked && s.owner == handle) return true;
    g_named_cv.wait(lk, [&] { return !s.locked; });
    s.locked = true;
    s.owner = handle;
    return true;
}
void named_mutex_unlock(void* handle) {
    auto* h = static_cast<NamedHandle*>(handle);
    if (!h) return;
    std::lock_guard<std::mutex> lk(g_named_mu);
    auto it = g_named.find(h->name);
    if (it != g_named.end() && it->second.owner == handle) {
        it->second.locked = false;
        it->second.owner = nullptr;
        g_named_cv.notify_all();
    }
}
void named_mutex_destroy(void* handle) {
    auto* h = static_cast<NamedHandle*>(handle);
    if (!h) return;
    {
        std::lock_guard<std::mutex> lk(g_named_mu);
        auto it = g_named.find(h->name);
        if (it != g_named.end()) {
            auto& s = it->second;
            if (s.owner == handle) {
                s.locked = false;
                s.owner = nullptr;
                g_named_cv.notify_all();
            }
            if (--s.handles <= 0) g_named.erase(it);
        }
    }
    delete h;
}

// --- sections and fixed reservations (paged guest address space) -----------------------------------------------------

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
        static uint64_t cursor = 0x6000000000ull;   // auto views start in the alias region window
        base = cursor;
        while (base + size > kGuestWindowEnd || guest_overlap_locked(base, size)) base += kGuestChunkSize;
        if (base + size > kGuestWindowEnd) return 0;
        cursor = base + size;
    } else {
        if (!is_guest_addr(static_cast<uintptr_t>(base)) || (base & kGuestChunkMask) != 0) return 0;
        if (base + size > kGuestWindowEnd || base + size < base || guest_overlap_locked(base, size)) return 0;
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
        set_guest_chunk_host_locked(base + (k << kGuestChunkShift), cit == s->chunks.end() ? nullptr : cit->second.host);
    }
    return base;
}

bool section_unmap_view(uint64_t addr, uint64_t size) {
    if (addr == 0) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    auto it = g_guest_views.find(addr);
    if (it == g_guest_views.end()) return false;
    GuestView v = it->second;
    for (uint64_t k = 0; k < (v.size >> kGuestChunkShift); ++k) set_guest_chunk_host_locked(v.base + (k << kGuestChunkShift), nullptr);
    auto& bases = v.sec->views;
    bases.erase(std::remove(bases.begin(), bases.end(), addr), bases.end());
    g_guest_views.erase(it);
    (void)size;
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
            for (uint64_t k = 0; k < (size >> kGuestChunkShift); ++k) set_guest_chunk_host_locked(base + (k << kGuestChunkShift), nullptr);
            g_guest_views.erase(it);
        }
        for (auto& kv : s->chunks)
            if (kv.second.host) free_guest_chunk(kv.second.host);
    }
    delete s;
}

bool section_protect(uint64_t addr, uint64_t size, bool writable) {
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    bool found = false;
    for (auto& kv : g_guest_views) {
        if (kv.first + kv.second.size > addr && kv.first < addr + size) {
            kv.second.writable = writable;
            found = true;
        }
    }
    return found;
}

void* reserve_fixed(void* addr, std::size_t bytes) {
    const uint64_t a = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(addr));
    if (bytes == 0 || !is_guest_addr(static_cast<uintptr_t>(a)) || a + bytes > kGuestWindowEnd || a + bytes < a) return nullptr;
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
    if (bytes == 0 || !is_guest_addr(static_cast<uintptr_t>(a))) return false;
    std::lock_guard<std::recursive_mutex> lk(g_guest_mu);
    auto rit = g_fixed_ranges.find(a);
    if (rit == g_fixed_ranges.end()) return false;
    g_fixed_ranges.erase(rit);
    const uint64_t end = std::min(a + bytes, kGuestWindowEnd);
    for (uint64_t c = a & ~kGuestChunkMask; c < end; c += kGuestChunkSize) {
        const size_t idx = guest_chunk_index(c);
        auto fit = g_fixed_chunks.find(idx);
        if (fit == g_fixed_chunks.end()) continue;
        if (nx_guest_page_table && nx_guest_page_table[idx] == fit->second.host) set_guest_chunk_host_locked(c, nullptr);
        if (fit->second.host) free_guest_chunk(fit->second.host);
        g_fixed_chunks.erase(fit);
        if (c + kGuestChunkSize < c) break;   // overflow guard
    }
    return true;
}

// --- write-watch rwlock -----------------------------------------------------------------------------------------------

struct RWLock {
    pthread_rwlock_t lock{};
};
RWLock* rwlock_create() {
    auto* lk = new RWLock;
    pthread_rwlock_init(&lk->lock, nullptr);
    return lk;
}
void rwlock_destroy(RWLock* lk) {
    if (!lk) return;
    pthread_rwlock_destroy(&lk->lock);
    delete lk;
}
void rwlock_lock_shared(RWLock* lk) { pthread_rwlock_rdlock(&lk->lock); }
void rwlock_unlock_shared(RWLock* lk) { pthread_rwlock_unlock(&lk->lock); }
void rwlock_lock_exclusive(RWLock* lk) { pthread_rwlock_wrlock(&lk->lock); }
void rwlock_unlock_exclusive(RWLock* lk) { pthread_rwlock_unlock(&lk->lock); }

// --- process identity, libraries, random, topology --------------------------------------------------------------------

uintptr_t module_base() { return reinterpret_cast<uintptr_t>(&module_base); }
[[noreturn]] void process_exit(int code) {
    // Visible in the page output: a guest trap / svcBreak / svcExitProcess ends the wasm runtime here, so the last lines
    // before this marker say how far the boot or test reached.
    std::printf("NXRT PROCESS EXIT code=%d\n", code);
    std::fflush(stdout);
    emscripten_force_exit(code);
    __builtin_unreachable();
}
uint32_t process_id() { return 1; }
bool open_url(const char* url_utf8) { return url_utf8 && *url_utf8 && nx_web_open_url(url_utf8) != 0; }
bool process_alive(uint32_t pid) { return pid == 1; }
void* library_open(const char*) { return nullptr; }
void* library_symbol(void*, const char*) { return nullptr; }
void library_close(void*) {}
bool library_file_name(const char* stem, const char* file_name, int* version) {
    if (version) *version = 0;
    if (!stem || !file_name) return false;
    const std::string prefix = std::string("lib") + stem + ".so";
    const std::string name(file_name);
    if (name.size() < prefix.size() || name.compare(0, prefix.size(), prefix) != 0) return false;
    if (name.size() == prefix.size()) return true;
    if (name[prefix.size()] != '.') return false;
    const std::string mid = name.substr(prefix.size() + 1);
    if (mid.empty()) return false;
    int v = 0;
    for (char c : mid) {
        if (c < '0' || c > '9') return false;
        v = v * 10 + (c - '0');
    }
    if (version) *version = v;
    return true;
}
std::string module_path() { return "/emblemweave.wasm"; }
bool random_bytes(void* buf, std::size_t bytes) {
    if (!buf && bytes) return false;
    if (bytes == 0) return true;
    return nx_web_random_bytes(static_cast<unsigned char*>(buf), static_cast<int>(bytes)) != 0;
}
std::string smbios_string(const char*, const char*) { return {}; }
int physical_core_count() {
    const int n = nx_web_hardware_concurrency();
    return n > 0 ? n : 1;
}

// The runtime's Windows-style priority/affinity controls have no browser analogue; return best-effort answers.
void thread_disable_boost(Thread*) {}
bool thread_set_affinity(Thread* t, uint64_t mask) { return t && mask != 0; }
bool thread_set_ideal_processor(Thread*, int) { return false; }
bool thread_set_priority(Thread* t, ThreadPriority) { return t != nullptr; }
int thread_current_processor() { return 0; }
bool process_get_affinity_mask(uint64_t* proc_mask, uint64_t* sys_mask) {
    if (proc_mask) *proc_mask = 1;
    if (sys_mask) *sys_mask = 1;
    return true;
}
bool process_set_priority_class(int) { return false; }

void process_thread_ids(std::vector<uint32_t>* out) {
    if (!out) return;
    out->clear();
    out->push_back(thread_id());
}
int host_thread_ideal_processor(uint32_t id) { return id == thread_id() ? 0 : -1; }
int host_thread_priority(uint32_t) { return 0; }
bool host_thread_set_affinity(uint32_t, uint64_t) { return false; }
bool host_thread_set_ideal_processor(uint32_t, int) { return false; }
bool host_thread_set_priority(uint32_t, int) { return false; }
uint64_t physical_core_mask(int processor) {
    return processor >= 0 && processor < 64 ? (uint64_t{1} << processor) : 0;
}
bool host_snapshot(HostSnapshot* out) {
    if (!out) return false;
    out->threads.clear();
    out->processes.clear();
    HostSnapshot::Thread t;
    t.id = thread_id();
    t.ready = true;
    t.switches = 0;
    t.cpu_100ns = 0;
    out->threads.push_back(t);
    HostSnapshot::Proc p;
    p.id = 2;
    p.cpu_100ns = 0;
    out->processes.push_back(p);
    return true;
}
bool process_name(uint32_t pid, std::string* name) {
    if (name) name->clear();
    if (pid != 1) return false;
    if (name) *name = "emblemweave";
    return true;
}
bool host_memory_info(HostMemoryInfo* out) {
    if (!out) return false;
    *out = HostMemoryInfo{};
    const double gb = nx_web_device_memory_gb();
    if (gb > 0) {
        out->total_bytes = static_cast<uint64_t>(gb * 1073741824.0);
        out->available_bytes = out->total_bytes / 2;
        return true;
    }
    return false;
}
bool host_power_info(HostPowerInfo* out) {
    if (out) *out = HostPowerInfo{};
    return false;
}

}  // namespace nxrt::platform
