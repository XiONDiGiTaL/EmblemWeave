// SPDX-License-Identifier: GPL-3.0-or-later
// R1 stage 1: fixed-width continuation, wait and exception records, the off-by-default execution mode, and pure validation helpers.
#include "test_win32.h"

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

#include "nxrt/config.h"
#include "nxrt/execution.h"
#include "test_framework.h"

NXTEST_GROUP(execution_records)

namespace {

namespace ex = nxrt::execution;

constexpr uint64_t kFnA = 0x7100001000ull;
constexpr uint64_t kFnB = 0x7100002000ull;
constexpr uint64_t kCallA = kFnA + 0x40;
constexpr uint64_t kResumeA = kCallA + 4;
constexpr uint64_t kCallB = kFnB + 0x40;
constexpr uint64_t kResumeB = kCallB + 4;
constexpr uint64_t kPollA = kFnA + 0x80;
constexpr uint64_t kLandingA = kFnA + 0xC0;
constexpr uint64_t kCfa = 0x7C00200000ull;

struct ResumeSites {
    std::vector<std::pair<uint64_t, uint64_t>> sites;
    bool contains(uint64_t fn, uint64_t pc) const {
        for (const auto& s : sites)
            if (s.first == fn && s.second == pc) return true;
        return false;
    }
};

bool check_site(void* context, uint64_t fn_entry, uint64_t resume_pc) {
    return static_cast<const ResumeSites*>(context)->contains(fn_entry, resume_pc);
}

void expect_error(const ex::Validation& v, ex::ValidationError error, const std::string& where) {
    CHECK_MSG(v.error == error, where + ": got " + ex::validation_error_text(v.error) + " (" + v.detail + ")");
}

ex::ExecFrame make_call_a(uint32_t eh_index = 0) {
    ex::ExecFrame f;
    f.fn_entry = kFnA;
    f.call_pc = kCallA;
    f.resume_pc = kResumeA;
    f.kind = ex::FrameKind::Call;
    f.eh_index = eh_index;
    return f;
}

ex::ExecFrame make_entry_b() {
    ex::ExecFrame f;
    f.fn_entry = kFnB;
    f.resume_pc = kFnB;
    f.kind = ex::FrameKind::Entry;
    return f;
}

ex::ExecFrame make_wait_b(uint32_t wait_index = 1) {
    ex::ExecFrame f;
    f.fn_entry = kFnB;
    f.call_pc = kCallB;
    f.resume_pc = kResumeB;
    f.kind = ex::FrameKind::SvcWait;
    f.wait_index = wait_index;
    return f;
}

ex::WaitRecord make_wait_sync(ex::WaitState state = ex::WaitState::Queued) {
    ex::WaitRecord w;
    w.svc_pc = kCallB;
    w.deadline_tick = ex::kInfiniteWaitDeadline;
    w.op = 0x18;
    w.kind = ex::WaitKind::WaitSync;
    w.handle_count = 2;
    w.handles[0] = 0x10001;
    w.handles[1] = 0x10002;
    w.state = state;
    w.result = 1;
    return w;
}

ex::EhRecord make_eh_a() {
    ex::EhRecord e;
    e.fn_entry = kFnA;
    e.cfa = kCfa;
    e.state = ex::EhState::Active;
    return e;
}

ResumeSites standard_sites() {
    ResumeSites s;
    s.sites = {{kFnA, kResumeA}, {kFnB, kFnB}, {kFnA, kPollA}, {kFnB, kResumeB}, {kFnA, kLandingA}};
    return s;
}

void set_env(const char* name, const char* value) {
#ifdef _WIN32
    _putenv_s(name, value);
#else
    if (value && *value) setenv(name, value, 1);
    else unsetenv(name);
#endif
}

struct EnvRestore {
    const char* name = "NXRT_EXECUTION_MODE";
    std::string old;
    bool had = false;
    EnvRestore() {
        if (const char* v = std::getenv(name)) {
            had = true;
            old = v;
        }
        set_env(name, "");
    }
    ~EnvRestore() { set_env(name, had ? old.c_str() : ""); }
};

}  // namespace

