# Feature & Optimization Center

**Feature Center** is a page in the launcher's **Runtime** group. It is the single
place that lists the optional enhancements EmblemWeave manages, shows whether
each one fits the detected hardware, and installs or configures it with the
same code the Graphics page uses.

The catalog and the compatibility rules live in
`apps/emblemweave/src/components.rs`; the page is
`apps/emblemweave/src/pages/features.rs`. The catalog is data (operating
systems, GPU families, Vulkan capabilities, driver releases, dependencies,
conflicts, sources, licences, validation notes), so a new entry is one
`Component` value and no new UI code.

## What the page shows

1. **Detected hardware.** Active GPU (name, PCI vendor and device ID,
   architecture family, video memory, driver string, Vulkan API version, AV1
   decode), the other Vulkan adapters, CPU and logical threads, memory, OS and
   architecture. **Refresh hardware and status** re-reads the files on disk.
2. **Filters and search.** All, Compatible, Installed, Updates available,
   Not applicable, Failed; search matches name, category, status reason and
   hardware finding.
3. **Categories.** Upscaling & Image Reconstruction, Frame Generation, Graphics
   Enhancements & ReShade, Video Playback & Media Decoding, Performance
   Enhancements.
4. **Component cards.** Name, category, status, summary, the reason for the
   status, the actions that apply, and a **Details** section (publisher,
   source, licence, integration stage, requirement, hardware finding, what was
   validated, version, runtime verification, dependencies, conflicts).
   A card rebuilds its status as soon as a toggle, a removal or a started job
   changes the configuration or the files on disk.
5. **Install, Repair, Update, Retry, Reinstall.** The label follows the status.
   The button starts the existing background job (`jobs::upscalers` or
   `jobs::video_runtime`), shows its progress on the card, and keeps the
   launcher usable while it runs. Incompatible components have no install
   button; the card shows the reason instead.
6. **Remove.** Shown on an installed vendor package (FSR, DLSS, DLSS Frame
   Generation, XeSS) or the FFmpeg movie runtime. It deletes only files whose
   name is in the pinned package and whose SHA-256 matches the pin; a file with
   other contents is left in place and named in the result message.
7. **Configure.** Opens the page that owns the switches (Graphics or
   Performance). ReShade, the Adaptive Performance Controller and shader
   precompilation can also be switched on and off directly on the card; the
   catalog entry carries the switch it owns (`components::Switch`), so the page
   does not match on component ids.

The hardware report and the status refresh while the page is open (about every
four seconds, and immediately when a job started there finishes).

## The catalog

| Component | Category | OS | How it is installed | Integration stage |
| --- | --- | --- | --- | --- |
| AMD FSR Upscaling | Upscaling | Windows | Pinned AMD signed DLLs (`upscalers\fsr`), job `Upscaler(Fsr)` | Runtime integrated |
| NVIDIA DLSS Super Resolution | Upscaling | Windows | Pinned Streamline 2.14.16 archive (`upscalers\streamline`), job `Upscaler(Dlss)` | Runtime integrated |
| Intel XeSS Super Resolution | Upscaling | Windows | Pinned `libxess.dll` 3.0.2 (`upscalers\xess`), job `Upscaler(Xess)` | Runtime integrated |
| Spatial upscalers (built in) | Upscaling | Windows, Linux | Built in: FSR 1.0, NVIDIA Image Scaling, MAKO | Runtime integrated |
| AMD FSR 3 Frame Generation | Frame Generation | Windows | Same package as FSR Upscaling (`amd_fidelityfx_vk.dll`, SDK 1.1.4) | Runtime integrated |
| NVIDIA DLSS Frame Generation | Frame Generation | Windows | Streamline + DLSS Frame Generation files (9 DLLs), job `Upscaler(DlssFg)` | Runtime integrated |
| Intel XeSS Frame Generation | Frame Generation | Windows, Linux | None. Not integrated (DirectX 12 swapchain feature; the runtime renders with Vulkan) | Not integrated |
| ReShade | Graphics | Windows, Linux | Windows: official setup from reshade.me run for this build; Linux: installed layer, switched per game | Runtime integrated |
| Hardware movie decode (FFmpeg + D3D11VA) | Video | Windows | Pinned FFmpeg 8.1 D3D11VA runtime (`upscalers\ffmpeg`), job `VideoRuntime` | Launcher-managed files |
| Adaptive Performance Controller | Performance | Windows, Linux | Built in; toggle on the card and on the Performance page | Runtime integrated |
| Shader precompilation and pipeline cache | Performance | Windows, Linux | Built in; toggle on the card and on the Graphics page | Runtime integrated |

