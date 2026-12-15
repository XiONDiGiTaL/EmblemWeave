# ReWeaver integration

ReWeaver is an independent editor and viewer for Fire Emblem: Fortune's Weave
mods and save data, by wicsm:
<https://gamebanana.com/tools/24806> (tool 24806).

EmblemWeave manages the official ReWeaver release. It does not bundle it, does
not reimplement its editors, and does not modify the application. The dedicated
section on the Mods page appears only while EmblemWeave finds an installation
it can validate; the GameBanana section carries the install offer when it does
not.

## What ReWeaver is

An inspected installation (`<reweaver-install>`) contains:

| File | Purpose |
| --- | --- |
| `ReWeaver.exe` | The whole application, about 79 MB. |
| `README.txt` | Requirements, setup, export workflow, log locations, `--software` flag. |
| `LICENSE.txt` | CC BY-NC-ND 4.0 plus an explicit no-decompilation clause. |
| `THIRD-PARTY-NOTICES.txt` | .NET/WPF, AvalonEdit, BCnEncoder.NET, ZstdSharp, Vortice.Windows, SharpGen. |

The executable is a self-contained .NET/WPF single-file build. Its version
resource says `0.1.1.0` / `0.1.1 beta`, product `ReWeaver`, company `wicsm`; it
is not code-signed. Only the .NET host's native PE is visible: the managed
application is inside the single-file bundle. There is no separate source
tree, library, script, service or installer.

ReWeaver reads a game dump (`updates\<version>\romfs` and `exefs`) and,
optionally, a save slot. It stores:

- settings and the translation cache in `%AppData%\ReWeaver`;
- caches, save backups, snapshots, logs and the open project's work files in
  `%LocalAppData%\ReWeaver`;
- projects where the user chooses (`.rwmod`), and exports the project's
  `romfs` files to an export folder chosen in Settings.

The executable has no documented command line other than `--software`. There
is no documented CLI, IPC endpoint, plugin interface or library entry point.
The settings file is documented by the README, but the project format and the
editors are private implementation details.

## Licensing constraint

`LICENSE.txt` grants personal, non-commercial use and permits sharing the
unmodified release archive. It forbids selling ReWeaver, distributing modified
copies, and decompiling, disassembling or reverse engineering it except where
the law allows that regardless of the license. GameBanana additionally marks
the work CC BY-NC-ND 4.0.

Consequences for this integration:

- No part of ReWeaver is copied into EmblemWeave or its release artifacts.
- The official archive is downloaded from GameBanana at install time, checked
  against GameBanana's published MD5, and kept as published.
- No decompilation, disassembly, patching or format reverse-engineering was
  done. Detection uses the PE header, the README's version line, the file
  size, and the install record; the page reads only the documented settings
  file.
- Deep editor functionality cannot be reimplemented or exposed as a native
  API without permission from the author. The integration therefore stops at
  the boundary of the published application.

## Chosen architecture

**Hybrid, adapter-first (Option B/C).**

- EmblemWeave owns the download, checksum verification, archive validation,
  installation, rollback, version comparison, update checks and launch.
- ReWeaver remains the editor. Its primary operations (units, classes, save
  editing, models, text, maps, export) stay in the original UI.
- EmblemWeave surfaces the documented outputs around it: installed version,
  install folder, logs, game dump, export folder and current project, and shows
  the export folder beside the Mods page's existing
  "Add a mod → From folder…" importer.

This preserves the original tool's capabilities, remains compatible with
future releases that keep the same layout, and introduces no second framework,
no bundled binaries and no unsupported IPC.

### Alternatives rejected

- **Native integration (A):** would require reimplementing or reverse
  engineering a closed-source application, which the license forbids and which
  would break on every release.
- **Embedded UI / IPC:** no documented protocol exists. Automating the WPF
  window or injecting into the process would be fragile and outside the
  license.
- **Bundling ReWeaver:** the license does not grant redistribution, and
  EmblemWeave has no rights to ship the creator's work.

## Installation and detection

Managed location:

```
%APPDATA%\EmblemWeave\tools\ReWeaver\
    ReWeaver.exe
    README.txt
    LICENSE.txt
    THIRD-PARTY-NOTICES.txt
    emblemweave-reweaver.json   (EmblemWeave's install record)
```

The install record stores the version label, GameBanana file id, the published
archive MD5, the extracted executable's MD5, its size, install time, source page
and the last update check. The archive MD5 proves the download; the executable
MD5 is what **Verify files** hashes later.

`reweaver::detect()` returns `None` when the folder does not exist. Otherwise
it inspects the folder and classifies it as:

- **Verified**: `ReWeaver.exe` is a PE of a plausible size, the README names a
  version, and the install record agrees on the executable size and has a
  checksum.
- **Unmanaged**: a plausible `ReWeaver.exe` exists but EmblemWeave did not
  install it, or the recorded size/checksum no longer matches.
- **Incomplete**: the folder exists but the executable is missing, truncated
  or not a Windows executable.

The dedicated section is shown for all three states so an incomplete install
can be repaired, and disappears when the folder is removed. Compatibility is
separate: ReWeaver needs 64-bit Windows 10/11. On other hosts the files can be
managed, but the launch and install actions are disabled and the page says why.
No Wine/Proton launch path is claimed.

