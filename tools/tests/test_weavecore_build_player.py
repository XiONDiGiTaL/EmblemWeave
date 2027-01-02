"""The player build check must keep a branded weavecore.exe current when the build stamp matches.

Stage 5 of the EmblemWeave player build brands weavecore.exe after weavecore_build.py returns, so the bytes on disk
differ from the exe_sha256 recorded in done.json. `--emblemweave --check` must compare the build stamp
(release tools, prepared ExeFS and hook sites) and ignore the exe hash; otherwise every second build lifts and
compiles again.
"""

from __future__ import annotations

import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
import warnings
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "engine" / "weavecore" / "game-build" / "release" / "weavecore_build.py"


def load_script():
    spec = importlib.util.spec_from_file_location("weavecore_build_for_test", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class PlayerBuildCheckTests(unittest.TestCase):
    """A release-install layout with its own tools, prepared ExeFS, hook sites and output folder."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        self.module = load_script()

        # Copy the script where the release package keeps it (tools/build/weavecore_build.py). The script then
        # resolves RECOMP to <base>/recomp and SDK to tools/build/sdk by itself.
        self.script = self.base / "tools" / "build" / "weavecore_build.py"
        self.script.parent.mkdir(parents=True)
        shutil.copyfile(SCRIPT, self.script)

        self.recomp = self.base / "recomp"
        for rel in self.module.LIFTER:
            path = self.recomp / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"lifter source {rel}\n", encoding="utf-8")

        self.sdk = self.script.parent / "sdk"
        self.sdk.mkdir(parents=True)
        for name in self.module.SDK_FILES:
            (self.sdk / name).write_bytes(f"sdk source {name}\n".encode())
        (self.sdk / "weavecore.lib").write_bytes(b"prebuilt runtime library\n")

        self.sites = self.base / "prepared.sites"
        self.sites.write_bytes(b"# hook sites\n0x7100000000 site\n")

        self.exefs = self.base / "game" / "dump" / "exefs"
        self.exefs.mkdir(parents=True)
        for name in self.module.EMBLEMWAVE_MODULES:
            self.exefs.joinpath(name).write_bytes(b"NSO0" + name.encode() + b"\n")

        self.work = self.base / "build" / "weavecore" / "player"
        self.work.mkdir(parents=True)
        release = self.base / "build" / "weavecore" / "release"
        release.mkdir(parents=True)
        self.out = release / "weavecore.exe"
        self.out.write_bytes(b"MZ built by weavecore_build.py\n")

        # Stamp the fixtures the same way the build script does, then write the build record that stage 3
        # leaves behind. The exe hash is the unbranded file, as after a real first build.
        self.module.RECOMP = str(self.recomp)
        self.module.SDK = str(self.sdk)
        self.module.SITES = str(self.sites)
        self.module.ZIG = str(self.base / "zig.exe")
        # sites_hash in weavecore_build.py reads SITES with a plain open(); ignore the ResourceWarning it raises here.
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", ResourceWarning)
            stamp = self.module.emblemweave_stamp(str(self.exefs), "fma")
        self.done = self.work / "done.json"
        self.done.write_text(
            json.dumps(
                {
                    "format": self.module.FORMAT,
                    "mode": "emblemweave",
                    "stamp": stamp,
                    "exe_sha256": self.module.sha256(str(self.out)),
                    "seconds": {"verify": 0.0, "lift": 0.0, "compile": 0.0, "link": 0.0},
                    "finished": "2026-12-24 00:00:00",
                }
            ),
            encoding="utf-8",
        )

    def tearDown(self):
        self._tmp.cleanup()

    def run_check(self, cpu: str = "fma") -> tuple[int, dict, str]:
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                str(self.script),
                "--emblemweave",
                "--check",
                "--exefs",
                str(self.exefs),
                "--sites",
                str(self.sites),
                "--out",
                str(self.out),
                "--work",
                str(self.work),
                "--zig",
                str(self.base / "zig.exe"),
                "--cpu",
                cpu,
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
        )
        lines = [line for line in result.stdout.splitlines() if line.strip()]
        self.assertTrue(lines, f"no output from --check (stderr: {result.stderr})")
        return result.returncode, json.loads(lines[-1]), result.stdout

    def test_stage_five_branding_does_not_make_the_second_build_stale(self):
        done = json.loads(self.done.read_text(encoding="utf-8"))
        # Stage 5 brands weavecore.exe after the script returns: the file changes, done.json does not.
        self.out.write_bytes(b"MZ branded by EmblemWeave: icon, version and manifest\n")
        self.assertNotEqual(
            done["exe_sha256"],
            self.module.sha256(str(self.out)),
            "the fixture must change the executable the way branding does",
        )
        code, report, output = self.run_check()
        self.assertEqual(code, 0, report)
        self.assertTrue(report["current"], report)
        # The launcher skips lift and compile only when this exact token is in the check output.
        self.assertIn('"current": true', output)

    def test_a_changed_prepared_exefs_is_still_stale(self):
        self.out.write_bytes(b"MZ branded by EmblemWeave\n")
        self.exefs.joinpath("main").write_bytes(b"NSO0 main with another patch\n")
        code, report, output = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)
        self.assertIn('"current": false', output)

    def test_a_changed_hook_site_file_is_still_stale(self):
        self.sites.write_bytes(b"# hook sites\n0x7100000000 changed\n")
        code, report, _ = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)

    def test_a_missing_or_corrupt_build_record_or_output_is_not_reused(self):
        self.done.write_text("{not json", encoding="utf-8")
        code, report, _ = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)
        self.done.unlink()
        code, report, _ = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)

    def test_missing_cached_output_is_rebuilt(self):
        self.out.unlink()
        code, report, _ = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)
        self.assertIn("not built yet", report["reason"])

    def test_changed_runtime_or_cpu_configuration_is_not_reused(self):
        (self.sdk / "weavecore_fma.c").write_bytes(b"changed sdk source\n")
        code, report, _ = self.run_check()
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)
        (self.sdk / "weavecore_fma.c").write_bytes(b"sdk source weavecore_fma.c\n")
        code, report, _ = self.run_check()
        self.assertEqual(code, 0, report)
        self.assertTrue(report["current"], report)
        code, report, _ = self.run_check("compat")
        self.assertEqual(code, 3, report)
        self.assertFalse(report["current"], report)


if __name__ == "__main__":
    unittest.main()
