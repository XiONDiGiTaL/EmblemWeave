#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the Protocol workflow and configuration without network access.

Run from the repository root:  python -m unittest tools.test_protocol_integration -v
The test and its local workflow simulator use only the Python standard library.
They evaluate the workflow's event triggers, job conditions, step input wiring
and secret environment against synthetic GitHub event payloads, in addition to
checking the integration files. They do not call GitHub or run the live
workflow or the external Protocol action.
"""
from __future__ import annotations

import json
import re
import unittest
from pathlib import Path

try:
    from tools.workflow_simulator import (
        TEST_GITHUB_TOKEN,
        TEST_REPOSITORY,
        TEST_SECRETS,
        make_pull_request_event,
        parse_mapping,
        run_workflow,
    )
except ModuleNotFoundError:  # Allow running this file directly from tools/.
    from workflow_simulator import (  # type: ignore[no-redef]
        TEST_GITHUB_TOKEN,
        TEST_REPOSITORY,
        TEST_SECRETS,
        make_pull_request_event,
        parse_mapping,
        run_workflow,
    )

ROOT = Path(__file__).resolve().parents[1]
CONFIG_PATH = ROOT / ".github" / "protocol.yml"
WORKFLOW_PATH = ROOT / ".github" / "workflows" / "protocol.yml"
PUSH_WORKFLOW_PATH = ROOT / ".github" / "workflows" / "protocol-push.yml"
DOC_PATH = ROOT / "docs" / "PROTOCOL.md"
PINNED_SHA = "791860f47b150535356b46fa9f244a76db6f348c"
SUPPORTED_REVIEW_ACTIONS = (
    "opened",
    "reopened",
    "synchronize",
    "ready_for_review",
    "converted_to_draft",
    "review_requested",
)
PROVIDER_ENV_KEYS = (
    "OPENROUTER_API_KEY",
    "GROQ_API_KEY",
    "NVIDIA_API_KEY",
    "PROTOCOL_AI_API_KEY",
)
EXPECTED_JOBS = {"review", "issues", "triage", "intelligence", "push"}
SEMGREP_INSTALL_STEP_NAME = "Install Semgrep (optional)"
SEMGREP_INSTALL_CONDITION = "${{ vars.PROTOCOL_INSTALL_SEMGREP != 'false' }}"
SEMGREP_INSTALL_COMMAND = "\n".join(
    [
        'export PIPX_HOME="$HOME/.local/pipx"',
        'export PIPX_BIN_DIR="$HOME/.local/bin"',
        'pipx install --force "semgrep==1.190.0"',
        'echo "$PIPX_BIN_DIR" >> "$GITHUB_PATH"',
        '"$PIPX_BIN_DIR/semgrep" --version',
    ]
)
EXPECTED_LABELS = {
    "crash",
    "bug",
    "graphics",
    "performance",
    "audio",
    "build",
    "cinematics",
    "update",
}


class ProtocolIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.config_text = CONFIG_PATH.read_text(encoding="utf-8")
        cls.workflow_text = WORKFLOW_PATH.read_text(encoding="utf-8")
        cls.doc_text = DOC_PATH.read_text(encoding="utf-8")
        cls.config = parse_mapping(cls.config_text)
        cls.workflow = parse_mapping(cls.workflow_text)

    def assert_only_jobs_ran(self, run: dict, expected_jobs: set[str]) -> None:
        self.assertTrue(run["triggered"], "workflow did not trigger")
        active_jobs = {name for name, result in run["jobs"].items() if result["ran"]}
        self.assertEqual(active_jobs, expected_jobs)
        self.assertEqual(set(run["jobs"]), EXPECTED_JOBS)

    def review_step(self, run: dict) -> dict:
        self.assertTrue(run["triggered"], "workflow did not trigger")
        return self.action_step(run, "review")

    def assert_semgrep_install_step(self, step: dict, job_name: str) -> None:
        self.assertEqual(step["name"], SEMGREP_INSTALL_STEP_NAME, job_name)
        self.assertIsNone(step.get("uses"), job_name)
        self.assertEqual(step.get("env"), None, job_name)
        self.assertEqual(step.get("if"), SEMGREP_INSTALL_CONDITION, job_name)
        self.assertEqual(str(step.get("run", "")).strip(), SEMGREP_INSTALL_COMMAND, job_name)
        self.assertIn("semgrep==1.190.0", str(step.get("run", "")), job_name)
        self.assertNotIn("secrets.", str(step.get("run", "")), job_name)

    def action_step(self, run: dict, job_name: str) -> dict:
        self.assertTrue(run["jobs"][job_name]["ran"], f"{job_name} job did not run")
        matching = [
            step
            for step in run["jobs"][job_name]["steps"]
            if str(step.get("uses", "")).startswith("XiONDiGiTaL/protocol@")
        ]
        self.assertEqual(len(matching), 1, matching)
        return matching[0]

    def assert_secret_sources(self, step: dict) -> None:
        self.assertEqual(step["with_templates"].get("github_token"), "${{ github.token }}")
        self.assertNotIn("ai_api_key", step["with_templates"])
        self.assertEqual(
            step["env_templates"],
            {key: "${{ secrets." + key + " }}" for key in PROVIDER_ENV_KEYS},
        )

    def assert_review_step_wiring(
        self,
        step: dict,
        *,
        pr_number: str = "",
        force: str = "",
        ai_provider: str = "",
        ai_model: str = "",
    ) -> None:
        self.assertEqual(step["name"], "PRØTOCOL review")
        self.assertEqual(step["uses"], f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        self.assertIsNone(step["run"])
        self.assert_secret_sources(step)
        self.assertEqual(
            step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "mode": "review",
                "pr_number": pr_number,
                "force": force,
                "ai_provider": ai_provider,
                "ai_model": ai_model,
            },
        )
        self.assertEqual(
            step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )

    def test_action_references_are_immutable_commit_pins(self) -> None:
        uses = re.findall(r"^\s*uses:\s*(\S+)", self.workflow_text, flags=re.M)
        protocol_uses = [item for item in uses if item.startswith("XiONDiGiTaL/protocol@")]
        self.assertEqual(len(protocol_uses), 5, uses)
        for item in protocol_uses:
            self.assertEqual(item, f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        self.assertNotIn("@v1", self.workflow_text)
        self.assertNotIn("@main", self.workflow_text)
        for item in uses:
            self.assertRegex(item, r"@[0-9a-f]{40}$", item)

    def test_workflow_triggers_cover_required_events_only(self) -> None:
        triggers = self.workflow["on"]
        self.assertEqual(
            set(triggers),
            {"pull_request_target", "push", "issues", "schedule", "workflow_dispatch"},
        )
        self.assertNotIn("pull_request", triggers)
        review_types = triggers["pull_request_target"]["types"]
        self.assertEqual(set(review_types), set(SUPPORTED_REVIEW_ACTIONS))
        self.assertEqual(len(review_types), len(set(review_types)))
        self.assertEqual(set(triggers["push"]["branches"]), {"main"})
        self.assertEqual(set(triggers["issues"]["types"]), {"opened"})
        self.assertEqual(triggers["schedule"], [{"cron": "17 6 * * 1"}])
        dispatch_inputs = triggers["workflow_dispatch"]["inputs"]
        self.assertEqual(dispatch_inputs["mode"]["type"], "choice")
        self.assertIs(dispatch_inputs["mode"]["required"], True)
        self.assertEqual(dispatch_inputs["mode"]["default"], "review")
        self.assertEqual(set(dispatch_inputs["mode"]["options"]), {"review", "triage", "intelligence"})
        for name in ("pr_number", "issue_number", "ai_provider", "ai_model"):
            self.assertEqual(dispatch_inputs[name]["type"], "string", name)
            self.assertIs(dispatch_inputs[name]["required"], False, name)
        self.assertEqual(dispatch_inputs["force"]["type"], "boolean")
        self.assertIs(dispatch_inputs["force"]["default"], False)

    def test_workflow_has_review_issues_triage_intelligence_and_push_jobs(self) -> None:
        self.assertFalse(
            PUSH_WORKFLOW_PATH.exists(),
            "push analysis must stay in the single protocol.yml workflow",
        )
        jobs = self.workflow["jobs"]
        self.assertEqual(set(jobs), EXPECTED_JOBS)
        self.assertEqual(jobs["push"]["runs-on"], "ubuntu-latest")
        for job_name, job in jobs.items():
            self.assertIsInstance(job.get("steps"), list, job_name)
            run_steps = [step for step in job["steps"] if step.get("run") is not None]
            if job_name in {"review", "push"}:
                self.assertEqual(len(run_steps), 1, job_name)
                self.assert_semgrep_install_step(run_steps[0], job_name)
                self.assertIs(job["steps"][0], run_steps[0], f"{job_name} Semgrep install must be first")
            else:
                self.assertEqual(run_steps, [], job_name)
            for step in job["steps"]:
                self.assertFalse(
                    str(step.get("uses", "")).startswith("actions/checkout"),
                    job_name,
                )

    def test_review_and_push_install_pinned_semgrep_without_secrets(self) -> None:
        jobs = self.workflow["jobs"]
        for job_name in ("review", "push"):
            with self.subTest(job=job_name):
                steps = jobs[job_name]["steps"]
                install = steps[0]
                self.assert_semgrep_install_step(install, job_name)
                action_index = next(
                    index
                    for index, step in enumerate(steps)
                    if str(step.get("uses", "")).startswith("XiONDiGiTaL/protocol@")
                )
                self.assertLess(0, action_index, f"{job_name} Semgrep install must run before the action")
                self.assertNotIn("PROTOCOL_INSTALL_SEMGREP", str(install.get("env", "")))
                self.assertNotIn("NVIDIA_API_KEY", str(install), job_name)
        for job_name in ("issues", "triage", "intelligence"):
            self.assertEqual(
                [step for step in jobs[job_name]["steps"] if step.get("run") is not None],
                [],
                job_name,
            )

    def test_review_triggers_on_all_supported_pull_request_events_only(self) -> None:
        for action in SUPPORTED_REVIEW_ACTIONS:
            with self.subTest(action=action):
                run = run_workflow(
                    self.workflow,
                    "pull_request_target",
                    make_pull_request_event(action),
                )
                self.assert_only_jobs_ran(run, {"review"})
                self.assert_review_step_wiring(self.review_step(run))
        for action in ("closed", "edited", "labeled", "review_submitted"):
            with self.subTest(unsupported_action=action):
                run = run_workflow(
                    self.workflow,
                    "pull_request_target",
                    make_pull_request_event(action),
                )
                self.assertFalse(run["triggered"])
                self.assertEqual(run["jobs"], {})
        run = run_workflow(
            self.workflow,
            "pull_request",
            make_pull_request_event("opened"),
        )
        self.assertFalse(run["triggered"])

    def test_review_action_receives_expected_inputs_and_secret_environment(self) -> None:
        run = run_workflow(
            self.workflow,
            "pull_request_target",
            make_pull_request_event("opened"),
        )
        self.assert_only_jobs_ran(run, {"review"})
        step = self.review_step(run)
        self.assert_review_step_wiring(step)
        self.assertNotIn("OPENROUTER_API_KEY", step["with"])
        self.assertNotIn("github_token", step["env"])

    def test_all_protocol_jobs_wire_token_and_secrets_by_name(self) -> None:
        review_run = run_workflow(
            self.workflow,
            "pull_request_target",
            make_pull_request_event("opened"),
        )
        self.assert_review_step_wiring(self.review_step(review_run))

        issues_run = run_workflow(
            self.workflow,
            "issues",
            {"action": "opened", "issue": {"number": 5}},
        )
        self.assert_only_jobs_ran(issues_run, {"issues", "triage"})
        issues_step = self.action_step(issues_run, "issues")
        self.assertIsNone(issues_step["run"])
        self.assert_secret_sources(issues_step)
        self.assertEqual(
            issues_step["with"],
            {"github_token": TEST_GITHUB_TOKEN, "mode": "issues"},
        )
        self.assertEqual(
            issues_step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )
        triage_step = self.action_step(issues_run, "triage")
        self.assertIsNone(triage_step["run"])
        self.assertEqual(triage_step["name"], "PRØTOCOL issue triage")
        self.assertEqual(triage_step["uses"], f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        self.assert_secret_sources(triage_step)
        self.assertEqual(
            triage_step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "mode": "triage",
                "issue_number": "",
                "ai_provider": "",
                "ai_model": "",
            },
        )
        self.assertEqual(
            triage_step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )
        triage_steps = issues_run["jobs"]["triage"]["steps"]
        self.assertEqual(len(triage_steps), 2)
        triage_upload = next(
            step
            for step in triage_steps
            if str(step.get("uses", "")).startswith("actions/upload-artifact@")
        )
        self.assertRegex(triage_upload["uses"], r"@[0-9a-f]{40}$")
        self.assertIsNone(triage_upload["run"])
        self.assertEqual(
            triage_upload["with"],
            {
                "name": "protocol-triage-report",
                "path": ".protocol-state/triage-report.md",
                "if-no-files-found": "warn",
            },
        )

        intelligence_run = run_workflow(
            self.workflow,
            "schedule",
            {"schedule": "17 6 * * 1"},
        )
        self.assert_only_jobs_ran(intelligence_run, {"intelligence"})
        intelligence_step = self.action_step(intelligence_run, "intelligence")
        self.assertIsNone(intelligence_step["run"])
        self.assert_secret_sources(intelligence_step)
        self.assertEqual(
            intelligence_step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "mode": "intelligence",
                "ai_provider": "",
                "ai_model": "",
            },
        )
        self.assertEqual(
            intelligence_step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )
        intelligence_steps = intelligence_run["jobs"]["intelligence"]["steps"]
        self.assertEqual(len(intelligence_steps), 2)
        upload_step = next(
            step
            for step in intelligence_steps
            if str(step.get("uses", "")).startswith("actions/upload-artifact@")
        )
        self.assertRegex(upload_step["uses"], r"@[0-9a-f]{40}$")
        self.assertIsNone(upload_step["run"])
        self.assertEqual(
            upload_step["with"],
            {
                "name": "protocol-intelligence-report",
                "path": ".protocol-state/protocol-report.md",
                "if-no-files-found": "warn",
            },
        )

        push_run = run_workflow(self.workflow, "push", {"ref": "refs/heads/main"})
        self.assert_only_jobs_ran(push_run, {"push"})
        push_step = self.action_step(push_run, "push")
        self.assertIsNone(push_step["run"])
        self.assert_secret_sources(push_step)
        self.assertEqual(
            push_step["with"],
            {"github_token": TEST_GITHUB_TOKEN, "mode": "push"},
        )
        self.assertEqual(
            push_step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )

    def test_review_runs_for_draft_and_fork_pull_requests(self) -> None:
        scenarios = (
            ("draft opened", "opened", True, TEST_REPOSITORY),
            ("ready for review", "ready_for_review", False, TEST_REPOSITORY),
            ("converted to draft", "converted_to_draft", True, TEST_REPOSITORY),
            ("synchronize while draft", "synchronize", True, TEST_REPOSITORY),
            ("internal branch", "synchronize", False, TEST_REPOSITORY),
            ("fork opened", "opened", False, "external-contributor/EmblemWeave"),
            ("draft fork opened", "opened", True, "external-contributor/EmblemWeave"),
            ("reopened fork", "reopened", False, "external-contributor/EmblemWeave"),
            ("deleted fork head repository", "synchronize", False, None),
        )
        for label, action, draft, head_repo in scenarios:
            with self.subTest(scenario=label):
                payload = make_pull_request_event(action, draft=draft, head_repo=head_repo)
                self.assertEqual(payload["pull_request"]["draft"], draft)
                if head_repo is None:
                    self.assertIsNone(payload["pull_request"]["head"]["repo"])
                else:
                    self.assertEqual(
                        payload["pull_request"]["head"]["repo"]["full_name"],
                        head_repo,
                    )
                run = run_workflow(self.workflow, "pull_request_target", payload)
                self.assert_only_jobs_ran(run, {"review"})
                self.assertEqual(
                    run["context"]["github"]["event"]["pull_request"]["draft"],
                    draft,
                )
                self.assertEqual(
                    run["context"]["github"]["event"]["pull_request"]["head"]["repo"],
                    payload["pull_request"]["head"]["repo"],
                )
                self.assert_review_step_wiring(self.review_step(run))

    def test_manual_review_dispatch_input_wiring_and_gates(self) -> None:
        base_payload = {
            "ref": "refs/heads/main",
            "repository": {"full_name": TEST_REPOSITORY},
        }
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            base_payload,
            inputs={"mode": "review", "pr_number": "42", "force": "false"},
        )
        self.assert_only_jobs_ran(run, {"review"})
        self.assert_review_step_wiring(
            self.review_step(run),
            pr_number="42",
            force="false",
        )
        for raw_force, expected_force in (
            ("true", "true"),
            (True, "true"),
            ("false", "false"),
            (False, "false"),
        ):
            with self.subTest(force=raw_force):
                run = run_workflow(
                    self.workflow,
                    "workflow_dispatch",
                    base_payload,
                    inputs={
                        "mode": "review",
                        "pr_number": "42",
                        "force": raw_force,
                    },
                )
                self.assert_review_step_wiring(
                    self.review_step(run),
                    pr_number="42",
                    force=expected_force,
                )
        payload_with_pull_request = dict(base_payload)
        payload_with_pull_request["pull_request"] = {"number": 99}
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            payload_with_pull_request,
            inputs={"mode": "review", "pr_number": "42", "force": "false"},
        )
        self.assertEqual(
            self.review_step(run)["with"]["pr_number"],
            "42",
        )
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            base_payload,
            inputs={"pr_number": "7"},
        )
        self.assert_only_jobs_ran(run, {"review"})
        self.assert_review_step_wiring(
            self.review_step(run),
            pr_number="7",
            force="false",
        )
        for missing_pr in (
            {"mode": "review"},
            {"mode": "review", "pr_number": ""},
        ):
            with self.subTest(inputs=missing_pr):
                run = run_workflow(
                    self.workflow,
                    "workflow_dispatch",
                    base_payload,
                    inputs=missing_pr,
                )
                self.assert_only_jobs_ran(run, set())
                self.assertFalse(run["jobs"]["review"]["ran"])
                self.assertEqual(run["jobs"]["review"]["steps"], [])
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            base_payload,
            inputs={
                "mode": "review",
                "pr_number": "42",
                "force": "false",
                "ai_provider": "nvidia",
                "ai_model": "poolside/laguna-xs-2.1",
            },
        )
        self.assert_only_jobs_ran(run, {"review"})
        self.assert_review_step_wiring(
            self.review_step(run),
            pr_number="42",
            force="false",
            ai_provider="nvidia",
            ai_model="poolside/laguna-xs-2.1",
        )
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            base_payload,
            inputs={"mode": "intelligence", "pr_number": "42"},
        )
        self.assert_only_jobs_ran(run, {"intelligence"})
        self.assertFalse(run["jobs"]["review"]["ran"])
        intelligence_step = self.action_step(run, "intelligence")
        self.assert_secret_sources(intelligence_step)
        self.assertEqual(
            intelligence_step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "mode": "intelligence",
                "ai_provider": "",
                "ai_model": "",
            },
        )
        self.assertEqual(len(run["jobs"]["intelligence"]["steps"]), 2)

    def test_manual_triage_dispatch_is_read_only_and_wired(self) -> None:
        base_payload = {
            "ref": "refs/heads/feat/protocol-nvidia-intelligence",
            "repository": {"full_name": TEST_REPOSITORY},
        }
        run = run_workflow(
            self.workflow,
            "workflow_dispatch",
            base_payload,
            inputs={
                "mode": "triage",
                "issue_number": "77",
                "ai_provider": "nvidia",
                "ai_model": "nvidia/nemotron-3.5-lightning-30b-a3b",
            },
        )
        self.assert_only_jobs_ran(run, {"triage"})
        self.assertFalse(run["jobs"]["review"]["ran"])
        self.assertFalse(run["jobs"]["issues"]["ran"])
        step = self.action_step(run, "triage")
        self.assertIsNone(step["run"])
        self.assertEqual(step["uses"], f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        self.assert_secret_sources(step)
        self.assertEqual(
            step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "mode": "triage",
                "issue_number": "77",
                "ai_provider": "nvidia",
                "ai_model": "nvidia/nemotron-3.5-lightning-30b-a3b",
            },
        )
        self.assertEqual(
            step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )
        self.assertEqual(run["jobs"]["triage"]["steps"][0]["name"], "PRØTOCOL issue triage")
        for missing_issue in (
            {"mode": "triage"},
            {"mode": "triage", "issue_number": ""},
        ):
            with self.subTest(inputs=missing_issue):
                run = run_workflow(
                    self.workflow,
                    "workflow_dispatch",
                    base_payload,
                    inputs=missing_issue,
                )
                self.assert_only_jobs_ran(run, set())
                self.assertFalse(run["jobs"]["triage"]["ran"])
                self.assertEqual(run["jobs"]["triage"]["steps"], [])

    def test_review_is_skipped_for_non_review_workflow_events(self) -> None:
        cases = (
            ("push main", "push", {"ref": "refs/heads/main"}, {"push"}),
            ("schedule", "schedule", {"schedule": "17 6 * * 1"}, {"intelligence"}),
            (
                "issues opened",
                "issues",
                {"action": "opened", "issue": {"number": 5}},
                {"issues", "triage"},
            ),
        )
        for label, event_name, payload, expected_jobs in cases:
            with self.subTest(scenario=label):
                run = run_workflow(self.workflow, event_name, payload)
                self.assert_only_jobs_ran(run, expected_jobs)
                self.assertFalse(run["jobs"]["review"]["ran"])
                self.assertEqual(run["jobs"]["review"]["steps"], [])
        run = run_workflow(self.workflow, "push", {"ref": "refs/heads/feature"})
        self.assertFalse(run["triggered"])
        run = run_workflow(
            self.workflow,
            "issues",
            {"action": "closed", "issue": {"number": 5}},
        )
        self.assertFalse(run["triggered"])

    def test_actions_policy_example_allows_every_workflow_event(self) -> None:
        match = re.search(
            r"cat > protocol-policy\.json <<'EOF'\n(\{.*?\n\})\nEOF",
            self.doc_text,
            flags=re.S,
        )
        self.assertIsNotNone(match, "documented Actions policy example is missing")
        policy = json.loads(match.group(1))
        self.assertEqual(policy["enforcement"], "active")
        self.assertEqual(
            policy["conditions"]["workflow_path"],
            {"include": [".github/workflows/protocol.yml"], "exclude": []},
        )
        event_rules = [
            rule
            for rule in policy["rules"]
            if rule["type"] == "restrict_action_events"
        ]
        self.assertEqual(len(event_rules), 1)
        allowed = event_rules[0]["parameters"]["allowed_events"]
        self.assertEqual(set(allowed), set(self.workflow["on"]))
        self.assertEqual(len(allowed), len(set(allowed)))

    def test_push_concurrency_queues_pending_analyses(self) -> None:
        self.assertEqual(
            self.workflow["concurrency"],
            {
                "group": "protocol-${{ github.workflow }}-${{ github.event_name }}-${{ github.event.pull_request.number || github.event.issue.number || github.ref }}",
                "cancel-in-progress": False,
                "queue": "max",
            },
        )
        self.assertEqual(
            self.workflow["jobs"]["push"]["concurrency"],
            {
                "group": "protocol-push-${{ github.ref }}",
                "cancel-in-progress": False,
                "queue": "max",
            },
        )

    def test_top_level_and_job_permissions_are_least_privilege(self) -> None:
        self.assertEqual(self.workflow["permissions"], {})
        jobs = self.workflow["jobs"]
        self.assertEqual(
            jobs["review"]["permissions"],
            {
                "contents": "read",
                "pull-requests": "write",
                "issues": "write",
                "checks": "write",
            },
        )
        self.assertEqual(
            jobs["issues"]["permissions"],
            {"contents": "read", "issues": "write"},
        )
        self.assertEqual(
            jobs["triage"]["permissions"],
            {"contents": "read", "issues": "read", "pull-requests": "read"},
        )
        self.assertEqual(
            jobs["intelligence"]["permissions"],
            {"contents": "read", "pull-requests": "read", "issues": "read"},
        )
        self.assertEqual(
            jobs["push"]["permissions"],
            {"contents": "read", "checks": "write"},
        )
        for permission in (
            "contents: write",
            "actions: write",
            "id-token: write",
            "packages: write",
        ):
            self.assertNotIn(permission, self.workflow_text)

    def test_issue_configuration_never_comments_closes_or_edits_issues(self) -> None:
        issues = self.config["issues"]
        self.assertEqual(issues["triggers"], ["opened"])
        self.assertEqual(
            issues["existing_issues"],
            {"modify": False, "backfill": False, "reclassify": False},
        )
        classification = issues["classification"]
        self.assertIs(classification["allow_multiple_labels"], True)
        self.assertIs(classification["create_missing_labels"], False)
        self.assertIs(classification["post_comment"], False)
        triage = issues["triage"]
        self.assertIs(triage["enabled"], True)
        self.assertEqual(triage["max_context_files"], 14)
        self.assertEqual(triage["context_char_budget"], 90000)
        self.assertEqual(triage["max_comments"], 30)
        self.assertEqual(triage["max_issue_chars"], 24000)
        self.assertEqual(triage["max_related_items"], 12)
        self.assertIs(self.config["repository_intelligence"]["publish_report"], False)
        self.assertNotIn("post_comment: true", self.config_text)
        lowered = self.workflow_text.lower()
        for forbidden in (
            "gh issue close",
            "gh issue comment",
            "gh issue edit",
            "closeissue",
            "updateissue",
        ):
            self.assertNotIn(forbidden, lowered)

    def test_configured_labels_reuse_existing_repository_labels(self) -> None:
        labels = self.config["issues"]["labels"]
        self.assertEqual(set(labels), EXPECTED_LABELS)
        for name, settings in labels.items():
            self.assertTrue(settings.get("description"), name)
            self.assertIn("broad", settings, name)
        self.assertIs(labels["bug"]["broad"], True)
        self.assertIs(labels["performance"]["broad"], True)
        for name in EXPECTED_LABELS - {"bug", "performance"}:
            self.assertIs(labels[name]["broad"], False, name)

    def test_reactions_and_review_decisions_are_configured(self) -> None:
        reactions = self.config["reactions"]
        self.assertIs(reactions["enabled"], True)
        pr = reactions["pull_requests"]
        self.assertIs(pr["enabled"], True)
        self.assertEqual(pr["approved"], "white_check_mark")
        self.assertEqual(pr["denied"], "x")
        self.assertEqual(pr["in_progress"], "eyes")
        self.assertEqual(pr["warning"], "warning")
        self.assertIs(pr["remove_previous"], True)
        self.assertIs(reactions["issues"]["enabled"], False)
        decisions = reactions["review_decisions"]
        self.assertEqual(decisions["mode"], "comment_only")
        self.assertIs(decisions["approve_when_clean"], False)
        self.assertIs(decisions["request_changes_on_high_severity"], False)

    def test_duplicate_protection_and_review_safety_settings(self) -> None:
        review = self.config["pull_requests"]["review"]
        self.assertIs(review["duplicate_suppression"], True)
        self.assertEqual(review["policy"], "comment")
        self.assertEqual(review["minimum_severity"], "low")
        self.assertEqual(review["max_context_files"], 16)
        self.assertEqual(review["context_char_budget"], 90000)
        ai = self.config["pull_requests"]["ai"]
        self.assertIs(ai["free_only"], True)
        self.assertEqual(ai["provider"], "nvidia")
        self.assertEqual(ai["model"], "nvidia/nemotron-3.5-lightning-30b-a3b")
        self.assertEqual(ai["priority"], ["nvidia"])
        self.assertEqual(ai["fallback"], [])
        self.assertEqual(ai["fallback_behavior"], "fail")
        self.assertEqual(ai["timeout_ms"], 300000)
        self.assertEqual(ai["max_output_tokens"], 32000)
        self.assertEqual(ai["operations"]["review"]["model"], "poolside/laguna-xs-2.1")
        self.assertEqual(ai["max_context_chars"], 90000)
        self.assertIs(ai["providers"]["nvidia"]["enabled"], True)
        self.assertEqual(
            ai["providers"]["nvidia"]["model"],
            "nvidia/nemotron-3.5-lightning-30b-a3b",
        )
        for operation in ("review", "triage", "issues", "intelligence", "push"):
            self.assertIs(ai["operations"][operation]["enabled"], True, operation)
        guidance = self.config["repository_guidance"]
        for topic in (
            "Rust",
            "Windows",
            "Linux",
            "AppImage",
            "recompilation",
            "Trinity",
            "NxModApi",
            "shared objects",
            "code-mod",
            "shader",
            "AMD",
            "Steam Deck",
        ):
            self.assertIn(topic, guidance)
        security = self.config["security"]
        self.assertEqual(
            security,
            {"least_privilege": True, "validate_inputs": True, "protect_secrets": True},
        )

    def test_push_analysis_is_scoped_to_main_with_duplicate_and_incomplete_reporting(self) -> None:
        push = self.config["push_analysis"]
        self.assertIs(push["enabled"], True)
        self.assertEqual(push["repositories"], ["XiONDiGiTaL/EmblemWeave"])
        self.assertEqual(push["branches"], ["main"])
        self.assertEqual(push["minimum_severity"], "low")
        self.assertEqual(push["fail_check_on"], "high")
        self.assertEqual(push["ai"], {"enabled": True})
        self.assertEqual(push["max_changed_files"], 300)
        self.assertEqual(push["max_retrieved_content"], 2000000)
        self.assertEqual(push["max_commit_range"], 250)
        self.assertIs(push["duplicate_suppression"], True)
        self.assertEqual(push["check_annotation_limit"], 50)
        self.assertEqual(push["reanalysis"], "version_change")
        self.assertEqual(
            set(self.config)
            - {
                "version",
                "general",
                "repository_guidance",
                "pull_requests",
                "issues",
                "reactions",
                "repository_intelligence",
                "push_analysis",
                "security",
            },
            set(),
        )

    def test_documented_secret_names_and_no_embedded_credentials(self) -> None:
        for name in (
            "NVIDIA_API_KEY",
            "OPENROUTER_API_KEY",
            "GROQ_API_KEY",
            "PROTOCOL_AI_API_KEY",
        ):
            self.assertIn(name, self.doc_text)
        self.assertNotIn("`AI_API_KEY`", self.doc_text)
        combined = self.workflow_text + self.config_text
        for pattern in (
            r"ghp_[A-Za-z0-9]{20,}",
            r"github_pat_[A-Za-z0-9_]{20,}",
            r"sk-[A-Za-z0-9]{20,}",
            r"nvapi-[A-Za-z0-9_-]{20,}",
        ):
            self.assertIsNone(re.search(pattern, combined))

    def test_documentation_covers_operations_and_safe_testing(self) -> None:
        for phrase in (
            PINNED_SHA,
            ".github/workflows/protocol.yml",
            "pull_request_target",
            "converted_to_draft",
            "review_requested",
            "no head-repository guard",
            "Actions event policy",
            "startup_failure",
            "push_analysis",
            "PRØTOCOL / Push Analysis",
            "checks: write",
            "pull-requests: write",
            "issues: write",
            "publish_report",
            "python -m unittest tools.test_protocol_integration -v",
            "workflow simulator",
            "synthetic GitHub event payloads",
            "does not edit, comment on, or close issues",
            "five jobs",
            "read-only issue triage",
            "NVIDIA_API_KEY",
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "poolside/laguna-xs-2.1",
            "completed with no findings",
            "repository_guidance",
            "gh workflow run protocol.yml",
            "fork pull requests",
            "protocol-push-${{ github.ref }}",
            "queue: max",
        ):
            self.assertIn(phrase, self.doc_text)
        self.assertNotIn("protocol-push.yml", self.doc_text)


if __name__ == "__main__":
    unittest.main()
