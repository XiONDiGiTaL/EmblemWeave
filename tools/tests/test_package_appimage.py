# SPDX-License-Identifier: GPL-3.0-only
"""Tests for the AppDir builder used by tools/package_appimage.py.

The full AppImage step needs appimagetool and a real engine binary; these tests cover the layout rules
that make the unpacked AppImage work: AppRun, relative links, the launcher location, the desktop entry
and recomplauncher.json, and the refusal to bundle libraries outside the C++ runtime allowlist.
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools import package_appimage as pai


def fake_stage(root: Path, version: str = "0.1.48-beta.1") -> Path:
    stage = root / f"EmblemWeave-v{version}-linux-x64"
    (stage / "engine" / "fefw-recomp" / "game-build" / "fefw" / "build" / "release").mkdir(parents=True)
    (stage / "engine" / "fefw-recomp" / "game-build" / "fefw" / "build" / "release" / "fefw").write_bytes(b"\x7fELF" + b"\0" * 64)
    (stage / "EmblemWeave").write_bytes(b"\x7fELF" + b"\0" * 64)
    (stage / "EmblemWeave").chmod(0o755)
    (stage / "recomplauncher.json").write_text(json.dumps({"format": 1, "name": "EmblemWeave"}) + "\n", encoding="utf-8")
    icons = stage / "share" / "icons" / "hicolor" / "256x256" / "apps"
    icons.mkdir(parents=True)
    (icons / "emblemweave.png").write_bytes(b"\x89PNG\r\n\x1a\n" + b"\0" * 16)
    (stage / "README-LINUX.txt").write_text("readme\n", encoding="utf-8")
    return stage


class AppDirTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.stage = fake_stage(self.root)
        self.appdir = self.root / "EmblemWeave.AppDir"
        patcher = mock.patch.object(pai, "ldd_resolved", return_value={})
        patcher.start()
        self.addCleanup(patcher.stop)

    def tearDown(self):
        self.tmp.cleanup()

    def test_appdir_layout_runs_from_apprun_and_keeps_links_relative(self):
        info = pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertFalse((self.appdir / "EmblemWeave").exists(), "the launcher moved to usr/bin")
        launcher = self.appdir / "usr" / "bin" / "emblemweave"
        self.assertTrue(launcher.is_file())
        self.assertTrue(os.access(launcher, os.X_OK))
        apprun = self.appdir / "AppRun"
        self.assertTrue(os.access(apprun, os.X_OK))
        text = apprun.read_text(encoding="utf-8")
        self.assertIn('unset APPIMAGE', text)
        self.assertIn('EMBLEMWAVE_APPIMAGE_MOUNTED=1', text)
        self.assertIn('APPDIR="${APPDIR:-$SELF_DIR}"', text)
        self.assertIn('OWD="${OWD:-$PWD}"', text)
        self.assertIn('ARGV0="${ARGV0:-AppRun}"', text)
        self.assertIn('exec "$APPDIR/usr/bin/emblemweave" "$@"', text)
        self.assertIn("exec", text)
        self.assertTrue((self.appdir / "recomplauncher.json").is_file())
        self.assertTrue((self.appdir / "engine" / "fefw-recomp" / "game-build" / "fefw" / "build" / "release" / "fefw").is_file())
        for name, target in (("emblemweave.png", "usr/share/icons/hicolor/256x256/apps/emblemweave.png"), (".DirIcon", "emblemweave.png")):
            link = self.appdir / name
            self.assertTrue(link.is_symlink(), name)
            self.assertEqual(os.readlink(link), target)
            self.assertFalse(os.path.isabs(os.readlink(link)))
        self.assertEqual(info["launcher"], "usr/bin/emblemweave")
        self.assertEqual(info["apprun"], "AppRun")

    def test_apprun_marks_a_mounted_launch_and_hides_appimage_from_the_app(self):
        pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        launcher = self.appdir / "usr" / "bin" / "emblemweave"
        launcher.write_text(
            '#!/bin/sh\nprintf "%s|%s|%s|%s|%s\\n" "${APPIMAGE-unset}" "${EMBLEMWAVE_APPIMAGE_MOUNTED-unset}" "$APPDIR" "$OWD" "$ARGV0"\n',
            encoding="utf-8",
        )
        launcher.chmod(0o755)
        other = self.root / "somewhere-else"
        other.mkdir()
        clean = {k: v for k, v in os.environ.items() if k not in ("APPIMAGE", "EMBLEMWAVE_APPIMAGE_MOUNTED", "APPDIR", "OWD", "ARGV0")}
        mounted = dict(clean, APPIMAGE="/tmp/.mount_EmblemX/EmblemWeave.AppImage")
        done = subprocess.run([str(self.appdir / "AppRun")], cwd=other, env=mounted, text=True, capture_output=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), f"unset|1|{self.appdir}|{other}|AppRun")
        unpacked = {k: v for k, v in clean.items() if k not in ("APPIMAGE", "EMBLEMWAVE_APPIMAGE_MOUNTED")}
        done = subprocess.run([str(self.appdir / "AppRun")], cwd=other, env=unpacked, text=True, capture_output=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), f"unset|unset|{self.appdir}|{other}|AppRun")

    def test_desktop_entry_names_the_binary_apprun_puts_on_path(self):
        pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        for rel in ("emblemweave.desktop", "usr/share/applications/emblemweave.desktop"):
            text = (self.appdir / rel).read_text(encoding="utf-8")
            self.assertIn("Exec=emblemweave %U", text)
            self.assertIn("TryExec=emblemweave", text)
            self.assertIn("Terminal=false", text)
            self.assertIn("Icon=emblemweave", text)

    def test_missing_recomplauncher_json_is_refused(self):
        (self.stage / "recomplauncher.json").unlink()
        with self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")

    def test_only_the_cpp_runtime_libraries_may_be_bundled(self):
        self.assertEqual(pai.ALLOWED_BUNDLED, frozenset({"libstdc++.so.6"}))
        for forbidden in ("libc.so.6", "libm.so.6", "libgcc_s.so.1", "libvulkan.so.1", "libX11.so.6", "libasound.so.2", "libSDL3.so.0"):
            self.assertNotIn(forbidden, pai.ALLOWED_BUNDLED)

    def test_runtime_x11_keyboard_libraries_are_bundled_when_given(self):
        libs = self.root / "runtime-libs"
        libs.mkdir()
        for name in pai.RUNTIME_LIBS:
            (libs / name).write_bytes(b"\x7fELF" + name.encode())
        self.assertIn("libxkbcommon-x11.so.0", pai.RUNTIME_LIBS)
        info = pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        for name in pai.RUNTIME_LIBS:
            bundled = self.appdir / "usr" / "lib" / name
            self.assertTrue(bundled.is_file(), name)
            self.assertEqual(bundled.read_bytes(), b"\x7fELF" + name.encode())
            self.assertIn(name, info["bundled_libraries"])
        (libs / "libxkbcommon-x11.so.0").unlink()
        with self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)

    def test_bundled_libraries_are_copied_as_plain_files(self):
        libstdcxx = self.root / "host-libstdc++.so.6"
        libstdcxx.write_bytes(b"\x7fELFruntime")
        libc = self.root / "host-libc.so.6"
        libc.write_bytes(b"\x7fELFc")
        fake_maps = {
            self.stage / "EmblemWeave": {"libc.so.6": libc},
            self.stage / pai.ENGINE_REL: {"libstdc++.so.6": libstdcxx, "libc.so.6": libc, "libvulkan.so.1": self.root / "missing"},
        }
        with mock.patch.object(pai, "ldd_resolved", side_effect=lambda b: fake_maps[b]):
            sources = pai.bundled_library_sources(self.stage)
            self.assertEqual(set(sources), {"libstdc++.so.6"})
            info = pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        bundled = self.appdir / "usr" / "lib" / "libstdc++.so.6"
        self.assertTrue(bundled.is_file())
        self.assertFalse((self.appdir / "usr" / "lib" / "libc.so.6").exists(), "libc must stay host-supplied")
        self.assertEqual(set(info["bundled_libraries"]), {"libstdc++.so.6"})

    def test_an_absolute_link_inside_the_stage_is_refused(self):
        (self.stage / "absolute-link").symlink_to("/etc/passwd")
        with self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")

    def test_appimage_name_carries_the_linux_x64_suffix(self):
        self.assertEqual(
            pai.append_tag("0.1.48-beta.1", pai.APPIMAGE_SUFFIX),
            "EmblemWeave-v0.1.48-beta.1-x86_64.AppImage",
        )


if __name__ == "__main__":
    unittest.main()
