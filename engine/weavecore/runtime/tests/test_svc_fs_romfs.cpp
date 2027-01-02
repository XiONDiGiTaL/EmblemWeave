// SPDX-License-Identifier: GPL-3.0-or-later
// RomFS image builder (services/fs_romfs). The images are checked by a small parser written in this file from the RomFS layout
// (header, directory and file entries with their child and sibling chains, the two hash tables), not by the builder's own code.
// Only the public RomfsImage interface is used. Host trees are created under the temp directory and removed at the end.
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include "test_win32.h"
#include <winioctl.h>

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <system_error>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include <zstd.h>

#include "../src/services/fs_romfs.h"
#include "../src/services/packed_cache.h"
#include "nup_test_util.h"
#include "nxrt/config.h"
#include "nxrt/nup.h"
#include "nxrt/log.h"
#include "nxrt/services.h"
#include "nxrt/services_api.h"
#include "test_framework.h"

NXTEST_GROUP(svc_fs_romfs)

namespace {

using nxrt::services::fs::PackedCache;
using nxrt::services::fs::RomfsEdits;
using nxrt::services::fs::RomfsImage;
using nxrt::services::fs::RomfsOverlay;
constexpr uint32_t kNone = 0xFFFFFFFFu;

// One entry of a host test tree. `path` is an image path ("/dir/name").
struct Item {
    std::string path;
    bool is_dir = false;
    std::vector<uint8_t> data;
};

std::vector<uint8_t> pattern(size_t n, uint32_t seed) {
    std::vector<uint8_t> v(n);
    for (size_t i = 0; i < n; i++) v[i] = static_cast<uint8_t>(i * 131u + seed * 17u + (i >> 9) * 7u);
    return v;
}

std::vector<std::string> split(const std::string& p) {
    std::vector<std::string> out;
    std::string cur;
    for (char c : p) {
        if (c == '/') {
            if (!cur.empty()) out.push_back(cur);
            cur.clear();
        } else {
            cur.push_back(c);
        }
    }
    if (!cur.empty()) out.push_back(cur);
    return out;
}

std::filesystem::path u8path(const std::string& s) {
    return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(s.data()), s.size()));
}

std::string utf8(const std::filesystem::path& p) {
    const std::u8string u = p.u8string();
    return std::string(reinterpret_cast<const char*>(u.data()), u.size());
}

// Host paths of 240 characters or more get the extended-length prefix.
std::filesystem::path long_path(const std::filesystem::path& p) {
    const std::wstring w = p.wstring();
    if (w.size() < 240 || w.compare(0, 4, L"\\\\?\\") == 0) return p;
    if (w.compare(0, 2, L"\\\\") == 0) return std::filesystem::path(L"\\\\?\\UNC\\" + w.substr(2));
    return std::filesystem::path(L"\\\\?\\" + w);
}

// The temp folder for one test, always in extended-length form so that 255-character names fit.
struct TempTree {
    std::filesystem::path root;
    TempTree() {
        static std::atomic<unsigned> seq{0};
        std::error_code ec;
        std::wstring base = std::filesystem::temp_directory_path(ec).wstring();
        while (!base.empty() && base.back() == L'\\') base.pop_back();   // the temp path ends with a separator
        root = std::filesystem::path(L"\\\\?\\" + base + L"\\nxrt_romfs_" + std::to_wstring(GetCurrentProcessId()) + L"_" +
                                     std::to_wstring(seq++));
        std::filesystem::create_directories(root, ec);
    }
    ~TempTree() {
        std::error_code ec;
        std::filesystem::remove_all(root, ec);
    }
};

std::filesystem::path join(const std::filesystem::path& root, const std::string& image_path) {
    std::filesystem::path p = root;
    for (const std::string& c : split(image_path)) p /= u8path(c);
    return long_path(p);
}

void write_host(const std::filesystem::path& root, const std::vector<Item>& items) {
    for (const Item& it : items) {
        const std::filesystem::path p = join(root, it.path);
        if (it.is_dir) {
            std::error_code ec;
            std::filesystem::create_directories(p, ec);
            CHECK_MSG(!ec, it.path);
            continue;
        }
        std::error_code ec;
        std::filesystem::create_directories(p.parent_path(), ec);
        std::ofstream f(p, std::ios::binary | std::ios::trunc);
        f.write(reinterpret_cast<const char*>(it.data.data()), static_cast<std::streamsize>(it.data.size()));
        CHECK_MSG(f.good(), it.path);
    }
}

bool build_from(const std::filesystem::path& dir, RomfsImage& img) {
    std::string err;
    const bool ok = img.build(utf8(dir), &err);
    CHECK_MSG(ok, err);
    return ok;
}

// Names that exercise the tables: a 1-byte name, UTF-8, a 255-byte name, nested folders, an empty folder, and 200 names in one
// folder (more entries than buckets' worth of collisions).
std::vector<Item> nested_tree() {
    std::vector<Item> v;
    v.push_back({"/empty_dir", true, {}});
    v.push_back({"/readme.txt", false, pattern(0, 1)});
    v.push_back({"/caf\xC3\xA9" ".bin", false, pattern(300, 2)});
    v.push_back({"/x", false, pattern(1, 3)});
    v.push_back({"/" + std::string(251, 'q') + ".bin", false, pattern(5000, 4)});
    v.push_back({"/B.bin", false, pattern(17, 5)});
    v.push_back({"/a.bin", false, pattern(33, 6)});
    v.push_back({"/dir_a/sub/deep/leaf.dat", false, pattern(4100, 7)});
    v.push_back({"/dir_a/sub/0.bin", false, pattern(16, 8)});
    v.push_back({"/dir_a/sub/1.bin", false, pattern(1, 9)});
    v.push_back({"/dir_a/sub/emptydir", true, {}});
    for (int i = 0; i < 200; i++) {
        char b[40];
        std::snprintf(b, sizeof b, "/many/f%03d.bin", i);
        v.push_back({b, false, pattern(static_cast<size_t>((i * 37) % 700), 10u + static_cast<uint32_t>(i))});
    }
    return v;
}

// Hash of a name under a directory entry (Switchbrew RomFS: parent ^ 123456789, then per byte rotate right 5 and xor the byte).
uint32_t oracle_hash(uint32_t parent, const std::string& name) {
    uint32_t h = parent ^ 123456789u;
    for (unsigned char c : name) {
        h = (h >> 5) | (h << 27);
        h ^= c;
    }
    return h;
}

// Bucket count rule: 3 below 3 entries, n|1 below 19, else the first value from n not divisible by 2,3,5,7,11,13 or 17.
uint64_t oracle_buckets(uint64_t n) {
    if (n < 3) return 3;
    if (n < 19) return n | 1;
    uint64_t c = n;
    while (c % 2 == 0 || c % 3 == 0 || c % 5 == 0 || c % 7 == 0 || c % 11 == 0 || c % 13 == 0 || c % 17 == 0) c++;
    return c;
}

uint64_t pad4(uint64_t n) { return (n + 3) & ~uint64_t{3}; }

struct Extent {
    std::string path;
    uint64_t offset = 0;   // image offset of the data
    uint64_t size = 0;
};

// The parser. Header: ten u64 (header size 0x50, dir hash ofs/size, dir table ofs/size, file hash ofs/size, file table ofs/size,
// file partition ofs). Directory entry: parent, sibling, child, file, next-in-bucket (u32 each), name length (u32), name padded to 4.
// File entry: parent, sibling (u32), data offset and data size (u64), next-in-bucket (u32), name length (u32), name padded to 4.
// Offsets inside the tables are entry offsets from the table start. 0xFFFFFFFF means none. The root is the entry at offset 0.
class Oracle {
public:
    explicit Oracle(const RomfsImage& img) : img_(img) {}

    bool load() {
        size_ = img_.size();
        uint8_t h[0x50];
        if (size_ < 0x50 || !img_.read(0, h, sizeof h)) return false;
        for (int i = 0; i < 10; i++) hdr_[i] = le(h + 8 * i, 8);
        if (hdr_[0] != 0x50 || hdr_[9] != 0x200 || hdr_[1] > size_) return false;
        meta_.resize(static_cast<size_t>(size_ - hdr_[1]));
        return meta_.empty() || img_.read(hdr_[1], meta_.data(), meta_.size());
    }

    uint64_t hdr(int i) const { return hdr_[i]; }
    uint64_t image_size() const { return size_; }
    bool bad() const { return bad_; }

    // Layout facts from the header alone: alignment, contiguity, table sizes against the entry counts.
    void check_layout(uint64_t dirs, uint64_t files) {
        CHECK_EQ(hdr_[0], 0x50ull);
        CHECK_EQ(hdr_[9], 0x200ull);
        for (int i = 1; i <= 8; i++) CHECK_MSG(hdr_[i] % 4 == 0, "table field not 4-byte aligned");
        CHECK_EQ(hdr_[1] + hdr_[2], hdr_[3]);
        CHECK_EQ(hdr_[3] + hdr_[4], hdr_[5]);
        CHECK_EQ(hdr_[5] + hdr_[6], hdr_[7]);
        CHECK_EQ(hdr_[7] + hdr_[8], size_);
        CHECK_EQ(hdr_[2] / 4, oracle_buckets(dirs));
        CHECK_EQ(hdr_[6] / 4, oracle_buckets(files));
    }

    // Walks the child and sibling chains from the root: every reachable entry once, every link confirmed through the hash tables.
    bool walk(std::vector<Extent>& files, std::vector<std::string>& dirs) {
        WalkState w;
        w.dir_bytes = 0x18;
        walk_dir(0, "", w, 0);
        if (bad_) return false;
        if (w.dir_bytes != hdr_[4] || w.file_bytes != hdr_[8]) {
            CHECK_MSG(false, "entry bytes reached by the walk differ from the table sizes");
            return false;
        }
        files = std::move(w.files);
        dirs = std::move(w.dirs);
        return true;
    }

