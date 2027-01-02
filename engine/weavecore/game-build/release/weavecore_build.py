# SPDX-License-Identifier: GPL-3.0-or-later
"""First-run game build of the release package: turns the player's own dump into weavecore.exe on their PC.

    python -I tools/build/weavecore_build.py --exefs <dump>/updates/<v>/exefs --game <install folder> [--jobs N] [--keep] [--cpu V]
    python -I tools/build/weavecore_build.py --check --game <install folder> [--cpu V]

--cpu picks the build for the processor (CPU_VARIANTS): v3 (AVX2 + BMI2 + FMA3), fma (FMA3 + AVX) or compat (no FMA3: Sandy
Bridge, Ivy Bridge, Xeon E5 v1/v2, AMD Bulldozer, ...; issue 33). auto (the default; EmblemWeave passes the one it detected) asks the
bundled Zig what this processor has and takes the fastest it runs. The variant is part of the build stamp, so a weavecore.exe built for
another one is rebuilt.

The package ships no game code. This script
  1. verifies the dump's ExeFS against dump_hashes.json (the supported build: sha256 of every module + main's build ID) and writes
     <game>/exefs: the same NSOs with main uncompressed (the console's main is ZBIC-compressed; tools/build/nso_unpack.py),
  2. lifts the six NSOs with the bundled lifter (recomp/nxrecomp) into <game>/build/lift,
  3. compiles the generated C++ with the bundled Zig (zig c++, mingw target) into <game>/build/obj, in parallel,
  4. links weavecore.exe = sdk/weavecore_stub.cpp + the lifted objects + sdk/weavecore.lib (the runtime, weavecore.dll in the package),
  5. deletes the generated sources and objects (unless --keep) and records the result in <game>/build/done.json.

The build stamp (state.json, done.json) is the dump (main build ID, module hashes) plus tool_stamp(): everything in this
package that goes into weavecore.exe (lifter sources, main.sites, compile flags and processor variant, the SDK files with weavecore.lib). A release that
changes any of them makes an older stamp stale: Set up then lifts, compiles and links again from scratch (the old weavecore.exe
stays until the new one is linked over it). --check compares <game>/build/done.json with this package's tools only (no
dump check, well under a second) and prints one JSON line {"current": bool, "reason": text}; exit 0 current, 3 not.

Resumable: a module's lift counts once its marker file is written, an object once it is renamed into place, so a stopped
build continues where it stopped. A file named <game>/build/cancel stops it (EmblemWeave's Pause).
Output for EmblemWeave, one per line on stdout:  @progress <phase> <done> <total> <text>  /  @error <text>
Exit codes: 0 done, 1 error, 2 canceled.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor, FIRST_COMPLETED, wait

HERE = os.path.dirname(os.path.abspath(__file__))
ENGINE = os.path.dirname(os.path.dirname(HERE))          # engine/weavecore
RECOMP = os.path.join(HERE, 'recomp')
if not os.path.isdir(RECOMP):
    RECOMP = os.path.join(ENGINE, 'recomp')              # EmblemWeave source tree
SDK = os.path.join(HERE, 'sdk')
if not os.path.isdir(SDK):
    SDK = os.path.join(ENGINE, 'tools', 'build', 'sdk')   # staged player runtime of an EmblemWeave release
WINDOWS = os.name == 'nt'
# the same Windows target from either host: on Linux EmblemWeave starts weavecore.exe through Wine/Proton
ZIG = os.path.join(HERE, 'zig', 'zig.exe' if WINDOWS else 'zig')
FORMAT = 2          # bump when the build layout or the stamp changes: older builds (partial or done) are then started over
# the lifter as game-build/scripts/make-release.ps1 ships it: paths under RECOMP, the same in the zip (tools/build/recomp/...)
# and in the repo (recomp/...)
LIFTER = ['nxrecomp', 'include/nxrecomp', 'games/fortunesweave/CMakeLists.txt', 'games/fortunesweave/config.py',
          'games/fortunesweave/hot.txt', 'games/fortunesweave/inline.txt']
SITES = 'games/fortunesweave/main.sites'
# ranges of mod-patched bytes in main (hex `lo hi` per line, module offsets), passed by EmblemWeave when it applied exefs patches;
# empty for an unpatched main. The functions holding them are lifted without the flags and tregs optimizations.
PLAIN = ''
# what the link takes from sdk/ besides the lifted objects and weavecore.lib (stamped on its own, as 'runtime')
SDK_FILES = ['weavecore_stub.cpp', 'weavecore_rt_api.h', 'weavecore_fma.c', 'weavecore.rc', 'weavecore.manifest', 'weavecore.ico']

# name, NSO file, guest base, NxModule.index, translation units (as recomp/games/fortunesweave/CMakeLists.txt)
MODULES = [
    ('main', 'main', 0x7100000000, 0, 153),
    ('sdk', 'sdk', 0x7500000000, 1, 50),
    ('subsdk0', 'subsdk0', 0x7600000000, 2, 5),
    ('subsdk1', 'subsdk1', 0x7640000000, 3, 14),
    ('subsdk2', 'subsdk2', 0x7680000000, 4, 3),
    ('rtld', 'rtld', 0x7700000000, 5, 1),
]
EXEFS_FILES = ['main', 'sdk', 'subsdk0', 'subsdk1', 'subsdk2', 'rtld', 'main.npdm']
# The builds of the game code, one per kind of processor. What the lifted code needs: CMPXCHG16B (the guest's 128-bit exclusive
# pairs, ctx.h) and nothing else beyond x86-64; everything more is speed. weavecore.dll is baseline x86-64 (its AVX2 / FMA3 code: the
# BC7 encoder, the UCRT's math, picked by CPUID at run time), so the processor this needs is the game code's.
#   v3      FMA3 plus AVX2 and BMI2 (x86-64-v3): 256-bit AVX2 for the guest's vector work and copies, BMI2 for variable shifts
#           and bit tests. Intel Haswell (2013), AMD Excavator (2015) and newer.
#   fma     FMA3 (with AVX, which it implies in LLVM): the guest's FMADD / FMLA family is one vfmadd. Intel Haswell (2013), AMD
#           Piledriver (2012) and newer.
#   compat  no FMA3: std::fma / fmaf are calls into sdk/weavecore_fma.c (musl's, correctly rounded: the same bits as vfmadd; the fma
#           Zig links otherwise is not exact), so slower in float-heavy code. SSE4.2 and POPCNT keep rounding (FRINT*) and CNT
#           inline. Intel Nehalem (2008) and newer, AMD Bulldozer (2011) and newer: Sandy / Ivy Bridge, Xeon E5 v1 / v2 (issue 33).
# 'needs' is what weavecore.dll checks before the first game instruction (weavecore_rt_api.h WEAVECORE_CPU_*, the stub passes it on);
# EmblemWeave picks the variant by the same rule (cpu.rs choose).
CPU_VARIANTS = {
    'v3': {'mcpu': 'x86_64+cx16+sse4_2+popcnt+avx+avx2+bmi2+fma', 'needs': 'WEAVECORE_CPU_NEEDS_V3_BUILD',
           'features': ('cx16', 'sse4_2', 'popcnt', 'avx', 'avx2', 'bmi2', 'fma'), 'link': []},
    'fma': {'mcpu': 'x86_64+cx16+fma', 'needs': 'WEAVECORE_CPU_NEEDS_FMA_BUILD', 'features': ('cx16', 'sse4_2', 'avx', 'fma'), 'link': []},
    'compat': {'mcpu': 'x86_64+cx16+sse4_2+popcnt', 'needs': 'WEAVECORE_CPU_NEEDS_COMPAT_BUILD', 'features': ('cx16', 'sse4_2', 'popcnt'),
               'link': ['weavecore_fma.c']},
}
CPU_ORDER = ('v3', 'fma', 'compat')             # auto: the fastest first
CPU_LABELS = {'v3': 'AVX2 + BMI2 + FMA3', 'fma': 'FMA3 + AVX', 'compat': 'SSE4.2 + POPCNT (no FMA3)'}
# recomp/cmake/NxRecomp.cmake flags for the lifted code, in clang (not clang-cl) syntax, plus NX_INLINE_INDIRECT
# (recomp/games/fortunesweave/CMakeLists.txt); -mcpu per variant. -ffp-contract=off: no multiply and add is fused that the guest kept apart.
# -O2 matches NX_OPT and #47: the release package is the path players actually build with, so leaving this at /O1 would
# have kept the slow occlusion-culler code even after the CMake migration. The build stamp includes these flags, so an
# existing weavecore.exe is rebuilt once on the first launch after the update.
CXXFLAGS_COMMON = ['-std=c++20', '-O2', '-w', '-fno-exceptions', '-fno-rtti', '-fno-strict-aliasing', '-ffp-contract=off', '-fno-math-errno',
                   '-fno-threadsafe-statics', '-DNX_INLINE_INDIRECT']


def cxxflags(variant):
    """The compile flags of the lifted code for a CPU_VARIANTS key ('fma': the flags every release before 0.1.7 used)."""
    return ['-target', 'x86_64-windows-gnu', '-mcpu=' + CPU_VARIANTS[variant]['mcpu']] + CXXFLAGS_COMMON
CREATE_NO_WINDOW = 0x08000000
BELOW_NORMAL = 0x00004000


def say(kind, *parts):
    print('@' + kind + ' ' + ' '.join(str(p) for p in parts), flush=True)


def progress(phase, done, total, text):
    say('progress', phase, done, total, text)


class Fail(Exception):
    pass


class Cancelled(Exception):
    pass


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def sites_hash():
    """Content hash of the hook-site list under its logical name, so the stamp does not depend on where it sits."""
    return hashlib.sha256(b'main.sites\0' + open(SITES, 'rb').read()).hexdigest()


def plain_hash():
    """Content hash of the mod-patched ranges, or '' when no patches were applied to main."""
    if not PLAIN or not os.path.isfile(PLAIN):
        return ''
    return hashlib.sha256(b'main.plain\0' + open(PLAIN, 'rb').read()).hexdigest()


def tree_hash(root, rels):
    """One sha256 over the files under root/rel for each rel (a file or a folder, walked in sorted order): each file's path
    relative to root and its sha256. Python's bytecode caches are left out (the lifter's own runs write them); a missing
    path counts as missing, so the hash still compares."""
    h = hashlib.sha256()
    for rel in rels:
        top = os.path.join(root, *rel.split('/'))
        if os.path.isfile(top):
            files = [rel]
        elif os.path.isdir(top):
            files = []
            for d, dirs, names in os.walk(top):
                dirs[:] = [x for x in dirs if x != '__pycache__']
                files += [os.path.relpath(os.path.join(d, n), root).replace('\\', '/') for n in names if not n.endswith('.pyc')]
        else:
            h.update(('%s\0missing\0' % rel).encode())
            continue
        for f in sorted(files):
            h.update(('%s\0%s\0' % (f, sha256(os.path.join(root, *f.split('/'))))).encode())
    return h.hexdigest()


# EmblemWeave keeps the same shader translator version in its setup and in the harness journal
# (tools/shaders/harness/Batch.cs TranslatorVersion): keep them equal. The setup's shader_cache/setup.json
# records this value outside the repository, so a translator-only output change must bump both this value
# and the harness version, or an existing install can keep the old shaders. A release that changes the
# runtime library rebuilds weavecore.exe regardless (tool_stamp above).
SHADER_TRANSLATOR_VERSION = 3


def tool_stamp(variant):
    """The part of the build stamp this package decides: a release that changes any of it rebuilds weavecore.exe. The processor
    variant is in it as well, so a weavecore.exe built for another one is rebuilt (the lift is kept: see main)."""
    return {'lifter': tree_hash(RECOMP, LIFTER), 'sites': sites_hash(), 'plain': plain_hash(), 'sdk': tree_hash(SDK, SDK_FILES),
            'runtime': sha256(os.path.join(SDK, 'weavecore.lib')), 'cxxflags': cxxflags(variant), 'cpu': variant,
            'modules': [list(m) for m in MODULES]}


# WEAVECORE_CPU_FORCE_MISSING names (as weavecore.dll and EmblemWeave read them) -> Zig's feature names
FORCE_NAMES = {'fma': ('fma',), 'avx': ('avx', 'avx2', 'fma'), 'avx2': ('avx2',), 'bmi2': ('bmi2',), 'cx16': ('cx16',), 'sse42': ('sse4_2',),
               'sse4.2': ('sse4_2',), 'popcnt': ('popcnt',)}


def host_features():
    """This processor's features as the bundled Zig detects them (`zig targets`: .native .cpu .features), or None when that
    cannot be read. Zig leaves AVX and FMA out when the operating system does not save the YMM registers, as the check in
    weavecore.dll does. WEAVECORE_CPU_FORCE_MISSING (a test hook, as for EmblemWeave and weavecore.dll) hides features."""
    try:
        out = subprocess.run([ZIG, 'targets'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL,
                             creationflags=CREATE_NO_WINDOW, timeout=120).stdout.decode('utf-8', 'replace')
    except (OSError, subprocess.SubprocessError):
        return None
    i = out.find('.native')
    j = out.find('.features', i) if i >= 0 else -1
    if j < 0:
        return None
    feats = set(re.findall(r'"([^"]+)"', out[j:out.find('}', j)]))
    if not feats:
        return None
    for name in os.environ.get('WEAVECORE_CPU_FORCE_MISSING', '').split(','):
        feats.difference_update(FORCE_NAMES.get(name.strip().lower(), ()))
    return feats


def pick_variant(want):
    """--cpu (v3 / fma / compat / auto) -> (variant, None), or (None, why) when this processor runs none of them. auto:
    WEAVECORE_BUILD_CPU when set to a variant, else the fastest one this processor runs; fma when the processor cannot be read."""
    if want in (None, '', 'auto'):
        want = os.environ.get('WEAVECORE_BUILD_CPU', '').strip().lower() or 'auto'
    if want in CPU_VARIANTS:
        return want, None
    if want != 'auto':
        return None, 'unknown --cpu %s (v3, fma, compat or auto)' % want
    feats = host_features()
    if feats is None:
        return 'fma', None
    for v in CPU_ORDER:
        if all(f in feats for f in CPU_VARIANTS[v]['features']):
            return v, None
    missing = [f for f in CPU_VARIANTS['compat']['features'] if f not in feats]
    return None, ("This PC's processor does not support %s, which the game needs (an Intel Core i3 / i5 / i7 of 2008 or newer, or "
                  "an AMD FX of 2011 or newer)." % ', '.join(f.replace('cx16', 'CMPXCHG16B').replace('sse4_2', 'SSE4.2').upper() for f in missing))


def check(game, variant):
    """Whether weavecore.exe and <game>/build/done.json were built with this package's tools for this processor: (current, reason)."""
    if not os.path.isfile(os.path.join(game, 'weavecore.exe')):
        return False, 'weavecore.exe is not built yet'
    done = read_json(os.path.join(game, 'build', 'done.json'))
    if not isinstance(done, dict):
        return False, 'weavecore.exe has no finished build record'
    if done.get('format') != FORMAT or not isinstance(done.get('tools'), dict):
        return False, 'weavecore.exe was built by an older release'
    want = tool_stamp(variant)
    changed = [k for k in want if done['tools'].get(k) != want[k]]
    if 'cpu' in changed and done['tools'].get('cpu') in CPU_VARIANTS:
        was = done['tools']['cpu']
        return False, 'weavecore.exe is the %s build; this processor needs the %s build' % (CPU_LABELS.get(was, was), CPU_LABELS[variant])
    if changed:
        return False, 'this release changes ' + ', '.join(changed)
    shaders = read_json(os.path.join(game, 'shader_cache', 'setup.json'))
    if isinstance(shaders, dict) and shaders.get('translator_version') != SHADER_TRANSLATOR_VERSION:
        return False, 'this release changes the shader translator (shaders are translated again)'
    return True, 'weavecore.exe matches this release'


