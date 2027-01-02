# SPDX-License-Identifier: GPL-3.0-or-later
"""--plain (mod-patched byte ranges) and the non-ABI sibling entries of opt.temps_local.

A function that holds bytes a mod patched is lifted without the flags and tregs optimizations: hand-written code need not keep the
guest ABI (flags live across a call or a return; a value carried in x9..x17 through a call or a plain branch). Run with

    python -m unittest discover -s recomp/tests -v
"""
import os
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from nxrecomp import __main__ as cli  # noqa: E402
from nxrecomp import opt  # noqa: E402
from nxrecomp.config import GameConfig  # noqa: E402
from nxrecomp.image import Image  # noqa: E402
from nxrecomp.program import Env, lift_function  # noqa: E402


class PlainRangesTest(unittest.TestCase):
    def test_holds_plain_covers_patched_bytes_only(self):
        env = Env(Image('tiny', 0x1000, b'\0' * 0x40, (0, 0x40)), GameConfig())
        env.plain = [(0x1010, 0x1014), (0x1020, 0x1024)]
        self.assertTrue(env.holds_plain(0x1000, 0x1014))      # function ends inside the first range
        self.assertTrue(env.holds_plain(0x1010, 0x1018))
        self.assertTrue(env.holds_plain(0x1020, 0x1024))
        self.assertFalse(env.holds_plain(0x1000, 0x1010))     # ends exactly where the range starts
        self.assertFalse(env.holds_plain(0x1014, 0x1020))     # in the gap between ranges
        self.assertFalse(env.holds_plain(0x1024, 0x1040))

    def test_load_plain_reads_hex_ranges_and_comments(self):
        with tempfile.NamedTemporaryFile('w', encoding='utf-8', suffix='.plain', delete=False) as f:
            f.write('# patched bytes\n1a45200 1a45204\n100 104 # header range\n')
            path = f.name
        try:
            self.assertEqual(cli.load_plain(path), [(0x100, 0x104), (0x1a45200, 0x1a45204)])
        finally:
            os.unlink(path)


def lifted(body, entry=0x1000):
    head = 'void f_%x(Ctx *__restrict NX_NOESC c) {' % entry
    return '\n'.join([head, '  c->fn = 0x%xULL;' % entry] + body + ['}'])


class PlainLiftTest(unittest.TestCase):
    def test_flags_are_kept_at_a_return_when_the_flags_optimization_is_off(self):
        # sub w9, w0, #1 / b.eq target: the flags must survive into the context at the return
        text = lifted(['  c->x[9] = (uint64_t)(subs32(c, (uint32_t)c->x[0], (uint32_t)1ULL, 1));',
                       '  if (cond(c, 8)) goto L_1008;',
                       '  return;',
                       'L_1008: return;'])
        kept, _ = opt.optimize(text, flags_abi=False, xregs=False, vregs=False, vstore=False, fuse=False)
        self.assertIn('c->Z = ', kept)                         # the flags reach the context at the return
        dropped, _ = opt.optimize(text, flags_abi=True, xregs=False, vregs=False, vstore=False, fuse=False)
        self.assertNotIn('c->Z = ', dropped)                   # the ABI path still drops them (dead on return)

    def test_fuse_is_off_for_a_modded_function(self):
        text = lifted(['  c->x[9] = (uint64_t)(subs32(c, (uint32_t)c->x[0], (uint32_t)1ULL, 1));',
                       '  if (cond(c, 8)) goto L_1008;',
                       '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                       'L_1008: return;'])
        _new, info = opt.optimize(text, flags_abi=False, xregs=False, vregs=False, vstore=False, fuse=False)
        self.assertEqual(info['fused'], 0)

    def test_lift_function_leaves_the_flags_of_a_modded_function_in_the_context(self):
        import struct
        # adds w0, w0, #1 ; b.eq +4 ; ret ; ret
        words = (0x31000400, 0x54000020, 0xd65f03c0, 0xd65f03c0)
        mem = struct.pack('<4I', *words)
        img = Image('tiny', 0x1000, mem, (0, len(mem)))
        seen = []
        for plain in ([], [(0x1000, 0x1004)]):
            env = Env(img, GameConfig())
            env.opt = frozenset({'flags', 'vstore'})
            env.ends = {0x1000: 0x1010}
            env.starts = [0x1000]
            env.plain = plain
            text, _n, bad, _pads = lift_function(env, 0x1000)
            self.assertFalse(bad)
            seen.append(text)
        self.assertNotIn('c->N = gf.N;', seen[0], 'the ABI path drops flags that are dead at a return')
        self.assertIn('c->N = gf.N;', seen[1], 'a mod-patched function keeps the flags live at its return')

PIECE, PIECE2, REAL = 0x7100a7807c, 0x7100a77ee0, 0x7100000100
TREG_SRC = '\n'.join([
    'void f_7100a77eec(Ctx *__restrict NX_NOESC c) {',
    '  c->fn = 0x7100a77eecULL;',
    '  c->x[10] = c->x[27] + 1ULL;',
    '  c->x[12] = (uint32_t)(~(0x1ULL));',
    '  c->x[30] = 0x7100a77f00ULL; {  f_%x(c);  }' % PIECE,       # a BL to it: an ordinary call
    '  f_%x(c);' % REAL,
    '  if (cond(&gf, 0)) { { c->N = gf.N; f_%x(c); gf.N = c->N; gf.k = NXF_RAW; } {  return; } }' % PIECE2,
    '  if (c->x[10] == 0) { {  f_%x(c);  } {  return; } }' % PIECE,
    '  c->x[12] = c->x[11];',
    '  f_%x(c); return;' % REAL,                                   # a tail call of a real function
    '  f_%x(c); return;' % PIECE,
    '}'])
SYNC = 'c->x[10] = gx10; c->x[11] = gx11; c->x[12] = gx12; f_'
BACK = 'gx10 = c->x[10]; gx11 = c->x[11]; gx12 = c->x[12]; }'


class NonAbiTest(unittest.TestCase):
    def test_a_branch_to_a_piece_syncs_the_temporaries(self):
        plain, n = opt.temps_local(TREG_SRC)
        self.assertEqual(n, 3)
        self.assertNotIn(SYNC, plain)
        lines = opt.temps_local(TREG_SRC, frozenset({PIECE, PIECE2}))[0].split('\n')
        self.assertEqual(lines[2], '  uint64_t gx10 = c->x[10], gx11 = c->x[11], gx12 = c->x[12];')
        for k in (5, 6, 10):        # the BL, the real call and the real tail call stay as they were
            self.assertNotIn(SYNC, lines[k])
        for k in (7, 8, 11):        # the three branches to pieces store before and load after
            self.assertIn(SYNC, lines[k])
            self.assertIn(BACK, lines[k])


if __name__ == '__main__':
    unittest.main()
