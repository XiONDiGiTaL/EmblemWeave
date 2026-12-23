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
APPIMAGE = "EmblemWeave-v0.1.47-x86_64.AppImage"
ZSYNC = APPIMAGE + ".zsync"
APP_SHA = "c" * 64
ZSYNC_SHA = "d" * 64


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

    def test_appimage_assets_matching_the_manifest_pass(self):
        doc = manifest()
        doc["appimage"] = {
            "name": APPIMAGE,
            "sha256": APP_SHA,
            "size": 207432184,
            "recomplauncher": "recomplauncher.json",
            "bundled_libraries": {"libxkbcommon.so.0": "e" * 64, "libdav1d.so.7": "f" * 64},
            "update_information": "gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync",
            "zsync": {"name": ZSYNC, "sha256": ZSYNC_SHA, "size": 354757},
        }
        self.assertEqual(
            self.run_check(doc, appimage=APPIMAGE, appimage_sha256=APP_SHA, zsync=ZSYNC, zsync_sha256=ZSYNC_SHA),
            0,
        )
        # A manifest that records an AppImage cannot pass unless the release's AppImage assets are checked with it.
        self.assertEqual(self.run_check(doc), 1)
        self.assertEqual(self.run_check(doc, appimage=APPIMAGE, appimage_sha256=APP_SHA), 1)

    def test_appimage_hash_mismatch_fails(self):
        doc = manifest()
        doc["appimage"] = {
            "name": APPIMAGE,
            "sha256": APP_SHA,
            "bundled_libraries": {"libdav1d.so.7": "f" * 64},
            "update_information": "gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync",
            "zsync": {"name": ZSYNC, "sha256": ZSYNC_SHA},
        }
        args = dict(appimage=APPIMAGE, appimage_sha256=APP_SHA, zsync=ZSYNC, zsync_sha256=ZSYNC_SHA)
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **args), 0)
        wrong_app = dict(args, appimage_sha256="1" * 64)
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **wrong_app), 1)
        wrong_zsync = dict(args, zsync_sha256="2" * 64)
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **wrong_zsync), 1)
        stale_name = dict(args, appimage="EmblemWeave-v0.1.46-x86_64.AppImage")
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **stale_name), 1)
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), appimage_sha256="not-a-hash"), 2)

    def test_appimage_manifest_without_bundled_dav1d_fails(self):
        """An AppImage built without the bundled AV1 decoder crashes in the Obelisk Chamber (#177)."""
        doc = manifest()
        doc["appimage"] = {
            "name": APPIMAGE,
            "sha256": APP_SHA,
            "bundled_libraries": {"libxkbcommon.so.0": "e" * 64},
            "update_information": "gh-releases-zsync|XiONDiGiTaL|EmblemWeave|latest-all|EmblemWeave-*-x86_64.AppImage.zsync",
            "zsync": {"name": ZSYNC, "sha256": ZSYNC_SHA},
        }
        args = dict(appimage=APPIMAGE, appimage_sha256=APP_SHA, zsync=ZSYNC, zsync_sha256=ZSYNC_SHA)
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **args), 1)
        doc["appimage"]["bundled_libraries"]["libdav1d.so.7"] = "not-a-hash"
        self.assertEqual(self.run_check(manifest(appimage=doc["appimage"]), **args), 1)

    def test_appimage_assets_without_an_appimage_entry_in_the_manifest_fail(self):
        self.assertEqual(
            self.run_check(manifest(), appimage=APPIMAGE, appimage_sha256=APP_SHA, zsync=ZSYNC, zsync_sha256=ZSYNC_SHA),
            1,
        )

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
