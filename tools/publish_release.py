#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Create or update a GitHub release, choosing every upload from the release's own state.

The publish job in `.github/workflows/release.yml` calls this tool with the version, the
folder that holds the files this job built, and the notes. The tool reads what the release
already carries, decides what to do, and does it:

* A missing release is created as a draft, with every file.
* A draft is updated as a draft, and its files are replaced: nobody can download them yet.
* A live release keeps the files it has, because two builds of one commit do not match byte
  for byte and a replacement would break the hashes people kept. It gains only a file it
  does not have, and never with `--clobber`.
* `SHA256SUMS` names files this job does not build (the Linux archive and its manifest,
  uploaded by `tools/publish_linux_native.py`). Its copy is always merged: only the names
  this run uploads get a new hash, and every other line stays as the release has it. On a
  live release the merged file goes back only when it says something the old one did not.
* A live release keeps its title and notes, because they may have been written by hand.
  `--refresh-notes` writes this run's generated ones over them.

The decision is `decide()`, which is pure and covered by `tools/tests/test_publish_release.py`;
`main()` only runs `gh` for what that decision asks.

  python3 tools/publish_release.py --tag v0.1.47 --dist dist --notes dist/release-notes-0.1.47.md
  python3 tools/publish_release.py ... --dry-run      print the decision, change nothing
"""

from __future__ import annotations

import argparse
import glob
import json
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

import release_sums

SUMS = "SHA256SUMS"
TITLE = "EmblemWeave {version}"


class ReleaseError(Exception):
    """The release cannot be updated as asked."""


@dataclass
class Decision:
    """What to do with the release, decided from its state without touching it."""

    state: str                     # missing, draft or published
    write_notes: bool = False      # title and notes are written from this run
    uploads: list[str] = field(default_factory=list)
    clobber: bool = False          # a draft only
    merge_sums: bool = False       # merge the release's SHA256SUMS into the local one
    upload_sums: bool = False      # the merged SHA256SUMS is uploaded on its own
    messages: list[str] = field(default_factory=list)

    @property
    def creates(self) -> bool:
        return self.state == "missing"


def local_files(dist: Path) -> list[str]:
    """The files this job built, in a stable order: archives, manifest, checksums."""
    found = sorted(glob.glob(str(dist / "*.zip"))) + sorted(glob.glob(str(dist / "*.tar.gz")))
    for extra in ("release-manifest.json", SUMS):
        path = dist / extra
        if path.is_file():
            found.append(str(path))
    return found


def decide(
    *,
    state: str,
    files: list[str],
    on_release: list[str],
    has_release_sums: bool,
    sums_already_names_uploads: bool,
    refresh_notes: bool = False,
) -> Decision:
    """The upload plan for one release state.

    `on_release` are the asset names the release has now. `sums_already_names_uploads` says
    whether the checksum file on the release already lists every file this run would add,
    with the same hashes; the caller works that out by merging and comparing.
    """
    if state not in {"missing", "draft", "published"}:
        raise ReleaseError(f"unknown release state {state!r}")
    names = [Path(path).name for path in files]
    if not names:
        raise ReleaseError("no release files were found")
    if len(names) != len(set(names)):
        raise ReleaseError("two release files have the same name")

    if state == "missing":
        return Decision(
            state=state,
            write_notes=True,
            uploads=list(files),
            clobber=False,
            messages=[f"the release does not exist yet; creating it as a draft with {len(files)} files"],
        )

    if state == "draft":
        return Decision(
            state=state,
            write_notes=True,
            uploads=list(files),
            clobber=True,
            merge_sums=has_release_sums,
            messages=[
                "the release is a draft, so its files are replaced",
                "merging the release's SHA256SUMS so the lines for files this job does not build stay"
                if has_release_sums
                else "the draft has no checksum file yet, so this job's SHA256SUMS goes up as it is",
            ],
        )

    # A live release: nothing it already has is replaced.
    missing = [path for path in files if Path(path).name not in set(on_release)]
    decision = Decision(
        state=state,
        write_notes=bool(refresh_notes),
        uploads=missing,
        clobber=False,
        merge_sums=has_release_sums and bool(missing),
    )
    if refresh_notes:
        decision.messages.append("refresh asked for: writing this run's title and notes")
    else:
        decision.messages.append("the release is live, so its title and notes are left as they are")
    if not missing:
        decision.messages.append("the release already carries every file this job builds; nothing is uploaded")
        return decision

    decision.messages.append(
        "adding only the files the release does not have: " + ", ".join(Path(p).name for p in missing)
    )
    adds_sums = any(Path(path).name == SUMS for path in missing)
    if not has_release_sums:
        decision.messages.append("the release has no checksum file; this job's SHA256SUMS goes up as it is")
    elif adds_sums:
        decision.messages.append("the checksum file is one of the missing files, so it goes up as it is")
    elif not sums_already_names_uploads:
        decision.upload_sums = True
        decision.messages.append(
            "the release's SHA256SUMS does not name the added file, so the merged copy is uploaded too"
        )
    else:
        decision.messages.append("the release's SHA256SUMS already names the added file; it is left as it is")
    return decision


# ---- gh ---------------------------------------------------------------------------------


def gh(*args: str, check: bool = True) -> subprocess.CompletedProcess:
    run = subprocess.run(["gh", *args], capture_output=True, text=True)
    if check and run.returncode != 0:
        raise ReleaseError(f"gh {' '.join(args)} failed: {run.stderr.strip() or run.stdout.strip()}")
    return run


def release_state(tag: str, repo: str) -> str:
    view = gh("release", "view", tag, "--repo", repo, check=False)
    if view.returncode != 0:
        return "missing"
    draft = gh("release", "view", tag, "--repo", repo, "--json", "isDraft", "--jq", ".isDraft").stdout.strip()
    return "draft" if draft == "true" else "published"


def release_names(tag: str, repo: str) -> list[str]:
    view = gh("release", "view", tag, "--repo", repo, "--json", "assets", "--jq", ".assets[].name")
    return [line.strip() for line in view.stdout.splitlines() if line.strip()]


def download_sums(tag: str, repo: str, into: Path) -> bool:
    got = gh(
        "release", "download", tag, "--repo", repo, "--pattern", SUMS, "--output", str(into), "--clobber",
        check=False,
    )
    return got.returncode == 0


def merged_into(local_sums: Path, keep: Path, uploads: list[str]) -> str:
    """Merge what this run uploads into the release's checksum file, in place."""
    paths = [path for path in uploads if Path(path).name != SUMS]
    if not paths:
        keep_text = keep.read_text(encoding="ascii")
        local_sums.write_text(keep_text, encoding="ascii", newline="\n")
        return keep_text
    release_sums.merge(local_sums, paths, keep=keep)
    return local_sums.read_text(encoding="ascii")


