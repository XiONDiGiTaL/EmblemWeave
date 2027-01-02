# EmblemWeave architecture

## Shipping engine (production)

EmblemWeave has one shipping engine: `engine/weavecore`. **Build the game** and **Play** in the launcher
target it. The launcher is the management layer around it: game-data validation, build orchestration,
configuration, saves, mods, cheats and diagnostics. It does not execute the game itself.

| Part | Responsibility |
| --- | --- |
| `engine/weavecore/recomp` | The lifter: AArch64 decode, function and block discovery, C++ emission and hook-site generation |
| `engine/weavecore/game-build` | Configure and build the generated game, the runtime checks and the tooling |
| `engine/weavecore/runtime` | Execution: module loader, generated-code ABI, kernel and scheduler, IPC and HLE services, memory and memory guard, NVN on Vulkan, audio (audren and host sinks), input/HID, filesystem and saves, mods, overlay and diagnostics |
| `apps/emblemweave` | Launcher and management layer; never a second runtime |

The shipping runtime has native Windows x64 and Linux x86-64 builds. On Linux, the native launcher can build and
launch the ELF game runtime directly; the separate compatibility mode can launch the Windows engine through
Proton, `umu-run` or Wine. These are distinct execution paths and must not be described interchangeably. The
native Linux path uses the POSIX platform backend, SDL3 and Vulkan; the Windows path retains its Win32 backend.
Runtime sessions are identified by a process session id, and crash, watchdog, memory-limit, snapshot and fatal
reports carry that id plus a bounded ring of lifecycle breadcrumbs (see `engine/weavecore/runtime/README.md`
and `engine/weavecore/runtime/docs/CONFIG.md`).

## Research path (not shipped)

The Rust crates below are supporting research and verification work, not a second shipping engine. The
`ew-run`/`ew-native` path is opt-in, and Play does not start it. The diagram and the component sections
that follow describe that research path; they are not the production architecture. The production path is
the table above and the "How the recompilation works" section at the end of this page.

## Principles

1. **Evidence over assumption.** Format layouts in this project were derived from the dump and then verified
   by construction (decode boundaries must land exactly where the header says).
2. **Loud failure.** Unsupported instructions trap with an address and a reason. An unimplemented service or
   command is logged and answers `kStubService`, never a fake success. No silent no-ops.
3. **Two implementations of instruction semantics, judged from outside.** The shipping runtime is the product;
   the Rust C emitter and interpreter are research oracles that must agree with each other and with an
   independent CPU model (Unicorn, development only). Useful findings are ported deliberately, not by
   replacing the shipping engine.
4. **The launcher is not the runtime.** They share a format layer and nothing else.

## Research components (not shipped)

```
                +----------------------------------------------+
                |  apps/emblemweave   (launcher, egui/eframe)   |
                |  data detection, settings, diagnostics       |
                +---------------------+------------------------+
                                      |
                +---------------------v------------------------+
                |  crates/ew-boot                               |
                |  dispatcher, module image, imports, host calls|
                +---------------------+------------------------+
                                      |
                +---------------------v------------------------+
                |  crates/ew-runtime                            |
                |  guest memory bus, module plan, HLE registry  |
                +---------------------+------------------------+
                                      |
   +--------------------+   +---------v----------+   +---------------------+
   | crates/ew-format   |   | crates/ew-lift     |   | tools/              |
   | NSO0, ExeFS, romfs |-->| decoder, interpreter|  | zbic_extract.py     |
   | inventory, probes  |   | C emitter, CFG scan |  | (ZBIC bridge)       |
   +--------------------+   +--------------------+   +---------------------+
                                      |
                                      v
                       build/lift/app_lift.c + ew_aarch64.h
                       (compiled by the host C toolchain)
```

### `ew-format` containers and assets

* `nso`: the verified NSO0 header, per-segment compression detection, `.bss`, `MOD0` discovery.
* `exefs`: module discovery by magic (renamed dumps still work), NPDM parsing, liftability classification.
* `romfs`: metadata-only inventory and content probing that unwraps standard Zstandard to report the *inner* container.

### `ew-lift` static recompilation

* `aarch64`: decoder producing a typed `Op`. Unknown words become `Op::Unsupported`, never a guess.
* `scan`: discovery of dispatchable addresses (entry, branch targets, call targets, call return sites) and
  linear block lifting.
* `lift`: C emission, one statement per guest instruction, return-to-dispatcher at every control-flow edge.
* `interpreter`: reference semantics for differential testing.

Generated code shape:

