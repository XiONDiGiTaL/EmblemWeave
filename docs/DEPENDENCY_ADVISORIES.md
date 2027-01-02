# Dependency maintenance advisories

Date checked: 2027-01-01

Scope: the RustSec/OSV notices reported on `Cargo.lock`, and the dependency
changes that resolved them.

## Summary

No RustSec/OSV advisory remains open on `Cargo.lock`. Four informational
`unmaintained` notices were found on 2026-12-16. None named a known
vulnerability, and none had a patched standalone release. Two `zbus`
denial-of-service advisories, RUSTSEC-2026-0724 (published 2026-12-26) and
RUSTSEC-2026-0740 (published 2026-12-29), were resolved by updating to `zbus`
6.11.1. A third `zbus` advisory, RUSTSEC-2026-0752, is resolved by updating
to `zbus` 6.12.0.

| Advisory | Crate | Was locked | Enters through | Resolution |
| --- | --- | --- | --- | --- |
| RUSTSEC-2026-0543 | `chrono` | 0.4.46 | `rars` 0.13.4 (Windows) | Replaced `rars` with `rar-reader` |
| RUSTSEC-2026-0724 | `zbus` | 6.6.0 | Linux accessibility | Updated to `zbus` 6.11.1 |
| RUSTSEC-2026-0740 | `zbus` | 6.6.0 | Linux accessibility | Updated to `zbus` 6.11.1 |
| RUSTSEC-2026-0752 | `zbus` | 6.11.1 | Linux accessibility | Updated to `zbus` 6.12.0 |
| RUSTSEC-2026-0370 | `zvariant` | 5.15.1 | `zbus` 5.19.0 (Linux accessibility) | Local `zbus` 6 port under `vendor/` |
| RUSTSEC-2026-0371 | `zbus_names` | 4.3.5 | `zbus` 5.19.0 (Linux accessibility) | Local `zbus` 6 port under `vendor/` |
| RUSTSEC-2026-0372 | `zvariant_derive` | 5.15.1 | `zvariant` 5.15.1 (Linux accessibility) | Local `zbus` 6 port under `vendor/` |

`Cargo.lock` no longer contains `chrono`, `rars`, `zvariant`,
`zvariant_derive`, `zbus_names` or `zbus` 5. It resolves `zbus` 6.12.0,
`zbus_xml` 6.1.0, `zbus_macros` 6.12.0 and `zbus_utils` 6.3.0, with `zocket`
0.3.0 and `zruntime` 0.3.1. `cargo audit --deny yanked` reports zero findings.
No advisory is ignored in `.cargo/audit.toml`, and no alert was dismissed or
suppressed.

## Resolved: `chrono` through `rars` (Windows)

Dependency path before the fix:

```text
emblemweave -> rars 0.13.4 -> chrono 0.4.46 (cfg(windows))
```

`rars` 0.13.4 declares `chrono` as an unconditional
`[target.'cfg(windows)'.dependencies]` entry with the `clock` feature. No
feature of `rars` turns it off. `rars/src/local_zone.rs` uses it only on
Windows to read the system time zone for legacy RAR 4 timestamps.

`apps/emblemweave/Cargo.toml` now uses `rar-reader` 0.1 instead:
`rar-reader` is a pure-Rust port of libarchive's RAR readers with no
dependencies beyond the standard library, `#![forbid(unsafe_code)]`, and a
BSD-2-Clause license. It reads RAR 1.5 through 4.x and RAR 5, detects links and
encrypted entries instead of creating or decrypting them, verifies the stored
checksum on extraction, and bounds its decoder memory, entry sizes, total
output and entry count. `Cargo.lock` no longer contains `chrono` or `rars`,
and `.cargo/audit.toml` no longer ignores RUSTSEC-2026-0543.

Compatibility note: `rar-reader` follows libarchive's RAR reader, which does
not read RAR 4 solid continuation entries after the first file, RAR 1.5/2.x
compression, or a few rare RAR filter programs. Such entries are refused with
an "unsupported RAR feature" message rather than extracted incorrectly. RAR 5
solid archives are supported.

## Resolved: `zvariant`, `zvariant_derive` and `zbus_names` through AccessKit (Linux)

Dependency path before the fix:

```text
emblemweave
  -> eframe 0.38
    -> egui-winit 0.38
      -> accesskit_winit 0.34.3 (Linux)
        -> accesskit_unix 0.24.2
          -> atspi 0.29.0 and accesskit_atspi_common 0.21.2
            -> atspi-common 0.13.0 / atspi-proxies 0.13.0
              -> zbus 5.19.0
                -> zvariant 5.15.1 -> zvariant_derive 5.15.1
                -> zbus_names 4.3.5
```

The three crates were merged into `zbus` 6.0.0. Standalone releases have no
patched version.

