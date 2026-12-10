// SPDX-License-Identifier: GPL-3.0-or-later
// Frame-end probe (Trinity issue #2 rendering research): what a callback at frame end can actually see in this
// renderer, measured headlessly. The probe is test-only (NXRT_FRAME_END_PROBE), not an NXP interface; the runs print
// the values they recorded so docs/RENDERING.md can quote measurements instead of assumptions.
#include <cstdio>
#include <cstdlib>
#include <vector>

#include "gfx_test_util.h"
#include "test_win32.h"
#include "nvn_app.h"
NXTEST_GROUP(gfx_frame_end_probe)

using namespace gfxtest;

NXTEST(frame_end_reports_colour_and_depth_state) {
    _putenv_s("NXRT_FRAME_END_PROBE", "1");
    SceneRunDesc d = base_desc();
    d.headless = true;
    d.width = 640;
    d.height = 360;
    d.frames = 6;
    std::vector<FrameEndProbe> seen;
    d.per_frame = [&](uint64_t frame, Renderer& r) {
        if (frame == 1) r.set_frame_end_probe([&](const FrameEndProbe& p) { seen.push_back(p); });
    };
    const SceneRunResult res = run_scene(d);
    _putenv_s("NXRT_FRAME_END_PROBE", "");
    CHECK_MSG(res.ok, res.error.c_str());
    CHECK(!seen.empty());
    if (seen.empty()) return;

    const FrameEndProbe& p = seen.front();
    std::printf("    synthetic scene, frame %llu: %ux%u colour format %u, hdr %d; depth present %d, format %u, samples %u, %ux%u, layout %u, attachment layout %d, bound %d\n",
                static_cast<unsigned long long>(p.frame_number), p.width, p.height, p.color_format, p.hdr_output ? 1 : 0,
                p.depth_present ? 1 : 0, p.depth_format, p.depth_samples, p.depth_width, p.depth_height, p.depth_layout,
                p.depth_attachment_layout ? 1 : 0, p.depth_bound ? 1 : 0);

    // The presented image is the offscreen target the run asked for, and a real format.
    CHECK_EQ(p.width, 640u);
    CHECK_EQ(p.height, 360u);
    CHECK(p.color_format != 0u);
    // Depth is optional: when the frame had no depth target the snapshot says so instead of inventing values.
    if (p.depth_present) {
        CHECK(p.depth_format != 0u);
        CHECK(p.depth_samples >= 1u);
        CHECK(p.depth_width > 0u);
        CHECK(p.depth_height > 0u);
    } else {
        CHECK_EQ(p.depth_format, 0u);
        CHECK_EQ(p.depth_samples, 0u);
        CHECK(!p.depth_attachment_layout);
        CHECK(!p.depth_bound);
    }
    // One probe per presented frame after registration, all at the run's size.
    CHECK_EQ(seen.size(), 5u);
    for (const FrameEndProbe& q : seen) {
        CHECK_EQ(q.width, 640u);
        CHECK_EQ(q.height, 360u);
    }
}

