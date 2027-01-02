// SPDX-License-Identifier: GPL-3.0-or-later
// A native code-mod fixture for the EmblemWeave extension interfaces. One library is copied into three mod folders:
//   A_Consumer: declares fixture.consumer, requires fixture.provider >= 2 and an absent optional provider; uses the
//               provider's service, storage, mod discovery, host events and a custom event in nxmod_init.
//   B_Provider: declares fixture.provider v2 and publishes fixture.provider.api in nxmod_init. It loads after the
//               consumer by folder name, so the host must start it first because of the consumer's requirement.
//   C_Missing:  requires an absent provider and is declined by dependency resolution before nxmod_init.
//   D_Broken:   declares fixture.broken, then returns nonzero from nxmod_init.
//   E_Dependent: requires fixture.broken and must be declined before its own nxmod_init because D_Broken failed.
// Trace lines go to NXRT_TEST_EXT_TRACE (one per line) so the host test can assert load, start, event and shutdown order.
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>

#include "nxrt/mod_api.h"
#include "nxrt/mod_emblemweave.h"

#if defined(_WIN32)
#define EW_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define EW_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace {

constexpr int kProvider = 0;
constexpr int kConsumer = 1;
constexpr int kMissing = 2;
constexpr int kBroken = 3;
constexpr int kDependent = 4;
constexpr uint32_t kServiceSecret = 0x5EC0DEu;

struct ProviderService {
    uint32_t size;
    uint32_t version;
    uint32_t secret;
};

struct ModCtx {
    const NxModApi* api = nullptr;
    const EmblemWeaveEvents* events = nullptr;
    const EmblemWeaveMods* mods = nullptr;
    const EmblemWeaveServices* services = nullptr;
    const EmblemWeaveStorage* storage = nullptr;
    uint64_t service_handle = 0;
    int role = kProvider;
    int failures = 0;
    int ping_calls = 0;
    int ping_ok = 0;
    uint32_t ping_type = 0;
};

ModCtx g_ctx;

void trace(const std::string& line) {
    const char* path = std::getenv("NXRT_TEST_EXT_TRACE");
    if (!path || !*path) return;
    std::ofstream out(path, std::ios::binary | std::ios::app);
    if (out) out << line << '\n';
}

std::string folder_leaf(std::string dir) {
    while (!dir.empty() && (dir.back() == '/' || dir.back() == '\\')) dir.pop_back();
    const std::size_t slash = dir.find_last_of("/\\");
    if (slash != std::string::npos) dir = dir.substr(slash + 1);
    return dir;
}

int role_for(const std::string& dir) {
    const std::string leaf = folder_leaf(dir);
    if (leaf.find("Provider") != std::string::npos) return kProvider;
    if (leaf.find("Consumer") != std::string::npos) return kConsumer;
    if (leaf.find("Broken") != std::string::npos) return kBroken;
    if (leaf.find("Dependent") != std::string::npos) return kDependent;
    return kMissing;
}

const char* role_name(int role) {
    if (role == kProvider) return "provider";
    if (role == kConsumer) return "consumer";
    if (role == kBroken) return "broken";
    if (role == kDependent) return "dependent";
    return "missing";
}

template <typename T>
const T* get_table(const NxModApi* api, const char* name) {
    if (!api || api->version < 6 || !api->size || !api->get_interface) return nullptr;
    if (api->size < offsetof(NxModApi, get_interface) + sizeof(api->get_interface)) return nullptr;
    const void* raw = api->get_interface(api, name, 1);
    if (!raw) return nullptr;
    const auto* table = static_cast<const T*>(raw);
    if (table->size < sizeof(T) || table->version != 1) return nullptr;
    return table;
}

void on_ready(EmblemWeaveEventView* event, void* user) {
    auto* ctx = static_cast<ModCtx*>(user);
    if (!ctx || !event || event->size < sizeof(EmblemWeaveEventView) || event->version != 1 ||
        event->type != EMBLEMWEAVE_EVENT_GAME_READY || event->cancelled != 0) {
        if (ctx) ++ctx->failures;
        return;
    }
    uint32_t count = 0;
    if (!event->payload || event->payload_size < sizeof(EmblemWeaveGameEvent)) {
        ++ctx->failures;
        return;
    }
    const auto* payload = static_cast<const EmblemWeaveGameEvent*>(event->payload);
    if (payload->size < sizeof(EmblemWeaveGameEvent) || payload->version != 1) {
        ++ctx->failures;
        return;
    }
    count = payload->mod_count;
    trace(std::string(role_name(ctx->role)) + ":ready:" + std::to_string(count));
    if (ctx->role == kConsumer) {
        const void* table = ctx->services ? ctx->services->table(ctx->services, ctx->service_handle) : nullptr;
        if (table && static_cast<const ProviderService*>(table)->size == sizeof(ProviderService) &&
            static_cast<const ProviderService*>(table)->version == 1 &&
            static_cast<const ProviderService*>(table)->secret == kServiceSecret) {
            trace("consumer:service:ok");
        } else {
            ++ctx->failures;
        }
    }
}

