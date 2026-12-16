# Local zbus 6 port

Upstream: `atspi` 0.29.0 from https://github.com/odilia-app/atspi (`atspi`),
revision `f486755b9bf993613f63a779133aafc54925004a`.

License: Apache-2.0 OR MIT. The upstream `LICENSE-APACHE2.txt` and
`LICENSE-MIT.txt` files are kept here.

The manifest now uses `zbus` 6 with the `default-rt`, `proxy` and `service`
features. The crate source is unchanged; the atspi dependencies it uses are
patched beside it.

See `../README.md` for the full port notes and provenance.
