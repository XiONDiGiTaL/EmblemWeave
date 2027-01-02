// SPDX-License-Identifier: GPL-3.0-or-later
#include "nxrt/runtime.h"

#include <cstdlib>
#include <mutex>

#include "nxrt/aether.h"
#include "nxrt/audio_sink.h"
#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/dispatch.h"
#include "nxrt/execution.h"
#include "nxrt/eh.h"
#include "nxrt/ftrace.h"
#include "nxrt/gauge.h"
#include "nxrt/hooks.h"
#include "nxrt/ipc.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/memguard.h"
#include "nxrt/memory.h"
#include "nxrt/module.h"
#include "nxrt/movie.h"
#include "nxrt/movie_vdec.h"
#include "nxrt/video_codec.h"
#include "nxrt/nxmodule.h"
#include "nxrt/platform.h"
#include "nxrt/services.h"
#include "nxrt/svc.h"
#include "nxrt/symbols.h"
#include "nxrt/timestep.h"
#include "nxrt/tt.h"

namespace nxrt {
void install_switch2_hle();   // src/core/switch2.cpp
void trace_sites_install();   // src/diag/trace_sites.cpp
namespace {
std::mutex g_lock;
bool g_up = false;
bool g_init_started = false;   // init has run at least once: shutdown must tear down what it started, even if it failed
bool g_services_registered = false;   // whether register_all() ran, so shutdown resets the service-owned threads exactly once
}  // namespace

bool init(const InitOptions& opt) {
    std::lock_guard<std::mutex> lk(g_lock);
    if (g_up) return true;
    g_init_started = true;
    const char* ini = opt.ini_path ? opt.ini_path : std::getenv("NXRT_INI");
    config_load_file(ini && *ini ? ini : "emblemweave.ini");
    LogOptions lo;
    lo.path = opt.log_path;
    log_init(lo);
    diag_session_begin();
    NXLOG_I("runtime", "WeaveCore starting (ABI %s, session %s)", abi_source(), diag_session_id());
    diag_note_event("runtime", "initialisation started");
    {
        // The Windows build links with a 128 MiB main stack (/STACK:134217728). Linux starts with the shell's
        // soft RLIMIT_STACK (often 8 MiB), so lifted event/cinematic nesting can exhaust it. Raise the soft limit
        // before any guest code runs; the hard limit, when lower, is left untouched and logged.
        int64_t mb = config_get_int("threads", "main_stack_mb", 128);
        if (mb < 1) mb = 128;
        if (mb > 4096) mb = 4096;
        const std::size_t want = static_cast<std::size_t>(mb) << 20;
        std::size_t actual = 0;
        if (!platform::ensure_main_stack_limit(want, &actual)) {
            NXLOG_W("runtime", "host main-thread stack: requested %lld MiB, but the system limit is %zu MiB ([threads] main_stack_mb); raise the hard stack limit if deep events fail",
                    static_cast<long long>(mb), actual == ~std::size_t{0} ? 0 : actual >> 20);
        } else if (actual != 0) {
            if (actual == ~std::size_t{0}) NXLOG_I("runtime", "host main-thread stack limit: unlimited");
            else NXLOG_I("runtime", "host main-thread stack limit: %zu MiB", actual >> 20);
        }
    }
    if (opt.load_symbols) {
        size_t n = symbols_load_map();
        NXLOG_I("runtime", "host symbols: %zu from the linker map%s%s", n, n ? " " : " (no map next to the exe or in its PDB's folder: host frames show module+offset only)", n ? symbols_map_path().c_str() : "");
    }
    if (opt.crash_handler) crash_install();
    aether::init();             // AETHER: automatic hardware detection, policy and telemetry (src/aether)
    bool ok = true;
    if (opt.memory_init && !mem::init()) {
        NXLOG_E("runtime", "address-space layout could not be reserved");
        diag_note_event("memory", "fixed address-space layout could not be reserved");
        ok = false;
    }
    svc_init();
    kernel::init_kernel_locks();
    kernel::init_thread_list_lock();
    kernel::install_spin_hint();
    kernel::starvation_guard_start();
    if (opt.services) {
        services::register_all();
        g_services_registered = true;
        kernel::install_busy_mutex_hle();   // the SDK's spin lock yields under the console core model
        media::install_movie_hle();   // movie:: on Media Foundation ([media] movie = off keeps the library in subsdk0); Switch 1 only
        media::install_video_codec_hle();   // Switch 2: nn::codec VP9/VP8 decoders + fences on libvpx (src/media/video_codec.cpp)
        media::install_movie_decoder_hle();   // Switch 2: movie::VideoDecoder on dav1d for AV1 movies (src/media/movie_vdec.cpp)
        install_switch2_hle();        // Switch 2: the GPU driver boot answers on the host (src/core/switch2.cpp)
        trace_sites_install();        // [diag] trace_sites: bring-up register probes at mid hook sites (src/diag/trace_sites.cpp)
    }
    if (opt.memguard) memguard_start();
    if (opt.watchdog) watchdog_start();
    config_log_effective();
    hitch_start();              // frame summary every 10 s and a line per frame over 50 ms ([diag] hitch_log / hitch_summary_s / hitch_ms); on by default
    soak_start();               // gauge sampler ([diag] soak_csv); a no-op when unset
    prof_sampler_start();       // sampling profiler ([prof] sample_hz); a no-op when unset
    ft::start_from_config();    // frame trace ([prof] trace); a no-op when unset
    tt::init();                 // test tooling (deterministic mode, scripted runs, traces); a no-op unless a [test] key asks for it
    timestep::init();           // real-time frame step for the game ([time] section; the hooks do nothing until the lifted game calls them)
    diag_note_event("runtime", ok ? "initialisation complete" : "initialisation failed after workers started");
    g_up = ok;
    if (ok) nxrt::execution::on_runtime_init(nxrt::execution::configured_mode());
    return ok;
}

std::string summary() {
    std::string s;
    s += svc_summary() + "\n";
    s += ipc::ipc_summary();
    s += "audio: " + audio::stats_report() + "\n";
    size_t stubs = 0, called_stubs = 0;
    for (auto& h : hle_list()) {
        stubs += h.stub;
        if (h.stub && h.calls) {
            called_stubs++;
            s += "hle stub called " + std::to_string(h.calls) + "x: " + h.name + "\n";
        }
    }
    s += "hle: " + std::to_string(hle_count()) + " thunks, " + std::to_string(stubs) + " logging stubs (" + std::to_string(called_stubs) + " called)\n";
    {
        eh::Stats e = eh::stats();
        s += "lifted modules: " + std::to_string(nxmodules().size()) + ", imports through the registry: " + std::to_string(import_calls()) + ", site hooks: " +
             std::to_string(hook_count()) + " (calls: inline " + std::to_string(hook_site_calls(HookKind::Inline)) + ", mid " + std::to_string(hook_site_calls(HookKind::Mid)) +
             ", entry " + std::to_string(hook_site_calls(HookKind::Entry)) + ")\n";
        // Only present when two hooks share one site: the report then names the chain and its order, so a mod that changed
        // another mod's site is visible in the same text the crash and freeze reports carry.
        char conflicts[1024];
        if (hook_conflict_report(conflicts, sizeof conflicts) > 0) s += "hook chains: " + std::string(conflicts);
        s += "c++ exceptions: " + std::to_string(e.raised) + " raised, " + std::to_string(e.resumed) + " resumed, " + std::to_string(e.caught) + " caught, " +
             std::to_string(e.cleanups) + " cleanup landings, " + std::to_string(e.uncaught) + " uncaught, " + std::to_string(e.frames_walked) + " frames walked\n";
    }
    s += "lifted functions: " + std::to_string(fn_count()) + ", modules: " + std::to_string(modules().size()) + ", live threads: " +
         std::to_string(kernel::thread_count_running()) + ", handles open: " + std::to_string(kernel::handle_count()) + "\n";
    s += aether::summary();
    return s;
}

void shutdown() {
    std::lock_guard<std::mutex> lk(g_lock);
    if (!g_init_started) return;
    nxrt::execution::on_runtime_shutdown_begin();
    diag_note_event("runtime", "shutdown started");
    if (g_up) NXLOG_I("runtime", "end-of-run summary:\n%s", summary().c_str());
    timestep::shutdown();
    tt::shutdown();
    ft::stop();
    prof_sampler_stop();
    soak_stop();
    hitch_stop();
    watchdog_stop();
    kernel::starvation_guard_stop();
    memguard_stop();
    // Service-owned workers (audren DSP, audout pacing, HID sampling, VI vsync) are not runtime workers, but they access the same
    // process state and must not outlive a failed or successful runtime attempt. reset_all() stops each one; registry_reset() makes a
    // later init's register_all() start from a clean registry. Both are idempotent.
    if (g_services_registered) {
        services::reset_all();
        ipc::registry_reset();
        g_services_registered = false;
    }
    audio::stop_periodic_stats();
    aether::shutdown();
    nxrt::execution::on_runtime_shutdown_complete();
    diag_note_event("runtime", "shutdown complete");
    log_flush();
    g_up = false;
    g_init_started = false;
}

bool initialised() {
    std::lock_guard<std::mutex> lk(g_lock);
    return g_up;
}

}  // namespace nxrt
