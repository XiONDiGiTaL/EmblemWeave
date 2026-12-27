// SPDX-License-Identifier: GPL-3.0-or-later
// SDL_main entry of the fefw-recomp Android game host (com.emblemweave.game). It runs the graphics shell's test scene
// (nxrt::gfx::run_scene) on the full runtime and nxrt_gfx: SDL3 Android window/Vulkan surface, Vulkan 1.3 device, swapchain
// creation and recreation, ImGui-free test scene. The Android lifecycle (background: swapchain/VkSurfaceKHR released and
// audio paused; resume: new VkSurfaceKHR from the new ANativeWindow, swapchain rebuilt) is handled by platform.cpp,
// vk_renderer.cpp and scene_runner.cpp.
//
// This is a runtime/graphics shell, not the lifted game: fefw.exe needs the six lifted game modules, which are built for the
// host and are not part of this app.
#include <SDL3/SDL.h>
#include <SDL3/SDL_main.h>

#include <android/log.h>

#include <string>

#include "nxrt/log.h"
#include "nxrt/nvn.h"
#include "nxrt/scene.h"

namespace {

void android_log_sink(nxrt::LogLevel level, const char* line, void*) {
    int prio = ANDROID_LOG_INFO;
    switch (level) {
        case nxrt::LogLevel::Error: prio = ANDROID_LOG_ERROR; break;
        case nxrt::LogLevel::Warn: prio = ANDROID_LOG_WARN; break;
        case nxrt::LogLevel::Info: prio = ANDROID_LOG_INFO; break;
        case nxrt::LogLevel::Debug: prio = ANDROID_LOG_DEBUG; break;
        case nxrt::LogLevel::Trace: prio = ANDROID_LOG_VERBOSE; break;
    }
    __android_log_write(prio, "EmblemWeaveGame", line);
}

}  // namespace

extern "C" int SDLCALL SDL_main(int argc, char* argv[]) {
    (void)argc;
    (void)argv;

    // Log to logcat and to the app's private files folder so `adb logcat -s EmblemWeaveGame` and `run-as com.emblemweave.game`
    // both show the lifecycle and swapchain lines.
    std::string log_path;
    const char* base = SDL_GetAndroidInternalStoragePath();
    if (base && *base) log_path = std::string(base) + "/nxrt_android.log";
    nxrt::LogOptions lo;
    lo.path = log_path.empty() ? "" : log_path.c_str();
    lo.level = nxrt::LogLevel::Info;
    lo.to_stderr = true;
    lo.max_mb = 8;
    lo.backups = 1;
    nxrt::log_init(lo);
    nxrt::log_set_sink(&android_log_sink, nullptr);
    nxrt::log_set_thread_name("main");
    NXLOG_I("android-game", "SDL_main starting (SDL %d.%d.%d, %s)", SDL_VERSIONNUM_MAJOR(SDL_GetVersion()),
            SDL_VERSIONNUM_MINOR(SDL_GetVersion()), SDL_VERSIONNUM_MICRO(SDL_GetVersion()), NXRT_HOST_NAME);

    nxrt::nvn::install();

    nxrt::gfx::SceneRunDesc d;
    d.headless = false;
    d.frames = 0;                 // run until SDL_EVENT_QUIT / TERMINATING (back gesture, activity destroyed)
    d.width = 1280;               // screen coordinates; Android uses the real surface size for pixels and swapchain
    d.height = 720;
    d.present_mode = nxrt::gfx::PresentMode::Fifo;
    d.target_fps = 0;             // paced by the display (FIFO)
    const nxrt::gfx::SceneRunResult r = nxrt::gfx::run_scene(d);
    if (!r.ok) {
        NXLOG_E("android-game", "graphics shell failed: %s", r.error.c_str());
        nxrt::log_shutdown();
        return 1;
    }
    NXLOG_I("android-game",
            "graphics shell finished: %llu frames, gpu=%s, swapchain creates=%llu, out-of-date=%llu, presents=%llu, validation errors=%llu",
            static_cast<unsigned long long>(r.frames), r.gpu_name.c_str(), static_cast<unsigned long long>(r.renderer.swapchain_creates),
            static_cast<unsigned long long>(r.renderer.out_of_date), static_cast<unsigned long long>(r.renderer.presents),
            static_cast<unsigned long long>(r.validation.errors));
    nxrt::log_shutdown();
    return r.validation.errors ? 3 : 0;
}