NXTEST(records_have_fixed_documented_layout) {
    static_assert(sizeof(ex::ExecFrame) == 56 && sizeof(ex::WaitRecord) == 336 && sizeof(ex::EhRecord) == 80);
    static_assert(offsetof(ex::ExecFrame, wait_index) == 24 && offsetof(ex::ExecFrame, spill_addr) == 40);
    static_assert(offsetof(ex::WaitRecord, handles) == 72 && offsetof(ex::WaitRecord, state) == 328);
    static_assert(offsetof(ex::EhRecord, selector) == 56 && offsetof(ex::EhRecord, state) == 68);
    static_assert(std::is_trivially_copyable_v<ex::ExecFrame> && std::is_trivially_copyable_v<ex::WaitRecord> &&
                  std::is_trivially_copyable_v<ex::EhRecord>);
    static_assert(std::is_standard_layout_v<ex::ExecFrame> && std::is_standard_layout_v<ex::WaitRecord> &&
                  std::is_standard_layout_v<ex::EhRecord>);
    CHECK_EQ(ex::kRecordFormatVersion, 1u);
    CHECK_EQ(static_cast<uint16_t>(ex::FrameKind::Entry), 0u);
    CHECK_EQ(static_cast<uint16_t>(ex::FrameKind::Callback), 4u);
    CHECK_EQ(static_cast<uint16_t>(ex::WaitKind::HleOp), 6u);
    CHECK_EQ(static_cast<uint8_t>(ex::WaitState::Cancelled), 4u);
    CHECK_EQ(static_cast<uint8_t>(ex::EhState::Active), 1u);

    // A record can move with memcpy and keep its fields. The reserved bytes are explicit so the byte image is canonical.
    ex::ExecFrame frame;
    frame.fn_entry = kFnA;
    frame.call_pc = kCallA;
    frame.resume_pc = kResumeA;
    frame.kind = ex::FrameKind::Call;
    frame.wait_index = 0;
    frame.eh_index = 3;
    frame.spill_addr = 0x7C00300000ull;
    frame.spill_size = 64;
    alignas(8) unsigned char bytes[sizeof frame] = {};
    std::memcpy(bytes, &frame, sizeof frame);
    ex::ExecFrame copy{};
    std::memcpy(&copy, bytes, sizeof copy);
    CHECK_EQ(std::memcmp(&frame, &copy, sizeof frame), 0);
    CHECK_EQ(copy.fn_entry, kFnA);
    CHECK_EQ(copy.eh_index, 3u);
    CHECK_EQ(copy.spill_size, 64u);

    const ex::ExecFrame zero{};
    CHECK_EQ(zero.reserved0, 0u);
    CHECK_EQ(zero.reserved_tail, 0u);
    const ex::WaitRecord wait{};
    for (uint8_t b : wait.reserved) CHECK_EQ(b, 0u);
    const ex::EhRecord eh{};
    CHECK_EQ(eh.reserved0, 0u);
    CHECK_EQ(eh.reserved1, 0u);
    CHECK_EQ(eh.reserved2, 0u);
    CHECK_EQ(eh.reserved3, 0u);

    // The wait and exception records also survive a byte copy with no hidden padding.
    ex::WaitRecord wait_copy_in = make_wait_sync();
    wait_copy_in.deadline_tick = 987654321;
    wait_copy_in.op = 0;
    wait_copy_in.phase = 7;
    wait_copy_in.tag = 0xABCD;
    wait_copy_in.handle_count = ex::kMaxWaitHandles;
    for (uint32_t i = 0; i < ex::kMaxWaitHandles; ++i) wait_copy_in.handles[i] = 0x30000u + i;
    alignas(8) unsigned char wait_bytes[sizeof wait_copy_in] = {};
    std::memcpy(wait_bytes, &wait_copy_in, sizeof wait_copy_in);
    ex::WaitRecord wait_copy_out{};
    std::memcpy(&wait_copy_out, wait_bytes, sizeof wait_copy_out);
    CHECK_EQ(std::memcmp(&wait_copy_in, &wait_copy_out, sizeof wait_copy_in), 0);
    CHECK_EQ(wait_copy_out.handles[ex::kMaxWaitHandles - 1], 0x30000u + ex::kMaxWaitHandles - 1);

    ex::EhRecord eh_copy_in = make_eh_a();
    eh_copy_in.landing_pc = kLandingA;
    eh_copy_in.exception = 0x7C00600000ull;
    eh_copy_in.exception_type = 0x7100100000ull;
    eh_copy_in.exception_object = 0x7C00700000ull;
    eh_copy_in.exception_header = 0x7C00800000ull;
    eh_copy_in.selector = 3;
    alignas(8) unsigned char eh_bytes[sizeof eh_copy_in] = {};
    std::memcpy(eh_bytes, &eh_copy_in, sizeof eh_copy_in);
    ex::EhRecord eh_copy_out{};
    std::memcpy(&eh_copy_out, eh_bytes, sizeof eh_copy_out);
    CHECK_EQ(std::memcmp(&eh_copy_in, &eh_copy_out, sizeof eh_copy_in), 0);
    CHECK_EQ(eh_copy_out.selector, 3u);
}

