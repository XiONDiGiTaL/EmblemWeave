# SPDX-License-Identifier: GPL-3.0-or-later
# Android arm64-v8a game host: full WeaveCore runtime (nxrt) + graphics shell (nxrt_gfx) + static SDL3, linked into
# libmain.so. SDLActivity (com.emblemweave.game.EmblemWeaveGameActivity) loads only "main" and calls its SDL_main entry.
# Configure with the NDK CMake toolchain (scripts/android/build-game.sh); this is not part of the desktop builds.
#
# PC-assisted lifted game: when FEFW_LIFT_DIR holds the six generated lifted module folders
# (work/lift/fefw/<module>/c_*.cpp + module_<module>.cpp, produced on the PC by the existing lifter),
# the modules are cross-compiled with the NDK and linked with game-build/weavecore/src/weavecore_main.cpp into
# libmain.so, so the APK runs the real game instead of the graphics-shell test scene.
cmake_minimum_required(VERSION 3.25)
project(nxrt_android_game C CXX)

if(NOT ANDROID)
    message(FATAL_ERROR "android-game/native is configured with the NDK toolchain (-DCMAKE_TOOLCHAIN_FILE=.../android.toolchain.cmake)")
endif()

# The full runtime and graphics shell on Android. These are set before add_subdirectory so the runtime's own defaults do not
# turn the graphics shell or the platform-only layer off on a POSIX host.
set(NXRT_PLATFORM_ONLY OFF CACHE BOOL "" FORCE)
set(NXRT_BUILD_GFX ON CACHE BOOL "" FORCE)
set(NXRT_BUILD_TESTS OFF CACHE BOOL "" FORCE)   # tests are desktop executables; they are not run on Android in this milestone
set(NXRT_DAV1D OFF CACHE BOOL "" FORCE)          # no Android dav1d package yet (system dav1d lookup is desktop POSIX)
set(NXRT_LIBVPX OFF CACHE BOOL "" FORCE)         # libvpx comes from Windows vcpkg
set(NXRT_ASTC2BC7 OFF CACHE BOOL "" FORCE)       # the C++ transcoder is x86/AVX2/SSE; ASTC textures stay unprepared until ported
set(NXRT_HOST_ID "emblemweave" CACHE STRING "" FORCE)
set(NXRT_HOST_NAME "EmblemWeave" CACHE STRING "" FORCE)

set(FEFW_LIFT_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../work/lift/fefw" CACHE PATH
    "PC generated lifted module sources (work/lift/fefw); empty builds the test-scene host")
option(FEFW_LIFT_REQUIRED "fail when FEFW_LIFT_DIR is not a complete lifted tree" OFF)

set(_fefw_lifted_ok FALSE)
set(_fefw_lift_problem "")
set(FEFW_LIFT_MODULES main sdk subsdk0 subsdk1 subsdk2 rtld)
if(NOT FEFW_LIFT_DIR)
    set(_fefw_lift_problem "FEFW_LIFT_DIR is empty")
else()
    set(_fefw_lifted_ok TRUE)
    foreach(_m ${FEFW_LIFT_MODULES})
        file(GLOB _m_shards "${FEFW_LIFT_DIR}/${_m}/c_*.cpp")
        if(NOT EXISTS "${FEFW_LIFT_DIR}/${_m}/module_${_m}.cpp")
            set(_fefw_lifted_ok FALSE)
            set(_fefw_lift_problem "missing ${_m}/module_${_m}.cpp")
        elseif(NOT _m_shards)
            set(_fefw_lifted_ok FALSE)
            set(_fefw_lift_problem "no c_*.cpp shards in ${_m}")
        endif()
    endforeach()
endif()
if(FEFW_LIFT_REQUIRED AND NOT _fefw_lifted_ok)
    message(FATAL_ERROR "PC-assisted lifted game requested (FEFW_LIFT_REQUIRED=ON) but FEFW_LIFT_DIR='${FEFW_LIFT_DIR}' is incomplete: ${_fefw_lift_problem}")
endif()
if(NOT _fefw_lifted_ok AND FEFW_LIFT_DIR AND NOT FEFW_LIFT_REQUIRED)
    message(WARNING "FEFW_LIFT_DIR=${FEFW_LIFT_DIR} is an incomplete lifted tree (${_fefw_lift_problem}); building the test-scene host instead")
endif()

