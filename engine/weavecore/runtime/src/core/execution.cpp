// SPDX-License-Identifier: GPL-3.0-or-later
// R1 stage 1: execution-mode selection and pure validation of the fixed-width continuation, wait and exception records.
// Nothing here runs in the default execution path; the records stay unused until a later R1 stage wires them into the scheduler.
#include "nxrt/execution.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <map>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/dispatch.h"
#include "nxrt/kernel.h"
#include "nxrt/memory.h"
#include "nxrt/nxmodule.h"

namespace nxrt::execution {
int checkpoint_poll_slow(::Ctx* ctx, uint64_t fn_entry, uint64_t resume_pc);
}

extern "C" uint32_t nx_checkpoint_request = 0;
extern "C" int nx_checkpoint_poll(::Ctx* c, uint64_t fn_entry, uint64_t resume_pc) {
    return nxrt::execution::checkpoint_poll_slow(c, fn_entry, resume_pc);
}

namespace nxrt::execution {
namespace {

constexpr uint8_t kFrameKindLast = static_cast<uint8_t>(FrameKind::Callback);
constexpr uint8_t kWaitKindLast = static_cast<uint8_t>(WaitKind::HleOp);
constexpr uint8_t kWaitStateLast = static_cast<uint8_t>(WaitState::Cancelled);
constexpr uint8_t kEhStateLast = static_cast<uint8_t>(EhState::Active);

std::string_view trim_ascii(std::string_view s) {
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r' || s.front() == '\n')) s.remove_prefix(1);
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r' || s.back() == '\n')) s.remove_suffix(1);
    return s;
}

char lower_ascii(char c) { return c >= 'A' && c <= 'Z' ? static_cast<char>(c - 'A' + 'a') : c; }

bool equals_ignore_case(std::string_view a, std::string_view b) {
    if (a.size() != b.size()) return false;
    for (size_t i = 0; i < a.size(); ++i)
        if (lower_ascii(a[i]) != lower_ascii(b[i])) return false;
    return true;
}

Validation fail(ValidationError error, uint32_t index, const char* detail) { return Validation{error, index, detail}; }
Validation ok() { return Validation{}; }

bool aligned4(uint64_t a) { return (a & 3u) == 0; }
bool aligned16(uint64_t a) { return (a & 15u) == 0; }
template <class T>
bool all_zero(const T* p, size_t n) {
    for (size_t i = 0; i < n; ++i)
        if (p[i] != 0) return false;
    return true;
}

Validation check_resume(uint64_t fn_entry, uint64_t resume_pc, ResumeSiteCheck resume, void* context) {
    if (resume && !resume(context, fn_entry, resume_pc))
        return fail(ValidationError::InvalidResumeSite, kNoRecordIndex, "resume point is not in the resume-site table");
    return ok();
}

bool call_site_relation(uint64_t call_pc, uint64_t resume_pc) {
    return call_pc != 0 && call_pc <= ~uint64_t{0} - 4 && resume_pc == call_pc + 4;
}

bool record_is_free(const WaitRecord& w) {
    return w.svc_pc == 0 && w.deadline_tick == 0 && w.word_addr == 0 && w.seq == 0 && w.result == 0 && w.op_state_addr == 0 &&
           w.op_state_size == 0 && w.op == 0 && w.phase == 0 && w.tag == 0 && w.handle_count == 0 && w.cancelled == 0;
}

bool eh_is_free(const EhRecord& e) {
    return e.fn_entry == 0 && e.cfa == 0 && e.landing_pc == 0 && e.exception == 0 && e.exception_type == 0 &&
           e.exception_object == 0 && e.exception_header == 0 && e.selector == 0 && e.flags == 0 &&
           e.reserved0 == 0 && e.reserved1 == 0 && e.reserved2 == 0 && e.reserved3 == 0;
}

}  // namespace

// ---- execution mode ----------------------------------------------------------------------------------------------------------

bool parse_mode(std::string_view text, Mode* out) {
    text = trim_ascii(text);
    Mode mode;
    if (equals_ignore_case(text, "legacy")) mode = Mode::Legacy;
    else if (equals_ignore_case(text, "resumable")) mode = Mode::Resumable;
    else return false;
    if (out) *out = mode;
    return true;
}

const char* mode_name(Mode mode) {
    switch (mode) {
        case Mode::Legacy: return "legacy";
        case Mode::Resumable: return "resumable";
    }
    return "legacy";
}

Mode configured_mode() {
    const std::string text = config_get_str(kModeSection, kModeKey, "legacy");
    Mode mode = Mode::Legacy;
    return parse_mode(text, &mode) ? mode : Mode::Legacy;
}

// ---- validation --------------------------------------------------------------------------------------------------------------

const char* validation_error_text(ValidationError error) {
    switch (error) {
        case ValidationError::None: return "ok";
        case ValidationError::InvalidKind: return "invalid record kind";
        case ValidationError::InvalidState: return "invalid record state";
        case ValidationError::InvalidFlags: return "reserved flags are not zero";
        case ValidationError::InvalidField: return "invalid record field";
        case ValidationError::NonZeroReserved: return "reserved bytes are not zero";
        case ValidationError::InvalidReference: return "invalid record reference";
        case ValidationError::InvalidStack: return "invalid continuation stack";
        case ValidationError::InvalidResumeSite: return "resume point is not a legal site";
    }
    return "unknown validation error";
}

Validation validate_exec_frame(const ExecFrame& frame, ResumeSiteCheck resume, void* context) {
    if (static_cast<uint16_t>(frame.kind) > kFrameKindLast)
        return fail(ValidationError::InvalidKind, kNoRecordIndex, "unknown frame kind");
    if (frame.flags != kNoFrameFlags)
        return fail(ValidationError::InvalidFlags, kNoRecordIndex, "frame flags must be zero in format version 1");
    if (frame.reserved0 != 0 || frame.reserved_tail != 0)
        return fail(ValidationError::NonZeroReserved, kNoRecordIndex, "frame reserved fields must be zero");
    if (frame.fn_entry == 0 || !aligned4(frame.fn_entry))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "fn_entry must be a non-zero 4-byte aligned guest address");
    if (frame.resume_pc == 0 || !aligned4(frame.resume_pc))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "resume_pc must be a non-zero 4-byte aligned guest address");
    if ((frame.spill_addr == 0) != (frame.spill_size == 0))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "spill_addr and spill_size must both be zero or both be set");
    if (frame.spill_addr != 0 && frame.spill_addr > ~uint64_t{0} - frame.spill_size)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "spill range overflows the guest address space");

    switch (frame.kind) {
        case FrameKind::Entry:
            if (frame.resume_pc != frame.fn_entry)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Entry frame must resume at fn_entry");
            if (frame.wait_index != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Entry frame cannot hold a wait record");
            break;
        case FrameKind::Call:
            if (!call_site_relation(frame.call_pc, frame.resume_pc) || !aligned4(frame.call_pc))
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Call frame must resume at call_pc + 4");
            if (frame.wait_index != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Call frame cannot hold a wait record");
            break;
        case FrameKind::Poll:
            if (frame.call_pc == 0 || !aligned4(frame.call_pc) || frame.resume_pc != frame.call_pc)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Poll frame must resume at its poll address");
            if (frame.wait_index != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Poll frame cannot hold a wait record");
            break;
        case FrameKind::SvcWait:
            if (!call_site_relation(frame.call_pc, frame.resume_pc) || !aligned4(frame.call_pc))
                return fail(ValidationError::InvalidField, kNoRecordIndex, "SvcWait frame must resume at svc_pc + 4");
            if (frame.wait_index == 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "SvcWait frame needs a wait record");
            break;
        case FrameKind::Callback:
            if (frame.call_pc == 0) {
                if (frame.resume_pc != frame.fn_entry)
                    return fail(ValidationError::InvalidField, kNoRecordIndex, "Callback frame at entry must resume at fn_entry");
            } else if (!call_site_relation(frame.call_pc, frame.resume_pc) || !aligned4(frame.call_pc)) {
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Callback frame called from a callback must resume at call_pc + 4");
            }
            if (frame.wait_index != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Callback frame cannot hold a wait record");
            break;
    }
    return check_resume(frame.fn_entry, frame.resume_pc, resume, context);
}

Validation validate_wait(const WaitRecord& w) {
    if (static_cast<uint16_t>(w.kind) > kWaitKindLast)
        return fail(ValidationError::InvalidKind, kNoRecordIndex, "unknown wait kind");
    if (static_cast<uint8_t>(w.state) > kWaitStateLast)
        return fail(ValidationError::InvalidState, kNoRecordIndex, "unknown wait state");
    if (w.cancelled > 1)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "cancelled must be 0 or 1");
    if (!all_zero(w.reserved, sizeof w.reserved))
        return fail(ValidationError::NonZeroReserved, kNoRecordIndex, "wait reserved bytes must be zero");
    if (w.handle_count > kMaxWaitHandles)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "handle_count exceeds the fixed handle array");
    if (!all_zero(w.handles + w.handle_count, kMaxWaitHandles - w.handle_count))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "unused wait handles must be zero");
    if (w.kind == WaitKind::None) {
        if (w.state != WaitState::Free)
            return fail(ValidationError::InvalidState, kNoRecordIndex, "wait kind None requires state Free");
        if (!record_is_free(w))
            return fail(ValidationError::InvalidField, kNoRecordIndex, "a Free wait record must be all zero");
        return ok();
    }
    if (w.state == WaitState::Free)
        return fail(ValidationError::InvalidState, kNoRecordIndex, "an active wait kind cannot be Free");
    if ((w.op_state_addr == 0) != (w.op_state_size == 0))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "op_state_addr and op_state_size must both be zero or both be set");
    if (w.op_state_addr != 0 && w.op_state_addr > ~uint64_t{0} - w.op_state_size)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "op_state range overflows the guest address space");
    if (w.svc_pc == 0 || !aligned4(w.svc_pc))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "wait svc_pc must be a non-zero 4-byte aligned guest address");
    if (w.state == WaitState::Queued && w.cancelled != 0)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "a Queued wait cannot be cancelled");
    if (w.state == WaitState::Cancelled && w.cancelled != 1)
        return fail(ValidationError::InvalidField, kNoRecordIndex, "Cancelled wait state needs the cancelled flag");

    switch (w.kind) {
        case WaitKind::Sleep:
            if (w.word_addr != 0 || w.handle_count != 0 || w.deadline_tick == 0 || w.deadline_tick == kInfiniteWaitDeadline)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "Sleep needs a finite deadline and no word or handles");
            break;
        case WaitKind::WaitSync:
            if (w.word_addr != 0 || w.handle_count == 0 || w.handle_count > kMaxWaitHandles)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "WaitSync needs 1..64 handles and no word");
            for (uint32_t i = 0; i < w.handle_count; ++i)
                if (w.handles[i] == 0)
                    return fail(ValidationError::InvalidField, kNoRecordIndex, "WaitSync handles must be non-zero");
            break;
        case WaitKind::Mutex:
        case WaitKind::ProcessWideKey:
        case WaitKind::Address:
            if (w.word_addr == 0 || w.handle_count != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "this wait needs a word address and no handles");
            break;
        case WaitKind::HleOp:
            if (w.handle_count != 0)
                return fail(ValidationError::InvalidField, kNoRecordIndex, "HleOp uses op_state memory, not wait handles");
            break;
        case WaitKind::None:
            break;
    }
    return ok();
}