NXTEST(mode_is_legacy_by_default_and_opt_in_is_explicit) {
    EnvRestore env;
    nxrt::config_clear();
    ex::Mode parsed = ex::Mode::Resumable;
    CHECK(ex::parse_mode("resumable", &parsed));
    CHECK(parsed == ex::Mode::Resumable);
    CHECK(ex::parse_mode(" Legacy ", &parsed));
    CHECK(parsed == ex::Mode::Legacy);
    CHECK(ex::parse_mode("RESUMABLE", nullptr));
    CHECK(!ex::parse_mode("on", &parsed));
    CHECK(!ex::parse_mode("1", &parsed));
    CHECK(!ex::parse_mode("", &parsed));
    CHECK(std::strcmp(ex::mode_name(ex::Mode::Legacy), "legacy") == 0);
    CHECK(std::strcmp(ex::mode_name(ex::Mode::Resumable), "resumable") == 0);

    CHECK(ex::configured_mode() == ex::Mode::Legacy);
    nxrt::config_set(ex::kModeSection, ex::kModeKey, "resumable");
    CHECK(ex::configured_mode() == ex::Mode::Resumable);
    nxrt::config_set(ex::kModeSection, ex::kModeKey, "typo");
    CHECK(ex::configured_mode() == ex::Mode::Legacy);
    nxrt::config_set(ex::kModeSection, ex::kModeKey, "legacy");
    CHECK(ex::configured_mode() == ex::Mode::Legacy);
    nxrt::config_clear();
    nxrt::config_load_string("[execution]\nmode = resumable\n");
    CHECK(ex::configured_mode() == ex::Mode::Resumable);
    nxrt::config_load_string("[execution]\nmode = legacy\n");
    CHECK(ex::configured_mode() == ex::Mode::Legacy);
    nxrt::config_clear();

    // The environment spelling follows the runtime's NXRT_<SECTION>_<KEY> rule and wins over the ini value.
    nxrt::config_set(ex::kModeSection, ex::kModeKey, "legacy");
    set_env("NXRT_EXECUTION_MODE", "Resumable");
    CHECK(ex::configured_mode() == ex::Mode::Resumable);
    set_env("NXRT_EXECUTION_MODE", "bogus");
    CHECK(ex::configured_mode() == ex::Mode::Legacy);
    nxrt::config_clear();
}

