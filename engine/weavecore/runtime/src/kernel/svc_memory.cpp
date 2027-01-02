// SPDX-License-Identifier: GPL-3.0-or-later
// Semantics adapted from SuperMarioWonderRecomp runtime/src/kernel.cpp and svc_process.cpp (MIT, Copyright (c) 2026 BelmanteGu); see THIRD_PARTY_NOTICES.md.
// Memory SVC group (include/nxrt/svc.h): heap, MapMemory/UnmapMemory, QueryMemory, permission and attribute calls, shared,
// transfer and physical memory views in the alias region. The address space and the Horizon vm map are in include/nxrt/memory.h.
#include <bit>

#include <cstddef>
#include <cstring>
#include <functional>
#include <map>
#include <mutex>
#include <vector>

#include "nxrt/game.h"
#include "nxrt/ftrace.h"
#include "nxrt/abi.h"
#include "nxrt/gauge.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"
#include "nxrt/module.h"
#include "nxrt/svc.h"
#include "nxrt/platform.h"

namespace nxrt {
namespace {

constexpr const char* kTag = "svc";
constexpr uint64_t kHeapGranule = 0x200000;        // SetHeapSize: size must be a multiple of 2 MiB
constexpr uint64_t kHeapOverhead = 0x4000000;       // same overhead GetInfo(UsedMemorySize) adds to the heap
constexpr uint64_t kMaxHeapSvc = 0x100000000ull;   // SetHeapSize: larger than 4 GiB is refused
constexpr uint64_t kPageMask = mem::kPage - 1;
constexpr uint32_t kPermR = 1;                     // svc permission bits, same as mem::vm_set perm bits (bit0 R, bit1 W)
constexpr uint32_t kPermRW = 3;

inline unsigned long long U(uint64_t v) { return v; }

// Guards the heap size, the MapMemory list and the alias-region windows below.
std::mutex g_mu;
uint64_t g_heap_cur = 0;                           // bytes; meaningful while mem::heap_exists()

// MapMemory mappings: dst (stack region) is a view of src (heap) that stays writable only through dst.
struct MapRec {
    uint64_t dst, src, size;
    uint32_t src_state, src_perm;   // what the source was before the map (heap, or CodeData for a module's static buffer): UnmapMemory puts it back
};
std::vector<MapRec> g_maps;
// Ranges given the PermissionLocked attribute (SetMemoryAttribute, 16.0.0+): start -> size. The SDK's rtld locks each module's
// RELRO after making it read-only; the kernel then refuses SetMemoryPermission there and QueryMemory reports the attribute.
std::map<uint64_t, uint64_t> g_perm_locked;
constexpr uint32_t kAttrUncached = 0x08, kAttrPermissionLocked = 0x10;   // svc::MemoryAttribute bits
bool overlaps_perm_locked(uint64_t addr, uint64_t size) {   // call with g_mu held
    auto it = g_perm_locked.upper_bound(addr);
    if (it != g_perm_locked.begin()) {
        auto p = std::prev(it);
        if (p->first + p->second > addr) return true;
    }
    return it != g_perm_locked.end() && it->first < addr + size;
}

// Host views in the alias region made by MapSharedMemory and MapTransferMemory, keyed by their address (MapPhysicalMemory: g_phys).
enum class WinKind : uint8_t { Shared, SharedCopy, Transfer };
struct Window {
    uint64_t size;
    WinKind kind;
    uint64_t saved;  // SharedCopy: the section host view while the copy view is mapped. Transfer: the owner's address.
    std::shared_ptr<kernel::KSharedMemory> shared;  // Shared/SharedCopy: keeps the backing alive while the view exists.
};
std::map<uint64_t, Window> g_windows;

uint64_t heap_now() { return mem::heap_exists() ? g_heap_cur : 0; }  // call with g_mu held

// Every byte of [addr, addr+size) lies inside [base, base+len). size is non-zero (callers reject zero sizes first).
bool within(uint64_t addr, uint64_t size, uint64_t base, uint64_t len) {
    return size <= len && addr >= base && addr - base <= len - size;
}
bool in_stack(uint64_t addr, uint64_t size) { return within(addr, size, mem::kStackBase, mem::kStackSize); }
bool in_heap(uint64_t addr, uint64_t size, uint64_t heap) { return within(addr, size, mem::kHeapBase, heap); }
// Every block of [addr, addr + size) is a module's .data/.bss (CodeData or AliasCodeData): states the kernel lets a process reprotect
// (mesosphere: KMemoryState_FlagCanReprotect; the SDK's rtld makes each module's RELRO read-only with SetMemoryPermission).
bool all_code_data(uint64_t addr, uint64_t size) {
    constexpr uint32_t kMemAliasCodeData = 0x09;   // svc::MemoryState_AliasCodeData (not in mem::)
    if (addr + size < addr) return false;
    for (uint64_t a = addr, end = addr + size; a < end;) {
        const mem::VmInfo b = mem::vm_query(a);
        if (b.state != mem::kMemCodeData && b.state != kMemAliasCodeData) return false;
        a = b.addr + b.size;
    }
    return true;
}

// The map region: where MapSharedMemory / MapTransferMemory / MapPhysicalMemory destinations may be, the ASLR region GetInfo reports
// (svc_info.cpp: 0x8000000 + 0x7FF8000000). The SDK picks random free addresses in it (StackGuardManager::MapAtRandomAddress) and retries
// on a refusal, so any address the host can give out exactly is accepted.
constexpr uint64_t kMapRegionBase = 0x0008000000ull, kMapRegionSize = 0x7FF8000000ull;
// The guest layout owns [kMainBase, kKernelBase + kKernelSize) (images, HLE thunks, heap view, stacks, kernel region): only the alias
// region of that span and everything below the main image is open for map calls.
bool in_map_region(uint64_t addr, uint64_t size) {
    return within(addr, size, kMapRegionBase, mem::kMainBase - kMapRegionBase) || within(addr, size, mem::kAliasBase, mem::kAliasSize);
}

// The host reservation behind a window: its base (differs when addr is not 64 KiB aligned) and its whole length. POSIX
// release_fixed needs both, unlike VirtualFree, which releases a reservation from its base address alone.
struct AliasReservation {
    uint64_t base;
    uint64_t size;
};
std::map<uint64_t, AliasReservation> g_reserve_base;   // window address -> its host reservation

// ---- gauges (include/nxrt/gauge.h): every callback takes g_mu, the lock of the state it reads ----
// Removes its gauge when the file's statics are torn down (declared after the containers above, so it goes first).
struct GaugeHook {
    const char* name;
    GaugeHook(const char* n, std::function<int64_t()> f) : name(n) { gauge_register(n, std::move(f)); }
    ~GaugeHook() { gauge_unregister(name); }
};
GaugeHook gauge_heap_bytes("mem.heap_bytes", [] {   // SetHeapSize value (guest heap in use)
    std::lock_guard lk(g_mu);
    return static_cast<int64_t>(heap_now());
});
GaugeHook gauge_maps("mem.maps", [] {   // MapMemory mappings still live (the list only shrinks on UnmapMemory)
    std::lock_guard lk(g_mu);
    return static_cast<int64_t>(g_maps.size());
});
GaugeHook gauge_map_bytes("mem.map_bytes", [] {
    std::lock_guard lk(g_mu);
    uint64_t n = 0;
    for (const MapRec& r : g_maps) n += r.size;
    return static_cast<int64_t>(n);
});
GaugeHook gauge_windows("mem.windows", [] {   // MapSharedMemory / MapTransferMemory / MapPhysicalMemory views live in the alias region
    std::lock_guard lk(g_mu);
    return static_cast<int64_t>(g_windows.size());
});
GaugeHook gauge_window_bytes("mem.window_bytes", [] {
    std::lock_guard lk(g_mu);
    uint64_t n = 0;
    for (const auto& kv : g_windows) n += kv.second.size;
    return static_cast<int64_t>(n);
});
GaugeHook gauge_alias_reservations("mem.alias_reservations", [] {   // host reservations behind those windows
    std::lock_guard lk(g_mu);
    return static_cast<int64_t>(g_reserve_base.size());
});

// Reserves and commits [addr, addr+size) at exactly addr. A host reservation starts on a 64 KiB boundary, so a page-aligned address is
// served by reserving the enclosing 64 KiB range and committing the pages. False when any of it is taken by something else.
bool alias_alloc(uint64_t addr, uint64_t size) {
    const uint64_t base = addr & ~(mem::kAllocGranularity - 1);
    const uint64_t end = (addr + size + mem::kAllocGranularity - 1) & ~(mem::kAllocGranularity - 1);
    void* p = platform::reserve_fixed(reinterpret_cast<void*>(base), static_cast<size_t>(end - base));
    if (!p) return false;
    if (reinterpret_cast<uint64_t>(p) != base ||
        !platform::commit(reinterpret_cast<void*>(addr), static_cast<size_t>(size))) {
        platform::release_fixed(p, static_cast<size_t>(end - base));
        return false;
    }
    g_reserve_base[addr] = AliasReservation{base, end - base};
    return true;
}

// Releases a window made by alias_alloc (its base address, whole allocation). Keeps the reservation record when release fails so a
// retry can release the same range.
bool alias_free(uint64_t addr) {
    uint64_t base = addr, size = 0;
    auto it = g_reserve_base.find(addr);
    if (it != g_reserve_base.end()) {
        base = it->second.base;
        size = it->second.size;
    }
    // munmap, unlike VirtualFree, needs the length the reservation was made with: a zero size fails with EINVAL and leaves the
    // range mapped, so the next MapSharedMemory/MapTransferMemory at that address would be refused.
    if (!platform::release_fixed(reinterpret_cast<void*>(base), static_cast<size_t>(size))) {
        NXLOG_E(kTag, "release_fixed(%llx, %llx) failed", U(base), U(size));
        return false;
    }
    if (it != g_reserve_base.end()) g_reserve_base.erase(it);
    return true;
}

// Logs the refused call with its argument values and sets the result code.
void fail(::Ctx* c, const char* what, uint32_t rc, uint64_t a, uint64_t b, uint64_t d) {
    NXLOG_W(kTag, "%s returned 0x%X (args %llx, %llx, %llx)", what, rc, U(a), U(b), U(d));
    svc_ret(c, rc);
}

// ---- SetHeapSize (0x01) ------------------------------------------------------------------------------------------------------
void set_heap_size(::Ctx* c) {
    const uint64_t size = reg(c, 1);
    if (size % kHeapGranule) {
        fail(c, "SetHeapSize", kernel::kInvalidSize, size, 0, 0);
        return;
    }
    // Switch 1 kernels refuse more than 4 GiB; Switch 2 applications set heaps of several GiB (only nxrt's heap region bounds them)
    const bool s2 = game::info().platform == game::Platform::Switch2;
    if ((!s2 && size > kMaxHeapSvc) || size > mem::kHeapMax) {
        fail(c, "SetHeapSize", kernel::kOutOfMemory, size, 0, 0);
        return;
    }
    {   // the kernel's resource limit: heap + module images + overhead must fit the physical memory it advertises (GetInfo TotalMemorySize)
        uint64_t images = 0;
        for (Module* m : modules()) images += m->size();
        if (size + images + kHeapOverhead > svc_total_memory()) {
            fail(c, "SetHeapSize", kernel::kOutOfMemory, size, images, svc_total_memory());
            return;
        }
    }
    std::lock_guard lk(g_mu);
    if (!mem::heap_exists()) {
        if (!mem::heap_create(0)) {
            fail(c, "SetHeapSize", kernel::kOutOfMemory, size, 0, 0);
            return;
        }
        g_heap_cur = 0;  // a fresh heap (first call, or after mem::shutdown)
    }
    const uint64_t old = g_heap_cur;
    if (size > old && !mem::heap_commit(old, size - old)) {
        fail(c, "SetHeapSize (commit)", kernel::kOutOfMemory, size, old, 0);
        return;
    }
    if (size < old && !mem::heap_decommit(size, old - size)) {
        fail(c, "SetHeapSize (decommit)", kernel::kInvalidMemoryState, size, old, 0);
        return;
    }
    // Only the changed tail is touched in the vm map, so permissions set by SetMemoryPermission on the rest survive.
    if (size > old) mem::vm_set(mem::kHeapBase + old, size - old, mem::kMemHeap, kPermRW);
    if (size < old) mem::vm_set(mem::kHeapBase + size, old - size, mem::kMemFree, 0);
    g_heap_cur = size;
    reg(c, 1) = mem::kHeapBase;
    NXLOG_D(kTag, "SetHeapSize(%llx) -> %llx (was %llx)", U(size), U(mem::kHeapBase), U(old));
    svc_ret(c, kernel::kOk);
}

// ---- SetMemoryPermission (0x02) ----------------------------------------------------------------------------------------------
void set_memory_permission(::Ctx* c) {
    const uint64_t addr = reg(c, 0), size = reg(c, 1);
    const uint32_t perm = static_cast<uint32_t>(reg(c, 2));
    if (addr & kPageMask) {
        fail(c, "SetMemoryPermission", kernel::kInvalidAddress, addr, size, perm);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "SetMemoryPermission", kernel::kInvalidSize, addr, size, perm);
        return;
    }
    if (perm != 0 && perm != kPermR && perm != kPermRW) {
        fail(c, "SetMemoryPermission", kernel::kInvalidPermission, addr, size, perm);
        return;
    }
    std::lock_guard lk(g_mu);
    const bool inside = in_heap(addr, size, heap_now()) || in_stack(addr, size) || all_code_data(addr, size);
    if (!inside || !mem::is_mapped(addr, size) || overlaps_perm_locked(addr, size)) {
        fail(c, "SetMemoryPermission", kernel::kInvalidMemoryState, addr, size, perm);
        return;
    }
    const mem::Prot p = perm == 0 ? mem::Prot::None : (perm == kPermR ? mem::Prot::R : mem::Prot::RW);
    if (!mem::protect(addr, size, p)) {
        fail(c, "SetMemoryPermission (protect)", kernel::kInvalidMemoryState, addr, size, perm);
        return;
    }
    mem::vm_set(addr, size, mem::vm_query(addr).state, perm);
    NXLOG_D(kTag, "SetMemoryPermission(%llx, %llx, %u)", U(addr), U(size), perm);
    svc_ret(c, kernel::kOk);
}

// ---- SetMemoryAttribute (0x03) -----------------------------------------------------------------------------------------------
// The mask and value checks are mesosphere's: the bits are Uncached (8) and PermissionLocked (16); PermissionLocked can only be set.
// Uncached is a no-op here. PermissionLocked needs module .data/.bss (CodeData, mesosphere FlagCanPermissionLock) and is recorded.
void set_memory_attribute(::Ctx* c) {
    const uint64_t addr = reg(c, 0), size = reg(c, 1);
    const uint32_t mask = static_cast<uint32_t>(reg(c, 2)), value = static_cast<uint32_t>(reg(c, 3));
    if (addr & kPageMask) {
        fail(c, "SetMemoryAttribute", kernel::kInvalidAddress, addr, size, mask);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "SetMemoryAttribute", kernel::kInvalidSize, addr, size, mask);
        return;
    }
    constexpr uint32_t kSupported = kAttrUncached | kAttrPermissionLocked;
    if ((mask | value) != mask || (mask | value | kSupported) != kSupported ||
        (mask & kAttrPermissionLocked) != (value & kAttrPermissionLocked)) {
        fail(c, "SetMemoryAttribute", kernel::kInvalidCombination, addr, mask, value);
        return;
    }
    if (addr + size < addr) {
        fail(c, "SetMemoryAttribute", kernel::kInvalidMemoryState, addr, mask, value);
        return;
    }
    if (mask & kAttrPermissionLocked) {
        std::lock_guard lk(g_mu);
        if (!all_code_data(addr, size) || overlaps_perm_locked(addr, size)) {
            fail(c, "SetMemoryAttribute (permission lock)", kernel::kInvalidMemoryState, addr, mask, value);
            return;
        }
        g_perm_locked.emplace(addr, size);
    }
    NXLOG_D(kTag, "SetMemoryAttribute(%llx, %llx, mask %u, value %u)", U(addr), U(size), mask, value);
    svc_ret(c, kernel::kOk);
}

