# Protocol automation

EmblemWeave uses [Protocol](https://github.com/XiONDiGiTaL/protocol) as a GitHub Action for pull request review, new-issue classification, weekly repository intelligence, and push analysis of `main`. The action is external to this repository; its source and `dist/action.cjs` are not copied here.

The integration has three files:

- `.github/workflows/protocol.yml` runs review, issue classification, and repository intelligence.
- `.github/workflows/protocol-push.yml` runs push analysis for pushes to `main`.
- `.github/protocol.yml` configures review checks, issue labels, reactions, repository intelligence, and push analysis.

## Action pin

Both workflows use the full commit SHA `383f148466e2b389c87db10a871931e30207ff24` from Protocol's `main` branch. That commit includes the PR reaction settings, free-provider selection, and native push analysis used by `.github/protocol.yml`. The `v1` tag is older and does not include those features.

To update Protocol, inspect the new Protocol commit and its tests, change the pinned SHA in all four jobs across both workflow files (three in `.github/workflows/protocol.yml` and one in `.github/workflows/protocol-push.yml`), and run the checks in [Safe testing](#safe-testing). Do not replace the SHA with a moving branch or tag.

## Workflow behavior

| Event | Workflow / job | What it does |
| --- | --- | --- |
| `pull_request` `opened`, `reopened`, `synchronize`, `ready_for_review` | `protocol.yml` / `review` | Reviews same-repository pull requests. It reads the complete diff and relevant base source. It does not check out or run pull request code. |
| `issues` `opened` | `protocol.yml` / `issues` | Classifies only the new issue and applies existing repository labels. It does not edit, comment on, or close issues. |
| Weekly `schedule`, or manual `workflow_dispatch` with mode `intelligence` | `protocol.yml` / `intelligence` | Writes the repository report and uploads it as the `protocol-intelligence-report` artifact. It does not publish a report issue. |
| `workflow_dispatch` with mode `review` and `pr_number` | `protocol.yml` / `review` | Reviews the selected pull request. Use `force` to review the same commit again. |
| `push` to `main` | `protocol-push.yml` / `push` | Analyzes the pushed commit range through the GitHub API and reports one commit check run named `PRØTOCOL / Push Analysis`. It does not check out the commit or run repository scripts, builds, dependencies, or tests. |

Fork pull requests are skipped by the automatic lane because the workflow uses `pull_request`, not `pull_request_target`. A maintainer can run the manual review mode after checking that the request is safe to review.

The review job posts structured findings and one summary comment. Clean reviews get the `white_check_mark` approval setting (shown as ✅ in the summary) and reviews needing changes get the `x` denial setting (shown as ❌). GitHub has no native checkmark or X reaction, so Protocol maps these settings to its supported reaction contents and shows the exact badges in the summary. The review decision mode is `comment_only`; Protocol does not approve, request changes, or merge pull requests automatically.

Issue classification is limited to newly opened issues. Existing-issue modify, backfill, and reclassify are disabled. Comments are disabled, missing labels are never created, and configured labels reuse the existing repository labels `crash`, `bug`, `graphics`, `performance`, `audio`, `build`, `cinematics`, and `update`. Multiple matching labels are allowed. Issue reactions are disabled.

## Push analysis

The `push_analysis` block in `.github/protocol.yml` enables automatic analysis for `XiONDiGiTaL/EmblemWeave` on `main`, with low minimum severity, a failing check threshold of `high`, advisory AI enabled, and duplicate suppression enabled. `pull_requests.ai.operations.push.enabled` is also true so the push AI operation can use the configured free providers. Protocol loads this configuration from the resulting pushed commit and stops before any check-run write if a key or value is invalid.

Push analysis collects the commit range and changed files through the GitHub API, and supplements GitHub's compare limits where possible. An incomplete analysis is reported as incomplete and uses a neutral conclusion unless confirmed deterministic findings reach the failure threshold. The check conclusion is `success` only for a complete analysis with no failing confirmed findings and no advisory-only open findings; `failure` requires an open confirmed finding at or above `fail_check_on`; `neutral` covers incomplete analysis or advisory-only open findings. AI findings stay advisory and never cause a failure.

The push check is named `PRØTOCOL / Push Analysis` and records the analyzed commit range, repository, branch, completeness, tool status, and findings associated with that range. It is updated in place on reanalysis according to `reanalysis: version_change`, so later pushes do not create duplicate check runs for the same analysis version. Push analysis is static analysis only: it never checks out the analyzed commit or runs repository code, and a neutral check never means the push is clean. It creates no commit comments, pull request comments, or issue edits.

## Permissions

The workflows start with `permissions: {}` and grant each job only what it needs:

| Workflow / job | Permissions |
| --- | --- |
| `protocol.yml` / `review` | `contents: read`, `pull-requests: write`, `issues: write`, `checks: write` |
| `protocol.yml` / `issues` | `contents: read`, `issues: write` |
| `protocol.yml` / `intelligence` | `contents: read`, `pull-requests: read`, `issues: read` |
| `protocol-push.yml` / `push` | `contents: read`, `checks: write` |

No job gets `contents: write`. The review job needs `issues: write` to create and update its summary comment and reactions. The issues job needs `issues: write` only to apply labels. The intelligence job is read-only because `repository_intelligence.publish_report` is `false`. The push job needs only `contents: read` and `checks: write`; it does not receive `pull-requests: write` or `issues: write`.

## Secrets and AI providers

Add any needed provider key as a repository or organization secret in GitHub Actions. The workflows only reference these secret names; they contain no credential values:

- `OPENROUTER_API_KEY`: OpenRouter free models.
- `GROQ_API_KEY`: Groq free-tier models.
- `NVIDIA_API_KEY`: optional NVIDIA provider key referenced by the push workflow.
- `PROTOCOL_AI_API_KEY`: optional custom-provider key.
- `AI_API_KEY`: optional first-provider key passed to the action input.

`github.token` is passed as the action's GitHub token and is never sent to an AI provider. Protocol uses free-only inference and falls back when a provider is missing or fails.

Deterministic checks, secret scanning, and repository intelligence still run without an AI key. Issue classification needs at least one configured provider key; if no provider is available, Protocol applies no labels. The issue job has no write path for closing or commenting on issues. Push analysis still runs deterministic and advisory scanners without an AI key and marks AI analysis unavailable in the check report.

## Duplicate and failure behavior

Protocol is safe to run again: reviews skip an already-reviewed head commit unless `force` is set, summary comments are reused, findings are fingerprinted, labels already applied are skipped, and PR reactions replace only Protocol's previous reactions. Issue classification may re-run on a repeated event when no state is available, but label and reaction writes are idempotent and missing labels are not created.

Push analysis uses a stable external ID based on repository, branch, pushed commit, and analysis version, and carries forward open findings through a marker in the previous push check run. `reanalysis: version_change` updates an existing check run for the same version instead of creating duplicates. `duplicate_suppression` limits repeated annotations for already-open findings.

Protocol handles GitHub rate limits, permission errors, malformed responses, and provider failures with bounded retries and fallbacks. A missing token or invalid configuration stops the run before writes. Incomplete push analysis, including comparison or retrieval limits, is reported explicitly rather than as a clean result.

## Safe testing

Run the repository integration checks from the repository root:

```text
python -m unittest tools.test_protocol_integration -v
```

The test uses only the Python standard library. It checks the pinned action SHA in both workflow files, triggers, least-privilege permissions, required labels, reactions, push-analysis workflow configuration, duplicate protection, and the absence of issue comment or close paths and checkout steps in the integration files.

For the Protocol action's own behavior tests, clone Protocol and run its test suite in a temporary checkout:

```text
npm ci
npm test
```

Test workflow changes in a fork or a temporary repository with test issues, pull requests, and a push to the analyzed branch before enabling them here. Check that a test issue receives labels but no comment or state change, that a test PR receives one summary comment without an automatic merge, and that a test push creates or updates one `PRØTOCOL / Push Analysis` check run without checking out code. Do not add `actions/checkout` to the review or push jobs and do not change the workflow to `pull_request_target` without reviewing the security impact and repository policy.
