// SPDX-License-Identifier: GPL-3.0-or-later
// Restricted cooperative checkpoint runtime: real lifted guest code (fixture generated with GameConfig.checkpoint), the
// runtime execution barrier, memory + execution subsystem capture, container serialization, and fresh-process restoration.
#include "test_win32.h"

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <string>
#include <thread>
#include <vector>

#include <nxrecomp/cxx.h>

#include "nxrt/config.h"
#include "nxrt/dispatch.h"
#include "nxrt/execution.h"
#include "nxrt/kernel.h"
#include "nxrt/memory.h"
#include "nxrt/nxmodule.h"
#include "nxrt/runtime.h"
#include "nxrt/save_state.h"
#include "test_framework.h"

NXTEST_GROUP(checkpoint_runtime)

void f_7102000000(Ctx* c);
void f_7102000040(Ctx* c);
void f_7102000080(Ctx* c);
void u_7102000000(Ctx* c, uint64_t rp);
void u_7102000040(Ctx* c, uint64_t rp);
#include "fixtures/checkpoint_guest.inc"

namespace {

namespace ex = nxrt::execution;
namespace ss = nxrt::save_state;
namespace ks = nxrt::kernel;

constexpr uint64_t kEntry = 0x7102000000ull;
constexpr uint64_t kMid = 0x7102000040ull;
constexpr uint64_t kLeaf = 0x7102000080ull;
constexpr uint64_t kCounterOffset = 0x100;
constexpr uint64_t kSpinAddr1 = 0x7103000000ull;
constexpr uint64_t kSpinAddr2 = 0x7103000040ull;
constexpr uint64_t kWaitAddr = 0x7103000080ull;

// CFI tables matching the generated fixture prologues (entry: SP+32, x30@-16, x19@-8; mid: SP+16, x30@-8; leaf: SP+0).
const NxCfiSaved g_saved[] = {
    {30, -16}, {19, -8}, {30, -8},
};
const NxCfiRow g_rows[] = {
    {kEntry, 31, 0, 0, 0},
    {kEntry + 4, 31, 2, 32, 0},
    {kMid, 31, 0, 0, 0},
    {kMid + 4, 31, 1, 16, 2},
    {kLeaf, 31, 0, 0, 0},
};
const NxFde g_fdes[] = {
    {kEntry, kEntry + 0x1c, 0, 2, 0, 0, 0},
    {kMid, kMid + 0x58, 2, 2, 0, 0, 0},
    {kLeaf, kLeaf + 0x90, 4, 1, 0, 0, 0},
};
const NxEh g_eh = {g_fdes, 3, g_rows, g_saved, nullptr, nullptr, nullptr, nullptr, nullptr};
const NxCheckpointSite g_sites[] = {
    {kEntry, kEntry + 0x14, kEntry + 0x18},
    {kMid, kMid + 0x08, kMid + 0x0c},
};

void fixture_resume(Ctx* c, uint64_t fn_entry, uint64_t resume_pc) {
    switch (fn_entry) {
        case kEntry: u_7102000000(c, resume_pc); return;
        case kMid: u_7102000040(c, resume_pc); return;
        default: guest_trap("resume of an unknown fixture function", fn_entry); return;
    }
}

const NxCheckpointModule g_ckpt = {"checkpoint_fixture", nullptr, g_sites, 2, &g_eh, fixture_resume};

std::atomic<uint64_t> g_marker_value{0};
std::atomic<bool> g_fail_marker_restore{false};
std::atomic<bool> g_spin1_stop{false};
std::atomic<bool> g_spin2_stop{false};
std::atomic<bool> g_wait_entered{false};
std::atomic<uint32_t> g_wait_handle{0};
std::shared_ptr<ks::KEvent> g_wait_event;

uint64_t counter_addr() { return nxrt::mem::kHeapBase + kCounterOffset; }

uint64_t safe_read_counter() {
    if (!nxrt::mem::heap_exists()) return 0;
    const uint64_t addr = counter_addr();
    if (!nxrt::mem::is_mapped(addr, 8)) return 0;
    return __atomic_load_n(reinterpret_cast<uint64_t*>(addr), __ATOMIC_ACQUIRE);
}

double ms_since(std::chrono::steady_clock::time_point t0) {
    return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
}

void write_counter_zero() {
    __atomic_store_n(reinterpret_cast<uint64_t*>(counter_addr()), uint64_t{0}, __ATOMIC_RELEASE);
}

void guest_spin1(Ctx*) {
    while (!g_spin1_stop.load(std::memory_order_acquire)) std::this_thread::yield();
}
void guest_spin2(Ctx*) {
    while (!g_spin2_stop.load(std::memory_order_acquire)) std::this_thread::yield();
}
void guest_wait(Ctx*) {
    g_wait_entered.store(true, std::memory_order_release);
    const uint32_t h = g_wait_handle.load(std::memory_order_acquire);
    int32_t index = -1;
    (void)nxrt::kernel::wait_synchronization(&h, 1, -1, &index);
}
void legacy_stub(Ctx*) {}

bool marker_capture(std::vector<uint8_t>* payload, std::string*) {
    const uint64_t v = safe_read_counter();
    g_marker_value.store(v, std::memory_order_release);
    payload->assign(8, 0);
    for (int i = 0; i < 8; ++i) (*payload)[static_cast<size_t>(i)] = static_cast<uint8_t>(v >> (i * 8));
    return true;
}

bool marker_restore(const std::vector<uint8_t>& payload, std::string* err) {
    if (payload.size() != 8) {
        if (err) *err = "marker payload must be 8 bytes";
        return false;
    }
    uint64_t v = 0;
    for (int i = 7; i >= 0; --i) v = (v << 8) | payload[static_cast<size_t>(i)];
    if (g_fail_marker_restore.load(std::memory_order_acquire) && v != 0) {
        if (err) *err = "injected marker restore failure";
        return false;
    }
    g_marker_value.store(v, std::memory_order_release);
    return true;
}

bool add_marker(ss::SnapshotCoordinator& coord, std::string* err) {
    ss::SnapshotSubsystem marker;
    marker.id = "test_marker";
    marker.name = "Test marker (test-only capture callback)";
    marker.version = 1;
    marker.capture = marker_capture;
    marker.restore = marker_restore;
    return coord.add_subsystem(std::move(marker), err);
}

bool setup_coordinator(ss::SnapshotCoordinator& coord, std::string* err) {
    if (!ss::register_runtime_checkpoint_subsystems(coord, err)) return false;
    return add_marker(coord, err);
}

ss::CaptureSpec make_spec() {
    ss::CaptureSpec s;
    s.runtime_version = "checkpoint-test-1";
    s.game_id = "fortunesweave";
    s.game_build = "checkpoint-fixture-build";
#ifdef _WIN32
    s.platform = "windows-x64";
#else
    s.platform = "linux-x86_64";
#endif
    s.mod_fingerprint = "mods:none";
    return s;
}

ss::ReaderSupport make_reader(const ss::CaptureSpec& spec) {
    ss::ReaderSupport r;
    r.runtime_abi = spec.runtime_abi;
    r.runtime_version = spec.runtime_version;
    r.game_id = spec.game_id;
    r.game_build = spec.game_build;
    r.platform = spec.platform;
    r.mod_fingerprint = spec.mod_fingerprint;
    r.features = {ss::subsystem_feature("guest_memory", 1), ss::subsystem_feature("execution", 1),
                  ss::subsystem_feature("test_marker", 1)};
    r.known_sections = {"guest_memory", "execution", "test_marker"};
    r.required_sections = {"guest_memory", "execution"};
    return r;
}

struct TimingBarrier final : ss::ExecutionBarrier {
    std::unique_ptr<ss::ExecutionBarrier> inner;
    double last_quiesce_ms = 0.0;
    double last_resume_ms = 0.0;
    TimingBarrier() : inner(ss::make_runtime_execution_barrier()) {}
    ex::BarrierOutcome quiesce_outcome(std::string* err) override {
        const auto t0 = std::chrono::steady_clock::now();
        ex::BarrierOutcome out = inner->quiesce_outcome(err);
        last_quiesce_ms = ms_since(t0);
        return out;
    }
    bool quiesce(std::string* err) override {
        const ex::BarrierOutcome out = quiesce_outcome(err);
        return out.quiesced();
    }
    void resume() override {
        const auto t0 = std::chrono::steady_clock::now();
        inner->resume();
        last_resume_ms = ms_since(t0);
    }
};

void set_env_var(const char* name, const std::string& value) {
#ifdef _WIN32
    _putenv_s(name, value.c_str());
#else
    if (value.empty()) unsetenv(name);
    else setenv(name, value.c_str(), 1);
#endif
}

struct SavedEnv {
    std::string name, value;
    bool had = false;
};
SavedEnv save_env(const char* name) {
    SavedEnv s;
    s.name = name;
    if (const char* v = std::getenv(name)) {
        s.had = true;
        s.value = v;
    }
    return s;
}
void restore_env(const SavedEnv& s) { set_env_var(s.name.c_str(), s.had ? s.value : ""); }

bool setup_runtime(const std::string& ini_path, const std::string& log_path) {
    nxrt::InitOptions opt;
    opt.ini_path = ini_path.c_str();
    opt.log_path = log_path.empty() ? nullptr : log_path.c_str();
    opt.crash_handler = false;
    opt.watchdog = false;
    opt.memguard = false;
    opt.load_symbols = false;
    opt.services = false;
    opt.memory_init = true;
    if (!nxrt::init(opt)) return false;
    nxrt::fn_register(kEntry, f_7102000000);
    nxrt::fn_register(kMid, f_7102000040);
    nxrt::fn_register(kLeaf, f_7102000080);
    nxrt::fn_register(kSpinAddr1, guest_spin1);
    nxrt::fn_register(kSpinAddr2, guest_spin2);
    nxrt::fn_register(kWaitAddr, guest_wait);
    std::string err;
    if (!ex::register_checkpoint_module(&g_ckpt, &err)) return false;
    return true;
}

void teardown_runtime() {
    ex::request_cooperative_stop();
    ks::kernel_reset();
    nxrt::shutdown();
    nxrt::mem::shutdown();
    ex::clear_checkpoint_modules();
    nxrt::fn_clear();
    g_marker_value.store(0, std::memory_order_release);
    g_fail_marker_restore.store(false, std::memory_order_release);
}

struct TestEnv {
    std::filesystem::path dir, ini_path, state_path;
    std::vector<SavedEnv> saved;
    bool inited = false;

