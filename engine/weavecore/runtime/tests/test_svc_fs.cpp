// SPDX-License-Identifier: GPL-3.0-or-later
// fsp-srv at IPC level: RomFS storage, read-only data file system, save data (create / open / write / commit / drop), SD card, account
// save API. Request bytes follow Switchbrew "Filesystem services" / libnx fs_service.c layouts.
#define _SILENCE_CXX20_U8PATH_DEPRECATION_WARNING
#include "test_win32.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <vector>

#include <zstd.h>

#include "../src/services/fs_romfs.h"
#include "../src/services/packed_spill_cache.h"
#include "nup_test_util.h"
#include "nxrt/config.h"
#include "nxrt/gauge.h"
#include "nxrt/game.h"
#include "nxrt/nup.h"
#include "nxrt/services.h"
#include "nxrt/services_api.h"
#include "svc_test_util.h"

NXTEST_GROUP(svc_fs)

namespace stdfs = std::filesystem;
using nxsvc::Args;
using nxsvc::Reply;
using nxsvc::Session;
using nxrt::services::fs::PackedSpillCache;

namespace {

constexpr uint32_t kPathNotFound = 0x202, kPathExists = 0x402, kTargetNotFound = 0x7D402, kSdNoDevice = 0xFA202, kOutOfRange = 0x177A02;
constexpr uint32_t kNoAppend = 0x307202;
constexpr uint32_t kGenericFailure = 0x3E802;

struct Fixture {
    stdfs::path dir, rom, save;
    nxsvc::Env env;
    Fixture() {
        dir = stdfs::temp_directory_path() / ("nxrt_svcfs_" + std::to_string(GetCurrentProcessId()));
        std::error_code ec;
        stdfs::remove_all(dir, ec);
        rom = dir / "romfs";
        save = dir / "save";
        stdfs::create_directories(rom / "Worlds", ec);
        stdfs::create_directories(save, ec);
        write(rom / "a.bin", std::string(1000, 'a'));
        write(rom / "Worlds" / "b.pak", "bee");
        nxrt::config_set("fs", "romfs", rom.string().c_str());
        nxrt::config_set("fs", "save_dir", save.string().c_str());
        nxrt::services::reset_all();
    }
    ~Fixture() {
        nxrt::config_clear();
        nxrt::services::reset_all();
        std::error_code ec;
        stdfs::remove_all(dir, ec);
    }
    static void write(const stdfs::path& p, const std::string& s) {
        std::ofstream o(p, std::ios::binary);
        o << s;
    }
};

// A 0x301-byte path buffer for the A/X buffer of the IFileSystem commands.
struct PathBuf {
    char b[0x301] = {};
    explicit PathBuf(const char* s) { std::strncpy(b, s, 0x300); }
};

// SaveDataAttribute (0x40): application id, uid (hi, lo), system save data id, type, rank, index.
std::vector<uint8_t> attr(uint8_t type, uint64_t uid_hi, uint64_t uid_lo, uint16_t index = 0) {
    std::vector<uint8_t> a(0x40, 0);
    const uint64_t app = 0;   // 0 = the calling title
    std::memcpy(&a[0], &app, 8);
    std::memcpy(&a[8], &uid_hi, 8);
    std::memcpy(&a[16], &uid_lo, 8);
    a[32] = type;
    std::memcpy(&a[34], &index, 2);
    return a;
}

Session open_fsp() {
    Session s = nxsvc::connect("fsp-srv");
    CHECK(s.valid());
    CHECK(s.call(1, Args().with_pid().u64(0)).ok());   // SetCurrentProcess(pid)
    return s;
}

// CreateSaveDataFileSystem(attr, creation info, meta info): creation info = size, journal size, available, owner, flags, space id.
Reply create_save(Session& s, const std::vector<uint8_t>& a, int64_t size, int64_t journal) {
    Args args;
    args.bytes(a.data(), a.size());
    args.i64(size).i64(journal).u64(size).u64(0x010012101468C000ull).u32(0).u8(1).pad(0x1B);   // creation info, 0x40 bytes
    args.pad(0x10);                                                                          // meta info
    return s.call(22, args);
}

Reply open_save(Session& s, const std::vector<uint8_t>& a, uint8_t space = 1, uint32_t cmd = 51) {
    Args args;
    args.u8(space).pad(7).bytes(a.data(), a.size());
    return s.call(cmd, args);
}

Reply fs_call_path(Session& fsys, uint32_t cmd, const char* path, Args extra = {}) {
    auto pb = std::make_unique<PathBuf>(path);   // heap: the X descriptor holds 39-bit addresses
    extra.buf_x(pb->b, 0x301);
    return fsys.call(cmd, extra);
}

constexpr uint32_t kSlotMagic = 0xCDEFBCDD;

uint32_t fnv1a32(const uint8_t* p, size_t n) {
    uint32_t h = 0x811C9DC5u;
    for (size_t i = 0; i < n; ++i) h = (h ^ p[i]) * 0x01000193u;
    return h;
}

uint32_t fnv1_32(const uint8_t* p, size_t n) {
    uint32_t h = 0x811C9DC5u;
    for (size_t i = 0; i < n; ++i) h = h * 0x01000193u ^ p[i];
    return h;
}

void put_u32(std::vector<uint8_t>& b, size_t at, uint32_t v) { std::memcpy(b.data() + at, &v, sizeof v); }

// One valid account save slot: the 0x124-byte container and the zstd frame the game will read from 0x108.
std::vector<uint8_t> slot_with_payload(const std::string& payload) {
    std::vector<uint8_t> frame(ZSTD_compressBound(payload.size()));
    const size_t n = ZSTD_compress(frame.data(), frame.size(), payload.data(), payload.size(), 3);
    if (ZSTD_isError(n)) return {};
    frame.resize(n);
    std::vector<uint8_t> raw(0x124);
    put_u32(raw, 0, kSlotMagic);
    put_u32(raw, 4, 0xE0);
    raw.insert(raw.end(), frame.begin(), frame.end());
    put_u32(raw, 0x100, static_cast<uint32_t>(raw.size() - 0x104));
    put_u32(raw, 0x104, kSlotMagic);
    put_u32(raw, 0x108, static_cast<uint32_t>(n));
    put_u32(raw, 0x10C, fnv1_32(reinterpret_cast<const uint8_t*>(payload.data()), payload.size()));
    put_u32(raw, 0x110, 3);
    put_u32(raw, 8, fnv1a32(raw.data() + 0x1F, 0xE0));
    return raw;
}

void write_bytes(const stdfs::path& p, const std::vector<uint8_t>& data) {
    std::error_code ec;
    stdfs::create_directories(p.parent_path(), ec);
    std::ofstream o(p, std::ios::binary | std::ios::trunc);
    o.write(reinterpret_cast<const char*>(data.data()), static_cast<std::streamsize>(data.size()));
}

// A minimal .nup (SPEC.md v1; the fixture of tests/test_svc_fs_romfs.cpp) whose /a.bin and /d/b.bin are each one zstd frame: the
// whole file is decompressed on its first read and kept in the bounded packed entry cache of fs_romfs.cpp.
std::vector<uint8_t> packed_nup(const std::vector<uint8_t>& a, const std::vector<uint8_t>& b) {
    auto put = [](std::vector<uint8_t>& v, size_t o, uint64_t x, int n) { for (int i = 0; i < n; i++) v[o + i] = static_cast<uint8_t>(x >> (8 * i)); };
    auto pack = [](const std::vector<uint8_t>& src) {
        std::vector<uint8_t> out(ZSTD_compressBound(src.size()));
        const size_t n = ZSTD_compress(out.data(), out.size(), src.data(), src.size(), 3);
        if (ZSTD_isError(n)) return std::vector<uint8_t>{};
        out.resize(n);
        return out;
    };
    const std::vector<uint8_t> sa = pack(a), sb = pack(b);
    const std::string a_name = "a.bin", b_name = "b.bin";
    const std::string pool = "romfsd" + a_name + b_name;   // romfs@0 d@5 a@6 b@6+a_name.size()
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
    put(v, t + 0x30 + 0x08, 0, 4); put(v, t + 0x30 + 0x0C, 0xFFFFFFFFu, 4); put(v, t + 0x30 + 0x10, 1, 4);
    put(v, t + 0x30 + 0x14, 655360, 4); v[t + 0x30 + 0x18] = 1;   // update
    const uint32_t dir_rec[3][4] = {{0, 0, 0, 1}, {0, 5, 1, 2}, {5, 1, 3, 1}};   // name off, len, first, count
    for (size_t i = 0; i < dirs; i++) for (int k = 0; k < 4; k++) put(v, t + dir_at + 0x18 * i + 4 * k, dir_rec[i][k], 4);
    const uint64_t fr[2][5] = {{a_off, a_name.size(), a.size(), a_at, sa.size()}, {b_off, b_name.size(), b.size(), b_at, sb.size()}};
    for (size_t i = 0; i < files; i++) {
        const size_t r = t + file_at + 0x50 * i;
        put(v, r, fr[i][0], 4); put(v, r + 4, fr[i][1], 4); put(v, r + 8, fr[i][2], 8); put(v, r + 0x10, fr[i][3], 8); put(v, r + 0x18, fr[i][4], 8);
        v[r + 0x40] = 1;   // codec 1 = zstd
    }
    const uint32_t kids[4] = {1, 3, 2, 4};   // root: romfs; romfs: a, d; d: b (ids >= 3 are files)
    for (size_t i = 0; i < slots; i++) put(v, t + child_at + 4 * i, kids[i], 4);
    std::memcpy(v.data() + t + pool_at, pool.data(), pool.size());
    std::memcpy(v.data() + a_at, sa.data(), sa.size());
    std::memcpy(v.data() + b_at, sb.data(), sb.size());
    nup_test::set_toc_digest(v);
    return v;
}

}  // namespace

