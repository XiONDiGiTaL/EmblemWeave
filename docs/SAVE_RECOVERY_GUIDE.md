# Loading an old save in EmblemWeave

The launcher opens the save folder the game reads. If a playthrough was imported, copied or restored one folder away from that path, the launcher shows **no save** and the game starts a new profile even though the files are on disk. The Saves page finds those folders and installs them with one button.

## Where the game reads saves

| Copy | Save folder |
| --- | --- |
| Windows profile install | `%APPDATA%\EmblemWeave\save` |
| Portable install | `<folder with EmblemWeave.exe>\data\save` |
| RecompLauncher-managed install | `{data}\save` |
| Native Linux install | `$XDG_CONFIG_HOME/EmblemWeave/save` (default `~/.config/EmblemWeave/save`) |

The game opens only the slot files directly inside
`save\account\0100000000000000706d635257464546\000`. Profiles live in
`save\profiles\<profile name>\000`, and every replaced save is kept in `save\backups\<stamp>`.

## A folder the launcher can see but the game does not read

Examples are a folder from an old import or another launcher copy: `save\1795393583\000` with
the chapter files inside, instead of `save\account\0100…\000`.

1. Close the game.
2. Open **Saves**. Under **Current save** the folder is listed as
   `Save folder "1795393583": 8 files`.
3. Press **Use this save**.

![The old save folder listed under Current save](screenshots/saves-orphan.png)

The launcher copies the files into the account folder the game opens and moves the save that
was there into `backups\<stamp>` first. The old folder is only read; it is not moved or
deleted.

4. Start the game. **Continue** now shows the chapter, and **Current save** shows the slots
   that were imported. The old folder stays listed under the warning heading because it is
   still on disk and is only read, so check **Current save**, not the list, to confirm the copy.

![Current save after Use this save: 7 slots, 175 KB](screenshots/saves-adopted.png)

## Keep it as a named profile

A profile is an independent copy you can switch to later without touching the current save.

1. **Saves → Create New Profile**.
2. Choose **Save the current save as a profile** (after the step above) or
   **Import a profile backup or a save folder** (to add a folder without changing the current
   save).

![Create profile with Save the current save as a profile selected](screenshots/saves-keep-profile.png)

3. Type a name and press **Create**. The profile appears in the carousel.

![Chapter 4 created and selected in the carousel](screenshots/saves-profile-created.png)

4. Select the profile and press **Load Profile**. It is copied into the account folder the game
   reads, and the save that was there moves to `backups\<stamp>` first.

![Chapter 4 loaded: Currently loaded, and Current save reads Loaded: Chapter 4](screenshots/saves-profile-loaded.png)

## A stamped slot file inside the account folder

A file named like `1795325701-Auto` or `1795325701-Chapter_…` directly in
`account\0100…\000` was moved back out of `backups\` by hand and the game cannot open it.
Press **Recover** beside it on the Saves page, or run:

```text
EmblemWeave.exe --recover-saves
```

The stamped file stays where it is; a copy is written under the name the game expects. Do not
rename it by hand.

When a newer whole-save backup is also available, Play compares the date in the stamped file's
name (when it was moved to `backups\`) with the backup's stamp. If the backup is newer, Play asks
you to restore that backup instead of promoting the older file. Copying a file back changes its
file date but not the date in its name, so an old autosave cannot look newer than the backup.
Only `Auto` counts as the current autosave here: `Route_…` and chapter files beside it do not make
a stale `Auto` current.

## A damaged save is moved to backups before Play

Before every Play, the launcher checks the slot files the game opens in `account\0100…\000`:
`Auto`, the chapter saves, `Manual_`/`Save_` files and `Route_*`. It checks the container
markers, the frame type (type 3, zstd, is the only supported type), both container checksums,
the declared frame length, the frame's declared decompressed size and the same zstd decoder
the engine uses. `Global` (a different format) and unrelated files are not checked. Empty or
truncated files, damaged compressed data and an unsupported frame type each get their own
reason text.

If a slot cannot be read, the damaged file is moved unchanged to `save\backups\` with a name like
`<stamp>-damaged-autosave-Auto` or `<stamp>-damaged-slot-<name>`, and a `.why.txt` file beside it
gives the reason. Nothing is deleted, and an existing backup is never overwritten: another move
in the same second gets `-2` or the next free timestamp. The game then starts without that slot
in the same Play, and a notice names the slot, the reason and the backup path. That notice is
shown only after every Play check has passed. Play stops when a damaged slot cannot be moved, a
newer whole-save backup must be restored first, a stamped slot cannot be recovered, or moving
the only slot leaves the account empty beside a profile or backup that can be loaded (load that
save or confirm a new game). To try the old save later, restore it from **Saves** or copy it back
from `backups\`.

## If you move files yourself

- Close the game first.
- Slot files go **directly** into `save\account\0100000000000000706d635257464546\000`, with no
  extra folder level.
- A profile is `save\profiles\<name>\000` with the slot files inside.
- A whole old save is a folder that contains a `000` folder, placed directly under `save\`
  (for example `save\1795393583\000`). The launcher lists it as an orphan; use **Use this
  save** instead of dragging it into the account folder.
- Keep `save\backups\` until the game has loaded the save and a restart has kept it.

## If the save still does not appear

Open **Saves → Save data** and compare **Save folder** with the **Effective (emblemweave.ini)** line when the page shows one.
That is the path the game actually opens, and **Open folder** beside Current save opens it in the system file manager.

For a file-by-file inventory, open **Troubleshooter → Report An Issue**, put a line in the title
or description, and press **Create diagnostic ZIP**. The ZIP is saved under the launcher's
`reports` folder and contains `saves.txt`, which lists every file, size and hash under the save
root. Attach the ZIP to the issue.

See also [UPGRADE_AND_RECOVERY.md](UPGRADE_AND_RECOVERY.md#recovering-save-data-after-an-update-or-a-backup-move)
for recovery after an update.
