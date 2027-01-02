# Validating Play on a real Steam desktop

Everything else in this port has been exercised on the machine that built it: the
launcher opens a window, writes settings, and packages reproducibly. **Play
through Proton has not.** It needs a Steam installation, a Proton prefix and a
real GPU driver, and none of those exist in the build environment. This page is
the test that closes that gap: one person, one desktop, one recorded run.

`tools/proton_validation.sh` does the mechanical half: it sets up an isolated
copy of the launcher, starts it, and afterwards pulls out the three pieces of
evidence below into a report you can attach to the issue. You do the GUI part:
choosing the folder, pressing Play, saving in game.

## Status on 0.1.47: what is verified, and what is BLOCKED

This table is the record the release notes must follow. A row marked BLOCKED has
no recorded run, so no page, note or release text may say it works.

| Check | Status | Evidence or reason |
|---|---|---|
| Native Linux launcher builds and starts | **PASS** | `cargo build -p emblemweave --release`; the window opens and draws the Overview |
| Native Linux engine builds | **PASS** | ELF 64-bit x86-64 `weavecore`, built on the Linux test machine |
| Game builds from the provided files on Linux | **PASS** | ExeFS prepared, 12,088 shader blocks translated and validated, `result=pass` |
| Game launches on native Linux | **PASS** | `--play` reported presented frames at 60 fps |
| Cheats on native Linux | **PASS** | `cheat_write=yes`; the value was written and restored |
| Trinity Core on native Linux | **PASS** | static ELF `trinity-compat` payload present and loaded |
| Windows launcher under **Wine** | **BLOCKED** | no Windows launcher binary in this checkout, and no mingw or MSVC toolchain to build one; `wine` itself is installed |
| Windows launcher under **Proton** | **BLOCKED** | no Proton and no `umu-run` installed, and no Windows launcher binary to run |
| Windows engine build and launch | **BLOCKED here** | no Windows host on the validation machine. Windows gameplay itself was verified on a Windows test system on 2026-12-09/10; see [evidence/0.1.47/RELEASE_VERIFICATION.md](evidence/0.1.47/RELEASE_VERIFICATION.md) |
| Controller input on Linux | **NOT RUN** | no controller test has been recorded |
| Steam Deck Game Mode | **NOT RUN** (this Proton harness) | the harness needs a terminal and a desktop session; native Linux gameplay on Steam Deck is confirmed by a player report for 0.1.47 (issue #7, 18 December 2026) |

What the code does provide, and what a future run has to prove:

- The launcher picks a runner in this order: `EMBLEMWEAVE_LINUX_RUNNER`, Steam's
  Proton, `umu-run`, then `wine`. This is code, not a tested result.
- The Windows engine gets `Z:` paths for its `emblemweave.ini`; the native engine gets
  plain Linux paths. This is code, not a tested result.
- `tools/proton_validation.sh` is the harness that turns one desktop run into
  the evidence table below. It has not been run for 0.1.47.

Until a run is recorded, the honest sentence for any release note is:
**Wine and Proton are not verified for 0.1.47.**

## What the harness does, and does not do

- **It never touches your real saves.** The launcher is copied into a scratch
  folder with a `portable.txt` marker, so its settings, run folder (`play/`) and
  saves (`save/`) all live inside that scratch folder. Your own
  `~/.config/EmblemWeave` (or the install's `data/`) is not read or written.
- The engine is read from the install you point at, through `EW_ENGINE`, and is
  not copied. Its shader caches are shared with that install, as they would be
  in a normal run.
- It does **not** click anything. Pressing Play, playing, and saving are yours.

## What you need

- A Linux desktop session (X11 or Wayland) with Steam installed, and a working
  Proton (Proton Experimental is what the launcher prefers).
- A Vulkan-capable GPU with a real driver; software rendering will not present a
  frame in useful time.
- The **engine-backed** build, i.e. an archive made with
  `python3 tools/package_linux.py --engine`, or an extracted release folder whose
  `engine/weavecore/game-build/weavecore/build/release/weavecore.exe` exists. The
  `…-linux-x64-launcher.tar.gz` asset from CI contains no engine and **cannot
  play**; the preflight step says so if you point it at one.
- Your own extracted game folder (the one holding `exefs/`, `romfs/` and
  `control.nacp`), already working on Windows.

## Steps

The script needs only bash and coreutils, and the engine-backed archive ships it
at `tools/proton_validation.sh`. From the extracted folder it finds the launcher
and the engine on its own:

```sh
./tools/proton_validation.sh preflight                    # expect "preflight: ready."
./tools/proton_validation.sh
```

From a checkout, or from an archive without it (a launcher-only one carries no
engine, so there is nothing to play), pass the folder explicitly:
`./tools/proton_validation.sh --install /path/to/engine-backed-linux-install`.

The second command prints where its scratch install and report live, then opens
the launcher. If another EmblemWeave launcher is already open it stops first
and names it: the two would share the Proton prefix and the engine's cache
folders, so a failure could belong to either run. Close it and start again; no
report is written when it refuses. In the window:

1. **Game Setup**: choose the folder holding `exefs/`, `romfs/` and
   `control.nacp`.
2. **Overview → Play.** The game should open through Proton. First launch may
   take a while: Proton is creating the prefix.
3. **In game**: load a route (or start one), save to a slot, return to the
   title, then quit the game.
4. **Close the launcher window.** The terminal then writes the report.

Leave the terminal open until it does; Ctrl-C aborts without a report.

To force a specific runner (GE-Proton, a Wine build, umu), set
`EMBLEMWEAVE_LINUX_RUNNER` before running, as described in
[LINUX.md](LINUX.md). The harness records the runner lines the launcher printed
in `launcher-runner.txt`.

## What the report contains

`report.md` gives a verdict per check, then the evidence. The bundle
(`<dir>.tar.gz`) holds the report, a copy of `emblemweave.ini`, the compressed
`weavecore.log`, the save manifests before and after with their diff, and the
launcher's output.

| Evidence | Pass looks like | What a pass means |
|---|---|---|
| `emblemweave.ini` | The launcher wrote it, `[fs] save_dir` points at the scratch `save/`, `[engine] built_by` names the version | Play got far enough to build the run configuration for the game |
| `weavecore.log` | A line containing `gfx: first frame presented: <W>x<H>, format <n>, present mode <name>, frame 1` | The swapchain was created and the first `vkQueuePresentKHR` succeeded: something actually appeared on screen |
| `save/` diff | At least one file added or changed under `data/save` | The save you made in game reached the folder the launcher manages |
| `weavecore.log` fps lines | One or more `gfx: fps …` lines | The present loop kept running rather than stalling after the first frame |

The first-frame line is written by the present path itself, so it cannot appear
unless a frame reached the compositor.

## Reading a failure

| What you see | Most likely cause |
|---|---|
| No `emblemweave.ini` | Play never ran: Game Setup paths wrong, or the launcher refused to start the game |
| `emblemweave.ini` but no `weavecore.log` | The runner started but the game did not: check `launcher-stdout.log`, prefix creation, and that `weavecore.exe` exists |
| `weavecore.log` with no first-frame line | The device or driver: look at the error lines the report lists (`device lost`, `VK_ERROR…`) |
| First frame but an empty save diff | Either `fs.save_dir` was not the folder the harness watched (the report says this outright), or the save did not complete before the game exited |

## What a pass does not prove

A pass covers Play, presentation and one save. It says nothing about audio,
controller input or frame pacing over a long session. This Proton harness also
has no **Steam Deck Game Mode** run because it needs a terminal and a desktop
session; native Linux gameplay on Steam Deck is a separate path and is confirmed
by a player report for 0.1.47 (issue #7, 18 December 2026).

## Before you attach it

`emblemweave.ini`, `weavecore.log`, `report.md` and the launcher output contain your local
folder paths, and the log may contain your dump's path. Read the files once
before posting them publicly; strip anything you would rather not share, and say
if you did.
