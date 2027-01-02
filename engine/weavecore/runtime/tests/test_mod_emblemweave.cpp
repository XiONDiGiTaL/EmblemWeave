// SPDX-License-Identifier: GPL-3.0-or-later
// EmblemWeave extension interfaces (include/nxrt/mod_emblemweave.h): ABI layout, owner-bound get_interface lookup,
// events, mod identity/requirements, versioned services with stale-safe handles, per-mod storage, a real compiled
// fixture through the loader, failure isolation and a small dispatch benchmark.
#include "test_framework.h"

#include "nxrt/abi.h"
#include "nxrt/config.h"
#include "nxrt/hooks.h"
#include "nxrt/log.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_emblemweave.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/platform.h"
#include "nxrt/services_api.h"
#include "../src/services/mod_emblemweave_internal.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

NXTEST_GROUP(mod_extensions)

namespace {

using nxrt::services::modext::ResolveResult;

static_assert(sizeof(void*) == 8, "the extension table layouts below are for the 64-bit runtime");
static_assert(sizeof(EmblemWeaveGameEvent) == 16, "game event is 16 bytes");
static_assert(sizeof(EmblemWeaveServiceEvent) == 208, "service event is 208 bytes");
static_assert(sizeof(EmblemWeaveEventView) == 48, "event view is 48 bytes");
static_assert(sizeof(EmblemWeaveEventTypeInfo) == 208, "event type info is 208 bytes");
static_assert(sizeof(EmblemWeaveModInfo) == 608, "mod info is 608 bytes");
static_assert(sizeof(EmblemWeaveServiceInfo) == 208, "service info is 208 bytes");
static_assert(sizeof(EmblemWeaveStorageInfo) == 24, "storage info is 24 bytes");
static_assert(sizeof(EmblemWeaveEvents) == 64, "events table is 64 bytes");
static_assert(sizeof(EmblemWeaveMods) == 56, "mods table is 56 bytes");
static_assert(sizeof(EmblemWeaveServices) == 80, "services table is 80 bytes");
static_assert(sizeof(EmblemWeaveStorage) == 64, "storage table is 64 bytes");
static_assert(offsetof(EmblemWeaveEvents, size) == 0 && offsetof(EmblemWeaveEvents, version) == 4,
              "tables start with size then version");
static_assert(offsetof(EmblemWeaveEvents, subscribe) == 24, "subscribe follows register_type");
static_assert(offsetof(EmblemWeaveEventView, sequence) == 16 && offsetof(EmblemWeaveEventView, payload) == 32,
              "event view order");
static_assert(offsetof(EmblemWeaveModInfo, id) == 32 && offsetof(EmblemWeaveModInfo, reason) == 480, "mod info order");
static_assert(offsetof(EmblemWeaveServices, acquire) == 32 && offsetof(EmblemWeaveStorage, recover) == 56,
              "service and storage table order");
static_assert(NXMOD_API_VERSION == 7, "NxModApi stays at version 7; the extensions use named interfaces");

std::string pid_suffix() { return std::to_string(static_cast<unsigned long>(nxrt::platform::process_id())); }

const EmblemWeaveEvents* events_of(const NxModApi* api) {
    return static_cast<const EmblemWeaveEvents*>(api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, 1));
}
const EmblemWeaveMods* mods_of(const NxModApi* api) {
    return static_cast<const EmblemWeaveMods*>(api->get_interface(api, EMBLEMWEAVE_MODS_NAME, 1));
}
const EmblemWeaveServices* services_of(const NxModApi* api) {
    return static_cast<const EmblemWeaveServices*>(api->get_interface(api, EMBLEMWEAVE_SERVICES_NAME, 1));
}
const EmblemWeaveStorage* storage_of(const NxModApi* api) {
    return static_cast<const EmblemWeaveStorage*>(api->get_interface(api, EMBLEMWEAVE_STORAGE_NAME, 1));
}

EmblemWeaveModInfo blank_mod_info() {
    EmblemWeaveModInfo info{};
    info.size = sizeof(info);
    info.version = 1;
    return info;
}

struct TempDir {
    std::filesystem::path path;
    explicit TempDir(const std::string& tag) {
        std::error_code ec;
        path = std::filesystem::temp_directory_path() / ("nxrt-modext-" + tag + "-" + pid_suffix());
        std::filesystem::remove_all(path, ec);
        std::filesystem::create_directories(path, ec);
    }
    ~TempDir() {
        std::error_code ec;
        std::filesystem::remove_all(path, ec);
    }
    std::string str() const { return path.string(); }
    std::string sub(const std::string& leaf) {
        const std::filesystem::path p = path / leaf;
        std::error_code ec;
        std::filesystem::create_directories(p, ec);
        return p.string();
    }
};

void set_env(const char* name, const std::string& value) {
#ifdef _WIN32
    _putenv_s(name, value.c_str());
#else
    setenv(name, value.c_str(), 1);
#endif
}
void clear_env(const char* name) {
#ifdef _WIN32
    _putenv_s(name, "");
#else
    unsetenv(name);
#endif
}

