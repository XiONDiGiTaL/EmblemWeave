# SPDX-License-Identifier: GPL-3.0-or-later
"""Exact X-register and NZCV locals pass (A1 Phase 1).

This pass is opt-in (`GameConfig.reg_locals = 'exact'`, `NXRECOMP_LOCALS=exact`, or `--locals exact`). It keeps
named guest X registers (`x0`..`x31`) and the four NZCV flags in C++ locals (`gxN`, `NxFlags gf`) and makes `Ctx`
exact at every escape. V registers stay in `Ctx`. Old eager modes (`xregs`, `vregs`, `tregs`, `fuse`) stay off.

The design and observer contract are in `recomp/docs/LOCALS.md`. A function the pass cannot parse or prove safe is
left for the caller's current `opt.py` fallback (`flags` and `vstore`); the verifier is strict on rewritten output:
it raises `LocalsError` rather than silently emitting a downgraded mode.
"""
import re

from . import opt
from .config import REG_LOCALS_MODES

FLAGS_STORE = 'c->N = gf.N; c->Z = gf.Z; c->C = gf.C; c->V = gf.V;'
FLAGS_LOAD = 'gf.N = c->N; gf.Z = c->Z; gf.C = c->C; gf.V = c->V; gf.k = NXF_RAW;'

_ASSIGN = r'\s*(?:(?:<<|>>|[-+*/%|&^])?=(?!=)|\+\+|--)'
_XTOK = {'xa': 'xan', 'xw': 'xwn', 'xr': 'xrn'}
_XREF = re.compile(r'c->x\[(\d+)\]')
_CTX_CALL = re.compile(r'(?<![\w:])((?:nx::)?[A-Za-z_]\w*(?:\s*<[^>]*>)?)\s*\(\s*c\s*[,)]')
_MRS_CALL = re.compile(r'guest_mrs\(\s*c\s*,\s*[^()]*\)')

TOK = re.compile(r'''
 (?P<mrs_assign>c->x\[(?P<mrsn>\d+)\]\s*=\s*(?P<mrsrhs>[^;{}]*?\bguest_mrs\s*\(\s*c\s*,\s*[^()]*\)[^;{}]*?;))
|(?P<xa>&c->x\[(?P<xan>\d+)\])
|(?P<xw>c->x\[(?P<xwn>\d+)\])(?=''' + _ASSIGN + r''')
|(?P<xr>c->x\[(?P<xrn>\d+)\])
|(?P<ffw>c->(?P<ffwn>[NZCV])\b)(?=''' + _ASSIGN + r''')
|(?P<ff>c->(?P<ffn>[NZCV])\b)
|(?P<fw>\b(?:nx::)?(?:adds64|adds32|subs64|subs32|logic64|logic32|set_nzcv|fcmp)\b(?:\s*<[^>]*>)?\s*\(\s*c\s*,)
|(?P<fr>\b(?:nx::)?cond\b\s*\(\s*c\s*,)
|(?P<fg>\b(?:nx::)?get_nzcv\b\s*\(\s*c\s*\))
|(?P<pure>\b(?:nx::)?(?:ldxr|stxr|ldxp|stxp|clrex)\b(?:\s*<[^>]*>)?\s*\(\s*c\b
         |\b(?:stx(?:8|16|32|64)|stxp(?:32|64)|ldxp128|v_tbl|v_ldn|v_stn)\b\s*\(\s*c\b)
|(?P<call>\b(?:f_[0-9a-f]+|h_\w+)\s*\(\s*c\s*\)\s*;|\bu_[0-9a-f]+\s*\(\s*c\s*,\s*[^;]*?\)\s*;|\bhost_import\s*\(\s*c\s*,\s*NX_IMPORT_ID\s*\(\s*\d+\s*,\s*\d+\s*\)\s*\)\s*;)
|(?P<ci>\bcall_indirect\s*\(\s*c\s*,\s*(?P<ciarg>[^;]*?)\)\s*;)
|(?P<svc>\bguest_svc\s*\(\s*c\s*,\s*[^;]*?\)\s*;)
|(?P<msr>\bguest_msr\s*\(\s*c\s*,\s*(?P<msrargs>[^;]*?)\)\s*;)
|(?P<mrs_void>\(void\)\s*\(\s*guest_mrs\s*\(\s*c\s*,\s*[^()]*\)\s*\)\s*;)
|(?P<site>\bnx_site_inline\s*\(\s*c\s*,\s*0x[0-9a-f]+ULL\s*\)\s*;)
|(?P<mid>\bif\s*\(\s*nx_site_midhook\s*\(\s*c\s*,\s*0x[0-9a-f]+ULL\s*\)\s*\)\s*return\s*;)
|(?P<ckpt>\bif\s*\(\s*(?:!rp\s*&&\s*)?nx_checkpoint_site\s*\(\s*c\s*,\s*0x[0-9a-f]+ULL\s*,\s*0x[0-9a-f]+ULL\s*\)\s*\)\s*return\s*;)
|(?P<hookchk>\bif\s*\(\s*nx_hook_entry\s*\(\s*c\s*,\s*0x[0-9a-f]+ULL\s*\)\s*\)\s*return\s*;)
|(?P<catch>\bnx_catch_call\s*\(\s*c\s*,\s*[^;]*?\)\s*;)
|(?P<trap>\b(?:guest_trap|guest_unimpl)\s*\([^;]*?\)\s*;)
|(?P<condret>\bif\s*\((?P<condcond>[^{};]*?)\)\s*return\s*;)
|(?P<goto>\bgoto\s+(?P<gl>L_\w+)\s*;)
|(?P<ret>\breturn\s*;)
''', re.X)

BOUNDARY = frozenset(('call', 'ci', 'svc', 'msr', 'mrs_assign', 'mrs_void', 'site', 'mid', 'ckpt', 'hookchk',
                      'catch', 'trap', 'condret', 'goto', 'ret'))
CALL_ESCAPES = frozenset(('call', 'ci', 'svc', 'msr', 'site', 'mid', 'ckpt', 'hookchk', 'catch', 'trap'))


class Skip(Exception):
    pass


