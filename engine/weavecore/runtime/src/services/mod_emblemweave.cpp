// SPDX-License-Identifier: GPL-3.0-or-later
// EmblemWeave-owned NxModApi 7 extension interfaces (include/nxrt/mod_emblemweave.h):
// emblemweave.events, emblemweave.mods, emblemweave.services and emblemweave.storage.
//
// All four tables are owner-bound: get_interface(api, name, 1) returns the copy embedded in the loaded library's
// Owner record, and every method takes that table as `self`. A table from another mod, an unknown table, or a table
// whose owner has shut down is rejected. The manager is process-lifetime (owners are never freed, like the mod loader's
// records); reset_for_tests() unbinds them without freeing so stale calls stay safe.
#include "mod_emblemweave_internal.h"

#include "nxrt/log.h"
#include "nxrt/mod_api.h"
#include "nxrt/mod_emblemweave.h"
#include "nxrt/mod_interfaces.h"
#include "nxrt/platform.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <memory>
#include <mutex>
#include <queue>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace nxrt::services::modext {
namespace {

constexpr const char* kTag = "mods";
constexpr uint32_t kMaxDeps = 16;
constexpr std::size_t kRecordHeader = 20;
constexpr uint32_t kRecordFormat = 1;

bool lower_alnum(char c) { return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'); }
bool id_char(char c) { return lower_alnum(c) || c == '.' || c == '_' || c == '-'; }

// Mod ids and storage keys: 1..63 bytes, lower-case, start with [a-z0-9], then [a-z0-9._-].
bool valid_id(const char* id) {
    if (!id) return false;
    const std::size_t n = std::strlen(id);
    if (n == 0 || n >= EMBLEMWEAVE_ID_CAP) return false;
    if (!lower_alnum(id[0])) return false;
    for (std::size_t i = 1; i < n; ++i)
        if (!id_char(id[i])) return false;
    return true;
}

std::string default_id_from_dir(const std::string& dir) {
    std::string leaf = dir;
    while (!leaf.empty() && (leaf.back() == '/' || leaf.back() == '\\')) leaf.pop_back();
    const std::size_t slash = leaf.find_last_of("/\\");
    if (slash != std::string::npos) leaf = leaf.substr(slash + 1);
    std::string out;
    for (char raw : leaf) {
        unsigned char c = static_cast<unsigned char>(raw);
        if (c >= 'A' && c <= 'Z') c = static_cast<unsigned char>(c - 'A' + 'a');
        const char ch = static_cast<char>(c);
        if (out.size() >= EMBLEMWEAVE_ID_CAP - 1) break;
        out.push_back(id_char(ch) ? ch : '-');
    }
    if (out.empty() || !lower_alnum(out[0])) out = "mod-" + out;
    if (out.size() >= EMBLEMWEAVE_ID_CAP) out.resize(EMBLEMWEAVE_ID_CAP - 1);
    return out;
}

void copy_text(char* dst, std::size_t cap, const std::string& src) {
    if (!dst || cap == 0) return;
    std::size_t n = src.size();
    if (n >= cap) {
        n = cap - 1;
        // Cut on a UTF-8 code point boundary, never inside a continuation byte.
        while (n > 0 && (static_cast<unsigned char>(src[n]) & 0xC0) == 0x80) --n;
    }
    std::memcpy(dst, src.data(), n);
    dst[n] = '\0';
}

template <typename T>
bool valid_out(const T* out) {
    return out && out->size >= sizeof(T) && out->version == 1;
}

struct Owner;

struct Dep {
    std::string id;
    uint32_t min_version = 0;
    bool optional = false;
    bool satisfied = false;
};

struct EventType {
    uint32_t id = 0;
    std::string name;
    Owner* owner = nullptr;
    std::string owner_id;
    uint32_t flags = 0;
    bool active = false;
};

struct Listener {
    uint32_t id = 0;
    uint32_t type = 0;
    int32_t priority = 0;
    uint64_t order = 0;
    EmblemWeaveEventFilterFn filter = nullptr;
    void* filter_user = nullptr;
    EmblemWeaveEventHandlerFn handler = nullptr;
    void* user = nullptr;
    Owner* owner = nullptr;
    std::atomic<bool> alive{true};
    int failures = 0;   // caught filter/handler exceptions; the listener is disabled at kMaxCallbackFailures
};

constexpr int kMaxCallbackFailures = 3;

struct Service {
    std::string name;
    uint32_t version = 0;
    const void* table = nullptr;
    Owner* owner = nullptr;
    std::atomic<bool> active{true};
};

struct Handle {
    Owner* holder = nullptr;
    std::weak_ptr<Service> service;
};

struct Owner {
    const NxModApi* api = nullptr;
    std::string name;
    std::string dir;
    std::string id;
    std::string reason;
    uint32_t version = 0;
    bool declared = false;
    bool active = true;
    bool cleaned = false;
    uint32_t state = EMBLEMWEAVE_MOD_STATE_LOADED;
    int32_t early_rc = -1;
    int32_t init_rc = -1;
    uint32_t flags = 0;
    std::vector<Dep> deps;
    bool identity_conflict = false;
    bool optional_missing = false;
    int event_failures = 0;      // caught event filter/handler exceptions for this mod's listeners

    EmblemWeaveEvents events{};
    EmblemWeaveMods mods{};
    EmblemWeaveServices services{};
    EmblemWeaveStorage storage{};
};

struct Manager {
    mutable std::mutex mu;
    std::vector<Owner*> owners;
    std::unordered_map<const NxModApi*, Owner*> by_api;
    std::unordered_map<const void*, Owner*> by_table;
    bool resolved = false;
    ResolveResult cached_resolve;

    // Events
    std::unordered_map<uint32_t, EventType> event_types;
    std::unordered_map<uint32_t, std::vector<std::shared_ptr<Listener>>> listeners;
    uint64_t next_listener_order = 1;
    uint32_t next_subscription = 1;
    uint32_t next_type = EMBLEMWEAVE_EVENT_CUSTOM_FIRST;
    uint64_t event_sequence = 0;

    // Services
    std::vector<std::shared_ptr<Service>> services;
    std::unordered_map<uint64_t, Handle> handles;
    uint64_t next_handle = 1;

    std::mutex storage_mu;
};

void add_host_types(Manager& m) {
    auto add = [&m](uint32_t id, const char* name) {
        EventType t;
        t.id = id;
        t.name = name;
        t.owner = nullptr;
        t.owner_id = "emblemweave";
        t.flags = EMBLEMWEAVE_EVENT_FLAG_HOST_ONLY;
        t.active = true;
        m.event_types.emplace(id, std::move(t));
    };
    add(EMBLEMWEAVE_EVENT_GAME_READY, EMBLEMWEAVE_EVENT_NAME_GAME_READY);
    add(EMBLEMWEAVE_EVENT_GAME_SHUTDOWN, EMBLEMWEAVE_EVENT_NAME_GAME_SHUTDOWN);
    add(EMBLEMWEAVE_EVENT_SERVICE_PUBLISHED, EMBLEMWEAVE_EVENT_NAME_SERVICE_PUBLISHED);
    add(EMBLEMWEAVE_EVENT_SERVICE_WITHDRAWN, EMBLEMWEAVE_EVENT_NAME_SERVICE_WITHDRAWN);
}

Manager& mgr() {
    static Manager* m = [] {
        auto* p = new Manager;
        add_host_types(*p);
        return p;
    }();
    return *m;
}

enum TableKind { kEventsTable, kModsTable, kServicesTable, kStorageTable };

Owner* owner_for_table_locked(Manager& m, const void* self, TableKind kind) {
    const auto it = m.by_table.find(self);
    if (it == m.by_table.end()) return nullptr;
    Owner* o = it->second;
    if (!o || !o->active) return nullptr;
    const void* expected = kind == kEventsTable   ? static_cast<const void*>(&o->events)
                           : kind == kModsTable   ? static_cast<const void*>(&o->mods)
                           : kind == kServicesTable ? static_cast<const void*>(&o->services)
                                                    : static_cast<const void*>(&o->storage);
    return expected == self ? o : nullptr;
}

int dispatch_event(Owner* caller, uint32_t type_id, const void* payload, uint32_t payload_size, bool host_emit) {
    Manager& m = mgr();
    std::vector<std::shared_ptr<Listener>> snapshot;
    std::string type_name;
    uint32_t type_flags = 0;
    uint64_t seq = 0;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        if (!host_emit && (!caller || !caller->active)) return -1;
        const auto tit = m.event_types.find(type_id);
        if (tit == m.event_types.end() || !tit->second.active) return -1;
        const EventType& type = tit->second;
        if (!host_emit) {
            if (type.flags & EMBLEMWEAVE_EVENT_FLAG_HOST_ONLY) return -1;
            if (type.owner != caller) return -1;
        }
        if (payload_size && !payload) return -1;
        type_name = type.name;
        type_flags = type.flags;
        const auto lit = m.listeners.find(type_id);
        if (lit != m.listeners.end()) {
            snapshot.reserve(lit->second.size());
            for (const auto& l : lit->second)
                if (l && l->alive.load(std::memory_order_acquire)) snapshot.push_back(l);
        }
        std::stable_sort(snapshot.begin(), snapshot.end(), [](const std::shared_ptr<Listener>& a, const std::shared_ptr<Listener>& b) {
            if (a->priority != b->priority) return a->priority > b->priority;
            return a->order < b->order;
        });
        seq = ++m.event_sequence;
    }

    EmblemWeaveEventView view{};
    view.size = sizeof(view);
    view.version = EMBLEMWEAVE_INTERFACE_VERSION;
    view.type = type_id;
    view.flags = type_flags;
    view.sequence = seq;
    view.type_name = type_name.c_str();
    view.payload = payload;
    view.payload_size = payload_size;
    view.cancelled = 0;

    bool cancelled = false;
    for (const auto& l : snapshot) {
        if (!l->alive.load(std::memory_order_acquire)) continue;
        view.cancelled = 0;
        // A throwing filter or handler is isolated: the event continues to other listeners and the game flow continues. Repeated
        // failures disable only that listener (after 3), so a broken mod cannot throw on every event for the rest of the run.
        const auto note_failure = [&](const char* what) {
            int failures = 0;
            {
                std::lock_guard<std::mutex> lk(m.mu);
                failures = ++l->failures;
                if (failures >= kMaxCallbackFailures) l->alive.store(false, std::memory_order_release);
                if (l->owner) ++l->owner->event_failures;
            }
            if (failures >= kMaxCallbackFailures)
                NXLOG_W(kTag, "event %s for %s threw (%d failures); listener disabled (account %s)", what, type_name.c_str(), failures,
                        l->owner ? l->owner->name.c_str() : "?");
            else
                NXLOG_W(kTag, "event %s for %s threw (%d/%d); failure isolated", what, type_name.c_str(), failures,
                        kMaxCallbackFailures);
        };
        if (l->filter) {
            int deliver = 1;
            try {
                deliver = l->filter(&view, l->filter_user);
            } catch (const std::exception& e) {
                NXLOG_W(kTag, "event filter for %s threw: %s", type_name.c_str(), e.what());
                note_failure("filter");
                continue;
            } catch (...) {
                note_failure("filter");
                continue;
            }
            if (!deliver) continue;
        }
        try {
            l->handler(&view, l->user);
        } catch (const std::exception& e) {
            NXLOG_W(kTag, "event handler for %s threw: %s", type_name.c_str(), e.what());
            note_failure("handler");
        } catch (...) {
            note_failure("handler");
        }
        if ((type_flags & EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE) && view.cancelled) {
            cancelled = true;
            break;
        }
    }
    return cancelled ? 0 : 1;
}

EmblemWeaveGameEvent game_event(uint32_t mod_count) {
    EmblemWeaveGameEvent e{};
    e.size = sizeof(e);
    e.version = EMBLEMWEAVE_INTERFACE_VERSION;
    e.mod_count = mod_count;
    return e;
}

EmblemWeaveServiceEvent service_event(const Service& s, const std::string& provider) {
    EmblemWeaveServiceEvent e{};
    e.size = sizeof(e);
    e.version = EMBLEMWEAVE_INTERFACE_VERSION;
    copy_text(e.name, sizeof(e.name), s.name);
    copy_text(e.provider, sizeof(e.provider), provider);
    e.service_version = s.version;
    return e;
}

// ---- events table -------------------------------------------------------------------------------------------------

uint32_t ev_register_type(const EmblemWeaveEvents* self, const char* name, uint32_t flags) {
    Manager& m = mgr();
    uint32_t id = 0;
    bool bad_flags = (flags & ~EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE) != 0;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        Owner* o = owner_for_table_locked(m, self, kEventsTable);
        if (!o || !name || bad_flags || !::nxrt::nxmod::valid_name(name)) return 0;
        for (const auto& [tid, t] : m.event_types) {
            (void)tid;
            if (t.active && t.name == name) return 0;
        }
        if (m.next_type == 0) return 0;
        id = m.next_type++;
        EventType t;
        t.id = id;
        t.name = name;
        t.owner = o;
        t.owner_id = o->id;
        t.flags = flags & EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE;
        t.active = true;
        m.event_types.emplace(id, std::move(t));
    }
    NXLOG_D(kTag, "event type %s registered (id %u)", name, id);
    return id;
}

