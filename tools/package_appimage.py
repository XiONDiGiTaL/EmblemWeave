#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build the RecompLauncher-compatible EmblemWeave AppImage from a staged Linux release folder.

The AppImage carries the same application as the backup tarball: the launcher, the native engine and
its sources, shader tools, offline wheels, desktop metadata and `recomplauncher.json`. The AppDir
layout puts the launcher at `usr/bin/emblemweave` and `AppRun` at the root. `AppRun` resolves its own
folder (including through a symlink), ignores `APPDIR`/`OWD`/`ARGV0`/`LD_LIBRARY_PATH`/`APPIMAGE` inherited
from a parent AppImage, finds the engine from its own folder (never from `APPIMAGE`), records the real
AppImage file path for the desktop entry and self-update guard, then removes `APPIMAGE` so no temporary
mount path is used for data. Every link is relative, and the AppImage bundles the X11 keyboard runtime
libraries and the engine's AV1 decoder `libdav1d.so.7` beside the host's graphics, C++ and audio drivers.

  python3 tools/package_linux.py --native --stage-only \\
      --version 0.1.48-beta.2 --launcher target/release/EmblemWeave \\
      --engine engine/weavecore --lifter-wheels /path/to/wheels --out-dir target/pkg-linux
  python3 tools/package_appimage.py --stage target/pkg-linux/EmblemWeave-v0.1.48-beta.2-linux-x64 \\
      --version 0.1.48-beta.2 --runtime-libs target/linux-runtime-libs \\
      --manifest target/pkg-linux/release-manifest-linux.json --out-dir target/pkg-linux

`appimagetool` and the type-2 runtime come from the official AppImage continuous releases. Their
SHA-256 digests are pinned below and checked before either file runs. Pass `--appimagetool` and
`--runtime` to use copies you already verified yourself. Pass `--runtime-libs DIR` to bundle the X11
keyboard libraries that winit loads with dlopen and the engine's AV1 decoder library
`libdav1d.so.7` (soname-named files in DIR, for example copies built in Ubuntu 22.04
against an older glibc than the build host).

By default the AppImage embeds AppImageUpdate update information for the GitHub release feed and
appimagetool writes the matching `.zsync` file beside it. Upload that `.zsync` file next to the
AppImage on the GitHub release. Pass `--update-information ""` to build without update information;
pass another string to use a different feed (for example a fixed release tag).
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

try:
    from tools import check_recomplauncher, linux_elf
except ImportError:  # run as `python3 tools/package_appimage.py`
    import check_recomplauncher
    import linux_elf

ROOT = Path(__file__).resolve().parent.parent

APPIMAGE_TOOL_URL = "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
APPIMAGE_TOOL_SHA256 = "e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03"
RUNTIME_URL = "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
RUNTIME_SHA256 = "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"

APPIMAGE_SUFFIX = "-x86_64.AppImage"
ZSYNC_SUFFIX = ".zsync"
# AppImageUpdate reads this string from the ELF `.upd_info` section. `latest-all` lets this beta
# copy find newer betas and the stable release when it replaces the beta; the filename is the
# `.zsync` asset published beside the AppImage. AppImageUpdate matches it against GitHub assets.
UPDATE_INFORMATION = (
    "gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|"
    "EmblemWeave-*-x86_64.AppImage.zsync"
)
ENGINE_REL = "engine/weavecore/game-build/weavecore/build/release/weavecore"

def find_engine_rel(root: Path) -> str | None:
    """The native WeaveCore engine path in a staged tree."""
    return ENGINE_REL if (root / ENGINE_REL).is_file() else None
