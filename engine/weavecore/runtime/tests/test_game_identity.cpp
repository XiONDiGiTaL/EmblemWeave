// SPDX-License-Identifier: GPL-3.0-or-later
// Game build identity (nxrt/game_identity.h): NSO header build ID parsing, known-build lookup, the labeled exefs
// fingerprint fallback, its validated cache, and the unknown case. Fixtures only; no game files are needed or modified.
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "nxrt/cpu_info.h"
#include "nxrt/game_identity.h"
#include "test_framework.h"

NXTEST_GROUP(game_identity)

namespace {

namespace fs = std::filesystem;

struct TempDir {
    fs::path path;
    TempDir() {
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        path = fs::temp_directory_path() / ("nxrt_game_identity_" + std::to_string(stamp));
        fs::create_directories(path);
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
};

constexpr const char* kKnownBuildHex = "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";

void write_bytes(const fs::path& p, const std::string& bytes) {
    std::ofstream out(p, std::ios::binary | std::ios::trunc);
    out.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
}

// A 0x100-byte NSO0 header with the build ID at 0x40:0x54.
std::string nso_header(const std::vector<uint8_t>& id) {
    std::string h(0x100, '\0');
    h[0] = 'N';
    h[1] = 'S';
    h[2] = 'O';
    h[3] = '0';
    for (size_t i = 0; i < id.size() && i < 20; ++i) h[0x40 + i] = static_cast<char>(id[i]);
    return h;
}

std::vector<uint8_t> bytes_of_hex(const std::string& hex) {
    std::vector<uint8_t> out;
    auto nibble = [](char c) -> uint8_t {
        if (c >= '0' && c <= '9') return static_cast<uint8_t>(c - '0');
        if (c >= 'a' && c <= 'f') return static_cast<uint8_t>(c - 'a' + 10);
        return static_cast<uint8_t>(c - 'A' + 10);
    };
    for (size_t i = 0; i + 1 < hex.size(); i += 2)
        out.push_back(static_cast<uint8_t>((nibble(hex[i]) << 4) | nibble(hex[i + 1])));
    return out;
}

}  // namespace

NXTEST(nso_build_id_reads_header_at_offset_0x40_and_rejects_bad_input) {
    const std::string h = nso_header(bytes_of_hex(kKnownBuildHex));
    const std::vector<uint8_t> bytes(h.begin(), h.end());
    std::string hex;
    CHECK(nxrt::game_identity::nso_build_id(bytes.data(), bytes.size(), &hex));
    CHECK_EQ(hex, std::string(kKnownBuildHex));

    std::string bad_magic = h;
    bad_magic[3] = '1';   // NSO1 is not an NSO0 header
    const std::vector<uint8_t> bad_bytes(bad_magic.begin(), bad_magic.end());
    CHECK(!nxrt::game_identity::nso_build_id(bad_bytes.data(), bad_bytes.size(), &hex));
    CHECK(!nxrt::game_identity::nso_build_id(bytes.data(), 0x50, &hex));   // shorter than 0x54

    const std::string zero = nso_header(std::vector<uint8_t>(20, 0));
    const std::vector<uint8_t> zero_bytes(zero.begin(), zero.end());
    CHECK(!nxrt::game_identity::nso_build_id(zero_bytes.data(), zero_bytes.size(), &hex));   // all zero is unknown, not an ID
}

NXTEST(known_nso_build_id_is_authoritative_and_maps_to_the_listed_version) {
    TempDir dir;
    write_bytes(dir.path / "main", nso_header(bytes_of_hex(kKnownBuildHex)));
    const nxrt::game_identity::Identity id = nxrt::game_identity::detect_from_exefs(dir.path.string(), "");
    CHECK(id.known);
    CHECK(id.authoritative);
    CHECK(id.supported);
    CHECK_EQ(id.source, std::string("nso-header"));
    CHECK_EQ(id.build, std::string("nso:") + kKnownBuildHex);
    CHECK_EQ(id.version, std::string("131072"));
    const std::string text = nxrt::game_identity::describe(id);
    CHECK(text.find("nso:") == 0);
    CHECK(text.find("game version 131072") != std::string::npos);

    // An unlisted NSO build is still a known, authoritative build ID, but not a supported one and no version is invented.
    std::vector<uint8_t> other_id(20, 0x11);
    write_bytes(dir.path / "main", nso_header(other_id));
    const nxrt::game_identity::Identity other = nxrt::game_identity::detect_from_exefs(dir.path.string(), "");
    CHECK(other.known);
    CHECK(other.authoritative);
    CHECK(!other.supported);
    CHECK(other.version.empty());
    CHECK_EQ(other.build, std::string("nso:") + std::string(40, '1'));
    CHECK(nxrt::game_identity::describe(other).find("not a listed game build") != std::string::npos);
}

NXTEST(missing_main_is_unknown_and_never_compatible) {
    TempDir dir;
    const nxrt::game_identity::Identity missing = nxrt::game_identity::detect_from_exefs(dir.path.string(), "");
    CHECK(!missing.known);
    CHECK(!missing.authoritative);
    CHECK(!missing.supported);
    CHECK(missing.build.empty());
    CHECK(missing.version.empty());
    CHECK(nxrt::game_identity::describe(missing).find("unknown") == 0);

    const nxrt::game_identity::Identity none = nxrt::game_identity::detect_from_exefs("", "");
    CHECK(!none.known);
    CHECK(none.build.empty());
}

NXTEST(non_nso_main_gets_a_labeled_deterministic_fingerprint_and_a_validated_cache) {
    TempDir dir;
    const fs::path exefs = dir.path / "exefs";
    fs::create_directories(exefs);
    write_bytes(exefs / "main", "not an nso executable");
    write_bytes(exefs / "sdk", "sdk bytes");
    const fs::path cache = dir.path / "identity-cache.txt";

    const nxrt::game_identity::Identity fp1 = nxrt::game_identity::detect_from_exefs(exefs.string(), cache.string().c_str());
    CHECK(fp1.known);
    CHECK(!fp1.authoritative);
    CHECK(!fp1.supported);
    CHECK(fp1.version.empty());
    CHECK_EQ(fp1.source, std::string("exefs-fingerprint"));
    CHECK(fp1.build.rfind("exefs-fnv1a64:", 0) == 0);
    CHECK_EQ(fp1.build.size(), size_t(std::string("exefs-fnv1a64:").size() + 16));
    CHECK(fs::is_regular_file(cache));
    CHECK(nxrt::game_identity::describe(fp1).find("not an authoritative build ID") != std::string::npos);

    // Deterministic: another call with no cache gives the same fingerprint.
    const nxrt::game_identity::Identity fp_again = nxrt::game_identity::detect_from_exefs(exefs.string(), "");
    CHECK_EQ(fp_again.build, fp1.build);

    // A content change of the same size with the stored mtime restored validates the cache and keeps the cached tag;
    // a different mtime invalidates the cache and re-fingerprints the files.
    const auto mtime = fs::last_write_time(exefs / "main");
    write_bytes(exefs / "main", "NOT an nso executable");
    fs::last_write_time(exefs / "main", mtime);
    const nxrt::game_identity::Identity fp_cached = nxrt::game_identity::detect_from_exefs(exefs.string(), cache.string().c_str());
    CHECK_EQ(fp_cached.build, fp1.build);
    CHECK(fp_cached.detail.find("validated cache") != std::string::npos);
    fs::last_write_time(exefs / "main", mtime + std::chrono::seconds(5));
    const nxrt::game_identity::Identity fp2 = nxrt::game_identity::detect_from_exefs(exefs.string(), cache.string().c_str());
    CHECK(fp2.build.rfind("exefs-fnv1a64:", 0) == 0);
    CHECK(fp2.build != fp1.build);

    // Adding a file to the exefs also changes the fingerprint.
    write_bytes(exefs / "subsdk0", "extra module");
    const nxrt::game_identity::Identity fp3 = nxrt::game_identity::detect_from_exefs(exefs.string(), "");
    CHECK(fp3.build != fp2.build);

    // A cache whose stored build tag is malformed is rejected and rebuilt from the files.
    {
        TempDir bad;
        const std::string exe = (bad.path / "exefs").string();
        fs::create_directories(exe);
        write_bytes(fs::path(exe) / "main", "plain executable bytes");
        const std::string cache_path = (bad.path / "cache.txt").string();
        const nxrt::game_identity::Identity first = nxrt::game_identity::detect_from_exefs(exe, cache_path.c_str());
        std::string text;
        {
            std::ifstream in(cache_path, std::ios::binary);
            text.assign((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        }
        const size_t at = text.find("exefs-fnv1a64:");
        CHECK(at != std::string::npos);
        if (at != std::string::npos) text.replace(at + std::string("exefs-fnv1a64:").size(), 16, 16, 'z');
        write_bytes(cache_path, text);
        const nxrt::game_identity::Identity second = nxrt::game_identity::detect_from_exefs(exe, cache_path.c_str());
        CHECK_EQ(second.build, first.build);
        CHECK_EQ(second.detail, std::string("exefs fingerprint (main has no NSO build ID)"));
    }

    // An explicit main file path uses the same header rule.
    TempDir dir2;
    write_bytes(dir2.path / "custom-main", nso_header(bytes_of_hex(kKnownBuildHex)));
    const nxrt::game_identity::Identity explicit_id =
        nxrt::game_identity::detect_from_main((dir2.path / "custom-main").string(), dir2.path.string(), "");
    CHECK(explicit_id.authoritative);
    CHECK_EQ(explicit_id.build, std::string("nso:") + kKnownBuildHex);
    CHECK(explicit_id.supported);
}

NXTEST(current_identity_publishes_game_build_to_the_cpu_diagnostics) {
    nxrt::game_identity::reset_for_tests();
    nxrt::game_identity::Identity id;
    id.known = true;
    id.authoritative = true;
    id.supported = true;
    id.build = std::string("nso:") + kKnownBuildHex;
    id.version = "131072";
    id.source = "nso-header";
    nxrt::game_identity::set_current_for_tests(id);
    CHECK_EQ(std::string(nxrt::game_identity::current().build), id.build);
    CHECK(nxrt::cpu::game_build() != nullptr);
    CHECK_EQ(std::string(nxrt::cpu::game_build()), id.build);
    nxrt::game_identity::reset_for_tests();
    CHECK(nxrt::cpu::game_build() == nullptr);
    CHECK(!nxrt::game_identity::current().known);
}
