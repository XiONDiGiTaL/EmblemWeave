#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Regression tests for validate_cache.py.

Run from the repository root:

    python -m unittest discover -s engine/fefw-recomp/tools/shaders/scripts \
        -p 'test_validate_cache.py' -v

The tests use a temporary cache and mock spirv-val, so no Vulkan SDK or
generated shader cache is needed.
"""
from __future__ import annotations

import io
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))
import validate_cache  # noqa: E402

FAILURE_HEADER = "hash\tstage\tkind\tvalidator_exit\tvalidator_output"


class ValidateCacheRegressionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.cache = Path(self.temp.name) / "spirv"
        self.cache.mkdir()

    def write_results(self, rows):
        lines = ["hash\tstage\tstatus"]
        lines.extend("\t".join(row) for row in rows)
        (self.cache / "results.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8")

    def write_spv(self, shader_hash, data=b"valid"):
        (self.cache / f"{shader_hash}.spv").write_bytes(data)

    def fake_validator(self, command, **_kwargs):
        if "--version" in command:
            return subprocess.CompletedProcess(command, 0, "fake spirv-val 1.0\n", "")
        module = Path(command[-1])
        if module.read_bytes() == b"invalid":
            return subprocess.CompletedProcess(command, 1, "", "error: invalid module\n")
        return subprocess.CompletedProcess(command, 0, "", "")

    def run_validator(self):
        stdout = io.StringIO()
        stderr = io.StringIO()
        with mock.patch.object(validate_cache.subprocess, "run", side_effect=self.fake_validator), \
                redirect_stdout(stdout), redirect_stderr(stderr):
            status = validate_cache.main([
                "--cache", str(self.cache),
                "--spirv-val", sys.executable,
                "--jobs", "1",
            ])
        return status, stdout.getvalue(), stderr.getvalue()

    def summary(self):
        return (self.cache / "validation-summary.txt").read_text(encoding="utf-8")

    def failures(self):
        return (self.cache / "validation-failures.tsv").read_text(encoding="utf-8")

    def test_check_validator_without_a_cache(self):
        output = io.StringIO()
        with redirect_stdout(output):
            status = validate_cache.main(["--check-validator", "--spirv-val", sys.executable])
        self.assertEqual(status, 0)
        self.assertEqual(output.getvalue().strip(), sys.executable)

    def test_check_validator_reports_missing_tools(self):
        error = io.StringIO()
        with mock.patch.object(validate_cache, "resolve_validator", return_value=None), \
                redirect_stderr(error):
            self.assertEqual(validate_cache.main(["--check-validator"]), 2)
        self.assertIn("install spirv-tools", error.getvalue())

    def test_valid_cache_passes(self):
        self.write_results([("aaaa", "fragment", "ok")])
        self.write_spv("aaaa")

        status, stdout, stderr = self.run_validator()

        self.assertEqual(status, 0, stdout + stderr)
        self.assertIn("passed: 1", self.summary())
        self.assertIn("failed: 0", self.summary())
        self.assertNotIn("FAIL ", stdout)
        self.assertEqual(self.failures().strip(), FAILURE_HEADER)

    def test_missing_module_fails(self):
        self.write_results([("aaaa", "fragment", "ok")])

        status, stdout, stderr = self.run_validator()

        self.assertEqual(status, 1, stdout + stderr)
        self.assertIn("missing_spv: 1", self.summary())
        self.assertIn("FAIL missing-spv aaaa", stdout)
        self.assertIn("missing-spv", self.failures())

    def test_extra_module_fails(self):
        self.write_results([("aaaa", "fragment", "ok")])
        self.write_spv("aaaa")
        self.write_spv("bbbb")

        status, stdout, stderr = self.run_validator()

        self.assertEqual(status, 1, stdout + stderr)
        self.assertIn("extra_spv: 1", self.summary())
        self.assertIn("checked: 2", self.summary())
        self.assertIn("FAIL extra-spv bbbb", stdout)
        self.assertIn("extra-spv", self.failures())

    def test_invalid_module_fails(self):
        self.write_results([("aaaa", "fragment", "ok")])
        self.write_spv("aaaa", b"invalid")

        status, stdout, stderr = self.run_validator()

        self.assertEqual(status, 1, stdout + stderr)
        self.assertIn("failed: 1", self.summary())
        self.assertIn("FAIL spirv-val aaaa", stdout)
        self.assertIn("error: invalid module", self.failures())


if __name__ == "__main__":
    unittest.main()
