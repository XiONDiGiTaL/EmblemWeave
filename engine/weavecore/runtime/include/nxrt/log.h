// SPDX-License-Identifier: GPL-3.0-or-later
// Leveled logging to a file (and optionally stderr). Thread safe; never allocates unbounded memory.
// Line format:  [  12.345678 I t1234 name] tag: message
//   seconds since log_init, level letter (E W I D T), host thread id, guest/host thread name (log_set_thread_name).
#pragma once
#include <cstdarg>
#include <cstdint>

namespace nxrt {

enum class LogLevel : int { Error = 0, Warn = 1, Info = 2, Debug = 3, Trace = 4 };

struct LogOptions {
    const char* path = nullptr;      // null: "weavecore.log" in the current directory ("" = no file)
    LogLevel level = LogLevel::Info;
    bool to_stderr = true;           // mirror lines at Warn and above to stderr (everything with stderr_all)
    bool stderr_all = false;
    bool keep_previous = true;       // rename an existing log to <path>.prev first
    int max_mb = 64;                 // start a new file at this many MiB (0 = no size limit); [log] max_mb
    int backups = 2;                 // keep <path>.1 .. <path>.N (0..32); [log] backups
};

// Initialise (or re-initialise: closes the old file). Reads NXRT_LOG (path) and NXRT_LOG_LEVEL (error|warn|info|debug|trace
// or 0..4) from the environment over `opt`, then the [log] level/path/max_mb/backups keys of the config (see config.h) if
// loaded before. Size rotation keeps the active file plus `backups` numbered files; `keep_previous` still moves the file
// that existed at start-up to <path>.prev. With max_mb = 0 the log grows without a size limit.
// Calling logf before log_init initialises with defaults.
void log_init(const LogOptions& opt = {});
void log_shutdown();                   // flush and close the file
void log_flush();
void log_set_level(LogLevel l);
LogLevel log_level();
bool log_enabled(LogLevel l);          // l <= current level
const char* log_path();                // path of the file actually open ("" when none)
void log_set_thread_name(const char* name);   // copied; shown in the line prefix of this thread
const char* log_thread_name();
LogLevel log_parse_level(const char* s, LogLevel fallback);
const char* log_level_name(LogLevel l);

// Counters since log_init, for tests and the end-of-run summary.
uint64_t log_count(LogLevel l);        // lines written at exactly this level
// Test hook: every formatted line (without the trailing newline) is also passed to the sink. Null removes it.
using LogSink = void (*)(LogLevel level, const char* line, void* user);
void log_set_sink(LogSink sink, void* user);

void logv(LogLevel l, const char* tag, const char* fmt, va_list ap);
void logf(LogLevel l, const char* tag, const char* fmt, ...)
#if defined(__GNUC__) || defined(__clang__)
    __attribute__((format(printf, 3, 4)))
#endif
    ;
// Like logf, with a stable machine-readable field appended to the same line: ` error=<domain>:0x<8 hex>`.
// The normal line prefix and any ordinary logf line are unchanged; the field is only added by this entry point.
void log_errorf(LogLevel l, const char* tag, const char* domain, uint32_t code, const char* fmt, ...)
#if defined(__GNUC__) || defined(__clang__)
    __attribute__((format(printf, 5, 6)))
#endif
    ;

#define NXLOG_E(tag, ...) ::nxrt::logf(::nxrt::LogLevel::Error, tag, __VA_ARGS__)
#define NXLOG_W(tag, ...) ::nxrt::logf(::nxrt::LogLevel::Warn, tag, __VA_ARGS__)
#define NXLOG_I(tag, ...) ::nxrt::logf(::nxrt::LogLevel::Info, tag, __VA_ARGS__)
#define NXLOG_D(tag, ...) do { if (::nxrt::log_enabled(::nxrt::LogLevel::Debug)) ::nxrt::logf(::nxrt::LogLevel::Debug, tag, __VA_ARGS__); } while (0)
#define NXLOG_T(tag, ...) do { if (::nxrt::log_enabled(::nxrt::LogLevel::Trace)) ::nxrt::logf(::nxrt::LogLevel::Trace, tag, __VA_ARGS__); } while (0)

}  // namespace nxrt
