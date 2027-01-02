// SPDX-License-Identifier: GPL-3.0-or-later
// Shader cache (src/gfx/nvn/nvn_shaders.{h,cpp}): SHA-1 vectors, the control section, the cache's failure path, and the
// full offline cache: every block of the corpus manifest is looked up through shader_cache() and checked against the
// manifest (size, hash, stage, constants) and against the harness's results.tsv record (reflected bindings).
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <sstream>
#include <string>
#include <thread>
#include <vector>
#ifdef _WIN32
#include <process.h>
#else
#include <unistd.h>
#endif

#include "nvn_shaders.h"
#include "nxrt/config.h"
#include "test_framework.h"
#include "project_root.h"
NXTEST_GROUP(gfx_nvn_shaders)

using namespace nxrt::nvn::be;
namespace fs = std::filesystem;

namespace {

const std::string kCorpusDirStr = nxtest::project_path("work/shader_cache/corpus_code");
const char* kCorpusDir = kCorpusDirStr.c_str();

bool read_file(const fs::path& p, std::string& out) {
    std::ifstream f(p, std::ios::binary);
    if (!f) return false;
    std::ostringstream s;
    s << f.rdbuf();
    out = s.str();
    return true;
}

std::vector<std::string> split(const std::string& s, char sep) {
    std::vector<std::string> out;
    std::string cur;
    std::istringstream in(s);
    while (std::getline(in, cur, sep)) out.push_back(cur);
    if (!s.empty() && s.back() == sep) out.push_back("");
    return out;
}

std::vector<std::string> sorted_tokens(const std::string& s) {
    std::vector<std::string> t;
    for (auto& x : split(s, ' '))
        if (!x.empty()) t.push_back(x);
    std::sort(t.begin(), t.end());
    return t;
}

// The control section of a block as the corpus files hold it (0x880 bytes), zeroed except what is set.
void make_control(uint8_t* ctrl, uint32_t code_size, uint32_t const_offset, uint32_t const_size) {
    std::memset(ctrl, 0, 0x880);
    auto put = [&](size_t off, uint32_t v) { std::memcpy(ctrl + off, &v, 4); };
    put(0, kShaderControlMagic);
    put(0x6f8, 0x100);
    put(0x6fc, const_size);
    put(0x700, const_offset);
    put(0x704, code_size);
    put(0x708, 0x30);
    put(0x748, 8);
    put(0x74c, 4);
    put(0x750, 2);
}

}  // namespace

NXTEST(sha1_standard_vectors) {
    CHECK_EQ(sha1_hex("", 0), std::string("da39a3ee5e6b4b0d3255bfef95601890afd80709"));
    CHECK_EQ(sha1_hex("abc", 3), std::string("a9993e364706816aba3e25717850c26c9cd0d89d"));
    const std::string two_block = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    CHECK_EQ(sha1_hex(two_block.data(), two_block.size()), std::string("84983e441c3bd26ebaae4aa1f95129e5e54670f1"));
    // One million 'a', fed in uneven pieces to exercise the buffering.
    Sha1 s;
    std::string a(1000000, 'a');
    size_t off = 0, step = 1;
    while (off < a.size()) {
        size_t n = std::min(step, a.size() - off);
        s.update(a.data() + off, n);
        off += n;
        step = step * 7 % 131 + 1;
    }
    uint8_t d[20];
    s.finish(d);
    char hex[41];
    for (int i = 0; i < 20; i++) std::snprintf(hex + 2 * i, 3, "%02x", d[i]);
    CHECK_EQ(std::string(hex), std::string("34aa973cd4c4daa4f61eeb2bdbad27316534016f"));
}

// Numbers in a harness record that do not fit an int are refused (the parser used a 32-bit long and overflowed before its range check).
NXTEST(harness_numbers_out_of_range) {
    std::vector<HarnessResource> r;
    CHECK(parse_harness_resources("cb2147483647=s0b1", r));
    CHECK_EQ(r.size(), size_t(1));
    if (!r.empty()) CHECK_EQ(r[0].bank, 2147483647);
    CHECK(!parse_harness_resources("cb2147483648=s0b1", r));
    CHECK(!parse_harness_resources("cb4294967297=s0b1", r));      // wrapped to 1 with a 32-bit accumulator
    CHECK(!parse_harness_resources("cb99999999999=s0b1", r));
    CHECK(!parse_harness_resources("sb[c0+0x100000000]=s0b1", r));
}

NXTEST(shader_hash_is_sha1_prefix) {
    CHECK_EQ(shader_hash(reinterpret_cast<const uint8_t*>("abc"), 3), std::string("a9993e364706816a"));
}

