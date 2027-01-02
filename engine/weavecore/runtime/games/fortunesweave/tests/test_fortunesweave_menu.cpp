// SPDX-License-Identifier: GPL-3.0-or-later
// The F1 menu on a gamepad: R and L walk through every tab and back. A tab's first control takes the cursor without being activated:
// an activated slider is a text box, and while a control is active L / R do not switch tabs.
#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <set>
#include <string>

#include "fortunesweave_game.h"
#include "gfx/gfx_test_util.h"
#include "extras/temporal.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "nxrt/config.h"
#include "nxrt/input_source.h"
#include "nxrt/overlay.h"
#include "play/play_audio_ui.h"
#include "play/play_ui.h"
#include "nxrt/game_identity.h"
#include "nxrt/menu_i18n.h"
#include "test_framework.h"

NXTEST_GROUP(fortunesweave_menu)

using namespace gfxtest;

namespace {

namespace play = nxrt::play;
namespace hid = nxrt::hid;

// One ImGui context without a backend, for drawing the shared audio panel directly.
struct Headless {
    Headless() {
        IMGUI_CHECKVERSION();
        ImGui::CreateContext();
        ImGuiIO& io = ImGui::GetIO();
        io.DisplaySize = ImVec2(1280, 720);
        io.DeltaTime = 1.0f / 60.0f;
        io.IniFilename = nullptr;
        io.LogFilename = nullptr;
        unsigned char* px = nullptr;
        int w = 0, h = 0;
        io.Fonts->GetTexDataAsRGBA32(&px, &w, &h);
    }
    ~Headless() { ImGui::DestroyContext(); }
};

class FakeHost final : public play::UiHost {
public:
    play::Settings settings_ = play::default_settings();
    play::Settings settings() const override { return settings_; }
    play::Settings factory() const override { return play::default_settings(); }
    void apply(const play::Settings& s) override { settings_ = s; }
    play::LiveStatus status() const override { return {}; }
    std::string settings_path() const override { return "test_settings.ini"; }
    void begin_capture() override {}
    bool capturing() const override { return false; }
    bool capture_result(play::InputId*) override { return false; }
    void cancel_capture() override {}
};

}  // namespace

NXTEST(audio_eq_off_sentence_and_slider_readouts_are_exact) {
    Headless ui;
    play::Settings settings = play::default_settings();
    settings.audio.volume = 1.55;
    settings.audio.eq_enabled = false;
    settings.audio.eq_preamp = 0.0;
    for (double& db : settings.audio.eq_bands) db = 0.0;
    settings.audio.eq_bands[0] = -3.5;
    play::audio_ui::State state;
    state.eq_open = true;

    std::string log;
    for (int i = 0; i < 3; ++i) {
        ImGui::NewFrame();
        ImGui::Begin("Controls");
        if (i == 2) ImGui::LogToBuffer();
        play::audio_ui::enhancements_window(settings.audio, state);
        if (i == 2) {
            const ImGuiContext* ctx = ImGui::GetCurrentContext();
            if (ctx->LogBuffer.c_str()) log.assign(ctx->LogBuffer.c_str(), ctx->LogBuffer.size());
            ImGui::LogFinish();   // clears the context buffer: copy before this
        }
        ImGui::End();
        ImGui::Render();
    }

    const std::string sentence = "The equalizer is off: turn it on to change the presets, bands and preamp.";
    CHECK_MSG(log.find(sentence) != std::string::npos, "missing exact equalizer-off sentence; log was:\n" + log);
    CHECK_MSG(log.find("155%") != std::string::npos, "missing the master-volume slider readout; log was:\n" + log);
    CHECK_MSG(log.find("-3.5") != std::string::npos, "missing the first band slider readout; log was:\n" + log);
}

