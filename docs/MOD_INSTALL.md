# Installing mods from an archive

The Mods page installs a mod from a downloaded archive in three ways, all of which run the same code:

- **Drop the archive on the Mods page.** Drag it from Explorer onto the page; the drop target turns accent-colored
  while a file is dragged. Several archives can be dropped at once and install one after another.
- **Click the drop target** or press **From archive…** to choose a file.
- **Press From folder…** for a mod already unzipped by hand.

A drop is handled by one page at a time. Dropping a file on any page other than Setup or Mods opens Mods and starts the same review and install.

## Supported archive formats

| Format | Notes |
|---|---|
| `.zip` | The format every GameBanana download uses. Windows reads it with `tar.exe` (bsdtar); Linux reads it with the launcher's own ZIP reader. |
| `.7z` | Windows reads it with `tar.exe` (bsdtar); Linux reads it with the same 7z reader the add-on packs use. |
| `.rar` | Read with the `rar-reader` crate, a pure-Rust RAR reader ported from libarchive, on Windows and Linux alike. RAR 4 (stored, LZSS and PPMd) and RAR 5 are read; encrypted entries, links and unsupported RAR 4 solid continuations are refused with a message saying so. |
| `.tar`, `.tar.gz`, `.tgz` | Read by `tar` on either system. |
| A folder | A mod unzipped by hand. |

Anything else is refused with a message naming the file; a file name never decides what a package *is*, only whether it
is worth opening.

## Supported package structures

The archive is unpacked into a staging folder and read there, so the enclosing folder a download usually has is
harmless. Recognised, in the same terms the Mods page shows:

- **RomFS mods**: a `romfs/` folder, or the game's own RomFS top folders (`Character`, `Sound`, `GameData`, …) at the
  top of the mod.
- **Code mods**: one or more `exefs/*.dll` exports (`nxmod_init`), optionally with `exefs/*.sites` declaring the hook
  sites the library needs.
- **ExeFS patches**: `exefs/*.sites`, `.ips`, `.ips32`, `.pchtxt` files, which apply when the game is built. An
  emulator package's `exefs_patches/` folder is recognized as its patch half and installed under `exefs/`; malformed
  patch files are flagged in the review.
- **Combined mods**: RomFS and code together, which is what most gameplay mods are.
- **One archive holding several mods** (`Mod/enable/…`, `Mod/disable/…`, platform folders): the launcher offers the
  variants to pick from instead of guessing. Optional parts of one mod install together; variants that exclude each
  other install one, with the others switched off.
- **Mods with extra data folders**: a mod's own files beside `romfs/` and `exefs/` (a `settings.ini`, a
  `charloader/` data folder) are installed with it.
- **EmblemWeave metadata**: `emblemweave.json` supplies title, author, version, description and GameBanana identity
  when present. Missing metadata shows as unknown; installation is not blocked by it.

A package that cannot be identified (no RomFS, no code, no patch, no data) is refused with the reason rather than
installed as an empty folder.

## What happens on install

1. The archive's listing is checked (see *Security*), then it is unpacked into a staging folder under the launcher's
   data folder.
2. The staging tree is analyzed: what it holds, which variants it offers, how many files each has, which version of
   the game's ExeFS its hook sites name.
3. One structure installs straight away unless a patch fails the install-time preflight; several structures, or a
   patch preflight problem, open the review dialog, where each variant is listed with its file count, patch problems
   are shown, and the install is confirmed.
4. The mod is built in a `.partial-…` folder and renamed into place, so a failed install leaves nothing half copied.
   On an error, every folder that install had made is removed again.

An installed mod is a folder under the mods folder, switched on unless its name starts with `_` or `-`. Re-importing under the same folder name replaces that installed copy. Nothing in the archive
is executed: code libraries are only loaded by the game, at its next start.

## Dependencies and compatibility

- **EmblemWeave and game build**: the `.sites` file in a code mod names the build ID of the `main` its hook sites
  belong to. Sites for another build ID are left out instead of applied to the wrong code, and a `.sites` line that
  does not name a site inside `main`'s code stops the build with the file and line.
- **Trinity / NxModApi**: a native library (`.dll` on Windows, `.so` on Linux) is loaded only by a game built with the matching runtime; the runtime checks
  `api->version` and the mod declines cleanly when it is too old. Trinity is bundled, so a Trinity-using code mod needs
  no separate install.
- **Declared requirements**: a GameBanana page's requirements are read when installing from GameBanana, not from a
  local archive, which carries no page metadata.
- **Unknown compatibility is not a refusal.** A missing description, author or version is reported as unknown and the
  install proceeds; only a structure the launcher cannot use, or an unsafe archive, is refused.

## Conflicts, updates and rollback

- **Existing files**: the conflict scan on the Mods page lists files two switched-on mods both ship, and install
  warnings name a library two code mods share. A shared asset is composed rather than left to name order: the page runs
  Trinity's `trinity-modweave` on the game's own copy and each mod's copy, and shows the result there (every
  applied change and the mod that made it, or the engine's reason for refusing) instead of the old last-mod-wins
  warning. The launcher ships the tool: it writes it to the data folder's `tools\trinity-modweave`
  (`data\tools\trinity-modweave` for a portable copy, `%APPDATA%\EmblemWeave\tools\trinity-modweave` otherwise)
  whenever it is missing or different, so a clean install composes without building Trinity. A copy named by
  `EMBLEMWEAVE_MODWEAVE`, beside the launcher, or in its `tools` folder is used first; without any of them the page
  keeps the warning and says which place it looked.
  Installing a second copy of a mod under a different folder name never overwrites the first: it comes in under its own
  folder, switched off while the first is on.
