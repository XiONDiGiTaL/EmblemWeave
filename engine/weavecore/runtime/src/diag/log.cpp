// SPDX-License-Identifier: GPL-3.0-or-later
#include "nxrt/log.h"

#include "nxrt/config.h"

#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#endif

#include "nxrt/platform.h"

#include <atomic>
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>

namespace nxrt {
namespace {

constexpr size_t kMaxMessage = 2000;     // longer messages are cut to this many bytes and get "..."
constexpr size_t kFormatBuffer = 4096;   // vsnprintf target; anything longer is cut anyway
constexpr unsigned kFlushEvery = 100;    // lines between flushes for Info and below
constexpr char kLevelLetters[] = "EWIDT";
constexpr int kLevelCount = 5;

// One lock (g_mu) guards the file, counters, sink and time base. g_level and g_inited are atomics so the
// level check on the hot path takes no lock. Config is read only before g_mu is taken (see resolve()).
std::recursive_mutex g_mu;   // recursive so a sink that logs does not deadlock
std::atomic<int> g_level{static_cast<int>(LogLevel::Info)};
std::atomic<bool> g_inited{false};
std::FILE* g_file = nullptr;
std::string g_path;          // path of the open file; empty when none
LogSink g_sink = nullptr;
void* g_sink_user = nullptr;
bool g_to_stderr = true;
bool g_stderr_all = false;
uint64_t g_counts[kLevelCount] = {};
unsigned g_since_flush = 0;
int64_t g_t0 = 0;           // platform::now_ns() at log_init
uint64_t g_bytes = 0;       // bytes written to the active file (CRLF counted conservatively)
uint64_t g_max_bytes = 0;   // 0 = no size rotation
int g_backups = 0;          // numbered files kept by size rotation

thread_local char t_name[64] = {};

struct Resolved {
    std::string path;
    LogLevel level;
    bool to_stderr;
    bool stderr_all;
    bool keep_previous;
    int max_mb;
    int backups;
};

// Final settings: env > [log] config keys > options. Reads config, so it must be called without g_mu held.
Resolved resolve(const LogOptions& opt) {
    Resolved r{};
    r.path = opt.path ? opt.path : "weavecore.log";
    r.level = opt.level;
    r.to_stderr = opt.to_stderr;
    r.stderr_all = opt.stderr_all;
    r.keep_previous = opt.keep_previous;
    r.max_mb = std::clamp(opt.max_mb, 0, 1048576);
    r.backups = std::clamp(opt.backups, 0, 32);
    if (const char* e = std::getenv("NXRT_LOG"); e && *e) {
        r.path = e;
    } else if (config_has("log", "path")) {
        r.path = config_get_str("log", "path");
    }
    if (const char* e = std::getenv("NXRT_LOG_LEVEL"); e && *e) {
        r.level = log_parse_level(e, r.level);
    } else if (config_has("log", "level")) {
        std::string lv = config_get_str("log", "level");
        r.level = log_parse_level(lv.c_str(), r.level);
    }
    // max_mb/backups have no direct getenv branch: config_get_int already applies NXRT_LOG_MAX_MB / NXRT_LOG_BACKUPS.
    r.max_mb = static_cast<int>(std::clamp<int64_t>(config_get_int("log", "max_mb", r.max_mb), 0, 1048576));
    r.backups = static_cast<int>(std::clamp<int64_t>(config_get_int("log", "backups", r.backups), 0, 32));
    return r;
}

// Moves an existing file to <path>.prev, replacing any older .prev.
void rotate_previous(const std::string& path) {
    std::FILE* old = std::fopen(path.c_str(), "rb");
    if (!old) return;
    std::fclose(old);
    std::string prev = path + ".prev";
    std::remove(prev.c_str());
    std::rename(path.c_str(), prev.c_str());
}

std::string backup_path(const std::string& path, int index) {
    return path + "." + std::to_string(index);
}

// Bounded size rotation: <path> -> <path>.1 -> ... -> <path>.N. A .prev left by keep_previous is outside this chain (it is
// the log from the previous start, so it is kept even when the current run rotates many times).
void rotate_size(const std::string& path, int backups) {
    if (backups <= 0) {
        std::remove(path.c_str());
        return;
    }
    std::remove(backup_path(path, backups).c_str());
    for (int i = backups - 1; i >= 1; --i) {
        const std::string from = backup_path(path, i);
        const std::string to = backup_path(path, i + 1);
        std::remove(to.c_str());
        std::rename(from.c_str(), to.c_str());  // absent files are fine
    }
    std::remove(backup_path(path, 1).c_str());
    std::rename(path.c_str(), backup_path(path, 1).c_str());
}

// Applies resolved settings: closes the old file, resets counters, opens the new file.
void apply(const Resolved& r, bool only_if_uninit) {
    std::lock_guard<std::recursive_mutex> g(g_mu);
    if (only_if_uninit && g_inited.load(std::memory_order_acquire)) return;
    if (g_file) {
        std::fclose(g_file);
        g_file = nullptr;
    }
    g_path.clear();
    g_level.store(static_cast<int>(r.level), std::memory_order_relaxed);
    g_to_stderr = r.to_stderr;
    g_stderr_all = r.stderr_all;
    std::memset(g_counts, 0, sizeof g_counts);
    g_since_flush = 0;
    g_bytes = 0;
    g_max_bytes = static_cast<uint64_t>(r.max_mb) * 1024ull * 1024ull;
    g_backups = r.backups;

    g_t0 = platform::now_ns();

    if (!r.path.empty()) {
        if (r.keep_previous) rotate_previous(r.path);
        if (std::FILE* f = std::fopen(r.path.c_str(), "w")) {
            g_file = f;
            g_path = r.path;
        } else {
            std::fprintf(stderr, "nxrt: cannot open log file '%s'\n", r.path.c_str());
        }
    }
    g_inited.store(true, std::memory_order_release);
}

double seconds_since_init_locked() {
    return static_cast<double>(platform::now_ns() - g_t0) * 1e-9;
}

}  // namespace

void log_init(const LogOptions& opt) {
    Resolved r = resolve(opt);  // config reads happen before the log lock is taken
    apply(r, false);
}

void log_shutdown() {
    std::lock_guard<std::recursive_mutex> g(g_mu);
    if (g_file) {
        std::fflush(g_file);
        std::fclose(g_file);
        g_file = nullptr;
    }
    g_path.clear();
    g_bytes = 0;
    // g_inited stays set: later logf calls do not re-open anything until log_init is called again.
}

void log_flush() {
    std::lock_guard<std::recursive_mutex> g(g_mu);
    if (g_file) std::fflush(g_file);
}

void log_set_level(LogLevel l) { g_level.store(static_cast<int>(l), std::memory_order_relaxed); }

LogLevel log_level() { return static_cast<LogLevel>(g_level.load(std::memory_order_relaxed)); }

bool log_enabled(LogLevel l) { return static_cast<int>(l) <= g_level.load(std::memory_order_relaxed); }

const char* log_path() {
    std::lock_guard<std::recursive_mutex> g(g_mu);
    return g_path.c_str();  // valid until the next log_init or log_shutdown
}

void log_set_thread_name(const char* name) {
    std::snprintf(t_name, sizeof t_name, "%s", name ? name : "");
#ifdef _WIN32
    // Also the Windows thread description, so the [diag] budget thread table and external profilers see the runtime's worker names.
    using SetDescFn = HRESULT(WINAPI*)(HANDLE, PCWSTR);
    static const SetDescFn set_desc = reinterpret_cast<SetDescFn>(
        reinterpret_cast<void*>(GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "SetThreadDescription")));
    if (set_desc && t_name[0]) {
        wchar_t w[sizeof t_name];
        size_t i = 0;
        for (; t_name[i] && i + 1 < sizeof t_name; ++i) w[i] = static_cast<wchar_t>(static_cast<unsigned char>(t_name[i]));
        w[i] = 0;
        set_desc(GetCurrentThread(), w);
    }
#else
    // The same name in the kernel's comm field, which top/htop and debuggers show (Linux keeps 15 characters).
    if (t_name[0]) pthread_setname_np(pthread_self(), t_name);
#endif
}

