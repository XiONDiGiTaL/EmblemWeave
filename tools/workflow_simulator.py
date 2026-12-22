#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline GitHub Actions workflow simulator for repository unit tests.

It parses the YAML subset used by .github/workflows/protocol.yml and evaluates
workflow event filters, job and step conditions, and with/env expressions
against synthetic event payloads. It never executes actions or shell commands,
and it does not call GitHub.

Supported expressions are property lookups, single-quoted strings, numbers,
booleans, null, comparisons, !, &&, ||, parentheses, and the
always()/success()/failure()/cancelled() status helpers. Unsupported syntax
raises ExpressionError so a workflow change cannot silently pass the tests.
"""
from __future__ import annotations

import math
import re

TEST_REPOSITORY = "XiONDiGiTaL/EmblemWeave"
TEST_GITHUB_TOKEN = "unit-test-github-token"
TEST_SECRETS = {
    "OPENROUTER_API_KEY": "unit-test-openrouter-key",
    "GROQ_API_KEY": "unit-test-groq-key",
    "NVIDIA_API_KEY": "unit-test-nvidia-key",
    "PROTOCOL_AI_API_KEY": "unit-test-protocol-key",
}
DEFAULT_PULL_REQUEST_TYPES = ("opened", "synchronize", "reopened")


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


def parse_scalar(value: str) -> object:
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


_BLOCK_SCALAR_RE = re.compile(r"^[>|][+-]?\d*$")


def _indent_of(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _split_mapping_entry(text: str) -> tuple[str, str] | None:
    quote = None
    for index, char in enumerate(text):
        if char in ("'", '"'):
            if quote is None:
                quote = char
            elif quote == char:
                quote = None
        elif char == ":" and quote is None and (index + 1 == len(text) or text[index + 1].isspace()):
            return text[:index].strip(), text[index + 1 :].strip()
    return None


def _next_content(lines: list[str], index: int) -> int:
    while index < len(lines):
        stripped = lines[index].strip()
        if stripped and not stripped.startswith("#"):
            return index
        index += 1
    return index


def _parse_block_scalar(
    raw_lines: list[str], header_index: int, key_indent: int, indicator: str
) -> tuple[str, int]:
    collected: list[str] = []
    index = header_index + 1
    while index < len(raw_lines):
        raw = raw_lines[index]
        if not raw.strip():
            collected.append("")
            index += 1
            continue
        if _indent_of(raw) <= key_indent:
            break
        collected.append(raw)
        index += 1
    nonblank = [_indent_of(line) for line in collected if line.strip()]
    strip_indent = min(nonblank) if nonblank else key_indent + 1
    dedented = [line[strip_indent:] if line.strip() else "" for line in collected]
    if indicator.startswith(">"):
        parts: list[str] = []
        current: list[str] = []
        for line in dedented:
            if line.strip():
                current.append(line.strip())
            else:
                if current:
                    parts.append(" ".join(current))
                    current = []
                parts.append("")
        if current:
            parts.append(" ".join(current))
        value = "\n".join(parts)
    else:
        value = "\n".join(dedented)
    if indicator.endswith("-"):
        value = value.rstrip("\n")
    elif indicator.endswith("+"):
        value += "\n"
    else:
        value = value.rstrip("\n") + "\n"
    return value, index


def parse_mapping(text: str) -> dict:
    """Parse the YAML subset used by the Protocol files, including block scalars and sequences."""
    raw_lines = text.splitlines()

    def parse_node(index: int) -> tuple[object, int]:
        index = _next_content(raw_lines, index)
        if index >= len(raw_lines):
            return None, index
        content = raw_lines[index].strip()
        indent = _indent_of(raw_lines[index])
        if content == "-" or content.startswith("- "):
            return parse_sequence(index, indent)
        return parse_mapping_node(index, indent)

    def parse_mapping_node(index: int, indent: int) -> tuple[dict, int]:
        result: dict = {}
        while True:
            index = _next_content(raw_lines, index)
            if index >= len(raw_lines):
                break
            raw = raw_lines[index]
            current_indent = _indent_of(raw)
            if current_indent < indent:
                break
            if current_indent > indent:
                raise ValueError(f"Unexpected indentation at line {index + 1}: {raw!r}")
            content = strip_comment(raw.strip())
            if not content:
                index += 1
                continue
            if content == "-" or content.startswith("- "):
                break
            entry = _split_mapping_entry(content)
            if entry is None:
                raise ValueError(f"Expected a mapping entry at line {index + 1}: {raw!r}")
            key, value_text = entry
            if value_text == "":
                next_index = _next_content(raw_lines, index + 1)
                if next_index < len(raw_lines) and _indent_of(raw_lines[next_index]) > indent:
                    value, index = parse_node(next_index)
                else:
                    value, index = None, index + 1
                result[key] = value
            elif _BLOCK_SCALAR_RE.fullmatch(value_text):
                value, index = _parse_block_scalar(raw_lines, index, indent, value_text)
                result[key] = value
            else:
                result[key] = parse_scalar(value_text)
                index += 1
        return result, index

    def parse_sequence(index: int, indent: int) -> tuple[list, int]:
        items: list = []
        while True:
            index = _next_content(raw_lines, index)
            if index >= len(raw_lines):
                break
            raw = raw_lines[index]
            current_indent = _indent_of(raw)
            if current_indent < indent:
                break
            if current_indent > indent:
                raise ValueError(f"Unexpected indentation at line {index + 1}: {raw!r}")
            content = strip_comment(raw.strip())
            if not (content == "-" or content.startswith("- ")):
                break
            remainder = content[1:].strip()
            if not remainder:
                next_index = _next_content(raw_lines, index + 1)
                if next_index < len(raw_lines) and _indent_of(raw_lines[next_index]) > indent:
                    value, index = parse_node(next_index)
                else:
                    value, index = None, index + 1
                items.append(value)
                continue
            entry = _split_mapping_entry(remainder)
            if entry is None:
                items.append(parse_scalar(remainder))
                index += 1
                continue
            key, value_text = entry
            stripped = raw.strip()
            item_indent = indent + (len(stripped) - len(stripped[1:].lstrip(" ")))
            item: dict = {}
            if value_text == "":
                next_index = _next_content(raw_lines, index + 1)
                if next_index < len(raw_lines) and _indent_of(raw_lines[next_index]) > item_indent:
                    value, index = parse_node(next_index)
                else:
                    value, index = None, index + 1
                item[key] = value
            elif _BLOCK_SCALAR_RE.fullmatch(value_text):
                value, index = _parse_block_scalar(raw_lines, index, item_indent, value_text)
                item[key] = value
            else:
                item[key] = parse_scalar(value_text)
                index += 1
            next_index = _next_content(raw_lines, index)
            if next_index < len(raw_lines) and _indent_of(raw_lines[next_index]) > indent:
                continuation, index = parse_mapping_node(next_index, _indent_of(raw_lines[next_index]))
                for continuation_key, continuation_value in continuation.items():
                    if continuation_key in item:
                        raise ValueError(f"Duplicate key in sequence item: {continuation_key}")
                    item[continuation_key] = continuation_value
            items.append(item)
        return items, index

    parsed, _ = parse_node(0)
    return parsed if isinstance(parsed, dict) else {}


class ExpressionError(ValueError):
    """Raised when a workflow expression uses syntax the simulator does not support."""


_TOKEN_PATTERN = re.compile(
    r"\s*(?:"
    r"(?P<string>'(?:[^']|'')*')"
    r"|(?P<number>-?\d+(?:\.\d+)?)"
    r"|(?P<operator>==|!=|&&|\|\||[!(),])"
    r"|(?P<identifier>[A-Za-z_][A-Za-z0-9_-]*(?:\.[A-Za-z_][A-Za-z0-9_-]*)*)"
    r")"
)
_MISSING = object()


def _tokenize_expression(expression: str) -> list[tuple[str, str]]:
    tokens: list[tuple[str, str]] = []
    position = 0
    while position < len(expression):
        if not expression[position:].strip():
            break
        match = _TOKEN_PATTERN.match(expression, position)
        if match is None:
            raise ExpressionError(f"Unsupported syntax near {expression[position:]!r}")
        kind = match.lastgroup
        assert kind is not None
        raw = match.group(kind)
        if kind == "string":
            tokens.append(("string", raw[1:-1].replace("''", "'")))
        else:
            tokens.append((kind, raw))
        position = match.end()
    return tokens


def _truthy(value: object) -> bool:
    if value is None or value is False:
        return False
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return value != 0 and not (isinstance(value, float) and math.isnan(value))
    if isinstance(value, str):
        return value != ""
    if isinstance(value, (list, dict)):
        return len(value) > 0
    return True


def _format_expression_value(value: object) -> str:
    if value is None:
        return ""
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, float):
        return str(int(value)) if value.is_integer() else str(value)
    return str(value)


def _to_number(value: object) -> float:
    if value is None:
        return 0
    if isinstance(value, bool):
        return 1 if value else 0
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        text = value.strip()
        if not text:
            return 0
        try:
            return float(text)
        except ValueError:
            return math.nan
    if isinstance(value, (list, dict)) and not value:
        return 0
    return math.nan


def _equal(left: object, right: object) -> bool:
    if isinstance(left, str) and isinstance(right, str):
        return left.casefold() == right.casefold()
    if isinstance(left, bool) and isinstance(right, bool):
        return left == right
    if left is None and right is None:
        return True
    left_number = _to_number(left)
    right_number = _to_number(right)
    if math.isnan(left_number) or math.isnan(right_number):
        return False
    return left_number == right_number


def _lookup_context(context: dict, path: str) -> object:
    value: object = context
    for part in path.split("."):
        if not isinstance(value, dict):
            return None
        if part in value:
            value = value[part]
            continue
        matched = next(
            (item for key, item in value.items() if isinstance(key, str) and key.casefold() == part.casefold()),
            _MISSING,
        )
        if matched is _MISSING:
            return None
        value = matched
    return value


def _call_expression_function(name: str, args: list[object]) -> object:
    function = name.casefold()
    if args:
        raise ExpressionError(f"{name} expects no arguments, got {len(args)}")
    if function == "always":
        return True
    if function in ("success", "failure", "cancelled"):
        return function == "success"
    raise ExpressionError(f"Unsupported workflow expression function: {name}")


class _ExpressionParser:
    def __init__(self, tokens: list[tuple[str, str]], context: dict) -> None:
        self.tokens = tokens
        self.context = context
        self.index = 0

    def parse(self) -> object:
        value = self.parse_or()
        if self.index != len(self.tokens):
            raise ExpressionError(f"Unexpected token: {self.tokens[self.index]!r}")
        return value

    def _peek_operator(self, *operators: str) -> str | None:
        if self.index >= len(self.tokens):
            return None
        kind, value = self.tokens[self.index]
        if kind == "operator" and value in operators:
            self.index += 1
            return value
        return None

    def _expect_operator(self, operator: str) -> None:
        if self._peek_operator(operator) is None:
            raise ExpressionError(f"Expected {operator!r} in workflow expression")

    def _take(self) -> tuple[str, str]:
        if self.index >= len(self.tokens):
            raise ExpressionError("Unexpected end of workflow expression")
        token = self.tokens[self.index]
        self.index += 1
        return token

    def parse_or(self) -> object:
        left = self.parse_and()
        while self._peek_operator("||") is not None:
            right = self.parse_and()
            left = left if _truthy(left) else right
        return left

    def parse_and(self) -> object:
        left = self.parse_equality()
        while self._peek_operator("&&") is not None:
            right = self.parse_equality()
            left = right if _truthy(left) else left
        return left

    def parse_equality(self) -> object:
        left = self.parse_unary()
        operator = self._peek_operator("==", "!=")
        while operator is not None:
            right = self.parse_unary()
            equal = _equal(left, right)
            left = equal if operator == "==" else not equal
            operator = self._peek_operator("==", "!=")
        return left

    def parse_unary(self) -> object:
        if self._peek_operator("!") is not None:
            return not _truthy(self.parse_unary())
        return self.parse_primary()

    def parse_primary(self) -> object:
        kind, value = self._take()
        if kind == "string":
            return value
        if kind == "number":
            return float(value) if "." in value else int(value)
        if kind == "operator" and value == "(":
            inner = self.parse_or()
            self._expect_operator(")")
            return inner
        if kind == "identifier":
            if self._peek_operator("(") is not None:
                args: list[object] = []
                if self._peek_operator(")") is None:
                    while True:
                        args.append(self.parse_or())
                        if self._peek_operator(")") is not None:
                            break
                        self._expect_operator(",")
                return _call_expression_function(value, args)
            lowered = value.casefold()
            if lowered == "true":
                return True
            if lowered == "false":
                return False
            if lowered == "null":
                return None
            if lowered == "nan":
                return math.nan
            return _lookup_context(self.context, value)
        raise ExpressionError(f"Unexpected token in workflow expression: {(kind, value)!r}")


def evaluate_expression(expression: str, context: dict) -> object:
    return _ExpressionParser(_tokenize_expression(expression), context).parse()


def render_template(template: object, context: dict) -> str:
    if not isinstance(template, str):
        return _format_expression_value(template)
    full = re.fullmatch(r"\s*\$\{\{(.*?)\}\}\s*", template, flags=re.S)
    if full is not None:
        return _format_expression_value(evaluate_expression(full.group(1), context))

    def replace(match: re.Match[str]) -> str:
        return _format_expression_value(evaluate_expression(match.group(1), context))

    return re.sub(r"\$\{\{(.*?)\}\}", replace, template, flags=re.S)


def condition_met(expression: object, context: dict) -> bool:
    if expression is None:
        return True
    if isinstance(expression, bool):
        return expression
    text = str(expression).strip()
    if not text:
        return True
    wrapped = re.fullmatch(r"\$\{\{(.*?)\}\}", text, flags=re.S)
    if wrapped is not None:
        text = wrapped.group(1).strip()
    return _truthy(evaluate_expression(text, context))


def _glob_matches(pattern: str, value: str) -> bool:
    pieces = ["^"]
    index = 0
    while index < len(pattern):
        char = pattern[index]
        if char == "*":
            if index + 1 < len(pattern) and pattern[index + 1] == "*":
                pieces.append(".*")
                index += 2
                continue
            pieces.append("[^/]*")
        elif char == "?":
            pieces.append("[^/]")
        elif char == "[":
            end = pattern.find("]", index + 1)
            if end == -1:
                pieces.append(r"\[")
            else:
                body = pattern[index + 1 : end]
                if body.startswith("!"):
                    body = "^" + body[1:]
                pieces.append("[" + body + "]")
                index = end + 1
                continue
        else:
            pieces.append(re.escape(char))
        index += 1
    pieces.append("$")
    return re.match("".join(pieces), value) is not None


def _matches_filter(patterns: object, value: str) -> bool:
    if isinstance(patterns, str):
        patterns = [patterns]
    if not isinstance(patterns, list):
        return True
    includes: list[str] = []
    excludes: list[str] = []
    for pattern in patterns:
        if not isinstance(pattern, str):
            continue
        if pattern.startswith("!"):
            excludes.append(pattern[1:])
        else:
            includes.append(pattern)
    if any(_glob_matches(pattern, value) for pattern in excludes):
        return False
    if includes and not any(_glob_matches(pattern, value) for pattern in includes):
        return False
    return True


def _event_matches_workflow(workflow: dict, event_name: str, payload: dict) -> bool:
    triggers = workflow.get("on")
    if isinstance(triggers, str):
        triggers = {triggers: None}
    if not isinstance(triggers, dict) or event_name not in triggers:
        return False
    spec = triggers[event_name]
    if event_name in ("pull_request", "pull_request_target"):
        if isinstance(spec, dict) and ("paths" in spec or "paths-ignore" in spec):
            raise NotImplementedError("Path filters are not modeled by the offline workflow simulator")
        if isinstance(spec, dict) and "types" in spec:
            types = spec["types"]
            allowed = [str(item) for item in types] if isinstance(types, list) else [str(types)]
        else:
            allowed = list(DEFAULT_PULL_REQUEST_TYPES)
        return payload.get("action") in allowed
    if event_name == "issues":
        if isinstance(spec, dict) and "types" in spec:
            types = spec["types"]
            allowed = [str(item) for item in types] if isinstance(types, list) else [str(types)]
            return payload.get("action") in allowed
        return True
    if event_name == "push":
        if isinstance(spec, dict) and ("paths" in spec or "paths-ignore" in spec):
            raise NotImplementedError("Path filters are not modeled by the offline workflow simulator")
        ref = str(payload.get("ref", ""))
        branch = ref.removeprefix("refs/heads/")
        if isinstance(spec, dict) and "branches" in spec:
            if not _matches_filter(spec["branches"], branch):
                return False
        return True
    return True


def _prepare_dispatch_event(
    workflow: dict, payload: dict, supplied_inputs: dict | None
) -> tuple[dict, dict]:
    triggers = workflow.get("on")
    spec = triggers.get("workflow_dispatch") if isinstance(triggers, dict) else None
    input_specs = spec.get("inputs", {}) if isinstance(spec, dict) else {}
    if not isinstance(input_specs, dict):
        input_specs = {}
    supplied = dict(supplied_inputs or {})
    event_inputs: dict[str, str] = {}
    typed_inputs: dict[str, object] = {}
    for name, raw_definition in input_specs.items():
        definition = raw_definition if isinstance(raw_definition, dict) else {}
        if name in supplied:
            value = supplied[name]
        elif "default" in definition:
            value = definition["default"]
        elif definition.get("type") == "boolean":
            value = False
        else:
            value = ""
        if value is None:
            event_inputs[str(name)] = ""
        elif isinstance(value, bool):
            event_inputs[str(name)] = "true" if value else "false"
        else:
            event_inputs[str(name)] = str(value)
        if definition.get("type") == "boolean":
            if isinstance(value, bool):
                typed_inputs[str(name)] = value
            else:
                typed_inputs[str(name)] = str(value).strip().casefold() == "true"
        else:
            typed_inputs[str(name)] = event_inputs[str(name)]
    prepared = dict(payload)
    prepared["inputs"] = event_inputs
    prepared.setdefault("ref", "refs/heads/main")
    return prepared, typed_inputs


def make_pull_request_event(
    action: str,
    *,
    draft: bool = False,
    head_repo: str | None = TEST_REPOSITORY,
    base_repo: str = TEST_REPOSITORY,
    number: int = 17,
) -> dict:
    head_repository = None
    if head_repo is not None:
        head_repository = {
            "full_name": head_repo,
            "fork": head_repo != base_repo,
        }
    return {
        "action": action,
        "number": number,
        "pull_request": {
            "number": number,
            "draft": draft,
            "state": "open",
            "title": "Test pull request",
            "user": {"login": "contributor"},
            "base": {
                "ref": "main",
                "sha": "0" * 40,
                "repo": {"full_name": base_repo, "fork": False},
            },
            "head": {
                "ref": "feature/test",
                "sha": "1" * 40,
                "repo": head_repository,
            },
        },
        "repository": {"full_name": base_repo, "fork": False},
        "sender": {"login": "contributor"},
    }


def run_workflow(
    workflow: dict,
    event_name: str,
    payload: dict | None = None,
    *,
    inputs: dict | None = None,
) -> dict:
    prepared_payload = dict(payload or {})
    if not _event_matches_workflow(workflow, event_name, prepared_payload):
        return {"triggered": False, "event_name": event_name, "jobs": {}, "context": {}}
    typed_inputs: dict[str, object] = {}
    if event_name == "workflow_dispatch":
        prepared_payload, typed_inputs = _prepare_dispatch_event(workflow, prepared_payload, inputs)
    repository = TEST_REPOSITORY
    repository_payload = prepared_payload.get("repository")
    if isinstance(repository_payload, dict) and isinstance(repository_payload.get("full_name"), str):
        repository = repository_payload["full_name"]
    default_ref = "refs/heads/main"
    if event_name == "pull_request_target":
        pull = prepared_payload.get("pull_request")
        number = pull.get("number") if isinstance(pull, dict) else prepared_payload.get("number")
        default_ref = f"refs/pull/{number}/merge"
    context = {
        "github": {
            "event_name": event_name,
            "event": prepared_payload,
            "repository": repository,
            "repository_owner": repository.split("/")[0],
            "workflow": workflow.get("name", ""),
            "ref": prepared_payload.get("ref", default_ref),
            "sha": prepared_payload.get("sha", "0" * 40),
            "run_id": "4242",
            "run_number": "7",
            "token": TEST_GITHUB_TOKEN,
            "actor": "test-user",
        },
        "secrets": dict(TEST_SECRETS),
        "inputs": typed_inputs,
        "vars": {},
        "env": {},
        "job": {"status": "success"},
        "steps": {},
        "runner": {"os": "Linux", "arch": "X64"},
    }
    jobs_result: dict[str, dict] = {}
    raw_jobs = workflow.get("jobs")
    if isinstance(raw_jobs, dict):
        for job_name, raw_job in raw_jobs.items():
            if not isinstance(raw_job, dict):
                continue
            job_runs = condition_met(raw_job.get("if"), context)
            job_result: dict = {"ran": bool(job_runs), "steps": []}
            if job_runs:
                raw_steps = raw_job.get("steps")
                if isinstance(raw_steps, list):
                    for raw_step in raw_steps:
                        if not isinstance(raw_step, dict):
                            continue
                        if not condition_met(raw_step.get("if"), context):
                            continue
                        with_values: dict[str, str] = {}
                        with_templates: dict[str, object] = {}
                        raw_with = raw_step.get("with")
                        if isinstance(raw_with, dict):
                            for key, value in raw_with.items():
                                with_values[str(key)] = render_template(value, context)
                                with_templates[str(key)] = value
                        env_values: dict[str, str] = {}
                        env_templates: dict[str, object] = {}
                        raw_env = raw_step.get("env")
                        if isinstance(raw_env, dict):
                            for key, value in raw_env.items():
                                env_values[str(key)] = render_template(value, context)
                                env_templates[str(key)] = value
                        job_result["steps"].append(
                            {
                                "name": raw_step.get("name"),
                                "uses": raw_step.get("uses"),
                                "run": raw_step.get("run"),
                                "with": with_values,
                                "env": env_values,
                                "with_templates": with_templates,
                                "env_templates": env_templates,
                            }
                        )
            jobs_result[str(job_name)] = job_result
    return {
        "triggered": True,
        "event_name": event_name,
        "jobs": jobs_result,
        "context": context,
        "payload": prepared_payload,
    }
