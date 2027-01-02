// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave: named game configuration profiles (fortunesweave_profiles.h).
//
// A profile is a set of values for the Game page's verified keys only. It never contains save data, mods, game dumps or keys from
// other launcher pages. Profiles live in "<emblemweave.ini>.profiles"; one profile can be exported to or imported from a single file.
// Every import is sanitized: unknown keys are dropped, ranges are clamped, values are normalized to the runtime's own words, and
// Windows-only values (FFmpeg video decoding / D3D11VA) fall back to portable defaults on Linux. Nothing here writes any file
// itself except load_store/save_store; the F1 page applies a profile through the normal ini_put path so emblemweave.ini and controls.ini
// stay the single source of truth.
#pragma once

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <string>
#include <vector>

namespace nxrt::games::fortunesweave::profiles {

struct Profile {
    std::string name;
    std::map<std::string, std::string> values;   // "section.key" -> value
};

struct Store {
    std::vector<Profile> profiles;
};

// Every key a profile may carry, with the runtime default, in a stable order.
struct KeyDef {
    const char* key;
    const char* def;
};
inline constexpr KeyDef kProfileKeys[] = {
    {"fortunesweave.output", "console"},
    {"fortunesweave.ultrawide", "auto"},
    {"fortunesweave.wide_textures", "auto"},
    {"fortunesweave.ultrawide_images", "fill"},
    {"fortunesweave.render_ratio", "0"},
    {"fortunesweave.render", ""},
    {"fortunesweave.shadow_size", "0"},
    {"fortunesweave.quality", "console"},
    {"fortunesweave.reflections", "full"},
    {"fortunesweave.ambient_occlusion", "1"},
    {"fortunesweave.crowd_detail", "full"},
    {"fortunesweave.scenery_detail", "full"},
    {"fortunesweave.rt_pool_overflow_mb", "3072"},
    {"fortunesweave.cloth_gravity", "accel"},
    {"fortunesweave.file_cache_mb", "0"},
    {"fortunesweave.cursor", "game"},
    {"fortunesweave.cursor_real_time", "1"},
    {"media.movies", "host"},
    {"media.movie_decoder", "dav1d"},
    {"media.movie_hwaccel", "1"},
    {"display.npc_distance", "1"},
    {"display.windows_hdr", "preserve"},
    {"tweaks.language", ""},
};
inline constexpr int kProfileKeyCount = static_cast<int>(sizeof kProfileKeys / sizeof kProfileKeys[0]);

inline const char* default_for(const std::string& key) {
    for (const KeyDef& k : kProfileKeys)
        if (key == k.key) return k.def;
    return nullptr;
}
inline bool is_profile_key(const std::string& key) { return default_for(key) != nullptr; }

inline std::string trim(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && (s[a] == ' ' || s[a] == '\t' || s[a] == '\r' || s[a] == '\n')) ++a;
    while (b > a && (s[b - 1] == ' ' || s[b - 1] == '\t' || s[b - 1] == '\r' || s[b - 1] == '\n')) --b;
    return s.substr(a, b - a);
}
inline std::string lower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}
inline bool parse_int(const std::string& text, long long* out) {
    const std::string t = trim(text);
    if (t.empty()) return false;
    char* end = nullptr;
    const long long v = std::strtoll(t.c_str(), &end, 10);
    if (!end || *end != '\0') return false;
    *out = v;
    return true;
}
inline bool parse_double(const std::string& text, double* out) {
    const std::string t = trim(text);
    if (t.empty()) return false;
    char* end = nullptr;
    const double v = std::strtod(t.c_str(), &end);
    if (!end || *end != '\0' || !std::isfinite(v)) return false;
    *out = v;
    return true;
}
inline std::string num_text(double v) {
    char buf[40];
    std::snprintf(buf, sizeof buf, "%.6g", v);
    return buf;
}

