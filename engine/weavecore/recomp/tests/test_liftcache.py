# SPDX-License-Identifier: GPL-3.0-or-later
"""The lift cache: verified reuse, corruption safety, and keys that change exactly when the lift would.

The end-to-end guarantee (a cached lift writes the same sources as a clean lift) is checked with `diff -r` against
`--no-lift-cache`; these tests pin the parts that decide it: what a key covers, and that a damaged entry is never used.
"""
import multiprocessing
import pathlib
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from nxrecomp import liftcache  # noqa: E402
from nxrecomp.config import GameConfig  # noqa: E402
from nxrecomp.image import Image  # noqa: E402
from nxrecomp.program import Env  # noqa: E402


def tiny_env(words=(0xd65f03c0, 0xd65f03c0, 0xd65f03c0, 0xd65f03c0), base=0x1000):
    """A four-instruction module with one function, enough for a witness."""
    mem = struct.pack('<%dI' % len(words), *words)
    img = Image('tiny', base, mem, (0, len(mem)))
    env = Env(img, GameConfig())
    env.ends = {base: base + len(mem)}
    env.starts = [base]
    return env


class CacheStorageTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name) / 'cache'
        self.cache = liftcache.LiftCache(str(self.root), log=lambda *_: None)

    def tearDown(self):
        self.dir.cleanup()

    def test_round_trip(self):
        self.cache.put('shard', 'a' * 64, b'text')
        self.assertEqual(self.cache.get('shard', 'a' * 64), b'text')
        self.assertEqual(self.cache.hits, 1)
        self.assertEqual(self.cache.misses, 0)

    def test_miss_counts(self):
        self.assertIsNone(self.cache.get('shard', 'b' * 64))
        self.assertEqual(self.cache.misses, 1)

    def test_a_truncated_entry_is_dropped_not_used(self):
        key = 'c' * 64
        self.cache.put('shard', key, b'complete text')
        path = pathlib.Path(self.cache.path('shard', key))
        path.write_bytes(path.read_bytes()[:-4])          # a lift killed mid-write
        self.assertIsNone(self.cache.get('shard', key))
        self.assertFalse(path.exists())
        self.assertEqual(self.cache.corrupt, 1)
        self.assertEqual(self.cache.hits, 0)

    def test_a_foreign_file_is_dropped(self):
        key = 'd' * 64
        path = pathlib.Path(self.cache.path('shard', key))
        path.write_bytes(b'not a lift cache entry\n')
        self.assertIsNone(self.cache.get('shard', key))
        self.assertFalse(path.exists())

    def test_disabled_cache_neither_reads_nor_writes(self):
        off = liftcache.LiftCache(str(self.root), enabled=False)
        off.put('shard', 'e' * 64, b'text')
        self.assertIsNone(off.get('shard', 'e' * 64))
        self.assertFalse((self.root / ('shard-' + 'e' * 64 + '.bin')).exists())

    def test_prune_keeps_the_most_recent(self):
        for i in range(10):
            self.cache.put('shard', ('%064x' % i), b'x')
        self.assertEqual(self.cache.prune(keep=4), 6)
        left = [p.name for p in self.root.glob('*.bin')]
        self.assertEqual(len(left), 4)