### Install flow

1. Read `https://gamebanana.com/apiv11/Tool/24806/ProfilePage`.
2. Pick the newest current (non-archived) file that has a version and MD5.
3. Download it to a staging folder under `tools/`.
4. Reject the download unless its size matches and its MD5 equals the published
   value.
5. Extract with `zip` while rejecting absolute paths, `..`, symbolic links,
   Windows device names, too many entries and oversized expansions.
6. Require `ReWeaver.exe` (PE, plausible size) and a `README.txt` whose version
   line matches the GameBanana version.
7. Copy the payload to a sister folder, hash the extracted executable, write the
   install record, and validate again.
8. Move the old managed folder aside, move the new one in, re-inspect; any
   failure removes the partial copy and restores the old one.
9. Carry files the user added to the managed folder into the new copy. User
   settings, projects, save backups and downloaded ffmpeg live outside it and
   are never touched.

The MD5 is GameBanana's published value. If a release has no checksum,
EmblemWeave refuses to install it rather than inventing one.

### Update flow

- The ReWeaver section checks GameBanana in the background: once per session
  when the last check is older than six hours, and whenever **Check for
  updates** is pressed.
- Installed and available versions are compared as `major.minor.patch`; the
  original version label (for example `0.1.1 beta`) is shown as published.
- **Update** downloads and validates exactly like a fresh install, then uses the
  same staged replacement and rollback.
- **Reinstall** is offered for the current release and for an unmanaged or
  incomplete copy.
- The latest update entry's changelog is shown as release notes when GameBanana
  publishes one.
- ReWeaver's own settings and projects are preserved because they are outside
  the managed folder. Files added inside the managed folder are carried over.
- If an installed copy is newer than the GameBanana file, no downgrade is
  offered.

### Process safety

Before replacing or removing files, EmblemWeave checks the Windows process list
for `ReWeaver.exe`. A running copy blocks the operation with an explanation;
the old installation is left untouched. Windows locks a running image, so this
check is necessary rather than cosmetic.

## Mods page behavior

The dedicated card follows the Trinity Core pattern: an elevated card with a
collapsed header showing `ReWeaver · version · status`, expanded on demand.

It shows:

- name and a generated `RW` monogram (the creator's artwork is not copied);
- installed version, install status and compatibility;
- managed/unmanaged/incomplete explanation;
- Open ReWeaver, Software rendering (`--software`), Check for updates,
  Update/Reinstall, Verify files, Open folder, Logs and Remove;
- the last update-check time, latest GameBanana version, file name, size and
  release notes;
- links to the GameBanana page and update history;
- the game dump, export folder and current project read from ReWeaver's
  documented settings file, with Open buttons.

The GameBanana section always carries a single ReWeaver row while ReWeaver is
absent: name, "not installed", a short description and **Install ReWeaver**.
That row is the install offer, not the management section, so nothing permanent
appears where the dedicated section belongs.

## Interaction with Trinity Core and mods

ReWeaver is independent of Trinity Core, NXP and EmblemWeave's build pipeline:

- It does not load Trinity and does not need it.
- It does not write EmblemWeave's `play\mods` folder; EmblemWeave never writes
  ReWeaver's export folder or `.rwmod` projects.
- Its managed files live under `%APPDATA%\EmblemWeave\tools`, outside the mods
  folder, so mod conflict scans and updates cannot collide with it.
- Installing or updating one tool cannot change the other's files.
- ReWeaver's exported `romfs` can be installed deliberately through the
  existing "Add a mod → From folder…" path; the page shows the export folder to
  make that route obvious.

## Tests

Unit tests in `reweaver.rs` cover:

- GameBanana tool-link parsing;
- README version parsing;
- missing executable / incomplete classification;
- a hand-copied installation being detected as unmanaged;
- unsafe archive paths and Windows device names;
- MD5 against the known `abc` vector;
- replacement of an old copy while preserving an added user file;
- a running ReWeaver blocking the update and leaving the old copy intact;
- a README/GameBanana version mismatch refusing the replacement.

The UI is not unit-tested. Manual checks for this change:

- ReWeaver absent: no dedicated section; one install row in GameBanana;
- install through the row: section appears, version and checksum shown;
- expand/collapse and all buttons;
- update check with no update, then with a newer GameBanana release;
- remove: section disappears, settings/projects retained;
- incomplete folder: section reports it and offers Reinstall.

## Known limitations

- Windows x64 only. No Wine/Proton execution is supported or claimed.
- The editor itself is not embedded: ReWeaver's license and architecture make
  that impossible without the author's API or permission.
- The project format `.rwmod` is not parsed. EmblemWeave does not list or edit
  ReWeaver projects; it opens the application and shows the current project's
  path from ReWeaver's settings.
- Update discovery depends on GameBanana's Tool API and published MD5. If
  GameBanana changes those fields, checks fail visibly; EmblemWeave does not
  fall back to unverified downloads.
- The GameBanana page remains the source of truth. EmblemWeave does not mirror
  or cache a release.
