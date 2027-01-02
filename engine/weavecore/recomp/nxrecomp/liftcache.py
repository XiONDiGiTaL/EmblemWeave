# SPDX-License-Identifier: GPL-3.0-or-later
"""Content-addressed reuse of lift results inside the nxrecomp build.

A lift has two expensive halves: discovery (lifting every function once to find the branch targets that are not listed
functions, 76 s of the 155 s a `main` lift takes) and emission (lifting every function again to write the C++ shards).

Both are pure functions of inputs the lifter already has.  This module keys them so an unchanged half is not recomputed:

  discovery  keyed by the module bytes, the nxrecomp code digest, the game configuration, the instruction patches and the
             `midhook` addresses (the only site kind that creates function entries).  An entry hook, an inline callout or a
             `noinline` mark does not change which functions exist, so adding one reuses the whole discovery pass.
  shard      keyed by a witness of every function in the shard -- its bytes after patches, its extent, the site marks,
             landing pads, jump tables and hot-section rank inside it -- plus the module-wide configuration.  A hook on one
             function therefore rewrites only that function's shard; the other 152 are restored from the cache.

A cached result is the exact text a clean lift writes, so a cached lift and a clean lift produce identical sources.  Entries
are verified with SHA-256 and a length on read; a truncated, corrupted or unreadable entry is deleted and recomputed, never
trusted.  `--no-lift-cache` (or NXRECOMP_LIFT_CACHE=0) turns reuse off and keeps the full rebuild path.
"""
import bisect
import hashlib
import json
import os
import struct
import time

CACHE_VERSION = 1
MAGIC = ('#nxrecomp-lift-cache %d\n' % CACHE_VERSION).encode('ascii')
# Files kept per cache directory, least recently used first out.  main keeps 154 entries (discovery + 153 shards), so this
# holds about three generations of a module before pruning starts.
KEEP_ENTRIES = 500


def _digest(*parts):
    h = hashlib.sha256()
    for p in parts:
        if isinstance(p, str):
            p = p.encode('utf-8')
        h.update(struct.pack('<Q', len(p)))
        h.update(p)
    return h.hexdigest()


def file_digest(path):
    """SHA-256 of a file, streamed: the module bytes are the first input identity of every key."""
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(1 << 20), b''):
            h.update(block)
    return h.hexdigest()


_lifter_digest = None


def lifter_digest(package=None):
    """SHA-256 over every .py of the imported nxrecomp package, with its package-relative path (the lift banner's digest).

    A different lifter must never reuse text another version wrote, so this is part of every key.
    """
    global _lifter_digest
    if package is not None:
        return _package_digest(package)
    if _lifter_digest is None:
        import nxrecomp
        _lifter_digest = _package_digest(os.path.dirname(os.path.abspath(nxrecomp.__file__)))
    return _lifter_digest


def _package_digest(root):
    h = hashlib.sha256()
    paths = []
    for base, _dirs, files in os.walk(root):
        for name in files:
            if name.endswith('.py'):
                paths.append(os.path.join(base, name))
    for path in sorted(paths):
        h.update(os.path.relpath(path, root).replace(os.sep, '/').encode('utf-8'))
        h.update(b'\0')
        with open(path, 'rb') as f:      # not open(...).read(): a CPython refcount would close it, but the handle lives until then
            h.update(f.read())
        h.update(b'\0')
    return h.hexdigest()


class SiteIndex(object):
    """Sorted views of the env dictionaries a function witness reads, so each function costs bisections, not scans."""

    KINDS = ('inline', 'midhook', 'dynimm', 'entryhook', 'noinline', 'jtable')

    def __init__(self, env):
        self.kinds = {k: sorted(env.sites.get(k, ())) for k in self.KINDS}
        self.pads = list(env.pads)
        self.jt = sorted(env.jt)
        self.tailbr = sorted(env.tailbr)
        self.patches = sorted(env.patches)