    // Entry of directory `name` under `parent`, found through the directory hash table. kNone when absent.
    uint32_t find_dir(uint32_t parent, const std::string& name) {
        const uint64_t buckets = hdr_[2] / 4;
        if (buckets == 0) {
            bad_ = true;
            return kNone;
        }
        uint32_t e = u32(hdr_[1] + 4 * (oracle_hash(parent, name) % buckets));
        for (uint64_t steps = 0; e != kNone && steps <= hdr_[4]; steps++) {
            if (dparent(e) == parent && dname(e) == name) return e;
            e = dnext(e);
        }
        return kNone;
    }

    // Entry of file `name` under directory entry `parent`, through the file hash table.
    uint32_t find_file(uint32_t parent, const std::string& name) {
        const uint64_t buckets = hdr_[6] / 4;
        if (buckets == 0) {
            bad_ = true;
            return kNone;
        }
        uint32_t e = u32(hdr_[5] + 4 * (oracle_hash(parent, name) % buckets));
        for (uint64_t steps = 0; e != kNone && steps <= hdr_[8]; steps++) {
            if (fparent(e) == parent && fname(e) == name) return e;
            e = fnext(e);
        }
        return kNone;
    }

    // Directory entry for an image path ("/" is the root). kNone when absent.
    uint32_t resolve_dir(const std::string& path) {
        uint32_t cur = 0;
        for (const std::string& c : split(path)) {
            cur = find_dir(cur, c);
            if (cur == kNone) return kNone;
        }
        return cur;
    }

    // Image path to (offset, size), through the hash tables. False when absent.
    bool resolve_file(const std::string& path, uint64_t* offset, uint64_t* size) {
        std::vector<std::string> parts = split(path);
        if (parts.empty()) return false;
        std::string leaf = parts.back();
        parts.pop_back();
        std::string dir_path;
        for (const std::string& p : parts) dir_path += "/" + p;
        const uint32_t d = resolve_dir(dir_path.empty() ? "/" : dir_path);
        if (d == kNone) return false;
        const uint32_t f = find_file(d, leaf);
        if (f == kNone) return false;
        *offset = hdr_[9] + fdata(f);
        *size = fsize(f);
        return true;
    }

    // Longest chain in the file hash table.
    uint64_t max_file_chain() {
        uint64_t best = 0;
        const uint64_t buckets = hdr_[6] / 4;
        for (uint64_t b = 0; b < buckets && !bad_; b++) {
            uint64_t n = 0;
            for (uint32_t e = u32(hdr_[5] + 4 * b); e != kNone && n <= hdr_[8]; e = fnext(e)) n++;
            best = std::max(best, n);
        }
        return best;
    }

private:
    struct WalkState {
        std::set<uint32_t> seen_dirs, seen_files;
        uint64_t dir_bytes = 0, file_bytes = 0;
        std::vector<Extent> files;
        std::vector<std::string> dirs;
    };

    void walk_dir(uint32_t dir, const std::string& prefix, WalkState& w, int depth) {
        if (bad_) return;
        if (depth > 200 || !w.seen_dirs.insert(dir).second) {
            bad_ = true;
            return;
        }
        w.dirs.push_back(prefix.empty() ? std::string("/") : prefix);
        for (uint32_t c = dchild(dir); c != kNone && !bad_; c = dsibling(c)) {
            const std::string name = dname(c);
            w.dir_bytes += 0x18 + pad4(name.size());
            if (dparent(c) != dir || find_dir(dir, name) != c) {
                bad_ = true;
                return;
            }
            walk_dir(c, prefix + "/" + name, w, depth + 1);
        }
        for (uint32_t f = dfile(dir); f != kNone && !bad_; f = fsibling(f)) {
            const std::string name = fname(f);
            w.file_bytes += 0x20 + pad4(name.size());
            if (fparent(f) != dir || find_file(dir, name) != f || !w.seen_files.insert(f).second) {
                bad_ = true;
                return;
            }
            w.files.push_back({prefix + "/" + name, hdr_[9] + fdata(f), fsize(f)});
        }
    }

    static uint64_t le(const uint8_t* p, int n) {
        uint64_t v = 0;
        for (int i = n - 1; i >= 0; i--) v = (v << 8) | p[i];
        return v;
    }
    uint64_t get(uint64_t at, int n) {
        if (at < hdr_[1] || at + static_cast<uint64_t>(n) > size_) {
            bad_ = true;
            return 0;
        }
        return le(meta_.data() + (at - hdr_[1]), n);
    }
    uint32_t u32(uint64_t at) { return static_cast<uint32_t>(get(at, 4)); }
    std::string name_at(uint64_t at, uint64_t n) {
        if (at < hdr_[1] || at + n > size_) {
            bad_ = true;
            return {};
        }
        return std::string(reinterpret_cast<const char*>(meta_.data() + (at - hdr_[1])), static_cast<size_t>(n));
    }

    uint32_t dparent(uint32_t e) { return u32(hdr_[3] + e); }
    uint32_t dsibling(uint32_t e) { return u32(hdr_[3] + e + 4); }
    uint32_t dchild(uint32_t e) { return u32(hdr_[3] + e + 8); }
    uint32_t dfile(uint32_t e) { return u32(hdr_[3] + e + 12); }
    uint32_t dnext(uint32_t e) { return u32(hdr_[3] + e + 16); }
    std::string dname(uint32_t e) { return name_at(hdr_[3] + e + 24, u32(hdr_[3] + e + 20)); }

    uint32_t fparent(uint32_t e) { return u32(hdr_[7] + e); }
    uint32_t fsibling(uint32_t e) { return u32(hdr_[7] + e + 4); }
    uint64_t fdata(uint32_t e) { return get(hdr_[7] + e + 8, 8); }
    uint64_t fsize(uint32_t e) { return get(hdr_[7] + e + 16, 8); }
    uint32_t fnext(uint32_t e) { return u32(hdr_[7] + e + 24); }
    std::string fname(uint32_t e) { return name_at(hdr_[7] + e + 32, u32(hdr_[7] + e + 28)); }

    const RomfsImage& img_;
    uint64_t size_ = 0;
    uint64_t hdr_[10] = {};
    std::vector<uint8_t> meta_;   // image bytes from dir_hash_table_ofs to the end
    bool bad_ = false;
};

// Full check of an image against the host tree it was built from: the walk, the hash lookups, the header, the data.
void check_tree(RomfsImage& img, const std::vector<Item>& items) {
    Oracle o(img);
    if (!o.load()) {
        CHECK_MSG(false, "image metadata unreadable");
        return;
    }
    std::vector<Extent> found;
    std::vector<std::string> dirs;
    if (!o.walk(found, dirs)) {
        CHECK_MSG(false, "tables inconsistent");
        return;
    }
    o.check_layout(dirs.size(), found.size());

    std::map<std::string, const Item*> want_files;
    std::set<std::string> want_dirs{"/"};
    for (const Item& it : items) {
        // every folder on the way to an entry is a directory entry; an explicit folder is one too
        const std::vector<std::string> parts = split(it.path);
        const size_t folders = it.is_dir ? parts.size() : parts.size() - 1;
        std::string acc;
        for (size_t i = 0; i < folders; i++) {
            acc += "/" + parts[i];
            want_dirs.insert(acc);
        }
        if (!it.is_dir) want_files[it.path] = &it;
    }
    CHECK_EQ(found.size(), want_files.size());
    CHECK_EQ(dirs.size(), want_dirs.size());
    for (const std::string& d : dirs) CHECK_MSG(want_dirs.count(d) == 1, d);

    for (const auto& [path, item] : want_files) {
        uint64_t off = 0, sz = 0;
        CHECK_MSG(o.resolve_file(path, &off, &sz), path);
        CHECK_EQ(sz, item->data.size());
        uint64_t iofs = 0, isz = 0;
        CHECK_MSG(img.file_extent(path, &iofs, &isz), path);
        CHECK_EQ(iofs, off);
        CHECK_EQ(isz, sz);
        CHECK_MSG(off >= 0x200 && (off - 0x200) % 16 == 0, path);
        CHECK_MSG(off + sz <= o.hdr(1), path);
        std::vector<uint8_t> got(static_cast<size_t>(sz));
        CHECK_MSG(sz == 0 || img.read(off, got.data(), got.size()), path);
        CHECK_MSG(got == item->data, path);
    }
    for (const Extent& e : found) CHECK_MSG(want_files.count(e.path) == 1, e.path);
}

std::vector<uint8_t> read_all(RomfsImage& img) {
    std::vector<uint8_t> v(static_cast<size_t>(img.size()));
    if (!v.empty()) CHECK(img.read(0, v.data(), v.size()));
    return v;
}

}  // namespace

NXTEST(romfs_empty_folder) {
    TempTree t;
    const auto dir = t.root / "empty";
    std::error_code ec;
    std::filesystem::create_directories(dir, ec);
    RomfsImage img;
    REQUIRE(build_from(dir, img));
    CHECK(img.built());
    // header 0x50 padded to 0x200, one bucket group of 3 for the directories and 3 for the files, one 0x18-byte root entry
    CHECK_EQ(img.size(), 0x230ull);
    CHECK_EQ(img.stats().files, 0u);
    CHECK_EQ(img.stats().dirs, 1u);
    CHECK_EQ(img.stats().data_bytes, 0ull);
    CHECK_EQ(img.stats().data_offset, 0x200ull);
    Oracle o(img);
    REQUIRE(o.load());
    std::vector<Extent> files;
    std::vector<std::string> dirs;
    REQUIRE(o.walk(files, dirs));
    CHECK_EQ(files.size(), 0u);
    CHECK_EQ(dirs.size(), 1u);
    CHECK_EQ(o.find_dir(0, ""), 0u);
    o.check_layout(1, 0);
    CHECK_EQ(o.resolve_dir("/"), 0u);
}

