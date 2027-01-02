# SPDX-License-Identifier: GPL-3.0-or-later
"""Write an uncompressed copy of a Switch / Switch 2 NSO.

    python tools/nso/nso_unpack.py <exefs>/main <out>/main

The console's ExeFS `main` of some Switch 2 games is ZBIC-compressed (NSO flag bit 7: a zstd variant with its own entropy-table coding).
Neither the lifter (recomp/nxrecomp/nso.py) nor the runtime's NSO loader reads ZBIC, so setup writes a plain copy and both read that.
ZBIC needs the `zbic` package (https://github.com/kinnay/zbic, `pip install zbic`); LZ4 segments need the `lz4` package.

The output is the same NSO with every segment stored uncompressed: the header is kept (flags keep only the hash bits 3-5), the segments
follow the 0x100-byte header back to back, and each segment's stored size equals its memory size. The segment SHA-256 hashes in the
header are checked against the decompressed data when the flags say they are present. Nothing in the input is changed.

A malformed header, a segment outside the file and a failed decompression are reported as `NsoError` with the source path and segment,
before anything is written. That distinction matters: a truncated copy and a ZBIC stream changed by a stray patch both used to end as
the decoder's bare `Data corruption detected`, with no file or segment to act on.
"""
import argparse
import hashlib
import os
import struct
import sys

SEG_HDR = (0x10, 0x20, 0x30)        # (file offset, memory offset, size) of text, ro, data
SEG_FILE_SIZE = (0x60, 0x64, 0x68)  # stored size of each segment
SEG_HASH = 0xA0                     # 3 x SHA-256
HEADER_SIZE = 0x100
FLAG_ZBIC = 0x80
COMPRESSION_MASK = 0x87             # bits 0-2 (LZ4) and bit 7 (ZBIC)
SEGMENT_NAMES = ('text', 'rodata', 'data')


class NsoError(ValueError):
    """The input is not a well-formed NSO, or one of its segments cannot be read."""


def _decompress(blob, size, compressed, flags, index, source):
    kind = 'ZBIC' if flags & FLAG_ZBIC else 'LZ4'
    if not compressed:
        if len(blob) != size:
            raise NsoError(
                f'{source}: segment {index} ({SEGMENT_NAMES[index]}) is not compressed but stores '
                f'{len(blob)} bytes for a {size}-byte segment'
            )
        return bytes(blob)

    if flags & FLAG_ZBIC:
        try:
            import zbic
        except ImportError:
            raise NsoError(
                f'{source}: segment {index} ({SEGMENT_NAMES[index]}) is ZBIC-compressed; '
                'install the zbic package (pip install zbic)'
            ) from None
    else:
        try:
            import lz4.block
        except ImportError:
            raise NsoError(
                f'{source}: segment {index} ({SEGMENT_NAMES[index]}) is LZ4-compressed; '
                'install the lz4 package (pip install lz4)'
            ) from None

    try:
        out = zbic.decompress(blob) if flags & FLAG_ZBIC else lz4.block.decompress(blob, uncompressed_size=size)
    except Exception as e:
        # The decoder's own message ("Data corruption detected", "Src size is
        # incorrect") doesn't say which file or segment, and callers can't tell
        # a damaged dump from a stale launcher copy. Keep its words, add both.
        raise NsoError(
            f'{source}: segment {index} ({SEGMENT_NAMES[index]}) is {kind}-compressed '
            f'({len(blob)} stored bytes, {size} expected) and could not be decompressed: {e}'
        ) from e
    if len(out) != size:
        raise NsoError(
            f'{source}: segment {index} ({SEGMENT_NAMES[index]}) decompressed to {len(out)} bytes, '
            f'the header says {size}'
        )
    return out