Validation validate_eh(const EhRecord& e, ResumeSiteCheck resume, void* context) {
    if (static_cast<uint8_t>(e.state) > kEhStateLast)
        return fail(ValidationError::InvalidState, kNoRecordIndex, "unknown exception record state");
    if (e.flags != 0)
        return fail(ValidationError::InvalidFlags, kNoRecordIndex, "exception flags must be zero in format version 1");
    if (e.reserved0 != 0 || e.reserved1 != 0 || e.reserved2 != 0 || e.reserved3 != 0)
        return fail(ValidationError::NonZeroReserved, kNoRecordIndex, "exception reserved fields must be zero");
    if (e.state == EhState::Free) {
        if (!eh_is_free(e))
            return fail(ValidationError::InvalidField, kNoRecordIndex, "a Free exception record must be all zero");
        return ok();
    }
    if (e.fn_entry == 0 || !aligned4(e.fn_entry))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "exception fn_entry must be a non-zero 4-byte aligned guest address");
    if (e.cfa == 0 || !aligned16(e.cfa))
        return fail(ValidationError::InvalidField, kNoRecordIndex, "exception cfa must be a non-zero 16-byte aligned guest address");
    if (e.landing_pc != 0) {
        if (!aligned4(e.landing_pc))
            return fail(ValidationError::InvalidField, kNoRecordIndex, "exception landing_pc must be 4-byte aligned");
        if (Validation v = check_resume(e.fn_entry, e.landing_pc, resume, context); !v.ok()) return v;
    }
    if (e.exception == 0) {
        if (e.exception_type != 0 || e.exception_object != 0 || e.exception_header != 0 || e.selector != 0)
            return fail(ValidationError::InvalidField, kNoRecordIndex, "exception details require a non-zero exception pointer");
    } else if (e.selector != 0 && e.landing_pc == 0) {
        return fail(ValidationError::InvalidField, kNoRecordIndex, "a non-zero selector requires a landing pad");
    }
    return ok();
}

Validation validate_continuation(std::span<const ExecFrame> frames, std::span<const WaitRecord> waits,
                                 std::span<const EhRecord> ehs, ResumeSiteCheck resume, void* context) {
    if (frames.empty())
        return fail(ValidationError::InvalidStack, kNoRecordIndex, "a live continuation needs at least one frame");

    for (size_t i = 0; i < frames.size(); ++i) {
        if (Validation v = validate_exec_frame(frames[i], resume, context); !v.ok())
            return fail(v.error, static_cast<uint32_t>(i), v.detail);
    }
    for (size_t i = 0; i < waits.size(); ++i) {
        if (Validation v = validate_wait(waits[i]); !v.ok())
            return fail(v.error, static_cast<uint32_t>(i), v.detail);
    }
    for (size_t i = 0; i < ehs.size(); ++i) {
        if (Validation v = validate_eh(ehs[i], resume, context); !v.ok())
            return fail(v.error, static_cast<uint32_t>(i), v.detail);
    }

    // Frames below the top are suspended callers. Only the top frame can be an entry, a poll, or a waiting SVC.
    for (size_t i = 0; i + 1 < frames.size(); ++i) {
        const FrameKind k = frames[i].kind;
        if (k != FrameKind::Call && k != FrameKind::Callback)
            return fail(ValidationError::InvalidStack, static_cast<uint32_t>(i), "a non-top frame must be a Call or Callback frame");
    }

    // Track which wait and exception records are owned by a frame. O(n^2) is fine: a thread has a few frames and records.
    for (size_t i = 0; i < frames.size(); ++i) {
        const ExecFrame& f = frames[i];
        if (f.wait_index != 0) {
            const size_t slot = static_cast<size_t>(f.wait_index - 1);
            if (slot >= waits.size())
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "wait_index is outside the wait record array");
            const WaitRecord& w = waits[slot];
            if (w.state != WaitState::Queued && w.state != WaitState::Woken)
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(slot), "a SvcWait frame needs a Queued or Woken wait");
            if (w.svc_pc != f.call_pc)
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "SvcWait call_pc does not match the wait record svc_pc");
            for (size_t j = 0; j < i; ++j)
                if (frames[j].wait_index == f.wait_index)
                    return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "two frames reference the same wait record");
        }
        if (f.eh_index != 0) {
            const size_t slot = static_cast<size_t>(f.eh_index - 1);
            if (slot >= ehs.size())
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "eh_index is outside the exception record array");
            const EhRecord& e = ehs[slot];
            if (e.state != EhState::Active)
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(slot), "a frame references a Free exception record");
            if (e.fn_entry != f.fn_entry)
                return fail(ValidationError::InvalidReference, static_cast<uint32_t>(slot), "exception record belongs to another function frame");
            for (size_t j = 0; j < i; ++j)
                if (frames[j].eh_index == f.eh_index)
                    return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "two frames reference the same exception record");
        }
    }

    for (size_t i = 0; i < waits.size(); ++i) {
        if (waits[i].state == WaitState::Free) continue;
        bool referenced = false;
        for (const ExecFrame& f : frames) referenced = referenced || f.wait_index == static_cast<uint32_t>(i + 1);
        if (!referenced)
            return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "pending wait record is not referenced by any frame");
    }
    for (size_t i = 0; i < ehs.size(); ++i) {
        if (ehs[i].state == EhState::Free) continue;
        bool referenced = false;
        for (const ExecFrame& f : frames) referenced = referenced || f.eh_index == static_cast<uint32_t>(i + 1);
        if (!referenced)
            return fail(ValidationError::InvalidReference, static_cast<uint32_t>(i), "active exception record is not referenced by any frame");
    }
    return ok();
}

