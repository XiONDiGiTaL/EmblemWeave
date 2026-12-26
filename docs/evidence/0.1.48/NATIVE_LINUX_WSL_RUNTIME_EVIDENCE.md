# EmblemWeave 0.1.48 development tree: native Linux runtime record from WSL2, 2026-12-26

**Source:** `38a8cea4fb6d2b15da4fdadea41c3bebdf7cbf39` (`main` at the time of the test), unmodified.
**Status:** native build **PASS**; launch, rendering, title flow, save read and save-load start **PASS** in WSL2 on
software Vulkan (`llvmpipe`). **Hub and gameplay not reached**; audio **not verified**; keyboard input **not
confirmed**; the run ended with SIGKILL, not with a clean exit.

This page records what the native Linux `fefw` build does against the real game dump when the only Vulkan device is
the CPU renderer `llvmpipe`. It is evidence that the 0.1.48 development tree builds and runs as a native Linux
program without Wine or Proton. It is **not** desktop GPU evidence and **not** gameplay evidence. The desktop
gameplay records stand separately:

* [0.1.47 native Linux validation](../0.1.47/NATIVE_LINUX_0147_VALIDATION.md)
* [0.1.47 native Linux gameplay evidence](../0.1.47/NATIVE_LINUX_GAMEPLAY_EVIDENCE.md)

## 1. Environment

| | |
| --- | --- |
| Host | Windows 11, AMD Ryzen 7 5700X3D (8 cores, 16 threads), 31.9 GB RAM, AMD Radeon RX 7900 XT |
| Linux environment | WSL2, Ubuntu 24.04 LTS, kernel `6.6.87.2-microsoft-standard-WSL2`, x86-64, 15.6 GiB RAM (15,954 MiB) |
| Vulkan device | `llvmpipe (LLVM 20.1.2, 256 bits)`, API 1.4.318, driverInfo `Mesa 25.2.8-0ubuntu0.24.04.5 (LLVM 20.1.2)` |
| Display | Xvfb `:77`, 1280x720x24, no window manager; `DISPLAY=:77`, `WAYLAND_DISPLAY` unset; input with `xdotool` (XTEST) |
| Compilers | clang 18.1.3, cmake 3.28.3, ninja 1.11.1, Python 3.12.3 |
| Lifter environment | virtualenv from `engine/fefw-recomp/recomp/requirements-player.txt`: capstone 5.0.9, lz4 4.4.5, zbic 1.0.1.post1, zstandard 0.25.0 |
| Game data | Own dump, update 131072. ExeFS prepared from `X:/FEFW/FEFW ROM/131072/exefs`: `main` 35,345,176 bytes, SHA-256 `f70b55371d25628e4f19fb2406ea80b95c5e2611dae21886201032988d8e07e4`, build ID `DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`. RomFS: 252,686 files, 29,037,945,728 bytes, `Fs.bin.zst` MD5 `2b09e94831d2e1059897349a56da1ca4`. |
| Shaders | Shader cache from the Windows 0.1.48-beta.2 install (`12,012` `.spv` files and `spirv.preload.pack`) |
| Save | Copy of the accepted profile save folder with QA save `S01_hub_ch4_dagsion` in slot `000/Auto` (57,195 bytes, MD5 `b735a148b495846dbac017363772ab67`) |
| Mods | None (`mods: mods folder ...: 0 installed`) |

**The video card is not usable in WSL.** The RX 7900 XT is not passed through to the WSL distribution, so Vulkan
exposes only the CPU renderer `llvmpipe`. All frame rates below are software-rendering numbers on 16 CPU threads. They
do not describe desktop GPU performance.

## 2. Native build

Source archived from `38a8cea4` into a directory outside the repository. Clean build directories, fresh lift.

```
cd engine/fefw-recomp
NX_PYTHON=<venv>/bin/python NX_BUILD=<build>/native-fefw-build NX_GAME_BUILD=<out>/game \
FEFW_GEN=<out>/lift/fefw FEFW_EXEFS=<run>/exefs NXRT_DEPS_DIR=<deps> \
NX_JOBS=16 FEFW_LIFT_JOBS=8 bash recomp/scripts/build_game.sh fefw
```

