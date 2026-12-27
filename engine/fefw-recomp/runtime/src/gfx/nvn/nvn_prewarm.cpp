// SPDX-License-Identifier: GPL-3.0-or-later
// Pipeline prewarm (S10). A graphics pipeline is created the first time a draw needs its combination of shaders and baked state,
// and on the real GPU that costs from a few to a few hundred milliseconds on the render thread. Two things keep it off the frame:
//
//  * Recording. Every key a draw asks for is appended to the key file ([nvn] pipeline_keys, default pipeline_keys.bin), whether it was built,
//    linked or had to wait for its parts: the hashes of its shaders (the cache's code hashes, stable between runs) and the rest of the key
//    (formats, blend, topology ...) as plain bytes. The file is in the order the keys were first used, so the ones boot needs come first.
//  * Prewarming. At start every recorded key is queued in that order. Worker threads build each one whole with the on-disk VkPipelineCache,
//    from stand-in shaders of the shader cache (ShaderCache::load_stub: the same SPIR-V and reflection the game's own ShaderInfo gets, and the
//    same shared pipeline layout), so nothing waits for the game to set a program's shaders. The four shader parts of each key are also queued
//    for the pipeline-library threads (nvn_gpl.cpp, gpl_prebuild). When the game sets a program's shaders, the keys that use them go first.
//    A draw finds its pipeline by content (shader hashes and key bytes): it takes the finished one, links one from the parts while the whole
//    one is still being built (the whole one then replaces it), or builds it itself.
//
// The VkPipelineCache is also written to disk here: a background thread saves it while new pipelines appear, because a window that is
// closed ends the process without running the shutdown path. The same thread logs a summary line every 30 s.
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "nxrt/aether.h"
#include "nxrt/config.h"
#include "nxrt/ftrace.h"
#include "nxrt/gauge.h"
#include "nxrt/log.h"
#include "nvn_gpu_internal.h"
#include "nvn_pipeline.h"

namespace nxrt::nvn::be::gpu {
namespace {

constexpr const char* kTag = "nvn.prewarm";
constexpr char kMagic[8] = {'N', 'X', 'P', 'K', 'E', 'Y', 'S', '1'};
constexpr size_t kStageBytes = sizeof(const ShaderInfo*) * 3;
constexpr size_t kRestBytes = offsetof(GraphicsKey, tess) - kStageBytes;   // the tessellation stages are not recorded (tessellated keys never are)
static_assert(offsetof(GraphicsKey, stage) == 0, "the shader pointers come first in GraphicsKey");
static_assert(offsetof(GraphicsKey, color_format) == kStageBytes, "the plain key bytes follow the shader pointers");
constexpr size_t kMaxRecords = 400000;
// Upper bound of the priority metadata map (one small entry per requested key). A key requested beyond it is counted but keeps
// no entry: it sorts as priority 0, and the map cannot grow for the life of a session.
constexpr size_t kMaxMetadata = 65536;
constexpr uint64_t kReorderIntervalFrames = 60;   // re-sort the queue at most once a second at 60 fps
constexpr auto kUsageSaveInterval = std::chrono::seconds(10);
// Usage database ([nvn] pipeline_usage): frequencies and ages of the keys draws asked for, so the next start
// prewarms the keys the last sessions used most instead of the raw first-use file order.
constexpr char kUsageMagic[8] = {'N', 'X', 'U', 'S', 'A', 'G', 'E', '1'};
constexpr uint32_t kUsageFormat = 1;
struct UsageRec {
    uint64_t digest = 0;
    uint32_t frequency = 0;
    uint32_t age_frames = 0;   // frames between the last request and the save
};
static_assert(sizeof(UsageRec) == 16, "usage record layout");

struct Rec {
    uint64_t h[3];                          // code hashes of vertex, fragment, geometry (0 = stage absent)
    uint8_t rest[kRestBytes];               // the key after the shader pointers, byte for byte
};

// One recorded key being built ahead. Guarded by g_mu.
struct Job {
    Rec rec;
    uint64_t digest = 0;
    size_t order = 0;                       // first-use index in the key file (tie-break for prewarm order)
    int state = 0;                          // 0 queued, 1 building, 2 done, 3 taken over by a draw (the worker skips it)
    bool in_queue = false, promoted = false;
    VkPipeline pipe = VK_NULL_HANDLE;
    std::shared_ptr<PipeUpgrade> up;        // a draw linked the key from parts meanwhile: the whole pipeline goes here and replaces that one
};

// Metadata for bounded prewarm queue: tracks recency and frequency for priority.
struct KeyMetadata {
    uint64_t digest = 0;
    uint32_t frequency = 0;                 // how many times this key was requested
    uint64_t last_request_frame = 0;        // last frame this key was requested (for recency)
    uint64_t first_seen_frame = 0;          // when this key was first seen
    uint64_t age_offset = 0;                // frames before this session (loaded usage database)
    float priority_score = 0.0f;            // computed priority (higher = more important)

