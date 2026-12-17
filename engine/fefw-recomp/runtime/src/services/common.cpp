// SPDX-License-Identifier: GPL-3.0-or-later
// Shared pieces of the service library: registration, events, shared memory, the title profile and the host folders.
#define _SILENCE_CXX20_U8PATH_DEPRECATION_WARNING
#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <set>

#include "nxrt/config.h"
#include "nxrt/game.h"
#include "nxrt/ipc.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/memory.h"
#include "nxrt/services.h"
#include "services_internal.h"

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>   // LANGID and the language ids of host_language()
#endif

namespace nxrt::services {

namespace {
std::mutex g_mu;
std::set<std::string>& names() {
    static std::set<std::string> s;
    return s;
}
}  // namespace

void add(const std::string& name, ipc::ServiceFactory f) {
    {
        std::lock_guard<std::mutex> lk(g_mu);
        names().insert(name);
    }
    ipc::register_service(name, std::move(f));
}

std::shared_ptr<ipc::Service> make_iface(const char* name, const std::function<void(ipc::Service&)>& setup) {
    auto s = std::make_shared<ipc::Service>(name);
    setup(*s);
    return s;
}

void register_all() {
    register_fs();
    register_settings();
    register_time();
    register_power();
    register_logfault();
    register_am();
    register_acc();
    register_hid();
    register_pl();
    register_network();
    register_misc();
    register_audio();
    register_vi_nv();
}

void reset_all() {
    fs_reset();
    settings_reset();
    time_reset();
    power_reset();
    logfault_reset();
    am_reset();
    acc_reset();
    hid_reset();
    pl_reset();
    network_reset();
    misc_reset();
    audio_reset();
    vi_nv_reset();
    profile_reload();
}

std::vector<std::string> registered_names() {
    std::lock_guard<std::mutex> lk(g_mu);
    return std::vector<std::string>(names().begin(), names().end());
}

// ---- ServiceEvent --------------------------------------------------------------------------------------------------------------

ServiceEvent::ServiceEvent(bool signaled) : st_(std::make_shared<kernel::EventState>()) { st_->signaled = signaled; }

uint32_t ServiceEvent::new_handle() const {
    auto e = std::make_shared<kernel::KEvent>();
    e->state = st_;
    e->writable = false;
    return kernel::handle_add(std::move(e));
}

void ServiceEvent::signal() {
    st_->signaled = true;
    kernel::notify_waitable_changed();
}

void ServiceEvent::clear() { st_->signaled = false; }

bool ServiceEvent::signaled() const { return st_->signaled; }

// ---- ServiceSharedMemory ---------------------------------------------------------------------------------------------------------

ServiceSharedMemory::ServiceSharedMemory(uint64_t size, const char* name) {
    const uint64_t rounded = (size + mem::kPage - 1) & ~(mem::kPage - 1);
    const uint64_t host = mem::alloc_kernel(rounded);
    if (!host) {
        NXLOG_E("services", "shared memory '%s' (%llu bytes): kernel region exhausted", name, static_cast<unsigned long long>(size));
        return;
    }
    obj_ = std::make_shared<kernel::KSharedMemory>();
    obj_->size = rounded;
    obj_->host = host;
    obj_->name = name;
}

uint32_t ServiceSharedMemory::new_handle() const { return obj_ ? kernel::handle_add(obj_) : 0; }

void ServiceSharedMemory::with_host(const std::function<void(uint64_t host)>& fn) const {
    if (obj_) kernel::with_shared_memory_host(*obj_, fn);
}

// ---- title profile ---------------------------------------------------------------------------------------------------------------

namespace {

struct LangName {
    const char* name;
    Language lang;
    const char* code;
};
constexpr LangName kLangs[] = {
    {"Japanese", Language::Japanese, "ja"},
    {"AmericanEnglish", Language::AmericanEnglish, "en-US"},
    {"French", Language::French, "fr"},
    {"German", Language::German, "de"},
    {"Italian", Language::Italian, "it"},
    {"Spanish", Language::Spanish, "es"},
    {"Chinese", Language::Chinese, "zh-CN"},
    {"Korean", Language::Korean, "ko"},
    {"Dutch", Language::Dutch, "nl"},
    {"Portuguese", Language::Portuguese, "pt"},
    {"Russian", Language::Russian, "ru"},
    {"Taiwanese", Language::Taiwanese, "zh-TW"},
    {"BritishEnglish", Language::BritishEnglish, "en-GB"},
    {"CanadianFrench", Language::CanadianFrench, "fr-CA"},
    {"LatinAmericanSpanish", Language::LatinAmericanSpanish, "es-419"},
    {"SimplifiedChinese", Language::SimplifiedChinese, "zh-Hans"},
    {"TraditionalChinese", Language::TraditionalChinese, "zh-Hant"},
    {"BrazilianPortuguese", Language::BrazilianPortuguese, "pt-BR"},
};

std::string lower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}
std::string trim(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && std::isspace(static_cast<unsigned char>(s[a]))) a++;
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) b--;
    return s.substr(a, b - a);
}

