#!/usr/bin/env python3
"""Check that a release's Linux manifest names the archive and the commit it was built from.

The Linux updater installs `EmblemWeave-v<version>-linux-x64.tar.gz` and reads
`release-manifest-linux.json` first: the manifest names the archive, its SHA-256 and the commit the release was built from,
and the update refuses a download that does not match. This check makes the same comparison on the published release, so a
manifest that names another archive, another hash or another commit stops the release instead of breaking every Linux
update.

Usage:
    check_linux_release.py --manifest release-manifest-linux.json \
        --archive EmblemWeave-v0.1.47-linux-x64.tar.gz \
        --sha256 <the archive's sha256> --commit <the release's commit>
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

KIND = "emblemweave-release-manifest"
HEX64 = re.compile(r"^[0-9a-f]{64}$")


def problems(manifest: dict, archive: str, sha256: str, commit: str, launcher: str) -> list[str]:
    """Every way the manifest fails to describe this release. Empty when it matches."""
    found: list[str] = []
    kind = manifest.get("kind")
    if kind is not None and kind != KIND:
        found.append(f"the manifest says kind {kind!r}, not {KIND!r}")
    named = (manifest.get("archive") or {})
    if named.get("name") != archive:
        found.append(f"the manifest names the archive {named.get('name')!r}, not {archive!r}")
    recorded = str(named.get("sha256") or "").lower()
    if recorded != sha256.lower():
        found.append(
            f"the manifest records sha256 {recorded or '(none)'} for the archive, but the upload is {sha256.lower()}"
        )
    source = (manifest.get("source") or {}).get("commit")
    if not source:
        found.append("the manifest names no source commit")
    elif source.lower() != commit.lower():
        found.append(f"the manifest names source commit {source}, but the release is {commit}")
    built = ((manifest.get("build") or {}).get("launcher") or {}).get("commit")
    if not built:
        found.append("the manifest names no launcher commit")
    elif built.lower() != launcher.lower():
        found.append(f"the manifest says the launcher was built from {built}, but the release is {launcher}")
    return found


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--archive", required=True, help="the archive name the release must carry")
    parser.add_argument("--sha256", required=True, help="the SHA-256 of that uploaded archive")
    parser.add_argument("--commit", required=True, help="the commit the release was built from")
    parser.add_argument(
        "--launcher-commit",
        help="the commit the launcher inside the archive was built from (defaults to --commit)",
    )
    args = parser.parse_args(argv)

    if not HEX64.match(args.sha256.lower()):
        print(f"FAIL: {args.sha256!r} is not a SHA-256", file=sys.stderr)
        return 2
    try:
        manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    except OSError as error:
        print(f"FAIL: the manifest cannot be read: {error}", file=sys.stderr)
        return 1
    except json.JSONDecodeError as error:
        print(f"FAIL: the manifest is not JSON: {error}", file=sys.stderr)
        return 1
    if not isinstance(manifest, dict):
        print("FAIL: the manifest is not a JSON object", file=sys.stderr)
        return 1

    found = problems(manifest, args.archive, args.sha256, args.commit, args.launcher_commit or args.commit)
    if found:
        for line in found:
            print(f"FAIL: {line}", file=sys.stderr)
        return 1
    print(
        f"ok: {args.manifest.name} names {args.archive}, sha256 {args.sha256.lower()}, "
        f"and the commit {args.commit} it was built from"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
