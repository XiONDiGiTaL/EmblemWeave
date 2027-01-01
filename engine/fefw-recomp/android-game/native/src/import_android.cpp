// SPDX-License-Identifier: GPL-3.0-or-later
// JNI game-data import helpers for the game APK (com.emblemweave.game).
//
// EmblemWeaveImportActivity uses these to reuse the runtime's .nup reader (nxrt::nup)
// and the launcher's game-data rules: the .nup table of contents and folder tree are
// validated before its ExeFS is copied out, and the staged folder is checked for the
// six ExeFS modules the lifted runtime loads, their NSO headers, the supported build
// id, a non-ZBIC main and a readable RomFS (.nup package or extracted folder).
#include <jni.h>
#include <android/log.h>

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <system_error>
#include <unistd.h>
#include <vector>

#include "nxrt/nup.h"

namespace {

namespace fs = std::filesystem;

constexpr const char* kTag = "EmblemWeaveGame";
constexpr const char* kExpectedBuild = "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
constexpr const char* kExpectedVersion = "131072";

uint32_t le32(const uint8_t* p) {
    uint32_t v;
    std::memcpy(&v, p, 4);
    return v;
}

std::string json_escape(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
        }
    }
    return out;
}

std::string jstr(JNIEnv* env, jstring value) {
    if (!value) return {};
    const char* utf = env->GetStringUTFChars(value, nullptr);
    if (!utf) return {};
    std::string out(utf);
    env->ReleaseStringUTFChars(value, utf);
    return out;
}

std::string error_json(const std::string& message) {
    return "{\"ok\":false,\"error\":\"" + json_escape(message) + "\"}";
}

// A relative path below `root` is safe only when every component is a plain name.
// This is the same rule the launcher applies before copying ExeFS entries out of a .nup.
bool safe_join(const fs::path& root, const std::string& rel, fs::path& out) {
    if (rel.empty() || rel.front() == '/' || rel.find('\\') != std::string::npos ||
        rel.find(':') != std::string::npos || rel.find('\0') != std::string::npos) {
        return false;
    }
    fs::path cur = root;
    size_t start = 0;
    for (;;) {
        const size_t slash = rel.find('/', start);
        const std::string part = rel.substr(start, slash == std::string::npos ? std::string::npos : slash - start);
        if (part.empty() || part == "." || part == "..") return false;
        cur /= part;
        if (slash == std::string::npos) break;
        start = slash + 1;
    }
    out = cur;
    return true;
}

std::string inspect_nup(const std::string& path) {
    nxrt::nup::Content content;
    std::string err;
    if (!nxrt::nup::open(path, content, &err)) {
        return error_json(err.empty() ? "the .nup package could not be opened" : err);
    }
    uint64_t exefs_bytes = 0;
    bool has_main = false;
    bool unsafe = false;
    for (const nxrt::nup::File& f : content.exefs) {
        exefs_bytes += f.size;
        if (f.path == "main") has_main = true;
        fs::path ignored;
        if (!safe_join("/", f.path, ignored)) unsafe = true;
    }
    std::string o = "{";
    o += "\"ok\":true";
    o += ",\"version\":" + std::to_string(content.version);
    o += ",\"exefsFiles\":" + std::to_string(content.exefs.size());
    o += ",\"exefsBytes\":" + std::to_string(exefs_bytes);
    o += ",\"romfsFiles\":" + std::to_string(content.romfs.size());
    o += ",\"hasExefs\":" + std::string(content.exefs.empty() ? "false" : "true");
    o += ",\"hasRomfs\":" + std::string(content.romfs.empty() ? "false" : "true");
    o += ",\"hasMain\":" + std::string(has_main ? "true" : "false");
    o += ",\"unsafeExefsPath\":" + std::string(unsafe ? "true" : "false");
    o += "}";
    return o;
}

