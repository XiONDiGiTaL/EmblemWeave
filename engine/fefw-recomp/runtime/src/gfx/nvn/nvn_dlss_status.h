// SPDX-License-Identifier: GPL-3.0-or-later
// Publishes one SDK upscaler evaluation (api_dlss_replay.cpp) to the live render status: the backend the provider
// really ran, the backend the configuration asked for, and, when FSR 4.1.2 was selected but another backend ran, the
// shared FSR 4 fallback reason. Header-only so the gfx tests can exercise it without a GPU.
#pragma once
#include <string>

#include "extras/temporal.h"
#include "nxrt/extras.h"
#include "nxrt/render_status.h"

namespace nxrt::nvn::be::dlss_status {

inline void publish(render_status::Backend ran, bool fsr_backend, extras::UpscaleMode mode, bool auto_configured,
                    int render_w, int render_h, int output_w, int output_h) {
    // For FidelityFX, the provider that ran decides the name (FSR 4.1.2 or 3.1); the Upscaling mode says which one was asked for.
    // Before the first context the same query says FSR 3.1, so the caller reads it only here, after run_sdk made the context.
    render_status::Backend asked = ran;
    if (fsr_backend) {
        asked = mode == extras::UpscaleMode::Fsr4 ? render_status::Backend::Fsr4
              : mode == extras::UpscaleMode::Fsr3 ? render_status::Backend::Fsr3 : ran;
    }
    if (auto_configured) asked = render_status::Backend::Auto;
    render_status::set_upscaler(asked, ran, render_w, render_h, output_w, output_h);
    if (asked == render_status::Backend::Fsr4 && ran != render_status::Backend::Fsr4) {
        const extras::Fsr4Capability capability = extras::temporal_ffx_fsr4_capability();
        const std::string note = extras::fsr4_unavailable_note(capability, extras::Fsr4Note::RuntimeStatus);
        render_status::set_fallback(true, note.c_str());
    }
}

}  // namespace nxrt::nvn::be::dlss_status