class LocalsError(RuntimeError):
    """Strict verifier or pass failure: the lift must not silently ship a downgraded mode."""


def _stores(regs):
    return ' '.join('c->x[%d] = gx%d;' % (r, r) for r in sorted(regs))


def _loads(regs):
    return ' '.join('gx%d = c->x[%d];' % (r, r) for r in sorted(regs))


def _stores_full(regs):
    s = _stores(regs)
    return (s + ' ' + FLAGS_STORE) if s else FLAGS_STORE


def _swap_c(text):
    return re.sub(r'\(\s*c\s*,', '(&gf,', text, count=1)


def _swap_c_paren(text):
    return re.sub(r'\(\s*c\s*\)', '(&gf)', text, count=1)


def _effective_mode(mode):
    if mode not in REG_LOCALS_MODES:
        raise ValueError('unknown reg_locals mode %r (expected one of %s)' % (mode, ', '.join(REG_LOCALS_MODES)))
    # Phase 1 implements exact. aapcs and lean keep exact's conservative full-sync behavior (no ABI assumptions).
    return 'exact' if mode in ('exact', 'aapcs', 'lean') else 'off'


def _stats_add(stats, key, n=1):
    if stats is not None:
        stats[key] = stats.get(key, 0) + n


def _matching(text, start, open_ch='{', close_ch='}'):
    depth = 0
    for i in range(start, len(text)):
        ch = text[i]
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i
    return None


def _cond_shape(text):
    """(condition, body_start, body_end) for `if (cond) { ... }` that ends with `return;`, else None."""
    if text.startswith('if (rp) switch'):
        return None
    if not text.startswith('if ('):
        return None
    p = text.find('(')
    close = _matching(text, p, '(', ')')
    if close is None:
        return None
    q = close + 1
    while q < len(text) and text[q].isspace():
        q += 1
    if q >= len(text) or text[q] != '{':
        return None
    end = _matching(text, q)
    if end is None or text[end + 1:].strip():
        return None
    inner = text[q + 1:end].strip()
    if not inner.endswith('return;'):
        return None
    return text[p + 1:close], q + 1, end


