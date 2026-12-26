// SPDX-License-Identifier: GPL-3.0-or-later
// Native mouse devices and events (src/gfx/platform.cpp, src/gfx/input.cpp): detection at start, hot-plug, several mice, motion,
// buttons, wheel, focus events, coexistence with keyboard and gamepads, and pointer coordinates across window shapes.
// Hidden windows only (NXRT_GFX_HIDDEN=1); no physical mouse movement is needed.
#include "test_framework.h"

#include <SDL3/SDL.h>

#include <algorithm>
#include <cmath>
#include <cstring>
#include <string>
#include <vector>

#include "nxrt/input.h"
#include "nxrt/platform.h"
#include "play/menu_mouse.h"

NXTEST_GROUP(native_mouse)

namespace {

using nxrt::input::Event;
using nxrt::input::EventType;
namespace platform = nxrt::platform;
namespace input = nxrt::input;
namespace mm = nxrt::play::mm;

bool near(float a, float b, float eps = 1e-3f) { return std::fabs(a - b) <= eps; }

std::vector<Event> drain_all() {
    std::vector<Event> all;
    Event buf[64];
    for (;;) {
        const size_t n = input::queue_drain(buf, 64);
        if (n == 0) break;
        all.insert(all.end(), buf, buf + n);
    }
    return all;
}

// Pumps SDL (and collects every translated input event) until done() holds or timeout_ms passes.
template <class Pred>
bool pump_collect(std::vector<Event>& seen, Pred done, uint64_t timeout_ms) {
    const Uint64 deadline = SDL_GetTicks() + timeout_ms;
    for (;;) {
        platform::pump_events(false);
        const std::vector<Event> batch = drain_all();
        seen.insert(seen.end(), batch.begin(), batch.end());
        if (done()) return true;
        if (SDL_GetTicks() >= deadline) return false;
        platform::pump_events(true, 10);
    }
}

bool pump_for(std::vector<Event>& seen, uint64_t ms) {
    return pump_collect(seen, [] { return false; }, ms);
}

bool has_event(const std::vector<Event>& seen, EventType type, uint32_t mouse_id) {
    for (const Event& e : seen) {
        if (e.type != type) continue;
        if (type == EventType::MouseAdded || type == EventType::MouseRemoved) {
            if (e.u.mouse.id == mouse_id) return true;
        } else {
            return true;
        }
    }
    return false;
}

// SDL and a hidden 640x360 window for the length of one case.
struct Session {
    bool ok = false;
    bool window = false;
    explicit Session(bool with_window = true) {
        ok = platform::init();
        if (ok && with_window) {
            platform::WindowDesc d;
            d.width = 640;
            d.height = 360;
            d.hidden = true;
            window = platform::create_window(d);
        }
    }
    ~Session() {
        platform::destroy_window();
        platform::shutdown();
    }
};

bool has_mouse(uint32_t id) {
    input::MouseInfo infos[16];
    const size_t n = input::mouse_list(infos, 16);
    for (size_t i = 0; i < n; ++i)
        if (infos[i].id == id) return true;
    return false;
}

bool push_mouse_device(Uint32 type, uint32_t id) {
    SDL_Event ev{};
    ev.type = type;
    ev.mdevice.timestamp = SDL_GetTicksNS();
    ev.mdevice.which = id;
    return SDL_PushEvent(&ev);
}

bool push_motion(SDL_WindowID wid, uint32_t which, float x, float y, float dx, float dy) {
    SDL_Event ev{};
    ev.type = SDL_EVENT_MOUSE_MOTION;
    ev.motion.timestamp = SDL_GetTicksNS();
    ev.motion.windowID = wid;
    ev.motion.which = which;
    ev.motion.x = x;
    ev.motion.y = y;
    ev.motion.xrel = dx;
    ev.motion.yrel = dy;
    return SDL_PushEvent(&ev);
}

bool push_button(SDL_WindowID wid, uint32_t which, uint8_t button, bool down, float x, float y) {
    SDL_Event ev{};
    ev.type = down ? SDL_EVENT_MOUSE_BUTTON_DOWN : SDL_EVENT_MOUSE_BUTTON_UP;
    ev.button.timestamp = SDL_GetTicksNS();
    ev.button.windowID = wid;
    ev.button.which = which;
    ev.button.button = button;
    ev.button.down = down;
    ev.button.clicks = 1;
    ev.button.x = x;
    ev.button.y = y;
    return SDL_PushEvent(&ev);
}

bool push_wheel(SDL_WindowID wid, uint32_t which, float dx, float dy) {
    SDL_Event ev{};
    ev.type = SDL_EVENT_MOUSE_WHEEL;
    ev.wheel.timestamp = SDL_GetTicksNS();
    ev.wheel.windowID = wid;
    ev.wheel.which = which;
    ev.wheel.x = dx;
    ev.wheel.y = dy;
    return SDL_PushEvent(&ev);
}

bool push_window_focus(SDL_WindowID wid, bool gained) {
    SDL_Event ev{};
    ev.type = gained ? SDL_EVENT_WINDOW_FOCUS_GAINED : SDL_EVENT_WINDOW_FOCUS_LOST;
    ev.window.timestamp = SDL_GetTicksNS();
    ev.window.windowID = wid;
    return SDL_PushEvent(&ev);
}

// Window pixel density of the hidden window: drawable pixels over SDL window units.
float window_density(SDL_Window* win) {
    int ww = 0, wh = 0, pw = 0, ph = 0;
    if (!win || !SDL_GetWindowSize(win, &ww, &wh) || !SDL_GetWindowSizeInPixels(win, &pw, &ph) || ww <= 0) return 1.0f;
    return static_cast<float>(pw) / static_cast<float>(ww);
}

mm::Geometry geom(int win_w, int win_h, int render_w, int render_h, double display_aspect = 0, bool keep_aspect = true) {
    mm::Geometry g;
    g.win_w = win_w;
    g.win_h = win_h;
    g.render_w = render_w;
    g.render_h = render_h;
    g.display_aspect = display_aspect;
    g.keep_aspect = keep_aspect;
    return g;
}

}  // namespace