std::string read_text(const std::filesystem::path& p) {
    std::ifstream in(p, std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
}
std::vector<std::string> read_lines(const std::filesystem::path& p) {
    std::ifstream in(p, std::ios::binary);
    std::vector<std::string> lines;
    std::string line;
    while (std::getline(in, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        lines.push_back(line);
    }
    return lines;
}

// ---- events test helpers ----
struct EventLog {
    std::vector<std::string> lines;
    uint32_t emit_rc = -999;
    uint32_t cancelled_calls = 0;
    uint32_t nested_calls = 0;
    uint32_t reentrant_sub = 0;
    uint32_t victim_sub = 0;
    const EmblemWeaveEvents* events = nullptr;
    uint32_t inner_type = 0;
};
int filter_positive(const EmblemWeaveEventView* event, void* user) {
    (void)user;
    if (!event || !event->payload || event->payload_size < 4) return 0;
    uint32_t value = 0;
    std::memcpy(&value, event->payload, 4);
    return value >= 5 ? 1 : 0;
}
void log_handler_name_a(EmblemWeaveEventView*, void* user) {
    static_cast<EventLog*>(user)->lines.push_back("A");
}
void log_handler_name_b(EmblemWeaveEventView*, void* user) {
    static_cast<EventLog*>(user)->lines.push_back("B");
}
void log_handler_name_c(EmblemWeaveEventView*, void* user) {
    static_cast<EventLog*>(user)->lines.push_back("C");
}
void cancelling_handler(EmblemWeaveEventView* event, void* user) {
    auto* log = static_cast<EventLog*>(user);
    if (event) event->cancelled = 1;
    log->lines.push_back("cancel");
}
void cancellable_handler(EmblemWeaveEventView* event, void* user) {
    auto* log = static_cast<EventLog*>(user);
    if (event) event->cancelled = 1;
    log->lines.push_back("cancelled");
}
void after_handler(EmblemWeaveEventView*, void* user) {
    static_cast<EventLog*>(user)->lines.push_back("after");
}
void nested_handler(EmblemWeaveEventView*, void* user) {
    auto* log = static_cast<EventLog*>(user);
    log->lines.push_back("outer");
    if (log->events && log->inner_type) {
        const uint32_t v = 5;
        log->emit_rc = static_cast<uint32_t>(log->events->emit(log->events, log->inner_type, &v, sizeof v));
    }
    if (log->events && log->victim_sub) log->events->unsubscribe(log->events, log->victim_sub);
    if (log->events) {
        // A subscription added during dispatch must not run in the current dispatch.
        log->reentrant_sub = log->events->subscribe(log->events, log->inner_type, 0, nullptr, nullptr, &log_handler_name_c, log);
    }
}
void nested_inner_handler(EmblemWeaveEventView*, void* user) {
    auto* log = static_cast<EventLog*>(user);
    ++log->nested_calls;
    log->lines.push_back("inner");
}
void victim_handler(EmblemWeaveEventView*, void* user) {
    static_cast<EventLog*>(user)->lines.push_back("victim");
}
void atomic_handler(EmblemWeaveEventView*, void* user) {
    static_cast<std::atomic<uint64_t>*>(user)->fetch_add(1, std::memory_order_relaxed);
}
int g_throw_filter_calls = 0;
int g_throw_handler_calls = 0;
int g_after_throw_calls = 0;
int throwing_filter(const EmblemWeaveEventView*, void*) {
    ++g_throw_filter_calls;
    throw std::runtime_error("fixture filter failure");
}
void throwing_handler(EmblemWeaveEventView*, void*) {
    ++g_throw_handler_calls;
    throw std::runtime_error("fixture handler failure");
}
void after_throw_handler(EmblemWeaveEventView*, void*) { ++g_after_throw_calls; }

struct HostProbe {
    uint32_t ready_count = 0;
    uint32_t shutdown_count = 0;
    uint32_t payload_version = 0;
    uint32_t calls = 0;
    uint64_t last_seq = 0;
};
void host_ready_handler(EmblemWeaveEventView* event, void* user) {
    auto* p = static_cast<HostProbe*>(user);
    if (!event || !event->payload || event->payload_size < sizeof(EmblemWeaveGameEvent)) return;
    const auto* e = static_cast<const EmblemWeaveGameEvent*>(event->payload);
    ++p->calls;
    p->ready_count = e->mod_count;
    p->payload_version = e->version;
    p->last_seq = event->sequence;
}
void host_shutdown_handler(EmblemWeaveEventView* event, void* user) {
    auto* p = static_cast<HostProbe*>(user);
    if (!event || !event->payload || event->payload_size < sizeof(EmblemWeaveGameEvent)) return;
    const auto* e = static_cast<const EmblemWeaveGameEvent*>(event->payload);
    ++p->calls;
    p->shutdown_count = e->mod_count;
    p->last_seq = event->sequence;
}

// ---- service test helpers ----
struct ServiceTableV2 {
    uint32_t size;
    uint32_t version;
    uint64_t magic;
    uint64_t extra;
};
struct ServiceTableV3 {
    ServiceTableV2 v2;
    uint64_t more;
};
ServiceTableV2 g_service_v2{sizeof(ServiceTableV2), 2, 0x1122334455667788ull, 0x99};
ServiceTableV3 g_service_v3{{sizeof(ServiceTableV3), 3, 0xAABBCCDDEEFF0011ull, 0x22}, 0x33};
uint32_t g_bad_table_short[2] = {4, 1};
uint32_t g_bad_table_version[2] = {8, 0};

struct ServiceEvents {
    std::vector<std::string> published;
    std::vector<std::string> withdrawn;
    uint32_t last_pub_version = 0;
    uint32_t last_with_version = 0;
};
void on_service_published(EmblemWeaveEventView* event, void* user) {
    auto* s = static_cast<ServiceEvents*>(user);
    if (!event || !event->payload || event->payload_size < sizeof(EmblemWeaveServiceEvent)) return;
    const auto* e = static_cast<const EmblemWeaveServiceEvent*>(event->payload);
    s->published.emplace_back(std::string(e->name) + "|" + e->provider);
    s->last_pub_version = e->service_version;
}
void on_service_withdrawn(EmblemWeaveEventView* event, void* user) {
    auto* s = static_cast<ServiceEvents*>(user);
    if (!event || !event->payload || event->payload_size < sizeof(EmblemWeaveServiceEvent)) return;
    const auto* e = static_cast<const EmblemWeaveServiceEvent*>(event->payload);
    s->withdrawn.emplace_back(std::string(e->name) + "|" + e->provider);
    s->last_with_version = e->service_version;
}

}  // namespace

NXTEST(layout_and_owner_bound_discovery) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const std::string dir = "/tmp/nxrt-modext-layout";
    const NxModApi* api = add_test_owner("Test/Test.so", dir.c_str());
    REQUIRE(api != nullptr);
    CHECK_EQ(api->version, 7u);
    CHECK_EQ(api->size, sizeof(NxModApi));
    const auto* ev = events_of(api);
    const auto* md = mods_of(api);
    const auto* sv = services_of(api);
    const auto* st = storage_of(api);
    REQUIRE(ev && md && sv && st);
    CHECK_EQ(ev->size, sizeof(EmblemWeaveEvents));
    CHECK_EQ(ev->version, 1u);
    CHECK_EQ(md->version, 1u);
    CHECK_EQ(sv->version, 1u);
    CHECK_EQ(st->version, 1u);
    CHECK((ev->capabilities & EMBLEMWEAVE_EVENTS_CAP_CUSTOM_TYPES) != 0);
    CHECK((ev->capabilities & EMBLEMWEAVE_EVENTS_CAP_PRIORITY_ORDER) != 0);
    CHECK((md->capabilities & EMBLEMWEAVE_MODS_CAP_DEPENDENCY_ORDER) != 0);
    CHECK((sv->capabilities & EMBLEMWEAVE_SERVICES_CAP_STALE_SAFE_HANDLES) != 0);
    CHECK((st->capabilities & EMBLEMWEAVE_STORAGE_CAP_BACKUP) != 0);
    // Version 0 means any compatible version; a newer request is refused; unknown/case-wrong names are refused.
    CHECK(api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, 0) == ev);
    CHECK(api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, 2) == nullptr);
    CHECK(api->get_interface(api, "EmblemWeave.events", 1) == nullptr);
    CHECK(api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, 1) == ev);
    // A table from another interface kind is not accepted by a method.
    CHECK_EQ(ev->register_type(reinterpret_cast<const EmblemWeaveEvents*>(md), "test.bad", 0), 0u);
    // Unbound api pointers get nothing.
    NxModApi fake{};
    fake.version = NXMOD_API_VERSION;
    fake.size = sizeof(NxModApi);
    fake.get_interface = &nxrt::nxmod::get_interface;
    CHECK(fake.get_interface(&fake, EMBLEMWEAVE_EVENTS_NAME, 1) == nullptr);
    withdraw(api);
    // After withdrawal the tables refuse calls; stale storage calls report STALE.
    CHECK_EQ(ev->register_type(ev, "test.after", 0), 0u);
    uint32_t out_size = 0;
    CHECK_EQ(st->read(st, "key", nullptr, nullptr, 0, &out_size), EMBLEMWEAVE_STORAGE_ERR_STALE);
    CHECK(mods_of(api) == nullptr);
    reset_for_tests();
}

