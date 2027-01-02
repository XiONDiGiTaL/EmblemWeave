# Mod integration harness

This folder holds the real-game integration harness. It drives an actual `weavecore.exe`
(or a Linux `weavecore` build) against a real game dump and a staged mods folder, then
checks the runtime mods report and the log. It does not modify the game dump:
the run folder and the staged mods live in a temporary work directory.

The automated fixture tests under `runtime/tests/` (`nxrt_tests`, `nxrt_gfx_tests`)
are **not** gameplay validation. They exercise the loader, evaluator, report and
F1 page in-process with fixture libraries and synthetic manifests. Use this
harness for real game launches.

## What the harness covers

Each scenario starts the game with `--max-seconds` so the run ends through the
normal teardown and writes `<log>.mods.json` and the runtime log:

| Scenario | Staged mod | Expected result |
| --- | --- | --- |
| `no_mods` | none | no discovered mods, no rows, game reaches teardown |
| `compatible_mod` | `nxrt_test_mod` with a valid manifest | `validated`/`eligible`, row `started`, no blocking errors, shutdown export called once |
| `incompatible_api` | `nxrt_test_mod`, `supported_api_versions: ["nxmod:1-3"]` | rejected before load, `rejected: true`, reason names the NxModApi range, shutdown export not called |
| `missing_dependency` | `nxrt_test_mod`, `dependencies: ["fixture.missing"]` | rejected, reason names the missing dependency, shutdown export not called |
| `conflict` | two mods that declare each other under `conflicts` | both rejected, reasons name the conflict, no shutdown export |
| `malformed_manifest` | `nxrt_test_mod`, `emblemweave.json` is not JSON | rejected, `manifest_error` and `compatibility_errors` present, library not loaded, no shutdown export |
| `init_failure` | `nxrt_test_exception_mod`, `mode.txt = init_throw` | row `declined` (the caught init exception), reason with `fixture nxmod_init failure`, no `shutdown.txt` written |
| `repeated_callback_failure` | `nxrt_test_exception_mod`, `mode.txt = frame_throw` | row stays `started`, `callback_errors >= 2`, warning names the caught callback errors, report flushed at shutdown |
| `shutdown_active` | `nxrt_test_mod` | shutdown export called once on normal teardown while active |

Every scenario also checks that report meta `game_build` is a valid identity
(`nso:` or `exefs-fnv1a64:`) for a real dump, and requires the authoritative
`nso:` build ID when the inspected `main` file starts with the `NSO0` magic.

## Requirements

- A built game executable (`weavecore.exe` on Windows, `weavecore` on Linux) with its
  runtime dependencies beside it.
- A real game dump: ExeFS folder with `main`, and a RomFS folder. An
  uncompressed `main` NSO is needed when the ExeFS `main` is ZBIC-compressed
  (`-UncompressedMain`).
- A GPU/display environment the game can start in. Use `-Headless` only if the
  build supports the game's headless boot for a loader-only smoke check; real
  gameplay needs a window.
- Fixture libraries from the runtime test build: `nxrt_test_mod.dll` and
  `nxrt_test_exception_mod.dll` (or `libnxrt_test_mod.so` and
  `libnxrt_test_exception_mod.so`). The default build folder is
  `runtime/build/release`.

## Run

```powershell
pwsh -File runtime/tests/integration/run_real_game_integration.ps1 `
  -WeaveCoreExe <run-folder>/weavecore.exe `
  -Exefs <dump>/exefs `
  -Romfs <dump>/romfs `
  -UncompressedMain <dump>/main.nso `
  -BuildDir runtime/build/release `
  -Seconds 15
```

Options:

- `-ExtraIni <file>`: text appended to each generated `emblemweave.ini` (for `[nvn]`
  shader caches, `[fortunesweave]` options and so on).
- `-Headless`: pass `--headless` instead of `--window`.
- `-WorkDir <dir>`: keep the staged runs in a chosen folder instead of a new
  folder under the system temp directory.
- `-Keep`: keep the temporary work folder. Without it the harness removes it
  after printing the results.

Exit codes: `0` every scenario passed; `1` at least one check failed; `2`
prerequisites are missing (the harness prints `SKIP:` and the missing item).

## Status

On 2026-12-28 the workspace has no game dump (`game/dump`, `game/exefs`,
`game/romfs` are absent) and the CI `weavecore.exe` is a stub-linked build that is
not playable. The harness was therefore **not executed** here. Real gameplay
integration (window launch, guest execution, frame callbacks in the live game,
shutdown of active mods in the shipped game) remains unverified until it runs
against a real dump. See `docs/MOD_INTERFACES.md` for the enforcement policy the
scenarios assert.
