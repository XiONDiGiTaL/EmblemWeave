#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds the fefw-recomp Android game host (milestones C/D): the full runtime (nxrt) + graphics shell (nxrt_gfx) + SDL3
# static linked into libmain.so, then the separate `com.emblemweave.game` debug APK. It does NOT touch the launcher shell
# (android/, com.emblemweave.android, scripts/android/build-deps.sh / build-apk.sh).
#
# Outputs (all gitignored):
#   engine/fefw-recomp/android-game/app/src/main/jniLibs/arm64-v8a/libmain.so
#   engine/fefw-recomp/android-game/app/build/outputs/apk/debug/app-debug.apk
#   build/android/game-native/    CMake build tree
#
# Requirements: Android SDK with NDK 28.2.13676358, build-tools 35.0.0, platform android-35, JDK 17+, CMake, Ninja, Bash.
# Environment: ANDROID_SDK_ROOT / ANDROID_HOME (or sdk.dir in android-game/local.properties), ANDROID_NDK_ROOT,
#              NX_ANDROID_API (default 26), JOBS (default 4), GRADLE.
#
# Usage: scripts/android/build-game.sh [--native-only]

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
cd "$root"

native_only=0
for arg in "$@"; do
    case "$arg" in
        --native-only) native_only=1 ;;
        --help|-h)
            sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
            exit 0 ;;
        *) echo "build-game.sh: unknown argument $arg" >&2; exit 2 ;;
    esac
done

game="$root/engine/fefw-recomp/android-game"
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

echo "== fefw-recomp Android runtime + graphics shell (arm64-v8a, API $api) =="
native_build="$root/build/android/game-native"
cmake -S "$game/native" -B "$native_build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$abi" \
    -DANDROID_PLATFORM="android-$api" \
    -DANDROID_STL=c++_static
# Builds nxrt, nxrt_gfx, nxrt_game_fefw and libmain.so (the demo/tests executables are skipped on Android).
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

echo "== Android game host APK (com.emblemweave.game, debug) =="
gradle="${GRADLE:-}"
if [ -z "$gradle" ]; then
    if [ -x "$game/gradlew" ]; then gradle="$game/gradlew"; else gradle="gradlew"; fi
fi
(
    cd "$game"
    ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" "$gradle" --no-daemon clean assembleDebug
)
echo "APK ready: $game/app/build/outputs/apk/debug/app-debug.apk"
ls -l "$game/app/build/outputs/apk/debug/app-debug.apk" "$lib"
