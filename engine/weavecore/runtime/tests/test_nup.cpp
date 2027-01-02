// SPDX-License-Identifier: GPL-3.0-or-later
// .nup package tests portable to Windows and Linux: the reader, the RomFS image built from a package, and the read timing of a
// packed member (first touch versus a full sequential pass).
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <system_error>
#include <thread>
#include <vector>

#include <zstd.h>

#include "../src/services/fs_romfs.h"
#include "nup_test_util.h"
#include "nxrt/nup.h"
#include "test_framework.h"

NXTEST_GROUP(nup)

namespace {

using nxrt::services::fs::RomfsImage;
using Clock = std::chrono::steady_clock;

struct TempDir {
    std::filesystem::path root;
    TempDir() {
        static std::atomic<unsigned> seq{0};
        std::error_code ec;
        root = std::filesystem::temp_directory_path(ec) /
               ("nxrt_nup_" + std::to_string(Clock::now().time_since_epoch().count()) + "_" + std::to_string(seq++));
        std::filesystem::create_directories(root, ec);
    }
    ~TempDir() {
        std::error_code ec;
        std::filesystem::remove_all(root, ec);
    }
};

std::string utf8(const std::filesystem::path& p) {
    const std::u8string u = p.u8string();
    return std::string(reinterpret_cast<const char*>(u.data()), u.size());
}

void put(std::vector<uint8_t>& v, size_t o, uint64_t x, int n) {
    for (int i = 0; i < n; i++) v[o + i] = static_cast<uint8_t>(x >> (8 * i));
}

std::vector<uint8_t> pattern(size_t n, uint32_t seed) {
    std::vector<uint8_t> v(n);
    for (size_t i = 0; i < n; i++) v[i] = static_cast<uint8_t>(i * 131u + seed * 17u + (i >> 9) * 7u);
    return v;
}

std::vector<uint8_t> zstd_compress(const std::vector<uint8_t>& src) {
    std::vector<uint8_t> out(ZSTD_compressBound(src.size()));
    const size_t n = ZSTD_compress(out.data(), out.size(), src.data(), src.size(), 3);
    if (ZSTD_isError(n)) return {};
    out.resize(n);
    return out;
}

// One base package with a single RomFS folder holding the given members. Each member is stored as one zstd frame when `packed`.
std::vector<uint8_t> make_nup(const std::vector<std::pair<std::string, std::vector<uint8_t>>>& members, bool packed,
                              bool split_frames = false) {
    std::vector<std::vector<uint8_t>> stored;
    for (const auto& [name, data] : members) {
        (void)name;
        if (!packed) {
            stored.push_back(data);
        } else if (split_frames && data.size() >= 2) {
            const size_t mid = data.size() / 2;
            std::vector<uint8_t> two = zstd_compress(std::vector<uint8_t>(data.begin(), data.begin() + mid));
            const std::vector<uint8_t> second = zstd_compress(std::vector<uint8_t>(data.begin() + mid, data.end()));
            two.insert(two.end(), second.begin(), second.end());
            stored.push_back(std::move(two));
        } else {
            stored.push_back(zstd_compress(data));
        }
    }
    std::string pool = "romfs";
    std::vector<uint32_t> name_off;
    for (const auto& [name, data] : members) {
        (void)data;
        name_off.push_back(static_cast<uint32_t>(pool.size()));
        pool += name;
    }
    const size_t dirs = 2, files = members.size(), slots = 1 + files;
    const size_t dir_at = 0x30 + 0x40;
    const size_t file_at = dir_at + 0x18 * dirs;
    const size_t child_at = file_at + 0x50 * files;
    const size_t pool_at = child_at + 4 * slots;
    const size_t toc_size = pool_at + pool.size();
    const size_t blob = (0x80 + toc_size + 15) & ~size_t(15);
    std::vector<uint64_t> offsets;
    size_t cursor = blob;
    for (const auto& s : stored) {
        offsets.push_back(cursor);
        cursor = (cursor + s.size() + 15) & ~size_t(15);
    }
    const size_t total = cursor;
    std::vector<uint8_t> v(total, 0);
    std::memcpy(v.data(), "NUP\x01", 4);
    put(v, 0x04, 0x80, 2);
    put(v, 0x06, 1, 2);
    put(v, 0x08, 0x80, 8);
    put(v, 0x10, toc_size, 8);
    put(v, 0x38, blob, 8);
    put(v, 0x40, total, 8);
    put(v, 0x48, 1, 4);
    const size_t t = 0x80;
    std::memcpy(v.data() + t, "TOC\x01", 4);
    put(v, t + 4, 1, 4);
    put(v, t + 8, dirs, 8);
    put(v, t + 0x10, files, 8);
    put(v, t + 0x18, pool_at, 8);
    put(v, t + 0x20, pool.size(), 8);
    // Package: title id, root 0, no ExeFS, RomFS 1, version 1, base.
    put(v, t + 0x30 + 0x08, 0, 4);
    put(v, t + 0x30 + 0x0C, 0xFFFFFFFFu, 4);
    put(v, t + 0x30 + 0x10, 1, 4);
    put(v, t + 0x30 + 0x14, 1, 4);
    // Directory records: name offset, length, first child, count.
    const uint32_t dir_rec[2][4] = {{0, 5, 0, 1}, {0, 0, 1, static_cast<uint32_t>(files)}};
    for (size_t i = 0; i < dirs; i++)
        for (int k = 0; k < 4; k++) put(v, t + dir_at + 0x18 * i + 4 * k, dir_rec[i][k], 4);
    for (size_t i = 0; i < files; i++) {
        const size_t r = t + file_at + 0x50 * i;
        put(v, r, name_off[i], 4);
        put(v, r + 4, members[i].first.size(), 4);
        put(v, r + 8, members[i].second.size(), 8);
        put(v, r + 0x10, offsets[i], 8);
        put(v, r + 0x18, stored[i].size(), 8);
        v[r + 0x40] = packed ? 1 : 0;
        put(v, t + child_at + 4 * (1 + i), 2 + i, 4);
    }
    put(v, t + child_at, 1, 4);
    std::memcpy(v.data() + t + pool_at, pool.data(), pool.size());
    for (size_t i = 0; i < files; i++) std::memcpy(v.data() + offsets[i], stored[i].data(), stored[i].size());
    nup_test::set_toc_digest(v);
    return v;
}

void write_bytes(const std::filesystem::path& path, const std::vector<uint8_t>& bytes) {
    std::ofstream f(path, std::ios::binary | std::ios::trunc);
    f.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
}

double ms_since(Clock::time_point t0) {
    return std::chrono::duration<double, std::milli>(Clock::now() - t0).count();
}

uint64_t spill_bytes(const std::filesystem::path& dir) {
    uint64_t total = 0;
    std::error_code ec;
    if (!std::filesystem::exists(dir, ec)) return 0;
    for (const auto& entry : std::filesystem::directory_iterator(dir, ec)) {
        if (!entry.is_regular_file(ec)) continue;
        std::ifstream f(entry.path(), std::ios::binary | std::ios::ate);
        if (f) total += static_cast<uint64_t>(f.tellg());
    }
    return total;
}

uint32_t spill_file_count(const std::filesystem::path& dir) {
    uint32_t count = 0;
    std::error_code ec;
    if (!std::filesystem::exists(dir, ec)) return 0;
    for (const auto& entry : std::filesystem::directory_iterator(dir, ec)) {
        if (entry.is_regular_file(ec)) ++count;
    }
    return count;
}

std::vector<uint8_t> noise(size_t n, uint32_t seed) {
    std::vector<uint8_t> v(n);
    uint32_t x = seed * 2654435761u + 1u;
    for (size_t i = 0; i < n; ++i) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        v[i] = static_cast<uint8_t>(x);
    }
    return v;
}

}  // namespace

