// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state groundwork (nxrt/save_state.h): settings/hotkeys, slot storage and the versioned checksummed container.
#include "nxrt/save_state.h"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <filesystem>
#include <fstream>
#include <map>
#include <mutex>
#include <string>
#include <system_error>
#include <utility>
#include <vector>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <fcntl.h>
#include <signal.h>
#include <unistd.h>
#endif

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/mod_info.h"
#include "nxrt/mod_notice.h"

namespace nxrt::save_state {
namespace {

constexpr const char* kTag = "save_state";
namespace fs = std::filesystem;
constexpr char kMagic[8] = {'E', 'W', 'S', 'T', 'A', 'T', 'E', '1'};
constexpr uint32_t kMaxSections = 64;
constexpr size_t kMaxTagLen = 32;

std::string trim(const std::string& s) {
    size_t b = 0, e = s.size();
    while (b < e && std::isspace(static_cast<unsigned char>(s[b]))) ++b;
    while (e > b && std::isspace(static_cast<unsigned char>(s[e - 1]))) --e;
    return s.substr(b, e - b);
}

std::string lower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

void put_u32(std::vector<uint8_t>& out, uint32_t v) {
    for (int i = 0; i < 4; ++i) out.push_back(static_cast<uint8_t>((v >> (8 * i)) & 0xFF));
}
void put_u64(std::vector<uint8_t>& out, uint64_t v) {
    for (int i = 0; i < 8; ++i) out.push_back(static_cast<uint8_t>((v >> (8 * i)) & 0xFF));
}
uint32_t get_u32(const uint8_t* p) {
    uint32_t v = 0;
    for (int i = 0; i < 4; ++i) v |= static_cast<uint32_t>(p[i]) << (8 * i);
    return v;
}
uint64_t get_u64(const uint8_t* p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) v |= static_cast<uint64_t>(p[i]) << (8 * i);
    return v;
}

fs::path u8path(const std::string& s) { return fs::u8path(s); }

std::string path_u8(const fs::path& p) {
    const std::u8string u = p.u8string();
    return std::string(u.begin(), u.end());
}

std::string json_escape(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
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

std::string sanitize_name(const std::string& raw, int slot) {
    std::string s;
    for (unsigned char c : raw) {
        if (c < 0x20 || c == 0x7F) continue;
        s.push_back(static_cast<char>(c));
    }
    s = trim(s);
    if (s.size() > 64) {
        // Truncate on a UTF-8 boundary.
        size_t n = 64;
        while (n > 0 && (static_cast<unsigned char>(s[n]) & 0xC0) == 0x80) --n;
        s.resize(n);
    }
    if (s.empty()) s = "Slot " + std::to_string(slot);
    return s;
}

// ---- scancode names ----
struct ScName {
    int code;
    const char* name;
};
// SDL3 scancode values (SDL_scancode.h). Kept in a small table so the core does not depend on SDL and native Linux builds match Windows.
const ScName kNames[] = {
    {4, "A"}, {5, "B"}, {6, "C"}, {7, "D"}, {8, "E"}, {9, "F"}, {10, "G"}, {11, "H"}, {12, "I"}, {13, "J"}, {14, "K"},
    {15, "L"}, {16, "M"}, {17, "N"}, {18, "O"}, {19, "P"}, {20, "Q"}, {21, "R"}, {22, "S"}, {23, "T"}, {24, "U"}, {25, "V"},
    {26, "W"}, {27, "X"}, {28, "Y"}, {29, "Z"},
    {30, "1"}, {31, "2"}, {32, "3"}, {33, "4"}, {34, "5"}, {35, "6"}, {36, "7"}, {37, "8"}, {38, "9"}, {39, "0"},
    {40, "Return"}, {41, "Escape"}, {42, "Backspace"}, {43, "Tab"}, {44, "Space"}, {45, "Minus"}, {46, "Equals"},
    {47, "Left Bracket"}, {48, "Right Bracket"}, {49, "Backslash"}, {51, "Semicolon"}, {52, "Apostrophe"}, {53, "Grave"},
    {54, "Comma"}, {55, "Period"}, {56, "Slash"}, {57, "CapsLock"},
    {58, "F1"}, {59, "F2"}, {60, "F3"}, {61, "F4"}, {62, "F5"}, {63, "F6"}, {64, "F7"}, {65, "F8"}, {66, "F9"}, {67, "F10"},
    {68, "F11"}, {69, "F12"}, {70, "PrintScreen"}, {71, "ScrollLock"}, {72, "Pause"},
    {73, "Insert"}, {74, "Home"}, {75, "PageUp"}, {76, "Delete"}, {77, "End"}, {78, "PageDown"},
    {79, "Right"}, {80, "Left"}, {81, "Down"}, {82, "Up"},
    {83, "NumLockClear"}, {84, "Keypad /"}, {85, "Keypad *"}, {86, "Keypad -"}, {87, "Keypad +"}, {88, "Keypad Enter"},
    {89, "Keypad 1"}, {90, "Keypad 2"}, {91, "Keypad 3"}, {92, "Keypad 4"}, {93, "Keypad 5"}, {94, "Keypad 6"},
    {95, "Keypad 7"}, {96, "Keypad 8"}, {97, "Keypad 9"}, {98, "Keypad 0"}, {99, "Keypad ."},
};

}  // namespace

Capabilities capabilities() {
    Capabilities c;
    c.capture = false;
    c.restore = false;
    c.capture_blocker =
        "Capture is not implemented in this build. The recompiled game runs on native host threads, and its continuation state "
        "(return addresses, local values and native stack frames) lives on host call stacks that the runtime cannot freeze at a "
        "consistent frame boundary. Guest memory alone is not a save state, so the runtime refuses to write one.";
    c.restore_blocker =
        "Restore is not implemented in this build: host call-stack continuations, lifted-code entry context, thread scheduling and "
        "wait state, NVN/Vulkan GPU resources and swapchain state, audio playback state and open file handles cannot be reconstructed "
        "yet. Loading is refused so the game is never left partially restored.";
    return c;
}

// ---- scancodes and hotkey text ----
int scancode_from_name(const std::string& raw) {
    const std::string n = lower(trim(raw));
    if (n.empty()) return 0;
    if (n.rfind("scan", 0) == 0) {           // Scan<code> fallback for keys without a friendly name
        char* end = nullptr;
        const long v = std::strtol(n.c_str() + 4, &end, 10);
        if (end && *end == 0 && v > 0 && v < 512) return static_cast<int>(v);
    }
    for (const ScName& e : kNames)
        if (n == lower(e.name)) return e.code;
    return 0;
}

const char* name_from_scancode(int scancode) {
    for (const ScName& e : kNames)
        if (e.code == scancode) return e.name;
    return nullptr;
}

std::string hotkey_text(const Hotkey& k) {
    if (!k.scancode) return "Unbound";
    std::string out;
    if (k.mods & kModShift) out += "Shift+";
    if (k.mods & kModCtrl) out += "Ctrl+";
    if (k.mods & kModAlt) out += "Alt+";
    const char* n = name_from_scancode(k.scancode);
    if (n) out += n;
    else out += "Scan" + std::to_string(k.scancode);
    return out;
}

bool parse_hotkey(const std::string& raw, Hotkey* out) {
    if (!out) return false;
    Hotkey k;
    std::string s = trim(raw);
    if (s.empty() || lower(s) == "unbound" || lower(s) == "none") {
        *out = k;
        return true;
    }
    // Split on '+' but allow "Keypad +" as the key name.
    for (;;) {
        const std::string l = lower(s);
        if (l.rfind("shift+", 0) == 0) { k.mods |= kModShift; s = s.substr(6); }
        else if (l.rfind("ctrl+", 0) == 0 || l.rfind("control+", 0) == 0) { k.mods |= kModCtrl; s = s.substr(l.rfind("control+", 0) == 0 ? 8 : 5); }
        else if (l.rfind("alt+", 0) == 0) { k.mods |= kModAlt; s = s.substr(4); }
        else break;
        s = trim(s);
    }
    // A key named "Keypad +" keeps its trailing plus; the parser above only strips modifier prefixes.
    const int sc = scancode_from_name(s);
    if (!sc) return false;
    k.scancode = sc;
    *out = k;
    return true;
}

// ---- settings ----
Settings default_settings() {
    Settings s;
    s.menu_key = {63, 0};   // F6: not bound by the game, F1, F2, F3/F4 (ReShade), F9 trace, or F10 launcher menu
    const int digits[kSlotCount] = {30, 31, 32, 33, 34};   // SDL_SCANCODE_1..5
    for (int i = 0; i < kSlotCount; ++i) {
        s.save[i] = {digits[i], kModShift};
        s.load[i] = {digits[i], kModCtrl};
    }
    return s;
}

std::string action_label(const std::string& action) {
    if (action == "manager") return "Save State Manager";
    if (action.rfind("save_", 0) == 0) return "Save Slot " + action.substr(5);
    if (action.rfind("load_", 0) == 0) return "Load Slot " + action.substr(5);
    return action;
}

bool action_from_label(const std::string& raw, std::string* normalized) {
    const std::string a = lower(trim(raw));
    if (a == "manager" || a == "menu_key" || a == "menu") {
        if (normalized) *normalized = "manager";
        return true;
    }
    for (int i = 1; i <= kSlotCount; ++i) {
        if (a == "save_" + std::to_string(i) || a == "load_" + std::to_string(i)) {
            if (normalized) *normalized = a;
            return true;
        }
    }
    return false;
}

Hotkey get_hotkey(const Settings& s, const std::string& raw) {
    std::string a;
    if (!action_from_label(raw, &a)) return {};
    if (a == "manager") return s.menu_key;
    const int idx = a.back() - '1';
    if (idx < 0 || idx >= kSlotCount) return {};
    return a.rfind("save_", 0) == 0 ? s.save[idx] : s.load[idx];
}

bool set_hotkey(Settings* s, const std::string& raw, const Hotkey& k, std::string* err) {
    std::string a;
    if (!s || !action_from_label(raw, &a)) {
        if (err) *err = "Unknown save-state action";
        return false;
    }
    if (!k.scancode) {
        if (err) *err = "A hotkey needs a key";
        return false;
    }
    const Conflict c = find_conflict(*s, k, a);
    if (c.conflict) {
        if (err) *err = hotkey_text(k) + " is already used by " + c.with;
        return false;
    }
    if (a == "manager") s->menu_key = k;
    else {
        const int idx = a.back() - '1';
        if (a.rfind("save_", 0) == 0) s->save[idx] = k;
        else s->load[idx] = k;
    }
    return true;
}

Conflict find_conflict(const Settings& s, const Hotkey& k, const std::string& own_raw) {
    Conflict c;
    std::string own;
    action_from_label(own_raw, &own);
    {
        const char* reserved = nullptr;
        // F3/F4 (ReShade), F10 (launcher menu, raw OS key check), F11 and F12 are reserved with or without modifiers. The runtime's
        // F1/F2/F9 handlers are modifier-aware, so modified combinations of those three are usable save-state hotkeys.
        switch (k.scancode) {
            case 60: reserved = "ReShade's next preset (F3), when ReShade is installed"; break;
            case 61: reserved = "ReShade's previous preset (F4), when ReShade is installed"; break;
            case 67: reserved = "EmblemWeave's in-game menu (F10)"; break;
            case 68: reserved = "the common full-screen convention (F11)"; break;
            case 69: reserved = "the Windows debugger key (F12)"; break;
            default: break;
        }
        if (!reserved && k.mods == 0) {
            switch (k.scancode) {
                case 58: reserved = "the F1 settings overlay"; break;
                case 59: reserved = "the F2 frame-rate counter"; break;
                case 66: reserved = "the optional frame trace key (F9)"; break;
                default: break;
            }
        }
        if (reserved) {
            c.conflict = true;
            c.with = reserved;
            return c;
        }
    }
    auto check = [&](const std::string& action, const Hotkey& other) {
        if (c.conflict || action == own) return;
        if (other.bound() && other == k) {
            c.conflict = true;
            c.with = action_label(action);
        }
    };
    check("manager", s.menu_key);
    for (int i = 0; i < kSlotCount; ++i) {
        check("save_" + std::to_string(i + 1), s.save[i]);
        check("load_" + std::to_string(i + 1), s.load[i]);
    }
    return c;
}

std::string settings_text(const Settings& s) {
    std::string out = "[save_state]\n";
    out += "menu_key = " + hotkey_text(s.menu_key) + "\n";
    out += std::string("confirm_load = ") + (s.confirm_load ? "1\n" : "0\n");
    out += "storage_dir = " + s.storage_dir + "\n";
    for (int i = 0; i < kSlotCount; ++i) out += "save_" + std::to_string(i + 1) + " = " + hotkey_text(s.save[i]) + "\n";
    for (int i = 0; i < kSlotCount; ++i) out += "load_" + std::to_string(i + 1) + " = " + hotkey_text(s.load[i]) + "\n";
    return out;
}

bool parse_settings_text(const std::string& text, Settings* out) {
    if (!out) return false;
    Settings s = default_settings();
    bool in_section = false;
    for (const std::string& raw : [&] {
             std::vector<std::string> lines;
             size_t b = 0;
             while (b <= text.size()) {
                 size_t e = text.find('\n', b);
                 if (e == std::string::npos) e = text.size();
                 lines.push_back(text.substr(b, e - b));
                 b = e + 1;
             }
             return lines;
         }()) {
        const std::string l = trim(raw);
        if (l.empty() || l[0] == ';' || l[0] == '#') continue;
        if (l.front() == '[' && l.back() == ']') {
            in_section = lower(trim(l.substr(1, l.size() - 2))) == "save_state";
            continue;
        }
        if (!in_section) continue;
        const size_t eq = l.find('=');
        if (eq == std::string::npos) continue;
        const std::string k = lower(trim(l.substr(0, eq)));
        std::string v = trim(l.substr(eq + 1));
        const size_t semi = v.find(';');
        if (semi != std::string::npos) v = trim(v.substr(0, semi));
        if (k == "confirm_load") {
            const std::string lv = lower(v);
            s.confirm_load = !(lv == "0" || lv == "false" || lv == "no" || lv == "off");
        } else if (k == "storage_dir") {
            s.storage_dir = v;
        } else if (k == "menu_key" || k == "menu") {
            Hotkey h;
            if (parse_hotkey(v, &h) && h.bound()) set_hotkey(&s, "manager", h, nullptr);   // ignores reserved/duplicate bindings
        } else if (k.rfind("save_", 0) == 0 || k.rfind("load_", 0) == 0) {
            Hotkey h;
            std::string a;
            if (action_from_label(k, &a) && parse_hotkey(v, &h) && h.bound()) set_hotkey(&s, a, h, nullptr);
        }
    }
    *out = s;
    return true;
}

bool read_settings_file(const std::string& path, Settings* out) {
    std::ifstream f(u8path(path), std::ios::binary);
    if (!f) return false;
    std::string text((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    return parse_settings_text(text, out);
}

bool write_settings_file(const std::string& path, const Settings& s, std::string* err) {
    const std::string text = settings_text(s);
    return write_atomic(path, text.data(), text.size(), err);
}

std::string settings_path() {
    // Explicit override for portable setups and tests; otherwise the launcher data folder.
    const char* env = std::getenv("NXRT_SAVE_STATE_SETTINGS");
    if (env && *env) return env;
    const std::string dir = mod_info::launcher_dir();
    if (dir.empty()) return "save_states.ini";
    return path_u8(u8path(dir) / "save_states.ini");
}

std::string default_storage_dir() {
    const std::string dir = mod_info::launcher_dir();
    if (dir.empty()) return "SaveStates";
    return path_u8(u8path(dir) / "SaveStates");
}

std::string resolve_storage_dir(const Settings& s) {
    const char* env = std::getenv("NXRT_SAVE_STATE_DIR");
    if (env && *env) return env;
    if (!trim(s.storage_dir).empty()) return trim(s.storage_dir);
    std::string cfg = trim(config_get_str("save_state", "storage_dir", ""));
    if (!cfg.empty()) return cfg;
    return default_storage_dir();
}

std::string resolve_storage_dir() { return resolve_storage_dir(active_settings()); }

namespace {
struct Active {
    std::mutex mu;
    Settings settings = default_settings();
    uint64_t generation = 1;
    bool loaded = false;
    std::string rebind_action;
    bool rebind_on = false;
    bool last_ok = false;
    std::string last_msg;
};

Active& act() {
    static Active a;
    return a;
}

void ensure_loaded_locked(Active& a) {
    if (a.loaded) return;
    a.loaded = true;
    Settings s;
    if (read_settings_file(settings_path(), &s)) a.settings = s;
}

}  // namespace

Settings load_settings() {
    Settings s;
    if (!read_settings_file(settings_path(), &s)) s = default_settings();
    return s;
}

bool save_settings(const Settings& s, std::string* err) {
    const std::string path = settings_path();
    std::error_code ec;
    fs::create_directories(u8path(path).parent_path(), ec);
    const bool ok = write_settings_file(path, s, err);
    if (ok) {
        Active& a = act();
        std::lock_guard<std::mutex> lk(a.mu);
        a.settings = s;
        a.loaded = true;
        ++a.generation;
    }
    return ok;
}

Settings active_settings() {
    Active& a = act();
    std::lock_guard<std::mutex> lk(a.mu);
    ensure_loaded_locked(a);
    return a.settings;
}

void set_active_settings(const Settings& s) {
    Active& a = act();
    std::lock_guard<std::mutex> lk(a.mu);
    a.settings = s;
    a.loaded = true;
    ++a.generation;
}

uint64_t settings_generation() {
    Active& a = act();
    std::lock_guard<std::mutex> lk(a.mu);
    return a.generation;
}

void reset_hotkeys(Settings* s) {
    if (!s) return;
    const Settings d = default_settings();
    s->menu_key = d.menu_key;
    s->confirm_load = d.confirm_load;
    for (int i = 0; i < kSlotCount; ++i) {
        s->save[i] = d.save[i];
        s->load[i] = d.load[i];
    }
}

namespace {
bool modifier_scancode(int sc) { return sc >= 224 && sc <= 231; }   // SDL LCTRL .. RGUI
}  // namespace

void begin_rebind(const std::string& raw) {
    std::string a;
    if (!action_from_label(raw, &a)) return;
    Active& st = act();
    std::lock_guard<std::mutex> lk(st.mu);
    st.rebind_action = a;
    st.rebind_on = true;
    st.last_msg.clear();
    st.last_ok = false;
}

bool rebind_active() {
    Active& st = act();
    std::lock_guard<std::mutex> lk(st.mu);
    return st.rebind_on;
}

std::string rebind_action() {
    Active& st = act();
    std::lock_guard<std::mutex> lk(st.mu);
    return st.rebind_action;
}

void cancel_rebind() {
    Active& st = act();
    std::lock_guard<std::mutex> lk(st.mu);
    st.rebind_on = false;
    st.rebind_action.clear();
    st.last_msg = "Rebind cancelled";
    st.last_ok = false;
}

bool capture_rebind_key(int scancode, uint8_t mods) {
    Active& st = act();
    Settings s;
    std::string action;
    {
        std::lock_guard<std::mutex> lk(st.mu);
        if (!st.rebind_on) return false;
        ensure_loaded_locked(st);
        s = st.settings;
        action = st.rebind_action;
        st.rebind_on = false;
    }
    if (scancode == 41) {   // Escape cancels
        std::lock_guard<std::mutex> lk(st.mu);
        st.last_msg = "Rebind cancelled";
        st.last_ok = false;
        return true;
    }
    // A modifier press alone is not a hotkey.
    if (modifier_scancode(scancode)) {
        std::lock_guard<std::mutex> lk(st.mu);
        st.rebind_on = true;   // keep waiting for the real key
        st.last_msg = "Hold the modifiers, then press the key";
        st.last_ok = false;
        return true;
    }
    std::string err;
    Hotkey h{scancode, static_cast<uint8_t>(mods & (kModShift | kModCtrl | kModAlt))};
    const bool ok = set_hotkey(&s, action, h, &err);
    std::lock_guard<std::mutex> lk(st.mu);
    if (ok) {
        st.settings = s;
        st.last_msg = action_label(action) + " = " + hotkey_text(h);
        st.last_ok = true;
        ++st.generation;
        {
            // This path is only the user's own small settings file; write it atomically beside the slot storage.
            std::string serr;
            write_settings_file(settings_path(), s, &serr);
            if (!serr.empty()) {
                st.last_msg = "Changed for this session, but could not save: " + serr;
                st.last_ok = false;
            }
        }
    } else {
        st.last_msg = err;
        st.last_ok = false;
    }
    return true;
}

bool last_rebind_result(bool* ok, std::string* message) {
    Active& st = act();
    std::lock_guard<std::mutex> lk(st.mu);
    if (ok) *ok = st.last_ok;
    if (message) *message = st.last_msg;
    return !st.last_msg.empty();
}

bool handle_key_event(int scancode, uint8_t mods, bool down, bool repeat, bool overlay_blocked) {
    if (scancode <= 0) return false;
    if (overlay_blocked) return false;
    Active& st = act();
    Settings s;
    {
        std::lock_guard<std::mutex> lk(st.mu);
        ensure_loaded_locked(st);
        s = st.settings;
    }
    const uint8_t m = static_cast<uint8_t>(mods & (kModShift | kModCtrl | kModAlt));
    const Hotkey pressed{scancode, m};
    bool matched = false;
    std::string action;
    if (s.menu_key.bound() && s.menu_key == pressed) { matched = true; action = "manager"; }
    for (int i = 0; i < kSlotCount && !matched; ++i) {
        if (s.save[i].bound() && s.save[i] == pressed) { matched = true; action = "save_" + std::to_string(i + 1); }
        else if (s.load[i].bound() && s.load[i] == pressed) { matched = true; action = "load_" + std::to_string(i + 1); }
    }
    if (!matched) return false;
    if (!down || repeat) return true;   // consume repeats and releases of bound combinations
    if (action == "manager") return false;   // the overlay handles the manager key itself
    const Capabilities cap = capabilities();
    std::string msg;
    if (action.rfind("save_", 0) == 0) {
        msg = "Save " + action.substr(5) + ": " + cap.capture_blocker;
        NXLOG_W(kTag, "hotkey %s refused: capture unavailable", hotkey_text(pressed).c_str());
    } else {
        msg = "Load " + action.substr(5) + ": " + cap.restore_blocker;
        NXLOG_W(kTag, "hotkey %s refused: restore unavailable", hotkey_text(pressed).c_str());
    }
    // Keep the on-screen notice to a short readable sentence.
    const size_t dot = msg.find(". ");
    if (dot != std::string::npos) msg = msg.substr(0, dot + 1);
    modnotice::post("save_state", modnotice::kLevelWarning, msg.c_str());
    return true;
}

// ---- checksum and atomic writes ----
uint64_t checksum_bytes(const void* data, size_t size) {
    const uint8_t* p = static_cast<const uint8_t*>(data);
    uint64_t h = 14695981039346656037ull;   // standard FNV-1a 64 offset basis (shared with the launcher verifier)
    for (size_t i = 0; i < size; ++i) {
        h ^= p[i];
        h *= 1099511628211ull;
    }
    return h;
}

std::string iso8601_now() {
    const std::time_t t = std::time(nullptr);
    std::tm tm{};
#ifdef _WIN32
    localtime_s(&tm, &t);
#else
    localtime_r(&t, &tm);
#endif
    char buf[32];
    std::strftime(buf, sizeof buf, "%Y-%m-%dT%H:%M:%S", &tm);
    return buf;
}

bool write_atomic(const std::string& path, const void* data, size_t size, std::string* err) {
    const fs::path final_path = u8path(path);
    std::error_code ec;
    if (final_path.has_parent_path()) fs::create_directories(final_path.parent_path(), ec);
    if (ec) {
        if (err) *err = "could not create folder: " + ec.message();
        return false;
    }
    // Unique temp file beside the target; same volume so the replace is atomic.
    static std::atomic<uint64_t> counter{0};
    char suffix[48];
    std::snprintf(suffix, sizeof suffix, ".tmp-%llu", static_cast<unsigned long long>(++counter));
    const fs::path tmp = u8path(path + suffix);
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        if (!f) {
            if (err) *err = "could not open temporary file for writing";
            return false;
        }
        if (size && !f.write(static_cast<const char*>(data), static_cast<std::streamsize>(size))) {
            if (err) *err = "could not write temporary file";
            f.close();
            fs::remove(tmp, ec);
            return false;
        }
        f.flush();
        if (!f) {
            if (err) *err = "could not flush temporary file";
            f.close();
            fs::remove(tmp, ec);
            return false;
        }
    }
#ifndef _WIN32
    {   // Make the bytes durable before the rename replaces the target; Windows gets this from MOVEFILE_WRITE_THROUGH.
        const int fd = ::open(tmp.c_str(), O_RDONLY);
        if (fd >= 0) {
            (void)::fsync(fd);
            ::close(fd);
        }
    }
#endif
#ifdef _WIN32
    const std::wstring wtmp = tmp.wstring();
    const std::wstring wdst = final_path.wstring();
    if (!MoveFileExW(wtmp.c_str(), wdst.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        const DWORD e = GetLastError();
        fs::remove(tmp, ec);
        if (err) *err = "could not replace target file (Windows error " + std::to_string(e) + ")";
        return false;
    }
#else
    if (::rename(tmp.c_str(), final_path.c_str()) != 0) {
        const int e = errno;
        fs::remove(tmp, ec);
        if (err) *err = std::string("could not replace target file: ") + std::strerror(e);
        return false;
    }
#endif
    return true;
}

// ---- container format ----
bool write_container(const std::string& path, const std::vector<Section>& sections, std::string* err) {
    if (sections.size() > kMaxSections) {
        if (err) *err = "too many sections";
        return false;
    }
    std::vector<uint8_t> out;
    out.insert(out.end(), kMagic, kMagic + sizeof kMagic);
    put_u32(out, kSchemaVersion);
    put_u32(out, static_cast<uint32_t>(sections.size()));
    uint64_t total = 0;
    std::vector<uint8_t> payload;
    for (const Section& s : sections) {
        if (s.tag.empty() || s.tag.size() > kMaxTagLen) {
            if (err) *err = "invalid section tag";
            return false;
        }
        if (s.bytes.size() > kMaxContainerBytes || total > kMaxContainerBytes - s.bytes.size()) {
            if (err) *err = "state exceeds the 16 GiB container limit";
            return false;
        }
        total += s.bytes.size();
        out.push_back(static_cast<uint8_t>(s.tag.size()));
        out.insert(out.end(), s.tag.begin(), s.tag.end());
        put_u64(out, s.bytes.size());
        payload.insert(payload.end(), s.bytes.begin(), s.bytes.end());
    }
    put_u64(out, checksum_bytes(payload.data(), payload.size()));
    out.insert(out.end(), payload.begin(), payload.end());
    return write_atomic(path, out.data(), out.size(), err);
}

bool read_container(const std::string& path, std::vector<Section>* sections, std::string* err, ContainerError* kind) {
    auto fail = [&](ContainerError k, const std::string& msg) {
        if (err) *err = msg;
        if (kind) *kind = k;
        return false;
    };
    if (kind) *kind = ContainerError::None;
    if (sections) sections->clear();
    std::ifstream f(u8path(path), std::ios::binary | std::ios::ate);
    if (!f) return fail(ContainerError::Io, "could not open state file");
    const std::streamoff sz_off = f.tellg();
    if (sz_off < 0) return fail(ContainerError::Io, "could not determine state file size");
    const uint64_t size = static_cast<uint64_t>(sz_off);
    f.seekg(0);
    if (size < sizeof kMagic + 4 + 4 + 8) return fail(ContainerError::Truncated, "state file is truncated");
    std::vector<uint8_t> head(static_cast<size_t>(std::min<uint64_t>(size, 1024 * 1024)));
    if (!f.read(reinterpret_cast<char*>(head.data()), static_cast<std::streamsize>(head.size())))
        return fail(ContainerError::Io, "could not read state file");
    if (std::memcmp(head.data(), kMagic, sizeof kMagic) != 0) return fail(ContainerError::BadMagic, "not an EmblemWeave state file");
    const uint32_t schema = get_u32(head.data() + 8);
    if (schema != kSchemaVersion) return fail(ContainerError::UnsupportedSchema, "unsupported state schema " + std::to_string(schema));
    const uint32_t count = get_u32(head.data() + 12);
    if (count > kMaxSections) return fail(ContainerError::TooManySections, "state has too many sections");
    size_t pos = 16;
    struct Entry { std::string tag; uint64_t len; };
    std::vector<Entry> entries;
    entries.reserve(count);
    uint64_t total = 0;
    for (uint32_t i = 0; i < count; ++i) {
        if (pos + 1 > head.size()) return fail(ContainerError::Truncated, "state section table is truncated");
        const size_t tag_len = head[pos++];
        if (tag_len == 0 || tag_len > kMaxTagLen) return fail(ContainerError::Corrupt, "invalid section tag length");
        if (pos + tag_len + 8 > head.size()) return fail(ContainerError::Truncated, "state section table is truncated");
        std::string tag(reinterpret_cast<const char*>(head.data() + pos), tag_len);
        pos += tag_len;
        const uint64_t len = get_u64(head.data() + pos);
        pos += 8;
        if (len > kMaxContainerBytes || total > kMaxContainerBytes - len) return fail(ContainerError::TooLarge, "state exceeds the container limit");
        total += len;
        entries.push_back({tag, len});
    }
    if (pos + 8 > head.size()) return fail(ContainerError::Truncated, "state checksum is truncated");
    const uint64_t want = get_u64(head.data() + pos);
    pos += 8;
    if (total > size || size - total < pos) return fail(ContainerError::Truncated, "state payload is truncated");
    if (size != pos + total) return fail(ContainerError::Corrupt, "state file has an unexpected trailing size");
    if (total > head.size() - pos) {
        const size_t remaining = static_cast<size_t>(total - (head.size() - pos));
        const size_t old = head.size();
        head.resize(static_cast<size_t>(pos + total));
        if (!f.read(reinterpret_cast<char*>(head.data() + old), static_cast<std::streamsize>(remaining)))
            return fail(ContainerError::Io, "could not read state payload");
    }
    const uint64_t got = checksum_bytes(head.data() + pos, static_cast<size_t>(total));
    if (got != want) return fail(ContainerError::Corrupt, "state checksum mismatch");
    if (sections) {
        sections->reserve(entries.size());
        size_t off = pos;
        for (const Entry& e : entries) {
            Section s;
            s.tag = e.tag;
            s.bytes.assign(head.begin() + static_cast<std::ptrdiff_t>(off), head.begin() + static_cast<std::ptrdiff_t>(off + e.len));
            off += static_cast<size_t>(e.len);
            sections->push_back(std::move(s));
        }
    }
    return true;
}

// ---- metadata JSON ----
std::string metadata_json(const SlotInfo& i) {
    char nums[512];
    std::snprintf(nums, sizeof nums,
                  "  \"schema\": %u,\n  \"slot\": %d,\n  \"capture_complete\": %s,\n  \"compatible\": %s,\n"
                  "  \"playtime_seconds\": %.3f,\n  \"captured_frame\": %llu,\n  \"state_bytes\": %llu,\n  \"screenshot_bytes\": %llu,\n"
                  "  \"screenshot_width\": %d,\n  \"screenshot_height\": %d,\n",
                  // "compatible" is always false: a valid container does not prove semantic compatibility with a game build or runtime.
                  kSchemaVersion, i.slot, i.capture_complete ? "true" : "false", "false",
                  i.playtime_seconds, static_cast<unsigned long long>(i.captured_frame), static_cast<unsigned long long>(i.state_bytes),
                  static_cast<unsigned long long>(i.screenshot_bytes), i.screenshot_w, i.screenshot_h);
    std::string out = "{\n";
    out += "  \"name\": \"" + json_escape(i.name.empty() ? "Slot " + std::to_string(i.slot) : i.name) + "\",\n";
    out += "  \"saved_at\": \"" + json_escape(i.saved_at) + "\",\n";
    out += "  \"last_loaded\": \"" + json_escape(i.last_loaded) + "\",\n";
    out += "  \"scene\": \"" + json_escape(i.scene) + "\",\n";
    out += "  \"game_build\": \"" + json_escape(i.game_build) + "\",\n";
    out += "  \"runtime_version\": \"" + json_escape(i.runtime_version) + "\",\n";
    out += "  \"mod_fingerprint\": \"" + json_escape(i.mod_fingerprint) + "\",\n";
    out += "  \"screenshot\": \"screenshot.png\",\n  \"thumbnail\": \"thumbnail.jpg\",\n";
    out += "  \"checksum\": \"" + json_escape(i.checksum) + "\",\n";
    out += "  \"blocker\": \"" + json_escape(i.blocker) + "\",\n";
    out += nums;
    out += "  \"format\": \"ewstate\"\n}\n";
    return out;
}

namespace {

struct JsonReader {
    const std::string& s;
    size_t p = 0;
    bool ok = true;
    void ws() {
        while (p < s.size() && std::isspace(static_cast<unsigned char>(s[p]))) ++p;
    }
    bool eat(char c) {
        ws();
        if (p < s.size() && s[p] == c) { ++p; return true; }
        return false;
    }
    std::string str() {
        ws();
        if (p >= s.size() || s[p] != '"') { ok = false; return {}; }
        ++p;
        std::string out;
        while (p < s.size()) {
            const char c = s[p++];
            if (c == '"') return out;
            if (c != '\\') { out.push_back(c); continue; }
            if (p >= s.size()) break;
            const char e = s[p++];
            switch (e) {
                case '"': out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/': out.push_back('/'); break;
                case 'b': out.push_back('\b'); break;
                case 'f': out.push_back('\f'); break;
                case 'n': out.push_back('\n'); break;
                case 'r': out.push_back('\r'); break;
                case 't': out.push_back('\t'); break;
                case 'u': {
                    if (p + 4 > s.size()) { ok = false; return {}; }
                    unsigned v = 0;
                    for (int i = 0; i < 4; ++i) {
                        const char h = s[p++];
                        v <<= 4;
                        if (h >= '0' && h <= '9') v |= static_cast<unsigned>(h - '0');
                        else if (h >= 'a' && h <= 'f') v |= static_cast<unsigned>(h - 'a' + 10);
                        else if (h >= 'A' && h <= 'F') v |= static_cast<unsigned>(h - 'A' + 10);
                        else { ok = false; return {}; }
                    }
                    if (v < 0x80) out.push_back(static_cast<char>(v));
                    else if (v < 0x800) {
                        out.push_back(static_cast<char>(0xC0 | (v >> 6)));
                        out.push_back(static_cast<char>(0x80 | (v & 0x3F)));
                    } else {
                        out.push_back(static_cast<char>(0xE0 | (v >> 12)));
                        out.push_back(static_cast<char>(0x80 | ((v >> 6) & 0x3F)));
                        out.push_back(static_cast<char>(0x80 | (v & 0x3F)));
                    }
                    break;
                }
                default: ok = false; return {};
            }
        }
        ok = false;
        return {};
    }
    // Raw scalar token (number, true/false/null).
    std::string token() {
        ws();
        const size_t b = p;
        while (p < s.size() && !std::isspace(static_cast<unsigned char>(s[p])) && s[p] != ',' && s[p] != '}' && s[p] != ']') ++p;
        return s.substr(b, p - b);
    }
    // Skips any JSON value (for unknown fields).
    void skip_value() {
        ws();
        if (p >= s.size()) { ok = false; return; }
        const char c = s[p];
        if (c == '"') { str(); return; }
        if (c == '{' || c == '[') {
            const char open = c, close = c == '{' ? '}' : ']';
            ++p;
            ws();
            if (p < s.size() && s[p] == close) { ++p; return; }
            while (ok) {
                if (open == '{') {
                    str();
                    if (!eat(':')) { ok = false; return; }
                }
                skip_value();
                ws();
                if (p < s.size() && s[p] == ',') { ++p; continue; }
                if (p < s.size() && s[p] == close) { ++p; return; }
                ok = false;
                return;
            }
            return;
        }
        token();
    }
};

}  // namespace

bool parse_metadata_json(const std::string& json, SlotInfo* info, std::string* err) {
    if (!info) return false;
    SlotInfo out;
    long schema = static_cast<long>(kSchemaVersion);
    JsonReader r{json};
    auto fail = [&](const std::string& m) {
        if (err) *err = "metadata.json: " + m;
        return false;
    };
    if (!r.eat('{')) return fail("expected an object");
    if (r.eat('}')) { *info = out; return true; }
    for (;;) {
        const std::string key = r.str();
        if (!r.ok) return fail("invalid key");
        if (!r.eat(':')) return fail("expected ':' after " + key);
        if (key == "schema") {
            schema = std::strtol(r.token().c_str(), nullptr, 10);
        } else if (key == "slot") {
            out.slot = static_cast<int>(std::strtol(r.token().c_str(), nullptr, 10));
        } else if (key == "name") {
            out.name = r.str();
        } else if (key == "saved_at") {
            out.saved_at = r.str();
        } else if (key == "last_loaded") {
            out.last_loaded = r.str();
        } else if (key == "scene") {
            out.scene = r.str();
        } else if (key == "game_build") {
            out.game_build = r.str();
        } else if (key == "runtime_version") {
            out.runtime_version = r.str();
        } else if (key == "mod_fingerprint") {
            out.mod_fingerprint = r.str();
        } else if (key == "checksum") {
            out.checksum = r.str();
        } else if (key == "blocker") {
            out.blocker = r.str();
        } else if (key == "capture_complete") {
            out.capture_complete = r.token() == "true";
        } else if (key == "playtime_seconds") {
            out.playtime_seconds = std::strtod(r.token().c_str(), nullptr);
        } else if (key == "captured_frame") {
            out.captured_frame = std::strtoull(r.token().c_str(), nullptr, 10);
        } else if (key == "state_bytes") {
            out.state_bytes = std::strtoull(r.token().c_str(), nullptr, 10);
        } else if (key == "screenshot_bytes") {
            out.screenshot_bytes = std::strtoull(r.token().c_str(), nullptr, 10);
        } else if (key == "screenshot_width") {
            out.screenshot_w = static_cast<int>(std::strtol(r.token().c_str(), nullptr, 10));
        } else if (key == "screenshot_height") {
            out.screenshot_h = static_cast<int>(std::strtol(r.token().c_str(), nullptr, 10));
        } else {
            r.skip_value();
        }
        if (!r.ok) return fail("malformed value for " + key);
        if (r.eat(',')) continue;
        if (r.eat('}')) break;
        return fail("expected ',' or '}'");
    }
    if (!r.ok) return fail("malformed JSON");
    if (schema != static_cast<long>(kSchemaVersion)) {
        out.status = Status::Incompatible;
        out.detail = "metadata schema " + std::to_string(schema) + " is not supported";
    }
    *info = out;
    return true;
}

// ---- slot storage ----
const char* status_text(Status s) {
    switch (s) {
        case Status::Empty: return "Empty";
        case Status::Ok: return "Valid container";
        case Status::MissingMetadata: return "Missing metadata";
        case Status::MissingScreenshot: return "Missing screenshot";
        case Status::Corrupted: return "Corrupted";
        case Status::Incompatible: return "Incompatible";
        case Status::Incomplete: return "Incomplete";
    }
    return "Unknown";
}

std::string slot_dir(const std::string& storage_dir, int slot) {
    return path_u8(u8path(storage_dir) / ("slot" + std::to_string(slot)));
}

namespace {

bool png_dims_bytes(const uint8_t* b, size_t size, int* w, int* h) {
    if (!b || size < 24) return false;
    static const unsigned char sig[8] = {0x89, 'P', 'N', 'G', 0x0D, 0x0A, 0x1A, 0x0A};
    if (std::memcmp(b, sig, 8) != 0 || std::memcmp(b + 12, "IHDR", 4) != 0) return false;
    const uint32_t ww = (static_cast<uint32_t>(b[16]) << 24) | (static_cast<uint32_t>(b[17]) << 16) |
                        (static_cast<uint32_t>(b[18]) << 8) | b[19];
    const uint32_t hh = (static_cast<uint32_t>(b[20]) << 24) | (static_cast<uint32_t>(b[21]) << 16) |
                        (static_cast<uint32_t>(b[22]) << 8) | b[23];
    if (!ww || !hh || ww > 65536 || hh > 65536) return false;
    if (w) *w = static_cast<int>(ww);
    if (h) *h = static_cast<int>(hh);
    return true;
}

bool png_size(const std::string& path, int* w, int* h) {
    std::ifstream f(u8path(path), std::ios::binary);
    if (!f) return false;
    unsigned char b[24] = {};
    if (!f.read(reinterpret_cast<char*>(b), 24)) return false;
    return png_dims_bytes(b, sizeof b, w, h);
}

constexpr int kMaxSlotNumber = 1000;

// One lock per slot serializes commit, recovery, rename and delete inside the runtime process (the launcher only reads slots).
std::mutex& slot_mutex(int slot) {
    static std::mutex locks[kMaxSlotNumber];
    return locks[static_cast<size_t>(slot - 1)];
}

}  // namespace

SlotInfo scan_slot(const std::string& storage_dir, int slot) {
    SlotInfo info;
    info.slot = slot;
    info.name = "Slot " + std::to_string(slot);
    const fs::path dir = u8path(slot_dir(storage_dir, slot));
    std::error_code ec;
    if (!fs::exists(dir, ec) || !fs::is_directory(dir, ec)) return info;
    info.state_path = path_u8(dir / "state.ewstate");
    info.screenshot_path = path_u8(dir / "screenshot.png");
    info.thumbnail_path = path_u8(dir / "thumbnail.jpg");
    info.metadata_path = path_u8(dir / "metadata.json");
    const bool has_state = fs::exists(u8path(info.state_path), ec);
    const bool has_meta = fs::exists(u8path(info.metadata_path), ec);
    const bool has_shot = fs::exists(u8path(info.screenshot_path), ec);
    const bool has_thumb = fs::exists(u8path(info.thumbnail_path), ec);
    if (!has_state && !has_meta && !has_shot && !has_thumb) return info;
    if (!has_thumb) info.thumbnail_path.clear();

    if (has_state) {
        const uintmax_t sz = fs::file_size(u8path(info.state_path), ec);
        if (!ec) info.state_bytes = sz;
    }
    if (has_shot) {
        const uintmax_t sz = fs::file_size(u8path(info.screenshot_path), ec);
        if (!ec) info.screenshot_bytes = sz;
        int w = 0, h = 0;
        if (png_size(info.screenshot_path, &w, &h)) {
            info.screenshot_w = w;
            info.screenshot_h = h;
        }
    }

    if (!has_meta) {
        info.status = Status::MissingMetadata;
        info.detail = "metadata.json is missing";
        return info;
    }
    std::string mtext;
    {
        std::ifstream f(u8path(info.metadata_path), std::ios::binary);
        if (f) mtext.assign((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    }
    std::string merr;
    SlotInfo parsed;
    if (!parse_metadata_json(mtext, &parsed, &merr)) {
        info.status = Status::Corrupted;
        info.detail = merr;
        return info;
    }
    parsed.slot = slot;
    parsed.state_path = info.state_path;
    parsed.screenshot_path = has_shot ? info.screenshot_path : info.screenshot_path;
    parsed.thumbnail_path = info.thumbnail_path;
    parsed.metadata_path = info.metadata_path;
    parsed.state_bytes = has_state ? info.state_bytes : parsed.state_bytes;
    parsed.screenshot_bytes = has_shot ? info.screenshot_bytes : parsed.screenshot_bytes;
    parsed.screenshot_w = info.screenshot_w ? info.screenshot_w : parsed.screenshot_w;
    parsed.screenshot_h = info.screenshot_h ? info.screenshot_h : parsed.screenshot_h;
    if (parsed.name.empty()) parsed.name = "Slot " + std::to_string(slot);
    if (parsed.status == Status::Incompatible) {   // from metadata schema
        info = parsed;
        return info;
    }
    info = parsed;

    if (!has_state) {
        info.status = Status::Incomplete;
        info.detail = "state.ewstate is missing";
        return info;
    }
    std::string cerr;
    ContainerError kind = ContainerError::None;
    if (!read_container(info.state_path, nullptr, &cerr, &kind)) {
        if (kind == ContainerError::UnsupportedSchema) {
            info.status = Status::Incompatible;
            info.detail = cerr;
        } else {
            info.status = Status::Corrupted;
            info.detail = cerr;
        }
        return info;
    }
    if (!info.capture_complete) {
        info.status = Status::Incomplete;
        info.detail = info.blocker.empty() ? "capture was not completed" : "capture was not completed: " + info.blocker;
        return info;
    }
    if (!has_shot) {
        info.status = Status::MissingScreenshot;
        info.detail = "screenshot.png is missing";
        return info;
    }
    if (!info.screenshot_w || !info.screenshot_h) {
        info.status = Status::Corrupted;
        info.detail = "screenshot.png is not a valid PNG";
        return info;
    }
    info.status = Status::Ok;
    info.detail.clear();
    return info;
}

std::vector<SlotInfo> scan_slots(const std::string& storage_dir, int count) {
    if (count < 0) count = 0;
    std::vector<SlotInfo> out;
    out.reserve(static_cast<size_t>(count));
    for (int i = 1; i <= count; ++i) out.push_back(scan_slot(storage_dir, i));
    return out;
}

bool rename_slot(const std::string& storage_dir, int slot, const std::string& new_name, std::string* err) {
    if (slot < 1 || slot > kMaxSlotNumber) {
        if (err) *err = "invalid slot number";
        return false;
    }
    std::lock_guard<std::mutex> lock(slot_mutex(slot));
    const SlotInfo info = scan_slot(storage_dir, slot);
    if (info.metadata_path.empty()) {
        if (err) *err = "slot " + std::to_string(slot) + " has no metadata";
        return false;
    }
    std::string text;
    {
        std::ifstream f(u8path(info.metadata_path), std::ios::binary);
        if (!f) {
            if (err) *err = "metadata.json is missing";
            return false;
        }
        text.assign((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    }
    SlotInfo parsed;
    std::string merr;
    if (!parse_metadata_json(text, &parsed, &merr)) {
        if (err) *err = merr;
        return false;
    }
    if (parsed.status == Status::Incompatible) {
        if (err) *err = "cannot rename a slot whose metadata schema is not supported";
        return false;
    }
    parsed.slot = slot;
    parsed.name = sanitize_name(new_name, slot);
    parsed.state_path = info.state_path;
    parsed.screenshot_path = info.screenshot_path;
    parsed.thumbnail_path = info.thumbnail_path;
    parsed.metadata_path = info.metadata_path;
    parsed.state_bytes = info.state_bytes;
    parsed.screenshot_bytes = info.screenshot_bytes;
    parsed.screenshot_w = info.screenshot_w;
    parsed.screenshot_h = info.screenshot_h;
    parsed.status = info.status;
    std::string json = metadata_json(parsed);
    // Keep capture_complete=false if the existing metadata said so; parse_metadata_json already read it into parsed.
    return write_atomic(info.metadata_path, json.data(), json.size(), err);
}

bool delete_slot(const std::string& storage_dir, int slot, std::string* err) {
    if (slot < 1 || slot > kMaxSlotNumber) {
        if (err) *err = "invalid slot number";
        return false;
    }
    std::lock_guard<std::mutex> lock(slot_mutex(slot));
    const fs::path dir = u8path(slot_dir(storage_dir, slot));
    std::error_code ec;
    if (!fs::exists(dir, ec)) {
        if (err) *err = "slot " + std::to_string(slot) + " is empty";
        return false;
    }
    const uintmax_t removed = fs::remove_all(dir, ec);
    if (ec || removed == 0) {
        if (err) *err = "could not delete slot folder: " + ec.message();
        return false;
    }
    return true;
}

// ---- transactional slot writes and interrupted-commit recovery ----
namespace {

uint64_t next_token() {
    static std::atomic<uint64_t> seq{0};
    const uint64_t t = static_cast<uint64_t>(std::chrono::steady_clock::now().time_since_epoch().count());
    return (t * 0x9E3779B97F4A7C15ull) ^ (++seq * 0xBF58476D1CE4E5B9ull);
}

long long current_pid() {
#ifdef _WIN32
    return static_cast<long long>(GetCurrentProcessId());
#else
    return static_cast<long long>(::getpid());
#endif
}

bool pid_alive(long long pid) {
    if (pid <= 0 || pid > 0x7fffffffll) return false;
#ifdef _WIN32
    HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, static_cast<DWORD>(pid));
    if (!h) return GetLastError() == ERROR_ACCESS_DENIED;
    DWORD code = 0;
    const bool alive = GetExitCodeProcess(h, &code) && code == STILL_ACTIVE;
    CloseHandle(h);
    return alive;
#else
    return ::kill(static_cast<pid_t>(pid), 0) == 0 || errno == EPERM;
#endif
}

bool parse_tmp_pid(const std::string& rest, long long* pid) {
    const size_t dash = rest.find('-');
    if (dash == std::string::npos || dash == 0) return false;
    long long v = 0;
    for (size_t i = 0; i < dash; ++i) {
        const unsigned char c = static_cast<unsigned char>(rest[i]);
        if (!std::isdigit(c)) return false;
        v = v * 10 + (c - '0');
        if (v > 0xffffffffll) return false;
    }
    if (v <= 0) return false;
    *pid = v;
    return true;
}

// Called with slot_mutex(slot) held. Repairs an interrupted two-rename commit and clears stale staging folders for this slot.
bool recover_slot_locked(const std::string& storage_dir, int slot, int* changed, std::string* err) {
    const fs::path root = u8path(storage_dir);
    std::error_code ec;
    if (!fs::exists(root, ec)) return true;
    if (ec || !fs::is_directory(root, ec)) {
        if (err) *err = "storage path is not a folder: " + storage_dir;
        return false;
    }
    const std::string base = "slot" + std::to_string(slot);
    const std::string tmp_prefix = base + ".tmp-";
    const std::string old_prefix = base + ".old-";
    const fs::path final_dir = root / base;
    const bool final_exists = fs::exists(final_dir, ec);
    if (ec) {
        if (err) *err = "could not inspect slot folder: " + ec.message();
        return false;
    }
    std::vector<fs::path> tmps, olds;
    for (fs::directory_iterator it(root, ec), end; !ec && it != end; it.increment(ec)) {
        const std::string name = path_u8(it->path().filename());
        if (name.rfind(tmp_prefix, 0) == 0) tmps.push_back(it->path());
        else if (name.rfind(old_prefix, 0) == 0) olds.push_back(it->path());
    }
    if (ec) {
        if (err) *err = "could not list the storage folder: " + ec.message();
        return false;
    }
    std::sort(tmps.begin(), tmps.end());
    std::sort(olds.begin(), olds.end());
    int count = 0;
    auto remove_tree = [&](const fs::path& p, std::string* out_err) {
        std::error_code rec;
        fs::remove_all(p, rec);
        if (rec) {
            if (out_err) *out_err = "could not remove " + path_u8(p) + ": " + rec.message();
            return false;
        }
        ++count;
        return true;
    };
    if (!final_exists) {
        // The first rename of an interrupted overwrite moved the old slot aside but the staging folder never landed.
        if (olds.size() > 1) {
            if (err) *err = "slot " + std::to_string(slot) + " has " + std::to_string(olds.size()) + " backup folders; left untouched";
            return false;
        }
        if (olds.size() == 1) {
            fs::rename(olds[0], final_dir, ec);
            if (ec) {
                if (err) *err = "could not restore the interrupted slot backup: " + ec.message();
                return false;
            }
            ++count;
            olds.clear();
        }
    }
    for (const fs::path& p : tmps) {
        const std::string name = path_u8(p.filename());
        const std::string rest = name.substr(tmp_prefix.size());
        long long pid = 0;
        const bool parsed = parse_tmp_pid(rest, &pid);
        // Our own PID with the slot lock held means an earlier failed commit in this process; a live foreign PID may be a
        // concurrent save from another runtime process and is left alone.
        const bool stale = !parsed || pid == current_pid() || !pid_alive(pid);
        if (!stale) continue;
        std::string rerr;
        if (!remove_tree(p, &rerr)) {
            if (err) *err = rerr;
            return false;
        }
    }
    for (const fs::path& p : olds) {
        // The slot exists, so these are superseded folders from a commit that succeeded but could not delete its backup.
        std::string rerr;
        if (!remove_tree(p, &rerr)) {
            if (err) *err = rerr;
            return false;
        }
    }
    if (changed) *changed += count;
    return true;
}

}  // namespace

bool commit_slot(const std::string& storage_dir, int slot, const SlotWrite& payload, std::string* err) {
    auto fail = [&](const std::string& msg) {
        if (err) *err = msg;
        return false;
    };
    if (slot < 1 || slot > kMaxSlotNumber) return fail("invalid slot number");
    if (storage_dir.empty()) return fail("storage folder is empty");
    if (payload.sections.empty()) return fail("a slot state needs at least one section");
    int png_w = 0, png_h = 0;
    if (!png_dims_bytes(payload.screenshot_png.data(), payload.screenshot_png.size(), &png_w, &png_h))
        return fail("screenshot is not a valid PNG");
    // Validate the section table and compute the container payload checksum before touching the slot.
    uint64_t total = 0;
    uint64_t checksum = 14695981039346656037ull;
    for (const Section& s : payload.sections) {
        if (s.tag.empty() || s.tag.size() > kMaxTagLen) return fail("invalid section tag");
        if (s.bytes.size() > kMaxContainerBytes || total > kMaxContainerBytes - s.bytes.size())
            return fail("state exceeds the 16 GiB container limit");
        total += s.bytes.size();
        for (uint8_t b : s.bytes) {
            checksum ^= b;
            checksum *= 1099511628211ull;
        }
    }

    std::lock_guard<std::mutex> lock(slot_mutex(slot));
    int repaired = 0;
    std::string rerr;
    if (!recover_slot_locked(storage_dir, slot, &repaired, &rerr)) return fail("could not recover slot: " + rerr);

    const fs::path root = u8path(storage_dir);
    std::error_code ec;
    fs::create_directories(root, ec);
    if (ec) return fail("could not create storage folder: " + ec.message());
    const std::string base = "slot" + std::to_string(slot);
    char token_hex[24];
    std::snprintf(token_hex, sizeof token_hex, "%016llx", static_cast<unsigned long long>(next_token()));
    const std::string token_text = token_hex;
    const std::string pid_text = std::to_string(current_pid());
    fs::path staging = root / (base + ".tmp-" + pid_text + "-" + token_text);
    for (int attempt = 0; attempt < 8; ++attempt) {
        std::error_code sec;
        if (!fs::exists(staging, sec)) break;
        char again[24];
        std::snprintf(again, sizeof again, "%016llx", static_cast<unsigned long long>(next_token()));
        staging = root / (base + ".tmp-" + pid_text + "-" + again);
    }
    {
        std::error_code sec;
        if (fs::exists(staging, sec)) return fail("could not choose a staging folder");
    }
    fs::create_directory(staging, ec);
    if (ec) return fail("could not create staging folder: " + ec.message());
    auto cleanup = [&] {
        std::error_code rec;
        fs::remove_all(staging, rec);
    };

    SlotInfo meta = payload.metadata;
    meta.slot = slot;
    meta.name = sanitize_name(meta.name, slot);
    if (meta.saved_at.empty()) meta.saved_at = iso8601_now();
    meta.capture_complete = false;
    meta.blocker.clear();
    meta.screenshot_w = png_w;
    meta.screenshot_h = png_h;
    meta.screenshot_bytes = payload.screenshot_png.size();
    char csum[48];
    std::snprintf(csum, sizeof csum, "fnv1a64:%016llx", static_cast<unsigned long long>(checksum));
    meta.checksum = csum;
    std::string werr;
    if (!write_container(path_u8(staging / "state.ewstate"), payload.sections, &werr)) {
        cleanup();
        return fail("could not write state.ewstate: " + werr);
    }
    const uintmax_t state_bytes = fs::file_size(staging / "state.ewstate", ec);
    if (ec) {
        cleanup();
        return fail("could not measure state.ewstate: " + ec.message());
    }
    meta.state_bytes = state_bytes;
    if (!write_atomic(path_u8(staging / "screenshot.png"), payload.screenshot_png.data(), payload.screenshot_png.size(), &werr)) {
        cleanup();
        return fail("could not write screenshot.png: " + werr);
    }
    // The slot is marked incomplete until every file exists, then the complete metadata is written last.
    const std::string partial_json = metadata_json(meta);
    if (!write_atomic(path_u8(staging / "metadata.json"), partial_json.data(), partial_json.size(), &werr)) {
        cleanup();
        return fail("could not write metadata.json: " + werr);
    }
    meta.capture_complete = true;
    const std::string final_json = metadata_json(meta);
    if (!write_atomic(path_u8(staging / "metadata.json"), final_json.data(), final_json.size(), &werr)) {
        cleanup();
        return fail("could not finalize metadata.json: " + werr);
    }

    // Verify the staged files before they can replace an existing slot.
    if (!read_container(path_u8(staging / "state.ewstate"), nullptr, &werr, nullptr)) {
        cleanup();
        return fail("staged state failed verification: " + werr);
    }
    {
        SlotInfo check;
        std::string perr;
        if (!parse_metadata_json(final_json, &check, &perr)) {
            cleanup();
            return fail("staged metadata failed verification: " + perr);
        }
        if (!check.capture_complete || check.state_bytes != meta.state_bytes || check.screenshot_w != png_w || check.screenshot_h != png_h) {
            cleanup();
            return fail("staged metadata does not match the staged files");
        }
    }

    const fs::path final_dir = root / base;
    fs::path old_dir = root / (base + ".old-" + token_text);
    for (int attempt = 0; attempt < 8; ++attempt) {
        std::error_code oec;
        if (!fs::exists(old_dir, oec)) break;
        char again[24];
        std::snprintf(again, sizeof again, "%016llx", static_cast<unsigned long long>(next_token()));
        old_dir = root / (base + ".old-" + again);
    }
    const bool had_old = fs::exists(final_dir, ec);
    if (ec) {
        cleanup();
        return fail("could not inspect the slot folder: " + ec.message());
    }
    if (had_old) {
        fs::rename(final_dir, old_dir, ec);
        if (ec) {
            cleanup();
            return fail("could not move the previous slot aside: " + ec.message());
        }
    }
    fs::rename(staging, final_dir, ec);
    if (ec) {
        const std::string move_err = ec.message();
        std::string rollback = "no previous slot was present";
        if (had_old) {
            std::error_code rec;
            fs::rename(old_dir, final_dir, rec);
            rollback = rec ? "restoring the previous slot failed: " + rec.message() : "the previous slot was restored";
        }
        cleanup();
        return fail("could not commit the new slot: " + move_err + " (" + rollback + ")");
    }
    if (had_old) {
        std::error_code rec;
        fs::remove_all(old_dir, rec);   // if this fails, the next recovery pass removes the backup beside the committed slot
        if (rec) NXLOG_W(kTag, "save-state slot %d committed, but the previous folder could not be removed: %s", slot, rec.message().c_str());
    }
    NXLOG_I(kTag, "save-state slot %d committed (%llu bytes state, %ux%u screenshot)", slot, static_cast<unsigned long long>(meta.state_bytes), png_w, png_h);
    return true;
}

bool recover_slots(const std::string& storage_dir, int count, int* changed, std::string* err) {
    if (changed) *changed = 0;
    if (count < 0 || count > kMaxSlotNumber) {
        if (err) *err = "invalid slot count";
        return false;
    }
    if (count > 0 && storage_dir.empty()) {
        if (err) *err = "storage folder is empty";
        return false;
    }
    int total = 0;
    for (int slot = 1; slot <= count; ++slot) {
        std::lock_guard<std::mutex> lock(slot_mutex(slot));
        std::string serr;
        if (!recover_slot_locked(storage_dir, slot, &total, &serr)) {
            if (changed) *changed = total;
            if (err) *err = "slot " + std::to_string(slot) + ": " + serr;
            return false;
        }
    }
    if (changed) *changed = total;
    return true;
}

}  // namespace nxrt::save_state
