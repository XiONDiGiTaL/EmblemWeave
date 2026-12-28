// SPDX-License-Identifier: GPL-3.0-or-later
// Reads the launcher's GameBanana cache for the F1 menu's Mods tab (include/nxrt/mod_info.h).
#include "nxrt/mod_info.h"

#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <map>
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

std::string trim_ws(const std::string& s) {
    const auto a = s.find_first_not_of(" \t\r\n");
    if (a == std::string::npos) return {};
    const auto b = s.find_last_not_of(" \t\r\n");
    return s.substr(a, b - a + 1);
}

std::string lower_ascii(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

// A small read-only JSON reader for the manifest identity fields. It validates the whole top-level object (so a
// broken file is reported, not half-read) and keeps only strings and string arrays; other values are syntax-checked
// and ignored. It is deliberately not a general JSON library: the launcher owns the full manifest policy.
struct JsonValue {
    enum Kind { Other, String, StringArray } kind = Other;
    std::string text;
    std::vector<std::string> items;
};

struct JsonReader {
    const std::string& s;
    size_t i = 0;
    std::string error;

    explicit JsonReader(const std::string& text) : s(text) {}

    void ws() {
        while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r')) ++i;
    }
    bool fail(const char* why) {
        if (error.empty()) error = std::string(why) + " at byte " + std::to_string(i);
        return false;
    }
    bool string(std::string* out) {
        ws();
        if (i >= s.size() || s[i] != '"') return fail("expected a string");
        ++i;
        std::string v;
        while (i < s.size()) {
            const unsigned char c = static_cast<unsigned char>(s[i++]);
            if (c == '"') {
                if (out) *out = std::move(v);
                return true;
            }
            if (c < 0x20) return fail("control character in a string");
            if (c != '\\') {
                v += static_cast<char>(c);
                continue;
            }
            if (i >= s.size()) return fail("unfinished escape");
            const char e = s[i++];
            switch (e) {
                case '"': case '\\': case '/': v += e; break;
                case 'b': v += '\b'; break;
                case 'f': v += '\f'; break;
                case 'n': v += '\n'; break;
                case 'r': v += '\r'; break;
                case 't': v += '\t'; break;
                case 'u':
                    if (i + 4 > s.size()) return fail("short \\u escape");
                    for (int k = 0; k < 4; ++k) {
                        const char h = s[i + static_cast<size_t>(k)];
                        if (!std::isxdigit(static_cast<unsigned char>(h))) return fail("bad \\u escape");
                    }
                    i += 4;
                    v += '?';
                    break;
                default: return fail("unknown escape");
            }
        }
        return fail("unterminated string");
    }
    bool literal(const char* word) {
        const size_t n = std::char_traits<char>::length(word);
        if (s.compare(i, n, word) != 0) return fail("unexpected literal");
        i += n;
        return true;
    }
    bool number() {
        if (i < s.size() && s[i] == '-') ++i;
        if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return fail("expected a number");
        if (s[i] == '0') ++i;
        else while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
        if (i < s.size() && s[i] == '.') {
            ++i;
            if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return fail("bad number fraction");
            while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
        }
        if (i < s.size() && (s[i] == 'e' || s[i] == 'E')) {
            ++i;
            if (i < s.size() && (s[i] == '+' || s[i] == '-')) ++i;
            if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return fail("bad number exponent");
            while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
        }
        return true;
    }
    bool value(JsonValue* out, int depth) {
        if (depth > 64) return fail("nesting is too deep");
        ws();
        if (i >= s.size()) return fail("expected a value");
        if (s[i] == '"') {
            std::string v;
            if (!string(&v)) return false;
            if (out) { out->kind = JsonValue::String; out->text = std::move(v); }
            return true;
        }
        if (s[i] == '{') {
            ++i;
            ws();
            if (i < s.size() && s[i] == '}') { ++i; return true; }
            for (;;) {
                std::string key;
                if (!string(&key)) return false;
                ws();
                if (i >= s.size() || s[i] != ':') return fail("expected ':'");
                ++i;
                if (!value(nullptr, depth + 1)) return false;
                ws();
                if (i < s.size() && s[i] == ',') { ++i; continue; }
                if (i < s.size() && s[i] == '}') { ++i; return true; }
                return fail("expected ',' or '}'");
            }
        }
        if (s[i] == '[') {
            ++i;
            ws();
            std::vector<std::string> items;
            bool all_strings = true;
            if (i < s.size() && s[i] == ']') { ++i; }
            else {
                for (;;) {
                    JsonValue item;
                    if (!value(&item, depth + 1)) return false;
                    if (item.kind == JsonValue::String) items.push_back(std::move(item.text));
                    else all_strings = false;
                    ws();
                    if (i < s.size() && s[i] == ',') { ++i; continue; }
                    if (i < s.size() && s[i] == ']') { ++i; break; }
                    return fail("expected ',' or ']'");
                }
            }
            if (out && all_strings) { out->kind = JsonValue::StringArray; out->items = std::move(items); }
            return true;
        }
        if (s[i] == 't') return literal("true");
        if (s[i] == 'f') return literal("false");
        if (s[i] == 'n') return literal("null");
        return number();
    }
};

struct ManifestFile {
    bool exists = false;
    bool valid = false;
    std::string error;
    std::map<std::string, JsonValue> fields;
};

ManifestFile read_manifest_file(const fs::path& path) {
    ManifestFile out;
    std::ifstream in(path, std::ios::binary);
    if (!in) return out;
    out.exists = true;
    std::ostringstream buf;
    buf << in.rdbuf();
    if (in.bad()) {
        out.error = "could not read " + path.filename().string();
        return out;
    }
    const std::string text = buf.str();
    JsonReader r(text);
    r.ws();
    if (r.i >= text.size() || text[r.i] != '{') {
        out.error = "the top-level value is not a JSON object";
        return out;
    }
    ++r.i;
    r.ws();
    bool ok = true;
    if (r.i < text.size() && text[r.i] == '}') {
        ++r.i;
    } else {
        for (;;) {
            std::string key;
            if (!r.string(&key)) { ok = false; break; }
            r.ws();
            if (r.i >= text.size() || text[r.i] != ':') { ok = r.fail("expected ':'"); break; }
            ++r.i;
            JsonValue v;
            if (!r.value(&v, 0)) { ok = false; break; }
            out.fields[std::move(key)] = std::move(v);
            r.ws();
            if (r.i < text.size() && text[r.i] == ',') { ++r.i; continue; }
            if (r.i < text.size() && text[r.i] == '}') { ++r.i; break; }
            ok = r.fail("expected ',' or '}'");
            break;
        }
    }
    r.ws();
    if (ok && r.i != text.size()) ok = r.fail("trailing data after the object");
    if (!ok) {
        out.error = r.error.empty() ? "invalid JSON" : r.error;
        return out;
    }
    out.valid = true;
    return out;
}

const JsonValue* find_field(const ManifestFile& f, const std::vector<const char*>& keys, const char* label,
                            std::string* warning) {
    for (const char* key : keys) {
        const auto it = f.fields.find(key);
        if (it == f.fields.end()) continue;
        if (it->second.kind == JsonValue::String || it->second.kind == JsonValue::StringArray) return &it->second;
        if (warning && warning->empty()) *warning = std::string(label) + ": " + key + " has the wrong type and was ignored";
        return nullptr;
    }
    return nullptr;
}

std::string one_string(const JsonValue* v) {
    if (!v || v->kind != JsonValue::String) return {};
    return trim_ws(v->text);
}

std::vector<std::string> list_strings(const JsonValue* v) {
    std::vector<std::string> out;
    if (!v) return out;
    auto add = [&](const std::string& raw) {
        std::string t = trim_ws(raw);
        if (!t.empty() && std::find(out.begin(), out.end(), t) == out.end()) out.push_back(std::move(t));
    };
    if (v->kind == JsonValue::String) add(v->text);
    else if (v->kind == JsonValue::StringArray)
        for (const std::string& s : v->items) add(s);
    return out;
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

InstalledManifest installed_manifest(const std::string& folder) {
    InstalledManifest out;
    if (folder.empty()) return out;
    const fs::path dir = fs::u8path(folder);
    const ManifestFile primary = read_manifest_file(dir / "emblemweave.json");
    const ManifestFile plugin = read_manifest_file(dir / "plugin.json");
    if (!primary.exists && !plugin.exists) return out;
    out.present = true;
    const ManifestFile* first = primary.exists ? &primary : &plugin;
    out.source = first == &primary ? "emblemweave.json" : "plugin.json";
    if (first->exists && !first->valid) {
        out.invalid = true;
        out.error = std::string(out.source) + ": " + first->error;
    }
    // A broken emblemweave.json does not hide readable fallback fields in plugin.json, but invalid stays true so
    // the caller never presents the folder as clean.
    const ManifestFile* files[] = {&primary, &plugin};
    auto pick_string = [&](const std::vector<const char*>& keys, std::string* dst, const char* label) {
        if (!dst->empty()) return;
        for (const ManifestFile* f : files) {
            if (!f->exists || !f->valid) continue;
            std::string warning;
            const JsonValue* v = find_field(*f, keys, label, &warning);
            if (v && v->kind == JsonValue::String) {
                *dst = one_string(v);
                if (!dst->empty()) return;
            }
            if (!warning.empty() && out.error.empty()) out.error = warning;
        }
    };
    auto pick_list = [&](const std::vector<const char*>& keys, std::vector<std::string>* dst, const char* label) {
        if (!dst->empty()) return;
        for (const ManifestFile* f : files) {
            if (!f->exists || !f->valid) continue;
            std::string warning;
            const JsonValue* v = find_field(*f, keys, label, &warning);
            if (v) {
                *dst = list_strings(v);
                if (!dst->empty()) return;
            }
            if (!warning.empty() && out.error.empty()) out.error = warning;
        }
    };
    pick_string({"id", "mod_id"}, &out.id, "manifest");
    pick_string({"title", "name"}, &out.title, "manifest");
    pick_string({"version"}, &out.version, "manifest");
    pick_string({"author", "authors"}, &out.author, "manifest");
    pick_list({"dependencies"}, &out.dependencies, "manifest");
    pick_list({"conflicts"}, &out.conflicts, "manifest");
    pick_list({"supported_api_versions", "supported_api_version"}, &out.supported_api_versions, "manifest");
    pick_list({"required_runtime", "required_runtimes"}, &out.required_runtime, "manifest");
    pick_list({"supported_game_version", "supported_game_versions"}, &out.supported_game_version, "manifest");
    pick_list({"required_capabilities", "requires_capabilities"}, &out.required_capabilities, "manifest");
    if (out.error.empty() && primary.exists && !primary.valid) out.error = "emblemweave.json: " + primary.error;
    return out;
}

bool api_versions_accept(const std::vector<std::string>& tokens, const char* ns, unsigned version, bool* stated) {
    if (stated) *stated = false;
    if (!ns || !*ns) return true;
    const std::string want_ns = lower_ascii(ns);
    bool any = false;
    bool matched = false;
    for (const std::string& raw : tokens) {
        const std::string token = trim_ws(raw);
        const size_t colon = token.find(':');
        if (colon == std::string::npos) {
            if (lower_ascii(token) == want_ns) {   // a bare namespace name is a malformed range, not an absent one
                if (stated) *stated = true;
                return false;
            }
            continue;
        }
        if (lower_ascii(token.substr(0, colon)) != want_ns) continue;
        any = true;
        if (stated) *stated = true;
        std::string range = token.substr(colon + 1);
        const size_t dash = range.find('-');
        auto parse_u32 = [](const std::string& s, unsigned* out) {
            const std::string t = trim_ws(s);
            if (t.empty() || t.size() > 9) return false;
            unsigned v = 0;
            for (char c : t) {
                if (c < '0' || c > '9') return false;
                v = v * 10 + static_cast<unsigned>(c - '0');
            }
            *out = v;
            return true;
        };
        unsigned lo = 0, hi = 0;
        if (dash == std::string::npos) {
            if (!parse_u32(range, &lo)) return false;
            hi = lo;
        } else {
            if (!parse_u32(range.substr(0, dash), &lo) || !parse_u32(range.substr(dash + 1), &hi) || lo > hi) return false;
        }
        if (version >= lo && version <= hi) matched = true;
    }
    if (stated) *stated = any;
    return !any || matched;
}

const char* runtime_id() {
#ifdef NXRT_HOST_ID
    return NXRT_HOST_ID;
#else
    return "emblemweave";
#endif
}

ManifestCompat manifest_compat(const InstalledManifest& mf, unsigned nxmod_version) {
    ManifestCompat out;
    auto tokens_for = [](const std::vector<std::string>& tokens, const std::string& ns) {
        std::vector<std::string> out_tokens;
        for (const std::string& raw : tokens) {
            const std::string t = trim_ws(raw);
            const size_t colon = t.find(':');
            const std::string key = lower_ascii(colon == std::string::npos ? t : t.substr(0, colon));
            if (key == ns) out_tokens.push_back(t);
        }
        return out_tokens;
    };
    auto join = [](const std::vector<std::string>& v) {
        std::string out;
        for (const std::string& s : v) {
            if (!out.empty()) out += ", ";
            out += s;
        }
        return out;
    };
    bool stated = false;
    const bool nxmod_ok = api_versions_accept(mf.supported_api_versions, "nxmod", nxmod_version, &stated);
    if (stated && !nxmod_ok) {
        out.errors.push_back("requires NxModApi " + join(tokens_for(mf.supported_api_versions, "nxmod")) +
                             "; this runtime provides NxModApi " + std::to_string(nxmod_version));
    }
    stated = false;
    const bool nxp_ok = api_versions_accept(mf.supported_api_versions, "nxp", 1, &stated);
    if (stated && !nxp_ok) {
        out.errors.push_back("requires NXP " + join(tokens_for(mf.supported_api_versions, "nxp")) +
                             "; this runtime provides NXP 1");
    }
    if (!mf.required_runtime.empty()) {
        const std::string host = lower_ascii(runtime_id());
        bool ok = false;
        for (const std::string& raw : mf.required_runtime) {
            const std::string t = lower_ascii(trim_ws(raw));
            if (t == "*" || t == "any" || t == host) ok = true;
        }
        if (!ok) out.errors.push_back("requires runtime " + join(mf.required_runtime) + "; this runtime is " + runtime_id());
    }
    if (!mf.required_capabilities.empty()) {
        static const char* const kProvided[] = {"nxp.nxmod", "nxp.host", "nxp.input", "nxp.render", "nxp.notice", "nxp.graphics"};
        for (const std::string& raw : mf.required_capabilities) {
            const std::string t = lower_ascii(trim_ws(raw));
            bool provided = false;
            for (const char* p : kProvided)
                if (t == p) provided = true;
            if (!provided) out.errors.push_back("requires capability: " + trim_ws(raw));
        }
    }
    if (!mf.supported_game_version.empty()) {
        bool wildcard_only = true;
        for (const std::string& raw : mf.supported_game_version) {
            const std::string t = lower_ascii(trim_ws(raw));
            if (t != "*" && t != "any") wildcard_only = false;
        }
        if (!wildcard_only)
            out.warnings.push_back("game version requirement not checked by the runtime: " + join(mf.supported_game_version));
    }
    return out;
}

ManifestEvaluation evaluate_manifest(const InstalledManifest& mf, const std::string& self_folder,
                                     const std::vector<InstalledMod>& mods, const ManifestLookupFn& manifest_for,
                                     unsigned nxmod_version) {
    ManifestEvaluation out;
    if (mf.invalid) out.errors.push_back("invalid manifest: " + mf.error);
    else if (!mf.error.empty()) out.warnings.push_back("manifest warning: " + mf.error);
    if (!mf.id.empty()) {
        int same_id = 0;
        const std::string want = lower_ascii(trim_ws(mf.id));
        for (const InstalledMod& o : mods)
            if (o.enabled && lower_ascii(trim_ws(manifest_for(o.folder).id)) == want) ++same_id;
        if (same_id > 1) out.errors.push_back("duplicate mod identifier among enabled mods: " + mf.id);
    }
    const ManifestCompat mc = manifest_compat(mf, nxmod_version);
    out.errors.insert(out.errors.end(), mc.errors.begin(), mc.errors.end());
    out.warnings.insert(out.warnings.end(), mc.warnings.begin(), mc.warnings.end());
    auto enabled_has = [&](const std::string& token) {
        const std::string want = lower_ascii(trim_ws(token));
        if (want.empty()) return false;
        for (const InstalledMod& o : mods) {
            if (!o.enabled || o.folder == self_folder) continue;
            const std::string& name = o.name;
            const size_t slash = name.rfind('/');
            const std::string leaf = slash == std::string::npos ? name : name.substr(slash + 1);
            if (lower_ascii(trim_ws(leaf)) == want || lower_ascii(trim_ws(name)) == want) return true;
            const InstalledManifest& omf = manifest_for(o.folder);
            if (!omf.id.empty() && lower_ascii(trim_ws(omf.id)) == want) return true;
            if (!omf.title.empty() && lower_ascii(trim_ws(omf.title)) == want) return true;
        }
        return false;
    };
    for (const std::string& dep : mf.dependencies) {
        if (!enabled_has(dep)) {
            out.missing_dependencies.push_back(dep);
            out.errors.push_back("missing dependency: " + dep);
        }
    }
    for (const std::string& c : mf.conflicts) {
        if (enabled_has(c)) {
            out.active_conflicts.push_back(c);
            out.errors.push_back("conflicts with enabled mod: " + c);
        }
    }
    return out;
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