const char* log_thread_name() { return t_name; }

static std::string trimmed_lower(const char* s) {
    std::string v = s;
    size_t b = v.find_first_not_of(" \t\r\n");
    size_t e = v.find_last_not_of(" \t\r\n");
    v = (b == std::string::npos) ? std::string() : v.substr(b, e - b + 1);
    for (char& c : v)
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    return v;
}

LogLevel log_parse_level(const char* s, LogLevel fallback) {
    if (!s) return fallback;
    std::string v = trimmed_lower(s);
    if (v == "error") return LogLevel::Error;
    if (v == "warn") return LogLevel::Warn;
    if (v == "info") return LogLevel::Info;
    if (v == "debug") return LogLevel::Debug;
    if (v == "trace") return LogLevel::Trace;
    if (v.size() == 1 && v[0] >= '0' && v[0] <= '4') return static_cast<LogLevel>(v[0] - '0');
    return fallback;
}

const char* log_level_name(LogLevel l) {
    switch (l) {
        case LogLevel::Error: return "error";
        case LogLevel::Warn: return "warn";
        case LogLevel::Info: return "info";
        case LogLevel::Debug: return "debug";
        case LogLevel::Trace: return "trace";
    }
    return "?";
}

uint64_t log_count(LogLevel l) {
    int i = static_cast<int>(l);
    if (i < 0 || i >= kLevelCount) return 0;
    std::lock_guard<std::recursive_mutex> g(g_mu);
    return g_counts[i];
}