uint32_t ev_subscribe(const EmblemWeaveEvents* self, uint32_t type, int32_t priority, EmblemWeaveEventFilterFn filter,
                      void* filter_user, EmblemWeaveEventHandlerFn handler, void* user) {
    if (!handler) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kEventsTable);
    if (!o) return 0;
    const auto tit = m.event_types.find(type);
    if (tit == m.event_types.end() || !tit->second.active) return 0;
    auto l = std::make_shared<Listener>();
    l->id = m.next_subscription++;
    if (m.next_subscription == 0) m.next_subscription = 1;
    l->type = type;
    l->priority = priority;
    l->order = m.next_listener_order++;
    l->filter = filter;
    l->filter_user = filter_user;
    l->handler = handler;
    l->user = user;
    l->owner = o;
    const uint32_t id = l->id;
    m.listeners[type].push_back(std::move(l));
    return id;
}

int ev_unsubscribe(const EmblemWeaveEvents* self, uint32_t subscription) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kEventsTable);
    if (!o || subscription == 0) return 0;
    for (auto& [type, vec] : m.listeners) {
        (void)type;
        for (auto it = vec.begin(); it != vec.end(); ++it) {
            if (!*it || (*it)->id != subscription) continue;
            if ((*it)->owner != o) return 0;
            (*it)->alive.store(false, std::memory_order_release);
            vec.erase(it);
            return 1;
        }
    }
    return 0;
}

