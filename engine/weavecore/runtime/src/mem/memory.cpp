// SPDX-License-Identifier: GPL-3.0-or-later
// Guest address space on the host (layout and contract: include/nxrt/memory.h).
//  - fixed reservations at exact addresses (images, stacks, the kernel region), committed on demand;
//  - the heap: one shared memory section with a primary view at kHeapBase and alias views of the same
//    section pages, so one physical page can be seen at two guest addresses;
//  - a Horizon-style vm map kept beside the real mappings for svcQueryMemory.
#include "nxrt/game.h"
#include "nxrt/memory.h"

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/gauge.h"
#include "nxrt/log.h"
#include "nxrt/write_watch.h"
#include "nxrt/platform.h"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <functional>
#include <cstdio>
#include <cstring>
#include <map>
#include <mutex>
#include <string>
#include <tuple>
#include <utility>
#include <vector>
#if defined(_WIN32)
#include <windows.h>
#endif

namespace nxrt::mem {
namespace {

constexpr const char* kTag = "mem";
constexpr uint64_t kAddrLimit = 0x800000000000ull;  // user-mode address limit of x64 (47 bits)
constexpr uint64_t kVmEnd = 0x8000000000ull;         // end of the address space reported by vm_query
constexpr int kAliasTries = 16;

uint64_t align_up(uint64_t v, uint64_t a) { return (v + a - 1) & ~(a - 1); }

// Whole pages covering [addr, addr+size). False when the range leaves the user address space.
bool page_span(uint64_t addr, uint64_t size, uint64_t* start, uint64_t* end) {
    if (size > kAddrLimit || addr > kAddrLimit - size) return false;
    *start = addr & ~(kPage - 1);
    *end = align_up(addr + size, kPage);
    return true;
}

// Platform-independent protection flags
int protect_of(Prot p) {
    switch (p) {
        case Prot::R: return 1;      // read-only
        case Prot::RW: return 3;     // read-write
        case Prot::RX: return 5;     // read-execute
        case Prot::RWX: return 7;    // read-write-execute
        case Prot::None: break;
    }
    return 0;  // no access
}

// ---- fixed reservations (guarded by g_fixed_mu) ----
struct FixedSeg {
    uint64_t start, end;   // [start, end) page-aligned inside the reservation
    Prot prot;
};
struct Fixed {
    uint64_t size;
    std::string tag;
    std::vector<FixedSeg> segments;   // committed subranges, sorted, merged when adjacent with the same protection
};
std::mutex g_fixed_mu;
std::map<uint64_t, Fixed> g_fixed;

// ---- module state ----
std::mutex g_state_mu;                    // init / shutdown
std::atomic<bool> g_inited{false};
std::atomic<uint64_t> g_default_heap{0};  // bytes, from Config or [memory] heap_gb

std::mutex g_kernel_mu;
uint64_t g_kernel_next = kKernelBase;     // guarded by g_kernel_mu

std::mutex g_vm_mu;
std::map<uint64_t, VmInfo> g_vm;          // start -> block, guarded by g_vm_mu

// ---- heap (guarded by g_heap_mu) ----
std::mutex g_heap_mu;
nxrt::platform::Section* g_section = nullptr;
uint64_t g_heap_size = 0;                 // 0 = no heap; otherwise the section size = size of the primary view
std::vector<uint64_t> g_commit_bits;      // one bit per 4 KiB page of the section, set by heap_commit
uint64_t g_committed = 0;                 // bytes of pages whose bit is set
uint64_t g_committed_peak = 0;            // high-water mark of g_committed since shutdown()
// Per 4 KiB page of the section, what the host reports for it: 0 never committed, 1 committed but no-access (a decommitted page or one
// the guest made inaccessible), 2 committed and accessible but not writable, 3 committed read-write.
std::vector<uint8_t> g_heap_cls;
std::atomic<uint64_t> g_heap_epoch{0};    // bumped by every change of the table, inside the change's OsWriteScope
struct Alias {
    uint64_t size;
    uint64_t offset;                      // section offset of the first byte of the view
    bool write;
};
std::map<uint64_t, Alias> g_aliases;      // view address -> record
// Alias region in use: start -> size for every live view and for every candidate address the kernel refused.
std::map<uint64_t, uint64_t> g_alias_used;

// ---- gauges (include/nxrt/gauge.h); each callback takes the lock of the state it reads ----
// Removes its gauge when this file's statics are torn down (declared after them, so it goes first).
struct GaugeHook {
    const char* name;
    GaugeHook(const char* n, std::function<int64_t()> f) : name(n) { nxrt::gauge_register(n, std::move(f)); }
    ~GaugeHook() { nxrt::gauge_unregister(name); }
};
GaugeHook gauge_heap_reserved("mem.heap_reserved", [] { return static_cast<int64_t>(heap_reserved()); });   // section size
GaugeHook gauge_heap_committed("mem.heap_committed", [] { return static_cast<int64_t>(heap_committed()); });   // committed through heap_commit
GaugeHook gauge_heap_peak_committed("mem.heap_peak_committed", [] {   // high-water mark of mem.heap_committed (g_heap_mu)
    std::lock_guard<std::mutex> lk(g_heap_mu);
    return static_cast<int64_t>(g_committed_peak);
});
GaugeHook gauge_aliases("mem.aliases", [] {   // heap alias views live (g_heap_mu)
    std::lock_guard<std::mutex> lk(g_heap_mu);
    return static_cast<int64_t>(g_aliases.size());
});
GaugeHook gauge_alias_used("mem.alias_used", [] {   // alias-region ranges in use, plus addresses the kernel refused (never freed: only grows)
    std::lock_guard<std::mutex> lk(g_heap_mu);
    return static_cast<int64_t>(g_alias_used.size());
});
GaugeHook gauge_alias_refused("mem.alias_refused", [] {   // of mem.alias_used: addresses the kernel refused, kept so they are not offered again
    std::lock_guard<std::mutex> lk(g_heap_mu);
    int64_t n = 0;
    for (const auto& kv : g_alias_used)
        if (g_aliases.find(kv.first) == g_aliases.end()) ++n;
    return n;
});
GaugeHook gauge_fixed("mem.fixed_regions", [] {   // fixed reservations of this module (images, stacks, kernel region)
    std::lock_guard<std::mutex> lk(g_fixed_mu);
    return static_cast<int64_t>(g_fixed.size());
});
GaugeHook gauge_fixed_bytes("mem.fixed_bytes", [] {
    std::lock_guard<std::mutex> lk(g_fixed_mu);
    uint64_t n = 0;
    for (const auto& kv : g_fixed) n += kv.second.size;
    return static_cast<int64_t>(n);
});
GaugeHook gauge_vm_blocks("mem.vm_blocks", [] {   // blocks of the Horizon-style vm map kept for QueryMemory
    std::lock_guard<std::mutex> lk(g_vm_mu);
    return static_cast<int64_t>(g_vm.size());
});

// [memory] fast_query = false: ask the host (VirtualQuery) instead of the page table above; for before/after measurements.
bool fast_query() {
    static const bool v = config_get_bool("memory", "fast_query", true);
    return v;
}

// True when [start, end) lies inside the heap primary view (g_heap_mu held).
bool in_heap_view(uint64_t start, uint64_t end) {
    return fast_query() && g_heap_size && !g_heap_cls.empty() && start >= kHeapBase && end <= kHeapBase + g_heap_size && start < end;
}

bool bit_test(uint64_t page) { return (g_commit_bits[page / 64] >> (page % 64)) & 1; }
void bit_set(uint64_t page) { g_commit_bits[page / 64] |= uint64_t{1} << (page % 64); }
void bit_clear(uint64_t page) { g_commit_bits[page / 64] &= ~(uint64_t{1} << (page % 64)); }

// First address >= from at which `size` bytes are free in the alias region; 0 when there is none.
uint64_t find_free_alias(uint64_t from, uint64_t size) {
    const uint64_t limit = kAliasBase + kAliasSize;
    uint64_t cand = std::max(from, kAliasBase);
    for (;;) {
        if (cand >= limit || size > limit - cand) return 0;
        bool moved = false;
        auto it = g_alias_used.upper_bound(cand);
        if (it != g_alias_used.begin()) {
            auto p = std::prev(it);
            if (p->first + p->second > cand) {
                cand = align_up(p->first + p->second, kAllocGranularity);
                moved = true;
            }
        }
        if (!moved && it != g_alias_used.end() && it->first < cand + size) {
            cand = align_up(it->first + it->second, kAllocGranularity);
            moved = true;
        }
        if (!moved) return cand;
    }
}

}  // namespace

// ---------------------------------------------------------------------------------------------------------------------
// init / shutdown

bool init(const Config& cfg) {
    std::lock_guard lk(g_state_mu);
    if (g_inited.load()) return true;

    uint64_t heap = cfg.heap_reserve;
    if (heap == 0) {
        int64_t gb = nxrt::config_get_int("memory", "heap_gb", nxrt::game::info().platform == nxrt::game::Platform::Switch2 ? 12 : 6);
        if (gb < 1 || gb > 1024) {
            NXLOG_W(kTag, "[memory] heap_gb=%lld is out of range: using 6", static_cast<long long>(gb));
            gb = 6;
        }
        heap = static_cast<uint64_t>(gb) << 30;
    }
    g_default_heap.store(align_up(heap, kAllocGranularity));

    if (cfg.reserve_regions) {
        if (!reserve_fixed(kStackBase, kStackSize, "stack")) {
            NXLOG_E(kTag, "init failed: the stack region could not be reserved");
            return false;
        }
        if (!reserve_fixed(kKernelBase, kKernelSize, "kernel")) {
            NXLOG_E(kTag, "init failed: the kernel region could not be reserved");
            release_fixed(kStackBase);
            return false;
        }
    }
    {
        std::lock_guard kl(g_kernel_mu);
        g_kernel_next = kKernelBase;
    }
    g_inited.store(true);
    NXLOG_I(kTag, "init: stack %llx (+%llx), kernel %llx (+%llx), default heap %llu MiB, regions %s",
            static_cast<unsigned long long>(kStackBase), static_cast<unsigned long long>(kStackSize),
            static_cast<unsigned long long>(kKernelBase), static_cast<unsigned long long>(kKernelSize),
            static_cast<unsigned long long>(g_default_heap.load() >> 20), cfg.reserve_regions ? "reserved" : "skipped");
    return true;
}

void shutdown() {
    std::lock_guard lk(g_state_mu);
    {
        std::lock_guard hl(g_heap_mu);
        for (auto& [view, rec] : g_aliases) {
            (void)rec;
            if (!nxrt::platform::section_unmap_view(view, rec.size)) {
                NXLOG_E(kTag, "shutdown: section_unmap_view(alias %llx) failed", static_cast<unsigned long long>(view));
            }
        }
        g_aliases.clear();
        g_alias_used.clear();
        if (g_heap_size && !g_section) {
            nxrt::platform::release(reinterpret_cast<void*>(kHeapBase), static_cast<std::size_t>(g_heap_size));
        } else if (g_heap_size) {
            if (!nxrt::platform::section_unmap_view(kHeapBase, g_heap_size)) {
                NXLOG_E(kTag, "shutdown: section_unmap_view(heap) failed");
            }
        }
        nxrt::platform::section_destroy(g_section);
        g_section = nullptr;
        g_heap_size = 0;
        g_commit_bits.clear();
        g_heap_cls.clear();
        g_committed = 0;
        g_committed_peak = 0;
    }
    {
        std::lock_guard fl(g_fixed_mu);
        for (auto& [addr, f] : g_fixed) {
            nxrt::platform::release(reinterpret_cast<void*>(addr), f.size);
        }
        g_fixed.clear();
    }
    {
        std::lock_guard vl(g_vm_mu);
        g_vm.clear();
    }
    {
        std::lock_guard kl(g_kernel_mu);
        g_kernel_next = kKernelBase;
    }
    g_default_heap.store(0);
    g_inited.store(false);
    NXLOG_I(kTag, "shutdown: all mappings of this module released");
}

bool initialised() { return g_inited.load(); }

// ---------------------------------------------------------------------------------------------------------------------
// fixed mappings

bool reserve_fixed(uint64_t addr, uint64_t size, const char* tag) {
    if (size == 0 || addr % kAllocGranularity != 0 || addr >= kAddrLimit || size > kAddrLimit - addr) {
        NXLOG_E(kTag, "reserve %llx (+%llx) %s: address must be 64 KiB aligned and inside the user address space",
                static_cast<unsigned long long>(addr), static_cast<unsigned long long>(size), tag ? tag : "");
        return false;
    }
    size = align_up(size, kPage);
    std::lock_guard lk(g_fixed_mu);
    void* p = nxrt::platform::reserve_fixed(reinterpret_cast<void*>(addr), static_cast<std::size_t>(size));
    if (!p) {
        NXLOG_E(kTag, "reserve %llx (+%llx) %s: platform::reserve_fixed failed",
                static_cast<unsigned long long>(addr), static_cast<unsigned long long>(size), tag ? tag : "");
        return false;
    }
    if (reinterpret_cast<uint64_t>(p) != addr) {
        nxrt::platform::release_fixed(p, size);
        NXLOG_E(kTag, "reserve %llx %s: got %p instead", static_cast<unsigned long long>(addr), tag ? tag : "", p);
        return false;
    }
    g_fixed[addr] = Fixed{size, tag ? tag : "", {}};
    NXLOG_D(kTag, "reserved %llx (+%llx) %s", static_cast<unsigned long long>(addr),
            static_cast<unsigned long long>(size), tag ? tag : "");
    return true;
}

bool release_fixed(uint64_t addr) {
    std::lock_guard lk(g_fixed_mu);
    auto it = g_fixed.find(addr);
    if (it == g_fixed.end()) {
        NXLOG_W(kTag, "release %llx: no reservation of this module starts there", static_cast<unsigned long long>(addr));
        return false;
    }
    if (!nxrt::platform::release_fixed(reinterpret_cast<void*>(addr), it->second.size)) {
        NXLOG_E(kTag, "release %llx: platform::release_fixed failed", static_cast<unsigned long long>(addr));
        return false;
    }
    g_fixed.erase(it);
    return true;
}

namespace {
// Keeps Fixed.segments in step with commit/decommit/protect (g_fixed_mu taken here).
enum class FixedOp { Commit, Decommit, Protect };
void fixed_update(uint64_t start, uint64_t end, FixedOp op, Prot p) {
    std::lock_guard lk(g_fixed_mu);
    for (auto& [base, f] : g_fixed) {
        if (start < base || end > base + f.size) continue;
        std::vector<FixedSeg> out;
        for (const FixedSeg& s : f.segments) {
            if (s.end <= start || s.start >= end) {
                out.push_back(s);
                continue;
            }
            if (op == FixedOp::Protect) {
                if (s.start < start) out.push_back({s.start, start, s.prot});
                out.push_back({std::max(s.start, start), std::min(s.end, end), p});
                if (s.end > end) out.push_back({end, s.end, s.prot});
            } else {
                if (s.start < start) out.push_back({s.start, start, s.prot});
                if (s.end > end) out.push_back({end, s.end, s.prot});
            }
        }
        if (op == FixedOp::Commit) out.push_back({start, end, p});
        std::sort(out.begin(), out.end(), [](const FixedSeg& a, const FixedSeg& b) { return a.start < b.start; });
        std::vector<FixedSeg> merged;
        for (const FixedSeg& s : out) {
            if (!merged.empty() && merged.back().end == s.start && merged.back().prot == s.prot)
                merged.back().end = s.end;
            else
                merged.push_back(s);
        }
        f.segments = std::move(merged);
        return;
    }
}
int prot_platform(Prot p) {
    switch (p) {
        case Prot::None: return 0;
        case Prot::R: return nxrt::platform::PROT_READ;
        case Prot::RW: return nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE;
        case Prot::RX: return nxrt::platform::PROT_READ | nxrt::platform::PROT_EXEC;
        case Prot::RWX: return nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE | nxrt::platform::PROT_EXEC;
    }
    return 0;
}
}  // namespace

bool commit(uint64_t addr, uint64_t size, Prot p) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, size, &start, &end)) return false;
    if (start == end) return true;
    const ww::OsWriteScope wws(reinterpret_cast<void*>(start), end - start);
    if (!nxrt::platform::commit(reinterpret_cast<void*>(start), static_cast<std::size_t>(end - start))) {
        NXLOG_E(kTag, "commit %llx (+%llx): platform::commit failed", static_cast<unsigned long long>(start),
                static_cast<unsigned long long>(end - start));
        return false;
    }
    if (!nxrt::platform::protect(reinterpret_cast<void*>(start), static_cast<std::size_t>(end - start), prot_platform(p))) {
        NXLOG_E(kTag, "commit %llx (+%llx): platform::protect failed", static_cast<unsigned long long>(start),
                static_cast<unsigned long long>(end - start));
        return false;
    }
    fixed_update(start, end, FixedOp::Commit, p);
    return true;
}

