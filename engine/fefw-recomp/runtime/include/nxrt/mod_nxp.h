// SPDX-License-Identifier: GPL-3.0-or-later
// The optional NXP v1 host interfaces this runtime answers through NxModApi v6
// get_interface: nxp.input and nxp.capture (Trinity issue #2).
//
// The layouts below are the NXP v1 contract; Trinity's include/nxp/nxp.h is the
// authoritative definition. They are mirrored instead of included so the runtime
// does not depend on a sibling checkout. The static asserts pin the documented
// byte layout, and tests/test_mod_nxp.cpp pins the behaviour.
//
// nxp.input: the host lends player input to one plugin at a time. The gate is
// consulted by Overlay::blocks_game(), the same check the menu uses, so a hold
// stops input at every existing play-layer gate rather than adding a second one.
//
// nxp.capture: the host writes the presented frame to a PNG, asynchronously. The
// request id and status live here; the pixels come from the renderer's existing
// screenshot path (Renderer::request_screenshot) and its new completion hook.
#pragma once

#include <cstddef>
#include <cstdint>
#include <functional>
#include <string>

namespace nxrt::nxmod::nxp {

inline constexpr const char* kInputName = "nxp.input";
inline constexpr const char* kCaptureName = "nxp.capture";
inline constexpr const char* kRenderName = "nxp.render";
inline constexpr uint32_t kVersion = 1;

// ---- nxp.input, version 1 ---------------------------------------------------

struct InputTable {
    uint32_t size;
    uint32_t version;
    int (*hold)(const char* plugin_id);
    void (*release)(const char* plugin_id);
    void (*mouse_delta)(float* dx, float* dy);
    int (*pad)(uint32_t* buttons, int16_t axes[6]);
    int (*key_down)(uint32_t sdl_scancode);
};

constexpr uint32_t kInputCoreSize = 24;   // size, version, hold, release
constexpr uint32_t kInputSize = 48;
static_assert(sizeof(InputTable) == kInputSize, "nxp.input v1 is 48 bytes");
static_assert(offsetof(InputTable, hold) == 8, "nxp.input hold follows size and version");
static_assert(offsetof(InputTable, release) == 16, "nxp.input release is second");
static_assert(offsetof(InputTable, key_down) == 40, "nxp.input optional readers are appended");

// ---- nxp.capture, version 1 -------------------------------------------------

struct CaptureTable {
    uint32_t size;
    uint32_t version;
    uint32_t (*request_png)(const char* utf8_path);
    int (*status)(uint32_t id);
};
static_assert(sizeof(CaptureTable) == 24, "nxp.capture v1 is 24 bytes");
static_assert(offsetof(CaptureTable, request_png) == 8, "nxp.capture request follows size and version");

// ---- nxp.render, version 1 --------------------------------------------------
// Host-owned frame effects (Trinity issue #2, direction C). A plugin sets
// parameters; this runtime owns the pass. The layout mirrors include/nxp/nxp.h
// and the static asserts below pin the documented byte layout.

struct RenderFrameInfo {
    uint32_t size;
    uint32_t version;
    uint32_t width;
    uint32_t height;
    uint32_t color_format;
    uint32_t depth_format;
    uint32_t samples;
};
static_assert(sizeof(RenderFrameInfo) == 28, "the render frame info is 28 bytes");

constexpr uint32_t kRenderColorBgra8Srgb = 1;
constexpr uint32_t kRenderColorRgba16f = 2;
constexpr uint32_t kRenderDepthNone = 0;
constexpr uint32_t kRenderDepthD24s8 = 1;
constexpr uint32_t kRenderDepthD32s8 = 2;

struct RenderGrade {
    uint32_t size;
    uint32_t version;
    float exposure;
    float contrast;
    float saturation;
    float shadows;
    float highlights;
    // Appended without a version bump: only read them when size reaches the
    // full size, and only write them when the caller set that size.
    float gamma;
    float black;
    int enabled;
};
constexpr uint32_t kRenderGradeShortSize = 28;   // through highlights
constexpr uint32_t kRenderGradeSize = 40;        // the appended controls too
static_assert(sizeof(RenderGrade) == kRenderGradeSize, "nxp.render grade is 40 bytes");
static_assert(offsetof(RenderGrade, gamma) == kRenderGradeShortSize, "the appended controls follow the original set");
static_assert(offsetof(RenderGrade, exposure) == 8, "the grade parameters follow size and version");

struct RenderTable {
    uint32_t size;
    uint32_t version;
    uint32_t (*capabilities)();
    int (*frame_info)(RenderFrameInfo* out);
    int (*set_grade)(const RenderGrade* grade);
    void (*clear_grade)();
};
constexpr uint32_t kRenderSize = 40;
static_assert(sizeof(RenderTable) == kRenderSize, "nxp.render v1 is 40 bytes");
static_assert(offsetof(RenderTable, set_grade) == 24, "set_grade follows capabilities and frame_info");

constexpr uint32_t kRenderCapGrade = 1u << 0;
constexpr uint32_t kRenderCapPicture = 1u << 1;
constexpr uint32_t kRenderCapDepth = 1u << 2;
constexpr uint32_t kRenderCapDepthOfField = 1u << 3;

// Values of status(). Never change these: they are the public contract.
constexpr int kCaptureUnknown = 0;
constexpr int kCapturePending = 1;
constexpr int kCaptureWritten = 2;
constexpr int kCaptureFailed = 3;

// ---- input ------------------------------------------------------------------

// The plugin id rule from the NXP contract: 1..96 bytes of [A-Za-z0-9._-].
bool input_valid_id(const char* plugin_id);

// Grants input unless another plugin owns it. A repeat hold by the owner is
// granted; one release ends it. False when refused or the id is invalid.
bool input_hold(const char* plugin_id);
void input_release(const char* plugin_id);

// Host shutdown and failed plugin init: never leave input captured.
void input_release_all();

// The gate: true while a plugin holds input. Safe and cheap on the input path.
bool input_captured();
std::string input_owner();

const InputTable* input_table();

// ---- capture ----------------------------------------------------------------

// The host's PNG writer: takes the next presented frame and calls done(ok) when
// the file exists or the write failed. Returning false means the sink cannot
// take a request right now (for example the renderer is already capturing).
using CaptureDone = std::function<void(bool ok)>;
using CaptureSink = std::function<bool(const std::string& path, CaptureDone done)>;

// Binds the renderer-backed sink. Requests are served one at a time: a request
// made while another is in flight waits for it instead of overwriting the
// renderer's single screenshot slot.
void capture_bind(CaptureSink sink);
void capture_unbind();                   // fails anything still pending
const CaptureTable* capture_table();     // NULL while unbound: no capability advertised
uint32_t capture_request(const char* utf8_path);
int capture_status(uint32_t id);
std::string capture_error(uint32_t id);
bool capture_valid_path(const char* utf8_path);
void capture_reset_for_tests();

// ---- render -----------------------------------------------------------------

// The capabilities this host serves. Grade and picture are applied; depth and
// depth of field are not, and are therefore not advertised: the frame-end probe
// that shows depth exists is test-only, so a plugin cannot use it through NXP.
uint32_t render_capabilities();

// 0 while the host has no frame to describe; never fills a smaller struct
// partially. EmblemWeave answers 0 until a renderer is bound.
int render_frame_info(RenderFrameInfo* out);

// Copies and applies the grade. 0 rejects the whole call (bad size, version,
// range or unknown effect) and changes nothing. The parameters are applied to
// the renderer's existing scene-grade and present-step picture controls; on the
// SDR output path the frame-end grade carries contrast, saturation, gamma and
// black, so an accepted grade changes the pixels a capture reads back.
int render_set_grade(const RenderGrade* grade);
void render_clear_grade();

// The renderer binds here once: an accepted grade is pushed to the sink as soon
// as it changes (and once when binding), so it reaches the frame the host grades
// rather than settings nothing reads. An empty sink unbinds.
using GradeSink = std::function<void(bool active, const RenderGrade& grade)>;
void render_bind(GradeSink sink);

const RenderTable* render_table();
void render_reset_for_tests();

}  // namespace nxrt::nxmod::nxp