class LocalFunc(object):
    """One lifted function split into nodes and edges like opt.Func, with exact locals dataflow."""

    def __init__(self, lines, vstore=False, pads=()):
        self.head = lines[0]
        self.pre = []
        nodes = []
        i, n = 1, len(lines) - 1
        while i < n and (lines[i].startswith('  c->fn = ') or lines[i].startswith('  if (nx_hook_entry(c, ')):
            self.pre.append(lines[i])
            i += 1
        while i < n:
            ln = lines[i]
            if ln.startswith('  if (rp) switch (rp) {') or ln.startswith('L_dispatch: switch (jt) {'):
                j = opt._block_end(lines, i, n)
                if j is None:
                    raise Skip('unterminated switch')
                label = 'L_dispatch' if ln.startswith('L_dispatch') else None
                text = ' '.join(x.strip() for x in lines[i:j + 1])
                if label:
                    text = text[len('L_dispatch: '):]
                nodes.append([label, text, True])
                i = j + 1
                continue
            m = opt.LABEL.match(ln)
            if m:
                nodes.append([m.group(1), ln[m.end():], False])
            elif ln.startswith('  '):
                nodes.append([None, ln[2:], False])
            else:
                raise Skip('line shape: ' + ln[:40])
            i += 1
        if vstore:
            for nd in nodes:
                nd[1] = opt.VSTORE_D.sub(opt.VSTORE_D_REP, opt.VSTORE.sub(opt.VSTORE_REP, opt.VSET.sub(opt.VSET_REP, nd[1])))
                nd[1] = opt.VWHOLE.sub(opt.VWHOLE_REP, opt.VMOVI.sub(opt.VMOVI_REP, nd[1]))
        self.nodes = nodes
        self.index = {lab: k for k, (lab, _, _) in enumerate(nodes) if lab}
        self.toks = []
        for k, (_, text, _) in enumerate(nodes):
            toks = list(TOK.finditer(text))
            spans = [(m.start(), m.end()) for m in toks]
            for m in _CTX_CALL.finditer(text):
                if not any(a <= m.start() < b for a, b in spans):
                    name = m.group(1).strip()
                    raise Skip('helper %s(c)' % name)
            self.toks.append(toks)
        self.rp_switch = [text.startswith('if (rp) switch') for _, text, _ in nodes]
        self.cond_tail = []
        self.cond_body = []
        for _, text, _ in nodes:
            sh = _cond_shape(text)
            self.cond_tail.append(bool(sh))
            self.cond_body.append(sh[1] if sh else None)
        self.terminal = []
        for k, (lab, text, block) in enumerate(nodes):
            self.terminal.append(self._terminal(text, block))
        self.succ = []
        for k, (lab, text, block) in enumerate(nodes):
            s = [self.index[g] for g in opt.GOTO.findall(text) if g in self.index]
            if any(g not in self.index for g in opt.GOTO.findall(text)):
                raise Skip('goto to an unknown label')
            # A conditional tail block is an `if` node with a fall-through; the false path continues at k+1.
            if not self.terminal[k] and k + 1 < len(nodes):
                s.append(k + 1)
            self.succ.append(sorted(set(s)))
        if len(self.succ) != len(nodes) or any(not isinstance(t, int) or not 0 <= t < len(nodes)
                                              for succ in self.succ for t in succ):
            raise Skip('successor outside the function')
        # Labels reached from the resume (`rp`) switch are landing/resume pads: their Ctx is exact, locals start fresh.
        self.pad_nodes = set()
        for k, (_, text, _) in enumerate(nodes):
            if self.rp_switch[k]:
                for g in opt.GOTO.findall(text):
                    if g in self.index:
                        self.pad_nodes.add(self.index[g])
        for p in pads:
            name = p if isinstance(p, str) else 'L_%x' % p
            if name in self.index:
                self.pad_nodes.add(self.index[name])
        # A braced conditional containing an escape is only safe in the generated tail-call shape (which returns on
        # the taken path). Anything else falls back rather than guessing.
        for k, (_, text, _) in enumerate(nodes):
            if not text.startswith('if (') or self.rp_switch[k] or self.cond_tail[k]:
                continue
            if '{' not in text:
                continue
            body_start = text.find('{')
            if any(m.lastgroup in BOUNDARY and m.start() > body_start for m in self.toks[k]):
                raise Skip('conditional escape')
        self.xs = sorted({int(m.group(_XTOK[m.lastgroup])) for toks in self.toks for m in toks
                          if m.lastgroup in _XTOK})
        # named registers include those in call arguments (tokenized separately) - _XREF tokens are in toks.
        for toks in self.toks:
            for m in toks:
                if m.lastgroup == 'mrs_assign':
                    self.xs.append(int(m.group('mrsn')))
                if m.lastgroup in ('ci', 'msr', 'condret'):
                    s = m.group('ciarg') if m.lastgroup == 'ci' else m.group('msrargs') if m.lastgroup == 'msr' else m.group('condcond')
                    if s:
                        for n in _XREF.findall(s):
                            self.xs.append(int(n))
        self.xs = sorted(set(self.xs))

    @staticmethod
    def _terminal(text, block):
        t = text.rstrip()
        if t.startswith('if (rp)'):
            return False
        if t.startswith('switch ('):
            return True
        if block:
            return not t.startswith('if (rp)')
        if t.startswith('if ('):
            return False
        if t.startswith('goto '):
            return True
        while t.endswith(' }'):
            t = t[:-2]
        i = max(t.rfind('; '), t.rfind('{ '))
        stmt = t[i + 2:] if i >= 0 else t
        return stmt == 'return;' or bool(re.fullmatch(r'goto L_\w+;', stmt))

    def boundary_read_regs(self, mt):
        g = mt.lastgroup
        if g == 'ci':
            s = mt.group('ciarg')
        elif g == 'msr':
            s = mt.group('msrargs')
        elif g == 'condret':
            s = mt.group('condcond')
        else:
            return set()
        return {int(n) for n in _XREF.findall(s)}

    def rewrite_expr(self, s, allow_flags_write=False):
        """Rewrite a non-escape C++ expression embedded in a call argument or a condition."""
        out, pos = [], 0
        for m in TOK.finditer(s):
            g = m.lastgroup
            if g in BOUNDARY:
                raise Skip('expression escape')
            if g == 'xa':
                rep = '&gx' + m.group('xan')
            elif g in ('xw', 'xr'):
                rep = 'gx' + m.group(_XTOK[g])
            elif g == 'ffw':
                if not allow_flags_write:
                    raise Skip('condition writes flags')
                rep = 'gf.' + m.group('ffwn')
            elif g == 'ff':
                rep = 'gf.' + m.group('ffn')
            elif g == 'fw':
                if not allow_flags_write:
                    raise Skip('condition writes flags')
                rep = _swap_c(m.group(0))
            elif g == 'fr':
                rep = _swap_c(m.group(0))
            elif g == 'fg':
                rep = _swap_c_paren(m.group(0))
            elif g == 'pure':
                rep = m.group(0)
            else:
                raise Skip('expression token ' + g)
            out.append(s[pos:m.start()])
            out.append(rep)
            pos = m.end()
        out.append(s[pos:])
        return ''.join(out)

    def _rewrite_cond(self, cond):
        # Conditions only read registers and flags; writes/escapes are not accepted.
        out, pos = [], 0
        for m in TOK.finditer(cond):
            g = m.lastgroup
            if g in BOUNDARY or g in ('xa', 'xw', 'ffw', 'fw'):
                raise Skip('condition is not read-only')
            if g == 'xr':
                rep = 'gx' + m.group('xrn')
            elif g == 'ff':
                rep = 'gf.' + m.group('ffn')
            elif g == 'fr':
                rep = _swap_c(m.group(0))
            elif g == 'fg':
                rep = _swap_c_paren(m.group(0))
            elif g == 'pure':
                rep = m.group(0)
            else:
                rep = m.group(0)
            out.append(cond[pos:m.start()])
            out.append(rep)
            pos = m.end()
        out.append(cond[pos:])
        return ''.join(out)

    def walk(self, k, L, D, F, emit=False, Lin=None, stats=None):
        """Run one node from (L, D, F) -> (text, edges, L, D, F). F is the NZCV dirty bit."""
        text = self.nodes[k][1]
        toks = self.toks[k]
        L, D = set(L), set(D)
        entry_L, entry_D, entry_F = set(L), set(D), F
        rp = self.rp_switch[k]
        ct = self.cond_tail[k]
        body_start = self.cond_body[k] if ct else None
        snap = None
        out, pos = [], 0
        edges = []

        def add_snap(tok_start):
            nonlocal snap
            if ct and snap is None and (body_start is None or tok_start >= body_start):
                snap = (set(L), set(D), F)

        def boundary(mt, tail_ret=False):
            nonlocal L, D, F
            g = mt.lastgroup
            if g == 'goto':
                t = self.index[mt.group('gl')]
                gt = mt.group(0)
                if t in self.pad_nodes:
                    edges.append((t, frozenset(), frozenset(), False))
                    rep = '{ %s %s }' % (_stores_full(D), gt)
                    _stats_add(stats, 'pad_edges')
                    _stats_add(stats, 'escapes')
                    _stats_add(stats, 'stores', len(D) + 1)
                else:
                    edges.append((t, frozenset(L), frozenset(D), F))
                    rep = gt
                    if emit and Lin is not None:
                        tgt_l = set(Lin[t])
                        need_st = D - tgt_l
                        fix = tgt_l - L
                        comp = []
                        if need_st:
                            comp.append(_stores(need_st))
                            _stats_add(stats, 'edge_stores', len(need_st))
                        if fix:
                            comp.append(_loads(fix))
                            _stats_add(stats, 'edge_loads', len(fix))
                        if comp:
                            rep = '{ %s %s }' % (' '.join(comp), gt)
                return rep
            if g == 'ret':
                rep = '{ %s return; }' % _stores_full(D)
                _stats_add(stats, 'escapes')
                _stats_add(stats, 'stores', len(D) + 1)
                return rep
            if g == 'condret':
                cond = self._rewrite_cond(mt.group('condcond'))
                rep = 'if (%s) { %s return; }' % (cond, _stores_full(D))
                _stats_add(stats, 'escapes')
                _stats_add(stats, 'stores', len(D) + 1)
                return rep
            if g in ('mrs_assign', 'mrs_void'):
                if g == 'mrs_assign':
                    n = int(mt.group('mrsn'))
                    rhs = mt.group('mrsrhs').strip()
                    if rhs.endswith(';'):
                        rhs = rhs[:-1].strip()
                    if not re.search(r'\bguest_mrs\s*\(', rhs) or 'c->x' in rhs or 'c->N' in rhs or 'c->Z' in rhs or 'c->C' in rhs or 'c->V' in rhs:
                        raise Skip('guest_mrs shape')
                    rep = ('{ %s uint64_t _nx_mrs = %s; %s gx%d = c->x[%d]; gx%d = _nx_mrs; }'
                           % (_stores_full(D), rhs, FLAGS_LOAD, n, n, n))
                    _stats_add(stats, 'escapes')
                    _stats_add(stats, 'stores', len(D) + 1)
                    _stats_add(stats, 'flag_loads')
                    L, D, F = {n}, {n}, False
                    return rep
                calltext = mt.group(0).strip()
                rep = '{ %s %s %s }' % (_stores_full(D), calltext, FLAGS_LOAD)
                _stats_add(stats, 'escapes')
                _stats_add(stats, 'stores', len(D) + 1)
                _stats_add(stats, 'flag_loads')
                L, D, F = set(), set(), False
                return rep
            if g in ('call', 'ci', 'svc', 'msr', 'site', 'mid', 'ckpt', 'hookchk', 'catch', 'trap'):
                call = mt.group(0)
                if g == 'ci':
                    call = 'call_indirect(c, %s);' % self.rewrite_expr(mt.group('ciarg')).strip()
                elif g == 'msr':
                    call = 'guest_msr(c, %s);' % self.rewrite_expr(mt.group('msrargs')).strip()
                elif g in ('svc', 'catch'):
                    # No guest-register operands in generated SVC/catch calls; keep the call text.
                    pass
                if tail_ret and g in ('call', 'ci'):
                    # A tail call returns the callee's exact Ctx directly. No reload/store after the call: it would
                    # both be dead work and stop the host compiler from turning the call into a jump (musttail loops).
                    rep = '{ %s %s return; }' % (_stores_full(D), call)
                    _stats_add(stats, 'escapes', 1)
                    _stats_add(stats, 'stores', len(D) + 1)
                    _stats_add(stats, 'tail_calls')
                else:
                    rep = '{ %s %s %s }' % (_stores_full(D), call, FLAGS_LOAD)
                    _stats_add(stats, 'escapes', 1)
                    _stats_add(stats, 'stores', len(D) + 1)
                    _stats_add(stats, 'flag_loads')
                L, D, F = set(), set(), False
                return rep
            raise Skip('unknown boundary ' + g)

        i, ntok = 0, len(toks)
        while i < ntok:
            j = i
            while j < ntok and toks[j].lastgroup not in BOUNDARY:
                j += 1
            boundary_tok = toks[j] if j < ntok else None
            seg_regs = set()
            for mt in toks[i:j]:
                g = mt.lastgroup
                if g in _XTOK:
                    seg_regs.add(int(mt.group(_XTOK[g])))
            if boundary_tok is not None:
                seg_regs |= self.boundary_read_regs(boundary_tok)
            need = seg_regs - L
            if need:
                if emit:
                    out.append(_loads(need) + ' ')
                _stats_add(stats, 'loads', len(need))
                L |= need
            for idx in range(i, j):
                mt = toks[idx]
                add_snap(mt.start())
                if emit:
                    out.append(text[pos:mt.start()])
                g = mt.lastgroup
                if g == 'xa':
                    rep = '&gx' + mt.group('xan')
                    D.add(int(mt.group('xan')))
                elif g in ('xw', 'xr'):
                    rep = 'gx' + mt.group(_XTOK[g])
                    if g == 'xw':
                        D.add(int(mt.group('xwn')))
                elif g == 'ffw':
                    rep = 'gf.' + mt.group('ffwn')
                    F = True
                elif g == 'ff':
                    rep = 'gf.' + mt.group('ffn')
                elif g == 'fw':
                    rep = _swap_c(mt.group(0))
                    F = True
                elif g == 'fr':
                    rep = _swap_c(mt.group(0))
                elif g == 'fg':
                    rep = _swap_c_paren(mt.group(0))
                elif g == 'pure':
                    rep = mt.group(0)
                else:
                    raise Skip('unexpected token ' + g)
                if emit:
                    out.append(rep)
                pos = mt.end()
            if boundary_tok is None:
                break
            mt = boundary_tok
            tail_ret = None
            if mt.lastgroup in ('call', 'ci') and j + 1 < ntok and toks[j + 1].lastgroup == 'ret':
                if not text[mt.end():toks[j + 1].start()].strip():
                    tail_ret = j + 1
            add_snap(mt.start())
            if emit:
                out.append(text[pos:mt.start()])
            rep = boundary(mt, tail_ret is not None)
            if emit:
                out.append(rep + ' ')
            if tail_ret is not None:
                pos = toks[tail_ret].end()
                i = tail_ret + 1
            else:
                pos = mt.end()
                i = j + 1
        if emit:
            out.append(text[pos:])
        if rp:
            L, D, F = set(entry_L), set(entry_D), entry_F
        if ct and snap is not None:
            L, D, F = set(snap[0]), set(snap[1]), snap[2]
        return (''.join(out) if emit else None), edges, L, D, F


