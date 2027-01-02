# Linux compatibility and validation status

**Last reviewed:** 2026-12-26

**Development status:** EmblemWeave 0.1.48 is in development as the next planned full release, targeting Windows x86-64 and the Linux x86-64 AppImage. Windows x86-64 and the Linux AppImage are both official distribution targets. Linux AppImage support was introduced by the historical 0.1.48-beta.1 prerelease; 0.1.48-beta.2 was a later development build and is not the planned release target. Release verification for 0.1.48 is not complete.

This page summarizes verified support. It is not a development diary. Build success, automated tests, desktop runtime checks, and handheld validation are separate evidence levels.

## Support summary

| Area | Current status | Important limits |
| --- | --- | --- |
| Native Linux launcher | Implemented and packaged; official distribution target | 0.1.48 plans the Linux x86-64 AppImage alongside the Windows x86-64 package; release verification is still in progress. See [Linux installation](LINUX.md) and [dependencies](LINUX_DEPENDENCIES.md). |
| Native Linux game engine | Native ELF build, link, startup and desktop gameplay verified | Opening cutscenes, character creator and tutorial battle have been exercised on Arch Linux. Coverage across distributions, hardware and long sessions is not comprehensive. |
| Windows engine through Proton | Separate compatibility path implemented | This runs the Windows engine under a compatibility layer. It is not native Linux engine execution, and its gameplay validation remains separate. |
| Vulkan graphics | Native Linux Vulkan backend builds and has presented gameplay frames | Cross-vendor driver coverage and broad performance comparisons remain incomplete. |
| Audio | Native SDL3 audio backend | Live playback has been observed. Device hotplug, surround configurations and every audio server combination are not fully validated. |
| Video | Native Linux system-libdav1d path | Opening-movie playback has been tested. A/V lip-sync and long-session drift are not established. |
| Native Linux code mods | ELF `.so` loading and loader-level integration tests implemented | Windows `.dll` code mods cannot be loaded by the native Linux runtime. Third-party ported mods have not yet been verified in a real gameplay session. |
| RomFS mods and data patches | Supported through the native game-data path | Compatibility still depends on the individual mod and game version. |
| SteamOS / handheld launcher mode | Detection and controller-first UI implemented; Steam Deck gameplay confirmed | apenguin44 reported the 0.1.47 Linux release working on Steam Deck (issue #7, 18 December 2026), with occasional pixelated textures, mouths and facial features. Touch controls, suspend/resume and battery performance have no separate measurements. |
| Linux packaging | 0.1.48 targets the Linux x86-64 AppImage | The historical 0.1.48-beta.1 prerelease introduced the AppImage and backup tarball; 0.1.48-beta.2 was a later development build, not the planned release target. The 0.1.47 stable archive and the beta.1 prerelease are the published Linux downloads. Release verification for 0.1.48 is not complete. |

## Evidence levels

- **Implemented:** code exists in the current source tree.
- **Build verified:** the relevant target compiled and linked.
- **Automated-test verified:** the stated automated tests passed.
- **Runtime verified:** the feature was exercised in a running native Linux application.
- **Hardware verified:** the feature was tested on the named hardware class. A desktop run does not establish Steam Deck support.

## Native Linux versus Proton

The native path uses the Linux launcher and Linux-built `weavecore` ELF runtime with the POSIX platform backend. It does not require Wine or Proton.

The compatibility path launches the existing Windows engine under Proton, `umu-run` or Wine. It has a separate prefix and runtime environment. Do not describe a Proton run as native Linux gameplay.

## Current limitations

- Steam Deck gameplay is confirmed by a player report for the 0.1.47 Linux release (issue #7, 18 December 2026), with occasional pixelated textures, mouths and facial features noted. Other handheld hardware has no separate report.
- Native Linux code mods require ELF `.so` builds. Windows-only DLL mods remain unsupported on the native runtime.
- Trinity's source-ported Linux mods pass loader/harness checks, but a real gameplay session with a third-party Linux mod remains unverified.
- Vulkan behavior across NVIDIA, Intel and additional AMD drivers needs broader testing.
- A/V lip-sync and long-duration drift need explicit measurement.
- Linux write-watch teardown has a regression test and a fix for the worker-start/early-stop race; the focused write-watch tests passed 20 consecutive pinned-CPU runs after the fix. This does not replace full gameplay or cross-hardware validation.
- A 2026-12-26 WSL2 run of the 0.1.48 development tree (`38a8cea4`) used the CPU Vulkan device `llvmpipe` (no GPU passthrough) at 1280x720: the native build, startup, title menu, save card and the start of the save load worked at 0.3 to 1.2 fps, and the hub load did not finish in 1,419 s; audio was silent because WSL had no audio device. This is environment-level runtime evidence, not desktop GPU or gameplay evidence. See [the WSL runtime evidence record](evidence/0.1.48/NATIVE_LINUX_WSL_RUNTIME_EVIDENCE.md).
- A successful build, test harness or headless startup is not proof of complete gameplay compatibility.

## Maintained references

- [Linux overview and installation](LINUX.md)
- [Linux architecture](LINUX_ARCHITECTURE.md)
- [Linux build instructions](LINUX_BUILD.md)
- [Linux build pipeline](LINUX_BUILD_PIPELINE.md)
- [Linux dependencies](LINUX_DEPENDENCIES.md)
- [Steam Deck guidance](STEAMDECK.md)
- [Native Linux gameplay evidence for 0.1.47](evidence/0.1.47/NATIVE_LINUX_GAMEPLAY_EVIDENCE.md)
- [0.1.47 native Linux validation record](evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md)
- [Native Linux WSL runtime evidence for the 0.1.48 development tree](evidence/0.1.48/NATIVE_LINUX_WSL_RUNTIME_EVIDENCE.md)