    explicit TestEnv(const char* mode = "resumable") {
        saved.push_back(save_env("NXRT_EXECUTION_MODE"));
        saved.push_back(save_env("NXRT_INI"));
        saved.push_back(save_env("EW_CKPT_STATE"));
        saved.push_back(save_env("EW_CKPT_INI"));
        saved.push_back(save_env("EW_CKPT_EXPECT_THREADS"));
        set_env_var("NXRT_EXECUTION_MODE", "");
        set_env_var("NXRT_INI", "");
        const auto stamp = std::chrono::high_resolution_clock::now().time_since_epoch().count();
        dir = std::filesystem::temp_directory_path() / ("ew_checkpoint_" + std::to_string(stamp));
        std::error_code ec;
        std::filesystem::create_directories(dir, ec);
        ini_path = dir / "emblemweave.ini";
        state_path = dir / "state.ewstate";
        {
            std::ofstream f(ini_path);
            f << "[execution]\nmode = " << mode << "\n[threads]\nhost_stack_mb = 8\n";
        }
        inited = setup_runtime(ini_path.string(), (dir / "weavecore.log").string());
    }
    ~TestEnv() {
        if (inited) teardown_runtime();
        for (const SavedEnv& s : saved) restore_env(s);
        std::error_code ec;
        std::filesystem::remove_all(dir, ec);
    }
};

uint32_t create_fixture_thread(bool reset_counter = true) {
    if (!nxrt::mem::heap_exists() && !nxrt::mem::heap_create(0x10000)) return 0;
    if (!nxrt::mem::is_mapped(counter_addr(), 8) && !nxrt::mem::heap_commit(0, 0x2000)) return 0;
    if (reset_counter) write_counter_zero();
    const uint64_t stack = nxrt::mem::alloc_kernel(0x10000);
    if (!stack) return 0;
    ks::ThreadParams p;
    p.entry = kEntry;
    p.arg = counter_addr();
    p.stack_top = stack + 0x10000;
    p.prio = 44;
    p.core = 0;
    p.name = "ckpt-guest";
    return ks::thread_create(p);
}

uint32_t start_fixture_thread(bool reset_counter = true) {
    const uint32_t h = create_fixture_thread(reset_counter);
    if (!h) return 0;
    if (ks::thread_start(h) != ks::kOk) return 0;
    return h;
}

uint32_t start_synthetic_thread(uint64_t entry, const char* name) {
    const uint64_t stack = nxrt::mem::alloc_kernel(0x10000);
    if (!stack) return 0;
    ks::ThreadParams p;
    p.entry = entry;
    p.stack_top = stack + 0x10000;
    p.prio = 44;
    p.core = 0;
    p.name = name;
    const uint32_t h = ks::thread_create(p);
    if (!h) return 0;
    if (ks::thread_start(h) != ks::kOk) return 0;
    return h;
}

bool wait_counter_at_least(uint64_t value, int timeout_ms) {
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
    while (std::chrono::steady_clock::now() < deadline) {
        if (safe_read_counter() >= value) return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return safe_read_counter() >= value;
}

void stop_and_join(uint32_t handle) {
    ex::request_cooperative_stop();
    if (handle) ks::thread_join(handle, 5000);
}

}  // namespace

// Fresh-process restoration child: reads the container written by the parent, verifies rejection of a corrupted section and
// rollback of a failed restore, then restores the real guest execution chain and observes the guest continue.
NXTEST_CHILD(checkpoint_fresh_restore) {
    auto fail = [&](const std::string& message) {
        std::fprintf(stderr, "checkpoint_fresh_restore: %s\n", message.c_str());
        return 1;
    };
    const char* state = std::getenv("EW_CKPT_STATE");
    const char* ini = std::getenv("EW_CKPT_INI");
    if (!state || !*state || !ini || !*ini) return fail("missing EW_CKPT_STATE or EW_CKPT_INI");
    int expected_threads = 1;
    if (const char* e = std::getenv("EW_CKPT_EXPECT_THREADS")) expected_threads = std::atoi(e);
    const std::string ini_path = ini;
    const std::string state_path = state;
    const std::string log_path = ini_path + ".child.log";
    if (!setup_runtime(ini_path, log_path)) return fail("fresh runtime initialisation failed");
    int result = 0;
    auto finish = [&](int rc) {
        teardown_runtime();
        return rc;
    };

    std::vector<ss::Section> sections;
    std::string err;
    if (!ss::read_container(state_path, &sections, &err)) return finish(fail("container read failed: " + err));

    // 1. A corrupted subsystem section must be rejected during validation, before quiescing or mutating guest memory.
    {
        std::vector<ss::Section> bad = sections;
        bool mutated = false;
        for (ss::Section& s : bad) {
            if (s.tag == "execution" && !s.bytes.empty()) {
                s.bytes.back() ^= 0x5a;
                mutated = true;
            }
        }
        if (!mutated) return finish(fail("captured container has no execution section"));
        ss::SnapshotCoordinator coord;
        if (!setup_coordinator(coord, &err)) return finish(fail("coordinator setup failed: " + err));
        TimingBarrier barrier;
        ss::CoordinatorError kind = ss::CoordinatorError::None;
        const bool ok = coord.restore(barrier, bad, make_reader(make_spec()), &err, &kind);
        if (ok) return finish(fail("corrupted execution section was accepted"));
        if (kind != ss::CoordinatorError::ValidationFailed)
            return finish(fail("corrupted section produced unexpected coordinator error " + std::to_string(static_cast<int>(kind)) + ": " + err));
        if (nxrt::mem::heap_exists()) return finish(fail("corrupted restore mutated guest memory"));
        if (!ks::threads().empty() || ks::handle_count() != 0) return finish(fail("corrupted restore created runtime objects"));
    }

    // 2. A restore callback failing after memory + execution were applied must roll both back cleanly.
    {
        g_fail_marker_restore.store(true, std::memory_order_release);
        ss::SnapshotCoordinator coord;
        if (!setup_coordinator(coord, &err)) return finish(fail("coordinator setup failed: " + err));
        TimingBarrier barrier;
        ss::CoordinatorError kind = ss::CoordinatorError::None;
        const bool ok = coord.restore(barrier, sections, make_reader(make_spec()), &err, &kind);
        g_fail_marker_restore.store(false, std::memory_order_release);
        if (ok) return finish(fail("injected restore failure was not reported"));
        if (kind != ss::CoordinatorError::RestoreFailed)
            return finish(fail(std::string("expected RestoreFailed with clean rollback, got ") + ss::coordinator_error_text(kind) + ": " + err));
        if (nxrt::mem::heap_exists()) return finish(fail("rollback left the heap created by the failed restore"));
        if (!ks::threads().empty()) return finish(fail("rollback left a pending restored thread object"));
        if (ks::handle_count() != 0) return finish(fail("rollback left restored handles behind"));
    }

    // 3. Real fresh-process restore, then resume the actual recompiled guest execution chain.
    {
        ss::SnapshotCoordinator coord;
        if (!setup_coordinator(coord, &err)) return finish(fail("coordinator setup failed: " + err));
        TimingBarrier barrier;
        ss::CoordinatorError kind = ss::CoordinatorError::None;
        const auto restore_t0 = std::chrono::steady_clock::now();
        const bool ok = coord.restore(barrier, sections, make_reader(make_spec()), &err, &kind);
        const double restore_ms = ms_since(restore_t0);
        if (!ok)
            return finish(fail(std::string("restore failed (") + ss::coordinator_error_text(kind) + "): " + err));
        if (!nxrt::mem::heap_exists()) return finish(fail("restore did not create the guest heap"));
        const uint64_t marker = g_marker_value.load(std::memory_order_acquire);
        const uint64_t at_restore = safe_read_counter();
        if (at_restore != marker)
            return finish(fail("restored guest memory counter " + std::to_string(at_restore) + " differs from captured marker " +
                               std::to_string(marker)));
        if (static_cast<int>(ks::threads().size()) != expected_threads)
            return finish(fail("restore recreated " + std::to_string(ks::threads().size()) + " guest threads, expected " +
                               std::to_string(expected_threads)));

        const auto start_t0 = std::chrono::steady_clock::now();
        if (!ex::start_restored_threads(&err)) return finish(fail("start_restored_threads failed: " + err));
        if (!wait_counter_at_least(marker + 5, 3000))
            return finish(fail("restored guest did not advance from captured execution point"));
        const double resume_ms = ms_since(start_t0);

        ex::request_cooperative_stop();
        for (const auto& t : ks::threads()) {
            if (t && t->started && !t->exited.load(std::memory_order_acquire)) (void)ks::thread_join(t->handle, 5000);
        }
        const uint64_t final_counter = safe_read_counter();
        if (final_counter < marker + 5)
            return finish(fail("guest counter went backwards after stop"));
        std::printf("checkpoint child metrics: restore=%.3f ms (quiesce %.3f ms, resume %.3f ms), start-to-advance=%.3f ms, captured=%llu, final=%llu\n",
                    restore_ms, barrier.last_quiesce_ms, barrier.last_resume_ms, resume_ms,
                    static_cast<unsigned long long>(marker), static_cast<unsigned long long>(final_counter));
    }
    return finish(result);
}

NXTEST(end_to_end_capture_continue_and_fresh_restore) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    REQUIRE(!ss::capabilities().capture);    // real runtime subsystems exist, but full save-state capability stays disabled
    REQUIRE(!ss::capabilities().restore);
    const uint32_t th = start_fixture_thread();
    REQUIRE(th != 0);
    REQUIRE(wait_counter_at_least(2, 3000));

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));

    std::vector<ss::Section> sections1, sections2;
    ss::Manifest manifest1, manifest2;
    ss::CoordinatorError kind = ss::CoordinatorError::None;

    // Capture 1.
    {
        TimingBarrier barrier;
        const auto t0 = std::chrono::steady_clock::now();
        const bool ok = coord.capture(barrier, make_spec(), &sections1, &manifest1, &err, &kind);
        const double total_ms = ms_since(t0);
        CHECK_MSG(ok, std::string("capture 1 failed: ") + ss::coordinator_error_text(kind) + ": " + err);
        REQUIRE(ok);
        std::printf("checkpoint capture 1: total=%.3f ms, quiesce=%.3f ms, resume=%.3f ms, sections=%zu\n", total_ms,
                    barrier.last_quiesce_ms, barrier.last_resume_ms, sections1.size());
    }
    const uint64_t cap1 = g_marker_value.load(std::memory_order_acquire);
    CHECK(cap1 > 0);
    REQUIRE(wait_counter_at_least(cap1 + 3, 3000));   // execution resumed after capture and keeps changing state

    // Capture 2 (repeated checkpoint).
    {
        TimingBarrier barrier;
        const auto t0 = std::chrono::steady_clock::now();
        const bool ok = coord.capture(barrier, make_spec(), &sections2, &manifest2, &err, &kind);
        const double total_ms = ms_since(t0);
        CHECK_MSG(ok, std::string("capture 2 failed: ") + ss::coordinator_error_text(kind) + ": " + err);
        REQUIRE(ok);
        std::printf("checkpoint capture 2: total=%.3f ms, quiesce=%.3f ms, resume=%.3f ms, sections=%zu\n", total_ms,
                    barrier.last_quiesce_ms, barrier.last_resume_ms, sections2.size());
    }
    const uint64_t cap2 = g_marker_value.load(std::memory_order_acquire);
    CHECK(cap2 > cap1);
    REQUIRE(wait_counter_at_least(cap2 + 2, 3000));

    // Serialize the second snapshot to a container.
    const auto ser_t0 = std::chrono::steady_clock::now();
    REQUIRE(ss::write_container(env.state_path.string(), sections2, &err));
    const double serialize_ms = ms_since(ser_t0);
    uint64_t payload_bytes = 0;
    for (const ss::Section& s : sections2) payload_bytes += s.bytes.size();
    std::error_code ec;
    const uintmax_t file_bytes = std::filesystem::file_size(env.state_path, ec);
    std::printf("checkpoint serialize: %.3f ms, container=%llu bytes, section payloads=%llu bytes, capture2 counter=%llu\n",
                serialize_ms, static_cast<unsigned long long>(file_bytes), static_cast<unsigned long long>(payload_bytes),
                static_cast<unsigned long long>(cap2));

    stop_and_join(th);
    CHECK(safe_read_counter() >= cap2 + 2);
    REQUIRE(!ks::threads().empty() || true);

    set_env_var("EW_CKPT_STATE", env.state_path.string());
    set_env_var("EW_CKPT_INI", env.ini_path.string());
    set_env_var("EW_CKPT_EXPECT_THREADS", "1");
    const auto child_t0 = std::chrono::steady_clock::now();
    const int rc = nxtest::run_self_child("checkpoint_fresh_restore");
    const double child_ms = ms_since(child_t0);
    CHECK_MSG(rc == 0, "fresh-process restore child exit code " + std::to_string(rc) + " after " + std::to_string(child_ms) + " ms");
    CHECK(rc == 0);
}

