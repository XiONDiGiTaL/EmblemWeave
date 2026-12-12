// SPDX-License-Identifier: GPL-3.0-or-later
// The F1 menu on a gamepad: R and L walk through every tab and back. A tab's first control takes the cursor without being activated:
// an activated slider is a text box, and while a control is active L / R do not switch tabs.
#include <cstdio>
#include <set>
#include <string>

#include "fefw_game.h"
#include "gfx/gfx_test_util.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "nxrt/input_source.h"
#include "nxrt/overlay.h"
#include "play/play_audio_ui.h"
#include "play/play_ui.h"
#include "test_framework.h"

NXTEST_GROUP(fefw_menu)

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
        nxrt::games::fefw::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fefw_menu"))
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
        nxrt::games::fefw::settings_menu(host, o);
        tab.clear();
        if (ImGuiWindow* w = ImGui::FindWindowByName("##fefw_menu"))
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
        nxrt::games::fefw::settings_menu(host, o);
        header_images = 0;
        ImGuiWindow* w = ImGui::FindWindowByName("##fefw_menu");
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
        ImGuiWindow* w = ImGui::FindWindowByName("##fefw_menu");
        REQUIRE(w != nullptr);
        CHECK_MSG(image_clip.y <= w->Pos.y + 110.0f, "the logo image was drawn outside the header band");
    }
}
