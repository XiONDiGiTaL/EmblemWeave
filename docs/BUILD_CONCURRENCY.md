# Build concurrency

## Overview

EmblemWeave uses memory-aware job counts for compiled output so a large module does not exhaust RAM on an 8 GB
machine. Two separate decisions exist, plus the standalone developer scripts:

| Path | Code | Used by |
| --- | --- | --- |
| Supported game build | `apps/emblemweave/src/engine.rs` (`build_jobs`, `choose_jobs`) | A player or developer build started from the launcher or with `--build-engine` on Windows; `NX_JOBS` overrides it |
| Launcher toolchain helper | `apps/emblemweave/src/toolchain_manager.rs` (`ConcurrencyCalculator`) | General adaptive job-count helper used by the launcher's tooling |
| Runtime and game scripts | `engine/weavecore/runtime/scripts/build.ps1`, `recomp/scripts/build_game.cmd`, `recomp/scripts/build_game.sh` | Developer/source builds run directly from a checkout |

The release player build compiles lifted code with Zig. The memory limits below describe compiler processes in general
(roughly 1.5 GiB per compiler); they apply to the held-in-memory translation units of the game build.

## Supported game build (`engine.rs`)

`build_jobs()` reads the logical processor count and the memory available at the start of the build, then calls
`choose_jobs(logical, available_bytes, override_jobs)`:

```text
cpu_limit    = min(max(logical - 2, 1), 32)
usable       = max(available - 2 GiB, 0)
memory_limit = min(max(floor(usable / 1.5 GiB), 1), 32)
jobs         = max(min(cpu_limit, memory_limit), 1)
```

* **2 GiB** is left for Windows and the rest of the machine.
* **1.5 GiB** is budgeted per compiler process.
* The CPU cap is `logical - 2`, never above 32 and never below 1.
* If available memory cannot be read, the CPU limit is used.
* `NX_JOBS` is the only override. A value from 1 to 64 is used as written. Any other value is logged and ignored; the
  automatic result stays in force. There is no `--jobs` flag.

Examples below assume available memory roughly equals total RAM:

| Logical CPUs | Available RAM | CPU limit | Memory limit | Jobs |
| --- | --- | --- | --- | --- |
| 8 | 16 GiB | 6 | 9 | 6 |
| 16 | 32 GiB | 14 | 20 | 14 |
| 32 | 64 GiB | 30 | 41, capped at 32 | 30 |
| 8 | 8 GiB | 6 | 4 | 4 |
| 4 | 8 GiB | 2 | 4 | 2 |

The decision and its inputs are logged with the build. A typical line reads
`16 logical CPUs, 32.0 GiB available; 1.5 GiB per compiler, 2 GiB left for Windows`.

## Launcher calculator (`toolchain_manager.rs`)

`ConcurrencyCalculator::new()` reads total and available memory and logical CPUs. Its defaults are:

| Field | Default | Meaning |
| --- | --- | --- |
| `estimated_per_job_mb` | 1500 | Memory budget per job |
| `reserved_memory_mb` | 2048 | Reserve for the system |
| `min_jobs` | 1 | Floor |
| `max_jobs` | `cpu_cores * 2` | Initial ceiling |
| `user_limit` | `None` | Optional manual cap |

Builder methods `with_estimated_per_job(mb)`, `with_reserved_memory(mb)` and `with_user_limit(limit)` change those
values. `calculate()` returns a `usize`:

```text
usable         = max(available_memory_mb - reserved_memory_mb, 0)
memory_based   = usable / estimated_per_job_mb   (or max_jobs when estimated_per_job_mb is 0)
jobs           = clamp(memory_based, min_jobs, max_jobs)
if user_limit: jobs = min(jobs, user_limit)
jobs           = min(jobs, cpu_cores * 2)
jobs           = max(jobs, 1)
```

