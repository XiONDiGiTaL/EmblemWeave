// SPDX-License-Identifier: GPL-3.0-or-later
// Site hooks (hooks.h): nx_site_inline / nx_site_midhook / nx_hook_entry, the runtime half of the lifter's site lists.
// Design: an immutable snapshot (address -> hooks of each kind) published through an atomic pointer. Registration copies the snapshot,
// edits the copy and publishes it; retired snapshots stay allocated until hooks_clear() because a guest thread may still be reading one.
// The call path takes no lock. The site-list scheme the lifted callouts come from is ssbu-recomp's tools/lifter/relift_sites.py (via
// recomp nxrecomp/program.py load_sites); nothing of ssbu's code is used here.
#include "nxrt/hooks.h"

#include <atomic>
#include <cstdio>
#include <cstring>
#include <exception>
#include <memory>
#include <string>
#include <mutex>
#include <unordered_map>
#include <vector>

#include "nxrt/log.h"

namespace nxrt {
namespace {

// Per-thread cache-line-aligned counter shards so hot inline sites running in parallel across
// worker threads (e.g. the game's cloth hooks) do not bounce a single atomic cache line across cores.
constexpr size_t kCallShards = 32;  // power of two

struct alignas(64) CallShard {
    std::atomic<uint64_t> count{0};
};

struct alignas(64) SiteShard {
    std::atomic<uint64_t> calls[3] = {};
};

SiteShard g_site_shards[kCallShards];
std::atomic<uint32_t> g_next_shard{0};

inline size_t thread_shard() {
    thread_local const size_t s = g_next_shard.fetch_add(1, std::memory_order_relaxed) & (kCallShards - 1);
    return s;
}

struct Hook {
    uint32_t id = 0;
    HookKind kind = HookKind::Inline;
    uint64_t addr = 0;
    InlineHookFn inl = nullptr;
    SiteHookFn site = nullptr;
    void* user = nullptr;
    // Diagnostic attribution only (hooks.h): never read by the call path or the snapshot tables.
    char owner[kHookOwnerMax] = {};
    std::atomic<int> failures{0};   // caught C++ exceptions; the hook is removed at 3
    CallShard shards[kCallShards];

    void inc(size_t shard) { shards[shard].count.fetch_add(1, std::memory_order_relaxed); }
    uint64_t total_calls() const {
        uint64_t sum = 0;
        for (const CallShard& s : shards) sum += s.count.load(std::memory_order_relaxed);
        return sum;
    }
};

struct FlatSlot {
    uint64_t addr = 0;
    Hook* first = nullptr;     // nullptr = empty slot; common 1-hook case avoids any extra indirection
    uint32_t more_off = 0;     // start index in Snapshot::overflow when more_count > 0
    uint32_t more_count = 0;
};

struct FlatTable {
    std::vector<FlatSlot> slots;   // empty, or power-of-two capacity with load factor <= 0.5
    size_t mask = 0;

    static size_t hash(uint64_t addr) {
        // Guest AArch64 instructions are 4-byte aligned: drop low zero bits before mixing.
        uint64_t x = addr >> 2;
        x ^= x >> 33;
        x *= 0xff51afd7ed558ccdULL;
        x ^= x >> 33;
        return static_cast<size_t>(x);
    }