// A 64 MiB compressed member: a tiny first read must not pay for the whole file, and the following pieces must still match.
NXTEST(packed_large_first_read_and_stream) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(64u << 20, 5);
    const std::vector<uint8_t> bytes = make_nup({{"big.bin", content}}, true);
    const auto path = t.root / "big.nup";
    write_bytes(path, bytes);

    RomfsImage img;
    std::string err;
    const auto build_t0 = Clock::now();
    REQUIRE(img.build(utf8(path), &err));
    const double build_ms = ms_since(build_t0);

    uint64_t off = 0, size = 0;
    REQUIRE(img.file_extent("/big.bin", &off, &size));
    CHECK_EQ(size, content.size());

    std::vector<uint8_t> head(4096);
    const auto head_t0 = Clock::now();
    REQUIRE(img.read(off, head.data(), head.size()));
    const double head_ms = ms_since(head_t0);
    CHECK(std::memcmp(head.data(), content.data(), head.size()) == 0);
    // Only the blocks reached by the read are charged to the cache, not the member's full decoded size.
    const auto partial = img.stats();
    CHECK_EQ(partial.packed_cache_files, 1u);
    CHECK_EQ(partial.packed_cache_bytes, uint64_t{256 * 1024});
    CHECK(partial.packed_cache_bytes < size);

    std::vector<uint8_t> got(size);
    const auto full_t0 = Clock::now();
    constexpr size_t kChunk = 64 * 1024;
    for (size_t at = 0; at < size; at += kChunk) {
        const size_t n = std::min(kChunk, static_cast<size_t>(size) - at);
        REQUIRE(img.read(off + at, got.data() + at, n));
    }
    const double full_ms = ms_since(full_t0);
    CHECK(got == content);

    const auto st = img.stats();
    std::printf("BENCH nup: open %.3f ms, first 4 KiB %.3f ms, full 64 MiB in 64 KiB reads %.3f ms, retained %llu bytes in %u file(s)\n",
                build_ms, head_ms, full_ms, static_cast<unsigned long long>(st.packed_cache_bytes), st.packed_cache_files);
    CHECK_EQ(st.packed_cache_files, 1u);
    CHECK_EQ(st.packed_cache_bytes, size);
    CHECK_EQ(st.packed_cache_peak, size);

    // Repeated, random and concurrent small reads after the member is decoded exercise the cached path without decoding again.
    constexpr size_t kQueries = 500, kSmall = 4096;
    std::vector<uint64_t> offsets(kQueries);
    uint32_t rng = 0x12345678u;
    for (size_t i = 0; i < kQueries; ++i) {
        rng = rng * 1664525u + 1013904223u;
        offsets[i] = rng % (content.size() - kSmall + 1);
    }
    std::vector<uint8_t> small(kSmall);
    const auto random_t0 = Clock::now();
    for (size_t i = 0; i < kQueries; ++i) {
        REQUIRE(img.read(off + offsets[i], small.data(), small.size()));
        if (std::memcmp(small.data(), content.data() + offsets[i], small.size()) != 0) {
            CHECK(false);
            break;
        }
    }
    const double random_ms = ms_since(random_t0);
    const auto repeat_t0 = Clock::now();
    for (size_t i = 0; i < kQueries; ++i) {
        REQUIRE(img.read(off + kSmall, small.data(), small.size()));
    }
    const double repeat_ms = ms_since(repeat_t0);
    std::atomic<int> failures{0};
    const auto conc_t0 = Clock::now();
    std::vector<std::thread> readers;
    for (uint32_t tid = 0; tid < 4; ++tid) {
        readers.emplace_back([&, tid] {
            std::vector<uint8_t> got(kSmall);
            for (uint32_t i = 0; i < 100; ++i) {
                const uint64_t q = ((static_cast<uint64_t>(i) * 40503u + tid * 997u) % (content.size() - kSmall));
                if (!img.read(off + q, got.data(), got.size()) || std::memcmp(got.data(), content.data() + q, got.size()) != 0)
                    ++failures;
            }
        });
    }
    for (auto& th : readers) th.join();
    const double conc_ms = ms_since(conc_t0);
    CHECK_EQ(failures.load(), 0);
    std::printf("BENCH nup reads: partial cache after first 4 KiB %llu bytes; %zu random 4 KiB %.3f ms, repeated 4 KiB %.3f ms, 4x100 concurrent 4 KiB %.3f ms\n",
                static_cast<unsigned long long>(partial.packed_cache_bytes), kQueries, random_ms, repeat_ms, conc_ms);
}

