// C1 lifted boot smoke: register all six wasm64 NX_GUEST_PAGED lifted modules (90,551 + 45,806 + 1,894 + 9,796 + 1,545 + 44
// functions), load/link the six real NSO images from the preloaded ExeFS, adopt the main guest thread and enter lifted rtld at
// 0x7700000000 with x0 = 0, x1 = main thread handle, like the native launcher's default [boot] link = rtld path.
#include <nxrt/config.h>
#include <nxrt/dispatch.h>
#include <nxrt/guest_memory.h>
#include <nxrt/game.h>
#include <nxrt/hooks.h>
#include <nxrt/kernel.h>
#include <nxrt/log.h>
#include <nxrt/module.h>
#include <nxrt/nvn.h>
#include <nxrt/platform.h>
#include <nxrt/nxmodule.h>
#include <nxrt/runtime.h>
#include <emscripten.h>
#include <emscripten/heap.h>
#include <nxrt/diag.h>

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <exception>
#include <cstdlib>
#include <chrono>
#include <thread>
#include <string>

void nxrt_register_game_fefw_core();
namespace nxrt::nvn { void register_all_impls(); }

extern "C" {
extern const NxModule nxmod_main, nxmod_sdk, nxmod_subsdk0, nxmod_subsdk1, nxmod_subsdk2, nxmod_rtld;
extern const uint32_t nxmod_main_abi, nxmod_sdk_abi, nxmod_subsdk0_abi, nxmod_subsdk1_abi, nxmod_subsdk2_abi, nxmod_rtld_abi;
}

namespace {
std::atomic<uint32_t> g_log_lines{0};

#if defined(__EMSCRIPTEN__)
// stdout writes from a pthread worker go through Emscripten's synchronous proxy to the page main thread, so a log line
// printed while the page is busy encoding a batch stalls the game thread.  Runtime logs are posted asynchronously on a
// BroadcastChannel instead; the page appends them to its output element.
EM_JS(void, nx_web_log_async, (const char* s), {
    try {
        if (!self.__nxLogBc) self.__nxLogBc = new BroadcastChannel('nxrt-nvn-log');
        self.__nxLogBc.postMessage(UTF8ToString(Number(s)));
    } catch (e) {}
});
#endif
void log_to_output(nxrt::LogLevel, const char* line, void*) {
    if (g_log_lines.fetch_add(1, std::memory_order_relaxed) >= 80000) return;
#if defined(__EMSCRIPTEN__)
    nx_web_log_async(line);
#else
    std::printf("[log] %s\n", line);
    std::fflush(stdout);
#endif
}

// Movie player setup sites (recomp/games/fefw/main.sites inline 0x7101906550 / 0x7101906634; the same two changes as
// games/fefw/fefw_play.cpp's movie hooks): the host decoder fills frames in CPU buffers, so force the player's frame path
// byte (w21) to 1 and make it allocate/register the 4 frames before their buffers are made.
void web_hook_movie_select(::Ctx* c, uint64_t, void*) {
    c->x[21] = 1;
    static std::atomic<bool> logged{false};
    if (!logged.exchange(true)) {
        std::printf("[web:play] movie player: frames in CPU buffers (host decoder)\n");
        std::fflush(stdout);
    }
}
void web_hook_movie_count(::Ctx* c, uint64_t, void*) {
    const uint64_t player = c->x[19];
    if (!player) return;
    int32_t storage = 0;
    nxrt::guest::read(player + 0xc10, &storage, sizeof storage);
    if (storage != 1) return;
    const uint64_t frames = 4;
    nxrt::guest::store<uint64_t>(player + 0xff8, frames);
}
}  // namespace