// ---- runtime checkpoint barrier, polling, lifecycle -------------------------------------------------------------------------
namespace {

constexpr size_t kMaxFrames = 256;

struct ThreadSlot {
    kernel::KThread* thread = nullptr;
    ::Ctx* ctx = nullptr;
    enum State : uint8_t { Running, Parked, UnsafeWait } state = Running;
    int wait_depth = 0;
    std::string wait_what;
    uint64_t parked_fn = 0, parked_resume = 0;
};
struct PendingRestored {
    uint32_t handle = 0;
    kernel::KThread* thread = nullptr;
};

std::mutex g_mu;
std::condition_variable g_cv;
std::mutex g_reg_mu;
std::vector<const NxCheckpointModule*> g_modules;
Mode g_mode = Mode::Legacy;
bool g_ready = false;
bool g_shutting_down = false;
bool g_stop_requested = false;
bool g_barrier_active = false;
uint32_t g_timeout_ms = 2000;
uint64_t g_event_seq = 0;
std::map<kernel::KThread*, ThreadSlot> g_slots;
std::vector<PendingRestored> g_pending_restored;
std::map<kernel::KThread*, std::vector<ExecFrame>> g_continuations;

std::string hx(uint64_t v) {
    char b[32];
    std::snprintf(b, sizeof b, "0x%llx", static_cast<unsigned long long>(v));
    return b;
}

void set_word(uint32_t v) { __atomic_store_n(&nx_checkpoint_request, v, __ATOMIC_RELEASE); }

void discard_pending_list(std::vector<PendingRestored>& pending) {
    for (PendingRestored& p : pending) {
        kernel::thread_discard_restored(p.handle);
    }
    pending.clear();
}

BarrierOutcome barrier_fail(std::string* err, BarrierStatus st, const std::string& why) {
    if (err) *err = why;
    return BarrierOutcome{st, why};
}

void release_barrier_locked() {
    g_barrier_active = false;
    if (!g_shutting_down && !g_stop_requested) set_word(0);
    ++g_event_seq;
    g_cv.notify_all();
}

}  // namespace

const char* barrier_status_text(BarrierStatus status) {
    switch (status) {
        case BarrierStatus::Unknown: return "unknown barrier result";
        case BarrierStatus::Quiesced: return "execution quiesced";
        case BarrierStatus::Busy: return "another checkpoint operation is active";
        case BarrierStatus::TimedOut: return "timed out waiting for guest threads to reach a checkpoint";
        case BarrierStatus::Unsafe: return "execution is in a state that cannot be suspended safely";
        case BarrierStatus::ShuttingDown: return "runtime is shutting down";
        case BarrierStatus::Unavailable: return "execution checkpointing is unavailable";
    }
    return "unknown barrier result";
}

bool resumable_enabled() { return runtime_mode() == Mode::Resumable; }

Mode runtime_mode() {
    std::lock_guard lk(g_mu);
    return g_mode;
}

void set_quiesce_timeout_ms(uint32_t ms) {
    std::lock_guard lk(g_mu);
    g_timeout_ms = ms == 0 ? 2000 : std::max<uint32_t>(1, std::min<uint32_t>(ms, 600000));
}

uint32_t quiesce_timeout_ms() {
    std::lock_guard lk(g_mu);
    return g_timeout_ms;
}

void on_runtime_init(Mode mode) {
    std::lock_guard lk(g_mu);
    g_mode = mode;
    g_ready = true;
    g_shutting_down = false;
    g_stop_requested = false;
    g_barrier_active = false;
    g_slots.clear();
    ++g_event_seq;
    set_word(0);
    g_cv.notify_all();
}

void on_runtime_shutdown_begin() {
    std::lock_guard lk(g_mu);
    g_shutting_down = true;
    g_stop_requested = true;
    set_word(2);
    ++g_event_seq;
    g_cv.notify_all();
}

void on_runtime_shutdown_complete() {
    std::lock_guard lk(g_mu);
    g_ready = false;
    g_barrier_active = false;
    g_shutting_down = false;
    g_stop_requested = true;   // keep any late poll unwinding until a new init
    g_slots.clear();
    ++g_event_seq;
    set_word(2);
    g_cv.notify_all();
}

bool register_thread(kernel::KThread& thread) {
    std::lock_guard lk(g_mu);
    if (g_barrier_active || g_shutting_down || g_stop_requested) return false;
    ThreadSlot& slot = g_slots[&thread];
    slot.thread = &thread;
    slot.ctx = &thread.ctx;
    slot.state = ThreadSlot::Running;
    slot.wait_depth = 0;
    slot.wait_what.clear();
    slot.parked_fn = slot.parked_resume = 0;
    ++g_event_seq;
    g_cv.notify_all();
    return true;
}

void unregister_thread(kernel::KThread& thread) {
    std::lock_guard lk(g_mu);
    g_slots.erase(&thread);
    g_continuations.erase(&thread);
    ++g_event_seq;
    g_cv.notify_all();
}

void note_wait_enter(kernel::KThread& thread, const char* what) {
    std::lock_guard lk(g_mu);
    auto it = g_slots.find(&thread);
    if (it == g_slots.end()) return;
    ++it->second.wait_depth;
    it->second.state = ThreadSlot::UnsafeWait;
    it->second.wait_what = what ? what : "kernel wait";
    ++g_event_seq;
    g_cv.notify_all();
}

void note_wait_leave(kernel::KThread& thread) {
    std::lock_guard lk(g_mu);
    auto it = g_slots.find(&thread);
    if (it == g_slots.end()) return;
    if (it->second.wait_depth > 0) --it->second.wait_depth;
    if (it->second.wait_depth == 0) {
        if (it->second.state == ThreadSlot::UnsafeWait) it->second.state = ThreadSlot::Running;
        it->second.wait_what.clear();
    }
    ++g_event_seq;
    g_cv.notify_all();
}

int checkpoint_poll_slow(::Ctx* ctx, uint64_t fn_entry, uint64_t resume_pc) {
    kernel::KThread* owner = kernel::current_thread();
    std::unique_lock lk(g_mu);
    ThreadSlot* slot = nullptr;
    if (owner) {
        auto it = g_slots.find(owner);
        if (it != g_slots.end()) slot = &it->second;
    }
    if (!slot) {
        for (auto& [key, s] : g_slots) {
            if (s.ctx == ctx || (s.thread && &s.thread->ctx == ctx)) {
                slot = &s;
                break;
            }
        }
    }
    if (!slot) return (g_stop_requested || g_shutting_down) ? 1 : 0;
    if (g_stop_requested || g_shutting_down) return 1;
    slot->state = ThreadSlot::Parked;
    slot->parked_fn = fn_entry;
    slot->parked_resume = resume_pc;
    slot->ctx = ctx;
    ++g_event_seq;
    g_cv.notify_all();
    // Stay parked for as long as the barrier is held: shutdown during a quiesced capture must not let guest threads
    // resume and mutate memory while capture callbacks read it. A failed quiesce releases the barrier (and sets the
    // abort word when shutting down), which wakes this wait and makes the thread unwind with 1.
    while (g_barrier_active) g_cv.wait(lk);
    slot->state = ThreadSlot::Running;
    slot->parked_fn = slot->parked_resume = 0;
    ++g_event_seq;
    g_cv.notify_all();
    return (g_shutting_down || g_stop_requested) ? 1 : 0;
}

