#!/usr/bin/env python3
"""Check documentation links, anchors, hub coverage, and house style."""

from __future__ import annotations

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
EXCLUDED_PREFIXES = (
    "vendor/",
    "engine/weavecore/runtime/third_party/",
    "engine/weavecore/game-build/weavecore/third_party/",
)
FENCE_RE = re.compile(r"(?ms)^[ \t]*```[^\n]*\n.*?^[ \t]*```[ \t]*$")
INLINE_CODE_RE = re.compile(r"`+[^`\n]*`+")
MD_LINK_RE = re.compile(r"!?\[[^\]\n]*\]\(\s*(?:<([^>\n]+)>|([^)\s]+))")
MD_REF_RE = re.compile(r"(?m)^[ \t]*\[[^\]]+\]:\s*(?:<([^>\n]+)>|(\S+))")
HTML_ATTR_RE = re.compile(r"""(?:href|src)\s*=\s*["']([^"']+)["']""", re.IGNORECASE)
SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")


def tracked_docs() -> list[Path]:
    try:
        output = subprocess.check_output(
            ["git", "ls-files", "-z"], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        )
        files = [ROOT / path for path in output.split("\0") if path]
    except (OSError, subprocess.CalledProcessError):
        files = [
            path
            for path in ROOT.rglob("*")
            if path.is_file()
            and not any(part in {".git", "target", "vendor"} for part in path.parts)
        ]
    checked = []
    for path in files:
        if not path.is_file():
            continue
        rel = path.relative_to(ROOT).as_posix()
        suffix = path.suffix.lower()
        if rel.startswith(EXCLUDED_PREFIXES):
            continue
        if suffix == ".md" or (suffix == ".html" and (rel.startswith("docs/") or rel == "fallback/index.html")):
            checked.append(path)
    return checked


def blank_code(text: str) -> str:
    def keep_newlines(match: re.Match[str]) -> str:
        return re.sub(r"[^\n]", " ", match.group(0))

    text = FENCE_RE.sub(keep_newlines, text)
    return INLINE_CODE_RE.sub(keep_newlines, text)


def local_target(raw: str) -> str | None:
    target = raw.strip()
    if target.startswith("<") and target.endswith(">"):
        target = target[1:-1].strip()
    if not target or target.startswith(("#", "/", "//")):
        return None
    if SCHEME_RE.match(target):
        return None
    target = target.split("#", 1)[0].split("?", 1)[0]
    if not target:
        return None
    return unquote(target)


def check_file(path: Path) -> list[str]:
    text = blank_code(path.read_text(encoding="utf-8"))
    patterns = [MD_LINK_RE, MD_REF_RE, HTML_ATTR_RE] if path.suffix.lower() == ".md" else [HTML_ATTR_RE]
    errors = []
    for pattern in patterns:
        for match in pattern.finditer(text):
            raw = next((group for group in match.groups() if group), "")
            target = local_target(raw)
            if target is None:
                continue
            resolved = (path.parent / target).resolve()
            if not resolved.exists():
                line = text.count("\n", 0, match.start()) + 1
                errors.append(f"{path.relative_to(ROOT).as_posix()}:{line}: {raw}")
    return errors


def heading_slug(text: str) -> str:
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text).replace("`", "").strip().lower()
    text = re.sub(r"[^\w\- ]", "", text, flags=re.UNICODE)
    return text.replace(" ", "-")


def markdown_anchors(path: Path) -> set[str]:
    text = blank_code(path.read_text(encoding="utf-8"))
    anchors: set[str] = set()
    seen: Counter[str] = Counter()
    for match in re.finditer(r"(?m)^#{1,6}\s+(.+?)\s*#*\s*$", text):
        slug = heading_slug(match.group(1))
        count = seen[slug]
        seen[slug] += 1
        anchors.add(slug if count == 0 else f"{slug}-{count}")
    return anchors


