# Engine history and upstream attribution

WeaveCore (`engine/weavecore`) is the recompilation engine maintained by the EmblemWeave project. EmblemWeave is not a fork of, and does not depend on, an installed fefw-recomp engine: the launcher, recompiler, runtime, build system, packaging and release pipeline are developed and shipped together in this repository under the EmblemWeave and WeaveCore identities.

The engine's code lineage began in **fefw-recomp**, the static recompilation of *Fire Emblem: Fortune's Weave* by [Goldoire](https://github.com/Goldoire/fefw-recomp) and its contributors, GPL-3.0. That original work and the later community contributions remain part of WeaveCore's history and are attributed here, in the [README](../README.md#-credits) and in [THIRD_PARTY.md](THIRD_PARTY.md). The baseline tree was brought into this repository in November 2026 and is maintained, extended, renamed and released here as WeaveCore. Legacy `fefw` and `fefw-recomp` names remain only behind documented compatibility and historical-attribution exceptions ([NAMING.md](NAMING.md)).

## The handover

In November 2026 the author of fefw-recomp said they would not continue the
project and removed the repository from GitHub. **Obersteinn** had saved the last
release, `fefw-recomp-0.2.0-win64.zip`, with its build tools and documentation,
and shared it so the work would not be lost
([archive](https://drive.google.com/file/d/1U8_QkcL7yxbW8eUTwGywHsynLCOCshHu/view)).
That archive is the only known copy of the 0.2.0 package.

## What this repository keeps

- **The engine** in `engine/weavecore`: the baseline tree brought in from the preserved 0.2.0-era sources (see [What the first audit got wrong](#what-the-first-audit-got-wrong)) and maintained here since as WeaveCore.
  It is committed here as ordinary files rather than as a submodule, since a
  submodule would point at a repository that no longer exists: a fresh clone is
  complete and needs no fetch step, and the vendored tree keeps its own
  `.gitignore` so game data and build output stay out. The copy carries the
  files, not the upstream commit history, which went with the repository;
  `git log` of EmblemWeave records when and why it was brought in.
- **`apps/emblemweave/data/dump_hashes.json`**, copied unchanged from the 0.2.0
  package's `tools/build/dump_hashes.json`. Game Setup hashes the user's ExeFS
  modules against it and reports whether they are the build the engine was tested
  with - update 131072, `main` build `db93b0125f48…` - or a different one.
- **Its build notes.** The 0.2.0 first-run build (verify the dump against the
  manifest, write an uncompressed copy of the ZBIC `main`, lift and compile with
  a resumable stamp) is the reference the launcher's own pipeline and its
  Build the game checks follow.

## What it does not ship

The packaged `weavecore.dll`, the bundled Python and Zig runtimes and the
standalone launcher's translation files stay out of this repository.
EmblemWeave has its own launcher, and the runtime is built from source here;
the engine's old standalone launcher has been removed from this tree.
One library is the exception: `renhdrum.dll` is vendored with its licenses at
`engine/weavecore/runtime/third_party/renhdrum` (MIT OR Apache-2.0), because
the haptics backends load it from beside `weavecore.exe` and there is no source
build of it in this repository. The archive itself contains no game data.

## Credit

- **Goldoire** and everyone who contributed to fefw-recomp: the engine, its
  runtime, its build tooling, and the research behind them. The baseline this
  project stands on.
- **Obersteinn**: preserving the final 0.2.0 release and passing it on, which
  kept the reference build, its build scripts and its tested-dump manifest
  available after the original repository was removed.

Both are credited in the [README](../README.md#-credits) and on the launcher's
About page.

## The 0.2.0 package, audited

The archive was compared against this tree file by file. Every build-tool file it carries is present here already: its
`tools/build/recomp` (41 files) is a subset of this repository's `recomp/` (135), its `sdk/` pieces (`weavecore.ico`,
`weavecore.manifest`, `weavecore.rc`, `weavecore_rt_api.h`, `weavecore_stub.cpp`) live in `game-build/weavecore`, `dump_hashes.json` is in
`apps/emblemweave/data`, and the runtime font it ships (`fonts/DejaVuSans.ttf`) is already committed at
`runtime/assets/fonts/`. `weavecore_fma.c` and `weavecore.lib` are products of its release-only `WEAVECORE_RT_DLL` build, which this
project does not use. Nothing from the package is missing here.

One delta is worth recording: the package's legacy `recomp/games/fefw/main.sites` (now `recomp/games/fortunesweave/main.sites`) is the only file whose contents differ from
this repository's, and its three extra lines point at two features the runtime does not implement yet, a real-time map
cursor step (`cursor_real_time`) and a stat radar chart. Copying the sites without the hooks would do nothing, so they
wait for whoever ports those two features.

## What the first audit got wrong

That audit compared the archive's **build tools** with this repository, not the
two runtimes with each other, and so declared the engine complete when it was an
earlier state of the same project. Compared properly, the folder Obersteinn kept
had 43 source files this repository did not, and 138 more had moved since:

- haptics (`gfx/haptic.cpp`, `nxrt/haptic.h`, the vendored `renhdrum.dll`): DualSense haptics and Switch Pro HD Rumble,
  with the standard two-motor rumble as the fallback,
- GPU ASTC decode and BC1 encode (`nvn_astc_gpu.cpp`, three compute shaders, a generator), and texture residency
  (`nvn_residency.cpp`), which ends the minutes-long CPU transcode on entering an area and gives video memory back,
- the CPU-variant build (`weavecore_cpu.h`, `weavecore_fma.c`, the `CPU_VARIANTS` in
  `weavecore_build.py`), which builds the lifted code for FMA3 processors or for older ones, and refuses to start a build
  the processor cannot run,
- the F1 live render state, the Overwolf Vulkan layer filter, FidelityFX DLL discovery, XeSS, F1 menu translation
  (`locales/zh.ini`), and the Linux packaging script.

So `weavecore_fma.c` was not a release-only artefact to leave out; it is part of the
compatible build that pre-Haswell processors need. In November 2026 that folder
was compared again and became the engine in this repository, with our launcher
unchanged: the Controls page now writes `[pad] haptic` and `[pad] haptic_strength`
instead of the `rumble` and `rumble_scale` keys nothing reads, the build copies
`renhdrum.dll` beside `weavecore.exe` where the runtime looks for it, and the shader
step relies on the harness's per-block journal instead of `--only-missing`.

This repository's `.nx` archive reader (`runtime/src/loader/nx.cpp` and
`nxrt/nx.h`) now runs alongside the `.nup` reader in the current runtime. A copy
is also kept in `target/engine-keep` for reference.

## The FE3H Recomp, inspected

A built install of *FE3H Recomp* v0.1.6 was inspected: an MIT-licensed static recompilation of
*Fire Emblem: Three Houses* built on [LAS Recomp](https://github.com/peiikai/LASRecomp) by Peiikai (also MIT), with the
Three Houses changes by onerag90. It is not a source tree: the folder holds
`fe3hrecomp.exe`, its DLLs, `cache/`, `extracted/`, a bundled Zig, a PyInstaller `lasgen`, and the only sources are six
files in `gamelib-src/` (`cpu.h`, `gamelib.h`, `simd.h`, `simd_fp.h`, `gamelib_entry.c`, an empty
`hle_symbols.txt`). Nothing from it is redistributed here.

What was taken: its Sharpening setting, four steps off / low / default / high. Our engine has had `[upscale] sharpness`
all along, applied live, but only the game's F1 menu could reach it; **Graphics > Sharpening** now writes it before
every start and adopts a value changed in the menu, the same way the upscaler is handled.

What was checked and already matches: `runtime/src/services/audren` carries the reverb commands, edge matrix and 3D
delay-line reverb their port had to add; shader stages are built on workers, linked from ready parts and only waited
for when nothing is ready, with the on-disk cache the play folder keeps; upscaling (FSR 1.0, NIS, FSR 3.1, DLSS/DLAA),
render scale, DLC discovery, movies and Atmosphere cheat codes are all present in the engine.

Two of its notes are worth keeping, and neither is a file to copy:

- `simd.h` lowers AArch64 FP/AdvSIMD to portable C with hardware-exact semantics (first signaling NaN quietened then
  the first quiet NaN, `FPCR.DN` default NaN, `FPCR.FZ` flushing, `FPCR.RMode` for arithmetic and conversions, the ARM
  estimate tables), and says plainly what it does not model (FPSR cumulative bits and QC, FP16 arithmetic). It prompted
  the same work here: `ew-lift` now applies `FPCR.RMode`, `FPCR.FZ` and `FPCR.DN` to every scalar operation in both the
  interpreter and the emitted C, so a function that changes a mode no longer diverges from the console. Vector
  operations (`simd.rs`) and FPSR's cumulative flags are still outside that, and the engine's own C++ recompiler keeps
  the equivalent gap recorded in `recomp/docs/GAPS.md`.
- Cheats that patch the main module's *code*. Their generator compiles the patched instructions beside the originals
  and picks at run time, because a recompiled game no longer runs the bytes a cheat rewrites. Our `cheats.rs` states
  the limitation instead. It is the one feature in their port that the cheats page cannot do.

## The Engage PC Recomp, inspected

A second install was inspected, *Engage PC Recomp* 0.1.0-alpha.6 at `5e0ce98f120bd669cb79d3b365d0da1d6d54145b`, MIT
(Valiantsin Dzerakh), built on TotK Recomp (also MIT). Unlike the FE3H install this one ships its sources: a Python
recompiler (`recomp/`, 4,951 lines), a C runtime (`runtime/`, 152 files), the setup and launcher GUIs, the tools, and a
bundled Python, LLVM and Ninja. Nothing from it is redistributed here; it
is MIT, which the GPL recompiler may take from the way it already takes from smo-recomp and SuperMarioWonderRecomp.

Three mechanisms are worth knowing about:

- **Patches with a run-time switch.** `recomp/patches.py` reads a patch table whose lines are `set <name> <env>
  <default>`, `build <module> <hash>`, `site <set> <module> <addr> <orig> <new>...` and `spin ...`. A patched site is
  lifted twice and the generated C runs `if (rt_patch_on[set]) { replacement } else { original }`, so a code patch is
  switched from the menu instead of being fixed at generation time. Runtime-owned values live in a reserved 4 KiB page
  after the module image (`@page:x<n>` encodes `adrp` to it). Our `load_sites` has `patch <addr> <orig> <new>`, which is
  compile-time only, and is the only feature in it this project cannot express.
- **Spin-wait detection.** `tools/spin_waits.py` (adapted from nxnative, MIT, Copyright (c) 2026 seedds) proves a loop
  cannot leave by itself - only loads, register and flag arithmetic, direct branches and barriers on every path back,
  nothing live at the head written - and names its back-edges. Those are lifted as `rt_spin_gate(c, head); goto head`,
  which slows the poll and hands the virtual core to a waiting thread. Our kernel already blocks in
  `kernel/busy_mutex.cpp`, but there is no static detector to find loops that burn a core without one.
- **Static jump-table resolution.** `recomp/jumptables.py` (1,345 lines) walks back from the `br` over its block and
  predecessor blocks, evaluates paths symbolically, and iterates tables and function-wide facts to a common fixpoint; it
  handles a dispatch block placed elsewhere (`b.ls`), `ccmp` chains and table bases hoisted out of loops. Our
  `nxrecomp/jumptables.py` (287 lines, adapted from SuperMarioWonderRecomp) covers clang's compressed tables and
  table-relative `ldrsw` tables, and falls back to a dispatch over the function otherwise. That fallback is why
  [STATUS.md](STATUS.md) still calls jump tables partial.

What the engine already has that they also needed: the same site kinds minus the run-time switch (`patch`, `inline`,
`midhook`, `entryhook`, `dynimm`, `noinline`, `jtable`), C++ exception lifting, a config file, an audio mixer with
reverb, ASTC decoding, FSR shaders and an extractor that unpacks `.nsp`.

One experiment did not transfer: their `tools/spin_waits.py` run against this title's ExeFS stops in `recomp/nso.py` with an
LZ4 block error on the first module it opens, so their readers cover their module set rather than this title's. The tools are
Engage-specific; the three designs above are not.
