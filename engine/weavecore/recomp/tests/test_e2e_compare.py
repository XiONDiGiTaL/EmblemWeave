# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic checks for the mode-aware e2e comparator in oracle/e2e/run_e2e.py."""
import importlib.util
import pathlib
import sys
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

_spec = importlib.util.spec_from_file_location('nx_run_e2e', ROOT / 'oracle' / 'e2e' / 'run_e2e.py')
e2e = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(e2e)


def synthetic_state():
    x = [i * 0x1111 for i in range(31)]
    v = ['%032x' % (0x100 + i) for i in range(32)]
    uc = {
        'x': list(x),
        'sp': 0x7fff0000,
        'v': list(v),
        'nzcv': 0xa,
        'mem': {'code': 'aa' * 32, 'data': 'bb' * 32},
    }
    regs = {'x%d' % i: '%x' % x[i] for i in range(31)}
    regs['sp'] = '7fff0000'
    for i in range(32):
        regs['v%d' % i] = v[i]
    regs['nzcv'] = 'a'
    mem = dict(uc['mem'])
    return uc, regs, mem


class CompareTest(unittest.TestCase):
    def test_identical_state_has_no_differences_in_every_mode(self):
        uc, regs, mem = synthetic_state()
        for mode in e2e.LOCALS_MODES:
            self.assertEqual(e2e.compare(uc, regs, mem, mode), [], mode)

    def test_exact_rejects_x_and_nzcv_differences_even_with_old_opt(self):
        uc, regs, mem = synthetic_state()
        with mock.patch.object(e2e, 'ABI_DEAD_X', {8, 9}), mock.patch.object(e2e, 'ABI_DEAD_NZCV', True):
            regs2 = dict(regs)
            regs2['x8'] = '%x' % (uc['x'][8] + 1)
            regs2['nzcv'] = '5'
            self.assertTrue(any('x8 ' in d for d in e2e.compare(uc, regs2, mem, 'exact')))
            self.assertTrue(any('nzcv ' in d for d in e2e.compare(uc, regs2, mem, 'exact')))
            # mode off keeps the historical allowances
            diffs = e2e.compare(uc, regs2, mem, 'off')
            self.assertFalse(any('x8 ' in d for d in diffs), diffs)
            self.assertFalse(any('nzcv ' in d for d in diffs), diffs)
            # aapcs/lean allow only NZCV after the top-level return; X must match
            for mode in ('aapcs', 'lean'):
                diffs = e2e.compare(uc, regs2, mem, mode)
                self.assertTrue(any('x8 ' in d for d in diffs), diffs)
                self.assertFalse(any('nzcv ' in d for d in diffs), diffs)

    def test_sp_v_and_memory_must_match_in_every_mode(self):
        uc, regs, mem = synthetic_state()
        for mode in e2e.LOCALS_MODES:
            r = dict(regs)
            r['sp'] = '%x' % (uc['sp'] + 16)
            self.assertTrue(any('sp ' in d for d in e2e.compare(uc, r, mem, mode)), mode)
            r = dict(regs)
            r['v5'] = '%032x' % 0x999
            self.assertTrue(any('v5 ' in d for d in e2e.compare(uc, r, mem, mode)), mode)
            m = dict(mem)
            m['data'] = 'cc' * 32
            self.assertTrue(any('memory region data' in d for d in e2e.compare(uc, regs, m, mode)), mode)

    def test_resolve_locals_precedence_and_rejection(self):
        self.assertEqual(e2e.resolve_locals(), 'off')
        self.assertEqual(e2e.resolve_locals(None, 'exact'), 'exact')
        self.assertEqual(e2e.resolve_locals('lean', 'exact'), 'lean')
        self.assertEqual(e2e.resolve_locals(cli_value=None, env='off'), 'off')
        with self.assertRaises(ValueError):
            e2e.resolve_locals(None, 'bogus')
        with self.assertRaises(ValueError):
            e2e.resolve_locals('bogus')
        with self.assertRaises(ValueError):
            e2e.compare(*synthetic_state(), 'bogus')

    def test_module_default_uses_locals_mode_global(self):
        uc, regs, mem = synthetic_state()
        regs2 = dict(regs)
        regs2['nzcv'] = '5'
        with mock.patch.object(e2e, 'LOCALS_MODE', 'exact'):
            self.assertTrue(any('nzcv ' in d for d in e2e.compare(uc, regs2, mem)))
        with mock.patch.object(e2e, 'LOCALS_MODE', 'lean'):
            self.assertFalse(any('nzcv ' in d for d in e2e.compare(uc, regs2, mem)))


if __name__ == '__main__':
    unittest.main()
