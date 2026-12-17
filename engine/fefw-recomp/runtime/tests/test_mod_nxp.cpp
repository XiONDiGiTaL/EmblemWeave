// SPDX-License-Identifier: GPL-3.0-or-later
// The optional NXP interfaces this runtime answers (src/services/mod_nxp_input.cpp,
// src/services/mod_nxp_capture.cpp): exclusive input ownership with recovery, and
// a serialized capture queue with request ids and status.
//
// This is the host-side rule. The end-to-end path (a hold actually stopping input,
// a capture producing a PNG of the presented frame) lives in the play layer and is
// not exercised here.
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#include "nxrt/extras.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/mod_nxp.h"
#include "nxrt/services_api.h"
#include "nxrt/services.h"
#include "test_framework.h"

NXTEST_GROUP(nxmod_nxp)

using namespace nxrt::nxmod;

namespace {

struct FakeSink {
    std::vector<std::string> paths;
    std::vector<nxp::CaptureDone> dones;
    bool accept = true;

    bool operator()(const std::string& path, nxp::CaptureDone done) {
        if (!accept) return false;
        paths.push_back(path);
        dones.push_back(std::move(done));
        return true;
    }
};

}  // namespace

NXTEST(input_hold_is_exclusive_idempotent_and_recoverable) {
    nxp::input_release_all();
    CHECK(nxp::input_valid_id("org.xion.trinity.core"));
    CHECK(!nxp::input_valid_id(nullptr));
    CHECK(!nxp::input_valid_id("has space"));
    CHECK(!nxp::input_captured());

    CHECK(nxp::input_hold("mod.one"));
    CHECK(nxp::input_captured());
    CHECK_EQ(nxp::input_owner(), std::string("mod.one"));

    CHECK(!nxp::input_hold("mod.two"));          // exclusive
    CHECK_EQ(nxp::input_owner(), std::string("mod.one"));
    CHECK(nxp::input_hold("mod.one"));           // idempotent

    nxp::input_release("mod.two");               // not the owner: no effect
    CHECK(nxp::input_captured());
    nxp::input_release("mod.one");               // one release ends it, even after two holds
    CHECK(!nxp::input_captured());

    CHECK(nxp::input_hold("mod.two"));
    nxp::input_release_all();                    // shutdown never leaves input captured
    CHECK(!nxp::input_captured());
    CHECK(nxp::input_owner().empty());
}

NXTEST(input_table_serves_the_gate) {
    nxp::input_release_all();
    const nxp::InputTable* t = nxp::input_table();
    REQUIRE(t != nullptr);
    CHECK_EQ(t->size, nxp::kInputSize);
    CHECK_EQ(t->version, nxp::kVersion);
    REQUIRE(t->hold != nullptr);
    REQUIRE(t->release != nullptr);
    CHECK(t->mouse_delta == nullptr);
    CHECK(t->pad != nullptr && t->key_down != nullptr);   // backed by the play-layer snapshot
    CHECK_EQ(t->key_down(62), 0);                         // no snapshot yet: released
    nxrt::services::modapi::input_snapshot_key(62, true);
    CHECK_EQ(t->key_down(62), 1);
    nxrt::services::modapi::input_snapshot_key(62, false);
    CHECK_EQ(t->key_down(62), 0);

    uint32_t pad_buttons = 0;
    int16_t pad_axes[6] = {};
    CHECK_EQ(t->pad(&pad_buttons, pad_axes), 0);          // no pad connected
    const int16_t axes[6] = {100, -200, 300, -400, 32767, 0};
    nxrt::services::modapi::input_snapshot_pad(0x5u, axes, true);
    CHECK_EQ(t->pad(&pad_buttons, pad_axes), 1);
    CHECK_EQ(pad_buttons, 0x5u);
    CHECK_EQ(pad_axes[4], 32767);
    nxrt::services::modapi::input_snapshot_clear();
    CHECK_EQ(t->pad(&pad_buttons, pad_axes), 0);
    CHECK_EQ(t->key_down(62), 0);

    CHECK_EQ(t->hold("mod.table"), 1);
    CHECK(nxp::input_captured());
    CHECK_EQ(t->hold("mod.other"), 0);
    t->release("mod.table");
    CHECK(!nxp::input_captured());
}

