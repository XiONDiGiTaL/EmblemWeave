// SPDX-License-Identifier: GPL-3.0-or-later
// The PC mouse's state handed to the game (include/nxrt/jc2_mouse.h, src/services/hid.cpp): pointer hand-over, raw camera counts,
// wheel and button queues for game layers, injected motion, held buttons, the layer's pad buttons and stick, and click deferral.
// No window or game is needed: the functions tested are the ones the game's mouse modules call every frame.
#include "test_framework.h"

#include <cmath>
#include <string>

#include "nxrt/input_source.h"
#include "nxrt/jc2_mouse.h"

NXTEST_GROUP(fortunesweave_mouse)

namespace {

namespace hid = nxrt::hid;

bool near(float a, float b, float eps = 1e-4f) { return std::fabs(a - b) <= eps; }

hid::HostMouse focused_mouse() {
    hid::HostMouse m;
    m.focused = true;
    return m;
}

}  // namespace

NXTEST(mouse_feed_hands_pointer_and_queues_to_game_layers) {
    hid::jc2_mouse_set_mode(hid::Jc2MouseMode::On);
    CHECK(hid::jc2_mouse_mode() == hid::Jc2MouseMode::On);
    CHECK(std::string(hid::jc2_mouse_mode_name(hid::Jc2MouseMode::On)) == "on");
    CHECK(std::string(hid::jc2_mouse_mode_name(hid::Jc2MouseMode::Off)) == "off");
    CHECK(std::string(hid::jc2_mouse_mode_name(hid::Jc2MouseMode::Auto)) == "auto");

    // A frame's feed with the pointer over the picture.
    hid::HostMouse m = focused_mouse();
    m.dx = 12.5f;
    m.dy = -7.25f;
    m.raw_dx = 25.f;
    m.raw_dy = -14.5f;
    m.buttons = 1u | (1u << 2);
    m.presses = 1u | (1u << 3);
    m.wheel_x = 0.5f;
    m.wheel_y = 2.f;
    m.u = 0.25f;
    m.v = 0.75f;
    m.pointer = true;
    hid::jc2_mouse_feed(m);

    // Pointer hand-over: the game layer sees where the pointer is on the picture and that it is free.
    float u = -1, v = -1;
    CHECK(hid::jc2_mouse_host_pointer(&u, &v));
    CHECK(near(u, 0.25f) && near(v, 0.75f));
    CHECK(hid::jc2_mouse_pointer_free());

    // Raw counts for the game's own camera (fortunesweave_camlook): taken once.
    float dx = 0, dy = 0;
    hid::jc2_mouse_take_look(&dx, &dy);
    CHECK(near(dx, 25.f) && near(dy, -14.5f));
    hid::jc2_mouse_take_look(&dx, &dy);
    CHECK(near(dx, 0.f) && near(dy, 0.f));

    // Wheel notches and button presses for the game's menus: taken once.
    CHECK(near(hid::jc2_mouse_take_wheel(), 2.f));
    CHECK(near(hid::jc2_mouse_take_wheel(), 0.f));
    const uint32_t presses = hid::jc2_mouse_take_presses();
    CHECK((presses & 1u) != 0 && (presses & (1u << 3)) != 0);
    CHECK_EQ(hid::jc2_mouse_take_presses(), 0u);

    // A feed with the pointer outside the picture (or captured) keeps the last in-picture point for line-up but marks it not free.
    hid::HostMouse out = focused_mouse();
    out.pointer = false;
    hid::jc2_mouse_feed(out);
    CHECK(hid::jc2_mouse_host_pointer(&u, &v));
    CHECK(near(u, 0.25f) && near(v, 0.75f));
    CHECK(!hid::jc2_mouse_pointer_free());

    // The return point where play mode puts the Windows pointer when it releases the mouse: taken once.
    hid::jc2_mouse_set_return_point(0.4f, 0.6f);
    CHECK(hid::jc2_mouse_take_return_point(&u, &v));
    CHECK(near(u, 0.4f) && near(v, 0.6f));
    CHECK(!hid::jc2_mouse_take_return_point(&u, &v));
}

