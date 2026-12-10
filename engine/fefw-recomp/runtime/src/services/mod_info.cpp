// SPDX-License-Identifier: GPL-3.0-or-later
// Reads the launcher's GameBanana cache for the F1 menu's Mods tab (include/nxrt/mod_info.h).
#include "nxrt/mod_info.h"

#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <sstream>

namespace nxrt::mod_info {
namespace {

namespace fs = std::filesystem;

std::string read_text(const fs::path& path) {
    std::ifstream in(path, std::ios::binary);
    if (!in) return {};
    std::ostringstream text;
    text << in.rdbuf();
    return text.str();
}

// The value of one string field of a JSON object written by serde_json (`"key":"value"`, no spaces before the
// colon). Returns false when the key is absent. Escapes become their plain character; \uXXXX becomes '?' because no
// field the menu shows uses one.
bool field(const std::string& block, const char* key, std::string* out) {
    // `"key":"value"` is how serde_json writes it; a space after the colon is allowed too, because a file written
    // by another tool (a script filling the cache, a hand edit) may have one.
    const std::string head = std::string("\"") + key + "\":";
    size_t i = block.find(head);
    if (i == std::string::npos) return false;
    i += head.size();
    while (i < block.size() && (block[i] == ' ' || block[i] == '\t' || block[i] == '\n' || block[i] == '\r')) ++i;
    if (i >= block.size() || block[i] != '"') return false;
    ++i;
    std::string value;
    for (; i < block.size(); ++i) {
        const char c = block[i];
        if (c == '\\' && i + 1 < block.size()) {
            const char e = block[++i];
            switch (e) {
                case 'n': value += '\n'; break;
                case 't': value += '\t'; break;
                case 'r': break;
                case 'u': i += 4; value += '?'; break;
                default: value += e; break;
            }
            continue;
        }
        if (c == '"') break;
        value += c;
    }
    *out = std::move(value);
    return true;
}

// The end of the object that starts at `open` (the index of its '{'), counting nested ones. A quote starts a
// string whose braces and escapes do not count. `text.size()` when the object never closes.
size_t object_end(const std::string& text, size_t open) {
    int depth = 0;
    bool in_string = false;
    for (size_t i = open; i < text.size(); ++i) {
        const char c = text[i];
        if (in_string) {
            if (c == '\\') ++i;
            else if (c == '"') in_string = false;
            continue;
        }
        if (c == '"') in_string = true;
        else if (c == '{') ++depth;
        else if (c == '}' && --depth == 0) return i;
    }
    return text.size();
}

unsigned long long number_after(const std::string& text, const std::string& head) {
    const size_t i = text.find(head);
    if (i == std::string::npos) return 0;
    size_t j = i + head.size();
    while (j < text.size() && (text[j] == ' ' || text[j] == '\t' || text[j] == '\n' || text[j] == '\r')) ++j;
    unsigned long long n = 0;
    bool any = false;
    for (; j < text.size() && text[j] >= '0' && text[j] <= '9'; ++j) {
        n = n * 10 + static_cast<unsigned long long>(text[j] - '0');
        any = true;
    }
    return any ? n : 0;
}

}  // namespace

std::string launcher_dir() {
#ifdef _WIN32
    const char* appdata = std::getenv("APPDATA");
    if (!appdata || !*appdata) return {};
    return std::string(appdata) + "\\EmblemWeave";
#else
    const char* xdg = std::getenv("XDG_CONFIG_HOME");
    if (xdg && *xdg) return std::string(xdg) + "/EmblemWeave";
    const char* home = std::getenv("HOME");
    if (!home || !*home) return {};
    return std::string(home) + "/.config/EmblemWeave";
#endif
}

std::string page_url(unsigned long long id) {
    return "https://gamebanana.com/mods/" + std::to_string(id);
}

std::vector<Page> launcher_pages() {
    std::vector<Page> pages;
    const std::string dir = launcher_dir();
    if (dir.empty()) return pages;
    const std::string text = read_text(fs::u8path(dir) / "mod-info-cache.json");
    if (text.empty()) return pages;
    const size_t entries = text.find("\"entries\"");
    if (entries == std::string::npos) return pages;
    size_t i = text.find('{', entries);
    if (i == std::string::npos) return pages;
    ++i;   // past the entries object's own brace
    while (i < text.size()) {
        // Each entry is written as `"<id>":{"fetched":N,"m":{...}}`.
        const size_t key_open = text.find('"', i);
        if (key_open == std::string::npos) break;
        const size_t key_close = text.find('"', key_open + 1);
        if (key_close == std::string::npos) break;
        const std::string key = text.substr(key_open + 1, key_close - key_open - 1);
        if (key.empty() || key.find_first_not_of("0123456789") != std::string::npos) break;   // the end of the object
        const size_t value_open = text.find('{', key_close);
        if (value_open == std::string::npos) break;
        const size_t value_close = object_end(text, value_open);
        if (value_close >= text.size()) break;
        const std::string block = text.substr(value_open, value_close - value_open + 1);
        Page p;
        try {
            p.id = std::stoull(key);
        } catch (...) {
            break;   // not an id: the entries object has ended
        }
        field(block, "name", &p.name);
        field(block, "author", &p.author);
        field(block, "version", &p.version);
        field(block, "description", &p.description);
        if (!p.name.empty()) pages.push_back(std::move(p));
        const size_t comma = text.find(',', value_close);
        if (comma == std::string::npos) break;
        i = comma + 1;
    }
    return pages;
}

const Page* find(const std::vector<Page>& pages, unsigned long long id) {
    if (id == 0) return nullptr;
    for (const Page& p : pages)
        if (p.id == id) return &p;
    return nullptr;
}

unsigned long long installed_id(const std::string& folder) {
    if (folder.empty()) return 0;
    const std::string text = read_text(fs::u8path(folder) / "emblemweave.json");
    if (text.empty()) return 0;
    return number_after(text, "\"gamebanana_id\":");
}

bool allowed_source_url(const std::string& url) {
    static const char kHttps[] = "https://";
    if (url.size() <= sizeof kHttps - 1 || url.compare(0, sizeof kHttps - 1, kHttps) != 0) return false;
    std::string host;
    for (size_t i = sizeof kHttps - 1; i < url.size() && url[i] != '/' && url[i] != '?' && url[i] != '#'; ++i)
        host += static_cast<char>(std::tolower(static_cast<unsigned char>(url[i])));
    const size_t at = host.rfind('@');   // `https://evil.example@github.com/` really is github.com; `github.com@evil/` is not
    if (at != std::string::npos) host.erase(0, at + 1);
    const size_t colon = host.find(':');
    if (colon != std::string::npos) host.erase(colon);
    return host == "github.com" || host == "gamebanana.com" || host == "www.gamebanana.com";
}

std::string source_url(const std::string& folder, unsigned long long gamebanana_id) {
    if (gamebanana_id != 0) return page_url(gamebanana_id);
    if (folder.empty()) return {};
    const fs::path dir = fs::u8path(folder);
    const std::string text = read_text(dir / "emblemweave.json");
    if (!text.empty()) {
        std::string url;
        if (field(text, "source", &url) && allowed_source_url(url)) return url;
    }
    // UNBURGER is installed from its own repository and records no page: nothing in the install names it, so the
    // project is named here by the folder the launcher gives it.
    std::string leaf = dir.filename().string();
    for (char& c : leaf) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    if (leaf.find("unburger") != std::string::npos) return "https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger";
    return {};
}

bool thumbnail(unsigned long long id, std::vector<unsigned char>* rgba, int* w, int* h) {
    if (id == 0) return false;
    const std::string dir = launcher_dir();
    if (dir.empty()) return false;
    const fs::path path = fs::u8path(dir) / "mod-thumbs" / (std::to_string(id) + ".ewthumb");
    std::ifstream in(path, std::ios::binary);
    if (!in) return false;
    unsigned char header[12]{};
    if (!in.read(reinterpret_cast<char*>(header), 12)) return false;
    if (header[0] != 'E' || header[1] != 'W' || header[2] != 'T' || header[3] != 'H') return false;
    auto le32 = [](const unsigned char* p) {
        return static_cast<unsigned>(p[0]) | (static_cast<unsigned>(p[1]) << 8) | (static_cast<unsigned>(p[2]) << 16) |
               (static_cast<unsigned>(p[3]) << 24);
    };
    const unsigned width = le32(header + 4), height = le32(header + 8);
    // A preview is at most 5 MB on its way in; 8192 x 8192 of RGBA is far past any real one and guards the read.
    if (width == 0 || height == 0 || width > 8192 || height > 8192) return false;
    const std::size_t bytes = static_cast<std::size_t>(width) * height * 4;
    rgba->assign(bytes, 0);
    if (!in.read(reinterpret_cast<char*>(rgba->data()), static_cast<std::streamsize>(bytes))) return false;
    *w = static_cast<int>(width);
    *h = static_cast<int>(height);
    return true;
}

}  // namespace nxrt::mod_info