int ev_emit(const EmblemWeaveEvents* self, uint32_t type, const void* payload, uint32_t payload_size) {
    Manager& m = mgr();
    Owner* caller = nullptr;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        caller = owner_for_table_locked(m, self, kEventsTable);
    }
    if (!caller) return -1;
    return dispatch_event(caller, type, payload, payload_size, false);
}

int ev_type_info(const EmblemWeaveEvents* self, uint32_t type, EmblemWeaveEventTypeInfo* out) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kEventsTable);
    if (!o || !valid_out(out)) return 0;
    const auto tit = m.event_types.find(type);
    if (tit == m.event_types.end() || !tit->second.active) return 0;
    const EventType& t = tit->second;
    std::memset(out, 0, sizeof(*out));
    out->size = sizeof(*out);
    out->version = EMBLEMWEAVE_INTERFACE_VERSION;
    out->type = t.id;
    out->flags = t.flags;
    copy_text(out->name, sizeof(out->name), t.name);
    copy_text(out->owner, sizeof(out->owner), t.owner_id);
    return 1;
}

uint32_t ev_listener_count(const EmblemWeaveEvents* self, uint32_t type) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kEventsTable);
    if (!o) return 0;
    const auto lit = m.listeners.find(type);
    if (lit == m.listeners.end()) return 0;
    uint32_t n = 0;
    for (const auto& l : lit->second)
        if (l && l->alive.load(std::memory_order_acquire)) ++n;
    return n;
}

// ---- mods table ---------------------------------------------------------------------------------------------------

void fill_mod_info_locked(const Owner& o, EmblemWeaveModInfo* out) {
    std::memset(out, 0, sizeof(*out));
    out->size = sizeof(*out);
    out->version = EMBLEMWEAVE_INTERFACE_VERSION;
    out->declared_version = o.declared ? o.version : 0;
    out->state = o.state;
    uint32_t flags = o.flags;
    if (!o.declared) flags &= ~EMBLEMWEAVE_MOD_FLAG_DECLARED;
    if (o.deps.empty()) flags &= ~EMBLEMWEAVE_MOD_FLAG_REQUIREMENTS;
    if (o.identity_conflict) flags |= EMBLEMWEAVE_MOD_FLAG_IDENTITY_CONFLICT;
    if (o.optional_missing) flags |= EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING;
    out->flags = flags;
    out->early_rc = o.early_rc;
    out->init_rc = o.init_rc;
    copy_text(out->id, sizeof(out->id), o.id);
    copy_text(out->name, sizeof(out->name), o.name);
    copy_text(out->folder, sizeof(out->folder), o.dir);
    copy_text(out->reason, sizeof(out->reason), o.reason);
}

uint32_t mods_count(const EmblemWeaveMods* self) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kModsTable);
    if (!o) return 0;
    return static_cast<uint32_t>(m.owners.size());
}

int mods_info(const EmblemWeaveMods* self, uint32_t index, EmblemWeaveModInfo* out) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kModsTable);
    if (!o) return -1;
    if (!valid_out(out) || index >= m.owners.size()) return 0;
    fill_mod_info_locked(*m.owners[index], out);
    return 1;
}

int mods_find(const EmblemWeaveMods* self, const char* id, EmblemWeaveModInfo* out) {
    if (!id || !valid_id(id)) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kModsTable);
    if (!o || !valid_out(out)) return 0;
    for (const Owner* other : m.owners) {
        if (other->id == id) {
            fill_mod_info_locked(*other, out);
            return 1;
        }
    }
    return 0;
}

int mods_declare(const EmblemWeaveMods* self, const char* id, uint32_t version) {
    if (!id || !valid_id(id) || version == 0) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kModsTable);
    if (!o) return 0;
    if (m.resolved) return 0;
    if (o->declared) return 0;
    o->id = id;
    o->version = version;
    o->declared = true;
    o->flags |= EMBLEMWEAVE_MOD_FLAG_DECLARED;
    return 1;
}

int mods_require(const EmblemWeaveMods* self, const char* id, uint32_t min_version, uint32_t flags) {
    if (!id || !valid_id(id) || (flags & ~EMBLEMWEAVE_DEP_OPTIONAL) != 0) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kModsTable);
    if (!o || m.resolved) return 0;
    if (o->deps.size() >= kMaxDeps) return 0;
    for (const Dep& d : o->deps)
        if (d.id == id) return 0;
    Dep d;
    d.id = id;
    d.min_version = min_version;
    d.optional = (flags & EMBLEMWEAVE_DEP_OPTIONAL) != 0;
    o->deps.push_back(std::move(d));
    o->flags |= EMBLEMWEAVE_MOD_FLAG_REQUIREMENTS;
    return 1;
}

// ---- services table -----------------------------------------------------------------------------------------------

std::shared_ptr<Service> find_service_locked(Manager& m, const char* name) {
    if (!name) return nullptr;
    for (const auto& s : m.services)
        if (s && s->name == name && s->active.load(std::memory_order_acquire)) return s;
    return nullptr;
}

uint32_t svc_publish(const EmblemWeaveServices* self, const char* name, const void* table) {
    if (!name || !table || !::nxrt::nxmod::valid_name(name)) return 0;
    Manager& m = mgr();
    EmblemWeaveServiceEvent event{};
    uint32_t version = 0;
    std::string owner_name;
    bool published = false;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        Owner* o = owner_for_table_locked(m, self, kServicesTable);
        if (!o) return 0;
        if (find_service_locked(m, name)) return 0;
        uint32_t size = 0;
        std::memcpy(&size, table, sizeof(size));
        std::memcpy(&version, static_cast<const char*>(table) + sizeof(size), sizeof(version));
        if (size < 8 || version == 0) return 0;
        auto s = std::make_shared<Service>();
        s->name = name;
        s->version = version;
        s->table = table;
        s->owner = o;
        s->active.store(true, std::memory_order_release);
        m.services.push_back(s);
        event = service_event(*s, o->id);
        owner_name = o->id;
        published = true;
    }
    if (published) {
        NXLOG_I(kTag, "%s: published service %s v%u", owner_name.c_str(), name, version);
        (void)dispatch_event(nullptr, EMBLEMWEAVE_EVENT_SERVICE_PUBLISHED, &event, sizeof(event), true);
    }
    return published ? 1u : 0u;
}

