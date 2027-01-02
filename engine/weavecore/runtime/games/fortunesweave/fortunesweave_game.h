// SPDX-License-Identifier: GPL-3.0-or-later
// The Fire Emblem: Fortune's Weave game module (docs/GAME_BOUNDARY.md): what the game-independent base needs to run this title, as one
// nxrt::game::Info. Libraries (games/fortunesweave/CMakeLists.txt), each a superset of the one before:
//   nxrt_game_fortunesweave_data   identity, file names (pure data)        the launcher           nxrt_register_game_fortunesweave_data()
//   nxrt_game_fortunesweave_core   + title facts (needs nxrt)              the tests              nxrt_register_game_fortunesweave_core()
//   nxrt_game_fortunesweave        + play-mode hooks (needs nxrt_gfx)      weavecore.exe              nxrt_register_game_fortunesweave()
// Play mode: the 60 fps option and the game clock log (fortunesweave_play.cpp), the button glyphs (fortunesweave_prompts.cpp); no timestep or probes yet. The game exe
// (game-build/weavecore/src/weavecore_main.cpp) calls nxrt_register_game_fortunesweave() before nxrt::init().
#pragma once

#include <cstdint>
#include <string>

#include "nxrt/game.h"

struct Ctx;

void nxrt_register_game_fortunesweave();
void nxrt_register_game_fortunesweave_core();
void nxrt_register_game_fortunesweave_data();

namespace nxrt::play {
class GameHost;
class UiHost;
struct Settings;
}  // namespace nxrt::play
namespace nxrt::gfx {
class Overlay;
}

