// SPDX-License-Identifier: GPL-3.0-or-later
// Runtime palette selection for the F1 overlay (declarations in nxrt/ui_theme.h).
//
// The six base schemes mirror apps/emblemweave/src/theme.rs, so the launcher
// and the in-game menu name and colour the same palettes. A custom hue replaces
// only the accent family; the neutral surfaces, ink and body text stay from the
// selected scheme, which is what keeps a yellow or green accent readable.
#include <cctype>
#include <cmath>
#include <cstdlib>
#include <string>

#include "nxrt/config.h"
#include "nxrt/ui_theme.h"

namespace nxrt::ui_theme {
namespace {

struct Scheme {
    ImVec4 bg, bg_deep, panel, surface, surface_hi;
    ImVec4 field, field_hover, field_active;
    ImVec4 line, line_strong;
    ImVec4 ink, body, muted, muted_dim;
    ImVec4 accent, accent_hover, accent_hi, accent_deep;
    ImVec4 ok, warn, bad;
};

const Scheme kXion = {
    rgb(0x050607), rgb(0x07080A), rgb(0x0A0B0D), rgb(0x0C0E11), rgb(0x101318),
    rgb(0x171B22), rgb(0x202631), rgb(0x293446),
    white(0.07f), white(0.14f),
    rgb(0xECEDEF), rgb(0xBDC3CC), rgb(0x8B9099), rgb(0x767D87),
    rgb(0x3F80FF), rgb(0x4D8AFF), rgb(0x79A8FF), rgb(0x1A3D82),
    rgb(0x4FC98C), rgb(0xE6B04F), rgb(0xE55F6A),
};

const Scheme kArcade = {
    rgb(0x0B0716), rgb(0x07040F), rgb(0x110A22), rgb(0x150D2B), rgb(0x1D1238),
    rgb(0x241846), rgb(0x2E1C55), rgb(0x3A236B),
    rgb(0x2A1C4A), rgb(0x3D296B),
    rgb(0xFFF6E0), rgb(0xD3C8F0), rgb(0x8F82B3), rgb(0x6F6590),
    rgb(0xFF2E97), rgb(0xFF52AA), rgb(0x29E3FF), rgb(0x8A1456),
    rgb(0x4DFF9A), rgb(0xFFD23F), rgb(0xFF4D6D),
};

const Scheme kFe = {
    rgb(0x070709), rgb(0x040405), rgb(0x0F1014), rgb(0x15161C), rgb(0x1C1D24),
    rgb(0x1A1B23), rgb(0x262833), rgb(0x333648),
    rgb(0x2C2D38), rgb(0x3A3C4A),
    rgb(0xEEECE6), rgb(0xB4B1AA), rgb(0x7A7772), rgb(0x615E5A),
    rgb(0x2A5BD0), rgb(0x3468E0), rgb(0xE9CD6B), rgb(0x1D48AF),
    rgb(0x7CB37C), rgb(0xD4A04C), rgb(0xC45E5E),
};

const Scheme kEmber = {
    rgb(0x120706), rgb(0x0B0403), rgb(0x1A0A08), rgb(0x220F0C), rgb(0x2A1210),
    rgb(0x2B1511), rgb(0x3A1D17), rgb(0x4A261D),
    rgb(0x3A211D), rgb(0x55322B),
    rgb(0xFFEDE8), rgb(0xD9B3A8), rgb(0x9C7469), rgb(0x7E5C53),
    rgb(0xF97316), rgb(0xFB8A33), rgb(0xFDBA74), rgb(0x9A3D0C),
    rgb(0x6ECF8E), rgb(0xF2B44C), rgb(0xE8626D),
};

const Scheme kVerdant = {
    rgb(0x04120C), rgb(0x020B07), rgb(0x081A12), rgb(0x0C2217), rgb(0x12291F),
    rgb(0x12291F), rgb(0x1B3A2A), rgb(0x244B37),
    rgb(0x21402F), rgb(0x355C46),
    rgb(0xE8FFF4), rgb(0xB4D9C6), rgb(0x7C9989), rgb(0x637D6F),
    rgb(0x10B981), rgb(0x22C793), rgb(0x6EE7B7), rgb(0x0A6B4B),
    rgb(0x5FD39A), rgb(0xE0B45C), rgb(0xD96A6A),
};

const Scheme kFrost = {
    rgb(0x06101A), rgb(0x030A12), rgb(0x0A1724), rgb(0x0E1E2E), rgb(0x142638),
    rgb(0x142638), rgb(0x1D3449), rgb(0x27445D),
    rgb(0x223A50), rgb(0x34536F),
    rgb(0xEAF6FF), rgb(0xB5CCDD), rgb(0x7E97AC), rgb(0x657D92),
    rgb(0x38BDF8), rgb(0x56CBFB), rgb(0xA5E4FF), rgb(0x14628F),
    rgb(0x5BD3A6), rgb(0xE6C05A), rgb(0xE4777F),
};

Palette g_palette = Palette::Xion;
int g_hue = -1;

const Scheme& scheme(Palette value) {
    switch (value) {
        case Palette::Xion: return kXion;
        case Palette::Arcade: return kArcade;
        case Palette::Fe: return kFe;
        case Palette::Ember: return kEmber;
        case Palette::Verdant: return kVerdant;
        case Palette::Frost: return kFrost;
    }
    return kXion;
}

std::string lower(std::string text) {
    for (char& c : text) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return text;
}

// h in degrees, s and v in 0..1. The result is opaque; every accent token the
// menu draws is a solid colour or gets its alpha at the call site.
ImVec4 hsv(double h, double s, double v) {
    const double c = v * s;
    const double x = c * (1.0 - std::fabs(std::fmod(h / 60.0, 2.0) - 1.0));
    const double m = v - c;
    double r = 0, g = 0, b = 0;
    if (h < 60) { r = c; g = x; }
    else if (h < 120) { r = x; g = c; }
    else if (h < 180) { g = c; b = x; }
    else if (h < 240) { g = x; b = c; }
    else if (h < 300) { r = x; b = c; }
    else { r = c; b = x; }
    return ImVec4(static_cast<float>(r + m), static_cast<float>(g + m), static_cast<float>(b + m), 1.0f);
}

void apply_accent(int hue) {
    if (!valid_hue(hue)) return;
    const double h = static_cast<double>(hue);
    accent = hsv(h, 0.66, 0.94);
    accent_hover = hsv(h, 0.58, 1.0);
    accent_hi = hsv(h, 0.42, 1.0);
    accent_deep = hsv(h, 0.82, 0.45);
    accent_soft = with_alpha(accent, 0.12f);
}

void assign(const Scheme& s) {
    bg = s.bg;
    bg_deep = s.bg_deep;
    panel = s.panel;
    surface = s.surface;
    surface_hi = s.surface_hi;
    field = s.field;
    field_hover = s.field_hover;
    field_active = s.field_active;
    line = s.line;
    line_strong = s.line_strong;
    ink = s.ink;
    body = s.body;
    muted = s.muted;
    muted_dim = s.muted_dim;
    accent = s.accent;
    accent_hover = s.accent_hover;
    accent_hi = s.accent_hi;
    accent_deep = s.accent_deep;
    accent_soft = with_alpha(s.accent, 0.12f);
    ok = s.ok;
    warn = s.warn;
    bad = s.bad;
    glass = with_alpha(s.bg, 0.94f);
    shadow = rgb(0x000000, 0.45f);
}

}  // namespace

Palette palette() { return g_palette; }
int hue() { return g_hue; }
bool valid_hue(int value) { return value >= 0 && value <= 359; }

const char* palette_name(Palette value) {
    switch (value) {
        case Palette::Xion: return "XiØN";
        case Palette::Arcade: return "Arcade";
        case Palette::Fe: return "FE";
        case Palette::Ember: return "Ember";
        case Palette::Verdant: return "Verdant";
        case Palette::Frost: return "Frost";
    }
    return "XiØN";
}

Palette palette_from_name(const std::string& name) {
    const std::string value = lower(name);
    if (value == "arcade") return Palette::Arcade;
    if (value == "fe" || value == "emblem") return Palette::Fe;
    if (value == "ember") return Palette::Ember;
    if (value == "verdant") return Palette::Verdant;
    if (value == "frost") return Palette::Frost;
    return Palette::Xion;
}

void apply_palette(Palette value, int hue) {
    g_palette = value;
    g_hue = valid_hue(hue) ? hue : -1;
    assign(scheme(value));
    if (g_hue >= 0) apply_accent(g_hue);
    // The F1 menu changes the palette while it is drawing. Refresh the live
    // style now, not at the next frame, so every widget after this call (and
    // the menu's own style state) uses the scheme that was just selected.
    if (ImGui::GetCurrentContext()) apply_colors(ImGui::GetStyle());
}

void load_from_config() {
    const std::string name = config_get_str("menu", "palette", "xion");
    const int saved_hue = std::atoi(config_get_str("menu", "hue", "-1").c_str());
    apply_palette(palette_from_name(name), saved_hue);
}

namespace {
float menu_px(float v) { return v * ImGui::GetFontSize() / 16.0f; }
}  // namespace

MenuStyleScope::MenuStyleScope() : old(ImGui::GetStyle()) {
    ImGuiStyle& s = ImGui::GetStyle();
    apply(s);
    s.WindowRounding = menu_px(18);
    s.ChildRounding = menu_px(12);
    s.FrameRounding = menu_px(8);
    s.PopupRounding = menu_px(10);
    s.TabRounding = menu_px(8);
    s.GrabRounding = menu_px(8);
    s.ScrollbarRounding = menu_px(8);
    s.WindowBorderSize = 1.0f;
    s.ChildBorderSize = 1.0f;
    s.FrameBorderSize = 1.0f;
    s.TabBarBorderSize = 0.0f;
    s.TabBarOverlineSize = 2.0f;
    s.WindowPadding = ImVec2(menu_px(22), menu_px(18));
    s.FramePadding = ImVec2(menu_px(12), menu_px(7));
    s.ItemSpacing = ImVec2(menu_px(10), menu_px(9));
    s.CellPadding = ImVec2(menu_px(12), menu_px(8));
    s.ScrollbarSize = menu_px(12);
}

MenuStyleScope::~MenuStyleScope() {
    ImGui::GetStyle() = old;
    // The palette can change while a menu is open. Put the caller's geometry back, but keep the live scheme so the play UI and
    // the other overlays do not fall back to the colours from before the menu.
    apply_colors(ImGui::GetStyle());
}

}  // namespace nxrt::ui_theme