// ---- SetGpuMemoryAttribute (0x80, Switch 2) ----------------------------------------------------------------------------------
// Switch 2 kernels add GPU memory attribute calls (0x80-0x82). Guest memory is plain host memory here and the GPU is the host's
// Vulkan device, so there is no attribute to change: log the arguments (the layout is not documented yet) and succeed.
void set_gpu_memory_attribute(::Ctx* c) {
    NXLOG_D(kTag, "SetGpuMemoryAttribute(%llx, %llx, %llx, %llx)", U(reg(c, 0)), U(reg(c, 1)), U(reg(c, 2)), U(reg(c, 3)));
    svc_ret(c, kernel::kOk);
}

// ---- MapMemory (0x04) / UnmapMemory (0x05) -----------------------------------------------------------------------------------
void map_memory(::Ctx* c) {
    const uint64_t dst = reg(c, 0), src = reg(c, 1), size = reg(c, 2);
    if ((dst | src) & kPageMask) {
        fail(c, "MapMemory", kernel::kInvalidAddress, dst, src, size);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "MapMemory", kernel::kInvalidSize, dst, src, size);
        return;
    }
    static const uint16_t zid = ft::zone_id("MapMemory.pages");
    ft::Scope zs(zid, 1000000, static_cast<uint32_t>(size >> 12));
    uint64_t tq0 = ft::now_ns();
    std::lock_guard lk(g_mu);
    ft::event(ft::zone_id("mm.lock"), tq0, ft::now_ns(), 0); tq0 = ft::now_ns();
    // The source is heap memory or the .data/.bss of a loaded module (state CodeData): the SDK maps thread stacks that live in its
    // own static data (MapAliasStack of a static buffer), which the console allows.
    const mem::VmInfo sv = mem::vm_query(src);
    const bool src_code_data = sv.state == mem::kMemCodeData && src >= sv.addr && src + size <= sv.addr + sv.size;
    if (!in_stack(dst, size) || !(in_heap(src, size, heap_now()) || src_code_data) || !mem::is_mapped(src, size)) {
        fail(c, "MapMemory (range)", kernel::kInvalidMemoryState, dst, src, size);
        return;
    }
    ft::event(ft::zone_id("mm.checks"), tq0, ft::now_ns(), 0); tq0 = ft::now_ns();
    // The destination must be free in the vm map, as on hardware: mapping over a live block would break its bookkeeping.
    const mem::VmInfo d = mem::vm_query(dst);
    if (d.state != mem::kMemFree || d.addr + d.size < dst + size) {
        fail(c, "MapMemory (destination in use)", kernel::kInvalidMemoryState, dst, src, size);
        return;
    }
    if (!mem::commit(dst, size, mem::Prot::RW)) {
        fail(c, "MapMemory (commit)", kernel::kOutOfMemory, dst, src, size);
        return;
    }
    ft::event(ft::zone_id("mm.commit"), tq0, ft::now_ns(), 0); tq0 = ft::now_ns();
    std::memcpy(reinterpret_cast<void*>(dst), reinterpret_cast<const void*>(src), size);
    ft::event(ft::zone_id("mm.memcpy"), tq0, ft::now_ns(), 0); tq0 = ft::now_ns();
    if (!mem::protect(src, size, mem::Prot::None)) {
        mem::decommit(dst, size);
        fail(c, "MapMemory (protect source)", kernel::kInvalidMemoryState, dst, src, size);
        return;
    }
    ft::event(ft::zone_id("mm.protect"), tq0, ft::now_ns(), 0); tq0 = ft::now_ns();
    mem::vm_set(dst, size, mem::kMemStack, kPermRW);
    const mem::VmInfo src_before = mem::vm_query(src);
    mem::vm_set(src, size, src_before.state, 0);  // the source is no-access while mapped
    ft::event(ft::zone_id("mm.vmset"), tq0, ft::now_ns(), 0);
    g_maps.push_back(MapRec{dst, src, size, src_before.state, src_before.perm});
    NXLOG_D(kTag, "MapMemory(dst %llx, src %llx, size %llx)", U(dst), U(src), U(size));
    svc_ret(c, kernel::kOk);
}

