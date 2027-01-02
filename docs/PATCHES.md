# ExeFS code patches

EmblemWeave can install code patches for `main` as an ExeFS mod and apply them
before the recompiler lifts the game. This is **not** a runtime patch: the built
`weavecore.exe` contains the changed code, so installing, editing, enabling,
disabling or removing a patch requires **Build the game** before **Play**.

> **Status:** the patch formats in this document have shipped since 0.1.37.
> Advanced IPS/IPS32 support for hand-written code (segment checks,
> mod-patched function lifting and hook-site conflicts) is in the 0.1.48
> development line. Game version 1.1.1 has not been verified. Do not describe a
> patch as supported on 1.1.1 until a build containing it has been validated.

## What is supported

| File | Format | Accepted location |
| --- | --- | --- |
| `<build id>.ips` | IPS, including RLE records | a mod's `exefs/`, including a subfolder |
| `<build id>.ips32` | IPS32 | same |
| `any-name.pchtxt` | IPSwitch `.pchtxt` | same |

The file name of an `.ips` or `.ips32` must start with the 40-hex build ID of
`main`; a 32-hex prefix is also accepted. A generic `main.ips` is refused because
it cannot be tied to a build. A `.pchtxt` carries its build ID in its
`@nsobid-` header instead, so its file name can be descriptive. Do not name it
after `sdk`, `subsdk0`–`subsdk2` or `rtld`: the module name is checked before the
header, and those modules are refused. `main.pchtxt` is accepted, but a
descriptive name is clearer.

Only `main` is supported. `sdk`, `subsdk0`–`subsdk2` and `rtld` are refused by
name. The build pipeline writes only `main` uncompressed, and a patch made
against an uncompressed module cannot be applied safely to compressed storage.
The patch writer also refuses an NSO whose header still carries a compression
bit (`0x87`, ZBIC or LZ4) and leaves it byte-for-byte unchanged. A compressed
file at that point is a staging mistake, not a valid patch target.

A mod may ship one well-formed patch per game build, for example an `.ips` or
`.pchtxt` for each supported version. At build time, a patch for another build
is skipped when the same mod also has a patch for the current build. The build
log names each skipped file, and `patch-audit.json` records it with the status
`skipped: for another game build`. A mod whose patches are all for another
build is still refused, and a malformed patch always stops the build, whatever
build it names. Another mod's matching patch does not excuse a mod that has
none for this build.

## A damaged staging copy repairs itself

The launcher copies the ExeFS out of a `.nup`, `.nsp`, `.xci` or `.nx` into its
own work folder (`data/work/<kind>/<name>/exefs`) and prepares `main` from that
copy. A release that patched the compressed copy directly could leave those
bytes damaged after the fact. Before using the copy, the build compares it with
the package it came from (hashes for `.nup`, block checksums and bytes for
`.nx`, plaintext ranges for `.nsp`/`.xci`). If they differ, or if preparation
still fails, the launcher rebuilds **only that `exefs` folder** from the
package and tries once more. The package and the player's own dump are opened
read-only. If the rebuilt copy fails again, the build says the source is
damaged instead of asking for another manual deletion.

### Finding the build ID

The build ID is the 40-hex value printed by `prepare_exefs.py` and by the build
log (`main: build id ...`). In the uncompressed NSO it is the first 20 bytes of
the 32-byte build-ID field at offset `0x40`. EmblemWeave compares it with the
`main` it is about to build, not with the patch author's game version.

A 32-hex declaration matches the first 32 digits of the current 40-hex ID. For
example, both of these match an NSO whose ID starts `0123456789ABCDEF01234567`:

```text
0123456789ABCDEF0123456789ABCDEF
0123456789ABCDEF0123456789ABCDEF01234567
```

A `.pchtxt` `@nsobid-` header also accepts the 64-hex form: the 40-hex ID
followed by the 24 zero digits of the NSO header's padded build-ID field.
Any other length, or a 64-digit value whose last 24 digits are not zero, is
rejected rather than guessed.

## Installing

A patch-only mod is a folder containing `exefs/` with one or more supported
patch files:

```text
mods/
└── My Patch/
    └── exefs/
        └── 0123456789ABCDEF0123456789ABCDEF01234567.ips
```

Install it from **Mods** with **From archive…** (`.zip`, `.7z`, `.rar`) or
**From folder…**, exactly like a RomFS mod. A mod may contain both `romfs/`
and `exefs/`; the launcher keeps them together. A folder whose name starts with
`_` or `-` is switched off, so its patch is not active.

The launcher copies the module from your dump and uncompresses it into
`game/dump/exefs/main`, then applies the active records to that copy before the
lifter reads it. **Your game dump is only read; it is never modified.** The
audit and state are written into the run folder (`data/play` in a portable
install, `%APPDATA%\EmblemWeave\play` otherwise):

