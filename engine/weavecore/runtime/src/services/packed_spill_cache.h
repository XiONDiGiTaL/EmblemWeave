// SPDX-License-Identifier: GPL-3.0-or-later
// Bounded LRU for packed .nup members decoded into temporary files. The map is charged both the entries it holds and the
// temporary-file bytes they have written, evicting the least recently used entry with no active reader. Evicted streams are
// returned to the caller so it can release them (closing their spill handle and removing the temporary file) after unlocking;
// a failed read drops its entry as well.
#pragma once

#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <mutex>
#include <utility>
#include <vector>

namespace nxrt::nup {
class Stream;
}

namespace nxrt::services::fs {

class PackedSpillCache {
public:
    using Streams = std::vector<std::shared_ptr<nup::Stream>>;
    struct Stats {
        uint64_t files = 0;
        uint64_t bytes = 0;
        uint64_t evictions = 0;
    };

    PackedSpillCache(uint64_t budget, size_t max_entries)
        : budget_(budget), max_entries_(max_entries) {}

    // Returns the cached stream pinned for one reader (pair with release), or null. Refreshes its LRU position.
    std::shared_ptr<nup::Stream> pin(uint32_t idx) {
        std::lock_guard<std::mutex> lk(mu_);
        auto it = entries_.find(idx);
        if (it == entries_.end()) return nullptr;
        it->second.used = ++tick_;
        ++it->second.pins;
        return it->second.stream;
    }

    // Adds a stream pinned for one reader with no spill bytes yet. Stored bytes and the pin are accounted by release().
    // A duplicate index is rejected instead of silently replacing a live entry. Evicts unpinned entries if the entry limit
    // is exceeded; pinned entries stay until their readers finish. Returned evicted streams must be released by the caller.
    bool insert_pinned(uint32_t idx, std::shared_ptr<nup::Stream> stream, Streams& evicted) {
        if (!stream) return false;
        std::lock_guard<std::mutex> lk(mu_);
        if (entries_.find(idx) != entries_.end()) return false;
        entries_.emplace(idx, Entry{std::move(stream), 0, ++tick_, 1});
        evict_locked(evicted);
        return true;
    }

    // Updates a pinned entry after a read: its temporary-file bytes may have grown and the pin is dropped. Entries that
    // exceed the byte budget or entry limit are evicted least recently used first, skipping entries with active readers.
    // A failed read removes the entry without recording an eviction. Returned evicted streams must be released by the caller.
    void release(uint32_t idx, nup::Stream* which, bool ok, uint64_t spill_bytes, Streams& evicted) {
        std::lock_guard<std::mutex> lk(mu_);
        auto it = entries_.find(idx);
        if (it == entries_.end() || it->second.stream.get() != which) return;
        if (it->second.pins > 0) --it->second.pins;
        if (!ok) {
            bytes_ = bytes_ >= it->second.bytes ? bytes_ - it->second.bytes : 0;
            evicted.push_back(std::move(it->second.stream));
            entries_.erase(it);
            return;
        }
        const uint64_t old = it->second.bytes;
        bytes_ = bytes_ >= old ? bytes_ - old : 0;
        it->second.bytes = spill_bytes;
        bytes_ += spill_bytes;
        evict_locked(evicted);
    }

    // Empties the map, returning every stream so the caller can destroy them outside its lock.
    void clear(Streams& evicted) {
        std::lock_guard<std::mutex> lk(mu_);
        evicted.reserve(evicted.size() + entries_.size());
        for (auto& kv : entries_) evicted.push_back(std::move(kv.second.stream));
        entries_.clear();
        bytes_ = 0;
        tick_ = 0;
        evictions_ = 0;
    }

    Stats stats() const {
        std::lock_guard<std::mutex> lk(mu_);
        return Stats{static_cast<uint64_t>(entries_.size()), bytes_, evictions_};
    }

private:
    struct Entry {
        std::shared_ptr<nup::Stream> stream;
        uint64_t bytes = 0;   // temporary-file bytes this stream holds
        uint64_t used = 0;
        uint32_t pins = 0;    // active readers; an entry with a reader is not evicted
    };

    void evict_locked(Streams& evicted) {
        while (entries_.size() > max_entries_ || bytes_ > budget_) {
            auto victim = entries_.end();
            for (auto it = entries_.begin(); it != entries_.end(); ++it) {
                if (it->second.pins > 0) continue;
                if (victim == entries_.end() || it->second.used < victim->second.used) victim = it;
            }
            if (victim == entries_.end()) return;
            bytes_ = bytes_ >= victim->second.bytes ? bytes_ - victim->second.bytes : 0;
            evicted.push_back(std::move(victim->second.stream));
            entries_.erase(victim);
            ++evictions_;
        }
    }

    uint64_t budget_;
    size_t max_entries_;
    mutable std::mutex mu_;
    std::map<uint32_t, Entry> entries_;
    uint64_t bytes_ = 0;
    uint64_t tick_ = 0;
    uint64_t evictions_ = 0;
};

}  // namespace nxrt::services::fs
