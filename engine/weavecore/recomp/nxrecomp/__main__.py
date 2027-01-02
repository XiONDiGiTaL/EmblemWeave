# SPDX-License-Identifier: GPL-3.0-or-later
"""python -m nxrecomp <command> ...   (see README.md)

  lift   <input> <outdir> [--game NAME] [--kind nso|nx_elf|static_elf] [--base 0x..] [--name N] [--jobs J] [--shards S]
         [--patches FILE] [--sites FILE] [--plain FILE] [--locals off|exact|aapcs|lean]
         [--lift-cache DIR | --no-lift-cache]   lift every function of one module
         Reuses unchanged lift results from <outdir>/.liftcache (discovery and per-shard text); a hook on one function
         rewrites that function's shard alone. --no-lift-cache recomputes everything.
  cover  <input> [--game NAME] ...   per-instruction-word translation coverage of .text
  funcs  -> python -m nxrecomp.funcs
"""
import argparse
import hashlib
import pathlib
import platform
import sys


def package_digest(package):
    """sha256 over every .py file in a package, with its package-relative path."""
    digest = hashlib.sha256()
    for path in sorted(package.rglob('*.py')):
        digest.update(path.relative_to(package).as_posix().encode('utf-8'))
        digest.update(b'\0')
        digest.update(path.read_bytes())
        digest.update(b'\0')
    return digest.hexdigest()


def lift_banner():
    """One line naming the nxrecomp code and interpreter a lift is about to use (#150).

    The digest covers every .py file in the imported package, so a different nxrecomp import or a stale opt.py is
    visible in the build log without asking the reporter to hash files by hand. The package's __init__.py is empty,
    so hashing that file alone would identify nothing.
    """
    import nxrecomp

    package = pathlib.Path(nxrecomp.__file__).resolve().parent
    return 'nxrecomp: imported %s sha256 %s python %s (%s)' % (
        package, package_digest(package), platform.python_version(), sys.executable)


def load_plain(path):
    """--plain: memory offsets (from the module base, hex) of bytes mods patched, one `lo hi` range per line (# comments)."""
    out = []
    with open(path, encoding='utf-8') as f:
        for line in f:
            t = line.split('#', 1)[0].split()
            if len(t) >= 2:
                out.append((int(t[0], 16), int(t[1], 16)))
    return sorted(out)


def spec_from(a):
    kind = a.kind
    if not kind:
        magic = open(a.input, 'rb').read(4)
        kind = 'nso' if magic == b'NSO0' else 'static_elf'
    return {'kind': kind, 'path': a.input, 'base': int(a.base, 16), 'name': a.name, 'game': a.game, 'patches': a.patches, 'sites': a.sites, 'index': a.index,
            'plain': load_plain(a.plain) if getattr(a, 'plain', None) else [], 'locals': getattr(a, 'locals', None)}


def main(argv=None):
    ap = argparse.ArgumentParser(prog='nxrecomp')
    sub = ap.add_subparsers(dest='cmd', required=True)
    for name in ('lift', 'cover'):
        p = sub.add_parser(name)
        p.add_argument('input')
        if name == 'lift':
            p.add_argument('outdir')
            p.add_argument('--jobs', type=int, default=8)
            p.add_argument('--shards', type=int, default=0)
            p.add_argument('--locals', choices=('off', 'exact', 'aapcs', 'lean'), default=None,
                           help='A1 X-register/NZCV locals mode (default: NXRECOMP_LOCALS, then game config, then off)')
            p.add_argument('--lift-cache', metavar='DIR', help='where lift results are reused (default: <outdir>/.liftcache)')
            p.add_argument('--no-lift-cache', action='store_true', help='recompute every lift result; read and write no cache')
        p.add_argument('--game', default='generic')
        p.add_argument('--kind', choices=['nso', 'nx_elf', 'static_elf'])
        p.add_argument('--base', default='0x7100000000')
        p.add_argument('--name', default='main')
        p.add_argument('--patches')
        p.add_argument('--index', type=int, help='module index (NxModule.index, import ids); default: position in the game config')
        p.add_argument('--sites', help='site list: patches, inline callouts, hooks (see program.load_sites)')
        p.add_argument('--plain', help='ranges of mod-patched bytes: the functions holding them are lifted without the flags and '
                                       'tregs optimizations (program.Env.plain)')
    a = ap.parse_args(argv)
    if a.cmd == 'lift':
        print(lift_banner(), flush=True)
    spec = spec_from(a)
    from . import program
    if a.cmd == 'lift':
        program.lift_module(spec, a.outdir, a.jobs, a.shards, cache_dir=a.lift_cache, use_cache=not a.no_lift_cache,
                            locals_mode=a.locals)
        return 0
    from .config import load_game
    img = program.open_image(spec)
    ok, bad, _ = program.cover(img, load_game(a.game))
    return 0 if not bad else 1


if __name__ == '__main__':
    sys.exit(main())
