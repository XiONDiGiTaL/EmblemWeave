# Local zbus 6 port

Upstream: `accesskit_unix` 0.24.2 from https://github.com/AccessKit/accesskit
(`adapters/unix`), revision `6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8`.

License: MIT OR Apache-2.0. The upstream `LICENSE-MIT` and `LICENSE-APACHE`
files are kept here.

Moved from `zbus` 5 to `zbus` 6: wire types use `zbus::wire`, the crate uses
the `default-rt`, `proxy` and `service` features, and the private executor
tick loop is removed because zbus 6 drives the runtime. Interface
registration treats `None` as inserted and `Some` as already present.
`emit_cache_signal` passes the cache item directly instead of wrapping it in
`&(body,)`, because zbus 6 adds an extra structure to the signature of a
single-field tuple around a structure. A private-bus registration test is
kept behind the `EMBLEMWEAVE_ISOLATED_A11Y_TEST=1` environment gate.

See `../README.md` for the full port notes and provenance.
