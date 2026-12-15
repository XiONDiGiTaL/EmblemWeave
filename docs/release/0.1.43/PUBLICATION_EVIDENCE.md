# EmblemWeave 0.1.43 publication evidence

Recorded 2026-11-28T21:57Z. This is a documentation record only: the `v0.1.43` tag and published assets
were not changed.

## Release

| Item | Value |
| --- | --- |
| Release page | <https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.43> |
| Windows asset | <https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.43/EmblemWeave-v0.1.43-windows-x64.zip> |
| Tag | `v0.1.43` -> `1795863d442d5df6606cc144a52405e41ab1bbe8` |
| Created / published | 2026-11-28T21:24:48Z / 2026-11-28T21:33:37Z |
| State | Public, not a draft, not a prerelease |
| Release workflow | Run `46192209867`; completed 2026-11-28T21:43:27Z; all six jobs succeeded |

`main` was `bdea3419b52185820fe688253a85f50b3aadaa0a` at verification time. That is the docs-only #117
wording correction after the tag; the tag was not moved. `main` then advanced by this evidence-only
commit; the tag and assets were not changed.

## Published assets

| Asset | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.43-windows-x64.zip` | 99,543,136 | `8e4f2783f3567331f7731622c970de9e67a6220c975f77ed3b0aa5e08c342162` |
| `EmblemWeave-v0.1.43-shader-translator-linux-x64.tar.gz` | 34,134,698 | `46f18c91dd00554917ce1b034d3e24bcbe1b358700aa44069806bd77116d880d` |
| `release-manifest.json` | 409,631 | `65decc92bd7216bee7d72bb3c58ba69307dc747bb7a41fb4b223921505bd3b7f` |
| `SHA256SUMS` | 311 | `9b76b14b7ad7dd6372d59e5646f705e34356e5445b68056f96920cba50428ba6` |

`SHA256SUMS` pins the zip, Linux tarball and release manifest. The public zip was downloaded and measured
at 2026-11-28T21:44Z; its SHA-256 matched the published checksum. The downloaded zip was extracted into a
temporary folder and `EmblemWeave.exe --page saves --screenshot` exited 0 with a 1440x900 PNG. The live installation was not used.

## Live surfaces

| Surface | URL | Verified |
| --- | --- | --- |
| Site | <https://xiondigital.net/EmblemWeave/> | HTTP 200; version `v0.1.43`; download points at the v0.1.43 zip |
| Site metadata | <https://xiondigital.net/EmblemWeave/release.json> | Version/tag `0.1.43`/`v0.1.43`; SHA-256 `7d62a1290c1994ca70b5ec2a9ec18660dc6760dd555be90573aa7816946a6530` |
| Fallback | <https://emblemweave.xiondigital.workers.dev/> | HTTP 200; page says 0.1.43; index SHA-256 `cfad4ba524b17f1ff39fc5129b4bd9fa0ec881c46cef6314e74503f3926be037` |
| Fallback metadata | <https://emblemweave.xiondigital.workers.dev/release.json> | HTTP 200; same version/tag and SHA-256 as the site metadata |

Live surface checks ran 2026-11-28T21:57:21Z-21:57:28Z. The fallback's deliberately missing path returned
404. The site HTML is served through Cloudflare, which injects a bot-challenge script; apart from that
injection the page matches `main`. Site CSS, JS and logo returned 200 in the same publication check.

## Mirrors

At verification time (2026-11-28T21:57Z):

| Remote | `main` | `v0.1.43` tag |
| --- | --- | --- |
| GitHub (`origin`) | `bdea3419b52185820fe688253a85f50b3aadaa0a` | `1795863d442d5df6606cc144a52405e41ab1bbe8` |
| GitLab | `bdea3419b52185820fe688253a85f50b3aadaa0a` | `1795863d442d5df6606cc144a52405e41ab1bbe8` |
| GitGud | `bdea3419b52185820fe688253a85f50b3aadaa0a` | `1795863d442d5df6606cc144a52405e41ab1bbe8` |

At `bdea3419`, the README blob was `7050f7a9e0c5059986554c58b6fe6cb52991cc3c27291c46f9b363d6024ff7bb`
on all three mains; `docs/release.json` was `7d62a129…` on all three. Mirror refs were checked at
2026-11-28T21:57Z.

## Notes

- The live release page carries the packaged-changelog note: the zip's changelog predates the docs-only
  #117 wording correction, so the live release notes are authoritative.
- **#117 remains Candidate.** The four-character switch tests passed, but the replay chapter-select
  back-out is still untested.
- **#79 Report C remains unresolved**; no route-completed save -> restart -> Continue session was captured.
- No issue comments, labels or statuses were changed by this record.
- The tag and assets were not rebuilt, replaced or moved.