void unmap_memory(::Ctx* c) {
    const uint64_t dst = reg(c, 0), src = reg(c, 1), size = reg(c, 2);
    if ((dst | src) & kPageMask) {
        fail(c, "UnmapMemory", kernel::kInvalidAddress, dst, src, size);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "UnmapMemory", kernel::kInvalidSize, dst, src, size);
        return;
    }
    std::lock_guard lk(g_mu);
    for (size_t i = 0; i < g_maps.size(); i++) {
        MapRec& r = g_maps[i];
        // A whole mapping, or its first or last part (the rest stays mapped).
        const bool prefix = dst == r.dst && src == r.src && size <= r.size;
        const bool suffix = size <= r.size && dst + size == r.dst + r.size && src + size == r.src + r.size;
        if (!prefix && !suffix) continue;
        // The source is no-access while mapped: it must be made writable before the copy back.
        if (!mem::protect(src, size, mem::Prot::RW)) {
            fail(c, "UnmapMemory (protect source)", kernel::kInvalidMemoryState, dst, src, size);
            return;
        }
        std::memcpy(reinterpret_cast<void*>(src), reinterpret_cast<const void*>(dst), size);
        if (!mem::decommit(dst, size)) NXLOG_E(kTag, "UnmapMemory: decommit(%llx, %llx) failed", U(dst), U(size));
        if (r.src_perm != kPermRW) {   // the copy back needed it writable; the source had less (SetMemoryPermission before the map)
            const mem::Prot back = r.src_perm == 0 ? mem::Prot::None : (r.src_perm == kPermR ? mem::Prot::R : mem::Prot::RW);
            if (back != mem::Prot::RW && !mem::protect(src, size, back)) NXLOG_E(kTag, "UnmapMemory: protect(%llx, %llx) failed", U(src), U(size));
        }
        mem::vm_set(src, size, r.src_state, r.src_perm);
        mem::vm_set(dst, size, mem::kMemFree, 0);
        if (prefix) {
            r.dst += size;
            r.src += size;
        }
        r.size -= size;
        if (r.size == 0) g_maps.erase(g_maps.begin() + static_cast<std::ptrdiff_t>(i));
        NXLOG_D(kTag, "UnmapMemory(dst %llx, src %llx, size %llx)", U(dst), U(src), U(size));
        svc_ret(c, kernel::kOk);
        return;
    }
    fail(c, "UnmapMemory (no such mapping)", kernel::kInvalidMemoryState, dst, src, size);
}

