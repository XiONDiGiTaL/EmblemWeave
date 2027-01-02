# SPDX-License-Identifier: GPL-3.0-or-later
"""A1 Phase 1: the opt-in exact X-register and NZCV locals pass.

The exact pass keeps named guest X registers (`gxN`) and NZCV (`NxFlags gf`) in C++ locals and makes Ctx exact at
every escape. These tests cover its contract, the static verifier, mode resolution and program.py fallback rules.
Run with `python -m unittest discover -s recomp/tests -v`.
"""
import pathlib
import struct
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from nxrecomp import locals as L  # noqa: E402
from nxrecomp import opt  # noqa: E402
from nxrecomp.config import GameConfig, effective_reg_locals, resolve_locals, resolve_reg_locals  # noqa: E402
from nxrecomp.image import Image  # noqa: E402
from nxrecomp.program import Env, lift_function  # noqa: E402


def lifted(body, entry=0x1000, two=False):
    head = 'void %s_%x(Ctx *__restrict NX_NOESC c%s) {' % ('u' if two else 'f', entry, ', uint64_t rp' if two else '')
    return '\n'.join([head, '  c->fn = 0x%xULL;' % entry] + body + ['}'])


class ExactPassTest(unittest.TestCase):
    def opt(self, text):
        out, info = L.optimize(text)
        self.assertNotIn('skipped', info, info)
        self.assertEqual(L.verify(out), [], out)
        return out, info

    def test_lazy_loads_and_full_store_at_return(self):
        out, info = self.opt(lifted([
            '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            '  c->x[1] = (uint64_t)(c->x[1] + 2ULL);',
            '  return;']))
        self.assertEqual(out.count('gx0 = c->x[0];'), 1)
        self.assertEqual(out.count('gx1 = c->x[1];'), 1)
        self.assertIn('c->x[0] = gx0; c->x[1] = gx1;', out)
        self.assertIn('c->N = gf.N; c->Z = gf.Z; c->C = gf.C; c->V = gf.V;', out)
        self.assertEqual(info['escapes'], 1)
        self.assertTrue(info['flags'])

    def test_partial_dirty_set_stores_only_what_changed(self):
        out, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            '  c->x[9] = (uint64_t)(c->x[9] + (c->x[1] & 1ULL));',
            '  return;']))
        self.assertIn('gx1 = c->x[1];', out)
        self.assertIn('c->x[0] = gx0; c->x[9] = gx9;', out)
        self.assertNotIn('c->x[1] = gx1;', out)

    def test_call_escape_syncs_everything_and_reloads_lazily(self):
        out, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            '  f_2000(c);',
            '  c->x[0] = (uint64_t)(c->x[0] + 2ULL);',
            '  return;']))
        before_call = out.index('f_2000(c);')
        self.assertLess(out.index('c->x[0] = gx0;'), before_call)
        self.assertIn('gf.N = c->N; gf.Z = c->Z; gf.C = c->C; gf.V = c->V; gf.k = NXF_RAW;', out[before_call:])
        self.assertEqual(out.count('gx0 = c->x[0];'), 2, 'the local reloads after a call changes every register')

    def test_join_preserves_dirty_only_where_valid_on_every_path(self):
        out, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            '  if (c->x[0] == 0) goto L_100c;',
            '  c->x[1] = (uint64_t)(c->x[1] + 1ULL);',
            'L_100c: return;']))
        self.assertIn('c->x[1] = gx1;', out, 'the path that has gx1 dirty stores it before the join')
        self.assertIn('c->x[0] = gx0;', out)
        self.assertNotIn('c->x[1] = gx1; c->', out.split('L_100c:')[1], 'the join does not carry an invalid local')

    def test_loop_header_reloads_and_back_edge_stores_dirty_local(self):
        out, _ = self.opt(lifted([
            'L_1000: c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            '  if (c->x[0] != 0) goto L_1000;',
            '  return;']))
        self.assertIn('L_1000: gx0 = c->x[0];', out)
        self.assertIn('if (gx0 != 0) { c->x[0] = gx0; goto L_1000; }', out)

    def test_flags_use_packed_helpers_and_are_stored_on_every_return(self):
        out, _ = self.opt(lifted([
            '  (void)(adds64(c, c->x[0], c->x[1], 0));',
            '  if (cond(c, 1)) goto L_1010;',
            '  c->x[2] = (uint64_t)(2);',
            '  return;',
            'L_1010: return;']))
        self.assertIn('adds64(&gf, gx0, gx1, 0)', out)
        self.assertIn('if (cond(&gf, 1)) goto L_1010;', out)
        self.assertEqual(out.count('c->N = gf.N; c->Z = gf.Z; c->C = gf.C; c->V = gf.V; return;'), 2)

    def test_tier2_flags_and_conditional_tail(self):
        out, _ = self.opt(lifted([
            '  (void)(nx::adds32(c, (uint32_t)c->x[0], (uint32_t)1ULL, 1));',
            '  if (c->Z) goto L_1008;',
            '  c->x[1] = (uint64_t)(0);',
            'L_1008: return;']))
        self.assertIn('nx::adds32(&gf,', out)
        self.assertIn('if (gf.Z)', out)
        tail, _ = self.opt(lifted([
            '  c->x[1] = (uint64_t)(c->x[1] + 1ULL);',
            '  if (c->x[1] == 0) { c->x[2] = (uint64_t)(c->x[2] + 2ULL); f_2000(c); return; }',
            '  c->x[1] = (uint64_t)(0);',
            '  return;']))
        self.assertIn('c->x[2] = gx2;', tail)
        self.assertIn('f_2000(c); return;', tail)
        self.assertNotIn('gf.N = c->N', tail, 'a tail call returns the callee exact Ctx without a post-call reload')
        self.assertEqual(tail.count('return;'), 2)
        direct, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(1);',
            '  { f_2000(c); return; }']))
        self.assertIn('f_2000(c); return;', direct)
        self.assertNotIn('gf.N = c->N', direct)
        self.assertEqual(L.verify(direct), [])
        indirect, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(1);',
            '  { call_indirect(c, c->x[0]); return; }']))
        self.assertIn('call_indirect(c, gx0); return;', indirect)
        self.assertNotIn('gf.N = c->N', indirect)
        self.assertEqual(L.verify(indirect), [])
        host, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(1);',
            '  { host_import(c, NX_IMPORT_ID(1, 2)); return; }']))
        self.assertIn('host_import(c, NX_IMPORT_ID(1, 2)); return;', host)
        self.assertNotIn('gf.N = c->N', host)
        self.assertEqual(L.verify(host), [])

    def test_tail_call_indirect_svc_and_sysreg_escapes(self):
        out, _ = self.opt(lifted([
            '  c->x[30] = 0x1004ULL;',
            '  { uint64_t t = c->x[8]; c->x[30] = 0x1008ULL; call_indirect(c, t); }',
            '  f_2000(c);',
            '  guest_svc(c, 0x21);',
            '  guest_msr(c, 0xda10, c->x[1]);',
            '  return;']))
        self.assertIn('call_indirect(c, t);', out)
        self.assertIn('guest_msr(c, 0xda10, gx1);', out)
        self.assertIn('gx30 = c->x[30];', out)
        self.assertGreaterEqual(out.count('gf.k = NXF_RAW;'), 4)
        mrs, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(guest_mrs(c, 0xdf01));',
            '  c->x[1] = (uint64_t)(c->x[0] + 1ULL);',
            '  return;']))
        self.assertIn('guest_mrs(c, 0xdf01)', mrs)
        self.assertIn('c->x[0] = gx0;', mrs)

    def test_hooks_sites_checkpoint_sites_and_catch_wrappers(self):
        site, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(1);',
            '  { nx_site_inline(c, 0x1004ULL); c->x[0] = (uint64_t)(2); }',
            '  { if (nx_site_midhook(c, 0x1008ULL)) return; c->x[0] = (uint64_t)(3); }',
            '  return;']))
        self.assertIn('nx_site_inline(c, 0x1004ULL);', site)
        self.assertIn('if (nx_site_midhook(c, 0x1008ULL)) return;', site)
        self.assertEqual(site.count('gx0 = c->x[0];'), 3, 'hook sites reload x0 after the callout')

        entry = lifted([
            '  c->x[1] = (uint64_t)(1);',
            '  return;']).replace(
            '  c->fn = 0x1000ULL;',
            '  c->fn = 0x1000ULL;\n  if (nx_hook_entry(c, 0x1000ULL)) return;', 1)
        hooked, _ = self.opt(entry)
        self.assertIn('if (nx_hook_entry(c, 0x1000ULL)) return;', hooked)

        ckpt, _ = self.opt(lifted([
            '  c->x[0] = (uint64_t)(1);',
            '  f_2000(c); if (nx_checkpoint_site(c, 0x1000ULL, 0x1008ULL)) return;',
            '  c->x[0] = (uint64_t)(2);',
            '  return;']))
        site_at = ckpt.index('nx_checkpoint_site')
        self.assertIn('c->x[0] = gx0;', ckpt[:site_at], 'the checkpoint poll sees an exact Ctx')
        self.assertIn('c->N = gf.N;', ckpt[:site_at])

        pad, _ = self.opt(lifted([
            '  if (rp) switch (rp) {',
            '  case 0x1008ULL: goto L_1008;',
            '  default: guest_trap("resume", rp); return; }',
            '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
            'L_1008: return;'], two=True))
        self.assertIn('if (rp) switch (rp) {', pad)
        self.assertIn('L_1008:', pad)

        # A catch function's f_ wrapper calls nx_catch_call or u_ with a full Ctx; the body is exact.
        env = tiny_env((0xd65f03c0,) * 4, cfg=GameConfig())
        env.reg_locals = env.locals_mode = 'exact'
        env.catchers = {0x1000}
        env.ends = {0x1000: 0x1010}
        env.starts = [0x1000]
        text, _, _, _ = lift_function(env, 0x1000)
        main, _sep, wrapper = text.partition('\nvoid f_1000(')
        self.assertIn('nx_catch_call(c, u_1000);', 'void f_1000(' + wrapper)
        self.assertIn('NxFlags gf', main)
        self.assertEqual(L.verify(main), [])

    def test_dispatch_switch_keeps_dirty_registers_across_cases(self):
        out, _ = self.opt(lifted([
            '  c->x[8] = (uint64_t)(c->x[8] + 1ULL);',
            '  switch (c->x[0]) { case 0x1008ULL: goto L_1008; default: call_indirect(c, c->x[0]); return; }',
            'L_1008: c->x[2] = (uint64_t)(c->x[2] + 1ULL);',
            '  return;']))
        self.assertIn('switch (gx0)', out)
        self.assertIn('c->x[2] = gx2; c->x[8] = gx8;', out)

    def test_vstore_and_vregisters_stay_in_ctx(self):
        out, _ = self.opt(lifted([
            '  c->v[3] = vzero(); c->v[3].d[0] = (uint64_t)(c->x[0]);',
            '  return;']))
        self.assertIn('c->v[3]', out)
        self.assertNotRegex(out, r'\bgv\d+')
        self.assertNotIn('V128 gv', out)

    def test_idempotence(self):
        src = lifted(['  c->x[0] = (uint64_t)(c->x[0] + 1ULL);', '  return;'])
        out, _ = self.opt(src)
        again, info = L.optimize(out)
        self.assertEqual(again, out)
        self.assertEqual(info.get('skipped'), 'already optimized')

    def test_skips_opaque_shapes(self):
        cases = {
            'old': lifted(['  c->x[0] = gx0;', '  return;']),
            'computed': lifted(['  c->x[idx] = (uint64_t)(1);', '  return;']),
            'unknown': lifted(['  helper(c, 0x1000ULL);', '  return;']),
            'shape': 'int not_a_lifted_function;',
        }
        for name, src in cases.items():
            with self.subTest(name=name):
                out, info = L.optimize(src)
                self.assertIn('skipped', info)
                self.assertEqual(out, src)

    def test_modes_off_aapcs_and_lean(self):
        src = lifted(['  c->x[0] = (uint64_t)(1);', '  return;'])
        out, info = L.optimize(src, mode='off')
        self.assertEqual(out, src)
        self.assertEqual(info['skipped'], 'reg_locals off')
        for mode in ('aapcs', 'lean'):
            out, info = L.optimize(src, mode=mode)
            self.assertNotIn('skipped', info)
            self.assertEqual(info['requested_mode'], mode)
            self.assertEqual(info['fallback'], 'exact')
            self.assertIn('NxFlags gf', out)
        with self.assertRaises(ValueError):
            L.optimize(src, mode='bogus')
        self.assertEqual(effective_reg_locals('off'), 'off')
        self.assertEqual(effective_reg_locals('aapcs'), 'exact')
        self.assertEqual(effective_reg_locals('lean'), 'exact')

    def test_strict_verifier_failure_raises(self):
        src = lifted(['  c->x[0] = (uint64_t)(1);', '  return;'])
        with mock.patch.object(L, 'verify', return_value=['injected failure']):
            with self.assertRaises(L.LocalsError):
                L.optimize(src)
            out, info = L.optimize(src, strict=False)
            self.assertNotIn('skipped', info)
            self.assertIn('NxFlags gf', out)

    def test_verifier_accepts_wrapped_tail_return_and_local_definition(self):
        # A tail-call node emitted as `{ { stores call flags } { flags return; } }` must stay terminal, and a plain
        # local assignment defines that local; both regressed on the switch/jump-table e2e cases.
        out, _ = self.opt(lifted([
            '  c->x[1] = (uint64_t)(c->x[1] + 1ULL);',
            '  if (c->x[1] == 0) goto L_100c;',
            '  c->x[0] = 0x1004ULL; f_2000(c); return;',
            'L_100c: c->x[0] = (uint64_t)(0ULL | c->x[1]);',
            '  c->x[30] = 0x1008ULL; f_2000(c);',
            '  return;']))
        self.assertIn('return; }', out)
        self.assertEqual(L.verify(out), [])

    def test_verifier_rejects_bad_output(self):
        good = lifted(['  c->x[0] = (uint64_t)(1);', '  return;'])
        out, _ = self.opt(good)
        # A missing store at an escape.
        bad = out.replace('c->x[0] = gx0; ', '')
        self.assertTrue(L.verify(bad))
        # A missing flags store at a return and a raw Ctx read in a condition.
        missing_flags = out.replace('c->N = gf.N; c->Z = gf.Z; c->C = gf.C; c->V = gf.V; return;', 'return;')
        self.assertTrue(any('does not store flags' in b for b in L.verify(missing_flags)))
        raw_ret = lifted(['  c->x[0] = (uint64_t)(1);', '  if (c->x[0] != 0) return;', '  return;'])
        raw_ret, _ = self.opt(raw_ret)
        raw_ret = raw_ret.replace('if (gx0 != 0)', 'if (c->x[0] != 0)')
        self.assertTrue(L.verify(raw_ret))
        # The old eager local form.
        self.assertTrue(L.verify('void f_1000(Ctx *c) {\n  uint64_t gx1 = c->x[1];\n  return;\n}'))


