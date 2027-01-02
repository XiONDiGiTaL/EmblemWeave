# SPDX-License-Identifier: GPL-3.0-or-later
#
# Isolated experimental toolchain for the MinGW-w64 feasibility study.
# This file is NOT used by EmblemWeave or the production build. The production
# Windows build stays on LLVM clang-cl + lld-link with the MSVC headers and
# Windows SDK (see docs/MINGW_FEASIBILITY.md).
#
# Set MINGW_CC, MINGW_CXX and optionally MINGW_RC to an installed MinGW-w64 or
# llvm-mingw compiler before configuring with -DCMAKE_TOOLCHAIN_FILE=<this file>.
# Expect configure or compile failures until the Windows-GNU flag, library and
# WRL/COM changes described in docs/MINGW_FEASIBILITY.md are implemented.

set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR x86_64)

if(NOT DEFINED ENV{MINGW_CC} OR "$ENV{MINGW_CC}" STREQUAL "" OR
   NOT DEFINED ENV{MINGW_CXX} OR "$ENV{MINGW_CXX}" STREQUAL "")
    message(FATAL_ERROR "Set MINGW_CC and MINGW_CXX to the experimental MinGW-w64 or llvm-mingw compilers.")
endif()

set(CMAKE_C_COMPILER "$ENV{MINGW_CC}" CACHE FILEPATH "experimental MinGW C compiler" FORCE)
set(CMAKE_CXX_COMPILER "$ENV{MINGW_CXX}" CACHE FILEPATH "experimental MinGW C++ compiler" FORCE)
if(DEFINED ENV{MINGW_RC} AND NOT "$ENV{MINGW_RC}" STREQUAL "")
    set(CMAKE_RC_COMPILER "$ENV{MINGW_RC}" CACHE FILEPATH "experimental MinGW resource compiler" FORCE)
endif()

# Search for host programs (Python, CMake tools) on the normal host paths, but
# keep libraries and headers inside the target toolchain's prefixes unless the
# experiment explicitly adds a root.
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)

# The experiment uses the MinGW ABI, not the MSVC /MT runtime.
set(CMAKE_MSVC_RUNTIME_LIBRARY "")