// Normalizes one value to the runtime's canonical word/number. False when the value is not valid for the key. `windows` selects
// the platform restrictions: Linux builds never accept FFmpeg/D3D11VA decoding and never manage Windows HDR.
inline bool sanitize_value(const std::string& key, const std::string& raw, bool windows, std::string* out) {
    const std::string v = trim(raw);
    const std::string l = lower(v);
    auto one_of = [&](std::initializer_list<const char*> allowed) -> bool {
        for (const char* a : allowed)
            if (l == a) {
                *out = a;
                return true;
            }
        return false;
    };
    auto boolean = [&](const char* on_word, const char* off_word) -> bool {
        if (l == "1" || l == "true" || l == "yes" || l == "on") *out = on_word;
        else if (l == "0" || l == "false" || l == "no" || l == "off") *out = off_word;
        else return false;
        return true;
    };
    if (key == "fortunesweave.output") {
        if (one_of({"console", "720p", "1080p", "1440p", "2160p", "2560x1080", "3440x1440", "5120x1440", "5120x2160", "7680x2160", "window"}))
            return true;
        if (l == "4k") {
            *out = "2160p";
            return true;
        }
        int w = 0, h = 0;
        char tail = 0;
        if (std::sscanf(l.c_str(), "%dx%d%c", &w, &h, &tail) == 2 && w >= 320 && w <= 16384 && h >= 320 && h <= 16384) {
            *out = std::to_string(w) + "x" + std::to_string(h);
            return true;
        }
        return false;
    }
    if (key == "fortunesweave.ultrawide" || key == "fortunesweave.wide_textures") return one_of({"auto", "off"});
    if (key == "fortunesweave.ultrawide_images") return one_of({"fill", "fit", "stretch"});
    if (key == "fortunesweave.render_ratio") {
        double x = 0;
        if (!parse_double(v, &x)) return false;
        if (x != 0 && (x < 0.25 || x > 1.0)) return false;
        *out = x == 0 ? "0" : num_text(x);
        return true;
    }
    if (key == "fortunesweave.render") {
        if (v.empty() || l == "none" || l == "off") {
            *out = "";
            return true;
        }
        int w = 0, h = 0;
        char tail = 0;
        if (std::sscanf(l.c_str(), "%dx%d%c", &w, &h, &tail) == 2 && w >= 320 && w <= 16384 && h >= 320 && h <= 16384) {
            *out = std::to_string(w) + "x" + std::to_string(h);
            return true;
        }
        return false;
    }
    if (key == "fortunesweave.shadow_size") {
        long long n = 0;
        if (!parse_int(v, &n)) return false;
        const long long ok[] = {0, 1024, 1536, 2048, 3072, 4096, 6144, 8192};
        for (long long a : ok)
            if (n == a) {
                *out = std::to_string(n);
                return true;
            }
        return false;
    }
    if (key == "fortunesweave.quality") return one_of({"console", "docked", "handheld"});
    if (key == "fortunesweave.reflections") return one_of({"full", "reduced", "off"});
    if (key == "fortunesweave.ambient_occlusion" || key == "fortunesweave.cursor_real_time") {
        if (key == "fortunesweave.ambient_occlusion") return boolean("1", "0");
        return boolean("1", "0");
    }
    if (key == "fortunesweave.crowd_detail" || key == "fortunesweave.scenery_detail") return one_of({"full", "reduced"});
    if (key == "fortunesweave.rt_pool_overflow_mb") {
        long long n = 0;
        if (!parse_int(v, &n)) return false;
        n = std::clamp<long long>(n, 0, 3072);
        *out = std::to_string(n);
        return true;
    }
    if (key == "fortunesweave.cloth_gravity") return one_of({"accel", "match"});
    if (key == "fortunesweave.file_cache_mb") {
        long long n = 0;
        if (!parse_int(v, &n)) return false;
        // 0 = off; other values start at 512 MiB (the runtime raises smaller values to 512).
        n = n <= 0 ? 0 : std::clamp<long long>(n, 512, 8192);
        *out = std::to_string(n);
        return true;
    }
    if (key == "fortunesweave.cursor") return one_of({"game", "system"});
    if (key == "media.movies") return one_of({"host", "skip"});
    if (key == "media.movie_decoder") {
        if (!one_of({"dav1d", "ffmpeg"})) return false;
        if (!windows && *out == "ffmpeg") *out = "dav1d";   // Windows-only decoder path
        return true;
    }
    if (key == "media.movie_hwaccel") {
        if (!boolean("1", "0")) return false;
        if (!windows) *out = "0";                          // D3D11VA is Windows-only
        return true;
    }
    if (key == "display.npc_distance") {
        double x = 0;
        if (!parse_double(v, &x) || x < 1.0 || x > 4.0) return false;
        *out = num_text(x);
        return true;
    }
    if (key == "display.windows_hdr") {
        if (!one_of({"preserve", "auto", "on"})) return false;
        if (!windows) *out = "preserve";                   // Windows Advanced Color has no equivalent here
        return true;
    }
    if (key == "tweaks.language") {
        if (v.empty() || l == "auto") {
            *out = "";
            return true;
        }
        static const char* const kLang[] = {"AmericanEnglish", "BritishEnglish", "Japanese", "French",    "CanadianFrench", "German",
                                            "Italian",         "Spanish",        "LatinAmericanSpanish", "Korean", "SimplifiedChinese", "TraditionalChinese"};
        for (const char* a : kLang)
            if (l == lower(a)) {
                *out = a;
                return true;
            }
        return false;
    }
    return false;
}

