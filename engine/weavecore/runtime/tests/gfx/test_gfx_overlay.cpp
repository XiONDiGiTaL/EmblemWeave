// SPDX-License-Identifier: GPL-3.0-or-later
// The ImGui overlay: toggle key through the input queue, which events it consumes, relative mouse released while it is shown and
// restored when hidden, extra panels, the configured toggle key.
#include <SDL3/SDL.h>
#include <cstring>
#include "imgui.h"

#include "gfx_test_util.h"
#include "test_win32.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_notice.h"
#include "nxrt/mod_nxp.h"
#include "nxrt/overlay.h"
#include "nxrt/services_api.h"
#include <chrono>
#include <thread>
NXTEST_GROUP(gfx_overlay)

using namespace gfxtest;

namespace {

struct Rig {
    std::unique_ptr<Device> dev;
    std::unique_ptr<Renderer> rend;
    FrameLimiter limiter;
    std::unique_ptr<Overlay> overlay;
    bool window = false;

    bool make(bool with_window) {
        window = with_window;
        if (window) {
            if (!platform::init()) return false;
            platform::WindowDesc wd;
            wd.hidden = true;
            if (!platform::create_window(wd)) return false;
        }
        DeviceDesc dd;
        dd.validation = 1;
        dd.headless = 1;
        dev = Device::create(dd);
        if (!dev) return false;
        RendererDesc rd;
        rd.headless_width = 800;
        rd.headless_height = 450;
        rend = Renderer::create(*dev, rd);
        if (!rend) return false;
        Overlay::Context oc;
        oc.device = dev.get();
        oc.renderer = rend.get();
        oc.limiter = &limiter;
        oc.has_window = window;
        overlay = Overlay::create(oc);
        if (!overlay) return false;
        overlay->install_on_renderer();
        return true;
    }