// ---- (1) detection and initialisation at startup ---------------------------------------------------------------------

NXTEST(mouse_detection_at_startup_lists_sdl_mice) {
    Session s;
    REQUIRE(s.ok);

    // Every mouse SDL reports at start is registered before the first event pump.
    int count = 0;
    SDL_MouseID* ids = SDL_GetMice(&count);
    REQUIRE(count >= 0);
    const size_t listed = input::mouse_count();
    CHECK_EQ(listed, static_cast<size_t>(count));
    input::MouseInfo infos[16];
    const size_t n = input::mouse_list(infos, 16);
    CHECK_EQ(n, std::min(listed, size_t{16}));
    for (int i = 0; i < count && i < 16; ++i) {
        bool found = false;
        for (size_t k = 0; k < n; ++k) {
            if (infos[k].id != static_cast<uint32_t>(ids[i])) continue;
            found = true;
            CHECK(std::strlen(infos[k].name) > 0);
            const char* sdl = SDL_GetMouseNameForID(ids[i]);
            if (sdl) CHECK_EQ(std::string(infos[k].name), std::string(sdl));
        }
        CHECK(found);
    }
    SDL_free(ids);

    // Null and short output buffers behave like the gamepad listing.
    CHECK_EQ(input::mouse_list(nullptr, 4), static_cast<size_t>(0));
    input::MouseInfo one{};
    CHECK_EQ(input::mouse_list(&one, 1), std::min(listed, size_t{1}));

    // SDL's own ADDED notifications for the mice present at start must not duplicate the entries.
    std::vector<Event> seen;
    pump_for(seen, 150);
    CHECK_EQ(input::mouse_count(), listed);

    // Shutdown drops the mouse table (and the gamepad table) so a new init starts clean.
    platform::destroy_window();
    platform::shutdown();
    CHECK_EQ(input::mouse_count(), static_cast<size_t>(0));
    CHECK_EQ(input::gamepad_count(), static_cast<size_t>(0));
}

