# SPDX-License-Identifier: GPL-3.0-or-later
"""The lift cache: verified reuse, corruption safety, and keys that change exactly when the lift would.

The end-to-end guarantee (a cached lift writes the same sources as a clean lift) is checked with `diff -r` against
`--no-lift-cache`; these tests pin the parts that decide it: what a key covers, and that a damaged entry is never used.
"""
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
        text, resume, insns, notes, mismatch = liftcache.decode_shard(blob)
        self.assertEqual(text, 'void f_1(Ctx *c) {}')
        self.assertEqual(resume, [(0x1001, 0x1000)])
        self.assertEqual(insns, 7)
        self.assertEqual(notes, [(0x1000, True, False)])
        self.assertEqual(mismatch, [0x2000])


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

    def test_shard_key_follows_its_entries_and_copies(self):
        glob, entries = 'glob', [0x1000, 0x1010]
        witnesses = ['a' * 64, 'b' * 64]
        base = liftcache.shard_key(glob, entries, witnesses, [])
        self.assertEqual(liftcache.shard_key(glob, entries, witnesses, []), base)
        self.assertNotEqual(liftcache.shard_key(glob, entries, ['c' * 64, 'b' * 64], []), base)
        self.assertNotEqual(liftcache.shard_key('other', entries, witnesses, []), base)
        self.assertNotEqual(liftcache.shard_key(glob, entries, witnesses, [(0x1000, 0x9000, 'd' * 64)]), base)


if __name__ == '__main__':
    unittest.main()