# The launcher is packed for Ubuntu 22.04 and newer (glibc 2.35). A launcher linked on a newer build host
# passes the host-only checks but fails on that baseline, so refuse it before packing.
GLIBC_BASELINE = (2, 35)
# No host runtime library travels inside the AppImage. The launcher does not link libstdc++, and a
# libstdc++ from the build host needs a newer glibc (GLIBC_2.38), which makes the host's Mesa software
# driver fail to load on Ubuntu 22.04 (glibc 2.35). The engine is built for Ubuntu 22.04 and needs at most
# GLIBC_2.35 and GLIBCXX_3.4.30, which the host's libstdc++ 12.3 provides. libc, libm, libstdc++,
# libgcc_s, the Vulkan loader, X11/Wayland and audio libraries stay host-supplied.
# winit loads the X11 keyboard libraries with dlopen, so they never appear in a NEEDED list. When
# --runtime-libs points at soname-named copies (for example built in Ubuntu 22.04, for an older glibc
# than the Arch build host), all of them are bundled. The list includes their own dependencies.
# The engine links libdav1d.so.7 for AV1 movies (#177). The AppImage bundles that decoder built in
# Ubuntu 22.04 so it runs even on hosts that ship the older libdav1d.so.5; the tarball leaves
# libdav1d to the host.
DAV1D_SONAME = linux_elf.DAV1D_SONAME
RUNTIME_LIBS = (
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libxcb-xkb.so.1",
    "libxcb.so.1",
    "libXau.so.6",
    "libXdmcp.so.6",
    "libbsd.so.0",
    "libmd.so.0",
    DAV1D_SONAME,
)

