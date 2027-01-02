// SPDX-License-Identifier: GPL-3.0-or-later
// Engine-side cheats: the guarded memory access and the Atmosphere code runner behind the F1 Cheats tab, so a cheat code file works
// with the EmblemWeave launcher closed. The launcher does the same from outside with ReadProcessMemory; here the game's memory is this
// process's memory, so a code is a copy after a page check. The dmnt code types this build runs are 0 (write) and 1/2 (conditional and
// its end); the other types are named on the page instead of looking switched on and doing nothing.
#include "nxrt/cheats.h"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <mutex>
#include <sstream>
#include <string>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"
#include "nxrt/units.h"

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace nxrt::cheats {
namespace {

constexpr const char* kTag = "cheats";

/// Whether every page of [addr, addr + n) is committed and has the protection a read or a write needs. A guard page or an unmapped
/// range fails, so a code with a wrong address does nothing instead of ending the game with an access violation.
bool pages_ready(uint64_t addr, size_t n, bool write) {
    if (!addr || !n || addr + n < addr) return false;
#if defined(_WIN32)
    uint64_t at = addr;
    const uint64_t end = addr + n;
    while (at < end) {
        MEMORY_BASIC_INFORMATION m{};
        if (VirtualQuery(reinterpret_cast<LPCVOID>(at), &m, sizeof m) != sizeof m) return false;
        if (m.State != MEM_COMMIT) return false;
        const DWORD p = m.Protect;
        if ((p & PAGE_GUARD) || (p & PAGE_NOACCESS)) return false;
        const bool w = (p & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)) != 0;
        const bool r = w || (p & (PAGE_READONLY | PAGE_EXECUTE_READ | PAGE_EXECUTE)) != 0;
        if (write ? !w : !r) return false;
        at = reinterpret_cast<uint64_t>(m.BaseAddress) + m.RegionSize;
    }
    return true;
#else
    (void)write;
    return mem::is_mapped(addr, n);
#endif
}

uint32_t nib(uint32_t w, int i) { return (w >> (28 - 4 * i)) & 0xF; }

uint64_t region_base(uint32_t m) {
    if (m == 1) return mem::kHeapBase;
    if (m == 2) return mem::kAliasBase;
    return mem::kMainBase;
}

uint64_t value_of(const std::vector<uint32_t>& words, size_t at, uint32_t width) {
    uint64_t v = words[at];
    if (width > 4 && at + 1 < words.size()) v |= static_cast<uint64_t>(words[at + 1]) << 32;
    return width >= 8 ? v : v & ((uint64_t{1} << (width * 8)) - 1);
}

/// The first code type or field this build cannot run, as a reason for the page. Empty when the code runs.
std::string unsupported_reason(const std::vector<uint32_t>& words) {
    for (size_t i = 0; i < words.size();) {
        const uint32_t t = nib(words[i], 0);
        if (t == 0 || t == 1) {
            if (t == 0 && nib(words[i], 3) != 0) return "an offset register (nothing fills it yet)";
            if (i + 2 >= words.size()) return "a cut-off line";
            i += 3;
        } else if (t == 2) {
            ++i;
        } else {
            char buf[48];
            std::snprintf(buf, sizeof buf, "code type %X", static_cast<unsigned>(t));
            return buf;
        }
    }
    return {};
}

/// Skip from just after a false conditional to the instruction after its matching end; a nested conditional counts.
size_t skip_block(const std::vector<uint32_t>& words, size_t i) {
    int depth = 0;
    while (i < words.size()) {
        const uint32_t t = nib(words[i], 0);
        if (t == 1) {
            ++depth;
            i += 3;
        } else if (t == 2) {
            if (depth == 0) return i + 1;
            --depth;
            ++i;
        } else {
            i += 3;
        }
    }
    return i;
}

bool compare(uint32_t cond, uint64_t have, uint64_t want) {
    switch (cond) {
        case 1: return have > want;
        case 2: return have >= want;
        case 3: return have < want;
        case 4: return have <= want;
        case 5: return have == want;
        case 6: return have != want;
        default: return false;
    }
}

void run(const std::vector<uint32_t>& words) {
    for (size_t i = 0; i < words.size();) {
        const uint32_t w = words[i];
        const uint32_t t = nib(w, 0);
        if (t == 0 || t == 1) {
            const uint32_t width = std::clamp(nib(w, 1), 1u, 8u);
            const uint64_t addr = region_base(nib(w, 2)) + words[i + 1];
            if (t == 0) {
                const uint64_t v = value_of(words, i + 2, width);
                write_bytes(addr, &v, width);
            } else {
                uint64_t have = 0;
                if (!read_bytes(addr, &have, width)) return;
                if (!compare(nib(w, 3), have, value_of(words, i + 2, width))) {
                    i = skip_block(words, i + 3);
                    continue;
                }
            }
            i += 3;
        } else {
            ++i;
        }
    }
}

struct State {
    std::mutex mu;
    std::vector<Code> list;
    std::string err;
};

State& state() {
    static State s;
    return s;
}

std::string u8(const std::filesystem::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

std::string trimmed(const std::string& s) {
    const size_t a = s.find_first_not_of(" \t\r\n");
    if (a == std::string::npos) return {};
    const size_t b = s.find_last_not_of(" \t\r\n");
    return s.substr(a, b - a + 1);
}

std::string enabled_key(const Code& c) { return c.file + "::" + c.name; }

std::vector<std::string> split(const std::string& s, char sep) {
    std::vector<std::string> out;
    std::string cur;
    std::istringstream in(s);
    while (std::getline(in, cur, sep))
        if (!cur.empty()) out.push_back(cur);
    return out;
}

void parse_file(const std::string& name, const std::string& text, std::vector<Code>& out) {
    Code cur;
    cur.file = name;
    std::istringstream in(text);
    std::string raw;
    while (std::getline(in, raw)) {
        if (const size_t c = raw.find("//"); c != std::string::npos) raw.erase(c);
        if (const size_t c = raw.find(';'); c != std::string::npos) raw.erase(c);
        const std::string line = trimmed(raw);
        if (line.empty()) continue;
        if (line.front() == '[' && line.back() == ']') {
            if (!cur.words.empty()) {
                cur.unsupported = unsupported_reason(cur.words);
                out.push_back(cur);
            }
            cur = Code{};
            cur.file = name;
            cur.name = line.substr(1, line.size() - 2);
            continue;
        }
        if (line.front() == '{') continue;   // {master} and the format's other section markers
        std::istringstream words(line);
        std::string word;
        while (words >> word) {
            char* end = nullptr;
            const unsigned long v = std::strtoul(word.c_str(), &end, 16);
            if (end && *end == '\0') cur.words.push_back(static_cast<uint32_t>(v));
        }
    }
    if (!cur.words.empty()) {
        cur.unsupported = unsupported_reason(cur.words);
        out.push_back(cur);
    }
}

}  // namespace

bool read_bytes(uint64_t addr, void* out, size_t n) {
    if (!out || !pages_ready(addr, n, false)) return false;
    std::memcpy(out, reinterpret_cast<const void*>(addr), n);
    return true;
}

bool write_bytes(uint64_t addr, const void* data, size_t n) {
    if (!data || !pages_ready(addr, n, true)) return false;
    std::memcpy(reinterpret_cast<void*>(addr), data, n);
    return true;
}

/// The folder weavecore.exe sits in. The launcher calls that the run folder and keeps cheats/ there too, so a run that did not name an ini file
/// still finds the same codes (the ini path is empty until a file is loaded, and that must not send the game to a stray "cheats" folder
/// below its working directory).
std::filesystem::path exe_dir() {
#if defined(_WIN32)
    char buf[MAX_PATH];
    const DWORD n = GetModuleFileNameA(nullptr, buf, MAX_PATH);
    if (n && n < MAX_PATH) return std::filesystem::path(std::filesystem::u8path(std::string(buf, n))).parent_path();
#endif
    std::error_code ec;
    const std::filesystem::path p = std::filesystem::current_path(ec);
    return ec ? std::filesystem::path(".") : p;
}

std::string dir() {
    const std::string ini = config_file_path();
    const std::filesystem::path base =
        ini.empty() ? exe_dir() : std::filesystem::path(std::filesystem::u8path(ini)).parent_path();
    return u8(base / "cheats");
}

void reload() {
    std::vector<Code> list;
    std::string err;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::u8path(dir());
    if (std::filesystem::is_directory(root, ec)) {
        std::vector<std::filesystem::path> files;
        for (const std::filesystem::directory_entry& e : std::filesystem::directory_iterator(root, ec)) {
            if (!e.is_regular_file(ec)) continue;
            std::string ext = u8(e.path().extension());
            for (char& c : ext) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
            if (ext == ".txt") {
                // The unit tab keeps its shared state in this same folder; those files are not Atmosphere codes. Loading
                // units-meta.txt as a code made the F1 Cheats tab list it as an unsupported code type instead of the unit table it
                // belongs to, and unit-config.txt (the saved per-unit switches) did the same until it joined the skip list.
                std::string fname = u8(e.path().filename());
                for (char& c : fname) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
                if (fname == "units.txt" || fname == "units-meta.txt" || fname == "units-scan.txt" || fname == "unit-config.txt" ||
                    fname == "suspend.txt")
                    continue;
                files.push_back(e.path());
            }
        }
        std::sort(files.begin(), files.end());
        for (const std::filesystem::path& f : files) {
            std::ifstream in(f, std::ios::binary);
            if (!in) {
                err = "cannot read " + u8(f);
                continue;
            }
            const std::string text((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
            parse_file(u8(f.filename()), text, list);
        }
    } else {
        err = "no cheats folder at " + dir();
    }

    // The switches are kept by name in [cheats] on, so a renamed file starts switched off rather than on.
    const std::vector<std::string> on = split(config_get_str("cheats", "on", ""), '|');
    for (Code& c : list) c.on = std::find(on.begin(), on.end(), enabled_key(c)) != on.end();

    const size_t count = list.size();
    {
        std::lock_guard<std::mutex> lk(state().mu);
        state().list = std::move(list);
        state().err = err;
    }
    NXLOG_I(kTag, "%zu code(s) from %s", count, dir().c_str());
}

std::vector<Code> codes() {
    std::lock_guard<std::mutex> lk(state().mu);
    return state().list;
}

size_t code_count() {
    std::lock_guard<std::mutex> lk(state().mu);
    return state().list.size();
}

std::string last_error() {
    std::lock_guard<std::mutex> lk(state().mu);
    return state().err;
}

bool set_code_on(size_t index, bool on) {
    std::string value;
    {
        std::lock_guard<std::mutex> lk(state().mu);
        if (index >= state().list.size() || !state().list[index].unsupported.empty()) return false;
        state().list[index].on = on;
        for (const Code& c : state().list)
            if (c.on) value += (value.empty() ? "" : "|") + enabled_key(c);
    }
    std::string err;
    if (!config_write("cheats", "on", value, &err)) NXLOG_W(kTag, "could not save the switched-on codes: %s", err.c_str());
    return true;
}

void tick() {
    {
        std::lock_guard<std::mutex> lk(state().mu);
        for (const Code& c : state().list)
            if (c.on && c.unsupported.empty()) run(c.words);
    }
    // The unit cheats work on the records the game's own code offered (nxrt/units.h), so they need no scan and no launcher. The switch
    // is [cheats] infinite_hp; the writes are guarded like the code runner's. The per-unit switches come from the state file the
    // launcher's Cheats page shares (cheats\units.txt), so a switch set there runs here too.
    units::shared_pull();
    if (!units::suspended()) {
        if (units::infinite_hp()) units::fill_hp();
        units::tick_switches();
    }
    // Test aid ([test] units_scan = 1): keep a heap walk going even when the F1 page is closed, so a scripted run can check the
    // records. A normal run scans only from the F1 page, where a battle is on screen.
    if (config_get_bool("test", "units_scan", false)) units::tick();
}

}  // namespace nxrt::cheats
