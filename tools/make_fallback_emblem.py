#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Generate the 192 px fallback-page emblem from the branding master."""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "assets" / "branding" / "icon-source.png"
TARGET = ROOT / "fallback" / "emblem.webp"
SIZE = 192


def main() -> None:
    with Image.open(SOURCE) as image:
        emblem = image.convert("RGBA").resize((SIZE, SIZE), Image.LANCZOS)
    TARGET.parent.mkdir(parents=True, exist_ok=True)
    emblem.save(TARGET, "WEBP", quality=86, method=6)
    print(f"wrote {TARGET.relative_to(ROOT)} ({SIZE}x{SIZE})")


if __name__ == "__main__":
    main()
