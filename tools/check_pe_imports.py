#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check packaged Windows PE files for separately installed runtime DLL imports.

The check reads each file's PE import and delay-load import directories, not its
strings: Trinity Core embeds the names of system DLLs in its compatibility
tables, so a text search reports a dependency that the loader never reads. An
image without an import directory and an image with malformed descriptors are
reported as failures, not skipped. With ``--forbid-msvc`` any
MSVCP/VCRUNTIME/CONCRT/VCOMP/UCRT import fails; Windows' own
``api-ms-win-crt-*`` API sets are part of the operating system and are allowed.
"""

from __future__ import annotations

import argparse
import sys
from collections.abc import Callable
from pathlib import Path

FORBIDDEN_PREFIXES = ("msvcp", "vcruntime", "concrt", "vcomp", "ucrtbase")
IMPORT_DIRECTORY = 1
DELAY_LOAD_DIRECTORY = 13


def _u16(data: bytes, offset: int) -> int:
    if offset < 0 or offset + 2 > len(data):
        raise ValueError("truncated PE image")
    return int.from_bytes(data[offset : offset + 2], "little")


def _u32(data: bytes, offset: int) -> int:
    if offset < 0 or offset + 4 > len(data):
        raise ValueError("truncated PE image")
    return int.from_bytes(data[offset : offset + 4], "little")


def _u64(data: bytes, offset: int) -> int:
    if offset < 0 or offset + 8 > len(data):
        raise ValueError("truncated PE image")
    return int.from_bytes(data[offset : offset + 8], "little")


def pe_imports(data: bytes) -> list[str]:
    """Return the normal and delay-load DLL names in a PE image.

    A PE image must have an import directory that lists at least one DLL.
    Malformed headers, directories, descriptors or names raise ValueError.
    """
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("not a Windows PE image")
    pe = _u32(data, 0x3C)
    if pe + 24 > len(data) or data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("no PE header")
    optional = pe + 24
    magic = _u16(data, optional)
    if magic not in (0x20B, 0x10B):
        raise ValueError("not a PE32/PE32+ image")
    pe32plus = magic == 0x20B
    section_count = _u16(data, pe + 6)
    optional_size = _u16(data, pe + 20)
    fixed_size = 112 if pe32plus else 96
    if optional_size < fixed_size or optional + optional_size > len(data):
        raise ValueError("PE optional header is cut off")
    image_base = (
        _u64(data, optional + 24) if pe32plus else _u32(data, optional + 28)
    )
    sections = optional + optional_size
    if sections + section_count * 40 > len(data):
        raise ValueError("section table is cut off")
    directory = optional + fixed_size
    declared = _u32(data, optional + (108 if pe32plus else 92))
    directory_count = min(declared, (optional + optional_size - directory) // 8)

    def data_directory(index: int) -> tuple[int, int]:
        if index >= directory_count:
            return 0, 0
        at = directory + index * 8
        return _u32(data, at), _u32(data, at + 4)

    def rva_to_range(rva: int) -> tuple[int, int]:
        for index in range(section_count):
            entry = sections + index * 40
            virtual_size = _u32(data, entry + 8)
            virtual_address = _u32(data, entry + 12)
            raw_size = _u32(data, entry + 16)
            raw_offset = _u32(data, entry + 20)
            if virtual_address <= rva < virtual_address + max(virtual_size, raw_size):
                delta = rva - virtual_address
                if delta >= raw_size:
                    raise ValueError(
                        f"RVA {rva:#x} is outside the section's file data"
                    )
                offset = raw_offset + delta
                if offset >= len(data):
                    raise ValueError(f"RVA {rva:#x} is outside the file")
                return offset, min(raw_offset + raw_size, len(data))
        raise ValueError(f"RVA {rva:#x} is outside every section")

    def read_name(rva: int, kind: str) -> str:
        offset, limit = rva_to_range(rva)
        end = data.find(b"\0", offset, limit)
        if end < 0:
            raise ValueError(f"{kind} name at RVA {rva:#x} is not terminated")
        raw = data[offset:end]
        if not raw:
            raise ValueError(f"{kind} name at RVA {rva:#x} is empty")
        try:
            return raw.decode("ascii")
        except UnicodeDecodeError:
            raise ValueError(f"{kind} name at RVA {rva:#x} is not ASCII") from None

    def walk_descriptors(
        rva: int, size: int, kind: str, name_rva_at: Callable[[int], int]
    ) -> list[str]:
        names: list[str] = []
        offset, limit = rva_to_range(rva)
        while True:
            if offset + size > limit:
                raise ValueError(f"{kind} directory is not terminated")
            if not any(data[offset : offset + size]):
                return names
            name_rva = name_rva_at(offset)
            if name_rva == 0:
                raise ValueError(f"{kind} descriptor has no DLL name")
            names.append(read_name(name_rva, kind))
            offset += size

    import_rva, import_size = data_directory(IMPORT_DIRECTORY)
    if import_rva == 0 or import_size == 0:
        raise ValueError("image has no import directory")
    imports = walk_descriptors(
        import_rva, 20, "import", lambda at: _u32(data, at + 12)
    )
    if not imports:
        raise ValueError("import directory lists no DLLs")

    delay_rva, _delay_size = data_directory(DELAY_LOAD_DIRECTORY)
    delays: list[str] = []
    if delay_rva != 0:
        def delay_name_rva(at: int) -> int:
            attributes = _u32(data, at)
            value = _u32(data, at + 4)
            if attributes & 1:
                return value
            # Old-style descriptors store the name as a virtual address.
            if value < image_base:
                raise ValueError(
                    "delay-load import descriptor has a name address below the image base"
                )
            return value - image_base

        delays = walk_descriptors(delay_rva, 32, "delay-load import", delay_name_rva)
    return imports + delays


def forbidden_imports(imports: list[str]) -> list[str]:
    return [
        name
        for name in imports
        if name.lower().startswith(FORBIDDEN_PREFIXES)
    ]


def dependency_problem(
    imports: list[str], allowed: set[str] | frozenset[str] | None = None
) -> str | None:
    """Why these imports need a separately installed runtime, or None.

    An MSVC runtime or UCRT DLL always fails. Windows API sets (``api-ms-win-*``)
    are part of the operating system and are allowed. With ``allowed`` (lowercase
    DLL names), every other import must also be in that allowlist.
    """
    bad = forbidden_imports(imports)
    if bad:
        return f"imports {', '.join(bad)}, which needs the Visual C++ Redistributable or UCRT"
    if allowed is not None:
        for name in imports:
            lower = name.lower()
            if lower.startswith("api-ms-win-"):
                continue
            if lower not in allowed:
                return f"imports {name}, which is not a Windows system DLL in the allowed list"
    return None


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
        problem = dependency_problem(imports) if args.forbid_msvc else None
        if problem:
            print(f"FAIL {path}: {problem}")
            failed = True
    if failed:
        return 1
    print(f"ok: checked the import table of {len(args.files)} Windows binary(ies)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
