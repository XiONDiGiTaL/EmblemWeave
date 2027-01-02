// SPDX-License-Identifier: GPL-3.0-or-later
// Dear ImGui overlay on the Vulkan path (S4b): the settings / developer menu of the PC port. Hidden by default; a key
// (F1, [gfx] overlay_key = any SDL scancode name) toggles it. ImGui is fed from the nxrt input queue (input.h), not from an
// ImGui platform backend, so it works the same with a window and headless. While it is visible and wants the mouse or the
// keyboard, handle_event() returns true and the game must not see the event. Showing the overlay releases the relative mouse
// mode and hiding it restores it.
// Changes made in the menu that touch the swapchain or the window (present mode, fullscreen) are applied by apply_pending(),
// which the frame loop calls before Renderer::begin_frame().
#pragma once
#include <functional>
#include <memory>
#include <string>

#include "nxrt/frame_limiter.h"
#include "nxrt/gfx.h"
#include "nxrt/input.h"

namespace nxrt::gfx {

// Background shader work (S24). The threads that compile pipeline parts publish how many jobs are waiting or running; while there are some
// the overlay shows a small note ("Preparing shaders ..."). Any thread. [nvn] compile_note = true shows the note (off by default).
void set_shader_backlog(int pending);
int shader_backlog();

class Overlay {
public:
    struct Context {
        Device* device = nullptr;
        Renderer* renderer = nullptr;
        FrameLimiter* limiter = nullptr;     // optional: shows and sets the frame cap
        bool has_window = true;              // false: no window controls (headless)
    };
    static std::unique_ptr<Overlay> create(const Context& ctx, std::string* error = nullptr);
    ~Overlay();
    Overlay(const Overlay&) = delete;
    Overlay& operator=(const Overlay&) = delete;

    // Feed every input event here (before the game sees it). Returns true when the overlay consumed it.
    bool handle_event(const input::Event& e);

    void set_visible(bool v);
    bool visible() const;
    void toggle();
    int toggle_scancode() const;             // SDL scancode of the toggle key
    void set_toggle_scancode(int sc);
    // The on-screen keyboard (the software keyboard applet's question, services_api.h swkbdui): drawn over the game whenever a question is
    // open, menu or not (the menu is not drawn meanwhile). While it is up it takes the keyboard, the mouse and the pad (handle_event returns
    // true for them). Physical keys type into it (needs SDL text input: platform::set_text_input), Enter answers, Escape cancels; the mouse
    // clicks its keys; the pad walks the key grid (d-pad or left stick, with repeat): A types the key, B deletes, Y space, X shift, L/R
    // move the caret, + answers, - cancels. Nothing here depends on the menu being visible.
    bool keyboard_open() const;
    bool blocks_game() const;                // the menu is visible or the on-screen keyboard is open: the game gets no input
    void set_keyboard_abxy(bool by_label);   // how the face buttons are named in the keyboard's help line (play settings label_abxy)
    // The merged pad of this poll (Switch buttons after the player's mapping, left stick -32767..32767, up = +), before it is held back
    // from the game. Returns the buttons the game must not see: all while the keyboard is open, then those still held from the press
    // that closed it until they are released. Call it on every pad poll.
    uint64_t set_keyboard_pad(uint64_t buttons, int lx, int ly);
    bool wants_input() const;                // visible and ImGui wants the mouse or keyboard
    bool wants_mouse() const;                // visible and the pointer is over the menu or a widget is being dragged
    bool wants_keyboard() const;             // visible and a text field or navigation has the keyboard
    // (both reflect the last drawn frame: ImGui decides hover while it builds the frame)

