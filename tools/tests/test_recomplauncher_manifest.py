# SPDX-License-Identifier: GPL-3.0-only
"""The checked-in recomplauncher.json starts the real entry points and declares the mods folder the launcher uses."""

import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "recomplauncher.json"


class ManifestTests(unittest.TestCase):
    def setUp(self):
        self.manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))

    def test_start_program_names_only_entries_the_releases_carry(self):
        program = self.manifest["start"]["program"]
        # AppRun is the AppImage's internal entry point: naming it makes RecompLauncher warn about a developer tool.
        self.assertNotIn("AppRun", program)
        self.assertEqual(program[0], "EmblemWeave-x86_64.AppImage")
        self.assertIn("EmblemWeave", program)
        self.assertIn("EmblemWeave.exe", program)

    def test_mods_use_the_folder_loader_and_have_the_open_action(self):
        mods = self.manifest["mods"]
        self.assertEqual(mods["loader"], "folder")
        self.assertEqual(mods["stores"], {"gamebanana": 26274})
        self.assertLessEqual(len(mods["starts_with"]), 16)
        action = [a for a in self.manifest["actions"] if a["id"] == "mods"]
        self.assertEqual(len(action), 1, self.manifest["actions"])
        self.assertEqual(action[0]["label"], "Open Mods Folder")
        self.assertEqual(action[0]["open"], "mods")
        self.assertEqual(self.manifest["folders"]["mods"], [{"path": "{data}/play/mods"}])


if __name__ == "__main__":
    unittest.main()