NXTEST(fsp_set_current_process_and_log_mode) {
    Fixture f;
    Session s = open_fsp();
    Reply r = s.call(1005);
    CHECK(r.ok());
    CHECK_EQ(r.get<uint32_t>(0), 0u);
    r = s.call(1011);                        // GetProgramIndexForAccessLog
    CHECK(r.ok());
    r = s.call(27);                          // IsExFatSupported
    CHECK(r.ok());
    CHECK_EQ(r.get<uint8_t>(0), 0u);
}

NXTEST(fsp_unknown_command_is_stub) {
    Fixture f;
    Session s = open_fsp();
    CHECK_EQ(s.call(9999).result, nxrt::kernel::kStubService);
}

NXTEST(rom_storage_header_and_file_data) {
    Fixture f;
    Session s = open_fsp();
    Reply r = s.call(200);
    REQUIRE(r.ok());
    Session st = s.sub(r);
    REQUIRE(st.valid());
    r = st.call(4);                          // IStorage::GetSize
    REQUIRE(r.ok());
    const int64_t total = r.get<int64_t>(0);
    CHECK(total > 0x200 + 1003);
    uint8_t hdr[0x50] = {};
    r = st.call(0, Args().i64(0).i64(0x50).buf_b(hdr, 0x50));
    CHECK(r.ok());
    uint64_t f64[10];
    std::memcpy(f64, hdr, 0x50);
    CHECK_EQ(f64[0], 0x50u);                 // header size
    const uint64_t dir_hash = f64[1], dir_tab = f64[3], file_hash = f64[5], file_tab = f64[7], data = f64[9];
    CHECK_EQ(data, 0x200u);
    CHECK(dir_hash > data && dir_tab > dir_hash && file_hash > dir_tab && file_tab > file_hash);
    CHECK(file_tab + f64[8] <= static_cast<uint64_t>(total));
    // root directory entry: first entry of the directory table; its first file is a.bin (sorted), with the data we wrote
    uint32_t root[6] = {};
    r = st.call(0, Args().i64(static_cast<int64_t>(dir_tab)).i64(24).buf_b(root, 24));
    CHECK(r.ok());
    CHECK_EQ(root[1], 0xFFFFFFFFu);          // no sibling
    CHECK(root[2] != 0xFFFFFFFFu);           // child directory (Worlds)
    CHECK(root[3] != 0xFFFFFFFFu);           // child file (a.bin)
    uint8_t fe[0x20 + 8] = {};
    r = st.call(0, Args().i64(static_cast<int64_t>(file_tab + root[3])).i64(0x28).buf_b(fe, 0x28));
    CHECK(r.ok());
    // file entry (Switchbrew RomFS): parent u32, sibling u32, data offset u64, data size u64, hash u32, name length u32, name
    uint64_t off, size;
    uint32_t name_len;
    std::memcpy(&off, fe + 0x08, 8);
    std::memcpy(&size, fe + 0x10, 8);
    std::memcpy(&name_len, fe + 0x1C, 4);
    CHECK_EQ(size, 1000u);
    CHECK_EQ(name_len, 5u);
    char content[1000];
    r = st.call(0, Args().i64(static_cast<int64_t>(data + off)).i64(1000).buf_b(content, 1000));
    CHECK(r.ok());
    CHECK_EQ(std::string(content, 1000), std::string(1000, 'a'));
    // Packed-cache gauges (services/fs.cpp): the mounted image is a loose folder, so the decompressed .nup cache is empty.
    int64_t packed_bytes = -1, packed_files = -1, packed_evictions = -1;
    for (const auto& kv : nxrt::gauge_read_all()) {
        if (kv.first == "fs.romfs_packed_bytes") packed_bytes = kv.second;
        else if (kv.first == "fs.romfs_packed_files") packed_files = kv.second;
        else if (kv.first == "fs.romfs_packed_evictions") packed_evictions = kv.second;
    }
    CHECK_EQ(packed_bytes, 0);
    CHECK_EQ(packed_files, 0);
    CHECK_EQ(packed_evictions, 0);
}

// A mounted .nup package (not a loose folder): reading its zstd-packed entries fills the bounded packed cache, and the gauges of
// services/fs.cpp report the retained bytes, files and peak for the soak CSV and the freeze report.
NXTEST(rom_storage_packed_nup_cache_gauges) {
    const stdfs::path dir = stdfs::temp_directory_path() / ("nxrt_svcfs_nup_" + std::to_string(GetCurrentProcessId()));
    std::error_code ec;
    stdfs::remove_all(dir, ec);
    stdfs::create_directories(dir, ec);
    const stdfs::path nup = dir / "game.nup";
    const std::string a(4000, 'a'), b(6000, 'b');
    write_bytes(nup, packed_nup(std::vector<uint8_t>(a.begin(), a.end()), std::vector<uint8_t>(b.begin(), b.end())));
    nxrt::config_clear();
    nxrt::config_set("fs", "romfs", nup.string().c_str());
    nxrt::services::reset_all();
    {
        // The image offsets of the two files (the package image has its own layout): the storage read below goes through the service.
        nxrt::services::fs::RomfsImage probe;
        std::string err;
        REQUIRE(probe.build(nup.string(), &err));
        uint64_t off_a = 0, size_a = 0, off_b = 0, size_b = 0;
        REQUIRE(probe.file_extent("/a.bin", &off_a, &size_a));
        REQUIRE(probe.file_extent("/d/b.bin", &off_b, &size_b));
        Session s = open_fsp();
        Reply r = s.call(200);                 // OpenDataStorageByCurrentProcess
        REQUIRE(r.ok());
        Session st = s.sub(r);
        REQUIRE(st.valid());
        std::vector<uint8_t> got_a(static_cast<size_t>(size_a)), got_b(static_cast<size_t>(size_b));
        r = st.call(0, Args().i64(static_cast<int64_t>(off_a)).i64(static_cast<int64_t>(size_a)).buf_b(got_a.data(), got_a.size()));
        REQUIRE(r.ok());
        r = st.call(0, Args().i64(static_cast<int64_t>(off_b)).i64(static_cast<int64_t>(size_b)).buf_b(got_b.data(), got_b.size()));
        REQUIRE(r.ok());
        CHECK(std::string(got_a.begin(), got_a.end()) == a);
        CHECK(std::string(got_b.begin(), got_b.end()) == b);
        int64_t g_bytes = -1, g_files = -1, g_peak = -1, g_evict = -1, g_skip = -1;
        for (const auto& kv : nxrt::gauge_read_all()) {
            if (kv.first == "fs.romfs_packed_bytes") g_bytes = kv.second;
            else if (kv.first == "fs.romfs_packed_files") g_files = kv.second;
            else if (kv.first == "fs.romfs_packed_peak_bytes") g_peak = kv.second;
            else if (kv.first == "fs.romfs_packed_evictions") g_evict = kv.second;
            else if (kv.first == "fs.romfs_packed_skipped") g_skip = kv.second;
        }
        CHECK_EQ(g_bytes, static_cast<int64_t>(a.size() + b.size()));
        CHECK_EQ(g_files, 2);
        CHECK_EQ(g_peak, static_cast<int64_t>(a.size() + b.size()));
        CHECK_EQ(g_evict, 0);
        CHECK_EQ(g_skip, 0);
    }
    nxrt::config_clear();
    nxrt::services::reset_all();
    stdfs::remove_all(dir, ec);
}