APPRUN = """#!/bin/sh
# EmblemWeave AppRun. Runs from a mounted AppImage and from an unpacked, moved folder.
set -eu
# Follow a symlink to AppRun so an unpacked AppDir works when started through a link in PATH.
SELF=$(readlink -f -- "$0" 2>/dev/null || printf '%s\\n' "$0")
SELF_DIR=$(CDPATH= cd -- "$(dirname -- "$SELF")" && pwd -P)
# A mounted type-2 runtime sets APPDIR to its mount point before it starts this script. Keep that value only
# long enough to compare it with this script's own folder: never trust an APPDIR, OWD or APPIMAGE inherited
# from another AppImage or a parent launcher. An unpacked AppDir has no AppImage of its own even when it is
# started from a terminal inside one.
RUNTIME_APPDIR="${APPDIR:-}"
RUNTIME_DIR=""
if [ -n "$RUNTIME_APPDIR" ]; then
  RUNTIME_DIR=$(CDPATH= cd -- "$RUNTIME_APPDIR" 2>/dev/null && pwd -P || true)
fi
APPDIR="$SELF_DIR"
export APPDIR
OWD="$PWD"
export OWD
# Record a real mounted AppImage for the self-update guard and desktop entry, then remove APPIMAGE from the
# app's environment: no mount path is ever used for data.
if [ -n "${APPIMAGE:-}" ] && [ -n "$RUNTIME_DIR" ] && [ "$RUNTIME_DIR" = "$APPDIR" ]; then
  EMBLEMWAVE_APPIMAGE_MOUNTED=1
  EMBLEMWAVE_APPIMAGE_PATH="$APPIMAGE"
  export EMBLEMWAVE_APPIMAGE_MOUNTED EMBLEMWAVE_APPIMAGE_PATH
else
  unset EMBLEMWAVE_APPIMAGE_MOUNTED EMBLEMWAVE_APPIMAGE_PATH
fi
unset APPIMAGE
# Never inherit a parent AppImage's loader path (it can point into another mount and its trailing empty
# entry means the current directory) or its argv[0]. Only this AppDir's bundled libraries are added.
LD_LIBRARY_PATH="$APPDIR/usr/lib"
export LD_LIBRARY_PATH
ARGV0=AppRun
export ARGV0
PATH="$APPDIR/usr/bin:$PATH"
export PATH
if [ -z "${EW_ENGINE:-}" ]; then
  EW_ENGINE="$APPDIR/engine/weavecore"
fi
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
    verify_glibc_baseline(launcher)
    if not (stage / "recomplauncher.json").is_file():
        fail(f"the staged release has no recomplauncher.json at its root: {stage}")
    try:
        check_recomplauncher.parse_manifest((stage / "recomplauncher.json").read_bytes(), str(stage / "recomplauncher.json"))
    except check_recomplauncher.ManifestError as error:
        fail(f"the staged release has an invalid recomplauncher.json: {error}")

    if appdir.exists():
        shutil.rmtree(appdir)
    shutil.copytree(stage, appdir, symlinks=True)

    # Fortune's Weave's Obelisk Chamber crashes when its AV1 movie cannot open (#177). The stage
    # normally comes from package_linux.py, which already checks this; check again here so an
    # AppImage is never built from an older stage whose engine has no AV1 movie decoder.
    engine_rel = find_engine_rel(appdir)
    if engine_rel is None:
        fail(
            "the staged release has no native WeaveCore engine at "
            "engine/weavecore/game-build/weavecore/build/release/weavecore"
        )
    engine = appdir / engine_rel
    needed = linux_elf.elf64_needed(engine)
    if needed is None:
        fail(
            f"the staged native engine {engine_rel} is not a readable x86-64 ELF; cannot verify its "
            "libdav1d dependency (#177). Stage a native engine built with build_game.sh fortunesweave"
        )
    dav1d = [name for name in needed if name.startswith("libdav1d.so")]
    if not dav1d:
        fail(
            f"the staged native engine {engine_rel} does not link libdav1d.so; Fortune's Weave's "
            "Obelisk Chamber crashes when its AV1 movie cannot open (#177). Rebuild the engine "
            "with recomp/scripts/build_game.sh fortunesweave (NXRT_DAV1D=ON) and stage the package again"
        )
    unsupported = [name for name in dav1d if name != DAV1D_SONAME]
    if unsupported:
        fail(
            f"the staged native engine {engine_rel} needs {', '.join(unsupported)}, but the AppImage "
            f"bundles {DAV1D_SONAME}. Rebuild the engine against dav1d 1.x (#177), or update "
            "RUNTIME_LIBS and --runtime-libs to carry the soname the engine needs"
        )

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
            soname = linux_elf.elf64_soname(dst)
            if soname != name:
                fail(
                    f"the runtime libraries folder {runtime_libs_dir} supplied {name}, but that file has "
                    f"DT_SONAME {soname!r}, not {name!r}; copy the soname-named library itself, not another build"
                )
            verify_bundled_library_glibc(dst)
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

    try:
        check_recomplauncher.check_directory(appdir, "linux-appimage", expected_program="AppRun")
    except check_recomplauncher.ManifestError as error:
        fail(f"the AppDir failed RecompLauncher validation: {error}")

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


def run_appimagetool(
    tool: Path,
    runtime: Path,
    appdir: Path,
    out: Path,
    log_path: Path | None,
    update_information: str = UPDATE_INFORMATION,
) -> Path | None:
    env = os.environ.copy()
    env["ARCH"] = "x86_64"
    env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    # appimagetool writes its .zsync file through OWD, not the process working directory. Keep it beside
    # the output even when the packaging command was started from another AppImage or launcher shell.
    env["OWD"] = str(out.parent)
    env.setdefault("SOURCE_DATE_EPOCH", "1704067200")
    zsync = out.with_name(out.name + ZSYNC_SUFFIX)
    zsync.unlink(missing_ok=True)
    command = [str(tool), "--no-appstream", "--runtime-file", str(runtime)]
    if update_information:
        command += ["-u", update_information]
    command += [str(appdir), str(out)]
    # appimagetool writes the .zsync file in its current folder, not beside an absolute output path.
    # Run it in the output folder so the sidecar always lands next to the AppImage.
    done = subprocess.run(command, cwd=str(out.parent), env=env, text=True, capture_output=True, check=False)
    output = (done.stdout or "") + (done.stderr or "")
    if log_path is not None:
        log_path.write_text(output, encoding="utf-8")
    if done.returncode != 0 or not out.is_file():
        fail(f"appimagetool failed (exit {done.returncode}):\n{output[-3000:]}")
    out.chmod(0o755)
    if update_information and not zsync.is_file():
        fail(f"appimagetool did not write {zsync.name} beside {out.name}; update information needs the zsync asset")
    return zsync if update_information else None


def elf_section(image: Path, wanted: str) -> bytes | None:
    """Read one ELF64 little-endian section from an AppImage, or None when it is absent."""
    with image.open("rb") as handle:
        header = handle.read(64)
        if len(header) < 64 or header[:4] != b"\x7fELF" or header[4] != 2 or header[5] != 1:
            return None
        shoff = int.from_bytes(header[0x28:0x30], "little")
        shentsize = int.from_bytes(header[0x3A:0x3C], "little")
        shnum = int.from_bytes(header[0x3C:0x3E], "little")
        shstrndx = int.from_bytes(header[0x3E:0x40], "little")
        if shentsize < 64 or shnum == 0 or shstrndx >= shnum:
            return None
        handle.seek(shoff + shstrndx * shentsize)
        strings_header = handle.read(shentsize)
        strings_off = int.from_bytes(strings_header[0x18:0x20], "little")
        strings_size = int.from_bytes(strings_header[0x20:0x28], "little")
        handle.seek(strings_off)
        names = handle.read(strings_size)
        for index in range(shnum):
            handle.seek(shoff + index * shentsize)
            entry = handle.read(shentsize)
            name_off = int.from_bytes(entry[0:4], "little")
            end = names.find(b"\0", name_off)
            name = names[name_off:end if end != -1 else None]
            if name == wanted.encode("utf-8"):
                offset = int.from_bytes(entry[0x18:0x20], "little")
                size = int.from_bytes(entry[0x20:0x28], "little")
                handle.seek(offset)
                return handle.read(size)
    return None


def _elf64_sections(image: Path) -> list[tuple[bytes, int, int, int, int]] | None:
    """Return (name, type, offset, size, link) for every section of an ELF64 little-endian file."""
    with image.open("rb") as handle:
        header = handle.read(64)
        if len(header) < 64 or header[:4] != b"\x7fELF" or header[4] != 2 or header[5] != 1:
            return None
        shoff = int.from_bytes(header[0x28:0x30], "little")
        shentsize = int.from_bytes(header[0x3A:0x3C], "little")
        shnum = int.from_bytes(header[0x3C:0x3E], "little")
        shstrndx = int.from_bytes(header[0x3E:0x40], "little")
        if shentsize < 64 or shnum == 0 or shstrndx >= shnum:
            return None
        raw = []
        for index in range(shnum):
            handle.seek(shoff + index * shentsize)
            entry = handle.read(shentsize)
            if len(entry) < 64:
                return None
            raw.append(entry)
        strings_header = raw[shstrndx]
        strings_off = int.from_bytes(strings_header[0x18:0x20], "little")
        strings_size = int.from_bytes(strings_header[0x20:0x28], "little")
        handle.seek(strings_off)
        names = handle.read(strings_size)
        sections = []
        for entry in raw:
            name_off = int.from_bytes(entry[0:4], "little")
            end = names.find(b"\0", name_off)
            name = names[name_off:end if end != -1 else None]
            sections.append((
                name,
                int.from_bytes(entry[4:8], "little"),
                int.from_bytes(entry[0x18:0x20], "little"),
                int.from_bytes(entry[0x20:0x28], "little"),
                int.from_bytes(entry[0x28:0x2C], "little"),
            ))
        return sections


def elf_required_glibc_versions(image: Path) -> list[str]:
    """Return the GLIBC_* version names in an ELF's .gnu.version_r section, sorted."""
    sections = _elf64_sections(image)
    if sections is None:
        return []
    verneed = next((s for s in sections if s[0] == b".gnu.version_r"), None)
    if verneed is None or verneed[4] >= len(sections):
        return []
    strings_section = sections[verneed[4]]
    with image.open("rb") as handle:
        handle.seek(verneed[2])
        data = handle.read(verneed[3])
        handle.seek(strings_section[2])
        strings = handle.read(strings_section[3])
    def string_at(offset: int) -> str:
        end = strings.find(b"\0", offset)
        return strings[offset:end if end != -1 else len(strings)].decode("utf-8", "replace")
    found: set[str] = set()
    offset = 0
    while offset + 16 <= len(data):
        count = int.from_bytes(data[offset + 2:offset + 4], "little")
        aux = int.from_bytes(data[offset + 8:offset + 12], "little")
        next_need = int.from_bytes(data[offset + 12:offset + 16], "little")
        aux_offset = offset + aux
        for _ in range(count):
            if aux_offset + 16 > len(data):
                break
            name_offset = int.from_bytes(data[aux_offset + 8:aux_offset + 12], "little")
            next_aux = int.from_bytes(data[aux_offset + 12:aux_offset + 16], "little")
            name = string_at(name_offset)
            if name.startswith("GLIBC_"):
                found.add(name)
            if next_aux == 0:
                break
            aux_offset += next_aux
        if next_need == 0:
            break
        offset += next_need
    return sorted(found)


