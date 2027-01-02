# SPDX-License-Identifier: GPL-3.0-or-later
# Native Android bridge for the launcher shell.
#
# Builds the WeaveCore runtime's POSIX platform layer for Android ARM64 with
# the NDK toolchain and links it into libweavecore.so, which exports one C entry
# point the Rust launcher calls to prove the layer runs on the device.
#
# Configure with the NDK toolchain (scripts/android/build-deps.sh does this):
#   cmake -DCMAKE_TOOLCHAIN_FILE=<ndk>/build/cmake/android.toolchain.cmake \
#         -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-26 -DANDROID_STL=c++_static
cmake_minimum_required(VERSION 3.22)
project(emblemweave_android_native C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

set(NXRT_PLATFORM_ONLY ON CACHE BOOL "" FORCE)
set(NXRT_BUILD_LINUX_PROBE OFF CACHE BOOL "" FORCE)
set(NXRT_BUILD_TESTS ON CACHE BOOL "" FORCE)
add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../../engine/weavecore/runtime" "${CMAKE_CURRENT_BINARY_DIR}/nxrt")

add_library(weavecore SHARED android_bridge.cpp)
target_include_directories(weavecore PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/../../engine/weavecore/runtime/include")
target_link_libraries(weavecore PRIVATE nxrt_platform ${CMAKE_DL_LIBS} log)