NXTEST(input_reaches_the_player_input_gate) {
    // The registry is what a v6 host answers through get_interface.
    const void* table = interfaces().find(nxp::kInputName, nxp::kVersion, nullptr);
    REQUIRE(table != nullptr);
    const auto* t = static_cast<const nxp::InputTable*>(table);
    CHECK_EQ(t->hold("mod.registry"), 1);
    CHECK(nxp::input_captured());
    t->release("mod.registry");
    CHECK(!nxp::input_captured());
    CHECK(interfaces().find(nxp::kInputName, 2, nullptr) == nullptr);   // no v2
}

NXTEST(capture_paths_are_validated) {
    CHECK(nxp::capture_valid_path("shot.png"));
    CHECK(nxp::capture_valid_path("C:/Games/EmblemWeave/shots/Trinity.PNG"));
    CHECK(!nxp::capture_valid_path(nullptr));
    CHECK(!nxp::capture_valid_path(""));
    CHECK(!nxp::capture_valid_path("shot.jpg"));
    CHECK(!nxp::capture_valid_path("../shot.png"));
    CHECK(!nxp::capture_valid_path("shots/../../shot.png"));
    CHECK(!nxp::capture_valid_path("shot\n.png"));
}

NXTEST(capture_is_absent_until_a_renderer_is_bound) {
    nxp::capture_reset_for_tests();
    CHECK(nxp::capture_table() == nullptr);
    CHECK(interfaces().find(nxp::kCaptureName, nxp::kVersion, nullptr) == nullptr);
    CHECK_EQ(nxp::capture_request("shot.png"), 0u);   // no id when it cannot be served
}

NXTEST(capture_requests_are_serialized_and_reported) {
    nxp::capture_reset_for_tests();
    FakeSink sink;
    nxp::capture_bind([&sink](const std::string& path, nxp::CaptureDone done) { return sink(path, std::move(done)); });
    const nxp::CaptureTable* t = nxp::capture_table();
    REQUIRE(t != nullptr);
    CHECK_EQ(t->size, sizeof(nxp::CaptureTable));
    REQUIRE(interfaces().find(nxp::kCaptureName, nxp::kVersion, nullptr) != nullptr);

    const uint32_t first = t->request_png("shots/first.png");
    REQUIRE(first != 0);
    CHECK_EQ(sink.paths.size(), 1u);                      // dispatched
    CHECK_EQ(t->status(first), nxp::kCapturePending);

    const uint32_t second = t->request_png("shots/second.png");
    REQUIRE(second != 0 && second != first);
    CHECK_EQ(sink.paths.size(), 1u);                      // waits behind the first
    CHECK_EQ(t->status(second), nxp::kCapturePending);

    sink.dones[0](true);
    CHECK_EQ(t->status(first), nxp::kCaptureWritten);
    CHECK_EQ(sink.paths.size(), 2u);                      // the second started
    CHECK_EQ(sink.paths[1], std::string("shots/second.png"));

    sink.dones[1](false);
    CHECK_EQ(t->status(second), nxp::kCaptureFailed);
    CHECK(!nxp::capture_error(second).empty());

    const uint32_t third = t->request_png("shots/third.png");
    REQUIRE(third != 0);
    CHECK_EQ(sink.paths.size(), 3u);
    nxp::capture_unbind();                                // shutdown fails what is still pending
    CHECK_EQ(t->status(third), nxp::kCaptureFailed);
    CHECK(nxp::capture_table() == nullptr);

    nxp::capture_reset_for_tests();
}

