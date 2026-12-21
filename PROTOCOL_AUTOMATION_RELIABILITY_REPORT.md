# PRØTOCOL Automation Reliability Report

Date: 2026-12-21

Repositories: `XiONDiGiTaL/EmblemWeave` (verified canonical `main` before this report update: `bf63b77e3a21e2cd4afd458d517e27cb705992a0`; this report is updated in a follow-up commit) and `XiONDiGiTaL/protocol` (canonical `main` `108f3744e00a551de1558d8a827dd00315d30737`).

## 1. PR #182 original problem and final disposition

PR #182, `fix(launcher): allow packed games prepared by beta releases` (`https://github.com/XiONDiGiTaL/EmblemWeave/pull/182`, head `5a9c810843687b720f16f0795bf970f807efc5ad`, author Kefu Chai / `tchaikov`), was already **MERGED** before this task made any changes.

- Fresh GitHub API state: `state: MERGED`, merged at `2026-12-21T02:02:31Z` by `XiONDiGiTaL`, merge commit `ff43a4d80a5f732c6aeacb778a8a49f0ff7e2ae1`.
- `ff43a4d80a5f732c6aeacb778a8a49f0ff7e2ae1` is an ancestor of `main` (checked with `git merge-base --is-ancestor`).
- Changed file: `apps/emblemweave/src/engine.rs` (`+13/-17`).
- No merge action was needed or taken by this task. The fix is present on canonical `main`.

The defect was real. `build_is_older_than` split `engine.built_by` on `.` and parsed numeric pieces with `filter_map`. For `0.1.48-beta.1`, the piece `48-beta` failed to parse, so the final `1` became the patch number: the build was read as `(0, 1, 1)`, below the `0.1.20` cutoff. Play therefore refused a packed game built by `0.1.48-beta.1` and asked for a rebuild; rebuilding with the same beta wrote the same `built_by` value, so the loop repeated.

The merged fix replaces that parser with `crate::updater::parse_version(&text).is_none_or(|found| found < (major, minor, patch))`. `parse_version` splits on non-digits and takes the first three numeric components, so `0.1.48-beta.1`, `v0.1.48-beta.1`, `0.1.48+meta`, and `0.1.48` all compare as `(0, 1, 48)` for this build-capability threshold; malformed or missing versions return `None` and are treated as older, the conservative refusal path. Semver prerelease ordering for update checks is separate (`parse_semver` / `is_newer_than`). The added test loops `["0.1.32", "0.1.48-beta.1"]` for the overlay case; the old parser would fail the beta case and the new one passes both. Existing stale-build tests and the packed-package guard remain intact.

## 2. Why GitHub initially reported PR #182 as non-mergeable

The post-merge API only reports `state: MERGED` and no longer exposes the historical mergeability decision. That historical value could not be recovered from GitHub.

The current evidence shows no code conflict:

- `git merge-tree --write-tree 6388f34a 5a9c8108` exits 0 with a clean tree.
- `apps/emblemweave/src/engine.rs` did not change between the PR's original base `7a4d9d20` and its merge parent `6388f34a`.
- The PR was merged without a conflict-resolution commit and its merge commit `ff43a4d8` is on `main`.

GitHub computes mergeability asynchronously, and an earlier non-mergeable result cannot be reproduced against the current base. This report does not claim a specific historical cause beyond that: there was no actual conflict to resolve, and no rebase or force-push was needed or performed.

## 3. Actual code changes and validation

PR #182's only code change is the `build_is_older_than` parser replacement and the overlay regression test described in section 1. This task did not modify `engine.rs`; it verified the merged change and ran validation on the resulting `main`.

Validation performed:

