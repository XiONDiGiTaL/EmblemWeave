# SPDX-License-Identifier: GPL-3.0-or-later
# Android arm64-v8a game host: full fefw-recomp runtime (nxrt) + graphics shell (nxrt_gfx) + static SDL3, linked into
# libmain.so. SDLActivity (com.emblemweave.game.EmblemWeaveGameActivity) loads only "main" and calls its SDL_main entry.
# Configure with the NDK CMake toolchain (scripts/android/build-game.sh); this is not part of the desktop builds.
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

add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../../runtime" runtime)

# libmain.so: SDL_main + the runtime/graphics shell. SDL3 is SDL3-static inside the runtime's link interface.
add_library(main SHARED src/main_android.cpp)
target_link_libraries(main PRIVATE nxrt_gfx)
target_compile_definitions(main PRIVATE NXRT_ANDROID_GAME=1)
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
