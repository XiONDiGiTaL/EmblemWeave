// SPDX-License-Identifier: GPL-3.0-or-later
// Play mode, native mouse path end to end: synthetic SDL mouse events travel platform -> input queue -> play's frame-boundary hook ->
// pointer state and hid input source. Also checks several mice, focus loss, window resizes, layer buttons / stick, and that a
// controller and keyboard keep working beside the mouse. No hardware or physical mouse movement is needed.
#include "test_framework.h"

#include <SDL3/SDL.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/hooks.h"
#include "nxrt/input.h"
#include "nxrt/input_source.h"
#include "nxrt/jc2_mouse.h"
#include "nxrt/platform.h"
#include "nxrt/play.h"
#include "play/menu_mouse.h"

NXTEST_GROUP(native_mouse_live)

namespace {

namespace hid = nxrt::hid;
namespace input = nxrt::input;
namespace platform = nxrt::platform;
namespace play = nxrt::play;
namespace mm = nxrt::play::mm;

constexpr uint64_t kBase = 0x5B00000000ull;
constexpr uint64_t kUpdate = 0x5d170;   // fortunesweave_game.cpp: kPresentWrapper (GamePlay::frame_update)

struct Pad {
    SDL_JoystickID id = 0;
    SDL_Joystick* joy = nullptr;
} g_pad;

bool pad_listed(uint32_t id) {
    input::GamepadInfo info[8];
    const size_t n = input::gamepad_list(info, 8);
    for (size_t k = 0; k < n; ++k) {
        if (info[k].id == id) return true;
    }
    return false;
}

bool setup() {
    static bool done = false, ok = false;
    if (done) return ok;
    done = true;
    const auto dir = std::filesystem::temp_directory_path() / "nxrt_native_mouse_live_test";
    std::filesystem::create_directories(dir);
    nxrt::config_set("play", "controls", (dir / "controls.ini").string().c_str());
    nxrt::config_set("play", "game_base", "0x5B00000000");
    nxrt::config_set("gfx", "hidden", "1");
    if (!platform::init()) return false;
    platform::WindowDesc d;
    d.width = 1280;
    d.height = 720;
    d.hidden = true;
    if (!platform::create_window(d)) return false;
    play::load();
    play::StartOptions o;
    o.overlay = false;
    o.window = true;
    if (!play::start(o)) return false;

    SDL_VirtualJoystickDesc vd;
    SDL_INIT_INTERFACE(&vd);
    vd.type = SDL_JOYSTICK_TYPE_GAMEPAD;
    vd.naxes = SDL_GAMEPAD_AXIS_COUNT;
    vd.nbuttons = SDL_GAMEPAD_BUTTON_COUNT;
    vd.vendor_id = 0x045E;
    vd.product_id = 0x028E;
    vd.name = "nxrt native mouse coexist pad";
    g_pad.id = SDL_AttachVirtualJoystick(&vd);
    if (!g_pad.id) return false;
    g_pad.joy = SDL_OpenJoystick(g_pad.id);
    if (!g_pad.joy) return false;
    for (int i = 0; i < 100; ++i) {
        platform::pump_events();
        if (pad_listed(g_pad.id)) break;
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    if (!pad_listed(g_pad.id)) return false;
    // One frame so the pad is open in play mode too.
    ::Ctx c{};
    nx_hook_entry(&c, kBase + kUpdate);
    ok = true;
    return ok;
}

void set_pad_button(SDL_GamepadButton b, bool down) { SDL_SetJoystickVirtualButton(g_pad.joy, static_cast<int>(b), down); }

void release_pad() {
    for (int b = 0; b < SDL_GAMEPAD_BUTTON_COUNT; ++b) set_pad_button(static_cast<SDL_GamepadButton>(b), false);
    for (int a = 0; a < SDL_GAMEPAD_AXIS_COUNT; ++a) SDL_SetJoystickVirtualAxis(g_pad.joy, static_cast<int>(a), 0);
    SDL_SetJoystickVirtualAxis(g_pad.joy, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, -32768);
    SDL_SetJoystickVirtualAxis(g_pad.joy, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, -32768);
}

// One frame boundary (pumps SDL, drains events, updates the pointer and the hid source), then what hid would read.
hid::InputSnapshot sample() {
    SDL_UpdateJoysticks();
    ::Ctx c{};
    nx_hook_entry(&c, kBase + kUpdate);
    hid::InputSnapshot s;
    auto src = hid::input_source();
    if (src) src->poll(s);
    return s;
}

SDL_WindowID window_id() { return SDL_GetWindowID(static_cast<SDL_Window*>(platform::native_window())); }

float window_density() {
    SDL_Window* win = static_cast<SDL_Window*>(platform::native_window());
    int ww = 0, wh = 0, pw = 0, ph = 0;
    if (!win || !SDL_GetWindowSize(win, &ww, &wh) || !SDL_GetWindowSizeInPixels(win, &pw, &ph) || ww <= 0) return 1.0f;
    return static_cast<float>(pw) / static_cast<float>(ww);
}

bool push_mouse_device(Uint32 type, uint32_t id) {
    SDL_Event ev{};
    ev.type = type;
    ev.mdevice.timestamp = SDL_GetTicksNS();
    ev.mdevice.which = id;
    return SDL_PushEvent(&ev);
}

bool push_motion(uint32_t which, float x, float y, float dx, float dy) {
    SDL_Event ev{};
    ev.type = SDL_EVENT_MOUSE_MOTION;
    ev.motion.timestamp = SDL_GetTicksNS();
    ev.motion.windowID = window_id();
    ev.motion.which = which;
    ev.motion.x = x;
    ev.motion.y = y;
    ev.motion.xrel = dx;
    ev.motion.yrel = dy;
    return SDL_PushEvent(&ev);
}

bool push_button(uint32_t which, uint8_t button, bool down, float x, float y) {
    SDL_Event ev{};
    ev.type = down ? SDL_EVENT_MOUSE_BUTTON_DOWN : SDL_EVENT_MOUSE_BUTTON_UP;
    ev.button.timestamp = SDL_GetTicksNS();
    ev.button.windowID = window_id();
    ev.button.which = which;
    ev.button.button = button;
    ev.button.down = down;
    ev.button.clicks = 1;
    ev.button.x = x;
    ev.button.y = y;
    return SDL_PushEvent(&ev);
}

bool push_wheel(uint32_t which, float dx, float dy) {
    SDL_Event ev{};
    ev.type = SDL_EVENT_MOUSE_WHEEL;
    ev.wheel.timestamp = SDL_GetTicksNS();
    ev.wheel.windowID = window_id();
    ev.wheel.which = which;
    ev.wheel.x = dx;
    ev.wheel.y = dy;
    return SDL_PushEvent(&ev);
}

bool push_focus(bool gained) {
    SDL_Event ev{};
    ev.type = gained ? SDL_EVENT_WINDOW_FOCUS_GAINED : SDL_EVENT_WINDOW_FOCUS_LOST;
    ev.window.timestamp = SDL_GetTicksNS();
    ev.window.windowID = window_id();
    return SDL_PushEvent(&ev);
}

bool push_key(SDL_Scancode scancode, SDL_Keycode key, bool down) {
    SDL_Event ev{};
    ev.type = down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP;
    ev.key.timestamp = SDL_GetTicksNS();
    ev.key.windowID = window_id();
    ev.key.scancode = scancode;
    ev.key.key = key;
    ev.key.down = down;
    return SDL_PushEvent(&ev);
}

bool near(float a, float b, float eps = 1e-2f) { return std::fabs(a - b) <= eps; }

}  // namespace

NXTEST(mouse_moves_pointer_and_buttons_wheel_through_play) {
    REQUIRE(setup());
    (void)sample();
    const uint32_t id = 0x7F000011u;
    const float d = window_density();

    REQUIRE(push_motion(id, 320.f, 180.f, 1.f, -1.f));
    sample();
    CHECK(near(mm::pointer().x(), 320.f * d));
    CHECK(near(mm::pointer().y(), 180.f * d));
    CHECK(mm::pointer().has_moved());

    // Left, middle and right buttons reach the pointer state and let go again.
    REQUIRE(push_button(id, 1, true, 320.f, 180.f));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_button(id, 2, true, 320.f, 180.f));
    sample();
    CHECK(mm::pointer().mid_held());
    REQUIRE(push_button(id, 2, false, 320.f, 180.f));
    sample();
    CHECK(!mm::pointer().mid_held());
    CHECK(mm::pointer().held());
    REQUIRE(push_button(id, 1, false, 320.f, 180.f));
    sample();
    CHECK(!mm::pointer().held());
    REQUIRE(push_button(id, 3, true, 320.f, 180.f));
    sample();
    REQUIRE(push_button(id, 3, false, 320.f, 180.f));
    sample();
    CHECK(!mm::pointer().held());

