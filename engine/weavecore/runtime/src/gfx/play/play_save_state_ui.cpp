// SPDX-License-Identifier: GPL-3.0-or-later
// Dedicated Save State Manager (nxrt/play_save_state_ui.h). It reuses the F1 theme tokens, the shared menu style scope and the
// overlay's own ImGui frame/controller navigation. It never presents an incomplete state as loadable: the runtime's
// capabilities() say whether capture/restore exist, and every Save/Load action explains the blocker instead of pretending.
#include "play_save_state_ui.h"

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <map>
#include <memory>
#include <string>
#include <vector>

#include <SDL3/SDL_clipboard.h>
#include <SDL3/SDL_misc.h>

#include "imgui.h"
#include "nxrt/gfx.h"
#include "nxrt/menu_i18n.h"
#include "nxrt/mod_notice.h"
#include "nxrt/overlay.h"
#include "nxrt/save_state.h"
#include "nxrt/ui_theme.h"

namespace nxrt::play {
namespace {

namespace ss = nxrt::save_state;
namespace fs = std::filesystem;

float px(float v) { return v * ImGui::GetFontSize() / 16.0f; }

struct Thumb {
    std::string path;
    std::string stamp;
    unsigned long long tex = 0;
    int w = 0, h = 0;                   // source pixel size, for aspect-correct drawing
    bool tried = false;
    bool failed = false;
};

struct UiState {
    std::vector<ss::SlotInfo> slots;
    std::string storage;
    std::string storage_shown;
    int selected = 0;
    uint64_t settings_gen = 0;
    bool refreshed = false;
    bool confirm_overwrite = false;
    bool confirm_delete = false;
    bool confirm_load = false;
    bool rename_open = false;
    char rename_buf[96] = {};
    std::string status;
    bool status_error = false;
    Thumb preview;                      // larger preview of the selected slot
    std::map<int, Thumb> row_thumbs;    // small list thumbnails, downsampled once per slot file stamp
    bool rebind_pending = false;
    bool hotkeys_open = false;          // "Hotkeys and storage" modal is up
    bool want_rename = false;
    bool want_overwrite = false;
    bool want_delete = false;
    bool want_load = false;
    bool want_hotkeys = false;
};

UiState& ui() {
    static UiState s;
    return s;
}

std::string file_stamp(const std::string& path) {
    std::error_code ec;
    const auto t = fs::last_write_time(fs::u8path(path), ec);
    if (ec) return {};
    return std::to_string(static_cast<long long>(t.time_since_epoch().count()));
}

void refresh(UiState& s, bool force) {
    // Scan only when opened/asked or after an action. Slots do not change while the manager is up, and full checksum validation
    // of a large state must not run again every frame on the presenting thread.
    if (!force && s.refreshed) return;
    const std::string next = ss::resolve_storage_dir();
    if (s.storage != next) {
        s.storage_shown.clear();
        s.preview = Thumb{};
        s.row_thumbs.clear();
    }
    s.storage = next;
    s.slots = ss::scan_slots(s.storage, ss::kSlotCount);
    if (s.selected < 0 || s.selected >= static_cast<int>(s.slots.size())) s.selected = 0;
    s.refreshed = true;
}

void set_status(UiState& s, const std::string& text, bool error) {
    s.status = text;
    s.status_error = error;
    if (!text.empty()) {
        nxrt::modnotice::post("save_state", error ? nxrt::modnotice::kLevelWarning : nxrt::modnotice::kLevelInfo, text.c_str());
    }
}

std::string human_time(const std::string& iso) {
    return iso.empty() ? "Never" : iso;
}

std::string human_playtime(double seconds) {
    if (seconds <= 0) return "-";
    const long total = static_cast<long>(seconds);
    char buf[48];
    std::snprintf(buf, sizeof buf, "%ld:%02ld:%02ld", total / 3600, (total / 60) % 60, total % 60);
    return buf;
}

std::string human_size(uint64_t bytes) {
    char buf[48];
    if (bytes >= 1024ull * 1024 * 1024) std::snprintf(buf, sizeof buf, "%.2f GiB", static_cast<double>(bytes) / (1024.0 * 1024 * 1024));
    else if (bytes >= 1024ull * 1024) std::snprintf(buf, sizeof buf, "%.2f MiB", static_cast<double>(bytes) / (1024.0 * 1024));
    else if (bytes >= 1024) std::snprintf(buf, sizeof buf, "%.1f KiB", static_cast<double>(bytes) / 1024.0);
    else std::snprintf(buf, sizeof buf, "%llu B", static_cast<unsigned long long>(bytes));
    return buf;
}

ImVec4 tone_color(ss::Status st) {
    switch (st) {
        case ss::Status::Ok: return ui_theme::ok;
        case ss::Status::Empty: return ui_theme::muted;
        case ss::Status::MissingScreenshot:
        case ss::Status::MissingMetadata:
        case ss::Status::Incomplete: return ui_theme::warn;
        case ss::Status::Corrupted:
        case ss::Status::Incompatible: return ui_theme::bad;
    }
    return ui_theme::muted;
}

void tag(const char* text, const ImVec4& color) {
    const ImVec2 pad(px(7), px(2));
    const ImVec2 ts = ImGui::CalcTextSize(text);
    const ImVec2 p = ImGui::GetCursorScreenPos();
    ImDrawList* dl = ImGui::GetWindowDrawList();
    dl->AddRectFilled(p, ImVec2(p.x + ts.x + pad.x * 2, p.y + ts.y + pad.y * 2), ImGui::GetColorU32(ImVec4(color.x, color.y, color.z, 0.14f)), px(6));
    dl->AddRect(p, ImVec2(p.x + ts.x + pad.x * 2, p.y + ts.y + pad.y * 2), ImGui::GetColorU32(ImVec4(color.x, color.y, color.z, 0.55f)), px(6));
    dl->AddText(ImVec2(p.x + pad.x, p.y + pad.y), ImGui::GetColorU32(color), text);
    ImGui::Dummy(ImVec2(ts.x + pad.x * 2, ts.y + pad.y * 2));
}

std::string one_line(std::string text) {
    for (char& c : text) {
        if (c == '\n' || c == '\r' || c == '\t') c = ' ';
    }
    return text;
}

// "Slot N" when the name is only the placeholder, otherwise "Slot N - Name" (the row list adds its own separator).
std::string slot_title(const ss::SlotInfo& info, bool dash = true) {
    const std::string plain = "Slot " + std::to_string(info.slot);
    const std::string name = one_line(info.name);
    if (name.empty() || name == plain) return plain;
    return plain + (dash ? "  -  " : "  ") + name;
}

// Cuts a single-line label at the last code point that fits, with "..." so it never runs into a border or neighbour column.
std::string ellipsis(const std::string& text, float max_w) {
    if (max_w <= 0.0f) return std::string();
    if (ImGui::CalcTextSize(text.c_str()).x <= max_w) return text;
    const std::string dots = "...";
    const float dots_w = ImGui::CalcTextSize(dots.c_str()).x;
    if (max_w <= dots_w) return dots;
    std::string out;
    for (size_t i = 0; i < text.size();) {
        const unsigned char c = static_cast<unsigned char>(text[i]);
        size_t len = c < 0x80 ? 1 : (c >> 5) == 0x6 ? 2 : (c >> 4) == 0xE ? 3 : 4;
        len = std::min(len, text.size() - i);
        if (ImGui::CalcTextSize((out + text.substr(i, len) + dots).c_str()).x > max_w) break;
        out.append(text, i, len);
        i += len;
    }
    return out + dots;
}

ImVec2 fit_size(int iw, int ih, float box_w, float box_h) {
    if (iw <= 0 || ih <= 0 || box_w <= 0.0f || box_h <= 0.0f) return ImVec2(0, 0);
    const float s = std::min(box_w / static_cast<float>(iw), box_h / static_cast<float>(ih));
    return ImVec2(static_cast<float>(iw) * s, static_cast<float>(ih) * s);
}

// Uploads a PNG/JPG from disk through the overlay's texture registry. Failed decodes are reported, never hidden.
bool load_thumb(Thumb& t, const std::string& path, int* w = nullptr, int* h = nullptr) {
    if (path.empty()) return false;
    const std::string stamp = file_stamp(path);
    if (t.tried && t.path == path && t.stamp == stamp) {
        if (!t.failed && w && h) {
            *w = t.w;
            *h = t.h;
        }
        return !t.failed && t.tex != 0;
    }
    t = Thumb{};
    t.path = path;
    t.stamp = stamp;
    t.tried = true;
    std::vector<uint8_t> rgba;
    uint32_t iw = 0, ih = 0;
    if (!gfx::load_png_rgba(path, &rgba, &iw, &ih)) {
        t.failed = true;
        return false;
    }
    t.tex = gfx::ui_image_rgba(rgba.data(), static_cast<int>(iw), static_cast<int>(ih));
    if (!t.tex) {
        t.failed = true;
        return false;
    }
    t.w = static_cast<int>(iw);
    t.h = static_cast<int>(ih);
    if (w) *w = t.w;
    if (h) *h = t.h;
    return true;
}

// Small slot-list thumbnail: decode screenshot.png once and downsample in software to ~192x108 before uploading.
bool load_row_thumb(Thumb& t, const std::string& path) {
    if (path.empty()) return false;
    const std::string stamp = file_stamp(path);
    if (t.tried && t.path == path && t.stamp == stamp) return !t.failed && t.tex != 0;
    t = Thumb{};
    t.path = path;
    t.stamp = stamp;
    t.tried = true;
    std::vector<uint8_t> rgba;
    uint32_t iw = 0, ih = 0;
    if (!gfx::load_png_rgba(path, &rgba, &iw, &ih) || iw == 0 || ih == 0) {
        t.failed = true;
        return false;
    }
    const uint32_t max_w = 192, max_h = 108;
    const double scale = std::min({1.0, static_cast<double>(max_w) / iw, static_cast<double>(max_h) / ih});
    const int tw = std::max(1, static_cast<int>(iw * scale + 0.5));
    const int th = std::max(1, static_cast<int>(ih * scale + 0.5));
    std::vector<uint8_t> small(static_cast<size_t>(tw) * th * 4);
    for (int y = 0; y < th; ++y) {
        const uint32_t sy = std::min<uint32_t>(ih - 1, static_cast<uint32_t>(static_cast<double>(y) * ih / th));
        for (int x = 0; x < tw; ++x) {
            const uint32_t sx = std::min<uint32_t>(iw - 1, static_cast<uint32_t>(static_cast<double>(x) * iw / tw));
            const size_t src = (static_cast<size_t>(sy) * iw + sx) * 4;
            const size_t dst = (static_cast<size_t>(y) * tw + x) * 4;
            std::memcpy(&small[dst], &rgba[src], 4);
        }
    }
    t.tex = gfx::ui_image_rgba(small.data(), tw, th);
    if (!t.tex) {
        t.failed = true;
        return false;
    }
    t.w = tw;
    t.h = th;
    return true;
}

bool open_storage_folder(const std::string& path, std::string* err) {
    std::error_code ec;
    fs::create_directories(fs::u8path(path), ec);
    if (ec) {
        if (err) *err = ec.message();
        return false;
    }
    // file:// URL for the platform's file manager (Windows Explorer / xdg-open via SDL). Percent-encode spaces, '#', '%', '?'
    // and non-ASCII bytes so folders such as "Save States #1" open correctly; keep '/' and the drive ':' intact.
    std::string url = "file://";
    std::string p = path;
    std::replace(p.begin(), p.end(), '\\', '/');
    if (p.empty() || p[0] != '/') url += '/';   // drive-letter paths and relative paths
    for (const unsigned char c : p) {
        const bool plain = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '_' || c == '.' ||
                          c == '~' || c == '/' || c == ':';
        if (plain) {
            url += static_cast<char>(c);
        } else {
            char enc[4];
            std::snprintf(enc, sizeof enc, "%%%02X", static_cast<unsigned>(c));
            url += enc;
        }
    }
    if (!SDL_OpenURL(url.c_str())) {
        if (err) *err = SDL_GetError();
        return false;
    }
    return true;
}

void copy_text(const std::string& text) {
    if (SDL_SetClipboardText(text.c_str())) nxrt::modnotice::post("save_state", nxrt::modnotice::kLevelInfo, "Save-state information copied");
    else nxrt::modnotice::post("save_state", nxrt::modnotice::kLevelWarning, "Could not copy save-state information");
}

std::string state_info_text(const ss::SlotInfo& i) {
    char buf[1024];
    std::snprintf(buf, sizeof buf,
                  "Slot %d: %s\nName: %s\nStatus: %s\nSaved: %s\nLast loaded: %s\nPlaytime: %s\nScene: %s\n"
                  "State size: %s\nScreenshot: %s (%dx%d)\nChecksum: %s\nGame build: %s\nRuntime: %s\nMods: %s\nStorage: %s\n%s",
                  i.slot, ss::status_text(i.status), i.name.c_str(), ss::status_text(i.status), human_time(i.saved_at).c_str(),
                  human_time(i.last_loaded).c_str(), human_playtime(i.playtime_seconds).c_str(), i.scene.empty() ? "-" : i.scene.c_str(),
                  human_size(i.state_bytes).c_str(), human_size(i.screenshot_bytes).c_str(), i.screenshot_w, i.screenshot_h, i.checksum.c_str(),
                  i.game_build.empty() ? "-" : i.game_build.c_str(), i.runtime_version.empty() ? "-" : i.runtime_version.c_str(),
                  i.mod_fingerprint.empty() ? "-" : i.mod_fingerprint.c_str(), i.state_path.c_str(), i.detail.c_str());
    return buf;
}

void do_delete(UiState& s, int slot) {
    std::string err;
    if (ss::delete_slot(s.storage, slot, &err)) set_status(s, "Slot " + std::to_string(slot) + " deleted", false);
    else set_status(s, "Could not delete slot " + std::to_string(slot) + ": " + err, true);
    refresh(s, true);
}

void do_rename(UiState& s, int slot, const char* name) {
    std::string err;
    if (ss::rename_slot(s.storage, slot, name ? name : "", &err)) set_status(s, "Slot " + std::to_string(slot) + " renamed", false);
    else set_status(s, "Could not rename slot " + std::to_string(slot) + ": " + err, true);
    refresh(s, true);
}

void save_state_action(UiState& s, int slot) {
    const ss::Capabilities cap = ss::capabilities();
    if (!cap.capture) {
        const std::string msg = "Save to slot " + std::to_string(slot) + " is not available: " + cap.capture_blocker;
        set_status(s, msg, true);
        return;
    }
    set_status(s, "Capture is enabled but no serializer is registered", true);
}

void load_state_action(UiState& s, int slot) {
    const ss::SlotInfo& info = s.slots[static_cast<size_t>(slot - 1)];
    const ss::Capabilities cap = ss::capabilities();
    if (info.status != ss::Status::Ok) {
        set_status(s, "Slot " + std::to_string(slot) + " cannot load: " + ss::status_text(info.status) +
                          (info.detail.empty() ? "" : " (" + info.detail + ")"), true);
        return;
    }
    if (!cap.restore) {
        set_status(s, "Load slot " + std::to_string(slot) + " is not available: " + cap.restore_blocker, true);
        return;
    }
    set_status(s, "Restore is enabled but no restorer is registered", true);
}

void draw_rebind_row(UiState& s, const char* label, const std::string& action, const ss::Settings& settings) {
    const ss::Hotkey k = ss::get_hotkey(settings, action);
    ImGui::TableNextRow();
    ImGui::TableSetColumnIndex(0);
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(label);
    ImGui::TableSetColumnIndex(1);
    const std::string text = ss::rebind_active() && ss::rebind_action() == action ? "Press a key (Esc cancels)..." : ss::hotkey_text(k);
    const std::string btn = text + "##rebind_" + action;
    if (ImGui::Button(btn.c_str(), ImVec2(px(240), 0))) {
        ss::begin_rebind(action);
        s.rebind_pending = true;
    }
    ImGui::TableSetColumnIndex(2);
    const std::string reset_id = "Reset##reset_" + action;
    const ss::Hotkey def = ss::get_hotkey(ss::default_settings(), action);
    ImGui::BeginDisabled(ss::rebind_active());
    if (ImGui::SmallButton(reset_id.c_str())) {
        ss::Settings next = settings;
        std::string err;
        if (ss::set_hotkey(&next, action, def, &err)) {
            std::string serr;
            if (ss::save_settings(next, &serr)) {
                s.settings_gen = ss::settings_generation();
                set_status(s, ss::action_label(action) + " reset to " + ss::hotkey_text(def), false);
            } else set_status(s, "Could not save hotkeys: " + serr, true);
            refresh(s, true);
        } else set_status(s, err, true);
    }
    ImGui::EndDisabled();
}

}  // namespace

void draw_save_state_menu(gfx::Overlay& overlay) {
    static const bool i18n_once = [] {
        gfx::menu_i18n_init();
        return true;
    }();
    (void)i18n_once;
    UiState& s = ui();
    if (s.settings_gen != ss::settings_generation()) {
        s.settings_gen = ss::settings_generation();
    }
    if (!ss::rebind_active() && s.rebind_pending) {
        s.rebind_pending = false;
        bool ok = false;
        std::string msg;
        ss::last_rebind_result(&ok, &msg);
        const bool cancelled = msg.find("cancel") != std::string::npos;
        if (!msg.empty()) set_status(s, msg, !ok && !cancelled);
    }
    refresh(s, false);
    const ss::Settings settings = ss::active_settings();
    const ss::Capabilities cap = ss::capabilities();

    ui_theme::MenuStyleScope style;
    const ImVec2 disp = ImGui::GetIO().DisplaySize;
    ImGui::GetBackgroundDrawList()->AddRectFilled(ImVec2(0, 0), disp, IM_COL32(0, 0, 0, 130));
    const float w = std::min(disp.x - px(24), std::max(px(780), std::min(px(1320), disp.x * 0.94f)));
    const float h = std::min(disp.y - px(16), std::max(px(520), std::min(px(920), disp.y * 0.97f)));
    ImGui::SetNextWindowPos(ImVec2(disp.x * 0.5f, disp.y * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
    ImGui::SetNextWindowSize(ImVec2(w, h), ImGuiCond_Always);
    const ImGuiWindowFlags wf = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings;
    if (ImGui::Begin("##fortunesweave_save_states", nullptr, wf)) {
        const bool dialog_open = s.rename_open || s.confirm_overwrite || s.confirm_delete || s.confirm_load || s.hotkeys_open;
        // Esc / B closes the top-most dialog first (each dialog handles its own Esc), then rebind capture, then the manager.
        if ((ImGui::IsKeyPressed(ImGuiKey_Escape, false) || ImGui::IsKeyPressed(ImGuiKey_GamepadFaceRight, false)) && !dialog_open && !ss::rebind_active()) {
            overlay.request_hide();
        }
        if (!dialog_open && !ss::rebind_active()) {
            if (ImGui::IsKeyPressed(ImGuiKey_GamepadDpadDown, false) || ImGui::IsKeyPressed(ImGuiKey_DownArrow, false))
                s.selected = std::min(static_cast<int>(s.slots.size()) - 1, s.selected + 1);
            if (ImGui::IsKeyPressed(ImGuiKey_GamepadDpadUp, false) || ImGui::IsKeyPressed(ImGuiKey_UpArrow, false))
                s.selected = std::max(0, s.selected - 1);
        }

        // Header: title, subtitle when it fits, right-aligned close hint (shortened on narrow windows instead of overlapping).
        const char* title = gfx::tr("Save State Manager");
        const char* subtitle = gfx::tr("XiON interface  /  Fire Emblem: Fortune's Weave");
        const std::string hotkey = ss::hotkey_text(settings.menu_key);
        const std::string hint_full = hotkey + " or B / Esc closes   F1 opens settings";
        const std::string hint_short = hotkey + " closes";
        const float header_start = ImGui::GetCursorPosX();
        const float header_right = ImGui::GetWindowWidth() - ImGui::GetStyle().WindowPadding.x;
        const float title_w = ImGui::CalcTextSize(title).x;
        const float sub_w = ImGui::CalcTextSize(subtitle).x;
        const float gap = ImGui::GetStyle().ItemSpacing.x;
        ImGui::PushStyleColor(ImGuiCol_Text, ui_theme::ink);
        ImGui::TextUnformatted(title);
        ImGui::PopStyleColor();
        const bool sub_fits = header_start + title_w + gap + sub_w <= header_right - px(8);
        float left_end = header_start + title_w;
        if (sub_fits) {
            ImGui::SameLine();
            ImGui::TextDisabled("%s", subtitle);
            left_end += gap + sub_w;
        }
        const float full_w = ImGui::CalcTextSize(hint_full.c_str()).x;
        const float short_w = ImGui::CalcTextSize(hint_short.c_str()).x;
        if (sub_fits && header_right - full_w > left_end + px(8)) {
            ImGui::SameLine(header_right - full_w);
            ImGui::TextDisabled("%s", hint_full.c_str());
        } else if (sub_fits && header_right - short_w > left_end + px(8)) {
            ImGui::SameLine(header_right - short_w);
            ImGui::TextDisabled("%s", hint_short.c_str());
        } else if (!sub_fits && header_right - full_w > left_end + px(8)) {
            ImGui::SameLine(header_right - full_w);
            ImGui::TextDisabled("%s", hint_full.c_str());
        } else if (!sub_fits && header_right - short_w > left_end + px(8)) {
            ImGui::SameLine(header_right - short_w);
            ImGui::TextDisabled("%s", hint_short.c_str());
        }
        ImGui::Separator();

        // Capability banner: honest, always visible until a real serializer/restorer exists. The height is computed before the child
        // is drawn so the first frame is already correct (AutoResizeY shifted the layout on the frame the manager opened).
        const ImVec4 banner = cap.capture && cap.restore ? ui_theme::ok : ui_theme::warn;
        float banner_h;
        {
            const ImGuiStyle& st = ImGui::GetStyle();
            const float wrap_w = std::max(px(160), ImGui::GetContentRegionAvail().x - st.WindowPadding.x * 2.0f - px(4));
            banner_h = ImGui::GetTextLineHeight() + st.WindowPadding.y * 2.0f + px(4);
            if (!cap.capture) banner_h += st.ItemSpacing.y + ImGui::CalcTextSize(cap.capture_blocker.c_str(), nullptr, false, wrap_w).y;
            if (!cap.restore) banner_h += st.ItemSpacing.y + ImGui::CalcTextSize(cap.restore_blocker.c_str(), nullptr, false, wrap_w).y;
        }
        ImGui::PushStyleColor(ImGuiCol_ChildBg, ImVec4(banner.x, banner.y, banner.z, 0.08f));
        ImGui::PushStyleColor(ImGuiCol_Border, ImVec4(banner.x, banner.y, banner.z, 0.40f));
        ImGui::BeginChild("##capability", ImVec2(0, banner_h), ImGuiChildFlags_Borders);
        ImGui::TextColored(banner, "%s", cap.capture && cap.restore ? gfx::tr("Save states: capture and restore available")
                                                                     : gfx::tr("Save states are not yet available in this runtime build"));
        if (!cap.capture) ImGui::TextWrapped("%s", cap.capture_blocker.c_str());
        if (!cap.restore) ImGui::TextWrapped("%s", cap.restore_blocker.c_str());
        ImGui::EndChild();
        ImGui::PopStyleColor(2);

        const float item_sp = ImGui::GetStyle().ItemSpacing.y;
        const float footer_h = ImGui::GetTextLineHeightWithSpacing() * 2.0f;
        const float toolbar_h = ImGui::GetFrameHeight() + item_sp;
        const float body_w = ImGui::GetContentRegionAvail().x;
        const float body_h = std::max(px(200), ImGui::GetContentRegionAvail().y - toolbar_h - footer_h);
        const float left_w = std::max(px(320), std::min(px(470), body_w * 0.40f));
        const float right_w = std::max(px(240), body_w - left_w - ImGui::GetStyle().ItemSpacing.x);
        ImGui::BeginChild("##slots", ImVec2(left_w, body_h), ImGuiChildFlags_Borders);
        ImGui::SeparatorText(gfx::tr("Slots"));
        const ImVec2 list_origin = ImGui::GetCursorScreenPos();
        const float list_w = ImGui::GetContentRegionAvail().x;
        const float row_h = px(58);
        for (int i = 0; i < static_cast<int>(s.slots.size()); ++i) {
            const ss::SlotInfo& info = s.slots[static_cast<size_t>(i)];
            ImGui::PushID(i);
            const bool sel = s.selected == i;
            const ImVec2 row_min(list_origin.x, list_origin.y + static_cast<float>(i) * (row_h + px(4)));
            ImGui::SetCursorScreenPos(row_min);
            if (ImGui::Selectable("##slotrow", sel, ImGuiSelectableFlags_None, ImVec2(0, row_h))) s.selected = i;
            // The row rectangle holds the fitted thumbnail (never stretched) and three text items, so ImGui logging and hit testing see them.
            ImDrawList* dl = ImGui::GetWindowDrawList();
            const float tw = px(88), th = px(50);
            const ImVec2 a(row_min.x + px(8), row_min.y + px(4));
            const ImVec2 b(a.x + tw, a.y + th);
            dl->AddRectFilled(a, b, ImGui::GetColorU32(ui_theme::field), px(4));
            if (info.status != ss::Status::Empty && !info.screenshot_path.empty() && load_row_thumb(s.row_thumbs[i], info.screenshot_path) && s.row_thumbs[i].w > 0 && s.row_thumbs[i].h > 0) {
                const ImVec2 sz = fit_size(s.row_thumbs[i].w, s.row_thumbs[i].h, tw, th);
                const ImVec2 p0(a.x + (tw - sz.x) * 0.5f, a.y + (th - sz.y) * 0.5f);
                dl->AddImage(static_cast<ImTextureID>(s.row_thumbs[i].tex), p0, ImVec2(p0.x + sz.x, p0.y + sz.y));
            } else {
                const char* none = info.status == ss::Status::Empty ? "No capture" : "No preview";
                const ImVec2 ts = ImGui::CalcTextSize(none);
                dl->AddText(ImVec2(a.x + (tw - ts.x) * 0.5f, a.y + (th - ts.y) * 0.5f), ImGui::GetColorU32(ui_theme::muted), none);
            }
            dl->AddRect(a, b, ImGui::GetColorU32(ui_theme::line), px(4));
            const float tx = row_min.x + px(106);
            const float text_w = std::max(px(60), row_min.x + list_w - tx - px(4));
            ImGui::SetCursorScreenPos(ImVec2(tx, row_min.y + px(2)));
            ImGui::PushStyleColor(ImGuiCol_Text, sel ? ui_theme::ink : ui_theme::body);
            ImGui::TextUnformatted(ellipsis(slot_title(info, false), text_w).c_str());
            ImGui::PopStyleColor();
            ImGui::SetCursorScreenPos(ImVec2(tx, row_min.y + px(20)));
            ImGui::TextColored(tone_color(info.status), "%s", ss::status_text(info.status));
            const std::string sub = info.status == ss::Status::Empty ? "No capture yet"
                                    : human_time(info.saved_at) + (info.playtime_seconds > 0 ? "  |  " + human_playtime(info.playtime_seconds) : "");
            ImGui::SetCursorScreenPos(ImVec2(tx, row_min.y + px(38)));
            ImGui::TextDisabled("%s", ellipsis(sub, text_w).c_str());
            ImGui::PopID();
        }
        // Extend the scrolling content to the bottom of the last row (also clears SetCursorScreenPos for ImGui's boundary check).
        ImGui::SetCursorScreenPos(ImVec2(list_origin.x, list_origin.y + static_cast<float>(s.slots.size()) * (row_h + px(4))));
        ImGui::Dummy(ImVec2(1, 1));
        ImGui::EndChild();
        ImGui::SameLine();
        ImGui::BeginChild("##details", ImVec2(right_w, body_h), ImGuiChildFlags_Borders);
        if (!s.slots.empty()) {
            const int sel = std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1);
            const ss::SlotInfo& info = s.slots[static_cast<size_t>(sel)];
            // A different slot starts with its own preview cache and no leftover confirmations.
            const std::string open_key = s.storage + "#slot" + std::to_string(sel);
            if (open_key != s.storage_shown) {
                s.storage_shown = open_key;
                s.preview = Thumb{};
                s.rename_open = s.confirm_overwrite = s.confirm_delete = s.confirm_load = false;
            }
            ImGui::SeparatorText(gfx::tr("Selected slot"));
            {
                const float tag_w = ImGui::CalcTextSize(ss::status_text(info.status)).x + px(18);
                const std::string title = ellipsis(slot_title(info), std::max(px(80), ImGui::GetContentRegionAvail().x - tag_w - px(12)));
                ImGui::PushStyleColor(ImGuiCol_Text, ui_theme::ink);
                ImGui::TextUnformatted(title.c_str());
                ImGui::PopStyleColor();
                ImGui::SameLine();
                tag(ss::status_text(info.status), tone_color(info.status));
            }
            if (info.status != ss::Status::Empty) {
                const float actions_h = ImGui::GetFrameHeight() + px(10);
                const float details_w = ImGui::GetContentRegionAvail().x;
                ImGui::BeginChild("##details_body", ImVec2(details_w, -actions_h), ImGuiChildFlags_None);
                const float avail_w = std::max(px(160), ImGui::GetContentRegionAvail().x);
                const float body_avail_h = ImGui::GetContentRegionAvail().y;
                const float meta_est = ImGui::GetTextLineHeightWithSpacing() * 5.2f + px(20) + (info.detail.empty() ? 0.0f : ImGui::GetTextLineHeightWithSpacing());
                const float max_ph = std::min(avail_w * 9.0f / 16.0f, px(360));
                float ph = body_avail_h - meta_est - px(8);
                ph = std::max(px(110), std::min(ph, max_ph));
                // Preview: the exact stored screenshot at its own aspect ratio; a missing or unreadable file is reported, not hidden.
                const bool shot_expected = info.status != ss::Status::MissingScreenshot && !info.screenshot_path.empty();
                if (shot_expected && load_thumb(s.preview, info.screenshot_path) && s.preview.w > 0 && s.preview.h > 0) {
                    const ImVec2 pos = ImGui::GetCursorScreenPos();
                    const ImVec2 sz = fit_size(s.preview.w, s.preview.h, avail_w, ph);
                    const ImVec2 a(pos.x + (avail_w - sz.x) * 0.5f, pos.y);
                    const ImVec2 b(a.x + sz.x, a.y + sz.y);
                    ImDrawList* dl = ImGui::GetWindowDrawList();
                    dl->AddImage(static_cast<ImTextureID>(s.preview.tex), a, b);
                    dl->AddRect(a, b, ImGui::GetColorU32(ui_theme::line_strong), px(4));
                    ImGui::Dummy(ImVec2(avail_w, sz.y));
                } else {
                    const float bh = std::min(ph, avail_w * 9.0f / 16.0f);
                    ImGui::PushStyleColor(ImGuiCol_ChildBg, ui_theme::field);
                    ImGui::BeginChild("##noshot", ImVec2(avail_w, bh), ImGuiChildFlags_Borders);
                    ImGui::TextColored(ui_theme::warn, "%s", gfx::tr("Screenshot unavailable"));
                    ImGui::PushTextWrapPos(0.0f);
                    ImGui::TextWrapped("%s", info.status == ss::Status::MissingScreenshot
                                                  ? "This slot has no screenshot yet."
                                                  : "The stored screenshot could not be read. The slot is not shown with a placeholder preview as if it were valid.");
                    ImGui::PopTextWrapPos();
                    ImGui::EndChild();
                    ImGui::PopStyleColor();
                }
                ImGui::Dummy(ImVec2(0, px(2)));
                // Compact two-pair metadata grid: the important fields stay visible at 720p without scrolling.
                ImGui::PushStyleVar(ImGuiStyleVar_CellPadding, ImVec2(ImGui::GetStyle().CellPadding.x, px(1)));
                if (ImGui::BeginTable("##meta", 4, ImGuiTableFlags_SizingStretchProp, ImVec2(avail_w, 0))) {
                    // Explicit stretch weights: with SizingStretchProp and no weight, ImGui derives them from the previous frame's
                    // measured content width, which is 0 on the first frame, so the value columns collapsed when the manager opened.
                    ImGui::TableSetupColumn("k1", ImGuiTableColumnFlags_WidthFixed, px(108));
                    ImGui::TableSetupColumn("v1", ImGuiTableColumnFlags_WidthStretch, 1.0f);
                    ImGui::TableSetupColumn("k2", ImGuiTableColumnFlags_WidthFixed, px(116));
                    ImGui::TableSetupColumn("v2", ImGuiTableColumnFlags_WidthStretch, 1.0f);
                    auto pair = [](const char* k1, const std::string& v1, const char* k2, const std::string& v2) {
                        ImGui::TableNextRow();
                        ImGui::TableSetColumnIndex(0);
                        ImGui::TextDisabled("%s", k1);
                        ImGui::TableSetColumnIndex(1);
                        ImGui::TextUnformatted(v1.c_str());
                        ImGui::TableSetColumnIndex(2);
                        ImGui::TextDisabled("%s", k2);
                        ImGui::TableSetColumnIndex(3);
                        ImGui::TextUnformatted(v2.c_str());
                    };
                    pair("Saved", human_time(info.saved_at), "Last loaded", human_time(info.last_loaded));
                    pair("Playtime", human_playtime(info.playtime_seconds), "Game build", info.game_build.empty() ? "-" : one_line(info.game_build));
                    pair("Chapter / scene", info.scene.empty() ? "-" : ellipsis(one_line(info.scene), px(150)), "Runtime", info.runtime_version.empty() ? "-" : info.runtime_version);
                    pair("State size", human_size(info.state_bytes), "Mods", info.mod_fingerprint.empty() ? "-" : ellipsis(one_line(info.mod_fingerprint), px(150)));
                    pair("Checksum", info.checksum.empty() ? "-" : info.checksum,
                         "Screenshot", human_size(info.screenshot_bytes) + "  " + std::to_string(info.screenshot_w) + "x" + std::to_string(info.screenshot_h));
                    ImGui::EndTable();
                }
                ImGui::PopStyleVar();
                // The full state file path is in "Copy info" and the storage folder is in the toolbar, so it does not take a row here.
                if (!info.detail.empty()) {
                    ImGui::PushTextWrapPos(0.0f);
                    ImGui::TextColored(tone_color(info.status), "Detail: %s", info.detail.c_str());
                    ImGui::PopTextWrapPos();
                }
                ImGui::EndChild();

                // Pinned action bar: never pushed below the fold by metadata or a small window.
                const bool full = info.status == ss::Status::Ok;
                ImGui::BeginDisabled(!full || !cap.restore);
                if (ImGui::Button(gfx::tr("Load State"))) s.want_load = true;
                ImGui::EndDisabled();
                if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled)) {
                    if (!full) ImGui::SetTooltip("%s", ss::status_text(info.status));
                    else if (!cap.restore) ImGui::SetTooltip("%s", cap.restore_blocker.c_str());
                }
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Overwrite"))) s.want_overwrite = true;
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Rename"))) {
                    s.want_rename = true;
                    std::snprintf(s.rename_buf, sizeof s.rename_buf, "%s", info.name.c_str());
                }
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Delete"))) s.want_delete = true;
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Copy info"))) copy_text(state_info_text(info));
            } else {
                ImGui::TextDisabled("%s", gfx::tr("This slot is empty."));
                ImGui::Spacing();
                ImGui::PushTextWrapPos(0.0f);
                ImGui::TextWrapped("%s", "Slot actions are disabled while capture and restore are unavailable. The storage layer, metadata, compatibility checks and manager are ready for the runtime serializer.");
                ImGui::PopTextWrapPos();
                const float actions_h = ImGui::GetFrameHeight() + px(10);
                ImGui::SetCursorPosY(ImGui::GetCursorPosY() + std::max(0.0f, ImGui::GetContentRegionAvail().y - actions_h));
                if (ImGui::Button(gfx::tr("Save State"))) save_state_action(s, info.slot);
            }
        }
        ImGui::EndChild();