// The Audio page's own volume row prints its value beside the track as plain text, so the menu log captures it. Walk the real menu to
// the Audio tab at a known volume and read that text: the page itself has to show the gain in the player's units, not only the shared
// enhancement panel below it.
NXTEST(audio_page_volume_readout_is_exact) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();

    FakeHost host;
    host.settings_.audio.volume = 1.55;   // 155%: the readout has to print the setting in the units the player reads
    Overlay& o = *overlay;
    std::string tab;      // the open tab's label, as the last frame drew it
    std::string log;
    bool capture = false;  // the next frame is the Audio page: log it
    bool captured = false;
    o.set_menu([&] {
        const bool logging = capture && !captured;
        if (logging) {   // ImGui starts a log only while a window is current; the menu opens its own windows after this
            ImGui::Begin("##audio_readout_log", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings);
            ImGui::LogToBuffer();
        }
        nxrt::games::fortunesweave::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu"))
            if (ImGuiTabBar* bar = ImGui::TabBarFindByID(w->GetID("##tabs")))
                for (int i = 0; i < bar->Tabs.Size; ++i)
                    if (bar->Tabs[i].ID == bar->SelectedTabId) tab = ImGui::TabBarGetTabName(bar, &bar->Tabs[i]);
        if (logging) {
            const ImGuiContext* ctx = ImGui::GetCurrentContext();
            if (ctx->LogBuffer.c_str()) log.assign(ctx->LogBuffer.c_str(), ctx->LogBuffer.size());
            ImGui::LogFinish();   // clears the context buffer: copy before this
            ImGui::End();
            captured = true;
        }
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    const auto press = [&](hid::NpadButtonBit b) {
        o.set_menu_pad(hid::btn(b), 0, 0);
        frames(2);
        o.set_menu_pad(0, 0, 0);
        frames(6);
    };

    o.set_visible(true);
    o.set_menu_pad(0, 0, 0);
    frames(6);
    REQUIRE(!tab.empty());
    for (int step = 0; step < 20 && tab.find("Audio") == std::string::npos; ++step) press(hid::kBtnR);
    REQUIRE(tab.find("Audio") != std::string::npos);

    capture = true;
    frames(2);
    CHECK_MSG(captured, "the menu never drew the Audio page while the log was on");
    // The track's own text is logged in { }: the number after it is the readout column beside the track, the one the player reads.
    CHECK_MSG(log.find("} 155%") != std::string::npos, "missing the Audio page's volume readout; log was:\n" + log);
}

NXTEST(l_and_r_walk_every_tab) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();

    FakeHost host;
    std::string tab;        // the open tab's label, as the last frame drew it
    bool active = false;    // a control is active (held, or being typed into)
    Overlay& o = *overlay;
    o.set_menu([&] {
        nxrt::games::fortunesweave::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu"))
            if (ImGuiTabBar* bar = ImGui::TabBarFindByID(w->GetID("##tabs")))
                for (int i = 0; i < bar->Tabs.Size; ++i)
                    if (bar->Tabs[i].ID == bar->SelectedTabId) tab = ImGui::TabBarGetTabName(bar, &bar->Tabs[i]);
        active = ImGui::IsAnyItemActive();
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    const auto press = [&](hid::NpadButtonBit b) {
        o.set_menu_pad(hid::btn(b), 0, 0);
        frames(2);
        o.set_menu_pad(0, 0, 0);
        frames(6);
    };

    o.set_visible(true);
    o.set_menu_pad(0, 0, 0);
    frames(6);
    REQUIRE(!tab.empty());

    std::set<std::string> seen = {tab};
    int tabs = 1;
    // forwards until the first tab comes round again, then the same number of steps backwards
    const std::string first = tab;
    for (int step = 0; step < 20; ++step) {
        const std::string before = tab;
        press(hid::kBtnR);
        std::printf("    R: %s -> %s%s\n", before.c_str(), tab.c_str(), active ? "  (a control is active)" : "");
        CHECK_MSG(tab != before, std::string("R did not leave the tab ") + before);
        CHECK_MSG(!active, std::string("a control is active on the tab ") + tab);
        // the cursor did arrive: on Audio it is on the volume slider, so right steps the volume
        if (!active && tab.find("Audio") != std::string::npos) {
            const double volume = host.settings_.audio.volume;
            press(hid::kBtnRight);
            std::printf("    right on %s: volume %.2f -> %.2f\n", tab.c_str(), volume, host.settings_.audio.volume);
            CHECK(host.settings_.audio.volume > volume);
            CHECK(!active);
        }
        if (tab == before || tab == first) break;
        seen.insert(tab);
        ++tabs;
    }
    CHECK(tab == first);
    CHECK(tabs >= 7);
    for (int step = 0; step < tabs; ++step) {
        const std::string before = tab;
        press(hid::kBtnL);
        std::printf("    L: %s -> %s%s\n", before.c_str(), tab.c_str(), active ? "  (a control is active)" : "");
        CHECK_MSG(tab != before, std::string("L did not leave the tab ") + before);
        CHECK_MSG(!active, std::string("a control is active on the tab ") + tab);
        if (tab == before) break;
    }
    CHECK(tab == first);
}

// F1 > Upscaling: FSR 4 is offered only when the live GPU/provider capability says it is available. When it is not, the
// saved FSR 4 choice stays selected and unchanged, the page explains the fallback, and the open list does not offer FSR 4.
NXTEST(upscaling_hides_unavailable_fsr4_and_keeps_saved_selection) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();

    // The menu writes [upscale] mode through config_write when the player picks a mode, which needs a real ini file.
    namespace fs = std::filesystem;
    const auto tag = std::to_string(static_cast<unsigned long long>(
        std::chrono::steady_clock::now().time_since_epoch().count() % 1000000ull));
    const fs::path cfg = fs::temp_directory_path() / ("nxrt-fortunesweave-upscale-" + tag + ".ini");
    {
        std::ofstream f(cfg, std::ios::binary);
        REQUIRE(f.good());
        f << "[upscale]\nmode = fsr4\n";
    }
    const std::string saved_mode = nxrt::config_get_str("upscale", "mode", "off");
    const nxrt::extras::Fsr4Capability saved_cap = nxrt::extras::temporal_ffx_fsr4_capability();
    REQUIRE(nxrt::config_load_file(cfg.string().c_str()));
    nxrt::extras::Fsr4Capability unavailable;
    unavailable.checked = true;
    unavailable.available = false;
    unavailable.fallback = "FSR 3.1.6";
    unavailable.reason = "The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR 4.1.2.";
    nxrt::extras::temporal_ffx_set_fsr4_capability(unavailable);

    FakeHost host;
    host.settings_.extras.upscale.mode = nxrt::extras::UpscaleMode::Fsr4;
    nxrt::config_set("upscale", "mode", "fsr4");
    Overlay& o = *overlay;
    std::string tab;
    std::string log;
    bool capture = false;
    bool captured = false;
    o.set_menu([&] {
        const bool logging = capture && !captured;
        if (logging) {
            ImGui::Begin("##upscaling_log", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings);
            ImGui::LogToBuffer();
        }
        nxrt::games::fortunesweave::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu"))
            if (ImGuiTabBar* bar = ImGui::TabBarFindByID(w->GetID("##tabs")))
                for (int i = 0; i < bar->Tabs.Size; ++i)
                    if (bar->Tabs[i].ID == bar->SelectedTabId) tab = ImGui::TabBarGetTabName(bar, &bar->Tabs[i]);
        if (logging) {
            const ImGuiContext* ctx = ImGui::GetCurrentContext();
            if (ctx->LogBuffer.c_str()) log.assign(ctx->LogBuffer.c_str(), ctx->LogBuffer.size());
            ImGui::LogFinish();
            ImGui::End();
            captured = true;
        }
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    const auto press = [&](hid::NpadButtonBit b) {
        o.set_menu_pad(hid::btn(b), 0, 0);
        frames(2);
        o.set_menu_pad(0, 0, 0);
        frames(6);
    };
    const auto capture_log = [&] {
        capture = true;
        captured = false;
        frames(2);
        capture = false;
    };

    o.set_visible(true);
    o.set_menu_pad(0, 0, 0);
    frames(6);
    REQUIRE(!tab.empty());
    for (int step = 0; step < 20 && tab.find("Upscaling") == std::string::npos; ++step) press(hid::kBtnR);
    REQUIRE(tab.find("Upscaling") != std::string::npos);

    // A saved FSR 4 choice with the provider listing only FSR 3.1.6: kept, not rewritten, with the reason and the fallback.
    capture_log();
    CHECK_MSG(captured, "the menu never drew the Upscaling page while the log was on");
    CHECK_MSG(log.find("FSR 4.1.2 is unavailable") != std::string::npos, "missing unavailable explanation; log was:\n" + log);
    CHECK_MSG(log.find(unavailable.reason) != std::string::npos, "missing provider reason; log was:\n" + log);
    CHECK_MSG(log.find("Your FSR 4 selection is kept") != std::string::npos, "missing saved-selection note; log was:\n" + log);
    CHECK_MSG(log.find("The FidelityFX path falls back to FSR 3.1.6.") != std::string::npos, "missing FSR 3.1.6 fallback note; log was:\n" + log);
    CHECK_EQ(nxrt::config_get_str("upscale", "mode", "off"), std::string("fsr4"));

    // With an offered mode selected, the page still names the FSR 4 omission and the provider that runs instead.
    host.settings_.extras.upscale.mode = nxrt::extras::UpscaleMode::Fsr3;
    nxrt::config_set("upscale", "mode", "fsr3");
    frames(2);
    capture_log();
    CHECK_MSG(captured, "the menu never drew the Upscaling page with FSR 3 selected");
    CHECK_MSG(log.find("FSR 4.1.2 is not offered on this GPU/driver") != std::string::npos,
              "missing not-offered note; log was:\n" + log);
    CHECK_MSG(log.find("FSR 3.1.6 is used instead when the FidelityFX upscaler runs.") != std::string::npos,
              "missing not-offered fallback note; log was:\n" + log);

    // Left / Right on the combo skip the unavailable FSR 4 entry in both directions and save the chosen mode.
    press(hid::kBtnLeft);
    CHECK_EQ(nxrt::config_get_str("upscale", "mode", "off"), std::string("fsr1"));
    press(hid::kBtnRight);
    CHECK_EQ(nxrt::config_get_str("upscale", "mode", "off"), std::string("fsr3"));

#ifdef _WIN32
    // A locale table with the old FSR 4 template keys: the shared note keeps its translated text and fills in the
    // provider reason and fallback.
    const std::string saved_lang = nxrt::config_get_str("gfx", "ui_language", "auto");
    const std::string locale_name = "ew_fsr4_locale_test";
    char exe_buf[4096] = {};
    const DWORD exe_len = GetModuleFileNameA(nullptr, exe_buf, sizeof exe_buf);
    REQUIRE(exe_len > 0 && exe_len < sizeof exe_buf);
    const std::string exe_path(exe_buf, exe_len);
    const fs::path locale_file =
        fs::path(exe_path.substr(0, exe_path.find_last_of("\\/")) + "\\locales\\" + locale_name + ".ini");
    std::error_code locale_ec;
    fs::create_directories(locale_file.parent_path(), locale_ec);
    {
        std::ofstream f(locale_file, std::ios::binary);
        REQUIRE(f.good());
        f << "FSR 4.1.2 is unavailable: %s Your FSR 4 selection is kept, but FSR 4 does not run. The FidelityFX path falls back to %s. = "
             "LOC-FSR4-UNAVAILABLE: %s / FALLBACK %s\n"
          << "FSR 4.1.2 is not offered on this GPU/driver: %s %s is used instead when the FidelityFX upscaler runs. = "
             "LOC-FSR4-NOT-OFFERED: %s / %s\n";
    }
    nxrt::config_set("gfx", "ui_language", locale_name.c_str());
    nxrt::gfx::menu_i18n_init();
    host.settings_.extras.upscale.mode = nxrt::extras::UpscaleMode::Fsr4;
    nxrt::config_set("upscale", "mode", "fsr4");
    frames(2);
    capture_log();
    CHECK_MSG(log.find("LOC-FSR4-UNAVAILABLE: " + unavailable.reason + " / FALLBACK FSR 3.1.6") != std::string::npos,
              "missing translated FSR 4 note; log was:\n" + log);
    host.settings_.extras.upscale.mode = nxrt::extras::UpscaleMode::Fsr3;
    nxrt::config_set("upscale", "mode", "fsr3");
    frames(2);
    capture_log();
    CHECK_MSG(log.find("LOC-FSR4-NOT-OFFERED: " + unavailable.reason + " / FSR 3.1.6") != std::string::npos,
              "missing translated FSR 4 omission; log was:\n" + log);
    nxrt::config_set("gfx", "ui_language", saved_lang.c_str());
    nxrt::gfx::menu_i18n_init();
    host.settings_.extras.upscale.mode = nxrt::extras::UpscaleMode::Fsr3;
    nxrt::config_set("upscale", "mode", "fsr3");
    fs::remove(locale_file, locale_ec);
    fs::remove(locale_file.parent_path(), locale_ec);
#endif

    // Open the list: FSR 4 must not be one of the choices.
    o.set_menu_pad(hid::btn(hid::kBtnA), 0, 0);   // first row on the page: the Upscaling combo
    frames(2);
    o.set_menu_pad(0, 0, 0);
    capture_log();
    CHECK_MSG(captured, "the Upscaling list never opened");
    CHECK_MSG(log.find("FSR 3.1 (AMD, temporal)") != std::string::npos, "the offered list is missing FSR 3; log was:\n" + log);
    CHECK_MSG(log.find("FSR 4.1.2 (AMD, temporal)") == std::string::npos, "unavailable FSR 4 was still offered; log was:\n" + log);

    nxrt::config_set("upscale", "mode", saved_mode.c_str());
    nxrt::extras::temporal_ffx_set_fsr4_capability(saved_cap);
    std::error_code ec;
    fs::remove(cfg, ec);
}

// The header's mark is the official EmblemWeave logo, drawn as an image from bytes compiled into the executable. A
// headless frame proves the texture was made and the header drew it: the letter fallback leaves no image command behind,
// so a build that lost the logo fails here instead of only looking wrong on screen.
NXTEST(header_draws_the_logo_image) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();

    FakeHost host;
    Overlay& o = *overlay;
    int header_images = 0;   // image commands the header drew, outside the font atlas
    ImVec4 image_clip{};
    o.set_menu([&] {
        nxrt::games::fortunesweave::settings_menu(host, o);
        header_images = 0;
        ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu");
        if (!w) return;
        // The header is the top band of the menu window, and the logo is the only picture drawn there.
        const float band = w->Pos.y + 110.0f;
        ImTextureID atlas = 0;
        for (int i = 0; i < w->DrawList->CmdBuffer.Size; ++i) {
            const ImDrawCmd& cmd = w->DrawList->CmdBuffer[i];
            const ImTextureID tex = cmd.GetTexID();
            if (atlas == 0) atlas = tex;   // the first command is a filled rectangle: the font atlas
            if (tex == 0 || tex == atlas) continue;
            if (cmd.ClipRect.y > band) continue;
            ++header_images;
            image_clip = cmd.ClipRect;
        }
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    o.set_visible(true);
    frames(4);
    CHECK_MSG(header_images >= 1,
              "the header drew no image, so the letter fallback is showing: the logo texture was not made");
    if (header_images >= 1) {
        ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu");
        REQUIRE(w != nullptr);
        CHECK_MSG(image_clip.y <= w->Pos.y + 110.0f, "the logo image was drawn outside the header band");
    }
}

// The F1 Mods tab shows each installed mod's manifest identity and version, a compatibility status, and useful
// failure details (missing dependency, API range mismatch, invalid manifest, data-only runtime state).
NXTEST(mods_page_shows_identity_version_compatibility_and_runtime_notes) {
    namespace fs = std::filesystem;
    const auto tag = std::to_string(static_cast<unsigned long long>(
        std::chrono::steady_clock::now().time_since_epoch().count() % 1000000ull));
    const fs::path root = fs::temp_directory_path() / ("nxrt-fortunesweave-mods-tab-" + tag);
    std::error_code ec;
    fs::remove_all(root, ec);
    const fs::path mods = root / "mods";
    auto write_manifest = [&](const std::string& folder, const std::string& json) {
        const fs::path dir = mods / folder;
        fs::create_directories(dir / "romfs", ec);
        std::ofstream(dir / "emblemweave.json", std::ios::binary) << json;
        std::ofstream(dir / "romfs" / "data.bin", std::ios::binary) << "data";
    };
    const std::string tracked = "Tracked " + tag;
    const std::string compatible = "Compatible " + tag;
    const std::string bad_api = "Bad API " + tag;
    const std::string broken = "Broken Manifest " + tag;
    const std::string wrong_game = "Wrong Game " + tag;
    write_manifest(tracked, R"({"id":"fixture.tracked","title":")" + tracked +
                                R"(","version":"1.2.3","author":"Tester","dependencies":["fixture.missing.dep"],"supported_api_versions":["nxmod:1-7"]})");
    write_manifest(compatible, R"({"id":"fixture.compatible","title":")" + compatible +
                                   R"(","version":"2.0","supported_api_versions":["nxmod:7"]})");
    write_manifest(bad_api, R"({"id":"fixture.badapi","title":")" + bad_api +
                                R"(","version":"0.1","supported_api_versions":["nxmod:1-3"]})");
    write_manifest(broken, "{ not json");
    write_manifest(wrong_game, R"({"id":"fixture.wronggame","title":")" + wrong_game +
                                     R"(","version":"0.1","supported_api_versions":["nxmod:7"],"supported_game_version":["2.0.0"]})");

    nxrt::game_identity::Identity test_game;
    test_game.known = true;
    test_game.authoritative = true;
    test_game.supported = true;
    test_game.build = "nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
    test_game.version = "131072";
    test_game.source = "nso-header";
    nxrt::game_identity::set_current_for_tests(test_game);

    const std::string saved = nxrt::config_get_str("fs", "mods", "mods");
    nxrt::config_set("fs", "mods", mods.string().c_str());

    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();

    FakeHost host;
    Overlay& o = *overlay;
    std::string tab;
    std::string log;
    bool capture = false;
    bool captured = false;
    o.set_menu([&] {
        const bool logging = capture && !captured;
        if (logging) {
            ImGui::Begin("##mods_tab_log", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings);
            ImGui::LogToBuffer();
        }
        nxrt::games::fortunesweave::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fortunesweave_menu"))
            if (ImGuiTabBar* bar = ImGui::TabBarFindByID(w->GetID("##tabs")))
                for (int i = 0; i < bar->Tabs.Size; ++i)
                    if (bar->Tabs[i].ID == bar->SelectedTabId) tab = ImGui::TabBarGetTabName(bar, &bar->Tabs[i]);
        if (logging) {
            const ImGuiContext* ctx = ImGui::GetCurrentContext();
            if (ctx->LogBuffer.c_str()) log.assign(ctx->LogBuffer.c_str(), ctx->LogBuffer.size());
            ImGui::LogFinish();
            ImGui::End();
            captured = true;
        }
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    const auto press = [&](hid::NpadButtonBit b) {
        o.set_menu_pad(hid::btn(b), 0, 0);
        frames(2);
        o.set_menu_pad(0, 0, 0);
        frames(6);
    };
    o.set_visible(true);
    o.set_menu_pad(0, 0, 0);
    frames(6);
    REQUIRE(!tab.empty());
    for (int step = 0; step < 20 && tab.find("Mods") == std::string::npos; ++step) press(hid::kBtnR);
    REQUIRE(tab.find("Mods") != std::string::npos);
    capture = true;
    frames(2);
    CHECK_MSG(captured, "the menu never drew the Mods page while the log was on");
    CHECK_MSG(log.find(tracked) != std::string::npos, "tracked mod title missing; log was:\n" + log);
    CHECK_MSG(log.find("fixture.tracked") != std::string::npos, "tracked mod identifier missing; log was:\n" + log);
    CHECK_MSG(log.find("v1.2.3") != std::string::npos, "tracked mod version missing; log was:\n" + log);
    CHECK_MSG(log.find("missing dependency: fixture.missing.dep") != std::string::npos,
              "missing dependency reason missing; log was:\n" + log);
    CHECK_MSG(log.find("data-only; applies at start") != std::string::npos,
              "data-only runtime status missing; log was:\n" + log);
    CHECK_MSG(log.find("fixture.compatible") != std::string::npos && log.find(compatible) != std::string::npos,
              "compatible mod row missing; log was:\n" + log);
    CHECK_MSG(log.find("requires NxModApi nxmod:1-3") != std::string::npos,
              "API range mismatch reason missing; log was:\n" + log);
    CHECK_MSG(log.find(broken) != std::string::npos && log.find("invalid manifest: emblemweave.json") != std::string::npos,
              "invalid manifest reason missing; log was:\n" + log);
    // Enforcement labels agree with the loader: rejected mods, game identity, game-build mismatch, eligibility stages.
    CHECK_MSG(log.find("Game build: nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77 (game version 131072)") != std::string::npos,
              "game build identity line missing; log was:\n" + log);
    CHECK_MSG(log.find("rejected: missing dependency: fixture.missing.dep") != std::string::npos,
              "rejected missing dependency label missing; log was:\n" + log);
    CHECK_MSG(log.find("does not satisfy supported_game_version: 2.0.0") != std::string::npos,
              "game version mismatch reason missing; log was:\n" + log);
    CHECK_MSG(log.find(wrong_game) != std::string::npos, "wrong-game mod title missing; log was:\n" + log);
    // The page summary counts the same stages the loader report records: 4 parsed manifests, 1 eligible, 4 rejected.
    CHECK_MSG(log.find("4 validated, 1 enabled and eligible, 4 rejected") != std::string::npos,
              "validated/eligible/rejected stage counts missing; log was:\n" + log);
    CHECK_MSG(log.find("rejected: invalid manifest: emblemweave.json") != std::string::npos,
              "invalid-manifest rejected label missing; log was:\n" + log);
    CHECK_MSG(log.find("rejected: game build nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77 (game version 131072) does not satisfy supported_game_version: 2.0.0") != std::string::npos,
              "game build mismatch rejected label missing; log was:\n" + log);

    nxrt::game_identity::reset_for_tests();
    nxrt::config_set("fs", "mods", saved.c_str());
    fs::remove_all(root, ec);
}