NXTEST(valid_continuations_pass_validation) {
    const ResumeSites sites = standard_sites();

    // A calls B. B waits on two handles. A has an active catch activation.
    std::vector<ex::ExecFrame> frames = {make_call_a(1), make_wait_b(1)};
    std::vector<ex::WaitRecord> waits = {make_wait_sync()};
    std::vector<ex::EhRecord> ehs = {make_eh_a()};
    ex::Validation v = ex::validate_continuation(frames, waits, ehs, check_site, const_cast<ResumeSites*>(&sites));
    CHECK_MSG(v.ok(), std::string("valid wait continuation: ") + v.detail);
    // Structural validation without a table also passes.
    CHECK(ex::validate_continuation(frames, waits, ehs).ok());

    // A woken wait record is still pending until the finish step runs.
    waits[0].state = ex::WaitState::Woken;
    waits[0].cancelled = 1;
    CHECK(ex::validate_continuation(frames, waits, ehs).ok());

    // Callback frames at entry (call_pc == 0) and after a callback call.
    ex::ExecFrame cb_entry;
    cb_entry.fn_entry = kFnB;
    cb_entry.resume_pc = kFnB;
    cb_entry.kind = ex::FrameKind::Callback;
    CHECK(ex::validate_exec_frame(cb_entry).ok());
    ex::ExecFrame cb_after_call;
    cb_after_call.fn_entry = kFnA;
    cb_after_call.call_pc = kCallA;
    cb_after_call.resume_pc = kResumeA;
    cb_after_call.kind = ex::FrameKind::Callback;
    CHECK(ex::validate_exec_frame(cb_after_call, check_site, const_cast<ResumeSites*>(&sites)).ok());

    // A ready thread at a poll has no wait record.
    ex::ExecFrame poll;
    poll.fn_entry = kFnA;
    poll.call_pc = kPollA;
    poll.resume_pc = kPollA;
    poll.kind = ex::FrameKind::Poll;
    CHECK(ex::validate_exec_frame(poll, check_site, const_cast<ResumeSites*>(&sites)).ok());
    std::vector<ex::ExecFrame> poll_frames = {poll};
    CHECK(ex::validate_continuation(poll_frames, {}, {}).ok());

    // Valid Sleep and HleOp records.
    ex::WaitRecord sleep;
    sleep.svc_pc = kCallA;
    sleep.deadline_tick = 123456789;
    sleep.op = 1;
    sleep.kind = ex::WaitKind::Sleep;
    sleep.state = ex::WaitState::Queued;
    CHECK(ex::validate_wait(sleep).ok());
    ex::WaitRecord hle;
    hle.svc_pc = kCallA;
    hle.op_state_addr = 0x7C00400000ull;
    hle.op_state_size = 64;
    hle.op = 77;
    hle.kind = ex::WaitKind::HleOp;
    hle.phase = 2;
    hle.state = ex::WaitState::Queued;
    CHECK(ex::validate_wait(hle).ok());
}

