// SPDX-License-Identifier: GPL-3.0-or-later
// POSIX crash handler options and report behavior: the Windows handler defaults to <exe>_crash.txt beside the
// executable; the POSIX handler keeps the same default, so the launcher's crash reporting has a file to read,
// and an empty report_path still disables the file. The child-process tests exercise real stack overflow and a
// real page fault through the installed handlers, so they also fail if the handler cannot run on stack exhaustion
// or is lost when the write-watch page-fault handler is installed.
#ifndef _WIN32
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

#include "nxrt/diag.h"
#include "nxrt/platform.h"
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
#endif
