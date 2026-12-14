"""The site stamp must never move docs/ back to an older release."""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("stamp_site", ROOT / "tools" / "stamp_site.py")
stamp_site = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(stamp_site)

INDEX = """<!doctype html>
<html>
<link rel="stylesheet" href="site.css?v=0.1.46" id="site-css">
<span class="build" id="version">v0.1.46</span>
<li id="badge-release">release 0.1.46</li>
<a class="btn primary" id="download" href="https://example.invalid/old.zip">Get</a>
<script src="site.js?v=0.1.46"></script>
</html>
"""


class StampSiteTests(unittest.TestCase):
    """A page that already names a newer release is left as it is."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        base = Path(self._tmp.name)
        self.index = base / "index.html"
        self.release = base / "release.json"
        self.index.write_text(INDEX, encoding="utf-8")
        self.write_release("0.1.46")

    def tearDown(self):
        self._tmp.cleanup()

    def write_release(self, version: str):
        self.release.write_text(
            json.dumps({"version": version, "tag": f"v{version}", "download": "x", "repo": "y"}), encoding="utf-8"
        )

    def stamp(self, version: str):
        stamp_site.stamp(self.index, self.release, version, f"v{version}", f"https://example.invalid/{version}.zip")

    def test_a_newer_version_is_stamped(self):
        self.stamp("0.1.47")
        self.assertEqual(json.loads(self.release.read_text(encoding="utf-8"))["version"], "0.1.47")
        self.assertIn("v0.1.47", self.index.read_text(encoding="utf-8"))

    def test_the_same_version_is_stamped_again(self):
        self.stamp("0.1.46")
        self.assertEqual(json.loads(self.release.read_text(encoding="utf-8"))["version"], "0.1.46")

    def test_an_older_version_is_refused_and_nothing_changes(self):
        html_before = self.index.read_text(encoding="utf-8")
        json_before = self.release.read_text(encoding="utf-8")
        with self.assertRaises(SystemExit) as raised:
            self.stamp("0.1.45")
        self.assertIn("already names 0.1.46, which is newer", str(raised.exception))
        self.assertEqual(self.index.read_text(encoding="utf-8"), html_before, "the page is untouched")
        self.assertEqual(self.release.read_text(encoding="utf-8"), json_before, "release.json is untouched")

    def test_a_missing_release_json_is_stamped(self):
        self.release.unlink()
        self.stamp("0.1.47")
        self.assertEqual(json.loads(self.release.read_text(encoding="utf-8"))["version"], "0.1.47")

    def test_a_release_json_without_a_version_is_stamped(self):
        self.release.write_text("{}", encoding="utf-8")
        self.stamp("0.1.47")
        self.assertEqual(json.loads(self.release.read_text(encoding="utf-8"))["version"], "0.1.47")

    def test_versions_compare_as_numbers(self):
        self.assertEqual(stamp_site.version_key("0.1.9"), (0, 1, 9))
        self.assertLess(stamp_site.version_key("0.1.9"), stamp_site.version_key("0.1.10"))
        self.assertIsNone(stamp_site.version_key(""))


if __name__ == "__main__":
    unittest.main()
