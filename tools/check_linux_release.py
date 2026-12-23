#!/usr/bin/env python3
"""Check that a release's Linux manifest names the files and commit the release carries.

The Linux updater installs `EmblemWeave-v<version>-linux-x64.tar.gz` and reads
`release-manifest-linux.json` first: the manifest names the archive, its SHA-256 and the commit the release was built from,
and the update refuses a download that does not match. This check makes the same comparison on the published release, so a
manifest that names another archive, another hash or another commit stops the release instead of breaking every Linux
update.

When the manifest records an AppImage (tools/package_appimage.py --manifest), the check also ties that entry and its
.zsync sidecar to the uploaded assets: the names, the SHA-256s, the AppImageUpdate information and the bundled library
hashes must be present, and the bundled libraries must include `libdav1d.so.7`, the AV1 decoder whose absence crashes
the Obelisk Chamber (#177).

Usage:
    check_linux_release.py --manifest release-manifest-linux.json \
        --archive EmblemWeave-v0.1.48-beta.2-linux-x64.tar.gz \
        --sha256 <the archive's sha256> --commit <the release's commit> \
        --appimage EmblemWeave-v0.1.48-beta.2-x86_64.AppImage --appimage-sha256 <its sha256> \
        --zsync EmblemWeave-v0.1.48-beta.2-x86_64.AppImage.zsync --zsync-sha256 <its sha256>
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

KIND = "emblemweave-release-manifest"
HEX64 = re.compile(r"^[0-9a-f]{64}$")


def version_from_archive(archive: str) -> str | None:
    prefix, suffix = "EmblemWeave-v", "-linux-x64.tar.gz"
    if archive.startswith(prefix) and archive.endswith(suffix):
        return archive[len(prefix):-len(suffix)]
    return None


def problems(
    manifest: dict,
    archive: str,
    sha256: str,
    commit: str,
    launcher: str,
    appimage: str | None = None,
    appimage_sha256: str | None = None,
    zsync: str | None = None,
    zsync_sha256: str | None = None,
) -> list[str]:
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

    # The AppImage is the official Linux download. When the manifest records one (tools/package_appimage.py
    # --manifest), the release must carry that exact file and its .zsync sidecar, with the AV1 decoder bundled
    # and the update information embedded: an AppImage without libdav1d.so.7 crashes in the Obelisk Chamber (#177).
    pinned_app = manifest.get("appimage")
    if pinned_app is None:
        if appimage is not None or zsync is not None:
            found.append("the manifest records no AppImage, but release AppImage assets were given to check")
    elif not isinstance(pinned_app, dict):
        found.append("the manifest's appimage entry is not an object")
    else:
        version = version_from_archive(archive)
        expected_name = f"EmblemWeave-v{version}-x86_64.AppImage" if version else None
        recorded_name = pinned_app.get("name")
        if expected_name is not None and recorded_name != expected_name:
            found.append(f"the manifest names the AppImage {recorded_name!r}, not {expected_name!r} for {archive}")
        recorded_app = str(pinned_app.get("sha256") or "").lower()
        if not HEX64.match(recorded_app):
            found.append("the manifest records no valid sha256 for the AppImage")
        if appimage is None:
            found.append(f"the manifest records AppImage {recorded_name!r}, but the release check was given no AppImage asset")
        else:
            if recorded_name != appimage:
                found.append(f"the manifest names the AppImage {recorded_name!r}, but the release asset is {appimage!r}")
            uploaded_app = (appimage_sha256 or "").lower()
            if not HEX64.match(uploaded_app):
                found.append("the AppImage asset has no valid sha256 to compare")
            elif recorded_app != uploaded_app:
                found.append(f"the manifest records AppImage sha256 {recorded_app or '(none)'}, but the upload is {uploaded_app}")
        info = pinned_app.get("update_information")
        if not isinstance(info, str) or not info.startswith("gh-releases-zsync|XiONDiGiTaL|EmblemWeave|"):
            found.append("the manifest records no AppImageUpdate information for the AppImage")
        libraries = pinned_app.get("bundled_libraries")
        if not isinstance(libraries, dict) or not libraries.get("libdav1d.so.7"):
            found.append("the manifest records no bundled libdav1d.so.7 for the AppImage (#177)")
        else:
            for library, digest in libraries.items():
                if not isinstance(digest, str) or not HEX64.match(digest.lower()):
                    found.append(f"the manifest records no valid sha256 for bundled AppImage library {library}")
        recorded_zsync = pinned_app.get("zsync")
        expected_zsync = f"{recorded_name}.zsync" if isinstance(recorded_name, str) else None
        if not isinstance(recorded_zsync, dict):
            found.append("the manifest records no zsync sidecar for the AppImage")
        else:
            recorded_zname = recorded_zsync.get("name")
            recorded_zsha = str(recorded_zsync.get("sha256") or "").lower()
            if expected_zsync is not None and recorded_zname != expected_zsync:
                found.append(f"the manifest names the zsync sidecar {recorded_zname!r}, not {expected_zsync!r}")
            if not HEX64.match(recorded_zsha):
                found.append("the manifest records no valid sha256 for the AppImage zsync sidecar")
            if zsync is None:
                found.append(f"the manifest records zsync sidecar {recorded_zname!r}, but the release check was given no zsync asset")
            else:
                if recorded_zname != zsync:
                    found.append(f"the manifest names the zsync sidecar {recorded_zname!r}, but the release asset is {zsync!r}")
                uploaded_zsha = (zsync_sha256 or "").lower()
                if not HEX64.match(uploaded_zsha):
                    found.append("the zsync asset has no valid sha256 to compare")
                elif recorded_zsha != uploaded_zsha:
                    found.append(
                        f"the manifest records zsync sha256 {recorded_zsha or '(none)'}, but the upload is {uploaded_zsha}"
                    )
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
    parser.add_argument("--appimage", help="the AppImage asset the release must carry (when the manifest records one)")
    parser.add_argument("--appimage-sha256", help="the SHA-256 of that uploaded AppImage")
    parser.add_argument("--zsync", help="the .zsync sidecar asset the release must carry")
    parser.add_argument("--zsync-sha256", help="the SHA-256 of that uploaded .zsync sidecar")
    args = parser.parse_args(argv)

    if not HEX64.match(args.sha256.lower()):
        print(f"FAIL: {args.sha256!r} is not a SHA-256", file=sys.stderr)
        return 2
    for value in (args.appimage_sha256, args.zsync_sha256):
        if value is not None and not HEX64.match(value.lower()):
            print(f"FAIL: {value!r} is not a SHA-256", file=sys.stderr)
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

    found = problems(
        manifest,
        args.archive,
        args.sha256,
        args.commit,
        args.launcher_commit or args.commit,
        appimage=args.appimage,
        appimage_sha256=args.appimage_sha256,
        zsync=args.zsync,
        zsync_sha256=args.zsync_sha256,
    )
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