// The production service path mounts a zstd-packed .nup with no overlay key: file metadata, directory enumeration, random reads
// and a mod override all work while only the package member actually opened is decoded into the cache.
// Spilled members over the 256 MiB cache cap live in a bounded map charged both open entries and temporary-file bytes. This
// portable regression test uses small spill limits and small spun-to-disk streams: eviction takes the oldest unpinned entry,
// destroys its Stream (closing the spill handle and removing the file), skips entries with active readers, rejects duplicate
// inserts, keeps an all-pinned overflow until readers release, and drops a failed read without counting an eviction.
NXTEST(rom_storage_packed_spill_cache_bounds_entries_bytes_and_drains_pinned_overflow) {
    const stdfs::path dir = stdfs::temp_directory_path() / ("nxrt_svcfs_spill_" + std::to_string(GetCurrentProcessId()));
    std::error_code ec;
    stdfs::remove_all(dir, ec);
    stdfs::create_directories(dir, ec);
    const stdfs::path nup = dir / "game.nup";
    std::vector<uint8_t> payload(1u << 20), other(1024);
    for (size_t i = 0; i < payload.size(); ++i) payload[i] = static_cast<uint8_t>(i * 131u + 17u + (i >> 9) * 7u);
    for (size_t i = 0; i < other.size(); ++i) other[i] = static_cast<uint8_t>(i * 29u + 3u);
    write_bytes(nup, packed_nup(payload, other));
    nxrt::nup::Content content;
    std::string err;
    REQUIRE(nxrt::nup::open(nup.string(), content, &err));
    nxrt::nup::File member;
    for (const auto& f : content.romfs) {
        if (f.path == "a.bin") member = f;
    }
    REQUIRE(!member.path.empty());

    auto make_stream = [&]() {
        nxrt::nup::Stream::Options options;
        options.spill_above = 1024;
        options.spill_dir = dir.string();
        auto stream = std::make_shared<nxrt::nup::Stream>(nup.string(), member, options);
        std::vector<uint8_t> head(4096);
        std::string read_err;
        CHECK_MSG(stream->read(0, head.data(), head.size(), &read_err), read_err);
        CHECK(stream->spills());
        CHECK(stream->spilled() > 0);
        return stream;
    };
    auto temp_spills = [&]() {
        size_t n = 0;
        std::error_code dc;
        const stdfs::directory_iterator end;
        for (stdfs::directory_iterator it(dir, dc); !dc && it != end; it.increment(dc)) {
            if (it->path().filename().string().rfind("nxrt-nup-", 0) == 0) ++n;
        }
        return n;
    };
    PackedSpillCache::Streams evicted;
    auto add = [&](PackedSpillCache& cache, uint32_t idx, const std::shared_ptr<nxrt::nup::Stream>& stream) {
        CHECK(cache.insert_pinned(idx, stream, evicted));
        evicted.clear();
        cache.release(idx, stream.get(), true, stream->spilled(), evicted);
        evicted.clear();
    };

    // Entry limit 3: touching entries 1, 2 (pinned) and 3 then inserting 4 evicts 1, the oldest unpinned entry.
    PackedSpillCache cache(1ull << 30, 3);
    auto s1 = make_stream();
    const uint64_t one = s1->spilled();
    std::weak_ptr<nxrt::nup::Stream> w1 = s1;
    add(cache, 1, s1);
    s1.reset();
    CHECK_EQ(temp_spills(), 1u);
    auto s2 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> w2 = s2;
    add(cache, 2, s2);
    auto held2 = cache.pin(2);   // stands in for an active reader of entry 2
    CHECK(held2 == s2);
    s2.reset();
    auto s3 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> w3 = s3;
    add(cache, 3, s3);
    s3.reset();
    CHECK_EQ(temp_spills(), 3u);
    auto s4 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> w4 = s4;
    CHECK(cache.insert_pinned(4, s4, evicted));
    evicted.clear();
    CHECK(w1.expired());
    CHECK(!w2.expired());
    CHECK_EQ(temp_spills(), 3u);   // entry 1's file was removed while entry 2 stayed because its reader pins it
    cache.release(4, s4.get(), true, s4->spilled(), evicted);
    evicted.clear();
    s4.reset();
    auto st = cache.stats();
    CHECK_EQ(st.files, 3u);
    CHECK_EQ(st.bytes, one * 3u);
    CHECK_EQ(st.evictions, 1u);

    // A failed read removes entry 2 without recording an eviction once its reader's reference is gone.
    cache.release(2, held2.get(), false, 0, evicted);
    evicted.clear();
    held2.reset();
    CHECK(w2.expired());
    CHECK_EQ(temp_spills(), 2u);
    st = cache.stats();
    CHECK_EQ(st.files, 2u);
    CHECK_EQ(st.bytes, one * 2u);
    CHECK_EQ(st.evictions, 1u);
    cache.clear(evicted);
    evicted.clear();
    CHECK_EQ(temp_spills(), 0u);
    CHECK(w3.expired() && w4.expired());
    st = cache.stats();
    CHECK_EQ(st.files, 0u);
    CHECK_EQ(st.bytes, 0u);
    CHECK_EQ(st.evictions, 0u);

    // Byte budget of two spills: releasing a third over budget evicts the oldest unpinned one, leaving the two retained files.
    PackedSpillCache budget(one * 2u, 16);
    auto p1 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wp1 = p1;
    add(budget, 1, p1);
    p1.reset();
    auto p2 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wp2 = p2;
    add(budget, 2, p2);
    p2.reset();
    CHECK_EQ(temp_spills(), 2u);
    auto p3 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wp3 = p3;
    CHECK(budget.insert_pinned(3, p3, evicted));
    budget.release(3, p3.get(), true, p3->spilled(), evicted);
    evicted.clear();
    p3.reset();
    CHECK(wp1.expired());
    CHECK(!wp2.expired() && !wp3.expired());
    CHECK_EQ(temp_spills(), 2u);
    st = budget.stats();
    CHECK_EQ(st.files, 2u);
    CHECK_EQ(st.bytes, one * 2u);
    CHECK_EQ(st.evictions, 1u);
    budget.clear(evicted);
    evicted.clear();
    CHECK_EQ(temp_spills(), 0u);
    CHECK(wp2.expired() && wp3.expired());

    // All entries pinned at the limit: inserting another temporarily exceeds the limit, then releasing a reader drains it.
    PackedSpillCache pinned(one * 2u, 2);
    auto q1 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wq1 = q1;
    CHECK(pinned.insert_pinned(1, q1, evicted));
    CHECK(!pinned.insert_pinned(1, q1, evicted));   // duplicate index is rejected, not replaced
    evicted.clear();
    pinned.release(1, q1.get(), true, q1->spilled(), evicted);
    evicted.clear();
    q1.reset();
    auto q2 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wq2 = q2;
    add(pinned, 2, q2);
    q2.reset();
    auto hold1 = pinned.pin(1), hold2 = pinned.pin(2);
    CHECK(hold1 && hold2);
    auto q3 = make_stream();
    std::weak_ptr<nxrt::nup::Stream> wq3 = q3;
    CHECK(pinned.insert_pinned(3, q3, evicted));
    evicted.clear();
    st = pinned.stats();
    CHECK_EQ(st.files, 3u);
    CHECK_EQ(st.evictions, 0u);
    CHECK_EQ(temp_spills(), 3u);
    // Reader 1 finishes: its entry is now unpinned and is evicted down to the limit; pinned 2 and 3 stay.
    pinned.release(1, hold1.get(), true, one, evicted);
    evicted.clear();
    hold1.reset();
    CHECK(wq1.expired());
    CHECK(!wq2.expired() && !wq3.expired());
    CHECK_EQ(temp_spills(), 2u);
    st = pinned.stats();
    CHECK_EQ(st.files, 2u);
    CHECK_EQ(st.evictions, 1u);
    pinned.release(3, q3.get(), true, q3->spilled(), evicted);
    evicted.clear();
    q3.reset();
    pinned.release(2, hold2.get(), true, one, evicted);
    evicted.clear();
    hold2.reset();
    CHECK_EQ(temp_spills(), 2u);
    pinned.clear(evicted);
    evicted.clear();
    CHECK_EQ(temp_spills(), 0u);
    CHECK(wq2.expired() && wq3.expired());
    nxrt::config_clear();
    nxrt::services::reset_all();
    stdfs::remove_all(dir, ec);
}