// A sparse read above the first MiB stays in 256 KiB blocks with bounded read-ahead; a member large enough for 8 MiB blocks
// still serves concurrent readers correctly and charges the exact full size once decoded.
NXTEST(large_member_sparse_and_concurrent_reads_keep_accounting) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(12u << 20, 73);
    const auto path = t.root / "large.nup";
    write_bytes(path, make_nup({{"large.bin", content}}, true));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    REQUIRE(list.romfs.size() == 1u);
    nxrt::nup::Stream::Options options;
    options.spill_above = UINT64_MAX;
    options.spill_dir = utf8(t.root / "spill");
    constexpr uint64_t kAt = 2u << 20;
    {
        nxrt::nup::Stream sparse(utf8(path), list.romfs[0], options);
        std::vector<uint8_t> peek(4096);
        REQUIRE(sparse.read(kAt, peek.data(), peek.size(), &err));
        CHECK(std::memcmp(peek.data(), content.data() + kAt, peek.size()) == 0);
        CHECK(sparse.decoded() >= kAt + peek.size());
        CHECK(sparse.decoded() <= kAt + peek.size() + 256 * 1024);
        CHECK(sparse.memory() >= sparse.decoded());
        CHECK(sparse.memory() <= kAt + 512 * 1024);
        CHECK(sparse.memory() < content.size());
    }
    {
        nxrt::nup::Stream shared(utf8(path), list.romfs[0], options);
        constexpr size_t kChunk = 64 * 1024;
        std::vector<uint8_t> chunk(kChunk), head(4096);
        REQUIRE(shared.read(0, head.data(), head.size(), &err));
        // A long contiguous prefix arms the 8 MiB block above the first MiB; the charge stays bounded by the prefix plus one
        // large block rather than the whole member.
        for (size_t at = 0; at < (2u << 20); at += kChunk) {
            REQUIRE(shared.read(at, chunk.data(), kChunk, &err));
            if (std::memcmp(chunk.data(), content.data() + at, kChunk) != 0) CHECK(false);
        }
        CHECK(shared.memory() >= uint64_t{9} * 1024 * 1024);
        CHECK(shared.memory() < content.size());

        std::atomic<int> failures{0};
        std::vector<std::thread> readers;
        for (uint32_t tid = 0; tid < 4; ++tid) {
            readers.emplace_back([&, tid] {
                std::vector<uint8_t> got(4096);
                std::string local_err;
                for (uint32_t i = 0; i < 80; ++i) {
                    const uint64_t q = ((static_cast<uint64_t>(i) * 40503u + tid * 997u) % (content.size() - got.size() + 1));
                    if (!shared.read(q, got.data(), got.size(), &local_err) ||
                        std::memcmp(got.data(), content.data() + q, got.size()) != 0) {
                        ++failures;
                        return;
                    }
                }
            });
        }
        for (size_t at = 2u << 20; at < content.size(); at += kChunk) {
            const size_t n = std::min(kChunk, content.size() - at);
            REQUIRE(shared.read(at, chunk.data(), n, &err));
            if (std::memcmp(chunk.data(), content.data() + at, n) != 0) {
                CHECK(false);
                break;
            }
        }
        for (auto& th : readers) th.join();
        CHECK_EQ(failures.load(), 0);
        CHECK_EQ(shared.decoded(), content.size());
        CHECK_EQ(shared.memory(), content.size());
    }
}