void on_shutdown(EmblemWeaveEventView* event, void* user) {
    auto* ctx = static_cast<ModCtx*>(user);
    if (!ctx || !event || event->type != EMBLEMWEAVE_EVENT_GAME_SHUTDOWN) {
        if (ctx) ++ctx->failures;
        return;
    }
    const auto* payload = static_cast<const EmblemWeaveGameEvent*>(event->payload);
    if (!payload || event->payload_size < sizeof(EmblemWeaveGameEvent) || payload->version != 1) {
        ++ctx->failures;
        return;
    }
    trace(std::string(role_name(ctx->role)) + ":shutdown:" + std::to_string(payload->mod_count));
}

void on_ping(EmblemWeaveEventView* event, void* user) {
    auto* ctx = static_cast<ModCtx*>(user);
    if (!ctx || !event) return;
    ++ctx->ping_calls;
    if (event->type != ctx->ping_type || event->payload_size != sizeof(uint32_t) || !event->payload) return;
    uint32_t value = 0;
    std::memcpy(&value, event->payload, sizeof(value));
    if (value == 7) ctx->ping_ok = 1;
}

bool write_state(const EmblemWeaveStorage* storage, const char* key, uint32_t schema, const char* text) {
    if (!storage || !key) return false;
    const uint32_t size = static_cast<uint32_t>(std::strlen(text));
    if (storage->write(storage, key, schema, text, size) != EMBLEMWEAVE_STORAGE_OK) return false;
    char buf[64] = {};
    uint32_t read_schema = 0, read_size = 0;
    if (storage->read(storage, key, &read_schema, buf, sizeof(buf) - 1, &read_size) != EMBLEMWEAVE_STORAGE_OK)
        return false;
    return read_schema == schema && read_size == size && std::memcmp(buf, text, size) == 0;
}

}  // namespace

EW_MOD_EXPORT int nxmod_early(const NxModApi* api, const char* mod_dir) {
    g_ctx = ModCtx{};
    g_ctx.api = api;
    g_ctx.role = role_for(mod_dir ? mod_dir : "");
    trace(std::string(role_name(g_ctx.role)) + ":early");
    const auto* mods = get_table<EmblemWeaveMods>(api, EMBLEMWEAVE_MODS_NAME);
    const auto* events = get_table<EmblemWeaveEvents>(api, EMBLEMWEAVE_EVENTS_NAME);
    const auto* services = get_table<EmblemWeaveServices>(api, EMBLEMWEAVE_SERVICES_NAME);
    const auto* storage = get_table<EmblemWeaveStorage>(api, EMBLEMWEAVE_STORAGE_NAME);
    if (!mods || !events || !services || !storage) return 10 + g_ctx.role;
    g_ctx.mods = mods;
    g_ctx.events = events;
    g_ctx.services = services;
    g_ctx.storage = storage;
    if (g_ctx.role == kProvider) {
        if (!mods->declare(mods, "fixture.provider", 2)) return 20;
        if (!mods->require(mods, "fixture.optional", 1, EMBLEMWEAVE_DEP_OPTIONAL)) return 21;
    } else if (g_ctx.role == kConsumer) {
        if (!mods->declare(mods, "fixture.consumer", 1)) return 22;
        if (!mods->require(mods, "fixture.provider", 2, 0)) return 23;
        if (!mods->require(mods, "fixture.optional", 1, EMBLEMWEAVE_DEP_OPTIONAL)) return 24;
    } else if (g_ctx.role == kBroken) {
        if (!mods->declare(mods, "fixture.broken", 1)) return 27;
    } else if (g_ctx.role == kDependent) {
        if (!mods->declare(mods, "fixture.dependent", 1)) return 28;
        if (!mods->require(mods, "fixture.broken", 1, 0)) return 29;
    } else {
        if (!mods->declare(mods, "fixture.missing", 1)) return 25;
        if (!mods->require(mods, "fixture.absent", 1, 0)) return 26;
    }
    return 0;
}

