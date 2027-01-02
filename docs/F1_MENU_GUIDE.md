# F1 menu guide

The **F1** overlay is the engine's own settings menu. It is drawn by the WeaveCore runtime over the game, and it is separate from EmblemWeave's **F10** menu.

| Key | Menu | What it is for |
| --- | --- | --- |
| **F1** | Engine settings overlay | Graphics, performance, upscaling, pacing, audio, controls, diagnostics and system information. |
| **F6** | Save State Manager | Dedicated themed page in the F1 overlay for the five save-state slots, metadata, previews, rename/delete, open storage folder and hotkey rebinding. Capture and restore are not available in this build; the page states the blockers and refuses Save/Load (Load stays disabled). F6 is configurable in `save_states.ini`; F1, F2 and F9 only act bare, while F3/F4/F10/F11/F12 are reserved even with modifiers. |
| **F10** (or **Back + RB**) | EmblemWeave in-game menu | Pause/resume, screenshot, restart at the title screen, stop and return to the launcher, quick cheats, cheat codes/tables, display settings, controls in use and the Save states tab. With no game running, the **Save states...** button on the launcher's **Saves** page opens the same tab offline for inspect/rename/delete/open folder.

F1 does not replace F10, and F10 does not replace F1. Use F1 to tune the runtime; use F10 to control the running session. The F6 Save State Manager shares the F1 overlay, theme and controller navigation; see [SAVE_STATES.md](SAVE_STATES.md) for what is and is not implemented.

## Opening and moving around

1. While the game is running, press **F1**. The overlay opens on top of the game.
2. Switch tabs with **L/R** on a controller or by clicking the tab strip. L/R tab switching no longer activates the first control.
3. Use the mouse, or the controller prompts shown by the panel, to move and change a value. The exact face-button glyphs follow the connected controller.
4. Close the overlay with the on-screen close/back action when you are finished. If the overlay does not open, click the game window once to make sure it has focus, then press F1 again.

The overlay is not a second launcher. It reads and writes the same `emblemweave.ini` and `controls.ini` values the launcher uses.

## The eleven tabs

| Tab | What it contains |
| --- | --- |
| **Overview** | The active build/status, frame rate and a summary of the performance controller. |
| **Graphics** | Renderer controls: F1 appearance, HDR output and its signal/brightness/look rows, scene grading, SDR picture rows and sharpening. Game graphics (presets, output size, render scale, shadows, detail, ultrawide, NPC limit) are in **Advanced > Game** so nothing is duplicated. |
| **Performance** | The adaptive performance controller: operating mode, frame-time percentiles (average, 1% and 0.1% lows, P50/P95/P99), pressure classification and the event list. |
| **Upscaling** | The selected spatial or temporal upscaler, sharpening and the `Files found` report for FSR, DLSS/DLAA and XeSS. |
| **Pacing** | Presentation timing: frame-rate cap, VSync and the frame-generation/pacing controls that are available. |
| **Audio** | Master volume (0–200%), the ten-band equalizer, presets and **Audio Enhancements**. The launcher's Audio page reads the same master value back and sets the output buffer latency in `emblemweave.ini`. |
| **Mods** | Installed mod switches and their pages. |
| **Cheats** | Cheat codes and unit cheats; the unit list is shared with the launcher's Cheats page. |
| **Advanced** | **Controls** and **Game** tabs: controller/keyboard bindings, and all Fortune's Weave game configuration grouped by topic. |
| **Diagnostics** | Runtime diagnostics and the log/overlay information used when a frame-time, shader or device problem needs a report. |
| **System** | Version/build information, runtime/system status and the overlay's exit/close actions. |

The page is themed with the XiØN palette and uses Sora for Latin text, with CJK-capable faces when a CJK UI pack is installed. Every new visible runtime string goes through `tr()` and falls back to its English source string when the active locale file has no entry; the launcher's new Windows HDR rows are in all nine launcher catalogs.

## Advanced > Game

The Game tab holds every Fortune's Weave setting, grouped in this order. Restart-only rows show a **restart** tag and, when changed, the value that is running now plus an entry in **Waiting for a restart**.