    void update_priority(uint64_t current_frame, float decay = 0.99f) {
        // Priority = frequency * recency. A key no draw asked for scores 0, so the first-use index keeps
        // untouched keys in their recorded order instead of letting a recency bonus outrank a hot key.
        const uint64_t live_age = (current_frame > last_request_frame) ? (current_frame - last_request_frame) : 0;
        const uint64_t age = std::min<uint64_t>(live_age + age_offset, 100000000ull);
        const float per_frame = std::clamp(1.0f - decay, 0.0f, 1.0f);
        const float recency_weight = 1.0f / (1.0f + static_cast<float>(age) * per_frame);
        priority_score = static_cast<float>(frequency) * recency_weight;
    }
};

// Bounded prewarm queue configuration
struct PrewarmQueueConfig {
    size_t max_queue_size = 5000;           // maximum queued keys (bounded)
    size_t max_workers = 2;                 // max worker threads
    bool metadata_priority = true;          // use metadata for priority
    float recency_decay = 0.99f;            // decay factor per frame
};

static PrewarmQueueConfig g_queue_config;
static std::unordered_map<uint64_t, KeyMetadata> g_key_metadata;
static uint64_t g_current_frame = 0;
static std::string g_usage_path;
static bool g_usage_enabled = false, g_usage_dirty = false, g_meta_dirty = false;
static uint64_t g_last_reorder_frame = 0;
static std::vector<std::shared_ptr<Job>> g_sort_buf;

std::mutex g_mu;
std::condition_variable g_cv;
bool g_inited = false, g_enabled = true, g_stop = false;
std::string g_path;
std::vector<Rec> g_recs;
std::vector<std::shared_ptr<Job>> g_rec_jobs;                // by index in g_recs (null: recorded this session, built at its draw)
// Programs of one stage each (Pokopia binds a vertex program and a fragment program separately): a record is found by any of its stages.
std::unordered_multimap<uint64_t, size_t> g_by_any;          // any stage's hash -> index in g_recs
std::unordered_set<uint64_t> g_digests;                      // recorded keys
std::deque<std::shared_ptr<Job>> g_queue;                    // a job can sit in it twice (moved ahead): the second visit skips it
std::unordered_map<uint64_t, std::vector<std::shared_ptr<Job>>> g_jobs;   // by digest; a job leaves when a draw takes it or takes it over
std::vector<std::thread> g_workers;
std::thread g_saver;
PrewarmStats g_stats;

uint64_t parse_hash(const std::string& hex) {
    uint64_t v = 0;
    for (char ch : hex) {
        uint64_t d;
        if (ch >= '0' && ch <= '9') d = static_cast<uint64_t>(ch - '0');
        else if (ch >= 'a' && ch <= 'f') d = static_cast<uint64_t>(ch - 'a' + 10);
        else if (ch >= 'A' && ch <= 'F') d = static_cast<uint64_t>(ch - 'A' + 10);
        else return 0;
        v = (v << 4) | d;
    }
    return v;
}

std::string hex16(uint64_t h) {
    char b[20];
    std::snprintf(b, sizeof b, "%016llx", static_cast<unsigned long long>(h));
    return b;
}

uint64_t digest_of(const uint64_t h[3], const uint8_t* rest) {
    uint64_t d = 1469598103934665603ull;
    auto mix = [&d](uint8_t b) { d = (d ^ b) * 1099511628211ull; };
    for (int i = 0; i < 3; ++i)
        for (int k = 0; k < 8; ++k) mix(static_cast<uint8_t>(h[i] >> (8 * k)));
    for (size_t i = 0; i < kRestBytes; ++i) mix(rest[i]);
    return d;
}

// The record of a key; false when it cannot be recorded (tessellation, a stage the cache has no hash for).
bool rec_of(const GraphicsKey& key, Rec* r) {
    if (key.tess[0] || key.tess[1]) return false;
    // The record stops at the tessellation stages, so the fields after them (the alpha test's function and layout, the HDR scene gain of
    // [hdr] ui_nits) are not in it: such a key would take the plain key's pipeline (the unpatched fragment shader, the other layout).
    if (key.alpha_func || key.alpha_layout || key.scene_gain) return false;
    std::memset(r, 0, sizeof *r);
    for (int i = 0; i < 3; ++i) r->h[i] = key.stage[i] ? parse_hash(key.stage[i]->hash) : 0;
    if (!r->h[0]) return false;
    std::memcpy(r->rest, reinterpret_cast<const uint8_t*>(&key) + kStageBytes, kRestBytes);
    return true;
}

// The key of a record with stand-in shaders from the shader cache, and its layout (the shared one of the same descriptors, so the same
// VkPipelineLayout the game's program gets). Any thread; takes no lock of this file.
bool stub_key(const Rec& r, GraphicsKey& k, const ProgLayout*& pl) {
    if (!shader_cache().is_open()) return false;
    std::memset(&k, 0, sizeof k);
    for (int i = 0; i < 3; ++i) {
        if (!r.h[i]) continue;
        k.stage[i] = shader_cache().load_stub(hex16(r.h[i]));
        if (!k.stage[i]) return false;
    }
    std::memcpy(reinterpret_cast<uint8_t*>(&k) + kStageBytes, r.rest, kRestBytes);
    const ShaderInfo* st6[6] = {k.stage[0], k.stage[1], k.stage[2], nullptr, nullptr, nullptr};
    pl = prog_layout(st6);
    return pl != nullptr;
}

// The parts of a record, for the pipeline-library threads.
void queue_parts(const Rec& r, bool front) {
    gpl_prebuild([r](GraphicsKey& k, const ProgLayout*& pl) { return stub_key(r, k, pl); }, front);
}

void erase_job_locked(const std::shared_ptr<Job>& j) {
    auto it = g_jobs.find(j->digest);
    if (it == g_jobs.end()) return;
    auto& vec = it->second;
    vec.erase(std::remove(vec.begin(), vec.end(), j), vec.end());
    if (vec.empty()) g_jobs.erase(it);
}

void load_file() {
    std::ifstream f(g_path, std::ios::binary);
    if (!f) return;
    char magic[8];
    uint32_t size = 0, pad = 0;
    f.read(magic, 8);
    f.read(reinterpret_cast<char*>(&size), 4);
    f.read(reinterpret_cast<char*>(&pad), 4);
    if (!f || std::memcmp(magic, kMagic, 8) != 0 || size != kRestBytes) {
        NXLOG_W(kTag, "%s is not a key file of this build (the record layout changed): ignored, a new one is started", g_path.c_str());
        f.close();
        std::error_code ec;
        std::filesystem::remove(g_path, ec);                 // so the next record writes a fresh header
        return;
    }
    Rec r;
    while (g_recs.size() < kMaxRecords && f.read(reinterpret_cast<char*>(&r), sizeof r)) {
        if (!g_digests.insert(digest_of(r.h, r.rest)).second) continue;
        for (uint64_t h : r.h)
            if (h) g_by_any.emplace(h, g_recs.size());
        g_recs.push_back(r);
    }
    g_stats.loaded = g_recs.size();
}

void append_record(const Rec& r) {
    bool fresh = false;
    {
        std::ifstream t(g_path, std::ios::binary | std::ios::ate);
        fresh = !t || t.tellg() < 16;
    }
    std::ofstream f(g_path, std::ios::binary | std::ios::app);
    if (!f) return;
    if (fresh) {
        const uint32_t size = static_cast<uint32_t>(kRestBytes), pad = 0;
        f.write(kMagic, 8);
        f.write(reinterpret_cast<const char*>(&size), 4);
        f.write(reinterpret_cast<const char*>(&pad), 4);
    }
    f.write(reinterpret_cast<const char*>(&r), sizeof r);
}

// [nvn] pipeline_usage: "auto" puts <pipeline_keys>.usage.bin beside the key file, a path names it, empty/off disables persistence.
std::string usage_path_from_config() {
    std::string v = config_get_str("nvn", "pipeline_usage", "auto");
    if (v.empty() || v == "off" || v == "0") return {};
    if (v != "auto") return v;
    if (g_path.empty()) return {};
    std::filesystem::path p(g_path);
    p.replace_extension(".usage.bin");
    return p.string();
}

// Caller holds g_mu (prewarm_init). Keeps entries for keys the key file knows.
void usage_load_locked() {
    if (!g_usage_enabled || g_usage_path.empty()) return;
    std::ifstream f(g_usage_path, std::ios::binary);
    if (!f) return;
    char magic[8];
    uint32_t rec_size = 0, format = 0;
    f.read(magic, 8);
    f.read(reinterpret_cast<char*>(&rec_size), 4);
    f.read(reinterpret_cast<char*>(&format), 4);
    if (!f || std::memcmp(magic, kUsageMagic, 8) != 0 || rec_size != sizeof(UsageRec) || format != kUsageFormat) {
        NXLOG_W(kTag, "%s is not a usage database of this build: ignored (a new one is written)", g_usage_path.c_str());
        return;
    }
    UsageRec r;
    size_t loaded = 0;
    while (loaded < kMaxMetadata && f.read(reinterpret_cast<char*>(&r), sizeof r)) {
        if (g_key_metadata.count(r.digest) || !g_digests.count(r.digest)) continue;
        KeyMetadata& meta = g_key_metadata[r.digest];
        meta.digest = r.digest;
        meta.frequency = r.frequency;
        meta.last_request_frame = 0;
        meta.age_offset = r.age_frames;
        meta.update_priority(0, g_queue_config.recency_decay);
        ++loaded;
    }
    NXLOG_I(kTag, "usage database: loaded %zu key(s) from %s", loaded, g_usage_path.c_str());
}

// Writes the bounded usage database (the most-requested keys first). Takes g_mu itself.
void usage_save() {
    std::vector<UsageRec> recs;
    std::string path;
    {
        std::lock_guard<std::mutex> lk(g_mu);
        if (!g_usage_enabled || !g_queue_config.metadata_priority || g_usage_path.empty() || !g_usage_dirty) return;
        g_usage_dirty = false;
        path = g_usage_path;
        const uint64_t now_frame = g_current_frame;
        for (const auto& kv : g_key_metadata) {
            const KeyMetadata& meta = kv.second;
            if (meta.frequency == 0 || !g_digests.count(kv.first)) continue;
            const uint64_t live_age = now_frame > meta.last_request_frame ? now_frame - meta.last_request_frame : 0;
            const uint64_t age = std::min<uint64_t>(live_age + meta.age_offset, UINT32_MAX);
            recs.push_back({kv.first, meta.frequency, static_cast<uint32_t>(age)});
        }
        std::sort(recs.begin(), recs.end(), [&](const UsageRec& a, const UsageRec& b) {
            const auto fa = g_key_metadata.find(a.digest), fb = g_key_metadata.find(b.digest);
            const float pa = fa != g_key_metadata.end() ? fa->second.priority_score : 0.0f;
            const float pb = fb != g_key_metadata.end() ? fb->second.priority_score : 0.0f;
            if (pa != pb) return pa > pb;
            return a.digest < b.digest;
        });
        if (recs.size() > kMaxMetadata) recs.resize(kMaxMetadata);
    }
    if (recs.empty()) return;
    const auto mark_dirty = [&] {
        std::lock_guard<std::mutex> lk(g_mu);
        g_usage_dirty = true;
    };
    const std::string tmp = path + ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        if (!f) {
            NXLOG_W(kTag, "usage database: cannot write %s", tmp.c_str());
            mark_dirty();
            return;
        }
        const uint32_t rec_size = static_cast<uint32_t>(sizeof(UsageRec)), format = kUsageFormat;
        f.write(kUsageMagic, 8);
        f.write(reinterpret_cast<const char*>(&rec_size), 4);
        f.write(reinterpret_cast<const char*>(&format), 4);
        f.write(reinterpret_cast<const char*>(recs.data()), static_cast<std::streamsize>(recs.size() * sizeof(UsageRec)));
        if (!f) {
            NXLOG_W(kTag, "usage database: write of %s failed", tmp.c_str());
            mark_dirty();
            return;
        }
    }
    std::error_code ec;
    std::filesystem::rename(tmp, path, ec);
    if (ec) {
        std::filesystem::remove(path, ec);
        ec.clear();
        std::filesystem::rename(tmp, path, ec);
    }
    if (ec) {
        NXLOG_W(kTag, "usage database: cannot replace %s", path.c_str());
        mark_dirty();
        return;
    }
    NXLOG_D(kTag, "usage database: saved %zu key(s) to %s", recs.size(), path.c_str());
}

// Promoted jobs first (a draw is near), then the highest priority score, then first-use order. Caller holds g_mu.
void reorder_locked() {
    g_sort_buf.clear();
    for (const auto& j : g_queue) {
        if (j->state != 0) continue;
        auto it = g_key_metadata.find(j->digest);
        if (it != g_key_metadata.end()) it->second.update_priority(g_current_frame, g_queue_config.recency_decay);
        g_sort_buf.push_back(j);
    }
    std::stable_sort(g_sort_buf.begin(), g_sort_buf.end(), [&](const auto& a, const auto& b) {
        if (a->promoted != b->promoted) return a->promoted;
        const auto ia = g_key_metadata.find(a->digest), ib = g_key_metadata.find(b->digest);
        const float pa = ia != g_key_metadata.end() ? ia->second.priority_score : 0.0f;
        const float pb = ib != g_key_metadata.end() ? ib->second.priority_score : 0.0f;
        if (pa != pb) return pa > pb;
        return a->order < b->order;
    });
    g_queue.assign(g_sort_buf.begin(), g_sort_buf.end());
    while (g_queue.size() > g_queue_config.max_queue_size) {
        auto it = g_queue.end();
        --it;
        (*it)->in_queue = false;
        ++g_stats.bounded_drops;
        g_queue.pop_back();
    }
}

void worker_main() {
    log_set_thread_name("nvn-prewarm");
    set_compile_thread_priority();
    for (;;) {
        std::shared_ptr<Job> j;
        bool urgent = false;                   // moved ahead: the game set one of its programs, a draw is near
        {
            std::unique_lock<std::mutex> lk(g_mu);
            g_cv.wait(lk, [] { return g_stop || !g_queue.empty(); });
            if (g_stop) return;
            j = std::move(g_queue.front());
            g_queue.pop_front();
            if (j->state != 0) continue;       // built already (it was moved ahead) or a draw took it over
            j->state = 1;
            urgent = j->promoted;
        }
        VkPipeline p = VK_NULL_HANDLE;
        {
            NXFT("prewarm.build");
            GraphicsKey k;
            const ProgLayout* pl = nullptr;
            if (stub_key(j->rec, k, pl)) p = build_graphics_pipeline(k, *pl);
        }
        bool next_urgent = false;
        {
            std::lock_guard<std::mutex> lk(g_mu);
            j->state = 2;
            for (const auto& n : g_queue) {    // the next job this thread would take: no sleep before one a draw is near
                if (n->state != 0) continue;
                next_urgent = n->promoted;
                break;
            }
            if (p) ++g_stats.built; else ++g_stats.failed;
            if (j->up) {                       // a draw linked it meanwhile: this one replaces the linked one (gpl_take_upgrade)
                j->up->pipe = p;
                j->up->state.store(1, std::memory_order_release);
                j->up.reset();
            } else {
                j->pipe = p;
            }
        }
        g_cv.notify_all();
        if (!urgent && !next_urgent) pace_shader_work();   // a key-file pipeline built ahead: nothing waits for it yet
    }
}

// The summary line every 30 s: what was deferred, built at the draw and built in the background since the last one (session totals in brackets).
void log_summary_locked() {
    struct Snap { uint64_t deferred = 0, linked = 0, whole_draw = 0, whole_bg = 0, parts_bg = 0, upgrades = 0; };
    static Snap last;
    const GplStats g = gpl_stats();
    Snap now;
    now.deferred = g.draws_deferred;
    now.linked = g.linked;
    now.whole_draw = pipelines_built_at_draw();
    now.whole_bg = g_stats.built;
    now.parts_bg = g.parts_ahead;
    now.upgrades = g.upgrades_done;
    size_t waiting = 0;
    for (const auto& j : g_rec_jobs)
        if (j && j->state <= 1) ++waiting;
    auto d = [](uint64_t a, uint64_t b) { return static_cast<unsigned long long>(a - b); };
    auto u = [](uint64_t a) { return static_cast<unsigned long long>(a); };
    NXLOG_I("nvn.pipe", "pipelines, last 30 s (session): draws deferred %llu (%llu), linked at the draw %llu (%llu), built whole at the draw %llu (%llu); "
                        "background builds %llu (%llu): whole %llu, parts %llu, upgrades %llu; keys known %zu (%llu from the file, %llu new), %zu still to build",
            d(now.deferred, last.deferred), u(now.deferred), d(now.linked, last.linked), u(now.linked), d(now.whole_draw, last.whole_draw), u(now.whole_draw),
            d(now.whole_bg + now.parts_bg + now.upgrades, last.whole_bg + last.parts_bg + last.upgrades), u(now.whole_bg + now.parts_bg + now.upgrades),
            d(now.whole_bg, last.whole_bg), d(now.parts_bg, last.parts_bg), d(now.upgrades, last.upgrades), g_recs.size(), u(g_stats.loaded), u(g_stats.recorded),
            waiting);
    last = now;
}

void saver_main() {
    log_set_thread_name("nvn-cache-save");
    std::unique_lock<std::mutex> lk(g_mu);
    uint64_t logged = 0;
    auto next_summary = std::chrono::steady_clock::now() + std::chrono::seconds(30);
    auto next_usage_save = std::chrono::steady_clock::now() + kUsageSaveInterval;
    while (!g_stop) {
        g_cv.wait_for(lk, std::chrono::seconds(2), [] { return g_stop; });
        if (g_stop) break;
        const uint64_t sig = g_stats.recorded + g_stats.queued * 3 + g_stats.built * 5 + g_stats.taken * 7 + g_stats.waited * 11 + g_stats.claimed * 13 +
                             g_stats.linked_meanwhile * 17 + g_stats.promoted * 19 + g_stats.skipped_busy * 23;
        if (sig != logged) {                       // the process may end without a shutdown: say what the prewarm did while it runs
            logged = sig;
            NXLOG_I(kTag, "prewarm so far: %llu recorded, %llu loaded, %llu queued (%llu moved ahead), %llu built ahead (%llu failed), %llu taken by draws (%llu waited %.1f ms), "
                          "%llu linked from parts while building, %llu built by the draw itself, %llu draws skipped while their build ran",
                    static_cast<unsigned long long>(g_stats.recorded), static_cast<unsigned long long>(g_stats.loaded), static_cast<unsigned long long>(g_stats.queued),
                    static_cast<unsigned long long>(g_stats.promoted), static_cast<unsigned long long>(g_stats.built), static_cast<unsigned long long>(g_stats.failed),
                    static_cast<unsigned long long>(g_stats.taken), static_cast<unsigned long long>(g_stats.waited), g_stats.wait_ms,
                    static_cast<unsigned long long>(g_stats.linked_meanwhile), static_cast<unsigned long long>(g_stats.claimed),
                    static_cast<unsigned long long>(g_stats.skipped_busy));
        }
        gpl_progress_log();
        compute_progress_log();
        if (std::chrono::steady_clock::now() >= next_summary) {
            next_summary += std::chrono::seconds(30);
            log_summary_locked();
        }
        if (pipeline_cache_dirty()) {
            lk.unlock();
            pipeline_cache_save();
            lk.lock();
        }
        if (g_usage_dirty && std::chrono::steady_clock::now() >= next_usage_save) {
            next_usage_save = std::chrono::steady_clock::now() + kUsageSaveInterval;
            lk.unlock();
            usage_save();
            lk.lock();
        }
    }
}

}  // namespace

