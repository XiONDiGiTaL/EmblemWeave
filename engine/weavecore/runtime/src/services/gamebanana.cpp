// SPDX-License-Identifier: GPL-3.0-or-later
// GameBanana main-menu feature: the local MSBT text override and the fixed
// browser action. See nxrt/gamebanana.h and EmblemWeave's
// docs/GAMEBANANA_MENU.md for why both halves live in the host runtime.
//
// MSBT layout (Switchbrew "MSBT"): a 0x20-byte header, then `section count`
// sections from 0x20. Each section is a 0x10-byte header (four-character tag,
// u32 data size, eight zero bytes) followed by its data, and the next section
// starts at the next 16-byte boundary. LBL1 maps labels to TXT2 indices; TXT2
// is a u32 count, a u32 offset per text (relative to TXT2's data start), then
// NUL-terminated strings. Despite the FF FE BOM at 0x08, the game's strings
// are UTF-8 bytes: "DLC" is 44 4c 43 00. Treating them as UTF-16 (as a
// literal BOM reading suggests) writes "M" from "Mods" and leaves the rest
// of the table as garbage, so the strings are handled as opaque byte strings
// and a genuine UTF-16LE table is refused.
//
// Only TXT2 is rebuilt. Every preceding section (LBL1, ATO1, ATR1, TSY1) is
// copied as it was, so labels, attributes, tags and alignment keep their
// original bytes; the header's file size is the only other field changed.
#include <algorithm>
#include <array>
#include <cctype>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include <zstd.h>

#include "nxrt/config.h"
#include "nxrt/gamebanana.h"
#include "nxrt/hardening.h"
#include "nxrt/log.h"
#include "nxrt/platform.h"

