// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave: the F1 menu (GamePlay::settings_menu, in place of the base settings page and the Diagnostics window).
// notes/menu.md has the design and how it was tested.
//
// One window over the dimmed game, eleven XiØN tabs: Overview, Graphics, Performance, Upscaling, Display & pacing, Audio, Mods, Cheats,
// Advanced (Controls / Game), Diagnostics and System. F1 or Minus + Plus on the pad open
// and close it ([gfx] overlay_key, [gfx] overlay_pad); while it is open the game gets no input (play.cpp holds the keyboard, the mouse and
// the pad back). The mouse clicks and drags as usual; the pad navigates: the d-pad or the left stick moves, left / right change the value of
// the focused row, A opens a list or holds a slider, B goes back (and closes the menu when nothing is open), L / R switch tabs.
//
// Every change is applied at once and saved at once:
//   controls.ini (play mode's settings: window, vsync, frame limit, counter, audio, pad, HDR, picture) goes through UiHost::apply, which the
//   main thread applies at its next frame and writes back (play_config.cpp keeps the file's comments and unknown keys, nxrt::ini_merge);
//   fefw.ini (the game's [fefw] [dlss] [media] ... keys) is written with nxrt::config_write, which changes the value in place and keeps the
//   rest of the file as it is.
// What the runtime can change while running is live. What is read once at start (the game picks its render config once, the upscaler and
// frame generation are set up once, the frame-rate hooks are installed at start) says "restart", and the row shows the value in force until
// then; nothing pretends to be live. A key set by an environment variable (NXRT_...) wins over the file: the row says so and is locked.
#include "fefw_game.h"
#include "fefw_logo_rgba.h"   // the title mark: the official logo as RGBA (tools/make_menu_logo.py)
#include "fefw_presets.h"
#include "fefw_profiles.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <cstdlib>
#include <cfloat>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <iterator>
#include <map>
#include <set>
#include <string>
#include <vector>

#include "nxrt/input.h"
#include "nxrt/log.h"
#include "nxrt/mod_info.h"
#include "nxrt/platform.h"

#if defined(_WIN32)
#include <windows.h>
#include <tlhelp32.h>
#endif

#include "imgui.h"
#include "imgui_internal.h"   // NavMoveRequestCancel: left / right change a value instead of moving the cursor
#include "play_audio_ui.h"
#include "extras/display_state.h"
#include "extras/framegen.h"
#include "extras/framegen_ffx.h"
#include "extras/temporal.h"
#include "nxrt/audio_sink.h"
#include "nxrt/config.h"
#include "nxrt/cpu_info.h"
#include "nxrt/extras.h"
#include "nxrt/frame_limiter.h"
#include "nxrt/gauge.h"
#include "nxrt/gfx.h"
#include "nxrt/input_source.h"
#include "nxrt/jc2_mouse.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/lowlat.h"
#include "nxrt/overlay.h"
#include "nxrt/cheats.h"
#include "nxrt/menu_i18n.h"
#include "nxrt/units.h"
#include "nxrt/mods.h"
#include "nxrt/mod_api.h"   // NXMOD_API_VERSION: the panel's text must not name an old version
#include "nxrt/game_identity.h"
#include "nxrt/mod_panels.h"   // runtime_status: in-memory registration status for the Mods tab
#include "nxrt/perf.h"
#include "nxrt/ui_theme.h"
#include "nxrt/haptic.h"
#include "nxrt/platform.h"
#include "nxrt/render_status.h"
#include "play_selftest.h"   // play::exit_process (Quit game)
#include "play_types.h"
#include "play_ui.h"

namespace nxrt::nvn::be {
const char* dlss_upscaler_in_use();   // nvn/api_dlss_replay.cpp
}

namespace nxrt::games::fefw {

namespace {

constexpr const char* kTag = "menu";
namespace hid = nxrt::hid;
namespace haptic = nxrt::gfx::haptic;
namespace audio_ui = nxrt::play::audio_ui;
using nxrt::gfx::tr;
using play::UiHost;

const ImVec4& kOrange = ui_theme::warn;
const ImVec4& kRestartTag = ui_theme::warn;
const ImVec4& kGreen = ui_theme::ok;
const ImVec4& kRed = ui_theme::bad;
const ImVec4& kAccent = ui_theme::accent;
const ImVec4& kInk = ui_theme::ink;
const ImVec4& kMuted = ui_theme::muted;
const ImVec4& kAccentDark = ui_theme::accent_deep;
const ImVec4& kAccentHi = ui_theme::accent_hi;

enum Tab {
    kTabOverview,
    kTabGraphics,
    kTabPerformance,
    kTabUpscaling,
    kTabPacing,
    kTabAudio,
    kTabMods,
    kTabCheats,
    kTabAdvanced,
    kTabDiagnostics,
    kTabSystem,
    kTabCount
};
constexpr const char* kTabNames[kTabCount] = {"Overview", "Graphics", "Performance", "Upscaling",   "Pacing",
                                                "Audio",    "Mods",     "Cheats",      "Advanced", "Diagnostics",
                                                "System"};

// ---- the fefw.ini keys the menu edits -------------------------------------------------------------------------------------------------
// The value read at start is kept (boot) so a restart-only row can show what is in force and the bottom bar can list what waits.
enum class Norm { Text, Bool, Number };
struct IniKey {
    const char* sec;
    const char* key;
    const char* def;     // the default the runtime uses when the key is missing
    Norm norm;
    bool restart;        // read once at start
    const char* label;   // for the "waits for a restart" list
};
constexpr IniKey kIni[] = {
    {"fefw", "output", "console", Norm::Text, true, "output size"},
    {"fefw", "ultrawide", "auto", Norm::Text, true, "ultrawide"},
    {"fefw", "wide_textures", "auto", Norm::Text, true, "ultrawide at its own size"},
    {"fefw", "render_ratio", "0", Norm::Number, true, "render scale"},
    {"fefw", "render", "", Norm::Text, true, "fixed render size"},
    {"fefw", "shadow_size", "0", Norm::Number, true, "shadow resolution"},
    {"fefw", "quality", "console", Norm::Text, true, "quality"},
    {"fefw", "reflections", "full", Norm::Text, true, "reflections"},
    {"fefw", "ambient_occlusion", "1", Norm::Bool, true, "ambient occlusion"},
    {"fefw", "crowd_detail", "full", Norm::Text, true, "crowd detail"},
    {"fefw", "scenery_detail", "full", Norm::Text, true, "scenery detail"},
    {"fefw", "ultrawide_images", "fill", Norm::Text, true, "ultrawide images"},
    {"fefw", "cloth_gravity", "accel", Norm::Text, true, "cloth timing"},
    {"fefw", "file_cache_mb", "0", Norm::Number, true, "asset cache"},
    {"fefw", "rt_pool_overflow_mb", "3072", Norm::Number, true, "render-target pool room"},
    {"fefw", "cursor", "game", Norm::Text, true, "mouse cursor"},
    {"fefw", "cursor_real_time", "1", Norm::Bool, true, "cursor timing"},
    {"fefw", "fps60", "0", Norm::Bool, true, "60 fps"},
    {"fefw", "fps120", "0", Norm::Bool, true, "120 fps"},
    {"fefw", "smooth_step", "auto", Norm::Text, true, "smooth time step"},
    {"fefw", "frame_fixes", "1", Norm::Bool, false, "frame-rate fixes"},
    {"fefw", "clock_log", "10", Norm::Number, false, "game clock log"},
    {"upscale", "mode", "off", Norm::Text, true, "upscaling"},
    {"dlss", "upscaler", "taau", Norm::Text, true, "DLSS replacement"},
    {"dlss", "frame_gen", "0", Norm::Text, true, "frame generation"},
    {"dlss", "preset", "k", Norm::Text, false, "DLSS model"},
    {"dlss", "sharpness", "0", Norm::Number, true, "FSR 3 sharpening"},
    {"dlss", "history_weight", "12", Norm::Number, true, "TAAU history"},
    {"media", "movies", "host", Norm::Text, true, "movies"},
    {"media", "movie_decoder", "dav1d", Norm::Text, true, "video decoder"},
    {"media", "movie_hwaccel", "1", Norm::Bool, true, "video hardware acceleration"},
    {"log", "level", "info", Norm::Text, false, "log level"},
    {"gfx", "log_fps", "1", Norm::Bool, true, "frame rate log"},
    {"play", "log_status", "0", Norm::Bool, true, "play status log"},
    {"input", "jc2_mouse", "auto", Norm::Text, false, "mouse controls"},
    {"fefw", "mouse_style", "pc", Norm::Text, true, "mouse style"},
    {"fefw", "menu_pointer_commands", "0", Norm::Bool, true, "battle commands"},
    {"diag", "hitch_summary_s", "10", Norm::Number, true, "frame summary log"},
    {"perf", "enabled", "1", Norm::Bool, false, "adaptive controller"},
    {"perf", "mode", "automatic", Norm::Text, false, "controller mode"},
    {"perf", "target_fps", "60", Norm::Number, false, "target frame rate"},
    {"perf", "stability", "1", Norm::Bool, false, "frame-time stability"},
    {"perf", "scene_profiles", "1", Norm::Bool, false, "scene-aware profiles"},
    {"perf", "scene_override", "auto", Norm::Text, false, "scene profile override"},
    {"perf", "adaptive_mip", "0", Norm::Bool, false, "adaptive texture detail"},
    {"perf", "max_mip_bias", "0.75", Norm::Number, false, "mip bias ceiling"},
    {"nvn", "staging_ring_mb", "256", Norm::Number, true, "upload staging ring"},
    {"nvn", "pool_upload_ms", "6", Norm::Number, true, "upload budget"},
    {"nvn", "tex_prep", "1", Norm::Bool, true, "background texture preparation"},
    {"nvn", "tex_prep_threads", "0", Norm::Number, true, "texture preparation threads"},
    {"nvn", "tex_prep_mb", "1024", Norm::Number, true, "texture preparation budget"},
    {"gfx", "residency", "auto", Norm::Text, true, "VRAM residency policy"},
    {"gfx", "residency_percent", "80", Norm::Number, true, "VRAM residency budget"},
    {"nvn", "gpl", "1", Norm::Bool, true, "pipeline library"},
    {"nvn", "gpl_threads", "0", Norm::Number, true, "shader compile threads"},
    {"nvn", "prewarm", "1", Norm::Bool, true, "pipeline prewarm"},
    {"nvn", "prewarm_threads", "0", Norm::Number, true, "prewarm threads"},
    {"nvn", "shader_preload_threads", "6", Norm::Number, true, "shader preload threads"},
    {"nvn", "lean_draws", "1", Norm::Bool, true, "lean draw replay"},
};

const IniKey* ini_key(const char* sec, const char* key) {
    for (const IniKey& k : kIni)
        if (!std::strcmp(k.sec, sec) && !std::strcmp(k.key, key)) return &k;
    return nullptr;
}

std::string lower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

// The value as it compares: booleans and numbers by meaning, text case-insensitively.
std::string normalized(const IniKey& k, const std::string& v) {
    const std::string l = lower(v);
    switch (k.norm) {
        case Norm::Bool: return (l == "1" || l == "true" || l == "yes" || l == "on") ? "1" : "0";
        case Norm::Number: {
            char buf[32];
            std::snprintf(buf, sizeof buf, "%g", std::atof(l.c_str()));
            return buf;
        }
        default: return l;
    }
}

// ---- the menu's state (one per process; the presenting thread only) --------------------------------------------------------------------
struct Menu {
    bool loaded = false;
    play::Settings edit;          // the working copy of controls.ini's settings: resynced from the host whenever no widget is held
    play::Settings boot;          // in force since the start: what the restart-only rows compare against
    std::map<std::string, std::string> boot_ini;   // "sec.key" -> the value at start (kIni)
    int tab = kTabOverview, tab_request = -1;
    bool focus_first = false;     // the first row of focus_tab takes the gamepad cursor (a tab switched by L / R)
    int focus_tab = -1;
    int last_frame = -100;        // ImGui frame of the last draw: a gap means the menu was just opened
    bool busy_last = false;       // a popup was open or a widget held at the end of the last frame (B / Escape belonged to it)
    std::string row_help;         // the current row's description
    std::string help;             // the focused or hovered row's description (bottom bar)
    std::string notice;
    bool notice_err = false;
    double notice_until = 0;
    std::vector<std::string> monitors;
    double monitors_at = -1e9;
    std::vector<std::string> audio_devices;
    bool audio_loaded = false;
    audio_ui::State audio_ui;   // 200% warning and the floating EQ panel
    // Debug page
    double phase_prev[kHpCount] = {}, phase_ms[kHpCount] = {};
    uint64_t frames_prev = 0;
    double sample_at = -1, frame_ms_avg = 0;
    // Debug page, CPU: sampled twice a second while the page is open
    cpu::Load cpu_load;
    std::vector<cpu::ThreadLoad> cpu_threads;
    double cpu_at = -1;
    // Advanced > Game: Windows HDR status (read about once a second) and the last explicit action's result
    extras::DisplayHdrStatus win_hdr;
    double win_hdr_at = -1e9;
    std::string win_hdr_result;
    bool win_hdr_result_err = false;
    double win_hdr_result_until = 0;
    // Advanced > Game: configuration profiles
    profiles::Store profile_store;
    bool profiles_loaded = false;
    std::string profile_sel;
    char profile_name[64] = {};
    char profile_path[400] = {};
    std::string profile_msg;
    bool profile_msg_err = false;
    double profile_msg_until = 0;
};

Menu& menu() {
    static Menu m;
    return m;
}

float px(float v) { return v * ImGui::GetFontSize() / 16.0f; }

// The shared menu style scope (nxrt/ui_theme.h): the F1 menu and the Save State Manager use the same geometry,
// scaling and live palette, so they are always recognisably the same product.
using StyleScope = ui_theme::MenuStyleScope;

// A small rounded tag in a table row, for "restart" and the file checks.
void pill(const char* text, const ImVec4& tint) {
    const ImVec2 pad(px(7), px(3));
    const ImVec2 text_size = ImGui::CalcTextSize(text);
    const float height = ImGui::GetTextLineHeight() + pad.y * 2;
    const ImVec2 p = ImGui::GetCursorScreenPos();
    ImDrawList* dl = ImGui::GetWindowDrawList();
    dl->AddRectFilled(ImVec2(p.x, p.y + px(1)), ImVec2(p.x + text_size.x + pad.x * 2, p.y + px(1) + height),
                      ImGui::GetColorU32(ImVec4(tint.x, tint.y, tint.z, 0.16f)), px(999));
    dl->AddText(ImGui::GetFont(), ImGui::GetFontSize(), ImVec2(p.x + pad.x, p.y + px(1) + pad.y), ImGui::GetColorU32(tint), text);
    ImGui::Dummy(ImVec2(text_size.x + pad.x * 2, height + px(1)));
}

// The XiØN title block: the mark, the product name, the game and live state.
// It is a quiet graphite surface with one blue edge, not a banner.
void draw_header(const play::LiveStatus& live) {
    const float width = ImGui::GetContentRegionAvail().x;
    const float height = px(64);
    const ImVec2 p = ImGui::GetCursorScreenPos();
    ImDrawList* dl = ImGui::GetWindowDrawList();
    dl->AddRectFilled(p, ImVec2(p.x + width, p.y + height), ImGui::GetColorU32(ui_theme::surface_hi), px(14));
    dl->AddRect(p, ImVec2(p.x + width, p.y + height), ImGui::GetColorU32(ui_theme::line), px(14), 0, 1.0f);
    dl->AddRectFilled(p, ImVec2(p.x + px(3), p.y + height), ImGui::GetColorU32(kAccent), px(14));

    const float mark = px(36);
    const ImVec2 mark_at(p.x + px(16), p.y + (height - mark) * 0.5f);
    dl->AddRectFilled(mark_at, ImVec2(mark_at.x + mark, mark_at.y + mark), ImGui::GetColorU32(ui_theme::accent_soft), px(10));
    dl->AddRect(mark_at, ImVec2(mark_at.x + mark, mark_at.y + mark), ImGui::GetColorU32(ui_theme::accent_hi), px(10), 0, 1.0f);
    // The official EmblemWeave logo, the same artwork as the application icon, in place of the old letter mark. The bytes
    // are part of the executable (fefw_logo_rgba.h): the runtime has no PNG decoder, and a packaged build must not need a
    // file beside it. The runtime keeps the upload under a name and frees it with the overlay, so this is one upload and
    // the id always belongs to the live device; the letter mark stays as the fallback when it cannot be made.
    const ImTextureID logo_tex = static_cast<ImTextureID>(nxrt::gfx::ui_image_rgba_cached(
        "fefw-logo", reinterpret_cast<const unsigned char*>(kLogoRgba), kLogoPx, kLogoPx));
    if (logo_tex) {
        const float inset = px(2);
        dl->AddImage(logo_tex, ImVec2(mark_at.x + inset, mark_at.y + inset), ImVec2(mark_at.x + mark - inset, mark_at.y + mark - inset));
    } else {
        const char* logo = "X";
        const ImVec2 logo_size = ImGui::GetFont()->CalcTextSizeA(px(17), FLT_MAX, 0.0f, logo);
        dl->AddText(ImGui::GetFont(), px(17), ImVec2(mark_at.x + (mark - logo_size.x) * 0.5f, mark_at.y + (mark - logo_size.y) * 0.5f),
                    ImGui::GetColorU32(kAccentHi), logo);
    }

    const float title_x = p.x + px(64);
    dl->AddText(ImGui::GetFont(), px(16), ImVec2(title_x, p.y + px(10)), ImGui::GetColorU32(kInk), "EMBLEMWEAVE");
    dl->AddText(ImGui::GetFont(), px(10), ImVec2(title_x + px(1), p.y + px(31)), ImGui::GetColorU32(kMuted),
                tr("XiØN interface  /  Fire Emblem: Fortune's Weave"));
    dl->AddText(ImGui::GetFont(), px(9), ImVec2(title_x + px(1), p.y + px(45)), ImGui::GetColorU32(kAccentHi), "XIONDIGITAL.NET");

    const float small = px(10.5f);
    // The status sample is empty for the first second, and a menu opened at once
    // used to show "0 FPS". Fall back to ImGui's own presented-frame average.
    const double fps_value = std::isfinite(live.fps) && live.fps > 0.0 ? live.fps : ImGui::GetIO().Framerate;
    char fps[48];
    std::snprintf(fps, sizeof fps, "%.0f FPS", fps_value);
    const ImVec2 fps_size = ImGui::GetFont()->CalcTextSizeA(small, FLT_MAX, 0.0f, fps);
    const ImVec2 fps_at(p.x + width - px(16) - fps_size.x, p.y + px(13));
    const ImVec2 fps_pad(px(8), px(4));
    dl->AddRectFilled(ImVec2(fps_at.x - fps_pad.x, fps_at.y - fps_pad.y), ImVec2(fps_at.x + fps_size.x + fps_pad.x, fps_at.y + fps_size.y + fps_pad.y),
                      ImGui::GetColorU32(ui_theme::accent_soft), px(7));
    dl->AddRect(ImVec2(fps_at.x - fps_pad.x, fps_at.y - fps_pad.y), ImVec2(fps_at.x + fps_size.x + fps_pad.x, fps_at.y + fps_size.y + fps_pad.y),
                ImGui::GetColorU32(kAccent), px(7), 0, 1.0f);
    dl->AddText(ImGui::GetFont(), small, fps_at, ImGui::GetColorU32(kInk), fps);
    const char* hint = tr("L / R tabs   A select   B close");
    const ImVec2 hint_size = ImGui::GetFont()->CalcTextSizeA(small, FLT_MAX, 0.0f, hint);
    dl->AddText(ImGui::GetFont(), small, ImVec2(p.x + width - px(16) - hint_size.x, p.y + px(38)), ImGui::GetColorU32(kMuted), hint);
    ImGui::Dummy(ImVec2(0.0f, height));
    ImGui::Spacing();
}

void notify(Menu& m, const std::string& text, bool err = false) {
    m.notice = text;
    m.notice_err = err;
    m.notice_until = ImGui::GetTime() + (err ? 8.0 : 4.0);
}

std::string ini_now(const IniKey& k) { return config_get_str(k.sec, k.key, k.def); }
bool ini_env(const IniKey& k) { return std::strcmp(config_source(k.sec, k.key), "env") == 0; }
const std::string& ini_boot(Menu& m, const IniKey& k) {
    const std::string id = std::string(k.sec) + "." + k.key;
    auto it = m.boot_ini.find(id);
    if (it == m.boot_ini.end()) it = m.boot_ini.emplace(id, ini_now(k)).first;
    return it->second;
}
bool ini_pending(Menu& m, const IniKey& k) { return k.restart && normalized(k, ini_now(k)) != normalized(k, ini_boot(m, k)); }

void ini_put(Menu& m, const IniKey& k, const std::string& value) {
    ini_boot(m, k);   // the value in force is known before the first write
    std::string err;
    if (config_write(k.sec, k.key, value, &err)) {
        NXLOG_I(kTag, "[%s] %s = %s written to %s%s", k.sec, k.key, value.c_str(), config_file_path().c_str(),
                k.restart ? " (applies on restart)" : "");
        if (!std::strcmp(k.sec, "perf")) nxrt::perf::reload();   // the controller adopts a changed policy at once
        notify(m, std::string("Saved [") + k.sec + "] " + k.key + " = " + value + (k.restart ? "  (applies on restart)" : ""));
    } else {
        NXLOG_W(kTag, "cannot write [%s] %s: %s", k.sec, k.key, err.c_str());
        notify(m, "Could not save [" + std::string(k.sec) + "] " + k.key + ": " + err, true);
    }
}

void apply(UiHost& host, Menu& m) { host.apply(m.edit); }

// ---- widgets: a two-column table of rows, label left, the control right ----------------------------------------------------------------
enum class When { Live, Restart, Info };

// ImGui reads a key's state at io.KeysData[key - ImGuiKey_NamedKey_BEGIN] without a range check (asserts are off in this build), so
// ImGuiKey_None must never reach IsKeyPressed: it read 8 KiB before the ImGui context, and crashed when that page was not mapped.
bool pressed(ImGuiKey a, ImGuiKey b) { return ImGui::IsKeyPressed(a, true) || ImGui::IsKeyPressed(b, true); }

// Left / right on the focused, not held, row: -1 / +1, and the cursor stays where it is.
int step_dir() {
    if (!ImGui::IsItemFocused() || ImGui::IsItemActive()) return 0;
    int d = 0;
    if (pressed(ImGuiKey_GamepadDpadLeft, ImGuiKey_LeftArrow)) d = -1;
    else if (pressed(ImGuiKey_GamepadDpadRight, ImGuiKey_RightArrow)) d = 1;
    if (d) ImGui::NavMoveRequestCancel();
    return d;
}

// Called after each row's control.
void after_item(Menu& m) {
    // The first control of a tab switched to with L / R takes the gamepad cursor. FocusItem only moves the cursor there:
    // SetKeyboardFocusHere would also activate it, which turns a slider into a text box, and L / R wait while a control is active.
    if (m.focus_first && m.tab == m.focus_tab && !(ImGui::GetItemFlags() & ImGuiItemFlags_Disabled)) {
        ImGui::FocusItem();
        ImGui::SetNavCursorVisible(true);   // A acts on the focused row only while the cursor shows
        m.focus_first = false;
    }
    if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled) || ImGui::IsItemFocused()) m.help = m.row_help;
}

bool begin_rows(const char* id) {
    if (!ImGui::BeginTable(id, 2, ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_PadOuterX | ImGuiTableFlags_RowBg |
                                      ImGuiTableFlags_BordersInnerH)) return false;
    ImGui::TableSetupColumn("##label", ImGuiTableColumnFlags_WidthStretch, 0.40f);
    ImGui::TableSetupColumn("##value", ImGuiTableColumnFlags_WidthStretch, 0.60f);
    return true;
}
void end_rows() { ImGui::EndTable(); }

void section(const char* title) {
    ImGui::Spacing();
    ImGui::PushStyleColor(ImGuiCol_Text, kAccent);
    ImGui::SeparatorText(tr(title));
    ImGui::PopStyleColor();
    ImGui::Spacing();
}

// Starts a row: the label (with a "restart" tag for what applies at the next start), then the control's cell, full width.
void row(Menu& m, const char* label, When when, const char* help) {
    ImGui::TableNextRow(ImGuiTableRowFlags_None, px(38));
    ImGui::TableSetColumnIndex(0);
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(tr(label));
    if (when == When::Restart) {
        ImGui::SameLine();
        pill(tr("restart"), kRestartTag);
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s", tr("Applies on restart: the game reads this once, when it starts."));
    }
    ImGui::TableSetColumnIndex(1);
    ImGui::SetNextItemWidth(-FLT_MIN);
    m.row_help = help ? help : "";
}

// Under a restart-only control: what runs until the restart.
void pending_note(bool pending, const std::string& running) {
    if (!pending) return;
    ImGui::TextColored(kOrange, tr("Applies on restart (running: %s)"), running.empty() ? tr("default") : running.c_str());
}

// A value row that is set by an environment variable: shown, locked.
bool env_locked(const IniKey& k) {
    if (!ini_env(k)) return false;
    ImGui::TextDisabled(tr("%s (set by %s)"), ini_now(k).c_str(), config_env_name(k.sec, k.key).c_str());
    return true;
}

// A list. *idx may be -1 (a value no entry holds): `other` is shown then. Left / right step through the entries.
bool combo(Menu& m, const char* id, int* idx, const char* const* names, int n, const char* other = "Custom",
           bool other_is_text = false) {  // tr() at the sites
    bool changed = false;
    const char* preview = *idx >= 0 && *idx < n ? tr(names[*idx]) : other_is_text ? other : tr(other);
    if (ImGui::BeginCombo(id, preview, ImGuiComboFlags_HeightLarge)) {
        for (int i = 0; i < n; ++i) {
            const bool sel = i == *idx;
            if (ImGui::Selectable(tr(names[i]), sel) && !sel) {
                *idx = i;
                changed = true;
            }
            if (sel) ImGui::SetItemDefaultFocus();
        }
        ImGui::EndCombo();
    }
    after_item(m);
    if (const int d = step_dir()) {
        const int to = std::clamp((*idx < 0 ? 0 : *idx) + d, 0, n - 1);
        if (to != *idx) {
            *idx = to;
            changed = true;
        }
    }
    return changed;
}

bool check(Menu& m, const char* id, bool* v) {
    bool changed = ImGui::Checkbox(id, v);
    after_item(m);
    if (const int d = step_dir()) {
        const bool to = d > 0;
        if (to != *v) {
            *v = to;
            changed = true;
        }
    }
    return changed;
}

// The value column beside a slider: the number in the setting's own units, after the track so it can be read at a glance. The track
// keeps its own text as well, because that is what ImGui turns into the edit box when a slider is activated
// (A on the pad, Ctrl+click with the mouse).
constexpr float kSliderReadoutPx = 104.0f;

float slider_readout_width() { return px(kSliderReadoutPx); }

void slider_readout(const char* text) {
    ImGui::SameLine();
    ImGui::TextColored(kMuted, "%s", text);
}

// A slider; true when the value is to be applied (released after a drag, or stepped with left / right). *dragging: it moved this frame.
// A drag or a typed value settles on `step` when it is released, so the ini holds the setting's own steps. A logarithmic slider keeps
// the continuous value a drag gives it and steps by a share (5% for 0.05) with left / right, the same way ImGui's own keys do.
// `readout_fmt` formats the value beside the track for a slider whose track text is a word ("auto") rather than the number.
bool slider(Menu& m, const char* id, double* v, double lo, double hi, double step, const char* fmt, bool* dragging = nullptr,
            ImGuiSliderFlags flags = 0, const char* readout_fmt = nullptr) {
    float f = static_cast<float>(*v);
    ImGui::SetNextItemWidth(std::max(ImGui::GetContentRegionAvail().x - slider_readout_width(), px(80)));
    const bool moved = ImGui::SliderFloat(id, &f, static_cast<float>(lo), static_cast<float>(hi), fmt, flags | ImGuiSliderFlags_AlwaysClamp);
    after_item(m);
    if (moved) *v = f;
    bool commit = ImGui::IsItemDeactivatedAfterEdit();
    if (const int d = step_dir()) {
        double to = *v;
        if (step > 0) {
            if (flags & ImGuiSliderFlags_Logarithmic) {
                to = *v * std::pow(1.0 + step, static_cast<double>(d));   // equal steps on a log track: a share per press
                to = std::round(to * 1e4) / 1e4;
            } else {
                to = std::round((*v + d * step) / step) * step;
            }
        }
        to = std::clamp(to, lo, hi);
        if (to != *v) {
            *v = to;
            commit = true;
        }
    }
    if (commit && step > 0 && !(flags & ImGuiSliderFlags_Logarithmic)) {   // released or typed between steps: settle on the nearest
        *v = std::clamp(std::round(*v / step) * step, lo, hi);
        *v = std::round(*v * 1e6) / 1e6;   // 0.05 steps can land on 0.30000000000000004; keep what the ini will hold clean
    }
    if (dragging) *dragging = moved;
    char text[96];
    std::snprintf(text, sizeof text, readout_fmt ? readout_fmt : fmt, *v);
    slider_readout(text);
    return commit;
}

// A slider whose 0 means "auto" (zero_label) and whose other values start at lo: 1 .. lo-1 becomes lo, except when the value came down
// from lo or above (a step left from the minimum), which goes to 0, so 0 is reachable with a gamepad or the keyboard too.
bool zero_or_min_slider(Menu& m, const char* id, double* v, double lo, double hi, double step, const char* zero_label) {
    const double before = *v;
    const char* readout = *v <= 0 ? "auto" : "%.0f nits";   // the long zero label stays in the track; the column keeps the number short
    if (!slider(m, id, v, 0, hi, step, *v <= 0 ? zero_label : "%.0f nits", nullptr, 0, readout)) return false;
    if (*v > 0 && *v < lo) *v = before >= lo && *v < before ? 0 : lo;
    return true;
}

