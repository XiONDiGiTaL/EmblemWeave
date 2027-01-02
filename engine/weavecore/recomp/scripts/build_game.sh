#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Native Linux/SteamOS build of one game's lifted modules, link check and game executable.
#
# This is the POSIX counterpart of build_game.cmd. It uses the native clang
# toolchain, CMake and Ninja; it does not call vcvars64.bat, PowerShell, clang-cl,
# lld-link, llvm-rc, Wine or Proton. The generated C++ is produced by the same
# nxrecomp Python lifter into work/lift/<game>/<module>.
#
# After the six lifted libraries, it configures game-build/<game> against them and
# builds the native executable. That link is the deliverable: the runtime graphics
# shell, Vulkan renderer and portable game entry point are compiled from source.
# A RomFS dump is still needed to run the game; it is never copied into the build.
#
# Usage:
#   recomp/scripts/build_game.sh [game] [--no-link-check] [--no-game]
#
# Environment:
#   NX_PYTHON   Python with the nxrecomp requirements (default: tools/.venv/bin/python,
#               else the python3 on PATH)
#   NX_BUILD    build directory (default: <root>/work/build/<game>-linux; fortunesweave uses weavecore-linux)
#   NX_JOBS     compile jobs (default: CPU count, capped at 16)
#   WEAVECORE_EXEFS  prepared modules (default: <root>/game/dump/exefs)
#   WEAVECORE_GEN    generated source directory (default: <root>/work/lift/<game>)
#   WEAVECORE_LIFT_JOBS  lifter processes (default: 4)
#   CC, CXX     C and C++ compilers (default: clang/clang++)

set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
case "${1:-}" in
    -h|--help)
        awk 'NR == 1 { next } /^set -eu$/ { exit } { sub(/^# ?/, ""); print }' "$0"
        exit 0
        ;;
esac
game=${1:-fortunesweave}
build_project=$game
if [ "$build_project" = "fortunesweave" ]; then build_project=weavecore; fi
case "$game" in
    -*) echo "build_game.sh: the game id must be the first argument" >&2; exit 2 ;;
esac
link_check=1
build_game=1
shift
while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-link-check) link_check=0 ;;
        --no-game) build_game=0 ;;
        *) echo "build_game.sh: unknown argument $1" >&2; exit 2 ;;
    esac
    shift
done

[ -f "$root/recomp/games/$game/CMakeLists.txt" ] || {
    echo "build_game.sh: no game folder recomp/games/$game" >&2
    exit 2
}

cmake=${CMAKE:-cmake}
ninja=${NINJA:-ninja}
cc=${CC:-clang}
cxx=${CXX:-clang++}
for tool in "$cmake" "$ninja" "$cc" "$cxx"; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "build_game.sh: '$tool' is not on PATH" >&2
        exit 1
    fi
done

if [ -z "${NX_PYTHON:-}" ]; then
    if [ -x "$root/tools/.venv/bin/python" ]; then
        NX_PYTHON="$root/tools/.venv/bin/python"
    elif command -v python3 >/dev/null 2>&1; then
        NX_PYTHON=$(command -v python3)
    else
        echo "build_game.sh: no Python interpreter; set NX_PYTHON" >&2
        exit 1
    fi
fi
[ -x "$NX_PYTHON" ] || {
    echo "build_game.sh: NX_PYTHON is not executable: $NX_PYTHON" >&2
    exit 1
}

if [ -z "${NX_BUILD:-}" ]; then
    NX_BUILD="$root/work/build/$build_project-linux"
fi
if [ -z "${NX_GAME_BUILD:-}" ]; then
    NX_GAME_BUILD="$NX_BUILD/game"
fi
if [ -z "${WEAVECORE_CPU_VARIANT:-}" ]; then
    WEAVECORE_CPU_VARIANT=fma
export WEAVECORE_CPU_VARIANT
fi
deps=${NXRT_DEPS_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/nxrt/deps}
if [ -z "${NX_JOBS:-}" ]; then
    NX_JOBS=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)