EW_MOD_EXPORT int nxmod_init(const NxModApi* api, const char* mod_dir) {
    if (!api || !mod_dir || role_for(mod_dir) != g_ctx.role) return 30;
    const auto* mods = g_ctx.mods;
    const auto* events = g_ctx.events;
    const auto* services = g_ctx.services;
    const auto* storage = g_ctx.storage;
    if (!mods || !events || !services || !storage) return 31;
    trace(std::string(role_name(g_ctx.role)) + ":init");
    if (g_ctx.role == kBroken) return 9;   // provider fails init; its dependent must not start
    if (g_ctx.role == kDependent) return 60;   // must never be reached

    EmblemWeaveModInfo self{};
    self.size = sizeof(self);
    self.version = 1;
    if (!mods->find(mods, g_ctx.role == kProvider ? "fixture.provider" : "fixture.consumer", &self)) return 32;
    if (self.size != sizeof(self) || self.version != 1) return 33;
    if (self.declared_version != (g_ctx.role == kProvider ? 2u : 1u)) return 34;
    if ((self.flags & EMBLEMWEAVE_MOD_FLAG_DECLARED) == 0) return 35;

    if (g_ctx.role == kProvider) {
        if (self.state != EMBLEMWEAVE_MOD_STATE_LOADED) return 36;
        static const ProviderService service{sizeof(ProviderService), 1, kServiceSecret};
        if (!services->publish(services, "fixture.provider.api", &service)) return 37;
        if (services->count(services) != 1) return 38;
        EmblemWeaveServiceInfo info{};
        info.size = sizeof(info);
        info.version = 1;
        if (!services->info(services, 0, &info) || std::strcmp(info.provider, "fixture.provider") != 0) return 39;
        if (!write_state(storage, "provider-state", 1, "provider-1")) return 40;
    } else {
        if (self.state != EMBLEMWEAVE_MOD_STATE_LOADED) return 41;
        if ((self.flags & EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING) == 0) return 42;
        EmblemWeaveModInfo provider{};
        provider.size = sizeof(provider);
        provider.version = 1;
        if (!mods->find(mods, "fixture.provider", &provider)) return 43;
        if (provider.state != EMBLEMWEAVE_MOD_STATE_STARTED || provider.declared_version != 2) return 44;
        if (services->available(services, "fixture.provider.api", 1) != 1) return 45;
        if (services->available(services, "fixture.provider.api", 2) != 0) return 46;
        if (services->acquire(services, "fixture.provider.api", 2) != 0) return 47;
        g_ctx.service_handle = services->acquire(services, "fixture.provider.api", 1);
        if (!g_ctx.service_handle) return 48;
        const void* raw = services->table(services, g_ctx.service_handle);
        if (!raw || static_cast<const ProviderService*>(raw)->secret != kServiceSecret) return 49;
        if (!write_state(storage, "consumer-state", 2, "consumer-2")) return 50;
        // Storage is per mod: the provider's key is not visible in the consumer's namespace.
        char other[16] = {};
        uint32_t size = 0;
        if (storage->read(storage, "provider-state", nullptr, other, sizeof(other), &size) !=
            EMBLEMWEAVE_STORAGE_NOT_FOUND)
            return 51;
        const uint32_t type = events->register_type(events, "fixture.consumer.ping", EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE);
        if (!type) return 53;
        g_ctx.ping_type = type;
        const uint32_t sub = events->subscribe(events, type, 0, nullptr, nullptr, &on_ping, &g_ctx);
        if (!sub) return 54;
        const uint32_t value = 7;
        if (events->emit(events, type, &value, sizeof(value)) != 1) return 55;
        if (g_ctx.ping_calls != 1 || !g_ctx.ping_ok) return 56;
        if (!events->unsubscribe(events, sub)) return 57;
    }

    if (!events->subscribe(events, EMBLEMWEAVE_EVENT_GAME_READY, 0, nullptr, nullptr, &on_ready, &g_ctx)) return 58;
    if (!events->subscribe(events, EMBLEMWEAVE_EVENT_GAME_SHUTDOWN, 0, nullptr, nullptr, &on_shutdown, &g_ctx)) return 59;
    return 0;
}

EW_MOD_EXPORT void nxmod_shutdown(void) { trace(std::string(role_name(g_ctx.role)) + ":nxmod_shutdown"); }