NXTEST(read_control_fields) {
    uint8_t ctrl[0x880];
    make_control(ctrl, 0x1400, 0x1300, 0x18);
    ShaderControl c = read_control(ctrl);
    CHECK(c.valid);
    CHECK_EQ(c.code_size, 0x1400u);
    CHECK_EQ(c.const_offset, 0x1300u);
    CHECK_EQ(c.const_size, 0x18u);
    CHECK_EQ(c.program_start, 0x30u);
    CHECK_EQ(c.program_size, 0x100u);
    CHECK_EQ(c.local_size[0], 8u);
    CHECK_EQ(c.local_size[1], 4u);
    CHECK_EQ(c.local_size[2], 2u);
    std::memset(ctrl, 0, sizeof ctrl);
    CHECK(!read_control(ctrl).valid);
}

NXTEST(read_control_on_first_corpus_block) {
    std::string manifest, code, ctrl;
    if (!read_file(fs::path(kCorpusDir) / "manifest.tsv", manifest)) {
        nxtest::skip("corpus manifest missing");
        return;
    }
    auto lines = split(manifest, '\n');
    if (lines.size() < 2) {
        nxtest::skip("corpus manifest empty");
        return;
    }
    auto head = split(lines[0], '\t');
    auto row = split(lines[1], '\t');
    auto col = [&](const char* name) {
        for (size_t i = 0; i < head.size(); i++)
            if (head[i] == name) return row[i];
        return std::string();
    };
    if (!read_file(fs::path(kCorpusDir) / col("code_file"), code) ||
        !read_file(fs::path(kCorpusDir) / col("ctrl_file"), ctrl) || ctrl.size() < 0x880) {
        nxtest::skip("corpus files missing");
        return;
    }
    ShaderControl c = read_control(reinterpret_cast<const uint8_t*>(ctrl.data()));
    CHECK(c.valid);
    CHECK_EQ(uint64_t(c.code_size), uint64_t(code.size()));
    CHECK_EQ(uint64_t(c.const_offset), std::stoull(col("const_off"), nullptr, 16));
    CHECK_EQ(uint64_t(c.const_size), std::stoull(col("const_size"), nullptr, 16));
    CHECK_EQ(uint64_t(c.program_start), std::stoull(col("program_start"), nullptr, 16));
}

NXTEST(cache_missing_directory_fails_quietly) {
    ShaderCache c;
    CHECK(!c.open("no/such/shader/cache"));
    CHECK(!c.is_open());
    uint8_t code[64] = {}, ctrl[0x880];
    make_control(ctrl, sizeof code, 0, 0);
    CHECK(c.find(code, ctrl) == nullptr);
    CHECK(c.find_by_hash("0123456789abcdef") == nullptr);
    CHECK_EQ(c.loaded(), size_t(0));
    CHECK_EQ(c.missing(), size_t(0));
}

NXTEST(cache_rejects_malformed_control) {
    ShaderCache c;
    uint8_t code[64] = {}, ctrl[0x880] = {};  // no magic
    CHECK(c.find(code, ctrl) == nullptr);
    CHECK(c.find(nullptr, ctrl) == nullptr);
}

