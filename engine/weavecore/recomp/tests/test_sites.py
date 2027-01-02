# SPDX-License-Identifier: GPL-3.0-or-later
"""Site lines in lifted code: which hook call a declared site compiles to, and where it sits.

A midhook names a block the runtime's "original" can continue from, so the lifter starts a function there. When the
address is already a function entry there is no block to split and nothing is emitted before an instruction: the check
belongs at the start of that entry (#151, Firebird's Weave: 150 of its 5,439 sites are midhooks on entries).
"""
import pathlib
import struct
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from nxrecomp.config import GameConfig  # noqa: E402
from nxrecomp.image import Image  # noqa: E402
from nxrecomp.program import Env, lift_function  # noqa: E402


def tiny_env(words=(0xd65f03c0, 0xd65f03c0, 0xd65f03c0, 0xd65f03c0), base=0x1000):
    """A four-instruction module (four returns) with one function."""
    mem = struct.pack('<%dI' % len(words), *words)
    img = Image('tiny', base, mem, (0, len(mem)))
    env = Env(img, GameConfig())
    env.ends = {base: base + len(mem)}
    env.starts = [base]
    return env


def lifted(env, entry=0x1000):
    text, _instructions, bad, _pads = lift_function(env, entry)
    assert not bad, bad
    return text


class SiteLiftTest(unittest.TestCase):
    def test_a_midhook_on_an_entry_runs_at_the_start_of_the_function(self):
        env = tiny_env()
        env.sites['midhook'] = {0x1000}
        text = lifted(env)
        check = 'if (nx_site_midhook(c, 0x1000ULL)) return;'
        self.assertIn(check, text, text)
        self.assertEqual(text.count(check), 1, 'the check is emitted once, not also before the first instruction')
        self.assertLess(text.index('c->fn = 0x1000ULL;'), text.index(check), 'after the entry sets c->fn')
        self.assertLess(text.index(check), text.index('return;\n  return;'), 'before the first instruction runs')

    def test_a_midhook_on_an_entry_runs_again_when_a_loop_jumps_back_to_it(self):
        # subs x1, x1, #1 ; b.ne 0x1000 (the entry) ; ret ; ret: the loop back edge targets the entry label, so the
        # midhook check must sit inside that label before the entry instruction, not above it (a loop would skip it)
        env = tiny_env(words=(0xF1000421, 0x54FFFFE1, 0xd65f03c0, 0xd65f03c0))
        env.sites['midhook'] = {0x1000}
        text = lifted(env)
        self.assertIn('L_1000: { if (nx_site_midhook(c, 0x1000ULL)) return; c->x[1] =', text, text)
        self.assertEqual(text.count('nx_site_midhook(c, 0x1000ULL)'), 1, text)

    def test_a_midhook_inside_a_function_stays_before_its_instruction(self):
        env = tiny_env()
        env.sites['midhook'] = {0x1004}
        text = lifted(env)
        self.assertIn('if (nx_site_midhook(c, 0x1004ULL)) return;', text, text)
        self.assertNotIn('nx_site_midhook(c, 0x1000ULL)', text, 'the entry itself is not a site')

    def test_an_entryhook_still_uses_the_entry_hook(self):
        env = tiny_env()
        env.sites['entryhook'] = {0x1000}
        text = lifted(env)
        self.assertIn('if (nx_hook_entry(c, 0x1000ULL)) return;', text, text)
        self.assertNotIn('nx_site_midhook', text)

    def test_a_site_on_an_import_stub_runs_before_the_import(self):
        env = tiny_env()
        env.full = True
        env.plt_entry = lambda addr: (122, 0, 0)            # an import: no symbol inside this module
        env.plt_symbol = lambda addr: 'nvnWindowSetPresentInterval'
        env.module_index = 0
        env.sites['entryhook'] = {0x1000}
        env.sites['midhook'] = {0x1000}
        text = lifted(env)
        self.assertIn('nx_hook_entry(c, 0x1000ULL)', text, text)
        self.assertIn('nx_site_midhook(c, 0x1000ULL)', text, text)
        self.assertIn('host_import(', text, text)
        self.assertLess(text.index('nx_hook_entry'), text.index('host_import'), 'the stub runs its hooks first')

    def test_a_site_on_a_stub_that_forwards_inside_the_module_is_served(self):
        env = tiny_env()
        env.full = True
        env.plt_entry = lambda addr: (0, 1, 0x40)            # a symbol defined in this module: the stub forwards to it
        env.plt_symbol = lambda addr: ''
        env.module_index = 0
        env.sites['midhook'] = {0x1000}
        text = lifted(env)
        self.assertIn('if (nx_site_midhook(c, 0x1000ULL)) return; f_1040(c);', text, text)

    def test_an_entry_with_both_kinds_runs_the_entry_hook_first(self):
        env = tiny_env()
        env.sites['entryhook'] = {0x1000}
        env.sites['midhook'] = {0x1000}
        text = lifted(env)
        self.assertLess(text.index('nx_hook_entry'), text.index('nx_site_midhook'), text)


if __name__ == '__main__':
    unittest.main()