- `patch-audit.json`: the last build's files, hashes, ranges and status;
- `patch-state.json`: the active set the built executable corresponds to.

## IPS and IPS32

- The header must be `PATCH` (IPS) or `IPS32`; an `.ips` file whose content says
  `IPS32` is accepted as IPS32, and vice versa. The magic decides.
- Offsets are absolute offsets in the **uncompressed NSO**, including its
  `0x100`-byte header. A write below `0x100` is refused.
- IPS uses 3-byte offsets; IPS32 uses 4-byte offsets. The end marker is `EOF`
  (IPS) or `EEOF` (IPS32).
- A two-byte record length of zero starts an RLE record: a two-byte run length
  and one value byte. A zero-length run is refused.
- A record that runs past the end of `main` is refused. A record that runs into
  the file's EOF marker is truncated and refused.
- A record must lie wholly inside one file-backed NSO segment (`text`,
  `rodata` or `data`). A record outside them, straddling a segment boundary,
  or in the `0x100`-byte header, padding between segments, page padding or
  `.bss` is refused with its file range and the reason. See *NSO segments* below.
- Final-size records are **not** supported. A patch that tries to change the
  NSO's size is refused rather than truncating or extending an executable.
- Records within one file must not overlap, even if their bytes are identical.
  Merge duplicate writes in the source patch.
- Patch files over 16 MiB are refused.

## NSO segments

The uncompressed `main` is an NSO0 image. Its header at `0x100` describes three
file-backed segments: `text`, `rodata` and `data`. Each segment entry gives its
file offset, memory offset and size. Patch records use **file offsets**, so the
launcher reads the segment table from the prepared `main` and maps every record
into memory using that table before changing any byte.

- A record wholly inside `text`, `rodata` or `data` maps to one memory range.
  Data and read-only-data writes are supported; a write into executable code is
  the one that needs the lifting treatment below.
- A record that starts or ends inside the NSO header, a gap or page padding
  between segments, `.bss` (memory beyond the file-backed size), or past the
  file end is refused. A record that straddles a segment boundary is refused as
  well. Nothing is skipped or partially written.
- **Executable segment growth is not supported.** A patch that expects a code
  cave in segment padding, page padding, `.bss` or an extended executable
  segment is refused; this build does not allocate or grow executable
  segments. This is a deliberate limitation, not a silent parse failure.

## Recompilation and patched code

Applying an IPS/IPS32/PCHTXT patch to `main` is only half the path: the launcher
then lifts that patched `main` into C++ and compiles it into `weavecore.exe`. The
lifter must not assume that hand-written mod code follows the game compiler's
AAPCS64 conventions. Mod code may:

- keep condition flags (`NZCV`) live across a call or a return;
- pass values in `x9`–`x17` through a call, or through a plain branch between
  pieces of one routine;
- use branches, replacement instructions or code placed in existing executable
  space in ways the original optimized function did not.

To preserve this behavior, the launcher writes the merged, word-aligned
mod-patched memory ranges to its `main.plain` list (under the run/build folder)
and passes it to the lifter as `--plain`. A lifted function whose code range
contains **any** byte from that list is compiled without the `flags` and `tregs`
optimizations:

- condition flags are not dropped as dead at calls or returns; they are kept in
  the guest context, as on an emulator;
- `x9`–`x17` temporaries are synchronized at a plain branch that leaves a normal
  function for another piece of code (for example a branch between lifted
  fragments), instead of assuming the AAPCS64 call boundary;
- the replacement instructions and branch targets are lifted from the patched
  `main`, so the compiled game contains the patched behavior; there is no
  runtime IPS loader and no in-memory patch table.

Unmodified functions keep the normal optimized lift, so the change is limited
to functions that actually contain patched bytes. A patch that only changes
data or read-only data does not force executable code to be lifted in the safe
mode unless a patched range also falls inside a function's code.

## Hook sites and patch conflicts

The lifter also merges the engine's `main.sites` and the matching `.sites` files
from installed mods. A `.sites` line (`inline`, `entryhook`, `midhook` or
`patch`) makes a hook or callout at one specific instruction. Because a hook was
written and verified against the unpatched instruction, a patch record may not
overwrite the 4-byte instruction word at any active site address. Before
applying anything, the launcher checks every active record against the base
sites and the installed mods' matching `.sites` files:

- the refusal names the patch file, the record's file range, its `main` address
  and section, the site address, the site kind and the file that declared the
  site;
- the whole build stops before any record is written, so no partial patched
  `main` is left behind;
- sites in `sdk`, other modules or outside `main` are ignored for this check.

