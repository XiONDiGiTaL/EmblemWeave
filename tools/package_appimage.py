#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build the RecompLauncher-compatible EmblemWeave AppImage from a staged Linux release folder.

The AppImage carries the same application as the backup tarball: the launcher, the native engine and
its sources, shader tools, offline wheels, desktop metadata and `recomplauncher.json`. The AppDir
layout puts the launcher at `usr/bin/emblemweave` and `AppRun` at the root, finds the engine from
`APPDIR` (never from `APPIMAGE`), keeps every link relative, and bundles only the X11 keyboard
runtime libraries beside the host's graphics and audio drivers.

  python3 tools/package_linux.py --native --stage-only \\
      --version 0.1.48-beta.1 --launcher target/release/EmblemWeave \\
      --engine engine/fefw-recomp --lifter-wheels /path/to/wheels --out-dir target/pkg-linux
  python3 tools/package_appimage.py --stage target/pkg-linux/EmblemWeave-v0.1.48-beta.1-linux-x64 \\
      --version 0.1.48-beta.1 --out-dir target/pkg-linux

`appimagetool` and the type-2 runtime come from the official AppImage continuous releases. Their
SHA-256 digests are pinned below and checked before either file runs. Pass `--appimagetool` and
`--runtime` to use copies you already verified yourself. Pass `--runtime-libs DIR` to bundle the X11
keyboard libraries that winit loads with dlopen (soname-named files in DIR, for example Debian bullseye
copies built for an older glibc than the build host).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import stat
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

APPIMAGE_TOOL_URL = "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
APPIMAGE_TOOL_SHA256 = "e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03"
RUNTIME_URL = "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
RUNTIME_SHA256 = "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"

APPIMAGE_SUFFIX = "-x86_64.AppImage"
ENGINE_REL = "engine/fefw-recomp/game-build/fefw/build/release/fefw"
# No host runtime library travels inside the AppImage. The launcher does not link libstdc++, and a
# libstdc++ from the build host needs a newer glibc (GLIBC_2.38), which makes the host's Mesa software
# driver fail to load on Ubuntu 22.04 (glibc 2.35). The engine itself needs glibc 2.43, so systems that can
# run it carry a matching libstdc++ on the host. libc, libm, libstdc++, libgcc_s, the Vulkan loader,
# X11/Wayland and audio libraries stay host-supplied.
BUNDLED_LIBS = ()
ALLOWED_BUNDLED = frozenset(BUNDLED_LIBS)
# winit loads the X11 keyboard libraries with dlopen, so they never appear in a NEEDED list. When
# --runtime-libs points at soname-named copies (for example from Debian bullseye, built for an older glibc
# than the Arch build host), all of them are bundled. The list includes their own dependencies.
RUNTIME_LIBS = (
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libxcb-xkb.so.1",
    "libxcb.so.1",
    "libXau.so.6",
    "libXdmcp.so.6",
    "libbsd.so.0",
    "libmd.so.0",
)

APPRUN = """#!/bin/sh
# EmblemWeave AppRun. Runs from a mounted AppImage and from an unpacked, moved folder.
set -eu
SELF_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APPDIR="${APPDIR:-$SELF_DIR}"
export APPDIR
export OWD="${OWD:-$PWD}"
export ARGV0="${ARGV0:-AppRun}"
# The runtime sets APPIMAGE only for a mounted AppImage. Record that for the self-update guard, then remove it
# from the app's environment: an unpacked folder has no AppImage and no mount path is ever used for data.
if [ -n "${APPIMAGE:-}" ]; then
  EMBLEMWAVE_APPIMAGE_MOUNTED=1
  export EMBLEMWAVE_APPIMAGE_MOUNTED
fi
unset APPIMAGE
PATH="$APPDIR/usr/bin:$PATH"
export PATH
LD_LIBRARY_PATH="$APPDIR/usr/lib:$APPDIR/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_LIBRARY_PATH
EW_ENGINE="${EW_ENGINE:-$APPDIR/engine/fefw-recomp}"
export EW_ENGINE
exec "$APPDIR/usr/bin/emblemweave" "$@"
"""


