# SPDX-License-Identifier: GPL-3.0-or-later
# SDL3 for the native audio sink and the graphics shell. Kept in one file so a runtime-only Linux build (NXRT_BUILD_GFX=OFF)
# still gets the audio backend, while the graphics build reuses the same populated target instead of declaring SDL twice.
include(FetchContent)

# Keep the pinned source cache outside the tree and in the host's normal cache location. LOCALAPPDATA is empty on Linux, which
# used to turn this into the absolute path /nxrt/deps; a source checkout must not need write access there.
if(WIN32)
    set(_nxrt_deps_default "$ENV{LOCALAPPDATA}/nxrt/deps")
elseif(DEFINED ENV{XDG_CACHE_HOME} AND NOT "$ENV{XDG_CACHE_HOME}" STREQUAL "")
    set(_nxrt_deps_default "$ENV{XDG_CACHE_HOME}/nxrt/deps")
elseif(DEFINED ENV{HOME} AND NOT "$ENV{HOME}" STREQUAL "")
    set(_nxrt_deps_default "$ENV{HOME}/.cache/nxrt/deps")
else()
    set(_nxrt_deps_default "${CMAKE_BINARY_DIR}/deps")
endif()
set(NXRT_DEPS_DIR "${_nxrt_deps_default}" CACHE PATH "Where the pinned third-party sources are downloaded to")
set(FETCHCONTENT_QUIET OFF)
set(CMAKE_POLICY_DEFAULT_CMP0135 NEW)   # extracted files take the time of extraction

if(NOT TARGET SDL3::SDL3-static)
    # SDL 3.4.20 (zlib licence), released 2026-11-03. Built from source as a static library.
    FetchContent_Declare(sdl3
        URL https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20.tar.gz
        DOWNLOAD_DIR "${NXRT_DEPS_DIR}"
        URL_HASH SHA256=f3bb06f55bed9557227a700af2ea62e49497ebdf58037732a731a5fb3ef8581f)

    # SDL: static, only what a game needs.
    set(SDL_SHARED OFF CACHE BOOL "" FORCE)
    set(SDL_STATIC ON CACHE BOOL "" FORCE)
    set(SDL_TEST_LIBRARY OFF CACHE BOOL "" FORCE)
    set(SDL_TESTS OFF CACHE BOOL "" FORCE)
    set(SDL_EXAMPLES OFF CACHE BOOL "" FORCE)
    set(SDL_INSTALL OFF CACHE BOOL "" FORCE)
    set(SDL_DISABLE_INSTALL ON CACHE BOOL "" FORCE)
    set(SDL_DISABLE_INSTALL_DOCS ON CACHE BOOL "" FORCE)
    set(SDL_VENDOR_INFO "nxrt" CACHE STRING "" FORCE)
    if(ANDROID)
        # SDL3 Android branch: build SDL's Android video (Vulkan surface through ANativeWindow), audio (AAudio/OpenSL ES),
        # joystick/haptic/sensor and JNI bridge into SDL3-static. The Java side (org.libsdl.app.SDLActivity) is shipped by
        # android-game, so SDL's own SDL3.jar build is off; SDL creates the VkSurfaceKHR through vkCreateAndroidSurfaceKHR.
        set(SDL_ANDROID_JAR OFF CACHE BOOL "" FORCE)
        set(SDL_OPENGLES OFF CACHE BOOL "" FORCE)
    endif()
    if(NOT NXRT_BUILD_GFX)
        # A runtime-only build needs audio, not a window or a gamepad. Turning the other SDL subsystems off keeps the build free
        # of X11/Wayland development packages, which a headless server or CI runner does not have.
        set(SDL_VIDEO OFF CACHE BOOL "" FORCE)
        set(SDL_JOYSTICK OFF CACHE BOOL "" FORCE)
        set(SDL_HAPTIC OFF CACHE BOOL "" FORCE)
        set(SDL_SENSOR OFF CACHE BOOL "" FORCE)
        set(SDL_CAMERA OFF CACHE BOOL "" FORCE)
        set(SDL_DIALOG OFF CACHE BOOL "" FORCE)
        set(SDL_UNIX_CONSOLE_BUILD ON CACHE BOOL "" FORCE)
    endif()
    FetchContent_MakeAvailable(sdl3)
endif()