bool parse_language(const std::string& s, Language& out) {
    const std::string l = lower(trim(s));
    for (const LangName& n : kLangs)
        if (lower(n.name) == l || lower(n.code) == l) {
            out = n.lang;
            return true;
        }
    return false;
}

int parse_region(const std::string& s, int def) {
    const std::string l = lower(trim(s));
    if (l.empty()) return def;
    if (std::isdigit(static_cast<unsigned char>(l[0]))) return static_cast<int>(std::strtol(l.c_str(), nullptr, 0));
    static const char* kNames[] = {"japan", "usa", "europe", "australia", "hongkongtaiwankorea", "china"};
    for (int i = 0; i < 6; ++i)
        if (l == kNames[i]) return i;
    if (l == "korea" || l == "taiwan" || l == "hongkong") return 4;
    if (l == "us") return 1;
    return def;
}

// The host's display language as the closest Switch language, or false when it uses one the Switch has none for.
#ifdef _WIN32
bool host_language(Language& out) {
    const LANGID id = GetUserDefaultUILanguage();
    const WORD sub = SUBLANGID(id);
    switch (PRIMARYLANGID(id)) {
    case LANG_JAPANESE: out = Language::Japanese; return true;
    case LANG_ENGLISH:
        out = (sub == SUBLANG_ENGLISH_US || sub == SUBLANG_ENGLISH_CAN) ? Language::AmericanEnglish : Language::BritishEnglish;
        return true;
    case LANG_FRENCH: out = sub == SUBLANG_FRENCH_CANADIAN ? Language::CanadianFrench : Language::French; return true;
    case LANG_GERMAN: out = Language::German; return true;
    case LANG_ITALIAN: out = Language::Italian; return true;
    case LANG_SPANISH:
        out = (sub == SUBLANG_SPANISH || sub == SUBLANG_SPANISH_MODERN) ? Language::Spanish : Language::LatinAmericanSpanish;
        return true;
    case LANG_KOREAN: out = Language::Korean; return true;
    case LANG_DUTCH: out = Language::Dutch; return true;
    case LANG_PORTUGUESE: out = sub == SUBLANG_PORTUGUESE_BRAZILIAN ? Language::BrazilianPortuguese : Language::Portuguese; return true;
    case LANG_RUSSIAN: out = Language::Russian; return true;
    case LANG_CHINESE:
        out = (sub == SUBLANG_CHINESE_TRADITIONAL || sub == SUBLANG_CHINESE_HONGKONG || sub == SUBLANG_CHINESE_MACAU)
                  ? Language::TraditionalChinese : Language::SimplifiedChinese;
        return true;
    default: return false;
    }
}
#else
bool host_language(Language& out) {
    // POSIX has no user-interface language call: the process locale decides (LC_ALL, then LC_MESSAGES, then LANG).
    // "C"/"POSIX" and an empty environment mean no language rather than English.
    const char* loc = std::getenv("LC_ALL");
    if (!loc || !*loc) loc = std::getenv("LC_MESSAGES");
    if (!loc || !*loc) loc = std::getenv("LANG");
    if (!loc || !*loc) return false;
    std::string l = lower(loc);
    if (const size_t dot = l.find('.'); dot != std::string::npos) l.resize(dot);   // en_US.UTF-8 -> en_US
    if (const size_t at = l.find('@'); at != std::string::npos) l.resize(at);      // sr_RS@latin -> sr_RS
    if (l == "c" || l == "posix") return false;
    const size_t us = l.find('_');
    const std::string lang = l.substr(0, us);
    const std::string terr = us == std::string::npos ? std::string() : l.substr(us + 1);
    if (lang == "ja") out = Language::Japanese;
    else if (lang == "en") out = (terr == "us" || terr == "ca") ? Language::AmericanEnglish : Language::BritishEnglish;
    else if (lang == "fr") out = terr == "ca" ? Language::CanadianFrench : Language::French;
    else if (lang == "de") out = Language::German;
    else if (lang == "it") out = Language::Italian;
    else if (lang == "es") out = (terr.empty() || terr == "es") ? Language::Spanish : Language::LatinAmericanSpanish;
    else if (lang == "ko") out = Language::Korean;
    else if (lang == "nl") out = Language::Dutch;
    else if (lang == "pt") out = terr == "br" ? Language::BrazilianPortuguese : Language::Portuguese;
    else if (lang == "ru") out = Language::Russian;
    else if (lang == "zh") out = (terr == "tw" || terr == "hk" || terr == "mo") ? Language::TraditionalChinese : Language::SimplifiedChinese;
    else return false;
    return true;
}
#endif

