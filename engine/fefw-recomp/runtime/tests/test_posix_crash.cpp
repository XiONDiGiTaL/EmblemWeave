// SPDX-License-Identifier: GPL-3.0-or-later
// POSIX crash handler options and report behavior: the Windows handler defaults to <exe>_crash.txt beside the
// executable; the POSIX handler keeps the same default, so the launcher's crash reporting has a file to read,
// and an empty report_path still disables the file. The child-process tests exercise real stack overflow and a
// real page fault through the installed handlers, so they also fail if the handler cannot run on stack exhaustion
// or is lost when the write-watch page-fault handler is installed.
#ifndef _WIN32
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <pthread.h>
#include <string>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/dispatch.h"
#include "nxrt/kernel.h"
#include "nxrt/memory.h"
#include "nxrt/platform.h"
#include "nxrt/runtime.h"
#include "test_framework.h"

namespace {

volatile unsigned char g_stack_sink = 0;

__attribute__((noinline)) void deep_recursion(int depth) {
    volatile unsigned char buf[64 * 1024];
    // The runtime index makes the whole buffer live; otherwise the compiler shrinks the frame to the few
    // bytes it can see accessed and the recursion does not consume 64 KiB per level.
    const unsigned idx = (static_cast<unsigned>(depth) * 977u) & (sizeof buf - 1);
    buf[0] = static_cast<unsigned char>(depth);
    buf[idx] = static_cast<unsigned char>(depth ^ 0x5A);
    buf[sizeof buf - 1] = static_cast<unsigned char>(depth);
    if (depth > 0) deep_recursion(depth - 1);
    g_stack_sink = static_cast<unsigned char>(g_stack_sink ^ buf[0] ^ buf[idx] ^ buf[sizeof buf - 1]);
}

std::string read_text(const std::string& path) {
    std::ifstream f(path, std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
}

int wait_child(pid_t pid) {
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) return -1;
    return status;
}

bool reject_page_fault(uint64_t, int) { return false; }

#if defined(__linux__)
std::atomic<std::size_t> g_runtime_stack_bytes{0};

void runtime_stack_probe(::Ctx*) {
    pthread_attr_t attr;
    std::size_t size = 0;
    void* base = nullptr;
    if (pthread_getattr_np(pthread_self(), &attr) == 0) {
        if (pthread_attr_getstack(&attr, &base, &size) != 0) size = 0;
        pthread_attr_destroy(&attr);
    }
    g_runtime_stack_bytes.store(size, std::memory_order_release);
}

struct UnlinkOnExit {
    std::string path;
    ~UnlinkOnExit() {
        if (!path.empty()) std::remove(path.c_str());
    }
};

struct RuntimeGuard {
    bool up = false;
    void stop() {
        if (!up) return;
        up = false;
        nxrt::shutdown();
        nxrt::kernel::kernel_reset();
        nxrt::mem::shutdown();
        nxrt::config_clear();
    }
    ~RuntimeGuard() { stop(); }
};

int stack_probe_result(const char* what, int code) {
    std::printf("thread stack config probe: %s\n", what);
    std::fflush(stdout);
    return code;
}
#endif

}  // namespace

NXTEST_GROUP(posix_crash)

NXTEST(default_crash_report_path_is_next_to_the_executable) {
    nxrt::crash_install(nxrt::CrashOptions{});
    const std::string path = nxrt::crash_report_path();
    CHECK(!path.empty());
    CHECK(path.find("nxrt_tests") != std::string::npos);
    CHECK(path.size() > 10 && path.compare(path.size() - 10, 10, "_crash.txt") == 0);
}

NXTEST(an_empty_report_path_disables_the_crash_report_file) {
    nxrt::CrashOptions opt;
    opt.report_path = "";
    nxrt::crash_install(opt);
    CHECK(nxrt::crash_report_path().empty());
}

NXTEST(an_explicit_report_path_is_kept) {
    nxrt::CrashOptions opt;
    opt.report_path = "/tmp/emblemweave-test-crash.txt";
    nxrt::crash_install(opt);
    CHECK(nxrt::crash_report_path() == "/tmp/emblemweave-test-crash.txt");
}

NXTEST(a_requested_worker_stack_holds_deep_lifted_recursion) {
    // Windows reserves 64 MiB per guest worker; this asks for 16 MiB and recurses about 12 MiB, which the
    // default 8 MiB pthread stack cannot hold. The frame is volatile and touched after the call so the
    // compiler cannot turn the recursion into a loop.
    bool finished = false;
    nxrt::platform::Thread* t = nxrt::platform::thread_start(
        "deep-worker",
        [](void* arg) {
            deep_recursion(190);
            *static_cast<bool*>(arg) = true;
        },
        &finished, 16ull << 20);
    CHECK(t != nullptr);
    nxrt::platform::thread_join(t);
    CHECK(finished);
}

