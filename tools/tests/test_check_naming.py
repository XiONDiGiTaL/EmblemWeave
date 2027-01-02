# SPDX-License-Identifier: GPL-3.0-only
"""Tests for the EmblemWeave / WeaveCore naming check."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import check_naming  # noqa: E402


class NamingCheckTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.addCleanup(self.temp.cleanup)
        self.allow_temp = tempfile.TemporaryDirectory()
        self.allow_root = Path(self.allow_temp.name)
        self.allow_count = 0
        self.addCleanup(self.allow_temp.cleanup)

    def write_allowlist(self, data: dict) -> Path:
        self.allow_count += 1
        path = self.allow_root / f"allow-{self.allow_count}.json"
        path.write_text(json.dumps(data), encoding="utf-8")
        return path

    def write(self, rel: str, text: str) -> Path:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def test_current_repository_passes(self) -> None:
        violations, checked = check_naming.scan(ROOT)
        self.assertEqual(violations, [])
        self.assertGreater(checked, 100)

    def test_new_legacy_identifier_is_reported_with_file_and_line(self) -> None:
        self.write("src/module.c", "int ok = 1;\nconst char* name = \"fefw_cache\";\n")
        allow = self.write_allowlist({"schema": 1, "exclude": [], "allow": [], "allow_paths": []})
        violations, _ = check_naming.scan(self.root, allow)
        self.assertEqual(len(violations), 1)
        self.assertIn("src/module.c:2:", violations[0])
        self.assertIn("'fefw'", violations[0])
        self.assertIn("docs/NAMING.md", violations[0])

    def test_allow_entry_covers_only_its_matching_line(self) -> None:
        self.write(
            "src/module.c",
            "// compatibility: legacy fefw.ini is read first\nconst char* name = \"fefw_cache\";\n",
        )
        allow = self.write_allowlist({
            "schema": 1,
            "exclude": [],
            "allow": [{"path": "src/module.c", "match": "legacy fefw\\.ini", "reason": "migration test"}],
            "allow_paths": [],
        })
        violations, _ = check_naming.scan(self.root, allow)
        self.assertEqual(len(violations), 1)
        self.assertIn("src/module.c:2:", violations[0])

    def test_excluded_historical_path_is_ignored(self) -> None:
        self.write("docs/evidence/old.log", "fefw run\n")
        self.write("docs/changelog/0.1.0.md", "fefw-recomp release\n")
        allow = self.write_allowlist({
            "schema": 1,
            "exclude": [
                {"path": "docs/evidence/**", "reason": "historical"},
                {"path": "docs/changelog/**", "reason": "historical"},
            ],
            "allow": [],
            "allow_paths": [],
        })
        violations, _ = check_naming.scan(self.root, allow)
        self.assertEqual(violations, [])

    def test_legacy_path_name_requires_allow_paths(self) -> None:
        self.write("tools/fefw_helper.py", "print('ok')\n")
        empty = self.write_allowlist({"schema": 1, "exclude": [], "allow": [], "allow_paths": []})
        violations, _ = check_naming.scan(self.root, empty)
        self.assertTrue(any("legacy path name" in item for item in violations))
        allowed = self.write_allowlist({
            "schema": 1,
            "exclude": [],
            "allow": [],
            "allow_paths": [{"path": "tools/fefw_helper.py", "reason": "dated fixture"}],
        })
        violations, _ = check_naming.scan(self.root, allowed)
        self.assertEqual(violations, [])

    def test_clean_names_pass(self) -> None:
        self.write("src/module.c", "const char* engine = \"weavecore\";\n")
        allow = self.write_allowlist({"schema": 1, "exclude": [], "allow": [], "allow_paths": []})
        violations, checked = check_naming.scan(self.root, allow)
        self.assertEqual(violations, [])
        self.assertEqual(checked, 1)

    def test_allowlist_requires_reason_and_valid_regex(self) -> None:
        missing_reason = self.write_allowlist({
            "schema": 1,
            "exclude": [],
            "allow": [{"path": "src/module.c", "match": "fefw", "reason": ""}],
            "allow_paths": [],
        })
        with self.assertRaises(ValueError):
            check_naming.scan(self.root, missing_reason)
        bad_regex = self.write_allowlist({
            "schema": 1,
            "exclude": [],
            "allow": [{"path": "src/module.c", "match": "(", "reason": "bad"}],
            "allow_paths": [],
        })
        with self.assertRaises(ValueError):
            check_naming.scan(self.root, bad_regex)


if __name__ == "__main__":
    unittest.main()
