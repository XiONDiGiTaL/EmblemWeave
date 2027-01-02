# SPDX-License-Identifier: GPL-3.0-or-later
"""Copy the ExeFS of your own dump to game/dump/exefs, the folder the lifter and weavecore.exe read, with `main` written uncompressed.

    python -I tools/nso/prepare_exefs.py --exefs <dump>/exefs [--out game/dump/exefs] [--game fortunesweave]

Checks first that main is the build the game's recomp config supports (recomp/games/<game>/config.py, BUILDS), so a different
version is reported in seconds instead of failing an hour into the lift. The dump is only read. `source.txt` in the output records
which ExeFS it came from (EmblemWeave uses it to see that the copy is current).

The output is staging for the lifter, not a dump: ExeFS patches are applied to `--out` after this script finishes, never to the
source `--exefs` folder. An NSO that cannot be validated is refused with its path and segment, before a decompressor's opaque error
can leave the caller guessing which file was damaged.
"""
import argparse
import os
import re
import shutil
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from nso_unpack import NsoError, unpack     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FILES = ('main', 'sdk', 'subsdk0', 'subsdk1', 'subsdk2', 'rtld')
OPTIONAL = ('main.npdm',)


def supported_builds(game):
    """BUILDS of recomp/games/<game>/config.py (build id -> version), read as text so nothing of the lifter is imported."""
    path = os.path.join(ROOT, 'recomp', 'games', game, 'config.py')
    # A packaged install ships the built engine and no recompiler sources, so the file is not
    # there: the build id is then not checked, the same state as a config with no BUILDS. The
    # first press of Play in such an install still has to write the uncompressed main, which is
    # why this tool travels with the package.
    try:
        text = open(path, encoding='utf-8').read()
    except OSError:
        print(f'prepare_exefs: {path} is not here, so the build id is not checked against a supported list', flush=True)
        return {}
    block = re.search(r'BUILDS\s*=\s*\{(.*?)\}', text, re.S)
    return dict(re.findall(r"'([0-9A-Fa-f]{40})'\s*:\s*'([^']*)'", block.group(1))) if block else {}


def _copy_atomic(src, dst):
    tmp = dst + '.tmp'
    shutil.copyfile(src, tmp)
    os.replace(tmp, dst)


def _write_atomic(path, data):
    tmp = path + '.tmp'
    with open(tmp, 'wb') as f:
        f.write(data)
    os.replace(tmp, path)


def _recovery(exefs):
    """Say how a damaged work copy is replaced without suggesting the original dump is disposable."""
    parent = os.path.dirname(os.path.abspath(exefs))
    return (
        f'The source ExeFS was not modified. If {exefs} is a copy under EmblemWeave\'s work folder '
        f'(for example .../data/work/nup/<title>-v<version>), the launcher rebuilds that copy from your .nup, .nsp or .xci '
        'on the next build, so you do not have to delete it by hand. If the same error returns, the package the copy is '
        'refilled from is damaged. If this is your own extracted dump, restore its exefs/main from a fresh copy of the same '
        f'update ({parent}); the rest of the dump does not need to be replaced.'
    )


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--exefs', required=True, help="the dump's exefs folder (main, sdk, subsdk0..2, rtld)")
    ap.add_argument('--out', default=os.path.join(ROOT, 'game', 'dump', 'exefs'))
    ap.add_argument('--game', default='fortunesweave')
    a = ap.parse_args()

    missing = [f for f in FILES if not os.path.isfile(os.path.join(a.exefs, f))]
    if missing:
        sys.exit(f'prepare_exefs: {a.exefs} has no {", ".join(missing)}. Pick the exefs folder of the decrypted dump '
                 f'(of the update when you have one).')
    src_main = os.path.join(a.exefs, 'main')
    data = open(src_main, 'rb').read()
    if len(data) < 0x60:
        sys.exit(f'prepare_exefs: {src_main} is only {len(data)} bytes, too short for an NSO header. '
                 'The ExeFS copy is incomplete; restore it from the game package.')
    if data[:4] != b'NSO0':
        sys.exit('prepare_exefs: main is not an NSO. The dump must be decrypted (exefs files start with "NSO0").')
    head = data[:0x60]
    build_id = head[0x40:0x54].hex().upper()
    builds = supported_builds(a.game)
    if builds and build_id not in builds:
        sys.exit(f'prepare_exefs: main has build id {build_id}, which this recomp does not support. Supported: '
                 + ', '.join(f'{b} (version {v})' for b, v in builds.items()) + '. Dump that update of the game.')
    print(f'main: build id {build_id}' + (f' (version {builds[build_id]})' if build_id in builds else ''), flush=True)

    os.makedirs(a.out, exist_ok=True)
    for name in FILES + OPTIONAL:
        src = os.path.join(a.exefs, name)
        if not os.path.isfile(src):
            continue
        dst = os.path.join(a.out, name)
        if name == 'main':
            try:
                out, flags = unpack(data, src_main)
            except NsoError as e:
                sys.exit(f'prepare_exefs: cannot prepare {src_main}:\n  {e}\n\n{_recovery(a.exefs)}')
            _write_atomic(dst, out)
            print(f'main: {"uncompressed" if flags & 0x87 else "copied"} ({len(out)} bytes)', flush=True)
        else:
            _copy_atomic(src, dst)
            print(f'{name}: copied', flush=True)
    _write_atomic(
        os.path.join(a.out, 'source.txt'),
        (a.exefs.replace('\\', '/') + '\n' + build_id + '\n').encode(),
    )
    print(f'ExeFS ready in {a.out}', flush=True)


if __name__ == '__main__':
    main()