int main() {
    std::printf("nxrt lifted boot: start\n");
    std::fflush(stdout);
    // Reserve the whole wasm64 address space up front, while the program is still single-threaded.  Growing a shared
    // WebAssembly.Memory on one thread while other wasm threads are running intermittently traps those threads inside
    // malloc/memset ("memory access out of bounds") in Chrome/V8; once the heap is at MAXIMUM_MEMORY, sbrk/malloc never
    // needs to grow it again.  The guest memory plus host staging allocations peak above 5 GiB, so the full 8 GiB is
    // reserved; presenter-side flow control keeps the page/GPU memory bounded.
    {
        const size_t want = static_cast<size_t>(8589934592ULL);
        const bool grew = emscripten_resize_heap(want);
        uintptr_t* sp = emscripten_get_sbrk_ptr();
        std::printf("heap reserve: %s (%zu MB, sbrk %zu MB)\n", grew ? "ok" : "failed", emscripten_get_heap_size() >> 20,
                    sp ? (*sp >> 20) : 0);
        std::fflush(stdout);
    }
    std::set_terminate([] {
        std::printf("[terminate] C++ terminate called; current exception: ");
        try {
            if (auto e = std::current_exception()) std::rethrow_exception(e);
        } catch (const std::exception& ex) { std::printf("%s\n", ex.what()); }
        catch (...) { std::printf("unknown\n"); }
        std::fflush(stdout);
        std::abort();
    });
    nxrt::log_set_sink(log_to_output, nullptr);   // mirror runtime logs into the page output for boot diagnostics
    nxrt_register_game_fefw_core();               // title facts + save guard from games/fefw

    nxrt::InitOptions opt;
    opt.ini_path = "/tmp/nxrt-web.ini";            // missing file is fine
    opt.log_path = "";                             // no log file; the sink prints lines to stdout
    opt.crash_handler = false;
    opt.watchdog = false;
    opt.memguard = false;
    opt.load_symbols = false;
    opt.memory_init = true;
    opt.services = true;
    const bool ok = nxrt::init(opt);
    std::printf("runtime::init=%d initialised=%d abi=%s\n", ok ? 1 : 0, nxrt::initialised() ? 1 : 0, nxrt::abi_source());
    std::fflush(stdout);
    if (!ok) {
        nxrt::shutdown();
        std::printf("NXRT PROCESS EXIT code=1 (runtime init failed)\nC1 NXRT LIFTED BOOT DONE\n");
        std::fflush(stdout);
        return 1;
    }
    nxrt::config_set("process", "program_id", "0x04007EF01F8AE000");
    nxrt::config_set("nvn", "shader_cache", "/shadercache");   // local agent HTTP cache: SPIR-V + Tint WGSL, on demand
    nxrt::log_set_level(nxrt::LogLevel::Info);    // set Debug/Trace here when diagnosing a boot failure
    nxrt::nvn::install();                          // NVN entry-point stubs; nvnBootstrapLoader is overridden below
    nxrt::nvn::register_all_impls();               // NVN front-end implementations (stub GPU backend on wasm for now)

    struct Spec {
        const char* name;
        uint64_t base;
        const NxModule* nx;
        const uint32_t* abi;
        size_t want;
    };
    const Spec specs[6] = {
        {"rtld", 0x7700000000ULL, &nxmod_rtld, &nxmod_rtld_abi, 44},
        {"main", 0x7100000000ULL, &nxmod_main, &nxmod_main_abi, 90557},
        {"subsdk0", 0x7600000000ULL, &nxmod_subsdk0, &nxmod_subsdk0_abi, 1894},
        {"subsdk1", 0x7640000000ULL, &nxmod_subsdk1, &nxmod_subsdk1_abi, 9796},
        {"subsdk2", 0x7680000000ULL, &nxmod_subsdk2, &nxmod_subsdk2_abi, 1545},
        {"sdk", 0x7500000000ULL, &nxmod_sdk, &nxmod_sdk_abi, 45806},
    };
    nxrt::Module* loaded[6] = {};
    bool all_loaded = true;
    for (int i = 0; i < 6; ++i) {
        nxrt::LoadOptions lo;
        lo.name = specs[i].name;
        lo.base = specs[i].base;
        const std::string path = std::string("/exefs/") + specs[i].name;
        std::string err;
        loaded[i] = nxrt::module_load_nso_file(path.c_str(), lo, &err);
        if (loaded[i]) {
            std::printf("module load %-8s base=0x%llx size=0x%llx symbols=%zu\n", specs[i].name,
                        (unsigned long long)loaded[i]->base(), (unsigned long long)loaded[i]->size(),
                        loaded[i]->symbols().size());
            all_loaded = all_loaded && loaded[i]->base() == specs[i].base;
        } else {
            std::printf("module load %-8s FAILED: %s\n", specs[i].name, err.c_str());
            all_loaded = false;
        }
        std::fflush(stdout);
    }
    bool reg_all = all_loaded;
    for (int i = 0; i < 6 && all_loaded; ++i) {
        const nxrt::RegResult rr = nxrt::nxmodule_register(loaded[i], specs[i].nx, *specs[i].abi);
        std::printf("nxmodule %-8s ok=%d functions=%zu/%zu status=%d %s\n", specs[i].name, rr.ok() ? 1 : 0,
                    rr.functions, specs[i].want, static_cast<int>(rr.status), rr.message.c_str());
        reg_all = reg_all && rr.ok() && rr.functions == specs[i].want;
        std::fflush(stdout);
    }
    if (!reg_all) {
        nxrt::modules_unload_all();
        nxrt::shutdown();
        std::printf("NXRT PROCESS EXIT code=2 (module load/register failed)\nC1 NXRT LIFTED BOOT DONE\n");
        std::fflush(stdout);
        return 2;
    }

    // Like the native boot: the game reaches NVN only through nvnBootstrapLoader, an import the sdk defines. Force it to the
    // runtime's NVN front end and replace the sdk definition in the call table for indirect calls too.
    nxrt::module_override_symbol("nvnBootstrapLoader");
    if (const uint64_t def = nxrt::nxmodule_find_export("nvnBootstrapLoader"))
        if (nxrt::HleFn fn = nxrt::hle_lookup("nvnBootstrapLoader")) nxrt::fn_register(def, fn);

    // Native default [boot] link = rtld: the host maps and protects the images; the lifted rtld guest code relocates them at
    // boot. module_protect_all() only sets page records/protections (bookkeeping on wasm) and leaves the images untouched.
    const bool prot = nxrt::module_protect_all();
    std::printf("module_protect_all=%d\n", prot ? 1 : 0);

    // Movie decoder CPU-frame path hooks. The lifted main includes the site callouts (nx_site_inline) for these addresses.
    nxrt::hook_owned(nxrt::hook_add_inline(0x7101906550ULL, &web_hook_movie_select, nullptr), "web:movie");
    nxrt::hook_owned(nxrt::hook_add_inline(0x7101906634ULL, &web_hook_movie_count, nullptr), "web:movie");

    const uint32_t h = nxrt::kernel::main_thread_adopt(1024ull << 10, "main");
    ::Ctx* ctx = nxrt::kernel::current_ctx();
    std::printf("main_thread_adopt handle=0x%x ctx=%p sp=0x%llx\n", h, static_cast<void*>(ctx),
                ctx ? (unsigned long long)ctx->x[31] : 0ull);
    if (!h || !ctx) {
        nxrt::modules_unload_all();
        nxrt::shutdown();
        std::printf("NXRT PROCESS EXIT code=3 (main thread adopt failed)\nC1 NXRT LIFTED BOOT DONE\n");
        std::fflush(stdout);
        return 3;
    }
    ctx->x[0] = 0;   // rtld entry: x0 = 0 (not an exception entry), x1 = main thread handle, x30 = 0
    ctx->x[1] = h;
    ctx->x[30] = 0;
    for (int i = 0; i < 6; ++i)
        std::printf("module %-8s init_fn=0x%llx init_array=%zu\n", specs[i].name,
                    (unsigned long long)loaded[i]->init_function(), loaded[i]->init_array().size());
    std::printf("pre-rtld g[0x7102169fa8]=0x%llx\n", (unsigned long long)nxrt::guest::load<uint64_t>(0x7102169fa8ull));
    std::printf("entering lifted rtld at 0x7700000000 (x1=0x%x, sp=0x%llx) heap=%.0fMB\n", h, (unsigned long long)ctx->x[31], emscripten_get_heap_size() / 1048576.0);
    std::fflush(stdout);
    // The game's main loop does not return: a diagnostic deadline thread prints the runtime summary and ends the
    // process so the Chrome probe has a deterministic PASS (exit code 124 means the guest was still running cleanly).
    const int deadline_s = static_cast<int>(nxrt::config_get_int("boot", "max_seconds", 20));
    if (deadline_s > 0) {
        std::thread([deadline_s] {
            std::this_thread::sleep_for(std::chrono::seconds(deadline_s));
            std::printf("[boot] %d s deadline reached: runtime summary:\n%s\n", deadline_s, nxrt::summary().c_str());
            std::fflush(stdout);
            nxrt::log_flush();
            nxrt::platform::process_exit(124);
        }).detach();
    }
    try {
        nxrt::dispatch_call(ctx, 0x7700000000ULL);
    } catch (const std::exception& e) {
        std::printf("[boot] C++ exception escaped guest dispatch: %s\n", e.what());
        std::fflush(stdout);
        throw;
    } catch (...) {
        std::printf("[boot] unknown C++ exception escaped guest dispatch\n");
        std::fflush(stdout);
        throw;
    }
    std::printf("rtld returned: x0=0x%llx\n", (unsigned long long)ctx->x[0]);
    std::printf("summary:\n%s\n", nxrt::summary().c_str());
    nxrt::kernel::main_thread_release();
    nxrt::modules_unload_all();
    nxrt::shutdown();
    std::printf("NXRT PROCESS EXIT code=0 (rtld returned)\nC1 NXRT LIFTED BOOT DONE\n");
    std::fflush(stdout);
    return 0;
}
