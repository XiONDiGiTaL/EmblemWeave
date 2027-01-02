// SPDX-License-Identifier: GPL-3.0-or-later
// Host-owned code-mod notifications: NxModApi v7 notice, the nxp.notice
// bridge, queue policy, thread safety, shutdown/unload cleanup, and a real
// compiled code-mod fixture exercising the runtime's table.
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <thread>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/mod_notice.h"
#include "nxrt/mod_nxp.h"
#include "nxrt/platform.h"
#include "nxrt/services_api.h"
#include "test_framework.h"

NXTEST_GROUP(mod_notice)

using nxrt::modnotice::View;

NXTEST(text_is_copied_sanitized_utf8_and_bounded) {
    using namespace nxrt::modnotice;
    reset_for_tests();

    std::string input = "  hello\r\nworld\t!\x01\xff  ";
    post("ModA", kLevelInfo, input.c_str());
    input.assign("MUTATED AFTER THE CALL");
    View v;
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("hello\nworld !"));
    CHECK_EQ(v.level, kLevelInfo);

    reset_for_tests();
    v = View{};
    const std::string lines = "1\n2\n3\n4\n5\n6";
    post("ModA", kLevelInfo, lines.c_str());
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("1\n2\n3\n4 5 6"));   // at most four lines

    reset_for_tests();
    v = View{};
    std::string huge(700, 'a');
    post("ModA", kLevelInfo, huge.c_str());
    REQUIRE(poll(0.0, v));
    CHECK(v.text.size() <= kMaxTextBytes);
    CHECK(v.text.size() > 400);
    CHECK(v.text.ends_with("\xE2\x80\xA6"));
    // The truncated prefix is valid UTF-8 (no replacement characters invented).
    for (size_t i = 0; i < v.text.size();) {
        const unsigned char c = static_cast<unsigned char>(v.text[i]);
        const size_t n = c < 0x80 ? 1 : (c & 0xE0) == 0xC0 ? 2 : (c & 0xF0) == 0xE0 ? 3 : 4;
        REQUIRE(i + n <= v.text.size());
        i += n;
    }

    // Null or empty text is ignored; unknown and negative levels show as information.
    reset_for_tests();
    v = View{};
    post("ModA", 2, nullptr);
    post("ModA", 2, "");
    post("ModA", 2, "   \n\t ");
    CHECK(entries_for_tests().empty());
    post("ModA", -7, "neg");
    post("ModA", 99, "unknown");
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.level, kLevelInfo);
    poll(4.0, v);
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.level, kLevelInfo);
    reset_for_tests();
}

NXTEST(queue_priority_expiry_and_fifo_within_a_level) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    post("A", kLevelInfo, "info1");
    post("B", kLevelWarning, "warn1");
    post("C", kLevelInfo, "info2");
    post("B", kLevelError, "err1");
    post("D", kLevelSuccess, "success");
    post("E", kLevelDebug, "debug");
    CHECK_EQ(entries_for_tests().size(), 6u);

    View v;
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("err1"));
    CHECK_EQ(v.level, kLevelError);
    REQUIRE(poll(0.5, v));
    CHECK_EQ(v.text, std::string("err1"));
    CHECK(v.elapsed > 0.49 && v.elapsed < 0.51);

    REQUIRE(poll(8.0, v));   // error expires with 0.5 s left: warning starts and consumes it
    CHECK_EQ(v.text, std::string("warn1"));
    CHECK_EQ(v.level, kLevelWarning);
    CHECK(v.elapsed > 0.49 && v.elapsed < 0.51);

    REQUIRE(poll(6.0, v));   // warning expires with 0.5 s left: first info in FIFO order
    CHECK_EQ(v.text, std::string("info1"));
    CHECK_EQ(v.level, kLevelInfo);

    REQUIRE(poll(4.0, v));
    CHECK_EQ(v.text, std::string("info2"));

    REQUIRE(poll(4.0, v));
    CHECK_EQ(v.text, std::string("success"));

    REQUIRE(poll(4.0, v));
    CHECK_EQ(v.text, std::string("debug"));
    CHECK_EQ(v.level, kLevelDebug);

    CHECK(!poll(3.0, v));   // queue is empty
    CHECK_EQ(v.id, 0u);
    CHECK_EQ(stats_for_tests().expired, 6u);
    CHECK_EQ(stats_for_tests().posted, 6u);
    reset_for_tests();
}