void prewarm_init() {
    std::vector<Rec> parts;
    {
        std::lock_guard<std::mutex> lk(g_mu);
        if (g_inited) return;
        g_inited = true;
        g_stop = false;
        g_enabled = config_get_bool("nvn", "prewarm", true);
        g_path = config_get_str("nvn", "pipeline_keys", "pipeline_keys.bin");
        if (!g_enabled || g_path.empty()) {
            g_enabled = false;
            return;
        }
        // Read bounded queue configuration
        g_queue_config.max_queue_size = static_cast<size_t>(config_get_int("nvn", "prewarm_max_queue", nxrt::aether::default_prewarm_queue_limit(5000)));
        g_queue_config.max_workers = static_cast<size_t>(config_get_int("nvn", "prewarm_max_workers", 2));
        g_queue_config.metadata_priority = config_get_bool("nvn", "prewarm_metadata_priority", true);
        g_queue_config.recency_decay = static_cast<float>(config_get_double("nvn", "prewarm_recency_decay", 0.99));

        load_file();
        g_current_frame = 0;
        g_usage_dirty = false;
        g_meta_dirty = false;
        g_last_reorder_frame = 0;
        g_sort_buf.clear();
        g_usage_path = usage_path_from_config();
        g_usage_enabled = g_queue_config.metadata_priority && !g_usage_path.empty();
        if (g_usage_enabled) usage_load_locked();   // before the jobs: a saved usage entry keeps its counts
        // [nvn] prewarm_boot = false: a key waits until the game sets one of its shaders (the old behaviour)
        const bool boot = config_get_bool("nvn", "prewarm_boot", true);
        g_rec_jobs.resize(g_recs.size());
        for (size_t i = 0; i < g_recs.size(); ++i) {
            auto j = std::make_shared<Job>();
            j->rec = g_recs[i];
            j->digest = digest_of(j->rec.h, j->rec.rest);
            j->order = i;
            g_rec_jobs[i] = j;
            g_jobs[j->digest].push_back(j);
            // Initialize metadata for loaded keys (an entry loaded from the usage database keeps its counts)
            if (g_queue_config.metadata_priority && g_key_metadata.count(j->digest) == 0 && g_key_metadata.size() < kMaxMetadata) {
                KeyMetadata& meta = g_key_metadata[j->digest];
                meta.digest = j->digest;
                meta.first_seen_frame = g_current_frame;
            }
        }
        if (boot) {
            std::vector<size_t> order(g_recs.size());
            for (size_t i = 0; i < order.size(); ++i) order[i] = i;
            if (g_queue_config.metadata_priority) {
                // Saved usage first; equal scores keep first-use order.
                std::stable_sort(order.begin(), order.end(), [&](size_t a, size_t b) {
                    const auto ia = g_key_metadata.find(g_rec_jobs[a]->digest), ib = g_key_metadata.find(g_rec_jobs[b]->digest);
                    const float pa = ia != g_key_metadata.end() ? ia->second.priority_score : 0.0f;
                    const float pb = ib != g_key_metadata.end() ? ib->second.priority_score : 0.0f;
                    if (pa != pb) return pa > pb;
                    return g_rec_jobs[a]->order < g_rec_jobs[b]->order;
                });
            }
            for (size_t i : order) {
                auto& j = g_rec_jobs[i];
                j->in_queue = true;
                g_queue.push_back(j);
                parts.push_back(j->rec);
            }
        }
        g_stats.queued = boot ? g_recs.size() : 0;
        const unsigned hw = std::max(1u, std::thread::hardware_concurrency());
        // Two workers by default: a 24-thread laptop used to start four, all at full clock, beside the game's own threads. A
        // recorded pipeline that is not prewarmed yet is built at its first draw, which is the cost this trades against (#10).
        const int64_t fallback_threads = std::clamp<int64_t>(hw / 8, 1, 2);
        const int64_t want = std::min<int64_t>(config_get_int("nvn", "prewarm_threads", nxrt::aether::default_background_workers(static_cast<int>(fallback_threads))),
                                               g_queue_config.max_workers);
        for (int64_t i = 0; i < want; ++i) g_workers.emplace_back(worker_main);
        g_saver = std::thread(saver_main);
        NXLOG_I(kTag, "prewarm: %zu recorded pipelines from %s, %zu worker threads (max %zu), queue bound %zu, metadata priority %s, usage database %s; %s",
                g_recs.size(), g_path.c_str(), g_workers.size(), g_queue_config.max_workers, g_queue_config.max_queue_size,
                g_queue_config.metadata_priority ? "on" : "off", g_usage_enabled ? g_usage_path.c_str() : "off",
                boot ? "all queued from boot (highest priority first)" : "each queued when the game sets one of its shaders ([nvn] prewarm_boot is false)");
    }
    for (const Rec& r : parts) queue_parts(r, false);
}

