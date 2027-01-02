// SPDX-License-Identifier: GPL-3.0-or-later
// Scene tests: present-mode switching, resizing, minimise, fullscreen toggle and leak checks.
// Reference image: tests/data/gfx/test_scene_640x360_f60.png, made by the screenshot test with NXRT_GFX_UPDATE_REF=1 on the RTX 3080.
#include <SDL3/SDL.h>

#include <chrono>
#include <cstring>
#include <fstream>
#include <sstream>
#include <string>
#include <thread>

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/gauge.h"
#include "gfx_test_util.h"
#include "test_win32.h"
#ifndef _WIN32
#include <sys/wait.h>
#endif
NXTEST_GROUP(gfx_present)

using namespace gfxtest;

NXTEST(present_mode_switching_and_resizing_with_a_window) {
    DWORD handles_start = handle_count();
    SceneRunDesc d = base_desc();
    d.headless = false;
    d.width = 640;
    d.height = 360;
    d.frames = 400;
    uint64_t switches = 0, resizes = 0;
    PresentMode last = PresentMode::Fifo;
    d.per_frame = [&](uint64_t frame, Renderer& r) {
        const PresentMode order[] = {PresentMode::Mailbox, PresentMode::Immediate, PresentMode::FifoRelaxed, PresentMode::Fifo};
        if (frame % 20 == 10) {
            const PresentMode m = order[(frame / 20) % 4];
            if (r.set_present_mode(m)) ++switches;
            last = m;
            CHECK(r.present_mode_supported(r.present_mode()));
        }
        if (frame % 13 == 5) {
            const int w = 480 + static_cast<int>((frame * 37) % 400);
            const int h = 270 + static_cast<int>((frame * 23) % 300);
            if (platform::set_window_size(w, h)) ++resizes;
        }
    };
    const SceneRunResult r = run_scene(d);
    print_result("modes+resize", r);
    std::printf("    %llu present-mode switches, %llu window resizes, %llu swapchains created, %llu out-of-date\n", static_cast<unsigned long long>(switches),
                static_cast<unsigned long long>(resizes), static_cast<unsigned long long>(r.renderer.swapchain_creates), static_cast<unsigned long long>(r.renderer.out_of_date));
    REQUIRE(r.ok);
    CHECK_EQ(r.frames, 400ull);
    CHECK_EQ(r.validation.errors, 0ull);
    CHECK(switches >= 15);
    CHECK(resizes >= 20);
    CHECK(r.renderer.swapchain_creates >= 20);
    CHECK_EQ(r.memory_end.allocations, 0ull);
    (void)last;
    (void)handles_start;
}

