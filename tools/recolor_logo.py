#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build the EmblemWeave wordmark colourways from the supplied master artwork.

The master wordmark (`assets/branding/masters/EmblemWeave2.png`) has four
layers: a dark navy outline and drop shadow, a silver rim, metallic silver-white
letters on "Emblem", and metallic blue letters on "Weave". A single flat colour
filter would merge those layers, so this tool classifies each visible pixel by
hue, saturation and brightness and recolours each material separately:

* dark pixels -> the colourway's deep outline;
* blue pixels above the outline brightness -> the colourway's accent (blue,
  royal blue, ember orange, emerald, ice blue, hot pink or turquoise);
* the remaining low-saturation pixels -> the colourway's light metal.

Only hue and saturation move to the target material; brightness stays relative
to the source brightness in that material, so bevels, highlights, shadows and
the layered outline structure survive. Alpha is copied unchanged. The XiØN
colourway uses the trimmed master pixels themselves, with no recolouring;
the Light (white) scheme in the launcher draws that same master artwork.

The tool also trims the master's transparent margin to an 855x265 canvas with an
8 px margin so the launcher lays every theme out at the same aspect ratio.

Usage:
  python tools/recolor_logo.py
  python tools/recolor_logo.py --out assets/branding
  python tools/recolor_logo.py --themes ember frost
"""

from __future__ import annotations

import argparse
import colorsys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MASTER = "assets/branding/masters/EmblemWeave2.png"
DEFAULT_OUT = "assets/branding"
MARGIN = 8
THEME_ORDER = ("xion", "fe", "ember", "verdant", "frost", "arcade", "recomplauncher")

# Target materials per theme, using the exact Palette tokens from
# apps/emblemweave/src/theme.rs: `gold` for the light metal, `accent` for the
# blue Weave letters, and `panel` / `surface` for the deep outline.
THEMES = {
    "fe": {"light": "#d9b65a", "accent": "#2e5fd8", "outline": "#0d142a"},
    "ember": {"light": "#f4c15a", "accent": "#f97316", "outline": "#1a0a08"},
    "verdant": {"light": "#d9c56a", "accent": "#10b981", "outline": "#081a12"},
    "frost": {"light": "#cfe3f2", "accent": "#38bdf8", "outline": "#0a1724"},
    "arcade": {"light": "#ffd23f", "accent": "#ff2e97", "outline": "#150d2b"},
    "recomplauncher": {"light": "#dcebf5", "accent": "#28d9d1", "outline": "#0b1929"},
}


def rgb_to_hsv_array(rgb: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Vectorised RGB -> HSV for a float array in 0..1 (H in 0..1)."""
    r, g, b = rgb[..., 0], rgb[..., 1], rgb[..., 2]
    mx = rgb.max(axis=-1)
    mn = rgb.min(axis=-1)
    delta = mx - mn
    hue = np.zeros_like(mx)
    moving = delta > 1e-8
    red = moving & (mx == r)
    green = moving & (mx == g) & ~red
    blue = moving & ~red & ~green
    hue[red] = ((g[red] - b[red]) / delta[red]) % 6.0
    hue[green] = (b[green] - r[green]) / delta[green] + 2.0
    hue[blue] = (r[blue] - g[blue]) / delta[blue] + 4.0
    hue = (hue / 6.0) % 1.0
    sat = np.zeros_like(mx)
    sat[moving] = delta[moving] / np.maximum(mx[moving], 1e-8)
    return hue, sat, mx


def hsv_to_rgb_array(hue: np.ndarray, sat: np.ndarray, val: np.ndarray) -> np.ndarray:
    """Vectorised HSV -> RGB for arrays in 0..1."""
    h6 = (hue % 1.0) * 6.0
    sector = np.floor(h6).astype(np.int32) % 6
    frac = h6 - np.floor(h6)
    p = val * (1.0 - sat)
    q = val * (1.0 - frac * sat)
    t = val * (1.0 - (1.0 - frac) * sat)
    r = np.choose(sector, [val, q, p, p, t, val])
    g = np.choose(sector, [t, val, val, q, p, p])
    b = np.choose(sector, [p, p, t, val, val, q])
    return np.stack([r, g, b], axis=-1)


