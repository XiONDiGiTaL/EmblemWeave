# EmblemWeave and WeaveCore naming standard

EmblemWeave is the product, application, repository and project identity.
WeaveCore is the authoritative recompilation engine integrated into EmblemWeave:
the recompiler, generated game code, runtime, graphics, audio, services, build
system and engine diagnostics. Supporting application components use descriptive
EmblemWeave or WeaveCore names.

This project is independently maintained. EmblemWeave is not a fork of, and does
not depend on, an installed `fefw-recomp` engine. Historical lineage and
attribution are recorded in [UPSTREAM.md](UPSTREAM.md), and the transition from
legacy installations is recorded in [MIGRATION.md](MIGRATION.md).

## Naming hierarchy

| Layer | Identity | Examples |
| --- | --- | --- |
| Product and repository | EmblemWeave | `EmblemWeave`, `emblemweave.ini`, `emblemweave_*`, `[EmblemWeave]`, `[EmblemWeave::Launcher]` |
| Engine and engine subsystems | WeaveCore | `engine/weavecore`, `weavecore.exe`, `weavecore.dll`, `weavecore.log`, `[WeaveCore]`, `[WeaveCore::Renderer]` |
| Game module | fortunesweave | `games/fortunesweave`, `fortunesweave_*`, `nxrt::games::fortunesweave`, `[fortunesweave]`, `NXRT_FORTUNESWEAVE_*` |
| Application subsystems | EmblemWeave / WeaveCore prefix as appropriate | `emblemweave_config`, `emblemweave_logs`, `weavecore_cache`, `weavecore_runtime`, `emblemweave_launcher` |

Capitalization is fixed: `EmblemWeave` and `WeaveCore`. Lowercase identifiers
use `emblemweave`, `weavecore` or `fortunesweave` according to their language and
platform conventions.

## Completed naming transition

The repository-wide transition moved internally owned names to the new identity:
game module paths and symbols, lift project and generated libraries, CMake
targets and build directories, Windows and Linux executables and runtime DLLs,
Android native and Gradle identities, run configuration (`emblemweave.ini`
with `[fortunesweave]`), logs and crash files (`weavecore.log`,
`weavecore_fatal.txt`, `weavecore_crash.txt`, `weavecore_freeze.txt`), shader
cache names, launcher diagnostics and build diagnostics. New code and
documentation must use these names.

## Justified legacy and external identifiers

Legacy names remain only at boundaries where changing them would break existing
users, external software, attribution or licensing:

| Identifier or location | Why it remains |
| --- | --- |
| `engine/fefw-recomp`, `game-build/fefw`, `fefw.exe`, `fefw.ini` detection | Read-only recognition, migration and cleanup of existing installations; WeaveCore is never silently replaced by, or fall back to, the legacy engine. |
| `fefw.ini` and `[fefw]` runtime fallback | An older run folder stays loadable even if it bypasses the launcher; the launcher migrates it to `emblemweave.ini` and keeps the original. |
| `fefw.sites` marker fallback | Older builds wrote the lifted hook-site list under that name; it is read until the current `weavecore.sites` marker exists. |
| `NXRT_FEFW_*` environment variables and `FEFW_LIFT_DIR` | Compatibility aliases for automation and build scripts from existing installations. |
| `[fefw]` snapshot `game_id` | Legacy save-state snapshots remain loadable when the game build matches. |
| `NxModApi.game_id == "fefw"` | Existing published code mods compare this field with that literal; changing it would make them decline. Internal game identity is `fortunesweave`. |
| `fefw-recomp.*` and `fefw-recomp.sites` interface names | External mod interface compatibility; new interfaces use `emblemweave.*`. |
| `fefw_rt.dll` / `FEFW_RT.DLL`, `fefw_rt_api.h` | Existing code mods import the legacy runtime DLL name, and an installed runtime keeps that alias so they load. |
| `FEFW-UNBURGER-*`, `FEFW_HN406_Mod` | Published external mod and release archive names. |
| `FEFWRcmp` in `fortunesweave_core.cpp` | Save data UID constant; changing it would invalidate existing save compatibility. |
| `FortunesWeaveRecompPC` | Existing save folder name kept so players keep their saves. |
| `vexcited/fefw` and references to the fefw decompilation | External source attribution for save-format research; not EmblemWeave or WeaveCore code. |
| Credits and historical notes naming fefw-recomp | GPL-3.0 attribution and accurate project history. |
| Dated evidence, changelog entries and release records | Records of what was measured or published at the time. |

`docs/MOD_COMPATIBILITY.md` documents the observed external mod checks, and
`docs/MIGRATION.md` documents the retired engine layout and cleanup allowlist.
Other retained mentions are listed explicitly in
[tools/naming_allowlist.json](../tools/naming_allowlist.json).

## Automated enforcement

[tools/check_naming.py](../tools/check_naming.py) scans tracked text files and
tracked paths for legacy `fefw` identifiers. It skips third-party directories
and historical records listed in the allowlist's `exclude` section, then reports
every remaining occurrence that is not covered by an `allow` entry with its
file, line and token. A tracked path containing the legacy token must be covered
by `allow_paths`.

Each allowlist entry states a `path` glob, a `reason` and, for line exceptions,
a regular expression in `match`. The checker validates that every entry has a
path and reason and that every regular expression compiles. Add an entry only
for a concrete compatibility, external, historical or legal reason, and update
this page when the exception is significant.

Run the check and its tests locally:

```sh
python3 tools/check_naming.py
python3 -m unittest tools.tests.test_check_naming -v
```

The Naming workflow (`.github/workflows/naming.yml`) runs both on pull requests
and pushes. A violation is fixed by using the current EmblemWeave or WeaveCore
name, or by adding a justified allowlist entry.
