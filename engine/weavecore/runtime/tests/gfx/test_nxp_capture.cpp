// SPDX-License-Identifier: GPL-3.0-or-later
// nxp.capture end to end on a real renderer: the request is served by the
// renderer's presented-frame screenshot path, the completion hook resolves the
// request id, and the PNG on disk is the frame that was presented.
//
// Not a window test: the headless scene still reads the presented frame back,
// which is the same code path a windowed run uses.
#include <cstdio>
#include <string>
#include <vector>

#include "nxrt/gfx.h"
#include "nxrt/mod_nxp.h"
#include "gfx_test_util.h"

NXTEST_GROUP(gfx_nxp_capture)

using namespace gfxtest;
using namespace nxrt::nxmod;

NXTEST(a_capture_request_writes_a_png_of_the_presented_frame) {
    SceneRunDesc d = base_desc();
    d.headless = true;
    d.width = 320;
    d.height = 180;
    d.frames = 40;
    // The PNG encode runs on a worker after the frame that captured it. An
    // unthrottled headless scene runs thousands of frames per second, so pace it
    // at 60 fps: the scene lasts long enough for the write to resolve before the
    // renderer goes away (unbinding cancels what is still pending).
    d.target_fps = 60;
    const std::string path = "nxp_capture_test.png";
    std::remove(path.c_str());

    uint32_t id = 0;
    int final_state = -1;
    bool unbound = false;
    d.per_frame = [&](uint64_t frame, Renderer& r) {
        if (frame == 0) nxp_capture_bind_renderer(&r);
        if (frame == 2) id = nxp::capture_request(path.c_str());
        if (id) {
            const int s = nxp::capture_status(id);
            if (s == nxp::kCaptureWritten || s == nxp::kCaptureFailed) final_state = s;
        }
        if (!unbound && (final_state != -1 || frame + 1 >= d.frames)) {
            nxp_capture_unbind_renderer(&r);
            unbound = true;
        }
    };
    const SceneRunResult res = run_scene(d);
    print_result("nxp.capture", res);
    std::printf("    request %u -> state %d\n", id, final_state);
    REQUIRE(res.ok);
    CHECK(id != 0);
    CHECK_EQ(final_state, nxp::kCaptureWritten);

    std::vector<uint8_t> px;
    uint32_t w = 0, h = 0;
    REQUIRE(load_png_rgba(path, &px, &w, &h));
    CHECK_EQ(w, static_cast<uint32_t>(d.width));
    CHECK_EQ(h, static_cast<uint32_t>(d.height));
    CHECK_EQ(px.size(), static_cast<size_t>(w) * h * 4);
    std::remove(path.c_str());
}

NXTEST(capture_is_not_advertised_without_a_renderer) {
    // The service is process-wide: after the renderer above unbinds, a lookup
    // must answer NULL rather than hand out a table that cannot capture.
    CHECK(nxp::capture_table() == nullptr);
    CHECK_EQ(nxp::capture_request("no_renderer.png"), 0u);
}
