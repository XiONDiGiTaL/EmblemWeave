# Importing a mod from anywhere

EmblemWeave installs a mod from its **contents**, not from where it came from. A
GameBanana download, a ZIP from a forum, a folder a player assembled and a
project built on this PC go through the same inspection, the same review dialog
and the same install. This page is the reference for what the launcher
recognizes, what it refuses, and how to lay out a mod of your own.

The rules live in one module, `apps/emblemweave/src/modclass.rs`. Trinity
carries a copy (`integrations/launcher-plugins/mod_compat.rs`) and the same rules
in Python (`tools/mod_compat.py`), so both applications classify a package the
same way. `tools/check_mod_compat.py` fails when the copies drift apart;
`--trinity PATH` or `TRINITY_ROOT` selects the Trinity checkout.
`tools/check_trinity_compat.py` runs it in CI: it refreshes the `Trinity-main`
checkout to the latest Trinity `main` before each check, retries for a short
time when a simultaneous Trinity push is still landing, and confirms `main`
did not move during a passing check. It refuses to update a checkout that has
modified tracked files.

## Ways to import

| Way | What it takes |
| --- | --- |
| Drop on the Mods page | ZIP, 7z, RAR, TAR, TAR.GZ, an extracted folder, or a single `.ips`, `.ips32` or `.pchtxt` |
| Drop anywhere else in the launcher | The same files, forwarded to the Mods page |
| *From archive…* / *From folder…* | The same, through a file picker |
| `EmblemWeave.exe --preview PATH` | Prints the classification and exits; nothing is installed |

Several items may be dropped at once. They are inspected and installed one after
another, each through its own review.

## What a package can hold

A package is a folder (or an archive that unpacks to one) with up to three
parts. Each part is found by its folder:

| Part | Where | What it is |
| --- | --- | --- |
| RomFS | `romfs/` anywhere in the package | Game files the engine lays over its own |
| Code | `exefs/*.dll`, `exefs/*.so`, `lib/*.so`, `exefs/*.sites` | A native library the runtime loads (`.dll` on Windows, `.so` on Linux), or hook sites the build needs |
| Patch | `exefs/*.ips`, `*.ips32`, `*.pchtxt` (also in subfolders), or an emulator package's `exefs_patches/` | A patch the build applies to its copy of `main` |

A package with `romfs/` only is a **RomFS** mod. A package with a native library
or hook sites only is a **code mod**. A package with patches only is a **patch** mod. A
package with more than one part is **RomFS + code**: the launcher installs all
its parts into one mod folder, because they are meant to work together.

Two other layouts are understood, because real downloads use them:

- A bare RomFS folder (`Msg/`, `Character/`, …) with no `romfs/` wrapper is
  treated as the overlay itself.
- `g0-data/` beside `exefs/` (the fefw-recomp layout) is installed as the mod's
  `romfs/`.
- An emulator LayeredFS layout with `exefs_patches/` beside `romfs/` (patches
  usually one patchset folder deeper) is installed as one mod, with those patch
  files under `exefs/`. A package that has both `exefs/` and `exefs_patches/`
  installs both halves into its `exefs/`. A manually installed mod that keeps
  `exefs_patches/` is listed and read by the patcher without being moved first.

Nested wrappers are searched a few folders deep, so an archive with one top
folder (`MyMod/romfs/…`) works.

## Code mods

- A `*.dll` in `exefs/`, or a `*.so` in `exefs/` or `lib/`, is a code mod
  **only** when it carries one of the runtime's entry-point export names:
  `nxp_get_plugin`, `nxmod_init` or `nxmod_early`. A library without one is
  listed in the review as not installed and is never copied into the mod folder.
  A package's `lib/*.so` is installed under `exefs/`, where the runtime loads it.
- An `*.exe`, `*.bat`, `*.cmd`, `*.com`, `*.msi`, `*.ps1`, `*.sh`, `*.py`,
  `*.js`, `*.elf` or `*.nro` is never installed and never run, wherever it sits
  in the package. A `.so` without a mod entry point is refused the same way.
- `*.sites` files are hook sites: installing them asks for the game to be built
  again.
- A code mod's own settings beside its library (`config.json`, `quick.ini`, …)
  are copied with it; they are not classified as parts.
- An `*.nro` is not a code mod for this runtime: it runs only on an emulator's
  plugin loader, and the review says so.
- A Windows `.dll` is loaded only by the Windows runtime. The native Linux
  runtime loads ELF `.so` builds; see `docs/NATIVE_PLUGIN_ABI.md`.