BarrierOutcome quiesce_runtime(std::string* err) {
    std::unique_lock lk(g_mu);
    if (g_barrier_active)
        return barrier_fail(err, BarrierStatus::Busy, "another checkpoint operation is in progress");
    if (g_shutting_down)
        return barrier_fail(err, BarrierStatus::ShuttingDown, "runtime shutdown is in progress");
    if (!g_ready || g_mode != Mode::Resumable)
        return barrier_fail(err, BarrierStatus::Unavailable,
                            g_ready ? std::string("runtime execution mode is ") + mode_name(g_mode) +
                                          " (set [execution] mode = resumable)"
                                    : "runtime is not initialised");
    if (!mem::initialised())
        return barrier_fail(err, BarrierStatus::Unavailable, "guest memory is not initialised");
    if (g_stop_requested)
        return barrier_fail(err, BarrierStatus::Unsafe, "cooperative stop was requested");

    std::vector<const NxCheckpointModule*> modules;
    {
        std::lock_guard reg(g_reg_mu);
        modules = g_modules;
    }
    if (modules.empty())
        return barrier_fail(err, BarrierStatus::Unavailable, "no checkpoint-capable module is registered");
    for (const NxModule* m : nxmodules()) {
        bool covered = false;
        for (const NxCheckpointModule* c : modules) {
            if (c && c->module == m) {
                covered = true;
                break;
            }
        }
        if (!covered)
            return barrier_fail(err, BarrierStatus::Unsafe,
                                std::string("loaded module '") + (m && m->name ? m->name : "?") +
                                    "' was not lifted in checkpoint mode");
    }
    for (auto& [key, s] : g_slots) {
        if (!s.thread || s.thread->exited.load(std::memory_order_acquire)) continue;
        if (s.wait_depth > 0 || s.state == ThreadSlot::UnsafeWait) {
            const std::string why = std::string("thread '") + s.thread->name + "' is in " +
                                    (s.wait_what.empty() ? std::string("a kernel wait") : s.wait_what);
            return barrier_fail(err, BarrierStatus::Unsafe, why);
        }
        if (s.thread->ctx.in_import != nullptr)
            return barrier_fail(err, BarrierStatus::Unsafe,
                                std::string("thread '") + s.thread->name + "' is inside a host import call");
    }
    if (kernel::handle_has_non_thread_objects())
        return barrier_fail(err, BarrierStatus::Unsafe,
                            "non-thread kernel object handles cannot be checkpointed yet");

    g_barrier_active = true;
    set_word(1);
    ++g_event_seq;
    g_cv.notify_all();

    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(g_timeout_ms);
    uint64_t seen = g_event_seq;
    for (;;) {
        if (g_shutting_down) {
            release_barrier_locked();
            return barrier_fail(err, BarrierStatus::ShuttingDown, "runtime shutdown began while quiescing");
        }
        if (g_stop_requested) {
            release_barrier_locked();
            return barrier_fail(err, BarrierStatus::Unsafe, "cooperative stop was requested while quiescing");
        }
        bool all_parked = true;
        std::string unsafe_reason;
        for (auto& [key, s] : g_slots) {
            if (!s.thread || s.thread->exited.load(std::memory_order_acquire)) continue;
            if (s.wait_depth > 0 || s.state == ThreadSlot::UnsafeWait) {
                unsafe_reason = std::string("thread '") + s.thread->name + "' is in " +
                                (s.wait_what.empty() ? std::string("a kernel wait") : s.wait_what);
                break;
            }
            if (s.thread->ctx.in_import != nullptr) {
                unsafe_reason = std::string("thread '") + s.thread->name + "' is inside a host import call";
                break;
            }
            if (s.state != ThreadSlot::Parked) all_parked = false;
        }
        if (!unsafe_reason.empty()) {
            release_barrier_locked();
            return barrier_fail(err, BarrierStatus::Unsafe, unsafe_reason);
        }
        if (all_parked) {
            if (err) err->clear();
            return BarrierOutcome{BarrierStatus::Quiesced, "all guest threads are parked at checkpoint polls"};
        }
        if (std::chrono::steady_clock::now() >= deadline) {
            release_barrier_locked();
            return barrier_fail(err, BarrierStatus::TimedOut,
                                "guest threads did not reach a checkpoint poll within " + std::to_string(g_timeout_ms) + " ms");
        }
        g_cv.wait_until(lk, deadline, [&] { return g_event_seq != seen; });
        seen = g_event_seq;
    }
}

void resume_runtime() {
    std::lock_guard lk(g_mu);
    if (!g_barrier_active) return;
    release_barrier_locked();
}

void request_cooperative_stop() {
    std::lock_guard lk(g_mu);
    g_stop_requested = true;
    set_word(2);
    ++g_event_seq;
    g_cv.notify_all();
}