bool prewarm_key_recordable(const GraphicsKey& key) {
    Rec r;
    return rec_of(key, &r);
}

void prewarm_record(const GraphicsKey& key) {
    Rec r;
    if (!rec_of(key, &r)) return;                               // the record has no room for tessellation stages
    std::lock_guard<std::mutex> lk(g_mu);
    if (!g_enabled) return;
    uint64_t digest = digest_of(r.h, r.rest);
    if (g_recs.size() >= kMaxRecords || !g_digests.insert(digest).second) return;
    g_recs.push_back(r);
    g_rec_jobs.push_back(nullptr);                              // built or linked at its draw this session
    // Initialize metadata for new key
    if (g_queue_config.metadata_priority && g_key_metadata.size() < kMaxMetadata) {
        KeyMetadata& meta = g_key_metadata[digest];
        meta.digest = digest;
        meta.first_seen_frame = g_current_frame;
    }
    ++g_stats.recorded;
    append_record(r);
}

// Update the frame counter and, when requests changed the scores, re-prioritize the queue. The sort is
// throttled (kReorderIntervalFrames) and reuses one scratch vector, so a present does not allocate or sort
// when nothing asked for a key since the last reorder.
void prewarm_update_frame(uint64_t frame) {
    std::lock_guard<std::mutex> lk(g_mu);
    g_current_frame = frame;
    if (!g_queue_config.metadata_priority || g_queue.empty() || !g_meta_dirty) return;
    if (g_last_reorder_frame != 0 && frame < g_last_reorder_frame + kReorderIntervalFrames) return;
    g_last_reorder_frame = frame;
    g_meta_dirty = false;
    reorder_locked();
}