def glibc_version_tuple(name: str) -> tuple[int, ...] | None:
    if not name.startswith("GLIBC_"):
        return None
    try:
        return tuple(int(part) for part in name[len("GLIBC_"):].split("."))
    except ValueError:
        return None


def _glibc_newer_than(versions: list[str], baseline: tuple[int, ...]) -> list[str]:
    too_new = []
    for name in versions:
        if name.startswith("GLIBC_ABI_"):
            too_new.append(name)
            continue
        version = glibc_version_tuple(name)
        if version is not None and version > baseline:
            too_new.append(name)
    return too_new


def verify_glibc_baseline(launcher: Path, baseline: tuple[int, ...] = GLIBC_BASELINE) -> list[str]:
    """Refuse a launcher whose .gnu.version_r needs glibc newer than the documented baseline."""
    versions = elf_required_glibc_versions(launcher)
    too_new = _glibc_newer_than(versions, baseline)
    if too_new:
        want = ".".join(str(part) for part in baseline)
        fail(
            f"{launcher.name} requires glibc symbols newer than {want}: {', '.join(too_new)}. "
            "Rebuild the launcher against the Debian bullseye glibc 2.31 sysroot with clang and lld "
            "before packing the AppImage."
        )
    return versions


def verify_bundled_library_glibc(library: Path, baseline: tuple[int, ...] = GLIBC_BASELINE) -> list[str]:
    """Refuse a bundled runtime library whose .gnu.version_r needs glibc newer than the documented baseline.

    A library built on the packaging host (glibc 2.39 or newer) loads there but not on the Ubuntu 22.04
    baseline, so the AppImage would silently depend on the developer's distribution for its AV1 decoder.
    """
    versions = elf_required_glibc_versions(library)
    too_new = _glibc_newer_than(versions, baseline)
    if too_new:
        want = ".".join(str(part) for part in baseline)
        fail(
            f"the bundled runtime library {library.name} requires glibc symbols newer than {want}: "
            f"{', '.join(too_new)}. Build it against an older glibc (for {DAV1D_SONAME}, Ubuntu 22.04) "
            "before packing the AppImage."
        )
    return versions


