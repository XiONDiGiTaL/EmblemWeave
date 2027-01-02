# A1 register and NZCV locals (`reg_locals`)

Status: Phase 0 (contract and observer rules) and Phase 1 (`exact` mode) are implemented. `aapcs` and `lean` are
recognized mode names but are reserved for later phases; in this phase they run the same full-sync behavior as
`exact`. `fortunesweave` still uses `GameConfig.reg_locals = 'off'`. The old eager modes in `nxrecomp/opt.py` (`xregs`,
`vregs`, `tregs`, `fuse`) stay off.

## Contract

A lifted function with locals enabled keeps named guest X registers (`x0`..`x30`, and `x31` when it is SP) in C++
locals `gxN`, and keeps the four NZCV flags in one `NxFlags gf` local. V registers stay in `Ctx`. `vstore` stays as
it is.

`Ctx` is exact at every escape. Between escapes it is only a hint for crash and freeze reports. The exact pass
loads a local lazily at its first read or write, keeps a dirty bit for a value that may differ from `Ctx`, and
stores every dirty local and the flags before an escape. At joins, a local is valid only when every incoming path
has it; a dirty value that is not valid on every path is stored on the incoming edge that has it. The static
verifier checks the emitted C++ before the lift accepts it.

Escapes are:

- direct calls, tail calls, `call_indirect`, `host_import`;
- `guest_svc`, `guest_mrs`, `guest_msr`;
- `nx_site_inline`, `nx_site_midhook`, `nx_hook_entry`;
- `nx_catch_call`, catch wrappers, and landing pads (`u_<entry>` resume paths);
- `nx_checkpoint_site` (entry and call-return polls);
- trap and unimpl calls (`guest_trap`, `guest_unimpl`);
- every return, including conditional returns and dispatch-switch returns.

Opaque cases fall back to the current `opt.py` path (`flags` and `vstore` only; old register modes stay off):
`plain` or mod-patched functions, `inline_replace` bodies, non-ABI entries (discovered branch pieces, hook entries),
unknown context helpers, computed register indexing (`c->x[expr]`), and unresolved dispatch. The fallback never
guesses through an opaque shape.

Checkpoint polls need a full sync because `execution.cpp` captures all of `Ctx` at a parked poll. The exact pass
implements that full sync at `nx_checkpoint_site`, but until the checkpoint tests pass in locals modes,
`GameConfig.checkpoint = True` forces `off` at resolution time and logs the reason.

Diagnostics become approximate between escapes. `diag_posix.cpp` and `watchdog.cpp` read `Ctx` from stopped or
faulting threads; in locals modes the X-register values and the guest LR/SP/FP samples in those reports are hints,
not architectural truth. Crash and freeze handling must not use them to resume execution. Human-readable
"approximate" labels in those reports are deferred to a later phase; Phase 0 records the contract.

## Modes and resolution

`GameConfig.reg_locals` accepts `off`, `exact`, `aapcs`, `lean`. Resolution order is:

1. `--locals` on `nxrecomp lift` (and on `oracle/e2e/run_e2e.py`);
2. `NXRECOMP_LOCALS`;
3. `GameConfig.reg_locals`;
4. `off`.

Unknown values are rejected with an error. `--locals` in `run_e2e.py` also sets `NXRECOMP_LOCALS` for the lift and
build subprocesses so the comparison mode and the lifted mode cannot disagree.

| Mode | X registers | NZCV flags |
|---|---|---|
| `off` | Current output. No new pass. | Current `opt.py` path. Default. |
| `exact` | Lazy locals; full store before every escape; reload on first use after a call. No ABI assumptions. | Stored at every escape and call, loaded after escapes before a read. |
| `aapcs` | Reserved for a later phase; currently behaves as `exact`. | Reserved; currently as `exact`. |
| `lean` | Reserved for a later phase; currently behaves as `exact`. | Reserved; currently as `exact`. |

Fallback rules:

- **Function fallback:** a function the exact pass cannot parse or prove safe keeps the current `opt.py` output
  (`flags` and `vstore`). The lift logs the entry address, count, and reason.
- **Opaque calls:** calls to `plain`, hooked, non-ABI, `inline_replace`, unknown, or unresolved indirect targets
  keep a full X/NZCV sync.
- **Strict verifier:** a failed static verifier raises `LocalsError` and fails the lift. It never ships a silently
  downgraded mode.
- **Cache:** cache corruption recomputes the lift. `--no-lift-cache` gives identical output to a cached lift.
  Mode, effective mode, and checkpoint flag are part of the module fingerprint; shard cache entries store locals
  metadata.
- **Rollback:** set `GameConfig.reg_locals = 'off'` or `NXRECOMP_LOCALS=off` and rebuild. `Ctx` layout, saves, and
  the runtime ABI do not change.

## Exact pass details (Phase 1)

`recomp/nxrecomp/locals.py` splits lifted text into nodes and edges like `opt.Func`: `c->fn`, the `rp` switch,
landing pads, checkpoint polls, dispatch switches, labels, and comments stay in place. It supports:

- forward dataflow with two facts per named X register (valid on every path; dirty) and one flag-dirty fact;
- lazy loads at the first read or write, dirty stores before every escape, and edge stores/loads at joins;
- packed `NxFlags gf` with `cxx.h` helpers (`adds64(&gf, ...)`, `cond(&gf, ...)`, `get_nzcv(&gf)`);
- direct and tail calls, `call_indirect` arguments, `host_import`, `guest_svc`, `guest_msr` arguments, and
  `guest_mrs` assignments (preserving the MRS result and full sync around it); a tail call that is immediately
  followed by `return` stores the exact state before the call and returns the callee's exact `Ctx` directly, with
  no post-call reload/store, so the host compiler can tail-call optimize it;
- hook sites, inline sites, `nx_hook_entry` pre-lines, checkpoint sites (including `!rp` forms), catch wrappers,
  `if (rp) switch` landing/resume pads, dispatch switches, and jump-table switches;
- `&c->x[n]` as a possible write; computed `c->x[expr]` skips the function;
- exclusive monitor helpers (`ldxr`/`stxr`/`ldxp`/`stxp`, `clrex`, `ldxp128`, `stxp32/64`, `stx8/16/32/64`) and
  V register code, which stay in `Ctx` but may read/write X operands rewritten to locals;
- `vstore` preprocessing before locals analysis.

Discovery (`_worker_scan`) skips the pass (`lift_function(..., run_locals=False)`). Shard emission runs it, and
`inline_copy` restores the outer metadata list so copies do not double-count functions. The log reports rewritten
and skipped/fallback counts, reasons, and skipped entry addresses.

The static verifier (`locals.verify(text)`) checks emitted C++: every escape stores every dirty local and the flags,
every read has a valid local, no old eager mode is active, flag loads follow escapes, landing-pad edges store flags,
and raw `Ctx` X/NZCV accesses do not appear outside load/store forms (including inside `call_indirect` and
`guest_msr` arguments). `locals.optimize(..., strict=True)` raises `LocalsError` on a violation.

## Observer contract and runtime audit

Runtime code may read or write `Ctx` only at the boundaries below. Each boundary is an escape for generated code.

| Runtime file | What it does with `Ctx` | Contract |
|---|---|---|
| `runtime/src/core/hooks.cpp` | `nx_site_inline`, `nx_site_midhook`, `nx_hook_entry` invoke mod hooks with `Ctx`; hooks read/write X registers, NZCV, and memory. | Full X/NZCV sync before the call; reload after if execution continues. Entry hooks run before locals initialize. |
| `runtime/src/core/abi_glue.cpp` | `call_indirect` dispatches a guest call; `host_import` updates `in_import`/`import_from` from `c->x[30]` and dispatches; `guest_svc` enters the SVC dispatcher; `guest_mrs`/`guest_msr` read/write system registers and log `c->fn`; `guest_trap`/`guest_unimpl` stop execution; `stx_diag` updates `c->ex_fail` and reads `c->fn`. | Full sync at calls, imports, SVC, MRS/MSR, and traps. `stx_diag` is an exclusive-monitor diagnostic helper; it does not observe guest X/NZCV. |
| `runtime/src/core/execution.cpp` | `nx_checkpoint_poll` captures the full `Ctx` (plus guest memory and unwind state) when a thread parks at a checkpoint poll. | `nx_checkpoint_site` is a full-sync escape. Checkpoint modules currently force `reg_locals = off`. |
| `runtime/src/eh/catch_call.cpp`, `runtime/src/eh/unwind.cpp` | `nx_catch_call` reads `c->x[31]` as the catch frame key and calls `body(c, pad)`; the unwinder restores callee-saved X registers and SP, sets `x0`/`x1`, and lands at a pad. | The catch wrapper (`f_<entry>` calling `nx_catch_call` or `u_<entry>`) and every landing pad entry require an exact `Ctx`; the lifted body resumes with fresh locals at the pad. |
| `runtime/src/diag/diag_posix.cpp` | Signal reports read `c->fn`, `x30`, `x31`, `x0`..`x3`, `x8`, `x19`..`x21`, `x29` from the thread's registered `Ctx`. | Diagnostic only; values are hints between escapes. Do not use them for recovery. Labels are deferred to a later phase. |
| `runtime/src/diag/watchdog.cpp` | Freeze/watchdog report reads `lr(c)`, `sp(c)`, `fp(c)` from the registered `Ctx` and reports guest `lr`/`sp`/`fp`. | Diagnostic only; hint between escapes. Labels are deferred to a later phase. |
| `runtime/src/services/mods_dll.cpp` | Mod API calls (`api_call_guest`, frame hooks, function hooks) pass `Ctx` and read/write `c->x[0..7]` and results in `c->x[0]`. | Mods enter through hooks, imports, or explicit guest calls, which are escapes; full sync applies. |