    const FlatSlot* find(uint64_t addr) const {
        if (slots.empty()) return nullptr;
        size_t i = hash(addr) & mask;
        for (;;) {
            const FlatSlot& e = slots[i];
            if (!e.first) return nullptr;
            if (e.addr == addr) return &e;
            i = (i + 1) & mask;
        }
    }
};

struct Snapshot {
    FlatTable table[3];                       // indexed by HookKind (Inline, Mid, Entry)
    std::vector<Hook*> overflow;              // hooks[1..] for addresses with >1 hook of a kind
    std::vector<std::shared_ptr<Hook>> keep;  // keeps Hook objects alive while retired snapshots may be read
};

std::mutex g_write;
std::atomic<const Snapshot*> g_snap{nullptr};
std::atomic<HookFailureFn> g_failure{nullptr};
std::vector<std::unique_ptr<const Snapshot>> g_retired;          // owns every published snapshot (the current one is the last)
std::vector<std::shared_ptr<Hook>> g_all;                        // by registration order, for hook_calls / counting
uint32_t g_next_id = 1;

// Builds a fresh immutable snapshot from g_all (caller holds g_write).
std::unique_ptr<Snapshot> build_snapshot() {
    auto snap = std::make_unique<Snapshot>();
    snap->keep = g_all;
    for (int k = 0; k < 3; ++k) {
        std::unordered_map<uint64_t, std::vector<Hook*>> grouped;
        for (const auto& h : g_all)
            if (static_cast<int>(h->kind) == k) grouped[h->addr].push_back(h.get());
        if (grouped.empty()) continue;
        size_t cap = 16;
        while (cap < grouped.size() * 2) cap <<= 1;
        FlatTable& t = snap->table[k];
        t.slots.resize(cap);
        t.mask = cap - 1;
        for (const auto& kv : grouped) {
            size_t i = FlatTable::hash(kv.first) & t.mask;
            while (t.slots[i].first) i = (i + 1) & t.mask;
            FlatSlot& sl = t.slots[i];
            sl.addr = kv.first;
            sl.first = kv.second[0];
            if (kv.second.size() > 1) {
                sl.more_off = static_cast<uint32_t>(snap->overflow.size());
                sl.more_count = static_cast<uint32_t>(kv.second.size() - 1);
                snap->overflow.insert(snap->overflow.end(), kv.second.begin() + 1, kv.second.end());
            }
        }
    }
    return snap;
}

void publish(std::unique_ptr<Snapshot> s) {
    const Snapshot* raw = s.get();
    g_retired.push_back(std::move(s));
    g_snap.store(raw, std::memory_order_release);
}

uint32_t add(HookKind kind, uint64_t addr, InlineHookFn inl, SiteHookFn site, void* user) {
    if (!(kind == HookKind::Inline ? inl != nullptr : site != nullptr)) return 0;
    std::lock_guard<std::mutex> lk(g_write);
    auto h = std::make_shared<Hook>();
    h->id = g_next_id++;
    h->kind = kind;
    h->addr = addr;
    h->inl = inl;
    h->site = site;
    h->user = user;
    g_all.push_back(h);
    publish(build_snapshot());
    return h->id;
}

const char* kind_name(HookKind kind) {
    switch (kind) {
        case HookKind::Inline: return "inline";
        case HookKind::Mid: return "mid";
        case HookKind::Entry: return "entry";
    }
    return "?";
}

// The label a report shows for an unlabelled hook. A chain of "?" is honest: it says nobody claimed the hook.
const char* owner_or_unknown(const Hook& h) { return h.owner[0] ? h.owner : "?"; }

size_t count_at_locked(uint64_t addr, HookKind kind) {
    size_t n = 0;
    for (const auto& h : g_all)
        if (h->addr == addr && h->kind == kind) n++;
    return n;
}

// "modA -> modB" for one site, bounded. Returns the written length (0 when the site has one hook or the buffer is too small).
size_t chain_text_locked(uint64_t addr, HookKind kind, char* out, size_t cap) {
    if (!out || cap == 0) return 0;
    size_t used = 0;
    out[0] = 0;
    size_t seen = 0;
    for (const auto& h : g_all) {
        if (h->addr != addr || h->kind != kind) continue;
        const int w = std::snprintf(out + used, cap - used, "%s%s", seen ? " -> " : "", owner_or_unknown(*h));
        if (w < 0 || static_cast<size_t>(w) >= cap - used) {
            out[0] = 0;
            return 0;
        }
        used += static_cast<size_t>(w);
        seen++;
    }
    return seen > 1 ? used : 0;
}

}  // namespace

void report_hook_failure(Hook* h, const std::string& detail) {
    const int failures = h->failures.fetch_add(1, std::memory_order_relaxed) + 1;
    const bool removed = failures >= 3 && hook_remove(h->id);
    const HookFailureFn fn = g_failure.load(std::memory_order_acquire);
    if (fn) {
        fn(h->owner, kind_name(h->kind), h->addr, detail.c_str(), failures, removed);
        return;
    }
    NXLOG_W("hooks", "%s %s hook at 0x%016llx threw: %s (caught, failure %d; %s)", owner_or_unknown(*h), kind_name(h->kind),
            static_cast<unsigned long long>(h->addr), detail.c_str(), failures, removed ? "hook removed" : "the game continues");
}

// Runs one hook callback with C++ exception isolation. Repeated failures remove the hook through the normal registry path.
bool invoke_inline_hook(Hook* h, Ctx* c, uint64_t addr) {
    if (h->failures.load(std::memory_order_relaxed) >= 3) return false;
    try {
        h->inl(c, addr, h->user);
        return true;
    } catch (const std::exception& e) {
        const char* w = e.what();
        report_hook_failure(h, w && *w ? std::string(w) : std::string("std::exception"));
    } catch (...) {
        report_hook_failure(h, "unknown C++ exception");
    }
    return false;
}

int invoke_site_hook(Hook* h, Ctx* c, uint64_t addr) {
    if (h->failures.load(std::memory_order_relaxed) >= 3) return 0;
    try {
        return h->site(c, addr, h->user);
    } catch (const std::exception& e) {
        const char* w = e.what();
        report_hook_failure(h, w && *w ? std::string(w) : std::string("std::exception"));
    } catch (...) {
        report_hook_failure(h, "unknown C++ exception");
    }
    return 0;
}

void hook_set_failure_handler(HookFailureFn fn) { g_failure.store(fn, std::memory_order_release); }

uint32_t hook_add_inline(uint64_t addr, InlineHookFn fn, void* user) { return add(HookKind::Inline, addr, fn, nullptr, user); }
uint32_t hook_add_mid(uint64_t addr, SiteHookFn fn, void* user) { return add(HookKind::Mid, addr, nullptr, fn, user); }
uint32_t hook_add_entry(uint64_t addr, SiteHookFn fn, void* user) { return add(HookKind::Entry, addr, nullptr, fn, user); }

bool hook_remove(uint32_t id) {
    std::lock_guard<std::mutex> lk(g_write);
    bool found = false;
    for (size_t i = 0; i < g_all.size(); i++) {
        if (g_all[i]->id == id) {
            g_all.erase(g_all.begin() + static_cast<ptrdiff_t>(i));
            found = true;
            break;
        }
    }
    if (!found) return false;
    publish(build_snapshot());
    return true;
}

bool hook_set_owner(uint32_t id, const char* owner) {
    std::lock_guard<std::mutex> lk(g_write);
    Hook* found = nullptr;
    for (auto& h : g_all)
        if (h->id == id) {
            found = h.get();
            break;
        }
    if (!found) return false;
    if (!owner || !*owner) {
        found->owner[0] = 0;
        return true;
    }
    std::snprintf(found->owner, sizeof found->owner, "%s", owner);
    // Attributable after the fact: once a site carries two hooks, the log states the whole chain and its order.
    if (count_at_locked(found->addr, found->kind) > 1) {
        char chain[8 * kHookOwnerMax];
        if (chain_text_locked(found->addr, found->kind, chain, sizeof chain) > 0)
            NXLOG_I("hooks", "site 0x%016llx %s: %zu hooks in chain order: %s", static_cast<unsigned long long>(found->addr),
                    kind_name(found->kind), count_at_locked(found->addr, found->kind), chain);
    }
    return true;
}

size_t hook_owner(uint32_t id, char* out, size_t cap) {
    if (!out || cap == 0) return 0;
    std::lock_guard<std::mutex> lk(g_write);
    for (const auto& h : g_all)
        if (h->id == id) {
            const size_t n = std::strlen(h->owner);
            const size_t copy = n < cap - 1 ? n : cap - 1;
            std::memcpy(out, h->owner, copy);
            out[copy] = 0;
            return copy;
        }
    out[0] = 0;
    return 0;
}

size_t hook_conflicts(HookChainInfo* out, size_t cap) {
    std::lock_guard<std::mutex> lk(g_write);
    size_t found = 0;
    for (size_t i = 0; i < g_all.size(); ++i) {
        const Hook& h = *g_all[i];
        // The first hook of a site reports the whole site once.
        bool first = true;
        for (size_t j = 0; j < i; ++j)
            if (g_all[j]->addr == h.addr && g_all[j]->kind == h.kind) {
                first = false;
                break;
            }
        if (!first) continue;
        const size_t n = count_at_locked(h.addr, h.kind);
        if (n < 2) continue;
        if (out && found < cap) out[found] = HookChainInfo{h.addr, h.kind, static_cast<uint32_t>(n)};
        found++;
    }
    return found;
}

size_t hook_conflict_report(char* out, size_t cap) {
    if (!out || cap == 0) return 0;
    out[0] = 0;
    std::lock_guard<std::mutex> lk(g_write);
    size_t used = 0;
    for (size_t i = 0; i < g_all.size(); ++i) {
        const Hook& h = *g_all[i];
        bool first = true;
        for (size_t j = 0; j < i; ++j)
            if (g_all[j]->addr == h.addr && g_all[j]->kind == h.kind) {
                first = false;
                break;
            }
        if (!first) continue;
        const size_t n = count_at_locked(h.addr, h.kind);
        if (n < 2) continue;
        char chain[8 * kHookOwnerMax];
        if (chain_text_locked(h.addr, h.kind, chain, sizeof chain) == 0) continue;
        const int w = std::snprintf(out + used, cap - used, "site 0x%016llx %s, %zu hooks: %s\n",
                                    static_cast<unsigned long long>(h.addr), kind_name(h.kind), n, chain);
        // A line that does not fit is dropped whole: the report never ends mid-line.
        if (w < 0 || static_cast<size_t>(w) >= cap - used) {
            out[used] = 0;
            break;
        }
        used += static_cast<size_t>(w);
    }
    return used;
}

size_t hook_owners_at(uint64_t addr, HookKind kind, char* out, size_t cap) {
    if (out && cap) out[0] = 0;
    std::lock_guard<std::mutex> lk(g_write);
    size_t found = 0;
    size_t used = 0;
    bool fits = out && cap > 0;
    for (const auto& h : g_all) {
        if (h->addr != addr || h->kind != kind) continue;
        if (fits) {
            const int w = std::snprintf(out + used, cap - used, "%s%s", found ? " -> " : "", owner_or_unknown(*h));
            if (w < 0 || static_cast<size_t>(w) >= cap - used) {
                out[0] = 0;
                fits = false;
            } else {
                used += static_cast<size_t>(w);
            }
        }
        found++;
    }
    return found;
}

size_t hook_count() {
    std::lock_guard<std::mutex> lk(g_write);
    return g_all.size();
}

size_t hook_count_at(uint64_t addr, HookKind kind) {
    const Snapshot* s = g_snap.load(std::memory_order_acquire);
    if (!s) return 0;
    const FlatSlot* sl = s->table[static_cast<int>(kind)].find(addr);
    return sl ? static_cast<size_t>(1u + sl->more_count) : 0;
}

uint64_t hook_calls(uint32_t id) {
    std::lock_guard<std::mutex> lk(g_write);
    for (auto& h : g_all)
        if (h->id == id) return h->total_calls();
    return 0;
}

uint64_t hook_site_calls(HookKind kind) {
    const int k = static_cast<int>(kind);
    uint64_t sum = 0;
    for (const SiteShard& s : g_site_shards) sum += s.calls[k].load(std::memory_order_relaxed);
    return sum;
}

void hooks_clear() {
    std::lock_guard<std::mutex> lk(g_write);
    g_snap.store(nullptr, std::memory_order_release);
    g_retired.clear();
    g_all.clear();
    for (SiteShard& s : g_site_shards)
        for (auto& c : s.calls) c.store(0, std::memory_order_relaxed);
}

}  // namespace nxrt