// Copies the ExeFS of a .nup package into destDir. The caller stages into a
// partial folder and swaps it into place only when this succeeds.
std::string extract_exefs(const std::string& path, const std::string& dest_dir) {
    nxrt::nup::Content content;
    std::string err;
    if (!nxrt::nup::open(path, content, &err)) {
        return error_json(err.empty() ? "the .nup package could not be opened" : err);
    }
    if (content.exefs.empty()) return error_json("the .nup package has no ExeFS files");
    const fs::path dest = fs::path(dest_dir);
    std::error_code ec;
    fs::create_directories(dest, ec);
    if (ec) return error_json("could not create " + dest_dir + ": " + ec.message());

    uint64_t files = 0;
    uint64_t bytes = 0;
    for (const nxrt::nup::File& f : content.exefs) {
        fs::path out;
        if (!safe_join(dest, f.path, out)) return error_json("the .nup has an unsafe ExeFS path " + f.path);
        if (out.has_parent_path()) {
            fs::create_directories(out.parent_path(), ec);
            if (ec) return error_json("could not create a folder for exefs/" + f.path + ": " + ec.message());
        }
        std::vector<uint8_t> data;
        std::string read_err;
        if (!nxrt::nup::read_file(path, f, data, &read_err)) {
            return error_json("copying exefs/" + f.path + ": " + (read_err.empty() ? "read failed" : read_err));
        }
        if (data.size() != f.size) {
            return error_json("copying exefs/" + f.path + ": decoded size does not match the package table");
        }
        std::ofstream os(out, std::ios::binary | std::ios::trunc);
        if (!os) return error_json("could not write exefs/" + f.path + " in app storage");
        if (!data.empty()) os.write(reinterpret_cast<const char*>(data.data()), static_cast<std::streamsize>(data.size()));
        os.flush();
        if (!os) return error_json("writing exefs/" + f.path + " failed");
        files++;
        bytes += data.size();
    }
    std::string o = "{";
    o += "\"ok\":true";
    o += ",\"files\":" + std::to_string(files);
    o += ",\"bytes\":" + std::to_string(bytes);
    o += "}";
    return o;
}

struct Check {
    std::string severity;
    std::string label;
    std::string detail;
};

struct Validation {
    std::vector<Check> checks;
    bool files_readable = false;
    bool romfs_ok = false;

    void add(const char* severity, const char* label, const std::string& detail) {
        checks.push_back(Check{severity, label, detail});
    }

    std::string worst() const {
        bool warn = false;
        for (const Check& c : checks) {
            if (c.severity == "error") return "error";
            if (c.severity == "warn") warn = true;
        }
        return warn ? "warn" : "ok";
    }

    bool bootable() const {
        return worst() != "error" && romfs_ok;
    }
};

std::string validation_json(const Validation& v) {
    const std::string worst = v.worst();
    const char* headline = worst == "error" ? "Game data has errors"
                          : worst == "warn" ? "Game data needs attention"
                                             : "Game data is ready to start";
    std::string o = "{";
    o += "\"worst\":\"" + worst + "\"";
    o += ",\"headline\":\"" + json_escape(headline) + "\"";
    o += ",\"filesReadable\":" + std::string(v.files_readable ? "true" : "false");
    o += ",\"bootable\":" + std::string(v.bootable() ? "true" : "false");
    o += ",\"checks\":[";
    for (size_t i = 0; i < v.checks.size(); ++i) {
        if (i) o += ",";
        const Check& c = v.checks[i];
        o += "{\"severity\":\"" + c.severity + "\",\"label\":\"" + json_escape(c.label) +
             "\",\"detail\":\"" + json_escape(c.detail) + "\"}";
    }
    o += "]}";
    return o;
}

std::string hex_bytes(const uint8_t* data, size_t len) {
    static const char* digits = "0123456789ABCDEF";
    std::string out;
    out.reserve(len * 2);
    for (size_t i = 0; i < len; ++i) {
        out.push_back(digits[data[i] >> 4]);
        out.push_back(digits[data[i] & 0x0F]);
    }
    return out;
}

bool read_prefix(const fs::path& path, std::vector<uint8_t>& head) {
    head.assign(0x100, 0);
    std::ifstream f(path, std::ios::binary);
    if (!f) return false;
    f.read(reinterpret_cast<char*>(head.data()), static_cast<std::streamsize>(head.size()));
    return static_cast<size_t>(f.gcount()) >= head.size();
}

// The module name lives between the end of the NSO header padding and the text segment.
std::string nso_module_name(const fs::path& path, const std::vector<uint8_t>& head, const std::string& fallback) {
    const uint32_t text_off = le32(head.data() + 0x10);
    const uint32_t name_len = le32(head.data() + 0x2C);
    if (name_len == 0 || name_len > 256 || text_off < name_len) return fallback;
    const size_t start = static_cast<size_t>(text_off - name_len);
    if (start + name_len > 1024 * 1024) return fallback;
    std::ifstream f(path, std::ios::binary);
    if (!f) return fallback;
    std::string name(name_len, '\0');
    f.seekg(static_cast<std::streamoff>(start));
    if (!f.read(name.data(), static_cast<std::streamsize>(name_len))) return fallback;
    const size_t nul = name.find('\0');
    if (nul != std::string::npos) name.resize(nul);
    bool printable = !name.empty();
    for (unsigned char c : name) {
        if (c < 0x20 || c > 0x7E) {
            printable = false;
            break;
        }
    }
    return printable ? name : fallback;
}

