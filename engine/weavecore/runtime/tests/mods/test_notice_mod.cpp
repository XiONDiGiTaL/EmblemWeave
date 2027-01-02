// SPDX-License-Identifier: GPL-3.0-or-later
// A real native code mod built against NxModApi v7. It checks the appended
// notice member and the nxp.notice bridge, then submits every severity from
// nxmod_init and one more from a background thread. test_mod_notice calls this
// entry with the runtime's real host table and inspects the queue and overlay.
#include <cstddef>
#include <cstdint>
#include <string>
#include <thread>

#include "nxrt/mod_api.h"

#if defined(_WIN32)
#define TEST_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define TEST_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

struct NxpNoticeMirror {
    uint32_t size;
    uint32_t version;
    void (*post)(int level, const char* text);
};

}  // namespace

TEST_MOD_EXPORT int nxmod_init(const NxModApi* api, const char*) {
    if (!api) return 1;
    if (api->version < 7) return 2;
    if (api->size < offsetof(NxModApi, notice) + sizeof(api->notice)) return 3;
    if (!api->notice) return 4;
    const void* raw = api->get_interface(api, "nxp.notice", 1);
    if (!raw) return 5;
    const auto* table = static_cast<const NxpNoticeMirror*>(raw);
    if (table->size < 16 || table->version != 1 || !table->post) return 6;

    // Reuse one mutable buffer for each call: the host must copy before return.
    std::string text = "fixture info";
    api->notice(api, 2, text.c_str());
    text = "fixture warning";
    api->notice(api, 1, text.c_str());
    text = "fixture error";
    api->notice(api, 0, text.c_str());
    text = "fixture success";
    api->notice(api, 4, text.c_str());
    text = "fixture debug";
    api->notice(api, 3, text.c_str());

    std::string worker_text = "fixture background worker";
    std::thread worker([api, &worker_text] { api->notice(api, 2, worker_text.c_str()); });
    worker.join();
    worker_text.assign("overwritten after the call");

    table->post(2, "fixture through nxp.notice");
    return 0;
}

TEST_MOD_EXPORT int nxmod_early(const NxModApi*, const char*) { return 0; }