// Drops unknown keys and invalid values, normalizes the rest, and applies the platform restrictions. Unknown keys are never
// carried into the applied result, so an import cannot touch unrelated settings. Returns the number of dropped keys.
inline int sanitize_profile(Profile* p, bool windows) {
    int dropped = 0;
    for (auto it = p->values.begin(); it != p->values.end();) {
        std::string canonical;
        if (!is_profile_key(it->first) || !sanitize_value(it->first, it->second, windows, &canonical)) {
            it = p->values.erase(it);
            ++dropped;
            continue;
        }
        it->second = canonical;
        ++it;
    }
    p->name = trim(p->name);
    return dropped;
}

// Are two values the same setting? Compares by meaning (case, boolean words, numbers) after sanitizing.
inline bool same_value(const std::string& key, const std::string& a, const std::string& b, bool windows) {
    std::string x, y;
    if (!sanitize_value(key, a, windows, &x) || !sanitize_value(key, b, windows, &y)) return lower(trim(a)) == lower(trim(b));
    return x == y;
}

// Keys that differ from the defaults, as "key" strings in kProfileKeys order.
inline std::vector<std::string> differences_from_defaults(const std::map<std::string, std::string>& values, bool windows) {
    std::vector<std::string> out;
    for (const KeyDef& k : kProfileKeys) {
        auto it = values.find(k.key);
        if (it == values.end()) continue;
        if (!same_value(k.key, it->second, k.def, windows)) out.push_back(k.key);
    }
    return out;
}

// --- file format ----------------------------------------------------------------------------------------------------------
// nxprofiles 1
// [profile "Name"]
// fortunesweave.output = 1440p
// ...
// Quotes are not allowed in profile names (so the header stays unambiguous); a name is trimmed and limited to 48 bytes.

inline bool valid_name(const std::string& raw, std::string* out) {
    const std::string n = trim(raw);
    if (n.empty() || n.size() > 48) return false;
    for (char c : n)
        if (c == '"' || c == '\n' || c == '\r' || c == '[' || c == ']') return false;
    if (out) *out = n;
    return true;
}

inline std::string format_profiles(const Store& store) {
    std::string text = "nxprofiles 1\n";
    for (const Profile& p : store.profiles) {
        text += "\n[profile \"" + p.name + "\"]\n";
        for (const KeyDef& k : kProfileKeys) {
            auto it = p.values.find(k.key);
            if (it != p.values.end()) text += std::string(k.key) + " = " + it->second + "\n";
        }
    }
    return text;
}