def verify_update_information(image: Path, expected: str) -> None:
    data = elf_section(image, ".upd_info")
    actual = (data.split(b"\0", 1)[0].decode("utf-8", "replace") if data is not None else "")
    if actual != expected:
        fail(f"{image.name} carries update information {actual!r}, not {expected!r}")


def verify_zsync(image: Path, zsync: Path) -> None:
    if zsync is None or not zsync.is_file():
        fail(f"the zsync file for {image.name} is missing")
    header = zsync.read_bytes().split(b"\n\n", 1)[0].decode("utf-8", "replace").splitlines()
    fields = {}
    for line in header[1:]:
        key, separator, value = line.partition(": ")
        if separator:
            fields[key] = value
    if fields.get("Filename") != image.name:
        fail(f"{zsync.name} names {fields.get('Filename')!r}, not {image.name!r}")
    if fields.get("URL") not in (None, image.name):
        fail(f"{zsync.name} points at {fields.get('URL')!r}, not {image.name!r}")
    size = image.stat().st_size
    if fields.get("Length") != str(size):
        fail(f"{zsync.name} records length {fields.get('Length')!r}, not {size}")
    digest = hashlib.sha1()
    with image.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    if fields.get("SHA-1", "").lower() != digest.hexdigest():
        fail(f"{zsync.name} SHA-1 does not match {image.name}")


