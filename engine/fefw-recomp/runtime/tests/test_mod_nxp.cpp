// SPDX-License-Identifier: GPL-3.0-or-later
// The optional NXP interfaces this runtime answers (src/services/mod_nxp_input.cpp,
// src/services/mod_nxp_capture.cpp): exclusive input ownership with recovery, and
// a serialized capture queue with request ids and status.
//
// This is the host-side rule. The end-to-end path (a hold actually stopping input,
// a capture producing a PNG of the presented frame) lives in the play layer and is
// not exercised here.
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#include "nxrt/mod_api.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/mod_nxp.h"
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
    CHECK(t->mouse_delta == nullptr && t->pad == nullptr && t->key_down == nullptr);   // not advertised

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
    CHECK(nxp::capture_valid_path("E:/EmblemWeave/shots/Trinity.PNG"));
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