struct Module {
    std::string file;
    std::string name;
    uint32_t flags = 0;
    bool nso = false;
};

std::string validate_game_data(const std::string& game_dir) {
    Validation v;
    const fs::path root(game_dir);
    const fs::path exefs_dir = root / "exefs";

    // ---- ExeFS ---------------------------------------------------------------------------------
    std::error_code ec;
    bool exefs_readable = false;
    bool romfs_ok = false;

    if (!fs::is_directory(exefs_dir, ec)) {
        v.add("error", "ExeFS", "not found; import a .nup package or a dump folder that holds exefs/main and a RomFS");
    } else {
        std::vector<Module> modules;
        for (fs::directory_iterator it(exefs_dir, ec), end; !ec && it != end; it.increment(ec)) {
            std::error_code fec;
            if (!it->is_regular_file(fec)) continue;
            Module m;
            m.file = it->path().filename().string();
            std::vector<uint8_t> head;
            if (read_prefix(it->path(), head) && head.size() >= 0x100 && std::memcmp(head.data(), "NSO0", 4) == 0) {
                m.nso = true;
                m.flags = le32(head.data() + 0x0C);
                m.name = nso_module_name(it->path(), head, m.file);
            }
            modules.push_back(std::move(m));
        }
        if (ec) {
            v.add("error", "ExeFS", "could not read " + exefs_dir.string() + ": " + ec.message());
        }
        std::sort(modules.begin(), modules.end(), [](const Module& a, const Module& b) { return a.file < b.file; });

        auto find = [&](const std::string& file) -> const Module* {
            for (const Module& m : modules) {
                if (m.file == file) return &m;
            }
            return nullptr;
        };
        const Module* main_mod = find("main");
        int nso_count = 0;
        for (const Module& m : modules) {
            if (m.nso) nso_count++;
        }
        if (!main_mod) {
            v.add("error", "ExeFS", "no `main` module in this ExeFS");
        } else if (!main_mod->nso) {
            v.add("error", "ExeFS", "`exefs/main` is not an NSO0 module; the dump must be decrypted");
        } else {
            const char* comp = (main_mod->flags & 0x80u) ? "ZBIC" : ((main_mod->flags & 0x7u) ? "LZ4" : "none");
            v.add("ok", "ExeFS", std::to_string(nso_count) + " NSO modules; `main` is `" + main_mod->name + "` (" + comp + ")");
            exefs_readable = true;
        }

        const char* required[] = {"main", "rtld", "sdk", "subsdk0", "subsdk1", "subsdk2"};
        std::vector<std::string> missing;
        for (const char* name : required) {
            const Module* m = find(name);
            if (!m) {
                missing.push_back(name);
            } else if (!m->nso) {
                v.add("error", "ExeFS", "`exefs/" + std::string(name) + "` is not an NSO0 module");
            }
        }
        if (!missing.empty()) {
            std::string list;
            for (size_t i = 0; i < missing.size(); ++i) {
                if (i) list += ", ";
                list += "exefs/" + missing[i];
            }
            v.add("error", "ExeFS", "missing required module(s): " + list +
                                        ". The runtime loads main, rtld, sdk, subsdk0, subsdk1 and subsdk2");
        }

        for (const Module& m : modules) {
            if (!m.nso || !(m.flags & 0x80u)) continue;
            if (m.file == "main") {
                v.add("error", "ExeFS",
                      "`exefs/main` is ZBIC-compressed; the game host cannot decode ZBIC on the device. Prepare the dump on a PC "
                      "with tools/nso/prepare_exefs.py so exefs/main is the uncompressed NSO, then pair that prepared ExeFS "
                      "folder with this data using Choose prepared ExeFS folder (or import a prepared dump folder).");
            } else {
                v.add("error", "ExeFS", "`exefs/" + m.file + "` is ZBIC-compressed, which the NSO loader cannot read");
            }
        }

        if (main_mod && main_mod->nso) {
            const fs::path main_path = exefs_dir / "main";
            std::ifstream mf(main_path, std::ios::binary);
            std::vector<uint8_t> head(0x54, 0);
            if (!mf || !mf.read(reinterpret_cast<char*>(head.data()), static_cast<std::streamsize>(head.size()))) {
                v.add("error", "Game build", "could not read the build id from exefs/main");
            } else {
                const std::string build_id = hex_bytes(head.data() + 0x40, 20);
                if (build_id == kExpectedBuild) {
                    v.add("ok", "Game build", std::string("matches the lifted engine build (version ") + kExpectedVersion +
                                                    ", main " + kExpectedBuild + ")");
                } else {
                    v.add("error", "Game build", "main has build id " + build_id + "; this engine is lifted for version " +
                                                     kExpectedVersion + " (build " + kExpectedBuild + "). Import that version.");
                }
            }
        }
    }

    // ---- RomFS ---------------------------------------------------------------------------------
    bool romfs_readable = false;
    const fs::path romfs_dir = root / "romfs";
    const fs::path romfs_file = root / "romfs";
    const fs::path romfs_nup = root / "romfs.nup";
    if (fs::is_directory(romfs_dir, ec)) {
        size_t entries = 0;
        for (fs::directory_iterator it(romfs_dir, ec), end; !ec && it != end; it.increment(ec)) entries++;
        if (ec) {
            v.add("error", "RomFS", "could not read " + romfs_dir.string() + ": " + ec.message());
        } else if (entries == 0) {
            v.add("error", "RomFS", "the staged romfs folder is empty");
        } else {
            romfs_ok = true;
            romfs_readable = true;
            if (fs::is_regular_file(romfs_dir / "Fs.bin.zst", ec)) {
                v.add("ok", "RomFS", std::to_string(entries) + " top-level entries, content index present");
            } else {
                v.add("warn", "RomFS", std::to_string(entries) +
                                            " top-level entries; Fs.bin.zst (the content index) is missing");
            }
        }
    } else {
        fs::path package;
        if (fs::is_regular_file(romfs_nup, ec)) {
            package = romfs_nup;
        } else if (fs::is_regular_file(romfs_file, ec)) {
            package = romfs_file;
        }
        if (package.empty()) {
            v.add("error", "RomFS", "not found; import a .nup package or a dump folder that holds romfs or romfs.nup");
        } else if (!nxrt::nup::is_nup(package.string())) {
            v.add("error", "RomFS", package.filename().string() + " is not a readable .nup package");
        } else {
            nxrt::nup::Content content;
            std::string nup_err;
            if (!nxrt::nup::open(package.string(), content, &nup_err)) {
                v.add("error", "RomFS", ".nup package could not be opened: " + nup_err);
            } else if (content.romfs.empty()) {
                v.add("error", "RomFS", "the .nup package holds no RomFS files");
            } else {
                romfs_ok = true;
                romfs_readable = true;
                v.add("ok", "RomFS", std::to_string(content.romfs.size()) + " files in the .nup package (version " +
                                            std::to_string(content.version) +
                                            "), read in place; table of contents and folder tree checked");
            }
        }
    }

    v.romfs_ok = romfs_ok;
    v.files_readable = exefs_readable && romfs_readable;
    return validation_json(v);
}

}  // namespace