def verify_appimage(
    image: Path,
    version: str,
    expected_recomplauncher: Path | None = None,
    expected_libraries: dict[str, str] | None = None,
) -> dict:
    """Extract the AppImage with its own runtime and run `AppRun --version` from another folder."""
    with tempfile.TemporaryDirectory(prefix="ew-appimage-verify-") as tmp:
        tmp_path = Path(tmp)
        done = subprocess.run(
            [str(image), "--appimage-extract"], cwd=tmp_path, text=True, capture_output=True, check=False
        )
        if done.returncode != 0:
            fail(f"the AppImage did not extract: {(done.stderr or done.stdout)[-1500:]}")
        extracted = tmp_path / "squashfs-root"
        engine_rel = find_engine_rel(extracted)
        if engine_rel is None:
            fail(
                "the extracted AppImage has no native WeaveCore engine at "
                "engine/weavecore/game-build/weavecore/build/release/weavecore"
            )
        required = [
            "AppRun",
            "recomplauncher.json",
            "usr/bin/emblemweave",
            "emblemweave.png",
            ".DirIcon",
            "emblemweave.desktop",
            "usr/lib",
            engine_rel,
        ]
        missing = [rel for rel in required if not (extracted / rel).exists()]
        if missing:
            fail(f"the extracted AppImage is missing: {', '.join(missing)}")
        for name, digest in (expected_libraries or {}).items():
            library = extracted / "usr" / "lib" / name
            if not library.is_file():
                fail(f"the extracted AppImage is missing its bundled library {name}")
            if sha256_file(library) != digest:
                fail(f"the extracted AppImage bundled library {name} does not match the manifest")
            soname = linux_elf.elf64_soname(library)
            if soname != name:
                fail(f"the extracted AppImage bundled library {name} has DT_SONAME {soname!r}, not {name!r}")
        dav1d_bundled = extracted / "usr" / "lib" / DAV1D_SONAME
        if not dav1d_bundled.is_file():
            fail(f"the extracted AppImage is missing its bundled AV1 decoder usr/lib/{DAV1D_SONAME}")
        bundled_soname = linux_elf.elf64_soname(dav1d_bundled)
        if bundled_soname != DAV1D_SONAME:
            fail(
                f"the extracted AppImage library usr/lib/{DAV1D_SONAME} has DT_SONAME {bundled_soname!r}, "
                f"not {DAV1D_SONAME!r}"
            )
        extracted_engine = extracted / engine_rel
        engine_needed = linux_elf.elf64_needed(extracted_engine)
        if engine_needed is None:
            fail(f"the extracted AppImage engine {engine_rel} is not a readable x86-64 ELF")
        if DAV1D_SONAME not in engine_needed:
            fail(f"the extracted AppImage engine {engine_rel} does not link {DAV1D_SONAME}")
        if not os.access(extracted / "AppRun", os.X_OK):
            fail("the extracted AppRun is not executable")
        if not os.access(extracted / "usr/bin/emblemweave", os.X_OK):
            fail("the extracted launcher is not executable")
        if expected_recomplauncher is not None and (extracted / "recomplauncher.json").read_bytes() != expected_recomplauncher.read_bytes():
            fail("the embedded recomplauncher.json differs from the release's recomplauncher.json")
        try:
            check_recomplauncher.check_directory(extracted, "linux-appimage", expected_program="AppRun")
        except check_recomplauncher.ManifestError as error:
            fail(f"the extracted AppImage failed RecompLauncher validation: {error}")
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
        # Resolve the extracted engine's dynamic dependencies with the library path AppRun sets, from an unrelated
        # folder: the loader must pick the bundled usr/lib/libdav1d.so.7 (not a host copy) and find every library.
        ld_env = env.copy()
        ld_env["LD_LIBRARY_PATH"] = str(moved / "usr" / "lib")
        done = subprocess.run(
            ["ldd", str(moved / engine_rel)], cwd=other, env=ld_env, text=True, capture_output=True, check=False
        )
        if done.returncode != 0:
            fail(f"ldd failed on the extracted AppImage engine: {(done.stderr or done.stdout)[-1500:]}")
        resolved: dict[str, str] = {}
        for line in done.stdout.splitlines():
            name, separator, rest = line.strip().partition(" => ")
            if separator:
                resolved[name] = rest.split(" (0x", 1)[0].strip()
        unresolved = sorted(name for name, where in resolved.items() if where == "not found")
        if unresolved or "not found" in done.stdout:
            fail(
                "the extracted AppImage engine has unresolved shared libraries: "
                + (", ".join(unresolved) or "see ldd output")
            )
        dav1d_loaded = resolved.get(DAV1D_SONAME)
        if dav1d_loaded is None:
            fail(f"ldd on the extracted AppImage engine did not report {DAV1D_SONAME}")
        bundled_after_move = (moved / "usr" / "lib" / DAV1D_SONAME).resolve()
        try:
            resolves_to_bundled = Path(dav1d_loaded).resolve() == bundled_after_move
        except OSError:
            resolves_to_bundled = False
        if not resolves_to_bundled:
            fail(
                f"the extracted AppImage engine resolves {DAV1D_SONAME} to {dav1d_loaded!r}, not its bundled "
                f"usr/lib/{DAV1D_SONAME}"
            )
    return {
        "extracted_runs": True,
        "version": version,
        "appimage_unset": True,
        "moved_folder_runs": True,
        "bundled_dav1d": DAV1D_SONAME,
        "dav1d_resolves_to_bundled": True,
        "engine_libraries_resolved": True,
    }


