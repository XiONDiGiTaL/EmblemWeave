#!/bin/sh
# SPDX-License-Identifier: MIT
#
# Stage the three Ryujinx projects the shader translator needs into
# tools/shaders/third_party/ryubing (git-ignored). This is the POSIX
# counterpart of setup_ryujinx.ps1.
#
# Source: the read-only checkout at work/refs/ryubing (Ryubing fork, pinned by
# apps/emblemweave/src/engine.rs, MIT). The build writes obj/bin next to the sources,
# so it compiles from this copy and never touches the checkout.
#
# Usage: scripts/setup_ryujinx.sh [source-checkout]

set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
src=${1:-"$here/../../../work/refs/ryubing"}
dst="$here/../third_party/ryubing"

for p in Ryujinx.Common Spv.Generator Ryujinx.Graphics.Shader; do
    [ -d "$src/src/$p" ] || {
        echo "setup_ryujinx.sh: $src/src/$p is missing" >&2
        exit 1
    }
done
for f in Directory.Build.props Directory.Packages.props global.json nuget.config LICENSE.txt; do
    [ -f "$src/$f" ] || {
        echo "setup_ryujinx.sh: $src/$f is missing" >&2
        exit 1
    }
done

rm -rf "$dst"
mkdir -p "$dst/src"
for p in Ryujinx.Common Spv.Generator Ryujinx.Graphics.Shader; do
    cp -R "$src/src/$p" "$dst/src/"
    rm -rf "$dst/src/$p/obj" "$dst/src/$p/bin"
done
for f in Directory.Build.props Directory.Packages.props global.json nuget.config LICENSE.txt; do
    cp "$src/$f" "$dst/$f"
done
echo "staged Ryujinx sources in $dst"
