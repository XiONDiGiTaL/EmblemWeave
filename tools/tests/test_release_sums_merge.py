"""Merging keeps the checksum lines a job does not build."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path
import tempfile

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("release_sums", ROOT / "tools" / "release_sums.py")
release_sums = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(release_sums)

SHA_MINE = "a" * 64
SHA_LINUX = "b" * 64
SHA_MANIFEST = "c" * 64


class MergeTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        base = Path(self._tmp.name)
        self.base = base
        self.sums = base / "SHA256SUMS"
        self.keep = base / "SHA256SUMS.on-release"
        self.zip = base / "EmblemWeave-v0.1.47-windows-x64.zip"
        self.manifest = base / "release-manifest.json"
        self.zip.write_bytes(b"zip")
        self.manifest.write_bytes(b"manifest")

    def tearDown(self):
        self._tmp.cleanup()

    def write_keep(self, *lines: str):
        self.keep.write_text("".join(line + "\n" for line in lines), encoding="ascii")

    def kept(self) -> list[str]:
        return [line.split(" *", 1)[1] for line in self.sums.read_text(encoding="ascii").splitlines()]

    def test_the_linux_lines_survive_a_windows_upload(self):
        self.write_keep(
            f"{SHA_MINE} *EmblemWeave-v0.1.47-windows-x64.zip",
            f"{SHA_LINUX} *EmblemWeave-v0.1.47-linux-x64.tar.gz",
            f"{SHA_MANIFEST} *release-manifest-linux.json",
        )
        copied = release_sums.merge(self.sums, [self.zip, self.manifest], keep=self.keep)
        self.assertEqual(copied, ["EmblemWeave-v0.1.47-linux-x64.tar.gz", "release-manifest-linux.json"])
        lines = self.sums.read_text(encoding="ascii").splitlines()
        self.assertIn(f"{SHA_LINUX} *EmblemWeave-v0.1.47-linux-x64.tar.gz", lines)
        self.assertIn(f"{SHA_MANIFEST} *release-manifest-linux.json", lines)
        self.assertEqual(self.kept().count("EmblemWeave-v0.1.47-windows-x64.zip"), 1)

    def test_this_run_hash_replaces_the_one_on_the_release(self):
        self.write_keep(
            f"{SHA_MINE} *EmblemWeave-v0.1.47-windows-x64.zip",
            f"{SHA_LINUX} *EmblemWeave-v0.1.47-linux-x64.tar.gz",
        )
        release_sums.merge(self.sums, [self.zip, self.manifest], keep=self.keep)
        lines = self.sums.read_text(encoding="ascii").splitlines()
        self.assertNotIn(f"{SHA_MINE} *EmblemWeave-v0.1.47-windows-x64.zip", lines)
        self.assertIn(f"{release_sums.sha256_file(self.zip)} *EmblemWeave-v0.1.47-windows-x64.zip", lines)

    def test_the_result_passes_verify_for_this_run_and_keeps_the_rest(self):
        self.write_keep(f"{SHA_LINUX} *EmblemWeave-v0.1.47-linux-x64.tar.gz")
        release_sums.merge(self.sums, [self.zip, self.manifest], keep=self.keep)
        self.assertEqual(sorted(self.kept()), sorted([
            "EmblemWeave-v0.1.47-windows-x64.zip",
            "release-manifest.json",
            "EmblemWeave-v0.1.47-linux-x64.tar.gz",
        ]))

    def test_a_checksum_file_that_lists_itself_is_refused(self):
        self.write_keep(f"{SHA_LINUX} *SHA256SUMS")
        with self.assertRaises(release_sums.SumsError):
            release_sums.merge(self.sums, [self.zip], keep=self.keep)

    def test_a_missing_keep_file_is_an_error(self):
        with self.assertRaises(release_sums.SumsError):
            release_sums.merge(self.sums, [self.zip], keep=self.keep)

    def test_an_unsafe_keep_line_is_an_error(self):
        self.keep.write_text(f"{SHA_LINUX} *../escape.tar.gz\n", encoding="ascii")
        with self.assertRaises(release_sums.SumsError):
            release_sums.merge(self.sums, [self.zip], keep=self.keep)


if __name__ == "__main__":
    unittest.main()
