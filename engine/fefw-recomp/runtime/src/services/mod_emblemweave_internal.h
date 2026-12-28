// SPDX-License-Identifier: GPL-3.0-or-later
// Internal host side of the EmblemWeave extension interfaces (nxrt/mod_emblemweave.h).
// The public ABI lives in include/nxrt/mod_emblemweave.h; this header connects the interface registry, the mod loader
// and the unit tests to the process-lifetime extension manager in mod_emblemweave.cpp.
#pragma once

#include <cstdint>
#include <string>
#include <utility>
#include <vector>

struct NxModApi;

namespace nxrt::services::modext {

struct ResolveResult {
    std::vector<const NxModApi*> order;                        // runnable mods, dependencies before dependents
    std::vector<std::pair<const NxModApi*, std::string>> declined; // mods declined by resolution, with the reason
};

// get_interface resolver: returns this owner's table for name/version, or nullptr when api is not a bound, active mod
// or the name does not match one of the four tables.
const void* interface_for(const NxModApi* api, const char* name, uint32_t version);

// Loader hooks, called on the main thread.
void bind_owner(const NxModApi* api, const std::string& name, const std::string& dir);
void mark_early(const NxModApi* api, int rc);
void mark_started(const NxModApi* api, int rc);
// True when every required dependency of this mod is uniquely present and was started (its nxmod_init returned 0).
// If false and `reason` is non-null, *reason explains which requirement failed.
bool deps_ready(const NxModApi* api, std::string* reason);
void mark_declined(const NxModApi* api, const std::string& reason);
ResolveResult resolve_dependencies();
void withdraw(const NxModApi* api);
void emit_game_ready(uint32_t mod_count);
void emit_game_shutdown(uint32_t mod_count);
std::string identity_for(const NxModApi* api);
uint32_t version_for(const NxModApi* api); // declared version, or 0 when the mod declared none
int callback_errors_for(const NxModApi* api); // caught event filter/handler exceptions for this mod
std::string reason_for(const NxModApi* api);

// Test seam: creates a bound owner with its own NxModApi table (get_interface wired to the real registry) and no mod
// library behind it. The pointer stays valid until the process ends; reset_for_tests() unbinds every owner.
const NxModApi* add_test_owner(const char* name, const char* dir);
void reset_for_tests();

}  // namespace nxrt::services::modext
