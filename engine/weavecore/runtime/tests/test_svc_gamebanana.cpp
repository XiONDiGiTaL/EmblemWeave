// SPDX-License-Identifier: GPL-3.0-or-later
// The opt-in GameBanana menu text (services/gamebanana.cpp): an MSBT table built here, not game data. The tests cover the
// three label replacements, the untouched sections and labels, malformed input, the zstd frame, generation from the
// player's own Msg folder, and the rule that the browser opens only when the setting is on and the override exists.
#include <atomic>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

#include <zstd.h>

#include "nxrt/config.h"
#include "nxrt/gamebanana.h"
#include "test_framework.h"

NXTEST_GROUP(svc_gamebanana)

using namespace nxrt;

namespace {

using Bytes = std::vector<uint8_t>;

struct Label {
    std::string name;
    std::string text;
};

void put32(Bytes& b, uint32_t v) {
    b.push_back(static_cast<uint8_t>(v));
    b.push_back(static_cast<uint8_t>(v >> 8));
    b.push_back(static_cast<uint8_t>(v >> 16));
    b.push_back(static_cast<uint8_t>(v >> 24));
}

void write32(Bytes& b, size_t at, uint32_t v) {
    b[at] = static_cast<uint8_t>(v);
    b[at + 1] = static_cast<uint8_t>(v >> 8);
    b[at + 2] = static_cast<uint8_t>(v >> 16);
    b[at + 3] = static_cast<uint8_t>(v >> 24);
}

void pad16(Bytes& b) {
    while (b.size() % 16 != 0) b.push_back(0);
}

void add_section(Bytes& file, const char* tag, const Bytes& data) {
    file.insert(file.end(), tag, tag + 4);
    put32(file, static_cast<uint32_t>(data.size()));
    file.insert(file.end(), 8, 0);
    file.insert(file.end(), data.begin(), data.end());
    pad16(file);
}

Bytes make_msbt(const std::vector<Label>& labels) {
    Bytes file(0x20, 0);
    std::memcpy(file.data(), "MsgStdBn", 8);
    file[8] = 0xFF;
    file[9] = 0xFE;
    file[0x0E] = 3;   // LBL1, ATR1, TXT2

    Bytes lbl;
    put32(lbl, 1);   // one bucket
    put32(lbl, static_cast<uint32_t>(labels.size()));
    put32(lbl, 12);  // entries start after the count and the one bucket
    for (size_t i = 0; i < labels.size(); ++i) {
        lbl.push_back(static_cast<uint8_t>(labels[i].name.size()));
        lbl.insert(lbl.end(), labels[i].name.begin(), labels[i].name.end());
        put32(lbl, static_cast<uint32_t>(i));
    }
    add_section(file, "LBL1", lbl);

    const Bytes atr = {0x00, 0x01, 0xAB, 0xCD, 0xEF, 0x42};
    add_section(file, "ATR1", atr);

    Bytes txt;
    put32(txt, static_cast<uint32_t>(labels.size()));
    const size_t offsets = txt.size();
    txt.resize(offsets + 4 * labels.size(), 0);
    for (size_t i = 0; i < labels.size(); ++i) {
        write32(txt, offsets + 4 * i, static_cast<uint32_t>(txt.size()));
        txt.insert(txt.end(), labels[i].text.begin(), labels[i].text.end());
        txt.push_back(0);
    }
    add_section(file, "TXT2", txt);

    write32(file, 0x12, static_cast<uint32_t>(file.size()));
    return file;
}

std::vector<Label> menu_labels() {
    return {
        {"MID_Title_eShop", "DLC"},
        {"MID_Title_eShop_Help", "This will take you to the shop."},
        {"MID_Title_eShop_Help_Confirm", "Do you want to open the shop?"},
        {"MID_Unrelated", "Keep this text"},
        {"MID_Title_eShop_Restart_Message", "Restart to see it."},
    };
}

std::vector<Bytes> section_data(const Bytes& file) {
    std::vector<Bytes> out;
    if (file.size() < 0x20) return out;
    const uint16_t count = static_cast<uint16_t>(file[0x0E] | (file[0x0F] << 8));
    size_t at = 0x20;
    for (uint16_t i = 0; i < count; ++i) {
        const uint32_t size = static_cast<uint32_t>(file[at + 4]) | (static_cast<uint32_t>(file[at + 5]) << 8) |
                              (static_cast<uint32_t>(file[at + 6]) << 16) | (static_cast<uint32_t>(file[at + 7]) << 24);
        out.emplace_back(file.begin() + static_cast<long>(at + 0x10), file.begin() + static_cast<long>(at + 0x10 + size));
        at = (at + 0x10 + size + 15) & ~static_cast<size_t>(15);
    }
    return out;
}

std::string text_of(const Bytes& file, const char* label) {
    const std::vector<Bytes> s = section_data(file);
    if (s.size() < 3) return {};
    const Bytes& lbl = s[0];
    const uint32_t buckets = static_cast<uint32_t>(lbl[0]) | (static_cast<uint32_t>(lbl[1]) << 8) |
                             (static_cast<uint32_t>(lbl[2]) << 16) | (static_cast<uint32_t>(lbl[3]) << 24);
    uint32_t index = 0xFFFFFFFFu;
    for (uint32_t b = 0; b < buckets; ++b) {
        const size_t at = 4 + 8 * b;
        const uint32_t count = static_cast<uint32_t>(lbl[at]) | (static_cast<uint32_t>(lbl[at + 1]) << 8) |
                               (static_cast<uint32_t>(lbl[at + 2]) << 16) | (static_cast<uint32_t>(lbl[at + 3]) << 24);
        const uint32_t offset = static_cast<uint32_t>(lbl[at + 4]) | (static_cast<uint32_t>(lbl[at + 5]) << 8) |
                                (static_cast<uint32_t>(lbl[at + 6]) << 16) | (static_cast<uint32_t>(lbl[at + 7]) << 24);
        size_t p = offset;
        for (uint32_t i = 0; i < count; ++i) {
            const size_t len = lbl[p];
            if (std::string(reinterpret_cast<const char*>(lbl.data() + p + 1), len) == label) {
                const size_t q = p + 1 + len;
                index = static_cast<uint32_t>(lbl[q]) | (static_cast<uint32_t>(lbl[q + 1]) << 8) |
                        (static_cast<uint32_t>(lbl[q + 2]) << 16) | (static_cast<uint32_t>(lbl[q + 3]) << 24);
            }
            p += 1 + len + 4;
        }
    }
    if (index == 0xFFFFFFFFu) return {};
    const Bytes& txt = s[2];
    const uint32_t count = static_cast<uint32_t>(txt[0]) | (static_cast<uint32_t>(txt[1]) << 8) |
                           (static_cast<uint32_t>(txt[2]) << 16) | (static_cast<uint32_t>(txt[3]) << 24);
    if (index >= count) return {};
    size_t at = 4 + 4 * index;
    const uint32_t offset = static_cast<uint32_t>(txt[at]) | (static_cast<uint32_t>(txt[at + 1]) << 8) |
                            (static_cast<uint32_t>(txt[at + 2]) << 16) | (static_cast<uint32_t>(txt[at + 3]) << 24);
    at = offset;
    std::string text;
    while (at < txt.size()) {
        const uint8_t byte = txt[at++];
        if (byte == 0) break;
        text.push_back(static_cast<char>(byte));
    }
    return text;
}

std::filesystem::path u8path(const std::string& s) {
    return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(s.data()), s.size()));
}

