#!/usr/bin/env python3
"""Stamp `docs/index.html` and `docs/release.json` for a release.

The badge and download read the latest release at runtime, so no manual badge
edit is needed. The stamped version is the fallback for a page whose fetch is
blocked, and the stylesheet query is what stops a new release from being served
with a cached old palette.

A site that already names a newer release is left alone: re-running an older
tag's publish job must not put the older version back, because the page, the
badge and `release.json` would then advertise a release that is no longer the
newest.

  python tools/stamp_site.py --version 0.1.34
  python tools/stamp_site.py --version 0.1.34 --tag v0.1.34 --download https://...
"""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INDEX = ROOT / 'docs' / 'index.html'
RELEASE = ROOT / 'docs' / 'release.json'
REPO = 'https://github.com/XiONDiGiTaL/EmblemWeave'


def version_key(text: str) -> tuple[int, ...] | None:
    """A version as numbers, so 0.1.47 sorts after 0.1.46 and before 0.2.0."""
    parts = re.findall(r'\d+', str(text or ''))
    return tuple(int(part) for part in parts) if parts else None


def shown(key: tuple[int, ...]) -> str:
    return '.'.join(str(part) for part in key)


def stamped_version(release: Path) -> tuple[int, ...] | None:
    """The version `release.json` names, or None when it is missing or unreadable."""
    try:
        doc = json.loads(release.read_text(encoding='utf-8'))
    except (OSError, json.JSONDecodeError):
        return None
    if not isinstance(doc, dict):
        return None
    return version_key(doc.get('version') or '')


def stamp(index: Path, release: Path, version: str, tag: str, download: str) -> None:
    """Write the fallback version into the page and `release.json`, unless the site is newer."""
    current = stamped_version(release)
    wanted = version_key(version)
    if current is not None and wanted is not None and current > wanted:
        raise SystemExit(
            f'refusing to stamp {version}: {release.relative_to(ROOT) if release.is_relative_to(ROOT) else release} '
            f'already names {shown(current)}, which is newer. The site stays on the newer release.'
        )

    html = index.read_text(encoding='utf-8')
    html, n_css = re.subn(
        r'(<link rel="stylesheet" href="site\.css)(?:\?v=[^"]*)?(" id="site-css">)',
        rf'\g<1>?v={version}\g<2>',
        html,
    )
    html, n_chip = re.subn(r'(<span class="build" id="version">)v[^<]*(</span>)', rf'\g<1>v{version}\g<2>', html)
    html, n_badge = re.subn(r'(<li id="badge-release">)release [^<]*(</li>)', rf'\g<1>release {version}\g<2>', html)
    html, n_download = re.subn(r'(<a class="btn primary" id="download" href=")[^"]*(")', rf'\g<1>{download}\g<2>', html)
    html, n_js = re.subn(r'(<script src="site\.js)(?:\?v=[^"]*)?("></script>)', rf'\g<1>?v={version}\g<2>', html)
    missing = [
        name
        for name, n in [
            ('stylesheet', n_css),
            ('version chip', n_chip),
            ('release badge', n_badge),
            ('download', n_download),
            ('site script', n_js),
        ]
        if n != 1
    ]
    if missing:
        raise SystemExit('could not stamp ' + ', '.join(missing) + ': docs/index.html no longer has the expected markers')
    index.write_text(html, encoding='utf-8')

    release.write_text(
        json.dumps({'version': version, 'tag': tag, 'download': download, 'repo': REPO}, indent=2) + '\n',
        encoding='utf-8',
    )
    print(f'stamped docs/index.html and docs/release.json for {tag}')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--version', required=True, help='version without the leading v')
    ap.add_argument('--tag', default='', help='tag; defaults to v<version>')
    ap.add_argument('--download', default='', help='direct asset URL; defaults to the release page')
    args = ap.parse_args()
    version = args.version.lstrip('v')
    tag = args.tag or 'v' + version
    download = args.download or f'{REPO}/releases/tag/{tag}'
    stamp(INDEX, RELEASE, version, tag, download)


if __name__ == '__main__':
    main()