def read_json(path):
    """The JSON in path, or None if it is missing or unreadable (a file cut short by a crash or power loss starts over)."""
    try:
        with open(path, encoding='utf-8') as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def write_json(path, value):
    """Write through a temporary file and rename, so a stop mid-write never leaves half a file behind."""
    tmp = path + '.tmp'
    with open(tmp, 'w', encoding='utf-8') as f:
        json.dump(value, f, indent=1)
    os.replace(tmp, path)


def verify(exefs):
    want = json.load(open(os.path.join(HERE, 'dump_hashes.json'), encoding='utf-8'))
    missing = [n for n in want['sha256'] if not os.path.isfile(os.path.join(exefs, n))]
    if missing:
        raise Fail('The game files folder %s is missing %s. Pick the exefs of a complete dump.' % (exefs, ', '.join(missing)))
    with open(os.path.join(exefs, 'main'), 'rb') as f:
        head = f.read(0x60)
    if head[:4] != b'NSO0':
        raise Fail('exefs/main is not a decrypted NSO. Extract the game files with your own keys first (decrypted exefs and romfs).')
    bid = head[0x40:0x54].hex()
    if bid != want['main_build_id']:
        raise Fail('This is a different version of the game (main build ID %s). This release supports %s (build ID %s).'
                   % (bid, want['version'], want['main_build_id']))
    names = list(want['sha256'])
    for i, n in enumerate(names):
        progress('verify', i, len(names), 'Checking your game files: %s' % n)
        got = sha256(os.path.join(exefs, n))
        if n == 'main' and got == want.get('main_plain_sha256'):
            continue                     # a dump tool that already wrote main uncompressed
        if got != want['sha256'][n]:
            raise Fail('exefs/%s does not match the supported %s dump (sha256 %s). Re-dump the game, or check that the update %s is installed.'
                       % (n, want['version'], got, want['version']))
    progress('verify', len(names), len(names), 'Game files match %s' % want['version'])
    return want