// The digest of a draw's key for the usage metadata (0: the key is not recordable). It costs a byte-wise hash of the key, so a caller
// that looks the same key up again keeps the digest (nvn_pipeline.cpp's fast slot) and calls prewarm_note_digest.
uint64_t prewarm_key_digest(const GraphicsKey& key) {
    Rec r;
    if (!rec_of(key, &r)) return 0;
    return digest_of(r.h, r.rest);
}

// Called when a draw requests a pipeline key - updates metadata for priority
void prewarm_note_digest(uint64_t digest) {
    if (!digest) return;
    std::lock_guard<std::mutex> lk(g_mu);
    if (!g_enabled || g_stop) return;
    auto it = g_key_metadata.find(digest);
    if (it == g_key_metadata.end() && g_key_metadata.size() >= kMaxMetadata) {
        ++g_stats.metadata_lookups;   // no entry kept: the key sorts as priority 0
        return;
    }
    KeyMetadata& meta = it == g_key_metadata.end() ? g_key_metadata[digest] : it->second;
    meta.digest = digest;
    ++meta.frequency;
    meta.last_request_frame = g_current_frame;
    meta.age_offset = 0;
    if (meta.first_seen_frame == 0) meta.first_seen_frame = g_current_frame;
    meta.update_priority(g_current_frame, g_queue_config.recency_decay);
    g_meta_dirty = true;
    g_usage_dirty = true;
    ++g_stats.metadata_lookups;
    if (meta.frequency > 1) ++g_stats.metadata_hits;
}