namespace nxrt::games::fortunesweave {
const game::Info& data_info();     // fortunesweave_data.cpp
const game::Info& core_info();     // fortunesweave_core.cpp
const game::Info& full_info();     // fortunesweave_game.cpp

// fortunesweave_play.cpp
void play_install(uint64_t base, play::GameHost* host, const play::Settings& s);
void play_remove();

// fortunesweave_frame.cpp: per-frame amounts kept at their real speed at 60 and 120 fps ([fortunesweave] frame_fixes, frame_fixes_skip)
void frame_install(uint64_t base);
void frame_step(float step, int target);   // once per frame (the time manager's step, frames of 1/59.94 s; the target frame rate)
void frame_set_enabled(bool on);           // live
struct FrameFixInfo {
    bool installed = false, on = false, quake = false;
    float scale = 1.0f;                    // the frame's share of a 1/30 s step (1 = the game's own values)
    int native = 0;                        // the target the game asked for last (30 gameplay, 60 menus; 0 none seen)
    static constexpr int kGroups = 9;
    uint64_t applied[kGroups] = {};        // values changed, per group (frame_group_name)
    uint64_t quake_held = 0;               // quake blocks held to 30 Hz
};
FrameFixInfo frame_info();

// fortunesweave_filecache.cpp: explicit [fortunesweave] file_cache_mb and optional [fortunesweave] file_cache_log reporting
void filecache_install(uint64_t base);
const char* frame_group_name(int g);
// The game's clock against real time over the last few seconds (sampled once a second) and the frame-rate options read at start.
struct ClockInfo {
    bool valid = false;
    double rate = 0;          // 1.000 = the right speed
    int window_s = 0;         // seconds the rate covers
    int target = 0, display = 0;
    float step = 0;           // the last step, frames of 1/59.94 s
    int period_s = 0;         // [fortunesweave] clock_log in force (0 = no log lines)
    bool fps60 = false, fps120 = false, smooth = false;
};
ClockInfo clock_info();
void set_clock_log(int period_s);   // live



// fortunesweave_menu.cpp: the F1 menu (GamePlay::settings_menu)
void settings_menu(play::UiHost& host, gfx::Overlay& overlay);

// fortunesweave_res.cpp: [fortunesweave] output / render_ratio / render / shadow_size / quality (the render configs, notes/resolution.md)
void res_install(uint64_t base);

// fortunesweave_detail.cpp: [fortunesweave] reflections / ambient_occlusion / crowd_detail / scenery_detail, the game's graphics settings files edited as
// they load. Install before the game's file system is set up.
void detail_install();
std::string detail_summary();      // "" when nothing is changed
// The render-target pool's allocator was given room past the pool ([fortunesweave] rt_pool_overflow_mb): renders above half of a 2160p output fit.
bool res_rt_pool_extended();
// Shrinks an output size to what the runtime draws. wide ([fortunesweave] ultrawide on) and wider than 16:9: the same shape, within 7680x2160 or
// 5120x2160 when the render-target pool has room past it for that size, [fortunesweave] wide_textures is not off and raising the window size has
// not failed, else within 3840x2160. Any other size: each side within the game's 3840x2160. Sizes that fit are left as they are.
void res_fit_output(int* w, int* h, bool wide);
// The same for the next start (the F1 menu): native = [fortunesweave] wide_textures != off, room_mb = [fortunesweave] rt_pool_overflow_mb, vi_buffer_max =
// [vi] buffer_max_resolution (-1 unset); this run's failures are not carried over.
void res_fit_output_next(int* w, int* h, bool wide, bool native, int64_t room_mb, int64_t vi_buffer_max);
// A render size for an output wider than 3840 that fits the room past the pool (room_mb): 3/4 per side, then half, if needed.
void res_fit_render(int ow, int oh, int* rw, int* rh, int64_t room_mb);
// fortunesweave_crowd.cpp: [display] npc_distance (controls file; [fortunesweave] npc_distance in the ini wins) scales the hub crowd's NPC model limit,
// display distance and draw budget. Installed from play_install.
void crowd_install(uint64_t base, double npc_distance);
double npc_distance_applied();  // the hub NPC factor in force since the start (1 = the game's own)

// fortunesweave_wide.cpp: outputs wider than 16:9 ([fortunesweave] ultrawide; hooks after Kompas9's ultrawide patch). res_install calls wide_install with
// the output it gives the game; nothing is installed unless that output is wider than 16:9.
std::string wide_mode();                             // [fortunesweave] ultrawide: "auto" or "off"
bool wide_aspect(int w, int h);                      // wider than 16:9 (by more than 1 %)
void wide_install(uint64_t base, int out_w, int out_h);
void wide_remove();
void wide_output_fitted(int out_w, int out_h);       // the output was shrunk after wide_install, the same shape: what wide_info reports
struct WideInfo {
    bool active = false;
    int out_w = 0, out_h = 0;
    float k = 1.0f;                                  // the output's width over a 16:9 picture's of the same height
    static constexpr int kCounters = 12;
    uint64_t counts[kCounters] = {};                 // times each hook did its work
    const char* names[kCounters] = {};
};
WideInfo wide_info();

// fortunesweave_mouse.cpp: the game's own Joy-Con 2 mouse controls, read for the log, the tests and the F1 menu
struct MouseInfo {
    bool valid = false;
    bool mode = false;                 // the game is in its mouse controls
    bool manual = false;               // turned on with SL + SR (the manual switching setting)
    bool allowed = false, enabled = false;
    int32_t dx = 0, dy = 0;            // the game's movement this frame (pointer units)
    int32_t cursor_x = 0, cursor_y = 0;   // the game's pointer, 1920 x 1080
    float cfg[5] = {};                 // +0xc8..+0xd8: seconds to switch on, movement threshold (squared), two motion thresholds, seconds to switch off
    uint64_t frames = 0, frames_mouse = 0, entries = 0, exits = 0;
};
void mouse_install(uint64_t base);
void mouse_frame();                    // main thread, once per frame
void mapmouse_install(uint64_t base);  // fortunesweave_mapmouse.cpp: the mouse on the maps
bool mapmouse_frame();                 // main thread, once per frame: true while the map cursor follows the pointer
bool mapmouse_pointer(float* u, float* v);   // the pointer on the picture (0..1, v down), or the test pointer
bool mapmouse_pointer_live();          // ... and it is where it is now (not captured)
void menumouse_install(uint64_t base); // fortunesweave_menumouse.cpp: menu entries follow the pointer ([fortunesweave] menu_pointer)
bool menumouse_frame(bool map_busy);   // main thread, once per frame: true while a menu has the pointer
bool mapmouse_pending();               // the map cursor is still on its way to the cell under the pointer
bool menumouse_pending();              // the selection is still on its way to the entry under the pointer
// The mouse buttons the map / the menus take for themselves this frame (MouseButton bits; frame_all hands their union to
// hid::jc2_mouse_hold_buttons), and the buttons pressed since last frame (taken once a frame by frame_all, for both).
uint32_t mapmouse_held_buttons();
bool mapmouse_pin();                   // a middle click pins on the world map now (its cursor follows the pointer; [fortunesweave] map_middle_pin)
uint32_t menumouse_held_buttons();
// The pad buttons the map / the menus press for the game this frame (hid::btn bits; frame_all hands their union to
// hid::jc2_mouse_layer_buttons): the world map's pin by middle click, a menu's Back by right click.
uint64_t mapmouse_layer_buttons();
uint64_t menumouse_layer_buttons();
uint32_t mouse_presses();
// [fortunesweave] mouse_style: "pc" (the default) points and clicks with the Windows pointer (map_pointer, menu_pointer, forecast_mouse) and
// turns the base / dungeon camera with the mouse itself (mouse_look); "game" leaves the mouse to the game's own Joy-Con 2 mouse
// controls. Each of those keys set on its own still wins. Read once at start.
bool pc_mouse_style();
// fortunesweave_cursor.cpp: main thread, once per frame: sets the game's arrow as the Windows pointer at the first frame (with mouse_style pc,
// unless [fortunesweave] cursor = system).
void cursor_frame();
// An nn::ui2d pane's centre relative to its origin, along x or y (layout units, y up, before its matrix): its base position byte (+0x5b,
// bits 0-1 horizontal, 2-3 vertical: 0 centre, 1 left / top, 2 right / bottom) puts the origin at a side; the centre is half the size away.
inline float pane_origin_offset(uint64_t pane, float size, bool vertical) {
    const uint8_t base = *reinterpret_cast<const uint8_t*>(pane + 0x5b);
    const int at = vertical ? (base >> 2) & 3 : base & 3;
    if (at == 1) return vertical ? -0.5f * size : 0.5f * size;     // left: the centre is to the right; top: below (y up)
    if (at == 2) return vertical ? 0.5f * size : -0.5f * size;
    return 0.0f;
}
bool menumouse_forecast();             // the combat forecast is up (its mouse controls, [fortunesweave] forecast_mouse)
bool menumouse_dungeon();              // a dungeon's fight screen is up (Back / Forward switch the character)
bool menumouse_journal();              // the Adventurer's Journal is up (Back / Forward turn its tabs)
void uipanes_install(uint64_t base);   // fortunesweave_uipanes.cpp: pane census ([fortunesweave] ui_pane_log)
void uipanes_frame();
void camlook_install(uint64_t base, play::GameHost* host);   // fortunesweave_camlook.cpp: the mouse turns the base camera ([fortunesweave] mouse_look)
bool camlook_frame(bool pointing);     // main thread, once per frame: true while the mouse turns the camera
MouseInfo mouse_info();

// fortunesweave_prompts.cpp: the button glyphs of the game's text follow the controller in use ([prompts] style; notes/prompts.md)
void prompts_install(play::GameHost* host);
void prompts_remove();
void prompts_frame();      // main thread, once per frame (GamePlay::frame)
// fortunesweave_units.cpp: the live unit records, taken from the game's own level and max HP getters (nxrt/units.h) at 0x2af810 and 0x477be0.
// Installed from play_install; both hooks are entry hooks that leave the getter's result alone.
void units_install(uint64_t base);

// fortunesweave_sort.cpp: issue #143, f_710124f480's insert-after path. sort_tail_guard is the inline hook at 0x124f5f8 (the tests call it
// directly); sort_install registers it and returns the hook id (0 when it could not register).
void sort_tail_guard(::Ctx* c, uint64_t addr, void* user);
uint32_t sort_install(uint64_t base);

// fortunesweave_spine.cpp: talk portraits (Spine), the AnimationStateData destructor guard for the one known crash site (the
// 0.1.48-beta.2 Continue-load GUEST TRAP, EmblemWeave_Crash_2026-12-23_23-41-54). check_talk_portrait_anim validates the block
// at portrait + 0x78: its first word must be the AnimationStateData vtable (base + 0x1f8dd20) and the vtable's +8 slot the
// deleting destructor (base + 0x12740). When it is not, the field is cleared and false is returned (true when the block is valid
// or there is nothing to check). talk_portrait_anim_guard is the midhook (0x1947bd8, x19 = the portrait) callback; frame_install
// registers it, and the tests call it directly.
constexpr uint32_t kTalkPortraitAnimSite = 0x1947bd8;   // midhook: before `ldr x0, [x19, #0x78]`; x19 = the portrait
bool check_talk_portrait_anim(uint64_t base, uint64_t self);
int talk_portrait_anim_guard(::Ctx* c, uint64_t addr, void* user);
}  // namespace nxrt::games::fortunesweave
