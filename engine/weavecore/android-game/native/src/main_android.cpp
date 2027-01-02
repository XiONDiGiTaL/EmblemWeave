// SPDX-License-Identifier: GPL-3.0-or-later
// SDL_main entry of the EmblemWeave Android game host (WeaveCore runtime) (com.emblemweave.game).
//
// PC-assisted game build (NXRT_ANDROID_GAME_LIFTED): the six lifted module archives are compiled for
// arm64-v8a with the NDK and linked into libmain.so with weavecore_main.cpp. This entry locates the
// app-private game data (or a PC-staged dump), builds the weavecore_run command line and enters the game.
//
// Without lifted sources the same host keeps the milestone C/D graphics-shell test scene
// (nxrt::gfx::run_scene) so the runtime and swapchain path can still be built and checked.
#include <SDL3/SDL.h>
#include <SDL3/SDL_main.h>

#include <android/log.h>

#include <cstdio>
#include <cstring>
#include <filesystem>
#include <string>
#include <system_error>
#include <vector>

#include "gpu_android.h"
#include "nxrt/log.h"
#include "nxrt/nvn.h"
#include "nxrt/scene.h"

#ifdef NXRT_ANDROID_GAME_LIFTED
extern "C" int weavecore_android_main(int argc, char** argv);
#endif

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

// Runtime GPU gate: probe the Android Vulkan loader before any game/runtime init, log the full
// diagnostic to logcat and app storage, and stop startup when no usable Vulkan 1.3 GPU exists.
bool check_gpu_or_report(std::string* error) {
    if (emblemweave::android_gpu::android_gpu_ready(error)) return true;
    const std::string msg = error ? *error : "Vulkan 1.3 is not available on this device.";
    __android_log_print(ANDROID_LOG_ERROR, "EmblemWeaveGame", "GPU startup check failed:\n%s", msg.c_str());
    const char* base = SDL_GetAndroidInternalStoragePath();
    if (base && *base) {
        const std::string dir = std::string(base) + "/EmblemWeave";
        std::error_code ec;
        std::filesystem::create_directories(dir, ec);
        if (FILE* f = std::fopen((dir + "/nxrt_android_error.txt").c_str(), "w")) {
            std::fputs(msg.c_str(), f);
            std::fputc('\n', f);
            std::fclose(f);
        }
    }
    return false;
}

#ifdef NXRT_ANDROID_GAME_LIFTED
bool path_is_file(const std::string& path) {
    std::error_code ec;
    return std::filesystem::is_regular_file(path, ec);
}

bool path_is_dir(const std::string& path) {
    std::error_code ec;
    return std::filesystem::is_directory(path, ec);
}

// The runtime accepts an extracted RomFS folder, a .nup package (read in place through its table), or
// a symlink (the launcher's live/<name>.nup link) as the RomFS source.
bool has_romfs(const std::string& game_dir) {
    return path_is_dir(game_dir + "/romfs") || path_is_file(game_dir + "/romfs") || path_is_file(game_dir + "/romfs.nup");
}

bool has_game_data(const std::string& game_dir) {
    return path_is_dir(game_dir + "/exefs") && has_romfs(game_dir);
}

// Look for the staged layout the launcher uses (EmblemWeave/source/game) first, then the shorter
// layouts used by PC-staged dumps. The internal files folder is always writable; the external
// app-specific folder is where `adb push` puts a dump for the separate game package.
std::string find_game_dir(std::vector<std::string>* checked) {
    if (const char* env = SDL_getenv("WEAVECORE_ANDROID_GAME_DIR"); env && *env) {
        std::string dir = env;
        checked->push_back(dir);
        if (has_game_data(dir)) return dir;
    }
    const char* roots[] = {SDL_GetAndroidInternalStoragePath(), SDL_GetAndroidExternalStoragePath()};
    for (const char* base : roots) {
        if (!base || !*base) continue;
        const std::string suffixes[] = {"/EmblemWeave/source/game", "/EmblemWeave/game", "/EmblemWeave", ""};
        for (const std::string& suffix : suffixes) {
            std::string dir = std::string(base) + suffix;
            checked->push_back(dir);
            if (has_game_data(dir)) return dir;
        }
    }
    return {};
}