NXTEST(romfs_macos_metadata_ignored) {
    TempTree t;
    const std::vector<Item> items = {
        {"/game.bin", false, pattern(64, 1)},
        {"/.DS_Store", false, pattern(32, 2)},
        {"/._game.bin", false, pattern(16, 3)},
        {"/dir", true, {}},
        {"/dir/.ds_store", false, pattern(8, 4)},
        {"/dir/data.bin", false, pattern(20, 5)},
        {"/dir/._data.bin", false, pattern(4, 6)},
    };
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    CHECK_EQ(img.stats().files, 2u);
    CHECK_EQ(img.stats().dirs, 2u);
    uint64_t off = 0, sz = 0;
    CHECK(img.file_extent("/game.bin", &off, &sz));
    CHECK(img.file_extent("/dir/data.bin", &off, &sz));
    CHECK(!img.file_extent("/.DS_Store", &off, &sz));
    CHECK(!img.file_extent("/._game.bin", &off, &sz));
    CHECK(!img.file_extent("/dir/.ds_store", &off, &sz));
    CHECK(!img.file_extent("/dir/._data.bin", &off, &sz));
}

NXTEST(romfs_missing_folder_is_error) {
    TempTree t;
    RomfsImage img;
    std::string err;
    CHECK(!img.build(utf8(t.root / "does_not_exist"), &err));
    CHECK(!img.built());
    CHECK(!err.empty());
    // a file is not a folder
    std::vector<Item> one{{"/f.bin", false, pattern(4, 1)}};
    write_host(t.root, one);
    CHECK(!img.build(utf8(t.root / "f.bin"), &err));
    CHECK(!img.built());
}

NXTEST(romfs_nested_tree_every_file_found) {
    TempTree t;
    const std::vector<Item> items = nested_tree();
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    CHECK(img.built());
    CHECK_EQ(img.stats().files, 6u + 3u + 200u);
    CHECK_EQ(img.stats().dirs, 7u);   // root, empty_dir, dir_a, dir_a/sub, dir_a/sub/deep, dir_a/sub/emptydir, many
    check_tree(img, items);
    // the 200 names in /many share buckets of the file hash table
    Oracle o(img);
    REQUIRE(o.load());
    CHECK(o.max_file_chain() >= 2);
}

NXTEST(romfs_header_fields_consistent) {
    // three shapes: the empty root, one file of odd size, and a tree whose data ends before the padding to 4
    {
        TempTree t;
        std::error_code ec;
        std::filesystem::create_directories(t.root / "e", ec);
        RomfsImage img;
        REQUIRE(build_from(t.root / "e", img));
        Oracle o(img);
        REQUIRE(o.load());
        o.check_layout(1, 0);
    }
    {
        TempTree t;
        std::vector<Item> items{{"/one.bin", false, pattern(7, 3)}};
        write_host(t.root, items);
        RomfsImage img;
        REQUIRE(build_from(t.root, img));
        Oracle o(img);
        REQUIRE(o.load());
        o.check_layout(1, 1);
        uint64_t off = 0, sz = 0;
        CHECK(img.file_extent("/one.bin", &off, &sz));
        CHECK_EQ(off, 0x200ull);
        CHECK_EQ(sz, 7ull);
        check_tree(img, items);
    }
    {
        TempTree t;
        const std::vector<Item> items = nested_tree();
        write_host(t.root, items);
        RomfsImage img;
        REQUIRE(build_from(t.root, img));
        Oracle o(img);
        REQUIRE(o.load());
        std::vector<Extent> files;
        std::vector<std::string> dirs;
        REQUIRE(o.walk(files, dirs));
        o.check_layout(dirs.size(), files.size());
        check_tree(img, items);
    }
}

NXTEST(romfs_odd_piece_reads_equal_whole) {
    TempTree t;
    const std::vector<Item> items = nested_tree();
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    const uint64_t n = img.size();
    REQUIRE(n > 0);
    const std::vector<uint8_t> whole = read_all(img);
    static const uint64_t steps[] = {1, 3, 7, 16, 33, 511, 1000, 4097, 9};
    std::vector<uint8_t> pieces(static_cast<size_t>(n));
    uint64_t at = 0;
    size_t k = 0;
    while (at < n) {
        const uint64_t len = std::min<uint64_t>(steps[k++ % 9], n - at);
        REQUIRE(img.read(at, pieces.data() + at, len));
        at += len;
    }
    CHECK(pieces == whole);
    check_tree(img, items);
}

NXTEST(romfs_read_past_end_fails) {
    TempTree t;
    const std::vector<Item> items = nested_tree();
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    const uint64_t n = img.size();
    uint8_t b[16] = {};
    CHECK(img.read(n - 1, b, 1));
    CHECK(!img.read(n, b, 1));
    CHECK(!img.read(n - 1, b, 2));
    CHECK(!img.read(n + 5, b, 1));
    CHECK(!img.read(~uint64_t{0} - 2, b, 8));   // offset + len wraps
    RomfsImage never;
    CHECK(!never.read(0, b, 1));
}

NXTEST(romfs_read_spanning_areas) {
    TempTree t;
    const std::vector<Item> items = nested_tree();
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    const std::vector<uint8_t> whole = read_all(img);
    Oracle o(img);
    REQUIRE(o.load());
    std::vector<Extent> files;
    std::vector<std::string> dirs;
    REQUIRE(o.walk(files, dirs));
    std::sort(files.begin(), files.end(), [](const Extent& a, const Extent& b) { return a.offset < b.offset; });
    REQUIRE(files.size() >= 3);

    auto expect_span = [&](uint64_t at, uint64_t len) {
        std::vector<uint8_t> got(static_cast<size_t>(len), 0xEE);
        REQUIRE(img.read(at, got.data(), got.size()));
        CHECK(std::memcmp(got.data(), whole.data() + at, static_cast<size_t>(len)) == 0);
    };
    // header and the padding up to the first file
    expect_span(0x40, files.front().offset + 8 - 0x40);
    // end of one file, the alignment gap, start of the next: three bytes before the first end, five bytes into the next file
    bool gap_found = false;
    for (size_t i = 0; i + 1 < files.size() && !gap_found; i++) {
        const uint64_t end = files[i].offset + files[i].size;
        if (files[i].size >= 3 && files[i + 1].offset > end) {
            const uint64_t from = end - 3;
            expect_span(from, files[i + 1].offset + 5 - from);
            gap_found = true;
        }
    }
    CHECK(gap_found);
    // last file's data into the tables
    const Extent& last = files.back();
    expect_span(last.offset + last.size - 6, o.hdr(1) + 20 - (last.offset + last.size - 6));
    // the whole image in one read
    expect_span(0, img.size());
}

NXTEST(romfs_file_over_4gib) {
    TempTree t;
    const uint64_t kBig = 5ull << 30;
    const auto big = t.root / "a_big.bin";
    HANDLE h = CreateFileW(big.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h == INVALID_HANDLE_VALUE) {
        nxtest::skip("cannot create the 5 GiB test file");
        return;
    }
    // sparse, so that the 5 GiB take no disk space; without sparse support the test is skipped rather than filling the volume
    DWORD ret = 0;
    const bool sparse = DeviceIoControl(h, FSCTL_SET_SPARSE, nullptr, 0, nullptr, 0, &ret, nullptr) != 0;
    LARGE_INTEGER len{};
    len.QuadPart = static_cast<LONGLONG>(kBig);
    const bool sized = sparse && SetFilePointerEx(h, len, nullptr, FILE_BEGIN) && SetEndOfFile(h);
    if (!sized) {
        CloseHandle(h);
        nxtest::skip("the volume does not take a sparse 5 GiB file");
        return;
    }
    // markers around the 4 GiB point of the file: image offset 0x100000000 is file offset 0xFFFFFE00
    const std::vector<uint8_t> marker = pattern(64, 99);
    LARGE_INTEGER at{};
    at.QuadPart = 0xFFFFFF00ll;
    DWORD wrote = 0;
    bool ok = SetFilePointerEx(h, at, nullptr, FILE_BEGIN) && WriteFile(h, marker.data(), 64, &wrote, nullptr) && wrote == 64;
    CloseHandle(h);
    CHECK(ok);
    const std::vector<uint8_t> after = pattern(4100, 5);
    {
        std::ofstream f(t.root / "z_after.bin", std::ios::binary);
        f.write(reinterpret_cast<const char*>(after.data()), static_cast<std::streamsize>(after.size()));
    }

    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    CHECK_EQ(img.stats().files, 2u);
    uint64_t zoff = 0, zsz = 0;
    REQUIRE(img.file_extent("/z_after.bin", &zoff, &zsz));
    CHECK(zoff > 0xFFFFFFFFull);
    CHECK_EQ(zoff, 0x200ull + kBig);
    CHECK_EQ(zsz, 4100ull);
    uint64_t boff = 0, bsz = 0;
    REQUIRE(img.file_extent("/a_big.bin", &boff, &bsz));
    CHECK_EQ(boff, 0x200ull);
    CHECK_EQ(bsz, kBig);

    // a read that crosses image offset 4 GiB, compared with the host file bytes at the same place
    std::ifstream host(big, std::ios::binary);
    REQUIRE(host.good());
    const uint64_t win_img = 0x100000000ull - 0x2000;
    std::vector<uint8_t> got(0x4000), want(0x4000);
    REQUIRE(img.read(win_img, got.data(), got.size()));
    host.seekg(static_cast<std::streamoff>(win_img - 0x200));
    host.read(reinterpret_cast<char*>(want.data()), static_cast<std::streamsize>(want.size()));
    CHECK(host.gcount() == static_cast<std::streamsize>(want.size()));
    CHECK(got == want);
    // the marker written just above 4 GiB lies inside that window
    CHECK(std::memcmp(got.data() + (0x100000100ull - win_img), marker.data(), marker.size()) == 0);

    // the end of the big file runs straight into the next file: 8 zero bytes, then the next file's data
    std::vector<uint8_t> seam(8 + after.size());
    REQUIRE(img.read(zoff - 8, seam.data(), seam.size()));
    CHECK(std::memcmp(seam.data() + 8, after.data(), after.size()) == 0);
    for (int i = 0; i < 8; i++) CHECK_EQ(seam[i], 0);
}