inline bool parse_profiles(const std::string& text, Store* out, std::string* err) {
    if (!out) return false;
    out->profiles.clear();
    bool header = false;
    Profile* cur = nullptr;
    size_t pos = 0;
    int line_no = 0;
    while (pos <= text.size()) {
        size_t end = text.find('\n', pos);
        if (end == std::string::npos) end = text.size();
        std::string line = text.substr(pos, end - pos);
        pos = end + 1;
        ++line_no;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line_no == 1 && line.size() >= 3 && static_cast<unsigned char>(line[0]) == 0xef && static_cast<unsigned char>(line[1]) == 0xbb &&
            static_cast<unsigned char>(line[2]) == 0xbf)
            line.erase(0, 3);
        const std::string t = trim(line);
        if (t.empty() || t[0] == '#' || t[0] == ';') {
            if (end == text.size()) break;
            continue;
        }
        if (!header) {
            if (t != "nxprofiles 1") {
                if (err) *err = "not a profiles file (expected nxprofiles 1)";
                return false;
            }
            header = true;
            if (end == text.size()) break;
            continue;
        }
        if (t.rfind("[profile \"", 0) == 0 && t.size() > 12 && t.back() == ']' && t[t.size() - 2] == '"') {
            Profile p;
            const std::string nm = t.substr(10, t.size() - 12);
            if (!valid_name(nm, &p.name)) {
                if (err) *err = "line " + std::to_string(line_no) + ": invalid profile name";
                return false;
            }
            out->profiles.push_back(std::move(p));
            cur = &out->profiles.back();
        } else if (const size_t eq = t.find('='); eq != std::string::npos) {
            if (!cur) {
                if (err) *err = "line " + std::to_string(line_no) + ": key outside a profile";
                return false;
            }
            const std::string key = lower(trim(t.substr(0, eq)));
            const std::string value = trim(t.substr(eq + 1));
            if (!is_profile_key(key)) continue;   // unknown keys are ignored, not an error
            cur->values[key] = value;
        } else {
            if (err) *err = "line " + std::to_string(line_no) + ": unexpected text";
            return false;
        }
        if (end == text.size()) break;
    }
    if (!header) {
        if (err) *err = "empty profiles file";
        return false;
    }
    return true;
}

inline std::string format_profile_file(const Profile& p) {
    Store s;
    s.profiles.push_back(p);
    return format_profiles(s);
}

inline bool parse_profile_file(const std::string& text, Profile* out, std::string* err) {
    Store s;
    if (!parse_profiles(text, &s, err)) return false;
    if (s.profiles.empty()) {
        if (err) *err = "the file contains no profile";
        return false;
    }
    if (s.profiles.size() > 1) {
        if (err) *err = "the file contains " + std::to_string(s.profiles.size()) + " profiles; export one profile per file";
        return false;
    }
    *out = std::move(s.profiles[0]);
    return true;
}

inline bool load_profiles(const std::string& path, Store* out, std::string* err) {
    std::FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) {
        if (out) out->profiles.clear();
        if (err) *err = "no profiles yet";
        return false;
    }
    std::string text;
    char buf[4096];
    size_t n = 0;
    while ((n = std::fread(buf, 1, sizeof buf, f)) > 0) text.append(buf, n);
    std::fclose(f);
    if (!parse_profiles(text, out, err)) return false;
    return true;
}

inline bool save_profiles(const std::string& path, const Store& store, std::string* err) {
    const std::string tmp = path + ".tmp";
    std::FILE* f = std::fopen(tmp.c_str(), "wb");
    if (!f) {
        if (err) *err = "cannot open " + tmp;
        return false;
    }
    const std::string text = format_profiles(store);
    const bool ok = std::fwrite(text.data(), 1, text.size(), f) == text.size() && std::fclose(f) == 0;
    if (!ok) {
        std::remove(tmp.c_str());
        if (err) *err = "cannot write " + tmp;
        return false;
    }
    std::remove(path.c_str());
    if (std::rename(tmp.c_str(), path.c_str()) != 0) {
        std::remove(tmp.c_str());
        if (err) *err = "cannot replace " + path;
        return false;
    }
    return true;
}

}  // namespace nxrt::games::fortunesweave::profiles