// ---- (2) connection, disconnection, reconnection and several mice -----------------------------------------------------

NXTEST(mouse_hotplug_add_remove_reconnect_and_multiple) {
    Session s;
    REQUIRE(s.ok);
    std::vector<Event> seen;
    pump_for(seen, 120);
    input::queue_clear();
    const size_t base = input::mouse_count();
    const size_t pads_before = input::gamepad_count();
    const uint32_t a = 0x7F000001u, b = 0x7F000002u, bogus = 0x7F0000FFu;

    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, a));
    CHECK(pump_collect(seen, [&] { return has_event(seen, EventType::MouseAdded, a); }, 2000));
    CHECK_EQ(input::mouse_count(), base + 1);
    CHECK(has_mouse(a));

    // A second ADDED for a mouse already listed changes nothing and is not announced twice.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, a));
    pump_for(seen, 80);
    CHECK_EQ(input::mouse_count(), base + 1);
    CHECK(!has_event(seen, EventType::MouseAdded, a));
    CHECK(!has_event(seen, EventType::MouseRemoved, a));

    // A second mouse is listed beside the first.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, b));
    CHECK(pump_collect(seen, [&] { return has_event(seen, EventType::MouseAdded, b); }, 2000));
    CHECK_EQ(input::mouse_count(), base + 2);
    CHECK(has_mouse(a) && has_mouse(b));

    // Removing one leaves the other.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, a));
    CHECK(pump_collect(seen, [&] { return has_event(seen, EventType::MouseRemoved, a); }, 2000));
    CHECK_EQ(input::mouse_count(), base + 1);
    CHECK(!has_mouse(a) && has_mouse(b));

    // Reconnecting the same id lists it again.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, a));
    CHECK(pump_collect(seen, [&] { return has_event(seen, EventType::MouseAdded, a); }, 2000));
    CHECK_EQ(input::mouse_count(), base + 2);
    CHECK(has_mouse(a));

    // A removal for an id never listed is ignored.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, bogus));
    pump_for(seen, 80);
    CHECK_EQ(input::mouse_count(), base + 2);
    CHECK(!has_event(seen, EventType::MouseRemoved, bogus));

    // Both removed: back to the mice of the machine, and no gamepad state was opened or closed.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, a));
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, b));
    CHECK(pump_collect(seen, [&] {
        return has_event(seen, EventType::MouseRemoved, a) && has_event(seen, EventType::MouseRemoved, b);
    }, 2000));
    CHECK_EQ(input::mouse_count(), base);
    CHECK(!has_mouse(a) && !has_mouse(b));
    CHECK_EQ(input::gamepad_count(), pads_before);
}

// ---- (3) pointer motion, buttons and wheel ---------------------------------------------------------------------------

