# SPDX-License-Identifier: GPL-3.0-or-later
"""Behaviour of hook sites inside lifted functions: hooked code must end in the same state as the unmodified lift.

The lifter writes a site check before the instruction at its address (`inline`: nx_site_inline; `midhook`:
if (nx_site_midhook(...)) return; `entryhook`: if (nx_hook_entry(...)) return;). This test lifts small AArch64
functions made of hand-encoded words with no site list (the unmodified lift) and with a site list, once with
nxrecomp/opt.py enabled as the fortunesweave config runs it (`flags`, `vstore`), once without optimization, and once with
the opt-in `tregs` mode (x8..x17 in locals, whose non-ABI sync exists for pieces of hooked loops). It builds
them against the same ctx.h and a stub runtime that records, at every hook call, the guest state the hook sees
(x0..x3, x9, x10, NZCV) and returns 0, runs them from the same initial context and memory, and requires:
  * the final registers, NZCV, TPIDR and memory of the hooked run equal the unmodified lift's, at every optimization
    level, under that mode's contract (opt.py leaves NZCV undefined at a return in flags mode, and tregs does not
    store the caller-saved temporaries x8..x17 at a return; hook callouts still see both synced);
  * the unmodified lift calls no hook at all;
  * every hook runs, in order, each time the instruction at its address executes (the expected trace is written out
    per case: loops, loop boundaries, skipped loops, nested loops, several hooks in one function, a midhook on an entry);
  * a hook sees the current x1, x10 and NZCV (flags and tregs locals are synced before the callout), and a register a
    hook writes (x10) reaches the rest of the function and the next hook;
  * a midhook piece (the function f_<mid>) behaves like the unmodified lift of the same instructions, including the
    register sync around its branch to a discovered entry;
  * a hook that returns nonzero (`handled`) ends the lifted function at that check, with the state the hook saw left
    in the context, and no later hook runs.

The stub only changes x10 and returns 1 when a case asks it to (the `modify` and `handled` cases); everything else
returns 0 and passes through. Run with

    python -m unittest discover -s recomp/tests -v

The execution tests need a host C++20 compiler: clang-cl through scripts/nx_env.cmd on Windows (the project
toolchain), or c++ / clang++ / g++ elsewhere. Without one they are skipped.
"""
import bisect
import os
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from nxrecomp.config import GameConfig  # noqa: E402
from nxrecomp.image import Image  # noqa: E402
from nxrecomp.program import Env, lift_function  # noqa: E402

INCLUDE = ROOT / 'include'
ENTRY_OFFSET = 0x100000
OPTS = (('unoptimized', frozenset(), 'off'), ('optimized', frozenset(('flags', 'vstore')), 'off'),
        ('optimized+tregs', frozenset(('flags', 'vstore', 'tregs')), 'off'),
        ('exact', frozenset(), 'exact'))
KINDS = ('inline', 'midhook', 'entryhook')
# the harness stubs, in the same order
STUB_IDS = {'inline': 0, 'midhook': 1, 'entryhook': 2}
KIND_NAMES = {v: k for k, v in STUB_IDS.items()}
INITIAL_MEM = ''.join('%02x' % ((i * 7 + 3) & 0xFF) for i in range(64))
INITIAL_TPIDR = ('1111222233334444', '5555666677778888')
INITIAL_X5 = '0123456789abcdef'


# ------------------------------------------------------------------------------------------------ AArch64 encoders
# Only the handful of instructions the fixtures use. Branch offsets are byte offsets relative to the instruction,
# so the same words lift identically at any base address.
def movz(rd, imm):
    return 0xD2800000 | ((imm & 0xFFFF) << 5) | rd


def addi(rd, rn, imm):
    return 0x91000000 | ((imm & 0xFFF) << 10) | (rn << 5) | rd


def subsi(rd, rn, imm):
    return 0xF1000000 | ((imm & 0xFFF) << 10) | (rn << 5) | rd


def addr(rd, rn, rm):
    return 0x8B000000 | (rm << 16) | (rn << 5) | rd


def movr(rd, rm):
    return 0xAA0003E0 | (rm << 16) | rd


def ldrx(rt, rn, imm=0):
    return 0xF9400000 | (((imm >> 3) & 0xFFF) << 10) | (rn << 5) | rt


def strx(rt, rn, imm=0):
    return 0xF9000000 | (((imm >> 3) & 0xFFF) << 10) | (rn << 5) | rt


def bcond(cond, offset):
    return 0x54000000 | (((offset >> 2) & 0x7FFFF) << 5) | cond


def b(offset):
    return 0x14000000 | ((offset >> 2) & 0x3FFFFFF)


RET = 0xD65F03C0
NE, EQ = 1, 0


class Scenario(object):
    """One guest function: its instruction words, hook sites (byte offsets from the function start) and the hook
    trace one call must produce (kind, offset) in order."""

    def __init__(self, name, words, sites, trace):
        self.name = name
        self.words = words
        self.sites = sites
        self.trace = [(kind, off) for kind, off in trace]


