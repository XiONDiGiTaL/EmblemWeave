# Steam Deck, SteamOS and Linux handhelds

**Status: handheld support is implemented and tested on Arch Linux desktop with simulated SteamOS inputs. Steam Deck gameplay is confirmed by a player report for the 0.1.47 Linux release ([issue #7](https://github.com/XiONDiGiTaL/EmblemWeave/issues/7), apenguin44, 18 December 2026).**

EmblemWeave has a native Linux launcher and a native Linux release archive. It can run as an ordinary
user-space application on a Steam Deck or another Linux handheld without disabling SteamOS read-only
protection, installing system packages, running as root, using Decky Loader or keeping a background
daemon running. See [INSTALL.md](INSTALL.md#install-the-native-linux-package), [LINUX.md](LINUX.md) and
[LINUX_PORT_STATUS.md](LINUX_PORT_STATUS.md) for the engine evidence.

## Install on a handheld, user-local

1. Extract the Linux release archive into a writable folder in your home directory, for example
   `~/Applications/EmblemWeave`:
   ```sh
   mkdir -p ~/Applications/EmblemWeave
   tar -xzf ~/Downloads/EmblemWeave-v<version>-linux-x64.tar.gz -C ~/Applications/EmblemWeave
   ```
2. Run `./EmblemWeave` from that folder, or launch it through Steam (below). The release carries the
   native engine and needs no Proton or Wine. The launcher needs a working Vulkan driver and checks the
   rest on its **Requirements** page.
3. Settings, saves, logs and extension packs stay in the launcher's user data folder:
   `$XDG_CONFIG_HOME/EmblemWeave` (usually `~/.config/EmblemWeave`) or the archive's `data` folder
   when the copy is portable. Nothing is written to `/usr`, `/etc` or the read-only system image.

No new crate or runtime dependency was added for handheld support. Controller navigation uses the
launcher's existing Linux gamepad reader; the interface uses the existing egui/eframe stack.

## Device and session detection

The launcher reads ordinary, unprivileged signals and degrades gracefully when one is missing. The
**Handheld** page shows the result and the evidence behind it.

| Signal | Used for |
| --- | --- |
| `/etc/os-release` (`ID`, `ID_LIKE`, `NAME`, `PRETTY_NAME`) | SteamOS versus Arch or another distribution |
| DMI vendor, product and board (`/sys/class/dmi/id/`) | Valve `Jupiter` (Steam Deck LCD, 60 Hz) and `Galileo` (Steam Deck OLED, 90 Hz), other handheld vendors |
| `SteamDeck=1`, `SteamOS=1` environment flags | Cross-check for Deck/SteamOS when DMI is unavailable |
| `SteamTenfoot`, `SteamClientLaunch`, `XDG_SESSION_DESKTOP`/`XDG_CURRENT_DESKTOP`, Gamescope variables | Steam Gaming Mode, Gamescope session and whether the launcher was started by Steam |
| Steam install and `libraryfolders.vdf` | Steam library paths and account shortcuts |
| `gamescope` on `PATH` and the session type | Gamescope availability and avoiding a nested Gamescope wrapper |
| First mode of the active DRM connector, `/proc/mounts`, input devices | Display size, read-only root, and readable gamepads |

Detection is a pure function over collected signals, so synthetic SteamOS, Gaming Mode, Steam Deck,
other handheld and desktop sessions are covered by unit tests.

## Handheld interface

Choose **Handheld** mode on the **Handheld** page: **Auto** uses the handheld layout on a detected
handheld or in Steam Gaming Mode, **On** enables it on any desktop, and **Off** keeps the desktop
rail even on a handheld. `--handheld` and `--desktop` override the saved mode for one run.

The handheld layout keeps EmblemWeave's visual identity and pages, with:

- A simplified home screen with large **Play**, **Build the game** / engine setup, and
  **Device & profiles** controls, readiness, game/build cards, controller/session card, recent
  activity and quick page tiles.
- A bottom tab bar for **Home**, **Setup**, **Mods**, **Graphics**, **Perf**, **Controls**,
  **Settings** and **Handheld**; other pages remain reachable from the Handheld page's page grid.
- Larger 56 px action buttons and 63 px bottom tabs, responsive two-column cards and grids, and a
  resizable window that works down to 960×600 on Linux. The default window is 1280×800 for a
  detected Steam Deck or 1280×720 for another handheld layout; desktop stays 1440×900. Windows keeps
  its 1120×720 minimum.
- The existing theme, font size/scale, language and Unicode fallback settings; appearance settings
  are shared between both layouts.

### Controller navigation

Controller navigation is on by default and can be switched off, or the bottom/right face buttons
can be swapped, on the Handheld page.

| Input | Action |
| --- | --- |
| D-pad or left stick | Move focus; repeated directions repeat after a hold. With nothing focused, a direction starts focus with Tab. |
| A (bottom face button) | Confirm / activate the focused control, or Enter in a text field |
| B (right face button) | Close the top dialog or panel; otherwise go back to the previous page, then to Home |
| LB / RB | Previous / next page in the current mode |
| Start / Menu | Open the Handheld hub, or return to Home when already there |

Disconnecting a controller shows a notice and keeps keyboard, mouse and touch input working;
reconnecting suppresses any button that was held through the reconnect so no action is fired by
accident. Dialogs take focus when they open and return focus to the control that opened them when
they close. Touchscreen taps work wherever the desktop/compositor delivers them as pointer input;
EmblemWeave does not bundle an on-screen keyboard. Use Steam's on-screen keyboard in Gaming Mode or
a physical keyboard for text fields. Steam Input can remain enabled; it presents the controller as
a standard gamepad to the launcher.

## Steam integration

**Add EmblemWeave to Steam** on the Handheld page adds the launcher as its own non-Steam shortcut so
it can be started from Gaming Mode with `%command% --handheld`. It is an explicit action:

- The shortcut is written only for signed-in Steam accounts, with a backup beside `shortcuts.vdf`
  and an atomic replace; an unknown file layout is refused without changing the file.
- The launcher shortcut is separate from the game shortcut. **Remove** deletes only the launcher
  entry and leaves the game entry and other shortcuts in place.
- Steam restarts while the shortcut is written (the same workflow as the existing game shortcut).
- The game shortcut and its launch options are unchanged, and **Steam Input compatibility** is
  preserved because the shortcut starts the launcher normally.

The launcher also notices when Steam started it (`SteamClientLaunch=1`) and shows a **From Steam**
pill on the handheld home. Closing the game returns to the launcher as before.

## Gamescope guidance

The Handheld page's Gamescope section gives advice for the current session:

- In Steam Gaming Mode it never suggests wrapping the launcher in Gamescope again.
- In an existing Gamescope session it says a wrapper is not needed.
- On a desktop with `gamescope` installed it shows a copyable command using the detected display
  size (`-W`/`-H`) and, only when known, the panel refresh (`-r`): for example
  `gamescope -W 1280 -H 800 -r 60 -- %command%` on a Steam Deck LCD desktop session. On a desktop
  with no DRM mode or refresh reported, those flags are left out with a note rather than guessed.
- If Gamescope is missing it says so and never installs or requires it. VRR, HDR and fullscreen
  flags are left at the user's defaults.

Nested Gamescope in Gaming Mode is not recommended; Steam's session already provides compositing
and frame limiting.

## Handheld performance profiles

**Handheld → Handheld performance profiles** offers Battery Efficiency, Balanced, Performance,
Maximum Performance and Custom. Profiles change only EmblemWeave's existing **Graphics** and
**Performance** settings within their normal validation ranges:

| Profile | Frame cap | Render scale | Upscaler | Notable settings |
| --- | --- | --- | --- | --- |
| Battery Efficiency | 30 fps | 0.67× | FSR 1.0 | Fast texture preparation, one idle shader thread, 128 MB staging ring, reactivity residency 65% |
| Balanced | 40 fps | 0.80× | FSR 1.0 | Fast texture preparation, adaptive mip bias 0.75, 192 MB staging ring, residency automatic 75% |
| Performance | 60 fps | 0.85× | FSR 1.0 | High texture quality, 256 MB staging ring, residency automatic 80% |
| Maximum Performance | panel ceiling: 90 (Deck OLED), 60 (Deck LCD / other handheld), 120 desktop | 0.75× | FSR 1.0 | Aggressive performance policy, 384 MB staging ring, residency automatic 85% |
| Custom | unchanged | unchanged | unchanged | tune Graphics and Performance directly |

All built-in profiles use **Native display**, **Borderless window**, VSync on, FSR 1.0 (works on any
Vulkan GPU without vendor DLLs), frame generation off and the existing performance controller. The
first applied profile saves a **Graphics + Performance** snapshot; **Restore from before profile**
puts both back and warns if the settings drifted afterwards. Audio, controls, saves, mods, GPU
choice, ReShade and video decoder settings are never changed. Profiles do not set TDP, clocks, fan
curves or the compositor refresh rate, and they need no privileged service or external power tool.

## System controls not exposed

EmblemWeave does not add global display saturation, gamma, contrast or refresh-rate controls: those
belong to SteamOS Quick Settings, Gamescope or the desktop compositor, and changing them globally
would affect every application rather than one game. Audio device selection stays with the system
mixer and the engine's existing audio path. Per-game launch options are shown as copyable text for
Steam, not edited into Steam's per-game configuration silently. TDP, clocks and fan curves remain
out of reach by design because they need privileged or vendor-specific services.

## Lightweight extensions

**Handheld → Extensions** has switchable built-in modules and optional user packs. This is inspired
by the useful parts of a plugin manager (discovery, metadata, enable/disable, dependency checks,
persistent preferences, error isolation and clean removal) without an executable plugin runtime,
JavaScript engine, network store or daemon. Built-in modules are **Controller navigation**,
**Handheld profiles**, **Steam integration** and **Gamescope helper**; switching one off stops that
feature and keeps the rest working.

User packs are declarative JSON files in `<data folder>/extensions/<id>.json` (for example
`~/.config/EmblemWeave/extensions/night.json` in a profile install, or `data/extensions` in a
portable copy). They cannot run code and can only add named **Graphics** and **Performance** profile
patches. Unknown keys, invalid ranges, duplicate ids, unsupported API versions (the launcher speaks
API version 1) and unmet dependencies are rejected per entry, so one bad file never blocks the
launcher or another extension. Pack state is saved in `config.json`; each load and change writes
`<data folder>/logs/extensions.log`. Removing a user pack deletes only that JSON file.

Example pack:

```json
{
  "id": "night-pack",
  "name": "Night Pack",
  "version": "1.0.0",
  "api_version": 1,
  "author": "Player",
  "description": "Quiet settings for handheld play.",
  "requires": ["linux"],
  "profiles": [
    {
      "id": "quiet",
      "name": "Quiet",
      "description": "Lower frame cap and render scale.",
      "patch": {
        "graphics": {
          "display_mode": "Borderless window",
          "frame_limit": 30,
          "render_scale": 0.67,
          "upscaling": "FSR 1.0"
        },
        "performance": {
          "target_fps": 30,
          "mode": "Conservative"
        }
      }
    }
  ]
}
```

`requires` accepts `linux`, `steam`, `gamescope`, `controller` and `steam_deck`. A pack with an unmet
requirement is listed as **Needs a dependency** and can be enabled later without restarting the
launcher. Apply a user profile from its Extensions card; it goes through the same snapshot and
restore path as the built-in profiles.

This extension format is separate from EmblemWeave's native game mods (`.so` ELF mods, RomFS mods
and IPS/PCHTXT patches). Game mods are loaded by the engine; launcher extensions never load into the
game and game mods cannot run launcher code.

## What is verified, and what is not

Steam Deck gameplay is confirmed by a player report: apenguin44 reported on 18 December 2026 that
the 0.1.47 Linux release works on Steam Deck ([issue #7](https://github.com/XiONDiGiTaL/EmblemWeave/issues/7)).
The report notes one minor issue: pixelated textures, mouths and facial features sometimes appear.

Verified on the Arch Linux development machine (desktop, Wayland/KDE):

- Device/session detection unit tests, including synthetic SteamOS, Steam Deck LCD/OLED, Gaming Mode,
  desktop, other handhelds, read-only root and missing-signal cases.
- Profile selection, snapshot/restore and validation tests; Gamescope advice tests; controller state
  machine tests (repeat, opposite direction, disconnect/reconnect suppression, swapped buttons).
- Extension discovery, invalid-entry isolation, dependencies, logging and removal tests; Steam
  launcher shortcut parsing, backup, removal and refusal tests.
- The native launcher binary built and rendered handheld screenshots at 1280×800, 1280×720 and
  960×600 and desktop screenshots at 1280×800 on the Arch desktop.

Simulated or statically analyzed only: SteamOS environment detection, Gaming Mode detection,
read-only root behaviour and the Steam Deck panel refresh assumptions use synthetic inputs and
documented platform facts; Steam shortcut tests write temporary files rather than a real Steam
library. The Steam Deck report covers gameplay with the 0.1.47 Linux release; it does not measure
Steam Input behaviour, Gamescope presentation, suspend/resume, touchscreen input, controller
hotplug or battery runtime.

## Legacy route: running the Windows engine through Proton

The Windows engine can still be run under Proton when using a tree built on a Windows PC. That route
is not needed for the native Linux archive and has no recorded Steam Deck run:

1. Build on a Windows PC, then copy the launcher folder, the built `engine\` and the
   `%APPDATA%\EmblemWeave\play` and `save` folders into a folder on the Deck.
2. Add `EmblemWeave.exe` (or `weavecore.exe`) as a non-Steam game and force a Proton compatibility tool.
3. Keep the dump and the built tree in user-writable folders. `fefw.ini` uses `Z:` for the real
   filesystem root and `C:` for the Proton prefix; `NXRT_` environment variables override ini keys
   and can go in Steam launch options.
4. If something fails, Diagnostics → Export or `play/fefw.log` carries the engine's GPU and pipeline
   information. Windows-only build tools (`winget`, Visual Studio) are not available on a Deck; use
   the native engine or build on Windows.
