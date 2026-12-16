# Dependency maintenance advisories

Date checked: 2026-12-16

Scope: the RustSec/OSV unmaintained-crate notices reported on `Cargo.lock`, and
the dependency changes that could remove them. This is a maintenance review,
not a vulnerability report.

## Summary

Three entries remain. All three are informational `unmaintained` notices from
the Linux accessibility stack. None names a known vulnerability, and none has a
patched standalone release.

| Advisory | Crate | Locked | Enters through | Built on | Fixed version |
| --- | --- | --- | --- | --- | --- |
| RUSTSEC-2026-0370 | `zvariant` | 5.15.1 | `zbus` 5.19.0 (Linux accessibility) | Linux only | None; merged into `zbus` 6.0.0 |
| RUSTSEC-2026-0371 | `zbus_names` | 4.3.5 | `zbus` 5.19.0 (Linux accessibility) | Linux only | None; merged into `zbus` 6.0.0 |
| RUSTSEC-2026-0372 | `zvariant_derive` | 5.15.1 | `zvariant` 5.15.1 (Linux accessibility) | Linux only | None; merged into `zbus` 6.0.0 |

The fourth notice found on 2026-12-16, RUSTSEC-2026-0543 (`chrono` 0.4.46
through `rars` 0.13.4 on Windows), was removed from the build and the lockfile
by replacing `rars` with `rar-reader`. It is fixed once this change is on
`main`.

`Cargo.lock` includes dependencies for every target, so `cargo audit` and
OSV-Scanner see all three on both platforms even though the Windows build does
not compile the `zbus` crates. The alerts stay open and visible; they are not
dismissed or suppressed.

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

## `zvariant`, `zvariant_derive` and `zbus_names` through AccessKit (Linux)

Dependency path:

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

The three crates were merged into `zbus` 6.0.0 (latest 6.6.0). Standalone
releases have no patched version.

What was checked:

- Latest `accesskit_unix` is 0.24.2 (2026-12-06); it still depends on
  `atspi ^0.29` and `zbus ^5.19`.
- Latest `atspi` is 0.30.0 (2026-05-06); `atspi` 0.30 and `atspi-common` 0.14
  still depend on `zbus ^5.5` and `zvariant ^5.2` / `zbus_names ^4.1.1`.
- Latest `eframe` and `egui-winit` are 0.38.1 (2026-12-15); `egui-winit` still
  depends on `accesskit_winit ^0.34.2`, which selects `accesskit_unix` 0.24.2 on
  Linux. A patch-version update does not change this chain.
- AccessKit tracks the `zbus` 6 migration in open issue
  [AccessKit/accesskit#881](https://github.com/AccessKit/accesskit/issues/881)
  (opened 2026-12-01). No release with that migration exists yet.
- **Removing the `accesskit` feature from `eframe`:** a temporary manifest with
  the same `eframe` features minus `accesskit` resolved without
  `accesskit_unix`, `atspi`, `zbus`, `zvariant`, `zvariant_derive` or
  `zbus_names`. This is technically possible, but it removes the AccessKit
  winit adapter, so Windows UI Automation and Linux AT-SPI screen-reader
  support stop receiving UI updates. The launcher deliberately enables
  `accesskit` for that support, so this is not a compatible removal.
- Making `accesskit` Windows-only would still remove Linux screen-reader
  support and is not a clean cross-platform fix.
- Vendoring or locally patching `accesskit_unix`, `accesskit_atspi_common` and
  the `atspi` crates onto `zbus` 6 would clear the alerts, but it requires
  carrying a multi-crate breaking fork. It is not adopted while an upstream
  migration is pending.

**Upstream blockers:**

1. `accesskit_unix` / `accesskit_atspi_common` must move to `zbus` 6.
2. The `atspi` crates they depend on must move to `zbus` 6 and replace the
   standalone `zvariant` / `zbus_names` namespaces.
3. `egui-winit` / `eframe` must pick up those releases.

## Re-check triggers

Re-review this page when any of these changes:

- AccessKit publishes an `accesskit_unix` release based on `zbus` 6, or closes
  issue #881;
- an `atspi` release moves to `zbus` 6;
- `eframe` / `egui-winit` updates its `accesskit_winit` requirement.

After the matching upgrade, remove the affected comments and re-run
`cargo audit --deny yanked`, `cargo fmt --all -- --check`, the workspace build
checks, and the OSV-Scanner workflow.

## References

- [RUSTSEC-2026-0543 (chrono, resolved)](https://rustsec.org/advisories/RUSTSEC-2026-0543)
- [RUSTSEC-2026-0370 (zvariant)](https://rustsec.org/advisories/RUSTSEC-2026-0370)
- [RUSTSEC-2026-0371 (zbus_names)](https://rustsec.org/advisories/RUSTSEC-2026-0371)
- [RUSTSEC-2026-0372 (zvariant_derive)](https://rustsec.org/advisories/RUSTSEC-2026-0372)
- [AccessKit zbus 6 migration issue #881](https://github.com/AccessKit/accesskit/issues/881)
- [rar-reader](https://crates.io/crates/rar-reader)
- [zbus](https://crates.io/crates/zbus)
