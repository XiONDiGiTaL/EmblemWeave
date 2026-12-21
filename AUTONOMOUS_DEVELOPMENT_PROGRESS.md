# EmblemWeave Autonomous Development Progress

Rolling development log for EmblemWeave, Trinity, and AETHER work. Canonical repository: <https://github.com/XiONDiGiTaL/EmblemWeave>. All commits below use author `XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>` and were pushed without force or history rewrite.

## 2026-12-21 — Release validation accepts prerelease candidates

- **Repository:** `XiONDiGiTaL/EmblemWeave`
- **Development areas:** Windows release packaging, release manifest validation, release CI.
- **Problems identified:**
  - `Release validation` on `721c9a62` failed in the `Packaged Windows release` job because `tools/package_release.ps1` accepted only `major.minor.patch`, while the development tree is `0.1.48-beta.1` and `tools/check_release.py` and the Linux packagers already accept `major.minor.patch-prerelease`.
  - `tools/release_manifest.py` had the same `major.minor.patch`-only version guard, which would reject the per-file manifest for a prerelease archive after the packager guard was fixed.
  - The validation workflow called `package_release.ps1` without `-Candidate`. A development version is ahead of the public pointers in `docs/release.json`, so strict packaging fails even when the local version guard accepts the prerelease version; the release workflow already uses `-Candidate` for dry-run candidates.
- **Implementation completed:**
  - `tools/package_release.ps1` now accepts the semver prerelease form in its local path-safety guard, matching `tools/check_release.py`.
  - `tools/release_manifest.py` now reuses `check_release.SEMVER` as its version guard instead of keeping a third independent version regex, and reports both accepted forms in its error message.
  - `.github/workflows/release-validation.yml` compares the `Cargo.toml` version with `docs/release.json` and passes `-Candidate` when the tree is packing an unreleased development version, matching release dry-run behavior.
  - `tools/tests/test_release_validation.py` adds prerelease manifest round-trip coverage, malformed-version rejection, parity checks across the PowerShell guard and both Python semver guards, and a workflow candidate-mode regression check.
  - Audit follow-up: shared the Python semver owner and extended the parity test to cover `check_release.SEMVER`; the auditor also verified a synthetic `0.1.48-beta.1` archive through `release_manifest.py create`/`verify` and `release_sums.py finalize`. Untracked local files (`EMBLEMWEAVE_CANONICAL_DOCS_CORRECTION.patch`, `EMBLEMWEAVE_MIRROR_SYNCHRONIZATION_REPORT.md`, `EmblemWeave_AppImage_Catalog_PR13993_Resolution_Report.txt`) were preserved and not committed.
  - This tracking file was restored after upstream `b780760a` removed the initial copy, as required by the development-program instructions; the code fix remains in `6070b932`.
- **Commits:**

| Commit | Message | Summary |
| --- | --- | --- |
| `6070b93262608e6a4b7434964e59e94f4e55c2cb` | `fix(release): package prerelease candidates in release validation` | Accepts prerelease semver in the Windows packager and manifest, selects candidate mode for development versions in release validation, and adds regression tests. |
| `20094092378fe9a9046d95cbeb7c415fa6ba1121` | `docs(progress): record prerelease release-validation fix` | Records this increment, the local tests and the then-pending CI check. |

- **Tests executed:**
  - `python3 -m py_compile tools/*.py` — **exit 0**.
  - `python3 -m unittest discover -s tools/tests -v` — **136 tests OK**.
  - `python3 tools/check_release.py` — published pointers agree on `0.1.47`; `0.1.48-beta.1` is unreleased development.
  - `python3 tools/check_release.py --version 0.1.48-beta.1 --candidate` — candidate is packable with the public `0.1.47` pointers unchanged.
  - Workflow YAML parse (PyYAML) — passed; `git diff --check` — clean; commit author verified `XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`.
- **Build and CI results:**
  - **Commit `20094092`:** `Release validation` succeeded. The Python job passed compile, all 136 release-validation tests, harness tests, shader-cache validator tests and checked-in release pointers. The `Packaged Windows release` job built and validated the real `0.1.48-beta.1` candidate zip: candidate metadata was accepted, the extracted zip configured, `manifest version: 0.1.48-beta.1` matched the launcher file version, all 2,071 manifest files matched, and the packaged `--print-requirements` smoke test passed with 0 warnings. `Actionlint`, `Gitleaks`, `OSV-Scanner`, `Mirror`, `Mirror to Disroot`, `Launcher Rust tests`, `PRØTOCOL Push Analysis`, `Release Drafter` and pages succeeded.
  - The first Linux `Native runtime link check and tests` run on `20094092` timed out in `write_watch_linux.high_heap_pages_above_4gib_are_tracked_and_retired`; local runs passed 3/3 twice. An upstream contributor then merged PR #184 (`b2f388a8`, `6388f34a`), removing the duplicate worker start flag that could overwrite an early stop request and hang `pthread_join`; `6388f34a`'s `Engine Windows` and `Launcher tests` runs succeeded, and `ff43a4d8`'s Linux run passed all jobs, including `Native runtime link check and tests` and `Launcher and engine shared-cheats contention`.
  - Upstream also merged `b780760a` (removing this tracker), PR #184 (`6388f34a`) and PR #182 (`5a9c8108`, `ff43a4d8`, allowing packed games prepared by beta releases). Local `main` was fast-forwarded to `ff43a4d8`; all triggered `ff43a4d8` workflows passed (`Linux native build checks`, `Lint`, `Launcher Rust tests`, `Gitleaks`, `OSV-Scanner`, `Mirror`, `Mirror to Disroot`, `PRØTOCOL Push Analysis`, `Release Drafter`, pages). Disroot was verified at `ff43a4d8` before this docs-only update was pushed.
- **Live runtime results:** No interactive gameplay validation was performed; this increment changes release tooling only. No performance measurements are applicable.
- **Remaining limitations and blockers:**
  - The PowerShell/.NET path cannot run in this Linux environment (no `pwsh` or Windows runtime); GitHub Actions Windows validation is the end-to-end check, and it passed on `20094092`.
  - `.github/workflows/release.yml` still does not pass `-Candidate` for a non-dry-run prerelease tag, so publishing a prerelease through the full release workflow remains unsupported; this change fixes the validation job for the current development tree.
  - Prior external blockers remain: Issue #177 live validation needs a completed-route isolated save and verified progression mapping; GitLab/GitGud/GitFlic/SourceCraft mirror credentials are unavailable.
- **Next development priorities:**
  1. Verify the latest pushed `main` workflows and Disroot synchronization after this progress update.
  2. Resume Issue #177 runtime validation when an isolated completed-route save and verified progression mapping are available.
  3. Keep the prerelease release-tooling path covered if the full release workflow later needs to publish prerelease tags directly.
