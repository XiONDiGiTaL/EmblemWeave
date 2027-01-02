# WeaveCore

The native game runtime and recompilation engine integrated into EmblemWeave. It is a native PC port of **Fire Emblem: Fortune's Weave**
(Nintendo Switch 2), made by static recompilation: the game's code is translated to C++ and compiled into a regular program that runs on a
small runtime standing in for the console's system software and draws with Vulkan. It is not an emulator.

> [!IMPORTANT]
> **No game files are included or downloadable here.** This project contains only its own tools and runtime. To play, you need your
> own legally dumped copy of the game; everything that reads the game happens on your PC. See [LEGAL.md](LEGAL.md).
>
> Not affiliated with or endorsed by Nintendo or Intelligent Systems.

## Features

- Runs natively on Windows and Linux, with no emulator in between
- 60 or 120 FPS modes, any output resolution, render scale and a temporal upscaler
- Ultrawide (21:9, 32:9 or any wider shape): a wider view with the menus and HUD kept at 16:9 in the center
- Windowed, borderless or fullscreen
- Keyboard or any controller, with matching button prompts
- An in-game settings overlay (**F1**)
- EmblemWeave sets everything up from your dump, with nothing else to install

## Requirements

- Windows 10 or 11, 64-bit, or Linux x86-64 (see the [Linux guide](../../docs/LINUX.md))
- A 64-bit CPU with SSE4.2, POPCNT and CMPXCHG16B: an Intel Core i3 / i5 / i7 (2008) or newer, or an AMD FX (2011) / Ryzen or newer. The build targets your processor: CPUs with FMA3 (Intel Haswell 2013, AMD Piledriver 2012 and newer) get the faster build, older ones such as Sandy Bridge, Ivy Bridge and Xeon E5 v1 / v2 a compatible build that plays the same, a little slower. Older processors (Core 2, AMD Phenom) are not supported; EmblemWeave and `weavecore.exe` say so instead of crashing
- A GPU with Vulkan 1.3 and an up-to-date driver
- 8 GB of RAM minimum (16 GB recommended) and about 30 GB of free disk space
- Your own decrypted dump of the game at update **131072**, in one of these forms:
  - a folder with `exefs\` and `romfs\`
  - a dump folder with `base\` and `updates\<version>\`
  - a [`.nup`](https://github.com/a55uka/nup) package

## Getting started

Use EmblemWeave, the launcher at this repository's root. It checks your dump, builds the game on your PC and prepares the shaders;
the first setup takes a while, and you can pause it and continue later. The engine's old standalone launcher has been removed. For a
direct source build, see [docs/BUILDING.md](docs/BUILDING.md).

Your saves are in the `save\` folder in EmblemWeave's data folder, beside the run folder.

### Settings

EmblemWeave's **Graphics** and **Audio** pages cover resolution, frame rate, upscaling, window mode, sound and controls. Press **F1** in game for
the overlay. Every option is described in [runtime/docs/CONFIG.md](runtime/docs/CONFIG.md).

### Game language

**Game Setup > Region > Language** (or **F1 > Advanced > Game > Language and localization**) picks the language of the game's text and voices: Japanese, English (US or UK), French,
German, Italian, Spanish, Korean and Chinese (Simplified or Traditional). *Automatic*, the default, follows your Windows display
language and uses English when the game has no translation for it. The change applies the next time the game starts.

### DLSS (NVIDIA RTX only)

NVIDIA's files cannot be shipped here, so DLSS stays off until they are installed. In EmblemWeave, open **Graphics > Upscaler files**
and press **Download** beside DLSS: the launcher fetches the official files over HTTPS and verifies them against pinned SHA-256 hashes.
For a direct source build, take the files from NVIDIA's
[Streamline SDK](https://github.com/NVIDIAGameWorks/Streamline) (v2.x, the `bin/x64` folder of the release, not the development one) and
put these four files in a folder named `upscalers\streamline` next to `weavecore.exe` in the run folder:

```
sl.interposer.dll   sl.common.dll   sl.dlss.dll   nvngx_dlss.dll
```

Then choose **DLSS** (or **Automatic**, which picks DLSS when the files and an RTX GPU are there) in **Graphics > Upscaling**, and restart the game. `weavecore.log` says `Streamline ... started` and `DLSS (Streamline)` when it works. The folder can be somewhere else:
set `[upscale] dlss_dll` in `emblemweave.ini` (or `NXRT_UPSCALE_DLSS_DLL`); the launcher's **Graphics** page finds the files and writes the key.

For DLSS frame generation (RTX 40 or newer, with Windows' hardware-accelerated GPU scheduling on) add five more files from the same
folder: `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`, `nvngx_dlssg.dll` and `NvLowLatencyVk.dll`.

On an RTX 30 or older GPU, NVIDIA's own files refuse frame generation. Some community mods replace some of these files to run it on
older GPUs. We don't ship or support them. If you use one, put its files in the same `upscalers\streamline` folder, replacing the
originals as the mod says, and set `frame_gen_any_gpu = 1` under `[dlss]` in `emblemweave.ini` in the run folder (or the environment
variable `NXRT_DLSS_FRAME_GEN_ANY_GPU=1`). The game then no longer turns frame generation off just because Streamline says the GPU
is too old, and the mod's own answer decides. `weavecore.log` shows the outcome on its `framegen` and `dlss` lines.

### FSR 4 / 3 (AMD FidelityFX)

FSR 4.1.2 / 3.1 upscaling and FSR 3 frame generation need AMD's signed FidelityFX files. In EmblemWeave, open
**Graphics > Upscaler files** and press **Download** beside FSR 4.1.2 / 3.1: the launcher fetches the official files from AMD's
[FidelityFX SDK](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK) repository over HTTPS and verifies them against pinned
SHA-256 hashes. The SDK 2.4 provider uses FSR 4.1.2 on supported Radeon GPUs and FSR 3.1 otherwise. For a direct source build, put
the files in `upscalers\fsr` next to `weavecore.exe` in the run folder (create the folder). See [docs/GRAPHICS.md](../../docs/GRAPHICS.md) for which modes need which files:

```
amd_fidelityfx_upscaler_vk.dll   amd_fidelityfx_loader_vk.dll   FSR 4.1.2 / 3.1 upscaling (Kits/FidelityFX/signedbin of tag v2.4.0)
amd_fidelityfx_vk.dll                                            FSR 3.1 alone or FSR 3 frame generation (PrebuiltSignedDLL of tag v1.1.4)
```

Choose the AMD FSR upscaler and/or **AMD FSR 3 frame generation** in **Graphics > Frame generation** (Advanced mode), then restart the game. Frame generation adds one generated frame between two real ones; the HUD and text are taken from the real frames, so they
stay sharp. It works best with VSync off on a 120 Hz or faster display: with VSync on the game renders at most half the refresh
rate, and on a display slower than twice the game's frame rate generation pauses. EmblemWeave's **Graphics > Upscaler files** panel
shows whether the files are found; `[upscale] fsr_dll` in `emblemweave.ini` (or `NXRT_UPSCALE_FSR_DLL`) can point to another folder. If a file is missing, `weavecore.log` names it and the game carries on with TAAU (or without frame generation).

### XeSS (any GPU, best on Intel Arc)

XeSS needs Intel's `libxess.dll`. In EmblemWeave, open **Graphics > Upscaler files** and press **Download** beside XeSS: the launcher
fetches the official file from the [XeSS SDK 3.0.2](https://github.com/intel/xess/releases/tag/v3.0.2) release over HTTPS and verifies
it. For a direct source build, put `libxess.dll` from `bin/` of that release in `upscalers\xess` next to
`weavecore.exe` in the run folder (create the folder). It also needs the
[Microsoft Visual C++ 2015-2022 Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe). Then choose **Intel XeSS** in **Graphics > Upscaling** and restart the game. If the file or the runtime is missing, `weavecore.log` says so and the game uses TAAU.

### Keyboard and controller

Any controller works, and so does the keyboard, with no setup. The button prompts in the game follow the one you used last: press a
key and they show keys, touch the controller and they show its buttons. The keyboard drives the Switch buttons the game knows:

| Keys | Switch | |
|---|---|---|
| W A S D | Left stick | Move |
| Arrow keys, I J K L | Right stick | Camera |
| Enter, Space | A | Confirm |
| Esc, Backspace | B | Back |
| R | X | |
| F | Y | |
| Q / E | L / R | E: dash in town |
| Z / C | ZL / ZR | C: map in town |
| Tab | + | Menu |
| M | - | |
| 1 2 3 4, or numpad 8 2 4 6 | D-pad up, down, left, right | |
| V / B | Left / right stick click | |

The movement keys push the stick all the way. **F1** (settings), **F2** (frame rate counter) and **Alt+Enter** (full screen) are
the runtime's own keys. **F1 > Controls** lists the keys as they are now. To leave the game cleanly, use **Quit game** at the
bottom of the F1 menu (click it twice) or close the window (**Alt+F4**): both save the settings and end the game normally.

To change a key, close the game and edit `[bindings.all]` in `controls.ini` in the run folder (the game creates it on its first
start). Each line is `key = action`:

```
[bindings.all]
W = move_forward
Return = btn_a
G = btn_x
X = none
```

Left side: a key name (`Return`, `Space`, `Left Shift`, `Up`, `Keypad 8` ...). Right side: `move_*`, `look_*`, `dpad_*`, `btn_a`,
`btn_b`, `btn_x`, `btn_y`, `btn_l`, `btn_r`, `btn_zl`, `btn_zr`, `btn_plus`, `btn_minus`, `btn_lstick`, `btn_rstick`, or `none` to
switch a key off. An older `controls.ini` gets the keys above added at the next start (only keys you have not bound yourself; the
old file is kept as `controls.ini.bak`). To go back to the default keys, delete the `[bindings.*]` sections. Controller options (stick dead zones,
button mapping, prompts) are under **Controls** and **F1 > Advanced > Controls**.

### Mouse

The game has its own mouse controls, made for the Switch 2's Joy-Con 2 used as a mouse, and the PC mouse drives them. Move the mouse
or click and the game switches to its mouse controls (its prompts show mouse buttons); press a key or touch the controller and it
switches straight back. Whichever you used last is in control.

- **Bases, dungeons:** the mouse turns the camera, left click talks, opens and attacks, right click cancels or opens the menu, the
  wheel zooms the camera while standing still. Walk with WASD or the stick.
- **Battle maps:** the mouse moves the map cursor (faster when you move it faster), left click selects and confirms, right click
  cancels.
- **Menus:** moving the mouse up or down moves the selection, left click confirms, right click goes back.

While the game is in its mouse controls the Windows pointer is hidden and kept in the window (it comes back where the game's pointer
was). A key, the controller, **Alt+Tab** or **F1** frees it. The game's own **System > Mouse Controls** page shows every button, and
its **System > Settings** set the speeds: the rows marked (Mouse) on the General, Battle and Bases/Dungeons tabs (camera
sensitivity, map cursor speed, menu cursor speed), and **Method for Switching to Mouse**, which should stay automatic. Leave the
game's angle calibration alone (a desk mouse needs none; **Reset Calibration** undoes it). **F1 > Controls > Mouse** has the PC side:
mouse controls automatic, always or off, and the mouse speed before the game's own (`[mouse] jc2_speed` in `controls.ini`).

On battle maps, hold **Y** (keyboard **F**) to move the cursor faster with the stick or keys.

### DLC

DLC is used when you dump it from your own copy, like the game. Put each add-on in `dlc\<title id>\romfs` of your dump folder (next
to `exefs\` and `romfs\`, or next to `base\` and `updates\`). A `.nup` with add-ons is unpacked that way on its own. **Overview** lists the DLC it found.

### Mods

RomFS mods go in the `mods\` folder in EmblemWeave's run folder, in the layout emulators use:
`mods\<mod name>\romfs\...`. Files in a mod replace the game's files at the same path. If two mods change the same file, the mod
whose name sorts last wins, so you can name them `01-...` and `02-...`. Rename a mod to start with `-` or `_` to turn it off. Code
mods (a DLL and its `.sites` file) are loaded by the runtime. The engine does not apply `exefs/` `.ips` / `.pchtxt` patches at run time, because the game code is compiled ahead of time; EmblemWeave's launcher can instead apply supported patches to its uncompressed copy of `main` before the lift. Patch support has shipped since 0.1.37; the game version 1.1.1 is not verified.

### Updating to a new release

Use EmblemWeave's updater or install a newer release into the same folder; your `save\` and `mods\` folders stay in place. Press **Build the game** (or **Rebuild**) on **Overview** only if the engine sources changed; a valid build is reused.

## Troubleshooting

- **"These game files are a different version"**: only update 131072 is supported. Check that you dumped the update, not only the
  base game.
- **Build stopped or failed**: press **Build the game** again to continue where it stopped. The status bar, **Diagnostics** (activity log and last task log) and **Troubleshooter** show what went wrong.
- **The game closes or freezes**: look at `weavecore.log` in EmblemWeave's run folder, and update your GPU driver.

## Reporting problems

Open an [issue](https://github.com/XiONDiGiTaL/EmblemWeave/issues) with `weavecore.log`, your operating system, GPU, driver and the release you used. Please do not attach
game files or anything made from them.

## Building from source

See [docs/BUILDING.md](docs/BUILDING.md). Contributions are welcome.

## Credits

This project stands on the work of others. Thank you.

- [nxrecomp](https://github.com/drakolordx7/nxrecomp) by drakolordx7: the recompiler this is built on.
- [pokopia-recomp](https://github.com/drakolordx7/pokopia-recomp) (drakolordx7) and [featureJosh/pokopia-recomp](https://github.com/featureJosh/pokopia-recomp)
  (featureJosh): the runtime and tools this project started from (GPL-3.0).
- [nxnative-penis6](https://git.eden-emu.dev/penis6/nxnative-penis6) by seedds (MIT): the movie decoder front end, its dav1d copy and
  several hardware facts (notices in `runtime/THIRD_PARTY_NOTICES.md`).
- [metrist38/fefw-recomp](https://github.com/metrist38/fefw-recomp): the frame-rate fixes; the movie decoder's thread priority, automatic
  thread count and decode-ahead work; and the frame-fix site map `[fortunesweave] frame_fixes` follows.
- [xinthefreefallxai/ObeliskChamber](https://github.com/xinthefreefallxai/ObeliskChamber): another fork based on fefw-recomp, with updates
  beyond 0.2.0; its import-freeze write-watch race fix, and the performance, stability and frame-pacing findings reviewed while adapting this engine.
- [Kompas9's Switch-Game-Patches](https://github.com/Kompas9/Switch-Game-Patches) (MIT): the Fortune's Weave ultrawide patch, whose sites and
  findings `[fortunesweave] ultrawide` re-implements as runtime hooks; also the alpha-test shader variant, shader preparation and quieter logs.
- [Fortune's Eden](https://github.com/TheSneakyBadger/Fortunes-Eden) by TheSneakyBadger (GPL-3.0-or-later), whose map started from Jbuck7's
  60 FPS cheat: the per-frame sites and scaling rule `[fortunesweave] frame_fixes` re-implements as runtime hooks.
- [CheezerWheezer/CheezyEmu](https://github.com/CheezerWheezer/CheezyEmu): an independent Switch 2 emulator; its frame-pacing and
  shader-stutter diagnostics were reviewed for this work, with no code copied.
- [Eglantine](https://github.com/Eglantine-Community/Eglantine) (GPL-3.0-or-later): an emulator whose renderer, texture and upscaler work
  was reviewed for portable findings, with no code copied; its Fire Emblem DLSS preset finding sets the default below.
- [Ryujinx](https://git.ryujinx.app/ryubing/ryujinx) (MIT): shader translator (and tiling reference code); [Mesa](https://gitlab.freedesktop.org/mesa/mesa) NAK (MIT).
- SuperMarioWonderRecomp (MIT); smo-recomp, ScarletNX and ssbu-recomp (GPL-3.0); [yuzu and Eden](https://git.eden-emu.dev/eden-emu/eden)
  (GPL); libnx (ISC); LLVM libc++abi (Apache-2.0 with LLVM exceptions).
- [Hookshot](https://github.com/NotRexed/Hookshot) (GPL-3.0) and SkyboundTotk: the RomFS mod folder layout and rules followed here, so
  mods work the same in both.
- [zbic](https://github.com/kinnay/zbic) by Yannik Marchand (GPLv2; managed by the launcher's Python environment, not included here): ZBIC decompression.
- [dav1d](https://code.videolan.org/videolan/dav1d) (BSD-2-Clause), [libvpx](https://chromium.googlesource.com/webm/libvpx) (BSD-3-Clause),
  [Zstandard](https://github.com/facebook/zstd) (BSD), [SDL3](https://github.com/libsdl-org/SDL) (zlib), volk, VulkanMemoryAllocator, Dear ImGui (MIT),
  Vulkan-Headers (Apache-2.0 or MIT).
- [astc-encoder](https://github.com/ARM-software/astc-encoder) (Apache-2.0), [bc7enc_rdo](https://github.com/richgel999/bc7enc_rdo)
  (MIT or public domain), ISPC (BSD-3-Clause).
- AMD FidelityFX / FSR SDK headers (MIT), NVIDIA Image Scaling (MIT), NVIDIA Streamline headers (MIT). No AMD or NVIDIA binaries
  are included; FSR and DLSS files are not distributed.
- [Sascha Willems' Vulkan samples](https://github.com/SaschaWillems/Vulkan) (MIT): the stand-in shader test corpus.
- [Kenney input prompts](https://kenney.nl/assets/input-prompts) (CC0), DejaVu fonts, [Lucide](https://lucide.dev) icons (ISC).

Licence texts: `runtime/THIRD_PARTY_NOTICES.md`, `recomp/THIRD_PARTY.md`, `tools/*/licenses/`, `tools/textures/THIRD_PARTY.md` and the
license files inside `runtime/third_party/`. All of these licenses are compatible with the GPL-3.0 this project is released under.

## License

GPL-3.0 ([LICENSE](LICENSE)). Third-party code keeps its own license.