def scenarios():
    out = []

    # Hooks inside a loop body: the loop runs 4 times (x1 = 4, x1 -= 1, b.ne); every iteration loads [x9], adds 1,
    # adds 3 to x10 and stores back. The three sites are visited on every iteration, in address order. x10 is a
    # tregs register, so the midhook pieces of this loop also cover the non-ABI register sync under tregs.
    out.append(Scenario(
        'hooks_inside_loop',
        [movz(1, 4),            # 0x00
         movz(10, 0),           # 0x04
         ldrx(3, 9, 0),         # 0x08  loop header (b.ne target)
         addi(3, 3, 1),         # 0x0c  inside the body
         addi(10, 10, 3),       # 0x10  inside the body
         strx(3, 9, 0),         # 0x14
         subsi(1, 1, 1),        # 0x18  loop condition writer
         bcond(NE, 0x08 - 0x1C),  # 0x1c  latch branch (back edge)
         movr(0, 3),            # 0x20
         RET],                  # 0x24
        {'midhook': [0x0c, 0x18], 'inline': [0x10]},
        [('midhook', 0x0c), ('inline', 0x10), ('midhook', 0x18)] * 4))

    # Loop boundaries: sites at the entry, before the loop (preheader), on the loop header (the branch target),
    # on the latch branch, and on the first instruction after the loop (the exit). x2 counts to 5.
    out.append(Scenario(
        'loop_boundaries',
        [movz(1, 5),            # 0x00  entry
         movz(2, 0),            # 0x04  preheader
         addi(2, 2, 1),         # 0x08  loop header (b.ne target)
         subsi(1, 1, 1),        # 0x0c
         bcond(NE, 0x08 - 0x10),  # 0x10  latch branch
         movr(0, 2),            # 0x14  loop exit (0x18 after the branch; falls through)
         RET],                  # 0x18
        {'entryhook': [0x00], 'inline': [0x04, 0x08, 0x10, 0x14], 'midhook': [0x08, 0x10, 0x14]},
        [('entryhook', 0x00), ('inline', 0x04)]
        + [('inline', 0x08), ('midhook', 0x08), ('inline', 0x10), ('midhook', 0x10)] * 5
        + [('inline', 0x14), ('midhook', 0x14)]))

    # A loop that is skipped: b.eq leaves before the loop body. Hooks inside the loop must not run; the hook on the
    # loop's exit boundary (the instruction the branch lands on) runs once.
    out.append(Scenario(
        'skipped_loop',
        [movz(1, 1),            # 0x00
         subsi(1, 1, 1),        # 0x04  Z = 1
         bcond(EQ, 0x18 - 0x08),  # 0x08  b.eq exit
         addi(2, 2, 1),         # 0x0c  loop header (never reached)
         subsi(1, 1, 1),        # 0x10  loop body (never reached)
         bcond(NE, 0x0c - 0x14),  # 0x14  latch branch (never reached)
         movr(0, 2),            # 0x18  exit
         RET],                  # 0x1c
        {'entryhook': [0x00], 'midhook': [0x0c, 0x14, 0x18], 'inline': [0x10, 0x18]},
        [('entryhook', 0x00), ('inline', 0x18), ('midhook', 0x18)]))

    # Several hooks in one function: an entry hook, an inline site, midhooks in the preheader, at the header, in
    # the body, on the latch branch and at the exit, and an inline + midhook pair on two of those addresses (the
    # inline callout runs before the midhook check, as the lifter writes them). The loop runs 3 times; x2 +2 each
    # iteration and [x9] += x2.
    out.append(Scenario(
        'several_hooks_one_function',
        [movz(1, 3),            # 0x00
         movz(2, 0),            # 0x04
         addi(2, 2, 2),         # 0x08  preheader: x2 = 2
         ldrx(3, 9, 0),         # 0x0c  loop header
         addi(2, 2, 2),         # 0x10  loop body
         addr(3, 3, 2),         # 0x14
         strx(3, 9, 0),         # 0x18
         subsi(1, 1, 1),        # 0x1c
         bcond(NE, 0x0c - 0x20),  # 0x20  latch branch
         movr(0, 3),            # 0x24  exit
         RET],                  # 0x28
        {'entryhook': [0x00], 'inline': [0x04, 0x0c, 0x18, 0x20, 0x24],
         'midhook': [0x08, 0x0c, 0x10, 0x20, 0x24]},
        [('entryhook', 0x00), ('inline', 0x04), ('midhook', 0x08)]
        + [('inline', 0x0c), ('midhook', 0x0c), ('midhook', 0x10), ('inline', 0x18),
           ('inline', 0x20), ('midhook', 0x20)] * 3
        + [('inline', 0x24), ('midhook', 0x24)]))

    # A midhook on the function entry next to an inline site there: the inline callout and the midhook check sit
    # before the first instruction, in that order. x2 = 5 + 5 = 10.
    out.append(Scenario(
        'midhook_on_entry',
        [movz(1, 2),            # 0x00
         addi(2, 2, 5),         # 0x04  loop header (b.ne target)
         subsi(1, 1, 1),        # 0x08
         bcond(NE, 0x04 - 0x0c),  # 0x0c  latch branch
         movr(0, 2),            # 0x10  exit
         RET],                  # 0x14
        {'midhook': [0x00, 0x04, 0x0c, 0x10], 'inline': [0x00]},
        [('inline', 0x00), ('midhook', 0x00),
         ('midhook', 0x04), ('midhook', 0x0c), ('midhook', 0x04), ('midhook', 0x0c),
         ('midhook', 0x10)]))

    # Nested loops: an outer loop of 2 and an inner loop of 3; sites on the outer header, the inner header, an
    # inner body instruction, the inner latch, the outer latch and the exit.
    inner = [('midhook', 0x0c), ('inline', 0x10), ('midhook', 0x14)]
    out.append(Scenario(
        'nested_loops',
        [movz(1, 2),            # 0x00  outer count
         movz(2, 0),            # 0x04  sum
         movz(4, 3),            # 0x08  outer body: inner count = 3 (outer header, b.ne target)
         addi(2, 2, 1),         # 0x0c  inner header (b.ne target)
         subsi(4, 4, 1),        # 0x10  inner body
         bcond(NE, 0x0c - 0x14),  # 0x14  inner latch branch
         subsi(1, 1, 1),        # 0x18  outer latch
         bcond(NE, 0x08 - 0x1c),  # 0x1c  outer latch branch
         movr(0, 2),            # 0x20  exit
         RET],                  # 0x24
        {'midhook': [0x08, 0x0c, 0x14, 0x1c], 'inline': [0x10, 0x20]},
        [('midhook', 0x08)] + inner * 3 + [('midhook', 0x1c)] + [('midhook', 0x08)] + inner * 3
        + [('midhook', 0x1c), ('inline', 0x20)]))

    # A loop whose back edge targets the function entry itself: the entry instruction is the loop header, so a
    # midhook (and an inline site) on the entry address runs on every iteration, not only when the function is
    # called; the entry hook is a function hook and runs once. x1 counts 5 down to 0, then x0 = 42.
    out.append(Scenario(
        'loop_back_to_entry',
        [subsi(1, 1, 1),        # 0x00  entry and loop header (b.ne target)
         bcond(NE, 0x00 - 0x04),  # 0x04  latch branch: b.ne 0x00
         addi(0, 1, 42),        # 0x08  loop exit
         RET],                  # 0x0c
        {'entryhook': [0x00], 'inline': [0x00], 'midhook': [0x00, 0x08]},
        [('entryhook', 0x00)] + [('inline', 0x00), ('midhook', 0x00)] * 5 + [('midhook', 0x08)]))

    # A while loop: the header is a compare (SUBS XZR, X1, #0) and a conditional branch to the exit, the body
    # ends in an unconditional back branch. Sites on the while header, the exit branch, the body, the back branch
    # and the exit: the condition branch runs 4 times (the fourth takes the exit), the body and back branch 3 times.
    out.append(Scenario(
        'while_loop_boundaries',
        [movz(1, 3),            # 0x00
         subsi(31, 1, 0),       # 0x04  while header: flags = (x1 - 0)
         bcond(EQ, 0x18 - 0x08),  # 0x08  b.eq exit
         addi(2, 2, 2),         # 0x0c  body
         subsi(1, 1, 1),        # 0x10
         b(0x04 - 0x14),        # 0x14  back branch (unconditional) to the header
         movr(0, 2),            # 0x18  exit: x2 = 6
         RET],                  # 0x1c
        {'entryhook': [0x00], 'inline': [0x04, 0x08, 0x14], 'midhook': [0x04, 0x0c, 0x14, 0x18]},
        [('entryhook', 0x00)]
        + [('inline', 0x04), ('midhook', 0x04), ('inline', 0x08), ('midhook', 0x0c),
           ('inline', 0x14), ('midhook', 0x14)] * 3
        + [('inline', 0x04), ('midhook', 0x04), ('inline', 0x08), ('midhook', 0x18)]))

    # Flags written by the loop counter and read by the latch branch, with an inline callout and a midhook on the
    # instruction between them (an ADD that does not write flags): the hook must see the flags, the current x1 and
    # x10 (x10 += 3 each iteration) and the branch must still use the flags after the hook. x10 = 4 * 3 = 12.
    out.append(Scenario(
        'flags_across_hook',
        [movz(1, 4),            # 0x00
         subsi(1, 1, 1),        # 0x04  loop header (b.ne target): writes flags
         addi(10, 10, 3),       # 0x08  between the flags writer and reader
         bcond(NE, 0x04 - 0x0c),  # 0x0c  reads the flags
         movr(0, 10),           # 0x10
         RET],                  # 0x14
        {'inline': [0x08], 'midhook': [0x08]},
        [('inline', 0x08), ('midhook', 0x08)] * 4))

    # A loop with a midhook on its body instruction and an inline site on the counter: the `handled` case makes the
    # third midhook hit return 1, so the lifted function must end there, before the body instruction runs again.
    out.append(Scenario(
        'handled_midhook_in_loop',
        [movz(1, 5),            # 0x00
         addi(10, 10, 3),       # 0x04  loop body and header (b.ne target)
         subsi(1, 1, 1),        # 0x08
         bcond(NE, 0x04 - 0x0c),  # 0x0c  latch branch
         movr(0, 10),           # 0x10  exit: x0 = 15
         RET],                  # 0x14
        {'midhook': [0x04], 'inline': [0x08]},
        [('midhook', 0x04), ('inline', 0x08)] * 5))

    return out