fi
[ "$NX_JOBS" -ge 1 ] 2>/dev/null || NX_JOBS=1
[ "$NX_JOBS" -le 16 ] || NX_JOBS=16
WEAVECORE_LIFT_JOBS=${WEAVECORE_LIFT_JOBS:-4}
[ "$WEAVECORE_LIFT_JOBS" -ge 1 ] 2>/dev/null || WEAVECORE_LIFT_JOBS=1

# lld gives the same linker on every supported distribution and is what the
# runtime CI installs. Fall back to the compiler's default when it is absent.
linker_flags=""
if command -v ld.lld >/dev/null 2>&1 || command -v lld >/dev/null 2>&1; then
    linker_flags="-fuse-ld=lld"
fi

# Keep every path one argument: source trees can contain spaces and ampersands.
set -- -S "$root/recomp/games/$game" -B "$NX_BUILD" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_C_COMPILER="$cc" \
    -DCMAKE_CXX_COMPILER="$cxx" \
    -DNX_ROOT="$root" \
    -DNX_PYTHON="$NX_PYTHON" \
    -DWEAVECORE_LIFT_JOBS="$WEAVECORE_LIFT_JOBS" \
    -DCMAKE_EXE_LINKER_FLAGS="$linker_flags"
if [ -n "${WEAVECORE_EXEFS:-}" ]; then
    set -- "$@" "-DWEAVECORE_EXEFS=$WEAVECORE_EXEFS"
fi
if [ -n "${WEAVECORE_GEN:-}" ]; then
    set -- "$@" "-DWEAVECORE_GEN=$WEAVECORE_GEN"
fi

mkdir -p "$NX_BUILD"
echo "== native lifted-module build =="
echo "root:       $root"
echo "game:       $game"
echo "build:      $NX_BUILD"
echo "generated:  ${WEAVECORE_GEN:-$root/work/lift/$game}"
echo "python:     $NX_PYTHON"
echo "compilers:  $cc / $cxx"
echo "jobs:       $NX_JOBS (lift: $WEAVECORE_LIFT_JOBS)"
echo

"$cmake" "$@"
"$cmake" --build "$NX_BUILD" --target "${game}_modules" -j "$NX_JOBS"

if [ "$link_check" -eq 1 ]; then
    "$cmake" --build "$NX_BUILD" --target "${game}_link_check" -j "$NX_JOBS"
    "$NX_BUILD/${game}_link_check"
fi

if [ "$build_game" -eq 1 ]; then
    mkdir -p "$NX_GAME_BUILD"
    echo
    echo "== native game executable =="
    echo "build:      $NX_GAME_BUILD"
    echo "libraries:  $NX_BUILD"
    echo "deps:       $deps"
    "$cmake" -S "$root/game-build/$build_project" -B "$NX_GAME_BUILD" -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_COMPILER="$cc" \
        -DCMAKE_CXX_COMPILER="$cxx" \
        -DWEAVECORE_LIB_DIR="$NX_BUILD" \
        -DWEAVECORE_CPU_VARIANT="$WEAVECORE_CPU_VARIANT" \
        -DNXRT_PLATFORM_ONLY=OFF \
        -DNXRT_BUILD_GFX=ON \
        -DNXRT_BUILD_TESTS=OFF \
        -DNXRT_ASTC2BC7=ON \
        -DNXRT_UPSCALER_FSR=OFF \
        -DNXRT_UPSCALER_DLSS=OFF \
        -DNXRT_UPSCALER_XESS=OFF \
        -DNXRT_UPSCALER_NIS=OFF \
        -DNXRT_UPSCALER_MAKO=OFF \
        -DNXRT_DAV1D=ON \
        -DNXRT_LIBVPX=OFF \
        -DNXRT_DEPS_DIR="$deps" \
        -DSDL_X11_XSCRNSAVER=OFF
    "$cmake" --build "$NX_GAME_BUILD" --target "$build_project" -j "$NX_JOBS"
fi

cat <<EOF

Native lifted modules: built in $NX_BUILD.
EOF
if [ "$build_game" -eq 1 ]; then
    cat <<EOF
Native game executable: $NX_GAME_BUILD/$build_project
It reads the ExeFS and RomFS of your own dump at run time; nothing from the
dump is copied into the build.
EOF
fi