def optimize(text, vstore=False, mode='exact', pads=(), strict=True):
    """-> (new text, info). info has 'skipped' (reason) or counts for the exact pass."""
    if _effective_mode(mode) == 'off':
        return text, {'skipped': 'reg_locals off'}
    lines = text.split('\n')
    m = opt.HEAD.match(lines[0])
    if not m or lines[-1] != '}':
        return text, {'skipped': 'shape'}
    if m.group(1).startswith('NX_OPTNONE'):
        return text, {'skipped': 'optnone'}
    if '\n  NxFlags gf = ' in text:
        return text, {'skipped': 'already optimized'}
    if re.search(r'\b(?:gx\d+|gv\d+|gf)\b', text):
        return text, {'skipped': 'old register mode'}
    if re.search(r'c->x\s*\[(?!\s*\d+\s*\])', text):
        return text, {'skipped': 'computed register indexing'}
    try:
        func = LocalFunc(lines, vstore=vstore, pads=pads)
    except Skip as e:
        return text, {'skipped': str(e)}
    N = len(func.nodes)
    # Dataflow: Lin/Din are the valid/dirty X locals at node entry; Fin is the flags dirty bit.
    Lin, Din, Fin = [None] * N, [None] * N, [None] * N
    work = []
    for k in range(N):
        if k in func.pad_nodes:
            Lin[k], Din[k], Fin[k] = frozenset(), frozenset(), False
            work.append(k)
    if N and Lin[0] is None:
        Lin[0], Din[0], Fin[0] = frozenset(), frozenset(), False
        work.append(0)
    queued = set(work)
    while work:
        k = work.pop()
        queued.discard(k)
        _, edges, L, D, F = func.walk(k, Lin[k], Din[k], Fin[k], emit=False)
        if not func.terminal[k] and k + 1 < N:
            if (k + 1) in func.pad_nodes:
                edges = edges + [(k + 1, frozenset(), frozenset(), False)]
            else:
                edges = edges + [(k + 1, frozenset(L), frozenset(D), F)]
        for t, l2, d2, f2 in edges:
            if t in func.pad_nodes:
                continue                    # pads are fixed exact-entry states
            if Lin[t] is None:
                nl, nd, nf = l2, d2, f2
            else:
                nl = Lin[t] & l2
                nd = (Din[t] | d2) & nl
                nf = Fin[t] or f2
            if nl != Lin[t] or nd != Din[t] or nf != Fin[t]:
                Lin[t], Din[t], Fin[t] = frozenset(nl), frozenset(nd), nf
                if t not in queued:
                    work.append(t)
                    queued.add(t)
    for k in range(N):
        if Lin[k] is None:
            Lin[k], Din[k], Fin[k] = frozenset(), frozenset(), False
    stats = {}
    decl = []
    if func.xs:
        decl.append('  uint64_t ' + ', '.join('gx%d' % i for i in func.xs) + ';')
    decl.append('  NxFlags gf = {c->N, c->Z, c->C, c->V};')
    out = [lines[0]] + func.pre + decl
    for k, (lab, text, block) in enumerate(func.nodes):
        new, edges, L, D, F = func.walk(k, Lin[k], Din[k], Fin[k], emit=True, Lin=Lin, stats=stats)
        if not func.terminal[k] and k + 1 < N:
            if (k + 1) in func.pad_nodes:
                new = new + ' ' + _stores_full(D)
                _stats_add(stats, 'escapes')
                _stats_add(stats, 'stores', len(D) + 1)
                _stats_add(stats, 'pad_edges')
            else:
                tgt_l = set(Lin[k + 1])
                need_st = D - tgt_l
                fix = tgt_l - L
                if need_st:
                    new = new + ' ' + _stores(need_st)
                    _stats_add(stats, 'edge_stores', len(need_st))
                if fix:
                    new = new + ' ' + _loads(fix)
                    _stats_add(stats, 'edge_loads', len(fix))
        elif k + 1 >= N and not func.terminal[k]:
            # Falling off the end of the function is a return escape too.
            new = new + ' ' + _stores_full(D)
            _stats_add(stats, 'escapes')
            _stats_add(stats, 'stores', len(D) + 1)
        if lab == 'L_dispatch':
            out.append('L_dispatch: ' + new)
        elif lab:
            out.append('%s: %s' % (lab, new))
        else:
            out.append('  ' + new)
    out.append('}')
    new_text = '\n'.join(out)
    if strict:
        bad = verify(new_text)
        if bad:
            raise LocalsError('locals verifier rejected %s: %s' % (func.head, '; '.join(bad[:8])))
    info = {'locals': 'exact', 'regs': len(func.xs), 'flags': True}
    info.update(stats)
    if _effective_mode(mode) != mode:
        info['requested_mode'] = mode
        info['fallback'] = 'exact'
    return new_text, info


