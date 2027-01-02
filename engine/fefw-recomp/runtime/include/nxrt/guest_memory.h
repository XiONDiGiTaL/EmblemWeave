// SPDX-License-Identifier: GPL-3.0-or-later
// Guest-memory access for runtime code (HLE handlers, services, loader).
//
// Native builds and native targets identity-map guest addresses, so these wrappers are plain pointer casts/memcpy.
// WebAssembly builds use the page-table / translated accessors from <nxrecomp/ctx.h> (NX_GUEST_PAGED /
// NX_GUEST_TRANSLATED) instead of casting guest addresses to host pointers. A guest address must never be
// dereferenced directly in runtime code; go through nxrt::guest::host/read/write/load/store/cstr.
#pragma once
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>

#include <nxrecomp/ctx.h>

namespace nxrt::guest {

inline void *host(uint64_t addr) { return nx_guest_host(addr); }

inline void read(uint64_t addr, void *dst, std::size_t bytes) { nx_guest_read(addr, dst, bytes); }
inline void write(uint64_t addr, const void *src, std::size_t bytes) { nx_guest_write(addr, src, bytes); }

template <typename T>
inline T load(uint64_t addr) {
    T v;
    nx_guest_read(addr, &v, sizeof(T));
    return v;
}

template <typename T>
inline void store(uint64_t addr, T v) { nx_guest_write(addr, &v, sizeof(T)); }

// memmove semantics between two guest ranges (chunk-boundary safe under NX_GUEST_PAGED).
inline void copy(uint64_t dst, uint64_t src, std::size_t bytes, uint8_t *scratch = nullptr, std::size_t scratch_bytes = 0) {
    if (bytes == 0 || dst == src) return;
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
}

// Fill a guest range with one byte (chunk-boundary safe under NX_GUEST_PAGED).
inline void fill(uint64_t dst, uint8_t value, std::size_t bytes) {
    if (bytes == 0) return;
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

// Bounded NUL-terminated string read from guest memory.
inline std::string cstr(uint64_t addr, std::size_t maxlen) {
    std::string out;
    out.reserve(maxlen < 64 ? maxlen : 64);
    char buf[256];
    std::size_t off = 0;
    while (off < maxlen) {
        const std::size_t n = (maxlen - off) < sizeof buf ? (maxlen - off) : sizeof buf;
        nx_guest_read(addr + off, buf, n);
        for (std::size_t i = 0; i < n; ++i) {
            if (buf[i] == '\0') return out;
            out.push_back(buf[i]);
        }
        off += n;
    }
    return out;
}

}  // namespace nxrt::guest
