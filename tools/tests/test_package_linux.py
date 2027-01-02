# SPDX-License-Identifier: GPL-3.0-only
"""The Linux package keeps POSIX names, the executable bit and the engine binary."""

import hashlib
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "tools" / "package_linux.py"


def load_packager():
    spec = importlib.util.spec_from_file_location("package_linux", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def clean_source_tree(base: Path) -> tuple[Path, str]:
    """A tiny clean checkout, so the launcher stamp check has a tree of its own.

    The real working tree is often dirty while someone works, and the packager must
    refuse that; a test of the archive itself needs a tree that is clean on purpose.
    """
    repo = base / "source"
    repo.mkdir()

    def git(*args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=repo, text=True, capture_output=True, check=True
        ).stdout.strip()

    git("init", "-q")
    git("config", "user.name", "Test")
    git("config", "user.email", "test@example.com")
    source = repo / "apps/emblemweave/src/lib.rs"
    source.parent.mkdir(parents=True)
    source.write_text("one", encoding="utf-8")
    git("add", "-A")
    git("commit", "-q", "-m", "one")
    return repo, git("rev-parse", "HEAD")


def fake_launcher(path: Path, stamp: str | None = None) -> None:
    """A file the packager accepts as the launcher, carrying a build stamp when given."""
    body = b"\x7fELF" + b"\0" * 60
    if stamp is not None:
        body += f"ew-build-commit:{stamp}".encode()
    path.write_bytes(body)


def fake_native_engine(needed: tuple[str, ...] = ("libdav1d.so.7",), soname: str | None = None) -> bytes:
    """A minimal little-endian x86-64 ELF64 ET_DYN image with the given DT_NEEDED names and optional DT_SONAME."""
    strings = b"\0"
    offsets = []
    for name in needed:
        offsets.append(len(strings))
        strings += name.encode("utf-8") + b"\0"
    soname_offset = None
    if soname is not None:
        soname_offset = len(strings)
        strings += soname.encode("utf-8") + b"\0"
    shstr = len(needed) + (1 if soname is not None else 0)
    ehsize = 64
    phentsize = 56
    phnum = 2
    dyn_off = ehsize + phentsize * phnum
    strtab_vaddr = dyn_off + 16 * (shstr + 3)
    dyn = b"".join((1).to_bytes(8, "little") + off.to_bytes(8, "little") for off in offsets)
    dyn += (5).to_bytes(8, "little") + strtab_vaddr.to_bytes(8, "little")
    dyn += (10).to_bytes(8, "little") + len(strings).to_bytes(8, "little")
    if soname_offset is not None:
        dyn += (14).to_bytes(8, "little") + soname_offset.to_bytes(8, "little")
    dyn += (0).to_bytes(8, "little") + (0).to_bytes(8, "little")
    total = strtab_vaddr + len(strings)
    header = bytearray(ehsize)
    header[:16] = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    header[16:18] = (3).to_bytes(2, "little")  # ET_DYN
    header[18:20] = (62).to_bytes(2, "little")  # x86-64
    header[20:24] = (1).to_bytes(4, "little")
    header[0x20:0x28] = ehsize.to_bytes(8, "little")
    header[0x34:0x36] = ehsize.to_bytes(2, "little")
    header[0x36:0x38] = phentsize.to_bytes(2, "little")
    header[0x38:0x3A] = phnum.to_bytes(2, "little")
    load = bytearray(phentsize)
    load[0:4] = (1).to_bytes(4, "little")
    load[32:40] = total.to_bytes(8, "little")
    load[40:48] = total.to_bytes(8, "little")
    load[48:56] = (0x1000).to_bytes(8, "little")
    dynph = bytearray(phentsize)
    dynph[0:4] = (2).to_bytes(4, "little")
    dynph[8:16] = dyn_off.to_bytes(8, "little")
    dynph[16:24] = dyn_off.to_bytes(8, "little")
    dynph[32:40] = len(dyn).to_bytes(8, "little")
    dynph[40:48] = len(dyn).to_bytes(8, "little")
    dynph[48:56] = (8).to_bytes(8, "little")
    return bytes(header) + bytes(load) + bytes(dynph) + dyn + strings


class PackageLinuxTests(unittest.TestCase):
    def test_archive_is_posix_and_executable(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore.exe").write_bytes(b"MZ fake engine")
            (release / "renhdrum.dll").write_bytes(b"MZ fake dll")
            out = base / "out"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--out-dir",
                    str(out),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            archive = out / "EmblemWeave-v9.9.9-linux-x64-launcher.tar.gz"
            self.assertTrue(archive.is_file())
            # The download must say it is a launcher: this archive is never a game package.
            self.assertTrue(archive.name.endswith("-linux-x64-launcher.tar.gz"), archive.name)
            with tarfile.open(archive) as tar:
                names = tar.getnames()
                modes = {m.name: m.mode for m in tar.getmembers()}
            self.assertIn("EmblemWeave-v9.9.9-linux-x64/EmblemWeave", names)
            self.assertIn(
                "EmblemWeave-v9.9.9-linux-x64/engine/weavecore/game-build/weavecore/build/release/weavecore.exe",
                names,
            )
            self.assertIn(
                "EmblemWeave-v9.9.9-linux-x64/engine/fefw-recomp/README-LEGACY.txt",
                names,
                "older launchers still accept the archive through the legacy folder",
            )
            legacy_entries = sorted(
                n for n in names if n.startswith("EmblemWeave-v9.9.9-linux-x64/engine/fefw-recomp/")
            )
            self.assertEqual(
                legacy_entries,
                ["EmblemWeave-v9.9.9-linux-x64/engine/fefw-recomp/README-LEGACY.txt"],
                "the archive carries no retired fefw-recomp engine files",
            )
            self.assertFalse(any("\\" in n for n in names), names)
            self.assertTrue(all(not n.startswith("/") for n in names), names)
            self.assertTrue(modes["EmblemWeave-v9.9.9-linux-x64/EmblemWeave"] & 0o111)
            engine_exe = "EmblemWeave-v9.9.9-linux-x64/engine/weavecore/game-build/weavecore/build/release/weavecore.exe"
            self.assertTrue(modes[engine_exe] & 0o111, oct(modes[engine_exe]))
            desktop_installer = "EmblemWeave-v9.9.9-linux-x64/tools/install_linux_desktop.py"
            self.assertTrue(modes[desktop_installer] & 0o111, oct(modes[desktop_installer]))
            # RecompLauncher reads the release root of the archive: it must carry the checked-in manifest byte for byte.
            with tarfile.open(archive) as tar:
                manifest = tar.extractfile(
                    "EmblemWeave-v9.9.9-linux-x64/recomplauncher.json"
                ).read()
            self.assertEqual(manifest, (ROOT / "recomplauncher.json").read_bytes())
            # The Proton Play test ships with the engine-backed archive, exactly once and runnable: the harness's default
            # install folder is the archive root, so `./tools/proton_validation.sh` needs no arguments there.
            harness = "EmblemWeave-v9.9.9-linux-x64/tools/proton_validation.sh"
            self.assertEqual(names.count(harness), 1, names)
            self.assertTrue(modes[harness] & 0o111, oct(modes[harness]))
            # The native Linux Trinity Core payload is in every Linux archive,
            # as an x86-64 ELF shared object with the version/ABI marker, not a
            # renamed Windows DLL.
            trinity = "EmblemWeave-v9.9.9-linux-x64/TrinityCore/lib/libTrinity.so"
            self.assertIn(trinity, names)
            with tarfile.open(archive) as tar:
                data = tar.extractfile(trinity).read()
                plugin = json.loads(
                    tar.extractfile("EmblemWeave-v9.9.9-linux-x64/TrinityCore/plugin.json").read()
                )
            self.assertEqual(data[:4], b"\x7fELF")
            self.assertNotEqual(data[:2], b"MZ")
            self.assertEqual((data[4], data[5]), (2, 1), "64-bit little-endian ELF")
            self.assertEqual(int.from_bytes(data[16:18], "little"), 3, "shared object")
            self.assertEqual(int.from_bytes(data[18:20], "little"), 62, "x86-64")
            marker = f"TRINITY_CORE:version={plugin['version']};abi={plugin['abi']['min']};".encode()
            self.assertIn(marker, data)
            self.assertIn(b"trinity_get_interface", data)
            self.assertIn(b"trinity_version_string", data)
            self.assertIn(
                "EmblemWeave-v9.9.9-linux-x64/TrinityCore/emblemweave.json", names
            )

    def test_native_package_manifest_records_bundled_trinity(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore").write_bytes(fake_native_engine())
            shader = engine / "tools/shaders/prebuilt/linux-x64"
            shader.mkdir(parents=True)
            (shader / "spirv_harness").write_bytes(b"\x7fELF fake shader translator")
            (engine / "tools/shaders/scripts").mkdir(parents=True)
            (engine / "tools/shaders/scripts/setup_ryujinx.sh").write_bytes(b"#!/bin/sh\n")
            (engine / "recomp/games/fortunesweave").mkdir(parents=True)
            (engine / "recomp/games/fortunesweave/main.sites").write_text("site 0x1000 0x0\n")
            out = base / "out"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--out-dir",
                    str(out),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            manifest = json.loads((out / "release-manifest-linux.json").read_text())
            plugin = json.loads((ROOT / "assets" / "trinity" / "plugin.json").read_text())
            self.assertEqual(manifest["trinity"]["version"], plugin["version"])
            self.assertEqual(manifest["trinity"]["abi"], plugin["abi"])
            self.assertEqual(manifest["trinity"]["binary"], "TrinityCore/lib/libTrinity.so")
            self.assertEqual(manifest["trinity"]["platform"], "linux-x64")
            import hashlib

            self.assertEqual(
                manifest["trinity"]["sha256"],
                hashlib.sha256((ROOT / "assets" / "trinity" / "libTrinity.so").read_bytes()).hexdigest(),
            )

    def test_native_package_refuses_engine_without_shader_tools(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore").write_bytes(fake_native_engine())
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--out-dir",
                    str(base / "out"),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("spirv_harness", result.stderr)

    def test_native_package_refuses_engine_without_dav1d(self):
        """A native engine without dav1d crashes in Fortune's Weave's Obelisk Chamber (#177)."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore").write_bytes(fake_native_engine(needed=()))
            shader = engine / "tools/shaders/prebuilt/linux-x64"
            shader.mkdir(parents=True)
            (shader / "spirv_harness").write_bytes(b"\x7fELF fake shader translator")
            (engine / "tools/shaders/scripts").mkdir(parents=True)
            (engine / "tools/shaders/scripts/setup_ryujinx.sh").write_bytes(b"#!/bin/sh\n")
            (engine / "recomp/games/fortunesweave").mkdir(parents=True)
            (engine / "recomp/games/fortunesweave/main.sites").write_text("site 0x1000 0x0\n")
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--out-dir",
                    str(base / "out"),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("libdav1d", result.stderr)
            self.assertIn("#177", result.stderr)
            # Another dav1d soname is refused too: the package documents libdav1d.so.7, and the AppImage bundles that name.
            (release / "weavecore").write_bytes(fake_native_engine(needed=("libdav1d.so.5",)))
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--out-dir",
                    str(base / "out"),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("libdav1d.so.5", result.stderr)
            self.assertIn("libdav1d.so.7", result.stderr)

    def test_native_package_can_ship_the_wheels_the_first_build_installs(self):
        """--lifter-wheels puts the wheels in the archive, so Build the game needs no network."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore").write_bytes(fake_native_engine())
            shader = engine / "tools/shaders/prebuilt/linux-x64"
            shader.mkdir(parents=True)
            (shader / "spirv_harness").write_bytes(b"\x7fELF fake shader translator")
            (engine / "tools/shaders/scripts").mkdir(parents=True)
            (engine / "tools/shaders/scripts/setup_ryujinx.sh").write_bytes(b"#!/bin/sh\n")
            (engine / "recomp/games/fortunesweave").mkdir(parents=True)
            (engine / "recomp/games/fortunesweave/main.sites").write_text("site 0x1000 0x0\n")
            wheels = base / "wheels"
            wheels.mkdir()
            (wheels / "capstone-5.0.9-py3-none-any.whl").write_bytes(b"wheel")
            out = base / "out"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--engine",
                    str(engine),
                    "--lifter-wheels",
                    str(wheels),
                    "--out-dir",
                    str(out),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            archive = out / "EmblemWeave-v9.9.9-linux-x64.tar.gz"
            with tarfile.open(archive) as tar:
                names = tar.getnames()
            wheel = (
                "EmblemWeave-v9.9.9-linux-x64/engine/weavecore/wheels/"
                "capstone-5.0.9-py3-none-any.whl"
            )
            self.assertIn(wheel, names)

            # The other archive has no engine, so it cannot build: the option says so.
            refused = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--launcher",
                    str(launcher),
                    "--lifter-wheels",
                    str(wheels),
                    "--out-dir",
                    str(out / "refused"),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertNotEqual(refused.returncode, 0, refused.stdout)
            self.assertIn("--native", refused.stderr)

    def test_native_package_ships_the_hook_site_list_next_to_the_engine(self):
        """weavecore.sites lets the runtime check its hook sites and code-mod sites; never ship without it."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore").write_bytes(fake_native_engine())
            shader = engine / "tools/shaders/prebuilt/linux-x64"
            shader.mkdir(parents=True)
            (shader / "spirv_harness").write_bytes(b"\x7fELF fake shader translator")
            (engine / "tools/shaders/scripts").mkdir(parents=True)
            (engine / "tools/shaders/scripts/setup_ryujinx.sh").write_bytes(b"#!/bin/sh\n")

            def pack(out: Path) -> subprocess.CompletedProcess[str]:
                return subprocess.run(
                    [
                        sys.executable,
                        str(SCRIPT),
                        "--version",
                        "9.9.9",
                        "--native",
                        "--launcher",
                        str(launcher),
                        "--engine",
                        str(engine),
                        "--out-dir",
                        str(out),
                        "--source-tree",
                        str(source),
                    ],
                    cwd=ROOT,
                    text=True,
                    capture_output=True,
                    check=False,
                )

            # Neither the release folder nor the engine checkout has the list: refuse to build a
            # package whose engine would silently run with hook-site validation and mod sites off.
            missing = pack(base / "missing")
            self.assertNotEqual(missing.returncode, 0, missing.stdout)
            self.assertIn("hook-site list", missing.stderr)

            site_path = (
                "EmblemWeave-v9.9.9-linux-x64/engine/weavecore/game-build/weavecore/build/release/weavecore.sites"
            )
            fallback = engine / "recomp" / "games" / "fortunesweave" / "main.sites"
            fallback.parent.mkdir(parents=True)
            fallback.write_text("fallback-site 0x1000 0x0\n", encoding="utf-8", newline="\n")
            out = base / "fallback-out"
            result = pack(out)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            with tarfile.open(out / "EmblemWeave-v9.9.9-linux-x64.tar.gz") as tar:
                self.assertEqual(tar.extractfile(site_path).read(), fallback.read_bytes())
                readme = tar.extractfile("EmblemWeave-v9.9.9-linux-x64/README-LINUX.txt").read().decode()
                modes = {m.name: m.mode for m in tar.getmembers()}
            top = "EmblemWeave-v9.9.9-linux-x64"
            for rel in (
                "EmblemWeave",
                "tools/install_linux_desktop.py",
                "engine/weavecore/game-build/weavecore/build/release/weavecore",
                "engine/weavecore/tools/shaders/prebuilt/linux-x64/spirv_harness",
                "engine/weavecore/tools/shaders/scripts/setup_ryujinx.sh",
            ):
                self.assertTrue(modes[f"{top}/{rel}"] & 0o111, f"{rel}: {oct(modes[f'{top}/{rel}'])}")
            self.assertIn("RECOMPLAUNCHER_DATA", readme)
            self.assertIn("data/ beside the launcher", readme)

            # A release folder that already carries weavecore.sites is the source the build produced.
            (release / "weavecore.sites").write_text(
                "release-site 0x2000 0x0\n", encoding="utf-8", newline="\n"
            )
            out2 = base / "release-out"
            result2 = pack(out2)
            self.assertEqual(result2.returncode, 0, result2.stdout + result2.stderr)
            with tarfile.open(out2 / "EmblemWeave-v9.9.9-linux-x64.tar.gz") as tar:
                self.assertEqual(tar.extractfile(site_path).read(), b"release-site 0x2000 0x0\n")

    def test_launcher_only_archive_says_the_engine_is_missing(self):
        """CI on Linux cannot build the Windows engine; that package must say so."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            out = base / "out"
            sums = out / "SHA256SUMS"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--launcher",
                    str(launcher),
                    "--out-dir",
                    str(out),
                    "--sums",
                    str(sums),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            archive = out / "EmblemWeave-v9.9.9-linux-x64-launcher.tar.gz"
            with tarfile.open(archive) as tar:
                names = tar.getnames()
                readme = tar.extractfile("EmblemWeave-v9.9.9-linux-x64/README-LINUX.txt").read().decode()
            self.assertIn("EmblemWeave-v9.9.9-linux-x64/EmblemWeave", names)
            self.assertFalse(any("weavecore.exe" in n for n in names), names)
            # No engine, so no Play test: the harness is only useful where the game can start.
            self.assertFalse(any("proton_validation.sh" in n for n in names), names)
            # RecompLauncher reads recomplauncher.json as an installable backup; this archive
            # cannot run, so the manifest must be absent.
            self.assertFalse(any(n.rsplit("/", 1)[-1] == "recomplauncher.json" for n in names), names)
            self.assertFalse((out / "release-manifest-linux.json").exists())
            self.assertIn("The Windows engine is not in this archive", readme)
            # The checksum file must name the artefact and its real digest.
            digest, name = sums.read_text(encoding="utf-8").split()
            self.assertEqual(name, archive.name)
            import hashlib

            self.assertEqual(digest, hashlib.sha256(archive.read_bytes()).hexdigest())

    def test_native_launcher_only_archive_keeps_launcher_name_and_omits_manifest(self):
        """--native without --engine is also engine-less, so it must not look installable."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            out = base / "out"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--version",
                    "9.9.9",
                    "--native",
                    "--launcher",
                    str(launcher),
                    "--out-dir",
                    str(out),
                    "--source-tree",
                    str(source),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            archive = out / "EmblemWeave-v9.9.9-linux-x64-launcher.tar.gz"
            self.assertTrue(archive.is_file())
            with tarfile.open(archive) as tar:
                names = tar.getnames()
            self.assertIn("EmblemWeave-v9.9.9-linux-x64/EmblemWeave", names)
            self.assertFalse(any(n.rsplit("/", 1)[-1] == "recomplauncher.json" for n in names), names)
            self.assertFalse((out / "release-manifest-linux.json").exists())


@unittest.skipUnless(shutil.which("git"), "the stamp check reads commit history")
class LauncherStampTests(unittest.TestCase):
    """A launcher older than the commit the archive is stamped with must fail the packager."""

    def setUp(self):
        self.packager = load_packager()
        self._tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self._tmp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.com")

    def tearDown(self):
        self._tmp.cleanup()

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=self.repo, text=True, capture_output=True, check=True
        ).stdout.strip()

    def commit(self, path: str, text: str) -> str:
        target = self.repo / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", f"touch {path}")
        return self.git("rev-parse", "HEAD")

    def launcher(self, stamp: str | None) -> Path:
        path = self.repo / "EmblemWeave"
        body = b"\x7fELF" + b"\0" * 60
        if stamp is not None:
            body += f"ew-build-commit:{stamp}".encode()
        path.write_bytes(body)
        return path

    def test_launcher_below_the_stamped_commit_fails(self):
        old = self.commit("apps/emblemweave/src/lib.rs", "one")
        new = self.commit("apps/emblemweave/src/lib.rs", "two")
        problem = self.packager.launcher_stamp_problem(self.launcher(old), new, self.repo)
        self.assertIsNotNone(problem)
        self.assertIn("older launcher than its source", problem)
        self.assertIn(old[:7], problem)
        self.assertIsNone(self.packager.launcher_stamp_problem(self.launcher(new), new, self.repo))

    def test_a_commit_that_does_not_touch_the_launcher_passes(self):
        old = self.commit("apps/emblemweave/src/lib.rs", "one")
        new = self.commit("docs/LEGAL.md", "a doc change")
        self.assertIsNone(self.packager.launcher_stamp_problem(self.launcher(old), new, self.repo))

    def test_an_uncommitted_launcher_edit_fails(self):
        new = self.commit("apps/emblemweave/src/lib.rs", "one")
        launcher = self.launcher(new)
        self.assertIsNone(self.packager.launcher_stamp_problem(launcher, new, self.repo))
        # A tracked edit that is not committed yet is not in the stamp either.
        edited = self.repo / "apps/emblemweave/src/lib.rs"
        edited.write_text("two", encoding="utf-8")
        problem = self.packager.launcher_stamp_problem(launcher, new, self.repo)
        self.assertIsNotNone(problem)
        self.assertIn("uncommitted changes", problem)
        self.assertIn("apps/emblemweave/src/lib.rs", problem)
        self.git("checkout", "--", "apps/emblemweave/src/lib.rs")
        # An untracked source file is just as absent from the stamped commit.
        (self.repo / "apps/emblemweave/src/new_file.rs").write_text("new", encoding="utf-8")
        problem = self.packager.launcher_stamp_problem(launcher, new, self.repo)
        self.assertIsNotNone(problem)
        self.assertIn("new_file.rs", problem)

    def test_a_launcher_without_a_stamp_fails(self):
        new = self.commit("apps/emblemweave/src/lib.rs", "one")
        problem = self.packager.launcher_stamp_problem(self.launcher(None), new, self.repo)
        self.assertIsNotNone(problem)
        self.assertIn("does not carry its build commit", problem)

    def test_a_launcher_from_another_history_fails(self):
        self.commit("apps/emblemweave/src/lib.rs", "one")
        new = self.commit("apps/emblemweave/src/lib.rs", "two")
        problem = self.packager.launcher_stamp_problem(self.launcher("0" * 40), new, self.repo)
        self.assertIsNotNone(problem)
        self.assertIn("does not have", problem)


class RecompLauncherGateTests(unittest.TestCase):
    @staticmethod
    def fake_repo(base: Path, manifest: dict) -> Path:
        fake_repo = base / "repo"
        for rel in ("assets/trinity", "packaging/linux"):
            shutil.copytree(ROOT / rel, fake_repo / rel)
        (fake_repo / "tools").mkdir(parents=True)
        for name in ("install_linux_desktop.py", "proton_validation.sh"):
            shutil.copyfile(ROOT / "tools" / name, fake_repo / "tools" / name)
        shutil.copyfile(ROOT / "LICENSE", fake_repo / "LICENSE")
        (fake_repo / "recomplauncher.json").write_text(json.dumps(manifest) + "\n", encoding="utf-8")
        return fake_repo

    def test_stage_aborts_on_a_schema_invalid_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            bad = {
                "format": 1,
                "name": "EmblemWeave",
                "start": {"program": ["EmblemWeave"]},
                "inputs": [{}],
            }
            fake_repo = self.fake_repo(base, bad)
            engine = base / "engine"
            release = engine / "game-build" / "weavecore" / "build" / "release"
            release.mkdir(parents=True)
            (release / "weavecore.exe").write_bytes(b"MZ fake engine")
            packager = load_packager()
            saved_root = packager.ROOT
            packager.ROOT = fake_repo
            try:
                with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit) as caught:
                    packager.main([
                        "--version", "9.9.9",
                        "--launcher", str(launcher),
                        "--engine", str(engine),
                        "--out-dir", str(base / "out"),
                        "--source-tree", str(source),
                        "--stage-only",
                    ])
            finally:
                packager.ROOT = saved_root
            self.assertEqual(caught.exception.code, 1)
            said = err.getvalue()
            self.assertIn("RecompLauncher", said)
            self.assertIn("inputs", said)

    def test_launcher_only_stage_ignores_and_omits_the_manifest(self):
        """Without an engine the package cannot run, so its manifest must not be staged."""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, stamp = clean_source_tree(base)
            launcher = base / "EmblemWeave"
            fake_launcher(launcher, stamp)
            bad = {
                "format": 1,
                "name": "EmblemWeave",
                "start": {"program": ["EmblemWeave"]},
                "inputs": [{}],
            }
            fake_repo = self.fake_repo(base, bad)
            packager = load_packager()
            saved_root = packager.ROOT
            packager.ROOT = fake_repo
            out = io.StringIO()
            try:
                with redirect_stdout(out):
                    packager.main([
                        "--version", "9.9.9",
                        "--launcher", str(launcher),
                        "--out-dir", str(base / "out"),
                        "--source-tree", str(source),
                        "--stage-only",
                    ])
            finally:
                packager.ROOT = saved_root
            stage = Path(out.getvalue().strip())
            self.assertTrue((stage / "EmblemWeave").is_file())
            self.assertFalse((stage / "recomplauncher.json").exists())


if __name__ == "__main__":
    unittest.main()