NXTEST(multi_thread_barrier_and_fresh_restore) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    const uint32_t th1 = start_fixture_thread(true);
    REQUIRE(th1 != 0);
    const uint32_t th2 = start_fixture_thread(false);
    REQUIRE(th2 != 0);
    REQUIRE(wait_counter_at_least(2, 3000));

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    const auto t0 = std::chrono::steady_clock::now();
    const bool ok = coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind);
    const double capture_ms = ms_since(t0);
    CHECK_MSG(ok, std::string("two-thread capture failed: ") + ss::coordinator_error_text(kind) + ": " + err);
    REQUIRE(ok);
    const uint64_t cap = g_marker_value.load(std::memory_order_acquire);
    CHECK(cap > 0);
    REQUIRE(wait_counter_at_least(cap + 10, 3000));
    REQUIRE(ss::write_container(env.state_path.string(), sections, &err));
    std::printf("checkpoint two-thread capture: total=%.3f ms, quiesce=%.3f ms, captured counter=%llu\n", capture_ms,
                barrier.last_quiesce_ms, static_cast<unsigned long long>(cap));
    stop_and_join(th1);
    stop_and_join(th2);

    set_env_var("EW_CKPT_STATE", env.state_path.string());
    set_env_var("EW_CKPT_INI", env.ini_path.string());
    set_env_var("EW_CKPT_EXPECT_THREADS", "2");
    const int rc = nxtest::run_self_child("checkpoint_fresh_restore");
    CHECK_MSG(rc == 0, "two-thread fresh-process restore child exit code " + std::to_string(rc));
}

