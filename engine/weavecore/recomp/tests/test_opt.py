# SPDX-License-Identifier: GPL-3.0-or-later
"""Regression tests of nxrecomp/opt.py: the control-flow graph it builds from one lifted function and the dataflow that
runs on it (issue #150: SDK lifting stopped inside the flag liveness).

The fixtures are the shapes nxrecomp/program.py emits, so a change to the lifter's output and a change to the optimizer
meet here. Everything is standard library only: run it with

    python -m unittest discover -s recomp/tests -v
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from nxrecomp import opt  # noqa: E402


def lifted(body, entry=0x1000, two=False):
    """One function as program.lift_function writes it (the fortunesweave config's opt = ('flags', 'vstore'))."""
    head = ('void %s_%x(Ctx *__restrict NX_NOESC c%s) {'
            % ('u' if two else 'f', entry, ', uint64_t rp' if two else ''))
    return '\n'.join([head, '  c->fn = 0x%xULL;' % entry] + body + ['}'])


def production(text):
    """The call program.lift_function makes for this game's configuration."""
    return opt.optimize(text, flags_abi=True, xregs=False, vregs=False, vstore=True)


class Cfg(unittest.TestCase):
    """Func.succ: one successor list per node, every target a node of the same function."""

    def graph(self, body, **kw):
        return opt.Func(lifted(body, **kw).split('\n'))

    def test_normal_function(self):
        f = self.graph(['  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                        '  c->x[1] = (uint64_t)(c->x[1] + 2ULL);',
                        '  return;'])
        self.assertEqual(f.succ, [[1], [2], []])

    def test_successors_are_node_indexes(self):
        f = self.graph(['  if (cond(c, 1)) goto L_2000;',
                        '  goto L_3000;',
                        'L_2000: return;',
                        'L_3000: return;'], entry=0x1000)
        self.assertEqual(len(f.succ), len(f.nodes))
        for succ in f.succ:
            self.assertIsInstance(succ, list)
            for t in succ:
                self.assertIsInstance(t, int)
                self.assertTrue(0 <= t < len(f.nodes))

    def test_multiple_successors(self):
        # a conditional branch keeps its fall-through and gains the target, in node order
        f = self.graph(['  if (cond(c, 1)) goto L_3000;',
                        '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                        'L_3000: return;'], entry=0x1000)
        self.assertEqual(f.succ[0], [1, 2])

    def test_conditional_branch_to_an_earlier_node(self):
        f = self.graph(['L_1000: if (cond(c, 4)) goto L_1000;',
                        '  return;'], entry=0x1000)
        self.assertEqual(f.succ[0], [0, 1])       # back edge plus fall-through

    def test_unconditional_branch(self):
        # goto is a terminator: the target only, no fall-through
        f = self.graph(['  goto L_2000;',
                        '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                        'L_2000: return;'], entry=0x1000)
        self.assertEqual(f.succ[0], [2])
        # the unreachable node after the goto still has its own edge out
        self.assertEqual(f.succ[1], [2])

    def test_dispatch_switch(self):
        # L_dispatch is a terminator whose successors are exactly the listed cases, and the whole switch is one node
        f = self.graph(['L_dispatch: switch (jt) {',
                        '  case 0x1008ULL: goto L_1008;',
                        '  case 0x100cULL: goto L_100c;',
                        '  default: if (jt == lr0) return; call_indirect(c, jt); return; }',
                        'L_1008: return;',
                        'L_100c: return;'], entry=0x1000)
        self.assertEqual(len(f.nodes), 3)
        self.assertEqual(f.succ, [[1, 2], [], []])   # no fall-through past the switch

    def test_resume_switch(self):
        # the rp switch is not a terminator: its cases and the code after it are all reachable
        f = self.graph(['  if (rp) switch (rp) {',
                        '  case 0x1008ULL: goto L_1008;',
                        '  default: guest_trap("resume", rp); return; }',
                        '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                        'L_1008: return;'], entry=0x1000, two=True)
        self.assertEqual(len(f.nodes), 3)
        self.assertEqual(f.succ[0], [1, 2])       # the case plus the fall-through
        self.assertEqual(f.succ[1], [2])
        self.assertEqual(f.succ[2], [])

    def test_unusual_termination(self):
        # a tail call, a trap and a hook return all end their node; the mid-function hook does not
        f = self.graph(['  f_1004(c); return;',
                        '  guest_trap("fell off the end of a function", 0x1008ULL); return;',
                        '  if (nx_site_midhook(c, 0x100cULL)) return;',
                        '  return;'], entry=0x1000)
        self.assertEqual(f.succ, [[], [], [3], []])

    def test_one_line_dispatch_switch(self):
        # the pass collapses every node onto one line, so its own dispatch output is a switch already closed on the
        # line that opens it. It must be one node, not an unterminated block (18 SDK functions were skipped for this).
        f = self.graph(['L_1000: c->x[8] = (uint64_t)(c->x[8] + 1ULL);',
                        'L_dispatch: switch (jt) { case 0x1000ULL: goto L_1000; '
                        'default: if (jt == lr0) return; call_indirect(c, jt); return; }'],
                       entry=0x1000)
        self.assertEqual(len(f.nodes), 2)
        self.assertEqual(f.succ[1], [0])
        self.assertTrue(f.nodes[1][2])            # still the one-block node

    def test_one_line_resume_switch(self):
        f = self.graph(['  if (rp) switch (rp) { case 0x1004ULL: goto L_1004; '
                        'default: guest_trap("resume", rp); return; }',
                        '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);',
                        'L_1004: return;'], entry=0x1000, two=True)
        self.assertEqual(len(f.nodes), 3)
        self.assertEqual(f.succ[0], [1, 2])

    def test_switch_case_with_a_braced_body(self):
        # a case whose body ends in '}' must not end the switch node early: counting braces keeps the block whole
        f = self.graph(['  if (rp) switch (rp) {',
                        '  case 0x1008ULL: { goto L_1008; }',
                        '  default: guest_trap("resume", rp); return; }',
                        'L_1008: return;'], entry=0x1000, two=True)
        self.assertEqual(len(f.nodes), 2)
        self.assertEqual(f.succ[0], [1])

    def test_unterminated_switch_is_skipped(self):
        # a block that genuinely never closes leaves the function as it was lifted
        text = lifted(['  if (rp) switch (rp) {', '  case 0x1008ULL: goto L_1008;'], two=True)
        self.assertEqual(production(text)[1], {'skipped': 'unterminated switch'})


class Dataflow(unittest.TestCase):
    """The flag liveness and register dataflow that run on the graph."""

    def liveness(self, body, **kw):
        return opt._flag_liveness(opt.Func(lifted(body, **kw).split('\n')))

    def test_converges_over_a_loop(self):
        # a back edge must not stop the fixed point from terminating; the writer kills the flags on the way in
        live_in, flag_entry, flag_after_call = self.liveness(
            ['L_1000: (void)(adds64(c, c->x[0], c->x[1], 0));',
             '  c->x[0] = (uint64_t)(c->x[0] - 1ULL);',
             '  if (cond(c, 1)) goto L_1000;',
             '  return;'], entry=0x1000)
        self.assertEqual(live_in, [False, True, True, False])
        self.assertFalse(flag_entry)
        self.assertFalse(flag_after_call)

    def test_flags_read_at_entry(self):
        live_in, flag_entry, _ = self.liveness(['  if (cond(c, 1)) goto L_1004;',
                                                '  return;',
                                                'L_1004: return;'], entry=0x1000)
        self.assertTrue(flag_entry)
        self.assertTrue(live_in[0])

    def test_flags_read_after_a_call(self):
        _, _, flag_after_call = self.liveness(['  f_2000(c);',
                                               '  if (cond(c, 2)) goto L_1008;',
                                               '  return;',
                                               'L_1008: return;'], entry=0x1000)
        self.assertTrue(flag_after_call)

    def test_written_flags_kill_the_liveness(self):
        # a writer before the read means the incoming flags are dead, so the entry needs no read-back
        live_in, flag_entry, _ = self.liveness(
            ['  (void)(adds64(c, c->x[0], c->x[1], 0));',
             '  if (cond(c, 1)) goto L_100c;',
             '  return;',
             'L_100c: return;'], entry=0x1000)
        self.assertEqual(live_in, [False, True, False, False])
        self.assertFalse(flag_entry)


class Conservatism(unittest.TestCase):
    """Functions the pass does not understand are returned exactly as lifted."""

    def test_unknown_helper(self):
        text = lifted(['  fi_2000(c);', '  return;'])
        self.assertEqual(production(text), (text, {'skipped': 'helper fi_2000(c)'}))

    def test_optnone(self):
        text = '\n'.join(['NX_OPTNONE void f_1000(Ctx *__restrict NX_NOESC c) {',
                          '  c->x[0] = (uint64_t)(c->x[0] + 1ULL);', '}'])
        self.assertEqual(production(text), (text, {'skipped': 'optnone'}))

    def test_unknown_line_shape(self):
        text = lifted(['  c->x[0] = (uint64_t)(c->x[0] + 1ULL);', 'plain statement;'])
        self.assertEqual(production(text)[1], {'skipped': 'line shape: plain statement;'})

    def test_already_optimised_text(self):
        # the pass's locals mean the text came out of the pass: a second run must leave it alone, not declare them again
        once, info = production(lifted(['  f_2000(c);',
                                        '  if (cond(c, 2)) goto L_100c;',
                                        '  return;',
                                        'L_100c: return;']))
        self.assertNotIn('skipped', info)
        self.assertEqual(once.count('NxFlags gf = {'), 1)
        self.assertEqual(production(once), (once, {'skipped': 'already optimized'}))

    def test_two_function_unit(self):
        # program.py appends the catch shim after the closing brace: not a single function, so left alone
        text = lifted(['  return;']) + '\nvoid f_1000(Ctx *__restrict NX_NOESC c) { u_1000(c, 0); }'
        self.assertEqual(production(text)[1], {'skipped': 'shape'})


class GeneratedCode(unittest.TestCase):
    """The optimized function keeps the guest behavior: every effect and every branch stays, on well-formed C++."""

    def test_structure_is_preserved(self):
        text = lifted(['  (void)(adds64(c, c->x[0], c->x[1], 0));',
                       '  if (cond(c, 1)) goto L_1010;',
                       '  c->x[2] = (uint64_t)(0x2ULL);',
                       '  f_2000(c);',
                       '  c->x[2] = (uint64_t)(c->x[2] + 1ULL);',
                       '  return;',
                       'L_1010: return;'], entry=0x1000)
        new, info = production(text)
        self.assertNotIn('skipped', info)
        self.assertEqual(new.count('{') - new.count('}'), 0)      # balanced
        self.assertEqual(new.count('goto '), 1)                    # the branch is still there
        self.assertIn('L_1010: ', new)                             # and its label
        self.assertEqual(new.count('f_2000(c);'), 1)               # the call survives
        self.assertEqual(new.count('return;'), 2)
        self.assertIn('NxFlags gf = {c->N, c->Z, c->C, c->V};', new)
        self.assertIn('adds64(&gf,', new)                           # flags went to the local
        self.assertIn('cond(&gf, 1)', new)
        # flags are dead across the call in this function, so they are not written back
        self.assertNotIn('c->N = gf.N;', new)

    def test_flags_read_back_when_live_after_a_call(self):
        # a call does not preserve the flags, so a read after one has to come from the context
        text = lifted(['  f_2000(c);',
                       '  if (cond(c, 2)) goto L_100c;',
                       '  return;',
                       'L_100c: return;'], entry=0x1000)
        new, info = production(text)
        self.assertTrue(info['flag_after_call'])
        self.assertTrue(info['safe_flags'])
        self.assertIn('gf.N = c->N; gf.Z = c->Z; gf.C = c->C; gf.V = c->V;', new)
        self.assertIn('cond(&gf, 2)', new)

    def test_dispatched_function_is_optimised(self):
        # the SDK shape from the report: a resume switch, a computed switch and a dispatch switch in one function
        text = lifted(['  if (rp) switch (rp) {',
                       '  case 0x1000ULL: goto L_1000;',
                       '  default: guest_trap("resume", rp); return; }',
                       'L_1000: (void)(adds32(c, (uint32_t)c->x[8], (uint32_t)9ULL, 1));',
                       '  if (cond(&gf, 8)) goto L_100c;',
                       '  switch (c->x[10]) { case 0x100cULL: goto L_100c; '
                       'default: { call_indirect(c, c->x[10]); } { return; } }',
                       'L_100c: return;',
                       'L_dispatch: switch (jt) { case 0x1000ULL: goto L_1000; '
                       'default: if (jt == lr0) return; call_indirect(c, jt); return; }'],
                      entry=0x1000, two=True)
        new, info = production(text)
        self.assertNotIn('skipped', info)
        self.assertEqual(new.count('{') - new.count('}'), 0)
        self.assertIn('L_dispatch: switch (jt) {', new)
        self.assertIn('L_1000: ', new)

    def test_unaffected_function_is_unchanged(self):
        # no flags, no registers in locals: only the local NxFlags is introduced
        text = lifted(['  c->x[0] = (uint64_t)(c->x[0] + 1ULL);', '  return;'])
        new, info = production(text)
        self.assertEqual(info['fused'], 0)
        self.assertIn('  NxFlags gf = {c->N, c->Z, c->C, c->V};\n', new)
        self.assertIn('  c->x[0] = (uint64_t)(c->x[0] + 1ULL);\n', new)
        self.assertTrue(new.startswith('void f_1000(Ctx *__restrict NX_NOESC c) {\n'))


class SdkFunctions(unittest.TestCase):
    """A minimized copy of the two shapes the SDK module is made of, end to end through optimize()."""

    def test_report_shape(self):
        text = lifted(['L_1000: {  uint64_t a = c->x[0] + 68ULL; c->x[8] = (uint64_t)(rd32(a));  }',
                       'L_1004: (void)(adds32(c, (uint32_t)c->x[8], ~(uint32_t)9ULL, 1));',
                       'L_1008: if (cond(c, 8)) goto L_1020;',
                       'L_100c: c->x[10] = (uint64_t)(0x1010ULL);',
                       'L_1010: switch (c->x[10]) { case 0x1010ULL: goto L_1010; '
                       'default: { call_indirect(c, c->x[10]); } { return; } }',
                       'L_1020: { { call_indirect(c, c->x[5]); } { return; } }'],
                      entry=0x1000)
        new, info = production(text)
        self.assertNotIn('skipped', info)
        self.assertEqual(new.count('{') - new.count('}'), 0)
        for label in ('L_1000', 'L_1004', 'L_1008', 'L_100c', 'L_1010', 'L_1020'):
            self.assertIn(label + ': ', new)
        self.assertEqual(new.count('call_indirect('), 2)

    def test_dispatch_last_statement(self):
        # the exact shape that made the pass skip SDK functions: the dispatch switch is the last node
        text = lifted(['L_1000: c->x[8] = (uint64_t)(c->x[8] + 1ULL);',
                       'L_dispatch: switch (jt) { case 0x1000ULL: goto L_1000; '
                       'default: if (jt == lr0) return; call_indirect(c, jt); return; }'],
                      entry=0x1000)
        new, info = production(text)
        self.assertNotIn('skipped', info)
        self.assertEqual(new.count('{') - new.count('}'), 0)
        self.assertIn('L_dispatch: switch (jt) {', new)


if __name__ == '__main__':
    unittest.main()