NXTEST(mouse_motion_buttons_and_wheel_events) {
    Session s;
    REQUIRE(s.ok);
    REQUIRE(s.window);
    REQUIRE(platform::set_relative_mouse(false));
    std::vector<Event> seen;
    pump_for(seen, 80);
    input::queue_clear();

    SDL_Window* win = static_cast<SDL_Window*>(platform::native_window());
    const SDL_WindowID wid = SDL_GetWindowID(win);
    const float d = window_density(win);
    const uint32_t id = 0x7F000003u;

    seen.clear();
    REQUIRE(push_motion(wid, id, 123.5f, 45.25f, 0.f, 0.f));
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [](const Event& e) { return e.type == EventType::MouseMotion; });
    }, 2000));
    bool motion_ok = false;
    for (const Event& e : seen) {
        if (e.type != EventType::MouseMotion) continue;
        motion_ok = e.u.motion.which == id && near(e.u.motion.dx, 0.f) && near(e.u.motion.dy, 0.f) && near(e.u.motion.x, 123.5f * d) &&
                    near(e.u.motion.y, 45.25f * d) && (e.flags & input::kFlagRelative) == 0;
    }
    CHECK(motion_ok);

    // Left (1), middle (2) and right (3) buttons: press and release, each with the mouse id and coordinates.
    for (uint8_t button : {uint8_t{1}, uint8_t{2}, uint8_t{3}}) {
        seen.clear();
        REQUIRE(push_button(wid, id, button, true, 200.f, 100.f));
        CHECK(pump_collect(seen, [&] {
            return std::any_of(seen.begin(), seen.end(), [button](const Event& e) {
                return e.type == EventType::MouseButtonDown && e.u.button.button == button;
            });
        }, 2000));
        bool down_ok = false;
        for (const Event& e : seen) {
            if (e.type == EventType::MouseButtonDown && e.u.button.button == button)
                down_ok = e.u.button.which == id && e.u.button.clicks == 1 && near(e.u.button.x, 200.f * d) && near(e.u.button.y, 100.f * d);
        }
        CHECK(down_ok);

        seen.clear();
        REQUIRE(push_button(wid, id, button, false, 201.f, 101.f));
        CHECK(pump_collect(seen, [&] {
            return std::any_of(seen.begin(), seen.end(), [button](const Event& e) {
                return e.type == EventType::MouseButtonUp && e.u.button.button == button;
            });
        }, 2000));
        bool up_ok = false;
        for (const Event& e : seen) {
            if (e.type == EventType::MouseButtonUp && e.u.button.button == button)
                up_ok = e.u.button.which == id && near(e.u.button.x, 201.f * d) && near(e.u.button.y, 101.f * d);
        }
        CHECK(up_ok);
    }

    // Wheel: both axes, with the mouse id.
    seen.clear();
    REQUIRE(push_wheel(wid, id, -1.f, 2.f));
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [](const Event& e) { return e.type == EventType::MouseWheel; });
    }, 2000));
    bool wheel_ok = false;
    for (const Event& e : seen) {
        if (e.type == EventType::MouseWheel) wheel_ok = e.u.wheel.which == id && near(e.u.wheel.dx, -1.f) && near(e.u.wheel.dy, 2.f);
    }
    CHECK(wheel_ok);
}

// ---- (4) focus loss / regain and relative mode -----------------------------------------------------------------------

NXTEST(mouse_focus_events_and_relative_motion) {
    Session s;
    REQUIRE(s.ok);
    REQUIRE(s.window);
    std::vector<Event> seen;
    pump_for(seen, 80);
    input::queue_clear();

    SDL_Window* win = static_cast<SDL_Window*>(platform::native_window());
    const SDL_WindowID wid = SDL_GetWindowID(win);
    const uint32_t id = 0x7F000003u;

    // Focus loss and regain reach the input queue in order.
    seen.clear();
    REQUIRE(push_window_focus(wid, false));
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [](const Event& e) { return e.type == EventType::WindowFocusLost; });
    }, 2000));
    REQUIRE(push_window_focus(wid, true));
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [](const Event& e) { return e.type == EventType::WindowFocusGained; });
    }, 2000));

    // Relative (raw) motion: raw deltas reach both the event and the per-frame delta accumulator.
    REQUIRE(platform::set_relative_mouse(true));
    platform::pump_events(false);
    input::queue_clear();
    (void)input::mouse_delta_take();
    seen.clear();
    REQUIRE(push_motion(wid, id, 10.f, 20.f, 6.5f, -4.25f));
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [](const Event& e) {
            return e.type == EventType::MouseMotion && (e.flags & input::kFlagRelative) != 0;
        });
    }, 2000));
    bool relative_ok = false;
    for (const Event& e : seen) {
        if (e.type == EventType::MouseMotion && (e.flags & input::kFlagRelative) != 0)
            relative_ok = e.u.motion.which == id && near(e.u.motion.dx, 6.5f) && near(e.u.motion.dy, -4.25f);
    }
    CHECK(relative_ok);
    const input::MouseDelta delta = input::mouse_delta_take();
    CHECK(delta.events >= 1);
    CHECK(delta.dx >= 6.5 - 1e-6);
    CHECK(delta.dy <= -4.25 + 1e-6);
    REQUIRE(platform::set_relative_mouse(false));
}

