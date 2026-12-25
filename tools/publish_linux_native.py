#!/usr/bin/env python3
"""Put the native Linux archive and the manifest that names it on a release.

The Linux updater installs `EmblemWeave-v<version>-linux-x64.tar.gz`, and it
cross-checks what it downloads against `release-manifest-linux.json`: that file
names the archive, its SHA-256, its size and the commit its launcher was built
from. CI cannot build that archive, because building the native engine needs the
game's own files, so it is built on a machine that has them and uploaded here.

Before anything is uploaded the archive is checked against its manifest and
against the commit the manifest names, with the same stamp check the packager and
`tools/verify_archive.py` use. `SHA256SUMS` on the release is rewritten to include
the two files, so a reader who checks the sums sees them too.

  python3 tools/publish_linux_native.py --tag v0.1.47 \\
      --archive dist/EmblemWeave-v0.1.47-linux-x64.tar.gz \\
      --manifest dist/release-manifest-linux.json

Add `--dry-run` to print what would be uploaded without touching the release.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

try:
    from tools import check_recomplauncher as recomplauncher_check
except ImportError:  # run as `python3 tools/publish_linux_native.py`
    import check_recomplauncher as recomplauncher_check

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
VERIFY = HERE / "verify_archive.py"
ARCHIVE_SUFFIX = "-linux-x64.tar.gz"
MANIFEST_NAME = "release-manifest-linux.json"
RECOMPLAUNCHER_NAME = "recomplauncher.json"


def fail(message: str):
    print(f"publish_linux_native: {message}", file=sys.stderr)
    raise SystemExit(1)


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(archive: Path, manifest: Path) -> str:
    """Why this pair cannot be published, or the commit they name."""
    if not archive.is_file():
        fail(f"no archive at {archive}")
    if not manifest.is_file():
        fail(f"no manifest at {manifest}")
    if not archive.name.endswith(ARCHIVE_SUFFIX):
        fail(f"{archive.name} is not a {ARCHIVE_SUFFIX} archive; the Linux updater picks nothing else")
    try:
        data = json.loads(manifest.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        fail(f"{manifest} is not JSON: {error}")
    pinned = data.get("archive") or {}
    digest = sha256(archive)
    size = archive.stat().st_size
    if pinned.get("name") != archive.name:
        fail(f"{manifest} names {pinned.get('name')!r}, not {archive.name!r}")
    if pinned.get("sha256") != digest:
        fail(f"{manifest} pins {pinned.get('sha256')}, but {archive.name} is {digest}")
    if pinned.get("size") != size:
        fail(f"{manifest} pins {pinned.get('size')} bytes, but {archive.name} is {size}")
    commit = (
        (data.get("build") or {}).get("launcher", {}).get("commit")
        or (data.get("source") or {}).get("commit")
        or ""
    )
    if len(commit) != 40 or any(c not in "0123456789abcdef" for c in commit.lower()):
        fail("the manifest names no 40-character commit for the launcher")
    check_recomplauncher(archive)
    return commit


def check_recomplauncher(archive: Path) -> None:
    """Refuse an archive that would leave RecompLauncher without this build's manifest.

    RecompLauncher reads recomplauncher.json from the release root of each build. The
    Linux archive must carry the same file as the repository at its top folder; an
    archive without it (as v0.1.47 shipped) makes the site's check report the Linux
    build as unsupported.
    """
    version = archive.name[: -len(ARCHIVE_SUFFIX)]
    version = version.removeprefix("EmblemWeave-v")
    member = f"EmblemWeave-v{version}-linux-x64/{RECOMPLAUNCHER_NAME}"
    wanted = ROOT / RECOMPLAUNCHER_NAME
    if not wanted.is_file():
        fail(f"{wanted} is missing")
    try:
        with tarfile.open(archive, "r:gz") as tar:
            try:
                found = tar.extractfile(member)
            except KeyError:
                found = None
            if found is None:
                fail(f"{archive.name} has no {member}; RecompLauncher cannot set this Linux build up")
            data = found.read()
    except (tarfile.TarError, OSError) as error:
        fail(f"reading {archive.name}: {error}")
    if data != wanted.read_bytes():
        fail(f"{member} in {archive.name} differs from {wanted}; rebuild the archive before publishing")
    try:
        recomplauncher_check.check_tar(archive, "linux", expected_program="EmblemWeave")
    except recomplauncher_check.ManifestError as error:
        fail(str(error))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="the release, for example v0.1.47")
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--repo", default="XiONDiGiTaL/EmblemWeave")
    parser.add_argument("--dry-run", action="store_true", help="print the upload, change nothing")
    args = parser.parse_args(argv)

    archive = args.archive.resolve()
    manifest = args.manifest.resolve()
    commit = check(archive, manifest)

    # The same check the packager makes after packing: the launcher inside the archive names this commit.
    stamp = subprocess.run(
        [sys.executable, str(VERIFY), str(archive), "--expect-commit", commit],
        check=False,
    )
    if stamp.returncode != 0:
        fail(f"{archive.name} does not pass the launcher stamp check against {commit}")

    with tempfile.TemporaryDirectory() as tmp:
        sums = Path(tmp) / "SHA256SUMS"
        got = subprocess.run(
            [
                "gh", "release", "download", args.tag, "--repo", args.repo,
                "--pattern", "SHA256SUMS", "--output", str(sums), "--clobber",
            ],
            check=False,
            capture_output=True,
            text=True,
        )
        if got.returncode == 0:
            kept = [
                line
                for line in sums.read_text(encoding="utf-8").splitlines()
                if line.split("  ", 1)[-1] not in (archive.name, manifest.name)
            ]
        else:
            # A release without SHA256SUMS is not a failure here: this run writes one that names both files.
            kept = []
        kept += [f"{sha256(archive)}  {archive.name}", f"{sha256(manifest)}  {manifest.name}"]
        sums.write_text("\n".join(sorted(kept)) + "\n", encoding="utf-8")

        if args.dry_run:
            print(f"would upload to {args.tag}: {archive.name}, {manifest.name}, SHA256SUMS")
            print(sums.read_text(encoding="utf-8"), end="")
            return 0

        up = subprocess.run(
            [
                "gh", "release", "upload", args.tag, "--repo", args.repo,
                str(archive), str(manifest), str(sums), "--clobber",
            ],
            check=False,
        )
        if up.returncode != 0:
            fail("gh release upload failed")

    print(f"uploaded {archive.name} and {manifest.name} to {args.tag}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
