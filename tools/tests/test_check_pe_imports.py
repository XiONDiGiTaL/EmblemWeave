#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Regression tests for tools/check_pe_imports.py.

Run with the standard library only:

    python -m unittest discover -s tools/tests -v
"""

from __future__ import annotations

import importlib.util
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "tools" / "check_pe_imports.py"


def load_checker():
    spec = importlib.util.spec_from_file_location("check_pe_imports_for_test", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build_pe(
    imports: tuple[str, ...] | None = ("KERNEL32.dll",),
    delays: tuple[str, ...] = (),
    *,
    pe32: bool = False,
    delay_old_style: bool = False,
) -> bytes:
    """Build a small PE image with the requested import tables.

    ``imports=None`` leaves the import directory empty (no RVA or size).
    An empty tuple writes an import directory that holds only a terminator.
    """
    pe32plus = not pe32
    image_base = 0x1_4000_0000 if pe32plus else 0x40_0000
    section_rva = 0x1000
    raw_start = 0x200
    payload = bytearray()

    imp_off = imp_size = 0
    if imports is not None:
        imp_off = len(payload)
        imp_size = (len(imports) + 1) * 20
        payload.extend(bytes(imp_size))
        for index, name in enumerate(imports):
            name_off = len(payload)
            payload.extend(name.encode("ascii") + b"\0")
            struct.pack_into(
                "<I", payload, imp_off + index * 20 + 12, section_rva + name_off
            )

    delay_off = delay_size = 0
    if delays:
        delay_off = len(payload)
        delay_size = (len(delays) + 1) * 32
        payload.extend(bytes(delay_size))
        for index, name in enumerate(delays):
            name_off = len(payload)
            payload.extend(name.encode("ascii") + b"\0")
            at = delay_off + index * 32
            name_value = section_rva + name_off
            if delay_old_style:
                struct.pack_into("<I", payload, at, 0)
                struct.pack_into("<I", payload, at + 4, image_base + name_value)
            else:
                struct.pack_into("<I", payload, at, 1)
                struct.pack_into("<I", payload, at + 4, name_value)

    raw_size = ((len(payload) + 0x1FF) // 0x200) * 0x200 or 0x200
    image = bytearray(raw_start + raw_size)
    image[0:2] = b"MZ"
    struct.pack_into("<I", image, 0x3C, 0x40)
    image[0x40:0x44] = b"PE\0\0"
    pe = 0x40
    optional_size = 0xF0 if pe32plus else 0xE0
    struct.pack_into(
        "<HHIIIHH",
        image,
        pe + 4,
        0x8664 if pe32plus else 0x14C,
        1,
        0,
        0,
        0,
        optional_size,
        0x2022,
    )
    optional = pe + 24
    struct.pack_into("<H", image, optional, 0x20B if pe32plus else 0x10B)
    if pe32plus:
        struct.pack_into("<Q", image, optional + 24, image_base)
    else:
        struct.pack_into("<I", image, optional + 28, image_base)
    struct.pack_into("<II", image, optional + 32, 0x1000, 0x200)
    struct.pack_into("<II", image, optional + 56, 0x2000, 0x200)
    struct.pack_into("<I", image, optional + (108 if pe32plus else 92), 16)
    directory = optional + (112 if pe32plus else 96)
    if imports is not None:
        struct.pack_into(
            "<II", image, directory + 1 * 8, section_rva + imp_off, imp_size
        )
    if delays:
        struct.pack_into(
            "<II", image, directory + 13 * 8, section_rva + delay_off, delay_size
        )
    sections = optional + optional_size
    image[sections : sections + 8] = b".rdata\0\0"
    struct.pack_into(
        "<IIII", image, sections + 8, raw_size, section_rva, raw_size, raw_start
    )
    struct.pack_into("<I", image, sections + 36, 0x40000040)
    image[raw_start : raw_start + len(payload)] = payload
    return bytes(image)


class CheckPeImportsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.checker = load_checker()

    def run_checker(self, data: bytes) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample.exe"
            path.write_bytes(data)
            return subprocess.run(
                [sys.executable, str(SCRIPT), "--forbid-msvc", str(path)],
                text=True,
                capture_output=True,
                check=False,
            )

    def test_reads_import_and_delay_load_tables(self):
        data = build_pe(("KERNEL32.dll", "USER32.dll"), ("MSVCP140.dll",))
        self.assertEqual(
            self.checker.pe_imports(data),
            ["KERNEL32.dll", "USER32.dll", "MSVCP140.dll"],
        )
        result = self.run_checker(data)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("MSVCP140.dll", result.stdout)
        self.assertNotIn("Traceback", result.stdout + result.stderr)

        clean = build_pe(("KERNEL32.dll",), ("WINMM.dll",))
        self.assertEqual(self.checker.pe_imports(clean), ["KERNEL32.dll", "WINMM.dll"])
        result = self.run_checker(clean)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_dependency_problem_covers_direct_and_delay_load_imports(self):
        data = build_pe(("KERNEL32.dll", "MSVCP140.dll"), ("VCRUNTIME140.dll",))
        imports = self.checker.pe_imports(data)
        problem = self.checker.dependency_problem(imports)
        self.assertIsNotNone(problem)
        self.assertIn("MSVCP140.dll", problem)
        self.assertIn("VCRUNTIME140.dll", problem)
        result = self.run_checker(data)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("MSVCP140.dll", result.stdout)
        self.assertIn("VCRUNTIME140.dll", result.stdout)

        allowed = {"kernel32.dll"}
        self.assertIsNone(
            self.checker.dependency_problem(
                ["KERNEL32.dll", "api-ms-win-crt-runtime-l1-1-0.dll"], allowed
            )
        )
        problem = self.checker.dependency_problem(["KERNEL32.dll", "WINMM.dll"], allowed)
        self.assertIsNotNone(problem)
        self.assertIn("WINMM.dll", problem)
        self.assertIsNotNone(
            self.checker.dependency_problem(
                ["KERNEL32.dll", "MSVCP140.dll"], {"kernel32.dll", "msvcp140.dll"}
            ),
            "the forbidden runtime rule applies even when the DLL is in the allowlist",
        )

    def test_delay_load_directory_with_zero_size_is_still_checked(self):
        valid = build_pe(("KERNEL32.dll",), ("MSVCP140.dll",))
        pe = struct.unpack_from("<I", valid, 0x3C)[0]
        directory = pe + 24 + 112
        data = bytearray(valid)
        struct.pack_into("<I", data, directory + 13 * 8 + 4, 0)
        self.assertEqual(
            self.checker.pe_imports(bytes(data)), ["KERNEL32.dll", "MSVCP140.dll"]
        )
        result = self.run_checker(bytes(data))
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("MSVCP140.dll", result.stdout)

    def test_delay_load_old_style_address_uses_the_image_base(self):
        # Old-style descriptors hold 32-bit virtual addresses, so this form is a PE32 image.
        data = build_pe(
            ("KERNEL32.dll",),
            ("VCRUNTIME140.dll",),
            pe32=True,
            delay_old_style=True,
        )
        self.assertEqual(
            self.checker.pe_imports(data),
            ["KERNEL32.dll", "VCRUNTIME140.dll"],
        )
        result = self.run_checker(data)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("VCRUNTIME140.dll", result.stdout)

    def test_image_without_an_import_directory_fails(self):
        cases = {
            "no import directory entry": build_pe(None, ("KERNEL32.dll",)),
            "import directory without DLLs": build_pe(()),
        }
        for label, data in cases.items():
            with self.subTest(case=label):
                with self.assertRaises(ValueError):
                    self.checker.pe_imports(data)
                result = self.run_checker(data)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("FAIL", result.stdout)
                self.assertNotIn("Traceback", result.stdout + result.stderr)

    def test_malformed_descriptors_fail_cleanly(self):
        valid = build_pe(("KERNEL32.dll",), ("WINMM.dll",))
        pe = struct.unpack_from("<I", valid, 0x3C)[0]
        optional = pe + 24
        optional_size = struct.unpack_from("<H", valid, pe + 20)[0]
        directory = optional + 112
        sections = optional + optional_size
        raw = struct.unpack_from("<I", valid, sections + 20)[0]
        raw_size = struct.unpack_from("<I", valid, sections + 16)[0]
        delay_table = (
            struct.unpack_from("<I", valid, directory + 13 * 8)[0] - 0x1000 + raw
        )

        name_outside = bytearray(valid)
        struct.pack_into("<I", name_outside, raw + 12, 0x9000)

        dir_outside = bytearray(valid)
        struct.pack_into("<I", dir_outside, directory + 8, 0x9000)

        section_cut = bytearray(valid)
        struct.pack_into("<H", section_cut, pe + 6, 64)

        unterminated_dir = bytearray(valid)
        struct.pack_into(
            "<I", unterminated_dir, directory + 8, 0x1000 + raw_size - 8
        )
        struct.pack_into("<I", unterminated_dir, directory + 12, 20)
        unterminated_dir[-8:] = b"\x01" * 8

        unterminated_name = bytearray(valid)
        struct.pack_into(
            "<I", unterminated_name, raw + 12, 0x1000 + raw_size - 4
        )
        unterminated_name[-4:] = b"ABCD"

        name_across_section = bytearray(unterminated_name)
        name_across_section += b"TAIL\0"

        delay_outside = bytearray(valid)
        struct.pack_into("<I", delay_outside, directory + 13 * 8, 0x9000)

        delay_name_outside = bytearray(valid)
        struct.pack_into("<I", delay_name_outside, delay_table + 4, 0x9000)

        delay_old_name_rva = bytearray(valid)
        struct.pack_into("<I", delay_old_name_rva, delay_table, 0)

        cases = {
            "import name RVA outside sections": bytes(name_outside),
            "import directory RVA outside sections": bytes(dir_outside),
            "section table cut off": bytes(section_cut),
            "import directory not terminated": bytes(unterminated_dir),
            "import name not terminated": bytes(unterminated_name),
            "import name crosses section end": bytes(name_across_section),
            "delay-load directory RVA outside sections": bytes(delay_outside),
            "delay-load name RVA outside sections": bytes(delay_name_outside),
            "delay-load old-style address below image base": bytes(
                delay_old_name_rva
            ),
        }
        for label, data in cases.items():
            with self.subTest(case=label):
                with self.assertRaises(ValueError):
                    self.checker.pe_imports(data)
                result = self.run_checker(data)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("FAIL", result.stdout)
                self.assertNotIn("Traceback", result.stdout + result.stderr)

    def test_truncated_images_raise_value_error(self):
        valid = build_pe(("KERNEL32.dll",), ("WINMM.dll",))
        for cut in (0, 1, 0x3F, 0x41, 0x58, 0x60, 0x204):
            with self.subTest(cut=cut):
                with self.assertRaises(ValueError):
                    self.checker.pe_imports(valid[:cut])

    def test_bundled_windows_helpers_pass_the_check(self):
        for rel in (
            "assets/trinity/Trinity.dll",
            "assets/compat/trinity-compat.exe",
            "assets/modweave/trinity-modweave.exe",
        ):
            with self.subTest(binary=rel):
                imports = self.checker.pe_imports((ROOT / rel).read_bytes())
                self.assertTrue(imports, f"{rel} has no imports")
                self.assertEqual(self.checker.forbidden_imports(imports), [])


if __name__ == "__main__":
    unittest.main()