`get_info()` returns a `ConcurrencyInfo` with `total_memory_mb`, `available_memory_mb`, `cpu_cores`,
`estimated_per_job_mb`, `reserved_memory_mb` and `calculated_jobs`. There are no `conservative`, `aggressive` or `max`
modes in this type.

## Standalone developer scripts

The scripts have their own defaults. The launcher always supplies its own `NX_JOBS` when it starts a game build, so
these defaults apply only to a direct developer invocation.

`engine/weavecore/runtime/scripts/build.ps1` accepts `-Jobs N`, `-ConcurrencyMode conservative|aggressive|max`, and
falls back to the `NX_JOBS` environment variable when `-Jobs` is 0:

```powershell
# Resolve order: explicit -Jobs > NX_JOBS env > mode calculation
.\scripts\build.ps1 -ConcurrencyMode conservative
.\scripts\build.ps1 -ConcurrencyMode aggressive
.\scripts\build.ps1 -Jobs 8
```

`Get-AdaptiveJobCount` reads total physical RAM in whole GiB and logical CPUs, and budgets 1.5 GiB per job:

| Mode | CPU term | Memory term |
| --- | --- | --- |
| `conservative` (default) | `max(cores - 2, 1)` | `max(floor((total_gb - 4) / 1.5), 1)` |
| `aggressive` | `cores` | `max(floor((total_gb - 2) / 1.5), 1)` |
| `max` | `cores` | none |

The result is the minimum of the two terms (`max` returns all logical CPUs). For example, 8 logical CPUs and 16 GB
gives 6 jobs in conservative mode, 8 in aggressive mode and 8 in max mode.

`recomp/scripts/build_game.cmd` and `build_game.sh` default `NX_JOBS` to the logical CPU count minus two (command
script) or the online CPU count (shell script), capped at 16. The shell script also accepts `WEAVECORE_LIFT_JOBS` for lift
parallelism. When the launcher runs the build, its `engine.rs` value replaces these script defaults.

## Overriding

```powershell
# Applies to the next game build started from this console, or to build_game.cmd.
$env:NX_JOBS = 4
.\EmblemWeave.exe --build-engine
```

```bash
# Native developer script.
NX_JOBS=4 ./engine/weavecore/recomp/scripts/build_game.sh fortunesweave
```

`NX_JOBS` must be between 1 and 64 for the launcher's game build; the launcher logs and ignores other values. The
runtime `build.ps1` also accepts `-Jobs` and `-ConcurrencyMode`.

## Monitoring and troubleshooting

* **Out of memory or an unresponsive system:** close other memory-heavy applications and set `NX_JOBS=4` (or lower).
  A lower value is always safe; a higher value trades memory for speed.
* **CPU underused:** check available memory before raising `NX_JOBS`. One lifted translation unit can need well over a
  gigabyte, and the build deliberately favors stability over the shortest possible build time.
* **Different job count between runs:** available memory at build start changes the result, and an `NX_JOBS` value in
  the environment overrides it. Check `Get-ChildItem Env:NX_JOBS` on Windows or `echo "$NX_JOBS"` on Linux.
* **Standalone `build.ps1`:** `-Jobs` wins over `NX_JOBS`, which wins over the selected mode. Pass `-Jobs 4` to pin a
  value for that invocation.

## Memory estimates

| Component | Typical | Peak | Notes |
| --- | --- | --- | --- |
| clang-cl or Zig compile | 800 MB | 2 GB | Larger translation units with debug information |
| lld-link or Zig link | 2 GB | 8 GB | Large executables |
| rustc | 1 GB | 3 GB | Incremental launcher builds |
| ninja overhead | 50 MB | 100 MB | Per active job |

## CI and developer practice

* Use the default automatic calculation for routine builds.
* Use a fixed `NX_JOBS` on CI runners with known memory.
* Test low-memory machines (8 GB) without an override before changing the formulas.
* Do not assume a fixed 16-job cap for the launcher's game build; the 32-job cap and CPU/memory terms above are the
  current rule.
