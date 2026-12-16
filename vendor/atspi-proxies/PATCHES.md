# Local zbus 6 port

Upstream: `atspi-proxies` 0.13.0 from https://github.com/odilia-app/atspi
(`atspi-proxies`), revision `f486755b9bf993613f63a779133aafc54925004a`.

License: Apache-2.0 OR MIT. The upstream `LICENSE-APACHE2.txt` and
`LICENSE-MIT.txt` files are kept here.

Moved from standalone `zvariant` to `zbus` 6: proxy types use `zbus::wire`,
`destination` and `path` builder calls no longer return a result, and the
`Value` proxy error text stays `"Value"` rather than being renamed with the
wire type.

See `../README.md` for the full port notes and provenance.
