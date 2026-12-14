# Native Linux gameplay — EmblemWeave 0.1.47 on Arch Linux

**Screenshot:** [native-linux-gameplay-arch.png](native-linux-gameplay-arch.png)
**Captured:** 2026-12-14, 07:22 EST (12:22 UTC)
**EmblemWeave version:** 0.1.47, from the published Linux package `EmblemWeave-v0.1.47-linux-x64.tar.gz`
(SHA-256 `2571c100c23c909a5ab21396bf2d531950352f28bde4c6f2b535b4d88a554c83`), extracted to a temporary folder.

## Machine

| | |
| --- | --- |
| Distribution | Arch Linux (rolling), `/etc/os-release` `ID=arch`, `BUILD_ID=rolling` |
| Kernel | `7.3.8-arch1-1`, x86-64 |
| Desktop | KDE Plasma 6.8.4 |
| Session | Wayland (`XDG_SESSION_TYPE=wayland`, `WAYLAND_DISPLAY=wayland-1`) |
| GPU | AMD Radeon RX 7900 XT (Navi 31, `0x744c`) |
| Driver | `amdgpu` kernel driver; Mesa 26.3.1 (radeonsi, RADV NAVI31, ACO) |
| Display | 2560x1440, 180 Hz |

Arch Linux has no numbered release, so none is given: the kernel and the desktop versions above are the
identifying versions of this install.

## What the screenshot shows

The full 2560x1440 screen with the game fullscreen: the Chapter 1 battle map "The White Bird" mid-battle,
with the unit panel for Eshmel open on the left (Guardian, Lv 40, HP 42/53, The Nameless), the player's
units and enemy units on the map, the minimap, and the `Toggle Threat Range` / `Settings` hints. The image
is the unmodified KDE Spectacle screen capture; nothing is cropped, scaled or retouched, and no other
window is in it.

## Why this is the native build, not Wine

* The launcher was started from the extracted 0.1.47 Linux archive: `./EmblemWeave --play --game
  "/mnt/Samsung870/FEFW/FEFW ROM/131072"`. The only other file in that folder that runs is the native engine.
* The running process was
  `/tmp/ewp-0147/EmblemWeave-v0.1.47-linux-x64/engine/fefw-recomp/game-build/fefw/build/release/fefw`,
  and that file is `ELF 64-bit LSB pie executable, x86-64, dynamically linked, interpreter
  /lib64/ld-linux-x86-64.so.2, BuildID[sha1]=cfdaf45e1191a816014281c008b9e8ee4def6005`.
* No `wine`, `wineserver`, `proton` or `umu-run` process existed during the run.
* No Windows executable was started, and no Windows toolchain or SDK is installed on this machine for this
  run.

Engine log facts from the same run (`play/fefw.log`):

```
gfx: using GPU 0: AMD Radeon RX 7900 XT (RADV NAVI31) (default rule)
play: presentation: fifo, vsync on, 4 image(s), 3 frames in flight, pacing to 60.0 fps, display 180 Hz
gfx: first frame presented: 2560x1440, format 44, present mode fifo, frame 1
```

The launcher's own `--play` report from the same session: `result=pass`, `alive=yes`, `attach=ok`,
`host_import=available` (the driver imports the game's own pages, so no per-frame copies), and its unit
write probe read a unit at `0x7806d961ec`, wrote 999, read it back and restored 42.

## How the game was driven

Input came from a **virtual Xbox 360 pad** created through `/dev/uinput`; the engine logged it as
`platform: gamepad 6 added: "Xbox 360 Controller" 045e:028e gamepad=1` and `play: controller 6 connected`.
The pad sends the same kernel input events a physical controller sends. No keyboard or mouse input was sent
to the game and no other window received input. The sequence was: pad **A** on the title screen, **A** on
**Continue**, **A** on **Continue from where you left off?** for the existing Chapter 1 save ("The White
Bird", Eshtmel 0:06), then the battle loaded.

## Limits of this evidence

* **One machine, one GPU, one driver.** This says nothing about NVIDIA, Intel, other Mesa versions or
  distributions.
* **Steam Deck, SteamOS and Game Mode were not tested.** No Deck hardware was involved.
* **No mods were run.** The install had no mods enabled. Windows code-mod DLLs cannot load into the native
  runtime (`runtime/src/services/mods_dll.cpp`); RomFS mods and `.ips`/`.pchtxt` patches are unaffected by
  that limit but were not exercised here.
* **No performance claim is made from this capture.** The battle ran between about 24 and 38 fps on this
  machine with the default settings; this note does not measure or compare frame times, and the 60 fps
  figure in the earlier 2026-12-12 record belongs to that session.
* **No clean exit was observed.** The run was stopped after the capture with `SIGKILL`, because `SIGTERM`
  deliberately no longer ends the game (`runtime/src/gfx/platform.cpp`). Saves were not written by this
  session beyond what the game did on its own.
* The save slot in the screenshot is an existing save from this machine, copied into the temporary profile
  so the published package would have something to continue. The original save folder was only read.