int svc_withdraw(const EmblemWeaveServices* self, const char* name) {
    if (!name || !::nxrt::nxmod::valid_name(name)) return 0;
    Manager& m = mgr();
    EmblemWeaveServiceEvent event{};
    uint32_t version = 0;
    std::string owner_name;
    bool withdrawn = false;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        Owner* o = owner_for_table_locked(m, self, kServicesTable);
        if (!o) return 0;
        for (auto it = m.services.begin(); it != m.services.end(); ++it) {
            const auto& s = *it;
            if (!s || s->name != name) continue;
            if (s->owner != o) return 0;
            s->active.store(false, std::memory_order_release);
            event = service_event(*s, o->id);
            owner_name = o->id;
            version = s->version;
            m.services.erase(it);
            withdrawn = true;
            break;
        }
        if (withdrawn) {
            for (auto hit = m.handles.begin(); hit != m.handles.end();) {
                if (hit->second.service.expired()) hit = m.handles.erase(hit);
                else ++hit;
            }
        }
    }
    if (withdrawn) {
        NXLOG_I(kTag, "%s: withdrew service %s v%u", owner_name.c_str(), name, version);
        (void)dispatch_event(nullptr, EMBLEMWEAVE_EVENT_SERVICE_WITHDRAWN, &event, sizeof(event), true);
    }
    return withdrawn ? 1 : 0;
}

uint64_t svc_acquire(const EmblemWeaveServices* self, const char* name, uint32_t version) {
    if (!name || !::nxrt::nxmod::valid_name(name)) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    if (!o) return 0;
    auto s = find_service_locked(m, name);
    if (!s) return 0;
    if (version != 0 && version > s->version) return 0;
    uint64_t id = m.next_handle++;
    if (id == 0) id = m.next_handle++;
    Handle h;
    h.holder = o;
    h.service = s;
    m.handles.emplace(id, std::move(h));
    return id;
}

const void* svc_table(const EmblemWeaveServices* self, uint64_t handle) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    if (!o || handle == 0) return nullptr;
    const auto it = m.handles.find(handle);
    if (it == m.handles.end() || it->second.holder != o) return nullptr;
    auto s = it->second.service.lock();
    if (!s || !s->active.load(std::memory_order_acquire)) return nullptr;
    return s->table;
}

int svc_release(const EmblemWeaveServices* self, uint64_t handle) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    if (!o || handle == 0) return 0;
    const auto it = m.handles.find(handle);
    if (it == m.handles.end() || it->second.holder != o) return 0;
    m.handles.erase(it);
    return 1;
}

uint32_t svc_count(const EmblemWeaveServices* self) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    return o ? static_cast<uint32_t>(m.services.size()) : 0u;
}

int svc_info(const EmblemWeaveServices* self, uint32_t index, EmblemWeaveServiceInfo* out) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    if (!o) return -1;
    if (!valid_out(out) || index >= m.services.size()) return 0;
    const Service& s = *m.services[index];
    std::memset(out, 0, sizeof(*out));
    out->size = sizeof(*out);
    out->version = EMBLEMWEAVE_INTERFACE_VERSION;
    out->service_version = s.version;
    copy_text(out->name, sizeof(out->name), s.name);
    copy_text(out->provider, sizeof(out->provider), s.owner ? s.owner->id : "");
    return 1;
}

int svc_available(const EmblemWeaveServices* self, const char* name, uint32_t min_version) {
    if (!name || !::nxrt::nxmod::valid_name(name)) return 0;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kServicesTable);
    if (!o) return 0;
    auto s = find_service_locked(m, name);
    return s && s->version >= min_version ? 1 : 0;
}

// ---- storage table ------------------------------------------------------------------------------------------------

uint32_t crc32(const unsigned char* data, std::size_t size) {
    static const std::array<uint32_t, 256>& table = [] {
        static std::array<uint32_t, 256> t{};
        for (uint32_t i = 0; i < 256; ++i) {
            uint32_t c = i;
            for (int k = 0; k < 8; ++k) c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
            t[i] = c;
        }
        return t;
    }();
    uint32_t c = 0xFFFFFFFFu;
    for (std::size_t i = 0; i < size; ++i) c = table[(c ^ data[i]) & 0xFFu] ^ (c >> 8);
    return c ^ 0xFFFFFFFFu;
}

void put_u16(unsigned char* p, uint16_t v) {
    p[0] = static_cast<unsigned char>(v & 0xFFu);
    p[1] = static_cast<unsigned char>((v >> 8) & 0xFFu);
}
void put_u32(unsigned char* p, uint32_t v) {
    p[0] = static_cast<unsigned char>(v & 0xFFu);
    p[1] = static_cast<unsigned char>((v >> 8) & 0xFFu);
    p[2] = static_cast<unsigned char>((v >> 16) & 0xFFu);
    p[3] = static_cast<unsigned char>((v >> 24) & 0xFFu);
}
uint16_t get_u16(const unsigned char* p) { return static_cast<uint16_t>(p[0] | (p[1] << 8)); }
uint32_t get_u32(const unsigned char* p) {
    return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) | (static_cast<uint32_t>(p[2]) << 16) |
           (static_cast<uint32_t>(p[3]) << 24);
}

bool record_valid(const std::vector<unsigned char>& bytes, uint32_t* schema_version, uint32_t* payload_size,
                  const unsigned char** payload) {
    if (bytes.size() < kRecordHeader) return false;
    if (bytes[0] != 'E' || bytes[1] != 'W' || bytes[2] != 'S' || bytes[3] != 'T') return false;
    if (get_u16(bytes.data() + 4) != kRecordFormat || get_u16(bytes.data() + 6) != 0) return false;
    const uint32_t schema = get_u32(bytes.data() + 8);
    const uint32_t size = get_u32(bytes.data() + 12);
    const uint32_t crc = get_u32(bytes.data() + 16);
    if (size > static_cast<uint32_t>(EMBLEMWEAVE_STORAGE_MAX_PAYLOAD)) return false;
    if (bytes.size() != kRecordHeader + static_cast<std::size_t>(size)) return false;
    if (crc32(bytes.data() + kRecordHeader, size) != crc) return false;
    if (schema_version) *schema_version = schema;
    if (payload_size) *payload_size = size;
    if (payload) *payload = bytes.data() + kRecordHeader;
    return true;
}

struct FilePaths {
    std::string dir;
    std::string main;
    std::string backup;
    std::string tmp;
    std::string backup_tmp;
};

std::string u8str(const std::filesystem::path& p) {
    const std::u8string u = p.u8string();
    return std::string(reinterpret_cast<const char*>(u.data()), u.size());
}

