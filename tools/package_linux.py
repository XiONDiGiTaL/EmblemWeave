#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Stage and pack the Linux launcher, with the native Linux engine or the Windows engine through Proton.

The default mode packs the native Linux launcher with a prebuilt Windows engine:

  * the native Linux `EmblemWeave` launcher,
  * a prebuilt Windows `weavecore.exe` and the files beside it,
  * the shader/pipeline caches produced by the Windows build,
  * the Linux Steam integration that ships inside the launcher,
  * the game data the player supplies.

`--native` packs the native Linux engine instead: an x86-64 ELF `weavecore` at the
same path, started by the launcher directly, with no Proton, umu or Wine in the
picture. That mode writes `EmblemWeave-v<version>-linux-x64.tar.gz` and carries
no compatibility-runner text.

The archive uses POSIX paths, keeps the launcher executable, writes no drive
letters, and is checked by `tools/verify_archive.py` before the command reports
success. In `--native` mode this script produces the backup tarball; the default
mode produces the Proton launcher archive. The official Linux AppImage is built
from a staged folder with `tools/package_appimage.py` on a Linux host. The
AppImage is the official Linux x86-64 distribution format; the native tarball is
the backup format.

  python tools/package_linux.py \
      --version 0.1.42 \
      --launcher target/x86_64-unknown-linux-gnu/release/EmblemWeave \
      --engine engine/weavecore \
      --out-dir target/pkg-linux

  python tools/package_linux.py --native \
      --version 0.1.47 \
      --launcher target/x86_64-unknown-linux-gnu/release/EmblemWeave \
      --engine engine/weavecore \
      --out-dir target/pkg-linux

The engine checkout is `engine/weavecore`. The staged archive always uses
`engine/weavecore`; a legacy `engine/fefw-recomp` checkout is refused.

A native package can carry the Python wheels the first build installs, so
`Build the game` works with no network:

  python3 -m pip wheel -r engine/weavecore/recomp/requirements-player.txt -w wheels
  python tools/package_linux.py --native --lifter-wheels wheels ...

`--engine` is the WeaveCore checkout that holds
`game-build/weavecore/build/release/weavecore.exe`; in default mode that is normally copied
from a Windows machine (or a future Windows CI build artifact). With `--native`
it holds the built native `weavecore` from `build_game.sh fortunesweave`. Without `--engine`
the archive is a launcher-only package: it carries the Linux launcher and says
in its README that the engine has to be built separately (on Windows in the
default mode, or with `build_game.sh fortunesweave` in `--native` mode), because the
public CI runner cannot build the engine. That package is a CI and
package-verification artifact, not a complete game package and not the official
Linux release. It carries no `recomplauncher.json`, so RecompLauncher cannot
treat an archive that cannot run as an installable backup.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

try:
    from tools import check_recomplauncher, linux_elf
except ImportError:  # run as `python3 tools/package_linux.py`
    import check_recomplauncher
    import linux_elf

ROOT = Path(__file__).resolve().parent.parent
VERIFY = ROOT / "tools" / "verify_archive.py"
# Releases stage only the WeaveCore engine under engine/weavecore.
STAGED_ENGINE_DIR = "weavecore"
ENGINE_BUILD_DIRS = ("weavecore",)
SITE_NAMES = ("weavecore.sites",)


def engine_exe_names(native: bool) -> tuple[str, ...]:
    return ("weavecore",) if native else ("weavecore.exe",)


def find_engine_binary(engine: Path, native: bool) -> Path | None:
    for build in ENGINE_BUILD_DIRS:
        release = engine / "game-build" / build / "build" / "release"
        for name in engine_exe_names(native):
            candidate = release / name
            if candidate.is_file():
                return candidate
    return None


def find_site_file(release: Path) -> Path | None:
    for name in SITE_NAMES:
        candidate = release / name
        if candidate.is_file():
            return candidate
    return None

README = """EmblemWeave {version} for Linux and Steam Deck (Windows engine through Proton)
==============================================================================

This is the native Linux launcher with the Windows engine started through
Proton (preferred), umu-run or Wine. The AppImage is the official Linux x86-64
distribution format; this Proton archive is an alternate package for an existing
Windows engine workflow.
{engine_note}
Requirements
------------
* x86-64 Linux with a Vulkan 1.3 driver (Mesa RADV, NVIDIA or Intel).
* Steam with Proton Experimental installed, or umu-launcher, or Wine.
* Your own extracted game data: an ExeFS folder, a RomFS folder and control.nacp.

First run
---------
1. Extract this archive anywhere you can write (for example ~/EmblemWeave).
2. Run ./EmblemWeave.
3. The launcher installs its own icon and menu entry for this user on first
   run, so the application menu, the taskbar and the switcher show the
   EmblemWeave icon. To do it without opening the window, run
   python3 tools/install_linux_desktop.py --exec ./EmblemWeave
4. Game Setup -> choose the folder holding exefs, romfs and control.nacp.
5. Press Play. The launcher writes the run configuration with Z: paths and
   starts weavecore.exe through the detected compatibility runner.

Add to Steam
------------
On Overview press "Add to Steam". Quit Steam first if asked: Steam keeps
shortcuts.vdf in memory and would overwrite the change. The shortcut starts
weavecore.exe with Proton, so it works in Desktop Mode and Game Mode.

If Steam asks for a compatibility tool, choose the same Proton the launcher
found. The launcher sets STEAM_COMPAT_DATA_PATH to
~/.local/share/EmblemWeave/proton, so the shortcut can use a different prefix;
saves still live in ~/.config/EmblemWeave/save and are written into the run
configuration before every launch.

Diagnostics
-----------
The launcher keeps its data in {{data}}: RECOMPLAUNCHER_DATA when RecompLauncher
starts it, data/ beside the launcher in portable mode (a fresh extracted copy
switches to it on first run), or ~/.config/EmblemWeave otherwise. There you
find play/weavecore.log (engine log), play/emblemweave.ini (generated run configuration)
and logs/dependencies.log (dependency downloads, commands and errors).
* EMBLEMWEAVE_LINUX_RUNNER overrides the runner, for example:
    EMBLEMWEAVE_LINUX_RUNNER='"/path/Proton - Experimental/proton" waitforexitandrun' ./EmblemWeave

Limitations
-----------
This archive runs the Windows engine through Proton, umu-run or Wine; it does
not build the native Linux engine. The official Linux x86-64 format is the
AppImage, which uses the native Linux engine and needs no compatibility runner.
An archive without the Windows engine needs a Windows build copied into place.
A working Linux desktop run does not by itself verify Steam Deck hardware.

See docs/LINUX.md and docs/LINUX_PORT_STATUS.md in the source repository for the
Linux support status and evidence.
"""