NXTEST(romfs_concurrent_reads_identical) {
    TempTree t;
    std::vector<Item> items;
    for (int i = 0; i < 40; i++) {
        char b[32];
        std::snprintf(b, sizeof b, "/part_%02d.bin", i);
        items.push_back({b, false, pattern(static_cast<size_t>((i * 5003) % 200000 + i), static_cast<uint32_t>(i))});
    }
    write_host(t.root, items);
    RomfsImage img;
    REQUIRE(build_from(t.root, img));
    const uint64_t n = img.size();
    const std::vector<uint8_t> ref = read_all(img);
    // 40 files against 16 cached handles: the cache has to evict while four readers run
    std::atomic<int> bad{0};
    auto worker = [&](uint32_t seed) {
        uint32_t x = seed * 2654435761u + 1;
        std::vector<uint8_t> buf;
        for (int r = 0; r < 300; r++) {
            x = x * 1103515245u + 12345u;
            const uint64_t off = static_cast<uint64_t>(x >> 3) % n;
            x = x * 1103515245u + 12345u;
            const uint64_t len = std::min<uint64_t>(1 + (x >> 4) % 70000u, n - off);
            buf.assign(static_cast<size_t>(len), 0);
            if (!img.read(off, buf.data(), len) || std::memcmp(buf.data(), ref.data() + off, static_cast<size_t>(len)) != 0) bad++;
        }
        // one full pass in pieces
        for (uint64_t off = 0; off < n; off += 4097) {
            const uint64_t len = std::min<uint64_t>(4097, n - off);
            buf.assign(static_cast<size_t>(len), 0);
            if (!img.read(off, buf.data(), len) || std::memcmp(buf.data(), ref.data() + off, static_cast<size_t>(len)) != 0) bad++;
        }
    };
    std::vector<std::thread> threads;
    for (uint32_t i = 0; i < 4; i++) threads.emplace_back(worker, i + 1);
    for (std::thread& th : threads) th.join();
    CHECK_EQ(bad.load(), 0);
}

// A minimal .nup (SPEC.md v1, written here by hand): one update package whose romfs holds /a.bin and /d/b.bin, stored raw or
// as one zstd frame each. The image built from the package must serve the same bytes as the files in both cases.
namespace {
std::vector<uint8_t> tiny_nup(const std::vector<uint8_t>& a, const std::vector<uint8_t>& b, uint8_t codec,
                             const std::string& a_name = "a.bin", const std::string& b_name = "b.bin") {
    auto put = [](std::vector<uint8_t>& v, size_t o, uint64_t x, int n) { for (int i = 0; i < n; i++) v[o + i] = static_cast<uint8_t>(x >> (8 * i)); };
    auto pack = [&](const std::vector<uint8_t>& src) {
        if (!codec) return src;
        std::vector<uint8_t> out(ZSTD_compressBound(src.size()));
        const size_t n = ZSTD_compress(out.data(), out.size(), src.data(), src.size(), 3);
        if (ZSTD_isError(n)) return std::vector<uint8_t>{};
        out.resize(n);
        return out;
    };
    const std::vector<uint8_t> sa = pack(a), sb = pack(b);
    const std::string pool = "romfsd" + a_name + b_name;          // romfs@0 d@5 a@6 b@6+a_name.size()
    const uint32_t a_off = 6, b_off = a_off + static_cast<uint32_t>(a_name.size());
    const size_t dirs = 3, files = 2, slots = 4;
    const size_t dir_at = 0x30 + 0x40, file_at = dir_at + 0x18 * dirs, child_at = file_at + 0x50 * files, pool_at = child_at + 4 * slots;
    const size_t toc_size = pool_at + pool.size(), blob = (0x80 + toc_size + 15) & ~size_t(15);
    const size_t a_at = blob, b_at = (a_at + sa.size() + 15) & ~size_t(15), total = b_at + sb.size();
    std::vector<uint8_t> v(total, 0);
    std::memcpy(v.data(), "NUP\x01", 4);
    put(v, 0x04, 0x80, 2); put(v, 0x06, 1, 2); put(v, 0x08, 0x80, 8); put(v, 0x10, toc_size, 8); put(v, 0x38, blob, 8);
    put(v, 0x40, total, 8); put(v, 0x48, 1, 4);
    const size_t t = 0x80;
    std::memcpy(v.data() + t, "TOC\x01", 4);
    put(v, t + 4, 1, 4); put(v, t + 8, dirs, 8); put(v, t + 0x10, files, 8); put(v, t + 0x18, pool_at, 8); put(v, t + 0x20, pool.size(), 8);
    put(v, t + 0x30 + 0x08, 0, 4); put(v, t + 0x30 + 0x0C, 0xFFFFFFFFu, 4); put(v, t + 0x30 + 0x10, 1, 4);   // root 0, no exefs, romfs 1
    put(v, t + 0x30 + 0x14, 655360, 4); v[t + 0x30 + 0x18] = 1;                                            // update
    const uint32_t dir_rec[3][4] = {{0, 0, 0, 1}, {0, 5, 1, 2}, {5, 1, 3, 1}};                             // name off, len, first, count
    for (size_t i = 0; i < dirs; i++) for (int k = 0; k < 4; k++) put(v, t + dir_at + 0x18 * i + 4 * k, dir_rec[i][k], 4);
    const uint64_t fr[2][5] = {{a_off, a_name.size(), a.size(), a_at, sa.size()}, {b_off, b_name.size(), b.size(), b_at, sb.size()}};
    for (size_t i = 0; i < files; i++) {
        const size_t r = t + file_at + 0x50 * i;
        put(v, r, fr[i][0], 4); put(v, r + 4, fr[i][1], 4); put(v, r + 8, fr[i][2], 8); put(v, r + 0x10, fr[i][3], 8); put(v, r + 0x18, fr[i][4], 8);
        v[r + 0x40] = codec;
    }
    const uint32_t kids[4] = {1, 3, 2, 4};                       // root: romfs; romfs: a, d; d: b (ids >= 3 are files)
    for (size_t i = 0; i < slots; i++) put(v, t + child_at + 4 * i, kids[i], 4);
    std::memcpy(v.data() + t + pool_at, pool.data(), pool.size());
    std::memcpy(v.data() + a_at, sa.data(), sa.size());
    std::memcpy(v.data() + b_at, sb.data(), sb.size());
    nup_test::set_toc_digest(v);
    return v;
}
}  // namespace

NXTEST(romfs_from_nup_package) {
    TempTree t;
    const std::vector<uint8_t> a = pattern(5000, 1), b = pattern(70000, 2);
    const auto path = t.root / "game.nup";
    for (uint8_t codec : {uint8_t(0), uint8_t(1)}) {
        const std::vector<uint8_t> bytes = tiny_nup(a, b, codec);
        { std::ofstream(path, std::ios::binary | std::ios::trunc).write(reinterpret_cast<const char*>(bytes.data()), bytes.size()); }
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(path), &err));
        CHECK_EQ(img.stats().files, 2u);
        CHECK_EQ(img.stats().dirs, 2u);
        for (const auto& [p, want] : {std::pair{std::string("/a.bin"), &a}, std::pair{std::string("/d/b.bin"), &b}}) {
            uint64_t off = 0, size = 0;
            REQUIRE(img.file_extent(p, &off, &size));
            CHECK_EQ(size, want->size());
            std::vector<uint8_t> got(size);
            REQUIRE(img.read(off, got.data(), size));
            CHECK(got == *want);
        }
        if (codec) {
            const auto st = img.stats();
            CHECK_EQ(st.packed_cache_files, 2u);
            CHECK_EQ(st.packed_cache_bytes, a.size() + b.size());
            CHECK_EQ(st.packed_cache_peak, a.size() + b.size());
            CHECK_EQ(st.packed_cache_evictions, 0u);
            CHECK_EQ(st.packed_cache_skipped, 0u);
            continue;   // the oracle parses the image's directory, not the package's compressed extents
        }
        Oracle o(img);
        REQUIRE(o.load());
        o.check_layout(2, 2);
    }
}

