# SPDX-License-Identifier: GPL-3.0-only
"""Package-level RecompLauncher validation for Windows, Linux tarballs and AppImages."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "tools" / "check_recomplauncher.py"


def load_validator():
    spec = importlib.util.spec_from_file_location("check_recomplauncher", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SHARED_PROGRAM = ["EmblemWeave-x86_64.AppImage", "EmblemWeave", "EmblemWeave.exe"]


def manifest(program=None, **extra) -> bytes:
    doc = {
        "format": 1,
        "name": "EmblemWeave",
        "start": {
            "program": SHARED_PROGRAM if program is None else program,
            "args": ["--game", "{input:game}"],
        },
    }
    doc.update(extra)
    return (json.dumps(doc) + "\n").encode("utf-8")


class RecompLauncherPackageTests(unittest.TestCase):
    def setUp(self):
        self.validator = load_validator()
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def stage(self, name: str, program=None, **extra) -> Path:
        path = self.root / name
        path.mkdir()
        (path / "recomplauncher.json").write_bytes(manifest(program, **extra))
        return path

    def test_checked_in_manifest_selects_the_platform_target(self):
        shared = (ROOT / "recomplauncher.json").read_bytes()
        windows = self.root / "windows"
        windows.mkdir()
        (windows / "recomplauncher.json").write_bytes(shared)
        (windows / "EmblemWeave.exe").write_bytes(b"MZ")
        self.assertEqual(self.validator.check_directory(windows, "windows", "EmblemWeave.exe"), "EmblemWeave.exe")

        linux = self.root / "linux"
        linux.mkdir()
        (linux / "recomplauncher.json").write_bytes(shared)
        (linux / "EmblemWeave").write_bytes(b"ELF")
        (linux / "EmblemWeave").chmod(0o755)
        self.assertEqual(self.validator.check_directory(linux, "linux", "EmblemWeave"), "EmblemWeave")

        appdir = self.root / "appdir"
        appdir.mkdir()
        (appdir / "recomplauncher.json").write_bytes(shared)
        (appdir / "AppRun").write_text("#!/bin/sh\n", encoding="utf-8")
        (appdir / "AppRun").chmod(0o755)
        self.assertEqual(self.validator.check_directory(appdir, "linux-appimage", "AppRun"), "AppRun")

    def test_missing_and_malformed_manifests_are_refused(self):
        missing = self.root / "missing"
        missing.mkdir()
        with self.assertRaises(self.validator.ManifestError):
            self.validator.check_directory(missing, "windows")

        for name, data in (
            ("not-json", b"{not json\n"),
            ("duplicate", b'{"format": 1, "format": 1, "start": {"program": ["EmblemWeave.exe"]}}\n'),
            ("wrong-format", b'{"format": 2, "start": {"program": ["EmblemWeave.exe"]}}\n'),
            ("no-start", b'{"format": 1, "name": "EmblemWeave"}\n'),
            ("empty-program", b'{"format": 1, "start": {"program": []}}\n'),
            ("unknown-field", b'{"format": 1, "start": {"program": ["EmblemWeave.exe"]}, "bogus": 1}\n'),
            ("absolute", b'{"format": 1, "start": {"program": ["/usr/bin/EmblemWeave.exe"]}}\n'),
            ("traversal", b'{"format": 1, "start": {"program": ["../EmblemWeave.exe"]}}\n'),
            ("bad-mods", b'{"format": 1, "start": {"program": ["EmblemWeave.exe"]}, "mods": true}\n'),
            ("bad-env", b'{"format": 1, "start": {"program": ["EmblemWeave.exe"], "env": {"BAD-NAME": "x"}}}\n'),
        ):
            path = self.stage(name)
            (path / "EmblemWeave.exe").write_bytes(b"MZ")
            (path / "recomplauncher.json").write_bytes(data)
            with self.subTest(name=name), self.assertRaises(self.validator.ManifestError):
                self.validator.check_directory(path, "windows")

    def test_schema_invalid_nested_fields_are_refused(self):
        shared = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        cases = {
            "inputs": lambda doc: doc.update(inputs=[{}]),
            "starts_with": lambda doc: doc["mods"].update(starts_with=[]),
            "config": lambda doc: doc.update(config=["not-an-object"]),
            "vulkan": lambda doc: doc["system"]["windows"]["graphics"].update(vulkan=123),
        }
        for name, mutate in cases.items():
            path = self.stage(name)
            (path / "EmblemWeave.exe").write_bytes(b"MZ")
            doc = json.loads(json.dumps(shared))
            mutate(doc)
            (path / "recomplauncher.json").write_text(json.dumps(doc) + "\n", encoding="utf-8")
            with self.subTest(name=name), self.assertRaises(self.validator.ManifestError) as caught:
                self.validator.check_directory(path, "windows")
            self.assertIn("RecompLauncher schema", str(caught.exception))

    def test_missing_startup_target_is_refused(self):
        path = self.stage("no-exe")
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(path, "windows", "EmblemWeave.exe")
        self.assertIn("none of start.program", str(caught.exception))

    def test_wrong_platform_program_is_refused(self):
        windows = self.stage("linux-exe-manifest", program=["EmblemWeave"])
        (windows / "EmblemWeave").write_bytes(b"ELF")
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(windows, "windows")
        self.assertIn("Windows startup executable", str(caught.exception))

        linux = self.stage("windows-manifest", program=["EmblemWeave.exe"])
        (linux / "EmblemWeave.exe").write_bytes(b"MZ")
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(linux, "linux")
        self.assertIn("only Windows programs", str(caught.exception))

    def test_appimage_must_resolve_to_apprun(self):
        appdir = self.stage("not-apprun", program=["EmblemWeave"])
        (appdir / "EmblemWeave").write_bytes(b"ELF")
        (appdir / "EmblemWeave").chmod(0o755)
        (appdir / "AppRun").write_text("#!/bin/sh\n", encoding="utf-8")
        (appdir / "AppRun").chmod(0o755)
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(appdir, "linux-appimage")
        self.assertIn("not AppRun", str(caught.exception))

        placeholder = self.stage("appimage-placeholder", program=["EmblemWeave-x86_64.AppImage"])
        (placeholder / "AppRun").write_text("#!/bin/sh\n", encoding="utf-8")
        (placeholder / "AppRun").chmod(0o755)
        self.assertEqual(self.validator.check_directory(placeholder, "linux-appimage"), "AppRun")

    @unittest.skipIf(os.name == "nt", "POSIX executable permission bits are not available on Windows")
    def test_linux_target_must_be_executable(self):
        path = self.stage("not-executable", program=["EmblemWeave"])
        (path / "EmblemWeave").write_bytes(b"ELF")
        (path / "EmblemWeave").chmod(0o644)
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(path, "linux")
        self.assertIn("not executable", str(caught.exception))
        (path / "EmblemWeave").chmod(0o755)
        self.assertEqual(self.validator.check_directory(path, "linux"), "EmblemWeave")

    def test_expected_program_mismatch_is_refused(self):
        path = self.stage("other", program=["Other.exe"])
        (path / "Other.exe").write_bytes(b"MZ")
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory(path, "windows", "EmblemWeave.exe")
        self.assertIn("not the expected", str(caught.exception))

    def test_zip_validation_checks_the_release_archive(self):
        archive = self.root / "EmblemWeave-v0.1.48-windows-x64.zip"
        with zipfile.ZipFile(archive, "w") as z:
            z.writestr("EmblemWeave-v0.1.48/recomplauncher.json", manifest())
            z.writestr("EmblemWeave-v0.1.48/EmblemWeave.exe", b"MZ")
        self.assertEqual(self.validator.check_zip(archive, "windows", "EmblemWeave.exe"), "EmblemWeave.exe")

        bad = self.root / "bad.zip"
        with zipfile.ZipFile(bad, "w") as z:
            z.writestr("EmblemWeave-v0.1.48/recomplauncher.json", manifest(program=["Missing.exe"]))
            z.writestr("EmblemWeave-v0.1.48/EmblemWeave.exe", b"MZ")
        with self.assertRaises(self.validator.ManifestError):
            self.validator.check_zip(bad, "windows", "EmblemWeave.exe")

    def test_tar_validation_checks_mode_and_target(self):
        def write_tar(path: Path, mode: int) -> None:
            with tarfile.open(path, "w:gz") as tar:
                info = tarfile.TarInfo("EmblemWeave-v0.1.48-linux-x64/recomplauncher.json")
                data = manifest()
                info.size = len(data)
                info.mode = 0o644
                tar.addfile(info, io.BytesIO(data))
                exe = tarfile.TarInfo("EmblemWeave-v0.1.48-linux-x64/EmblemWeave")
                exe.size = 3
                exe.mode = mode
                tar.addfile(exe, io.BytesIO(b"ELF"))

        good = self.root / "EmblemWeave-v0.1.48-linux-x64.tar.gz"
        write_tar(good, 0o755)
        self.assertEqual(self.validator.check_tar(good, "linux", "EmblemWeave"), "EmblemWeave")
        bad = self.root / "bad-linux.tar.gz"
        write_tar(bad, 0o644)
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_tar(bad, "linux", "EmblemWeave")
        self.assertIn("not executable", str(caught.exception))

    def test_launcher_only_packages_must_not_carry_a_manifest(self):
        clean_dir = self.root / "launcher-only-dir"
        clean_dir.mkdir()
        (clean_dir / "EmblemWeave").write_bytes(b"ELF")
        self.validator.check_directory_has_no_manifest(clean_dir)

        staged = self.root / "launcher-only-with-manifest"
        staged.mkdir()
        (staged / "recomplauncher.json").write_bytes(manifest())
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_directory_has_no_manifest(staged)
        self.assertIn("installable backup", str(caught.exception))

        nested = self.root / "nested-manifest"
        (nested / "share").mkdir(parents=True)
        (nested / "share" / "recomplauncher.json").write_bytes(manifest())
        with self.assertRaises(self.validator.ManifestError):
            self.validator.check_directory_has_no_manifest(nested)

        clean_zip = self.root / "clean.zip"
        with zipfile.ZipFile(clean_zip, "w") as z:
            z.writestr("EmblemWeave-v0.1.48-linux-x64/EmblemWeave", b"ELF")
        self.validator.check_archive_has_no_manifest(clean_zip)
        with zipfile.ZipFile(clean_zip, "a") as z:
            z.writestr("EmblemWeave-v0.1.48-linux-x64/recomplauncher.json", manifest())
        with self.assertRaises(self.validator.ManifestError) as caught:
            self.validator.check_archive_has_no_manifest(clean_zip)
        self.assertIn("installable backup", str(caught.exception))

        clean_tar = self.root / "clean-launcher.tar.gz"
        with tarfile.open(clean_tar, "w:gz") as tar:
            exe = tarfile.TarInfo("EmblemWeave-v0.1.48-linux-x64/EmblemWeave")
            exe.size = 3
            exe.mode = 0o755
            tar.addfile(exe, io.BytesIO(b"ELF"))
        self.validator.check_archive_has_no_manifest(clean_tar)
        with_manifest_tar = self.root / "with-manifest.tar.gz"
        with tarfile.open(with_manifest_tar, "w:gz") as tar:
            data = manifest()
            info = tarfile.TarInfo("EmblemWeave-v0.1.48-linux-x64/recomplauncher.json")
            info.size = len(data)
            info.mode = 0o644
            tar.addfile(info, io.BytesIO(data))
        with self.assertRaises(self.validator.ManifestError):
            self.validator.check_archive_has_no_manifest(with_manifest_tar)

    def test_cli_forbid_manifest_accepts_only_a_package_without_the_manifest(self):
        clean = self.root / "launcher-only"
        clean.mkdir()
        (clean / "EmblemWeave").write_bytes(b"ELF")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(self.validator.main(["--dir", str(clean), "--forbid-manifest"]), 0)
        self.assertIn("cannot install", out.getvalue())

        with_manifest = self.stage("forbidden-cli")
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(
                self.validator.main(["--dir", str(with_manifest), "--forbid-manifest"]),
                1,
            )

    def test_cli_returns_nonzero_for_a_bad_package(self):
        path = self.stage("cli", program=["EmblemWeave.exe"])
        (path / "EmblemWeave.exe").write_bytes(b"MZ")
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(
                self.validator.main(["--dir", str(path), "--platform", "windows", "--expect-program", "EmblemWeave.exe"]),
                0,
            )
            self.assertEqual(self.validator.main(["--dir", str(path), "--platform", "windows", "--expect-program", "Missing.exe"]), 1)


if __name__ == "__main__":
    unittest.main()