## Patches and game builds

The build applies patches to its own copy of `main`. Three formats are
supported:

| Format | Build ID |
| --- | --- |
| IPS | 32 or 40 hex digits, from the file name |
| IPS32 | 32 or 40 hex digits, from the file name |
| PCHTXT | `@nsobid-<id>` in the file's first lines |

A patch file name (without extension) may be the build ID
(`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips`), and a subfolder of `exefs/`
may hold it. The patch must stay inside `main`'s file-backed NSO text, rodata or
data segment; header writes, padding, `.bss` and executable segment growth are
refused. Patched code is recompiled into the lifted game, with mod-patched
functions lifted without the ABI flag/temporary-register optimizations, and a
patch may not overwrite an instruction that an active `.sites` hook uses. See
[PATCHES.md](PATCHES.md) for the full rules, conflict checks and rebuild rules.

When a patch names the current game build, the mod installs switched on. When it
names another build, the mod still installs, but **switched off**, and the Mods
page says which build the patch wants. Switching it on would only make the build
refuse the patch. A single patch dropped on its own is staged as
`exefs/<name>` and follows the same rule.

## The review before install

Nothing is copied into the mods folder until the review has shown:

- the name, version and author, with the name editable;
- the classification, with the file counts (`RomFS + code: 519 game files, IPS
  for build DB93…`);
- the build a patch names;
- files that will not be installed, and why;
- patch files that fail the install-time syntax or size check, as `patch
  problem: …` warnings (the build still checks the patch against the game's
  build ID and main size);
- files the choice would replace in a mod that is switched on;
- an installed mod of the same name: installing replaces that copy and keeps
  its settings, instead of adding a second one.

A valid, compatible mod is switched on as it installs. A mod installed for
another build, or a second copy of one already on, is installed switched off,
with the reason on its row.

## Security

Imported packages are untrusted input:

- An archive's listing is read before extraction. Absolute paths, drive letters,
  `..` parts and links are refused, as are more than 60,000 entries or more than
  8 GiB uncompressed. The same check runs for local drops, folder picks and
  GameBanana downloads.
- A folder's tree is walked without following links, so a link cannot pull a
  file from outside the package into a mod.
- Only the parts above are copied. Executables, scripts and libraries without
  an entry point stay in the package.
- A patch is copied and applied by the build's own patcher; it is never run as a
  program.
- A malformed archive or an unusable package fails with a message in the page,
  not a crash.

## Making your own mod

1. Make a folder named after the mod.
2. Put game files under `romfs/`, keeping the paths the game uses
   (`romfs/Msg/USen/Chapter.msbt.zst`).
3. Put code under `exefs/` (or `lib/` for a Linux `.so`): a native library with an entry point, `.sites`, or patches
   named after the build.
4. Optionally add `emblemweave.json` at the root for the name, version, author
   and source:

   ```json
   { "title": "My Mod", "version": "1.0.0", "author": "me" }
   ```

5. Drop the folder on the Mods page (or zip it and drop the archive).

A manifest is optional. Without one, the folder name is the mod's name, and the
review lets you change it before installing.

## Unified manifest and compatibility classification

`emblemweave.json` at a mod folder's root is the unified manifest. It is
optional, and an existing manifest with only `title`, `author`, `version`,
`description` and `source` keeps working. The reader ignores keys it does not
know; the launcher's install record keeps them when it rewrites the file. A
field that takes a list also accepts one string.

| Key in `emblemweave.json` | Meaning |
| --- | --- |
| `id` (`mod_id`) | Mod ID. Falls back to `plugin.json`'s `id`, then the folder name. |
| `title` (`name`) | Display name. Falls back to `plugin.json`'s `name`, then the folder name. |
| `author` (`authors`) | One author or a list. |
| `version` | Mod version. |
| `description` | Short description. |
| `source` | Project or download page. |
| `supported_game_version` (`supported_game_versions`) | Game update versions or `main` build IDs the mod supports; `*` or `any` accepts every version. |
| `supported_api_versions` | API versions or ranges the mod accepts, as `namespace:version` or `namespace:min-max` (for example `nxmod:2-6`, `nxp:1`). |
| `target_platform` (`target_platforms`) | `windows`, `linux`, `any`, or a list of them. |
| `required_runtime` (`required_runtimes`) | Host runtimes the package accepts, such as `emblemweave`. A list is a set of alternatives. |
| `dependencies` | Mod IDs or names that must be active. All are required. |
| `conflicts` | Mod IDs or names that must not be active. |
| `required_capabilities` (`requires_capabilities`) | Host capabilities the mod requires, such as `nxp.notice`. All are required; a missing one rejects the mod at runtime. |
| `optional_capabilities` (`optional_capability`) | Host capabilities the mod can use but does not require. An unprovided one is a runtime warning only; the mod stays eligible. |
| `package_contents` | Parts the package declares: `romfs`, `code`, `patch`. These are checked against package detection; other entries are informational. |
| `installation_instructions` (`install_instructions`) | Text, or a list joined by newlines. |