    // One frame: the overlay draws inside end_frame when visible.
    void frame() {
        FrameInfo fi;
        if (!rend->begin_frame(&fi)) return;
        VkClearColorValue clear = {{0.1f, 0.1f, 0.1f, 1.f}};
        VkImageSubresourceRange rng = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        (void)clear; (void)rng;
        VkRenderingAttachmentInfo att = {VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
        att.imageView = fi.view;
        att.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
        att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
        att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        att.clearValue.color = clear;
        VkRenderingInfo ri = {VK_STRUCTURE_TYPE_RENDERING_INFO};
        ri.renderArea = {{0, 0}, fi.extent};
        ri.layerCount = 1;
        ri.colorAttachmentCount = 1;
        ri.pColorAttachments = &att;
        vkCmdBeginRendering(fi.cmd, &ri);
        vkCmdEndRendering(fi.cmd);
        rend->end_frame();
    }

    ~Rig() {
        overlay.reset();
        rend.reset();
        dev.reset();
        if (window) {
            platform::destroy_window();
            platform::shutdown();
        }
    }
};

input::Event key(int scancode, bool down, bool repeat = false) {
    input::Event e;
    e.type = down ? input::EventType::KeyDown : input::EventType::KeyUp;
    e.flags = repeat ? input::kFlagRepeat : 0;
    e.u.key.scancode = scancode;
    return e;
}

input::Event motion(float x, float y) {
    input::Event e;
    e.type = input::EventType::MouseMotion;
    e.u.motion.x = x;
    e.u.motion.y = y;
    return e;
}

}  // namespace

NXTEST(toggle_key_through_the_input_queue) {
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    CHECK_EQ(o.toggle_scancode(), static_cast<int>(SDL_SCANCODE_F1));
    CHECK(!o.visible());
    CHECK(!o.wants_input());
    CHECK(!o.handle_event(key(SDL_SCANCODE_A, true)));          // hidden: nothing consumed
    CHECK(!o.handle_event(motion(30, 30)));
    CHECK(o.handle_event(key(SDL_SCANCODE_F1, true)));          // the toggle key is consumed
    CHECK(o.visible());
    CHECK(o.handle_event(key(SDL_SCANCODE_F1, true, true)));    // auto-repeat: consumed, no second toggle
    CHECK(o.visible());
    CHECK(o.handle_event(key(SDL_SCANCODE_F1, false)));         // release: consumed too
    CHECK(o.visible());
    CHECK(o.handle_event(key(SDL_SCANCODE_F1, true)));
    CHECK(!o.visible());
    // the same through the real queue
    input::queue_clear();
    input::queue_push(key(SDL_SCANCODE_F1, true));
    input::Event e;
    while (input::queue_pop(&e)) o.handle_event(e);
    CHECK(o.visible());
    rig.frame();
    CHECK(o.frames_drawn() >= 1);
}

NXTEST(mouse_is_wanted_only_over_the_menu) {
    // ImGui decides hover while it builds a frame: the pointer position goes in with the event, the answer is there after the next
    // drawn frame (wants_mouse), and button events are consumed on that state.
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    o.set_visible(true);
    // ImGui learns where its window is: the Diagnostics window starts folded at the top right (overlay.cpp build_ui), its title bar
    // 420 wide from x = 800 - 420 - 16 = 364, at y = 16
    for (int i = 0; i < 3; ++i) rig.frame();
    o.handle_event(motion(574, 24));            // the middle of that title bar
    rig.frame();
    std::printf("    pointer over the menu: wants_mouse %d\n", o.wants_mouse());
    CHECK(o.wants_mouse());
    input::Event click;
    click.type = input::EventType::MouseButtonDown;
    click.u.button = {1, 1, 574.f, 24.f};
    CHECK(o.handle_event(click));               // a click on the menu is the menu's
    click.type = input::EventType::MouseButtonUp;
    CHECK(o.handle_event(click));
    o.handle_event(motion(780, 430));           // bottom right corner: nothing there
    for (int i = 0; i < 4; ++i) rig.frame();    // ImGui trickles queued mouse events in, one change per frame
    std::printf("    pointer outside the menu: wants_mouse %d\n", o.wants_mouse());
    CHECK(!o.wants_mouse());
    click.type = input::EventType::MouseButtonDown;
    click.u.button = {1, 1, 780.f, 430.f};
    CHECK(!o.handle_event(click));              // the game gets it
    click.type = input::EventType::MouseButtonUp;
    CHECK(!o.handle_event(click));
    for (int i = 0; i < 3; ++i) rig.frame();
    input::Event w;
    w.type = input::EventType::MouseWheel;
    w.u.wheel.dy = 1.f;
    CHECK(!o.handle_event(w));
    o.set_visible(false);
    CHECK(!o.wants_mouse());
    CHECK(!o.handle_event(motion(100, 60)));    // hidden: nothing is consumed
}

NXTEST(relative_mouse_is_released_while_shown_and_restored_when_hidden) {
    Rig rig;
    REQUIRE(rig.make(true));
    Overlay& o = *rig.overlay;
    REQUIRE(platform::set_relative_mouse(true));
    CHECK(platform::relative_mouse());
    o.set_visible(true);
    CHECK(!platform::relative_mouse());      // the menu needs the pointer
    o.set_visible(false);
    CHECK(platform::relative_mouse());       // and the game gets raw aim back
    // a game that was not in relative mode stays out of it
    platform::set_relative_mouse(false);
    o.set_visible(true);
    o.set_visible(false);
    CHECK(!platform::relative_mouse());
}

NXTEST(extra_panels_run_only_while_the_overlay_is_visible) {
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    int runs = 0;
    o.add_panel("extra panel", [&] { ++runs; });
    rig.frame();
    rig.frame();
    CHECK_EQ(runs, 0);
    o.set_visible(true);
    rig.frame();
    rig.frame();
    CHECK_EQ(runs, 2);
    o.set_visible(false);
    rig.frame();
    CHECK_EQ(runs, 2);
    CHECK_EQ(rig.dev->validation_stats().errors, 0ull);
    CHECK_EQ(rig.dev->validation_stats().warnings, 0ull);
}

NXTEST(a_plugin_hold_blocks_the_gate_the_play_layer_asks) {
    // play.cpp asks Overlay::blocks_game() before every path that would hand input to
    // the game. A plugin holding input (nxp.input) has to flip that same gate, and
    // releasing it has to give play back.
    using nxrt::nxmod::nxp::input_captured;
    nxrt::nxmod::nxp::input_release_all();
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    CHECK(!input_captured());
    CHECK(!o.blocks_game());

    REQUIRE(nxrt::nxmod::nxp::input_hold("org.xion.trinity.core"));
    CHECK(input_captured());
    CHECK(o.blocks_game());

    o.set_visible(true);
    CHECK(o.blocks_game());          // the menu and a hold share the gate
    o.set_visible(false);
    CHECK(o.blocks_game());          // still held after the menu closes

    nxrt::nxmod::nxp::input_release("org.xion.trinity.core");
    CHECK(!o.blocks_game());
    CHECK_EQ(rig.dev->validation_stats().errors, 0ull);
}

NXTEST(configured_toggle_key) {
    _putenv_s("NXRT_GFX_OVERLAY_KEY", "F9");
    Rig rig;
    const bool ok = rig.make(false);
    _putenv_s("NXRT_GFX_OVERLAY_KEY", "");
    REQUIRE(ok);
    Overlay& o = *rig.overlay;
    CHECK_EQ(o.toggle_scancode(), static_cast<int>(SDL_SCANCODE_F9));
    CHECK(!o.handle_event(key(SDL_SCANCODE_F1, true)));
    CHECK(!o.visible());
    CHECK(o.handle_event(key(SDL_SCANCODE_F9, true)));
    CHECK(o.visible());
    o.set_toggle_scancode(SDL_SCANCODE_GRAVE);
    CHECK(o.handle_event(key(SDL_SCANCODE_GRAVE, true)));
    CHECK(!o.visible());
}

// NxModApi v7 notices are drawn by the existing presentation overlay: no
// separate window, no mod Vulkan hooks, and no menu/input gate. The test posts
// through the real host table, lets the entry animation run, and compares the
// captured frame with a baseline: the top-right notice card changes pixels.
NXTEST(mod_notice_renders_in_the_presented_frame) {
    nxrt::modnotice::reset_for_tests();
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    NxModApi api{};
    nxrt::services::modapi::make_mod_api(&api, 0x7100000000ull);
    REQUIRE(api.notice != nullptr);

    std::vector<uint8_t> base;
    uint32_t bw = 0, bh = 0;
    rig.rend->capture_next_frame(&base, &bw, &bh);
    rig.frame();
    REQUIRE(!base.empty());
    REQUIRE(bw == 800 && bh == 450);
    const uint64_t before = o.frames_drawn();

    std::string text = "Background save complete\nSecond line";
    api.notice(&api, nxrt::modnotice::kLevelSuccess, text.c_str());
    text.assign("mutated");
    CHECK(!o.wants_input());   // notices never take input from the game
    std::this_thread::sleep_for(std::chrono::milliseconds(250));

    std::vector<uint8_t> shot;
    uint32_t sw = 0, sh = 0;
    rig.rend->capture_next_frame(&shot, &sw, &sh);
    rig.frame();
    REQUIRE(shot.size() == base.size());
    CHECK_EQ(o.frames_drawn(), before + 1);
    CHECK(o.frames_drawn() >= 1);

    size_t changed = 0, top_right = 0;
    for (uint32_t y = 0; y < bh; ++y) {
        for (uint32_t x = 0; x < bw; ++x) {
            const size_t p = (static_cast<size_t>(y) * bw + x) * 4;
            const bool diff = shot[p] != base[p] || shot[p + 1] != base[p + 1] || shot[p + 2] != base[p + 2] ||
                              shot[p + 3] != base[p + 3];
            if (diff) {
                ++changed;
                if (x > bw / 2 && y < bh / 2) ++top_right;
            }
        }
    }
    std::printf("    notice pixels changed: %zu total, %zu in the top-right quadrant\n", changed, top_right);
    CHECK(changed > 1000);
    CHECK(top_right > 1000);
    CHECK_EQ(rig.dev->validation_stats().errors, 0ull);
    nxrt::modnotice::reset_for_tests();
}

NXTEST(clean_capture_omits_the_open_overlay_and_defers_requests_from_inside_it) {
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    auto draw_menu = [] {
        ImGui::SetNextWindowPos(ImVec2(80, 80), ImGuiCond_Always);
        ImGui::SetNextWindowSize(ImVec2(360, 160), ImGuiCond_Always);
        ImGui::Begin("##clean_capture_test", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings);
        ImGui::TextUnformatted("Overlay content");
        ImGui::End();
    };
    o.set_menu(draw_menu);
    std::vector<uint8_t> baseline;
    uint32_t bw = 0, bh = 0;
    rig.rend->capture_next_frame(&baseline, &bw, &bh);
    rig.frame();
    REQUIRE(!baseline.empty());
    REQUIRE(bw == 800 && bh == 450);

    o.set_visible(true);
    for (int i = 0; i < 2; ++i) rig.frame();
    std::vector<uint8_t> with_overlay;
    uint32_t ow = 0, oh = 0;
    rig.rend->capture_next_frame(&with_overlay, &ow, &oh);
    rig.frame();
    REQUIRE(with_overlay.size() == baseline.size());
    size_t overlay_pixels = 0;
    for (size_t i = 0; i + 3 < baseline.size(); i += 4) {
        if (std::memcmp(&baseline[i], &with_overlay[i], 4) != 0) ++overlay_pixels;
    }
    CHECK_MSG(overlay_pixels > 1000, "the open overlay must be visible in an ordinary capture");

    // A clean capture requested outside the overlay hook skips the overlay draw for that frame.
    std::vector<uint8_t> clean;
    uint32_t cw = 0, ch = 0;
    const uint64_t before_clean = o.frames_drawn();
    rig.rend->capture_next_frame(&clean, &cw, &ch, false);
    rig.frame();
    CHECK_EQ(o.frames_drawn(), before_clean);
    REQUIRE(clean.size() == baseline.size());
    CHECK(clean == baseline);
    CHECK(o.visible());
    rig.frame();
    CHECK_EQ(o.frames_drawn(), before_clean + 1);

    // A clean request raised while the overlay hook is drawing is deferred: this frame shows the overlay, the next skips it.
    std::vector<uint8_t> deferred;
    uint32_t dw = 0, dh = 0;
    bool requested = false;
    o.set_menu([&] {
        draw_menu();
        if (!requested) {
            requested = true;
            rig.rend->capture_next_frame(&deferred, &dw, &dh, false);
        }
    });
    const uint64_t before_deferred = o.frames_drawn();
    rig.frame();
    CHECK(requested);
    CHECK(deferred.empty());
    CHECK(rig.rend->capture_pending());
    CHECK_EQ(o.frames_drawn(), before_deferred + 1);   // the request frame still drew the overlay
    rig.frame();
    CHECK(!rig.rend->capture_pending());
    REQUIRE(deferred.size() == baseline.size());
    CHECK(deferred == baseline);
    CHECK_EQ(o.frames_drawn(), before_deferred + 1);   // the capture frame skipped the overlay
    CHECK_EQ(rig.dev->validation_stats().errors, 0ull);
}

NXTEST(menu_changes_are_applied_between_frames) {
    // The menu cannot recreate the swapchain in the middle of a frame; apply_pending() does it before the next one.
    Rig rig;
    REQUIRE(rig.make(false));
    Overlay& o = *rig.overlay;
    o.set_visible(true);
    rig.frame();
    const uint64_t creates = rig.rend->stats().swapchain_creates;
    o.apply_pending();   // nothing pending: nothing happens
    CHECK_EQ(rig.rend->stats().swapchain_creates, creates);
    CHECK_EQ(rig.dev->validation_stats().errors, 0ull);
}