void prewarm_note_key_request(const GraphicsKey& key) { prewarm_note_digest(prewarm_key_digest(key)); }

size_t prewarm_program(const ShaderInfo* const stages[6]) {
    if (!stages || stages[3] || stages[4]) return 0;            // tessellated programs are not recorded
    prewarm_init();
    std::vector<Rec> ahead;
    {
        std::lock_guard<std::mutex> lk(g_mu);
        if (!g_enabled || g_stop) return 0;
        // The game is about to draw with these shaders: every recorded key that has one of them goes first in line.
        for (int i = 0; i < 3; ++i) {
            if (!stages[i]) continue;
            auto range = g_by_any.equal_range(parse_hash(stages[i]->hash));
            for (auto it = range.first; it != range.second; ++it) {
                const std::shared_ptr<Job>& j = g_rec_jobs[it->second];
                if (!j || j->state != 0 || j->promoted) continue;
                j->promoted = true;
                if (!j->in_queue) {
                    j->in_queue = true;
                    ++g_stats.queued;
                }
                g_queue.push_front(j);
                ++g_stats.promoted;
                ahead.push_back(j->rec);
            }
        }
        // Enforce queue bound after promotion
        while (g_queue.size() > g_queue_config.max_queue_size) {
            auto it = g_queue.end();
            --it;
            (*it)->in_queue = false;
            g_queue.pop_back();
            ++g_stats.bounded_drops;
        }
    }
    if (ahead.empty()) return 0;
    g_cv.notify_all();
    for (const Rec& r : ahead) queue_parts(r, true);
    return ahead.size();
}

