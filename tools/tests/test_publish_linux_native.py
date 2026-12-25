# SPDX-License-Identifier: GPL-3.0-only
"""Publishing the native Linux archive refuses one that carries no (or another) recomplauncher.json."""

import contextlib
import importlib.util
import io
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "tools" / "publish_linux_native.py"
ARCHIVE = "EmblemWeave-v9.9.9-linux-x64.tar.gz"
TOP = "EmblemWeave-v9.9.9-linux-x64"


def load_publisher():
    spec = importlib.util.spec_from_file_location("publish_linux_native", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def write_archive(path: Path, manifest: bytes | None) -> None:
    with tarfile.open(path, "w:gz") as tar:
        if manifest is not None:
            info = tarfile.TarInfo(f"{TOP}/recomplauncher.json")
            info.size = len(manifest)
            tar.addfile(info, io.BytesIO(manifest))
        exe = tarfile.TarInfo(f"{TOP}/EmblemWeave")
        exe.size = 3
        exe.mode = 0o755
        tar.addfile(exe, io.BytesIO(b"ELF"))


class PublishLinuxNativeTests(unittest.TestCase):
    def setUp(self):
        self.publisher = load_publisher()
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.repo = self.base / "repo"
        self.repo.mkdir()
        self.manifest = b'{"format": 1, "name": "EmblemWeave", "start": {"program": ["EmblemWeave"]}}\n'
        (self.repo / "recomplauncher.json").write_bytes(self.manifest)
        self.saved_root = self.publisher.ROOT
        self.publisher.ROOT = self.repo

    def tearDown(self):
        self.publisher.ROOT = self.saved_root
        self.temp.cleanup()

    def check(self, archive: Path) -> str:
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            with self.assertRaises(SystemExit) as caught:
                self.publisher.check_recomplauncher(archive)
        self.assertEqual(caught.exception.code, 1)
        return err.getvalue()

    def test_an_archive_with_the_repository_manifest_passes(self):
        archive = self.base / ARCHIVE
        write_archive(archive, self.manifest)
        self.publisher.check_recomplauncher(archive)

    def test_an_archive_without_the_manifest_is_refused(self):
        archive = self.base / ARCHIVE
        write_archive(archive, None)
        said = self.check(archive)
        self.assertIn(f"{TOP}/recomplauncher.json", said)

    def test_an_archive_with_another_manifest_is_refused(self):
        archive = self.base / ARCHIVE
        write_archive(archive, b'{"format": 1, "name": "Old"}\n')
        said = self.check(archive)
        self.assertIn("differs", said)

    def test_an_archive_with_a_schema_invalid_manifest_is_refused(self):
        archive = self.base / ARCHIVE
        invalid = b'{"format": 1, "name": "EmblemWeave", "start": {"program": ["EmblemWeave"]}, "inputs": [{}]}\n'
        self.manifest = invalid
        (self.repo / "recomplauncher.json").write_bytes(invalid)
        write_archive(archive, invalid)
        said = self.check(archive)
        self.assertIn("RecompLauncher schema", said)
        self.assertIn("inputs", said)

    def test_an_archive_whose_startup_target_is_missing_is_refused(self):
        archive = self.base / ARCHIVE
        missing = b'{"format": 1, "name": "EmblemWeave", "start": {"program": ["MissingGame"]}}\n'
        self.manifest = missing
        (self.repo / "recomplauncher.json").write_bytes(missing)
        write_archive(archive, missing)
        said = self.check(archive)
        self.assertIn("none of start.program", said)


if __name__ == "__main__":
    unittest.main()
