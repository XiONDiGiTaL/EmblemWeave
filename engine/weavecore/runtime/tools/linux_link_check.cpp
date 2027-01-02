// SPDX-License-Identifier: GPL-3.0-or-later
// Native Linux link/start smoke test for nxrt.
//
// This is deliberately not a game executable. It forces the linker to pull the
// full portable runtime out of libnxrt.a, starts the runtime's configuration,
// logging and address-space setup with the optional Windows-only diagnostics
// disabled, then shuts it down. A failure here is a link or start-up regression
// in the native runtime, before the graphics shell, audio sink or lifted game
// modules are involved.
//
// The real game still needs the six lifted modules, the SDL3/Vulkan graphics
// shell, the native audio sink and the portable game entry point; docs/LINUX.md
// tracks those. Keep this target named a smoke test so CI cannot mistake it for
// a playable native build.
#include <nxrt/runtime.h>

#include <cstdio>

int main() {
    nxrt::InitOptions options;
    options.ini_path = "";
    options.log_path = "";
    options.crash_handler = false;
    options.watchdog = false;
    options.memguard = false;
    options.memory_init = false;
    options.load_symbols = false;
    options.services = false;

    if (!nxrt::init(options)) {
        std::fprintf(stderr, "nxrt_linux_link_check: runtime initialisation failed\n");
        return 1;
    }
    std::printf("nxrt_linux_link_check: runtime linked and initialised (%s)\n", nxrt::abi_source());
    nxrt::shutdown();
    return 0;
}