def write_exefs(exefs, out):
    """<game>/exefs: the dump's NSOs, main uncompressed (the lifter and the runtime read plain NSOs only)."""
    sys.path.insert(0, HERE)
    from nso_unpack import unpack
    os.makedirs(out, exist_ok=True)
    for n in EXEFS_FILES:
        src = os.path.join(exefs, n)
        if not os.path.isfile(src):
            continue
        dst = os.path.join(out, n)
        if n == 'main':
            data = open(src, 'rb').read()
            flags = int.from_bytes(data[12:16], 'little')
            if flags & 0x87:
                progress('verify', 0, 1, 'Unpacking main (ZBIC)')
                data, _ = unpack(data)
            tmp = dst + '.tmp'
            with open(tmp, 'wb') as f:
                f.write(data)
            os.replace(tmp, dst)
        else:
            shutil.copyfile(src, dst)


def popen(cmd, **kw):
    if WINDOWS:
        kw['creationflags'] = CREATE_NO_WINDOW | BELOW_NORMAL
    return subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, **kw)


class Runner:
    """Runs tool processes; kills them all when the cancel file appears."""

    def __init__(self, cancel_file):
        self.cancel_file = cancel_file
        self.procs = set()
        self.lock = threading.Lock()
        self.canceled = False
        threading.Thread(target=self._watch, daemon=True).start()

    def _watch(self):
        while True:
            if os.path.exists(self.cancel_file):
                self.canceled = True
                with self.lock:
                    for p in list(self.procs):
                        try:
                            p.kill()
                        except OSError:
                            pass
            time.sleep(0.3)

    def check(self):
        if self.canceled or os.path.exists(self.cancel_file):
            self.canceled = True
            raise Cancelled()

    def run(self, cmd, env=None, cwd=None, on_line=None):
        self.check()
        p = popen(cmd, env=env, cwd=cwd)
        with self.lock:
            self.procs.add(p)
        tail = []
        for raw in p.stdout:
            line = raw.decode('utf-8', 'replace').rstrip()
            tail.append(line)
            del tail[:-30]
            if on_line:
                on_line(line)
        rc = p.wait()
        with self.lock:
            self.procs.discard(p)
        self.check()
        return rc, '\n'.join(tail)


