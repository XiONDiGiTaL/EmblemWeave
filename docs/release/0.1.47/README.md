# EmblemWeave 0.1.47 — release record

> **Published 2026-12-14:** <https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.47>. The tag points at
> `91fc8e19fad1124e5998a61f82e048889241ee11`, the revision both archives were built from. Six assets: both packages,
> `release-manifest-linux.json`, `manifest.json`, `release-manifest.json` and `SHA256SUMS`. `docs/release.json`, the
> site and the fallback page name 0.1.47, and the steps at the bottom of this page record what was run.

Both packages were built from the same source revision,
`91fc8e19fad1124e5998a61f82e048889241ee11` (`build(linux): keep engine logs out of the native archive` on `main`), and
each one's manifest names it: `tools/package_linux.py --commit` for Linux, `tools/package_release.ps1` for Windows.

## Assets

| File | Size | SHA-256 | Built by |
| --- | --- | --- | --- |
| `EmblemWeave-v0.1.47-windows-x64.zip` | 110,416,534 | `c00ad2369689cdd204a78cb242acf0721d5a0050ed9b23dafb3d4af33a77b849` | `release.yml` dry run 49247726813 on `windows-latest`, 2020 files |
| `EmblemWeave-v0.1.47-linux-x64.tar.gz` | 210,525,300 | `2571c100c23c909a5ab21396bf2d531950352f28bde4c6f2b535b4d88a554c83` | `tools/package_linux.py --native` on the test machine, 1849 files |
| `release-manifest-linux.json` | 745 | — | written by the Linux packager, names the archive, its hash and its commit |
| `manifest.json`, `release-manifest.json` | 529 / 433,092 | — | written by the Windows packager (`candidate: true`) |

`SHA256SUMS` beside them holds both archive lines and was checked with `sha256sum -c` after the files were moved into
place. The release workflow sums every uploaded asset again at publish time.

**What the Windows zip holds:** `EmblemWeave.exe` (29,287,936 bytes), `LICENSE`, `README.md`, `portable.txt`,
`recomplauncher.json`, `docs/`, `tools/`, `upscalers/` and the engine sources under `engine/fefw-recomp/` including the
prebuilt shader translator `tools/shaders/prebuilt/win-x64/spirv_harness.exe`. It carries no built engine binary: the
player builds it once with **Build the game**, as every Windows release does. No `.git`, `target`, `.env` or
credential file is in it.

**What the Linux archive holds:** the native `EmblemWeave` launcher (39,339,864 bytes, mode 755), the native engine
`engine/fefw-recomp/game-build/fefw/build/release/fefw` (194,400,816 bytes, mode 755) with its `fonts/`, the engine
sources and lifter the in-place rebuild needs, the shader translator for linux-x64, the four offline lifter wheels
(capstone, lz4, zbic, zstandard for CPython 3.14), the desktop icon set and installer, and `docs/`. The 18 `*.log`
files a worked-in checkout carried were excluded after they were found in the first build of the archive; 0 remain.

## What is verified, and what is not