FilePaths storage_paths(const std::string& dir, const char* key) {
    const std::filesystem::path root = std::filesystem::u8path(dir) / ".emblemweave-storage";
    const std::string base = "k_" + std::string(key);
    FilePaths p;
    p.dir = u8str(root);
    p.main = u8str(root / (base + ".dat"));
    p.backup = u8str(root / (base + ".bak"));
    p.tmp = u8str(root / (base + ".dat.tmp"));
    p.backup_tmp = u8str(root / (base + ".bak.tmp"));
    return p;
}

struct FileLoad {
    bool exists = false;
    bool ok = true;
    std::vector<unsigned char> bytes;
};

FileLoad load_file(const std::string& path) {
    FileLoad out;
    std::error_code ec;
    const std::filesystem::path p = std::filesystem::u8path(path);
    if (!std::filesystem::is_regular_file(p, ec)) return out;
    out.exists = true;
    platform::File* f = platform::file_open(path.c_str(), false);
    if (!f) {
        out.ok = false;
        return out;
    }
    const int64_t n = platform::file_size(f);
    constexpr int64_t kMaxRaw = static_cast<int64_t>(kRecordHeader) + EMBLEMWEAVE_STORAGE_MAX_PAYLOAD;
    if (n < 0 || n > kMaxRaw) {
        platform::file_close(f);
        out.ok = false;
        return out;
    }
    out.bytes.resize(static_cast<std::size_t>(n));
    std::size_t done = 0;
    while (done < out.bytes.size()) {
        const std::size_t got = platform::file_read(f, out.bytes.data() + done, out.bytes.size() - done);
        if (got == 0) break;
        done += got;
    }
    platform::file_close(f);
    if (done != out.bytes.size()) out.ok = false;
    return out;
}

bool write_file_atomic(const std::string& path, const std::string& tmp_path, const unsigned char* data,
                       std::size_t size) {
    platform::File* f = platform::file_open(tmp_path.c_str(), true);
    if (!f) return false;
    std::size_t done = 0;
    while (done < size) {
        const std::size_t put = platform::file_write(f, data + done, size - done);
        if (put == 0) break;
        done += put;
    }
    const bool ok = done == size && platform::file_flush(f);
    platform::file_close(f);
    std::error_code ec;
    if (!ok) {
        std::filesystem::remove(std::filesystem::u8path(tmp_path), ec);
        return false;
    }
    if (!platform::file_rename(tmp_path.c_str(), path.c_str(), true)) {
        std::filesystem::remove(std::filesystem::u8path(tmp_path), ec);
        return false;
    }
    return true;
}

// Requires m.storage_mu held. The owner is validated under m.mu while storage_mu is held; withdraw() marks the owner
// inactive under m.mu and then briefly takes storage_mu, so a storage call never succeeds after withdrawal returns.
bool storage_locate(const EmblemWeaveStorage* self, std::string* dir, int* err) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    Owner* o = owner_for_table_locked(m, self, kStorageTable);
    if (!o) {
        *err = EMBLEMWEAVE_STORAGE_ERR_STALE;
        return false;
    }
    if (o->dir.empty()) {
        *err = EMBLEMWEAVE_STORAGE_ERR_IO;
        return false;
    }
    *dir = o->dir;
    return true;
}

int storage_write(const EmblemWeaveStorage* self, const char* key, uint32_t schema_version, const void* data,
                  uint32_t size) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    if (size > static_cast<uint32_t>(EMBLEMWEAVE_STORAGE_MAX_PAYLOAD)) return EMBLEMWEAVE_STORAGE_ERR_TOO_LARGE;
    if (size && !data) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;

    std::vector<unsigned char> record(kRecordHeader + size);
    std::memcpy(record.data(), "EWST", 4);
    put_u16(record.data() + 4, static_cast<uint16_t>(kRecordFormat));
    put_u16(record.data() + 6, 0);
    put_u32(record.data() + 8, schema_version);
    put_u32(record.data() + 12, size);
    if (size) std::memcpy(record.data() + kRecordHeader, data, size);
    const uint32_t crc = crc32(record.data() + kRecordHeader, size);
    put_u32(record.data() + 16, crc);

    const FilePaths paths = storage_paths(dir, key);
    std::error_code ec;
    std::filesystem::create_directories(std::filesystem::u8path(paths.dir), ec);
    if (!std::filesystem::is_directory(std::filesystem::u8path(paths.dir), ec)) return EMBLEMWEAVE_STORAGE_ERR_IO;

    // Keep the previous valid record as the backup before replacing main.
    const FileLoad old = load_file(paths.main);
    if (old.exists && old.ok) {
        if (record_valid(old.bytes, nullptr, nullptr, nullptr)) {
            if (!write_file_atomic(paths.backup, paths.backup_tmp, old.bytes.data(), old.bytes.size()))
                return EMBLEMWEAVE_STORAGE_ERR_IO;
        }
    } else if (old.exists && !old.ok) {
        return EMBLEMWEAVE_STORAGE_ERR_IO;
    }
    if (!write_file_atomic(paths.main, paths.tmp, record.data(), record.size())) return EMBLEMWEAVE_STORAGE_ERR_IO;
    return EMBLEMWEAVE_STORAGE_OK;
}

int storage_read(const EmblemWeaveStorage* self, const char* key, uint32_t* schema_version, void* buf, uint32_t cap,
                 uint32_t* payload_size) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    if (cap && !buf) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    if (!buf && cap != 0) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;
    const FilePaths paths = storage_paths(dir, key);
    const FileLoad main = load_file(paths.main);
    if (!main.exists) return EMBLEMWEAVE_STORAGE_NOT_FOUND;
    if (!main.ok) return EMBLEMWEAVE_STORAGE_ERR_IO;
    uint32_t schema = 0, size = 0;
    const unsigned char* payload = nullptr;
    if (!record_valid(main.bytes, &schema, &size, &payload)) return EMBLEMWEAVE_STORAGE_ERR_CORRUPT;
    if (schema_version) *schema_version = schema;
    if (payload_size) *payload_size = size;
    if (!buf && cap == 0) return EMBLEMWEAVE_STORAGE_OK;
    if (size > cap) return EMBLEMWEAVE_STORAGE_ERR_BUFFER;
    if (size) std::memcpy(buf, payload, size);
    return EMBLEMWEAVE_STORAGE_OK;
}

int storage_remove(const EmblemWeaveStorage* self, const char* key) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;
    const FilePaths paths = storage_paths(dir, key);
    bool removed = false;
    for (const std::string* p : {&paths.main, &paths.backup, &paths.tmp, &paths.backup_tmp}) {
        std::error_code ec;
        const bool was = std::filesystem::remove(std::filesystem::u8path(*p), ec);
        if (ec) return EMBLEMWEAVE_STORAGE_ERR_IO;
        removed = removed || was;
    }
    return removed ? 1 : 0;
}

int storage_exists(const EmblemWeaveStorage* self, const char* key) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;
    std::error_code ec;
    return std::filesystem::is_regular_file(std::filesystem::u8path(storage_paths(dir, key).main), ec) ? 1 : 0;
}