NXTEST(duplicates_coalesce_without_extending_forever) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    post("A", kLevelInfo, "same");
    post("A", kLevelInfo, "same");
    post("A", kLevelInfo, "same");
    post("B", kLevelInfo, "same");   // different owner: a separate notice
    auto all = entries_for_tests();
    REQUIRE(all.size() == 2u);
    CHECK_EQ(all[0].duplicates, 3);
    CHECK_EQ(all[1].owner, std::string("B"));
    CHECK_EQ(stats_for_tests().coalesced, 2u);

    View v;
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.duplicates, 3);
    post("A", kLevelInfo, "same");   // active duplicate: count grows, expiry does not move
    {
        const auto after_dup = entries_for_tests();
        REQUIRE(!after_dup.empty());
        CHECK_EQ(after_dup.front().remaining, v.duration);
    }
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.duplicates, 4);
    REQUIRE(poll(4.0, v));   // the next queued notice starts at elapsed 0
    CHECK_EQ(v.text, std::string("same"));
    CHECK_EQ(v.id == 0, false);
    CHECK(entries_for_tests().size() == 1u);
    reset_for_tests();
}

NXTEST(errors_preempt_lower_priority_without_losing_the_queue) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    post("A", kLevelInfo, "long info");
    View v;
    REQUIRE(poll(1.0, v));
    CHECK_EQ(v.text, std::string("long info"));
    const uint64_t info_id = v.id;

    post("A", kLevelError, "urgent error");
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("urgent error"));
    CHECK_EQ(v.level, kLevelError);
    const auto all = entries_for_tests();
    REQUIRE(all.size() == 2u);
    CHECK(all[0].active);
    CHECK_EQ(all[0].text, std::string("urgent error"));
    CHECK(!all[1].active);
    CHECK_EQ(all[1].id, info_id);
    CHECK(all[1].remaining > 2.9 && all[1].remaining < 3.01);

    REQUIRE(poll(8.0, v));   // error finishes; the preempted info returns with its time left
    CHECK_EQ(v.text, std::string("long info"));
    CHECK_EQ(v.id, info_id);
    CHECK(!poll(3.5, v));   // the resumed info keeps its remaining time, then finishes
    CHECK(stats_for_tests().preempted >= 1u);
    reset_for_tests();
}

NXTEST(flooding_is_bounded_per_mod_and_globally) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    for (int i = 0; i < 40; ++i) {
        const std::string text = "one-mod-" + std::to_string(i);
        post("Flooder", kLevelInfo, text.c_str());
    }
    auto all = entries_for_tests();
    CHECK(all.size() <= kMaxPendingPerOwner);
    CHECK_EQ(stats_for_tests().posted, static_cast<uint64_t>(kMaxPendingPerOwner));
    CHECK(stats_for_tests().dropped_flood >= 32u);
    // A repeated flood of one message coalesces instead of filling the queue.
    reset_for_tests();
    for (int i = 0; i < 100; ++i) post("Repeater", kLevelWarning, "same warning");
    all = entries_for_tests();
    REQUIRE(all.size() == 1u);
    CHECK_EQ(all[0].duplicates, 99);
    CHECK_EQ(stats_for_tests().posted, 1u);
    CHECK_EQ(stats_for_tests().coalesced, 99u);

    // Many mods together still stay under the global bound; an error is still
    // admitted by displacing a lower-priority queued notice.
    reset_for_tests();
    for (int owner = 0; owner < 12; ++owner) {
        for (uint32_t i = 0; i < kMaxPendingPerOwner; ++i) {
            const std::string name = "M" + std::to_string(owner);
            const std::string text = name + "-" + std::to_string(i);
            post(name.c_str(), kLevelInfo, text.c_str());
        }
    }
    all = entries_for_tests();
    CHECK(all.size() <= kMaxPending);
    CHECK(stats_for_tests().dropped_flood > 0);
    // Once one notice is active, the caps still include it: an owner cannot
    // hold one active plus eight queued, and the host cannot hold 33 pending.
    View active_view;
    REQUIRE(poll(0.0, active_view));
    auto owner_entries = [&](const std::string& owner) {
        uint32_t n = 0;
        for (const auto& e : entries_for_tests()) if (e.owner == owner) ++n;
        return n;
    };
    const uint64_t before_m0 = owner_entries("M0");
    CHECK(before_m0 <= kMaxPendingPerOwner);
    for (int i = 0; i < 10; ++i) {
        const std::string text = "M0-after-" + std::to_string(i);
        post("M0", kLevelInfo, text.c_str());
    }
    CHECK(owner_entries("M0") <= kMaxPendingPerOwner);
    CHECK(entries_for_tests().size() <= kMaxPending);
    post("LateError", kLevelError, "important failure");
    all = entries_for_tests();
    CHECK(all.size() <= kMaxPending);
    bool has_error = false;
    for (const auto& e : all) has_error = has_error || e.text == "important failure";
    CHECK(has_error);
    reset_for_tests();
}

