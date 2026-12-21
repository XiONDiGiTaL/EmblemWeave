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
- **Commits:**

| Commit | Message | Summary |
| --- | --- | --- |
| `6070b93262608e6a4b7434964e59e94f4e55c2cb` | `fix(release): package prerelease candidates in release validation` | Accepts prerelease semver in the Windows packager and manifest, selects candidate mode for development versions in release validation, and adds regression tests. |

- **Tests executed:**
  - `python3 -m py_compile tools/*.py` — **exit 0**.
  - `python3 -m unittest discover -s tools/tests -v` — **136 tests OK**.
  - `python3 tools/check_release.py` — published pointers agree on `0.1.47`; `0.1.48-beta.1` is unreleased development.
  - `python3 tools/check_release.py --version 0.1.48-beta.1 --candidate` — candidate is packable with the public `0.1.47` pointers unchanged.
  - Workflow YAML parse (PyYAML) — passed; `git diff --check` — clean; commit author verified `XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`.
- **Build and CI results:**
  - Pending GitHub Actions results for `6070b93262608e6a4b7434964e59e94f4e55c2cb`, including the Windows `Packaged Windows release` job.
- **Live runtime results:** No interactive gameplay validation was performed; this increment changes release tooling only. No performance measurements are applicable.
- **Remaining limitations and blockers:**
  - The PowerShell/.NET path and the Windows `Packaged Windows release` job cannot run in this Linux environment (no `pwsh` or Windows runtime); GitHub Actions Windows validation is the end-to-end check after push.
  - `.github/workflows/release.yml` still does not pass `-Candidate` for a non-dry-run prerelease tag, so publishing a prerelease through the full release workflow remains unsupported; this change only fixes the validation job for the current development tree.
  - Prior external blockers remain: Issue #177 live validation needs a completed-route isolated save and verified progression mapping; GitLab/GitGud/GitFlic/SourceCraft mirror credentials are unavailable; Disroot mirror synchronization must be verified after pushing `main`.
- **Next development priorities:**
  1. Verify the pushed CI run for `6070b932`, especially `Release validation` / `Packaged Windows release`, and record the result.
  2. Synchronize Disroot to the new `main` and report the other mirrors as blocked until credentials are configured.
  3. Resume Issue #177 runtime validation when an isolated completed-route save and verified progression mapping are available.