int storage_info(const EmblemWeaveStorage* self, const char* key, EmblemWeaveStorageInfo* out) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    if (!valid_out(out)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;
    const FilePaths paths = storage_paths(dir, key);
    const FileLoad main = load_file(paths.main);
    const FileLoad backup = load_file(paths.backup);
    uint32_t main_schema = 0, main_size = 0, bak_schema = 0, bak_size = 0;
    const bool main_valid = main.exists && main.ok && record_valid(main.bytes, &main_schema, &main_size, nullptr);
    const bool bak_valid = backup.exists && backup.ok && record_valid(backup.bytes, &bak_schema, &bak_size, nullptr);
    if (!main.exists && !backup.exists) return EMBLEMWEAVE_STORAGE_NOT_FOUND;
    std::memset(out, 0, sizeof(*out));
    out->size = sizeof(*out);
    out->version = EMBLEMWEAVE_INTERFACE_VERSION;
    if (main.exists) out->flags |= EMBLEMWEAVE_STORAGE_INFO_MAIN_EXISTS;
    if (main_valid) out->flags |= EMBLEMWEAVE_STORAGE_INFO_MAIN_VALID;
    if (backup.exists) out->flags |= EMBLEMWEAVE_STORAGE_INFO_BACKUP_EXISTS;
    if (bak_valid) out->flags |= EMBLEMWEAVE_STORAGE_INFO_BACKUP_VALID;
    if (main_valid) {
        out->schema_version = main_schema;
        out->payload_size = main_size;
    } else if (bak_valid) {
        out->schema_version = bak_schema;
        out->payload_size = bak_size;
    }
    return 1;
}

int storage_recover(const EmblemWeaveStorage* self, const char* key) {
    if (!key || !valid_id(key)) return EMBLEMWEAVE_STORAGE_ERR_ARGUMENT;
    Manager& m = mgr();
    std::lock_guard<std::mutex> slk(m.storage_mu);
    std::string dir;
    int err = 0;
    if (!storage_locate(self, &dir, &err)) return err;
    const FilePaths paths = storage_paths(dir, key);
    const FileLoad main = load_file(paths.main);
    const FileLoad backup = load_file(paths.backup);
    const bool main_valid = main.exists && main.ok && record_valid(main.bytes, nullptr, nullptr, nullptr);
    if (main_valid) return 0;
    const bool bak_valid = backup.exists && backup.ok && record_valid(backup.bytes, nullptr, nullptr, nullptr);
    if (!bak_valid) {
        if (main.exists || backup.exists) return EMBLEMWEAVE_STORAGE_ERR_CORRUPT;
        return 0;
    }
    std::error_code ec;
    std::filesystem::create_directories(std::filesystem::u8path(paths.dir), ec);
    if (!std::filesystem::is_directory(std::filesystem::u8path(paths.dir), ec)) return EMBLEMWEAVE_STORAGE_ERR_IO;
    if (!write_file_atomic(paths.main, paths.tmp, backup.bytes.data(), backup.bytes.size()))
        return EMBLEMWEAVE_STORAGE_ERR_IO;
    return 1;
}

// ---- manager lifecycle --------------------------------------------------------------------------------------------

void init_tables(Owner* o) {
    o->events.size = sizeof(o->events);
    o->events.version = EMBLEMWEAVE_INTERFACE_VERSION;
    o->events.capabilities = EMBLEMWEAVE_EVENTS_CAP_CUSTOM_TYPES | EMBLEMWEAVE_EVENTS_CAP_PRIORITY_ORDER |
                             EMBLEMWEAVE_EVENTS_CAP_FILTERS | EMBLEMWEAVE_EVENTS_CAP_CANCELLATION |
                             EMBLEMWEAVE_EVENTS_CAP_REENTRANT_DISPATCH;
    o->events.register_type = &ev_register_type;
    o->events.subscribe = &ev_subscribe;
    o->events.unsubscribe = &ev_unsubscribe;
    o->events.emit = &ev_emit;
    o->events.type_info = &ev_type_info;
    o->events.listener_count = &ev_listener_count;

    o->mods.size = sizeof(o->mods);
    o->mods.version = EMBLEMWEAVE_INTERFACE_VERSION;
    o->mods.capabilities = EMBLEMWEAVE_MODS_CAP_IDENTITY | EMBLEMWEAVE_MODS_CAP_DISCOVERY |
                           EMBLEMWEAVE_MODS_CAP_REQUIREMENTS | EMBLEMWEAVE_MODS_CAP_DEPENDENCY_ORDER;
    o->mods.count = &mods_count;
    o->mods.info = &mods_info;
    o->mods.find = &mods_find;
    o->mods.declare = &mods_declare;
    o->mods.require = &mods_require;

    o->services.size = sizeof(o->services);
    o->services.version = EMBLEMWEAVE_INTERFACE_VERSION;
    o->services.capabilities = EMBLEMWEAVE_SERVICES_CAP_VERSION_NEGOTIATION |
                               EMBLEMWEAVE_SERVICES_CAP_STALE_SAFE_HANDLES | EMBLEMWEAVE_SERVICES_CAP_WITHDRAW |
                               EMBLEMWEAVE_SERVICES_CAP_EVENTS;
    o->services.publish = &svc_publish;
    o->services.withdraw = &svc_withdraw;
    o->services.acquire = &svc_acquire;
    o->services.table = &svc_table;
    o->services.release = &svc_release;
    o->services.count = &svc_count;
    o->services.info = &svc_info;
    o->services.available = &svc_available;

    o->storage.size = sizeof(o->storage);
    o->storage.version = EMBLEMWEAVE_INTERFACE_VERSION;
    o->storage.capabilities = EMBLEMWEAVE_STORAGE_CAP_SCHEMA_VERSION | EMBLEMWEAVE_STORAGE_CAP_ATOMIC_WRITE |
                              EMBLEMWEAVE_STORAGE_CAP_BACKUP | EMBLEMWEAVE_STORAGE_CAP_CORRUPTION_CHECK;
    o->storage.write = &storage_write;
    o->storage.read = &storage_read;
    o->storage.remove = &storage_remove;
    o->storage.exists = &storage_exists;
    o->storage.info = &storage_info;
    o->storage.recover = &storage_recover;
}

std::string normalized_copy(const char* s) { return s ? std::string(s) : std::string(); }