def _segments(data, source):
    """Validate the header and every stored segment before any decompression."""
    if len(data) < HEADER_SIZE:
        raise NsoError(f'{source}: {len(data)} bytes is shorter than the {HEADER_SIZE}-byte NSO header')
    if data[:4] != b'NSO0':
        raise NsoError(f'{source}: not an NSO (no NSO0 magic): is the dump decrypted?')

    flags = struct.unpack_from('<I', data, 0x0C)[0]
    out = []
    for i in range(3):
        foff, moff, size = struct.unpack_from('<III', data, SEG_HDR[i])
        fsize = struct.unpack_from('<I', data, SEG_FILE_SIZE[i])[0]
        name = SEGMENT_NAMES[i]
        if size and not fsize:
            raise NsoError(f'{source}: segment {i} ({name}) has memory size {size} but no stored bytes')
        if foff < HEADER_SIZE and fsize:
            raise NsoError(
                f'{source}: segment {i} ({name}) starts at file offset 0x{foff:X}, inside the '
                f'{HEADER_SIZE}-byte NSO header'
            )
        if foff + fsize > len(data):
            raise NsoError(
                f'{source}: segment {i} ({name}) is truncated: its {fsize} stored bytes run to '
                f'0x{foff + fsize:X}, but the file is {len(data)} bytes (0x{len(data):X}). '
                'The ExeFS copy or the dump is incomplete.'
            )
        compressed = bool(flags & (1 << i))
        if not compressed and fsize != size:
            raise NsoError(
                f'{source}: segment {i} ({name}) is not marked compressed but stores {fsize} bytes '
                f'for a {size}-byte segment'
            )
        out.append((foff, moff, size, fsize, compressed))

    # A stray patch can leave two valid-looking segment ranges on top of one
    # another. Decompressing each one would succeed, then the rebuilt NSO would
    # carry the same bytes twice. Refuse the layout before any decoder runs.
    extents = sorted(
        (foff, foff + fsize, i)
        for i, (foff, _moff, _size, fsize, _compressed) in enumerate(out)
        if fsize
    )
    for (start, end, i), (next_start, _next_end, j) in zip(extents, extents[1:]):
        if next_start < end:
            raise NsoError(
                f'{source}: segment {j} ({SEGMENT_NAMES[j]}) starts at file offset '
                f'0x{next_start:X}, inside segment {i} ({SEGMENT_NAMES[i]}, '
                f'0x{start:X}-0x{end:X}); the ExeFS copy has overlapping segments'
            )
    return flags, out


def unpack(data, source='<memory>'):
    flags, layout = _segments(data, source)
    segs = []
    for i, (foff, _moff, size, fsize, compressed) in enumerate(layout):
        blob = data[foff:foff + fsize]
        seg = _decompress(blob, size, compressed, flags, i, source)
        if flags & (8 << i):
            want = data[SEG_HASH + 32 * i:SEG_HASH + 32 * (i + 1)]
            if hashlib.sha256(seg).digest() != want:
                raise NsoError(
                    f'{source}: segment {i} ({SEGMENT_NAMES[i]}) SHA-256 does not match the header '
                    '(a damaged or different dump)'
                )
        segs.append(seg)

    hdr = bytearray(data[:HEADER_SIZE])
    off = HEADER_SIZE
    for i, seg in enumerate(segs):
        _, moff, size, _, _ = layout[i]
        struct.pack_into('<III', hdr, SEG_HDR[i], off, moff, size)
        struct.pack_into('<I', hdr, SEG_FILE_SIZE[i], size)
        off += size
    struct.pack_into('<I', hdr, 0x0C, flags & 0x38)
    out = bytes(hdr) + b''.join(segs)
    if len(out) != HEADER_SIZE + sum(s[2] for s in layout):
        raise NsoError(f'{source}: rebuilt NSO is {len(out)} bytes, its header describes a different size')
    return out, flags


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('input', help='the NSO to read (for example <dump>/exefs/main)')
    ap.add_argument('output', help='where to write the uncompressed NSO')
    a = ap.parse_args()
    try:
        with open(a.input, 'rb') as f:
            data = f.read()
        out, flags = unpack(data, a.input)
    except (OSError, NsoError) as e:
        sys.exit(f'nso_unpack: {e}')
    os.makedirs(os.path.dirname(os.path.abspath(a.output)), exist_ok=True)
    tmp = a.output + '.tmp'
    with open(tmp, 'wb') as f:
        f.write(out)
    os.replace(tmp, a.output)
    kind = 'ZBIC' if flags & FLAG_ZBIC else ('LZ4' if flags & 7 else 'uncompressed')
    print(f'{a.input}: {kind}, {len(data)} -> {len(out)} bytes, sha256 {hashlib.sha256(out).hexdigest()}')


if __name__ == '__main__':
    main()
