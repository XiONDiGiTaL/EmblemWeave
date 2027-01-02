# Code-mod interfaces (NxModApi version 7)

EmblemWeave's code-mod table (`include/nxrt/mod_api.h`) is at version 7. Version 6 appended `get_interface`; version 7
appends `notice` and changes nothing else. Every earlier member keeps its position, type and meaning, so a mod compiled
against version 3, 4 or 6 keeps working without recompilation.

## Host-rendered player notices (version 7)

```c
typedef void (*NxModNoticeFn)(const struct NxModApi* api, int level, const char* text);
```

`notice` is the last member of `NxModApi`, after `get_interface`. A mod checks `api->version >= 7` and
`api->size >= offsetof(NxModApi, notice) + sizeof(api->notice)` before calling it. The shared `nxp.notice` interface
(version 1, `NxpNoticeApi { size, version, post }`) exposes the same service through Trinity's adapter; the adapter
forwards to `NxModApi::notice` on a version 7 host and to a native `nxp.notice` table when the host provides one. On
older hosts `get_interface("nxp.notice", 1)` returns `NULL` and the mod falls back to logging.

Levels follow the log severities and add an optional success style:

| Level | Meaning | Duration |
| --- | --- | --- |
| `0` / `NX_LOG_ERROR` | error | 8 s |
| `1` / `NX_LOG_WARN` | warning | 6 s |
| `2` / `NX_LOG_INFO` | information | 4 s |
| `3` / `NX_LOG_DEBUG` | diagnostic, lowest priority | 3 s |
| `4` / `NXP_NOTICE_SUCCESS` | optional success style | 4 s (same priority as info) |

Guarantees and queue policy (`src/services/mod_notice.cpp`, `include/nxrt/mod_notice.h`):

- **Any thread, safe text lifetime.** `notice` copies and sanitises the UTF-8 text before it returns. The caller may
  reuse or free the buffer immediately; the host never retains mod pointers. A `NULL` text is ignored.
- **Host-owned rendering.** The runtime only queues notices. `Overlay::draw` on the presenting thread polls the queue
  and draws a top-right card with severity label/colour, wrapped lines and short enter/exit animation. Workers never
  draw, and no mod hooks Vulkan. Notices are captured by host screenshots and pause expiry while the F1 menu or
  keyboard capture is open so they are readable. The card has no input handling and does not change the F1 menu or
  game UI.
- **Single active notice.** One notice is shown at a time. Errors pre-empt lower-priority active notices and the
  active notice is requeued with its remaining time; otherwise later notices wait in priority order. Identical text
  and level coalesce without extending the lifetime. Success uses the info priority; debug is lowest.
- **Limits.** Text is capped at 512 bytes and 4 lines, with overlong input truncated at a UTF-8 boundary. At most 32
  notices are pending and 8 per owner; excess submissions are dropped. A mod cannot flood the screen or freeze it.
- **Shutdown and unload.** The queue is heap-resident with an `atexit` shutdown; withdrawing a mod releases its
  pending notices. A submission racing shutdown is safe and may be discarded. The queue lock is never held while
  host drawing runs.
- **No deadlock with the frame loop.** `notice` only takes the short queue mutex; polling and drawing happen on the
  render thread with no mod callbacks executed.

```c
// Log detailed diagnostics; show the player only the outcome.
log(api, NX_LOG_DEBUG, "cache scan: 42 entries");
if (api->version >= 7 && api->size >= offsetof(NxModApi, notice) + sizeof(api->notice))
    api->notice(api, NX_LOG_INFO, "Background check finished.");
else
    log(api, NX_LOG_INFO, "Background check finished.");
```

Tests: `nxrt_tests mod_notice` (queue policy, levels, coalescing, priority, flood caps, owner release, shutdown),
`nxrt_tests mod_api` with `tests/mods/test_notice_mod.cpp` (real v7 fixture, worker thread, `nxp.notice` bridge),
`nxrt_gfx_tests gfx_overlay` (`mod_notice_renders_in_the_presented_frame`, pixel diff in the presented frame), and
Trinity's `notice_demo_host_test` / `notice_demo_fallback_host_test` / `nxmod_adapter_api7`. Live gameplay rendering in
an actual game window was not available on the audit machine; display-mode behaviour is inherited from the same
overlay path that draws the F1 menu and is not separately claimed for exclusive fullscreen.

```c
typedef const void* (*NxModGetInterfaceFn)(const struct NxModApi* api, const char* name, uint32_t version);
```

`get_interface` is at the end of `NxModApi`, after `panel_visible`. A mod checks `api->version >= 6` and
`api->size >= offsetof(NxModApi, get_interface) + sizeof(api->get_interface)` before reading it, as for every
versioned member.

## Lookup rules

- **Name**: ASCII, case-sensitive, canonical `<owner>.<local-name>` with at least two dot-separated segments.
  Segments use `[a-z0-9-]` and start with a letter or digit. Upper-case, empty segments, a leading or trailing dot,
  and names over 127 bytes are invalid.
- **Version**: the caller passes the interface version it was written for. `0` asks for any compatible version.
  An interface table is append-only, so a table at version N also answers a request for an older version. A request
  for a version newer than the table the host provides returns `NULL`.
- **Existence probe**: `get_interface(api, name, 0) != NULL`. There is no separate `has()` member.
- **Invalid, unknown and incompatible names all return `NULL`**; a mod must not treat a miss as fatal.
- **Tables start with `uint32_t size` and `uint32_t version`** and grow only at the end. Check both before reading a
  member added after the version the caller was written for.
- **Thread and phase**: the lookup may be called from `nxmod_early`, `nxmod_init`, a hook or a frame callback, on any
  thread. A returned table stays valid for the run.

