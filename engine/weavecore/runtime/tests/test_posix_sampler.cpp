// SPDX-License-Identifier: GPL-3.0-or-later
// Linux POSIX sampling profiler: SIGPROF capture, folded output, ELF symbolization, [wait] leaf frames and the wall
// window/label config used by the Linux production baseline.
#if !defined(_WIN32) && defined(__linux__) && !defined(__ANDROID__)

#include <unistd.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <string>
#include <thread>

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "test_framework.h"

namespace {

volatile uint64_t g_spin_sink = 0;

__attribute__((noinline, used)) void spin_hot() {
    uint64_t x = g_spin_sink;
    for (uint64_t i = 0; i < (1u << 18); ++i) {
        x = x * 6364136223846793005ull + i;
        asm volatile("" : "+r"(x));
    }
    g_spin_sink = x;
}

std::string temp_path(const char* name) {
    return "/tmp/nxrt_prof_posix_" + std::to_string(static_cast<long long>(::getpid())) + "_" + name + ".folded";
}

std::string read_text(const std::string& path) {
    std::ifstream f(path, std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
}

int count_samples_with(const std::string& text, const std::string& label, const std::string& thread, const char* needle) {
    int count = 0;
    size_t pos = 0;
    while (pos < text.size()) {
        size_t end = text.find('\n', pos);
        if (end == std::string::npos) end = text.size();
        const std::string line = text.substr(pos, end - pos);
        pos = end + 1;
        if (line.empty() || line[0] == '#') continue;
        if (line.compare(0, label.size() + 1, label + ";") != 0) continue;
        if (line.find(";" + thread + ";") == std::string::npos) continue;
        if (needle != nullptr && line.find(needle) == std::string::npos) continue;
        ++count;
    }
    return count;
}

void reset_prof_config() {
    nxrt::config_set("prof", "sample_hz", "0");
    nxrt::config_set("prof", "sample_out", "");
    nxrt::config_set("prof", "sample_threads", "");
    nxrt::config_set("prof", "sample_label", "");
    nxrt::config_set("prof", "sample_wall_start", "-1");
    nxrt::config_set("prof", "sample_wall_end", "-1");
    nxrt::prof_sampler_label("");
}

}  // namespace

NXTEST_GROUP(posix_sampler)

NXTEST(sampling_profiler_writes_folded_stacks_with_elf_symbols) {
    const std::string path = temp_path("spin");
    std::remove(path.c_str());
    nxrt::config_set("prof", "sample_hz", "200");
    nxrt::config_set("prof", "sample_out", path.c_str());
    nxrt::config_set("prof", "sample_threads", "posix-spin");
    std::atomic<bool> stop{false}, up{false};
    std::thread worker([&] {
        nxrt::diag_register_thread("posix-spin", nullptr);
        up = true;
        while (!stop) spin_hot();
        nxrt::diag_unregister_thread();
    });
    while (!up) std::this_thread::yield();
    nxrt::prof_sampler_label("scene-x");
    nxrt::prof_sampler_start();
    CHECK(nxrt::prof_sampler_running());
    std::this_thread::sleep_for(std::chrono::milliseconds(600));
    nxrt::prof_sampler_stop();
    stop = true;
    worker.join();
    const std::string text = read_text(path);
    std::remove(path.c_str());
    reset_prof_config();
    CHECK(!text.empty());
    CHECK(text.find("# sampling profiler, 200 Hz (Linux SIGPROF)") != std::string::npos);
    CHECK(count_samples_with(text, "scene-x", "posix-spin", nullptr) >= 1);
    CHECK(count_samples_with(text, "scene-x", "posix-spin", "spin_hot") >= 1);
    CHECK(text.find("unknown") == std::string::npos);
}

NXTEST(sampling_profiler_marks_kernel_wait) {
    const std::string path = temp_path("wait");
    std::remove(path.c_str());
    nxrt::config_set("prof", "sample_hz", "400");
    nxrt::config_set("prof", "sample_out", path.c_str());
    nxrt::config_set("prof", "sample_threads", "posix-wait");
    std::atomic<bool> stop{false}, up{false};
    std::thread worker([&] {
        nxrt::diag_register_thread("posix-wait", nullptr);
        up = true;
        while (!stop) ::usleep(100000);
        nxrt::diag_unregister_thread();
    });
    while (!up) std::this_thread::yield();
    nxrt::prof_sampler_label("wait-test");
    nxrt::prof_sampler_start();
    std::this_thread::sleep_for(std::chrono::milliseconds(500));
    nxrt::prof_sampler_stop();
    stop = true;
    worker.join();
    const std::string text = read_text(path);
    std::remove(path.c_str());
    reset_prof_config();
    CHECK(count_samples_with(text, "wait-test", "posix-wait", nullptr) >= 1);
#if defined(__x86_64__)
    CHECK(count_samples_with(text, "wait-test", "posix-wait", ";[wait] ") >= 1);
#endif
}

NXTEST(sampling_profiler_wall_window_flushes_before_stop) {
    const std::string path = temp_path("wall");
    std::remove(path.c_str());
    nxrt::config_set("prof", "sample_hz", "200");
    nxrt::config_set("prof", "sample_out", path.c_str());
    nxrt::config_set("prof", "sample_threads", "posix-spin-wall");
    nxrt::config_set("prof", "sample_label", "wall-win");
    nxrt::config_set("prof", "sample_wall_start", "0.2");
    nxrt::config_set("prof", "sample_wall_end", "0.45");
    std::atomic<bool> stop{false}, up{false};
    std::thread worker([&] {
        nxrt::diag_register_thread("posix-spin-wall", nullptr);
        up = true;
        while (!stop) spin_hot();
        nxrt::diag_unregister_thread();
    });
    while (!up) std::this_thread::yield();
    nxrt::prof_sampler_start();
    std::this_thread::sleep_for(std::chrono::milliseconds(700));
    const std::string first = read_text(path);   // the sampler is still running: the wall end must have flushed
    CHECK(nxrt::prof_sampler_running());
    CHECK(count_samples_with(first, "wall-win", "posix-spin-wall", nullptr) >= 1);
    CHECK(first.find("# samples ") != std::string::npos);
    std::this_thread::sleep_for(std::chrono::milliseconds(250));
    const std::string second = read_text(path);
    CHECK(second == first);
    nxrt::prof_sampler_stop();
    stop = true;
    worker.join();
    std::remove(path.c_str());
    reset_prof_config();
}

#endif
