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


def pe_imports(data: bytes) -> list[str]:
    """Names in the import directory of a 64-bit PE image."""
    pe = int.from_bytes(data[0x3C:0x40], "little")
    optional = pe + 24
    if int.from_bytes(data[optional : optional + 2], "little") != 0x20B:
        raise ValueError("not a 64-bit PE image")
    section_count = int.from_bytes(data[pe + 6 : pe + 8], "little")
    optional_size = int.from_bytes(data[pe + 20 : pe + 22], "little")
    sections = optional + optional_size
    directory = optional + 112
    import_rva = int.from_bytes(data[directory + 8 : directory + 12], "little")
    import_size = int.from_bytes(data[directory + 12 : directory + 16], "little")
    if import_rva == 0 or import_size == 0:
        return []

    def rva_to_offset(rva: int) -> int:
        for index in range(section_count):
            entry = sections + index * 40
            virtual_size = int.from_bytes(data[entry + 8 : entry + 12], "little")
            virtual_address = int.from_bytes(data[entry + 12 : entry + 16], "little")
            raw_size = int.from_bytes(data[entry + 16 : entry + 20], "little")
            raw_offset = int.from_bytes(data[entry + 20 : entry + 24], "little")
            if virtual_address <= rva < virtual_address + max(virtual_size, raw_size):
                return raw_offset + rva - virtual_address
        raise ValueError(f"RVA {rva:#x} is outside every section")

    names: list[str] = []
    offset = rva_to_offset(import_rva)
    while offset + 20 <= len(data):
        name_rva = int.from_bytes(data[offset + 12 : offset + 16], "little")
        if name_rva == 0:
            break
        name_offset = rva_to_offset(name_rva)
        end = data.index(b"\0", name_offset)
        names.append(data[name_offset:end].decode("ascii"))
        offset += 20
    return names


WINDOWS_SYSTEM_DLLS = {
    "kernel32.dll",
    "user32.dll",
    "advapi32.dll",
    "shell32.dll",
    "ole32.dll",
    "gdi32.dll",
    "ws2_32.dll",
    "bcrypt.dll",
    "crypt32.dll",
    "ntdll.dll",
}


def runtime_dependency_problem(data: bytes) -> str | None:
    """Why a bundled Windows binary would need a separately installed runtime, or None."""
    imports = pe_imports(data)
    if not imports:
        return "the image has no import directory"
    for name in imports:
        lower = name.lower()
        if lower.startswith(
            ("msvcp", "vcruntime", "concrt", "vcomp", "ucrtbase", "api-ms-win-crt")
        ):
            return f"imports {name}, which needs the Visual C++ Redistributable or UCRT"
        if lower not in WINDOWS_SYSTEM_DLLS:
            return f"imports {name}, which is not a Windows system DLL in the allowed list"
    return None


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
    runtime_problem = runtime_dependency_problem(data)
    if runtime_problem:
        raise ValueError(f"Trinity.dll {runtime_problem}")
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
        self.assertEqual(pe_imports((ASSETS / "Trinity.dll").read_bytes()), ["KERNEL32.dll"])

    def test_windows_helpers_carry_no_msvc_runtime_dependency(self):
        for rel in (
            "assets/trinity/Trinity.dll",
            "assets/compat/trinity-compat.exe",
            "assets/modweave/trinity-modweave.exe",
        ):
            with self.subTest(binary=rel):
                problem = runtime_dependency_problem((ROOT / rel).read_bytes())
                self.assertIsNone(problem, f"{rel} would fail on a clean Windows VM: {problem}")

    def test_launcher_build_uses_the_static_crt_on_windows(self):
        config = (ROOT / ".cargo" / "config.toml").read_text(encoding="utf-8")
        self.assertIn('target-feature=+crt-static', config)
        script = (ROOT / "tools" / "package_release.ps1").read_text(encoding="utf-8")
        self.assertIn("CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded", script)
        self.assertIn("check_pe_imports.py", script)
        helper = (ROOT / "tools" / "check_pe_imports.py").read_text(encoding="utf-8")
        for prefix in ("msvcp", "vcruntime", "concrt", "vcomp", "ucrtbase"):
            self.assertIn(prefix, helper)

    def test_pe_import_check_rejects_a_runtime_import_and_ignores_plain_strings(self):
        script = ROOT / "tools" / "check_pe_imports.py"
        spec = importlib.util.spec_from_file_location("check_pe_imports", script)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        self.assertEqual(
            module.forbidden_imports(
                [
                    "KERNEL32.dll",
                    "MSVCP140.dll",
                    "VCRUNTIME140.dll",
                    "api-ms-win-crt-runtime-l1-1-0.dll",
                ]
            ),
            ["MSVCP140.dll", "VCRUNTIME140.dll"],
        )
        with tempfile.TemporaryDirectory() as tmp:
            empty = Path(tmp) / "empty.dll"
            empty.write_bytes((ASSETS / "Trinity.dll").read_bytes())
            # The bundled DLL embeds 'ucrtbase.dll' and 'api-ms-win-crt-' as text in its
            # compatibility tables, but its import table names only KERNEL32.dll.
            result = subprocess.run(
                [sys.executable, str(script), "--forbid-msvc", str(empty)],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            broken = Path(tmp) / "broken.exe"
            broken.write_bytes(b"not a PE")
            result = subprocess.run(
                [sys.executable, str(script), "--forbid-msvc", str(broken)],
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)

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
