// SPDX-License-Identifier: GPL-3.0-or-later
// R1 execution groundwork: fixed-width guest-memory records for a resumable guest thread and pure validation helpers.
//
// These records hold numbers only. They contain no host pointer, host lock, condition variable, exception object or container, so a
// snapshot can copy them as bytes. Array links use 1-based slot numbers and 0 means "none" (the block may move in guest memory).
//
// This is stage 1 of the R1 rollout. Nothing in the dispatcher, kernel, exception layer or lifter uses these records yet. The
// execution mode defaults to Legacy and the existing host-stack execution stays unchanged. Set [execution] mode = resumable
// (environment NXRT_EXECUTION_MODE) to opt in when a later stage has a resumable path ready.
#pragma once

#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <type_traits>
#include <vector>

#include "nxrt/abi.h"

namespace nxrt::kernel {
struct KThread;
}

namespace nxrt::execution {

// ---- execution mode ----------------------------------------------------------------------------------------------------------
// Legacy: the current native host-stack model (default). Resumable: the R1 guest-memory continuation model.
enum class Mode : uint8_t { Legacy = 0, Resumable = 1 };
constexpr const char* kModeSection = "execution";
constexpr const char* kModeKey = "mode";
// Parses "legacy" or "resumable" (ASCII case-insensitive, surrounding whitespace ignored). False for any other text.
bool parse_mode(std::string_view text, Mode* out);
const char* mode_name(Mode mode);
// Reads [execution] mode. The default is Legacy; an unknown value also stays on Legacy so a typo cannot enable R1 code.
Mode configured_mode();

// ---- fixed-width records -----------------------------------------------------------------------------------------------------
constexpr uint32_t kRecordFormatVersion = 1;
constexpr uint32_t kMaxWaitHandles = 64;
constexpr uint64_t kInfiniteWaitDeadline = ~uint64_t{0};

// How a continuation frame is positioned. Entry: at a function entry (or the thread root). Call: a caller suspended after a call.
// Poll: parked before a poll's instruction. SvcWait: waiting in an SVC or resumable HLE operation. Callback: a host-requested
// guest callback frame, at its entry or suspended after a call.
enum class FrameKind : uint16_t { Entry = 0, Call = 1, Poll = 2, SvcWait = 3, Callback = 4 };

// All flags are reserved in format version 1 and must be zero. Later versions can define bits without moving fields.
constexpr uint16_t kNoFrameFlags = 0;

// One continuation frame. The thread's frames form a stack from caller to callee; the last entry is the running or waiting
// function. `fn_entry` plus `resume_pc` is the exact continuation (Ctx has no PC). `wait_index` and `eh_index` are 1-based
// slots in the thread's WaitRecord and EhRecord arrays, or 0 for none.
struct ExecFrame {
    uint64_t fn_entry = 0;        // lifted function that contains resume_pc
    uint64_t resume_pc = 0;       // legal resume point (or poll / landing pad) inside fn_entry
    uint64_t call_pc = 0;         // guest call, SVC, or poll address; 0 for a root Entry frame
    uint32_t wait_index = 0;      // active WaitRecord slot (1..), 0 = none; non-zero only for SvcWait
    uint32_t eh_index = 0;        // active EhRecord slot (1..), 0 = none
    FrameKind kind = FrameKind::Entry;
    uint16_t flags = kNoFrameFlags;
    uint32_t reserved0 = 0;       // explicit padding: zero
    uint64_t spill_addr = 0;      // optional guest scratch; both spill fields are zero or both are non-zero
    uint32_t spill_size = 0;
    uint32_t reserved_tail = 0;   // zero
};

enum class WaitKind : uint16_t { None = 0, Sleep = 1, WaitSync = 2, Mutex = 3, ProcessWideKey = 4, Address = 5, HleOp = 6 };
enum class WaitState : uint8_t { Free = 0, Queued = 1, Woken = 2, Completed = 3, Cancelled = 4 };

// One pending or completed kernel/HLE wait. `deadline_tick` is a console tick, never a host clock value; UINT64_MAX means no
// deadline. `handles` is used by WaitSync only (the first handle_count entries are non-zero, the rest are zero). A Free record
// is all zero bytes.
struct WaitRecord {
    uint64_t svc_pc = 0;             // guest call or SVC instruction address
    uint64_t deadline_tick = 0;      // console ticks; kInfiniteWaitDeadline for no deadline
    uint64_t word_addr = 0;          // guest mutex, key or address word
    uint64_t seq = 0;                // enqueue order for priority/FIFO tie breaks
    uint64_t result = 0;             // result code or selected handle index
    uint64_t op_state_addr = 0;      // guest memory of a multi-step HLE/SVC operation; 0 with op_state_size
    uint64_t op_state_size = 0;
    uint32_t op = 0;                 // stable non-zero SVC number or operation id
    WaitKind kind = WaitKind::None;
    uint16_t phase = 0;              // operation-defined phase (for example PWK wait, then mutex re-acquire)
    uint32_t tag = 0;                // mutex tag or operation tag
    uint32_t handle_count = 0;       // 0..kMaxWaitHandles; non-zero only for WaitSync
    uint32_t handles[kMaxWaitHandles] = {};
    WaitState state = WaitState::Free;
    uint8_t cancelled = 0;           // 0 or 1
    uint8_t reserved[6] = {};        // zero
};

// A catch activation in guest memory (`nx_catch_call`'s serializable replacement). The NxEh/CFI tables still choose landing
// pads; `landing_pc` is the selected pad (0 while none is selected). Exception fields are numeric guest addresses/codes and are
// zero when no exception state is attached. A Free record is all zero bytes.
enum class EhState : uint8_t { Free = 0, Active = 1 };

struct EhRecord {
    uint64_t fn_entry = 0;           // lifted function that owns this catch activation
    uint64_t cfa = 0;                // guest CFA (SP at function entry), 16-byte aligned
    uint64_t landing_pc = 0;         // selected landing pad; 0 = none yet
    uint64_t exception = 0;          // _Unwind_Exception* (guest address), 0 = none in flight
    uint64_t exception_type = 0;     // typeinfo guest address; 0 = catch(...), foreign or none
    uint64_t exception_object = 0;   // thrown object guest address, 0 = none
    uint64_t exception_header = 0;   // __cxa_exception header guest address, 0 = none
    uint64_t selector = 0;           // landing selector (signed value in a uint64_t); 0 = cleanup or none
    uint32_t reserved0 = 0;          // zero
    EhState state = EhState::Free;
    uint8_t reserved1 = 0;           // zero
    uint16_t flags = 0;              // reserved: zero in format version 1
    uint32_t reserved2 = 0;          // zero
    uint32_t reserved3 = 0;          // zero
};

static_assert(sizeof(FrameKind) == 2 && sizeof(WaitKind) == 2 && sizeof(WaitState) == 1 && sizeof(EhState) == 1);
static_assert(sizeof(ExecFrame) == 56, "ExecFrame must stay 56 bytes");
static_assert(offsetof(ExecFrame, fn_entry) == 0);
static_assert(offsetof(ExecFrame, resume_pc) == 8);
static_assert(offsetof(ExecFrame, call_pc) == 16);
static_assert(offsetof(ExecFrame, wait_index) == 24);
static_assert(offsetof(ExecFrame, eh_index) == 28);
static_assert(offsetof(ExecFrame, kind) == 32);
static_assert(offsetof(ExecFrame, flags) == 34);
static_assert(offsetof(ExecFrame, reserved0) == 36);
static_assert(offsetof(ExecFrame, spill_addr) == 40);
static_assert(offsetof(ExecFrame, spill_size) == 48);
static_assert(offsetof(ExecFrame, reserved_tail) == 52);
static_assert(sizeof(WaitRecord) == 336, "WaitRecord must stay 336 bytes");
static_assert(offsetof(WaitRecord, svc_pc) == 0 && offsetof(WaitRecord, deadline_tick) == 8 && offsetof(WaitRecord, word_addr) == 16);
static_assert(offsetof(WaitRecord, seq) == 24 && offsetof(WaitRecord, result) == 32 && offsetof(WaitRecord, op_state_addr) == 40);
static_assert(offsetof(WaitRecord, op_state_size) == 48 && offsetof(WaitRecord, op) == 56 && offsetof(WaitRecord, kind) == 60);
static_assert(offsetof(WaitRecord, phase) == 62 && offsetof(WaitRecord, tag) == 64 && offsetof(WaitRecord, handle_count) == 68);
static_assert(offsetof(WaitRecord, handles) == 72 && offsetof(WaitRecord, state) == 328 && offsetof(WaitRecord, cancelled) == 329);
static_assert(offsetof(WaitRecord, reserved) == 330);
static_assert(sizeof(EhRecord) == 80, "EhRecord must stay 80 bytes");
static_assert(offsetof(EhRecord, fn_entry) == 0 && offsetof(EhRecord, cfa) == 8 && offsetof(EhRecord, landing_pc) == 16);
static_assert(offsetof(EhRecord, exception) == 24 && offsetof(EhRecord, exception_type) == 32);
static_assert(offsetof(EhRecord, exception_object) == 40 && offsetof(EhRecord, exception_header) == 48);
static_assert(offsetof(EhRecord, selector) == 56 && offsetof(EhRecord, reserved0) == 64);
static_assert(offsetof(EhRecord, state) == 68 && offsetof(EhRecord, reserved1) == 69 && offsetof(EhRecord, flags) == 70);
static_assert(offsetof(EhRecord, reserved2) == 72 && offsetof(EhRecord, reserved3) == 76);
static_assert(std::is_trivially_copyable_v<ExecFrame> && std::is_standard_layout_v<ExecFrame>);
static_assert(std::is_trivially_copyable_v<WaitRecord> && std::is_standard_layout_v<WaitRecord>);
static_assert(std::is_trivially_copyable_v<EhRecord> && std::is_standard_layout_v<EhRecord>);

// ---- validation --------------------------------------------------------------------------------------------------------------
enum class ValidationError : uint8_t {
    None = 0,
    InvalidKind,
    InvalidState,
    InvalidFlags,
    InvalidField,
    NonZeroReserved,
    InvalidReference,
    InvalidStack,
    InvalidResumeSite,
};
constexpr uint32_t kNoRecordIndex = 0xFFFFFFFFu;

struct Validation {
    ValidationError error = ValidationError::None;
    uint32_t index = kNoRecordIndex;   // slot in the array named by the call (frame, wait or eh); kNoRecordIndex when not tied to a slot
    const char* detail = "";
    bool ok() const { return error == ValidationError::None; }
};
const char* validation_error_text(ValidationError error);

// Checks whether (fn_entry, resume_pc) is a legal generated resume point. A later stage supplies the table from the lifted
// modules. A null callback skips the site check; the structural checks still run.
using ResumeSiteCheck = bool (*)(void* context, uint64_t fn_entry, uint64_t resume_pc);

// Self-contained checks of one frame, including its kind's resume-point relation and spill fields. It does not check that
// wait_index / eh_index fit their arrays; validate_continuation() does. `resume` is optional.
Validation validate_exec_frame(const ExecFrame& frame, ResumeSiteCheck resume = nullptr, void* context = nullptr);
Validation validate_wait(const WaitRecord& record);
// `resume`, when given, also checks that a non-zero landing_pc is a legal resume site in fn_entry.
Validation validate_eh(const EhRecord& record, ResumeSiteCheck resume = nullptr, void* context = nullptr);
// Validates a live, non-exited thread's whole continuation: every record, the frame stack shape, slot references, and that no
// pending wait or active catch activation is orphaned. An empty frame stack is invalid (an exited thread has no continuation).
Validation validate_continuation(std::span<const ExecFrame> frames, std::span<const WaitRecord> waits,
                                 std::span<const EhRecord> ehs, ResumeSiteCheck resume = nullptr, void* context = nullptr);

// ---- cooperative execution checkpoint (R1 stage 2) --------------------------------------------------------------------------
// The resumable path requires modules lifted with GameConfig.checkpoint (entry/call-return polls and resume sites) and a
// registered NxCheckpointModule for each loaded lifted module. The default legacy path stays unchanged and is refused by the
// barrier. Suspended threads are captured as Ctx + guest memory + guest unwind-reconstructed frames; native stack data is
// never serialized. Kernel-wait / host-callback states are not resumable yet and are reported as Unsafe.
constexpr uint64_t kRootReturnAddress = 0x7fffffffffff0ull;   // recognisable guest return address at the thread root (never mapped)

enum class BarrierStatus : uint8_t {
    Unknown = 0,       // legacy barrier implementation that only returns bool
    Quiesced = 1,
    Busy = 2,          // another checkpoint operation is active
    TimedOut = 3,      // a guest thread did not reach a poll in time
    Unsafe = 4,        // legacy module, kernel wait, host callback or other non-resumable state
    ShuttingDown = 5,
    Unavailable = 6,   // runtime not initialised, wrong execution mode or no module registered
};
const char* barrier_status_text(BarrierStatus status);
struct BarrierOutcome {
    BarrierStatus status = BarrierStatus::Unknown;
    std::string reason;
    bool quiesced() const { return status == BarrierStatus::Quiesced; }
};

// Runtime lifecycle called by nxrt::init / nxrt::shutdown and the guest-thread scheduler.
void on_runtime_init(Mode mode);
void on_runtime_shutdown_begin();
void on_runtime_shutdown_complete();
bool resumable_enabled();
Mode runtime_mode();
void set_quiesce_timeout_ms(uint32_t ms);   // 0 restores the default (2000 ms)
uint32_t quiesce_timeout_ms();
// Stop-the-world barrier entry points used by save_state::make_runtime_execution_barrier().
BarrierOutcome quiesce_runtime(std::string* err = nullptr);
void resume_runtime();

// Registration of one checkpoint-capable module (host pointers, never serialized). The runtime checks that every loaded
// NxModule is covered before it allows a checkpoint.
bool register_checkpoint_module(const NxCheckpointModule* module, std::string* err = nullptr);
void clear_checkpoint_modules();

// Thread hooks (kernel/thread.cpp, kernel wait primitives, dispatcher). register_thread returns false while a
// checkpoint barrier is held, shutdown is in progress or a cooperative stop was requested, closing the admission
// boundary so no guest thread can be added after quiesce or between the memory and execution captures.
bool register_thread(kernel::KThread& thread);
void unregister_thread(kernel::KThread& thread);
void note_wait_enter(kernel::KThread& thread, const char* what);
void note_wait_leave(kernel::KThread& thread);
void run_thread_main(kernel::KThread& thread);
int checkpoint_poll_slow(::Ctx* ctx, uint64_t fn_entry, uint64_t resume_pc);

// Real subsystem payloads (registered by save_state::register_runtime_checkpoint_subsystems).
bool capture_state(std::vector<uint8_t>* payload, std::string* err);
bool restore_state(const std::vector<uint8_t>& payload, std::string* err);
// Start threads recreated by restore_state(); call after all subsystems are restored and the barrier is resumed.
bool start_restored_threads(std::string* err = nullptr);
// Cooperative stop at the next poll (used by shutdown and tests); never terminates host threads by force.
void request_cooperative_stop();

}  // namespace nxrt::execution