// ---- module registry and guest frame reconstruction -------------------------------------------------------------------------
namespace {

bool module_has_fn(const NxModule* m, uint64_t addr) {
    if (!m || !m->fns || m->nfns <= 0) return false;
    int lo = 0, hi = m->nfns - 1;
    while (lo <= hi) {
        const int mid = lo + (hi - lo) / 2;
        if (m->fns[mid].addr == addr) return m->fns[mid].fn != nullptr;
        if (m->fns[mid].addr < addr) lo = mid + 1;
        else hi = mid - 1;
    }
    return false;
}

bool cfi_lookup_row(const NxEh* eh, uint64_t pc, const NxFde** out_fde, uint32_t* out_row) {
    if (!eh || !eh->fdes || eh->nfdes <= 0 || !eh->rows) return false;
    int lo = 0, hi = eh->nfdes - 1, fi = -1;
    while (lo <= hi) {
        const int mid = lo + (hi - lo) / 2;
        if (eh->fdes[mid].start <= pc) { fi = mid; lo = mid + 1; }
        else hi = mid - 1;
    }
    if (fi < 0) return false;
    const NxFde& fde = eh->fdes[fi];
    if (pc >= fde.end) return false;
    if (fde.row_count == 0) return false;
    const uint32_t first = fde.row_first, count = fde.row_count;
    int rlo = 0, rhi = static_cast<int>(count) - 1, row = -1;
    while (rlo <= rhi) {
        const int mid = rlo + (rhi - rlo) / 2;
        if (eh->rows[first + mid].pc <= pc) { row = mid; rlo = mid + 1; }
        else rhi = mid - 1;
    }
    if (row < 0) return false;
    if (out_fde) *out_fde = &fde;
    if (out_row) *out_row = first + static_cast<uint32_t>(row);
    return true;
}

std::vector<const NxCheckpointModule*> module_snapshot() {
    std::lock_guard lk(g_reg_mu);
    return g_modules;
}

bool find_cfi_desc(uint64_t fn_entry, uint64_t pc, const NxCheckpointModule** out_desc, const NxFde** out_fde,
                   uint32_t* out_row) {
    for (const NxCheckpointModule* d : module_snapshot()) {
        if (!d || !d->eh) continue;
        const NxFde* fde = nullptr;
        uint32_t row = 0;
        if (!cfi_lookup_row(d->eh, pc, &fde, &row)) continue;
        if (d->module) {
            if (!module_has_fn(d->module, fn_entry)) continue;
        } else {
            if (fde->start != fn_entry) continue;   // stand-alone fixture: function entry = its FDE start
        }
        if (out_desc) *out_desc = d;
        if (out_fde) *out_fde = fde;
        if (out_row) *out_row = row;
        return true;
    }
    return false;
}

bool lookup_site(uint64_t resume_pc, uint64_t fn_required, const NxCheckpointModule** out_desc,
                 const NxCheckpointSite** out_site) {
    for (const NxCheckpointModule* d : module_snapshot()) {
        if (!d || !d->sites || d->nsites <= 0) continue;
        int lo = 0, hi = d->nsites - 1;
        while (lo <= hi) {
            const int mid = lo + (hi - lo) / 2;
            const NxCheckpointSite& s = d->sites[mid];
            if (s.resume_pc == resume_pc) {
                if (fn_required != 0 && s.fn_entry != fn_required) { lo = mid + 1; continue; }
                if (out_desc) *out_desc = d;
                if (out_site) *out_site = &s;
                return true;
            }
            if (s.resume_pc < resume_pc) lo = mid + 1;
            else hi = mid - 1;
        }
    }
    return false;
}

bool known_function_entry(uint64_t fn_entry) {
    const NxCheckpointModule* d = nullptr;
    const NxFde* fde = nullptr;
    uint32_t row = 0;
    return find_cfi_desc(fn_entry, fn_entry, &d, &fde, &row);
}

bool resume_site_check_impl(void*, uint64_t fn_entry, uint64_t resume_pc) {
    if (resume_pc == fn_entry) return known_function_entry(fn_entry);
    const NxCheckpointModule* d = nullptr;
    const NxCheckpointSite* s = nullptr;
    return lookup_site(resume_pc, fn_entry, &d, &s) && s->resume_pc == s->call_pc + 4;
}

bool read_guest_u64(uint64_t addr, uint64_t* out) {
    if (addr == 0 || !mem::is_mapped(addr, 8)) return false;
    std::memcpy(out, reinterpret_cast<const void*>(addr), 8);
    return true;
}

bool build_frames(const ::Ctx& top_ctx, uint64_t top_fn, uint64_t top_resume, std::vector<ExecFrame>* out,
                  std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    std::vector<ExecFrame> rev;
    ::Ctx regs = top_ctx;
    regs.in_import = nullptr;
    if (top_resume == top_fn) {
        if (!known_function_entry(top_fn)) return fail("checkpoint entry function has no registered unwind table");
        ExecFrame f;
        f.fn_entry = top_fn;
        f.resume_pc = top_fn;
        f.call_pc = 0;
        f.kind = FrameKind::Entry;
        rev.push_back(f);
    } else {
        const NxCheckpointModule* d = nullptr;
        const NxCheckpointSite* s = nullptr;
        if (!lookup_site(top_resume, top_fn, &d, &s))
            return fail("checkpoint poll location " + hx(top_resume) + " in function " + hx(top_fn) +
                        " is not a registered resume site");
        if (s->resume_pc != s->call_pc + 4 || s->call_pc == 0) return fail("checkpoint site has an invalid call/resume pair");
        ExecFrame f;
        f.fn_entry = top_fn;
        f.resume_pc = top_resume;
        f.call_pc = s->call_pc;
        f.kind = FrameKind::Call;
        rev.push_back(f);
    }
    uint64_t current_pc = top_resume == top_fn ? top_fn : top_resume;
    for (;;) {
        if (rev.size() > kMaxFrames) return fail("guest call chain is deeper than the checkpoint frame limit");
        const ExecFrame& f = rev.back();
        const NxCheckpointModule* desc = nullptr;
        const NxFde* fde = nullptr;
        uint32_t row_index = 0;
        if (!find_cfi_desc(f.fn_entry, current_pc, &desc, &fde, &row_index))
            return fail("no unwind CFI row covers checkpoint PC in function 0x" + std::to_string(f.fn_entry));
        const NxCfiRow& row = desc->eh->rows[row_index];
        uint64_t base = 0;
        if (row.cfa_reg == 31) base = regs.x[31];
        else if (row.cfa_reg <= 30) base = regs.x[row.cfa_reg];
        else return fail("CFI CFA register is not an integer register");
        const __int128 cfa128 = static_cast<__int128>(base) + static_cast<int64_t>(row.cfa_off);
        if (cfa128 <= 0 || cfa128 > static_cast<__int128>(UINT64_MAX)) return fail("CFI CFA is outside the guest address space");
        const uint64_t cfa = static_cast<uint64_t>(cfa128);
        if ((cfa & 15u) != 0) return fail("CFI CFA is not 16-byte aligned");
        ::Ctx caller = regs;
        for (uint32_t i = 0; i < row.nsaved; ++i) {
            const NxCfiSaved& sv = desc->eh->saved[row.saved_first + i];
            const int64_t at = static_cast<int64_t>(cfa) + sv.off;
            if (at < 0) return fail("CFI saved-register location is outside the guest address space");
            uint64_t val = 0;
            if (!read_guest_u64(static_cast<uint64_t>(at), &val))
                return fail("CFI saved-register location is not mapped readable guest memory");
            if (sv.reg <= 30) caller.x[sv.reg] = val;
            else if (sv.reg >= 64 && sv.reg <= 95) caller.v[sv.reg - 64].d[0] = val;
            else return fail("CFI saved-register index is invalid");
        }
        caller.x[31] = cfa;
        caller.in_import = nullptr;
        const uint64_t caller_pc = caller.x[30];
        if (caller_pc == kRootReturnAddress) break;
        const NxCheckpointModule* cdesc = nullptr;
        const NxCheckpointSite* site = nullptr;
        if (!lookup_site(caller_pc, 0, &cdesc, &site))
            return fail("unwound guest return address 0x" + std::to_string(caller_pc) +
                        " is not a registered checkpoint resume site");
        if (site->resume_pc != site->call_pc + 4 || site->call_pc == 0)
            return fail("unwound checkpoint site has an invalid call/resume pair");
        ExecFrame caller_frame;
        caller_frame.fn_entry = site->fn_entry;
        caller_frame.resume_pc = site->resume_pc;
        caller_frame.call_pc = site->call_pc;
        caller_frame.kind = FrameKind::Call;
        rev.push_back(caller_frame);
        regs = caller;
        current_pc = caller_pc;
        if (!find_cfi_desc(site->fn_entry, current_pc, &cdesc, &fde, &row_index))
            return fail("unwound caller has no unwind CFI row at its resume site");
    }
    std::reverse(rev.begin(), rev.end());
    const Validation v = validate_continuation(rev, {}, {}, &resume_site_check_impl, nullptr);
    if (!v.ok()) return fail(std::string("reconstructed continuation is invalid: ") + validation_error_text(v.error) + " (" + v.detail + ")");
    *out = std::move(rev);
    return true;
}

bool run_frames(kernel::KThread& t, const std::vector<ExecFrame>& frames) {
    for (int i = static_cast<int>(frames.size()) - 1; i >= 0; --i) {
        const ExecFrame& f = frames[static_cast<size_t>(i)];
        if (f.kind == FrameKind::Entry) {
            dispatch_call(&t.ctx, f.fn_entry);
        } else if (f.kind == FrameKind::Call) {
            const NxCheckpointModule* d = nullptr;
            const NxCheckpointSite* s = nullptr;
            if (!lookup_site(f.resume_pc, f.fn_entry, &d, &s) || !d->resume)
                nxrt::trap("restored frame has no resume dispatcher", f.resume_pc);
            d->resume(&t.ctx, f.fn_entry, f.resume_pc);
        } else {
            nxrt::trap("restored frame kind is not resumable", f.resume_pc);
        }
        if (i > 0 && t.ctx.x[30] != frames[static_cast<size_t>(i - 1)].resume_pc)
            nxrt::trap("restored frame returned to an unexpected guest address", t.ctx.x[30]);
    }
    return true;
}

}  // namespace

