// SPDX-License-Identifier: GPL-3.0-or-later
// Guest pointer <-> host pointer helper for the NVN front end on the paged wasm backend (NX_GUEST_PAGED).
// Native builds identity-map guest memory, so every pointer is passed straight through. On wasm the guest window
// [NX_GUEST_PAGE_BASE, NX_GUEST_PAGE_LIMIT) is translated through the 64 KiB chunk page table; pointers outside that
// window (host heap objects, native-window stand-ins, null) are already host pointers and stay unchanged.
#pragma once
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>

#if defined(NX_GUEST_PAGED)
#include <nxrecomp/ctx.h>
extern "C" void nx_guest_host_read(const void* p, void* dst, size_t n);
extern "C" void nx_guest_host_write(void* p, const void* src, size_t n);
#endif

namespace nxrt::nvn {

#if defined(NX_GUEST_PAGED)
// Guest addresses live in the high regions (alias 0x6000000000+, modules 0x71.., heap 0x78.., stack/kernel 0x7c..); host heap
// pointers can be anywhere below the wasm memory limit (up to 8 GiB with memory64 growth), well below kGuestPtrMin.
constexpr uintptr_t kGuestPtrMin = 0x6000000000ull;
inline bool nvn_is_guest_ptr(uintptr_t v) { return v >= kGuestPtrMin && v < NX_GUEST_PAGE_LIMIT; }
inline void* nvn_host_ptr(const void* p) {
    const uintptr_t v = reinterpret_cast<uintptr_t>(p);
    if (nvn_is_guest_ptr(v)) return nx_guest_host(v);
    return const_cast<void*>(p);
}
inline uint8_t* nvn_host_ptr(uint64_t a) {
    return static_cast<uint8_t*>(nvn_host_ptr(reinterpret_cast<const void*>(static_cast<uintptr_t>(a))));
}
// Chunk-boundary-safe access through a translated pointer (nvn_host_ptr): a raw host pointer only stays contiguous to the end of
// its 64 KiB guest chunk, so a small NVN struct that straddles a chunk edge must be read/written through the page table.
inline void host_read(const void* p, void* dst, size_t n) {
    if (n) nx_guest_host_read(p, dst, n);
}
inline void host_write(void* p, const void* src, size_t n) {
    if (n) nx_guest_host_write(p, src, n);
}
#else
inline void* nvn_host_ptr(const void* p) { return const_cast<void*>(p); }
inline uint8_t* nvn_host_ptr(uint64_t a) { return reinterpret_cast<uint8_t*>(static_cast<uintptr_t>(a)); }
inline void host_read(const void* p, void* dst, size_t n) { if (n) std::memcpy(dst, p, n); }
inline void host_write(void* p, const void* src, size_t n) { if (n) std::memcpy(p, src, n); }
#endif

template <class T>
inline T host_load(const void* p) {
    T v;
    host_read(p, &v, sizeof v);
    return v;
}
template <class T>
inline void host_store(void* p, const T& v) {
    host_write(p, &v, sizeof v);
}
inline void host_memset(void* p, int c, size_t n) {
    uint8_t tmp[256];
    std::memset(tmp, c, sizeof tmp);
    for (size_t done = 0; done < n;) {
        const size_t step = (n - done) < sizeof tmp ? (n - done) : sizeof tmp;
        host_write(static_cast<uint8_t*>(p) + done, tmp, step);
        done += step;
    }
}
// Copy between host buffers and/or translated guest pointers, staged through a stack buffer so a source or destination that
// straddles a chunk boundary is split safely.
inline void host_memcpy(void* dst, const void* src, size_t n) {
    uint8_t tmp[256];
    for (size_t done = 0; done < n;) {
        const size_t step = (n - done) < sizeof tmp ? (n - done) : sizeof tmp;
        host_read(static_cast<const uint8_t*>(src) + done, tmp, step);
        host_write(static_cast<uint8_t*>(dst) + done, tmp, step);
        done += step;
    }
}
// NUL-terminated string behind a translated pointer (debug labels, paths).
inline std::string host_cstr(const char* p, size_t max = 4096) {
    std::string s;
    if (!p) return s;
    for (size_t i = 0; i < max; ++i) {
        char ch = 0;
        host_read(p + i, &ch, 1);
        if (!ch) break;
        s.push_back(ch);
    }
    return s;
}

}  // namespace nxrt::nvn
