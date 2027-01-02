# WeaveCore migration inventory

This page is the authoritative inventory and architecture record for the
automatic migration from the retired `engine/fefw-recomp` layout to WeaveCore at
`engine/weavecore`. The implementation lives in `crates/weave-core` and runs at
launcher startup before engine resolution.

## Classified inventory

Every location that can exist in an older installation is classified below.
Cleanup is allowlisted: only category 5 entries in the retired engine folder are
removed, and only after the WeaveCore tree is validated and the layout state is
committed.

| Category | Locations | Handling |
| --- | --- | --- |
| 1. USER DATA | Launcher `data/` (portable) or profile folder (`config.json`, saves, `account/`, `backups/`, `mods/`, `play/`, controller profiles, custom bindings, `game_paths.txt`, game folder selection, logs, custom content); `data/play/fefw.ini` (migrated to `emblemweave.ini` by the run-config migration below, original kept) and `controls.ini`; a game dump or custom files under a legacy `game/` folder; unknown files left in the legacy folder. | Preserved in place. Never rewritten, moved or deleted by migration. |
| 2. MIGRATABLE DATA | Active engine pointer `engine.txt` in the launcher data folder. | Backed up under `migrations/backups/engine-layout/<fingerprint>/engine.txt`, then rewritten atomically to `engine/weavecore`. |
| 3. REUSABLE DATA | Saves, mods, controller settings, graphics/audio settings, game paths, legal notices (`LICENSE`, `LEGAL.md`) and compatible caches under the user data folder (`data/cache/shaders`, `data/cache/bc7`). | Retained. Same launcher data layout is used by WeaveCore. |
| 4. REGENERATABLE DATA | Legacy `work/build`, `work/shaders`, `work/shader_cache`, `work/bc7_cache`, `work/logs`; WeaveCore rebuilds its own caches under the launcher data folder or its active engine tree. | Removed from the retired engine folder when migration succeeds; rebuilt by WeaveCore. Unknown `work/` entries such as `work/play` are preserved. |
| 5. OBSOLETE ENGINE ARTIFACTS | Legacy engine source folders (`recomp`, `runtime`, `game-build`, `tools`, `reshade`, `locales`, `docs`, `.github`, `android-game`), legacy root files (`README.md`, `SECURITY.md`, `.gitignore`, `tools.lock`, `README-LEGACY.txt`, `shader_order.txt`, known `fefw`/`fefw_rt` binaries and symbols, `nxrt.log`), and the legacy cache entries above. | Removed by the explicit allowlist in `crates/weave-core/src/inventory.rs` after layout verification. Symlinks are refused and reported. |
| 6. UNKNOWN | Any other file or folder in the legacy location. | Preserved; reported as `legacy_preserved`. Never removed automatically. |

## Staged migration

1. **Adopt staged engine.** If `engine/weavecore` is absent, startup checks the
   old launcher's unpacked update cache (`<temp>/emblemweave-update/unpacked/<release>/engine/weavecore`)
   and validates and moves or copies it into `engine/weavecore`. Older published
   launchers copy only `release/engine/fefw-recomp` and top-level non-engine
   folders, so this bridge recovers the WeaveCore tree before that cache is
   cleaned.
2. **Prepare.** Validate WeaveCore (`recomp/CMakeLists.txt`,
   `runtime/CMakeLists.txt`, one game-build CMake entry point, optional engine
   version). Record the pointer backup and a journal when the pointer changes.
   Compare versions so an older WeaveCore never replaces a newer legacy engine.
3. **Commit layout.** Atomically write `engine.txt` and the migration state
   (`<data>/migrations/weavecore.json`, schema 1, one record per install) with
   `cleanup_completed: false`. The state is the commit point. A journal replay
   completes or rolls back an interrupted pointer switch.
4. **Verify and clean.** Remove only the allowlisted obsolete engine entries and
   legacy cache paths. Delete the old folder only when it is empty. Verify no
   legacy engine markers remain.
5. **Record completion.** Write `cleanup_completed: true`, `legacy_installed`
   and `notice_pending`. A real legacy installation sets `notice_pending`; a
   clean install or a marker-only fresh extraction does not.
6. **Notify.** The launcher takes the notice once near Play and clears
   `notice_pending`. The success text is: "EmblemWeave now uses its own
   WeaveCore engine. Your installation has been updated and obsolete engine
   files have been cleaned up."

## Run-configuration migration

Legacy run folders keep their settings in `fefw.ini` with a `[fefw]` section.
At launcher startup, `crates/weave-core/src/run_config.rs` migrates this file to
`emblemweave.ini` with `[fortunesweave]` headers:

- The legacy file is validated as UTF-8 and INI-like key/value syntax; a
  malformed file is left untouched and an error is logged.
- Section headers are rewritten without changing comments, line endings,
  whitespace or values. The migrated text is checked for semantic equality
  before it is published.
- The new file is written to a temporary file, flushed, read back, and
  published without replacing an existing destination (hard link, or a checked
  rename where hard links are unavailable). A stale temporary file from an
  interrupted run is replaced safely.
- An existing `emblemweave.ini` is never overwritten, and a repeated run is a
  no-op. The original `fefw.ini` is preserved.
- The launcher logs `[EmblemWeave::Launcher] run config: ...` on migration,
  failure or validation. The runtime itself also reads `[fefw]` and
  `NXRT_FEFW_*` as fallbacks when no `[fortunesweave]` / `NXRT_FORTUNESWEAVE_*`
  value is present.

## Failure and recovery

- A cleanup failure leaves WeaveCore active and the layout state committed with
  `cleanup_completed: false`. The launcher shows an action notice near Play with
  **Retry migration** and **Engine setup** actions. The next start retries
  cleanup without changing the layout again.
- A migration error (missing or invalid WeaveCore, corrupt or newer state,
  interrupted migration conflict, pointer error, permission failure) is logged
  to `<data>/migrations/last-error.txt`. The launcher shows an action notice and
  blocks Play. It never starts the retired legacy engine.
- An explicit user-selected external engine pointer (`EW_ENGINE` or a pointer
  outside the known legacy/target paths) is preserved and never rewritten.
- A mounted or unpacked AppImage is read-only and is not migrated in place;
  packaged AppImages ship WeaveCore directly.
- The legacy engine is no longer a selectable or launchable fallback. If
  `engine/weavecore` is missing and legacy files remain, migration returns
  `NoWeaveCoreInstalled` and the launcher explains the recovery path.

## Tests

`cargo test -p weave-core` covers clean installs, migration and cleanup,
user-data and legal-notice preservation, unknown files, corrupted and interrupted
states, rollback and recovery, version checks, repeated runs, cleanup failure
and retry, update-cache adoption, marker-only clean installs and the one-time
notice lifecycle.