def fail(message: str) -> None:
    print(f"package_appimage: {message}", file=sys.stderr)
    raise SystemExit(1)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def append_tag(version: str, suffix: str) -> str:
    return f"EmblemWeave-v{version}{suffix}"


def desktop_file(root: Path) -> str:
    """The AppDir desktop entry: it names `emblemweave`, which AppRun puts on PATH."""
    source = (root / "packaging" / "linux" / "emblemweave.desktop").read_text(encoding="utf-8")
    out = []
    for line in source.splitlines():
        if line.startswith("Exec="):
            rest = line[len("Exec="):]
            args = rest.split(" ", 1)[1] if " " in rest else ""
            out.append("Exec=emblemweave" + (f" {args}" if args else ""))
        elif line.startswith("TryExec="):
            out.append("TryExec=emblemweave")
        else:
            out.append(line)
    return "\n".join(out) + "\n"


def ldd_resolved(binary: Path) -> dict[str, Path]:
    """Map library name -> resolved path for a dynamically linked binary, using `ldd`."""
    done = subprocess.run(["ldd", str(binary)], text=True, capture_output=True, check=False)
    if done.returncode != 0:
        fail(f"ldd could not read {binary}: {done.stderr.strip()}")
    found: dict[str, Path] = {}
    for line in done.stdout.splitlines():
        line = line.strip()
        if "=>" not in line:
            continue
        name, rest = line.split("=>", 1)
        name = name.strip()
        target = rest.strip().split(" ", 1)[0].strip()
        if not name or not target or target == "not":
            continue
        path = Path(target)
        if path.is_file():
            found[name] = path
    return found


def bundled_library_sources(stage: Path, launcher_rel: str = "EmblemWeave") -> dict[str, Path]:
    """The host libraries to bundle: only those in BUNDLED_LIBS that the launcher or engine needs."""
    binaries = [stage / launcher_rel, stage / ENGINE_REL]
    wanted: dict[str, Path] = {}
    for binary in binaries:
        if not binary.is_file():
            continue
        for name, path in ldd_resolved(binary).items():
            base = Path(name).name
            if base in ALLOWED_BUNDLED and base not in wanted:
                wanted[base] = path
    return wanted