NATIVE_README = """EmblemWeave {version} for Linux (native engine, tarball backup)
===============================================================

This tarball is the backup distribution format for the official Linux x86-64
AppImage. It carries the same application as the AppImage: the native Linux
launcher, the native Linux engine it starts directly, the shader translator and
tools, the native engine sources needed for an in-place rebuild, and the offline
Python wheels. The engine is an x86-64 ELF executable at
engine/weavecore/game-build/weavecore/build/release/weavecore and the launcher spawns it
with a generated emblemweave.ini.
{engine_note}
Requirements
------------
* x86-64 Linux with glibc 2.35 or newer (Ubuntu 22.04 and later) and a Vulkan 1.3 driver
  (Mesa RADV, Intel ANV or NVIDIA). SDL3 is linked into the engine.
* The system `libdav1d.so.7` runtime library (dav1d 1.x; for example `dav1d` on
  Arch or `libdav1d7` on newer Debian/Ubuntu) for AV1 movie decoding. Ubuntu
  22.04's `libdav1d5` is too old and does not satisfy the engine; use the AppImage
  (which bundles `libdav1d.so.7`), or install dav1d 1.x. The engine does not start
  without it, and a build without dav1d crashes in Fortune's Weave's Obelisk
  Chamber when its movie cannot open (#177).
* Python 3.10 or newer and `curl` for downloads. The launcher's Requirements page
  creates its own Python package environment when needed and can install missing
  required tools, including spirv-tools and curl, through your user account or
  desktop authorization prompt. You do not need to open a terminal.
* Your own extracted game data: an ExeFS folder, a RomFS folder and control.nacp.
  The ExeFS `main` must be an uncompressed NSO. A ZBIC-compressed `main` (the
  retail file) is decoded once by the launcher's Decode step, and Play reports
  which file it needs until that copy is in place.

First run
---------
1. For the AppImage: make it executable (chmod +x) and run the .AppImage file.
   If FUSE is unavailable, use --appimage-extract-and-run, or run
   --appimage-extract and start AppRun from the unpacked folder; AppRun works
   after the folder is moved or started through a symlink. The AppImage is the
   official Linux package; this tarball is the backup format.
   For this tarball: extract it anywhere you can write (for example ~/EmblemWeave)
   and run ./EmblemWeave.
2. The first window launch installs the menu entry and icons for this user.
   A mounted AppImage's entry launches the AppImage file itself; an unpacked
   AppImage folder's entry launches its AppRun.
3. Open Requirements. Press "Install All Required" for anything missing. Every
   download and install runs inside the launcher with progress, verification,
   rollback and a log; no terminal window opens. Launcher-managed tools are
   installed for this user and need no password. A system package, when one is
   genuinely needed, uses your desktop's authorization prompt.
4. Game Setup -> choose the folder holding exefs, romfs and control.nacp.
5. Press Play. The launcher writes emblemweave.ini with plain Linux paths and starts
   the native engine.

Diagnostics
-----------
The launcher keeps its data in {{data}}: RECOMPLAUNCHER_DATA when RecompLauncher
starts it, data/ beside the launcher for a portable tarball copy (a fresh
extracted copy switches to it on first run), or the per-user profile
(~/.config/EmblemWeave, or $XDG_CONFIG_HOME/EmblemWeave) otherwise. A mounted
AppImage and an unpacked AppImage folder always use the per-user profile and
never write portable files inside the package. There you find:
* play/weavecore.log is the engine log.
* logs/dependencies.log records dependency downloads, commands, verification
  results and errors.
* play/emblemweave.ini is the generated run configuration.

Limitations
-----------
The engine is a build from the archive's own sources; it is not an emulator and
ships no game data. Windows code mods (DLLs) do not load in the native engine.
A working Linux desktop run does not by itself verify Steam Deck hardware.

See docs/LINUX.md and docs/LINUX_PORT_STATUS.md for the Linux support status and
release verification state.
"""


def fail(message: str):
    print(f"package_linux: {message}", file=sys.stderr)
    raise SystemExit(1)



def head_bytes(path: Path, n: int) -> bytes:
    """The first n bytes, without reading a 200 MB engine into memory."""
    with path.open("rb") as handle:
        return handle.read(n)