NXTEST(events_priority_filter_order_cancel_and_reentrancy) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* owner_a = add_test_owner("A/A.so", "/tmp/nxrt-modext-A");
    const NxModApi* owner_b = add_test_owner("B/B.so", "/tmp/nxrt-modext-B");
    const NxModApi* owner_c = add_test_owner("C/C.so", "/tmp/nxrt-modext-C");
    const auto* ev_a = events_of(owner_a);
    const auto* ev_b = events_of(owner_b);
    const auto* ev_c = events_of(owner_c);
    REQUIRE(ev_a && ev_b && ev_c);
    EventLog log;
    log.events = ev_a;
    const uint32_t type = ev_a->register_type(ev_a, "test.signal", EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE);
    REQUIRE(type >= EMBLEMWEAVE_EVENT_CUSTOM_FIRST);
    CHECK_EQ(ev_a->register_type(ev_a, "test.signal", 0), 0u);   // duplicate
    CHECK_EQ(ev_b->register_type(ev_b, "test.signal", 0), 0u);   // duplicate across mods
    CHECK_EQ(ev_a->register_type(ev_a, "Bad Name", 0), 0u);
    CHECK_EQ(ev_a->register_type(ev_a, "test.bad", EMBLEMWEAVE_EVENT_FLAG_HOST_ONLY), 0u);
    CHECK_EQ(ev_b->register_type(ev_b, "test.other", 0) >= EMBLEMWEAVE_EVENT_CUSTOM_FIRST, true);

    // Priority 10 runs before 0; equal priority keeps registration order. Filter drops payload < 5.
    const uint32_t sub_c = ev_c->subscribe(ev_c, type, 10, nullptr, nullptr, &log_handler_name_c, &log);
    const uint32_t sub_b = ev_b->subscribe(ev_b, type, 10, &filter_positive, &log, &log_handler_name_b, &log);
    const uint32_t sub_a = ev_a->subscribe(ev_a, type, 0, nullptr, nullptr, &log_handler_name_a, &log);
    REQUIRE(sub_c && sub_b && sub_a);
    CHECK_EQ(ev_a->listener_count(ev_a, type), 3u);
    uint32_t value = 7;
    CHECK_EQ(ev_a->emit(ev_a, type, &value, sizeof value), 1);
    CHECK(log.lines == (std::vector<std::string>{"C", "B", "A"}));
    log.lines.clear();
    value = 1;
    CHECK_EQ(ev_a->emit(ev_a, type, &value, sizeof value), 1);
    CHECK(log.lines == (std::vector<std::string>{"C", "A"}));
    // Non-owners cannot emit custom types or host types, and invalid payloads are refused.
    CHECK_EQ(ev_b->emit(ev_b, type, &value, sizeof value), -1);
    CHECK_EQ(ev_a->emit(ev_a, EMBLEMWEAVE_EVENT_GAME_READY, nullptr, 0), -1);
    CHECK_EQ(ev_a->emit(ev_a, 0xFFFFFFu, nullptr, 0), -1);
    CHECK_EQ(ev_a->emit(ev_a, type, nullptr, 4), -1);
    CHECK_EQ(ev_a->emit(ev_a, type, nullptr, 0), 1);
    // Only the owner can unsubscribe its own subscription.
    CHECK_EQ(ev_a->unsubscribe(ev_a, sub_b), 0);
    CHECK_EQ(ev_b->unsubscribe(ev_b, sub_b), 1);
    CHECK_EQ(ev_b->unsubscribe(ev_b, sub_b), 0);
    CHECK_EQ(ev_a->listener_count(ev_a, type), 2u);
    CHECK_EQ(ev_a->unsubscribe(ev_a, sub_c), 0);
    CHECK_EQ(ev_c->unsubscribe(ev_c, sub_c), 1);
    CHECK_EQ(ev_a->unsubscribe(ev_a, sub_a), 1);
    CHECK_EQ(ev_a->listener_count(ev_a, type), 0u);

    // Type info carries name, owner id and flags.
    EmblemWeaveEventTypeInfo info{};
    info.size = sizeof(info);
    info.version = 1;
    REQUIRE(ev_b->type_info(ev_b, type, &info) == 1);
    CHECK_EQ(std::string(info.name), std::string("test.signal"));
    CHECK_EQ(std::string(info.owner), identity_for(owner_a));
    CHECK((info.flags & EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE) != 0);
    info.size = 8;
    CHECK_EQ(ev_b->type_info(ev_b, type, &info), 0);
    info.size = sizeof(info);
    CHECK_EQ(ev_b->type_info(ev_b, 0xFFFFFFu, &info), 0);

    // Cancellation: a higher-priority listener stops the lower-priority ones and emit returns 0.
    log.lines.clear();
    const uint32_t sub_cancel_hi = ev_b->subscribe(ev_b, type, 20, nullptr, nullptr, &cancellable_handler, &log);
    const uint32_t sub_after = ev_c->subscribe(ev_c, type, -5, nullptr, nullptr, &after_handler, &log);
    REQUIRE(sub_cancel_hi && sub_after);
    CHECK_EQ(ev_a->emit(ev_a, type, &value, sizeof value), 0);
    CHECK(log.lines == (std::vector<std::string>{"cancelled"}));
    CHECK_EQ(ev_b->unsubscribe(ev_b, sub_cancel_hi), 1);
    CHECK_EQ(ev_c->unsubscribe(ev_c, sub_after), 1);

    // A non-cancellable type ignores cancelled writes and still runs later listeners.
    const uint32_t plain = ev_a->register_type(ev_a, "test.plain", 0);
    REQUIRE(plain != 0);
    const uint32_t plain_cancel = ev_b->subscribe(ev_b, plain, 10, nullptr, nullptr, &cancelling_handler, &log);
    const uint32_t plain_after = ev_c->subscribe(ev_c, plain, 0, nullptr, nullptr, &log_handler_name_a, &log);
    REQUIRE(plain_cancel && plain_after);
    log.lines.clear();
    CHECK_EQ(ev_a->emit(ev_a, plain, nullptr, 0), 1);
    CHECK(log.lines == (std::vector<std::string>{"cancel", "A"}));
    CHECK_EQ(ev_b->unsubscribe(ev_b, plain_cancel), 1);
    CHECK_EQ(ev_c->unsubscribe(ev_c, plain_after), 1);

    // Reentrant emit: outer handler emits an inner event, unsubscribes a not-yet-run listener, and adds a new
    // listener that must wait until the next dispatch.
    const uint32_t inner = ev_a->register_type(ev_a, "test.inner", 0);
    REQUIRE(inner != 0);
    const uint32_t outer = ev_a->register_type(ev_a, "test.outer", 0);
    REQUIRE(outer != 0);
    log.inner_type = inner;
    log.events = ev_a;
    log.lines.clear();
    const uint32_t outer_sub2 = ev_a->subscribe(ev_a, outer, 0, nullptr, nullptr, &nested_handler, &log);
    const uint32_t victim = ev_a->subscribe(ev_a, outer, -10, nullptr, nullptr, &victim_handler, &log);
    const uint32_t inner_sub = ev_b->subscribe(ev_b, inner, 0, nullptr, nullptr, &nested_inner_handler, &log);
    log.victim_sub = victim;
    REQUIRE(outer_sub2 && victim && inner_sub);
    CHECK_EQ(ev_a->emit(ev_a, outer, nullptr, 0), 1);
    CHECK_EQ(log.emit_rc, 1u);
    CHECK_EQ(log.nested_calls, 1u);
    CHECK(log.lines == (std::vector<std::string>{"outer", "inner"}));   // victim skipped; inner "C" waits
    log.lines.clear();
    CHECK_EQ(ev_a->emit(ev_a, inner, nullptr, 0), 1);
    CHECK(log.lines == (std::vector<std::string>{"inner", "C"}));   // next dispatch runs the added listener
    CHECK_EQ(ev_a->unsubscribe(ev_a, outer_sub2), 1);
    CHECK_EQ(ev_b->unsubscribe(ev_b, inner_sub), 1);
    CHECK_EQ(ev_a->unsubscribe(ev_a, log.reentrant_sub), 1);

    // Host events: subscribe, emit, payload, sequence and owner cleanup.
    HostProbe probe;
    const uint32_t ready_sub = ev_b->subscribe(ev_b, EMBLEMWEAVE_EVENT_GAME_READY, 0, nullptr, nullptr, &host_ready_handler, &probe);
    const uint32_t down_sub = ev_b->subscribe(ev_b, EMBLEMWEAVE_EVENT_GAME_SHUTDOWN, 0, nullptr, nullptr, &host_shutdown_handler, &probe);
    REQUIRE(ready_sub && down_sub);
    emit_game_ready(3);
    CHECK_EQ(probe.ready_count, 3u);
    CHECK_EQ(probe.payload_version, 1u);
    CHECK_EQ(probe.calls, 1u);
    emit_game_shutdown(2);
    CHECK_EQ(probe.shutdown_count, 2u);
    CHECK_EQ(probe.calls, 2u);
    CHECK(probe.last_seq > 1u);
    // Owner A withdraw removes its custom types and listeners for every mod.
    withdraw(owner_a);
    EmblemWeaveEventTypeInfo gone{};
    gone.size = sizeof(gone);
    gone.version = 1;
    CHECK_EQ(ev_b->type_info(ev_b, type, &gone), 0);
    CHECK_EQ(ev_b->listener_count(ev_b, type), 0u);
    CHECK_EQ(ev_a->emit(ev_a, type, &value, sizeof value), -1);
    // Owner B's host subscription still works, then B withdraw removes it and no callback runs after shutdown.
    emit_game_ready(1);
    CHECK_EQ(probe.ready_count, 1u);
    withdraw(owner_b);
    emit_game_ready(9);
    CHECK_EQ(probe.ready_count, 1u);
    withdraw(owner_c);
    reset_for_tests();
}

NXTEST(events_dispatch_is_thread_safe) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* owner = add_test_owner("A/A.so", "/tmp/nxrt-modext-threads");
    const NxModApi* listener = add_test_owner("B/B.so", "/tmp/nxrt-modext-threads-b");
    const auto* ev = events_of(owner);
    const auto* listen = events_of(listener);
    REQUIRE(ev && listen);
    const uint32_t type = ev->register_type(ev, "test.concurrent", 0);
    REQUIRE(type != 0);
    std::atomic<uint64_t> calls{0};
    const uint32_t sub = listen->subscribe(listen, type, 0, nullptr, nullptr, &atomic_handler, &calls);
    REQUIRE(sub != 0);
    constexpr int kThreads = 4;
    constexpr int kEach = 500;
    std::array<std::thread, kThreads> threads;
    for (int t = 0; t < kThreads; ++t) {
        threads[static_cast<std::size_t>(t)] = std::thread([ev, type] {
            for (int i = 0; i < kEach; ++i) ev->emit(ev, type, nullptr, 0);
        });
    }
    for (auto& t : threads) t.join();
    CHECK_EQ(calls.load(), static_cast<uint64_t>(kThreads) * kEach);
    withdraw(owner);
    withdraw(listener);
    reset_for_tests();
}