bool register_checkpoint_module(const NxCheckpointModule* module, std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    if (!module) return fail("checkpoint module descriptor is null");
    if (!module->name || !*module->name) return fail("checkpoint module descriptor needs a name");
    if (!module->eh) return fail("checkpoint module descriptor needs unwind tables (NxEh)");
    if (!module->resume) return fail("checkpoint module descriptor needs a resume dispatcher");
    if (module->nsites < 0) return fail("checkpoint module has a negative site count");
    if (module->nsites > 0 && !module->sites) return fail("checkpoint module has sites but no site table");
    for (int i = 0; i < module->nsites; ++i) {
        const NxCheckpointSite& s = module->sites[i];
        if (s.fn_entry == 0 || (s.fn_entry & 3u) != 0 || s.call_pc == 0 || (s.call_pc & 3u) != 0 || s.resume_pc != s.call_pc + 4)
            return fail("checkpoint module has an invalid call/resume site");
        if (i > 0 && s.resume_pc <= module->sites[i - 1].resume_pc)
            return fail("checkpoint module site table is not strictly sorted by resume_pc");
        const NxFde* site_fde = nullptr;
        uint32_t site_row = 0;
        if (!cfi_lookup_row(module->eh, s.resume_pc, &site_fde, &site_row))
            return fail("checkpoint site resume_pc has no unwind CFI row");
        if (site_fde->start != s.fn_entry)
            return fail("checkpoint site resume_pc is outside the FDE of its fn_entry");
        const NxFde* call_fde = nullptr;
        uint32_t call_row = 0;
        if (!cfi_lookup_row(module->eh, s.call_pc, &call_fde, &call_row) || call_fde != site_fde)
            return fail("checkpoint site call_pc is not in the same function FDE as resume_pc");
        if (module->module && !module_has_fn(module->module, s.fn_entry))
            return fail("checkpoint site refers to a function not in its NxModule");
    }
    std::lock_guard lk(g_reg_mu);
    for (const NxCheckpointModule* d : g_modules) {
        if (d == module) return fail("checkpoint module descriptor is already registered");
        if (d && module->module && d->module == module->module)
            return fail("checkpoint module already has a descriptor for this NxModule");
        if (d && std::strcmp(d->name, module->name) == 0)
            return fail("checkpoint module name is already registered");
    }
    g_modules.push_back(module);
    return true;
}

void clear_checkpoint_modules() {
    std::lock_guard lk(g_reg_mu);
    g_modules.clear();
}

// ---- execution subsystem payload ---------------------------------------------------------------------------------------------
// Stable little-endian layout, version 1 (magic "EWEX"):
//   u32 magic, u32 version, u32 flags, u32 thread_count
//   per thread:
//     u64 id, entry, arg, stack_top, tls, tp_block, core_mask
//     u32 handle, i32 prio, i32 ideal_core, u32 name_len, u8 name[]
//     Ctx without the in_import host pointer: u64 x[32]; per v[0..31] u64 lo, u64 hi; u32 N,Z,C,V;
//       u64 fpcr,fpsr,tpidr,tpidrro,ex_addr,ex_val,ex_val_hi,ex_fail,fn,import_from; u8 in_import_null (=0)
//     u32 frame_count, per frame: u64 fn_entry,resume_pc,call_pc; u32 wait_index,eh_index;
//       u16 kind,flags; u32 reserved0; u64 spill_addr; u32 spill_size,reserved_tail
//     u32 wait_count (=0), u32 eh_count (=0)
namespace {
constexpr uint32_t kExecSnapMagic = 0x58455745;  // "EWEX" little-endian
constexpr uint32_t kExecSnapVersion = 1;

void ex_u16(std::vector<uint8_t>& o, uint16_t v) {
    o.push_back(static_cast<uint8_t>(v));
    o.push_back(static_cast<uint8_t>(v >> 8));
}
void ex_u32(std::vector<uint8_t>& o, uint32_t v) {
    for (int i = 0; i < 4; ++i) o.push_back(static_cast<uint8_t>(v >> (i * 8)));
}
void ex_u64(std::vector<uint8_t>& o, uint64_t v) {
    for (int i = 0; i < 8; ++i) o.push_back(static_cast<uint8_t>(v >> (i * 8)));
}
void ex_bytes(std::vector<uint8_t>& o, const void* p, std::size_t n) {
    const auto* b = static_cast<const uint8_t*>(p);
    o.insert(o.end(), b, b + n);
}
struct ExReader {
    const uint8_t* p = nullptr;
    std::size_t n = 0, pos = 0;
    explicit ExReader(const std::vector<uint8_t>& v) : p(v.data()), n(v.size()) {}
    std::size_t left() const { return pos <= n ? n - pos : 0; }
    bool bytes(std::size_t len, const uint8_t** out) {
        if (left() < len) return false;
        if (out) *out = p + pos;
        pos += len;
        return true;
    }
    bool u8(uint8_t* out) { if (left() < 1) return false; *out = p[pos++]; return true; }
    bool u16(uint16_t* out) {
        if (left() < 2) return false;
        *out = static_cast<uint16_t>(p[pos]) | (static_cast<uint16_t>(p[pos + 1]) << 8);
        pos += 2;
        return true;
    }
    bool u32(uint32_t* out) {
        if (left() < 4) return false;
        *out = static_cast<uint32_t>(p[pos]) | (static_cast<uint32_t>(p[pos + 1]) << 8) |
               (static_cast<uint32_t>(p[pos + 2]) << 16) | (static_cast<uint32_t>(p[pos + 3]) << 24);
        pos += 4;
        return true;
    }
    bool i32(int32_t* out) {
        uint32_t v = 0;
        if (!u32(&v)) return false;
        *out = static_cast<int32_t>(v);
        return true;
    }
    bool u64(uint64_t* out) {
        if (left() < 8) return false;
        uint64_t v = 0;
        for (int i = 7; i >= 0; --i) v = (v << 8) | p[pos + static_cast<std::size_t>(i)];
        pos += 8;
        *out = v;
        return true;
    }
};

void encode_ctx(std::vector<uint8_t>& o, const ::Ctx& c) {
    for (int i = 0; i < 32; ++i) ex_u64(o, c.x[i]);
    for (int i = 0; i < 32; ++i) {
        ex_u64(o, c.v[i].d[0]);
        ex_u64(o, c.v[i].d[1]);
    }
    ex_u32(o, c.N);
    ex_u32(o, c.Z);
    ex_u32(o, c.C);
    ex_u32(o, c.V);
    ex_u64(o, c.fpcr);
    ex_u64(o, c.fpsr);
    ex_u64(o, c.tpidr);
    ex_u64(o, c.tpidrro);
    ex_u64(o, c.ex_addr);
    ex_u64(o, c.ex_val);
    ex_u64(o, c.ex_val_hi);
    ex_u64(o, c.ex_fail);
    ex_u64(o, c.fn);
    ex_u64(o, c.import_from);
    o.push_back(0);   // in_import is a host pointer and is never serialized; capture requires it to be null
}

bool decode_ctx(ExReader& r, ::Ctx* c) {
    std::memset(c, 0, sizeof *c);
    for (int i = 0; i < 32; ++i)
        if (!r.u64(&c->x[i])) return false;
    for (int i = 0; i < 32; ++i) {
        if (!r.u64(&c->v[i].d[0]) || !r.u64(&c->v[i].d[1])) return false;
    }
    uint8_t marker = 1;
    if (!r.u32(&c->N) || !r.u32(&c->Z) || !r.u32(&c->C) || !r.u32(&c->V) || !r.u64(&c->fpcr) || !r.u64(&c->fpsr) ||
        !r.u64(&c->tpidr) || !r.u64(&c->tpidrro) || !r.u64(&c->ex_addr) || !r.u64(&c->ex_val) || !r.u64(&c->ex_val_hi) ||
        !r.u64(&c->ex_fail) || !r.u64(&c->fn) || !r.u64(&c->import_from) || !r.u8(&marker))
        return false;
    if (marker != 0) return false;
    c->in_import = nullptr;
    return true;
}

void encode_frame(std::vector<uint8_t>& o, const ExecFrame& f) {
    ex_u64(o, f.fn_entry);
    ex_u64(o, f.resume_pc);
    ex_u64(o, f.call_pc);
    ex_u32(o, f.wait_index);
    ex_u32(o, f.eh_index);
    ex_u16(o, static_cast<uint16_t>(f.kind));
    ex_u16(o, f.flags);
    ex_u32(o, f.reserved0);
    ex_u64(o, f.spill_addr);
    ex_u32(o, f.spill_size);
    ex_u32(o, f.reserved_tail);
}

bool decode_frame(ExReader& r, ExecFrame* f) {
    uint16_t kind = 0;
    if (!r.u64(&f->fn_entry) || !r.u64(&f->resume_pc) || !r.u64(&f->call_pc) || !r.u32(&f->wait_index) ||
        !r.u32(&f->eh_index) || !r.u16(&kind) || !r.u16(&f->flags) || !r.u32(&f->reserved0) || !r.u64(&f->spill_addr) ||
        !r.u32(&f->spill_size) || !r.u32(&f->reserved_tail))
        return false;
    f->kind = static_cast<FrameKind>(kind);
    return true;
}

bool frames_equal(const std::vector<ExecFrame>& a, const std::vector<ExecFrame>& b) {
    if (a.size() != b.size()) return false;
    for (size_t i = 0; i < a.size(); ++i) {
        const ExecFrame& x = a[i];
        const ExecFrame& y = b[i];
        if (x.fn_entry != y.fn_entry || x.resume_pc != y.resume_pc || x.call_pc != y.call_pc || x.wait_index != y.wait_index ||
            x.eh_index != y.eh_index || x.kind != y.kind || x.flags != y.flags || x.reserved0 != y.reserved0 ||
            x.spill_addr != y.spill_addr || x.spill_size != y.spill_size || x.reserved_tail != y.reserved_tail)
            return false;
    }
    return true;
}

struct CapturedThread {
    uint64_t id = 0, entry = 0, arg = 0, stack_top = 0, tls = 0, tp_block = 0, core_mask = 1;
    uint32_t handle = 0;
    int prio = 44, ideal_core = 0;
    std::string name;
    ::Ctx ctx{};
    uint64_t poll_fn = 0, poll_resume = 0;
    std::vector<ExecFrame> frames;
};

struct DecodedThread {
    kernel::ThreadRestoreInfo info;
    ::Ctx ctx{};
    std::vector<ExecFrame> frames;
};
}  // namespace