bool decommit(uint64_t addr, uint64_t size) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, size, &start, &end)) return false;
    if (start == end) return true;
    const ww::OsWriteScope wws(reinterpret_cast<void*>(start), end - start);
    if (!nxrt::platform::decommit(reinterpret_cast<void*>(start), static_cast<std::size_t>(end - start))) {
        NXLOG_E(kTag, "decommit %llx (+%llx): platform::decommit failed", static_cast<unsigned long long>(start),
                static_cast<unsigned long long>(end - start));
        return false;
    }
    fixed_update(start, end, FixedOp::Decommit, Prot::None);
    return true;
}

bool protect(uint64_t addr, uint64_t size, Prot p) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, size, &start, &end)) return false;
    if (start == end) return true;
    const uint32_t prot = static_cast<uint32_t>(prot_platform(p));
    const ww::OsWriteScope wws(reinterpret_cast<void*>(start), end - start);
    {   // heap: the page table says whether every page is committed, so one protect does it
        std::lock_guard hk(g_heap_mu);
        if (in_heap_view(start, end)) {
            const uint64_t p0 = (start - kHeapBase) / kPage, p1 = (end - kHeapBase) / kPage;
            bool all = true;
            for (uint64_t q = p0; q < p1 && all; ++q) all = g_heap_cls[q] != 0;
            if (all && nxrt::platform::protect(reinterpret_cast<void*>(start), static_cast<std::size_t>(end - start), prot)) {
                uint8_t cls = 0;
                if (p == Prot::None) cls = 1;  // committed but no access
                else if (p == Prot::R || p == Prot::RX) cls = 2;  // readable
                else cls = 3;  // writable
                std::fill(g_heap_cls.begin() + static_cast<std::ptrdiff_t>(p0), g_heap_cls.begin() + static_cast<std::ptrdiff_t>(p1), cls);
                g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
                return true;
            }
        }
    }
    // For non-heap memory, use platform::protect and update fixed-region tracking when this is a committed segment.
    if (!nxrt::platform::protect(reinterpret_cast<void*>(start), static_cast<std::size_t>(end - start), prot)) {
        NXLOG_E(kTag, "protect %llx (+%llx): platform::protect failed", static_cast<unsigned long long>(start),
                static_cast<unsigned long long>(end - start));
        return false;
    }
    fixed_update(start, end, FixedOp::Protect, p);
    return true;
}