The runtime does not read locals directly. No new `Ctx` fields or ABI changes are introduced by A1.

## Helper classification (`ctx.h` and `cxx.h`)

Categories: **pure** (no guest X/NZCV dependence and no `Ctx` guest-register access; guest memory/values only),
**flag writer**, **flag reader**, **register-address helper** (takes `Ctx*` for non-NZCV context fields or
register-block work; it does not need an X/NZCV sync itself, but generated X arguments are rewritten to locals), and
**escape** (can observe or change guest architectural state and needs a full sync).

### `ctx.h`

| Category | Helpers |
|---|---|
| pure | `rd8`, `rd16`, `rd32`, `rd64`, `wr8`, `wr16`, `wr32`, `wr64`, `rdv`, `wrv`, `vzero`, `ror32`, `ror64`, `bswap32`, `bswap64`, `rev32_64`, `rev16_32`, `rev16_64`, `clz32`, `clz64`, `cls32`, `cls64`, `rbit32`, `rbit64`, `umulh`, `smulh`, `sdiv32`, `sdiv64`, `f2s32`, `f2u32`, `f2s64`, `f2u64`, `nx_spin_hint` |
| flag writer | `adds64`, `adds32`, `logic64`, `logic32`, `set_nzcv`, `fcmp` |
| flag reader | `get_nzcv`, `cond` |
| register-address helper | `stx8`, `stx16`, `stx32`, `stx64`, `ldxp128`, `stxp32`, `stxp64`, `stx_diag` (exclusive monitor `ex_*` fields; `stx_diag` updates `ex_fail`/reads `fn`) |
| escape | `call_indirect`, `host_import`, `guest_trap`, `guest_unimpl`, `guest_svc`, `guest_mrs`, `guest_msr`, `nx_checkpoint_site`, `nx_checkpoint_poll`, `nx_site_inline`, `nx_site_midhook`, `nx_hook_entry`, `nx_catch_call` |

### `cxx.h`

| Category | Helpers |
|---|---|
| pure | `ld`, `st`, `ld_acq`, `st_rel`, `amo_minmax`, `barrier`, `bswap`, `crc32`, `ror64`, `ror32`, `asr64`, `asr32`, `udiv64`, `udiv32`, `sdiv64`, `sdiv32`, `umulh`, `smulh`, `rbit64`, `rbit32`, `rev16_64`, `rev16_32`, `rev32_64`, `f16_to_f32`, `f16_to_f32_ported`, `f32_to_f16`, `f32_to_f16_ported`, `fcvt_sat`, `round_away`, `round_even`, `is_snan`, `quiet`, `fmaxnm`, `fminnm`, `fmax_`, `fmin_`, `frsqrts`, `frecps`, `vzero`, `sat`, `to_neon`, `from_neon`, `aes_sbox`, `aes_inv_sbox`, `xtime`, `gmul`, `shift_rows`, `mix_columns`, `rol`, `ror`, `aese`, `aesd`, `aesmc`, `aesimc`, `sha1_rounds`, `sha1c`, `sha1p`, `sha1m`, `sha1h`, `sha1su0`, `sha1su1`, `sha256_hash`, `sha256h`, `sha256h2`, `sha256su0`, `sha256su1`, `clmul64`, `lane0_f`, `lane0_df`, `lane0_w`, `lane0_d`, `v_dd`, `hle_bytediff` |
| flag writer | `NxFlags` and `Ctx` overloads of `adds64`, `adds32`, `logic64`, `logic32`, `set_nzcv`, `fcmp`, `subs64`, `subs32` |
| flag reader | `NxFlags` and `Ctx` overloads of `get_nzcv`, `cond` |
| register-address helper | `ldxr`, `stxr`, `clrex`, `ldxp`, `stxp` (exclusive monitor `ex_*` fields); `hle_memmove`, `hle_memset`, `hle_strlen`, `hle_memcmp`, `hle_strcmp` (read/write `c->x`; only valid inside `inline_replace` bodies, otherwise the exact pass falls back) |
| escape / fallback | `nx_hle_zstd_multiframe` (external native routine), `nx_call_indirect` (call-like indirect dispatch). The exact pass does not parse either name as an emitted boundary; a function that contains one falls back as an unknown context helper so its full sync stays in the fallback output. |

## Verification commands

From `engine/weavecore`:

```text
python -m unittest discover -s recomp/tests -v
```

From `engine/weavecore/recomp`:

```text
python oracle/difftest/difftest.py all
python oracle/difftest/mutation.py
python oracle/e2e/run_e2e.py --locals exact
python oracle/hooks/test_hooks.py
python oracle/ka/run_ka.py
python scripts/oracle_sums.py check
```

The mode-aware e2e comparator allows no X, SP, V, NZCV, or memory differences in `exact`; `aapcs` and `lean` allow
NZCV differences only after the top-level return; `off` keeps the historical `NXRECOMP_OPT` allowances.
