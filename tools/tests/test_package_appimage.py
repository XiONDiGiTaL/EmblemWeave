# SPDX-License-Identifier: GPL-3.0-only
"""Tests for the AppDir builder used by tools/package_appimage.py.

The full AppImage step needs appimagetool and a real engine binary; these tests cover the layout rules
that make the unpacked AppImage work: AppRun, relative links, the launcher location, the desktop entry
and recomplauncher.json, and the bundled runtime libraries (the X11 keyboard libraries and the
engine's AV1 decoder).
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
from tools.tests.test_package_linux import fake_native_engine


def fake_library(soname: str) -> bytes:
    """A minimal ELF64 shared library carrying its DT_SONAME, as the bundled runtime libraries do."""
    return fake_native_engine(needed=(), soname=soname)


def fake_stage(root: Path, version: str = "0.1.48-beta.1") -> Path:
    stage = root / f"EmblemWeave-v{version}-linux-x64"
    engine = stage / "engine" / "weavecore"
    for marker in ("recomp/CMakeLists.txt", "runtime/CMakeLists.txt", "game-build/weavecore/CMakeLists.txt"):
        (engine / marker).parent.mkdir(parents=True, exist_ok=True)
        (engine / marker).write_text("marker\n", encoding="utf-8")
    (engine / "game-build" / "weavecore" / "build" / "release").mkdir(parents=True)
    (engine / "game-build" / "weavecore" / "build" / "release" / "weavecore").write_bytes(fake_native_engine())
    (stage / "EmblemWeave").write_bytes(b"\x7fELF" + b"\0" * 64)
    (stage / "EmblemWeave").chmod(0o755)
    (stage / "recomplauncher.json").write_text(
        json.dumps(
            {
                "format": 1,
                "name": "EmblemWeave",
                "start": {"program": ["EmblemWeave-x86_64.AppImage"]},
            }
        )
        + "\n",
        encoding="utf-8",
    )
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
        self.assertIn('SELF=$(readlink -f -- "$0"', text)
        self.assertIn('RUNTIME_APPDIR="${APPDIR:-}"', text)
        self.assertIn('APPDIR="$SELF_DIR"', text)
        self.assertIn('OWD="$PWD"', text)
        self.assertIn('ARGV0=AppRun', text)
        self.assertNotIn('ARGV0="${ARGV0:-AppRun}"', text)
        self.assertNotIn('APPDIR="${APPDIR:-$SELF_DIR}"', text)
        self.assertNotIn('OWD="${OWD:-$PWD}"', text)
        self.assertIn('exec "$APPDIR/usr/bin/emblemweave" "$@"', text)
        self.assertIn("exec", text)
        self.assertIn('LD_LIBRARY_PATH="$APPDIR/usr/lib"', text)
        self.assertNotIn('$APPDIR/usr/lib${LD_LIBRARY_PATH', text)
        self.assertNotIn("x86_64-linux-gnu", text)
        self.assertTrue((self.appdir / "recomplauncher.json").is_file())
        self.assertTrue((self.appdir / "engine" / "weavecore" / "game-build" / "weavecore" / "build" / "release" / "weavecore").is_file())
        self.assertIn('EW_ENGINE="$APPDIR/engine/weavecore"', text)
        self.assertNotIn("engine/fefw-recomp", text, "AppRun selects only WeaveCore")
        for name, target in (("emblemweave.png", "usr/share/icons/hicolor/256x256/apps/emblemweave.png"), (".DirIcon", "emblemweave.png")):
            link = self.appdir / name
            self.assertTrue(link.is_symlink(), name)
            self.assertEqual(os.readlink(link), target)
            self.assertFalse(os.path.isabs(os.readlink(link)))
        self.assertEqual(info["launcher"], "usr/bin/emblemweave")
        self.assertEqual(info["apprun"], "AppRun")

    def test_legacy_engine_layout_is_refused(self):
        engine = self.stage / "engine"
        (engine / "weavecore").rename(engine / "fefw-recomp")
        with self.assertRaises(SystemExit) as caught:
            with redirect_stderr(io.StringIO()) as err:
                pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertEqual(caught.exception.code, 1)
        self.assertIn("no native WeaveCore engine", err.getvalue())

    def test_apprun_marks_a_mounted_launch_and_hides_appimage_from_the_app(self):
        pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        launcher = self.appdir / "usr" / "bin" / "emblemweave"
        launcher.write_text(
            '#!/bin/sh\nprintf "%s|%s|%s|%s|%s|%s|%s\\n" "${APPIMAGE-unset}" "${EMBLEMWAVE_APPIMAGE_MOUNTED-unset}" "${EMBLEMWAVE_APPIMAGE_PATH-unset}" "$APPDIR" "$OWD" "$ARGV0" "${LD_LIBRARY_PATH-unset}"\n',
            encoding="utf-8",
        )
        launcher.chmod(0o755)
        other = self.root / "somewhere-else"
        other.mkdir()
        clean = {
            k: v
            for k, v in os.environ.items()
            if k
            not in (
                "APPIMAGE",
                "EMBLEMWAVE_APPIMAGE_MOUNTED",
                "EMBLEMWAVE_APPIMAGE_PATH",
                "APPDIR",
                "OWD",
                "ARGV0",
                "LD_LIBRARY_PATH",
            )
        }
        # A mounted runtime sets APPDIR to this mount and APPIMAGE to the file it mounted, but a terminal
        # inside another AppImage can add a stale LD_LIBRARY_PATH and ARGV0. AppRun must reset both.
        image = "/home/me/Downloads/EmblemWeave.AppImage"
        mounted = dict(
            clean,
            APPDIR=str(self.appdir),
            APPIMAGE=image,
            ARGV0="/tmp/.mount_ExampleApp/Example.AppImage",
            LD_LIBRARY_PATH="/tmp/.mount_ExampleApp/usr/lib:",
        )
        done = subprocess.run([str(self.appdir / "AppRun")], cwd=other, env=mounted, text=True, capture_output=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), f"unset|1|{image}|{self.appdir}|{other}|AppRun|{self.appdir}/usr/lib")
        # An unpacked AppDir inherits stale variables when it is started from inside another AppImage
        # (or from a terminal left over from one). None of them may leak into the app.
        unpacked = dict(
            clean,
            APPDIR="/tmp/.mount_ExampleApp",
            APPIMAGE="/home/me/Downloads/Example.AppImage",
            OWD="/home/me/Downloads",
            ARGV0="/home/me/Downloads/Example.AppImage",
            LD_LIBRARY_PATH="/tmp/.mount_ExampleApp/usr/lib:",
            EMBLEMWAVE_APPIMAGE_MOUNTED="1",
            EMBLEMWAVE_APPIMAGE_PATH="/bogus/EmblemWeave.AppImage",
        )
        done = subprocess.run([str(self.appdir / "AppRun")], cwd=other, env=unpacked, text=True, capture_output=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), f"unset|unset|unset|{self.appdir}|{other}|AppRun|{self.appdir}/usr/lib")

    @unittest.skipIf(os.name == "nt", "symlinks are not available to unprivileged Windows test accounts")
    def test_apprun_started_through_a_symlink_finds_its_own_appdir(self):
        pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        launcher = self.appdir / "usr" / "bin" / "emblemweave"
        launcher.write_text('#!/bin/sh\nprintf "%s|%s\\n" "$APPDIR" "$OWD"\n', encoding="utf-8")
        launcher.chmod(0o755)
        other = self.root / "somewhere-else"
        other.mkdir()
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        link = bin_dir / "emblemweave"
        link.symlink_to(self.appdir / "AppRun")
        clean = {k: v for k, v in os.environ.items() if k not in ("APPIMAGE", "EMBLEMWAVE_APPIMAGE_MOUNTED", "EMBLEMWAVE_APPIMAGE_PATH", "APPDIR", "OWD", "ARGV0", "LD_LIBRARY_PATH")}
        done = subprocess.run([str(link)], cwd=other, env=clean, text=True, capture_output=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), f"{self.appdir}|{other}")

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

    def test_schema_invalid_recomplauncher_json_is_refused(self):
        doc = {
            "format": 1,
            "name": "EmblemWeave",
            "start": {"program": ["EmblemWeave-x86_64.AppImage"]},
            "inputs": [{}],
        }
        (self.stage / "recomplauncher.json").write_text(json.dumps(doc) + "\n", encoding="utf-8")
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertIn("RecompLauncher schema", err.getvalue())
        self.assertIn("inputs", err.getvalue())

    def test_windows_only_start_program_is_refused_for_an_appdir(self):
        doc = {"format": 1, "name": "EmblemWeave", "start": {"program": ["EmblemWeave.exe"]}}
        (self.stage / "recomplauncher.json").write_text(json.dumps(doc) + "\n", encoding="utf-8")
        (self.stage / "EmblemWeave.exe").write_bytes(b"MZ")
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        said = err.getvalue()
        self.assertIn("RecompLauncher", said)
        self.assertIn("only Windows programs", said)

    def test_appdir_refuses_engine_without_libdav1d(self):
        """A staged engine without dav1d crashes in the Obelisk Chamber (#177); never pack it."""
        engine = self.stage / pai.ENGINE_REL
        engine.write_bytes(fake_native_engine(needed=()))
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertIn("libdav1d", err.getvalue())
        self.assertIn("#177", err.getvalue())
        engine.write_bytes(fake_native_engine())
        info = pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertEqual(info["name"], "EmblemWeave.AppDir")

    def test_appdir_refuses_engine_with_a_different_libdav1d_soname(self):
        """The bundled decoder is libdav1d.so.7; an engine linked to another soname must not ship."""
        engine = self.stage / pai.ENGINE_REL
        engine.write_bytes(fake_native_engine(needed=("libdav1d.so.5",)))
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertIn("libdav1d.so.5", err.getvalue())
        self.assertIn(pai.DAV1D_SONAME, err.getvalue())

    def test_appdir_refuses_an_unreadable_or_missing_engine(self):
        """An engine that cannot be inspected is not quietly accepted: only a verified ELF may be packed."""
        engine = self.stage / pai.ENGINE_REL
        engine.write_bytes(b"\x7fELF" + b"\0" * 64)
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertIn("not a readable x86-64 ELF", err.getvalue())
        engine.unlink()
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1")
        self.assertIn("no native WeaveCore engine", err.getvalue())

    def test_runtime_libraries_are_bundled_when_given(self):
        libs = self.root / "runtime-libs"
        libs.mkdir()
        for name in pai.RUNTIME_LIBS:
            (libs / name).write_bytes(fake_library(name))
        self.assertIn("libxkbcommon-x11.so.0", pai.RUNTIME_LIBS)
        self.assertIn(pai.DAV1D_SONAME, pai.RUNTIME_LIBS, "the AppImage carries the engine's AV1 decoder")
        info = pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        for name in pai.RUNTIME_LIBS:
            bundled = self.appdir / "usr" / "lib" / name
            self.assertTrue(bundled.is_file(), name)
            self.assertEqual(bundled.read_bytes(), fake_library(name))
            self.assertIn(name, info["bundled_libraries"])
        (libs / "libxkbcommon-x11.so.0").unlink()
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        self.assertIn("libxkbcommon-x11.so.0", err.getvalue())
        (libs / "libxkbcommon-x11.so.0").write_bytes(fake_library("libxkbcommon-x11.so.0"))
        (libs / pai.DAV1D_SONAME).unlink()
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        self.assertIn(pai.DAV1D_SONAME, err.getvalue())

    def test_runtime_library_must_carry_the_soname_its_name_promises(self):
        """A libdav1d.so.7 file that is another build (or no ELF at all) must not be bundled under that name."""
        libs = self.root / "runtime-libs"
        libs.mkdir()
        for name in pai.RUNTIME_LIBS:
            (libs / name).write_bytes(fake_library(name))
        (libs / pai.DAV1D_SONAME).write_bytes(fake_library("libdav1d.so.5"))
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        self.assertIn("DT_SONAME", err.getvalue())
        self.assertIn("libdav1d.so.5", err.getvalue())
        self.assertIn(pai.DAV1D_SONAME, err.getvalue())
        (libs / pai.DAV1D_SONAME).write_bytes(b"not an ELF file")
        with redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pai.build_appdir(self.stage, self.appdir, "0.1.48-beta.1", runtime_libs_dir=libs)
        self.assertIn("DT_SONAME", err.getvalue())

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
            "printf '%s' \"$OWD\" > \"$FAKE_TOOL_OWD\"\n"
            "for last do :; done\n"
            "printf 'fake-appimage' > \"$last\"\n"
            "case \" $* \" in *\" -u \"*)\n"
            "  if [ \"${FAKE_SKIP_ZSYNC:-0}\" != 1 ]; then\n"
            "    printf 'zsync: 0.6.6\\nFilename: %s\\n' \"$(basename \"$last\")\" > \"$OWD/$(basename \"$last\").zsync\"\n"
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
        owd_file = self.root / "owd.txt"
        log = self.root / "appimagetool.log"
        elsewhere = self.root / "another-appimage-original-cwd"
        elsewhere.mkdir()
        env = {
            "FAKE_TOOL_ARGS": str(args_file),
            "FAKE_TOOL_CWD": str(cwd_file),
            "FAKE_TOOL_OWD": str(owd_file),
            "FAKE_SKIP_ZSYNC": "0",
            # appimagetool writes the zsync through OWD; an inherited value must not send it elsewhere.
            "OWD": str(elsewhere),
        }
        with patch.dict(os.environ, env):
            zsync = pai.run_appimagetool(tool, runtime, appdir, out, log)
        self.assertEqual(zsync, out.with_name(out.name + pai.ZSYNC_SUFFIX))
        self.assertTrue(zsync.is_file())
        self.assertEqual(Path(cwd_file.read_text(encoding="utf-8")).resolve(), out_dir.resolve())
        self.assertEqual(Path(owd_file.read_text(encoding="utf-8")).resolve(), out_dir.resolve())
        self.assertEqual(list(elsewhere.iterdir()), [], "no sidecar may land in the caller's OWD")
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


def fake_version_elf(versions: list[str]) -> bytes:
    """A tiny ELF64 with .dynstr and .gnu.version_r, enough for the glibc baseline reader."""
    header_size = 64
    section_size = 64
    shstr = b"\0.shstrtab\0.dynstr\0.gnu.version_r\0"
    dynstr = bytearray(b"\0")
    name_offsets = []
    for version in versions:
        name_offsets.append(len(dynstr))
        dynstr += version.encode("utf-8") + b"\0"
    verneed = bytearray(16)
    verneed[0:2] = (1).to_bytes(2, "little")
    verneed[2:4] = len(versions).to_bytes(2, "little")
    verneed[8:12] = (16).to_bytes(4, "little")
    aux = bytearray()
    for index, offset in enumerate(name_offsets):
        entry = bytearray(16)
        entry[6:8] = (index + 2).to_bytes(2, "little")
        entry[8:12] = offset.to_bytes(4, "little")
        entry[12:16] = (16 if index + 1 < len(name_offsets) else 0).to_bytes(4, "little")
        aux += entry
    verneed_bytes = bytes(verneed) + bytes(aux)
    dynstr_offset = header_size
    verneed_offset = dynstr_offset + len(dynstr)
    shstr_offset = verneed_offset + len(verneed_bytes)
    shoff = shstr_offset + len(shstr)
    header = bytearray(header_size)
    header[:16] = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    header[0x28:0x30] = shoff.to_bytes(8, "little")
    header[0x3A:0x3C] = section_size.to_bytes(2, "little")
    header[0x3C:0x3E] = (4).to_bytes(2, "little")
    header[0x3E:0x40] = (3).to_bytes(2, "little")

    def section(name: int, kind: int, offset: int, size: int, link: int = 0) -> bytes:
        entry = bytearray(section_size)
        entry[0:4] = name.to_bytes(4, "little")
        entry[4:8] = kind.to_bytes(4, "little")
        entry[0x18:0x20] = offset.to_bytes(8, "little")
        entry[0x20:0x28] = size.to_bytes(8, "little")
        entry[0x28:0x2C] = link.to_bytes(4, "little")
        return bytes(entry)

    sections = (
        bytes(section_size)
        + section(11, 3, dynstr_offset, len(dynstr))
        + section(19, 0x6FFFFFFE, verneed_offset, len(verneed_bytes), link=1)
        + section(1, 3, shstr_offset, len(shstr))
    )
    return bytes(header) + bytes(dynstr) + verneed_bytes + shstr + sections


class GlibcBaselineTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_reads_required_glibc_versions_and_accepts_the_baseline(self):
        launcher = self.root / "EmblemWeave"
        launcher.write_bytes(fake_version_elf(["GLIBC_2.30", "GLIBC_2.35", "GCC_3.0"]))
        self.assertEqual(pai.elf_required_glibc_versions(launcher), ["GLIBC_2.30", "GLIBC_2.35"])
        self.assertEqual(pai.verify_glibc_baseline(launcher), ["GLIBC_2.30", "GLIBC_2.35"])

    def test_refuses_a_launcher_built_against_a_newer_glibc(self):
        launcher = self.root / "EmblemWeave"
        launcher.write_bytes(fake_version_elf(["GLIBC_2.30", "GLIBC_2.43"]))
        with redirect_stderr(io.StringIO()) as err:
            with self.assertRaises(SystemExit):
                pai.verify_glibc_baseline(launcher)
        self.assertIn("GLIBC_2.43", err.getvalue())
        self.assertIn("bullseye", err.getvalue())
        launcher.write_bytes(fake_version_elf(["GLIBC_ABI_DT_RELR"]))
        with redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                pai.verify_glibc_baseline(launcher)

    def test_build_appdir_refuses_a_stage_with_a_too_new_launcher(self):
        stage = fake_stage(self.root)
        (stage / "EmblemWeave").write_bytes(fake_version_elf(["GLIBC_2.43"]))
        with redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                pai.build_appdir(stage, self.root / "AppDir", "0.1.48-beta.1")

    def test_bundled_library_built_against_a_newer_glibc_is_refused(self):
        """libdav1d.so.7 built on a newer host loads there but breaks on the Ubuntu 22.04 baseline."""
        library = self.root / pai.DAV1D_SONAME
        library.write_bytes(fake_version_elf(["GLIBC_2.34", "GLIBC_2.38"]))
        with redirect_stderr(io.StringIO()) as err:
            with self.assertRaises(SystemExit):
                pai.verify_bundled_library_glibc(library)
        self.assertIn("GLIBC_2.38", err.getvalue())
        self.assertIn("Ubuntu 22.04", err.getvalue())
        library.write_bytes(fake_version_elf(["GLIBC_2.34", "GLIBC_2.35"]))
        self.assertEqual(pai.verify_bundled_library_glibc(library), ["GLIBC_2.34", "GLIBC_2.35"])


if __name__ == "__main__":
    unittest.main()
