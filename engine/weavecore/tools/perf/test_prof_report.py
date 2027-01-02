# SPDX-License-Identifier: GPL-3.0-or-later
"""Focused tests for prof_report.py. Run: python -m unittest discover tools/perf -p 'test_prof_report.py'"""
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import prof_report as report


FIXTURE = """# sampling profiler, 200 Hz
# samples 10, waiting 4
BENCH;nvn-render;outer;mid;leaf 6
BENCH;nvn-render;outer;mid;[wait] 4
STARTUP;main;outer;boot 5
STARTUP;main;outer;[wait] 2
"""


class ProfReportTests(unittest.TestCase):
    def test_summary_separates_waiting_and_running(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "samples.folded"
            path.write_text(FIXTURE, encoding="utf-8")
            data = report.build_report(path, label_filter="BENCH")
            self.assertEqual(data["samples"], {"running": 6, "waiting": 4, "total": 10, "wait_pct": 40.0})
            self.assertEqual(data["labels"]["BENCH"], {"running": 6, "waiting": 4, "total": 10})
            self.assertEqual(data["top_self"][0]["frame"], "leaf")
            self.assertEqual(data["top_self"][0]["weight"], 6)
            self.assertEqual(data["top_inclusive"][0]["weight"], 6)
            self.assertEqual(data["threads"][0]["thread"], "nvn-render")

    def test_no_label_filter_keeps_all_labels(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "samples.folded"
            path.write_text(FIXTURE, encoding="utf-8")
            data = report.build_report(path)
            self.assertEqual(data["samples"]["running"], 11)
            self.assertEqual(data["samples"]["waiting"], 6)
            self.assertEqual(set(data["labels"]), {"BENCH", "STARTUP"})
            text = report.render_text(data)
            self.assertIn("all labels", text)
            self.assertIn("nvn-render", text)

    def test_thread_filter_and_empty_file(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "samples.folded"
            path.write_text(FIXTURE, encoding="utf-8")
            data = report.build_report(path, thread_filter="main")
            self.assertEqual(data["samples"]["running"], 5)
            self.assertEqual(data["samples"]["waiting"], 2)
            path.write_text("", encoding="utf-8")
            data = report.build_report(path)
            self.assertEqual(data["samples"]["total"], 0)
            self.assertEqual(data["top_self"], [])


if __name__ == "__main__":
    unittest.main()