// An interrupted launcher overlay over a packed .nup must fall back to reading the package itself (including zstd entries), not stop
// the game or keep stale overlay files. Once the write is complete the overlay is used over the package again.
NXTEST(romfs_interrupted_overlay_leaves_packed_nup_usable) {
    TempTree pkg, overlay;
    const std::vector<uint8_t> a = pattern(5000, 1), b = pattern(70000, 2);
    const auto path = pkg.root / "game.nup";
    const std::vector<uint8_t> bytes = tiny_nup(a, b, 1);
    {
        std::ofstream f(path, std::ios::binary | std::ios::trunc);
        f.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
    }
    write_host(overlay.root, {{"/a.bin", false, pattern(11, 5)}, {"/d/b.bin", false, pattern(13, 6)}, {"/.source", false, {'k', 'e', 'y'}}});
    const std::vector<RomfsOverlay> overlays{{utf8(overlay.root), "", false}};

    RomfsImage img;
    std::string err;
    REQUIRE(img.build(utf8(path), &err, overlays));
    CHECK_EQ(img.stats().package_overlay_files, 0u);
    CHECK_EQ(img.stats().files, 2u);
    uint64_t off = 0, size = 0;
    for (const auto& [p, want] : {std::pair{std::string("/a.bin"), &a}, std::pair{std::string("/d/b.bin"), &b}}) {
        REQUIRE(img.file_extent(p, &off, &size));
        CHECK_EQ(size, want->size());
        std::vector<uint8_t> got(size);
        REQUIRE(img.read(off, got.data(), size));
        CHECK(got == *want);
    }

    write_host(overlay.root, {{"/.written", false, {'k', 'e', 'y'}}});
    RomfsImage complete;
    REQUIRE(complete.build(utf8(path), &err, overlays));
    CHECK_EQ(complete.stats().package_overlay_files, 2u);
    REQUIRE(complete.file_extent("/a.bin", &off, &size));
    CHECK_EQ(size, uint64_t{11});
    std::vector<uint8_t> got(size);
    REQUIRE(complete.read(off, got.data(), size));
    CHECK(got == pattern(11, 5));
}

// The .nup cache is bounded: it evicts the least recently used entry instead of clearing every entry, and an entry over the per-file
// cap is served but not retained. The tiny limits make the policy visible without allocating a gigabyte-sized fixture.
NXTEST(packed_cache_evicts_lru_and_skips_oversize_entries) {
    PackedCache cache(12, 4);
    auto bytes = [](size_t) {
        return std::make_shared<nxrt::nup::Stream>("", nxrt::nup::File{}, nxrt::nup::Stream::Options{});
    };
    auto add = [&](uint32_t idx, const std::shared_ptr<nxrt::nup::Stream>& stream) {
        CHECK(cache.insert_pinned(idx, stream, 0));
        cache.release(idx, stream.get(), 4);
    };
    auto present = [&](uint32_t idx) {
        auto stream = cache.pin(idx);
        if (!stream) return false;
        cache.release(idx, stream.get(), 4);
        return true;
    };
    auto a = bytes(4), b = bytes(4), c = bytes(4), d = bytes(4);
    add(1, a);
    add(2, b);
    add(3, c);
    auto st = cache.stats();
    CHECK_EQ(st.entries, 3u);
    CHECK_EQ(st.bytes, 12u);
    CHECK_EQ(st.peak, 12u);
    CHECK_EQ(st.evictions, 0u);

    // Reading 1 makes it the most recently used entry, so adding 4 evicts 2, not 1.
    CHECK(present(1));
    add(4, d);
    st = cache.stats();
    CHECK_EQ(st.entries, 3u);
    CHECK_EQ(st.bytes, 12u);
    CHECK_EQ(st.evictions, 1u);
    CHECK(present(1));
    CHECK(!present(2));
    CHECK(present(3));
    CHECK(present(4));

    // A file larger than the per-file cap is not retained, even when the budget has room, and counting it as skipped leaves the
    // retained entries alone.
    auto big = bytes(5);
    CHECK(!cache.insert_pinned(5, big, 5));
    cache.note_skipped();
    st = cache.stats();
    CHECK_EQ(st.entries, 3u);
    CHECK_EQ(st.bytes, 12u);
    CHECK_EQ(st.skipped, 1u);
    CHECK_EQ(st.peak, 16u);   // adding the fourth pinned entry peaked at 16 before LRU eviction brought it back to 12
    CHECK(!present(5));

    // A failed read removes the entry without recording an eviction.
    cache.remove(3, c.get());
    st = cache.stats();
    CHECK_EQ(st.entries, 2u);
    CHECK_EQ(st.bytes, 8u);
    CHECK_EQ(st.evictions, 1u);

    // Large decodes wait on two permits at a time; clear resets the accounting.
    CHECK(cache.acquire_large_decode());
    CHECK(cache.acquire_large_decode());
    cache.release_large_decode();
    cache.release_large_decode();
    st = cache.stats();
    CHECK_EQ(st.large_decode_waits, 2u);
    cache.clear();
    st = cache.stats();
    CHECK_EQ(st.entries, 0u);
    CHECK_EQ(st.bytes, 0u);
    CHECK_EQ(st.peak, 0u);
    CHECK_EQ(st.evictions, 0u);
    CHECK_EQ(st.skipped, 0u);
}

// A packed audio entry is named `audio.elf.zst` in the real packages. The extension is not special to the reader, but this checks its
// first small read through RomfsImage charges only the decoded blocks, then the retained/peak byte accounting after a full read.
NXTEST(romfs_packed_elf_zst_cache_peak) {
    TempTree t;
    const std::vector<uint8_t> audio = pattern(4u << 20, 31), tail = pattern(1000, 32);
    const auto path = t.root / "audio.nup";
    const std::vector<uint8_t> bytes = tiny_nup(audio, tail, 1, "audio.elf.zst", "b.bin");
    { std::ofstream(path, std::ios::binary | std::ios::trunc).write(reinterpret_cast<const char*>(bytes.data()), bytes.size()); }
    RomfsImage img;
    std::string err;
    REQUIRE(img.build(utf8(path), &err));
    uint64_t off = 0, size = 0;
    REQUIRE(img.file_extent("/audio.elf.zst", &off, &size));
    CHECK_EQ(size, audio.size());
    std::vector<uint8_t> head(4096);
    REQUIRE(img.read(off, head.data(), head.size()));
    CHECK(std::memcmp(head.data(), audio.data(), head.size()) == 0);
    auto st = img.stats();
    CHECK_EQ(st.packed_cache_files, 1u);
    CHECK(st.packed_cache_bytes > head.size());
    CHECK(st.packed_cache_bytes < audio.size());
    CHECK(st.packed_cache_peak < audio.size());
    std::vector<uint8_t> got(size);
    REQUIRE(img.read(off, got.data(), size));
    CHECK(got == audio);
    st = img.stats();
    CHECK_EQ(st.packed_cache_files, 1u);
    CHECK_EQ(st.packed_cache_bytes, audio.size());
    CHECK_EQ(st.packed_cache_peak, audio.size());
}

// The cache grows entries by the bytes their reads actually decode, and eviction skips an entry another reader has pinned.
NXTEST(packed_cache_tracks_actual_bytes_and_pins_active_readers) {
    PackedCache cache(8, 8);
    auto stream = []() {
        return std::make_shared<nxrt::nup::Stream>("", nxrt::nup::File{}, nxrt::nup::Stream::Options{});
    };
    auto a = stream(), b = stream(), c = stream();
    CHECK(cache.insert_pinned(1, a, 0));
    auto st = cache.stats();
    CHECK_EQ(st.entries, 1u);
    CHECK_EQ(st.bytes, 0u);
    // A second pin stands in for a concurrent reader still using entry 1.
    CHECK(cache.pin(1) == a);
    cache.release(1, a.get(), 4);
    st = cache.stats();
    CHECK_EQ(st.bytes, 4u);
    CHECK_EQ(st.peak, 4u);
    CHECK(cache.insert_pinned(2, b, 0));
    cache.release(2, b.get(), 4);
    CHECK(cache.insert_pinned(3, c, 0));
    cache.release(3, c.get(), 4);
    // Budget 8 is exceeded by three entries of 4: the least recently used unpinned entry (2) is evicted, while pinned 1 stays.
    st = cache.stats();
    CHECK_EQ(st.entries, 2u);
    CHECK_EQ(st.bytes, 8u);
    CHECK_EQ(st.evictions, 1u);
    auto present = [&](uint32_t idx) {
        auto stream = cache.pin(idx);
        if (!stream) return false;
        cache.release(idx, stream.get(), 4);
        return true;
    };
    CHECK(present(1));
    CHECK(!present(2));
    CHECK(present(3));
    // Releasing the last pin with the same byte count leaves the accounting unchanged.
    cache.release(1, a.get(), 4);
    st = cache.stats();
    CHECK_EQ(st.entries, 2u);
    CHECK_EQ(st.bytes, 8u);
    // A failed read removes the entry without recording an eviction.
    cache.remove(3, c.get());
    st = cache.stats();
    CHECK_EQ(st.entries, 1u);
    CHECK_EQ(st.bytes, 4u);
    CHECK_EQ(st.evictions, 1u);
}

// #39: the launcher writes the originals of zstd-packed .nup files into its package overlay, below installed mods. A mod that
// replaces one of those files must be served from the mod after both overlays have been merged, not from the package. Build the
// image through the same config-driven path the game uses, so the package-overlay/mod order is part of what this covers.
NXTEST(romfs_nup_overlay_replaces_packed_file) {
    TempTree t, package_overlay, mods;
    const auto path = t.root / "game.nup";
    const std::vector<uint8_t> a = pattern(5000, 1), b = pattern(70000, 2);
    const std::vector<uint8_t> package_a = pattern(11, 3), package_b = pattern(11, 4), mod_a = pattern(99, 9);
    const std::vector<uint8_t> bytes = tiny_nup(a, b, 1);
    { std::ofstream(path, std::ios::binary | std::ios::trunc).write(reinterpret_cast<const char*>(bytes.data()), bytes.size()); }
    write_host(package_overlay.root, {{"/a.bin", false, package_a}, {"/d/b.bin", false, package_b}});
    write_host(mods.root / "Weapon Durability" / "romfs", {{"/a.bin", false, mod_a}});

    const std::string image = utf8(path), overlay = utf8(package_overlay.root), mod_root = utf8(mods.root);
    nxrt::config_clear();
    nxrt::config_set("fs", "romfs", image.c_str());
    nxrt::config_set("fs", "romfs_overlay", overlay.c_str());
    nxrt::config_set("fs", "mods", mod_root.c_str());
    nxrt::services::reset_all();

    std::vector<uint8_t> got;
    REQUIRE(nxrt::services::read_romfs_file("/a.bin", got));
    CHECK(got == mod_a);
    REQUIRE(nxrt::services::read_romfs_file("/d/b.bin", got));
    CHECK(got == package_b);

    nxrt::services::reset_all();
    nxrt::config_clear();
}