// A language the title supports: the wanted one, else its nearest sibling the title has (British for American English and so on), else
// false.
bool supported_or_sibling(Language want, uint32_t mask, Language& out) {
    auto has = [mask](Language l) { return (mask >> static_cast<uint32_t>(l)) & 1u; };
    if (has(want)) return out = want, true;
    Language alt;
    switch (want) {
    case Language::AmericanEnglish: alt = Language::BritishEnglish; break;
    case Language::BritishEnglish: alt = Language::AmericanEnglish; break;
    case Language::French: alt = Language::CanadianFrench; break;
    case Language::CanadianFrench: alt = Language::French; break;
    case Language::Spanish: alt = Language::LatinAmericanSpanish; break;
    case Language::LatinAmericanSpanish: alt = Language::Spanish; break;
    case Language::Portuguese: alt = Language::BrazilianPortuguese; break;
    case Language::BrazilianPortuguese: alt = Language::Portuguese; break;
    case Language::SimplifiedChinese: alt = Language::Chinese; break;
    case Language::Chinese: alt = Language::SimplifiedChinese; break;
    case Language::TraditionalChinese: alt = Language::Taiwanese; break;
    case Language::Taiwanese: alt = Language::TraditionalChinese; break;
    default: return false;
    }
    if (has(alt)) return out = alt, true;
    return false;
}

// The player's pick in the play-mode settings file ([tweaks] language of controls.ini, set from the launcher), or "" when there is none. Read
// here with the plain ini reader so the language is known before the play-mode settings are loaded.
std::string controls_language() {
    const std::string rel = config_get_str("play", "controls", "controls.ini");
    std::error_code ec;
    const std::filesystem::path path = std::filesystem::absolute(rel, ec);
    if (ec) return {};
    std::ifstream f(path);
    if (!f) return {};
    // The ini reader the Windows build used is GetPrivateProfileStringA; this is the same [tweaks] language lookup without Win32.
    std::string line, section;
    while (std::getline(f, line)) {
        line = trim(line);
        if (line.empty() || line[0] == ';' || line[0] == '#') continue;
        if (line.front() == '[' && line.back() == ']') {
            section = lower(trim(line.substr(1, line.size() - 2)));
            continue;
        }
        const size_t eq = line.find('=');
        if (eq == std::string::npos) continue;
        if (section == "tweaks" && lower(trim(line.substr(0, eq))) == "language") return trim(line.substr(eq + 1));
    }
    return {};
}

