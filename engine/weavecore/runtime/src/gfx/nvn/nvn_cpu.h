// SPDX-License-Identifier: GPL-3.0-or-later
// Small CPU helpers shared by the NVN command queue and replay profiler: a spin-wait hint and a monotonic cycle tick.
// x86/x86-64 use PAUSE / RDTSC; AArch64 uses YIELD / the virtual counter (CNTVCT_EL0), which is readable from EL0 on
// Linux and Android. Other hosts fall back to a steady-clock tick.
#pragma once

#include <chrono>
#include <cstdint>

#if defined(_M_X64) || defined(_M_IX86)
#include <intrin.h>
#elif defined(__x86_64__) || defined(__i386__)
#include <x86intrin.h>
#endif

namespace nxrt::nvn::be::cpu {

inline void relax() {
#if defined(_M_X64) || defined(_M_IX86) || defined(__x86_64__) || defined(__i386__)
    _mm_pause();
#elif defined(__aarch64__) || defined(__arm__)
    __asm__ __volatile__("yield");
#endif
}

inline uint64_t ticks() {
#if defined(_M_X64) || defined(_M_IX86) || defined(__x86_64__) || defined(__i386__)
    return __rdtsc();
#elif defined(__aarch64__)
    uint64_t v;
    __asm__ __volatile__("mrs %0, cntvct_el0" : "=r"(v));
    return v;
#else
    return static_cast<uint64_t>(std::chrono::steady_clock::now().time_since_epoch().count());
#endif
}

}  // namespace nxrt::nvn::be::cpu