        // Bottom toolbar: storage path and management actions stay on screen at every window height.
        ImGui::Spacing();
        const std::string storage = ss::resolve_storage_dir();
        const char* b_refresh = gfx::tr("Refresh");
        const char* b_open = gfx::tr("Open folder");
        const char* b_hotkeys = gfx::tr("Hotkeys and storage");
        {
            const ImGuiStyle& st = ImGui::GetStyle();
            const float btn_w = ImGui::CalcTextSize(b_refresh).x + st.FramePadding.x * 2.0f + ImGui::CalcTextSize(b_open).x + st.FramePadding.x * 2.0f +
                                ImGui::CalcTextSize(b_hotkeys).x + st.FramePadding.x * 2.0f + st.ItemSpacing.x * 3.0f;
            const float path_w = std::max(px(100), ImGui::GetContentRegionAvail().x - btn_w - px(8));
            const std::string full = "Storage: " + storage;
            const std::string shown = ellipsis(full, path_w);
            ImGui::AlignTextToFramePadding();
            ImGui::TextUnformatted(shown.c_str());
            if (ImGui::IsItemHovered() && shown != full) ImGui::SetTooltip("%s", storage.c_str());
        }
        ImGui::SameLine();
        if (ImGui::Button(b_refresh)) {
            refresh(s, true);
            set_status(s, "Slots refreshed", false);
        }
        ImGui::SameLine();
        if (ImGui::Button(b_open)) {
            std::string ferr;
            if (open_storage_folder(storage, &ferr)) set_status(s, "Storage folder opened", false);
            else set_status(s, "Could not open storage folder: " + ferr, true);
        }
        ImGui::SameLine();
        if (ImGui::Button(b_hotkeys)) s.want_hotkeys = true;