NXTEST(no_handle_or_memory_growth_over_hundreds_of_swapchain_recreations) {
    // One device, one window, 700 frames with a present-mode change or a resize every 3 frames (about 300 swapchain rebuilds,
    // the overlay on). After a warm-up the process handle count, the private bytes and the allocator's live allocations must not
    // grow. (Creating and destroying whole devices is not what this checks: the NVIDIA driver on this machine keeps 5 handles per
    // vkDestroyDevice, see docs/debug/006.md.) The driver's own handle count moves by a few while it runs (an RTX 5090 on 617.42: 735 to
    // 747 over the run, with no trend), so the handles are compared as the lowest count of an early and of a late window: a leak per
    // rebuild (about 200 here) raises the late floor, the driver's coming and going does not.
    SceneRunDesc d = base_desc();
    d.headless = false;
    d.width = 640;
    d.height = 360;
    d.frames = 700;
    d.overlay = true;
    d.overlay_visible_from_frame = 5;
    unsigned long h_start = MAXDWORD, h_end = MAXDWORD;   // the lowest handle count in frames 100..199 and in 600..699
    double mb_start = 0, mb_end = 0;
    // Private bytes: the Windows counter on Windows, and on Linux the resident set of this process (VmRSS in
    // /proc/self/status), which grows the same way when a per-frame allocation is kept.
    auto private_mb = [] {
#ifdef _WIN32
        PROCESS_MEMORY_COUNTERS_EX pm = {sizeof pm};
        GetProcessMemoryInfo(GetCurrentProcess(), reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&pm), sizeof pm);
        return static_cast<double>(pm.PrivateUsage) / (1024.0 * 1024.0);
#else
        std::ifstream status("/proc/self/status");
        std::string line;
        while (std::getline(status, line)) {
            if (line.rfind("VmRSS:", 0) != 0) continue;
            return static_cast<double>(std::strtoul(line.c_str() + 6, nullptr, 10)) / 1024.0;   // KiB -> MiB
        }
        return 0.0;
#endif
    };
    d.per_frame = [&](uint64_t frame, Renderer& r) {
        if (frame >= 100 && frame < 200) h_start = (std::min)(h_start, handle_count());
        if (frame >= 600 && frame < 700) h_end = (std::min)(h_end, handle_count());
        if (frame == 100) mb_start = private_mb();
        if (frame == 699) mb_end = private_mb();
        const PresentMode order[] = {PresentMode::Mailbox, PresentMode::Immediate, PresentMode::FifoRelaxed, PresentMode::Fifo};
        if (frame % 6 == 0) r.set_present_mode(order[(frame / 6) % 4]);
        if (frame % 6 == 3) {
            const int w = 400 + static_cast<int>((frame * 41) % 500);
            const int h = 240 + static_cast<int>((frame * 29) % 300);
            platform::set_window_size(w, h);
        }
    };
    const SceneRunResult r = run_scene(d);
    print_result("recreation soak", r);
    REQUIRE(r.ok);
    std::printf("    %llu swapchains created; lowest handle count %lu (frames 100-199) -> %lu (600-699), private bytes %.2f -> %.2f MiB between frame 100 and 699\n",
                static_cast<unsigned long long>(r.renderer.swapchain_creates), static_cast<unsigned long>(h_start), static_cast<unsigned long>(h_end), mb_start, mb_end);
    CHECK_EQ(r.validation.errors, 0ull);
    CHECK(r.renderer.swapchain_creates >= 200);
    CHECK_EQ(r.memory_end.allocations, 0ull);
    CHECK(h_end <= h_start + 2);
    CHECK(mb_end - mb_start < 8.0);
}

NXTEST(headless_resize_and_present_mode_calls) {
    SceneRunDesc d = base_desc();
    d.frames = 120;
    d.width = 320;
    d.height = 180;
    d.per_frame = [](uint64_t frame, Renderer& r) {
        if (frame % 10 == 3) r.resize_headless(160 + static_cast<uint32_t>(frame % 7) * 40, 90 + static_cast<uint32_t>(frame % 5) * 30);
        if (frame % 15 == 4) r.set_present_mode(static_cast<PresentMode>(frame % 4));
    };
    const SceneRunResult r = run_scene(d);
    print_result("headless resize", r);
    REQUIRE(r.ok);
    CHECK_EQ(r.validation.errors, 0ull);
    CHECK(r.renderer.swapchain_creates > 10);
    CHECK_EQ(r.memory_end.allocations, 0ull);
}