// Build the weavecore command line and enter the lifted game. Returns the process exit code.
int run_lifted_game() {
    std::string internal = SDL_GetAndroidInternalStoragePath() ? SDL_GetAndroidInternalStoragePath() : "";
    std::string data_dir = internal.empty() ? "" : internal + "/EmblemWeave";
    if (!data_dir.empty()) {
        std::error_code ec;
        std::filesystem::create_directories(data_dir, ec);
    }

    std::vector<std::string> checked;
    const std::string game_dir = find_game_dir(&checked);
    if (game_dir.empty()) {
        std::string msg = "No game data found. Expected exefs/ and romfs/ (or a romfs .nup) under one of:";
        for (const std::string& p : checked) msg += "\n  " + p;
        msg += "\nOpen EmblemWeave Runtime and import a .nup package or an extracted dump folder with the in-app import screen, "
               "or stage the ExeFS (with an uncompressed main) and the .nup or extracted RomFS in the app's files folder.";
        __android_log_print(ANDROID_LOG_ERROR, "EmblemWeaveGame", "%s", msg.c_str());
        if (!data_dir.empty()) {
            if (FILE* f = std::fopen((data_dir + "/nxrt_android_error.txt").c_str(), "w")) {
                std::fputs(msg.c_str(), f);
                std::fputc('\n', f);
                std::fclose(f);
            }
        }
        return 2;
    }

    // The ExeFS main must be the uncompressed NSO. The dump's copy is ZBIC-compressed; weavecore_run
    // reports that clearly if a compressed file was staged, so pass the folder through unchanged.
    const std::string exefs = game_dir + "/exefs";
    std::string romfs = game_dir + "/romfs";
    if (!path_is_dir(romfs) && !path_is_file(romfs) && path_is_file(game_dir + "/romfs.nup")) romfs = game_dir + "/romfs.nup";

    const std::string log_path = data_dir.empty() ? "" : data_dir + "/nxrt_android.log";
    const std::string ini_path = data_dir.empty() ? "" : data_dir + "/emblemweave.ini";

    std::vector<std::string> args = {"weavecore", "--exefs", exefs, "--romfs", romfs};
    if (!ini_path.empty()) {
        args.push_back("--ini");
        args.push_back(ini_path);
    }
    if (!log_path.empty()) {
        args.push_back("--log");
        args.push_back(log_path);
    }
    std::vector<char*> argv;
    argv.reserve(args.size() + 1);
    for (std::string& a : args) argv.push_back(a.data());
    argv.push_back(nullptr);

    __android_log_print(ANDROID_LOG_INFO, "EmblemWeaveGame",
                        "PC-assisted lifted game starting: exefs=%s romfs=%s log=%s ini=%s", exefs.c_str(), romfs.c_str(), log_path.c_str(),
                        ini_path.c_str());
    // Install the logcat sink before nxrt::init() opens the log file so init and fatal-boot lines reach
    // logcat too; weavecore_run reapplies it after init in case a future log setup replaces the sink.
    nxrt::log_set_sink(&android_log_sink, nullptr);
    const int code = weavecore_android_main(static_cast<int>(args.size()), argv.data());
    __android_log_print(ANDROID_LOG_INFO, "EmblemWeaveGame", "lifted game returned exit code %d", code);
    return code;
}
#endif

}  // namespace

#ifdef NXRT_ANDROID_GAME_LIFTED
// Reapplied by weavecore_run after nxrt::init(); the same sink is also installed before entry so init logs reach logcat.
extern "C" void weavecore_android_log_hook() { nxrt::log_set_sink(&android_log_sink, nullptr); }
#endif

extern "C" int SDLCALL SDL_main(int argc, char* argv[]) {
    (void)argc;
    (void)argv;

    std::string gpu_error;
    if (!check_gpu_or_report(&gpu_error)) return 3;

#ifdef NXRT_ANDROID_GAME_LIFTED
    // run_lifted_game installs the logcat sink, then weavecore_run calls nxrt::init() to open the log file
    // named by --log and enter the lifted game.
    return run_lifted_game();
#else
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
#endif
}