def global_fingerprint(env, spec, lifter, image):
    """The module-wide inputs of the generated text: anything here changing invalidates every shard, correctly."""
    cfg = env.cfg
    replace = sorted((hex(k), body, tuple(hex(w) for w in words))
                     for k, (body, words) in cfg.inline_replace.items())
    return _digest(
        'nxrecomp-lift %d' % CACHE_VERSION,
        lifter,
        image,
        spec.get('name') or '',
        spec.get('kind') or '',
        hex(spec.get('base') or env.base),
        str(env.module_index),
        hex(env.text_lo),
        hex(env.text_hi),
        ','.join(sorted(env.opt)),
        str(getattr(env, 'reg_locals', getattr(cfg, 'reg_locals', 'off'))),
        str(getattr(env, 'locals_mode', 'off')),
        str(bool(getattr(cfg, 'checkpoint', False))),
        str(getattr(cfg, 'optnone_insns', 0)),
        repr(sorted(env.overrides.items())),
        repr(replace),
        repr(sorted((hex(k), [hex(c) for c in v]) for k, v in env.inline_edges.items())),
        repr(sorted((k, [hex(a) for a in v]) for k, v in getattr(cfg, 'extra_entries', {}).items())),
        (repr(sorted((hex(a), hex(b)) for a, b in env.nonabi)) if 'tregs' in env.opt else ''),
    )


def discovery_key(glob, image, lifter, env):
    """What changes which functions exist: the module, the lifter, the configuration, patched words, midhooks."""
    return _digest('discovery', glob, image, lifter,
                   repr(sorted((hex(a), hex(w)) for a, w in env.patches.items())),
                   repr(sorted(hex(a) for a in env.sites.get('midhook', ()))))


def entry_witness(env, entry, end, idx):
    """A digest of every input `program.lift_function` reads for one entry outside the module-wide fingerprint.

    The instruction words (after patches), the function extent, whether its end is a listed function, every site mark,
    landing pad, jump table and indirect tail branch inside it, the catch entry, and its hot-section rank.  Two entries with
    the same witness lift to the same text under the same global fingerprint.
    """
    img = env.img
    h = hashlib.sha256()
    h.update(b'E')
    h.update(struct.pack('<QQ', entry, end))
    i = bisect.bisect_left(idx.patches, entry)
    if i < len(idx.patches) and idx.patches[i] < end:
        for pc in range(entry, end, 4):
            h.update(struct.pack('<I', env.word(pc)))
    else:
        h.update(img.mem[entry - img.base:end - img.base])
    for kind in SiteIndex.KINDS:
        marks = idx.kinds[kind]
        j = bisect.bisect_left(marks, entry)
        while j < len(marks) and marks[j] < end:
            h.update(kind.encode('ascii'))
            h.update(struct.pack('<Q', marks[j]))
            j += 1
    j = bisect.bisect_left(idx.pads, entry)
    while j < len(idx.pads) and idx.pads[j] < end:
        h.update(b'P')
        h.update(struct.pack('<Q', idx.pads[j]))
        j += 1
    h.update(b'C' if entry in env.catchers else b'c')
    j = bisect.bisect_left(idx.jt, entry)
    while j < len(idx.jt) and idx.jt[j] < end:
        h.update(b'J')
        h.update(struct.pack('<Q', idx.jt[j]))
        h.update(repr(env.jt[idx.jt[j]]).encode('ascii'))
        j += 1
    j = bisect.bisect_left(idx.tailbr, entry)
    while j < len(idx.tailbr) and idx.tailbr[j] < end:
        h.update(b'T')
        h.update(struct.pack('<Q', idx.tailbr[j]))
        j += 1
    h.update(b'h%d' % env.hot_rank.get(entry, -1))
    h.update(b'L' if end in env.ends else b'-')
    h.update(b'p' if env.holds_plain(entry, end) else b'-')
    h.update(b'n' if entry in env.nonabi else b'-')
    return h.hexdigest()


def shard_key(glob, entries, witnesses, inline_copies):
    """A shard's text depends on its entries (in order) and on the inline copies its callers carry.

    `inline_copies` is [(caller, callee, callee witness)] for every GameConfig.inline_edges pair whose caller is in the shard:
    program._worker_text emits fi_<callee> beside the caller and rewrites its calls.
    """
    parts = [glob]
    for a, w in zip(entries, witnesses):
        parts.append(b'%x:%s' % (a, w.encode('ascii')))
    for a, c, w in inline_copies:
        parts.append(b'%x>%x:%s' % (a, c, w.encode('ascii')))
    return _digest(*parts)


def encode_discovery(ends, total, bad):
    """The discovery result: every function entry with its exact end, plus the instruction and untranslated counts."""
    lines = ['#stats %d %d %d' % (len(ends), total, bad)]
    lines += ['%x %x' % (a, ends[a]) for a in sorted(ends)]
    return ('\n'.join(lines) + '\n').encode('ascii')


def decode_discovery(blob):
    text = blob.decode('ascii')
    lines = text.splitlines()
    _, count, total, bad = lines[0].split()
    if int(count) != len(lines) - 1:
        raise ValueError('discovery entry is incomplete')
    ends = {}
    for line in lines[1:]:
        a, end = line.split()
        ends[int(a, 16)] = int(end, 16)
    return ends, int(total), int(bad)