        // Footer: status (one line, full text on hover) and the permanent capability reminder.
        if (!s.status.empty()) {
            const std::string shown = ellipsis(one_line(s.status), ImGui::GetContentRegionAvail().x);
            ImGui::TextColored(s.status_error ? ui_theme::bad : ui_theme::ok, "%s", shown.c_str());
            if (ImGui::IsItemHovered() && shown != s.status) ImGui::SetTooltip("%s", s.status.c_str());
        } else {
            const std::string hint = std::string("Mouse, keyboard (Up/Down) or controller (d-pad): select a slot. ") + ss::hotkey_text(settings.menu_key) + " closes.";
            ImGui::TextDisabled("%s", ellipsis(hint, ImGui::GetContentRegionAvail().x).c_str());
        }
        {
            const std::string hint = std::string("Hotkeys: ") + ss::hotkey_text(settings.save[0]) + " saves, " + ss::hotkey_text(settings.load[0]) +
                                     " loads slot 1 ... 5. Save/Load stay refused until the runtime can freeze and resume execution.";
            ImGui::TextDisabled("%s", ellipsis(hint, ImGui::GetContentRegionAvail().x).c_str());
        }

        // Dialogs are opened at manager-window scope so their IDs match BeginPopupModal below.
        if (s.want_rename) {
            s.want_rename = false;
            s.rename_open = true;
            ImGui::OpenPopup("Rename slot");
        }
        if (s.want_overwrite) {
            s.want_overwrite = false;
            s.confirm_overwrite = true;
            ImGui::OpenPopup("Overwrite slot");
        }
        if (s.want_delete) {
            s.want_delete = false;
            s.confirm_delete = true;
            ImGui::OpenPopup("Delete slot");
        }
        if (s.want_load) {
            s.want_load = false;
            s.confirm_load = true;
            ImGui::OpenPopup("Load state");
        }
        if (s.want_hotkeys) {
            s.want_hotkeys = false;
            s.hotkeys_open = true;
            ImGui::OpenPopup(b_hotkeys);
        }
        const bool esc_pressed = ImGui::IsKeyPressed(ImGuiKey_Escape, false) || ImGui::IsKeyPressed(ImGuiKey_GamepadFaceRight, false);
        const ImGuiWindowFlags modal_flags = ImGuiWindowFlags_AlwaysAutoResize | ImGuiWindowFlags_NoSavedSettings;
        // Center every dialog on the display; without this ImGui opens modals at the mouse position where they can overflow the window edge.
        const ImVec2 modal_center(disp.x * 0.5f, disp.y * 0.5f);
        auto center_modal = [&]() { ImGui::SetNextWindowPos(modal_center, ImGuiCond_Always, ImVec2(0.5f, 0.5f)); };