NXTEST(mods_identity_requirements_order_and_conflicts) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const std::string root = std::filesystem::temp_directory_path().string() + "/nxrt-modext-mods-" + pid_suffix();
    const struct Cleanup {
        std::string root;
        ~Cleanup() {
            std::error_code ec;
            std::filesystem::remove_all(root, ec);
        }
    } cleanup{root};
    auto add = [&](const std::string& folder) { return add_test_owner((folder + "/" + folder + ".so").c_str(), (root + "/" + folder).c_str()); };
    const NxModApi* alpha = add("Alpha");      // loaded before Beta, requires Beta >= 2 -> must start after Beta
    const NxModApi* beta = add("Beta");        // requires optional Gamma (present), optional Missing (absent)
    const NxModApi* gamma = add("Gamma");
    const NxModApi* delta = add("Delta");      // required missing provider -> declined
    const NxModApi* eps = add("Epsilon");      // provider version too low -> declined
    const NxModApi* clash1 = add("ClashOne");
    const NxModApi* clash2 = add("ClashTwo");
    const NxModApi* cyc1 = add("CycleOne");
    const NxModApi* cyc2 = add("CycleTwo");
    const NxModApi* self = add("Selfy");
    REQUIRE(alpha && beta && gamma && delta && eps && clash1 && clash2 && cyc1 && cyc2 && self);

    // Discovery before declaration uses the folder leaf as the default id; declare sets the version and flag.
    {
        auto* mods = mods_of(alpha);
        REQUIRE(mods);
        CHECK_EQ(mods->count(mods), 10u);
        EmblemWeaveModInfo info = blank_mod_info();
        REQUIRE(mods->info(mods, 0, &info) == 1);
        CHECK_EQ(std::string(info.id), std::string("alpha"));
        CHECK_EQ(std::string(info.name), std::string("Alpha/Alpha.so"));
        CHECK_EQ(info.declared_version, 0u);
        CHECK((info.flags & EMBLEMWEAVE_MOD_FLAG_DECLARED) == 0);
        CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_LOADED));
        CHECK_EQ(info.early_rc, -1);
        CHECK_EQ(info.init_rc, -1);
        CHECK_EQ(std::string(info.folder), root + "/Alpha");
        info.size = 8;
        CHECK_EQ(mods->info(mods, 0, &info), 0);
    }
    auto mods = mods_of(alpha);
    auto bmods = mods_of(beta);
    auto gmods = mods_of(gamma);
    auto dmods = mods_of(delta);
    auto emods = mods_of(eps);
    auto c1mods = mods_of(clash1);
    auto c2mods = mods_of(clash2);
    auto y1mods = mods_of(cyc1);
    auto y2mods = mods_of(cyc2);
    auto smods = mods_of(self);
    REQUIRE(mods && bmods && gmods && dmods && emods && c1mods && c2mods && y1mods && y2mods && smods);
    CHECK_EQ(mods->declare(mods, "Bad Id", 1), 0);
    CHECK_EQ(mods->declare(mods, "alpha", 0), 0);
    CHECK_EQ(mods->declare(mods, "alpha", 1), 1);
    CHECK_EQ(mods->declare(mods, "alpha", 2), 0);   // once
    CHECK_EQ(bmods->declare(bmods, "beta", 2), 1);
    CHECK_EQ(gmods->declare(gmods, "gamma", 3), 1);
    CHECK_EQ(dmods->declare(dmods, "delta", 1), 1);
    CHECK_EQ(emods->declare(emods, "epsilon", 1), 1);
    CHECK_EQ(c1mods->declare(c1mods, "clash", 1), 1);
    CHECK_EQ(c2mods->declare(c2mods, "clash", 1), 1);
    CHECK_EQ(y1mods->declare(y1mods, "cycleone", 1), 1);
    CHECK_EQ(y2mods->declare(y2mods, "cycletwo", 1), 1);
    CHECK_EQ(smods->declare(smods, "selfy", 1), 1);

    REQUIRE(mods->require(mods, "beta", 2, 0) == 1);
    REQUIRE(bmods->require(bmods, "gamma", 1, EMBLEMWEAVE_DEP_OPTIONAL) == 1);
    REQUIRE(bmods->require(bmods, "missing", 1, EMBLEMWEAVE_DEP_OPTIONAL) == 1);
    CHECK_EQ(bmods->require(bmods, "gamma", 2, 0), 0);                 // duplicate
    CHECK_EQ(bmods->require(bmods, "bad id", 1, 0), 0);
    CHECK_EQ(bmods->require(bmods, "beta", 1, 0x80), 0);               // unknown flag
    REQUIRE(dmods->require(dmods, "absent", 1, 0) == 1);
    REQUIRE(emods->require(emods, "beta", 5, 0) == 1);
    REQUIRE(y1mods->require(y1mods, "cycletwo", 1, 0) == 1);
    REQUIRE(y2mods->require(y2mods, "cycleone", 1, 0) == 1);
    REQUIRE(smods->require(smods, "selfy", 1, 0) == 1);

    const ResolveResult result = resolve_dependencies();
    // Runnable: Gamma must precede Beta (required/optional provider order) and Beta must precede Alpha.
    std::vector<std::string> order;
    for (const NxModApi* api : result.order) order.push_back(identity_for(api));
    REQUIRE(order.size() == 3u);
    CHECK_EQ(order[0], std::string("gamma"));
    CHECK_EQ(order[1], std::string("beta"));
    CHECK_EQ(order[2], std::string("alpha"));
    // The mod table order itself is still load order.
    {
        EmblemWeaveModInfo info = blank_mod_info();
        REQUIRE(mods->info(mods, 0, &info) == 1);
        CHECK_EQ(std::string(info.id), std::string("alpha"));
    }
    // Declining mods and reasons.
    auto reason_of = [&](const char* id) {
        for (const auto& [api, reason] : result.declined)
            if (identity_for(api) == id) return reason;
        return std::string();
    };
    CHECK(reason_of("delta").find("absent") != std::string::npos);
    CHECK(reason_of("epsilon").find("found 2") != std::string::npos);
    CHECK(reason_of("clash").find("duplicate mod id") != std::string::npos);
    CHECK(reason_of("cycleone").find("cycle") != std::string::npos);
    CHECK(reason_of("cycletwo").find("cycle") != std::string::npos);
    CHECK(reason_of("selfy").find("itself") != std::string::npos);
    CHECK_EQ(result.declined.size(), 7u);   // 2 clash + 2 cycle + self + delta + epsilon
    // A late declare/require is refused; querying mod states from a fresh observer shows declined + reasons.
    const NxModApi* observer = add_test_owner("Observer/Observer.so", (root + "/Observer").c_str());
    auto obs_mods = mods_of(observer);
    REQUIRE(obs_mods);
    CHECK_EQ(obs_mods->declare(obs_mods, "observer", 1), 0);
    CHECK_EQ(obs_mods->require(obs_mods, "beta", 1, 0), 0);
    EmblemWeaveModInfo info = blank_mod_info();
    REQUIRE(obs_mods->find(obs_mods, "beta", &info) == 1);
    CHECK_EQ(info.declared_version, 2u);
    CHECK((info.flags & EMBLEMWEAVE_MOD_FLAG_REQUIREMENTS) != 0);
    CHECK((info.flags & EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING) != 0);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_LOADED));
    REQUIRE(obs_mods->find(obs_mods, "delta", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_DECLINED));
    CHECK(info.reason[0] != '\0');
    CHECK(std::string(info.reason).find("absent") != std::string::npos);
    REQUIRE(obs_mods->find(obs_mods, "epsilon", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_DECLINED));
    // mark_started / mark_early / early decline states reach ModInfo.
    mark_early(gamma, 0);
    mark_started(gamma, 0);
    REQUIRE(obs_mods->find(obs_mods, "gamma", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_STARTED));
    CHECK_EQ(info.early_rc, 0);
    CHECK_EQ(info.init_rc, 0);
    const NxModApi* early_decline = add_test_owner("EarlyDecline/E.so", (root + "/EarlyDecline").c_str());
    mark_early(early_decline, 7);
    REQUIRE(obs_mods->find(obs_mods, "earlydecline", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_DECLINED));
    CHECK(std::string(info.reason).find("7") != std::string::npos);
    withdraw(early_decline);
    REQUIRE(obs_mods->find(obs_mods, "earlydecline", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_DECLINED));
    // Withdrawing a started mod changes its state to STOPPED; a declined one keeps its decline reason.
    withdraw(gamma);
    REQUIRE(obs_mods->find(obs_mods, "gamma", &info) == 1);
    CHECK_EQ(info.state, static_cast<uint32_t>(EMBLEMWEAVE_MOD_STATE_STOPPED));
    withdraw(alpha);
    withdraw(beta);
    withdraw(delta);
    withdraw(eps);
    withdraw(clash1);
    withdraw(clash2);
    withdraw(cyc1);
    withdraw(cyc2);
    withdraw(self);
    withdraw(observer);
    reset_for_tests();
}