def lift(runner, exefs, gen, jobs):
    """One lifter process per module (the lifter itself runs `jobs` worker processes)."""
    sites = SITES if os.path.isabs(SITES) else os.path.join(RECOMP, 'games', 'fortunesweave', 'main.sites')
    for k, (name, nso, base, index, shards) in enumerate(MODULES):
        out = os.path.join(gen, name)
        marker = os.path.join(out, '.lifted')
        if os.path.isfile(marker):
            continue
        progress('lift', k, len(MODULES), 'Translating the game code: %s (%d of %d)' % (name, k + 1, len(MODULES)))
        if os.path.isdir(out):
            shutil.rmtree(out)
        os.makedirs(out)
        args = ['lift', os.path.join(exefs, nso), out, '--name', name, '--base', hex(base), '--shards', str(shards),
                '--jobs', str(jobs), '--game', 'fortunesweave', '--index', str(index)]
        if name == 'main':
            args += ['--sites', sites]
            if PLAIN:
                args += ['--plain', PLAIN]
        cmd = [sys.executable, '-I', os.path.abspath(__file__), '--lift-one', json.dumps(args)]
        rc, tail = runner.run(cmd, cwd=RECOMP)
        if rc != 0:
            raise Fail('Translating %s failed (exit %d):\n%s' % (name, rc, tail))
        open(marker, 'w').write('ok\n')
    progress('lift', len(MODULES), len(MODULES), 'Game code translated')