// A member larger than the spill threshold decodes into a temporary file only as far as reads reach, serves random ranges, and
// removes the temporary file when the stream goes away.
NXTEST(stream_spills_only_the_prefix_read_and_cleans_up) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(2u << 20, 9);
    const std::vector<uint8_t> bytes = make_nup({{"big.bin", content}}, true);
    const auto path = t.root / "big.nup";
    write_bytes(path, bytes);
    const std::filesystem::path spill_dir = t.root / "spill";

    nxrt::nup::File file;
    std::string err;
    {
        nxrt::nup::Content content_list;
        REQUIRE(nxrt::nup::open(utf8(path), content_list, &err));
        REQUIRE(content_list.romfs.size() == 1u);
        file = content_list.romfs[0];
    }
    {
        nxrt::nup::Stream::Options options;
        options.spill_above = 64 * 1024;
        options.spill_dir = utf8(spill_dir);
        nxrt::nup::Stream stream(utf8(path), file, options);
        std::string err;
        std::vector<uint8_t> head(4096), tail(4096);
        REQUIRE(stream.read(0, head.data(), head.size(), &err));
        CHECK(std::memcmp(head.data(), content.data(), head.size()) == 0);
        CHECK(stream.spills());
        CHECK(stream.decoded() >= head.size());
        CHECK(stream.decoded() < content.size());
        // The temporary file grows only as far as the reads have decoded, not to the member's full size.
        const uint64_t after_head = spill_bytes(spill_dir);
        CHECK(after_head >= head.size());
        CHECK(after_head <= 64 * 1024);
        CHECK(after_head < content.size());

        const uint64_t mid_off = content.size() / 2;
        std::vector<uint8_t> mid(4096);
        REQUIRE(stream.read(mid_off, mid.data(), mid.size(), &err));
        CHECK(std::memcmp(mid.data(), content.data() + mid_off, mid.size()) == 0);
        const uint64_t after_mid = spill_bytes(spill_dir);
        CHECK(after_mid > after_head);
        CHECK(after_mid <= mid_off + mid.size());
        CHECK(after_mid < content.size());

        REQUIRE(stream.read(content.size() - tail.size(), tail.data(), tail.size(), &err));
        CHECK(std::memcmp(tail.data(), content.data() + content.size() - tail.size(), tail.size()) == 0);

        std::vector<uint8_t> got(content.size());
        REQUIRE(stream.read(0, got.data(), got.size(), &err));
        CHECK(got == content);
        CHECK_EQ(stream.decoded(), content.size());
        // The temporary file is gone with the stream.
    }
    CHECK_EQ(spill_file_count(spill_dir), 0u);

    // A raw (unpacked) member is served by positioned reads and never spills.
    const std::vector<uint8_t> raw = make_nup({{"raw.bin", content}}, false);
    const auto raw_path = t.root / "raw.nup";
    write_bytes(raw_path, raw);
    nxrt::nup::Content raw_list;
    REQUIRE(nxrt::nup::open(utf8(raw_path), raw_list, &err));
    nxrt::nup::Stream::Options raw_options;
    raw_options.spill_above = 1024;
    raw_options.spill_dir = utf8(spill_dir);
    nxrt::nup::Stream raw_stream(utf8(raw_path), raw_list.romfs[0], raw_options);
    std::vector<uint8_t> got(content.size());
    REQUIRE(raw_stream.read(0, got.data(), got.size(), &err));
    CHECK(got == content);
    CHECK(!raw_stream.spills());
}