extern "C" {

void nx_site_inline(Ctx* c, uint64_t addr) {
    const size_t shard = nxrt::thread_shard();
    nxrt::g_site_shards[shard].calls[0].fetch_add(1, std::memory_order_relaxed);
    const nxrt::Snapshot* s = nxrt::g_snap.load(std::memory_order_acquire);
    if (!s) return;
    const nxrt::FlatSlot* sl = s->table[0].find(addr);
    if (!sl) return;
    nxrt::Hook* h = sl->first;
    h->inc(shard);
    nxrt::invoke_inline_hook(h, c, addr);
    for (uint32_t i = 0; i < sl->more_count; ++i) {
        nxrt::Hook* m = s->overflow[sl->more_off + i];
        m->inc(shard);
        nxrt::invoke_inline_hook(m, c, addr);
    }
}

static int run_chain(Ctx* c, uint64_t addr, nxrt::HookKind kind) {
    const int k = static_cast<int>(kind);
    const size_t shard = nxrt::thread_shard();
    nxrt::g_site_shards[shard].calls[k].fetch_add(1, std::memory_order_relaxed);
    const nxrt::Snapshot* s = nxrt::g_snap.load(std::memory_order_acquire);
    if (!s) return 0;
    const nxrt::FlatSlot* sl = s->table[k].find(addr);
    if (!sl) return 0;
    nxrt::Hook* h = sl->first;
    h->inc(shard);
    if (nxrt::invoke_site_hook(h, c, addr)) return 1;
    for (uint32_t i = 0; i < sl->more_count; ++i) {
        nxrt::Hook* m = s->overflow[sl->more_off + i];
        m->inc(shard);
        if (nxrt::invoke_site_hook(m, c, addr)) return 1;
    }
    return 0;
}

int nx_site_midhook(Ctx* c, uint64_t addr) { return run_chain(c, addr, nxrt::HookKind::Mid); }
int nx_hook_entry(Ctx* c, uint64_t addr) { return run_chain(c, addr, nxrt::HookKind::Entry); }

}  // extern "C"