set(FEFW_LIFT_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../..")
set(NXRT_RECOMP_INCLUDE "${FEFW_LIFT_ROOT}/recomp/include" CACHE PATH "" FORCE)
add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../../runtime" runtime)

if(_fefw_lifted_ok)
    set(FEFW_GAME_LIFTED ON)
    message(STATUS "android game: PC-assisted lifted modules from ${FEFW_LIFT_DIR}")
else()
    set(FEFW_GAME_LIFTED OFF)
    message(STATUS "android game: no lifted module sources; building the graphics-shell test-scene host")
endif()

set(_main_sources src/main_android.cpp src/import_android.cpp src/touch_android.cpp src/gpu_android.cpp)
set(_main_defs NXRT_ANDROID_GAME=1)
set(_lifted_libs "")

if(FEFW_GAME_LIFTED)
    # weavecore_paths.h defaults are empty: main_android.cpp always passes the app-private --exefs/--romfs
    # paths. The default ARM64 CPU check needs no x86 features.
    set(WEAVECORE_EXEFS_DEFAULT "" CACHE PATH "unused on Android (main_android.cpp passes --exefs)")
    set(WEAVECORE_MAIN_DEFAULT "" CACHE FILEPATH "unused on Android")
    set(WEAVECORE_ROMFS_DEFAULT "" CACHE PATH "unused on Android (main_android.cpp passes --romfs)")
    configure_file("${FEFW_LIFT_ROOT}/game-build/weavecore/src/weavecore_paths.h.in" "${CMAKE_CURRENT_BINARY_DIR}/weavecore_paths.h" @ONLY)

    foreach(_m ${FEFW_LIFT_MODULES})
        file(GLOB _shards CONFIGURE_DEPENDS "${FEFW_LIFT_DIR}/${_m}/c_*.cpp")
        add_library(fefw_lifted_${_m} STATIC ${_shards} "${FEFW_LIFT_DIR}/${_m}/module_${_m}.cpp")
        target_include_directories(fefw_lifted_${_m} PRIVATE "${FEFW_LIFT_ROOT}/recomp/include" "${FEFW_LIFT_DIR}/${_m}")
        target_compile_features(fefw_lifted_${_m} PRIVATE cxx_std_20)
        # Same generated-code flags as recomp/games/fefw/CMakeLists.txt, without the x86-only -mcx16
        # and FMA/AVX flags: the lifted code is compiled for the AArch64 baseline.
        target_compile_options(fefw_lifted_${_m} PRIVATE
            -O2 -w -fno-exceptions -fno-rtti -fno-strict-aliasing -ffp-contract=off)
        target_compile_definitions(fefw_lifted_${_m} PRIVATE NX_INLINE_INDIRECT)
        if(CMAKE_CXX_COMPILER_ID MATCHES "Clang")
            target_compile_options(fefw_lifted_${_m} PRIVATE
                -DNX_NOESCAPE_CTX "SHELL:-mllvm -capture-tracking-max-uses-to-explore=100000")
        endif()
        list(APPEND _lifted_libs fefw_lifted_${_m})
    endforeach()

    list(APPEND _main_sources "${FEFW_LIFT_ROOT}/game-build/weavecore/src/weavecore_main.cpp")
    list(APPEND _main_defs NXRT_ANDROID_GAME_LIFTED=1 FEFW_ANDROID_GAME=1 WEAVECORE_CPU_NEEDS=0)
endif()

# libmain.so: SDL_main + the runtime/graphics shell (+ the lifted game when present). SDL3 is SDL3-static inside the runtime's link interface.
add_library(main SHARED ${_main_sources})
target_include_directories(main PRIVATE
    "${CMAKE_CURRENT_BINARY_DIR}"
    "${FEFW_LIFT_ROOT}/game-build/weavecore/src"
    "${FEFW_LIFT_ROOT}/recomp/include")
target_compile_definitions(main PRIVATE ${_main_defs})
if(FEFW_GAME_LIFTED)
    target_link_libraries(main PRIVATE ${_lifted_libs} nxrt_game_fefw nxrt_gfx nxrt nxrt_zstd)
else()
    target_link_libraries(main PRIVATE nxrt_gfx)
endif()
# Android 15+ 16 KB page size support: every LOAD segment is 16 KB aligned (verified with llvm-readelf / zipalign -P 16).
target_link_options(main PRIVATE "-Wl,-z,max-page-size=16384" "-Wl,--gc-sections")
# Strip debug info from the packaged library (the runtime is built Release with NDK debug sections, which made libmain.so huge).
if(CMAKE_STRIP)
    add_custom_command(TARGET main POST_BUILD COMMAND "${CMAKE_STRIP}" --strip-debug "$<TARGET_FILE:main>")
endif()

set_target_properties(main PROPERTIES
    OUTPUT_NAME "main"
    LIBRARY_OUTPUT_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/../app/src/main/jniLibs/arm64-v8a"
)
