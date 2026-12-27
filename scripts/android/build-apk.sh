#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds a debug APK for the EmblemWeave Android launcher shell.
#
#   scripts/android/build-apk.sh [extra Gradle arguments...]
#
# Output: android/app/build/outputs/apk/debug/app-debug.apk
# The script first builds the native libraries with scripts/android/build-deps.sh,
# then runs the Gradle wrapper (or $GRADLE) with the SDK path in android/local.properties.
# Nothing here installs or launches the APK; use scripts/android/install-apk.sh for that.

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)

sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"
if [ -z "$sdk" ] && [ -f "$root/android/local.properties" ]; then
    sdk=$(sed -n 's/^sdk\.dir=//p' "$root/android/local.properties" | head -1)
fi
if [ -z "$sdk" ]; then
    echo "build-apk.sh: set ANDROID_SDK_ROOT (or sdk.dir in android/local.properties)" >&2
    exit 1
fi
export ANDROID_HOME="$sdk"
export ANDROID_SDK_ROOT="$sdk"

"$here/build-deps.sh"

if [ -n "${GRADLE:-}" ]; then
    run_gradle() { "$GRADLE" "$@"; }
elif [ -x "$root/android/gradlew" ]; then
    run_gradle() { "$root/android/gradlew" "$@"; }
elif [ -f "$root/android/gradlew.bat" ]; then
    # Git Bash on Windows: run the batch wrapper through cmd.exe.
    run_gradle() { cmd //c "$(cygpath -w "$root/android/gradlew.bat")" "$@"; }
else
    echo "build-apk.sh: no Gradle wrapper in android/; set GRADLE" >&2
    exit 1
fi

cd "$root/android"
run_gradle --no-daemon assembleDebug "$@"
apk="$root/android/app/build/outputs/apk/debug/app-debug.apk"
if [ ! -f "$apk" ]; then
    echo "build-apk.sh: Gradle finished without $apk" >&2
    exit 1
fi
echo "APK: $apk"