The download, hash check, staging and rollback code is not new: the page
reuses `upscalers.rs` (HTTPS from the vendor repository, pinned SHA-256 per
file, stage-and-swap with rollback on failure) and `video_hw.rs` /
`jobs::video_runtime` (pinned FFmpeg files, SHA-256 check, staging). No
component is downloaded or installed without the user pressing its button.

## Hardware detection

- **GPU:** `gpu::profiles()` (Vulkan): name, device kind, VRAM, vendor ID,
  device ID, driver version string, API version, extension list,
  `VK_EXT_memory_budget` heaps and `VK_KHR_video_decode_av1`.
- **Active adapter:** the same rule as the Performance Lab
  (`labb::active_profile`): the `[gfx] gpu` choice when it names or
  categorises an adapter, otherwise the largest discrete adapter.
- **Architecture family:** from the PCI device ID, not the marketing name.
  - AMD: RDNA 4 `0x7500–0x75FF`, RDNA 3 `0x7440–0x749F`, RDNA 2
    `0x73A0–0x73FF` and `0x7420–0x743F`, RDNA `0x7310–0x737F`; anything else
    is "older or unidentified".
  - NVIDIA: Blackwell `0x2B00–0x2FFF`, Ada `0x2680–0x28FF`, Ampere
    `0x2200–0x25FF`, Turing `0x1E00–0x1FFF` and `0x2180–0x21FF`. GeForce GTX
    16 cards share Turing IDs, so DLSS Super Resolution also requires the name
    to contain `RTX`.
  - Intel: Arc `0x5690–0x56FF` (DG2) and `0xE200–0xE2FF` (Battlemage); Xe
    integrated graphics: Iris Xe/Tiger Lake `0x9A40–0x9AFF`, Alder/Raptor Lake
    `0x4680–0x46FF` (UHD 730/770), Rocket Lake `0x4C80–0x4CFF`, DG1
    `0x4900–0x49FF`, Meteor Lake `0x7D40–0x7DFF`, Lunar Lake
    `0x6400–0x64FF`; the name is a fallback for unlisted IDs.
- **CPU and memory:** `labb::probe_cpu()` and `memory::snapshot()`.
- **AMD driver release:** the Vulkan driver string on Windows is a raw version
  (for example `64.13.16`), not the Adrenalin release. On Windows the launcher
  reads `RadeonSoftwareVersion` from the display driver's registry entry
  (`HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-…}`), matched to
  the adapter name when several AMD entries exist, once per process. Other
  platforms report no Adrenalin release.
- **OS and architecture:** the host the launcher was built for.

## Compatibility rules

All rules are evaluated against the active GPU; components without a GPU rule
(native launcher features) skip that step. A missing Vulkan GPU is
**Unsupported configuration** for every GPU-gated component.

