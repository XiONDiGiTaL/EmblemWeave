# SPDX-License-Identifier: GPL-3.0-or-later
# The Fire Emblem: Fortune's Weave game module (docs/GAME_BOUNDARY.md, fortunesweave_game.h). Libraries, each a superset of the one before:
#   nxrt_game_fortunesweave_data   identity, file names (pure data; the launcher links it)
#   nxrt_game_fortunesweave_core   + title facts (links nxrt)
#   nxrt_game_fortunesweave        + play-mode hooks (links nxrt_gfx; only with NXRT_BUILD_GFX). weavecore.exe links this one.
set(_fortune "${CMAKE_CURRENT_SOURCE_DIR}")
set(_rt "${PROJECT_SOURCE_DIR}")

add_library(nxrt_game_fortunesweave_data STATIC "${_fortune}/fortunesweave_data.cpp")
target_include_directories(nxrt_game_fortunesweave_data PUBLIC "${_rt}/include" "${_rt}/games" "${_fortune}")
target_compile_features(nxrt_game_fortunesweave_data PUBLIC cxx_std_20)

add_library(nxrt_game_fortunesweave_core STATIC "${_fortune}/fortunesweave_core.cpp" "${_fortune}/fortunesweave_sort.cpp" "${_fortune}/fortunesweave_spine.cpp")
target_link_libraries(nxrt_game_fortunesweave_core PUBLIC nxrt_game_fortunesweave_data nxrt)

if(TARGET nxrt_gfx)
    add_library(nxrt_game_fortunesweave STATIC "${_fortune}/fortunesweave_game.cpp" "${_fortune}/fortunesweave_play.cpp" "${_fortune}/fortunesweave_frame.cpp" "${_fortune}/fortunesweave_filecache.cpp" "${_fortune}/fortunesweave_res.cpp" "${_fortune}/fortunesweave_detail.cpp" "${_fortune}/fortunesweave_twprobe.cpp" "${_fortune}/fortunesweave_prompts.cpp"
                "${_fortune}/fortunesweave_menu.cpp" "${_fortune}/fortunesweave_wide.cpp" "${_fortune}/fortunesweave_mouse.cpp" "${_fortune}/fortunesweave_crowd.cpp"
                "${_fortune}/fortunesweave_mapmouse.cpp" "${_fortune}/fortunesweave_uipanes.cpp" "${_fortune}/fortunesweave_menumouse.cpp" "${_fortune}/fortunesweave_camlook.cpp"
                "${_fortune}/fortunesweave_cursor.cpp"
                "${_fortune}/fortunesweave_units.cpp"
                "${_fortune}/fortunesweave_hle.cpp")
    target_include_directories(nxrt_game_fortunesweave PUBLIC "${_rt}/src/gfx" "${_rt}/src/gfx/play")
    target_link_libraries(nxrt_game_fortunesweave PUBLIC nxrt_game_fortunesweave_core nxrt_gfx)
endif()