uint32_t parse_language_mask(const std::string& s, uint32_t def) {
    const std::string t = trim(s);
    if (t.empty()) return def;
    if (std::isdigit(static_cast<unsigned char>(t[0]))) return static_cast<uint32_t>(std::strtoul(t.c_str(), nullptr, 0));
    uint32_t m = 0;
    size_t pos = 0;
    while (pos <= t.size()) {
        size_t comma = t.find(',', pos);
        if (comma == std::string::npos) comma = t.size();
        Language l;
        if (parse_language(t.substr(pos, comma - pos), l)) m |= 1u << static_cast<uint32_t>(l);
        pos = comma + 1;
    }
    return m ? m : def;
}

bool parse_uid(const std::string& s, uint64_t& hi, uint64_t& lo) {
    std::string h;
    for (char c : s)
        if (std::isxdigit(static_cast<unsigned char>(c))) h += c;
    if (h.size() != 32) return false;
    hi = std::strtoull(h.substr(0, 16).c_str(), nullptr, 16);
    lo = std::strtoull(h.substr(16).c_str(), nullptr, 16);
    return true;
}

// The defaults before the ini: the registered game's own facts (nxrt/game.h, Info::title_defaults), else the neutral ones of the struct.
TitleProfile game_defaults() {
    TitleProfile p;
    if (const game::Info* g = game::current(); g && g->title_defaults) g->title_defaults(p);
    if (p.supported_languages == 0) p.supported_languages = 1u << static_cast<uint32_t>(Language::AmericanEnglish);
    return p;
}

TitleProfile load_profile() {
    TitleProfile p = game_defaults();
    const uint64_t game_owner = p.save_data_owner_id;      // 0: the save data owner is the program id
    p.program_id = static_cast<uint64_t>(config_get_int("title", "program_id", static_cast<int64_t>(p.program_id)));
    // [process] program_id (kernel GetInfo ProgramId) overrides when it is set explicitly.
    if (config_has("process", "program_id")) p.program_id = static_cast<uint64_t>(config_get_int("process", "program_id", 0));
    p.name = config_get_str("title", "name", p.name.c_str());
    p.display_version = config_get_str("title", "display_version", p.display_version.c_str());
    p.supported_languages = parse_language_mask(config_get_str("title", "supported_languages", ""), p.supported_languages);
    p.save_data_owner_id = static_cast<uint64_t>(config_get_int("title", "save_owner_id", static_cast<int64_t>(game_owner ? game_owner : p.program_id)));
    p.account_save_size = static_cast<uint64_t>(config_get_int("title", "account_save_size", static_cast<int64_t>(p.account_save_size)));
    p.account_save_journal = static_cast<uint64_t>(config_get_int("title", "account_save_journal", static_cast<int64_t>(p.account_save_journal)));
    p.device_save_size = static_cast<uint64_t>(config_get_int("title", "device_save_size", static_cast<int64_t>(p.device_save_size)));
    p.device_save_journal = static_cast<uint64_t>(config_get_int("title", "device_save_journal", static_cast<int64_t>(p.device_save_journal)));
    p.cache_save_size = static_cast<uint64_t>(config_get_int("title", "cache_save_size", static_cast<int64_t>(p.cache_save_size)));
    p.cache_save_journal = static_cast<uint64_t>(config_get_int("title", "cache_save_journal", static_cast<int64_t>(p.cache_save_journal)));
    p.main_thread_stack = static_cast<uint64_t>(config_get_int("title", "main_thread_stack", static_cast<int64_t>(p.main_thread_stack)));
    p.main_thread_priority = static_cast<int>(config_get_int("title", "main_thread_priority", p.main_thread_priority));
    p.main_thread_core = static_cast<int>(config_get_int("title", "main_thread_core", p.main_thread_core));
    p.system_resource_size = static_cast<uint64_t>(config_get_int("title", "system_resource_size", static_cast<int64_t>(p.system_resource_size)));

    // Language: [system] language of the game ini, else the player's pick in controls.ini, else the Windows display language; "auto" or empty
    // passes to the next. A language the title lacks falls to its nearest sibling, else American English.
    {
        std::string from = "[system] language";
        std::string want = trim(config_get_str("system", "language", ""));
        if (want.empty() || lower(want) == "auto") want = controls_language(), from = "controls.ini [tweaks] language";
        Language l = Language::AmericanEnglish, pick;
        bool named = !want.empty() && lower(want) != "auto" && parse_language(want, l);
        if (!named) from = host_language(l) ? "host display language" : "default";
        if (supported_or_sibling(l, p.supported_languages, pick)) p.language = pick;
        else p.language = Language::AmericanEnglish;
        if (!named && !want.empty() && lower(want) != "auto") NXLOG_W("services", "language '%s' is not a language name; using %s", want.c_str(), from.c_str());
        NXLOG_I("services", "language %s (from %s)", language_code(p.language), from.c_str());
    }
    p.region = parse_region(config_get_str("system", "region", ""), p.region);
    p.firmware = config_get_str("system", "firmware", p.firmware.c_str());
    p.device_nickname = config_get_str("system", "nickname", p.device_nickname.c_str());
    p.docked = lower(config_get_str("am", "operation_mode", "docked")) != "handheld";
    p.user_nickname = config_get_str("account", "nickname", p.user_nickname.c_str());
    uint64_t hi, lo;
    if (parse_uid(config_get_str("account", "uid", ""), hi, lo)) {
        p.user_uid_hi = hi;
        p.user_uid_lo = lo;
    }
    return p;
}