// ---- (5) keyboard and controller remain available beside mice --------------------------------------------------------

NXTEST(mouse_keyboard_and_gamepad_coexist) {
    Session s;
    REQUIRE(s.ok);
    REQUIRE(s.window);
    std::vector<Event> seen;
    pump_for(seen, 120);
    input::queue_clear();
    const size_t mice_before = input::mouse_count();
    const size_t pads_before = input::gamepad_count();

    SDL_VirtualJoystickDesc desc;
    SDL_INIT_INTERFACE(&desc);
    desc.type = static_cast<Uint16>(SDL_JOYSTICK_TYPE_GAMEPAD);
    desc.naxes = static_cast<Uint16>(SDL_GAMEPAD_AXIS_COUNT);
    desc.nbuttons = static_cast<Uint16>(SDL_GAMEPAD_BUTTON_COUNT);
    desc.button_mask = (1u << SDL_GAMEPAD_BUTTON_COUNT) - 1u;
    desc.axis_mask = (1u << SDL_GAMEPAD_AXIS_COUNT) - 1u;
    desc.name = "nxrt mouse coexist pad";
    const SDL_JoystickID pad = SDL_AttachVirtualJoystick(&desc);
    REQUIRE(pad != 0);
    seen.clear();
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [pad](const Event& e) {
            return e.type == EventType::GamepadAdded && e.u.gamepad.id == static_cast<uint32_t>(pad);
        });
    }, 3000));
    CHECK_EQ(input::gamepad_count(), pads_before + 1);

    SDL_Window* win = static_cast<SDL_Window*>(platform::native_window());
    const SDL_WindowID wid = SDL_GetWindowID(win);
    const uint32_t mouse_id = 0x7F000004u;

    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_ADDED, mouse_id));
    REQUIRE(push_motion(wid, mouse_id, 50.f, 60.f, 0.f, 0.f));
    REQUIRE(push_button(wid, mouse_id, 1, true, 50.f, 60.f));
    REQUIRE(push_button(wid, mouse_id, 1, false, 50.f, 60.f));
    SDL_Event key{};
    key.type = SDL_EVENT_KEY_DOWN;
    key.key.timestamp = SDL_GetTicksNS();
    key.key.windowID = wid;
    key.key.scancode = SDL_SCANCODE_A;
    key.key.key = SDLK_A;
    key.key.down = true;
    REQUIRE(SDL_PushEvent(&key));
    pump_for(seen, 150);

    bool mouse_added = false, motion = false, down = false, up = false, key_down = false;
    for (const Event& e : seen) {
        if (e.type == EventType::MouseAdded && e.u.mouse.id == mouse_id) mouse_added = true;
        if (e.type == EventType::MouseMotion && e.u.motion.which == mouse_id) motion = true;
        if (e.type == EventType::MouseButtonDown && e.u.button.which == mouse_id) down = true;
        if (e.type == EventType::MouseButtonUp && e.u.button.which == mouse_id) up = true;
        if (e.type == EventType::KeyDown && e.u.key.scancode == SDL_SCANCODE_A) key_down = true;
    }
    CHECK(mouse_added && motion && down && up && key_down);
    CHECK_EQ(input::mouse_count(), mice_before + 1);
    CHECK_EQ(input::gamepad_count(), pads_before + 1);       // mouse events opened or closed no gamepad
    {
        input::GamepadInfo infos[8];
        const size_t n = input::gamepad_list(infos, 8);
        bool found = false;
        for (size_t i = 0; i < n; ++i) {
            if (infos[i].id == static_cast<uint32_t>(pad) && std::strcmp(infos[i].name, "nxrt mouse coexist pad") == 0) found = true;
        }
        CHECK(found);
    }

    // Removing the mouse again keeps the pad listed and the keyboard events flowing.
    seen.clear();
    REQUIRE(push_mouse_device(SDL_EVENT_MOUSE_REMOVED, mouse_id));
    key.type = SDL_EVENT_KEY_UP;
    key.key.timestamp = SDL_GetTicksNS();
    key.key.down = false;
    REQUIRE(SDL_PushEvent(&key));
    pump_for(seen, 150);
    bool removed = false, key_up = false;
    for (const Event& e : seen) {
        if (e.type == EventType::MouseRemoved && e.u.mouse.id == mouse_id) removed = true;
        if (e.type == EventType::KeyUp && e.u.key.scancode == SDL_SCANCODE_A) key_up = true;
    }
    CHECK(removed && key_up);
    CHECK_EQ(input::gamepad_count(), pads_before + 1);
    CHECK_EQ(input::mouse_count(), mice_before);

    REQUIRE(SDL_DetachVirtualJoystick(pad));
    seen.clear();
    CHECK(pump_collect(seen, [&] {
        return std::any_of(seen.begin(), seen.end(), [pad](const Event& e) {
            return e.type == EventType::GamepadRemoved && e.u.gamepad.id == static_cast<uint32_t>(pad);
        });
    }, 3000));
    CHECK_EQ(input::gamepad_count(), pads_before);
}