uint64_t alloc_kernel(uint64_t size, uint64_t align) {
    if (!initialised() && !init()) return 0;
    if (align == 0) align = kPage;
    if (align & (align - 1)) {
        NXLOG_E(kTag, "alloc_kernel: alignment %llx is not a power of two", static_cast<unsigned long long>(align));
        return 0;
    }
    align = std::max(align, kPage);
    if (size == 0) size = 1;
    if (size > kKernelSize) return 0;
    size = align_up(size, kPage);

    std::lock_guard lk(g_kernel_mu);
    const uint64_t a = align_up(g_kernel_next, align);
    if (a < g_kernel_next || a > kKernelBase + kKernelSize || size > kKernelBase + kKernelSize - a) {
        NXLOG_E(kTag, "alloc_kernel: kernel region exhausted (%llx used of %llx)",
                static_cast<unsigned long long>(g_kernel_next - kKernelBase),
                static_cast<unsigned long long>(kKernelSize));
        return 0;
    }
    if (!commit(a, size, Prot::RW)) return 0;
    g_kernel_next = a + size;
    return a;
}

bool is_mapped(uint64_t addr, uint64_t size) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, size, &start, &end)) return false;
    {
        std::lock_guard hk(g_heap_mu);
        if (in_heap_view(start, end)) {
            const uint64_t p0 = (start - kHeapBase) / kPage, p1 = (end - kHeapBase) / kPage;
            for (uint64_t q = p0; q < p1; ++q)
                if (g_heap_cls[q] < 2) return false;
            return true;
        }
    }
    // For non-heap memory, use platform page_query to check commit state
    for (uint64_t cur = start; cur < end; ) {
        nxrt::platform::PageState state;
        nxrt::platform::PageProtect protect;
        uint64_t region_base = 0, region_size = 0;
        if (!nxrt::platform::page_query(cur, &state, &protect, &region_base, &region_size))
            return false;
        if (state != nxrt::platform::PageState::Commit) return false;
        // Check if page has any access (not NOACCESS)
        if (protect == nxrt::platform::PageProtect::NoAccess) return false;
        cur = std::min(end, region_base + region_size);
    }
    return true;
}

// ---------------------------------------------------------------------------------------------------------------------
// heap section

int heap_section_parse(const std::string& text, bool* recognised) {
    std::string v = text;
    for (char& ch : v) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    if (recognised) *recognised = true;
    if (v.empty() || v == "auto") return -1;
    if (v == "1" || v == "true" || v == "on" || v == "yes") return 1;
    if (v == "0" || v == "false" || v == "off" || v == "no") return 0;
    if (recognised) *recognised = false;
    return -1;
}

bool heap_create(uint64_t reserve_bytes) {
    if (!initialised() && !init()) return false;
    std::lock_guard lk(g_heap_mu);
    if (g_heap_size) return true;  // a heap already exists: nothing to do

    const uint64_t want = reserve_bytes ? reserve_bytes : g_default_heap.load();
    if (want == 0) {
        NXLOG_E(kTag, "heap_create: no size given and no configured default");
        return false;
    }
    const uint64_t size = align_up(want, kAllocGranularity);
    if (size > kHeapMax) {
        NXLOG_E(kTag, "heap_create: %llu bytes exceed the heap region limit of %llu bytes",
                static_cast<unsigned long long>(size), static_cast<unsigned long long>(kHeapMax));
        return false;
    }
    // [memory] heap_section: auto (default) = a section unless running under Wine (memory.h), 1 = always, 0 = never.
    // true / on / yes and false / off / no work too (heap_section_parse).
    const std::string mode_text = nxrt::config_get_str("memory", "heap_section", "auto");
    // [memory] heap_import_private = 1: keep the heap in anonymous private memory instead of a section. AMD's RADV
    // accepts a VK_EXT_external_memory_host import only when the pages are MAP_PRIVATE anonymous memory: memfd and
    // MAP_SHARED pages are refused with VK_ERROR_INVALID_EXTERNAL_HANDLE, and the pools then fall back to copies (4-7
    // fps where the same run holds 60). On by default on Linux, where that refusal was measured; Windows keeps the
    // section heap, which its driver imports. An explicit heap_section = 1 still wins.
    constexpr bool kImportPrivateDefault =
#if defined(__linux__)
        true;
#else
        false;
#endif
    const bool import_private = nxrt::config_get_bool("memory", "heap_import_private", kImportPrivateDefault);
    bool mode_known = true;
    const int mode = heap_section_parse(mode_text, &mode_known);
    if (!mode_known)
        NXLOG_W(kTag, "[memory] heap_section = %s is not auto, 1/true/on/yes or 0/false/off/no: auto is used", mode_text.c_str());
    // Check for Wine on Linux
    bool wine = false;
#if defined(__linux__)
    // Wine detection would go here if needed
#else
    const HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    wine = ntdll && GetProcAddress(ntdll, "wine_get_version");
#endif
    if (mode == 0 || (mode != 1 && (wine || import_private))) {
        void* p = nxrt::platform::reserve_fixed(reinterpret_cast<void*>(kHeapBase), static_cast<std::size_t>(size));
        if (!p || reinterpret_cast<uint64_t>(p) != kHeapBase) {
            NXLOG_E(kTag, "heap_create: platform::reserve_fixed(%llu MiB) at %llx failed", static_cast<unsigned long long>(size >> 20),
                    static_cast<unsigned long long>(kHeapBase));
            if (p) nxrt::platform::release_fixed(p, size);
            return false;
        }
        g_heap_size = size;
        g_commit_bits.assign((size / kPage + 63) / 64, 0);
        g_heap_cls.assign(static_cast<size_t>(size / kPage), 0);
        g_committed = 0;
        g_committed_peak = 0;
        NXLOG_I(kTag, "heap: private memory of %llu MiB at %llx, no section (%s): no alias views, pools import at their own address",
                static_cast<unsigned long long>(size >> 20), static_cast<unsigned long long>(kHeapBase),
                wine                       ? "Wine"
                : import_private           ? "[memory] heap_import_private"
                : mode_text.empty()        ? "[memory] heap_section"
                                           : mode_text.c_str());
        return true;
    }
    nxrt::platform::Section* sec = nxrt::platform::section_create(size);
    if (!sec) {
        NXLOG_E(kTag, "heap_create: platform::section_create(%llu MiB) failed", static_cast<unsigned long long>(size >> 20));
        return false;
    }
    uint64_t v = nxrt::platform::section_map_view(sec, kHeapBase, 0, size, true);
    if (!v) {
        NXLOG_E(kTag, "heap_create: section_map_view at %llx failed", static_cast<unsigned long long>(kHeapBase));
        nxrt::platform::section_destroy(sec);
        return false;
    }
    if (v != kHeapBase) {
        NXLOG_E(kTag, "heap_create: primary view landed at %llx, not %llx", v, static_cast<unsigned long long>(kHeapBase));
        nxrt::platform::section_unmap_view(v, size);
        nxrt::platform::section_destroy(sec);
        return false;
    }
    g_section = sec;
    g_heap_size = size;
    g_commit_bits.assign((size / kPage + 63) / 64, 0);
    g_heap_cls.assign(static_cast<size_t>(size / kPage), 0);
    g_committed = 0;
    g_committed_peak = 0;
    NXLOG_I(kTag, "heap: section of %llu MiB, primary view at %llx", static_cast<unsigned long long>(size >> 20),
            static_cast<unsigned long long>(kHeapBase));
    return true;
}