NXTEST(mods_implicit_ids_do_not_decline_legacy_mods) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* legacy1 = add_test_owner("Folder/A.so", "/tmp/nxrt-legacy-same");
    const NxModApi* legacy2 = add_test_owner("Folder/B.so", "/tmp/other/nxrt-legacy-same");
    const NxModApi* needs = add_test_owner("Needs/Needs.so", "/tmp/nxrt-legacy-needs");
    REQUIRE(legacy1 && legacy2 && needs);
    CHECK_EQ(identity_for(legacy1), std::string("nxrt-legacy-same"));
    CHECK_EQ(identity_for(legacy2), std::string("nxrt-legacy-same"));
    const auto* needs_mods = mods_of(needs);
    REQUIRE(needs_mods);
    REQUIRE(needs_mods->declare(needs_mods, "needs.legacy", 1) == 1);
    REQUIRE(needs_mods->require(needs_mods, "nxrt-legacy-same", 1, 0) == 1);
    const auto resolved = resolve_dependencies();
    CHECK_EQ(resolved.order.size(), 2u);
    CHECK_EQ(resolved.declined.size(), 1u);
    CHECK(resolved.declined[0].first == needs);
    CHECK(reason_for(needs).find("not available") != std::string::npos);
    CHECK(std::find(resolved.order.begin(), resolved.order.end(), legacy1) != resolved.order.end());
    CHECK(std::find(resolved.order.begin(), resolved.order.end(), legacy2) != resolved.order.end());
    withdraw(legacy1);
    withdraw(legacy2);
    withdraw(needs);
    reset_for_tests();
}

NXTEST(mods_provider_init_failure_blocks_dependents) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* provider = add_test_owner("P/P.so", "/tmp/nxrt-dep-provider");
    const NxModApi* dependent = add_test_owner("D/D.so", "/tmp/nxrt-dep-dependent");
    REQUIRE(provider && dependent);
    const auto* pmods = mods_of(provider);
    const auto* dmods = mods_of(dependent);
    REQUIRE(pmods && dmods);
    REQUIRE(pmods->declare(pmods, "dep.provider", 1) == 1);
    REQUIRE(dmods->declare(dmods, "dep.dependent", 1) == 1);
    REQUIRE(dmods->require(dmods, "dep.provider", 1, 0) == 1);
    REQUIRE(dmods->require(dmods, "dep.optional", 1, EMBLEMWEAVE_DEP_OPTIONAL) == 1);
    const auto resolved = resolve_dependencies();
    REQUIRE(resolved.order.size() == 2u);
    REQUIRE(resolved.order[0] == provider);
    REQUIRE(resolved.order[1] == dependent);
    CHECK_EQ(resolved.declined.size(), 0u);
    std::string why;
    mark_early(provider, 0);
    mark_early(dependent, 0);
    mark_started(provider, 0);
    CHECK(deps_ready(dependent, &why));
    mark_started(provider, 5);
    CHECK(!deps_ready(dependent, &why));
    CHECK(why.find("provider did not start") != std::string::npos);
    withdraw(provider);
    withdraw(dependent);
    reset_for_tests();
}

NXTEST(services_versioning_stale_handles_and_events) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* provider = add_test_owner("Provider/Provider.so", "/tmp/nxrt-modext-provider");
    const NxModApi* consumer = add_test_owner("Consumer/Consumer.so", "/tmp/nxrt-modext-consumer");
    const NxModApi* other = add_test_owner("Other/Other.so", "/tmp/nxrt-modext-other");
    auto* pmods = mods_of(provider);
    REQUIRE(pmods);
    REQUIRE(pmods->declare(pmods, "provider", 1) == 1);
    const auto* pev = events_of(provider);
    const auto* cev = events_of(consumer);
    const auto* psv = services_of(provider);
    const auto* csv = services_of(consumer);
    const auto* osv = services_of(other);
    REQUIRE(pev && cev && psv && csv && osv);
    ServiceEvents service_events;
    const uint32_t sub_pub = cev->subscribe(cev, EMBLEMWEAVE_EVENT_SERVICE_PUBLISHED, 0, nullptr, nullptr, &on_service_published, &service_events);
    const uint32_t sub_with = cev->subscribe(cev, EMBLEMWEAVE_EVENT_SERVICE_WITHDRAWN, 0, nullptr, nullptr, &on_service_withdrawn, &service_events);
    REQUIRE(sub_pub && sub_with);

    CHECK_EQ(psv->publish(psv, "Bad Name", &g_service_v2), 0u);
    CHECK_EQ(psv->publish(psv, "provider.math", nullptr), 0u);
    CHECK_EQ(psv->publish(psv, "provider.short", g_bad_table_short), 0u);
    CHECK_EQ(psv->publish(psv, "provider.badver", g_bad_table_version), 0u);
    REQUIRE(psv->publish(psv, "provider.math", &g_service_v2) == 1u);
    CHECK_EQ(psv->publish(psv, "provider.math", &g_service_v2), 0u);   // active duplicate from same provider
    CHECK_EQ(csv->publish(csv, "provider.math", &g_service_v2), 0u);   // active duplicate from another mod
    CHECK_EQ(psv->count(psv), 1u);
    CHECK_EQ(service_events.published.size(), 1u);
    CHECK_EQ(service_events.published[0], std::string("provider.math|provider"));
    CHECK_EQ(service_events.last_pub_version, 2u);

    EmblemWeaveServiceInfo info{};
    info.size = sizeof(info);
    info.version = 1;
    REQUIRE(csv->info(csv, 0, &info) == 1);
    CHECK_EQ(std::string(info.name), std::string("provider.math"));
    CHECK_EQ(std::string(info.provider), std::string("provider"));
    CHECK_EQ(info.service_version, 2u);
    info.size = 8;
    CHECK_EQ(csv->info(csv, 0, &info), 0);
    CHECK_EQ(csv->available(csv, "provider.math", 1), 1);
    CHECK_EQ(csv->available(csv, "provider.math", 2), 1);
    CHECK_EQ(csv->available(csv, "provider.math", 3), 0);
    CHECK_EQ(csv->available(csv, "provider.none", 0), 0);

    // Version negotiation: 0 any; older request answered by newer append-only table; newer request refused.
    const uint64_t h_any = csv->acquire(csv, "provider.math", 0);
    const uint64_t h_v1 = csv->acquire(csv, "provider.math", 1);
    const uint64_t h_v2 = csv->acquire(csv, "provider.math", 2);
    REQUIRE(h_any && h_v1 && h_v2);
    CHECK_EQ(csv->table(csv, h_any), static_cast<const void*>(&g_service_v2));
    CHECK_EQ(csv->table(csv, h_v1), static_cast<const void*>(&g_service_v2));
    CHECK_EQ(csv->table(csv, h_v2), static_cast<const void*>(&g_service_v2));
    CHECK_EQ(csv->acquire(csv, "provider.math", 3), 0u);
    CHECK_EQ(csv->acquire(csv, "provider.none", 0), 0u);
    CHECK_EQ(csv->acquire(csv, "Bad Name", 0), 0u);
    // Handles are owner-bound.
    CHECK_EQ(osv->table(osv, h_v1), nullptr);
    CHECK_EQ(osv->release(osv, h_v1), 0);
    CHECK_EQ(csv->table(csv, h_v1), static_cast<const void*>(&g_service_v2));
    CHECK_EQ(csv->release(csv, h_v1), 1);
    CHECK_EQ(csv->table(csv, h_v1), nullptr);
    CHECK_EQ(csv->release(csv, h_v1), 0);
    // A non-owner cannot withdraw another mod's service.
    CHECK_EQ(csv->withdraw(csv, "provider.math"), 0);
    CHECK_EQ(psv->count(psv), 1u);

    // Withdrawal invalidates every handle at once and publishes the event payload.
    CHECK_EQ(psv->withdraw(psv, "provider.math"), 1);
    CHECK_EQ(csv->table(csv, h_any), nullptr);
    CHECK_EQ(csv->table(csv, h_v2), nullptr);
    CHECK_EQ(psv->withdraw(psv, "provider.math"), 0);
    CHECK_EQ(csv->count(csv), 0u);
    CHECK_EQ(csv->available(csv, "provider.math", 0), 0);
    CHECK_EQ(service_events.withdrawn.size(), 1u);
    CHECK_EQ(service_events.withdrawn[0], std::string("provider.math|provider"));
    CHECK_EQ(service_events.last_with_version, 2u);

    // Republishing the name is allowed after withdrawal; old handles stay stale, new ones answer the new table.
    REQUIRE(psv->publish(psv, "provider.math", &g_service_v3) == 1u);
    CHECK_EQ(csv->table(csv, h_any), nullptr);
    const uint64_t h_v3 = csv->acquire(csv, "provider.math", 3);
    REQUIRE(h_v3 != 0);
    CHECK_EQ(csv->table(csv, h_v3), static_cast<const void*>(&g_service_v3));
    CHECK_EQ(csv->acquire(csv, "provider.math", 4), 0u);
    CHECK_EQ(service_events.published.size(), 2u);
    CHECK_EQ(service_events.last_pub_version, 3u);
    // Provider shutdown withdraws its services, invalidates handles, emits once, and disables its tables.
    withdraw(provider);
    CHECK_EQ(csv->table(csv, h_v3), nullptr);
    CHECK_EQ(csv->count(csv), 0u);
    CHECK_EQ(service_events.withdrawn.size(), 2u);
    CHECK_EQ(service_events.last_with_version, 3u);
    CHECK_EQ(psv->publish(psv, "provider.after", &g_service_v3), 0u);
    CHECK_EQ(psv->withdraw(psv, "provider.math"), 0);
    // An acquiring mod's shutdown releases its handles; the provider remains usable.
    const NxModApi* provider2 = add_test_owner("ProviderTwo/ProviderTwo.so", "/tmp/nxrt-modext-provider2");
    auto* p2mods = mods_of(provider2);
    const auto* p2sv = services_of(provider2);
    REQUIRE(p2mods && p2sv);
    REQUIRE(p2mods->declare(p2mods, "providertwo", 1) == 1);
    REQUIRE(p2sv->publish(p2sv, "providertwo.api", &g_service_v2) == 1u);
    const uint64_t h2 = csv->acquire(csv, "providertwo.api", 1);
    REQUIRE(h2 != 0);
    withdraw(consumer);
    CHECK_EQ(p2sv->count(p2sv), 1u);
    withdraw(provider2);
    withdraw(other);
    reset_for_tests();
}

