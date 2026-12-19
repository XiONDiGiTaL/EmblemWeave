// SPDX-License-Identifier: GPL-3.0-or-later
// POSIX crash-handler options: the Windows handler defaults to <exe>_crash.txt beside the
// executable; the POSIX handler keeps the same default, so the launcher's crash reporting
// has a file to read, and an empty report_path still disables the file.
#ifndef _WIN32
#include <string>

#include "nxrt/diag.h"
#include "test_framework.h"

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
#endif