# ---------------------------------------------------------------------------------------------------- static verifier
_V_LOAD = re.compile(r'\bgx(?P<vld>\d+)\s*=\s*c->x\[\d+\]\s*;')
_V_STORE = re.compile(r'\bc->x\[(?P<vst>\d+)\]\s*=\s*gx\d+\s*;')
_V_FSTORE = re.compile(r'\bc->N\s*=\s*gf\.N;\s*c->Z\s*=\s*gf\.Z;\s*c->C\s*=\s*gf\.C;\s*c->V\s*=\s*gf\.V;')
_V_FLOAD = re.compile(r'\bgf\.N\s*=\s*c->N;\s*gf\.Z\s*=\s*c->Z;\s*gf\.C\s*=\s*c->C;\s*gf\.V\s*=\s*c->V;\s*gf\.k\s*=\s*NXF_RAW;')
_V_FWRITE = re.compile(r'\b(?:nx::)?(?:adds64|adds32|subs64|subs32|logic64|logic32|set_nzcv|fcmp)\b(?:\s*<[^>]*>)?\s*\(\s*&gf\s*,')
_V_FREAD = re.compile(r'\b(?:nx::)?cond\b\s*\(\s*&gf\s*,|\b(?:nx::)?get_nzcv\b\s*\(\s*&gf\s*\)')
_V_CTX_LINE = re.compile(r'(?<![\w:])((?:nx::)?[A-Za-z_]\w*(?:\s*<[^>]*>)?)\s*\(\s*c\s*[,)]')
_V_PURE_CTX = frozenset(('ldxr', 'stxr', 'ldxp', 'stxp', 'clrex', 'ldxp128', 'stxp32', 'stxp64',
                         'stx8', 'stx16', 'stx32', 'stx64', 'v_tbl', 'v_ldn', 'v_stn', 'stx_diag'))