// A frame that really carries depth: the triangle drawn into a D24S8 target through the NVN front end, so the probe
// records the format, sample count and layout this renderer leaves behind instead of reporting "no depth".
NXTEST(frame_end_reports_a_depth_target) {
    if (!nvnapp::real_data_available()) {
        nxtest::skip("work/shader_cache not found");
        return;
    }
    _putenv_s("NXRT_FRAME_END_PROBE", "1");
    using namespace nvnapp;
    App app;
    App::Opts o;
    o.width = 64;
    o.height = 48;
    REQUIRE(app.init(o));

    App::ShaderBlob vs, fs;
    REQUIRE(App::load_shader("a656883b0cdb8ebc", &vs));   // vertex: gl_Position.xyz = attribute 0
    REQUIRE(App::load_shader("062cfa5657f5388d", &fs));   // fragment: colour (1, 0, 1, 1)
    auto prog = app.make_program({&vs, &fs});
    REQUIRE(prog != nullptr);

    const float verts[] = {-0.5f, -0.5f, 0.0f, 0.5f, -0.5f, 0.0f, 0.0f, 0.5f, 0.0f};
    App::Buf vb = app.make_buffer(sizeof verts, verts);
    auto depth = app.make_texture_2d(NVN_FORMAT_DEPTH24_STENCIL8, 64, 48, 0, 1, false);
    REQUIRE(depth != nullptr);

    std::vector<FrameEndProbe> seen;
    app.rend->set_frame_end_probe([&](const FrameEndProbe& p) { seen.push_back(p); });

    auto cb = app.make_cmdbuf();
    REQUIRE(cb != nullptr);
    NVNcommandBuffer* c = cb->obj.get();
    auto& api = app.api;
    const int idx = app.acquire();
    NVNtexture* targets[] = {app.window_textures[idx]->obj.get()};
    api.nvnCommandBufferBeginRecording(c);
    api.nvnCommandBufferSetRenderTargets(c, 1, targets, nullptr, depth->obj.get(), nullptr);
    api.nvnCommandBufferSetViewport(c, 0, 0, 64, 48);
    api.nvnCommandBufferSetScissor(c, 0, 0, 64, 48);
    const float black[4] = {0, 0, 0, 1};
    api.nvnCommandBufferClearColor(c, 0, black, NVN_CLEAR_COLOR_MASK_RGBA);

    NVNblendState bs;       api.nvnBlendStateSetDefaults(&bs);
    NVNcolorState cs;       api.nvnColorStateSetDefaults(&cs);
    NVNchannelMaskState ms; api.nvnChannelMaskStateSetDefaults(&ms);
    NVNpolygonState ps;     api.nvnPolygonStateSetDefaults(&ps);
    NVNdepthStencilState ds; api.nvnDepthStencilStateSetDefaults(&ds);
    NVNmultisampleState mss; api.nvnMultisampleStateSetDefaults(&mss);
    api.nvnCommandBufferBindBlendState(c, &bs);
    api.nvnCommandBufferBindColorState(c, &cs);
    api.nvnCommandBufferBindChannelMaskState(c, &ms);
    api.nvnCommandBufferBindPolygonState(c, &ps);
    api.nvnCommandBufferBindDepthStencilState(c, &ds);
    api.nvnCommandBufferBindMultisampleState(c, &mss);

    NVNvertexAttribState attr;
    api.nvnVertexAttribStateSetDefaults(&attr);
    api.nvnVertexAttribStateSetFormat(&attr, NVN_FORMAT_RGB32F, 0);
    api.nvnVertexAttribStateSetStreamIndex(&attr, 0);
    NVNvertexStreamState stream;
    api.nvnVertexStreamStateSetDefaults(&stream);
    api.nvnVertexStreamStateSetStride(&stream, 12);
    api.nvnCommandBufferBindVertexAttribState(c, 1, &attr);
    api.nvnCommandBufferBindVertexStreamState(c, 1, &stream);
    api.nvnCommandBufferBindVertexBuffer(c, 0, vb.address, vb.size);
    api.nvnCommandBufferBindProgram(c, prog.get(), NVN_SHADER_STAGE_VERTEX_BIT | NVN_SHADER_STAGE_FRAGMENT_BIT);
    api.nvnCommandBufferDrawArrays(c, NVN_DRAW_PRIMITIVE_TRIANGLES, 0, 3);
    app.end_and_submit(*cb);

    std::vector<uint8_t> px;
    const bool presented = app.present_and_capture(idx, &px);
    _putenv_s("NXRT_FRAME_END_PROBE", "");
    REQUIRE(presented);
    REQUIRE(!seen.empty());
    const FrameEndProbe& p = seen.front();
    std::printf("    NVN triangle with a D24S8 target: %ux%u colour format %u; depth present %d, format %u, samples %u, %ux%u, layout %u, attachment layout %d, bound %d\n",
                p.width, p.height, p.color_format, p.depth_present ? 1 : 0, p.depth_format, p.depth_samples, p.depth_width,
                p.depth_height, p.depth_layout, p.depth_attachment_layout ? 1 : 0, p.depth_bound ? 1 : 0);

    CHECK(p.depth_present);
    CHECK(p.depth_format != 0u);
    CHECK_EQ(p.depth_samples, 1u);
    CHECK_EQ(p.depth_width, 64u);
    CHECK_EQ(p.depth_height, 48u);
    // The frame ends with the pass closed, so depth is no longer attached, but the image is left in an attachment layout.
    CHECK(!p.depth_bound);
    CHECK(p.depth_attachment_layout);
}