NXTEST(capture_completion_is_reported_once) {
    // The done callback is the writer's; a second report for the same id (a
    // resumed or duplicated callback) must not rewrite the result or move the
    // queue on twice.
    nxp::capture_reset_for_tests();
    FakeSink sink;
    nxp::capture_bind([&sink](const std::string& path, nxp::CaptureDone done) { return sink(path, std::move(done)); });
    const nxp::CaptureTable* t = nxp::capture_table();
    REQUIRE(t != nullptr);

    const uint32_t id = t->request_png("shots/once.png");
    REQUIRE(id != 0);
    REQUIRE(sink.dones.size() == 1u);
    sink.dones[0](true);
    CHECK_EQ(t->status(id), nxp::kCaptureWritten);
    CHECK(nxp::capture_error(id).empty());

    sink.dones[0](false);                                 // a late failure report
    CHECK_EQ(t->status(id), nxp::kCaptureWritten);        // a written request never turns into a failure
    CHECK(nxp::capture_error(id).empty());

    const uint32_t next = t->request_png("shots/next.png");
    REQUIRE(next != 0);
    CHECK_EQ(sink.paths.size(), 2u);                      // the queue advanced once, not twice

    nxp::capture_unbind();
    nxp::capture_reset_for_tests();
}

NXTEST(capture_unbind_fails_the_requests_that_are_only_waiting) {
    // Play mode stopping (or the renderer going away) has to resolve the request
    // in the renderer and the ones still queued behind it, and stop answering.
    nxp::capture_reset_for_tests();
    FakeSink sink;
    nxp::capture_bind([&sink](const std::string& path, nxp::CaptureDone done) { return sink(path, std::move(done)); });
    const nxp::CaptureTable* t = nxp::capture_table();
    REQUIRE(t != nullptr);

    const uint32_t running = t->request_png("shots/running.png");
    const uint32_t waiting = t->request_png("shots/waiting.png");
    REQUIRE(running != 0 && waiting != 0);
    REQUIRE(sink.paths.size() == 1u);                     // one in the renderer, one queued
    CHECK_EQ(t->status(waiting), nxp::kCapturePending);

    nxp::capture_unbind();
    CHECK_EQ(t->status(running), nxp::kCaptureFailed);
    CHECK_EQ(t->status(waiting), nxp::kCaptureFailed);
    CHECK(!nxp::capture_error(waiting).empty());
    CHECK(nxp::capture_table() == nullptr);
    CHECK_EQ(t->request_png("shots/after.png"), 0u);      // nothing can serve it any more

    nxp::capture_reset_for_tests();
}

// nxp.render: the host owns the pass and the parameters reach the renderer's
// existing grade. What it cannot serve it refuses, and a refusal changes nothing.
NXTEST(render_grade_is_host_owned_and_rejects_what_it_cannot_serve) {
    nxp::render_reset_for_tests();
    nxp::render_clear_grade();
    const nxp::RenderTable* t = nxp::render_table();
    REQUIRE(t != nullptr);
    CHECK_EQ(t->size, nxp::kRenderSize);
    CHECK_EQ(t->version, 1u);

    // Depth exists at frame end in this renderer (docs/RENDERING.md 4a), but no
    // depth-aware pass is served, so the interface must not claim one.
    CHECK((t->capabilities() & nxp::kRenderCapGrade) != 0);
    CHECK((t->capabilities() & nxp::kRenderCapPicture) != 0);
    CHECK((t->capabilities() & nxp::kRenderCapDepthOfField) == 0);
    CHECK_EQ(t->frame_info(nullptr), 0);   // no renderer bound: no frame to describe

    nxp::RenderGrade g{};
    g.size = nxp::kRenderGradeSize;
    g.version = 1;
    g.contrast = 1.1f;
    g.saturation = 1.2f;
    g.shadows = 1.0f;
    g.highlights = 1.0f;
    g.gamma = 1.05f;
    g.black = -0.02f;
    g.enabled = 1;
    CHECK_EQ(t->set_grade(&g), 1);
    CHECK(std::fabs(nxrt::extras::settings().hdr.grade_contrast - 1.1) < 1e-6);
    CHECK(std::fabs(nxrt::extras::settings().hdr.grade_saturation - 1.2) < 1e-6);

    // One value out of range rejects the whole call; the applied grade stays.
    g.contrast = 3.0f;
    CHECK_EQ(t->set_grade(&g), 0);
    CHECK(std::fabs(nxrt::extras::settings().hdr.grade_contrast - 1.1) < 1e-6);

    // The original, shorter layout is still accepted (append-only rule).
    nxp::RenderGrade older{};
    older.size = nxp::kRenderGradeShortSize;
    older.version = 1;
    older.contrast = 1.0f;
    older.saturation = 1.0f;
    older.shadows = 1.0f;
    older.highlights = 1.0f;
    CHECK_EQ(t->set_grade(&older), 1);

    // A null grade, a shorter-than-original struct and a future version are refused.
    CHECK_EQ(t->set_grade(nullptr), 0);
    older.size = nxp::kRenderGradeShortSize - 4;
    CHECK_EQ(t->set_grade(&older), 0);
    older.size = nxp::kRenderGradeShortSize;
    older.version = 2;
    CHECK_EQ(t->set_grade(&older), 0);

    // enabled = 0 keeps the call valid but leaves the frame untouched.
    older.version = 1;
    older.enabled = 0;
    CHECK_EQ(t->set_grade(&older), 1);
    CHECK(std::fabs(nxrt::extras::settings().hdr.grade_saturation - 1.0) < 1e-6);

    nxp::render_clear_grade();
    CHECK(std::fabs(nxrt::extras::settings().hdr.grade_exposure) < 1e-9);
    nxp::render_reset_for_tests();
}