NXTEST(frame_validation_rejects_invalid_records) {
    const ResumeSites sites = standard_sites();
    void* ctx = const_cast<ResumeSites*>(&sites);
    const ex::ExecFrame good = make_call_a();

    auto check = [&](const ex::ExecFrame& f, ex::ValidationError e, const char* what) {
        expect_error(ex::validate_exec_frame(f, check_site, ctx), e, what);
    };

    {
        ex::ExecFrame f = good;
        f.kind = static_cast<ex::FrameKind>(99);
        check(f, ex::ValidationError::InvalidKind, "unknown kind");
    }
    {
        ex::ExecFrame f = good;
        f.flags = 1;
        check(f, ex::ValidationError::InvalidFlags, "frame flags");
    }
    {
        ex::ExecFrame f = good;
        f.reserved0 = 1;
        check(f, ex::ValidationError::NonZeroReserved, "reserved0");
    }
    {
        ex::ExecFrame f = good;
        f.reserved_tail = 1;
        check(f, ex::ValidationError::NonZeroReserved, "reserved_tail");
    }
    {
        ex::ExecFrame f = good;
        f.fn_entry = 0;
        check(f, ex::ValidationError::InvalidField, "zero fn_entry");
    }
    {
        ex::ExecFrame f = good;
        f.fn_entry = kFnA + 2;
        check(f, ex::ValidationError::InvalidField, "misaligned fn_entry");
    }
    {
        ex::ExecFrame f = good;
        f.resume_pc = kResumeA + 4;
        check(f, ex::ValidationError::InvalidField, "Call resume not call+4");
    }
    {
        ex::ExecFrame f = good;
        f.call_pc = 0;
        check(f, ex::ValidationError::InvalidField, "Call without call_pc");
    }
    {
        ex::ExecFrame f = good;
        f.call_pc = 0xFFFFFFFFFFFFFFFCull;
        f.resume_pc = 0xFFFFFFFFFFFFFFFCull;
        check(f, ex::ValidationError::InvalidField, "call_pc overflow");
    }
    {
        ex::ExecFrame f = good;
        f.wait_index = 1;
        check(f, ex::ValidationError::InvalidField, "Call with wait index");
    }
    {
        ex::ExecFrame f;
        f.fn_entry = kFnA;
        f.resume_pc = kPollA + 4;
        f.call_pc = kPollA;
        f.kind = ex::FrameKind::Poll;
        check(f, ex::ValidationError::InvalidField, "Poll resume mismatch");
    }
    {
        ex::ExecFrame f;
        f.fn_entry = kFnA;
        f.call_pc = kPollA;
        f.resume_pc = kPollA;
        f.kind = ex::FrameKind::Poll;
        f.wait_index = 1;
        check(f, ex::ValidationError::InvalidField, "Poll with wait index");
    }
    {
        ex::ExecFrame f = make_wait_b(1);
        f.resume_pc = kResumeB + 4;
        check(f, ex::ValidationError::InvalidField, "SvcWait resume mismatch");
    }
    {
        ex::ExecFrame f = make_wait_b(0);
        check(f, ex::ValidationError::InvalidField, "SvcWait without wait index");
    }
    {
        ex::ExecFrame f = make_entry_b();
        f.resume_pc = kFnB + 4;
        check(f, ex::ValidationError::InvalidField, "Entry resume mismatch");
    }
    {
        ex::ExecFrame f = make_entry_b();
        f.wait_index = 1;
        check(f, ex::ValidationError::InvalidField, "Entry with wait index");
    }
    {
        ex::ExecFrame f;
        f.fn_entry = kFnB;
        f.resume_pc = kFnB + 0x10;
        f.kind = ex::FrameKind::Callback;
        check(f, ex::ValidationError::InvalidField, "Callback entry resume mismatch");
    }
    {
        ex::ExecFrame f = good;
        f.kind = ex::FrameKind::Callback;
        f.call_pc = kCallA;
        f.resume_pc = kCallA + 8;
        check(f, ex::ValidationError::InvalidField, "Callback after-call resume mismatch");
    }
    {
        ex::ExecFrame f = good;
        f.spill_addr = 0x7C00300000ull;
        f.spill_size = 0;
        check(f, ex::ValidationError::InvalidField, "spill address without size");
    }
    {
        ex::ExecFrame f = good;
        f.spill_addr = 0xFFFFFFFFFFFFFFF0ull;
        f.spill_size = 0x20;
        check(f, ex::ValidationError::InvalidField, "spill overflow");
    }
    {
        ex::ExecFrame f = good;
        f.spill_addr = 0x7C00300000ull;
        f.spill_size = 64;
        CHECK(ex::validate_exec_frame(f, check_site, ctx).ok());
    }
    {
        ResumeSites empty;
        ex::ExecFrame f = good;
        expect_error(ex::validate_exec_frame(f, check_site, &empty), ex::ValidationError::InvalidResumeSite, "unknown resume site");
    }
}