bool prewarm_take(const GraphicsKey& key, VkPipeline* out, const std::function<bool()>& can_link, std::shared_ptr<PipeUpgrade>* later, bool* busy) {
    if (busy) *busy = false;
    Rec want;
    if (!rec_of(key, &want)) return false;
    const uint64_t digest = digest_of(want.h, want.rest);
    std::unique_lock<std::mutex> lk(g_mu);
    if (!g_enabled) return false;
    std::shared_ptr<Job> j;
    {
        auto it = g_jobs.find(digest);
        if (it == g_jobs.end()) return false;
        for (const auto& e : it->second)
            if (std::memcmp(&e->rec, &want, sizeof want) == 0) { j = e; break; }
    }
    if (!j) return false;
    bool asked = false;
    for (;;) {
        if (j->state == 2) {
            erase_job_locked(j);
            if (!j->pipe) return false;                          // the build failed: the draw tries itself
            *out = j->pipe;
            j->pipe = VK_NULL_HANDLE;
            ++g_stats.taken;
            return true;
        }
        if (j->state == 3) return false;
        if (!asked && can_link && later) {                       // queued or building: can the draw link it from its parts now?
            asked = true;
            lk.unlock();
            const bool link = can_link();                        // takes the module and pipeline-library locks
            lk.lock();
            if (j->state == 2 || j->state == 3) continue;
            if (link) {
                j->up = std::make_shared<PipeUpgrade>();
                *later = j->up;
                erase_job_locked(j);
                ++g_stats.linked_meanwhile;
                return false;
            }
        }
        if (j->state == 0) {                                     // still queued: build it here instead of behind the others
            j->state = 3;
            erase_job_locked(j);
            ++g_stats.claimed;
            return false;
        }
        if (busy) {                                              // being built and not linkable: the draw is skipped, the next one asks again
            *busy = true;
            ++g_stats.skipped_busy;
            return false;
        }
        const auto t0 = std::chrono::steady_clock::now();        // being built: wait for it
        const bool on_rt = nxrt::hitch_on_render_thread();
        const uint64_t hp0 = on_rt ? nxrt::hitch_ticks() : 0;
        {
            NXFT("prewarm.wait");
            g_cv.wait(lk, [&] { return j->state == 2 || g_stop; });
        }
        if (on_rt) nxrt::hitch_phase_add(nxrt::kHpRenderPipeline, nxrt::hitch_ticks() - hp0);
        g_stats.wait_ms += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
        ++g_stats.waited;
        if (j->state != 2) return false;
    }
}

