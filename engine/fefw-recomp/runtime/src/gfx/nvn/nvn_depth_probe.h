// SPDX-License-Identifier: GPL-3.0-or-later
// Test-only frame-end depth snapshot (Trinity issue #2 rendering research, docs/RENDERING.md).
//
// This is not an NXP interface and nothing hands it to a plugin. The renderer calls it from end_frame when
// NXRT_FRAME_END_PROBE is set, so a frame-end hook's depth story is based on what this renderer actually holds at
// frame end: the depth target of the last NVN pass (if the frame had one), its format, sample count, the layout it
// was left in, and whether a pass still has it attached when the frame ends.
#pragma once

#include <cstdint>

namespace nxrt::gfx {

struct DepthAtFrameEnd {
    bool present = false;                // the frame set a depth target at least once
    uint32_t format = 0;                 // VkFormat of the depth image (0 = VK_FORMAT_UNDEFINED)
    uint32_t samples = 0;                // NVN sample count of the depth image
    uint32_t width = 0, height = 0;      // its own image size
    uint32_t layout = 0;                 // VkImageLayout it is left in when the frame ends
    bool attachment_layout = false;      // that layout is DEPTH_STENCIL_ATTACHMENT_OPTIMAL or _READ_ONLY_OPTIMAL
    bool bound = false;                  // a pass with this depth target is still open at frame end
};

// The snapshot for the frame that just ended. Render thread only; safe to call with no frame in flight.
DepthAtFrameEnd nvn_depth_at_frame_end();

}  // namespace nxrt::gfx
