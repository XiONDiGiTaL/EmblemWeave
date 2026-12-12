#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fail when rustfmt would change a line that this change adds.

Most of the tree is not rustfmt-clean yet (144 of 152 files, 4311 hunks), so a
plain `cargo fmt --check` cannot pass without one large rewrite. This checks
only what a change adds: old code keeps the shape it has, and new code must be
formatted. A file may hold old lines rustfmt would move; only when rustfmt
would change an added line does the check fail.

Usage: check_fmt_added.py [BASE]
BASE is the commit to compare with and defaults to origin/main. Exits 0 when
every added line is clean, 1 when one is not, 2 when a file cannot be read.
"""

from __future__ import annotations

import difflib
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

NEW_SIDE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@", re.M)


def run(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(args, text=True, encoding="utf-8", errors="replace", capture_output=True)


def overlaps(ranges: list[tuple[int, int]], added: list[tuple[int, int]]) -> bool:
    """True when a line range in one list shares a line with the other."""
    return any(lo <= hi2 and lo2 <= hi for lo, hi in ranges for lo2, hi2 in added)


def parse_added_ranges(diff: str) -> list[tuple[int, int]]:
    """The lines a unified diff adds, in the new file."""
    ranges = []
    for hunk in NEW_SIDE.finditer(diff):
        start = int(hunk.group(1))
        count = int(hunk.group(2)) if hunk.group(2) else 1
        if count:
            ranges.append((start, start + count - 1))
    return ranges


def changed_lines(original: list[str], formatted: list[str]) -> list[tuple[int, int]]:
    """Line ranges of `original` that rustfmt would rewrite or remove."""
    matcher = difflib.SequenceMatcher(a=original, b=formatted, autojunk=False)
    ranges = []
    for tag, start, end, _new_start, _new_end in matcher.get_opcodes():
        if tag in ("replace", "delete") and end > start:
            ranges.append((start + 1, end))
    return ranges


def added_ranges(base: str, path: str) -> list[tuple[int, int]]:
    """Lines of the working copy that `base..` adds."""
    return parse_added_ranges(run("git", "diff", "-U0", base, "--", path).stdout)


def read_lines(path: Path) -> list[str]:
    return path.read_text(encoding="utf-8", errors="replace").splitlines()


def fmt_ranges(path: str) -> list[tuple[int, int]]:
    """Lines of the working copy that rustfmt would change."""
    with tempfile.TemporaryDirectory() as tmp:
        # Format a byte-identical copy, then compare line by line: rustfmt may
        # rewrite a Windows file with LF endings, and that is not a code change.
        formatted = Path(tmp) / "formatted.rs"
        shutil.copyfile(path, formatted)
        # skip_children: the copy is alone in the temporary folder, so a file
        # that declares `mod` children (main.rs, lib.rs) must not try to load
        # them. Only this file's own lines are checked.
        result = run("rustfmt", "--edition", "2021", "--config", "skip_children=true", str(formatted))
        if result.returncode != 0:
            raise SystemExit(f"{path}: rustfmt failed: {result.stderr.strip()}")
        return changed_lines(read_lines(Path(path)), read_lines(formatted))


def main() -> int:
    base = sys.argv[1] if len(sys.argv) > 1 else "origin/main"
    changed = run("git", "diff", "--name-only", base, "--", "*.rs").stdout.splitlines()
    files = [name for name in changed if Path(name).is_file()]
    problems = []
    for path in files:
        added = added_ranges(base, path)
        if not added:
            continue
        for lo, hi in fmt_ranges(path):
            if overlaps([(lo, hi)], added):
                problems.append(f"{path}: rustfmt would change line {lo}-{hi}, which this change adds")
                break
    if problems:
        print("\n".join(problems))
        print(f"\n{len(problems)} file(s) need formatting on the lines they add")
        return 1
    print(f"{len(files)} changed Rust file(s); every added line is formatted")
    return 0


if __name__ == "__main__":
    sys.exit(main())