std::mutex g_prof_mu;
TitleProfile g_prof;
bool g_prof_loaded = false;

}  // namespace

const TitleProfile& profile() {
    std::lock_guard<std::mutex> lk(g_prof_mu);
    if (!g_prof_loaded) {
        g_prof = load_profile();
        g_prof_loaded = true;
    }
    return g_prof;
}

uint64_t program_id_now() {
    if (config_has("process", "program_id")) return static_cast<uint64_t>(config_get_int("process", "program_id", 0));
    return static_cast<uint64_t>(config_get_int("title", "program_id", static_cast<int64_t>(game_defaults().program_id)));
}

void profile_reload() {
    std::lock_guard<std::mutex> lk(g_prof_mu);
    g_prof = load_profile();
    g_prof_loaded = true;
}

const char* language_code(Language l) {
    for (const LangName& n : kLangs)
        if (n.lang == l) return n.code;
    return "en-US";
}

uint64_t language_code_u64(Language l) {
    const char* c = language_code(l);
    uint64_t v = 0;
    for (size_t i = 0; i < 8 && c[i]; ++i) v |= static_cast<uint64_t>(static_cast<uint8_t>(c[i])) << (8 * i);
    return v;
}

std::string romfs_dir() { return config_get_str("fs", "romfs", "game/romfs"); }

std::string save_dir() {
    std::string d = config_get_str("fs", "save_dir", "");
    if (!d.empty()) {
        // Ensure the configured save directory exists; log if we create it.
        std::error_code ec;
        if (!std::filesystem::exists(std::filesystem::u8path(d), ec)) {
            std::filesystem::create_directories(std::filesystem::u8path(d), ec);
            if (!ec) {
                NXLOG_I("fs", "save directory created at '%s'", d.c_str());
            }
        }
        return d;
    }
    const char* appdata = std::getenv("APPDATA");
    const char* folder = game::info().save_folder;
    std::string fallback = std::string(appdata && *appdata ? appdata : ".") + "\\" + (folder && *folder ? folder : "nxrt") + "\\save";
    // Ensure the fallback save directory exists; log if we create it.
    std::error_code ec;
    if (!std::filesystem::exists(std::filesystem::u8path(fallback), ec)) {
        std::filesystem::create_directories(std::filesystem::u8path(fallback), ec);
        if (!ec) {
            NXLOG_I("fs", "save directory created at '%s' (fallback)", fallback.c_str());
        }
    }
    return fallback;
}

