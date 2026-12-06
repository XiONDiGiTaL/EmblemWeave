// SPDX-License-Identifier: GPL-3.0-or-later
// Site hooks: the runtime half of the lifter's site lists (recomp nxrecomp/program.py load_sites). Lifted code calls
//   nx_site_inline(c, addr)          before the instruction at addr                       (kind inline)
//   nx_site_midhook(c, addr)         before the instruction at addr; nonzero = "handled"   (kind midhook)
//   nx_hook_entry(c, addr)           at the start of the function at addr; nonzero = "handled" (kind entryhook)
// "handled" means the hook did the work of the rest of the function (an entry hook: the whole function): the lifted function then
// returns at once, so the hook must leave the registers as a return from that function would (x0.. results, sp, callee-saved).
//
// The PC-feature code attaches to those sites by guest address:
//
//     uint32_t id = nxrt::hook_add_entry(0x7100123450, [](::Ctx* c, uint64_t addr, void* user) -> int { ...; return 1; });
//
// Several hooks may share one address; they run in registration order. For inline hooks all of them run. For entry and midhook hooks
// the chain stops at the first one that returns nonzero. A site with no hook registered does nothing (inline: nothing; entry and
// midhook: continue with the lifted function). Registration and removal are safe while guest threads run: lookups never lock and see
// either the old or the new table. A hook may add or remove hooks, including its own site's: the change is seen by the next call.
#pragma once
#include <cstddef>
#include <cstdint>

#include "nxrt/abi.h"

namespace nxrt {

using InlineHookFn = void (*)(::Ctx* c, uint64_t addr, void* user);
using SiteHookFn = int (*)(::Ctx* c, uint64_t addr, void* user);     // midhook and entry hooks: nonzero = handled

enum class HookKind : uint8_t { Inline = 0, Mid = 1, Entry = 2 };

// Each returns a hook id (nonzero), or 0 for a null function. Ids are never reused within a process.
uint32_t hook_add_inline(uint64_t addr, InlineHookFn fn, void* user = nullptr);
uint32_t hook_add_mid(uint64_t addr, SiteHookFn fn, void* user = nullptr);
uint32_t hook_add_entry(uint64_t addr, SiteHookFn fn, void* user = nullptr);
bool hook_remove(uint32_t id);                       // false for an unknown id
size_t hook_count();                                 // registered hooks
size_t hook_count_at(uint64_t addr, HookKind kind);
uint64_t hook_calls(uint32_t id);                    // times the hook was called (0 for an unknown id)
uint64_t hook_site_calls(HookKind kind);             // calls into nx_site_inline / nx_site_midhook / nx_hook_entry, hooked or not
void hooks_clear();                                  // tests: remove every hook and zero the counters (no guest thread may be inside a hook)

// ---------------------------------------------------------------------------------------------------------------
// Ownership and conflict diagnostics.
//
// Several hooks at one address are intentional and keep their registration order, so a chain is not a fault by itself. What was
// missing is attribution: nothing said which mod or subsystem changed the chain another one depends on. The owner label is
// optional, copied (never retained by pointer) and bounded, so an unlabelled hook keeps behaving exactly as before. Neither the
// call path nor the snapshot layout uses the label; only the diagnostic readers below do.
constexpr size_t kHookOwnerMax = 48;   // label bytes kept, including the terminating NUL

// Labels the hook for diagnostics; false for an unknown id. An empty or null label clears it. Labels longer than
// kHookOwnerMax-1 bytes are truncated rather than rejected. Info level: a site that now carries more than one hook logs the
// whole chain once, which is what makes a conflict attributable after the fact in the runtime log.
bool hook_set_owner(uint32_t id, const char* owner);
// Copies the label into `out` (always NUL-terminated when cap > 0) and returns its length; 0 for an unknown id or no label.
size_t hook_owner(uint32_t id, char* out, size_t cap);

// Labels a hook in the expression that registers it, for call sites that keep the id inline:
//     s.step_hook = hook_owned(hook_add_inline(base + kStepChoice, &hook_step_choice), "game:play");
// Returns the id unchanged; a registration that failed (id 0) is not labelled.
inline uint32_t hook_owned(uint32_t id, const char* owner) {
    if (id) hook_set_owner(id, owner);
    return id;
}

// A caller is about to add a hook at a site that other hooks already use: describes the clash once, at registration and before
// any of them can run. Returns the hooks already at the site (0: no clash, nothing logged, `out` left empty). `out` receives the
// chain with the new owner last ("modA -> modB"), bounded and NUL-terminated; a name that does not fit leaves it empty rather
// than truncated. The logged warning names the target, the kind, the owners and the order that decides. The chain order is the
// registration order, so with a deterministic loader (EmblemWeave loads mods in folder-name order) the same mod wins every run.
// This is a registration-time diagnostic: it takes the registration lock and must not be called from a hook or a frame callback.
size_t hook_note_conflict(uint64_t addr, HookKind kind, const char* new_owner, char* out, size_t cap);

struct HookChainInfo {
    uint64_t addr = 0;
    HookKind kind = HookKind::Inline;
    uint32_t count = 0;   // hooks at this site, run in registration order
};

// Sites that carry more than one hook of one kind. Fills up to `cap` entries and returns the number of sites found, which may be
// larger than `cap`. Read-only and lock-bounded: it takes the registration lock, so it is a diagnostics call, not a per-frame one.
size_t hook_conflicts(HookChainInfo* out, size_t cap);

// One line per conflicting site, in registration order, for a crash or diagnostics report:
//   site 0x000000007100123450 entry, 2 hooks: modA -> modB
// Writes at most cap bytes including the NUL and returns the written length; 0 when there is no conflict or cap is 0. A chain
// line that does not fit is dropped whole, so the text never ends in a partial line.
size_t hook_conflict_report(char* out, size_t cap);

}  // namespace nxrt