def check_anchors(path: Path, anchor_cache: dict[Path, set[str]]) -> list[str]:
    rel = path.relative_to(ROOT).as_posix()
    if rel != "README.md" and not rel.startswith("docs/"):
        return []
    text = blank_code(path.read_text(encoding="utf-8"))
    patterns = [MD_LINK_RE, MD_REF_RE, HTML_ATTR_RE] if path.suffix.lower() == ".md" else [HTML_ATTR_RE]
    errors = []
    for pattern in patterns:
        for match in pattern.finditer(text):
            raw = next((group for group in match.groups() if group), "").strip()
            if SCHEME_RE.match(raw) or raw.startswith(("/", "//")) or "#" not in raw:
                continue
            target_name, fragment = raw.split("#", 1)
            fragment = unquote(fragment.split("?", 1)[0]).lower()
            if not fragment:
                continue
            target = path if not target_name else (path.parent / unquote(target_name)).resolve()
            if target.suffix.lower() != ".md" or not target.exists():
                continue
            if target not in anchor_cache:
                anchor_cache[target] = markdown_anchors(target)
            if fragment not in anchor_cache[target]:
                line = text.count("\n", 0, match.start()) + 1
                errors.append(f"{rel}:{line}: missing anchor {raw}")
    return errors


def linked_top_docs(text: str) -> list[str]:
    return [
        match.group(1)
        for match in re.finditer(r"\]\(([A-Z0-9_]+\.md)(?:#[^)]+)?\)", text)
    ]


def check_hubs(files: list[Path]) -> list[str]:
    top_docs = sorted(
        path.name
        for path in files
        if path.parent == ROOT / "docs" and path.suffix.lower() == ".md"
    )
    errors = []

    guides = (ROOT / "docs" / "GUIDES.md").read_text(encoding="utf-8")
    start = guides.find("## 🚀 Start here")
    end = guides.find("## 🎮 Two in-game menus")
    if start < 0 or end < 0 or end <= start:
        errors.append("docs/GUIDES.md: category section markers are missing")
    else:
        listed = linked_top_docs(guides[start:end])
        if sorted(listed) != top_docs or len(listed) != len(set(listed)):
            missing = sorted(set(top_docs) - set(listed))
            extra = sorted(set(listed) - set(top_docs))
            duplicates = sorted(name for name, count in Counter(listed).items() if count > 1)
            errors.append(
                "docs/GUIDES.md: category coverage mismatch "
                f"(missing={missing}, extra={extra}, duplicates={duplicates})"
            )

    index = (ROOT / "docs" / "INDEX.md").read_text(encoding="utf-8")
    start = index.find("## 🔤 Alphabetical index")
    end = index.find("## 🗂️ Subfolders")
    if start < 0 or end < 0 or end <= start:
        errors.append("docs/INDEX.md: alphabetical section markers are missing")
    else:
        listed = linked_top_docs(index[start:end])
        if listed != top_docs:
            errors.append(
                "docs/INDEX.md: alphabetical index must list every top-level "
                f"document once, in order (expected={top_docs}, found={listed})"
            )
    return errors


def check_house_style(files: list[Path]) -> list[str]:
    errors = []
    for path in files:
        rel = path.relative_to(ROOT).as_posix()
        if rel != "README.md" and not rel.startswith("docs/"):
            continue
        if "\u2014" in path.read_text(encoding="utf-8"):
            errors.append(f"{rel}: contains an em dash")
    return errors


def main() -> int:
    files = tracked_docs()
    errors: list[str] = []
    anchor_cache: dict[Path, set[str]] = {}
    for path in files:
        errors.extend(check_file(path))
        errors.extend(check_anchors(path, anchor_cache))
    errors.extend(check_hubs(files))
    errors.extend(check_house_style(files))
    if errors:
        print("Documentation check failed:", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        return 1
    print(f"Checked {len(files)} documentation files; links, anchors, hubs, and house style pass.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
