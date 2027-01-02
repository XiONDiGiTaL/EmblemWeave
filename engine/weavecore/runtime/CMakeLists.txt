# SPDX-License-Identifier: GPL-3.0-or-later
# nxrt: game-independent runtime skeleton (OS/HLE layer) for the Metroid Prime Remastered static recompilation.
# Build: scripts\build.ps1   (clang-cl + Ninja, Release)   Test: ctest --test-dir build\release
cmake_minimum_required(VERSION 3.25)
# Static MSVC runtime (/MT): players need no Visual C++ Redistributable. Set before project() so every target below, third-party code
# included, uses it; the libraries this one links must agree (a mismatch is a link error).
if(NOT DEFINED CMAKE_MSVC_RUNTIME_LIBRARY)
    set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()
project(nxrt C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_C_STANDARD 11)

# The host services behind nxrt/platform.h (memory, threads, sync, time, files). Windows and POSIX (Linux, SteamOS) each
# have a backend; only the host's is compiled. Both build the whole runtime and are expected to keep doing so (docs/LINUX.md).
# NXRT_PLATFORM_ONLY builds just the layer and its self-test, which is how a new backend is brought up without the rest.
set(NXRT_PLATFORM_DIR "${CMAKE_CURRENT_SOURCE_DIR}/src/platform/win32")
if(NOT WIN32)
    set(NXRT_PLATFORM_DIR "${CMAKE_CURRENT_SOURCE_DIR}/src/platform/posix")
endif()
# Default: Windows builds the whole runtime; Linux and SteamOS build the platform layer and its self-test, the part of the
# runtime that has a POSIX backend and a passing test today. -DNXRT_PLATFORM_ONLY=OFF builds the rest of the runtime on
# Linux, which is the port in progress (docs/LINUX.md has the exact state per subsystem).
if(ANDROID OR WIN32)
    # Android is a game host build: it gets the full runtime and graphics shell, not only the platform layer.
    set(_nxrt_platform_only_default OFF)
else()
    set(_nxrt_platform_only_default ON)
endif()
option(NXRT_PLATFORM_ONLY "Build only nxrt's platform layer and its self-test" ${_nxrt_platform_only_default})
if(NXRT_PLATFORM_ONLY)
    file(GLOB NXRT_PLATFORM_SOURCES CONFIGURE_DEPENDS "${NXRT_PLATFORM_DIR}/*.cpp")
    add_library(nxrt_platform STATIC ${NXRT_PLATFORM_SOURCES})
    target_include_directories(nxrt_platform PUBLIC include)
    # The POSIX backend is pthreads; the Windows build gets threading through the CRT, and FindThreads reports no
    # Threads::Threads target there.
    if(NOT WIN32)
        find_package(Threads REQUIRED)
        target_link_libraries(nxrt_platform PUBLIC Threads::Threads)
    endif()
    # A diagnostic binary, not a test: it reports the loader and the devices a Linux bug report has to name. The
    # desktop Linux probe is not built for Android; the Android bridge reports its own device facts.
    option(NXRT_BUILD_LINUX_PROBE "Build nxrt_linux_probe (Vulkan loader and device report)" ON)
    if(NXRT_BUILD_LINUX_PROBE AND NOT WIN32 AND NOT ANDROID)
        add_executable(nxrt_linux_probe tools/linux_probe.cpp)
        target_link_libraries(nxrt_linux_probe PRIVATE nxrt_platform ${CMAKE_DL_LIBS})
    endif()
    enable_testing()
    # The self-test clears a started worker's TID to cover thread_set_priority's pre-record fallback.
    target_compile_definitions(nxrt_platform PRIVATE NXRT_PLATFORM_TESTING)
    add_executable(nxrt_platform_tests tests/platform_selftest.cpp)
    target_link_libraries(nxrt_platform_tests PRIVATE nxrt_platform)
    target_compile_definitions(nxrt_platform_tests PRIVATE NXRT_PLATFORM_TESTING)
    add_test(NAME platform COMMAND nxrt_platform_tests)
    message(STATUS "nxrt: platform layer only (${NXRT_PLATFORM_DIR})")
    return()
endif()

# The test executables are desktop programs; an Android build of the runtime only produces libraries for the game host
# (android-game/native/CMakeLists.txt, libmain.so), so tests default off there and the block below skips Android.
if(ANDROID)
    set(_nxrt_build_tests_default OFF)
else()
    set(_nxrt_build_tests_default ON)
endif()
option(NXRT_BUILD_TESTS "Build the nxrt_tests executable and register its CTest entries" ${_nxrt_build_tests_default})

# The product this runtime is built into, reported to mods through nxp.host (Trinity's NxpHostInfoApi). The runtime's source
# is shared by several hosts (EmblemWeave, WeaveCore, ObeliskChamber), so the identity is a build input rather than a
# constant in a .cpp: a host's top-level CMakeLists sets these before add_subdirectory(runtime), and a plain build of this
# tree answers with the project it lives in. Empty means the build knows no host, which a mod reads as unknown.
if(NOT DEFINED NXRT_HOST_ID)
    set(NXRT_HOST_ID "weavecore")
