#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check packaged Windows PE files for separately installed runtime DLL imports.

The check reads each file's PE import directory, not its strings: Trinity Core
embeds the names of system DLLs in its compatibility tables, so a text search
reports a dependency that the loader never reads. With ``--forbid-msvc`` any
MSVCP/VCRUNTIME/CONCRT/VCOMP/UCRT import fails; Windows' own ``api-ms-win-crt-*``
API sets are part of the operating system and are allowed.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

FORBIDDEN_PREFIXES = ("msvcp", "vcruntime", "concrt", "vcomp", "ucrtbase")


def pe_imports(data: bytes) -> list[str]:
    """Return the DLL names in a PE image's import directory."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("not a Windows PE image")
    pe = int.from_bytes(data[0x3C:0x40], "little")
    if pe + 24 > len(data) or data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("no PE header")
    optional = pe + 24
    magic = int.from_bytes(data[optional : optional + 2], "little")
    if magic not in (0x20B, 0x10B):
        raise ValueError("not a PE32/PE32+ image")
    section_count = int.from_bytes(data[pe + 6 : pe + 8], "little")
    optional_size = int.from_bytes(data[pe + 20 : pe + 22], "little")
    sections = optional + optional_size
    directory = optional + (112 if magic == 0x20B else 96)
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


def forbidden_imports(imports: list[str]) -> list[str]:
    return [
        name
        for name in imports
        if name.lower().startswith(FORBIDDEN_PREFIXES)
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument(
        "--forbid-msvc",
        action="store_true",
        help="fail when an image imports an MSVC runtime or UCRT DLL",
    )
    parser.add_argument(
        "--print-imports",
        action="store_true",
        help="print every image's import directory before the result",
    )
    args = parser.parse_args()
    failed = False
    for path in args.files:
        try:
            imports = pe_imports(path.read_bytes())
        except (OSError, ValueError) as error:
            print(f"FAIL {path}: {error}")
            failed = True
            continue
        if args.print_imports:
            print(f"{path}: {', '.join(imports) if imports else '(none)'}")
        bad = forbidden_imports(imports) if args.forbid_msvc else []
        if bad:
            print(f"FAIL {path}: imports separately installed runtime DLL(s): {', '.join(bad)}")
            failed = True
    if failed:
        return 1
    print(f"ok: checked the import table of {len(args.files)} Windows binary(ies)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
