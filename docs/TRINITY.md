# Trinity Core in EmblemWeave

Trinity Core is the shared plugin layer used by code mods across EmblemWeave,
fefw-recomp and ObeliskChamber. EmblemWeave treats it as a managed component,
not as an ordinary RomFS mod: the Mods page can install, update, verify and
diagnose it without a separate download or file copy.

This page covers the launcher integration. The framework and registry API are
documented in the [Trinity repository](https://github.com/XiONDiGiTaL/Trinity),
including its [registry documentation](https://github.com/XiONDiGiTaL/Trinity/blob/main/docs/REGISTRY.md).

EmblemWeave is the NxModApi 7 host. fefw-recomp and ObeliskChamber remain on
NxModApi 6 and do not need to upgrade. Trinity Core's compatibility adapter
accepts runtime API tables from NxModApi 3 through 7. It checks the runtime's
reported version and declared table size before reading appended members, and
exposes only the interfaces that host actually provides. `nxp.notice` (through
the NxModApi 7 `notice` callback or a validated native `nxp.notice` table) is
optional: when a host has neither, Trinity advertises no notice capability and
falls back to the host log. Panel, settings, files and frame support likewise
depend on the host's table and interfaces.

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

Every release bundles Trinity Core inside the launcher and also ships the
payload in the package for inspection and repair:

```text
# Windows zip
TrinityCore/exefs/Trinity.dll
TrinityCore/plugin.json
TrinityCore/emblemweave.json

# Native Linux archive
TrinityCore/lib/libTrinity.so
TrinityCore/plugin.json
TrinityCore/emblemweave.json
```

`EmblemWeave` embeds the payloads at build time. Windows builds carry
`Trinity.dll`; Linux builds carry both `libTrinity.so` for the native ELF
game engine and `Trinity.dll` for a Windows engine run through Proton or Wine.
On every start, and after an engine build finishes, the launcher installs or
repairs the payload that matches the active game engine under
`<profile>/play/mods/TrinityCore/` and removes the other backend's owned binary
from that folder. A Windows build never uses a Linux library. The package-root
`TrinityCore/` folder is treated as an explicit external payload when it sits
beside the launcher; it is staged into the same authoritative mods folder and
never used as a second live installation. Launcher updates replace only the
installed copy, preserve user configuration, plugin data and unrelated files,
and never downgrade a newer installed release.

The launcher writes `.emblemweave-trinity.json` beside the installed files. It
records the release version, tag, platform binary SHA-256, ABI range and where
the version came from so corruption and mismatch are detectable.

The bundled payload is pinned to the tested stable release `0.4.0`, NXP ABI
`1–1`. `assets/trinity/plugin.json` is the version source for the build: it
generates the launcher's bundled-version constants, so there is no separate
hardcoded version string to drift. Both the Windows `Trinity.dll` and the
Linux `libTrinity.so` carry the version/ABI exports and the
`TRINITY_CORE:version=0.4.0;abi=1;` marker. Both provide `trinity.registry`,
`trinity.compat`, `nxp.notice` and `nxp.graphics`; the launcher reads the
marker from the binary and also labels the source in the Mods page.

Both bundled `0.4.0` payloads include the NxModApi 7 `notice` callback path and
native `nxp.notice` lookup; the adapter checks the native table's size, version
and callback before forwarding. The plugin exposes a `Test notice` button
on its panel when the host serves `nxp.notice`; on an older host without it,
the capability stays absent and notices fall back to the host log. `plugin.json`
lists `nxp.notice` in its declared capabilities. The runtime report
(`weavecore.mods.json`) records the NxModApi version, host platform and notice
availability; the Mods page shows them in the Runtime section and warns when a
report came from another platform.

The same source also consumes `nxp.graphics` v1 when the host serves it: the
Trinity panel shows the graphics capability bits, renderer/upscaler/effect
state, active flags and recent frame timing. The interface is read-only and
carries no GPU handle; hosts without it keep the panel's "no nxp.graphics"
message. EmblemWeave's runtime serves `nxp.graphics` alongside `nxp.render`.
Trinity's `trinity-compat graphics FILE [--json]` tool statically analyzes PE
and ELF graphics binaries; see Trinity `docs/GRAPHICS_COMPAT.md`.

The embedded framework catalog (`trinity_catalog.json`) and prefix registry
(`trinity_prefixes.json`) are snapshots of Trinity's `shared/` files at the
pinned commit that matches the bundled `0.4.0` release. The tests compare them
byte-for-byte with that Trinity checkout. `integrations/sync-trinity.ps1` in
Trinity can refresh these snapshots from a Trinity checkout during release
preparation. The tests read the folder named in `TRINITY_ROOT`, or else the
sibling `../Trinity` folder. On 2026-12-26, with the sibling checkout at an
older 0.3.0, the tests failed there and passed, 5 of 5 on Windows and on Linux,
when `TRINITY_ROOT` named a checkout of the `v0.4.0` tag (`869f78e`).
On 2026-12-28 the sibling checkout was still at `c84860e` (shared files
`0.3.0`, tags only `v0.2.0` and `v0.3.0`, no `869f78e` object). The two
shared-file drift checks now skip an implicit older sibling checkout with a
message, while the three content tests still pass; an explicit `TRINITY_ROOT`
is still compared strictly, so point it at a `v0.4.0` checkout to run the drift
checks.
The embedded snapshots stay pinned to `0.4.0`; do not sync them from an older
checkout.

### Version and ABI interface

Trinity exports an appended, stable C interface in `include/trinity/version.h`:

- `trinity_version_string()` returns the human-readable release version.
- `trinity_abi_version()` returns the highest NXP ABI version implemented.
- `trinity_version_info()` returns a static table with the size, ABI range,
  version numbers and release string.
- `trinity_version_marker()` returns the embedded ASCII marker
  `TRINITY_CORE:version=<release>;abi=<n>;`.

Existing exports and table layouts are unchanged. The launcher reads the
installed binary, validates its platform format, checks `trinity_get_interface`
and reads the embedded marker for actual release version and ABI. If a legacy
binary has no marker, it falls back to `plugin.json` metadata and labels the
source. A binary that exports the version interface without a valid marker is
rejected as corrupt. Release version and NXP ABI are shown separately in the
Mods page and compared separately.

### Rebuilding the bundled payload

Use a Trinity checkout of the tested release and build both targets from that
source, then copy the results into `assets/trinity/`. Build the Linux payload in
Ubuntu 22.04 (glibc 2.35) so it needs at most `GLIBC_2.34` and runs on the same
baseline as the EmblemWeave engine; the tracked Linux payload uses Trinity
`869f78e` (version 0.4.0, NXP ABI 1):

```bash
# Native Linux
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build -j 4
ctest --test-dir build --output-on-failure
cp build/libTrinity.so ../EmblemWeave/assets/trinity/libTrinity.so
```

```powershell
# Windows x64 (Visual Studio 2022)
cmake -S . -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release --target trinity_core
ctest --test-dir build -C Release --output-on-failure
copy build\Release\Trinity.dll ..\EmblemWeave\assets\trinity\Trinity.dll
```

Keep `assets/trinity/plugin.json` and `emblemweave.json` at the same release
version and ABI range. `tools/package_release.ps1` and `tools/package_linux.py`
validate the payload format, marker, exports and metadata at package time;
they do not rely on a manual copy being right. The launcher rejects a
downloaded payload whose manifest, binary marker, release metadata or ABI
range disagree.

## The Mods-page section

The section is collapsed by default. Its header carries the version detected
from the installed files and a short state: not installed, current, update
available, incompatible, invalid, restart to apply a staged update, or needs
attention. Expanding it shows a dedicated **Trinity status** block:

- **Bundled with EmblemWeave**: the release and NXP ABI shipped in this
  launcher.
- **Installed copy**: the authoritative file in `mods/TrinityCore`, with the
  release read from its binary marker (or labelled manifest fallback for a
  legacy binary), plus presence, status, installed ABI and its source, and the
  platform-specific binary in use (`lib/libTrinity.so` on Linux,
  `exefs/Trinity.dll` on Windows). Whether this process has loaded it is shown
  separately as runtime evidence.
- **Latest stable release**: the checked or cached stable release and its
  published ABI, or "not checked yet".
- **Update**: current, update available, repair/reinstall available, no
  downgrade, or not offered because the release needs an incompatible ABI.
- **Runtime compatibility**: whether the installed NXP ABI accepts this
  EmblemWeave runtime's ABI 1, and the latest release's compatibility.

It also shows the Trinity identity and logo, **Check for updates**, **Update**,
**Install**, **Reinstall**, **Stage … for restart** and **Restore previous
version** as applicable, the latest release notes and links, integrity details,
runtime evidence, a collapsed Diagnostics area, and the framework catalog.

Version detection reads the actual installed files on every refresh. The three
versions (bundled, installed/active, and latest online) are shown separately
and are never presented as the same value.

The layout uses the page's existing card, button, pill and section widgets, so
the section follows the active theme and the launcher's spacing conventions.
The whole section stays one compact row when collapsed.

## Checking and updating

**Check for updates** asks the official `XiONDiGiTaL/Trinity` GitHub
`releases/latest` endpoint on a worker thread, plus the release's `release.json`
asset for its NXP ABI range. It does not use a hardcoded version. A release is
usable only when:

- it is published and is not a draft or pre-release; tags containing
  `alpha`, `beta`, `rc`, `preview`, `dev` or `nightly` are refused even if the
  release flag is wrong;
- it has the payload archive for this platform (`Trinity-*-windows-x64.zip`
  with `exefs/Trinity.dll`, or `Trinity-*-linux-x64.tar.gz` with
  `lib/libTrinity.so`), `SHA256SUMS`, and the expected HTTPS asset addresses;
- its `release.json` matches the release version and tag, lists this
  architecture, declares a valid ABI range, and includes this runtime's NXP ABI.

Asset selection follows the active game backend (`engine::native_engine()`),
the same choice the Play button makes. A native Linux engine (`weavecore` ELF) uses
the `-linux-x64.tar.gz` asset with `lib/libTrinity.so`. A Windows engine uses
the `-windows-x64.zip` asset with `exefs/Trinity.dll`; this includes a Linux
launcher running a Windows engine through Proton or Wine. Windows always uses
the Windows payload. If a cached release names the other backend's archive,
the updater refuses it and the Trinity page checks for a release for the
active backend instead.

**Update**, **Install** and **Reinstall** run off the UI thread and:

1. Download `SHA256SUMS` and `release.json`, verify any digest GitHub published
   for them, and require the archive to be listed in `SHA256SUMS` with the same
   digest GitHub published for the archive.
2. Download the archive with bounded retries and an overall timeout.
3. Verify the declared size and archive SHA-256. A partial download, checksum
   mismatch or missing file stops before extraction.
4. Reject path traversal, absolute paths, backslashes, control characters,
   links, duplicate entries, oversized entries and any file outside the known
   `TrinityCore/` payload.
5. Validate the payload manifest identity, release version and NXP ABI range;
   validate the binary format, architecture, `trinity_get_interface` export,
   embedded version marker and marker ABI. Legacy binaries without the version
   interface (such as the earliest published 0.3.0 payload) are accepted only
   with matching manifest and checksum metadata; a marker that disagrees with
   the release or ABI range is refused.
6. Stage a new folder, copy unowned user files and settings into it, write the
   checksum/version record, and verify the staged copy.
7. Move the old folder to `mods-removed` and move the staged folder into place,
   then verify again. If final verification fails, remove the new folder and
   restore the previous backup.

The updater refuses to install a release older than the installed version. If
the installed copy is newer than the latest stable release, it says so and
disables downgrade. It also refuses a latest release whose published NXP ABI
range does not include EmblemWeave's runtime ABI 1, explains the mismatch, and
does not offer the update. A published archive that predates the version/ABI
interface (the earliest `0.3.0` payload) is refused when an already installed
copy reports that interface at the same or a newer version, so a reinstall
cannot silently downgrade the verified copy to the legacy binary.

### Loaded libraries and staged updates

A loaded library is never replaced in place. If the game is running or this
launcher process has already loaded Trinity for compatibility analysis, the
button becomes **Stage … for restart**. The verified payload is written to
`mods-removed/.trinity-pending` with its checksum record, and the Mods page says
that a restart is required. On the next EmblemWeave start, before any page or
compatibility probe loads Trinity, the launcher applies the pending update
through the same backup/atomic-replace/verify/rollback path. A corrupt or
invalid pending folder is discarded while the installed copy stays untouched.
If applying a valid pending folder fails (for example because a file is locked),
the staged update is kept for the next safe restart instead of being deleted.

On Unix, individual files are replaced through a same-folder temporary and
atomic `rename`; folder swaps use the staged folder rename. On Windows,
`MoveFileExW` with replace-existing and write-through is used for files, and
folder swaps retry briefly for antivirus/file handles. Nothing in the update
path requires administrator/root rights or writes outside the user-owned
EmblemWeave profile and temporary download folder.

### Automatic checks, cache and offline behaviour

The Mods page has **Check for Trinity updates automatically** and an interval
control (1–720 hours, default 24). A successful check is saved in
`trinity-update-cache.json` beside the launcher configuration with its
last-checked time, release details, asset URLs and published ABI. The folder is
also stored in `.emblemweave-trinity.json` in the installed mod. Between
intervals the page uses the cached result and makes no network request. Failed
attempts record their last-attempt time too, so an offline launch does not
retry on every start; a manual **Check for updates** always tries the network.
When offline, the page keeps showing the cached stable release and last-checked
time alongside a readable error. Normal launcher and game operation, and
reusing the bundled/pending payload, need no internet connection.

### Restore previous version

Every successful update keeps the replaced folder under `mods-removed` as
`<name> before <tag>`. When a restorable backup exists, **Restore previous
version** restores the newest working backup (newer corrupt backups are
skipped), overlays the current folder's user settings and extra files, keeps
the replaced copy as another backup, verifies the restored files and refreshes
the page. Restoring discards any staged pending update, so the next launcher
start cannot apply that update and undo the restore. Restore is refused while
the game is running or Trinity is loaded; close the game and restart
EmblemWeave before restoring.

## Native settings dialog

The Mods page gives Trinity Core a **Trinity Settings** button. It opens a native EmblemWeave dialog instead of the
INI file: installation status, version and NXP ABI compatibility, mod state, loading state, declared features,
plugin discovery folder and whether the bundled compatibility analyzer is ready are shown above the actual controls.
Trinity Core reads two settings, `trinity.enabled` and `trinity.prefix_guard`; both have labelled switches, a safe
reset restores `1`/`1`, and an optional advanced editor handles other values. Saving validates the keys and values
first, writes through a temporary file with rollback, keeps comments and unknown keys intact, and takes effect the
next time the game starts.

## Settings and user files

`.nxp-settings.ini` is never treated as a release file. Files in the old folder
that the new payload does not own are copied into the staged folder before the
swap. That includes user-created configuration files and non-binary or other
library files in `exefs/` or `lib/`. Release files win when the same path
exists in both copies; an old Trinity runtime binary (`Trinity.dll` or
`libTrinity.so`) is never carried forward at a path owned by the new release.
Restoring a backup overlays the current folder's user files so recent settings
are not lost.

The `mods-removed` backup is deliberately retained after a successful update.
It is the recovery copy until the new install has been verified and the user no
longer needs it.

## What the indicators mean

The page separates four different claims:

| Indicator | What it proves | What it does not prove |
| --- | --- | --- |
| Trinity Core is installed | The mod scan found the folder and its manifest; `has_code` also requires the platform binary | That the runtime can load or initialize it |
| Files verified | The binary is the right PE/ELF type for this platform, its version/ABI metadata agrees, and it matches the checksum recorded by the launcher | That the game started in this session, or that the binary initialized |
| Runtime initialized | The last game log contains Trinity's own `Trinity Core <version> on <host>` line; registry and panel lines are shown separately | That a panel was drawn, a registry consumer used an interface, or gameplay changed |
| Functional | Requires evidence beyond loading and initialization; this page does not infer it from a file check or a log line | Any gameplay or third-party mod result |

`Check installation integrity` verifies the installed manifest, the platform
binary, its embedded version marker and ABI range, and the launcher's checksum
record. A copy made before the marker existed reports a missing record as a
warning and offers Reinstall; it is not silently called valid. The status
section also distinguishes **missing**, **invalid**, **incompatible**,
**outdated** and **current**.

Runtime evidence is read from the game's `weavecore.log` and refreshed about every
five seconds while the section is open. If the log predates the installed
binary, the page says so instead of presenting an old result as current. A
loaded library is distinct from an initialized plugin; an initialized plugin is
distinct from a drawn panel or a working feature.

## Recovery

- **Reinstall** from the latest release when the manifest or platform binary
  is damaged or invalid.
- **Try again** after a download or network failure; the previous install is
  untouched.
- **Restore previous version** brings back the newest working backup from
  `mods-removed`, preserves current settings, and discards a staged update.
- Restarting EmblemWeave applies a verified staged update before loading
  Trinity, and restores the bundled payload only when the installed copy is
  missing, corrupt, older or a different binary for the same bundled version;
  a newer install is kept. A failed pending apply stays staged for the next
  safe start.
- If the game is running or Trinity is loaded, the update is staged for the
  next launcher restart instead of replacing a mapped library. Restore needs
  the game closed and EmblemWeave restarted first.

## Tests and evidence

Automated tests cover release parsing, stable/prerelease filtering, platform
and architecture asset selection, `release.json` ABI parsing and checksum
disagreement, incompatible ABI blocking, binary inspection (PE/ELF format,
architecture, exports, embedded version marker and ABI), missing and corrupt
binaries, outdated/current/newer comparisons, checksum and interrupted download
handling, rejected extraction/install preserving the old copy, atomic
replacement, staging while the library is in use, pending apply and corrupt
pending discard, pending retention after a failed apply, restore discarding a
staged update, shared payload validation for bundled/external/online payloads,
backup restore, settings/user-file preservation, offline cache round-trip and
freshness, automatic-check preferences, and traversal/symlink rejection. The Linux packager tests inspect the actual generated `tar.gz` and
confirm it contains a native x86-64 ELF `TrinityCore/lib/libTrinity.so` with the
version/ABI marker and exports, plus the manifest `trinity` metadata. The
Windows packager validates `TrinityCore/exefs/Trinity.dll` the same way; its
full zip run requires Windows PowerShell.

The ignored live test performs an official-release download and install; it is
opt-in because it uses the network. The packages are built from the checked-in
payload: Trinity `0.4.0` with NXP ABI `1`. Both bundled Trinity binaries carry
the version/ABI marker and API 7 notice support; the package checks validate
their platform format, exports and marker without executing them. The bundled
Linux and Windows `trinity-compat` analyzers are built from the current Trinity
compatibility source; the Windows `trinity-modweave.exe` is built from the
current ModWeave source. The compatibility analyzer is bundled with the
launcher and installed into `<data>/tools/trinity-compat` at startup; no
separate tool installation is needed. Actual Windows gameplay with Trinity
loaded was not verified in this environment.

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

The launcher looks for a host-native Trinity module in this order: `EMBLEMWEAVE_TRINITY`, the authoritative
installed `mods/TrinityCore` payload for the launcher's own platform, then legacy beside-the-launcher and
`<data>/tools/trinity/` locations. Because this module is loaded into the launcher process, a Linux launcher
running the Windows game payload under Proton does not load the installed PE DLL; the bundled
`trinity-compat` tool answers instead. On both Windows and Linux the launcher copies the installed module to
a private temporary folder before loading it, so the launcher never holds the installed file open and an
update can still replace it. The copied module is tracked as loaded for the rest of the process; an update
made after that is staged for the next launcher start. If no module publishes `trinity.compat`, or loading
fails, the bundled `trinity-compat` tool answers instead.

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
g++ -std=c++17 -O2 -static -I include src/compat/compat.cpp src/compat/binary.cpp src/compat/interface.cpp src/compat/graphics.cpp tools/compat/main.cpp -o trinity-compat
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
x86_64-w64-mingw32-g++ -std=c++17 -O2 -static -I include src/compat/compat.cpp src/compat/binary.cpp src/compat/interface.cpp src/compat/graphics.cpp tools/compat/main.cpp \
    -o trinity-compat.exe
```

The Windows asset is tracked at `assets/compat/trinity-compat.exe`, so a Windows build embeds it with the launcher.
If the file is missing from a source checkout, the build still compiles: `build.rs` prints a warning and the page says
`Trinity: unavailable`.

The classes are `direct`, `preparation`, `build-integration`, `runtime-integration`, `native-port-required` and
`unsupported`. A package takes the class of its most demanding installable part, and a part that cannot be used is
listed without hiding the parts that can. Trinity's `docs/COMPAT.md` is the contract.

The report now also defaults host platform/architecture to the platform it was built for, selects the matching artifact
when a package carries both a DLL and a Linux `.so`, and reports per-binary format/architecture/portability alongside the
existing fields. Each installed row shows the compatibility state on this host (`compatible`, `compatible with
runtime`, `requires rebuild`, `requires native port`, or `unsupported on this host`), the class, the host platform/arch,
the selected artifact, who answered (`from the runtime` or `from the tool`), dependencies and declared capabilities, and
under it each component's reason, portability line, binary rebuild hints and unsupported imports. The row also says
whether the mod is installed/enabled and, when the runtime report names it, its last-run state (loaded and initialized,
loaded but not initialized, declined, failed, or unsupported on this platform). `--compat` ends its report with `from: the loaded Trinity runtime` or `from: the
bundled trinity-compat tool`, so a report that looks wrong is easy to trace. The install review shows the same report
for the choice being installed, so a package is described once, by Trinity, before and after it is installed. The question runs off the UI thread and is asked once per folder; a folder that changes is
asked again. When the tool is missing the row says `Trinity: unavailable` and names the reason: the page does not fall
back to a classification of its own.

One rule is the launcher's own, because only this build can know it: a selected `exefs/*.dll` whose import table names
`weavecore.dll` needs that shared runtime DLL beside `weavecore.exe`. A player build ships `weavecore.dll` from
`engine/weavecore/tools/build` and stages it beside `weavecore.exe`, so those imports are available there. A
developer/single-executable build that does not carry the runtime payload cannot load such a DLL: Windows refuses it
with error 126 (the reason recorded for Firebird's Weave in `docs/MOD_COMPATIBILITY.md`). In that case the launcher
reports the state as `unsupported on this host` with the class `its code cannot be used`, adds
`{file}: imports weavecore.dll, which this single-executable build does not ship ... (Windows error 126)` at the front of
the unsupported list, and puts the warning directly under the review's Trinity line. The install review warns that
building the game will not make the mod work instead of saying that the game needs building again. For an installed
mod whose `exefs/*.dll` (read from the file, with no Trinity answer needed) imports `weavecore.dll`, its `.sites` files
are left out of the site list and out of the Mods page and Overview build prompts **only when the host has no runtime
payload**; the build log names the mod, and the install message does not ask for a build for its hook sites. A Windows
DLL that a package leaves out for another platform (a Linux `.so` is selected) is not flagged. The rule runs in the
shared parser, so the runtime and the bundled tool answers get it, and `--compat` prints the same lines.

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
- Enabling, disabling or updating a mod takes effect at the next launch; the
  runtime has no live unload control. A snapshot's mod fingerprint records
  the enabled configuration, so a changed mod set is rejected at restore.
- A successful update is an installation result, not a claim that every code
  mod using Trinity is compatible with the new release. Mod compatibility is
  the mod author's and Trinity's compatibility documentation's subject.
- The installed `TrinityCore` folder holds the payload for the active game
  backend. Switching between native Linux and Proton replaces that payload and
  removes the other owned binary while preserving settings and user files. If
  a newer installed release exists only for the other backend, the launcher
  refuses to downgrade it and asks for an update from the Trinity page. A
  damaged newer copy for the active backend is reported instead of treated as
  healthy. Backups and staged updates record their payload path; restore and
  pending application use only copies for the active backend and keep the
  other backend's copy for when that backend is active again.
- The embedded first-install bootstrap carries both payloads on Linux and the
  Windows DLL on Windows. Linux builds embed the Windows DLL for Proton mode;
  Windows builds do not embed the Linux shared object. The package checks
  validate both binaries statically, but a Windows runtime/gameplay run with
  Trinity loaded was not available in this environment.
- Mixed-mode Linux verification (native `weavecore` and Proton `weavecore.exe` on the same
  profile, switching back and forth with a real Trinity release) has unit and
  payload-selection coverage but needs a real Linux desktop run.
