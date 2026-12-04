# Third-party mod compatibility

What this covers: every GameBanana mod for Fire Emblem: Fortune's Weave that mentions EmblemWeave, **what was
actually verified**, and where the limits of that verification are. The inventory is the complete result set of the
GameBanana search for "EmblemWeave" in game 26274 (14 mods, one page) plus the Character Loader it belongs to.

Last tested: **2026-12-04** · EmblemWeave **0.1.46 + 0.1.47 development tree** · bundled Trinity **0.3.0**
(`apps/emblemweave/src/trinity_bundle.rs:13`) · game update **131072**, main build ID
`DB93B0125F4850601D61C3EDDE012F8EB2ECFE77`.

## Status vocabulary

| Status | Meaning here |
|---|---|
| **Verified** | The mod's actual functionality was exercised in the running game. |
| **Automated** | Launcher-level or harness tests passed on the real package; the game was not run. |
| **Partially Verified** | Source or package inspection established specific properties; no install or run. |
| **Untested** | No meaningful check yet. |
| **Incompatible** | A reproducible incompatibility exists. |
| **Blocked** | Testing cannot proceed for a stated missing requirement. |
| *n/a* (Trinity column only) | The mod has no Trinity or NXP dependency, so there is nothing to be compatible with. |

**Live in-game verification: Blocked for every mod in this document.** The audit machine has no decoded game data and
no engine build, and obtaining or copying a dump was out of scope. Nothing below is called Verified, no mod's gameplay
behaviour was observed, and no claim is made about runtime stability, memory, input, rendering or save data.

## Inventory and status