// Small limits exercise the spill LRU directly: a pinned entry that has become the oldest is skipped and the oldest unpinned
// entry is evicted with its temporary file; after the reader finishes, the unpinned entry is evicted, and a pin refresh changes
// the next LRU victim.
NXTEST(packed_spill_cache_lru_evicts_unpinned_and_skips_pinned_oldest) {
    const stdfs::path dir = stdfs::temp_directory_path() / ("nxrt_svcfs_spill_lru_" + std::to_string(GetCurrentProcessId()));
    std::error_code ec;
    stdfs::remove_all(dir, ec);
    stdfs::create_directories(dir, ec);
    const stdfs::path nup = dir / "game.nup";
    std::vector<uint8_t> payload(1u << 20), other(1024);
    for (size_t i = 0; i < payload.size(); ++i) payload[i] = static_cast<uint8_t>(i * 131u + 17u + (i >> 9) * 7u);
    for (size_t i = 0; i < other.size(); ++i) other[i] = static_cast<uint8_t>(i * 29u + 3u);
    write_bytes(nup, packed_nup(payload, other));
    nxrt::nup::Content content;
    std::string err;
    REQUIRE(nxrt::nup::open(nup.string(), content, &err));
    nxrt::nup::File member;
    for (const auto& f : content.romfs) {
        if (f.path == "a.bin") member = f;
    }
    REQUIRE(!member.path.empty());

    auto make_stream = [&]() {
        nxrt::nup::Stream::Options options;
        options.spill_above = 1024;
        options.spill_dir = dir.string();
        auto stream = std::make_shared<nxrt::nup::Stream>(nup.string(), member, options);
        std::vector<uint8_t> head(4096);
        std::string read_err;
        if (!stream->read(0, head.data(), head.size(), &read_err)) {
            CHECK_MSG(false, read_err);
            return std::shared_ptr<nxrt::nup::Stream>();
        }
        CHECK(stream->spills());
        CHECK(stream->spilled() > 0);
        return stream;
    };
    auto temp_spills = [&]() {
        size_t n = 0;
        std::error_code dc;
        const stdfs::directory_iterator end;
        for (stdfs::directory_iterator it(dir, dc); !dc && it != end; it.increment(dc)) {
            if (it->path().filename().string().rfind("nxrt-nup-", 0) == 0) ++n;
        }
        return n;
    };
    PackedSpillCache::Streams evicted;
    auto add = [&](PackedSpillCache& cache, uint32_t idx, const std::shared_ptr<nxrt::nup::Stream>& stream) {
        CHECK(cache.insert_pinned(idx, stream, evicted));
        CHECK(evicted.empty());
        cache.release(idx, stream.get(), true, stream->spilled(), evicted);
        CHECK(evicted.empty());
    };

    // Entry limit 3 and a byte budget of four spills. Entry 1 is pinned by an active reader and becomes the oldest entry after
    // later inserts; inserting entry 4 skips it and evicts entry 2, the oldest unpinned entry.
    auto s1 = make_stream();
    REQUIRE(s1 != nullptr);
    const uint64_t one = s1->spilled();
    PackedSpillCache cache(one * 4u, 3);
    std::weak_ptr<nxrt::nup::Stream> w1 = s1;
    add(cache, 1, s1);
    s1.reset();
    auto held1 = cache.pin(1);
    REQUIRE(held1 != nullptr);
    CHECK(!w1.expired());
    auto s2 = make_stream();
    REQUIRE(s2 != nullptr);
    std::weak_ptr<nxrt::nup::Stream> w2 = s2;
    add(cache, 2, s2);
    s2.reset();
    auto s3 = make_stream();
    REQUIRE(s3 != nullptr);
    std::weak_ptr<nxrt::nup::Stream> w3 = s3;
    add(cache, 3, s3);
    s3.reset();
    CHECK_EQ(temp_spills(), 3u);
    auto s4 = make_stream();
    REQUIRE(s4 != nullptr);
    std::weak_ptr<nxrt::nup::Stream> w4 = s4;
    CHECK(cache.insert_pinned(4, s4, evicted));
    CHECK_EQ(evicted.size(), 1u);
    CHECK(evicted[0] && evicted[0]->spills());
    CHECK(evicted[0].get() == w2.lock().get());
    evicted.clear();
    CHECK(w2.expired());
    CHECK(!w1.expired() && !w3.expired() && !w4.expired());
    CHECK_EQ(temp_spills(), 3u);
    cache.release(4, s4.get(), true, s4->spilled(), evicted);
    CHECK(evicted.empty());
    evicted.clear();
    s4.reset();
    auto st = cache.stats();
    CHECK_EQ(st.files, 3u);
    CHECK_EQ(st.bytes, one * 3u);
    CHECK_EQ(st.evictions, 1u);

    // The active reader of entry 1 finishes; its entry stays under the limits and is now unpinned. The next insert over the
    // entry limit evicts entry 1 as the oldest unpinned entry.
    cache.release(1, held1.get(), true, one, evicted);
    CHECK(evicted.empty());
    held1.reset();
    CHECK(!w1.expired());
    auto s5 = make_stream();
    REQUIRE(s5 != nullptr);
    std::weak_ptr<nxrt::nup::Stream> w5 = s5;
    CHECK(cache.insert_pinned(5, s5, evicted));
    CHECK_EQ(evicted.size(), 1u);
    CHECK(evicted[0] && evicted[0].get() == w1.lock().get());
    evicted.clear();
    CHECK(w1.expired());
    CHECK(!w3.expired() && !w4.expired());
    cache.release(5, s5.get(), true, s5->spilled(), evicted);
    CHECK(evicted.empty());
    evicted.clear();
    s5.reset();
    CHECK_EQ(temp_spills(), 3u);
    st = cache.stats();
    CHECK_EQ(st.files, 3u);
    CHECK_EQ(st.bytes, one * 3u);
    CHECK_EQ(st.evictions, 2u);

    // Touching entry 3 through pin/release makes it recent, so inserting entry 6 evicts entry 4 instead.
    auto touch3 = cache.pin(3);
    REQUIRE(touch3 != nullptr);
    cache.release(3, touch3.get(), true, one, evicted);
    CHECK(evicted.empty());
    touch3.reset();
    auto s6 = make_stream();
    REQUIRE(s6 != nullptr);
    std::weak_ptr<nxrt::nup::Stream> w6 = s6;
    CHECK(cache.insert_pinned(6, s6, evicted));
    CHECK_EQ(evicted.size(), 1u);
    CHECK(evicted[0] && evicted[0].get() == w4.lock().get());
    evicted.clear();
    CHECK(w4.expired());
    CHECK(!w3.expired() && !w5.expired() && !w6.expired());
    cache.release(6, s6.get(), true, s6->spilled(), evicted);
    CHECK(evicted.empty());
    evicted.clear();
    s6.reset();
    st = cache.stats();
    CHECK_EQ(st.files, 3u);
    CHECK_EQ(st.bytes, one * 3u);
    CHECK_EQ(st.evictions, 3u);
    CHECK_EQ(temp_spills(), 3u);
    cache.clear(evicted);
    evicted.clear();
    CHECK_EQ(temp_spills(), 0u);
    CHECK(w3.expired() && w5.expired() && w6.expired());
    nxrt::config_clear();
    nxrt::services::reset_all();
    stdfs::remove_all(dir, ec);
}

NXTEST(rom_storage_packed_nup_streams_with_mods_and_no_overlay) {
    const stdfs::path dir = stdfs::temp_directory_path() / ("nxrt_svcfs_nupmod_" + std::to_string(GetCurrentProcessId()));
    std::error_code ec;
    stdfs::remove_all(dir, ec);
    stdfs::create_directories(dir, ec);
    const stdfs::path nup = dir / "game.nup";
    const std::string a(40000, 'a'), b(70000, 'b');
    write_bytes(nup, packed_nup(std::vector<uint8_t>(a.begin(), a.end()), std::vector<uint8_t>(b.begin(), b.end())));
    const stdfs::path mods = dir / "mods";
    const std::string mod_a = "mod-override";
    stdfs::create_directories(mods / "TestMod" / "romfs" / "d", ec);
    Fixture::write(mods / "TestMod" / "romfs" / "a.bin", mod_a);
    Fixture::write(mods / "TestMod" / "romfs" / "d" / "extra.bin", "extra");
    // The launcher writes this configuration: the package in [fs] romfs, mods beside it, no romfs_overlay key, and the streaming
    // engine markers in [engine]. Load it through the runtime's real ini parser rather than setting keys in code.
    const stdfs::path ini = dir / "emblemweave.ini";
    {
        std::ofstream out(ini, std::ios::binary | std::ios::trunc);
        out << "; Written by EmblemWeave.\n[fs]\nexefs = " << (dir / "exefs").string() << "\nromfs = " << nup.string()
            << "\nsave_dir = " << (dir / "save").string() << "\nmods = " << mods.string()
            << "\n[aoc]\ndir = \nexclude = \n[engine]\nbuilt_by = test\npacked_nup = 1\npacked_stream = 1\n";
    }
    nxrt::config_clear();
    REQUIRE(nxrt::config_load_file(ini.string().c_str()));
    nxrt::services::reset_all();
    {
        Session s = open_fsp();
        Reply r = s.call(200);                 // OpenDataStorageByCurrentProcess: a .nup is served as byte-addressed RomFS
        REQUIRE(r.ok());
        Session st = s.sub(r);
        REQUIRE(st.valid());

        // The same package and installed mod layer build a tree with two mod files (one replacement, one addition) beside the package's.
        nxrt::services::fs::RomfsImage probe;
        std::string err;
        const std::vector<nxrt::services::fs::RomfsOverlay> layers{{(mods / "TestMod" / "romfs").string(), "TestMod", true}};
        REQUIRE(probe.build(nup.string(), &err, layers));
        CHECK_EQ(probe.stats().files, 3u);
        CHECK_EQ(probe.stats().installed_mod_files, 2u);
        CHECK_EQ(probe.stats().mod_added_files, 1u);
        CHECK_EQ(st.call(4).get<int64_t>(0), static_cast<int64_t>(probe.size()));
        uint64_t off_a = 0, size_a = 0, off_b = 0, size_b = 0, off_extra = 0, size_extra = 0;
        REQUIRE(probe.file_extent("/a.bin", &off_a, &size_a));
        CHECK_EQ(size_a, mod_a.size());
        REQUIRE(probe.file_extent("/d/b.bin", &off_b, &size_b));
        CHECK_EQ(size_b, b.size());
        REQUIRE(probe.file_extent("/d/extra.bin", &off_extra, &size_extra));
        CHECK_EQ(size_extra, 5u);
        CHECK(!probe.file_extent("/missing", &off_a, &size_a));

        // The storage bytes at each extent match the mod or the package, and service reads agree.
        auto read_image = [&](uint64_t off, uint64_t size) {
            std::string out(static_cast<size_t>(size), '\0');
            Reply rr = st.call(0, Args().i64(static_cast<int64_t>(off)).i64(static_cast<int64_t>(size)).buf_b(out.data(), out.size()));
            if (!rr.ok()) return std::string();
            return out;
        };
        CHECK_EQ(read_image(off_a, size_a), mod_a);
        CHECK_EQ(read_image(off_b, size_b), b);
        CHECK_EQ(read_image(off_extra, size_extra), std::string("extra"));
        std::vector<uint8_t> got;
        REQUIRE(nxrt::services::read_romfs_file("/a.bin", got));
        CHECK_EQ(std::string(got.begin(), got.end()), mod_a);
        REQUIRE(nxrt::services::read_romfs_file("/d/extra.bin", got));
        CHECK_EQ(std::string(got.begin(), got.end()), std::string("extra"));
        REQUIRE(nxrt::services::read_romfs_file("/d/b.bin", got));
        CHECK_EQ(std::string(got.begin(), got.end()), b);
        CHECK(!nxrt::services::read_romfs_file("/missing", got));
        int64_t g_bytes = -1, g_files = -1;
        for (const auto& kv : nxrt::gauge_read_all()) {
            if (kv.first == "fs.romfs_packed_bytes") g_bytes = kv.second;
            else if (kv.first == "fs.romfs_packed_files") g_files = kv.second;
        }
        // Only /d/b.bin came from the package; the modded /a.bin was never decoded.
        CHECK_EQ(g_bytes, static_cast<int64_t>(b.size()));
        CHECK_EQ(g_files, 1);
    }
    nxrt::config_clear();
    nxrt::services::reset_all();
    stdfs::remove_all(dir, ec);
}