def build_appdir(
    stage: Path, appdir: Path, version: str, root: Path = ROOT, runtime_libs_dir: Path | None = None
) -> dict:
    """Create the AppDir from a staged Linux release folder. Returns details for the manifest."""
    if not stage.is_dir():
        fail(f"the staged release folder {stage} does not exist")
    launcher = stage / "EmblemWeave"
    if not launcher.is_file():
        fail(f"the staged release has no EmblemWeave launcher at {launcher}")
    with launcher.open("rb") as handle:
        if handle.read(4) != b"\x7fELF":
            fail(f"{launcher} is not an ELF executable")
    if not (stage / "recomplauncher.json").is_file():
        fail(f"the staged release has no recomplauncher.json at its root: {stage}")

    libs = bundled_library_sources(stage)
    if appdir.exists():
        shutil.rmtree(appdir)
    shutil.copytree(stage, appdir, symlinks=True)

    # The launcher lives at usr/bin/emblemweave; AppRun is the only entry point at the root.
    (appdir / "usr" / "bin").mkdir(parents=True, exist_ok=True)
    target = appdir / "usr" / "bin" / "emblemweave"
    os.replace(appdir / "EmblemWeave", target)
    target.chmod(0o755)

    # Icons: the AppImage spec wants <name>.png and .DirIcon at the root; keep them relative links.
    icons_src = appdir / "share" / "icons"
    icons_dst = appdir / "usr" / "share" / "icons"
    if icons_src.is_dir():
        icons_dst.parent.mkdir(parents=True, exist_ok=True)
        if icons_dst.exists():
            shutil.rmtree(icons_dst)
        shutil.copytree(icons_src, icons_dst, symlinks=True)
    icon_256 = "usr/share/icons/hicolor/256x256/apps/emblemweave.png"
    if not (appdir / icon_256).is_file():
        fail(f"the staged icons do not contain {icon_256}")
    for link, dest in (("emblemweave.png", icon_256), (".DirIcon", "emblemweave.png")):
        link_path = appdir / link
        if link_path.exists() or link_path.is_symlink():
            link_path.unlink()
        os.symlink(dest, link_path)

    desktop = desktop_file(root)
    (appdir / "emblemweave.desktop").write_text(desktop, encoding="utf-8")
    applications = appdir / "usr" / "share" / "applications"
    applications.mkdir(parents=True, exist_ok=True)
    (applications / "emblemweave.desktop").write_text(desktop, encoding="utf-8")

    apprun = appdir / "AppRun"
    apprun.write_text(APPRUN, encoding="utf-8")
    apprun.chmod(0o755)

    # Bundled X11 keyboard runtime libraries, resolved to plain files beside the host-supplied drivers.
    lib_dir = appdir / "usr" / "lib"
    lib_dir.mkdir(parents=True, exist_ok=True)
    bundled: dict[str, str] = {}
    for name, source in sorted(libs.items()):
        if name not in ALLOWED_BUNDLED:
            continue
        dst = lib_dir / name
        shutil.copyfile(source.resolve(), dst)
        dst.chmod(0o644)
        bundled[name] = sha256_file(dst)
    if runtime_libs_dir is not None:
        if not runtime_libs_dir.is_dir():
            fail(f"the runtime libraries folder {runtime_libs_dir} does not exist")
        for name in RUNTIME_LIBS:
            source = runtime_libs_dir / name
            if not source.is_file():
                fail(f"the runtime libraries folder {runtime_libs_dir} is missing {name}")
            dst = lib_dir / name
            shutil.copyfile(source.resolve(), dst)
            dst.chmod(0o644)
            bundled[name] = sha256_file(dst)

    # Guard against absolute or escaping links: every shipped link must stay inside the AppDir.
    for path in appdir.rglob("*"):
        if path.is_symlink():
            raw = os.readlink(path)
            if os.path.isabs(raw):
                fail(f"{path.relative_to(appdir)} is an absolute link ({raw}); AppImage links must stay relative")
            resolved = (path.parent / raw).resolve()
            try:
                resolved.relative_to(appdir.resolve())
            except ValueError:
                fail(f"{path.relative_to(appdir)} links outside the AppDir ({raw})")

    return {
        "name": appdir.name,
        "version": version,
        "launcher": "usr/bin/emblemweave",
        "apprun": "AppRun",
        "recomplauncher": "recomplauncher.json",
        "bundled_libraries": bundled,
    }


def fetch_verified(url: str, dest: Path, expected_sha256: str, label: str) -> Path:
    if not dest.is_file() or sha256_file(dest) != expected_sha256:
        dest.parent.mkdir(parents=True, exist_ok=True)
        part = dest.with_name(dest.name + ".part")
        print(f"package_appimage: downloading {label} from {url}")
        done = subprocess.run(
            ["curl", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3",
             "--max-time", "300", "-o", str(part), url],
            check=False,
        )
        if done.returncode != 0 or not part.is_file():
            part.unlink(missing_ok=True)
            fail(f"could not download {label} from {url}")
        actual = sha256_file(part)
        if actual != expected_sha256:
            part.unlink(missing_ok=True)
            fail(
                f"{label} from {url} has SHA-256 {actual}, not the pinned {expected_sha256}; refusing to run it. "
                "Pass a copy you verified yourself with --appimagetool/--runtime if upstream changed its continuous build."
            )
        os.replace(part, dest)
        print(f"package_appimage: {label} verified, SHA-256 {actual}")
    dest.chmod(0o755)
    return dest


