// SPDX-License-Identifier: GPL-3.0-or-later
// Android bridge for the EmblemWeave launcher shell.
//
// One C entry point, weavecore_android_platform_report(), exercises the runtime's
// nxrt::platform contract (memory, clocks, threads, synchronisation, core
// count) and checks the device Vulkan loader. The Rust launcher dlopens
// libweavecore.so and shows the answer under Diagnostics; a failure in any check
// is named in the report rather than hidden.

#include <android/api-level.h>
#include <dlfcn.h>
#include <sys/mman.h>

#include <cstdio>
#include <cstring>
#include <string>

#include "nxrt/platform.h"

namespace {

struct ThreadArg {
    nxrt::platform::Mutex* mutex;
    nxrt::platform::Cond* cond;
    int flag;
};

void sync_worker(void* raw) {
    auto* arg = static_cast<ThreadArg*>(raw);
    nxrt::platform::mutex_lock(arg->mutex);
    arg->flag = 1;
    nxrt::platform::cond_signal(arg->cond);
    nxrt::platform::mutex_unlock(arg->mutex);
}

const char* vulkan_loader_line(std::string& out) {
    void* lib = dlopen("libvulkan.so", RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        out = "vulkan loader absent";
        return out.c_str();
    }
    using EnumerateVersion = int (*)(uint32_t*);
    auto enumerate = reinterpret_cast<EnumerateVersion>(dlsym(lib, "vkEnumerateInstanceVersion"));
    uint32_t version = 0;
    if (enumerate && enumerate(&version) == 0) {
        out = "vulkan loader " + std::to_string((version >> 22) & 0x7f) + "." +
              std::to_string((version >> 12) & 0x3ff) + "." + std::to_string(version & 0xfff);
    } else {
        out = "vulkan loader present (instance version query failed)";
    }
    dlclose(lib);
    return out.c_str();
}

}  // namespace

extern "C" int weavecore_android_platform_report(char* out, std::size_t cap) {
    using namespace nxrt::platform;
    if (!out || cap == 0) return -1;

    std::string report = "native runtime platform layer: Android";
    report += " | sdk " + std::to_string(android_get_device_api_level());

    const std::size_t page = page_size();
    report += " | page_size " + std::to_string(page) + (page >= 4096 && (page & (page - 1)) == 0 ? "" : " (INVALID)");

    bool mem_ok = false;
    const std::size_t span = page * 4;
    if (void* p = reserve(span)) {
        mem_ok = commit(p, span);
        if (mem_ok) {
            auto* bytes = static_cast<unsigned char*>(p);
            bytes[0] = 7;
            bytes[page * 3] = 9;
            mem_ok = protect(p, span, PROT_READ) && bytes[0] == 7 && bytes[page * 3] == 9 &&
                     protect(p, span, PROT_READ | PROT_WRITE);
            if (mem_ok) bytes[page] = 11;
            mem_ok = mem_ok && bytes[page] == 11;
        }
        release(p, span);
    }
    report += mem_ok ? " | memory ok" : " | memory FAILED";

    const uint64_t hz = clock_hz();
    const int64_t t0 = now_ns();
    sleep_ns(2000000);
    const int64_t t1 = now_ns();
    const bool clock_ok = hz != 0 && t1 - t0 >= 1500000 && t1 - t0 < 500000000;
    report += clock_ok ? " | clock ok" : " | clock FAILED";

    bool sync_ok = false;
    Mutex* m = mutex_create();
    Cond* c = cond_create();
    if (m && c) {
        ThreadArg arg{m, c, 0};
        if (Thread* t = thread_start("nxrt-probe", sync_worker, &arg, 0)) {
            mutex_lock(m);
            for (int attempt = 0; attempt < 200 && !arg.flag; ++attempt) cond_wait_ms(c, m, 10);
            sync_ok = arg.flag != 0;
            mutex_unlock(m);
            thread_join(t);
        }
    }
    if (m) mutex_destroy(m);
    if (c) cond_destroy(c);
    report += sync_ok ? " | thread+sync ok" : " | thread+sync FAILED";

    report += " | physical_cores " + std::to_string(physical_core_count());

    std::string vulkan;
    report += " | " + std::string(vulkan_loader_line(vulkan));

    const int written = std::snprintf(out, cap, "%s", report.c_str());
    if (written < 0) return -1;
    out[cap - 1] = '\0';
    return written;
}