# ------------------------------------------------------------------------------------------------ lift + C++ harness
def lift_case(sc, base, opt, hooked, entry_offsets=(0,), reg_locals='off'):
    """Lift a scenario at `base` the way program.lift_module does: the unmodified lift (no site list, the entry
    offsets given), or the lift with the scenario's site list and the midhook addresses as function entries.
    Branch targets outside a split piece that the lifter asks for (env.wanted) become entries too, with the end
    discovery gives them, and the second pass uses the non-ABI entry set lift_module hands its text workers."""
    end = base + 4 * len(sc.words)
    mem = struct.pack('<%dI' % len(sc.words), *sc.words)
    env = Env(Image('tiny', base, mem, (0, len(mem))), GameConfig())
    env.opt = frozenset(opt)
    env.reg_locals = reg_locals
    env.locals_mode = reg_locals
    env.ends = {base + off: end for off in entry_offsets}
    if hooked:
        for off in sc.sites.get('midhook', ()):
            if base + off not in env.ends:                     # a midhook makes its address a function of its own
                env.ends[base + off] = end
    env.starts = sorted(env.ends)
    starts = set(env.ends)
    if hooked:
        for kind in KINDS:
            env.sites[kind] = {base + off for off in sc.sites.get(kind, ())}
    # Discovery pass: lift_function adds the targets of branches that leave the lifted range to env.wanted.
    known = set(env.ends)
    pending = sorted(known)
    while pending:
        new = set()
        for entry in pending:
            _text, _n, bad, _pads = lift_function(env, entry, run_locals=False)
            assert not bad, (sc.name, hex(entry), bad)
            new.update(w for w in env.wanted if w not in known and base <= w < end)
        known |= new
        order = sorted(known)
        for w in new:
            i = bisect.bisect_right(order, w)
            env.ends[w] = order[i] if i < len(order) else end
        env.starts = sorted(env.ends)
        pending = sorted(new)
    # Same non-ABI set as lift_module: discovered entries, midhook entries and entry-hook entries are reached by a
    # branch inside a guest function, not by an ABI call, so tregs syncs its locals around calls to them.
    env.nonabi = frozenset((known - starts) | set(env.sites['midhook']) | set(env.sites['entryhook']))
    texts = {}
    for entry in sorted(known):
        text, _n, bad, _pads = lift_function(env, entry)
        assert not bad, (sc.name, hex(entry), bad)
        if 'flags' in opt or (reg_locals == 'exact' and entry not in env.nonabi):
            assert 'NxFlags gf = ' in text, ('the optimizer skipped a fixture function', sc.name, hex(entry), text[:400])
        texts[entry] = text
    return [(entry, texts[entry]) for entry in sorted(texts)]