def run_appimagetool(tool: Path, runtime: Path, appdir: Path, out: Path, log_path: Path | None) -> None:
    env = os.environ.copy()
    env["ARCH"] = "x86_64"
    env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    env.setdefault("SOURCE_DATE_EPOCH", "1704067200")
    command = [str(tool), "--no-appstream", "--runtime-file", str(runtime), str(appdir), str(out)]
    done = subprocess.run(command, env=env, text=True, capture_output=True, check=False)
    output = (done.stdout or "") + (done.stderr or "")
    if log_path is not None:
        log_path.write_text(output, encoding="utf-8")
    if done.returncode != 0 or not out.is_file():
        fail(f"appimagetool failed (exit {done.returncode}):\n{output[-3000:]}")
    out.chmod(0o755)


def verify_appimage(image: Path, version: str, expected_recomplauncher: Path | None = None) -> dict:
    """Extract the AppImage with its own runtime and run `AppRun --version` from another folder."""
    with tempfile.TemporaryDirectory(prefix="ew-appimage-verify-") as tmp:
        tmp_path = Path(tmp)
        done = subprocess.run(
            [str(image), "--appimage-extract"], cwd=tmp_path, text=True, capture_output=True, check=False
        )
        if done.returncode != 0:
            fail(f"the AppImage did not extract: {(done.stderr or done.stdout)[-1500:]}")
        extracted = tmp_path / "squashfs-root"
        required = [
            "AppRun",
            "recomplauncher.json",
            "usr/bin/emblemweave",
            "emblemweave.png",
            ".DirIcon",
            "emblemweave.desktop",
            "usr/lib",
            ENGINE_REL,
        ]
        missing = [rel for rel in required if not (extracted / rel).exists()]
        if missing:
            fail(f"the extracted AppImage is missing: {', '.join(missing)}")
        if not os.access(extracted / "AppRun", os.X_OK):
            fail("the extracted AppRun is not executable")
        if not os.access(extracted / "usr/bin/emblemweave", os.X_OK):
            fail("the extracted launcher is not executable")
        if expected_recomplauncher is not None and (extracted / "recomplauncher.json").read_bytes() != expected_recomplauncher.read_bytes():
            fail("the embedded recomplauncher.json differs from the release's recomplauncher.json")
        for link in (extracted / "emblemweave.png", extracted / ".DirIcon"):
            if not link.is_symlink():
                fail(f"{link.name} is not a symbolic link")
            if os.path.isabs(os.readlink(link)):
                fail(f"{link.name} is an absolute link")
        # Run from some other folder with APPIMAGE unset, exactly as RecompLauncher starts an unpacked AppImage.
        other = tmp_path / "elsewhere"
        other.mkdir()
        env = os.environ.copy()
        env.pop("APPIMAGE", None)
        env["XDG_CONFIG_HOME"] = str(other / "config")
        env["XDG_DATA_HOME"] = str(other / "data")
        env.pop("RECOMPLAUNCHER_DATA", None)
        env.pop("RECOMPLAUNCHER", None)
        done = subprocess.run(
            [str(extracted / "AppRun"), "--version"], cwd=other, env=env, text=True, capture_output=True, check=False
        )
        if done.returncode != 0:
            fail(f"the extracted AppRun --version failed: {(done.stderr or done.stdout)[-1500:]}")
        if f"EmblemWeave {version}" not in done.stdout:
            fail(f"the extracted AppRun --version printed {done.stdout.strip()!r}, expected EmblemWeave {version}")
        # A moved folder must keep working: rename the extracted folder and run AppRun again.
        moved = tmp_path / "moved-somewhere-else"
        os.replace(extracted, moved)
        done = subprocess.run(
            [str(moved / "AppRun"), "--version"], cwd=other, env=env, text=True, capture_output=True, check=False
        )
        if done.returncode != 0 or f"EmblemWeave {version}" not in done.stdout:
            fail(f"AppRun failed after moving the extracted folder: {(done.stderr or done.stdout)[-1500:]}")
    return {
        "extracted_runs": True,
        "version": version,
        "appimage_unset": True,
        "moved_folder_runs": True,
    }