bool islider(Menu& m, const char* id, int* v, int lo, int hi, int step, const char* fmt) {
    int x = *v;
    ImGui::SetNextItemWidth(std::max(ImGui::GetContentRegionAvail().x - slider_readout_width(), px(80)));
    const bool moved = ImGui::SliderInt(id, &x, lo, hi, fmt, ImGuiSliderFlags_AlwaysClamp);
    after_item(m);
    if (moved) *v = x;
    bool commit = ImGui::IsItemDeactivatedAfterEdit();
    if (const int d = step_dir()) {
        const int to = std::clamp(*v + d * step, lo, hi);
        if (to != *v) {
            *v = to;
            commit = true;
        }
    }
    char text[96];
    std::snprintf(text, sizeof text, fmt, *v);
    slider_readout(text);
    return commit;
}

bool button(Menu& m, const char* label) {
    const bool b = ImGui::Button(tr(label));
    after_item(m);
    return b;
}

// A small "Reset" button before a row's control when the value is not at its default. Returns true when pressed (the caller
// then skips its own control this frame).
bool ini_reset_first(Menu& m, const IniKey& k) {
    if (normalized(k, ini_now(k)) == normalized(k, k.def)) return false;
    ImGui::PushID(k.key);
    const bool b = ImGui::SmallButton(tr("Reset"));
    after_item(m);
    ImGui::PopID();
    if (b) {
        ini_put(m, k, k.def);
        return true;
    }
    ImGui::SameLine();
    return false;
}

// A fefw.ini list row: the entries' values in `vals`, the label of the running value when it is pending.
void ini_combo_row(Menu& m, const IniKey& k, const char* label, const char* help, const char* const* names, const char* const* vals, int n,
                   const char* other = "Custom (set in the ini)") {
    row(m, label, k.restart ? When::Restart : When::Live, help);
    if (env_locked(k)) return;
    if (!ini_reset_first(m, k)) {
        const std::string now = normalized(k, ini_now(k));
        int idx = -1;
        for (int i = 0; i < n; ++i)
            if (normalized(k, vals[i]) == now) idx = i;
        ImGui::PushID(k.key);
        if (combo(m, "##v", &idx, names, n, other)) ini_put(m, k, vals[idx]);
        ImGui::PopID();
    }
    if (k.restart && ini_pending(m, k)) {
        const std::string boot = normalized(k, ini_boot(m, k));
        std::string running = ini_boot(m, k);
        for (int i = 0; i < n; ++i)
            if (normalized(k, vals[i]) == boot) running = names[i];
        pending_note(true, running);
    }
}

void ini_check_row(Menu& m, const IniKey& k, const char* label, const char* help) {
    row(m, label, k.restart ? When::Restart : When::Live, help);
    if (env_locked(k)) return;
    if (!ini_reset_first(m, k)) {
        bool on = normalized(k, ini_now(k)) == "1";
        ImGui::PushID(k.key);
        if (check(m, "##v", &on)) ini_put(m, k, on ? "1" : "0");
        ImGui::PopID();
    }
    if (k.restart && ini_pending(m, k)) pending_note(true, normalized(k, ini_boot(m, k)) == "1" ? tr("On") : tr("Off"));
}

void ini_int_row(Menu& m, const IniKey& k, const char* label, const char* help, int lo, int hi, int step, const char* fmt) {
    row(m, label, k.restart ? When::Restart : When::Live, help);
    if (env_locked(k)) return;
    if (!ini_reset_first(m, k)) {
        int v = std::atoi(ini_now(k).c_str());
        ImGui::PushID(k.key);
        if (islider(m, "##v", &v, lo, hi, step, fmt)) ini_put(m, k, std::to_string(v));
        ImGui::PopID();
    }
    if (k.restart && ini_pending(m, k)) pending_note(true, ini_boot(m, k));
}

void ini_float_row(Menu& m, const IniKey& k, const char* label, const char* help, double lo, double hi, double step, const char* fmt) {
    row(m, label, k.restart ? When::Restart : When::Live, help);
    if (env_locked(k)) return;
    if (!ini_reset_first(m, k)) {
        double v = std::atof(ini_now(k).c_str());
        ImGui::PushID(k.key);
        if (slider(m, "##v", &v, lo, hi, step, fmt)) {
            char buf[32];
            std::snprintf(buf, sizeof buf, "%.2f", v);
            ini_put(m, k, buf);
        }
        ImGui::PopID();
    }
    if (k.restart && ini_pending(m, k)) pending_note(true, ini_boot(m, k));
}

// ---- Display ----------------------------------------------------------------------------------------------------------------------------
constexpr const char* kWindowModeNames[] = {"Windowed", "Borderless fullscreen", "Exclusive fullscreen"};
constexpr const char* kWindowModeKeys[] = {"windowed", "borderless", "exclusive"};
constexpr int kSizes[][2] = {{1280, 720}, {1600, 900}, {1920, 1080}, {2560, 1440}, {3840, 2160}};
constexpr const char* kSizeNames[] = {"1280 x 720", "1600 x 900", "1920 x 1080", "2560 x 1440", "3840 x 2160"};
constexpr const char* kCornerNames[] = {"Top left", "Top right", "Bottom left", "Bottom right"};
constexpr const char* kDetailNames[] = {"Frame rate", "Frame rate and frame time", "Plus 1% low and the worst frame"};

void refresh_monitors(Menu& m) {
    const double now = ImGui::GetTime();
    if (now - m.monitors_at < 2.0) return;
    m.monitors_at = now;
    m.monitors.clear();
    const int n = platform::display_count();
    for (int i = 1; i <= n; ++i) {
        char buf[192];
        if (platform::display_name(i, buf, sizeof buf)) m.monitors.emplace_back(buf);
    }
}

void display_page(UiHost& host, Menu& m, const play::LiveStatus& live) {
    play::DisplaySettings& d = m.edit.display;
    section("Window");
    if (begin_rows("win")) {
        row(m, "Window mode", When::Live, "Borderless fullscreen keeps the desktop resolution and switches at once; exclusive takes over the display. Alt+Enter flips windowed and fullscreen.");
        int mode = 0;
        for (int i = 0; i < 3; ++i)
            if (d.window_mode == kWindowModeKeys[i]) mode = i;
        if (combo(m, "##wm", &mode, kWindowModeNames, 3)) {
            d.window_mode = kWindowModeKeys[mode];
            apply(host, m);
        }

        refresh_monitors(m);
        row(m, "Monitor", When::Live, "The display the window moves to; the fullscreen modes use it.");
        {
            std::vector<const char*> names = {"Automatic (where the window is)"};
            for (const std::string& s : m.monitors) names.push_back(s.c_str());
            int idx = d.monitor <= static_cast<int>(m.monitors.size()) ? d.monitor : -1;
            if (combo(m, "##mon", &idx, names.data(), static_cast<int>(names.size()), "Not connected")) {
                d.monitor = idx;
                apply(host, m);
            }
        }

        row(m, "Window size", When::Live, "The client size in windowed mode. It changes at once while windowed; in fullscreen it is the size the window goes back to.");
        int sz = -1;
        for (int i = 0; i < 5; ++i)
            if (kSizes[i][0] == d.width && kSizes[i][1] == d.height) sz = i;
        char custom[48];
        std::snprintf(custom, sizeof custom, "%d x %d", d.width, d.height);
        if (combo(m, "##ws", &sz, kSizeNames, 5, custom)) {
            d.width = kSizes[sz][0];
            d.height = kSizes[sz][1];
            apply(host, m);
        }

        row(m, "Keep 16:9, letterbox the rest", When::Live, "Off stretches the picture to the window.");
        if (check(m, "##ka", &d.keep_aspect)) apply(host, m);
        end_rows();
    }
    ImGui::TextDisabled(tr("Now: %s, %d x %d, %.2f Hz display, present mode %s"), live.window_mode, live.width, live.height,
                        static_cast<double>(live.refresh_hz), live.present_mode);

    {
        extras::UpscaleSettings& u = m.edit.extras.upscale;
        const bool spatial = u.mode == extras::UpscaleMode::Fsr1 || u.mode == extras::UpscaleMode::Nis || u.mode == extras::UpscaleMode::Mako;
        section("Upscaler sharpness");
        if (begin_rows("scale")) {
            row(m, "Sharpness", When::Live,
                "How much the spatial upscaler sharpens while it scales (FSR 1, NIS, MAKO). Chosen in Graphics > Upscaling; 1 is the sharpest.");
            ImGui::BeginDisabled(!spatial);
            if (slider(m, "##shp", &u.sharpness, 0.0, 1.0, 0.05, "%.2f")) apply(host, m);
            ImGui::EndDisabled();
            if (!spatial)   // the row stays, disabled, so the page says why instead of quietly dropping it
                ImGui::TextDisabled("%s", u.mode == extras::UpscaleMode::Off
                                              ? tr("Upscaling is off: no pass scales the picture, so there is no sharpening to set.")
                                              : tr("Only FSR 1, NIS and MAKO sharpen in this pass; the chosen upscaler sharpens its own picture."));
            end_rows();
        }
    }

    section("Frame rate counter");
    if (begin_rows("fps")) {
        play::FpsSettings& f = m.edit.fps;
        row(m, "Show the counter", When::Live, "A small frame rate counter in a corner. The hotkey flips it in the game.");
        if (check(m, "##show", &f.show)) apply(host, m);
        row(m, "Corner", When::Live, nullptr);
        int corner = static_cast<int>(f.corner);
        if (combo(m, "##corner", &corner, kCornerNames, 4)) {
            f.corner = static_cast<play::Corner>(corner);
            apply(host, m);
        }
        row(m, "Detail", When::Live, nullptr);
        int detail = std::clamp(f.detail, 0, 2);
        if (combo(m, "##detail", &detail, kDetailNames, 3)) {
            f.detail = detail;
            apply(host, m);
        }
        row(m, "Also in screenshots", When::Live, "Screenshots leave the counter out unless this is on.");
        if (check(m, "##shots", &f.in_screenshots)) apply(host, m);
        row(m, "Hotkey", When::Info, "[fps] key in controls.ini.");
        const std::string key = play::input_name(f.key);
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted(key.empty() ? tr("none") : key.c_str());
        end_rows();
    }
}

// ---- Graphics ---------------------------------------------------------------------------------------------------------------------------
constexpr const char* kOutputNames[] = {"Console (the game's choice: 1440p docked)", "1280 x 720", "1920 x 1080", "2560 x 1440", "3840 x 2160",
                                        "2560 x 1080 (21:9)", "3440 x 1440 (21:9)", "5120 x 1440 (32:9)", "5120 x 2160 (21:9)",
                                        "7680 x 2160 (32:9)", "The window's size at start"};
constexpr const char* kOutputVals[] = {"console", "720p", "1080p", "1440p", "2160p", "2560x1080", "3440x1440", "5120x1440", "5120x2160", "7680x2160", "window"};
constexpr int kOutputCount = static_cast<int>(std::size(kOutputVals));
constexpr const char* kWideNames[] = {"Auto (outputs wider than 16:9)", "Off (16:9, stretched)"};
constexpr const char* kWideVals[] = {"auto", "off"};
constexpr const char* kWideTexNames[] = {"Auto (up to 7680 x 2160 at its own size)", "Off (scaled into 3840 wide)"};
constexpr const char* kRatioNames[] = {"Game default (half per side)", "33% (ultra performance)", "50% (performance)", "59% (balanced)",
                                       "67% (quality)", "75%", "85%", "100% (native: anti-aliasing only)"};
constexpr const char* kRatioVals[] = {"0", "0.33", "0.5", "0.59", "0.67", "0.75", "0.85", "1.0"};
constexpr const char* kShadowNames[] = {"Game default (2048 docked)", "1024", "1536", "2048", "3072", "4096", "6144", "8192"};
constexpr const char* kShadowVals[] = {"0", "1024", "1536", "2048", "3072", "4096", "6144", "8192"};
constexpr const char* kQualityNames[] = {"Console (handheld configs keep their cuts)", "Docked quality in every config",
                                        "Handheld quality in every config (lighter)"};
constexpr const char* kQualityVals[] = {"console", "docked", "handheld"};
constexpr const char* kReflectionNames[] = {"Full", "Reduced (8 rays, a little grainier)", "Off"};
constexpr const char* kReflectionVals[] = {"full", "reduced", "off"};
constexpr const char* kDetailOnOffNames[] = {"On", "Off"};
constexpr const char* kDetailOnOffVals[] = {"1", "0"};
constexpr const char* kDetailLevelNames[] = {"Full", "Reduced"};
constexpr const char* kDetailLevelVals[] = {"full", "reduced"};
constexpr const char* kPresetNames[] = {"Low", "Medium (console)", "High", "Ultra"};
static_assert(std::size(kPresetNames) == kGraphicsPresetCount);
constexpr const char* kUpscaleModeNames[] = {"Off", "FSR 1 (spatial)", "FSR 4.1.2 (AMD, temporal)", "FSR 3.1 (AMD, temporal)",
                                             "NIS (spatial)", "MAKO (spatial)", "DLSS (NVIDIA RTX)", "DLAA (DLSS at native size)", "XeSS (Intel)"};
constexpr const char* kUpscaleModeVals[] = {"off", "fsr1", "fsr4", "fsr3", "nis", "mako", "dlss", "dlaa", "xess"};
constexpr extras::UpscaleMode kUpscaleModes[] = {extras::UpscaleMode::Off, extras::UpscaleMode::Fsr1, extras::UpscaleMode::Fsr4,
                                                extras::UpscaleMode::Fsr3, extras::UpscaleMode::Nis, extras::UpscaleMode::Mako,
                                                extras::UpscaleMode::Dlss, extras::UpscaleMode::Dlaa, extras::UpscaleMode::Xess};
static_assert(std::size(kUpscaleModes) == std::size(kUpscaleModeNames), "the upscaling list and its values must stay paired");
constexpr const char* kUpscalerNames[] = {"TAAU (built in, temporal)", "DLSS (NVIDIA RTX, through Streamline)", "FSR 4 / 3 (AMD FidelityFX)",
                                          "XeSS (Intel, any GPU with DP4a)", "Bilinear (no anti-aliasing)", "Auto (DLSS, else XeSS, else FSR 4 / 3, else TAAU)"};
constexpr const char* kUpscalerVals[] = {"taau", "dlss", "fsr3", "xess", "bilinear", "auto"};
constexpr const char* kFgNames[] = {"Off", "DLSS Frame Generation (RTX 40 or newer)", "FSR 3 frame generation"};
constexpr const char* kFgVals[] = {"0", "dlss", "fsr3"};
constexpr const char* kHdrModeNames[] = {"Off", "Auto", "On", "Native"};
constexpr const char* kHdrFormatNames[] = {"Auto", "HDR10", "scRGB"};

// The output size an [fefw] output value means (0 x 0: the config's own), as fefw_res.cpp works it out: a window is fitted to 16:9 unless
// it is wider and ultrawide is on; with ultrawide on a narrower size gets 16:9 inside it.
void output_size(const std::string& v, bool wide, bool wide_tex, int* w, int* h) {
    *w = *h = 0;
    const std::string o = lower(v);
    if (o == "720p") *w = 1280, *h = 720;
    else if (o == "1080p") *w = 1920, *h = 1080;
    else if (o == "1440p") *w = 2560, *h = 1440;
    else if (o == "2160p" || o == "4k") *w = 3840, *h = 2160;
    else if (o == "window") {
        platform::pixel_size(w, h);
        if (*w > 0 && *h > 0 && !(wide && wide_aspect(*w, *h))) {
            const int fw = std::min(*w, *h * 16 / 9);
            *w = fw & ~1;
            *h = (fw * 9 / 16) & ~1;
        }
    } else std::sscanf(o.c_str(), "%dx%d", w, h);
    if (wide && *w > 0 && *h > 0 && static_cast<double>(*w) * 9.0 * 1.01 < static_cast<double>(*h) * 16.0) *h = (*w * 9 / 16) & ~1;
    // fefw_res.cpp: up to 7680 / 5120 wide when the pool has room, else 3840 (fefw.ini's room and vi values)
    res_fit_output_next(w, h, wide, wide_tex, std::clamp<int64_t>(config_get_int("fefw", "rt_pool_overflow_mb", 3072), 0, 3072),
                        config_get_int("vi", "buffer_max_resolution", -1));
}

void resolution_group(Menu& m) {
    section("Resolution");
    ImGui::TextWrapped("%s", tr("The game chooses its render configuration once, at start: these apply on restart (notes/resolution.md)."));
    if (begin_rows("res")) {
        // the output: the entries, or a WxH from the ini shown as it is
        const IniKey& out = *ini_key("fefw", "output");
        {
            const std::string v = lower(ini_now(out));
            const char* cur = v == "4k" ? "2160p" : v.c_str();
            row(m, "Output size", When::Restart,
                "The size the game renders its picture, UI and post effects at (its DLSS output). Up to 3840 x 2160 at 16:9; wider shapes "
                "need Ultrawide, and up to 7680 x 2160 they are drawn at their own size ([fefw] wide_textures). The window scales it with the "
                "upscaler (Graphics > Upscaling).");
            const bool out_locked = env_locked(out);
            if (!out_locked) {
                if (!ini_reset_first(m, out)) {
                    int idx = -1;
                    for (int i = 0; i < kOutputCount; ++i)
                        if (cur == std::string(kOutputVals[i])) idx = i;
                    const std::string other = std::string(tr("Custom")) + ": " + ini_now(out);
                    if (combo(m, "##out", &idx, kOutputNames, kOutputCount, other.c_str(), true)) ini_put(m, out, kOutputVals[idx]);
                }
                pending_note(ini_pending(m, out), ini_boot(m, out));
            }
        }
        ini_combo_row(m, *ini_key("fefw", "render_ratio"), "Render scale",
                      "The 3D render size per side as a share of the output; the game's upscaler (Graphics > Upscaler) fills the rest. "
                      "100% renders at the output size and only anti-aliases.",
                      kRatioNames, kRatioVals, 8);
        const IniKey& fixed = *ini_key("fefw", "render");
        if (!ini_now(fixed).empty() || ini_pending(m, fixed)) {
            row(m, "Fixed render size", When::Restart, "[fefw] render = WxH wins over the render scale. Clear it to use the scale.");
            if (!env_locked(fixed)) {
                ImGui::AlignTextToFramePadding();
                ImGui::TextUnformatted(ini_now(fixed).empty() ? tr("(cleared)") : ini_now(fixed).c_str());
                if (!ini_now(fixed).empty()) {
                    ImGui::SameLine();
                    if (button(m, "Clear##render")) ini_put(m, fixed, "");
                }
                pending_note(ini_pending(m, fixed), ini_boot(m, fixed));
            }
        }
        ini_combo_row(m, *ini_key("fefw", "shadow_size"), "Shadow resolution", "The shadow map's base size. Larger is sharper and costs GPU time and memory (8192: about 1.3 GB more).",
                      kShadowNames, kShadowVals, 8);
        ini_combo_row(m, *ini_key("fefw", "quality"), "Quality",
                      "Docked gives every render configuration the docked one's shadows and effects, so a handheld or 1080p answer keeps them. "
                      "Handheld gives every one the handheld configuration's lighter shadows and effects, for a slower GPU.",
                      kQualityNames, kQualityVals, 3);
        {
            const IniKey& room = *ini_key("fefw", "rt_pool_overflow_mb");
            row(m, "Render-target pool room", When::Restart,
                "How much memory beyond the game's own render-target pool may be used for outputs above 1440p and ultrawide rendering "
                "(0 to 3072 MiB; the default 3072). 0 keeps the game's pool: above 1440p the render is lowered to half per side at most, "
                "and wide outputs above 3840 fall back to 3840. A lower value also limits 5120 x 1440 and 7680 x 2160.");
            if (!env_locked(room) && !ini_reset_first(m, room)) {
                int v = std::clamp(std::atoi(ini_now(room).c_str()), 0, 3072);
                ImGui::PushID(room.key);
                if (islider(m, "##v", &v, 0, 3072, 256, "%d MiB")) ini_put(m, room, std::to_string(v));
                ImGui::PopID();
            }
            if (!env_locked(room)) pending_note(ini_pending(m, room), ini_boot(m, room));
        }
        end_rows();
    }
    // what the chosen sizes mean
    int ow = 0, oh = 0;
    const bool wide_next = lower(ini_now(*ini_key("fefw", "ultrawide"))) != "off";
    output_size(ini_now(*ini_key("fefw", "output")), wide_next, lower(ini_now(*ini_key("fefw", "wide_textures"))) != "off", &ow, &oh);
    const double ratio = std::atof(ini_now(*ini_key("fefw", "render_ratio")).c_str());
    if (ow > 0 && oh > 0) {
        int rw = ratio > 0 ? 2 * static_cast<int>(std::lround(ow * std::clamp(ratio, 0.25, 1.0) / 2)) : (ow + 1) / 2;
        int rh = ratio > 0 ? 2 * static_cast<int>(std::lround(oh * std::clamp(ratio, 0.25, 1.0) / 2)) : (oh + 1) / 2;
        const int64_t room_ini = std::clamp<int64_t>(config_get_int("fefw", "rt_pool_overflow_mb", 3072), 0, 3072);
        const bool capped = room_ini == 0 && static_cast<int64_t>(ow) * oh > 2560 * 1440 && (rw > (ow + 1) / 2 || rh > (oh + 1) / 2);
        if (capped) rw = (ow + 1) / 2, rh = (oh + 1) / 2;
        int w34 = rw, h34 = rh;   // fefw_res.cpp apply: an output wider than 3840 keeps its render within the room past the pool
        if (ow > 3840) res_fit_render(ow, oh, &w34, &h34, room_ini);
        const bool capped34 = w34 != rw || h34 != rh;
        rw = w34, rh = h34;
        ImGui::TextDisabled(tr("Next start: %d x %d rendered into %d x %d%s%s"), rw, rh, ow, oh,
                            capped ? " (above 1440p the game's render-target pool holds half per side at most)"
                                   : capped34 ? " (held down to fit the room past the render-target pool)" : "",
                            wide_next && wide_aspect(ow, oh) ? (ow > 3840 ? ", ultrawide at its own size" : ", ultrawide") : "");
    }
    const WideInfo wi = wide_info();
    if (wi.active)
        ImGui::TextDisabled(tr("Ultrawide now: %d x %d, %.2fx a 16:9 picture's width; UI in the centred %d x %d"), wi.out_w, wi.out_h,
                            static_cast<double>(wi.k), static_cast<int>(std::lround(wi.out_h * 16.0 / 9.0)), wi.out_h);
}

// The one in-game upscaler control. What runs is the merged [upscale] mode (play mode lets fefw.ini override controls.ini), so show that
// value; a choice is written to fefw.ini, which the next start merges over controls.ini.
void upscaling_row(Menu& m) {
    const IniKey& k = *ini_key("upscale", "mode");
    row(m, "Upscaling", When::Restart,
        "The engine's upscaler, and the filter used when the output is scaled to the window. FSR 4.1.2 needs the FidelityFX SDK 2.4 "
        "loader pair (amd_fidelityfx_loader_vk.dll and amd_fidelityfx_upscaler_vk.dll in upscalers\\fsr next to the launcher) and is "
        "offered only when the live GPU/provider lists it; otherwise FSR 3.1 is the fallback. FSR 3.1 uses the same DLLs. DLSS / DLAA "
        "need an RTX GPU and the Streamline DLLs; XeSS needs libxess.dll. A mode whose files are missing logs why and leaves the picture "
        "as Off. Applies at the next start.");
    if (env_locked(k)) return;
    const extras::UpscaleMode running = m.edit.extras.upscale.mode;
    const extras::Fsr4Capability fsr4 = extras::temporal_ffx_fsr4_capability();
    int fsr4_idx = -1;
    for (int i = 0; i < static_cast<int>(std::size(kUpscaleModes)); ++i)
        if (kUpscaleModes[i] == extras::UpscaleMode::Fsr4) fsr4_idx = i;
    const auto offered = [&](int i) { return i != fsr4_idx || fsr4.available; };
    int idx = -1;
    if (ini_pending(m, k)) {   // a choice waits for the restart: show it, with the running value below
        const std::string now = normalized(k, ini_now(k));
        for (int i = 0; i < static_cast<int>(std::size(kUpscaleModeVals)); ++i)
            if (normalized(k, kUpscaleModeVals[i]) == now) idx = i;
    } else {
        for (int i = 0; i < static_cast<int>(std::size(kUpscaleModes)); ++i)
            if (running == kUpscaleModes[i]) idx = i;
    }
    // A saved FSR 4 choice stays visible and is never rewritten silently. When the live GPU/provider does not offer FSR 4, the
    // list omits it (so it cannot be picked just because the DLL exists), and the explanation below says what runs instead.
    ImGui::PushID(k.key);
    std::string preview = idx >= 0 ? tr(kUpscaleModeNames[idx]) : tr("Custom (set in the ini)");
    if (idx == fsr4_idx && !fsr4.available) preview += std::string(" (") + tr("unavailable") + ")";
    bool changed = false;
    if (ImGui::BeginCombo("##v", preview.c_str(), ImGuiComboFlags_HeightLarge)) {
        for (int i = 0; i < static_cast<int>(std::size(kUpscaleModeNames)); ++i) {
            if (!offered(i)) continue;
            const bool sel = i == idx;
            if (ImGui::Selectable(tr(kUpscaleModeNames[i]), sel) && !sel) {
                idx = i;
                changed = true;
            }
            if (sel) ImGui::SetItemDefaultFocus();
        }
        ImGui::EndCombo();
    }
    after_item(m);
    if (const int d = step_dir()) {
        if (idx < 0) {
            for (int i = 0; i < static_cast<int>(std::size(kUpscaleModes)); ++i)
                if (offered(i)) {
                    idx = i;
                    changed = true;
                    break;
                }
        } else {
            for (int to = idx + d; to >= 0 && to < static_cast<int>(std::size(kUpscaleModes)); to += d)
                if (offered(to)) {
                    idx = to;
                    changed = true;
                    break;
                }
        }
    }
    ImGui::PopID();
    if (changed) ini_put(m, k, kUpscaleModeVals[idx]);
    if (ini_pending(m, k)) {
        std::string label = "Custom (set in the ini)";
        for (int i = 0; i < static_cast<int>(std::size(kUpscaleModes)); ++i)
            if (running == kUpscaleModes[i]) label = kUpscaleModeNames[i];
        if (running == extras::UpscaleMode::Fsr4 && !fsr4.available) label += std::string(" (") + tr("unavailable") + ")";
        pending_note(true, label);
    }
    // A mode whose vendor files are not next to the game leaves the picture as Off and logs the missing file: say so where it is chosen.
    bool missing = false;
    if (idx >= 0) {
        switch (kUpscaleModes[idx]) {
            case extras::UpscaleMode::Dlss:
            case extras::UpscaleMode::Dlaa: missing = !extras::temporal_dlss_available(); break;
            case extras::UpscaleMode::Xess: missing = !extras::temporal_xess_available(); break;
            case extras::UpscaleMode::Fsr4:
            case extras::UpscaleMode::Fsr3: missing = !extras::temporal_ffx_available(); break;
            default: break;
        }
    }
    const bool fsr4_selected = idx == fsr4_idx;
    // For FSR 4 the capability note below also covers missing files, so the generic warning is only for the other modes.
    if (missing && !fsr4_selected)
        ImGui::TextColored(kOrange,
                           tr("%s is not available: its files are not next to the game, so the picture stays as Off (see Files found below)."),
                           tr(kUpscaleModeNames[idx]));
    if (fsr4_selected && !fsr4.available && !fsr4.checked) {
        ImGui::PushTextWrapPos(0.0f);
        ImGui::TextColored(kOrange,
                           tr("FSR 4.1.2 is not offered: the runtime has not checked the FidelityFX provider yet. Your FSR 4 selection is kept."));
        ImGui::PopTextWrapPos();
    } else if (fsr4.checked && !fsr4.available && (fsr4_selected || !fsr4.fallback.empty())) {
        const std::string why = fsr4.reason.empty() ? "the runtime did not give a reason." : fsr4.reason;
        ImGui::PushTextWrapPos(0.0f);
        if (fsr4_selected) {
            if (!fsr4.fallback.empty())
                ImGui::TextColored(kOrange,
                                   tr("FSR 4.1.2 is unavailable: %s Your FSR 4 selection is kept, but FSR 4 does not run. The FidelityFX path "
                                      "falls back to %s."),
                                   why.c_str(), fsr4.fallback.c_str());
            else
                ImGui::TextColored(kOrange,
                                   tr("FSR 4.1.2 is unavailable: %s Your FSR 4 selection is kept, but FSR 4 does not run, and no FSR 3.1 fallback "
                                      "is available."),
                                   why.c_str());
        } else {
            ImGui::TextDisabled(tr("FSR 4.1.2 is not offered on this GPU/driver: %s %s is used instead when the FidelityFX upscaler runs."),
                                 why.c_str(), fsr4.fallback.c_str());
        }
        ImGui::PopTextWrapPos();
    }
}