NXTEST(rom_storage_read_out_of_range) {
    Fixture f;
    Session s = open_fsp();
    Session st = s.sub(s.call(200));
    REQUIRE(st.valid());
    const int64_t total = st.call(4).get<int64_t>(0);
    char buf[16];
    CHECK_EQ(st.call(0, Args().i64(total - 8).i64(16).buf_b(buf, 16)).result, kOutOfRange);
    CHECK(st.call(0, Args().i64(total - 16).i64(16).buf_b(buf, 16)).ok());
    CHECK_EQ(st.call(1, Args().i64(0).i64(1).buf_a(buf, 1)).result, 0x313802u);   // writes to the RomFS are refused
}

NXTEST(rom_missing_folder_is_target_not_found) {
    Fixture f;
    nxrt::config_set("fs", "romfs", (f.dir / "does_not_exist").string().c_str());
    nxrt::services::reset_all();
    Session s = open_fsp();
    CHECK_EQ(s.call(200).result, kTargetNotFound);
}

NXTEST(rom_file_system_read_only) {
    Fixture f;
    Session s = open_fsp();
    Reply r = s.call(2);                     // OpenDataFileSystemByCurrentProcess
    REQUIRE(r.ok());
    Session fsys = s.sub(r);
    // GetEntryType
    r = fs_call_path(fsys, 7, "/a.bin");
    CHECK(r.ok());
    CHECK_EQ(r.get<uint32_t>(0), 1u);
    r = fs_call_path(fsys, 7, "/Worlds");
    CHECK_EQ(r.get<uint32_t>(0), 0u);
    CHECK_EQ(fs_call_path(fsys, 7, "/nope").result, kPathNotFound);
    // OpenFile + Read
    r = fs_call_path(fsys, 8, "/Worlds/b.pak", Args().u32(1));
    REQUIRE(r.ok());
    Session file = fsys.sub(r);
    char buf[16] = {};
    r = file.call(0, Args().u32(0).pad(4).i64(0).i64(16).buf_b(buf, 16));
    CHECK(r.ok());
    CHECK_EQ(r.get<uint64_t>(0), 3u);
    CHECK_EQ(std::string(buf, 3), std::string("bee"));
    CHECK_EQ(file.call(4).get<int64_t>(0), 3);
    // refuses writes
    CHECK_EQ(fs_call_path(fsys, 1, "/a.bin").result, 0x313802u);
    // OpenDirectory (files and directories), read entries
    r = fs_call_path(fsys, 9, "/", Args().u32(3));
    REQUIRE(r.ok());
    Session dir = fsys.sub(r);
    CHECK_EQ(dir.call(1).get<int64_t>(0), 2);
    std::vector<uint8_t> ents(0x310 * 4, 0xEE);
    r = dir.call(0, Args().buf_b(ents.data(), ents.size()));
    CHECK(r.ok());
    CHECK_EQ(r.get<int64_t>(0), 2);
    CHECK_EQ(std::string(reinterpret_cast<char*>(ents.data())), std::string("Worlds"));
    CHECK_EQ(ents[0x304], 0u);
    CHECK_EQ(std::string(reinterpret_cast<char*>(ents.data() + 0x310)), std::string("a.bin"));
    CHECK_EQ(ents[0x310 + 0x304], 1u);
    int64_t fsz;
    std::memcpy(&fsz, &ents[0x310 + 0x308], 8);
    CHECK_EQ(fsz, 1000);
}

// The data of the root's first file (a.bin in the fixture) read through the RomFS tables of IStorage `st`.
static std::string first_root_file(Session& st) {
    uint64_t f64[10] = {};
    if (!st.call(0, Args().i64(0).i64(0x50).buf_b(f64, 0x50)).ok()) return {};
    uint32_t root[6] = {};
    if (!st.call(0, Args().i64(static_cast<int64_t>(f64[3])).i64(24).buf_b(root, 24)).ok()) return {};
    uint8_t fe[0x28] = {};
    if (!st.call(0, Args().i64(static_cast<int64_t>(f64[7] + root[3])).i64(0x28).buf_b(fe, 0x28)).ok()) return {};
    uint64_t off, size;
    std::memcpy(&off, fe + 0x08, 8);
    std::memcpy(&size, fe + 0x10, 8);
    std::string data(static_cast<size_t>(size), '\0');
    if (size && !st.call(0, Args().i64(static_cast<int64_t>(f64[9] + off)).i64(static_cast<int64_t>(size)).buf_b(data.data(), size)).ok()) return {};
    return data;
}

NXTEST(rom_storage_with_mods) {
    Fixture f;
    nxrt::services::profile_reload();
    const stdfs::path mods = f.dir / "mods";
    std::error_code ec;
    char other[17];
    std::snprintf(other, sizeof other, "%016llX", static_cast<unsigned long long>(nxrt::services::profile().program_id + 0x10000));
    for (const char* m : {"01-first", "02-second", "_off", "zz-exefs-only"}) stdfs::create_directories(mods / m / "romfs", ec);
    stdfs::remove_all(mods / "zz-exefs-only" / "romfs", ec);
    stdfs::create_directories(mods / "zz-exefs-only" / "exefs", ec);
    stdfs::create_directories(mods / "contents" / other / "x" / "romfs", ec);
    Fixture::write(mods / "01-first" / "romfs" / "A.BIN", "first");      // case differs from the game's a.bin
    Fixture::write(mods / "02-second" / "romfs" / "a.bin", "second");    // sorted last: wins
    Fixture::write(mods / "_off" / "romfs" / "a.bin", "off");
    Fixture::write(mods / "contents" / other / "x" / "romfs" / "a.bin", "other title");
    nxrt::config_set("fs", "mods", mods.string().c_str());
    nxrt::services::reset_all();
    Session s = open_fsp();
    Session st = s.sub(s.call(200));
    REQUIRE(st.valid());
    CHECK_EQ(first_root_file(st), std::string("second"));
    // without mods the game's file is served
    nxrt::config_set("fs", "mods", (f.dir / "no_mods").string().c_str());
    nxrt::services::reset_all();
    Session s2 = open_fsp();
    Session st2 = s2.sub(s2.call(200));
    REQUIRE(st2.valid());
    CHECK_EQ(first_root_file(st2), std::string(1000, 'a'));
}

// #39: packed-package files are base game data, so their overlay sits below every installed mod. The order the facade builds is
// base RomFS, [fs] romfs_overlay, then installed mods in name order; this walks that order one layer at a time.
NXTEST(rom_storage_package_overlay_is_below_mods) {
    Fixture f;
    nxrt::services::profile_reload();
    const stdfs::path overlay = f.dir / "romfs-overlay";
    const stdfs::path mods = f.dir / "mods";
    const stdfs::path disabled = f.dir / "mods-disabled";
    std::error_code ec;
    stdfs::create_directories(overlay, ec);
    Fixture::write(overlay / "a.bin", "package-overlay");
    nxrt::config_set("fs", "romfs_overlay", overlay.string().c_str());

    auto root_file = [&]() -> std::string {
        nxrt::services::reset_all();
        Session s = open_fsp();
        const Reply r = s.call(200);
        if (!r.ok()) return {};
        Session st = s.sub(r);
        return st.valid() ? first_root_file(st) : std::string();
    };

    // 2. The package overlay replaces the base file.
    CHECK_EQ(root_file(), std::string("package-overlay"));

    for (const char* m : {"01-first", "02-second", "_off"}) stdfs::create_directories(mods / m / "romfs", ec);
    Fixture::write(mods / "01-first" / "romfs" / "a.bin", "mod-one");
    Fixture::write(mods / "02-second" / "romfs" / "a.bin", "mod-two");
    Fixture::write(mods / "_off" / "romfs" / "a.bin", "disabled");
    nxrt::config_set("fs", "mods", mods.string().c_str());
    // 3 and 4. A mod replaces the package overlay, and the last mod in name order wins.
    CHECK_EQ(root_file(), std::string("mod-two"));

    // 5. A mod disabled by its leading `_` is left out, restoring the package overlay underneath it.
    stdfs::create_directories(disabled / "_off" / "romfs", ec);
    Fixture::write(disabled / "_off" / "romfs" / "a.bin", "disabled");
    nxrt::config_set("fs", "mods", disabled.string().c_str());
    CHECK_EQ(root_file(), std::string("package-overlay"));

    // 1. With neither a package overlay nor a mod, the base RomFS file is visible.
    nxrt::config_set("fs", "romfs_overlay", "");
    nxrt::config_set("fs", "mods", (f.dir / "no_mods").string().c_str());
    CHECK_EQ(root_file(), std::string(1000, 'a'));
}