HARNESS_HEAD = r'''// generated by recomp/tests/test_site_behavior.py
#include <nxrecomp/cxx.h>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>

static uint8_t g_mem[256];
struct Hit {
    int kind;                                  // 0 inline, 1 midhook, 2 entryhook
    uint64_t addr;
    uint64_t x0, x1, x2, x3, x9, x10;          // the guest state the hook sees
    unsigned n, z, c, v;
};
static Hit g_hit[4096];
static int g_nhits;
static int g_stop_kind = -1, g_stop_seen, g_stop_nth;   // the g_stop_nth call of (kind, addr) returns 1 (handled)
static uint64_t g_stop_addr;
static int g_mod_kind = -1;                             // calls of (kind, addr) add g_mod_add to x10 after recording
static uint64_t g_mod_addr, g_mod_add;

// The runtime-provided functions of ctx.h (a stub: nothing in these cases may reach one).
extern "C" {
void call_indirect(Ctx *, uint64_t a) { std::printf("fatal call_indirect %llx\n", (unsigned long long)a); std::exit(90); }
void host_import(Ctx *, uint32_t) { std::printf("fatal host_import\n"); std::exit(91); }
void guest_trap(const char *w, uint64_t a) { std::printf("fatal guest_trap %s %llx\n", w, (unsigned long long)a); std::exit(92); }
void guest_unimpl(uint64_t a, uint32_t w, const char *s) { std::printf("fatal guest_unimpl %llx %08x %s\n", (unsigned long long)a, w, s); std::exit(93); }
void guest_svc(Ctx *, uint32_t) { std::printf("fatal guest_svc\n"); std::exit(94); }
uint64_t guest_mrs(Ctx *, uint32_t) { std::printf("fatal guest_mrs\n"); std::exit(95); return 0; }
void guest_msr(Ctx *, uint32_t, uint64_t) { std::printf("fatal guest_msr\n"); std::exit(95); }
void stx_diag(Ctx *, uint64_t, uint64_t, uint64_t, uint64_t, int) {}
void nx_catch_call(Ctx *, void (*)(Ctx *, uint64_t)) { std::printf("fatal nx_catch_call\n"); std::exit(96); }
}

static int site_hit(Ctx *c, int kind, uint64_t addr) {
    if (g_nhits < 4096) {
        Hit &h = g_hit[g_nhits++];
        h.kind = kind; h.addr = addr;
        h.x0 = c->x[0]; h.x1 = c->x[1]; h.x2 = c->x[2]; h.x3 = c->x[3]; h.x9 = c->x[9]; h.x10 = c->x[10];
        h.n = c->N; h.z = c->Z; h.c = c->C; h.v = c->V;
    }
    if (kind == g_stop_kind && addr == g_stop_addr && ++g_stop_seen == g_stop_nth) return 1;
    if (kind == g_mod_kind && addr == g_mod_addr) c->x[10] += g_mod_add;
    return 0;
}

// Site hooks: recorded in call order; 0 = not handled, the lifted function continues.
extern "C" {
void nx_site_inline(Ctx *c, uint64_t addr) { site_hit(c, 0, addr); }
int nx_site_midhook(Ctx *c, uint64_t addr) { return site_hit(c, 1, addr); }
int nx_hook_entry(Ctx *c, uint64_t addr) { return site_hit(c, 2, addr); }
}
'''