| Rule | Verdict |
| --- | --- |
| FSR Upscaling | Needs Vulkan 1.2. On AMD RDNA 2/3/4: **Compatible** when the Adrenalin release is 26.10.1 or later (FSR Upscaling 4.1.2, and the card names the release); **Driver update required** for an older Adrenalin release, and the card still offers Install because the same package runs FSR 3.1.6 on that driver. When no Adrenalin release can be read (no registry entry, another platform) the card is **Compatible** and says that the FidelityFX API falls back to FSR 3.1.6 if the Vulkan driver is older than 26.10.1. Other AMD GPUs and all other vendors get FSR 3.1.6; the card says AMD lists FSR Upscaling 4.1.2 for Radeon RX 9000/7000/6000 and select Ryzen AI processors only. |
| FSR 3 Frame Generation | Needs Vulkan 1.2 and Radeon RX 5000 (RDNA) or newer, or an equivalent GPU (NVIDIA Turing or newer, Intel Arc/Iris Xe). Older AMD GPUs and unidentified vendors are **Unsupported configuration**. The card notes that other vendors are not officially listed by AMD. |
| DLSS Super Resolution | NVIDIA GeForce RTX 20 series or newer (Turing with RT cores, Ampere, Ada, Blackwell) and Vulkan 1.2. Any other GPU is **Not applicable**. |
| DLSS Frame Generation | NVIDIA GeForce RTX 40 series (Ada) or newer and Vulkan 1.2. Other NVIDIA GPUs and all other vendors are **Not applicable**. |
| XeSS Super Resolution | Needs Vulkan 1.1. Intel Arc and Iris Xe are **Compatible**. Other vendors' GPUs need `shaderIntegerDotProduct` (Vulkan 1.3 or `VK_KHR_shader_integer_dot_product`) and `VK_EXT_mutable_descriptor_type`; without them the card is **Unsupported configuration** and names the missing item. XeSS is not treated as Intel-only. Older Intel GPUs are **Not applicable**. |
| ReShade | Any Vulkan GPU. |
| FFmpeg + D3D11VA | Any GPU on Windows. `VK_KHR_video_decode_av1` decides whether the card reports the hardware decode fast path or the libdav1d CPU fallback. |
| Spatial upscalers | Any Vulkan GPU. |

### Status meanings

- **Compatible:** the hardware and platform meet the rule and the component is
  not installed.
- **Installed:** the pinned files are present and match their SHA-256 (or the
  component is built in and switched off); it is not selected for use.
- **Enabled:** installed and selected in the launcher's configuration
  (upscaler mode, frame generation choice, Load ReShade, controller,
  precompilation).
- **Active:** the runtime confirmed it while a game is running. This is
  confirmed for the Adaptive Performance Controller (the running game writes
  `enabled` in `perf_status.json`) and ReShade (installed, switched on, a game
  is running, and a ReShade log for this build exists). A log from a past run
  alone stays **Enabled**. The runtime has no live signal for the active
  upscaler or frame generator; their cards say so and point to the F1 Upscaling
  tab and the engine log.
- **Not applicable:** the platform or GPU cannot support it.
- **Unsupported configuration:** the hardware may support it, but the
  renderer, API, driver features or game integration do not.
- **Driver update required:** a specific driver release is required and the
  detected driver is older. The FSR package still installs its FSR 3.1.6
  fallback, so the card keeps its Install button and names both versions.
- **Unavailable:** no working integration exists (XeSS Frame Generation).
- **Installation failed:** a job started on the page ended without the
  component installed. The card offers Retry until a later install succeeds.
- **Verification failed:** an installed file differs from its pinned SHA-256.
  The card offers Repair.
- **Update available:** older or partial files are present (some pinned files
  missing, none mismatched). The card offers Update.

## Hardware findings for this machine (RX 7900 XT)

`EmblemWeave.exe --components` on the development PC reports:

- GPU: AMD Radeon RX 7900 XT, PCI `1002:744C` (Navi 31), RDNA 3, discrete,
  20480 MB, driver string `64.13.16`, Vulkan 1.4.367, 226 extensions,
  `VK_KHR_video_decode_av1` and `VK_EXT_mutable_descriptor_type` present.