void withdraw_owner_impl(const NxModApi* api) {
    Manager& m = mgr();
    std::vector<std::pair<EmblemWeaveServiceEvent, std::string>> dropped;
    {
        std::lock_guard<std::mutex> lk(m.mu);
        const auto it = m.by_api.find(api);
        if (it == m.by_api.end() || !it->second || it->second->cleaned) return;
        Owner* o = it->second;
        o->active = false;
        if (o->state != EMBLEMWEAVE_MOD_STATE_DECLINED) o->state = EMBLEMWEAVE_MOD_STATE_STOPPED;
        o->cleaned = true;

        // Remove the owner's event listeners and custom event types (and everyone listening to those types).
        std::unordered_set<uint32_t> removed_types;
        for (const auto& [id, t] : m.event_types) {
            if (t.owner == o) removed_types.insert(id);
        }
        for (uint32_t id : removed_types) {
            const auto tit = m.event_types.find(id);
            if (tit != m.event_types.end()) {
                tit->second.active = false;
                tit->second.owner = nullptr;
                m.event_types.erase(tit);
            }
            const auto lit = m.listeners.find(id);
            if (lit != m.listeners.end()) {
                for (const auto& l : lit->second)
                    if (l) l->alive.store(false, std::memory_order_release);
                m.listeners.erase(lit);
            }
        }
        for (auto lit = m.listeners.begin(); lit != m.listeners.end();) {
            auto& vec = lit->second;
            for (auto vit = vec.begin(); vit != vec.end();) {
                if (*vit && (*vit)->owner == o) {
                    (*vit)->alive.store(false, std::memory_order_release);
                    vit = vec.erase(vit);
                } else {
                    ++vit;
                }
            }
            if (vec.empty()) lit = m.listeners.erase(lit);
            else ++lit;
        }

        // Withdraw services owned by this mod.
        for (auto sit = m.services.begin(); sit != m.services.end();) {
            const auto& s = *sit;
            if (s && s->owner == o) {
                s->active.store(false, std::memory_order_release);
                dropped.emplace_back(service_event(*s, o->id), s->name);
                sit = m.services.erase(sit);
            } else {
                ++sit;
            }
        }
        // Drop handles held by this owner and handles to services that no longer exist.
        for (auto hit = m.handles.begin(); hit != m.handles.end();) {
            if (hit->second.holder == o || hit->second.service.expired()) hit = m.handles.erase(hit);
            else ++hit;
        }
    }
    // Wait for a storage operation that validated the owner before the flag changed. Storage calls take storage_mu then
    // m.mu, so this order is deadlock-free and makes withdrawal a barrier for them.
    {
        std::lock_guard<std::mutex> slk(m.storage_mu);
    }
    for (const auto& [event, name] : dropped) {
        NXLOG_I(kTag, "service %s withdrawn with its provider", name.c_str());
        (void)dispatch_event(nullptr, EMBLEMWEAVE_EVENT_SERVICE_WITHDRAWN, &event, sizeof(event), true);
    }
}

}  // namespace

const void* interface_for(const NxModApi* api, const char* name, uint32_t version) {
    if (!api || !name || version == 0 || version > EMBLEMWEAVE_INTERFACE_VERSION) return nullptr;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    if (it == m.by_api.end() || !it->second || !it->second->active) return nullptr;
    Owner* o = it->second;
    if (std::strcmp(name, EMBLEMWEAVE_EVENTS_NAME) == 0) return &o->events;
    if (std::strcmp(name, EMBLEMWEAVE_MODS_NAME) == 0) return &o->mods;
    if (std::strcmp(name, EMBLEMWEAVE_SERVICES_NAME) == 0) return &o->services;
    if (std::strcmp(name, EMBLEMWEAVE_STORAGE_NAME) == 0) return &o->storage;
    return nullptr;
}

void bind_owner(const NxModApi* api, const std::string& name, const std::string& dir) {
    if (!api) return;
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    if (m.by_api.count(api)) return;
    Owner* o = new Owner;
    o->api = api;
    o->name = name;
    o->dir = dir;
    o->id = default_id_from_dir(dir);
    o->state = EMBLEMWEAVE_MOD_STATE_LOADED;
    o->active = true;
    init_tables(o);
    m.owners.push_back(o);
    m.by_api.emplace(api, o);
    m.by_table.emplace(&o->events, o);
    m.by_table.emplace(&o->mods, o);
    m.by_table.emplace(&o->services, o);
    m.by_table.emplace(&o->storage, o);
}

void mark_early(const NxModApi* api, int rc) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    if (it == m.by_api.end() || !it->second) return;
    Owner* o = it->second;
    o->early_rc = rc;
    if (rc != 0) {
        o->state = EMBLEMWEAVE_MOD_STATE_DECLINED;
        o->reason = "nxmod_early returned " + std::to_string(rc);
        o->active = false;
    }
}

void mark_started(const NxModApi* api, int rc) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    if (it == m.by_api.end() || !it->second) return;
    Owner* o = it->second;
    o->init_rc = rc;
    if (rc != 0) {
        o->state = EMBLEMWEAVE_MOD_STATE_DECLINED;
        o->reason = "nxmod_init returned " + std::to_string(rc);
        o->active = false;
    } else {
        o->state = EMBLEMWEAVE_MOD_STATE_STARTED;
    }
}

void mark_declined(const NxModApi* api, const std::string& reason) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    if (it == m.by_api.end() || !it->second) return;
    Owner* o = it->second;
    o->state = EMBLEMWEAVE_MOD_STATE_DECLINED;
    o->reason = reason;
    o->active = false;
}