- **Updates**: GameBanana installs of the same page update in place: the previous copy is moved aside (its folder is
  reported), settings files are carried over, `.ini` files gain the sections and keys the new version added, and the
  new version's defaults for other settings are written beside the user's as `<name>.new`.
- **Rollback**: the previous copy is kept in the mods folder's removed folder rather than deleted, so an update can be
  undone by moving it back and switching it on. Removing a mod moves its folder there too and removes only that
  folder: no file another mod ships is touched.
- **Installation record**: `emblemweave.json` in each installed folder records what the launcher knows: title, author,
  version, GameBanana mod and file, install time, the extra folders it installed and the variant chosen.

## Build state

Installing a mod never rebuilds the game by itself, and only a change that affects the built executable asks for one:

| Installed | What the page says |
|---|---|
| RomFS only, or data only | Nothing; the game reads it at the next start. |
| ExeFS patches, or a `.sites` file with hook sites | *It adds hook sites to the game's code: press Build the game…* |
| Code mod whose sites the built game lacks | *code mod: needs Build the game* on its row |

That note is computed by comparing `weavecore.sites` beside the built executable with the merged list of `main.sites` plus
every installed mod's sites, so it clears as soon as a build has lifted those sites in, and stays clear across launcher
restarts while the installed mods do not change. Switching a mod off needs no rebuild: a site with no hook attached
only passes through. Removing or adding sites does.

## Checking whether a code mod ran

After a launch, the runtime writes `weavecore.mods.json` beside `weavecore.log` in the run folder (a game started by hand from its
build folder writes it beside `weavecore.exe`). It describes what the launch found and what each code-mod library did, not what
the mod is meant to do:

- `phase` is `loaded` until `nxmod_init` has run, then `started`; `sites` and `sites_known` say how many hook sites the
  built executable was lifted with;
- every row carries the mod's `folder`, its `dll`, and a `status`: `started`, `waiting` (`nxmod_init` not run yet),
  `declined` (the mod returned an error), `declined-at-load` (`nxmod_early` returned an error, so `nxmod_init` was not
  called) or `failed` (the library did not load, with `error` naming why);
- a row also lists the `early` and `init` return codes, the `hooks` it registered by kind, the `panels` it added, and
  `missing_sites`: sites the mod lists that this build has no site for, so they never run (`-1` when unknown);
- optional `id`, `version` and `order` fields carry the mod's identity and 1-based load-order position, and
  `callback_errors` counts caught C++ exceptions from its runtime callbacks/events/hooks. `manifest_error` names a
  manifest parse/type problem; `compatibility_errors` and `compatibility_warnings` carry the same manifest, API,
  runtime, dependency, conflict and load findings as the F1 Mods page. `discovered[]` entries carry the same fields
  (`id`, `version`, `manifest_error` and the two compatibility arrays) when present.
- A runtime callback or hook C++ exception is isolated and logged; a frame callback, file editor, mod function, panel
  or hook stops after 3 caught exceptions, and an event listener stops after 3 failures without stopping other
  listeners. This is not a sandbox: access violations, crashes, hangs or memory corruption in native mod code can
  still stop the process.

A row with `status: started`, no hooks and no panels is a mod that loaded and did nothing; `missing_sites` above zero
means the game needs another build with that mod switched on. The Mods page reads the same file and shows the state on
the mod's row, so neither needs the log.

The F1 Mods tab also shows each installed mod's title, identifier, version, manifest compatibility status (invalid
manifest, NxModApi range mismatch, missing dependency, active conflict, duplicate identifier) and live runtime state
when a code mod ran in this session. Switching a mod on or off takes effect at the next launch; live unloading of a
running mod is not supported.

## Security

- Everything is unpacked into a fresh staging folder; nothing is written into the mods folder until the staging tree
  has been analyzed.
- Before extraction the archive's own listing is checked and refused if it holds an absolute path, a drive letter, a
  `..` component, a link (symlink or hard link) instead of a file, more than 60,000 entries, or more than 8 GiB
  uncompressed. `tar.exe` refuses the path cases itself as well; the launcher check turns that into a message and adds
  the two limits.
- An archive that cannot be read is refused with the reason; a mod whose files cannot be identified as anything the
  game can load is refused rather than installed empty.
- Nothing in a mod archive is run, registered or given a path outside the mods folder. Installs happen on a background
  thread; the page stays responsive.

## Known limitations

- Only the first archive in a session is inspected immediately; the rest queue behind it, so a large drop installs one
  at a time.
- A local archive carries no GameBanana page, so its requirements, screenshots and update feed are unknown until it is
  installed and the page is matched by name.
- A mod that ships only data for another mod (a character pack's `charloader/` folder, for example) is recognized as
  part of its parent mod only when it also ships RomFS; data alone is refused.
- Install order inside one archive is the order the launcher names it in, not a dependency order; mods that must load
  in a particular order are ordered by mod name, which is what the game uses.
- No signature or hash is verified for a local archive: it is the file the user chose. GameBanana downloads are checked
  against the MD5 that page publishes.