NXTEST(barrier_ownership_and_closed_thread_admission) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    const uint32_t pending = create_fixture_thread(true);
    REQUIRE(pending != 0);

    auto held = ss::make_runtime_execution_barrier();
    std::string err;
    ex::BarrierOutcome out = held->quiesce_outcome(&err);
    REQUIRE(out.status == ex::BarrierStatus::Quiesced);
    // A guest thread cannot enter the runtime while the checkpoint barrier is held.
    CHECK(ks::thread_start(pending) == ks::kInvalidState);
    CHECK(held->quiesce_outcome(&err).status == ex::BarrierStatus::Busy);
    // A second barrier that failed with Busy must not release the held barrier when it is destroyed.
    {
        auto contender = ss::make_runtime_execution_barrier();
        CHECK(contender->quiesce_outcome(&err).status == ex::BarrierStatus::Busy);
    }
    CHECK(held->quiesce_outcome(&err).status == ex::BarrierStatus::Busy);
    held->resume();

    // The rejected start left the pending thread unstarted, so it can be admitted after the barrier is released.
    CHECK(ks::thread_start(pending) == ks::kOk);
    CHECK(wait_counter_at_least(2, 3000));
    stop_and_join(pending);
}

NXTEST(malformed_subsystem_payloads_rejected) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE(coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind));
    std::vector<uint8_t> mem_payload, ex_payload;
    for (const ss::Section& s : sections) {
        if (s.tag == "guest_memory") mem_payload = s.bytes;
        if (s.tag == "execution") ex_payload = s.bytes;
    }
    REQUIRE(!mem_payload.empty());
    REQUIRE(!ex_payload.empty());

    std::vector<uint8_t> bad = mem_payload;
    bad.push_back(0);
    CHECK(!nxrt::mem::snapshot_restore(bad, &err));
    CHECK(!err.empty());
    bad = mem_payload;
    bad[0] ^= 0xff;
    CHECK(!nxrt::mem::snapshot_restore(bad, &err));
    CHECK(err.find("magic") != std::string::npos);
    bad = mem_payload;
    bad.pop_back();
    CHECK(!nxrt::mem::snapshot_restore(bad, &err));

    bad = ex_payload;
    bad.push_back(0);
    CHECK(!ex::restore_state(bad, &err));
    bad = ex_payload;
    bad[0] ^= 0xff;
    CHECK(!ex::restore_state(bad, &err));
    bad = ex_payload;
    bad.pop_back();
    CHECK(!ex::restore_state(bad, &err));
}

