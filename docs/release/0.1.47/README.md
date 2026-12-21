# EmblemWeave 0.1.47

**Published 2026-12-14:** <https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.47>

Both packages were built from the same source revision, `91fc8e19fad1124e5998a61f82e048889241ee11`; each package manifest names it.

## Assets

| File | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `EmblemWeave-v0.1.47-windows-x64.zip` | 110,416,534 | `c00ad2369689cdd204a78cb242acf0721d5a0050ed9b23dafb3d4af33a77b849` |
| `EmblemWeave-v0.1.47-linux-x64.tar.gz` | 210,525,300 | `2571c100c23c909a5ab21396bf2d531950352f28bde4c6f2b535b4d88a554c83` |
| `release-manifest-linux.json` | 745 | see release |
| `manifest.json` | 529 | see release |
| `release-manifest.json` | 433,092 | see release |

`SHA256SUMS` beside them holds both archive lines.

**Windows zip:** `EmblemWeave.exe`, `LICENSE`, `README.md`, `portable.txt`, `recomplauncher.json`, `docs/`, `tools/`,
`upscalers/` and the engine sources under `engine/fefw-recomp/`, including the prebuilt shader translator
`tools/shaders/prebuilt/win-x64/spirv_harness.exe`. It carries no built engine binary: the player builds it once with
**Build the game**. No `.git`, `target`, `.env` or credential file is in it.

**Linux archive:** the native `EmblemWeave` launcher, the native engine `fefw` with its fonts, the engine sources and
lifter needed for an in-place rebuild, the shader translator for linux-x64, the offline lifter wheels (capstone, lz4,
zbic and zstandard for CPython 3.14), the desktop icon set and installer, and `docs/`. It contains no log files.

## Verification and limits

- The Windows package was built and configure-checked in CI; the launcher tests and the engine build check passed on
  `windows-latest`.
- The native Linux engine was built, launched and measured on a title scene. The launcher `--play` probe, package
  checks, CI results and raw measurements are in
  [NATIVE_LINUX_0147_VALIDATION.md](../../evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md).
- Interactive gameplay was verified before the candidate check on Windows (2026-12-09/10) and native Linux
  (2026-12-12). It was not repeated for the candidate revision. See
  [RELEASE_VERIFICATION.md](../../evidence/0.1.47/RELEASE_VERIFICATION.md),
  [NATIVE_LINUX_GAMEPLAY_EVIDENCE.md](../../evidence/0.1.47/NATIVE_LINUX_GAMEPLAY_EVIDENCE.md) and
  [LINUX_PORT_STATUS.md](../../LINUX_PORT_STATUS.md).
- Windows code mods cannot load into the native Linux runtime; 12 of the 14 inventory mods are code mods. See
  [MOD_COMPATIBILITY.md](../../MOD_COMPATIBILITY.md#native-linux) and [LINUX.md](../../LINUX.md).
- Known issues #151 and #76 remain open; see the [0.1.47 changelog](../../changelog/0.1.47.md).
