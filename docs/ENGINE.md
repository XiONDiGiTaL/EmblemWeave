# Engine research and tooling

EmblemWeave plays the game through **WeaveCore**, based on [fefw-recomp](https://github.com/Goldoire/fefw-recomp), its **permanent primary engine**: the
lifter, generated game code, runtime, graphics, audio and services that Build the game and Play use. EmblemWeave is the launcher
around it, and that division does not change.

The Rust crates described here are supporting work: the recompiler in `crates/ew-lift` and the host services in `crates/ew-boot`,
reached through the opt-in `ew-run`/`ew-native` research path. They exist to verify the lifter, test host-service behavior and
measure how NVN work maps to Vulkan. They are not a second shipping engine, they do not replace WeaveCore, and Play does not
start them. WeaveCore remains the reference for every behavior the launcher ships; where it has already worked something out,
this work reads its code and docs, which its GPL-3.0 license allows.

This page is a research log, not a replacement roadmap. [docs/STATUS.md](STATUS.md) records the project's state and the
measurements taken on the game data. Native execution below is opt-in (`ew-run --native`), which is why the status page's older
rows read as though the runtime only interpreted.

## 1. Native execution (in the runtime, opt-in)

The runtime ran the game's code on the reference interpreter, roughly a hundred times too slow to play. The game's code is now
compiled ahead of time:

* `ew-native --module work/decoded/main --out build/native` lifts the whole main module, emits it as C in shards, compiles them
  in parallel with clang and links `ew_native.dll`.
* `ew-run --native build/native/ew_native.dll` runs every function the library has natively and interprets the rest. A native
  function can be entered at any of its blocks, so calls return into native code.
* Guest memory is read and written directly; every block charges its instructions to a budget, so guest threads are still
  rotated by the scheduler; supervisor calls, the system counter, exclusive monitors and halts behave as in the interpreter.
* `EW_NATIVE_CHECK=1` runs each native call on the side and compares its registers and stores with the interpreter, narrowing a
  difference down to the first block where the two part. It found the first native bug (a function entered mid-way restarted
  at its entry) and now passes the boot's first 300 million instructions.

Where it stands (10 November 2026, RX 7900 XT PC, 16 threads, 32 GB):

* The whole main module builds: 807,604 functions, 10.6 million instructions, 530 C files, compiled in about 16 minutes
  (8 jobs at below-normal priority, bounded by memory) into a 757 MB library; later builds only recompile files that changed.
* `EW_NATIVE_CHECK=1` finds no difference from the interpreter over the boot's first billion instructions. On the way it
  found two bugs in the generated code: functions restarting at their entry, and the LSE atomics (`ldadd` and friends)
  storing and returning the wrong values.
* A billion boot instructions take 12 s native against 22 s interpreted. Native functions call each other directly; what is
  left is the run loop's work around host calls: hot loops in the game call host functions (a shuffle calls the C
  library's random number generator every iteration), and every such call goes through the full run loop.

Next: serve simple host calls from inside native code without the full run loop (keeping the scheduler's view of new
threads correct); compile the SDK module too (it needs the lifter to work at the module's load address); `-O2` for hot
code.

## 2. Frame loop at speed

With native code, run the game headless to the title screen and into play, fixing the services it reaches (the audio
renderer's voice release is the last known blocker), as the interpreter runs did, but in minutes rather than hours.

## 3. Graphics

The game draws with NVN. EmblemWeave already tracks NVN's devices, memory pools, textures, programs, state and command buffers
(`nvn_*.rs`). Next:

1. ~~A Vulkan device and window (the `ew-gfx` crate) presenting the game's color buffers.~~ **Window and presentation are in.** `ew-gfx::present` owns a
   Windows window, its Vulkan surface and swap chain; the NVN layer untiles the presented swap texture straight out of its block-linear storage (RGBA8,
   BGRA8 and RGB10A2 so far) and uploads it on every present, scaled to the window. `ew-run --window` turns it on. What is on screen is still whatever
   the game last left in that texture, because clears and draws are not executed yet: that is the next step, and the first frame that is the game's own.
2. Textures: the Switch's block-linear layouts and its compressed formats, uploaded to Vulkan.
3. Shaders: the game's Maxwell/Ampere shader binaries translated to SPIR-V. This is the largest single piece; WeaveCore uses
   a MIT-licensed shader translator offline, and EmblemWeave can do the same as a build step before writing its own.
4. Draw calls, render targets, blending, depth and the rest of the pipeline state.

## 4. Audio and input

The audio renderer already runs the game's voices; its mixed output goes to the sound device. Keyboard and controller input go
to the game's HID state (`hid.rs`), with the bindings from the launcher's Controls page.

## 5. Launcher integration

There is no launcher switch to this research path. **Play** and **Build the game** continue to target WeaveCore; the
`ew-run`/`ew-native` binaries are built and tested separately, and are not shipped as the game. Saves and mods remain in the
layout WeaveCore uses, and any future experiment here must keep that layout and the launcher's existing workflows intact.

WeaveCore is the only engine the launcher selects. Older `engine/fefw-recomp` installations use the automatic startup
migration and cleanup described in [MIGRATION.md](MIGRATION.md); the retired engine is not a launch fallback.

The runtime already maps the game's memory in one host block rather than at the game's own addresses. That is a difference a
cheat engine would have to account for, and one reason this path stays research until it can be proven without changing what
EmblemWeave is.