NXTEST(stream_concurrent_readers_share_one_decode) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(1u << 20, 17);
    const auto path = t.root / "shared.nup";
    write_bytes(path, make_nup({{"shared.bin", content}}, true));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    nxrt::nup::Stream::Options options;
    options.spill_above = 32 * 1024;
    options.spill_dir = utf8(t.root / "spill");
    nxrt::nup::Stream stream(utf8(path), list.romfs[0], options);
    std::atomic<int> failures{0};
    std::vector<std::thread> threads;
    for (uint32_t tid = 0; tid < 4; ++tid) {
        threads.emplace_back([&, tid] {
            std::string local_err;
            for (uint32_t i = 0; i < 200; ++i) {
                const uint64_t off = ((static_cast<uint64_t>(i) * 40503u + tid * 997u) % (content.size() - 8192));
                std::vector<uint8_t> got(4096);
                if (!stream.read(off, got.data(), got.size(), &local_err) ||
                    std::memcmp(got.data(), content.data() + off, got.size()) != 0) {
                    ++failures;
                    return;
                }
            }
        });
    }
    for (auto& th : threads) th.join();
    CHECK_EQ(failures.load(), 0);
    // Readers that stop short of the end have not validated the rest; a read of the tail completes it.
    std::vector<uint8_t> tail(4096);
    REQUIRE(stream.read(content.size() - tail.size(), tail.data(), tail.size(), &err));
    CHECK(std::memcmp(tail.data(), content.data() + content.size() - tail.size(), tail.size()) == 0);
    CHECK_EQ(stream.decoded(), content.size());
}

// Validation: the TOC digest and a cyclic directory tree are rejected instead of trusting a damaged package.
NXTEST(package_rejects_bad_digest_and_directory_cycle) {
    TempDir t;
    const std::vector<uint8_t> bytes = make_nup({{"a.bin", pattern(4096, 1)}}, true);
    const size_t toc = 0x80;

    std::vector<uint8_t> bad_digest = bytes;
    bad_digest[toc + 0x10] ^= 0x01;
    const auto bad_path = t.root / "bad_digest.nup";
    write_bytes(bad_path, bad_digest);
    nxrt::nup::Content list;
    std::string err;
    CHECK(!nxrt::nup::open(utf8(bad_path), list, &err));
    CHECK(err.find("SHA-256") != std::string::npos);

    // Header version and TOC magic are checked before anything is trusted.
    std::vector<uint8_t> bad_header = bytes;
    put(bad_header, 0x06, 2, 2);
    const auto header_path = t.root / "bad_header.nup";
    write_bytes(header_path, bad_header);
    err.clear();
    CHECK(!nxrt::nup::open(utf8(header_path), list, &err));

    // Make the root folder contain itself: slot 0 points back to directory 0.
    std::vector<uint8_t> cycle = bytes;
    const size_t dir_at = toc + 0x30 + 0x40;
    const size_t child_at = dir_at + 0x18 * 2 + 0x50;
    put(cycle, dir_at + 8, 0, 4);
    put(cycle, dir_at + 12, 1, 4);
    put(cycle, child_at, 0, 4);
    nup_test::set_toc_digest(cycle);
    const auto cycle_path = t.root / "cycle.nup";
    write_bytes(cycle_path, cycle);
    err.clear();
    CHECK(!nxrt::nup::open(utf8(cycle_path), list, &err));
    CHECK(err.find("cycle") != std::string::npos || err.find("folder") != std::string::npos);

    // A TOC with a bad magic number is rejected even when its digest matches.
    std::vector<uint8_t> bad_magic = bytes;
    bad_magic[toc] ^= 0x01;
    nup_test::set_toc_digest(bad_magic);
    const auto magic_path = t.root / "bad_magic.nup";
    write_bytes(magic_path, bad_magic);
    err.clear();
    CHECK(!nxrt::nup::open(utf8(magic_path), list, &err));
}