extern "C" JNIEXPORT jstring JNICALL Java_com_emblemweave_game_GameDataNative_inspectNup(JNIEnv* env, jclass, jstring jpath) {
    const std::string path = jstr(env, jpath);
    try {
        return env->NewStringUTF(inspect_nup(path).c_str());
    } catch (const std::exception& e) {
        return env->NewStringUTF(error_json(std::string("inspecting the package failed: ") + e.what()).c_str());
    } catch (...) {
        return env->NewStringUTF(error_json("inspecting the package failed").c_str());
    }
}

extern "C" JNIEXPORT jstring JNICALL Java_com_emblemweave_game_GameDataNative_extractNupExefs(
        JNIEnv* env, jclass, jstring jpath, jstring jdest) {
    const std::string path = jstr(env, jpath);
    const std::string dest = jstr(env, jdest);
    try {
        return env->NewStringUTF(extract_exefs(path, dest).c_str());
    } catch (const std::exception& e) {
        return env->NewStringUTF(error_json(std::string("copying the ExeFS failed: ") + e.what()).c_str());
    } catch (...) {
        return env->NewStringUTF(error_json("copying the ExeFS failed").c_str());
    }
}

extern "C" JNIEXPORT jstring JNICALL Java_com_emblemweave_game_GameDataNative_validateGameData(
        JNIEnv* env, jclass, jstring jdir) {
    const std::string dir = jstr(env, jdir);
    try {
        return env->NewStringUTF(validate_game_data(dir).c_str());
    } catch (const std::exception& e) {
        Validation v;
        v.add("error", "Game file", std::string("validation failed: ") + e.what());
        return env->NewStringUTF(validation_json(v).c_str());
    } catch (...) {
        Validation v;
        v.add("error", "Game file", "validation failed");
        return env->NewStringUTF(validation_json(v).c_str());
    }
}

extern "C" JNIEXPORT void JNICALL Java_com_emblemweave_game_GameDataNative_closeFd(JNIEnv*, jclass, jint fd) {
    if (fd >= 0) {
        ::close(fd);
    }
}