def update_manifest(
    manifest_path: Path,
    info: dict,
    image: Path,
    update_information: str = "",
    zsync: Path | None = None,
) -> None:
    doc = json.loads(manifest_path.read_text(encoding="utf-8"))
    appimage = {
        "name": image.name,
        "sha256": sha256_file(image),
        "size": image.stat().st_size,
        "recomplauncher": "recomplauncher.json",
        "bundled_libraries": info.get("bundled_libraries", {}),
    }
    if update_information:
        appimage["update_information"] = update_information
    if zsync is not None:
        appimage["zsync"] = {
            "name": zsync.name,
            "sha256": sha256_file(zsync),
            "size": zsync.stat().st_size,
        }
    doc["appimage"] = appimage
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
        help="folder of soname-named runtime libraries (libxkbcommon, libxkbcommon-x11, their "
        "libxcb/libXau/libXdmcp/libbsd/libmd dependencies, and libdav1d.so.7) built for the oldest "
        "target glibc; bundles them",
    )
    parser.add_argument("--no-verify", action="store_true", help="skip the extraction and unpacked-run check")
    parser.add_argument(
        "--update-information",
        default=UPDATE_INFORMATION,
        help="AppImageUpdate update information embedded with -u (default: %(default)s); pass an empty string to omit it",
    )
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
    zsync = run_appimagetool(
        tool, runtime, appdir, image, out_dir / "appimagetool.log", args.update_information
    )
    if image.stat().st_size < 1_000_000:
        fail(f"the generated AppImage {image} is unexpectedly small ({image.stat().st_size} bytes)")
    if args.update_information:
        verify_update_information(image, args.update_information)
        verify_zsync(image, zsync)
    digest = sha256_file(image)
    print(f"package_appimage: {image}")
    print(f"package_appimage: sha256 {digest}")
    if args.update_information:
        print(f"package_appimage: update information {args.update_information}")
        print(f"package_appimage: zsync {zsync}")

    # The AppDir's own validated manifest is the source for the embedded copy and the
    # release-top fallback, not a fresh read of the source tree that could drift.
    release_json = appdir / "recomplauncher.json"
    if args.manifest is not None:
        update_manifest(args.manifest, info, image, args.update_information, zsync)

    if not args.no_verify:
        result = verify_appimage(
            image,
            args.version,
            release_json,
            expected_libraries=info.get("bundled_libraries", {}),
        )
        print(f"package_appimage: unpacked execution verified: {json.dumps(result)}")

    # Leave the release-top recomplauncher.json beside the assets for RecompLauncher's fallback lookup.
    shutil.copyfile(release_json, out_dir / "recomplauncher.json")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
