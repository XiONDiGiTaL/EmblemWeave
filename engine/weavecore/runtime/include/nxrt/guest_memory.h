// SPDX-License-Identifier: GPL-3.0-or-later
// Guest-memory access for runtime code (HLE handlers, services, loader).
//
// Native builds and native targets identity-map guest addresses, so these wrappers are plain pointer casts/memcpy.
// WebAssembly builds use the page-table accessors from <nxrecomp/ctx.h> (NX_GUEST_PAGED) instead of casting guest
// addresses to host pointers. A guest address must never be dereferenced directly in runtime code; go through
// nxrt::guest::host/read/write/load/store/cstr. Native builds keep the identity mapping inline.
//
// Direction is explicit in the names:
//   read / read_to_host(guest_addr, host_dst, bytes)      guest -> host
//   write / write_from_host(guest_addr, host_src, bytes)  host -> guest
//   copy / copy_guest_to_guest(dst_guest, src_guest)      guest -> guest (memmove semantics)
// A host pointer is never accepted as a guest address. Window::saved holds guest addresses. KSharedMemory::host holds the
// runtime-side view of its shared-memory section (not a guest alias), even though the field name says "host" for historical reasons.
#pragma once
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>

#include <nxrecomp/ctx.h>

namespace nxrt::guest {

inline bool range_sane(uint64_t addr, std::size_t bytes) {
    if (bytes == 0) return true;
    if (bytes > UINT64_MAX - addr) return false;
#if defined(NX_GUEST_PAGED)
    if (addr < NX_GUEST_PAGE_BASE || addr >= NX_GUEST_PAGE_LIMIT || bytes > NX_GUEST_PAGE_LIMIT - addr) return false;
#endif
    return true;
}

inline void *host(uint64_t addr) { return nx_guest_host(addr); }

inline void read_to_host(uint64_t guest_addr, void *host_dst, std::size_t bytes) { nx_guest_read(guest_addr, host_dst, bytes); }
inline void write_from_host(uint64_t guest_addr, const void *host_src, std::size_t bytes) {
    nx_guest_write(guest_addr, host_src, bytes);
}
inline void read(uint64_t addr, void *dst, std::size_t bytes) { read_to_host(addr, dst, bytes); }
inline void write(uint64_t addr, const void *src, std::size_t bytes) { write_from_host(addr, src, bytes); }

template <typename T>
inline T load(uint64_t addr) {
    T v;
    nx_guest_read(addr, &v, sizeof(T));
    return v;
}

template <typename T>
inline void store(uint64_t addr, T v) { nx_guest_write(addr, &v, sizeof(T)); }

// memmove semantics between two guest ranges (chunk-boundary safe under NX_GUEST_PAGED). Returns false (and does nothing)
// when the ranges wrap the address space or leave the guest window.
inline bool copy_checked(uint64_t dst, uint64_t src, std::size_t bytes, uint8_t *scratch = nullptr,
                         std::size_t scratch_bytes = 0) {
    if (bytes == 0 || dst == src) return range_sane(dst, bytes);
    if (!range_sane(dst, bytes) || !range_sane(src, bytes)) return false;
#if defined(NX_GUEST_PAGED)
    (void)scratch; (void)scratch_bytes;
    uint8_t tmp[4096];
    if (dst <= src || dst >= src + bytes) {
        std::size_t done = 0;
        while (done < bytes) {
            const std::size_t left = bytes - done;
            const std::size_t step = left < sizeof tmp ? left : sizeof tmp;
            nx_guest_read(src + done, tmp, step);
            nx_guest_write(dst + done, tmp, step);
            done += step;
        }
    } else {
        std::size_t done = bytes;
        while (done > 0) {
            const std::size_t step = done < sizeof tmp ? done : sizeof tmp;
            done -= step;
            nx_guest_read(src + done, tmp, step);
            nx_guest_write(dst + done, tmp, step);
        }
    }
#else
    (void)scratch; (void)scratch_bytes;
    std::memmove(host(dst), host(src), bytes);
#endif
    return true;
}

inline void copy(uint64_t dst, uint64_t src, std::size_t bytes, uint8_t *scratch = nullptr, std::size_t scratch_bytes = 0) {
    if (!copy_checked(dst, src, bytes, scratch, scratch_bytes)) std::abort();
}

inline void copy_guest_to_guest(uint64_t dst_guest, uint64_t src_guest, std::size_t bytes) {
    copy(dst_guest, src_guest, bytes);
}

// Fill a guest range with one byte (chunk-boundary safe under NX_GUEST_PAGED).
inline void fill(uint64_t dst, uint8_t value, std::size_t bytes) {
    if (bytes == 0) return;
    if (!range_sane(dst, bytes)) std::abort();
#if defined(NX_GUEST_PAGED)
    uint8_t tmp[4096];
    std::memset(tmp, value, sizeof tmp);
    std::size_t done = 0;
    while (done < bytes) {
        const std::size_t left = bytes - done;
        const std::size_t step = left < sizeof tmp ? left : sizeof tmp;
        nx_guest_write(dst + done, tmp, step);
        done += step;
    }
#else
    std::memset(host(dst), value, bytes);
#endif
}

// Bounded NUL-terminated string read from guest memory. Read one byte at a time: a chunked read past the NUL can
// cross into an unmapped page (native string literals at the end of .rodata, or a guest string ending on a page
// boundary), so only bytes before the terminator are ever touched.
inline std::string cstr(uint64_t addr, std::size_t maxlen) {
    if (addr == 0 || !range_sane(addr, maxlen)) maxlen = 0;
    std::string out;
    out.reserve(maxlen < 64 ? maxlen : 64);
    for (std::size_t off = 0; off < maxlen; ++off) {
        char ch = 0;
        nx_guest_read(addr + off, &ch, 1);
        if (ch == '\0') break;
        out.push_back(ch);
    }
    return out;
}

}  // namespace nxrt::guest