_V_ESCAPE = [
    ('call', re.compile(r'\b(?:f_[0-9a-f]+|h_\w+)\s*\(\s*c\s*\)\s*;|\bu_[0-9a-f]+\s*\(\s*c\s*,\s*[^;]*?\)\s*;|\bhost_import\s*\(\s*c\s*,\s*[^;]*?\)\s*;')),
    ('ci', re.compile(r'\bcall_indirect\s*\(\s*c\s*,\s*(?P<vciarg>[^;]*?)\)\s*;')),
    ('svc', re.compile(r'\bguest_svc\s*\(\s*c\s*,\s*[^;]*?\)\s*;')),
    ('msr', re.compile(r'\bguest_msr\s*\(\s*c\s*,\s*(?P<vmsrargs>[^;]*?)\)\s*;')),
    ('mrs', re.compile(r'\bguest_mrs\s*\(\s*c\s*,\s*[^()]*\)')),
    ('site', re.compile(r'\bnx_site_inline\s*\(\s*c\s*,\s*[^;]*?\)\s*;')),
    ('mid', re.compile(r'\bif\s*\(\s*nx_site_midhook\s*\(\s*c\s*,\s*[^)]*\)\s*\)\s*return\s*;')),
    ('ckpt', re.compile(r'\bif\s*\(\s*(?:!rp\s*&&\s*)?nx_checkpoint_site\s*\(\s*c\s*,\s*[^)]*\)\s*\)\s*return\s*;')),
    ('hook', re.compile(r'\bif\s*\(\s*nx_hook_entry\s*\(\s*c\s*,\s*[^)]*\)\s*\)\s*return\s*;')),
    ('catch', re.compile(r'\bnx_catch_call\s*\(\s*c\s*,\s*[^;]*?\)\s*;')),
    ('trap', re.compile(r'\b(?:guest_trap|guest_unimpl)\s*\([^;]*?\)\s*;')),
    ('ret', re.compile(r'\breturn\s*;')),
    ('goto', re.compile(r'\bgoto\s+(?P<vlabel>L_\w+)\s*;')),
]
_V_TOK = re.compile('|'.join(
    ['(?P<fload>%s)' % _V_FLOAD.pattern, '(?P<fstore>%s)' % _V_FSTORE.pattern,
     '(?P<load>%s)' % _V_LOAD.pattern, '(?P<store>%s)' % _V_STORE.pattern,
     '(?P<fwrite>%s)' % _V_FWRITE.pattern, '(?P<fread>%s)' % _V_FREAD.pattern]
    + ['(?P<esc_%s>%s)' % (name, rx.pattern) for name, rx in _V_ESCAPE]
    + [r'(?P<rawx>c->x\s*\[)', r'(?P<rawf>\bc->[NZCV]\b)',
       r'(?P<old>\b(?:nx::)?(?:adds64|adds32|subs64|subs32|logic64|logic32|set_nzcv|get_nzcv|cond|fcmp)\b(?:\s*<[^>]*>)?\s*\(\s*c\s*[,)])',
       r'(?P<gx>&?gx\d+\b)', r'(?P<gf>&?gf\b)']), re.X)


def _v_matching(text, start, op='{', cl='}'):
    return _matching(text, start, op, cl)


def _v_cond_node(text):
    """Verifier-side split of a conditional node: (cond_prefix, body, trailing) or None.

    Emitted conditional tails can carry edge loads/stores before `if (...) { ... return; }`, so the node may have a
    straight-line prefix before the conditional.
    """
    if text.startswith('if (rp) switch'):
        return None
    p = text.find('if (')
    if p < 0:
        return None
    if p > 0:
        before = text[:p]
        if 'switch' in before or 'goto' in before or 'return' in before:
            return None
    p = text.find('(', p)
    close = _v_matching(text, p, '(', ')')
    if close is None:
        return None
    q = close + 1
    while q < len(text) and text[q].isspace():
        q += 1
    if q >= len(text) or text[q] != '{':
        return None
    end = _v_matching(text, q)
    if end is None:
        return None
    body = text[q + 1:end]
    if 'return' not in body:
        return None
    return text[:q], body, text[end + 1:]