// ---- QueryMemory (0x06) ------------------------------------------------------------------------------------------------------
// Writes the 0x28-byte MemoryInfo at x0; x1 (PageInfo) is 0.
struct MemoryInfo {
    uint64_t base_address;
    uint64_t size;
    uint32_t type;
    uint32_t attribute;
    uint32_t permission;
    uint32_t ipc_refcount;
    uint32_t device_refcount;
    uint32_t padding;
};
static_assert(sizeof(MemoryInfo) == 0x28, "MemoryInfo is 0x28 bytes");

void query_memory(::Ctx* c) {
    const uint64_t out = reg(c, 0), addr = reg(c, 2);
    if (!out) {
        fail(c, "QueryMemory", kernel::kInvalidAddress, out, addr, 0);
        return;
    }
    const mem::VmInfo vi = mem::vm_query(addr);
    MemoryInfo info{};
    info.base_address = vi.addr;
    info.size = vi.size;
    info.type = vi.state;
    info.permission = vi.perm;
    {
        std::lock_guard lk(g_mu);
        if (vi.state != mem::kMemFree && overlaps_perm_locked(vi.addr, vi.size)) info.attribute |= kAttrPermissionLocked;
    }
    std::memcpy(reinterpret_cast<void*>(out), &info, sizeof info);
    reg(c, 1) = 0;
    NXLOG_D(kTag, "QueryMemory(%llx) -> base %llx size %llx type %u perm %u", U(addr), U(vi.addr), U(vi.size), vi.state,
            vi.perm);
    svc_ret(c, kernel::kOk);
}

// ---- MapSharedMemory (0x13) / UnmapSharedMemory (0x14) ----------------------------------------------------------------------
// The guest picks the address in the alias region. A section-aligned view maps the object's pagefile-backed section directly, so all
// views (with their own Read/ReadWrite permissions) and s->host share the same bytes. Windows file views must start at 64 KiB, so a
// page-aligned address below that keeps the legacy copy-in/copy-out single-view fallback (documented in kernel.h).
#if defined(_WIN32)
constexpr uint64_t kSectionViewAlignment = mem::kAllocGranularity;
#else
constexpr uint64_t kSectionViewAlignment = mem::kPage;
#endif
void map_shared_memory(::Ctx* c) {
    const uint32_t h = static_cast<uint32_t>(reg(c, 0));
    const uint64_t addr = reg(c, 1), size = reg(c, 2);
    const uint32_t perm = static_cast<uint32_t>(reg(c, 3));
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    if (!s) {
        fail(c, "MapSharedMemory (handle)", kernel::kInvalidHandle, h, addr, size);
        return;
    }
    if (addr & kPageMask) {
        fail(c, "MapSharedMemory", kernel::kInvalidAddress, addr, size, h);
        return;
    }
    // KSharedMemory::Map maps the whole page group: a partial size is InvalidSize.
    if (size == 0 || (size & kPageMask) || size != s->size) {
        fail(c, "MapSharedMemory", kernel::kInvalidSize, addr, size, s->size);
        return;
    }
    if (perm != kPermR && perm != kPermRW) {
        fail(c, "MapSharedMemory (permission)", kernel::kInvalidPermission, addr, size, perm);
        return;
    }
    // A guest-created object checks the owner permission; a service-created
    // object is mapped by the guest as the remote process (DontCare accepts Read
    // or ReadWrite, otherwise the stored remote permission must match).
    const uint32_t required_perm = s->owned_by_guest ? s->owner_perm : s->remote_perm;
    if (required_perm != 0 && perm != required_perm) {
        fail(c, "MapSharedMemory (permission)", kernel::kInvalidPermission, addr, size, perm);
        return;
    }
    std::lock_guard lk(g_mu);
    if (!in_map_region(addr, size)) {
        fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
        return;
    }
    const bool section_view = s->section != nullptr && addr % kSectionViewAlignment == 0;
    if (section_view) {
        if (s->copy_view) {
            fail(c, "MapSharedMemory (copy view active)", kernel::kInvalidState, addr, size, h);
            return;
        }
        if (g_windows.find(addr) != g_windows.end()) {
            fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
            return;
        }
        const bool write = perm == kPermRW;
        const uint64_t view = platform::section_map_view(s->section, addr, 0, size, write);
        if (view != addr) {
            if (view) platform::section_unmap_view(view, size);
            fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
            return;
        }
        if (!g_windows.emplace(addr, Window{size, WinKind::Shared, 0, s}).second) {
            platform::section_unmap_view(addr, size);
            fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
            return;
        }
        ++s->view_count;
        mem::vm_set(addr, size, mem::kMemShared, perm);
        NXLOG_D(kTag, "MapSharedMemory(handle %x, addr %llx, size %llx, perm %u)", h, U(addr), U(size), perm);
        svc_ret(c, kernel::kOk);
        return;
    }
    // Non-section-aligned addresses (on Windows, below 64 KiB alignment) and platforms without file sections use the copy
    // fallback and stay single-view.
    if (s->view_count != 0) {
        fail(c, "MapSharedMemory (unaligned view is single-view)", kernel::kInvalidState, addr, size, h);
        return;
    }
    if (!alias_alloc(addr, size)) {
        fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
        return;
    }
    if (!g_windows.emplace(addr, Window{size, WinKind::SharedCopy, s->host, s}).second) {
        alias_free(addr);
        fail(c, "MapSharedMemory (address)", kernel::kInvalidMemoryState, addr, size, h);
        return;
    }
    std::memcpy(reinterpret_cast<void*>(addr), reinterpret_cast<const void*>(s->host), size);
    s->host = addr;
    s->copy_view = true;
    s->view_count = 1;
    mem::vm_set(addr, size, mem::kMemShared, perm);
    NXLOG_D(kTag, "MapSharedMemory(handle %x, addr %llx, size %llx, perm %u)", h, U(addr), U(size), perm);
    svc_ret(c, kernel::kOk);
}