NXTEST(aoc_storage_by_data_id) {
    Fixture f;
    nxrt::services::profile_reload();
    const uint64_t id = nxrt::services::profile().program_id + 0x1001ull;
    char name[17];
    std::snprintf(name, sizeof name, "%016llX", static_cast<unsigned long long>(id));
    std::error_code ec;
    stdfs::create_directories(f.dir / "dlc" / name / "0" / "romfs", ec);
    Fixture::write(f.dir / "dlc" / name / "0" / "romfs" / "dlc1.txt", "x");
    nxrt::config_set("aoc", "dir", (f.dir / "dlc").string().c_str());
    Session s = open_fsp();
    // OpenDataStorageByDataId (cmd 202): u8 storage id, 7 bytes padding, u64 data id.
    Reply r = s.call(202, Args().u8(0).pad(7).u64(id));
    REQUIRE(r.ok());
    Session st = s.sub(r);
    REQUIRE(st.valid());
    CHECK(st.call(4).get<int64_t>(0) > 0x200);
    uint64_t hdr[10] = {};
    CHECK(st.call(0, Args().i64(0).i64(0x50).buf_b(hdr, 0x50)).ok());
    CHECK_EQ(hdr[0], 0x50u);
    CHECK_EQ(s.call(202, Args().u8(0).pad(7).u64(id + 1)).result, kTargetNotFound);   // not supplied
    // `[aoc] exclude` hides the pack from OpenDataStorageByDataId without
    // removing its files, matching aoc:u's disabled-pack behavior.
    nxrt::config_set("aoc", "exclude", name);
    nxrt::services::reset_all();
    Session excluded = open_fsp();
    CHECK_EQ(excluded.call(202, Args().u8(0).pad(7).u64(id)).result, kTargetNotFound);
    CHECK(stdfs::exists(f.dir / "dlc" / name / "0" / "romfs" / "dlc1.txt"));
    nxrt::config_set("aoc", "exclude", "");
}

NXTEST(sd_card_is_absent) {
    Fixture f;
    Session s = open_fsp();
    CHECK_EQ(s.call(18).result, kSdNoDevice);
    Session op = s.sub(s.call(400));
    REQUIRE(op.valid());
    Reply r = op.call(0);
    CHECK(r.ok());
    CHECK_EQ(r.get<uint8_t>(0), 0u);
    r = s.call(631);
    CHECK_EQ(r.get<uint8_t>(0), 0u);
}

NXTEST(save_open_missing_then_create_open_write_commit) {
    Fixture f;
    Session s = open_fsp();
    const std::vector<uint8_t> a = attr(1, 0x1111, 0x2222);
    CHECK_EQ(open_save(s, a).result, kTargetNotFound);
    CHECK(create_save(s, a, 4 << 20, 1 << 20).ok());
    CHECK_EQ(create_save(s, a, 4 << 20, 1 << 20).result, kPathExists);
    Reply r = open_save(s, a);
    REQUIRE(r.ok());
    {
        Session fsys = s.sub(r);
        CHECK(fs_call_path(fsys, 0, "/slot0", Args().u32(0).pad(4).i64(16)).ok());      // CreateFile(option, size)
        r = fs_call_path(fsys, 8, "/slot0", Args().u32(6));                                // write | append
        REQUIRE(r.ok());
        Session file = fsys.sub(r);
        const char data[16] = {'M', 'P', 'R', 'S', 'A', 'V', 'E', '0', 1, 2, 3, 4, 5, 6, 7, 8};
        CHECK(file.call(1, Args().u32(1).pad(4).i64(0).i64(16).buf_a(data, 16)).ok());    // Write with the flush option
        CHECK_EQ(file.call(1, Args().u32(0).pad(4).i64(16).i64(8).buf_a(data, 8)).ok(), true);
        CHECK(fsys.call(10).ok());                                                          // Commit
        CHECK(fs_call_path(fsys, 0, "/slot1", Args().u32(0).pad(4).i64(4)).ok());          // not committed
    }
    // both sessions closed: slot1 is gone, slot0 stays
    r = open_save(s, a);
    REQUIRE(r.ok());
    Session fsys = s.sub(r);
    Reply t = fs_call_path(fsys, 7, "/slot0");
    CHECK(t.ok());
    CHECK_EQ(t.get<uint32_t>(0), 1u);
    CHECK_EQ(fs_call_path(fsys, 7, "/slot1").result, kPathNotFound);
    r = fs_call_path(fsys, 8, "/slot0", Args().u32(1));
    REQUIRE(r.ok());
    Session file = fsys.sub(r);
    CHECK_EQ(file.call(4).get<int64_t>(0), 24);
    char buf[24] = {};
    CHECK(file.call(0, Args().u32(0).pad(4).i64(0).i64(24).buf_b(buf, 24)).ok());
    CHECK_EQ(std::string(buf, 8), std::string("MPRSAVE0"));
    // write without the append mode past the end
    r = fs_call_path(fsys, 8, "/slot0", Args().u32(2));
    Session w = fsys.sub(r);
    CHECK_EQ(w.call(1, Args().u32(0).pad(4).i64(20).i64(8).buf_a(buf, 8)).result, kNoAppend);
}

NXTEST(save_disk_layout_is_a_folder_under_save_dir) {
    Fixture f;
    Session s = open_fsp();
    CHECK(create_save(s, attr(1, 5, 6), 4 << 20, 1 << 20).ok());
    CHECK(stdfs::is_directory(f.save / "account" / "05000000000000000600000000000000"));
    CHECK(stdfs::exists(f.save / "account" / "05000000000000000600000000000000.meta"));
    CHECK(create_save(s, attr(3, 0, 0), 1 << 20, 1 << 18).ok());       // device save
    CHECK(stdfs::is_directory(f.save / "device"));
    CHECK(create_save(s, attr(5, 0, 0, 2), 1 << 20, 1 << 18).ok());    // cache storage index 2
    CHECK(stdfs::is_directory(f.save / "cache" / "2"));
}

// #77: the game's zstd wrapper turns a decoder error into an absurd copy size. The account Auto slot must therefore reach
// the guest only after its container and frame decode; an absent slot is a state the game already handles. The guard is a
// read gate: writing the slot (to replace or repair it) and unrelated save files stay open.
NXTEST(save_guard_slot_validator_accepts_only_a_decodable_slot) {
    const auto cb = nxrt::game::info().save_file_readable;
    REQUIRE(cb != nullptr);
    const std::vector<uint8_t> good = slot_with_payload(std::string(0x4000, 'A'));
    REQUIRE(!good.empty());
    CHECK(cb("save:account/11110000000000002222000000000000", "/000/Auto", good.data(), good.size()));
    std::vector<uint8_t> damaged = good;
    for (size_t i = 0; i < 48 && 0x124 + i < damaged.size(); ++i) damaged[0x124 + i] ^= 0xFF;
    CHECK(!cb("save:account/11110000000000002222000000000000", "/000/Auto", damaged.data(), damaged.size()));
    std::vector<uint8_t> bad_fnv = good;
    uint32_t payload_fnv = 0;
    std::memcpy(&payload_fnv, good.data() + 0x10C, sizeof payload_fnv);
    put_u32(bad_fnv, 0x10C, payload_fnv ^ 1u);
    CHECK(!cb("save:account/11110000000000002222000000000000", "/000/Auto", bad_fnv.data(), bad_fnv.size()));
    std::vector<uint8_t> bad_header = good;
    bad_header[8] ^= 0xFF;
    CHECK(!cb("save:account/11110000000000002222000000000000", "/000/Auto", bad_header.data(), bad_header.size()));
    // A known container with an unsupported frame type (not 3, zstd) is refused before the decoder runs.
    std::vector<uint8_t> unknown_type = good;
    put_u32(unknown_type, 0x110, 4);
    CHECK(!cb("save:account/11110000000000002222000000000000", "/000/Auto", unknown_type.data(), unknown_type.size()));
}

NXTEST(save_guard_validator_checks_every_game_slot_container) {
    const auto cb = nxrt::game::info().save_file_readable;
    REQUIRE(cb != nullptr);
    const char* label = "save:account/11110000000000002222000000000000";
    const std::vector<uint8_t> good = slot_with_payload(std::string(0x4000, 'B'));
    REQUIRE(!good.empty());
    const char* slots[] = {"/000/Auto", "/000/Chapter_Ism_0_2", "/000/Manual_Two", "/000/Save_3", "/000/Route_Ism"};
    for (const char* slot : slots) {
        CHECK(cb(label, slot, good.data(), good.size()));
        std::vector<uint8_t> damaged = good;
        damaged[0x124] ^= 0xFF;
        CHECK(!cb(label, slot, damaged.data(), damaged.size()));
    }
    // Global, metadata, unrelated names, stamped backups and other save labels are not slot files and stay untouched.
    const char* untouched[] = {"/000/Global", "/000/notes", "/000/Auto.orig", "/000/1795325701-Auto", "/001/Auto"};
    std::vector<uint8_t> damaged = good;
    damaged[0x124] ^= 0xFF;
    for (const char* path : untouched) {
        CHECK(cb(label, path, damaged.data(), damaged.size()));
        CHECK(cb("save:device/1111", "/000/Auto", damaged.data(), damaged.size()));
    }
    // Empty, short, header-only and malformed containers are refused before the decoder runs.
    CHECK(!cb(label, "/000/Auto", nullptr, 0));
    CHECK(!cb(label, "/000/Auto", good.data(), 0));
    CHECK(!cb(label, "/000/Auto", good.data(), 64));
    std::vector<uint8_t> header_only(0x124, 0);
    put_u32(header_only, 0, kSlotMagic);
    put_u32(header_only, 4, 0xE0);
    put_u32(header_only, 0x104, kSlotMagic);
    put_u32(header_only, 0x110, 3);
    put_u32(header_only, 8, fnv1a32(header_only.data() + 0x1F, 0xE0));
    CHECK(!cb(label, "/000/Auto", header_only.data(), header_only.size()));
    std::vector<uint8_t> zero_len = good;
    put_u32(zero_len, 0x108, 0);
    CHECK(!cb(label, "/000/Route_Ism", zero_len.data(), zero_len.size()));
    std::vector<uint8_t> short_frame = good;
    short_frame.pop_back();
    CHECK(!cb(label, "/000/Chapter_Ism_0_2", short_frame.data(), short_frame.size()));
    std::vector<uint8_t> bad_window = good;
    put_u32(bad_window, 4, static_cast<uint32_t>(bad_window.size()));
    CHECK(!cb(label, "/000/Auto", bad_window.data(), bad_window.size()));
}

