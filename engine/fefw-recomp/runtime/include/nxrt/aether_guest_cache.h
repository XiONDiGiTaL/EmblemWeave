// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER GuestCore: per-thread indirect function dispatch cache.
//
// The legacy cache was direct-mapped with 1,024 entries. AETHER keeps the same
// 1,024-entry / 16 KiB entry budget per thread but uses set associativity so
// common guest call sites that collide in one direct-mapped slot can share a set.
// Only found functions are cached; registration replacement and fn_clear bump
// the dispatch epoch and clear every thread's cache before its next lookup.
#pragma once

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
    struct Entry {
        uint64_t addr;
        GuestFn fn;
    };

    BasicGuestFnCache() { clear(); }

    void clear() {
        std::memset(sets_, 0, sizeof(sets_));
        std::memset(cursor_, 0, sizeof(cursor_));
    }

    GuestFn lookup(uint64_t addr) {
        // Address zero is rejected, and empty entries also store address zero, so
        // a matching address always has a non-null function: one compare per way.
        if (!addr) return nullptr;
        const Entry* ways = sets_[set_index(addr)];
        if constexpr (Ways == 1) {
            return ways[0].addr == addr ? ways[0].fn : nullptr;
        } else if constexpr (Ways == 2) {
            if (ways[0].addr == addr) return ways[0].fn;
            return ways[1].addr == addr ? ways[1].fn : nullptr;
        } else if constexpr (Ways == 4) {
            if (ways[0].addr == addr) return ways[0].fn;
            if (ways[1].addr == addr) return ways[1].fn;
            if (ways[2].addr == addr) return ways[2].fn;
            return ways[3].addr == addr ? ways[3].fn : nullptr;
        } else {
            for (std::size_t w = 0; w < Ways; ++w) {
                if (ways[w].addr == addr) return ways[w].fn;
            }
            return nullptr;
        }
    }

    // Returns true when the address was already present (and refreshes its function pointer).
    bool insert(uint64_t addr, GuestFn fn) {
        if (!addr || !fn) return false;
        Entry* ways = sets_[set_index(addr)];
        for (std::size_t w = 0; w < Ways; ++w) {
            if (ways[w].fn && ways[w].addr == addr) {
                ways[w].fn = fn;
                return true;
            }
        }
        for (std::size_t w = 0; w < Ways; ++w) {
            if (!ways[w].fn) {
                ways[w].addr = addr;
                ways[w].fn = fn;
                return false;
            }
        }
        const std::size_t victim = cursor_[set_index(addr)]++ & (Ways - 1);
        ways[victim].addr = addr;
        ways[victim].fn = fn;
        return false;
    }

    static constexpr std::size_t entries() { return Ways * Sets; }
    static constexpr std::size_t ways() { return Ways; }

private:
    static std::size_t set_index(uint64_t addr) {
        return static_cast<std::size_t>(((addr >> 2) ^ (addr >> 12)) & (Sets - 1));
    }

    Entry sets_[Sets][Ways]{};
    uint8_t cursor_[Sets]{};
};

// AETHER default: 4-way set associative, 256 sets, still 16 KiB per thread.
using GuestFnCache = BasicGuestFnCache<4, 256>;

}  // namespace nxrt::aether
