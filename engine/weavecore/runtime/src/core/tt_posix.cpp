// SPDX-License-Identifier: GPL-3.0-or-later
// The runtime's test tooling ([test] in the config) on POSIX platforms: explicitly disabled.
//
// src/testtools/tt_*.cpp is Windows-only: it installs guest hooks through the Windows JIT path, records state traces with a fixed
// frame boundary driven by the guest scheduler, and writes result.json from a runner that expects a game image. None of that has a
// POSIX equivalent yet, and a half-enabled version would report frames and hashes that no run produced.
//
// The portable contract the kernel depends on is kept:
//   * tt::init()   returns false (no test feature is on), so nothing else tries to arm hooks;
//   * tt::shutdown() does nothing;
//   * tt::deterministic() is false, and virtual_tick/virtual_sleep return false, so kernel time always uses the host clock;
//   * tt::rng_fill() fills from /dev/urandom (the OS entropy path the header documents for non-deterministic mode);
//   * detail::svc_every is 0 and detail::on_svc does nothing (no per-svc trace).
//
// Which test groups this affects, and why, is in docs/LINUX.md.
#ifndef _WIN32

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <fcntl.h>
#include <unistd.h>

#include "nxrt/tt.h"

namespace nxrt::tt {

bool init() { return false; }
void shutdown() {}
bool enabled() { return false; }
bool deterministic() { return false; }
bool virtual_tick(uint64_t*) { return false; }
bool virtual_sleep(int64_t) { return false; }

void set_screenshot_provider(ScreenshotFn, void*) {}
void set_mouse_sink(MouseSinkFn) {}
void set_key_sink(KeySinkFn) {}
void set_exit_handler(ExitFn) {}
bool finished() { return true; }
int exit_code() { return 0; }
void end_run(int code, const char*, const std::string&) { std::_Exit(code); }

void rng_fill(void* p, size_t n) {
    if (p == nullptr || n == 0) return;
    const int fd = ::open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        size_t done = 0;
        while (done < n) {
            const ssize_t r = ::read(fd, static_cast<uint8_t*>(p) + done, n - done);
            if (r <= 0) break;
            done += static_cast<size_t>(r);
        }
        ::close(fd);
        if (done == n) return;
    }
    // /dev/urandom is always present on Linux; this is the last resort for a hostile chroot.
    static uint64_t state = 0x9e3779b97f4a7c15ull;
    auto* out = static_cast<uint8_t*>(p);
    for (size_t i = 0; i < n; ++i) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out[i] = static_cast<uint8_t>(state >> 24);
    }
}

namespace detail {
std::atomic<uint32_t> svc_every{0};
void on_svc(::Ctx*) {}
}  // namespace detail

}  // namespace nxrt::tt

#endif  // !_WIN32
