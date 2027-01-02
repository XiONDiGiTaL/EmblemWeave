# SPDX-License-Identifier: GPL-3.0-or-later
"""Fingerprint everything a `cmake -S games/<id> -B <build>` run reads, so an unchanged one can be skipped.

build_game.cmd configures on every build.  That configure is the whole cost of a no-change build (~9 s of the ~10 s), and
it is pure work: the same cache, the same Ninja files, no new information.  This script prints a digest of the configure
inputs; the build script stores it next to the cache and compares before deciding to reconfigure.

What is in it (anything here changing must reconfigure):

  * the CMake version and the generator,
  * every CMakeLists.txt and *.cmake of the game folder, of recomp/cmake and of the repository root,
  * the compiler, linker, librarian and resource compiler (path, size, mtime) and sccache when present,
  * the environment the game folder reads: NX_ROOT, WEAVECORE_SITES and WEAVECORE_PLAIN (with their content), NX_LIFT_JOBS,
    WEAVECORE_CPU_VARIANT, NX_OPT, NX_EXTRA_FLAGS, NX_PYTHON, NX_LLVM, NX_NO_SCCACHE, NX_TOOLS,
  * every directory nxrecomp_add_module globs with CONFIGURE_DEPENDS (the lifter sources and the game's own .py), so a
    file added to or removed from one reconfigure -- CMAKE_SUPPRESS_REGENERATION means Ninja will not do it for us.

It is deliberately conservative: a wrong "unchanged" answer would build a stale graph, so anything uncertain is included.
Print one hex digest; exit 2 when a required input cannot be read (the caller then configures).
"""
import hashlib
import os
import subprocess
import sys

GLOBS = ['recomp/nxrecomp/*.py', 'recomp/nxrecomp/lift/*.py', 'recomp/nxrecomp/lift/tier2/*.py',
         'recomp/include/nxrecomp/*.h', 'recomp/games/{game}/*.py']
ENV = ['NX_ROOT', 'WEAVECORE_SITES', 'WEAVECORE_PLAIN', 'NX_LIFT_JOBS', 'WEAVECORE_CPU_VARIANT', 'NX_OPT', 'NX_EXTRA_FLAGS', 'NX_PYTHON',
       'NX_LLVM', 'NX_TOOLCHAIN', 'NX_NO_SCCACHE', 'NX_TOOLS', 'NX_USE_LAUNCHER']


def digest(files):
    h = hashlib.sha256()
    for path in files:
        st = os.stat(path)
        h.update(os.path.relpath(path, os.getcwd()).replace(os.sep, '/').encode('utf-8'))
        h.update(b'\0%d\0%d\0' % (st.st_size, int(st.st_mtime_ns)))
        if os.path.basename(path) in ('CMakeLists.txt',) or path.endswith('.cmake') or path.endswith('.py'):
            with open(path, 'rb') as f:      # small files: the content is the reliable identity, mtime the cheap one
                h.update(f.read())
        h.update(b'\0')
    return h


def main(argv):
    if len(argv) != 4:
        print('usage: configure_stamp.py <game> <game-dir> <root>', file=sys.stderr)
        return 2
    game, game_dir, root = argv[1], os.path.abspath(argv[2]), os.path.abspath(argv[3])
    try:
        h = hashlib.sha256()
        version = subprocess.run(['cmake', '--version'], capture_output=True, check=True).stdout.split(b'\n')[0]
        h.update(version + b'\0Ninja\0')
        files = []
        for base in (game_dir, os.path.join(root, 'recomp', 'cmake'), root):
            for name in sorted(os.listdir(base)):
                path = os.path.join(base, name)
                if os.path.isfile(path) and (name == 'CMakeLists.txt' or name.endswith('.cmake')):
                    files.append(path)
        h.update(digest(files).digest())
        tools = []
        llvm = os.environ.get('NX_LLVM') or 'C:/Program Files/LLVM/bin'
        for name in ('clang-cl.exe', 'lld-link.exe', 'llvm-lib.exe', 'llvm-rc.exe'):
            tools.append(os.path.join(llvm, name))
        sccache = os.path.join(root, 'tools', 'sccache', 'sccache.exe')
        if os.path.exists(sccache):
            tools.append(sccache)
        h.update(digest([t for t in tools if os.path.exists(t)]).digest())
        h.update(b'%s\0' % b';'.join(('%s=%s' % (k, os.environ.get(k, ''))).encode('utf-8') for k in ENV))
        for key in ('WEAVECORE_SITES', 'WEAVECORE_PLAIN'):
            path = os.environ.get(key, '')
            if path and os.path.exists(path):
                h.update(digest([path]).digest())
        globbed = []
        for pattern in GLOBS:
            pattern = pattern.format(game=game)
            directory, _, suffix = pattern.rpartition('/')
            directory = os.path.join(root, directory)
            prefix = suffix.lstrip('*')
            if not os.path.isdir(directory):
                continue
            globbed += [os.path.join(directory, n) for n in sorted(os.listdir(directory))
                        if n.endswith(prefix) and os.path.isfile(os.path.join(directory, n))]
        h.update(digest(globbed).digest())
    except (OSError, subprocess.CalledProcessError) as e:
        print('configure_stamp: %s' % e, file=sys.stderr)
        return 2
    print(h.hexdigest())
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
