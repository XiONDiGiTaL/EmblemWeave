// SPDX-License-Identifier: GPL-3.0-or-later
// nxp.render v1: host-owned frame effects. A plugin sets parameters; this
// runtime owns the pass, the resources and the ordering. Contract in
// nxrt/mod_nxp.h and Trinity's include/nxp/nxp.h.
//
// The grading parameters are the ones the renderer already applies before its
// tone map (extras::HdrSettings::grade_*), and the appended output controls are
// the present step's picture controls, so this service adds no new GPU work and
// no new resource lifetime: it is the Option C contract over what already runs.
#include "nxrt/mod_nxp.h"

#include <cmath>
#include <functional>
#include <mutex>
#include <utility>

#include "nxrt/extras.h"
#include "nxrt/log.h"

namespace nxrt::nxmod::nxp {
namespace {

constexpr const char* kTag = "nxmod";

std::mutex g_mu;
RenderGrade g_grade{};   // the last accepted parameters
bool g_active = false;   // a grade is applied; false leaves the frame alone
GradeSink g_sink;        // set by the renderer's binding; called under g_mu

bool within(float value, float lo, float hi) { return std::isfinite(value) && value >= lo && value <= hi; }

// The neutral grade, used by clear_grade() and by an `enabled = 0` call: the
// parameters are remembered but the frame is not touched.
RenderGrade neutral() {
    RenderGrade g{};
    g.size = kRenderGradeSize;
    g.version = kVersion;
    g.contrast = 1.0f;
    g.saturation = 1.0f;
    g.shadows = 1.0f;
    g.highlights = 1.0f;
    g.gamma = 1.0f;
    g.enabled = 0;
    return g;
}

// Scene grading runs before the tone map; the output controls run in the present
// step. Contrast and saturation are applied once, by the scene grade, so the
// picture pass is left neutral there rather than grading the same frame twice.
void apply_locked() {
    const RenderGrade g = g_active ? g_grade : neutral();

    extras::Settings settings = extras::settings();
    settings.hdr.grade_exposure = g.exposure;
    settings.hdr.grade_contrast = g.contrast;
    settings.hdr.grade_saturation = g.saturation;
    settings.hdr.grade_shadows = g.shadows;
    settings.hdr.grade_highlights = g.highlights;
    extras::set_settings(settings);

    extras::PictureSettings picture{};
    picture.gamma = g.gamma;
    picture.black = g.black;
    extras::set_picture_live(picture);

    // The settings above are the scene grade and the present picture. A renderer
    // that grades the SDR frame itself listens here, so the accepted parameters
    // also reach the pixels a capture reads back.
    if (g_sink) g_sink(g_active, g);
}

int table_frame_info(RenderFrameInfo* out) {
    // Nothing is bound to a renderer here, so this host cannot describe a frame:
    // it says so rather than filling members with guesses.
    (void)out;
    return 0;
}

int table_set_grade(const RenderGrade* grade) {
    if (!grade || grade->version != kVersion || grade->size < kRenderGradeShortSize) {
        NXLOG_W(kTag, "nxp.render: set_grade rejected, bad argument or size");
        return 0;
    }
    const bool full = grade->size >= kRenderGradeSize;
    if (!within(grade->exposure, -2.0f, 2.0f) || !within(grade->contrast, 0.5f, 1.5f) ||
        !within(grade->saturation, 0.0f, 2.0f) || !within(grade->shadows, 0.5f, 1.5f) ||
        !within(grade->highlights, 0.5f, 1.5f)) {
        NXLOG_W(kTag, "nxp.render: set_grade rejected, a value is out of range");
        return 0;
    }
    float gamma = 1.0f;
    float black = 0.0f;
    if (full) {
        gamma = grade->gamma;
        black = grade->black;
        if (!within(gamma, 0.5f, 2.0f) || !within(black, -0.5f, 0.25f)) {
            NXLOG_W(kTag, "nxp.render: set_grade rejected, an output control is out of range");
            return 0;
        }
    }

    std::lock_guard<std::mutex> lk(g_mu);
    g_grade = neutral();
    g_grade.exposure = grade->exposure;
    g_grade.contrast = grade->contrast;
    g_grade.saturation = grade->saturation;
    g_grade.shadows = grade->shadows;
    g_grade.highlights = grade->highlights;
    g_grade.gamma = gamma;
    g_grade.black = black;
    g_grade.enabled = (!full || grade->enabled != 0) ? 1 : 0;
    g_active = g_grade.enabled != 0;
    apply_locked();
    return 1;
}

void table_clear_grade() {
    std::lock_guard<std::mutex> lk(g_mu);
    g_grade = neutral();
    g_active = false;
    apply_locked();
}

uint32_t table_capabilities() { return kRenderCapGrade | kRenderCapPicture; }

RenderTable g_table{};

}  // namespace

uint32_t render_capabilities() { return table_capabilities(); }

int render_frame_info(RenderFrameInfo* out) { return table_frame_info(out); }

int render_set_grade(const RenderGrade* grade) { return table_set_grade(grade); }

void render_clear_grade() { table_clear_grade(); }

const RenderTable* render_table() {
    static const bool ready = [] {
        g_table.size = kRenderSize;
        g_table.version = kVersion;
        g_table.capabilities = &table_capabilities;
        g_table.frame_info = &table_frame_info;
        g_table.set_grade = &table_set_grade;
        g_table.clear_grade = &table_clear_grade;
        return true;
    }();
    (void)ready;
    return &g_table;
}

void render_bind(GradeSink sink) {
    std::lock_guard<std::mutex> lk(g_mu);
    g_sink = std::move(sink);
    if (g_sink) g_sink(g_active, g_active ? g_grade : neutral());
}

void render_reset_for_tests() {
    std::lock_guard<std::mutex> lk(g_mu);
    g_grade = neutral();
    g_active = false;
    g_sink = nullptr;
}

}  // namespace nxrt::nxmod::nxp