// The renderer binds once and is handed every accepted grade: that is how a grade
// reaches the frame this host grades on the SDR path, where nothing reads the
// scene-grade settings.
NXTEST(render_grade_reaches_a_bound_sink) {
    nxp::render_reset_for_tests();
    struct Seen {
        int calls = 0;
        bool active = false;
        float contrast = 0, saturation = 0, gamma = 0, black = 0;
    } seen;
    nxp::render_bind([&seen](bool active, const nxp::RenderGrade& g) {
        ++seen.calls;
        seen.active = active;
        seen.contrast = g.contrast;
        seen.saturation = g.saturation;
        seen.gamma = g.gamma;
        seen.black = g.black;
    });
    CHECK_EQ(seen.calls, 1);   // binding pushes the current grade, which is neutral
    CHECK(!seen.active);
    CHECK(std::fabs(seen.saturation - 1.0f) < 1e-6);

    nxp::RenderGrade g{};
    g.size = nxp::kRenderGradeSize;
    g.version = 1;
    g.contrast = 1.2f;
    g.saturation = 0.0f;
    g.shadows = 1.0f;
    g.highlights = 1.0f;
    g.gamma = 1.1f;
    g.black = 0.05f;
    g.enabled = 1;
    CHECK_EQ(nxp::render_set_grade(&g), 1);
    CHECK_EQ(seen.calls, 2);
    CHECK(seen.active);
    CHECK(std::fabs(seen.saturation) < 1e-6);
    CHECK(std::fabs(seen.contrast - 1.2f) < 1e-6);
    CHECK(std::fabs(seen.gamma - 1.1f) < 1e-6);
    CHECK(std::fabs(seen.black - 0.05f) < 1e-6);

    nxp::render_clear_grade();
    CHECK_EQ(seen.calls, 3);
    CHECK(!seen.active);
    nxp::render_reset_for_tests();
}