NXTEST(storage_schema_crc_backup_recovery_and_isolation) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    TempDir root("storage");
    const std::string dir_a = root.sub("ModA");
    const std::string dir_b = root.sub("ModB");
    const NxModApi* a = add_test_owner("ModA/ModA.so", dir_a.c_str());
    const NxModApi* b = add_test_owner("ModB/ModB.so", dir_b.c_str());
    const auto* sa = storage_of(a);
    const auto* sb = storage_of(b);
    REQUIRE(sa && sb);

    // Invalid keys and sizes are rejected before touching the file system.
    for (const char* bad : {"", "../escape", "Upper", ".dot", "a/b", "has space", "-lead"}) {
        CHECK_EQ(sa->write(sa, bad, 1, "x", 1), EMBLEMWEAVE_STORAGE_ERR_ARGUMENT);
    }
    const std::string too_long(64, 'a');
    CHECK_EQ(sa->write(sa, too_long.c_str(), 1, "x", 1), EMBLEMWEAVE_STORAGE_ERR_ARGUMENT);
    CHECK_EQ(sa->write(sa, "ok", 1, nullptr, 1), EMBLEMWEAVE_STORAGE_ERR_ARGUMENT);
    CHECK_EQ(sa->write(sa, "ok", 1, nullptr, EMBLEMWEAVE_STORAGE_MAX_PAYLOAD + 1), EMBLEMWEAVE_STORAGE_ERR_TOO_LARGE);
    uint32_t schema = 0, size = 0;
    CHECK_EQ(sa->read(sa, "missing", &schema, nullptr, 0, &size), static_cast<int>(EMBLEMWEAVE_STORAGE_NOT_FOUND));
    CHECK_EQ(sa->exists(sa, "missing"), 0);
    CHECK_EQ(sa->remove(sa, "missing"), 0);
    CHECK_EQ(sa->recover(sa, "missing"), 0);
    EmblemWeaveStorageInfo sinfo{};
    sinfo.size = sizeof(sinfo);
    sinfo.version = 1;
    CHECK_EQ(sa->info(sa, "missing", &sinfo), static_cast<int>(EMBLEMWEAVE_STORAGE_NOT_FOUND));

    // First write and read paths: metadata query, buffer-too-small, full read, info.
    const char hello[] = "hello";
    CHECK_EQ(sa->write(sa, "settings", 1, hello, 5), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(sa->exists(sa, "settings"), 1);
    schema = 0;
    size = 0;
    CHECK_EQ(sa->read(sa, "settings", &schema, nullptr, 0, &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 1u);
    CHECK_EQ(size, 5u);
    char small[3] = {};
    schema = 0;
    size = 0;
    CHECK_EQ(sa->read(sa, "settings", &schema, small, sizeof(small), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_ERR_BUFFER));
    CHECK_EQ(schema, 1u);
    CHECK_EQ(size, 5u);
    char buf[16] = {};
    CHECK_EQ(sa->read(sa, "settings", &schema, buf, sizeof(buf), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(std::string(buf, 5), std::string("hello"));
    REQUIRE(sa->info(sa, "settings", &sinfo) == 1);
    CHECK_EQ(sinfo.schema_version, 1u);
    CHECK_EQ(sinfo.payload_size, 5u);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_MAIN_EXISTS) != 0);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_MAIN_VALID) != 0);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_BACKUP_EXISTS) == 0);
    const std::filesystem::path store_a = std::filesystem::path(dir_a) / ".emblemweave-storage";
    const std::filesystem::path file_a = store_a / "k_settings.dat";
    const std::filesystem::path bak_a = store_a / "k_settings.bak";
    REQUIRE(std::filesystem::is_regular_file(file_a));
    {
        const std::string raw = read_text(file_a);
        REQUIRE(raw.size() == 20 + 5);
        CHECK_EQ(raw.substr(0, 4), std::string("EWST"));
    }

    // Second write updates the backup with the previous valid record and replaces main atomically.
    const unsigned char binary[] = {0, 1, 2, 255};
    CHECK_EQ(sa->write(sa, "settings", 2, binary, sizeof(binary)), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    REQUIRE(sa->info(sa, "settings", &sinfo) == 1);
    CHECK_EQ(sinfo.schema_version, 2u);
    CHECK_EQ(sinfo.payload_size, 4u);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_BACKUP_VALID) != 0);
    unsigned char got[4] = {};
    CHECK_EQ(sa->read(sa, "settings", &schema, got, sizeof(got), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 2u);
    CHECK_EQ(size, 4u);
    CHECK(std::memcmp(got, binary, 4) == 0);
    {
        const std::string old = read_text(bak_a);
        REQUIRE(old.size() == 20 + 5);
        CHECK_EQ(old.substr(0, 4), std::string("EWST"));
        CHECK_EQ(old.substr(20), std::string("hello"));
        // App-level migration: read the old schema, translate in memory, write the new schema (done above).
    }
    // A stale temporary file does not block the next atomic write and is cleaned up.
    {
        std::ofstream tmp(store_a / "k_settings.dat.tmp", std::ios::binary);
        tmp << "leftover";
    }
    CHECK_EQ(sa->write(sa, "settings", 2, binary, sizeof(binary)), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK(!std::filesystem::exists(store_a / "k_settings.dat.tmp"));

    // Corrupt main: CRC check detects it; backup still describes the previous valid record; recover promotes it.
    {
        std::fstream f(file_a, std::ios::binary | std::ios::in | std::ios::out);
        f.seekp(-1, std::ios::end);
        const char bad = 0x7f;
        f.write(&bad, 1);
    }
    CHECK_EQ(sa->read(sa, "settings", &schema, buf, sizeof(buf), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_ERR_CORRUPT));
    REQUIRE(sa->info(sa, "settings", &sinfo) == 1);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_MAIN_EXISTS) != 0);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_MAIN_VALID) == 0);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_BACKUP_VALID) != 0);
    CHECK_EQ(sinfo.schema_version, 2u);   // backup was updated by the third write
    CHECK_EQ(sa->recover(sa, "settings"), 1);
    CHECK_EQ(sa->recover(sa, "settings"), 0);
    char recovered[16] = {};
    CHECK_EQ(sa->read(sa, "settings", &schema, recovered, sizeof(recovered), &size),
             static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 2u);
    CHECK(std::memcmp(recovered, binary, 4) == 0);

    // Truncated main is corrupt too. With no valid backup, recover reports corrupt.
    {
        std::ofstream f(file_a, std::ios::binary | std::ios::trunc);
        f << "EWSTshort";
        std::ofstream b(bak_a, std::ios::binary | std::ios::trunc);
        b << "bad backup";
    }
    CHECK_EQ(sa->read(sa, "settings", nullptr, nullptr, 0, &size), static_cast<int>(EMBLEMWEAVE_STORAGE_ERR_CORRUPT));
    CHECK_EQ(sa->recover(sa, "settings"), static_cast<int>(EMBLEMWEAVE_STORAGE_ERR_CORRUPT));
    REQUIRE(sa->info(sa, "settings", &sinfo) == 1);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_MAIN_VALID) == 0);
    CHECK((sinfo.flags & EMBLEMWEAVE_STORAGE_INFO_BACKUP_VALID) == 0);
    // A new write after corruption succeeds and leaves a valid main again (the corrupt backup is not propagated).
    CHECK_EQ(sa->write(sa, "settings", 3, hello, 5), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(sa->read(sa, "settings", &schema, buf, sizeof(buf), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 3u);

    // Per-mod isolation: the same key in B is independent and cannot see A's record.
    CHECK_EQ(sb->read(sb, "settings", &schema, buf, sizeof(buf), &size),
             static_cast<int>(EMBLEMWEAVE_STORAGE_NOT_FOUND));
    CHECK_EQ(sb->write(sb, "settings", 9, "other", 5), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(sa->read(sa, "settings", &schema, buf, sizeof(buf), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 3u);
    CHECK_EQ(std::string(buf, 5), std::string("hello"));

    // Zero-size payloads, removal, and stale calls after shutdown.
    CHECK_EQ(sa->write(sa, "empty", 7, nullptr, 0), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(sa->read(sa, "empty", &schema, nullptr, 0, &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    CHECK_EQ(schema, 7u);
    CHECK_EQ(size, 0u);
    CHECK_EQ(sa->remove(sa, "empty"), 1);
    CHECK_EQ(sa->exists(sa, "empty"), 0);
    CHECK_EQ(sa->remove(sa, "empty"), 0);
    withdraw(a);
    CHECK_EQ(sa->write(sa, "settings", 1, "x", 1), EMBLEMWEAVE_STORAGE_ERR_STALE);
    CHECK_EQ(sb->read(sb, "settings", &schema, buf, sizeof(buf), &size), static_cast<int>(EMBLEMWEAVE_STORAGE_OK));
    withdraw(b);
    reset_for_tests();
}

NXTEST(real_loader_dependency_order_events_and_cleanup) {
#if defined(NXRT_TEST_EMBLEMWEAVE_MOD_PATH)
    using namespace nxrt::services::modext;
    namespace fs = std::filesystem;
    std::error_code ec;
    TempDir root("loader");
    const fs::path mods_dir = root.path / "mods";
    const fs::path fixture(std::string(NXRT_TEST_EMBLEMWEAVE_MOD_PATH));
#ifdef _WIN32
    constexpr const char* kExt = "dll";
#else
    constexpr const char* kExt = "so";
#endif
    auto place = [&](const char* folder, const char* file) {
        const fs::path exefs = mods_dir / folder / "exefs";
        fs::create_directories(exefs, ec);
        REQUIRE(!ec);
        fs::copy_file(fixture, exefs / (std::string(file) + "." + kExt), fs::copy_options::overwrite_existing, ec);
        REQUIRE(!ec);
    };
    place("A_Consumer", "Consumer");
    place("B_Provider", "Provider");
    place("C_Missing", "Missing");
    place("D_Broken", "Broken");
    place("E_Dependent", "Dependent");
    const fs::path log = root.path / "weavecore.log";
    const fs::path trace = root.path / "trace.txt";
    nxrt::LogOptions lo;
    const std::string log_text = log.string();
    lo.path = log_text.c_str();
    lo.to_stderr = false;
    nxrt::log_init(lo);
    set_env("NXRT_TEST_EXT_TRACE", trace.string());
    const std::string saved_mods = nxrt::config_get_str("fs", "mods", "mods");
    nxrt::config_set("fs", "mods", mods_dir.string().c_str());
    nxrt::hooks_clear();
    nxrt::services::modapi::reset_loader_for_tests();
    nxrt::services::modapi::clear_notices_for_tests();

    constexpr uint64_t kBase = 0x7100000000ull;
    constexpr uint64_t kFrameUpdate = 0x200ull;
    nxrt::services::modapi::load_dll_mods(kBase, kFrameUpdate);
    // Dependency resolution happens at load: the consumer and missing mod are known, the provider is not started.
    auto lines = read_lines(trace);
    CHECK(lines == (std::vector<std::string>{"consumer:early", "provider:early", "missing:early", "broken:early",
                                              "dependent:early"}));
    const fs::path report_path = nxrt::services::modapi::mods_report_path();
    {
        const std::string loaded = read_text(report_path);
        CHECK(loaded.find("\"phase\":\"loaded\"") != std::string::npos);
        CHECK(loaded.find("\"folder\":\"C_Missing\"") != std::string::npos);
        CHECK(loaded.find("\"status\":\"declined-at-load\"") != std::string::npos);
        CHECK(loaded.find("\"declined_reason\":\"requires fixture.absent") != std::string::npos);
        CHECK(loaded.find("\"folder\":\"A_Consumer\"") != std::string::npos);
        CHECK(loaded.find("\"status\":\"waiting\"") != std::string::npos);
        CHECK(loaded.find("\"folder\":\"D_Broken\"") != std::string::npos);
        CHECK(loaded.find("\"folder\":\"E_Dependent\"") != std::string::npos);
    }
    // First frame boundary starts the mods through the real entry hook. The consumer loads first by folder name
    // but starts after the provider because of its requirement. D_Broken fails init, so E_Dependent never starts.
    ::Ctx ctx{};
    CHECK_EQ(nx_hook_entry(&ctx, kBase + kFrameUpdate), 0);
    lines = read_lines(trace);
    REQUIRE(lines.size() == 11u);
    CHECK_EQ(lines[5], std::string("provider:init"));
    CHECK_EQ(lines[6], std::string("consumer:init"));
    CHECK_EQ(lines[7], std::string("broken:init"));
    CHECK_EQ(lines[8], std::string("provider:ready:2"));
    CHECK_EQ(lines[9], std::string("consumer:ready:2"));
    CHECK_EQ(lines[10], std::string("consumer:service:ok"));
    CHECK(std::count(lines.begin(), lines.end(), std::string("dependent:init")) == 0);
    // Storage created per mod under its own folder, with the EWST record header.
    for (const char* pair : {"A_Consumer/.emblemweave-storage/k_consumer-state.dat",
                              "B_Provider/.emblemweave-storage/k_provider-state.dat"}) {
        const fs::path p = mods_dir / pair;
        CHECK(fs::is_regular_file(p));
        CHECK_EQ(read_text(p).substr(0, 4), std::string("EWST"));
    }
    {
        const std::string started = read_text(report_path);
        CHECK(started.find("\"phase\":\"started\"") != std::string::npos);
        CHECK(started.find("\"dll\":\"A_Consumer/Consumer." + std::string(kExt) + "\",\"status\":\"started\"") != std::string::npos);
        CHECK(started.find("\"dll\":\"B_Provider/Provider." + std::string(kExt) + "\",\"status\":\"started\"") != std::string::npos);
        CHECK(started.find("\"folder\":\"D_Broken\",\"dll\":\"D_Broken/Broken." + std::string(kExt) +
                           "\",\"status\":\"declined\"") != std::string::npos);
        CHECK(started.find("\"init\":9") != std::string::npos);
        // E_Dependent passed load-time resolution and was stopped at the first frame boundary when D_Broken's nxmod_init
        // failed: declined, not declined-at-load, with the provider's own cause in the reason.
        CHECK(started.find("\"folder\":\"E_Dependent\",\"dll\":\"E_Dependent/Dependent." + std::string(kExt) +
                           "\",\"status\":\"declined\"") != std::string::npos);
        CHECK(started.find("\"init\":null,\"state\":\"declined\"") != std::string::npos);
        CHECK(started.find("provider did not start: nxmod_init returned 9") != std::string::npos);
        CHECK(started.find("\"folder\":\"E_Dependent\",\"dll\":\"E_Dependent/Dependent." + std::string(kExt) +
                           "\",\"status\":\"declined-at-load\"") == std::string::npos);
    }
    // A second frame boundary does not call nxmod_init again.
    CHECK_EQ(nx_hook_entry(&ctx, kBase + kFrameUpdate), 0);
    lines = read_lines(trace);
    CHECK(std::count(lines.begin(), lines.end(), std::string("provider:init")) == 1);
    CHECK(std::count(lines.begin(), lines.end(), std::string("consumer:init")) == 1);
    CHECK(std::count(lines.begin(), lines.end(), std::string("dependent:init")) == 0);

    // Shutdown: game.shutdown reaches every active mod before nxmod_shutdown; exports run in reverse init order.
    nxrt::services::modapi::shutdown_dll_mods();
    lines = read_lines(trace);
    const auto find_line = [&](const std::string& s) {
        return std::find(lines.begin(), lines.end(), s);
    };
    const auto provider_shutdown = find_line("provider:shutdown:2");
    const auto consumer_shutdown = find_line("consumer:shutdown:2");
    const auto consumer_export = find_line("consumer:nxmod_shutdown");
    const auto provider_export = find_line("provider:nxmod_shutdown");
    REQUIRE(provider_shutdown != lines.end());
    REQUIRE(consumer_shutdown != lines.end());
    REQUIRE(consumer_export != lines.end());
    REQUIRE(provider_export != lines.end());
    CHECK(provider_shutdown < consumer_shutdown);
    CHECK(consumer_shutdown < consumer_export);
    CHECK(consumer_export < provider_export);
    CHECK(std::count(lines.begin(), lines.end(), std::string("dependent:nxmod_shutdown")) == 0);
    // A second stop is idempotent and does not repeat callbacks or exports.
    const size_t before = lines.size();
    nxrt::services::modapi::shutdown_dll_mods();
    lines = read_lines(trace);
    CHECK_EQ(lines.size(), before);
    {
        const std::string stopped = read_text(report_path);
        CHECK(stopped.find("declined_reason") != std::string::npos);
    }
    nxrt::config_set("fs", "mods", saved_mods.c_str());
    clear_env("NXRT_TEST_EXT_TRACE");
    nxrt::log_shutdown();
    nxrt::services::modapi::reset_loader_for_tests();
    nxrt::services::modapi::clear_notices_for_tests();
    nxrt::hooks_clear();
    reset_for_tests();
#else
    nxtest::skip("NXRT_TEST_EMBLEMWEAVE_MOD_PATH is not defined");
#endif
}

NXTEST(repeated_event_listener_exceptions_are_disabled_and_isolated) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* a = add_test_owner("A/A.so", "/tmp/nxrt-event-throw-a");
    const NxModApi* b = add_test_owner("B/B.so", "/tmp/nxrt-event-throw-b");
    const auto* ev = events_of(a);
    const auto* eb = events_of(b);
    REQUIRE(ev && eb);
    const uint32_t type = ev->register_type(ev, "test.throwing", 0);
    REQUIRE(type != 0);
    g_throw_filter_calls = g_throw_handler_calls = g_after_throw_calls = 0;
    const uint32_t filter_sub = eb->subscribe(eb, type, 0, &throwing_filter, nullptr, &after_throw_handler, nullptr);
    const uint32_t handler_sub = eb->subscribe(eb, type, 1, nullptr, nullptr, &throwing_handler, nullptr);
    const uint32_t after_sub = eb->subscribe(eb, type, 0, nullptr, nullptr, &after_throw_handler, nullptr);
    REQUIRE(filter_sub && handler_sub && after_sub);
    for (int i = 0; i < 5; ++i) CHECK_EQ(ev->emit(ev, type, nullptr, 0), 1);
    CHECK_EQ(g_throw_filter_calls, 3);      // disabled after 3 failures
    CHECK_EQ(g_throw_handler_calls, 3);
    CHECK_EQ(g_after_throw_calls, 5);       // the other listener still received every event
    CHECK_EQ(callback_errors_for(b), 6);
    CHECK_EQ(ev->emit(ev, type, nullptr, 0), 1);
    CHECK_EQ(g_throw_filter_calls, 3);
    CHECK_EQ(g_throw_handler_calls, 3);
    CHECK_EQ(g_after_throw_calls, 6);
    withdraw(a);
    withdraw(b);
    reset_for_tests();
}

NXTEST(event_dispatch_is_measured) {
    using namespace nxrt::services::modext;
    reset_for_tests();
    const NxModApi* owner = add_test_owner("A/A.so", "/tmp/nxrt-modext-bench");
    const NxModApi* listener = add_test_owner("B/B.so", "/tmp/nxrt-modext-bench-b");
    const auto* ev = events_of(owner);
    const auto* listen = events_of(listener);
    REQUIRE(ev && listen);
    const uint32_t type = ev->register_type(ev, "test.bench", 0);
    REQUIRE(type != 0);
    std::atomic<uint64_t> calls{0};
    const uint32_t sub = listen->subscribe(listen, type, 0, nullptr, nullptr, &atomic_handler, &calls);
    REQUIRE(sub != 0);
    constexpr int kCount = 100000;
    const auto start = std::chrono::steady_clock::now();
    for (int i = 0; i < kCount; ++i) ev->emit(ev, type, nullptr, 0);
    const auto end = std::chrono::steady_clock::now();
    const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(end - start).count();
    CHECK_EQ(calls.load(), static_cast<uint64_t>(kCount));
    std::printf("    benchmark: %d emits with one listener in %.2f ms (%.0f ns/emit)\n", kCount,
                static_cast<double>(ns) / 1e6, static_cast<double>(ns) / kCount);
    CHECK_EQ(listen->unsubscribe(listen, sub), 1);
    // Measure the no-listener path too.
    const uint32_t quiet = ev->register_type(ev, "test.bench.quiet", 0);
    REQUIRE(quiet != 0);
    const auto qstart = std::chrono::steady_clock::now();
    for (int i = 0; i < kCount; ++i) ev->emit(ev, quiet, nullptr, 0);
    const auto qend = std::chrono::steady_clock::now();
    const auto qns = std::chrono::duration_cast<std::chrono::nanoseconds>(qend - qstart).count();
    std::printf("    benchmark: %d emits with no listener in %.2f ms (%.0f ns/emit)\n", kCount,
                static_cast<double>(qns) / 1e6, static_cast<double>(qns) / kCount);
    // Measure the handle lookup path (the check every service call makes) on one acquired handle.
    const auto* sv = services_of(owner);
    const auto* sva = services_of(listener);
    REQUIRE(sv && sva);
    REQUIRE(sv->publish(sv, "test.bench.service", &g_service_v2) == 1u);
    const uint64_t handle = sva->acquire(sva, "test.bench.service", 1);
    REQUIRE(handle != 0);
    const auto sstart = std::chrono::steady_clock::now();
    const void* looked = nullptr;
    for (int i = 0; i < kCount; ++i) looked = sva->table(sva, handle);
    const auto send = std::chrono::steady_clock::now();
    const auto sns = std::chrono::duration_cast<std::chrono::nanoseconds>(send - sstart).count();
    CHECK(looked == static_cast<const void*>(&g_service_v2));
    std::printf("    benchmark: %d service handle lookups in %.2f ms (%.0f ns/lookup)\n", kCount,
                static_cast<double>(sns) / 1e6, static_cast<double>(sns) / kCount);
    withdraw(owner);
    withdraw(listener);
    reset_for_tests();
}