| # | Mod | Author | Version | Structure | EmblemWeave | Trinity / NXP | Evidence |
|---|---|---|---|---|---|---|---|
| 1 | [Carry Weight — Better Build & Build+](https://gamebanana.com/mods/745342) (745342) | ebo900 | 1.0.0 | Code mod: `nxmod_early` + `edit_file("GameData/Skill.bin")`; no hook sites | Partially Verified | n/a | Source read: NxModApi v3 (`edit_file`/`alloc`/`free_mem`), SHA-256 of the stock table plus four 16-byte code guards, declines cleanly when they do not match |
| 2 | [One Tend Max Mount Affinity](https://gamebanana.com/mods/744264) (744264) | javado | — | Code mod, declares "DLL mod API v2 or later" | Untested | n/a | Page only |
| 3 | [Inventory 9,999](https://gamebanana.com/mods/744023) (744023) | ebo900 | 1.0.0 | Code mod | Untested | n/a | Page only |
| 4 | [FEFW PlayStation Prompts](https://gamebanana.com/mods/741943) (741943) | Dallon Avery | 1.0 | Asset-only RomFS | Untested | n/a | Page only; no archive inspected |
| 5 | [Quicksave](https://gamebanana.com/mods/745602) (745602) | dg^ | 1.0.0 | Code mod (input) | Untested | n/a | Page only; F5 overlap with #8 |
| 6 | [Universal in game Wardrobe & Appearance Editor](https://gamebanana.com/mods/743199) (743199) | ebo900 | 4.0.7 | Code mod (F8) | Untested | n/a | Page only; F8 and compatibility notes below |
| 7 | [No More Clicking!](https://gamebanana.com/mods/743629) (743629) | ebo900 | 2.0.0 | Code mod: vtable hooks, no hook sites | Partially Verified | n/a | Source read (2137 lines): NxModApi v2+ checked against `sizeof(NxModApi)`, `game_id == "fefw"`, instruction signatures plus vtable/RTTI validation, every failure path declines cleanly before patching |
| 8 | [Turn Control](https://gamebanana.com/mods/742827) (742827) | dg^ | 0.3.0 | Code mod (input; panel uses F8) | Untested | n/a | Page only; archived 0.2.0 states "Requires Mod API v4" |
| 9 | [Just Take Me There!](https://gamebanana.com/mods/744008) (744008) | ebo900 | 2.1.0 | Code mod | Untested | n/a | Page only |
| 10 | [FE3H Characters (+ Character Loader)](https://gamebanana.com/mods/749630) (749630) | dg^ | 1.2.0 | Loader DLL + `.sites`; character packs are RomFS + `charloader/` data | Automated | n/a (see below) | Loader and the real Edelgard 1.2.0 pack installed through `mods::prepare_dir` + `finish`: `.sites` parse, 465-file install, `charloader/` kept |
| 11 | [Bust Slider](https://gamebanana.com/mods/743476) (743476) | saere | 1 | Code mod + one `entryhook 0x71010a2280` for build `DB93…FE77` | Automated | n/a | Real archive; site merged into the build list, prompt clears when the built marker carries it, stays clear on rescan |
| 12 | [Level-Up Reroll](https://gamebanana.com/mods/744205) (744205) | javado | 1.1 | Runtime patcher, needs a rebuild | Untested | n/a | Page only; no source published |
| 13 | [Increased skill limit](https://gamebanana.com/mods/748445) (748445) | dg^ | 1.0 | Targets fefw-recomp / Obelisk only | Blocked | n/a | No EmblemWeave package exists to test; the author states a pull request for EmblemWeave is planned |
| 14 | [Appearance Studio](https://gamebanana.com/mods/745461) (745461) | Faendra | 1.2.1 | Targets Obelisk Chamber 0.3.2+ | Blocked | n/a | No EmblemWeave package exists to test; its own instructions require disabling the F8 wardrobe (#6) |

Twelve of the fourteen target EmblemWeave. #13 and #14 are included because the search matched them, not because
they run here.

### Why the Trinity column is empty

Trinity 0.3.0 serves `trinity.registry` v1 and the NXP host table, but **no mod in this inventory uses either at run
time**. Eleven are NxModApi DLLs or `.sites` hooks, one is asset-only, two target other launchers.

The one exception is worth stating precisely: the **Character Loader 1.2.0** package ships `source/trinity/registry.h`
and `source/trinity/registry_client.h`, but **no source file in the package includes them** — its `char_loader.cpp`
never calls `provide`, `lookup` or `trinity_get_interface`. The shipped `char_loader.dll` therefore does not touch the
registry, and works with Trinity present, absent, or switched off. That is a package-level fact, not an assumption: the
two headers are the only files in `source/` that mention "registry".

## Canonical `trinity.registry` and the fork divergence

**Trinity 0.3.0 as built from this repository is the canonical `trinity.registry`.** The published v1 is:

```c
TrinityRegistryEntry:  size, version, provider, name, interface_version, table
TrinityRegistryApi:    size, version,
                       provide, lookup, withdraw, list, generation, result_text, check_name,
                       withdraw_provider            /* appended after v1 was proposed */
```

`TRINITY_REGISTRY_ENTRY_V1_SIZE` ends at `table`; `TRINITY_REGISTRY_API_V1_SIZE` ends at `withdraw_provider`. Members
grow only by appending. `tests/registry_test.cpp` pins this order, those two sizes and the interface string, both with
`static_assert` and at run time, so a drift in this header cannot pass the build or `ctest`.

**Documented divergence, not supported.** Mikel's fork of Trinity (committed before upstream added its own registry)
publishes a different layout under the *same* interface name and *same* version 1:

| | Trinity 0.3.0 (canonical) | Mikel's fork |
|---|---|---|
| Interface / version | `trinity.registry`, `1u` | `trinity.registry`, `1u` |
| Entry fields | `size, version, provider, name, interface_version, table` | `size, version, name, provider, interface_version, order, table` |
| Entry size macro | 40 bytes on x64 (`table` at +32) | 48 bytes (`table` at +40) |
| Error codes | negative (`-1`…`-8`), `0` is OK | positive (`1`…`6`), `0` is OK |
| API members | the eight above | the first seven; no `withdraw_provider` |

What that means in practice: `provide`, `lookup`, `withdraw`, `generation` and `check_name` sit at identical offsets
with identical signatures, so a consumer built against the fork's header can publish and look up tables against our
runtime. `list()` cannot: the entry layouts swap `provider`/`name`, the fork's stride is 48 while ours writes 40 bytes
per entry, and an `order` field reads the table pointer. `result_text()` receives positive codes it does not know.

This launcher and Trinity **will not** serve a second layout, add an alias, or accept a shim for the fork's v1: one
interface name at one version has one ABI here, and the fork is the party that diverged. The remediation belongs to the
consumer — compile against this header, or publish under its own name (for example `mikel.charloader.registry`). No
mod in the inventory is affected today, because the only package that carries those headers never includes them.

## Dependencies and version requirements

| Requirement | Where it comes from | What EmblemWeave does |
|---|---|---|
| EmblemWeave version | mod pages state 0.1.41–0.1.46 | Not enforced for local archives: no page metadata. GameBanana installs read the page. |
| NxModApi version | DLLs check `api->version` themselves (`>= 2` or `>= 3`) | Runtime is **6**; members are appended only, so v2/v3 mods work. |
| Trinity | Character Loader needs it if it used the registry (it does not) | Trinity 0.3.0 is bundled and updated by the launcher. |
| Hook sites | `exefs/*.sites` with `@nsobid` | A site for another build ID is ignored; a site outside `main`'s code stops the build with file and line. |
| Game update / build ID | stated on most pages (131072) | Read from `game/dump/exefs/main`; mismatched `@nsobid` sites are filtered, not applied. |
| Rebuild | mods with `.sites`, patches, or a runtime patcher | `needs_build` at install, then `fefw.sites` vs the merged list on the Mods and Overview pages. |

## Documented conflicts between mods

These are stated by the authors, not observed here (live testing is Blocked):

- **Quicksave (#5) and Turn Control (#8)** both use **F5**. The Quicksave author reports fixing this on their side.
- **F8** is claimed by the wardrobe (#6), by Turn Control's panel (#8) and by the appearance workflow (#10 needs
  "F8 Appearance Compat" with the 4.0.7 wardrobe, otherwise it reports "Editing is disabled").
- **Wardrobe (#6) and Appearance Studio (#14)** are mutually exclusive; #14 requires disabling #6.
- **#10 ships its own F8 handling** and needs the mod order described in its README when combined with #6.
- **#6 warns not to run the old `EmblemWeaveAppearance` mod** alongside it.
- **RNC Edelgard** conflicts are reported by #10's author for the Edelgard character pack.

None of these combinations was run. Treat them as author statements until someone plays them.

## What was actually run

| Check | Result |
|---|---|
| `cargo test --release -p emblemweave` (launcher) | **830 passed, 0 failed, 27 ignored** |
| Real Character Loader pack + Edelgard 1.2.0 install through `prepare_dir`/`finish` | Passed; 465 files, `charloader/` retained, `Kind::RomFs` |
| Real Bust Slider archive: `.sites` merge and prompt lifecycle | Passed; `entryhook 0x71010a2280` merged, prompt clears after the marker matches, clear on rescan |
| Archive listing checks (traversal, drive letter, links, 60k entries, 8 GiB) | Passed |
| Trinity `ctest -R registry_state_machine` | **1/1 passed**, including the new ABI pins |
| Game run, any mod | **Blocked** — no decoded data or engine build on the audit machine |

Package hashes used: Character Loader 1.2.0 `5aea091fcb3587306fec962e3b726746`; Claude pack (1918728)
`b5053ceec546d8b6a8a9ddf107268cb8`; Edelgard pack (1918729) `0a6ce2e6433816057ac6522ad04e8637`; Bust Slider
EmblemWeave file (1911859) `2223e8215ca37c9fddcd53c1025dd57c`; No More Clicking source `e83736723778d5e4277f74386091d931`;
Carry Weight source `ccd682493104d7f45b619e90f93451ef`.

## Method and limits

Method: archives were treated as data. They were downloaded, listed and unpacked only to read them; no third-party
binary was executed outside the game. Sources were read directly where published. Launcher-level verification used the
real packages against `mods::prepare`/`finish` and the site/build-state functions in tests, not against a live game.

Limits, stated plainly:

- **No in-game verification of any mod.** Functionality, menus, saves, input interference, rendering and long-session
  stability are all unobserved. A mod marked Automated is installable and API-compatible by test; it is not known to
  work in play.
- **No combination testing.** Conflicts above are author claims.
- **No binary analysis** of the 8 DLLs whose source is not published; their API expectations are taken from the page
  text.
- Trinity's NXP paths (input ownership, capture) were not exercised by any mod in this inventory, so nothing here
  supports or refutes their compatibility.

Next steps that would raise any row above Untested: build the game once, install one mod, run it, and record the log
line `mods: this build's hook sites: N (fefw.sites)` against the mod's `.sites`; then repeat per mod, then per
documented pair.