void upscaler_group(Menu& m) {
    section("Upscaler and frame generation");
    if (begin_rows("ups")) {
        upscaling_row(m);
        const IniKey& up = *ini_key("dlss", "upscaler");
        ini_combo_row(m, up, "DLSS replacement",
                      "What answers the game's DLSS calls. TAAU needs nothing; DLSS needs an RTX GPU and the Streamline DLLs ([upscale] dlss_dll); "
                      "FSR 4 / 3 runs AMD's FidelityFX path with the FSR 4.1.2 or FSR 3.1 provider the Upscaling row selects (upscalers\\fsr next to "
                      "the launcher, or [upscale] fsr_dll); XeSS runs on any GPU with DP4a (best on Intel Arc) and needs libxess.dll "
                      "(upscalers\\xess next to the launcher, or [upscale] xess_dll) and the Visual C++ 2015-2022 runtime. One that cannot run falls "
                      "back to TAAU and the log names the missing file. Choosing DLSS or XeSS (or Auto with the DLLs present) takes effect at the next start.",
                      kUpscalerNames, kUpscalerVals, 6);
        const std::string u = lower(ini_now(up));
        if (u == "dlss" || u == "auto") {
            const IniKey& pk = *ini_key("dlss", "preset");
            ini_combo_row(m, pk, "DLSS model",
                          "The neural network DLSS runs. The transformer models (K, J, L, M) look best; L and M are the second generation, M the faster "
                          "of them. Default lets the DLSS file decide (K at full render size). A DLSS file without the chosen model uses its default. "
                          "Applies at once.",
                          std::array<const char*, 5>{"Default (the DLSS file decides)", "K (transformer)", "J (transformer)", "L (transformer, 2nd generation)",
                                                     "M (transformer, 2nd generation, faster)"}.data(),
                          std::array<const char*, 5>{"default", "k", "j", "l", "m"}.data(), 5);
            extras::set_dlss_preset(std::max(0, extras::dlss_preset_from_word(ini_now(pk))));
        }
        if (u == "fsr3")
            ini_combo_row(m, *ini_key("dlss", "sharpness"), "FidelityFX sharpening",
                          "Sharpening of the FidelityFX path (FSR 4.1.2 / 3.1).",
                          std::array<const char*, 5>{"Off", "0.25", "0.5", "0.75", "1 (sharpest)"}.data(),
                          std::array<const char*, 5>{"0", "0.25", "0.5", "0.75", "1"}.data(), 5);
        if (u == "taau" || u.empty())
            ini_combo_row(m, *ini_key("dlss", "history_weight"), "TAAU history",
                          "How much of the history TAAU keeps: higher is smoother and slower to follow change.",
                          std::array<const char*, 5>{"6 (sharper in motion)", "8", "12 (default)", "16", "24 (smoother)"}.data(),
                          std::array<const char*, 5>{"6", "8", "12", "16", "24"}.data(), 5);
        const IniKey& fg = *ini_key("dlss", "frame_gen");
        {
            row(m, "Frame generation", When::Restart,
                "One generated frame per rendered frame; the HUD is taken from the real frame. Keep vsync and low latency off. DLSS-G needs "
                "an RTX 40 or newer GPU, the Streamline DLLs (with the five frame generation adds) and Windows' hardware-accelerated GPU "
                "scheduling; FSR 3 runs on any GPU and needs amd_fidelityfx_vk.dll v1.1.4 (in upscalers\\fsr next to the launcher).");
            if (!env_locked(fg)) {
                std::string v = lower(ini_now(fg));
                if (v == "1") v = "dlss";
                if (v == "3") v = "fsr3";
                int idx = -1;
                for (int i = 0; i < 3; ++i)
                    if (v == kFgVals[i]) idx = i;
                if (combo(m, "##fg", &idx, kFgNames, 3, ("Other: " + ini_now(fg)).c_str())) ini_put(m, fg, kFgVals[idx]);
                pending_note(ini_pending(m, fg), ini_boot(m, fg));
            }
        }
        end_rows();
    }
    const char* in_use = nvn::be::dlss_upscaler_in_use();
    ImGui::TextDisabled(tr("Running: %s; frame generation %s."), in_use ? in_use : "no DLSS call yet",
                        extras::framegen_vsync_paused() ? "paused: vsync is on and the display is under twice the game's frame rate"
                        : extras::framegen_running()    ? "on"
                        : extras::framegen_requested()  ? "asked for, not running (see the log)"
                                                        : "off");
    // "found" only when every file the feature needs is there (the log names a missing one)
    ImGui::Spacing();
    ImGui::TextDisabled("%s", tr("Files found"));
    if (ImGui::BeginTable("##ups_files", 2, ImGuiTableFlags_SizingStretchSame | ImGuiTableFlags_PadOuterX)) {
        const struct {
            const char* name;
            bool found;
        } checks[] = {
            {"DLSS", extras::temporal_dlss_available()},
            {"DLSS-G", extras::streamline_framegen_files()},
            {"FSR 4 / 3 upscaling", extras::temporal_ffx_available()},
            {"FSR 3 frame generation", extras::ffx_fg_files()},
            {"XeSS", extras::temporal_xess_available()},
        };
        for (const auto& check_row : checks) {
            ImGui::TableNextColumn();
            pill(check_row.found ? tr("ready") : tr("missing"), check_row.found ? kGreen : kRed);
            ImGui::SameLine();
            ImGui::TextUnformatted(tr(check_row.name));
        }
        ImGui::EndTable();
    }
    ImGui::PushTextWrapPos(0.0f);
    ImGui::TextDisabled("%s", tr("Put the vendor files beside the game, in upscalers\\<name>, or anywhere in the engine folder tree. The runtime checks the game, launcher and engine folders at startup."));
    ImGui::PopTextWrapPos();
    if (extras::framegen_requested() && (m.edit.display.vsync || m.edit.extras.latency.mode != extras::LatencyMode::Off))
        ImGui::TextColored(kOrange, "%s", tr("Frame generation works best with vsync and low latency off (Frame rate tab). With vsync on, the game "
                                             "renders at most half the display's refresh rate."));
}

void hdr_group(UiHost& host, Menu& m) {
    extras::HdrSettings& h = m.edit.extras.hdr;
    section("HDR");
    if (begin_rows("hdr")) {
        row(m, "HDR output", When::Restart, "Off keeps SDR; Auto uses HDR when the display and Windows offer it; On runs the HDR pipeline anyway; Native uses the levels the game declares for an HDR TV.");
        int mode = static_cast<int>(h.mode);
        if (combo(m, "##hm", &mode, kHdrModeNames, 4)) {
            h.mode = static_cast<extras::HdrMode>(mode);
            apply(host, m);
        }
        pending_note(h.mode != m.boot.extras.hdr.mode, kHdrModeNames[static_cast<int>(m.boot.extras.hdr.mode)]);
        if (h.mode == extras::HdrMode::Off) {   // HDR off: only the switch itself; the rest shows again once it is picked
            ImGui::TextDisabled("%s", tr("HDR output is off: the signal, brightness and HDR look rows appear when it is set to Auto, On or Native."));
            end_rows();
            return;
        }
        row(m, "Signal", When::Restart, "HDR10 or scRGB; Auto picks HDR10 when the display offers it.");
        int fmt = static_cast<int>(h.format);
        if (combo(m, "##hf", &fmt, kHdrFormatNames, 3)) {
            h.format = static_cast<extras::HdrFormat>(fmt);
            apply(host, m);
        }
        pending_note(h.format != m.boot.extras.hdr.format, kHdrFormatNames[static_cast<int>(m.boot.extras.hdr.format)]);
        row(m, "Peak brightness", When::Live, "Nits of the brightest highlights; 0 = what the display reports.");
        if (zero_or_min_slider(m, "##pk", &h.peak_nits, 200, 4000, 50, "auto")) apply(host, m);
        row(m, "Game brightness", When::Live, "Nits of ordinary white; 0 = Windows' SDR content brightness (203 without it).");
        if (zero_or_min_slider(m, "##pw", &h.paper_white_nits, 80, 500, 10, "auto")) apply(host, m);
        row(m, "Highlight boost", When::Live, "0 keeps the SDR look, 1 lets highlights reach the peak, 2 pushes them further.");
        if (slider(m, "##hb", &h.highlight_boost, 0.0, 2.0, 0.1, "%.2f")) apply(host, m);
        row(m, "UI brightness", When::Live, "Nits of white in menus, text and the HUD. Set to 0 to match game brightness. HDR output only.");
        if (zero_or_min_slider(m, "##ui", &h.ui_nits, 40, 500, 10, "same as game brightness")) apply(host, m);
        row(m, "Highlight saturation", When::Live, "0 = the game's highlights, which turn white as they brighten; higher keeps the scene's own colour in bright highlights (fire, magic, sunsets). Colours below game brightness stay the same.");
        if (slider(m, "##hs", &h.highlight_saturation, 0.0, 1.0, 0.05, "%.2f")) apply(host, m);
        row(m, "Hue preservation", When::Live, "0 = the game's tone curve, which shifts strong colours as they brighten (orange toward yellow, deep blue toward cyan). Higher keeps the scene's own hues through the whole range. HDR.");
        if (slider(m, "##hp", &h.hue_preserve, 0.0, 1.0, 0.05, "%.2f")) apply(host, m);
        row(m, "Wide colour", When::Restart, "HDR enhancement: keeps the colours the game itself renders beyond the standard range (it lights the scene in BT.2020), which SDR has to clip. Everything inside the standard range stays as in SDR. Off = SDR colours exactly.");
        if (check(m, "##wg", &h.wide_gamut)) apply(host, m);
        row(m, "Dither output", When::Live, "Adds very fine noise before the picture goes to the display, hiding faint steps in smooth dark gradients (night skies, fades).");
        if (check(m, "##dt", &h.dither)) apply(host, m);
        row(m, "Colour expansion", When::Live, "0 keeps the game's SDR colours exactly; higher pushes strongly saturated colours into the wider HDR range. Taste, not accuracy.");
        if (slider(m, "##ge", &h.gamut_expand, 0.0, 1.0, 0.05, "%.2f")) apply(host, m);
        end_rows();
    }
    const extras::HdrState hs = extras::hdr_state();
    ImGui::TextDisabled(tr("Now: HDR scene %s, swapchain %s, game brightness %.0f, peak %.0f nits; the display reports HDR: %s"), hs.scene_hdr ? "on" : "off",
                        extras::output_kind_name(hs.output), static_cast<double>(hs.paper_white_nits), static_cast<double>(hs.peak_nits),
                        hs.display_hdr ? "yes" : "no");
}

void grading_group(UiHost& host, Menu& m) {
    extras::HdrSettings& h = m.edit.extras.hdr;
    // The grade runs in the replacement HDR tone map only, so it shows with the HDR scene; in SDR Picture takes its place.
    if (extras::hdr_scene_active()) section("Scene grading");
    if (extras::hdr_scene_active() && begin_rows("grade")) {
        row(m, "Exposure", When::Live, "Brightness of the 3D scene before the tone map, in stops. 0 = the game's.");
        if (slider(m, "##ge", &h.grade_exposure, -2.0, 2.0, 0.1, "%+.1f")) apply(host, m);
        row(m, "Contrast", When::Live, "Scene contrast around mid grey, before the tone map. 1 = the game's.");
        if (slider(m, "##gc", &h.grade_contrast, 0.5, 1.5, 0.05, "%.2f")) apply(host, m);
        row(m, "Shadows", When::Live, "Above 1 lifts the scene below mid grey, below 1 deepens it. 1 = the game's.");
        if (slider(m, "##gsh", &h.grade_shadows, 0.5, 1.5, 0.05, "%.2f")) apply(host, m);
        row(m, "Highlights", When::Live, "Above 1 brightens the scene above mid grey, below 1 tames it. 1 = the game's.");
        if (slider(m, "##ghl", &h.grade_highlights, 0.5, 1.5, 0.05, "%.2f")) apply(host, m);
        row(m, "Saturation", When::Live, "Scene colour intensity before the tone map (the UI is not touched). 1 = the game's.");
        if (slider(m, "##gsa", &h.grade_saturation, 0.0, 2.0, 0.1, "%.2f")) apply(host, m);
        end_rows();
    }
    section("Post effects");
    if (begin_rows("post")) {
        row(m, "Bloom", When::Live, "Strength of the game's glow around bright lights. 1 = the game's, 0 = none. SDR and HDR.");
        if (slider(m, "##bl", &h.bloom, 0.0, 4.0, 0.1, "%.2f")) apply(host, m);
        row(m, "Sharpening", When::Live, "Strength of the game's own sharpening of the finished picture. 1 = the game's, 0 = none. SDR and HDR.");
        if (slider(m, "##sp", &h.sharpen, 0.0, 3.0, 0.1, "%.2f")) apply(host, m);
        row(m, "Motion blur", When::Live, "Strength of the game's camera motion blur. 1 = the game's, 0 = none, 2 = twice the blur length. SDR and HDR.");
        if (slider(m, "##mb", &h.motion_blur, 0.0, 2.0, 0.1, "%.2f")) apply(host, m);
        row(m, "Depth of field", When::Live, "Strength of the game's out-of-focus blur. 1 = the game's, 0 = everything sharp, 2 = a wider aperture: more blur, starting closer to the focus. SDR and HDR.");
        if (slider(m, "##df", &h.depth_of_field, 0.0, 2.0, 0.1, "%.2f")) apply(host, m);
        row(m, "Vignette", When::Live, "Strength of the darkened screen edges in the scenes that have one (the world map, some story scenes). 1 = the game's, 0 = none. SDR and HDR.");
        if (slider(m, "##vg", &h.vignette, 0.0, 2.0, 0.1, "%.2f")) apply(host, m);
        row(m, "Compare with the game", When::Live, "Testing aid: the left half of the screen as the game draws it, the right half with your scene grading, highlight saturation and sharpening (HDR needed for grading and highlight saturation).");
        if (check(m, "##cmp", &h.compare)) apply(host, m);
        end_rows();
    }
}

void picture_group(UiHost& host, Menu& m) {
    extras::PictureSettings& c = m.edit.extras.picture;
    section("Picture");
    if (begin_rows("pic")) {
        row(m, "Preset", When::Live, "Neutral is the game's own picture; Vivid adds a little contrast and colour.");
        int preset = c.neutral() ? 0 : -1;
        extras::PictureSettings vivid;
        extras::picture_preset("vivid", &vivid);
        if (c.contrast == vivid.contrast && c.saturation == vivid.saturation && c.black == vivid.black && c.gamma == vivid.gamma) preset = 1;
        constexpr const char* kPresets[] = {"Neutral", "Vivid"};
        if (combo(m, "##pp", &preset, kPresets, 2, "Custom")) {
            extras::picture_preset(preset == 0 ? "neutral" : "vivid", &c);
            extras::set_picture_live(c);
            apply(host, m);
        }
        struct S { const char* label; const char* id; double* v; double lo, hi, step; const char* fmt; const char* help; };
        const S rows[] = {{"Contrast", "##ct", &c.contrast, 0.5, 1.5, 0.05, "%.2f", "Spreads the tones from mid grey; 1 is the game's own."},
                          {"Saturation", "##sa", &c.saturation, 0.0, 2.0, 0.1, "%.2f", "Colour intensity; 0 is grey, 1 the game's own."},
                          {"Black level", "##bl", &c.black, -0.5, 0.25, 0.01, "%.2f", "Below 0 pulls dark tones to black, above 0 lifts them."},
                          {"Gamma", "##gm", &c.gamma, 0.5, 2.0, 0.05, "%.2f", "Mid-tone brightness: above 1 brightens."}};
        for (const S& s : rows) {
            row(m, s.label, When::Live, s.help);
            bool d = false;
            const bool commit = slider(m, s.id, s.v, s.lo, s.hi, s.step, s.fmt, &d);
            if (d || commit) extras::set_picture_live(c);   // shows while dragged
            if (commit) apply(host, m);
        }
        end_rows();
    }
}

// The tier a running render scale reads as, named the way the ratio list names it. The percent comes from the pass's own extents, so a
// hand-written render_ratio (0.7) or a resolution the game picked itself shows its nearest tier beside the exact percent.
const char* live_tier_name(int percent) {
    if (percent <= 0) return "unknown";
    if (percent >= 99) return "native (DLAA)";
    if (percent >= 67) return "quality";
    if (percent >= 59) return "balanced";
    if (percent >= 50) return "performance";
    if (percent >= 33) return "ultra performance";
    return "below ultra performance";
}

// Graphics > Live render state (render_status.h): what ran, at which sizes, and whether frame generation really inserts frames. Read only:
// no row writes anything, and the snapshot is a plain copy taken here (the render thread publishes at most four times a second).
void live_status_group() {
    const render_status::Snapshot s = render_status::snapshot();
    // The same numbers in the log, once a second, while the page is open: what the rows say can be checked against the render thread's own
    // lines (nvn.dlss: network 2: first evaluation ...) without a screenshot.
    if (nxrt::log_enabled(nxrt::LogLevel::Debug)) {
        static uint64_t last = 0;
        const uint64_t now = FrameLimiter::now_ns();
        if (!last || now - last >= 1000000000ull) {
            last = now;
            NXLOG_D(kTag,
                    "live render state: seen %d, upscaler %s -> %s (fallback %d)%s%s, render %dx%d -> %dx%d (%d%%), screen %dx%d, "
                    "frame generation %s (dlss %d, fsr3 %d), pause %s, status %u, %u game frames, %u shown, %u generated (%.1f -> %.1f fps), measured %d",
                    s.seen ? 1 : 0, render_status::backend_name(s.configured), render_status::backend_name(s.actual), s.fallback ? 1 : 0,
                    s.reason[0] ? ", reason: " : "", s.reason, s.render_w, s.render_h, s.output_w, s.output_h, s.percent, s.screen_w, s.screen_h,
                    render_status::framegen_name(s.fg), s.fg_dlss ? 1 : 0, s.fg_ffx ? 1 : 0, render_status::pause_name(s.pause), s.status,
                    s.game_frames, s.shown_frames, s.generated, s.game_fps, s.shown_fps, s.measured ? 1 : 0);
        }
    }
    section("Live render state");
    if (!s.seen && s.fg == render_status::FrameGen::Unknown) {
        ImGui::TextDisabled("%s", tr("Nothing has been rendered yet."));
        return;
    }
    if (s.seen) {
        // The backend that really ran, and the one the configuration asked for when they differ.
        if (s.fallback)
            ImGui::Text(tr("Upscaler: %s -> %s (fell back)"), tr(render_status::backend_name(s.configured)),
                        tr(render_status::backend_name(s.actual)));
        else
            ImGui::Text(tr("Upscaler: %s (%s)"), tr(render_status::backend_name(s.actual)),
                        s.configured == render_status::Backend::Auto ? tr("chosen by Auto") : tr("as configured"));
        if (s.fallback && s.reason[0]) ImGui::TextWrapped("%s", s.reason);
        // The pass's own extents: the input it upscaled and the output it wrote.
        if (s.output_w > 0)
            ImGui::Text(tr("Render %d x %d -> %d x %d (%d%%, %s)"), s.render_w, s.render_h, s.output_w, s.output_h, s.percent,
                        tr(live_tier_name(s.percent)));
        if (s.screen_w > 0 && (s.screen_w != s.output_w || s.screen_h != s.output_h))
            ImGui::Text(tr("Screen %d x %d"), s.screen_w, s.screen_h);
    }
    // Frame generation: the backend, its lifecycle, and the presents it counted in the last window.
    const char* backend = s.fg_dlss ? "DLSS Frame Generation" : s.fg_ffx ? "FSR 3 frame generation" : tr("none");
    ImGui::Text(tr("Frame generation: %s (%s)"), tr(render_status::framegen_name(s.fg)), backend);
    if (s.fg == render_status::FrameGen::Paused && s.pause != render_status::Pause::None)
        ImGui::TextWrapped(tr("Why it is paused: %s"), tr(render_status::pause_name(s.pause)));
    if (s.measured && s.game_frames > 0) {
        // Three separate numbers, because the backend's own count covers every present: the game's frames, what reached the display, and
        // the extra frames the difference proves.
        ImGui::Text(tr("Last window: %u game frames, %u frames shown, %u generated (%.1f -> %.1f fps)"), s.game_frames, s.shown_frames, s.generated,
                    s.game_fps, s.shown_fps);
        if (s.fg == render_status::FrameGen::Generating && s.generated == 0)
            ImGui::TextColored(kOrange, "%s", tr("Set up, but no extra frame was presented in the last window: not confirmed to be inserting frames."));
    } else if (s.fg == render_status::FrameGen::Ready) {
        ImGui::TextColored(kOrange, "%s", tr("Set up, actual frame insertion not confirmed yet."));
    }
    if (s.fg_dlss && s.status) ImGui::TextDisabled(tr("Streamline status %u"), s.status);
}

// [display] npc_distance (fefw_crowd.cpp): the hub crowd's model limit, display distance and draw budget
constexpr const char* kNpcNames[] = {"Console (the game's own)", "1.5x", "2x", "3x", "4x"};
constexpr double kNpcVals[] = {1.0, 1.5, 2.0, 3.0, 4.0};

std::string npc_name(double k) {
    for (size_t i = 0; i < std::size(kNpcVals); ++i)
        if (std::fabs(k - kNpcVals[i]) < 1e-6) return tr(kNpcNames[i]);
    char b[32];
    std::snprintf(b, sizeof b, "%.2fx", k);
    return b;
}

// Graphics preset: the seven keys of fefw_presets.h together; Custom when they hold anything else.
void preset_group(Menu& m) {
    section("Preset");
    if (!begin_rows("preset")) return;
    row(m, "Graphics preset", When::Restart,
        "Sets Render scale, Shadow resolution, Quality and the four detail settings together. Low is for a slower GPU or a handheld PC; "
        "Medium is the console's picture (the defaults); High and Ultra render sharper. Output size and the upscaler are not changed; a fixed "
        "render size is cleared.");
    int idx = graphics_preset_current();
    const IniKey& fixed = *ini_key("fefw", "render");
    // a key set by an environment variable wins over the file: a preset could not apply, so the row is locked and says which one
    const IniKey* locked = ini_env(fixed) ? &fixed : nullptr;
    for (int k = 0; k < kPresetKeyCount && !locked; ++k)
        if (ini_env(*ini_key("fefw", kPresetKeys[k]))) locked = ini_key("fefw", kPresetKeys[k]);
    if (locked) {
        ImGui::AlignTextToFramePadding();
        ImGui::TextDisabled(tr("%s ([fefw] %s is set by %s)"), tr(idx >= 0 ? kPresetNames[idx] : "Custom"), locked->key,
                            config_env_name(locked->sec, locked->key).c_str());
    } else if (combo(m, "##preset", &idx, kPresetNames, kGraphicsPresetCount)) {
        const GraphicsPreset& p = kGraphicsPresets[idx];
        if (!ini_now(fixed).empty()) ini_put(m, fixed, "");
        for (int k = 0; k < kPresetKeyCount; ++k) {
            const IniKey& key = *ini_key("fefw", kPresetKeys[k]);
            if (normalized(key, ini_now(key)) != normalized(key, p.values[k])) ini_put(m, key, p.values[k]);
        }
        NXLOG_I(kTag, "graphics preset %s", p.name);
    }
    end_rows();
}

void detail_group(UiHost& host, Menu& m) {
    section("Graphics detail");
    ImGui::TextWrapped("%s", tr("The game's own graphics settings files, edited as they load: these apply on restart."));
    if (!begin_rows("detail")) return;
    ini_combo_row(m, *ini_key("fefw", "reflections"), "Reflections",
                  "Screen-space reflections on floors and water. Reduced takes 8 rays instead of 32 and mostly helps in the hubs.",
                  kReflectionNames, kReflectionVals, 3);
    ini_combo_row(m, *ini_key("fefw", "ambient_occlusion"), "Ambient occlusion",
                  "The soft shading in corners. Off saves GPU time everywhere, with flatter lighting.", kDetailOnOffNames, kDetailOnOffVals, 2);
    ini_combo_row(m, *ini_key("fefw", "crowd_detail"), "Crowd detail",
                  "Reduced: crowd characters switch to their simpler models twice as soon, lightening busy towns and battles.",
                  kDetailLevelNames, kDetailLevelVals, 2);
    ini_combo_row(m, *ini_key("fefw", "scenery_detail"), "Scenery detail",
                  "Reduced: scenery switches to its simpler versions at 60% of the distance (50 m becomes 30 m).", kDetailLevelNames,
                  kDetailLevelVals, 2);
    // [display] npc_distance (fefw_crowd.cpp): the hub crowd's model limit, display distance and draw budget
    row(m, "NPC limit", When::Restart,
        "How many townspeople a town shows. The game keeps at most 70 different NPC models loaded, shows them within 80 m and under a "
        "draw budget; past those limits townspeople are hidden, even close by, and pop in as you walk. This multiplies all three. "
        "More memory and CPU work. Console = exactly the game's behaviour.");
    int nidx = -1;
    for (int i = 0; i < static_cast<int>(std::size(kNpcVals)); ++i)
        if (std::fabs(m.edit.display.npc_distance - kNpcVals[i]) < 1e-6) nidx = i;
    const std::string nother = std::string(tr("Custom")) + ": " + npc_name(m.edit.display.npc_distance);
    bool reset_npc = false;
    if (std::fabs(m.edit.display.npc_distance - 1.0) > 1e-6) {
        reset_npc = ImGui::SmallButton(tr("Reset"));
        after_item(m);
        if (reset_npc) {
            m.edit.display.npc_distance = 1.0;
            apply(host, m);
        } else {
            ImGui::SameLine();
        }
    }
    if (!reset_npc && combo(m, "##npclimit", &nidx, kNpcNames, static_cast<int>(std::size(kNpcNames)), nother.c_str(), true)) {
        m.edit.display.npc_distance = kNpcVals[nidx];
        apply(host, m);
    }
    pending_note(std::fabs(m.edit.display.npc_distance - npc_distance_applied()) > 1e-6, npc_name(npc_distance_applied()));
    end_rows();
}

const IniKey kPaletteIni{"menu", "palette", "xion", Norm::Text, false, "menu palette"};
const IniKey kHueIni{"menu", "hue", "-1", Norm::Number, false, "menu accent hue"};
constexpr const char* kPaletteNames[] = {"XiØN", "Arcade", "FE", "Ember", "Verdant", "Frost"};
constexpr const char* kPaletteVals[] = {"xion", "arcade", "fe", "ember", "verdant", "frost"};

// The F1 menu's own colours. This is an overlay preference, not a game setting:
// it never reaches the renderer, the save file or gameplay. The six schemes are
// the launcher's, and the hue slider changes only the accent family so neutral
// surfaces and body text keep their contrast.
void appearance_group(Menu& m) {
    section("F1 menu appearance");
    if (begin_rows("appearance")) {
        row(m, "Base theme", When::Live, "The launcher's six colour schemes, applied to this menu and the other EmblemWeave overlays. It changes no game rendering and is saved in fefw.ini.");
        int idx = static_cast<int>(ui_theme::palette());
        if (combo(m, "##palette", &idx, kPaletteNames, static_cast<int>(std::size(kPaletteNames)))) {
            const auto selected = static_cast<ui_theme::Palette>(idx);
            ui_theme::apply_palette(selected, ui_theme::hue());
            ini_put(m, kPaletteIni, kPaletteVals[idx]);
        }

        bool custom = ui_theme::hue() >= 0;
        row(m, "Custom accent hue", When::Live, "Replaces only the scheme's accent, hover, highlight and pressed colours with a palette generated from one hue. Backgrounds and text stay neutral and readable.");
        if (check(m, "##hue_on", &custom)) {
            const int hue = custom ? (ui_theme::hue() >= 0 ? ui_theme::hue() : 210) : -1;
            ui_theme::apply_palette(ui_theme::palette(), hue);
            ini_put(m, kHueIni, std::to_string(hue));
        }

        if (ui_theme::hue() >= 0) {
            row(m, "Hue", When::Live, "0 is red, 60 yellow, 120 green, 180 cyan, 240 blue and 300 magenta. The preview is live; the value is saved when the slider is released or stepped.");
            bool moved = false;
            double hue = ui_theme::hue();
            const bool commit = slider(m, "##hue", &hue, 0.0, 359.0, 1.0, "%.0f°", &moved);
            if (moved || commit) ui_theme::apply_palette(ui_theme::palette(), static_cast<int>(hue));
            if (commit) ini_put(m, kHueIni, std::to_string(static_cast<int>(hue)));
        }

        row(m, "Reset accent", When::Live, "Return to the selected base theme's own accent. The base theme and any other launcher setting are left alone.");
        if (button(m, "Use the base theme's colours")) {
            ui_theme::apply_palette(ui_theme::palette(), -1);
            ini_put(m, kHueIni, "-1");
        }
        end_rows();
    }
}

void graphics_page(UiHost& host, Menu& m) {
    appearance_group(m);
    ImGui::TextDisabled("%s", tr("Game graphics (presets, output size, render scale, shadows, detail, ultrawide and NPC limit) are under Advanced > Game. This page keeps the renderer's own controls."));
    hdr_group(host, m);
    grading_group(host, m);
    if (!extras::hdr_scene_active()) {   // SDR only: with HDR on, Scene grading takes its place
        ImGui::TextDisabled("%s", tr("Scene grading needs the HDR tone map (HDR output); in SDR the Picture rows below set the look instead."));
        picture_group(host, m);
    }
}

void upscaling_page(UiHost& host, Menu& m) {
    section("Upscaling and frame generation");
    ImGui::TextWrapped("%s", tr("The upscaler runs after the game's own render scale. Dynamic resolution is a separate controller; it is not available in this replay path (see Performance)."));
    upscaler_group(m);
    live_status_group();
    (void)host;
}

// ---- Performance -------------------------------------------------------------------------------------------------------------------------
constexpr const char* kModeNames[] = {"Automatic", "Conservative", "Balanced", "Aggressive", "Manual"};
constexpr const char* kModeVals[] = {"automatic", "conservative", "balanced", "aggressive", "manual"};
constexpr const char* kSceneNames[] = {"Auto (from the workload)", "Exploration", "Crowded", "Combat", "Cinematic", "Menu", "Loading"};
constexpr const char* kSceneVals[] = {"auto", "exploration", "crowded", "combat", "cinematic", "menu", "loading"};
constexpr int kTargetFps[] = {30, 45, 60, 72, 90, 120, 144, 165, 240};
constexpr const char* kResidencyNames[] = {"Auto (recommended)", "On", "Off"};
constexpr const char* kResidencyVals[] = {"auto", "on", "off"};

