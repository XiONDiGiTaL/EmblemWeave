#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds the WeaveCore Android game host: the full runtime (nxrt) + graphics shell (nxrt_gfx) + SDL3
# static linked into libmain.so, then the separate `com.emblemweave.game` debug APK. It does NOT touch the launcher shell
# (android/, com.emblemweave.android, scripts/android/build-deps.sh / build-apk.sh).
#
# PC-assisted lifted game: when work/lift/fortunesweave (or --lifted DIR) holds the six generated lifted module
# folders from the PC lifter, they are cross-compiled with the NDK and linked with weavecore_main.cpp, so the
# APK runs the real game. Without them the host builds the milestone C/D graphics-shell test scene.
#
# Outputs (all gitignored):
#   engine/weavecore/android-game/app/src/main/jniLibs/arm64-v8a/libmain.so
#   engine/weavecore/android-game/app/build/outputs/apk/debug/app-debug.apk
#   build/android/game-native/    CMake build tree
#
# Requirements: Android SDK with NDK 28.2.13676358, build-tools 35.0.0, platform android-35, JDK 17+, CMake, Ninja, Bash.
# Environment: ANDROID_SDK_ROOT / ANDROID_HOME (or sdk.dir in android-game/local.properties), ANDROID_NDK_ROOT,
#              NX_ANDROID_API (default 26), JOBS (default 4), GRADLE, WEAVECORE_LIFT_DIR (default work/lift/fortunesweave).
#
# Usage: scripts/android/build-game.sh [--native-only] [--scene] [--lifted DIR] [--release]

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
cd "$root"

native_only=0
release=0
lift_mode=auto
lift_dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --native-only) native_only=1 ;;
        --release) release=1 ;;
        --scene) lift_mode=scene ;;
        --lifted)
            [ "$#" -ge 2 ] || { echo "build-game.sh: --lifted needs a directory" >&2; exit 2; }
            lift_mode=lifted
            lift_dir=$2
            shift ;;
        --help|-h)
            awk 'NR == 1 { next } /^set -euo pipefail$/ { exit } { sub(/^# ?/, ""); print }' "$0"
            exit 0 ;;
        *) echo "build-game.sh: unknown argument $1" >&2; exit 2 ;;
    esac
    shift
done

game="$root/engine/weavecore/android-game"
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"
if [ -z "$sdk" ] && [ -f "$game/local.properties" ]; then
    sdk=$(sed -n 's/^sdk\.dir=//p' "$game/local.properties" | head -1)
fi
if [ -z "$sdk" ] && [ -f "$root/android/local.properties" ]; then
    sdk=$(sed -n 's/^sdk\.dir=//p' "$root/android/local.properties" | head -1)
fi
if [ -z "$sdk" ] || [ ! -d "$sdk" ]; then
    echo "build-game.sh: set ANDROID_SDK_ROOT (or sdk.dir in android-game/local.properties)" >&2
    exit 1
fi

ndk="${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-}}"
if [ -z "$ndk" ]; then
    pinned="$sdk/ndk/28.2.13676358"
    if [ -d "$pinned" ]; then
        ndk="$pinned"
    else
        candidates=()
        for candidate in "$sdk"/ndk/*; do
            [ -d "$candidate" ] && candidates+=("$candidate")
        done
        if [ "${#candidates[@]}" -eq 1 ]; then
            ndk="${candidates[0]}"
        elif [ "${#candidates[@]}" -gt 1 ]; then
            echo "build-game.sh: several NDKs under $sdk/ndk; install ndk;28.2.13676358 or set ANDROID_NDK_ROOT" >&2
            exit 1
        fi
    fi
fi
if [ -z "$ndk" ] || [ ! -f "$ndk/build/cmake/android.toolchain.cmake" ]; then
    echo "build-game.sh: no Android NDK under $sdk/ndk; install ndk;28.2.13676358" >&2
    exit 1
fi

api="${NX_ANDROID_API:-26}"
jobs="${JOBS:-4}"
abi=arm64-v8a

if [ -z "$lift_dir" ]; then
    lift_dir="${WEAVECORE_LIFT_DIR:-${FEFW_LIFT_DIR:-$root/engine/weavecore/work/lift/fortunesweave}}"
fi
if [ "$lift_mode" = scene ]; then
    lift_dir=""
elif [ "$lift_mode" = lifted ] && [ ! -f "$lift_dir/main/module_main.cpp" ]; then
    echo "build-game.sh: --lifted $lift_dir has no main/module_main.cpp; run the PC lift first" >&2
    exit 1
elif [ "$lift_mode" = auto ] && [ ! -f "$lift_dir/main/module_main.cpp" ]; then
    echo "build-game.sh: no lifted sources at $lift_dir; building the graphics-shell test scene" >&2
    echo "               (lift the game on this PC first, or pass --lifted DIR; see docs/ANDROID.md)" >&2
    lift_dir=""
fi

lift_required=OFF
if [ "$lift_mode" = lifted ]; then
    lift_required=ON
fi
if [ -n "$lift_dir" ]; then
    echo "== WeaveCore Android game (PC-assisted lifted modules, arm64-v8a, API $api) =="
    echo "lifted sources: $lift_dir"
else
    echo "== WeaveCore Android runtime + graphics-shell test scene (arm64-v8a, API $api) =="
fi
native_build="$root/build/android/game-native"
cmake -S "$game/native" -B "$native_build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$abi" \
    -DANDROID_PLATFORM="android-$api" \
    -DANDROID_STL=c++_static \
    -DWEAVECORE_LIFT_DIR="$lift_dir" \
    -DWEAVECORE_LIFT_REQUIRED="$lift_required"
# Builds nxrt, nxrt_gfx, nxrt_game_fortunesweave and libmain.so (the demo/tests executables are skipped on Android).
cmake --build "$native_build" -j "$jobs"

lib="$game/app/src/main/jniLibs/$abi/libmain.so"
if [ ! -f "$lib" ]; then
    echo "build-game.sh: missing $lib" >&2
    exit 1
fi
echo "native library ready: $lib"

if [ "$native_only" -eq 1 ]; then
    exit 0
fi

if [ "$release" -eq 1 ]; then
    build_type=release
    gradle_task=assembleRelease
    apk="$game/app/build/outputs/apk/release/app-release.apk"
else
    build_type=debug
    gradle_task=assembleDebug
    apk="$game/app/build/outputs/apk/debug/app-debug.apk"
fi
echo "== Android game host APK (com.emblemweave.game, $build_type) =="
gradle="${GRADLE:-}"
if [ -z "$gradle" ]; then
    if [ -x "$game/gradlew" ]; then gradle="$game/gradlew"; else gradle="gradlew"; fi
fi
(
    cd "$game"
    ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" "$gradle" --no-daemon clean "$gradle_task"
)
echo "APK ready: $apk"
ls -l "$apk" "$lib"