bool capture_state(std::vector<uint8_t>* payload, std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    if (!payload) return fail("no payload output");
    std::vector<CapturedThread> threads;
    {
        std::lock_guard lk(g_mu);
        if (!g_barrier_active)
            return fail("execution is not quiesced (the checkpoint barrier must be held)");
        if (g_shutting_down) return fail("runtime shutdown is in progress");
        if (kernel::handle_has_non_thread_objects())
            return fail("non-thread kernel object handles cannot be checkpointed yet");
        for (auto& [key, s] : g_slots) {
            if (!s.thread || s.thread->exited.load(std::memory_order_acquire)) continue;
            if (s.state != ThreadSlot::Parked || !s.ctx || !s.parked_fn)
                return fail("thread '" + s.thread->name + "' is not parked at a checkpoint poll");
            if (s.thread->ctx.in_import != nullptr)
                return fail("thread '" + s.thread->name + "' is inside a host import call");
            if (s.thread->handle == 0 || s.thread->handle == kernel::kPseudoCurrentThread ||
                s.thread->handle == kernel::kPseudoCurrentProcess)
                return fail("thread '" + s.thread->name + "' has no restorable guest handle");
            CapturedThread t;
            t.id = s.thread->id;
            t.entry = s.thread->entry;
            t.arg = s.thread->arg;
            t.stack_top = s.thread->stack_top;
            t.tls = s.thread->tls;
            t.tp_block = s.thread->tp_block;
            t.core_mask = s.thread->core_mask;
            t.handle = s.thread->handle;
            t.prio = s.thread->prio;
            t.ideal_core = s.thread->ideal_core;
            t.name = s.thread->name;
            t.ctx = *s.ctx;
            t.poll_fn = s.parked_fn;
            t.poll_resume = s.parked_resume;
            threads.push_back(std::move(t));
        }
    }
    std::sort(threads.begin(), threads.end(), [](const CapturedThread& a, const CapturedThread& b) { return a.id < b.id; });
    for (size_t i = 0; i < threads.size(); ++i) {
        if (i > 0 && threads[i].id == threads[i - 1].id) return fail("two live threads have the same id");
        CapturedThread& t = threads[i];
        std::string ferr;
        if (!build_frames(t.ctx, t.poll_fn, t.poll_resume, &t.frames, &ferr))
            return fail("thread '" + t.name + "' parked at fn " + hx(t.poll_fn) + " resume " + hx(t.poll_resume) +
                        " sp=" + hx(t.ctx.x[31]) + " x30=" + hx(t.ctx.x[30]) + ": " + ferr);
        if (t.frames.empty()) return fail("thread '" + t.name + "' has an empty continuation");
    }

    std::vector<uint8_t> out;
    out.reserve(64 + threads.size() * 512);
    ex_u32(out, kExecSnapMagic);
    ex_u32(out, kExecSnapVersion);
    ex_u32(out, 0);
    ex_u32(out, static_cast<uint32_t>(threads.size()));
    for (const CapturedThread& t : threads) {
        ex_u64(out, t.id);
        ex_u64(out, t.entry);
        ex_u64(out, t.arg);
        ex_u64(out, t.stack_top);
        ex_u64(out, t.tls);
        ex_u64(out, t.tp_block);
        ex_u64(out, t.core_mask);
        ex_u32(out, t.handle);
        ex_u32(out, static_cast<uint32_t>(t.prio));
        ex_u32(out, static_cast<uint32_t>(t.ideal_core));
        ex_u32(out, static_cast<uint32_t>(t.name.size()));
        ex_bytes(out, t.name.data(), t.name.size());
        encode_ctx(out, t.ctx);
        ex_u32(out, static_cast<uint32_t>(t.frames.size()));
        for (const ExecFrame& f : t.frames) encode_frame(out, f);
        ex_u32(out, 0);   // WaitRecord count: kernel waits are rejected, never captured
        ex_u32(out, 0);   // EhRecord count: catch activations are not checkpointed yet
    }
    *payload = std::move(out);
    return true;
}