NXTEST(wait_validation_rejects_invalid_records) {
    const ex::WaitRecord good = make_wait_sync();
    CHECK(ex::validate_wait(good).ok());
    CHECK(ex::validate_wait(ex::WaitRecord{}).ok());

    auto check = [&](const ex::WaitRecord& w, ex::ValidationError e, const char* what) {
        expect_error(ex::validate_wait(w), e, what);
    };

    { ex::WaitRecord w = good; w.kind = static_cast<ex::WaitKind>(99); check(w, ex::ValidationError::InvalidKind, "wait kind"); }
    { ex::WaitRecord w = good; w.state = static_cast<ex::WaitState>(99); check(w, ex::ValidationError::InvalidState, "wait state"); }
    { ex::WaitRecord w = good; w.cancelled = 2; check(w, ex::ValidationError::InvalidField, "cancelled value"); }
    { ex::WaitRecord w = good; w.reserved[0] = 1; check(w, ex::ValidationError::NonZeroReserved, "wait reserved"); }
    { ex::WaitRecord w = good; w.handle_count = 65; check(w, ex::ValidationError::InvalidField, "handle count"); }
    { ex::WaitRecord w = good; w.handles[2] = 0x1234; check(w, ex::ValidationError::InvalidField, "unused handle"); }
    { ex::WaitRecord w; w.seq = 1; check(w, ex::ValidationError::InvalidField, "non-zero free record"); }
    { ex::WaitRecord w; w.kind = ex::WaitKind::Mutex; check(w, ex::ValidationError::InvalidState, "None kind non-free state"); }
    { ex::WaitRecord w = good; w.state = ex::WaitState::Free; check(w, ex::ValidationError::InvalidState, "kind with Free state"); }
    { ex::WaitRecord w = good; w.handle_count = 0; for (auto& h : w.handles) h = 0; check(w, ex::ValidationError::InvalidField, "WaitSync no handles"); }
    {
        ex::WaitRecord w = good;
        w.handle_count = 1;
        w.handles[0] = 0;
        w.handles[1] = 0;
        check(w, ex::ValidationError::InvalidField, "WaitSync zero handle");
    }
    { ex::WaitRecord w = good; w.word_addr = kCfa; check(w, ex::ValidationError::InvalidField, "WaitSync with word"); }
    {
        ex::WaitRecord w;
        w.svc_pc = kCallA;
        w.op = 1;
        w.kind = ex::WaitKind::Sleep;
        w.state = ex::WaitState::Queued;
        w.deadline_tick = 0;
        check(w, ex::ValidationError::InvalidField, "Sleep zero deadline");
        w.deadline_tick = ex::kInfiniteWaitDeadline;
        check(w, ex::ValidationError::InvalidField, "Sleep infinite deadline");
        w.deadline_tick = 42;
        CHECK(ex::validate_wait(w).ok());
    }
    {
        ex::WaitRecord w;
        w.svc_pc = kCallA;
        w.op = 2;
        w.kind = ex::WaitKind::Mutex;
        w.state = ex::WaitState::Queued;
        w.word_addr = 0;
        check(w, ex::ValidationError::InvalidField, "Mutex without word");
        w.word_addr = 0x7C00500000ull;
        CHECK(ex::validate_wait(w).ok());
        w.handle_count = 1;
        w.handles[0] = 0x10003;
        check(w, ex::ValidationError::InvalidField, "Mutex with handle");
    }
    {
        ex::WaitRecord w = good;
        w.kind = ex::WaitKind::HleOp;
        w.handle_count = 1;
        w.handles[0] = 0x10003;
        w.handles[1] = 0;
        check(w, ex::ValidationError::InvalidField, "HleOp with handle");
    }
    { ex::WaitRecord w = good; w.op_state_addr = 0x7C00400000ull; check(w, ex::ValidationError::InvalidField, "op_state addr without size"); }
    {
        ex::WaitRecord w = good;
        w.op_state_addr = 0xFFFFFFFFFFFFFFF0ull;
        w.op_state_size = 0x20;
        check(w, ex::ValidationError::InvalidField, "op_state overflow");
    }
    { ex::WaitRecord w = good; w.svc_pc = 0; check(w, ex::ValidationError::InvalidField, "zero svc_pc"); }
    { ex::WaitRecord w = good; w.svc_pc = kCallA + 2; check(w, ex::ValidationError::InvalidField, "misaligned svc_pc"); }
    {
        // Operation id 0 is allowed: the format has no reserved sentinel for op.
        ex::WaitRecord w = good;
        w.op = 0;
        CHECK(ex::validate_wait(w).ok());
    }
    { ex::WaitRecord w = good; w.cancelled = 1; check(w, ex::ValidationError::InvalidField, "Queued cancelled"); }
    {
        ex::WaitRecord w = good;
        w.state = ex::WaitState::Cancelled;
        w.cancelled = 0;
        check(w, ex::ValidationError::InvalidField, "Cancelled without flag");
        w.cancelled = 1;
        CHECK(ex::validate_wait(w).ok());
    }
    {
        ex::WaitRecord w = good;
        w.state = ex::WaitState::Completed;
        CHECK(ex::validate_wait(w).ok());
        w.state = ex::WaitState::Woken;
        w.cancelled = 1;
        CHECK(ex::validate_wait(w).ok());
    }
    {
        ex::WaitRecord w = good;
        w.handle_count = ex::kMaxWaitHandles;
        for (uint32_t i = 0; i < ex::kMaxWaitHandles; ++i) w.handles[i] = 0x20000u + i;
        CHECK(ex::validate_wait(w).ok());
    }
}