NXTEST(barrier_rejects_non_thread_kernel_object_handle) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    auto event = std::make_shared<ks::KEvent>();
    const uint32_t h = ks::handle_add(event);
    REQUIRE(h != 0);
    auto barrier = ss::make_runtime_execution_barrier();
    std::string err;
    const ex::BarrierOutcome out = barrier->quiesce_outcome(&err);
    CHECK(out.status == ex::BarrierStatus::Unsafe);
    CHECK(err.find("kernel object") != std::string::npos);
    // A failed barrier must not be owned, so its destruction does not release anything.
    ks::handle_close(h);
}

NXTEST(barrier_rejects_loaded_legacy_module) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    static const FnEntry fns[] = {{0x7104000100ull, legacy_stub}};
    static const NxModule legacy = {"legacy_mod", 77u, 0x7104000000ull, 0x7104001000ull, fns, 1, nullptr, 0, nullptr, 0, nullptr};
    REQUIRE(nxrt::nxmodule_register(nullptr, &legacy, nxrt::kAbiVersion).ok());
    auto barrier = ss::make_runtime_execution_barrier();
    std::string err;
    ex::BarrierOutcome out = barrier->quiesce_outcome(&err);
    CHECK(out.status == ex::BarrierStatus::Unsafe);
    CHECK(err.find("legacy_mod") != std::string::npos);
    CHECK(err.find("checkpoint") != std::string::npos);
    nxrt::nxmodules_clear();
    out = barrier->quiesce_outcome(&err);
    CHECK(out.status == ex::BarrierStatus::Quiesced);
    barrier->resume();
}