* exit 0 after 13 min 19 s (20:40:36Z to 20:53:55Z); the script printed its disclaimer: *"It reads the ExeFS and
  RomFS of your own dump at run time; nothing from the dump is copied into the build."*
* lift cache: fresh (0 shards reused in all modules); every module reports `not translated 0`:

| Module | Functions | Instructions | C++ files | Not translated |
| --- | ---: | ---: | ---: | ---: |
| `main` | 99,509 | 6,752,439 | 153 | 0 |
| `sdk` | 45,806 | 2,120,873 | 50 | 0 |
| `subsdk0` | 1,894 | 228,919 | 5 | 0 |
| `subsdk1` | 9,796 | 601,981 | 14 | 0 |
| `subsdk2` | 1,545 | 131,391 | 3 | 0 |
| `rtld` | 44 | 2,404 | 1 | 0 |
| **Total** | **158,594** | **9,838,007** | **226** | **0** |

* build steps: the lifted-module build reached `[244/244]`, the game build `[667/667]`.
* compiler warning lines: 308, mostly `comparison of integers of different signs` and `std::filesystem::u8path`
  deprecation; no error.
* output `game/fefw`: 196,506,904 bytes, SHA-256 `f33e8a8121c2ff20be608c0423d3d9ba9cfa578124a84a1377aec3137cdfca73`,
  `ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), dynamically linked, interpreter /lib64/ld-linux-x86-64.so.2, BuildID[sha1]=5598407533e176a40bc7c8de41fd24117c446eb1, for GNU/Linux 3.2.0, not stripped`.
* `ldd`: the only shared library that is not from the base system is `libdav1d.so.7`.
* `fefw --list-gpus`: `GPU 0  llvmpipe (LLVM 20.1.2, 256 bits)  cpu  16729178112`.
* No Windows executable, no Wine and no Proton was used in the build or in the run.

## 3. Run setup

The run directory is outside the source tree. `[fs] romfs`, `exefs`, `save_dir`, `mods` and `[nvn] shader_cache` point
to it.

* `fefw.ini`: paths to the run directories and `[engine] built_by = native-linux-evidence`. Non-default keys used
  for this software-rendering run: `[nvn] gpl_threads = 2` (default 4 on 16 CPUs), `compile_priority = idle`,
  `compile_eco = 1`; `[diag] watchdog_seconds = 30`; `[fefw] fps60 = 1`; `[upscale] quality = native`;
  `[dlss] upscaler = auto`. No `[gfx] gpu` override: the engine selects `llvmpipe` automatically. The other keys
  match the documented defaults ([CONFIG.md](../../../engine/fefw-recomp/runtime/docs/CONFIG.md)).
* `controls.ini` (beside `fefw.ini`; copied from the beta.2 desktop file, changed keys): `window_mode = windowed`,
  `width = 1280`, `height = 720`, `vsync = 1`, `fps_limit = 60`, `render_scale = 50`, `astc_quality = fast`,
  `astc_bc = bc1`, `shader_prewarm = 0`.
* environment: `DISPLAY=:77`, `NXRT_GFX_LOG_FPS=1`, `NXRT_DIAG_WATCHDOG_SECONDS=30`.
* launch: `fefw --ini <run>/fefw.ini`; the engine log is `fefw.log`, stderr is `run.out`.
* window: `Fire Emblem: Fortune's Weave`, 1280x720 at 0,0 on the Xvfb root window.

## 4. Run 1: RomFS on the Windows drive (9p) did not present a frame

In the first run, `[fs] romfs` pointed at the dump on `X:` (`/mnt/x/FEFW/FEFW ROM/131072/romfs`, a WSL 9p share).

* Startup reached `gfx: using GPU 0: llvmpipe` (0.088 s), the 1280x720 swapchain, the passing ASTC GPU self-test,
  and `fs: RomFS: listing the folders of /mnt/x/... on 4 thread(s)` at 0.812 s.
