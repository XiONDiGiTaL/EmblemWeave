# Upgrade and recovery

This page describes the in-place updater in `apps/emblemweave/src/updater.rs` and what to do when an update, manual overlay or interrupted download leaves a mixed install. The updater handles Windows release zips and Linux tarballs or ordinary folder installs. Mounted or unpacked AppImages and RecompLauncher-managed copies do not self-update; replace the package or let RecompLauncher manage it. The commands and paths below show Windows; on Linux use the native package and `release-manifest-linux.json` flow. Diagnose first, preserve user data, and verify the matching platform manifest.

## What the updater does

1. **Check and download.** On Windows, the About/Overview update action reads the latest GitHub release, picks the `*-windows-x64.zip` asset, downloads it with `curl.exe`, and unpacks it with `tar.exe` into a temporary cache (`%TEMP%\emblemweave-update`). Linux tarball and ordinary directory installs use the same flow with the native Linux package. The download must be HTTPS.
2. **Stage the launcher.** The new `EmblemWeave.exe` is copied beside the running launcher as `EmblemWeave.exe.new` (`EmblemWeave.new` on Linux).
   The sources are written only after the staged executable exists; if that copy fails, the staged file is removed and
   the install is not changed.
3. **Overlay the release.** The release's launcher-side files (README, docs, licenses, `upscalers`) are copied over the
   install. `data`, `portable.txt`, `EmblemWeave.exe` and the `engine` folder are skipped during this overlay step. The
   WeaveCore engine sources are copied separately to `engine/weavecore` (or to a reused external WeaveCore checkout). A
   release without `engine/weavecore` is refused. The updater skips these generated paths:

   ```text
   game-build/weavecore/build
   game-build/weavecore/build
   work
   tools/.venv
   tools/bin
   tools/textures/third_party
   tools/shaders/third_party
   tools/shaders/build
   ```

   Files are replaced, never deleted. A stale file that the new release no longer ships remains; it is harmless but is
   reported by `verify_install.py` unless it is in a documented user-data/generated path.
4. **Record the carried build.** If a play folder and an existing build are present, the updater writes `carried_by` to
   the build's `emblemweave.ini` so the restarted launcher does not demand a rebuild just because the launcher version changed.
   When the update installs `engine/weavecore`, startup migration points the launcher at it, preserves user data and mods,
   and removes allowlisted obsolete legacy engine files after WeaveCore is verified. The retired engine is never a launch
   fallback. See [MIGRATION.md](MIGRATION.md).
   Quiver Launcher performs its own merge-based update and cannot write that key. On the first start after a Quiver
   update, `adopt_quiver_carried_build()` recognizes the matching `installed-build.txt` and `version.txt` and records
   the carry itself; a manual overlay has neither marker and still gets the mixed-folder warning.