class PayloadTest(unittest.TestCase):
    def test_discovery_round_trip(self):
        ends = {0x1000: 0x1010, 0x1010: 0x1020}
        blob = liftcache.encode_discovery(ends, 42, 1)
        self.assertEqual(liftcache.decode_discovery(blob), (ends, 42, 1))

    def test_an_incomplete_discovery_entry_is_refused(self):
        blob = liftcache.encode_discovery({0x1000: 0x1010, 0x1010: 0x1020}, 8, 0)
        with self.assertRaises(ValueError):
            liftcache.decode_discovery(blob.rsplit(b'\n', 2)[0] + b'\n')

    def test_shard_round_trip(self):
        blob = liftcache.encode_shard('void f_1(Ctx *c) {}', [(0x1001, 0x1000)], 7,
                                      [(0x1000, True, False)], [0x2000])
        text, resume, insns, notes, mismatch, locals_meta = liftcache.decode_shard(blob)
        self.assertEqual(text, 'void f_1(Ctx *c) {}')
        self.assertEqual(resume, [(0x1001, 0x1000)])
        self.assertEqual(insns, 7)
        self.assertEqual(notes, [(0x1000, True, False)])
        self.assertEqual(mismatch, [0x2000])
        self.assertIsNone(locals_meta)

    def test_shard_round_trip_keeps_locals_metadata(self):
        meta = {'mode': 'exact', 'effective': 'exact', 'entries': [[0x1000, 'skipped', 'helper f(c)']],
                'rewritten': 0, 'skipped': 1, 'fallback': 1, 'reasons': {'helper f(c)': 1}}
        blob = liftcache.encode_shard('void f_1(Ctx *c) {}', [], 1, [], [], meta)
        text, resume, insns, notes, mismatch, locals_meta = liftcache.decode_shard(blob)
        self.assertEqual(locals_meta, meta)


class KeyTest(unittest.TestCase):
    def test_discovery_key_follows_patches_and_midhooks_only(self):
        env = tiny_env()
        base = liftcache.discovery_key('g', 'img', 'lift', env)
        env.sites['entryhook'].add(0x1000)               # a function hook does not change which functions exist
        env.sites['inline'].add(0x1004)
        self.assertEqual(liftcache.discovery_key('g', 'img', 'lift', env), base)
        env.sites['midhook'].add(0x1008)                 # a midhook makes its address a function of its own
        self.assertNotEqual(liftcache.discovery_key('g', 'img', 'lift', env), base)
        env = tiny_env()
        env.patches[0x1004] = 0x1f2003d5                 # a patched word can add or remove a branch target
        self.assertNotEqual(liftcache.discovery_key('g', 'img', 'lift', env), base)

    def witness(self, env):
        # SiteIndex is a snapshot of the env's sets, taken once per lift after the sites are loaded.
        return liftcache.entry_witness(env, 0x1000, 0x1010, liftcache.SiteIndex(env))

    def test_entry_witness_is_local(self):
        env = tiny_env()
        before = self.witness(env)
        self.assertEqual(before, self.witness(tiny_env()))
        env.sites['entryhook'].add(0x2000)               # outside this function
        self.assertEqual(self.witness(env), before)
        env.sites['entryhook'].add(0x1004)               # inside it
        self.assertNotEqual(self.witness(env), before)

    def test_entry_witness_covers_bytes_and_extent(self):
        before = self.witness(tiny_env())
        changed = tiny_env(words=(0xd65f03c0, 0xd65f03c0, 0xd503201f, 0xd65f03c0))
        self.assertNotEqual(self.witness(changed), before)
        env = tiny_env()
        self.assertNotEqual(liftcache.entry_witness(env, 0x1000, 0x100c, liftcache.SiteIndex(env)), before)

    def test_entry_witness_covers_pads_jump_tables_and_hot_rank(self):
        before = self.witness(tiny_env())
        env = tiny_env()
        env.pads = [0x1008]
        self.assertNotEqual(self.witness(env), before)
        env = tiny_env()
        env.jt = {0x1004: [0x1000, 0x1008]}
        self.assertNotEqual(self.witness(env), before)
        env = tiny_env()
        env.hot_rank = {0x1000: 3}
        self.assertNotEqual(self.witness(env), before)

    def test_entry_witness_covers_plain_and_nonabi(self):
        before = self.witness(tiny_env())
        env = tiny_env()
        env.plain = [(0x1004, 0x1008)]                   # a mod patched a word inside this function
        self.assertNotEqual(self.witness(env), before)
        env = tiny_env()
        env.nonabi = frozenset({0x1000})                 # the entry is entered by a plain branch, not a call
        self.assertNotEqual(self.witness(env), before)
        env = tiny_env()
        env.nonabi = frozenset({0x2000})                 # another entry does not change this one's witness
        self.assertEqual(self.witness(env), before)

    def test_shard_key_follows_its_entries_and_copies(self):
        glob, entries = 'glob', [0x1000, 0x1010]
        witnesses = ['a' * 64, 'b' * 64]
        base = liftcache.shard_key(glob, entries, witnesses, [])
        self.assertEqual(liftcache.shard_key(glob, entries, witnesses, []), base)
        self.assertNotEqual(liftcache.shard_key(glob, entries, ['c' * 64, 'b' * 64], []), base)
        self.assertNotEqual(liftcache.shard_key('other', entries, witnesses, []), base)
        self.assertNotEqual(liftcache.shard_key(glob, entries, witnesses, [(0x1000, 0x9000, 'd' * 64)]), base)


