# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fire Emblem: Fortune's Weave: lift the NSOs of the user's dump and build one static library per module.
#
#   scripts\build_game.cmd fortunesweave                 (configure + build into work\build\weavecore; NX_ROOT is the repository root)
#
# Inputs (read-only): <root>\game\dump\exefs\{main,sdk,subsdk0,subsdk1,subsdk2,rtld}; main must be the uncompressed NSO (the console's
# is ZBIC-compressed, which nxrecomp/nso.py does not read). Generated C++ goes to <root>\work\lift\fortunesweave\<module>, build output to
# work\build\weavecore: neither is ever committed. Targets: fortunesweave_main, fortunesweave_sdk, fortunesweave_subsdk0, fortunesweave_subsdk1, fortunesweave_subsdk2, fortunesweave_rtld
# (static libraries, each provides `nxmod_<name>`: ctx.h NxModule), `fortunesweave_modules` builds all six, `fortunesweave_link_check` links them.
cmake_minimum_required(VERSION 3.25)
project(fortunesweave_lift C CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NxRecomp.cmake")

get_filename_component(WEAVECORE_ROOT_DEFAULT "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
set(WEAVECORE_ROOT "${WEAVECORE_ROOT_DEFAULT}" CACHE PATH "repository root (game/, work/)")
if(DEFINED NX_ROOT)
    get_filename_component(WEAVECORE_ROOT "${NX_ROOT}" ABSOLUTE)
    set(WEAVECORE_ROOT "${WEAVECORE_ROOT}" CACHE PATH "repository root (game/, work/)" FORCE)
endif()
set(WEAVECORE_EXEFS "${WEAVECORE_ROOT}/game/dump/exefs" CACHE PATH "folder with the NSOs main (uncompressed), sdk, subsdk0-2, rtld")
set(WEAVECORE_GEN "${WEAVECORE_ROOT}/work/lift/fortunesweave" CACHE PATH "where the generated sources go")
# translation units per module: about 45k instruction words each (docs/S1b.md)
set(WEAVECORE_SHARDS_MAIN 153 CACHE STRING "translation units of main (6.89 M instruction words)")
set(WEAVECORE_SHARDS_SDK 50 CACHE STRING "translation units of sdk (2.23 M)")
set(WEAVECORE_SHARDS_SUBSDK0 5 CACHE STRING "translation units of subsdk0, dlss (233 k)")
set(WEAVECORE_SHARDS_SUBSDK1 14 CACHE STRING "translation units of subsdk1, cuda (620 k)")
set(WEAVECORE_SHARDS_SUBSDK2 3 CACHE STRING "translation units of subsdk2, movie (136 k)")
set(WEAVECORE_SITES "${CMAKE_CURRENT_LIST_DIR}/main.sites" CACHE FILEPATH "hook sites of main for this build")
# A launcher that merges main.sites with the installed mods' hook sites (mods/<mod>/exefs/*.sites) names the merged list in the
# environment; main is lifted again whenever that file changes (nxrecomp_add_module depends on it).
if(DEFINED ENV{WEAVECORE_SITES} AND NOT "$ENV{WEAVECORE_SITES}" STREQUAL "")
    set(WEAVECORE_SITES "$ENV{WEAVECORE_SITES}")  # this run only: a later build without it lifts with main.sites again
endif()
# a copy beside the libraries: the game build puts it next to the exe as <exe>.sites, the list the runtime checks code mods'
# hooks and sites against (runtime/src/services/mods_dll.cpp)
configure_file("${WEAVECORE_SITES}" "${CMAKE_BINARY_DIR}/main.sites" COPYONLY)
# A launcher that applied IPS/IPS32/PCHTXT patches to main before lifting names the file with the memory ranges of the patched bytes
# (hex `lo hi` per line, offsets from the module base) in WEAVECORE_PLAIN. Functions holding any of them are lifted without the flags and
# tregs optimizations: hand-written mod code need not follow the ABI for conditions and x8..x17. Like WEAVECORE_SITES, this is one run only.
set(WEAVECORE_PLAIN "" CACHE FILEPATH "ranges of patched bytes in main (--plain); empty for an unpatched main")
if(DEFINED ENV{WEAVECORE_PLAIN} AND NOT "$ENV{WEAVECORE_PLAIN}" STREQUAL "")
    set(WEAVECORE_PLAIN "$ENV{WEAVECORE_PLAIN}")
endif()
set(WEAVECORE_PLAIN_ARG "")
if(WEAVECORE_PLAIN AND EXISTS "${WEAVECORE_PLAIN}")
    configure_file("${WEAVECORE_PLAIN}" "${CMAKE_BINARY_DIR}/main.plain" COPYONLY)
    set(WEAVECORE_PLAIN_ARG "${CMAKE_BINARY_DIR}/main.plain")
endif()
set(WEAVECORE_PLAIN_DEP "")
if(WEAVECORE_PLAIN_ARG)
    set(WEAVECORE_PLAIN_DEP PLAIN "${WEAVECORE_PLAIN_ARG}")
endif()
# the lifts run one at a time, each with WEAVECORE_LIFT_JOBS processes, and every compile waits for all of them (target fortunesweave_lift)
set(WEAVECORE_LIFT_JOBS 10 CACHE STRING "lifter processes")
# The launcher's ConcurrencyCalculator knows the machine's memory and cores and names the build's job count in NX_JOBS; a lifter
# process is much lighter than a clang-cl one, so that count is a safe lift count too, and a low-memory machine no longer starts
# ten of them. The lift output does not depend on the process count (sharding is by address), so this never invalidates lifted code.
if(DEFINED ENV{NX_LIFT_JOBS} AND NOT "$ENV{NX_LIFT_JOBS}" STREQUAL "")
    set(WEAVECORE_LIFT_JOBS "$ENV{NX_LIFT_JOBS}" CACHE STRING "lifter processes" FORCE)
endif()
set_property(GLOBAL APPEND PROPERTY JOB_POOLS fortunesweave_lift=1)

nxrecomp_add_module(fortunesweave_main INPUT "${WEAVECORE_EXEFS}/main" NAME main INDEX 0 BASE 0x7100000000 GAME fortunesweave SHARDS ${WEAVECORE_SHARDS_MAIN}
                    SITES "${WEAVECORE_SITES}" ${WEAVECORE_PLAIN_DEP} JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/main")
nxrecomp_add_module(fortunesweave_sdk INPUT "${WEAVECORE_EXEFS}/sdk" NAME sdk INDEX 1 BASE 0x7500000000 GAME fortunesweave SHARDS ${WEAVECORE_SHARDS_SDK}
                    JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/sdk")
nxrecomp_add_module(fortunesweave_subsdk0 INPUT "${WEAVECORE_EXEFS}/subsdk0" NAME subsdk0 INDEX 2 BASE 0x7600000000 GAME fortunesweave SHARDS ${WEAVECORE_SHARDS_SUBSDK0}
                    JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/subsdk0")
nxrecomp_add_module(fortunesweave_subsdk1 INPUT "${WEAVECORE_EXEFS}/subsdk1" NAME subsdk1 INDEX 3 BASE 0x7640000000 GAME fortunesweave SHARDS ${WEAVECORE_SHARDS_SUBSDK1}
                    JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/subsdk1")
nxrecomp_add_module(fortunesweave_subsdk2 INPUT "${WEAVECORE_EXEFS}/subsdk2" NAME subsdk2 INDEX 4 BASE 0x7680000000 GAME fortunesweave SHARDS ${WEAVECORE_SHARDS_SUBSDK2}
                    JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/subsdk2")
nxrecomp_add_module(fortunesweave_rtld INPUT "${WEAVECORE_EXEFS}/rtld" NAME rtld INDEX 5 BASE 0x7700000000 GAME fortunesweave SHARDS 1
                    JOBS ${WEAVECORE_LIFT_JOBS} JOB_POOL fortunesweave_lift OUTDIR "${WEAVECORE_GEN}/rtld")
set(WEAVECORE_MODULES fortunesweave_main fortunesweave_sdk fortunesweave_subsdk0 fortunesweave_subsdk1 fortunesweave_subsdk2 fortunesweave_rtld)
set(lifted "")
foreach(m main sdk subsdk0 subsdk1 subsdk2 rtld)
    list(APPEND lifted "${WEAVECORE_GEN}/${m}/funcs.h")
endforeach()
add_custom_target(fortunesweave_lift DEPENDS ${lifted})
foreach(t ${WEAVECORE_MODULES})
    add_dependencies(${t} fortunesweave_lift)
endforeach()
add_custom_target(fortunesweave_modules DEPENDS ${WEAVECORE_MODULES})
# FMA3 code generation: the lifted FMADD / FMLA family is std::fma, which without it is a call into the CRT's fmaf (16 % of the game's
# job workers in Dagsion, notes/pacing.md). A fused result is exactly rounded either way; -ffp-contract=off still keeps separate
# multiplies and adds apart. Needs an x64 CPU with FMA3 (2013 on). AVX2 and BMI2 on top (the v3 variant) let the compiler use 256-bit
# vector work and copies and BMI2's variable shifts and bit tests.
#
# The variants (game-build/release/weavecore_build.py CPU_VARIANTS): the launcher names the one this processor runs in WEAVECORE_CPU_VARIANT
# (apps/emblemweave/src/cpu.rs), so a Sandy Bridge, Ivy Bridge or Xeon E5 v1/v2 gets lifted code without FMA3, and a Haswell / Ryzen
# gets the v3 build. Neither dies on an illegal instruction. Without -mfma, std::fma stays a correctly rounded call.
set(WEAVECORE_CPU_VARIANT "fma" CACHE STRING "processor target of the lifted code: v3 (AVX2 + BMI2 + FMA3), fma (FMA3 + AVX) or compat (SSE4.2 + POPCNT)")
if(DEFINED ENV{WEAVECORE_CPU_VARIANT} AND NOT "$ENV{WEAVECORE_CPU_VARIANT}" STREQUAL "")
    set(WEAVECORE_CPU_VARIANT "$ENV{WEAVECORE_CPU_VARIANT}" CACHE STRING "processor target of the lifted code" FORCE)
endif()
if(WEAVECORE_CPU_VARIANT STREQUAL "compat")
    message(STATUS "lifted code: compat build (SSE4.2 + POPCNT, no FMA3)")
elseif(WEAVECORE_CPU_VARIANT STREQUAL "v3")
    message(STATUS "lifted code: v3 build (AVX2 + BMI2 + FMA3)")
    foreach(t ${WEAVECORE_MODULES})
        target_compile_options(${t} PRIVATE -mavx2 -mbmi2 -mfma -msse4.2 -mpopcnt)
    endforeach()
else()
    message(STATUS "lifted code: fma build (FMA3 + AVX)")
    foreach(t ${WEAVECORE_MODULES})
        target_compile_options(${t} PRIVATE -mfma)
    endforeach()
endif()
# Indirect calls look the target up at the call site in the runtime's flat table (nxrecomp/cxx.h, runtime core/dispatch.cpp).
foreach(t ${WEAVECORE_MODULES})
    target_compile_definitions(${t} PRIVATE NX_INLINE_INDIRECT)
endforeach()

# Link check (target fortunesweave_link_check): the six libraries plus stubs for what the runtime provides. Proves every symbol resolves.
add_executable(fortunesweave_link_check EXCLUDE_FROM_ALL link_check.cpp)
target_link_libraries(fortunesweave_link_check PRIVATE ${WEAVECORE_MODULES})
if(MSVC)
    target_compile_options(fortunesweave_link_check PRIVATE /w /EHs-c- /GR-)
else()
    target_compile_options(fortunesweave_link_check PRIVATE -w -fno-exceptions -fno-rtti)
endif()