bool deps_ready(const NxModApi* api, std::string* reason) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    if (it == m.by_api.end() || !it->second || !it->second->active) {
        if (reason) *reason = "mod is not active";
        return false;
    }
    Owner* o = it->second;
    for (const Dep& d : o->deps) {
        if (d.optional) continue;
        Owner* provider = nullptr;
        std::size_t matches = 0;
        for (Owner* other : m.owners) {
            if (!other || other == o || other->id != d.id) continue;
            ++matches;
            // Keep the owner even when it declined: its own reason is the cause this mod names.
            if (!provider) provider = other;
        }
        if (matches == 0) {
            if (reason) *reason = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (not available)";
            return false;
        }
        if (matches > 1) {
            if (reason) *reason = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (ambiguous provider)";
            return false;
        }
        if (!provider || provider->state != EMBLEMWEAVE_MOD_STATE_STARTED) {
            if (reason) {
                *reason = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (provider did not start";
                if (provider && !provider->reason.empty()) *reason += ": " + provider->reason;
                *reason += ")";
            }
            return false;
        }
        if (provider->version < d.min_version) {
            if (reason)
                *reason = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (found " +
                          std::to_string(provider->version) + ")";
            return false;
        }
    }
    return true;
}

ResolveResult resolve_dependencies() {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    if (m.resolved) return m.cached_resolve;
    m.resolved = true;
    ResolveResult out;

    std::vector<Owner*> active;
    for (Owner* o : m.owners) {
        if (o && o->active && o->state == EMBLEMWEAVE_MOD_STATE_LOADED) active.push_back(o);
        if (o) {
            o->identity_conflict = false;
            o->optional_missing = false;
            o->flags &= ~(EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING | EMBLEMWEAVE_MOD_FLAG_IDENTITY_CONFLICT);
            for (Dep& d : o->deps) d.satisfied = false;
        }
    }
    std::unordered_map<std::string, std::vector<Owner*>> ids;
    for (Owner* o : active) ids[o->id].push_back(o);
    std::unordered_map<Owner*, std::string> fail;
    for (const auto& [id, vec] : ids) {
        if (vec.size() <= 1) continue;
        // Only declared identities clash. Legacy libraries in one mod folder share a folder-leaf id; they keep running,
        // and a requirement for that ambiguous id is not satisfied.
        std::vector<Owner*> declared;
        for (Owner* o : vec)
            if (o->declared) declared.push_back(o);
        if (declared.size() <= 1) continue;
        for (Owner* o : declared) {
            o->identity_conflict = true;
            o->flags |= EMBLEMWEAVE_MOD_FLAG_IDENTITY_CONFLICT;
            fail[o] = "duplicate mod id '" + id + "'";
        }
    }

    // Fixed point: a required requirement fails when its provider is missing, too old, ambiguous, or itself failed.
    bool changed = true;
    while (changed) {
        changed = false;
        for (Owner* o : active) {
            if (fail.count(o)) continue;
            for (Dep& d : o->deps) {
                if (fail.count(o)) break;
                d.satisfied = false;
                const auto it = ids.find(d.id);
                if (it == ids.end() || it->second.size() != 1) {
                    if (d.optional) {
                        o->optional_missing = true;
                        o->flags |= EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING;
                    } else {
                        fail[o] = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (not available)";
                        changed = true;
                        break;
                    }
                    continue;
                }
                Owner* p = it->second.front();
                if (p == o) {
                    if (d.optional) {
                        o->optional_missing = true;
                        o->flags |= EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING;
                    } else {
                        fail[o] = "depends on itself (" + d.id + ")";
                        changed = true;
                        break;
                    }
                    continue;
                }
                if (fail.count(p) || !p->active || p->state == EMBLEMWEAVE_MOD_STATE_DECLINED) {
                    if (d.optional) {
                        o->optional_missing = true;
                        o->flags |= EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING;
                    } else {
                        // Name the provider's own cause, so a chain of requirements ends at the missing or too-old provider.
                        std::string why = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (provider unavailable";
                        if (const auto pf = fail.find(p); pf != fail.end() && !pf->second.empty()) why += ": " + pf->second;
                        why += ")";
                        fail[o] = std::move(why);
                        changed = true;
                        break;
                    }
                    continue;
                }
                if (p->version < d.min_version) {
                    if (d.optional) {
                        o->optional_missing = true;
                        o->flags |= EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING;
                    } else {
                        fail[o] = "requires " + d.id + " >= " + std::to_string(d.min_version) + " (found " +
                                  std::to_string(p->version) + ")";
                        changed = true;
                        break;
                    }
                    continue;
                }
                d.satisfied = true;
            }
        }
    }

    std::unordered_map<Owner*, std::size_t> load_pos;
    for (std::size_t i = 0; i < m.owners.size(); ++i) load_pos[m.owners[i]] = i;

    std::vector<Owner*> runnable;
    std::unordered_set<Owner*> runnable_set;
    for (Owner* o : active) {
        if (!fail.count(o)) {
            runnable.push_back(o);
            runnable_set.insert(o);
        }
    }
    std::unordered_map<Owner*, int> indegree;
    std::unordered_map<Owner*, std::vector<Owner*>> children;
    for (Owner* o : runnable) indegree[o] = 0;
    for (Owner* o : runnable) {
        for (const Dep& d : o->deps) {
            if (!d.satisfied) continue;
            const auto it = ids.find(d.id);
            if (it == ids.end() || it->second.size() != 1) continue;
            Owner* p = it->second.front();
            if (p == o || !runnable_set.count(p)) continue;
            children[p].push_back(o);
            indegree[o]++;
        }
    }
    using Ready = std::pair<std::size_t, Owner*>;
    std::priority_queue<Ready, std::vector<Ready>, std::greater<Ready>> ready;
    for (Owner* o : runnable)
        if (indegree[o] == 0) ready.emplace(load_pos[o], o);
    std::vector<Owner*> order;
    order.reserve(runnable.size());
    while (!ready.empty()) {
        Owner* o = ready.top().second;
        ready.pop();
        order.push_back(o);
        for (Owner* child : children[o]) {
            if (--indegree[child] == 0) ready.emplace(load_pos[child], child);
        }
    }
    if (order.size() != runnable.size()) {
        const std::unordered_set<Owner*> ordered(order.begin(), order.end());
        for (Owner* o : runnable)
            if (!ordered.count(o)) fail[o] = "dependency cycle";
    }

    for (Owner* o : m.owners) {
        const auto fit = fail.find(o);
        if (fit == fail.end()) continue;
        o->state = EMBLEMWEAVE_MOD_STATE_DECLINED;
        o->reason = fit->second;
        o->active = false;
        out.declined.emplace_back(o->api, fit->second);
    }
    for (Owner* o : order) out.order.push_back(o->api);
    m.cached_resolve = out;
    return out;
}

void withdraw(const NxModApi* api) { withdraw_owner_impl(api); }

void emit_game_ready(uint32_t mod_count) {
    const EmblemWeaveGameEvent e = game_event(mod_count);
    (void)dispatch_event(nullptr, EMBLEMWEAVE_EVENT_GAME_READY, &e, sizeof(e), true);
}

void emit_game_shutdown(uint32_t mod_count) {
    const EmblemWeaveGameEvent e = game_event(mod_count);
    (void)dispatch_event(nullptr, EMBLEMWEAVE_EVENT_GAME_SHUTDOWN, &e, sizeof(e), true);
}

std::string identity_for(const NxModApi* api) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    return it != m.by_api.end() && it->second ? it->second->id : std::string();
}

uint32_t version_for(const NxModApi* api) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    return it != m.by_api.end() && it->second && it->second->declared ? it->second->version : 0;
}

int callback_errors_for(const NxModApi* api) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    return it != m.by_api.end() && it->second ? it->second->event_failures : 0;
}

std::string reason_for(const NxModApi* api) {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    const auto it = m.by_api.find(api);
    return it != m.by_api.end() && it->second ? it->second->reason : std::string();
}

void reset_for_tests() {
    Manager& m = mgr();
    std::lock_guard<std::mutex> lk(m.mu);
    m.owners.clear();
    m.by_api.clear();
    m.by_table.clear();
    m.resolved = false;
    m.cached_resolve = ResolveResult{};
    m.event_types.clear();
    m.listeners.clear();
    m.next_listener_order = 1;
    m.next_subscription = 1;
    m.next_type = EMBLEMWEAVE_EVENT_CUSTOM_FIRST;
    m.event_sequence = 0;
    m.services.clear();
    m.handles.clear();
    m.next_handle = 1;
    add_host_types(m);
}

const NxModApi* add_test_owner(const char* name, const char* dir) {
    auto* api = new NxModApi{};
    api->version = NXMOD_API_VERSION;
    api->size = sizeof(NxModApi);
    api->game_id = "fortunesweave";
    api->get_interface = &::nxrt::nxmod::get_interface;
    const std::string dir_str = normalized_copy(dir);
    const std::string name_str = name && *name ? std::string(name) : std::string("Test/Test.so");
    bind_owner(api, name_str, dir_str);
    return api;
}

}  // namespace nxrt::services::modext