* The log then stopped at line 204. The main thread was in state `D<sl` in `p9_client_rpc` (a 9p file call); no
  frame came after more than 2 minutes; the watchdog wrote `freeze: no frame for 10 s` dumps to stderr; the Xvfb
  screenshot was black. The run was stopped with SIGKILL.
* Cause: the RomFS has 252,686 files (215,736 in `Sound`), and per-file 9p round trips over the Windows drive are too
  slow for RomFS setup. This is a WSL 9p I/O limit, not a defect of the Linux runtime.

Change for Run 2: the RomFS was copied to the WSL ext4 disk. Files outside `Sound` were copied directly; `Sound`
was moved through a Windows tar archive to avoid 215k small 9p file reads. Verification of the copy: 252,686 files,
29,037,945,728 bytes, `Fs.bin.zst` MD5 equal to the source (`2b09e94831d2e1059897349a56da1ca4`).

## 5. Run 2: RomFS on ext4

Started about 21:40Z and stopped with SIGKILL at 22:03:47Z (log time 1419 s; 8,493 log lines in the saved copy).

Raw artifacts are kept beside this page: [fefw-run2.log.gz](fefw-run2.log.gz) (the full engine log) and
[run2-stderr.out.gz](run2-stderr.out.gz) (stderr, with the two freeze dumps). The Run 1 log was at the same path and
was replaced when Run 2 started; its facts are from live inspection.

### 5.1 Startup milestones

| Log time | Event |
| --- | --- |
| 0.157 s | `gfx: using GPU 0: llvmpipe (LLVM 20.1.2, 256 bits) (default rule)` |
| 0.241 s | `nvn: shader pack: preload.pack has 12009 shaders (684 MiB of SPIR-V in 176 MiB)` |
| 0.249 s | `play: presentation: fifo, vsync on, 4 image(s), 3 frames in flight, pacing to 60.0 fps, display refresh rate unknown` |
| 0.26 to 0.91 s | all six lifted modules registered with every function: `rtld` 44/44, `main` 99,509/99,509, `sdk` 45,806/45,806, `subsdk0` 1,894/1,894, `subsdk1` 9,796/9,796, `subsdk2` 1,545/1,545 |
| 0.95 s | `nvn.astcgpu: ASTC textures are decoded and encoded on the GPU ([gfx] astc_gpu = auto): pipelines built in 609 ms, self-test passed after 727 ms` |
| 1.12 s | `mods: mods folder /root/ew-native/run/mods: 0 installed` |
| 2.28 s | `fs: RomFS image from /root/ew-native/run/romfs: 252686 files, 21466 directories, 29037945728 bytes of data, image size 29057014828` |
| 2.44 s | `audren: audio renderer manager up (host sink, 2 channels)`; `OpenAudioRenderer: rate 48000, samples 240, mixbuffers 30, voices 64, sinks 1, effects 14, revision REV16` |
| 2.47 s | `audio: sdl: output device (default): ALSA default playback device`, then `audio: sdl: no audio output device (SDL_OpenAudioDeviceStream: ALSA: Couldn't open audio device: No such file or directory)` |
| 2.57 s | `AudioRenderer: host audio sink sdl failed to open (48000 Hz, 2 channels): playing without sound`; `AudioRenderer: slow DSP frame: 125.8 ms` |
| 3.92 s | `gfx: first frame presented: 1280x720, format 44, present mode fifo, frame 1` |
| 5.56 s | the only `E` line: `nvn.dlss: output format R11G11B10F (Vulkan 122) cannot be blitted to: the DLSS output stays as it was` |
| 9.38 s | `fs: save data opened: account/0100000000000000706d635257464546 at '/root/ew-native/run/save/account/0100000000000000706d635257464546' (16 files in 000, ...)` |
| 18.04 s | `nvn.replay: startup ready: first frame with 64+ draws (present 101, 547 draws)` |