bool heap_exists() {
    std::lock_guard lk(g_heap_mu);
    return g_heap_size != 0;
}

bool heap_has_section() {
    std::lock_guard lk(g_heap_mu);
    return g_section != nullptr;
}

uint64_t heap_reserved() {
    std::lock_guard lk(g_heap_mu);
    return g_heap_size;
}

namespace {
// The cause the crash report starts with when the system cannot commit the game's heap: the game answers with svcBreak, which on its own
// says nothing. The launcher shows this sentence after "The game stopped: " (launcher/src-tauri/src/memory.rs has the same one).
constexpr const char* kOutOfMemoryHint =
    "it ran out of memory. Close other programs and try again; on Windows, keep the page file on (system managed).";
bool g_oom_hinted = false;   // under g_heap_mu: the hint is ours to clear
}  // namespace

// Lock order: the write tracker's scope is taken before g_heap_mu, as protect() does. The scope waits for an ImportFreeze over the range,
// and an ImportFreeze holds its slot while it reads the heap's page table (heap_rw_pages, under g_heap_mu): waiting with the lock held,
// neither would end. The commit-limit retries sleep without the lock too, so the page table stays readable for those seconds.
bool heap_commit(uint64_t offset, uint64_t size) {
    uint64_t start = 0, end = 0;
    {
        std::lock_guard lk(g_heap_mu);
        if (!g_heap_size) {
            NXLOG_W(kTag, "heap_commit: no heap");
            return false;
        }
        if (size == 0) return true;
        if (offset > g_heap_size || size > g_heap_size - offset) {
            NXLOG_E(kTag, "heap_commit: [%llx, +%llx) is outside the %llu MiB section",
                    static_cast<unsigned long long>(offset), static_cast<unsigned long long>(size),
                    static_cast<unsigned long long>(g_heap_size >> 20));
            return false;
        }
        start = offset & ~(kPage - 1);
        end = align_up(offset + size, kPage);
    }
    const ww::OsWriteScope wws(reinterpret_cast<void*>(kHeapBase + start), end - start);   // MEM_COMMIT makes committed pages read-write again
    std::unique_lock lk(g_heap_mu);
    if (!g_heap_size || end > g_heap_size) return false;   // the heap went away meanwhile
    // The game sets a heap of about 11 GB at boot and all of it is committed here. When the system's commit charge is near its limit (just after
    // the launcher's setup, or with a small page file) this fails, the game turns the result into nn::os OutOfMemory (0x1003) and calls svcBreak.
    // The system grows a page file after such a failure and other processes give memory back, so wait a little and try again.
    // Windows: only for the out-of-commit errors (others will not change by waiting). The lock is let go while sleeping.
    const auto try_commit = [&] {
        bool done = nxrt::platform::commit(reinterpret_cast<void*>(kHeapBase + start), static_cast<std::size_t>(end - start));
#ifdef _WIN32
        const DWORD err = done ? 0 : GetLastError();   // platform::commit is VirtualAlloc here: its error is still the last one
#endif
        if (done) done = nxrt::platform::protect(reinterpret_cast<void*>(kHeapBase + start), static_cast<std::size_t>(end - start), nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE);
#ifdef _WIN32
        return std::make_pair(done, err);
#else
        return std::make_pair(done, 0ul);
#endif
    };
    auto [ok, e] = try_commit();
    for (int attempt = 1; !ok && attempt <= 40; ++attempt) {
#ifdef _WIN32
        if (e != ERROR_COMMITMENT_LIMIT && e != ERROR_NOT_ENOUGH_MEMORY && e != ERROR_COMMITMENT_MINIMUM) break;
#endif
        if (attempt == 1)
            NXLOG_W(kTag, "heap_commit [%llx, +%llx): the system is out of commit (error %lu); waiting up to 10 s for the page file to grow",
                    static_cast<unsigned long long>(start), static_cast<unsigned long long>(end - start), static_cast<unsigned long>(e));
        lk.unlock();
        nxrt::platform::sleep_ns(250000000);  // 250 ms
        lk.lock();
        if (!g_heap_size || end > g_heap_size) return false;
        std::tie(ok, e) = try_commit();
        if (ok) NXLOG_I(kTag, "heap_commit: committed after %d retries", attempt);
    }
    if (!ok) {
#ifdef _WIN32
        NXLOG_E(kTag, "heap_commit [%llx, +%llx): platform::commit failed, error %lu",
                static_cast<unsigned long long>(start), static_cast<unsigned long long>(end - start), static_cast<unsigned long>(e));
        if (e == ERROR_COMMITMENT_LIMIT || e == ERROR_NOT_ENOUGH_MEMORY || e == ERROR_COMMITMENT_MINIMUM) {
            crash_set_memory_hint(kOutOfMemoryHint);
            g_oom_hinted = true;
        }
#else
        NXLOG_E(kTag, "heap_commit [%llx, +%llx): platform::commit failed",
                static_cast<unsigned long long>(start), static_cast<unsigned long long>(end - start));
#endif
        return false;
    }
    if (g_oom_hinted) {         // the game asked again and got it: whatever ends the run now has another cause
        crash_set_memory_hint("");
        g_oom_hinted = false;
    }
    for (uint64_t p = start / kPage; p < end / kPage; p++) {
        if (!bit_test(p)) {
            bit_set(p);
            g_committed += kPage;
        }
        g_heap_cls[p] = 3;       // committed read-write
    }
    if (g_committed > g_committed_peak) g_committed_peak = g_committed;
    g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
    return true;
}

bool heap_decommit(uint64_t offset, uint64_t size) {
    uint64_t start = 0, end = 0;
    {
        std::lock_guard lk(g_heap_mu);
        if (!g_heap_size) return false;
        if (size == 0) return true;
        if (offset > g_heap_size || size > g_heap_size - offset) {
            NXLOG_E(kTag, "heap_decommit: [%llx, +%llx) is outside the section", static_cast<unsigned long long>(offset),
                    static_cast<unsigned long long>(size));
            return false;
        }
        start = offset & ~(kPage - 1);
        end = align_up(offset + size, kPage);
    }
    const ww::OsWriteScope wws(reinterpret_cast<void*>(kHeapBase + start), end - start);   // before g_heap_mu, as in heap_commit
    std::lock_guard lk(g_heap_mu);
    if (!g_heap_size || end > g_heap_size) return false;   // the heap went away meanwhile
    // For section views, decommit is not supported (ERROR_INVALID_PARAMETER), so the pages are made
    // PAGE_NOACCESS through the primary view instead: guest accesses fault, the host pages stay charged to the section
    // (as in smo-recomp's SetMemoryHeapSize), and the alias views still show the section's contents.
    for (uint64_t p = start / kPage; p < end / kPage;) {
        if (!bit_test(p)) {
            p++;
            continue;
        }
        uint64_t run = p;
        while (run < end / kPage && bit_test(run)) {
            const uint64_t addr = kHeapBase + run * kPage;
            if (nxrt::mem::ww::is_retired_page(addr)) {
                // Retired page: the write-watch region was destroyed but guest may still write.
                // Decommit it anyway (make NOACCESS) but clear the retired bit so future faults
                // are not misclassified. This handles the race where guest writes occur between
                // region_destroy and heap_decommit (Issue #77).
                break;
            }
            run++;
        }
        if (run == p) {
            // Single retired page: decommit it and clear the retired bit.
            const uint64_t addr = kHeapBase + p * kPage;
            if (!nxrt::platform::protect(reinterpret_cast<void*>(addr), kPage, nxrt::platform::PROT_NONE)) {
                NXLOG_E(kTag, "heap_decommit [%llx, +%llx): platform::protect failed",
                        static_cast<unsigned long long>(p * kPage), static_cast<unsigned long long>(kPage));
                return false;
            }
            bit_clear(p);
            g_committed -= kPage;
            g_heap_cls[p] = 1;  // no-access
            nxrt::mem::ww::clear_retired_page(addr);
            g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
            p++;
            continue;
        }
        if (!nxrt::platform::protect(reinterpret_cast<void*>(kHeapBase + p * kPage), static_cast<std::size_t>((run - p) * kPage), nxrt::platform::PROT_NONE)) {
            NXLOG_E(kTag, "heap_decommit [%llx, +%llx): platform::protect failed",
                    static_cast<unsigned long long>(p * kPage), static_cast<unsigned long long>((run - p) * kPage));
            return false;
        }
        for (uint64_t q = p; q < run; q++) {
            bit_clear(q);
            g_committed -= kPage;
            g_heap_cls[q] = 1;
        }
        g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
        p = run;
    }
    return true;
}

