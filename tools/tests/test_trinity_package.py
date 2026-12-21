# SPDX-License-Identifier: GPL-3.0-only
"""Package-time checks for the bundled Trinity Core payloads and metadata."""

import contextlib
import hashlib
import importlib.util
import io
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets" / "trinity"


def load_linux_packager():
    spec = importlib.util.spec_from_file_location("package_linux", ROOT / "tools" / "package_linux.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def bundled_metadata() -> dict:
    return json.loads((ASSETS / "plugin.json").read_text(encoding="utf-8"))


def validate_windows_payload(asset_dir: Path) -> dict:
    """The same checks tools/package_release.ps1 applies to Trinity.dll."""
    plugin = json.loads((asset_dir / "plugin.json").read_text(encoding="utf-8"))
    if str(plugin.get("id", "")).lower() != "org.xion.trinity.core":
        raise ValueError("not org.xion.trinity.core")
    abi = plugin["abi"]
    version = str(plugin["version"])
    data = (asset_dir / "Trinity.dll").read_bytes()
    if len(data) < 0x200 or data[:2] != b"MZ":
        raise ValueError("not a Windows PE image")
    pe = int.from_bytes(data[0x3C:0x40], "little")
    if pe + 26 > len(data) or data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("no PE header")
    if int.from_bytes(data[pe + 4 : pe + 6], "little") != 0x8664:
        raise ValueError("not x86-64")
    if int.from_bytes(data[pe + 22 : pe + 24], "little") & 0x2000 == 0:
        raise ValueError("not a DLL")
    if int.from_bytes(data[pe + 24 : pe + 26], "little") != 0x20B:
        raise ValueError("not a 64-bit PE image")
    text = data.decode("latin-1")
    if "trinity_get_interface" not in text:
        raise ValueError("missing trinity_get_interface")
    marker = f"TRINITY_CORE:version={version};abi={abi['min']};"
    if "trinity_version_string" in text:
        if marker not in text:
            raise ValueError("missing or wrong version marker")
    elif version != "0.3.0":
        raise ValueError("newer Windows binary needs a version marker; rebuild it on Windows")
    return plugin


class TrinityPackageAssetTests(unittest.TestCase):
    def test_linux_payload_is_native_elf_with_marker_and_exports(self):
        info = load_linux_packager().load_trinity_bundle(ASSETS)
        plugin = bundled_metadata()
        self.assertEqual(info["version"], plugin["version"])
        self.assertEqual((info["abi_min"], info["abi_max"]), (plugin["abi"]["min"], plugin["abi"]["max"]))
        data = (ASSETS / "libTrinity.so").read_bytes()
        self.assertEqual(data[:4], b"\x7fELF")
        self.assertEqual(data[4], 2)
        self.assertEqual(data[5], 1)
        self.assertEqual(int.from_bytes(data[16:18], "little"), 3)
        self.assertEqual(int.from_bytes(data[18:20], "little"), 62)
        marker = (
            f"TRINITY_CORE:version={plugin['version']};abi={plugin['abi']['min']};"
        ).encode("ascii")
        for symbol in (
            b"trinity_get_interface",
            b"trinity_version_string",
            b"trinity_abi_version",
            b"trinity_version_info",
            marker,
        ):
            self.assertIn(symbol, data)
        self.assertEqual(info["sha256"], hashlib.sha256(data).hexdigest())

    def test_linux_packager_rejects_a_renamed_windows_dll(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "trinity"
            fake.mkdir()
            shutil.copy2(ASSETS / "plugin.json", fake / "plugin.json")
            shutil.copy2(ASSETS / "emblemweave.json", fake / "emblemweave.json")
            shutil.copy2(ASSETS / "Trinity.dll", fake / "libTrinity.so")
            stderr = io.StringIO()
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(stderr):
                load_linux_packager().load_trinity_bundle(fake)
            self.assertIn("Windows DLL", stderr.getvalue())

    def test_linux_packager_rejects_missing_marker_or_exports(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "trinity"
            fake.mkdir()
            shutil.copy2(ASSETS / "plugin.json", fake / "plugin.json")
            shutil.copy2(ASSETS / "emblemweave.json", fake / "emblemweave.json")
            data = bytearray((ASSETS / "libTrinity.so").read_bytes())
            plugin = bundled_metadata()
            marker = (
                f"TRINITY_CORE:version={plugin['version']};abi={plugin['abi']['min']};"
            ).encode("ascii")
            at = data.find(marker)
            self.assertGreaterEqual(at, 0)
            data[at : at + len(marker)] = b"x" * len(marker)
            (fake / "libTrinity.so").write_bytes(data)
            stderr = io.StringIO()
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(stderr):
                load_linux_packager().load_trinity_bundle(fake)
            self.assertIn("version marker", stderr.getvalue())

    def test_windows_payload_is_x64_dll_matching_plugin_metadata(self):
        plugin = bundled_metadata()
        checked = validate_windows_payload(ASSETS)
        self.assertEqual(checked["version"], plugin["version"])
        self.assertEqual(checked["abi"], plugin["abi"])
        self.assertEqual((ASSETS / "plugin.json").read_bytes()[:1], b"{")
        self.assertTrue((ASSETS / "emblemweave.json").is_file())

    def test_windows_packager_stages_and_requires_the_trinity_payload(self):
        script = (ROOT / "tools" / "package_release.ps1").read_text(encoding="utf-8")
        self.assertIn("'assets\\trinity'", script)
        self.assertIn("TrinityCore/exefs/Trinity.dll", script)
        self.assertIn("TrinityCore/plugin.json", script)
        self.assertIn("TrinityCore/emblemweave.json", script)
        self.assertIn("--trinity-version", script)
        self.assertIn("Get-FileHash -LiteralPath $trinityDll", script)
        self.assertIn("MoveFileExW", (ROOT / "apps" / "emblemweave" / "src" / "trinity_update.rs").read_text(encoding="utf-8"))

    def test_release_manifest_records_bundled_trinity_metadata(self):
        plugin = bundled_metadata()
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            archive = base / "EmblemWeave-v9.9.9-windows-x64.zip"
            prefix = "EmblemWeave-v9.9.9/"
            files = {
                "EmblemWeave.exe": b"MZ launcher",
                "TrinityCore/exefs/Trinity.dll": (ASSETS / "Trinity.dll").read_bytes(),
                "TrinityCore/plugin.json": (ASSETS / "plugin.json").read_bytes(),
                "TrinityCore/emblemweave.json": (ASSETS / "emblemweave.json").read_bytes(),
            }
            with zipfile.ZipFile(archive, "w") as zf:
                for name, data in files.items():
                    zf.writestr(prefix + name, data)
            manifest = base / "release-manifest.json"
            sha = hashlib.sha256(files["TrinityCore/exefs/Trinity.dll"]).hexdigest()
            create = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "tools" / "release_manifest.py"),
                    "create",
                    "--archive", str(archive),
                    "--version", "9.9.9",
                    "--output", str(manifest),
                    "--prefix", prefix,
                    "--require", prefix + "EmblemWeave.exe",
                    "--require", prefix + "TrinityCore/exefs/Trinity.dll",
                    "--trinity-version", str(plugin["version"]),
                    "--trinity-abi-min", str(plugin["abi"]["min"]),
                    "--trinity-abi-max", str(plugin["abi"]["max"]),
                    "--trinity-binary", "TrinityCore/exefs/Trinity.dll",
                    "--trinity-platform", "windows-x64",
                    "--trinity-sha256", sha,
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(create.returncode, 0, create.stdout + create.stderr)
            recorded = json.loads(manifest.read_text())
            self.assertEqual(recorded["trinity"]["version"], plugin["version"])
            self.assertEqual(recorded["trinity"]["abi"], plugin["abi"])
            self.assertEqual(recorded["trinity"]["binary"], "TrinityCore/exefs/Trinity.dll")
            self.assertEqual(recorded["trinity"]["platform"], "windows-x64")
            self.assertEqual(recorded["trinity"]["sha256"], sha)
            verify = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "tools" / "release_manifest.py"),
                    "verify",
                    "--archive", str(archive),
                    "--manifest", str(manifest),
                ],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(verify.returncode, 0, verify.stdout + verify.stderr)


if __name__ == "__main__":
    unittest.main()