def load_trinity_bundle(asset_dir: Path) -> dict:
    """Read and verify the bundled native Linux Trinity Core payload.

    The archive must carry a real 64-bit x86-64 ELF shared object with the
    version/ABI marker and interface exports, never a renamed Windows DLL.
    """
    plugin_path = asset_dir / "plugin.json"
    emblemweave_path = asset_dir / "emblemweave.json"
    binary_path = asset_dir / "libTrinity.so"
    for path in (plugin_path, emblemweave_path, binary_path):
        if not path.is_file():
            fail(f"missing bundled Trinity file {path}")
    try:
        plugin = json.loads(plugin_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        fail(f"bundled Trinity plugin.json is not readable JSON: {exc}")
    if str(plugin.get("id", "")).lower() != "org.xion.trinity.core":
        fail("bundled Trinity plugin.json does not name org.xion.trinity.core")
    version = str(plugin.get("version", ""))
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        fail(f"bundled Trinity version {version!r} is not a release version")
    abi = plugin.get("abi") if isinstance(plugin.get("abi"), dict) else {}
    abi_min = int(abi.get("min", 0))
    abi_max = int(abi.get("max", 0))
    if abi_min <= 0 or abi_max < abi_min:
        fail("bundled Trinity plugin.json has an invalid NXP ABI range")
    data = binary_path.read_bytes()
    if data[:2] == b"MZ":
        fail("bundled Linux Trinity payload is a Windows DLL, not libTrinity.so")
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        fail("bundled libTrinity.so is not a 64-bit little-endian ELF file")
    if int.from_bytes(data[16:18], "little") != 3:
        fail("bundled libTrinity.so is not an ELF shared object")
    if int.from_bytes(data[18:20], "little") != 62:
        fail("bundled libTrinity.so is not x86-64")
    for symbol in (b"trinity_get_interface", b"trinity_version_string",
                   b"trinity_abi_version", b"trinity_version_info"):
        if symbol not in data:
            fail(f"bundled libTrinity.so does not carry {symbol.decode()}")
    marker = f"TRINITY_CORE:version={version};abi={abi_min};".encode("ascii")
    if marker not in data:
        fail(f"bundled libTrinity.so does not carry its version marker {marker.decode()}")
    return {
        "version": version,
        "abi_min": abi_min,
        "abi_max": abi_max,
        "binary": binary_path,
        "plugin": plugin_path,
        "emblemweave": emblemweave_path,
        "sha256": hashlib.sha256(data).hexdigest(),
    }


# The paths whose change moves the launcher. A commit that touches any of them
# makes a launcher built before it out of date.
LAUNCHER_SOURCES = (
    "apps/emblemweave",
    "crates/weave-core",
    "Cargo.toml",
    "Cargo.lock",
    "assets/compat",
    "assets/trinity",
)
# The stamp `build.rs` writes into the binary: one contiguous string, so the
# packager can read it without running the launcher.
STAMP_PATTERN = re.compile(rb"ew-build-commit:([0-9a-f]{40})")


def launcher_build_commit(launcher: Path) -> str | None:
    """The commit the launcher carries, or None when it carries none."""
    found = STAMP_PATTERN.search(launcher.read_bytes())
    return found.group(1).decode("ascii") if found else None


def git_output(repo: Path, *args: str) -> str | None:
    """What a git command prints, or None when it fails or git is not installed."""
    try:
        done = subprocess.run(
            ["git", *args], cwd=str(repo), text=True, capture_output=True, check=False
        )
    except OSError:
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def dirty_launcher_sources(repo: Path) -> list[str]:
    """Paths under the launcher's sources that differ from the commit, tracked or not."""
    try:
        done = subprocess.run(
            ["git", "status", "--porcelain", "--", *LAUNCHER_SOURCES],
            cwd=str(repo),
            text=True,
            capture_output=True,
            check=False,
        )
    except OSError:
        return []
    if done.returncode != 0:
        return []
    paths = []
    for line in done.stdout.splitlines():
        # "XY path": two status columns, one space, then the path. The raw lines are
        # used because stripping the output would eat a dirty file's leading space.
        path = line[3:].strip() if len(line) > 3 else ""
        if path:
            paths.append(path)
    return paths


def launcher_stamp_problem(launcher: Path, archive_commit: str | None, repo: Path) -> str | None:
    """Why this launcher must not go into an archive stamped with `archive_commit`.

    A release is stamped with the commit it was built from, and the launcher carries
    the commit it was built from. When the launcher predates commits that changed the
    launcher's own sources, the archive ships older behavior than its source says:
    0.1.47 shipped a launcher without the native-engine fallback while the code had
    it. Returns None when the launcher is as new as the stamp.
    """
    stamp = launcher_build_commit(launcher)
    rebuild = "Rebuild it with `cargo build -p emblemweave --release --target x86_64-unknown-linux-gnu`."
    if stamp is None:
        return f"{launcher} does not carry its build commit, so it cannot be checked against the source. {rebuild}"
    if archive_commit is None:
        return (
            f"{launcher} was built from {stamp}, but this folder is not a git checkout, so the "
            "archive cannot be compared with the commit it is stamped with. Run the packager "
            "from the repository, or pass --commit."
        )
    short = archive_commit[:12]
    if git_output(repo, "cat-file", "-e", f"{stamp}^{{commit}}") is None:
        return (
            f"{launcher} was built from {stamp}, which this checkout does not have. {rebuild}"
        )
    if git_output(repo, "merge-base", "--is-ancestor", stamp, archive_commit) is None:
        return (
            f"{launcher} was built from {stamp}, which is not in the history of the commit the archive "
            f"is stamped with ({short}). {rebuild} from that commit."
        )
    # A commit match is not enough: an edit that is not committed yet is not in the
    # stamp either, so the archive would carry behavior the commit does not have.
    dirty = dirty_launcher_sources(repo)
    if dirty:
        shown = ", ".join(dirty[:5])
        if len(dirty) > 5:
            shown += f", and {len(dirty) - 5} more"
        return (
            f"the working tree has uncommitted changes to the launcher's own sources: {shown}. "
            f"The archive is stamped with {short}, so a launcher built before them would ship behavior "
            "that commit does not have. Commit or stash them, then rebuild the launcher."
        )
    newer = git_output(
        repo, "rev-list", "--abbrev-commit", f"{stamp}..{archive_commit}", "--", *LAUNCHER_SOURCES
    )
    if newer:
        commits = newer.splitlines()
        shown = ", ".join(commits[:5])
        if len(commits) > 5:
            shown += f", and {len(commits) - 5} more"
        return (
            f"{launcher} was built from {stamp}, before {len(commits)} commit(s) that changed the "
            f"launcher itself: {shown}. The archive is stamped with {short}, so it would ship an older "
            f"launcher than its source. {rebuild}"
        )
    return None


class Stager:
    """Copy files into the staging tree and remember each explicit mode."""

    def __init__(self) -> None:
        self.modes: dict[str, int] = {}

    def file(self, src: Path, dst: Path, mode: int | None = None) -> None:
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)
        if mode is not None:
            dst.chmod(mode)
            self.modes[dst.resolve().as_posix()] = mode

    def tree(self, src: Path, dst: Path, skip=None) -> None:
        if not src.is_dir():
            return
        for item in sorted(src.rglob("*")):
            if item.is_dir():
                continue
            rel = item.relative_to(src)
            if skip is not None and skip(rel):
                continue
            self.file(item, dst / rel)