// Issue #151: a mod whose code mod failed to load (Firebird's Weave: G0.dll imports weavecore.dll, Windows error 126) or declined at
// load is not active. Its RomFS overlay must be left out as well: with the overlay applied and no hooks, the game crashed at the
// title screen. A data-only mod and a code mod that loads keep their overlays.
NXTEST(romfs_overlay_of_an_inactive_code_mod_is_left_out) {
#ifdef NXRT_TEST_DECLINE_MOD_PATH
    TempTree base, mods, logs;
    write_host(base.root, {{"/a.bin", false, pattern(4, 2)}, {"/keep.bin", false, pattern(8, 1)}});
    write_host(mods.root / "Broken Mod" / "romfs", {{"/a.bin", false, pattern(99, 9)}, {"/added.bin", false, pattern(9, 3)}});
    // Not a loadable image: the loader records a failed code mod for this folder.
    write_host(mods.root / "Broken Mod" / "exefs", {{"/Broken.dll", false, {'M', 'Z', 0, 0}}});
    write_host(mods.root / "Refusing Mod" / "romfs", {{"/refused.bin", false, pattern(7, 7)}});
    write_host(mods.root / "Data Only" / "romfs", {{"/d.bin", false, pattern(55, 5)}});
    write_host(mods.root / "Healthy Mod" / "romfs", {{"/h.bin", false, pattern(33, 3)}});
#ifdef _WIN32
    const std::string kCodeExt = ".dll";
#else
    const std::string kCodeExt = ".so";
#endif
    {
        std::error_code ec;
        std::filesystem::create_directories(mods.root / "Refusing Mod" / "exefs", ec);
        std::filesystem::copy_file(std::filesystem::path(std::string(NXRT_TEST_DECLINE_MOD_PATH)),
                                   mods.root / "Refusing Mod" / "exefs" / ("Decline" + kCodeExt),
                                   std::filesystem::copy_options::overwrite_existing, ec);
        CHECK_MSG(!ec, "copy the decline fixture");
        std::filesystem::create_directories(mods.root / "Healthy Mod" / "exefs", ec);
        std::filesystem::copy_file(std::filesystem::path(std::string(NXRT_TEST_MOD_PATH)),
                                   mods.root / "Healthy Mod" / "exefs" / ("Healthy" + kCodeExt),
                                   std::filesystem::copy_options::overwrite_existing, ec);
        CHECK_MSG(!ec, "copy the healthy fixture");
    }

    nxrt::LogOptions lo;
    const std::string log_path = utf8(logs.root / L"weavecore.log");
    lo.path = log_path.c_str();
    lo.to_stderr = false;
    nxrt::log_init(lo);
    nxrt::config_clear();
    nxrt::config_set("fs", "romfs", utf8(base.root).c_str());
    nxrt::config_set("fs", "mods", utf8(mods.root).c_str());
    nxrt::services::reset_all();
    nxrt::services::modapi::reset_loader_for_tests();
    nxrt::services::modapi::clear_notices_for_tests();
    nxrt::services::modapi::load_dll_mods(0x7100000000ull, 0);

    std::vector<uint8_t> got;
    REQUIRE(nxrt::services::read_romfs_file("/a.bin", got));
    CHECK(got == pattern(4, 2));   // the base file, not the failed mod's overlay
    CHECK(!nxrt::services::read_romfs_file("/added.bin", got));
    CHECK(!nxrt::services::read_romfs_file("/refused.bin", got));   // the declined mod's overlay stays out too
    REQUIRE(nxrt::services::read_romfs_file("/d.bin", got));       // a data-only mod keeps its overlay
    CHECK(got == pattern(55, 5));
    REQUIRE(nxrt::services::read_romfs_file("/h.bin", got));       // a code mod that loads keeps its overlay
    CHECK(got == pattern(33, 3));
    REQUIRE(nxrt::services::read_romfs_file("/keep.bin", got));
    CHECK(got == pattern(8, 1));

    nxrt::services::reset_all();
    nxrt::config_clear();
    nxrt::services::modapi::reset_loader_for_tests();
    nxrt::services::modapi::clear_notices_for_tests();
    nxrt::log_shutdown();
#else
    nxtest::skip("NXRT_TEST_DECLINE_MOD_PATH is not defined");
#endif
}

// RomFS mods: overlays laid over the game's tree. A file at the same path (ignoring ASCII case) takes the overlay's data and keeps the
// game's spelling, new paths are added, a later overlay wins over an earlier one, and a missing overlay is skipped.
// An installed mod replaces a file served from a .nx archive. The overlay is a host file, so the archived and packed
// markers from the base node must not survive the merge; otherwise the image would keep reading the archive.
NXTEST(romfs_nx_overlay_replaces_archived_file) {
#ifdef EW_NX_FIXTURE_DIR
    const std::filesystem::path nx = std::filesystem::path(EW_NX_FIXTURE_DIR) / "raw_only.nx";
    if (!std::filesystem::is_regular_file(nx)) {
        nxtest::skip("NXFormat fixtures are not beside this engine checkout");
        return;
    }
    TempTree mod;
    write_host(mod.root, {{"/data.bin", false, pattern(99, 9)}});
    RomfsImage img;
    std::string err;
    REQUIRE(img.build(utf8(nx), &err, {utf8(mod.root)}));
    uint64_t off = 0, size = 0;
    REQUIRE(img.file_extent("/data.bin", &off, &size));
    CHECK_EQ(size, uint64_t{99});
    std::vector<uint8_t> got(size);
    REQUIRE(img.read(off, got.data(), size));
    CHECK(got == pattern(99, 9));
#else
    nxtest::skip("the NXFormat fixture directory is not defined");
#endif
}

NXTEST(romfs_overlays_replace_and_add) {
    TempTree base, mod1, mod2;
    write_host(base.root, {{"/Data/Unit.bin", false, pattern(100, 1)}, {"/Data/Keep.bin", false, pattern(50, 2)}, {"/top.txt", false, pattern(7, 3)}});
    write_host(mod1.root,
               {{"/data/unit.bin", false, pattern(300, 4)}, {"/Data/New/added.bin", false, pattern(20, 5)}, {"/top.txt", false, pattern(9, 6)}});
    write_host(mod2.root, {{"/top.txt", false, pattern(11, 7)}});
    RomfsImage img;
    std::string err;
    const std::vector<std::string> overlays{utf8(mod1.root), utf8(base.root / L"does_not_exist"), utf8(mod2.root)};
    REQUIRE(img.build(utf8(base.root), &err, overlays));
    CHECK_EQ(img.stats().overlay_files, 4u);   // unit.bin, added.bin and top.txt from mod1, top.txt again from mod2
    check_tree(img, {{"/Data/Unit.bin", false, pattern(300, 4)},
                     {"/Data/Keep.bin", false, pattern(50, 2)},
                     {"/Data/New/added.bin", false, pattern(20, 5)},
                     {"/top.txt", false, pattern(11, 7)}});
    uint64_t off = 0, sz = 0;
    CHECK(!img.file_extent("/data/unit.bin", &off, &sz));   // the game's spelling is kept
}

// Files a mod adds are not replacements, and the completeness check for the game's own RomFS has to leave them out. Track the two
// apart: a mod that replaces files adds none, and a later mod replacing an added path must not count it twice.
NXTEST(romfs_mod_added_files_exclude_replacements) {
    TempTree base, mod, later;
    write_host(base.root, {{"/keep.bin", false, pattern(5, 1)}, {"/replace.bin", false, pattern(5, 2)}});
    write_host(mod.root, {{"/replace.bin", false, pattern(5, 3)}, {"/new.bin", false, pattern(5, 4)}});
    write_host(later.root, {{"/new.bin", false, pattern(5, 5)}});
    RomfsImage img;
    std::string err;
    const std::vector<RomfsOverlay> overlays{{utf8(mod.root), "More Files", true}, {utf8(later.root), "Later Mod", true}};
    REQUIRE(img.build(utf8(base.root), &err, overlays));
    CHECK_EQ(img.stats().files, 3u);
    CHECK_EQ(img.stats().installed_mod_files, 3u);   // replace.bin and new.bin from the first mod, new.bin again from the second
    CHECK_EQ(img.stats().mod_added_files, 1u);      // only /new.bin was a new path
}

// #94: the launcher writes its own markers into the root of the package overlay (.source / .written). They are not game files: serving them
// made a complete install count two files more than the complete RomFS and warn about incomplete game data on every start.
NXTEST(romfs_package_overlay_markers_are_not_game_files) {
    TempTree base, package, mod;
    write_host(base.root, {{"/GameData/Item.bin", false, pattern(20, 1)}});
    write_host(package.root, {{"/GameData/Item.bin", false, pattern(20, 2)}, {"/.source", false, {'k', 'e', 'y'}}, {"/.written", false, {'k', 'e', 'y'}}});
    RomfsImage img;
    std::string err;
    const std::vector<RomfsOverlay> overlays{{utf8(package.root), "", false}};
    REQUIRE(img.build(utf8(base.root), &err, overlays));
    CHECK_EQ(img.stats().files, 1u);
    CHECK_EQ(img.stats().package_overlay_files, 1u);
    check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 2)}});
    uint64_t off = 0, sz = 0;
    CHECK_MSG(!img.file_extent("/.source", &off, &sz), "the launcher's .source marker is served as a game file");
    CHECK_MSG(!img.file_extent("/.written", &off, &sz), "the launcher's .written marker is served as a game file");

    // An installed mod that ships a file of that name keeps it: the filter is about the launcher's package overlay only.
    write_host(mod.root, {{"/.source", false, pattern(5, 3)}});
    RomfsImage modded;
    const std::vector<RomfsOverlay> with_mod{{utf8(package.root), "", false}, {utf8(mod.root), "Keeps Dotfiles", true}};
    REQUIRE(modded.build(utf8(base.root), &err, with_mod));
    CHECK_MSG(modded.file_extent("/.source", &off, &sz), "a mod's .source file was dropped from the image");
}