int heap_rw_pages(uint64_t addr, uint64_t size) {
    uint64_t start = 0, end = 0;
    if (!page_span(addr, size, &start, &end)) return 0;
    std::lock_guard lk(g_heap_mu);
    if (!in_heap_view(start, end)) return -1;
    const uint64_t p0 = (start - kHeapBase) / kPage, p1 = (end - kHeapBase) / kPage;
    for (uint64_t q = p0; q < p1; ++q)
        if (g_heap_cls[q] != 3) return 0;
    return 1;
}

uint64_t heap_epoch() { return g_heap_epoch.load(std::memory_order_seq_cst); }

uint64_t heap_committed() {
    std::lock_guard lk(g_heap_mu);
    return g_committed;
}

uint64_t heap_alias(uint64_t offset, uint64_t size, uint64_t at, Prot p) {
    std::lock_guard lk(g_heap_mu);
    if (!g_heap_size || !g_section) {
        NXLOG_W(kTag, "heap_alias: %s", g_heap_size ? "the heap is private memory (no section): no alias views" : "no heap");
        return 0;
    }
    if (size == 0 || offset % kAllocGranularity || size % kAllocGranularity || offset > g_heap_size ||
        size > g_heap_size - offset) {
        NXLOG_W(kTag, "heap_alias: [%llx, +%llx) must be 64 KiB multiples inside the section",
                static_cast<unsigned long long>(offset), static_cast<unsigned long long>(size));
        return 0;
    }
    if (at % kAllocGranularity) {
        NXLOG_W(kTag, "heap_alias: target %llx is not 64 KiB aligned", static_cast<unsigned long long>(at));
        return 0;
    }
    const bool write = (p == Prot::RW || p == Prot::RWX);

    ww::ban_section(offset, size);   // before the view exists: writes through it would not fault in the primary view
    if (at != 0) {
        uint64_t v = nxrt::platform::section_map_view(g_section, at, offset, size, write);
        if (!v) {
            NXLOG_E(kTag, "heap_alias at %llx (section %llx, +%llx): section_map_view failed",
                    static_cast<unsigned long long>(at), static_cast<unsigned long long>(offset),
                    static_cast<unsigned long long>(size));
            return 0;
        }
        if (v != at) {
            nxrt::platform::section_unmap_view(v, size);
            NXLOG_E(kTag, "heap_alias: view landed at %llx, not %llx", v, static_cast<unsigned long long>(at));
            return 0;
        }
        g_aliases.emplace(at, Alias{size, offset, write});
        g_alias_used[at] = size;
        NXLOG_I(kTag, "heap alias: section %llx (+%llx) at %llx", static_cast<unsigned long long>(offset),
                static_cast<unsigned long long>(size), static_cast<unsigned long long>(at));
        return at;
    }

    uint64_t cand = kAliasBase;
    for (int tries = 0; tries < kAliasTries; tries++) {
        cand = find_free_alias(cand, size);
        if (!cand) break;
        uint64_t v = nxrt::platform::section_map_view(g_section, cand, offset, size, write);
        if (v == cand) {
            g_aliases.emplace(cand, Alias{size, offset, write});
            g_alias_used[cand] = size;
            NXLOG_I(kTag, "heap alias: section %llx (+%llx) at %llx", static_cast<unsigned long long>(offset),
                    static_cast<unsigned long long>(size), static_cast<unsigned long long>(cand));
            return cand;
        }
        if (v) nxrt::platform::section_unmap_view(v, size);
        NXLOG_W(kTag, "heap_alias: %llx is taken: marking it unusable",
                static_cast<unsigned long long>(cand));
        g_alias_used[cand] = size;  // refused by the kernel: never offer it again
    }
    NXLOG_E(kTag, "heap_alias: no free range for %llx bytes in the alias region", static_cast<unsigned long long>(size));
    return 0;
}

void* heap_private_view(uint64_t offset, uint64_t size) {
    std::lock_guard lk(g_heap_mu);
    if (!g_section || size == 0 || offset % kAllocGranularity || offset > g_heap_size || size > g_heap_size - offset) return nullptr;
    uint64_t v = nxrt::platform::section_map_view(g_section, 0, offset, size, true);
    return v ? reinterpret_cast<void*>(v) : nullptr;
}

bool heap_private_view_unmap(void* view) {
    return view && nxrt::platform::section_unmap_view(reinterpret_cast<uint64_t>(view), 0);
}

bool heap_alias_unmap(uint64_t view_addr) {
    std::lock_guard lk(g_heap_mu);
    auto it = g_aliases.find(view_addr);
    if (it == g_aliases.end()) {
        NXLOG_W(kTag, "heap_alias_unmap: %llx is not an alias view", static_cast<unsigned long long>(view_addr));
        return false;
    }
    if (!nxrt::platform::section_unmap_view(view_addr, it->second.size)) {
        NXLOG_E(kTag, "heap_alias_unmap %llx: section_unmap_view failed",
                static_cast<unsigned long long>(view_addr));
        return false;
    }
    g_alias_used.erase(view_addr);
    g_aliases.erase(it);
    return true;
}

void heap_alias_ranges(std::vector<std::pair<uint64_t, uint64_t>>& out) {
    std::lock_guard lk(g_heap_mu);
    for (const auto& a : g_aliases) out.emplace_back(a.second.offset, a.second.size);
}

size_t heap_alias_count() {
    std::lock_guard lk(g_heap_mu);
    return g_aliases.size();
}

bool heap_offset_of(uint64_t addr, uint64_t* offset) {
    if (!offset) return false;
    std::lock_guard lk(g_heap_mu);
    if (g_heap_size && addr >= kHeapBase && addr - kHeapBase < g_heap_size) {
        *offset = addr - kHeapBase;
        return true;
    }
    auto it = g_aliases.upper_bound(addr);
    if (it == g_aliases.begin()) return false;
    --it;
    if (addr - it->first < it->second.size) {
        *offset = it->second.offset + (addr - it->first);
        return true;
    }
    return false;
}

// ---------------------------------------------------------------------------------------------------------------------
// vm map (svcQueryMemory)

std::string describe_page(uint64_t addr) {
    std::string out;
    char line[256];
    bool heap_outside = false, vm_outside = false;
    {
        std::unique_lock lk(g_heap_mu, std::try_to_lock);
        if (!lk.owns_lock()) out += "  heap metadata: busy\n";
        else if (addr >= kHeapBase && addr - kHeapBase < g_heap_size) {
            const uint64_t pg = (addr - kHeapBase) / kPage;
            std::snprintf(line, sizeof line, "  heap metadata: page=%llu committed=%d class=%u epoch=%llu (class: 0=reserved 1=noaccess 2=readonly 3=readwrite)\n",
                (unsigned long long)pg, bit_test(pg), (unsigned)g_heap_cls[pg], (unsigned long long)g_heap_epoch.load());
            out += line;
        } else {
            heap_outside = true;
            out += "  heap metadata: not applicable (address is outside the primary heap)\n";
        }
    }
    {
        std::unique_lock lk(g_vm_mu, std::try_to_lock);
        if (!lk.owns_lock()) out += "  guest VM metadata: busy\n";
        else {
            auto it = g_vm.upper_bound(addr);
            if (it != g_vm.begin() && addr - std::prev(it)->second.addr < std::prev(it)->second.size) {
                const auto& v = std::prev(it)->second;
                std::snprintf(line, sizeof line, "  guest VM: base=0x%llx size=0x%llx state=0x%x perm=0x%x\n",
                    (unsigned long long)v.addr, (unsigned long long)v.size, v.state, v.perm);
                out += line;
            } else {
                vm_outside = true;
                out += "  guest VM: free\n";
            }
        }
    }
    // The first 64 KiB are below the runtime's lowest guest mapping (kAliasBase). A fault there is consistent
    // with a null pointer plus a small field offset; the heap lines above locate the address, they do not
    // diagnose a heap fault.
    if (heap_outside && vm_outside && addr < kAllocGranularity) {
        std::snprintf(line, sizeof line,
            "  guest access: near-null address 0x%llx (first 64 KiB, below the runtime's lowest guest mapping; consistent with a null pointer plus a small field offset, not evidence of heap corruption)\n",
            (unsigned long long)addr);
        out += line;
    }
    return out;
}