def is_local_only(rel: Path) -> bool:
    """Engine work notes that live in the checkout but are not release material."""
    return "local-only" in rel.parts


def pack(stage: Path, version: str, out: Path, staged_modes: dict[str, int]) -> None:
    """Write a deterministic tar.gz with POSIX names and preserved executable bits."""
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH", "1704067200"))
    top = f"EmblemWeave-v{version}-linux-x64"
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as tar:
        entries = [stage] + sorted(stage.rglob("*"))
        for path in entries:
            rel = path.relative_to(stage).as_posix()
            name = top if rel == "." else f"{top}/{rel}"
            info = tar.gettarinfo(str(path), arcname=name)
            info.uid = info.gid = 0
            info.uname = info.gname = "root"
            info.mtime = epoch
            # The archive's modes must not depend on the filesystem that built
            # it: a Windows NTFS copy reports 0o666, and the launcher then
            # extracts without its executable bit. Stager records each
            # explicit mode; other files are plain 0o644.
            if info.isdir():
                info.mode = 0o755
                tar.addfile(info)
            elif info.isfile():
                info.mode = staged_modes.get(path.resolve().as_posix(), 0o644)
                with path.open("rb") as handle:
                    tar.addfile(info, handle)
    with out.open("wb") as handle:
        with gzip.GzipFile(fileobj=handle, mode="wb", mtime=epoch) as gz:
            gz.write(raw.getvalue())


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--launcher", required=True, type=Path, help="native Linux EmblemWeave ELF")
    parser.add_argument(
        "--engine",
        type=Path,
        help="WeaveCore engine checkout with a built weavecore.exe (or a built weavecore with --native); "
        "without it the archive is launcher-only and says so",
    )
    parser.add_argument(
        "--native",
        action="store_true",
        help="pack the native Linux engine (ELF weavecore, no Proton/umu/Wine) instead of the Windows engine",
    )
    parser.add_argument("--out-dir", type=Path, default=Path("target/pkg-linux"))
    parser.add_argument(
        "--sums",
        type=Path,
        help="write a SHA256SUMS file for the archive here (the release workflow sums all assets at the end instead)",
    )
    parser.add_argument("--translator", type=Path, help="optional tools/shaders/prebuilt/win-x64 folder")
    parser.add_argument(
        "--include-caches",
        action="store_true",
        help="ship work/shaders/spirv and work/bc7_cache (hundreds of MB; the runtime can rebuild them)",
    )
    parser.add_argument(
        "--lifter-wheels",
        type=Path,
        help="folder of Python wheels (python3 -m pip wheel -r recomp/requirements-player.txt -w DIR) "
        "to ship inside the native package, so the first build installs them with no network; needs --native",
    )
    parser.add_argument("--stage-only", action="store_true")
    parser.add_argument(
        "--commit",
        help="the commit this archive is stamped with (default: HEAD of this checkout)",
    )
    parser.add_argument(
        "--manifest",
        type=Path,
        help="write the release manifest that names this archive here "
        "(default: <out-dir>/release-manifest-linux.json)",
    )
    parser.add_argument(
        "--source-tree",
        type=Path,
        help="checkout whose history and working tree the launcher is checked against (default: the repository holding this script)",
    )
    args = parser.parse_args(argv)

    launcher = args.launcher.resolve()
    engine = args.engine.resolve() if args.engine else None
    if (
        engine is not None
        and (engine / "game-build" / "fefw").is_dir()
        and not (engine / "game-build" / "weavecore").is_dir()
    ):
        fail("legacy engine/fefw-recomp checkouts are refused; package engine/weavecore instead")
    exe_name = "weavecore" if args.native else "weavecore.exe"
    site_name = "weavecore.sites"
    expected_exe = engine / "game-build" / "weavecore" / "build" / "release" / exe_name if engine else None
    exe = (find_engine_binary(engine, args.native) or expected_exe) if engine else None
    if not launcher.is_file():
        fail(f"the Linux launcher was not found at {launcher}; build it with `cargo build -p emblemweave --release --target x86_64-unknown-linux-gnu`")
    if exe is not None and not exe.is_file():
        if args.native:
            fail(
                f"no native Linux engine at {exe}. Build it with "
                "engine/weavecore/recomp/scripts/build_game.sh fortunesweave, or omit --engine for a launcher-only package"
            )
        fail(f"no built engine at {exe}. Build the game on Windows and copy the engine checkout, or omit --engine for a launcher-only package")
    if head_bytes(launcher, 4) != b"\x7fELF":
        fail(f"{launcher} is not an ELF executable; the launcher must be built for Linux")
    wheels = args.lifter_wheels.resolve() if args.lifter_wheels else None
    if wheels is not None:
        if not args.native:
            fail(
                "--lifter-wheels ships the Python packages the build installs, and only the --native "
                "package builds the game on the player's machine"
            )
        if engine is None:
            fail(
                "--lifter-wheels needs --engine: a launcher-only package builds nothing, so the "
                "wheels in it would never be installed"
            )
        if not wheels.is_dir():
            fail(
                f"the wheels folder {wheels} was not found; make it with "
                f"`python3 -m pip wheel -r engine/weavecore/recomp/requirements-player.txt -w {wheels}`"
            )
        if not any(wheels.glob("*.whl")):
            fail(
                f"{wheels} holds no .whl files, so it would not let the build install offline; "
                "make it with `python3 -m pip wheel -r engine/weavecore/recomp/requirements-player.txt -w "
                f"{wheels}`"
            )
    source = args.source_tree.resolve() if args.source_tree else ROOT
    archive_commit = args.commit or git_output(source, "rev-parse", "HEAD")
    if problem := launcher_stamp_problem(launcher, archive_commit, source):
        fail(problem)
    if args.native and engine is not None:
        for rel in (
            "tools/shaders/prebuilt/linux-x64/spirv_harness",
            "tools/shaders/scripts/setup_ryujinx.sh",
        ):
            if not (engine / rel).is_file():
                fail(f"native engine package requires {rel} under {engine}")
        # The engine reads its hook-site list from `<exe>.sites` next to the executable. Without it the
        # runtime logs that the sites behind its frame-rate fixes cannot be checked and code-mod site
        # checks stay off. A release folder can carry the file; a rebuild output often does not, so the
        # engine checkout's authoritative list under recomp/games/fortunesweave is the fallback.
        if not find_site_file(exe.parent) and not (
            engine / "recomp" / "games" / "fortunesweave" / "main.sites"
        ).is_file():
            fail(
                f"native engine package requires the hook-site list: put {site_name} next to "
                f"{exe_name} or keep recomp/games/fortunesweave/main.sites in the engine checkout"
            )
    if exe is not None:
        if args.native and head_bytes(exe, 4) != b"\x7fELF":
            fail(
                f"{exe} is not an ELF executable; --native packs the native Linux engine, "
                "not the Windows build (drop --native for the Proton package)"
            )
        if not args.native and head_bytes(exe, 2) != b"MZ":
            fail(f"{exe} is not a Windows PE image; --native packs the native Linux engine instead")
        if args.native:
            needed = linux_elf.elf64_needed(exe)
            if needed is None:
                fail(f"{exe} is not a readable x86-64 ELF64 executable; rebuild the native engine")
            if linux_elf.DAV1D_SONAME not in needed:
                found = [name for name in needed if name.startswith("libdav1d.so")]
                problem = (
                    f"needs {', '.join(found)}, not {linux_elf.DAV1D_SONAME}"
                    if found
                    else "does not link libdav1d"
                )
                fail(
                    f"{exe} {problem}; the native Linux package expects {linux_elf.DAV1D_SONAME} "
                    "(dav1d 1.x) for Fortune's Weave's Obelisk Chamber's AV1 movies (#177). Rebuild with "
                    "engine/weavecore/recomp/scripts/build_game.sh fortunesweave (NXRT_DAV1D=ON) "
                    "after installing a dav1d 1.x development package"
                )

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    stage = out_dir / f"EmblemWeave-v{args.version}-linux-x64"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)

    # Explicit modes given while staging travel to pack, so executable bits
    # survive an NTFS staging disk.
    stager = Stager()

    stager.file(launcher, stage / "EmblemWeave", 0o755)
    # The bundled native Linux Trinity Core: the same verified payload build.rs
    # embeds in the launcher. It is shipped under TrinityCore/ so the archive is
    # usable as a repair/external payload, and the launcher installs that exact
    # release into the profile's authoritative mods/TrinityCore folder on first run.
    trinity = load_trinity_bundle(ROOT / "assets" / "trinity")
    stager.file(
        trinity["binary"], stage / "TrinityCore" / "lib" / "libTrinity.so", 0o644
    )
    stager.file(trinity["plugin"], stage / "TrinityCore" / "plugin.json")
    stager.file(trinity["emblemweave"], stage / "TrinityCore" / "emblemweave.json")
    wheel_names: list[str] = []

    # The desktop identity: the hicolor icon set and the `.desktop` entry, plus the
    # installer that puts them in ~/.local/share with this folder's absolute path.
    # Without them a folder install shows a generic icon in the taskbar and the
    # window switcher, because the running window's app id matches no entry.
    icons = ROOT / "packaging" / "linux" / "icons"
    if not icons.is_dir():
        fail(f"{icons} is missing: run tools/make_linux_icons.py first")
    stager.tree(icons, stage / "share" / "icons")
    stager.file(
        ROOT / "packaging" / "linux" / "emblemweave.desktop",
        stage / "share" / "applications" / "emblemweave.desktop",
    )
    stager.file(
        ROOT / "tools" / "install_linux_desktop.py",
        stage / "tools" / "install_linux_desktop.py",
        0o755,
    )

    engine_note = (
        "The Windows engine is not in this archive. It cannot be compiled on\n"
        "Linux, so build it on a Windows machine with `Build the game`, then copy\n"
        "engine/weavecore/game-build/weavecore/build/release from that machine into\n"
        "the same path inside this folder. Until then Play reports that the game is\n"
        "not built. Releases that do carry the engine are named the same way and\n"
        "contain that folder already.\n"
    )

    if args.native:
        # The Windows note above belongs to the Proton package: always fills its
        # engine_note from the native engine the archive actually carries.
        engine_note = ""

    if engine is not None:
        engine_note = ""
        # The engine binary, the libraries beside it and the game's fonts. Build
        # directories, .lib/.pdb files and the player's own pipeline cache are
        # not release files. The native engine is one ELF file, but a build can
        # also drop shared objects beside it, so both kinds travel.
        release = exe.parent
        release_stage = (
            stage / "engine" / STAGED_ENGINE_DIR / "game-build" / "weavecore" / "build" / "release"
        )
        wanted_suffixes = (".so", ".json") if args.native else (".dll", ".json")
        for item in sorted(release.iterdir()):
            if not item.is_file():
                continue
            name = item.name.lower()
            keep = (
                item.name == exe.name
                or name in SITE_NAMES
                or name.startswith(exe.name.lower() + ".so")
                or item.suffix.lower() in wanted_suffixes
            )
            if keep:
                dest_name = item.name
                if item.name == exe.name:
                    dest_name = exe_name
                elif name in SITE_NAMES:
                    dest_name = site_name
                stager.file(
                    item,
                    release_stage / dest_name,
                    0o755 if dest_name == exe_name else None,
                )
        stager.tree(
            release / "fonts",
            release_stage / "fonts",
        )
        if args.native and not (release_stage / site_name).is_file():
            source_sites = engine / "recomp" / "games" / "fortunesweave" / "main.sites"
            if source_sites.is_file():
                stager.file(source_sites, release_stage / site_name, 0o644)

        if args.native:
            # A native package can build the game on the player's machine, so it carries what that build
            # reads: the lifter, the CMake project and the runtime it links. Build products, caches and
            # the developer's virtual environment are not release files. The launcher makes the Python
            # environment from recomp/requirements-player.txt on the first build, so a clean extraction
            # needs no setup step.
            def is_build_output(rel: Path) -> bool:
                if set(rel.parts) & {"build", "work", "CMakeFiles", "_deps", "__pycache__", ".venv", ".git"}:
                    return True
                # A checkout a developer worked in holds engine logs and test logs beside the sources.
                # They are not release files, and a package built from the working tree must not carry them.
                return rel.suffix.lower() in {".o", ".obj", ".a", ".lib", ".pdb", ".ilk", ".log"}

            for rel in ("runtime", "recomp", "game-build"):
                stager.tree(engine / rel, stage / "engine" / STAGED_ENGINE_DIR / rel, skip=is_build_output)

            if wheels is not None:
                # The wheels the first build installs. They are the packages
                # recomp/requirements-player.txt names, so a clean extraction
                # builds with no network. The launcher reads this folder when it
                # is present and asks the package index when it is not. Each
                # wheel is pinned in SHA256SUMS beside it so the launcher
                # verifies every bundled wheel before installing it.
                wheels_stage = stage / "engine" / STAGED_ENGINE_DIR / "wheels"
                stager.tree(wheels, wheels_stage)
                wheel_files = sorted(wheels_stage.glob("*.whl"))
                sums = "".join(
                    f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in wheel_files
                )
                (wheels_stage / "SHA256SUMS").write_text(sums, encoding="utf-8")
                wheel_names = [p.name for p in wheel_files]

            # The runtime's CMake compiles tools/tiling and reads the ASTC encoder source in tools/textures, so a
            # build from this folder needs both. The ISPC toolchain (601 MiB) and the encoder's test corpus are not
            # read, and are left out.
            def is_tool_extra(rel: Path) -> bool:
                if is_build_output(rel):
                    return True
                parts = rel.parts
                return (
                    parts[:2] == ("third_party", "ispc")
                    or rel.name.lower() == "ispc.exe"
                    or parts[:3] == ("third_party", "astc-encoder", "Test")
                    or parts[:3] == ("third_party", "astc-encoder", "Docs")
                )

            for rel in ("tiling", "textures"):
                stager.tree(
                    engine / "tools" / rel,
                    stage / "engine" / STAGED_ENGINE_DIR / "tools" / rel,
                    skip=is_tool_extra,
                )

        # Shader caches are optional: a full Windows build's spirv folder can be
        # well over a gigabyte, and the runtime rebuilds what it needs. ReShade
        # presets are small and are part of the launcher's Graphics page.
        if args.include_caches:
            for rel in ("work/shaders/spirv", "work/bc7_cache"):
                stager.tree(engine / rel, stage / "engine" / STAGED_ENGINE_DIR / rel)
        # The shader step runs on the player's machine: a package carries the engine executable,
        # not the recompiler, so Build there can only translate the dump's shaders. The extractor
        # and the validator are Python from the engine tree; the translator is the published ELF.
        shader_tools = [
            "tools/shaders/ampere/extract_corpus.py",
            "tools/shaders/scripts/validate_cache.py",
            "tools/shaders/README.md",
            # The extractor's Python packages, installed into a venv on first use.
            "recomp/requirements-player.txt",
            # The first start also writes the uncompressed main the engine reads.
            "tools/nso/prepare_exefs.py",
            "tools/nso/nso_unpack.py",
        ]
        if args.native:
            shader_tools += [
                "tools/shaders/prebuilt/linux-x64/spirv_harness",
                "tools/shaders/scripts/setup_ryujinx.sh",
                "tools/shaders/licenses/LICENSE.Ryujinx.MIT.txt",
                "tools/shaders/licenses/LICENSE.SuperMarioWonderRecomp.MIT",
                "tools/shaders/licenses/LICENSE.smo-recomp.GPL-3.0",
                "tools/shaders/licenses/DOTNET-LICENSE.txt",
                "tools/shaders/licenses/DOTNET-THIRD-PARTY-NOTICES.txt",
                "tools/shaders/licenses/LICENSE.Ryubing.MIT",
                "tools/shaders/licenses/LICENSE.mesa-nak.MIT",
                "tools/shaders/licenses/LICENSE.SaschaWillems-Vulkan.MIT",
            ]
        for rel in shader_tools:
            src = engine / rel
            if src.is_file():
                mode = 0o755 if src.name in ("spirv_harness", "setup_ryujinx.sh") else None
                stager.file(src, stage / "engine" / STAGED_ENGINE_DIR / rel, mode)

        stager.tree(engine / "reshade", stage / "engine" / STAGED_ENGINE_DIR / "reshade")
        for rel in ("runtime/docs/CONFIG.md", "runtime/third_party/renhdrum/renhdrum.dll"):
            src = engine / rel
            if src.is_file():
                stager.file(src, stage / "engine" / STAGED_ENGINE_DIR / rel)

        # The Proton Play test rides along with the only archive that can run it. It is not shipped in --native mode,
        # where no compatibility runner exists. The harness looks one folder up for
        # `EmblemWeave` and `engine/weavecore`, which is exactly this archive's root, so `./tools/proton_validation.sh`
        # works from an extracted copy with no arguments. A launcher-only package cannot play, so a Play test there would
        # only reach preflight's "no weavecore.exe" and does not ship it.
        if not args.native:
            stager.file(
                ROOT / "tools" / "proton_validation.sh",
                stage / "tools" / "proton_validation.sh",
                0o755,
            )

    if engine is not None:
        # Older launchers check for an engine/fefw-recomp directory before
        # accepting an update. This README-only marker keeps that one-time
        # transition path working without shipping any retired engine files;
        # startup migration removes the marker on first launch.
        compat = stage / "engine" / "fefw-recomp" / "README-LEGACY.txt"
        compat.parent.mkdir(parents=True, exist_ok=True)
        compat.write_text(
            "This release stores the engine at engine/weavecore.\n"
            "This legacy folder is only a transition marker for older launchers.\n",
            encoding="utf-8",
        )
    if args.translator:
        stager.tree(args.translator.resolve(), stage / "engine" / STAGED_ENGINE_DIR / "tools" / "shaders" / "prebuilt" / "win-x64")

    # Optional files that live beside the launcher in a Windows install. The
    # Windows packager takes only Git-tracked docs; the Linux one copies the
    # folder, so it filters the untracked local-only working notes by name.
    for rel in ("upscalers", "docs"):
        stager.tree(ROOT / rel, stage / rel, skip=is_local_only)
    license_file = ROOT / "LICENSE"
    if license_file.is_file():
        stager.file(license_file, stage / "LICENSE")
    # RecompLauncher reads recomplauncher.json from the release root (and the AppImage carries
    # its own embedded copy) and can install any archive that carries it. Only an archive with an
    # engine can play, so the launcher-only archive leaves the manifest out: without it
    # RecompLauncher cannot treat an archive that cannot run as an installable backup.
    if engine is not None:
        recomplauncher = ROOT / "recomplauncher.json"
        if not recomplauncher.is_file():
            fail(f"{recomplauncher} is missing")
        stager.file(recomplauncher, stage / "recomplauncher.json")
    if args.native:
        # `engine_note` is empty once the engine is staged: an empty note must stay
        # empty, or the README would say both that the engine is here and that it is not.
        native_note = "" if engine is not None else (
            "The native engine is not in this archive. Build it with\n"
            "engine/weavecore/recomp/scripts/build_game.sh fortunesweave and copy the\n"
            "release folder into the same path inside this folder. Until then Play\n"
            "reports that the game is not built.\n"
        )
        native_text = NATIVE_README.format(version=args.version, engine_note=native_note)
        if wheel_names:
            native_text += (
                "\nOffline build\n-------------\n"
                f"This archive carries the Python wheels the first build installs ({len(wheel_names)} files in\n"
                "engine/weavecore/wheels), so Build the game needs no network. If those wheels do not fit\n"
                "this Python version, the build falls back to the package index.\n"
            )
        (stage / "README-LINUX.txt").write_text(native_text, encoding="utf-8")
    else:
        (stage / "README-LINUX.txt").write_text(
            README.format(version=args.version, engine_note=engine_note), encoding="utf-8"
        )

    try:
        if engine is not None:
            check_recomplauncher.check_directory(stage, "linux", expected_program="EmblemWeave")
        else:
            check_recomplauncher.check_directory_has_no_manifest(stage)
    except check_recomplauncher.ManifestError as error:
        problem = (
            f"staged Linux package failed RecompLauncher validation: {error}"
            if engine is not None
            else f"staged launcher-only Linux package failed RecompLauncher exclusion check: {error}"
        )
        fail(problem)

    if args.stage_only:
        print(stage)
        return 0

    # The Proton name says "launcher", because that archive only carries the
    # Linux launcher: its engine is the Windows build. The native archive does
    # carry a playable native engine when --engine is given, so it drops the
    # suffix and takes the plain platform name the Windows zip already uses for
    # its own target. An engine-less native archive cannot play, so it also
    # keeps the -launcher suffix.
    suffix = "linux-x64" if args.native and engine is not None else "linux-x64-launcher"
    archive = out_dir / f"EmblemWeave-v{args.version}-{suffix}.tar.gz"
    pack(stage, args.version, archive, stager.modes)
    top = f"EmblemWeave-v{args.version}-linux-x64"
    required = [
        f"{top}/EmblemWeave",
        f"{top}/README-LINUX.txt",
        f"{top}/LICENSE",
        f"{top}/share/applications/emblemweave.desktop",
        f"{top}/share/icons/hicolor/256x256/apps/emblemweave.png",
        f"{top}/TrinityCore/lib/libTrinity.so",
        f"{top}/TrinityCore/plugin.json",
        f"{top}/TrinityCore/emblemweave.json",
    ]
    if args.native and wheel_names:
        required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/wheels/SHA256SUMS")
    if engine is not None:
        required.append(f"{top}/recomplauncher.json")
        required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/game-build/weavecore/build/release/{exe_name}")
        if not args.native:
            required.append(f"{top}/tools/proton_validation.sh")
        if args.native:
            required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/tools/shaders/prebuilt/linux-x64/spirv_harness")
            required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/tools/shaders/scripts/setup_ryujinx.sh")
            required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/game-build/weavecore/build/release/{site_name}")
        for name in wheel_names:
            required.append(f"{top}/engine/{STAGED_ENGINE_DIR}/wheels/{name}")
    command = [sys.executable, str(VERIFY), str(archive)]
    for name in required:
        command += ["--require", name]
    result = subprocess.run(command, check=False)
    if result.returncode != 0:
        fail(f"archive verification failed for {archive}")
    try:
        if engine is not None:
            check_recomplauncher.check_tar(archive, "linux", expected_program="EmblemWeave")
        else:
            check_recomplauncher.check_archive_has_no_manifest(archive)
    except check_recomplauncher.ManifestError as error:
        problem = (
            f"packed Linux archive failed RecompLauncher validation: {error}"
            if engine is not None
            else f"packed launcher-only Linux archive failed RecompLauncher exclusion check: {error}"
        )
        fail(problem)

    # The manifest the Linux updater cross-checks the download against. It names
    # this archive, its SHA-256 and size, and the commit the launcher inside it
    # was built from, so an update does not have to trust the launcher's own
    # stamp: a stamp that disagrees with this file stops the update.
    #
    # Only an archive that carries the engine can be installed by the updater,
    # so only that archive gets the manifest: a launcher-only archive would
    # publish a manifest for a file no update can use, and the release would hold
    # two assets with the same name.
    write_manifest = engine is not None or args.manifest is not None
    manifest_path = args.manifest or out_dir / "release-manifest-linux.json"
    # A standalone build still needs a checksum a user can check by hand, with or without the manifest. The release
    # workflow sums every asset at the end instead, so it does not pass this flag: two SHA256SUMS files merged into one
    # folder would collide.
    if args.sums:
        args.sums.parent.mkdir(parents=True, exist_ok=True)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        args.sums.write_text(f"{digest}  {archive.name}\n", encoding="utf-8")
        print(args.sums)
    if not write_manifest:
        print(archive)
        return 0
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    staged = [p for p in stage.rglob("*")]
    manifest = {
        "kind": "emblemweave-release-manifest",
        "schema": 2,
        "product": "EmblemWeave",
        "version": args.version,
        "target": suffix,
        "source": {
            "commit": archive_commit or "",
            "dirty": False,
            "branch": git_output(source, "rev-parse", "--abbrev-ref", "HEAD") or "HEAD",
        },
        "build": {
            "configuration": "Release",
            "target": suffix,
            "packager": "tools/package_linux.py",
            "launcher": {"commit": launcher_build_commit(launcher) or "", "dirty": False},
        },
        "archive": {
            "name": archive.name,
            "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
            "size": archive.stat().st_size,
            "files": sum(1 for p in staged if p.is_file()),
            "directories": sum(1 for p in staged if p.is_dir()),
            "prefix": f"{top}/",
        },
        "trinity": {
            "version": trinity["version"],
            "abi": {"min": trinity["abi_min"], "max": trinity["abi_max"]},
            "binary": "TrinityCore/lib/libTrinity.so",
            "platform": "linux-x64",
            "sha256": trinity["sha256"],
        },
    }
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(manifest_path)

    print(archive)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
