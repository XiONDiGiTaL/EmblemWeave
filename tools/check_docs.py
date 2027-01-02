#!/usr/bin/env python3
"""Check local links in tracked Markdown and site HTML without network access."""

from __future__ import annotations

import re
import subprocess
import sys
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


def main() -> int:
    files = tracked_docs()
    errors: list[str] = []
    for path in files:
        errors.extend(check_file(path))
    if errors:
        print("Broken local documentation links:", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        return 1
    print(f"Checked {len(files)} documentation files; all local links resolve.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