### 5.2 Title flow and save load

Mouse actions were sent with `xdotool` to the Xvfb root window: move the pointer to a position, hold button 1 for
1.2 s (longer than one frame at less than 1 fps), release.

| Log time | Event |
| --- | --- |
| 6.7 to 24 s | title logo fades in; `gfx: fps` lines run from 19.6 fps at 7.7 s down to 0.5 fps at 20 s |
| 74.8 s | first click on the logo: `play: mouse captured (Joy-Con 2 mouse)`; 76.1 s `fefw: game mouse controls ON (... game pointer 972,568)`; the logo is not yet selectable and stays; the "Mouse Controls ON" notice shows (see §6, title logo) |
| 145.3 s | `fefw: game mouse controls off ...; play: mouse released` after 120 idle frames |
| 273.4 s | held click at 648,379: `play: mouse captured`, 274.6 s `fefw: game mouse controls ON`; the logo starts its transition |
| about 355 s | title menu visible: `Continue` (highlighted), `Descend Again`, `Extras`, `DLC`; description `Load previously saved data.` |
| 491.1 s | pointer moved to `Continue` and clicked: `play: mouse captured`, 491.9 s `fefw: game mouse controls ON (... game pointer 150,333)` |
| 496.4 s | three `fs: save data opened` lines; save card shows `Part I: Theodora's Path Chapter 4`, `Unlikely Allegiances`, `3/1/1449 Dagsion Base`, `XiØN 10:06 12/26/2026`, `Normal/Casual`; dialog `Continue from where you left off?` with `Yes` (highlighted) and `No` |
| 529.3 s | click on `Yes`: `play: mouse captured`; the screen fades to black |
| 545.6 s | `nvn.replay: loading start (present 666, 8 draws)` |
| 570.2 s | `nvn.replay: loading end (present 726, 1314 draws)` |
| about 750 s | loading screen with the tip panel `Weapons from the Free Update` (Chosen Sword, Chosen Lance, Breidablik, Royal Sword) |
| 1419 s | still no `nvn.census: loaded` line; loading screen still shown; process RSS 9.71 GB; stopped with SIGKILL |

The log has two frame gaps longer than 10 s during the load start (20.3 s between 549.9 s and 570.2 s; 14.8 s
between 570.2 s and 585.0 s). For these gaps the stderr watchdog wrote two `freeze: no frame for 10 s` thread dumps.
These lines are diagnostic only; the process continued and presented frames again.

### 5.3 Frame rate and memory (`llvmpipe`, 1280x720)

| Phase | Samples | Mean fps | Min | Max |
| --- | ---: | ---: | ---: | ---: |
| Startup, 0 to 20 s | 11 | 7.88 | 0.50 | 19.60 |
| Title logo, 20 to 288 s | 231 | 0.87 | 0.50 | 1.00 |
| Title menu and save dialog, 288 to 540 s | 183 | 1.16 | 0.70 | 1.50 |
| Save load, 540 s to stop | 293 | 0.61 | 0.10 | 18.00 |

* The fade to black and the loading start (542.6 to 549.9 s) give eight samples above 1.5 fps (4.4, 7.5, 6.7, 13.0,
  18.0, 12.8, 2.8, 12.4) and raise the load-phase mean and maximum. From 550 s to the stop the rate is 0.3 to 0.4 fps.
* `present pass GPU` time: 4.77 ms mean (4.32 to 13.35 ms) per present. In one `top -H` snapshot (at 145 s) the 16
  renderer threads (`llvmpipe-0..15`) showed 45 to 55 % CPU each.
* Game clock (`fefw: game clock: ...x real time over 10 s`, last step 2.00 frames): 0.028x to 0.030x on the title
  logo (33 to 343 s); 0.025x at the menu transition, then 0.038x to 0.048x on the title menu and dialog; 0.652x at
  the fade to the load (554 s), 0.002x right after `loading end` (574 s), then 0.010x to 0.013x to the stop. The
  clock follows the presented frames, so at 0.3 to 0.9 fps the game runs 30 to 100 times slower than real time.
