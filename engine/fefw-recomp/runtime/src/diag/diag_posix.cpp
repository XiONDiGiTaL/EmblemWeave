// SPDX-License-Identifier: GPL-3.0-or-later
// Diagnostics on POSIX platforms: what works, what is explicitly absent.
//
// The Windows implementations live in src/diag/{registry,crash,watchdog,stackwalk,symbols,sampler}.cpp and are built on Win32:
// SetUnhandledExceptionFilter, RtlVirtualUnwind, SuspendThread/GetThreadContext, the MSVC linker map, Toolhelp snapshots.
//
// Real here, because they are portable and the rest of the runtime reads them:
//   * the thread registry (diag_register_thread / diag_unregister_thread / diag_threads): names, host tid (gettid), guest tid and
//     the Ctx pointer, so the F1 debug page and any report can list threads;
//   * the recent-file ring (diag_note_file, 32 entries) that says what the game was loading;
//   * the frame counter (diag_frame_count) and the freeze watchdog: it polls the counter and calls on_fire with a text dump when it
//     stops advancing. The dump lists the registered threads and their guest contexts; it has no host stacks, because there is no
//     portable unwind here (no frame pointers are guaranteed).
//
// Explicitly absent, each with the reason:
//   * crash_install: no vectored/SEH chain exists. A POSIX signal handler (SEGV/BUS/ILL/FPE/ABRT/TRAP/SYS) is installed instead on a
//     per-thread alternate signal stack (platform::install_signal_stack), so host stack exhaustion can still run it. It writes the
//     "HOST EXCEPTION (signal N)" header, hint, host thread id, stack pointer and guest registers to the report file before host
//     frames are collected, then exits with the configured code. The default report path matches Windows (<exe>_crash.txt next to
//     the executable), falling back to fefw_crash.txt in the working folder when the executable's folder is read-only. The report
//     names the faulting host address and fault address, names host stack exhaustion when the fault is next to the stack pointer,
//     and appends host frames as addresses plus module offsets (execinfo); symbolize them with addr2line. It has no map file.
//   * symbols_load_map / symbols_map_path: the input is link.exe's /MAP format. Nothing produces it on Linux, so no map is loaded
//     (0 symbols) and the path is "".
//   * prof_sampler_*: the `[prof] sample_hz` profiler needs a stack walker; it does nothing, and prof_sampler_running stays false.
//
// docs/LINUX.md lists these with the other absent diagnostics.
#ifndef _WIN32

#include <atomic>
#include <chrono>
#include <csignal>
#include <cstdio>
#include <cstring>
#include <fcntl.h>
// Bionic ships an <execinfo.h> header without the glibc backtrace functions, so Android has no host stack here.
#if !defined(__ANDROID__) && defined(__has_include)
#if __has_include(<execinfo.h>)
#include <execinfo.h>
#define NXRT_POSIX_BACKTRACE 1
#endif
#endif
#include <map>
#include <mutex>
#include <string>
#ifdef __linux__
#include <sys/syscall.h>   // SYS_gettid
#endif
#include <thread>
#include <ucontext.h>
#include <unistd.h>
#include <vector>

#include "nxrt/diag.h"
#include "nxrt/platform.h"
#include "nxrt/symbols.h"

#ifndef U
#define U(x) static_cast<unsigned long long>(x)
#endif

namespace nxrt {
void posix_note_frame(uint64_t now_ns);   // gauge_posix.cpp
}