def free_memory():
    """Available physical memory in bytes, or None."""
    if not WINDOWS:
        try:
            with open('/proc/meminfo') as f:
                for line in f:
                    if line.startswith('MemAvailable:'):
                        return int(line.split()[1]) * 1024
        except (OSError, ValueError, IndexError):
            pass
        return None
    try:
        import ctypes

        class MS(ctypes.Structure):
            _fields_ = [('len', ctypes.c_uint32), ('load', ctypes.c_uint32)] + [(n, ctypes.c_uint64) for n in
                        ('total', 'avail', 'pagetotal', 'pageavail', 'virttotal', 'virtavail', 'extavail')]
        m = MS(len=ctypes.sizeof(MS))
        return m.avail if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m)) else None
    except (AttributeError, OSError):
        return None


def compile_all(runner, gen, obj, jobs, env, variant):
    units = []
    for name, _, _, _, shards in MODULES:
        d = os.path.join(gen, name)
        for f in sorted(os.listdir(d)):
            if f.endswith('.cpp'):
                units.append((name, os.path.join(d, f)))
    total = len(units)
    todo = []
    for name, src in units:
        o = os.path.join(obj, name, os.path.basename(src)[:-4] + '.o')
        if not os.path.isfile(o):
            todo.append((name, src, o))
    done = total - len(todo)
    progress('compile', done, total, 'Compiling: %d of %d' % (done, total))
    for name, _, _, _, _ in MODULES:
        os.makedirs(os.path.join(obj, name), exist_ok=True)
    # biggest first, so the long ones do not end up last on a single core
    todo.sort(key=lambda t: -os.path.getsize(t[1]))

    def one(t):
        name, src, o = t
        tmp = o + '.tmp'
        cmd = [ZIG, 'c++'] + cxxflags(variant) + ['-I', os.path.join(RECOMP, 'include'), '-I', os.path.dirname(src), '-c', src, '-o', tmp]
        rc, tail = runner.run(cmd, env=env)
        if rc != 0:
            return 'Compiling %s/%s failed (exit %d):\n%s' % (name, os.path.basename(src), rc, tail)
        try:
            replace_retry(tmp, o)
        except OSError as e:     # a failed unit, retried one at a time below, not an abort of the whole build
            return 'Compiling %s/%s: %s' % (name, os.path.basename(src), e)
        return None

    # a big unit takes a GB or two in clang; with too many at once memory runs out and clang dies on every unit with
    # exit 541541187 (0x20474343: an uncaught C++ exception, std::bad_alloc)
    # ponytail: 2 GiB per job is a guess from the unit sizes; measure if machines with plenty of RAM get capped
    # The free memory is looked at again before every start, not once at the beginning: a player who closes a browser while the
    # build runs gets the extra jobs, and one who opens something big gets fewer new ones (running jobs are never stopped).
    # At most one job is started per second, because a job that just started has not taken its memory yet.
    per_job = 2 << 30
    failed = []
    queue = list(todo)
    limited = False                      # the last start was held back by low memory
    with ThreadPoolExecutor(max_workers=jobs) as ex:
        pending = {}
        try:
            while queue or pending:
                if queue and len(pending) < jobs:
                    avail = free_memory()
                    held = bool(pending) and avail is not None and avail < per_job    # one job always runs, whatever the memory
                    if not held:
                        t = queue.pop(0)
                        pending[ex.submit(one, t)] = t
                    if held != limited:
                        limited = held
                        progress('compile', done, total, 'Compiling: %d of %d%s' % (done, total, ' (free memory is low, %d at a time)' % len(pending) if limited else ''))
                # wake up soon to look at the memory again while jobs are held back or can still be added
                room = bool(queue) and len(pending) < jobs
                fin, _ = wait(pending, timeout=1.0 if room else None, return_when=FIRST_COMPLETED)
                for f in fin:
                    t = pending.pop(f)
                    if f.result():
                        failed.append(t)
                        continue
                    done += 1
                    progress('compile', done, total, 'Compiling: %d of %d%s' % (done, total, ' (free memory is low, %d at a time)' % max(1, len(pending)) if limited else ''))
        except BaseException:
            for f in pending:
                f.cancel()
            raise
    for t in failed:                     # again one at a time with all the memory: only a failure here is real
        err = one(t)
        if err:
            raise Fail(err)
        done += 1
        progress('compile', done, total, 'Compiling: %d of %d' % (done, total))


def replace_retry(src, dst):
    """os.replace, retried for a few seconds: an antivirus scanning a freshly written file holds it open (PermissionError)."""
    delay = 0.1
    while True:
        try:
            os.replace(src, dst)
            return
        except PermissionError:
            if delay > 3.2:
                raise
            time.sleep(delay)
            delay *= 2


def clear_high_entropy_va(exe):
    """weavecore.exe keeps host allocations low (the guest ranges at 0x71_0000_0000 must stay free): no high-entropy ASLR,
    as /HIGHENTROPYVA:NO does for the clang-cl build. zig's linker has no flag for it, so clear the PE bit."""
    with open(exe, 'r+b') as f:
        f.seek(0x3c)
        pe = int.from_bytes(f.read(4), 'little')
        f.seek(pe + 24)
        if f.read(2) != b'\x0b\x02':
            raise Fail('weavecore.exe is not a PE32+ image')
        off = pe + 24 + 70
        f.seek(off)
        dc = int.from_bytes(f.read(2), 'little') & ~0x20
        f.seek(off)
        f.write(dc.to_bytes(2, 'little'))