class ModeResolutionTest(unittest.TestCase):
    def test_resolution_order_cli_env_config_default(self):
        cfg = GameConfig()
        cfg.reg_locals = 'exact'
        self.assertEqual(resolve_reg_locals(cfg), 'exact')
        self.assertEqual(resolve_reg_locals(cfg, env='lean'), 'lean')
        self.assertEqual(resolve_reg_locals(cfg, cli='off', env='lean'), 'off')
        self.assertEqual(resolve_locals(cli='exact', env='lean'), 'exact')
        self.assertEqual(resolve_locals(env='lean'), 'lean')
        self.assertEqual(resolve_locals(), 'off')
        for bad in ('bogus', 'XREGS'):
            with self.assertRaises(ValueError):
                resolve_reg_locals(cfg, cli=bad)
            with self.assertRaises(ValueError):
                resolve_reg_locals(cfg, env=bad)

    def test_game_config_default_is_off(self):
        self.assertEqual(GameConfig.reg_locals, 'off')
        img = Image('tiny', 0x1000, b'\x00' * 16, (0, 16))
        env = Env(img, GameConfig())
        self.assertEqual(env.reg_locals, 'off')
        self.assertEqual(env.locals_mode, 'off')

    def test_checkpoint_module_forces_off(self):
        cfg = GameConfig()
        cfg.reg_locals = 'exact'
        cfg.checkpoint = True
        env = Env(Image('tiny', 0x1000, b'\x00' * 16, (0, 16)), cfg)
        self.assertEqual((env.reg_locals, env.locals_mode, env.locals_forced_off), ('off', 'off', 'checkpoint'))
        # lift_module's CLI/env override path must also record the forced-off reason (apply_locals_mode is shared).
        from nxrecomp.program import apply_locals_mode
        env = tiny_env(cfg=cfg)
        logs = []
        apply_locals_mode(env, cfg, 'exact', log=logs.append, name='tiny')
        self.assertEqual((env.reg_locals, env.locals_mode, env.locals_forced_off), ('off', 'off', 'checkpoint'))
        self.assertTrue(any('forced off because checkpoint=True' in line for line in logs))
        env = tiny_env(cfg=cfg)
        apply_locals_mode(env, cfg, 'off', log=logs.append, name='tiny')
        self.assertEqual((env.reg_locals, env.locals_mode, env.locals_forced_off), ('off', 'off', None))


