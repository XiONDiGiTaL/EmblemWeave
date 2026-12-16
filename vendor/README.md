# Vendored Linux accessibility crates

These seven crates are local ports of the exact crates.io versions that
`eframe` 0.38 uses on Linux, moved from `zbus` 5 to `zbus` 6 so the build no
longer pulls the unmaintained standalone `zvariant`, `zvariant_derive` and
`zbus_names` crates. `zbus` 6 includes those wire types, names and derive
macros in the `zbus` crate itself.

| Crate | Version | Upstream source | Upstream revision |
| --- | --- | --- | --- |
| `accesskit_unix` | 0.24.2 | https://github.com/AccessKit/accesskit (`adapters/unix`) | `6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8` |
| `accesskit_atspi_common` | 0.21.2 | https://github.com/AccessKit/accesskit (`adapters/atspi-common`) | `6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8` |
| `atspi` | 0.29.0 | https://github.com/odilia-app/atspi (`atspi`) | `f486755b9bf993613f63a779133aafc54925004a` |
| `atspi-common` | 0.13.0 | https://github.com/odilia-app/atspi (`atspi-common`) | `f486755b9bf993613f63a779133aafc54925004a` |
| `atspi-proxies` | 0.13.0 | https://github.com/odilia-app/atspi (`atspi-proxies`) | `f486755b9bf993613f63a779133aafc54925004a` |
| `zbus-lockstep` | 0.5.2 | https://github.com/luukvanderduim/zbus-lockstep | `9bda5264dfe1dc7eaa7738f839ff977315c31b84` |
| `zbus-lockstep-macros` | 0.5.2 | https://github.com/luukvanderduim/zbus-lockstep | `9bda5264dfe1dc7eaa7738f839ff977315c31b84` |

The local changes follow the zbus 6 compatibility port published in
`axxa-dev/Peersus` at commit `bb7847d5ab92d108df631893f77f8b318235b7cb`
(`vendor/`), with these corrections:

- In `atspi-proxies`, the `Value` interface error name stays `"Value"`
  instead of the accidental `"Variant"` rename.
- In `accesskit_unix`, `emit_cache_signal` passes the cache item directly as
  the signal body. A one-element tuple around a structure adds an extra
  structure to the signature in zbus 6.
- In `atspi-common`, the Qt event tests pass the event body directly for the
  same reason.
- The private-bus registration test gate variable is
  `EMBLEMWEAVE_ISOLATED_A11Y_TEST`.

Main changes:

- Use `zbus::wire` types, names, serialization and `#[zbus(signature = ...)]`
  instead of the standalone `zvariant` and `zbus_names` crates.
- Use `zbus` 6 runtime features (`default-rt`, `proxy`, `service`) instead of
  `async-io`.
- Replace removed `deserialize_unchecked` calls with
  `deserialize_ignore_signature`.
- Drop the private connection tick loop in `accesskit_unix`, because zbus 6
  drives the selected runtime itself.
- Use `zbus_xml` 6 in `zbus-lockstep` and `zbus-lockstep-macros`.
- Consolidate the zbus/bus/name/wire error conversion in `atspi-common`.

Upstream license files remain beside each crate: `MIT OR Apache-2.0` for the
AccessKit crates, `Apache-2.0 OR MIT` for the atspi crates, and `MIT` for the
zbus-lockstep crates. `accesskit_unix` and `accesskit_atspi_common` publish
without duplicate license files, so the upstream `LICENSE-APACHE` and
`LICENSE-MIT` texts are kept there.

`[patch.crates-io]` in the workspace `Cargo.toml` selects these paths. The
crates are excluded from the workspace member list so their manifests stay
independent. Remove a patch when the matching upstream release uses `zbus` 6.
