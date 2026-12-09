#!/usr/bin/env python3
"""Keep the two copies of the code-mod compatibility rules in step.

The canonical module is `apps/emblemweave/src/modclass.rs`. Trinity carries an
identical copy at `integrations/launcher-plugins/mod_compat.rs`, and a Python
mirror at `tools/mod_compat.py` for its tools. Two copies that drift apart
classify the same package differently, so this check fails when they do.

    python tools/check_mod_compat.py            # compare
    python tools/check_mod_compat.py --sync     # copy the canonical module over

Run from the EmblemWeave repository root. Trinity is expected beside it
(`../Trinity`), as the two are developed together.
"""

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CANONICAL = ROOT / "apps" / "emblemweave" / "src" / "modclass.rs"
TRINITY = ROOT.parent / "Trinity"
MIRROR = TRINITY / "integrations" / "launcher-plugins" / "mod_compat.rs"
PYTHON = TRINITY / "tools" / "mod_compat.py"


def rust_constants(text):
    """The patch extensions and DLL entry points, as the Rust module declares them."""
    extensions = re.search(r"PATCH_EXTENSIONS: \[&str; \d+\] = \[(.*?)\];", text, re.S)
    entries = re.search(r"DLL_ENTRY_POINTS: \[&\[u8\]; \d+\] = \[(.*?)\];", text, re.S)
    if not extensions or not entries:
        raise SystemExit("check-mod-compat: the canonical module lost a constant")
    exts = tuple(re.findall(r'"([^"]+)"', extensions.group(1)))
    names = tuple(re.findall(r'b"([^"]+)"', entries.group(1)))
    return exts, names


def python_constants(text):
    extensions = re.search(r"PATCH_EXTENSIONS = \((.*?)\)", text, re.S)
    entries = re.search(r"DLL_ENTRY_POINTS = \((.*?)\)", text, re.S)
    executables = re.search(r"EXECUTABLE_EXTENSIONS = \((.*?)\)", text, re.S)
    if not extensions or not entries or not executables:
        raise SystemExit("check-mod-compat: the Python mirror lost a constant")
    exts = tuple(re.findall(r'"([^"]+)"', extensions.group(1)))
    names = tuple(re.findall(r'b"([^"]+)"', entries.group(1)))
    exe = tuple(re.findall(r'"([^"]+)"', executables.group(1)))
    return exts, names, exe


def rust_executables(text):
    match = re.search(r"pub fn is_executable\(ext: &str\) -> bool \{\s*matches!\(\s*ext,(.*?)\)\s*\}", text, re.S)
    if not match:
        raise SystemExit("check-mod-compat: the canonical module lost is_executable")
    return tuple(re.findall(r'"([^"]+)"', match.group(1)))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--sync", action="store_true", help="copy the canonical module to Trinity")
    args = parser.parse_args(argv)
    if not CANONICAL.is_file():
        print(f"check-mod-compat: {CANONICAL} is missing", file=sys.stderr)
        return 1
    if not TRINITY.is_dir():
        print("check-mod-compat: ../Trinity is not beside this repository", file=sys.stderr)
        return 1
    canonical = CANONICAL.read_text(encoding="utf-8")
    if args.sync:
        MIRROR.parent.mkdir(parents=True, exist_ok=True)
        MIRROR.write_text(canonical, encoding="utf-8", newline="")
        print(f"check-mod-compat: wrote {MIRROR}")
        return 0
    problems = []
    if not MIRROR.is_file() or MIRROR.read_text(encoding="utf-8") != canonical:
        problems.append(f"{MIRROR} differs from {CANONICAL} (run with --sync)")
    exts, entries = rust_constants(canonical)
    exe = rust_executables(canonical)
    if not PYTHON.is_file():
        problems.append(f"{PYTHON} is missing")
    else:
        pexts, pentries, pexe = python_constants(PYTHON.read_text(encoding="utf-8"))
        if pexts != exts:
            problems.append(f"patch extensions differ: Rust {exts}, Python {pexts}")
        if pentries != entries:
            problems.append(f"DLL entry points differ: Rust {entries}, Python {pentries}")
        if pexe != exe:
            problems.append(f"executable extensions differ: Rust {exe}, Python {pexe}")
    if problems:
        for problem in problems:
            print(f"check-mod-compat: {problem}", file=sys.stderr)
        return 1
    print(f"check-mod-compat: ok ({len(exts)} patch formats, {len(entries)} entry points)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