NXTEST(the_main_stack_limit_can_be_raised_for_deep_recursion) {
    constexpr std::size_t want = 20ull << 20;
    std::size_t actual = 0;
    const bool raised = nxrt::platform::ensure_main_stack_limit(want, &actual);
    rlimit lim{};
    CHECK(getrlimit(RLIMIT_STACK, &lim) == 0);
    const bool hard_allows = lim.rlim_max == RLIM_INFINITY || lim.rlim_max >= static_cast<rlim_t>(want);
    if (hard_allows) {
        CHECK(raised);
        CHECK(lim.rlim_cur == RLIM_INFINITY || lim.rlim_cur >= static_cast<rlim_t>(want));
        g_stack_sink = 0;
        deep_recursion(190);
        CHECK(g_stack_sink != 0);
    } else {
        // A shell or service manager capped the hard limit below the request: the call must report the
        // attainable limit instead of claiming the full request.
        CHECK(!raised);
        CHECK(actual == static_cast<std::size_t>(lim.rlim_cur));
    }
}

NXTEST(a_worker_stack_overflow_writes_the_crash_report_from_the_alt_stack) {
    const std::string path =
        "/tmp/emblemweave-posix-overflow-" + std::to_string(static_cast<long>(getpid())) + ".txt";
    std::remove(path.c_str());
    const pid_t pid = fork();
    CHECK(pid >= 0);
    if (pid == 0) {
        nxrt::CrashOptions opt;
        opt.report_path = path.c_str();
        opt.exit_code = 42;
        nxrt::crash_install(opt);
        bool finished = false;
        nxrt::platform::Thread* t = nxrt::platform::thread_start(
            "overflow-worker",
            [](void* arg) {
                deep_recursion(60);   // about 4 MiB on a 2 MiB stack
                *static_cast<bool*>(arg) = true;
            },
            &finished, 2ull << 20);
        if (!t) _exit(90);
        nxrt::platform::thread_join(t);
        _exit(0);
    }
    const int status = wait_child(pid);
    const std::string report = read_text(path);
    std::remove(path.c_str());
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 42);
    CHECK(report.find("HOST EXCEPTION (POSIX signal 11)") != std::string::npos);
    CHECK(report.find("LIKELY CAUSE: host stack exhaustion") != std::string::npos);
    CHECK(report.find("host thread id") != std::string::npos);
    CHECK(report.find("host stack pointer") != std::string::npos);
    CHECK(report.find("host frames") != std::string::npos);
}

NXTEST(an_unhandled_page_fault_still_reaches_the_crash_reporter) {
    // The write-watch subsystem installs its own SIGSEGV handler after crash_install. When it rejects a fault,
    // it must hand the original fault context to the crash reporter instead of dying with no report.
    const std::string path =
        "/tmp/emblemweave-posix-pagefault-" + std::to_string(static_cast<long>(getpid())) + ".txt";
    std::remove(path.c_str());
    const pid_t pid = fork();
    CHECK(pid >= 0);
    if (pid == 0) {
        nxrt::CrashOptions opt;
        opt.report_path = path.c_str();
        opt.exit_code = 43;
        nxrt::crash_install(opt);
        if (!nxrt::platform::page_fault_handler_install(&reject_page_fault)) _exit(91);
        volatile int* bad = reinterpret_cast<volatile int*>(static_cast<uintptr_t>(0x10));
        *bad = 1;
        _exit(0);
    }
    const int status = wait_child(pid);
    const std::string report = read_text(path);
    std::remove(path.c_str());
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 43);
    CHECK(report.find("HOST EXCEPTION (POSIX signal 11)") != std::string::npos);
    CHECK(report.find("fault 0x10") != std::string::npos);
}