## Names and ownership

A name belongs to the project that defines it. A host answers for its own prefix and for the shared names it
implements; it does not synthesize another host's names.

| Name | Owner | Meaning |
| --- | --- | --- |
| `nxp.nxmod` | NXP (shared) | Version 1. The host's own `NxModApi` table. |
| `nxp.host` | NXP (shared) | Version 1. Host id, name, build identity (the commit this build was made from, the same `NXRT_BUILD_COMMIT` the F1 menu's About page shows; empty in a source tree without git), `NxModApi` version, ABI version and capability bits. Served by this runtime (`src/services/mod_nxp_host.cpp`), so a code mod can name its host rather than infer it. The id and name are build inputs (`NXRT_HOST_ID` / `NXRT_HOST_NAME`): `game-build/weavecore/CMakeLists.txt` sets them to the launcher's product, and a plain build of the runtime tree answers `weavecore`, so a build for another host does not misreport itself. An empty id means the build knows no host. Published at the long size with `game_language` set to Trinity's canonical BCP-47 tag for the game's configured language (`[system] language`, resolved by the profile: `en-US`, `ja-JP`, `zh-Hant`, …) and `NXP_CAP_GAME_LANGUAGE` set; the runtime's own settings codes are not BCP-47, so the tag comes from `language_tag()` (`src/services/mod_nxp_host.cpp`). A build whose profile names no language publishes the short size (44) without the member and leaves the bit clear, which the contract allows. |
| `nxp.ui` | NXP (shared) | The portable panel canvas (Trinity's adapter). |
| `nxp.settings`, `nxp.files`, `nxp.frame` | NXP (shared) | The other NXP v1 services (Trinity's adapter). |
| `nxp.notice` | NXP (shared) | Version 1. Host-rendered, thread-safe player notices (`NxpNoticeApi { size, version, post }`). Optional; check the table before use and fall back to logging. EmblemWeave serves it and advertises `NXP_CAP_NOTICE`. |
| `nxp.graphics` | NXP (shared) | Version 1. Read-only graphics capability discovery, presentation state and recent frame timing (`NxpGraphicsApi { size, version, capabilities, info, stats }`). No GPU handle crosses it; `depth_format` is informational and reserved, motion vectors/profiles/GPU metrics are not advertised. EmblemWeave serves it (`src/services/mod_nxp_graphics.cpp`), advertises `NXP_CAP_GRAPHICS`, and the renderer binds its current extent/output through an internal callback. Contract and limits: Trinity `docs/NXP.md` 4.4 and `docs/GRAPHICS_COMPAT.md`. |
| `emblemweave.events` | EmblemWeave | Version 1. Owner-bound event types, subscriptions, filters, priority ordering, cancellation and reentrant dispatch (`EmblemWeaveEvents`). |
| `emblemweave.mods` | EmblemWeave | Version 1. Mod identity, discovery, required/optional dependencies, version minimums and dependency-ordered startup (`EmblemWeaveMods`). |
| `emblemweave.services` | EmblemWeave | Version 1. Inter-mod services: publish, withdraw, acquire, stale-safe handles and service events (`EmblemWeaveServices`). |
| `emblemweave.storage` | EmblemWeave | Version 1. Per-mod persistent key/value records: checksums, schema versions, atomic writes and last-known-good backup (`EmblemWeaveStorage`). |
| `fefw-recomp.*` | legacy alias | Host-only interfaces and game integrations. Retained for existing mods; new interfaces use `emblemweave.*`. |
| `obeliskchamber.*` | ObeliskChamber | Host-only interfaces, e.g. `obeliskchamber.list` version 1. |

`nxp.nxmod` is the bridge to the legacy table and is registered by EmblemWeave itself. It answers the `api` pointer
the caller was given: the table itself, not a copy. That table keeps its existing `version`-then-`size` order and
its own version field; it is the one bridged table, not a new interface structure. A plugin built on a shared layer
gets hooks, `call_guest`, guest memory and file edits through it on every host that has version 6.

`get_interface(api, "nxp.nxmod", 1) == api` is the expected result. Version 2 of that name does not exist.

`NxModApi.game_id` keeps the published value `fefw` because existing code mods compare it with that literal
(`docs/MOD_COMPATIBILITY.md`). Internal game identity is `fortunesweave`; `nxp.host` reports the product id and name
(`emblemweave` / `EmblemWeave` in EmblemWeave builds, `weavecore` / `WeaveCore` in a plain runtime build). The
`fefw-recomp.*` interface prefix is a legacy compatibility alias for existing mods; new interfaces use `emblemweave.*`.

## Registration

Registration lives in `include/nxrt/mod_interfaces.h` and `src/services/mod_interfaces.cpp`.

```cpp
nxrt::nxmod::InterfaceRegistry& r = nxrt::nxmod::interfaces();
r.add("emblemweave.ui.panel", 1, &panel_table);          // a fixed table
r.add_resolver("nxp.nxmod", 1, resolve_native_api);     // a table that depends on the caller
```

Rules enforced by the registry:

- the name must be canonical (see above) and the version must be at least 1;
- the table (or resolver) must not be null;
- a name is registered once. A second registration is refused, including the same table at another version:
  replacing a live table would give two mods different answers for one name. A duplicate is a host bug, not a
  negotiation;
- a resolver receives the `NxModApi` passed to `get_interface`; the registry lock is not held while it runs, and its
  result must stay valid for the run.

A host adds its interfaces before it loads mods. `nxp.nxmod` version 1 is registered on first use.

## Two mods at one hook site

Hooks at one address form a chain in registration order, and EmblemWeave makes that order deterministic: mods load in
folder-name order (case-insensitive, `installed_mods()`), the DLLs inside one mod folder load in name order, and a mod
registers its hooks in its own `nxmod_init`. The same mod therefore runs first on every start.

- `hook_inline`: every hook runs, in that order.
- `hook_mid` / `hook_entry`: the first hook that returns nonzero ends the chain, so the earliest-loaded mod owns the
decision; a later mod's hook runs only when the earlier one passes.
- Detection: when a mod registers at a site another mod already took, `api_hook_*` reads `nxrt::hook_owners_at`
  (`include/nxrt/hooks.h`) just before the hook goes in, then reports only if the registration returned an id. A
  registration that failed (a null function) never runs and is not a clash, and a site only that same mod already
  hooked is its own chain, not a clash between mods. The wording comes from `modapi::mod_hook_clash_text`
  (`include/nxrt/services_api.h`), a pure function, so the host logs a warning and adds a start-up notice naming the
  target, the kind and both owners in chain order (before either hook can run), and the test asserts that text.
  `hook_conflicts` / `hook_conflict_report` answer the same question for the diagnostics readers (crash report included).
- A clash is reported, not refused. Refusing would break mods that legitimately share a site, and the order above is
  already deterministic; what was missing was that nobody said which mods met at which address.

## Mod activation: code and RomFS overlay

A mod folder can hold `romfs/` data, a code mod (`exefs/*.dll` on Windows; `exefs/*.so` or `lib/*.so` on Linux), or both.
The code mods load when play mode starts (`load_dll_mods`), before the RomFS image is first opened (`fs.cpp`).

### Compatibility enforcement policy

Manifest compatibility is enforced before any code library is loaded. `mod_info::evaluate_all_manifests()` is the
single evaluator; the loader, the F1 Mods page, the runtime report and `runtime_status()` all use its result.

Loading order in `load_dll_mods()`:

1. Discover candidate mods (`all_mods()`: every installed folder, enabled or not, sorted deterministically).
2. Read manifests (`installed_manifest()`, strict JSON; malformed JSON is `invalid`, never silently absent).
3. Evaluate every mod with `evaluate_all_manifests()` (including duplicate ids, dependencies, conflicts, cycles and
   transitive rejection).
4. Apply the deterministic conflict policy and resolve the eligible set: `errors.empty()`. A folder with no manifest
   is a **legacy mod** under the explicit legacy policy: it is eligible, with the non-blocking warning
   `legacy mod: no manifest; loads without manifest checks (compatibility not verified)`. Absent information is
   never reported as verified compatibility.
5. Load libraries only for eligible mods (`load_one()` / `LoadLibrary`/`dlopen`); a rejected folder is recorded with
   its blocking findings and skipped before any library scan or load.
6. Code-declared `emblemweave.mods` requirements are resolved after `nxmod_early` (they are only known once the
   library runs); failures there decline the mod and `withdraw()` removes its partial registrations.
7. Eligible mods initialize at the first frame boundary (`nxmod_init`, providers before dependents), and the runtime
   records actual status (`waiting`, `initialized`, `operational`, `declined`, `declined-at-load`, `failed`).

Finding classification (`FindingKind` in `include/nxrt/mod_info.h`):

| Kind | Effect |
| --- | --- |
| `InvalidManifest` (fatal error: malformed/unreadable manifest) | Blocks; the library is not loaded. Malformed manifests cannot bypass validation. |
| `UnsupportedApi` (`supported_api_versions` rejects NxModApi or NXP) | Blocks (incompatible requirement). NxModApi 3–7 support and token rules are unchanged. |
| `IncompatibleRuntime`, `MissingCapability`, `IncompatibleGameBuild` | Blocks (incompatible requirement). |
| `MissingDependency` (missing or ambiguous required dependency) | Blocks. |
| `RejectedDependency` | Blocks transitively: a mod whose required provider is rejected is rejected with `dependency rejected: <token> (<provider>: <reason>)`. |
| `DependencyCycle` | Blocks every member of a dependency cycle (including a self-dependency): `dependency cycle among enabled mods: A, B` or `dependency cycle: A -> A`. |
| `DuplicateId` | Blocks every enabled mod that shares the same manifest id: `duplicate mod identifier among enabled mods: <id>`. |
| `ActiveConflict` | Deterministic conflict policy: **both** enabled mods are rejected, whether one side or both declare the conflict. Own declared tokens are listed first in manifest order, then the other side's id/folder name; a self-conflict is rejected too. |
| `OptionalCapability` | Warning only: `optional capability not provided: <name> (the mod may load with reduced function)`; the mod stays eligible. |
| `UnverifiedGameBuild` | Warning only: unknown game build, only an exefs fingerprint, or an authoritative build ID this game module does not list (unknown version) never passes a game version requirement; the requirement text is kept (`game version requirement not checked by the runtime...`). A requirement naming a different build ID still blocks. |
| `ManifestWarning` (wrong-typed field ignored, other notes) | Warning only. |
| `LegacyNoManifest` | Warning only under the explicit legacy policy; the mod stays eligible. |
| `Info` | Informational, never blocks. |

Rejected mods leave no partial state: no library is loaded, no `nxmod_early`/`nxmod_init` runs, no hooks, panels,
edits or callbacks are registered, and `code_mod_inactive()` reports every rejected folder (code mod or data-only) as
inactive so its RomFS overlay is left out as well. The rejection reason is in the log (`<folder>: rejected by compatibility check (<reasons>); its code
library is not loaded`, or `; its RomFS overlay is left out` for a data-only mod), in the report row
(`status: "rejected"`, `state: "rejected"`, `rejected: true`, `compatibility_errors`, `dll: ""` for every rejected
enabled mod) and on the F1 Mods page (`rejected: <reason>`). `discovered[]` entries carry `validated`,
`eligible` and `rejected` flags. Game build identity (see below) is evaluated as part of the same policy.

- A code mod that loads keeps its folder's `romfs/` overlay.
- A code mod that fails to load (for example `G0.dll` of Firebird's Weave importing `weavecore.dll`, Windows error 126, on a
  build without that DLL), is rejected by compatibility enforcement, or declines at load (`nxmod_early` returned nonzero,
  a requirement or identity clash) leaves the mod inactive. Its folder's `romfs/` overlay is left out as well, with the
  log line `mod '<name>': RomFS left out: its code mod is not active (<reason>)`: the game must not run with the mod's
  data files and none of its hooks (issue #151).
- A data-only mod (no code mod) keeps its overlay when its manifest evaluation is eligible (including the legacy
  no-manifest policy); a rejected data-only mod leaves its overlay out like a rejected code mod.
- `modapi::code_mod_inactive(name, &why)` (`include/nxrt/services_api.h`) answers this for `fs.cpp`.

Tests: `nxrt_tests svc_fs_romfs` (`romfs_overlay_of_an_inactive_code_mod_is_left_out`, Windows) builds an image with a
broken DLL mod, a declined fixture (`tests/mods/test_decline_mod.cpp`), a data-only mod and a loaded fixture; the first
two overlays stay out and the other two apply. `nxrt_tests mod_api`
(`code_mod_inactive_names_failed_and_declined_folders_only`, Windows and Linux) checks the answer for a failed, a
declined, a loaded and a data-only folder.

### Activation states

The launcher and the runtime keep the stages apart instead of treating "enabled" as "working":

| Stage | Decided by | Visible as |
| --- | --- | --- |
| discovered | a folder under `[fs] mods`, enabled or not | launcher `mods::list()`; report `discovered[]` (`folder`, `enabled`, `has_romfs`, `has_code`, `validated`, `eligible`, `rejected`) |
| validated | manifest read and parsed without fatal error, or the explicit legacy no-manifest policy applies | report `discovered[].validated`; F1 `Enforcement:` detail (`validated; eligible`, `legacy; eligible (no manifest checks)`, or `manifest invalid; rejected`) |
| eligible / rejected | `evaluate_all_manifests()` result for an enabled folder: no blocking finding = eligible; any blocking finding = rejected (not applied: code library not loaded, RomFS overlay left out) | report `discovered[].eligible` / `rejected`; rejected row (`dll: ""`) `status: "rejected"`, `state: "rejected"`, `rejected: true`; F1 compatibility line `rejected: <reason>` |
| enabled | folder name does not start with `-` or `_`; a switch applies at the next start | launcher `Mods` row toggle; report `discovered[].enabled`; a disabled folder is never opened |
| loaded | the eligible code library opened and `nxmod_init` was found (a data-only mod keeps its RomFS overlay) | report row `status` `waiting`/`started`/`declined-at-load`/`failed`, `state` `waiting` or later; arrival in `mods[]` |
| initialized | `nxmod_early` did not decline, requirements and identities resolved, `nxmod_init` returned 0 | report `status: "started"`, `state: "initialized"` or `"operational"` |
| operational | initialized with a live effect the runtime can see: a hook registration at a site this build has, a panel, a file edit or a frame callback | report `state: "operational"`; `hooks_missing` counts registrations with no site and they are not live |
| disabled | folder name starts with `-` or `_` | `discovered[].enabled: false`; never loaded; F1 `disabled for the next start` |

- `status` keeps its old values (`started`, `waiting`, `declined`, `declined-at-load`, `failed`) for older readers and adds
  `rejected` for a mod rejected before loading. `state` adds the split between `initialized` and `operational`, and is
  set to the status for the other stages (`rejected` included). Rejected rows are emitted in the report before loaded
  rows; their `dll` is empty and their load/init fields are null.
- A mod declined at the first frame boundary because a required provider did not start is `declined` (its `nxmod_init`
  never ran), distinct from `declined-at-load` (stopped during load by `nxmod_early`, an identity clash or dependency
  resolution). `declined_reason` names the cause, for example `requires fixture.absent >= 1 (not available)`,
  `requires fixture.broken >= 1 (provider did not start: nxmod_init returned 9)`,
  `requires fixture.chain >= 1 (provider unavailable: requires fixture.absent >= 1 (not available))`,
  `duplicate mod id '<id>'`, `dependency cycle`, `nxmod_early returned <n>` or `nxmod_init returned <n>`. A negative
  `nxmod_init` return (or an `nxmod_early` return before init) is still `declined`/`declined-at-load`, never `waiting`.
  `hooks_missing` counts hook registrations that got an id but whose site this build lacks; a failed registration is not
  counted, and `live = max(0, hooks - hooks_missing)` is clamped.
- The launcher builds its row line from both: `discovered; enabled; last run: loaded → initialized → operational` (or
  where it stopped and why). `discovered` and `enabled` are the launcher's state now; the stages after `last run:`
  come from the report for the same folder. Reports without `state`/`discovered` still read, with `started` and a live
  hook or panel counting as operational.
- Load failures name the cause. On Windows `load_one` records the Win32 code, its system message and, for error 126 or
  127, reads the DLL's PE import table (modules mapped with `DONT_RESOLVE_DLL_REFERENCES`) to name the missing imported
  DLL or symbol: `Windows error 126 (The specified module could not be found): missing imported DLL weavecore.dll`. On
  Linux `dlerror()` names the undefined symbol. `windows_load_failure_text_for_tests` exposes the text for
  `mods_report.windows_load_failure_names_the_missing_dll_or_symbol`.

## RomFS overlay collision reporting

`fs_romfs.cpp` lays overlays in `installed_mods()` order. `installed_mods()` and `all_mods()` sort folder names
case-insensitively with a byte-order tie-break, so layer order does not depend on file-system listing order; the
launcher's `mods::list()` uses the same order for its shared-file conflict list (`mods::conflicts`).

- When a later layer replaces a file that belongs to an earlier installed mod, the build logs `mod '<later>' shadows
  <N> file(s) from installed mod '<earlier>' (first: <path>); the later mod wins` (or the package-overlay variant).
  `(first: <path>)` is the lexicographically smallest shadowed path in byte order, whatever order the tree was walked in.
- Two entries in one overlay folder that differ only by ASCII case (possible on a case-sensitive file system) are merged
  in byte order; a warning names the layer, folder, entries and winning name.
- One summary line follows the warnings: `RomFS overlay collisions: <N> file(s) from earlier installed mods replaced by
  a later layer; ...`, with the letter-case count when there is one. `Stats::shadowed_mod_files` carries the cross-layer
  count. `nxrt_tests svc_fs_romfs` covers the wording, the stable `first` path across repeated builds and the case-clash
  warning (the last is skipped on Windows, whose folders cannot hold both names).

## Mod shutdown lifecycle

`nxmod_shutdown` is an optional EmblemWeave host extension exported by a mod, not an `NxModApi` member; the table stays
at version 7. Its signature is `void nxmod_shutdown(void)`. When play mode stops (play stop, window close or F1 quit),
the runtime calls it once, on the main thread, for every loaded mod whose `nxmod_early` or `nxmod_init` returned 0, in
reverse initialization order (dependents stop before providers). A mod joins worker threads there; logging and notices
remain safe while it runs. A C++ exception from `nxmod_shutdown` is caught, logged and counted, and cleanup of the
remaining mods continues. Afterwards the runtime withdraws the mod's hooks, frame callbacks, file editors, functions,
panels and event/service registrations. Libraries are not unloaded, mods without the export are unaffected, and a mod
that declined or never initialized is skipped. This is a process-stop cleanup, not live unloading: there is no F1
control to unload a running mod, and a mod's switch in the launcher or F1 takes effect at the next launch.

After shutdown starts, new `on_frame`, `add_panel`, `edit_file`, `hook_inline`, `hook_mid`, `hook_entry` and
`make_function` registrations from stale mod code are refused (they return 0 or are ignored) and logged, so late
callbacks cannot enter a runtime that is stopping or stopped.
Tests: `tests/test_mod_api.cpp` (`shutdown_runs_optional_export_once_in_reverse_load_order_and_skips_declined_mods`,
`shutdown_skips_a_mod_that_never_initialized`, `runtime_callback_exceptions_are_isolated_counted_and_disabled`), using
the real fixtures in `tests/mods/test_early_mod.cpp`, `tests/mods/test_decline_mod.cpp`, `tests/mods/test_mod.cpp` and
`tests/mods/test_exception_mod.cpp`.

## Runtime reporting and fault isolation

`mods` has two related readers: `mods_report_json()` / `runtime_status(folder)` in `include/nxrt/services_api.h` and
`mod_panels.h` read the live runtime state, while `installed_manifest()` in `include/nxrt/mod_info.h` reads installed
manifest identity fields for F1 without loading code.

- **Report fields.** The report meta adds `game_build` (`nso:<40 upper hex>` for the authoritative ExeFS main NSO
  build ID, `exefs-fnv1a64:<16 hex>` for the labeled fallback fingerprint, or empty when unknown), `game_version` (the
  listed game version for a known build, empty otherwise) and `game_build_source` (`nso-header`, `exefs-fingerprint` or
  empty). Each code-mod row keeps its existing fields and can add `id`, `version`, `order` (1-based position among
  loaded libraries in loader order; absent for libraries that failed or were rejected before loading), `rejected: true`,
  `callback_errors` (always present, an integer), `manifest_error`, `compatibility_errors` (blocking findings and load
  errors) and `compatibility_warnings` (optional capability notes, unverified requirements, legacy policy notes and
  caught callback errors). Each `discovered[]` entry adds `validated`, `eligible` and `rejected` and can add `id`,
  `version`, `manifest_error`, `compatibility_errors` and `compatibility_warnings`. `id`, `version` and `title` come
  from `emblemweave.json`, then a valid `plugin.json` fallback; empty arrays/fields stay omitted for old readers except
  the fixed booleans. The loader, the report and the F1 Mods page get their findings from
  `mod_info::evaluate_all_manifests()`, so eligibility, dependency, conflict, cycle, transitive rejection and
  duplicate-identifier findings cannot disagree.
- **Report write coalescing.** `write_mods_report()` writes the full report at load, at start, at shutdown and when a
  panel is added after start. Repeated callback/hook exceptions mark the report dirty and coalesce writes to at most
  one every 250 ms (`request_report_update()`), flushed by the frame boundary when due, forced by
  `mods_report_path()` and at shutdown, so counts stay fresh without rewriting the report for every failure.
- **Manifest validation.** `installed_manifest(folder)` parses `emblemweave.json` (or `plugin.json` when no unified
  manifest exists) with a strict top-level JSON reader. Malformed JSON, an unterminated object or trailing data sets
  `invalid` and an error such as `emblemweave.json: expected a string at byte 12`; readable fallback fields in
  `plugin.json` are still returned, but `invalid` stays true. A known field with the wrong type is skipped with a
  warning (`manifest warning: ...`), not treated as a valid value; F1 shows that warning line (orange) instead of
  green `compatible`. `api_versions_accept(tokens, ns, version, &stated)` accepts `ns:N` and `ns:min-max` for a
  namespace; a malformed token for that namespace (including a bare `nxmod`) is false, and a namespace named by no
  token leaves `stated` false and is not constrained. `manifest_compat(mf, 7, &game_identity)` checks
  `supported_api_versions` for `nxmod` (against the runtime's NxModApi version 7) and `nxp` (against NXP 1),
  `required_runtime` against the host runtime id (accepting `emblemweave` as this project's product id), and
  `required_capabilities` against the interfaces this runtime always serves (`nxp.nxmod`, `nxp.host`, `nxp.input`,
  `nxp.render`, `nxp.notice`, `nxp.graphics`). `optional_capabilities` not served produce a non-blocking warning. A
  stated non-wildcard `supported_game_version` is checked against a known **authoritative** game build (NSO build ID or
  listed version); a mismatch is blocking `IncompatibleGameBuild`, while an unknown build or a fallback fingerprint
  produces the warning `game version requirement not checked by the runtime...` and never a false pass. The legacy
  `plugin.json` fallback and malformed-field warnings behave as before.
- **Game build identity.** `game_identity::current()` (`include/nxrt/game_identity.h`) reads the `[fs] exefs` main
  executable's first bytes (or `[fs] main`) without modifying any game file and parses the authoritative 20-byte NSO
  build ID at header offset `0x40:0x54` (`NSO0` magic) into `nso:<40 upper hex>`. The Fortune's Weave game data module lists known
  build IDs (`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77` = game version `131072`); an unlisted build is still a known
  authoritative build ID but has no version and is not supported. If `main` is not an NSO binary, a clearly labeled
  deterministic fingerprint `exefs-fnv1a64:<16 hex>` over the sorted ExeFS files (path, size, bytes) is used; its cache
  file (launcher data folder, `game-identity-cache.txt`, or `NXRT_GAME_IDENTITY_CACHE`) is reused only when the exefs
  path, file list, sizes and modification times all match. With no exefs main the identity is unknown (empty), which
  never proves compatibility. The identity is logged at load, stored in report meta, shown on the F1 Mods page
  (`Game build: ...`), published to `cpu::set_game_build`, feeds manifest game-version checks and fills
  `current_support().game_build`.
- **F1 Mods page.** The page shows the game build line (`Game build: <identity>`), counts of validated, eligible and
  rejected folders, and for each mod its title, identifier, version and a compatibility line. With no problem it shows
  `compatible`; a legacy no-manifest mod shows the orange `legacy mod: no manifest; loads without manifest checks ...`
  warning; a blocked enabled mod shows red `rejected: <first blocking reason>` followed by `(+N)`. Details show
  `Enforcement: validated; eligible` / `legacy; eligible (no manifest checks)` / `manifest invalid; rejected` /
  `rejected by compatibility check` / `disabled`, every `Blocking finding:` and `Compatibility note:`, dependency
  status (`all enabled`, `missing: ...`, `rejected: ...`), the game build check note and live runtime status from
  `runtime_status()`: rejected/waiting/declined/failed/started state and reason, load order, hook/panel/edit/frame
  counts and caught callback errors. Eligible data-only mods say `data-only; applies at start`; rejected data-only mods
  show the label `RomFS overlay left out` with the state `rejected`; disabled mods say `disabled for the next start`. The page caches manifests until `Reload` is pressed; `runtime_status()` reflects the
  live loader state.
- **Exception isolation.** C++ exceptions are caught and counted around `nxmod_early`, `nxmod_init`, `nxmod_shutdown`,
  inline/midhook/entry hook callbacks, frame callbacks, file-edit callbacks, mod functions, panel draw callbacks and
  `emblemweave.events` handler/filter calls. A throwing `nxmod_early` or `nxmod_init` path withdraws that mod's
  partial hooks, panels, edits, callbacks and functions before the next mod starts; a throwing `nxmod_init` is a
  failed mod, not a partially active one. Each caught callback, hook or event failure increments the mod's
  `callback_errors` and writes a diagnostic event. A frame callback, file editor, mod function, panel, event
  listener or hook is disabled/removed after 3 caught exceptions; other listeners, hooks at the same site and mods
  keep running. A midhook or entryhook that throws is treated as not handled so the next hook or lifted function
  continues. The report's `hooks`, `panels`, `edits` and `frames` count only live registrations, and a removed hook is
  subtracted from its mod's live count.
- **Isolation boundary.** This is C++ exception isolation inside one process, not a sandbox: a mod runs with the
  game's rights. Access violations, stack overflows, `std::terminate`, direct memory corruption, a hang or corrupting
  guest state are not recoverable here; those can still crash or destabilize the whole process. Hook and callback
  wrappers catch C++ exceptions but cannot catch hardware faults or signals.

## EmblemWeave extension interfaces (NxModApi 7)

`include/nxrt/mod_emblemweave.h` defines four EmblemWeave-owned interfaces served through the existing
`NxModApi::get_interface`. The `NxModApi` table stays at version 7 with the same layout. A mod written for NxModApi 6
or 7 can ask for them; one built for version 3 or 4 keeps working unchanged and does not see them.

Every table is **owner-bound**: `get_interface` returns the copy embedded in the calling mod's host record, and every
method takes the table as its first argument (`self`). Passing `NULL`, another mod's table, or a table after the owner
shut down fails safely and never touches another mod's state. Returned tables stay valid for the run (service tables
are the exception: call `table()` for each use). Output structures and event views carry `size` and `version` and are
accepted only when the caller sets both. Limits: mod ids, storage keys and service/event local names are 1 to 63 bytes
of `[a-z0-9][a-z0-9._-]`; canonical names and interface names are at most 127 bytes; mods may declare at most 16
requirements.

**Threading and callbacks.** Calls may come from any thread unless stated otherwise, but event dispatch is synchronous
on the calling thread and must not be assumed to run on the game thread. The host does not hold an internal lock while
it calls a mod handler or filter. A handler may subscribe, unsubscribe, emit another event or withdraw its own service;
new listeners run on the next dispatch, and a listener removed during dispatch is skipped if it has not run. C++
exceptions escaping a handler or filter are caught as failure isolation and dispatch continues. A mod must still not
let exceptions cross the C ABI. Withdrawal does not wait for callbacks already running on another thread, so a mod
must not free a callback's user data while that callback can still execute. Service tables must stay valid for the
whole run (for example static data), because `table()` can return a pointer just before another thread withdraws the
service; withdrawal stops new `table()` calls but does not quiesce callers already using the pointer.

### `emblemweave.events` version 1

- Host types: `emblemweave.game.ready` (id 1, `EmblemWeaveGameEvent` with the started mod count), emitted once after
every runnable mod finished `nxmod_init`; `emblemweave.game.shutdown` (id 2), emitted before `nxmod_shutdown` when
play mode stops; `emblemweave.service.published` (id 3) and `emblemweave.service.withdrawn` (id 4) (`EmblemWeaveServiceEvent`).
- Custom types start at id `0x10000`. `register_type` takes a canonical name and may set
  `EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE`. Only the owning mod may `emit` a custom type; host types are subscribe-only.
- `subscribe` takes a priority (higher runs first), an optional filter and a handler. Listeners run by priority then
  registration order. A filter returning 0 skips its handler. For a cancellable event, setting `cancelled = 1` stops
  later listeners and makes `emit` return 0. Sequence numbers strictly increase per accepted emit.
- Subscriptions and custom types belong to the registering mod and are removed when it withdraws. A listener may read
  the payload only during dispatch; it must copy data it keeps. The handler receives a mutable view only so it can set
  `cancelled` with `EMBLEMWEAVE_EVENT_FLAG_CANCELLABLE`; filters receive a const view. `type_info` and `listener_count`
  inspect the registry.

### `emblemweave.mods` version 1

- `declare` sets this library's stable id and version, normally in `nxmod_early`. Without it, the id comes from the
  mod-folder leaf name, `declared_version` is 0 and `EMBLEMWEAVE_MOD_FLAG_DECLARED` is clear. Undeclared libraries
  never fail for sharing a folder-leaf id (legacy mods with several libraries in one folder keep running); a
  requirement for such an ambiguous id is not satisfied.
- `require` adds a provider id, a minimum version (0 accepts any) and optional `EMBLEMWEAVE_DEP_OPTIONAL`. After all
  early phases the host resolves requirements: a missing or too-old required provider declines only the affected mods
  with a reason; optional misses set `EMBLEMWEAVE_MOD_FLAG_OPTIONAL_MISSING`. Runnable mods start in dependency order
  (provider first, load order breaks ties); a cycle declines every mod in the cycle. Duplicate declared ids set
  `EMBLEMWEAVE_MOD_FLAG_IDENTITY_CONFLICT` and decline the clashing declared mods. Before each `nxmod_init`, the host
  checks again that every required provider actually started; a provider whose `nxmod_init` returned nonzero also
  declines its dependents with a reason and they never run `nxmod_init`.
- `count`, `info` and `find` report every loaded library, its state, versions, flags and decline reason. The Mods report
  JSON gains an optional `declined_reason` field for declined rows.
- `nxmod_shutdown` now runs in reverse initialization order, so dependents stop before providers. `game.shutdown` is
  emitted first, while all runnable mods still own their interfaces.

### `emblemweave.services` version 1

- `publish` registers a mod-owned table whose first two fields are `uint32_t size, version`, with version at least 1
  and size at least 8. Names are global and canonical; a live duplicate is refused. Publishing and withdrawal emit the
  two host service events. A service is withdrawn automatically when its owner shuts down or declines. The table must
  stay immutable and readable for the whole run (libraries are not unloaded).
- `acquire(name, version)` returns an owner-bound handle; `version` 0 accepts any version and older requests accept
  newer append-only tables, while a request newer than the table returns 0. `table(handle)` returns the current table
  or `NULL` after release, withdrawal or provider shutdown, so callers must not cache the pointer. Withdrawal stops
  new lookups but is not a barrier for a pointer already returned on another thread; coordinate table memory
  lifetime accordingly. `release` frees a handle; all handles are released at shutdown. `count`, `info` and advisory
  `available` inspect active services.

### `emblemweave.storage` version 1

- Data lives under `<mod folder>/.emblemweave-storage/` as `k_<key>.dat`, separate from game saves and from other mods.
- Records use an `EWST` binary envelope with format flags, schema version, payload length and a CRC32 header check; the
  payload limit is 16 MiB. Writes go to a temporary file, flush, then replace the main file atomically and keep the
  previous valid record in `k_<key>.bak`. `read` reports corrupt or missing records without returning bad bytes;
  `recover` restores a valid backup when main is missing or corrupt. `info`, `exists` and `remove` inspect or delete a
  key. Schema migration is caller-driven: read the old `schema_version`, transform the data, then write the new one.

### Working example

`tests/mods/test_emblemweave_mod.cpp` is a real compiled mod fixture exercised by the loader test. It declares
requirements in `nxmod_early`, resolves the other mod through `emblemweave.mods`, publishes and acquires a versioned
service, uses per-mod storage, exchanges a custom event with a filter and subscribes to the host ready/shutdown events.
The essential pattern:

```c
const EmblemWeaveMods* mods = (const EmblemWeaveMods*)api->get_interface(api, EMBLEMWEAVE_MODS_NAME, 1);
const EmblemWeaveEvents* events = (const EmblemWeaveEvents*)api->get_interface(api, EMBLEMWEAVE_EVENTS_NAME, 1);
const EmblemWeaveServices* services = (const EmblemWeaveServices*)api->get_interface(api, EMBLEMWEAVE_SERVICES_NAME, 1);
const EmblemWeaveStorage* storage = (const EmblemWeaveStorage*)api->get_interface(api, EMBLEMWEAVE_STORAGE_NAME, 1);
if (mods && events && services && storage) {
    mods->declare(mods, "example.provider", 2);
    mods->require(mods, "example.consumer", 1, EMBLEMWEAVE_DEP_OPTIONAL);
    const uint64_t h = services->acquire(services, "example.shared", 1);
    const void* table = services->table(services, h);   // check for NULL on every use
    if (storage->write(storage, "settings", 1, bytes, size) == EMBLEMWEAVE_STORAGE_OK) {
        uint32_t schema = 0, out_size = 0;
        storage->read(storage, "settings", &schema, NULL, 0, &out_size);   // metadata query
    }
}
```

Always check `api->version >= 6`, `api->size` for `get_interface`, and each returned table's `size` and `version`
before use; the fixture's `get_table` helper shows the checks.

Tests and benchmarks: `nxrt_tests mod_extensions` covers ABI size/version checks, owner-bound discovery, priority and
filter ordering, cancellation, reentrant dispatch, multithreaded dispatch, dependency order/conflicts/cycles/optional
requirements, undeclared same-id legacy libraries, provider init failure blocking dependents, service versioning and
stale handles, storage schema/CRC/backup/recovery/isolation, the real loader fixture (early declaration,
dependency-ordered startup, provider init failure cascading to a dependent without calling its `nxmod_init`,
ready/shutdown events, storage files and reverse shutdown), and prints timings for event dispatch and service handle
lookup. `nxrt_tests mod_api`, `mods_report` and `mod_notice` remain the regression groups for the existing NxModApi
and notice behavior.

Scope limits: these four interfaces do not add frame/input/menu/scene/save/pause/entity/combat event families, engine
reflection, entity or character data handles, custom UI/settings panels, graphics/audio/input/asset extension points,
JSON serialization, or dependency version ranges and capability negotiation beyond a minimum version. The existing
hook, panel, notice and `edit_file` APIs remain the way to do those things. Trinity can discover and call the four
interfaces through `get_interface` on a host that serves them, but no Trinity repository change is part of this work.

## Version 5 is not part of EmblemWeave's lineage

EmblemWeave goes from 4 to 6. Version 5 was ObeliskChamber's `open_list` variant, which placed `open_list` in the
`add_panel` slot. EmblemWeave never shipped that meaning: its version-4 tail stays `add_panel` / `panel_visible` at
version 6. A mod must not infer `open_list` from `api->version >= 5`; that is exactly the fragile check version 6
replaces. Panels stay on `add_panel` (or `nxp.ui` through Trinity's adapter) and a host-specific list screen is a
named interface such as `obeliskchamber.list`.

## Tests

`tests/test_mod_api.cpp` (group `mod_api`) covers:

- compile-time offsets for every version-3/4 member against the pre-v6 table, `get_interface`, and version 7 `notice`
  as the last member;
- host-rendered notices from a real v7 fixture, a worker thread, levels, queued duplicates and `nxp.notice`
  (`tests/test_mod_notice.cpp`, group `mod_notice`; fixture `tests/mods/test_notice_mod.cpp`);
- the overlay drawing a submitted notice in the presented frame (`tests/gfx/test_gfx_overlay.cpp`);
- registration, lookup, version 0, older/newer requests, unknown and invalid names, duplicates and bad versions;
- the `nxp.nxmod` bridge through the real `get_interface`, including the names this host does not own;
- two code mods at one site (`tests/test_mod_api.cpp`, group `mod_api`): `hook_owners_at` + `mod_hook_clash_text` name the
  target, the kind and both mods in run order before either hook is called, a different kind at the same address is not a
  clash, one mod leaving ends the clash, a failed registration (null function) and a mod hooking one site twice are not
  clashes, and the diagnostics report names the same site and order;
- `nxp.host` through the real `get_interface` (`tests/test_mod_nxp.cpp`, group `nxmod_nxp`): the published size, the host
  id/name matching the build's own `NXRT_HOST_ID` / `NXRT_HOST_NAME`, the build identity, the API and ABI versions, the
  capability bits it sets (including `NXP_CAP_NOTICE`) and the ones it clears, and that a newer version request is refused while 0 answers the same table;
- `tests/mods/test_mod.cpp`, a fixture DLL compiled as a version-3, version-4 and version-6 mod, loaded by
  `LoadLibraryExW` and called with the table `make_mod_api()` builds for `load_dll_mods`;
- the manifest reader, API-range helper and `manifest_compat` runtime/API/capability/game-version checks
  (`tests/test_svc_mod_info.cpp`, group `svc_mod_info`), and deterministic mod fingerprinting (including a same-size
  RomFS byte change) plus exception isolation with a real throwing fixture for init, early, frame, panel, edit,
  inline-hook and shutdown callbacks (`tests/test_mod_api.cpp`, group `mod_api`:
  `mod_fingerprint_tracks_enabled_mods_deterministically`,
  `runtime_callback_exceptions_are_isolated_counted_and_disabled`);
- repeated event-listener exceptions disabled after 3 failures without stopping other listeners
  (`tests/test_mod_emblemweave.cpp`).

Run it with `build\release\Release\nxrt_tests.exe mod_api` (or `nxrt_tests mod_api` in a single-config build).