namespace nxrt::gamebanana {
namespace {

namespace fs = std::filesystem;
using Bytes = std::vector<uint8_t>;
constexpr const char* kTag = "gamebanana";
constexpr size_t kHeader = 0x20;
constexpr size_t kSectionHeader = 0x10;
constexpr uint64_t kMaxMsbtBytes = 64ull << 20;
constexpr int kZstdLevel = 19;

struct Replacement {
    const char* label;
    const char* text;
};

// Our own labels, not the game's text. They are used in every language's
// table: the alternative is no menu entry, and the entry is a host feature
// rather than a localization. The restart message is part of the visible
// Yes path (the game shows it when the cancelled applet returns), so it says
// what actually happened instead of claiming a purchase.
constexpr Replacement kReplacements[] = {
    {"MID_Title_eShop", "Mods"},
    {"MID_Title_eShop_Help", "Browse community mods for Fire Emblem: Fortune's Weave on GameBanana."},
    {"MID_Title_eShop_Help_Confirm", "Do you want to open GameBanana?"},
    {"MID_Title_eShop_Restart_Message", "The GameBanana page has been opened in your browser. Press Next to return to the title menu."},
};

std::string utf8_of(const fs::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

fs::path path_of(const std::string& s) {
    return fs::u8path(s);
}

uint16_t read16(const Bytes& b, size_t at) {
    return static_cast<uint16_t>(b[at] | (static_cast<uint16_t>(b[at + 1]) << 8));
}

uint32_t read32(const Bytes& b, size_t at) {
    return static_cast<uint32_t>(b[at]) | (static_cast<uint32_t>(b[at + 1]) << 8) |
           (static_cast<uint32_t>(b[at + 2]) << 16) | (static_cast<uint32_t>(b[at + 3]) << 24);
}

void write32(Bytes& b, size_t at, uint32_t v) {
    b[at] = static_cast<uint8_t>(v);
    b[at + 1] = static_cast<uint8_t>(v >> 8);
    b[at + 2] = static_cast<uint8_t>(v >> 16);
    b[at + 3] = static_cast<uint8_t>(v >> 24);
}

void append32(Bytes& b, uint32_t v) {
    b.push_back(static_cast<uint8_t>(v));
    b.push_back(static_cast<uint8_t>(v >> 8));
    b.push_back(static_cast<uint8_t>(v >> 16));
    b.push_back(static_cast<uint8_t>(v >> 24));
}

size_t align16(size_t v) {
    return (v + 15) & ~static_cast<size_t>(15);
}

struct Section {
    std::array<char, 4> tag{};
    size_t header = 0;
    size_t size = 0;
    size_t data = 0;
    size_t end = 0;
};

bool parse_sections(const Bytes& f, std::vector<Section>* out, std::string* error) {
    if (f.size() < kHeader || std::memcmp(f.data(), "MsgStdBn", 8) != 0) {
        *error = "not an MSBT file (no MsgStdBn header)";
        return false;
    }
    if (f[8] != 0xFF || f[9] != 0xFE) {
        *error = "MSBT is not UTF-16LE (BOM is not FF FE)";
        return false;
    }
    const uint16_t count = read16(f, 0x0E);
    if (count == 0 || count > 64) {
        *error = "MSBT section count is not sane";
        return false;
    }
    size_t at = kHeader;
    for (uint16_t i = 0; i < count; ++i) {
        if (at + kSectionHeader > f.size()) {
            *error = "MSBT section header runs past the file";
            return false;
        }
        Section s;
        std::memcpy(s.tag.data(), f.data() + at, 4);
        s.header = at;
        s.size = read32(f, at + 4);
        s.data = at + kSectionHeader;
        if (s.size > f.size() || s.data + s.size > f.size()) {
            *error = "MSBT section data runs past the file";
            return false;
        }
        s.end = align16(s.data + s.size);
        if (s.end > f.size()) {
            *error = "MSBT section alignment runs past the file";
            return false;
        }
        out->push_back(s);
        at = s.end;
    }
    if (!std::any_of(out->begin(), out->end(), [](const Section& s) { return s.tag == std::array<char, 4>{'L', 'B', 'L', '1'}; }) ||
        !std::any_of(out->begin(), out->end(), [](const Section& s) { return s.tag == std::array<char, 4>{'T', 'X', 'T', '2'}; })) {
        *error = "MSBT has no LBL1 or TXT2 section";
        return false;
    }
    return true;
}

const Section* find_section(const std::vector<Section>& sections, const char* tag) {
    for (const Section& s : sections) {
        if (std::memcmp(s.tag.data(), tag, 4) == 0) return &s;
    }
    return nullptr;
}

bool parse_labels(const Bytes& f, const Section& lbl, std::map<std::string, uint32_t>* labels,
                  std::string* error) {
    if (lbl.size < 4) {
        *error = "LBL1 is too short";
        return false;
    }
    const uint32_t buckets = read32(f, lbl.data);
    if (buckets > 0x10000 || 4ull + 8ull * buckets > lbl.size) {
        *error = "LBL1 bucket table is not sane";
        return false;
    }
    for (uint32_t b = 0; b < buckets; ++b) {
        const uint32_t count = read32(f, lbl.data + 4 + 8 * b);
        const uint32_t offset = read32(f, lbl.data + 8 + 8 * b);
        if (offset >= lbl.size) {
            *error = "LBL1 bucket offset runs past the section";
            return false;
        }
        size_t at = lbl.data + offset;
        const size_t limit = lbl.data + lbl.size;
        for (uint32_t i = 0; i < count; ++i) {
            if (at >= limit) {
                *error = "LBL1 label runs past the section";
                return false;
            }
            const size_t len = f[at];
            if (at + 1 + len + 4 > limit) {
                *error = "LBL1 label runs past the section";
                return false;
            }
            const std::string name(reinterpret_cast<const char*>(f.data() + at + 1), len);
            const uint32_t index = read32(f, at + 1 + len);
            (*labels)[name] = index;
            at += 1 + len + 4;
        }
    }
    return true;
}

bool parse_texts(const Bytes& f, const Section& txt, std::vector<Bytes>* texts, bool* utf16,
                 std::string* error) {
    if (txt.size < 4) {
        *error = "TXT2 is too short";
        return false;
    }
    const uint32_t count = read32(f, txt.data);
    if (count > 0x10000 || 4ull + 4ull * count > txt.size) {
        *error = "TXT2 text count is not sane";
        return false;
    }
    texts->clear();
    texts->reserve(count);
    const size_t limit = txt.data + txt.size;
    bool checked_encoding = false;
    for (uint32_t i = 0; i < count; ++i) {
        const uint32_t offset = read32(f, txt.data + 4 + 4 * i);
        if (offset >= txt.size) {
            *error = "TXT2 text offset runs past the section";
            return false;
        }
        size_t at = txt.data + offset;
        // A UTF-16LE ASCII table has zero high bytes ("D\0L\0C\0\0\0").
        // UTF-8 text does not. Refuse the former rather than write UTF-8 into it.
        if (!checked_encoding && !*utf16 && at + 4 <= limit && f[at] != 0) {
            *utf16 = f[at + 1] == 0 && f[at + 3] == 0;
            checked_encoding = true;
        }
        Bytes s;
        bool terminated = false;
        while (at < limit) {
            const uint8_t byte = f[at++];
            if (byte == 0) {
                terminated = true;
                break;
            }
            s.push_back(byte);
            if (s.size() > 0x10000) break;
        }
        if (!terminated) {
            *error = "TXT2 text has no terminator";
            return false;
        }
        texts->push_back(std::move(s));
    }
    return true;
}

bool decompress(const Bytes& in, Bytes* out, std::string* error) {
    ZSTD_DStream* stream = ZSTD_createDStream();
    if (!stream) {
        *error = "zstd: no decompression stream";
        return false;
    }
    size_t rc = ZSTD_initDStream(stream);
    ZSTD_inBuffer input{in.data(), in.size(), 0};
    std::vector<uint8_t> chunk(64 * 1024);
    out->clear();
    bool ok = false;
    while (!ZSTD_isError(rc)) {
        ZSTD_outBuffer output{chunk.data(), chunk.size(), 0};
        rc = ZSTD_decompressStream(stream, &output, &input);
        if (ZSTD_isError(rc)) break;
        if (out->size() + output.pos > kMaxMsbtBytes) {
            *error = "MSBT is larger than the 64 MiB limit";
            break;
        }
        out->insert(out->end(), chunk.begin(), chunk.begin() + static_cast<long>(output.pos));
        if (rc == 0) {
            ok = true;
            break;
        }
        if (input.pos == input.size && output.pos == 0) {
            *error = "MSBT zstd frame ended before its content";
            break;
        }
    }
    if (!ok && error->empty()) *error = "MSBT zstd frame cannot be decompressed";
    ZSTD_freeDStream(stream);
    return ok;
}

bool compress(const Bytes& in, Bytes* out, std::string* error) {
    out->resize(ZSTD_compressBound(in.size()));
    const size_t n = ZSTD_compress(out->data(), out->size(), in.data(), in.size(), kZstdLevel);
    if (ZSTD_isError(n)) {
        *error = std::string("zstd: ") + ZSTD_getErrorName(n);
        return false;
    }
    out->resize(n);
    return true;
}

bool write_file(const fs::path& path, const Bytes& bytes) {
    std::error_code ec;
    fs::create_directories(path.parent_path(), ec);
    if (ec) return false;
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    if (!out) return false;
    out.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
    return out.good();
}

bool read_file(const fs::path& path, Bytes* bytes) {
    std::ifstream in(path, std::ios::binary);
    if (!in) return false;
    in.seekg(0, std::ios::end);
    const std::streamoff size = in.tellg();
    if (size < 0 || static_cast<uint64_t>(size) > kMaxMsbtBytes) return false;
    in.seekg(0, std::ios::beg);
    bytes->resize(static_cast<size_t>(size));
    in.read(reinterpret_cast<char*>(bytes->data()), size);
    return in.good() || in.eof();
}

std::vector<std::string> split_list(const std::string& list) {
    std::vector<std::string> out;
    size_t at = 0;
    while (at <= list.size()) {
        const size_t end = list.find(';', at);
        const std::string one = list.substr(at, end == std::string::npos ? std::string::npos : end - at);
        if (!one.empty()) out.push_back(one);
        if (end == std::string::npos) break;
        at = end + 1;
    }
    return out;
}

struct OverrideState {
    std::mutex mu;
    bool generated = false;
    std::string dir;
    std::string why;
};

OverrideState& override_state() {
    static OverrideState s;
    return s;
}

void generate_override() {
    OverrideState& s = override_state();
    if (!enabled()) return;

    std::vector<fs::path> sources;
    std::set<std::string> seen_sources;
    auto add_source = [&](const std::string& text) {
        if (text.empty()) return;
        std::error_code ec;
        const fs::path p = path_of(text);
        if (!fs::is_directory(p, ec)) return;
        const std::string key = utf8_of(fs::weakly_canonical(p, ec));
        if (!seen_sources.insert(key).second) return;
        sources.push_back(p);
    };
    add_source(config_get_str("fs", "romfs", ""));
    for (const std::string& overlay : split_list(config_get_str("fs", "romfs_overlay", ""))) add_source(overlay);
    if (sources.empty()) {
        s.why = "no extracted RomFS folder or RomFS overlay in [fs] romfs / [fs] romfs_overlay";
        NXLOG_W(kTag, "[WeaveCore] gamebanana_menu: %s; the menu text is unchanged and the browser is not opened", s.why.c_str());
        return;
    }

    std::error_code ec;
    const fs::path out = fs::temp_directory_path(ec) /
                         ("weavecore-gamebanana-" + std::to_string(platform::process_id()));
    if (ec) {
        s.why = "no temporary folder";
        NXLOG_W(kTag, "[WeaveCore] gamebanana_menu: %s; the browser is not opened", s.why.c_str());
        return;
    }
    fs::remove_all(out, ec);
    fs::create_directories(out, ec);
    if (ec) {
        s.why = "the temporary folder could not be created";
        NXLOG_W(kTag, "[WeaveCore] gamebanana_menu: %s; the browser is not opened", s.why.c_str());
        return;
    }

    size_t written = 0;
    std::set<std::string> seen_languages;
    for (const fs::path& source : sources) {
        const fs::path msg = source / "Msg";
        std::error_code lec;
        if (!fs::is_directory(msg, lec)) continue;
        std::vector<fs::path> languages;
        for (const fs::directory_entry& lang : fs::directory_iterator(msg, lec)) {
            if (lang.is_directory()) languages.push_back(lang.path());
        }
        std::sort(languages.begin(), languages.end());
        for (const fs::path& lang : languages) {
            const std::string language = utf8_of(lang.filename());
            std::string key = language;
            std::transform(key.begin(), key.end(), key.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
            if (!seen_languages.insert(key).second) continue;
            const fs::path file = lang / "System.msbt.zst";
            if (!fs::is_regular_file(file, lec)) continue;
            Bytes compressed;
            if (!read_file(file, &compressed)) {
                NXLOG_W(kTag, "gamebanana text: %s cannot be read: language left alone", utf8_of(file).c_str());
                continue;
            }
            Bytes patched;
            size_t changed = 0;
            std::string error;
            if (!patch_msbt_zst(compressed, &patched, &changed, &error)) {
                NXLOG_W(kTag, "gamebanana text: %s left alone: %s", utf8_of(file).c_str(), error.c_str());
                continue;
            }
            if (changed == 0) continue;
            const fs::path dest = out / "Msg" / lang.filename() / "System.msbt.zst";
            if (!write_file(dest, patched)) {
                NXLOG_W(kTag, "gamebanana text: %s cannot be written: language left alone", utf8_of(dest).c_str());
                continue;
            }
            ++written;
        }
        if (written) break;
    }
    if (!written) {
        fs::remove_all(out, ec);
        s.why = "none of the player's Msg/<language>/System.msbt.zst files could be patched";
        NXLOG_W(kTag, "[WeaveCore] gamebanana_menu: %s; the browser is not opened", s.why.c_str());
        return;
    }
    s.dir = utf8_of(out);
    NXLOG_I(kTag, "[WeaveCore] gamebanana_menu: menu text generated from the player's own files for %zu language(s) in %s", written,
            s.dir.c_str());
}

}  // namespace

bool enabled() {
    return config_get_bool("fortunesweave", "gamebanana_menu", false);
}

size_t patch_msbt(Bytes& file, std::string* error) {
    if (error) error->clear();
    std::string why;
    std::vector<Section> sections;
    if (!parse_sections(file, &sections, &why)) {
        if (error) *error = why;
        return 0;
    }
    const Section* lbl = find_section(sections, "LBL1");
    const Section* txt = find_section(sections, "TXT2");
    if (!lbl || !txt) {
        if (error) *error = "MSBT has no LBL1 or TXT2 section";
        return 0;
    }
    std::map<std::string, uint32_t> labels;
    if (!parse_labels(file, *lbl, &labels, &why)) {
        if (error) *error = why;
        return 0;
    }
    std::vector<Bytes> texts;
    bool utf16 = false;
    if (!parse_texts(file, *txt, &texts, &utf16, &why)) {
        if (error) *error = why;
        return 0;
    }
    if (utf16) {
        if (error) *error = "TXT2 strings are UTF-16LE; only the game's UTF-8 tables are patched";
        return 0;
    }

    size_t changed = 0;
    std::map<size_t, Bytes> expected;
    {
        std::vector<nxrt::hardening::MenuEntry> entries;
        entries.reserve(std::size(kReplacements));
        for (const Replacement& r : kReplacements) entries.push_back({r.label, r.text});
        const std::vector<std::string> collisions = nxrt::hardening::menu_entry_collisions(entries);
        if (!collisions.empty()) {
            NXLOG_E(kTag, "menu entry collision: %s", collisions.front().c_str());
            if (error) *error = "menu entry collision: " + collisions.front();
            return 0;
        }
    }
    for (const Replacement& r : kReplacements) {
        const auto it = labels.find(r.label);
        if (it == labels.end() || it->second >= texts.size()) continue;
        Bytes text(r.text, r.text + std::strlen(r.text));
        if (texts[it->second] == text) continue;
        texts[it->second] = text;
        expected[it->second] = std::move(text);
        ++changed;
    }
    if (changed == 0) return 0;

    Bytes table;
    append32(table, static_cast<uint32_t>(texts.size()));
    const size_t offsets_at = table.size();
    table.resize(offsets_at + 4 * texts.size(), 0);
    for (size_t i = 0; i < texts.size(); ++i) {
        write32(table, offsets_at + 4 * i, static_cast<uint32_t>(table.size()));
        table.insert(table.end(), texts[i].begin(), texts[i].end());
        table.push_back(0);
    }
    if (table.size() > 0xFFFFFFFFull) {
        if (error) *error = "the rebuilt TXT2 is too large";
        return 0;
    }

    Bytes out(file.begin(), file.begin() + kHeader);
    for (const Section& s : sections) {
        if (s.tag == std::array<char, 4>{'T', 'X', 'T', '2'}) {
            out.insert(out.end(), s.tag.begin(), s.tag.end());
            append32(out, static_cast<uint32_t>(table.size()));
            out.insert(out.end(), 8, 0);
            out.insert(out.end(), table.begin(), table.end());
            while (out.size() % 16 != 0) out.push_back(0);
        } else {
            out.insert(out.end(), file.begin() + static_cast<long>(s.header), file.begin() + static_cast<long>(s.end));
        }
    }
    if (out.size() > 0xFFFFFFFFull) {
        if (error) *error = "the rebuilt MSBT is too large";
        return 0;
    }
    write32(out, 0x12, static_cast<uint32_t>(out.size()));

    // Read the result back before it can reach the game: every label must map
    // to the expected text and every other label must keep its own.
    std::vector<Section> check_sections;
    if (!parse_sections(out, &check_sections, &why)) {
        if (error) *error = "the rebuilt MSBT does not parse: " + why;
        return 0;
    }
    const Section* check_txt = find_section(check_sections, "TXT2");
    std::vector<Bytes> check_texts;
    bool check_utf16 = false;
    if (!check_txt || !parse_texts(out, *check_txt, &check_texts, &check_utf16, &why) || check_texts.size() != texts.size()) {
        if (error) *error = "the rebuilt MSBT texts do not parse";
        return 0;
    }
    for (const auto& [index, want] : expected) {
        if (index >= check_texts.size() || check_texts[index] != want) {
            if (error) *error = "the rebuilt MSBT does not hold the new menu text";
            return 0;
        }
    }
    file.swap(out);
    return changed;
}

bool patch_msbt_zst(const Bytes& compressed, Bytes* out, size_t* labels_changed, std::string* error) {
    if (error) error->clear();
    if (labels_changed) *labels_changed = 0;
    if (!out) {
        if (error) *error = "no output buffer";
        return false;
    }
    Bytes plain;
    std::string why;
    if (!decompress(compressed, &plain, &why)) {
        if (error) *error = why;
        return false;
    }
    const size_t changed = patch_msbt(plain, &why);
    if (!why.empty()) {
        if (error) *error = why;
        return false;
    }
    if (changed == 0) return false;
    Bytes packed;
    if (!compress(plain, &packed, &why)) {
        if (error) *error = why;
        return false;
    }
    *out = std::move(packed);
    if (labels_changed) *labels_changed = changed;
    return true;
}

std::string ensure_text_override() {
    OverrideState& s = override_state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.generated) {
        s.generated = true;
        generate_override();
    }
    return s.dir;
}

bool open_for_shop(Opener opener) {
    if (!enabled()) return false;
    const std::string text = ensure_text_override();
    if (text.empty()) {
        NXLOG_W(kTag,
                "[WeaveCore] gamebanana_menu: the menu text override is not available (%s); the browser was not opened and the shop "
                "applet stays cancelled",
                override_state().why.c_str());
        return false;
    }
    if (!opener) return false;
    const bool ok = opener(kUrl);
    if (ok) {
        NXLOG_I(kTag, "[WeaveCore] gamebanana_menu: opened %s in the default browser; the shop applet still ends cancelled", kUrl);
    } else {
        NXLOG_W(kTag,
                "[WeaveCore] gamebanana_menu: the default browser could not open %s; the dialog result is unchanged", kUrl);
    }
    return ok;
}

void open_for_shop_async() {
    if (!enabled()) return;
    std::thread([] {
        open_for_shop(&platform::open_url);
    }).detach();
}

void reset_for_tests() {
    OverrideState& s = override_state();
    std::lock_guard<std::mutex> lk(s.mu);
    s.generated = false;
    s.dir.clear();
    s.why.clear();
}

}  // namespace nxrt::gamebanana