NXTEST(corpus_all_blocks_through_shader_cache) {
    std::string manifest;
    if (!read_file(fs::path(kCorpusDir) / "manifest.tsv", manifest)) {
        nxtest::skip("corpus manifest missing");
        return;
    }
    if (!shader_cache().is_open()) {
        nxtest::skip("shader cache not open (no results.tsv in the configured or default folder)");
        return;
    }
    const fs::path dir(kCorpusDir);
    const std::string cache_dir = shader_cache().dir();
    std::string tsv;
    if (!read_file(fs::path(cache_dir) / "results.tsv", tsv)) {
        nxtest::skip("results.tsv unreadable");
        return;
    }
    std::unordered_map<std::string, std::string> resources;
    parse_results_tsv(tsv, resources);

    std::vector<std::string> head, failures, unknown;
    size_t rows = 0, found = 0, mismatches = 0, bindings = 0, with_storage = 0;
    std::map<std::string, size_t> stages, sources;
    auto fail_row = [&](const std::string& id, const std::string& why) {
        if (mismatches++ < 10) failures.push_back(id + ": " + why);
    };
    for (const std::string& raw : split(manifest, '\n')) {
        std::string line = raw;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        auto cells = split(line, '\t');
        if (cells.size() < 13) continue;
        if (head.empty()) {
            head = cells;
            continue;
        }
        auto col = [&](const char* name) {
            for (size_t i = 0; i < head.size(); i++)
                if (head[i] == name) return cells[i];
            return std::string();
        };
        rows++;
        const std::string id = col("id"), hash = col("code_sha1_16"), stage = col("stage");
        std::string code, ctrl;
        if (!read_file(dir / col("code_file"), code) || !read_file(dir / col("ctrl_file"), ctrl) || ctrl.size() < 0x880) {
            fail_row(id, "code or control file missing");
            continue;
        }
        const auto* cb = reinterpret_cast<const uint8_t*>(code.data());
        const auto* cc = reinterpret_cast<const uint8_t*>(ctrl.data());
        ShaderControl sc = read_control(cc);
        if (!sc.valid) {
            fail_row(id, "control magic");
            continue;
        }
        if (sc.code_size != code.size() || sc.code_size != std::stoul(col("code_size"), nullptr, 16)) {
            fail_row(id, "code size at control +0x704 differs from the file");
            continue;
        }
        if (shader_hash(cb, sc.code_size) != hash) {
            fail_row(id, "shader_hash(code) differs from code_sha1_16");
            continue;
        }
        const ShaderInfo* info = shader_cache().find(cb, cc);
        if (!info) {
            fail_row(id, "not found in the cache");
            continue;
        }
        found++;
        if (found == 1) {  // the same block again returns the same ShaderInfo, and find_by_hash sees it
            CHECK(shader_cache().find(cb, cc) == info);
            CHECK(shader_cache().find_by_hash(hash) == info);
        }
        if (info->hash != hash) fail_row(id, "ShaderInfo.hash differs");
        if (stage_name(info->stage) != stage) fail_row(id, "stage " + std::string(stage_name(info->stage)) + " vs " + stage);
        if (info->constants.size() != std::stoul(col("const_size"), nullptr, 16) ||
            info->constants.size() != sc.const_size)
            fail_row(id, "constant data length differs from const_size");
        auto rec = resources.find(hash);
        if (rec == resources.end()) {
            fail_row(id, "no results.tsv record");
        } else {
            std::string mine = describe_like_harness(info->refl);
            if (sorted_tokens(mine) != sorted_tokens(rec->second))
                fail_row(id, "reflected \"" + mine + "\" vs harness \"" + rec->second + "\"");
        }
        stages[stage_name(info->stage)]++;
        bool storage = false;
        for (const auto& b : info->refl.bindings) {
            bindings++;
            sources[source_name(b.nvn.source)]++;
            if (b.nvn.source == NvnSource::Unknown) {
                unknown.push_back(id + " set" + std::to_string(b.set) + " binding" + std::to_string(b.binding) + " " +
                                  b.name);
                fail_row(id, "binding " + b.name + " has no NVN meaning");
            }
            if (b.type == DescriptorType::StorageBuffer) storage = true;
        }
        if (storage) with_storage++;
    }

    std::printf("corpus: %zu blocks checked, %zu found in %s, %zu mismatches, %zu bindings, %zu blocks with storage "
                "buffers\n",
                rows, found, cache_dir.c_str(), mismatches, bindings, with_storage);
    for (auto& [k, v] : stages) std::printf("  stage %-9s %zu\n", k.c_str(), v);
    for (auto& [k, v] : sources) std::printf("  binding %-28s %zu\n", k.c_str(), v);
    for (auto& u : unknown) std::printf("  UNKNOWN meaning: %s\n", u.c_str());
    for (auto& f : failures) std::printf("  FAIL %s\n", f.c_str());
    std::printf("  loaded %zu, missing %zu\n", shader_cache().loaded(), shader_cache().missing());
    CHECK(rows > 0);
    CHECK_EQ(found, rows);
    CHECK_EQ(mismatches, size_t(0));
}