NXTEST(background_threads_post_safely) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    std::vector<std::thread> threads;
    for (int t = 0; t < 8; ++t) {
        threads.emplace_back([t] {
            const std::string owner = "ThreadMod" + std::to_string(t);
            for (int i = 0; i < 40; ++i) {
                std::string text = owner + " message " + std::to_string(i);
                const int level = (i % 5 == 0) ? kLevelError : (i % 3 == 0 ? kLevelWarning : kLevelInfo);
                nxrt::modnotice::post(owner.c_str(), level, text.c_str());
                text.assign("reused buffer");
            }
        });
    }
    for (std::thread& th : threads) th.join();
    const auto stats = stats_for_tests();
    CHECK(stats.posted + stats.coalesced + stats.dropped_flood == 8u * 40u);
    CHECK(stats.dropped_flood > 0);
    const auto all = entries_for_tests();
    CHECK(!all.empty() && all.size() <= kMaxPending);
    for (const auto& e : all) {
        CHECK(e.text.find("ThreadMod") != std::string::npos);
        CHECK(e.text.find("reused buffer") == std::string::npos);
        CHECK(e.text.find(" message ") != std::string::npos);
    }
    // Drain without blocking: polling with enough time finishes the bounded queue.
    View v;
    int guard = 0;
    while (poll(10.0, v) && guard++ < 100) {}
    CHECK(guard <= 100);
    CHECK(entries_for_tests().empty());
    reset_for_tests();
}

NXTEST(shutdown_is_safe_for_late_worker_posts_and_release_drops_owner) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    post("A", kLevelInfo, "a active");
    View v;
    REQUIRE(poll(0.0, v));
    post("A", kLevelInfo, "a queued");
    post("B", kLevelInfo, "b queued");
    release_owner("A");
    auto all = entries_for_tests();
    REQUIRE(all.size() == 1u);
    CHECK_EQ(all[0].owner, std::string("B"));
    CHECK(!all[0].active);
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("b queued"));

    shutdown();
    CHECK(!accepting());
    std::vector<std::thread> threads;
    for (int t = 0; t < 4; ++t) {
        threads.emplace_back([] {
            for (int i = 0; i < 25; ++i) nxrt::modnotice::post("Late", 0, "must be ignored safely");
        });
    }
    for (std::thread& th : threads) th.join();
    CHECK_EQ(stats_for_tests().dropped_shutdown, 100u);
    CHECK(entries_for_tests().empty());
    CHECK(!poll(0.0, v));
    reset_for_tests();
    CHECK(accepting());
    reset_for_tests();
}

NXTEST(nxp_notice_bridge_posts_and_advertises) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    const auto* table = nxrt::nxmod::nxp::notice_table();
    REQUIRE(table != nullptr);
    CHECK_EQ(table->size, nxrt::nxmod::nxp::kNoticeSize);
    CHECK_EQ(table->version, 1u);
    REQUIRE(table->post != nullptr);
    const void* raw = nxrt::nxmod::get_interface(nullptr, nxrt::nxmod::nxp::kNoticeName, 1);
    CHECK(raw == table);
    table->post(kLevelWarning, "from nxp");
    View v;
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.text, std::string("from nxp"));
    CHECK_EQ(v.level, kLevelWarning);
    const auto all = entries_for_tests();
    REQUIRE(all.size() == 1u);
    CHECK_EQ(all[0].owner, std::string("nxp"));
    reset_for_tests();
}

