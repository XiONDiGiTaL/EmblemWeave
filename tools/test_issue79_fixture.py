#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for tools/issue79_fixture.py: the safety refusals, the per-row layout, and --verify's drift checks.

Run from the repository root:  python -m unittest tools.test_issue79_fixture -v
Every test works in a temporary directory; none reads a live save.
"""
from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load_harness():
    spec = importlib.util.spec_from_file_location("issue79_fixture", HERE / "issue79_fixture.py")
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


h = load_harness()
DEFAULT_USER = h.DEFAULT_USER


def make_source(root: Path) -> Path:
    source = root / "source"
    slot = source / "account" / DEFAULT_USER / "000"
    slot.mkdir(parents=True)
    (slot / "000.bin").write_bytes(b"SAVE-PROGRESS-v1\n")
    (slot / "header.bin").write_bytes(b"HDR-2\n")
    (source / "account" / f"{DEFAULT_USER}.meta").write_text('{"size":4194304,"journal":1048576}\n', encoding="utf-8")
    return source


class FixtureHarness(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.source = make_source(self.root)
        self.live_root = self.root / "custom-install"
        self.live_root.mkdir()
        self._saved_env = {
            name: os.environ.get(name)
            for name in ("EMBLEMWEAVE_LIVE_ROOTS", "EMBLEMWEAVE_INSTALL_DIR")
        }
        for name in self._saved_env:
            os.environ.pop(name, None)

    def tearDown(self) -> None:
        for name, value in self._saved_env.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        self.tmp.cleanup()

    def run_main(self, *args: str) -> tuple[int, str]:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            code = h.main(list(args))
        return code, buf.getvalue()

    def test_anchors_home_and_repo_root_are_refused_as_sources(self) -> None:
        for forbidden in (Path.home(), h.repo_root(), Path(self.root.anchor)):
            self.assertTrue(h.is_forbidden_source(forbidden), str(forbidden))

    def test_the_repository_data_folder_is_refused(self) -> None:
        self.assertTrue(h.is_forbidden_source(h.repo_root() / "data"))

    def test_configured_live_roots_are_refused_but_same_drive_sibling_is_allowed(self) -> None:
        live_source = make_source(self.live_root)
        self.assertTrue(h.is_forbidden_source(live_source, [self.live_root]))
        self.assertFalse(h.is_forbidden_source(self.source, [self.live_root]))
        self.assertTrue(h.is_forbidden_scratch(self.live_root / "run", [self.live_root]))
        self.assertFalse(h.is_forbidden_scratch(self.root / "run", [self.live_root]))

    def test_live_root_environment_and_install_dir_are_refused(self) -> None:
        live_source = make_source(self.live_root)
        os.environ["EMBLEMWEAVE_LIVE_ROOTS"] = os.pathsep.join([str(self.root / "other-live"), str(self.live_root)])
        self.assertTrue(h.is_forbidden_source(live_source))
        self.assertFalse(h.is_forbidden_source(self.source))
        os.environ.pop("EMBLEMWEAVE_LIVE_ROOTS")
        os.environ["EMBLEMWEAVE_INSTALL_DIR"] = str(self.live_root)
        self.assertTrue(h.is_forbidden_source(live_source))
        self.assertTrue(h.is_forbidden_scratch(self.live_root / "run"))

    def test_appdata_emblemweave_root_is_refused(self) -> None:
        saved = os.environ.get("APPDATA")
        os.environ["APPDATA"] = str(self.root / "roaming")
        try:
            self.assertTrue(h.is_forbidden_source(self.root / "roaming" / "EmblemWeave" / "save"))
        finally:
            if saved is None:
                os.environ.pop("APPDATA", None)
            else:
                os.environ["APPDATA"] = saved

    def test_cli_live_root_refuses_source_and_scratch_inside_it(self) -> None:
        live_source = make_source(self.live_root)
        code, out = self.run_main(
            "--source", str(live_source), "--scratch", str(self.root / "run"), "--rows", "22",
            "--live-root", str(self.live_root),
        )
        self.assertNotEqual(code, 0)
        self.assertIn("refused", out.lower())
        self.assertFalse((self.root / "run").exists())
        code, out = self.run_main(
            "--source", str(self.source), "--scratch", str(self.live_root / "run"), "--rows", "22",
            "--live-root", str(self.live_root),
        )
        self.assertNotEqual(code, 0)
        self.assertIn("scratch", out.lower())
        self.assertFalse((self.live_root / "run").exists())

    def test_cli_live_root_allows_an_unrelated_source_on_the_same_drive(self) -> None:
        scratch = self.root / "run"
        code, out = self.run_main(
            "--source", str(self.source), "--scratch", str(scratch), "--rows", "22",
            "--live-root", str(self.live_root),
        )
        self.assertEqual(code, 0, out)
        self.assertTrue((scratch / "run.json").is_file())

    def test_a_source_below_the_scratch_folder_is_refused(self) -> None:
        code, out = self.run_main("--source", str(self.source), "--scratch", str(self.source / "run"))
        self.assertNotEqual(code, 0)
        self.assertIn("scratch", out.lower())
        self.assertFalse((self.source / "run").exists())

    def test_a_symlink_in_the_source_is_refused(self) -> None:
        if not hasattr(os, "symlink"):
            self.skipTest("no symlinks on this host")
        link = self.source / "account" / "link"
        try:
            link.symlink_to(self.source / "account" / DEFAULT_USER, target_is_directory=True)
        except OSError:
            self.skipTest("symlinks need a privilege this account lacks")
        self.assertRaises(h.FixtureError, h.tree_manifest, self.source)

    def test_prepare_copies_every_row_and_leaves_the_source_alone(self) -> None:
        before = h.tree_manifest(self.source)
        scratch = self.root / "run"
        code, out = self.run_main("--source", str(self.source), "--scratch", str(scratch), "--rows", "16,17,19,20,22")
        self.assertEqual(code, 0, out)
        self.assertEqual(h.tree_manifest(self.source), before)   # source hashes unchanged
        for row in (16, 17, 19, 20, 22):
            info = json.loads((scratch / "run.json").read_text(encoding="utf-8"))["rows"][str(row)]
            self.assertTrue(Path(info["ini"]).is_file())
            self.assertIn("save_dir", Path(info["ini"]).read_text(encoding="utf-8"))

    def test_a_second_prepare_into_the_same_scratch_is_refused(self) -> None:
        scratch = self.root / "run"
        self.assertEqual(self.run_main("--source", str(self.source), "--scratch", str(scratch), "--rows", "22")[0], 0)
        code, out = self.run_main("--source", str(self.source), "--scratch", str(scratch), "--rows", "22")
        self.assertNotEqual(code, 0)
        self.assertIn("scratch is not empty", out.lower())

    def test_verify_reports_a_source_change_as_a_failure(self) -> None:
        scratch = self.root / "run"
        self.assertEqual(self.run_main("--source", str(self.source), "--scratch", str(scratch), "--rows", "22")[0], 0)
        # The game is supposed to write the fixture, never the source. Simulate a source write.
        (self.source / "account" / f"{DEFAULT_USER}.meta").write_text('{"size":1}\n', encoding="utf-8")
        code, out = self.run_main("--verify", str(scratch))
        self.assertNotEqual(code, 0)
        self.assertIn("source unchanged: no", out.lower())

    def test_verify_reports_fixture_writes_separately_from_source_writes(self) -> None:
        scratch = self.root / "run"
        self.assertEqual(self.run_main("--source", str(self.source), "--scratch", str(scratch), "--rows", "22")[0], 0)
        info = json.loads((scratch / "run.json").read_text(encoding="utf-8"))["rows"]["22"]
        (Path(info["active"]) / "account" / DEFAULT_USER / "000" / "000.bin").write_bytes(b"written by the game\n")
        code, out = self.run_main("--verify", str(scratch))
        self.assertEqual(code, 0, out)   # fixture writes are expected evidence, not a failure
        self.assertIn("source unchanged: yes", out)
        self.assertIn("changed: account/0100000000000000706d635257464546/000/000.bin", out)


if __name__ == "__main__":
    unittest.main()
