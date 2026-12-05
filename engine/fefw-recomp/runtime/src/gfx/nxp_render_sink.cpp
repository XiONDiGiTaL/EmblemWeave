// SPDX-License-Identifier: GPL-3.0-or-later
// Binds nxp.render (nxrt/mod_nxp.h) to the renderer's frame-end grade.
//
// The service writes the grade into the scene-grade settings and the present
// picture controls, which is what the HDR path reads. On the SDR path nothing
// reads the scene grade, so an accepted grade used to change no pixel. The
// frame-end grade pass already runs there, after everything drew the frame and
// before the capture copy, so the grade is handed to it as well; the capture
// then reads back the graded frame.
#include <functional>

#include "nxrt/extras.h"
#include "nxrt/gfx.h"
#include "nxrt/mod_nxp.h"

namespace nxrt::gfx {
namespace {

Renderer* g_renderer = nullptr;

}  // namespace

void nxp_render_bind_renderer(Renderer* renderer) {
    if (!renderer) return;
    g_renderer = renderer;
    nxrt::nxmod::nxp::render_bind([](bool active, const nxrt::nxmod::nxp::RenderGrade& g) {
        Renderer* const r = g_renderer;
        if (!r) return;
        const bool sdr = r->output_kind() == extras::OutputKind::Sdr8;
        // The frame-end grade carries contrast, saturation, gamma and black; exposure, shadows and highlights have no
        // control in that pass and stay on the scene grade, which is the HDR path's.
        r->set_frame_grade(active && sdr, g.contrast, g.saturation, g.black, g.gamma);
        if (sdr) {
            // Gamma and black are in the frame-end grade now: leaving them on the present picture controls as well
            // would apply them twice on screen while the capture shows one application.
            extras::PictureSettings picture{};
            picture.gamma = 1.0f;
            picture.black = 0.0f;
            extras::set_picture_live(picture);
        }
    });
}

}  // namespace nxrt::gfx
