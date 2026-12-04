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

}  // namespace nxrt::nxmod::nxp