void prewarm_shutdown() {
    std::vector<std::thread> workers;
    std::thread saver;
    {
        std::lock_guard<std::mutex> lk(g_mu);
        if (!g_inited) {
            g_key_metadata.clear();   // a key requested before prewarm_init (or after a shutdown): nothing stays
            g_usage_dirty = false;
            g_meta_dirty = false;
            return;
        }
        g_stop = true;
        workers.swap(g_workers);
        saver = std::move(g_saver);
        g_queue.clear();
    }
    g_cv.notify_all();
    for (auto& t : workers) t.join();
    if (saver.joinable()) saver.join();
    usage_save();                    // final flush of the usage database (the saver may have just saved it)
    std::lock_guard<std::mutex> lk(g_mu);
    for (auto& [h, vec] : g_jobs)
        for (auto& j : vec)
            if (j->state == 2 && j->pipe) vkDestroyPipeline(vkdev(), j->pipe, nullptr);     // built and never used
    g_jobs.clear();
    NXLOG_I(kTag, "prewarm: %llu recorded, %llu loaded, %llu queued, %llu built ahead (%llu failed), %llu taken (%llu waited %.1f ms), %llu linked from parts while building, "
                  "%llu taken over by a draw",
            static_cast<unsigned long long>(g_stats.recorded), static_cast<unsigned long long>(g_stats.loaded), static_cast<unsigned long long>(g_stats.queued),
            static_cast<unsigned long long>(g_stats.built), static_cast<unsigned long long>(g_stats.failed), static_cast<unsigned long long>(g_stats.taken),
            static_cast<unsigned long long>(g_stats.waited), g_stats.wait_ms, static_cast<unsigned long long>(g_stats.linked_meanwhile),
            static_cast<unsigned long long>(g_stats.claimed));
    g_inited = false;
    g_stats = PrewarmStats{};
    g_recs.clear();
    g_rec_jobs.clear();
    g_by_any.clear();
    g_digests.clear();
    g_key_metadata.clear();
    g_usage_dirty = false;
    g_meta_dirty = false;
    g_usage_enabled = false;
    g_usage_path.clear();
    g_last_reorder_frame = 0;
    g_sort_buf.clear();
}

uint64_t prewarm_digest_for_test(const GraphicsKey& key) {
    Rec r;
    if (!rec_of(key, &r)) return 0;
    return digest_of(r.h, r.rest);
}

std::vector<uint64_t> prewarm_queue_order_for_test() {
    std::lock_guard<std::mutex> lk(g_mu);
    std::vector<uint64_t> out;
    for (const auto& j : g_queue)
        if (j->state == 0) out.push_back(j->digest);
    return out;
}

PrewarmStats prewarm_stats() {
    std::lock_guard<std::mutex> lk(g_mu);
    return g_stats;
}

// The game set a program's shaders: its recorded pipelines go first in line. Programs with both a vertex and a fragment shader also get
// their shader parts queued by the pipeline-library side when the key file has nothing for them.
void prewarm_program_shaders(const ShaderInfo* const stages[6]) {
    if (stages && stages[5]) compute_prebuild(stages[5]);       // a compute program: its pipeline on a background thread ([nvn] compute_async)
    gpl_program(stages, prewarm_program(stages) != 0);
}

void flush_caches() { pipeline_cache_flush(); }

// Gauges (nxrt/gauge.h). The callbacks take g_mu; they are removed before the containers they read are destroyed.
namespace {
struct PrewarmGauges {
    PrewarmGauges() {
        nxrt::gauge_register("nvn.prewarm.records", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_recs.size());
        });
        nxrt::gauge_register("nvn.prewarm.records.bytes", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_recs.size() * sizeof(Rec));
        });
        nxrt::gauge_register("nvn.prewarm.digests", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_digests.size());
        });
        nxrt::gauge_register("nvn.prewarm.queue", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_queue.size());
        });
        nxrt::gauge_register("nvn.prewarm.jobs", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_jobs.size());
        });
        nxrt::gauge_register("nvn.prewarm.metadata", [] {
            std::lock_guard<std::mutex> lk(g_mu);
            return static_cast<int64_t>(g_key_metadata.size());
        });
    }
    ~PrewarmGauges() {
        for (const char* n : {"nvn.prewarm.records", "nvn.prewarm.records.bytes", "nvn.prewarm.digests", "nvn.prewarm.queue", "nvn.prewarm.jobs",
                              "nvn.prewarm.metadata"})
            nxrt::gauge_unregister(n);
    }
};
PrewarmGauges g_prewarm_gauges;
}  // namespace

}  // namespace nxrt::nvn::be::gpu
