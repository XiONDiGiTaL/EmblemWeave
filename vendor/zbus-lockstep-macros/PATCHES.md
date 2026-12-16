# Local zbus 6 port

Upstream: `zbus-lockstep-macros` 0.5.2 from
https://github.com/luukvanderduim/zbus-lockstep, revision
`9bda5264dfe1dc7eaa7738f839ff977315c31b84` (crates.io package).

License: MIT. The upstream `LICENSE-MIT` file is kept here.

Uses `zbus_xml` 6 and `zbus` 6; generated test code imports `Type` from
`zbus::wire` instead of standalone `zvariant`.

See `../README.md` for the full port notes and provenance.
