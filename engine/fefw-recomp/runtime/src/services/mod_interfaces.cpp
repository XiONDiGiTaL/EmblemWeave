// SPDX-License-Identifier: GPL-3.0-or-later
// Named interface tables for NxModApi version 6: contract in nxrt/mod_interfaces.h, rules in docs/MOD_INTERFACES.md.
//
// Registration happens before mods load (a host adds its own tables, then get_interface is served from this registry).
// Lookups may come from any thread and from nxmod_early; the registry takes its lock for the name lookup and calls a
// resolver after releasing it, so a resolver may not assume the lock is held.
#include "nxrt/mod_interfaces.h"

#include <cstring>

#include "nxrt/log.h"
#include "nxrt/mod_emblemweave.h"
#include "nxrt/mod_nxp.h"
#include "mod_emblemweave_internal.h"

namespace nxrt::nxmod {
namespace {

bool segment_start(char c) { return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'); }
bool segment_char(char c) { return segment_start(c) || c == '-'; }

}  // namespace

bool valid_name(const char* name) {
    if (!name) return false;
    const std::size_t len = std::strlen(name);
    if (len == 0 || len > 127) return false;
    bool dot = false;
    bool at_segment_start = true;
    for (std::size_t i = 0; i < len; ++i) {
        const char c = name[i];
        if (c == '.') {
            if (at_segment_start) return false;   // a leading dot or an empty segment
            at_segment_start = true;
            dot = true;
            continue;
        }
        if (at_segment_start) {
            if (!segment_start(c)) return false;
            at_segment_start = false;
        } else if (!segment_char(c)) {
            return false;
        }
    }
    return dot && !at_segment_start;   // at least one dot, and no trailing one
}

bool InterfaceRegistry::add(const char* name, uint32_t version, const void* table) {
    return add_entry(name, version, table, nullptr, nullptr);
}

bool InterfaceRegistry::add_resolver(const char* name, uint32_t version, Resolver resolve, void* user) {
    return add_entry(name, version, nullptr, resolve, user);
}

bool InterfaceRegistry::add_entry(const char* name, uint32_t version, const void* table, Resolver resolve, void* user) {
    if (!valid_name(name) || version == 0 || (!table && !resolve)) return false;
    std::lock_guard<std::mutex> lk(mu_);
    for (const Entry& e : entries_)
        if (e.name == name) return false;   // one name, one table: never replace a registration
    entries_.push_back(Entry{name, version, table, resolve, user});
    return true;
}

const void* InterfaceRegistry::find(const char* name, uint32_t requested, const void* context) const {
    if (!valid_name(name)) return nullptr;
    Entry entry;
    bool found = false;
    {
        std::lock_guard<std::mutex> lk(mu_);
        for (const Entry& e : entries_) {
            if (e.name != name) continue;
            entry = e;
            found = true;
            break;
        }
    }
    if (!found) return nullptr;
    // Tables grow only at the end, so a newer table also answers a request for an older version. A request for a
    // version this runtime does not have is incompatible, not a reason to hand back an older table.
    if (requested != 0 && requested > entry.version) return nullptr;
    return entry.resolve ? entry.resolve(context, entry.user) : entry.table;
}

std::size_t InterfaceRegistry::count() const {
    std::lock_guard<std::mutex> lk(mu_);
    return entries_.size();
}

bool InterfaceRegistry::empty() const {
    std::lock_guard<std::mutex> lk(mu_);
    return entries_.empty();
}

InterfaceRegistry& interfaces() {
    // Process lifetime, like the runtime's other host tables: never destroyed, so a mod may hold a table it was given.
    static InterfaceRegistry* registry = [] {
        auto* r = new InterfaceRegistry;
        r->add_resolver(kNativeApi, kNativeApiVersion,
                        [](const void* context, void*) { return context; });
        // The optional NXP interfaces this runtime implements (issue #2). The
        // input gate always exists; capture answers only while a renderer is
        // bound, so a headless process never advertises it.
        // nxp.host: the runtime's identity as an interface (Trinity's NXP_INTERFACE_HOST). Always present, so a mod that
        // discovers its host by name does not depend on which of the optional services happen to be bound.
        r->add_resolver(::nxrt::nxmod::nxp::kHostName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::host_table(); });
        r->add_resolver(::nxrt::nxmod::nxp::kInputName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::input_table(); });
        r->add_resolver(::nxrt::nxmod::nxp::kCaptureName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::capture_table(); });
        // nxp.render is always present: it is host-owned parameters over the
        // renderer's existing grade, with no device state to bind.
        r->add_resolver(::nxrt::nxmod::nxp::kRenderName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::render_table(); });
        // nxp.notice is always present. Calls made through the NxModApi v7
        // `notice` function keep per-mod attribution; this table is the NXP
        // bridge and attributes its calls to "nxp".
        r->add_resolver(::nxrt::nxmod::nxp::kNoticeName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::notice_table(); });
        // nxp.graphics is always present: read-only state and frame timing,
        // with no device state that has to be bound first.
        r->add_resolver(::nxrt::nxmod::nxp::kGraphicsName, ::nxrt::nxmod::nxp::kVersion,
                        [](const void*, void*) -> const void* { return ::nxrt::nxmod::nxp::graphics_table(); });
        // EmblemWeave-owned extension interfaces (docs/MOD_INTERFACES.md). Each is owner-bound: the resolver returns
        // the table embedded in the loaded library's record, and NULL for a caller that is not an active mod.
        auto add_extension = [r](const char* name) {
            r->add_resolver(name, EMBLEMWEAVE_INTERFACE_VERSION,
                            [](const void* context, void* user) -> const void* {
                                return ::nxrt::services::modext::interface_for(
                                    static_cast<const NxModApi*>(context), static_cast<const char*>(user),
                                    EMBLEMWEAVE_INTERFACE_VERSION);
                            },
                            const_cast<char*>(name));
        };
        add_extension(EMBLEMWEAVE_EVENTS_NAME);
        add_extension(EMBLEMWEAVE_MODS_NAME);
        add_extension(EMBLEMWEAVE_SERVICES_NAME);
        add_extension(EMBLEMWEAVE_STORAGE_NAME);
        // One line as the table is built, so a start-up log names the optional interfaces this build actually
        // serves. A name in the binary proves nothing by itself: a resolver that was never added answers no mod.
        NXLOG_I("mods", "host interfaces: %s v%u, %s v%u, %s v%u, %s v%u, %s v%u, %s v%u",
                ::nxrt::nxmod::nxp::kHostName, ::nxrt::nxmod::nxp::kVersion,
                ::nxrt::nxmod::nxp::kInputName, ::nxrt::nxmod::nxp::kVersion,
                ::nxrt::nxmod::nxp::kCaptureName, ::nxrt::nxmod::nxp::kVersion,
                ::nxrt::nxmod::nxp::kRenderName, ::nxrt::nxmod::nxp::kVersion,
                ::nxrt::nxmod::nxp::kNoticeName, ::nxrt::nxmod::nxp::kVersion,
                ::nxrt::nxmod::nxp::kGraphicsName, ::nxrt::nxmod::nxp::kVersion);
        NXLOG_I("mods", "extension interfaces: %s v%u, %s v%u, %s v%u, %s v%u", EMBLEMWEAVE_EVENTS_NAME,
                EMBLEMWEAVE_INTERFACE_VERSION, EMBLEMWEAVE_MODS_NAME, EMBLEMWEAVE_INTERFACE_VERSION,
                EMBLEMWEAVE_SERVICES_NAME, EMBLEMWEAVE_INTERFACE_VERSION, EMBLEMWEAVE_STORAGE_NAME,
                EMBLEMWEAVE_INTERFACE_VERSION);
        return r;
    }();
    return *registry;
}

const void* get_interface(const NxModApi* api, const char* name, uint32_t version) {
    return interfaces().find(name, version, api);
}

}  // namespace nxrt::nxmod
