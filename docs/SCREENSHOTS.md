# Screenshots

The screenshots are the launcher's own rendering, saved with
`EmblemWeave.exe --page <page> --screenshot <file.png>`. They were captured from a
December 2026 development build; later additions such as Feature Center, Performance
Lab and the RecompLauncher and Light schemes are not yet in these images. The Graphics
page shows the upscaler check, FSR 3 frame generation and the ReShade status card;
the AMD preset and the display/rendering controls sit below the visible area. The
Low Memory card and ExeFS patch support on the Mods page are also in that build.
Local filesystem paths in the captures are shown as placeholders such as `<data-folder>` and `<game-dump>`.

A layout check can pin the conditions a row has to survive: `--size 1280x720
--scale 2` renders at 200 % scaling, `--scroll 900` opens the page further down,
and `--gpu-list "Name|Integrated|512|1;Name|Discrete|20464|0"` supplies the
adapter list, with an optional fourth field for AV1 decode (`none` is the
no-Vulkan-device case). `--hover "Mod Title"` puts the pointer on that installed
mod's title so its information card is in the frame, and `--hover-into-card`
moves the pointer onto the card. These flags change that run only and are never
saved.

| | |
| --- | --- |
| ![Overview](screenshots/overview.png) | ![Saves](screenshots/saves.png) |
| **Overview**: Play and Rebuild, save profiles and shortcuts, with the status column beside it | **Saves**: profiles, the slots in your save and the editor, imports from emulators |
| ![Mods](screenshots/mods.png) | ![Cheats](screenshots/cheats.png) |
| **Mods**: installed mods with on/off switches, archives, folders and GameBanana | **Cheats**: Atmosphere codes and Cheat Engine tables |
| ![Game Setup](screenshots/setup.png) | ![Appearance](screenshots/appearance.png) |
| **Game Setup**: your dump detected and validated | **Appearance**: six of the eight schemes (XiØN, Arcade, FE, Ember, Verdant and Frost) |
| ![Recompilation](screenshots/recompilation.png) | ![Diagnostics](screenshots/diagnostics.png) |
| **Recompilation**: the research pipeline | **Diagnostics**: what the runtime did and where it stopped |
| ![Graphics](screenshots/graphics.png) | ![Audio](screenshots/audio.png) |
| **Graphics**: display, upscalers, FSR 3 frame generation and optional ReShade | **Audio**: output, mix and what the game will start with |
| ![Controls](screenshots/controls.png) | |
| **Controls**: the pad map, bindings, trigger travel and tuning | |
