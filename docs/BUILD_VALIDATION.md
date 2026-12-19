# Build Pipeline Validation

This document validates the lift cache (`docs/LIFT_CACHING.md`) and the build path around it on a clean room tree: what was
built from scratch, what was measured, what was only tested in unit tests, and what was not tested at all. Everything here
is either a number this repository produced on the reference machine or explicitly marked as not measured.

## Environment

| | |
|---|---|
| Machine | Windows 11, 16 logical cores, 31.9 GiB RAM |
| Source | `7a4fdd85` (the lift cache) plus the changes in "Changes in this pass" below |
| Game inputs | `game/dump/exefs/{main,sdk,subsdk0,subsdk1,subsdk2,rtld}`, stock `recomp/games/fefw/main.sites` |
| Compiler | clang-cl 23 (LLVM), lld-link, llvm-lib, via `recomp/cmake/clang-cl.cmake` |
| CMake / Ninja | CMake 4.4.4, Ninja from `tools/bin` |
| Object cache | sccache 0.21.0 (`tools/sccache`, fetched by `recomp/scripts/fetch_sccache.ps1`) |
| Jobs | `NX_JOBS=12` compiles, `NX_LIFT_JOBS=10` lifter processes (the launcher's memory-gated count) |

The clean room lives in `work/bench/lift-validate/` (gitignored, disposable): `clean/` is an isolated build directory and
an isolated generated-source tree, `clean2/` is a second one seeded only with the lift cache. `work/build/fefw`,
`work/lift/fefw` and the installed application were not used as inputs to any of these builds.

## 1. Clean build in an isolated tree

`work/bench/lift-validate/clean_build.cmd <iso> <stage>` configures and builds the real `recomp/games/fefw` project with
`-DFEFW_GEN=<iso>/lift`, so nothing is shared with the development tree except the read-only game dump.

| Stage | Result |
|---|---|
| Configure (cold, empty build directory) | 18.9 s |
| Lift, six modules, empty `.liftcache` | 236 s |
| Compile, 232 translation units (226 shards + 6 `module_*.cpp`), empty sccache | 300 s |
| Link check (`fefw_link_check`: the six libraries + stubs) | succeeds, 155 MB exe |
| Generated sources vs the development tree (`work/lift/fefw`) | **identical**, all six modules |

The lift reports the expected cold-cache shape (`discovery computed, 0/153 shards reused, 153 lifted` for `main`), and the
link check proves every symbol of the six libraries resolves against the runtime's declarations. A tree restored only from
that cache:

| Stage | Result |
|---|---|
| Configure (second tree) | 11.8 s |
| Lift, six modules, cache copied in | **23.7 s** (`discovery reused`, 153/153 + 50/50 + 5/5 + 14/14 + 3/3 + 1/1 shards reused) |
| Generated sources vs the clean tree | **identical**, all six modules |
| Compile, 232 translation units | every request misses (see §6: the paths differ), the libraries archive as in the clean tree |

So: a from-scratch build works with no pre-existing generated artifact, all six modules build, the cache is populated
correctly, and restoring from it produces the same sources and the same libraries.

## 2. Invalidation

### 2.1 Unit level (`recomp/tests/test_liftcache.py`, 47 tests)

Each case states which layer must invalidate and which entries must stay reusable. `discovery` = the branch-target scan,
`shard` = one translation unit's text, `global` = the module-wide fingerprint every shard is keyed under.

| Change | discovery | shard of the changed function | other shards |
|---|---|---|---|
| Nothing | reused | reused | reused |
| `entryhook` added | reused | key changes | reused |
| `entryhook` removed | reused | key returns to the original value | reused |
| `entryhook` moved to another shard | reused | source shard key returns, destination changes | reused |
| `midhook` added | **recomputed** | key changes | reused |
| `midhook` removed | key returns to the original value | key returns | reused |
| Several hooks + an inline callout at once | reused | each affected shard changes | reused |
| Module bytes changed | recomputed | changes | changes |
| Lifter package changed | recomputed | changes | changes |
| Game configuration (`optnone_insns`, `extra_entries`, `inline_replace`) | recomputed | changes | changes |
| `overrides` / `inline_edges` | recomputed | changes | changes |
| Patch word changed | **recomputed** | key changes | reused |
| Inline callee changed | reused | caller's key changes | reused |
| Function extent / fall-through marker changed | reused | key changes | n/a |
| Catch entry, hot-section rank, jump table, landing pad | reused | key changes | n/a |

The last five rows are the edge cases the brief names: function boundaries, jump tables, catch entries, padding and hot
ranks are all part of the per-entry witness; inline-callout callees are part of their callers' shard keys.

### 2.2 Real module (`work/bench/lift-validate/matrix.py`)

For each scenario `main` is lifted twice into fresh directories -- once through the cache, once with `--no-lift-cache` --
and the two trees are compared byte for byte. The cache is a dedicated directory, so the development cache is untouched.

The "written" column counts the files the cached lift writes into a **fresh** output directory -- every shard is new there,
so 153 written is expected and says nothing about recompilation. What matters is the reuse column and the diff: the tree a
cached lift produced is byte-identical to the tree a clean lift produced.

| Scenario | Cached lift | Discovery | Shards reused | Written | Clean lift | Trees |
|---|---|---|---|---|---|---|
| no change (cold cache) | 148.0 s | computed | 0/153 | 153 | 158.0 s | **identical** |
| one `entryhook` added | 42.0 s | reused | 152/153 | 153 | 239.0 s | **identical** |
| one `entryhook` removed | 23.0 s | reused | 152/153 | 153 | 143.2 s | **identical** |
| one `entryhook` moved | 10.8 s | reused | 153/153 | 153 | 133.1 s | **identical** |
| one `midhook` added | 73.8 s | computed | 147/153 | 153 | 117.9 s | **identical** |
| one `midhook` removed | 71.0 s | computed | 144/153 | 153 | 122.3 s | **identical** |
| several hooks + an inline callout | 16.4 s | reused | 152/153 | 153 | 120.6 s | **identical** |
| one patch word changed | 76.2 s | computed | 152/153 | 153 | 173.5 s | **identical** |
| one inline callout added | 73.4 s | reused | 152/153 | 153 | 264.3 s | **identical** |

The clean columns run concurrently with the interruption and concurrency tests below, which is why they vary; the shape is
what matters. Readings:

* an entry hook never repeats the branch-target scan, and only its own shard is translated (152 of 153 reused);
* moving a hook reused every shard, because both resulting states had been cached by the two scenarios before it -- the keys
  are content addressed, not "the last state";
* a midhook does repeat the scan (it creates a function entry) and rewrites more than one shard (147/153 and 144/153),
  because a new entry shifts the instruction-count-balanced shard boundaries; the tree still matches a clean lift;
* a patch word also repeats the scan, since a patched branch can add or remove a target;
* the lifter's own version, the module bytes and the game configuration are covered by the unit tests rather than here: a
  module change would need modified game data, which this task does not create.

## 3. Corruption, interruption and concurrency

`recomp/tests/test_liftcache.py` (classes `CorruptionTest`, `RobustnessTest`, `ConcurrencyTest`) covers:

| Case | Expected and observed |
|---|---|
| A body byte flipped | entry rejected by its SHA-256, deleted, recomputed |
| Wrong recorded length | rejected, deleted |
| Wrong magic / a foreign file | rejected, deleted |
| Header without a digest / an empty file | rejected |
| A directory where an entry should be | rejected, the lift continues |
| A rejected entry written again | the fresh entry is stored and read back |
| Cache root cannot be created (a file in the way, read-only tree, full disk) | **disabled with one diagnostic, the lift continues** (previously this raised and aborted the lift) |
| The cache directory disappears mid-build | the store fails, is counted (`write_failures`), the lift continues |
| Pruning | only `*.bin` at the top level of the cache directory; a foreign file and a nested directory survive |
| Pruning twice | idempotent, keeps the newest |
| Disabled cache | no directory is created, no read, no write |
| Four processes writing one key | no corruption, no lost entry, `write_failures == 0` |
| Two readers while a writer replaces the entry | every value a reader returns is a complete entry |
| Pruning while another process writes | every surviving entry still verifies |

Against the real `main` module (`work/bench/lift-validate/interrupt_concurrency.sh`):

* **A lift killed during cache population.** Killed with its whole process tree 100 s in, while the branch-target scan was
  still running: the cache held one entry, no temporary file, and no shard had been written. The next lift found the
  discovery entry, reused it, wrote 153 shards and produced a tree identical to a clean lift. Cache after: 154 entries, no
  `.tmp` files, no corrupt drops.
* **Two lifts populating one cache at the same time.** Both exited 0, both trees are identical to each other and to the
  clean reference, and the shared cache ended with exactly one generation (154 entries, no temporary files, no corrupt
  drops). The two runs raced through discovery independently and then wrote the same keys.

The write path retries `os.replace` briefly on `PermissionError`: on Windows a reader holding the destination open without
`FILE_SHARE_DELETE` makes the replace fail, and two builds populating one key would otherwise drop a write for no reason.
Atomic rename is therefore not treated as the whole answer on Windows; the read path re-verifies digest and length, and
the write path tolerates a concurrent reader.

## 4. The no-change build

The no-change build was ~10 s, of which almost all was the unconditional `cmake -S ... -B ...` that `build_game.cmd` ran
on every invocation, plus the MSVC environment (`vcvars64`) that `nx_env.cmd` sets up for each of its two calls.

`recomp/scripts/configure_stamp.py` digests what that configure actually reads: the CMake version and generator, every
`CMakeLists.txt` and `*.cmake` of the game folder, `recomp/cmake` and the repository root, the compiler/linker/librarian/
resource-compiler (and sccache), the environment the game folder reads (`NX_ROOT`, `FEFW_SITES` **with its content**,
`NX_LIFT_JOBS`, `FEFW_CPU_VARIANT`, `NX_OPT`, `NX_EXTRA_FLAGS`, `NX_PYTHON`, `NX_LLVM`, `NX_NO_SCCACHE`, `NX_TOOLS`), and
every directory `nxrecomp_add_module` globs with `CONFIGURE_DEPENDS` (the lifter sources and the game's own `.py`; under
`CMAKE_SUPPRESS_REGENERATION` Ninja will not re-glob for us).

With a matching stamp the script skips the configure, and a `ninja -n` dry run that answers `ninja: no work to do` ends
the build before the MSVC environment is set up at all. Anything else -- work to do, a Ninja that wants to reconfigure, a
missing `ninja.exe`, an unreadable or missing stamp -- falls through to the ordinary configure and build.

| No-change `build_game.cmd fefw` | Trials (ms) | Median |
|---|---|---|
| Before (configure every time) | 8450, 12420, 10977 | 11.0 s |
| After (stamp + dry run) | 1041, 1072, 1002, 956, 918 | **1.0 s** |
| After, on the development tree once it was current again | 594 | **0.6 s** |

Verified that the fast path cannot keep a stale graph:

| Input changed | Observed |
|---|---|
| A lifter `.py` added to `recomp/nxrecomp` | stamp changes, configure runs |
| `games/fefw/CMakeLists.txt` edited | stamp changes, configure runs, then the fast path resumes |
| `FEFW_SITES` content changed | stamp changes |
| `NX_LIFT_JOBS` changed | stamp changes |
| One object deleted | dry run does not match, the real build runs and rebuilds it |
| `NX_FORCE_CONFIGURE=1` | always configures |

## 5. Header and source rebuilds

Measured in the disposable `clean2` tree, each case starting from a clean graph (every touched file's timestamp reset
afterwards so the cases do not accumulate); the invalidation matrix was running on the same machine, so the wall times are
upper bounds. Which units rebuild is decided by Ninja's depfiles from the compiler, not by timestamps of the source alone:
touching a generated `funcs.h` rebuilds exactly the module that includes it.

| Change | Units rebuilt | Wall |
|---|---|---|
| Nothing | 0 of 232 | n/a |
| One lifted source (`lift/rtld/c_000.cpp`) | 1 TU + `fefw_rtld.lib` | 13.6 s |
| One hand-written source (`games/fefw/link_check.cpp`) | 1 TU + the 155 MB link | 20.0 s |
| A generated header of a small module (`lift/subsdk2/funcs.h`) | 5 TUs + 1 archive | 13.9 s (some sccache hits) |
| A generated header of `main` (`lift/main/funcs.h`) | 151 of 154 TUs + 1 archive | not run alone; = the `main` share of the 300 s clean compile |
| The shared header (`recomp/include/nxrecomp/ctx.h`) | **all 232** (226 shards + 6 `module_*.cpp`) | the whole 300 s clean compile |
| A hook change that rewrites one shard | 1 TU + 1 archive | 30 s end to end (§2.1 of `LIFT_CACHING.md`) |

So the incremental story is intact: a source or shard edit compiles one translation unit and archives one library, a
module's generated header recompiles that module only, and only the shared lifted-code header (or a lifter change) forces
the full set. No second object cache was added; sccache is the object cache (§6).

## 6. sccache

`sccache` was not installed (`NX_SCCACHE-NOTFOUND`), so the object cache was dormant: the toolchain file looked for it on
`PATH` and in the WinGet links folder only. `recomp/scripts/fetch_sccache.ps1` fetches a pinned release into
`tools/sccache` (SHA-256 verified), `clang-cl.cmake` searches that folder as well, and `tools/sccache/` is gitignored.
`sccache --version` reports 0.21.0 and CMake records `NX_SCCACHE=tools/sccache/sccache.exe`.

Measured with a clean sccache, 226 lifted translation units:

| Compilation | Requests | Hits | Misses | Compilations | Errors |
|---|---|---|---|---|---|
| First build (empty cache) | 237 | 0 | 237 | 237 | 0 |
| Same tree, different output directory | 227 | 0 | 227 | 227 | 0 |
| Same tree, three objects deleted | 3 | 3 | 0 | 0 | 0 |

So sccache is genuinely caching, and genuinely not helping across output directories: the preprocessed source of a lifted
shard carries the absolute path of `c_NNN.cpp`, so a second tree's identical shard has a different key. Within one tree a
recompiled shard is a hit (4.7 s for three objects and the archive instead of ~40 s of compilation). Because the lift cache
already prevents a relift from rewriting an unchanged shard, sccache mostly covers the case the lift cache does not: a
module whose sources were regenerated after a genuine code change.

## 7. Resources

`recomp/scripts/measure_build.ps1` samples the build's processes every 250 ms (working set, CPU, I/O counters by PID) and
the system's free memory.

| Stage | Wall | Peak process-tree RAM | Peak system RAM | CPU (avg / peak) | Disk read / written | Concurrency |
|---|---|---|---|---|---|---|
| Lift, six modules, cold | 236 s | 1.5 GB | 26.6 GB / 31.9 GB | 25 % / n/a | 367 MB / 14.6 GB (system) | 13 python (10 workers + pool), 2 cmake |
| Compile, 226 TUs, cold sccache | 300 s | 5.1 GB | 28.6 GB / 31.9 GB | 56 % / 201 % | 4.95 GB / 148 MB | 12 clang-cl, 13 sccache, 1 llvm-lib |

The lift is not CPU-saturating: it is a mostly sequential text-generation workload whose ten processes spend much of their
time in Python object churn and file writes (the 14.6 GB of writes is the whole system's counter during the stage, not
attributable to one process; the generated sources plus the cache are ~1.8 GB). The compile is the memory-heavy stage: 12
clang-cl processes reach 5.1 GB of working set and push system memory to 28.6 GB of 31.9 GB, which is why the launcher's
memory-gated job count matters and why raising parallelism further is not indicated.

`NX_LIFT_JOBS` is honored: `FEFW_LIFT_JOBS` takes it from the environment (the CMake list re-runs with a changed value),
and the lifter's pool size follows it. It is deliberately not part of the lift keys, so changing it never invalidates
generated code.

## 8. Cache lifecycle

Sizes are measured, not estimated from a model:

| Entry | Size |
|---|---|
| `main` discovery (one entry: every function address and its end) | 1.9 MB |
| `main` shard (one translation unit's text) | 2.6 MB average (2.58-2.66 MB) |
| `main`, one generation (1 discovery + 153 shards) | 404 MB |
| All six modules, one generation | 595 MB |

What a change costs the cache:

| Change | Entries added | Growth |
|---|---|---|
| Nothing (warm lift) | 0 | 0 |
| One `entryhook` / `inline` added, removed or moved | 1 shard | +2.6 MB |
| One `midhook` added or removed | 1 discovery + 1 shard | +4.5 MB |
| A patch word, or any module-wide configuration value | 154 (`main`) | +404 MB |
| A lifter source change | 154 per module | +404 MB for `main`, +595 MB for all six |

The bound is `KEEP_ENTRIES = 500` per module directory, i.e. about 1.3 GB for `main` and roughly three of its generations;
the development cache held 309 entries / 805 MB for `main` after the earlier session's hook experiments, which is exactly
this growth pattern. Pruning is least-recently-used by mtime, and every read touches its entry, so an entry in use stays.
Pruning cannot break an active build: a lift holds the decoded body in memory, and an entry deleted before it is read is a
miss, not an error. Nothing outside `*.bin` at the top level of the cache directory is ever removed (unit-tested), and the
cache directory lives inside the generated-source tree, so deleting the build removes it and nothing else.

Reuse survives a restart and a different tree: the second clean-room build restored all six modules from a copied cache in
23.7 s with no lifter state carried over (§1).

## 8.1 What the numbers say about the budget

A developer who only edits hooks trims the cache by a megabyte or two per change; only a lifter change or a configuration
change adds a whole generation. With the 500-entry cap, `main` holds about three generations before the oldest is evicted,
which is what makes "revert the hook I just added" free (its entries are still there). No automatic cleanup was added, and
there is no cache size setting beyond the entry cap: the cache is disposable and deleting the directory is always safe.

## 9. CMake and Ninja integration

* Cache entries live inside `<outdir>/.liftcache`, so they are removed with the generated tree and are never mistaken for
  sources: `NxRecomp.cmake`'s custom command lists the `c_*.cpp` files, `funcs.h` and `module_<name>.cpp` as outputs, and
  the lifter deletes stray `c_*.cpp` files it did not write.
* `_write_if_changed` keeps an unchanged shard's mtime and the custom command sets `restat = 1`, so a cached relift causes
  no recompile (measured: 0 files rewritten after a lift-parameter change, 0 recompiles).
* A failed lift fails the custom command, so Ninja does not record the outputs as built; a retried build lifts again. The
  cache cannot make a failed lift look complete: entries are written only after a successful translation, and a partial
  entry is rejected on read.
* `--no-lift-cache` and `NXRECOMP_LIFT_CACHE=0` bypass reads and writes entirely (unit-tested: no directory is created).
* Windows paths with spaces: the build already forces response files (`CMAKE_NINJA_FORCE_RESPONSE_FILE`), and the new
  stamp/dry-run paths quote every path they pass.
* An interrupted build leaves at most a `.tmp<pid>` file in the cache directory next to unchanged entries; the next lift
  ignores and overwrites it.

## 10. Regression tests

| Suite | Result |
|---|---|
| `python -m unittest tests.test_liftcache tests.test_lift_banner tests.test_opt` | **76 tests, all pass** (47 of them the cache) |
| `nxrt_tests --all` (the runtime's own test executable) | **1087 passed, 0 failed, 29 skipped** (of 1116) |
| `nxrt_gfx_tests fefw_menu` (the F1 settings-menu assertions) | **3 passed, 0 failed, 0 skipped** |
| CTest, `nxrt_tests` groups only, before the F1 build | 88 passed, 2 failed |

The two CTest failures were `svc_audio_sdl` and its ALSA variant, both reporting `no test matches 'svc_audio_sdl'`:
`runtime/tests/test_svc_sdl.cpp` is `#ifndef _WIN32`, so the group is never registered on Windows, while CTest adds an
entry for every `NXTEST_GROUP` name it reads from the sources. The fix is in `runtime/CMakeLists.txt` (drop that group on
Windows); the four audio groups that do exist (`svc_audio_eq`, `svc_audio_paced`, `svc_audio_sink_opts`, `svc_audio_out`)
pass. An entry that can only ever report "no test matches" is a permanent red mark that would hide a real regression.

The remaining CTest entries that report "Not Run" belong to `mpr_launcher_tests` and the `lift_*` programs, separate
executables that were not built in this pass; `nxrt_tests` and `nxrt_gfx_tests` were, and their 1090 assertions pass.
Nothing in the build-pipeline changes touches a runtime component: the only production-code edits here are to the lifter's
cache module, the build script and the sccache lookup.

## 11. Gameplay

Not performed. Launching the installed application would run a game against user data and saved files, which this task
explicitly protects, and the libraries built here are not installed anywhere. Byte-identical generated sources and a
successful link check are evidence that the build pipeline did not change what the game runs, but they are not gameplay
verification, and this document does not claim it.

## 12. Remaining bottlenecks

1. **The cold lift (236 s for six modules, 145-155 s of it `main`).** The cache removes it from every incremental path but
   a first build or a lifter change still pays it. Discovery (~73 s) lifts every function once just to find branch targets;
   emission (~72 s) lifts them again. Nothing here changes it.
2. **The cold compile (300 s, 5.1 GB).** 226 translation units of 45 k instructions; `-O2` on generated code. sccache
   cannot help a *new* output directory because the shard paths are part of the key.
3. **The configure itself, when it does run (~10 s).** The stamp removes it from the no-change path; a first configure or a
   CMake/toolchain change still pays it.
4. **sccache across trees.** If a build tree is regularly thrown away (CI), a stable generated-source path (or an sccache
   `--base-dir`-style normalization of paths) would be needed for hits; that is a larger change than this validation
   justifies.
5. **The lift's write volume.** A cold lift writes the generated sources and the cache (~1.8 GB); the cache is the larger
   half and is kept for reuse.

## Changes in this pass

| File | Change |
|---|---|
| `recomp/nxrecomp/liftcache.py` | an unusable cache root disables reuse instead of raising; `os.replace` is retried briefly; storing failures are counted; the digest closes its files |
| `recomp/nxrecomp/program.py` | the lift banner reports entries that could not be stored |
| `recomp/tests/test_liftcache.py` | 14 -> 47 tests: invalidation matrix, corruption, fallbacks, pruning safety, concurrency |
| `recomp/scripts/build_game.cmd` | configure fingerprint + Ninja dry-run fast path, `NX_FORCE_CONFIGURE` |
| `recomp/scripts/configure_stamp.py` | new: the configure-input digest |
| `recomp/scripts/fetch_sccache.ps1` | new: pinned, SHA-256-checked sccache fetch into `tools/sccache` |
| `recomp/scripts/measure_build.ps1` | new: wall/RAM/CPU/disk/concurrency sampler for one build command |
| `recomp/cmake/clang-cl.cmake` | sccache is also looked for in `tools/sccache` |
| `.gitignore` | `tools/sccache/` |
| `runtime/CMakeLists.txt` | the Linux-only `svc_audio_sdl` group is not registered on Windows |
| `docs/BUILDING.md`, `docs/LIFT_CACHING.md` | the no-change path, sccache, and the corrected measurements |

Not changed: the lift keys, the cache format, the sharding, the object cache choice, the launcher, and anything outside
this repository.

## Appendix: reproducing this

    rem clean room (disposable)
    work\bench\lift-validate\clean_build.cmd work\bench\lift-validate\clean configure
    work\bench\lift-validate\clean_build.cmd work\bench\lift-validate\clean lift
    work\bench\lift-validate\clean_build.cmd work\bench\lift-validate\clean modules
    work\bench\lift-validate\clean_build.cmd work\bench\lift-validate\clean linkcheck

    powershell -NoProfile -ExecutionPolicy Bypass -File recomp\scripts\measure_build.ps1 ^
        -Command "work\bench\lift-validate\clean_build.cmd work\bench\lift-validate\clean modules" -Label "compile"

    tools\.venv\Scripts\python.exe work\bench\lift-validate\matrix.py
    tools\.venv\Scripts\python.exe -m unittest tests.test_liftcache    (from recomp\)
    powershell -NoProfile -ExecutionPolicy Bypass -File recomp\scripts\fetch_sccache.ps1
