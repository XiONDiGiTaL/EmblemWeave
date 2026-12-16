# Local zbus 6 port

Upstream: `atspi-common` 0.13.0 from https://github.com/odilia-app/atspi
(`atspi-common`), revision `f486755b9bf993613f63a779133aafc54925004a`.

License: Apache-2.0 OR MIT. The upstream `LICENSE-APACHE2.txt` and
`LICENSE-MIT.txt` files are kept here.

Moved from standalone `zvariant`/`zbus_names` to `zbus` 6: wire types and
names use `zbus::wire` and `zbus::names`; `#[zbus(signature = ...)]` replaces
the old attributes; serialized contexts use `Context::new`; message bodies
use `deserialize_ignore_signature`; and the zbus error conversion consolidates
name, wire and connection failures into the existing `AtspiError` categories.
The Qt event tests pass `&qt` instead of `&(qt,)` so the message body keeps
the single `(siiv(so))` structure signature under zbus 6.

See `../README.md` for the full port notes and provenance.
