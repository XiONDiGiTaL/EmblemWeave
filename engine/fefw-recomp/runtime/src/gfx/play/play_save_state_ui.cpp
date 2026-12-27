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

// Uploads a PNG/JPG from disk through the overlay's texture registry. Failed decodes are reported, never hidden.
bool load_thumb(Thumb& t, const std::string& path, int* w = nullptr, int* h = nullptr) {
    if (path.empty()) return false;
    const std::string stamp = file_stamp(path);
    if (t.tried && t.path == path && t.stamp == stamp) {
        if (!t.failed && w && h) {
            // Width/height are returned by the caller from the slot metadata; the texture is already ready.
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
    if (w) *w = static_cast<int>(iw);
    if (h) *h = static_cast<int>(ih);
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
    return true;
}

bool open_storage_folder(const std::string& path, std::string* err) {
    std::error_code ec;
    fs::create_directories(fs::u8path(path), ec);
    if (ec) {
        if (err) *err = ec.message();
        return false;
    }
    // file:// URL for the platform's file manager (Windows Explorer / xdg-open via SDL).
    std::string url = "file://";
    std::string p = path;
    std::replace(p.begin(), p.end(), '\\', '/');
    if (p.empty() || p[0] != '/') url += '/';   // drive-letter paths and relative paths
    url += p;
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
    if (ImGui::Button(btn.c_str(), ImVec2(px(210), 0))) {
        ss::begin_rebind(action);
        s.rebind_pending = true;
    }
    ImGui::TableSetColumnIndex(2);
    const std::string reset_id = "Reset##reset_" + action;
    const ss::Hotkey def = ss::get_hotkey(ss::default_settings(), action);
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
        if (!msg.empty()) set_status(s, msg, !ok);
    }
    refresh(s, false);
    const ss::Settings settings = ss::active_settings();
    const ss::Capabilities cap = ss::capabilities();

    ui_theme::MenuStyleScope style;
    const ImVec2 disp = ImGui::GetIO().DisplaySize;
    ImGui::GetBackgroundDrawList()->AddRectFilled(ImVec2(0, 0), disp, IM_COL32(0, 0, 0, 130));
    const float w = std::min(disp.x - px(32), std::max(px(780), std::min(px(1320), disp.x * 0.91f)));
    const float h = std::min(disp.y - px(32), std::max(px(520), std::min(px(920), disp.y * 0.90f)));
    ImGui::SetNextWindowPos(ImVec2(disp.x * 0.5f, disp.y * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
    ImGui::SetNextWindowSize(ImVec2(w, h), ImGuiCond_Always);
    const ImGuiWindowFlags wf = ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings;
    if (ImGui::Begin("##fefw_save_states", nullptr, wf)) {
        // Header: XiØN mark, title, close hint.
        ImGui::PushStyleColor(ImGuiCol_Text, ui_theme::ink);
        ImGui::TextUnformatted(gfx::tr("Save State Manager"));
        ImGui::PopStyleColor();
        ImGui::SameLine();
        ImGui::TextDisabled(gfx::tr("XiON interface  /  Fire Emblem: Fortune's Weave"));
        ImGui::SameLine(std::max(0.0f, ImGui::GetContentRegionAvail().x - px(250)));
        ImGui::TextDisabled("%s or B / Esc closes   F1 opens settings", ss::hotkey_text(settings.menu_key).c_str());
        ImGui::Separator();

        if (ImGui::IsKeyPressed(ImGuiKey_Escape, false) || ImGui::IsKeyPressed(ImGuiKey_GamepadFaceRight, false)) {
            if (s.rename_open) s.rename_open = false;
            else if (s.confirm_overwrite || s.confirm_delete || s.confirm_load) {
                s.confirm_overwrite = s.confirm_delete = s.confirm_load = false;
            } else if (!ss::rebind_active()) overlay.request_hide();
        }
        if (!ss::rebind_active() && !s.rename_open && !s.confirm_overwrite && !s.confirm_delete && !s.confirm_load) {
            if (ImGui::IsKeyPressed(ImGuiKey_GamepadDpadDown, false) || ImGui::IsKeyPressed(ImGuiKey_DownArrow, false))
                s.selected = std::min(static_cast<int>(s.slots.size()) - 1, s.selected + 1);
            if (ImGui::IsKeyPressed(ImGuiKey_GamepadDpadUp, false) || ImGui::IsKeyPressed(ImGuiKey_UpArrow, false))
                s.selected = std::max(0, s.selected - 1);
        }

        // Capability banner: honest, always visible until a real serializer/restorer exists.
        const ImVec4 banner = cap.capture && cap.restore ? ui_theme::ok : ui_theme::warn;
        ImGui::PushStyleColor(ImGuiCol_ChildBg, ImVec4(banner.x, banner.y, banner.z, 0.08f));
        ImGui::PushStyleColor(ImGuiCol_Border, ImVec4(banner.x, banner.y, banner.z, 0.40f));
        ImGui::BeginChild("##capability", ImVec2(0, px(74)), ImGuiChildFlags_Borders);
        ImGui::TextColored(banner, "%s", cap.capture && cap.restore ? gfx::tr("Save states: capture and restore available")
                                                                     : gfx::tr("Save states are not yet available in this runtime build"));
        if (!cap.capture) ImGui::TextWrapped("%s", cap.capture_blocker.c_str());
        if (!cap.restore) ImGui::TextWrapped("%s", cap.restore_blocker.c_str());
        ImGui::EndChild();
        ImGui::PopStyleColor(2);

        const float footer_h = ImGui::GetTextLineHeightWithSpacing() * 2.2f + px(8);
        const float body_h = std::max(px(220), ImGui::GetContentRegionAvail().y - footer_h);
        const float left_w = std::max(px(320), std::min(px(470), ImGui::GetContentRegionAvail().x * 0.42f));
        ImGui::BeginChild("##slots", ImVec2(left_w, body_h), ImGuiChildFlags_Borders);
        ImGui::SeparatorText(gfx::tr("Slots"));
        for (int i = 0; i < static_cast<int>(s.slots.size()); ++i) {
            const ss::SlotInfo& info = s.slots[static_cast<size_t>(i)];
            ImGui::PushID(i);
            const bool sel = s.selected == i;
            const ImVec2 row_min = ImGui::GetCursorScreenPos();
            const float row_h = px(62);
            if (ImGui::Selectable("##slotrow", sel, ImGuiSelectableFlags_None, ImVec2(0, row_h))) s.selected = i;
            // Thumbnail from the stored screenshot (missing/unreadable is shown as an explicit empty frame, never faked).
            const float tw = px(92), th = px(52);
            if (info.status != ss::Status::Empty && !info.screenshot_path.empty() && load_row_thumb(s.row_thumbs[i], info.screenshot_path)) {
                ImGui::SetCursorScreenPos(ImVec2(row_min.x + px(6), row_min.y + px(4)));
                ImGui::Image(static_cast<ImTextureID>(s.row_thumbs[i].tex), ImVec2(tw, th));
            } else {
                ImDrawList* dl = ImGui::GetWindowDrawList();
                const ImVec2 a(row_min.x + px(6), row_min.y + px(4));
                const ImVec2 b(a.x + tw, a.y + th);
                dl->AddRectFilled(a, b, ImGui::GetColorU32(ui_theme::field), px(4));
                dl->AddRect(a, b, ImGui::GetColorU32(ui_theme::line), px(4));
                const char* none = info.status == ss::Status::Empty ? "No capture" : "No preview";
                dl->AddText(ImVec2(a.x + px(6), a.y + th * 0.5f - px(7)), ImGui::GetColorU32(ui_theme::muted), none);
            }
            ImGui::SetCursorScreenPos(ImVec2(row_min.x + px(106), row_min.y + px(4)));
            ImGui::BeginGroup();
            ImGui::Text("Slot %d  %s", info.slot, info.name.c_str());
            ImGui::TextColored(tone_color(info.status), "%s", ss::status_text(info.status));
            const std::string sub = info.status == ss::Status::Empty ? "No capture yet"
                                    : human_time(info.saved_at) + (info.playtime_seconds > 0 ? "  |  " + human_playtime(info.playtime_seconds) : "");
            ImGui::TextDisabled("%s", sub.c_str());
            ImGui::EndGroup();
            ImGui::SetCursorScreenPos(ImVec2(row_min.x + left_w - px(112), row_min.y + px(20)));
            tag(ss::status_text(info.status), tone_color(info.status));
            ImGui::SetCursorScreenPos(ImVec2(row_min.x, row_min.y + row_h + px(4)));
            ImGui::PopID();
        }
        ImGui::EndChild();
        ImGui::SameLine();
        ImGui::BeginChild("##details", ImVec2(0, body_h), ImGuiChildFlags_Borders);
        if (!s.slots.empty()) {
            const int sel = std::clamp(s.selected, 0, static_cast<int>(s.slots.size()) - 1);
            const ss::SlotInfo& info = s.slots[static_cast<size_t>(sel)];
            ImGui::SeparatorText(gfx::tr("Selected slot"));
            ImGui::Text("Slot %d  -  %s", info.slot, info.name.c_str());
            ImGui::SameLine();
            tag(ss::status_text(info.status), tone_color(info.status));
            // Preview: the exact stored screenshot; a missing or unreadable file is reported, not hidden.
            const bool is_open = s.storage + "#slot" + std::to_string(sel) == s.storage_shown;
            if (!is_open) {
                s.storage_shown = s.storage + "#slot" + std::to_string(sel);
                s.preview = Thumb{};
                s.confirm_overwrite = s.confirm_delete = s.confirm_load = false;
                s.rename_open = false;
            }
            if (info.status != ss::Status::Empty) {
                const std::string preview_path = info.screenshot_path;
                const float avail_w = ImGui::GetContentRegionAvail().x;
                const float ph = std::min(px(230), avail_w * 9.0f / 16.0f);
                ImVec2 img_max(avail_w, ph);
                if (!preview_path.empty() && load_thumb(s.preview, preview_path)) {
                    ImGui::Image(static_cast<ImTextureID>(s.preview.tex), ImVec2(ph * 16.0f / 9.0f, ph));
                } else {
                    ImGui::PushStyleColor(ImGuiCol_ChildBg, ui_theme::field);
                    ImGui::BeginChild("##noshot", ImVec2(avail_w, ph), ImGuiChildFlags_Borders);
                    ImGui::TextColored(ui_theme::warn, "%s", gfx::tr("Screenshot unavailable"));
                    ImGui::TextWrapped("%s", preview_path.empty() || s.preview.failed
                                                  ? "The stored screenshot could not be read. The slot is not shown with a placeholder preview as if it were valid."
                                                  : "This slot has no screenshot yet.");
                    ImGui::EndChild();
                    ImGui::PopStyleColor();
                }
                ImGui::Spacing();
                if (ImGui::BeginTable("##meta", 2, ImGuiTableFlags_SizingStretchProp)) {
                    auto row = [](const char* k, const std::string& v) {
                        ImGui::TableNextRow();
                        ImGui::TableSetColumnIndex(0);
                        ImGui::TextDisabled("%s", k);
                        ImGui::TableSetColumnIndex(1);
                        ImGui::TextWrapped("%s", v.c_str());
                    };
                    row("Saved", human_time(info.saved_at));
                    row("Last loaded", human_time(info.last_loaded));
                    row("Playtime", human_playtime(info.playtime_seconds));
                    row("Chapter / scene", info.scene.empty() ? "-" : info.scene);
                    row("State size", human_size(info.state_bytes));
                    row("Screenshot", human_size(info.screenshot_bytes) + "  " + std::to_string(info.screenshot_w) + "x" + std::to_string(info.screenshot_h));
                    row("Checksum", info.checksum.empty() ? "-" : info.checksum);
                    row("Game build", info.game_build.empty() ? "-" : info.game_build);
                    row("Runtime", info.runtime_version.empty() ? "-" : info.runtime_version);
                    row("Mods", info.mod_fingerprint.empty() ? "-" : info.mod_fingerprint);
                    row("Storage", info.state_path);
                    if (!info.detail.empty()) row("Detail", info.detail);
                    ImGui::EndTable();
                }
                ImGui::Spacing();
                const bool full = info.status == ss::Status::Ok;
                // Loading is disabled until restore exists; even then it will require a structurally valid slot. No dead-end confirmation.
                ImGui::BeginDisabled(!full || !cap.restore);
                if (ImGui::Button(gfx::tr("Load State"))) s.confirm_load = true;
                ImGui::EndDisabled();
                if (ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled)) {
                    if (!full) ImGui::SetTooltip("%s", ss::status_text(info.status));
                    else if (!cap.restore) ImGui::SetTooltip("%s", cap.restore_blocker.c_str());
                }
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Overwrite"))) s.confirm_overwrite = true;
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Rename"))) {
                    s.rename_open = true;
                    std::snprintf(s.rename_buf, sizeof s.rename_buf, "%s", info.name.c_str());
                }
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Delete"))) s.confirm_delete = true;
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Copy info"))) copy_text(state_info_text(info));
            } else {
                ImGui::TextDisabled("This slot is empty.");
                ImGui::Spacing();
                ImGui::TextWrapped("Slot actions are disabled while capture and restore are unavailable. The storage layer, metadata, "
                                   "compatibility checks and manager are ready for the runtime serializer.");
                if (ImGui::Button(gfx::tr("Save State"))) save_state_action(s, info.slot);
            }

            // Confirmations.
            if (s.rename_open) {
                ImGui::Separator();
                ImGui::TextUnformatted("Rename slot");
                ImGui::SetNextItemWidth(px(280));
                const bool enter = ImGui::InputText("##rename", s.rename_buf, sizeof s.rename_buf, ImGuiInputTextFlags_EnterReturnsTrue);
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Apply")) || enter) {
                    do_rename(s, info.slot, s.rename_buf);
                    s.rename_open = false;
                }
                ImGui::SameLine();
                if (ImGui::Button(gfx::tr("Cancel"))) s.rename_open = false;
            }
            if (s.confirm_overwrite) {
                ImGui::Separator();
                ImGui::TextColored(ui_theme::warn, "Overwrite slot %d (%s)? The existing state is kept if the new capture fails.", info.slot, info.name.c_str());
                if (ImGui::Button(gfx::tr("Overwrite now"))) {
                    s.confirm_overwrite = false;
                    save_state_action(s, info.slot);
                }
                ImGui::SameLine();
                if (ImGui::Button("Cancel##ov")) s.confirm_overwrite = false;
            }
            if (s.confirm_delete) {
                ImGui::Separator();
                ImGui::TextColored(ui_theme::bad, "Delete slot %d (%s)? This removes its state and screenshot files.", info.slot, info.name.c_str());
                if (ImGui::Button(gfx::tr("Delete now"))) {
                    s.confirm_delete = false;
                    do_delete(s, info.slot);
                }
                ImGui::SameLine();
                if (ImGui::Button("Cancel##del")) s.confirm_delete = false;
            }
            if (s.confirm_load) {
                const ss::Capabilities c = ss::capabilities();
                ImGui::Separator();
                ImGui::TextColored(ui_theme::warn, "Load slot %d? Unsaved gameplay progress is discarded.", info.slot);
                ImGui::BeginDisabled(!c.restore);
                if (ImGui::Button(gfx::tr("Load now"))) {
                    s.confirm_load = false;
                    load_state_action(s, info.slot);
                }
                ImGui::EndDisabled();
                ImGui::SameLine();
                if (ImGui::Button("Cancel##load")) s.confirm_load = false;
                if (!c.restore) ImGui::TextWrapped("%s", c.restore_blocker.c_str());
            }
        }
        ImGui::EndChild();

        // Hotkeys configure section (scrollable small panel under the body). Shown as a collapsible header.
        ImGui::Spacing();
        if (ImGui::CollapsingHeader(gfx::tr("Hotkeys and storage"), ImGuiTreeNodeFlags_DefaultOpen)) {
            ImGui::BeginChild("##hotkeys", ImVec2(0, px(132)), ImGuiChildFlags_Borders);
            const std::string storage = ss::resolve_storage_dir();
            ImGui::Text("Storage: %s", storage.c_str());
            ImGui::SameLine();
            if (ImGui::SmallButton(gfx::tr("Refresh"))) refresh(s, true);
            ImGui::SameLine();
            if (ImGui::SmallButton(gfx::tr("Open folder"))) {
                std::string ferr;
                if (open_storage_folder(storage, &ferr)) set_status(s, "Storage folder opened", false);
                else set_status(s, "Could not open storage folder: " + ferr, true);
            }
            ImGui::SameLine();
            if (ImGui::SmallButton(gfx::tr("Reset hotkeys"))) {
                ss::Settings next = settings;
                ss::reset_hotkeys(&next);
                std::string err;
                if (ss::save_settings(next, &err)) set_status(s, "Hotkeys reset to defaults", false);
                else set_status(s, "Could not save hotkeys: " + err, true);
                s.settings_gen = ss::settings_generation();
            }
            ImGui::SameLine();
            bool confirm_load = settings.confirm_load;
            if (ImGui::Checkbox(gfx::tr("Confirm hotkey load"), &confirm_load)) {
                ss::Settings next = settings;
                next.confirm_load = confirm_load;
                std::string err;
                if (!ss::save_settings(next, &err)) set_status(s, "Could not save settings: " + err, true);
                s.settings_gen = ss::settings_generation();
            }
            if (ImGui::BeginTable("##bindings", 3, ImGuiTableFlags_SizingStretchProp | ImGuiTableFlags_ScrollY)) {
                ImGui::TableSetupColumn("Action", ImGuiTableColumnFlags_WidthStretch);
                ImGui::TableSetupColumn("Binding", ImGuiTableColumnFlags_WidthFixed, px(220));
                ImGui::TableSetupColumn("", ImGuiTableColumnFlags_WidthFixed, px(64));
                draw_rebind_row(s, gfx::tr("Open / close manager"), "manager", settings);
                for (int i = 1; i <= ss::kSlotCount; ++i) {
                    const std::string a = "save_" + std::to_string(i);
                    const std::string b = "load_" + std::to_string(i);
                    draw_rebind_row(s, ("Save slot " + std::to_string(i)).c_str(), a, settings);
                    draw_rebind_row(s, ("Load slot " + std::to_string(i)).c_str(), b, settings);
                }
                ImGui::EndTable();
            }
            ImGui::EndChild();
        }

        // Footer: status and navigation hints.
        if (!s.status.empty()) {
            if (s.status_error) ImGui::TextColored(ui_theme::warn, "%s", s.status.c_str());
            else ImGui::TextColored(ui_theme::ok, "%s", s.status.c_str());
        } else {
            ImGui::TextDisabled("Mouse, keyboard (Up/Down, Enter) or controller (d-pad, A/B): select and act. %s closes this manager.",
                                ss::hotkey_text(settings.menu_key).c_str());
        }
        ImGui::TextDisabled("Hotkeys: %s saves, %s loads slot 1 ... 5. Save/Load stay refused until the runtime can freeze and resume execution.",
                            ss::hotkey_text(settings.save[0]).c_str(), ss::hotkey_text(settings.load[0]).c_str());
    }
    ImGui::End();
}

}  // namespace nxrt::play