void vm_set(uint64_t addr, uint64_t size, uint32_t state, uint32_t perm) {
    if (size == 0 || addr + size < addr) return;
    const uint64_t end = addr + size;
    std::lock_guard lk(g_vm_mu);
    // Cut every block that overlaps [addr, end); the parts outside the new range stay.
    auto it = g_vm.lower_bound(addr);
    if (it != g_vm.begin()) {
        auto p = std::prev(it);
        if (p->second.addr + p->second.size > addr) it = p;
    }
    while (it != g_vm.end() && it->second.addr < end) {
        VmInfo b = it->second;
        it = g_vm.erase(it);
        if (b.addr < addr) g_vm.emplace(b.addr, VmInfo{b.addr, addr - b.addr, b.state, b.perm});
        if (b.addr + b.size > end) g_vm.emplace(end, VmInfo{end, b.addr + b.size - end, b.state, b.perm});
    }
    if (state != kMemFree) g_vm.emplace(addr, VmInfo{addr, size, state, perm});
}

VmInfo vm_query(uint64_t addr) {
    std::lock_guard lk(g_vm_mu);
    auto it = g_vm.upper_bound(addr);  // first block that starts after addr
    if (it != g_vm.begin()) {
        auto p = std::prev(it);
        if (addr < p->second.addr + p->second.size) return p->second;
        const uint64_t gap_start = p->second.addr + p->second.size;
        const uint64_t gap_end = it == g_vm.end() ? kVmEnd : it->first;
        return VmInfo{gap_start, gap_end - gap_start, kMemFree, 0};
    }
    const uint64_t gap_end = it == g_vm.end() ? kVmEnd : it->first;
    return VmInfo{0, gap_end, kMemFree, 0};
}

// ---------------------------------------------------------------------------------------------------------------------
// checkpoint serialization (documented in include/nxrt/memory.h)
//
// Stable little-endian layout, version 1 (magic "EWMM"):
//   u32 magic, u32 version, u32 flags
//   u64 heap_size, u64 heap_committed, u64 heap_committed_peak
//   u32 bit_word_count, u64 bit_words[]
//   u32 class_count, u8 page_class[]
//   u32 data_page_count, { u32 page_index, u8 bytes[4096] }[]
//   u32 alias_count, { u64 view, u64 size, u64 offset, u8 write }[]
//   u32 vm_count, { u64 addr, u64 size, u32 state, u32 perm }[]
//   u64 kernel_next
//   u32 fixed_count, { u64 addr, u64 reserved_size, u32 tag_len, u8 tag[], u32 seg_count,
//                       { u64 offset, u64 size, u32 prot, u8 has_data, u8 data[size if has_data] }[] }[]
namespace {
constexpr uint32_t kMemSnapMagic = 0x4D4D5745;  // "EWMM" little-endian
constexpr uint32_t kMemSnapVersion = 1;

void ms_u32(std::vector<uint8_t>& o, uint32_t v) {
    for (int i = 0; i < 4; ++i) o.push_back(static_cast<uint8_t>(v >> (i * 8)));
}
void ms_u64(std::vector<uint8_t>& o, uint64_t v) {
    for (int i = 0; i < 8; ++i) o.push_back(static_cast<uint8_t>(v >> (i * 8)));
}
void ms_bytes(std::vector<uint8_t>& o, const void* p, std::size_t n) {
    const auto* b = static_cast<const uint8_t*>(p);
    o.insert(o.end(), b, b + n);
}
struct MsReader {
    const uint8_t* p = nullptr;
    std::size_t n = 0, pos = 0;
    MsReader(const std::vector<uint8_t>& v) : p(v.data()), n(v.size()) {}
    std::size_t left() const { return pos <= n ? n - pos : 0; }
    bool bytes(std::size_t len, const uint8_t** out) {
        if (left() < len) return false;
        if (out) *out = p + pos;
        pos += len;
        return true;
    }
    bool u8(uint8_t* out) {
        if (left() < 1) return false;
        *out = p[pos++];
        return true;
    }
    bool u32(uint32_t* out) {
        const uint8_t* b = nullptr;
        if (!bytes(4, &b)) return false;
        *out = static_cast<uint32_t>(b[0]) | (static_cast<uint32_t>(b[1]) << 8) |
               (static_cast<uint32_t>(b[2]) << 16) | (static_cast<uint32_t>(b[3]) << 24);
        return true;
    }
    bool u64(uint64_t* out) {
        const uint8_t* b = nullptr;
        if (!bytes(8, &b)) return false;
        uint64_t v = 0;
        for (int i = 7; i >= 0; --i) v = (v << 8) | b[i];
        *out = v;
        return true;
    }
};

bool valid_prot(uint32_t p) { return p <= static_cast<uint32_t>(Prot::RWX); }
}  // namespace

bool snapshot_capture(std::vector<uint8_t>* payload, std::string* err) {
    if (!payload) {
        if (err) *err = "no payload output";
        return false;
    }
    if (!initialised()) {
        if (err) *err = "guest memory is not initialised";
        return false;
    }

    uint64_t heap_size = 0, committed = 0, peak = 0;
    std::vector<uint64_t> bits;
    std::vector<uint8_t> cls;
    std::vector<std::pair<uint32_t, std::vector<uint8_t>>> data_pages;
    struct AliasSnap { uint64_t view, size, offset; bool write; };
    std::vector<AliasSnap> aliases;
    {
        std::lock_guard lk(g_heap_mu);
        heap_size = g_heap_size;
        committed = g_committed;
        peak = g_committed_peak;
        bits = g_commit_bits;
        cls = g_heap_cls;
        for (uint64_t p = 0; p < cls.size(); ++p) {
            if (cls[static_cast<std::size_t>(p)] >= 2) {
                std::vector<uint8_t> page(kPage);
                std::memcpy(page.data(), reinterpret_cast<const void*>(kHeapBase + p * kPage), kPage);
                data_pages.emplace_back(static_cast<uint32_t>(p), std::move(page));
            }
        }
        for (const auto& [view, a] : g_aliases) aliases.push_back({view, a.size, a.offset, a.write});
    }

    std::vector<VmInfo> vm;
    {
        std::lock_guard lk(g_vm_mu);
        vm.reserve(g_vm.size());
        for (const auto& [addr, b] : g_vm) vm.push_back(b);
    }
    uint64_t kernel_next = 0;
    {
        std::lock_guard lk(g_kernel_mu);
        kernel_next = g_kernel_next;
    }
    std::map<uint64_t, Fixed> fixed_copy;
    {
        std::lock_guard lk(g_fixed_mu);
        fixed_copy = g_fixed;
    }

    std::vector<uint8_t> out;
    out.reserve(64 + bits.size() * 8 + cls.size() + data_pages.size() * (kPage + 4));
    ms_u32(out, kMemSnapMagic);
    ms_u32(out, kMemSnapVersion);
    ms_u32(out, 0);
    ms_u64(out, heap_size);
    ms_u64(out, committed);
    ms_u64(out, peak);
    ms_u32(out, static_cast<uint32_t>(bits.size()));
    for (uint64_t w : bits) ms_u64(out, w);
    ms_u32(out, static_cast<uint32_t>(cls.size()));
    if (!cls.empty()) ms_bytes(out, cls.data(), cls.size());
    ms_u32(out, static_cast<uint32_t>(data_pages.size()));
    for (const auto& [idx, page] : data_pages) {
        ms_u32(out, idx);
        ms_bytes(out, page.data(), page.size());
    }
    ms_u32(out, static_cast<uint32_t>(aliases.size()));
    for (const AliasSnap& a : aliases) {
        ms_u64(out, a.view);
        ms_u64(out, a.size);
        ms_u64(out, a.offset);
        out.push_back(a.write ? 1 : 0);
    }
    ms_u32(out, static_cast<uint32_t>(vm.size()));
    for (const VmInfo& b : vm) {
        ms_u64(out, b.addr);
        ms_u64(out, b.size);
        ms_u32(out, b.state);
        ms_u32(out, b.perm);
    }
    ms_u64(out, kernel_next);
    ms_u32(out, static_cast<uint32_t>(fixed_copy.size()));
    for (const auto& [addr, f] : fixed_copy) {
        ms_u64(out, addr);
        ms_u64(out, f.size);
        ms_u32(out, static_cast<uint32_t>(f.tag.size()));
        if (!f.tag.empty()) ms_bytes(out, f.tag.data(), f.tag.size());
        ms_u32(out, static_cast<uint32_t>(f.segments.size()));
        for (const FixedSeg& s : f.segments) {
            ms_u64(out, s.start - addr);
            ms_u64(out, s.end - s.start);
            ms_u32(out, static_cast<uint32_t>(s.prot));
            const bool has_data = s.prot != Prot::None;
            out.push_back(has_data ? 1 : 0);
            if (has_data) ms_bytes(out, reinterpret_cast<const void*>(s.start), static_cast<std::size_t>(s.end - s.start));
        }
    }
    *payload = std::move(out);
    return true;
}