    // The wheel passes through play without leaving a pointer button down.
    REQUIRE(push_wheel(id, 0.f, 1.f));
    sample();
    REQUIRE(push_wheel(id, 0.f, -1.f));
    sample();
    CHECK(!mm::pointer().held() && !mm::pointer().mid_held());
}

NXTEST(multiple_mice_do_not_cancel_or_stick_buttons) {
    REQUIRE(setup());
    (void)sample();
    const uint32_t a = 0x7F000021u, b = 0x7F000022u;

    // Two mice hold the left button: releasing one keeps it held; only the last release lets go.
    REQUIRE(push_button(a, 1, true, 100.f, 100.f));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_button(b, 1, true, 200.f, 100.f));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_button(a, 1, false, 100.f, 100.f));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_button(b, 1, false, 200.f, 100.f));
    sample();
    CHECK(!mm::pointer().held());

    // Unplugging a mouse while its button is down lets go of it (no stuck button)...
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, a));
    sample();
    REQUIRE(push_button(a, 1, true, 100.f, 100.f));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, a));
    sample();
    CHECK(!mm::pointer().held());

    // ... but another mouse still holding the same button keeps it held.
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, a));
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, b));
    sample();
    REQUIRE(push_button(a, 1, true, 100.f, 100.f));
    REQUIRE(push_button(b, 1, true, 200.f, 100.f));
    sample();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, a));
    sample();
    CHECK(mm::pointer().held());
    REQUIRE(push_button(b, 1, false, 200.f, 100.f));
    sample();
    CHECK(!mm::pointer().held());
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, b));
    sample();
}

