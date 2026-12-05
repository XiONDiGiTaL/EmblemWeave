// SPDX-License-Identifier: GPL-3.0-or-later
// The smallest plugin that actually calls nxp.render and nxp.capture: it sets a grayscale grade (saturation 0) once the
// game is presenting, asks for one PNG of a frame while that grade is applied, polls the request to completion and
// clears the grade. The PNG is the evidence: a captured frame with equal R, G and B came through the grade.
//
// Build (clang-cl from the runtime's toolchain):
//   clang-cl /LD /O2 /std:c++17 /I <runtime>\include probe.cpp /link /OUT:nxp_probe.dll
// Install: the DLL and emblemweave.json as a folder under data\play\mods.
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>

#if defined(_WIN32)
#define NXMOD_EXPORT extern "C" __declspec(dllexport)
#else
#define NXMOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

#include "nxrt/mod_api.h"
#include "nxrt/mod_nxp.h"

namespace {

const NxModApi* g_api = nullptr;
const nxrt::nxmod::nxp::RenderTable* g_render = nullptr;
const nxrt::nxmod::nxp::CaptureTable* g_capture = nullptr;
std::string g_png;
uint32_t g_capture_id = 0;
int g_last_status = -1;
int g_frame = 0;

void say(const char* fmt, ...) {
    if (!g_api || !g_api->log) return;
    char text[512];
    va_list args;
    va_start(args, fmt);
    std::vsnprintf(text, sizeof text, fmt, args);
    va_end(args);
    g_api->log(g_api, 2, text);   // 2 = info
}

// The captures are spread over the run: the first frames of the game are black, so a single early capture proves
// nothing about the grade. Three files, the last one well into the scene.
// The first three are graded; the fourth asks for a capture after the grade was cleared, so one run shows the same
// frame both ways and the difference is the grade, not the scene.
constexpr int kCaptureFrames[] = {120, 360, 600, 840};
constexpr int kGradedCaptures = 3;
int g_next_capture = 0;

void on_frame(Ctx*, void*) {
    ++g_frame;
    const bool capture_now = g_next_capture < 4 && g_frame == kCaptureFrames[g_next_capture];
    if (capture_now && g_render) {
        nxrt::nxmod::nxp::RenderGrade grade{};
        grade.size = nxrt::nxmod::nxp::kRenderGradeSize;
        grade.version = 1;
        grade.exposure = 0.0f;
        grade.contrast = 1.0f;
        grade.saturation = 0.0f;   // grayscale: the captured PNG must have R == G == B
        grade.shadows = 1.0f;
        grade.highlights = 1.0f;
        grade.gamma = 1.0f;
        grade.black = 0.0f;
        grade.enabled = 1;

        if (g_next_capture < kGradedCaptures) {
            // set_grade answers 1 when it took the grade and 0 when it refused it (the host logs why).
            const int rc = g_render->set_grade(&grade);
            say("probe: nxp.render caps=0x%x set_grade(saturation=0) -> %d", g_render->capabilities(), rc);
            if (rc == 0) return;
        }
        if (g_capture) {
            // One request is in the renderer at a time, so a second one waits for the first to report.
            if (g_capture_id == 0) {
                const std::string path = g_png + std::to_string(g_next_capture + 1) + ".png";
                g_capture_id = g_capture->request_png(path.c_str());
                say("probe: nxp.capture request_png(\"%s\") -> id %u", path.c_str(), g_capture_id);
                ++g_next_capture;
            }
        }
    }
    if (g_capture_id && g_capture) {
        const int st = g_capture->status(g_capture_id);
        if (st != g_last_status) {
            g_last_status = st;
            say("probe: capture %u status %d (1 pending, 2 written, 3 failed)", g_capture_id, st);
        }
        if (st == nxrt::nxmod::nxp::kCaptureWritten || st == nxrt::nxmod::nxp::kCaptureFailed) {
            g_capture_id = 0;
            // The grade stays on until every capture is done, so each PNG is a graded frame.
            if (g_next_capture >= kGradedCaptures) {
                say("probe: capture %s; clearing the grade", st == nxrt::nxmod::nxp::kCaptureWritten ? "written" : "failed");
                g_render->clear_grade();
            }
        }
    }
}

}  // namespace

NXMOD_EXPORT int nxmod_init(const NxModApi* api, const char* mod_dir) {
    g_api = api;
    if (!api || api->version < 6) {
        say("probe: the host's mod API is version %u, nxp needs 6", api ? api->version : 0u);
        return 1;
    }
    g_render = static_cast<const nxrt::nxmod::nxp::RenderTable*>(
        api->get_interface(api, nxrt::nxmod::nxp::kRenderName, nxrt::nxmod::nxp::kVersion));
    g_capture = static_cast<const nxrt::nxmod::nxp::CaptureTable*>(
        api->get_interface(api, nxrt::nxmod::nxp::kCaptureName, nxrt::nxmod::nxp::kVersion));
    say("probe: nxp.render %s, nxp.capture %s", g_render ? "present" : "absent", g_capture ? "present" : "absent");
    if (!g_render) return 1;

    g_png = mod_dir && *mod_dir ? std::string(mod_dir) + "/nxp_render_capture" : std::string("nxp_render_capture");
    api->on_frame(&on_frame, nullptr);
    return 0;
}
