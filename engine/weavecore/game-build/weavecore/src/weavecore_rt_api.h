// SPDX-License-Identifier: GPL-3.0-or-later
// The one call between weavecore.exe (linked on the player's PC: the lifted game libraries + weavecore_stub.cpp) and weavecore.dll (the runtime,
// shipped prebuilt with no game code). Plain C, so the two sides may come from different compilers (zig/clang mingw for the exe,
// clang-cl for the DLL). Everything else the lifted code calls (recomp ctx.h: call_indirect, host_import, guest_svc, ...) is exported by
// weavecore.dll as well (src/weavecore_rt.def).
#pragma once
#include <stdint.h>

#define WEAVECORE_RT_API 2u     // 2: nx_hle_zstd_multiframe; bump when this struct or the exported set changes (a field added at the end is told apart by size)

// The processor features a build of the game code needs (tools/build/weavecore_build.py CPU_VARIANTS): the stub passes its build's set
// in cpu_needs, weavecore.dll checks it before the first game instruction (weavecore_cpu.h).
#define WEAVECORE_CPU_CX16   0x01u   // CMPXCHG16B: the guest's 128-bit exclusive pairs (every build)
#define WEAVECORE_CPU_SSE42  0x02u   // SSE3, SSSE3, SSE4.1 and SSE4.2
#define WEAVECORE_CPU_POPCNT 0x04u
#define WEAVECORE_CPU_AVX    0x08u   // with the YMM state enabled by the operating system
#define WEAVECORE_CPU_FMA    0x10u   // FMA3
#define WEAVECORE_CPU_AVX2   0x20u   // AVX2 (only ever set together with AVX)
#define WEAVECORE_CPU_BMI2   0x40u   // BMI2
#define WEAVECORE_CPU_NEEDS_V3_BUILD     (WEAVECORE_CPU_CX16 | WEAVECORE_CPU_SSE42 | WEAVECORE_CPU_POPCNT | WEAVECORE_CPU_AVX | WEAVECORE_CPU_FMA | WEAVECORE_CPU_AVX2 | WEAVECORE_CPU_BMI2)
#define WEAVECORE_CPU_NEEDS_FMA_BUILD    (WEAVECORE_CPU_CX16 | WEAVECORE_CPU_SSE42 | WEAVECORE_CPU_AVX | WEAVECORE_CPU_FMA)   // -mcpu=x86_64+cx16+fma
#define WEAVECORE_CPU_NEEDS_COMPAT_BUILD (WEAVECORE_CPU_CX16 | WEAVECORE_CPU_SSE42 | WEAVECORE_CPU_POPCNT)               // -mcpu=x86_64+cx16+sse4_2+popcnt

#ifdef __cplusplus
extern "C" {
#endif
struct NxModule;
typedef struct WeaveCoreRtModules {
    uint32_t size;         // sizeof(WeaveCoreRtModules)
    uint32_t api;          // WEAVECORE_RT_API
    const struct NxModule *rtld, *main, *sdk, *subsdk0, *subsdk1, *subsdk2;
    const uint32_t *rtld_abi, *main_abi, *sdk_abi, *subsdk0_abi, *subsdk1_abi, *subsdk2_abi;
    uint32_t cpu_needs;    // WEAVECORE_CPU_* of the build (WEAVECORE_CPU_NEEDS_FMA_BUILD when an older stub left it out)
} WeaveCoreRtModules;

int weavecore_rt_main(int argc, char** argv, const WeaveCoreRtModules* mods);
#ifdef __cplusplus
}
#endif