void unmap_shared_memory(::Ctx* c) {
    const uint32_t h = static_cast<uint32_t>(reg(c, 0));
    const uint64_t addr = reg(c, 1), size = reg(c, 2);
    auto s = kernel::handle_as<kernel::KSharedMemory>(h);
    if (!s) {
        fail(c, "UnmapSharedMemory (handle)", kernel::kInvalidHandle, h, addr, size);
        return;
    }
    if (addr & kPageMask) {
        fail(c, "UnmapSharedMemory", kernel::kInvalidAddress, addr, size, h);
        return;
    }
    // KSharedMemory::Unmap requires the object's whole size.
    if (size == 0 || (size & kPageMask) || size != s->size) {
        fail(c, "UnmapSharedMemory", kernel::kInvalidSize, addr, size, s->size);
        return;
    }
    std::lock_guard lk(g_mu);
    auto it = g_windows.find(addr);
    if (it == g_windows.end() || it->second.size != size ||
        (it->second.kind != WinKind::Shared && it->second.kind != WinKind::SharedCopy) || it->second.shared.get() != s.get()) {
        fail(c, "UnmapSharedMemory (not mapped here)", kernel::kInvalidMemoryState, addr, size, h);
        return;
    }
    if (it->second.kind == WinKind::Shared) {
        if (!platform::section_unmap_view(addr, static_cast<size_t>(size))) {
            fail(c, "UnmapSharedMemory (section_unmap_view)", kernel::kInvalidMemoryState, addr, size, h);
            return;
        }
        if (s->view_count > 0) --s->view_count;
    } else {
        // Legacy fallback: copy the single view back into the saved host view, then release the copy view.
        std::memcpy(reinterpret_cast<void*>(it->second.saved), reinterpret_cast<const void*>(addr), size);
        if (!alias_free(addr)) {
            fail(c, "UnmapSharedMemory (release_fixed)", kernel::kInvalidMemoryState, addr, size, h);
            return;
        }
        s->host = it->second.saved;
        s->copy_view = false;
        s->view_count = 0;
    }
    g_windows.erase(it);
    mem::vm_set(addr, size, mem::kMemFree, 0);
    NXLOG_D(kTag, "UnmapSharedMemory(handle %x, addr %llx, size %llx)", h, U(addr), U(size));
    svc_ret(c, kernel::kOk);
}

// ---- CreateSharedMemory (0x50) -----------------------------------------------------------------------------------------------
// x1 size (rounded up to a page), w2 owner permission, w3 remote permission (not enforced); handle in x1.
void create_shared_memory(::Ctx* c) {
    const uint64_t size = reg(c, 1);
    const uint32_t owner_perm = static_cast<uint32_t>(reg(c, 2));
    const uint32_t remote_perm = static_cast<uint32_t>(reg(c, 3));
    if (size == 0 || (size & kPageMask)) {
        fail(c, "CreateSharedMemory", kernel::kInvalidSize, size, 0, 0);
        return;
    }
    if ((owner_perm != kPermR && owner_perm != kPermRW) ||
        (remote_perm != 0 && remote_perm != kPermR && remote_perm != kPermRW)) {
        fail(c, "CreateSharedMemory (permission)", kernel::kInvalidPermission, owner_perm, remote_perm, 0);
        return;
    }
    if (size > mem::kKernelSize) {
        fail(c, "CreateSharedMemory", kernel::kOutOfMemory, size, 0, 0);
        return;
    }
    const uint64_t rounded = (size + kPageMask) & ~kPageMask;
    auto s = std::make_shared<kernel::KSharedMemory>();
    s->size = rounded;
    s->owner_perm = owner_perm;
    s->remote_perm = remote_perm;
    s->owned_by_guest = true;
    if (!s->create_backing()) {
        fail(c, "CreateSharedMemory (alloc)", kernel::kOutOfMemory, size, 0, 0);
        return;
    }
    const uint32_t h = kernel::handle_add(s);
    if (!h) {
        fail(c, "CreateSharedMemory (handle table full)", kernel::kOutOfResource, size, 0, 0);
        return;
    }
    reg(c, 1) = h;
    NXLOG_D(kTag, "CreateSharedMemory(size %llx) -> handle %x", U(rounded), h);
    svc_ret(c, kernel::kOk);
}

// ---- CreateTransferMemory (0x15) ---------------------------------------------------------------------------------------------
// x1 owner address, x2 size, w3 permission (recorded by the guest, not enforced); handle in x1.
void create_transfer_memory(::Ctx* c) {
    const uint64_t addr = reg(c, 1), size = reg(c, 2);
    const uint32_t perm = static_cast<uint32_t>(reg(c, 3));
    if (addr & kPageMask) {
        fail(c, "CreateTransferMemory", kernel::kInvalidAddress, addr, size, perm);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "CreateTransferMemory", kernel::kInvalidSize, addr, size, perm);
        return;
    }
    if (perm != 0 && perm != kPermR && perm != kPermRW) {   // None, Read and ReadWrite are valid
        fail(c, "CreateTransferMemory (permission)", kernel::kInvalidPermission, addr, size, perm);
        return;
    }
    {
        std::lock_guard lk(g_mu);
        if (!mem::is_mapped(addr, size)) {
            fail(c, "CreateTransferMemory (owner range)", kernel::kInvalidMemoryState, addr, size, perm);
            return;
        }
    }
    auto tm = std::make_shared<kernel::KTransferMemory>();
    tm->addr = addr;
    tm->size = size;
    tm->perm = perm;
    const uint32_t h = kernel::handle_add(tm);
    if (!h) {
        fail(c, "CreateTransferMemory (handle table full)", kernel::kOutOfResource, tm->addr, tm->size, 0);
        return;
    }
    reg(c, 1) = h;
    NXLOG_D(kTag, "CreateTransferMemory(addr %llx, size %llx) -> handle %x", U(tm->addr), U(tm->size), h);
    svc_ret(c, kernel::kOk);
}

