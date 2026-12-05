"""Report channel statistics of a PNG, to check a captured frame came through the grade.

Reads 8-bit RGB/RGBA, non-interlaced PNGs with the standard library only (zlib), so it runs
wherever the game was built without Pillow. Prints per-channel mean and the largest R/G/B spread
a pixel shows: a grayscale capture sits at 0 there whatever the scene content.
"""
import struct
import sys
import zlib


def read_png(path):
    data = open(path, "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise SystemExit(f"{path}: not a PNG")
    pos, idat, width = 8, b"", None
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", body)
            if depth != 8 or color not in (2, 6) or interlace:
                raise SystemExit(f"{path}: only 8-bit RGB/RGBA non-interlaced is read (depth {depth}, color {color})")
            channels = 3 if color == 2 else 4
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    raw = zlib.decompress(idat)
    stride = width * channels
    out, prev = [], bytearray(stride)
    i = 0
    for _ in range(height):
        filt = raw[i]
        i += 1
        line = bytearray(raw[i:i + stride])
        i += stride
        for x in range(stride):
            a = line[x - channels] if x >= channels else 0
            b = prev[x]
            c = prev[x - channels] if x >= channels else 0
            if filt == 1:
                line[x] = (line[x] + a) & 0xFF
            elif filt == 2:
                line[x] = (line[x] + b) & 0xFF
            elif filt == 3:
                line[x] = (line[x] + (a + b) // 2) & 0xFF
            elif filt == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[x] = (line[x] + pred) & 0xFF
        out.append(bytes(line))
        prev = line
    return width, height, channels, out


def main(path):
    width, height, channels, rows = read_png(path)
    sums = [0, 0, 0]
    biggest_spread = 0
    pixels = 0
    distinct = set()
    for row in rows:
        for x in range(0, len(row), channels):
            r, g, b = row[x], row[x + 1], row[x + 2]
            sums[0] += r
            sums[1] += g
            sums[2] += b
            spread = max(r, g, b) - min(r, g, b)
            if spread > biggest_spread:
                biggest_spread = spread
            distinct.add((r, g, b))
            pixels += 1
    means = [round(s / pixels, 2) for s in sums]
    print(f"{path}")
    print(f"  {width}x{height}, {channels} channel(s), {pixels} pixels, {len(distinct)} distinct colours")
    print(f"  mean R,G,B = {means}")
    print(f"  largest per-pixel R/G/B spread = {biggest_spread}")
    luminance = [0.2126 * m for m in means]
    del luminance
    return biggest_spread


if __name__ == "__main__":
    spread = main(sys.argv[1])
    print("VERDICT:", "grayscale (grade applied)" if spread <= 2 else f"not grayscale (spread {spread})")
