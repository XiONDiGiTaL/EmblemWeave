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
PINNED_SHA = "4ccfb5c34d1e7d49ef18ca0c4c14dc90a24276f7"
SUPPORTED_REVIEW_ACTIONS = (
    "opened",
    "reopened",
    "synchronize",
    "ready_for_review",
    "converted_to_draft",
    "review_requested",
)
PROVIDER_ENV_KEYS = ("OPENROUTER_API_KEY", "GROQ_API_KEY", "PROTOCOL_AI_API_KEY")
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
        self.assertEqual(
            set(run["jobs"]),
            {"review", "issues", "intelligence", "push"},
        )

    def review_step(self, run: dict) -> dict:
        self.assertTrue(run["triggered"], "workflow did not trigger")
        self.assertTrue(run["jobs"]["review"]["ran"], "review job did not run")
        steps = run["jobs"]["review"]["steps"]
        self.assertEqual(len(steps), 1, steps)
        return steps[0]

    def action_step(self, run: dict, job_name: str) -> dict:
        self.assertTrue(run["jobs"][job_name]["ran"], f"{job_name} job did not run")
        matching = [
            step
            for step in run["jobs"][job_name]["steps"]
            if str(step.get("uses", "")).startswith("XiONDiGiTaL/protocol@")
        ]
        self.assertEqual(len(matching), 1, matching)
        return matching[0]

    def assert_secret_sources(self, step: dict, *, ai_key: bool) -> None:
        self.assertEqual(step["with_templates"].get("github_token"), "${{ github.token }}")
        if ai_key:
            self.assertEqual(
                step["with_templates"].get("ai_api_key"),
                "${{ secrets.AI_API_KEY }}",
            )
            self.assertEqual(
                step["env_templates"],
                {key: "${{ secrets." + key + " }}" for key in PROVIDER_ENV_KEYS},
            )
        else:
            self.assertNotIn("ai_api_key", step["with_templates"])
            self.assertEqual(step["env_templates"], {})

    def assert_review_step_wiring(
        self, step: dict, *, pr_number: str = "", force: str = ""
    ) -> None:
        self.assertEqual(step["name"], "PRØTOCOL review")
        self.assertEqual(step["uses"], f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        self.assertIsNone(step["run"])
        self.assert_secret_sources(step, ai_key=True)
        self.assertEqual(
            step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "ai_api_key": TEST_SECRETS["AI_API_KEY"],
                "mode": "review",
                "pr_number": pr_number,
                "force": force,
            },
        )
        self.assertEqual(
            step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )

    def test_action_references_are_immutable_commit_pins(self) -> None:
        uses = re.findall(r"^\s*uses:\s*(\S+)", self.workflow_text, flags=re.M)
        protocol_uses = [item for item in uses if item.startswith("XiONDiGiTaL/protocol@")]
        self.assertEqual(len(protocol_uses), 4, uses)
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
        self.assertEqual(set(dispatch_inputs["mode"]["options"]), {"review", "intelligence"})
        self.assertEqual(dispatch_inputs["pr_number"]["type"], "string")
        self.assertIs(dispatch_inputs["pr_number"]["required"], False)
        self.assertEqual(dispatch_inputs["force"]["type"], "boolean")
        self.assertIs(dispatch_inputs["force"]["default"], False)

    def test_workflow_has_review_issues_intelligence_and_push_jobs(self) -> None:
        self.assertFalse(
            PUSH_WORKFLOW_PATH.exists(),
            "push analysis must stay in the single protocol.yml workflow",
        )
        jobs = self.workflow["jobs"]
        self.assertEqual(set(jobs), {"review", "issues", "intelligence", "push"})
        self.assertEqual(jobs["push"]["runs-on"], "ubuntu-latest")
        for job_name, job in jobs.items():
            self.assertIsInstance(job.get("steps"), list, job_name)
            for step in job["steps"]:
                self.assertIsNone(step.get("run"), job_name)
                self.assertFalse(
                    str(step.get("uses", "")).startswith("actions/checkout"),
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
        self.assert_only_jobs_ran(issues_run, {"issues"})
        issues_step = self.action_step(issues_run, "issues")
        self.assertIsNone(issues_step["run"])
        self.assert_secret_sources(issues_step, ai_key=True)
        self.assertEqual(
            issues_step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "ai_api_key": TEST_SECRETS["AI_API_KEY"],
                "mode": "issues",
            },
        )
        self.assertEqual(
            issues_step["env"],
            {key: TEST_SECRETS[key] for key in PROVIDER_ENV_KEYS},
        )

        # Repository intelligence runs deterministic checks without AI keys, so
        # only the GitHub token is passed to that action step.
        intelligence_run = run_workflow(
            self.workflow,
            "schedule",
            {"schedule": "17 6 * * 1"},
        )
        self.assert_only_jobs_ran(intelligence_run, {"intelligence"})
        intelligence_step = self.action_step(intelligence_run, "intelligence")
        self.assertIsNone(intelligence_step["run"])
        self.assert_secret_sources(intelligence_step, ai_key=False)
        self.assertEqual(
            intelligence_step["with"],
            {"github_token": TEST_GITHUB_TOKEN, "mode": "intelligence"},
        )
        self.assertEqual(intelligence_step["env"], {})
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
        self.assert_secret_sources(push_step, ai_key=True)
        self.assertEqual(
            push_step["with"],
            {
                "github_token": TEST_GITHUB_TOKEN,
                "ai_api_key": TEST_SECRETS["AI_API_KEY"],
                "mode": "push",
            },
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
            inputs={"mode": "intelligence", "pr_number": "42"},
        )
        self.assert_only_jobs_ran(run, {"intelligence"})
        self.assertFalse(run["jobs"]["review"]["ran"])
        intelligence_step = self.action_step(run, "intelligence")
        self.assert_secret_sources(intelligence_step, ai_key=False)
        self.assertEqual(
            intelligence_step["with"],
            {"github_token": TEST_GITHUB_TOKEN, "mode": "intelligence"},
        )
        self.assertEqual(len(run["jobs"]["intelligence"]["steps"]), 2)

    def test_review_is_skipped_for_non_review_workflow_events(self) -> None:
        cases = (
            ("push main", "push", {"ref": "refs/heads/main"}, "push"),
            ("schedule", "schedule", {"schedule": "17 6 * * 1"}, "intelligence"),
            ("issues opened", "issues", {"action": "opened", "issue": {"number": 5}}, "issues"),
        )
        for label, event_name, payload, expected_job in cases:
            with self.subTest(scenario=label):
                run = run_workflow(self.workflow, event_name, payload)
                self.assert_only_jobs_ran(run, {expected_job})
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
        ai = self.config["pull_requests"]["ai"]
        self.assertIs(ai["free_only"], True)
        self.assertEqual(ai["priority"], ["openrouter", "groq"])
        self.assertIs(ai["operations"]["review"]["enabled"], True)
        self.assertIs(ai["operations"]["issues"]["enabled"], True)
        self.assertIs(ai["operations"]["intelligence"]["enabled"], True)
        self.assertIs(ai["operations"]["push"]["enabled"], True)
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
        for name in ("AI_API_KEY", "OPENROUTER_API_KEY", "GROQ_API_KEY", "PROTOCOL_AI_API_KEY"):
            self.assertIn(name, self.doc_text)
        combined = self.workflow_text + self.config_text
        for pattern in (
            r"ghp_[A-Za-z0-9]{20,}",
            r"github_pat_[A-Za-z0-9_]{20,}",
            r"sk-[A-Za-z0-9]{20,}",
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
            "four jobs",
            "gh workflow run protocol.yml",
            "fork pull requests",
            "protocol-push-${{ github.ref }}",
            "queue: max",
        ):
            self.assertIn(phrase, self.doc_text)
        self.assertNotIn("protocol-push.yml", self.doc_text)


if __name__ == "__main__":
    unittest.main()
