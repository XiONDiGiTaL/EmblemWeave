// SPDX-License-Identifier: GPL-3.0-or-later
// The CPU features the game needs, checked before any game code runs (weavecore_main.cpp check_cpu_or_exit, first thing).
//
// What a build requires is the lifted game code's: weavecore.dll itself is baseline x86-64 (SSE2); its AVX2 / FMA3 code (the BC7
// encoder, the UCRT's math, dav1d's assembly) is picked by CPUID at run time. The lifted code is compiled in one of three variants
// (game-build/release/weavecore_build.py CPU_VARIANTS), and weavecore.exe tells the DLL which (weavecore_rt_api.h WeaveCoreRtModules.cpu_needs):
//   v3      -mcpu=x86_64+cx16+sse4_2+popcnt+avx+avx2+bmi2+fma: the fma set plus AVX2 and BMI2. Needs those too: Intel Haswell
//           (2013) / AMD Excavator (2015) and newer.
//   fma     -mcpu=x86_64+cx16+fma: the guest's FMADD / FMLA family is a single vfmadd. Needs FMA3, AVX (FMA implies it in LLVM: VEX
//           encodings anywhere; the OS must have enabled the YMM state, OSXSAVE and XGETBV), SSE4.2 (implied by AVX) and CMPXCHG16B.
//           Intel Haswell (2013) / AMD Piledriver (2012) and newer. Without FMA3 the first one is an illegal instruction (issues 33, 5).
//   compat  -mcpu=x86_64+cx16+sse4_2+popcnt: no FMA3 (fma / fmaf are correctly rounded library calls, sdk/weavecore_fma.c). Needs
//           SSE4.2, POPCNT and CMPXCHG16B: Intel Nehalem (2008) / AMD Bulldozer (2011) and newer, so Sandy / Ivy Bridge and Xeon E5 v1 / v2.
// CMPXCHG16B (-mcx16) in all three: the guest's 128-bit exclusive load/store pairs. Set up builds the variant the processor runs
// (EmblemWeave's setup uses the same rule), so the check fails only when the processor changed or runs neither.
//
// WEAVECORE_CPU_FORCE_MISSING=fma,avx,avx2,bmi2,sse42,popcnt,cx16 (comma list; a test hook) makes the check behave as if those features
// were absent.
#pragma once

// The CPU feature check describes the x86-64 variants of the lifted code. The Android
// arm64 build compiles the same generated C++ for the AArch64 baseline, so it has no
// CPUID leaves to read and its WEAVECORE_CPU_NEEDS is 0.
#if defined(__x86_64__) || defined(_M_X64) || defined(__i386__) || defined(_M_IX86)
#define WEAVECORE_CPU_X86 1
#ifdef _WIN32
#include <intrin.h>
#else
#include <cpuid.h>
#endif
#else
#define WEAVECORE_CPU_X86 0
#endif

#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>

#include "weavecore_rt_api.h"   // WEAVECORE_CPU_*