NXTEST(focus_loss_clears_buttons_and_mouse_works_after_regain) {
    REQUIRE(setup());
    (void)sample();
    const uint32_t id = 0x7F000031u;

    REQUIRE(push_button(id, 1, true, 300.f, 200.f));
    REQUIRE(push_button(id, 2, true, 300.f, 200.f));
    sample();
    CHECK(mm::pointer().held() && mm::pointer().mid_held());

    REQUIRE(push_focus(false));
    sample();
    CHECK(!mm::pointer().held());
    CHECK(!mm::pointer().mid_held());
    // The physical button is still down on the host, but the game must not see it as held until a fresh press after focus returns.
    REQUIRE(push_focus(true));
    sample();
    CHECK(!mm::pointer().held());

    // Pointer motion works again after focus returns.
    const float d = window_density();
    REQUIRE(push_motion(id, 420.f, 210.f, 0.f, 0.f));
    sample();
    CHECK(near(mm::pointer().x(), 420.f * d));
    CHECK(near(mm::pointer().y(), 210.f * d));
    REQUIRE(push_button(id, 1, false, 420.f, 210.f));
    REQUIRE(push_button(id, 2, false, 420.f, 210.f));
    sample();
}

NXTEST(controller_and_keyboard_keep_working_beside_the_mouse) {
    REQUIRE(setup());
    release_pad();
    (void)sample();
    const uint32_t id = 0x7F000041u;

    set_pad_button(SDL_GAMEPAD_BUTTON_SOUTH, true);
    hid::InputSnapshot s = sample();
    CHECK(s.npad[0].connected);
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnA)) != 0);

    // Mouse hot-plug, motion, buttons and wheel: the pad's held button stays, and no controller is opened or closed.
    const size_t pads_before = input::gamepad_count();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, id));
    REQUIRE(push_motion(id, 100.f, 100.f, 4.f, 4.f));
    REQUIRE(push_button(id, 1, true, 100.f, 100.f));
    REQUIRE(push_wheel(id, 0.f, 1.f));
    REQUIRE(push_button(id, 1, false, 100.f, 100.f));
    s = sample();
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnA)) != 0);
    CHECK_EQ(input::gamepad_count(), pads_before);
    CHECK(pad_listed(g_pad.id));

    // Keyboard input arrives too and does not clear the pad or the mouse state.
    const uint64_t events_before = play::stats().events;
    REQUIRE(push_key(SDL_SCANCODE_A, SDLK_A, true));
    s = sample();
    CHECK(play::stats().events > events_before);
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnA)) != 0);
    REQUIRE(push_key(SDL_SCANCODE_A, SDLK_A, false));
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, id));
    sample();

    release_pad();
    s = sample();
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnA)) == 0);
    CHECK(s.npad[0].connected);
}

