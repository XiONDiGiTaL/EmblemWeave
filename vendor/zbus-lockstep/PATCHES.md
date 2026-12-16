# Local zbus 6 port

Upstream: `zbus-lockstep` 0.5.2 from
https://github.com/luukvanderduim/zbus-lockstep, revision
`9bda5264dfe1dc7eaa7738f839ff977315c31b84` (crates.io package).

License: MIT. The upstream `LICENSE-MIT` file is kept here.

Uses `zbus_xml` 6 and `zbus::wire::Signature`/`Type` instead of standalone
`zvariant`. The XML parser iterator calls take a mutable iterator in
`zbus_xml` 6. The crate's small XML test fixture is kept for its signature
tests.

See `../README.md` for the full port notes and provenance.