namespace {

struct LogCapture {
    explicit LogCapture(std::vector<std::string>& lines) : lines(lines), level(nxrt::log_level()) {
        nxrt::log_set_level(nxrt::LogLevel::Info);
        nxrt::log_set_sink(&LogCapture::sink, this);
    }
    ~LogCapture() {
        nxrt::log_set_sink(nullptr, nullptr);
        nxrt::log_set_level(level);
    }
    static void sink(nxrt::LogLevel, const char* line, void* user) { static_cast<LogCapture*>(user)->lines.emplace_back(line); }
    std::vector<std::string>& lines;
    nxrt::LogLevel level;
};

bool has_line(const std::vector<std::string>& lines, const char* needle) {
    for (const std::string& line : lines)
        if (line.find(needle) != std::string::npos) return true;
    return false;
}

}  // namespace

// #39: the startup log must say which layer is the launcher's package overlay and which is an installed mod. If the package overlay
// is applied after a mod, it shadows the mod's files; that warning is what makes the failure visible in weavecore.log.
NXTEST(romfs_overlay_diagnostics_separate_mods_from_package) {
    TempTree base, package, mod;
    write_host(base.root, {{"/GameData/Item.bin", false, pattern(20, 1)}});
    write_host(package.root, {{"/GameData/Item.bin", false, pattern(20, 2)}, {"/GameData/PackageOnly.bin", false, pattern(20, 3)}});
    write_host(mod.root, {{"/GameData/Item.bin", false, pattern(20, 4)}});

    std::vector<std::string> fixed_log;
    {
        LogCapture capture(fixed_log);
        RomfsImage img;
        std::string err;
        const std::vector<RomfsOverlay> overlays{{utf8(package.root), "", false}, {utf8(mod.root), "Weapon Durability", true}};
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().package_overlay_files, 2u);
        CHECK_EQ(img.stats().installed_mod_files, 1u);
        CHECK_EQ(img.stats().shadowed_mod_files, 0u);
        check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 4)}, {"/GameData/PackageOnly.bin", false, pattern(20, 3)}});
    }
    CHECK(has_line(fixed_log, "package overlay"));
    CHECK(has_line(fixed_log, "mod 'Weapon Durability'"));
    CHECK(!has_line(fixed_log, "shadows"));

    std::vector<std::string> reversed_log;
    {
        LogCapture capture(reversed_log);
        RomfsImage img;
        std::string err;
        const std::vector<RomfsOverlay> overlays{{utf8(mod.root), "Weapon Durability", true}, {utf8(package.root), "", false}};
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().package_overlay_files, 2u);
        CHECK_EQ(img.stats().installed_mod_files, 1u);
        CHECK_EQ(img.stats().shadowed_mod_files, 1u);
        check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 2)}, {"/GameData/PackageOnly.bin", false, pattern(20, 3)}});
    }
    CHECK(has_line(reversed_log, "package overlay"));
    CHECK(has_line(reversed_log, "shadows 1 file(s) from installed mod 'Weapon Durability'"));
    CHECK(has_line(reversed_log, "below mods, so the mod's files are not used"));
}

// Overlay collision reporting is deterministic and visible: a later mod shadowing files from an earlier mod logs the count, the
// lexicographically smallest shadowed path (byte order) and the winner, and one summary line gives the total for the image.
NXTEST(romfs_overlay_collision_report_is_deterministic_and_summarized) {
    TempTree base, alpha, beta;
    write_host(base.root, {{"/Zed/One.bin", false, pattern(1, 1)}, {"/Aaa/Two.bin", false, pattern(1, 2)}});
    write_host(alpha.root, {{"/zed/one.bin", false, pattern(2, 1)}, {"/aaa/two.bin", false, pattern(2, 2)}});
    write_host(beta.root, {{"/Zed/One.bin", false, pattern(3, 1)}, {"/Aaa/Two.bin", false, pattern(3, 2)}});
    const std::vector<RomfsOverlay> overlays{{utf8(alpha.root), "Alpha", true}, {utf8(beta.root), "Beta", true}};
    std::vector<std::vector<std::string>> runs;
    for (int attempt = 0; attempt < 2; ++attempt) {
        std::vector<std::string> lines;
        LogCapture capture(lines);
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().shadowed_mod_files, 2u);
        CHECK_EQ(img.stats().installed_mod_files, 4u);
        check_tree(img, {{"/Zed/One.bin", false, pattern(3, 1)}, {"/Aaa/Two.bin", false, pattern(3, 2)}});
        runs.push_back(lines);
    }
    // Log lines start with a timestamp and thread id; the message text after "-] " is what has to be the same on both runs.
    const auto relevant = [](const std::vector<std::string>& lines) {
        std::vector<std::string> out;
        for (const std::string& l : lines) {
            if (l.find("shadows") == std::string::npos && l.find("RomFS overlay collisions") == std::string::npos) continue;
            const size_t at = l.find("-] ");
            out.push_back(at == std::string::npos ? l : l.substr(at + 3));
        }
        return out;
    };
    CHECK(has_line(runs[0], "mod 'Beta' shadows 2 file(s) from installed mod 'Alpha' (first: /Aaa/Two.bin); the later mod wins"));
    CHECK(has_line(runs[0], "RomFS overlay collisions: 2 file(s) from earlier installed mods replaced by a later layer"));
    CHECK(relevant(runs[0]) == relevant(runs[1]));
}

// Two entries in one overlay folder that differ only by letter case cannot both exist in the game's file system. They are merged in
// byte order (the later name wins), and the warning names the folder, both entries and the winner.
NXTEST(romfs_overlay_letter_case_clash_inside_one_layer_is_reported) {
#ifdef _WIN32
    nxtest::skip("Windows folders cannot hold two names that differ only by case");
#else
    TempTree base, mod;
    write_host(base.root, {{"/keep.bin", false, pattern(1, 1)}});
    write_host(mod.root, {{"/Data/Item.bin", false, pattern(2, 1)}, {"/Data/item.bin", false, pattern(2, 2)}});
    std::vector<std::string> lines;
    {
        LogCapture capture(lines);
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(base.root), &err, {{utf8(mod.root), "Case Mod", true}}));
        uint64_t off = 0, sz = 0;
        REQUIRE(img.file_extent("/Data/item.bin", &off, &sz));   // base had no spelling; byte order merges Item.bin first, then item.bin
    }
    CHECK(has_line(lines, "mod 'Case Mod': folder '/Data' has 2 entries that differ only by letter case: 'Item.bin', 'item.bin'"));
    CHECK(has_line(lines, "so 'item.bin' wins"));
    CHECK(has_line(lines, "RomFS overlay collisions: 1 file(s) differing only by letter case inside one layer merged in byte order"));
#endif
}

// A package overlay whose launcher write was interrupted has `.source` but no matching `.written`. Serving it can shadow the
// package with stale or missing files, so it is left out and the package itself supplies the game files.
NXTEST(romfs_package_overlay_interrupted_write_is_left_out) {
    TempTree base, package;
    write_host(base.root, {{"/GameData/Item.bin", false, pattern(20, 1)}, {"/GameData/OnlyBase.bin", false, pattern(20, 5)}});
    write_host(package.root, {{"/GameData/Item.bin", false, pattern(20, 2)}, {"/GameData/OnlyBase.bin", false, pattern(20, 6)},
                             {"/.source", false, {'k', 'e', 'y'}}});
    const std::vector<RomfsOverlay> overlays{{utf8(package.root), "", false}};

    std::vector<std::string> missing_log;
    {
        LogCapture capture(missing_log);
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().package_overlay_files, 0u);
        check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 1)}, {"/GameData/OnlyBase.bin", false, pattern(20, 5)}});
    }
    CHECK(has_line(missing_log, "did not finish"));

    write_host(package.root, {{"/.written", false, {'o', 'l', 'd'}}});
    {
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().package_overlay_files, 0u);
        check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 1)}, {"/GameData/OnlyBase.bin", false, pattern(20, 5)}});
    }

    write_host(package.root, {{"/.written", false, {'k', 'e', 'y'}}});
    {
        RomfsImage img;
        std::string err;
        REQUIRE(img.build(utf8(base.root), &err, overlays));
        CHECK_EQ(img.stats().package_overlay_files, 2u);
        check_tree(img, {{"/GameData/Item.bin", false, pattern(20, 2)}, {"/GameData/OnlyBase.bin", false, pattern(20, 6)}});
    }

    // A mod's files are never checked for the launcher's markers.
    TempTree mod;
    write_host(mod.root, {{"/.source", false, {'x'}}});
    RomfsImage modded;
    std::string err;
    const std::vector<RomfsOverlay> with_mod{{utf8(base.root), "", false}, {utf8(mod.root), "Odd Mod", true}};
    REQUIRE(modded.build(utf8(package.root), &err, with_mod));
    uint64_t off = 0, sz = 0;
    CHECK_MSG(modded.file_extent("/.source", &off, &sz), "a mod's .source file was dropped from the image");
}