endif()
if(NOT DEFINED NXRT_HOST_NAME)
    set(NXRT_HOST_NAME "WeaveCore")
endif()
set(NXRT_HOST_ID "${NXRT_HOST_ID}" CACHE STRING "Product id this runtime reports through nxp.host")
set(NXRT_HOST_NAME "${NXRT_HOST_NAME}" CACHE STRING "Product name this runtime reports through nxp.host")

# The commit this build was made from, for the F1 menu's About page and for nxp.host's host_version (a bug report needs to name
# the build). Read when CMake configures; a source tree without git leaves it unset, and both readers then report nothing rather
# than a made-up value. It is a target-wide definition, not a per-source one: nxp.host needed it in src/services/mod_nxp_host.cpp
# while the compiler only had it for the About page, so the identity came out empty.
find_package(Git QUIET)
set(NXRT_BUILD_COMMIT "")
if(GIT_FOUND)
    execute_process(COMMAND "${GIT_EXECUTABLE}" -C "${CMAKE_CURRENT_SOURCE_DIR}" rev-parse --short=10 HEAD
        OUTPUT_VARIABLE NXRT_BUILD_COMMIT OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET RESULT_VARIABLE _nxrt_git_rc)
    if(NOT _nxrt_git_rc EQUAL 0)
        set(NXRT_BUILD_COMMIT "")
    endif()
endif()

# Optional upscaler backends (header-only SDKs, runtime DLLs loaded from upscalers/ folders).
# Disabling removes the corresponding headers from the build and the mode from the UI.
# FSR (FFX API), DLSS (Streamline) and XeSS ship Windows libraries, and their sources include <windows.h>, so they are off by
# default anywhere else: with them on, a plain Linux configure of the graphics shell stopped at ffx_files.cpp, and only a build
# that passed the three -D...=OFF flags by hand linked. An explicit -DNXRT_UPSCALER_FSR=ON still works, for a Windows target.
if(WIN32)
    set(_nxrt_upscaler_sdk_default ON)
else()
    set(_nxrt_upscaler_sdk_default OFF)
endif()
option(NXRT_UPSCALER_FSR "AMD FidelityFX FSR 1/3/4 via FFX API (temporal_ffx.cpp)" ${_nxrt_upscaler_sdk_default})
option(NXRT_UPSCALER_DLSS "NVIDIA DLSS/DLAA via Streamline SDK (temporal_dlss.cpp)" ${_nxrt_upscaler_sdk_default})
option(NXRT_UPSCALER_XESS "Intel XeSS via libxess.dll (temporal_xess.cpp)" ${_nxrt_upscaler_sdk_default})
option(NXRT_UPSCALER_NIS "NVIDIA Image Scaling v1.0.3 spatial (nis_spatial.cpp)" ON)
option(NXRT_UPSCALER_MAKO "MAKO spatial scaler (mako_spatial.cpp)" ON)

# Optional video decoders for Switch 2 movies.
option(NXRT_DAV1D "Build dav1d for AV1 movies (src/media/movie_vdec.cpp)" ON)
option(NXRT_LIBVPX "Enable libvpx VP9/VP8 decoders via vcpkg (src/media/video_codec.cpp)" ON)