HARNESS_RUN = r'''
static void run_case(const char *name, uint64_t base, void (*fn)(Ctx *), int stop_kind, uint64_t stop_addr, int stop_nth,
                     int mod_kind, uint64_t mod_addr, uint64_t mod_add, uint64_t x1_seed) {
    Ctx c;
    std::memset(&c, 0, sizeof c);
    for (int i = 0; i < 256; i++) g_mem[i] = (uint8_t)(i * 7 + 3);
    c.x[9] = (uint64_t)(uintptr_t)g_mem;          // fixture memory pointer
    c.x[1] = x1_seed;                             // loop count seed (cases that loop set their own too)
    c.x[2] = 0;                                   // accumulator
    c.x[10] = 0;                                  // accumulator (a register tregs keeps in a local)
    c.x[5] = 0x0123456789abcdefULL;               // an untouched register, compared like the others
    for (int i = 0; i < 32; i++) {                // distinct vector registers, compared like the others
        c.v[i].d[0] = 0x1000000000000000ULL + (uint64_t)i;
        c.v[i].d[1] = 0x2000000000000000ULL + (uint64_t)i * 3;
    }
    c.N = 0; c.Z = 1; c.C = 1; c.V = 0;           // initial flags (sites must keep them until code writes them)
    c.tpidr = 0x1111222233334444ULL;
    c.tpidrro = 0x5555666677778888ULL;
    g_nhits = 0;
    g_stop_kind = stop_kind; g_stop_addr = stop_addr; g_stop_nth = stop_nth; g_stop_seen = 0;
    g_mod_kind = mod_kind; g_mod_addr = mod_addr; g_mod_add = mod_add;
    fn(&c);
    std::printf("CASE %s\n", name);
    for (int i = 0; i < 32; i++) std::printf("X %d %016llx\n", i, (unsigned long long)c.x[i]);
    for (int i = 0; i < 32; i++)
        std::printf("V %d %016llx%016llx\n", i, (unsigned long long)c.v[i].d[1], (unsigned long long)c.v[i].d[0]);
    std::printf("NZCV %u%u%u%u\n", c.N, c.Z, c.C, c.V);
    std::printf("TPIDR %llx %llx\n", (unsigned long long)c.tpidr, (unsigned long long)c.tpidrro);
    std::printf("MEM ");
    for (int i = 0; i < 64; i++) std::printf("%02x", g_mem[i]);
    std::printf("\n");
    for (int i = 0; i < g_nhits; i++) {
        const Hit &h = g_hit[i];
        std::printf("HIT %d %llu %016llx %016llx %016llx %016llx %016llx %016llx %u%u%u%u\n", h.kind,
                    (unsigned long long)(h.addr - base), (unsigned long long)h.x0, (unsigned long long)h.x1,
                    (unsigned long long)h.x2, (unsigned long long)h.x3, (unsigned long long)h.x9,
                    (unsigned long long)h.x10, h.n, h.z, h.c, h.v);
    }
}
'''