Fields missing from `emblemweave.json` are filled from a legacy `plugin.json`:
`id`, `name`, `authors`, `version`, `description`, `dependencies`, `homepage`
(as `source`), `hosts` (as accepted runtimes), `abi` (as the API range
`nxp:<min>-<max>`) and the `windows`/`linux` keys of `entry` (as target
platforms). Its `capabilities` list is not treated as a requirement; use
`required_capabilities` for that. `mod.toml` is recognized as package metadata
but is not parsed by this reader; use `emblemweave.json` for unified fields.

A malformed manifest or a field of the wrong type is ignored with a note, not
an install error. Package detection still decides what can be installed.

### Runtime-side validation and compatibility errors

The play runtime reads installed manifests for compatibility enforcement, the F1
Mods page and the mods report through `nxrt::mod_info::installed_manifest()`
(`mod_info.cpp`) and `evaluate_all_manifests()`. It reads `id`, `title`,
`version`, `author`, `dependencies`, `conflicts`, `supported_api_versions`,
`required_runtime` (`required_runtimes`), `supported_game_version`
(`supported_game_versions`), `required_capabilities` (`requires_capabilities`) and
`optional_capabilities` (`optional_capability`) from `emblemweave.json`, with
`plugin.json` as the fallback when no unified manifest exists. Fields missing
from a valid `emblemweave.json` are filled from a valid `plugin.json`.

The whole top-level manifest must be valid JSON. Malformed JSON, an
unterminated object or trailing data sets `invalid` and reports
`invalid manifest: emblemweave.json: <reason>` (or `plugin.json: <reason>`), also
stored as `manifest_error` in the report; readable fallback fields are still
shown, but the manifest never appears clean. A known field with the wrong type
is skipped with a warning (`manifest warning: ...`); it is not used as a value,
and F1 shows the warning line instead of green `compatible`.

`manifest_compat()` checks the declared requirements that the runtime can know:

- `supported_api_versions` tokens `nxmod:N` / `nxmod:min-max` against NxModApi
  version 7, and `nxp:N` / `nxp:min-max` against NXP version 1. A namespace that
  is stated but not accepted produces `requires NxModApi <tokens>; this runtime
  provides NxModApi 7` or `requires NXP <tokens>; this runtime provides NXP 1`.
  A malformed token for that namespace (including a bare `nxmod`) fails the
  check; a namespace with no token is unconstrained.
- `required_runtime` alternatives against the host runtime id (`emblemweave` in
  this build; `*` and `any` accept every runtime), producing `requires runtime
  <values>; this runtime is <id>` when none matches.
- `required_capabilities` against the interfaces the runtime always serves
  (`nxp.nxmod`, `nxp.host`, `nxp.input`, `nxp.render`, `nxp.notice`,
  `nxp.graphics`), producing `requires capability: <name>` for a missing one.
- `optional_capabilities` not provided by the runtime produce the warning
  `optional capability not provided: <name> (the mod may load with reduced
  function)`; the mod stays eligible.