ImVec4 bottleneck_tint(nxrt::perf::Bottleneck b) {
    switch (b) {
        case nxrt::perf::Bottleneck::None: return kGreen;
        case nxrt::perf::Bottleneck::Vram:
        case nxrt::perf::Bottleneck::Shader: return kOrange;
        default: return kAccentHi;
    }
}

void perf_status_table(const nxrt::perf::Status& s, bool full) {
    if (!s.loaded) {
        ImGui::TextDisabled("%s", tr("Waiting for the first presented frame."));
        return;
    }
    if (ImGui::BeginTable("##perfstat", 2, ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_BordersInnerV)) {
        ImGui::TableSetupColumn("##name", ImGuiTableColumnFlags_WidthStretch, 0.42f);
        ImGui::TableSetupColumn("##value", ImGuiTableColumnFlags_WidthStretch, 0.58f);
        auto line = [&](const char* name, const ImVec4& tint, const char* fmt, auto... args) {
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            ImGui::TextDisabled("%s", tr(name));
            ImGui::TableSetColumnIndex(1);
            ImGui::TextColored(tint, fmt, args...);
        };
        line("Bottleneck", bottleneck_tint(s.bottleneck), "%s", tr(nxrt::perf::bottleneck_name(s.bottleneck)));
        line("Scene profile", kInk, "%s  (%s)", tr(nxrt::perf::scene_name(s.scene)), s.profile_reason);
        line("Average", kInk, "%.1f fps  (%.2f ms)", s.avg_fps, s.avg_fps > 0 ? 1000.0 / s.avg_fps : 0.0);
        line("1% low", s.low1_fps < s.avg_fps * 0.7 ? kOrange : kInk, "%.1f fps", s.low1_fps);
        line("0.1% low", s.low01_fps < s.avg_fps * 0.5 ? kOrange : kInk, "%.1f fps", s.low01_fps);
        line("Frame time P50 / P95 / P99", kInk, "%.2f / %.2f / %.2f ms", s.p50_ms, s.p95_ms, s.p99_ms);
        line("Active CPU / total GPU", kInk, "%.2f / %.2f ms", s.cpu_ms, s.gpu_ms);
        line("Upload / replay", kInk, "%.2f / %.2f ms", s.upload_ms, s.replay_ms);
        if (full) {
            if (s.vram_percent >= 0) line("VRAM budget used", s.vram_percent >= 92 ? kOrange : kInk, "%d%%", s.vram_percent);
            else line("VRAM budget used", kMuted, "%s", tr("not known"));
            line("Shader backlog", s.shader_backlog >= 16 ? kOrange : kInk, "%d", s.shader_backlog);
            line("Controller", s.enabled ? kGreen : kMuted, "%s, %s, target %d fps", s.enabled ? tr("on") : tr("off"),
                 tr(nxrt::perf::mode_name(s.mode)), s.target_fps);
            line("Texture mip offset", s.mip_bias > 0.01f ? kOrange : kInk, "%+.2f  (ceiling %.2f)", static_cast<double>(s.mip_bias),
                 static_cast<double>(s.max_mip_bias));
            line("Changes / spikes", kInk, "%llu / %llu", static_cast<unsigned long long>(s.adjustments),
                 static_cast<unsigned long long>(s.spikes));
        }
        ImGui::EndTable();
    }
    if (s.action[0]) ImGui::TextColored(kAccentHi, "%s", s.action);
    if (s.event_count > 0 && ImGui::TreeNode(tr("Decision history"))) {
        for (int i = 0; i < s.event_count; ++i) ImGui::BulletText("%s", s.events[i]);
        ImGui::TreePop();
    }
}

void limitation(const char* name, const char* why) {
    ImGui::Bullet();
    ImGui::TextUnformatted(tr(name));
    ImGui::Indent(px(18));
    ImGui::TextWrapped("%s", tr(why));
    ImGui::Unindent(px(18));
    ImGui::Spacing();
}

void framerate_page(UiHost& host, Menu& m, const play::LiveStatus& live, gfx::Overlay& ov);

void performance_page(Menu& m) {
    const nxrt::perf::Status ps = nxrt::perf::status();
    section("Adaptive performance controller");
    ImGui::TextWrapped("%s", tr("One policy evaluates frame time, percentiles, GPU load, VRAM, uploads and shader work. It explains every decision below; no setting changes silently."));
    if (begin_rows("ctrl")) {
        ini_check_row(m, *ini_key("perf", "enabled"), "Enable the controller",
                      "Measures every presented frame and classifies the dominant bottleneck. Off leaves all user settings alone and only records timings.");
        const IniKey& kmode = *ini_key("perf", "mode");
        row(m, "Operating mode", When::Live, "Automatic adapts the strength to the measured pressure; Conservative, Balanced and Aggressive use a fixed strength; Manual never actuates.");
        if (!env_locked(kmode)) {
            const std::string now = normalized(kmode, ini_now(kmode));
            int idx = 0;
            for (int i = 0; i < 5; ++i) if (now == kModeVals[i]) idx = i;
            if (combo(m, "##mode", &idx, kModeNames, 5)) ini_put(m, kmode, kModeVals[idx]);
        }
        const IniKey& kfps = *ini_key("perf", "target_fps");
        row(m, "Target frame rate", When::Live, "The frame-time budget the controller aims for; it is not a frame limiter. The Pacing tab owns the limiter.");
        if (!env_locked(kfps)) {
            const int now = std::atoi(ini_now(kfps).c_str());
            static const char* const kFpsNames[] = {"30 fps", "45 fps", "60 fps", "72 fps", "90 fps", "120 fps", "144 fps", "165 fps", "240 fps"};
            int idx = -1;
            for (int i = 0; i < static_cast<int>(std::size(kTargetFps)); ++i) if (kTargetFps[i] == now) idx = i;
            char custom[32];
            std::snprintf(custom, sizeof custom, "%d fps (set in fefw.ini)", now);
            if (combo(m, "##tfps", &idx, kFpsNames, static_cast<int>(std::size(kFpsNames)), custom)) ini_put(m, kfps, std::to_string(kTargetFps[idx]));
        }
        ini_check_row(m, *ini_key("perf", "stability"), "Frame-time stability",
                      "Holds a quality reduction back while a spike settles, and records recurring spikes. It does not add synchronization to the frame loop.");
        ini_check_row(m, *ini_key("perf", "scene_profiles"), "Scene-aware profiles",
                      "Recognises exploration, crowded areas, combat, cinematics, menus and loading from workload shape, not location names. Combat and cinematics are protected from aggressive detail cuts.");
        const IniKey& kscene = *ini_key("perf", "scene_override");
        row(m, "Profile override", When::Live, "Auto chooses from the workload. A fixed profile is useful for A/B runs; it does not change the controller's bottleneck classification.");
        if (!env_locked(kscene)) {
            const std::string now = normalized(kscene, ini_now(kscene));
            int idx = 0;
            for (int i = 0; i < static_cast<int>(std::size(kSceneVals)); ++i) if (now == kSceneVals[i]) idx = i;
            if (combo(m, "##scene", &idx, kSceneNames, static_cast<int>(std::size(kSceneNames)))) ini_put(m, kscene, kSceneVals[idx]);
        }
        ini_check_row(m, *ini_key("perf", "adaptive_mip"), "Adaptive texture detail",
                      "Live. Under sustained GPU or VRAM pressure the sampler LOD bias moves toward cheaper mips. The native UI uses a separate path and stays sharp; high-frequency game surfaces can soften while the offset is active. It is the only visual setting the controller touches.");
        ini_float_row(m, *ini_key("perf", "max_mip_bias"), "Maximum mip offset",
                      "How far texture detail may fall. 0.25 is subtle, 0.75 is the default ceiling, 2.0 is aggressive. Only used when Adaptive texture detail is on.", 0.25, 2.0, 0.05, "%.2f");
        end_rows();
    }
    if (button(m, "Re-read the policy")) {
        nxrt::perf::reload();
        notify(m, "Adaptive controller policy reloaded from fefw.ini.");
    }
    ImGui::SameLine();
    if (button(m, "Reset measurements")) {
        nxrt::perf::test::reset();
        nxrt::perf::reload();
        notify(m, "Controller measurements cleared; texture detail restored.");
    }

    section("Live controller status");
    perf_status_table(ps, true);

    section("Renderer capabilities");
    ImGui::TextWrapped("%s", tr("The NVN replay path fixes render-target sizes, shadow maps and scene traversal when the game starts. These are honest limits, not hidden switches."));
    limitation("Adaptive geometry LOD", "Unsupported here: the game chooses LOD distances while it builds a scene; the replay path has no per-object LOD hook. Crowd and scenery detail remain startup settings in Graphics.");
    limitation("GPU occlusion culling", "Unsupported here: the replay renderer records the game's draws and has no hierarchical depth buffer or visibility pass. Adding one would change renderer ownership, not expose a toggle.");
    limitation("Adaptive shadow resolution", "Startup only: [fefw] shadow_size is read when the game builds its render config; its shadow maps cannot be resized live without breaking light correctness.");
    limitation("Adaptive effects quality", "Startup only: particle and effect quality live in the game's render config. Combat-critical effects are never removed.");
    limitation("Dynamic resolution", "Startup only: the game caches its render scale at the first frame. Use the game render scale in Graphics or the upscaler in Upscaling; neither is silently changed here.");
    limitation("GPU-driven rendering / indirect draws", "Unsupported: this replay renderer has no indirect submission path. A GPU-driven renderer is a separate project, not a checkbox.");
    limitation("Persistent object batching", "Not a separate path: the replay renderer records the game's draws in order, so merging them would change transparency and state semantics. [nvn] lean_draws already removes redundant state work without reordering.");

    section("Memory and streaming");
    ImGui::TextWrapped("%s", tr("These are the working systems this build already has, exposed here so they can be tuned and A/B tested. Restart rows are read once."));
    if (begin_rows("stream")) {
        ini_int_row(m, *ini_key("nvn", "staging_ring_mb"), "Upload staging ring",
                    "Persistent host buffer for texture uploads, reused as a ring instead of allocating pinned memory per texture. 0 restores per-upload buffers.", 0, 1024, 64, "%d MB");
        ini_int_row(m, *ini_key("nvn", "pool_upload_ms"), "Upload budget / frame",
                    "Render-thread milliseconds for asset textures that only a pool needs. Past it, they stream in over later frames instead of causing one long load-in frame.", 0, 24, 1, "%d ms");
        ini_check_row(m, *ini_key("nvn", "tex_prep"), "Background texture preparation",
                      "Hashes, cache reads, untiling and BC7 work happen on workers when the game initializes a texture, not on the render thread at first use.");
        ini_int_row(m, *ini_key("nvn", "tex_prep_threads"), "Preparation workers",
                    "0 chooses a third of the hardware threads (2 to 8). Lower it on a low-core CPU to keep the game and render threads responsive.", 0, 8, 1, "%d threads");
        ini_int_row(m, *ini_key("nvn", "tex_prep_mb"), "Preparation memory budget",
                    "Most finished or queued texture data held at once. Over it, the oldest unused results are dropped and prepared again only if needed.", 128, 4096, 128, "%d MB");
        ini_combo_row(m, *ini_key("gfx", "residency"), "VRAM residency",
                      "Demotes textures no recent draw uses when video memory approaches the budget, then restores them whole when a draw needs them again. Auto follows the GPU's capability and the Intel compatibility quirk.",
                      kResidencyNames, kResidencyVals, 3);
        ini_int_row(m, *ini_key("gfx", "residency_percent"), "Residency threshold",
                    "Share of the video-memory budget over which idle textures may be demoted. Higher uses more VRAM and demotes later; lower protects smaller cards.", 50, 100, 5, "%d%%");
        ini_check_row(m, *ini_key("nvn", "lean_draws"), "Lean draw replay",
                      "Existing optimization: applies only changed state, reads resolved bindings in place and pushes only changed uniform buffers. Disable only for troubleshooting.");
        end_rows();
    }

    section("Shader compilation and workers");
    limitation("Live worker resizing", "Worker pools are created when the game starts and own fixed queues and command buffers; resizing a running pool is unsupported. The rows below set the startup size and worker priority the pools actually use, which is the supported scheduling control on low-core CPUs.");
    if (begin_rows("shaders")) {
        ini_check_row(m, *ini_key("nvn", "prewarm"), "Pipeline prewarm",
                      "Records pipelines a draw created and builds them for the next run on worker threads. The persistent pipeline cache still works when this is off.");
        ini_check_row(m, *ini_key("nvn", "gpl"), "Pipeline library",
                      "Compiles shader parts on background threads and links them at the draw when the key file has no whole pipeline. Falls back to whole pipelines if the driver lacks VK_EXT_graphics_pipeline_library.");
        ini_int_row(m, *ini_key("nvn", "gpl_threads"), "Shader compile threads", "Worker threads that compile shader parts. 0 uses the runtime's core-aware default (a sixth of the hardware threads, 1 to 6).", 0, 12, 1, "%d threads");
        ini_int_row(m, *ini_key("nvn", "prewarm_threads"), "Prewarm threads", "Worker threads that build recorded pipelines. 0 uses the core-aware default.", 0, 8, 1, "%d threads");
        ini_int_row(m, *ini_key("nvn", "shader_preload_threads"), "Boot preload threads", "Threads that read prepared shaders at boot. 0 lets the shader loader choose; 6 is the built-in default.", 0, 16, 1, "%d threads");
        end_rows();
    }
    if (ps.shader_backlog > 0) ImGui::TextColored(kOrange, tr("Background shader work: %d job(s)."), ps.shader_backlog);
    else ImGui::TextDisabled("%s", tr("Background shader queue empty."));
}

void display_pacing_page(UiHost& host, Menu& m, const play::LiveStatus& live, gfx::Overlay& ov) {
    display_page(host, m, live);
    framerate_page(host, m, live, ov);
}

// ---- Frame rate -------------------------------------------------------------------------------------------------------------------------
constexpr int kFpsChoices[] = {-1, 0, 30, 60, 72, 90, 120, 144, 165, 240};
constexpr const char* kLatencyNames[] = {"Off", "Auto", "On", "Boost"};

void fps_name(int v, char* buf, size_t n) {
    if (v < 0) std::snprintf(buf, n, "Refresh rate");
    else if (v == 0) std::snprintf(buf, n, "Unlimited");
    else std::snprintf(buf, n, "%d fps", v);
}

void framerate_page(UiHost& host, Menu& m, const play::LiveStatus& live, gfx::Overlay& ov) {
    const ClockInfo ck = clock_info();
    section("The game's frame rate");
    ImGui::TextWrapped("%s", tr("The game steps its world by its own frame rate; the hooks that change it are installed at start."));
    if (begin_rows("game")) {
        const IniKey& k60 = *ini_key("fefw", "fps60");
        const IniKey& k120 = *ini_key("fefw", "fps120");
        row(m, "Gameplay frame rate", When::Restart,
            "30 is the game's own. 60 runs gameplay at 60 at the right speed. 120 needs a frame limit of 120 or more and a fast PC. "
            "Frame-rate fixes below keep frame-counted effects at their 30 fps speed.");
        if (!(ini_env(k60) || ini_env(k120))) {
            const auto is_on = [](const IniKey& k) { return normalized(k, ini_now(k)) == "1"; };
            int idx = is_on(k120) ? 2 : is_on(k60) ? 1 : 0;
            constexpr const char* kNames[] = {"30 (the game's own)", "60", "120"};
            if (combo(m, "##rate", &idx, kNames, 3)) {
                if (idx == 2) ini_put(m, k120, "1");
                else {
                    ini_put(m, k60, idx == 1 ? "1" : "0");
                    if (is_on(k120)) ini_put(m, k120, "0");
                }
            }
            const int running = ck.fps120 ? 2 : ck.fps60 ? 1 : 0;   // the hooks installed at start
            pending_note(idx != running, kNames[running]);
        } else {
            ImGui::TextDisabled(tr("set by the environment (%s / %s)"), config_env_name("fefw", "fps60").c_str(), config_env_name("fefw", "fps120").c_str());
        }
        constexpr const char* kSmooth[] = {"Auto (on at 60 and 120)", "On", "Off"};
        constexpr const char* kSmoothVals[] = {"auto", "1", "0"};
        ini_combo_row(m, *ini_key("fefw", "smooth_step"), "Smooth time step",
                      "Keeps the game clock exact when frames are uneven: the game's step plus a quarter of the time it still owes.", kSmooth,
                      kSmoothVals, 3);
        const IniKey& kfix = *ini_key("fefw", "frame_fixes");
        row(m, "Frame-rate fixes", When::Live,
            "At 60 and 120 fps: physics, capes and hair, cutscene shakes, map markers, menu animations and dialogue typing that count frames move at "
            "their 30 fps speed. [fefw] frame_fixes_skip in the ini turns single groups off.");
        if (!env_locked(kfix)) {
            constexpr const char* kFix[] = {"On", "Off"};
            int fidx = normalized(kfix, ini_now(kfix)) == "1" ? 0 : 1;
            if (combo(m, "##fix", &fidx, kFix, 2)) {
                frame_set_enabled(fidx == 0);   // applies at once (fefw_frame.cpp)
                ini_put(m, kfix, fidx == 0 ? "1" : "0");
            }
        }
        end_rows();
    }
    if (ck.valid)
        ImGui::TextDisabled(tr("Game clock %.3fx real time over %d s (1.000 is right), target %d fps, display rate %d, step %.2f frames"), ck.rate,
                            ck.window_s, ck.target, ck.display, static_cast<double>(ck.step));
    else
        ImGui::TextDisabled("%s", tr("Game clock: not running yet (title or loading)"));

    play::DisplaySettings& d = m.edit.display;
    section("Presentation");
    if (begin_rows("pres")) {
        row(m, "Vsync", When::Live, "Off: no forced vsync, the lowest latency; works with G-Sync / FreeSync and the frame limit. On: the display paces.");
        if (check(m, "##vs", &d.vsync)) apply(host, m);
        row(m, "Frame limit", When::Live, "Refresh rate follows the display. The game's own pace (30 / 60 / 120) still holds under it.");
        std::vector<std::string> names;
        int idx = -1;
        for (int i = 0; i < static_cast<int>(std::size(kFpsChoices)); ++i) {
            char b[32];
            fps_name(kFpsChoices[i], b, sizeof b);
            names.emplace_back(b);
            if (kFpsChoices[i] == d.fps_cap) idx = i;
        }
        std::vector<const char*> ptrs;
        for (const std::string& s : names) ptrs.push_back(s.c_str());
        char cur[32];
        fps_name(d.fps_cap, cur, sizeof cur);
        if (combo(m, "##cap", &idx, ptrs.data(), static_cast<int>(ptrs.size()), cur)) {
            d.fps_cap = kFpsChoices[idx];
            apply(host, m);
        }
        {
            const int want = ck.fps120 ? 120 : ck.fps60 ? 60 : 0;      // the gameplay rate the hooks installed at start run at
            const FrameLimiter* l = ov.context().limiter;
            if (want > 0 && d.fps_cap > 0 && d.fps_cap < want)
                ImGui::TextColored(kOrange, tr("%d fps gameplay raises this limit to %d fps while it is on (the setting itself stays %d)."), want, want, d.fps_cap);
            else if (want > 0 && l && l->target_fps() > 0 && l->target_fps() < want - 1)
                ImGui::TextColored(kOrange, tr("%d fps gameplay is held to %.0f fps by %s: use a faster display, or turn vsync off and set a limit of %d or more."),
                                   want, l->target_fps(), d.vsync ? "vsync and the display's refresh rate" : "the display's refresh rate (limit: Refresh rate)", want);
        }
        row(m, "Low latency", When::Restart, "NVIDIA Reflex or AMD Anti-Lag 2, whichever the GPU has. Keep it off with frame generation.");
        int lat = static_cast<int>(m.edit.extras.latency.mode);
        if (combo(m, "##lat", &lat, kLatencyNames, 4)) {
            m.edit.extras.latency.mode = static_cast<extras::LatencyMode>(lat);
            apply(host, m);
        }
        pending_note(m.edit.extras.latency.mode != m.boot.extras.latency.mode, kLatencyNames[static_cast<int>(m.boot.extras.latency.mode)]);
        end_rows();
    }
    const FrameLimiter* lim = ov.context().limiter;
    ImGui::TextDisabled(tr("Now: %.1f fps presented; frame limit %.1f, pacing to %.1f fps (the lower of the limit and the game's rate); present mode %s"),
                        live.fps, lim ? lim->target_fps() : 0.0, lim ? lim->effective_fps() : 0.0, live.present_mode);
}

// ---- Audio ------------------------------------------------------------------------------------------------------------------------------
void audio_page(UiHost& host, Menu& m) {
    play::AudioSettings& a = m.edit.audio;
    section("Sound");
    if (begin_rows("aud")) {
        row(m, "Master volume", When::Live, "Everything the game plays. Above 100% is a limited boost, up to 200%.");
        double pct = a.volume * 100.0;
        bool drag = false;
        const bool commit = slider(m, "##vol", &pct, 0, 200, 5, "%.0f%%", &drag);   // 0 to audio::kMaxVolume (200%)
        if (drag || commit) {
            if (audio_ui::apply_volume(a, m.audio_ui, pct)) {
                audio::set_master_volume(static_cast<float>(a.volume));   // heard while dragged
                if (commit) apply(host, m);
            }
        }
        row(m, "Mute in the background", When::Live, "Silent while the window is not in focus.");
        if (check(m, "##mute", &a.mute_unfocused)) apply(host, m);

        if (!m.audio_loaded) {
            m.audio_devices.clear();
            for (const audio::OutputDevice& dev : audio::list_output_devices())
                if (!dev.name.empty()) m.audio_devices.push_back(dev.name);
            m.audio_loaded = true;
        }
        row(m, "Output device", When::Restart, "The game opens its audio device once.");
        std::vector<const char*> names = {"System default"};
        for (const std::string& s : m.audio_devices) names.push_back(s.c_str());
        int idx = a.device.empty() || a.device == "default" ? 0 : -1;
        for (size_t i = 0; i < m.audio_devices.size(); ++i)
            if (a.device == m.audio_devices[i]) idx = static_cast<int>(i) + 1;
        if (combo(m, "##dev", &idx, names.data(), static_cast<int>(names.size()), a.device.c_str())) {
            a.device = idx == 0 ? "default" : m.audio_devices[static_cast<size_t>(idx - 1)];
            apply(host, m);
        }
        pending_note(a.device != m.boot.audio.device, m.boot.audio.device);
        row(m, "Speakers", When::Restart,
            "Stereo, or 5.1 surround (front left and right, centre, LFE, rear left and right). Windows downmixes 5.1 on a stereo device, so pick 5.1 "
            "only for a 5.1 or 7.1 output. [audio] channels in fefw.ini or NXRT_AUDIO_CHANNELS wins over this.");
        const char* const kSpeakerNames[] = {"Stereo", "5.1 surround"};
        int spk = a.channels == 6 ? 1 : 0;
        if (combo(m, "##spk", &spk, kSpeakerNames, 2)) {
            a.channels = spk == 1 ? 6 : 2;
            apply(host, m);
        }
        pending_note(a.channels != m.boot.audio.channels, m.boot.audio.channels == 6 ? "5.1 surround" : "Stereo");
        end_rows();

        section("Enhancements");
        audio_ui::enhancements_button(a, m.audio_ui);
        ImGui::TextDisabled("%s", tr("Ten-band EQ, presets and a preamp. The same settings are on the launcher's Audio page."));
    }
}

// ---- Controls ---------------------------------------------------------------------------------------------------------------------------
constexpr const char* kPadSrcLabels[play::kPadSrcCount] = {
    "A / Cross (bottom)", "B / Circle (right)", "X / Square (left)", "Y / Triangle (top)", "LB / L1", "RB / R1", "LT / L2", "RT / R2",
    "Menu / Options", "View / Create", "Left stick click", "Right stick click", "D-pad up", "D-pad down", "D-pad left", "D-pad right"};
constexpr const char* kPadChoiceNames[] = {"Default", "Nothing", "A", "B", "X", "Y", "L", "R", "ZL", "ZR", "Plus", "Minus",
                                           "D-pad up", "D-pad down", "D-pad left", "D-pad right", "Left stick click", "Right stick click"};
constexpr hid::NpadButtonBit kPadChoiceBits[] = {hid::kBtnA,    hid::kBtnB,    hid::kBtnX,    hid::kBtnY,     hid::kBtnL,
                                                 hid::kBtnR,    hid::kBtnZL,   hid::kBtnZR,   hid::kBtnPlus,  hid::kBtnMinus,
                                                 hid::kBtnUp,   hid::kBtnDown, hid::kBtnLeft, hid::kBtnRight, hid::kBtnStickL,
                                                 hid::kBtnStickR};
constexpr int kPadChoiceCount = 18;
constexpr const char* kPromptNames[] = {"Switch (the game's own)", "Xbox", "PlayStation", "Keyboard and mouse", "Auto (the last device used)"};

uint64_t pad_choice_value(int c) { return c == 0 ? play::kPadDefault : c == 1 ? 0 : static_cast<uint64_t>(hid::btn(kPadChoiceBits[c - 2])); }

// The keys of controls.ini's [bindings.*] sections, by the Switch button or stick they drive (read only: they are changed in the file).
struct KeyRowName {
    play::Act act;
    const char* label;
};
constexpr KeyRowName kKeyRows[] = {
    {play::Act::MoveForward, "Move up (left stick)"},  {play::Act::MoveBack, "Move down (left stick)"},
    {play::Act::MoveLeft, "Move left (left stick)"},   {play::Act::MoveRight, "Move right (left stick)"},
    {play::Act::LookUp, "Camera up (right stick)"},    {play::Act::LookDown, "Camera down (right stick)"},
    {play::Act::LookLeft, "Camera left (right stick)"}, {play::Act::LookRight, "Camera right (right stick)"},
    {play::Act::BtnA, "A"}, {play::Act::Confirm, "A"}, {play::Act::BtnB, "B"}, {play::Act::Back, "B"}, {play::Act::BtnX, "X"},
    {play::Act::BtnY, "Y"}, {play::Act::BtnL, "L"}, {play::Act::BtnR, "R"}, {play::Act::BtnZL, "ZL"}, {play::Act::BtnZR, "ZR"},
    {play::Act::BtnPlus, "+ (menu)"}, {play::Act::BtnMinus, "-"}, {play::Act::DpadUp, "D-pad up"}, {play::Act::DpadDown, "D-pad down"},
    {play::Act::DpadLeft, "D-pad left"}, {play::Act::DpadRight, "D-pad right"}, {play::Act::BtnLStick, "Left stick click"},
    {play::Act::BtnRStick, "Right stick click"},
};

void keyboard_section(Menu& m) {
    section("Keyboard");
    ImGui::TextWrapped("%s", tr("The keys each Switch button or stick has. To change them, close the game and edit [bindings.all] in controls.ini."));
    if (!begin_rows("keys")) return;
    std::vector<std::pair<std::string, std::string>> rows;   // label, keys
    auto add = [&](const std::string& label, const std::string& key) {
        for (auto& r : rows)
            if (r.first == label) {
                r.second += ", " + key;
                return;
            }
        rows.push_back({label, key});
    };
    for (const KeyRowName& k : kKeyRows)
        for (const play::Binding& b : m.edit.bindings)
            if (b.act == k.act) {
                std::string key = play::input_name(b.in);
                if (b.ctx != play::Ctx::All) key += std::string(" (") + play::ctx_name(b.ctx) + ")";
                add(k.label, key);
            }
    for (const play::Binding& b : m.edit.bindings) {   // anything else bound (by its settings-file name)
        bool listed = b.act == play::Act::None;
        for (const KeyRowName& k : kKeyRows) listed |= k.act == b.act;
        if (!listed) add(play::act_info(b.act).name, play::input_name(b.in));
    }
    for (const auto& [label, keys] : rows) {
        row(m, label.c_str(), When::Info, nullptr);
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted(keys.c_str());
    }
    if (rows.empty()) {
        row(m, "No keys bound", When::Info, nullptr);
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted(tr("[bindings.all] in controls.ini"));
    }
    end_rows();
}