NXTEST(eh_validation_rejects_invalid_records) {
    const ResumeSites sites = standard_sites();
    void* ctx = const_cast<ResumeSites*>(&sites);
    const ex::EhRecord good = make_eh_a();
    CHECK(ex::validate_eh(good).ok());
    CHECK(ex::validate_eh(ex::EhRecord{}).ok());

    auto check = [&](const ex::EhRecord& e, ex::ValidationError err, const char* what) {
        expect_error(ex::validate_eh(e, check_site, ctx), err, what);
    };

    { ex::EhRecord e; e.fn_entry = kFnA; check(e, ex::ValidationError::InvalidField, "free eh with data"); }
    { ex::EhRecord e = good; e.state = static_cast<ex::EhState>(9); check(e, ex::ValidationError::InvalidState, "eh state"); }
    { ex::EhRecord e = good; e.flags = 1; check(e, ex::ValidationError::InvalidFlags, "eh flags"); }
    { ex::EhRecord e = good; e.reserved0 = 1; check(e, ex::ValidationError::NonZeroReserved, "eh reserved0"); }
    { ex::EhRecord e = good; e.reserved2 = 1; check(e, ex::ValidationError::NonZeroReserved, "eh reserved2"); }
    { ex::EhRecord e = good; e.fn_entry = 0; check(e, ex::ValidationError::InvalidField, "eh zero fn"); }
    { ex::EhRecord e = good; e.fn_entry = kFnA + 2; check(e, ex::ValidationError::InvalidField, "eh misaligned fn"); }
    { ex::EhRecord e = good; e.cfa = 0; check(e, ex::ValidationError::InvalidField, "eh zero cfa"); }
    { ex::EhRecord e = good; e.cfa = kCfa + 8; check(e, ex::ValidationError::InvalidField, "eh misaligned cfa"); }
    { ex::EhRecord e = good; e.landing_pc = kLandingA + 2; check(e, ex::ValidationError::InvalidField, "eh misaligned landing"); }
    {
        ex::EhRecord e = good;
        e.landing_pc = kFnB;   // not a legal site of fn A
        check(e, ex::ValidationError::InvalidResumeSite, "eh landing not in table");
    }
    {
        ex::EhRecord e = good;
        e.exception = 0x7C00600000ull;
        e.selector = 1;
        e.landing_pc = 0;
        check(e, ex::ValidationError::InvalidField, "eh selector without landing");
    }
    {
        ex::EhRecord e = good;
        e.exception_type = 0x7100100000ull;
        check(e, ex::ValidationError::InvalidField, "eh type without exception");
        e = good;
        e.exception_object = 0x7C00700000ull;
        check(e, ex::ValidationError::InvalidField, "eh object without exception");
        e = good;
        e.exception_header = 0x7C00800000ull;
        check(e, ex::ValidationError::InvalidField, "eh header without exception");
        e = good;
        e.selector = 1;
        check(e, ex::ValidationError::InvalidField, "eh selector without exception");
    }
    {
        ex::EhRecord e = good;
        e.landing_pc = kLandingA;
        e.exception = 0x7C00600000ull;
        e.exception_object = 0x7C00700000ull;
        e.exception_header = 0x7C00800000ull;
        e.exception_type = 0x7100100000ull;
        e.selector = static_cast<uint64_t>(-2);
        ex::Validation v = ex::validate_eh(e, check_site, ctx);
        CHECK_MSG(v.ok(), std::string("valid active exception: ") + v.detail);
    }
}

