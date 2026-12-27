// SPDX-License-Identifier: GPL-3.0-or-later
// The dedicated Save State Manager overlay page (F1-style ImGui menu, drawn inside the existing overlay).
// Opened from the unused F6 key by default (configurable in save_states.ini or by rebinding here).
#pragma once

namespace nxrt::gfx {
class Overlay;
}

namespace nxrt::play {
// Drawn inside the overlay's ImGui frame while the Save State Manager page is active. Uses the shared F1 theme/style scope, so
// palette, fonts, UI scale, radii, spacing and localization apply automatically.
void draw_save_state_menu(gfx::Overlay& overlay);
}  // namespace nxrt::play
