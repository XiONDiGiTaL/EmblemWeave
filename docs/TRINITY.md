# Trinity Core in EmblemWeave

Trinity Core is the shared plugin layer used by code mods across EmblemWeave,
fefw-recomp and ObeliskChamber. EmblemWeave treats it as a managed component,
not as an ordinary RomFS mod: the Mods page can install, update, verify and
diagnose it without a separate download or file copy.

This page covers the launcher integration. The framework and registry API are
documented in the [Trinity repository](https://github.com/XiONDiGiTaL/Trinity),
including its [registry documentation](https://github.com/XiONDiGiTaL/Trinity/blob/main/docs/REGISTRY.md).

## Where it lives

The launcher installs into the same play folder as every other code mod:

```text
# Windows runtime
<profile>/play/mods/TrinityCore/exefs/Trinity.dll

# Native Linux runtime
<profile>/play/mods/TrinityCore/lib/libTrinity.so

<profile>/play/mods/TrinityCore/plugin.json
```

A portable copy uses `data/play/mods/TrinityCore`; an account install uses
`%APPDATA%\EmblemWeave\play\mods\TrinityCore`. The Mods section reads the same
scan as the rest of the page, so it does not assume one storage mode.

The embedded first-install bootstrap is currently a Windows PE `Trinity.dll`
only. That file is inert in the native Linux runtime. On native Linux, use the
Mods-page **Update** or **Reinstall** action to install the Linux x64 release
payload (`lib/libTrinity.so`). The online updater does not change the embedded
copy; it changes only the installed `TrinityCore` folder. The previous folder
is moved to the sibling `mods-removed` folder, not deleted in place. Bundling
the Linux ELF alongside the Windows DLL remains a packaging improvement.

### Rebuilding the bundled payload

The bundled Windows 0.3.0 DLL predates `trinity.compat`, so the launcher's
Windows runtime path falls back to the tool until a newer Trinity is installed.
This procedure updates the Windows bootstrap payload only. The Linux runtime
asset is a separate ELF shared object and is selected by the online updater.

```powershell
cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DTRINITY_BUILD_TESTS=OFF
cmake --build build --config Release --target trinity_core
copy build\Release\Trinity.dll ..\EmblemWeave\assets\trinity\Trinity.dll
```

Then raise `version` in `assets/trinity/plugin.json` and `BUNDLED_VERSION` in
`apps/emblemweave/src/trinity_bundle.rs`, add `trinity.compat` to the
manifest's `capabilities`, and check the export with `dumpbin /exports`.
This produces the Windows PE payload. A native Linux bootstrap must separately
embed and validate the x86-64 ELF shared object; the current embedded payload
does not yet do that.

## The Mods-page section

The section is collapsed by default. Its header carries the installed version
and a short state: installed, current, update available, updating, switched
off, runtime binary missing, or needs attention. Expanding it shows:

- the Trinity identity and logo, installed version and status;
- **Check for updates**, **Update**, **Install** or **Reinstall** as applicable;
- the latest stable version, release date, asset name, release notes, and links
  to the release, repository and documentation;
- a compatibility summary with the manifest's NXP ABI range and any detected
  host API from the last game log;
- runtime evidence, integrity checking, and a collapsed Diagnostics area;
- the framework catalog and installed code mods that use Trinity or NxModApi.

The layout uses the page's existing card, button, pill and section widgets, so
the section follows the active theme and the launcher's spacing conventions.
The whole section stays one compact row when collapsed.

## Checking and updating

**Check for updates** calls GitHub's `releases/latest` endpoint on a worker
thread. It does not use a hardcoded version. A release is usable only when it
is published (not a draft or pre-release), has the runtime asset for the
launcher build target, and has a `SHA256SUMS` asset. Windows selects
`Trinity-*-windows-x64.zip` containing `exefs/Trinity.dll`; Linux selects
`Trinity-*-linux-x64.tar.gz` containing `lib/libTrinity.so`. The release
date and body are displayed from the same response.

**Important runtime-selection limitation:** asset selection currently follows
the launcher's operating system, not the selected game backend. A native Linux
game runtime needs `libTrinity.so`; a Windows game launched through Proton
needs `Trinity.dll`. The Linux updater currently selects the ELF payload, so
it does not automatically keep both runtime variants current for a Linux
launcher that switches between native and Proton modes.

**Update** and **Reinstall** run these steps off the UI thread:

1. Download `SHA256SUMS` and require the archive to be listed in it.
2. Reject the release if GitHub's published asset digest and `SHA256SUMS`
   disagree.
3. Download the archive with bounded retries and an overall timeout.
4. Verify the declared size and SHA-256. Nothing is installed on a mismatch.
5. Reject path traversal, absolute paths, backslashes, control characters,
   links, duplicate entries, oversized entries and any file outside the known
   `TrinityCore/` payload.
6. Require the manifest identity `org.xion.trinity.core`, the release version,
   the platform-appropriate binary (Windows PE or x86-64 ELF shared object),
   and the `trinity_get_interface` export.
7. Stage a new folder, copy the old folder's unowned files and settings into
   it, write the launcher checksum marker, and verify the staged copy.
8. Move the old folder to `mods-removed` and move the staged folder into place.
9. Verify the installed copy again. If that fails, remove the new folder and
   restore the backup.

The updater refuses to install a release older than the installed manifest
version. If the installed copy is newer than the latest stable release, the
section says so and leaves Update/Reinstall disabled rather than silently
downgrading.

It also refuses to start or finish an update while the game is running. The
runtime may have the module mapped, and replacement is applied for the next
game start. The button explains why it is unavailable, and the worker checks
again immediately before replacement in case the game started during download. A failed download or install leaves the old folder
in place; the page offers **Try again**.

Checks and downloads are asynchronous. The page polls the worker and repaints
while it runs, so the section does not freeze the launcher. GitHub rate limits,
missing releases, network errors, malformed JSON, missing assets, checksum
mismatches and an unavailable mods folder are shown as readable errors.

## Settings and user files

`.nxp-settings.ini` is never treated as a release file. Files in the old folder
that the new payload does not own are copied into the staged folder before the
swap. That includes user-created configuration files and non-binary files in
`exefs/` or `lib/`. Release files win when the same path exists in both
copies; an old platform runtime binary is never carried forward at a path
owned by the new release.

The `mods-removed` backup is deliberately retained after a successful update.
It is the recovery copy until the new install has been verified and the user no
longer needs it.

## What the indicators mean

The page separates four different claims:

| Indicator | What it proves | What it does not prove |
| --- | --- | --- |
| Trinity Core is installed | The mod scan found the folder and its manifest; `has_code` also requires the DLL | That the runtime can load or initialize it |
| Files verified | The DLL is a Windows PE and matches the checksum recorded by the launcher | That the game started in this session, or that the DLL initialized |
| Runtime initialized | The last game log contains Trinity's own `Trinity Core <version> on <host>` line; registry and panel lines are shown separately | That a panel was drawn, a registry consumer used an interface, or gameplay changed |
| Functional | Requires evidence beyond loading and initialization; this page does not infer it from a file check or a log line | Any gameplay or third-party mod result |

`Check installation integrity` verifies the installed manifest, the DLL, and
the launcher's checksum record. A copy made before the marker existed reports a
missing record as a warning and offers Reinstall; it is not silently called
valid.

Runtime evidence is read from the game's `fefw.log` and refreshed about every
five seconds while the section is open. If the log predates the installed DLL,
the page says so instead of presenting an old result as current. A loaded DLL
is distinct from an initialized plugin; an initialized plugin is distinct from
a drawn panel or a working feature.

## Recovery

- **Reinstall** from the latest release when the manifest or DLL is damaged.
- **Try again** after a download or network failure; the previous install is
  untouched.
- The previous folder is under `mods-removed`, named with the release that
  replaced it.
- Restarting EmblemWeave restores the bundled payload only when the installed
  copy is missing or older; an equal or newer install is kept.
- If the game is running, close it before updating. The launcher cannot replace
  a DLL that the game has mapped.

## Tests and evidence

The updater's unit tests cover release parsing, Windows asset selection,
`SHA256SUMS` parsing and disagreement, unexpected payload paths, settings and
user-file preservation, backups, downgrade refusal, update-while-running
refusal, integrity checks, and traversal rejection. On 30 November 2026:

```text
cargo test -p emblemweave trinity --locked
27 passed, 0 failed, 1 ignored
```

The ignored test performs a live official-release download and install; it is
opt-in because it uses the network. The installed 0.3.0 payload was also
verified in the real runtime by the provider/consumer session recorded in
[Trinity's compatibility evidence](https://github.com/XiONDiGiTaL/Trinity/blob/main/docs/evidence/emblemweave-registry-runtime.log).
The Mods section was rendered and checked in a Linux/WSLg development build:
collapsed header, expanded section, live check, reinstall, preserved settings,
retained backup, and `files verified`. That visual check used the launcher UI;
it did not click through every state or test gameplay.

## Compatibility analysis

The launcher does not keep its own compatibility database. It asks Trinity what a package holds and shows that
answer, so a package the launcher accepts is a package Trinity's other hosts recognize. `EmblemWeave --compat PATH`
prints the same report for a script or a bug report, and exits 0 when the package can be installed and 2 when it
cannot. `EmblemWeave --inspect FILE` runs the bundled tool's bounded PE/ELF inspector on one binary (for example a
Windows DLL) and prints its portability report without executing it.

There are two ways to ask, and one answer:

| When | Who answers |
| --- | --- |
| A native Trinity module is loaded | The runtime, through `trinity.compat` version 1: the same service a plugin asks for |
| No module, or it cannot answer | The bundled `trinity-compat` tool |

The launcher looks for a native module in this order: `EMBLEMWEAVE_TRINITY`, beside the launcher
(`libTrinity.so` on Linux, `Trinity.dll` on Windows), and `<data>/tools/trinity/`. The Windows CI job builds
`Trinity.dll` from its Trinity checkout and points `EMBLEMWEAVE_TRINITY` at it, so the Windows runtime path is
tested before a new payload is bundled. The installed game-mod payload under `mods/TrinityCore/` is not reused
for this launcher-side compatibility query: the launcher copies a separately located module to a temporary folder
before loading it. On Linux, the bundled `trinity-compat` tool remains the normal path unless a native
`libTrinity.so` is separately supplied beside the launcher or under `<data>/tools/trinity/`.

Both paths return the same JSON from the same engine, so the page cannot show a second opinion. A module that loads
but does not publish the interface is treated as absent, and the tool answers.

The launcher copies Trinity's C tables into Rust by hand, so a layout change would be a silent memory bug. A build-time
check fails when a size, an offset or a version constant moves, and a test compiles a small probe against Trinity's
headers and compares every number. Both launcher jobs check out Trinity beside this repository, following `main`, and
set `TRINITY_LAYOUT_REQUIRED=1`, so a header change fails the pull request instead of skipping. The Windows job puts
the Visual Studio C++ tools on PATH first, so `cl` builds the probe there; the Linux job uses `c++`.

The tool travels with the launcher, the way Trinity Core and `trinity-modweave` do: the build embeds
`assets/compat/trinity-compat` (or `trinity-compat.exe` on Windows) and the launcher writes it to
`<data>/tools/trinity-compat/` on start, so a clean install analyses packages without anyone building Trinity first.
A copy named by `EMBLEMWEAVE_COMPAT`, beside the launcher or in its `tools` folder is used first and never replaced.

### Building the bundled tool

Linux, from a Trinity checkout (a static binary, so it runs on any distribution):

```bash
g++ -std=c++17 -O2 -static -I include src/compat/compat.cpp src/compat/binary.cpp tools/compat/main.cpp -o trinity-compat
strip trinity-compat
cp trinity-compat ../EmblemWeave/assets/compat/trinity-compat
```

Windows x64, from the same checkout, with CMake and Visual Studio 2022:

```powershell
cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DTRINITY_BUILD_TESTS=OFF
cmake --build build --config Release --target trinity-compat
copy build\Release\trinity-compat.exe ..\EmblemWeave\assets\compat\trinity-compat.exe
```

A Linux machine can also cross-compile it with mingw-w64:

```bash
x86_64-w64-mingw32-g++ -std=c++17 -O2 -static -I include src/compat/compat.cpp src/compat/binary.cpp tools/compat/main.cpp \
    -o trinity-compat.exe
```

Until `assets/compat/trinity-compat.exe` exists, a Windows build still compiles: `build.rs` prints a warning and the
page says `Trinity: unavailable`. The Windows asset is not in the repository yet.

The classes are `direct`, `preparation`, `build-integration`, `runtime-integration`, `native-port-required` and
`unsupported`. A package takes the class of its most demanding installable part, and a part that cannot be used is
listed without hiding the parts that can. Trinity's `docs/COMPAT.md` is the contract.

The report now also defaults host platform/architecture to the platform it was built for, selects the matching artifact
when a package carries both a DLL and a Linux `.so`, and reports per-binary format/architecture/portability alongside the
existing fields. Each installed row shows the class as `Trinity: <class>`, the host platform/arch, the selected artifact,
who answered (`from the runtime` or `from the tool`), and, under it, each component's reason and portability line. `--compat` ends its report with `from: the loaded Trinity runtime` or `from: the
bundled trinity-compat tool`, so a report that looks wrong is easy to trace. The install review shows the same report
for the choice being installed, so a package is described once, by Trinity, before and after it is installed. The question runs off the UI thread and is asked once per folder; a folder that changes is
asked again. When the tool is missing the row says `Trinity: unavailable` and names the reason: the page does not fall
back to a classification of its own.

The page still uses its own scan to decide what to *do*: which rows are code mods, which need a build, and which
files an install writes. That is the installer's job, not a compatibility claim.

What this does not do: it does not convert an emulator mod into a native one, it does not map an original executable
address onto a translated executable, and it does not make an NRO plugin or an emulator memory patch work. Those are
reported as `native-port-required` or `unsupported`.

## Limits

- The updater uses the official stable release channel only; it does not choose
  draft, pre-release or arbitrary tags.
- It verifies the release digest and the archive checksum, not an independent
  code signature. Users still trust the official repository and GitHub serving
  the release.
- The launcher does not hot-reload a running game. The new platform runtime
  module is used on the next game start.
- A successful update is an installation result, not a claim that every code
  mod using Trinity is compatible with the new release. Mod compatibility is
  the mod author's and Trinity's compatibility documentation's subject.
- The online updater selects its archive by the launcher's build platform, not
  by the selected game backend. Native Linux uses the ELF archive; Windows uses
  the PE archive. A Linux launcher switching to Proton still needs the Windows
  DLL, so keeping both variants current is an outstanding parity issue.
- The embedded first-install bootstrap still contains only the Windows DLL;
  native Linux requires the online Linux payload or a separately supplied
  `libTrinity.so`.