def same_lines(left: str, right: str) -> bool:
    return sorted(left.splitlines()) == sorted(right.splitlines())


def sums_inputs(*, state: str, files: list[str], on_release: list[str]) -> list[str]:
    """The files whose hashes the merged checksum file must state.

    A draft is replaced in full, so every file this run built needs its new hash, whether or
    not the draft already carried a file of that name. A live release uploads only the files
    it lacks, so only those change.
    """
    rebuilt = [path for path in files if Path(path).name != SUMS]
    if state in ("missing", "draft"):
        return rebuilt
    have = set(on_release)
    return [path for path in rebuilt if Path(path).name not in have]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tag", required=True, help="release tag, such as v0.1.47")
    parser.add_argument("--version", help="version without the leading v; defaults to the tag")
    parser.add_argument("--repo", required=True, help="owner/name")
    parser.add_argument("--dist", default="dist", help="folder holding the files this job built")
    parser.add_argument("--notes", help="file with the generated notes")
    parser.add_argument("--refresh-notes", action="store_true", help="write this run's title and notes over a live release's")
    parser.add_argument("--dry-run", action="store_true", help="print the decision and change nothing")
    parser.add_argument("--github-output", help="file to append state and draft to, as a step writes GITHUB_OUTPUT")
    args = parser.parse_args(argv)

    version = args.version or args.tag.lstrip("v")
    dist = Path(args.dist)
    files = local_files(dist)
    if args.notes and not Path(args.notes).is_file():
        raise ReleaseError(f"the notes file is missing: {args.notes}")

    state = release_state(args.tag, args.repo)
    on_release = release_names(args.tag, args.repo) if state != "missing" else []
    has_sums = SUMS in on_release

    with tempfile.TemporaryDirectory() as tmp:
        keep = Path(tmp) / SUMS
        already = False
        if has_sums:
            if not download_sums(args.tag, args.repo, keep):
                raise ReleaseError(f"the release has {SUMS} but it could not be downloaded")
            sums_path = dist / SUMS
            if sums_path.is_file():
                merged = merged_into(sums_path, keep, sums_inputs(state=state, files=files, on_release=on_release))
                already = same_lines(merged, keep.read_text(encoding="ascii"))
            else:
                raise ReleaseError(f"the release has {SUMS} but {sums_path} does not")

        decision = decide(
            state=state,
            files=files,
            on_release=on_release,
            has_release_sums=has_sums,
            sums_already_names_uploads=already,
            refresh_notes=args.refresh_notes,
        )

        print(f"release {args.tag}: {decision.state}")
        for message in decision.messages:
            print(f"  {message}")
        if args.dry_run:
            for path in decision.uploads:
                print(f"  would upload {Path(path).name}")
            if decision.upload_sums:
                print(f"  would upload the merged {SUMS}")
            return 0

        title = TITLE.format(version=version)
        notes = args.notes or ""
        if decision.creates:
            gh(
                "release", "create", args.tag, "--repo", args.repo, "--verify-tag", "--draft",
                "--title", title, *(["--notes-file", notes] if notes else ["--notes", ""]),
                *decision.uploads,
            )
        elif decision.write_notes:
            gh("release", "edit", args.tag, "--repo", args.repo, "--title", title, "--notes-file", notes)
        if not decision.creates and decision.uploads:
            if decision.clobber:
                gh("release", "upload", args.tag, "--repo", args.repo, "--clobber", *decision.uploads)
            else:
                gh("release", "upload", args.tag, "--repo", args.repo, *decision.uploads)
        if decision.upload_sums:
            print(f"uploading the merged {SUMS}: it names the added file and keeps every line it had")
            gh("release", "upload", args.tag, "--repo", args.repo, str(dist / SUMS), "--clobber")

    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as out:
            out.write(f"state={decision.state}\n")
            out.write(f"draft={'true' if decision.state in ('missing', 'draft') else 'false'}\n")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ReleaseError as exc:
        print(f"error: {exc}", file=sys.stderr)
        sys.exit(1)