- Local GitHub Actions integration tests: `python3 -m unittest tools.test_protocol_integration -v` passed **11/11**.
- Local repository Python test suite: `python3 -m unittest discover -s tools/tests -v` passed **136/136**.
- Local YAML parse of `.github/workflows/protocol.yml` and `.github/protocol.yml` passed; `git diff --check` passed.
- Live GitHub Actions `Launcher Rust tests` run `50720567881` on EmblemWeave `main` `fced50ba4a73e373b3ef2b87895856dbfb024d3f` concluded **success**. The `cargo test -p emblemweave` job ran the full launcher suite: **1403 passed, 0 failed, 38 ignored**; the test binary log includes `engine::tests::an_old_build_pointing_at_a_packed_package_is_refused ... ok`.
- Local full `cargo test -p emblemweave --bin EmblemWeave`: **1438 passed, 3 failed, 29 ignored**. The three failures are environment-specific and outside the changed parser logic: two Trinity drift tests need a sibling `Trinity/shared` checkout (`TRINITY_ROOT` is unset), and `updater::tests::a_linux_update_runs_end_to_end_from_a_local_release` expects a packaged AppImage/unpacked AppDir layout. Targeted local runs of `engine::tests::an_old_build_pointing_at_a_packed_package_is_refused`, `updater::tests::tags_compare_like_versions`, and `updater::tests::prerelease_versions_compare_like_semver` each passed.

Packed-game detection and preparation behavior is unchanged except that builds with beta prerelease suffixes are no longer misread as pre-0.1.20 builds. The `0.1.32` and older-build refusal tests still pass.

## 4. Why PRØTOCOL did not analyze PRs #180, #181, and #182

All three are fork pull requests from `tchaikov/EmblemWeave` (`isCrossRepository: true`, head repository `tchaikov/EmblemWeave`), not branches in `XiONDiGiTaL/EmblemWeave`:

| PR | Head SHA | Head repository | PRØTOCOL workflow run | Event | Conclusion | Jobs |
| --- | --- | --- | --- | --- | --- | --- |
| #180 | `c7b62c020886b3b8f242acac261e6b814fb4e5ab` | `tchaikov/EmblemWeave` | `50700791286` | `pull_request` | `action_required` | 0 |
| #181 | `7cc898902ff6b31ecce47e25f1a61d8b9e8b0431` | `tchaikov/EmblemWeave` | `50701012922` | `pull_request` | `failure` | 0 |
| #182 | `5a9c810843687b720f16f0795bf970f807efc5ad` | `tchaikov/EmblemWeave` | `50701588427` | `pull_request` | `failure` | 0 |

All three runs have zero jobs and no logs; the action never executed for them. Other workflows triggered on the same fork heads also show `action_required`/`failure`, confirming a fork-level GitHub Actions restriction rather than a PRØTOCOL-specific failure. Run #180 was created at `00:26:05Z`, #181 at `00:28:07Z`, and #182 at `00:33:16Z`; #181 updated at `00:36:55Z` and #182 at `02:02:33Z` (near its merge at `02:02:31Z`). No PRØTOCOL check runs or reviews were attached to those head commits.

Earlier approved fork PR runs (`#169`, `#170`, `#173`) did start jobs, but the PRØTOCOL jobs were all `skipped`. Same-repository Dependabot PRs `#167` and `#168` produced successful PRØTOCOL runs (`49622259785`, `49622274960`, `49628744922`). At that time PR #183 had a merge conflict, so GitHub had no pull-request merge ref for it and created no automatic workflow runs for it (it was later reconciled and merged on 2026-12-21; see `PR183_PROTOCOL_PUSH_ANALYSIS_MERGE_REPORT.md`).

## 5. The exact root cause

Two safeguards combined for fork PRs:

1. GitHub withheld/blocked the fork `pull_request` workflow runs pending maintainer approval or repository policy (`action_required` for #180, `failure` with zero jobs for #181 and #182).
2. EmblemWeave's `review` job guard explicitly requires `github.event.pull_request.head.repo.full_name == github.repository`. Even when a fork run is approved and starts a job, that guard skips the review for fork heads, as shown by the earlier #169/#170/#173 runs.

The action router, mode selection, and pinned PRØTOCOL revision were not the reason these three PRs had no analysis. Same-repository PR runs worked. No `pull_request_target` workflow was enabled: EmblemWeave is public, its Actions policy API reports no event policies, GitHub blocks automatic `pull_request_target` for this setup, and running fork-triggered workflows with privileged tokens/secrets would be unsafe. Fork PRs remain a documented manual-review path.

## 6. PRØTOCOL implementation changes

The current Protocol `main` inherited from `383f1484` already contains the push-analysis implementation (`src/push.ts`, `src/push-report.ts`, `src/ai/push.ts`, routing in `src/action.ts`) and existing tests for commit ranges, pagination, force-push, duplicate suppression, reanalysis, AI fallback, and check runs. Inspection found no missing event route in the current code: `opened`, `reopened`, `synchronize`, `ready_for_review`, `issues.opened`, `schedule`, `workflow_dispatch`, and `push` are routed to the intended modes.

Commits made in this task close the coverage and documentation gaps found during investigation:

- `9f226f70b981ec8ce1ebbd7b0696b375b09f95b9` (`test(action): cover push and pull request event routing`):
  - Adds coverage for all four supported pull-request actions, review check-run permission failure, push file statuses (added, modified, renamed, removed), and push check-run permission failure.
- `c0457669e93748907bc902fae0e8959e94656413` (`docs(workflows): document automatic push analysis and combined workflow`):
  - Documents the single combined `templates/protocol.yml` workflow with a `push` job, job-level push concurrency, and the option of the standalone push template.
  - Updates `docs/WORKFLOWS.md` with the push event row, push permissions, manual dispatch command, diagnostics/troubleshooting procedures, fork restrictions, and check-run/duplicate behavior.
  - Adds concurrency controls to `templates/protocol.yml` and clarifies that workflow files never check out or execute repository code.
- `63aa8f8afec23fc0da5432664865b0b358834c5a` (`test(action): verify pull request actions reach review mode`):
  - Strengthens the routing test so each of `opened`, `reopened`, `synchronize`, and `ready_for_review` actually executes review mode, posts a review, and creates a successful check for its PR; `closed` is verified as unsupported with no extra writes.
- `108f3744e00a551de1558d8a827dd00315d30737` (`docs(workflows): correct fork review and push reanalysis guidance`):
  - Corrects the fork troubleshooting text to require manual review before merging, not after merging.
  - Clarifies that explicit push reanalysis uses the action's `force: true` input or `push_analysis.reanalysis: always`; manual `workflow_dispatch` push requests are skipped because dispatch events have no `before`/`after` range.

No core runtime code change was needed because the failure for #180-#182 was the fork lane restriction, not a router defect; the tests and template/doc updates make the supported behavior explicit and prevent regressions.

## 7. Workflow changes

EmblemWeave commits `fced50ba4a73e373b3ef2b87895856dbfb024d3f` (`ci(protocol): consolidate push analysis and update action pin`) and `bf63b77e3a21e2cd4afd458d517e27cb705992a0` (`ci(protocol): update action pin and reanalysis guidance`) make these changes:

- `.github/workflows/protocol.yml` now subscribes to `pull_request` (`opened`, `reopened`, `synchronize`, `ready_for_review`), `push` to `main`, `issues.opened`, weekly `schedule`, and `workflow_dispatch` (`review` or `intelligence` with optional `pr_number` and `force`).
- All four jobs (`review`, `issues`, `intelligence`, `push`) use the validated Protocol pin `108f3744e00a551de1558d8a827dd00315d30737` after the final pin update in `bf63b77e`.
- The new `push` job runs only for `github.event_name == 'push' && github.ref == 'refs/heads/main'`, uses `ubuntu-latest`, its own `protocol-push-${{ github.ref }}` concurrency group with `cancel-in-progress: false`, `contents: read` and `checks: write` only, `mode: push`, and the same optional AI secrets. It does not check out code.
- Top-level `permissions: {}` and the existing least-privilege job permissions remain. Top-level concurrency remains non-cancelling. The `review` job's fork guard, `issues` opened-only guard, and `intelligence` read-only permissions are preserved.
- The separate `.github/workflows/protocol-push.yml` was removed to prevent duplicate push analyses and duplicate checks.
- `.github/protocol.yml` already enabled push analysis for `XiONDiGiTaL/EmblemWeave` on `main`; it was not changed.
- `docs/PROTOCOL.md` now documents two integration files, all four jobs, fork/manual-review handling, explicit push reanalysis behavior, permissions, diagnostics, and safe testing.
- `tools/test_protocol_integration.py` now asserts the single workflow, four pinned uses, `push` trigger and job, branch guard, push concurrency, least-privilege permissions, absence of `actions/checkout`/`pull_request_target`, configuration safety, and current documentation phrases.

## 8. Automated test results

Local, network-free checks:

- Protocol: `npm run check` (TypeScript typecheck, build, and test suite) passed **99/99 tests** after adding four tests and strengthening the pull-request routing test to execute review mode for each supported action. Baseline was 95/95. `git diff --check` and YAML parsing of all templates passed.
- EmblemWeave: `python3 -m unittest tools.test_protocol_integration -v` passed **11/11** after the pin update; `python3 -m unittest discover -s tools/tests -v` passed **136/136**; `git diff --check` and PyYAML parsing of `.github/workflows/protocol.yml` and `.github/protocol.yml` passed.
- EmblemWeave Rust local full suite: **1438 passed, 3 failed, 29 ignored**; the three failures are the missing `Trinity/shared` fixtures (two tests) and the local AppDir/AppImage packaging expectation (one updater end-to-end test). Targeted local tests for the packed-package guard and version parsing each passed.
- Live GitHub Actions Rust CI on `fced50ba`: `Launcher Rust tests` run `50720567881` passed, with the full `cargo test -p emblemweave` job reporting **1403 passed, 0 failed, 38 ignored**, including `engine::tests::an_old_build_pointing_at_a_packed_package_is_refused`, `updater::tests::prerelease_versions_compare_like_semver`, and `updater::tests::tags_compare_like_versions` as `ok`. The `Launcher Rust tests` run `50722891138` on `6e44eb91` also concluded `success`.

These automated tests use fake GitHub servers for Protocol and local fixtures for EmblemWeave; they do not replace the live workflow evidence below.

## 9. Actual GitHub workflow execution results

All results below were read from the live GitHub API after pushing.

- **Push analysis run `50720567925`** (`https://github.com/XiONDiGiTaL/EmblemWeave/actions/runs/50720567925`): workflow `PRØTOCOL`, event `push`, head `fced50ba4a73e373b3ef2b87895856dbfb024d3f`, branch `main`, created `2026-12-21T03:21:15Z`, conclusion `success`. The `push` job succeeded; `review`, `issues`, and `intelligence` were skipped. Setup log confirms `Download action repository 'XiONDiGiTaL/protocol@c0457669e93748907bc902fae0e8959e94656413'`. The action inputs show `mode: push`, `config_path: .github/protocol.yml`, `force: false`. The action log says `Push analysis 73c5bcb..fced50b: 0 open (0 confirmed, 0 advisory), 0 resolved, complete=false, check=neutral.`
- **Later push analysis runs:** run `50722891210` on report commit `6e44eb912472e829b78eaa5d08ff543fca51f1ae` and run `50723572692` on pin-update commit `bf63b77e3a21e2cd4afd458d517e27cb705992a0` both concluded `success` with only the `push` job running. Run `50723572692` logs confirm `Download action repository 'XiONDiGiTaL/protocol@108f3744e00a551de1558d8a827dd00315d30737'`, `mode: push`, and `Push analysis 6e44eb9..bf63b77: 0 open (0 confirmed, 0 advisory), 0 resolved, complete=false, check=neutral.`
- **Manual review run `50720610504`** (`https://github.com/XiONDiGiTaL/EmblemWeave/actions/runs/50720610504`): workflow `PRØTOCOL`, event `workflow_dispatch`, head `fced50ba4a73e373b3ef2b87895856dbfb024d3f`, created `2026-12-21T03:21:37Z`, conclusion `success`. The `review` job succeeded; other jobs were skipped. Logs confirm pin `c0457669e93748907bc902fae0e8959e94656413`, inputs `mode: review`, `pr_number: 183`, `force: true`; the action logged `Reviewing XiONDiGiTaL/EmblemWeave#183 at c49dada (4 changed file(s)).` and `Review posted: 0 open, 0 new/regression, 0 resolved, 0 inline comment(s), check=success.`
- **Launcher Rust CI run `50720567881`** on `fced50ba`: conclusion `success`; `cargo test -p emblemweave` job succeeded with 1403 passed.
- Historical evidence for the original failure: PR #180/#181/#182 fork runs have zero jobs and no logs as listed in section 4; same-repository Dependabot PR runs succeeded before this task.

No dummy pull request was created. The automatic `pull_request.opened`/`synchronize` live path was not exercised by a new PR in this task; it is covered by the local routing tests and by the prior successful same-repository Dependabot runs. Manual dispatch exercised the current workflow's review path live.

## 10. Check-run or review publication evidence

- **Push check run**: `PRØTOCOL / Push Analysis`, ID `156511644104`, attached to `fced50ba4a73e373b3ef2b87895856dbfb024d3f`, status `completed`, conclusion `neutral`, title `0 open finding(s): 0 confirmed, 0 advisory`, external ID `c4f82e4073e71bd46191adbef99bf312`. Its output states range `73c5bcb..fced50b`, commits `1`, files analyzed `4/4`, open `0`, confirmed `0`, advisory `0`, AI unavailable, completeness incomplete, with reasons Semgrep not installed and no configured free AI provider key. Changed files are listed with statuses, including removed `.github/workflows/protocol-push.yml` and modified `.github/workflows/protocol.yml`, `docs/PROTOCOL.md`, `tools/test_protocol_integration.py`.
- **Later push check runs:** ID `156519149006` on `6e44eb912472e829b78eaa5d08ff543fca51f1ae` (range `fced50b..6e44eb9`, 1/1 files analyzed, conclusion `neutral`), and ID `156521194573` on `bf63b77e3a21e2cd4afd458d517e27cb705992a0` (range `6e44eb9..bf63b77`, 3/3 files analyzed, conclusion `neutral`). Both are named `PRØTOCOL / Push Analysis` and have zero open findings; both remain incomplete for the Semgrep/AI reasons above.
- **Review check run**: `PRØTOCOL / Review`, ID `156511811859`, attached to PR #183 head `c49dada1160ca4bec0b6070c68e0e53ba94656ce`, status `completed`, conclusion `success`, title `PRØTOCOL: no actionable findings`, summary `Reviewed c49dada. Open: 0 (critical 0, high 0, medium 0, low 0). Check threshold: high.`
- **Review publication**: PR #183 now has review ID `6434442628` from `github-actions[bot]`, state `COMMENTED`, `commit_id` `c49dada1160ca4bec0b6070c68e0e53ba94656ce`, submitted `2026-12-21T03:21:51Z`, and summary issue comment ID `7900488649` created `2026-12-21T03:21:48Z` (`## ✅ PRØTOCOL Review — No actionable findings detected`, reviewed commit `c49dada`, review run `1`, event `COMMENT`, check `success`). At the time of that review, PR #183 remained `OPEN` with `mergeable: CONFLICTING`, `mergeStateStatus: DIRTY`, and unchanged head `c49dada`; it was not closed, edited, or merged during the earlier reliability work (it was later reconciled and merged on 2026-12-21).

## 11. Push-analysis verification

The complete event-to-analysis pipeline was exercised live by push run `50720567925`:

- Event recognized: `push`, branch `main`, head `fced50ba`; `push` job guard allowed the job and the other jobs were skipped.
- Dedicated mode selected: `mode: push`; action pin matched the pushed `main` workflow commit.
- Range analyzed: `73c5bcb..fced50b`, one commit, 4 changed files, 4/4 files analyzed. The check output includes added/modified/removed status handling (the workflow deletion is shown as `removed`).
- Repository, branch, commit range, file statuses, completeness, tool results, changed-file references, and findings summary are published in the check run attached to `after` commit `fced50ba`.
- The check is `neutral` rather than `success` because analysis is explicitly incomplete: Semgrep was not installed on the runner and no AI provider key is configured in repository secrets. Deterministic secret/pattern scans ran; no findings were reported. A neutral check does not claim the push is clean.
- Duplicate suppression and explicit reanalysis update behavior are covered by the passing Protocol tests (`push-flow.test.ts`), including stable external ID, history marker, and in-place check update on `force`. Explicit push reanalysis is exposed at the action level (`force: true` in a push-triggered caller) or through `push_analysis.reanalysis: always`; this repository's automatic push job does not pass `force`, and manual `workflow_dispatch` push requests are skipped because dispatch events have no `before`/`after` range. The workflow documentation states this limitation.
- The workflow now has both the top-level non-cancelling concurrency group and the job-level `protocol-push-${{ github.ref }}` group for future pushes to `main`.

## 12. Commit hashes and pushed branches

Protocol repository (`https://github.com/XiONDiGiTaL/protocol.git`), branch `main`:

- `9f226f70b981ec8ce1ebbd7b0696b375b09f95b9` — `test(action): cover push and pull request event routing`
- `c0457669e93748907bc902fae0e8959e94656413` — `docs(workflows): document automatic push analysis and combined workflow`
- `63aa8f8afec23fc0da5432664865b0b358834c5a` — `test(action): verify pull request actions reach review mode`
- `108f3744e00a551de1558d8a827dd00315d30737` — `docs(workflows): correct fork review and push reanalysis guidance`
- Pushed fast-forward from `4c576ce`; remote `refs/heads/main` verified at `108f3744e00a551de1558d8a827dd00315d30737`.
- All commits use author/committer `xiondigital <53795273+XiONDiGiTaL@users.noreply.github.com>` with no AI attribution trailers.

EmblemWeave repository (`https://github.com/XiONDiGiTaL/EmblemWeave.git`), branch `main`:

- `fced50ba4a73e373b3ef2b87895856dbfb024d3f` — `ci(protocol): consolidate push analysis and update action pin`
- `6e44eb912472e829b78eaa5d08ff543fca51f1ae` — `docs(protocol): add automation reliability report`
- `bf63b77e3a21e2cd4afd458d517e27cb705992a0` — `ci(protocol): update action pin and reanalysis guidance`
- Pushed fast-forward from `73c5bcbd`; remote `refs/heads/main` verified at `bf63b77e3a21e2cd4afd458d517e27cb705992a0` before this report update commit.
- This report was added at `6e44eb91` and is updated in a follow-up commit on `main` after `bf63b77e`.
- PR #182 merge commit `ff43a4d80a5f732c6aeacb778a8a49f0ff7e2ae1` was already on `main` before these commits.
- Existing uncommitted LLVM workflow refactor files (`.github/dependabot.yml`, `.github/workflows/engine-windows.yml`, `.github/actions/`) and the three preserved untracked files were not staged or committed.

## 13. Remaining limitations

- **Fork PRs are not auto-analyzed.** Public-repository fork policy, required maintainer approval, and the intentional head-repository guard keep automatic review off for forks. Maintainers must review a fork PR manually with `gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave -f mode=review -f pr_number=<number> -f force=false`; `pull_request_target` remains disabled for security and policy reasons.
- **PR #183 was later reconciled and merged.** It was superseded by the consolidated workflow on `main`; during the earlier reliability work it was not closed or modified and its conflict state (`CONFLICTING`/`DIRTY`) was unchanged. It was later reconciled with `main` in `8ddd5adb`, merged via `4cbec55b`, and its feature branch was deleted after verification; see `PR183_PROTOCOL_PUSH_ANALYSIS_MERGE_REPORT.md`.
- **Historical PR #182 mergeability is not recoverable.** The current state is merged with a clean merge tree and no code conflict; the exact earlier GitHub mergeability value cannot be verified after merge.
- **Push analysis is incomplete without optional tools/keys.** Live run `50720567925` was neutral because Semgrep is not installed on the GitHub runner and no free AI provider key is configured. Configure `OPENROUTER_API_KEY`, `GROQ_API_KEY`, or the applicable optional secrets and provide Semgrep on the runner to obtain a complete analysis; advisory AI findings still do not fail checks.
- **Explicit push reanalysis is not exposed through manual workflow dispatch.** The automatic push job does not pass `force`; use the action's `force: true` input in a push-triggered caller or set `push_analysis.reanalysis: always`. Manual `workflow_dispatch` push analysis is skipped by design because dispatch events have no commit range.
- **No new same-repository pull request was opened just to test automation.** Live validation used manual dispatch on PR #183 and real pushes; automatic PR event routing is backed by local tests and prior successful same-repository runs.
- **Issue #177 and unrelated PRs/issues were not touched.**
- **Local full Rust run had three environment-specific failures.** See section 8: local full suite passed 1438 tests and failed three requiring external Trinity fixtures or packaged AppDir/AppImage layout; GitHub CI passed 1403 tests with zero failures and targeted local tests passed. No failure was in the changed version-parsing behavior.