NXTEST(layer_buttons_and_stick_reach_the_pad_snapshot) {
    REQUIRE(setup());
    release_pad();
    (void)sample();

    hid::jc2_mouse_layer_buttons(hid::btn(hid::kBtnB));
    hid::jc2_mouse_layer_stick(0.5f, -0.25f);
    hid::InputSnapshot s = sample();
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnB)) != 0);
    CHECK(s.npad[0].right.x > 10000);
    CHECK(s.npad[0].right.y < -5000);

    hid::jc2_mouse_layer_buttons(0);
    hid::jc2_mouse_layer_stick(0.f, 0.f);
    s = sample();
    CHECK((s.npad[0].buttons & hid::btn(hid::kBtnB)) == 0);
    CHECK(std::abs(s.npad[0].right.x) < 100);
    CHECK(std::abs(s.npad[0].right.y) < 100);
}

NXTEST(pointer_coordinates_follow_window_size_and_resize) {
    REQUIRE(setup());
    (void)sample();
    const uint32_t id = 0x7F000051u;

    int pw = 0, ph = 0;
    platform::pixel_size(&pw, &ph);
    REQUIRE(pw > 0 && ph > 0);
    float d = window_density();
    REQUIRE(push_motion(id, 640.f, 360.f, 0.f, 0.f));
    sample();
    CHECK(near(mm::pointer().x(), 640.f * d));
    CHECK(near(mm::pointer().y(), 360.f * d));

    // Resize the window: the next motion is mapped to the new pixel size without an offset or scale error.
    REQUIRE(platform::set_window_size(1024, 576));
    int nw = pw, nh = ph;
    for (int i = 0; i < 100; ++i) {
        platform::pump_events(false);
        platform::pixel_size(&nw, &nh);
        if (nw != pw || nh != ph) break;
        platform::pump_events(true, 10);
    }
    sample();
    CHECK(nw > 0 && nh > 0);
    d = window_density();
    REQUIRE(push_motion(id, 512.f, 288.f, 0.f, 0.f));
    sample();
    CHECK(near(mm::pointer().x(), 512.f * d));
    CHECK(near(mm::pointer().y(), 288.f * d));
}