// The mouse is the game's own Joy-Con 2 mouse (hid jc2_mouse.h): the game runs its mouse controls with its own settings, and these rows
// set what the PC mouse sends it.
void mouse_section(UiHost& host, Menu& m) {
    section("Mouse");
    ImGui::TextWrapped("The mouse works as the game's Joy-Con 2 mouse: move it and the game switches to its mouse controls (camera in "
                       "bases and dungeons, map cursor in battle, selection in menus); press a key or use the controller and it switches back. "
                       "The game's own speeds are the (Mouse) rows of its System > Settings; System > Mouse Controls lists every button. "
                       "With the PC mouse style the system pointer stays visible and the map, menus and camera follow it.");
    play::MouseSettings& ms = m.edit.mouse;
    if (begin_rows("mouse")) {
        constexpr const char* kNames[] = {"Automatic (the last device used)", "Always the mouse", "Off"};
        constexpr const char* kVals[] = {"auto", "on", "off"};
        const IniKey& k = *ini_key("input", "jc2_mouse");
        ini_combo_row(m, k, "Mouse controls", "Automatic: moving or clicking the mouse switches the game to its mouse controls, a key or "
                      "the controller switches back. Always: the game stays in its mouse controls. Off: the game never sees a mouse.",
                      kNames, kVals, 3);
        const std::string v = lower(ini_now(k));
        const hid::Jc2MouseMode want = v == "off" ? hid::Jc2MouseMode::Off : v == "on" ? hid::Jc2MouseMode::On : hid::Jc2MouseMode::Auto;
        if (want != hid::jc2_mouse_mode()) hid::jc2_mouse_set_mode(want);
        const bool mouse_off = want == hid::Jc2MouseMode::Off;
        ImGui::BeginDisabled(mouse_off);
        row(m, "Mouse speed", When::Live, "How far the game's cursor and camera move per mouse count, before the game's own speed settings.");
        if (slider(m, "##jc2s", &ms.jc2_speed, 0.25, 4.0, 0.05, "%.2fx", nullptr, ImGuiSliderFlags_Logarithmic)) apply(host, m);
        ImGui::EndDisabled();
        ImGui::BeginDisabled(want != hid::Jc2MouseMode::Auto);
        row(m, "Wake distance", When::Live, "How far the mouse must move (counts, within a quarter second) to switch to mouse controls (Automatic mode only).");
        if (slider(m, "##jc2w", &ms.jc2_wake, 0.0, 100.0, 1.0, "%.0f")) apply(host, m);
        ImGui::EndDisabled();
        ImGui::BeginDisabled(mouse_off);
        row(m, "Capture the mouse", When::Live, "While the game is in its mouse controls the system pointer is hidden and held in the "
            "window (the game draws its own cursor). A key, the controller, Alt+Tab or F1 frees it. In the PC mouse style it stays visible.");
        if (check(m, "##jc2c", &ms.jc2_capture)) apply(host, m);
        // [fefw] mouse_style: point and click with the Windows pointer, or the game's own mouse controls (fefw_game.h pc_mouse_style)
        constexpr const char* kStyleNames[] = {"PC mouse (point and click)", "The game's Joy-Con 2 mouse"};
        constexpr const char* kStyleVals[] = {"pc", "game"};
        ini_combo_row(m, *ini_key("fefw", "mouse_style"), "Mouse style",
                      "PC mouse: the system pointer stays visible; the map cursor goes to the space under it, menus select what it points at, "
                      "the wheel steps through lists and the camera in bases and dungeons turns with the mouse itself. The game's Joy-Con 2 "
                      "mouse: the game's own mouse controls, where moving the mouse works like a stick.",
                      kStyleNames, kStyleVals, 2);
        constexpr const char* kCommandNames[] = {"Wheel only", "Point and click"};
        constexpr const char* kCommandVals[] = {"0", "1"};
        ImGui::BeginDisabled(lower(ini_now(*ini_key("fefw", "mouse_style"))) == "game");
        ini_combo_row(m, *ini_key("fefw", "menu_pointer_commands"), "Battle commands",
                      "The unit command menu in battle (Attack, Items, Wait...) sits beside the map cursor, where the pointer passes on its way. "
                      "Wheel only: the wheel moves its selection and a click picks it. Point and click: it follows the pointer like other menus.",
                      kCommandNames, kCommandVals, 2);
        ImGui::EndDisabled();
        ImGui::EndDisabled();
        const MouseInfo mi = mouse_info();
        const hid::Jc2Stats js = hid::jc2_mouse_stats();
        const size_t mice = input::mouse_count();
        row(m, "Now", When::Info, nullptr);
        ImGui::AlignTextToFramePadding();
        if (!mi.valid) ImGui::TextDisabled("the game has not set up its mouse yet (%zu mouse%s detected)", mice, mice == 1 ? "" : "s");
        else ImGui::Text("%s (mouse used %llu times; %zu mouse%s detected)", mi.mode ? "mouse controls" : "buttons",
                         static_cast<unsigned long long>(js.engages), mice, mice == 1 ? "" : "s");
        end_rows();
    }
}

// ---- Haptics ----------------------------------------------------------------------------------------------------------------------------
// How the game's HD Rumble value reaches the pad. The backends live in gfx/haptic.cpp: the standard two-motor rumble always
// works, the DualSense gets real haptics, a Switch Pro Controller gets HD Rumble packets, an Xbox pad its four motors. The state line reports
// what is actually driving the pad, not what was asked for.
constexpr const char* kHapticNames[] = {"Automatic", "Off", "Standard rumble", "DualSense haptics"};
constexpr int kHapticCount = 4;

void haptic_group(UiHost& host, Menu& m) {
    play::PadSettings& p = m.edit.pad;
    const haptic::Status st = haptic::status();
    section("Haptics");
    if (begin_rows("haptic")) {
        row(m, "Vibration", When::Live,
            "Automatic: DualSense haptics (cable or Bluetooth), HD Rumble for a Switch Pro Controller, all four motors of "
            "an Xbox pad, the standard rumble for anything else. A mode change applies at once; if a backend cannot start, "
            "the standard rumble takes over.");
        int mode = std::clamp(p.haptic, 0, kHapticCount - 1);
        if (combo(m, "##hap", &mode, kHapticNames, kHapticCount)) {
            p.haptic = mode;
            apply(host, m);
        }
        row(m, "Vibration strength", When::Live,
            "For the haptic backends. Left at -1 the haptics follow the rumble strength above instead, so an untouched "
            "controls.ini keeps one strength knob; 0 silences them.");
        double strength = static_cast<double>(p.haptic_strength);
        if (slider(m, "##haps", &strength, -1.0, 100.0, 1.0, "%.0f%%")) {
            p.haptic_strength = static_cast<int>(std::lround(strength));
            apply(host, m);
        }
        row(m, "Test", When::Info, nullptr);
        const bool can_test = st.running && st.requested != haptic::Mode::Off;
        ImGui::BeginDisabled(!can_test);
        if (button(m, "Buzz once")) haptic::test_start();
        ImGui::EndDisabled();
        if (!can_test) {
            ImGui::SameLine();
            ImGui::TextDisabled("%s", st.requested == haptic::Mode::Off ? tr("Vibration is off.")
                                                                        : tr("The haptics backend is not running."));
        }
        end_rows();
    }
    if (!st.dll) ImGui::TextDisabled("%s", tr("renhdrum.dll is not next to the game: the standard rumble only."));
    if (st.device[0] == 0) {
        ImGui::TextDisabled("%s", tr("No pad for the haptics yet."));
    } else {
        ImGui::TextDisabled(tr("%s: %s, %s"), st.device, tr(haptic::backend_name(st.backend)), tr(st.wired ? "on a cable" : "wireless"));
        if (st.detail[0]) ImGui::TextWrapped("%s", tr(st.detail));
        ImGui::TextDisabled(tr("Live: %s; %llu values from the game, %llu packets sent."), st.running ? tr("yes") : tr("no"),
                            static_cast<unsigned long long>(st.pushes), static_cast<unsigned long long>(st.packets));
    }
}

void controls_page(UiHost& host, Menu& m, const play::LiveStatus& live) {
    play::PadSettings& p = m.edit.pad;
    section("Controller");
    if (begin_rows("pad")) {
        row(m, "Face buttons", When::Live,
            "By label: the button printed A is the Switch A (Xbox layout). By position: the bottom button is the Switch B, as on a Switch pad.");
        int lay = p.label_abxy ? 0 : 1;
        constexpr const char* kLayout[] = {"By label (Xbox A = Switch A)", "By position (bottom = Switch B)"};
        if (combo(m, "##lay", &lay, kLayout, 2)) {
            p.label_abxy = lay == 0;
            apply(host, m);
        }
        row(m, "Button prompts", When::Live, "Which button icons the game shows ([prompts] style).");
        int ps = static_cast<int>(m.edit.prompts.style);
        if (combo(m, "##pr", &ps, kPromptNames, play::kPromptStyleCount)) {
            m.edit.prompts.style = static_cast<play::PromptStyle>(ps);
            apply(host, m);
        }
        row(m, "Left stick dead zone", When::Live, "How far the stick moves before it counts, as a share of its travel.");
        if (slider(m, "##dz", &p.stick_deadzone, 0.0, 0.5, 0.01, "%.2f")) apply(host, m);
        row(m, "Right stick dead zone", When::Live, "The same for the right stick (the camera).");
        if (slider(m, "##rdz", &p.right_deadzone, 0.0, 0.5, 0.01, "%.2f")) apply(host, m);
        row(m, "Left stick full tilt at", When::Live, "Lower it if the stick never reaches full speed (it tops out early).");
        if (slider(m, "##smax", &p.stick_max, 0.5, 1.0, 0.01, "%.2f")) apply(host, m);
        row(m, "Trigger threshold", When::Live, "Analog trigger travel that counts as ZL / ZR pressed.");
        if (slider(m, "##trig", &p.trigger_threshold, 0.05, 1.0, 0.05, "%.2f")) apply(host, m);
        row(m, "Rumble", When::Live, nullptr);
        if (check(m, "##rum", &p.rumble)) apply(host, m);
        row(m, "Rumble strength", When::Live, nullptr);
        if (slider(m, "##rums", &p.rumble_scale, 0.0, 2.0, 0.1, "%.1fx")) apply(host, m);
        end_rows();
    }
    if (live.pads == 0) ImGui::TextDisabled("%s", tr("No controller connected."));
    else ImGui::TextDisabled(tr("%d connected: %s (rumble %s)"), live.pads, live.pad_name.c_str(), live.pad_rumble ? "yes" : "no");
    haptic_group(host, m);
    mouse_section(host, m);

    section("Button mapping");
    ImGui::TextWrapped("%s", tr("What each controller button presses on the Switch pad. Default keeps the layout above."));
    if (begin_rows("map")) {
        for (int i = 0; i < play::kPadSrcCount; ++i) {
            uint64_t& v = p.remap[i];
            int sel = -1;
            for (int c = 0; c < kPadChoiceCount; ++c)
                if (pad_choice_value(c) == v) sel = c;
            ImGui::PushID(i);
            row(m, kPadSrcLabels[i], When::Live, "Left / right or A to change.");
            if (combo(m, "##map", &sel, kPadChoiceNames, kPadChoiceCount, "Custom (set in controls.ini)")) {
                v = pad_choice_value(sel);
                apply(host, m);
            }
            ImGui::PopID();
        }
        end_rows();
    }
    if (button(m, "Reset the mapping")) {
        for (uint64_t& v : p.remap) v = play::kPadDefault;
        apply(host, m);
    }
    keyboard_section(m);
    ImGui::Spacing();
    ImGui::TextDisabled("%s", tr("This menu: F1, or Minus and Plus together on the pad. The game gets no input while it is open."));
}

// ---- Game -------------------------------------------------------------------------------------------------------------------------------
// The languages the game ships (games/fefw/fefw_data.cpp), by the names the settings service reads (services/common.cpp). "" is Automatic.
// ImGui's font has no CJK glyphs, so the names are English.
constexpr const char* kLangNames[] = {"Automatic (Windows language)", "English (US)",   "English (UK)",           "Japanese",
                                      "French",                       "French (Canada)", "German",                 "Italian",
                                      "Spanish (Spain)",              "Spanish (Latin America)", "Korean",         "Chinese (Simplified)",
                                      "Chinese (Traditional)"};
constexpr const char* kLangVals[] = {"",       "AmericanEnglish", "BritishEnglish", "Japanese", "French", "CanadianFrench", "German",
                                     "Italian", "Spanish",        "LatinAmericanSpanish", "Korean", "SimplifiedChinese", "TraditionalChinese"};
constexpr int kLangCount = 13;

// ---- Advanced > Game: display and aspect ratio, Windows HDR management, extra game settings, profiles --------------------------------
constexpr const char* kUltraImgNames[] = {"Fill (cover the wide frame)", "Fit (the whole 16:9 picture, bars at the sides)", "Stretch (widen the picture)"};
constexpr const char* kUltraImgVals[] = {"fill", "fit", "stretch"};
constexpr const char* kClothNames[] = {"Game speed (accel: cloth moves with the frame rate, as the game does)", "Match real time (slower motion on high frame rates)"};
constexpr const char* kClothVals[] = {"accel", "match"};
constexpr const char* kCursorNames[] = {"Game cursor", "Windows cursor"};
constexpr const char* kCursorVals[] = {"game", "system"};
constexpr const char* kCursorTimeNames[] = {"Game clock (slows with the clock)", "Real time"};
constexpr const char* kCursorTimeVals[] = {"1", "0"};
constexpr const char* kWinHdrNames[] = {"Preserve the current Windows HDR state (default)", "Enable Windows HDR while the game runs when game HDR is Auto, On or Native",
                                         "Enable Windows HDR while the game runs (always)"};
constexpr const char* kWinHdrVals[] = {"preserve", "auto", "on"};

bool host_is_windows() {
#ifdef _WIN32
    return true;
#else
    return false;
#endif
}

std::string win_hdr_state_text(const extras::DisplayHdrStatus& h) {
    if (!h.available) return h.reason.empty() ? std::string(tr("Not available")) : std::string(tr("Not available: ")) + h.reason;
    std::string s = h.enabled ? tr("On") : tr("Off");
    if (h.owned) {
        s += std::string(" - ") + tr("changed by EmblemWeave; original:") + " " + (h.originally_enabled ? tr("On") : tr("Off"));
    } else {
        s += std::string(" - ") + tr("not changed by EmblemWeave");
    }
    if (h.externally_changed) s += std::string("; ") + tr("changed outside EmblemWeave, so it will not be restored");
    return s;
}

void refresh_win_hdr(Menu& m, bool force = false) {
    const double now = ImGui::GetTime();
    if (!force && now - m.win_hdr_at < 1.0) return;
    m.win_hdr_at = now;
    m.win_hdr = extras::display_hdr_status(config_file_path(), m.edit.display.monitor);
}

void windows_hdr_group(UiHost& host, Menu& m) {
    section("Windows display HDR");
    ImGui::TextWrapped("%s", tr("This manages Windows HDR (Advanced Color) on the game's monitor. It is separate from game HDR output (Graphics > HDR): a game HDR change does not change Windows HDR by itself. Default: preserve your Windows settings and never change them."));
    refresh_win_hdr(m);
    const extras::DisplayHdrStatus& h = m.win_hdr;
    if (begin_rows("winhdr")) {
        row(m, "Windows HDR management", When::Restart,
            "Preserve: never change Windows HDR. Auto: enable Windows HDR on the game's monitor at start when game HDR output is Auto, On or Native, and restore the original state when the game exits. On: enable it at start for every game HDR mode. Only changes EmblemWeave itself made are restored; a monitor you enabled yourself is left alone.");
        int idx = -1;
        for (int i = 0; i < 3; ++i)
            if (lower(m.edit.display.windows_hdr) == kWinHdrVals[i]) idx = i;
        bool reset = false;
        if (lower(m.edit.display.windows_hdr) != "preserve") {
            reset = ImGui::SmallButton(tr("Reset"));
            after_item(m);
            if (reset) {
                m.edit.display.windows_hdr = "preserve";
                apply(host, m);
            } else {
                ImGui::SameLine();
            }
        }
        if (!reset && combo(m, "##winhdr", &idx, kWinHdrNames, 3)) {
            m.edit.display.windows_hdr = kWinHdrVals[idx];
            apply(host, m);
        }
        pending_note(lower(m.edit.display.windows_hdr) != lower(m.boot.display.windows_hdr), m.boot.display.windows_hdr);

        row(m, "Current Windows HDR state", When::Info, "Read from Windows for the monitor the game uses. EmblemWeave reports this every second while the page is open.");
        ImGui::TextWrapped("%s", win_hdr_state_text(h).c_str());

        row(m, "Restoration capability", When::Info,
            "Windows 11 24H2 and later expose the public HDR state setter used here. Older Windows cannot change HDR through a public API: EmblemWeave reports that and never uses registry edits, undocumented calls or display-mode changes instead.");
        if (h.available && h.supported)
            ImGui::TextWrapped("%s", tr("The monitor reports HDR support. A change is confirmed only when Windows accepts it and the new state reads back."));
        else if (!h.available)
            ImGui::TextDisabled("%s", h.reason.empty() ? tr("Not available") : h.reason.c_str());
        else
            ImGui::TextWrapped("%s", tr("Windows reports that this monitor or its connection does not support HDR."));

        row(m, "Automatic management", When::Info, "What the session has done so far. Opening the page does not enable anything.");
        if (h.available)
            ImGui::TextDisabled("%s", h.owned ? tr("EmblemWeave changed this monitor and will restore it on exit.")
                                              : tr("EmblemWeave has not changed this monitor."));
        else
            ImGui::TextDisabled("%s", tr("No display session is active on this build or platform."));
        end_rows();
    }

    const std::string ini = config_file_path();
    ImGui::BeginDisabled(!h.available || !h.supported || h.enabled);
    const bool enable_clicked = ImGui::Button(tr("Enable Windows HDR now"));
    ImGui::EndDisabled();
    if (enable_clicked) {
        const extras::HdrChangeResult r = extras::set_display_session_hdr(ini, m.edit.display.monitor, true);
        if (r.ok) {
            m.win_hdr_result = r.already ? std::string(tr("Windows HDR was already on; EmblemWeave did not take ownership."))
                                         : std::string(tr("Windows HDR is now on. EmblemWeave will restore the original state when the game exits."));
            m.win_hdr_result_err = false;
        } else {
            m.win_hdr_result = std::string(tr("Windows HDR was not changed: ")) + (r.reason.empty() ? tr("the OS refused") : r.reason);
            m.win_hdr_result_err = true;
        }
        m.win_hdr_result_until = ImGui::GetTime() + 10.0;
        refresh_win_hdr(m, true);
    }
    ImGui::SameLine();
    ImGui::BeginDisabled(!h.available || !h.owned);
    const bool restore_clicked = ImGui::Button(tr("Restore Windows HDR now"));
    ImGui::EndDisabled();
    if (restore_clicked) {
        const extras::HdrChangeResult r = extras::set_display_session_hdr(ini, m.edit.display.monitor, false);
        if (r.ok) {
            m.win_hdr_result = r.already ? std::string(tr("Windows HDR was already off."))
                                         : std::string(tr("Windows HDR is restored to its original state."));
            m.win_hdr_result_err = false;
        } else {
            m.win_hdr_result = std::string(tr("Windows HDR was not restored: ")) + (r.reason.empty() ? tr("the OS refused") : r.reason);
            m.win_hdr_result_err = true;
        }
        m.win_hdr_result_until = ImGui::GetTime() + 10.0;
        refresh_win_hdr(m, true);
    }
    ImGui::SameLine();
    if (ImGui::Button(tr("Refresh HDR state"))) refresh_win_hdr(m, true);
    if (!m.win_hdr_result.empty() && ImGui::GetTime() < m.win_hdr_result_until)
        ImGui::TextColored(m.win_hdr_result_err ? kRed : kGreen, "%s", m.win_hdr_result.c_str());
    ImGui::TextDisabled("%s", tr("Windows 11 24H2 or later: supported public setter. Older Windows: read-only status; no registry or undocumented fallback."));
}

void advanced_game_group(Menu& m) {
    section("Advanced game configuration");
    ImGui::TextWrapped("%s", tr("Verified Fortune's Weave runtime settings that have no other home. All apply on restart; values are validated by the runtime."));
    if (begin_rows("gameadv")) {
        ini_combo_row(m, *ini_key("fefw", "cloth_gravity"), "Cloth timing",
                      "How cloth simulation steps with the game clock. Accel is the game's own behaviour; Match real time keeps cloth motion at real-time speed when the clock runs faster or slower.",
                      kClothNames, kClothVals, 2);
        {
            const IniKey& cache = *ini_key("fefw", "file_cache_mb");
            row(m, "Asset cache budget", When::Restart,
                "Memory budget for the game's decompressed asset cache in MiB. 0 leaves the game's own cache in charge; other values are clamped to 512-8192 MiB by the runtime. A larger cache keeps more assets ready and trades RAM for fewer loads.");
            if (!env_locked(cache) && !ini_reset_first(m, cache)) {
                int v = std::clamp(std::atoi(ini_now(cache).c_str()), 0, 8192);
                ImGui::PushID(cache.key);
                const bool moved = islider(m, "##v", &v, 0, 8192, 512, v == 0 ? "off" : "%d MiB");
                ImGui::PopID();
                if (moved) {
                    if (v > 0 && v < 512) v = 512;
                    ini_put(m, cache, std::to_string(v));
                }
            }
            if (!env_locked(cache)) {
                const std::string running = ini_boot(m, cache);
                pending_note(ini_pending(m, cache), running == "0" ? tr("Off") : running);
            }
        }
        ini_combo_row(m, *ini_key("fefw", "cursor"), "Mouse cursor",
                      "Game draws the game's own cursor; Windows uses the desktop cursor theme. Game is the default and matches the game's pointer.",
                      kCursorNames, kCursorVals, 2);
        ini_combo_row(m, *ini_key("fefw", "cursor_real_time"), "Cursor timing",
                      "Real time keeps the pointer moving at desktop speed while the game clock is slowed. Game clock is the default and follows the game's own time step.",
                      kCursorTimeNames, kCursorTimeVals, 2);
        end_rows();
    }
}

// ---- Game profiles and resets -----------------------------------------------------------------------------------------------------------
std::string pending_list(Menu& m);

const char* kGraphicsGameKeys[] = {"fefw.output", "fefw.render_ratio", "fefw.render", "fefw.shadow_size", "fefw.quality", "fefw.rt_pool_overflow_mb"};
const char* kWorldGameKeys[] = {"fefw.reflections", "fefw.ambient_occlusion", "fefw.crowd_detail", "fefw.scenery_detail", "display.npc_distance"};
const char* kAspectGameKeys[] = {"fefw.ultrawide", "fefw.wide_textures", "fefw.ultrawide_images", "display.windows_hdr"};
const char* kMovieGameKeys[] = {"media.movies", "media.movie_decoder", "media.movie_hwaccel"};
const char* kAdvancedGameKeys[] = {"fefw.cloth_gravity", "fefw.file_cache_mb", "fefw.cursor", "fefw.cursor_real_time"};

void profile_say(Menu& m, const std::string& text, bool err = false, double seconds = 5.0) {
    m.profile_msg = text;
    m.profile_msg_err = err;
    m.profile_msg_until = ImGui::GetTime() + seconds;
}

std::string profile_store_path() {
    const std::string ini = config_file_path();
    return (ini.empty() ? std::string("fefw.ini") : ini) + ".profiles";
}

std::string profile_export_default() {
    const std::string ini = config_file_path();
    return ini.empty() ? std::string("fefw-profile.ini") : ini + ".profile.ini";
}

profiles::Profile capture_game_profile(Menu& m) {
    profiles::Profile p;
    for (const profiles::KeyDef& def : profiles::kProfileKeys) {
        const std::string key = def.key;
        const size_t dot = key.find('.');
        const std::string sec = key.substr(0, dot), name = key.substr(dot + 1);
        if (key == "tweaks.language") p.values[key] = m.edit.fastboot.language;
        else if (key == "display.npc_distance") p.values[key] = profiles::num_text(m.edit.display.npc_distance);
        else if (key == "display.windows_hdr") p.values[key] = m.edit.display.windows_hdr;
        else if (const IniKey* k = ini_key(sec.c_str(), name.c_str())) p.values[key] = ini_now(*k);
    }
    return p;
}

int apply_game_profile(UiHost& host, Menu& m, const profiles::Profile& p) {
    int skipped = 0;
    for (const profiles::KeyDef& def : profiles::kProfileKeys) {
        const std::string key = def.key;
        const auto it = p.values.find(key);
        if (it == p.values.end()) continue;
        const std::string& value = it->second;
        if (key == "tweaks.language") {
            if (lower(m.edit.fastboot.language) != lower(value)) {
                m.edit.fastboot.language = value;
                apply(host, m);
            }
            continue;
        }
        if (key == "display.npc_distance") {
            const double v = std::atof(value.c_str());
            if (std::fabs(m.edit.display.npc_distance - v) > 1e-6) {
                m.edit.display.npc_distance = v;
                apply(host, m);
            }
            continue;
        }
        if (key == "display.windows_hdr") {
            if (lower(m.edit.display.windows_hdr) != lower(value)) {
                m.edit.display.windows_hdr = value;
                apply(host, m);
            }
            continue;
        }
        const size_t dot = key.find('.');
        const IniKey* k = ini_key(key.substr(0, dot).c_str(), key.substr(dot + 1).c_str());
        if (!k) continue;
        if (ini_env(*k)) {
            ++skipped;
            continue;
        }
        if (normalized(*k, ini_now(*k)) != normalized(*k, value)) ini_put(m, *k, value);
    }
    return skipped;
}

void reset_one_game_key(UiHost& host, Menu& m, const char* key) {
    const std::string k = key;
    if (k == "tweaks.language") {
        if (!m.edit.fastboot.language.empty()) {
            m.edit.fastboot.language.clear();
            apply(host, m);
        }
        return;
    }
    if (k == "display.npc_distance") {
        if (std::fabs(m.edit.display.npc_distance - 1.0) > 1e-6) {
            m.edit.display.npc_distance = 1.0;
            apply(host, m);
        }
        return;
    }
    if (k == "display.windows_hdr") {
        if (lower(m.edit.display.windows_hdr) != "preserve") {
            m.edit.display.windows_hdr = "preserve";
            apply(host, m);
        }
        return;
    }
    const size_t dot = k.find('.');
    const IniKey* ik = ini_key(k.substr(0, dot).c_str(), k.substr(dot + 1).c_str());
    if (!ik || ini_env(*ik)) return;
    if (normalized(*ik, ini_now(*ik)) != normalized(*ik, ik->def)) ini_put(m, *ik, ik->def);
}

template <size_t N>
int reset_game_keys(UiHost& host, Menu& m, const char* const (&keys)[N]) {
    int n = 0;
    for (const char* key : keys) {
        // count a change by comparing the profile capture's value before and after
        const profiles::Profile before = capture_game_profile(m);
        reset_one_game_key(host, m, key);
        const profiles::Profile after = capture_game_profile(m);
        if (before.values != after.values) ++n;
    }
    return n;
}

bool read_text_file(const std::string& path, std::string* out, std::string* err) {
    std::FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) {
        if (err) *err = std::string(tr("Cannot open ")) + path;
        return false;
    }
    out->clear();
    char buf[4096];
    size_t n = 0;
    while ((n = std::fread(buf, 1, sizeof buf, f)) > 0) out->append(buf, n);
    std::fclose(f);
    return true;
}

bool write_text_file_atomic(const std::string& path, const std::string& text, std::string* err) {
    const std::string tmp = path + ".tmp";
    std::FILE* f = std::fopen(tmp.c_str(), "wb");
    if (!f) {
        if (err) *err = std::string(tr("Cannot write ")) + path;
        return false;
    }
    const bool ok = std::fwrite(text.data(), 1, text.size(), f) == text.size() && std::fclose(f) == 0;
    if (!ok) {
        std::remove(tmp.c_str());
        if (err) *err = std::string(tr("Cannot write ")) + path;
        return false;
    }
    std::remove(path.c_str());
    if (std::rename(tmp.c_str(), path.c_str()) != 0) {
        std::remove(tmp.c_str());
        if (err) *err = std::string(tr("Cannot replace ")) + path;
        return false;
    }
    return true;
}

profiles::Profile* find_profile(Menu& m, const std::string& name) {
    if (name.empty()) return nullptr;
    for (profiles::Profile& p : m.profile_store.profiles)
        if (p.name == name) return &p;
    return nullptr;
}

bool persist_profiles(Menu& m, std::string* err) { return profiles::save_profiles(profile_store_path(), m.profile_store, err); }

