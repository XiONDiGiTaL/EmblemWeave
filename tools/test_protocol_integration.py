#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the Protocol workflows and configuration without network access.

Run from the repository root:  python -m unittest tools.test_protocol_integration -v
The test uses only the Python standard library. It checks the integration
files, not the live GitHub repository.
"""
from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CONFIG_PATH = ROOT / ".github" / "protocol.yml"
WORKFLOW_PATH = ROOT / ".github" / "workflows" / "protocol.yml"
PUSH_WORKFLOW_PATH = ROOT / ".github" / "workflows" / "protocol-push.yml"
DOC_PATH = ROOT / "docs" / "PROTOCOL.md"
PINNED_SHA = "383f148466e2b389c87db10a871931e30207ff24"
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


def strip_comment(value: str) -> str:
    quote = None
    for i, ch in enumerate(value):
        if ch in ("'", '"'):
            if quote is None:
                quote = ch
            elif quote == ch:
                quote = None
        elif ch == "#" and quote is None and (i == 0 or value[i - 1].isspace()):
            return value[:i].rstrip()
    return value.rstrip()


def parse_scalar(value: str):
    value = strip_comment(value).strip()
    if value == "{}":
        return {}
    if value.startswith("[") and value.endswith("]"):
        inner = value[1:-1].strip()
        if not inner:
            return []
        return [item.strip().strip("'\"") for item in inner.split(",")]
    if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
        return value[1:-1]
    lowered = value.lower()
    if lowered == "true":
        return True
    if lowered == "false":
        return False
    if lowered in ("null", "~"):
        return None
    if re.fullmatch(r"-?\d+", value):
        return int(value)
    return value


def parse_mapping(text: str) -> dict:
    """Parse the simple YAML mappings used by the Protocol files."""
    root: dict = {}
    stack: list[tuple[int, dict]] = [(-1, root)]
    skip_block_indent: int | None = None
    for raw in text.splitlines():
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        indent = len(raw) - len(raw.lstrip(" "))
        if skip_block_indent is not None:
            if indent > skip_block_indent:
                continue
            skip_block_indent = None
        content = raw.strip()
        if content.startswith("- "):
            continue
        if ":" not in content:
            continue
        key, value = content.split(":", 1)
        key = key.strip()
        value = value.strip()
        while len(stack) > 1 and indent <= stack[-1][0]:
            stack.pop()
        parent = stack[-1][1]
        if value == "":
            child: dict = {}
            parent[key] = child
            stack.append((indent, child))
        elif value.startswith((">", "|")):
            parent[key] = value
            skip_block_indent = indent
        else:
            parent[key] = parse_scalar(value)
    return root


class ProtocolIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.config_text = CONFIG_PATH.read_text(encoding="utf-8")
        cls.workflow_text = WORKFLOW_PATH.read_text(encoding="utf-8")
        cls.push_workflow_text = PUSH_WORKFLOW_PATH.read_text(encoding="utf-8")
        cls.doc_text = DOC_PATH.read_text(encoding="utf-8")
        cls.config = parse_mapping(cls.config_text)
        cls.workflow = parse_mapping(cls.workflow_text)
        cls.push_workflow = parse_mapping(cls.push_workflow_text)

    def test_action_references_are_immutable_commit_pins(self) -> None:
        uses = re.findall(r"^\s*uses:\s*(\S+)", self.workflow_text, flags=re.M)
        push_uses = re.findall(r"^\s*uses:\s*(\S+)", self.push_workflow_text, flags=re.M)
        protocol_uses = [item for item in uses if item.startswith("XiONDiGiTaL/protocol@")]
        push_protocol_uses = [item for item in push_uses if item.startswith("XiONDiGiTaL/protocol@")]
        self.assertEqual(len(protocol_uses), 3, uses)
        self.assertEqual(len(push_protocol_uses), 1, push_uses)
        for item in protocol_uses + push_protocol_uses:
            self.assertEqual(item, f"XiONDiGiTaL/protocol@{PINNED_SHA}")
        for text in (self.workflow_text, self.push_workflow_text):
            self.assertNotIn("@v1", text)
            self.assertNotIn("@main", text)
        for item in uses + push_uses:
            self.assertRegex(item, r"@[0-9a-f]{40}$", item)

    def test_workflow_triggers_cover_required_events_only(self) -> None:
        triggers = self.workflow["on"]
        self.assertEqual(
            triggers["pull_request"]["types"],
            ["opened", "reopened", "synchronize", "ready_for_review"],
        )
        self.assertEqual(triggers["issues"]["types"], ["opened"])
        self.assertIn("schedule", triggers)
        self.assertIn("workflow_dispatch", triggers)
        self.assertIn("review", triggers["workflow_dispatch"]["inputs"]["mode"]["options"])
        self.assertIn("intelligence", triggers["workflow_dispatch"]["inputs"]["mode"]["options"])
        push_triggers = self.push_workflow["on"]
        self.assertEqual(set(push_triggers), {"push"})
        self.assertEqual(push_triggers["push"]["branches"], ["main"])

    def test_workflow_has_review_issues_intelligence_and_push_jobs(self) -> None:
        jobs = self.workflow["jobs"]
        self.assertEqual(set(jobs), {"review", "issues", "intelligence"})
        push_jobs = self.push_workflow["jobs"]
        self.assertEqual(set(push_jobs), {"push"})
        self.assertEqual(push_jobs["push"]["runs-on"], "ubuntu-latest")
        for text in (self.workflow_text, self.push_workflow_text):
            self.assertNotIn("pull_request_target", text)
            self.assertNotIn("actions/checkout", text)
        self.assertEqual(
            jobs["issues"]["if"],
            "github.event_name == 'issues' && github.event.action == 'opened'",
        )
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", self.workflow_text)
        self.assertIn("github.event.inputs.pr_number != ''", self.workflow_text)
        self.assertIn("github.event.inputs.mode == 'intelligence'", self.workflow_text)
        self.assertIn("mode: push", self.push_workflow_text)

    def test_top_level_and_job_permissions_are_least_privilege(self) -> None:
        self.assertEqual(self.workflow["permissions"], {})
        self.assertEqual(self.push_workflow["permissions"], {})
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
            self.push_workflow["jobs"]["push"]["permissions"],
            {"contents": "read", "checks": "write"},
        )
        for text in (self.workflow_text, self.push_workflow_text):
            for permission in ("contents: write", "actions: write", "id-token: write", "packages: write"):
                self.assertNotIn(permission, text)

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
        lowered = (self.workflow_text + self.push_workflow_text).lower()
        for forbidden in (
            "pull_request_target",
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
            set(self.config) - {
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

    def test_token_and_provider_secrets_are_referenced_by_name_only(self) -> None:
        self.assertIn("github_token: ${{ github.token }}", self.workflow_text)
        self.assertIn("github_token: ${{ github.token }}", self.push_workflow_text)
        for name in ("AI_API_KEY", "OPENROUTER_API_KEY", "GROQ_API_KEY", "PROTOCOL_AI_API_KEY"):
            self.assertIn(f"secrets.{name}", self.workflow_text)
        for name in ("AI_API_KEY", "OPENROUTER_API_KEY", "GROQ_API_KEY", "NVIDIA_API_KEY", "PROTOCOL_AI_API_KEY"):
            self.assertIn(f"secrets.{name}", self.push_workflow_text)
            self.assertIn(name, self.doc_text)
        combined = self.workflow_text + self.push_workflow_text + self.config_text
        for pattern in (r"ghp_[A-Za-z0-9]{20,}", r"github_pat_[A-Za-z0-9_]{20,}", r"sk-[A-Za-z0-9]{20,}"):
            self.assertIsNone(re.search(pattern, combined))

    def test_documentation_covers_operations_and_safe_testing(self) -> None:
        for phrase in (
            PINNED_SHA,
            ".github/workflows/protocol-push.yml",
            "push_analysis",
            "PRØTOCOL / Push Analysis",
            "checks: write",
            "pull-requests: write",
            "issues: write",
            "publish_report",
            "python -m unittest tools.test_protocol_integration -v",
            "does not edit, comment on, or close issues",
        ):
            self.assertIn(phrase, self.doc_text)


if __name__ == "__main__":
    unittest.main()