```c
int ew_fn_00081468(Cpu *cpu)
{
    cpu->pc = 0x81468ULL;
    /* 0x81468: sub sp, sp, #0x40 */
    { ew_u64 r_ = (EW_R(cpu, 31, 1) - 0x40ULL); EW_W(cpu, 31, 1, r_); }
    ...
}
```

`x31` is context-dependent (XZR or SP); the `EW_R`/`EW_W` macros encode that rule, and the index expression
clamps 31 so the unused branch of the ternary is never an out-of-bounds access.

### `ew-boot`, the whole-program dispatcher

* `Module`: maps `text`, `rodata`, and `data` at the addresses the code expects,
  and derives the entry stub from the loader header at the start of `.text`.
* `imports`: reads `MOD0`, the dynamic array, the symbol table, and the jump slot
  relocations, which is how every external call gets a name.
* `hle`: the host service registry and the C memory and string routines. A
  handler either returns a value in `x0` or reports why it cannot serve the call.
* `services`: the single-threaded `nn::os` families (mutex, event, reader/writer
  lock, semaphore, page allocation, thread-local storage, thread queries). State
  lives in the caller's guest object with a magic tag, so no handler needs global
  state and two runs cannot see each other.
* `cxx`: the libc++ entry points the module imports (`std::random_device`,
  the static-initialization guards, `__hash_memory`, `__next_prime`, nothrow
  `operator new`).
* `pmr`: `std::pmr` with a real `new_delete_resource` object whose vtable
  forwards into the game's own `operator new` and `operator delete`.
* `threads` and `sched`: multi-threaded `nn::os` (owner-tracking mutexes,
  condition variables, events, timer events, thread lifecycle, sleep) and the
  round-robin scheduler that runs guest threads on one interpreter.
* `fs`: `nn::fs` over host directories. RomFS is mounted read-only; save data
  lives in a separate writable folder; paths cannot leave their mount.
* `lmem`: `nn::lmem` frame heaps, state kept in the caller's heap head.
* `system`: `nn::oe`, `nn::account`, `nn::time`, `nn::aoc` and `nn::diag`,
  answered from launcher settings and the title's `control.nacp`.
* `libc`: the musl C runtime: formatted I/O with AAPCS64 varargs, `sscanf`,
  `strto*`, stdio over `nn::fs`, pthreads on the scheduler, `rand`, `errno`.
* `math`: musl's libm (through the `libm` crate), exact because IEEE 754 is;
  arguments in `s`/`d` registers, results in `v0`.
* `boot`: the dispatch loop. It follows nnSdk's startup order
  (`nninitStartup`, module entry, `nnMain`), runs recovered functions, executes
  host services, switches threads, and stops with a typed reason.

The stop reason is the product of this crate. A run that ends with
`called std::__1::__hash_memory` has proved which service to build next.

A host service must state a contract that is true in the host's model. Mutexes
can be exact because exactly one guest thread exists. `CreateThread` cannot be,
so it is absent and stops the run by name instead of dropping work.

### `ew-runtime` host services

* `image::GuestMemory`: region-bounded guest bus. Reads/writes outside a mapped region are errors; `.text` is not writable.
* `hle::HleRegistry`: service table where every entry is `Implemented` or `Unimplemented(reason)`. The default
set is drawn from symbol names actually present in the dump.
* `readiness`: single source of truth for "can this boot yet?", currently **no**.
  Its implemented entries mirror the handlers `ew-boot` registers, so the list
  cannot claim less than the runtime delivers.

### Blocking host services and the scheduler

A host handler is `fn(&mut State) -> HostResult`. Besides returning a value or
reporting that it cannot serve a call, it can:

* `Jump(addr)`: tail-call guest code with the registers it prepared, which is
  how a host vtable forwards to the game's own functions;
* `Block { resume, timed }`: park the calling thread. The scheduler saves the
  thread's registers and later calls `resume` with them loaded. Continuations
  keep private state in caller-saved registers, which the procedure call
  standard lets a callee clobber.

Each guest thread has its own register file, TLS table and exclusive monitor
(cleared on every switch, as an exception return does). Threads rotate every
200,000 instructions, when a call blocks, or when a function exhausts its
budget in a spin-wait. When every thread waits on something only another thread
could provide, the run stops as a deadlock that names each waiter.

### Verification layers

| Layer | Compares | Catches |
| --- | --- | --- |
| `tools/verify_cfg.sh` | interpreter vs compiled C, whole functions | emitter mistakes |
| `tools/verify_simd.sh` | interpreter vs compiled C, every vector encoding on edge-case inputs | vector-unit mistakes in either implementation |
| `tools/oracle_lockstep.py` | interpreter vs Unicorn, one instruction at a time from a real game snapshot | decoder mistakes, which the other two cannot see |

