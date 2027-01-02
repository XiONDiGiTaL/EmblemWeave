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
        // The frame-end grade already applied contrast, saturation, black and
        // gamma on SDR. Hide only those four from the present picture step so
        // they are not applied twice, without touching the user's live controls,
        // temperature/tint/vibrance/sharpen or packed native effects.
        extras::set_picture_grade_override(active && sdr);
    });
    nxrt::nxmod::nxp::graphics_bind([renderer]() {
        nxrt::nxmod::nxp::GraphicsFrame f{};
        const VkExtent2D extent = renderer->extent();
        f.width = extent.width;
        f.height = extent.height;
        switch (renderer->output_kind()) {
            case extras::OutputKind::Sdr8: f.output = nxrt::nxmod::nxp::kGraphicsOutputSdr8; break;
            case extras::OutputKind::Hdr10: f.output = nxrt::nxmod::nxp::kGraphicsOutputHdr10; break;
            case extras::OutputKind::ScRgb: f.output = nxrt::nxmod::nxp::kGraphicsOutputScrgb; break;
        }
        f.known = f.width > 0 && f.height > 0;
        return f;
    });
}

}  // namespace nxrt::gfx
