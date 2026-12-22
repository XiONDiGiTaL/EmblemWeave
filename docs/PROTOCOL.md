# Protocol automation

EmblemWeave uses [Protocol](https://github.com/XiONDiGiTaL/protocol) as a GitHub Action for pull request review, new-issue classification, read-only issue triage, weekly repository intelligence, and push analysis of `main`. The action is external to this repository; its source and `dist/action.cjs` are not copied here.

The integration has two files:

- `.github/workflows/protocol.yml` runs all five jobs: review, issue classification, issue triage, repository intelligence, and push analysis.
- `.github/protocol.yml` configures review checks, NVIDIA NIM free-endpoint AI provider and model settings, repository guidance, issue labels, triage limits, reactions, repository intelligence, and push analysis.

## Action pin

The workflow uses the full commit SHA `791860f47b150535356b46fa9f244a76db6f348c` from Protocol's `feat/nvidia-intelligence` branch (Protocol pull request #9). That commit is immutable and includes API-only reviews for pull requests from any source repository, the six `pull_request_target` review events, `passed`, `failed`, `blocked` and `incomplete` review outcomes, draft-aware review history, validation and revalidation before writes, blocked and incomplete reporting for read failures, the PR reaction settings, free-provider selection including NVIDIA NIM, evidence-backed AI findings with explicit verification labels, explicit AI analysis statuses, trusted `repository_guidance`, read-only issue triage with independent reference verification, template triage support, token-limit diagnostics for reasoning models, safe Semgrep `auto` to `p/default` mapping with stderr diagnostics, native push analysis, and the combined workflow template used by `.github/protocol.yml`. The `v1` tag is older and does not include those features.

To update Protocol, inspect the new Protocol commit and its tests, change the pinned SHA in all five jobs in `.github/workflows/protocol.yml`, update the SHA in this document and `tools/test_protocol_integration.py`, and run the checks in [Safe testing](#safe-testing). Do not replace the SHA with a moving branch or tag. When Protocol pull request #9 merges, the same commit remains pinned from `main`.

## Workflow behavior

| Event | Workflow / job | What it does |
| --- | --- | --- |
| `pull_request_target` `opened`, `reopened`, `synchronize`, `ready_for_review`, `converted_to_draft`, `review_requested` | `protocol.yml` / `review` | Reviews every pull request whose base repository is EmblemWeave, including internal branches, fork pull requests, external head repositories and drafts. It loads configuration from the base commit and reads the diff and relevant head source through the GitHub API. It does not check out or run pull request code. Draft pull requests are reviewed but never approved. The job installs pinned Semgrep `1.190.0` before running the action; set repository variable `PROTOCOL_INSTALL_SEMGREP` to `false` to skip that install. The install step has no secrets and runs no repository code. The configured `semgrep.config: auto` maps to the explicit `p/default` ruleset because Semgrep runs with metrics disabled. |
| `issues` `opened` | `protocol.yml` / `issues` | Classifies only the new issue and applies existing repository labels. It does not edit, comment on, or close issues. |
| `issues` `opened` | `protocol.yml` / `triage` | Runs read-only issue triage: intake, classification, repository investigation with ranked source files and related history, AI evaluation, independent verification, outcome selection, and an evidence-based report. It never modifies, labels, edits, comments on, or closes the issue. |
| `workflow_dispatch` with mode `triage` and `issue_number` | `protocol.yml` / `triage` | Triages the selected issue read-only and uploads `.protocol-state/triage-report.md` as the `protocol-triage-report` artifact. |
| Weekly `schedule`, or manual `workflow_dispatch` with mode `intelligence` | `protocol.yml` / `intelligence` | Writes the repository report and uploads it as the `protocol-intelligence-report` artifact. Provider secrets are available so optional AI insights can run; deterministic sections still run without AI. It does not publish a report issue. |
| `workflow_dispatch` with mode `review` and `pr_number` | `protocol.yml` / `review` | Reviews the selected pull request. Use `force` to review the same commit again. Optional `ai_provider` and `ai_model` inputs override the provider and model for a manual run only. |
| `push` to `main` | `protocol.yml` / `push` | Analyzes the pushed commit range through the GitHub API and reports one commit check run named `PRØTOCOL / Push Analysis`. It does not check out the commit or run repository scripts, builds, dependencies, or tests. Like the review job, it installs pinned Semgrep `1.190.0` by default and receives no secrets in the install step. |

The workflow has a top-level concurrency group with `cancel-in-progress: false` and `queue: max` for all events, including `push`. The `push` job also has its own `protocol-push-${{ github.ref }}` concurrency group with `cancel-in-progress: false` and `queue: max`. A new push waits instead of cancelling an active push analysis, and pending push analyses are queued instead of replacing each other (up to GitHub's limit of 100 pending runs per group). None of the concurrency groups cancels an in-progress run. The review job uses the top-level queued group without a separate cancelling review group, so repeated review events wait in order. Protocol revalidates the head SHA and draft state before every write and skips stale results.

## Pull request eligibility and Actions policy

Every pull request that targets `XiONDiGiTaL/EmblemWeave` is eligible for automatic review. The workflow has no head-repository guard and no same-repository guard, so internal branches, fork pull requests, external head repositories, first-time contributors, drafts, reopened pull requests, force pushes and updated commits use the same review pipeline. Eligibility is based only on the fetched pull request's base repository.

The review job runs on `pull_request_target` for the six supported review events. The action validates the event and the fetched pull request snapshot, loads `.github/protocol.yml` from the base commit, and fetches head content from the recorded head SHA through the GitHub API. It never checks out or executes pull request code. It revalidates the head SHA and draft state before every write, so results from a stale or changed pull request are not published. Changes to workflows, actions, Protocol configuration, dependency manifests and scripts in the head are listed as security-sensitive for human review.

GitHub public repositories block `pull_request_target` by default since December 2, 2026. Before automatic reviews can run, a repository administrator must create a narrowly scoped Actions event policy that targets `.github/workflows/protocol.yml` and allows `pull_request_target`. Without that policy, GitHub fails the run before any job starts with `startup_failure` and no logs.

An event policy is an allowlist for the targeted workflow file. Because `.github/workflows/protocol.yml` also runs on `push`, `issues`, `schedule` and `workflow_dispatch`, the policy must allow all five events. Restricting this file to `pull_request_target` alone would block push analysis, issue classification, scheduled intelligence and manual runs. The policy example in this repository therefore lists every event in the workflow trigger list; update both lists together when a trigger changes.

To create the policy in GitHub, open Settings > Actions > Policies, create an Active policy for the workflow path `.github/workflows/protocol.yml`, and allow all five events under restricted events. Or use the REST API with repository administration permission:

```bash
cat > protocol-policy.json <<'EOF'
{
  "name": "Allow pull_request_target for PRØTOCOL review",
  "enforcement": "active",
  "conditions": {
    "workflow_path": {
      "include": [".github/workflows/protocol.yml"],
      "exclude": []
    }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": {
        "allowed_events": ["pull_request_target", "push", "issues", "schedule", "workflow_dispatch"]
      }
    }
  ]
}
EOF

gh api -X POST repos/XiONDiGiTaL/EmblemWeave/actions/policies \
  -H "Accept: application/vnd.github+json" \
  -H "X-GitHub-Api-Version: 2026-03-10" \
  --input protocol-policy.json
```

Scope the policy to this workflow file only and list every event the file uses so other workflows remain protected by the default block. The review job must keep running the action from its pinned commit SHA from the base workflow, without `actions/checkout` or shell commands. Pass secrets only to the PRØTOCOL action step. PRØTOCOL reads configuration from the base commit and sends only bounded, redacted diff and context excerpts to AI providers; it never sends the GitHub token to an AI provider.

If the repository cannot use `pull_request_target`, maintainers can review any pull request manually through `workflow_dispatch`:

```text
gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave -f mode=review -f pr_number=<number> -f force=false
```

A pull request whose head repository is deleted or inaccessible is reported as blocked or incomplete instead of passing. Unsupported pull request actions, such as `closed`, are skipped by the action even if a caller subscribes to them.

## Review outcomes and comments

The review job posts structured findings and one summary comment. Each review reports one outcome:

- `passed`: all configured required checks ran and no finding met the failure threshold. A clean review is not an approval and does not prove that unexecuted repository tests passed.
- `failed`: at least one confirmed finding met `fail_check_on`.
- `blocked`: missing head content, a permission limit or another environmental limit prevented required analysis. The check conclusion is neutral and the summary explains the limit.
- `incomplete`: analysis limits, tool failures or an unavailable enabled AI provider left analysis incomplete. The check conclusion is neutral and the summary explains what was not verified.

The action output `analysis_complete` is false for blocked, incomplete and skipped analysis. If a finding fails the check while blocked or incomplete inputs remain, the analysis stays incomplete. A blocked or incomplete review never means the pull request is clean.

Reports separate deterministic results from AI results. They include the repository and PR identifiers, reviewed commit SHA, counts of changed files, retrieved files, and analyzed files, deterministic scanner results, AI provider and model, AI analysis status, verified deterministic findings, unverified AI suggestions, skipped stages and reasons, errors, limitations, and overall completeness. AI statuses are explicit: `completed with findings`, `completed with no findings`, `skipped`, `disabled`, `unavailable`, and `failed`. A pull request with zero changed files is reported as `No changed files to analyze`, marks AI as skipped, and is incomplete rather than a successful review. AI findings are advisory and unverified; each requires an evidence field and a valid changed-file path and line reference, and AI never approves or merges a pull request. Deterministic scans and checks still run when NVIDIA is unavailable.

Clean reviews get the `white_check_mark` approval setting (shown as ✅ in the summary) and reviews needing changes get the `x` denial setting (shown as ❌). GitHub has no native checkmark or X reaction, so Protocol maps these settings to its supported reaction contents and shows the exact badges in the summary. The review decision mode is `comment_only`; Protocol does not approve, request changes, or merge pull requests automatically. Draft pull requests are never approved. A new head SHA triggers a new review; `converted_to_draft` and `ready_for_review` trigger a fresh evaluation when the draft state changes. A repeated event for the same commit and draft state is skipped unless `force` is set. Before any write, Protocol re-fetches the pull request and skips publication if the head SHA or draft state changed during analysis.

Issue classification is limited to newly opened issues. Existing-issue modify, backfill, and reclassify are disabled. Comments are disabled, missing labels are never created, and configured labels reuse the existing repository labels `crash`, `bug`, `graphics`, `performance`, `audio`, `build`, `cinematics`, and `update`. Multiple matching labels are allowed. Issue reactions are disabled.

Read-only issue triage uses `issues.triage` settings and the `operations.triage` AI operation. It retrieves the issue, comments, repository tree, keyword-ranked source and documentation files within its context and character budgets, related issues and pull requests, and recent commits. It evaluates contributor-proposed fixes and distinguishes valid, already implemented, superseded, still needed, regressive, and risky suggestions. Supported outcomes are `confirmed_actionable_bug`, `confirmed_regression`, `valid_feature_request`, `needs_additional_information`, `duplicate`, `already_resolved`, `cannot_reproduce`, `invalid_or_unsupported`, and `requires_maintainer_decision`. Protocol independently verifies cited file paths, line ranges, and issue, pull request, and commit references, and downgrades unsupported duplicate, already-resolved, or confirmed-bug outcomes. Triage never closes, relabels, edits, or comments on an issue, never runs untrusted code, and never claims tests, builds, or reproduction steps were executed. Reports clearly show any skipped steps, unavailable AI status, verification warnings, and confidence. The issue job keeps `issues: write` only to apply labels; the separate triage job has read-only permissions.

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
| `protocol.yml` / `triage` | `contents: read`, `issues: read`, `pull-requests: read` |
| `protocol.yml` / `intelligence` | `contents: read`, `pull-requests: read`, `issues: read` |
| `protocol.yml` / `push` | `contents: read`, `checks: write` |

No job gets `contents: write`. The review job needs `issues: write` to create and update its summary comment and reactions. The issues job needs `issues: write` only to apply labels. The triage job is read-only and cannot modify issues; it only writes a local report and uploads an artifact. The intelligence job is read-only because `repository_intelligence.publish_report` is `false`. The push job needs only `contents: read` and `checks: write`; it does not receive `pull-requests: write` or `issues: write`.

## Secrets and AI providers

Add provider keys as repository or organization secrets in GitHub Actions. The workflow only references these secret names; it contains no credential values:

- `NVIDIA_API_KEY`: NVIDIA NIM free-endpoint API key. This is the configured primary provider for EmblemWeave.
- `OPENROUTER_API_KEY`: optional OpenRouter free models for future provider changes.
- `GROQ_API_KEY`: optional Groq free-tier models for future provider changes.
- `PROTOCOL_AI_API_KEY`: optional custom-provider key for future provider changes.

The secret `NVIDIA_API_KEY` is configured on `XiONDiGiTaL/EmblemWeave`. Never place a key in `.github/protocol.yml`, workflow YAML, documentation, reports, logs, or commits. Each AI job passes the secret through its step `env:` map only; pull request code never receives these secrets because the review job does not check out or execute pull request code. `github.token` is passed as the action's GitHub token and is never sent to an AI provider.

### NVIDIA NIM configuration

`.github/protocol.yml` selects the NVIDIA NIM provider with `free_only: true`, `priority: [nvidia]`, `fallback_behavior: fail`, `timeout_ms: 300000`, `max_output_tokens: 32000`, `max_context_chars: 90000`, and `max_context_files: 16`. It uses the official OpenAI-compatible endpoint `https://integrate.api.nvidia.com/v1/chat/completions` with `Authorization: Bearer $NVIDIA_API_KEY`. No model identifier or endpoint is hardcoded in PRØTOCOL source; change `pull_requests.ai.model`, `pull_requests.ai.providers.nvidia.model`, or `pull_requests.ai.operations.<operation>.model` to change the model without code changes. The base URL can be changed with `pull_requests.ai.providers.nvidia.base_url`, and the key variable name with `providers.nvidia.api_key_env`.

The primary model is `nvidia/nemotron-3.5-lightning-30b-a3b`. NVIDIA's catalog lists it as a Free Endpoint with Reasoning Supported, Structured Output Supported, and a 1M token context window. It handles multi-file architectural reasoning and is used for triage, issue classification, repository intelligence, and push analysis. Reasoning tokens count against `max_output_tokens` and are spent before the final JSON answer. Live probes showed that the reasoning budget varies with prompt size: a 37k-character prompt completed at `16000` tokens after 4431 reasoning tokens, but a full multi-file review prompt consumed `16000` reasoning tokens with an empty final completion. The configuration therefore uses the maximum `max_output_tokens: 32000` and a `300000` ms timeout, and PRØTOCOL reports an empty completion at the token limit as an invalid response with a clear token-limit message. For PR review, `pull_requests.ai.operations.review.model` overrides the primary model with `poolside/laguna-xs-2.1`: NVIDIA lists it as a Free Endpoint with a 262K token context window, a live probe completed a 37k-character prompt in about 50 seconds with 0 reasoning tokens and valid JSON, and it is not marked as supporting structured output in NVIDIA's catalog even though its JSON output works through the prompt and the provider's JSON-mode fallback. Using a per-operation model keeps review fast and reliable while preserving nemotron reasoning for triage. `qwen/qwen4-35b-a3b` is not used because NVIDIA lists it as a Partner Endpoint only, and PRØTOCOL's free-only policy blocks partner or paid models. Manual `workflow_dispatch` runs can still pass `ai_provider` or `ai_model` to override the primary provider or model.

The workflow supports manual provider and model overrides through the optional `workflow_dispatch` inputs `ai_provider` and `ai_model`; normal event runs use `.github/protocol.yml`. Because `fallback_behavior` is `fail` and no other provider is configured, PRØTOCOL never silently substitutes another model or provider and never pretends NVIDIA ran if the request fails. Missing credentials, authentication failures, rate limits, provider outages, timeouts, and malformed responses are reported as unavailable or failed with a reason. Free NVIDIA endpoints have rate limits and trial-use terms set by NVIDIA; PRØTOCOL uses bounded retries with backoff, honors retry delays only within its configured limit, validates responses, enforces context and token budgets, and never retries indefinitely or buys paid capacity.

`repository_guidance` supplies trusted EmblemWeave context to review, push, classification, and triage prompts: the Rust launcher, Windows and Linux implementations and parity, official Linux AppImage distribution, recompilation, game integration, Trinity, NxModApi, native libraries and shared objects, Linux code-mod support, graphics and rendering, shaders, AMD GPU compatibility, Steam Deck considerations, and Windows/Linux build differences. All repository files, diffs, issue bodies, and comments remain untrusted data with prompt-injection defenses. Sensitive files and secret values are excluded or redacted from prompts and reports.

Deterministic checks, secret scanning, and repository intelligence still run without an AI key. Issue classification needs at least one configured provider key; if no provider is available, Protocol applies no labels. The issue job has no write path for closing or commenting on issues. Push analysis still runs deterministic and advisory scanners without an AI key and marks AI analysis unavailable in the check report. To disable an AI operation, set its `operations.<name>.enabled` flag to `false`; to disable all AI, set `pull_requests.ai.enabled: false`. Deterministic review, classification safety guards, triage context reporting, push scans, and repository intelligence keep working.

## Duplicate and failure behavior

Protocol is safe to run again: reviews skip an already-reviewed head commit unless the draft state changed or `force` is set, summary comments are reused, findings are fingerprinted, labels already applied are skipped, and PR reactions replace only Protocol's previous reactions. Issue classification may re-run on a repeated event when no state is available, but label and reaction writes are idempotent and missing labels are not created.

Review history, commit-context, existing-check and base-tree read failures mark a review incomplete instead of crashing or silently passing. Changed-file list failures produce a blocked review. If the pull request cannot be revalidated, or its head SHA or draft state changes during analysis, publication is skipped.

Push analysis uses a stable external ID based on repository, branch, pushed commit, and analysis version, and carries forward open findings through a marker in the previous push check run. `reanalysis: version_change` updates an existing check run for the same version instead of creating duplicates. `duplicate_suppression` limits repeated annotations for already-open findings.

Protocol handles GitHub rate limits, permission errors, malformed responses, and provider failures with bounded retries and explicit statuses. With `fallback_behavior: fail`, NVIDIA failures do not silently switch to another model or provider; the report shows the provider, model, status, and reason. A missing token or invalid configuration stops the run before writes. A review still posts if its check run cannot be created, and the warning includes the failing GitHub API method and status. Push analysis stops with the API error if its check run cannot be created because the check is its only report. Incomplete push analysis, including comparison or retrieval limits, is reported explicitly rather than as a clean result.

## Diagnostics and troubleshooting

Use these commands to inspect workflow and check-run results:

```text
gh run list --repo XiONDiGiTaL/EmblemWeave --workflow protocol.yml --event pull_request_target
gh run list --repo XiONDiGiTaL/EmblemWeave --workflow protocol.yml --event workflow_dispatch
gh run list --repo XiONDiGiTaL/EmblemWeave --workflow protocol.yml --event push
gh run view <run-id> --repo XiONDiGiTaL/EmblemWeave --log
gh api repos/XiONDiGiTaL/EmblemWeave/commits/<sha>/check-runs
gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave --ref feat/protocol-nvidia-intelligence -f mode=triage -f issue_number=<number>
```

Common diagnoses:

- No workflow run for a pull request: the event type is not subscribed, the pull request targets another repository, or repository policy blocks the event.
- Run conclusion `startup_failure` or failure with zero jobs: GitHub blocked `pull_request_target` before any job started. Confirm the Actions event policy allows `pull_request_target` for `.github/workflows/protocol.yml` only. If policy cannot allow it, use the manual review command above. Do not disable unrelated protections or add `actions/checkout`.
- Run conclusion `action_required`: GitHub held the workflow for approval under repository policy.
- Review job skipped or review skipped: the head commit and draft state already have a Protocol review, the draft state did not change, or the workflow was dispatched without `pr_number`. Use `force: true` to re-review the same commit.
- Review summary says blocked or incomplete: read the listed limits. Missing head content or a permission limit gives `blocked`; tool failures, analysis limits or an unavailable enabled AI provider give `incomplete`. A neutrally concluded check is not a clean review.
- Push analysis missing, neutral, or incomplete: confirm the push targets `main`, check that `.github/protocol.yml` on the pushed commit contains `push_analysis` for this repository and branch, and inspect the check-run output. Missing Semgrep or AI keys causes an incomplete or neutral result, not a clean result.
- `checks: write` or HTTP 403: confirm the job permissions and repository Actions policy allow the workflow token to create checks. The action logs the API method and path without logging tokens.
- Triage skipped or unavailable: confirm the manual dispatch includes `issue_number`, the triage job has `contents: read`, `issues: read`, and `pull-requests: read`, and `NVIDIA_API_KEY` is configured. A report marked unavailable or failed is not a completed triage. Download the `protocol-triage-report` artifact to inspect references, warnings, and verification status.

## Safe testing

Run the repository integration checks from the repository root:

```text
python -m unittest tools.test_protocol_integration -v
```

The test and its local workflow simulator use only the Python standard library. The simulator evaluates the workflow's event triggers, job conditions, action input wiring and secret environment against synthetic GitHub event payloads, including draft, fork, deleted-fork-head and manual `workflow_dispatch` events for review, triage, and intelligence. It does not run the external Protocol action. The check also verifies the pinned action SHA in `.github/workflows/protocol.yml`, the six `pull_request_target` review events, triggers including `push` to `main`, five jobs, `NVIDIA_API_KEY` environment wiring, least-privilege read-only triage permissions, the triage report artifact, the pinned Semgrep install steps in review and push with no checkout or secrets, `repository_guidance`, push and workflow concurrency including `queue: max`, required labels, reactions, push-analysis configuration, and the absence of issue comment or close paths and checkout steps in the integration files.

For the Protocol action's own behavior tests, clone Protocol and run its test suite in a temporary checkout:

```text
npm ci
npm test
```

Routine tests use local fake GitHub, AI, and OSV servers and never call live NVIDIA. To verify real NVIDIA connectivity, authentication, the official endpoint, and structured response validation from a local Protocol checkout with the key available, run the explicit opt-in live test:

```text
PROTOCOL_LIVE_NVIDIA=1 PROTOCOL_LIVE_NVIDIA_KEY_FILE=<path-to-key-file> npm run test:live:nvidia
```

Test workflow changes in a fork or a temporary repository with test issues, pull requests, and a push to the analyzed branch before enabling them here. Include a pull request from a fork or an external head repository and a draft pull request. Check that a test issue receives labels but no comment or state change, that a test PR receives one summary comment without an automatic merge, and that a test push creates or updates one `PRØTOCOL / Push Analysis` check run without checking out code. For a public repository, verify the Actions event policy allows `pull_request_target` for the review workflow file before expecting automatic reviews. For manual validation without a dummy pull request, use:

```text
gh workflow run protocol.yml --repo XiONDiGiTaL/EmblemWeave -f mode=review -f pr_number=<number> -f force=false
```

Do not add `actions/checkout` or arbitrary shell commands to the review or push jobs. The only shell steps allowed are the pinned Semgrep `1.190.0` install steps in the review and push jobs: they run a static pipx install command, receive no secret environment variables, and run before the action step. Set repository variable `PROTOCOL_INSTALL_SEMGREP` to `false` to skip the install; skipping it while `semgrep.enabled` is true produces an incomplete analysis rather than a silent pass. The review job is safe on `pull_request_target` because the action runs from the pinned commit and inspects head content only through the GitHub API. The triage job is read-only: it has no `issues: write` permission, never checks out or executes repository or issue code, never runs shell commands, and never runs contributor-supplied commands. Any change that checks out or executes pull request code requires a new security review and a narrower policy.