// An independent fixture (written by the format crate's Python generator) checks the production SHA-256 and parser against
// bytes this test file did not build. It also checks the test helper's SHA-256 against the standard vector for "abc".
NXTEST(runtime_opens_the_independent_tiny_fixture) {
    const uint8_t abc[] = {'a', 'b', 'c'};
    const auto digest = nup_test::sha256(abc, sizeof(abc));
    static constexpr uint8_t kAbc[32] = {0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
                                         0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad};
    CHECK(std::memcmp(digest.data(), kAbc, sizeof(kAbc)) == 0);

    const std::filesystem::path fixture = std::filesystem::path(__FILE__).parent_path() / ".." / ".." / ".." / ".." / "crates" /
                                          "ew-format" / "tests" / "fixtures" / "tiny.nup";
    REQUIRE(std::filesystem::exists(fixture));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(fixture), list, &err));
    REQUIRE(list.exefs.size() == 1u);
    REQUIRE(list.romfs.size() == 1u);
    CHECK(list.exefs[0].path == "main");
    CHECK(list.romfs[0].path == "data.bin");
    std::vector<uint8_t> main_bytes, data_bytes;
    REQUIRE(nxrt::nup::read_file(utf8(fixture), list.exefs[0], main_bytes, &err));
    REQUIRE(nxrt::nup::read_file(utf8(fixture), list.romfs[0], data_bytes, &err));
    CHECK(std::string(main_bytes.begin(), main_bytes.end()) == "MAIN\n");
    CHECK(std::string(data_bytes.begin(), data_bytes.end()) == "GAME\n");
}

// A member stored as two concatenated zstd frames decodes continuously through both frames, for partial and random reads too.
NXTEST(multi_frame_member_decodes_all_frames) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(256 * 1024, 21);
    const auto path = t.root / "frames.nup";
    write_bytes(path, make_nup({{"split.bin", content}}, true, true));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    nxrt::nup::Stream::Options options;
    options.spill_above = 64 * 1024;
    options.spill_dir = utf8(t.root / "spill");
    nxrt::nup::Stream stream(utf8(path), list.romfs[0], options);
    std::vector<uint8_t> head(1000), cross(2000), tail(512);
    REQUIRE(stream.read(0, head.data(), head.size(), &err));
    CHECK(std::memcmp(head.data(), content.data(), head.size()) == 0);
    CHECK(stream.decoded() < content.size());
    const uint64_t cross_off = content.size() / 2 - 1000;   // the frame boundary is at content.size() / 2
    REQUIRE(stream.read(cross_off, cross.data(), cross.size(), &err));
    CHECK(std::memcmp(cross.data(), content.data() + cross_off, cross.size()) == 0);
    const uint64_t tail_off = content.size() - tail.size();
    REQUIRE(stream.read(tail_off, tail.data(), tail.size(), &err));
    CHECK(std::memcmp(tail.data(), content.data() + tail_off, tail.size()) == 0);
    // A read back inside the decoded prefix stays valid after the tail read.
    std::vector<uint8_t> again(1000);
    REQUIRE(stream.read(0, again.data(), again.size(), &err));
    CHECK(again == head);
    std::vector<uint8_t> got(content.size());
    REQUIRE(stream.read(0, got.data(), got.size(), &err));
    CHECK(got == content);
    CHECK_EQ(stream.decoded(), content.size());
    CHECK(!stream.failed());
}