- `supported_game_version` is checked against the installed game's build
  identity when it is known and authoritative (the ExeFS main NSO build ID, or a
  listed game version from the game module's known-build table). A mismatch is a
  blocking finding (`game build <id> does not satisfy supported_game_version:
  <values>`). When the identity is unknown, is only the labeled exefs
  fingerprint, or is an authoritative build ID this game module does not list
  (so its game version is unknown), a stated non-wildcard requirement produces
  the warning `game version requirement not checked by the runtime...`; unknown
  never passes as compatible. A requirement token that names a different build
  ID on an unlisted build still blocks. The launcher's install-time classifier
  checks it when it has the build/update facts.

The shared evaluator also checks missing or ambiguous dependencies, active
conflicts, duplicate mod identifiers, dependency cycles, transitive rejection
through required dependencies and invalid manifests; the loader enforces the
same result before loading any library. The deterministic policy is in
`engine/fefw-recomp/runtime/docs/MOD_INTERFACES.md` ("Compatibility enforcement
policy"): invalid manifests, unsupported API requirements, incompatible
runtime/game/capability requirements, missing dependencies, duplicate ids and
active conflicts (both sides) reject the mod; a rejected provider rejects its
dependents transitively; cycle members are all rejected; optional capability
warnings, unverified game-version requirements and legacy no-manifest notes do
not block. A folder with no manifest is a legacy mod under the explicit legacy
policy: it stays eligible with the warning `legacy mod: no manifest; loads
without manifest checks (compatibility not verified)`. A malformed manifest is
never bypassed by the loader.

The report carries these findings in `compatibility_errors` and
`compatibility_warnings`, adds `validated`/`eligible`/`rejected` flags to
`discovered[]`, game identity fields to its meta, and a `rejected` row
(`status`/`state` `rejected`, `dll: ""`) for each enabled mod rejected before
loading (a rejected data-only mod's RomFS overlay is left out as well). The
launcher's package classifier (`--preview`, `prepare`) uses the same field names
but is a separate install-time policy.

The launcher also classifies the package from the manifest and the detected
parts. `--preview PATH` prints the manifest source, the class and the reasons
for each choice. The seven classes and the checks are described in
[MOD_COMPATIBILITY.md](MOD_COMPATIBILITY.md#package-compatibility-classes).
Classification does not change install decisions.

## Limitations

- A malformed manifest is diagnosed, not repaired. Fix the manifest file or
  ask the mod author; the runtime does not guess missing identity fields.
- The runtime's API range check understands numeric `nxmod:` and `nxp:`
  versions and ranges only; other namespaces are left to their owning layer.
- `supported_game_version` is verified only against an authoritative game build
  identity (the ExeFS main NSO build ID and the game module's known-build table).
  With an unknown identity or only the labeled exefs fingerprint it is shown as
  an unverified warning instead of a pass.
- An archive must be one the launcher can read: ZIP, 7z, RAR, TAR, TAR.GZ. On
  Windows the system `tar.exe` (bsdtar) reads ZIP, 7z and TAR. A RAR is read by
  the `rar-reader` crate on every system. On Linux the launcher reads ZIP and 7z with
  the `zip` and `sevenz-rust2` crates. An archive it cannot list fails before
  extraction.
- A patch whose name has no build ID and whose content has no `@nsobid` still
  installs, but the launcher cannot compare it with the game build; the build's
  patcher decides when the game is built.
- A package with no supported part at all (only notes, a manifest, or
  executables) is refused.
- Two different mods that replace the same game files both install; the
  conflicts section of the Mods page reports the shared files rather than
  refusing the second one.
- The GameBanana update check only knows GameBanana packages. A mod installed
  from elsewhere is updated by dropping its newer copy; the same-name rule
  replaces the installed copy in place.

## Evidence

Captured from this build on 9 December 2026, with the real installed mods and a
package assembled outside GameBanana:

| Image | What it shows |
| --- | --- |
| [01-drop-target](screenshots/import/01-drop-target.png) | The Mods page's drop target, naming archives, folders and single patches |
| [02-preview](screenshots/import/02-preview.png) | The review of a dropped `romfs/` + IPS package: `RomFS + code`, the build the patch names, the switched-on mod whose file it replaces, and the editable name |
| [03-installed-romfs](screenshots/import/03-installed-romfs.png) | A RomFS-only mod installed and on, beside a code mod and a combined mod |
| [04-conflict](screenshots/import/04-conflict.png) | Both UNBURGER variants on: the conflict warning and its two switch buttons |
| [05-real-review](screenshots/import/05-real-review.png) | The review of a real third-party archive downloaded from GitHub, not GameBanana: its 521 game files, its IPS for build `DB93…`, and the file it would replace |
| [06-real-installed](screenshots/import/06-real-installed.png) | That archive installed and on, beside the other mods |

The archive in 05 and 06 is the UNBURGER No Honorifics public test release by
`rsc-pl`, downloaded from
`github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger/releases/download/v0.1.0/`
(`FEFW-UNBURGER-No-Honorifics-build-fefw-patch-v1-mod-0.1.0-public-test.zip`,
38,071,888 bytes, SHA-256
`0da5841e525c026739c077fd2da2c9ac9c1e433976548cc88a9517537e46ad4f`, 522
entries). It was installed with no installed copy of that name present, then
removed and the machine's previous copy restored.

The tests behind these rules are in `apps/emblemweave/src/modclass.rs`,
`apps/emblemweave/src/modmanifest.rs` and the `mods::tests` cases named for
import, classification, re-import and conflicts.