NXTEST(continuation_validation_rejects_bad_shape_and_references) {
    std::vector<ex::ExecFrame> frames = {make_call_a(1), make_wait_b(1)};
    std::vector<ex::WaitRecord> waits = {make_wait_sync()};
    std::vector<ex::EhRecord> ehs = {make_eh_a()};
    CHECK(ex::validate_continuation(frames, waits, ehs).ok());

    {
        std::vector<ex::ExecFrame> f;
        expect_error(ex::validate_continuation(f, {}, {}), ex::ValidationError::InvalidStack, "empty continuation");
    }
    {
        // A non-top frame cannot be waiting, polling or an entry.
        std::vector<ex::ExecFrame> f = {make_wait_b(1), make_entry_b()};
        ex::Validation v = ex::validate_continuation(f, waits, {});
        expect_error(v, ex::ValidationError::InvalidStack, "non-top SvcWait");
        CHECK_EQ(v.index, 0u);
    }
    {
        ex::ExecFrame poll;
        poll.fn_entry = kFnA;
        poll.call_pc = kPollA;
        poll.resume_pc = kPollA;
        poll.kind = ex::FrameKind::Poll;
        std::vector<ex::ExecFrame> f = {poll};
        CHECK(ex::validate_continuation(f, {}, {}).ok());
        f.push_back(make_entry_b());
        ex::Validation v = ex::validate_continuation(f, {}, {});
        expect_error(v, ex::ValidationError::InvalidStack, "non-top Poll");
        CHECK_EQ(v.index, 0u);
    }
    {
        std::vector<ex::ExecFrame> f = frames;
        f[1].wait_index = 2;
        ex::Validation v = ex::validate_continuation(f, waits, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "wait index out of range");
        CHECK_EQ(v.index, 1u);
    }
    {
        std::vector<ex::ExecFrame> f = frames;
        f[0].eh_index = 2;
        ex::Validation v = ex::validate_continuation(f, waits, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "eh index out of range");
        CHECK_EQ(v.index, 0u);
    }
    {
        // Dangling pending wait record.
        std::vector<ex::ExecFrame> f = {make_entry_b()};
        ex::Validation v = ex::validate_continuation(f, waits, {});
        expect_error(v, ex::ValidationError::InvalidReference, "orphan wait");
        CHECK_EQ(v.index, 0u);
    }
    {
        // Dangling active exception record.
        std::vector<ex::ExecFrame> f = {make_entry_b()};
        ex::Validation v = ex::validate_continuation(f, {}, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "orphan eh");
        CHECK_EQ(v.index, 0u);
    }
    {
        // The catch activation must belong to the function frame that references it.
        std::vector<ex::EhRecord> e = ehs;
        e[0].fn_entry = kFnB;
        ex::Validation v = ex::validate_continuation(frames, waits, e);
        expect_error(v, ex::ValidationError::InvalidReference, "eh function mismatch");
        CHECK_EQ(v.index, 0u);
    }
    {
        // Two frames cannot share one exception activation.
        std::vector<ex::ExecFrame> f = {make_call_a(1), make_call_a(1), make_entry_b()};
        ex::Validation v = ex::validate_continuation(f, {}, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "duplicate eh reference");
        CHECK_EQ(v.index, 1u);
    }
    {
        // The waiting frame and its wait record must name the same SVC address.
        std::vector<ex::WaitRecord> w = waits;
        w[0].svc_pc = kCallA;
        ex::Validation v = ex::validate_continuation(frames, w, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "wait svc_pc mismatch");
        CHECK_EQ(v.index, 1u);
    }
    {
        // An active kind with terminal/free state is not a pending wait.
        std::vector<ex::WaitRecord> w = waits;
        w[0].state = ex::WaitState::Completed;
        ex::Validation v = ex::validate_continuation(frames, w, ehs);
        expect_error(v, ex::ValidationError::InvalidReference, "completed wait referenced");
    }
    {
        // Underlying record failures keep their own index.
        std::vector<ex::WaitRecord> w = waits;
        w[0].reserved[0] = 1;
        ex::Validation v = ex::validate_continuation(frames, w, ehs);
        expect_error(v, ex::ValidationError::NonZeroReserved, "bad wait inside continuation");
        CHECK_EQ(v.index, 0u);
        std::vector<ex::EhRecord> e = ehs;
        e[0].flags = 1;
        v = ex::validate_continuation(frames, waits, e);
        expect_error(v, ex::ValidationError::InvalidFlags, "bad eh inside continuation");
        CHECK_EQ(v.index, 0u);
        std::vector<ex::ExecFrame> f = frames;
        f[0].flags = 1;
        v = ex::validate_continuation(f, waits, ehs);
        expect_error(v, ex::ValidationError::InvalidFlags, "bad frame inside continuation");
        CHECK_EQ(v.index, 0u);
    }
}