// A recorded decoded size that does not match the frame fails when the last byte is read.
NXTEST(stream_rejects_recorded_size_mismatch) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(64 * 1024, 4);
    const std::vector<uint8_t> bytes = make_nup({{"a.bin", content}}, true);
    const size_t file_at = 0x80 + 0x30 + 0x40 + 0x18 * 2;
    for (int delta : {-1, 1}) {
        std::vector<uint8_t> mismatched = bytes;
        const uint64_t recorded = static_cast<uint64_t>(static_cast<int64_t>(content.size()) + delta);
        put(mismatched, file_at + 8, recorded, 8);
        nup_test::set_toc_digest(mismatched);
        const auto path = t.root / (delta < 0 ? "smaller.nup" : "larger.nup");
        write_bytes(path, mismatched);
        nxrt::nup::Content list;
        std::string err;
        REQUIRE(nxrt::nup::open(utf8(path), list, &err));
        nxrt::nup::Stream::Options options;
        options.spill_above = 1024;
        options.spill_dir = utf8(t.root / "spill");
        nxrt::nup::Stream stream(utf8(path), list.romfs[0], options);
        std::vector<uint8_t> out(static_cast<size_t>(recorded));
        CHECK(!stream.read(0, out.data(), out.size(), &err));
        CHECK(!err.empty());
    }
}

// A read that has already decoded the prefix can still close the package between calls; a failed read leaves the stream failed and
// removes its spill file. Moving the package away after a prefix read proves the handle was closed: the next decode cannot open it.
NXTEST(stream_closes_package_handle_between_decodes) {
    TempDir t;
    const std::vector<uint8_t> content = noise(2u << 20, 41);
    const auto path = t.root / "random.nup";
    write_bytes(path, make_nup({{"random.bin", content}}, true));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    nxrt::nup::Stream::Options options;
    options.spill_above = 64 * 1024;
    options.spill_dir = utf8(t.root / "spill");
    {
        nxrt::nup::Stream stream(utf8(path), list.romfs[0], options);
        std::vector<uint8_t> head(4096);
        REQUIRE(stream.read(0, head.data(), head.size(), &err));
        CHECK(std::memcmp(head.data(), content.data(), head.size()) == 0);
        CHECK(!stream.failed());
        const auto moved = t.root / "moved.nup";
        std::error_code ec;
        std::filesystem::rename(path, moved, ec);
        REQUIRE(!ec);
        std::vector<uint8_t> middle(4096);
        CHECK(!stream.read(content.size() / 2, middle.data(), middle.size(), &err));
        CHECK(stream.failed());
        // A failed stream releases its spill file at once and rejects every later read, even an empty one, instead of returning
        // partial or fabricated data.
        CHECK_EQ(spill_file_count(t.root / "spill"), 0u);
        err.clear();
        CHECK(!stream.read(0, head.data(), head.size(), &err));
        CHECK(!err.empty());
        err.clear();
        CHECK(!stream.read(0, head.data(), 0, &err));
        CHECK(!err.empty());
        std::filesystem::rename(moved, path, ec);
        REQUIRE(!ec);
    }
    CHECK_EQ(spill_file_count(t.root / "spill"), 0u);
    nxrt::nup::Stream fresh(utf8(path), list.romfs[0], options);
    std::vector<uint8_t> all(content.size());
    REQUIRE(fresh.read(0, all.data(), all.size(), &err));
    CHECK(all == content);
    CHECK(!fresh.failed());
}

// Stored members open and close the package for each call; removing the package between calls fails the next read.
NXTEST(stored_stream_opens_per_read_and_rejects_after_loss) {
    TempDir t;
    const std::vector<uint8_t> content = noise(256 * 1024, 43);
    const auto path = t.root / "stored.nup";
    write_bytes(path, make_nup({{"stored.bin", content}}, false));
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    nxrt::nup::Stream stream(utf8(path), list.romfs[0], {});
    std::vector<uint8_t> head(4096);
    REQUIRE(stream.read(0, head.data(), head.size(), &err));
    CHECK(std::memcmp(head.data(), content.data(), head.size()) == 0);
    CHECK(!stream.spills());
    const auto moved = t.root / "moved.nup";
    std::error_code ec;
    std::filesystem::rename(path, moved, ec);
    REQUIRE(!ec);
    CHECK(!stream.read(0, head.data(), head.size(), &err));
    CHECK(stream.failed());
    CHECK(!stream.read(0, head.data(), head.size(), &err));
    std::filesystem::rename(moved, path, ec);
    REQUIRE(!ec);
    nxrt::nup::Stream fresh(utf8(path), list.romfs[0], {});
    std::vector<uint8_t> all(content.size());
    REQUIRE(fresh.read(0, all.data(), all.size(), &err));
    CHECK(all == content);
}