void log_set_sink(LogSink sink, void* user) {
    std::lock_guard<std::recursive_mutex> g(g_mu);
    g_sink = sink;
    g_sink_user = user;
}

void logv(LogLevel l, const char* tag, const char* fmt, va_list ap) {
    if (!g_inited.load(std::memory_order_acquire)) {
        Resolved r = resolve(LogOptions{});  // first use: defaults, plus env and config
        apply(r, true);
    }
    const int li = static_cast<int>(l);
    if (li < 0 || li >= kLevelCount) return;
    if (li > g_level.load(std::memory_order_relaxed)) return;  // filtered: not counted, not written

    char body[kFormatBuffer];
    body[0] = '\0';
    std::vsnprintf(body, sizeof body, fmt ? fmt : "", ap);
    std::string msg = body;
    for (char& c : msg)
        if (c == '\n' || c == '\r') c = ' ';
    if (msg.size() > kMaxMessage) {
        size_t cut = kMaxMessage;
        while (cut > 0 && (static_cast<unsigned char>(msg[cut]) & 0xC0) == 0x80) --cut;  // do not split UTF-8
        msg.resize(cut);
        msg += "...";
    }

    std::lock_guard<std::recursive_mutex> g(g_mu);
    char prefix[256];
    std::snprintf(prefix, sizeof prefix, "[%10.6f %c t%lu %s] ", seconds_since_init_locked(), kLevelLetters[li],
                  static_cast<unsigned long>(platform::thread_id()), t_name[0] ? t_name : "-");
    std::string line = prefix;
    line += tag ? tag : "";
    line += ": ";
    line += msg;

    g_counts[li]++;
    // The line is written as text mode, so Windows turns the newline into CRLF. Counting two bytes everywhere is a small
    // over-estimate on POSIX and keeps the file under the configured limit in both builds.
    const uint64_t line_bytes = line.size() + 2;
    if (g_file && g_max_bytes && g_bytes && g_bytes + line_bytes > g_max_bytes) {
        std::fflush(g_file);
        std::fclose(g_file);
        g_file = nullptr;
        rotate_size(g_path, g_backups);
        if (std::FILE* f = std::fopen(g_path.c_str(), "w")) {
            g_file = f;
            g_bytes = 0;
        } else {
            std::fprintf(stderr, "nxrt: cannot reopen log file '%s' after rotation\n", g_path.c_str());
        }
    }
    if (g_file) {
        std::fwrite(line.data(), 1, line.size(), g_file);
        std::fputc('\n', g_file);
        g_bytes += line_bytes;
        if (li <= static_cast<int>(LogLevel::Warn) || ++g_since_flush >= kFlushEvery) {
            std::fflush(g_file);
            g_since_flush = 0;
        }
    }
    if (g_to_stderr && (g_stderr_all || li <= static_cast<int>(LogLevel::Warn))) {
        std::fprintf(stderr, "%s\n", line.c_str());
    }
    if (g_sink) g_sink(l, line.c_str(), g_sink_user);
}

void logf(LogLevel l, const char* tag, const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    logv(l, tag, fmt, ap);
    va_end(ap);
}

void log_errorf(LogLevel l, const char* tag, const char* domain, uint32_t code, const char* fmt, ...) {
    char body[kFormatBuffer];
    body[0] = '\0';
    if (fmt) {
        va_list ap;
        va_start(ap, fmt);
        std::vsnprintf(body, sizeof body, fmt, ap);
        va_end(ap);
    }

    std::string safe_domain;
    for (const char* p = domain ? domain : "unknown"; *p && safe_domain.size() < 24; ++p) {
        const unsigned char c = static_cast<unsigned char>(*p);
        if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_' || c == '.' || c == '-') {
            safe_domain.push_back(static_cast<char>(c));
        } else if (c >= 'A' && c <= 'Z') {
            safe_domain.push_back(static_cast<char>(c - 'A' + 'a'));
        } else {
            safe_domain.push_back('_');
        }
    }
    if (safe_domain.empty()) safe_domain = "unknown";

    char code_text[16];
    std::snprintf(code_text, sizeof code_text, "0x%08X", code);
    const std::string field = " error=" + safe_domain + ":" + code_text;
    std::string message = body;
    // Keep the structured field even when the message itself has to be cut.
    if (message.size() + field.size() > kMaxMessage) {
        const size_t room = field.size() < kMaxMessage ? kMaxMessage - field.size() : 0;
        message.resize(std::min(message.size(), room));
    }
    message += field;
    logf(l, tag, "%s", message.c_str());
}

}  // namespace nxrt
