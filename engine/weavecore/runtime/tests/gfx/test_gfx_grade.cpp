// SPDX-License-Identifier: GPL-3.0-or-later
// Frame-end colour grade (prototype): NXRT_GFX_GRADE="contrast,saturation,black,gamma" grades the frame after the scene and the
// overlay drew it, before the screenshot copy and the present. The grade reuses the output pass's encode shader on a scratch copy.
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

#include "gfx_test_util.h"
#include "test_win32.h"

NXTEST_GROUP(gfx_grade)

using namespace gfxtest;

namespace {

bool capture_with_grade(const char* grade, std::vector<uint8_t>* px, uint32_t* w, uint32_t* h) {
    _putenv_s("NXRT_GFX_GRADE", grade);
    SceneRunDesc d = base_desc();
    d.headless = true;
    d.width = 160;
    d.height = 90;
    const bool ok = capture_scene(d, px, w, h);
    _putenv_s("NXRT_GFX_GRADE", "");
    return ok;
}

// The scene has to contain colour for a saturation test to mean anything.
size_t coloured_pixels(const std::vector<uint8_t>& px) {
    size_t n = 0;
    for (size_t i = 0; i + 3 < px.size(); i += 4)
        if (px[i] != px[i + 1] || px[i + 1] != px[i + 2]) ++n;
    return n;
}

}  // namespace

NXTEST(a_saturation_grade_turns_the_presented_frame_grey) {
    std::vector<uint8_t> plain;
    uint32_t pw = 0, ph = 0;
    REQUIRE(capture_with_grade("", &plain, &pw, &ph));
    const size_t colours = coloured_pixels(plain);
    std::printf("    plain: %ux%u, %zu coloured pixels of %zu\n", pw, ph, colours, plain.size() / 4);
    REQUIRE(colours > plain.size() / 16);

    std::vector<uint8_t> grey;
    uint32_t gw = 0, gh = 0;
    REQUIRE(capture_with_grade("1.2,0.0,0.0,1.0", &grey, &gw, &gh));
    REQUIRE(gw == pw && gh == ph);
    REQUIRE(grey.size() == plain.size());
    CHECK_EQ(coloured_pixels(grey), 0u);   // saturation 0: r == g == b in every texel

    size_t changed = 0;
    for (size_t i = 0; i < plain.size(); ++i)
        if (plain[i] != grey[i]) ++changed;
    std::printf("    graded: %zu of %zu bytes changed\n", changed, plain.size());
    CHECK(changed > plain.size() / 20);
}

NXTEST(a_contrast_grade_changes_the_presented_frame) {
    std::vector<uint8_t> plain;
    uint32_t pw = 0, ph = 0;
    REQUIRE(capture_with_grade("", &plain, &pw, &ph));

    std::vector<uint8_t> strong;
    uint32_t sw = 0, sh = 0;
    REQUIRE(capture_with_grade("1.8,1.0,0.0,1.0", &strong, &sw, &sh));
    REQUIRE(strong.size() == plain.size());

    size_t changed = 0;
    for (size_t i = 0; i < plain.size(); ++i)
        if (plain[i] != strong[i]) ++changed;
    CHECK(changed > plain.size() / 20);
}

NXTEST(the_grade_pass_cost_is_measured_against_no_grade) {
    // Same scene, same frame count, one run with the grade and one without: the difference is the copy plus the full-screen triangle.
    constexpr uint64_t kFrames = 200;
    auto run = [](const char* grade) {
        _putenv_s("NXRT_GFX_GRADE", grade);
        SceneRunDesc d = base_desc();
        d.headless = true;
        d.width = 640;
        d.height = 360;
        d.frames = kFrames;
        const auto t0 = std::chrono::steady_clock::now();
        const SceneRunResult r = run_scene(d);
        const auto t1 = std::chrono::steady_clock::now();
        _putenv_s("NXRT_GFX_GRADE", "");
        const double ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
        return std::pair<bool, double>(r.ok, ms);
    };
    const auto plain = run("");
    const auto graded = run("1.2,0.6,0.02,1.0");
    REQUIRE(plain.first);
    REQUIRE(graded.first);
    std::printf("    640x360, %llu frames: %.3f ms/frame plain, %.3f ms/frame graded (%.3f ms more)\n", static_cast<unsigned long long>(kFrames),
                plain.second / kFrames, graded.second / kFrames, (graded.second - plain.second) / kFrames);
    CHECK(graded.second > 0);
}

NXTEST(a_malformed_grade_setting_is_ignored) {
    std::vector<uint8_t> plain;
    uint32_t pw = 0, ph = 0;
    REQUIRE(capture_with_grade("", &plain, &pw, &ph));

    std::vector<uint8_t> broken;
    uint32_t bw = 0, bh = 0;
    REQUIRE(capture_with_grade("contrast=2", &broken, &bw, &bh));
    REQUIRE(broken.size() == plain.size());

    size_t changed = 0;
    for (size_t i = 0; i < plain.size(); ++i)
        if (plain[i] != broken[i]) ++changed;
    CHECK_EQ(changed, 0u);   // the grade stayed off
}
