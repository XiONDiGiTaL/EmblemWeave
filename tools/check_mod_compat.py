#!/usr/bin/env python3
"""Keep the two copies of the code-mod compatibility rules in step.

The canonical module is `apps/emblemweave/src/modclass.rs`. Trinity carries an
identical copy at `integrations/launcher-plugins/mod_compat.rs`, and a Python
mirror at `tools/mod_compat.py` for its tools. Two copies that drift apart
classify the same package differently, so this check fails when they do.

    python tools/check_mod_compat.py            # compare
    python tools/check_mod_compat.py --sync     # copy the canonical module over

Run from the EmblemWeave repository root. Trinity is read from `--trinity PATH`,
then `$TRINITY_ROOT`, then `../Trinity`. CI runs `tools/check_trinity_compat.py`,
which refreshes the Trinity-main checkout to the latest Trinity main before
each check, so a drift from the current shared rules fails the build and a
simultaneous Trinity push does not.
"""

import argparse
import importlib.util
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CANONICAL = ROOT / "apps" / "emblemweave" / "src" / "modclass.rs"
DEFAULT_TRINITY = ROOT.parent / "Trinity"


def resolve_trinity(explicit: str | None) -> Path:
    if explicit:
        return Path(explicit).resolve()
    env = os.environ.get("TRINITY_ROOT")
    if env:
        return Path(env).resolve()
    return DEFAULT_TRINITY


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


def python_behavior_problems(path, entries):
    """Load the Python mirror and check that its classification rules agree."""
    spec = importlib.util.spec_from_file_location("trinity_mod_compat_check", path)
    if spec is None or spec.loader is None:
        return [f"cannot load the Python mirror: {path}"]
    module = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(module)
    except Exception as exc:
        return [f"cannot import the Python mirror {path}: {exc}"]
    classify = getattr(module, "classify", None)
    if not callable(classify):
        return [f"the Python mirror lost classify: {path}"]

    def report(paths, entry_ok):
        return classify(paths, lambda _path: entry_ok)

    cases = [
        ("exefs DLL with entry point", ["exefs/trinity.dll"], True, True, "Code mod", False),
        ("exefs DLL without entry point", ["exefs/random.dll"], False, False, "Unknown", False),
        ("exefs .so with entry point", ["exefs/trinity.so"], True, True, "Code mod", False),
        ("exefs .so without entry point", ["exefs/random.so"], False, False, "Unknown", False),
        ("lib .so with entry point", ["lib/libTrinity.so"], True, True, "Code mod", False),
        ("hook sites", ["exefs/tools.sites"], False, True, "Code mod", True),
        ("patch build ID", ["exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips"], False, True, "Patch", True),
        ("NRO plugin", ["exefs/plugin.nro"], True, False, "Unknown", False),
    ]
    problems = []
    for label, paths, entry_ok, installable, kind, needs_build in cases:
        try:
            result = report(paths, entry_ok)
            actual = (result.installable(), result.kind_label(), result.needs_build())
        except Exception as exc:
            problems.append(f"Python classification failed for {label}: {exc}")
            continue
        expected = (installable, kind, needs_build)
        if actual != expected:
            problems.append(
                f"Python classification differs for {label}: expected {expected}, got {actual}"
            )

    try:
        names = [name.encode() if isinstance(name, str) else name for name in entries]
        if names and not all(
            module.dll_has_entry(b"prefix" + name + b"suffix") for name in names
        ):
            problems.append("Python entry-point probe does not accept the canonical export names")
        if module.dll_has_entry(b"no mod export here"):
            problems.append("Python entry-point probe accepts bytes without a canonical export name")
    except Exception as exc:
        problems.append(f"Python entry-point probe failed: {exc}")
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--sync", action="store_true", help="copy the canonical module to Trinity")
    parser.add_argument(
        "--trinity",
        metavar="PATH",
        help="Trinity checkout (default: $TRINITY_ROOT, then ../Trinity)",
    )
    args = parser.parse_args(argv)
    trinity = resolve_trinity(args.trinity)
    mirror = trinity / "integrations" / "launcher-plugins" / "mod_compat.rs"
    python_mirror = trinity / "tools" / "mod_compat.py"
    if not CANONICAL.is_file():
        print(f"check-mod-compat: {CANONICAL} is missing", file=sys.stderr)
        return 1
    if not trinity.is_dir():
        print(
            f"check-mod-compat: Trinity checkout {trinity} does not exist "
            "(pass --trinity or set TRINITY_ROOT)",
            file=sys.stderr,
        )
        return 1
    canonical = CANONICAL.read_text(encoding="utf-8")
    if args.sync:
        mirror.parent.mkdir(parents=True, exist_ok=True)
        mirror.write_text(canonical, encoding="utf-8", newline="")
        print(f"check-mod-compat: wrote {mirror}")
        return 0
    problems = []
    if not mirror.is_file() or mirror.read_text(encoding="utf-8") != canonical:
        problems.append(f"{mirror} differs from {CANONICAL} (run with --sync)")
    exts, entries = rust_constants(canonical)
    exe = rust_executables(canonical)
    if not python_mirror.is_file():
        problems.append(f"{python_mirror} is missing")
    else:
        pexts, pentries, pexe = python_constants(python_mirror.read_text(encoding="utf-8"))
        if pexts != exts:
            problems.append(f"patch extensions differ: Rust {exts}, Python {pexts}")
        if pentries != entries:
            problems.append(f"DLL entry points differ: Rust {entries}, Python {pentries}")
        if pexe != exe:
            problems.append(f"executable extensions differ: Rust {exe}, Python {pexe}")
        if pexts == exts and pentries == entries:
            problems.extend(python_behavior_problems(python_mirror, entries))
    if problems:
        for problem in problems:
            print(f"check-mod-compat: {problem}", file=sys.stderr)
        return 1
    print(f"check-mod-compat: ok ({len(exts)} patch formats, {len(entries)} entry points)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