// Every supported module in the configured cache, loaded through the runtime's own cache path. The corpus manifest this
// group usually uses is the small stand-in; the large Linux cache is checked with NXRT_NVN_SHADER_CACHE pointing at it.
// The module count is the distinct hash count, not the 45k manifest rows that name the same blocks.
NXTEST(cache_all_supported_modules_load) {
    if (!shader_cache().is_open()) {
        nxtest::skip("shader cache not open (no results.tsv in the configured or default folder)");
        return;
    }
    std::string tsv;
    if (!read_file(fs::path(shader_cache().dir()) / "results.tsv", tsv)) {
        nxtest::skip("results.tsv unreadable");
        return;
    }
    const std::vector<std::string> lines = split(tsv, '\n');
    if (lines.empty()) {
        nxtest::skip("results.tsv empty");
        return;
    }
    const std::vector<std::string> head = split(lines[0], '\t');
    int hash_col = -1, status_col = -1;
    for (size_t i = 0; i < head.size(); i++) {
        if (head[i] == "hash") hash_col = int(i);
        if (head[i] == "status") status_col = int(i);
    }
    if (hash_col < 0 || status_col < 0) {
        nxtest::skip("results.tsv has no hash/status columns");
        return;
    }

    std::map<std::string, bool> seen;
    std::map<std::string, size_t> stages;
    std::vector<std::string> missing_hashes;
    size_t rows = 0, supported = 0, loaded = 0, missing = 0, unsupported = 0;
    for (size_t i = 1; i < lines.size(); i++) {
        std::string line = lines[i];
        if (!line.empty() && line.back() == '\r') line.pop_back();
        const std::vector<std::string> cells = split(line, '\t');
        if (cells.size() <= size_t(std::max(hash_col, status_col))) continue;
        const std::string& hash = cells[size_t(hash_col)];
        const std::string& status = cells[size_t(status_col)];
        if (hash.empty() || !seen.emplace(hash, true).second) continue;
        rows++;
        const bool is_supported = status == "ok" || status == "ok-retry";
        if (!is_supported) {
            unsupported++;
            continue;
        }
        supported++;
        const ShaderInfo* info = shader_cache().load_stub(hash);
        if (!info || info->spirv.empty()) {
            missing++;
            if (missing_hashes.size() < 10) missing_hashes.push_back(hash);
            continue;
        }
        loaded++;
        stages[stage_name(info->stage)]++;
    }

    std::printf("    cache modules: %zu checked, %zu supported, %zu loaded, %zu missing, %zu unsupported\n", rows, supported, loaded,
                missing, unsupported);
    for (const auto& [stage, count] : stages) std::printf("    stage %-24s %zu\n", stage.c_str(), count);
    for (const std::string& hash : missing_hashes) std::printf("    missing %s\n", hash.c_str());
    CHECK(rows > 0);
    CHECK_EQ(loaded, supported);
    CHECK_EQ(missing, size_t(0));
}

namespace {

// Self-contained fixture of `count` entries with one minimal valid SPIR-V module. Returns the hashes in
// file order; the order file lists the first ten. Used by the pack round-trip and recovery tests.
bool write_minimal_pack_cache(const fs::path& root, int count, std::vector<std::string>& hashes) {
    const fs::path dir = root / "spirv";
    std::error_code ec;
    fs::remove_all(root, ec);
    fs::create_directories(dir, ec);
    if (ec) return false;
    const uint32_t spirv[] = {
        0x07230203, 0x00010300, 0, 16, 0,
        (5 << 16) | 15, 5, 1, 0x6e69616d, 0,        // OpEntryPoint GLCompute %1 "main"
        (4 << 16) | 71, 6, 34, 3,                  // OpDecorate %6 DescriptorSet 3
        (4 << 16) | 71, 6, 33, 0,                  // OpDecorate %6 Binding 0
        (4 << 16) | 21, 2, 32, 0,                  // %2 = OpTypeInt 32 0
        (9 << 16) | 25, 3, 2, 5, 0, 0, 0, 2, 33,   // %3 = OpTypeImage %2 Buffer 0 0 0 2 R32ui
        (4 << 16) | 32, 4, 0, 3,                   // %4 = OpTypePointer UniformConstant %3
        (4 << 16) | 32, 5, 11, 2,                  // %5 = OpTypePointer Image %2
        (4 << 16) | 59, 4, 6, 0,                   // %6 = OpVariable %4 UniformConstant
        (4 << 16) | 43, 2, 7, 0,                   // %7 = OpConstant %2 0
        (6 << 16) | 60, 5, 8, 6, 7, 7,             // %8 = OpImageTexelPointer %5 %6 %7 %7
        (7 << 16) | 234, 2, 9, 8, 7, 7, 7,         // %9 = OpAtomicIAdd %2 %8 %7 %7 %7
    };
    const std::string bytes(reinterpret_cast<const char*>(spirv), sizeof spirv);
    std::string tsv = "hash\tresources\tspv_bytes\n", order;
    hashes.clear();
    for (int i = 0; i < count; i++) {
        char h[17];
        std::snprintf(h, sizeof h, "%016llx", 0x3000000000000000ull + static_cast<unsigned long long>(i));
        hashes.emplace_back(h);
        std::ofstream f(dir / (hashes.back() + ".spv"), std::ios::binary);
        f.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
        if (!f) return false;
        tsv += hashes.back() + "\t\t" + std::to_string(bytes.size()) + "\n";
        if (i < 10) order += hashes.back() + "\n";
    }
    std::ofstream(dir / "results.tsv", std::ios::binary) << tsv;
    std::ofstream(root / "order.txt", std::ios::binary) << order;
    return true;
}

}  // namespace