def tiny_env(words=(0xd65f03c0,) * 4, cfg=None, base=0x1000):
    mem = struct.pack('<%dI' % len(words), *words)
    env = Env(Image('tiny', base, mem, (0, len(mem))), cfg or GameConfig())
    env.ends = {base: base + len(mem)}
    env.starts = [base]
    return env


class ProgramIntegrationTest(unittest.TestCase):
    def test_lift_function_exact_by_config(self):
        env = tiny_env(cfg=GameConfig())
        env.reg_locals = env.locals_mode = 'exact'
        text, _n, bad, _pads = lift_function(env, 0x1000)
        self.assertFalse(bad)
        self.assertIn('NxFlags gf', text)
        self.assertEqual(L.verify(text), [])
        self.assertEqual(env.locals_entries, [(0x1000, 'exact', None)])

    def test_lift_function_fallback_keeps_flags_and_vstore_without_old_modes(self):
        env = tiny_env(cfg=GameConfig())
        env.reg_locals = env.locals_mode = 'exact'
        env.opt = frozenset(('flags', 'vstore', 'xregs', 'vregs', 'tregs', 'fuse'))
        env.plain = [(0x1000, 0x1004)]
        text, _n, _bad, _pads = lift_function(env, 0x1000)
        self.assertEqual(env.locals_entries, [(0x1000, 'skipped', 'plain/mod-patched')])
        self.assertNotIn('gx0 = c->x[0];', text)
        self.assertNotRegex(text, r'\bgv\d+')
        self.assertNotIn('gx1 = c->x[1];', text)

    def test_lift_function_fallback_reasons(self):
        env = tiny_env()
        env.reg_locals = env.locals_mode = 'exact'
        env.nonabi = frozenset({0x1000})
        _text, _n, _bad, _pads = lift_function(env, 0x1000)
        self.assertEqual(env.locals_entries, [(0x1000, 'skipped', 'non-ABI entry')])
        env = tiny_env()
        env.reg_locals = env.locals_mode = 'exact'
        env.sites['entryhook'] = {0x1000}
        _text, _n, _bad, _pads = lift_function(env, 0x1000)
        self.assertEqual(env.locals_entries, [(0x1000, 'skipped', 'non-ABI entry')])
        env = tiny_env()
        env.reg_locals = env.locals_mode = 'exact'
        env.cfg.inline_replace = {0x1000: ('c->x[0] = 0;', (0xd65f03c0,))}
        text, _n, _bad, _pads = lift_function(env, 0x1000)
        self.assertIn('c->x[0] = 0;', text)
        self.assertEqual(env.locals_entries, [(0x1000, 'skipped', 'inline_replace')])

    def test_discovery_scan_skips_locals(self):
        env = tiny_env(cfg=GameConfig())
        env.reg_locals = env.locals_mode = 'exact'
        text, _n, _bad, _pads = lift_function(env, 0x1000, run_locals=False)
        self.assertNotIn('NxFlags gf', text)
        self.assertEqual(env.locals_entries, [])

    def test_resolve_mode_rejects_unknown_env(self):
        cfg = GameConfig()
        with mock.patch.dict('os.environ', {'NXRECOMP_LOCALS': 'bogus'}):
            with self.assertRaises(ValueError):
                Env(Image('tiny', 0x1000, b'\x00' * 16, (0, 16)), cfg)


if __name__ == '__main__':
    unittest.main()
