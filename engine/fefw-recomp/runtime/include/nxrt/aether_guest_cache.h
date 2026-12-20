// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER GuestCore: per-thread indirect function dispatch cache.
//
// The legacy cache was direct-mapped with 1,024 entries. AETHER keeps the same
// 1,024-entry / 16 KiB entry budget per thread but uses set associativity so
// common guest call sites that collide in one direct-mapped slot can share a set.
// Only found functions are cached; registration replacement and fn_clear bump
// the dispatch epoch and clear every thread's cache before its next lookup.
#pragma once

#include <bit>
#include <cstddef>
#include <cstdint>
#include <cstring>

#include "nxrt/abi.h"

namespace nxrt::aether {

template <std::size_t Ways, std::size_t Sets>
class BasicGuestFnCache {
    static_assert(Ways > 0 && (Ways & (Ways - 1)) == 0, "Ways must be a power of two");
    static_assert(Sets > 0 && (Sets & (Sets - 1)) == 0, "Sets must be a power of two");

public:
    BasicGuestFnCache() { clear(); }

    void clear() {
        std::memset(sets_, 0, sizeof(sets_));
        std::memset(cursor_, 0, sizeof(cursor_));
    }

    // Tags and functions are separate arrays in each set. The 4-way lookup
    // computes the matching way index from four tag compares and loads one
    // function pointer from the set. In the measured Linux Release build this
    // compiles to conditional moves without per-way scan branches; other
    // compilers may choose a different branch layout. Address zero is never
    // inserted, and empty entries have tag zero and a null function, so a
    // lookup of address zero or an absent address misses without a separate
    // address test.
    GuestFn lookup(uint64_t addr) {
        const Set& set = sets_[set_index(addr)];
        if constexpr (Ways == 1) {
            return set.tags[0] == addr ? set.fns[0] : nullptr;
        } else if constexpr (Ways == 2) {
            const uint32_t mask = static_cast<uint32_t>(set.tags[0] == addr) |
                                  (static_cast<uint32_t>(set.tags[1] == addr) << 1);
            return mask ? set.fns[std::countr_zero(mask)] : nullptr;
        } else if constexpr (Ways == 4) {
            unsigned index = 0;
            if (set.tags[1] == addr) index = 1;
            if (set.tags[2] == addr) index = 2;
            if (set.tags[3] == addr) index = 3;
            if (!(index | static_cast<unsigned>(set.tags[0] == addr))) return nullptr;
            return set.fns[index];
        } else {
            for (std::size_t w = 0; w < Ways; ++w) {
                if (set.tags[w] == addr) return set.fns[w];
            }
            return nullptr;
        }
    }

    // Returns true when the address was already present (and refreshes its function pointer).
    // Only nonzero addresses and non-null functions are stored, which keeps the
    // empty-tag and null-function invariant used by lookup() and replacement.
    bool insert(uint64_t addr, GuestFn fn) {
        if (!addr || !fn) return false;
        const std::size_t index = set_index(addr);
        Set& set = sets_[index];
        for (std::size_t w = 0; w < Ways; ++w) {
            if (set.tags[w] == addr) {
                set.fns[w] = fn;
                return true;
            }
        }
        for (std::size_t w = 0; w < Ways; ++w) {
            if (!set.fns[w]) {
                set.tags[w] = addr;
                set.fns[w] = fn;
                return false;
            }
        }
        const std::size_t victim = cursor_[index]++ & (Ways - 1);
        set.tags[victim] = addr;
        set.fns[victim] = fn;
        return false;
    }

    static constexpr std::size_t entries() { return Ways * Sets; }
    static constexpr std::size_t ways() { return Ways; }

private:
    struct Set {
        uint64_t tags[Ways];
        GuestFn fns[Ways];
    };

    static std::size_t set_index(uint64_t addr) {
        return static_cast<std::size_t>(((addr >> 2) ^ (addr >> 12)) & (Sets - 1));
    }

    alignas(64) Set sets_[Sets]{};
    uint8_t cursor_[Sets]{};
};

// AETHER default: 4-way set associative, 256 sets, still 16 KiB per thread.
using GuestFnCache = BasicGuestFnCache<4, 256>;

}  // namespace nxrt::aether