def build_source(scs):
    """Generate the harness: every scenario x optimization level x unmodified/hooked, plus the modify (a hook writes
    x10), handled (a midhook or entry hook returns 1) and split midhook piece cases."""
    cases = []
    decls, defs = [], []
    next_base = [ENTRY_OFFSET]

    def add_lift(sc, opt, hooked, entry_offsets=(0,), reg_locals='off'):
        base = next_base[0]
        next_base[0] += 0x10000
        for entry, text in lift_case(sc, base, opt, hooked, entry_offsets, reg_locals):
            decls.append('void f_%x(Ctx *__restrict NX_NOESC c);' % entry)
            defs.append(text)
        return base

    def add_case(name, base, entry, stop_kind=-1, stop_addr=0, stop_nth=0, mod_kind=-1, mod_addr=0, mod_add=0, x1_seed=5):
        cases.append((name, base, entry, stop_kind, stop_addr, stop_nth, mod_kind, mod_addr, mod_add, x1_seed))

    by_name = {sc.name: sc for sc in scs}
    base_of = {}
    for sc in scs:
        for opt_name, opt, mode in OPTS:
            for hooked in (False, True):
                base = add_lift(sc, opt, hooked, reg_locals=mode)
                base_of[(sc.name, opt_name, hooked)] = base
                add_case('%s/%s/%s' % (sc.name, opt_name, 'hooked' if hooked else 'unmodified'), base, base)

    sc = by_name['flags_across_hook']
    for opt_name, _opt, _mode in OPTS:
        base = base_of[(sc.name, opt_name, True)]
        add_case('%s/%s/modify' % (sc.name, opt_name), base, base, mod_kind=STUB_IDS['inline'], mod_addr=base + 0x08, mod_add=100)

    sc = by_name['handled_midhook_in_loop']
    for opt_name, _opt, _mode in OPTS:
        base = base_of[(sc.name, opt_name, True)]
        add_case('%s/%s/handled' % (sc.name, opt_name), base, base, stop_kind=STUB_IDS['midhook'],
                 stop_addr=base + 0x04, stop_nth=3)

    sc = by_name['while_loop_boundaries']
    for opt_name, _opt, _mode in OPTS:
        base = base_of[(sc.name, opt_name, True)]
        add_case('%s/%s/entryhandled' % (sc.name, opt_name), base, base, stop_kind=STUB_IDS['entryhook'],
                 stop_addr=base + 0x00, stop_nth=1)

    # A split midhook piece (entry at its midhook address 0x0c) against the unmodified lift of the same piece; the
    # loop starts with x1 = 2 and x3 = 0, so the piece enters the body without the function's movz/ldr preamble.
    sc = by_name['hooks_inside_loop']
    for opt_name, opt, mode in OPTS:
        hbase = base_of[(sc.name, opt_name, True)]
        rbase = add_lift(sc, opt, False, entry_offsets=(0x0c,), reg_locals=mode)
        add_case('%s/%s/piece' % (sc.name, opt_name), hbase, hbase + 0x0c, x1_seed=2)
        add_case('%s/%s/piece_ref' % (sc.name, opt_name), rbase, rbase + 0x0c, x1_seed=2)

    src = [HARNESS_HEAD, '\n'.join(decls), '\n\n'.join(defs), HARNESS_RUN, 'int main() {']
    for name, base, entry, stop_kind, stop_addr, stop_nth, mod_kind, mod_addr, mod_add, x1_seed in cases:
        src.append('    run_case("%s", 0x%xULL, f_%x, %d, 0x%xULL, %d, %d, 0x%xULL, 0x%xULL, 0x%xULL);'
                   % (name, base, entry, stop_kind, stop_addr, stop_nth, mod_kind, mod_addr, mod_add, x1_seed))
    src.append('    return 0;\n}')
    return '\n'.join(src) + '\n', cases


def compile_and_run(source, workdir):
    """Compile the generated harness with the host C++20 compiler and run it; returns its stdout."""
    workdir = pathlib.Path(workdir)
    cpp, exe = workdir / 'cases.cpp', workdir / 'cases.exe'
    cpp.write_text(source, encoding='utf-8')
    if os.name == 'nt':
        nx_env = ROOT / 'scripts' / 'nx_env.cmd'
        if not nx_env.exists():
            raise unittest.SkipTest('no compiler: %s is missing' % nx_env)
        args = ['clang-cl', '/nologo', '/std:c++20', '/EHsc', '/O2', '/w', '/GS-',
                '/I', str(INCLUDE), str(cpp), '/Fe:' + str(exe)]
        cmd = 'cmd /c "' + subprocess.list2cmdline([str(nx_env)] + args) + '"'
        r = subprocess.run(cmd, cwd=str(workdir), capture_output=True, text=True)
    else:
        tool = next((shutil.which(c) for c in ('c++', 'clang++', 'g++') if shutil.which(c)), None)
        if tool is None:
            raise unittest.SkipTest('no compiler: install c++ / clang++ / g++')
        r = subprocess.run([tool, '-std=c++20', '-O2', '-w', '-I', str(INCLUDE), str(cpp), '-o', str(exe)],
                           cwd=str(workdir), capture_output=True, text=True)
    if r.returncode != 0:
        raise AssertionError('compiling the lifted hook-site cases failed:\n' + (r.stdout + r.stderr)[-4000:])
    try:
        run = subprocess.run([str(exe)], capture_output=True, text=True, timeout=30)
    except subprocess.TimeoutExpired:
        raise AssertionError('the lifted hook-site cases did not finish in 30 s (an endless loop in one of them)')
    if run.returncode != 0:
        raise AssertionError('running the lifted hook-site cases failed (exit %d):\n%s' % (run.returncode, run.stdout[-2000:]))
    return run.stdout