def hex_hsv(colour: str) -> tuple[float, float, float]:
    r, g, b = (int(colour[i : i + 2], 16) / 255.0 for i in (1, 3, 5))
    return colorsys.rgb_to_hsv(r, g, b)


def trim_master(image: Image.Image, margin: int = MARGIN) -> Image.Image:
    """Crop to the visible artwork and keep a small transparent margin."""
    image = image.convert("RGBA")
    alpha = np.asarray(image)[..., 3]
    ys, xs = np.where(alpha > 0)
    if not len(xs):
        raise SystemExit("the master wordmark has no visible artwork")
    left = max(0, int(xs.min()) - margin)
    top = max(0, int(ys.min()) - margin)
    right = min(image.width, int(xs.max()) + 1 + margin)
    bottom = min(image.height, int(ys.max()) + 1 + margin)
    return image.crop((left, top, right, bottom))


def recolor(master: Image.Image, light: str, accent: str, outline: str) -> Image.Image:
    """Return a derivative with each material recoloured separately."""
    rgba = np.asarray(master.convert("RGBA")).astype(np.float32) / 255.0
    rgb, alpha = rgba[..., :3], rgba[..., 3]
    hue, sat, val = rgb_to_hsv_array(rgb)

    # The master's coloured layers sit between 190 and 258 degrees. Dark navy
    # pixels (outline and shadow) stay in the outline material even though they
    # are blue-tinted; brighter blue pixels form the accent material.
    blue = (hue >= 190.0 / 360.0) & (hue <= 258.0 / 360.0) & (sat > 0.22) & (val > 0.08)
    dark = val < 0.34
    accent_mask = blue & ~dark
    outline_mask = dark
    light_mask = ~blue & ~dark

    # Reference brightness and saturation measured from the master's layers.
    # Keeping these fixed makes every run deterministic and makes a theme change
    # only a change of target hue/saturation/brightness.
    refs = {
        "light": (light_mask, 0.86, 0.075),
        "accent": (accent_mask, 0.74, 0.80),
        "outline": (outline_mask, 0.24, 0.62),
    }
    out = rgb.copy()
    for name, (mask, v_ref, s_ref) in refs.items():
        target_h, target_s, target_v = hex_hsv({"light": light, "accent": accent, "outline": outline}[name])
        new_h = np.full_like(val, target_h)
        # Near-white specular highlights have almost no saturation in the
        # master, so they stay pale; mid-tones take the target material colour.
        new_s = np.clip(target_s * (sat / max(s_ref, 1e-3)), 0.0, 1.0)
        new_v = np.clip(val * (target_v / v_ref), 0.0, 1.0)
        new_rgb = hsv_to_rgb_array(new_h, new_s, new_v)
        out[mask] = new_rgb[mask]

    result = np.dstack([out, alpha])
    pixels = (np.clip(result, 0.0, 1.0) * 255.0 + 0.5).astype(np.uint8)
    pixels[pixels[..., 3] == 0, :3] = 0
    return Image.fromarray(pixels, "RGBA")


def build(master_path: Path, out_dir: Path, themes: list[str]) -> list[Path]:
    source = Image.open(master_path)
    trimmed = trim_master(source)
    out_dir.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    for theme in THEME_ORDER:
        if themes and theme not in themes:
            continue
        if theme == "xion":
            image = trimmed.copy()
        else:
            image = recolor(trimmed, **THEMES[theme])
        target = out_dir / f"logo-{theme}.png"
        image.save(target, format="PNG", optimize=True, compress_level=9)
        written.append(target)
        print(f"wrote {target} ({image.width}x{image.height})")
    return written


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--master", default=DEFAULT_MASTER, help="master wordmark PNG")
    parser.add_argument("--out", default=DEFAULT_OUT, help="output directory")
    parser.add_argument(
        "--themes",
        nargs="+",
        choices=[t for t in THEME_ORDER if t != "xion"],
        help="only build these theme variants (xion is always available)",
    )
    parser.add_argument("--xion-only", action="store_true", help="build only logo-xion.png")
    args = parser.parse_args()

    master = Path(args.master)
    if not master.is_absolute():
        master = ROOT / master
    out = Path(args.out)
    if not out.is_absolute():
        out = ROOT / out
    themes = ["xion"] if args.xion_only else (args.themes or [])
    build(master, out, themes)


if __name__ == "__main__":
    main()
