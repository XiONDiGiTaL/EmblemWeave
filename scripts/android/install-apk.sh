#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Installs an EmblemWeave Android APK on the attached device over ADB and starts its Activity.
#
#   scripts/android/install-apk.sh [--no-launch] [--game] [--release]
#
# Default: launcher debug APK (com.emblemweave.android/.MainActivity).
#   --game     install the separate game host APK (com.emblemweave.game/.EmblemWeaveImportActivity)
#   --release  install the release APK instead of the debug one (must already be built and signed)
#
# Environment: ADB (default: adb on PATH, else platform-tools from the SDK).

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)

no_launch=0
game=0
release=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-launch) no_launch=1 ;;
        --game) game=1 ;;
        --release) release=1 ;;
        --help|-h)
            sed -n '3,13p' "$0" | sed 's/^# \{0,1\}//'
            exit 0 ;;
        *) echo "install-apk.sh: unknown argument $1" >&2; exit 2 ;;
    esac
    shift
done

if [ "$game" -eq 1 ]; then
    if [ "$release" -eq 1 ]; then
        apk="$root/engine/fefw-recomp/android-game/app/build/outputs/apk/release/app-release.apk"
    else
        apk="$root/engine/fefw-recomp/android-game/app/build/outputs/apk/debug/app-debug.apk"
    fi
    component="com.emblemweave.game/.EmblemWeaveImportActivity"
    build_hint="scripts/android/build-game.sh"
else
    if [ "$release" -eq 1 ]; then
        apk="$root/android/app/build/outputs/apk/release/app-release.apk"
    else
        apk="$root/android/app/build/outputs/apk/debug/app-debug.apk"
    fi
    component="com.emblemweave.android/.MainActivity"
    build_hint="scripts/android/build-apk.sh"
fi
if [ ! -f "$apk" ]; then
    echo "install-apk.sh: $apk not found; run $build_hint first" >&2
    exit 1
fi

adb="${ADB:-}"
if [ -z "$adb" ]; then
    sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"
    if [ -z "$sdk" ] && [ -f "$root/android/local.properties" ]; then
        sdk=$(sed -n 's/^sdk\.dir=//p' "$root/android/local.properties" | head -1)
    fi
    if [ -n "$sdk" ] && [ -x "$sdk/platform-tools/adb$([ -f "$sdk/platform-tools/adb.exe" ] && echo .exe)" ]; then
        adb="$sdk/platform-tools/adb"
    else
        adb=adb
    fi
fi

state=$("$adb" get-state 2>&1 || true)
if [ "$state" != "device" ]; then
    echo "install-apk.sh: no Android device is connected over ADB ($state)" >&2
    "$adb" devices -l >&2 || true
    exit 1
fi

"$adb" install -r "$apk"
if [ "$no_launch" -eq 0 ]; then
    "$adb" shell am start -n "$component"
fi