// ---- (6) coordinate conversion at window sizes, aspect ratios and letterboxing ----------------------------------------

NXTEST(mouse_coordinates_window_sizes_aspect_and_letterboxing) {
    float u = 0, v = 0;
    bool inside = false;

    // 16:9 window at three sizes: the centre and corners map to the same picture point and stay inside.
    for (const auto [ww, wh] : {std::pair{1280, 720}, std::pair{1920, 1080}, std::pair{640, 360}}) {
        const mm::Geometry g = geom(ww, wh, 1920, 1080);
        const mm::Rect r = mm::picture_rect(g);
        CHECK(near(static_cast<float>(r.w), static_cast<float>(ww), 0.01f) && near(static_cast<float>(r.h), static_cast<float>(wh), 0.01f));
        mm::window_to_picture(g, 0.5f * ww, 0.5f * wh, &u, &v, &inside);
        CHECK(near(u, 0.5f) && near(v, 0.5f) && inside);
        mm::window_to_picture(g, 0.f, 0.f, &u, &v, &inside);
        CHECK(near(u, 0.f, 1e-3f) && near(v, 0.f, 1e-3f) && inside);
        mm::window_to_picture(g, static_cast<float>(ww) - 0.05f, static_cast<float>(wh) - 0.05f, &u, &v, &inside);
        CHECK(near(u, 1.f, 1e-3f) && near(v, 1.f, 1e-3f) && inside);
        // The far edge itself is outside the half-open [0, 1) picture range.
        mm::window_to_picture(g, static_cast<float>(ww), static_cast<float>(wh), &u, &v, &inside);
        CHECK(near(u, 1.f, 1e-3f) && near(v, 1.f, 1e-3f) && !inside);
    }

    // 4:3 window with a 16:9 picture and keep-aspect: black bars above and below; the picture is the full width, centred.
    {
        const mm::Geometry g = geom(1024, 768, 1920, 1080);
        const mm::Rect r = mm::picture_rect(g);
        CHECK(near(static_cast<float>(r.w), 1024.f) && near(static_cast<float>(r.h), 576.f));
        CHECK(near(static_cast<float>(r.y), 96.f));
        mm::window_to_picture(g, 512.f, 384.f, &u, &v, &inside);
        CHECK(near(u, 0.5f) && near(v, 0.5f) && inside);
        mm::window_to_picture(g, 512.f, 48.f, &u, &v, &inside);    // in the top bar
        CHECK(v < 0.f && !inside);
        // UI plane: full width, centred vertically, same horizontal fraction.
        float nx = 9, ny = 9;
        bool ui_inside = false;
        mm::window_to_ui(g, 512.f, 384.f, &nx, &ny, &ui_inside);
        CHECK(near(nx, 0.f) && near(ny, 0.f) && ui_inside);
        mm::window_to_ui(g, 512.f, 96.f + 576.f - 0.1f, &nx, &ny, &ui_inside);   // a hair inside the bottom edge of the picture
        CHECK(near(ny, -1.f, 1e-3f) && ui_inside);
    }

    // Ultrawide 2560x1080 picture (64:27) in a 1600x675 window: picture fills the window, no bars, and the picture is 4/3 layouts wide.
    {
        const mm::Geometry g = geom(1600, 675, 2560, 1080);
        const mm::Rect r = mm::picture_rect(g);
        CHECK(near(static_cast<float>(r.x), 0.f) && near(static_cast<float>(r.y), 0.f));
        CHECK(near(static_cast<float>(r.w), 1600.f, 1e-2f) && near(static_cast<float>(r.h), 675.f, 1e-2f));
        const float kx = static_cast<float>((2560.0 / 1080.0) / mm::kUiAspect);
        CHECK(near(kx, 4.f / 3.f, 1e-3f));
        CHECK(near(mm::picture_to_layout(0.5f, kx), 0.5f));
        CHECK(near(mm::picture_to_layout(0.125f, kx), 0.0f, 1e-3f));     // left edge of the centred 16:9 area
        CHECK(near(mm::picture_to_layout(0.875f, kx), 1.0f, 1e-3f));     // right edge
        CHECK(near(mm::picture_to_layout(0.0f, kx), -1.f / 6.f, 1e-3f)); // left side panel
        CHECK(near(mm::picture_to_layout(1.0f, kx), 7.f / 6.f, 1e-3f));  // right side panel
        CHECK(near(mm::layout_to_picture(0.0f, kx), 0.125f, 1e-3f));
        CHECK(near(mm::layout_to_picture(1.0f, kx), 0.875f, 1e-3f));
        CHECK(near(mm::layout_to_picture(mm::picture_to_layout(0.37f, kx), kx), 0.37f));
        float nx = 9, ny = 9;
        bool ui_inside = false;
        mm::window_to_ui(g, 800.f, 337.5f, &nx, &ny, &ui_inside);
        CHECK(near(nx, 0.f) && near(ny, 0.f) && ui_inside);
        mm::window_to_ui(g, 0.f, 337.5f, &nx, &ny, &ui_inside);         // side panel is outside the 16:9 UI
        CHECK(near(nx, -4.f / 3.f, 1e-3f) && !ui_inside);
    }

    // 4:3 picture output in a 16:9 window with keep-aspect: bars left and right, full height.
    {
        const mm::Geometry g = geom(1280, 720, 1024, 768);
        const mm::Rect r = mm::picture_rect(g);
        CHECK(near(static_cast<float>(r.w), 960.f) && near(static_cast<float>(r.h), 720.f) && near(static_cast<float>(r.x), 160.f));
        mm::window_to_picture(g, 640.f, 360.f, &u, &v, &inside);
        CHECK(near(u, 0.5f) && near(v, 0.5f) && inside);
        mm::window_to_picture(g, 40.f, 360.f, &u, &v, &inside);          // in the left bar
        CHECK(u < 0.f && !inside);
    }
}