std::string utf8(const std::filesystem::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

struct TempTree {
    std::filesystem::path root;
    TempTree() {
        static std::atomic<unsigned> seq{0};
        std::error_code ec;
        root = std::filesystem::temp_directory_path(ec) / ("nxrt_gamebanana_" + std::to_string(seq++));
        std::filesystem::create_directories(root, ec);
    }
    ~TempTree() {
        std::error_code ec;
        std::filesystem::remove_all(root, ec);
    }
};

Bytes compress(const Bytes& plain) {
    Bytes out(ZSTD_compressBound(plain.size()));
    out.resize(ZSTD_compress(out.data(), out.size(), plain.data(), plain.size(), 19));
    return out;
}

Bytes decompress(const Bytes& packed) {
    Bytes out(ZSTD_getFrameContentSize(packed.data(), packed.size()));
    out.resize(ZSTD_decompress(out.data(), out.size(), packed.data(), packed.size()));
    return out;
}

const char* g_url = nullptr;
int g_calls = 0;
bool record_open(const char* url) {
    g_url = url;
    ++g_calls;
    return true;
}
bool fail_open(const char*) {
    ++g_calls;
    return false;
}

void clear() {
    config_clear();
    gamebanana::reset_for_tests();
}

}  // namespace

NXTEST(gamebanana_patches_the_menu_labels_and_leaves_the_rest) {
    const Bytes original = make_msbt(menu_labels());
    Bytes file = original;
    std::string error;
    CHECK_EQ(gamebanana::patch_msbt(file, &error), static_cast<size_t>(4));
    CHECK_MSG(error.empty(), error);
    CHECK(text_of(file, "MID_Title_eShop") == "Mods");
    CHECK(text_of(file, "MID_Title_eShop_Help") ==
          "Browse community mods for Fire Emblem: Fortune's Weave on GameBanana.");
    CHECK(text_of(file, "MID_Title_eShop_Help_Confirm") == "Do you want to open GameBanana?");
    CHECK(text_of(file, "MID_Unrelated") == "Keep this text");
    CHECK(text_of(file, "MID_Title_eShop_Restart_Message") ==
          "The GameBanana page has been opened in your browser. Press Next to return to the title menu.");
    // LBL1 and ATR1 are copied whole; the header keeps its magic, BOM and count and gains only the new file size.
    const std::vector<Bytes> before = section_data(original);
    const std::vector<Bytes> after = section_data(file);
    REQUIRE(before.size() == 3 && after.size() == 3);
    CHECK(before[0] == after[0]);
    CHECK(before[1] == after[1]);
    CHECK(std::memcmp(original.data() + 0x20, file.data() + 0x20, static_cast<size_t>(0x30 - 0x20)) == 0);
    CHECK_EQ(static_cast<uint32_t>(file[0x12]) | (static_cast<uint32_t>(file[0x13]) << 8) |
                 (static_cast<uint32_t>(file[0x14]) << 16) | (static_cast<uint32_t>(file[0x15]) << 24),
             static_cast<uint32_t>(file.size()));
    // A second pass has nothing to change.
    CHECK_EQ(gamebanana::patch_msbt(file, &error), static_cast<size_t>(0));
}