def link(runner, obj, game, env, variant, dst=None):
    progress('link', 0, 1, 'Linking weavecore.exe')
    libs = []
    for name, _, _, _, _ in MODULES:
        a = os.path.join(obj, 'weavecore_%s.a' % name)
        if os.path.isfile(a):
            os.remove(a)
        objs = sorted(os.path.join(obj, name, f) for f in os.listdir(os.path.join(obj, name)) if f.endswith('.o'))
        rsp = os.path.join(obj, '%s.rsp' % name)
        # UTF-8, not the ANSI code page: zig ar reads the response file as UTF-8, so a game folder path with non-ASCII
        # characters (an accented user name) failed the archive step.
        with open(rsp, 'w', encoding='utf-8') as f:
            f.write('\n'.join('"%s"' % p.replace('\\', '/') for p in objs))
        rc, tail = runner.run([ZIG, 'ar', 'rcs', a, '@' + rsp], env=env)
        if rc != 0:
            raise Fail('Archiving %s failed (exit %d):\n%s' % (name, rc, tail))
        libs.append(a)
    # the variant's own sources (compat: sdk/weavecore_fma.c), as C and ahead of the libraries, so their fma / fmaf are the ones linked
    extra = []
    for src in CPU_VARIANTS[variant]['link']:
        o = os.path.join(obj, os.path.splitext(src)[0] + '.o')
        rc, tail = runner.run([ZIG, 'cc', '-target', 'x86_64-windows-gnu', '-mcpu=' + CPU_VARIANTS[variant]['mcpu'], '-O1', '-ffp-contract=off',
                               '-fno-math-errno', '-c', os.path.join(SDK, src), '-o', o], env=env)
        if rc != 0:
            raise Fail('Compiling %s failed (exit %d):\n%s' % (src, rc, tail))
        extra.append(o)
    tmp = os.path.join(obj, 'weavecore.exe')
    # WEAVECORE_CPU_NEEDS: what weavecore.dll checks the processor for before the game starts (weavecore_rt_api.h)
    cmd = [ZIG, 'c++', '-target', 'x86_64-windows-gnu', '-mcpu=x86_64+cx16', '-O1', '-fno-exceptions', '-fno-rtti', '-I', SDK,
           '-DWEAVECORE_CPU_NEEDS=' + CPU_VARIANTS[variant]['needs'], os.path.join(SDK, 'weavecore_stub.cpp'), os.path.join(SDK, 'weavecore.rc')] +         extra + libs + [os.path.join(SDK, 'weavecore.lib'), '-o', tmp, '-Wl,--stack,134217728', '-Wl,--subsystem,windows']
    rc, tail = runner.run(cmd, env=env, cwd=SDK)
    if rc != 0:
        raise Fail('Linking weavecore.exe failed (exit %d):\n%s' % (rc, tail))
    clear_high_entropy_va(tmp)
    dst = dst or os.path.join(game, 'weavecore.exe')
    replace_retry(tmp, dst)
    progress('link', 1, 1, 'weavecore.exe built')
    return dst


EMBLEMWAVE_MODULES = ('main', 'sdk', 'subsdk0', 'subsdk1', 'subsdk2', 'rtld')


def emblemweave_stamp(exefs, variant):
    """Build stamp of the EmblemWeave layout: the release tools, the prepared (and patched) game files and the hook sites."""
    return {'format': FORMAT, 'mode': 'emblemweave', 'variant': variant, 'tools': tool_stamp(variant),
            'exefs': {n: sha256(os.path.join(exefs, n)) for n in EMBLEMWAVE_MODULES}}


def emblemweave_check(a, variant):
    """Whether --out is the current player build of the prepared ExeFS in --exefs (same release tools, same files)."""
    global SITES, PLAIN, ZIG
    out = os.path.abspath(a.out)
    if a.sites:
        SITES = os.path.abspath(a.sites)
    PLAIN = os.path.abspath(a.plain) if a.plain else ''
    if a.zig:
        ZIG = os.path.abspath(a.zig)
    if not os.path.isfile(out):
        return False, 'weavecore.exe is not built yet'
    done = read_json(os.path.join(os.path.abspath(a.work), 'done.json'))
    if not isinstance(done, dict) or done.get('format') != FORMAT or done.get('mode') != 'emblemweave':
        return False, 'weavecore.exe has no finished player build record'
    if done.get('stamp') != emblemweave_stamp(os.path.abspath(a.exefs), variant):
        return False, 'the game files, hook sites or the release tools changed'
    # The exe hash is recorded for diagnostics only: stage 5 brands and verifies weavecore.exe after this script returns, so a
    # hash recorded here would wrongly report every branded build as stale.
    return True, 'weavecore.exe matches the prepared game files and this release'


def verify_prepared(exefs):
    """The launcher already checked the dump and applied its patches; here the prepared ExeFS only has to be complete."""
    missing = [n for n in EMBLEMWAVE_MODULES if not os.path.isfile(os.path.join(exefs, n))]
    if missing:
        raise Fail('The prepared game files folder %s is missing %s. Choose the game folder again and press Build the game.'
                   % (exefs, ', '.join(missing)))
    with open(os.path.join(exefs, 'main'), 'rb') as f:
        if f.read(4) != b'NSO0':
            raise Fail('The prepared game files folder %s has a main that is not a decrypted NSO. Press Build the game again so '
                       'the launcher prepares it from your dump.' % exefs)
    return exefs