NXTEST(minimise_and_restore) {
    // A visible Wayland window cannot be restored programmatically: xdg-shell has no unminimise request, so
    // SDL_RestoreWindow cannot clear SDL_WINDOW_MINIMIZED once the compositor has minimised the surface. This test
    // therefore checks the visible minimise path (the minimized state is seen and presentation stops) and, when
    // that limitation applies, runs the minimise/restore sequence on a hidden window of the same driver, where
    // SDL's window state machine performs the restore. On X11, Windows and the CTest hidden-window runs the first
    // pass already exercises the complete sequence.
    SceneRunDesc d = base_desc();
    d.headless = false;
    d.frames = 90;
    bool minimised_seen = false;
    bool restore_failed = false;
    bool wayland_visible = false;
    uint64_t calls = 0;   // per_frame runs on every loop pass, also on the passes where nothing could be drawn
    d.per_frame = [&](uint64_t, Renderer&) {
        ++calls;
        auto* w = static_cast<SDL_Window*>(platform::native_window());
        if (calls == 1) {
            const char* driver = SDL_GetCurrentVideoDriver();
            wayland_visible = platform::visible() && driver && std::strcmp(driver, "wayland") == 0;
        }
        if (calls == 20) SDL_MinimizeWindow(w);
        if (calls > 20 && calls < 40 && platform::minimized()) minimised_seen = true;
        if (wayland_visible) {
            if (calls == 40) platform::request_quit();
            return;
        }
        if (calls == 40) SDL_RestoreWindow(w);
        if (calls == 80 && platform::minimized()) {   // the restore did not take: fail instead of waiting forever
            restore_failed = true;
            platform::request_quit();
        }
    };
    const SceneRunResult r = run_scene(d);
    print_result("minimise", r);
    REQUIRE(r.ok);
    CHECK_EQ(r.validation.errors, 0ull);
    CHECK_MSG(!restore_failed, "the window stayed minimised after SDL_RestoreWindow");
    CHECK_MSG(minimised_seen, "SDL did not report the window as minimized");
    CHECK(r.renderer.skipped > 0);
    if (!wayland_visible) {
        CHECK_EQ(r.frames, 90ull);
        return;
    }

    std::printf("    visible Wayland window minimised: %llu frames drawn before it stopped, %llu passes skipped\n",
                static_cast<unsigned long long>(r.frames), static_cast<unsigned long long>(r.renderer.skipped));
    SceneRunDesc h = base_desc();
    h.headless = false;
    h.window_hidden = true;   // SDL handles programmatic minimize/restore deterministically here
    h.frames = 90;
    minimised_seen = false;
    restore_failed = false;
    calls = 0;
    h.per_frame = [&](uint64_t, Renderer&) {
        ++calls;
        auto* w = static_cast<SDL_Window*>(platform::native_window());
        if (calls == 20) SDL_MinimizeWindow(w);
        if (calls == 40) SDL_RestoreWindow(w);
        if (calls > 20 && calls < 40 && platform::minimized()) minimised_seen = true;
        if (calls == 80 && platform::minimized()) {
            restore_failed = true;
            platform::request_quit();
        }
    };
    const SceneRunResult hr = run_scene(h);
    print_result("minimise+restore (hidden)", hr);
    REQUIRE(hr.ok);
    CHECK_EQ(hr.validation.errors, 0ull);
    CHECK_MSG(!restore_failed, "the hidden window stayed minimised after SDL_RestoreWindow");
    CHECK_MSG(minimised_seen, "SDL did not report the hidden window as minimized");
    CHECK(hr.renderer.skipped > 0);
    CHECK_EQ(hr.frames, 90ull);
}

NXTEST(fullscreen_toggle_recreates_the_swapchain) {
    SceneRunDesc d = base_desc();
    d.headless = false;
    d.frames = 120;
    d.width = 640;
    d.height = 360;
    uint32_t windowed_w = 0, full_w = 0;
    bool toggled = false, fullscreen_seen = false, windowed_again = false, visible_seen = false;
    d.per_frame = [&](uint64_t frame, Renderer& r) {
        if (frame == 20) windowed_w = r.extent().width;
        if (frame == 30) toggled = platform::set_fullscreen(platform::FullscreenMode::Borderless);
        if (frame == 60) {
            full_w = r.extent().width;
            fullscreen_seen = platform::fullscreen_mode() == platform::FullscreenMode::Borderless;
            visible_seen = platform::visible();
        }
        if (frame == 70) platform::set_fullscreen(platform::FullscreenMode::Windowed);
        if (frame == 100) windowed_again = platform::fullscreen_mode() == platform::FullscreenMode::Windowed;
    };
    const SceneRunResult r = run_scene(d);
    print_result("fullscreen", r);
    REQUIRE(r.ok);
    CHECK_EQ(r.validation.errors, 0ull);
    std::printf("    windowed width %u, borderless width %u (toggle %s)\n", windowed_w, full_w, toggled ? "ok" : "refused");
    if (!toggled) {
        nxtest::skip("SDL refused fullscreen on this hidden window");
        return;
    }
    CHECK(fullscreen_seen);
    CHECK(windowed_again);
    if (!visible_seen) {
        // A hidden window reports fullscreen but keeps its size: there is nothing for the swapchain to follow. Set
        // NXRT_GFX_HIDDEN=0 (windows are then shown, and the monitor flashes) to check the size as well.
        std::printf("    window hidden: size follow-up not checked\n");
        return;
    }
    CHECK(full_w != windowed_w);
    CHECK(r.renderer.swapchain_creates >= 3);
}