A `.sites` file with a `@nsobid` for another build does not apply to this build;
its sites do not create a false conflict. A malformed `.sites` file is still an
installation/build error.

A hook site from a **switched-off** mod (a folder starting with `_` or `-`) is
not part of the active configuration, so it yields to an active patch: when a
patch writes the instruction at such a site's address, the build leaves that
site out of the merged list instead of refusing the patch, and the build log
names the mod and the site. Switching the mod on again brings the site back,
and the build then refuses the patch and names both files (disable either the
mod or the patch). Removing the patch also brings the site back. A patch that
writes a site of a switched-on mod, of `main.sites`, or a function start the
patch cannot avoid is refused as before. The merged list and the stale check
use the same rule, so a build that left the site out does not keep asking for
a rebuild.

## IPSwitch `.pchtxt`

The parser reads UTF-8 text, handles CRLF and LF, and ignores blank lines and
full-line comments beginning with `//`, `;` or `#`.

```text
@nsobid-0123456789ABCDEF0123456789ABCDEF01234567
@flag print_values
@flag offset_shift 0x100
@enabled
// an enabled section
1000 DE AD BE EF
1004 "AB\x43"
@disabled
// this record is parsed but not applied
1008 00 01 02
@enabled
1010 12 34
@stop
```

Rules:

- `@nsobid-<id>` must be the first directive and must appear once. It accepts
  32 or 40 hex digits, or 64 digits with the last 24 zero (the NSO header's
  zero padding), and must match the current `main`.
- `@flag offset_shift <hex>` adds a signed hexadecimal shift to every later
  record offset. `0x100` converts a main address that starts after the NSO
  header to an uncompressed-NSO offset. A negative shift is accepted, but an
  offset that becomes negative or below `0x100` is refused.
- `@flag print_values` is accepted for compatibility; the launcher does not
  print values. Other `@flag` names are refused.
- `@enabled` and `@disabled` select whether later records are applied. A file
  whose records are all disabled is a valid no-op, not a build failure.
- `@stop` ends the file. Records after it are not read.
- A patch line is `<hex offset> <byte> <byte> ...`. Bytes may be written as
  two-digit hex tokens separated by spaces or joined together (`1000 A8124079`
  is the same as `1000 A8 12 40 79`); each byte is two hex digits and a joined
  token needs an even number of digits. `0x` on the offset is optional. A
  quoted ASCII string is also accepted and supports `\n`, `\r`, `\t`, `\0`, `\\`,
  `\"` and `\xNN`. Non-ASCII characters are refused.
- `@flag` must come before the first record. `@enabled` / `@disabled` / `@stop`
  may appear between records.
- Unknown directives, a missing build header, a line with no bytes, a malformed
  string and an out-of-range offset are errors; the build refuses rather than
  skipping them.

The supported subset is intentionally strict. If a patch uses a directive that
is not listed here, extend the parser and its tests rather than ignoring the
line.

## Conflicts and order

Every active patch file is parsed before the build. Patches are ordered by mod
name (ASCII case-insensitive) and then by path inside the mod, so filesystem
enumeration order never decides which write wins.

- **Different bytes in the same range:** the build is refused. The Mods page
  names both files and the range.
- **Identical bytes in the same range:** this is a duplicate write, not a
  disagreement. It is reported as a warning and written once; the build can
  continue.
- **Overlap within one patch:** refused, even if the bytes agree.
- **Non-overlapping records:** all applied in order.

There is no “last patch wins” rule. Two mods that intentionally write the same
range must be reconciled by disabling one or editing the patch.

Every active record is also checked against `main`'s NSO segment table and the
merged hook sites before anything is written. A record outside a file-backed
segment or on a hook instruction refuses the whole plan; no patch is applied in
part. The order of mod folders on disk never changes which write wins, because
the patch list is sorted by mod name and relative path and conflicts are
checked pairwise before application.

## Rebuild rules

`patch-state.json` records the active fingerprint after a successful build. The
fingerprint includes each active patch's mod name, relative path, content hash,
format, target module and declared build ID, plus `main`'s build ID. A RomFS-only
change does not change it.

**Play** refuses to start and asks for a rebuild when:

- a patch is added, edited, renamed, enabled or removed;
- the active set has patches but no successful build has recorded a state;
- the last recorded build used a different `main` build ID;
- the active set contains an invalid patch or a differing conflict;
- the built executable predates the last build (the existing build guard).

Removing the last patch is also a change: the built executable still contains
the old bytes, so a rebuild is required to take them out. A failed build leaves
the old state in place, so Play stays blocked until a build succeeds. The
build's `main.plain` range list and merged hook-site list are inputs to the lift
stamp as well, so adding, removing or editing a patch or `.sites` file cannot
reuse an executable built from different bytes or hooks.