| | |
| --- | --- |
| Native Linux engine build | **Built and run.** Clean build dir, clang 23.1.7 / cmake 4.5.1 / ninja 1.13.2, 669 steps, 194 MB ELF. |
| Native Linux launch and rendering | **Run.** First frame 3.5 s, "startup ready" 6.0 s, 1280x720 fifo, audio up at 48 kHz (REV16), no engine error line. |
| Linux title-scene performance | **Measured.** 120 one-second samples: mean 19.8 fps, min 17.5, GPU 11–13 %, RSS 3.07 GB flat. Not gameplay. |
| Interactive Linux gameplay | **Verified earlier, on 2026-12-12.** A native play session reached the opening cutscenes, the character creator and the tutorial battle at 60 fps, with correct picture, 48 kHz audio, 0 dropped voices and saves written and read back ([LINUX_PORT_STATUS.md](../../LINUX_PORT_STATUS.md#2026-12-12--arch-linux-desktop-native-build-first-real-frames-and-the-host-import-limit)). Not repeated on the candidate revision: the 2026-12-14 machine cannot inject input. |
| Code mods on native Linux | **Blocked.** A Windows code-mod DLL cannot load into the native runtime; 12 of the 14 inventory mods are code mods. |
| Linux package standalone | **Run.** Extracted to an empty folder with its own data root, `--play` reported `result=pass`, first frames at 6 s, cheat write and restore 0 → 999 → 0. |
| Windows launcher tests and engine gate | **CI.** `cargo test -p emblemweave` green on `windows-latest`; `Build fefw.exe with ASTC2BC7` green. |
| Windows package | **Built and verified in CI.** The zip's own configure check (`-RequireConfigureCheck`) ran in the dry run. |
| Windows gameplay | **Verified earlier, on 2026-12-09/10.** Battle maps, the F1 Cheats tab and the two unit-cheat fixes were exercised in live Windows battles, with screenshots and logs in [RELEASE_VERIFICATION.md](../../evidence/0.1.47/RELEASE_VERIFICATION.md). Not repeated on the candidate revision: no Windows host was available for this pass, so its Windows evidence is CI only. |
| Issues #151 and #76 | **Open.** See the known-issue section of the [changelog](../../changelog/0.1.47.md). |

Commands, logs and the raw numbers are in
[evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md](../../evidence/0.1.47/NATIVE_LINUX_0147_VALIDATION.md). §3.3 of
that page names the earlier gameplay records on both platforms and what they do and do not cover.

## Release checks run on 2026-12-14

| Check | Result | Evidence |
| --- | --- | --- |
| CI on the candidate revision | **Pass.** Five runs on `59ce75c9` concluded `success`: `Launcher Rust tests`; `Linux native build checks` (six jobs: launcher, runtime, POSIX self-test, recompiler/ABI, native game stub link, archive checks); `Mirror`; `Mirror to Disroot`; `pages build and deployment`. | workflow runs `49250795266`, `49250795315`, `49250795325`, `49250795309`, `49250793838` |
| Archives and checksums | **Pass.** `sha256sum -c SHA256SUMS` reports `OK` for both archives; sizes and file counts are the ones in the table above. | `/home/xiondigital/ew-0147/pkg-0147/` |
| Both packages from one source revision | **Pass.** The Linux manifest and the Windows `manifest.json` both name `91fc8e19`, and `git diff 91fc8e19..59ce75c9` changes only `docs/ISSUE_151.md`, `docs/changelog/0.1.47.md` and this page, so the archives carry the candidate's code. | `git diff --stat 91fc8e19..59ce75c9` |
| Code mods on native Linux | **Blocked, and documented as such.** The native runtime refuses a Windows code-mod DLL by name and leaves the mod listed but inert, so 12 of the 14 inventory mods cannot run there. The limit is in the changelog, [MOD_COMPATIBILITY.md](../../MOD_COMPATIBILITY.md#native-linux), [LINUX.md](../../LINUX.md) and the validation page. | `runtime/src/services/mods_dll.cpp`, `NATIVE_LINUX_0147_VALIDATION.md` §4 |
| Mirrors (source parity) | **Mixed.** Disroot is at `59ce75c9`, the same commit as `origin/main`. GitLab and GitGud are at `7711bdf1` (2026-12-03). The `sourcecraft` and `gitflic` jobs report success while doing nothing, because their SSH secrets are not set; GitLab has no job in `mirror.yml`. | `git ls-remote` on each remote; `.github/workflows/mirror.yml` |
| Public website and fallback | **Updated to 0.1.47 after publication.** `https://xiondigital.net/EmblemWeave/` serves `v0.1.47`, `release 0.1.47` and both download links; `/EmblemWeave/release.json` names `v0.1.47`. `https://emblemweave.xiondigital.workers.dev/` (Worker version 12) serves the same 0.1.47 page and `release.json`, and a missing path still returns 404. | live HTTP GETs after the publish, 2026-12-14 |
| Tag and release | **Published.** `v0.1.47` is a tag on `91fc8e19`; release `481543796` is public (`draft: false`, `prerelease: false`) with six assets whose sizes and GitHub digests match the prepared files, and both archives were downloaded again and hashed. | GitHub API and asset downloads, 2026-12-14 |

## Where the assets are

`/home/xiondigital/ew-0147/pkg-0147/` on the build machine holds both archives, both manifests and `SHA256SUMS`. The
Windows zip also exists as the `windows-package` artifact of workflow run 49247726813 and can be re-downloaded with
`gh run download`.

## How it was published

1. **Release and assets, through the API.** `POST /releases` created the release as a draft on `v0.1.47` at
   `91fc8e19`, with notes composed from [the changelog](../../changelog/0.1.47.md) plus install steps and hashes for
   both packages. The six files were then uploaded, downloaded again from the draft, compared byte for byte with the
   prepared files, and checked against the published `SHA256SUMS`; only then was the draft made public. The public
   download URLs answer 200 with the sizes above.
2. **Why not the tag-triggered `release.yml` path.** Publishing a draft creates the tag, and GitHub then fired a
   `Release` workflow for `v0.1.47`; that run was cancelled (run `49277073152`). Its `publish` job compares
   `release-manifest-linux.json` with `git rev-parse HEAD` at the tag, and this pair's manifest names launcher commit
   `f2148c76`, so the manifest check would have failed on a correct archive. The run would also have rebuilt the
   Windows zip instead of uploading the verified one. Neither happened, and the assets are the prepared files.
3. **Site.** `docs/index.html` and `docs/release.json` were stamped for 0.1.47 in the commit that followed, so the
   Pages deploy served them; that commit is `3051c0a5` on `main`. The page gained a Linux download button beside the
   Windows one, which it did not have before, and `tools/check_release.py --version 0.1.47` passes.
4. **Fallback.** `fallback/index.html` and `fallback/release.json` were deployed to the `emblemweave` Worker as
   version 12 (compatibility date 2026-11-01, `html_handling: auto-trailing-slash`, `not_found_handling: none`, the
   same settings as version 11).
5. **Mirrors.** Disroot is at `3051c0a5` with `v0.1.47`. GitLab and GitGud stay at `7711bdf1` (2026-12-03): GitLab
   has no job in `mirror.yml`, and the GitGud job logs `GitGud mirror not configured` because `GITGUD_TOKEN` is not
   an Actions secret. The `sourcecraft` and `gitflic` jobs log the same warning for `SOURCECRAFT_SSH_KEY` and
   `GITFLIC_SSH_KEY` and exit 0 without transferring anything. Those four remain behind until their credentials are
   added; that is a configuration task, not a packaging one, and none of them blocks this release.