    // Extra panels for later streams (settings, dev menu): fn runs inside an ImGui window titled `title` while visible.
    void add_panel(const std::string& title, std::function<void()> fn);
    // A game's own menu: when set, fn is called each visible frame in place of the Diagnostics window and the panels, between NewFrame
    // and Render on the presenting thread; it opens and closes its own windows. request_hide() closes the overlay from inside it.
    void set_menu(std::function<void()> fn);
    // A second menu page with its own open/close scancode (the Save State Manager behind F6). It shares the overlay's ImGui
    // frame, input capture, pad navigation and theme. Pressing the key opens it directly (or switches to it from the main menu)
    // and closes it when it is already showing. F1 switches back to the main menu; B / request_hide closes either.
    // `mods` uses the same bits as save_state::ModBits: 1 Shift, 2 Ctrl, 4 Alt.
    void set_secondary_menu(int scancode, int mods, std::function<void()> fn);
    void set_secondary_binding(int scancode, int mods);
    int secondary_scancode() const;
    int secondary_mods() const;
    bool secondary_active() const;
    void request_hide();
    const Context& context() const;
    // The pad for the menu (Switch buttons after the player's mapping, left stick -32767..32767, up = +), on every pad poll after
    // set_keyboard_pad. The chord ([gfx] overlay_pad, default "minus+plus"; "none" turns it off) shows and hides the overlay. While it is
    // visible the pad drives ImGui's gamepad navigation: A activate, B back, the d-pad and the left stick move, L / R and ZL / ZR are the
    // shoulders (X, Y, + and - are not passed on). Returns the buttons the game must not see: all while visible, then those still held from
    // the press that closed it until they are released.
    uint64_t set_menu_pad(uint64_t buttons, int lx, int ly);

    // Applies menu choices that cannot be made in the middle of a frame. Call before Renderer::begin_frame().
    void apply_pending();
    // The same in two halves for a multi-threaded caller: the present mode must change on the thread that presents (before its begin_frame), the
    // window (fullscreen) on the thread that owns the SDL window.
    void apply_present_pending();
    void apply_window_pending();

    // Corner frame-rate counter, off by default. Safe to call from any thread; it takes effect on the next presented frame.
    struct CounterConfig {
        bool show = false;
        int corner = 0;                  // 0 top left, 1 top right, 2 bottom left, 3 bottom right
        int detail = 1;                  // 0 frame rate; 1 also the frame time; 2 also the 1 % low and the worst frame
        bool in_screenshots = false;     // leave it in screenshots too (by default it is not drawn into them)
        int key_scancode = 0;            // the key that hides it again, drawn under the counter as "F2 hides this"; 0 draws nothing
    };
    void set_counter(const CounterConfig& c);

    // A drawn arrow at a window pixel (test aid, S28: a screenshot of the game's own frame does not contain the OS cursor). Any thread.
    void set_pointer(bool show, float x, float y, bool in_screenshots);

    // The Renderer overlay hook: builds and draws the menu on top of the frame (no-op while hidden, unless the counter is on).
    void draw(const FrameInfo& f);
    void install_on_renderer();              // renderer->set_overlay_hook(draw)

    uint64_t frames_drawn() const;

private:
    Overlay() = default;
    struct Impl;
    Impl* impl_ = nullptr;
};

// The code mods' panels (mod API version 4, add_panel) into the current ImGui window: used by the menu's Mods tab.
// Call only while building the overlay's UI.
void draw_mod_panels();

// A picture for the menu (the Mods tab's previews): RGBA8 rows from the top, `w` x `h` pixels, uploaded to the
// overlay's device. Returns the ImGui texture id as an integer, or 0 when it cannot be made. Call only while the
// overlay is up and building its UI (an ImGui context must be current). The textures are freed with the overlay.
unsigned long long ui_image_rgba(const unsigned char* rgba, int w, int h);

// The same picture under a name, for a picture the menu draws on every frame (its header mark): the upload happens once
// and the name is looked up in the overlay's menu pictures afterwards. Because the registry still frees them with the
// overlay, a returned id never outlives the device that made it, which a cache outside the overlay cannot promise.
unsigned long long ui_image_rgba_cached(const char* key, const unsigned char* rgba, int w, int h);

}  // namespace nxrt::gfx
