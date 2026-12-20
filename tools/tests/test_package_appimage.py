# SPDX-License-Identifier: GPL-3.0-only
"""Tests for the AppDir builder used by tools/package_appimage.py.

The full AppImage step needs appimagetool and a real engine binary; these tests cover the layout rules
that make the unpacked AppImage work: AppRun, relative links, the launcher location, the desktop entry
and recomplauncher.json, and the bundling of only the X11 keyboard runtime libraries.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import stat
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path
from unittest.mock import patch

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
        self.assertIn('LD_LIBRARY_PATH="$APPDIR/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"', text)
        self.assertNotIn("x86_64-linux-gnu", text)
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

    def test_an_absolute_link_inside_the_stage_is_refused(self):
        (self.stage / "absolute-link").symlink_to("/etc/passwd")
        with self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")

    def test_appimage_name_carries_the_linux_x64_suffix(self):
        self.assertEqual(
            pai.append_tag("0.1.48-beta.1", pai.APPIMAGE_SUFFIX),
            "EmblemWeave-v0.1.48-beta.1-x86_64.AppImage",
        )

    def test_update_information_targets_the_github_release_zsync_asset(self):
        fields = pai.UPDATE_INFORMATION.split("|")
        self.assertEqual(fields[:4], ["gh-releases-zsync", "XiONDiGiTaL", "EmblemWeave", "latest-all"])
        self.assertEqual(fields[4], "EmblemWeave-*-x86_64.AppImage.zsync")


def fake_elf(upd_info: bytes = b"") -> bytes:
    """A tiny little-endian ELF64 with .shstrtab and .upd_info, enough for the section reader."""
    names = b"\0.shstrtab\0.upd_info\0"
    header_size = 64
    section_size = 64
    strings_offset = header_size
    info_offset = strings_offset + len(names)
    shoff = info_offset + len(upd_info)
    header = bytearray(header_size)
    header[:16] = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    header[0x28:0x30] = shoff.to_bytes(8, "little")
    header[0x3A:0x3C] = section_size.to_bytes(2, "little")
    header[0x3C:0x3E] = (3).to_bytes(2, "little")
    header[0x3E:0x40] = (1).to_bytes(2, "little")

    def section(name: int, kind: int, offset: int, size: int) -> bytes:
        entry = bytearray(section_size)
        entry[0:4] = name.to_bytes(4, "little")
        entry[4:8] = kind.to_bytes(4, "little")
        entry[0x18:0x20] = offset.to_bytes(8, "little")
        entry[0x20:0x28] = size.to_bytes(8, "little")
        return bytes(entry)

    return bytes(header) + names + upd_info + b"\0" * section_size + section(1, 3, strings_offset, len(names)) + section(11, 1, info_offset, len(upd_info))


class UpdateInformationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_elf_reader_finds_the_embedded_update_information(self):
        image = self.root / "app.AppImage"
        payload = pai.UPDATE_INFORMATION.encode("utf-8") + b"\0\0"
        image.write_bytes(fake_elf(payload))
        self.assertEqual(pai.elf_section(image, ".upd_info"), payload)
        pai.verify_update_information(image, pai.UPDATE_INFORMATION)
        with redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                pai.verify_update_information(image, "zsync|https://example.invalid/app.zsync")

    def test_zsync_sidecar_must_match_the_appimage(self):
        image = self.root / "app.AppImage"
        payload = b"fake-appimage"
        image.write_bytes(payload)
        zsync = self.root / (image.name + ".zsync")
        header = (
            "zsync: 0.6.6\n"
            "Filename: app.AppImage\n"
            f"Length: {len(payload)}\n"
            "URL: app.AppImage\n"
            f"SHA-1: {hashlib.sha1(payload).hexdigest()}\n\n"
        )
        zsync.write_bytes(header.encode("utf-8") + b"binary blocks")
        pai.verify_zsync(image, zsync)
        zsync.write_bytes(header.replace(image.name, "other.AppImage").encode("utf-8") + b"binary blocks")
        with redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                pai.verify_zsync(image, zsync)

    def test_run_appimagetool_embeds_update_info_and_keeps_zsync_beside_output(self):
        tool = self.root / "fake-appimagetool"
        tool.write_text(
            "#!/bin/sh\n"
            "printf '%s\\n' \"$@\" > \"$FAKE_TOOL_ARGS\"\n"
            "printf '%s' \"$PWD\" > \"$FAKE_TOOL_CWD\"\n"
            "for last do :; done\n"
            "printf 'fake-appimage' > \"$last\"\n"
            "case \" $* \" in *\" -u \"*)\n"
            "  if [ \"${FAKE_SKIP_ZSYNC:-0}\" != 1 ]; then\n"
            "    printf 'zsync: 0.6.6\\nFilename: %s\\n' \"$(basename \"$last\")\" > \"$(basename \"$last\").zsync\"\n"
            "  fi\n"
            ";; esac\n",
            encoding="utf-8",
        )
        tool.chmod(0o755)
        runtime = self.root / "runtime"
        runtime.write_bytes(b"runtime")
        appdir = self.root / "AppDir"
        appdir.mkdir()
        out_dir = self.root / "release"
        out_dir.mkdir()
        out = out_dir / "EmblemWeave-v0.1.48-beta.1-x86_64.AppImage"
        args_file = self.root / "args.txt"
        cwd_file = self.root / "cwd.txt"
        log = self.root / "appimagetool.log"
        env = {
            "FAKE_TOOL_ARGS": str(args_file),
            "FAKE_TOOL_CWD": str(cwd_file),
            "FAKE_SKIP_ZSYNC": "0",
        }
        with patch.dict(os.environ, env):
            zsync = pai.run_appimagetool(tool, runtime, appdir, out, log)
        self.assertEqual(zsync, out.with_name(out.name + pai.ZSYNC_SUFFIX))
        self.assertTrue(zsync.is_file())
        self.assertEqual(Path(cwd_file.read_text(encoding="utf-8")).resolve(), out_dir.resolve())
        args = args_file.read_text(encoding="utf-8").splitlines()
        self.assertEqual(args[:5], ["--no-appstream", "--runtime-file", str(runtime), "-u", pai.UPDATE_INFORMATION])
        self.assertEqual(args[5:], [str(appdir), str(out)])

        no_info_out = out_dir / "without-update-info.AppImage"
        stale = no_info_out.with_name(no_info_out.name + pai.ZSYNC_SUFFIX)
        stale.write_text("stale zsync", encoding="utf-8")
        with patch.dict(os.environ, env):
            self.assertIsNone(pai.run_appimagetool(tool, runtime, appdir, no_info_out, log, ""))
        args = args_file.read_text(encoding="utf-8").splitlines()
        self.assertNotIn("-u", args)
        self.assertFalse(stale.exists())

        missing_out = out_dir / "missing-zsync.AppImage"
        with patch.dict(os.environ, {**env, "FAKE_SKIP_ZSYNC": "1"}):
            with redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit):
                    pai.run_appimagetool(tool, runtime, appdir, missing_out, log)

    def test_manifest_records_update_information_and_zsync(self):
        manifest = self.root / "release-manifest-linux.json"
        manifest.write_text(json.dumps({"version": "0.1.48-beta.1"}) + "\n", encoding="utf-8")
        image = self.root / "EmblemWeave-v0.1.48-beta.1-x86_64.AppImage"
        image.write_bytes(b"fake-appimage")
        zsync = self.root / (image.name + ".zsync")
        zsync.write_bytes(b"zsync sidecar")
        pai.update_manifest(manifest, {"bundled_libraries": {}}, image, pai.UPDATE_INFORMATION, zsync)
        appimage = json.loads(manifest.read_text(encoding="utf-8"))["appimage"]
        self.assertEqual(appimage["update_information"], pai.UPDATE_INFORMATION)
        self.assertEqual(
            appimage["zsync"],
            {
                "name": zsync.name,
                "sha256": hashlib.sha256(zsync.read_bytes()).hexdigest(),
                "size": zsync.stat().st_size,
            },
        )
        pai.update_manifest(manifest, {}, image, "", None)
        appimage = json.loads(manifest.read_text(encoding="utf-8"))["appimage"]
        self.assertNotIn("update_information", appimage)
        self.assertNotIn("zsync", appimage)


if __name__ == "__main__":
    unittest.main()