def two_func_env(words=(0xd65f03c0,) * 8):
    """Two four-instruction functions at 0x1000 and 0x1010: the smallest module with two shards."""
    env = tiny_env(words)
    env.ends = {0x1000: 0x1010, 0x1010: 0x1020}
    env.starts = [0x1000, 0x1010]
    return env


class InvalidationMatrixTest(unittest.TestCase):
    """Which layer a change must invalidate, and which entries must stay reusable (docs/LIFT_CACHING.md).

    Each case names the real input it stands for: a hook line, a mod's site file, a game configuration value, a patch, the
    lifter itself.  A wrong answer here is stale translated code, so every expectation is stated and not just compared.
    """

    spec = {'name': 'tiny', 'kind': 'raw', 'base': 0x1000}

    def layers(self, env, lifter='L0', image='I0'):
        """(global, discovery, shard0, shard1) for the two-shard module."""
        glob = liftcache.global_fingerprint(env, dict(self.spec), lifter, image)
        disc = liftcache.discovery_key(glob, image, lifter, env)
        idx = liftcache.SiteIndex(env)
        wit = {a: liftcache.entry_witness(env, a, env.ends[a], idx) for a in (0x1000, 0x1010)}
        return (glob, disc,
                liftcache.shard_key(glob, [0x1000], [wit[0x1000]], []),
                liftcache.shard_key(glob, [0x1010], [wit[0x1010]], []))

    def test_no_change_reuses_everything(self):
        self.assertEqual(self.layers(two_func_env()), self.layers(two_func_env()))

    def test_reg_locals_mode_and_checkpoint_invalidate_every_layer(self):
        base = self.layers(two_func_env())
        exact = two_func_env()
        exact.reg_locals = exact.locals_mode = 'exact'
        layers = self.layers(exact)
        for i, layer in enumerate(layers):
            self.assertNotEqual(layer, base[i])          # off and exact text must never share a key
        self.assertEqual(layers, self.layers(exact))
        exact.reg_locals = exact.locals_mode = 'off'
        self.assertEqual(self.layers(exact), base)
        ckpt = two_func_env()
        ckpt.cfg.checkpoint = True
        self.assertNotEqual(self.layers(ckpt)[0], base[0])

    def test_an_entryhook_added_invalidates_only_its_shard(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.sites['entryhook'].add(0x1014)
        glob, disc, shard0, shard1 = self.layers(env)
        self.assertEqual((glob, disc), base[:2])          # entry hooks do not create functions: the scan is reusable
        self.assertEqual(shard0, base[2])                 # the other shard is untouched
        self.assertNotEqual(shard1, base[3])

    def test_an_entryhook_removed_restores_the_original_key(self):
        env = two_func_env()
        env.sites['entryhook'].add(0x1014)
        self.assertNotEqual(self.layers(env), self.layers(two_func_env()))
        env.sites['entryhook'].discard(0x1014)            # the mod's hook is removed again
        self.assertEqual(self.layers(env), self.layers(two_func_env()))

    def test_an_entryhook_moved_moves_the_invalidation(self):
        base = self.layers(two_func_env())
        moved = two_func_env()
        moved.sites['entryhook'].add(0x1014)              # shard 1
        to_shard1 = self.layers(moved)
        moved.sites['entryhook'].discard(0x1014)
        moved.sites['entryhook'].add(0x1004)              # the same hook, moved into shard 0
        to_shard0 = self.layers(moved)
        self.assertNotEqual(to_shard0[2], base[2])       # shard 0 must be lifted again
        self.assertEqual(to_shard0[3], base[3])          # shard 1 is reusable again
        self.assertNotEqual(to_shard1[3], to_shard0[3])

    def test_a_midhook_added_invalidates_discovery(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.sites['midhook'].add(0x1014)
        glob, disc, shard0, shard1 = self.layers(env)
        self.assertNotEqual(disc, base[1])                # a midhook makes its address an entry of its own
        # The module fingerprint is unchanged: a midhook adds a function, it does not change the configuration the text
        # of every function is generated under.  The new entry changes the shard's entry list, which its key covers.
        self.assertEqual(glob, base[0])
        self.assertEqual(shard0, base[2])
        self.assertNotEqual(shard1, base[3])

    def test_a_midhook_removed_restores_discovery(self):
        env = two_func_env()
        env.sites['midhook'].add(0x1014)
        self.assertNotEqual(self.layers(env)[1], self.layers(two_func_env())[1])
        env.sites['midhook'].discard(0x1014)
        self.assertEqual(self.layers(env), self.layers(two_func_env()))

    def test_several_hooks_at_once_invalidate_each_shard_alone(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.sites['entryhook'].update((0x1004, 0x1008, 0x1014))
        env.sites['inline'].add(0x1018)
        glob, disc, shard0, shard1 = self.layers(env)
        self.assertEqual((glob, disc), base[:2])
        self.assertNotEqual(shard0, base[2])
        self.assertNotEqual(shard1, base[3])

    def test_a_changed_source_module_invalidates_every_layer(self):
        same = self.layers(two_func_env(), image='I1')
        other = self.layers(two_func_env(), image='I2')
        self.assertNotEqual(same[0], other[0])
        self.assertNotEqual(same[1], other[1])

    def test_a_changed_lifter_invalidates_every_layer(self):
        self.assertNotEqual(self.layers(two_func_env(), lifter='L1'), self.layers(two_func_env(), lifter='L2'))

    def test_the_lifter_digest_follows_the_package_sources(self):
        with tempfile.TemporaryDirectory() as d:
            pkg = pathlib.Path(d)
            (pkg / 'a.py').write_text('x = 1\n')
            (pkg / 'b.py').write_text('y = 2\n')
            before = liftcache.lifter_digest(str(pkg))
            self.assertEqual(before, liftcache.lifter_digest(str(pkg)))
            (pkg / 'b.py').write_text('y = 3\n')
            self.assertNotEqual(liftcache.lifter_digest(str(pkg)), before)
            (pkg / 'c.py').write_text('# a new module\n')
            self.assertNotEqual(liftcache.lifter_digest(str(pkg)), before)

    def test_game_configuration_values_invalidate_every_shard(self):
        base = self.layers(two_func_env())
        for change in ('optnone_insns', 'extra_entries', 'inline_replace'):
            env = two_func_env()
            if change == 'optnone_insns':
                env.cfg.optnone_insns = getattr(env.cfg, 'optnone_insns', 0) + 1
            elif change == 'extra_entries':
                env.cfg.extra_entries = {'main': [0x2000]}
            else:
                env.cfg.inline_replace = {0x2000: ('memcpy', (0x2000,))}
            glob, disc, shard0, shard1 = self.layers(env)
            self.assertNotEqual((glob, disc), base[:2], change)
            self.assertNotEqual((shard0, shard1), base[2:], change)

    def test_overrides_and_inline_edges_invalidate_every_shard(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.overrides[0x2000] = 'memcpy'
        self.assertNotEqual(self.layers(env)[:2], base[:2])
        env = two_func_env()
        env.inline_edges[0x1000] = [0x9000]
        self.assertNotEqual(self.layers(env)[:2], base[:2])

    def test_a_patch_invalidates_discovery_and_its_own_shard(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.patches[0x1014] = 0xd503201f                 # nop over shard 1's second instruction
        glob, disc, shard0, shard1 = self.layers(env)
        self.assertNotEqual((glob, disc), base[:2])      # a patched word can add or remove a branch target
        self.assertEqual(shard0, base[2])
        self.assertNotEqual(shard1, base[3])

    def test_an_inline_callee_change_invalidates_its_callers_shard(self):
        """GameConfig.inline_edges copies a callee into the caller's text, so the caller's key follows the callee."""
        glob, _disc, _s0, _s1 = self.layers(two_func_env())
        one = liftcache.shard_key(glob, [0x1000], ['a' * 64], [(0x1000, 0x9000, 'c' * 64)])
        two = liftcache.shard_key(glob, [0x1000], ['a' * 64], [(0x1000, 0x9000, 'd' * 64)])
        self.assertNotEqual(one, two)

    def test_a_shard_dependency_change_invalidates_the_shard(self):
        """The fall-through marker: whether a function's end is itself a listed entry is part of its text."""
        before = liftcache.entry_witness(two_func_env(), 0x1000, 0x1010, liftcache.SiteIndex(two_func_env()))
        env = two_func_env()
        del env.ends[0x1010]                              # the end is no longer the next listed entry
        env.ends[0x1000] = 0x1020
        after = liftcache.entry_witness(env, 0x1000, 0x1020, liftcache.SiteIndex(env))
        self.assertNotEqual(after, before)
        # and a moved function extent alone changes it too
        self.assertNotEqual(liftcache.entry_witness(two_func_env(), 0x1000, 0x1014, liftcache.SiteIndex(two_func_env())), before)

    def test_a_catch_entry_and_a_hot_rank_are_part_of_the_shard(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.catchers.add(0x1010)
        self.assertNotEqual(self.layers(env)[3], base[3])
        env = two_func_env()
        env.hot_rank[0x1010] = 2
        self.assertNotEqual(self.layers(env)[3], base[3])

    def test_a_jump_table_and_a_pad_are_part_of_the_shard(self):
        base = self.layers(two_func_env())
        env = two_func_env()
        env.jt[0x1014] = [0x1000, 0x1010]
        self.assertNotEqual(self.layers(env)[3], base[3])
        env = two_func_env()
        env.pads = [0x1018]
        self.assertNotEqual(self.layers(env)[3], base[3])


def _put_many(args):
    root, key, body, times = args
    cache = liftcache.LiftCache(root, log=lambda *_: None)
    for i in range(times):
        cache.put('shard', key, body + b'%d' % i)
        cache.get('shard', key)
    return cache.write_failures


def _read_many(args):
    root, key, reads = args
    cache = liftcache.LiftCache(root, log=lambda *_: None)
    seen = set()
    for _ in range(reads):
        body = cache.get('shard', key)
        if body is not None:
            seen.add(body)
    return sorted(seen)


def _prune_while_writing(args):
    root, keep = args
    cache = liftcache.LiftCache(root, log=lambda *_: None)
    removed = 0
    for i in range(40):
        cache.put('shard', '%064x' % i, b'x' * 32)
        removed += cache.prune(keep=keep)
    return removed


class CorruptionTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name) / 'cache'
        self.cache = liftcache.LiftCache(str(self.root), log=lambda *_: None)
        self.key = 'f' * 64
        self.cache.put('shard', self.key, b'the exact lifted text')
        self.path = pathlib.Path(self.cache.path('shard', self.key))

    def tearDown(self):
        self.dir.cleanup()

    def header_lines(self, payload):
        magic = liftcache.MAGIC
        return magic, payload

    def test_a_valid_entry_survives(self):
        self.assertEqual(self.cache.get('shard', self.key), b'the exact lifted text')

    def test_a_flipped_body_byte_is_rejected_and_deleted(self):
        data = bytearray(self.path.read_bytes())
        data[-1] ^= 0xFF
        self.path.write_bytes(data)
        self.assertIsNone(self.cache.get('shard', self.key))
        self.assertFalse(self.path.exists())
        self.assertEqual(self.cache.corrupt, 1)

    def test_a_wrong_recorded_length_is_rejected(self):
        magic, rest = liftcache.MAGIC, self.path.read_bytes()[len(liftcache.MAGIC):]
        digest, length = rest.split(b'\n', 1)[0].split()
        body = rest.split(b'\n', 1)[1]
        self.path.write_bytes(magic + digest + b' %d\n' % (int(length) + 7) + body)
        self.assertIsNone(self.cache.get('shard', self.key))
        self.assertFalse(self.path.exists())

    def test_a_wrong_magic_is_rejected(self):
        self.path.write_bytes(b'#nxrecomp-lift-cache 99\n' + self.path.read_bytes()[len(liftcache.MAGIC):])
        self.assertIsNone(self.cache.get('shard', self.key))
        self.assertFalse(self.path.exists())

    def test_a_header_without_a_digest_is_rejected(self):
        self.path.write_bytes(liftcache.MAGIC + b'garbage\n')
        self.assertIsNone(self.cache.get('shard', self.key))

    def test_an_empty_file_is_rejected(self):
        self.path.write_bytes(b'')
        self.assertIsNone(self.cache.get('shard', self.key))
        self.assertFalse(self.path.exists())

    def test_a_directory_in_an_entrys_place_does_not_crash_the_lift(self):
        self.path.unlink()
        self.path.mkdir()                     # cannot be deleted by the recovery path
        self.assertIsNone(self.cache.get('shard', self.key))
        self.assertEqual(self.cache.misses, 1)

    def test_a_rejected_entry_is_recomputed_and_stored_again(self):
        self.path.write_bytes(b'foreign\n')
        self.assertIsNone(self.cache.get('shard', self.key))
        self.cache.put('shard', self.key, b'a fresh translation')
        self.assertEqual(self.cache.get('shard', self.key), b'a fresh translation')


class RobustnessTest(unittest.TestCase):
    def test_a_cache_root_that_cannot_be_created_disables_the_cache(self):
        with tempfile.TemporaryDirectory() as d:
            blocker = pathlib.Path(d) / 'not-a-dir'
            blocker.write_text('a file where the cache directory should be')
            cache = liftcache.LiftCache(str(blocker), log=lambda *_: None)   # must not raise
            self.assertFalse(cache.enabled)
            self.assertIsNone(cache.get('shard', 'a' * 64))
            cache.put('shard', 'a' * 64, b'text')          # no write, no error
            self.assertEqual(cache.prune(), 0)

    def test_a_lost_directory_only_costs_a_recomputation(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d) / 'cache'
            cache = liftcache.LiftCache(str(root), log=lambda *_: None)
            cache.put('shard', 'b' * 64, b'text')
            for p in root.iterdir():
                p.unlink()
            root.rmdir()
            cache.put('shard', 'c' * 64, b'text')          # the directory is gone: report, do not raise
            self.assertEqual(cache.write_failures, 1)
            self.assertIsNone(cache.get('shard', 'c' * 64))

    def test_pruning_never_deletes_anything_but_cache_entries(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            cache = liftcache.LiftCache(str(root), log=lambda *_: None)
            a_file = root / 'shader_order.txt'             # a user file that happens to live here
            a_file.write_text('keep me\n')
            nested = root / 'sub'
            nested.mkdir()
            (nested / 'keep.bin').write_text('not at the top level\n')
            for i in range(12):
                cache.put('shard', '%064x' % i, b'x')
            cache.prune(keep=3)
            self.assertTrue(a_file.exists())
            self.assertTrue((nested / 'keep.bin').exists())
            self.assertEqual(len(list(root.glob('*.bin'))), 3)

    def test_pruning_is_idempotent_and_keeps_the_newest(self):
        with tempfile.TemporaryDirectory() as d:
            cache = liftcache.LiftCache(d, log=lambda *_: None)
            for i in range(6):
                cache.put('shard', '%064x' % i, b'x')
                pathlib.Path(cache.path('shard', '%064x' % i)).touch()
            self.assertEqual(cache.prune(keep=2), 4)
            self.assertEqual(cache.prune(keep=2), 0)
            left = sorted(p.name for p in pathlib.Path(d).glob('*.bin'))
            self.assertEqual(left, sorted(['shard-%s.bin' % ('%064x' % 4), 'shard-%s.bin' % ('%064x' % 5)]))

    def test_the_disabled_cache_does_no_io_at_all(self):
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d) / 'cache'
            cache = liftcache.LiftCache(str(root), enabled=False, log=lambda *_: None)
            self.assertFalse(root.exists())
            cache.put('shard', 'd' * 64, b'text')
            self.assertFalse(root.exists())
            self.assertIsNone(cache.get('shard', 'd' * 64))
            self.assertEqual((cache.hits, cache.misses, cache.write_failures), (0, 0, 0))


class ConcurrencyTest(unittest.TestCase):
    """Several lift processes share one cache directory: they must not corrupt it or lose a valid entry."""

    def test_four_processes_populating_one_key_leave_a_valid_entry(self):
        with tempfile.TemporaryDirectory() as d:
            key = 'e' * 64
            body = b'identical translation ' * 64
            workers = [(d, key, body, 8)] * 4
            with multiprocessing.get_context('spawn').Pool(4) as pool:
                failures = pool.map(_put_many, workers)
            self.assertEqual(sum(failures), 0)
            cache = liftcache.LiftCache(d, log=lambda *_: None)
            stored = cache.get('shard', key)
            self.assertIsNotNone(stored)
            self.assertTrue(stored.startswith(body))
            self.assertEqual(cache.corrupt, 0)

    def test_a_reader_never_sees_a_half_written_entry(self):
        with tempfile.TemporaryDirectory() as d:
            key = '1' * 64
            cache = liftcache.LiftCache(d, log=lambda *_: None)
            cache.put('shard', key, b'v0')
            with multiprocessing.get_context('spawn').Pool(3) as pool:
                writer = pool.apply_async(_put_many, [(d, key, b'payload', 60)])
                reads = pool.map(_read_many, [(d, key, 60)] * 2)
                writer.get()
            for seen in reads:
                for body in seen:                 # every body a reader returned is a complete, written value
                    self.assertTrue(body.startswith(b'payload') or body == b'v0', body)
            self.assertEqual(cache.corrupt, 0)

    def test_pruning_while_another_process_writes_keeps_valid_entries(self):
        with tempfile.TemporaryDirectory() as d:
            with multiprocessing.get_context('spawn').Pool(2) as pool:
                pool.map(_prune_while_writing, [(d, 5), (d, 5)])
            cache = liftcache.LiftCache(d, log=lambda *_: None)
            left = list(pathlib.Path(d).glob('*.bin'))
            self.assertLessEqual(len(left), 12)
            for p in left:
                self.assertIsNotNone(cache.get('shard', p.stem.split('-', 1)[1]), p.name)
            self.assertEqual(cache.corrupt, 0)


if __name__ == '__main__':
    unittest.main()
