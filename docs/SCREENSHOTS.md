# Screenshots

The screenshots are the launcher's own rendering, saved with
`EmblemWeave.exe --page <page> --screenshot <file.png>` from the 0.1.48-beta.2
build. They show the current navigation and pages, including Feature Center and
Performance Lab. The Appearance capture shows all eight schemes: XiØN, Arcade,
FE, Ember, Verdant, Frost, RecompLauncher and Light. The Graphics capture shows
the rendering, FSR 3 frame generation, DLSS replacement and post-processing
controls. The Controls capture shows the connected controller and the pad map.
The captures use a clean capture profile with no user folder or personal path;
the Game Setup path is a local game dump at `H:/FortunesWeave`.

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
| **Overview**: Play and Rebuild, readiness cards, save and mod shortcuts, and next steps | **Saves**: profiles, the current save and its actions, imports from emulators |
| ![Mods](screenshots/mods.png) | ![Cheats](screenshots/cheats.png) |
| **Mods**: installed mods with on/off switches, compatibility notes and actions | **Cheats**: Atmosphere codes and Cheat Engine tables |
| ![Game Setup](screenshots/setup.png) | ![Appearance](screenshots/appearance.png) |
| **Game Setup**: your dump detected and validated | **Appearance**: all eight schemes: XiØN, Arcade, FE, Ember, Verdant, Frost, RecompLauncher and Light |
| ![Recompilation](screenshots/recompilation.png) | ![Diagnostics](screenshots/diagnostics.png) |
| **Recompilation**: the research pipeline | **Diagnostics**: system details, frame times, settings snapshots and export |
| ![Graphics](screenshots/graphics.png) | ![Audio](screenshots/audio.png) |
| **Graphics**: rendering, FSR 3 frame generation, DLSS replacement and post-processing | **Audio**: output, mix and what the game will start with |
| ![Controls](screenshots/controls.png) | |
| **Controls**: the connected controller, trigger travel and the pad map | |
