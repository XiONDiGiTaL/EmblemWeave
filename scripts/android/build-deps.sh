#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds the Android arm64-v8a native libraries for the EmblemWeave launcher
# shell into android/app/src/main/jniLibs/arm64-v8a/:
#   libweavecore.so               NDK-built runtime platform layer + diagnostic bridge
#   libemblemweave_android.so   the Rust/egui launcher shell (cargo cdylib)
#
# Requirements: Android SDK with NDK 28.2.13676358, build-tools 35.0.0 and
# platform android-35, a JDK 17+, Rust with the aarch64-linux-android target,
# CMake, Ninja and Bash.
#
# Environment:
#   ANDROID_SDK_ROOT / ANDROID_HOME   SDK path (or sdk.dir in android/local.properties)
#   ANDROID_NDK_ROOT                  overrides the NDK inside the SDK
#   NX_ANDROID_API                    Android API level (default 26, matches minSdk)
#   JOBS                              build parallelism (default 4)
#
# Build outputs go to build/android/ (gitignored), apart from desktop outputs.

set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
cd "$root"

sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"
if [ -z "$sdk" ] && [ -f "$root/android/local.properties" ]; then
    sdk=$(sed -n 's/^sdk\.dir=//p' "$root/android/local.properties" | head -1)
fi
if [ -z "$sdk" ]; then
    echo "build-deps.sh: set ANDROID_SDK_ROOT (or sdk.dir in android/local.properties)" >&2
    exit 1
fi
if [ ! -d "$sdk" ]; then
    echo "build-deps.sh: Android SDK not found at $sdk" >&2
    exit 1
fi

ndk="${ANDROID_NDK_ROOT:-}"
if [ -z "$ndk" ]; then
    pinned="$sdk/ndk/28.2.13676358"
    if [ -d "$pinned" ]; then
        ndk="$pinned"
    else
        # Accept a single other installed NDK, but name the tested version when there is none or several.
        candidates=()
        for candidate in "$sdk"/ndk/*; do
            [ -d "$candidate" ] && candidates+=("$candidate")
        done
        if [ "${#candidates[@]}" -eq 1 ]; then
            ndk="${candidates[0]}"
        elif [ "${#candidates[@]}" -gt 1 ]; then
            echo "build-deps.sh: several NDKs under $sdk/ndk; install ndk;28.2.13676358 or set ANDROID_NDK_ROOT" >&2
            exit 1
        fi
    fi
fi
if [ -z "$ndk" ] || [ ! -f "$ndk/build/cmake/android.toolchain.cmake" ]; then
    echo "build-deps.sh: no Android NDK under $sdk/ndk; install ndk;28.2.13676358" >&2
    exit 1
fi

api="${NX_ANDROID_API:-26}"
jobs="${JOBS:-4}"
abi=arm64-v8a
host_tag=windows-x86_64
case "$(uname -s)" in
    Linux*) host_tag=linux-x86_64 ;;
    Darwin*) host_tag=darwin-x86_64 ;;
esac
toolchain="$ndk/toolchains/llvm/prebuilt/$host_tag/bin"
tag="aarch64-linux-android${api}"
if [ ! -f "$toolchain/clang.exe" ] && [ ! -f "$toolchain/clang" ]; then
    echo "build-deps.sh: NDK compiler not found under $toolchain" >&2
    exit 1
fi
if [ -f "$toolchain/clang.exe" ]; then
    # Windows NDK: the target wrappers are .cmd scripts (Rust's Command runs them).
    clang="$toolchain/${tag}-clang.cmd"
    cxx="$toolchain/${tag}-clang++.cmd"
    ar="$toolchain/llvm-ar.exe"
else
    clang="$toolchain/${tag}-clang"
    cxx="$toolchain/${tag}-clang++"
    ar="$toolchain/llvm-ar"
fi
if [ ! -f "$clang" ]; then
    echo "build-deps.sh: NDK has no $tag compiler wrapper ($clang)" >&2
    exit 1
fi

out="$root/android/app/src/main/jniLibs/$abi"
mkdir -p "$out"

echo "== native runtime platform layer (arm64-v8a, API $api) =="
native_build="$root/build/android/native"
cmake -S "$root/android/native" -B "$native_build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$abi" \
    -DANDROID_PLATFORM="android-$api" \
    -DANDROID_STL=c++_static
cmake --build "$native_build" --target weavecore -j "$jobs"
cp "$native_build/libweavecore.so" "$out/libweavecore.so"

echo "== launcher shell (Rust cdylib, aarch64-linux-android) =="
export PATH="$HOME/.cargo/bin:$PATH"
export ANDROID_NDK_HOME="$ndk"
export ANDROID_NDK_ROOT="$ndk"
export CC_aarch64_linux_android="$clang"
export CXX_aarch64_linux_android="$cxx"
export AR_aarch64_linux_android="$ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang"
profile="${NX_ANDROID_PROFILE:-android-dev}"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
cargo build -p emblemweave-android --profile "$profile" --target aarch64-linux-android
rust_lib="$target_dir/aarch64-linux-android/$profile/libemblemweave_android.so"
if [ ! -f "$rust_lib" ]; then
    echo "build-deps.sh: missing $rust_lib" >&2
    exit 1
fi
cp "$rust_lib" "$out/libemblemweave_android.so"
echo "native libraries ready in $out:"
ls -l "$out"