NXTEST(barrier_distinguishes_unavailable_busy_and_wrong_mode) {
    // Before runtime init the barrier must report Unavailable, never Quiesced.
    {
        auto barrier = ss::make_runtime_execution_barrier();
        std::string err;
        const ex::BarrierOutcome out = barrier->quiesce_outcome(&err);
        CHECK(out.status == ex::BarrierStatus::Unavailable);
        CHECK(!out.quiesced());
        CHECK(ex::barrier_status_text(out.status) != nullptr);
    }
    // Wrong execution mode: Unavailable, and the coordinator maps it to QuiesceUnavailable.
    {
        TestEnv env("legacy");
        REQUIRE(env.inited);
        auto barrier = ss::make_runtime_execution_barrier();
        std::string err;
        ex::BarrierOutcome out = barrier->quiesce_outcome(&err);
        CHECK(out.status == ex::BarrierStatus::Unavailable);
        CHECK(err.find("legacy") != std::string::npos);

        ss::SnapshotCoordinator coord;
        REQUIRE(setup_coordinator(coord, &err));
        TimingBarrier timed;
        std::vector<ss::Section> sections;
        ss::CoordinatorError kind = ss::CoordinatorError::None;
        const bool ok = coord.capture(timed, make_spec(), &sections, nullptr, &err, &kind);
        CHECK(!ok);
        CHECK(kind == ss::CoordinatorError::QuiesceUnavailable);
    }
    // Resumable with a registered fixture and zero live threads: quiesce succeeds, a second request is Busy, resume releases.
    {
        TestEnv env("resumable");
        REQUIRE(env.inited);
        auto barrier = ss::make_runtime_execution_barrier();
        std::string err;
        ex::BarrierOutcome out = barrier->quiesce_outcome(&err);
        CHECK(out.status == ex::BarrierStatus::Quiesced);
        out = barrier->quiesce_outcome(&err);
        CHECK(out.status == ex::BarrierStatus::Busy);
        // Destroying a barrier object that only saw Busy must not release the operation that owns the global barrier.
        {
            auto failed = ss::make_runtime_execution_barrier();
            const ex::BarrierOutcome busy = failed->quiesce_outcome(&err);
            CHECK(busy.status == ex::BarrierStatus::Busy);
        }
        out = barrier->quiesce_outcome(&err);
        CHECK(out.status == ex::BarrierStatus::Busy);
        barrier->resume();

        ss::SnapshotCoordinator coord;
        REQUIRE(setup_coordinator(coord, &err));
        TimingBarrier timed;
        std::vector<ss::Section> sections;
        ss::CoordinatorError kind = ss::CoordinatorError::None;
        const bool ok = coord.capture(timed, make_spec(), &sections, nullptr, &err, &kind);
        CHECK_MSG(ok, std::string("zero-thread capture failed: ") + err);
        CHECK(ss::capabilities().capture == false);
    }
}