def encode_shard(text, resume, insns, notes, mismatch, locals_meta=None):
    meta = json.dumps({'resume': resume, 'insns': insns, 'notes': notes, 'mismatch': mismatch,
                       'locals': locals_meta}, separators=(',', ':')).encode('utf-8')
    return struct.pack('<Q', len(meta)) + meta + text.encode('utf-8')


def decode_shard(blob):
    (size,) = struct.unpack_from('<Q', blob, 0)
    meta = json.loads(blob[8:8 + size].decode('utf-8'))
    text = blob[8 + size:].decode('utf-8')
    return (text, [tuple(r) for r in meta['resume']], meta['insns'],
            [(n[0], n[1], n[2]) for n in meta['notes']], meta['mismatch'], meta.get('locals'))


class LiftCache(object):
    """One directory of verified, content-addressed entries for one module's lift."""

    def __init__(self, root, enabled=True, log=print):
        self.root = root
        self.enabled = enabled and bool(root)
        self.log = log
        self.hits = 0
        self.misses = 0
        self.corrupt = 0
        self.write_failures = 0
        if self.enabled:
            # A cache is an optimization: a root that cannot be created (read-only tree, a file in the way, a full disk)
            # must cost the full lift, never the build.  Report it once and carry on without reuse.
            try:
                os.makedirs(root, exist_ok=True)
            except OSError as e:
                self.enabled = False
                self.log('lift cache: %s cannot be used (%s); lifting without reuse' % (root, e))

    def path(self, kind, key):
        return os.path.join(self.root, '%s-%s.bin' % (kind, key))

    def get(self, kind, key):
        if not self.enabled:
            return None
        path = self.path(kind, key)
        try:
            with open(path, 'rb') as f:
                if f.readline() != MAGIC:
                    raise ValueError('not a lift cache entry')
                digest, length = f.readline().split()
                body = f.read()
            if len(body) != int(length) or hashlib.sha256(body).hexdigest() != digest.decode('ascii'):
                raise ValueError('entry digest or length does not match')
        except FileNotFoundError:
            self.misses += 1
            return None
        except (OSError, ValueError) as e:
            # A half-written or edited entry is dropped, not used: the next lift recomputes it.
            self.corrupt += 1
            self.misses += 1
            self.log('lift cache: dropping %s (%s)' % (os.path.basename(path), e))
            try:
                os.remove(path)
            except OSError:
                pass
            return None
        try:
            os.utime(path, None)          # least-recently-used pruning reads mtime
        except OSError:
            pass
        self.hits += 1
        return body

    def put(self, kind, key, body):
        if not self.enabled:
            return
        path = self.path(kind, key)
        tmp = '%s.tmp%d' % (path, os.getpid())
        try:
            with open(tmp, 'wb') as f:
                f.write(MAGIC)
                f.write(('%s %d\n' % (hashlib.sha256(body).hexdigest(), len(body))).encode('ascii'))
                f.write(body)
            # On Windows a reader holding the destination open without FILE_SHARE_DELETE makes the replace fail, so two
            # builds populating the same key would drop a write for no reason.  Retry briefly: the loser's entry is
            # identical anyway, and a permanent failure still only costs the next lift a recomputation.
            for attempt in range(4):
                try:
                    os.replace(tmp, path)
                    break
                except PermissionError:
                    if attempt == 3:
                        raise
                    time.sleep(0.05 * (attempt + 1))
        except OSError as e:
            self.write_failures += 1
            self.log('lift cache: could not store %s (%s); the lift continues without it' % (os.path.basename(path), e))
            try:
                os.remove(tmp)
            except OSError:
                pass

    def prune(self, keep=KEEP_ENTRIES):
        """Drop the least recently used entries beyond `keep`.  A cache is disposable; correctness never depends on it."""
        if not self.enabled:
            return 0
        try:
            names = [n for n in os.listdir(self.root) if n.endswith('.bin')]
        except OSError:
            return 0
        if len(names) <= keep:
            return 0
        rows = []
        for n in names:
            p = os.path.join(self.root, n)
            try:
                rows.append((os.stat(p).st_mtime, p))
            except OSError:
                pass
        rows.sort()
        removed = 0
        for _, p in rows[:len(rows) - keep]:
            try:
                os.remove(p)
                removed += 1
            except OSError:
                pass
        return removed
