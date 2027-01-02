// SPDX-License-Identifier: GPL-3.0-or-later
// The tests were written on Windows and reach for a handful of Win32 names: a sleep, the process id, an aligned malloc, a
// VirtualAlloc + VirtualQuery pair to check the memory layer, and the environment. None of them is a feature the runtime lacks
// -- nxrt::platform has each one -- so on POSIX this header spells the Win32 name in terms of the platform call and a test is
// portable without a #ifdef per assertion.
//
// This is a test-side convenience, not a compatibility layer: anything that needs a Win32 mechanism the platform does not have
// (CreateProcess, thread group affinity, CreateFileW) is not here, and those test sources stay out of the Linux build
// (CMakeLists.txt lists them).
#pragma once

#ifdef _WIN32
#include <windows.h>

#include <cstring>

// Guest-addressable scratch memory (see the POSIX side below). On Windows the test's own heap already sits below the 39-bit guest
// limit, so this is the plain allocation; it exists so both platforms can name the same helper.
inline void* nxt_low_map(size_t n) {
    if (n == 0) n = 1;
    return VirtualAlloc(nullptr, n, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
}
inline void nxt_low_unmap(void* p, size_t) {
    if (p != nullptr) VirtualFree(p, 0, MEM_RELEASE);
}
#else

#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>

#include <dirent.h>
#include <sys/types.h>
#include <unistd.h>

#include <cstdio>

#include "nxrt/platform.h"

using DWORD = uint32_t;
using DWORD_PTR = uintptr_t;
using BOOL = int;
using HANDLE = void*;
using LPVOID = void*;

#ifndef TRUE
#define TRUE 1
#endif
#ifndef FALSE
#define FALSE 0
#endif

// Windows' MAX_PATH, which the tests use as a buffer size. Nothing here enforces it: host_path() and the platform file calls
// take longer paths.
#define MAX_PATH 260

#define PAGE_NOACCESS nxrt::platform::PROT_NONE
#define PAGE_READONLY nxrt::platform::PROT_READ
#define PAGE_READWRITE (nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE)
#define PAGE_EXECUTE_READ (nxrt::platform::PROT_READ | nxrt::platform::PROT_EXEC)
#define PAGE_GUARD 0x100u   // no POSIX equivalent: kept so a test that names it compiles, ignored by platform::protect

#define MEM_COMMIT 0x1000u
#define MEM_RESERVE 0x2000u
#define MEM_RELEASE 0x8000u
#define MEM_FREE 0x10000u
#define MEM_PRIVATE 0x20000u

struct MEMORY_BASIC_INFORMATION {
    void* BaseAddress = nullptr;
    void* AllocationBase = nullptr;
    DWORD AllocationProtect = 0;
    size_t RegionSize = 0;
    DWORD State = 0;
    DWORD Protect = 0;
    DWORD Type = 0;
};

inline void Sleep(DWORD ms) { nxrt::platform::sleep_ns(static_cast<int64_t>(ms) * 1000000); }
inline DWORD GetCurrentProcessId() { return nxrt::platform::process_id(); }
inline DWORD GetCurrentThreadId() { return nxrt::platform::thread_id(); }
inline DWORD GetLastError() { return static_cast<DWORD>(errno); }

// Guest-addressable scratch memory. hipc checks that a descriptor address fits the console's 39-bit guest space, and on Windows a
// test's own buffers do: the user stack and heap sit below 0x80'0000'0000. On x86-64 Linux they do not (0x7ffc... and 0x55...), so a
// POSIX test that hands a buffer to hipc places it in this arena instead: a fixed reservation at a low address, taken through the
// platform layer (which is MAP_FIXED_NOREPLACE here, so a busy address is skipped rather than clobbered).
inline void nxt_low_unmap(void* p, size_t n);

inline void* nxt_low_map(size_t n) {
    if (n == 0) n = 1;
    const size_t len = (n + 4095) & ~static_cast<size_t>(4095);
    const uint32_t rw = nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE;
    for (uintptr_t hint = 0x10000000; hint <= 0x40000000; hint += 0x10000000) {
        void* p = nxrt::platform::reserve_fixed(reinterpret_cast<void*>(hint), len);
        if (p == nullptr) continue;   // that low range is taken (or the platform cannot fix an address): try the next one
        if (nxrt::platform::protect(p, len, rw)) return p;
        nxrt::platform::release_fixed(p, len);
    }
    void* p = nxrt::platform::reserve(len);
    if (p != nullptr && nxrt::platform::protect(p, len, rw)) return p;
    return nullptr;
}

inline void nxt_low_unmap(void* p, size_t n) {
    if (p != nullptr) nxrt::platform::release(p, (n + 4095) & ~static_cast<size_t>(4095));
}

// MSVC's aligned allocation, kept low for the same reason: the message buffer a test sends is a guest address. A small header in
// front of the returned block records the mapping so the free can undo it.
inline void* _aligned_malloc(size_t size, size_t align) {
    if (align < 16) align = 16;
    const size_t total = size + align + 64;
    void* base = nxt_low_map(total);
    if (base == nullptr) {
        void* p = nullptr;
        if (posix_memalign(&p, align, size) != 0) return nullptr;
        return p;
    }
    const uintptr_t raw = reinterpret_cast<uintptr_t>(base) + 64;
    const uintptr_t aligned = (raw + align - 1) & ~static_cast<uintptr_t>(align - 1);
    reinterpret_cast<void**>(aligned)[-2] = base;
    reinterpret_cast<size_t*>(aligned)[-1] = total;
    return reinterpret_cast<void*>(aligned);
}
inline void _aligned_free(void* p) {
    if (p == nullptr) return;
    void* base = reinterpret_cast<void**>(p)[-2];
    const size_t total = reinterpret_cast<size_t*>(p)[-1];
    if (base == nullptr) {
        std::free(p);
        return;
    }
    nxt_low_unmap(base, total);
}

// The directory for scratch files, with a trailing separator and no length limit: $TMPDIR, else /tmp.
inline DWORD GetTempPathA(DWORD cap, char* buf) {
    const char* t = std::getenv("TMPDIR");
    std::string p = (t && *t) ? t : "/tmp";
    if (p.empty() || p.back() != '/') p += '/';
    if (!buf || cap <= p.size()) return static_cast<DWORD>(p.size() + 1);
    std::memcpy(buf, p.c_str(), p.size() + 1);
    return static_cast<DWORD>(p.size());
}

// The largest DWORD: tests use it as the "no sample yet" value of a counter.
#define MAXDWORD 0xFFFFFFFFu

// A leak oracle: what Windows counts as handles is the open descriptors of this process on Linux.
inline HANDLE GetCurrentProcess() { return reinterpret_cast<HANDLE>(static_cast<intptr_t>(-1)); }
inline BOOL GetProcessHandleCount(HANDLE, DWORD* out) {
    if (!out) return 0;
    unsigned long n = 0;
    if (DIR* d = opendir("/proc/self/fd")) {
        while (const dirent* e = readdir(d)) { (void)e; ++n; }
        closedir(d);
    }
    *out = static_cast<DWORD>(n);
    return 1;
}

// The path of this executable, as GetModuleFileNameA reports it on Windows.
inline DWORD GetModuleFileNameA(void*, char* buf, DWORD cap) {
    char path[4096] = {};
    const ssize_t n = readlink("/proc/self/exe", path, sizeof path - 1);
    if (n <= 0 || !buf || cap <= static_cast<DWORD>(n)) return 0;
    std::memcpy(buf, path, static_cast<size_t>(n) + 1);
    return static_cast<DWORD>(n);
}
// DeleteFileA answers TRUE when the file is gone, which is what unlink() gives.
inline BOOL DeleteFileA(const char* path) { return std::remove(path) == 0 ? 1 : 0; }

inline int _putenv_s(const char* name, const char* value) {
    if (!value || !*value) return unsetenv(name);
    return setenv(name, value, 1);
}
inline BOOL SetEnvironmentVariableA(const char* name, const char* value) { return _putenv_s(name, value) == 0 ? 1 : 0; }
inline DWORD GetEnvironmentVariable(const char* name, char* buf, DWORD cap) {
    const char* v = std::getenv(name);
    if (!v) return 0;
    const size_t n = std::strlen(v);
    if (!buf || cap <= n) return static_cast<DWORD>(n + 1);
    std::memcpy(buf, v, n + 1);
    return static_cast<DWORD>(n);
}
inline BOOL SetEnvironmentVariable(const char* name, const char* value) { return SetEnvironmentVariableA(name, value); }

// The memory layer's Win32 surface. `protect` is ignored by the reserve path on purpose: on Windows MEM_COMMIT's second
// argument is the initial protection, and platform::protect applies it right after the commit, which is the same state.
inline void* VirtualAlloc(void* addr, size_t size, DWORD type, DWORD protect) {
    void* p = nullptr;
    if (type & MEM_RESERVE) {
        p = addr ? nxrt::platform::reserve_fixed(addr, size) : nxrt::platform::reserve(size);
        if (!p) return nullptr;
    }
    if (type & MEM_COMMIT) {
        void* c = p ? p : addr;
        if (!nxrt::platform::commit(c, size)) {
            if (p) nxrt::platform::release(p, size);
            return nullptr;
        }
        if (protect) nxrt::platform::protect(c, size, protect);
        return c;
    }
    return p;
}
inline BOOL VirtualFree(void* addr, size_t size, DWORD type) {
    if (type & MEM_RELEASE) {
        nxrt::platform::release(addr, size);
        return 1;
    }
    return nxrt::platform::decommit(addr, size) ? 1 : 0;
}
inline BOOL VirtualProtect(void* addr, size_t size, DWORD protect, DWORD* old) {
    if (old) {
        nxrt::platform::PageProtect p{};
        nxrt::platform::PageState s{};
        uint64_t base = 0, region = 0;
        *old = nxrt::platform::page_query(reinterpret_cast<uint64_t>(addr), &s, &p, &base, &region) ? static_cast<DWORD>(p) : 0;
    }
    return nxrt::platform::protect(addr, size, protect) ? 1 : 0;
}
inline size_t VirtualQuery(const void* addr, MEMORY_BASIC_INFORMATION* out, size_t len) {
    if (!out || len < sizeof *out) return 0;
    nxrt::platform::PageState state{};
    nxrt::platform::PageProtect protect{};
    uint64_t base = 0, region = 0;
    if (!nxrt::platform::page_query(reinterpret_cast<uint64_t>(addr), &state, &protect, &base, &region)) return 0;
    *out = MEMORY_BASIC_INFORMATION{};
    out->BaseAddress = reinterpret_cast<void*>(base);
    out->RegionSize = static_cast<size_t>(region);
    out->State = state == nxrt::platform::PageState::Commit ? MEM_COMMIT
                : state == nxrt::platform::PageState::Reserve ? MEM_RESERVE
                                                             : MEM_FREE;
    // PageProtect is spelled in Windows' PAGE_* values (platform.h keeps them for the Windows build), while this port's PAGE_*
    // macros above are platform PROT_* flags. Report the flags the mapping actually has, so a test can compare the two: a page
    // the loader mapped read-only comes back as PROT_READ, not as PAGE_READONLY's 0x02.
    const uint32_t pp = static_cast<uint32_t>(protect);
    uint32_t flags = 0;
    if (pp & static_cast<uint32_t>(nxrt::platform::PageProtect::ReadOnly)) flags |= nxrt::platform::PROT_READ;
    if (pp & static_cast<uint32_t>(nxrt::platform::PageProtect::ReadWrite))
        flags |= nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE;
    if (pp & static_cast<uint32_t>(nxrt::platform::PageProtect::Execute)) flags |= nxrt::platform::PROT_EXEC;
    if (pp & static_cast<uint32_t>(nxrt::platform::PageProtect::ExecuteRead))
        flags |= nxrt::platform::PROT_READ | nxrt::platform::PROT_EXEC;
    if (pp & static_cast<uint32_t>(nxrt::platform::PageProtect::ExecuteReadWrite))
        flags |= nxrt::platform::PROT_READ | nxrt::platform::PROT_WRITE | nxrt::platform::PROT_EXEC;
    out->Protect = static_cast<DWORD>(flags);
    out->Type = MEM_PRIVATE;
    return sizeof *out;
}

#endif  // _WIN32

// One low block (both platforms). It owns the mapping and, when `orig` is set, copies the service's writes back before unmapping:
// the caller's own buffer (a std::vector, an array on the stack) stays the one the test reads. Shared between copies of the owning
// request, so the copy-back runs once, when the request's last copy dies at the end of the statement that sent it.
struct NxtLowBlock {
    void* mem = nullptr;
    size_t len = 0;
    void* orig = nullptr;
    size_t n = 0;
    bool back = false;
    ~NxtLowBlock() {
        if (back && mem != nullptr && orig != nullptr) std::memcpy(orig, mem, n);
        if (mem != nullptr) nxt_low_unmap(mem, len);
    }
};