// The guard validates a snapshot: changing the host slot after OpenFile validated it cannot make the guest read different
// (possibly damaged) bytes from the handle it received.
NXTEST(save_guard_reads_are_served_from_the_validated_snapshot) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 0x1111, 0x2222);
    REQUIRE(create_save(s, a, 4 << 20, 1 << 20).ok());
    const stdfs::path auto_path = f.save / "account" / "11110000000000002222000000000000" / "000" / "Auto";
    const std::vector<uint8_t> good = slot_with_payload(std::string(0x4000, 'C'));
    REQUIRE(!good.empty());
    write_bytes(auto_path, good);
    Reply mounted = open_save(s, a);
    REQUIRE(mounted.ok());
    Session fsys = s.sub(mounted);
    REQUIRE(fsys.valid());

    Reply opened = fs_call_path(fsys, 8, "/000/Auto", Args().u32(1));
    REQUIRE(opened.ok());
    Session file = fsys.sub(opened);
    REQUIRE(file.valid());

    // The slot changes on disk after validation, before the guest reads it.
    std::vector<uint8_t> damaged = good;
    damaged[0x124] ^= 0xFF;
    write_bytes(auto_path, damaged);
    std::vector<uint8_t> buf(good.size());
    Reply rd = file.call(0, Args().u32(0).pad(4).i64(0).i64(static_cast<int64_t>(good.size())).buf_b(buf.data(), buf.size()));
    REQUIRE(rd.ok());
    CHECK_EQ(rd.get<int64_t>(0), static_cast<int64_t>(good.size()));
    CHECK_MSG(buf == good, "the guest read bytes that were not the validated snapshot");
    CHECK_EQ(file.call(4).get<int64_t>(0), static_cast<int64_t>(good.size()));
    fsys.close();
}

NXTEST(save_guard_rejects_an_oversized_slot_before_reading) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 0x1111, 0x2222);
    REQUIRE(create_save(s, a, 4 << 20, 1 << 20).ok());
    const stdfs::path auto_path = f.save / "account" / "11110000000000002222000000000000" / "000" / "Auto";
    write_bytes(auto_path, {});
    std::error_code ec;
    stdfs::resize_file(auto_path, static_cast<std::uintmax_t>(68ll << 20) + 1, ec);
    REQUIRE(!ec);
    Reply mounted = open_save(s, a);
    REQUIRE(mounted.ok());
    Session fsys = s.sub(mounted);
    REQUIRE(fsys.valid());
    Reply rejected = fs_call_path(fsys, 8, "/000/Auto", Args().u32(1));
    CHECK_EQ(rejected.result, kPathNotFound);
    fsys.close();
}

// A pending or malformed marker leaves recovery incomplete, so the save service refuses to mount the account save rather
// than exposing a partly applied committed folder.
NXTEST(save_mount_refuses_an_unrecovered_marker) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 0x1111, 0x2222);
    REQUIRE(create_save(s, a, 4 << 20, 1 << 20).ok());
    const stdfs::path root = f.save / "account" / "11110000000000002222000000000000";
    const stdfs::path marker = stdfs::path(root.string() + ".commit");
    {
        std::ofstream m(marker, std::ios::binary);
        m << "W " << (root.string() + ".work.4000000000") << "\n";
        m << "R " << root.string() << "\n";
        m << "X not-a-step\n";
    }
    CHECK_EQ(open_save(s, a).result, kGenericFailure);
    CHECK(stdfs::exists(marker));
    std::error_code ec;
    stdfs::remove(marker, ec);
    REQUIRE(!ec);
    Reply mounted = open_save(s, a);
    REQUIRE(mounted.ok());
    Session fsys = s.sub(mounted);
    CHECK(fsys.valid());
}

NXTEST(save_guard_rejects_a_damaged_autosave_but_not_other_save_files) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 0x1111, 0x2222);
    REQUIRE(create_save(s, a, 4 << 20, 1 << 20).ok());
    const stdfs::path dir = f.save / "account" / "11110000000000002222000000000000" / "000";
    const stdfs::path auto_path = dir / "Auto";
    const std::vector<uint8_t> good = slot_with_payload(std::string(0x4000, 'A'));
    REQUIRE(!good.empty());
    write_bytes(auto_path, good);

    Reply r = open_save(s, a);
    REQUIRE(r.ok());
    Session fsys = s.sub(r);
    REQUIRE(fsys.valid());
    r = fs_call_path(fsys, 8, "/000/Auto", Args().u32(1));
    REQUIRE(r.ok());
    {
        Session file = fsys.sub(r);
        CHECK_EQ(file.call(4).get<int64_t>(0), static_cast<int64_t>(good.size()));
    }

    // The reported failure: a frame that native zstd rejects. The game sees the same "no autosave" path as a moved file.
    std::vector<uint8_t> damaged = good;
    for (size_t i = 0; i < 48 && 0x124 + i < damaged.size(); ++i) damaged[0x124 + i] ^= 0xFF;
    write_bytes(auto_path, damaged);
    Reply damaged_open = fs_call_path(fsys, 8, "/000/Auto", Args().u32(1));
    CHECK_EQ(damaged_open.result, kPathNotFound);
    Reply damaged_read_write = fs_call_path(fsys, 8, "/000/Auto", Args().u32(3));
    CHECK_EQ(damaged_read_write.result, kPathNotFound);

    // The guard is only for reads: replacing the damaged slot by opening it for write is still allowed.
    {
        Reply wr = fs_call_path(fsys, 8, "/000/Auto", Args().u32(2));
        CHECK(wr.ok());
        Session w = fsys.sub(wr);
    }

    // A chapter or Route_* slot is opened from the save menu; a damaged one must not reach the decoder either.
    write_bytes(dir / "Chapter_Good", good);
    write_bytes(dir / "Route_Good", good);
    for (const char* name : {"/000/Chapter_Good", "/000/Route_Good"}) {
        Reply opened = fs_call_path(fsys, 8, name, Args().u32(1));
        REQUIRE(opened.ok());
        Session file = fsys.sub(opened);
        CHECK_EQ(file.call(4).get<int64_t>(0), static_cast<int64_t>(good.size()));
    }
    for (const char* name : {"/000/Chapter_Bad", "/000/Route_Bad"}) {
        write_bytes(dir / name, damaged);
        Reply rejected = fs_call_path(fsys, 8, name, Args().u32(1));
        CHECK_EQ(rejected.result, kPathNotFound);
    }

    // Another save file with the same bytes is not a slot and must not be hidden.
    write_bytes(dir / "Global", damaged);
    {
        Reply global_open = fs_call_path(fsys, 8, "/000/Global", Args().u32(1));
        CHECK(global_open.ok());
        Session global_file = fsys.sub(global_open);
    }

    // A declared frame length that does not match the frame is rejected too.
    std::vector<uint8_t> bad_length = good;
    put_u32(bad_length, 0x108, static_cast<uint32_t>(bad_length.size() - 0x124 - 1));
    write_bytes(auto_path, bad_length);
    Reply bad_length_open = fs_call_path(fsys, 8, "/000/Auto", Args().u32(1));
    CHECK_EQ(bad_length_open.result, kPathNotFound);

    // Restoring the original bytes restores the open once the uncommitted write session is gone, so the guard did not
    // alter or consume the file.
    fsys.close();
    write_bytes(auto_path, good);
    r = open_save(s, a);
    REQUIRE(r.ok());
    Session reopened = s.sub(r);
    REQUIRE(reopened.valid());
    Reply restored_open = fs_call_path(reopened, 8, "/000/Auto", Args().u32(1));
    CHECK(restored_open.ok());
    Session restored_file = reopened.sub(restored_open);
}

NXTEST(save_info_reader_lists_saves) {
    Fixture f;
    Session s = open_fsp();
    CHECK(create_save(s, attr(1, 0xAA, 0xBB), 4 << 20, 1 << 20).ok());
    Reply r = s.call(61, Args().u8(1));      // OpenSaveDataInfoReaderBySaveDataSpaceId
    REQUIRE(r.ok());
    Session rd = s.sub(r);
    std::vector<uint8_t> infos(0x60 * 4, 0);
    r = rd.call(0, Args().buf_b(infos.data(), infos.size()));
    CHECK(r.ok());
    CHECK_EQ(r.get<int64_t>(0), 1);
    CHECK_EQ(infos[9], 1u);                   // type: account
    uint64_t hi, size;
    std::memcpy(&hi, &infos[0x10], 8);
    std::memcpy(&size, &infos[0x30], 8);
    CHECK_EQ(hi, 0xAAu);
    CHECK_EQ(size, static_cast<uint64_t>(4 << 20));
    r = rd.call(0, Args().buf_b(infos.data(), infos.size()));
    CHECK_EQ(r.get<int64_t>(0), 0);           // exhausted
}