Upstream status checked on 2026-12-16:

- Latest `accesskit_unix` is 0.24.2 (2026-12-06); it still depends on
  `atspi ^0.29` and `zbus ^5.19`.
- Latest `atspi` is 0.30.0 (2026-05-06); `atspi` 0.30 and `atspi-common` 0.14
  still depend on `zbus ^5.5` and `zvariant ^5.2` / `zbus_names ^4.1.1`.
- Latest `eframe` and `egui-winit` are 0.38.1 (2026-12-15); `egui-winit` still
  depends on `accesskit_winit ^0.34.2`, which selects `accesskit_unix` 0.24.2 on
  Linux.
- AccessKit tracks the `zbus` 6 migration in open issue
  [AccessKit/accesskit#881](https://github.com/AccessKit/accesskit/issues/881)
  (opened 2026-12-01). No release with that migration exists yet.
- Removing the `accesskit` feature from `eframe` would remove the AccessKit
  winit adapter, so Windows UI Automation and Linux AT-SPI screen-reader
  support would stop receiving UI updates. The launcher deliberately enables
  `accesskit`, so this is not a compatible removal.

### Local `zbus` 6 port

`vendor/` carries seven crates ported to `zbus` 6, based on the port published
in `axxa-dev/Peersus` at commit
`bb7847d5ab92d108df631893f77f8b318235b7cb`:

- `accesskit_unix` 0.24.2 and `accesskit_atspi_common` 0.21.2
- `atspi`, `atspi-common` and `atspi-proxies` 0.29.0 / 0.13.0 / 0.13.0
- `zbus-lockstep` and `zbus-lockstep-macros` 0.5.2

`Cargo.toml` excludes `vendor/*` from the workspace and maps each crate through
`[patch.crates-io]`. `vendor/README.md` and each crate's `PATCHES.md` record
the upstream revisions, licenses and local changes. The license files remain
in each vendored crate directory.

Local corrections on top of the Peersus port:

- `atspi-proxies`: the `Value` interface error name stays `"Value"` instead of
  the accidental `"Variant"` rename.
- `accesskit_unix`: `emit_cache_signal` passes the cache item directly as the
  signal body. In `zbus` 6, a one-element tuple around a structure adds an
  extra structure to the signature.
- `atspi-common`: the Qt event tests pass `&qt` directly for the same reason.
- `accesskit_unix`: the private-bus registration test is gated by
  `EMBLEMWEAVE_ISOLATED_A11Y_TEST=1`.

Dependency path after the change:

```text
emblemweave
  -> eframe 0.38
    -> egui-winit 0.38
      -> accesskit_winit 0.34.3 (Linux)
        -> accesskit_unix 0.24.2 (vendor/)
          -> accesskit_atspi_common 0.21.2 (vendor/)
          -> atspi 0.29.0 (vendor/)
            -> atspi-common 0.13.0 / atspi-proxies 0.13.0 (vendor/)
              -> zbus 6.12.0
                -> zbus_xml 6.1.0
                -> zbus_macros 6.12.0
                -> zbus_utils 6.3.0
```

`Cargo.lock` now lists 477 packages.

### Validation of the vendor port

- Windows: `cargo check -p emblemweave` passes.
- Linux (`rust:1-bookworm`): `cargo check -p emblemweave --locked` passes.
- `cargo audit --deny yanked`: passes with zero findings.
- Vendored crate unit tests pass: `atspi-common` 1141, `accesskit_unix` 5
  (2 ignored private-bus tests), `accesskit_atspi_common` 7, `atspi-proxies` 1,
  `zbus-lockstep` 23, `zbus-lockstep-macros` 0.
- Both ignored `accesskit_unix` private-bus tests pass under `dbus-run-session`
  with `EMBLEMWEAVE_ISOLATED_A11Y_TEST=1`: registration embeds once, and the
  `Cache.AddAccessible` signal body has the single `CacheItem` structure
  signature.

## Resolved: `zbus` 6.6.0 (RUSTSEC-2026-0724 and RUSTSEC-2026-0740)

RUSTSEC-2026-0724 (also GHSA-pw6x-mf6v-82h4) affects `zbus` before 5.19.1
and 6.x before 6.9.0. A D-Bus message whose header has a field code
that `zbus` does not know makes `zbus` stop reading the connection. The D-Bus
specification requires unknown fields to be ignored. A peer that can send a
message to the program can therefore cut it off from the bus.

RUSTSEC-2026-0740 (also GHSA-v9rf-3vmw-55xv) affects `zbus` before 5.19.2
and 6.x before 6.10.0. One message can exhaust memory, end the program's
connection to the bus, or cause a panic when a structure is converted to a
type with more fields. A peer-to-peer peer can also end the connection with
a message of an unknown type, cause panics in `zbus` itself, or use memory
during the handshake. This advisory was published on 2026-12-29, after the
first update to 6.9.0; updating to 6.11.1 covers both advisories.

`Cargo.lock` now resolves `zbus` 6.11.1 with `zbus_macros` 6.11.1,
`zbus_utils` 6.2.2, `zocket` 0.3.0 and `zruntime` 0.3.1.
`apps/emblemweave/Cargo.toml` requires `zbus` 6.10 or newer for the Unix
regression test, because 6.10.0 is the first release fixed for both
advisories. The test `apps/emblemweave/tests/zbus_unknown_header.rs` parses
D-Bus method calls with unknown header field codes, including repeated and
complex-valued fields, and checks that the known header fields are read
correctly. The test passes with `zbus` 6.11.1 and fails with `InvalidField` on
`zbus` 6.6.0.

### Validation for this update

- Linux (Ubuntu 24.04, Rust 1.101.0): `cargo test -p emblemweave --test
  zbus_unknown_header --locked` passes all 3 tests.
- A standalone copy of the regression test built against `zbus` 6.6.0 fails
  `unknown_header_fields_are_ignored` with `InvalidField` (2 pass, 1 fails).
- Windows (Rust 1.98.1): `cargo check -p emblemweave --locked` and
  `cargo check --tests -p emblemweave --locked` pass.
- Vendored accessibility crate unit tests pass with `zbus` 6.11.1, including
  both `accesskit_unix` private-bus tests under `dbus-run-session` with
  `EMBLEMWEAVE_ISOLATED_A11Y_TEST=1`.
- `cargo audit --deny yanked`: zero findings.
- OSV-Scanner 2.8.1 (`scan --lockfile Cargo.lock`): "No issues found".
- The GitHub Code Scanning alert remains open until the changed `Cargo.lock`
  is pushed and the OSV-Scanner workflow analyses it; it was not dismissed or
  suppressed locally.

## Resolved: `zbus` 6.11.1 (RUSTSEC-2026-0752)

RUSTSEC-2026-0752 (also GHSA-jpqc-cvpm-8cx4) affects `zbus` 6.x before
6.12.0 (and 5.x before 5.19.3). A service that registers, unregisters or
looks up objects while answering a call can deadlock: the object-tree lock
is held while waiting for an interface, and a method on that interface that
touches the tree waits for the same lock, so the service stops answering
until it is restarted. The OSV-Scanner workflow reported it as Code Scanning
alert #6 on 2027-01-01 and failed that run, as configured with
`fail-on-vuln: true`.

`Cargo.lock` now resolves `zbus` 6.12.0 with `zbus_macros` 6.12.0 and
`zbus_utils` 6.3.0. Only those three lockfile entries changed; the unrelated
`windows-sys` and `getrandom` version unification a full `cargo update`
re-resolution produces was not taken.

### Validation for this update

- Linux (Rust 1.98.1): `cargo metadata --locked` passes and
  `cargo check --locked -p zbus` passes with `zbus` 6.12.0.
- `cargo audit --deny yanked` (cargo-audit 0.23.0): zero findings.
- OSV-Scanner 2.8.1 (`scan --lockfile Cargo.lock`) on the previous lockfile
  reports exactly one medium vulnerability, RUSTSEC-2026-0752 in `zbus`
  6.11.1 fixed by 6.12.0; on the updated lockfile it reports "No issues
  found".
- The GitHub Code Scanning alert remains open until the changed `Cargo.lock`
  is pushed and the OSV-Scanner workflow analyses it; it was not dismissed or
  suppressed locally.

## Re-check triggers

Re-review this page when any of these changes:

- AccessKit publishes an `accesskit_unix` release based on `zbus` 6, or closes
  issue #881;
- an `atspi` release moves to `zbus` 6;
- `eframe` / `egui-winit` updates its `accesskit_winit` requirement.

After the matching upstream upgrade, remove the `[patch.crates-io]` entries
and `vendor/` crates, then re-run `cargo audit --deny yanked`,
`cargo fmt --all -- --check`, the workspace build checks, and the OSV-Scanner
workflow.

## References

- [RUSTSEC-2026-0543 (chrono, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0543)
- [RUSTSEC-2026-0724 (zbus, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0724)
- [RUSTSEC-2026-0740 (zbus, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0740)
- [RUSTSEC-2026-0752 (zbus, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0752)
- [RUSTSEC-2026-0370 (zvariant, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0370)
- [RUSTSEC-2026-0371 (zbus_names, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0371)
- [RUSTSEC-2026-0372 (zvariant_derive, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0372)
- [AccessKit zbus 6 migration issue #881](https://github.com/AccessKit/accesskit/issues/881)
- [rar-reader](https://crates.io/crates/rar-reader)
- [zbus](https://crates.io/crates/zbus)