1. **Language and localization**: game language and its reset to Automatic.
2. **Graphics quality**: the Low/Medium/High/Ultra preset, Output size, Render scale, Fixed render size, Shadow resolution, Quality and Render-target pool room (0–3072 MiB, default 3072).
3. **World detail**: Reflections, Ambient occlusion, Crowd detail, Scenery detail and NPC limit (1–4x, default 1x).
4. **Display and aspect ratio**: Ultrawide, Ultrawide above 3840, Ultrawide images (fill/fit/stretch) and the separate **Windows display HDR** block.
5. **Movies and cutscenes**: Movies (play/skip), Video decoder (dav1d or FFmpeg) and Video acceleration (D3D11VA on Windows, software elsewhere).
6. **Advanced game configuration**: Cloth timing (`accel`/`match`), Asset cache budget (0 = off, otherwise 512–8192 MiB), Mouse cursor (`game`/`system`) and Cursor timing (game clock/real time).
7. **Profiles and resets**: named profiles, export/import/duplicate/delete, per-setting and per-group resets, reset all, the list of settings changed from defaults, and the pending-restart list.

### Windows display HDR

**Advanced > Game > Windows display HDR** is separate from **Graphics > HDR output**. Changing game HDR does not change Windows HDR.

- **Windows HDR management** (`[display] windows_hdr` in controls.ini): **Preserve** (default, never changes Windows HDR), **Auto** (enable Windows HDR at start only when game HDR output is Auto, On or Native) or **On** (enable it for every game HDR mode).
- **Current Windows HDR state** shows whether HDR is on or off on the game's monitor, whether EmblemWeave changed it, the original state it will restore, and a notice when the user or Windows changed it during play (such changes are never put back).
- **Restoration capability** reports whether the monitor supports HDR and the OS result. Windows 11 24H2 and later supports switching through the public setter; older Windows reports that it cannot switch HDR. EmblemWeave never uses registry edits, undocumented APIs or display-mode changes as a substitute.
- **Enable Windows HDR now** / **Restore Windows HDR now** / **Refresh HDR state** act on the current session. Enabling an unsupported monitor or an older Windows fails and shows the OS reason; success is shown only when the state reads back.
- On exit, only a change EmblemWeave made is restored; HDR that was already on is never disabled. After a crash or forced kill, the snapshot beside emblemweave.ini is kept and restored on the next launch or by the launcher's `--restore-display` run.

### Profiles and resets

- Profiles are stored in `<run folder>\emblemweave.ini.profiles` and hold only the Game page's verified settings. They never touch saves, mods, game dumps or other launcher pages.
- **Save current as profile**, **Load profile**, **Duplicate profile**, **Delete profile** work on the selected profile. **Export selected profile** writes one profile to the chosen file; **Import profile from file** rejects a file with more than one profile and sanitizes its values.
- Imports drop unknown keys, clamp ranges and enforce platform limits: on Linux FFmpeg decoding falls back to dav1d, hardware video decode is off, and Windows HDR management becomes Preserve. Environment-variable-locked keys are skipped with a message.
- **Reset** buttons restore one row (a small Reset button appears whenever a value differs from its default), a group, or all Game settings. Restart-only rows apply on the next start and stay listed under **Waiting for a restart** until then.
- **Changed from defaults** lists every current setting that differs from its default, with its default value.

## Common tasks

### Change the master volume or equalizer

1. Open **F1 > Audio**.
2. Move **Master** between 0% and 200%. Above 100% is a limited boost; the engine's peak limiter prevents digital clipping.
3. Choose an equalizer preset (Flat, Bass, Treble, Vocal, Warm, V-Shape, Night or Headphones Boost) or open **Audio Enhancements** for the band sliders.
4. Close the overlay. The launcher's Audio page reads the engine's value back, and a change made there appears in F1.

### Change the performance mode

1. Open **F1 > Performance**.
2. Choose **Automatic**, **Conservative**, **Balanced**, **Aggressive** or **Manual**.
3. Watch the percentile and pressure lines while you play. **Manual** never actuates the controller; it is for A/B tests and for keeping a fixed configuration.
4. The launcher's dedicated **Performance** page exposes the same controller and its live diagnostics.

### Change upscaling or sharpening