- Driver: AMD Software: Adrenalin Edition `26.12.1` (read from the display
  driver registry entry; the project's own validation runs used 26.10.1).
- Verdicts: FSR Upscaling **Compatible** (official FSR Upscaling 4.1.2 support
  for Radeon RX 7000 since FidelityFX SDK 2.3, June 2026; AMD requires
  Adrenalin 26.10.1 or later for the Vulkan path, and 26.12.1 meets it),
  FSR 3 Frame Generation
  **Compatible**, DLSS Super Resolution and Frame Generation **Not
  applicable**, XeSS Super Resolution **Compatible** (cross-vendor DP4a path),
  XeSS Frame Generation **Unavailable**, ReShade **Enabled** (installed and
  switched on), movie decoder **Compatible**, spatial upscalers, Adaptive
  Performance Controller and shader precompilation **Installed/Enabled**.

AMD's stated requirements for FSR Upscaling 4.1.2 (SDK 2.4.0): Radeon RX 9000,
7000 and 6000 discrete GPUs (RDNA 4, 3, 2) and select Ryzen AI processors;
Vulkan 1.2 at feature parity; new APU support and Vulkan support require AMD
Software: Adrenalin Edition 26.10.1 or later; on other hardware the API selects
FSR 3.1.6. FSR Frame Generation 4.0.2 needs a Radeon RX 9000 GPU and Windows
11; the runtime integrates the analytical FSR 3.1 frame generator (SDK 1.1.4
`amd_fidelityfx_vk.dll`) instead.

## Licensing and redistribution

| Component | Distribution |
| --- | --- |
| AMD FidelityFX SDK DLLs | Not redistributed. Downloaded from AMD's public GPUOpen repository with pinned SHA-256. |
| NVIDIA Streamline archive | Not redistributed. Downloaded from the official GitHub release with pinned SHA-256; NVIDIA licence applies. |
| Intel `libxess.dll` | Not redistributed. Downloaded from Intel's public GitHub release with pinned SHA-256; Intel Simplified Software License; needs the Microsoft Visual C++ 2015–2022 runtime 14.40 or newer. |
| ReShade | Not bundled. Windows: the official setup from reshade.me; Linux: the distribution or ReShade's own Linux layer. |
| FFmpeg 8.1 shared build | GPL-3.0-or-later; the launcher downloads the pinned project runtime, not a third-party mirror. |
| EmblemWeave runtime | GPL-3.0-or-later. This includes the spatial upscalers (MAKO is adapted from the GPL-3.0-or-later MAKO layer). |

## Command line

`EmblemWeave.exe --components` prints the detected hardware (including the
Adrenalin release when one was read) and every catalog entry with its status,
reason and hardware finding. `--components json` prints
the same report as JSON (`hardware` and `components`). It reads the same
configuration and files as the window and exits without opening it.

## Known gaps

- The catalog is compiled into the launcher. It is not yet loaded from a
  separate signed catalog file or a remote endpoint, so new components arrive
  with a launcher release. The pinned packages are the only versions offered:
  "Update available" means older or partial local files, not a newer release
  published elsewhere.
- Remove (uninstall) covers the vendor upscaler packages and the FFmpeg movie
  runtime, and only deletes files that still match the pinned SHA-256. It keeps
  no separate rollback snapshot; Reinstall/Repair restores the pinned package.
  ReShade and the built-in features have no Remove button: ReShade is managed
  by its own installer or the system's layer package, and the native features
  have no files to remove.
- Old upscaler files left by hand or by another version (different SHA-256)
  stay on disk after Remove and are listed in the message.
- No capability-based optimization profiles (Balanced, Performance, Visual
  Quality, Low-End, High-End) are generated on this page yet. The Graphics
  page's three presets and the Performance page's controller modes remain the
  only profile controls.
- XeSS Frame Generation and FSR Frame Generation 4 are not integrated in the
  runtime.
- Linux: the ReShade layer itself comes from the distribution or ReShade's
  Linux build; the launcher turns an installed layer on or off for the game.
- The page was compiled and its evaluator is unit-tested; the page itself has
  not been clicked through in a running window in this pass.

## Sources

- AMD FSR SDK requirements and version history: <https://gpuopen.com/amd-fsr-sdk>
- AMD FSR Upscaling 4.1 (RDNA 3 support in SDK 2.3): <https://gpuopen.com/learn/amd-fsr-sdk-2-3-blog>
- Intel XeSS SDK and support matrix: <https://github.com/intel/xess>
- Intel XeSS Super Resolution developer guide: <https://www.intel.com/content/www/us/en/developer/articles/technical/xess-sr-developer-guide.html>
- NVIDIA DLSS: <https://www.nvidia.com/en-us/geforce/technologies/dlss/>
- ReShade: <https://reshade.me>
