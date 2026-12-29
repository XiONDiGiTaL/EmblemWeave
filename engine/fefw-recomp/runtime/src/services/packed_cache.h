// SPDX-License-Identifier: GPL-3.0-or-later
// Bounded LRU for packed .nup members decoded in memory. An entry is charged the memory it currently holds (its decoded blocks),
// grown as reads decode more of it, and evicted as one entry, least recently used first. An entry with an active reader is
// pinned until that read finishes, so eviction never makes a read in progress decode its data again. A member larger than the
// per-file cap is not retained here (the caller keeps its Stream, which decodes into a temporary file instead).
#pragma once

#include <algorithm>
#include <cstdint>
#include <map>
#include <memory>
#include <mutex>
#include <semaphore>

namespace nxrt::nup {
class Stream;
}

namespace nxrt::services::fs {

class PackedCache {
public:
    struct Stats {
        uint64_t entries = 0;
        uint64_t bytes = 0;
        uint64_t peak = 0;
        uint64_t evictions = 0;
        uint64_t skipped = 0;
        uint64_t large_decode_waits = 0;
    };

    // Max concurrent decodes of entries that exceed the per-entry cap (too large to cache).
    // Limits memory pressure during scene transitions with multiple large voice banks.
    static constexpr int kMaxConcurrentLargeDecodes = 2;

    PackedCache(uint64_t budget, uint64_t entry_cap)
        : budget_(budget), entry_cap_(entry_cap), large_decode_sem_(kMaxConcurrentLargeDecodes) {}

    // Returns the cached stream pinned for one reader (pair with release), or null.
    std::shared_ptr<nup::Stream> pin(uint32_t idx) {
        std::lock_guard<std::mutex> lk(mu_);
        auto it = entries_.find(idx);
        if (it == entries_.end()) return nullptr;
        it->second.used = ++tick_;
        ++it->second.pins;
        return it->second.stream;
    }

    // Inserts a stream pinned for one reader with the bytes it holds now (usually 0 before its first read).
    bool insert_pinned(uint32_t idx, std::shared_ptr<nup::Stream> stream, uint64_t bytes) {
        if (!stream) return false;
        std::lock_guard<std::mutex> lk(mu_);
        erase_existing(idx);
        if (bytes > entry_cap_ || bytes > budget_) return false;
        entries_.emplace(idx, Entry{std::move(stream), bytes, ++tick_, 1});
        bytes_ += bytes;
        peak_ = std::max(peak_, bytes_);
        return true;
    }

    // Updates a pinned entry after a read: its real held bytes may have grown, and the pin is dropped. Entries that do not
    // fit the budget are evicted least recently used first, skipping entries that still have an active reader.
    void release(uint32_t idx, nup::Stream* which, uint64_t bytes) {
        std::lock_guard<std::mutex> lk(mu_);
        auto it = entries_.find(idx);
        if (it == entries_.end() || it->second.stream.get() != which) return;
        if (it->second.pins > 0) --it->second.pins;
        if (bytes > entry_cap_ || bytes > budget_) {
            drop(it);
            return;
        }
        const uint64_t old = it->second.size;
        bytes_ = bytes_ >= old ? bytes_ - old : 0;
        it->second.size = bytes;
        bytes_ += bytes;
        peak_ = std::max(peak_, bytes_);
        while (bytes_ > budget_ && drop_lru(true)) {
        }
    }

    // Drops one entry after a failed read (no eviction recorded; the data was not usable).
    void remove(uint32_t idx, nup::Stream* which) {
        std::lock_guard<std::mutex> lk(mu_);
        auto it = entries_.find(idx);
        if (it == entries_.end() || it->second.stream.get() != which) return;
        bytes_ = bytes_ >= it->second.size ? bytes_ - it->second.size : 0;
        entries_.erase(it);
    }

    // Counts an entry over the per-file cap that the caller serves from a temporary file instead of this cache.
    void note_skipped() {
        std::lock_guard<std::mutex> lk(mu_);
        ++skipped_;
    }

    void clear() {
        std::lock_guard<std::mutex> lk(mu_);
        entries_.clear();
        bytes_ = 0;
        peak_ = 0;
        tick_ = 0;
        evictions_ = 0;
        skipped_ = 0;
    }

    Stats stats() const {
        std::lock_guard<std::mutex> lk(mu_);
        return Stats{entries_.size(), bytes_, peak_, evictions_, skipped_, large_decode_waits_};
    }

    // Acquires a permit for decoding a large entry (size > entry_cap_).
    // Blocks if the maximum concurrent large decodes limit is reached.
    // Returns true when the permit is acquired.
    bool acquire_large_decode() {
        large_decode_sem_.acquire();
        std::lock_guard<std::mutex> lk(mu_);
        ++large_decode_waits_;
        return true;
    }

    // Releases a permit after a large entry decode is complete.
    void release_large_decode() {
        large_decode_sem_.release();
    }

private:
    struct Entry {
        std::shared_ptr<nup::Stream> stream;
        uint64_t size = 0;
        uint64_t used = 0;
        uint32_t pins = 0;
    };

    void erase_existing(uint32_t idx) {
        auto old = entries_.find(idx);
        if (old == entries_.end()) return;
        bytes_ = bytes_ >= old->second.size ? bytes_ - old->second.size : 0;
        entries_.erase(old);
    }

    void drop(std::map<uint32_t, Entry>::iterator it) {
        bytes_ = bytes_ >= it->second.size ? bytes_ - it->second.size : 0;
        entries_.erase(it);
        ++evictions_;
    }

    bool drop_lru(bool only_unpinned) {
        auto victim = entries_.end();
        for (auto it = entries_.begin(); it != entries_.end(); ++it) {
            if (only_unpinned && it->second.pins > 0) continue;
            if (victim == entries_.end() || it->second.used < victim->second.used) victim = it;
        }
        if (victim == entries_.end()) return false;
        drop(victim);
        return true;
    }

    uint64_t budget_;
    uint64_t entry_cap_;
    mutable std::mutex mu_;
    std::map<uint32_t, Entry> entries_;
    uint64_t bytes_ = 0;
    uint64_t peak_ = 0;
    uint64_t tick_ = 0;
    uint64_t evictions_ = 0;
    uint64_t skipped_ = 0;
    uint64_t large_decode_waits_ = 0;
    std::counting_semaphore<kMaxConcurrentLargeDecodes> large_decode_sem_;
};

}  // namespace nxrt::services::fs