// ---- MapTransferMemory (0x51) / UnmapTransferMemory (0x52) -------------------------------------------------------------------
// The owner's bytes are copied to the view on map and copied back on unmap (the owner cannot touch them while it is mapped).
void map_transfer_memory(::Ctx* c) {
    const uint32_t h = static_cast<uint32_t>(reg(c, 0));
    const uint64_t addr = reg(c, 1), size = reg(c, 2);
    const uint32_t perm = static_cast<uint32_t>(reg(c, 3));
    auto tm = kernel::handle_as<kernel::KTransferMemory>(h);
    if (!tm) {
        fail(c, "MapTransferMemory (handle)", kernel::kInvalidHandle, h, addr, size);
        return;
    }
    if (addr & kPageMask) {
        fail(c, "MapTransferMemory", kernel::kInvalidAddress, addr, size, h);
        return;
    }
    if (size == 0 || (size & kPageMask) || size != tm->size) {
        fail(c, "MapTransferMemory", kernel::kInvalidSize, addr, size, tm->size);
        return;
    }
    if ((perm != 0 && perm != kPermR && perm != kPermRW) || perm != tm->perm) {
        fail(c, "MapTransferMemory (permission)", kernel::kInvalidState, addr, size, perm);
        return;
    }
    std::lock_guard lk(g_mu);
    if (tm->mapped) {
        fail(c, "MapTransferMemory (already mapped)", kernel::kInvalidState, addr, size, h);
        return;
    }
    if (!in_map_region(addr, size) || !mem::is_mapped(tm->addr, size) || !alias_alloc(addr, size)) {
        fail(c, "MapTransferMemory (address or owner)", kernel::kInvalidMemoryState, addr, tm->addr, size);
        return;
    }
    std::memcpy(reinterpret_cast<void*>(addr), reinterpret_cast<const void*>(tm->addr), size);
    g_windows[addr] = Window{size, WinKind::Transfer, tm->addr, nullptr};
    tm->mapped = true;
    mem::vm_set(addr, size, mem::kMemTransfer, perm);
    NXLOG_D(kTag, "MapTransferMemory(handle %x, addr %llx, size %llx, perm %u)", h, U(addr), U(size), perm);
    svc_ret(c, kernel::kOk);
}

void unmap_transfer_memory(::Ctx* c) {
    const uint32_t h = static_cast<uint32_t>(reg(c, 0));
    const uint64_t addr = reg(c, 1), size = reg(c, 2);
    auto tm = kernel::handle_as<kernel::KTransferMemory>(h);
    if (!tm) {
        fail(c, "UnmapTransferMemory (handle)", kernel::kInvalidHandle, h, addr, size);
        return;
    }
    if (addr & kPageMask) {
        fail(c, "UnmapTransferMemory", kernel::kInvalidAddress, addr, size, h);
        return;
    }
    if (size == 0 || (size & kPageMask) || size != tm->size) {
        fail(c, "UnmapTransferMemory", kernel::kInvalidSize, addr, size, tm->size);
        return;
    }
    std::lock_guard lk(g_mu);
    auto it = g_windows.find(addr);
    if (!tm->mapped || it == g_windows.end() || it->second.kind != WinKind::Transfer || it->second.size != size ||
        it->second.saved != tm->addr) {
        fail(c, "UnmapTransferMemory (not mapped here)", kernel::kInvalidMemoryState, addr, size, h);
        return;
    }
    if (!mem::is_mapped(tm->addr, size)) {
        fail(c, "UnmapTransferMemory (owner gone)", kernel::kInvalidMemoryState, addr, tm->addr, size);
        return;
    }
    std::memcpy(reinterpret_cast<void*>(tm->addr), reinterpret_cast<const void*>(addr), size);
    tm->mapped = false;
    alias_free(addr);
    g_windows.erase(it);
    mem::vm_set(addr, size, mem::kMemFree, 0);
    NXLOG_D(kTag, "UnmapTransferMemory(handle %x, addr %llx, size %llx)", h, U(addr), U(size));
    svc_ret(c, kernel::kOk);
}

// ---- MapPhysicalMemory (0x2C) / UnmapPhysicalMemory (0x2D) -------------------------------------------------------------------
// Page granular, as on the console (mesosphere KPageTable::MapPhysicalMemory / UnmapPhysicalMemory): map backs only the pages of the
// range that are not mapped yet (a fully mapped range succeeds), unmap releases only the mapped pages; every other page of the range must
// be free. nn::os's virtual address memory manager (VAMM) depends on it: it maps and unmaps sub-ranges of the regions it reserved.
// Host side: one reservation per 64 KiB granule, its mapped pages in a 16-bit mask; pages are committed and decommitted individually
// (fresh pages read as zero, like the kernel's cleared pages) and the granule is released when its last page goes.
std::map<uint64_t, uint16_t> g_phys;   // granule base -> mask of the physical pages mapped in it (bit n = page n of the granule)
constexpr uint64_t kGranule = mem::kAllocGranularity;
constexpr uint64_t kGranulePages = kGranule / mem::kPage;
static_assert(kGranulePages == 16, "the page mask of a granule is 16 bits");
// Tests only: makes the Nth platform reserve_fixed/commit call in MapPhysicalMemory fail (1-based, 0 = off).
struct PhysicalFailForTests {
    int reserve_at = 0, commit_at = 0;
    int reserve_calls = 0, commit_calls = 0;
};
PhysicalFailForTests g_phys_fail_for_tests;

uint16_t page_bits(uint64_t g, uint64_t lo, uint64_t hi) {   // the pages of granule g inside [lo, hi)
    const uint64_t a = lo > g ? lo : g, e = hi < g + kGranule ? hi : g + kGranule;
    if (a >= e) return 0;
    const uint64_t first = (a - g) / mem::kPage, n = (e - a) / mem::kPage;
    return static_cast<uint16_t>(((1u << n) - 1u) << first);
}
bool granule_free(uint64_t g) {   // nothing of the host's (or another window's) in the granule
    platform::PageState state;
    platform::PageProtect protect;
    uint64_t region_base, region_size;
    if (!platform::page_query(g, &state, &protect, &region_base, &region_size)) return false;
    return state == platform::PageState::Free && region_base + region_size >= g + kGranule;
}
GaugeHook gauge_physical_bytes("mem.physical_bytes", [] {   // MapPhysicalMemory pages mapped now
    std::lock_guard lk(g_mu);
    uint64_t n = 0;
    for (const auto& kv : g_phys) n += static_cast<uint64_t>(std::popcount(kv.second)) * mem::kPage;
    return static_cast<int64_t>(n);
});

