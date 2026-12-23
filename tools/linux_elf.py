# SPDX-License-Identifier: GPL-3.0-only
"""Small ELF64 queries shared by the Linux package scripts."""

from __future__ import annotations

from pathlib import Path

# The AV1 decoder the native engine is built against (dav1d 1.x). The AppImage bundles this exact soname and the
# tarball documents the host package that provides it, so both packagers require the engine to need this name.
DAV1D_SONAME = "libdav1d.so.7"


def elf64_dynamic(path: Path) -> tuple[list[str], str | None] | None:
    """DT_NEEDED names and DT_SONAME of a little-endian x86-64 ELF file, or None if it is not one.

    The native Linux engine links system libdav1d for AV1 movie decoding. A build without it
    starts and runs, but Fortune's Weave's Obelisk Chamber crashes when its movie fails to open
    (#177), so the packagers check the real dynamic dependencies instead of trusting a build flag.
    A bundled shared library must also carry the soname its file name promises: a renamed copy of
    another build would be packaged without complaint otherwise.
    """
    try:
        with path.open("rb") as handle:
            header = handle.read(64)
            if len(header) < 64 or header[:4] != b"\x7fELF" or header[4] != 2 or header[5] != 1:
                return None
            machine = int.from_bytes(header[18:20], "little")
            phoff = int.from_bytes(header[0x20:0x28], "little")
            phentsize = int.from_bytes(header[0x36:0x38], "little")
            phnum = int.from_bytes(header[0x38:0x3A], "little")
            if machine != 62 or phentsize < 56 or phnum == 0:
                return None
            loads: list[tuple[int, int, int]] = []
            dynamic: tuple[int, int] | None = None
            for index in range(phnum):
                handle.seek(phoff + index * phentsize)
                ph = handle.read(56)
                if len(ph) < 56:
                    return None
                p_type = int.from_bytes(ph[0:4], "little")
                p_offset = int.from_bytes(ph[0x08:0x10], "little")
                p_vaddr = int.from_bytes(ph[0x10:0x18], "little")
                p_filesz = int.from_bytes(ph[0x20:0x28], "little")
                if p_type == 1:
                    loads.append((p_vaddr, p_offset, p_filesz))
                elif p_type == 2:
                    dynamic = (p_offset, p_filesz)
            if dynamic is None:
                return [], None
            handle.seek(dynamic[0])
            data = handle.read(dynamic[1])
            needed: list[int] = []
            soname_offset: int | None = None
            strtab = None
            strsz = 0
            for offset in range(0, len(data) - 15, 16):
                tag = int.from_bytes(data[offset:offset + 8], "little")
                value = int.from_bytes(data[offset + 8:offset + 16], "little")
                if tag == 0:
                    break
                if tag == 1:
                    needed.append(value)
                elif tag == 5:
                    strtab = value
                elif tag == 10:
                    strsz = value
                elif tag == 14:
                    soname_offset = value
            if not needed and soname_offset is None:
                return [], None
            if strtab is None:
                return None
            string_offset = None
            for vaddr, offset, filesz in loads:
                if vaddr <= strtab < vaddr + filesz:
                    string_offset = offset + (strtab - vaddr)
                    break
            if string_offset is None:
                return None
            handle.seek(string_offset)
            strings = handle.read(strsz or 1 << 20)

            def string_at(index: int) -> str | None:
                if index < 0 or index >= len(strings):
                    return None
                end = strings.find(b"\0", index)
                if end < 0:
                    return None
                return strings[index:end].decode("utf-8", "replace")

            names: list[str] = []
            for index in needed:
                name = string_at(index)
                if name is None:
                    return None
                names.append(name)
            soname = None
            if soname_offset is not None:
                soname = string_at(soname_offset)
                if soname is None:
                    return None
            return names, soname
    except OSError:
        return None


def elf64_needed(path: Path) -> list[str] | None:
    """DT_NEEDED library names of a little-endian x86-64 ELF file, or None if it is not one."""
    dynamic = elf64_dynamic(path)
    return None if dynamic is None else dynamic[0]


def elf64_soname(path: Path) -> str | None:
    """DT_SONAME of a little-endian x86-64 ELF file, or None when it has none or is not one."""
    dynamic = elf64_dynamic(path)
    return None if dynamic is None else dynamic[1]