namespace weavecore_cpu {

#if WEAVECORE_CPU_X86
inline void cpu_id(int* b, int leaf) {
#ifdef _WIN32
    __cpuid(b, leaf);
#else
    unsigned eax = 0, ebx = 0, ecx = 0, edx = 0;
    __get_cpuid(static_cast<unsigned>(leaf), &eax, &ebx, &ecx, &edx);
    b[0] = static_cast<int>(eax);
    b[1] = static_cast<int>(ebx);
    b[2] = static_cast<int>(ecx);
    b[3] = static_cast<int>(edx);
#endif
}

inline void cpu_id_count(int* b, int leaf, int subleaf) {
#ifdef _WIN32
    __cpuidex(b, leaf, subleaf);
#else
    unsigned eax = 0, ebx = 0, ecx = 0, edx = 0;
    __cpuid_count(static_cast<unsigned>(leaf), static_cast<unsigned>(subleaf), eax, ebx, ecx, edx);
    b[0] = static_cast<int>(eax);
    b[1] = static_cast<int>(ebx);
    b[2] = static_cast<int>(ecx);
    b[3] = static_cast<int>(edx);
#endif
}
#endif

struct Report {
    uint32_t have = 0;                              // WEAVECORE_CPU_* present (AVX and FMA only when the OS saves the YMM state)
    bool forced = false;                            // a feature was hidden by WEAVECORE_CPU_FORCE_MISSING
    char brand[64] = {};
    uint32_t missing(uint32_t needs) const { return needs & ~have; }
};

inline Report probe() {
    Report r;
#if !WEAVECORE_CPU_X86
    std::strcpy(r.brand, "ARM64");
    r.have = 0xFFFFFFFFu;
    return r;
#else
    int b[4] = {};
    cpu_id(b, 0x80000000);
    if (static_cast<unsigned>(b[0]) >= 0x80000004u) {
        int* p = reinterpret_cast<int*>(r.brand);
        for (unsigned i = 0; i < 3; i++) cpu_id(p + 4 * i, static_cast<int>(0x80000002u + i));
        r.brand[48] = 0;
    }
    cpu_id(b, 0);
    const int max_leaf = b[0];
    if (max_leaf >= 1) {
        cpu_id(b, 1);
        const unsigned ecx = static_cast<unsigned>(b[2]);
        const bool sse3 = ecx & 1, ssse3 = (ecx >> 9) & 1, sse41 = (ecx >> 19) & 1, sse42 = (ecx >> 20) & 1;
        if ((ecx >> 13) & 1) r.have |= WEAVECORE_CPU_CX16;
        if (sse3 && ssse3 && sse41 && sse42) r.have |= WEAVECORE_CPU_SSE42;
        if ((ecx >> 23) & 1) r.have |= WEAVECORE_CPU_POPCNT;
        const bool osxsave = (ecx >> 27) & 1;
        bool ymm = false;
        if (osxsave) {
            unsigned lo = 0, hi = 0;
            __asm__ volatile("xgetbv" : "=a"(lo), "=d"(hi) : "c"(0));
            ymm = (lo & 6) == 6;                     // XMM and YMM state enabled by the OS
        }
        const bool avx = ((ecx >> 28) & 1) && ymm;
        if (avx) r.have |= WEAVECORE_CPU_AVX;
        if (((ecx >> 12) & 1) && avx) r.have |= WEAVECORE_CPU_FMA;   // VEX-encoded FMA needs the YMM state as well
        if (max_leaf >= 7) {
            int leaf7[4] = {};
            cpu_id_count(leaf7, 7, 0);
            const unsigned ebx = static_cast<unsigned>(leaf7[1]);
            if (avx && ((ebx >> 5) & 1)) r.have |= WEAVECORE_CPU_AVX2;   // AVX2 needs the YMM state as well
            if ((ebx >> 8) & 1) r.have |= WEAVECORE_CPU_BMI2;
        }
    }
    if (const char* f = std::getenv("WEAVECORE_CPU_FORCE_MISSING"); f && *f) {
        const std::string s = std::string(",") + f + ",";
        const struct { const char* name; uint32_t bit; } names[] = {{",fma,", WEAVECORE_CPU_FMA}, {",avx,", WEAVECORE_CPU_AVX | WEAVECORE_CPU_AVX2 | WEAVECORE_CPU_FMA},
            {",avx2,", WEAVECORE_CPU_AVX2}, {",bmi2,", WEAVECORE_CPU_BMI2}, {",sse42,", WEAVECORE_CPU_SSE42}, {",sse4.2,", WEAVECORE_CPU_SSE42},
            {",popcnt,", WEAVECORE_CPU_POPCNT}, {",cx16,", WEAVECORE_CPU_CX16}};
        for (const auto& n : names)
            if (s.find(n.name) != std::string::npos) r.have &= ~n.bit, r.forced = true;
    }
    return r;
#endif
}

inline std::string feature_names(uint32_t bits) {
    std::string s;
    auto add = [&](uint32_t bit, const char* n) {
        if (!(bits & bit)) return;
        s += s.empty() ? "" : ", ";
        s += n;
    };
    add(WEAVECORE_CPU_FMA, "FMA3 (fused multiply-add)");
    add(WEAVECORE_CPU_AVX, "AVX");
    add(WEAVECORE_CPU_AVX2, "AVX2");
    add(WEAVECORE_CPU_BMI2, "BMI2");
    add(WEAVECORE_CPU_SSE42, "SSE4.2");
    add(WEAVECORE_CPU_POPCNT, "POPCNT");
    add(WEAVECORE_CPU_CX16, "CMPXCHG16B");
    return s;
}

inline const char* build_name(uint32_t needs) {
    return needs == 0 ? "ARM64 native" :
           needs == WEAVECORE_CPU_NEEDS_V3_BUILD ? "AVX2 (v3)" :
           needs == WEAVECORE_CPU_NEEDS_COMPAT_BUILD ? "compatible (no FMA3)" : needs == WEAVECORE_CPU_NEEDS_FMA_BUILD ? "FMA3" : "unknown";
}

// The plain-language message when this build cannot run on the processor ("" when it can). `needs` is the build's WEAVECORE_CPU_* set.
inline std::string message(const Report& r, uint32_t needs) {
    const uint32_t missing = r.missing(needs);
    if (!missing) return {};
    std::string m = "This PC's processor";
    if (r.brand[0]) {
        std::string b = r.brand;
        b.erase(0, b.find_first_not_of(' '));
        b.erase(b.find_last_not_of(' ') + 1);
        m += " (" + b + ")";
    }
    if (!r.missing(WEAVECORE_CPU_NEEDS_COMPAT_BUILD)) {
        // a build for another processor (the game folder moved to this PC, or the processor changed): Set up builds the right one
        m += " does not support " + feature_names(missing) + ", which this build of weavecore.exe was made for.\n\n"
             "Run Set up again in EmblemWeave: it builds the version of the game this processor runs.";
    } else {
        m += " does not support " + feature_names(r.missing(WEAVECORE_CPU_NEEDS_COMPAT_BUILD)) + ", which the game needs.\n\n"
             "Fortune's Weave needs a processor with CMPXCHG16B, SSE4.2 and POPCNT: an Intel Core i3 / i5 / i7 (2008) or newer, or an "
             "AMD FX (2011) / Ryzen or newer. Older processors (Core 2, AMD Phenom and Athlon II) cannot run it.";
    }
    if (r.forced) m += "\n\n(WEAVECORE_CPU_FORCE_MISSING is set: the missing feature is simulated.)";
    return m;
}

}  // namespace weavecore_cpu