void profiles_group(UiHost& host, Menu& m) {
    section("Profiles and resets");
    ImGui::TextWrapped("%s", tr("Profiles hold only the Game page's settings (never saves, mods, dumps or other pages). Imports are sanitized: unknown keys are dropped, ranges are clamped, and platform limits hold (on Linux: dav1d, software decoding, Windows HDR left untouched). Restart-only rows show as waiting until the next start."));
    if (!m.profiles_loaded) {
        m.profiles_loaded = true;
        std::string err;
        if (!profiles::load_profiles(profile_store_path(), &m.profile_store, &err) && err != "no profiles yet") profile_say(m, err, true);
        if (m.profile_path[0] == '\0') {
            const std::string def = profile_export_default();
            std::snprintf(m.profile_path, sizeof m.profile_path, "%s", def.c_str());
        }
    }

    std::vector<const char*> names;
    names.push_back(tr("(none)"));
    int sel = 0;
    for (size_t i = 0; i < m.profile_store.profiles.size(); ++i) {
        names.push_back(m.profile_store.profiles[i].name.c_str());
        if (m.profile_store.profiles[i].name == m.profile_sel) sel = static_cast<int>(i) + 1;
    }
    if (begin_rows("profiles")) {
        row(m, "Saved profile", When::Info, "Choose a profile to load, export, duplicate or delete. Loading applies its values through the same rows above.");
        if (combo(m, "##profsel", &sel, names.data(), static_cast<int>(names.size()))) {
            if (sel == 0) {
                m.profile_sel.clear();
            } else {
                m.profile_sel = names[sel];
                std::snprintf(m.profile_name, sizeof m.profile_name, "%s", m.profile_sel.c_str());
            }
        }
        row(m, "Profile name", When::Info, "The name used by Save and Duplicate. A name already in the list is replaced by Save. Up to 48 characters; quotes and brackets are not allowed.");
        ImGui::InputText("##pname", m.profile_name, sizeof m.profile_name);
        after_item(m);
        row(m, "Profile file", When::Info, "File used by Export and Import. One profile per file; importing a file with several profiles reports an error instead of guessing.");
        ImGui::InputText("##ppath", m.profile_path, sizeof m.profile_path);
        after_item(m);
        end_rows();
    }

    if (button(m, "Save current as profile")) {
        std::string name;
        if (!profiles::valid_name(m.profile_name[0] ? m.profile_name : m.profile_sel.c_str(), &name)) {
            profile_say(m, tr("Enter a profile name first (up to 48 characters, no quotes or brackets)."), true);
        } else {
            profiles::Profile p = capture_game_profile(m);
            p.name = name;
            profiles::sanitize_profile(&p, host_is_windows());
            if (profiles::Profile* old = find_profile(m, name)) *old = p;
            else m.profile_store.profiles.push_back(p);
            m.profile_sel = name;
            std::snprintf(m.profile_name, sizeof m.profile_name, "%s", name.c_str());
            std::string err;
            if (persist_profiles(m, &err)) profile_say(m, std::string(tr("Saved profile ")) + name + ".");
            else profile_say(m, err, true);
        }
    }
    ImGui::SameLine();
    if (button(m, "Load profile")) {
        if (const profiles::Profile* p = find_profile(m, m.profile_sel)) {
            profiles::Profile clean = *p;
            const int dropped = profiles::sanitize_profile(&clean, host_is_windows());
            const int skipped = apply_game_profile(host, m, clean);
            std::string msg = std::string(tr("Loaded profile ")) + clean.name + ".";
            if (dropped > 0) msg += " " + std::to_string(dropped) + " " + tr("invalid values were skipped.");
            if (skipped > 0) msg += " " + std::to_string(skipped) + " " + tr("locked by environment variables were left alone.");
            profile_say(m, msg);
        } else {
            profile_say(m, tr("Choose a saved profile first."), true);
        }
    }
    ImGui::SameLine();
    if (button(m, "Duplicate profile")) {
        const profiles::Profile* src = find_profile(m, m.profile_sel);
        if (!src) {
            profile_say(m, tr("Choose a saved profile first."), true);
        } else {
            std::string name = m.profile_name;
            if (!profiles::valid_name(name, &name) || name == src->name || find_profile(m, name)) {
                name = src->name + " copy";
                for (int n = 2; find_profile(m, name); ++n) name = src->name + " copy " + std::to_string(n);
            }
            profiles::Profile copy = *src;
            copy.name = name;
            if (name.size() > 48) {
                profile_say(m, tr("The profile name is too long. Enter a shorter name."), true);
            } else {
                m.profile_store.profiles.push_back(copy);
                m.profile_sel = name;
                std::snprintf(m.profile_name, sizeof m.profile_name, "%s", name.c_str());
                std::string err;
                if (persist_profiles(m, &err)) profile_say(m, std::string(tr("Duplicated as ")) + name + ".");
                else profile_say(m, err, true);
            }
        }
    }
    ImGui::SameLine();
    if (button(m, "Delete profile")) {
        auto& v = m.profile_store.profiles;
        const auto it = std::find_if(v.begin(), v.end(), [&](const profiles::Profile& p) { return p.name == m.profile_sel; });
        if (it == v.end()) {
            profile_say(m, tr("Choose a saved profile first."), true);
        } else {
            const std::string gone = it->name;
            v.erase(it);
            m.profile_sel.clear();
            std::string err;
            if (persist_profiles(m, &err)) profile_say(m, std::string(tr("Deleted profile ")) + gone + ".");
            else profile_say(m, err, true);
        }
    }

    if (button(m, "Export selected profile")) {
        const profiles::Profile* p = find_profile(m, m.profile_sel);
        const std::string path = profiles::trim(m.profile_path);
        if (!p) profile_say(m, tr("Choose a saved profile first."), true);
        else if (path.empty()) profile_say(m, tr("Enter a file path first."), true);
        else {
            std::string err;
            if (write_text_file_atomic(path, profiles::format_profile_file(*p), &err)) profile_say(m, std::string(tr("Exported ")) + p->name + " " + tr("to") + " " + path + ".");
            else profile_say(m, err, true);
        }
    }
    ImGui::SameLine();
    if (button(m, "Import profile from file")) {
        const std::string path = profiles::trim(m.profile_path);
        std::string text, err;
        if (path.empty()) profile_say(m, tr("Enter a file path first."), true);
        else if (!read_text_file(path, &text, &err)) profile_say(m, err, true);
        else {
            profiles::Profile p;
            if (!profiles::parse_profile_file(text, &p, &err)) {
                profile_say(m, err, true);
            } else {
                const int dropped = profiles::sanitize_profile(&p, host_is_windows());
                std::string base = p.name.empty() ? "Imported" : p.name;
                std::string name = base;
                for (int n = 2; find_profile(m, name); ++n) name = base + " (" + std::to_string(n) + ")";
                if (name.size() > 48) name = base.substr(0, 40) + " (" + std::to_string(static_cast<int>(m.profile_store.profiles.size()) + 2) + ")";
                p.name = name;
                m.profile_store.profiles.push_back(p);
                m.profile_sel = name;
                std::snprintf(m.profile_name, sizeof m.profile_name, "%s", name.c_str());
                std::string serr;
                if (!persist_profiles(m, &serr)) {
                    profile_say(m, serr, true);
                } else {
                    std::string msg = std::string(tr("Imported profile ")) + name + ".";
                    if (dropped > 0) msg += " " + std::to_string(dropped) + " " + tr("unknown or invalid entries were dropped.");
                    profile_say(m, msg);
                }
            }
        }
    }

    if (!m.profile_msg.empty() && ImGui::GetTime() < m.profile_msg_until)
        ImGui::TextColored(m.profile_msg_err ? kRed : kGreen, "%s", m.profile_msg.c_str());

    ImGui::Spacing();
    ImGui::TextDisabled("%s", tr("Reset"));
    if (button(m, "Reset graphics quality")) {
        const int n = reset_game_keys(host, m, kGraphicsGameKeys);
        profile_say(m, n ? tr("Graphics quality settings are back at their defaults; restart-only rows apply on restart.") : tr("Graphics quality settings are already at their defaults."));
    }
    ImGui::SameLine();
    if (button(m, "Reset world detail")) {
        const int n = reset_game_keys(host, m, kWorldGameKeys);
        profile_say(m, n ? tr("World detail settings are back at their defaults; restart-only rows apply on restart.") : tr("World detail settings are already at their defaults."));
    }
    ImGui::SameLine();
    if (button(m, "Reset display and aspect ratio")) {
        const int n = reset_game_keys(host, m, kAspectGameKeys);
        profile_say(m, n ? tr("Display and aspect ratio settings are back at their defaults; restart-only rows apply on restart.") : tr("Display and aspect ratio settings are already at their defaults."));
    }
    if (button(m, "Reset movies and cutscenes")) {
        const int n = reset_game_keys(host, m, kMovieGameKeys);
        profile_say(m, n ? tr("Movie settings are back at their defaults; restart-only rows apply on restart.") : tr("Movie settings are already at their defaults."));
    }
    ImGui::SameLine();
    if (button(m, "Reset advanced game settings")) {
        const int n = reset_game_keys(host, m, kAdvancedGameKeys);
        profile_say(m, n ? tr("Advanced game settings are back at their defaults; restart-only rows apply on restart.") : tr("Advanced game settings are already at their defaults."));
    }
    ImGui::SameLine();
    if (button(m, "Reset language")) {
        const bool changed = !m.edit.fastboot.language.empty();
        reset_one_game_key(host, m, "tweaks.language");
        profile_say(m, changed ? tr("Game language is back to Automatic (Windows language); applies on restart.") : tr("Game language is already Automatic."));
    }
    if (button(m, "Reset all Game settings")) {
        int n = 0;
        for (const profiles::KeyDef& def : profiles::kProfileKeys) {
            const profiles::Profile before = capture_game_profile(m);
            reset_one_game_key(host, m, def.key);
            if (before.values != capture_game_profile(m).values) ++n;
        }
        profile_say(m, n ? tr("All Game settings are back at their defaults; restart-only rows apply on restart.") : tr("All Game settings are already at their defaults."));
    }

    const profiles::Profile cur = capture_game_profile(m);
    const std::vector<std::string> diff = profiles::differences_from_defaults(cur.values, host_is_windows());
    ImGui::Spacing();
    ImGui::TextDisabled("%s", tr("Changed from defaults"));
    if (diff.empty()) {
        ImGui::TextDisabled("%s", tr("All Game settings are at their defaults."));
    } else {
        ImGui::TextWrapped(tr("%d settings differ from their defaults:"), static_cast<int>(diff.size()));
        for (const std::string& key : diff) {
            const auto it = cur.values.find(key);
            const char* def = profiles::default_for(key);
            ImGui::BulletText("%s = %s  (%s: %s)", key.c_str(), it == cur.values.end() ? "" : it->second.c_str(), tr("default"), def ? def : "");
        }
    }
    const std::string waiting = pending_list(m);
    if (!waiting.empty()) ImGui::TextColored(kOrange, tr("Waiting for a restart: %s"), waiting.c_str());
}

void game_page(UiHost& host, Menu& m) {
    // 1. Language and localization
    section("Language and localization");
    if (begin_rows("lang")) {
        row(m, "Game language", When::Restart,
            "The language of the game's text and voices. Automatic uses your Windows display language when the game has it, else English. "
            "It applies the next time the game starts. [tweaks] language in controls.ini; [system] language in fefw.ini wins over it.");
        std::string& lang = m.edit.fastboot.language;
        int sel = -1;
        for (int i = 0; i < kLangCount; ++i) {
            const std::string want = kLangVals[i];
            if (want.size() == lang.size() && std::equal(want.begin(), want.end(), lang.begin(), [](char a, char b) { return std::tolower(a) == std::tolower(b); }))
                sel = i;
        }
        bool reset = false;
        if (!lang.empty()) {
            reset = ImGui::SmallButton(tr("Reset"));
            after_item(m);
            if (reset) {
                lang.clear();
                apply(host, m);
            } else {
                ImGui::SameLine();
            }
        }
        if (!reset && combo(m, "##lang", &sel, kLangNames, kLangCount, lang.c_str())) {
            lang = kLangVals[sel];
            apply(host, m);
        }
        if (lower(lang) != lower(m.boot.fastboot.language)) {
            std::string running = m.boot.fastboot.language.empty() ? std::string("Automatic") : m.boot.fastboot.language;
            for (int i = 0; i < kLangCount; ++i)
                if (lower(m.boot.fastboot.language) == lower(kLangVals[i])) running = kLangNames[i];
            pending_note(true, running);
        }
        end_rows();
    }

    // 2. Graphics quality
    preset_group(m);
    resolution_group(m);

    // 3. World detail
    detail_group(host, m);

    // 4. Display and aspect ratio (with the separate Windows HDR management block)
    section("Display and aspect ratio");
    if (begin_rows("aspect")) {
        ini_combo_row(m, *ini_key("fefw", "ultrawide"), "Ultrawide",
                      "An output wider than 16:9 (21:9, 32:9, or a wide window with Output size = the window's size) widens the 3D view and "
                      "keeps the menus, HUD, text and movies in the centred 16:9 area, after Kompas9's ultrawide patch. A narrower output "
                      "(16:10) gets the 16:9 picture letterboxed. Off: the game's 16:9 picture is stretched to a wide output.",
                      kWideNames, kWideVals, 2);
        ini_combo_row(m, *ini_key("fefw", "wide_textures"), "Ultrawide above 3840",
                      "With Ultrawide on, an output wider than the game's 3840 x 2160 display (5120 x 1440, 5120 x 2160, 7680 x 2160; up to 2160 "
                      "high) is drawn at its own size: the game makes its window textures that wide when it starts. It needs the 2160p display "
                      "(docked) and room past the render-target pool ([fefw] rt_pool_overflow_mb: 2048 MiB at least, about 2500 for "
                      "7680 x 2160; the render is lowered when it would not fit). Off: it is drawn "
                      "3840 wide (5120 x 1440 at 3840 x 1080) and the window scales it up.",
                      kWideTexNames, kWideVals, 2);
        ini_combo_row(m, *ini_key("fefw", "ultrawide_images"), "Ultrawide images",
                      "How full-screen images that do not have a wider version (some cutscene stills and UI art) fill a wide output: Fill covers the "
                      "frame and crops the top and bottom, Fit shows the whole picture with bars at the sides, Stretch widens it. Applies at the next start.",
                      kUltraImgNames, kUltraImgVals, 3);
        end_rows();
    }
    windows_hdr_group(host, m);

    // 5. Movies and cutscenes
    section("Movies and cutscenes");
    if (begin_rows("mov")) {
        constexpr const char* kNames[] = {"Play them", "Skip them"};
        constexpr const char* kVals[] = {"host", "skip"};
        ini_combo_row(m, *ini_key("media", "movies"), "Movies", "The game's movies are decoded by the video decoder below. Skip makes each one end at once, as a skip does.",
                      kNames, kVals, 2);
        constexpr const char* kDecoderNames[] = {"dav1d (CPU)", "FFmpeg (libavcodec)"};
        constexpr const char* kDecoderVals[] = {"dav1d", "ffmpeg"};
        ini_combo_row(m, *ini_key("media", "movie_decoder"), "Video decoder",
                      "dav1d is the engine's own AV1 decoder. FFmpeg uses a user-supplied libavcodec (avcodec-62.dll, avutil-60.dll and swresample-6.dll in upscalers\\ffmpeg); its software path is libdav1d, and its hardware path is D3D11VA (Windows only). Applies at the next start.",
                      kDecoderNames, kDecoderVals, 2);
        constexpr const char* kHwNames[] = {"Hardware (D3D11VA, Windows only)", "Software"};
        constexpr const char* kHwVals[] = {"1", "0"};
        ini_combo_row(m, *ini_key("media", "movie_hwaccel"), "Video acceleration",
                      "FFmpeg only: Hardware decodes AV1 on the GPU through D3D11VA and copies the NV12 frames back; if the GPU or driver cannot, or on Linux, FFmpeg's libdav1d runs. Software uses libdav1d directly. Applies at the next start.",
                      kHwNames, kHwVals, 2);
        end_rows();
    }

    // 6. Advanced game configuration
    advanced_game_group(m);

    // 7. Profiles, per-group resets, default differences and pending restart list
    profiles_group(host, m);
}

// ---- Mods -------------------------------------------------------------------------------------------------------------------------------
// The list is the loader's own (nxrt/mods.h), so this page and the RomFS overlay cannot disagree about what is in force. The launcher
// installs and removes mods, and they apply when the game starts, so the list is read once. The code mods' own panels follow.
unsigned files_in(const std::string& dir) {
    std::error_code ec;
    unsigned n = 0;
    for (std::filesystem::recursive_directory_iterator it(std::filesystem::u8path(dir), std::filesystem::directory_options::skip_permission_denied, ec), end;
         it != end; it.increment(ec)) {
        if (ec) break;
        if (it->is_regular_file(ec)) ++n;
    }
    return n;
}

bool clicked_switch(const char* label, bool* v);   // defined in the cheats section below

/// Starts this executable again, so the game reloads with the mod switches as they are now. False when the process cannot be created.
bool relaunch_game() {
#if defined(_WIN32)
    wchar_t exe[MAX_PATH]{};
    if (!GetModuleFileNameW(nullptr, exe, MAX_PATH)) return false;
    STARTUPINFOW si{};
    si.cb = sizeof si;
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(exe, nullptr, nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return true;
#else
    return false;
#endif
}

// ---- the launcher's mod pages: previews, summaries and source links ------------------------------------------------------
// The engine makes no requests of its own. The launcher downloads a mod's page and its preview image once and keeps
// them in its data folder; services/mod_info.cpp reads what it kept. A preview is uploaded the first time a row that
// has one is drawn, and lives until the overlay closes.
struct MenuPicture {
    ImTextureID texture = 0;
    float aspect = 16.0f / 9.0f;   // width / height of the file
};
std::map<unsigned long long, MenuPicture> g_mod_pictures;
std::set<unsigned long long> g_mod_pictures_asked;

/// The preview of one GameBanana mod, uploading it on the first ask. 0 when the launcher has none.
ImTextureID picture_for(unsigned long long id) {
    if (id == 0) return 0;
    const auto found = g_mod_pictures.find(id);
    if (found != g_mod_pictures.end()) return found->second.texture;
    if (!g_mod_pictures_asked.insert(id).second) return 0;   // asked once: a missing preview is not a retry every frame
    std::vector<unsigned char> rgba;
    int w = 0, h = 0;
    MenuPicture pic;
    if (nxrt::mod_info::thumbnail(id, &rgba, &w, &h)) {
        pic.texture = static_cast<ImTextureID>(nxrt::gfx::ui_image_rgba(rgba.data(), w, h));
        if (w > 0 && h > 0) pic.aspect = static_cast<float>(w) / static_cast<float>(h);
    }
    g_mod_pictures[id] = pic;
    return pic.texture;
}

/// One preview at `width` pixels wide, keeping the page's own shape.
void mod_picture(unsigned long long id, float width) {
    const ImTextureID tex = picture_for(id);
    if (!tex) return;
    const auto found = g_mod_pictures.find(id);
    const float aspect = found == g_mod_pictures.end() || found->second.aspect <= 0.f ? 16.0f / 9.0f : found->second.aspect;
    ImGui::Image(tex, ImVec2(width, width / aspect));
}

/// The GameBanana id an installed mod records (0 when the install recorded none).
unsigned long long page_for(const nxrt::InstalledMod& r) {
    if (r.folder.empty()) return 0;
    return nxrt::mod_info::installed_id(nxrt::mods_root() + "/" + r.folder);
}

/// A GameBanana page in the browser. The address is built from the id, so this can only open a mod page.
void open_page(unsigned long long id) {
    if (id == 0) return;
    const std::string url = nxrt::mod_info::page_url(id);
    if (!nxrt::platform::open_url(url.c_str())) NXLOG_W("menu", "no browser for %s", url.c_str());
}

/// The card a row shows on hover: the preview, the page's name, author, version and summary, and its address. It is a
/// tooltip, so it cannot take a click; the row's own Page button opens the browser.
void page_card(const nxrt::mod_info::Page* page, unsigned long long id, ImTextureID tex, const char* fallback_name,
               const std::string& source = {}) {
    const float width = px(380);
    ImGui::BeginTooltip();
    ImGui::PushTextWrapPos(ImGui::GetCursorPosX() + width);
    if (page) {
        if (tex) {
            const auto found = g_mod_pictures.find(id);
            const float aspect = found == g_mod_pictures.end() || found->second.aspect <= 0.f ? 16.0f / 9.0f : found->second.aspect;
            ImGui::Image(tex, ImVec2(width, width / aspect));
        }
        ImGui::PushStyleColor(ImGuiCol_Text, kAccent);
        ImGui::TextUnformatted(page->name.c_str());
        ImGui::PopStyleColor();
        if (!page->author.empty() || !page->version.empty())
            ImGui::TextDisabled("%s%s%s", page->author.c_str(), page->version.empty() ? "" : "  v", page->version.c_str());
        if (!page->description.empty()) {
            ImGui::Spacing();
            ImGui::TextWrapped("%s", page->description.c_str());
        }
        ImGui::Spacing();
        ImGui::TextDisabled("%s", nxrt::mod_info::page_url(id).c_str());
    } else {
        ImGui::TextUnformatted(fallback_name ? fallback_name : "");
        if (source.empty())
            ImGui::TextDisabled("%s", tr("The launcher has not read this mod's page yet: its Mods page reads it once."));
        else
            ImGui::TextDisabled("%s", source.c_str());
    }
    ImGui::PopTextWrapPos();
    ImGui::EndTooltip();
}

void mods_page() {
    static int detail = -1;
    static bool open_detail = false;
    static bool restart_needed = false;
    static std::string mod_err;
    // The launcher's pages: read once, and again after Reload (the button in the pages section).
    static bool pages_loaded = false;
    static std::vector<nxrt::mod_info::Page> pages;
    // Manifest reads are cached by folder path (the file is tiny, but this page draws every frame); Reload clears this.
    static std::map<std::string, nxrt::mod_info::InstalledManifest> manifest_cache;
    if (!pages_loaded) {
        pages = nxrt::mod_info::launcher_pages();
        pages_loaded = true;
    }
    const std::string root = nxrt::mods_root();
    // Read every frame: a switch renames the folder, and the list must show that at once.
    const std::vector<nxrt::InstalledMod> mods = nxrt::all_mods();
    auto manifest_for = [&](const std::string& folder) -> const nxrt::mod_info::InstalledManifest& {
        const auto it = manifest_cache.find(folder);
        if (it != manifest_cache.end()) return it->second;
        return manifest_cache.emplace(folder, nxrt::mod_info::installed_manifest(root + "/" + folder)).first->second;
    };
    auto join_names = [](const std::vector<std::string>& v) {
        std::string out;
        for (const std::string& s : v) {
            if (!out.empty()) out += ", ";
            out += s;
        }
        return out;
    };
    // One shared evaluation for the whole page, the same policy the loader and report use.
    const nxrt::game_identity::Identity game_id = nxrt::game_identity::current();
    const std::map<std::string, nxrt::mod_info::ManifestEvaluation> evals =
        nxrt::mod_info::evaluate_all_manifests(mods, manifest_for, NXMOD_API_VERSION, &game_id);
    auto state_label = [](const std::string& state) -> const char* {
        if (state == "operational") return tr("operational");
        if (state == "initialized") return tr("initialized");
        if (state == "waiting") return tr("waiting for the first frame");
        if (state == "declined-at-load") return tr("declined at load");
        if (state == "declined") return tr("declined at initialization");
        if (state == "rejected") return tr("rejected by compatibility check");
        if (state == "failed") return tr("failed to load");
        if (state == "started") return tr("started");
        return tr("unknown");
    };
    struct ModView {
        std::string title;
        std::string sub;
        std::string compat;
        ImVec4 tone = kMuted;
        std::string runtime;
        std::vector<std::string> details;
    };
    std::vector<ModView> views(mods.size());
    for (size_t i = 0; i < mods.size(); ++i) {
        const nxrt::InstalledMod& r = mods[i];
        ModView& v = views[i];
        const nxrt::mod_info::InstalledManifest& mf = manifest_for(r.folder);
        std::string display = r.name;
        const size_t slash = display.rfind('/');
        const size_t leaf_at = slash == std::string::npos ? 0 : slash + 1;
        if (!r.enabled && leaf_at < display.size() && (display[leaf_at] == '-' || display[leaf_at] == '_'))
            display.erase(leaf_at, 1);
        v.title = mf.title.empty() ? display : mf.title;
        if (!mf.id.empty()) v.sub = mf.id;
        if (!mf.version.empty()) {
            if (!v.sub.empty()) v.sub += "  ";
            v.sub += "v" + mf.version;
        }
        if (v.sub.empty()) v.sub = tr("folder name only");
        nxrt::mod_info::ManifestEvaluation eval;
        if (const auto eit = evals.find(r.folder); eit != evals.end()) eval = eit->second;
        std::vector<std::string> errors = eval.errors;
        std::vector<std::string> warnings = eval.warnings;
        const std::vector<std::string>& missing_deps = eval.missing_dependencies;
        const std::vector<std::string>& rejected_deps = eval.rejected_dependencies;
        const std::vector<std::string>& active_conflicts = eval.active_conflicts;
        bool api_stated = false;
        const bool api_ok = nxrt::mod_info::api_versions_accept(mf.supported_api_versions, "nxmod", NXMOD_API_VERSION, &api_stated);
        if (!mf.id.empty()) v.details.push_back(std::string(tr("Identifier: ")) + mf.id);
        if (!mf.version.empty()) v.details.push_back(std::string(tr("Version: ")) + mf.version);
        if (!mf.author.empty()) v.details.push_back(std::string(tr("Author: ")) + mf.author);
        const std::string nxmod_text = "NxModApi " + std::to_string(NXMOD_API_VERSION);
        v.details.push_back(std::string(tr("API requirement: ")) +
                          (mf.supported_api_versions.empty() ? std::string(tr("not stated")) : join_names(mf.supported_api_versions)) +
                          (api_stated ? (api_ok ? std::string(tr(" (accepted by ")) + nxmod_text + ")"
                                                : std::string(tr(" (not accepted by ")) + nxmod_text + ")")
                                      : (mf.supported_api_versions.empty() ? std::string()
                                                                          : std::string(tr(" (no nxmod range; ")) + nxmod_text + tr(" is not constrained)"))));
        if (!mf.required_runtime.empty())
            v.details.push_back(std::string(tr("Required runtime: ")) + join_names(mf.required_runtime) + " (" + tr("this runtime is ") +
                                nxrt::mod_info::runtime_id() + ")");
        if (!mf.supported_game_version.empty()) {
            const std::string note = !game_id.known
                                        ? std::string(tr("game build unknown; not verified"))
                                        : (game_id.authoritative
                                               ? std::string(tr("checked against ")) + game_id.build +
                                                     (game_id.version.empty() ? std::string() : " (game " + game_id.version + ")")
                                               : std::string(tr("not verifiable from exefs fingerprint ")) + game_id.build);
            v.details.push_back(std::string(tr("Game version requirement: ")) + join_names(mf.supported_game_version) + " (" + note + ")");
        }
        if (!mf.required_capabilities.empty())
            v.details.push_back(std::string(tr("Required capabilities: ")) + join_names(mf.required_capabilities));
        if (!mf.optional_capabilities.empty())
            v.details.push_back(std::string(tr("Optional capabilities: ")) + join_names(mf.optional_capabilities));
        if (!mf.dependencies.empty())
            v.details.push_back(std::string(tr("Dependencies: ")) + join_names(mf.dependencies) +
                                (missing_deps.empty() && rejected_deps.empty()
                                     ? std::string(tr(" (all enabled)"))
                                     : (missing_deps.empty() ? std::string() : std::string(tr(" (missing: ")) + join_names(missing_deps) + ")") +
                                           (rejected_deps.empty() ? std::string() : std::string(tr(" (rejected: ")) + join_names(rejected_deps) + ")")));
        if (!mf.conflicts.empty())
            v.details.push_back(std::string(tr("Conflicts: ")) + join_names(mf.conflicts) +
                                (active_conflicts.empty() ? std::string() : std::string(tr(" (enabled: ")) + join_names(active_conflicts) + ")"));
        if (mf.invalid) v.details.push_back(std::string(tr("Invalid manifest: ")) + mf.error);
        else if (!mf.error.empty()) v.details.push_back(std::string(tr("Manifest warning: ")) + mf.error);

        const std::vector<nxrt::services::modapi::ModRuntimeInfo> rt = nxrt::services::modapi::runtime_status(r.folder);
        std::string runtime_brief;
        if (rt.empty()) {
            if (!r.enabled) runtime_brief = tr("disabled for the next start");
            else if (r.has_exefs || r.has_lib) runtime_brief = tr("no code-runtime status in this run");
            else runtime_brief = tr("data-only; applies at start");
        }
        for (const nxrt::services::modapi::ModRuntimeInfo& row : rt) {
            const size_t dslash = row.dll.rfind('/');
            const std::string dll_leaf = dslash == std::string::npos ? row.dll : row.dll.substr(dslash + 1);
            const bool has_library = r.has_exefs || r.has_lib;
            const std::string row_label = row.dll.empty() ? std::string(has_library ? tr("library not loaded") : tr("RomFS overlay left out")) : dll_leaf;
            runtime_brief += (runtime_brief.empty() ? "" : "; ") + row_label + " — " + state_label(row.state);
            if (row.status == "rejected") {
                // Compatibility errors are already in `errors` from the shared evaluation; add the runtime's reason only
                // when the current evaluation has none (for example a report from another run).
                if (errors.empty() && !row.reason.empty())
                    errors.push_back(std::string(tr("rejected by compatibility check: ")) + row.reason);
            } else if (row.status == "failed" || row.status == "declined" || row.status == "declined-at-load") {
                errors.push_back(std::string(tr("load error: ")) + row_label + ": " +
                                 (row.reason.empty() ? std::string(state_label(row.status)) : row.reason));
            }
            if (row.callback_errors > 0)
                warnings.push_back(dll_leaf + ": " + std::to_string(row.callback_errors) + tr(" callback error(s) caught"));
            std::string det = std::string(tr("Runtime ")) +
                              (row.dll.empty() ? row_label : row.dll) + ": " + state_label(row.state);
            if (row.load_order > 0) det += " (" + std::string(tr("load order")) + " " + std::to_string(row.load_order) + ")";
            det += " · " + std::string(tr("hooks")) + " " + std::to_string(row.inline_hooks) + "/" + std::to_string(row.mid_hooks) + "/" +
                   std::to_string(row.entry_hooks);
            if (row.hooks_missing > 0) det += " (" + std::to_string(row.hooks_missing) + " " + tr("missing sites") + ")";
            det += " · " + std::string(tr("panels")) + " " + std::to_string(row.panels) + " · " + tr("edits") + " " + std::to_string(row.edits) +
                   " · " + tr("frames") + " " + std::to_string(row.frames);
            if (row.callback_errors > 0) det += " · " + std::string(tr("callback errors")) + " " + std::to_string(row.callback_errors);
            if (!row.reason.empty()) det += " · " + std::string(tr("reason")) + ": " + row.reason;
            v.details.push_back(det);
        }
        v.runtime = runtime_brief;
        // Stage facts shared with the loader/report: validated, eligible, rejected, disabled.
        const char* stage_text = !r.enabled                    ? tr("disabled")
                                 : eval.invalid_manifest        ? tr("manifest invalid; rejected")
                                 : !eval.eligible()             ? tr("rejected by compatibility check")
                                 : eval.legacy_no_manifest      ? tr("legacy; eligible (no manifest checks)")
                                                                : tr("validated; eligible");
        v.details.push_back(std::string(tr("Enforcement: ")) + stage_text);
        if (!errors.empty()) {
            v.compat = (r.enabled ? std::string(tr("rejected: ")) : std::string()) + errors.front();
            if (errors.size() > 1) v.compat += " (+" + std::to_string(errors.size() - 1) + ")";
            v.tone = kRed;
            for (const std::string& e : errors) v.details.push_back(std::string(tr("Blocking finding: ")) + e);
        } else if (!warnings.empty()) {
            v.compat = (r.enabled ? std::string(tr("warning: ")) : std::string()) + warnings.front();
            if (warnings.size() > 1) v.compat += " (+" + std::to_string(warnings.size() - 1) + ")";
            v.tone = kOrange;
            for (const std::string& w : warnings) v.details.push_back(std::string(tr("Compatibility note: ")) + w);
        } else if (mf.present && !mf.invalid) {
            v.compat = tr("compatible");
            v.tone = kGreen;
        } else {
            v.compat = tr("not checked: no manifest");
            v.tone = kMuted;
        }
    }

    section("Installed mods");
    ImGui::TextDisabled(tr("Game build: %s"), nxrt::game_identity::describe(game_id).c_str());
    {
        int validated = 0, eligible = 0, rejected = 0;
        for (size_t i = 0; i < mods.size(); ++i) {
            const nxrt::InstalledMod& r = mods[i];
            const nxrt::mod_info::ManifestEvaluation& ev = evals.count(r.folder) ? evals.at(r.folder) : nxrt::mod_info::ManifestEvaluation{};
            if (!ev.invalid_manifest) ++validated;
            if (r.enabled && ev.eligible()) ++eligible;
            if (r.enabled && !ev.eligible()) ++rejected;
        }
        ImGui::TextDisabled(tr("%d mod(s) below %s: %d validated, %d enabled and eligible, %d rejected. The launcher installs and removes them; a switch here needs a restart."),
                            static_cast<int>(mods.size()), root.c_str(), validated, eligible, rejected);
    }
    ImGui::Spacing();
    if (mods.empty()) {
        ImGui::TextDisabled("%s", tr("No mod is installed. Add one on the launcher's Mods page."));
    } else if (ImGui::BeginTable("##mods", 5, ImGuiTableFlags_RowBg | ImGuiTableFlags_BordersInnerH | ImGuiTableFlags_SizingStretchProp)) {
        ImGui::TableSetupColumn(tr("Preview"), ImGuiTableColumnFlags_WidthFixed, px(150));
        ImGui::TableSetupColumn(tr("Mod"), ImGuiTableColumnFlags_WidthStretch, 0.5f);
        ImGui::TableSetupColumn(tr("Content"), ImGuiTableColumnFlags_WidthStretch, 0.22f);
        ImGui::TableSetupColumn(tr("On (requires restart)"), ImGuiTableColumnFlags_WidthFixed, px(150));
        ImGui::TableSetupColumn("", ImGuiTableColumnFlags_WidthFixed, px(150));
        ImGui::TableHeadersRow();
        for (int i = 0; i < static_cast<int>(mods.size()); ++i) {
            const nxrt::InstalledMod& r = mods[i];
            const ModView& view = views[static_cast<size_t>(i)];
            // The launcher's GameBanana page for this mod, when it installed it: its preview and its page link.
            const unsigned long long page_id = page_for(r);
            const nxrt::mod_info::Page* page = nxrt::mod_info::find(pages, page_id);
            const ImTextureID tex = picture_for(page_id);
            // Where this mod's own page is: its GameBanana page, the `source` in its own record (Trinity, Trinity Core), or
            // UNBURGER's repository. Empty for a mod nothing names, and then no link is shown.
            const std::string src = nxrt::mod_info::source_url(root + "/" + r.folder, page_id);
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            if (tex) {
                mod_picture(page_id, px(120));
                if (ImGui::IsItemHovered()) page_card(page, page_id, tex, view.title.c_str(), src);
            } else {
                ImGui::TextDisabled("%s", tr("no preview"));
            }
            ImGui::TableSetColumnIndex(1);
            ImGui::TextUnformatted(view.title.c_str());
            if (ImGui::IsItemHovered()) page_card(page, page_id, tex, view.title.c_str(), src);
            ImGui::TextDisabled("%s", view.sub.c_str());
            ImGui::TextColored(view.tone, "%s", view.compat.c_str());
            if (!view.runtime.empty()) ImGui::TextDisabled("%s", view.runtime.c_str());
            ImGui::TableSetColumnIndex(2);
            if (r.enabled)
                ImGui::TextDisabled("%s%s%s", r.romfs.empty() ? "" : tr("RomFS"), r.romfs.empty() != r.has_exefs ? " + " : "",
                                    r.has_exefs ? tr("code") : "");
            else
                ImGui::TextDisabled("%s", tr("off"));
            ImGui::TableSetColumnIndex(3);
            ImGui::PushID(i);
            bool on = r.enabled;
            if (clicked_switch("##on", &on)) {
                mod_err.clear();
                if (nxrt::set_mod_enabled(r.folder, on, &mod_err))
                    restart_needed = true;
            }
            ImGui::SameLine();
            ImGui::TextDisabled("%s", on ? tr("on") : tr("off"));
            ImGui::PopID();
            ImGui::TableSetColumnIndex(4);
            ImGui::PushID(1000 + i);
            if (ImGui::SmallButton(tr("Details"))) {
                detail = i;
                open_detail = true;
            }
            if (page_id != 0) {
                ImGui::SameLine();
                if (ImGui::SmallButton(tr("Page"))) open_page(page_id);
            } else if (!src.empty()) {
                // A mod with no GameBanana page still has an original source (Trinity, Trinity Core, UNBURGER).
                ImGui::SameLine();
                if (ImGui::SmallButton(tr("Source")) && !nxrt::platform::open_url(src.c_str()))
                    NXLOG_W("menu", "no browser for %s", src.c_str());
            }
            ImGui::PopID();
        }
        ImGui::EndTable();
    }
    if (!mod_err.empty()) ImGui::TextColored(kRed, "%s", mod_err.c_str());
    if (restart_needed) {
        ImGui::Spacing();
        ImGui::TextColored(ImVec4(1.0f, 0.82f, 0.35f, 1.0f), "%s",
                           tr("A mod switch changed. The game loads mods only at start, so it must restart to apply them."));
        ImGui::SameLine();
        if (ImGui::Button(tr("Reload game"))) {
            if (relaunch_game()) play::exit_process(0, "pass", "reload from the F1 menu for the mod switches");
            mod_err = tr("the game process could not be started again");
        }
    }

    if (open_detail) {
        ImGui::OpenPopup("##mod_details");
        open_detail = false;
    }
    if (detail >= 0 && detail < static_cast<int>(mods.size()) && ImGui::BeginPopupModal("##mod_details", nullptr, ImGuiWindowFlags_AlwaysAutoResize)) {
        const nxrt::InstalledMod& r = mods[static_cast<size_t>(detail)];
        const ModView& view = views[static_cast<size_t>(detail)];
        ImGui::TextUnformatted(view.title.c_str());
        ImGui::TextDisabled("%s", r.folder.c_str());
        ImGui::Separator();
        ImGui::TextDisabled("%s", (r.romfs.empty() ? r.exefs : r.romfs).c_str());
        if (!r.romfs.empty()) ImGui::BulletText(tr("RomFS overlay: %u file(s)"), files_in(r.romfs));
        if (r.has_exefs) ImGui::BulletText(tr("Code: %u file(s) (a DLL loads, an IPS patch is left out)"), files_in(r.exefs));
        ImGui::Spacing();
        ImGui::TextColored(view.tone, "%s", view.compat.c_str());
        ImGui::Spacing();
        ImGui::PushTextWrapPos(ImGui::GetCursorPosX() + px(520));
        for (const std::string& line : view.details) ImGui::BulletText("%s", line.c_str());
        ImGui::PopTextWrapPos();
        ImGui::Spacing();
        ImGui::TextDisabled("%s", r.enabled ? tr("Enabled for the next start.") : tr("Disabled for the next start."));
        ImGui::TextDisabled("%s", tr("The switch in the list turns the mod on or off. The game must restart for the change to apply."));
        const std::string src = nxrt::mod_info::source_url(root + "/" + r.folder, page_for(r));
        if (!src.empty()) {
            ImGui::Spacing();
            ImGui::TextDisabled("%s", src.c_str());
            if (ImGui::SmallButton(tr("Open source")) && !nxrt::platform::open_url(src.c_str()))
                NXLOG_W("menu", "no browser for %s", src.c_str());
        }
        if (ImGui::Button(tr("Close"))) {
            detail = -1;
            ImGui::CloseCurrentPopup();
        }
        ImGui::EndPopup();
    }

    section(tr("Pages the launcher has read"));
    ImGui::TextDisabled(tr("%d GameBanana page(s) with a preview, read by the launcher. Hover a row for its summary; "
                           "a link opens the page in the browser."),
                        static_cast<int>(pages.size()));
    ImGui::SameLine();
    if (ImGui::SmallButton(tr("Reload"))) {
        pages_loaded = false;
        manifest_cache.clear();
    }
    ImGui::Spacing();
    if (pages.empty()) {
        ImGui::TextDisabled("%s", tr("The launcher has read no mod page yet. Open its Mods page once, then Reload."));
    } else {
        for (const nxrt::mod_info::Page& p : pages) {
            ImGui::PushID(static_cast<int>(p.id));
            const ImTextureID tex = picture_for(p.id);
            if (tex) {
                mod_picture(p.id, px(96));
                if (ImGui::IsItemHovered()) page_card(&p, p.id, tex, p.name.c_str());
                ImGui::SameLine();
            }
            ImGui::BeginGroup();
            ImGui::TextUnformatted(p.name.c_str());
            if (ImGui::IsItemHovered()) page_card(&p, p.id, tex, p.name.c_str());
            ImGui::TextDisabled("%s%s%s", p.author.c_str(), p.version.empty() ? "" : "  v", p.version.c_str());
            ImGui::EndGroup();
            ImGui::SameLine(ImGui::GetContentRegionAvail().x * 0.5f);
            if (ImGui::SmallButton(tr("Open page"))) open_page(p.id);
            ImGui::Spacing();
            ImGui::PopID();
        }
    }

    section("Code mods' panels");
    ImGui::TextDisabled(tr("A code mod adds its own settings here (mod API version %u). Changes apply at once."),
                        static_cast<unsigned>(NXMOD_API_VERSION));
    ImGui::Spacing();
    ImGui::PushItemWidth(ImGui::GetContentRegionAvail().x * 0.55f);
    gfx::draw_mod_panels();
    ImGui::PopItemWidth();
}

// ---- Cheats -----------------------------------------------------------------------------------------------------------------------------
// F10's cheats run in the EmblemWeave launcher: it reads and writes this process from outside with ReadProcessMemory, and its overlay draws
// over the game. The engine cannot run them itself, so the page shows the same list and says exactly which part is missing.
bool launcher_running() {
#if defined(_WIN32)
    const HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snap == INVALID_HANDLE_VALUE) return false;
    PROCESSENTRY32W e{};
    e.dwSize = sizeof e;
    bool found = false;
    if (Process32FirstW(snap, &e)) {
        do {
            if (_wcsicmp(e.szExeFile, L"EmblemWeave.exe") == 0) {
                found = true;
                break;
            }
        } while (Process32NextW(snap, &e));
    }
    CloseHandle(snap);
    return found;
#else
    return false;   // the cheats are Windows-only (docs/PLATFORMS.md)
#endif
}