NXTEST(gamebanana_rejects_malformed_or_foreign_tables_without_changing_them) {
    const Bytes good = make_msbt(menu_labels());
    Bytes wrong_bom = good;
    wrong_bom[8] = 0xFE;
    wrong_bom[9] = 0xFF;
    Bytes before = wrong_bom;
    std::string error;
    CHECK_EQ(gamebanana::patch_msbt(wrong_bom, &error), static_cast<size_t>(0));
    CHECK(!error.empty());
    CHECK(wrong_bom == before);

    Bytes wrong_magic = good;
    wrong_magic[0] = 'X';
    before = wrong_magic;
    CHECK_EQ(gamebanana::patch_msbt(wrong_magic, &error), static_cast<size_t>(0));
    CHECK(!error.empty());
    CHECK(wrong_magic == before);

    Bytes truncated = good;
    truncated.resize(0x30);
    before = truncated;
    CHECK_EQ(gamebanana::patch_msbt(truncated, &error), static_cast<size_t>(0));
    CHECK(!error.empty());
    CHECK(truncated == before);
}

NXTEST(gamebanana_patches_a_zstd_frame) {
    const Bytes packed = compress(make_msbt(menu_labels()));
    Bytes out;
    size_t changed = 0;
    std::string error;
    CHECK(gamebanana::patch_msbt_zst(packed, &out, &changed, &error));
    CHECK_MSG(error.empty(), error);
    CHECK_EQ(changed, static_cast<size_t>(4));
    const Bytes plain = decompress(out);
    CHECK(text_of(plain, "MID_Title_eShop") == "Mods");
    CHECK(text_of(plain, "MID_Unrelated") == "Keep this text");
    Bytes again = plain;
    CHECK_EQ(gamebanana::patch_msbt(again, &error), static_cast<size_t>(0));
}

NXTEST(gamebanana_opens_only_with_the_setting_and_the_generated_text) {
    TempTree tree;
    std::error_code ec;
    const std::filesystem::path msg = tree.root / "Msg" / "USen";
    std::filesystem::create_directories(msg, ec);
    {
        std::ofstream f(msg / "System.msbt.zst", std::ios::binary | std::ios::trunc);
        const Bytes packed = compress(make_msbt(menu_labels()));
        f.write(reinterpret_cast<const char*>(packed.data()), static_cast<std::streamsize>(packed.size()));
    }
    config_set("fs", "romfs", utf8(tree.root).c_str());
    config_set("fortunesweave", "gamebanana_menu", "0");
    gamebanana::reset_for_tests();
    g_calls = 0;
    g_url = nullptr;
    CHECK(gamebanana::ensure_text_override().empty());
    CHECK(!gamebanana::open_for_shop(&record_open));
    CHECK_EQ(g_calls, 0);

    config_set("fortunesweave", "gamebanana_menu", "1");
    gamebanana::reset_for_tests();
    const std::string dir = gamebanana::ensure_text_override();
    REQUIRE(!dir.empty());
    const std::filesystem::path generated = u8path(dir) / "Msg" / "USen" / "System.msbt.zst";
    CHECK(std::filesystem::is_regular_file(generated));
    Bytes packed;
    {
        std::ifstream f(generated, std::ios::binary);
        packed.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
    }
    CHECK(!packed.empty());
    if (!packed.empty()) {
        const Bytes plain = decompress(packed);
        CHECK(text_of(plain, "MID_Title_eShop") == "Mods");
        CHECK(text_of(plain, "MID_Unrelated") == "Keep this text");
    }
    g_calls = 0;
    CHECK(gamebanana::open_for_shop(&record_open));
    CHECK_EQ(g_calls, 1);
    CHECK(g_url != nullptr && std::string(g_url) == gamebanana::kUrl);
    CHECK(!gamebanana::open_for_shop(&fail_open));
    CHECK_EQ(g_calls, 2);

    // Setting on, but the player's Msg files are not available: the browser must not open.
    config_set("fs", "romfs", utf8(tree.root / "empty").c_str());
    gamebanana::reset_for_tests();
    g_calls = 0;
    CHECK(gamebanana::ensure_text_override().empty());
    CHECK(!gamebanana::open_for_shop(&record_open));
    CHECK_EQ(g_calls, 0);

    std::filesystem::remove_all(u8path(dir), ec);
    clear();
}
