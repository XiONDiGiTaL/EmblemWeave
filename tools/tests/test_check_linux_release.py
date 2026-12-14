"""The release check that ties a Linux manifest to the archive and commit it names."""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("check_linux_release", ROOT / "tools" / "check_linux_release.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)

ARCHIVE = "EmblemWeave-v0.1.47-linux-x64.tar.gz"
SHA = "a" * 64
COMMIT = "b" * 40


def manifest(**over) -> dict:
    doc = {
        "kind": "emblemweave-release-manifest",
        "schema": 2,
        "version": "0.1.47",
        "target": "linux-x64",
        "source": {"commit": COMMIT},
        "build": {"launcher": {"commit": COMMIT}},
        "archive": {"name": ARCHIVE, "sha256": SHA, "size": 175705034},
    }
    for key, value in over.items():
        doc[key] = value
    return doc


class CheckLinuxReleaseTests(unittest.TestCase):
    """A manifest must name the uploaded archive, its hash, and the commit the release came from."""

    def run_check(self, doc: dict, **args) -> int:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "release-manifest-linux.json"
            path.write_text(json.dumps(doc), encoding="utf-8")
            argv = ["--manifest", str(path), "--archive", ARCHIVE, "--sha256", SHA, "--commit", COMMIT]
            for key, value in args.items():
                argv += [f"--{key.replace('_', '-')}", value]
            return check.main(argv)

    def test_a_matching_manifest_passes(self):
        self.assertEqual(self.run_check(manifest()), 0)

    def test_another_archive_name_fails(self):
        doc = manifest()
        doc["archive"]["name"] = "EmblemWeave-v0.1.46-linux-x64.tar.gz"
        self.assertEqual(self.run_check(doc), 1)

    def test_another_sha256_fails(self):
        doc = manifest()
        doc["archive"]["sha256"] = "c" * 64
        self.assertEqual(self.run_check(doc), 1)

    def test_a_sha256_that_is_not_a_hash_is_refused(self):
        self.assertEqual(self.run_check(manifest(), sha256="not-a-hash"), 2)

    def test_another_source_commit_fails(self):
        doc = manifest()
        doc["source"]["commit"] = "d" * 40
        self.assertEqual(self.run_check(doc), 1)

    def test_another_launcher_commit_fails(self):
        doc = manifest()
        doc["build"]["launcher"]["commit"] = "e" * 40
        self.assertEqual(self.run_check(doc), 1)

    def test_missing_commit_fields_fail(self):
        doc = manifest()
        doc["source"].pop("commit")
        doc["build"]["launcher"].pop("commit")
        self.assertEqual(self.run_check(doc), 1)

    def test_a_manifest_that_is_not_json_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "release-manifest-linux.json"
            path.write_text("not json", encoding="utf-8")
            code = check.main(["--manifest", str(path), "--archive", ARCHIVE, "--sha256", SHA, "--commit", COMMIT])
        self.assertEqual(code, 1)


if __name__ == "__main__":
    unittest.main()
