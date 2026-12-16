# Local zbus 6 port

Upstream: `accesskit_atspi_common` 0.21.2 from
https://github.com/AccessKit/accesskit (`adapters/atspi-common`), revision
`6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8`.

License: MIT OR Apache-2.0. The upstream `LICENSE-MIT` and `LICENSE-APACHE`
files are kept here.

Moved from standalone `zvariant` to `zbus` 6: `Type`, `Variant` and
`OwnedVariant` come from `zbus::wire`, and the dependency is `zbus` with
`default-features = false`.

See `../README.md` for the full port notes and provenance.