bool restore_state(const std::vector<uint8_t>& payload, std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    ExReader r(payload);
    uint32_t magic = 0, version = 0, flags = 0, count = 0;
    if (!r.u32(&magic) || !r.u32(&version) || !r.u32(&flags) || !r.u32(&count))
        return fail("execution snapshot is truncated");
    if (magic != kExecSnapMagic) return fail("execution snapshot has an unknown magic");
    if (version != kExecSnapVersion) return fail("unsupported execution snapshot version " + std::to_string(version));
    if (flags != 0) return fail("execution snapshot has unsupported flags");
    if (count > 4096) return fail("execution snapshot has too many threads");

    std::vector<DecodedThread> threads;
    threads.reserve(count);
    for (uint32_t ti = 0; ti < count; ++ti) {
        DecodedThread t;
        kernel::ThreadRestoreInfo& m = t.info;
        uint32_t name_len = 0;
        if (!r.u64(&m.id) || !r.u64(&m.entry) || !r.u64(&m.arg) || !r.u64(&m.stack_top) || !r.u64(&m.tls) ||
            !r.u64(&m.tp_block) || !r.u64(&m.core_mask) || !r.u32(&m.handle) || !r.i32(&m.prio) || !r.i32(&m.ideal_core) ||
            !r.u32(&name_len))
            return fail("execution snapshot thread header is truncated");
        if (name_len > 256) return fail("execution snapshot thread name is too long");
        const uint8_t* nb = nullptr;
        if (!r.bytes(name_len, &nb)) return fail("execution snapshot thread name is truncated");
        m.name.assign(reinterpret_cast<const char*>(nb), name_len);
        if (m.id == 0) return fail("execution snapshot thread id is zero");
        if (m.handle < 0x10000 || m.handle == kernel::kPseudoCurrentThread || m.handle == kernel::kPseudoCurrentProcess)
            return fail("execution snapshot thread handle is invalid");
        for (const DecodedThread& p : threads) {
            if (p.info.id == m.id) return fail("execution snapshot has duplicate thread ids");
            if (p.info.handle == m.handle) return fail("execution snapshot has duplicate thread handles");
        }
        if (m.entry == 0 || (m.entry & 3u) != 0) return fail("execution snapshot thread entry is invalid");
        if (m.stack_top == 0 || (m.stack_top & 15u) != 0) return fail("execution snapshot thread stack top is invalid");
        if (m.core_mask == 0) return fail("execution snapshot thread core mask is zero");
        if (m.prio < 0 || m.prio > 63) return fail("execution snapshot thread priority is invalid");
        if (m.ideal_core < -1 || m.ideal_core > 15) return fail("execution snapshot thread ideal core is invalid");
        if (m.tls == 0 || m.tp_block == 0 || (m.tls & 7u) != 0 || (m.tp_block & 7u) != 0)
            return fail("execution snapshot thread TLS addresses are invalid");
        if (!decode_ctx(r, &t.ctx)) return fail("execution snapshot CPU context is truncated or carries a host pointer");
        if (t.ctx.N > 1 || t.ctx.Z > 1 || t.ctx.C > 1 || t.ctx.V > 1) return fail("execution snapshot CPU flags are invalid");
        if (t.ctx.x[31] == 0 || (t.ctx.x[31] & 15u) != 0) return fail("execution snapshot guest SP is not 16-byte aligned");

        uint32_t frame_count = 0;
        if (!r.u32(&frame_count) || frame_count == 0 || frame_count > kMaxFrames)
            return fail("execution snapshot frame count is invalid");
        t.frames.reserve(frame_count);
        for (uint32_t fi = 0; fi < frame_count; ++fi) {
            ExecFrame f;
            if (!decode_frame(r, &f)) return fail("execution snapshot frame is truncated");
            if (f.kind != FrameKind::Entry && f.kind != FrameKind::Call)
                return fail("execution snapshot frame kind is not resumable in format version 1");
            if (f.spill_addr != 0 || f.spill_size != 0) return fail("execution snapshot frame uses an unsupported spill area");
            if (f.kind == FrameKind::Entry && f.call_pc != 0)
                return fail("execution snapshot Entry frame has a non-zero call_pc");
            const Validation v = validate_exec_frame(f, &resume_site_check_impl, nullptr);
            if (!v.ok()) return fail(std::string("execution snapshot frame is invalid: ") + validation_error_text(v.error) + " (" + v.detail + ")");
            t.frames.push_back(f);
        }
        const Validation cont = validate_continuation(t.frames, {}, {}, &resume_site_check_impl, nullptr);
        if (!cont.ok())
            return fail(std::string("execution snapshot continuation is invalid: ") + validation_error_text(cont.error) + " (" + cont.detail + ")");
        uint32_t waits = 1, ehs = 1;
        if (!r.u32(&waits) || !r.u32(&ehs) || waits != 0 || ehs != 0)
            return fail("execution snapshot format version 1 supports no wait or exception records");
        threads.push_back(std::move(t));
    }
    if (r.left() != 0) return fail("execution snapshot has trailing bytes");

    // Reject restoration over live guest threads: their host stacks cannot be torn down safely. Fresh-process restore is required.
    {
        std::lock_guard lk(g_mu);
        if (g_shutting_down) return fail("runtime shutdown is in progress");
        for (auto& [key, s] : g_slots) {
            if (s.thread && !s.thread->exited.load(std::memory_order_acquire))
                return fail("live guest threads exist; use fresh-process restoration (native stacks cannot be replaced in place)");
        }
    }
    // Cross-check every stored continuation against the restored guest memory and CFI tables before mutating runtime objects.
    for (const DecodedThread& t : threads) {
        const ExecFrame& top = t.frames.back();
        const uint64_t poll_fn = top.fn_entry;
        const uint64_t poll_resume = top.kind == FrameKind::Entry ? top.fn_entry : top.resume_pc;
        std::vector<ExecFrame> walked;
        std::string werr;
        if (!build_frames(t.ctx, poll_fn, poll_resume, &walked, &werr))
            return fail("execution snapshot cannot be reconstructed from guest memory: " + werr);
        if (!frames_equal(walked, t.frames))
            return fail("execution snapshot continuation does not match guest stack/CFI state");
    }

    std::vector<PendingRestored> old_pending;
    {
        std::lock_guard lk(g_mu);
        for (auto& [key, s] : g_slots) {
            if (s.thread && !s.thread->exited.load(std::memory_order_acquire))
                return fail("live guest threads appeared during restoration");
        }
        old_pending.swap(g_pending_restored);
        for (PendingRestored& p : old_pending) g_continuations.erase(p.thread);
    }
    discard_pending_list(old_pending);

    std::vector<PendingRestored> created;
    auto rollback_created = [&] {
        {
            std::lock_guard lk(g_mu);
            for (PendingRestored& p : created) g_continuations.erase(p.thread);
        }
        for (auto it = created.rbegin(); it != created.rend(); ++it) kernel::thread_discard_restored(it->handle);
        created.clear();
    };
    for (const DecodedThread& td : threads) {
        std::string kerr;
        const uint32_t h = kernel::thread_restore(td.info, &kerr);
        if (h == 0) {
            rollback_created();
            return fail("could not restore guest thread object: " + kerr);
        }
        auto t = kernel::handle_as<kernel::KThread>(h);
        if (!t) {
            kernel::thread_discard_restored(h);
            rollback_created();
            return fail("restored guest thread handle did not resolve to a thread");
        }
        t->ctx = td.ctx;
        t->ctx.in_import = nullptr;
        {
            std::lock_guard lk(g_mu);
            g_continuations[t.get()] = td.frames;
        }
        created.push_back({h, t.get()});
    }
    {
        std::lock_guard lk(g_mu);
        g_pending_restored = created;
    }
    return true;
}

bool start_restored_threads(std::string* err) {
    auto fail = [&](const std::string& m) {
        if (err) *err = m;
        return false;
    };
    std::vector<PendingRestored> pending;
    {
        std::lock_guard lk(g_mu);
        if (g_barrier_active)
            return fail("the execution barrier is still quiesced; resume it before starting restored threads");
        if (g_shutting_down) return fail("runtime shutdown is in progress");
        pending.swap(g_pending_restored);
    }
    if (pending.empty()) return true;
    for (size_t i = 0; i < pending.size(); ++i) {
        const uint32_t rc = kernel::thread_start_restored(pending[i].handle);
        if (rc != kernel::kOk) {
            for (size_t j = i; j < pending.size(); ++j) {
                {
                    std::lock_guard lk(g_mu);
                    g_continuations.erase(pending[j].thread);
                }
                kernel::thread_discard_restored(pending[j].handle);
            }
            return fail("could not start restored guest thread (kernel result 0x" + std::to_string(rc) + ")");
        }
    }
    return true;
}

void run_thread_main(kernel::KThread& thread) {
    std::vector<ExecFrame> frames;
    bool restored = false;
    {
        std::lock_guard lk(g_mu);
        auto it = g_continuations.find(&thread);
        if (it != g_continuations.end()) {
            frames = std::move(it->second);
            g_continuations.erase(it);
            restored = true;
        }
    }
    if (restored) {
        (void)run_frames(thread, frames);
        return;
    }
    if (runtime_mode() == Mode::Resumable) {
        thread.ctx.x[30] = kRootReturnAddress;
        thread.ctx.in_import = nullptr;
    }
    dispatch_call(&thread.ctx, thread.entry);
}

}  // namespace nxrt::execution
