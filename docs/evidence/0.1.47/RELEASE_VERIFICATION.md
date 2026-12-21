# EmblemWeave 0.1.47: release verification summary

**Release:** 0.1.47, published 2026-12-14  
**Tag commit:** `91fc8e19fad1124e5998a61f82e048889241ee11`  
**Scope:** release artifact integrity, selected gameplay checks, and native Linux validation.

This page is a concise record of the evidence retained for the 0.1.47 release. It does not claim that every feature,
platform, mod or game scenario was exhaustively tested.

## Release artifacts

Both Windows and Linux packages were published from the same source revision. The published asset hashes and CI
workflow results are recorded in the [0.1.47 release record](../../release/0.1.47/README.md).

## Selected gameplay verification

The Windows gameplay pass recorded on 2026-12-10 verified two cheat behaviors after their fixes:

- **Set Level 10:** one click produced one write. Six clicks produced six writes, correcting the earlier repeated-per-frame behavior.
- **Infinite HP:** enabling the hold showed 999 HP; disabling it restored the unit's recorded 53/53 HP.

These checks verify those specific actions in the tested battle scenario. They do not establish that every cheat,
unit layout, chapter, or game update behaves identically.

The screenshots for the cheat and Save Editor interfaces remain in
[the cheat evidence images](../cheats/) and [the Save Editor screenshots](../save-editor/).

## Native Linux validation

The 0.1.47 Linux validation record covers the native launcher, engine build, runtime startup, Vulkan presentation,
gameplay observations, package checks and explicit untested areas:

- [Native Linux validation record](NATIVE_LINUX_0147_VALIDATION.md)
- [Native Linux gameplay evidence](NATIVE_LINUX_GAMEPLAY_EVIDENCE.md)

A native Linux desktop gameplay run is not Steam Deck validation. Native Linux `.so` mod loading is not proof that
every third-party mod works in a real gameplay session. Windows DLL code mods are not supported by the native Linux
runtime.

## Validation boundaries

- A passing unit test or build does not prove the corresponding feature works in a live game.
- Save Editor file round-tripping does not prove that every edited save loads or that every progression value is valid.
- Steam Deck hardware and Game Mode require separate testing.
- A/V lip-sync and long-session drift require explicit measurements.
- No general FPS uplift or cross-vendor performance claim is made by this release record.

For current support status, see [Linux status](../../LINUX_PORT_STATUS.md), [Cheat System](../../CHEAT_SYSTEM.md),
and [Save Editor](../../SAVE_EDITOR.md).