// The preload pack (nvn_shaders.cpp "the preload pack") round trip: a cache whose order file lists 40 real shaders writes
// <dir>.preload.pack.new after its boot preload; the next cache renames it to preload.pack and serves those shaders from it with the
// .spv files gone. Real .spv files because load_stub reflects them; skipped without a shader cache.
NXTEST(preload_pack_round_trip) {
    if (!shader_cache().is_open()) {
        nxtest::skip("shader cache not open (no results.tsv in the configured or default folder)");
        return;
    }
    std::string tsv;
    if (!read_file(fs::path(shader_cache().dir()) / "results.tsv", tsv)) {
        nxtest::skip("results.tsv unreadable");
        return;
    }
    const fs::path dir = fs::temp_directory_path() / "nxrt_test_preload_pack" / "spirv";
    std::error_code ec;
    fs::remove_all(dir.parent_path(), ec);
    fs::create_directories(dir);
    std::vector<std::string> lines = split(tsv, '\n'), hashes;
    std::string out_tsv = lines[0] + "\n", order;
    for (size_t i = 1; i < lines.size() && hashes.size() < 40; i++) {
        const std::string hash = lines[i].substr(0, lines[i].find('\t'));
        if (hash.size() != 16 || !fs::copy_file(fs::path(shader_cache().dir()) / (hash + ".spv"), dir / (hash + ".spv"), ec)) continue;
        hashes.push_back(hash);
        out_tsv += lines[i] + "\n";
        order += hash + "\n";
    }
    if (hashes.size() < 40) {
        nxtest::skip("fewer than 40 .spv files in the shader cache");
        return;
    }
    std::ofstream(dir / "results.tsv", std::ios::binary) << out_tsv;
    std::ofstream(dir.parent_path() / "order.txt", std::ios::binary) << order;
    const std::string order_path = (dir.parent_path() / "order.txt").string(), dir_s = dir.generic_string();
    nxrt::config_set("nvn", "shader_order", order_path.c_str());
    const fs::path fresh = dir.parent_path() / "spirv.preload.pack.new", pack = dir.parent_path() / "spirv.preload.pack";
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 300 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(100));   // the writer runs after the preload
    }
    CHECK(fs::exists(fresh));
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        size_t served = 0;
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        CHECK_EQ(served, hashes.size());
    }
    nxrt::config_set("nvn", "shader_order", "shader_order.txt");
    fs::remove_all(dir.parent_path(), ec);
}

// [nvn] shader_pack_all (default on): the pack written after the boot preload holds every shader of results.tsv, not only the order file's
// (10 of 40 here); with the .spv files gone the next cache serves all 40 from it (resident: from memory). The order file gets the shaders
// the game loads within a few seconds (its own writer thread), not only at a shutdown.
NXTEST(preload_pack_all_shaders) {
    if (!shader_cache().is_open()) {
        nxtest::skip("shader cache not open (no results.tsv in the configured or default folder)");
        return;
    }
    std::string tsv;
    if (!read_file(fs::path(shader_cache().dir()) / "results.tsv", tsv)) {
        nxtest::skip("results.tsv unreadable");
        return;
    }
    const fs::path dir = fs::temp_directory_path() / "nxrt_test_pack_all" / "spirv";
    std::error_code ec;
    fs::remove_all(dir.parent_path(), ec);
    fs::create_directories(dir);
    std::vector<std::string> lines = split(tsv, '\n'), hashes;
    std::string out_tsv = lines[0] + "\n", order;
    for (size_t i = 1; i < lines.size() && hashes.size() < 40; i++) {
        const std::string hash = lines[i].substr(0, lines[i].find('\t'));
        if (hash.size() != 16 || !fs::copy_file(fs::path(shader_cache().dir()) / (hash + ".spv"), dir / (hash + ".spv"), ec)) continue;
        hashes.push_back(hash);
        out_tsv += lines[i] + "\n";
        if (hashes.size() <= 10) order += hash + "\n";
    }
    if (hashes.size() < 40) {
        nxtest::skip("fewer than 40 .spv files in the shader cache");
        return;
    }
    std::ofstream(dir / "results.tsv", std::ios::binary) << out_tsv;
    std::ofstream(dir.parent_path() / "order.txt", std::ios::binary) << order;
    const std::string order_path = (dir.parent_path() / "order.txt").string(), dir_s = dir.generic_string();
    nxrt::config_set("nvn", "shader_order", order_path.c_str());
    const fs::path fresh = dir.parent_path() / "spirv.preload.pack.new", pack = dir.parent_path() / "spirv.preload.pack";
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 600 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
    CHECK(fs::exists(fresh));
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        std::this_thread::sleep_for(std::chrono::milliseconds(500));       // the resident read of the pack
        size_t served = 0;
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        CHECK_EQ(served, hashes.size());
    }
    nxrt::config_set("nvn", "shader_order", "shader_order.txt");
    fs::remove_all(dir.parent_path(), ec);
}