def verify(text):
    """Static verifier for exact-locals output. Returns a list of human-readable violations."""
    bad = []
    lines = text.split('\n')
    if len(lines) < 2 or lines[-1] != '}':
        return ['shape']
    if re.search(r'\bV128\s+gv\d+|\bV128\s+gv|\bgv\d+\b', text):
        bad.append('old V-register locals mode active')
    if re.search(r'\buint64_t\s+gx\d+\s*=', text):
        bad.append('old eager X-register locals mode active')
    if 'NxFlags gf' not in text:
        bad.append('missing NxFlags gf local')
    lines = text.split('\n')
    # Build CFG from the emitted lines (labels and the two switch blocks are preserved).
    try:
        f = LocalFunc([lines[0]] + ['  ' + l.strip() if not l.startswith(' ') else l for l in lines[1:-1]] + ['}'])
    except Skip:
        # Emitted functions have gx/gf loads/stores instead of source tokens; build the CFG with a tolerant parser.
        f = None
    # A tolerant graph builder on emitted lines: labels + switch blocks + succ using the same rules as LocalFunc.
    class G(object):
        pass
    g = G()
    pre = []
    nodes = []
    i, n = 1, len(lines) - 1
    while i < n and (lines[i].startswith('  c->fn = ') or lines[i].startswith('  if (nx_hook_entry(c, ')):
        pre.append(lines[i])
        i += 1
    # declarations are pre lines (they run before node 0)
    decl_lines = 0
    while i < n and (lines[i].startswith('  uint64_t gx') or lines[i].startswith('  NxFlags gf = ')):
        decl_lines += 1
        i += 1
    while i < n:
        ln = lines[i]
        if ln.startswith('  if (rp) switch (rp) {') or ln.startswith('L_dispatch: switch (jt) {'):
            j = opt._block_end(lines, i, n)
            if j is None:
                return bad + ['unterminated switch']
            label = 'L_dispatch' if ln.startswith('L_dispatch') else None
            tx = ' '.join(x.strip() for x in lines[i:j + 1])
            if label:
                tx = tx[len('L_dispatch: '):]
            nodes.append((label, tx, True))
            i = j + 1
            continue
        m = opt.LABEL.match(ln)
        if m:
            nodes.append((m.group(1), ln[m.end():], False))
        elif ln.startswith('  '):
            nodes.append((None, ln[2:], False))
        else:
            return bad + ['line shape in emitted output: ' + ln[:40]]
        i += 1
    index = {lab: k for k, (lab, _, _) in enumerate(nodes) if lab}

    def v_terminal(tx, blk):
        # Emitted unconditional returns/gotos sit inside wrapping braces; a conditional tail (even with a
        # straight-line prefix) is not terminal because its false path falls through to the next node.
        if _v_cond_node(tx) is not None:
            return False
        if LocalFunc._terminal(tx, blk):
            return True
        s = tx.rstrip()
        while s.endswith('}') or s.endswith(' '):
            s = s[:-1].rstrip()
        return bool(re.search(r'(?:^|[;{}]\s*)(?:return|goto\s+L_\w+)\s*;\s*$', s))

    terminal = [bool(re.search(r'(?:^|;\s*)switch\s*\(', tx)) or v_terminal(tx, blk) for _, tx, blk in nodes]
    succ = []
    for k, (_, tx, blk) in enumerate(nodes):
        s = [index[x] for x in opt.GOTO.findall(tx) if x in index]
        if any(x not in index for x in opt.GOTO.findall(tx)):
            bad.append('goto to an unknown label')
        if not terminal[k] and k + 1 < len(nodes):
            s.append(k + 1)
        succ.append(sorted(set(s)))
    rp_sw = [tx.startswith('if (rp) switch') for _, tx, _ in nodes]
    pad = set()
    for k, (_, tx, _) in enumerate(nodes):
        if rp_sw[k]:
            for gl in opt.GOTO.findall(tx):
                if gl in index:
                    pad.add(index[gl])
    # state: valid set, dirty set, flag_valid, flag_dirty, flag_stored
    class St(object):
        __slots__ = ('valid', 'dirty', 'fv', 'fd', 'fs')

        def __init__(self, valid=frozenset(), dirty=frozenset(), fv=True, fd=False, fs=False):
            self.valid, self.dirty, self.fv, self.fd, self.fs = set(valid), set(dirty), fv, fd, fs

        def copy(self):
            return St(self.valid, self.dirty, self.fv, self.fd, self.fs)

    def expr_check(expr, st, where):
        # Validate reads in an embedded call argument/condition (stores/loads do not occur there).
        pos = 0
        for m in _V_TOK.finditer(expr):
            pos = m.end()
            name = m.lastgroup
            if name == 'rawx':
                bad.append('%s: raw Ctx X access in expression' % where)
            elif name == 'rawf':
                bad.append('%s: raw Ctx NZCV access in expression' % where)
            elif name == 'old':
                bad.append('%s: old Ctx flag helper in expression' % where)
            elif name in ('gx', 'gf'):
                if name == 'gx':
                    r = int(m.group(0).lstrip('&')[2:])
                    if r not in st.valid:
                        bad.append('%s: gx%d read without a valid local' % (where, r))
                else:
                    if not st.fv:
                        bad.append('%s: gf read without a load after an escape' % where)
        # Any context helper left in an expression is an old/opaque call.
        for m in _V_CTX_LINE.finditer(expr):
            bad.append('%s: unclassified context call %s(c)' % (where, m.group(1)))

    def process(text_node, st, where, edges, allow_goto=True):
        """Run events of one straight node on st; returns False if unconditional return/trap."""
        tokens = list(_V_TOK.finditer(text_node))
        for idx, m in enumerate(tokens):
            name = m.lastgroup
            raw = m.group(0)
            if name == 'fload':
                st.fv, st.fd = True, False
            elif name == 'fstore':
                if not st.fv:
                    bad.append('%s: flag store without valid gf' % where)
                st.fd = False
                st.fs = True
            elif name == 'load':
                r = int(m.group('vld'))
                if not re.match(r'gx%d\s*=\s*c->x\[%d\]' % (r, r), raw):
                    bad.append('%s: mismatched X load/store' % where)
                st.valid.add(r)
                st.dirty.discard(r)
            elif name == 'store':
                r = int(m.group('vst'))
                if not re.match(r'c->x\[%d\]\s*=\s*gx%d' % (r, r), raw):
                    bad.append('%s: mismatched X store' % where)
                if r not in st.valid:
                    bad.append('%s: store of gx%d without a valid local' % (where, r))
                st.dirty.discard(r)
            elif name == 'fwrite':
                if not st.fv:
                    bad.append('%s: flag write without a load after an escape' % where)
                st.fd = True
            elif name == 'fread':
                if not st.fv:
                    bad.append('%s: flag read without a load after an escape' % where)
            elif name.startswith('esc_'):
                kind = name[4:]
                rest = text_node[m.end():]
                # embedded arg for ci/msr (captured inside the escape token)
                arg = None
                if kind == 'ci':
                    arg = m.group('vciarg')
                elif kind == 'msr':
                    arg = m.group('vmsrargs')
                if arg:
                    expr_check(arg, st, where)
                if kind == 'goto':
                    gl = m.group('vlabel')
                    if gl not in index:
                        bad.append('%s: goto to unknown label' % where)
                        continue
                    t = index[gl]
                    if t in pad:
                        if st.dirty:
                            bad.append('%s: landing pad edge leaves dirty locals %s' % (where, sorted(st.dirty)))
                        if not st.fs:
                            bad.append('%s: landing pad edge does not store flags' % where)
                        edges.append((t, St(frozenset(), frozenset(), st.fv, False, True)))
                    else:
                        edges.append((t, st.copy()))
                    continue
                if kind == 'ret':
                    if st.dirty:
                        bad.append('%s: return leaves dirty locals %s' % (where, sorted(st.dirty)))
                    if not st.fs:
                        bad.append('%s: return does not store flags' % where)
                    if not st.fv:
                        bad.append('%s: return has invalid flags' % where)
                    continue
                # call-like escape
                if st.dirty:
                    bad.append('%s: escape %s leaves dirty locals %s' % (where, kind, sorted(st.dirty)))
                if not st.fs:
                    bad.append('%s: escape %s does not store flags' % (where, kind))
                if not st.fv:
                    bad.append('%s: escape %s has invalid flags' % (where, kind))
                tail_call = (kind in ('call', 'ci') and idx + 1 < len(tokens) and tokens[idx + 1].lastgroup == 'esc_ret'
                             and not text_node[m.end():tokens[idx + 1].start()].strip())
                st.valid.clear()
                st.dirty.clear()
                st.fv = tail_call
                st.fd = False
                st.fs = tail_call
            elif name == 'gx':
                r = int(raw.lstrip('&')[2:])
                am = re.match(r'\s*(?:(<<|>>|[-+*/%|&^])?=(?!=)|\+\+|--)', text_node[m.end():])
                is_addr = raw.startswith('&')
                # A plain `gxN = expr` defines the local; compound assignment, ++/-- and &gxN read its old value.
                plain_assign = am is not None and am.group(0).strip() == '='
                reads = is_addr or (am is not None and not plain_assign)
                if reads and r not in st.valid:
                    bad.append('%s: gx%d accessed without a valid local' % (where, r))
                if is_addr or am is not None:
                    st.dirty.add(r)
                    if plain_assign:
                        st.valid.add(r)
            elif name == 'gf':
                if not st.fv:
                    bad.append('%s: gf read without a load after an escape' % where)
                if re.match(r'\s*(?:(?:<<|>>|[-+*/%|&^])?=(?!=)|\+\+|--)', text_node[m.end():]):
                    st.fd = True
            elif name == 'rawx':
                bad.append('%s: raw Ctx X access outside a load/store' % where)
            elif name == 'rawf':
                bad.append('%s: raw Ctx NZCV access outside a load/store' % where)
            elif name == 'old':
                bad.append('%s: old Ctx flag helper' % where)
        # unclassified context calls not in the recognized token list
        covered = [(m.start(), m.end()) for m in tokens]
        for m in _V_CTX_LINE.finditer(text_node):
            if not any(a <= m.start() < b for a, b in covered):
                base = re.match(r'(?:nx::)?([A-Za-z_]\w*)', m.group(1).lstrip())
                if base and base.group(1) in _V_PURE_CTX:
                    continue                    # pure/register-address helper: args still checked by _V_TOK
                bad.append('%s: unclassified context call %s(c)' % (where, m.group(1)))

    def run_node(k, st, edges, check=True):
        tx = nodes[k][1]
        where = 'node %d' % k
        cond = _v_cond_node(tx)
        if cond is not None:
            prefix, body, trailing = cond
            # tokens in the condition prefix execute on both paths; the body only on the taken path (which returns).
            pre_st = st.copy()
            process(prefix, pre_st, where + ' condition', edges, allow_goto=False)
            body_st = pre_st.copy()
            process(body, body_st, where + ' branch', edges)
            # the fall-through path keeps the pre-body state, then executes any appended edge loads.
            st.valid, st.dirty, st.fv, st.fd, st.fs = set(pre_st.valid), set(pre_st.dirty), pre_st.fv, pre_st.fd, pre_st.fs
            process(trailing, st, where + ' fallthrough', edges)
            return False
        return process(tx, st, where, edges)

    # Fixed point over CFG. Node 0 starts with gf valid (initializer) and no X locals.
    S = [None] * len(nodes)
    work = []
    if nodes:
        if 0 in pad:
            S[0] = St(frozenset(), frozenset(), True, False, True)
        else:
            S[0] = St()
        work.append(0)
    for k in sorted(pad):
        S[k] = St(frozenset(), frozenset(), True, False, True)
        if k not in work:
            work.append(k)
    queued = set(work)
    while work:
        k = work.pop()
        queued.discard(k)
        st = S[k].copy()
        edges = []
        terminal_path = run_node(k, st, edges)
        if not terminal_path and not terminal[k] and k + 1 < len(nodes):
            if (k + 1) in pad:
                edges.append((k + 1, St(frozenset(), frozenset(), st.fv, False, st.fs)))
            else:
                edges.append((k + 1, st))
        for t, es in edges:
            old = S[t]
            if old is None:
                if t in pad:
                    S[t] = St(frozenset(), frozenset(), es.fv, False, es.fs)
                else:
                    S[t] = es.copy()
                if t not in queued:
                    work.append(t)
                    queued.add(t)
                continue
            if t in pad:
                # pad entry: X locals invalid, flags as the edge left them (stored on the escape edge)
                nv, nd = set(), set()
                if old.fv != es.fv or old.fs != es.fs:
                    old.fv = old.fv and es.fv
                    old.fs = old.fs and es.fs
                    if t not in queued:
                        work.append(t)
                        queued.add(t)
                continue
            nv = old.valid & es.valid
            nd = (old.dirty | es.dirty) & nv
            nfv = old.fv and es.fv
            nfd = old.fd or es.fd
            nfs = old.fs and es.fs
            if nv != old.valid or nd != old.dirty or nfv != old.fv or nfd != old.fd or nfs != old.fs:
                old.valid, old.dirty, old.fv, old.fd, old.fs = nv, nd, nfv, nfd, nfs
                if t not in queued:
                    work.append(t)
                    queued.add(t)
    # Final checking pass on the converged entry states.
    for k in range(len(nodes)):
        if S[k] is not None:
            edges = []
            run_node(k, S[k].copy(), edges)
    # dedupe violations while preserving order
    seen = set()
    out = []
    for v in bad:
        if v not in seen:
            seen.add(v)
            out.append(v)
    return out


# Backwards-friendly aliases for callers/tests.
verify_function = verify
verify_output = verify