// #70: the completeness warning compares the game's own RomFS with the complete count. A mod that adds files must not make a complete
// install look different; a genuinely short install must still be named.
NXTEST(romfs_file_count_check_ignores_mod_added_files) {
    TempTree base, mods;
    write_host(base.root, {{"/a.bin", false, pattern(10, 1)}, {"/b.bin", false, pattern(10, 2)}});
    write_host(mods.root / "More Files" / "romfs", {{"/added.bin", false, pattern(10, 3)}});
    nxrt::config_clear();
    nxrt::config_set("fs", "romfs", utf8(base.root).c_str());
    nxrt::config_set("fs", "mods", utf8(mods.root).c_str());
    nxrt::config_set("fs", "romfs_files", "2");

    std::vector<std::string> complete;
    {
        LogCapture cap(complete);
        nxrt::services::reset_all();
        std::vector<uint8_t> got;
        REQUIRE(nxrt::services::read_romfs_file("/a.bin", got));
    }
    CHECK(!has_line(complete, "complete RomFS"));
    CHECK(!has_line(complete, "incomplete"));

    nxrt::config_set("fs", "romfs_files", "4");
    std::vector<std::string> short_dump;
    {
        LogCapture cap(short_dump);
        nxrt::services::reset_all();
        std::vector<uint8_t> got;
        REQUIRE(nxrt::services::read_romfs_file("/a.bin", got));
    }
    CHECK(has_line(short_dump, "files are incomplete"));
    CHECK(has_line(short_dump, "has 2 files"));   // the mod's added file is not counted
    nxrt::services::reset_all();
    nxrt::config_clear();
}

// Edits (code mods' edit_file): a wanted file is handed over as it stands after the overlays, the image serves the returned bytes with
// their new size, the files around it keep their content, and a file the editor leaves alone is still read from the host.
NXTEST(romfs_edits_replace_content_and_size) {
    TempTree base, mod;
    write_host(base.root, {{"/Data/A.bin", false, pattern(100, 1)}, {"/Data/B.bin", false, pattern(64, 2)}, {"/Data/C.bin", false, pattern(33, 3)},
                           {"/z.bin", false, pattern(40, 4)}});
    write_host(mod.root, {{"/Data/B.bin", false, pattern(70, 5)}});
    RomfsEdits edits;
    std::vector<std::string> asked;
    edits.wants = [](const std::string& path) { return path == "/Data/B.bin" || path == "/Data/C.bin" || path == "/z.bin"; };
    edits.edit = [&](const std::string& path, std::vector<uint8_t>& data) {
        asked.push_back(path);
        if (path == "/Data/B.bin") {
            if (data != pattern(70, 5)) return false;        // the overlay's file, not the game's
            data = pattern(5000, 9);                         // grows past its old place
            return true;
        }
        if (path == "/z.bin") {
            data.resize(3);                                  // shrinks
            return true;
        }
        return false;                                        // C.bin: looked at, left alone
    };
    RomfsImage img;
    std::string err;
    REQUIRE(img.build(utf8(base.root), &err, {utf8(mod.root)}, &edits));
    CHECK_EQ(asked.size(), size_t{3});
    CHECK_EQ(img.stats().edited_files, 2u);
    std::vector<uint8_t> z = pattern(40, 4);
    z.resize(3);
    check_tree(img, {{"/Data/A.bin", false, pattern(100, 1)},
                     {"/Data/B.bin", false, pattern(5000, 9)},
                     {"/Data/C.bin", false, pattern(33, 3)},
                     {"/z.bin", false, z}});
}

// An overlay file where the game has a folder replaces the folder.
NXTEST(romfs_overlay_file_replaces_folder) {
    TempTree base, mod;
    write_host(base.root, {{"/a/b.bin", false, pattern(10, 1)}, {"/c.bin", false, pattern(10, 2)}});
    write_host(mod.root, {{"/a", false, pattern(5, 3)}});
    RomfsImage img;
    std::string err;
    REQUIRE(img.build(utf8(base.root), &err, {utf8(mod.root)}));
    check_tree(img, {{"/a", false, pattern(5, 3)}, {"/c.bin", false, pattern(10, 2)}});
}

namespace {

// A wide tree with nested folders: 24 packages, each with 8 files, a subfolder and 4 files in the subfolder.
std::vector<Item> wide_tree() {
    std::vector<Item> items;
    for (int d = 0; d < 24; d++) {
        char dir[32];
        std::snprintf(dir, sizeof dir, "/pkg%02d", d);
        items.push_back({dir, true, {}});
        for (int f = 0; f < 8; f++) {
            char path[64];
            std::snprintf(path, sizeof path, "/pkg%02d/f%02d.bin", d, f);
            items.push_back({path, false, pattern(static_cast<size_t>(16 + (d * 13 + f * 7) % 300), static_cast<uint32_t>(d * 16 + f))});
        }
        char sub[64];
        std::snprintf(sub, sizeof sub, "/pkg%02d/sub", d);
        items.push_back({sub, true, {}});
        for (int f = 0; f < 4; f++) {
            char path[80];
            std::snprintf(path, sizeof path, "/pkg%02d/sub/g%02d.bin", d, f);
            items.push_back({path, false, pattern(static_cast<size_t>(100 + (d * 11 + f * 23) % 500), static_cast<uint32_t>(500 + d * 8 + f))});
        }
    }
    return items;
}

// True when NXRT_FS_ROMFS_THREADS is set in the environment: it wins over config_set(), so the thread count a test picks below would
// not take effect. Such tests skip instead of comparing the same count twice.
bool threads_env_set() {
    nxrt::config_clear();
    return std::string(nxrt::config_source("fs", "romfs_threads")) == "env";
}

}  // namespace

// The base tree is scanned from several threads at once: a wide tree with nested folders must give the same image as a single
// thread does (every file, folder and byte in place, tables consistent, the same bytes in both). [fs] romfs_threads fixes the
// worker count, so the 1-worker and 8-worker images are compared on any machine.
NXTEST(romfs_parallel_scan_wide_tree) {
    if (threads_env_set()) {
        nxtest::skip("NXRT_FS_ROMFS_THREADS is set in the environment");
        return;
    }
    TempTree t;
    const std::vector<Item> items = wide_tree();
    write_host(t.root, items);
    RomfsImage serial, pooled;
    std::string err;
    nxrt::config_clear();
    nxrt::config_set("fs", "romfs_threads", "1");
    REQUIRE(serial.build(utf8(t.root), &err));
    nxrt::config_set("fs", "romfs_threads", "8");
    REQUIRE(pooled.build(utf8(t.root), &err));
    nxrt::config_clear();
    for (RomfsImage* img : {&serial, &pooled}) {
        CHECK(img->built());
        CHECK_EQ(img->stats().files, 24u * 12u);
        CHECK_EQ(img->stats().dirs, 1u + 24u * 2u);
        check_tree(*img, items);
    }
    CHECK(read_all(serial) == read_all(pooled));   // the same image, tables included
}

// An entry the RomFS cannot describe, inside a folder away from the root, fails the scan with its message: the worker that meets
// it reports it, the other workers stop, and build() returns false instead of a partial image.
NXTEST(romfs_parallel_scan_reports_deep_error) {
    TempTree t;
    std::vector<Item> items;
    for (int d = 0; d < 8; d++) {
        char path[48];
        std::snprintf(path, sizeof path, "/ok%02d/data.bin", d);
        items.push_back({path, false, pattern(32, static_cast<uint32_t>(d))});
    }
    std::string deep;
    for (int i = 0; i < 13; i++) deep += "/" + std::string(60, static_cast<char>('a' + i));   // 13 * 61 = 793 bytes, over 0x300
    deep += "/leaf.bin";
    items.push_back({deep, false, pattern(8, 99)});
    write_host(t.root, items);
    RomfsImage img;
    std::string err;
    CHECK(!img.build(utf8(t.root), &err));
    CHECK(!img.built());
    CHECK(err.find("path too long") != std::string::npos);
}

// [fs] romfs_threads (NXRT_FS_ROMFS_THREADS) fixes the folder-list thread count: the startup line names it, the scan uses that many
// threads on any volume and CPU, and the image is the same as the automatic one. Values over 64 are held to 64; 0 or unset is the
// automatic count.
NXTEST(romfs_thread_count_override) {
    if (threads_env_set()) {
        nxtest::skip("NXRT_FS_ROMFS_THREADS is set in the environment");
        return;
    }
    TempTree t;
    write_host(t.root, {{"/a/one.bin", false, pattern(64, 1)}, {"/b/two.bin", false, pattern(32, 2)}});
    std::vector<std::string> auto_log, one_log, eight_log, high_log;
    auto build_with = [&](const char* threads, RomfsImage& img, std::vector<std::string>& lines) {
        if (threads)
            nxrt::config_set("fs", "romfs_threads", threads);
        else
            nxrt::config_clear();
        std::string err;
        LogCapture cap(lines);
        CHECK_MSG(img.build(utf8(t.root), &err), err);
    };
    RomfsImage automatic, one, eight, high;
    nxrt::config_clear();
    build_with(nullptr, automatic, auto_log);
    build_with("1", one, one_log);
    build_with("8", eight, eight_log);
    build_with("1000", high, high_log);
    nxrt::config_clear();
    CHECK(has_line(one_log, "on 1 thread(s)"));
    CHECK(has_line(eight_log, "on 8 thread(s)"));
    CHECK(has_line(high_log, "on 64 thread(s)"));
    const std::vector<uint8_t> ref = read_all(automatic);
    CHECK(!ref.empty());
    CHECK(read_all(one) == ref);
    CHECK(read_all(eight) == ref);
    CHECK(read_all(high) == ref);
    CHECK_EQ(one.stats().files, 2u);
    CHECK_EQ(eight.stats().files, 2u);
}