1. Open **F1 > Upscaling** (or **Graphics** for sharpening).
2. Choose the upscaler the engine and your GPU support. FSR 4.1.2/3.1, DLSS/DLAA and XeSS need their vendor DLLs in the folders named on the launcher's Graphics page. FSR 4.1.2 appears in the list only when the live FidelityFX provider offers it on the current GPU and driver; a saved FSR 4 choice stays selected, is not changed, and the page explains what runs instead.
3. Check **Files found**. If a required DLL is missing, use the launcher's **Upscaler files** card, **Download**, or **Look for the files** to place it.
4. Some changes take effect when the overlay closes; a resolution or display-mode change may need a restart. The exact behavior is shown by the control and the launcher's **What the game will start with** panel.

### Rebind controls

1. Open **F1 > Advanced > Controls**.
2. Select the action and press the new key or controller input.
3. Save/apply, then test it in the game. The launcher's **Controls** page draws the same bindings; controller travel bars are there for ZL/ZR.
4. If a binding does not reach the game, confirm you are editing the active profile and that the game was not restarted with an older `controls.ini`.

### Check why the game is slow

1. Open **F1 > Performance** and read the average FPS, 1%/0.1% lows and CPU/GPU/upload/replay lines.
2. Read the pressure classification and the event list; it names CPU, GPU, VRAM, streaming, shader-compilation, scheduling or synchronization pressure.
3. Compare the same scene with the controller in **Manual** and with a lower preset to separate a real bottleneck from a transient compile/hitch.
4. If the result is a crash, a device loss or a repeated freeze, open **F10** and use EmblemWeave's diagnostics/report path instead; attach the report bundle.

## How F1 and the launcher share settings

- The launcher writes its display, graphics and audio keys to the run folder's `emblemweave.ini` and `controls.ini` before each start. It writes only values that changed since the last start, so a setting changed in F1 is not overwritten on the next Play.
- The launcher adopts `[perf]`, `[nvn]` and `[gfx]` values changed in F1 back into its pages. The Audio page reads the master value back; a 185% write and a 200% value adopted from the engine have a regression test.
- Some settings apply live (for example master gain or sharpening); others are read at the next start (resolution, display mode and some upscaler choices). **What the game will start with** on the Graphics/Audio pages is the authoritative "next start" view.
- The engine's full key reference is [runtime/docs/CONFIG.md](../engine/weavecore/runtime/docs/CONFIG.md).

## Configuration files and backup

In a portable install the run folder is `data\play`. A Windows profile install uses `%APPDATA%\EmblemWeave\play`, a RecompLauncher install uses `{data}\play`, and a Linux install uses `$XDG_CONFIG_HOME/EmblemWeave/play` (default `~/.config/EmblemWeave/play`). **About > Storage** shows the active location. The files are:

- `emblemweave.ini`: engine/graphics/performance/mod keys.
- `controls.ini`: display, audio and controller bindings.

Close the game before editing either file by hand. Copy the file to a backup first, change one key at a time, and start the game to test it. The launcher reads the files back on its pages, so a manual change that disagrees with a page is visible rather than silently overwritten.

## Limits and known issues

- Windows HDR restoration and the F1 Windows HDR controls are covered by mocked display-backend tests in this tree, but no real Windows HDR hardware end-to-end run has been recorded yet. Windows 11 24H2 or later is required to switch Windows HDR through the public API; older Windows can only report the state. Issue #78 was closed on 2026-11-23, but a live Windows test of the full enable/exit/restore cycle is not recorded in this tree.
- The F1 Game page grew into the groups listed above; game graphics moved there from Graphics to remove duplication. The launcher's Graphics page has the matching Windows HDR row ([display] windows_hdr) and adopts F1 changes back.
- Opus decode/seek/pause and measured A/V drift remain unverified; AV1 playback is verified through dav1d and FFmpeg/D3D11VA.
- The in-game character switch in the Obelisk Chamber was not visually confirmed in the release-candidate retest. The chamber freeze fix itself is recorded in the changelog.
- If a control is unavailable, the overlay states the limit rather than showing a dead switch. Use the launcher page or the changelog's known issues for the current status.

## Related

- [Documentation hub](GUIDES.md)
- [Launcher guide](LAUNCHER_GUIDE.md)
- [Using EmblemWeave](USAGE.md)
- [Graphics](GRAPHICS.md)
- [Troubleshooting](TROUBLESHOOTING.md)
- [0.1.47 release notes](changelog/0.1.47.md)