#if defined(__linux__)
NXTEST_CHILD(threads_stack_config_probe) {
    const std::string stem =
        "/tmp/emblemweave-threads-stack-" + std::to_string(static_cast<long>(getpid()));
    const std::string ini_path = stem + ".ini";
    const std::string log_path = stem + ".log";
    UnlinkOnExit remove_ini{ini_path};
    UnlinkOnExit remove_log{log_path};
    {
        std::ofstream f(ini_path, std::ios::binary | std::ios::trunc);
        if (!f) return stack_probe_result("cannot create temporary ini file", 2);
        f << "[threads]\n"
             "main_stack_mb = 20\n"
             "host_stack_mb = 12\n";
    }
    unsetenv("NXRT_THREADS_MAIN_STACK_MB");
    unsetenv("NXRT_THREADS_HOST_STACK_MB");
    unsetenv("NXRT_LOG");
    unsetenv("NXRT_LOG_LEVEL");

    constexpr std::size_t kMainStack = 20ull << 20;
    constexpr std::size_t kHostStack = 12ull << 20;
    rlimit lim{};
    if (getrlimit(RLIMIT_STACK, &lim) != 0) return stack_probe_result("getrlimit failed", 3);
    const rlim_t low = lim.rlim_max != RLIM_INFINITY && lim.rlim_max < (8ull << 20)
                           ? lim.rlim_max
                           : static_cast<rlim_t>(8ull << 20);
    lim.rlim_cur = low;
    if (setrlimit(RLIMIT_STACK, &lim) != 0) return stack_probe_result("cannot lower RLIMIT_STACK soft limit", 4);
    const bool hard_allows = lim.rlim_max == RLIM_INFINITY || lim.rlim_max >= static_cast<rlim_t>(kMainStack);

    nxrt::InitOptions io;
    io.ini_path = ini_path.c_str();
    io.log_path = log_path.c_str();
    io.crash_handler = false;
    io.load_symbols = false;
    io.watchdog = false;
    io.memguard = false;
    io.services = false;
    io.memory_init = true;
    RuntimeGuard runtime;
    runtime.up = true;   // shutdown must run even when init fails partway
    if (!nxrt::init(io)) return stack_probe_result("runtime init failed", 5);
    if (nxrt::config_get_int("threads", "main_stack_mb", -1) != 20)
        return stack_probe_result("main_stack_mb config value was not 20", 6);
    if (nxrt::config_get_int("threads", "host_stack_mb", -1) != 12)
        return stack_probe_result("host_stack_mb config value was not 12", 7);

    rlimit after{};
    if (getrlimit(RLIMIT_STACK, &after) != 0) return stack_probe_result("second getrlimit failed", 8);
    if (hard_allows) {
        if (after.rlim_cur != RLIM_INFINITY && after.rlim_cur < static_cast<rlim_t>(kMainStack))
            return stack_probe_result("runtime init did not raise RLIMIT_STACK to 20 MiB", 9);
    } else if (after.rlim_cur != after.rlim_max) {
        return stack_probe_result("runtime init did not leave the capped stack limit at the hard limit", 10);
    }

    constexpr uint64_t kEntry = 0x7100abc000ull;
    constexpr uint64_t kGuestStack = 0x10000;
    nxrt::fn_register(kEntry, runtime_stack_probe);
    const uint64_t stack = nxrt::mem::alloc_kernel(kGuestStack);
    if (!stack) return stack_probe_result("kernel stack allocation failed", 11);
    nxrt::kernel::ThreadParams tp;
    tp.entry = kEntry;
    tp.stack_top = stack + kGuestStack;
    tp.prio = 44;
    tp.core = 0;
    tp.name = "stack-config-probe";
    const uint32_t h = nxrt::kernel::thread_create(tp);
    if (!h) return stack_probe_result("guest thread creation failed", 12);
    auto kt = nxrt::kernel::handle_as<nxrt::kernel::KThread>(h);
    if (!kt || kt->host_stack_bytes != kHostStack)
        return stack_probe_result("host_stack_mb did not reach the guest thread stack request", 13);
    if (nxrt::kernel::thread_start(h) != nxrt::kernel::kOk)
        return stack_probe_result("guest thread start failed", 14);
    if (!nxrt::kernel::thread_join(h, 20000))
        return stack_probe_result("guest thread join failed", 15);
    if (g_runtime_stack_bytes.load(std::memory_order_acquire) != kHostStack)
        return stack_probe_result("the started thread did not get the configured 12 MiB stack", 16);

    runtime.stop();

    const std::string log = read_text(log_path);
    if (hard_allows) {
        if (log.find("host main-thread stack limit: 20 MiB") == std::string::npos)
            return stack_probe_result("runtime init log does not show the 20 MiB main stack limit", 17);
    } else if (log.find("requested 20 MiB, but the system limit is") == std::string::npos) {
        return stack_probe_result("runtime init log does not show the capped 20 MiB stack request", 18);
    }
    return 0;
}

NXTEST(main_and_host_stack_config_reach_runtime_requests) {
    const int rc = nxtest::run_self_child("threads_stack_config_probe");
    CHECK_MSG(rc == 0, "thread stack config probe failed with exit code " + std::to_string(rc));
}
#endif  // __linux__
#endif
