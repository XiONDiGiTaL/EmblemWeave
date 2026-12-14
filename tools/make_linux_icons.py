#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build the Linux hicolor icon set from the official EmblemWeave artwork.

KDE, GNOME and the other desktops look a program's icon up by name in the
hicolor theme, so the launcher needs one PNG per size under
`<prefix>/share/icons/hicolor/<size>x<size>/apps/emblemweave.png`. This tool
writes that tree into `packaging/linux/icons`, and `tools/install_linux_desktop.py`
copies it into `~/.local/share` (or a system prefix).

  python tools/make_linux_icons.py

The crop is the one `tools/make_icon_from_png.py` uses for the Windows icon:
trimmed to the visible edge, centered on a transparent square with a 5% margin.
"""

from __future__ import annotations

import argparse
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SIZES = [16, 24, 32, 48, 64, 128, 256, 512]
ICON_NAME = "emblemweave"


def square_artwork(image: Image.Image) -> Image.Image:
    alpha = image.getchannel("A")
    box = alpha.getbbox()
    if box is None:
        mask = image.convert("RGB").point(lambda v: 255 if v < 244 else 0)
        box = mask.getbbox()
    if box is None:
        raise SystemExit("the source has no visible artwork")
    left, top, right, bottom = box
    width, height = right - left, bottom - top
    side = int(max(width, height) * 1.10)
    cx, cy = (left + right) // 2, (top + bottom) // 2
    sx = max(0, min(cx - side // 2, image.width - side))
    sy = max(0, min(cy - side // 2, image.height - side))
    side = min(side, image.width - sx, image.height - sy)
    return image.crop((sx, sy, sx + side, sy + side))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--source", default="assets/branding/icon-source.png")
    ap.add_argument("--out", default="packaging/linux/icons")
    args = ap.parse_args()

    source = Path(args.source)
    if not source.is_absolute():
        source = ROOT / source
    out = Path(args.out)
    if not out.is_absolute():
        out = ROOT / out

    image = Image.open(source).convert("RGBA")
    art = square_artwork(image)
    # One large master, then every size from it: resizing 512 down keeps the
    # small sizes clean, and each size is drawn once at its own edge length.
    master = art.resize((512, 512), Image.LANCZOS)
    canvas = Image.new("RGBA", (512, 512), (0, 0, 0, 0))
    canvas.alpha_composite(master)

    written = []
    for size in SIZES:
        target = out / "hicolor" / f"{size}x{size}" / "apps" / f"{ICON_NAME}.png"
        target.parent.mkdir(parents=True, exist_ok=True)
        canvas.resize((size, size), Image.LANCZOS).save(target, format="PNG", optimize=True)
        written.append(target.relative_to(ROOT))
    print(f"wrote {len(written)} icons under {out.relative_to(ROOT)} from {source.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