* Process RSS: 5.38 GB at 20 s, about 5.7 GB around the title menu, 9.71 GB at the stop. WSL memory 15.6 GiB
  (15,954 MiB) in total, 5,766 MiB available at the stop.
* Guest audio mixer against the silent host sink: `audren-use: updates 252000: max playing voices 29 (of 64),
  voice-updates by format ... pcm16=... adpcm=...`.

### 5.4 Errors and warnings in the log

`E` lines: 1.

* `nvn.dlss: output format R11G11B10F (Vulkan 122) cannot be blitted to: the DLSS output stays as it was` (5.56 s;
  one line, not fatal; no DLSS on this device).

`W` lines: 2,949. Complete list of kinds:

| Count | Warning |
| ---: | --- |
| 1,289 | `audio: sdl: no audio output device (SDL_OpenAudioDeviceStream: ALSA: Couldn't open audio device: No such file or directory)` (one retry about every 1.1 s) |
| 1,288 | `AudioRenderer: host audio sink sdl failed to open (48000 Hz, 2 channels): playing without sound` |
| 283 | `AudioRenderer: the host sink refused N frames (N so far): the device queue is full or no device is open` |
| 40 | `AudioRenderer: slow DSP frame: N ms` |
| 40 | `AudioRenderer: slow frame: generating the commands took N ms, rendering and waiting N ms` |
| 3 | `sched: starved: guest-N (console cores ..., band lowest; host affinity 0xfffe, ideal processor N, last ran on processor N (at its last SVC)) was ready for 100 ms without running: boosted for 450 ms (boost N)` |
| 2 | `nvn.pipe: cannot require guest subgroup size 32 for stage 0x20 (device support or compute workgroup limit); native size 8` (stage `0x20` and `0x10`) |
| 1 | `fefw.twprobe: the typewriter probe uses Windows memory watchpoints; disabled in native Linux builds` |
| 1 | `nvn.gpu: not implemented, skipped: statistics counters other than samples passed, primitives generated and feedback primitives written are reported as non-zero` |
| 1 | `mem.ww: write fault at 78076e7000 on a page that is read-write again (an import freeze ended meanwhile): the write runs again` |
| 1 | `nvn.replay: CopyTextureToTexture with mirror flags: copied as a mirrored blit` |

stderr (`run.out`) also holds PipeWire `pw.conf` client configuration warnings (`can't load config client.conf`)
and ALSA library messages for the missing card `0`, plus the two `freeze: no frame for 10 s` dumps named in §5.2.

## 6. Screenshots

All four screenshots were taken from the Xvfb root window (`import -window root`) during Run 2.

![Title logo with the Mouse Controls ON notice](native-linux-wsl-title-logo.png)

*Title logo at about 95 s, with the "Mouse Controls ON" notice after the first pointer action.*

![Title menu with Continue highlighted](native-linux-wsl-title-menu.png)

*Title menu at about 355 s: Continue, Descend Again, Extras, DLC; description "Load previously saved data."*

![Save card and continue dialog](native-linux-wsl-continue-dialog.png)

*Continue dialog at about 505 s, with the QA save card (Part I: Theodora's Path Chapter 4; Unlikely Allegiances;
3/1/1449 Dagsion Base; Normal/Casual).*

![Loading screen with tip panel](native-linux-wsl-loading.png)

*Loading screen at about 750 s, with the tip panel "Weapons from the Free Update". The same screen was still shown
at the stop (1419 s).*

## 7. What works and what does not

**Works in this environment (runtime evidence):**

* native build from the unmodified 0.1.48 development tree (§2);
* startup on `llvmpipe` with the Windows shader pack, all six lifted modules registered, 1280x720 `fifo` swapchain,
  ASTC self-test pass, RomFS index built, first frame at 3.92 s (§5.1);
* save profile opened; title logo, title menu and the QA save card with the continue dialog, with correct text and
  layout (§5.2, §6);
