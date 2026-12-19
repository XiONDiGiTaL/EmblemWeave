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
| `nxp.host` | NXP (shared) | Version 1. Host id, name, build identity (the commit this build was made from, the same `NXRT_BUILD_COMMIT` the F1 menu's About page shows; empty in a source tree without git), `NxModApi` version, ABI version and capability bits. Served by this runtime (`src/services/mod_nxp_host.cpp`), so a code mod can name its host rather than infer it. The id and name are build inputs (`NXRT_HOST_ID` / `NXRT_HOST_NAME`): `game-build/fefw/CMakeLists.txt` sets them to the launcher's product, and a plain build of the runtime tree answers `fefw-recomp`, so a build for another host does not misreport itself. An empty id means the build knows no host. Published at the long size with `game_language` set to Trinity's canonical BCP-47 tag for the game's configured language (`[system] language`, resolved by the profile: `en-US`, `ja-JP`, `zh-Hant`, …) and `NXP_CAP_GAME_LANGUAGE` set; the runtime's own settings codes are not BCP-47, so the tag comes from `language_tag()` (`src/services/mod_nxp_host.cpp`). A build whose profile names no language publishes the short size (44) without the member and leaves the bit clear, which the contract allows. |
| `nxp.ui` | NXP (shared) | The portable panel canvas (Trinity's adapter). |
| `nxp.settings`, `nxp.files`, `nxp.frame` | NXP (shared) | The other NXP v1 services (Trinity's adapter). |
| `nxp.notice` | NXP (shared) | Version 1. Host-rendered, thread-safe player notices (`NxpNoticeApi { size, version, post }`). Optional; check the table before use and fall back to logging. EmblemWeave serves it and advertises `NXP_CAP_NOTICE`. |
| `nxp.graphics` | NXP (shared) | Version 1. Read-only graphics capability discovery, presentation state and recent frame timing (`NxpGraphicsApi { size, version, capabilities, info, stats }`). No GPU handle crosses it; `depth_format` is informational and reserved, motion vectors/profiles/GPU metrics are not advertised. EmblemWeave serves it (`src/services/mod_nxp_graphics.cpp`), advertises `NXP_CAP_GRAPHICS`, and the renderer binds its current extent/output through an internal callback. Contract and limits: Trinity `docs/NXP.md` 4.4 and `docs/GRAPHICS_COMPAT.md`. |
| `emblemweave.*` | EmblemWeave | Host-only interfaces and game integrations. |
| `fefw-recomp.*` | fefw-recomp | Host-only interfaces and game integrations. |
| `obeliskchamber.*` | ObeliskChamber | Host-only interfaces, e.g. `obeliskchamber.list` version 1. |

`nxp.nxmod` is the bridge to the legacy table and is registered by EmblemWeave itself. It answers the `api` pointer
the caller was given: the table itself, not a copy. That table keeps its existing `version`-then-`size` order and
its own version field; it is the one bridged table, not a new interface structure. A plugin built on a shared layer
gets hooks, `call_guest`, guest memory and file edits through it on every host that has version 6.

`get_interface(api, "nxp.nxmod", 1) == api` is the expected result. Version 2 of that name does not exist.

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
  target, the kind and both owners in chain order — before either hook can run — and the test asserts that text.
  `hook_conflicts` / `hook_conflict_report` answer the same question for the diagnostics readers (crash report included).
- A clash is reported, not refused. Refusing would break mods that legitimately share a site, and the order above is
  already deterministic; what was missing was that nobody said which mods met at which address.

## Mod shutdown lifecycle

`nxmod_shutdown` is an optional EmblemWeave host extension exported by a mod, not an `NxModApi` member; the table stays
at version 7. Its signature is `void nxmod_shutdown(void)`. When play mode stops (play stop, window close or F1 quit),
the runtime calls it once, on the main thread, for every loaded mod whose `nxmod_early` or `nxmod_init` returned 0, in
reverse load order. A mod joins worker threads there; logging and notices remain safe while it runs. Afterwards the
runtime withdraws the mod's hooks, frame callbacks and panels. Libraries are not unloaded, mods without the export are
unaffected, and a mod that declined or never initialized is skipped.
Tests: `tests/test_mod_api.cpp` (`shutdown_runs_optional_export_once_in_reverse_load_order_and_skips_declined_mods`,
`shutdown_skips_a_mod_that_never_initialized`), using the real fixtures in `tests/mods/test_early_mod.cpp`,
`tests/mods/test_decline_mod.cpp` and `tests/mods/test_mod.cpp`.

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
  `LoadLibraryExW` and called with the table `make_mod_api()` builds for `load_dll_mods`.

Run it with `build\release\Release\nxrt_tests.exe mod_api` (or `nxrt_tests mod_api` in a single-config build).
