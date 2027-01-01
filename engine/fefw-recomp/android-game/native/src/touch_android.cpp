// SPDX-License-Identifier: GPL-3.0-or-later
// On-screen touch controls for the Android game host: a virtual Xbox-layout SDL gamepad driven from
// Java (TouchControlsView through TouchPadNative). Android-only; no desktop build compiles this file.
//
// The pad is attached only after the runtime's platform layer has initialized SDL (checked with
// SDL_WasInit), so platform hints and the normal joystick/gamepad init order are unchanged. While a
// physical controller is connected, or the activity is paused, Java calls setActive(false) and the
// virtual pad is closed and detached so the game sees only the physical controller. Touch state that
// arrives before the attach is kept and applied when the pad attaches.
#include <SDL3/SDL.h>
#include <android/log.h>
#include <jni.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <mutex>

namespace {

constexpr const char* kTag = "EmblemWeaveGame";
constexpr int kControlSouth = 0;
constexpr int kControlEast = 1;
constexpr int kControlWest = 2;
constexpr int kControlNorth = 3;
constexpr int kControlBack = 4;
constexpr int kControlStart = 5;
constexpr int kControlLeftStick = 6;
constexpr int kControlRightStick = 7;
constexpr int kControlLeftShoulder = 8;
constexpr int kControlRightShoulder = 9;
constexpr int kControlLeftTrigger = 10;
constexpr int kControlRightTrigger = 11;
constexpr int kControlDpadUp = 12;
constexpr int kControlDpadDown = 13;
constexpr int kControlDpadLeft = 14;
constexpr int kControlDpadRight = 15;

// g_op_mu serializes attach/detach and every SDL call from JNI, so a detach cannot invalidate the
// handle a button/stick update is using. g_mu guards the state and handle fields and is never held
// while calling into SDL.
std::mutex g_op_mu;
std::mutex g_mu;
bool g_active = true;
SDL_JoystickID g_id = 0;
SDL_Joystick* g_joy = nullptr;
uint64_t g_buttons = 0;  // SDL_GAMEPAD_BUTTON_* bits
Sint16 g_axes[SDL_GAMEPAD_AXIS_COUNT] = {};

void reset_state_locked() {
    g_buttons = 0;
    for (int i = 0; i < SDL_GAMEPAD_AXIS_COUNT; ++i) {
        g_axes[i] = 0;
    }
    g_axes[SDL_GAMEPAD_AXIS_LEFT_TRIGGER] = SDL_JOYSTICK_AXIS_MIN;
    g_axes[SDL_GAMEPAD_AXIS_RIGHT_TRIGGER] = SDL_JOYSTICK_AXIS_MIN;
}

bool control_to_button(int control, int* sdl) {
    switch (control) {
        case kControlSouth: *sdl = SDL_GAMEPAD_BUTTON_SOUTH; return true;
        case kControlEast: *sdl = SDL_GAMEPAD_BUTTON_EAST; return true;
        case kControlWest: *sdl = SDL_GAMEPAD_BUTTON_WEST; return true;
        case kControlNorth: *sdl = SDL_GAMEPAD_BUTTON_NORTH; return true;
        case kControlBack: *sdl = SDL_GAMEPAD_BUTTON_BACK; return true;
        case kControlStart: *sdl = SDL_GAMEPAD_BUTTON_START; return true;
        case kControlLeftStick: *sdl = SDL_GAMEPAD_BUTTON_LEFT_STICK; return true;
        case kControlRightStick: *sdl = SDL_GAMEPAD_BUTTON_RIGHT_STICK; return true;
        case kControlLeftShoulder: *sdl = SDL_GAMEPAD_BUTTON_LEFT_SHOULDER; return true;
        case kControlRightShoulder: *sdl = SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER; return true;
        case kControlDpadUp: *sdl = SDL_GAMEPAD_BUTTON_DPAD_UP; return true;
        case kControlDpadDown: *sdl = SDL_GAMEPAD_BUTTON_DPAD_DOWN; return true;
        case kControlDpadLeft: *sdl = SDL_GAMEPAD_BUTTON_DPAD_LEFT; return true;
        case kControlDpadRight: *sdl = SDL_GAMEPAD_BUTTON_DPAD_RIGHT; return true;
        default: return false;
    }
}

int control_to_trigger_axis(int control) {
    if (control == kControlLeftTrigger) return SDL_GAMEPAD_AXIS_LEFT_TRIGGER;
    if (control == kControlRightTrigger) return SDL_GAMEPAD_AXIS_RIGHT_TRIGGER;
    return -1;
}

Sint16 axis_value(float v) {
    if (!std::isfinite(v)) return 0;
    v = std::clamp(v, -1.0f, 1.0f);
    const double scaled = v < 0.0f ? static_cast<double>(v) * 32768.0 : static_cast<double>(v) * 32767.0;
    long r = std::lround(scaled);
    r = std::clamp(r, -32768L, 32767L);
    return static_cast<Sint16>(r);
}

void apply_all_state(SDL_Joystick* joy, uint64_t buttons, const Sint16* axes) {
    for (int b = 0; b < SDL_GAMEPAD_BUTTON_COUNT && b < 64; ++b) {
        SDL_SetJoystickVirtualButton(joy, b, (buttons & (1ULL << b)) != 0);
    }
    for (int a = 0; a < SDL_GAMEPAD_AXIS_COUNT; ++a) {
        SDL_SetJoystickVirtualAxis(joy, a, axes[a]);
    }
    SDL_UpdateJoysticks();
}

bool sdl_joystick_ready() {
    // SDL_InitSubSystem sets the JOYSTICK refcount before SDL_InitJoysticks() finishes and the
    // GAMEPAD refcount only after it has finished, so both flags mean the subsystem is usable.
    return SDL_WasInit(SDL_INIT_JOYSTICK) != 0 && SDL_WasInit(SDL_INIT_GAMEPAD) != 0;
}

// g_op_mu must be held and sdl_joystick_ready() must be true.
bool attach_locked() {
    uint64_t buttons = 0;
    Sint16 axes[SDL_GAMEPAD_AXIS_COUNT] = {};
    {
        std::lock_guard<std::mutex> lock(g_mu);
        if (g_joy) return true;
        // Keep buttons/sticks recorded before the attach: a touch held while the retry waits for
        // platform::init() must take effect as soon as the virtual pad exists.
        buttons = g_buttons;
        std::memcpy(axes, g_axes, sizeof(axes));
    }
    SDL_VirtualJoystickDesc desc;
    SDL_INIT_INTERFACE(&desc);
    desc.type = SDL_JOYSTICK_TYPE_GAMEPAD;
    desc.naxes = SDL_GAMEPAD_AXIS_COUNT;
    desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT;
    desc.vendor_id = 0x045E;  // Xbox 360 pad ids: SDL names the face buttons A (south), B (east), X (west), Y (north)
    desc.product_id = 0x028E;
    desc.name = "EmblemWeave Touch";
    const SDL_JoystickID id = SDL_AttachVirtualJoystick(&desc);
    if (!id) {
        __android_log_print(ANDROID_LOG_WARN, kTag, "touch pad: SDL_AttachVirtualJoystick failed: %s", SDL_GetError());
        return false;
    }
    SDL_Joystick* joy = SDL_OpenJoystick(id);
    if (!joy) {
        __android_log_print(ANDROID_LOG_WARN, kTag, "touch pad: SDL_OpenJoystick failed: %s", SDL_GetError());
        SDL_DetachVirtualJoystick(id);
        SDL_UpdateJoysticks();
        return false;
    }
    {
        std::lock_guard<std::mutex> lock(g_mu);
        g_id = id;
        g_joy = joy;
    }
    apply_all_state(joy, buttons, axes);
    __android_log_print(ANDROID_LOG_INFO, kTag, "touch pad attached: virtual Xbox pad id=%u", static_cast<unsigned>(id));
    return true;
}

// g_op_mu must be held and sdl_joystick_ready() must be true.
void detach_locked() {
    SDL_Joystick* joy = nullptr;
    SDL_JoystickID id = 0;
    {
        std::lock_guard<std::mutex> lock(g_mu);
        joy = g_joy;
        id = g_id;
        g_joy = nullptr;
        g_id = 0;
        reset_state_locked();
    }
    if (joy) SDL_CloseJoystick(joy);
    if (id) SDL_DetachVirtualJoystick(id);
    if (joy || id) SDL_UpdateJoysticks();
    if (id) {
        __android_log_print(ANDROID_LOG_INFO, kTag, "touch pad detached: id=%u", static_cast<unsigned>(id));
    }
}

}  // namespace