* mouse input through XTEST: hover highlight, click to select, the Joy-Con 2 mouse mode on and off (§5.2);
* `Continue` → `Yes` starts the save load and shows the loading screen; no crash or abort in 1,419 s (§5.2);
* the guest audio renderer and mixer run (48 kHz, 64 voices) against a silent host sink (§5.1, §5.3).

**Does not work or is not verified here:**

* **Hub and gameplay were not reached.** The hub load did not finish in 1,419 s (0 `nvn.census: loaded` lines;
  texture work at `nvn.texdata: texture 6410`). At 0.3 to 0.4 fps and a 0.012x game clock it needed far longer than
  the run allowed. No movement, no field or battle, no in-game menu, no save write was tested.
  For comparison, the Windows QA run of the same QA save (`DAG_cold.log`, RX 7900 XT at 60 fps, QA mods installed)
  reached `nvn.census: loaded 1` at 42.30 s with 7,206 textures registered. This run had no mods.
* **No audio device in WSL.** SDL ALSA open fails (`No such file or directory`); the engine plays without sound
  and retries about every 1.1 s. Live playback is not verified on this host.
* **Keyboard input not confirmed.** Xvfb has no window manager; `xdotool windowfocus` returned 0 but the X input
  focus stayed at `PointerRoot`. A 12 ms `Return` tap and 3 s `Return` holds did not change the screen. All
  confirmed steps used the mouse.
* **No clean exit.** The run was stopped with SIGKILL; shutdown behavior was not observed.
* **No GPU.** WSL uses `llvmpipe` only; desktop GPU behavior, 60 fps pacing, real-display vsync, HDR, ultrawide
  and controller input were not tested.
* **No mods.** The `mods` folder was empty; ELF `.so` mods and Windows DLL mods were not exercised.
* **No movies.** No opening movie was reached; the build links `libdav1d.so.7`.
* **One configuration only:** 1280x720 windowed, `render_scale = 50`, `astc_quality = fast`, `astc_bc = bc1`,
  `shader_prewarm = 0`; the defaults were not compared.
* **WSL note:** the RomFS must be on a Linux filesystem for this workload; with the RomFS on the 9p share of the
  Windows drive, Run 1 stopped during RomFS setup (no frame). This is environment guidance, not a game defect.

## 8. Reproduce

Use the package list and build steps of [LINUX_BUILD.md](../../LINUX_BUILD.md). In short:

```sh
# 1. Run directory: exefs/ (prepared from the dump's ExeFS; here copied from the Windows 0.1.48-beta.2 install's
#    engine/fefw-recomp/game/dump/exefs), romfs/ on a Linux filesystem, save/, mods/, work/shaders/ (spirv/ and
#    spirv.preload.pack from the Windows install's work/shaders), fefw.ini and controls.ini beside each other.
# 2. Build (NXRT_DEPS_DIR is the dependency cache, default ~/.cache/nxrt/deps):
cd engine/fefw-recomp
NX_PYTHON=<venv>/bin/python NX_BUILD=<build>/native-fefw-build NX_GAME_BUILD=<out>/game \
FEFW_GEN=<out>/lift/fefw FEFW_EXEFS=<run>/exefs NXRT_DEPS_DIR=<deps> \
NX_JOBS=16 FEFW_LIFT_JOBS=8 bash recomp/scripts/build_game.sh fefw

# 3. Run (headless X, software Vulkan)
Xvfb :77 -screen 0 1280x720x24 -ac -nolisten tcp &
cd <run> && DISPLAY=:77 NXRT_GFX_LOG_FPS=1 NXRT_DIAG_WATCHDOG_SECONDS=30 <out>/game/fefw --ini <run>/fefw.ini
```

Screenshots: `import -display :77 -window root <name>.png`. Input: `DISPLAY=:77 xdotool mousemove X Y mousedown 1
sleep 1.2 mouseup 1` (hold longer than one frame at less than 1 fps). The game data and the shader cache stay
outside the repository and outside the build.