// A self-contained pack round trip that needs no real shader cache: 40 synthetic entries with one minimal valid
// SPIR-V module. The first cache writes preload.pack.new after its preload; the second renames it to preload.pack
// and serves every entry from it after the .spv files are gone.
NXTEST(preload_pack_synthetic_round_trip) {
    const fs::path root = fs::temp_directory_path() / "nxrt_test_preload_pack_synthetic";
    const fs::path dir = root / "spirv";
    std::error_code ec;
    fs::remove_all(root, ec);
    fs::create_directories(dir, ec);
    const uint32_t spirv[] = {
        0x07230203, 0x00010300, 0, 16, 0,
        (5 << 16) | 15, 5, 1, 0x6e69616d, 0,        // OpEntryPoint GLCompute %1 "main"
        (4 << 16) | 71, 6, 34, 3,                  // OpDecorate %6 DescriptorSet 3
        (4 << 16) | 71, 6, 33, 0,                  // OpDecorate %6 Binding 0
        (4 << 16) | 21, 2, 32, 0,                  // %2 = OpTypeInt 32 0
        (9 << 16) | 25, 3, 2, 5, 0, 0, 0, 2, 33,   // %3 = OpTypeImage %2 Buffer 0 0 0 2 R32ui
        (4 << 16) | 32, 4, 0, 3,                   // %4 = OpTypePointer UniformConstant %3
        (4 << 16) | 32, 5, 11, 2,                  // %5 = OpTypePointer Image %2
        (4 << 16) | 59, 4, 6, 0,                   // %6 = OpVariable %4 UniformConstant
        (4 << 16) | 43, 2, 7, 0,                   // %7 = OpConstant %2 0
        (6 << 16) | 60, 5, 8, 6, 7, 7,             // %8 = OpImageTexelPointer %5 %6 %7 %7
        (7 << 16) | 234, 2, 9, 8, 7, 7, 7,         // %9 = OpAtomicIAdd %2 %8 %7 %7 %7
    };
    const std::string bytes(reinterpret_cast<const char*>(spirv), sizeof spirv);
    std::string tsv = "hash\tresources\tspv_bytes\n", order;
    std::vector<std::string> hashes;
    for (int i = 0; i < 40; i++) {
        char h[17];
        std::snprintf(h, sizeof h, "%016llx", 0x1000000000000000ull + static_cast<unsigned long long>(i));
        hashes.emplace_back(h);
        std::ofstream f(dir / (hashes.back() + ".spv"), std::ios::binary);
        f.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
        tsv += hashes.back() + "\t\t" + std::to_string(bytes.size()) + "\n";
        if (i < 10) order += hashes.back() + "\n";
    }
    std::ofstream(dir / "results.tsv", std::ios::binary) << tsv;
    std::ofstream(root / "order.txt", std::ios::binary) << order;
    const std::string order_path = (root / "order.txt").string(), dir_s = dir.generic_string();
    const std::string old_order = nxrt::config_get_str("nvn", "shader_order", "shader_order.txt");
    const std::string old_pack = nxrt::config_get_str("nvn", "shader_pack", "1");
    nxrt::config_set("nvn", "shader_order", order_path.c_str());
    nxrt::config_set("nvn", "shader_pack", "1");
    const fs::path fresh = root / "spirv.preload.pack.new", pack = root / "spirv.preload.pack";
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 300 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
    CHECK(fs::exists(fresh));
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        std::this_thread::sleep_for(std::chrono::milliseconds(500));
        size_t served = 0;
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        CHECK_EQ(served, hashes.size());
    }
    // Add 32 shaders to force a rebuild while the old pack is open: the 40 old frames are copied from the pack
    // (read_at on the shared descriptor), the 32 new ones are compressed from their .spv files.
    {
        std::ofstream tsv(dir / "results.tsv", std::ios::binary | std::ios::app);
        for (int i = 0; i < 32; i++) {
            char h[17];
            std::snprintf(h, sizeof h, "%016llx", 0x2000000000000000ull + static_cast<unsigned long long>(i));
            hashes.emplace_back(h);
            std::ofstream f(dir / (hashes.back() + ".spv"), std::ios::binary);
            f.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
            tsv << hashes.back() << "\t\t" << bytes.size() << "\n";
        }
    }
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 300 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
    CHECK(fs::exists(fresh));
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        std::this_thread::sleep_for(std::chrono::milliseconds(500));
        size_t served = 0;
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        CHECK_EQ(served, hashes.size());
    }
    nxrt::config_set("nvn", "shader_order", old_order.c_str());
    nxrt::config_set("nvn", "shader_pack", old_pack.c_str());
    fs::remove_all(root, ec);
}