def update_manifest(manifest_path: Path, info: dict, image: Path) -> None:
    doc = json.loads(manifest_path.read_text(encoding="utf-8"))
    doc["appimage"] = {
        "name": image.name,
        "sha256": sha256_file(image),
        "size": image.stat().st_size,
        "recomplauncher": "recomplauncher.json",
        "bundled_libraries": info.get("bundled_libraries", {}),
    }
    manifest_path.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--stage", required=True, type=Path, help="staged EmblemWeave-v<version>-linux-x64 folder")
    parser.add_argument("--version", required=True)
    parser.add_argument("--out-dir", type=Path, default=Path("target/pkg-linux"))
    parser.add_argument("--appimagetool", type=Path, help="verified appimagetool AppImage (default: official continuous release)")
    parser.add_argument("--runtime", type=Path, help="verified type-2 runtime ELF (default: official continuous release)")
    parser.add_argument("--tools-dir", type=Path, default=ROOT / "target" / "appimage-tools",
                        help="where the verified appimagetool/runtime downloads are cached")
    parser.add_argument("--appdir-only", action="store_true", help="build the AppDir and stop (no AppImage)")
    parser.add_argument(
        "--runtime-libs",
        type=Path,
        help="folder of soname-named X11 keyboard runtime libraries (libxkbcommon, libxkbcommon-x11 and "
        "their libxcb/libXau/libXdmcp/libbsd/libmd dependencies) built for the oldest target glibc; bundles them",
    )
    parser.add_argument("--no-verify", action="store_true", help="skip the extraction and unpacked-run check")
    parser.add_argument("--manifest", type=Path, help="update this release-manifest-linux.json with the AppImage entry")
    args = parser.parse_args(argv)

    stage = args.stage.resolve()
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    appdir = out_dir / f"EmblemWeave-v{args.version}.AppDir"
    runtime_libs = args.runtime_libs.resolve() if args.runtime_libs is not None else None
    info = build_appdir(stage, appdir, args.version, runtime_libs_dir=runtime_libs)
    print(f"package_appimage: AppDir at {appdir}")
    if args.appdir_only:
        return 0

    tools = args.tools_dir.resolve()
    if args.appimagetool is not None:
        tool = args.appimagetool.resolve()
        if not tool.is_file():
            fail(f"appimagetool not found at {tool}")
        tool.chmod(0o755)
    else:
        tool = fetch_verified(APPIMAGE_TOOL_URL, tools / "appimagetool-x86_64.AppImage", APPIMAGE_TOOL_SHA256, "appimagetool")
    if args.runtime is not None:
        runtime = args.runtime.resolve()
        if not runtime.is_file():
            fail(f"runtime not found at {runtime}")
    else:
        runtime = fetch_verified(RUNTIME_URL, tools / "runtime-x86_64", RUNTIME_SHA256, "type-2 runtime")

    image = out_dir / append_tag(args.version, APPIMAGE_SUFFIX)
    if image.exists():
        image.unlink()
    run_appimagetool(tool, runtime, appdir, image, out_dir / "appimagetool.log")
    if image.stat().st_size < 1_000_000:
        fail(f"the generated AppImage {image} is unexpectedly small ({image.stat().st_size} bytes)")
    digest = sha256_file(image)
    print(f"package_appimage: {image}")
    print(f"package_appimage: sha256 {digest}")

    release_json = ROOT / "recomplauncher.json"
    if args.manifest is not None:
        update_manifest(args.manifest, info, image)

    if not args.no_verify:
        result = verify_appimage(image, args.version, release_json)
        print(f"package_appimage: unpacked execution verified: {json.dumps(result)}")

    # Leave the release-top recomplauncher.json beside the assets for RecompLauncher's fallback lookup.
    shutil.copyfile(release_json, out_dir / "recomplauncher.json")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