void map_physical_memory(::Ctx* c) {
    const uint64_t addr = reg(c, 0), size = reg(c, 1);
    if (addr & kPageMask) {
        fail(c, "MapPhysicalMemory", kernel::kInvalidAddress, addr, size, 0);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "MapPhysicalMemory", kernel::kInvalidSize, addr, size, 0);
        return;
    }
    std::lock_guard lk(g_mu);
    const uint64_t end = addr + size;
    if (end < addr || !in_map_region(addr, size)) {
        fail(c, "MapPhysicalMemory (outside the map region)", kernel::kInvalidMemoryState, addr, size, 0);
        return;
    }
    // check first (nothing changes on a refusal): each page is mapped physical memory already, or free
    for (uint64_t g = addr & ~(kGranule - 1); g < end; g += kGranule) {
        const uint16_t want = page_bits(g, addr, end);
        auto it = g_phys.find(g);
        const uint16_t add = static_cast<uint16_t>(want & ~(it == g_phys.end() ? 0 : it->second));
        if (!add) continue;
        bool ok = it != g_phys.end() || granule_free(g);
        for (uint64_t i = 0; ok && i < kGranulePages; ++i)
            if ((add & (1u << i)) && mem::vm_query(g + i * mem::kPage).state != mem::kMemFree) ok = false;
        if (!ok) {
            // Say which page and what the host has there: "holds other memory" alone cannot tell a real overlap from a
            // range the runtime itself reserved (the alias region is 8 GiB and only partly used).
            uint64_t bad = g;
            for (uint64_t i = 0; i < kGranulePages; ++i) {
                if ((add & (1u << i)) && mem::vm_query(g + i * mem::kPage).state != mem::kMemFree) {
                    bad = g + i * mem::kPage;
                    break;
                }
            }
            const mem::VmInfo info = mem::vm_query(bad);
            platform::PageState ps{};
            platform::PageProtect pp{};
            uint64_t rb = 0, rs = 0;
            const bool host_ok = platform::page_query(bad, &ps, &pp, &rb, &rs);
            NXLOG_W("svc", "MapPhysicalMemory: %llx (+%llx) vm %llx size %llx state 0x%x; host ok=%d state %d region %llx+%llx",
                    static_cast<unsigned long long>(bad), static_cast<unsigned long long>(kGranule), static_cast<unsigned long long>(info.addr),
                    static_cast<unsigned long long>(info.size), info.state, host_ok ? 1 : 0, static_cast<int>(ps),
                    static_cast<unsigned long long>(rb), static_cast<unsigned long long>(rs));
            fail(c, "MapPhysicalMemory (range holds other memory)", kernel::kInvalidMemoryState, addr, size, 0);
            return;
        }
    }
    struct PhysicalMapChange {
        uint64_t granule;
        bool created;       // this call reserved the granule
        uint16_t old_mask;  // g_phys mask before this call
        uint16_t committed; // pages this call committed successfully
    };
    std::vector<PhysicalMapChange> changes;
    auto rollback = [&] {
        for (auto it = changes.rbegin(); it != changes.rend(); ++it) {
            const uint64_t g = it->granule;
            if (it->created) {
                if (!platform::release_fixed(reinterpret_cast<void*>(g), static_cast<size_t>(kGranule)))
                    NXLOG_E(kTag, "MapPhysicalMemory rollback: releasing %llx failed", U(g));
                mem::vm_set(g, kGranule, mem::kMemFree, 0);
                g_phys.erase(g);
                continue;
            }
            for (uint64_t i = 0; i < kGranulePages; ++i) {
                if (!(it->committed & (1u << i))) continue;
                const uint64_t a = g + i * mem::kPage;
                if (!platform::decommit(reinterpret_cast<void*>(a), static_cast<size_t>(mem::kPage)))
                    NXLOG_E(kTag, "MapPhysicalMemory rollback: decommitting %llx failed", U(a));
                mem::vm_set(a, mem::kPage, mem::kMemFree, 0);
            }
            auto git = g_phys.find(g);
            if (git != g_phys.end()) git->second = it->old_mask;
        }
    };
    g_phys_fail_for_tests.reserve_calls = 0;
    g_phys_fail_for_tests.commit_calls = 0;
    for (uint64_t g = addr & ~(kGranule - 1); g < end; g += kGranule) {
        const uint16_t want = page_bits(g, addr, end);
        auto it = g_phys.find(g);
        bool created = false;
        if (it == g_phys.end()) {
            // Reserve the granule
            ++g_phys_fail_for_tests.reserve_calls;
            const bool injected = g_phys_fail_for_tests.reserve_at != 0 &&
                                  g_phys_fail_for_tests.reserve_calls == g_phys_fail_for_tests.reserve_at;
            void* p = injected ? nullptr : platform::reserve_fixed(reinterpret_cast<void*>(g), static_cast<size_t>(kGranule));
            if (p != reinterpret_cast<void*>(g)) {
                NXLOG_E(kTag, "MapPhysicalMemory: reserving %llx failed", U(g));
                rollback();
                svc_ret(c, kernel::kOutOfMemory);
                return;
            }
            it = g_phys.emplace(g, uint16_t{0}).first;
            created = true;
        }
        const uint16_t add = static_cast<uint16_t>(want & ~it->second);
        if (!add) continue;
        changes.push_back(PhysicalMapChange{g, created, it->second, 0});
        PhysicalMapChange& change = changes.back();
        for (uint64_t i = 0; i < kGranulePages; ++i) {
            if (!(add & (1u << i))) continue;
            uint64_t n = 1;   // a run of pages committed at once
            while (i + n < kGranulePages && (add & (1u << (i + n)))) ++n;
            const uint64_t a = g + i * mem::kPage;
            ++g_phys_fail_for_tests.commit_calls;
            const bool commit_injected = g_phys_fail_for_tests.commit_at != 0 &&
                                         g_phys_fail_for_tests.commit_calls == g_phys_fail_for_tests.commit_at;
            if (commit_injected || !platform::commit(reinterpret_cast<void*>(a), static_cast<size_t>(n * mem::kPage))) {
                NXLOG_E(kTag, "MapPhysicalMemory: committing %llx failed", U(a));
                rollback();
                svc_ret(c, kernel::kOutOfMemory);
                return;
            }
            change.committed = static_cast<uint16_t>(change.committed | (((1u << n) - 1u) << i));
            mem::vm_set(a, n * mem::kPage, mem::kMemAlias, kPermRW);
            i += n - 1;
        }
        it->second = static_cast<uint16_t>(it->second | add);
    }
    NXLOG_D(kTag, "MapPhysicalMemory(addr %llx, size %llx)", U(addr), U(size));
    svc_ret(c, kernel::kOk);
}

