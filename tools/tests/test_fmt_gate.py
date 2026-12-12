#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for the changed-lines rustfmt gate."""

from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import check_fmt_added  # noqa: E402


class Ranges(unittest.TestCase):
    def test_ranges_that_share_a_line_overlap(self):
        self.assertTrue(check_fmt_added.overlaps([(10, 12)], [(12, 14)]))
        self.assertTrue(check_fmt_added.overlaps([(10, 20)], [(15, 16)]))

    def test_ranges_that_touch_but_do_not_share_a_line_do_not_overlap(self):
        self.assertFalse(check_fmt_added.overlaps([(10, 11)], [(12, 14)]))
        self.assertFalse(check_fmt_added.overlaps([(10, 20)], [(21, 30)]))

    def test_an_added_hunk_is_read_from_the_new_file(self):
        diff = "@@ -0,0 +1,3 @@\n+a\n+b\n+c\n"
        self.assertEqual(check_fmt_added.parse_added_ranges(diff), [(1, 3)])

    def test_a_rewritten_line_is_found(self):
        self.assertEqual(check_fmt_added.changed_lines(["a", "b", "c"], ["a", "B", "c"]), [(2, 2)])

    def test_a_removed_line_is_found(self):
        self.assertEqual(check_fmt_added.changed_lines(["a", "b"], ["a"]), [(2, 2)])

    def test_identical_lines_change_nothing(self):
        self.assertEqual(check_fmt_added.changed_lines(["a", "b"], ["a", "b"]), [])


@unittest.skipUnless(shutil.which("rustfmt") and shutil.which("git"), "needs rustfmt and git")
class EndToEnd(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="ew-fmt-gate-"))
        self.addCleanup(lambda: shutil.rmtree(self.dir, ignore_errors=True))
        self.git("init", "-q", ".")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "test@example.com")
        # The first line already carries spacing rustfmt would change: it is
        # old code, and the gate must leave it alone.
        self.write("fn  main() {\n    let x = 1;\n}\n")
        self.git("add", "a.rs")
        self.git("commit", "-qm", "base")

    def git(self, *args):
        subprocess.run(("git",) + args, cwd=self.dir, check=True, capture_output=True, text=True)

    def write(self, text):
        (self.dir / "a.rs").write_text(text, encoding="utf-8")

    def check(self, base):
        return subprocess.run(
            (sys.executable, str(TOOLS / "check_fmt_added.py"), base),
            cwd=self.dir,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )

    def test_a_badly_formatted_added_line_is_refused(self):
        self.write("fn  main() {\n    let x = 1;\n    let  y=2;\n}\n")
        result = self.check("HEAD")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("which this change adds", result.stdout)

    def test_a_formatted_added_line_passes_next_to_old_code(self):
        self.write("fn  main() {\n    let x = 1;\n    let y = 2;\n}\n")
        result = self.check("HEAD")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_file_that_declares_a_module_child_is_still_checked(self):
        # A bin root like main.rs names its children; the copy rustfmt sees is
        # alone in a temporary folder, so it must not try to load them.
        self.write("fn  main() {\n    let x = 1;\n    let y = 2;\n}\n\nmod child;\n")
        result = self.check("HEAD")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