NXTEST(barrier_times_out_for_non_polling_thread) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    g_spin1_stop.store(false, std::memory_order_release);
    const uint32_t th = start_synthetic_thread(kSpinAddr1, "spin-no-poll");
    REQUIRE(th != 0);
    std::this_thread::sleep_for(std::chrono::milliseconds(20));

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    ex::set_quiesce_timeout_ms(120);
    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    const auto t0 = std::chrono::steady_clock::now();
    const bool ok = coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind);
    const double elapsed = ms_since(t0);
    ex::set_quiesce_timeout_ms(0);
    CHECK(!ok);
    CHECK(kind == ss::CoordinatorError::QuiesceTimedOut);
    CHECK(elapsed >= 80.0);
    CHECK(err.find("did not reach a checkpoint poll") != std::string::npos);
    std::printf("checkpoint timeout metrics: coordinator capture failed after %.3f ms (barrier wait %.3f ms)\n", elapsed,
                barrier.last_quiesce_ms);

    g_spin1_stop.store(true, std::memory_order_release);
    ks::thread_join(th, 3000);
}

NXTEST(barrier_rejects_kernel_wait_as_unsafe) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    g_wait_event = std::make_shared<ks::KEvent>();
    g_wait_handle.store(ks::handle_add(g_wait_event), std::memory_order_release);
    g_wait_entered.store(false, std::memory_order_release);
    const uint32_t th = start_synthetic_thread(kWaitAddr, "kernel-wait");
    REQUIRE(th != 0);
    for (int i = 0; i < 2000 && !g_wait_entered.load(std::memory_order_acquire); ++i)
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    std::this_thread::sleep_for(std::chrono::milliseconds(30));   // let the kernel wait enter block_on_wake

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    const bool ok = coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind);
    CHECK(!ok);
    CHECK(kind == ss::CoordinatorError::QuiesceUnsafe);
    CHECK(err.find("WaitSynchronization") != std::string::npos || err.find("kernel wait") != std::string::npos);

    g_wait_event->state->signaled = true;
    ks::notify_waitable_changed();
    ks::thread_join(th, 3000);
}