// Spill files left behind by an interrupted run are removed when a new spill is created; recent files, another run's live file and
// unrelated files are left alone.
NXTEST(spill_sweep_removes_stale_temporary_files) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(512 * 1024, 51);
    const auto path = t.root / "sweep.nup";
    write_bytes(path, make_nup({{"sweep.bin", content}}, true));
    const std::filesystem::path spill_dir = t.root / "spill";
    std::filesystem::create_directories(spill_dir);
    const auto stale = spill_dir / "nxrt-nup-111-1-0.tmp";
    const auto recent = spill_dir / "nxrt-nup-222-2-0.tmp";
    const auto unrelated = spill_dir / "keep.txt";
    for (const auto& p : {stale, recent, unrelated}) {
        std::ofstream f(p, std::ios::binary);
        f << "old";
    }
    std::filesystem::last_write_time(stale, std::filesystem::file_time_type::clock::now() - std::chrono::hours(48));
    std::filesystem::last_write_time(recent, std::filesystem::file_time_type::clock::now() - std::chrono::minutes(5));

    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(path), list, &err));
    {
        nxrt::nup::Stream::Options options;
        options.spill_above = 1024;
        options.spill_dir = utf8(spill_dir);
        nxrt::nup::Stream stream(utf8(path), list.romfs[0], options);
        std::vector<uint8_t> head(4096);
        REQUIRE(stream.read(0, head.data(), head.size(), &err));
        CHECK(stream.spills());
    }
    CHECK(!std::filesystem::exists(stale));
    CHECK(std::filesystem::exists(recent));
    CHECK(std::filesystem::exists(unrelated));
    CHECK_EQ(spill_file_count(spill_dir), 2u);
}

// Corrupt compressed bytes and an extent that ends before its recorded decoded size fail the read cleanly and clean up spill files.
NXTEST(stream_rejects_corrupt_and_truncated_extents) {
    TempDir t;
    const std::vector<uint8_t> content = pattern(128 * 1024, 3);
    const std::vector<uint8_t> bytes = make_nup({{"a.bin", content}}, true);
    const size_t file_at = 0x80 + 0x30 + 0x40 + 0x18 * 2;
    const uint64_t extent_off = [&] {
        uint64_t x = 0;
        std::memcpy(&x, bytes.data() + file_at + 0x10, 8);
        return x;
    }();
    const uint64_t stored = [&] {
        uint64_t x = 0;
        std::memcpy(&x, bytes.data() + file_at + 0x18, 8);
        return x;
    }();
    REQUIRE(stored > 8);

    std::vector<uint8_t> corrupt = bytes;
    for (uint64_t i = 0; i < stored; ++i) corrupt[extent_off + i] ^= 0x5A;
    const auto corrupt_path = t.root / "corrupt.nup";
    write_bytes(corrupt_path, corrupt);
    nxrt::nup::Content list;
    std::string err;
    REQUIRE(nxrt::nup::open(utf8(corrupt_path), list, &err));
    {
        nxrt::nup::Stream::Options options;
        options.spill_above = 1024;
        options.spill_dir = utf8(t.root / "spill");
        nxrt::nup::Stream stream(utf8(corrupt_path), list.romfs[0], options);
        std::vector<uint8_t> out(content.size());
        CHECK(!stream.read(0, out.data(), out.size(), &err));
        CHECK(!err.empty());
        CHECK(stream.failed());
        CHECK_EQ(spill_file_count(t.root / "spill"), 0u);
        std::string later_err;
        CHECK(!stream.read(0, out.data(), out.size(), &later_err));
        CHECK(!later_err.empty());
        later_err.clear();
        CHECK(!stream.read(0, out.data(), 0, &later_err));
        CHECK(!later_err.empty());
    }
    CHECK_EQ(spill_file_count(t.root / "spill"), 0u);

    std::vector<uint8_t> truncated = bytes;
    put(truncated, file_at + 0x18, stored / 2, 8);
    nup_test::set_toc_digest(truncated);
    const auto truncated_path = t.root / "truncated.nup";
    write_bytes(truncated_path, truncated);
    REQUIRE(nxrt::nup::open(utf8(truncated_path), list, &err));
    nxrt::nup::Stream::Options options;
    options.spill_above = 1024;
    options.spill_dir = utf8(t.root / "spill");
    {
        nxrt::nup::Stream stream(utf8(truncated_path), list.romfs[0], options);
        std::vector<uint8_t> out(content.size());
        err.clear();
        CHECK(!stream.read(0, out.data(), out.size(), &err));
        CHECK(!err.empty());
        CHECK(stream.failed());
        CHECK_EQ(spill_file_count(t.root / "spill"), 0u);
        CHECK(!stream.read(0, out.data(), 0, &err));
    }
    CHECK_EQ(spill_file_count(t.root / "spill"), 0u);
}