void unmap_physical_memory(::Ctx* c) {
    const uint64_t addr = reg(c, 0), size = reg(c, 1);
    if (addr & kPageMask) {
        fail(c, "UnmapPhysicalMemory", kernel::kInvalidAddress, addr, size, 0);
        return;
    }
    if (size == 0 || (size & kPageMask)) {
        fail(c, "UnmapPhysicalMemory", kernel::kInvalidSize, addr, size, 0);
        return;
    }
    std::lock_guard lk(g_mu);
    const uint64_t end = addr + size;
    if (end < addr || !in_map_region(addr, size)) {
        fail(c, "UnmapPhysicalMemory (outside the map region)", kernel::kInvalidMemoryState, addr, size, 0);
        return;
    }
    // check first: each page of the range is mapped physical memory or free
    for (uint64_t g = addr & ~(kGranule - 1); g < end; g += kGranule) {
        auto it = g_phys.find(g);
        const uint16_t other = static_cast<uint16_t>(page_bits(g, addr, end) & ~(it == g_phys.end() ? 0 : it->second));
        for (uint64_t i = 0; i < kGranulePages; ++i)
            if ((other & (1u << i)) && mem::vm_query(g + i * mem::kPage).state != mem::kMemFree) {
                fail(c, "UnmapPhysicalMemory (range holds other memory)", kernel::kInvalidMemoryState, addr, size, 0);
                return;
            }
    }
    for (uint64_t g = addr & ~(kGranule - 1); g < end; g += kGranule) {
        auto it = g_phys.find(g);
        if (it == g_phys.end()) continue;
        const uint16_t drop = static_cast<uint16_t>(page_bits(g, addr, end) & it->second);
        if (!drop) continue;
        it->second = static_cast<uint16_t>(it->second & ~drop);
        if (it->second == 0) {
            platform::release(reinterpret_cast<void*>(g), static_cast<size_t>(kGranule));
            mem::vm_set(g, kGranule, mem::kMemFree, 0);   // the granule's other pages were free already
            g_phys.erase(it);
            continue;
        }
        for (uint64_t i = 0; i < kGranulePages; ++i)
            if (drop & (1u << i)) {
                platform::decommit(reinterpret_cast<void*>(g + i * mem::kPage), static_cast<size_t>(mem::kPage));
                mem::vm_set(g + i * mem::kPage, mem::kPage, mem::kMemFree, 0);
            }
    }
    NXLOG_D(kTag, "UnmapPhysicalMemory(addr %llx, size %llx)", U(addr), U(size));
    svc_ret(c, kernel::kOk);
}

// ---- cache maintenance (0x2A, 0x2B): nothing to do on the host -------------------------------------------------------------
void flush_entire_data_cache(::Ctx* c) {
    NXLOG_D(kTag, "FlushEntireDataCache: no-op");
    svc_ret(c, kernel::kOk);
}

void flush_data_cache(::Ctx* c) {
    NXLOG_D(kTag, "FlushDataCache(%llx, %llx): no-op", U(reg(c, 0)), U(reg(c, 1)));
    svc_ret(c, kernel::kOk);
}

}  // namespace

uint64_t svc_current_heap_size() {
    std::lock_guard lk(g_mu);
    return heap_now();
}

void svc_register_memory_group() {
    svc_register(0x01, set_heap_size);
    svc_register(0x02, set_memory_permission);
    svc_register(0x03, set_memory_attribute);
    svc_register(0x80, set_gpu_memory_attribute);
    svc_register(0x04, map_memory);
    svc_register(0x05, unmap_memory);
    svc_register(0x06, query_memory);
    svc_register(0x13, map_shared_memory);
    svc_register(0x14, unmap_shared_memory);
    svc_register(0x15, create_transfer_memory);
    svc_register(0x2A, flush_entire_data_cache);
    svc_register(0x2B, flush_data_cache);
    svc_register(0x2C, map_physical_memory);
    svc_register(0x2D, unmap_physical_memory);
    svc_register(0x50, create_shared_memory);
    svc_register(0x51, map_transfer_memory);
    svc_register(0x52, unmap_transfer_memory);
}

// Tests only: releases every alias-region window and forgets the MapMemory list and the heap size. The heap itself and
// the vm map are reset by mem::shutdown().
void svc_memory_reset_for_tests() {
    std::lock_guard lk(g_mu);
    for (auto& kv : g_windows) {
        if (kv.second.kind == WinKind::Shared) {
            if (!platform::section_unmap_view(kv.first, static_cast<size_t>(kv.second.size)))
                NXLOG_E(kTag, "svc_memory_reset_for_tests: section_unmap_view(%llx) failed", U(kv.first));
        } else {
            if (kv.second.kind == WinKind::SharedCopy && kv.second.shared) {
                kv.second.shared->host = kv.second.saved;
                kv.second.shared->copy_view = false;
            }
            alias_free(kv.first);
        }
        if (kv.second.shared) {
            kv.second.shared->view_count = 0;
            kv.second.shared->copy_view = false;
        }
    }
    g_windows.clear();
    for (auto& kv : g_phys) platform::release(reinterpret_cast<void*>(kv.first), static_cast<size_t>(kGranule));
    g_phys.clear();
    g_maps.clear();
    g_perm_locked.clear();
    g_heap_cur = 0;
    g_phys_fail_for_tests = {};
}

// Tests only: fail the nth reserve_fixed/commit call in MapPhysicalMemory (1-based; 0 disables).
void svc_memory_set_physical_fail_for_tests(int reserve_at, int commit_at) {
    std::lock_guard lk(g_mu);
    g_phys_fail_for_tests = PhysicalFailForTests{reserve_at, commit_at, 0, 0};
}

namespace kernel {

bool KSharedMemory::create_backing() {
    if (section || size == 0) return false;
    platform::Section* sec = platform::section_create(size);
    if (!sec) {
        // Platforms without file sections (or a section failure) keep the old private kernel-region buffer. Mapping then uses the
        // single-view copy fallback because no shared pages exist to map.
        const uint64_t mem = mem::alloc_kernel(size);
        if (!mem) {
            NXLOG_E(kTag, "KSharedMemory: alloc_kernel(%llx) failed", U(size));
            return false;
        }
        host = mem;
        return true;
    }
    const uint64_t view = platform::section_map_view(sec, 0, 0, size, true);
    if (!view) {
        platform::section_destroy(sec);
        NXLOG_E(kTag, "KSharedMemory: section_map_view(%llx) failed", U(size));
        return false;
    }
    if (!platform::commit(reinterpret_cast<void*>(view), static_cast<size_t>(size))) {
        platform::section_unmap_view(view, size);
        platform::section_destroy(sec);
        NXLOG_E(kTag, "KSharedMemory: commit(%llx, %llx) failed", U(view), U(size));
        return false;
    }
    section = sec;
    host = view;
    return true;
}

KSharedMemory::~KSharedMemory() {
    if (!section) return;
    if (host && !platform::section_unmap_view(host, static_cast<size_t>(size)))
        NXLOG_E(kTag, "KSharedMemory: section_unmap_view(%llx, %llx) failed", U(host), U(size));
    platform::section_destroy(section);
    section = nullptr;
    host = 0;
}

void with_shared_memory_host(const KSharedMemory& s, const std::function<void(uint64_t host)>& fn) {
    std::lock_guard lk(g_mu);   // map_shared_memory and unmap_shared_memory switch the copy-fallback host under it
    fn(s.host);
}

}  // namespace kernel
}  // namespace nxrt