        if (s.rename_open) {
            center_modal();
            if (ImGui::BeginPopupModal("Rename slot", nullptr, modal_flags)) {
                if (esc_pressed) {
                    s.rename_open = false;
                    ImGui::CloseCurrentPopup();
                } else if (!s.slots.empty()) {
                    const int slot = s.slots[static_cast<size_t>(std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1))].slot;
                    ImGui::Text("Slot %d", slot);
                    if (ImGui::IsWindowAppearing()) ImGui::SetKeyboardFocusHere();
                    ImGui::SetNextItemWidth(px(320));
                    const bool enter = ImGui::InputText("##rename", s.rename_buf, sizeof s.rename_buf, ImGuiInputTextFlags_EnterReturnsTrue);
                    if (ImGui::Button(gfx::tr("Apply")) || enter) {
                        do_rename(s, slot, s.rename_buf);
                        s.rename_open = false;
                        ImGui::CloseCurrentPopup();
                    }
                    ImGui::SameLine();
                    if (ImGui::Button(gfx::tr("Cancel"))) {
                        s.rename_open = false;
                        ImGui::CloseCurrentPopup();
                    }
                }
                ImGui::EndPopup();
            } else {
                s.rename_open = false;
            }
        }
        if (s.confirm_overwrite) {
            center_modal();
            if (ImGui::BeginPopupModal("Overwrite slot", nullptr, modal_flags)) {
                if (esc_pressed) {
                    s.confirm_overwrite = false;
                    ImGui::CloseCurrentPopup();
                } else if (!s.slots.empty()) {
                    const ss::SlotInfo& cur = s.slots[static_cast<size_t>(std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1))];
                    const int slot = cur.slot;
                    const std::string name = cur.name;
                    ImGui::PushTextWrapPos(px(440));
                    ImGui::TextColored(ui_theme::warn, "Overwrite slot %d (%s)? The existing state is kept if the new capture fails.", slot, name.c_str());
                    ImGui::PopTextWrapPos();
                    if (ImGui::Button(gfx::tr("Overwrite now"))) {
                        s.confirm_overwrite = false;
                        ImGui::CloseCurrentPopup();
                        save_state_action(s, slot);
                    }
                    ImGui::SameLine();
                    if (ImGui::Button("Cancel##ov")) {
                        s.confirm_overwrite = false;
                        ImGui::CloseCurrentPopup();
                    }
                }
                ImGui::EndPopup();
            } else {
                s.confirm_overwrite = false;
            }
        }
        if (s.confirm_delete) {
            center_modal();
            if (ImGui::BeginPopupModal("Delete slot", nullptr, modal_flags)) {
                if (esc_pressed) {
                    s.confirm_delete = false;
                    ImGui::CloseCurrentPopup();
                } else if (!s.slots.empty()) {
                    const ss::SlotInfo& cur = s.slots[static_cast<size_t>(std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1))];
                    const int slot = cur.slot;
                    const std::string name = cur.name;
                    ImGui::PushTextWrapPos(px(440));
                    ImGui::TextColored(ui_theme::bad, "Delete slot %d (%s)? This removes its state and screenshot files.", slot, name.c_str());
                    ImGui::PopTextWrapPos();
                    if (ImGui::Button(gfx::tr("Delete now"))) {
                        s.confirm_delete = false;
                        ImGui::CloseCurrentPopup();
                        do_delete(s, slot);
                    }
                    ImGui::SameLine();
                    if (ImGui::Button("Cancel##del")) {
                        s.confirm_delete = false;
                        ImGui::CloseCurrentPopup();
                    }
                }
                ImGui::EndPopup();
            } else {
                s.confirm_delete = false;
            }
        }
        if (s.confirm_load) {
            const ss::Capabilities c = ss::capabilities();
            center_modal();
            if (ImGui::BeginPopupModal("Load state", nullptr, modal_flags)) {
                if (esc_pressed) {
                    s.confirm_load = false;
                    ImGui::CloseCurrentPopup();
                } else if (!s.slots.empty()) {
                    const int slot = s.slots[static_cast<size_t>(std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1))].slot;
                    ImGui::TextColored(ui_theme::warn, "Load slot %d? Unsaved gameplay progress is discarded.", slot);
                    ImGui::BeginDisabled(!c.restore);
                    if (ImGui::Button(gfx::tr("Load now"))) {
                        s.confirm_load = false;
                        ImGui::CloseCurrentPopup();
                        load_state_action(s, slot);
                    }
                    ImGui::EndDisabled();
                    ImGui::SameLine();
                    if (ImGui::Button("Cancel##load")) {
                        s.confirm_load = false;
                        ImGui::CloseCurrentPopup();
                    }
                    if (!c.restore) {
                        ImGui::PushTextWrapPos(px(440));
                        ImGui::TextWrapped("%s", c.restore_blocker.c_str());
                        ImGui::PopTextWrapPos();
                    }
                }
                ImGui::EndPopup();
            } else {
                s.confirm_load = false;
            }
        }
        if (s.hotkeys_open) {
            center_modal();
            auto close_hotkeys_dialog = [&]() {
                // Never leave a key capture armed after the dialog closes; the next key would be bound with no visible prompt.
                if (ss::rebind_active()) {
                    ss::cancel_rebind();
                    s.rebind_pending = false;
                }
                s.hotkeys_open = false;
                ImGui::CloseCurrentPopup();
            };
            if (ImGui::BeginPopupModal(b_hotkeys, nullptr, modal_flags)) {
                if (esc_pressed) {
                    close_hotkeys_dialog();
                } else {
                    ImGui::Dummy(ImVec2(px(600), px(1)));
                    const std::string full = "Storage: " + storage;
                    ImGui::TextDisabled("%s", ellipsis(full, px(600)).c_str());
                    if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s", storage.c_str());
                    bool confirm_load = settings.confirm_load;
                    ImGui::BeginDisabled(ss::rebind_active());
                    if (ImGui::Checkbox(gfx::tr("Confirm hotkey load"), &confirm_load)) {
                        ss::Settings next = settings;
                        next.confirm_load = confirm_load;
                        std::string err;
                        if (!ss::save_settings(next, &err)) set_status(s, "Could not save settings: " + err, true);
                        s.settings_gen = ss::settings_generation();
                    }
                    ImGui::EndDisabled();
                    // Compact rows and a height that holds all bindings, so the hotkey dialog never hides rows behind a scrollbar.
                    const int bind_rows = 1 + ss::kSlotCount * 2;
                    const float bind_table_h = (ImGui::GetFrameHeight() + px(4)) * static_cast<float>(bind_rows) + px(8);
                    ImGui::PushStyleVar(ImGuiStyleVar_CellPadding, ImVec2(ImGui::GetStyle().CellPadding.x, px(2)));
                    if (ImGui::BeginTable("##bindings", 3, ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_ScrollY, ImVec2(px(600), bind_table_h))) {
                        ImGui::TableSetupColumn("Action", ImGuiTableColumnFlags_WidthStretch, 1.0f);
                        ImGui::TableSetupColumn("Binding", ImGuiTableColumnFlags_WidthFixed, px(250));
                        ImGui::TableSetupColumn("", ImGuiTableColumnFlags_WidthFixed, px(72));
                        draw_rebind_row(s, gfx::tr("Open / close manager"), "manager", settings);
                        for (int i = 1; i <= ss::kSlotCount; ++i) {
                            const std::string a = "save_" + std::to_string(i);
                            const std::string b = "load_" + std::to_string(i);
                            draw_rebind_row(s, ("Save slot " + std::to_string(i)).c_str(), a, settings);
                            draw_rebind_row(s, ("Load slot " + std::to_string(i)).c_str(), b, settings);
                        }
                        ImGui::EndTable();
                    }
                    ImGui::PopStyleVar();
                    if (!s.status.empty()) {
                        ImGui::PushTextWrapPos(px(600));
                        ImGui::TextColored(s.status_error ? ui_theme::bad : ui_theme::ok, "%s", s.status.c_str());
                        ImGui::PopTextWrapPos();
                    }
                    if (ImGui::Button(gfx::tr("Reset hotkeys"))) {
                        if (ss::rebind_active()) {
                            ss::cancel_rebind();
                            s.rebind_pending = false;
                        }
                        ss::Settings next = settings;
                        ss::reset_hotkeys(&next);
                        std::string err;
                        if (ss::save_settings(next, &err)) set_status(s, "Hotkeys reset to defaults", false);
                        else set_status(s, "Could not save hotkeys: " + err, true);
                        s.settings_gen = ss::settings_generation();
                        refresh(s, true);
                    }
                    ImGui::SameLine();
                    if (ImGui::Button(gfx::tr("Close"))) close_hotkeys_dialog();
                }
                ImGui::EndPopup();
            } else {
                if (ss::rebind_active()) {
                    ss::cancel_rebind();
                    s.rebind_pending = false;
                }
                s.hotkeys_open = false;
            }
        }
    }
    ImGui::End();
}

}  // namespace nxrt::play