namespace {

std::string read_text(const std::string& path) {
    std::ifstream f(path, std::ios::binary);
    std::stringstream ss;
    ss << f.rdbuf();
    return ss.str();
}

// Starts this exe as `--child <mode> "<report>"` and waits up to 60 s: CreateProcess on Windows, fork and execv elsewhere.
bool run_child(const char* mode, const std::string& report, DWORD* exit_code) {
    char exe[MAX_PATH * 4] = {};
    if (GetModuleFileNameA(nullptr, exe, sizeof exe) == 0) return false;
#ifdef _WIN32
    const std::string cmd = std::string("\"") + exe + "\" --child " + mode + " \"" + report + "\"";
    std::vector<char> cmdline(cmd.begin(), cmd.end());
    cmdline.push_back('\0');
    STARTUPINFOA si{};
    si.cb = sizeof si;
    PROCESS_INFORMATION pi{};
    if (!CreateProcessA(exe, cmdline.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    const bool finished = WaitForSingleObject(pi.hProcess, 60000) == WAIT_OBJECT_0;
    if (!finished) TerminateProcess(pi.hProcess, 1);
    else GetExitCodeProcess(pi.hProcess, exit_code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return finished;
#else
    const std::string report_arg = report;
    char* const argv[] = {exe, const_cast<char*>("--child"), const_cast<char*>(mode), const_cast<char*>(report_arg.c_str()),
                          nullptr};
    const pid_t pid = fork();
    if (pid < 0) return false;
    if (pid == 0) {
        execv(exe, argv);
        _exit(127);   // the child could not start the same executable
    }
    int status = 0;
    for (int waited_ms = 0; waited_ms < 60000; waited_ms += 100) {
        const pid_t done = waitpid(pid, &status, WNOHANG);
        if (done == pid) {
            if (!WIFEXITED(status)) return false;
            *exit_code = static_cast<DWORD>(WEXITSTATUS(status));
            return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
    kill(pid, SIGKILL);
    waitpid(pid, &status, 0);
    return false;
#endif
}

}  // namespace

// The report alone, without a GPU: it must name the reason, the call site, the presented frame count and the memory evidence.
NXTEST(device_lost_report_names_the_loss_and_the_memory_evidence) {
    const std::string text = device_lost_report("vkWaitForFences (frame slot)", VK_ERROR_DEVICE_LOST, 410785);
    CHECK_MSG(text.find("GPU DEVICE LOST (reason: VK_ERROR_DEVICE_LOST)") != std::string::npos, "the report does not name the loss");
    CHECK_MSG(text.find("vkWaitForFences (frame slot) returned -4 after 410785 presented frames") != std::string::npos,
              "the call site or the presented frame count is missing");
    CHECK_MSG(text.find("Video memory:") != std::string::npos, "the video-memory line is missing");
    CHECK_MSG(text.find("--- Gauges ---") != std::string::npos, "the gauge section is missing");
    CHECK_MSG(text.find("--- Vulkan Video Memory (VMA) ---") != std::string::npos, "the VMA section is missing");
    CHECK_MSG(text.find("--- Thread Registry ---") != std::string::npos, "the thread registry is missing");
}

// Forced loss through the real detection path: the frame-slot fence wait reports VK_ERROR_DEVICE_LOST after 20 submitted frames.
// A lost device stops this process (exit code 5); the parent checks that it did and reads the report.
NXTEST_CHILD(gfx_forced_device_lost) {
    if (argc < 1) return 90;
    nxrt::CrashOptions o;
    o.report_path = argv[0];
    o.terminate = false;
    nxrt::crash_install(o);
    _putenv_s("NXRT_GFX_FORCE_DEVICE_LOST", "20");
    SceneRunDesc d;
    d.headless = true;
    d.frames = 200;
    d.width = 320;
    d.height = 180;
    const SceneRunResult r = run_scene(d);
    std::fprintf(stderr, "scene finished without the forced loss: ok=%d error=%s\n", r.ok ? 1 : 0, r.error.c_str());
    return r.ok ? 92 : 91;   // 91: no device on this host; 92: the forced loss did not fire
}

NXTEST(a_forced_device_lost_stops_the_process_and_reports_the_gauges) {
    char dir[MAX_PATH] = {};
    GetTempPathA(sizeof dir, dir);
    const std::string report = std::string(dir) + "nxrt_gfx_lost_" + std::to_string(GetCurrentProcessId()) + ".txt";
    DeleteFileA(report.c_str());
    DWORD code = 0;
    REQUIRE(run_child("gfx_forced_device_lost", report, &code));
    const std::string text = read_text(report);
    DeleteFileA(report.c_str());
    if (code == 91) {
        nxtest::skip("no Vulkan device for the forced-loss scene");
        return;
    }
    CHECK_EQ(code, 5u);   // device_lost() is [[noreturn]]: anything else means the process did not take that path
    CHECK_MSG(text.find("GPU DEVICE LOST") != std::string::npos, "the child did not write the device-lost report");
    CHECK_MSG(text.find("presented frames") != std::string::npos, "the report does not say how many frames were presented");
    CHECK_MSG(text.find("vk.memory_bytes:") != std::string::npos, "the Vulkan memory gauge is missing");
    CHECK_MSG(text.find("vk.images:") != std::string::npos, "the Vulkan image gauge is missing");
    CHECK_MSG(text.find("--- Vulkan Video Memory (VMA) ---") != std::string::npos, "the VMA section is missing");
}

// Bounded soak: at 60 fps for 180 frames with a 0.5 s sample period, the sampler writes a handful of lines, and every line carries
// the process memory fields plus the live GPU gauges. The bounds keep it a test, not an open-ended soak.
NXTEST(bounded_soak_records_memory_and_gpu_gauges) {
    char dir[MAX_PATH] = {};
    GetTempPathA(sizeof dir, dir);
    const std::string path = std::string(dir) + "nxrt_gfx_soak_" + std::to_string(GetCurrentProcessId()) + ".jsonl";
    std::remove(path.c_str());
    nxrt::config_set("diag", "soak_csv", path.c_str());
    nxrt::config_set("diag", "soak_interval_s", "0.5");
    nxrt::soak_start();
    SceneRunDesc d = base_desc();
    d.headless = true;
    d.width = 320;
    d.height = 180;
    d.frames = 180;
    d.target_fps = 60;
    const SceneRunResult r = run_scene(d);
    std::this_thread::sleep_for(std::chrono::milliseconds(600));
    nxrt::soak_stop();
    nxrt::config_set("diag", "soak_csv", "");
    std::ifstream f(path);
    std::string line;
    std::vector<std::string> lines;
    while (std::getline(f, line))
        if (!line.empty()) lines.push_back(line);
    f.close();
    std::remove(path.c_str());
    if (!r.ok) {
        nxtest::skip(r.error.c_str());
        return;
    }
    CHECK_EQ(r.frames, 180ull);
#ifndef _WIN32
    // The soak CSV sampler has no POSIX backend (src/diag/gauge_posix.cpp: soak_start and soak_stop do nothing;
    // runtime/docs/LINUX.md lists the soak CSV among the absent diagnostics), so it writes no line here. This case
    // used to read the empty list after failing the size check, and that read is what crashed it.
    if (lines.empty()) {
        nxtest::skip("the soak CSV sampler is a Windows-only diagnostic, so it writes no line on Linux");
        return;
    }
#endif
    CHECK_MSG(lines.size() >= 3, "the sampler wrote too few lines for a 3 s run");
    CHECK_MSG(lines.size() <= 20, "the sampler wrote more lines than the bounded run allows");
    // Too few lines is already a failure with its own message: reading the last line then would report the same thing
    // again from an empty list, which is undefined behaviour.
    if (lines.size() < 3) return;
    const std::string& last = lines.back();
    CHECK_MSG(last.find("\"ws\":") != std::string::npos, "working set missing");
    CHECK_MSG(last.find("\"private\":") != std::string::npos, "private bytes missing");
    CHECK_MSG(last.find("\"vk.memory_bytes\":") != std::string::npos, "the Vulkan memory gauge is missing");
    CHECK_MSG(last.find("\"vk.images\":") != std::string::npos, "the Vulkan image gauge is missing");
    bool live_gpu = false;
    for (const auto& l : lines)
        if (l.find("\"vk.images\":0") == std::string::npos && l.find("\"vk.images\":") != std::string::npos) live_gpu = true;
    CHECK_MSG(live_gpu, "no sample saw a live Vulkan image count");
}

