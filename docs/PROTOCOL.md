# Protocol automation

EmblemWeave uses [Protocol](https://github.com/XiONDiGiTaL/protocol) as a GitHub Action for pull request review, new-issue classification, weekly repository intelligence, and push analysis of `main`. The action is external to this repository; its source and `dist/action.cjs` are not copied here.

The integration has two files:

- `.github/workflows/protocol.yml` runs all four jobs: review, issue classification, repository intelligence, and push analysis.
- `.github/protocol.yml` configures review checks, issue labels, reactions, repository intelligence, and push analysis.

## Action pin

The workflow uses the full commit SHA `108f3744e00a551de1558d8a827dd00315d30737` from Protocol's `main` branch. That commit includes the PR reaction settings, free-provider selection, native push analysis, pull-request routing and check-run permission tests, corrected workflow troubleshooting guidance, and the combined workflow template used by `.github/protocol.yml`. The `v1` tag is older and does not include those features.

To update Protocol, inspect the new Protocol commit and its tests, change the pinned SHA in all four jobs in `.github/workflows/protocol.yml`, and run the checks in [Safe testing](#safe-testing). Do not replace the SHA with a moving branch or tag.

## Workflow behavior

| Event | Workflow / job | What it does |
| --- | --- | --- |
| `pull_request` `opened`, `reopened`, `synchronize`, `ready_for_review` | `protocol.yml` / `review` | Reviews same-repository pull requests and new commits. It reads the complete diff and relevant base source. It does not check out or run pull request code. |
| `issues` `opened` | `protocol.yml` / `issues` | Classifies only the new issue and applies existing repository labels. It does not edit, comment on, or close issues. |
| Weekly `schedule`, or manual `workflow_dispatch` with mode `intelligence` | `protocol.yml` / `intelligence` | Writes the repository report and uploads it as the `protocol-intelligence-report` artifact. It does not publish a report issue. |
| `workflow_dispatch` with mode `review` and `pr_number` | `protocol.yml` / `review` | Reviews the selected pull request. Use `force` to review the same commit again. |
| `push` to `main` | `protocol.yml` / `push` | Analyzes the pushed commit range through the GitHub API and reports one commit check run named `PRØTOCOL / Push Analysis`. It does not check out the commit or run repository scripts, builds, dependencies, or tests. |

The `push` job has its own `protocol-push-${{ github.ref }}` concurrency group, so a new push waits instead of cancelling an active push analysis. The workflow also has a top-level concurrency group for pull request, issue, schedule, and manual runs; none of these groups cancels an in-progress run.

The review job guard requires `github.event.pull_request.head.repo.full_name == github.repository`, so automatic review skips fork pull requests. The workflow uses `pull_request`, not `pull_request_target`. EmblemWeave is public and its Actions policy does not allow a trusted `pull_request_target` fork lane, and fork code must never run with repository secrets or a privileged write token. GitHub may also hold a fork pull request workflow as `action_required` until a maintainer approves it; after approval, the automatic `review` job still skips the fork. A maintainer can review a fork pull request manually after checking that it is appropriate to review:

```text
gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave -f mode=review -f pr_number=<number> -f force=false
```

A pull request with merge conflicts has no GitHub merge ref, so GitHub cannot start its `pull_request` workflows. Resolve the conflicts and push a new commit before expecting automatic review.

The review job posts structured findings and one summary comment. Clean reviews get the `white_check_mark` approval setting (shown as ✅ in the summary) and reviews needing changes get the `x` denial setting (shown as ❌). GitHub has no native checkmark or X reaction, so Protocol maps these settings to its supported reaction contents and shows the exact badges in the summary. The review decision mode is `comment_only`; Protocol does not approve, request changes, or merge pull requests automatically. New commits trigger a new review for the new head SHA; a repeated event for the same commit is skipped unless `force` is set.

Issue classification is limited to newly opened issues. Existing-issue modify, backfill, and reclassify are disabled. Comments are disabled, missing labels are never created, and configured labels reuse the existing repository labels `crash`, `bug`, `graphics`, `performance`, `audio`, `build`, `cinematics`, and `update`. Multiple matching labels are allowed. Issue reactions are disabled.

## Push analysis

The `push_analysis` block in `.github/protocol.yml` enables automatic analysis for `XiONDiGiTaL/EmblemWeave` on `main`, with low minimum severity, a failing check threshold of `high`, advisory AI enabled, and duplicate suppression enabled. `pull_requests.ai.operations.push.enabled` is also true so the push AI operation can use the configured free providers. Protocol loads this configuration from the resulting pushed commit and stops before any check-run write if a key or value is invalid.

Push analysis collects the commit range and changed files through the GitHub API, and supplements GitHub's compare limits where possible. It handles multiple commits, added, modified, renamed, and removed files, empty comparisons, initial pushes, force-pushes, and paginated large changesets. An incomplete analysis is reported as incomplete and uses a neutral conclusion unless confirmed deterministic findings reach the failure threshold. The check conclusion is `success` only for a complete analysis with no failing confirmed findings and no advisory-only open findings; `failure` requires an open confirmed finding at or above `fail_check_on`; `neutral` covers incomplete analysis or advisory-only open findings. AI findings stay advisory and never cause a failure.

The push check is named `PRØTOCOL / Push Analysis` and records the analyzed commit range, repository, branch, completeness, tool status, and findings associated with that range. It is updated in place on reanalysis according to `reanalysis: version_change`, so later pushes do not create duplicate check runs for the same analysis version. Push analysis is static analysis only: it never checks out the analyzed commit or runs repository code, and a neutral check never means the push is clean. It creates no commit comments, pull request comments, or issue edits.

Push reanalysis is explicit at the action level with `force: true` on a push-triggered caller, or through `push_analysis.reanalysis: always`. This workflow's automatic push job does not force reanalysis on every push. Manual `workflow_dispatch` push requests are skipped because a dispatch event has no `before`/`after` commit range; re-run the push workflow run or use a custom push-triggered caller with `force: true` when explicit reanalysis is needed.

## Permissions

The workflow starts with `permissions: {}` and grants each job only what it needs:

| Workflow / job | Permissions |
| --- | --- |
| `protocol.yml` / `review` | `contents: read`, `pull-requests: write`, `issues: write`, `checks: write` |
| `protocol.yml` / `issues` | `contents: read`, `issues: write` |
| `protocol.yml` / `intelligence` | `contents: read`, `pull-requests: read`, `issues: read` |
| `protocol.yml` / `push` | `contents: read`, `checks: write` |

No job gets `contents: write`. The review job needs `issues: write` to create and update its summary comment and reactions. The issues job needs `issues: write` only to apply labels. The intelligence job is read-only because `repository_intelligence.publish_report` is `false`. The push job needs only `contents: read` and `checks: write`; it does not receive `pull-requests: write` or `issues: write`.

## Secrets and AI providers

Add any needed provider key as a repository or organization secret in GitHub Actions. The workflow only references these secret names; it contains no credential values:

- `OPENROUTER_API_KEY`: OpenRouter free models.
- `GROQ_API_KEY`: Groq free-tier models.
- `PROTOCOL_AI_API_KEY`: optional custom-provider key.
- `AI_API_KEY`: optional first-provider key passed to the action input.

`github.token` is passed as the action's GitHub token and is never sent to an AI provider. Protocol uses free-only inference and falls back when a provider is missing or fails.

Deterministic checks, secret scanning, and repository intelligence still run without an AI key. Issue classification needs at least one configured provider key; if no provider is available, Protocol applies no labels. The issue job has no write path for closing or commenting on issues. Push analysis still runs deterministic and advisory scanners without an AI key and marks AI analysis unavailable in the check report.

## Duplicate and failure behavior

Protocol is safe to run again: reviews skip an already-reviewed head commit unless `force` is set, summary comments are reused, findings are fingerprinted, labels already applied are skipped, and PR reactions replace only Protocol's previous reactions. Issue classification may re-run on a repeated event when no state is available, but label and reaction writes are idempotent and missing labels are not created.

Push analysis uses a stable external ID based on repository, branch, pushed commit, and analysis version, and carries forward open findings through a marker in the previous push check run. `reanalysis: version_change` updates an existing check run for the same version instead of creating duplicates. `duplicate_suppression` limits repeated annotations for already-open findings.

Protocol handles GitHub rate limits, permission errors, malformed responses, and provider failures with bounded retries and fallbacks. A missing token or invalid configuration stops the run before writes. A review still posts if its check run cannot be created, and the warning includes the failing GitHub API method and status. Push analysis stops with the API error if its check run cannot be created because the check is its only report. Incomplete push analysis, including comparison or retrieval limits, is reported explicitly rather than as a clean result.

## Diagnostics and troubleshooting

Use these commands to inspect workflow and check-run results:

```text
gh run list --repo XiONDiGiTaL/EmblemWeave --workflow protocol.yml --event pull_request
gh run list --repo XiONDiGiTaL/EmblemWeave --workflow protocol.yml --event push
gh run view <run-id> --repo XiONDiGiTaL/EmblemWeave --log
gh api repos/XiONDiGiTaL/EmblemWeave/commits/<sha>/check-runs
```

Common diagnoses:

- No workflow run for a pull request: the event type is not subscribed, the pull request conflicts with `main`, or the fork run is held for approval or blocked by repository policy.
- Run conclusion `action_required` or failure with zero jobs: a fork workflow was not approved, or GitHub rejected the run before starting jobs. Use the manual review command for an approved fork pull request; do not enable `pull_request_target` without an explicit narrow Actions event policy and security review.
- Review job skipped or review skipped: the PR is from a fork, the head commit already has a Protocol review, or the workflow was dispatched without `pr_number`. Use `force: true` to re-review the same commit.
- Push analysis missing, neutral, or incomplete: confirm the push targets `main`, check that `.github/protocol.yml` on the pushed commit contains `push_analysis` for this repository and branch, and inspect the check-run output. Missing Semgrep or AI keys causes an incomplete or neutral result, not a clean result.
- `checks: write` or HTTP 403: confirm the job permissions and repository Actions policy allow the workflow token to create checks. The action logs the API method and path without logging tokens.

## Safe testing

Run the repository integration checks from the repository root:

```text
python -m unittest tools.test_protocol_integration -v
```

The test uses only the Python standard library. It checks the pinned action SHA in `.github/workflows/protocol.yml`, triggers including `push` to `main`, four jobs, least-privilege permissions, push concurrency, required labels, reactions, push-analysis configuration, duplicate protection, and the absence of issue comment or close paths and checkout steps in the integration files.

For the Protocol action's own behavior tests, clone Protocol and run its test suite in a temporary checkout:

```text
npm ci
npm test
```

Test workflow changes in a fork or a temporary repository with test issues, pull requests, and a push to the analyzed branch before enabling them here. Check that a test issue receives labels but no comment or state change, that a test PR receives one summary comment without an automatic merge, and that a test push creates or updates one `PRØTOCOL / Push Analysis` check run without checking out code. For manual validation without a dummy pull request, use:

```text
gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave -f mode=review -f pr_number=<number> -f force=false
```

Do not add `actions/checkout` to the review or push jobs and do not change the workflow to `pull_request_target` without reviewing the security impact and repository policy.
