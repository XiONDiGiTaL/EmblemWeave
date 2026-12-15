# Protocol automation

EmblemWeave uses [Protocol](https://github.com/XiONDiGiTaL/protocol) as a GitHub Action for pull request review, new-issue classification, and weekly repository intelligence. The action is external to this repository; its source and `dist/action.cjs` are not copied here.

The integration has two files:

- `.github/workflows/protocol.yml` runs the action.
- `.github/protocol.yml` configures review checks, issue labels, reactions, and repository intelligence.

## Action pin

The workflow uses the full commit SHA `8c66bbe710fdebe9fd4a0f0b3154b93ca2ff2490` from Protocol's `main` branch. That commit includes the PR reaction settings and free-provider selection used by `.github/protocol.yml`. The `v1` tag is older and does not include those features.

To update Protocol, inspect the new Protocol commit and its tests, change the pinned SHA in all three jobs, and run the checks in [Safe testing](#safe-testing). Do not replace the SHA with a moving branch or tag.

## Workflow behavior

| Event | Job | What it does |
| --- | --- | --- |
| `pull_request` `opened`, `reopened`, `synchronize`, `ready_for_review` | `review` | Reviews same-repository pull requests. It reads the complete diff and relevant base source. It does not check out or run pull request code. |
| `issues` `opened` | `issues` | Classifies only the new issue and applies existing repository labels. It does not edit, comment on, or close issues. |
| Weekly `schedule`, or manual `workflow_dispatch` with mode `intelligence` | `intelligence` | Writes the repository report and uploads it as the `protocol-intelligence-report` artifact. It does not publish a report issue. |
| `workflow_dispatch` with mode `review` and `pr_number` | `review` | Reviews the selected pull request. Use `force` to review the same commit again. |

Fork pull requests are skipped by the automatic lane because the workflow uses `pull_request`, not `pull_request_target`. A maintainer can run the manual review mode after checking that the request is safe to review.

The review job posts structured findings and one summary comment. Clean reviews get the `white_check_mark` approval setting (shown as ✅ in the summary) and reviews needing changes get the `x` denial setting (shown as ❌). GitHub has no native checkmark or X reaction, so Protocol maps these settings to its supported reaction contents and shows the exact badges in the summary. The review decision mode is `comment_only`; Protocol does not approve, request changes, or merge pull requests automatically.

Issue classification is limited to newly opened issues. Existing-issue modify, backfill, and reclassify are disabled. Comments are disabled, missing labels are never created, and configured labels reuse the existing repository labels `crash`, `bug`, `graphics`, `performance`, `audio`, `build`, `cinematics`, and `update`. Multiple matching labels are allowed. Issue reactions are disabled.

## Permissions

The workflow starts with `permissions: {}` and grants each job only what it needs:

| Job | Permissions |
| --- | --- |
| `review` | `contents: read`, `pull-requests: write`, `issues: write`, `checks: write` |
| `issues` | `contents: read`, `issues: write` |
| `intelligence` | `contents: read`, `pull-requests: read`, `issues: read` |

No job gets `contents: write`. The review job needs `issues: write` to create and update its summary comment and reactions. The issues job needs `issues: write` only to apply labels. The intelligence job is read-only because `repository_intelligence.publish_report` is `false`.

## Secrets and AI providers

Add any needed provider key as a repository or organization secret in GitHub Actions. The workflow only references these secret names; it contains no credential values:

- `OPENROUTER_API_KEY` — OpenRouter free models.
- `GROQ_API_KEY` — Groq free-tier models.
- `PROTOCOL_AI_API_KEY` — optional custom-provider key.
- `AI_API_KEY` — optional first-provider key passed to the action input.

`github.token` is passed as the action's GitHub token and is never sent to an AI provider. Protocol uses free-only inference and falls back when a provider is missing or fails.

Deterministic checks, secret scanning, and repository intelligence still run without an AI key. Issue classification needs at least one configured provider key; if no provider is available, Protocol applies no labels. The issue job has no write path for closing or commenting on issues.

## Duplicate and failure behavior

Protocol is safe to run again: reviews skip an already-reviewed head commit unless `force` is set, summary comments are reused, findings are fingerprinted, labels already applied are skipped, and PR reactions replace only Protocol's previous reactions. Issue classification may re-run on a repeated event when no state is available, but label and reaction writes are idempotent and missing labels are not created.

Protocol handles GitHub rate limits, permission errors, malformed responses, and provider failures with bounded retries and fallbacks. A missing token or invalid configuration stops the run before writes.

## Safe testing

Run the repository integration checks from the repository root:

```text
python -m unittest tools.test_protocol_integration -v
```

The test uses only the Python standard library. It checks the pinned action SHA, triggers, least-privilege permissions, required labels, reactions, duplicate protection, and the absence of issue comment or close paths in the integration files.

For the Protocol action's own behavior tests, clone Protocol and run its test suite in a temporary checkout:

```text
npm ci
npm test
```

Test workflow changes in a fork or a temporary repository with test issues and pull requests before enabling them here. Check that a test issue receives labels but no comment or state change, and that a test PR receives one summary comment without an automatic merge. Do not add `actions/checkout` to the review job or change the workflow to `pull_request_target` without reviewing the security impact and repository policy.