### Dispatcher contract

Lifted modules export `ew_func_entry <module>_functions[]` mapping guest addresses to functions. The dispatch loop is:

```
while !cpu->halted:
    fn = lookup(cpu->pc)
    if fn is None: halt("unmapped pc")
    fn(&cpu)
```

Each function returns `1` to continue dispatch and `0` after a trap, so a missing implementation stops the
guest instead of corrupting state.

## The launcher

`apps/emblemweave` is organized by responsibility: `config` (versioned, atomic
settings), `theme` (palettes, type and spacing tokens), `widgets` (shared
components), `gamedata` (detection and validation), `toolchain` (the developer toolchain probe: Visual Studio through `vswhere`, the MSVC toolset and Windows SDK read from `vcvars`, LLVM's `clang-cl` and `lld-link`, the CMake cache check, and the one-file compile/link probe), `player_build` (the release-player path: bundled prebuilt runtime, managed Zig 0.17.0 and Python), `jobs` (background work with staged progress and cancellation) and one module per page under `pages/`. Long operations never run on the interface thread.

## Shipping platform layer

| Area | Implementation in `engine/weavecore/runtime` |
| --- | --- |
| Graphics | NVN front end and NVN-on-Vulkan backend: device and pools, block-linear textures, ASTC transcode, shader translation, persistent shader and pipeline caches, command replay and present |
| Audio | `src/services/audren` audio renderer; `audout` plus XAudio2 (Windows), SDL3 (Linux) and paced/WAV sinks |
| Input | SDL3 platform events into the input queue; `nn::hid` service and the launcher/play input mapping |
| Save data | `nn::fs` over a journalled volume: committed folder, copy-on-write work folder and roll-forward recovery under the user's save directory |
| Timing | Monotonic host clock for the guest tick; frame limiter and present path with the game's frame interval |
| Diagnostics | Session id and breadcrumbs; crash, watchdog, memory-limit, snapshot and fatal reports; bounded log rotation; soak gauges |

## Directory layout

```
engine/weavecore  shipping engine: recompiler, game build and runtime
apps/emblemweave    launcher
crates/ew-format    containers, romfs, probes
crates/ew-lift      decoder, interpreter, C emitter, ew-lift CLI
crates/ew-boot      dispatcher, module image, import naming, host services
crates/ew-runtime   guest memory, HLE registry, readiness
crates/ew-gfx       Vulkan presenter and graphics helpers
crates/ew-cheats-shared  shared cheat data and helpers
tools/              zbic_extract.py, verification scripts, assembler probes
docs/               feasibility, architecture, status, legal
```

## How the recompilation works

The pipeline below is WeaveCore's, and the launcher orchestrates it. [UPSTREAM.md](UPSTREAM.md) records the historical lineage and attribution.

```
  your game data (folder, .nsp, .nx, .nup, .xci)
        │  validate the modules and the build ID
        ▼
  ExeFS ──► unpack main (ZBIC) ──► WeaveCore lifter (recomp/)
        │                              decode AArch64, recover functions, emit C++
        ▼
  generated C++ per module ──► compiler + linker ──► weavecore.exe or weavecore (six modules, runtime, hook sites)
        │
        ▼
  weavecore.exe / weavecore: module mapping, console SDK start-up, kernel and service HLE,
            NVN on Vulkan, XAudio2/SDL3 audio, RomFS and save data ──► the game runs
```

Windows player builds compile the generated code with the managed Zig compiler against the prebuilt runtime.
Developer builds on Windows use clang-cl and lld-link; native Linux builds use clang/clang++ and
`recomp/scripts/build_game.sh`. All three paths run the same lifted modules and runtime sources.

| Piece | Responsibility |
| --- | --- |
| `engine/weavecore/recomp` | The lifter, its C++ emitter, the module build definitions and the hook-site format |
| `engine/weavecore/runtime` | Execution: scheduler, kernel objects, services, RomFS and saves, NVN/Vulkan, audio, input, in-game menu and diagnostics |
| `engine/weavecore/game-build` | Configure and build `weavecore.exe`, the runtime checks and the tooling |
| `apps/emblemweave` | The launcher: dump validation, build orchestration, toolchain and CPU target, configuration, saves, mods, cheats and diagnostics |
| `crates/` | Supporting Rust tools: format parsing, the reference interpreter and experimental runtime work, used for verification and tooling |

The engine's own documentation is in `engine/weavecore/README.md` and `engine/weavecore/runtime/docs/`.