std::string mods_dir() { return config_get_str("fs", "mods", "mods"); }

namespace {
std::string u8str(const std::filesystem::path& p) {
    const std::u8string u = p.u8string();
    return std::string(reinterpret_cast<const char*>(u.data()), u.size());
}
bool is_hex_id(const std::string& s) {
    return s.size() == 16 && std::all_of(s.begin(), s.end(), [](unsigned char c) { return std::isxdigit(c) != 0; });
}
bool has_so_file(const std::filesystem::path& dir) {
    namespace stdfs = std::filesystem;
    std::error_code ec;
    if (!stdfs::is_directory(dir, ec)) return false;
    for (const stdfs::directory_entry& e : stdfs::directory_iterator(dir, ec)) {
        if (!e.is_regular_file(ec)) continue;
        std::string ext = e.path().extension().string();
        std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        if (ext != ".so") continue;
        // A game data folder named lib/ can hold a shared library too. Only a
        // library that carries the mod entry point makes the folder a code mod.
        std::ifstream in(e.path(), std::ios::binary);
        if (!in) continue;
        std::string bytes(8 * 1024 * 1024, '\0');
        in.read(bytes.data(), static_cast<std::streamsize>(bytes.size()));
        bytes.resize(static_cast<size_t>(in.gcount()));
        if (bytes.find("nxmod_init") != std::string::npos) return true;
    }
    return false;
}
void find_mods(const std::filesystem::path& dir, const std::string& name, int depth, std::vector<RomfsMod>& out) {
    namespace stdfs = std::filesystem;
    std::error_code ec;
    const bool romfs = stdfs::is_directory(dir / "romfs", ec), exefs = stdfs::is_directory(dir / "exefs", ec);
    const bool lib = has_so_file(dir / "lib");
    if (depth > 0 && (romfs || exefs || lib)) {
        RomfsMod m;
        m.name = name;
        m.romfs = romfs ? u8str(dir / "romfs") : std::string();
        m.has_exefs = exefs;
        m.exefs = exefs ? u8str(dir / "exefs") : std::string();
        m.has_lib = lib;
        m.lib = lib ? u8str(dir / "lib") : std::string();
        out.push_back(std::move(m));
        return;
    }
    if (depth >= 4) return;
    for (const stdfs::directory_entry& e : stdfs::directory_iterator(dir, ec)) {
        if (!e.is_directory(ec)) continue;
        const std::string sub = u8str(e.path().filename());
        if (sub.empty() || sub[0] == '-' || sub[0] == '_' || sub[0] == '.') {
            if (!sub.empty() && sub[0] != '.') NXLOG_I("mods", "%s%s%s is off (its name starts with %c)", name.c_str(), name.empty() ? "" : "/", sub.c_str(), sub[0]);
            continue;
        }
        if (is_hex_id(sub) && std::strtoull(sub.c_str(), nullptr, 16) != profile().program_id) continue;   // another title's mods
        find_mods(e.path(), name.empty() ? sub : name + "/" + sub, depth + 1, out);
    }
}
}  // namespace

std::vector<RomfsMod> installed_mods() {
    std::vector<RomfsMod> out;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::u8path(mods_dir());
    if (mods_dir().empty()) return out;
    if (!std::filesystem::is_directory(root, ec)) {
        // Name the folder even when it is absent: "no mods loaded" in a report should say where the engine looked (#39).
        const std::filesystem::path abs = std::filesystem::absolute(root, ec);
        NXLOG_W("mods", "mods folder %s does not exist", u8str(ec ? root : abs).c_str());
        return out;
    }
    try {
        find_mods(root, "", 0, out);
    } catch (const std::exception& e) {   // the iterators' increment throws on an I/O error despite ec; boot must not end over the mods folder
        NXLOG_W("mods", "reading %s stopped: %s", mods_dir().c_str(), e.what());
    }
    const std::filesystem::path abs = std::filesystem::absolute(root, ec);
    NXLOG_I("mods", "mods folder %s: %zu installed", u8str(ec ? root : abs).c_str(), out.size());
    std::sort(out.begin(), out.end(), [](const RomfsMod& a, const RomfsMod& b) {   // case-insensitive, like _stricmp
        return std::lexicographical_compare(a.name.begin(), a.name.end(), b.name.begin(), b.name.end(),
                                            [](unsigned char x, unsigned char y) { return std::tolower(x) < std::tolower(y); });
    });
    return out;
}