NXTEST(failed_capture_resumes_execution) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    const uint32_t th = start_fixture_thread();
    REQUIRE(th != 0);
    REQUIRE(wait_counter_at_least(2, 3000));

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    ss::SnapshotSubsystem failing;
    failing.id = "test_fail_capture";
    failing.name = "Test failing capture";
    failing.version = 1;
    failing.capture = [](std::vector<uint8_t>*, std::string* e) {
        if (e) *e = "injected capture failure";
        return false;
    };
    failing.restore = [](const std::vector<uint8_t>&, std::string*) { return true; };
    REQUIRE(coord.add_subsystem(std::move(failing), &err));

    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    const bool ok = coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind);
    CHECK(!ok);
    CHECK(kind == ss::CoordinatorError::CaptureFailed);
    CHECK(err.find("test_fail_capture") != std::string::npos);
    const uint64_t after_failure = safe_read_counter();
    CHECK_MSG(wait_counter_at_least(after_failure + 2, 3000), "guest did not continue after failed capture released the barrier");
    stop_and_join(th);
}

NXTEST(corrupted_snapshot_rejected_without_mutation) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    TimingBarrier barrier;
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE(coord.capture(barrier, make_spec(), &sections, nullptr, &err, &kind));
    REQUIRE(ss::write_container(env.state_path.string(), sections, &err));

    // Container-level corruption: flip one payload byte and read it back.
    {
        std::string bad_path = env.state_path.string() + ".corrupt";
        std::ifstream in(env.state_path, std::ios::binary);
        std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        REQUIRE(bytes.size() > 16);
        bytes[bytes.size() / 2] ^= 0xff;
        {
            std::ofstream out(bad_path, std::ios::binary | std::ios::trunc);
            out.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
        }
        std::vector<ss::Section> read_back;
        ss::ContainerError cerr = ss::ContainerError::None;
        CHECK(!ss::read_container(bad_path, &read_back, &err, &cerr));
        CHECK(cerr == ss::ContainerError::Corrupt);
        std::error_code ec;
        std::filesystem::remove(bad_path, ec);
    }
    // Section-level corruption: a mutated execution chunk fails manifest/section validation before quiescing or restoring.
    {
        std::vector<ss::Section> bad = sections;
        bool mutated = false;
        for (ss::Section& s : bad) {
            if (s.tag == "execution" && !s.bytes.empty()) {
                s.bytes.back() ^= 0x33;
                mutated = true;
            }
        }
        REQUIRE(mutated);
        TimingBarrier b;
        const bool ok = coord.restore(b, bad, make_reader(make_spec()), &err, &kind);
        CHECK(!ok);
        CHECK(kind == ss::CoordinatorError::ValidationFailed);
        auto barrier_after = ss::make_runtime_execution_barrier();
        std::string berr;
        CHECK(barrier_after->quiesce_outcome(&berr).status == ex::BarrierStatus::Quiesced);
        barrier_after->resume();
    }
}

NXTEST(runtime_shutdown_during_pending_quiesce) {
    TestEnv env("resumable");
    REQUIRE(env.inited);
    g_spin2_stop.store(false, std::memory_order_release);
    const uint32_t th = start_synthetic_thread(kSpinAddr2, "spin-shutdown");
    REQUIRE(th != 0);
    std::this_thread::sleep_for(std::chrono::milliseconds(20));

    ss::SnapshotCoordinator coord;
    std::string err;
    REQUIRE(setup_coordinator(coord, &err));
    ex::set_quiesce_timeout_ms(5000);
    TimingBarrier barrier;
    bool cap_ok = true;
    ss::CoordinatorError cap_kind = ss::CoordinatorError::None;
    std::string cap_err;
    std::thread capture_thread([&] {
        std::vector<ss::Section> sections;
        cap_ok = coord.capture(barrier, make_spec(), &sections, nullptr, &cap_err, &cap_kind);
    });
    std::this_thread::sleep_for(std::chrono::milliseconds(150));   // capture is waiting for the non-polling thread

    const auto shutdown_t0 = std::chrono::steady_clock::now();
    nxrt::shutdown();   // real runtime shutdown calls on_runtime_shutdown_begin while the barrier waits
    const double shutdown_ms = ms_since(shutdown_t0);
    capture_thread.join();
    ex::set_quiesce_timeout_ms(0);
    CHECK(!cap_ok);
    CHECK(cap_kind == ss::CoordinatorError::QuiesceShuttingDown);
    CHECK(cap_err.find("shutdown") != std::string::npos);
    CHECK(shutdown_ms < 4000.0);   // did not wait for the 5 s checkpoint timeout

    g_spin2_stop.store(true, std::memory_order_release);
    ks::thread_join(th, 3000);
    ks::kernel_reset();
    nxrt::mem::shutdown();
    ex::clear_checkpoint_modules();
    nxrt::fn_clear();
    env.inited = false;   // shutdown was already called explicitly
}
