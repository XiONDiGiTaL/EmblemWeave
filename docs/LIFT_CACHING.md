# Lift Caching

The lift (`recomp/scripts/build_game.cmd fortunesweave` → `python -m nxrecomp lift`) is the first stage of a game build and the
expensive one: it reads the module, finds every function, translates it to C++ and writes the shards that CMake then compiles.
The lifter now keeps its results in a content-addressed cache, so an unchanged half of a lift is restored instead of recomputed.
This document records the cache design and invalidation rules. The measurements below are a historical Windows 11 reference snapshot, not a current performance baseline; see [Performance](PERFORMANCE.md) for maintained cross-platform measurements.

## What was there before

Ninja already skipped a lift whose inputs had not changed, and the lifter already wrote a shard only when its text differed
(`_write_if_changed`, so `c_056.cpp` keeps its timestamp and its object stays valid). That made a **no-change** build free, but
every input change relifted the **whole module**: adding one `entryhook` line to `main.sites` cost a full branch-target scan and
a full re-emission of 6.7 M instruction words, ~155 s for `main`, before one translation unit recompiled.

## Design

`nxrecomp/liftcache.py` caches the two halves of `lift_module` separately.

### Discovery

Discovery lifts every function once to find branch targets that are not listed entries. Its result (the function list and each
function's exact end) depends only on:

* the module bytes (SHA-256 of the input),
* the nxrecomp code (SHA-256 over every `.py` of the package: a different lifter must never reuse another's text),
* the game configuration (module base/name/index, extra entries, `opt`, `optnone_insns`, `inline_replace`, `overrides`,
  `inline_edges`),
* the instruction patches (a patched word can add or remove a branch target),
* the `midhook` addresses (the only site kind that creates a function entry).

An `entryhook`, `inline`, `noinline`, `dynimm` or `jtable` line does **not** change which functions exist, so adding a hook never
repeats the scan.

### Shards

Each shard's text is keyed by a witness of every function in it:

* the function's instruction words **after patches**, and its extent,
* whether its end is a listed function (the fall-through case),
* every site mark (`inline`, `midhook`, `dynimm`, `entryhook`, `noinline`, `jtable`) inside it,
* the landing pads, jump tables and indirect tail branches inside it,
* whether it is a catch entry, and its hot-section rank,
* for a caller in `GameConfig.inline_edges`, the witness of each callee it carries a `fi_<callee>` copy of.

Two functions with the same witness lift to the same text under the same module fingerprint. A hook on one function therefore
changes one shard key; the other 152 shards are restored from the cache. Shard assignment (address order, balanced by instruction
count) is unchanged by a site, so boundaries do not shift.

The process count (`--jobs`, `WEAVECORE_LIFT_JOBS`, `NX_LIFT_JOBS`) is not part of any key: the output does not depend on it.

### Storage and safety

* Entries live in `<outdir>/.liftcache/` (`work/lift/fortunesweave/<module>/.liftcache`), beside the sources they produce, so they are
  removed with the build tree. `--lift-cache DIR` moves them; `--no-lift-cache` (or `NXRECOMP_LIFT_CACHE=0`) disables reuse and
  keeps the full rebuild path.
* Every entry carries a magic line, its body length and its SHA-256. A truncated, edited or unreadable entry is **deleted and
  recomputed**, never used: an interrupted lift cannot poison the next one.
* Writes go to a temporary name and are moved into place, so a killed lift leaves either the old entry or none. A replace
  that fails because another build has the destination open is retried briefly, then given up: a lost write costs the next
  lift a recomputation, never correctness.
* A cache directory that cannot be created or written (read-only tree, a file in the way, a full disk) disables reuse with
  one diagnostic line and the lift continues; the cache is never allowed to fail a build.
* Least-recently-used pruning keeps 500 entries per module (about three generations of `main`). Deleting the directory is always
  safe.
* Both hits and misses are logged per module: `lift cache: discovery reused, 152/153 shards reused, 1 lifted`.

## Verification

A cached lift must write exactly what a clean lift writes. Checked with `diff -r` between a cached run and `--no-lift-cache`:

| Scenario | Compared trees | Result |
|----------|----------------|--------|
| Same inputs, cache cold | fresh lift vs the clean reference | identical |
| Same inputs, cache warm, fresh output directory | restored vs clean | identical |
| One `entryhook` added | 152 shards restored + 1 lifted vs clean | identical (only `c_056.cpp` differs from the stock lift) |
| One `midhook` added (splits a function) | discovery recomputed + 1 shard lifted vs clean | identical |
| Lifter sources changed | cold cache through CMake: 153 shards lifted | **0 files rewritten**: no recompiles |

`recomp/tests/test_liftcache.py` pins the key discipline (what a key covers, and that an entryhook does not invalidate discovery)
and the failure handling (truncated, edited and foreign entries are dropped; an unwritable cache disables itself; concurrent
writers and readers do not corrupt or lose an entry). The former clean-room build report has been retired; this page keeps
the cache-specific invalidation matrix, while [Performance](PERFORMANCE.md) carries the maintained performance evidence.

## Measurements

Machine: 16 logical cores, Windows 11, `NX_JOBS=12`, lift `--jobs 10`. Wall clock, `main` (6.7 M instruction words, 153 shards,
90 556 functions) unless stated. Raw logs were kept from the runs that produced these figures; the CMake figures are whole
`build_game.cmd fortunesweave` invocations (configure + lift + compile + archive).

| Scenario | Before | After | Notes |
|----------|--------|-------|-------|
| No-change build | 10 s | **1.0 s** | the CMake configure pass is skipped when its input fingerprint is unchanged, and a `ninja -n` dry run with no work ends the build before the MSVC environment is set up |
| Full lift, `main`, cold cache | 155 s | 145–155 s | discovery ~73 s, emission ~72 s; the first build pays this once |
| Full lift, all six modules, cold cache | ~230 s | 233 s | 0 source files rewritten, so no recompiles |
| Full lift, `main`, warm cache | 155 s | **11 s** | discovery reused, 153/153 shards restored |
| `entryhook` change, lift only | 154 s | **19 s** | 152/153 shards reused, 1 lifted |
| `entryhook` change, whole build | 150 s | **30 s** | both compile exactly one TU (`c_056.cpp`) and archive |
| `midhook` change, lift only | 138 s | 86 s | discovery correctly recomputed (73 s); 152 shards reused |
| Cache size, all modules | n/a | 598 MB | `main` 404 MB, `sdk` 135 MB, the rest 59 MB |

The remaining cost after a hook change is one shard's translation, one `clang-cl` compile of that shard and one `lib` archive.

## Related stages

* **Object caching** is sccache, wired through `recomp/cmake/clang-cl.cmake` (`CMAKE_C/CXX_COMPILER_LAUNCHER`, cache in
  `work/build/sccache`, 20 GB). `recomp/scripts/fetch_sccache.ps1` puts a pinned release in `tools/sccache` (verified by
  SHA-256, gitignored); `winget install Mozilla.sccache` works too. Without either, the build runs without object caching
  (`NX_SCCACHE-NOTFOUND`) rather than failing; `NX_NO_SCCACHE=1` turns it off for one build. It is verified working:
  a recompiled shard is a hit, but a second build tree is not, because the lifted source's absolute path is part of the
  key.
* **Game data** is already read in place: a `.nup` of stored files is served from the package, a `.nx` RomFS is read from its
  blocks, and only a zstd-packed package is written out once (`work/romfs-overlay`). There is no full RomFS copy on the normal
  path.
* **`apps/emblemweave/src/object_store.rs`** is a storage and accounting subsystem (`ObjectLiftStoreManager`), not part of the
  compiler or linker path; the lift reuse the build actually performs is the one in this document. The object store still
  records build artifacts for the storage manager's accounting and cleanup.