Starting `weavecore.exe` directly bypasses this guard. It runs the executable as it
was last built; the launcher cannot change that from outside.

## Troubleshooting

| Message or symptom | Meaning | What to do |
| --- | --- | --- |
| “no supported patch file was found” | The `exefs/` folder has no `.ips`, `.ips32` or `.pchtxt`, or the file is not in an `exefs/` folder | Put the file directly under `mods/<mod>/exefs/`; `.bps`, `.xdelta` and other formats are not supported |
| “the file name does not identify main's build ID or a known module” | An IPS file is named `main`, `patch`, or something else that is not 32/40 hex | Rename it to the build ID from the build log, e.g. `<40 hex>.ips` |
| “an IPS file must be named after main's build ID” | Same as above, caught after the module check | Rename it; do not use `main.ips` |
| “the file name names build X, but this main is Y” | The patch is for another game build and this mod has no patch for this `main` | Add a patch for this `main`, or build the matching dump; do not rename to hide the mismatch |
| “the patch targets build X but this main is Y” | The `.pchtxt` header is for another game build and this mod has no patch for this `main` | Same: add the matching patch or build the matching dump |
| “writes into the NSO header” | The offset is below `0x100` | If the patch uses main addresses, add `@flag offset_shift 0x100`; otherwise fix the offset |
| “straddles the start/end of main's … segment” | One record crosses from one NSO segment into a gap, header or padding | Fix the record range so it lies wholly inside one segment; do not split it across segments |
| “is outside main's file-backed text, rodata and data segments; … code caves that grow a segment are not supported” | The record writes into a segment gap, page padding or `.bss`, or needs a larger executable segment | Move the data/code into file-backed segment bytes, or use a patch that fits this build; executable segment growth is not supported |
| “writes the instruction at 0x…, which is a … site from …” | A patch overwrites an instruction an engine or mod hook is attached to | Disable one of the two mods, or move/rework the hook or patch; the build refused before writing anything |
| “is past the end of main” | Wrong version, wrong offset, or a truncated patch | Check the build ID and the patch's target; do not pad the file |
| “overlap inside one patch” | Two records in one file write the same byte range | Merge them into one record or remove the duplicate |
| “both write ... with different bytes” | Two active patches disagree | Disable one, or edit them into one consistent patch |
| “the file ends before its EOF marker” / “missing its two-byte length” / “zero run length” | Truncated or malformed IPS/RLE | Rebuild the patch with a correct IPS writer |
| “patches for sdk are not supported” | The patch targets a module other than `main` | Only `main` patches are supported |
| “is a compressed NSO ... left unchanged” | A caller tried to patch the compressed dump instead of `game/dump/exefs/main` | Rebuild with this version; the launcher patches only the uncompressed copy. An older build that already altered a staging copy is repaired automatically on the next build |
| “cannot prepare ... segment ... could not be decompressed: Data corruption detected” | The staged ExeFS `main` is truncated, or an older build wrote uncompressed-NSO offsets into its compressed ZBIC/ExeFS data | If the path is under `data/work/nup/<title>-v<version>` (or another launcher work folder), the build rebuilds that copy from your `.nup`/`.nsp`/`.xci` and retries once. If it fails again, the package itself is damaged or the Game Setup path points at a different file; the original package is still not modified. If it is your own extracted dump, restore `exefs/main` from a fresh copy of the same update |
| “the installed ExeFS patches cannot be applied, so the build stopped before lifting” | The build refused an invalid or conflicting set | Read the named file and range in the build log; fix the set and build again |
| “the active ExeFS patches have changed since the last build” | Play is correctly refusing a stale executable | Press **Build the game**, then **Play** |
| The mod is installed and the build succeeds, but the game looks unchanged | The patch may target code that is not reached, or the game version may differ | Check `patch-audit.json` for the file, hash and ranges; confirm the build ID; 1.1.1 is unverified |
| The game still has a removed patch | The executable was built with it and not rebuilt | Rebuild; removing a patch is a build change |

## Limits and non-goals

- No runtime patching. Code is recompiled ahead of time.
- No support for patching `sdk`, `subsdk0`–`subsdk2` or `rtld`.
- No executable segment growth or code-cave allocation in segment padding,
  page padding or `.bss`. A patch that needs one is refused with the segment
  reason instead of silently failing.
- No final-size IPS extension, no `.bps`, `.xdelta` or arbitrary binary patching.
- No automatic discovery of patches outside a mod's `exefs/` folder.
- No claim that a patch works on 1.1.1 until that build is validated.
- The launcher never writes to the user's dump; it only reads it. The patched
  `main` is the launcher-owned copy under `game/dump/exefs/`.