bool snapshot_restore(const std::vector<uint8_t>& payload, std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    if (!initialised()) return fail("guest memory is not initialised");
    MsReader r(payload);
    uint32_t magic = 0, version = 0, flags = 0;
    if (!r.u32(&magic) || !r.u32(&version) || !r.u32(&flags)) return fail("memory snapshot is truncated");
    if (magic != kMemSnapMagic) return fail("memory snapshot has an unknown magic");
    if (version != kMemSnapVersion) return fail("unsupported memory snapshot version " + std::to_string(version));
    if (flags != 0) return fail("memory snapshot has unsupported flags");

    uint64_t heap_size = 0, committed = 0, peak = 0;
    if (!r.u64(&heap_size) || !r.u64(&committed) || !r.u64(&peak)) return fail("memory snapshot is truncated");
    if (heap_size % kAllocGranularity != 0 || heap_size > kHeapMax) return fail("memory snapshot heap size is invalid");
    const uint64_t page_count = heap_size / kPage;
    const uint32_t words_want = static_cast<uint32_t>((page_count + 63) / 64);
    uint32_t word_count = 0;
    if (!r.u32(&word_count) || word_count != words_want) return fail("memory snapshot heap bitmap size does not match heap size");
    std::vector<uint64_t> bits(word_count);
    for (uint32_t i = 0; i < word_count; ++i)
        if (!r.u64(&bits[i])) return fail("memory snapshot heap bitmap is truncated");
    uint64_t set_pages = 0;
    for (uint64_t p = 0; p < page_count; ++p)
        if ((bits[static_cast<std::size_t>(p / 64)] >> (p % 64)) & 1) ++set_pages;
    if (set_pages * kPage != committed) return fail("memory snapshot committed byte count does not match its bitmap");
    if (peak < committed || peak > heap_size) return fail("memory snapshot peak committed value is invalid");

    uint32_t cls_count = 0;
    if (!r.u32(&cls_count) || cls_count != page_count) return fail("memory snapshot page table size does not match heap size");
    const uint8_t* cls_ptr = nullptr;
    if (!r.bytes(page_count, &cls_ptr)) return fail("memory snapshot page table is truncated");
    std::vector<uint8_t> cls(cls_ptr, cls_ptr + page_count);
    for (uint8_t c : cls)
        if (c > 3) return fail("memory snapshot has an invalid page class");

    uint32_t data_count = 0;
    if (!r.u32(&data_count)) return fail("memory snapshot is truncated");
    if (data_count > page_count) return fail("memory snapshot has more data pages than heap pages");
    struct PageData { uint32_t index; std::vector<uint8_t> bytes; };
    std::vector<PageData> pages;
    pages.reserve(data_count);
    int64_t prev_page = -1;
    for (uint32_t i = 0; i < data_count; ++i) {
        uint32_t idx = 0;
        const uint8_t* b = nullptr;
        if (!r.u32(&idx) || !r.bytes(kPage, &b)) return fail("memory snapshot heap data is truncated");
        if (static_cast<int64_t>(idx) <= prev_page) return fail("memory snapshot heap data pages are not strictly ordered");
        if (idx >= page_count || cls[idx] < 2) return fail("memory snapshot has data for a non-readable heap page");
        prev_page = idx;
        pages.push_back({idx, std::vector<uint8_t>(b, b + kPage)});
    }
    // Every readable heap page must carry its captured bytes; otherwise restore would silently keep stale or zeroed data.
    {
        size_t k = 0;
        for (uint64_t p = 0; p < page_count; ++p) {
            if (cls[static_cast<size_t>(p)] < 2) continue;
            if (k >= pages.size() || pages[k].index != p)
                return fail("memory snapshot is missing data for a readable heap page");
            ++k;
        }
    }

    uint32_t alias_count = 0;
    if (!r.u32(&alias_count) || alias_count > 0x10000u) return fail("memory snapshot alias count is invalid");
    struct AliasSnap { uint64_t view, size, offset; bool write; };
    std::vector<AliasSnap> aliases;
    aliases.reserve(alias_count);
    for (uint32_t i = 0; i < alias_count; ++i) {
        AliasSnap a{};
        uint8_t w = 0;
        if (!r.u64(&a.view) || !r.u64(&a.size) || !r.u64(&a.offset) || !r.u8(&w)) return fail("memory snapshot alias table is truncated");
        if (w > 1) return fail("memory snapshot alias has an invalid write flag");
        a.write = w != 0;
        if (a.size == 0 || a.size % kAllocGranularity || a.offset % kAllocGranularity || a.offset > heap_size || a.size > heap_size - a.offset)
            return fail("memory snapshot alias range is outside the heap section");
        if (a.view % kAllocGranularity || a.view < kAliasBase || a.size > kAliasBase + kAliasSize - a.view)
            return fail("memory snapshot alias view is outside the alias region");
        for (const AliasSnap& o : aliases) {
            if (a.view < o.view + o.size && o.view < a.view + a.size) return fail("memory snapshot alias views overlap");
        }
        aliases.push_back(a);
    }

    uint32_t vm_count = 0;
    if (!r.u32(&vm_count) || vm_count > 0x100000u) return fail("memory snapshot VM count is invalid");
    std::vector<VmInfo> vm;
    vm.reserve(vm_count);
    for (uint32_t i = 0; i < vm_count; ++i) {
        VmInfo b{};
        if (!r.u64(&b.addr) || !r.u64(&b.size) || !r.u32(&b.state) || !r.u32(&b.perm)) return fail("memory snapshot VM table is truncated");
        if (b.size == 0 || b.addr >= kVmEnd || b.size > kVmEnd - b.addr) return fail("memory snapshot VM block is outside the guest address space");
        if (b.state == kMemFree) return fail("memory snapshot VM block has the free state");
        if (!vm.empty()) {
            const VmInfo& p = vm.back();
            if (b.addr < p.addr || b.addr - p.addr < p.size) return fail("memory snapshot VM blocks are not sorted or overlap");
        }
        vm.push_back(b);
    }

    uint64_t kernel_next = 0;
    if (!r.u64(&kernel_next)) return fail("memory snapshot is truncated");
    if (kernel_next < kKernelBase || kernel_next > kKernelBase + kKernelSize || kernel_next % kPage != 0)
        return fail("memory snapshot kernel cursor is outside the kernel region");

    uint32_t fixed_count = 0;
    if (!r.u32(&fixed_count) || fixed_count > 0x10000u) return fail("memory snapshot fixed-region count is invalid");
    struct SegSnap { uint64_t off, len; Prot prot; std::vector<uint8_t> data; };
    struct FixedSnap { uint64_t addr, size; std::string tag; std::vector<SegSnap> segs; };
    std::vector<FixedSnap> fixed;
    fixed.reserve(fixed_count);
    std::map<uint64_t, Fixed> cur_fixed;
    {
        std::lock_guard lk(g_fixed_mu);
        cur_fixed = g_fixed;
    }
    for (uint32_t i = 0; i < fixed_count; ++i) {
        FixedSnap f{};
        uint32_t tag_len = 0, seg_count = 0;
        if (!r.u64(&f.addr) || !r.u64(&f.size) || !r.u32(&tag_len) || tag_len > 4096) return fail("memory snapshot fixed-region header is invalid");
        const uint8_t* tb = nullptr;
        if (!r.bytes(tag_len, &tb)) return fail("memory snapshot fixed-region tag is truncated");
        f.tag.assign(reinterpret_cast<const char*>(tb), tag_len);
        if (!r.u32(&seg_count) || seg_count > 0x100000u) return fail("memory snapshot fixed-region segment count is invalid");
        uint64_t prev_end = 0;
        for (uint32_t s = 0; s < seg_count; ++s) {
            SegSnap seg{};
            uint32_t prot = 0;
            uint8_t has_data = 0;
            if (!r.u64(&seg.off) || !r.u64(&seg.len) || !r.u32(&prot) || !r.u8(&has_data)) return fail("memory snapshot fixed segment is truncated");
            if (!valid_prot(prot)) return fail("memory snapshot fixed segment has an invalid protection");
            seg.prot = static_cast<Prot>(prot);
            if (seg.off % kPage || seg.len == 0 || seg.len % kPage || seg.off > f.size || seg.len > f.size - seg.off || seg.off < prev_end)
                return fail("memory snapshot fixed segment range is invalid or overlaps");
            prev_end = seg.off + seg.len;
            const bool readable = seg.prot != Prot::None;
            if ((has_data != 0) != readable) return fail("memory snapshot fixed segment data flag does not match its protection");
            if (readable) {
                const uint8_t* sb = nullptr;
                if (!r.bytes(static_cast<std::size_t>(seg.len), &sb)) return fail("memory snapshot fixed segment data is truncated");
                seg.data.assign(sb, sb + seg.len);
            }
            f.segs.push_back(std::move(seg));
        }
        auto it = cur_fixed.find(f.addr);
        if (it == cur_fixed.end() || it->second.size != f.size) return fail("memory snapshot fixed region does not match a current reservation");
        for (const FixedSnap& o : fixed)
            if (o.addr == f.addr) return fail("memory snapshot lists a fixed region twice");
        fixed.push_back(std::move(f));
    }
    if (fixed.size() != cur_fixed.size()) return fail("memory snapshot is missing a current fixed region");
    if (r.left() != 0) return fail("memory snapshot has trailing bytes");

    // ---- validation is complete; mutate now ----
    uint64_t existing_heap = 0;
    bool has_section = false;
    {
        std::lock_guard lk(g_heap_mu);
        existing_heap = g_heap_size;
        has_section = g_section != nullptr;
    }
    if (existing_heap != 0 && heap_size != 0 && existing_heap != heap_size)
        return fail("memory snapshot heap size does not match the live heap");
    if (!aliases.empty() && (heap_size == 0 || (existing_heap != 0 && !has_section)))
        return fail("memory snapshot has alias views but the heap has no section");
    if (heap_size != 0 && existing_heap == 0) {
        if (!heap_create(heap_size)) return fail("memory snapshot could not create a heap of the captured size");
    }

    // Fixed regions: drop the current committed segments, then re-commit and copy captured bytes.
    for (const FixedSnap& f : fixed) {
        std::vector<FixedSeg> old;
        {
            std::lock_guard lk(g_fixed_mu);
            auto it = g_fixed.find(f.addr);
            if (it == g_fixed.end() || it->second.size != f.size) return fail("fixed reservation changed during restore");
            old = it->second.segments;
            it->second.segments.clear();
        }
        for (const FixedSeg& s : old) {
            if (!nxrt::platform::decommit(reinterpret_cast<void*>(s.start), static_cast<std::size_t>(s.end - s.start)))
                return fail("could not release a previous fixed-region segment during restore");
        }
        for (const SegSnap& s : f.segs) {
            const uint64_t addr = f.addr + s.off;
            const std::size_t len = static_cast<std::size_t>(s.len);
            if (!nxrt::platform::commit(reinterpret_cast<void*>(addr), len)) return fail("could not commit a fixed-region segment during restore");
            bool ok = nxrt::platform::protect(reinterpret_cast<void*>(addr), len, nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE);
            if (ok && !s.data.empty()) std::memcpy(reinterpret_cast<void*>(addr), s.data.data(), len);
            if (ok) ok = nxrt::platform::protect(reinterpret_cast<void*>(addr), len, prot_platform(s.prot));
            if (!ok) return fail("could not initialise a fixed-region segment during restore");
            {
                std::lock_guard lk(g_fixed_mu);
                auto it = g_fixed.find(f.addr);
                if (it == g_fixed.end()) return fail("fixed reservation disappeared during restore");
                if (!it->second.segments.empty() && it->second.segments.back().end == addr && it->second.segments.back().prot == s.prot)
                    it->second.segments.back().end = addr + s.len;
                else
                    it->second.segments.push_back({addr, addr + s.len, s.prot});
            }
        }
    }

    // Heap page table, page bytes and alias views.
    {
        std::lock_guard lk(g_heap_mu);
        if (heap_size == 0) {
            if (g_heap_size != 0) {
                for (const auto& [view, rec] : g_aliases)
                    (void)nxrt::platform::section_unmap_view(view, rec.size);
                g_aliases.clear();
                g_alias_used.clear();
                if (!g_section) (void)nxrt::platform::release(reinterpret_cast<void*>(kHeapBase), static_cast<std::size_t>(g_heap_size));
                else (void)nxrt::platform::section_unmap_view(kHeapBase, g_heap_size);
                nxrt::platform::section_destroy(g_section);
                g_section = nullptr;
                g_heap_size = 0;
                g_commit_bits.clear();
                g_heap_cls.clear();
            }
            g_committed = 0;
            g_committed_peak = 0;
            g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
        } else {
            if (g_heap_size != heap_size) return fail("heap size changed during restore");
            if (!aliases.empty() && !g_section) return fail("heap has no section for the captured alias views");
            for (const auto& [view, rec] : g_aliases) {
                if (!nxrt::platform::section_unmap_view(view, rec.size)) return fail("could not unmap a heap alias during restore");
            }
            g_aliases.clear();
            g_alias_used.clear();
            std::size_t pi = 0;
            for (uint64_t p = 0; p < page_count; ++p) {
                const uint64_t addr = kHeapBase + p * kPage;
                const uint8_t cur = g_heap_cls[static_cast<std::size_t>(p)];
                const uint8_t want = cls[static_cast<std::size_t>(p)];
                const uint8_t* page_bytes = nullptr;
                if (pi < pages.size() && pages[pi].index == p) page_bytes = pages[pi++].bytes.data();
                if (want == 0) {
                    if (cur != 0) {
                        if (!nxrt::platform::decommit(reinterpret_cast<void*>(addr), kPage) &&
                            !nxrt::platform::protect(reinterpret_cast<void*>(addr), kPage, nxrt::platform::PROT_NONE))
                            return fail("could not decommit a heap page during restore");
                    }
                } else {
                    if (cur == 0 && !nxrt::platform::commit(reinterpret_cast<void*>(addr), kPage))
                        return fail("could not commit a heap page during restore");
                    if (want == 1) {
                        if (!nxrt::platform::protect(reinterpret_cast<void*>(addr), kPage, nxrt::platform::PROT_NONE))
                            return fail("could not protect a heap page no-access during restore");
                    } else {
                        if (!nxrt::platform::protect(reinterpret_cast<void*>(addr), kPage, nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE))
                            return fail("could not make a heap page writable during restore");
                        if (page_bytes) std::memcpy(reinterpret_cast<void*>(addr), page_bytes, kPage);
                        if (want == 2 && !nxrt::platform::protect(reinterpret_cast<void*>(addr), kPage, nxrt::platform::PROT_READ))
                            return fail("could not make a heap page read-only during restore");
                    }
                }
                g_heap_cls[static_cast<std::size_t>(p)] = want;
            }
            g_commit_bits = bits;
            g_committed = committed;
            g_committed_peak = peak;
            for (const AliasSnap& a : aliases) {
                ww::ban_section(a.offset, a.size);
                const uint64_t v = nxrt::platform::section_map_view(g_section, a.view, a.offset, a.size, a.write);
                if (v != a.view) {
                    if (v) (void)nxrt::platform::section_unmap_view(v, a.size);
                    return fail("could not recreate a heap alias view at its captured address");
                }
                g_aliases.emplace(a.view, Alias{a.size, a.offset, a.write});
                g_alias_used[a.view] = a.size;
            }
            g_heap_epoch.fetch_add(1, std::memory_order_seq_cst);
        }
    }

    {
        std::lock_guard lk(g_vm_mu);
        g_vm.clear();
        for (const VmInfo& b : vm) g_vm.emplace(b.addr, b);
    }
    {
        std::lock_guard lk(g_kernel_mu);
        g_kernel_next = kernel_next;
    }
    return true;
}

}  // namespace nxrt::mem