extern "C" {

JNIEXPORT jboolean JNICALL Java_com_emblemweave_game_TouchPadNative_nativeIsReady(JNIEnv*, jclass) {
    std::lock_guard<std::mutex> lock(g_mu);
    return g_joy != nullptr ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT void JNICALL Java_com_emblemweave_game_TouchPadNative_nativeSetActive(JNIEnv*, jclass, jboolean active) {
    std::lock_guard<std::mutex> op(g_op_mu);
    const bool want = active == JNI_TRUE;
    {
        std::lock_guard<std::mutex> lock(g_mu);
        g_active = want;
    }
    if (!sdl_joystick_ready()) {
        // SDL is not initialized yet (early start) or has already quit. Only remember the desired
        // state; a stale pad handle after SDL_Quit must not be passed back to SDL. Pending touch
        // state is kept for a later first attach, but cleared when inactive or when a previously
        // attached SDL session has gone away.
        std::lock_guard<std::mutex> lock(g_mu);
        const bool had_pad = g_joy != nullptr || g_id != 0;
        g_joy = nullptr;
        g_id = 0;
        if (!want || had_pad) {
            reset_state_locked();
        }
        return;
    }
    if (want) {
        attach_locked();
    } else {
        detach_locked();
    }
}

JNIEXPORT void JNICALL Java_com_emblemweave_game_TouchPadNative_nativeSetButton(JNIEnv*, jclass, jint control, jboolean down) {
    std::lock_guard<std::mutex> op(g_op_mu);
    const bool pressed = down == JNI_TRUE;
    int sdl = -1;
    int axis = -1;
    if (!control_to_button(control, &sdl)) {
        axis = control_to_trigger_axis(control);
        if (axis < 0) return;
    }
    const bool ready = sdl_joystick_ready();
    SDL_Joystick* joy = nullptr;
    {
        std::lock_guard<std::mutex> lock(g_mu);
        if (sdl >= 0) {
            if (pressed) {
                g_buttons |= (1ULL << sdl);
            } else {
                g_buttons &= ~(1ULL << sdl);
            }
        } else {
            g_axes[axis] = pressed ? SDL_JOYSTICK_AXIS_MAX : SDL_JOYSTICK_AXIS_MIN;
        }
        if (!ready) {
            g_joy = nullptr;
            g_id = 0;
        } else {
            joy = g_joy;
        }
    }
    if (!joy) return;
    if (sdl >= 0) {
        SDL_SetJoystickVirtualButton(joy, sdl, pressed);
    } else {
        SDL_SetJoystickVirtualAxis(joy, axis, pressed ? SDL_JOYSTICK_AXIS_MAX : SDL_JOYSTICK_AXIS_MIN);
    }
    SDL_UpdateJoysticks();
}

JNIEXPORT void JNICALL Java_com_emblemweave_game_TouchPadNative_nativeSetStick(JNIEnv*, jclass, jint stick, jfloat x, jfloat y) {
    if (stick != 0 && stick != 1) return;
    std::lock_guard<std::mutex> op(g_op_mu);
    const Sint16 vx = axis_value(x);
    const Sint16 vy = axis_value(y);
    const int axisX = stick == 0 ? SDL_GAMEPAD_AXIS_LEFTX : SDL_GAMEPAD_AXIS_RIGHTX;
    const int axisY = stick == 0 ? SDL_GAMEPAD_AXIS_LEFTY : SDL_GAMEPAD_AXIS_RIGHTY;
    const bool ready = sdl_joystick_ready();
    SDL_Joystick* joy = nullptr;
    {
        std::lock_guard<std::mutex> lock(g_mu);
        g_axes[axisX] = vx;
        g_axes[axisY] = vy;
        if (!ready) {
            g_joy = nullptr;
            g_id = 0;
        } else {
            joy = g_joy;
        }
    }
    if (!joy) return;
    SDL_SetJoystickVirtualAxis(joy, axisX, vx);
    SDL_SetJoystickVirtualAxis(joy, axisY, vy);
    SDL_UpdateJoysticks();
}

JNIEXPORT void JNICALL Java_com_emblemweave_game_TouchPadNative_nativeReset(JNIEnv*, jclass) {
    std::lock_guard<std::mutex> op(g_op_mu);
    const bool ready = sdl_joystick_ready();
    uint64_t buttons = 0;
    Sint16 axes[SDL_GAMEPAD_AXIS_COUNT] = {};
    SDL_Joystick* joy = nullptr;
    {
        std::lock_guard<std::mutex> lock(g_mu);
        reset_state_locked();
        if (!ready) {
            g_joy = nullptr;
            g_id = 0;
            return;
        }
        joy = g_joy;
        if (!joy) return;
        buttons = g_buttons;
        std::memcpy(axes, g_axes, sizeof(axes));
    }
    apply_all_state(joy, buttons, axes);
}

}  // extern "C"