namespace {
void find_all_mods(const std::filesystem::path& dir, const std::string& name, int depth, std::vector<RomfsMod>& out) {
    namespace stdfs = std::filesystem;
    std::error_code ec;
    if (depth >= 4) return;
    for (const stdfs::directory_entry& e : stdfs::directory_iterator(dir, ec)) {
        if (!e.is_directory(ec)) continue;
        const std::string sub = u8str(e.path().filename());
        if (sub.empty() || sub[0] == '.') continue;
        const bool off = sub[0] == '-' || sub[0] == '_';
        if (!off && is_hex_id(sub) && std::strtoull(sub.c_str(), nullptr, 16) != profile().program_id) continue;   // another title's mods
        const stdfs::path own = e.path();
        const bool romfs = stdfs::is_directory(own / "romfs", ec), exefs = stdfs::is_directory(own / "exefs", ec);
        const bool lib = has_so_file(own / "lib");
        const std::string rel = name.empty() ? sub : name + "/" + sub;
        if (romfs || exefs || lib) {
            RomfsMod m;
            m.name = rel;
            m.folder = rel;
            m.enabled = !off;
            if (!off) {   // a disabled folder is never opened: its content is not this run's
                m.romfs = romfs ? u8str(own / "romfs") : std::string();
                m.has_exefs = exefs;
                m.exefs = exefs ? u8str(own / "exefs") : std::string();
                m.has_lib = lib;
                m.lib = lib ? u8str(own / "lib") : std::string();
            }
            out.push_back(m);
            if (off) continue;   // everything below a disabled folder is off with it
        }
        find_all_mods(own, rel, depth + 1, out);
    }
}
}  // namespace

std::vector<RomfsMod> all_mods() {
    std::vector<RomfsMod> out;
    std::error_code ec;
    const std::filesystem::path root = std::filesystem::u8path(mods_dir());
    if (mods_dir().empty() || !std::filesystem::is_directory(root, ec)) return out;
    try {
        find_all_mods(root, "", 0, out);
    } catch (const std::exception& e) {
        NXLOG_W("mods", "reading %s stopped: %s", mods_dir().c_str(), e.what());
    }
    std::sort(out.begin(), out.end(), [](const RomfsMod& a, const RomfsMod& b) {
        return std::lexicographical_compare(a.name.begin(), a.name.end(), b.name.begin(), b.name.end(),
                                            [](unsigned char x, unsigned char y) { return std::tolower(x) < std::tolower(y); });
    });
    return out;
}

bool set_mod_enabled(const std::string& folder, bool on, std::string* err) {
    namespace stdfs = std::filesystem;
    std::error_code ec;
    const stdfs::path root = stdfs::u8path(mods_dir());
    const stdfs::path p = root / stdfs::u8path(folder);
    if (!stdfs::is_directory(p, ec)) {
        if (err) *err = "the mod's folder is not there any more; look for mods again";
        return false;
    }
    const std::string leaf = u8str(p.filename());
    const bool off = !leaf.empty() && (leaf[0] == '-' || leaf[0] == '_');
    if (off == !on) return true;   // already in the wanted state
    if (on && leaf.size() < 2) {
        if (err) *err = "the folder name has no name after the prefix to restore";
        return false;
    }
    const stdfs::path q = p.parent_path() / stdfs::u8path(on ? leaf.substr(1) : "-" + leaf);
    if (stdfs::exists(q, ec)) {
        if (err) *err = "a folder with the other name already exists beside this one";
        return false;
    }
    stdfs::rename(p, q, ec);
    if (ec) {
        if (err) *err = "the folder could not be renamed: " + ec.message() + " (a code mod's DLL may be locked by the running game)";
        return false;
    }
    NXLOG_I("mods", "%s is now %s; it applies at the next start", folder.c_str(), on ? "on" : "off");
    return true;
}