// nxp.host: Trinity's NXP_INTERFACE_HOST. The launcher's interface documentation listed this name among the ones a code mod
// can ask for, but nothing registered it, so get_interface answered NULL for a name the shared contract says is available.
// A mod could not tell which host it was running in (EmblemWeave, fefw-recomp, ObeliskChamber) except by guessing.
NXTEST(host_info_is_served_and_describes_this_runtime) {
    const void* raw = get_interface(nullptr, nxp::kHostName, 1);
    REQUIRE(raw != nullptr);
    const nxp::HostInfo* h = static_cast<const nxp::HostInfo*>(raw);
    // The profile names a language, so the long table is published with Trinity's canonical tag and its capability bit:
    // the runtime's own codes ("en-US", "ja") are the settings services' 8-byte strings, not BCP-47, which is why the tag
    // comes from a mapping and not from those codes.
    const char* want = nxp::language_tag(static_cast<uint32_t>(nxrt::services::profile().language));
    REQUIRE(want != nullptr);
    CHECK_EQ(h->size, nxp::kHostInfoSize);
    CHECK_EQ(std::string(h->game_language ? h->game_language : ""), std::string(want));
    CHECK(h->game_language != nullptr && h->game_language[0] != '\0');
    CHECK_EQ(h->version, 1u);
    CHECK_EQ(h->api_version, NXMOD_API_VERSION);
    CHECK_EQ(h->abi_version, 1u);
    // The identity is a build input, not a constant in the runtime: this asserts the table reports what the build was told
    // (game-build/fefw/CMakeLists.txt sets EmblemWeave for a game build), so a build for another host cannot misreport itself.
#ifdef NXRT_HOST_ID
    CHECK_EQ(std::string(h->host_id ? h->host_id : ""), std::string(NXRT_HOST_ID));
#endif
#ifdef NXRT_HOST_NAME
    CHECK_EQ(std::string(h->host_name ? h->host_name : ""), std::string(NXRT_HOST_NAME));
#endif
    CHECK(h->host_id != nullptr && h->host_name != nullptr);
    CHECK(h->host_version != nullptr);
    // The build identity: a tree with git reports the commit this build was made from, through the same macro the About page
    // uses (defined on the nxrt target, not per source). A tree without git reports an empty string, never a made-up one.
#ifdef NXRT_BUILD_COMMIT
    CHECK_EQ(std::string(h->host_version ? h->host_version : ""), std::string(NXRT_BUILD_COMMIT));
    CHECK(h->host_version != nullptr && h->host_version[0] != '\0');
#else
    CHECK_EQ(std::string(h->host_version ? h->host_version : ""), std::string(""));
#endif
    CHECK((h->capabilities & nxp::kCapHostInfo) != 0);
    CHECK((h->capabilities & nxp::kCapNxmod) != 0);
    CHECK((h->capabilities & nxp::kCapInput) != 0);
    CHECK((h->capabilities & nxp::kCapCapture) != 0);
    CHECK((h->capabilities & nxp::kCapRender) != 0);
    CHECK((h->capabilities & nxp::kCapNotice) != 0);
    // Advertised only when the runtime answers for it: nxp.ui (portable widgets), nxp.settings and nxp.files are not served.
    CHECK((h->capabilities & nxp::kCapUiWidgets) == 0);
    CHECK((h->capabilities & nxp::kCapSettings) == 0);
    CHECK((h->capabilities & nxp::kCapFiles) == 0);
    CHECK((h->capabilities & nxp::kCapGameLanguage) != 0);

    // A version the runtime does not have is NULL, version 0 asks for any, and the answer is the same table every time.
    CHECK(get_interface(nullptr, nxp::kHostName, 2) == nullptr);
    CHECK(get_interface(nullptr, nxp::kHostName, 0) == raw);
    CHECK(get_interface(nullptr, nxp::kHostName, 1) == raw);
}

// Every nn::settings Language value maps to Trinity's canonical BCP-47 tag (NXP_LANGUAGE_*), and nothing outside the enum
// gets a made-up one. The mapping is what nxp.host publishes, so a plugin comparing tags case-insensitively sees the
// spelling the contract lists, not the runtime's own settings codes.
NXTEST(host_language_tags_are_trinitys_canonical_tags) {
    struct Row {
        uint32_t language;
        const char* tag;
    };
    const Row rows[] = {
        {0, "ja-JP"},    {1, "en-US"},  {2, "fr-FR"},   {3, "de-DE"},    {4, "it-IT"},     {5, "es-ES"},
        {6, "zh-CN"},    {7, "ko-KR"},  {8, "nl-NL"},   {9, "pt-PT"},    {10, "ru-RU"},    {11, "zh-TW"},
        {12, "en-GB"},   {13, "fr-CA"}, {14, "es-419"}, {15, "zh-Hans"}, {16, "zh-Hant"},  {17, "pt-BR"},
    };
    for (const Row& r : rows) {
        const char* got = nxp::language_tag(r.language);
        REQUIRE(got != nullptr);
        CHECK_EQ(std::string(got), std::string(r.tag));
    }
    CHECK_EQ(nxp::language_tag(18), nullptr);   // Language::Count
    CHECK_EQ(nxp::language_tag(99), nullptr);
}