namespace nxrt {
namespace {

uint32_t host_tid() {
#ifdef __linux__
    return static_cast<uint32_t>(::syscall(SYS_gettid));
#else
    return 0;
#endif
}

std::mutex& reg_mu() {
    static std::mutex mu;
    return mu;
}

std::map<size_t, ThreadRecord>& registry() {
    static std::map<size_t, ThreadRecord> map;
    return map;
}

size_t& next_id() {
    static size_t id = 1;
    return id;
}

thread_local size_t t_index = 0;
thread_local ::Ctx* t_ctx = nullptr;

std::mutex& files_mu() {
    static std::mutex mu;
    return mu;
}

std::vector<std::string>& files() {
    static std::vector<std::string> ring;
    return ring;
}

std::atomic<uint64_t> g_frames{0};
std::atomic<uint64_t> g_progress{0};
std::atomic<void (*)()> g_frame_listener{nullptr};
std::mutex g_zstd_mu;
std::string g_zstd_error;

// The crash report path and hints are read from a signal handler, so they are fixed buffers, written only by
// crash_install/set_hint. The memory hint has a slot of its own, as on Windows: a heap-commit failure is a more direct
// cause than a setup hint, and setting or clearing one must not erase the other.
char g_report_path[1024] = {};
// When the default report path is next to an executable on a read-only mount (an AppImage
// or a RecompLauncher AppDir), the handler writes the same report into the working folder
// instead; the launcher starts the engine in its run folder and looks for the file there.
bool g_report_fallback = false;
char g_hint[512] = {};
char g_mem_hint[256] = {};
int g_exit_code = 4;
bool g_terminate = true;
std::atomic<uint32_t> g_reports{0};

void write_all(int fd, const char* text, size_t n) {
    while (n > 0) {
        const ssize_t w = ::write(fd, text, n);
        if (w <= 0) return;
        text += w;
        n -= static_cast<size_t>(w);
    }
}

void write_host_frames(int fd) {
#ifdef NXRT_POSIX_BACKTRACE
    void* frames[64];
    const int count = ::backtrace(frames, 64);
    static const char head[] = "host frames (module+offset; symbolize with addr2line):\n";
    write_all(fd, head, sizeof head - 1);
    if (count > 0) ::backtrace_symbols_fd(frames, count, fd);
#else
    static const char absent[] = "  no host stack: execinfo.h is unavailable in this toolchain\n";
    write_all(fd, absent, sizeof absent - 1);
#endif
}

void append_line(char* dst, size_t cap, size_t* at, const char* line) {
    if (line == nullptr || *line == '\0' || *at >= cap - 1) return;
    size_t len = std::strlen(line);
    if (len > cap - 1 - *at) len = cap - 1 - *at;
    std::memcpy(dst + *at, line, len);
    *at += len;
    dst[*at] = '\0';
}

void on_signal(int sig, siginfo_t* info, void* context) {
    unsigned long long rip = 0;
    unsigned long long rsp = 0;
    unsigned long long fault = info != nullptr ? reinterpret_cast<unsigned long long>(info->si_addr) : 0;
#if defined(__x86_64__)
    if (context != nullptr) {
        const ucontext_t* uc = static_cast<const ucontext_t*>(context);
        rip = static_cast<unsigned long long>(uc->uc_mcontext.gregs[REG_RIP]);
        rsp = static_cast<unsigned long long>(uc->uc_mcontext.gregs[REG_RSP]);
    }
#elif defined(__aarch64__)
    if (context != nullptr) {
        const ucontext_t* uc = static_cast<const ucontext_t*>(context);
        rip = static_cast<unsigned long long>(uc->uc_mcontext.pc);
        rsp = static_cast<unsigned long long>(uc->uc_mcontext.sp);
    }
#endif
    // A stack overflow faults on the guard page just below the stack pointer (or at a short distance below it
    // for a large frame). That shape is recognizable without reading /proc or the stack limits from the handler.
    const bool near_rsp = fault != 0 && rsp != 0 &&
                          ((fault >= rsp && fault - rsp <= 4096) || (fault < rsp && rsp - fault <= (1ull << 20)));
    char causes[1536] = {};
    size_t causes_len = 0;
    char line[512];
    if (near_rsp) {
        std::snprintf(line, sizeof line,
                      "LIKELY CAUSE: host stack exhaustion (fault 0x%llx is next to host rsp 0x%llx; the thread ran out of stack)\n",
                      fault, rsp);
        append_line(causes, sizeof causes, &causes_len, line);
    }
    if (g_mem_hint[0] != '\0') {
        std::snprintf(line, sizeof line, "LIKELY CAUSE: %s\n", g_mem_hint);
        append_line(causes, sizeof causes, &causes_len, line);
    }
    if (g_hint[0] != '\0') {
        std::snprintf(line, sizeof line, "LIKELY CAUSE: %s\n", g_hint);
        append_line(causes, sizeof causes, &causes_len, line);
    }
    if (causes_len == 0) append_line(causes, sizeof causes, &causes_len, "LIKELY CAUSE: (none)\n");
    char guest[640] = {};
    if (::Ctx* c = diag_thread_ctx()) {
        std::snprintf(guest, sizeof guest,
                      "guest pc 0x%llx lr 0x%llx sp 0x%llx x0 0x%llx x1 0x%llx x2 0x%llx x3 0x%llx "
                      "x8 0x%llx x19 0x%llx x20 0x%llx x21 0x%llx x29 0x%llx\n",
                      U(c->fn), U(c->x[30]), U(c->x[31]), U(c->x[0]), U(c->x[1]), U(c->x[2]), U(c->x[3]),
                      U(c->x[8]), U(c->x[19]), U(c->x[20]), U(c->x[21]), U(c->x[29]));
    }
    char buf[3072];
    const int n = std::snprintf(buf, sizeof buf,
                                "HOST EXCEPTION (POSIX signal %d) at host address 0x%llx (fault 0x%llx)\n"
                                "%s"
                                "host thread id %u, host stack pointer 0x%llx\n"
                                "%s",
                                sig, rip, fault, causes, host_tid(), rsp, guest);
    if (n > 0) {
        const size_t len = static_cast<size_t>(n < static_cast<int>(sizeof buf) ? n : sizeof buf - 1);
        // Write the self-contained basic report (signal, fault, causes, thread, guest registers) to the file
        // before backtrace(): if unwinding fails on a damaged or exhausted stack, the file already exists.
        if (g_report_path[0] != '\0') {
            int fd = ::open(g_report_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
            if (fd < 0 && g_report_fallback) {
                fd = ::open("fefw_crash.txt", O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
            }
            if (fd >= 0) {
                write_all(fd, buf, len);
                write_host_frames(fd);
                ::close(fd);
            }
        }
        write_all(STDERR_FILENO, buf, len);
        write_host_frames(STDERR_FILENO);
    }
    g_reports.fetch_add(1, std::memory_order_relaxed);
    if (g_terminate) _exit(g_exit_code);
}

std::thread g_watchdog;
std::atomic<bool> g_watchdog_run{false};
void (*g_on_fire)(const char*, void*) = nullptr;
void* g_on_fire_user = nullptr;

void watchdog_loop(unsigned poll_ms, double seconds) {
    std::this_thread::sleep_for(std::chrono::milliseconds(poll_ms));
    uint64_t last = diag_frame_count();
    auto last_change = std::chrono::steady_clock::now();
    while (g_watchdog_run.load(std::memory_order_relaxed)) {
        std::this_thread::sleep_for(std::chrono::milliseconds(poll_ms));
        const uint64_t now = diag_frame_count();
        if (now != last) {
            last = now;
            last_change = std::chrono::steady_clock::now();
            continue;
        }
        const double stalled = std::chrono::duration<double>(std::chrono::steady_clock::now() - last_change).count();
        if (stalled < seconds) continue;
        std::string dump = "freeze: no frame for " + std::to_string(static_cast<int>(stalled)) + " s\n";
        dump += diag_thread_dump();
        std::fprintf(stderr, "%s", dump.c_str());
        if (g_on_fire != nullptr) g_on_fire(dump.c_str(), g_on_fire_user);
        last_change = std::chrono::steady_clock::now();  // fires once per freeze
    }
}

}  // namespace

size_t diag_register_thread(const char* name, ::Ctx* ctx, uint64_t guest_tid) {
    std::lock_guard<std::mutex> lk(reg_mu());
    const size_t id = next_id()++;
    ThreadRecord rec;
    rec.name = name != nullptr ? name : "";
    rec.host_tid = host_tid();
    rec.host_handle = nullptr;  // no foreign thread handles on POSIX
    rec.ctx = ctx;
    rec.guest_tid = guest_tid;
    registry()[id] = std::move(rec);
    t_index = id;
    t_ctx = ctx;
    return id;
}

void diag_unregister_thread() {
    if (t_index == 0) return;
    std::lock_guard<std::mutex> lk(reg_mu());
    registry().erase(t_index);
    t_index = 0;
    t_ctx = nullptr;
}

void diag_set_thread_ctx(::Ctx* ctx) { t_ctx = ctx; }

::Ctx* diag_thread_ctx() { return t_ctx; }

std::vector<ThreadRecord> diag_threads() {
    std::lock_guard<std::mutex> lk(reg_mu());
    std::vector<ThreadRecord> out;
    out.reserve(registry().size());
    for (auto& [id, rec] : registry()) {
        ThreadRecord copy = rec;
        copy.host_handle = nullptr;
        out.push_back(std::move(copy));
    }
    return out;
}

void diag_note_file(const char* what, const char* path) {
    if (what == nullptr && path == nullptr) return;
    std::string line = "[" + std::to_string(host_tid()) + "] " + (what != nullptr ? what : "") + " " +
                       (path != nullptr ? path : "");
    std::lock_guard<std::mutex> lk(files_mu());
    if (files().size() >= 32) files().erase(files().begin());
    files().push_back(std::move(line));
}

std::vector<std::string> diag_recent_files() {
    std::lock_guard<std::mutex> lk(files_mu());
    return files();
}

std::string diag_thread_dump() {
    std::string dump = "threads (POSIX: names and guest contexts only, no host stacks):\n";
    for (const ThreadRecord& r : diag_threads()) {
        dump += "  " + r.name + " tid " + std::to_string(r.host_tid) + " guest " + std::to_string(r.guest_tid);
        dump += r.ctx != nullptr ? " (has Ctx)\n" : "\n";
    }
    return dump;
}

uint64_t diag_frame_count() { return g_frames.load(std::memory_order_relaxed); }

void diag_progress() { g_progress.fetch_add(1, std::memory_order_relaxed); }

void diag_frame_tick_nolisten() {
    g_frames.fetch_add(1, std::memory_order_relaxed);
    posix_note_frame(platform::now_ns());
}

void diag_frame_tick() {
    diag_frame_tick_nolisten();
    if (void (*fn)() = g_frame_listener.load(std::memory_order_relaxed)) fn();
}

void diag_set_frame_listener(void (*fn)()) { g_frame_listener.store(fn, std::memory_order_relaxed); }
void diag_add_report(std::string (*)()) {}

std::string diag_last_file() {
    std::lock_guard<std::mutex> lk(files_mu());
    return files().empty() ? std::string() : files().back();
}

void diag_set_zstd_error(const char* text) {
    std::lock_guard<std::mutex> lk(g_zstd_mu);
    g_zstd_error = text != nullptr ? text : "";
}

std::string diag_last_zstd_error() {
    std::lock_guard<std::mutex> lk(g_zstd_mu);
    return g_zstd_error;
}

// The Windows handler defaults to <exe path without extension>_crash.txt next to the
// executable. Match that on POSIX instead of writing no file: the launcher's crash
// reporting looks for fefw_crash.txt beside the executable or in the run folder.
std::string default_crash_report_path() {
    std::string p = platform::module_path();
    const size_t slash = p.find_last_of("\\/");
    const size_t dot = p.find_last_of('.');
    if (dot != std::string::npos && (slash == std::string::npos || dot > slash)) p.erase(dot);
    return p + "_crash.txt";
}

void crash_install(const CrashOptions& opt) {
    g_terminate = opt.terminate;
    g_exit_code = static_cast<int>(opt.exit_code);
    g_report_path[0] = '\0';
    g_report_fallback = false;
    if (opt.report_path == nullptr) {
        const std::string path = default_crash_report_path();
        if (!path.empty()) {
            std::snprintf(g_report_path, sizeof g_report_path, "%s", path.c_str());
            g_report_fallback = true;
        }
    } else if (opt.report_path[0] != '\0') {
        std::snprintf(g_report_path, sizeof g_report_path, "%s", opt.report_path);
    }
    platform::install_signal_stack();
    static bool installed = false;
    if (installed) return;
    installed = true;
    struct sigaction sa {};
    sa.sa_sigaction = on_signal;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_RESETHAND;  // alt stack for overflow; a fault inside the handler dies
    sigemptyset(&sa.sa_mask);
    for (int sig : {SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT, SIGTRAP}) ::sigaction(sig, &sa, nullptr);
#ifdef SIGSYS
    ::sigaction(SIGSYS, &sa, nullptr);
#endif
}

void crash_uninstall() {}

void crash_set_hint(const char* text) {
    std::snprintf(g_hint, sizeof g_hint, "%s", text != nullptr ? text : "");
}

void crash_set_memory_hint(const char* text) {
    std::snprintf(g_mem_hint, sizeof g_mem_hint, "%s", text != nullptr ? text : "");
}

std::string crash_report_path() { return g_report_path; }

uint32_t crash_exceptions_reported() { return g_reports.load(std::memory_order_relaxed); }

void prof_sampler_start() {}
void prof_sampler_stop() {}
bool prof_sampler_running() { return false; }

void watchdog_start(const WatchdogOptions& opt) {
    if (g_watchdog_run.exchange(true)) return;
    const double seconds = opt.seconds > 0 ? opt.seconds : 10.0;
    if (opt.seconds < 0) {
        g_watchdog_run = false;
        return;
    }
    g_on_fire = opt.on_fire;
    g_on_fire_user = opt.user;
    const unsigned poll_ms = opt.poll_ms != 0 ? opt.poll_ms : 250;
    g_watchdog = std::thread(watchdog_loop, poll_ms, seconds);
}

void watchdog_stop() {
    if (!g_watchdog_run.exchange(false)) return;
    if (g_watchdog.joinable()) g_watchdog.join();
}

bool watchdog_running() { return g_watchdog_run.load(std::memory_order_relaxed); }

size_t symbols_load_map(const char*) { return 0; }
std::string symbols_map_path() { return ""; }

}  // namespace nxrt

#endif  // !_WIN32