# The generated-code ABI header (Ctx, call_indirect, ...) lives in the recompiler (recomp/include/nxrecomp/).
# Found next to the checkout (../recomp) or, for a git worktree under runtime-wt/<name>, two levels up (../../recomp).
set(NXRT_RECOMP_INCLUDE "${CMAKE_CURRENT_SOURCE_DIR}/../recomp/include" CACHE PATH "Directory that holds nxrecomp/")
if(NOT EXISTS "${NXRT_RECOMP_INCLUDE}/nxrecomp/ctx.h" AND EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/../../recomp/include/nxrecomp/ctx.h")
    get_filename_component(_nxrt_ri "${CMAKE_CURRENT_SOURCE_DIR}/../../recomp/include" ABSOLUTE)
    set(NXRT_RECOMP_INCLUDE "${_nxrt_ri}" CACHE PATH "Directory that holds nxrecomp/" FORCE)
endif()

if(CMAKE_CXX_COMPILER_FRONTEND_VARIANT STREQUAL "MSVC")
    # cl.exe and clang-cl share the MSVC frontend variant but not the warning switches: cl.exe rejects every -Wno-*
    # option with D8021 (issue #115). MSVC spells the one suppression this tree needs as /wd4100 (unused parameter);
    # the other options here silence clang diagnostics that MSVC does not emit at /W3, so it needs no equivalent and
    # they must not be passed to it. /EHsc: host C++ (ipc.cpp's service call, crash.cpp's terminate path) uses try/throw;
    # guest exceptions have their own layer in src/eh.
    if(CMAKE_CXX_COMPILER_ID STREQUAL "MSVC")
        add_compile_options(/EHsc /W3 /wd4100)
    else()
        add_compile_options(/EHsc /W3 -Wno-unused-parameter -Wno-missing-field-initializers -Wno-cast-function-type-mismatch
                            -Wno-cast-function-type-strict -Wno-language-extension-token)
    endif()
    # CMPXCHG16B. MSVC's <atomic> gives all its functions target("cx16") under clang on x64: without the flag clang may not inline
    # them into code that lacks it, and every std::atomic load, store or add becomes a call ("conflicting target features"). Both
    # builds of the game code need the instruction anyway.
    if(CMAKE_CXX_COMPILER_ID MATCHES "Clang" AND CMAKE_SYSTEM_PROCESSOR MATCHES "AMD64|x86_64")   # clang-cl only: MSVC has no -mcx16
        add_compile_options($<$<COMPILE_LANGUAGE:C,CXX>:-mcx16>)
    endif()
elseif(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    # GCC and Clang on Linux. -Wno-* for the same reasons the clang-cl line has them: generated and third-party code.
    add_compile_options(-Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers -Wno-cast-function-type)
    add_compile_definitions(_GNU_SOURCE)
endif()
if(WIN32)
    add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN _CRT_SECURE_NO_WARNINGS _WIN32_WINNT=0x0A00)
endif()

# Build performance options
option(NXRT_UNITY_BUILD "Enable unity (jumbo) builds for faster compilation" OFF)
option(NXRT_PCH "Use precompiled headers for common system headers (SDL3, Vulkan, ImGui, VMA)" ON)
if(NXRT_PCH AND NOT CMAKE_CXX_COMPILER_ID MATCHES "Clang")
    message(WARNING "Precompiled headers work best with clang-cl; disabling for ${CMAKE_CXX_COMPILER_ID}")
    set(NXRT_PCH OFF)
endif()

# The graphics shell is portable in its core (SDL3 window/input, Vulkan, ImGui) but still carries Windows-only pieces
# (DLSS/FFX/XeSS backends, the Win32 display-mode helper, the crash shortcut), so a Linux configure turns it off until those
# are ported. Windows keeps it on, which is the regression configuration. Android builds the SDL3/Vulkan graphics shell
# (its host is the separate android-game app, not the launcher shell).
if(WIN32 OR ANDROID)
    set(_nxrt_gfx_default ON)
else()
    set(_nxrt_gfx_default OFF)
endif()
option(NXRT_BUILD_GFX "Build the graphics shell (SDL3 + Vulkan + NVN front end, src/gfx, cmake/gfx.cmake)" ${_nxrt_gfx_default})
# Game modules (games/<id>/, docs/GAME_BOUNDARY.md): the title-specific code a game exe links. The test executables register one of them, so
# the tests of the base run against that game's tables (title facts, sites, probes, hooks) as the game exe does.
option(NXRT_BUILD_GAMES "Build the game modules in games/" ON)
set(NXRT_GAMES "fortunesweave" CACHE STRING "ids of the game modules to build (games/<id>/), a list")
set(NXRT_TEST_GAME "fortunesweave" CACHE STRING "id of the game module the test executables register (empty: none)")
if(NOT NXRT_BUILD_GAMES OR NOT NXRT_TEST_GAME IN_LIST NXRT_GAMES)
    set(NXRT_TEST_GAME "")      # the test game must be one of the modules built
endif()

file(GLOB_RECURSE NXRT_SOURCES CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/src/*.cpp")
list(FILTER NXRT_SOURCES EXCLUDE REGEX "/src/gfx/")   # the graphics shell is its own library (cmake/gfx.cmake)
# AETHER Benchmark Lab is test infrastructure: keep it out of production nxrt/fortunesweave binaries and add it to nxrt_tests below.
list(FILTER NXRT_SOURCES EXCLUDE REGEX "/src/aether/benchmark[.]cpp$")
# Display-extra settings/state are core state: nxp.render (src/services) writes them even in a
# no-graphics runtime build, so these two pure/state sources cannot live only in nxrt_gfx.
list(APPEND NXRT_SOURCES
    "${CMAKE_CURRENT_SOURCE_DIR}/src/gfx/extras/extras_state.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/gfx/extras/hdr_math.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/gfx/extras/picture_effect.cpp")
list(FILTER NXRT_SOURCES EXCLUDE REGEX "/src/platform/")   # both backends live there; only this host's is compiled

# Subsystems that are Windows-only today: they call Win32 APIs that have no POSIX backend yet, not portable features
# that happen to include windows.h. A Linux build leaves them out, and docs/LINUX.md lists them with the replacement each
# one needs. Anything not on this list is expected to compile and run on both platforms, and a Windows-only call added to
# one of those files is a portability bug, not a configuration choice.
if(NOT WIN32)
    set(_nxrt_windows_only_sources
        src/diag/crash.cpp src/diag/ftrace.cpp src/diag/memguard.cpp src/diag/registry.cpp src/diag/sampler.cpp
        src/diag/symbols.cpp src/diag/watchdog.cpp src/diag/cpu_info.cpp src/diag/gauge.cpp src/diag/stackwalk.cpp
        src/media/movie_mf.cpp src/media/movie_ffmpeg.cpp
        src/services/audio_devices.cpp src/services/audio_xaudio2.cpp
        src/testtools/tt_core.cpp src/testtools/tt_game.cpp src/testtools/tt_runner.cpp src/testtools/tt_script.cpp
    )
    foreach(_s ${_nxrt_windows_only_sources})
        list(FILTER NXRT_SOURCES EXCLUDE REGEX "/${_s}$")
    endforeach()
    list(LENGTH _nxrt_windows_only_sources _nxrt_excluded)
    message(STATUS "nxrt: ${_nxrt_excluded} Windows-only source files are not part of this build (docs/LINUX.md)")
else()
    # The SDL3 sink and its device enumeration are the POSIX audio backend. Windows keeps XAudio2 and WASAPI.
    list(FILTER NXRT_SOURCES EXCLUDE REGEX "/src/services/audio(_devices)?_sdl[.]cpp$")
    # The Linux signal-based sampling profiler is empty on Windows; sampler.cpp is the Windows implementation.
    list(FILTER NXRT_SOURCES EXCLUDE REGEX "/src/diag/sampler_posix[.]cpp$")
endif()
file(GLOB NXRT_PLATFORM_SOURCES CONFIGURE_DEPENDS "${NXRT_PLATFORM_DIR}/*.cpp")
list(APPEND NXRT_SOURCES ${NXRT_PLATFORM_SOURCES})
include(cmake/zstd_deps.cmake)   # zstd for the shader pack and the .nx RomFS reader
if(NOT WIN32)
    include(cmake/sdl_deps.cmake)   # SDL3 audio sink (PipeWire/PulseAudio/ALSA through SDL)
endif()

# Writes a generated PCH header only when its content changed. file(WRITE) touches the file on every configure, which makes
# every object that includes the PCH rebuild after a no-op re-configure (Gradle, IDE, build scripts).
function(nxrt_write_if_changed path)
    string(JOIN "" _nxrt_content ${ARGN})
    if(EXISTS "${path}")
        file(READ "${path}" _nxrt_old)
        if(_nxrt_old STREQUAL "${_nxrt_content}")
            return()
        endif()
    endif()
    file(WRITE "${path}" "${_nxrt_content}")
endfunction()

# Precompiled header for nxrt core
if(NXRT_PCH)
    set(NXRT_PCH_HEADER "${CMAKE_CURRENT_SOURCE_DIR}/src/nxrt_pch.h")
    nxrt_write_if_changed("${NXRT_PCH_HEADER}"
        "// nxrt precompiled header\n"
        "#include <nxrt/platform.h>\n"
        "#include <nxrt/memory.h>\n"
        "#include <nxrt/log.h>\n"
        "#include <nxrt/config.h>\n"
        "#include <nxrt/diag.h>\n"
        "#include <nxrt/gauge.h>\n"
        "#include <algorithm>\n"
        "#include <atomic>\n"
        "#include <chrono>\n"
        "#include <cstdint>\n"
        "#include <cstring>\n"
        "#include <memory>\n"
        "#include <mutex>\n"
        "#include <string>\n"
        "#include <string_view>\n"
        "#include <vector>\n"
    )
endif()

add_library(nxrt STATIC ${NXRT_SOURCES})
if(NXRT_BUILD_GFX)
    # The graphics shell owns the NVN GPU fence in nvn_gpu.cpp; the POSIX movie stub must not also define it.
    target_compile_definitions(nxrt PRIVATE NXRT_HAS_GFX=1)
endif()
if(NXRT_PCH)
    target_precompile_headers(nxrt PRIVATE "${NXRT_PCH_HEADER}")
endif()
if(NXRT_UNITY_BUILD)
    set_target_properties(nxrt PROPERTIES UNITY_BUILD ON UNITY_BUILD_BATCH_SIZE 8)
endif()
target_include_directories(nxrt PUBLIC include PRIVATE src/gfx)
if(EXISTS "${NXRT_RECOMP_INCLUDE}")
    target_include_directories(nxrt PUBLIC "${NXRT_RECOMP_INCLUDE}")
endif()
target_link_libraries(nxrt PUBLIC nxrt_zstd)
if(WIN32)
    # ShellExecuteW for the single fixed GameBanana URL (services/gamebanana.cpp).
    # dbghelp: symbol undecoration and the optional crash minidump (src/diag/symbols.cpp, crash.cpp).
    target_link_libraries(nxrt PUBLIC psapi shell32 dbghelp)
    # Media Foundation (src/media/movie_mf.cpp, Switch 1 movies) is loaded only when a movie asks for it: Windows N editions ship without
    # it, and a load-time import would keep the game from starting there at all (0xC0000135).
    target_link_libraries(nxrt PUBLIC delayimp)
    target_link_options(nxrt PUBLIC /DELAYLOAD:mfplat.dll /DELAYLOAD:mfreadwrite.dll)
else()
    find_package(Threads REQUIRED)
    target_link_libraries(nxrt PUBLIC Threads::Threads ${CMAKE_DL_LIBS} SDL3::SDL3-static)
    if(NOT ANDROID)
        # A native ELF that forces the full portable runtime through the linker and starts it. This is a link/start smoke
        # test, not a game executable: it has no graphics shell or lifted modules, but it does link the SDL3 audio sink. It
        # makes an unresolved symbol in the portable runtime a build failure instead of a surprise when the game target is
        # finally linked. Android has no standalone executable: its link check is the libmain.so of android-game.
        add_executable(nxrt_linux_link_check tools/linux_link_check.cpp)
        target_link_libraries(nxrt_linux_link_check PRIVATE nxrt)
    endif()
endif()
# Convert ON/OFF option() values to 1/0 for C++ #if expressions
if(NXRT_UPSCALER_FSR)
    set(_nxrt_upscaler_fsr 1)
else()
    set(_nxrt_upscaler_fsr 0)
endif()
if(NXRT_UPSCALER_DLSS)
    set(_nxrt_upscaler_dlss 1)
else()
    set(_nxrt_upscaler_dlss 0)
endif()
if(NXRT_UPSCALER_XESS)
    set(_nxrt_upscaler_xess 1)
else()
    set(_nxrt_upscaler_xess 0)
endif()
if(NXRT_UPSCALER_NIS)
    set(_nxrt_upscaler_nis 1)
else()
    set(_nxrt_upscaler_nis 0)
endif()
if(NXRT_UPSCALER_MAKO)
    set(_nxrt_upscaler_mako 1)
else()
    set(_nxrt_upscaler_mako 0)
endif()

# Propagate feature gates as compile definitions for conditional compilation in headers
target_compile_definitions(nxrt PUBLIC
    NXRT_HOST_ID="${NXRT_HOST_ID}"
    NXRT_HOST_NAME="${NXRT_HOST_NAME}"

    NXRT_DAV1D=${NXRT_DAV1D}
    NXRT_LIBVPX=${NXRT_LIBVPX}
    NXRT_UPSCALER_FSR=${_nxrt_upscaler_fsr}
    NXRT_UPSCALER_DLSS=${_nxrt_upscaler_dlss}
    NXRT_UPSCALER_XESS=${_nxrt_upscaler_xess}
    NXRT_UPSCALER_NIS=${_nxrt_upscaler_nis}
    NXRT_UPSCALER_MAKO=${_nxrt_upscaler_mako}
)
if(NXRT_BUILD_COMMIT)
    target_compile_definitions(nxrt PUBLIC NXRT_BUILD_COMMIT="${NXRT_BUILD_COMMIT}")
endif()
include(cmake/media_deps.cmake)   # libvpx for the Switch 2 video decoders (optional)

if(NXRT_BUILD_TESTS AND NOT ANDROID)
    enable_testing()
    # The self-test clears a started worker's TID to cover thread_set_priority's pre-record fallback.
    target_compile_definitions(nxrt PRIVATE NXRT_PLATFORM_TESTING)
    if(NOT WIN32 AND NOT ANDROID)
        add_test(NAME linux_link_check COMMAND nxrt_linux_link_check WORKING_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}")
    endif()
    file(GLOB NXRT_TEST_SOURCES CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/tests/*.cpp")
    list(FILTER NXRT_TEST_SOURCES EXCLUDE REGEX "platform_selftest\\.cpp$")   # its own executable, below
    list(FILTER NXRT_TEST_SOURCES EXCLUDE REGEX "test_guest_paged\\.cpp$")   # its own executable with NX_GUEST_PAGED, below
    list(APPEND NXRT_TEST_SOURCES "${CMAKE_CURRENT_SOURCE_DIR}/src/aether/benchmark.cpp")   # AETHER Benchmark Lab, tests only
    # Test sources that drive a Win32 mechanism the platform layer has no equivalent for yet: CreateProcess children with
    # StartProcess/WaitForSingleObject, thread group affinity, CreateFileW handles. They are the next piece of the test harness
    # to port (a POSIX child-process helper plus a thread-query backend); until then a Linux build leaves them out. Their CTest
    # groups drop out with them, because the group list below is read from the sources that are compiled.
    if(NOT WIN32)
        set(_nxrt_windows_only_test_sources
            test_crash.cpp test_kernel_sync.cpp test_kernel_threads.cpp test_svc_fs_romfs.cpp
            test_svc_info.cpp test_tt_core.cpp test_watchdog.cpp
            # Windows scheduler semantics with no portable meaning: affinity masks, priority boost, per-thread times.
            test_kernel_busy_mutex.cpp test_kernel_starvation.cpp
            # WaitForMultipleObjects over pthread handles, and SEH (__try/__except) for the fault tests.
            test_kernel_lightevent.cpp test_sync.cpp test_memory.cpp test_svc_memory.cpp test_soak.cpp
            # Subjects the runtime builds only on Windows (diag/symbols, diag/memguard, media/movie_mf, testtools, the
            # CreateFileW write-watch probe), so there is nothing for them to test here until those are ported.
            test_symbols.cpp test_write_watch.cpp test_tt_live.cpp test_movie_mf.cpp test_runtime_lifecycle.cpp
            # Tests of those same Windows-only subjects, which would have nothing to link against: the CPU sampler, the
            # memory guard and the movie decoder's statistics. The sink option tests are portable (WAV, volume and SDL/WASAPI
            # device enumeration), so they stay in the Linux suite.
            test_cpu_info.cpp test_memguard.cpp test_diag_memory.cpp
            # testtools (scripts, HID replay, input files) and the XAudio2 sink are Windows-only builds.
            test_tt_hid.cpp test_tt_inputfile.cpp test_tt_script.cpp test_svc_xaudio2.cpp
        )
        foreach(_s ${_nxrt_windows_only_test_sources})
            list(FILTER NXRT_TEST_SOURCES EXCLUDE REGEX "/${_s}$")
        endforeach()
        list(LENGTH _nxrt_windows_only_test_sources _nxrt_excluded_tests)
        message(STATUS "nxrt: ${_nxrt_excluded_tests} Windows-only test sources are not part of this build (docs/LINUX.md)")
    endif()
    # The tests of the test game's own runtime-side code (games/<id>/tests/core) run in the same executable.
    if(NXRT_TEST_GAME)
        file(GLOB NXRT_GAME_CORE_TEST_SOURCES CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/games/${NXRT_TEST_GAME}/tests/core/*.cpp")
        list(APPEND NXRT_TEST_SOURCES ${NXRT_GAME_CORE_TEST_SOURCES})
    endif()
    # The platform layer answers the runtime directly, so its self-test is its own executable rather than a group of nxrt_tests.
    add_executable(nxrt_platform_selftest "${CMAKE_CURRENT_SOURCE_DIR}/tests/platform_selftest.cpp")
    target_link_libraries(nxrt_platform_selftest PRIVATE nxrt)
    target_compile_definitions(nxrt_platform_selftest PRIVATE NXRT_PLATFORM_TESTING)
    add_test(NAME platform_selftest COMMAND nxrt_platform_selftest)
    # The NX_GUEST_PAGED core is shared by the wasm64 web backend and this native test: compile the same source with the
    # paged accessors enabled so paged-memory tests run in ordinary native CI as well. Native nxrt builds keep identity
    # mapping; src/mem/guest_paged.cpp is an empty translation unit without NX_GUEST_PAGED.
    if(NOT EMSCRIPTEN)
        add_executable(nxrt_guest_paged_tests
            "${CMAKE_CURRENT_SOURCE_DIR}/tests/test_guest_paged.cpp"
            "${CMAKE_CURRENT_SOURCE_DIR}/src/mem/guest_paged.cpp")
        target_compile_definitions(nxrt_guest_paged_tests PRIVATE NX_GUEST_PAGED)
        target_include_directories(nxrt_guest_paged_tests PRIVATE include)
        if(EXISTS "${NXRT_RECOMP_INCLUDE}")
            target_include_directories(nxrt_guest_paged_tests PRIVATE "${NXRT_RECOMP_INCLUDE}")
        endif()
        if(NOT WIN32)
            find_package(Threads REQUIRED)
            target_link_libraries(nxrt_guest_paged_tests PRIVATE Threads::Threads)
        endif()
        add_test(NAME guest_paged COMMAND nxrt_guest_paged_tests)
        set_tests_properties(guest_paged PROPERTIES TIMEOUT 120)
    endif()
    add_executable(nxrt_tests ${NXRT_TEST_SOURCES})
    if(NOT WIN32 AND NOT ANDROID)
        add_dependencies(nxrt_tests nxrt_linux_link_check)   # ctest's linux_link_check entry must exist when nxrt_tests is the build target
    endif()
    target_include_directories(nxrt_tests PRIVATE tests)
    # nxrt calls into the graphics shell (switch2.cpp: HDR metadata, tt_core.cpp: screenshot writes), so the tests link it when it is built
    target_link_libraries(nxrt_tests PRIVATE nxrt $<TARGET_NAME_IF_EXISTS:nxrt_gfx>)
    # A code mod built against the public header, loaded by tests/test_mod_api.cpp: the mod side of the ABI.
    # Windows builds a DLL, Linux builds a .so; the loader test uses whichever this host produces.
    add_library(nxrt_test_mod SHARED tests/mods/test_mod.cpp)
    target_include_directories(nxrt_test_mod PRIVATE include)
    if(EXISTS "${NXRT_RECOMP_INCLUDE}")
        target_include_directories(nxrt_test_mod PRIVATE "${NXRT_RECOMP_INCLUDE}")
    endif()
    add_dependencies(nxrt_tests nxrt_test_mod)
    foreach(_fixture test_early_mod test_no_entry_mod test_decline_mod test_notice_mod test_emblemweave_mod test_exception_mod)
        add_library(nxrt_${_fixture} SHARED tests/mods/${_fixture}.cpp)
        target_include_directories(nxrt_${_fixture} PRIVATE include)
        if(EXISTS "${NXRT_RECOMP_INCLUDE}")
            target_include_directories(nxrt_${_fixture} PRIVATE "${NXRT_RECOMP_INCLUDE}")
        endif()
        add_dependencies(nxrt_tests nxrt_${_fixture})
    endforeach()
    if(TARGET Threads::Threads)
        target_link_libraries(nxrt_test_notice_mod PRIVATE Threads::Threads)
    endif()
    target_compile_definitions(nxrt_tests PRIVATE
        NXRT_TEST_MOD_PATH="$<TARGET_FILE:nxrt_test_mod>"
        NXRT_TEST_EARLY_MOD_PATH="$<TARGET_FILE:nxrt_test_early_mod>"
        NXRT_TEST_NO_ENTRY_MOD_PATH="$<TARGET_FILE:nxrt_test_no_entry_mod>"
        NXRT_TEST_DECLINE_MOD_PATH="$<TARGET_FILE:nxrt_test_decline_mod>"
        NXRT_TEST_NOTICE_MOD_PATH="$<TARGET_FILE:nxrt_test_notice_mod>"
        NXRT_TEST_EMBLEMWEAVE_MOD_PATH="$<TARGET_FILE:nxrt_test_emblemweave_mod>"
        NXRT_TEST_EXCEPTION_MOD_PATH="$<TARGET_FILE:nxrt_test_exception_mod>")
    target_compile_definitions(nxrt_tests PRIVATE NXRT_TEST_DATA_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tests/data")
    # test_movie_vdec.cpp runs wherever dav1d is part of the build: the vendored dav1d on Windows, the system libdav1d
    # on POSIX (NXRT_DAV1D=ON, the game build's configuration). A build without dav1d compiles one skipped case instead.
    if(NXRT_DAV1D)
        target_compile_definitions(nxrt_tests PRIVATE NXRT_TEST_HAVE_DAV1D=1)
        if(NOT WIN32 AND NXRT_DAV1D_INCLUDE_DIR)
            target_include_directories(nxrt_tests SYSTEM PRIVATE "${NXRT_DAV1D_INCLUDE_DIR}")
        endif()
    endif()
    # The NXFormat conformance fixtures are shared with EmblemWeave's Rust reader; keep one copy, not two.
    set(NXRT_EW_NX_FIXTURES "${CMAKE_CURRENT_SOURCE_DIR}/../../../crates/ew-format/tests/nx-fixtures")
    if(EXISTS "${NXRT_EW_NX_FIXTURES}/minimal_valid.nx")
        target_compile_definitions(nxrt_tests PRIVATE EW_NX_FIXTURE_DIR="${NXRT_EW_NX_FIXTURES}")
    endif()
    # A linker map next to the exe: the crash handler and the watchdog name host code from it. Keep host allocations low
    # (HIGHENTROPYVA:NO) so the guest ranges at 0x71_0000_0000 and up are free; a 64 MiB main stack.
    if(WIN32)
        target_link_options(nxrt_tests PRIVATE /MAP /STACK:67108864 /HIGHENTROPYVA:NO /DEBUG)
    endif()

    # One CTest entry per test group; the group names are listed by `nxrt_tests --list`. The list is read at configure
    # time from the NXTEST_GROUP lines of the test sources so that CMake needs no edit when a group is added.
    set(NXRT_GROUPS "")
    foreach(src ${NXRT_TEST_SOURCES})
        file(STRINGS "${src}" lines REGEX "^NXTEST_GROUP\\(")
        foreach(l ${lines})
            string(REGEX REPLACE "^NXTEST_GROUP\\(([a-z0-9_]+)\\).*$" "\\1" g "${l}")
            list(APPEND NXRT_GROUPS ${g})
        endforeach()
    endforeach()
    list(REMOVE_DUPLICATES NXRT_GROUPS)
    if(WIN32)
        # tests/test_svc_sdl.cpp is `#ifndef _WIN32` (the SDL3 host sink is a Linux target), so nxrt_tests does not register
        # its group on Windows even though the group name is read from the source at configure time. Without this the two
        # entries below run a group that does not exist and CTest reports "no test matches 'svc_audio_sdl'".
        list(FILTER NXRT_GROUPS EXCLUDE REGEX "^svc_audio_sdl$")
        # tests/test_posix_crash.cpp is under `#ifndef _WIN32`, so its group is registered on POSIX only.
        list(FILTER NXRT_GROUPS EXCLUDE REGEX "^posix_crash$")
        # tests/test_posix_sampler.cpp is Linux-only, so its group is registered on Linux only.
        list(FILTER NXRT_GROUPS EXCLUDE REGEX "^posix_sampler$")
    endif()
    foreach(g ${NXRT_GROUPS})
        add_test(NAME ${g} COMMAND nxrt_tests ${g} WORKING_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}")
        set_tests_properties(${g} PROPERTIES TIMEOUT 120)
    endforeach()
    if(TEST svc_audio_sdl)
        # Force SDL's no-device driver: the test asserts that the sink refuses dummy playback and the service falls back to null.
        set_tests_properties(svc_audio_sdl PROPERTIES ENVIRONMENT "SDL_AUDIODRIVER=dummy")
        # A second entry opens ALSA's built-in null PCM through the checked-in configuration, so the device queue,
        # overfill and 6-channel cases run in CI without a sound server. The dummy entry above keeps covering the
        # no-server fallback.
        add_test(NAME svc_audio_sdl_alsa_null COMMAND nxrt_tests svc_audio_sdl WORKING_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}")
        set_tests_properties(svc_audio_sdl_alsa_null PROPERTIES TIMEOUT 120
            ENVIRONMENT "SDL_AUDIODRIVER=alsa;ALSA_CONFIG_PATH=${CMAKE_CURRENT_SOURCE_DIR}/tests/alsa-null.conf")
    endif()
    if(TEST write_watch)
        set_tests_properties(write_watch PROPERTIES TIMEOUT 300)   # 3000 region rebuilds under four faulting writers: 90-110 s on 4 cores
    endif()
    message(STATUS "nxrt test groups: ${NXRT_GROUPS}")

    # Lifted-code integration tests (tests/lift): need the recompiler, its Python environment and the AArch64 clang.
    # WIN32 only: guest_build.py drives the Windows LLVM install (`llvm-objdump.exe`, build_prog.LLVM) and the venv it checks for is
    # Scripts/python.exe, so on a Linux host the fixtures cannot be produced; the entries would be scheduled and fail to build.
    option(NXRT_BUILD_LIFT_TESTS "Lift test programs with nxrecomp and run them on the runtime (CTest entries lift_*)" ON)
    # The AArch64 clang the guest programs are built with (recomp/oracle/e2e/build_prog.py reads LLVM_BIN): the environment's LLVM_BIN, else
    # the folder of the host compiler when it is LLVM's (clang-cl next to clang.exe), else LLVM's default install folder.
    set(_nxrt_llvm_default "C:/Program Files/LLVM/bin")
    if(DEFINED ENV{LLVM_BIN})
        file(TO_CMAKE_PATH "$ENV{LLVM_BIN}" _nxrt_llvm_default)
    else()
        get_filename_component(_nxrt_cc_dir "${CMAKE_C_COMPILER}" DIRECTORY)
        if(EXISTS "${_nxrt_cc_dir}/clang.exe")
            set(_nxrt_llvm_default "${_nxrt_cc_dir}")
        endif()
    endif()
    set(NXRT_LIFT_LLVM_BIN "${_nxrt_llvm_default}" CACHE PATH "LLVM bin folder with clang.exe, ld.lld and llvm-objdump for the AArch64 guest programs of tests/lift")
    if(NOT NXRT_BUILD_LIFT_TESTS)
        message(STATUS "nxrt: lifted-code integration tests (tests/lift) are off (NXRT_BUILD_LIFT_TESTS=OFF)")
    elseif(NOT WIN32)
        message(STATUS "nxrt: lifted-code integration tests (tests/lift) are off on this platform: their guest ELFs are built with the Windows LLVM toolchain (tests/tools/guest_build.py)")
    elseif(NOT EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/../recomp/cmake/NxRecomp.cmake" OR NOT EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/../tools/.venv/Scripts/python.exe")
        message(STATUS "nxrt: lifted-code integration tests (tests/lift) are off: ../recomp or ../tools/.venv not found")
    elseif(NOT EXISTS "${NXRT_LIFT_LLVM_BIN}/clang.exe")
        message(STATUS "nxrt: lifted-code integration tests (tests/lift) are off: no clang.exe in NXRT_LIFT_LLVM_BIN (${NXRT_LIFT_LLVM_BIN}); set it or LLVM_BIN")
    else()
        add_subdirectory(tests/lift)
    endif()
endif()

if(NXRT_BUILD_GFX)
    include(cmake/gfx.cmake)
endif()

if(NXRT_BUILD_GAMES)
    foreach(_game ${NXRT_GAMES})
        add_subdirectory(games/${_game})
    endforeach()
endif()
# The launcher's branding and factory settings: the data part of one game module and its launcher.rc (version info, manifest). Without that
# module the launcher builds unbranded, with no resources.
if(TARGET mpr_launcher AND TARGET nxrt_game_${NXRT_LAUNCHER_GAME}_data)
    target_sources(mpr_launcher PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/games/${NXRT_LAUNCHER_GAME}/launcher.rc")
    target_link_libraries(mpr_launcher PRIVATE nxrt_game_${NXRT_LAUNCHER_GAME}_data)
    target_compile_definitions(mpr_launcher PRIVATE NXRT_LAUNCHER_GAME_REGISTER=nxrt_register_game_${NXRT_LAUNCHER_GAME}_data)
    target_link_options(mpr_launcher PRIVATE /MANIFEST:NO)   # launcher.rc carries the manifest
endif()
# Each test executable registers the most of the test game it links: the data part (launcher tests), the core part (runtime tests), the whole
# module (graphics tests). tests/test_main.cpp calls NXRT_TEST_GAME_REGISTER before the first test.
if(NXRT_BUILD_TESTS AND NXRT_TEST_GAME)
    set(_g "${NXRT_TEST_GAME}")
    foreach(pair "nxrt_tests;nxrt_game_${_g}_core;nxrt_register_game_${_g}_core" "nxrt_gfx_tests;nxrt_game_${_g};nxrt_register_game_${_g}"
                 "mpr_launcher_tests;nxrt_game_${_g}_data;nxrt_register_game_${_g}_data")
        list(GET pair 0 exe)
        list(GET pair 1 lib)
        list(GET pair 2 fn)
        if(TARGET ${exe} AND TARGET ${lib})
            target_link_libraries(${exe} PRIVATE ${lib})
            target_compile_definitions(${exe} PRIVATE NXRT_TEST_GAME_REGISTER=${fn})
        endif()
    endforeach()
endif()