/// A switch on the Cheats page changes only on a real click. The overlay turns on keyboard and gamepad navigation, and a focused
/// switch fires on the pad's A: that is the button a player holds to advance dialogue, and while this page was being opened that
/// fired the focused button with no click on the page at all (a Set Level 10 write landed in a unit at 36 s of a fresh run). Read
/// back the value when the change did not come from the pointer.
/// Whether the pointer was used on the last item. A gamepad's A activates a focused widget with no mouse over it, and that is what
/// a cheat write must refuse. The plain hover test is false while the item is active (the held button), so the active-item flag is
/// asked for, and the press position is a second proof: a mouse click records where the button went down, a pad press does not.
/// Comparing the live mouse position alone failed on the release frame and every switch turned itself off again.
bool pointer_on_item() {
    if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenBlockedByActiveItem)) return true;
    const ImVec2 a = ImGui::GetItemRectMin(), b = ImGui::GetItemRectMax();
    const ImVec2 p = ImGui::GetIO().MouseClickedPos[0];
    return p.x >= a.x && p.x <= b.x && p.y >= a.y && p.y <= b.y;
}

bool clicked_switch(const char* label, bool* v) {
    const bool was = *v;
    if (!ImGui::Checkbox(label, v)) return false;
    if (pointer_on_item()) return true;
    *v = was;
    return false;
}

void cheats_page() {
    static bool loaded = false;
    static double checked_at = -1e9;
    static bool launcher = false;
    static std::vector<nxrt::cheats::Code> codes;
    const double now = ImGui::GetTime();
    if (!loaded) {
        nxrt::cheats::reload();
        codes = nxrt::cheats::codes();
        loaded = true;
    }
    if (now - checked_at > 1.0) {
        launcher = launcher_running();
        checked_at = now;
    }

    // ---- what the engine applies itself ----
    section(tr("Cheat codes"));
    ImGui::TextDisabled(tr("%d code(s) from %s. Each one runs every frame while it is switched on; the launcher is not needed."),
                        static_cast<int>(codes.size()), nxrt::cheats::dir().c_str());
    ImGui::Spacing();
    if (codes.empty()) {
        ImGui::TextDisabled("%s", tr("No code file yet. Put Atmosphere-format .txt files in that folder, then press Reload."));
    } else if (ImGui::BeginTable("##codes", 3, ImGuiTableFlags_RowBg | ImGuiTableFlags_BordersInnerH | ImGuiTableFlags_SizingStretchProp)) {
        ImGui::TableSetupColumn(tr("Code"), ImGuiTableColumnFlags_WidthStretch, 0.55f);
        ImGui::TableSetupColumn(tr("File"), ImGuiTableColumnFlags_WidthStretch, 0.30f);
        ImGui::TableSetupColumn(tr("On"), ImGuiTableColumnFlags_WidthFixed, px(70));
        ImGui::TableHeadersRow();
        for (int i = 0; i < static_cast<int>(codes.size()); ++i) {
            nxrt::cheats::Code& c = codes[static_cast<size_t>(i)];
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            ImGui::TextUnformatted(c.name.c_str());
            if (!c.unsupported.empty()) {
                ImGui::SameLine();
                ImGui::TextDisabled("(%s)", c.unsupported.c_str());
            }
            ImGui::TableSetColumnIndex(1);
            ImGui::TextDisabled("%s", c.file.c_str());
            ImGui::TableSetColumnIndex(2);
            ImGui::PushID(i);
            bool on = c.on;
            ImGui::BeginDisabled(!c.unsupported.empty());
            if (clicked_switch("##on", &on)) {
                nxrt::cheats::set_code_on(static_cast<size_t>(i), on);
                c.on = on;
            }
            ImGui::EndDisabled();
            ImGui::PopID();
        }
        ImGui::EndTable();
    }
    ImGui::Spacing();
    if (ImGui::Button(tr("Reload"))) {
        nxrt::cheats::reload();
        codes = nxrt::cheats::codes();
    }
    const std::string err = nxrt::cheats::last_error();
    if (!err.empty()) {
        ImGui::SameLine();
        ImGui::TextColored(kRed, "%s", err.c_str());
    }

    // ---- the unit records, with the switches the launcher's Cheats page shares ----
    section(tr("Units found"));
    nxrt::units::shared_pull();         // a switch set in the launcher shows here, and a unit it found is listed too
    nxrt::units::rescan_if_stale();   // one walk when the page opens, and again after a map change
    nxrt::units::Row rows[nxrt::units::kMax];
    // Live: the HP and level the game has now, not what the last scan saw. It is a handful of reads per frame.
    const size_t found = nxrt::units::list_live(rows, nxrt::units::kMax);
    nxrt::units::SharedRow extra[nxrt::units::kMax];
    const size_t nextra = nxrt::units::shared_extra(extra, nxrt::units::kMax);
    ImGui::TextDisabled(tr("%d unit(s) on this map with a level, HP and EXP block (found without the launcher)."),
                         static_cast<int>(found));
    if (found == 0 && nextra == 0) {
        // A loaded battle does not call the record copy the engine's hook watches, so the list starts empty. One walk of the
        // heap finds the same blocks the launcher's Find Units proved; it runs on its own thread and fills this list.
        if (nxrt::units::scan_heap_async()) {
            ImGui::TextWrapped("%s", tr("Looking for unit records: a one-time scan of the game's memory is running."));
        } else {
            ImGui::TextWrapped("%s", tr("No unit record was found in this session's memory yet. Open a map or a unit's status page "
                                         "once and look again."));
        }
    } else {
        static int selected = 0;
        if (selected >= static_cast<int>(found)) selected = 0;
        // The buttons sit above the table, so a long list (a character with several copies) never pushes them out of the panel.
        static std::string action_err;
        static std::string action_note;
        auto act = [&](const char* label, nxrt::units::UnitAction what) {
            // A real click on the button, not keyboard or gamepad navigation: the overlay enables both, and a focused button fires
            // on the pad's A. That once wrote level 10 into a unit while the player was only advancing dialogue, so a cheat write
            // now needs the pointer on the button.
            ImGui::Button(label);
            // Pointer-only: a gamepad's A cannot put the mouse over the button, so the pointer position is the test.
            // One press must write once. The button reports pressed on the release frame, and a queue that repeats the release
            // (or a held button across frames) used to apply the action every frame: one Set Level 10 click took a unit to 99.
            if (!pointer_on_item()) return;
            if (!ImGui::IsMouseReleased(ImGuiMouseButton_Left)) return;
            action_err.clear();
            action_note.clear();
            if (!nxrt::units::apply(static_cast<size_t>(selected), what, &action_err)) return;
            if (what == nxrt::units::UnitAction::RestoreHp) {
                action_note = tr("HP restored on every record of this character. The unit panel shows it when the game next draws the unit.");
                return;
            }
            action_note = tr("Record updated. The game's unit panel shows the new level after it redraws the unit: move the cursor off "
                             "the unit and back, or wait for the next turn.");
        };
        act(tr("Restore HP"), nxrt::units::UnitAction::RestoreHp);
        ImGui::SameLine();
        act(tr("Level +1"), nxrt::units::UnitAction::LevelUp);
        ImGui::SameLine();
        act(tr("Set Level 10"), nxrt::units::UnitAction::SetLevel10);
        ImGui::SameLine();
        act(tr("Reset Level and EXP"), nxrt::units::UnitAction::ResetLevel);
        if (!action_err.empty()) ImGui::TextColored(kRed, "%s", action_err.c_str());
        if (!action_note.empty()) ImGui::TextWrapped("%s", action_note.c_str());
        ImGui::BeginChild("##unitscroll", ImVec2(0, 230), true);
        if (found && ImGui::BeginTable("##units", 7,
                                       ImGuiTableFlags_Borders | ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp)) {
            ImGui::TableSetupColumn(tr("Unit"));
            ImGui::TableSetupColumn(tr("HP"));
            ImGui::TableSetupColumn(tr("Lv"));
            ImGui::TableSetupColumn(tr("Source"));
            ImGui::TableSetupColumn(tr("Record"));
            ImGui::TableSetupColumn(tr("Infinite HP"));
            ImGui::TableSetupColumn(tr("EXP +99"));
            ImGui::TableHeadersRow();
            for (size_t i = 0; i < found; ++i) {
                ImGui::PushID(static_cast<int>(i));
                ImGui::TableNextRow();
                ImGui::TableNextColumn();
                char label[96];
                if (rows[i].copies > 1)
                    std::snprintf(label, sizeof label, "%s (copy %u/%u)##sel", rows[i].name, static_cast<unsigned>(rows[i].copy_no),
                                  static_cast<unsigned>(rows[i].copies));
                else
                    std::snprintf(label, sizeof label, "%s##sel", rows[i].name);
                if (ImGui::Selectable(label, selected == static_cast<int>(i))) selected = static_cast<int>(i);
                // The address stays as secondary diagnostic information; the name is what a player reads.
                if (ImGui::IsItemHovered())
                    ImGui::SetTooltip("%s\nperson id 0x%08x, person %u\nrecord 0x%012llx",
                                      rows[i].name, rows[i].pid, static_cast<unsigned>(rows[i].person),
                                      static_cast<unsigned long long>(rows[i].record));
                ImGui::TableNextColumn();
                ImGui::Text("%u / %u", static_cast<unsigned>(rows[i].hp), static_cast<unsigned>(rows[i].max_hp));
                ImGui::TableNextColumn();
                ImGui::Text("%u", static_cast<unsigned>(rows[i].level));
                ImGui::TableNextColumn();
                ImGui::TextDisabled("%s", tr(nxrt::units::source_name(rows[i].source)));
                ImGui::TableNextColumn();
                ImGui::TextDisabled("0x%012llx", static_cast<unsigned long long>(rows[i].record));
                ImGui::TableNextColumn();
                bool inf = nxrt::units::shared_switch(rows[i].record, nxrt::units::Switch::InfiniteHp);
                if (clicked_switch("##inf", &inf)) nxrt::units::set_switch(rows[i].record, nxrt::units::Switch::InfiniteHp, inf);
                ImGui::TableNextColumn();
                bool up = nxrt::units::shared_switch(rows[i].record, nxrt::units::Switch::QuickLevel);
                if (clicked_switch("##up", &up)) nxrt::units::set_switch(rows[i].record, nxrt::units::Switch::QuickLevel, up);
                ImGui::PopID();
            }
            ImGui::EndTable();
        }
        ImGui::EndChild();
        if (ImGui::Button(tr("Look for units again"))) nxrt::units::rescan();
        ImGui::SameLine();
        ImGui::TextDisabled("%s", tr("The list holds the units of every side on the current map: the player's party, enemies, green "
                                     "allies and other units (save copies and off-map story units are skipped). Click a unit to pick it; the buttons above act on it. The name comes from the "
                                     "game's own person id, read live; a record whose identity does not check says Unknown Unit. Copies of one "
                                     "character share a name and are numbered, and Restore HP writes all of them. Max is the save's maximum "
                                     "HP, raised to the highest HP seen; game means the game's own hook offered the record, list means the walk "
                                     "of the unit manager's lists found it, scan means the heap scan found it."));
    }
    if (nextra) {
        ImGui::Spacing();
        ImGui::TextDisabled(tr("From the launcher: %d unit(s) this engine cannot check, so it shows their switches and leaves the "
                                "writes to the launcher."),
                            static_cast<int>(nextra));
        if (ImGui::BeginTable("##units-extra", 5, ImGuiTableFlags_Borders | ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp)) {
            ImGui::TableSetupColumn(tr("Record"));
            ImGui::TableSetupColumn(tr("Level"));
            ImGui::TableSetupColumn(tr("HP"));
            ImGui::TableSetupColumn(tr("Infinite HP"));
            ImGui::TableSetupColumn(tr("EXP +99"));
            ImGui::TableHeadersRow();
            for (size_t i = 0; i < nextra; ++i) {
                ImGui::PushID(static_cast<int>(1000 + i));
                ImGui::TableNextRow();
                ImGui::TableNextColumn();
                ImGui::Text("0x%012llx", static_cast<unsigned long long>(extra[i].record));
                ImGui::TableNextColumn();
                ImGui::Text("%u", static_cast<unsigned>(extra[i].level));
                ImGui::TableNextColumn();
                ImGui::Text("%u", static_cast<unsigned>(extra[i].hp));
                ImGui::TableNextColumn();
                bool inf = nxrt::units::shared_switch(extra[i].record, nxrt::units::Switch::InfiniteHp);
                if (clicked_switch("##inf", &inf)) nxrt::units::set_switch(extra[i].record, nxrt::units::Switch::InfiniteHp, inf);
                ImGui::TableNextColumn();
                bool up = nxrt::units::shared_switch(extra[i].record, nxrt::units::Switch::QuickLevel);
                if (clicked_switch("##up", &up)) nxrt::units::set_switch(extra[i].record, nxrt::units::Switch::QuickLevel, up);
                ImGui::PopID();
            }
            ImGui::EndTable();
        }
    }

    // ---- the unit cheats that run here ----
    section(tr("Unit cheats"));
    bool all_inf = found != 0 || nextra != 0;
    for (size_t i = 0; i < found; ++i)
        if (!nxrt::units::shared_switch(rows[i].record, nxrt::units::Switch::InfiniteHp)) all_inf = false;
    for (size_t i = 0; i < nextra; ++i)
        if (!nxrt::units::shared_switch(extra[i].record, nxrt::units::Switch::InfiniteHp)) all_inf = false;
    if (clicked_switch(tr("Infinite HP on every unit"), &all_inf)) {
        for (size_t i = 0; i < found; ++i) nxrt::units::set_switch(rows[i].record, nxrt::units::Switch::InfiniteHp, all_inf);
        for (size_t i = 0; i < nextra; ++i) nxrt::units::set_switch(extra[i].record, nxrt::units::Switch::InfiniteHp, all_inf);
        nxrt::units::set_infinite_hp(all_inf);   // the frame tick fills the rows while this ini key is on
    }
    ImGui::SameLine();
            ImGui::TextDisabled("%s", tr("Holds current HP at 999 for every record of the same person id. The panel shows 999/34 because "
                                     "max HP is computed by the game and is not stored in the unit object; the game keeps and draws the "
                                     "u32 current HP above the maximum. This is extra HP, not immunity: a hit of 999 or more can still defeat "
                                     "the unit. A 90-damage critical hit leaves 909. Turning the switch off writes the real maximum HP back."));
    if (all_inf && found == 0 && nextra == 0)
        ImGui::TextWrapped("%s", tr("No record yet: the HP stays full once a record is found."));

    // ---- what still needs the launcher ----
    section(tr("Unit cheats and tables"));
    if (launcher) {
        ImGui::TextColored(kGreen, "%s", tr("Launcher is open: F10 applies the unit cheats and the tables while you play."));
    } else {
        ImGui::TextColored(kRed, "%s", tr("Launcher Not Open, Required to use this cheat"));
    }
    ImGui::TextDisabled("%s", tr("EXP +99 adds 99 EXP every quarter second, up to the end of the current level. It does not write the "
                                                  "level: the game moves that."));
    ImGui::TextWrapped("%s", tr("Infinite HP, Restore HP, Level +1, Set Level 10 and Reset Level and EXP run in the engine now, on the "
                                 "fields the live block proved: HP, level and the EXP total. The unit list and its two switches are one "
                                 "state shared with the launcher's Cheats page through cheats\\units.txt, so a switch set in either place "
                                 "shows in both. Max stats are not offered because the stat fields are not verified in this block. The "
                                 "Cheat Engine tables and the save editor still use the launcher (issues #151 and #76). Cheat codes above "
                                 "run in the engine already."));
}

void advanced_page(UiHost& host, Menu& m, const play::LiveStatus& live) {
    ImGui::TextDisabled("%s", tr("Controls and game integration. Mods and Cheats have their own tabs."));
    if (ImGui::BeginTabBar("##advanced", ImGuiTabBarFlags_FittingPolicyShrink)) {
        if (ImGui::BeginTabItem(tr("Controls"))) {
            controls_page(host, m, live);
            ImGui::EndTabItem();
        }
        if (ImGui::BeginTabItem(tr("Game"))) {
            game_page(host, m);
            ImGui::EndTabItem();
        }
        ImGui::EndTabBar();
    }
}

void system_page(UiHost& host, gfx::Overlay& ov) {
    const cpu::Static& c = cpu::info();
    section("Processor");
    ImGui::Text("%s", c.brand.empty() ? tr("Unknown processor") : c.brand.c_str());
    if (c.perf_cores > 0)
        ImGui::TextDisabled(tr("%d physical cores, %d hardware threads (%d performance + %d efficiency)"), c.cores, c.logical, c.perf_cores,
                            c.eff_cores);
    else
        ImGui::TextDisabled(tr("%d physical cores, %d hardware threads"), c.cores, c.logical);
    if (c.l3_kb > 0) ImGui::TextDisabled(tr("L3 cache %.1f MB, %.1f GB RAM"), c.l3_kb / 1024.0, c.ram_total / 1073741824.0);
    if (!c.brand.empty()) ImGui::TextDisabled("%s", cpu::features_text(c).c_str());
    ImGui::TextDisabled(tr("Game code build: %s"), cpu::game_build() ? cpu::game_build() : tr("not reported"));

    section("Graphics");
    ImGui::TextDisabled("%s", tr("Renderer details are read from the active Vulkan device, not assumed."));
    const gfx::GpuInfo& g = ov.context().device->gpu();
    ImGui::Text("%s", g.name.c_str());
    ImGui::TextDisabled(tr("Vulkan 1.3, driver 0x%08x, validation %s"), g.driver_version,
                        ov.context().device->validation_enabled() ? tr("on") : tr("off"));
    const uint64_t budget = gfx::video_budget_bytes();
    const int used = gfx::video_live_percent();
    if (used >= 0) ImGui::TextDisabled(tr("Video memory budget %.0f MB; this process at %d%%"), budget / 1048576.0, used);
    else ImGui::TextDisabled(tr("Video memory budget %.0f MB; this process' use is not known"), budget / 1048576.0);

    section("Files");
    ImGui::TextDisabled(tr("Game settings: %s"), config_file_path().empty() ? "(none)" : config_file_path().c_str());
    ImGui::TextDisabled(tr("Controls and display: %s"), host.settings_path().c_str());
    ImGui::TextDisabled("%s", tr("Every key: runtime/docs/CONFIG.md"));

    section("About");
    play::draw_about_page(host.settings_path());
}

// ---- Debug ------------------------------------------------------------------------------------------------------------------------------
constexpr const char* kLevelNames[] = {"Errors", "Warnings", "Info (default)", "Debug", "Trace"};
constexpr const char* kLevelVals[] = {"error", "warn", "info", "debug", "trace"};

