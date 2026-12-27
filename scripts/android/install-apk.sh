#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Installs the debug APK on the attached Android device over ADB and starts the
# launcher. Used to validate milestone B on the S23 Ultra.
#
#   scripts/android/install-apk.sh [--no-launch]
#
# Environment: ADB (default: adb on PATH, else platform-tools from the SDK).

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
apk="$root/android/app/build/outputs/apk/debug/app-debug.apk"
if [ ! -f "$apk" ]; then
    echo "install-apk.sh: $apk not found; run scripts/android/build-apk.sh first" >&2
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
if [ "${1:-}" != "--no-launch" ]; then
    "$adb" shell am start -n com.emblemweave.android/.MainActivity
fi