def parse_results(output):
    results, cur = {}, None
    for line in output.splitlines():
        p = line.split()
        if not p:
            continue
        if p[0] == 'CASE':
            cur = results.setdefault(' '.join(p[1:]), {'x': [], 'v': [], 'hits': []})
        elif p[0] == 'X':
            cur['x'].append(p[2])
        elif p[0] == 'V':
            cur['v'].append(p[2])
        elif p[0] == 'NZCV':
            cur['nzcv'] = p[1]
        elif p[0] == 'TPIDR':
            cur['tpidr'] = (p[1], p[2])
        elif p[0] == 'MEM':
            cur['mem'] = p[1]
        elif p[0] == 'HIT':
            cur['hits'].append({'kind': int(p[1]), 'off': int(p[2]), 'x0': p[3], 'x1': p[4], 'x2': p[5],
                                'x3': p[6], 'x9': p[7], 'x10': p[8], 'nzcv': p[9]})
        elif p[0] == 'fatal':
            raise AssertionError('stub runtime: ' + line)
    return results


def hex64(v):
    return '%016x' % v


class SiteBehaviourTest(unittest.TestCase):
    """Every scenario x optimization level: hooked lift == unmodified lift, and every hook runs when its instruction does."""

    @classmethod
    def setUpClass(cls):
        cls.scs = scenarios()
        src, cases = build_source(cls.scs)
        with tempfile.TemporaryDirectory(prefix='nxsite_') as td:
            cls.results = parse_results(compile_and_run(src, td))
        cls.cases = {c[0]: c for c in cases}

    def state(self, name):
        r = self.results[name]
        return {'x': r['x'], 'v': r['v'], 'nzcv': r['nzcv'], 'tpidr': r['tpidr'], 'mem': r['mem']}

    def assertSameState(self, a, b, opt, msg=None):
        """The context and memory two runs leave, under the contract of the optimization mode: opt.py leaves NZCV
        undefined at a return in `flags` mode, and tregs does not store the caller-saved temporaries x8..x17 at a
        return (they are dead there by the ABI; the hook callouts see them synced, which the tests check directly)."""
        sa, sb = self.state(a), self.state(b)
        if 'flags' in opt:
            sa.pop('nzcv')
            sb.pop('nzcv')
        if 'tregs' in opt:
            sa['x'] = [v for i, v in enumerate(sa['x']) if not 8 <= i <= 17]
            sb['x'] = [v for i, v in enumerate(sb['x']) if not 8 <= i <= 17]
        self.assertEqual(sa, sb, msg)

    def hits(self, name):
        return self.results[name]['hits']

    def trace(self, name):
        return [(KIND_NAMES[h['kind']], h['off']) for h in self.hits(name)]

    def test_every_case_ran(self):
        self.assertEqual(len(self.results), len(self.cases), sorted(set(self.cases) - set(self.results)))

    def test_hooked_matches_unmodified_at_every_optimization_level(self):
        """The hooked lift ends in exactly the unmodified lift's registers, flags, TPIDR and memory."""
        for sc in self.scs:
            for opt_name, opt, _mode in OPTS:
                plain_name = '%s/%s/unmodified' % (sc.name, opt_name)
                hooked_name = '%s/%s/hooked' % (sc.name, opt_name)
                with self.subTest(scenario=sc.name, opt=opt_name):
                    self.assertSameState(hooked_name, plain_name, opt)
                    self.assertEqual(self.hits(plain_name), [], 'the unmodified lift calls no hook')

    def test_hook_traces_match_execution(self):
        """Each hook runs once per execution of its instruction, in address order, in the hooked lift only."""
        for sc in self.scs:
            for opt_name, _opt, _mode in OPTS:
                name = '%s/%s/hooked' % (sc.name, opt_name)
                with self.subTest(scenario=sc.name, opt=opt_name):
                    self.assertEqual(self.trace(name), sc.trace)
                    r = self.results[name]
                    for h in self.hits(name):
                        self.assertEqual(h['x9'], r['x'][9], 'a hook sees the live memory pointer register')

    def test_hooks_see_the_guest_state(self):
        """A hook callout sees the current x1, x10 and NZCV: flags and tregs locals are stored before the call."""
        for opt_name, _opt, _mode in OPTS:
            name = 'flags_across_hook/%s/hooked' % opt_name
            with self.subTest(opt=opt_name):
                r = self.results[name]
                hits = self.hits(name)
                self.assertEqual(self.trace(name), [('inline', 0x08), ('midhook', 0x08)] * 4)
                for k, h in enumerate(hits):
                    it = k // 2
                    self.assertEqual(h['x1'], hex64(3 - it), hits)                # result of subs x1, x1, #1
                    self.assertEqual(h['x10'], hex64(3 * it), hits)               # 3 per completed iteration
                    self.assertEqual(h['nzcv'], '0010' if it < 3 else '0110', h)  # Z set only when x1 reaches 0
                self.assertEqual((r['x'][0], r['x'][10], r['x'][1], r['nzcv']),
                                 (hex64(12), hex64(12), hex64(0), '0110'))

    def test_a_hook_write_reaches_the_lifted_code(self):
        """The inline hook adds 100 to x10 at every call; the midhook and the next iteration must see it."""
        for opt_name, _opt, _mode in OPTS:
            name = 'flags_across_hook/%s/modify' % opt_name
            with self.subTest(opt=opt_name):
                r = self.results[name]
                self.assertEqual(self.trace(name), [('inline', 0x08), ('midhook', 0x08)] * 4)
                for k, h in enumerate(self.hits(name)):
                    it, after_inline = divmod(k, 2)
                    self.assertEqual(h['x10'], hex64(103 * it + (100 if after_inline else 0)), self.hits(name))
                    self.assertEqual(h['x1'], hex64(3 - it))
                    self.assertEqual(h['nzcv'], '0010' if it < 3 else '0110')
                self.assertEqual((r['x'][0], r['x'][10], r['mem']), (hex64(412), hex64(412), INITIAL_MEM))

    def test_midhook_piece_matches_the_unmodified_lift_of_the_same_instructions(self):
        """The f_<mid> piece of the loop (with its discovered header entry) runs like the unmodified lift of the
        same instructions; its hooks see x10 across the branch to the discovered entry (tregs non-ABI sync)."""
        for opt_name, opt, _mode in OPTS:
            name = 'hooks_inside_loop/%s/piece' % opt_name
            ref = 'hooks_inside_loop/%s/piece_ref' % opt_name
            with self.subTest(opt=opt_name):
                self.assertSameState(name, ref, opt)
                self.assertEqual(self.hits(ref), [], 'the unmodified piece calls no hook')
                self.assertEqual(self.trace(name), [('midhook', 0x0c), ('inline', 0x10), ('midhook', 0x18)] * 2)
                self.assertEqual([h['x10'] for h in self.hits(name)], [hex64(v) for v in (0, 0, 3, 3, 3, 6)])
                r = self.results[name]
                self.assertEqual((r['x'][0], r['x'][10], r['x'][1]), (hex64(2), hex64(6), hex64(0)))
                self.assertEqual(r['mem'][:16], '02' + '00' * 7)

    def test_a_handled_midhook_ends_the_lifted_function_at_that_check(self):
        """A midhook that returns 1 ends the function right there: state as the hook saw it, no later hook runs."""
        for opt_name, _opt, _mode in OPTS:
            name = 'handled_midhook_in_loop/%s/handled' % opt_name
            with self.subTest(opt=opt_name):
                r = self.results[name]
                hits = self.hits(name)
                self.assertEqual(self.trace(name), [('midhook', 0x04), ('inline', 0x08)] * 2 + [('midhook', 0x04)])
                self.assertEqual((hits[-1]['x1'], hits[-1]['x10'], hits[-1]['nzcv']), (hex64(3), hex64(6), '0010'))
                self.assertEqual((r['x'][0], r['x'][1], r['x'][10]), (hex64(0), hex64(3), hex64(6)))
                self.assertEqual((r['nzcv'], r['mem'], r['tpidr'], r['x'][5]),
                                 ('0010', INITIAL_MEM, INITIAL_TPIDR, INITIAL_X5))
                full = self.results['handled_midhook_in_loop/%s/hooked' % opt_name]
                self.assertEqual((full['x'][0], full['x'][10], full['x'][1]), (hex64(15), hex64(15), hex64(0)))

    def test_a_handled_entry_hook_stops_before_the_first_instruction(self):
        """An entry hook that returns 1 ends the function before its first instruction runs; the context is untouched."""
        for opt_name, _opt, _mode in OPTS:
            name = 'while_loop_boundaries/%s/entryhandled' % opt_name
            with self.subTest(opt=opt_name):
                r = self.results[name]
                hits = self.hits(name)
                self.assertEqual(self.trace(name), [('entryhook', 0x00)])
                self.assertEqual((hits[0]['x1'], hits[0]['nzcv']), (hex64(5), '0110'))
                self.assertEqual(r['x'][1], hex64(5), 'x1 is the seed: movz x1, 3 at 0x00 did not run')
                self.assertEqual((r['x'][0], r['x'][2], r['x'][10]), (hex64(0), hex64(0), hex64(0)))
                self.assertEqual((r['nzcv'], r['mem'], r['tpidr'], r['x'][5]),
                                 ('0110', INITIAL_MEM, INITIAL_TPIDR, INITIAL_X5))
                full = self.results['while_loop_boundaries/%s/hooked' % opt_name]
                self.assertEqual((full['x'][0], full['x'][1], full['x'][2]), (hex64(6), hex64(0), hex64(6)))

    def test_fixture_states_are_not_trivial(self):
        """The scenarios must actually compute a result (x0) and write memory, or the comparison proves nothing."""
        seen_x0, seen_mem = set(), set()
        for sc in self.scs:
            for opt_name, _opt, _mode in OPTS:
                r = self.results['%s/%s/hooked' % (sc.name, opt_name)]
                seen_x0.add(r['x'][0])
                seen_mem.add(r['mem'])
        self.assertGreater(len(seen_x0), 1, 'fixtures produce more than one distinct result')
        self.assertGreater(len(seen_mem), 1, 'fixtures write different memory states')


if __name__ == '__main__':
    unittest.main()
