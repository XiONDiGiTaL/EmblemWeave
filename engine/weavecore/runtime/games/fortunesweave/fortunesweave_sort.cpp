// SPDX-License-Identifier: GPL-3.0-or-later
// Fire Emblem: Fortune's Weave, the unit reorder's insert-after path (issue #143). f_710124f480 (main + 0x124f480) builds one
// 16-byte record per unit ({object, key, next}) and links each object after the object its `next` key resolves to. The tail
// check before that link compares the predecessor (x15) with the group head's last node (x16); when they match, the append path
// at 0x124f614 links the object at the tail without reading a next pointer.
//
// Two inputs reach the insert-after path with no next to store through:
//   - a self-referencing record (the `next` key resolves to the record's own object) for the list's tail: the unlink path
//     first makes the object's predecessor the last node (x16 = prev), so the tail check no longer matches, then 0x124f5d0
//     clears the object's next and 0x124f600 loads 0 into x13;
//   - a predecessor that belongs to another group (or a stale tail): the head's last node is not the predecessor, and the
//     predecessor's next is 0.
// In both cases 0x124f60c stores x14 at [x13 + 0x1a8], i.e. through the null next (the 0x1A8 fault). The site at 0x124f5f8 runs
// before the tail check: when the predecessor's next is 0 (or the predecessor is not readable), it points x15 at the head's last
// node (x16), so the check takes the existing append path and the null is never dereferenced. A normal predecessor (next != 0)
// is left alone.
#include "fortunesweave_game.h"

#include <cstdint>
#include <cstring>

#include "nxrt/abi.h"
#include "nxrt/hooks.h"
#include "nxrt/memory.h"

namespace nxrt::games::fortunesweave {
namespace {

constexpr uint64_t kSortTailCheck = 0x124f5f8;   // `cmp x16, x15` in f_710124f480
constexpr uint64_t kObjectNext = 0x1b0;

bool read64(uint64_t addr, uint64_t* out) {
    if (!addr || !mem::is_mapped(addr, sizeof *out)) return false;
    std::memcpy(out, reinterpret_cast<const void*>(addr), sizeof *out);
    return true;
}

}  // namespace

void sort_tail_guard(::Ctx* c, uint64_t, void*) {
    uint64_t next = 0;
    if (c->x[15] && read64(c->x[15] + kObjectNext, &next) && next) return;
    c->x[15] = c->x[16];
}

uint32_t sort_install(uint64_t base) {
    return hook_owned(hook_add_inline(base + kSortTailCheck, &sort_tail_guard), "game:sort");
}

}  // namespace nxrt::games::fortunesweave