NXTEST(save_delete_by_attribute) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 7, 8);
    CHECK(create_save(s, a, 1 << 20, 1 << 18).ok());
    Args args;
    args.u8(1).pad(7).bytes(a.data(), a.size());
    CHECK(s.call(28, args).ok());
    CHECK_EQ(open_save(s, a).result, kTargetNotFound);
    CHECK_EQ(s.call(28, args).result, kTargetNotFound);
}

NXTEST(save_on_sd_space_has_no_device) {
    Fixture f;
    Session s = open_fsp();
    CHECK_EQ(open_save(s, attr(1, 1, 1), 4).result, kSdNoDevice);
}

NXTEST(account_save_api) {
    Fixture f;
    bool created = false;
    int64_t size = 0, journal = 0;
    CHECK_EQ(nxrt::services::fsapi::account_save_size(1, 2, &size, &journal), kTargetNotFound);
    CHECK_EQ(nxrt::services::fsapi::ensure_account_save(1, 2, &created), 0u);
    CHECK(created);
    CHECK_EQ(nxrt::services::fsapi::ensure_account_save(1, 2, &created), 0u);
    CHECK(!created);
    CHECK_EQ(nxrt::services::fsapi::account_save_size(1, 2, &size, &journal), 0u);
    CHECK_EQ(size, static_cast<int64_t>(nxrt::services::profile().account_save_size));   // the registered game's control.nacp sizes
    CHECK_EQ(journal, static_cast<int64_t>(nxrt::services::profile().account_save_journal));
    // the same save is then openable through fsp-srv with the attribute the SDK builds for MountSaveData
    Session s = open_fsp();
    CHECK(open_save(s, attr(1, 1, 2)).ok());
}

NXTEST(multi_commit_manager_opens) {
    Fixture f;
    Session s = open_fsp();
    const auto a = attr(1, 3, 4);
    CHECK(create_save(s, a, 1 << 20, 1 << 18).ok());
    Session fsys = s.sub(open_save(s, a));
    REQUIRE(fsys.valid());
    CHECK(fs_call_path(fsys, 2, "/d").ok());
    // IMultiCommitManager::Add takes the file system as an object argument: the interface travels as a move handle
    Session mgr = s.sub(s.call(1200));
    REQUIRE(mgr.valid());
    // (Add / Commit are exercised through the file system's own Commit: the manager only forwards)
    CHECK(fsys.call(10).ok());
    CHECK(stdfs::is_directory(f.save / "account" / "03000000000000000400000000000000" / "d"));
}

// Runs as `nxrt_tests --child play_config_probe <emblemweave.ini> <active add-on id> <excluded add-on id>`: loads the
// launcher's normal Play configuration through the real ini parser, then checks the packed .nup, mod layer and add-on
// content through the fsp service and that the configuration has no extracted overlay. Returns 0 only on success.
NXTEST_CHILD(play_config_probe) {
    if (argc < 3) {
        std::fprintf(stderr, "play-config probe: expected <emblemweave.ini> <active-dlc-id> <excluded-dlc-id>\n");
        return 2;
    }
    nxsvc::Env env;
    const stdfs::path ini = argv[0];
    const uint64_t active = std::strtoull(argv[1], nullptr, 16);
    const uint64_t excluded = std::strtoull(argv[2], nullptr, 16);
    bool ok = true;
    auto check = [&](bool condition, const std::string& message) {
        if (!condition) {
            std::fprintf(stderr, "play-config probe: %s\n", message.c_str());
            ok = false;
        }
    };
    nxrt::config_clear();
    check(nxrt::config_load_file(ini.string().c_str()), "could not load " + ini.string());
    check(!nxrt::config_has("fs", "romfs_overlay"), "the configuration names a romfs_overlay");
    check(nxrt::config_get_str("engine", "packed_stream") == "1", "the configuration is not marked as streaming");
    const std::string romfs = nxrt::config_get_str("fs", "romfs");
    const std::string mods = nxrt::config_get_str("fs", "mods");
    const std::string aoc = nxrt::config_get_str("aoc", "dir");
    const std::string exclude = nxrt::config_get_str("aoc", "exclude");
    check(romfs.size() >= 4 && romfs.compare(romfs.size() - 4, 4, ".nup") == 0, "fs.romfs does not name a .nup package");
    nxrt::services::reset_all();
    Session s = nxsvc::connect("fsp-srv");
    if (!s.valid()) {
        check(false, "fsp-srv did not connect");
        return 1;
    }
    check(s.call(1, Args().with_pid().u64(0)).ok(), "SetCurrentProcess failed");
    // The main RomFS storage serves the mod layer over the packed package.
    Reply main = s.call(200);
    check(main.ok(), "OpenDataStorageByCurrentProcess failed");
    if (main.ok()) {
        Session st = s.sub(main);
        nxrt::services::fs::RomfsImage probe;
        std::string err;
        const stdfs::path modrom = stdfs::u8path(mods) / "TestMod" / "romfs";
        const std::vector<nxrt::services::fs::RomfsOverlay> layers{{modrom.string(), "TestMod", true}};
        const bool built = probe.build(romfs, &err, layers);
        check(built, "the package and mods did not build a RomFS image: " + err);
        if (built) {
            check(st.call(4).get<int64_t>(0) == static_cast<int64_t>(probe.size()),
                  "the mounted storage size does not match the package and mod image");
            uint64_t off_a = 0, size_a = 0, off_b = 0, size_b = 0, off_extra = 0, size_extra = 0;
            check(probe.file_extent("/a.bin", &off_a, &size_a), "the mod override /a.bin is missing");
            check(probe.file_extent("/d/b.bin", &off_b, &size_b), "the package file /d/b.bin is missing");
            check(probe.file_extent("/d/extra.bin", &off_extra, &size_extra), "the mod-added /d/extra.bin is missing");
            auto storage_read = [&](uint64_t off, uint64_t size, const char* what) {
                std::string data(static_cast<size_t>(size), '\0');
                Reply rr = st.call(0, Args().i64(static_cast<int64_t>(off)).i64(static_cast<int64_t>(size)).buf_b(data.data(), data.size()));
                if (!rr.ok()) {
                    check(false, std::string("storage read failed for ") + what);
                    return std::string();
                }
                return data;
            };
            check(storage_read(off_a, size_a, "/a.bin") == "mod-override", "the mod override was not served");
            check(storage_read(off_b, size_b, "/d/b.bin") == "packed-from-nup", "the packed NUP file was not served");
            check(storage_read(off_extra, size_extra, "/d/extra.bin") == "mod-extra", "the mod-added file was not served");
            std::vector<uint8_t> got;
            check(nxrt::services::read_romfs_file("/a.bin", got) && std::string(got.begin(), got.end()) == "mod-override",
                  "read_romfs_file did not apply the mod override");
            check(nxrt::services::read_romfs_file("/d/b.bin", got) && std::string(got.begin(), got.end()) == "packed-from-nup",
                  "read_romfs_file did not read the packed NUP entry");
            check(nxrt::services::read_romfs_file("/d/extra.bin", got) && std::string(got.begin(), got.end()) == "mod-extra",
                  "read_romfs_file missed the mod-added file");
            int64_t packed_bytes = -1, packed_files = -1;
            for (const auto& kv : nxrt::gauge_read_all()) {
                if (kv.first == "fs.romfs_packed_bytes") packed_bytes = kv.second;
                else if (kv.first == "fs.romfs_packed_files") packed_files = kv.second;
            }
            check(packed_files == 1 && packed_bytes == static_cast<int64_t>(std::strlen("packed-from-nup")),
                  "the packed gauge does not show one decoded NUP member");
        }
    }
    char active_name[17] = {};
    std::snprintf(active_name, sizeof active_name, "%016llX", static_cast<unsigned long long>(active));
    char excluded_name[17] = {};
    std::snprintf(excluded_name, sizeof excluded_name, "%016llX", static_cast<unsigned long long>(excluded));
    check(exclude == excluded_name, "[aoc] exclude does not name the disabled pack");
    // The active add-on pack mounts and serves its files; the disabled pack does not mount but its files remain.
    Reply active_storage = s.call(202, Args().u8(0).pad(7).u64(active));
    check(active_storage.ok(), "the active DLC did not mount");
    if (active_storage.ok()) {
        Session ast = s.sub(active_storage);
        nxrt::services::fs::RomfsImage image;
        std::string err;
        const stdfs::path aoc_rom = stdfs::u8path(aoc) / active_name / "0" / "romfs";
        const bool built = image.build(aoc_rom.string(), &err);
        check(built, "the active DLC RomFS did not build: " + err);
        if (built) {
            uint64_t off = 0, size = 0;
            check(image.file_extent("/dlc_active.txt", &off, &size), "the active DLC file is missing");
            std::string data(static_cast<size_t>(size), '\0');
            Reply rr = ast.call(0, Args().i64(static_cast<int64_t>(off)).i64(static_cast<int64_t>(size)).buf_b(data.data(), data.size()));
            check(rr.ok() && data == "active-dlc", "the active DLC file did not read");
        }
    }
    Reply excluded_storage = s.call(202, Args().u8(0).pad(7).u64(excluded));
    check(excluded_storage.result == kTargetNotFound, "the excluded DLC was still served");
    check(stdfs::exists(stdfs::u8path(aoc) / excluded_name / "0" / "romfs" / "dlc_excluded.txt"),
          "the excluded DLC files were removed");
    nxrt::config_clear();
    nxrt::services::reset_all();
    return ok ? 0 : 1;
}
