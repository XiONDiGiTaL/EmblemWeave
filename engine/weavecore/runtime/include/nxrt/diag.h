// SPDX-License-Identifier: GPL-3.0-or-later
// Diagnostics: crash report ("HOST EXCEPTION"), thread registry, recent-file ring, freeze watchdog.
// Ideas from smo-recomp (runtime/core/hostrt.c crash_filter, docs/debugging.md), SuperMarioWonderRecomp
// (kernel_watch.cpp hang report, hle_fs.cpp recent files) and ssbu-recomp (tests/DEBUG_MODE.md).
#pragma once
#include <cstdint>
#include <functional>
#include <string>
#include <vector>

#include "nxrt/abi.h"

namespace nxrt {

// ---- runtime session and recent diagnostic events -------------------------------------------------------------------
// A short, random per-process identifier printed with crash/freeze reports and the start-of-run log line. It contains no
// personal information; it exists so a report, its log and a user's description can be tied to the same run.
const char* diag_session_id();
// Starts a runtime session: keeps the process's id, resets the breadcrumb ring and its time origin. Called by runtime::init;
// safe to call again (the id does not change within a process).
void diag_session_begin();
// Records one important lifecycle event (loader, hooks, mods, graphics device loss, a watchdog firing, ...). The ring keeps the
// newest 32 entries and truncates long text; it is meant for state changes, not per-frame logging. Safe from any thread.
void diag_note_event(const char* subsystem, const char* text);
// The breadcrumb ring, oldest first, formatted for a report: "[  12.345 tid=1234 mods] ...".
std::vector<std::string> diag_recent_events();
void diag_clear_events();   // tests

// ---- thread registry ------------------------------------------------------------------------------------------------
// Every host thread that runs guest code (and the main thread) registers itself so that the crash handler can print its
// Ctx and the watchdog can dump its stack. The registry is independent of the kernel's thread objects.
struct ThreadRecord {
    std::string name;
    uint32_t host_tid = 0;        // GetCurrentThreadId
    void* host_handle = nullptr;  // a real HANDLE opened with THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION
    ::Ctx* ctx = nullptr;         // guest registers of the thread (may be null for a host-only thread)
    uint64_t guest_tid = 0;       // kernel thread id (0 = none)
};
// Registers the calling thread (duplicates the pseudo handle into a real one). Sets the thread-local "current Ctx" used by
// the crash handler. Returns the record index (handle for diag_unregister_thread).
size_t diag_register_thread(const char* name, ::Ctx* ctx, uint64_t guest_tid = 0);
void diag_unregister_thread();                 // the calling thread; closes its handle
void diag_set_thread_ctx(::Ctx* ctx);          // the Ctx now running on this thread (call_guest nesting restores the old one)
::Ctx* diag_thread_ctx();                      // thread-local current Ctx or nullptr
std::vector<ThreadRecord> diag_threads();      // snapshot of the registry (names, tids, Ctx only: host_handle is always null; use diag_threads_dup for a usable handle)
// Like diag_threads, but every host_handle is a private duplicate made under the registry lock, so a thread that unregisters meanwhile cannot
// close it under the caller. The caller must pass the vector to diag_threads_release when done.
std::vector<ThreadRecord> diag_threads_dup();
#if defined(_WIN32)
// True on a thread that is walking another (suspended) thread's stack (diag/stackwalk.cpp): a fault there is the walk's own, caught by
// it. The runtime's fault handlers pass it on untouched, since the suspended thread may hold the locks they take.
bool stack_walk_faulting();
#endif
void diag_threads_release(std::vector<ThreadRecord>& recs);   // closes the duplicates and clears the vector

// ---- recent files ------------------------------------------------------------------------------------------------------
// A ring of the last 32 file/dir opens of any thread, printed by the crash handler: what the game was loading.
void diag_note_file(const char* what, const char* path);       // what: "open", "dir", "read", ...
std::vector<std::string> diag_recent_files();                  // oldest first, "[tid] what path"
std::string diag_last_file();                                  // newest entry for this thread, else newest overall; "" when empty
void diag_clear_recent_files();

// ---- last zstd error ----------------------------------------------------------------------------------------------------
// The last native zstd failure (runtime/games/fortunesweave/fortunesweave_hle.cpp): the newest recent-file entry for the failing thread (or the
// newest overall when that thread has none; normally the file being decoded), then ZSTD_getErrorName with the code, source size
// and destination capacity, or "".
// The crash report prints it: the game may then copy the error code (-20) as a length and fault in an unrelated memcpy (#77).
void diag_set_zstd_error(const char* text);
std::string diag_last_zstd_error();

// ---- crash handler -------------------------------------------------------------------------------------------------------
struct CrashOptions {
    const char* report_path = nullptr;   // nullptr: "<exe name>_crash.txt" next to the exe; "" = no file
    bool terminate = true;               // after reporting: ExitProcess(exit_code) via TerminateProcess; false in tests
    uint32_t exit_code = 4;
    // Called with the finished report text before termination (tests). May be null.
    void (*on_report)(const char* text, void* user) = nullptr;
    void* user = nullptr;
};
// Installs SetUnhandledExceptionFilter (+ a vectored handler for stack overflow and guest traps 0xE0000001/2). Idempotent.
void crash_install(const CrashOptions& opt = {});
void crash_uninstall();
// Builds the report text for an exception without terminating (also used by the self-test).
// Layout (every section is always present, with "(none)" when it has nothing):
//   HOST EXCEPTION 0x<code> at host address 0x<addr> on thread <name> (tid N)
//     in <module> at offset 0x..        (symbolised through symbols.h: "module+0x.. (symbol+0x..)")
//     reading|writing|executing address 0x...        (access violations only)
//   last guest function entered: f_<hex>             (guest_function_of(rip), else Ctx-based when the ABI has one)
//   guest registers: x0..x30, sp, pc-ish, tpidr, tpidrro   (from the thread's registered Ctx)
//   guest frame chain (x29): lr=<hex> <- <hex> ...
//   host call stack (innermost first): module+0xOFFSET (symbol+0x..)   up to 32 frames, via RtlVirtualUnwind
//   guest call stack (innermost first): f_<hex> ...        (lifted functions found on the host stack)
//   threads: one line per registered thread (name, guest tid, lr)
//   recent runtime events (oldest first): ...           (diag_note_event ring, including module and mod activity)
//   last files opened (oldest first): ...
//   last zstd error: ...                             (fortunesweave_hle.cpp's last native zstd failure: newest recent-file entry, error, sizes)
std::string crash_build_report(void* exception_pointers /* EXCEPTION_POINTERS* */);
// The file the crash report goes to: the path given to crash_install, else "<exe name>_crash.txt" next to the exe ("" = no file). The memory guard
// writes its report there too.
std::string crash_report_path();
// Optional Windows minidump: `[diag] minidump = on` (NXRT_DIAG_MINIDUMP) makes crash_install derive <report>.dmp from the
// text report path, validate its folder at installation, and write MiniDumpNormal + thread-info after the text report and before
// termination. It is best-effort: a failed or timed-out write never changes the text report or the exit code. Empty when disabled.
std::string crash_minidump_path();
// Stable lower-case name for a Windows/runtime exception code (access_violation, stack_overflow, guest_trap, ...); "unknown"
// otherwise. Printed as `name=<identifier>` in the report's `structured error: error=windows_exception:0x... name=...` line.
const char* crash_error_name(uint32_t code);
// A known problem found before the crash (an incomplete game dump, #64): the report starts with "LIKELY CAUSE: <text>", which the
// launcher shows instead of the bare exit code. "" clears it.
void crash_set_hint(const char* text);
// Windows could not commit the game's heap (mem/memory.cpp): its own "LIKELY CAUSE:" line, first, kept apart from crash_set_hint's so
// setting or clearing it leaves that one alone. "" clears it.
void crash_set_memory_hint(const char* text);
// Number of exceptions the installed handler has turned into reports (tests).
uint32_t crash_exceptions_reported();

// ---- sampling profiler (S34) -----------------------------------------------------------------------------------------
// `[prof] sample_hz` > 0 starts a thread that samples every registered thread's host stack, weighted by the CPU cycles the thread used; the
// folded stacks are written at shutdown to `[prof] sample_out`. The label (a scene name set by the test script) is the first field of each stack.
void prof_sampler_start();
void prof_sampler_stop();
bool prof_sampler_running();
void prof_sampler_label(const char* label);

// ---- freeze watchdog ------------------------------------------------------------------------------------------------------
// A thread checks every poll_ms whether diag_frame_tick() advanced; after `seconds` without a tick it dumps every registered
// thread's host stack (SuspendThread, capture RIP/stack through RtlVirtualUnwind into a fixed buffer, ResumeThread: no
// allocation while a thread is suspended), symbolised, plus guest lr / x29 chain, to the log and to the report file, then calls
// on_fire. It fires once per freeze (re-arms after the next tick).
struct WatchdogOptions {
    double seconds = 0;                  // 0 = [diag] watchdog_seconds (env NXRT_DIAG_WATCHDOG_SECONDS), default 10; < 0 = disabled
    const char* report_path = nullptr;   // nullptr: "<exe name>_freeze.txt" next to the exe; "" = no file
    void (*on_fire)(const char* dump, void* user) = nullptr;
    void* user = nullptr;
    uint32_t poll_ms = 250;
};
void watchdog_start(const WatchdogOptions& opt = {});
void watchdog_stop();
bool watchdog_running();
void diag_progress();                  // a heartbeat that is not a frame: long work that is moving (texture transcodes on a cold cache) keeps the watchdog quiet
void diag_frame_tick();                // call once per presented frame (or any heartbeat)
void diag_frame_tick_nolisten();       // the same without calling the frame listener (the test tooling's own boundary)
void diag_set_frame_listener(void (*fn)());   // called by diag_frame_tick after counting (test tooling's frame source "tick"); null removes it
uint64_t diag_frame_count();
uint32_t watchdog_fire_count();
// Extra sections of the freeze dump: each function returns text (it must never block: the process may be frozen). Registered once at start-up.
void diag_add_report(std::string (*fn)());
std::string diag_thread_dump();        // the dump text the watchdog produces, on demand (also used by the SIGUSR-style "dump_threads" file)
// Time spent by one thread dump. All durations are milliseconds; collect_ms is the wall-clock interruption window (snapshot through the
// last ResumeThread), not the sum of the per-thread fields. Formatting runs after every thread is resumed.
struct ThreadDumpTiming {
    size_t threads = 0;       // threads in the dump (the caller is not one of them)
    size_t suspended = 0;     // SuspendThread calls that succeeded
    size_t resumed = 0;       // ResumeThread calls made to undo them; equal to `suspended` when the dump leaves nothing suspended
    double snapshot_ms = 0;   // copying the registry and duplicating handles, before the first suspend
    double suspend_ms = 0;    // SuspendThread calls
    double context_ms = 0;    // GetThreadContext calls
    double stack_ms = 0;      // RtlVirtualUnwind stack capture
    double resume_ms = 0;     // ResumeThread calls
    double collect_ms = 0;    // start of the dump through the last resume (and through the wait for another dump to finish)
    double format_ms = 0;     // symbolised text generation, with every thread resumed
    double total_ms = 0;      // collect_ms + format_ms
};
std::string diag_thread_dump(ThreadDumpTiming* timing);

// ---- memory snapshot -------------------------------------------------------------------------------------------------------
// Captures a comprehensive memory and resource snapshot for long-session diagnostics (Issue #37).
// Includes: process memory (working set, private bytes, commit, pagefile), all gauge readings,
// VMA video memory budget/usage, NVN deferred destruction queue depth, thread registry, recent file ring.
// Thread-safe, non-blocking (locks held briefly). Intended for before/after scene transition comparison.
struct MemorySnapshot {
    std::string text;   // formatted report
};
MemorySnapshot diag_memory_snapshot();   // captures and formats a full snapshot
// Convenience: returns just the formatted text.
std::string diag_memory_snapshot_text();

}  // namespace nxrt
