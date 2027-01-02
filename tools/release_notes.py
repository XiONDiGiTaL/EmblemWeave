#!/usr/bin/env python3
"""Write release notes from the checked-in changelog and the built archives.

The workflow and `tools/release.ps1` both use this shape: install steps, the
SHA-256 of each asset that is actually uploaded, then the changelog body.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--version', required=True)
    ap.add_argument('--changelog', required=True)
    ap.add_argument('--zip', required=True)
    ap.add_argument('--tar', default='')
    ap.add_argument(
        '--linux',
        default='',
        help='the Linux launcher-only archive, when this release ships one',
    )
    ap.add_argument('--out', required=True)
    args = ap.parse_args()
    version = args.version.lstrip('v')
    lines = Path(args.changelog).read_text(encoding='utf-8').splitlines()
    if not lines or not lines[0].startswith('# '):
        raise SystemExit('the changelog must start with "# EmblemWeave <version>"')
    summary, body_start = '', 1
    for i, line in enumerate(lines[1:], 1):
        if not line.strip():
            continue
        if line.startswith('> '):
            summary, body_start = line[2:].strip(), i + 1
        break
    if not summary:
        raise SystemExit("the changelog needs a '> one line' summary")
    body = '\n'.join(lines[body_start:]).strip()

    zip_name = Path(args.zip).name
    zip_sha = sha256(args.zip)
    tar_sha = sha256(args.tar) if args.tar else ''
    text = [
        f'# EmblemWeave {version}',
        '',
        summary,
        '',
        '## Install',
        '',
        f'1. Download **{zip_name}** below and unzip it into a folder of its own.',
        '2. Run `EmblemWeave.exe`.',
        '3. On **Game Setup**, choose your dump. On **Overview**, press **Build the game** (once), then **Play**.',
        '',
        f'`sha256` of the zip: `{zip_sha}`',
    ]
    if args.tar:
        text += [
            '',
            f'`sha256` of `{Path(args.tar).name}` (the shader translator for Linux, not needed on Windows): `{tar_sha}`',
            '',
            'The Linux tarball is built by CI on Linux, so its executable bit is recorded. Extract it in `engine/weavecore/tools/shaders/prebuilt/` and run `./linux-x64/spirv_harness`.',
        ]
    if args.linux:
        linux_name = Path(args.linux).name
        text += [
            '',
            '## Linux launcher archive (CI artifact, no game engine)',
            '',
            f'`sha256` of `{linux_name}`: `{sha256(args.linux)}`',
            '',
            'This asset is the **native Linux launcher only**. It contains no game engine, so it cannot play by',
            'itself: **Play** reports that the game is not built until an engine is supplied. It is a CI and',
            'package-verification archive, not the official Linux game download. The Linux x86-64 AppImage is',
            'the official Linux distribution format; this archive is not a complete Linux package. It carries no',
            '`recomplauncher.json`, so RecompLauncher cannot offer it as an installable backup.',
            '',
            f'1. Download **{linux_name}** and extract it anywhere you can write.',
            '2. Build the game on a Windows machine, then create that path inside the extracted folder and copy',
            '   the release folder contents there: `engine/weavecore/game-build/weavecore/build/release` (or legacy',
            '   `engine/weavecore/game-build/weavecore/build/release` for the WeaveCore build).',
            '3. Run `./EmblemWeave`, choose your dump on **Game Setup**, then press **Play**. With the Windows',
            '   engine supplied in step 2, Proton Experimental (through Steam), `umu-launcher` or Wine is required.',
            '',
            'On a Steam desktop, `tools/proton_validation.sh` in the repository runs the Proton Play test and writes a',
            'report bundle with `emblemweave.ini`, the `gfx: first frame presented` line and a save round-trip. Attach that',
            '`.tar.gz` to a report if you need to share Proton validation evidence.',
            '',
            'The launcher is native Linux; this archive starts the Windows engine through a compatibility runner.',
            'The native Linux engine is the recommended Linux path, and the AppImage is the official Linux',
            'distribution format. A working Linux desktop run does not by itself verify Steam Deck hardware. Read',
            '`README-LINUX.txt` in the archive; [docs/LINUX.md](docs/LINUX.md) and',
            '[docs/LINUX_PORT_STATUS.md](docs/LINUX_PORT_STATUS.md) describe the Linux support status and evidence.',
        ]
    text += ['', body, '']
    Path(args.out).write_text('\n'.join(text), encoding='utf-8')
    print(f'wrote {args.out}')
    print(json.dumps({'version': version, 'zip': zip_name, 'zipSha': zip_sha}, indent=2))


if __name__ == '__main__':
    main()
