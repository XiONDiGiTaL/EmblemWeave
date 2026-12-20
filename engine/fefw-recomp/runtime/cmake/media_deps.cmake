# SPDX-License-Identifier: GPL-3.0-or-later
# FFmpeg 8.1 public headers (LGPL-2.1-or-later, third_party/ffmpeg) for the optional libavcodec AV1 backend
# (src/media/movie_ffmpeg.cpp). Only headers are vendored; the avcodec/avutil (and their swresample) DLLs are loaded at
# run time and are not linked. No FFmpeg binary is redistributed.
target_include_directories(nxrt SYSTEM PRIVATE "${CMAKE_CURRENT_LIST_DIR}/../third_party/ffmpeg/include")

# libvpx (BSD-3-Clause; x86inc macros ISC) for the host nn::codec VP9/VP8 decoders (src/media/video_codec.cpp).
# libvpx builds with its own configure script, not CMake, so it is taken prebuilt from vcpkg, static with the static MSVC runtime (/MT)
# like everything else here:
#     vcpkg install libvpx:x64-windows-static        (vcpkg port libvpx 1.16.0#3)
# NXRT_LIBVPX_ROOT points at that install (default: C:/vcpkg, then $VCPKG_ROOT) (the folder with include/vpx and lib/vpx.lib).
# Controlled by NXRT_LIBVPX (boolean) from the main CMakeLists.txt. When OFF, the runtime builds without the decoders (NXRT_HAVE_LIBVPX=0).
if(NXRT_LIBVPX)
    set(NXRT_LIBVPX_ROOT "" CACHE PATH "vcpkg x64-windows-static install with libvpx (include/vpx, lib/vpx.lib); empty: look in the usual places")
    set(_nxrt_vpx_roots "${NXRT_LIBVPX_ROOT}" "C:/vcpkg/installed/x64-windows-static")
    if(DEFINED ENV{VCPKG_ROOT})
        list(APPEND _nxrt_vpx_roots "$ENV{VCPKG_ROOT}/installed/x64-windows-static")
    endif()
    list(TRANSFORM _nxrt_vpx_roots APPEND "/include" OUTPUT_VARIABLE _nxrt_vpx_inc)
    list(TRANSFORM _nxrt_vpx_roots APPEND "/lib" OUTPUT_VARIABLE _nxrt_vpx_lib)
    find_path(NXRT_LIBVPX_INCLUDE vpx/vpx_decoder.h PATHS ${_nxrt_vpx_inc} NO_DEFAULT_PATH)
    find_library(NXRT_LIBVPX_LIB NAMES vpx vpxmt PATHS ${_nxrt_vpx_lib} NO_DEFAULT_PATH)
    if(NXRT_LIBVPX_INCLUDE AND NXRT_LIBVPX_LIB)
        message(STATUS "nxrt: libvpx ${NXRT_LIBVPX_LIB} (host VP9/VP8 decoders)")
        target_include_directories(nxrt SYSTEM PRIVATE "${NXRT_LIBVPX_INCLUDE}")
        target_link_libraries(nxrt PUBLIC "${NXRT_LIBVPX_LIB}")
        target_compile_definitions(nxrt PRIVATE NXRT_HAVE_LIBVPX=1)
    else()
        message(STATUS "nxrt: libvpx not found (looked in: ${_nxrt_vpx_roots}): no host video decoders")
        target_compile_definitions(nxrt PRIVATE NXRT_HAVE_LIBVPX=0)
    endif()
else()
    message(STATUS "nxrt: NXRT_LIBVPX=OFF: no host video decoders")
    target_compile_definitions(nxrt PRIVATE NXRT_HAVE_LIBVPX=0)
endif()

# dav1d (BSD-2-Clause, third_party/dav1d) for the Switch 2 movie player's AV1 decoder (src/media/movie_vdec.cpp): built from source, with
# its x86-64 assembly when NASM is found (NXRT_DAV1D_ASM; the runtime logs which one it has).
# Controlled by NXRT_DAV1D (boolean) from the main CMakeLists.txt.
if(NXRT_DAV1D)
    if(WIN32)
        add_subdirectory("${CMAKE_CURRENT_LIST_DIR}/../third_party/dav1d" "${CMAKE_BINARY_DIR}/third_party/dav1d")
        target_link_libraries(nxrt PUBLIC nxrt_dav1d)
        target_compile_definitions(nxrt PRIVATE NXRT_HAVE_DAV1D=1)
        if(NXRT_DAV1D_ASM)
            target_compile_definitions(nxrt PRIVATE NXRT_DAV1D_ASM=1)
        endif()
    else()
        # Linux/POSIX: the vendored copy is configured for Windows x64 (config.h, win32/thread.c, win64 NASM objects). Use the
        # distribution's dav1d, which ships the optimised x86-64 assembly, instead of a slow generic C rebuild.
        find_path(NXRT_DAV1D_INCLUDE_DIR NAMES dav1d/dav1d.h)
        find_library(NXRT_DAV1D_LIBRARY NAMES dav1d)
        if(NOT NXRT_DAV1D_INCLUDE_DIR OR NOT NXRT_DAV1D_LIBRARY)
            message(FATAL_ERROR "NXRT_DAV1D=ON on ${CMAKE_SYSTEM_NAME} needs the system dav1d development package (dav1d/dav1d.h and libdav1d)")
        endif()
        message(STATUS "nxrt: dav1d ${NXRT_DAV1D_LIBRARY} (host AV1 movies)")
        target_include_directories(nxrt SYSTEM PRIVATE "${NXRT_DAV1D_INCLUDE_DIR}")
        target_link_libraries(nxrt PUBLIC "${NXRT_DAV1D_LIBRARY}")
        target_compile_definitions(nxrt PRIVATE NXRT_HAVE_DAV1D=1)
        if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|amd64|AMD64)$")
            target_compile_definitions(nxrt PRIVATE NXRT_DAV1D_ASM=1)
        endif()
    endif()
else()
    target_compile_definitions(nxrt PRIVATE NXRT_HAVE_DAV1D=0)
endif()