#if defined(NXRT_TEST_NOTICE_MOD_PATH)
// A real shared library built against NxModApi v7 is opened and initialized
// with the runtime's real host table. It submits all severities from
// nxmod_init, a notice from its own background thread, and one through
// nxp.notice; the test then reads the host queue and polls it.
NXTEST(real_notice_fixture_posts_through_the_host_table) {
    using namespace nxrt::modnotice;
    reset_for_tests();
    NxModApi api{};
    nxrt::services::modapi::make_mod_api(&api, 0x7100000000ull);
    CHECK_EQ(api.version, 7u);
    REQUIRE(api.notice != nullptr);
    REQUIRE(api.get_interface != nullptr);
    const void* raw = api.get_interface(&api, nxrt::nxmod::nxp::kNoticeName, 1);
    CHECK(raw == nxrt::nxmod::nxp::notice_table());

    const std::filesystem::path path(std::string(NXRT_TEST_NOTICE_MOD_PATH));
    void* lib = nxrt::platform::library_open(path.string().c_str());
    REQUIRE(lib != nullptr);
    using InitFn = int (*)(const NxModApi*, const char*);
    const auto init = reinterpret_cast<InitFn>(nxrt::platform::library_symbol(lib, "nxmod_init"));
    REQUIRE(init != nullptr);
    CHECK_EQ(init(&api, ""), 0);
    nxrt::platform::library_close(lib);

    auto all = entries_for_tests();
    REQUIRE(all.size() == 7u);
    bool saw_info = false, saw_warning = false, saw_error = false, saw_success = false, saw_debug = false;
    bool saw_worker = false, saw_nxp = false;
    for (const auto& e : all) {
        saw_info = saw_info || e.text == "fixture info";
        saw_warning = saw_warning || e.text == "fixture warning";
        saw_error = saw_error || e.text == "fixture error";
        saw_success = saw_success || e.text == "fixture success";
        saw_debug = saw_debug || e.text == "fixture debug";
        saw_worker = saw_worker || e.text == "fixture background worker";
        saw_nxp = saw_nxp || (e.owner == "nxp" && e.text == "fixture through nxp.notice");
    }
    CHECK(saw_info && saw_warning && saw_error && saw_success && saw_debug);
    CHECK(saw_worker);
    CHECK(saw_nxp);
    View v;
    REQUIRE(poll(0.0, v));
    CHECK_EQ(v.level, kLevelError);   // the error is shown first
    CHECK_EQ(v.text, std::string("fixture error"));
    reset_for_tests();
}
#else
NXTEST(real_notice_fixture_posts_through_the_host_table) {
    nxtest::skip("NXRT_TEST_NOTICE_MOD_PATH is not defined");
}
#endif

#if defined(NXRT_TEST_DECLINE_MOD_PATH)
// A real mod that posts a notice in nxmod_early and then declines: withdraw()
// must release the notice owner, so none of its text survives in the queue.
NXTEST(declining_mod_notice_is_withdrawn_by_the_loader) {
    using namespace nxrt;
    using namespace nxrt::modnotice;
    namespace fs = std::filesystem;
    reset_for_tests();
    std::error_code ec;
    const fs::path root = fs::temp_directory_path() /
                          ("nxrt-notice-decline-" + std::to_string(static_cast<unsigned long>(platform::process_id())));
    fs::remove_all(root, ec);
    const fs::path exefs = root / "mods" / "D_NoticeDecline" / "exefs";
    fs::create_directories(exefs, ec);
    REQUIRE(!ec);
#ifdef _WIN32
    const fs::path target = exefs / "decline.dll";
#else
    const fs::path target = exefs / "decline.so";
#endif
    fs::copy_file(std::string(NXRT_TEST_DECLINE_MOD_PATH), target, fs::copy_options::overwrite_existing, ec);
    REQUIRE(!ec);

    const fs::path log = root / "weavecore.log";
    LogOptions o;
    const std::string log_text = log.string();
    o.path = log_text.c_str();
    o.to_stderr = false;
    log_init(o);
    const std::string saved_mods = config_get_str("fs", "mods", "mods");
    config_set("fs", "mods", (root / "mods").string().c_str());
    services::modapi::reset_loader_for_tests();
    services::modapi::load_dll_mods(0x7100000000ull, 0);
    const std::string report_path = services::modapi::mods_report_path();
    std::ifstream in(report_path, std::ios::binary);
    const std::string report((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());

    config_set("fs", "mods", saved_mods.c_str());
    log_shutdown();
    services::modapi::reset_loader_for_tests();
    fs::remove_all(root, ec);

    CHECK(report.find("\"status\":\"declined-at-load\"") != std::string::npos);
    CHECK(entries_for_tests().empty());   // withdraw() released the declined mod's notice
    reset_for_tests();
}
#else
NXTEST(declining_mod_notice_is_withdrawn_by_the_loader) {
    nxtest::skip("NXRT_TEST_DECLINE_MOD_PATH is not defined");
}
#endif
