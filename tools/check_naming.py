#!/usr/bin/env python3
"""Enforce the EmblemWeave / WeaveCore naming standard.

Scans tracked text files and tracked paths for legacy ``fefw`` identifiers.
Justified compatibility, historical and external references live in
``tools/naming_allowlist.json``; everything else is reported with its file,
line and the matching token so it can be fixed or explicitly documented.
"""

from __future__ import annotations

import fnmatch
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST_REL = "tools/naming_allowlist.json"
LEGACY_RE = re.compile(r"fefw", re.IGNORECASE)
BINARY_SUFFIXES = {
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".bmp", ".tga",
    ".wav", ".mp3", ".ogg", ".flac", ".mp4", ".mkv", ".webm",
    ".zip", ".gz", ".7z", ".xz", ".tar", ".bz2", ".zst", ".nup",
    ".dll", ".exe", ".so", ".dylib", ".a", ".lib", ".pdb", ".obj", ".o",
    ".ttf", ".otf", ".woff", ".woff2", ".bin", ".dat", ".romfs", ".nca",
    ".pdf", ".class", ".jar", ".apk", ".aab", ".dex",
}
MAX_BYTES = 2_000_000


def tracked_files(root: Path) -> list[str]:
    try:
        output = subprocess.check_output(
            ["git", "ls-files", "-z"], cwd=root, stderr=subprocess.DEVNULL
        )
        return sorted(p for p in output.decode("utf-8", "replace").split("\0") if p)
    except (OSError, subprocess.CalledProcessError):
        candidates = []
        for path in root.rglob("*"):
            if not path.is_file():
                continue
            rel = path.relative_to(root).as_posix()
            if rel.startswith(".git/") or "/build/" in f"/{rel}" or rel.startswith("target/"):
                continue
            candidates.append(rel)
        return sorted(candidates)


def load_allowlist(path: Path) -> tuple[list[dict], list[dict], list[dict]]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("schema") != 1:
        raise ValueError(f"{path}: unsupported schema {data.get('schema')!r} (expected 1)")
    for key in ("exclude", "allow", "allow_paths"):
        entries = data.get(key, [])
        if not isinstance(entries, list):
            raise ValueError(f"{path}: {key} must be a list")
        for index, entry in enumerate(entries):
            if not isinstance(entry, dict) or not entry.get("path") or not entry.get("reason"):
                raise ValueError(f"{path}: {key}[{index}] needs path and reason")
            if key == "allow":
                pattern = entry.get("match", "")
                try:
                    re.compile(pattern)
                except re.error as exc:
                    raise ValueError(f"{path}: allow[{index}] invalid match regex: {exc}") from exc
    return data.get("exclude", []), data.get("allow", []), data.get("allow_paths", [])


def path_matches(rel: str, pattern: str) -> bool:
    return fnmatch.fnmatchcase(rel, pattern) or fnmatch.fnmatchcase(rel.lower(), pattern.lower())


def excluded(rel: str, excludes: list[dict]) -> bool:
    return any(path_matches(rel, entry["path"]) for entry in excludes)


def allowed_line(rel: str, line: str, allow: list[dict]) -> bool:
    for entry in allow:
        if not path_matches(rel, entry["path"]):
            continue
        if re.search(entry.get("match", ""), line):
            return True
    return False


def scan(root: Path = ROOT, allowlist_path: Path | None = None) -> tuple[list[str], int]:
    root = Path(root)
    allowlist_path = Path(allowlist_path) if allowlist_path else root / ALLOWLIST_REL
    excludes, allow, allow_paths = load_allowlist(allowlist_path)
    violations: list[str] = []
    checked = 0
    for rel in tracked_files(root):
        if excluded(rel, excludes):
            continue
        if LEGACY_RE.search(rel):
            if not any(path_matches(rel, entry["path"]) for entry in allow_paths):
                violations.append(
                    f"{rel}: legacy path name; rename it to the current EmblemWeave / WeaveCore name "
                    f"or add a justified allow_paths entry in {ALLOWLIST_REL}"
                )
        path = root / rel
        if not path.is_file():
            continue
        if path.suffix.lower() in BINARY_SUFFIXES:
            continue
        try:
            if path.stat().st_size > MAX_BYTES:
                continue
            raw = path.read_bytes()
        except OSError:
            continue
        if b"\0" in raw:
            continue
        text = raw.decode("utf-8", "replace")
        checked += 1
        for number, line in enumerate(text.splitlines(), 1):
            match = LEGACY_RE.search(line)
            if not match or allowed_line(rel, line, allow):
                continue
            excerpt = line.strip()
            if len(excerpt) > 120:
                excerpt = excerpt[:117] + "..."
            violations.append(
                f"{rel}:{number}: legacy identifier {match.group(0)!r} is not covered by "
                f"{ALLOWLIST_REL}; use EmblemWeave / WeaveCore naming, or add a justified "
                f"allowlist entry (see docs/NAMING.md): {excerpt}"
            )
    return violations, checked


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    allowlist = None
    if argv:
        if len(argv) == 2 and argv[0] == "--allowlist":
            allowlist = Path(argv[1])
        else:
            print("usage: check_naming.py [--allowlist PATH]", file=sys.stderr)
            return 2
    try:
        violations, checked = scan(ROOT, allowlist)
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"Naming check failed to load its configuration: {exc}", file=sys.stderr)
        return 2
    if violations:
        print(f"Naming check failed: {len(violations)} violation(s) in {checked} files:", file=sys.stderr)
        for violation in violations:
            print(f"  {violation}", file=sys.stderr)
        return 1
    print(f"Checked {checked} tracked text files; EmblemWeave / WeaveCore naming passes.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