std::string aoc_dir() { return config_get_str("aoc", "dir", "game/dlc"); }

std::vector<AddOnContent> installed_aoc() {
    namespace stdfs = std::filesystem;
    std::vector<AddOnContent> out;
    const uint64_t base = profile().program_id + 0x1000ull;
    // `[aoc] exclude`: comma/semicolon/whitespace-separated add-on ids the
    // launcher switched off. Their files stay in place but aoc:u and
    // OpenDataStorageByDataId ignore them.
    std::set<uint64_t> excluded;
    const std::string exclude_list = config_get_str("aoc", "exclude", "");
    for (size_t pos = 0; pos < exclude_list.size();) {
        const size_t end = std::min(exclude_list.find_first_of(",; \t\r\n", pos), exclude_list.size());
        const std::string token = exclude_list.substr(pos, end - pos);
        if (!token.empty()) {
            char* tail = nullptr;
            const unsigned long long value = std::strtoull(token.c_str(), &tail, 16);
            if (tail && *tail == '\0') excluded.insert(static_cast<uint64_t>(value));
        }
        pos = end + 1;
    }
    std::error_code ec;
    const stdfs::path root = stdfs::u8path(aoc_dir());
    if (!stdfs::is_directory(root, ec)) return out;
    try {
        for (const stdfs::directory_entry& e : stdfs::directory_iterator(root, ec)) {
            if (!e.is_directory(ec)) continue;
            const std::string name = u8str(e.path().filename());   // .string() throws on a name the code page cannot hold
            if (name.size() != 16 || !std::all_of(name.begin(), name.end(), [](unsigned char c) { return std::isxdigit(c) != 0; })) continue;
            const uint64_t id = std::strtoull(name.c_str(), nullptr, 16);
            if ((id & ~0xFFFull) != base || (id & 0xFFFull) == 0) continue;
            if (excluded.count(id) != 0) continue;
            stdfs::path rom = e.path() / "romfs";
            if (!stdfs::is_directory(rom, ec)) {
                // one level down: "<id>/<n>/romfs", the highest numbered folder that has a romfs/
                rom.clear();
                long best = -1;
                for (const stdfs::directory_entry& sub : stdfs::directory_iterator(e.path(), ec)) {
                    const std::string sn = u8str(sub.path().filename());
                    if (sn.empty() || !std::all_of(sn.begin(), sn.end(), [](unsigned char c) { return std::isdigit(c) != 0; })) continue;
                    const long n = std::strtol(sn.c_str(), nullptr, 10);
                    if (n > best && stdfs::is_directory(sub.path() / "romfs", ec)) {
                        best = n;
                        rom = sub.path() / "romfs";
                    }
                }
                if (rom.empty()) continue;
            }
            const std::u8string u = rom.u8string();
            out.push_back({id, static_cast<uint32_t>(id & 0xFFFull), std::string(reinterpret_cast<const char*>(u.data()), u.size())});
        }
    } catch (const std::exception& e) {   // the iterators' increment throws on an I/O error despite ec; boot must not end over game/dlc
        NXLOG_W("aoc", "reading %s stopped: %s", aoc_dir().c_str(), e.what());
    }
    std::sort(out.begin(), out.end(), [](const AddOnContent& a, const AddOnContent& b) { return a.index < b.index; });
    return out;
}

}  // namespace nxrt::services

namespace nxrt {

std::string mods_root() {
    const std::string dir = services::mods_dir();
    return dir.empty() ? "mods" : dir;
}

std::vector<InstalledMod> installed_mods() { return services::installed_mods(); }

std::vector<InstalledMod> all_mods() { return services::all_mods(); }

bool set_mod_enabled(const std::string& folder, bool on, std::string* err) { return services::set_mod_enabled(folder, on, err); }

}  // namespace nxrt
