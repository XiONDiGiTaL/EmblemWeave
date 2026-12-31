#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build the Android launcher icon resources from the official EmblemWeave artwork.

Both Android projects read their launcher identity from `assets/branding/icon-source.png`:
the launcher shell and the game runtime.  The original transparent emblem is kept intact:
the adaptive foreground layer centers the trimmed artwork (60 dp wide) on an opaque brand-navy
background, and the legacy icons composite the same artwork on that navy.  About 0.16% of opaque
pixels fall outside the 72 dp circular mask and about 2% outside the 66 dp safe circle at the outer
wing tips.  Nothing is redrawn or cropped; the source image is only read.

  python tools/make_android_icons.py
"""

from __future__ import annotations

import argparse
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
DENSITIES = {"mdpi": 1.0, "hdpi": 1.5, "xhdpi": 2.0, "xxhdpi": 3.0, "xxxhdpi": 4.0}
LEGACY_SIZES_DP = {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}
RES_DIRS = (
    "android/app/src/main/res",
    "engine/fefw-recomp/android-game/app/src/main/res",
)
# The dominant dark navy of the emblem (shield interior).  A solid layer keeps the
# logo's white and blue edges legible under every launcher mask.
BACKGROUND = "#081838"
# 108 dp adaptive layer; 60 dp of visible artwork clips about 0.16% of opaque pixels under a
# 72 dp circular mask, with about 2% outside the 66 dp safe circle at the outer wing tips.
ADAPTIVE_LAYER_DP = 108.0
ADAPTIVE_ART_DP = 60.0
LEGACY_ART_FRACTION = 0.82

ADAPTIVE_XML = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
"""

COLORS_XML = f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">{BACKGROUND}</color>
</resources>
"""


def load_artwork(source: Path) -> Image.Image:
    image = Image.open(source).convert("RGBA")
    box = image.getchannel("A").getbbox()
    if box is None:
        raise SystemExit(f"{source} has no visible artwork")
    return image.crop(box)


def compose_on_navy(art: Image.Image, fraction: float) -> Image.Image:
    """Center the trimmed artwork on a square navy canvas."""
    side = 512
    canvas = Image.new("RGBA", (side, side), BACKGROUND)
    width = max(1, round(side * fraction))
    height = max(1, round(width * art.height / art.width))
    scaled = art.resize((width, height), Image.LANCZOS)
    canvas.alpha_composite(scaled, ((side - width) // 2, (side - height) // 2))
    return canvas.convert("RGB")


def compose_adaptive_foreground(art: Image.Image) -> Image.Image:
    """Transparent 108 dp layer with the 60 dp artwork centered on it."""
    side = 432  # xxxhdpi
    canvas = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    width = max(1, round(side * ADAPTIVE_ART_DP / ADAPTIVE_LAYER_DP))
    height = max(1, round(width * art.height / art.width))
    scaled = art.resize((width, height), Image.LANCZOS)
    canvas.alpha_composite(scaled, ((side - width) // 2, (side - height) // 2))
    return canvas


def write_tree(res_root: Path, legacy: Image.Image, foreground: Image.Image) -> int:
    written = 0
    anydpi = res_root / "mipmap-anydpi-v26"
    anydpi.mkdir(parents=True, exist_ok=True)
    for name in ("ic_launcher.xml", "ic_launcher_round.xml"):
        target = anydpi / name
        target.write_text(ADAPTIVE_XML, encoding="utf-8", newline="\n")
        written += 1

    values = res_root / "values"
    values.mkdir(parents=True, exist_ok=True)
    (values / "colors.xml").write_text(COLORS_XML, encoding="utf-8", newline="\n")
    written += 1

    for density, scale in DENSITIES.items():
        folder = res_root / f"mipmap-{density}"
        folder.mkdir(parents=True, exist_ok=True)

        side = round(ADAPTIVE_LAYER_DP * scale)
        foreground.resize((side, side), Image.LANCZOS).save(
            folder / "ic_launcher_foreground.png", format="PNG", optimize=True
        )
        written += 1

        legacy_side = LEGACY_SIZES_DP[density]
        legacy.resize((legacy_side, legacy_side), Image.LANCZOS).save(
            folder / "ic_launcher.png", format="PNG", optimize=True
        )
        written += 1
    return written


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--source", default="assets/branding/icon-source.png")
    args = ap.parse_args()

    source = Path(args.source)
    if not source.is_absolute():
        source = ROOT / source
    art = load_artwork(source)
    legacy = compose_on_navy(art, LEGACY_ART_FRACTION)
    foreground = compose_adaptive_foreground(art)

    total = 0
    for rel in RES_DIRS:
        res_root = ROOT / rel
        total += write_tree(res_root, legacy, foreground)
    print(f"wrote {total} Android icon resources under {len(RES_DIRS)} projects from {source.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
