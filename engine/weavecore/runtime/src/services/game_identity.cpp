// SPDX-License-Identifier: GPL-3.0-or-later
// Game build identity detection (include/nxrt/game_identity.h).
#include "nxrt/game_identity.h"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <mutex>
#include <optional>
#include <sstream>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/cpu_info.h"
#include "nxrt/game.h"
#include "nxrt/mod_info.h"

namespace nxrt::game_identity {
namespace {

namespace fs = std::filesystem;

std::mutex g_mu;
std::optional<Identity> g_cached;
std::deque<std::string> g_cpu_keep;   // strings handed to cpu::set_game_build() must outlive the pointer

std::string u8str(const fs::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

std::string upper_ascii(std::string s) {
    for (char& c : s) c = static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
    return s;
}

std::string lower_ascii(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

uint64_t fnv1a(uint64_t h, const void* data, size_t n) {
    const unsigned char* p = static_cast<const unsigned char*>(data);
    for (size_t i = 0; i < n; ++i) {
        h ^= p[i];
        h *= 1099511628211ull;
    }
    return h;
}

struct FileEntry {
    std::string name;       // generic relative path, UTF-8
    uintmax_t size = 0;
    std::int64_t mtime = 0;
};

std::int64_t mtime_of(const fs::path& p) {
    std::error_code ec;
    const auto t = fs::last_write_time(p, ec);
    return ec ? 0 : static_cast<std::int64_t>(t.time_since_epoch().count());
}

// Every regular file below `dir`, sorted by relative generic path. Empty when the folder does not exist.
std::vector<FileEntry> list_files(const fs::path& dir) {
    std::vector<FileEntry> out;
    std::error_code ec;
    if (!fs::is_directory(dir, ec)) return out;
    for (fs::recursive_directory_iterator it(dir, fs::directory_options::skip_permission_denied, ec), end; !ec && it != end;
         it.increment(ec)) {
        std::error_code fec;
        if (!it->is_regular_file(fec)) continue;
        const fs::path rel = fs::relative(it->path(), dir, fec);
        if (fec) continue;
        FileEntry e;
        // generic relative path, UTF-8 (see u8str)
        e.name = u8str(rel);
        e.size = it->file_size(fec);
        if (fec) continue;
        e.mtime = mtime_of(it->path());
        out.push_back(std::move(e));
    }
    std::sort(out.begin(), out.end(), [](const FileEntry& a, const FileEntry& b) { return a.name < b.name; });
    return out;
}

// Cheap deterministic fingerprint of the selected ExeFS files (full content, sorted relative paths).
uint64_t exefs_fingerprint(const fs::path& dir, const std::vector<FileEntry>& files) {
    static const char kDomain[] = "emblemweave-exefs-fingerprint-v1";
    uint64_t h = 14695981039346656037ull;
    h = fnv1a(h, kDomain, sizeof kDomain - 1);
    const unsigned char nul = 0;
    h = fnv1a(h, &nul, 1);
    for (const FileEntry& f : files) {
        h = fnv1a(h, f.name.data(), f.name.size());
        h = fnv1a(h, &nul, 1);
        const std::string sz = std::to_string(f.size);
        h = fnv1a(h, sz.data(), sz.size());
        h = fnv1a(h, &nul, 1);
        std::ifstream in(dir / fs::u8path(f.name), std::ios::binary);
        if (!in) {
            const unsigned char missing = 1;
            h = fnv1a(h, &missing, 1);
            continue;
        }
        char buf[65536];
        while (in) {
            in.read(buf, sizeof buf);
            const std::streamsize got = in.gcount();
            if (got > 0) h = fnv1a(h, buf, static_cast<size_t>(got));
        }
    }
    return h;
}

std::string cache_file_path(const char* override_path) {
    if (override_path != nullptr) return override_path;   // empty string: caching disabled (tests)
    const char* env = std::getenv("NXRT_GAME_IDENTITY_CACHE");
    if (env && *env) return env;
    const std::string dir = mod_info::launcher_dir();
    if (dir.empty()) return {};
    return u8str(fs::u8path(dir) / "game-identity-cache.txt");
}

bool read_cache(const std::string& path, const std::string& dir_key, const std::vector<FileEntry>& files, std::string* build) {
    if (path.empty()) return false;
    std::ifstream in(fs::u8path(path), std::ios::binary);
    if (!in) return false;
    std::string magic, tag, cached_dir, cached_build;
    if (!std::getline(in, magic) || magic != "emblemweave-game-identity-cache-v1") return false;
    if (!(in >> tag >> std::quoted(cached_dir)) || tag != "dir") return false;
    if (!(in >> tag >> std::quoted(cached_build)) || tag != "build") return false;
    size_t count = 0;
    if (!(in >> tag >> count) || tag != "count") return false;
    if (cached_dir != dir_key || count != files.size()) return false;
    for (const FileEntry& f : files) {
        std::string name;
        uintmax_t size = 0;
        std::int64_t mtime = 0;
        if (!(in >> std::quoted(name) >> size >> mtime)) return false;
        if (name != f.name || size != f.size || mtime != f.mtime) return false;
    }
    const std::string prefix = "exefs-fnv1a64:";
    if (cached_build.size() != prefix.size() + 16 || cached_build.compare(0, prefix.size(), prefix) != 0) return false;
    for (size_t i = prefix.size(); i < cached_build.size(); ++i) {
        const char c = cached_build[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
    }
    *build = cached_build;
    return true;
}

void write_cache(const std::string& path, const std::string& dir_key, const std::vector<FileEntry>& files,
                 const std::string& build) {
    if (path.empty()) return;
    std::error_code ec;
    const fs::path p = fs::u8path(path);
    if (p.has_parent_path()) fs::create_directories(p.parent_path(), ec);
    std::ofstream out(p, std::ios::binary | std::ios::trunc);
    if (!out) return;
    out << "emblemweave-game-identity-cache-v1\n";
    out << "dir " << std::quoted(dir_key) << "\n";
    out << "build " << std::quoted(build) << "\n";
    out << "count " << files.size() << "\n";
    for (const FileEntry& f : files) out << std::quoted(f.name) << ' ' << f.size << ' ' << f.mtime << "\n";
}

std::string dir_key_of(const fs::path& dir) {
    std::error_code ec;
    const fs::path c = fs::weakly_canonical(dir, ec);
    return u8str(ec ? dir : c);
}

Identity nso_identity(const std::string& hex) {
    Identity out;
    out.known = true;
    out.authoritative = true;
    out.source = "nso-header";
    out.build = format_nso(hex);
    const std::string want = upper_ascii(hex);
    const game::Info& g = game::info();
    if (g.known_builds) {
        for (const game::KnownBuild* b = g.known_builds; b && b->build_id; ++b) {
            if (upper_ascii(b->build_id) == want) {
                out.supported = true;
                out.version = b->version ? b->version : "";
                break;
            }
        }
    }
    out.detail = out.supported ? "listed game build" : "build not listed by this game module";
    return out;
}

Identity detect_impl(const std::string& main_path, const std::string& exefs_dir, const char* cache_override) {
    Identity out;
    const fs::path main = fs::u8path(main_path);
    std::error_code ec;
    if (!fs::is_regular_file(main, ec)) {
        out.detail = "no exefs main found";
        return out;
    }
    // Authoritative: the NSO header's build ID at 0x40:0x54. No game file is written.
    {
        std::ifstream in(main, std::ios::binary);
        uint8_t header[0x54]{};
        if (in && in.read(reinterpret_cast<char*>(header), sizeof header)) {
            std::string hex;
            if (nso_build_id(header, sizeof header, &hex)) return nso_identity(hex);
        }
    }
    // Fallback: a deterministic fingerprint of the selected exefs files, clearly labeled and never presented as a build ID.
    const fs::path dir = exefs_dir.empty() ? main.parent_path() : fs::u8path(exefs_dir);
    const std::vector<FileEntry> files = list_files(dir);
    if (files.empty()) {
        out.detail = "exefs main is not an NSO binary and the exefs folder has no files to fingerprint";
        return out;
    }
    const std::string key = dir_key_of(dir);
    const std::string cache_path = cache_file_path(cache_override);
    std::string cached_build;
    std::string build;
    if (read_cache(cache_path, key, files, &cached_build)) {
        build = cached_build;
        out.detail = "exefs fingerprint (validated cache)";
    } else {
        build = format_fingerprint(exefs_fingerprint(dir, files));
        write_cache(cache_path, key, files, build);
        out.detail = "exefs fingerprint (main has no NSO build ID)";
    }
    out.known = true;
    out.authoritative = false;
    out.source = "exefs-fingerprint";
    out.build = build;
    return out;
}

std::string env_exefs_name() {
    std::string id = game::info().id ? game::info().id : "fortunesweave";
    std::string out;
    for (char c : id) {
        if (std::isalnum(static_cast<unsigned char>(c))) out += static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
        else out += '_';
    }
    return out + "_EXEFS";
}

Identity resolve_current() {
    const std::string fs_main = config_get_str("fs", "main", "");
    std::error_code ec;
    std::string missing_main;
    if (!fs_main.empty()) {
        const fs::path main = fs::u8path(fs_main);
        if (fs::is_regular_file(main, ec)) return detect_impl(fs_main, u8str(main.parent_path()), nullptr);
        // A configured [fs] main that no longer exists must not hide a valid [fs] exefs identity.
        missing_main = "[fs] main does not exist: " + fs_main;
    }
    std::string dir = config_get_str("fs", "exefs", "");
    if (dir.empty()) {
        const std::string env = env_exefs_name();
        const char* v = std::getenv(env.c_str());
        if (v && *v) dir = v;
    }
    if (dir.empty()) {
        const char* candidates[] = {"exefs", "game/exefs", "game/dump/exefs"};
        for (const char* c : candidates) {
            ec.clear();
            if (fs::is_regular_file(fs::u8path(c) / "main", ec)) {
                dir = c;
                break;
            }
        }
    }
    if (dir.empty()) {
        Identity out;
        out.detail = missing_main.empty() ? "no game exefs configured or found" : missing_main + "; no game exefs configured or found";
        return out;
    }
    Identity out = detect_impl(u8str(fs::u8path(dir) / "main"), dir, nullptr);
    if (!out.known && !missing_main.empty()) out.detail = missing_main + "; " + out.detail;
    return out;
}

void publish_to_cpu(const Identity& id) {
    if (id.known && !id.build.empty()) {
        g_cpu_keep.push_back(id.build);
        cpu::set_game_build(g_cpu_keep.back().c_str());
    } else {
        cpu::set_game_build(nullptr);
    }
}

}  // namespace

bool nso_build_id(const uint8_t* header, size_t size, std::string* build_hex) {
    if (!header || size < 0x54) return false;
    if (header[0] != 'N' || header[1] != 'S' || header[2] != 'O' || header[3] != '0') return false;
    bool any = false;
    std::string out;
    out.reserve(40);
    static const char kHex[] = "0123456789ABCDEF";
    for (size_t i = 0; i < 20; ++i) {
        const uint8_t b = header[0x40 + i];
        if (b != 0) any = true;
        out += kHex[b >> 4];
        out += kHex[b & 0x0f];
    }
    if (!any) return false;
    if (build_hex) *build_hex = out;
    return true;
}

std::string format_nso(const std::string& hex40) {
    return "nso:" + upper_ascii(hex40);
}

std::string format_fingerprint(uint64_t fnv) {
    char buf[40];
    std::snprintf(buf, sizeof buf, "exefs-fnv1a64:%016llx", static_cast<unsigned long long>(fnv));
    return buf;
}

std::string describe(const Identity& id) {
    if (!id.known || id.build.empty()) return "unknown" + (id.detail.empty() ? std::string() : " (" + id.detail + ")");
    std::string out = id.build;
    if (id.authoritative) {
        if (id.supported && !id.version.empty()) out += " (game version " + id.version + ")";
        else out += " (not a listed game build)";
    } else {
        out += " (deterministic exefs fingerprint; not an authoritative build ID)";
    }
    return out;
}

Identity detect_from_exefs(const std::string& exefs_dir, const char* cache_path_override) {
    if (exefs_dir.empty()) {
        Identity out;
        out.detail = "no exefs folder";
        return out;
    }
    return detect_impl(u8str(fs::u8path(exefs_dir) / "main"), exefs_dir, cache_path_override);
}

Identity detect_from_main(const std::string& main_path, const std::string& exefs_dir, const char* cache_path_override) {
    if (main_path.empty()) return detect_from_exefs(exefs_dir, cache_path_override);
    return detect_impl(main_path, exefs_dir, cache_path_override);
}

const Identity& current() {
    std::lock_guard<std::mutex> lk(g_mu);
    if (!g_cached) {
        g_cached = resolve_current();
        publish_to_cpu(*g_cached);
    }
    return *g_cached;
}

void reset_for_tests() {
    std::lock_guard<std::mutex> lk(g_mu);
    g_cached.reset();
    cpu::set_game_build(nullptr);
}

void set_current_for_tests(const Identity& id) {
    std::lock_guard<std::mutex> lk(g_mu);
    g_cached = id;
    publish_to_cpu(*g_cached);
}

}  // namespace nxrt::game_identity