NXTEST(mouse_layers_hold_motion_buttons_and_inject) {
    hid::jc2_mouse_set_mode(hid::Jc2MouseMode::On);

    // A game layer's own pad buttons and right stick reach the source play mode polls.
    hid::jc2_mouse_layer_buttons(hid::btn(hid::kBtnB) | hid::btn(hid::kBtnX));
    CHECK_EQ(hid::jc2_mouse_layer_buttons_get(), hid::btn(hid::kBtnB) | hid::btn(hid::kBtnX));
    hid::jc2_mouse_layer_buttons(0);
    CHECK_EQ(hid::jc2_mouse_layer_buttons_get(), 0u);

    hid::jc2_mouse_layer_stick(0.5f, -0.25f);
    float sx = 0, sy = 0;
    hid::jc2_mouse_layer_stick_get(&sx, &sy);
    CHECK(near(sx, 0.5f) && near(sy, -0.25f));
    hid::jc2_mouse_layer_stick(3.0f, -3.0f);     // clamped to the stick range
    hid::jc2_mouse_layer_stick_get(&sx, &sy);
    CHECK(near(sx, 1.0f) && near(sy, -1.0f));
    hid::jc2_mouse_layer_stick(0, 0);

    // Held buttons do not reach the game while the layer keeps them (the forecast's Back / Forward).
    hid::jc2_mouse_hold_buttons(1u << 3);
    CHECK_EQ(hid::jc2_mouse_held_buttons(), 1u << 3);
    hid::HostMouse m = focused_mouse();
    m.buttons = 1u << 3;
    m.presses = 1u << 3;
    hid::jc2_mouse_feed(m);
    CHECK_EQ(hid::jc2_mouse_take_presses(), 1u << 3);    // the layer still sees the press
    hid::jc2_mouse_hold_buttons(0);
    CHECK_EQ(hid::jc2_mouse_held_buttons(), 0u);

    // Motion held for a steering layer still produces raw camera counts; injection adds motion for the game.
    hid::jc2_mouse_hold_motion(true);
    hid::HostMouse held = focused_mouse();
    held.raw_dx = 3.f;
    held.raw_dy = -2.f;
    hid::jc2_mouse_feed(held);
    float dx = 0, dy = 0;
    hid::jc2_mouse_take_look(&dx, &dy);
    CHECK(near(dx, 3.f) && near(dy, -2.f));
    hid::jc2_mouse_inject(10.f, -5.f);
    hid::jc2_mouse_hold_motion(false);
    (void)hid::jc2_mouse_take_look(&dx, &dy);   // clear
}

NXTEST(mouse_click_deferral_and_cancel_protocol) {
    // Each verdict bumps the generation; a waiting click only goes once a newer verdict is in.
    hid::jc2_mouse_defer_clicks(false);
    const uint64_t g0 = hid::jc2_mouse_defer_generation();
    CHECK(!hid::jc2_mouse_clicks_deferred());
    hid::jc2_mouse_defer_clicks(true);
    const uint64_t g1 = hid::jc2_mouse_defer_generation();
    CHECK(g1 == g0 + 1);
    CHECK(hid::jc2_mouse_clicks_deferred());
    hid::jc2_mouse_defer_clicks(false);
    CHECK(!hid::jc2_mouse_clicks_deferred());
    CHECK(hid::jc2_mouse_defer_generation() == g1 + 1);

    // A cancelled click is dropped once.
    hid::jc2_mouse_cancel_clicks();
    CHECK(hid::jc2_mouse_take_click_cancel());
    CHECK(!hid::jc2_mouse_take_click_cancel());

    // Off mode never asks for the pointer, even if a layer requested it.
    hid::jc2_mouse_set_mode(hid::Jc2MouseMode::Off);
    hid::jc2_mouse_request(true);
    CHECK(!hid::jc2_mouse_requested());
    CHECK(!hid::jc2_mouse_wants_pointer());
    hid::jc2_mouse_request(false);
    hid::jc2_mouse_set_mode(hid::Jc2MouseMode::Auto);
}
