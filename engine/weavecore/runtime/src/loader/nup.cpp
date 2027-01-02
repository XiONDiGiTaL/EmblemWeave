// SPDX-License-Identifier: GPL-3.0-or-later
// .nup package reader (nxrt/nup.h). Layout from the format's SPEC.md (github.com/a55uka/nup): a 0x80-byte superblock, the table of
// contents at toc_offset (package records 0x40, dir records 0x18, file records 0x50, a u32 children array, the string pool), file
// extents at absolute offsets. The package is a file the player supplies: every index, name and extent is bounds checked.
#include "nxrt/nup.h"

#include <zstd.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <new>
#include <string_view>

#include "nxrt/platform.h"

namespace nxrt::nup {
namespace {

constexpr uint32_t kNoDir = 0xFFFFFFFFu;
constexpr uint8_t kKindBase = 0, kKindUpdate = 1;
constexpr uint64_t kMaxToc = 1ull << 30;
constexpr int kMaxDepth = 64;
constexpr size_t kDecodeInputChunk = 128 * 1024;
constexpr uint64_t kMemoryBlock = 256 * 1024;   // first MiB: small blocks keep a short read's cache charge small
constexpr uint64_t kSequentialAfter = 1 * 1024 * 1024;
constexpr uint64_t kSequentialBlock = 8 * 1024 * 1024;   // later blocks: fewer zstd calls and larger contiguous writes on a long read
constexpr uint64_t kSequentialRun = 256 * 1024;          // contiguous read bytes before large blocks and read-ahead are used

std::filesystem::path fs_path(const std::string& utf8) { return std::filesystem::path(std::u8string(utf8.begin(), utf8.end())); }

std::string u8_of(const std::filesystem::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

bool fail(std::string* err, std::string msg) {
    if (err) *err = std::move(msg);
    return false;
}

uint16_t u16(const std::vector<uint8_t>& b, uint64_t o) {
    uint16_t v;
    std::memcpy(&v, b.data() + o, 2);
    return v;
}
uint32_t u32(const std::vector<uint8_t>& b, uint64_t o) {
    uint32_t v;
    std::memcpy(&v, b.data() + o, 4);
    return v;
}
uint64_t u64(const std::vector<uint8_t>& b, uint64_t o) {
    uint64_t v;
    std::memcpy(&v, b.data() + o, 8);
    return v;
}

// SHA-256 of the table of contents, checked against the digest in the superblock like the launcher's reader does.
struct Sha256 {
    uint32_t h[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au, 0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
    uint8_t buf[64]{};
    size_t used = 0;
    uint64_t total = 0;

    static uint32_t ror(uint32_t x, int n) { return (x >> n) | (x << (32 - n)); }

    void block(const uint8_t* p) {
        static constexpr uint32_t k[64] = {
            0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u, 0xab1c5ed5u,
            0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u,
            0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
            0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u, 0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u,
            0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u,
            0xa2bfe8a1u, 0xa81a664bu, 0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
            0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
            0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u};
        uint32_t w[64];
        for (int i = 0; i < 16; i++) w[i] = (uint32_t(p[4 * i]) << 24) | (uint32_t(p[4 * i + 1]) << 16) | (uint32_t(p[4 * i + 2]) << 8) | p[4 * i + 3];
        for (int i = 16; i < 64; i++) {
            const uint32_t s0 = ror(w[i - 15], 7) ^ ror(w[i - 15], 18) ^ (w[i - 15] >> 3);
            const uint32_t s1 = ror(w[i - 2], 17) ^ ror(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
        for (int i = 0; i < 64; i++) {
            const uint32_t s1 = ror(e, 6) ^ ror(e, 11) ^ ror(e, 25);
            const uint32_t ch = (e & f) ^ (~e & g);
            const uint32_t t1 = hh + s1 + ch + k[i] + w[i];
            const uint32_t s0 = ror(a, 2) ^ ror(a, 13) ^ ror(a, 22);
            const uint32_t mj = (a & b) ^ (a & c) ^ (b & c);
            const uint32_t t2 = s0 + mj;
            hh = g, g = f, f = e, e = d + t1, d = c, c = b, b = a, a = t1 + t2;
        }
        h[0] += a, h[1] += b, h[2] += c, h[3] += d, h[4] += e, h[5] += f, h[6] += g, h[7] += hh;
    }

    void add(const uint8_t* p, size_t n) {
        total += n;
        while (n > 0) {
            const size_t take = std::min(n, sizeof(buf) - used);
            std::memcpy(buf + used, p, take);
            used += take;
            p += take;
            n -= take;
            if (used == sizeof(buf)) {
                block(buf);
                used = 0;
            }
        }
    }

    std::array<uint8_t, 32> done() {
        const uint64_t bits = total * 8;
        uint8_t pad[72] = {0x80};
        const size_t pad_len = used < 56 ? 56 - used : 120 - used;
        add(pad, pad_len);
        uint8_t len[8];
        for (int i = 0; i < 8; i++) len[i] = static_cast<uint8_t>(bits >> (56 - 8 * i));
        add(len, 8);
        std::array<uint8_t, 32> out{};
        for (int i = 0; i < 8; i++)
            for (int k = 0; k < 4; k++) out[4 * i + k] = static_cast<uint8_t>(h[i] >> (24 - 8 * k));
        return out;
    }
};

std::array<uint8_t, 32> sha256(const std::vector<uint8_t>& b) {
    Sha256 s;
    if (!b.empty()) s.add(b.data(), b.size());
    return s.done();
}

struct Toc {
    std::vector<uint8_t> b;
    uint64_t dirs = 0, files = 0, dir_at = 0, file_at = 0, child_at = 0, child_n = 0, pool_at = 0, pool_n = 0, file_size = 0;
};

bool name_of(const Toc& t, uint64_t rec, std::string& out) {
    const uint64_t off = u32(t.b, rec), len = u32(t.b, rec + 4);
    if (off > t.pool_n || len > t.pool_n - off || len == 0) return false;
    out.assign(reinterpret_cast<const char*>(t.b.data() + t.pool_at + off), len);
    return out != "." && out != ".." && out.find_first_of("/\\:") == std::string::npos && out.find('\0') == std::string::npos;
}

// Checks every folder listing and that the directory graph is a forest with no cycles and a bounded depth. A malformed table
// must fail here instead of recursing or fanning out while a package is walked.
bool validate_tree(const Toc& t, std::string* err) {
    enum : uint8_t { Unvisited, InProgress, Done };
    struct Frame {
        uint32_t dir;
        uint32_t next;
    };
    std::vector<uint8_t> state(static_cast<size_t>(t.dirs), Unvisited);
    std::vector<Frame> stack;
    for (uint64_t start = 0; start < t.dirs; ++start) {
        if (state[static_cast<size_t>(start)] != Unvisited) continue;
        state[static_cast<size_t>(start)] = InProgress;
        stack.push_back({static_cast<uint32_t>(start), 0});
        while (!stack.empty()) {
            Frame& top = stack.back();
            const uint64_t rec = t.dir_at + 0x18ull * top.dir;
            const uint64_t first = u32(t.b, rec + 8), count = u32(t.b, rec + 12);
            if (first > t.child_n || count > t.child_n - first) return fail(err, "the .nup folder listing is out of bounds");
            if (top.next == count) {
                state[top.dir] = Done;
                stack.pop_back();
                continue;
            }
            const uint32_t id = u32(t.b, t.child_at + 4ull * (first + top.next));
            ++top.next;
            if (id >= t.dirs) {
                if (id - t.dirs >= t.files) return fail(err, "the .nup refers to a file that does not exist");
                continue;
            }
            if (state[id] == InProgress) return fail(err, "the .nup folder tree contains a cycle");
            if (state[id] == Done) return fail(err, "the .nup folder tree references a folder more than once");
            if (stack.size() + 1 > static_cast<size_t>(kMaxDepth))
                return fail(err, "the .nup folder tree is nested too deeply");
            state[id] = InProgress;
            stack.push_back({id, 0});
        }
    }
    return true;
}

// Lists the files under dir (paths relative to it).
bool walk(const Toc& t, uint32_t dir, const std::string& prefix, int depth, std::vector<File>& out, std::string* err) {
    if (depth > kMaxDepth || dir >= t.dirs) return fail(err, "the .nup folder tree is invalid");
    const uint64_t rec = t.dir_at + 0x18ull * dir;
    const uint64_t first = u32(t.b, rec + 8), count = u32(t.b, rec + 12);
    if (first > t.child_n || count > t.child_n - first) return fail(err, "the .nup folder listing is out of bounds");
    for (uint64_t s = first; s < first + count; s++) {
        const uint32_t id = u32(t.b, t.child_at + 4 * s);
        std::string name;
        if (id < t.dirs) {
            if (!name_of(t, t.dir_at + 0x18ull * id, name)) return fail(err, "the .nup holds an invalid folder name");
            if (!walk(t, id, prefix + name + "/", depth + 1, out, err)) return false;
            continue;
        }
        if (id - t.dirs >= t.files) return fail(err, "the .nup refers to a file that does not exist");
        const uint64_t fr = t.file_at + 0x50ull * (id - t.dirs);
        if (!name_of(t, fr, name)) return fail(err, "the .nup holds an invalid file name");
        File f;
        f.path = prefix + name;
        f.size = u64(t.b, fr + 8);
        f.offset = u64(t.b, fr + 0x10);
        const uint64_t stored = u64(t.b, fr + 0x18);
        f.stored = stored;
        const uint8_t codec = t.b[fr + 0x40];
        if (codec > 1) return fail(err, f.path + " uses a compression codec this build does not know");
        // A compressed entry is listed with its decompressed size and its compressed extent: Stream (or read_file) serves it.
        f.compressed = f.size > 0 && codec != 0;
        if (f.size > 0 && (f.offset > t.file_size || stored > t.file_size - f.offset))
            return fail(err, f.path + " points outside the .nup file");
        if (f.size > 0 && !f.compressed && stored != f.size) return fail(err, f.path + " has a size its package does not match");
        out.push_back(std::move(f));
    }
    return true;
}

}  // namespace

bool is_nup(const std::string& path) {
    std::ifstream f(fs_path(path), std::ios::binary);
    char m[4] = {};
    return f.read(m, 4) && std::memcmp(m, "NUP\x01", 4) == 0;
}

bool open(const std::string& path, Content& out, std::string* err) {
    out = Content{};
    std::ifstream f(fs_path(path), std::ios::binary | std::ios::ate);
    if (!f) return fail(err, "cannot open " + path);
    Toc t;
    const uint64_t real = static_cast<uint64_t>(f.tellg());
    std::vector<uint8_t> sb(0x80);
    f.seekg(0);
    if (!f.read(reinterpret_cast<char*>(sb.data()), 0x80) || std::memcmp(sb.data(), "NUP\x01", 4) != 0)
        return fail(err, path + " is not a .nup package");
    if (u16(sb, 0x04) != 0x80 || u16(sb, 0x06) != 1) return fail(err, path + " uses a .nup header version this build does not know");
    const uint64_t toc_off = u64(sb, 0x08), toc_size = u64(sb, 0x10);
    t.file_size = u64(sb, 0x40);
    if (u32(sb, 0x4C) != 0) return fail(err, path + " uses .nup features this build does not know");
    if (t.file_size != real || toc_size < 0x30 || toc_size > kMaxToc || toc_off > real || toc_size > real - toc_off)
        return fail(err, path + " is damaged or incomplete (size mismatch)");
    t.b.resize(toc_size);
    f.seekg(static_cast<std::streamoff>(toc_off));
    if (!f.read(reinterpret_cast<char*>(t.b.data()), static_cast<std::streamsize>(toc_size)) || std::memcmp(t.b.data(), "TOC\x01", 4) != 0)
        return fail(err, path + ": the table of contents is invalid");
    const std::array<uint8_t, 32> digest = sha256(t.b);
    if (std::memcmp(digest.data(), sb.data() + 24, digest.size()) != 0)
        return fail(err, path + ": the table of contents does not match its SHA-256 (the file is damaged)");

    const uint64_t pkgs = u32(t.b, 4);
    t.dirs = u64(t.b, 8);
    t.files = u64(t.b, 0x10);
    t.pool_at = u64(t.b, 0x18);
    t.pool_n = u64(t.b, 0x20);
    if (pkgs > toc_size / 0x40 || t.dirs > toc_size / 0x18 || t.files > toc_size / 0x50) return fail(err, path + ": the table of contents is invalid");
    t.dir_at = 0x30 + 0x40 * pkgs;
    t.file_at = t.dir_at + 0x18 * t.dirs;
    t.child_at = t.file_at + 0x50 * t.files;
    if (t.child_at > t.pool_at || (t.pool_at - t.child_at) % 4 || t.pool_at > toc_size || t.pool_n > toc_size - t.pool_at)
        return fail(err, path + ": the table of contents is invalid");
    t.child_n = (t.pool_at - t.child_at) / 4;
    if (!validate_tree(t, err)) return false;

    // The package to run: the highest update, else the base. ExeFS and RomFS may come from different packages (an update without one).
    int64_t best_exe = -1, best_rom = -1;
    uint32_t exe_dir = kNoDir, rom_dir = kNoDir;
    for (uint64_t i = 0; i < pkgs; i++) {
        const uint64_t r = 0x30 + 0x40 * i;
        const uint32_t root = u32(t.b, r + 0x08), exe = u32(t.b, r + 0x0C), rom = u32(t.b, r + 0x10);
        if ((root != kNoDir && root >= t.dirs) || (exe != kNoDir && exe >= t.dirs) || (rom != kNoDir && rom >= t.dirs))
            return fail(err, path + ": a package points at a folder that does not exist");
        const uint8_t kind = t.b[r + 0x18];
        if (kind != kKindBase && kind != kKindUpdate) continue;
        const int64_t rank = kind == kKindBase ? 0 : 1 + static_cast<int64_t>(u32(t.b, r + 0x14));
        if (exe != kNoDir && rank > best_exe) best_exe = rank, exe_dir = exe;
        if (rom != kNoDir && rank > best_rom) best_rom = rank, rom_dir = rom, out.version = u32(t.b, r + 0x14);
    }
    if (exe_dir == kNoDir && rom_dir == kNoDir) return fail(err, path + " holds no base game or update");
    if (exe_dir != kNoDir && !walk(t, exe_dir, "", 0, out.exefs, err)) return false;
    if (rom_dir != kNoDir && !walk(t, rom_dir, "", 0, out.romfs, err)) return false;
    return true;
}

// ---- Stream --------------------------------------------------------------------------------------------------------------------

struct Stream::Impl {
    struct Block {
        uint64_t start = 0;
        uint64_t len = 0;
        std::unique_ptr<uint8_t[]> data;
    };

    struct SpillGuard {
        std::string path;
        ~SpillGuard() {
            if (!path.empty()) {
                std::error_code ec;
                std::filesystem::remove(fs_path(path), ec);
            }
        }
    };

    std::string package;
    File file;
    Options options;
    SpillGuard spill_guard;

    mutable std::mutex mu;                  // decoding ownership, decoded memory blocks and the state below
    std::condition_variable progress;
    bool decoding = false;
    std::atomic<bool> failed{false};
    bool started = false;
    std::atomic<bool> complete{false};
    std::string error;   // guarded by mu; written before failed becomes true

    std::atomic<uint64_t> decoded{0};
    std::atomic<uint64_t> spilled_bytes{0};
    std::atomic<uint64_t> last_read_end{0};        // sequential read-pattern heuristic; atomics only, no lock needed
    std::atomic<uint64_t> sequential_bytes{0};

    nxrt::platform::File* backing = nullptr;   // open only while a decode call is running
    nxrt::platform::File* spill = nullptr;
    std::vector<Block> blocks;   // memory member: blocks in file order, charged the memory they hold
    uint64_t memory_bytes = 0;   // guarded by mu
    std::unique_ptr<ZSTD_DCtx, decltype(&ZSTD_freeDCtx)> dctx{nullptr, &ZSTD_freeDCtx};
    std::vector<uint8_t> input;   // compressed bytes of the current chunk still being decoded
    size_t input_pos = 0;
    uint64_t consumed = 0;
    uint64_t produced = 0;
    size_t last_result = 0;

    ~Impl() {
        if (backing) nxrt::platform::file_close(backing);
        if (spill) nxrt::platform::file_close(spill);
    }

    bool spills() const { return file.compressed && file.size > options.spill_above; }

    // Releases the decoder state that is only needed while the member is being decoded. The spill file and decoded memory
    // blocks stay for reads of the already decoded bytes.
    void finish_decode() {
        if (backing) {
            nxrt::platform::file_close(backing);
            backing = nullptr;
        }
        dctx.reset();
        std::vector<uint8_t>().swap(input);
        input_pos = 0;
    }

    void discard_spill_locked() {
        if (spill) {
            nxrt::platform::file_close(spill);
            spill = nullptr;
        }
        if (!spill_guard.path.empty()) {
            std::error_code ec;
            std::filesystem::remove(fs_path(spill_guard.path), ec);
            spill_guard.path.clear();
        }
    }

    bool fail(const std::string& why) {
        {
            std::lock_guard<std::mutex> lk(mu);
            if (!failed.load(std::memory_order_relaxed)) {
                error = why;
                failed.store(true, std::memory_order_release);
            }
            finish_decode();
            // A failed stream rejects every later read, so its temporary file is no longer needed even if the Stream stays alive.
            discard_spill_locked();
        }
        return false;
    }

    // Removes spill files left by a process that ended without running destructors. Only files with our name pattern and older
    // than a day are touched, so a running instance's spill file is left alone.
    static void sweep_stale_spills(const std::filesystem::path& dir) {
        const auto cutoff = std::filesystem::file_time_type::clock::now() - std::chrono::hours(24);
        std::error_code ec;
        for (std::filesystem::directory_iterator it(dir, ec); !ec && it != std::filesystem::directory_iterator(); it.increment(ec)) {
            const std::string name = u8_of(it->path().filename());
            if (name.rfind("nxrt-nup-", 0) != 0 || name.size() < 4 || name.compare(name.size() - 4, 4, ".tmp") != 0) continue;
            std::error_code tec;
            const auto modified = it->last_write_time(tec);
            if (tec || modified >= cutoff) continue;
            std::error_code rec;
            std::filesystem::remove(it->path(), rec);
        }
    }

    // The block that holds `pos`. The caller holds mu.
    const Block* block_at_locked(uint64_t pos) const {
        auto it = std::upper_bound(blocks.begin(), blocks.end(), pos,
                                   [](uint64_t v, const Block& b) { return v < b.start; });
        if (it == blocks.begin()) return nullptr;
        --it;
        return pos < it->start + it->len ? &*it : nullptr;
    }

    enum class BlockStatus { Ok, InvalidPosition, NoMemory };

    // Finds the block that holds `pos`, allocating the next block when `pos` is at its end. Small blocks cover the first
    // MiB and any short or non-sequential read; after a contiguous read run, 8 MiB blocks reduce zstd calls and the scatter of
    // allocated pages. Sets `data` to null unless it returns Ok.
    BlockStatus ensure_block(uint64_t pos, bool large_blocks, uint64_t& block_start, uint64_t& block_len, uint8_t*& data) {
        data = nullptr;
        std::lock_guard<std::mutex> lk(mu);
        const Block* found = block_at_locked(pos);
        if (!found) {
            const uint64_t start = blocks.empty() ? 0 : blocks.back().start + blocks.back().len;
            if (pos != start) return BlockStatus::InvalidPosition;
            const uint64_t cap = start >= kSequentialAfter && large_blocks ? kSequentialBlock : kMemoryBlock;
            const uint64_t len = std::min<uint64_t>(cap, file.size - start);
            std::unique_ptr<uint8_t[]> block(new (std::nothrow) uint8_t[static_cast<size_t>(len)]);
            if (!block) return BlockStatus::NoMemory;
            try {
                blocks.push_back(Block{start, len, std::move(block)});
            } catch (const std::bad_alloc&) {
                return BlockStatus::NoMemory;
            }
            memory_bytes += len;
            found = &blocks.back();
        }
        block_start = found->start;
        block_len = found->len;
        data = found->data.get();
        return BlockStatus::Ok;
    }

    // Decodes forward until `target` bytes are published, or the whole member is validated when target == file.size. Runs only
    // while `decoding` is owned by the calling thread. Returns false on failure; sets complete when the extent was consumed, the
    // frame ended and the produced size matched the recorded size.
    bool step(uint64_t target, bool large_blocks) {
        thread_local std::vector<uint8_t> output;
        if (!started) {
            started = true;
            if (file.stored == 0 || file.size == 0) return fail("the compressed entry is empty or has no extent");
            backing = nxrt::platform::file_open(package.c_str(), false);
            if (!backing) return fail("cannot open the package file");
            if (spills()) {
                std::error_code ec;
                std::filesystem::path dir = options.spill_dir.empty() ? std::filesystem::temp_directory_path(ec)
                                                                       : fs_path(options.spill_dir);
                if (!options.spill_dir.empty()) {
                    std::filesystem::create_directories(dir, ec);
                    if (ec) return fail("cannot create the temporary folder for the packed member");
                }
                if (dir.empty()) return fail("no temporary directory for a large packed member");
                sweep_stale_spills(dir);
                static std::atomic<uint64_t> sequence{0};
                const uint64_t stamp = static_cast<uint64_t>(std::chrono::steady_clock::now().time_since_epoch().count());
                bool created = false;
                for (int attempt = 0; attempt < 64 && !created; ++attempt) {
                    const std::string name = "nxrt-nup-" + std::to_string(nxrt::platform::process_id()) + "-" +
                                             std::to_string(stamp) + "-" + std::to_string(sequence.fetch_add(1)) + ".tmp";
                    const std::string candidate = u8_of(dir / name);
                    spill = nxrt::platform::file_create_new(candidate.c_str());
                    if (spill) {
                        spill_guard.path = candidate;
                        created = true;
                    }
                }
                if (!created) return fail("cannot create a temporary file for the packed member");
            } else if (file.size > static_cast<uint64_t>(SIZE_MAX)) {
                return fail("the packed member is too large for this host");
            }
            dctx.reset(ZSTD_createDCtx());
            if (!dctx) return fail("cannot create a zstd decoder");
            ZSTD_DCtx_setParameter(dctx.get(), ZSTD_d_windowLogMax, sizeof(void*) >= 8 ? 31 : 30);
            input.clear();
            input_pos = 0;
            consumed = 0;
            produced = 0;
            last_result = 0;
        }

        const bool may_stop = target < file.size;
        for (;;) {
            if (may_stop && produced >= target) return true;
            if (input_pos >= input.size()) {
                if (consumed >= file.stored) {
                    if (last_result != 0) return fail("the compressed extent is truncated");
                    if (produced != file.size) return fail("the decoded size does not match the recorded size");
                    finish_decode();
                    decoded.store(file.size, std::memory_order_release);
                    complete.store(true, std::memory_order_release);
                    return true;
                }
                if (!backing) {
                    backing = nxrt::platform::file_open(package.c_str(), false);
                    if (!backing) return fail("cannot open the package file");
                }
                const size_t chunk = static_cast<size_t>(std::min<uint64_t>(kDecodeInputChunk, file.stored - consumed));
                input.resize(chunk);
                size_t got = 0;
                if (!nxrt::platform::file_read_at(backing, static_cast<int64_t>(file.offset + consumed), input.data(), chunk, &got) || got != chunk)
                    return fail("short read of the compressed data");
                consumed += chunk;
                input_pos = 0;
            }
            ZSTD_inBuffer in{input.data(), input.size(), input_pos};
            for (;;) {
                if (may_stop && produced >= target) break;
                const size_t before_in = in.pos;
                ZSTD_outBuffer out{};
                size_t room = 0;
                if (spills()) {
                    if (output.empty()) output.resize(ZSTD_DStreamOutSize());
                    room = output.size();
                    if (may_stop) room = static_cast<size_t>(std::min<uint64_t>(room, target - produced));
                    out = {output.data(), room, 0};
                } else if (produced >= file.size) {
                    // The recorded size is already produced: probe for extra output the frame must not hold.
                    thread_local uint8_t overflow_probe = 0;
                    room = 1;
                    out = {&overflow_probe, room, 0};
                } else {
                    uint64_t block_start = 0, block_len = 0;
                    uint8_t* base = nullptr;
                    const BlockStatus status = ensure_block(produced, large_blocks, block_start, block_len, base);
                    if (status != BlockStatus::Ok) {
                        input_pos = in.pos;
                        return fail(status == BlockStatus::InvalidPosition ? "the packed member block position is invalid"
                                                                           : "cannot allocate memory for the packed member");
                    }
                    const uint64_t in_block = produced - block_start;
                    uint64_t want = file.size - produced;
                    if (may_stop) {
                        // Decode ahead by the current block's limit: a short or non-sequential read stays within 256 KiB, while
                        // a contiguous run arms the larger block and its read-ahead.
                        const uint64_t prefetch = large_blocks ? block_len : std::min<uint64_t>(block_len, kMemoryBlock);
                        uint64_t read_ahead = target - produced;
                        if (read_ahead < prefetch) read_ahead = std::min<uint64_t>(prefetch, file.size - produced);
                        want = std::min(want, read_ahead);
                    }
                    room = static_cast<size_t>(std::min<uint64_t>(block_len - in_block, want));
                    out = {base + in_block, room, 0};
                }
                last_result = ZSTD_decompressStream(dctx.get(), &out, &in);
                if (ZSTD_isError(last_result)) {
                    input_pos = in.pos;
                    return fail(std::string("zstd: ") + ZSTD_getErrorName(last_result));
                }
                const uint64_t made = out.pos;
                if (made > file.size - produced) {
                    input_pos = in.pos;
                    return fail("the frame holds more data than the recorded size");
                }
                if (spills() && made > 0) {
                    if (!nxrt::platform::file_write_at(spill, static_cast<int64_t>(produced), out.dst, static_cast<size_t>(made))) {
                        input_pos = in.pos;
                        return fail("cannot write the temporary file");
                    }
                }
                produced += made;
                if (spills()) spilled_bytes.store(produced, std::memory_order_release);
                // Publish only up to size - 1 until the extent ends cleanly: a read of the last byte must also validate the size.
                const uint64_t visible = std::min<uint64_t>(produced, file.size - 1);
                if (visible > decoded.load(std::memory_order_relaxed)) decoded.store(visible, std::memory_order_release);
                input_pos = in.pos;
                if (last_result == 0) {
                    if (in.pos < in.size) {
                        if (may_stop && produced >= target) break;
                        continue;   // another frame follows in this chunk
                    }
                    break;
                }
                if (made == room && room > 0) {
                    if (may_stop && produced >= target) break;
                    continue;   // output buffer full: drain the rest
                }
                if (in.pos == before_in && made == 0) {
                    if (in.pos < in.size) return fail("the frame made no progress");
                    break;   // need the next input chunk
                }
                if (in.pos >= in.size) break;   // need the next input chunk
            }
            input_pos = in.pos;
            if (may_stop && produced >= target) return true;
        }
    }

    // Decodes until at least `target` bytes are published, or the member completes or fails. One thread decodes; others wait.
    bool decode_to(uint64_t target, bool large_blocks) {
        std::unique_lock<std::mutex> lk(mu);
        for (;;) {
            if (decoded.load(std::memory_order_acquire) >= target) return true;
            if (failed.load(std::memory_order_acquire)) return false;
            if (complete.load(std::memory_order_acquire)) return decoded.load(std::memory_order_acquire) >= target;
            if (decoding) {
                progress.wait(lk);
                continue;
            }
            decoding = true;
            lk.unlock();
            while (!failed.load(std::memory_order_acquire) && !complete.load(std::memory_order_acquire) &&
                   decoded.load(std::memory_order_acquire) < target)
                step(target, large_blocks);
            lk.lock();
            decoding = false;
            // A partially decoded member keeps no package handle: the next read reopens the package and continues the frame.
            if (!failed.load(std::memory_order_acquire) && !complete.load(std::memory_order_acquire) && backing) {
                nxrt::platform::file_close(backing);
                backing = nullptr;
            }
            progress.notify_all();
        }
    }
};

Stream::Stream(std::string package_path, File file) : Stream(std::move(package_path), std::move(file), Options{}) {}

Stream::Stream(std::string package_path, File file, Options options) : impl_(new Impl) {
    impl_->package = std::move(package_path);
    impl_->file = std::move(file);
    impl_->options = std::move(options);
}

Stream::~Stream() = default;

uint64_t Stream::size() const { return impl_->file.size; }

bool Stream::spills() const { return impl_->spills(); }

uint64_t Stream::decoded() const { return impl_->decoded.load(std::memory_order_acquire); }

uint64_t Stream::memory() const {
    const Impl& s = *impl_;
    std::lock_guard<std::mutex> lk(s.mu);
    return s.memory_bytes;
}

uint64_t Stream::spilled() const { return impl_->spilled_bytes.load(std::memory_order_acquire); }

bool Stream::failed() const { return impl_->failed.load(std::memory_order_acquire); }

bool Stream::read(uint64_t offset, void* out, uint64_t len, std::string* err) {
    Impl& s = *impl_;
    if (s.failed.load(std::memory_order_acquire)) {
        std::string why;
        {
            std::lock_guard<std::mutex> lk(s.mu);
            why = s.error.empty() ? "the data is incomplete" : s.error;
        }
        if (err) *err = "cannot read " + s.file.path + " from " + s.package + ": " + why;
        return false;
    }
    if (offset > s.file.size || len > s.file.size - offset) {
        if (err) *err = "read outside " + s.file.path;
        return false;
    }
    if (len == 0) return true;

    if (!s.file.compressed) {
        const auto stored_fail = [&](const std::string& why) {
            {
                std::lock_guard<std::mutex> lk(s.mu);
                if (s.error.empty()) s.error = why;
            }
            s.failed.store(true, std::memory_order_release);
            if (err) *err = "cannot read " + s.file.path + " from " + s.package + ": " + why;
            return false;
        };
        nxrt::platform::File* f = nxrt::platform::file_open(s.package.c_str(), false);
        if (!f) return stored_fail("cannot open the package file");
        size_t got = 0;
        const bool ok = nxrt::platform::file_read_at(f, static_cast<int64_t>(s.file.offset + offset), out, static_cast<size_t>(len), &got);
        nxrt::platform::file_close(f);
        if (!ok || got != len) return stored_fail("short read of the stored member");
        s.decoded.store(s.file.size, std::memory_order_release);
        return true;
    }

    const auto fail_read = [&]() {
        if (err) {
            std::string why;
            {
                std::lock_guard<std::mutex> lk(s.mu);
                why = s.error.empty() ? "the compressed data is incomplete" : s.error;
            }
            *err = "cannot decompress " + s.file.path + " from " + s.package + ": " + why;
        }
        return false;
    };
    if (s.failed.load(std::memory_order_acquire)) return fail_read();
    const uint64_t target = offset + len;
    const uint64_t prev_end = s.last_read_end.load(std::memory_order_relaxed);
    const uint64_t run = offset == prev_end ? s.sequential_bytes.load(std::memory_order_relaxed) + len : 0;
    s.last_read_end.store(target, std::memory_order_relaxed);
    s.sequential_bytes.store(run, std::memory_order_relaxed);
    const bool large_blocks = run >= kSequentialRun;
    if (s.decoded.load(std::memory_order_acquire) < target && !s.decode_to(target, large_blocks)) return fail_read();
    if (s.failed.load(std::memory_order_acquire)) return fail_read();
    if (s.spills()) {
        size_t got = 0;
        if (!nxrt::platform::file_read_at(s.spill, static_cast<int64_t>(offset), out, static_cast<size_t>(len), &got) || got != len) {
            s.fail("cannot read the temporary copy of the packed member");
            if (err) *err = "cannot read the temporary copy of " + s.file.path;
            return false;
        }
        return true;
    }
    uint64_t pos = offset, left = len;
    uint8_t* dst = static_cast<uint8_t*>(out);
    while (left > 0) {
        const uint8_t* base = nullptr;
        uint64_t block_start = 0, block_len = 0;
        {
            std::lock_guard<std::mutex> lk(s.mu);
            if (const Impl::Block* b = s.block_at_locked(pos)) {
                base = b->data.get();
                block_start = b->start;
                block_len = b->len;
            }
        }
        if (!base) {
            if (err) *err = "decoded data is missing for " + s.file.path;
            return false;
        }
        const uint64_t in_block = pos - block_start;
        const uint64_t n = std::min<uint64_t>(left, block_len - in_block);
        std::memcpy(dst, base + in_block, static_cast<size_t>(n));
        dst += n;
        pos += n;
        left -= n;
    }
    return true;
}

bool read_file(const std::string& path, const File& file, std::vector<uint8_t>& out, std::string* err) {
    out.clear();
    if (file.size > static_cast<uint64_t>(SIZE_MAX)) return fail(err, file.path + " is too large for this host");
    out.resize(static_cast<size_t>(file.size));
    if (file.size == 0) return true;
    Stream stream(path, file, Stream::Options{UINT64_MAX, {}});
    if (!stream.read(0, out.data(), file.size, err)) {
        out.clear();
        return false;
    }
    return true;
}

}  // namespace nxrt::nup