// A corrupt pack must be ignored, the .spv files used for that boot, and a fresh pack written after
// the preload. A leftover .tmp file from another writer must not interfere. The next start replaces the
// corrupt pack and serves every shader from it with the .spv files gone.
NXTEST(preload_pack_recovers_from_corrupt_pack) {
    const fs::path root = fs::temp_directory_path() / "nxrt_test_preload_pack_recovery";
    std::vector<std::string> hashes;
    REQUIRE(write_minimal_pack_cache(root, 40, hashes));
    const fs::path dir = root / "spirv";
    const fs::path fresh = root / "spirv.preload.pack.new", pack = root / "spirv.preload.pack";
    const std::string order_path = (root / "order.txt").string(), dir_s = dir.generic_string();
    const std::string old_order = nxrt::config_get_str("nvn", "shader_order", "shader_order.txt");
    const std::string old_pack = nxrt::config_get_str("nvn", "shader_pack", "1");
    nxrt::config_set("nvn", "shader_order", order_path.c_str());
    nxrt::config_set("nvn", "shader_pack", "1");
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 600 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    REQUIRE(fs::exists(fresh));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
    }
    {
        std::ofstream f(pack, std::ios::binary | std::ios::trunc);
        f << "not a shader pack";
    }
    {
        std::ofstream f(root / "spirv.preload.pack.tmp.999999", std::ios::binary);
        f << "incomplete temp file from another process";
    }
#ifdef _WIN32
    const unsigned long self_pid = static_cast<unsigned long>(_getpid());
#else
    const unsigned long self_pid = static_cast<unsigned long>(::getpid());
#endif
    const fs::path live_tmp = root / ("spirv.preload.pack.tmp." + std::to_string(self_pid));
    {
        std::ofstream f(live_tmp, std::ios::binary);
        f << "temp file of this running process";
    }
    size_t served = 0;
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(!fs::exists(root / "spirv.preload.pack.tmp.999999"));   // a dead writer's temporary is removed at open
        CHECK(fs::exists(live_tmp));                                  // a running writer's temporary stays
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        for (int i = 0; i < 600 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    CHECK_EQ(served, hashes.size());
    REQUIRE(fs::exists(fresh));
    std::error_code ec;
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"), ec);
    size_t from_pack = 0;
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        std::this_thread::sleep_for(std::chrono::milliseconds(200));
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) from_pack++;
    }
    CHECK_EQ(from_pack, hashes.size());
    nxrt::config_set("nvn", "shader_order", old_order.c_str());
    nxrt::config_set("nvn", "shader_pack", old_pack.c_str());
    fs::remove_all(root, ec);
}

// A changed results.tsv record makes its pack entry stale: that shader falls back to its .spv file for
// the boot and the background writer rebuilds a pack with the new line hash, which serves it after a restart.
NXTEST(preload_pack_invalidates_changed_results) {
    const fs::path root = fs::temp_directory_path() / "nxrt_test_preload_pack_stale";
    std::vector<std::string> hashes;
    REQUIRE(write_minimal_pack_cache(root, 40, hashes));
    const fs::path dir = root / "spirv";
    const fs::path fresh = root / "spirv.preload.pack.new", pack = root / "spirv.preload.pack";
    const std::string order_path = (root / "order.txt").string(), dir_s = dir.generic_string();
    const std::string old_order = nxrt::config_get_str("nvn", "shader_order", "shader_order.txt");
    const std::string old_pack = nxrt::config_get_str("nvn", "shader_pack", "1");
    nxrt::config_set("nvn", "shader_order", order_path.c_str());
    nxrt::config_set("nvn", "shader_pack", "1");
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (int i = 0; i < 600 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    REQUIRE(fs::exists(fresh));
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
    }
    {
        const fs::path results = dir / "results.tsv";
        std::string text;
        REQUIRE(read_file(results, text));
        const size_t header_end = text.find('\n');
        REQUIRE(header_end != std::string::npos);
        const size_t line_end = text.find('\n', header_end + 1);
        REQUIRE(line_end != std::string::npos);
        text.insert(line_end, "\tchanged");
        std::ofstream(results, std::ios::binary | std::ios::trunc) << text;
    }
    size_t served = 0;
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) served++;
        for (int i = 0; i < 600 && !fs::exists(fresh); i++) std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    CHECK_EQ(served, hashes.size());
    REQUIRE(fs::exists(fresh));
    std::error_code ec;
    for (const std::string& h : hashes) fs::remove(dir / (h + ".spv"), ec);
    size_t from_pack = 0;
    {
        ShaderCache c;
        CHECK(c.open(dir_s));
        CHECK(fs::exists(pack) && !fs::exists(fresh));
        std::this_thread::sleep_for(std::chrono::milliseconds(200));
        for (const std::string& h : hashes)
            if (const ShaderInfo* s = c.load_stub(h); s && !s->spirv.empty()) from_pack++;
    }
    CHECK_EQ(from_pack, hashes.size());
    nxrt::config_set("nvn", "shader_order", old_order.c_str());
    nxrt::config_set("nvn", "shader_pack", old_pack.c_str());
    fs::remove_all(root, ec);
}