def emblemweave_build(a):
    """EmblemWeave player build: lift the prepared ExeFS, compile it with the managed Zig and link it against the
    prebuilt runtime library. No Visual Studio, Windows SDK, CMake or Ninja is involved. Objects and lifted sources
    stay in --work, so a stopped build resumes and a later build compiles only what changed."""
    global SITES, PLAIN, ZIG
    out = os.path.abspath(a.out)
    work = os.path.abspath(a.work)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    os.makedirs(work, exist_ok=True)
    if a.sites:
        SITES = os.path.abspath(a.sites)
    PLAIN = os.path.abspath(a.plain) if a.plain else ''
    if a.zig:
        ZIG = os.path.abspath(a.zig)
    if not os.path.isfile(ZIG):
        raise Fail('The Zig compiler for the game code is missing (%s). Run EmblemWeave.exe --fetch-tools, or press Repair on '
                   'Overview, then press Build the game again.' % ZIG)
    if not os.path.isfile(os.path.join(SDK, 'weavecore.lib')):
        raise Fail('The prebuilt game runtime is missing (%s). Extract the release zip again so engine\\weavecore\\tools\\build '
                   'is restored.' % os.path.join(SDK, 'weavecore.lib'))
    variant, why = pick_variant(a.cpu)
    if not variant:
        raise Fail(why)
    t0 = time.time()
    times = {}
    try:
        exefs = verify_prepared(os.path.abspath(a.exefs))
        progress('verify', 1, 1, 'Prepared game files checked')
        stamp = emblemweave_stamp(exefs, variant)
        # The lifted sources depend only on the lifter, the hook sites and the prepared ExeFS; the objects also depend
        # on the runtime, the compiler flags and the modules. Keep the (slow) lift when only the latter changed.
        lift_stamp = {'lifter': tree_hash(RECOMP, LIFTER), 'sites': sites_hash(), 'plain': plain_hash(),
                      'exefs': stamp['exefs'], 'modules': stamp['tools']['modules']}
        state_p = os.path.join(work, 'state.json')
        state = read_json(state_p)
        if not isinstance(state, dict):
            state = {}
        if state.get('lift') != lift_stamp:
            for d in ('lift', 'obj'):
                shutil.rmtree(os.path.join(work, d), ignore_errors=True)
            state = {'lift': lift_stamp, 'build': stamp}
            write_json(state_p, state)
        elif state.get('build') != stamp:
            shutil.rmtree(os.path.join(work, 'obj'), ignore_errors=True)
            state['build'] = stamp
            write_json(state_p, state)
        times['verify'] = round(time.time() - t0, 1)
        cancel_file = os.path.join(work, 'cancel')
        if os.path.exists(cancel_file):          # a stale pause file must not stop the next attempt
            os.remove(cancel_file)
        runner = Runner(cancel_file)
        env = dict(os.environ)
        env['ZIG_GLOBAL_CACHE_DIR'] = os.path.join(work, 'zig-cache')
        env['ZIG_LOCAL_CACHE_DIR'] = os.path.join(work, 'zig-cache')
        gen, obj = os.path.join(work, 'lift'), os.path.join(work, 'obj')
        t = time.time()
        lift(runner, exefs, gen, a.jobs)
        times['lift'] = round(time.time() - t, 1)
        t = time.time()
        compile_all(runner, gen, obj, a.jobs, env, variant)
        times['compile'] = round(time.time() - t, 1)
        t = time.time()
        link(runner, obj, out, env, variant, dst=out)
        times['link'] = round(time.time() - t, 1)
        done = {'format': FORMAT, 'mode': 'emblemweave', 'stamp': stamp, 'exe_sha256': sha256(out), 'seconds': times,
                'finished': time.strftime('%Y-%m-%d %H:%M:%S')}
        write_json(os.path.join(work, 'done.json'), done)
        progress('finish', 1, 1, 'weavecore.exe is ready (%d s)' % (time.time() - t0))
        return 0
    except Cancelled:
        say('canceled', 'Build paused. Press Build the game again to continue where it stopped.')
        return 2
    except Fail as e:
        say('error', str(e).replace('\n', '\\n'))
        return 1
    except Exception as e:            # an unexpected failure: say what it was, plainly
        say('error', '%s: %s' % (type(e).__name__, str(e).replace('\n', '\\n')))
        return 1


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--exefs')
    ap.add_argument('--game')
    ap.add_argument('--jobs', type=int, default=max(1, (os.cpu_count() or 2) - 1))
    ap.add_argument('--keep', action='store_true', help='keep the generated sources and objects')
    ap.add_argument('--check', action='store_true', help='only say whether the build record matches these tools')
    ap.add_argument('--cpu', default='auto', help='the build for the processor: v3, fma, compat or auto (CPU_VARIANTS)')
    ap.add_argument('--emblemweave', action='store_true', help='EmblemWeave layout: prepared ExeFS in --exefs, output in --out, build folder in --work')
    ap.add_argument('--sites')
    ap.add_argument('--plain', help='ranges of mod-patched bytes in main (hex `lo hi` per line, module offsets)')
    ap.add_argument('--out')
    ap.add_argument('--work')
    ap.add_argument('--zig')
    ap.add_argument('--lift-one', help=argparse.SUPPRESS)
    a = ap.parse_args()
    if a.lift_one:                       # child process: one lifter run (keeps the lifter's own pool out of this process)
        sys.path.insert(0, RECOMP)
        from nxrecomp.__main__ import main as nx_main
        return nx_main(json.loads(a.lift_one)) or 0
    if a.check and a.emblemweave:
        if not a.exefs or not a.work or not a.out:
            ap.error('--emblemweave --check needs --exefs, --work and --out')
        variant, why = pick_variant(a.cpu)
        try:
            current, reason = emblemweave_check(a, variant) if variant else (False, why)
        except (OSError, Fail) as e:
            current, reason = False, str(e)
        print(json.dumps({'current': current, 'reason': reason}), flush=True)
        return 0 if current else 3
    if a.check:
        if not a.game:
            ap.error('--check needs --game')
        variant, why = pick_variant(a.cpu)
        try:
            current, reason = check(os.path.abspath(a.game), variant) if variant else (False, why)
        except OSError as e:                 # a tool file that cannot be read: Set up then runs and names it
            current, reason = False, 'cannot read the build tools: %s' % e
        print(json.dumps({'current': current, 'reason': reason}), flush=True)
        return 0 if current else 3
    if a.emblemweave:
        if not a.exefs or not a.out or not a.work:
            ap.error('--emblemweave needs --exefs, --out and --work')
        return emblemweave_build(a)
    if not a.exefs or not a.game:
        ap.error('--exefs and --game are required')
    if not WINDOWS:
        try:
            os.nice(10)                  # the BELOW_NORMAL of the Windows build: the lifter and the compilers inherit it
        except OSError:
            pass
    game = os.path.abspath(a.game)
    build = os.path.join(game, 'build')
    os.makedirs(build, exist_ok=True)
    cancel_file = os.path.join(build, 'cancel')
    if os.path.exists(cancel_file):
        os.remove(cancel_file)
    t0 = time.time()
    times = {}
    try:
        # zig reads the compiler's Makefile-style .d files back and chokes on a ':' in a path ("illegal char ... expected_colon"),
        # which fails the link only after the whole compile. Only a Windows drive letter ('C:') may have one.
        if ':' in os.path.splitdrive(game)[1]:
            raise Fail('The game folder path contains a ":" (%s), which the bundled compiler cannot handle. '
                       'Rename the folder so it has no ":" and run Set up again.' % game)
        if not os.path.isfile(ZIG):
            raise Fail('The bundled compiler is missing (%s). Extract the release zip again.' % ZIG)
        variant, why = pick_variant(a.cpu)
        if not variant:
            raise Fail(why)
        if variant == 'compat':
            progress('verify', 0, 1, 'Building the compatible version of the game (for processors without FMA3)')
        elif variant == 'v3':
            progress('verify', 0, 1, 'Building the v3 version of the game (AVX2 + BMI2 + FMA3)')
        want = verify(a.exefs)
        plain = os.path.join(game, 'exefs')
        write_exefs(a.exefs, plain)
        stamp = {'format': FORMAT, 'main_build_id': want['main_build_id'], 'sha256': want['sha256'], 'tools': tool_stamp(variant)}
        state_p = os.path.join(build, 'state.json')
        # another dump or another release (or no readable state): start over. Removing lift/ drops the modules' .lifted
        # markers too, so a changed lifter or main.sites lifts everything again, not only recompiles
        if read_json(state_p) != stamp:
            for d in ('lift', 'obj'):
                shutil.rmtree(os.path.join(build, d), ignore_errors=True)
            write_json(state_p, stamp)
        times['verify'] = round(time.time() - t0, 1)
        runner = Runner(cancel_file)
        env = dict(os.environ)
        env['ZIG_GLOBAL_CACHE_DIR'] = os.path.join(build, 'zig-cache')
        env['ZIG_LOCAL_CACHE_DIR'] = os.path.join(build, 'zig-cache')
        gen, obj = os.path.join(build, 'lift'), os.path.join(build, 'obj')
        t = time.time()
        lift(runner, plain, gen, a.jobs)
        times['lift'] = round(time.time() - t, 1)
        t = time.time()
        compile_all(runner, gen, obj, a.jobs, env, variant)
        times['compile'] = round(time.time() - t, 1)
        t = time.time()
        exe = link(runner, obj, game, env, variant)
        times['link'] = round(time.time() - t, 1)
        if not a.keep:
            progress('finish', 0, 1, 'Removing the build files')
            for d in ('lift', 'obj', 'zig-cache'):
                shutil.rmtree(os.path.join(build, d), ignore_errors=True)
        done = dict(stamp, exe_sha256=sha256(exe), seconds=times, finished=time.strftime('%Y-%m-%d %H:%M:%S'))
        write_json(os.path.join(build, 'done.json'), done)
        progress('finish', 1, 1, 'weavecore.exe is ready (%d s)' % (time.time() - t0))
        return 0
    except Cancelled:
        say('canceled', 'Build paused. Set up again continues where it stopped.')
        return 2
    except Fail as e:
        say('error', str(e).replace('\n', '\\n'))
        return 1
    except Exception as e:            # an unexpected failure: say what it was, plainly
        say('error', '%s: %s' % (type(e).__name__, str(e).replace('\n', '\\n')))
        return 1


if __name__ == '__main__':
    sys.exit(main())