struct PhaseRow { int phase; const char* name; int depth; };
constexpr PhaseRow kPhases[] = {
    {kHpRenderReplay, "Render thread: replay (record and submit)", 0},
    {kHpRenderGpuWait, "waiting for a GPU slot", 1},
    {kHpRenderSubmit, "queue submit", 1},
    {kHpRenderUpload, "texture uploads", 1},
    {kHpRenderPipeline, "pipeline creation", 1},
    {kHpRenderLockWait, "waits on other threads", 1},
    {kHpRenderPresent, "Render thread: present", 0},
    {kHpRenderLimiter, "frame limiter wait", 1},
    {kHpRenderAcquire, "swapchain acquire", 1},
    {kHpRenderPresentEnd, "submit and vkQueuePresent", 1},
    {kHpRenderIdle, "Render thread: idle (waiting for the game)", 0},
    {kHpGameBackpressure, "Game: waiting for the render thread", 0},
    {kHpGameSyncWait, "Game: GPU sync waits", 0},
    {kHpGameSvc, "Game thread: system calls", 0},
    {kHpGameIpc, "service requests", 1},
    {kHpGameWait, "waits and sleeps", 1},
    {kHpFaults, "Write-watch faults (all threads)", 0},
    {kHpPoolImport, "Memory pool imports", 0},
};

void sample_timings(Menu& m, gfx::Renderer* r) {
    const double now = ImGui::GetTime();
    if (m.sample_at >= 0 && now - m.sample_at < 0.5) return;
    const uint64_t frames = r ? r->stats().frames : 0;
    const uint64_t df = frames - m.frames_prev;
    for (int i = 0; i < kHpCount; ++i) {
        const double t = hitch_phase_total_ms(i);
        if (m.sample_at >= 0 && df > 0) m.phase_ms[i] = (t - m.phase_prev[i]) / static_cast<double>(df);
        m.phase_prev[i] = t;
    }
    if (m.sample_at >= 0 && df > 0) m.frame_ms_avg = (now - m.sample_at) * 1000.0 / static_cast<double>(df);
    m.frames_prev = frames;
    m.sample_at = now;
}

// Debug > CPU: the processor (read once), the game's console cores on it, and the load twice a second: the process, every program, memory, and
// the busiest threads (percent of one hardware thread). nxrt/cpu_info.h.
std::string processor_list(uint64_t mask) {
    std::string t;
    for (int b = 0; b < 64; ++b)
        if (mask >> b & 1) t += (t.empty() ? "" : ", ") + std::to_string(b);
    return t;
}

void cpu_log(const Menu& m) {
    std::string lines = "CPU (F1 menu): " + cpu::summary_line();
    if (const char* b = cpu::game_build()) lines += std::string("; game code build ") + b;
    char buf[256];
    std::snprintf(buf, sizeof buf, "\n  load: process %.1f%% (%.2f threads), all programs %.1f%%; working set %.2f GB, committed %.2f GB, RAM free %.2f GB",
                  m.cpu_load.process_pct, m.cpu_load.process_threads, m.cpu_load.system_pct, m.cpu_load.working_set / 1073741824.0,
                  m.cpu_load.committed / 1073741824.0, m.cpu_load.ram_avail / 1073741824.0);
    lines += buf;
    for (const cpu::ThreadLoad& t : m.cpu_threads) {
        std::snprintf(buf, sizeof buf, "\n  %-24s tid %-6u %5.1f%% of a thread, ideal processor %d", t.name.c_str(), t.tid, t.pct, t.ideal);
        lines += buf;
    }
    NXLOG_I(kTag, "%s", lines.c_str());
}

void cpu_group(Menu& m) {
    section("CPU");
    const cpu::Static& c = cpu::info();
    const double now = ImGui::GetTime();
    if (m.cpu_at < 0 || now - m.cpu_at >= 0.5) {
        m.cpu_load = cpu::sample();
        m.cpu_threads = cpu::thread_loads(10);
        m.cpu_at = now;
    }
    ImGui::TextUnformatted(c.brand.empty() ? tr("Unknown processor") : c.brand.c_str());
    char split[96] = "";
    if (c.perf_cores || c.eff_cores)
        std::snprintf(split, sizeof split, tr(" (%d performance with %d threads, %d efficiency)"), c.perf_cores, c.perf_threads, c.eff_cores);
    ImGui::TextDisabled(tr("%d cores%s, %d threads; base clock %.2f GHz; L2 %.1f MB, L3 %.1f MB; %.1f GB of memory"), c.cores, split, c.logical,
                        c.base_mhz / 1000.0, c.l2_kb / 1024.0, c.l3_kb / 1024.0, static_cast<double>(c.ram_total) / 1073741824.0);
    const char* build = cpu::game_build();
    ImGui::TextDisabled(tr("Instruction sets: %s. Game code build: %s."), cpu::features_text(c).c_str(), build ? build : tr("not reported"));
    const kernel::SchedInfo si = kernel::sched_info();
    if (si.active) {
        uint64_t used = 0;
        for (int i = 0; i < si.cores && i < 16; ++i) used |= si.host_masks[i];
        ImGui::TextDisabled(tr("The game's %d console cores: hardware threads %s (%s)"), si.cores, processor_list(used).c_str(),
                            si.soft ? tr("preferred, may move") : tr("pinned"));
    } else {
        ImGui::TextDisabled("%s", tr("The game's console cores: not pinned (fewer hardware threads than console cores, or [sched] console_cores = 0)."));
    }
    const cpu::Load& l = m.cpu_load;
    if (l.valid) {
        ImGui::Text(tr("Load: the game %.0f%% of the CPU (%.1f threads busy), all programs %.0f%%"), l.process_pct, l.process_threads, l.system_pct);
        ImGui::Text(tr("Memory: the game %.2f GB in use, %.2f GB committed; %.1f of %.1f GB free"), l.working_set / 1073741824.0,
                    l.committed / 1073741824.0, l.ram_avail / 1073741824.0, static_cast<double>(c.ram_total) / 1073741824.0);
    } else {
        ImGui::TextDisabled("%s", tr("Load: measuring..."));
    }
    if (!m.cpu_threads.empty() &&
        ImGui::BeginTable("cputhreads", 3, ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_BordersInnerV)) {
        ImGui::TableSetupColumn(tr("Busiest threads"), ImGuiTableColumnFlags_WidthStretch, 0.56f);
        ImGui::TableSetupColumn(tr("% of one thread"), ImGuiTableColumnFlags_WidthStretch, 0.22f);
        ImGui::TableSetupColumn(tr("Ideal processor"), ImGuiTableColumnFlags_WidthStretch, 0.22f);
        ImGui::TableHeadersRow();
        for (const cpu::ThreadLoad& t : m.cpu_threads) {
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            ImGui::TextUnformatted(t.name.c_str());
            ImGui::TableSetColumnIndex(1);
            if (t.pct >= 90.0) ImGui::TextColored(kOrange, "%.0f%%", t.pct);   // a thread that has a hardware thread to itself and still wants more
            else ImGui::Text("%.0f%%", t.pct);
            ImGui::TableSetColumnIndex(2);
            if (t.ideal >= 0) ImGui::Text("%d", t.ideal);
            else ImGui::TextDisabled("-");
        }
        ImGui::EndTable();
        ImGui::TextDisabled("%s", tr("A thread near 100% is busy all the time: it sets the frame rate whatever the GPU does."));
    }
    if (button(m, "Write the CPU details to the log")) {
        cpu_log(m);
        notify(m, "CPU details written to the log.");
    }
}

void debug_page(UiHost& host, Menu& m, gfx::Overlay& ov) {
    gfx::Renderer* r = ov.context().renderer;
    section("Frame times");
    {
        static float ft[300];
        const size_t n = frame_times_recent(ft, 300);
        float mx = 0, sum = 0;
        for (size_t i = 0; i < n; ++i) {
            mx = std::max(mx, ft[i]);
            sum += ft[i];
        }
        std::vector<float> sorted(ft, ft + n);
        std::sort(sorted.begin(), sorted.end());
        const float p99 = n ? sorted[std::min(n - 1, static_cast<size_t>(static_cast<double>(n) * 0.99))] : 0.f;
        const float avg = n ? sum / static_cast<float>(n) : 0.f;
        char overlay[128];
        std::snprintf(overlay, sizeof overlay, "avg %.2f ms (%.1f fps)  99%% %.1f ms  worst %.1f ms", avg, avg > 0 ? 1000.0 / avg : 0.0, p99, mx);
        const float top = std::max(34.f, std::ceil(mx / 8.33f) * 8.33f);
        ImGui::PlotLines("##ft", ft, static_cast<int>(n), 0, overlay, 0.f, top, ImVec2(-FLT_MIN, px(110)));
        ImGui::TextDisabled(tr("The last %d presented frames; the scale tops out at %.0f ms (16.7 ms = 60 fps, 33.3 ms = 30 fps)."), static_cast<int>(n),
                            static_cast<double>(top));
    }

    section("Where the frame goes (ms per presented frame, last half second)");
    sample_timings(m, r);
    if (ImGui::BeginTable("phases", 3, ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_BordersInnerV)) {
        ImGui::TableSetupColumn("Phase", ImGuiTableColumnFlags_WidthStretch, 0.62f);
        ImGui::TableSetupColumn("ms / frame", ImGuiTableColumnFlags_WidthStretch, 0.19f);
        ImGui::TableSetupColumn("share of the frame", ImGuiTableColumnFlags_WidthStretch, 0.19f);
        ImGui::TableHeadersRow();
        for (const PhaseRow& p : kPhases) {
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            if (p.depth) ImGui::Indent(px(18));
            ImGui::TextUnformatted(p.name);
            if (p.depth) ImGui::Unindent(px(18));
            ImGui::TableSetColumnIndex(1);
            ImGui::Text("%.2f", m.phase_ms[p.phase]);
            ImGui::TableSetColumnIndex(2);
            if (m.frame_ms_avg > 0) ImGui::Text(tr("%.0f%%"), 100.0 * m.phase_ms[p.phase] / m.frame_ms_avg);
        }
        ImGui::EndTable();
    }
    if (r) {
        const gfx::RendererStats rs = r->stats();
        ImGui::Text(tr("Frame %.2f ms on average. GPU, the present pass (output, scaling, this menu): %.2f ms (avg %.2f)."), m.frame_ms_avg,
                    static_cast<double>(rs.gpu_ms_last), static_cast<double>(rs.gpu_ms_avg));
        const VkExtent2D e = r->extent();
        ImGui::TextDisabled(tr("GPU %s; swapchain %u x %u, %u images, present mode %s; %llu frames, %llu swapchains"), ov.context().device->gpu().name.c_str(),
                            e.width, e.height, r->image_count(), gfx::present_mode_name(r->present_mode()),
                            static_cast<unsigned long long>(rs.frames), static_cast<unsigned long long>(rs.swapchain_creates));
    }
    if (const extras::LowLatency* ll = extras::lowlat(); ll && ll->stats().enabled) {
        const extras::LowLatency::Stats st = ll->stats();
        ImGui::TextDisabled(tr("%s: input to present %.2f ms, input to GPU end %.2f ms, sleep %.2f ms"), ll->backend_name(), st.input_to_present_ms,
                            st.input_to_gpu_ms, st.sleep_ms_avg);
    }
    if (const int left = gfx::shader_backlog(); left > 0) ImGui::TextColored(kOrange, tr("Preparing shaders: %d left"), left);
    if (button(m, "Write the last 30 s of frame times to the log")) {
        NXLOG_I(kTag, "frame times (F1 menu):\n%s", frame_times_summary(30.0).c_str());
        notify(m, "Frame time summary written to the log.");
    }

    cpu_group(m);

    section("Game clock");
    const ClockInfo ck = clock_info();
    if (ck.valid)
        ImGui::Text(tr("%.3fx real time over %d s (1.000 is right); target %d fps, display rate %d, step %.2f frames"), ck.rate, ck.window_s, ck.target,
                    ck.display, static_cast<double>(ck.step));
    else
        ImGui::TextDisabled("%s", tr("Not running yet (title or loading)."));
    ImGui::TextDisabled(tr("Hooks at start: fps60 %s, fps120 %s, smooth step %s"), ck.fps60 ? "on" : "off", ck.fps120 ? "on" : "off", ck.smooth ? "on" : "off");

    section("Ultrawide");
    const WideInfo wi = wide_info();
    if (!wi.active) {
        ImGui::TextDisabled("%s", tr("Not installed: the output is 16:9 or narrower, or [fefw] ultrawide = off."));
    } else {
        ImGui::Text(tr("Output %d x %d (%.4fx 16:9). Times each hook changed something:"), wi.out_w, wi.out_h, static_cast<double>(wi.k));
        for (int n = 0; n < WideInfo::kCounters; ++n) {
            ImGui::TextDisabled(tr("%s %llu"), wi.names[n] ? wi.names[n] : "?", static_cast<unsigned long long>(wi.counts[n]));
            if (n % 5 != 4 && n + 1 < WideInfo::kCounters) ImGui::SameLine(0, 18);
        }
    }

    section("Logging");
    if (begin_rows("log")) {
        const IniKey& clk = *ini_key("fefw", "clock_log");
        row(m, "Game clock log", When::Live, "A log line with the game clock's speed every this many seconds ([fefw] clock_log); 0 is off.");
        if (!env_locked(clk)) {
            int period = ck.period_s;
            if (islider(m, "##clk", &period, 0, 60, 5, period ? "every %d s" : "off")) {
                set_clock_log(period);
                ini_put(m, clk, std::to_string(period));
            }
        }
        const IniKey& lvl = *ini_key("log", "level");
        row(m, "Log level", When::Live, "The lowest level written to the log ([log] level).");
        if (!env_locked(lvl)) {
            int idx = static_cast<int>(log_level());
            if (combo(m, "##lvl", &idx, kLevelNames, 5)) {
                log_set_level(static_cast<LogLevel>(idx));
                ini_put(m, lvl, kLevelVals[idx]);
            }
        }
        constexpr const char* kOnOff[] = {"Off", "On"};
        constexpr const char* kOnOffVals[] = {"0", "1"};
        ini_combo_row(m, *ini_key("gfx", "log_fps"), "Frame rate log", "One line a second with the presented frame rate and the present pass's GPU time ([gfx] log_fps).",
                      kOnOff, kOnOffVals, 2);
        ini_combo_row(m, *ini_key("play", "log_status"), "Play status log", "One line a second with play mode's input state ([play] log_status).", kOnOff,
                      kOnOffVals, 2);
        constexpr const char* kSum[] = {"Off", "Every 5 s", "Every 10 s (default)", "Every 30 s", "Every 60 s"};
        constexpr const char* kSumVals[] = {"0", "5", "10", "30", "60"};
        ini_combo_row(m, *ini_key("diag", "hitch_summary_s"), "Frame summary log", "Frames, mean and 1% low fps, worst frame ([diag] hitch_summary_s).", kSum,
                      kSumVals, 5);
        row(m, "Low latency timings", When::Restart, "One line of Reflex / Anti-Lag timings a second ([latency] log_timings in controls.ini).");
        bool lt = m.edit.extras.latency.log_timings;
        if (check(m, "##lt", &lt)) {
            m.edit.extras.latency.log_timings = lt;
            apply(host, m);
        }
        pending_note(lt != m.boot.extras.latency.log_timings, m.boot.extras.latency.log_timings ? "on" : "off");
        end_rows();
    }
    ImGui::TextDisabled(tr("Log: %llu errors, %llu warnings so far"), static_cast<unsigned long long>(log_count(LogLevel::Error)),
                        static_cast<unsigned long long>(log_count(LogLevel::Warn)));
}

// ---- Overview ----------------------------------------------------------------------------------------------------------------------------
void overview_page(UiHost& host, Menu& m, const play::LiveStatus& live, gfx::Overlay& ov) {
    const nxrt::perf::Status ps = nxrt::perf::status();
    section("Live now");
    if (ImGui::BeginTable("##overview", 2, ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_BordersInnerV)) {
        ImGui::TableSetupColumn("##k", ImGuiTableColumnFlags_WidthStretch, 0.38f);
        ImGui::TableSetupColumn("##v", ImGuiTableColumnFlags_WidthStretch, 0.62f);
        auto kv = [&](const char* k, const char* fmt, auto... args) {
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            ImGui::TextDisabled("%s", tr(k));
            ImGui::TableSetColumnIndex(1);
            ImGui::Text(fmt, args...);
        };
        kv("Frame rate", "%.1f fps", live.fps);
        if (ps.loaded) kv("1% low / 0.1% low", "%.1f / %.1f fps", ps.low1_fps, ps.low01_fps);
        else kv("1% low / 0.1% low", "%s", tr("collecting..."));
        if (ps.loaded) kv("CPU / GPU frame", "%.2f / %.2f ms", ps.cpu_ms, ps.gpu_ms);
        kv("Output", "%d x %d, %s", live.width, live.height, live.present_mode);
        const gfx::GpuInfo& gpu = ov.context().device->gpu();
        kv("GPU", "%s", gpu.name.c_str());
        kv("Bound", "%s", ps.loaded ? tr(nxrt::perf::bottleneck_name(ps.bottleneck)) : tr("collecting..."));
        kv("Profile", "%s", ps.loaded ? tr(nxrt::perf::scene_name(ps.scene)) : tr("collecting..."));
        ImGui::EndTable();
    }

    section("Adaptive controller");
    perf_status_table(ps, false);

    section("Active systems");
    const auto state = [](bool on) { return on ? tr("on") : tr("off"); };
    ImGui::BulletText("%s: %s", tr("Background texture preparation"), state(config_get_bool("nvn", "tex_prep", true)));
    ImGui::BulletText("%s: %s", tr("Upload staging ring"), state(config_get_int("nvn", "staging_ring_mb", 256) > 0));
    ImGui::BulletText("%s: %s", tr("VRAM residency"), state(config_get_str("gfx", "residency", "auto") != "off"));
    ImGui::BulletText("%s: %s", tr("Pipeline prewarm"), state(config_get_bool("nvn", "prewarm", true)));
    ImGui::BulletText("%s: %s", tr("Pipeline library"), state(config_get_bool("nvn", "gpl", true)));
    ImGui::BulletText("%s: %s", tr("Lean draw replay"), state(config_get_bool("nvn", "lean_draws", true)));
    ImGui::BulletText("%s: %s", tr("Adaptive texture detail"), state(config_get_bool("perf", "adaptive_mip", false)));

    section("Shortcuts");
    if (ImGui::Button(tr("Performance settings"))) m.tab_request = kTabPerformance;
    ImGui::SameLine();
    if (ImGui::Button(tr("Diagnostics"))) m.tab_request = kTabDiagnostics;
    ImGui::SameLine();
    if (ImGui::Button(tr("System information"))) m.tab_request = kTabSystem;
    ImGui::TextDisabled("%s", tr("Every optimiser is also in the launcher. Configuration keys are documented in runtime/docs/CONFIG.md."));
    (void)host;
}

// ---- what waits for a restart -----------------------------------------------------------------------------------------------------------
std::string pending_list(Menu& m) {
    std::string s;
    auto add = [&](const char* what) { s += (s.empty() ? "" : ", ") + std::string(what); };
    for (const IniKey& k : kIni)
        if (ini_pending(m, k)) add(k.label);
    const play::Settings& e = m.edit;
    const play::Settings& b = m.boot;
    if (e.extras.hdr.mode != b.extras.hdr.mode) add("HDR output");
    if (e.extras.hdr.format != b.extras.hdr.format) add("HDR signal");
    if (e.extras.latency.mode != b.extras.latency.mode) add("low latency");
    if (e.extras.latency.log_timings != b.extras.latency.log_timings) add("latency log");
    if (e.audio.device != b.audio.device) add("audio device");
    if (e.audio.channels != b.audio.channels) add("speakers");
    if (std::fabs(e.display.npc_distance - npc_distance_applied()) > 1e-6) add("NPC limit");
    return s;
}

}  // namespace

// ---- the window -------------------------------------------------------------------------------------------------------------------------
void settings_menu(play::UiHost& host, gfx::Overlay& ov) {
    static bool i18n_once = [] { nxrt::gfx::menu_i18n_init(); return true; }();
    (void)i18n_once;
    Menu& m = menu();
    if (!m.loaded) {
        m.boot = host.settings();
        for (const IniKey& k : kIni) ini_boot(m, k);
        m.loaded = true;
    }

    const int frame = ImGui::GetFrameCount();
    const bool opened = frame != m.last_frame + 1;
    m.last_frame = frame;
    if (opened) {   // the gamepad cursor starts on the first row of the page shown, so A and the d-pad work at once
        m.focus_first = true;
        m.focus_tab = m.tab;
    }
    // The working copy follows the game, but not while the floating EQ panel or its warning owns the interaction: a custom slider's
    // active id can clear on the release frame before the panel has committed its last value.
    if (!ImGui::IsAnyItemActive() && !m.audio_ui.eq_open && !m.audio_ui.boost_warning) m.edit = host.settings();
    const play::LiveStatus live = host.status();
    StyleScope style;

    // B or Escape go back; with nothing open or held they close the menu
    const bool back = ImGui::IsKeyPressed(ImGuiKey_GamepadFaceRight, false) || ImGui::IsKeyPressed(ImGuiKey_Escape, false);
    if (back && !opened) {
        if (m.audio_ui.boost_warning) {
            // The modal handles B / Escape itself; the menu stays behind it.
        } else if (m.audio_ui.eq_open) {
            m.audio_ui.eq_open = false;   // B / Escape closes the floating panel first
        } else if (!m.busy_last) {
            ov.request_hide();
        }
    }
    // L / R switch tabs (not while a widget is held: L / R then tweak its speed)
    if (!ImGui::IsAnyItemActive() && !ImGui::IsPopupOpen("", ImGuiPopupFlags_AnyPopup)) {
        int step = ImGui::IsKeyPressed(ImGuiKey_GamepadR1, false) ? 1 : ImGui::IsKeyPressed(ImGuiKey_GamepadL1, false) ? -1 : 0;
        if (step) {
            m.tab_request = (m.tab + step + kTabCount) % kTabCount;
            m.focus_tab = m.tab_request;
            m.focus_first = true;
        }
    }

    const ImVec2 disp = ImGui::GetIO().DisplaySize;
    ImGui::GetBackgroundDrawList()->AddRectFilled(ImVec2(0, 0), disp, IM_COL32(0, 0, 0, 130));
    const float w = std::min(disp.x - px(32), std::max(px(760), std::min(px(1320), disp.x * 0.91f)));
    const float h = std::min(disp.y - px(32), std::max(px(500), std::min(px(920), disp.y * 0.90f)));
    ImGui::SetNextWindowPos(ImVec2(disp.x * 0.5f, disp.y * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
    ImGui::SetNextWindowSize(ImVec2(w, h), ImGuiCond_Always);
    if (opened) ImGui::SetNextWindowFocus();
    const ImGuiWindowFlags wf = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings;
    if (ImGui::Begin("##fefw_menu", nullptr, wf)) {
        draw_header(live);

        m.help.clear();
        const float help_h = ImGui::GetTextLineHeightWithSpacing() * 2.2f;
        const float bottom = help_h + ImGui::GetFrameHeightWithSpacing() + ImGui::GetStyle().ItemSpacing.y * 4 + px(8);
        if (ImGui::BeginTabBar("##tabs", ImGuiTabBarFlags_NoTabListScrollingButtons | ImGuiTabBarFlags_FittingPolicyShrink)) {
            for (int t = 0; t < kTabCount; ++t) {
                char label[48];
                std::snprintf(label, sizeof label, "  %s  ###tab%d", tr(kTabNames[t]), t);
                if (!ImGui::BeginTabItem(label, nullptr, m.tab_request == t ? ImGuiTabItemFlags_SetSelected : 0)) continue;
                m.tab = t;
                ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(px(14), px(12)));
                ImGui::BeginChild("##page", ImVec2(0, -bottom), ImGuiChildFlags_NavFlattened | ImGuiChildFlags_Borders);
                ImGui::PushItemWidth(-FLT_MIN);
                switch (t) {
                    case kTabOverview: overview_page(host, m, live, ov); break;
                    case kTabGraphics: graphics_page(host, m); break;
                    case kTabPerformance: performance_page(m); break;
                    case kTabUpscaling: upscaling_page(host, m); break;
                    case kTabPacing: display_pacing_page(host, m, live, ov); break;
                    case kTabAudio: audio_page(host, m); break;
                    case kTabMods: mods_page(); break;
                    case kTabCheats: cheats_page(); break;
                    case kTabAdvanced: advanced_page(host, m, live); break;
                    case kTabDiagnostics: debug_page(host, m, ov); break;
                    case kTabSystem: system_page(host, ov); break;
                }
                ImGui::PopItemWidth();
                ImGui::EndChild();
                ImGui::PopStyleVar();
                ImGui::EndTabItem();
            }
            m.tab_request = -1;
            ImGui::EndTabBar();
        }

        // The 200% warning is a modal owned by this window, so it is drawn before End; the floating EQ panel below is a window of
        // its own and is drawn after End. Both survive a tab switch.
        if (audio_ui::boost_warning(m.edit.audio, m.audio_ui)) {
            audio_ui::preview_live(m.edit.audio);
            apply(host, m);
        }

        // bottom: the row's description, the notice or what waits for a restart, Close
        ImGui::Spacing();
        ImGui::Separator();
        ImGui::Spacing();
        ImGui::PushTextWrapPos(0.f);
        if (!m.help.empty()) ImGui::TextUnformatted(tr(m.help.c_str()));
        else ImGui::TextDisabled("%s", tr("Changes apply at once and are saved. Rows marked restart apply when the game starts again."));
        ImGui::PopTextWrapPos();
        ImGui::SetCursorPosY(ImGui::GetWindowHeight() - ImGui::GetStyle().WindowPadding.y - ImGui::GetFrameHeight());
        const std::string waits = pending_list(m);
        if (!m.notice.empty() && ImGui::GetTime() < m.notice_until) {
            ImGui::AlignTextToFramePadding();
            ImGui::TextColored(m.notice_err ? kRed : kGreen, "%s", m.notice.c_str());
        } else if (!waits.empty()) {
            ImGui::AlignTextToFramePadding();
            ImGui::TextColored(kOrange, tr("Restart the game to apply: %s"), waits.c_str());
        } else {
            ImGui::AlignTextToFramePadding();
            ImGui::TextDisabled("%s", tr("Saved to fefw.ini and controls.ini"));
        }
        const char* close = tr("Close");
        const float bw = ImGui::CalcTextSize(close).x + ImGui::GetStyle().FramePadding.x * 6;
        // Quit game (#72): the same exit as the window's close button (settings saved, caches flushed, exit code 0). Two clicks, so a
        // slip on the way to Close does not end the session.
        static double quit_armed_until = 0;
        const bool quit_armed = ImGui::GetTime() < quit_armed_until;
        const char* quit_ask = tr("Click again to quit");
        const char* quit_idle = tr("Quit game");
        const float qw = std::max(ImGui::CalcTextSize(quit_ask).x, ImGui::CalcTextSize(quit_idle).x) + ImGui::GetStyle().FramePadding.x * 6;
        ImGui::SameLine(ImGui::GetWindowWidth() - ImGui::GetStyle().WindowPadding.x - bw - ImGui::GetStyle().ItemSpacing.x - qw);
        const std::string quit_label = std::string(quit_armed ? quit_ask : quit_idle) + "###fefw_quit";
        if (ImGui::Button(quit_label.c_str(), ImVec2(qw, 0))) {
            if (quit_armed) play::exit_process(0, "pass", "quit from the F1 menu");
            quit_armed_until = ImGui::GetTime() + 4.0;
        }
        ImGui::SameLine(ImGui::GetWindowWidth() - ImGui::GetStyle().WindowPadding.x - bw);
        ImGui::PushStyleColor(ImGuiCol_Button, kAccentDark);
        ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ui_theme::accent_hover);
        ImGui::PushStyleColor(ImGuiCol_ButtonActive, ui_theme::accent_deep);
        if (ImGui::Button(close, ImVec2(bw, 0))) ov.request_hide();
        ImGui::PopStyleColor(3);
    }
    ImGui::End();

    // The floating EQ panel is a window of its own, so it is drawn after the settings window's End rather than nested inside it.
    // It belongs to the whole menu, not the Audio tab, so it survives a tab switch.
    const audio_ui::Edit eq = audio_ui::enhancements_window(m.edit.audio, m.audio_ui);
    if (eq == audio_ui::Edit::Commit) {
        audio_ui::preview_live(m.edit.audio);
        apply(host, m);
    } else if (eq == audio_ui::Edit::Live) {
        audio_ui::preview_live(m.edit.audio);
    }
    m.busy_last = ImGui::IsAnyItemActive() || ImGui::IsPopupOpen("", ImGuiPopupFlags_AnyPopup) || m.audio_ui.eq_open ||
                  m.audio_ui.boost_warning;
    static const bool debug_nav = config_get_bool("menu", "debug_nav", false);   // [menu] debug_nav: log the gamepad cursor (test aid)
    if (debug_nav) {
        ImGuiContext& g = *GImGui;
        static ImGuiID last_nav = 1;
        static bool last_pop = false;
        const bool pop = ImGui::IsPopupOpen("", ImGuiPopupFlags_AnyPopup);
        if (g.NavId != last_nav || pop != last_pop || opened)
            NXLOG_I(kTag, "nav: id %08x window %s cursor %d active %08x popup %d focus_first %d tab %d", g.NavId, g.NavWindow ? g.NavWindow->Name : "-",
                    g.NavCursorVisible ? 1 : 0, g.ActiveId, pop ? 1 : 0, m.focus_first ? 1 : 0, m.tab);
        last_nav = g.NavId;
        last_pop = pop;
    }
}

}  // namespace nxrt::games::fefw