NXTEST(reflect_storage_texel_buffer_atomic_write) {
    const uint32_t spirv[] = {
        0x07230203, 0x00010300, 0, 16, 0,
        (5 << 16) | 15, 5, 1, 0x6e69616d, 0,        // OpEntryPoint GLCompute %1 "main"
        (4 << 16) | 71, 6, 34, 3,                  // OpDecorate %6 DescriptorSet 3
        (4 << 16) | 71, 6, 33, 0,                  // OpDecorate %6 Binding 0
        (4 << 16) | 21, 2, 32, 0,                  // %2 = OpTypeInt 32 0
        (9 << 16) | 25, 3, 2, 5, 0, 0, 0, 2, 33,   // %3 = OpTypeImage %2 Buffer 0 0 0 2 R32ui
        (4 << 16) | 32, 4, 0, 3,                   // %4 = OpTypePointer UniformConstant %3
        (4 << 16) | 32, 5, 11, 2,                  // %5 = OpTypePointer Image %2
        (4 << 16) | 59, 4, 6, 0,                   // %6 = OpVariable %4 UniformConstant
        (4 << 16) | 43, 2, 7, 0,                   // %7 = OpConstant %2 0
        (6 << 16) | 60, 5, 8, 6, 7, 7,             // %8 = OpImageTexelPointer %5 %6 %7 %7
        (7 << 16) | 234, 2, 9, 8, 7, 7, 7,         // %9 = OpAtomicIAdd %2 %8 %7 %7 %7
    };
    ShaderReflection reflection;
    REQUIRE(reflect_spirv(spirv, sizeof(spirv) / sizeof(spirv[0]), reflection));
    const DescriptorBinding* binding = reflection.find(3, 0);
    REQUIRE(binding);
    CHECK(binding->type == DescriptorType::StorageTexelBuffer);
    CHECK(binding->written);
}

// The boot-preload order file is written by the runtime but can also be edited by hand: only a 16-digit hash names a
// shader. A comment, a blank line, a short or long line, an uppercase hash and a repeated hash must not become separate
// preload entries, and a repeat keeps its first position (the order is what the preload follows).
NXTEST(order_file_keeps_only_hashes) {
    const std::string text =
        "1b6981eef3640d89\n"          // first hash
        "  93ae9f282f30d68b  \r\n"    // spaces and CRLF are trimmed
        "\n"
        "# preload order, written by nvn-order-write\n"
        "93AE9F282F30D68B\n"          // uppercase: the same hash, already kept
        "1b6981eef3640d89\n"          // a repeat keeps its first position
        "not-a-hash\n"
        "1234567890abcdef extra\n";
    size_t skipped = 0;
    const std::vector<std::string> hashes = parse_shader_order(text, &skipped);
    CHECK_EQ(hashes.size(), 2u);
    CHECK_EQ(hashes[0], std::string("1b6981eef3640d89"));
    CHECK_EQ(hashes[1], std::string("93ae9f282f30d68b"));
    CHECK_EQ(skipped, 2u);
    // An empty file, and a file that is only comments: no entries, nothing counted as bad.
    CHECK(parse_shader_order("", &skipped).empty());
    CHECK_EQ(skipped, 0u);
    CHECK(parse_shader_order("# only a note\n\n", &skipped).empty());
    CHECK_EQ(skipped, 0u);
}
