#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Tests for the EmblemWeave branding assets and their reproducible workflow."""

from __future__ import annotations

import hashlib
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import recolor_logo  # noqa: E402

THEMES = ("xion", "fe", "ember", "verdant", "frost", "arcade", "recomplauncher")
WORDMARK_SIZE = (855, 265)
MASTER_EMBLEM_SHA256 = "834975965df5f1fced070c834928fadada43c2de686bf1fce60be68514db2028"
MASTER_WORDMARK_SHA256 = "98a1b4d22947a6997fdf7922c39ca94c947ebac95914a63f9f66868e731fb790"
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def ico_sizes(path: Path) -> list[int]:
    data = path.read_bytes()
    reserved, kind, count = struct.unpack_from("<HHH", data, 0)
    assert (reserved, kind) == (0, 1), "not an ICO file"
    sizes = []
    for index in range(count):
        width, height = struct.unpack_from("<BB", data, 6 + 16 * index)
        sizes.append(width or 256)
        assert width == height or width == 0 and height == 0, "icon entry is not square"
    return sizes


class BrandingAssetTests(unittest.TestCase):
    def test_masters_and_emblem_copy_are_intact(self):
        masters = ROOT / "assets" / "branding" / "masters"
        emblem = masters / "EmblemWeaveLogo.png"
        wordmark = masters / "EmblemWeave2.png"
        self.assertEqual(sha256(emblem), MASTER_EMBLEM_SHA256)
        self.assertEqual(sha256(wordmark), MASTER_WORDMARK_SHA256)
        self.assertEqual(
            sha256(ROOT / "assets" / "branding" / "icon-source.png"),
            MASTER_EMBLEM_SHA256,
            "asset icon-source.png must be the standalone emblem master",
        )
        with Image.open(emblem) as image:
            self.assertEqual((image.size, image.mode), ((1024, 1024), "RGBA"))
        with Image.open(wordmark) as image:
            self.assertEqual((image.size, image.mode), ((1000, 1000), "RGBA"))

    def test_theme_wordmarks_are_trimmed_transparent_and_distinct(self):
        branding = ROOT / "assets" / "branding"
        hashes = []
        alpha_masters = None
        for theme in THEMES:
            path = branding / f"logo-{theme}.png"
            with Image.open(path) as image:
                self.assertEqual(image.format, "PNG")
                self.assertEqual(image.size, WORDMARK_SIZE, path.name)
                self.assertEqual(image.mode, "RGBA", path.name)
                rgba = image.convert("RGBA")
                self.assertEqual(rgba.getpixel((0, 0))[3], 0, path.name)
                self.assertEqual(rgba.getpixel((854, 0))[3], 0, path.name)
                self.assertEqual(rgba.getpixel((0, 264))[3], 0, path.name)
                self.assertEqual(rgba.getpixel((854, 264))[3], 0, path.name)
                alpha = rgba.getchannel("A").tobytes()
                self.assertGreater(alpha.count(255), 20000, path.name)
                self.assertGreater(alpha.count(0), 80000, path.name)
                if alpha_masters is None:
                    alpha_masters = alpha
                else:
                    self.assertEqual(alpha, alpha_masters, f"{theme} changed the master silhouette")
            hashes.append(sha256(path))
        self.assertEqual(len(set(hashes)), len(THEMES), "theme variants must not be duplicates")

    def test_generator_reproduces_every_checked_in_wordmark(self):
        branding = ROOT / "assets" / "branding"
        with tempfile.TemporaryDirectory() as temp:
            written = recolor_logo.build(
                branding / "masters" / "EmblemWeave2.png", Path(temp), []
            )
            self.assertEqual([p.name for p in written], [f"logo-{t}.png" for t in THEMES])
            for path in written:
                expected = branding / path.name
                # PNG encoders can compress identical pixels differently.
                with Image.open(path) as actual, Image.open(expected) as reference:
                    self.assertEqual(
                        actual,
                        reference,
                        f"{path.name} is stale: run python tools/recolor_logo.py",
                    )

    def test_emblem_icons_sizes_and_alpha(self):
        icon_png = ROOT / "apps" / "emblemweave" / "assets" / "icon.png"
        with Image.open(icon_png) as image:
            self.assertEqual((image.size, image.mode), ((256, 256), "RGBA"))
            self.assertEqual(image.getpixel((0, 0))[3], 0)
        for ico in (
            ROOT / "apps" / "emblemweave" / "assets" / "icon.ico",
            ROOT / "engine" / "weavecore" / "game-build" / "weavecore" / "res" / "weavecore.ico",
        ):
            self.assertEqual(ico_sizes(ico), ICO_SIZES, str(ico))
        linux = ROOT / "packaging" / "linux" / "icons" / "hicolor"
        for size in (16, 24, 32, 48, 64, 128, 256, 512):
            path = linux / f"{size}x{size}" / "apps" / "emblemweave.png"
            with Image.open(path) as image:
                self.assertEqual(image.size, (size, size), str(path))
                self.assertEqual(image.mode, "RGBA", str(path))

    def test_theme_recipes_use_theme_palette_tokens(self):
        theme = (ROOT / "apps" / "emblemweave" / "src" / "theme.rs").read_text(encoding="utf-8")
        blocks = {}
        for name, arm in (("arcade", "Arcade"), ("fe", "Fe"), ("ember", "Ember"), ("verdant", "Verdant"), ("frost", "Frost"), ("recomplauncher", "RecompLauncher")):
            start = theme.index(f"Scheme::{arm} => Palette {{")
            end = theme.index("logo: crate::logo::", start)
            blocks[name] = theme[start:end]
        tokens = {
            "light": "gold",
            "accent": "accent",
            "outline": None,  # panel or surface, checked below
        }
        for name, recipe in recolor_logo.THEMES.items():
            block = blocks[name]
            for part, token in tokens.items():
                value = recipe[part].lstrip("#").upper()
                if token is None:
                    expected = re.findall(r"(?:panel|surface|ink): rgb\(0x([0-9A-F]{2}), 0x([0-9A-F]{2}), 0x([0-9A-F]{2})\)", block)
                    allowed = {"".join(m) for m in expected}
                    self.assertIn(value, allowed, f"{name} outline {value} is not a panel/surface/ink token")
                else:
                    match = re.search(rf"{token}: rgb\(0x([0-9A-F]{{2}}), 0x([0-9A-F]{{2}}), 0x([0-9A-F]{{2}})\)", block)
                    self.assertIsNotNone(match, f"{name} has no {token} token")
                    self.assertEqual(value, "".join(match.groups()), f"{name} {part} must match theme {token}")

    def test_f1_menu_header_is_generated_from_the_emblem_master(self):
        header_path = (
            ROOT
            / "engine"
            / "weavecore"
            / "runtime"
            / "games"
            / "fortunesweave"
            / "fortunesweave_logo_rgba.h"
        )
        header = header_path.read_text(encoding="utf-8")
        self.assertIn("assets/branding/icon-source.png", header)
        self.assertIn("kLogoPx = 96", header)
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp) / "fortunesweave_logo_rgba.h"
            subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "tools" / "make_menu_logo.py"),
                    "--out",
                    str(target),
                ],
                check=True,
                capture_output=True,
                cwd=ROOT,
            )
            self.assertEqual(
                target.read_text(encoding="utf-8"),
                header,
                "fortunesweave_logo_rgba.h is stale: run python tools/make_menu_logo.py",
            )

    def test_website_and_fallback_use_the_new_branding(self):
        docs = ROOT / "docs"
        self.assertEqual(
            sha256(docs / "branding" / "logo.png"),
            MASTER_EMBLEM_SHA256,
            "docs/branding/logo.png must be the standalone emblem master",
        )
        self.assertEqual(
            sha256(docs / "branding" / "logo-arcade.png"),
            sha256(ROOT / "assets" / "branding" / "logo-arcade.png"),
        )
        index = (docs / "index.html").read_text(encoding="utf-8")
        self.assertIn('src="branding/logo.png"', index)
        self.assertIn('content="branding/logo.png"', index)
        for page in ("index.html", "privacy.html", "terms.html"):
            html = (docs / page).read_text(encoding="utf-8")
            self.assertIn('class="brand-mark" src="branding/logo.png"', html, page)
            self.assertNotIn('class="brand-mark">EW<', html, page)
        fallback = (ROOT / "fallback" / "index.html").read_text(encoding="utf-8")
        self.assertIn('src="emblem.webp"', fallback)
        self.assertIn("EmblemWeave emblem", fallback)
        with Image.open(ROOT / "fallback" / "emblem.webp") as emblem:
            self.assertEqual((emblem.size, emblem.mode), ((192, 192), "RGBA"))
        self.assertIn('"/emblem.webp"', (ROOT / "fallback" / "worker.js").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
