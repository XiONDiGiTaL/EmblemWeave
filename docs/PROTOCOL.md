# Protocol automation

EmblemWeave uses [Protocol](https://github.com/XiONDiGiTaL/protocol) as a GitHub Action for pull request review, new-issue classification, weekly repository intelligence, and push analysis on `main`. The action is external to this repository; its source and `dist/action.cjs` are not copied here.

The integration has two files:

- `.github/workflows/protocol.yml` runs the action.
- `.github/protocol.yml` configures review checks, push analysis, issue labels, reactions, and repository intelligence.

## Action pin

The workflow uses the full commit SHA `050fe5ccf6497a195560b876d85d6e31921522c8` from Protocol's `feature/push-analysis` branch.
That commit adds native push analysis and includes the reaction settings and free-provider selection used by `.github/protocol.yml`. It passed Protocol typecheck, bundle build, and all 95 action tests in GitHub Actions.
When push analysis is merged into Protocol's `main` branch, replace the pin with the merge commit after re-running checks. Do not replace the SHA with a moving branch or tag.

To update Protocol, inspect the new Protocol commit and its tests, change the pinned SHA in all four jobs, and run the checks in [Safe testing](#safe-testing).
Do not replace the SHA with a moving branch or tag.

## Workflow behavior

| Event | Job | What it does |
| --- | --- | --- |
| `pull_request` `opened`, `reopened`, `synchronize`, `ready_for_review` | `review` | Reviews same-repository pull requests. It reads the complete diff and relevant base source. It does not check out or run pull request code. |
| `push` to `main` | `push` | Runs `mode: push`. It analyzes the complete pushed commit range through the GitHub API and writes one `PRØTOCOL / Push Analysis` commit check run. It does not check out or run pushed code. |
| `issues` `opened` | `issues` | Classifies only the new issue and applies existing repository labels. It does not edit, comment on, or close issues. |
| Weekly `schedule`, or manual `workflow_dispatch` with mode `intelligence` | `intelligence` | Writes the repository report and uploads it as the `protocol-intelligence-report` artifact. It does not publish a report issue. |
| `workflow_dispatch` with mode `review` and `pr_number` | `review` | Reviews the selected pull request. Use `force` to review the same commit again. |

Fork pull requests are skipped by the automatic lane because the workflow uses `pull_request`, not `pull_request_target`. A maintainer can run the manual review mode after checking that the request is safe to review.

The review job posts structured findings and one summary comment.
Clean reviews get the `white_check_mark` approval setting (shown as ✅ in the summary) and reviews needing changes get the `x` denial setting (shown as ❌). GitHub has no native checkmark or X reaction, so Protocol maps these settings to its supported reaction contents and shows the exact badges in the summary.
The review decision mode is `comment_only`; Protocol does not approve, request changes, or merge pull requests automatically.

The push job runs only for pushes to `main`. Protocol's `push_analysis` configuration scopes automatic analysis to `XiONDiGiTaL/EmblemWeave` and `main`. The check run reports the analyzed range, commit count, changed-file counts, severity counts, confirmed versus advisory findings, AI availability, completeness, file and line references, recommendations, and annotations for valid changed lines. Conclusions are `success`, `failure` when a confirmed finding meets `fail_check_on`, or `neutral` for incomplete or advisory-only results. AI findings are advisory and unconfirmed. Push analysis does not post commit comments.

Issue classification is limited to newly opened issues. Existing-issue modify, backfill, and reclassify are disabled.
Comments are disabled, missing labels are never created, and configured labels reuse the existing repository labels `crash`, `bug`, `graphics`, `performance`, `audio`, `build`, `cinematics`, and `update`. Multiple matching labels are allowed. Issue reactions are disabled.

## Permissions
The workflow starts with `permissions: {}` and grants each job only what it needs:

| Job | Permissions |
| --- | --- |
| `review` | `contents: read`, `pull-requests: write`, `issues: write`, `checks: write` |
| `push` | `contents: read`, `checks: write` |
| `issues` | `contents: read`, `issues: write` |
| `intelligence` | `contents: read`, `pull-requests: read`, `issues: read` |
No job gets `contents: write`. The review job needs `issues: write` to create and update its summary comment and reactions. The push job has only read access to repository data and write access to its own commit check run. The issues job needs `issues: write` only to apply labels. The intelligence job is read-only because `repository_intelligence.publish_report` is `false`.

## Secrets and AI providers
Add any needed provider key as a repository or organization secret in GitHub Actions. The workflow only references these secret names; it contains no credential values:

- `OPENROUTER_API_KEY`: OpenRouter free models.
- `GROQ_API_KEY`: Groq free-tier models.
- `PROTOCOL_AI_API_KEY`: optional custom-provider key.
- `AI_API_KEY`: optional first-provider key passed to the action input.

`github.token` is passed as the action's GitHub token and is never sent to an AI provider. Protocol uses free-only inference and falls back when a provider is missing or fails. Push AI analysis uses the same free-only provider settings.

Deterministic checks, secret scanning, and repository intelligence still run without an AI key.
Issue classification needs at least one configured provider key; if no provider is available, Protocol applies no labels. The issue job has no write path for closing or commenting on issues. If no AI provider is available for push analysis, deterministic findings are still reported and the check summary notes that AI is unavailable.

## Push analysis
The `push_analysis` block in `.github/protocol.yml` enables automatic push analysis for `XiONDiGiTaL/EmblemWeave` on `main`. Other repositories must explicitly list themselves in `push_analysis.repositories`.
It sets `minimum_severity: low`, `fail_check_on: high`, `ai.enabled: true`, duplicate suppression, an annotation limit of 50, and bounded limits for changed files, retrieved content, and commit range. Pushes that exceed a limit are reported as incomplete/neutral, not silently truncated.
The push job uses the dedicated concurrency group `protocol-push-${{ github.ref }}` so concurrent pushes queue instead of cancelling. History is keyed by repository, branch, commit SHA, and analysis version and stored in the check run output; duplicate suppression skips an existing check run unless a forced, version, or configured reanalysis applies. The push job runs no repository scripts, builds, tests, or dependencies.

## Duplicate and failure behavior
Protocol is safe to run again: reviews skip an already-reviewed head commit unless `force` is set, summary comments are reused, findings are fingerprinted, labels already applied are skipped, and PR reactions replace only Protocol's previous reactions.
Push analysis reuses its check run for the same repository, branch, commit, and analysis version when duplicate suppression is enabled; forced or version reanalysis updates the existing check run in place.
Issue classification may re-run on a repeated event when no state is available, but label and reaction writes are idempotent and missing labels are not created.

Protocol handles GitHub rate limits, permission errors, malformed responses, and provider failures with bounded retries and fallbacks.
A missing token or invalid configuration stops the run before writes.

## Safe testing

Run the repository integration checks from the repository root:

```text
python -m unittest tools.test_protocol_integration -v
```

The test uses only the Python standard library.
It checks the pinned action SHA, triggers, least-privilege permissions, required labels, reactions, push analysis configuration and concurrency, duplicate protection, and the absence of issue comment or close paths in the integration files.

For the Protocol action's own behavior tests, clone Protocol and run its test suite in a temporary checkout:

```text
npm ci
npm test
```
Test workflow changes in a fork or a temporary repository with test issues and pull requests before enabling them here. Check that a test issue receives labels but no comment or state change, that a test PR receives one summary comment without an automatic merge, and that a test push to `main` produces one `PRØTOCOL / Push Analysis` check run without running pushed code.
Do not add `actions/checkout` to the review or push jobs or change the workflow to `pull_request_target` without reviewing the security impact and repository policy.