5. **Back up and swap.** The current executable is copied into `Old versions\` as `EmblemWeave.exe.old` on Windows or `Old versions/EmblemWeave.old` on Linux. Each update keeps another numbered copy (`.old.1`, `.old.2`, and so on). The newest kept copy is the restore target. A short script then waits for the process to exit, retries `move /y` for up to about a minute, starts the new launcher, and deletes itself. Failure details go to the launcher log folder's `update.log`; a failure marker is written where the
   next launcher start can show it.

The overlay is not a filesystem transaction. If the process loses power, the disk fills or a destination is locked partway
through step 3, some release files can be new and some old. The old launcher still starts (the executable swap happens
last), and the built game and `data` are not touched, but the source tree can be mixed. The recovery procedure below is
for that case.

## What is preserved

| Path | On update |
| --- | --- |
| `data\` (portable mode) | Never copied from the release; preserved. |
| `%APPDATA%\EmblemWeave\` (profile mode) | Not touched; the launcher keeps using it. |
| `portable.txt` | Never added, removed or rewritten by the updater. |
| Game dump / `engine/weavecore/game/` or legacy `engine/fefw-recomp/game/` | Never copied or deleted. |
| `engine/weavecore/work/` or legacy `engine/fefw-recomp/work/` | Skipped. |
| `engine/weavecore/game-build/weavecore/build/` or legacy `engine/fefw-recomp/game-build/weavecore/build/` | Skipped; the compiled game survives in an independent install. |
| `{data}\build\` and `{data}\cache\sccache` (RecompLauncher, 0.1.47 and later) | Not touched; the compiled game and build caches survive. |
| `tools/.venv`, `tools/bin`, `tools/download`, fetched `third_party` | Skipped/preserved. |
| `Old versions\` (Linux: `Old versions/`) | Kept; each update adds an incrementing `.old` launcher copy, and the newest is the restore target. |
| Save folder `backups\` | Kept; holds save and profile backups, not launcher executables. |
| User-supplied `upscalers\` DLLs | Preserved unless a file of the same name is in the release. |

## RecompLauncher-managed storage

When `RECOMPLAUNCHER_DATA` is set, the launcher uses that folder for settings, saves and logs, and from 0.1.47 and later for build output too. The updater still replaces only launcher, docs and engine sources; it does not move,
copy or delete the launcher's `{data}` folder.

A save made before this change remains in `%APPDATA%\EmblemWeave\save` or `data\save` beside the old executable. It is
not migrated automatically: move it into `recompdata\save`, or restore it from RecompLauncher's **Saves** tab. The old
folder is left untouched. On Linux, the old Proton prefix under `~/.local/share/EmblemWeave/proton` is also left in
place; the launcher creates a new one under `recompdata/proton` on the first run.

## Diagnose a suspect install

Use the release manifest and the install verifier:

The manifest describes the published archive, so a live, played or hotfixed install is expected to report differences; see [PACKAGE.md](PACKAGE.md#verifying-a-download).

```powershell
python tools\verify_install.py --root "<install-folder>" --manifest release-manifest.json
```

- **Missing or changed release file**: the overlay did not finish, the wrong release was unpacked, or something edited a
  release file. Overlay the matching release again, or restore the launcher backup for a launcher-only problem.
- **Unknown extra file**: often a stale source or doc from the previous release, or a file a user added. Check the path;
  use `--strict` when you want extras to fail.
- **User data/build output**: ignored by design; do not delete it to make the check pass.
- **No manifest**: get the `release-manifest.json` published beside the zip. If it is unavailable, use the zip's SHA-256
  from the release notes and compare it with `Get-FileHash`; then overlay the same zip and inspect the logs.

## Recover a failed launcher swap

Symptom: the launcher does not restart, or the next start shows an update failure.

1. Close any running `EmblemWeave.exe`.
2. Read `logs\update.log` (in the portable `data\` or the profile config folder) and `update-failed.txt` if present.
3. The previous launcher is the newest copy in `Old versions\` (`EmblemWeave.exe.old`, then `.old.1`, `.old.2`, ...). Restore it with **Restore the previous launcher** on About if the launcher still starts, or manually:
   ```powershell
   Copy-Item -LiteralPath .\Old versions\EmblemWeave.exe.old -Destination .\EmblemWeave.exe -Force
   ```
4. Start the old launcher. Do not delete `data`, `engine`, `Old versions` or the built game.
5. If the update had already overlaid docs/engine sources, the old launcher can still run; use
   `verify_install.py` with the **new** release manifest to see which release files are present, then overlay the new
   release again when convenient. Never mix a manifest check with deleted user data.

## Recover an interrupted download or overlay

- The download cache is `%TEMP%\emblemweave-update`. The launcher's `clean_cache()` removes it on a later start; the
  cache is disposable. Do not move `data` or `engine` there.
- If an older launcher moved the new executable out of the cache but left the rest, the new launcher's
  `finish_interrupted_update()` finds the matching release folder and writes the missing docs/engine sources on its first
  start. If that does not happen, overlay the same release zip manually.
- If the overlay was interrupted, run `verify_install.py`; it reports missing/changed files. Overlay the same release
  again. Files are replaced, not deleted; the operation is idempotent for release files.

## Recover a mixed install

1. Keep `data/`, the game dump, `work/`, the build folder, `tools/download`, fetched `third_party`, `Old versions/` and the save folder's `backups/`.
2. Obtain the exact release zip and `release-manifest.json` for the launcher version you want.
3. Verify the zip with `verify_archive.py` and the manifest with `release_manifest.py`.
4. Extract to a **new** staging folder. Do not extract over the live install first.
5. Compare the staged release with the live install using `verify_install.py`; use the report to see what is stale.
6. Overlay the release files over the live install, or use the launcher's updater. Do not delete the live `data/` or
   build trees.
7. Start the launcher, verify **About > Storage** points at the expected data folder, and run the game once.

## Roll back to the previous release

The updater keeps numbered previous **executables** in `Old versions\`, not a full previous source tree. That is enough to recover a failed launcher swap, but not to downgrade the engine sources by itself.

- **Launcher-only rollback**: close the app, restore the newest copy from `Old versions\` as above. The docs/engine sources
  remain at the newer release; this is a mixed install, so run `verify_install.py` and expect a report. Use it only to
  regain a working launcher, then overlay the matching release or update again.
- **Full rollback**: keep the old release zip and its manifest; extract it to a new folder, preserve `data/` and the
  game folder, and point the old launcher at the existing build. Do not delete the newer install until the old one is
  verified.
- **Build preservation**: the compiled game is intentionally carried across an in-place update. If the engine ABI or
  sources changed, the launcher may offer a rebuild; do not delete the build folder unless a rebuild is required and the
  user has a backup of any data they care about.

## Transactional deployment: current state and recommendation

The updater stages the executable and backups the previous launcher, but the docs/engine overlay is a file-by-file copy
with no all-file journal. A fully transactional implementation would:

1. extract to a staging folder and verify every file against `release-manifest.json`;
2. snapshot the release-owned files that will be replaced (not `data/` or generated build output);
3. apply the overlay;
4. verify the installed files against the manifest;
5. restore the snapshot if verification fails.

`tools/verify_install.py` and the release manifest provide steps 1 and 4. The snapshot/rollback journal is not in this
change because it belongs in the launcher updater; the highest-value follow-up is to add manifest preflight and an
all-file rollback there. Until then, this page's recovery procedure is the supported path.

## Safety rules

- Never delete `data/`, `Old versions/`, the save folder's `backups/`, `game/`, `work/`, the build folder or `tools/download` to fix an update.
- Never run a destructive test against a live personal installation. Use a temporary copy with a synthetic `data/`
  sentinel and a fake build folder; verify the sentinel is byte-identical after the test.
- Check for a running `EmblemWeave.exe` and active builds before replacing files. A running executable cannot be
  replaced on Windows, and a running build can corrupt its output.
- Use the release manifest and SHA-256 values; do not trust a re-zipped or renamed download.

## Recovering save data after an update or a backup move

1. Open **Saves**. The page lists the slot files in the account folder the game
   reads (`<save folder>\account\0100000000000000706d635257464546\000`).
2. If a slot is named `<stamp>-Auto` or `<stamp>-Chapter_…`, it was moved back out
   of `backups\` by hand and the game cannot open it. Press **Recover** beside it,
   or run `EmblemWeave.exe --recover-saves`. The file is copied to `Auto` (or the
   chapter name); the stamped original stays where it is.
3. If the current save is empty while **Saves** lists a profile or a whole-save
   backup, load or restore it. The save being replaced is moved to `backups`
   first, so the step can be undone.
4. If a profile or backup is under another account folder, **Use this save** on
   the orphan list installs it at the canonical path after backing up the current
   save.
5. Do not delete `backups\` until the game has shown the playthrough and a
   restart has kept it. The diagnostic bundle's `saves.txt` lists every file,
   size and hash under the save root, so it can prove what a later launch read.
