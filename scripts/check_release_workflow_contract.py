#!/usr/bin/env python3
"""Semantic release-workflow contract checks for the release doctor.

The doctor used to assert release-workflow behaviour by grepping literal lines
out of `.github/workflows/release.yml`. Two of those greps went stale the
moment the workflow was reflowed (a folded `if: >-` condition and a
`--slo-seconds ${{ ... }}` expression), so `make release-doctor` failed on a
main branch whose behaviour had not changed (#1091).

This module asserts what the workflow DOES instead of how it is spelled. It
extracts a job, splits it into steps, and evaluates each step's `if:` and the
`${{ }}` expressions in its `run:` body under concrete event contexts (a tag
push, a package-recovery dispatch, an explicit historical-evidence dispatch).
Reflowing a condition across lines, collapsing it onto one line, or rewriting
an expression into an equivalent one all pass; gating a step off tag pushes,
re-enabling the long measurement on tags, relaxing the 30 minute publication
SLO, making the SDK packages wait on it, re-running Cargo validation on a
tag whose exact-tree CI attestation already covers it, trusting CI or
semver evidence from anything but a push to main or to the release branch
of the tag's version, or letting a pre-tag
prebuild publish anything or a tag publish a prebuild's artifacts without the
attested-archive verification, making a job wait for the semver baseline
rustdoc, or letting a dispatch save a cache (also inside a local action, or
from another workflow) that a token-holding or attesting job restores all
fail and name the defect.

Only the Python standard library is used, plus `node` for the one
actions/github-script step it runs (require_ci_green's exact-commit CI
lookup), so the doctor and its contract test run wherever both do.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections.abc import Callable, Iterable
from dataclasses import dataclass, field, replace
from functools import lru_cache
from pathlib import Path

DEFAULT_WORKFLOW = Path(".github/workflows/release.yml")
READINESS_WORKFLOW = Path(".github/workflows/release-semver-readiness.yml")
TAG_SLO_SECONDS = 1800

SEMVER_GATE_JOB = "release_semver_gate"
CI_GREEN_JOB = "require_ci_green"
CARGO_VALIDATION_JOB = "release_validate_cargo"
VALIDATION_GATE_JOB = "release_validate_gate"
# require_ci_green's output naming the verified exact-tree attestation schema.
ATTESTATION_SCHEMA_OUTPUT = "ci_attestation_schema"
# require_ci_green's output: the attestation proves the Cargo validation lanes ran.
COVERS_OUTPUT = "ci_covers_release_validation"
GCP_GRAPH_VARIABLE = "MEERKAT_GCP_BUILDBUDDY_ENABLED"
RELEASE_VERSION_STEP_ID = "release_version"
REGISTRY_JOB = "publish_registries"
# The evidence step is the one that resolves the exact-tree readiness artifact.
EVIDENCE_ARTIFACT_PREFIX = "meerkat-semver-attestation-main-"
# The long measurement the tag path must never rerun.
MEASUREMENT_COMMAND = "make semver-breaks"
# The release's own measurement must refuse a post-release tree: measured
# against its own tag it would pass and publish main's tip as that version.
RELEASE_TREE_ENV = "MEERKAT_SEMVER_REQUIRE_RELEASE_TREE"
READINESS_JOB = "semver"
NOTES_STEP_ID = "notes"
NOTES_OUTPUT = "baseline"
PUBLIC_VERIFIER = "scripts/verify-rust-release-public.py"


class ContractError(Exception):
    """A structural precondition the checker cannot see past."""


class UnsupportedExpression(ContractError):
    """The workflow uses expression syntax this evaluator does not model."""


# --------------------------------------------------------------------------
# Workflow extraction (line-oriented, no YAML dependency)
# --------------------------------------------------------------------------

JOB_HEADER = re.compile(r"^  ([A-Za-z0-9_-]+):\s*(?:#.*)?$")
STEP_START = re.compile(r"^      - ")
KEY_LINE = re.compile(r"^(\s*)([A-Za-z0-9_-]+):(.*)$")


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def job_block(text: str, job_name: str) -> list[str]:
    lines = text.splitlines()
    start = None
    for index, line in enumerate(lines):
        match = JOB_HEADER.match(line)
        if match and match.group(1) == job_name:
            start = index
            break
    if start is None:
        raise ContractError(f"job `{job_name}` is not defined in the workflow")
    end = len(lines)
    for index in range(start + 1, len(lines)):
        if JOB_HEADER.match(lines[index]):
            end = index
            break
    return lines[start + 1 : end]


def parse_mapping(lines: list[str], indent: int) -> dict[str, str]:
    """Collect `key: value` pairs at exactly `indent`, folding nested scalars.

    A value on the key line is kept verbatim (plus any more-indented plain
    continuation lines). A block scalar (`|`, `>`, with optional chomping
    indicator) or a nested mapping is folded into one string: literal blocks
    keep newlines, everything else is joined with single spaces. Comment and
    blank lines between keys are skipped.
    """
    mapping: dict[str, str] = {}
    index = 0
    while index < len(lines):
        line = lines[index]
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            index += 1
            continue
        match = KEY_LINE.match(line)
        if not match or len(match.group(1)) != indent:
            index += 1
            continue
        key = match.group(2)
        remainder = match.group(3).strip()
        index += 1
        continuation: list[str] = []
        while index < len(lines):
            candidate = lines[index]
            if candidate.strip() and _indent(candidate) <= indent:
                break
            continuation.append(candidate)
            index += 1
        if re.fullmatch(r"[|>][+-]?", remainder):
            joiner = "\n" if remainder.startswith("|") else " "
            body = [entry.strip() for entry in continuation if entry.strip()]
            mapping[key] = joiner.join(body)
        else:
            parts = [remainder] if remainder else []
            parts.extend(entry.strip() for entry in continuation if entry.strip())
            mapping[key] = " ".join(parts)
    return mapping


@dataclass
class Step:
    fields: dict[str, str]
    lines: list[str] = field(default_factory=list)

    @property
    def name(self) -> str:
        return self.fields.get("name", "<unnamed step>")

    @property
    def condition(self) -> str | None:
        return self.fields.get("if")

    @property
    def run(self) -> str:
        return self.fields.get("run", "")

    @property
    def raw_run(self) -> str:
        """The `run:` block scalar with its relative indentation kept.

        `run` strips every line, which is enough for shell; an embedded
        heredoc in an indentation-sensitive language needs the original
        layout.
        """
        for index, line in enumerate(self.lines):
            match = KEY_LINE.match(line)
            if not (match and len(match.group(1)) == 8 and match.group(2) == "run"):
                continue
            body: list[str] = []
            for candidate in self.lines[index + 1 :]:
                if candidate.strip() and _indent(candidate) <= 8:
                    break
                body.append(candidate)
            width = min((_indent(line) for line in body if line.strip()), default=0)
            return "\n".join(line[width:] for line in body).strip("\n") + "\n"
        return ""

    def raw_with(self, name: str) -> str:
        """The `with.<name>` block scalar (a github-script `script`) as the
        action receives it, relative indentation and blank lines kept; empty
        when the step has none. The input's name is taken in any case, as
        the runner takes it."""
        for index, line in enumerate(self.lines):
            match = KEY_LINE.match(line)
            if not (match and len(match.group(1)) == 8 and match.group(2) == "with"):
                continue
            for inner_index in range(index + 1, len(self.lines)):
                inner = self.lines[inner_index]
                if inner.strip() and _indent(inner) <= 8:
                    break
                key = KEY_LINE.match(inner)
                if not (key and len(key.group(1)) == 10 and key.group(2).lower() == name):
                    continue
                if not re.fullmatch(r"\s*\|[+-]?\s*", key.group(3)):
                    return ""
                body: list[str] = []
                for candidate in self.lines[inner_index + 1 :]:
                    if candidate.strip() and _indent(candidate) <= 10:
                        break
                    body.append(candidate)
                width = min((_indent(line) for line in body if line.strip()), default=0)
                return "\n".join(line[width:] for line in body).strip("\n") + "\n"
        return ""

    @property
    def env(self) -> dict[str, str]:
        """The step's `env:` mapping, values unquoted."""
        return self.nested("env")

    def nested(self, name: str) -> dict[str, str]:
        """The step's `<name>:` mapping (`env`, `with`), values unquoted.

        An input's name under `with` is given in lower case: the runner
        hands an action its inputs by their names in upper case, so `Files`
        is the input `files`, and a check that asks for `files` must find
        it. Names under `env` keep their case, as the shell keeps it."""
        for index, line in enumerate(self.lines):
            match = KEY_LINE.match(line)
            if match and len(match.group(1)) == 8 and match.group(2) == name:
                nested: list[str] = []
                for candidate in self.lines[index + 1 :]:
                    if candidate.strip() and _indent(candidate) <= 8:
                        break
                    nested.append(candidate)
                return {
                    (key.lower() if name == "with" else key): value.strip().strip("'\"")
                    for key, value in parse_mapping(nested, 10).items()
                }
        return {}

    def written_outputs(self) -> set[str]:
        """Output names the step's `run:` writes into `$GITHUB_OUTPUT`."""
        names: set[str] = set()
        for line in self.run.splitlines():
            if "GITHUB_OUTPUT" not in line:
                continue
            match = re.search(r"""echo\s+["']?([A-Za-z_][A-Za-z0-9_-]*)=""", line)
            if match:
                names.add(match.group(1))
        return names


def job_steps(block: list[str]) -> list[Step]:
    steps: list[Step] = []
    in_steps = False
    current: list[str] | None = None
    for line in block:
        if re.match(r"^    steps:\s*$", line):
            in_steps = True
            continue
        if not in_steps:
            continue
        if line.strip() and _indent(line) < 6:
            break
        if STEP_START.match(line):
            if current is not None:
                steps.append(Step(parse_mapping(current, 8), current))
            current = ["        " + line[8:]]
            continue
        if current is not None:
            current.append(line)
    if current is not None:
        steps.append(Step(parse_mapping(current, 8), current))
    if not steps:
        raise ContractError("job defines no steps")
    return steps


# --------------------------------------------------------------------------
# Forms the line parser does not read
# --------------------------------------------------------------------------

# The parser above reads a key as `<indent><bare key>:` and steps over any
# other line at a key's indent. YAML reads more: a quoted key, a space before
# the colon, a flow mapping, a step whose dash is followed by more than one
# space, a `with` written on one line. A rule that asks "does this step set
# `if`" would answer no for `"if": false`, and the runner would answer yes. So
# a workflow is held to the forms the parser reads, and a line in another
# form is a violation: the check refuses what it cannot read.
BARE_KEY_LINE = re.compile(r"^( *)([A-Za-z0-9_-]+):(?:\s+(.*))?$")
STEP_FIRST_KEY = re.compile(r"^( *)- ([A-Za-z0-9_-]+):(?:\s+(.*))?$")
# Step keys whose value is a mapping the checks read by its keys.
STEP_MAPPINGS = ("with", "env")
# Keys of a job, and of the workflow, whose value the checks read line by
# line under the key: written on the key's own line (a flow mapping, a flow
# sequence), what they hold stands on no line of its own.
JOB_BLOCKS = ("steps", "env", "defaults")
WORKFLOW_BLOCKS = ("jobs", "env", "defaults")


def _value_is_block(value: str | None) -> bool:
    """A key line whose value follows on the lines under it: nothing after
    the colon but a comment."""
    return value is None or not value.strip() or value.lstrip().startswith("#")


def _key_value_fault(value: str | None) -> str | None:
    """Why a key's inline value is not one the parser reads as written: an
    alias or an anchor stands for text that is somewhere else."""
    if value is not None and value.lstrip()[:1] in ("*", "&"):
        return "a YAML alias or anchor as its value"
    return None


def _steps_region_faults(region: list[tuple[int, str]], dash: int, where: str) -> list[str]:
    """The lines of one `steps:` list that the parser does not read.

    `dash` is the indent of a step's dash (6 in a workflow job, 4 in a
    composite action); a step's keys stand two columns further in, and the
    keys of its `with` and `env` four. Lines under any other key (a script,
    a condition over several lines) are text and are not judged.
    """
    keys = dash + 2
    nested = dash + 4
    faults: list[str] = []

    def unread(number: int, line: str, why: str) -> None:
        faults.append(f"{where} line {number} is in a form the contract checks do not read ({why}): `{line.strip()}`")

    seen_step = False
    mapping_open: str | None = None
    nested_seen = False
    inputs: set[str] = set()
    for number, line in region:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = _indent(line)
        if indent == dash or (indent == keys and seen_step):
            match = (STEP_FIRST_KEY if indent == dash else BARE_KEY_LINE).match(line)
            mapping_open = None
            nested_seen = False
            if not match:
                unread(
                    number,
                    line,
                    "a step starts as `- <key>:` with one space after the dash"
                    if indent == dash
                    else "a step's key is written `<key>:`, unquoted and with no space before the colon",
                )
                continue
            seen_step = True
            key, value = match.group(2), match.group(3)
            fault = _key_value_fault(value)
            if fault:
                unread(number, line, fault)
            if key in STEP_MAPPINGS:
                if _value_is_block(value):
                    mapping_open = key
                    inputs = set()
                else:
                    unread(number, line, f"`{key}` is written as a block, one key to a line")
        elif not seen_step or indent < keys:
            unread(number, line, f"a step's dash stands at column {dash} and its keys at column {keys}")
        elif mapping_open:
            if indent == nested:
                match = BARE_KEY_LINE.match(line)
                nested_seen = True
                if not match:
                    unread(number, line, "a key of `with` or `env` is written `<key>:`, unquoted and with no space before the colon")
                elif _key_value_fault(match.group(3)):
                    unread(number, line, _key_value_fault(match.group(3)) or "")
                elif mapping_open == "with":
                    # The runner takes an input's name in any case, and the
                    # checks read it so (Step.nested): two spellings of one
                    # name are one input, and which the action gets is not
                    # for a check to guess.
                    if match.group(2).lower() in inputs:
                        unread(number, line, "an input under `with` is named once, and the runner takes its name in any case")
                    inputs.add(match.group(2).lower())
            elif indent < nested or not nested_seen:
                unread(number, line, f"the keys of `with` and `env` stand at column {nested}")
    return faults


def _unread_workflow_lines(text: str) -> list[str]:
    """The lines of a workflow that the line parser does not read: a
    top-level key, a job's name, a job's key, a name under the workflow's or
    a job's `env`, or a line of a job's steps (_steps_region_faults) in a
    form other than the one the parser takes. A job's keys stand at column 4,
    the first of them on the line under the job's name: YAML takes any
    deeper column, and the parser would then read a job without a key."""
    faults: list[str] = []

    def unread(number: int, line: str, why: str) -> None:
        faults.append(f"workflow line {number} is in a form the contract checks do not read ({why}): `{line.strip()}`")

    in_jobs = False
    job_opened = False
    region: list[tuple[int, str]] | None = None
    # An open `env` block: the column of its key, and whether one of its
    # names was seen (they stand two columns further in).
    env_parent: int | None = None
    env_seen = False
    for number, line in enumerate(text.splitlines(), 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            if region is not None:
                region.append((number, line))
            continue
        indent = _indent(line)
        if region is not None:
            if indent > 4:
                region.append((number, line))
                continue
            faults.extend(_steps_region_faults(region, 6, "workflow"))
            region = None
        if env_parent is not None:
            if indent > env_parent:
                if indent == env_parent + 2:
                    env_seen = True
                    match = BARE_KEY_LINE.match(line)
                    if not match:
                        unread(number, line, "a name under `env` is written `<NAME>:`, unquoted and with no space before the colon")
                    elif _key_value_fault(match.group(3)):
                        unread(number, line, _key_value_fault(match.group(3)) or "")
                elif not env_seen or indent < env_parent + 2:
                    unread(number, line, f"the names under this `env` stand at column {env_parent + 2}")
                continue
            env_parent = None
        if job_opened:
            job_opened = False
            if indent != 4:
                unread(number, line, "a job's keys stand at column 4, the first on the line under its name")
        if indent == 0:
            match = BARE_KEY_LINE.match(line)
            if not match:
                unread(number, line, "a top-level key is written `<key>:`")
            elif match.group(2) in WORKFLOW_BLOCKS and not _value_is_block(match.group(3)):
                unread(number, line, f"`{match.group(2)}` is written as a block under its key")
            elif match.group(2) == "env":
                env_parent, env_seen = 0, False
            in_jobs = bool(match) and match.group(2) == "jobs"
        elif not in_jobs:
            continue
        elif indent == 2:
            if not JOB_HEADER.match(line):
                unread(number, line, "a job is named `<name>:` on a line of its own")
            job_opened = True
        elif indent == 4:
            match = BARE_KEY_LINE.match(line)
            if not match:
                unread(number, line, "a job's key is written `<key>:`, unquoted and with no space before the colon")
            elif _key_value_fault(match.group(3)):
                unread(number, line, _key_value_fault(match.group(3)) or "")
            elif match.group(2) in JOB_BLOCKS:
                if not _value_is_block(match.group(3)):
                    unread(number, line, f"`{match.group(2)}` is written as a block under its key")
                elif match.group(2) == "steps":
                    region = []
                elif match.group(2) == "env":
                    env_parent, env_seen = 4, False
        elif indent in (1, 3):
            unread(number, line, "a job's name stands at column 2 and its keys at column 4")
    if region is not None:
        faults.extend(_steps_region_faults(region, 6, "workflow"))
    return faults


def _unread_action_lines(text: str, where: str) -> list[str]:
    """The lines of a composite action's steps that the line parser does not
    read (_steps_region_faults)."""
    region: list[tuple[int, str]] | None = None
    for number, line in enumerate(text.splitlines(), 1):
        if region is None:
            if re.match(r"^  steps:\s*(?:#.*)?$", line):
                region = []
            continue
        if line.strip() and not line.strip().startswith("#") and _indent(line) <= 2:
            break
        region.append((number, line))
    if region is None:
        return [f"{where} has no `steps:` list at column 2 for the contract checks to read"]
    return _steps_region_faults(region, 4, where)


# --------------------------------------------------------------------------
# GitHub Actions expression evaluation (the subset release.yml uses)
# --------------------------------------------------------------------------

TOKEN = re.compile(
    r"\s*(?:"
    r"(?P<string>'(?:[^']|'')*')"
    r"|(?P<op>&&|\|\||==|!=|!|\(|\)|,)"
    r"|(?P<number>\d+(?:\.\d+)?)"
    r"|(?P<ident>[A-Za-z_][A-Za-z0-9_.-]*)"
    r")"
)


def github_ref_name(ref: str) -> str:
    """`github.ref_name` / `GITHUB_REF_NAME` as GitHub sets it: the ref with
    its `refs/heads/` or `refs/tags/` prefix removed (for other refs, its
    `refs/<kind>/` prefix), so `refs/tags/alpha/v1.2.3` is `alpha/v1.2.3`,
    not its last path segment."""
    for prefix in ("refs/heads/", "refs/tags/"):
        if ref.startswith(prefix):
            return ref[len(prefix) :]
    parts = ref.split("/", 2)
    if len(parts) == 3 and parts[0] == "refs":
        return parts[2]
    return ref


@dataclass(frozen=True)
class EventContext:
    """The `github` and `needs` contexts of one hypothetical workflow run."""

    label: str
    event_name: str
    ref: str = "refs/tags/v0.0.0"
    inputs: dict[str, str] = field(default_factory=dict)
    needs_result: str = "success"
    # `<step id>.<output>` -> value, for the outputs this context models. Any
    # other `steps.*.outputs.*` reference raises UnsupportedExpression.
    step_outputs: dict[str, str] = field(default_factory=dict)
    actor: str = "release-bot"
    sha: str = "0" * 40
    run_id: str = "1"
    # Repository variables; an unset variable reads as empty, as on GitHub.
    variables: dict[str, str] = field(default_factory=dict)
    # job -> result, for upstream jobs whose result differs from needs_result.
    job_results: dict[str, str] = field(default_factory=dict)
    # `<job>.<output>` -> value, for the upstream outputs this context models.
    # Any other `needs.*.outputs.*` reference raises UnsupportedExpression.
    job_outputs: dict[str, str] = field(default_factory=dict)

    def resolve(self, path: str) -> str:
        if path == "github.event_name":
            return self.event_name
        if path == "github.ref":
            return self.ref
        if path == "github.ref_name":
            return github_ref_name(self.ref)
        if path == "github.actor":
            return self.actor
        if path == "github.sha":
            return self.sha
        if path == "github.run_id":
            return self.run_id
        if path == "github.token":
            # Never a real credential: scripts run here only against stubs.
            return "contract-check-token"
        if path.startswith("github.event.inputs."):
            # Unset dispatch inputs and push events both read as empty.
            return self.inputs.get(path[len("github.event.inputs.") :], "")
        variable = re.fullmatch(r"vars\.([A-Za-z0-9_]+)", path)
        if variable:
            return self.variables.get(variable.group(1), "")
        needs = re.fullmatch(r"needs\.([A-Za-z0-9_-]+)\.result", path)
        if needs:
            return self.job_results.get(needs.group(1), self.needs_result)
        output = re.fullmatch(r"needs\.([A-Za-z0-9_-]+)\.outputs\.([A-Za-z0-9_-]+)", path)
        if output and f"{output.group(1)}.{output.group(2)}" in self.job_outputs:
            return self.job_outputs[f"{output.group(1)}.{output.group(2)}"]
        # Earlier steps of the same job are evaluated on the happy path, the
        # same assumption `needs_result` makes for upstream jobs.
        if re.fullmatch(r"steps\.[A-Za-z0-9_-]+\.(?:outcome|conclusion)", path):
            return self.needs_result
        # Only the step outputs a context models resolve; anything else stays
        # unsupported, so a gate added on an unmodelled output fails the check
        # closed instead of reading as an empty string.
        output = re.fullmatch(r"steps\.([A-Za-z0-9_-]+)\.outputs\.([A-Za-z0-9_-]+)", path)
        if output and f"{output.group(1)}.{output.group(2)}" in self.step_outputs:
            return self.step_outputs[f"{output.group(1)}.{output.group(2)}"]
        raise UnsupportedExpression(
            f"context `{path}` is not modelled by the release doctor"
        )


def truthy(value: object) -> bool:
    if isinstance(value, bool):
        return value
    if value is None:
        return False
    return value != ""


def _equal(left: object, right: object) -> bool:
    # GitHub compares strings case-insensitively and coerces null to ''.
    def norm(value: object) -> str:
        if value is None:
            return ""
        if isinstance(value, bool):
            return "true" if value else "false"
        return str(value).lower()

    return norm(left) == norm(right)


FUNCTIONS: dict[str, Callable[[list[object]], object]] = {
    "always": lambda args: True,
    "success": lambda args: True,
    "failure": lambda args: False,
    "cancelled": lambda args: False,
    "startsWith": lambda args: str(args[0]).lower().startswith(str(args[1]).lower()),
    "endsWith": lambda args: str(args[0]).lower().endswith(str(args[1]).lower()),
    "contains": lambda args: str(args[1]).lower() in str(args[0]).lower(),
}


class _Parser:
    def __init__(self, expression: str, context: EventContext) -> None:
        self.context = context
        self.tokens: list[tuple[str, str]] = []
        position = 0
        expression = expression.strip()
        while position < len(expression):
            match = TOKEN.match(expression, position)
            if not match or match.end() == position:
                raise UnsupportedExpression(
                    f"cannot tokenise expression near `{expression[position : position + 20]}`"
                )
            position = match.end()
            kind = match.lastgroup
            if kind is None:
                continue
            self.tokens.append((kind, match.group(kind)))
        self.index = 0

    def peek(self) -> tuple[str, str] | None:
        return self.tokens[self.index] if self.index < len(self.tokens) else None

    def take(self) -> tuple[str, str]:
        token = self.peek()
        if token is None:
            raise UnsupportedExpression("unexpected end of expression")
        self.index += 1
        return token

    def expect_op(self, op: str) -> None:
        token = self.take()
        if token != ("op", op):
            raise UnsupportedExpression(f"expected `{op}`, found `{token[1]}`")

    def parse(self) -> object:
        value = self.parse_or()
        if self.peek() is not None:
            raise UnsupportedExpression(f"trailing token `{self.peek()[1]}`")
        return value

    def parse_or(self) -> object:
        left = self.parse_and()
        while self.peek() == ("op", "||"):
            self.take()
            right = self.parse_and()
            left = left if truthy(left) else right
        return left

    def parse_and(self) -> object:
        left = self.parse_equality()
        while self.peek() == ("op", "&&"):
            self.take()
            right = self.parse_equality()
            left = right if truthy(left) else left
        return left

    def parse_equality(self) -> object:
        left = self.parse_unary()
        while self.peek() in (("op", "=="), ("op", "!=")):
            _, op = self.take()
            right = self.parse_unary()
            equal = _equal(left, right)
            left = equal if op == "==" else not equal
        return left

    def parse_unary(self) -> object:
        if self.peek() == ("op", "!"):
            self.take()
            return not truthy(self.parse_unary())
        return self.parse_primary()

    def parse_primary(self) -> object:
        kind, text = self.take()
        if kind == "op" and text == "(":
            value = self.parse_or()
            self.expect_op(")")
            return value
        if kind == "string":
            return text[1:-1].replace("''", "'")
        if kind == "number":
            return text
        if kind == "ident":
            lowered = text.lower()
            if lowered in ("true", "false"):
                return lowered == "true"
            if lowered == "null":
                return None
            if self.peek() == ("op", "("):
                self.take()
                args: list[object] = []
                if self.peek() != ("op", ")"):
                    args.append(self.parse_or())
                    while self.peek() == ("op", ","):
                        self.take()
                        args.append(self.parse_or())
                self.expect_op(")")
                function = FUNCTIONS.get(text)
                if function is None:
                    raise UnsupportedExpression(f"function `{text}()` is not modelled")
                return function(args)
            return self.context.resolve(text)
        raise UnsupportedExpression(f"unexpected token `{text}`")


EXPRESSION = re.compile(r"\$\{\{(.*?)\}\}", re.DOTALL)


def evaluate(expression: str, context: EventContext) -> object:
    """Evaluate one expression, with or without the `${{ }}` wrapper."""
    expression = " ".join(expression.split())
    match = re.fullmatch(r"\$\{\{(.*)\}\}", expression)
    if match:
        expression = match.group(1)
    return _Parser(expression, context).parse()


def step_runs(step: Step, context: EventContext) -> bool:
    condition = step.condition
    if condition is None:
        return True
    return truthy(evaluate(condition, context))


def render(template: str, context: EventContext) -> str:
    """Substitute every evaluable `${{ }}` in a run body; leave the rest."""

    def substitute(match: re.Match[str]) -> str:
        try:
            value = evaluate(match.group(1), context)
        except UnsupportedExpression:
            return match.group(0)
        if value is None:
            return ""
        if isinstance(value, bool):
            return "true" if value else "false"
        return str(value)

    return EXPRESSION.sub(substitute, template)


def render_strict(template: str, context: EventContext) -> str:
    """Substitute every `${{ }}`; raise if any cannot be evaluated.

    For checks that must fail closed: an expression the checker does not
    model is a contract error, never a literal left in place.
    """

    def substitute(match: re.Match[str]) -> str:
        value = evaluate(match.group(1), context)
        if value is None:
            return ""
        if isinstance(value, bool):
            return "true" if value else "false"
        return str(value)

    return EXPRESSION.sub(substitute, template)


# --------------------------------------------------------------------------
# Event contexts
# --------------------------------------------------------------------------

TAG_PUSH = EventContext(label="a tag push", event_name="push")
PACKAGE_RECOVERY = EventContext(
    label="a package-recovery dispatch",
    event_name="workflow_dispatch",
    inputs={"release_tag": "v0.0.0", "publish_release_packages": "true"},
)
HISTORICAL_EVIDENCE = EventContext(
    label="an explicit historical-evidence dispatch",
    event_name="workflow_dispatch",
    inputs={
        "release_tag": "v0.0.0",
        "publish_release_packages": "true",
        "semver_evidence_run_id": "1",
        "semver_evidence_job_id": "2",
    },
)


BRANCH_DISPATCHES = [
    EventContext(
        label=f"{'an' if mode[0] in 'aeiou' else 'a'} {mode} dispatch from {ref} without release_tag",
        event_name="workflow_dispatch",
        ref=ref,
        inputs=inputs,
    )
    # Branches named after the version, including exactly the allowed tag
    # names (github.ref_name is then an allowed tag, so a binding that reads
    # ref_name without checking refs/tags/ would take the branch for the tag).
    for ref in (
        "refs/heads/main",
        "refs/heads/release/v0.0.0",
        "refs/heads/hotfix/0.0.0",
        "refs/heads/v0.0.0",
        "refs/heads/alpha/v0.0.0",
    )
    for mode, inputs in (
        ("package", {"publish_release_packages": "true"}),
        ("alpha crate", {"publish_release_packages": "true", "alpha_crates_only": "true"}),
        ("Web-SDK-only", {"publish_web_sdk_only": "true"}),
        ("asset-only", {"publish_release_assets_only": "true"}),
    )
]


# --------------------------------------------------------------------------
# Checks
# --------------------------------------------------------------------------


def _job_enabled(block: list[str], job_name: str, context: EventContext) -> list[str]:
    job_fields = parse_mapping(block, 4)
    condition = job_fields.get("if")
    if condition is not None and not truthy(evaluate(condition, context)):
        return [f"job `{job_name}` is skipped on {context.label}"]
    return []


def check_semver_evidence(text: str) -> list[str]:
    """Tag releases consume exact-tree pre-tag evidence, never re-measure.

    The evidence must come from a push to main or to the release branch of
    the tag's version (a maintenance release), never from another branch, a
    pull request or a dispatch.
    """
    block = job_block(text, SEMVER_GATE_JOB)
    violations = _job_enabled(block, SEMVER_GATE_JOB, TAG_PUSH)
    steps = job_steps(block)

    evidence_steps = [step for step in steps if EVIDENCE_ARTIFACT_PREFIX in step.run]
    if not evidence_steps:
        violations.append(
            f"job `{SEMVER_GATE_JOB}` has no step that resolves the exact-tree "
            f"`{EVIDENCE_ARTIFACT_PREFIX}<tree>` readiness artifact"
        )
    for step in evidence_steps:
        for context in (TAG_PUSH, PACKAGE_RECOVERY):
            if not step_runs(step, context):
                violations.append(
                    f"step `{step.name}` does not run on {context.label}, so the "
                    "release would not reuse exact-tree pre-tag semver evidence"
                )
        if step_runs(step, HISTORICAL_EVIDENCE):
            violations.append(
                f"step `{step.name}` also runs on {HISTORICAL_EVIDENCE.label}, "
                "which must verify the explicit measurement instead"
            )
        violations.extend(_check_evidence_refs(step))

    for step in steps:
        if MEASUREMENT_COMMAND not in step.run:
            continue
        if step.env.get(RELEASE_TREE_ENV) != "1":
            violations.append(
                f"step `{step.name}` runs `{MEASUREMENT_COMMAND}` without "
                f"`{RELEASE_TREE_ENV}: \"1\"`, so a post-release tree (notes above the "
                "stamped version) would pass and publish as the tagged version"
            )
        for context in (TAG_PUSH, PACKAGE_RECOVERY):
            if step_runs(step, context):
                violations.append(
                    f"step `{step.name}` reruns `{MEASUREMENT_COMMAND}` on "
                    f"{context.label}; the long measurement belongs before the tag"
                )
    return violations


# The version the binding scenarios run against.
BINDING_VERSION = "0.0.0"
CHECKOUT_ACTION = "actions/checkout"


def _run_binding_step(
    step: Step,
    context: EventContext,
    tags: tuple[str, ...],
    checkout_ref: str | None,
    later_refs: tuple[str, ...] = (),
) -> int:
    """Run the step's script as the runner would, in a scratch checkout.

    The repository has two commits: the release commit, which every tag in
    `tags` points at, and a later commit, which every branch points at, as do
    the `refs/tags/` and `refs/heads/` refs in `later_refs`. HEAD
    is what the job's checkout step selects for `context` (`checkout_ref`,
    rendered from its `with.ref`); `None` puts HEAD on the later commit, a
    checkout that did not land on the tag. A ref that does not resolve fails
    the checkout, which refuses the run as the runner would. Every `${{ }}`
    in the step's env and run must evaluate under `context`; one that does
    not raises UnsupportedExpression, so the check fails closed.
    """
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    script = render_strict(step.run, context)
    with tempfile.TemporaryDirectory(prefix="release-binding-") as checkout:
        git_env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": checkout,
            "GIT_AUTHOR_NAME": "binding",
            "GIT_AUTHOR_EMAIL": "binding@example.invalid",
            "GIT_COMMITTER_NAME": "binding",
            "GIT_COMMITTER_EMAIL": "binding@example.invalid",
        }

        def git(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                ["git", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args],
                cwd=checkout,
                env=git_env,
                check=check,
                capture_output=True,
                text=True,
            )

        cargo = Path(checkout, "Cargo.toml")
        cargo.write_text(f'[workspace.package]\nversion = "{BINDING_VERSION}"\n', encoding="utf-8")
        git("init", "-q", "-b", "binding-base")
        git("add", "Cargo.toml")
        git("commit", "-q", "-m", "release")
        for tag in tags:
            git("tag", tag)
        cargo.write_text(
            f'[workspace.package]\nversion = "{BINDING_VERSION}"\n# later\n', encoding="utf-8"
        )
        git("commit", "-q", "-am", "later")
        for later_ref in (context.ref, *later_refs):
            if later_ref.startswith("refs/heads/"):
                git("branch", "-f", later_ref[len("refs/heads/") :], "HEAD")
            elif later_ref.startswith("refs/tags/") and later_ref != context.ref:
                git("tag", "-f", later_ref[len("refs/tags/") :], "HEAD")
        if checkout_ref is not None:
            if git("checkout", "-q", "--detach", checkout_ref, check=False).returncode != 0:
                return 1
        result = subprocess.run(
            ["bash", "-c", script],
            cwd=checkout,
            env={
                **git_env,
                **env,
                "GITHUB_REF": context.ref,
                "GITHUB_REF_NAME": github_ref_name(context.ref),
                "GITHUB_EVENT_NAME": context.event_name,
            },
            capture_output=True,
            text=True,
            check=False,
        )
        return result.returncode


def check_dispatch_binding(text: str) -> list[str]:
    """Every publishing run is bound to an allowed TAG of its version.

    `require_ci_green` gates everything that publishes. Its version step must
    run on a tag push, on a dispatch that names release_tag, and on every
    publishing dispatch that names none, and it must refuse unless the run is
    bound to an allowed tag: `v<version>` in every mode, `alpha/v<version>`
    only for the crates-only alpha canary. The step's script runs against
    scratch checkouts in which HEAD is whatever the job's checkout step
    selects, so what is checked is what the job does, not how it is spelled:
    a branch named after the version, an alpha tag outside the alpha lane,
    and a named tag that is not the checked-out commit must not pass.
    """
    block = job_block(text, CI_GREEN_JOB)
    steps = job_steps(block)
    binding = [step for step in steps if step.fields.get("id") == RELEASE_VERSION_STEP_ID]
    if len(binding) != 1:
        return [
            f"job `{CI_GREEN_JOB}` has {len(binding)} steps with `id: {RELEASE_VERSION_STEP_ID}`; "
            "exactly one must bind the release ref to the workspace version"
        ]
    step = binding[0]
    checkouts = [
        candidate
        for candidate in steps[: steps.index(step)]
        if CHECKOUT_ACTION in candidate.fields.get("uses", "")
    ]
    if len(checkouts) != 1 or "ref" not in checkouts[0].nested("with"):
        return [
            f"job `{CI_GREEN_JOB}` must check out the release ref with exactly one "
            f"`{CHECKOUT_ACTION}` step carrying `with.ref` before `{step.name}`"
        ]
    checkout_expression = checkouts[0].nested("with")["ref"]

    def checkout_for(context: EventContext) -> str:
        return render_strict(checkout_expression, context)

    tag = f"v{BINDING_VERSION}"
    alpha_tag = f"alpha/{tag}"

    def dispatch(label: str, ref: str, **inputs: str) -> EventContext:
        return EventContext(label=label, event_name="workflow_dispatch", ref=ref, inputs=inputs)

    tag_push = EventContext(label=f"a {tag} tag push", event_name="push", ref=f"refs/tags/{tag}")
    named_tag = dispatch(
        f"a package dispatch naming release_tag {tag}",
        "refs/heads/main",
        release_tag=tag,
        publish_release_packages="true",
    )
    alpha_on_tag = dispatch(
        f"an alpha crate dispatch on the {alpha_tag} tag",
        f"refs/tags/{alpha_tag}",
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    alpha_named = dispatch(
        f"an alpha crate dispatch naming release_tag {alpha_tag}",
        "refs/heads/main",
        release_tag=alpha_tag,
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    alpha_without_lane = dispatch(
        f"a package dispatch on the {alpha_tag} tag without alpha_crates_only",
        f"refs/tags/{alpha_tag}",
        publish_release_packages="true",
    )
    alpha_named_without_lane = dispatch(
        f"a package dispatch naming release_tag {alpha_tag} without alpha_crates_only",
        "refs/heads/main",
        release_tag=alpha_tag,
        publish_release_packages="true",
    )
    other_tag_push = EventContext(
        label="a tag push of another version", event_name="push", ref="refs/tags/v9.9.9"
    )
    # A run on the version's tag that names another release_tag: the named
    # tag is what is checked out and published, so it must bind. A binding
    # that preferred github.ref would pass these and publish the named ref.
    tag_ref_naming_branch = dispatch(
        f"a package dispatch on the {tag} tag naming release_tag main (a branch)",
        f"refs/tags/{tag}",
        release_tag="main",
        publish_release_packages="true",
    )
    tag_ref_naming_other_tag = dispatch(
        f"a package dispatch on the {tag} tag naming release_tag v9.9.9 "
        "(a tag on another commit)",
        f"refs/tags/{tag}",
        release_tag="v9.9.9",
        publish_release_packages="true",
    )
    # The same with both tags on one commit (as an alpha tag and its
    # version's tag usually are): outside the alpha lane the named alpha tag
    # must not bind, even though the version's tag is the checked-out commit.
    tag_ref_naming_alpha_same_commit = dispatch(
        f"a package dispatch on the {tag} tag naming release_tag {alpha_tag} "
        "(both tags on one commit, no alpha lane)",
        f"refs/tags/{tag}",
        release_tag=alpha_tag,
        publish_release_packages="true",
    )
    # Near misses of the allowed names: exact matches only.
    near_miss_push = EventContext(
        label=f"a tag push of {tag}1 (a near miss of {tag})",
        event_name="push",
        ref=f"refs/tags/{tag}1",
    )
    near_miss_alpha_rc = dispatch(
        f"an alpha crate dispatch on the {alpha_tag}-rc.1 tag (a near miss of {alpha_tag})",
        f"refs/tags/{alpha_tag}-rc.1",
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    near_miss_alpha = dispatch(
        f"an alpha crate dispatch on the {alpha_tag}1 tag (a near miss of {alpha_tag})",
        f"refs/tags/{alpha_tag}1",
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    # The alpha lane binds only its own version's alpha tag.
    other_alpha_on_tag = dispatch(
        "an alpha crate dispatch on the alpha/v9.9.9 tag (another version)",
        "refs/tags/alpha/v9.9.9",
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    other_alpha_named = dispatch(
        "an alpha crate dispatch naming release_tag alpha/v9.9.9 (another version)",
        "refs/heads/main",
        release_tag="alpha/v9.9.9",
        publish_release_packages="true",
        alpha_crates_only="true",
    )
    # (context, tags, head) where head None means "HEAD off the tag".
    must_accept = [
        (tag_push, (tag,), checkout_for(tag_push)),
        (named_tag, (tag,), checkout_for(named_tag)),
        (alpha_on_tag, (alpha_tag,), checkout_for(alpha_on_tag)),
        (alpha_named, (alpha_tag,), checkout_for(alpha_named)),
    ]
    must_refuse = [
        (other_tag_push, ("v9.9.9",), checkout_for(other_tag_push), ""),
        (
            tag_ref_naming_alpha_same_commit,
            (tag, alpha_tag),
            checkout_for(tag_ref_naming_alpha_same_commit),
            "",
        ),
        (near_miss_push, (f"{tag}1",), checkout_for(near_miss_push), ""),
        (near_miss_alpha_rc, (f"{alpha_tag}-rc.1",), checkout_for(near_miss_alpha_rc), ""),
        (near_miss_alpha, (f"{alpha_tag}1",), checkout_for(near_miss_alpha), ""),
        (other_alpha_on_tag, ("alpha/v9.9.9",), checkout_for(other_alpha_on_tag), ""),
        (other_alpha_named, ("alpha/v9.9.9",), checkout_for(other_alpha_named), ""),
        (alpha_without_lane, (alpha_tag,), checkout_for(alpha_without_lane), ""),
        (alpha_named_without_lane, (alpha_tag,), checkout_for(alpha_named_without_lane), ""),
        # release_tag names the version but no such tag exists (a branch).
        (named_tag, (), None, " (no such tag exists)"),
        # The tag exists but the checked-out commit is a later one.
        (named_tag, (tag,), None, " (the tag is not the checked-out commit)"),
        # Every branch dispatch runs with the allowed tags present on the
        # release commit (the branch is on the later one), so a binding that
        # takes a branch named like a tag for that tag, because the tag
        # exists, is refused too.
        *(
            (context, (tag, alpha_tag), checkout_for(context), "")
            for context in BRANCH_DISPATCHES
        ),
    ]
    violations: list[str] = []
    for context in [
        *(entry[0] for entry in must_accept + must_refuse),
        tag_ref_naming_branch,
        tag_ref_naming_other_tag,
    ]:
        if not step_runs(step, context):
            violations.append(
                f"step `{step.name}` does not run on {context.label}, so nothing binds "
                "that publication to its version's tag"
            )
    if violations:
        return violations
    for context, tags, head in must_accept:
        if _run_binding_step(step, context, tags, head) != 0:
            violations.append(f"step `{step.name}` refuses {context.label}")
    for context, tags, head, detail in must_refuse:
        if _run_binding_step(step, context, tags, head) == 0:
            violations.append(
                f"step `{step.name}` accepts {context.label}{detail}; only an allowed tag "
                f"({tag}, or {alpha_tag} in the alpha lane) may publish {BINDING_VERSION}"
            )
    # The named ref sits on the later commit, where the checkout lands.
    for context, later_ref in (
        (tag_ref_naming_branch, "refs/heads/main"),
        (tag_ref_naming_other_tag, "refs/tags/v9.9.9"),
    ):
        if _run_binding_step(step, context, (tag,), checkout_for(context), (later_ref,)) == 0:
            violations.append(
                f"step `{step.name}` accepts {context.label}; the named release_tag is "
                f"what is checked out, and only an allowed tag ({tag}, or {alpha_tag} in "
                f"the alpha lane) may publish {BINDING_VERSION}"
            )
    return violations


READBACK_FLAG = "--readback-only"


def _is_sdk_publish(step: Step) -> bool:
    return step.name.startswith("Publish ") and step.name.endswith(" SDK")


def check_registry_slo(text: str) -> list[str]:
    """Tag releases read every crate back before the SDK packages publish, then
    enforce the 30 minute crates.io publication SLO without blocking them."""
    block = job_block(text, REGISTRY_JOB)
    violations = _job_enabled(block, REGISTRY_JOB, TAG_PUSH)
    steps = job_steps(block)

    verifier = [
        (index, step) for index, step in enumerate(steps) if PUBLIC_VERIFIER in step.run
    ]
    readback = [(i, s) for i, s in verifier if READBACK_FLAG in s.run]
    slo = [(i, s) for i, s in verifier if READBACK_FLAG not in s.run]
    sdk_indexes = [i for i, s in enumerate(steps) if _is_sdk_publish(s)]

    if not readback:
        violations.append(
            f"job `{REGISTRY_JOB}` has no step that reads every crate back with "
            f"`{PUBLIC_VERIFIER} {READBACK_FLAG}` before the SDK packages publish"
        )
    for index, step in readback:
        if not step_runs(step, TAG_PUSH):
            violations.append(f"step `{step.name}` does not run on {TAG_PUSH.label}")
        if sdk_indexes and index > min(sdk_indexes):
            violations.append(
                f"step `{step.name}` runs after an SDK publish step; the SDK "
                "packages must follow the crate readback"
            )

    if not slo:
        violations.append(
            f"job `{REGISTRY_JOB}` has no step that enforces the publication SLO "
            f"with `{PUBLIC_VERIFIER} --slo-seconds`"
        )
    for index, step in slo:
        if not step_runs(step, TAG_PUSH):
            violations.append(f"step `{step.name}` does not run on {TAG_PUSH.label}")
            continue
        if sdk_indexes and index < max(sdk_indexes):
            violations.append(
                f"step `{step.name}` runs before an SDK publish step; SDK "
                "publication must not wait on the publication SLO"
            )
        rendered = render(step.run, TAG_PUSH)
        if "--window-started-at" not in rendered and "--tag-pushed-at" not in rendered:
            violations.append(
                f"step `{step.name}` gives `{PUBLIC_VERIFIER}` no SLO window start"
            )
        match = re.search(r"--slo-seconds[\s=]+(\S+)", rendered)
        if not match:
            violations.append(
                f"step `{step.name}` invokes `{PUBLIC_VERIFIER}` without `--slo-seconds`"
            )
            continue
        value = match.group(1)
        if "${{" in value:
            violations.append(
                f"step `{step.name}` passes `--slo-seconds` as an expression the "
                f"release doctor cannot evaluate: `{value}`"
            )
        elif value != str(TAG_SLO_SECONDS):
            violations.append(
                f"step `{step.name}` passes `--slo-seconds {value}` on {TAG_PUSH.label}; "
                f"the publication SLO is {TAG_SLO_SECONDS} seconds"
            )
    return violations


def _attested_tag(covers: str, schema: str = "4", **kwargs: object) -> EventContext:
    """A tag push whose require_ci_green verified an attestation of `schema`
    that does (covers == "true") or does not cover the Cargo lanes."""
    return EventContext(
        label=kwargs.pop("label", f"a tag push whose attestation covers the Cargo lanes ({covers})"),
        event_name="push",
        job_outputs={
            f"{CI_GREEN_JOB}.{ATTESTATION_SCHEMA_OUTPUT}": schema,
            f"{CI_GREEN_JOB}.{COVERS_OUTPUT}": covers,
        },
        **kwargs,
    )


def _runner_env(context: EventContext) -> dict[str, str]:
    """The default environment a runner gives every step of `context`."""
    return {
        "PATH": os.environ.get("PATH", ""),
        "GITHUB_SHA": context.sha,
        "GITHUB_REF": context.ref,
        "GITHUB_REF_NAME": github_ref_name(context.ref),
        "GITHUB_EVENT_NAME": context.event_name,
        "GITHUB_REPOSITORY": "example/meerkat",
        "GITHUB_RUN_ID": context.run_id,
    }


def _run_gate_script(step: Step, context: EventContext) -> tuple[int, str]:
    """Run a gate job's shell step as the runner would."""
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    script = render_strict(step.run, context)
    result = subprocess.run(
        ["bash", "-c", script],
        env={**_runner_env(context), **env},
        capture_output=True,
        text=True,
        check=False,
    )
    return result.returncode, result.stdout + result.stderr


def _attestation(**overrides: object) -> dict:
    """A schema-4 attestation for the binding scenario, every lane green."""
    document: dict = {
        "schema_version": 4,
        "repository": "example/meerkat",
        "commit_sha": "1" * 40,
        "tree_sha": "2" * 40,
        "workflow": "CI",
        "workflow_run_id": "11",
        "workflow_run_attempt": "1",
        "event": "push",
        "ref": "refs/heads/main",
        "validation_backend": "github-hosted-cargo",
        "validation_result": "success",
        "plan": {"mode": "workspace", "generated_contract": True},
        "component_results": {
            "changes": "success",
            "fmt_governance": "success",
            "ratchets": "success",
            "sdk_host": "success",
        },
    }
    for path, value in overrides.items():
        target = document
        keys = path.split("__")
        for key in keys[:-1]:
            target = target.setdefault(key, {})
        if value is None:
            target.pop(keys[-1], None)
        else:
            target[keys[-1]] = value
    return document


def _reused_evidence(**overrides: str) -> dict:
    """reused_test_evidence as CI writes it for a release-projection plan."""
    return {
        "classifier": "release-projection-only",
        "from_version": "0.0.0",
        "to_version": "0.0.1",
        "base_commit_sha": "3" * 40,
        "base_tree_sha": "4" * 40,
        "workflow": "CI",
        "workflow_run_id": "9",
        "workflow_run_attempt": "1",
        "attestation_artifact": "meerkat-ci-attestation-" + "3" * 40 + "-1",
        **overrides,
    }


def _run_attestation_step(step: Step, attestation: dict) -> tuple[int, dict[str, str], str]:
    """Run a require_ci_green attestation step on `attestation`, in a scratch
    checkout whose Cargo.toml carries BINDING_VERSION (the tag's version):
    its exit, the outputs it wrote and its log."""
    context = EventContext(
        label=TAG_PUSH.label,
        event_name="push",
        step_outputs={
            "ci_run.run_id": "11",
            "ci_run.run_attempt": "1",
            "release_ref.sha": "1" * 40,
            "release_ref.tree": "2" * 40,
        },
    )
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    with tempfile.TemporaryDirectory(prefix="release-attestation-") as scratch:
        Path(scratch, "Cargo.toml").write_text(
            f'[workspace.package]\nversion = "{BINDING_VERSION}"\n', encoding="utf-8"
        )
        directory = Path(scratch, "meerkat-ci-attestation")
        directory.mkdir()
        Path(directory, "attestation.json").write_text(json.dumps(attestation), encoding="utf-8")
        output = Path(scratch, "github-output")
        output.write_text("", encoding="utf-8")
        result = subprocess.run(
            ["bash", "-c", render_strict(step.raw_run, context)],
            cwd=scratch,
            env={
                **_runner_env(context),
                "GITHUB_REPOSITORY": "example/meerkat",
                "RUNNER_TEMP": scratch,
                "GITHUB_OUTPUT": str(output),
                **env,
            },
            capture_output=True,
            text=True,
            check=False,
        )
        outputs = dict(
            line.split("=", 1) for line in output.read_text(encoding="utf-8").splitlines() if "=" in line
        )
        return result.returncode, outputs, result.stdout + result.stderr


def _coverage_of(step: Step, attestation: dict) -> tuple[int, dict[str, str]]:
    """Run the attestation step on `attestation`; its exit and outputs."""
    status, outputs, _ = _run_attestation_step(step, attestation)
    return status, outputs


# The pushes whose CI attestation or readiness evidence a tag of
# BINDING_VERSION trusts: main, and release/<version>, the branch a
# maintenance release of that version is tagged on. (label, ref).
TRUSTED_PUSHES = (
    ("a push to main", "refs/heads/main"),
    (
        f"a push to release/{BINDING_VERSION} (a maintenance release of the tag's version)",
        f"refs/heads/release/{BINDING_VERSION}",
    ),
)
# Pushes no tag of BINDING_VERSION trusts: another version's release branch,
# near misses of the version's own, and other branches, some named after it.
UNTRUSTED_PUSHES = (
    ("a push to release/9.9.9 (another version's release branch)", "refs/heads/release/9.9.9"),
    (f"a push to release/v{BINDING_VERSION}", f"refs/heads/release/v{BINDING_VERSION}"),
    (f"a push to release/{BINDING_VERSION}-next", f"refs/heads/release/{BINDING_VERSION}-next"),
    (f"a push to release/{BINDING_VERSION}/next", f"refs/heads/release/{BINDING_VERSION}/next"),
    (f"a push to hotfix/{BINDING_VERSION}", f"refs/heads/hotfix/{BINDING_VERSION}"),
    (f"a push to v{BINDING_VERSION} (a branch)", f"refs/heads/v{BINDING_VERSION}"),
    ("a push to feature/next", "refs/heads/feature/next"),
)
TRUSTED_ONLY = (
    f"only a push to main or to release/{BINDING_VERSION}, the release branch of the "
    "tag's version, qualifies"
)


def _check_attestation_refs(ci_block: list[str]) -> list[str]:
    """The CI attestation require_ci_green verifies names a trusted push.

    It must come from a push to main or to the release branch of the
    checked-out version (a maintenance release, tagged there without reaching
    main); another branch, a tag, a pull request or a dispatch never
    qualifies. The verifying step is the one whose output require_ci_green
    exposes as the attestation schema, run on scratch attestations.
    """
    outputs = parse_mapping(ci_block, 4).get("outputs", "")
    wiring = re.search(
        rf"\b{ATTESTATION_SCHEMA_OUTPUT}:\s*\$\{{\{{\s*steps\.([A-Za-z0-9_-]+)\.outputs\.[A-Za-z0-9_-]+\s*\}}\}}",
        outputs,
    )
    if wiring is None:
        return [f"job `{CI_GREEN_JOB}` does not expose `{ATTESTATION_SCHEMA_OUTPUT}` from a step output"]
    verifiers = [step for step in job_steps(ci_block) if step.fields.get("id") == wiring.group(1)]
    if len(verifiers) != 1:
        return [f"job `{CI_GREEN_JOB}` has {len(verifiers)} steps with `id: {wiring.group(1)}`"]
    verifier = verifiers[0]
    violations: list[str] = []
    if not step_runs(verifier, TAG_PUSH):
        violations.append(f"step `{verifier.name}` does not run on {TAG_PUSH.label}")
    refused = [
        *((label, _attestation(ref=ref)) for label, ref in UNTRUSTED_PUSHES),
        (f"the tag v{BINDING_VERSION}", _attestation(ref=f"refs/tags/v{BINDING_VERSION}")),
        (
            "a pull request into a release branch",
            _attestation(event="pull_request", ref="refs/pull/1/merge"),
        ),
        (
            f"a dispatch on release/{BINDING_VERSION}",
            _attestation(event="workflow_dispatch", ref=f"refs/heads/release/{BINDING_VERSION}"),
        ),
    ]
    for label, ref in TRUSTED_PUSHES:
        status, _, log = _run_attestation_step(verifier, _attestation(ref=ref))
        if status != 0:
            violations.append(
                f"step `{verifier.name}` refuses the CI attestation of {label}: "
                + " | ".join(line for line in log.splitlines() if line.strip())
            )
    for label, attestation in refused:
        status, _, _ = _run_attestation_step(verifier, attestation)
        if status == 0:
            violations.append(
                f"step `{verifier.name}` accepts the CI attestation of {label}; {TRUSTED_ONLY}"
            )
    return violations


# require_ci_green's step that waits for the release commit's CI run: an
# actions/github-script step whose outputs name the run and attempt whose
# attestation a tag then verifies.
CI_RUN_STEP_ID = "ci_run"
GITHUB_SCRIPT_ACTION = "actions/github-script@"
# The release commit the lookup scenarios wait for (release_ref's `sha`).
LOOKUP_RELEASE_SHA = "1" * 40
LOOKUP_MODES = {
    True: "the API applying its own filters",
    False: "the API ignoring every filter, so that only the script's own filter binds",
}
# The words of the line in which the lookup gives the reader's verdict on one
# attempt ("CI attempt N on BRANCH (URL) is [not] enough for Core: REASONS").
LOOKUP_VERDICT = "enough for Core: "

# Runs a github-script body as actions/github-script v7 does: the body of an
# AsyncFunction(require, github, context, core) whose `require` is v7's
# wrapper (src/wrap-require.ts). Each scenario runs in its own checkout
# against a stub of the runs API that serves the scenario's runs for the
# current poll (its last list stays), either applying the API's filters
# (workflow, branch, event, head_sha, status) or none of them, and a fake
# clock that each poll's sleep advances, so a lookup that never finds a run
# it accepts reaches its timeout at once.
# Usage: node <harness> <script> <scenarios.json> <results.json>.
_GITHUB_SCRIPT_HARNESS = r"""
"use strict";
const fs = require("fs");
const path = require("path");

const [scriptPath, scenariosPath, resultsPath] = process.argv.slice(2);
const body = fs.readFileSync(scriptPath, "utf8");
const scenarios = JSON.parse(fs.readFileSync(scenariosPath, "utf8"));
const AsyncFunction = Object.getPrototypeOf(async () => {}).constructor;
const wrapRequire = new Proxy(require, {
  apply: (target, thisArg, [moduleID]) => {
    if (moduleID.startsWith(".")) {
      return target.apply(thisArg, [path.resolve(moduleID)]);
    }
    const modulePath = target.resolve.apply(thisArg, [moduleID, { paths: [process.cwd()] }]);
    return target.apply(thisArg, [modulePath]);
  },
});

// A lookup still polling after this many API calls reaches no verdict.
const MAX_CALLS = 50000;
const START = 1000000;
const clock = { now: START, sleeps: 0 };
Date.now = () => clock.now;
globalThis.setTimeout = (callback, ms, ...args) => {
  clock.now += Number(ms) || 0;
  clock.sleeps += 1;
  setImmediate(() => callback(...args));
  return 0;
};

function served(scenario, params) {
  const { timeline } = scenario;
  const runs = timeline[Math.min(clock.sleeps, timeline.length - 1)];
  if (!scenario.filtered) return runs;
  return runs.filter(
    (run) =>
      params.workflow_id === "ci.yml" &&
      (params.branch === undefined || run.head_branch === params.branch) &&
      (params.event === undefined || run.event === params.event) &&
      (params.head_sha === undefined || run.head_sha === params.head_sha) &&
      (params.status === undefined || run.status === params.status || run.conclusion === params.status)
  );
}

async function judge(scenario) {
  process.chdir(scenario.dir);
  // Each scenario's job has a RUNNER_TEMP of its own (the parent's evidence
  // reader and the release commit's changed paths live there).
  if (scenario.runner_temp) process.env.RUNNER_TEMP = scenario.runner_temp;
  clock.now = START;
  clock.sleeps = 0;
  let calls = 0;
  const result = { outputs: {}, failed: null, warnings: [], infos: [], error: null, hung: false };
  const core = {
    debug: () => {},
    info: (message) => result.infos.push(String(message)),
    notice: () => {},
    error: () => {},
    warning: (message) => result.warnings.push(String(message)),
    setFailed: (message) => {
      if (result.failed === null) result.failed = String(message);
    },
    setOutput: (name, value) => {
      result.outputs[name] = String(value);
    },
  };
  const listWorkflowRuns = async (params) => {
    calls += 1;
    if (calls > MAX_CALLS) {
      result.hung = true;
      throw new Error(`no verdict after ${MAX_CALLS} API calls`);
    }
    const runs = served(scenario, params).map((run) => ({ ...run }));
    return { data: { total_count: runs.length, workflow_runs: runs } };
  };
  // The run's artifacts (the run id is a path parameter, always applied;
  // the name filter only when the API applies its filters), each a zip.
  const listWorkflowRunArtifacts = async (params) => {
    calls += 1;
    const artifacts = (scenario.artifacts ?? [])
      .filter((artifact) => artifact.run_id === params.run_id)
      .filter((artifact) => !scenario.filtered || params.name === undefined || artifact.name === params.name)
      .map(({ id, name, expired }) => ({ id, name, expired }));
    return { data: { total_count: artifacts.length, artifacts } };
  };
  const downloadArtifact = async (params) => {
    calls += 1;
    const artifact = (scenario.artifacts ?? []).find((candidate) => candidate.id === params.artifact_id);
    if (!artifact) throw new Error(`no artifact ${params.artifact_id}`);
    return { data: Buffer.from(artifact.zip, "base64") };
  };
  const github = { rest: { actions: { listWorkflowRuns, listWorkflowRunArtifacts, downloadArtifact } } };
  const context = { repo: { owner: "example", repo: "meerkat" } };
  try {
    await new AsyncFunction("require", "github", "context", "core", body)(wrapRequire, github, context, core);
  } catch (error) {
    result.error = String((error && error.stack) || error);
  }
  return result;
}

(async () => {
  const results = [];
  for (const scenario of scenarios) results.push(await judge(scenario));
  fs.writeFileSync(resultsPath, JSON.stringify(results));
})().catch((error) => {
  process.stderr.write(`${(error && error.stack) || error}\n`);
  process.exit(1);
});
"""


@dataclass(frozen=True)
class _LookupScenario:
    """One situation the exact-commit CI lookup judges: the runs of ci.yml
    the API lists at each poll (the last list stays), the checkout's
    Cargo.toml, and the run id and attempt the lookup must select, or None
    when it must fail."""

    label: str
    timeline: tuple[tuple[dict, ...], ...]
    selects: tuple[str, str] | None
    cargo: str = f'[workspace.package]\nversion = "{BINDING_VERSION}"\n'
    # The run is cancelled first: the lookup must say how to re-run it.
    warns: bool = False
    # The exact-tree attestations the runs left: (run id, attempt, record).
    attestations: tuple[tuple[int, int, dict], ...] = ()
    # Whether the checkout holds its own copy of the product-scoped evidence
    # reader, which must never judge (the release commit could edit it).
    reader: bool = True
    # The copy that judges: the release commit's first parent's, which the
    # job writes under RUNNER_TEMP ("real": this tree's reader; "refusing": a
    # copy whose rule refuses every run; None: the parent has no reader).
    parent_reader: str | None = "real"
    # The release commit's changes against that parent, written next to it
    # as `git diff --name-status --no-renames` lines (a bare path is a
    # modified one); None when the job could not list them.
    changed: tuple[str, ...] | None = ()
    # What the warning of a selected run must say, each in one warning.
    warning_says: tuple[str, ...] = ()
    # What no warning of a selected run may say.
    warning_lacks: tuple[str, ...] = ()
    # The label of the scenario this one repeats with the run concluded
    # cancelled instead of failed: the lookup must answer both alike and give
    # the reader's verdict on each attempt in the same words.
    same_as: str | None = None


# A failed push run's attestation with product evidence: every job but those
# named in `failed` succeeded; `failed` maps a job to its product, and
# `conclusion` is what those jobs concluded ("cancelled" for a row that
# reached its time cap). `extra` are further job records as the gate writes
# them, and `lanes` the lanes its lane check flagged.
def _scoped_attestation(
    failed: dict[str, str],
    *,
    evidence: bool = True,
    mode: str = "workspace",
    conclusion: str = "failure",
    extra: tuple[dict, ...] = (),
    lanes: tuple[str, ...] = ("Main unit tests",),
) -> dict:
    jobs = [
        {"name": "Change classification", "conclusion": "success", "product": "core", "downstream": False},
        {"name": "Main unit tests (core)", "conclusion": "success", "product": "core", "downstream": False},
        *(
            {"name": name, "conclusion": conclusion, "product": product, "downstream": False}
            for name, product in failed.items()
        ),
        *extra,
    ]
    record = {
        "schema_version": 4,
        "validation_backend": "github-hosted-cargo",
        "validation_result": "failure",
        "plan": {"mode": mode},
    }
    if evidence:
        record["product_evidence"] = {"version": 2, "plan_errors": 0, "failed_lanes": list(lanes), "jobs": jobs}
    return record


def _ci_run(run_id: int, branch: str, **overrides: object) -> dict:
    """A run of ci.yml as the runs API lists it; by default a successful
    push run at the release commit on `branch`."""
    return {
        "id": run_id,
        "run_attempt": 1,
        "head_sha": LOOKUP_RELEASE_SHA,
        "head_branch": branch,
        "event": "push",
        "status": "completed",
        "conclusion": "success",
        "html_url": f"https://example.invalid/runs/{run_id}",
        **overrides,
    }


def _lookup_scenarios() -> list[_LookupScenario]:
    release_branch = f"release/{BINDING_VERSION}"
    pending = {"status": "in_progress", "conclusion": None}
    scenarios = [
        _LookupScenario(
            f"the successful CI run of {label}",
            ((_ci_run(1 + index, github_ref_name(ref)),),),
            (str(1 + index), "1"),
        )
        for index, (label, ref) in enumerate(TRUSTED_PUSHES)
    ]
    scenarios += [
        _LookupScenario(
            f"the successful CI run of a push to {release_branch} while the main run of that commit "
            "is still in progress",
            ((_ci_run(3, "main", **pending), _ci_run(4, release_branch)),),
            ("4", "1"),
        ),
        _LookupScenario(
            f"a push run on {release_branch} that is missing, then in progress, then successful",
            ((), (_ci_run(5, release_branch, **pending),), (_ci_run(5, release_branch),)),
            ("5", "1"),
        ),
        _LookupScenario(
            f"a cancelled push run on {release_branch} whose re-run succeeds",
            (
                (_ci_run(6, release_branch, conclusion="cancelled"),),
                (_ci_run(6, release_branch, run_attempt=2, **pending),),
                (_ci_run(6, release_branch, run_attempt=2),),
            ),
            ("6", "2"),
            warns=True,
        ),
        _LookupScenario(
            f"the successful CI run of a push to {release_branch}, the workspace version following "
            "other tables",
            ((_ci_run(7, release_branch),),),
            ("7", "1"),
            cargo=(
                "[workspace]\nmembers = []\n\n"
                f'[workspace.package]\nedition = "2024"\nversion = "{BINDING_VERSION}"\n\n'
                '[workspace.dependencies]\nversion = "9.9.9"\n'
            ),
        ),
    ]
    scenarios += [
        _LookupScenario(
            f"the successful CI run of {label}",
            ((_ci_run(10 + index, github_ref_name(ref)),),),
            None,
        )
        for index, (label, ref) in enumerate(UNTRUSTED_PUSHES)
    ]
    scenarios += [
        _LookupScenario(
            f"a successful dispatch run on {release_branch}",
            ((_ci_run(20, release_branch, event="workflow_dispatch"),),),
            None,
        ),
        _LookupScenario(
            f"a successful pull_request run on {release_branch}",
            ((_ci_run(21, release_branch, event="pull_request"),),),
            None,
        ),
        _LookupScenario(
            f"a successful push run on {release_branch} at another commit",
            ((_ci_run(22, release_branch, head_sha="2" * 40),),),
            None,
        ),
        _LookupScenario(
            f"a failed push run on {release_branch}",
            ((_ci_run(23, release_branch, conclusion="failure"),),),
            None,
        ),
        _LookupScenario(
            f"the successful CI run of a push to {release_branch} while the checked-out version is 9.9.9",
            ((_ci_run(24, release_branch),),),
            None,
            cargo='[workspace.package]\nversion = "9.9.9"\n',
        ),
        _LookupScenario(
            f"the successful CI run of a push to {release_branch} while the checked-out Cargo.toml "
            "has no workspace version",
            ((_ci_run(25, release_branch),),),
            None,
            cargo='[package]\nname = "binding"\nversion = "9.9.9"\n',
        ),
    ]
    # A failed run counts for Core only through its attestation's product
    # evidence, judged by the release commit's first parent's copy of
    # scripts/ci-product-evidence.mjs (never the checkout's own): every
    # failure must sit in a row Core does not depend on, and the commit must
    # change nothing that decides the evidence.
    failed = {"conclusion": "failure"}
    connect_red = {"Main unit tests (connect[console])": "connect"}
    names_the_rows = ("only in rows Core does not depend on", "Main unit tests (connect[console])")
    failed_runs = [
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row",
            ((_ci_run(30, "main", **failed),),),
            ("30", "1"),
            warns=True,
            attestations=((30, 1, _scoped_attestation(connect_red)),),
            warning_says=names_the_rows,
        ),
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row, judged by the parent's reader, "
            "which refuses it while the checkout's own would accept it",
            ((_ci_run(39, "main", **failed),),),
            None,
            attestations=((39, 1, _scoped_attestation(connect_red)),),
            parent_reader="refusing",
        ),
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row, of a release commit that changes "
            "scripts/ci-product-evidence.mjs",
            ((_ci_run(40, "main", **failed),),),
            None,
            attestations=((40, 1, _scoped_attestation(connect_red)),),
            changed=("crates/meerkat-core/src/lib.rs", "scripts/ci-product-evidence.mjs"),
        ),
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row, of a release commit whose changes "
            "against its parent are unknown",
            ((_ci_run(41, "main", **failed),),),
            None,
            attestations=((41, 1, _scoped_attestation(connect_red)),),
            changed=None,
        ),
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row, of a release commit that moves a Core "
            "package under Meta's root",
            ((_ci_run(43, "main", **failed),),),
            None,
            attestations=((43, 1, _scoped_attestation(connect_red)),),
            changed=("D\tcrates/meerkat-moved/Cargo.toml", "A\tmeta/crates/meerkat-moved/Cargo.toml"),
        ),
        _LookupScenario(
            "a failed push run on main whose attestation says every lane succeeded",
            ((_ci_run(42, "main", **failed),),),
            None,
            attestations=((42, 1, {**_scoped_attestation(connect_red), "validation_result": "success"}),),
        ),
        _LookupScenario(
            "a failed push run on main whose failures include a Core row",
            ((_ci_run(31, "main", **failed),),),
            None,
            attestations=((31, 1, _scoped_attestation({**connect_red, "Clippy (core)": "core"})),),
        ),
        _LookupScenario(
            "a failed push run on main whose attestation has no product evidence",
            ((_ci_run(32, "main", **failed),),),
            None,
            attestations=((32, 1, _scoped_attestation(connect_red, evidence=False)),),
        ),
        _LookupScenario(
            "a failed push run on main that left no attestation",
            ((_ci_run(33, "main", **failed),),),
            None,
        ),
        _LookupScenario(
            "a failed push run on main whose only failure is a Connect row, of a release commit whose parent "
            "has no evidence reader",
            ((_ci_run(34, "main", **failed),),),
            None,
            attestations=((34, 1, _scoped_attestation(connect_red)),),
            parent_reader=None,
        ),
        _LookupScenario(
            "a failed release-projection push run on main whose only failure is a Connect row",
            ((_ci_run(35, "main", **failed),),),
            None,
            attestations=((35, 1, _scoped_attestation(connect_red, mode="release-projection")),),
        ),
        _LookupScenario(
            "a failed push run on main with a Core row red, whose re-run fails only in a Connect row",
            (
                (_ci_run(36, "main", **failed),),
                (_ci_run(36, "main", run_attempt=2, **pending),),
                (_ci_run(36, "main", run_attempt=2, **failed),),
            ),
            ("36", "2"),
            warns=True,
            attestations=(
                (36, 1, _scoped_attestation({"Clippy (core)": "core"})),
                (36, 2, _scoped_attestation(connect_red)),
            ),
            warning_says=names_the_rows,
        ),
        # An attestation that does not account for the attempt as the reader
        # needs it: a job Core depends on that had not concluded when the gate
        # listed the jobs, a wave that never ran because the row it needs did
        # not succeed (GitHub lists such a wave once, skipped, under its
        # unexpanded matrix name, which names no row; the record holds each
        # row the plan gave the wave as one that did not run, and the gate
        # flags its lane), and an attestation that is another attempt's.
        _LookupScenario(
            "a failed push run on main whose attestation shows a Core row that had not concluded",
            ((_ci_run(47, "main", **failed),),),
            None,
            attestations=(
                (
                    47,
                    1,
                    _scoped_attestation(
                        connect_red,
                        extra=(
                            {"name": "Clippy (core)", "conclusion": "pending", "product": "core", "downstream": False},
                        ),
                    ),
                ),
            ),
        ),
        _LookupScenario(
            "a failed push run on main in which a wave holding a Core row was skipped behind the Connect row that failed",
            ((_ci_run(48, "main", **failed),),),
            None,
            attestations=(
                (
                    48,
                    1,
                    _scoped_attestation(
                        connect_red,
                        extra=(
                            {
                                "name": "Main unit tests (${{ matrix.name }})",
                                "conclusion": "skipped",
                                "product": None,
                                "downstream": False,
                            },
                            {
                                "name": "Main unit tests (core 1/2)",
                                "conclusion": "not_run",
                                "product": "core",
                                "downstream": False,
                            },
                        ),
                    ),
                ),
            ),
        ),
        _LookupScenario(
            "a failed push run on main in which a wave holding Connect's rows alone was skipped behind the Connect "
            "row that failed",
            ((_ci_run(50, "main", **failed),),),
            ("50", "1"),
            warns=True,
            attestations=(
                (
                    50,
                    1,
                    _scoped_attestation(
                        connect_red,
                        extra=(
                            {
                                "name": "Main unit tests (${{ matrix.name }})",
                                "conclusion": "skipped",
                                "product": None,
                                "downstream": False,
                            },
                            {
                                "name": "Main unit tests (connect[host])",
                                "conclusion": "not_run",
                                "product": "connect",
                                "downstream": False,
                            },
                        ),
                    ),
                ),
            ),
            warning_says=names_the_rows,
        ),
        _LookupScenario(
            "a failed push run on main whose only attestation is another attempt's",
            ((_ci_run(49, "main", **failed),),),
            None,
            attestations=((49, 2, _scoped_attestation(connect_red)),),
        ),
        _LookupScenario(
            f"a failed push run on {release_branch} at another commit whose only failure is a Connect row",
            ((_ci_run(38, release_branch, head_sha="2" * 40, **failed),),),
            None,
            attestations=((38, 1, _scoped_attestation(connect_red)),),
        ),
    ]
    scenarios += failed_runs
    # A run that concluded cancelled is judged by its attestation, as a
    # failed one is, and by nothing else: every scenario of a failed run above
    # is repeated with that run concluded cancelled, and the lookup must
    # answer both alike and give the reader's verdict in the same words.
    scenarios += [_concluded_cancelled(scenario) for scenario in failed_runs]
    # A lane job that GitHub lists cancelled without its rows, and the one
    # row the plan gave it, which the record names as a row that did not run.
    cancelled_wave = (
        {
            "name": "Main unit tests (${{ matrix.name }})",
            "conclusion": "cancelled",
            "product": None,
            "downstream": False,
        },
        {
            "name": "Main unit tests (connect[host])",
            "conclusion": "not_run",
            "product": "connect",
            "downstream": False,
        },
    )
    # A row that reaches its time cap is cancelled, and GitHub concludes the
    # run cancelled although the run was not: its gate ran and attested every
    # job, the capped row as cancelled. An attempt cancelled before its gate
    # (superseded by a newer push, or cancelled by hand) left no attestation.
    scenarios += [
        _LookupScenario(
            "a push run on main that concluded cancelled, whose attestation shows only a Connect row cancelled "
            "at its time cap",
            ((_ci_run(37, "main", conclusion="cancelled"),),),
            ("37", "1"),
            warns=True,
            attestations=((37, 1, _scoped_attestation(connect_red, conclusion="cancelled")),),
            warning_says=(
                *names_the_rows,
                "concluded cancelled",
                "Its gate ran and attested it; cancelled in the attestation, as a row at its time limit is: "
                "Main unit tests (connect[console])",
            ),
        ),
        _LookupScenario(
            "a push run on main that concluded cancelled, whose attestation shows a Core row cancelled at its "
            "time cap",
            ((_ci_run(45, "main", conclusion="cancelled"),),),
            None,
            attestations=(
                (45, 1, _scoped_attestation({**connect_red, "Clippy (core)": "core"}, conclusion="cancelled")),
            ),
        ),
        _LookupScenario(
            "a push run on main whose attempt was cancelled before its gate and left no attestation",
            ((_ci_run(46, "main", conclusion="cancelled"),),),
            None,
        ),
        # A lane job listed without its rows is no row. GitHub lists it under
        # its name with the matrix expression still in it when its rows were
        # never made, and the record names the rows it stood for one by one
        # as rows that did not run. It ran nothing and reached no time limit,
        # so the warning does not name it among the rows cancelled.
        _LookupScenario(
            "a push run on main that concluded cancelled, in which a wave holding Connect's rows alone is listed "
            "cancelled without its rows",
            ((_ci_run(51, "main", conclusion="cancelled"),),),
            ("51", "1"),
            warns=True,
            attestations=((51, 1, _scoped_attestation(connect_red, extra=cancelled_wave)),),
            warning_says=(
                *names_the_rows,
                "concluded cancelled",
                "Its gate ran and attested it; the attestation records no cancelled row",
            ),
            warning_lacks=(cancelled_wave[0]["name"],),
        ),
        _LookupScenario(
            "a push run on main that concluded cancelled, with a Connect row cancelled at its time cap and such a "
            "wave beside it",
            ((_ci_run(52, "main", conclusion="cancelled"),),),
            ("52", "1"),
            warns=True,
            attestations=((52, 1, _scoped_attestation(connect_red, conclusion="cancelled", extra=cancelled_wave)),),
            warning_says=(
                *names_the_rows,
                "concluded cancelled",
                "Its gate ran and attested it; cancelled in the attestation, as a row at its time limit is: "
                "Main unit tests (connect[console])",
            ),
            warning_lacks=(cancelled_wave[0]["name"],),
        ),
    ]
    return scenarios


def _concluded_cancelled(scenario: _LookupScenario) -> _LookupScenario:
    """`scenario`, a failed run's, with each failed run concluded cancelled
    instead and nothing else changed: the same attempts, attestations, reader
    and changes. The warning of a selected run then also says how the run
    concluded and that its gate attested it; no row of these attestations is
    cancelled."""
    return replace(
        scenario,
        label=f"{scenario.label}, when GitHub concluded that run cancelled",
        timeline=tuple(
            tuple({**run, "conclusion": "cancelled"} if run["conclusion"] == "failure" else run for run in runs)
            for runs in scenario.timeline
        ),
        warning_says=(
            (
                *scenario.warning_says,
                "concluded cancelled",
                "Its gate ran and attested it; the attestation records no cancelled row",
            )
            if scenario.selects
            else ()
        ),
        same_as=scenario.label,
    )


def _run_github_script(step: Step, scenarios: list[dict]) -> list[dict]:
    """Run an actions/github-script step's script once per scenario (its
    `cargo`, `timeline` and `filtered`) in one node process, each in a
    scratch checkout. One result per scenario: the outputs the script set,
    its failure, its warnings, its information lines, an error it threw, and
    whether it kept polling."""
    node = shutil.which("node")
    if node is None:
        raise ContractError(f"step `{step.name}` is a github-script step, and node is not on PATH to run it")
    script = step.raw_with("script")
    if not script.strip():
        raise ContractError(f"step `{step.name}` has no `with.script` block to run")
    context = EventContext(
        label=TAG_PUSH.label,
        event_name="push",
        step_outputs={"release_ref.sha": LOOKUP_RELEASE_SHA, "release_ref.tree": "2" * 40},
    )
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    with tempfile.TemporaryDirectory(prefix="release-ci-lookup-") as scratch:
        root = Path(scratch)
        Path(root, "script.js").write_text(script, encoding="utf-8")
        Path(root, "harness.cjs").write_text(_GITHUB_SCRIPT_HARNESS, encoding="utf-8")
        plan = []
        for index, scenario in enumerate(scenarios):
            checkout = Path(root, f"checkout-{index}")
            checkout.mkdir()
            Path(checkout, "Cargo.toml").write_text(scenario["cargo"], encoding="utf-8")
            if scenario.get("reader", True):
                Path(checkout, "scripts").mkdir()
                shutil.copy(REPO_ROOT / PRODUCT_EVIDENCE_READER, Path(checkout, PRODUCT_EVIDENCE_READER))
            runner_temp = Path(checkout, "runner-temp")
            parent = Path(runner_temp, PARENT_EVIDENCE_DIR)
            parent.mkdir(parents=True)
            judge = Path(parent, Path(PRODUCT_EVIDENCE_READER).name)
            if scenario.get("parent_reader", "real") == "real":
                shutil.copy(REPO_ROOT / PRODUCT_EVIDENCE_READER, judge)
            elif scenario.get("parent_reader") == "refusing":
                shutil.copy(REPO_ROOT / PRODUCT_EVIDENCE_READER, Path(parent, "ci-product-evidence-real.mjs"))
                judge.write_text(
                    'export * from "./ci-product-evidence-real.mjs";\n'
                    "export function acceptance() {\n"
                    '  return { accepted: false, reasons: ["this copy refuses every run"] };\n'
                    "}\n",
                    encoding="utf-8",
                )
            if scenario.get("changed", ()) is not None:
                # As the parent-reader step lists them: `git diff
                # --name-status --no-renames`, a status and a path a line (a
                # bare path here is a modified one).
                Path(parent, PARENT_EVIDENCE_CHANGES).write_text(
                    "".join(f"{path}\n" if "\t" in path else f"M\t{path}\n" for path in scenario.get("changed", ())),
                    encoding="utf-8",
                )
            artifacts = []
            for number, (run_id, attempt, record) in enumerate(scenario.get("attestations", ()), start=1):
                archive = io.BytesIO()
                with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
                    bundle.writestr("attestation.json", json.dumps(record))
                artifacts.append(
                    {
                        "id": 1000 * index + number,
                        "run_id": run_id,
                        "name": f"meerkat-ci-attestation-{LOOKUP_RELEASE_SHA}-{attempt}",
                        "expired": False,
                        "zip": base64.b64encode(archive.getvalue()).decode("ascii"),
                    }
                )
            plan.append(
                {
                    "dir": str(checkout),
                    "runner_temp": str(runner_temp),
                    "filtered": scenario["filtered"],
                    "timeline": scenario["timeline"],
                    "artifacts": artifacts,
                }
            )
        Path(root, "scenarios.json").write_text(json.dumps(plan), encoding="utf-8")
        results = Path(root, "results.json")
        try:
            finished = subprocess.run(
                [node, str(root / "harness.cjs"), str(root / "script.js"), str(root / "scenarios.json"), str(results)],
                cwd=root,
                env={**_runner_env(context), **env},
                capture_output=True,
                text=True,
                check=False,
                timeout=300,
            )
        except subprocess.TimeoutExpired:
            raise ContractError(f"step `{step.name}`'s script did not finish its scenarios in 300 seconds") from None
        if finished.returncode != 0 or not results.exists():
            raise ContractError(
                f"cannot run step `{step.name}`'s script under node: "
                + " | ".join(line for line in (finished.stderr + finished.stdout).splitlines() if line.strip())
            )
        return json.loads(results.read_text(encoding="utf-8"))


def _check_ci_run_lookup(ci_block: list[str]) -> list[str]:
    """require_ci_green waits for CI of the release commit on a trusted push.

    Its `ci_run` step must select a successful push run of ci.yml at exactly
    the release commit on main or on release/<version>, the version read
    from the checked-out Cargo.toml, and fail on every other run: another
    version's release branch or a near miss of this one, another commit, a
    pull request, a dispatch or a failed run. A failed run counts only when
    its exact-tree attestation's product evidence shows every failure in rows
    Core does not depend on, judged by the release commit's first parent's
    copy of scripts/ci-product-evidence.mjs with the commit's changed paths
    (never the checkout's own copy, a release projection, a run without that
    evidence, a parent without the reader, or a commit that changes what
    decides the evidence or whose changes are unknown). A run that concluded
    cancelled is judged the same way: a row that reaches its time cap is
    cancelled and GitHub then concludes the run cancelled, although its gate
    ran and attested every job; an attempt cancelled before its gate left no
    attestation and never counts. Every scenario of a failed run is repeated
    with that run concluded cancelled: the lookup must answer both alike and
    give the reader's verdict on each attempt in the same words, and the
    warning of a selected run says which rows were cancelled.
    The step runs under node as actions/github-script v7 runs it, against a
    stub of the runs and artifacts APIs and a fake clock: once with the API
    applying its own filters, and once with an API that ignores them, where
    the script's own filter alone must bind.
    """
    steps = [step for step in job_steps(ci_block) if step.fields.get("id") == CI_RUN_STEP_ID]
    if len(steps) != 1:
        return [f"job `{CI_GREEN_JOB}` has {len(steps)} steps with `id: {CI_RUN_STEP_ID}`"]
    step = steps[0]
    violations: list[str] = []
    if not step_runs(step, TAG_PUSH):
        violations.append(f"step `{step.name}` does not run on {TAG_PUSH.label}")
    if not step.fields.get("uses", "").startswith(GITHUB_SCRIPT_ACTION):
        violations.append(f"step `{step.name}` is not an `{GITHUB_SCRIPT_ACTION}` step, the only kind this check runs")
        return violations
    cases = [(scenario, filtered) for scenario in _lookup_scenarios() for filtered in (True, False)]
    results = _run_github_script(
        step,
        [
            {
                "cargo": scenario.cargo,
                "timeline": scenario.timeline,
                "filtered": filtered,
                "attestations": scenario.attestations,
                "reader": scenario.reader,
                "parent_reader": scenario.parent_reader,
                "changed": scenario.changed,
            }
            for scenario, filtered in cases
        ],
    )
    if len(results) != len(cases):
        raise ContractError(f"step `{step.name}`'s script judged {len(results)} of {len(cases)} scenarios")
    for (scenario, filtered), result in zip(cases, results):
        where = f"{scenario.label}, {LOOKUP_MODES[filtered]}"
        if result["hung"]:
            violations.append(f"step `{step.name}` keeps polling on {where} and reaches no verdict")
            continue
        failure = result["failed"] if result["failed"] is not None else result["error"]
        if scenario.selects is None:
            if failure is None:
                violations.append(f"step `{step.name}` accepts {where}; {TRUSTED_ONLY}")
            continue
        if failure is not None:
            violations.append(f"step `{step.name}` refuses {where}: {(failure.splitlines() or [''])[0]}")
            continue
        selected = (result["outputs"].get("run_id"), result["outputs"].get("run_attempt"))
        if selected != scenario.selects:
            violations.append(
                f"step `{step.name}` selects run {selected[0]} attempt {selected[1]} on {where}; "
                f"expected run {scenario.selects[0]} attempt {scenario.selects[1]}"
            )
        if scenario.warns and not result["warnings"]:
            violations.append(
                f"step `{step.name}` gives no warning on {where}, where re-running the cancelled run recovers"
            )
        for words in scenario.warning_says:
            if not any(words in warning for warning in result["warnings"]):
                violations.append(
                    f"step `{step.name}` gives no warning that says `{words}` on {where}: {result['warnings']}"
                )
        for words in scenario.warning_lacks:
            if any(words in warning for warning in result["warnings"]):
                violations.append(
                    f"step `{step.name}` gives a warning that says `{words}` on {where}: {result['warnings']}"
                )
    # One path: a run that concluded cancelled gets the answer of the same
    # run concluded failure, and the reader's verdict on each attempt in the
    # same words.
    judged = {
        (scenario.label, filtered): (
            result["hung"],
            (result["failed"] if result["failed"] is not None else result["error"]) is None,
            (result["outputs"].get("run_id"), result["outputs"].get("run_attempt")),
            [line for line in result["infos"] if LOOKUP_VERDICT in line],
        )
        for (scenario, filtered), result in zip(cases, results)
    }
    for scenario, filtered in cases:
        if scenario.same_as is None:
            continue
        cancelled, failed = judged[(scenario.label, filtered)], judged[(scenario.same_as, filtered)]
        if cancelled != failed:
            violations.append(
                f"step `{step.name}` judges {scenario.label}, {LOOKUP_MODES[filtered]}, differently from the "
                f"failed run: {cancelled[1:]} against {failed[1:]}"
            )
    return violations


# The require_ci_green step that writes the judge of a failed CI run, and the
# copies of the evidence reader its scratch history holds, by commit.
PARENT_READER_STEP = "Read the CI evidence reader of the release commit's parent"
PARENT_READER_COPIES = {
    "first parent's": "// the release commit's first parent's reader\n",
    "release commit's own": "// the release commit's own reader\n",
    "second parent's": "// the release commit's second parent's reader\n",
}
_SCRATCH_GIT_ENV = {
    "GIT_AUTHOR_NAME": "parent-reader",
    "GIT_AUTHOR_EMAIL": "parent-reader@example.invalid",
    "GIT_COMMITTER_NAME": "parent-reader",
    "GIT_COMMITTER_EMAIL": "parent-reader@example.invalid",
    "GIT_CONFIG_NOSYSTEM": "1",
}


def _parent_reader_history(root: Path) -> dict[str, str]:
    """A scratch history for the parent-reader step, as the job's checkout
    has it; returns each commit by name. `base` has no reader and
    `no-reader` is its child; `parent` adds the reader to `base`; `linear`
    is a child of `parent` that edits the reader, the planner and a Core
    file; `rename`, another child, renames ci/products.json; `side`, another
    child, edits the reader and the planner, and `merge` merges it into
    `parent` (first parent `parent`)."""
    env = {"PATH": os.environ.get("PATH", ""), "HOME": str(root), **_SCRATCH_GIT_ENV}
    commits: dict[str, str] = {}

    def git(*args: str) -> str:
        return subprocess.run(
            ["git", "-c", "commit.gpgsign=false", *args], cwd=root, env=env, check=True, capture_output=True, text=True
        ).stdout.strip()

    def commit(name: str, files: dict[str, str], removed: tuple[str, ...] = ()) -> None:
        for path in removed:
            Path(root, path).unlink()
        for path, text in files.items():
            Path(root, path).parent.mkdir(parents=True, exist_ok=True)
            Path(root, path).write_text(text, encoding="utf-8")
        git("add", "-A")
        git("commit", "-q", "-m", name)
        commits[name] = git("rev-parse", "HEAD")

    git("init", "-q", "-b", "main")
    commit(
        "base",
        {"crates/core/src/lib.rs": "pub fn f() {}\n", "ci/products.json": "{}\n", "scripts/ci-cargo-lanes.mjs": "// 1\n"},
    )
    commit("no-reader", {"crates/core/src/lib.rs": "pub fn g() {}\n"})
    git("checkout", "-q", "--detach", commits["base"])
    commit("parent", {PRODUCT_EVIDENCE_READER: PARENT_READER_COPIES["first parent's"]})
    commit(
        "linear",
        {
            PRODUCT_EVIDENCE_READER: PARENT_READER_COPIES["release commit's own"],
            "scripts/ci-cargo-lanes.mjs": "// 2\n",
            "crates/core/src/lib.rs": "pub fn h() {}\n",
        },
    )
    git("checkout", "-q", "--detach", commits["parent"])
    commit("rename", {"ci/products-moved.json": "{}\n"}, removed=("ci/products.json",))
    git("checkout", "-q", "--detach", commits["parent"])
    commit(
        "side",
        {PRODUCT_EVIDENCE_READER: PARENT_READER_COPIES["second parent's"], "scripts/ci-cargo-lanes.mjs": "// 3\n"},
    )
    git("checkout", "-q", "--detach", commits["parent"])
    git("merge", "-q", "--no-ff", "-m", "merge", commits["side"])
    commits["merge"] = git("rev-parse", "HEAD")
    return commits


def _run_parent_reader_step(
    step: Step, checkout: Path, release_sha: str, runner_temp: Path
) -> tuple[int, str, str | None, list[str] | None]:
    """Run the parent-reader step in `checkout` for the release commit
    `release_sha`. Returns its exit, its log, the judge it wrote (None:
    none) and the paths of the changes it listed (None: no list)."""
    context = replace(TAG_PUSH, step_outputs={"release_ref.sha": release_sha})
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    runner_temp.mkdir()
    result = subprocess.run(
        ["bash", "-c", render_strict(step.raw_run, context)],
        cwd=checkout,
        env={
            **_runner_env(context),
            **_SCRATCH_GIT_ENV,
            "HOME": str(checkout),
            "RUNNER_TEMP": str(runner_temp),
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )
    parent = Path(runner_temp, PARENT_EVIDENCE_DIR)
    judge = Path(parent, Path(PRODUCT_EVIDENCE_READER).name)
    changes = Path(parent, PARENT_EVIDENCE_CHANGES)
    listed = None
    if changes.exists():
        # One path a line, or a status and a tab before it.
        listed = [line.split("\t")[-1] for line in changes.read_text(encoding="utf-8").splitlines() if line.strip()]
    return (
        result.returncode,
        result.stdout + result.stderr,
        judge.read_text(encoding="utf-8") if judge.exists() else None,
        listed,
    )


def _check_parent_reader_step(ci_block: list[str]) -> list[str]:
    """require_ci_green writes the judge of a failed CI run.

    Its parent-reader step, run in a scratch history, must write the release
    commit's FIRST PARENT's copy of scripts/ci-product-evidence.mjs (never
    the commit's own copy, which it could edit, nor a merge's second
    parent's) and list every path the commit changes against that parent,
    a renamed path under both its names, the inputs that decide the evidence
    included, so the copy can refuse a commit that changes them; for a
    commit whose parent has no reader it writes no judge, which leaves only
    a green run counting.
    """
    steps = [step for step in job_steps(ci_block) if step.name == PARENT_READER_STEP]
    if len(steps) != 1:
        return [f"job `{CI_GREEN_JOB}` has {len(steps)} steps named `{PARENT_READER_STEP}`"]
    step = steps[0]
    violations: list[str] = []
    if not step_runs(step, TAG_PUSH):
        violations.append(f"step `{step.name}` does not run on {TAG_PUSH.label}")
    copies = {text: name for name, text in PARENT_READER_COPIES.items()}
    cases = (
        (
            "a release commit that edits the reader, the planner and a Core file",
            "linear",
            "first parent's",
            {PRODUCT_EVIDENCE_READER, "scripts/ci-cargo-lanes.mjs", "crates/core/src/lib.rs"},
        ),
        (
            "a merge commit whose second parent edits the reader and the planner",
            "merge",
            "first parent's",
            {PRODUCT_EVIDENCE_READER, "scripts/ci-cargo-lanes.mjs"},
        ),
        # A rename lists both names: the reader refuses a commit that
        # renames an input away as well as one that renames a file into it.
        ("a release commit that renames ci/products.json", "rename", "first parent's", {"ci/products.json", "ci/products-moved.json"}),
        ("a release commit whose first parent has no reader", "no-reader", None, None),
    )
    with tempfile.TemporaryDirectory(prefix="release-parent-reader-") as scratch:
        checkout = Path(scratch, "checkout")
        checkout.mkdir()
        try:
            commits = _parent_reader_history(checkout)
        except subprocess.CalledProcessError as error:
            raise ContractError(f"cannot build the parent-reader history: {error.stderr}") from None
        for label, name, judge, changed in cases:
            status, log, written, listed = _run_parent_reader_step(
                step, checkout, commits[name], Path(scratch, f"runner-temp-{name}")
            )
            if status != 0:
                violations.append(
                    f"step `{step.name}` fails on {label}: "
                    + " | ".join(line for line in log.splitlines() if line.strip())[:300]
                )
                continue
            wrote = "no judge" if written is None else f"the {copies.get(written, 'unknown')} copy"
            expected = "no judge" if judge is None else f"the {judge} copy"
            if wrote != expected:
                violations.append(f"step `{step.name}` writes {wrote} of the reader for {label}; expected {expected}")
            if changed is not None and (listed is None or not changed <= set(listed)):
                violations.append(
                    f"step `{step.name}` lists {sorted(listed or [])} as the changes of {label}; "
                    f"they must include {sorted(changed)}"
                )
    return violations


def _run_evidence_step(
    step: Step, evidence: dict, run: dict, newer: tuple[dict, dict] | None = None
) -> tuple[int, str]:
    """Run the semver gate's evidence step on one readiness artifact.

    The release tree is a scratch checkout of BINDING_VERSION. A stub `gh`
    answers the step's API reads as GitHub would: the unexpired artifact
    named after that tree, its zip (an attestation.json that `evidence`
    overrides, and the report it hashes) and the run that uploaded it, which
    `run` overrides; the artifact listing names that run and its branch.
    `newer`, an (evidence, run) pair, adds a second artifact of the same name
    uploaded later, as a push of the same tree to another branch uploads it.
    `python3` is this interpreter, which has tomllib. Returns the step's exit
    and log.
    """
    env = {key: render_strict(value, TAG_PUSH) for key, value in step.env.items()}
    script = render_strict(step.raw_run, TAG_PUSH)
    with tempfile.TemporaryDirectory(prefix="release-semver-evidence-") as scratch:
        checkout = Path(scratch, "checkout")
        checkout.mkdir()
        git_env = {
            "HOME": scratch,
            "GIT_AUTHOR_NAME": "evidence",
            "GIT_AUTHOR_EMAIL": "evidence@example.invalid",
            "GIT_COMMITTER_NAME": "evidence",
            "GIT_COMMITTER_EMAIL": "evidence@example.invalid",
        }

        def git(*args: str) -> str:
            return subprocess.run(
                ["git", "-c", "commit.gpgsign=false", *args],
                cwd=checkout,
                env={"PATH": os.environ.get("PATH", ""), **git_env},
                check=True,
                capture_output=True,
                text=True,
            ).stdout.strip()

        Path(checkout, "Cargo.toml").write_text(
            f'[workspace.package]\nversion = "{BINDING_VERSION}"\n', encoding="utf-8"
        )
        git("init", "-q", "-b", "release")
        git("add", "Cargo.toml")
        git("commit", "-q", "-m", "release")
        tree = git("rev-parse", "HEAD^{tree}")
        commit = git("rev-parse", "HEAD")

        api = Path(scratch, "api")
        api.mkdir()
        report = b"semver report\n"
        uploads = [("2026-01-01T00:00:00Z", evidence, run)]
        if newer is not None:
            uploads.append(("2026-01-02T00:00:00Z", *newer))
        artifacts: list[dict] = []
        routes: list[str] = []
        for index, (created_at, attested, producing) in enumerate(uploads):
            artifact_id, run_id = 7 + index, 21 + index
            document = {
                "schema_version": 1,
                "repository": "example/meerkat",
                "tree_sha": tree,
                "commit_sha": commit,
                "version": BINDING_VERSION,
                "workflow": "Release semver readiness",
                "workflow_run_id": str(run_id),
                "workflow_run_attempt": "1",
                "event": "push",
                "ref": "refs/heads/main",
                "result": "success",
                "report_sha256": hashlib.sha256(report).hexdigest(),
                **attested,
            }
            with zipfile.ZipFile(api / f"evidence-{artifact_id}.zip", "w") as archive:
                archive.writestr("attestation.json", json.dumps(document))
                archive.writestr("report.txt", report)
            producer = {
                "id": run_id,
                "name": "Release semver readiness",
                "event": "push",
                "head_branch": "main",
                "conclusion": "success",
                **producing,
            }
            Path(api, f"run-{run_id}.json").write_text(json.dumps(producer), encoding="utf-8")
            # Newest first, as GitHub lists them.
            artifacts.insert(
                0,
                {
                    "id": artifact_id,
                    "name": f"{EVIDENCE_ARTIFACT_PREFIX}{tree}",
                    "expired": False,
                    "created_at": created_at,
                    "workflow_run": {"id": run_id, "head_branch": producer["head_branch"]},
                },
            )
            routes.append(
                f'  "api "*"/actions/artifacts/{artifact_id}/zip") cat "$api/evidence-{artifact_id}.zip" ;;\n'
                f'  "api "*"/actions/runs/{run_id}") cat "$api/run-{run_id}.json" ;;\n'
            )
        listing = {"total_count": len(artifacts), "artifacts": artifacts}
        Path(api, "artifacts.json").write_text(json.dumps(listing), encoding="utf-8")

        tools = Path(scratch, "bin")
        tools.mkdir()
        gh = tools / "gh"
        gh.write_text(
            "#!/usr/bin/env bash\n"
            f"api={shlex.quote(str(api))}\n"
            'case "$1 $2" in\n'
            f'  "api "*"/actions/artifacts?name={EVIDENCE_ARTIFACT_PREFIX}{tree}"*) cat "$api/artifacts.json" ;;\n'
            + "".join(routes)
            + '  *) echo "unexpected gh call: $*" >&2; exit 2 ;;\n'
            "esac\n",
            encoding="utf-8",
        )
        gh.chmod(0o755)
        python = tools / "python3"
        python.write_text(f'#!/usr/bin/env bash\nexec {shlex.quote(sys.executable)} "$@"\n', encoding="utf-8")
        python.chmod(0o755)
        runner_temp = Path(scratch, "runner-temp")
        runner_temp.mkdir()
        result = subprocess.run(
            ["bash", "-c", script],
            cwd=checkout,
            env={
                **_runner_env(TAG_PUSH),
                **git_env,
                "PATH": f"{tools}{os.pathsep}{os.environ.get('PATH', '')}",
                "RUNNER_TEMP": str(runner_temp),
                **env,
            },
            capture_output=True,
            text=True,
            check=False,
        )
        return result.returncode, result.stdout + result.stderr


def _check_evidence_refs(step: Step) -> list[str]:
    """The readiness evidence the semver gate accepts names a trusted push.

    Its attestation's ref and its run's branch must each be main or the
    release branch of the tag's version (a maintenance release); evidence
    from another branch, a pull request or a dispatch never qualifies. Every
    such push names its evidence after the tree, so newer evidence of the
    same tree from another branch must not hide the trusted push's.
    """
    violations: list[str] = []
    for label, ref in TRUSTED_PUSHES:
        status, log = _run_evidence_step(step, {"ref": ref}, {"head_branch": github_ref_name(ref)})
        if status != 0:
            violations.append(
                f"step `{step.name}` refuses the readiness evidence of {label}: "
                + " | ".join(line for line in log.splitlines() if line.strip())
            )
        status, log = _run_evidence_step(
            step,
            {"ref": ref},
            {"head_branch": github_ref_name(ref)},
            newer=({"ref": "refs/heads/release/9.9.9"}, {"head_branch": "release/9.9.9"}),
        )
        if status != 0:
            violations.append(
                f"step `{step.name}` refuses the readiness evidence of {label} once a push of the same "
                "tree to release/9.9.9 (another version's release branch) uploaded newer evidence: "
                + " | ".join(line for line in log.splitlines() if line.strip())
            )
    refused = [
        *(
            (label, {"ref": ref}, {"head_branch": github_ref_name(ref)})
            for label, ref in UNTRUSTED_PUSHES
        ),
        (
            "a main-push attestation whose run ran on release/9.9.9",
            {"ref": "refs/heads/main"},
            {"head_branch": "release/9.9.9"},
        ),
        (
            "a release/9.9.9 attestation whose run ran on main",
            {"ref": "refs/heads/release/9.9.9"},
            {"head_branch": "main"},
        ),
        (
            "a pull request into a release branch",
            {"event": "pull_request", "ref": "refs/pull/1/merge"},
            {"event": "pull_request", "head_branch": f"release/{BINDING_VERSION}"},
        ),
        (
            f"a dispatch on release/{BINDING_VERSION}",
            {"event": "workflow_dispatch", "ref": f"refs/heads/release/{BINDING_VERSION}"},
            {"event": "workflow_dispatch", "head_branch": f"release/{BINDING_VERSION}"},
        ),
    ]
    for label, evidence, run in refused:
        status, _ = _run_evidence_step(step, evidence, run)
        if status == 0:
            violations.append(f"step `{step.name}` accepts the readiness evidence of {label}; {TRUSTED_ONLY}")
    return violations


def check_tag_validation(text: str) -> list[str]:
    """A tag skips Cargo validation only on an attestation that covers it.

    `release_validate_cargo` repeats fmt-governance, the generated-contract
    ratchets (which main CI runs only when its plan selects them) and the SDK
    suites. require_ci_green verifies the exact-tree attestation and exposes
    whether it proves all of those ran (`ci_covers_release_validation`); only
    then, while the self-hosted graph is off, is the job skipped and does the
    gate pass on the attestation. Otherwise, a legacy attestation included,
    the tag validates with Cargo, and manual dispatches keep their lane. The
    attestation itself must come from a push to main or to the release
    branch of the tag's version (a maintenance release), never from another
    branch, a pull request or a dispatch, and so must the CI run
    require_ci_green waits for: a successful push run of ci.yml at exactly
    the release commit.
    """
    violations: list[str] = []

    # 1. The attestation step computes the coverage from the attestation it
    #    verified, and require_ci_green exposes it.
    ci_block = job_block(text, CI_GREEN_JOB)
    outputs = parse_mapping(ci_block, 4).get("outputs", "")
    wiring = re.search(
        rf"\b{COVERS_OUTPUT}:\s*\$\{{\{{\s*steps\.([A-Za-z0-9_-]+)\.outputs\.([A-Za-z0-9_-]+)\s*\}}\}}",
        outputs,
    )
    if wiring is None:
        return [f"job `{CI_GREEN_JOB}` does not expose `{COVERS_OUTPUT}` from a step output"]
    step_id, output = wiring.groups()
    producers = [step for step in job_steps(ci_block) if step.fields.get("id") == step_id]
    if len(producers) != 1:
        return [f"job `{CI_GREEN_JOB}` has {len(producers)} steps with `id: {step_id}`"]
    producer = producers[0]
    if not step_runs(producer, TAG_PUSH):
        violations.append(f"step `{producer.name}` does not run on {TAG_PUSH.label}")
    cases = (
        ("every lane ran", _attestation(), "true"),
        ("the generated-contract ratchets did not run", _attestation(plan__generated_contract=False), "false"),
        ("the plan does not record the ratchets", _attestation(plan__generated_contract=None), "false"),
        ("the SDK suites were skipped", _attestation(component_results__sdk_host="skipped"), "false"),
        (
            "a release-projection plan reused a verified parent run for the SDK lanes",
            _attestation(
                plan__mode="release-projection",
                component_results__sdk_host="skipped",
                reused_test_evidence=_reused_evidence(),
            ),
            "true",
        ),
        (
            "a release-projection plan names no reused run",
            _attestation(plan__mode="release-projection", component_results__sdk_host="skipped"),
            "false",
        ),
        (
            "a release-projection plan whose evidence comes from another classifier",
            _attestation(
                plan__mode="release-projection",
                component_results__sdk_host="skipped",
                reused_test_evidence=_reused_evidence(classifier="something-else"),
            ),
            "false",
        ),
        (
            "a release-projection plan whose evidence names no run attempt",
            _attestation(
                plan__mode="release-projection",
                component_results__sdk_host="skipped",
                reused_test_evidence=_reused_evidence(workflow_run_attempt=""),
            ),
            "false",
        ),
    )
    for label, attestation, expected in cases:
        status, written = _coverage_of(producer, attestation)
        if status != 0:
            violations.append(f"step `{producer.name}` rejects a valid attestation where {label}")
            continue
        if written.get(output) != expected:
            violations.append(
                f"step `{producer.name}` writes {output}={written.get(output, '<nothing>')} where {label}; "
                f"expected {expected}"
            )
    status, written = _coverage_of(producer, _attestation(component_results__ratchets="failure"))
    if status == 0 and written.get(output) == "true":
        violations.append(f"step `{producer.name}` reports coverage for an attestation it should refuse")

    # 1b. The attestation itself comes from a push to main or to the release
    #     branch of the tag's version, and from nothing else.
    violations.extend(_check_attestation_refs(ci_block))

    # 1c. So does the CI run it is read from: the lookup that waits for a
    #     successful push run of ci.yml at exactly the release commit.
    violations.extend(_check_ci_run_lookup(ci_block))

    # 1d. A failed run is judged by the release commit's first parent's
    #     reader, told what the commit changed: the step that writes both.
    violations.extend(_check_parent_reader_step(ci_block))

    # 2. The Cargo validation job is skipped exactly where the attestation
    #    stands in for it.
    cargo_if = parse_mapping(job_block(text, CARGO_VALIDATION_JOB), 4).get("if")
    graph_on = {GCP_GRAPH_VARIABLE: "true"}
    manual = EventContext(
        label="a package dispatch on the GitHub-hosted backend",
        event_name="workflow_dispatch",
        inputs={
            "release_tag": "v0.0.0",
            "publish_release_packages": "true",
            "release_backend": "github-hosted",
        },
        job_outputs={f"{CI_GREEN_JOB}.{ATTESTATION_SCHEMA_OUTPUT}": "", f"{CI_GREEN_JOB}.{COVERS_OUTPUT}": ""},
    )
    routes = (
        (_attested_tag("true"), False),
        (_attested_tag("false", label="a tag push whose schema-4 attestation does not cover the Cargo lanes"), True),
        (_attested_tag("false", "1", label="a tag push with a verified legacy (schema 1) attestation"), True),
        (_attested_tag("true", label="a tag push while the self-hosted graph is enabled", variables=graph_on), False),
        (manual, True),
    )
    for context, must_run in routes:
        runs = cargo_if is None or truthy(evaluate(cargo_if, context))
        if runs and not must_run:
            violations.append(
                f"job `{CARGO_VALIDATION_JOB}` runs on {context.label}; the exact-tree CI "
                "attestation already covers it"
            )
        if must_run and not runs:
            violations.append(f"job `{CARGO_VALIDATION_JOB}` is skipped on {context.label}")

    # 3. The gate accepts the attestation route and nothing weaker.
    gate_steps = [step for step in job_steps(job_block(text, VALIDATION_GATE_JOB)) if step.run]
    if len(gate_steps) != 1:
        violations.append(
            f"job `{VALIDATION_GATE_JOB}` has {len(gate_steps)} run steps; expected one gate script"
        )
        return violations
    gate = gate_steps[0]
    skipped = {
        CARGO_VALIDATION_JOB: "skipped",
        "release_validate_buildbuddy": "skipped",
        "release_validate_buildbuddy_full": "skipped",
    }
    ran = {**skipped, CARGO_VALIDATION_JOB: "success"}
    gate_cases = (
        (_attested_tag("true", job_results=skipped), True),
        (_attested_tag("true", label="a covering attestation with Cargo validation run", job_results=ran), False),
        (_attested_tag("false", label="a non-covering attestation with Cargo validation run", job_results=ran), True),
        (
            _attested_tag(
                "false",
                label="a tag push whose attestation does not cover the Cargo lanes and Cargo validation skipped",
                job_results=skipped,
            ),
            False,
        ),
        (
            _attested_tag(
                "false", "1",
                label="a tag push with a verified legacy (schema 1) attestation and Cargo validation skipped",
                job_results=skipped,
            ),
            False,
        ),
        (
            _attested_tag(
                "true",
                label="a tag push whose exact-main CI did not succeed",
                job_results={**skipped, CI_GREEN_JOB: "failure"},
            ),
            False,
        ),
    )
    for context, must_accept in gate_cases:
        status, output_text = _run_gate_script(gate, context)
        if must_accept and status != 0:
            violations.append(
                f"step `{gate.name}` refuses {context.label}: "
                + " | ".join(line for line in output_text.splitlines() if line.strip())
            )
        if not must_accept and status == 0:
            violations.append(f"step `{gate.name}` accepts {context.label}")
    return violations


PREBUILD_INPUT = "prebuild_release_artifacts"
PREBUILD_LOOKUP_JOB = "release_prebuild"
PREBUILD_GATE_JOB = "release_prebuild_gate"
PREBUILD_LOOKUP_SCRIPT = "scripts/release-find-prebuild"
# Decides whether the prebuild of an earlier commit serves a tag commit; its
# non-input rules are the ones check_prebuild_non_inputs applies.
PREBUILD_EQUIVALENCE = "scripts/release-prebuild-equivalent"
PRODUCTS_FILE = "ci/products.json"
# Judges a failed CI run's product evidence; require_ci_green's lookup reads
# it from the release checkout.
PRODUCT_EVIDENCE_READER = "scripts/ci-product-evidence.mjs"
# Where a release job writes the release commit's first parent's copy of that
# reader, which judges a failed CI run, and the commit's changed paths
# against that parent (under RUNNER_TEMP).
PARENT_EVIDENCE_DIR = "ci-evidence-parent"
PARENT_EVIDENCE_CHANGES = "changed-paths.txt"
PREBUILD_BACKEND_REFUSAL = "A release prebuild builds with the backend its tag run selects"
PROVENANCE_VERIFIER = "scripts/verify-release-asset-provenance"
BINARY_BUILD_JOBS = (
    "build_binaries",
    "build_binaries_buildbuddy",
    "build_binaries_windows_cross",
    "build_binaries_macos_x86_cross",
    "build_binaries_buildbuddy_macos_x86",
)
CRITICAL_PUBLISH_JOB = "publish_critical_release_assets"
WEB_SDK_BUILD_JOB = "build_web_sdk_package"
WEB_SDK_PUBLISH_JOB = "publish_web_sdk"
ASSET_PUBLISH_JOB = "publish_github_release"
# A job whose block contains one of these writes to a public surface.
PUBLISHING_MARKERS = (
    "softprops/action-gh-release",
    "gh release upload",
    "update-homebrew",
    "release-publish-rust-crates.sh",
    "twine upload",
    "npm publish",
    "release-publish-web-sdk-package.sh",
)
PREBUILD_RUN = "424242"
PREBUILD_ATTEMPT = "2"


def _job_names(text: str) -> list[str]:
    lines = text.splitlines()
    try:
        start = lines.index("jobs:")
    except ValueError as error:
        raise ContractError("the workflow has no top-level `jobs:`") from error
    return [
        match.group(1)
        for line in lines[start + 1 :]
        if (match := JOB_HEADER.match(line))
    ]


def _job_runs(text: str, job: str, context: EventContext) -> bool:
    condition = parse_mapping(job_block(text, job), 4).get("if")
    return condition is None or truthy(evaluate(condition, context))


def _running_steps(text: str, job: str, context: EventContext) -> list[tuple[int, Step]]:
    return [
        (index, step)
        for index, step in enumerate(job_steps(job_block(text, job)))
        if step_runs(step, context)
    ]


def _checkout_ref(text: str, job: str, context: EventContext) -> str | None:
    for step in job_steps(job_block(text, job)):
        if CHECKOUT_ACTION in step.fields.get("uses", "") and "ref" in step.nested("with"):
            return render_strict(step.nested("with")["ref"], context)
    return None


def _verifier_invocations(step: Step, context: EventContext) -> list[list[str]]:
    """Run the step with a stub verifier and return the argv of each call."""
    env = {key: render_strict(value, context) for key, value in step.env.items()}
    script = render_strict(step.run, context)
    with tempfile.TemporaryDirectory(prefix="release-prebuild-") as scratch:
        record = Path(scratch, "calls")
        stub = Path(scratch, PROVENANCE_VERIFIER)
        stub.parent.mkdir(parents=True)
        stub.write_text(
            "#!/usr/bin/env bash\n"
            f"printf '%s\\x1f' \"$@\" >> '{record}'\n"
            f"printf '\\n' >> '{record}'\n",
            encoding="utf-8",
        )
        stub.chmod(0o755)
        subprocess.run(
            ["bash", "-c", script],
            cwd=scratch,
            env={**_runner_env(context), **env},
            capture_output=True,
            text=True,
            check=False,
        )
        if not record.exists():
            return []
        return [
            [arg for arg in line.split("\x1f") if arg]
            for line in record.read_text(encoding="utf-8").splitlines()
        ]


def check_prebuild(text: str) -> list[str]:
    """A pre-tag prebuild publishes nothing; a tag reuses it only verified.

    A `prebuild_release_artifacts` dispatch on main builds every release
    binary and the Web SDK package of the exact dispatched commit, runs no
    release validation or semver measurement, and publishes nothing. A tag
    push looks up the prebuild of its own commit, or of an ancestor whose
    prebuild serves it (`release_prebuild`, with the history and
    `scripts/release-prebuild-equivalent` in its checkout); when one is found
    it builds nothing, publishes that run's archives only after
    `verify-release-asset-provenance --source-run` (the assets_run_id trust
    path) and the Web SDK package only after binding it to the prebuild's
    commit and verifying its attestation; when none is found it builds as
    before.
    """
    violations: list[str] = []
    names = _job_names(text)
    for job in (PREBUILD_LOOKUP_JOB, PREBUILD_GATE_JOB, *BINARY_BUILD_JOBS, WEB_SDK_BUILD_JOB):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]

    prebuild_outputs = {
        f"{PREBUILD_LOOKUP_JOB}.run_id": "",
        f"{PREBUILD_LOOKUP_JOB}.run_attempt": "",
        f"{CI_GREEN_JOB}.{ATTESTATION_SCHEMA_OUTPUT}": "",
        f"{CI_GREEN_JOB}.{COVERS_OUTPUT}": "",
        f"{CI_GREEN_JOB}.prebuild_tag": "v0.0.0",
    }
    prebuild = EventContext(
        label="a prebuild dispatch on main",
        event_name="workflow_dispatch",
        ref="refs/heads/main",
        sha="1" * 40,
        inputs={PREBUILD_INPUT: "true", "release_backend": "github-hosted"},
        job_outputs=prebuild_outputs,
    )

    # 1. A prebuild publishes nothing, whatever its upstream jobs report.
    for job in names:
        block = "\n".join(job_block(text, job))
        if any(marker in block for marker in PUBLISHING_MARKERS) and _job_runs(text, job, prebuild):
            violations.append(f"job `{job}` publishes on {prebuild.label}")

    # 2. It runs no release validation or semver measurement, does not wait
    #    for CI, and verifies its request.
    for job in ("release_validate_cargo", "release_validate_buildbuddy", "release_validate_gate", SEMVER_GATE_JOB):
        if job in names and _job_runs(text, job, prebuild):
            violations.append(f"job `{job}` runs on {prebuild.label}, which validates nothing")
    ci_steps = job_steps(job_block(text, CI_GREEN_JOB))
    for step in ci_steps:
        if step.fields.get("id") == "ci_run" and step_runs(step, prebuild):
            violations.append(f"step `{step.name}` waits for exact-main CI on {prebuild.label}")
    requests = [step for step in ci_steps if step.fields.get("id") == "prebuild_request"]
    if len(requests) != 1 or not step_runs(requests[0], prebuild) or "tag" not in requests[0].written_outputs():
        violations.append(
            f"job `{CI_GREEN_JOB}` must verify the request with one step `id: prebuild_request` "
            f"that runs on {prebuild.label} and writes its `tag`"
        )
    elif "refs/heads/main" not in requests[0].run:
        violations.append(f"step `{requests[0].name}` does not refuse a prebuild off refs/heads/main")

    # 3. It builds every artifact from exactly the dispatched commit.
    realistic = EventContext(
        **{
            **prebuild.__dict__,
            "job_results": {
                "release_validate_gate": "skipped",
                SEMVER_GATE_JOB: "skipped",
                PREBUILD_LOOKUP_JOB: "skipped",
            },
        }
    )
    for job in (
        "build_binaries",
        "build_binaries_windows_cross",
        "build_binaries_macos_x86_cross",
        WEB_SDK_BUILD_JOB,
        "build_binaries_critical_gate",
        "build_binaries_gate",
        PREBUILD_GATE_JOB,
    ):
        if not _job_runs(text, job, realistic):
            violations.append(f"job `{job}` is skipped on {prebuild.label}")
    for job in (*BINARY_BUILD_JOBS, WEB_SDK_BUILD_JOB):
        ref = _checkout_ref(text, job, prebuild)
        if ref != prebuild.sha:
            violations.append(
                f"job `{job}` checks out `{ref}` on {prebuild.label}, not the dispatched commit "
                "(github.sha): a moving main would be built instead"
            )

    # 4. The prebuild gate passes only on the critical binaries and the Web
    #    SDK package, and the lookup requires exactly that job.
    gate_steps = [step for step in job_steps(job_block(text, PREBUILD_GATE_JOB)) if step.run]
    gate_name = parse_mapping(job_block(text, PREBUILD_GATE_JOB), 4).get("name", "")
    if len(gate_steps) != 1:
        violations.append(f"job `{PREBUILD_GATE_JOB}` must have exactly one run step")
    else:
        for failed in ("build_binaries_critical_gate", WEB_SDK_BUILD_JOB):
            context = EventContext(**{**realistic.__dict__, "job_results": {failed: "failure"}})
            status, _ = _run_gate_script(gate_steps[0], context)
            if status == 0:
                violations.append(f"job `{PREBUILD_GATE_JOB}` passes although `{failed}` failed")
        status, output = _run_gate_script(gate_steps[0], realistic)
        if status != 0:
            violations.append(f"job `{PREBUILD_GATE_JOB}` refuses a complete prebuild: {output.strip()}")
    lookup_script = Path(__file__).resolve().with_name(Path(PREBUILD_LOOKUP_SCRIPT).name)
    try:
        lookup_text = lookup_script.read_text(encoding="utf-8")
    except OSError:
        lookup_text = ""
    if f'PREBUILD_GATE_JOB="{gate_name}"' not in lookup_text:
        violations.append(
            f"{PREBUILD_LOOKUP_SCRIPT} does not require the `{gate_name}` job that marks a complete prebuild"
        )

    # 5. A tag looks its own commit's prebuild up; dispatches never do.
    if not _job_runs(text, PREBUILD_LOOKUP_JOB, TAG_PUSH):
        violations.append(f"job `{PREBUILD_LOOKUP_JOB}` does not run on {TAG_PUSH.label}")
    for context in (PACKAGE_RECOVERY, prebuild):
        if _job_runs(text, PREBUILD_LOOKUP_JOB, context):
            violations.append(f"job `{PREBUILD_LOOKUP_JOB}` runs on {context.label}")
    if not any(PREBUILD_LOOKUP_SCRIPT in step.run for step in job_steps(job_block(text, PREBUILD_LOOKUP_JOB))):
        violations.append(f"job `{PREBUILD_LOOKUP_JOB}` does not run `{PREBUILD_LOOKUP_SCRIPT}`")

    # 6. A tag whose commit was prebuilt builds nothing and publishes the
    #    prebuild's artifacts only through the attested-archive verification.
    def tag_push(run_id: str) -> EventContext:
        return EventContext(
            label=f"a tag push {'with a prebuild found' if run_id else 'without a prebuild'}",
            event_name="push",
            step_outputs={"manifest.upload": "true"},
            job_outputs={
                f"{PREBUILD_LOOKUP_JOB}.run_id": run_id,
                f"{PREBUILD_LOOKUP_JOB}.run_attempt": PREBUILD_ATTEMPT if run_id else "",
                f"{CI_GREEN_JOB}.{ATTESTATION_SCHEMA_OUTPUT}": "4",
                f"{CI_GREEN_JOB}.{COVERS_OUTPUT}": "true",
                f"{CI_GREEN_JOB}.prebuild_tag": "",
            },
        )

    reused, fresh = tag_push(PREBUILD_RUN), tag_push("")

    # Reusing a prebuild never bypasses a gate: with exact-main CI, release
    # validation or the semver gate failed, nothing publishes.
    for failed in (CI_GREEN_JOB, VALIDATION_GATE_JOB, SEMVER_GATE_JOB):
        context = EventContext(
            **{**reused.__dict__, "label": f"{reused.label} and `{failed}` failed", "job_results": {failed: "failure"}}
        )
        for job in (CRITICAL_PUBLISH_JOB, ASSET_PUBLISH_JOB, WEB_SDK_PUBLISH_JOB, REGISTRY_JOB):
            if job in names and _job_runs(text, job, context):
                violations.append(f"job `{job}` publishes on {context.label}")
    for job in (*BINARY_BUILD_JOBS, WEB_SDK_BUILD_JOB):
        if _job_runs(text, job, reused):
            violations.append(f"job `{job}` builds on {reused.label}")
    for job in ("build_binaries_windows_cross", "build_binaries_macos_x86_cross", WEB_SDK_BUILD_JOB):
        if not _job_runs(text, job, fresh):
            violations.append(f"job `{job}` is skipped on {fresh.label}")

    for job in (CRITICAL_PUBLISH_JOB, ASSET_PUBLISH_JOB, WEB_SDK_PUBLISH_JOB):
        if not _job_runs(text, job, reused):
            violations.append(f"job `{job}` does not run on {reused.label}")
            continue
        steps = _running_steps(text, job, reused)
        downloads = [
            step for _, step in steps if "actions/download-artifact" in step.fields.get("uses", "")
        ]
        if not downloads:
            violations.append(f"job `{job}` downloads nothing on {reused.label}")
        for step in downloads:
            run_id = render_strict(step.nested("with").get("run-id", ""), reused)
            if run_id != PREBUILD_RUN:
                violations.append(
                    f"step `{step.name}` downloads from run `{run_id or 'this run'}` on "
                    f"{reused.label}, not the prebuild run"
                )

    for job in (CRITICAL_PUBLISH_JOB, ASSET_PUBLISH_JOB):
        verify_steps = [
            step for _, step in _running_steps(text, job, reused) if PROVENANCE_VERIFIER in step.run
        ]
        if len(verify_steps) != 1:
            violations.append(
                f"job `{job}` must run `{PROVENANCE_VERIFIER}` in exactly one step on {reused.label}"
            )
            continue
        calls = _verifier_invocations(verify_steps[0], reused)
        if (
            len(calls) != 1
            or calls[0][:2] != ["--source-run", PREBUILD_RUN]
            or "--stamps" not in calls[0]
            or "--prebuild" not in calls[0]
            or "--source-attempt" not in calls[0]
            or calls[0][calls[0].index("--source-attempt") + 1] != PREBUILD_ATTEMPT
        ):
            violations.append(
                f"step `{verify_steps[0].name}` verifies {reused.label} with {calls}; expected "
                f"`{PROVENANCE_VERIFIER} --source-run {PREBUILD_RUN} --source-attempt {PREBUILD_ATTEMPT} "
                "--prebuild --stamps ...`, the assets_run_id trust path for the tag's own prebuild, "
                "pinned to the attempt the lookup examined"
            )
        else:
            # The critical archives are verified against the prebuild's
            # critical gate (its trailing lanes may still run); the complete
            # set against its full binary build gate, the default.
            args = calls[0]
            gate = args[args.index("--source-gate") + 1] if "--source-gate" in args else "Release binary build gate"
            wanted = (
                "Release critical binary build gate" if job == CRITICAL_PUBLISH_JOB else "Release binary build gate"
            )
            if gate != wanted:
                violations.append(
                    f"step `{verify_steps[0].name}` requires the prebuild's `{gate}` on {reused.label}; "
                    f"expected `{wanted}`"
                )
        fresh_calls = _verifier_invocations(verify_steps[0], fresh)
        if len(fresh_calls) != 1 or "--source-run" in fresh_calls[0]:
            violations.append(
                f"step `{verify_steps[0].name}` verifies {fresh.label} with {fresh_calls}; "
                "expected the exact-tag verification"
            )

    # The trailing publisher downloads the prebuild's archives only after
    # that run's full binary build gate passed (the trailing lanes may still
    # be running when the prebuild is selected).
    publisher_steps = _running_steps(text, ASSET_PUBLISH_JOB, reused)
    wait_index = next(
        (
            index
            for index, step in publisher_steps
            if "Release binary build gate" in step.run
            and "PREBUILD_RUN_ID" in step.run
            and "PREBUILD_RUN_ATTEMPT" in step.run
        ),
        None,
    )
    download_index = next(
        (
            index
            for index, step in publisher_steps
            if "actions/download-artifact" in step.fields.get("uses", "")
        ),
        None,
    )
    if wait_index is None or download_index is None or wait_index > download_index:
        violations.append(
            f"job `{ASSET_PUBLISH_JOB}` must wait for the prebuild run's `Release binary build gate` "
            f"before downloading its archives on {reused.label}"
        )

    web_steps = _running_steps(text, WEB_SDK_PUBLISH_JOB, reused)
    verify_index = next(
        (
            index
            for index, step in web_steps
            if "gh attestation verify" in step.run and "--source-ref refs/heads/main" in step.run
        ),
        None,
    )
    publish_index = next(
        (index for index, step in web_steps if "release-publish-web-sdk-package.sh" in step.run),
        None,
    )
    if verify_index is None or publish_index is None or verify_index > publish_index:
        violations.append(
            f"job `{WEB_SDK_PUBLISH_JOB}` must verify the prebuilt package's attestation "
            f"(`gh attestation verify ... --source-ref refs/heads/main`) before publishing on {reused.label}"
        )
    # The prebuilt package names the prebuild's commit, which is the tag's or
    # an ancestor whose prebuild serves it: the job binds the package to that
    # commit through the equivalence helper before verifying its attestation.
    bind_index = next((index for index, step in web_steps if PREBUILD_EQUIVALENCE in step.run), None)
    if bind_index is None or verify_index is None or bind_index > verify_index:
        violations.append(
            f"job `{WEB_SDK_PUBLISH_JOB}` must bind the prebuilt package to the prebuild's commit with "
            f"`{PREBUILD_EQUIVALENCE}` before verifying its attestation on {reused.label}"
        )
    # The lookup compares the prebuilds of earlier commits with the tag
    # commit: its checkout holds the history, the helper and the products.
    checkouts = [
        step
        for step in job_steps(job_block(text, PREBUILD_LOOKUP_JOB))
        if CHECKOUT_ACTION in step.fields.get("uses", "")
    ]
    sparse = checkouts[0].raw_with("sparse-checkout") if len(checkouts) == 1 else ""
    if (
        len(checkouts) != 1
        or checkouts[0].nested("with").get("fetch-depth") != "0"
        or not all(path in sparse.split() for path in (PREBUILD_LOOKUP_SCRIPT, PREBUILD_EQUIVALENCE, PRODUCTS_FILE))
    ):
        violations.append(
            f"job `{PREBUILD_LOOKUP_JOB}` must check out the whole history (fetch-depth: 0) with "
            f"`{PREBUILD_LOOKUP_SCRIPT}`, `{PREBUILD_EQUIVALENCE}` and `{PRODUCTS_FILE}`"
        )

    # 7. A prebuild builds with the backend its tag run selects: on the other
    #    one its critical lanes queue behind other runners and miss the tag's
    #    bounded wait. The request refuses the other backend, for the owner
    #    and for others, with MEERKAT_RELEASE_BUILDBUDDY true, 1, false and
    #    unset; the tag's choice is read from whether its GitHub-hosted
    #    critical lane runs.
    if len(requests) == 1:
        request = requests[0]
        for actor in ("lukacf", "release-bot"):
            for flag in ("true", "1", "false", ""):
                variables = {"MEERKAT_RELEASE_BUILDBUDDY": flag} if flag else {}
                tag_run = EventContext(**{**fresh.__dict__, "actor": actor, "variables": variables})
                selected = "github-hosted" if _job_runs(text, "build_binaries", tag_run) else "buildbuddy"
                for backend in ("github-hosted", "buildbuddy"):
                    context = EventContext(
                        **{
                            **prebuild.__dict__,
                            "label": (
                                f"a prebuild by {actor} with release_backend={backend} "
                                f"(MEERKAT_RELEASE_BUILDBUDDY {flag or 'unset'})"
                            ),
                            "actor": actor,
                            "variables": variables,
                            "inputs": {**prebuild.inputs, "release_backend": backend},
                        }
                    )
                    status, output = _run_gate_script(request, context)
                    refused = status != 0 and PREBUILD_BACKEND_REFUSAL in output
                    if refused != (backend != selected):
                        violations.append(
                            f"step `{request.name}` {'refuses' if refused else 'accepts'} {context.label}, "
                            f"whose tag run builds on {selected}"
                        )
    return violations


# The jobs that build or gate the artifacts a prebuild provides. Their text,
# the local actions and reusable workflows they use, and the repository
# scripts named there (transitively) are what a reused prebuild's commit and
# the tag commit must agree on.
PREBUILD_BUILD_JOBS = (
    *BINARY_BUILD_JOBS,
    "verify_windows_binaries",
    "verify_macos_x86_binaries",
    WEB_SDK_BUILD_JOB,
    "build_binaries_critical_gate",
    "build_binaries_gate",
    PREBUILD_GATE_JOB,
)
SCRIPT_REFERENCE = re.compile(r"(?<![A-Za-z0-9_.-])((?:scripts|tools)/[A-Za-z0-9_.+-]+(?:/[A-Za-z0-9_.+-]+)*)")
USES_REFERENCE = re.compile(r"\buses:\s*\S*?(\.github/(?:actions|workflows)/[A-Za-z0-9_.+-]+)")
# A JavaScript or Python module's relative imports (`from "./x.mjs"`,
# `import("./x.mjs")`, `require("./x")`), resolved against its directory.
RELATIVE_IMPORT = re.compile(r"""(?:\bfrom\s+|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)["'](\.{1,2}/[^"'\s]+)["']""")
# `npm run <script>` (or run-script) in a file that changes into a package's
# directory (`cd <dir>`, `cd "${root}/<dir>"`); `node <file>` in the scripts
# that package.json runs, resolved against that directory.
NPM_RUN = re.compile(r"\bnpm\s+run(?:-script)?\s+([A-Za-z0-9:_.-]+)")
CD_DIRECTORY = re.compile(r"""\bcd\s+["']?(?:\$\{?[A-Za-z_][A-Za-z0-9_]*\}?/)?([A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*)""")
NODE_SCRIPT = re.compile(r"\bnode\s+((?:\./)?[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.(?:mjs|cjs|js))\b")


def _code(text: str) -> str:
    """The text without its comment lines (`#` first in YAML, shell and Python)."""
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))


def _prebuild_equivalence():
    """scripts/release-prebuild-equivalent as a module: its non-input rules."""
    path = REPO_ROOT / PREBUILD_EQUIVALENCE
    if not path.is_file():
        raise ContractError(f"{PREBUILD_EQUIVALENCE} does not exist")
    loader = importlib.machinery.SourceFileLoader("release_prebuild_equivalent", str(path))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(module)
    return module


def _repository_file(path: Path) -> str | None:
    """`path` relative to REPO_ROOT when it is a file there (an action
    directory's action.yml for a directory), else None."""
    if path.is_dir():
        path = next((path / name for name in ("action.yml", "action.yaml") if (path / name).is_file()), path)
    try:
        resolved = path.resolve()
        label = str(resolved.relative_to(REPO_ROOT.resolve()))
    except (OSError, ValueError):
        return None
    return label if resolved.is_file() else None


def _npm_scripts(directory: str, names: list[str]) -> tuple[list[str], list[str]]:
    """The files the npm scripts `names` of the package in `directory` run
    with node (following `npm run` inside them), and the package.json."""
    manifest = REPO_ROOT / directory / "package.json"
    try:
        scripts = json.loads(manifest.read_text(encoding="utf-8")).get("scripts", {})
    except (OSError, ValueError, AttributeError):
        return [], []
    files: list[str] = []
    seen: set[str] = set()
    pending = list(names)
    while pending:
        name = pending.pop()
        if name in seen or not isinstance(scripts.get(name), str):
            continue
        seen.add(name)
        command = scripts[name]
        pending.extend(match.group(1) for match in NPM_RUN.finditer(command))
        files.extend(f"{directory}/{match.group(1).removeprefix('./')}" for match in NODE_SCRIPT.finditer(command))
    return files, [f"{directory}/package.json"]


def _prebuild_build_closure(text: str) -> dict[str, str]:
    """Label -> code of each prebuild build job and of every local action,
    reusable workflow and repository file it reaches: the scripts and
    actions named there, a module's relative imports, and the files the npm
    scripts a script runs (`cd <package dir>` then `npm run <name>`) run with
    node, with that package.json; transitively. A Make recipe, a cargo alias
    or a script reached any other way is not followed."""
    texts = {f"{job} job": _code("\n".join(job_block(text, job))) for job in PREBUILD_BUILD_JOBS}
    pending = list(texts)
    while pending:
        label = pending.pop()
        code = texts[label]
        references = [REPO_ROOT / match.group(1) for match in SCRIPT_REFERENCE.finditer(code)]
        references += [REPO_ROOT / match.group(1) for match in USES_REFERENCE.finditer(code)]
        if not label.endswith(" job"):
            here = (REPO_ROOT / label).parent
            references += [here / match.group(1) for match in RELATIVE_IMPORT.finditer(code)]
        npm_runs = [match.group(1) for match in NPM_RUN.finditer(code)]
        if npm_runs:
            for match in CD_DIRECTORY.finditer(code):
                files, manifests = _npm_scripts(match.group(1), npm_runs)
                references += [REPO_ROOT / path for path in (*files, *manifests)]
        for reference in references:
            found = _repository_file(reference)
            if found is None:
                # A relative import may leave out the extension.
                found = next(
                    (hit for suffix in (".mjs", ".js", ".cjs") if (hit := _repository_file(Path(f"{reference}{suffix}")))),
                    None,
                )
            if found is None or found in texts:
                continue
            try:
                texts[found] = _code((REPO_ROOT / found).read_text(encoding="utf-8"))
            except UnicodeDecodeError:
                texts[found] = ""
            pending.append(found)
    return texts


def check_prebuild_non_inputs(text: str) -> list[str]:
    """No release build job, local action or script names a prebuild non-input.

    A tag publishes the prebuild of an earlier commit when every path changed
    since is a non-input of Core's release artifacts
    (scripts/release-prebuild-equivalent): under another product's root, a
    product's changelog, or a CI-only file. That holds only while nothing that
    builds those artifacts reads such a path: the jobs that build or gate
    them, the local actions and reusable workflows they use, and the
    repository scripts named there, transitively (comment lines aside). Every
    CI-only file the helper lists must also exist.
    """
    helper = _prebuild_equivalence()
    try:
        roots, changelogs = helper.product_rules((REPO_ROOT / PRODUCTS_FILE).read_text(encoding="utf-8"))
    except (OSError, helper.Refusal) as error:
        return [f"{PRODUCTS_FILE}: {error}"]
    names = {path: f"CI-only ({reason})" for path, reason in helper.CI_ONLY_PATHS.items()}
    names.update({path: f"{product}'s changelog" for path, product in changelogs.items()})
    patterns = [
        (re.compile(rf"(?<![A-Za-z0-9_.-]){re.escape(name)}(?![A-Za-z0-9_.-])"), name, why)
        for name, why in names.items()
    ]
    patterns += [
        (re.compile(rf"(?<![A-Za-z0-9_.-]){re.escape(root)}"), root, f"{product}'s root")
        for root, product in roots.items()
    ]
    violations = [
        f"{PREBUILD_EQUIVALENCE} lists the CI-only file {path}, which does not exist"
        for path in helper.CI_ONLY_PATHS
        if not (REPO_ROOT / path).is_file()
    ]
    # The helper comes from the release commit: a CI-only file outside
    # scripts/ci-* could be one of its own inputs, so the helper refuses
    # every prebuild while it lists one.
    shape = getattr(helper, "CI_ONLY_SHAPE", None)
    violations += [
        f"{PREBUILD_EQUIVALENCE} lists the CI-only file {path}, outside scripts/ci-*, so it refuses every prebuild"
        for path in helper.CI_ONLY_PATHS
        if shape is None or not shape.fullmatch(path)
    ]
    for label, code in sorted(_prebuild_build_closure(text).items()):
        for line in code.splitlines():
            for pattern, name, why in patterns:
                if pattern.search(line):
                    violations.append(f"{label} names {name} ({why}): {line.strip()[:120]}")
    return violations

SEMVER_BASELINE_JOB = "publish_semver_baseline"
SEMVER_BASELINE_ATTACH_JOB = "attach_semver_baseline"

# The packages whose builds are Core's release artifacts: the four release
# binaries' packages and the Web SDK's runtime.
CORE_RELEASE_PACKAGES = ("rkat", "meerkat-rpc", "meerkat-rest", "meerkat-mcp-server", "meerkat-web-runtime")
# A test's stand-in for `cargo metadata --no-deps --format-version 1` (a file).
CARGO_METADATA_FIXTURE = "RELEASE_CONTRACT_CARGO_METADATA"


def _workspace_packages() -> list[dict]:
    """The workspace's packages, as `cargo metadata --no-deps` lists them."""
    fixture = os.environ.get(CARGO_METADATA_FIXTURE)
    if fixture:
        return json.loads(Path(fixture).read_text(encoding="utf-8"))["packages"]
    result = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--offline"],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise ContractError(f"cargo metadata failed: {' '.join(result.stderr.split())[:200]}")
    return json.loads(result.stdout)["packages"]


def check_release_closures(text: str) -> list[str]:
    """No Core release artifact compiles a product's package.

    A tag publishes an earlier commit's prebuild when every path changed
    since is a non-input of Core's release artifacts, and everything under
    another product's root but its Cargo.toml files counts as one
    (scripts/release-prebuild-equivalent). That holds only while the normal
    and build dependency closures of CORE_RELEASE_PACKAGES, through the
    workspace's path dependencies (optional and target-specific ones
    included), hold no package under a product root.
    """
    helper = _prebuild_equivalence()
    try:
        roots, _ = helper.product_rules((REPO_ROOT / PRODUCTS_FILE).read_text(encoding="utf-8"))
    except (OSError, helper.Refusal) as error:
        return [f"{PRODUCTS_FILE}: {error}"]
    packages = {package["name"]: package for package in _workspace_packages()}
    workspace = REPO_ROOT.resolve()

    def place(package: dict) -> str:
        directory = Path(package["manifest_path"]).resolve().parent
        try:
            return f"{directory.relative_to(workspace)}/"
        except ValueError:
            return f"{directory}/"

    violations = [f"no workspace package {name}, a Core release artifact" for name in CORE_RELEASE_PACKAGES
                  if name not in packages]
    for release in CORE_RELEASE_PACKAGES:
        if release not in packages:
            continue
        reached: dict[str, str] = {release: release}
        frontier = [release]
        while frontier:
            name = frontier.pop()
            for dependency in packages[name].get("dependencies", []):
                if dependency.get("kind") not in (None, "normal", "build") or not dependency.get("path"):
                    continue
                target = dependency["name"]
                if target in packages and target not in reached:
                    reached[target] = name
                    frontier.append(target)
        for name, via in sorted(reached.items()):
            location = place(packages[name])
            for root, product in roots.items():
                if location.startswith(root):
                    violations.append(
                        f"{release}'s normal or build dependencies reach {name} ({location}, under {product}'s root "
                        f"{root}) through {via}"
                    )
    return violations


def _job_needs(text: str, job: str) -> list[str]:
    raw = parse_mapping(job_block(text, job), 4).get("needs", "").strip()
    if raw.startswith("[") and raw.endswith("]"):
        raw = raw[1:-1]
    return [item for item in re.split(r"[\s,]+", raw) if item and item != "-"]


def check_semver_baseline(text: str) -> list[str]:
    """The semver baseline rustdoc is off every path a user waits on.

    Its rustdoc build starts with the release (it waits for nothing that
    publishes), no job waits for it except the attach job, nothing waits for
    the attach job, and only the attach job writes to the GitHub release,
    after the release is published, from the artifact the build uploaded.
    """
    violations: list[str] = []
    names = _job_names(text)
    for job in (SEMVER_BASELINE_JOB, SEMVER_BASELINE_ATTACH_JOB):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]
    needs = {job: _job_needs(text, job) for job in names}

    for job, upstream in needs.items():
        if job != SEMVER_BASELINE_ATTACH_JOB and SEMVER_BASELINE_JOB in upstream:
            violations.append(f"job `{job}` waits for the semver baseline rustdoc (`{SEMVER_BASELINE_JOB}`)")
        if SEMVER_BASELINE_ATTACH_JOB in upstream:
            violations.append(f"job `{job}` waits for the semver baseline attachment (`{SEMVER_BASELINE_ATTACH_JOB}`)")

    closure: set[str] = set()
    frontier = list(needs[SEMVER_BASELINE_JOB])
    while frontier:
        job = frontier.pop()
        if job in closure or job not in needs:
            continue
        closure.add(job)
        frontier.extend(needs[job])
    blocking = sorted(
        job
        for job in closure
        if any(marker in "\n".join(job_block(text, job)) for marker in PUBLISHING_MARKERS)
        or job.startswith("build_")
    )
    if blocking:
        violations.append(
            f"job `{SEMVER_BASELINE_JOB}` waits for {', '.join(f'`{job}`' for job in blocking)}; "
            "the rustdoc build must run in parallel with publication, not after it"
        )

    if "publish_github_release" not in needs[SEMVER_BASELINE_ATTACH_JOB]:
        violations.append(
            f"job `{SEMVER_BASELINE_ATTACH_JOB}` does not wait for `publish_github_release`, "
            "so it could attach to a release that is not published"
        )
    build_steps = job_steps(job_block(text, SEMVER_BASELINE_JOB))
    attach_steps = job_steps(job_block(text, SEMVER_BASELINE_ATTACH_JOB))
    if any("gh release upload" in step.run for step in build_steps):
        violations.append(f"job `{SEMVER_BASELINE_JOB}` writes to the GitHub release itself")
    if not any("gh release upload" in step.run for step in attach_steps):
        violations.append(f"job `{SEMVER_BASELINE_ATTACH_JOB}` does not attach the baseline")
    if any(GH_UPLOAD_CLOBBER.search(step.run) for step in attach_steps):
        violations.append(
            f"job `{SEMVER_BASELINE_ATTACH_JOB}` attaches with `--clobber`, replacing a baseline "
            "already on the release"
        )
    uploaded = {
        step.nested("with").get("name")
        for step in build_steps
        if "actions/upload-artifact" in step.fields.get("uses", "")
    }
    downloaded = {
        step.nested("with").get("name")
        for step in attach_steps
        if "actions/download-artifact" in step.fields.get("uses", "")
    }
    if not uploaded or not downloaded or not downloaded <= uploaded:
        violations.append(
            f"job `{SEMVER_BASELINE_ATTACH_JOB}` must attach the artifact `{SEMVER_BASELINE_JOB}` "
            f"uploads (uploads {sorted(filter(None, uploaded))}, downloads {sorted(filter(None, downloaded))})"
        )
    for job in (SEMVER_BASELINE_JOB, SEMVER_BASELINE_ATTACH_JOB):
        if not _job_runs(text, job, TAG_PUSH):
            violations.append(f"job `{job}` does not run on {TAG_PUSH.label}")
    return violations

# A `gh release upload` that replaces an asset of the same name.
GH_UPLOAD_CLOBBER = re.compile(r"gh release upload(?:[^\n]|\\\n)*--clobber")
CRITICAL_TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin")
TRAILING_TARGETS = ("x86_64-apple-darwin", "x86_64-pc-windows-msvc")
TRAILING_BUILD_JOBS = (
    "build_binaries_windows_cross",
    "verify_windows_binaries",
    "build_binaries_macos_x86_cross",
    "build_binaries_buildbuddy_macos_x86",
    "verify_macos_x86_binaries",
)
RELEASE_BINARIES = ("rkat", "rkat-rpc", "rkat-rest", "rkat-mcp")
GH_RELEASE_ACTION = "softprops/action-gh-release"


def _published_archives(text: str, job: str, context: EventContext, version: str) -> set[str]:
    """Which archives the job's release upload would publish under `context`.

    Every release archive name (critical and trailing targets) is laid out
    where the job's artifact downloads put them; the job's shell steps run in
    order up to its provenance verification (selection precedes
    verification), and the release upload's `files` patterns are then
    resolved against the result.
    """
    steps = [step for step in job_steps(job_block(text, job)) if step_runs(step, context)]
    with tempfile.TemporaryDirectory(prefix="release-trailing-") as scratch:
        for step in steps:
            if "actions/download-artifact" not in step.fields.get("uses", ""):
                continue
            root = Path(scratch, step.nested("with").get("path", "."))
            for target in (*CRITICAL_TARGETS, *TRAILING_TARGETS):
                extension = "zip" if "windows" in target else "tar.gz"
                for binary in RELEASE_BINARIES:
                    lane = root / f"meerkat-{target}-{binary}"
                    lane.mkdir(parents=True, exist_ok=True)
                    Path(lane, f"{binary}-{version}-{target}.{extension}").write_bytes(b"archive")
        for step in steps:
            if PROVENANCE_VERIFIER in step.run:
                break
            if not step.raw_run.strip():
                continue
            env = {key: render_strict(value, context) for key, value in step.env.items()}
            subprocess.run(
                ["bash", "-c", render_strict(step.raw_run, context)],
                cwd=scratch,
                env={**_runner_env(context), **env},
                capture_output=True,
                text=True,
                check=False,
            )
        published: set[str] = set()
        for step in steps:
            if GH_RELEASE_ACTION not in step.fields.get("uses", ""):
                continue
            for pattern in step.nested("with").get("files", "").split():
                published.update(path.name for path in Path(scratch).glob(pattern))
        return published


def _steps_of(text: str, job: str) -> list[Step]:
    """The job's steps; none for a job that calls a reusable workflow."""
    try:
        return job_steps(job_block(text, job))
    except ContractError:
        return []


def check_trailing_platforms(text: str) -> list[str]:
    """Intel macOS and Windows trail; nothing replaces a published asset.

    The critical publisher puts exactly the Linux (x86_64, aarch64) and macOS
    arm64 archives on the release as soon as their lane passes, waiting for no
    trailing (Intel macOS, Windows) job. Every archive upload is add-only, the
    complete manifest is written only by publish_github_release after every
    lane (and refuses to change a published one), and Homebrew is updated only
    after that trailing publisher.
    """
    violations: list[str] = []
    names = _job_names(text)
    for job in (CRITICAL_PUBLISH_JOB, ASSET_PUBLISH_JOB, "build_binaries_critical_gate", "update_homebrew"):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]
    needs = {job: _job_needs(text, job) for job in names}

    def closure(job: str) -> set[str]:
        seen: set[str] = set()
        frontier = list(needs[job])
        while frontier:
            upstream = frontier.pop()
            if upstream in seen or upstream not in needs:
                continue
            seen.add(upstream)
            frontier.extend(needs[upstream])
        return seen

    for job in (CRITICAL_PUBLISH_JOB, PREBUILD_GATE_JOB):
        if job not in needs:
            continue
        waits = sorted(set(TRAILING_BUILD_JOBS + ("build_binaries_gate",)) & closure(job))
        if waits:
            violations.append(
                f"job `{job}` waits for {', '.join(f'`{upstream}`' for upstream in waits)}; "
                "the trailing Intel macOS and Windows lanes must not gate the critical assets"
            )
    if not _job_runs(text, CRITICAL_PUBLISH_JOB, TAG_PUSH):
        violations.append(f"job `{CRITICAL_PUBLISH_JOB}` does not run on {TAG_PUSH.label}")

    tag = EventContext(
        label=TAG_PUSH.label,
        event_name="push",
        job_outputs={f"{PREBUILD_LOOKUP_JOB}.run_id": ""},
    )
    expected = {
        f"{binary}-0.0.0-{target}.tar.gz" for binary in RELEASE_BINARIES for target in CRITICAL_TARGETS
    }
    published = _published_archives(text, CRITICAL_PUBLISH_JOB, tag, "0.0.0")
    if published != expected:
        violations.append(
            f"job `{CRITICAL_PUBLISH_JOB}` publishes {sorted(published - expected) or 'no extra archive'} "
            f"beyond the critical set and misses {sorted(expected - published) or 'none of it'}; "
            "it must publish exactly the Linux and macOS arm64 archives"
        )

    for job in names:
        for step in _steps_of(text, job):
            if GH_UPLOAD_CLOBBER.search(step.raw_run):
                violations.append(
                    f"step `{step.name}` uploads with `gh release upload --clobber`; "
                    "release uploads are add-only and never replace an asset"
                )
            if GH_RELEASE_ACTION not in step.fields.get("uses", ""):
                continue
            files = step.nested("with").get("files", "")
            overwrite = step.nested("with").get("overwrite_files", "")
            manifest = "checksums.sha256" in files or "index.json" in files
            if manifest and job != ASSET_PUBLISH_JOB:
                violations.append(f"job `{job}` writes the release manifest; only `{ASSET_PUBLISH_JOB}` may")
            if overwrite != "false":
                violations.append(
                    f"step `{step.name}` uploads with overwrite_files `{overwrite or 'unset'}`; "
                    "release uploads are add-only (`overwrite_files: false`) and never replace an asset"
                )
            if manifest and "steps." not in (step.condition or ""):
                violations.append(
                    f"step `{step.name}` writes the manifest unconditionally; it must run only when "
                    "the manifest is absent from the release"
                )
    if "build_binaries_gate" not in closure(ASSET_PUBLISH_JOB):
        violations.append(f"job `{ASSET_PUBLISH_JOB}` writes the manifest before every lane finished")
    publisher = job_steps(job_block(text, ASSET_PUBLISH_JOB))
    guard = next((i for i, step in enumerate(publisher) if "cmp -s" in step.run and "gh release download" in step.run), None)
    upload = next(
        (
            i
            for i, step in enumerate(publisher)
            if GH_RELEASE_ACTION in step.fields.get("uses", "") and "checksums.sha256" in step.nested("with").get("files", "")
        ),
        None,
    )
    if guard is None or upload is None or guard > upload:
        violations.append(
            f"job `{ASSET_PUBLISH_JOB}` must refuse to change a published manifest before writing it"
        )

    for job in names:
        uses_homebrew = any("update-homebrew" in step.fields.get("uses", "") for step in _steps_of(text, job))
        if uses_homebrew and ASSET_PUBLISH_JOB not in closure(job):
            violations.append(f"job `{job}` updates Homebrew before the trailing publisher `{ASSET_PUBLISH_JOB}`")
    return violations

# Jobs allowed each elevated token scope (everything else is read-only).
WRITE_SCOPES_ALLOWED = {
    "contents": {"publish_critical_release_assets", "publish_github_release", "attach_semver_baseline"},
    "id-token": {*BINARY_BUILD_JOBS, WEB_SDK_BUILD_JOB, "release_validate_buildbuddy_full"},
    "attestations": {*BINARY_BUILD_JOBS, WEB_SDK_BUILD_JOB},
}


def _permission_scopes(lines: list[str], indent: int) -> dict[str, str]:
    """`scope: level` pairs of a permissions mapping at `indent`."""
    for index, line in enumerate(lines):
        if line == " " * indent + "permissions:":
            scopes: dict[str, str] = {}
            for candidate in lines[index + 1 :]:
                if candidate.strip() and _indent(candidate) <= indent:
                    break
                match = re.match(r"^\s+([a-z-]+):\s*([a-z]+)\s*$", candidate)
                if match:
                    scopes[match.group(1)] = match.group(2)
            return scopes
    return {}


def check_token_permissions(text: str) -> list[str]:
    """The workflow token is read-only except where a job needs more.

    The workflow default grants no write scope. Only the build jobs (and the
    full-graph caller, for buildbuddy.yml's OIDC) may mint OIDC tokens, only
    the build jobs may write attestations, and only the release publishers
    may write repository contents. No checkout in a job granted a write
    scope persists the token. No job of any workflow in the repository
    passes every secret to a reusable workflow (`secrets: inherit`): a
    caller lists the secrets the called workflow reads.
    """
    violations: list[str] = []
    lines = text.splitlines()
    top = _permission_scopes(lines[: lines.index("jobs:")], 0)
    for scope, level in sorted(top.items()):
        if level == "write":
            violations.append(f"the workflow default grants `{scope}: write` to every job")
    for job in _job_names(text):
        block = job_block(text, job)
        scopes = _permission_scopes(block, 4)
        for scope, level in sorted(scopes.items()):
            if level == "write" and job not in WRITE_SCOPES_ALLOWED.get(scope, set()):
                violations.append(f"job `{job}` is granted `{scope}: write`")
        if parse_mapping(block, 4).get("secrets", "").strip() == "inherit":
            violations.append(f"job `{job}` passes every repository secret to a reusable workflow (`secrets: inherit`)")
        if "write" not in scopes.values():
            continue
        for step in _steps_of(text, job):
            inputs = step.nested("with")
            if CHECKOUT_ACTION in step.fields.get("uses", "") and inputs.get("persist-credentials") != "false":
                violations.append(f"job `{job}` step `{step.name}` persists the workflow token in its checkout")
    # The other workflows hand a called workflow the same repository secrets.
    for path in sorted((REPO_ROOT / ".github" / "workflows").glob("*.y*ml")):
        if path.name == DEFAULT_WORKFLOW.name:
            continue
        source = path.read_text(encoding="utf-8")
        for job in _job_names(source):
            if parse_mapping(job_block(source, job), 4).get("secrets", "").strip() == "inherit":
                violations.append(
                    f"{path.name} job `{job}` passes every repository secret to a reusable workflow "
                    "(`secrets: inherit`)"
                )
    return violations

# Jobs that hold a registry or publish token (or write the GitHub release):
# they run no cache step at all. Any job granted `contents: write` counts too.
TOKEN_JOBS = (
    "registry_credentials_preflight",
    REGISTRY_JOB,
    WEB_SDK_PUBLISH_JOB,
    CRITICAL_PUBLISH_JOB,
    ASSET_PUBLISH_JOB,
    "update_homebrew",
    "attach_semver_baseline",
)
# setup-* actions that restore and save a package cache when given a `cache`
# input (setup-go by default, setup-node also when package.json names a
# package manager).
SETUP_CACHE_ACTIONS = (
    "actions/setup-node",
    "actions/setup-python",
    "actions/setup-java",
    "actions/setup-go",
    "actions/setup-dotnet",
)
# The triggers whose saves cannot reach a tag run, or come from reviewed
# code alone: a push (to main, or to a branch scope tags never read), a pull
# request or merge-queue run (their own scopes) and a schedule (main's code).
# Every other trigger is dispatch-like: it saves into the default branch's
# cache scope, which every tag run restores, on behalf of someone other than
# a reviewed push to main (a dispatch, repository_dispatch, workflow_call,
# whose caller's event is unknown here, pull_request_target, workflow_run,
# issue_comment, issues, ...).
TRUSTED_SAVE_TRIGGERS = ("push", "pull_request", "schedule", "merge_group")
# The tree the local actions and the other workflows are read from; the
# release doctor's fixtures point it at a mutated copy (--repo-root).
REPO_ROOT = Path(__file__).resolve().parent.parent
# The Bazel external repository cache setup-buildbuddy-ci restores and
# saves: a tag run restores none of it, and only trusted runs save it.
BAZEL_REPOSITORY_CACHE = ("key", "buildbuddy-bazel-repository-*")
# The workflows whose runs produce what a tag run trusts: ci.yml's exact-tree
# attestation (require_ci_green), release-semver-readiness.yml's semver
# attestation (release_semver_gate) and release.yml's prebuild artifacts. A
# dispatch-like run of one of them, or of any workflow that checks out a ref
# its inputs choose, saves no cache: it would save into the scope the next
# trusted run restores from.
TAG_TRUSTED_WORKFLOWS = ("ci.yml", "release-semver-readiness.yml", "release.yml")
# The release.yml jobs that may restore a cache: none. No release job
# restores one, on a tag or a dispatch (a prebuild, a recovery or the
# semver gate's measurement): nothing on main saves their keys, so a
# restore could only return an entry some other run wrote. The semver
# measurement builds through repo-cargo in a per-run target directory, so a
# target cache never reached it. release-semver-readiness.yml's measurement,
# which builds the same way, restores none either, on any of its triggers.
RELEASE_RESTORE_JOBS: tuple[str, ...] = ()
# The sccache setup every CI lane runs: the GCS objects it writes are what
# the push to main compiles from before it attests, so only push and
# schedule runs, and a dispatch on a release branch (rel/** or release/**),
# set the sccache client to write them (a client-side setting: a later step
# can still read the job's GCS credentials file, SCCACHE_GCS_KEY_PATH, whose
# identity can write). The branch prefix is no authorization control: any
# writer can create such a branch and dispatch it, as any writer can push to
# release/**, so the write boundary stays repository write access. It
# installs a release checked against a pinned sha256 itself, not through
# sccache-action, which would export the job's Actions cache token to the
# run steps after it.
SCCACHE_ACTION = "./.github/actions/setup-sccache-ci"
# The (event, ref) runs whose client writes, and those whose client only
# reads: a dispatch on any other ref (main, a near-miss branch name, a tag,
# a tag named like a release branch) and every other event, on a release
# branch's ref too.
SCCACHE_WRITERS = (
    ("push", "refs/heads/main"),
    ("push", "refs/heads/release/next"),
    ("schedule", "refs/heads/main"),
    ("workflow_dispatch", "refs/heads/rel/next"),
    ("workflow_dispatch", "refs/heads/release/next"),
)
SCCACHE_READERS = (
    ("pull_request", "refs/pull/1/merge"),
    ("pull_request", "refs/heads/rel/next"),
    ("pull_request_target", "refs/heads/main"),
    ("workflow_dispatch", "refs/heads/main"),
    ("workflow_dispatch", "refs/heads/feature/rel/next"),
    ("workflow_dispatch", "refs/heads/rel-next"),
    ("workflow_dispatch", "refs/heads/released"),
    ("workflow_dispatch", "refs/tags/v1.0.0"),
    ("workflow_dispatch", "refs/tags/rel/next"),
    ("workflow_dispatch", "refs/tags/release/1.0"),
    ("merge_group", "refs/heads/gh-readonly-queue/main/pr-1"),
    ("workflow_run", "refs/heads/rel/next"),
)


@dataclass(frozen=True)
class _Unknown:
    """A value a static reading cannot know (a dispatch input, a repository
    variable, a step output, the runner); `truthy` is set when only its
    truthiness is known."""

    truthy: bool | None = None


UNKNOWN = _Unknown()


def _known_truthy(value: object) -> bool | None:
    if isinstance(value, _Unknown):
        return value.truthy
    return truthy(value)


@dataclass(frozen=True)
class OpenFrame:
    """One run as the cache check reads it: its event (None for a reusable
    workflow, whose caller's event is unknown), its ref, the inputs of the
    local action or reusable workflow being read (None outside one), and the
    job's static env (_static_env). Everything else is unknown, so a
    condition counts as false only when it is false whatever the unknowns
    are."""

    label: str
    event_name: str | None
    ref: str = "refs/heads/main"
    inputs: dict[str, object] | None = None
    env: dict[str, str] | None = None

    def resolve(self, path: str) -> object:
        if path == "github.event_name":
            return UNKNOWN if self.event_name is None else self.event_name
        if path == "github.ref":
            return self.ref
        if path == "github.ref_name":
            return github_ref_name(self.ref)
        if path.startswith("inputs.") and self.inputs is not None:
            # An input the action does not declare reads as empty.
            return self.inputs.get(path[len("inputs.") :], "")
        if path.startswith("env.") and self.env is not None and path[len("env.") :] in self.env:
            return self.env[path[len("env.") :]]
        return UNKNOWN


class _OpenParser(_Parser):
    """`_Parser` over three values: what the frame cannot know stays unknown."""

    def parse_or(self) -> object:
        left = self.parse_and()
        while self.peek() == ("op", "||"):
            self.take()
            right = self.parse_and()
            known = _known_truthy(left)
            if known is None:
                left = _Unknown(True) if _known_truthy(right) is True else UNKNOWN
            elif not known:
                left = right
        return left

    def parse_and(self) -> object:
        left = self.parse_equality()
        while self.peek() == ("op", "&&"):
            self.take()
            right = self.parse_equality()
            known = _known_truthy(left)
            if known is None:
                left = _Unknown(False) if _known_truthy(right) is False else UNKNOWN
            elif known:
                left = right
        return left

    def parse_equality(self) -> object:
        left = self.parse_unary()
        while self.peek() in (("op", "=="), ("op", "!=")):
            _, op = self.take()
            right = self.parse_unary()
            if isinstance(left, _Unknown) or isinstance(right, _Unknown):
                left = UNKNOWN
            else:
                equal = _equal(left, right)
                left = equal if op == "==" else not equal
        return left

    def parse_unary(self) -> object:
        if self.peek() == ("op", "!"):
            self.take()
            known = _known_truthy(self.parse_unary())
            return UNKNOWN if known is None else not known
        return self.parse_primary()

    def parse_primary(self) -> object:
        token = self.peek()
        following = self.tokens[self.index + 1] if self.index + 1 < len(self.tokens) else None
        if token is None or token[0] != "ident" or following != ("op", "("):
            return super().parse_primary()
        name = self.take()[1]
        self.take()
        args: list[object] = []
        if self.peek() != ("op", ")"):
            args.append(self.parse_or())
            while self.peek() == ("op", ","):
                self.take()
                args.append(self.parse_or())
        self.expect_op(")")
        if name == "always":
            return True
        if name in ("startsWith", "endsWith", "contains") and not any(
            isinstance(arg, _Unknown) for arg in args
        ):
            return FUNCTIONS[name](args)
        # success(), failure(), hashFiles(), format(), fromJSON(), ...
        return UNKNOWN


def _open_evaluate(expression: str, frame: OpenFrame) -> object:
    expression = " ".join(expression.split())
    match = re.fullmatch(r"\$\{\{(.*)\}\}", expression)
    if match and "}}" not in match.group(1):
        expression = match.group(1)
    try:
        return _OpenParser(expression, frame).parse()
    except UnsupportedExpression:
        # Syntax this reader does not model (an index, a filter) is unknown.
        return UNKNOWN


def _may_hold(condition: str | None, frame: OpenFrame) -> bool:
    """False only when `condition` is false whatever the unknowns are."""
    if condition is None:
        return True
    return _known_truthy(_open_evaluate(condition, frame)) is not False


def _as_input(value: object) -> object:
    """A value as an action input receives it (`true`, not True)."""
    if isinstance(value, _Unknown):
        return value
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    return str(value)


def _open_template(template: str, frame: OpenFrame, unknown: str | None) -> object:
    """Render a `with:` value: a lone expression keeps its value; otherwise
    each unknown part becomes `unknown` (a `*` for a cache-key pattern), or
    the whole value is unknown when `unknown` is None."""
    pieces = EXPRESSION.split(template.strip())
    if unknown is None and len(pieces) == 3 and pieces[0] == "" and pieces[2] == "":
        return _as_input(_open_evaluate(pieces[1], frame))
    rendered: list[str] = []
    for index, piece in enumerate(pieces):
        if index % 2 == 0:
            rendered.append(piece)
            continue
        value = _as_input(_open_evaluate(piece, frame))
        if isinstance(value, _Unknown):
            if unknown is None:
                return UNKNOWN
            rendered.append(unknown)
        else:
            rendered.append(value)
    return "".join(rendered)


def _specs_overlap(restored: tuple[str, str], saved: tuple[str, str]) -> bool:
    """Whether an entry saved under `saved` can be restored under `restored`.

    Two families match only when equal (the suffix after them has the same
    shape for both); a family matches a whole key that starts with it.
    """
    (left_kind, left), (right_kind, right) = restored, saved
    if left_kind == "family" and right_kind == "key":
        left += "-*"
    elif left_kind == "key" and right_kind == "family":
        right += "-*"
    return _globs_overlap(left, right)


def _globs_overlap(left: str, right: str) -> bool:
    """Whether two `*` patterns match one common string (case-insensitive)."""
    left, right = left.lower(), right.lower()
    memo: dict[tuple[int, int], bool] = {}

    def match(i: int, j: int) -> bool:
        if (i, j) in memo:
            return memo[(i, j)]
        if i == len(left) and j == len(right):
            result = True
        elif i < len(left) and left[i] == "*":
            result = match(i + 1, j) or (j < len(right) and match(i, j + 1))
        elif j < len(right) and right[j] == "*":
            result = match(i, j + 1) or (i < len(left) and match(i + 1, j))
        else:
            result = i < len(left) and j < len(right) and left[i] == right[j] and match(i + 1, j + 1)
        memo[(i, j)] = result
        return result

    return match(0, 0)


@dataclass(frozen=True)
class _LocalAction:
    """A local composite action: where it lives, its input defaults, its steps."""

    name: str
    defaults: dict[str, str]
    steps: tuple[Step, ...]


def _local_action(uses: str, root: Path) -> _LocalAction | None:
    """The composite action a `uses: ./...` step runs, read from `root`.

    `./.release-tooling/` is release.yml's checkout of its own commit, so it
    resolves to the same tree.
    """
    if not uses.startswith("./"):
        return None
    relative = uses[2:].rstrip("/")
    if relative.startswith(".release-tooling/"):
        relative = relative[len(".release-tooling/") :]
    for candidate in ("action.yml", "action.yaml"):
        path = root / relative / candidate
        if path.is_file():
            break
    else:
        raise ContractError(f"local action `{uses}` has no action.yml under {root}")
    lines = path.read_text(encoding="utf-8").splitlines()

    defaults: dict[str, str] = {}
    current: str | None = None
    section: str | None = None
    for line in lines:
        if line.strip() and not line.startswith(" "):
            section = line.split(":", 1)[0]
            continue
        if section != "inputs":
            continue
        name = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if name:
            current = name.group(1)
            continue
        default = re.match(r"^    default:\s*(.*?)\s*$", line)
        if default and current is not None:
            defaults[current] = default.group(1).strip("'\"")

    try:
        start = lines.index("runs:")
        steps_at = next(
            index for index in range(start + 1, len(lines)) if lines[index] == "  steps:"
        )
    except (ValueError, StopIteration) as error:
        raise ContractError(f"local action `{uses}` is not a composite action with steps") from error
    body: list[str] = []
    for line in lines[steps_at + 1 :]:
        if line.strip() and _indent(line) < 4:
            break
        # The workflow layout one level deeper, which job_steps reads.
        body.append("  " + line if line.strip() else line)
    steps = job_steps(["    steps:", *body])
    return _LocalAction(relative, defaults, tuple(steps))


@dataclass(frozen=True)
class _CacheUse:
    """One cache step a job runs, directly or through local actions."""

    workflow: str
    job: str
    via: tuple[str, ...]
    step: Step
    kind: str  # cache | restore | save | rust-cache | setup
    frame: OpenFrame
    # The release.yml job that runs this step through a reusable workflow.
    caller: str = ""

    @property
    def where(self) -> str:
        chain = " > ".join(f"`{name}`" for name in self.via)
        if self.caller:
            return f"job `{self.caller}` (through {self.workflow} job `{self.job}`" + (f" in {chain}" if chain else "") + ")"
        return f"job `{self.job}`" + (f" (in {chain})" if chain else "")

    @property
    def uses(self) -> str:
        return self.step.fields.get("uses", "").strip()

    def _with(self, name: str, unknown: str | None = None) -> object:
        value = self.step.nested("with").get(name)
        return None if value is None else _open_template(value, self.frame, unknown)

    def key_specs(self) -> tuple[list[tuple[str, str]], list[tuple[str, str]]]:
        """What it may restore and what it may save, as (`key`, pattern) for
        `*` patterns over a whole cache key, or (`family`, pattern) for the
        part of a rust-cache or setup-* key before the runner and
        environment suffix every such key ends with."""
        if self.kind == "rust-cache":
            # Swatinem/rust-cache: <prefix-key>-<shared-key | key-job>-<os>-...
            prefix = self._with("prefix-key", "*") or "v0-rust"
            shared = self._with("shared-key", "*")
            if shared:
                family = f"{prefix}-{shared}"
            else:
                family = str(prefix)
                key = self._with("key", "*")
                if key:
                    family += f"-{key}"
                if str(self._with("add-job-id-key") or "true").lower() != "false":
                    family += f"-{self.job}"
            return [("family", family)], [("family", family)]
        if self.kind == "setup":
            family = f"setup-{self.uses.split('@', 1)[0]}"
            return [("family", family)], [("family", family)]
        key = str(self._with("key", "*") or "*")
        restores = [("key", key)]
        for line in (self.step.nested("with").get("restore-keys") or "").splitlines():
            if line.strip():
                restores.append(("key", f"{_open_template(line.strip(), self.frame, '*')}*"))
        return (restores if self.kind != "save" else []), ([("key", key)] if self.kind != "restore" else [])

    def may_save(self) -> bool:
        if self.kind in ("cache", "save", "setup"):
            return True
        if self.kind == "rust-cache":
            save_if = self.step.nested("with").get("save-if")
            return save_if is None or _may_hold(save_if, self.frame)
        return False

    def may_restore(self) -> bool:
        return self.kind != "save"


def _cache_kind(uses: str, step: Step, root: Path) -> str | None:
    action = uses.split("@", 1)[0]
    if action == "actions/cache":
        return "cache"
    if action == "actions/cache/restore":
        return "restore"
    if action == "actions/cache/save":
        return "save"
    if action == "Swatinem/rust-cache":
        return "rust-cache"
    if action in SETUP_CACHE_ACTIONS:
        inputs = step.nested("with")
        cache = inputs.get("cache", "")
        if action == "actions/setup-go":
            return None if cache.lower() == "false" else "setup"
        if cache:
            return "setup"
        if action == "actions/setup-node" and inputs.get("package-manager-cache", "").lower() != "false":
            package = root / "package.json"
            if package.is_file() and re.search(
                r'"(?:packageManager|devEngines)"', package.read_text(encoding="utf-8")
            ):
                return "setup"
    return None


def _walk_cache_steps(
    steps: Iterable[Step],
    frame: OpenFrame,
    root: Path,
    workflow: str,
    job: str,
    via: tuple[str, ...] = (),
) -> Iterable[_CacheUse]:
    for step in steps:
        if not _may_hold(step.condition, frame):
            continue
        uses = step.fields.get("uses", "").strip()
        kind = _cache_kind(uses, step, root)
        if kind is not None:
            yield _CacheUse(workflow, job, via, step, kind, frame)
            continue
        action = _local_action(uses, root)
        if action is None:
            continue
        if action.name in via or len(via) > 8:
            raise ContractError(f"local action `{action.name}` calls itself")
        inputs: dict[str, object] = dict(action.defaults)
        for name, value in step.nested("with").items():
            inputs[name] = _open_template(value, frame, None)
        inner = OpenFrame(frame.label, frame.event_name, frame.ref, inputs, frame.env)
        yield from _walk_cache_steps(action.steps, inner, root, workflow, job, (*via, action.name))


def _workflow_triggers(text: str) -> set[str]:
    lines = text.splitlines()
    for index, line in enumerate(lines):
        match = re.match(r"""^["']?on["']?:\s*(.*?)\s*(?:#.*)?$""", line)
        if not match:
            continue
        if match.group(1):
            return {name.strip() for name in match.group(1).strip("[]").split(",") if name.strip()}
        triggers: set[str] = set()
        for candidate in lines[index + 1 :]:
            if candidate.strip() and not candidate.startswith(" "):
                break
            # `workflow_dispatch:`, `workflow_dispatch: {}`, `- push`.
            named = re.match(r"^  (?:- )?([A-Za-z_]+)\s*(?::.*)?$", candidate)
            if named:
                triggers.add(named.group(1))
        return triggers
    raise ContractError("the workflow has no `on:` triggers")


def _env_mapping(lines: list[str], indent: int) -> dict[str, str]:
    """The `env:` mapping at `indent` (a workflow's at 0, a job's at 4)."""
    for index, line in enumerate(lines):
        if line == " " * indent + "env:":
            nested: list[str] = []
            for candidate in lines[index + 1 :]:
                if candidate.strip() and _indent(candidate) <= indent:
                    break
                nested.append(candidate)
            return {key: value.strip().strip("'\"") for key, value in parse_mapping(nested, indent + 2).items()}
    return {}


@lru_cache(maxsize=None)
def _github_env_writes(root: Path) -> frozenset[str]:
    """Every name a run script under .github may set through $GITHUB_ENV: a
    superset, each NAME= or NAME<< in a file that mentions GITHUB_ENV."""
    names: set[str] = set()
    for path in sorted((root / ".github").rglob("*")):
        if path.suffix not in (".yml", ".yaml") or not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        if "GITHUB_ENV" in text:
            names.update(re.findall(r"\b([A-Za-z_][A-Za-z0-9_]*)(?:=|<<)", text))
    return frozenset(names)


def _static_env(text: str, block: list[str], root: Path) -> dict[str, str]:
    """A job's env that a static reading knows: the workflow's and the job's
    `env:` values that hold no expression and that no run script can
    replace through $GITHUB_ENV."""
    lines = text.splitlines()
    top = lines[: lines.index("jobs:")] if "jobs:" in lines else lines
    env = {**_env_mapping(top, 0), **_env_mapping(block, 4)}
    written = _github_env_writes(root)
    return {key: value for key, value in env.items() if "${{" not in value and key not in written}


def _job_cache_uses(
    text: str, workflow: str, job: str, frame: OpenFrame, root: Path
) -> list[_CacheUse] | None:
    """The cache steps `job` may run under `frame`; None for a reusable-workflow call."""
    block = job_block(text, job)
    fields = parse_mapping(block, 4)
    if "uses" in fields:
        return None
    if not _may_hold(fields.get("if"), frame):
        return []
    framed = OpenFrame(frame.label, frame.event_name, frame.ref, frame.inputs, _static_env(text, block, root))
    return list(_walk_cache_steps(job_steps(block), framed, root, workflow, job))


def _job_with(block: list[str]) -> dict[str, str]:
    """A reusable-workflow call's `with:` inputs, values unquoted."""
    for index, line in enumerate(block):
        match = KEY_LINE.match(line)
        if match and len(match.group(1)) == 4 and match.group(2) == "with":
            nested: list[str] = []
            for candidate in block[index + 1 :]:
                if candidate.strip() and _indent(candidate) <= 4:
                    break
                nested.append(candidate)
            return {key: value.strip().strip("'\"") for key, value in parse_mapping(nested, 6).items()}
    return {}


def _workflow_call_defaults(text: str) -> dict[str, str]:
    """The defaults of a reusable workflow's `on: workflow_call: inputs:`."""
    defaults: dict[str, str] = {}
    lines = text.splitlines()
    start = next((index for index, line in enumerate(lines) if re.match(r"^  workflow_call:\s*$", line)), None)
    if start is None:
        return defaults
    in_inputs = False
    current: str | None = None
    for line in lines[start + 1 :]:
        if line.strip() and _indent(line) <= 2:
            break
        if re.match(r"^    \S", line):
            in_inputs = line.strip() == "inputs:"
            continue
        if not in_inputs:
            continue
        name = re.match(r"^      ([A-Za-z0-9_-]+):\s*$", line)
        if name:
            current = name.group(1)
            continue
        default = re.match(r"^        default:\s*(.*?)\s*$", line)
        if default and current is not None:
            defaults[current] = default.group(1).strip("'\"")
    return defaults


def _reusable_cache_uses(
    text: str, job: str, frame: OpenFrame, root: Path
) -> list[tuple[_CacheUse, bool]] | None:
    """The cache steps a reusable-workflow call runs under `frame`.

    Each job of the called workflow is read with the caller's `with:` over
    the workflow's input defaults, in the caller's event and ref, and paired
    with whether it may mint OIDC tokens or attest (its own permissions or
    its workflow's). None when the call cannot be read: not a workflow of
    this repository, or one that calls another reusable workflow.
    """
    block = job_block(text, job)
    uses = parse_mapping(block, 4).get("uses", "").split("#", 1)[0].strip()
    if not uses.startswith("./.github/workflows/"):
        return None
    path = root / uses[2:]
    if not path.is_file():
        return None
    source = path.read_text(encoding="utf-8")
    inputs: dict[str, object] = dict(_workflow_call_defaults(source))
    for name, value in _job_with(block).items():
        inputs[name] = _open_template(value, frame, None)
    called_frame = OpenFrame(frame.label, frame.event_name, frame.ref, inputs)
    lines = source.splitlines()
    workflow_scopes = _permission_scopes(lines[: lines.index("jobs:")], 0) if "jobs:" in lines else {}
    found: list[tuple[_CacheUse, bool]] = []
    for called in _job_names(source):
        uses_found = _job_cache_uses(source, path.name, called, called_frame, root)
        if uses_found is None:
            return None
        scopes = {**workflow_scopes, **_permission_scopes(job_block(source, called), 4)}
        sensitive = scopes.get("id-token") == "write" or scopes.get("attestations") == "write"
        found.extend((replace(use, caller=job), sensitive) for use in uses_found)
    return found


def _sccache_problems(root: Path) -> list[str]:
    """Which runs set the sccache client to write, and how the setup installs
    sccache (see SCCACHE_ACTION)."""
    where = SCCACHE_ACTION[2:]
    try:
        action = _local_action(SCCACHE_ACTION, root)
    except ContractError as error:
        return [f"{where}: {error}"]
    if action is None:
        return [f"{where} is not a local action"]
    problems: list[str] = []
    steps = list(action.steps)
    if any("mozilla-actions/sccache-action" in step.fields.get("uses", "") for step in steps):
        problems.append(
            f"{where} installs sccache through sccache-action, which exports the job's Actions cache token"
            " to the run steps after it"
        )
    pinned = [
        step
        for step in steps
        if re.fullmatch(r"v\d+\.\d+\.\d+", step.env.get("SCCACHE_VERSION", ""))
        and re.fullmatch(r"[0-9a-f]{64}", step.env.get("SCCACHE_SHA256", ""))
        and re.search(r'^\s*echo "\$\{SCCACHE_SHA256\}  .*" \| sha256sum --check --strict -$', step.run, re.M)
    ]
    if not pinned:
        problems.append(
            f"{where} installs no sccache release checked against a pinned sha256"
            " (SCCACHE_VERSION, SCCACHE_SHA256, sha256sum --check --strict -)"
        )
    writes = [step for step in steps if "SCCACHE_GCS_RW_MODE=" in step.run]
    if not writes:
        problems.append(f"{where} sets no SCCACHE_GCS_RW_MODE")
    for step in writes:
        if "SCCACHE_GCS_RW_MODE=${RW_MODE}" not in step.run or step.run.count("SCCACHE_GCS_RW_MODE=") != 1:
            problems.append(f"{where} step `{step.name}` sets SCCACHE_GCS_RW_MODE other than from RW_MODE")
            continue
        mode = step.env.get("RW_MODE")
        if mode is None:
            problems.append(f"{where} step `{step.name}` has no RW_MODE")
            continue
        for event, ref in (*SCCACHE_WRITERS, *SCCACHE_READERS):
            got = _open_evaluate(mode, OpenFrame(label=f"a {event} run on {ref}", event_name=event, ref=ref))
            wanted = "READ_WRITE" if (event, ref) in SCCACHE_WRITERS else "READ_ONLY"
            if got != wanted:
                shown = "unknown" if isinstance(got, _Unknown) else got
                problems.append(f"{where} gives a {event} run on {ref} sccache mode {shown}, not {wanted}")
    return problems


def _checks_out_input_ref(text: str) -> bool:
    """Does any job check out a ref that the run's inputs choose?"""
    for job in _job_names(text):
        for step in _steps_of(text, job):
            if CHECKOUT_ACTION in step.fields.get("uses", "") and "inputs." in step.nested("with").get("ref", ""):
                return True
    return False


def check_release_caches(text: str) -> list[str]:
    """What release.yml's caches can carry, read through every local action.

    Covers each release.yml job and the local composite actions it calls,
    recursively, and on a tag the reusable workflows it calls, read with the
    caller's inputs (a call that can run on a dispatch, or one this check
    cannot read, fails). A dispatch on main saves into the default branch's
    cache scope, which every tag run restores, so no cache step saves on a
    dispatch; no rust-cache caches ~/.cargo/bin, so a restored binary cannot
    shadow a tool on PATH; a job holding a registry or publish token (or
    `contents: write`) runs no cache step; no release job restores a cache,
    on a tag or a dispatch (RELEASE_RESTORE_JOBS is empty), and no job of
    release-semver-readiness.yml restores one on any of its triggers; and a job that
    mints OIDC tokens or attests
    artifacts
    (`id-token` or `attestations: write`) restores only caches that no
    workflow in the repository saves on a dispatch-like run (any trigger but
    push, pull_request, schedule and merge_group), through the same local
    action or an overlapping key. No workflow saves the Bazel repository
    cache on a dispatch-like run at all: such runs only restore it. A
    workflow that produces what a tag run trusts (TAG_TRUSTED_WORKFLOWS),
    or that checks out a ref its inputs choose, saves no cache at all on a
    dispatch-like run. Only push and schedule runs, and a dispatch on a
    release branch (rel/** or release/**), set the CI lanes' sccache
    client to write its bucket (a client-side setting, not a credential),
    and the lanes install a sha256-pinned sccache release themselves, so no
    step exports the Actions cache token to their run steps
    (_sccache_problems).
    """
    root = REPO_ROOT
    violations: list[str] = []
    dispatch = OpenFrame(label="a dispatch", event_name="workflow_dispatch")
    tag = OpenFrame(label="a tag push", event_name="push", ref="refs/tags/v0.0.0")
    names = _job_names(text)
    scopes = {job: _permission_scopes(job_block(text, job), 4) for job in names}
    token_jobs = set(TOKEN_JOBS) | {job for job in names if scopes[job].get("contents") == "write"}
    sensitive = {
        job
        for job in names
        if scopes[job].get("id-token") == "write" or scopes[job].get("attestations") == "write"
    }

    def report(message: str) -> None:
        if message not in violations:
            violations.append(message)

    restored: list[tuple[_CacheUse, str]] = []

    def inspect(use: _CacheUse, frame: OpenFrame, token_job: bool, sensitive_job: bool) -> None:
        if token_job:
            report(f"{use.where} holds a registry or publish token and restores a cache (`{use.uses}`)")
            return
        if use.kind == "rust-cache" and str(use._with("cache-bin")).lower() != "false":
            report(f"{use.where} caches ~/.cargo/bin (`cache-bin` is not false)")
        if frame is dispatch and use.may_save():
            if use.kind == "rust-cache":
                report(f"{use.where} saves its rust-cache on a dispatch")
            else:
                saved = ", ".join(f"`{pattern}`" for _, pattern in use.key_specs()[1])
                report(f"{use.where} saves cache {saved} on a dispatch (`{use.uses}`)")
        if use.may_restore() and (frame is tag or use.job not in RELEASE_RESTORE_JOBS):
            for spec in use.key_specs()[0]:
                report(f"{use.where} restores `{spec[1]}` on {frame.label}; a release job restores no cache")
        if sensitive_job and use.may_restore():
            restored.extend((use, spec) for spec in use.key_specs()[0])

    for job in names:
        fields = parse_mapping(job_block(text, job), 4)
        if "uses" in fields:
            if job in token_jobs:
                report(f"job `{job}` holds a registry or publish token and calls a reusable workflow")
            if _may_hold(fields.get("if"), dispatch):
                report(
                    f"job `{job}` calls a reusable workflow on a dispatch, whose cache saves "
                    "this check does not read"
                )
            if not _may_hold(fields.get("if"), tag):
                continue
            called = _reusable_cache_uses(text, job, tag, root)
            if called is None:
                report(f"job `{job}` calls a reusable workflow on a tag that this check cannot read")
                continue
            for use, called_sensitive in called:
                inspect(use, tag, job in token_jobs, job in sensitive or called_sensitive)
            continue
        for frame in (dispatch, tag):
            for use in _job_cache_uses(text, DEFAULT_WORKFLOW.name, job, frame, root) or []:
                inspect(use, frame, job in token_jobs, job in sensitive)

    workflows = sorted((root / ".github" / "workflows").glob("*.y*ml"))
    sources = {path.name: path.read_text(encoding="utf-8") for path in workflows}
    # The workflow under check, which may be a mutated copy.
    sources[DEFAULT_WORKFLOW.name] = text
    for problem in _sccache_problems(root):
        report(problem)
    for trusted in TAG_TRUSTED_WORKFLOWS:
        if trusted not in sources:
            report(f"{trusted}, a workflow whose runs a tag trusts, is missing; update TAG_TRUSTED_WORKFLOWS")
    for workflow, source in sorted(sources.items()):
        triggers = _workflow_triggers(source)
        if workflow == READINESS_WORKFLOW.name:
            for trigger in sorted(triggers):
                frame = OpenFrame(
                    label=f"a {trigger} run",
                    event_name=None if trigger == "workflow_call" else trigger,
                )
                for job in _job_names(source):
                    uses = _job_cache_uses(source, workflow, job, frame, root)
                    if uses is None:
                        report(f"{workflow} job `{job}` calls a reusable workflow, whose caches this check does not read")
                    for use in uses or []:
                        for spec in use.key_specs()[0] if use.may_restore() else []:
                            report(
                                f"{workflow} {use.where} restores `{spec[1]}` on {frame.label}; "
                                "the semver measurement restores no cache"
                            )
        # release.yml's own jobs are checked on a dispatch above.
        guarded = [] if workflow == DEFAULT_WORKFLOW.name else [
            reason
            for reason, applies in (
                ("produces what a tag run trusts", workflow in TAG_TRUSTED_WORKFLOWS),
                ("checks out a ref its inputs choose", _checks_out_input_ref(source)),
            )
            if applies
        ]
        for trigger in sorted(triggers - set(TRUSTED_SAVE_TRIGGERS)):
            frame = OpenFrame(
                label=f"a {trigger} run",
                event_name=None if trigger == "workflow_call" else trigger,
            )
            for job in _job_names(source):
                for writer in _job_cache_uses(source, workflow, job, frame, root) or []:
                    if not writer.may_save():
                        continue
                    if guarded:
                        report(
                            f"{workflow} {writer.where} saves a cache on {frame.label} (`{writer.uses}`); "
                            f"a workflow that {' and '.join(guarded)} saves none on such a run"
                        )
                    for saved in writer.key_specs()[1]:
                        if _specs_overlap(BAZEL_REPOSITORY_CACHE, saved):
                            report(
                                f"{workflow} {writer.where} saves `{saved[1]}` on {frame.label}; "
                                "such runs only restore the Bazel repository cache"
                            )
                        for use, spec in restored:
                            if _specs_overlap(spec, saved):
                                report(
                                    f"{use.where} restores `{spec[1]}`, which {workflow} "
                                    f"{writer.where} saves on {frame.label}"
                                )
    return violations


WEB_SDK_PACK_MODE_ENV = "MEERKAT_WEB_WASM_PACK_MODE"


def _locked_version(crate: str) -> str | None:
    """The first version of `crate` in the checkout's Cargo.lock."""
    lines = (REPO_ROOT / "Cargo.lock").read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(lines[:-1]):
        if line == f'name = "{crate}"':
            match = re.fullmatch(r'version = "([^"]+)"', lines[index + 1])
            if match:
                return match.group(1)
    return None


def check_web_sdk_tools(text: str) -> list[str]:
    """The attesting Web SDK build downloads nothing unchecked.

    Every download in its steps is checked against a pinned sha256, and
    wasm-pack runs with `--mode no-install` (so it uses the pinned
    wasm-bindgen and wasm-opt on PATH instead of fetching its own). The
    pinned wasm-bindgen is the version Cargo.lock locks, since wasm-pack
    refuses any other: a lock bump without a pin bump fails here, not at
    release time.
    """
    violations: list[str] = []
    steps = _steps_of(text, WEB_SDK_BUILD_JOB)
    if not steps:
        return [f"job `{WEB_SDK_BUILD_JOB}` is not defined in the workflow"]
    for step in steps:
        run = step.raw_run
        downloads = len(re.findall(r"\bcurl\b", run))
        checks = run.count("sha256sum --check")
        if downloads > checks:
            violations.append(
                f"step `{step.name}` downloads {downloads} file(s) but checks {checks} sha256"
            )
    build = [step for step in steps if "release-build-web-sdk-package.sh" in step.run]
    if len(build) != 1:
        violations.append(f"job `{WEB_SDK_BUILD_JOB}` has {len(build)} steps that build the package, not one")
    elif build[0].env.get(WEB_SDK_PACK_MODE_ENV) != "no-install":
        violations.append(
            f"step `{build[0].name}` lets wasm-pack download its own wasm-bindgen and wasm-opt "
            f"(`{WEB_SDK_PACK_MODE_ENV}` is not `no-install`)"
        )
    pins = [
        match.group(1)
        for step in steps
        if (match := re.search(r'^bindgen_version="([^"]+)"$', step.raw_run, re.MULTILINE))
    ]
    locked = _locked_version("wasm-bindgen")
    if len(pins) != 1:
        violations.append(f"job `{WEB_SDK_BUILD_JOB}` pins wasm-bindgen {len(pins)} times, not once")
    elif locked is None:
        violations.append("Cargo.lock locks no wasm-bindgen")
    elif pins[0] != locked:
        violations.append(
            f"job `{WEB_SDK_BUILD_JOB}` pins wasm-bindgen {pins[0]}, but Cargo.lock locks {locked}; "
            "wasm-pack --mode no-install would fail the release"
        )
    if not any("bin/wasm-opt" in step.raw_run and "GITHUB_PATH" in step.raw_run for step in steps):
        violations.append(f"job `{WEB_SDK_BUILD_JOB}` puts no pinned wasm-opt on PATH")
    return violations


def _readiness_push(needed: str, baseline: str) -> EventContext:
    return EventContext(
        label=f"a main push with needed={needed!r} and notes baseline {baseline!r}",
        event_name="push",
        ref="refs/heads/main",
        step_outputs={"unpublished.needed": needed, f"{NOTES_STEP_ID}.{NOTES_OUTPUT}": baseline},
    )


def check_readiness_attestation(text: str) -> list[str]:
    """Only a release tree becomes release evidence (release-semver-readiness.yml).

    A post-release tree is measured against its own tag, so its green result
    says nothing about the breaks since the release before. `release_semver_gate`
    trusts the main-push attestation by tree and version alone, so the
    attestation and its upload must run for a release tree and never for a
    post-release one, keyed on the output the classifying step really writes.
    """
    block = job_block(text, READINESS_JOB)
    steps = job_steps(block)
    violations: list[str] = []

    notes = [step for step in steps if step.fields.get("id") == NOTES_STEP_ID]
    if len(notes) != 1:
        violations.append(
            f"job `{READINESS_JOB}` has {len(notes)} steps with `id: {NOTES_STEP_ID}`; "
            "exactly one must classify the measured notes"
        )
    else:
        written = notes[0].written_outputs()
        if NOTES_OUTPUT not in written:
            violations.append(
                f"step `{notes[0].name}` writes {sorted(written) or 'no outputs'} to "
                f"$GITHUB_OUTPUT, not `{NOTES_OUTPUT}`, which the attestation is gated on"
            )
        if not step_runs(notes[0], _readiness_push("true", "published")):
            violations.append(f"step `{notes[0].name}` does not run when a measurement is needed")

    attestation = [step for step in steps if "attestation.json" in step.run]
    upload = [
        step
        for step in steps
        if "upload-artifact" in step.fields.get("uses", "")
        and EVIDENCE_ARTIFACT_PREFIX in step.fields.get("with", "")
    ]
    if not attestation:
        violations.append(f"job `{READINESS_JOB}` has no step that writes attestation.json")
    if not upload:
        violations.append(
            f"job `{READINESS_JOB}` has no step that uploads the "
            f"`{EVIDENCE_ARTIFACT_PREFIX}<tree>` artifact"
        )
    release_tree = _readiness_push("true", "published")
    post_release = _readiness_push("true", "workspace-version")
    not_needed = _readiness_push("false", "published")
    for step in attestation + upload:
        if not step_runs(step, release_tree):
            violations.append(f"step `{step.name}` does not run on {release_tree.label}")
        for context in (post_release, not_needed):
            if step_runs(step, context):
                violations.append(f"step `{step.name}` also runs on {context.label}")
    return violations


# The BuildBuddy command that builds the Intel macOS release binaries, the
# hosted job that builds them on the GitHub-hosted backend, and the script
# that runs and inspects them on Apple silicon.
BUILDBUDDY_MACOS_X86_COMMAND = "release-build-macos-x86"
HOSTED_MACOS_X86_JOB = "build_binaries_macos_x86_cross"
MACOS_X86_CHECK_SCRIPT = "scripts/check-macos-x86-release-binary"
BUILDBUDDY_RELEASE_SCRIPT = "scripts/buildbuddy-bazel-poc"
FULL_BUILD_GATE_JOB = "build_binaries_gate"


def _release_backend_contexts() -> dict[str, list[EventContext]]:
    """Tag pushes and prebuild dispatches on each release backend: BuildBuddy
    for the owner while MEERKAT_RELEASE_BUILDBUDDY is true or 1 (a prebuild
    names it as its release_backend), GitHub-hosted otherwise."""
    outputs = {
        f"{PREBUILD_LOOKUP_JOB}.run_id": "",
        f"{PREBUILD_LOOKUP_JOB}.run_attempt": "",
        f"{CI_GREEN_JOB}.{ATTESTATION_SCHEMA_OUTPUT}": "4",
        f"{CI_GREEN_JOB}.{COVERS_OUTPUT}": "true",
        f"{CI_GREEN_JOB}.prebuild_tag": "v0.0.0",
    }
    skipped = {"release_validate_gate": "skipped", SEMVER_GATE_JOB: "skipped", PREBUILD_LOOKUP_JOB: "skipped"}

    def tag(label: str, actor: str, flag: str) -> EventContext:
        return EventContext(
            label=label,
            event_name="push",
            actor=actor,
            variables={"MEERKAT_RELEASE_BUILDBUDDY": flag} if flag else {},
            job_outputs=outputs,
        )

    def prebuild(label: str, actor: str, backend: str) -> EventContext:
        return EventContext(
            label=label,
            event_name="workflow_dispatch",
            ref="refs/heads/main",
            actor=actor,
            inputs={PREBUILD_INPUT: "true", "release_backend": backend},
            job_results=skipped,
            job_outputs=outputs,
        )

    return {
        "buildbuddy": [
            tag("the owner's tag push with MEERKAT_RELEASE_BUILDBUDDY true", "lukacf", "true"),
            tag("the owner's tag push with MEERKAT_RELEASE_BUILDBUDDY 1", "lukacf", "1"),
            prebuild("the owner's prebuild dispatch on BuildBuddy", "lukacf", "buildbuddy"),
        ],
        "github-hosted": [
            tag("a tag push by another actor", "release-bot", "true"),
            tag("the owner's tag push with MEERKAT_RELEASE_BUILDBUDDY unset", "lukacf", ""),
            prebuild("the owner's prebuild dispatch on the GitHub-hosted backend", "lukacf", "github-hosted"),
        ],
    }


def _version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def check_buildbuddy_macos_x86(text: str) -> list[str]:
    """Intel macOS release binaries build on BuildBuddy when it is selected.

    On the BuildBuddy release backend (the owner's tag push while
    MEERKAT_RELEASE_BUILDBUDDY is true or 1, the owner's prebuild dispatch
    with release_backend=buildbuddy) the x86_64-apple-darwin archives come
    from one job running scripts/buildbuddy-bazel-poc's
    `release-build-macos-x86` command, which cross-compiles them on the
    Apple-silicon executors for a minimum macOS version no newer than
    scripts/check-macos-x86-release-binary accepts. The job names, stamps and
    attests its archives as every release build job does, a macOS runner job
    runs and inspects them with that script, the binary build gate requires
    both, and no hosted Intel macOS build job runs. Neither the critical
    gate, the critical publisher nor the prebuild gate waits for them: the
    critical Linux and macOS arm64 archives publish first, and Intel macOS
    trails with Windows. On the GitHub-hosted backend the hosted cross-build
    builds them and the BuildBuddy job does not run.
    """
    violations: list[str] = []
    names = _job_names(text)
    for job in (HOSTED_MACOS_X86_JOB, FULL_BUILD_GATE_JOB, "build_binaries_critical_gate", CRITICAL_PUBLISH_JOB):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]
    builders = [
        job
        for job in names
        if f"BUILDBUDDY_BAZEL_COMMAND: {BUILDBUDDY_MACOS_X86_COMMAND}" in "\n".join(job_block(text, job))
    ]
    if len(builders) != 1:
        return [
            f"{len(builders)} jobs build the Intel macOS release binaries with BuildBuddy "
            f"(`BUILDBUDDY_BAZEL_COMMAND: {BUILDBUDDY_MACOS_X86_COMMAND}`); expected exactly one"
        ]
    builder = builders[0]
    builder_text = "\n".join(job_block(text, builder))
    builder_steps = job_steps(job_block(text, builder))
    if not any(BUILDBUDDY_RELEASE_SCRIPT in step.run for step in builder_steps):
        violations.append(f"job `{builder}` does not run `{BUILDBUDDY_RELEASE_SCRIPT}`")
    if "x86_64-apple-darwin" not in builder_text or 'artifact_name="${bin}-${VERSION}-${TARGET}.' not in builder_text:
        violations.append(
            f"job `{builder}` must package `<binary>-<version>-x86_64-apple-darwin.tar.gz`, "
            "the names the Intel macOS assets have"
        )
    if not any(".source-commit" in step.run for step in builder_steps) or not any(
        "actions/attest-build-provenance" in step.fields.get("uses", "") for step in builder_steps
    ):
        violations.append(f"job `{builder}` must stamp and attest its archives as every release build job does")
    uploads = [step for step in builder_steps if "actions/upload-artifact" in step.fields.get("uses", "")]
    if len(uploads) != 1 or not uploads[0].nested("with").get("name", "").startswith("meerkat-x86_64-apple-darwin"):
        violations.append(
            f"job `{builder}` must upload one `meerkat-x86_64-apple-darwin*` artifact, which the publishers download"
        )

    verifiers = [
        job
        for job in names
        if builder in _job_needs(text, job)
        and parse_mapping(job_block(text, job), 4).get("runs-on", "").strip().startswith("macos-")
        and any(MACOS_X86_CHECK_SCRIPT.split("/")[-1] in step.run for step in job_steps(job_block(text, job)))
    ]
    if len(verifiers) != 1:
        violations.append(
            f"{len(verifiers)} macOS runner jobs run `{MACOS_X86_CHECK_SCRIPT}` on job `{builder}`'s archives; "
            "expected exactly one"
        )
        return violations
    verifier = verifiers[0]

    contexts = _release_backend_contexts()
    for context in contexts["buildbuddy"]:
        for job in (builder, verifier):
            if not _job_runs(text, job, context):
                violations.append(f"job `{job}` does not run on {context.label}")
        if _job_runs(text, HOSTED_MACOS_X86_JOB, context):
            violations.append(
                f"job `{HOSTED_MACOS_X86_JOB}` runs on {context.label}; "
                "Intel macOS builds on the BuildBuddy lane there"
            )
        for job in names:
            if job in (builder, HOSTED_MACOS_X86_JOB):
                continue
            block = "\n".join(job_block(text, job))
            if "--target x86_64-apple-darwin" in block and _job_runs(text, job, context):
                violations.append(f"job `{job}` builds Intel macOS binaries on {context.label}")
    for context in contexts["github-hosted"]:
        if not _job_runs(text, HOSTED_MACOS_X86_JOB, context):
            violations.append(f"job `{HOSTED_MACOS_X86_JOB}` does not run on {context.label}")
        if _job_runs(text, builder, context):
            violations.append(f"job `{builder}` runs on {context.label}, which builds on GitHub-hosted runners")

    # The binary build gate requires the lane of the selected backend.
    gate_needs = _job_needs(text, FULL_BUILD_GATE_JOB)
    for job in (builder, verifier, HOSTED_MACOS_X86_JOB):
        if job not in gate_needs:
            violations.append(f"job `{FULL_BUILD_GATE_JOB}` does not need `{job}`")
    gate_steps = [step for step in job_steps(job_block(text, FULL_BUILD_GATE_JOB)) if "bb_selected" in step.run]
    if len(gate_steps) != 1:
        violations.append(f"job `{FULL_BUILD_GATE_JOB}` has no single step that checks the selected backend")
    else:
        common = {
            "build_binaries_windows_cross": "success",
            "verify_windows_binaries": "success",
            PREBUILD_LOOKUP_JOB: "success",
        }
        # verify_critical_native_binaries runs the BuildBuddy lane's Linux
        # aarch64 and macOS arm64 binaries: it succeeds on that lane and is
        # skipped with it (check_binary_registrations holds the gate to it).
        buildbuddy_ok = {
            **common,
            "build_binaries": "skipped",
            "build_binaries_buildbuddy": "success",
            "verify_critical_native_binaries": "success",
            HOSTED_MACOS_X86_JOB: "skipped",
            builder: "success",
            verifier: "success",
        }
        hosted_ok = {
            **common,
            "build_binaries": "success",
            "build_binaries_buildbuddy": "skipped",
            "verify_critical_native_binaries": "skipped",
            HOSTED_MACOS_X86_JOB: "success",
            builder: "skipped",
            verifier: "skipped",
        }
        bb_tag, hosted_tag = contexts["buildbuddy"][0], contexts["github-hosted"][0]
        cases = [
            (bb_tag, buildbuddy_ok, True, "the BuildBuddy Intel macOS lane built and verified"),
            (bb_tag, {**buildbuddy_ok, verifier: "failure"}, False, "the Intel macOS verification failed"),
            (bb_tag, {**buildbuddy_ok, builder: "failure"}, False, "the BuildBuddy Intel macOS build failed"),
            (
                bb_tag,
                {**buildbuddy_ok, builder: "skipped", verifier: "skipped", HOSTED_MACOS_X86_JOB: "success"},
                False,
                "only the hosted Intel macOS build ran",
            ),
            (hosted_tag, hosted_ok, True, "the hosted Intel macOS build ran"),
            (hosted_tag, {**hosted_ok, HOSTED_MACOS_X86_JOB: "failure"}, False, "the hosted Intel macOS build failed"),
        ]
        for context, results, accepted, label in cases:
            run = EventContext(**{**context.__dict__, "label": f"{context.label} where {label}", "job_results": results})
            status, output = _run_gate_script(gate_steps[0], run)
            if (status == 0) != accepted:
                violations.append(
                    f"step `{gate_steps[0].name}` {'refuses' if accepted else 'accepts'} {run.label}: "
                    + " | ".join(line for line in output.splitlines() if line.strip())[:300]
                )

    # The critical archives publish without waiting for Intel macOS.
    needs = {job: _job_needs(text, job) for job in names}

    def closure(job: str) -> set[str]:
        seen: set[str] = set()
        frontier = list(needs.get(job, []))
        while frontier:
            upstream = frontier.pop()
            if upstream in seen or upstream not in needs:
                continue
            seen.add(upstream)
            frontier.extend(needs[upstream])
        return seen

    for job in ("build_binaries_critical_gate", CRITICAL_PUBLISH_JOB, PREBUILD_GATE_JOB):
        waits = sorted({builder, verifier} & closure(job))
        if waits:
            violations.append(
                f"job `{job}` waits for {', '.join(f'`{upstream}`' for upstream in waits)}; "
                "Intel macOS trails the critical archives"
            )

    # The BuildBuddy command targets a macOS version every supported Intel
    # Mac runs, as the inspection script requires.
    try:
        lane = (REPO_ROOT / BUILDBUDDY_RELEASE_SCRIPT).read_text(encoding="utf-8")
        check = (REPO_ROOT / MACOS_X86_CHECK_SCRIPT).read_text(encoding="utf-8")
    except OSError as error:
        violations.append(f"cannot read the Intel macOS lane's scripts: {error}")
        return violations
    case = re.search(rf"(?ms)^  {re.escape(BUILDBUDDY_MACOS_X86_COMMAND)}\)\n(.*?)^    ;;", lane)
    bound = re.search(r'MEERKAT_MACOS_X86_MAX_MINOS:-([0-9.]+)\}', check)
    minimum = re.search(r"--macos_minimum_os=([0-9.]+)", case.group(1)) if case else None
    if case is None or bound is None or minimum is None:
        violations.append(
            f"`{BUILDBUDDY_RELEASE_SCRIPT}` {BUILDBUDDY_MACOS_X86_COMMAND} must set `--macos_minimum_os` "
            f"(otherwise the launcher's shared macOS minimum applies), no newer than `{MACOS_X86_CHECK_SCRIPT}` accepts"
        )
    elif _version_tuple(minimum.group(1)) > _version_tuple(bound.group(1)):
        violations.append(
            f"`{BUILDBUDDY_RELEASE_SCRIPT}` {BUILDBUDDY_MACOS_X86_COMMAND} targets macOS {minimum.group(1)}, "
            f"newer than the {bound.group(1)} `{MACOS_X86_CHECK_SCRIPT}` accepts"
        )
    if case is not None:
        violations.extend(_check_macos_x86_tree_refusal(text, builder, builder_steps, lane, check, case))
    return violations


# The step of the BuildBuddy Intel macOS job that refuses, before anything
# builds, a release tree whose launcher would target a newer macOS than the
# inspection accepts (an older tag that an asset recovery checks out).
MACOS_X86_TREE_STEP = "Refuse a release tree that builds Intel macOS for a newer macOS than the release accepts"


def _check_macos_x86_tree_refusal(
    text: str, builder: str, steps: list[Step], lane: str, check: str, case: re.Match[str]
) -> list[str]:
    """An asset recovery runs main's workflow on an existing tag's tree, so
    the BuildBuddy Intel macOS job runs that tag's launcher: one cut before
    the launcher pinned the Intel minimum builds for its shared minimum
    (13.0), which the inspection after the build refuses. The job must refuse
    such a tree before it builds, naming the GitHub-hosted backend that
    recovers the tag, and build the release tree's own launcher. The step
    runs, verbatim, against this tree's launcher and three older shapes: no
    minimum in the Intel command, a minimum newer than the inspection
    accepts, and no Intel command at all."""
    names = [step.name for step in steps]
    if MACOS_X86_TREE_STEP not in names:
        return [
            f"job `{builder}` has no step `{MACOS_X86_TREE_STEP}`: an asset recovery of a tag whose launcher builds "
            "Intel macOS for macOS 13.0 fails only after the build, in the inspection, without naming the "
            "GitHub-hosted backend that recovers it"
        ]
    index = names.index(MACOS_X86_TREE_STEP)
    step = steps[index]
    violations: list[str] = []
    builds = [position for position, candidate in enumerate(steps) if BUILDBUDDY_RELEASE_SCRIPT in candidate.run]
    if builds and index > builds[0]:
        violations.append(f"job `{builder}` runs `{MACOS_X86_TREE_STEP}` after it builds")
    tooling = [candidate for candidate in steps if candidate.nested("with").get("path") == ".release-tooling"]
    if not tooling or MACOS_X86_CHECK_SCRIPT not in "\n".join(tooling[0].lines):
        violations.append(
            f"job `{builder}` must check out `{MACOS_X86_CHECK_SCRIPT}` with its release tooling, whose minimum "
            f"`{MACOS_X86_TREE_STEP}` reads"
        )
    body = case.group(1)
    without_minimum = re.sub(r" --macos_minimum_os=[0-9.]+", "", body)
    newer = re.sub(r"--macos_minimum_os=[0-9.]+", "--macos_minimum_os=12.0", body)
    start, end = case.span(1)
    launchers = (
        ("this tree's launcher", lane, True),
        ("an older tag's launcher, whose Intel command sets no minimum", lane[:start] + without_minimum + lane[end:], False),
        ("a launcher whose Intel minimum is newer than the inspection accepts", lane[:start] + newer + lane[end:], False),
        ("a launcher without the Intel command", lane[: case.start()] + lane[case.end() :].split("\n", 1)[1], False),
    )
    recovery = EventContext(
        label="the owner's BuildBuddy asset recovery of an existing tag",
        event_name="workflow_dispatch",
        ref="refs/heads/main",
        actor="lukacf",
        inputs={"release_tag": "v0.0.0", "publish_release_assets_only": "true", "release_backend": "buildbuddy"},
        job_outputs={f"{CI_GREEN_JOB}.prebuild_tag": ""},
    )
    env = {key: render_strict(value, recovery) for key, value in step.env.items()}
    for label, launcher, builds_it in launchers:
        with tempfile.TemporaryDirectory(prefix="release-macos-x86-tree-") as scratch:
            Path(scratch, "scripts").mkdir()
            Path(scratch, BUILDBUDDY_RELEASE_SCRIPT).write_text(launcher, encoding="utf-8")
            Path(scratch, ".release-tooling", "scripts").mkdir(parents=True)
            Path(scratch, ".release-tooling", MACOS_X86_CHECK_SCRIPT).write_text(check, encoding="utf-8")
            result = subprocess.run(
                ["bash", "-c", render_strict(step.raw_run, recovery)],
                cwd=scratch,
                env={**_runner_env(recovery), **env},
                capture_output=True,
                text=True,
                check=False,
            )
        output = " | ".join(line for line in (result.stdout + result.stderr).splitlines() if line.strip())
        if builds_it and result.returncode != 0:
            violations.append(f"step `{step.name}` refuses {label}: {output[:300]}")
        if not builds_it and (result.returncode == 0 or "github-hosted" not in output):
            violations.append(
                f"step `{step.name}` does not refuse {label} with the GitHub-hosted backend's name "
                f"(exit {result.returncode}): {output[:300]}"
            )
    return violations


REGISTRATION_CHECK_SCRIPT = "scripts/check-release-binary-registrations"
BUILDBUDDY_BUILD_JOB = "build_binaries_buildbuddy"
CRITICAL_GATE_JOB = "build_binaries_critical_gate"
# Targets the BuildBuddy lane packages on a runner that cannot run them.
NATIVE_RUN_TARGETS = ("aarch64-unknown-linux-gnu", "aarch64-apple-darwin")
# Jobs that build, receive or publish a release binary on a runner that runs
# it (or, for the BuildBuddy build job and the critical publisher, at least
# one of its targets): each asks the binary for its registrations.
REGISTRATION_CHECK_JOBS = (
    "build_binaries",
    BUILDBUDDY_BUILD_JOB,
    HOSTED_MACOS_X86_JOB,
    "verify_windows_binaries",
    "verify_macos_x86_binaries",
    CRITICAL_PUBLISH_JOB,
)


def check_binary_registrations(text: str) -> list[str]:
    """No release binary is published without having been asked for its
    link-time registrations.

    A linker that leaves the registration constructors out of the table
    process start runs still produces a working binary, which reports no
    capabilities and carries no built-in skill (the Linux x86_64 BuildBuddy
    archives through 0.9.14). scripts/check-release-binary-registrations asks
    a built binary and compares its answer with the source. Every job that
    builds, receives or publishes a release binary on a runner that runs it
    runs that script; the critical publisher runs it on the archives it is
    about to publish, whichever run built them. The BuildBuddy lane packages
    its Linux aarch64 and macOS arm64 binaries on a runner that cannot run
    them, so exactly one bounded job runs those two targets on runners of
    their own from that lane's artifacts, and both build gates require it
    whenever that lane built the archives: the critical gate, which the
    critical publisher waits for, and the full gate, which is all the
    trailing publisher waits for while it publishes every archive the
    release still lacks, the critical ones included.
    """
    violations: list[str] = []
    names = _job_names(text)
    script = REGISTRATION_CHECK_SCRIPT.split("/")[-1]
    for job in (*REGISTRATION_CHECK_JOBS, CRITICAL_GATE_JOB, FULL_BUILD_GATE_JOB):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]
    for job in REGISTRATION_CHECK_JOBS:
        if not any(script in step.run for step in job_steps(job_block(text, job))):
            violations.append(f"job `{job}` does not run `{REGISTRATION_CHECK_SCRIPT}` on its binaries")

    native = [
        job
        for job in names
        if BUILDBUDDY_BUILD_JOB in _job_needs(text, job)
        and all(target in "\n".join(job_block(text, job)) for target in NATIVE_RUN_TARGETS)
        and any(
            script in step.run and "--if-runnable-target" not in step.run
            for step in job_steps(job_block(text, job))
        )
    ]
    if len(native) != 1:
        violations.append(
            f"{len(native)} jobs run `{REGISTRATION_CHECK_SCRIPT}` on job `{BUILDBUDDY_BUILD_JOB}`'s "
            f"{' and '.join(NATIVE_RUN_TARGETS)} archives on runners of those targets; expected exactly one"
        )
        return violations
    verifier = native[0]
    verifier_block = job_block(text, verifier)
    if not parse_mapping(verifier_block, 4).get("timeout-minutes", "").strip():
        violations.append(f"job `{verifier}` has no `timeout-minutes` bound")
    if "matrix.runs-on" not in parse_mapping(verifier_block, 4).get("runs-on", ""):
        violations.append(f"job `{verifier}` must run each target on the runner its matrix names for it")
    result = f"needs.{verifier}.result"
    for gate in (CRITICAL_GATE_JOB, FULL_BUILD_GATE_JOB):
        if verifier not in _job_needs(text, gate):
            violations.append(
                f"job `{gate}` does not wait for `{verifier}`, so the BuildBuddy lane's "
                f"{' and '.join(NATIVE_RUN_TARGETS)} archives could publish without having run"
            )
            continue
        gate_run = "\n".join(step.run for step in job_steps(job_block(text, gate)))
        variables = re.findall(r'(\w+)="\$\{\{ ' + re.escape(result) + r' \}\}"', gate_run)
        if not any(f'"${{{variable}}}" == "success"' in gate_run for variable in variables):
            violations.append(
                f"job `{gate}` does not require `{result}` to be `success` when the "
                "BuildBuddy lane built the archives"
            )
    return violations


ARCHIVE_SHAPE_SCRIPT = "scripts/check-release-archive-shape"
ARCHIVE_PACK_SCRIPT = "scripts/release-pack-archive"
WINDOWS_CROSS_JOB = "build_binaries_windows_cross"
WINDOWS_CROSS_ACTION = ".github/actions/build-windows-cross/action.yml"
# Build jobs whose packing step can run on a macOS runner (one by its
# matrix, one always).
MACOS_PACKING_JOBS = ("build_binaries", HOSTED_MACOS_X86_JOB)
# A line that writes an archive: tar creating one (a short option cluster
# with `c`, with or without its dash, or `--create`; under any of tar's
# names), zip, 7z adding, Python's zipfile, or the packing script.
TAR_CREATES = re.compile(
    r"(?<![\w./-])(?:bsd|g|gnu)?tar\s+(?:[cfvzjJaphkmoPsSwW]*c[cfvzjJaphkmoPsSwW]*(?=\s|$)"
    r"|(?:\S+\s+)*?(?:-(?!-)[A-Za-z]*c[A-Za-z]*(?=\s|$)|--create\b))"
)
ARCHIVE_WRITERS = re.compile(
    r"(?<![\w./-])zip\s+(?![\])};|&])\S|(?<![\w./-])7z\s+a\b|zipfile\.ZipFile\(|"
    + re.escape(ARCHIVE_PACK_SCRIPT.split("/")[-1])
)
ARCHIVE_CONSUMERS = ("actions/attest-build-provenance", "actions/upload-artifact")


def _writes_archive(line: str) -> bool:
    """Whether a line names a command that writes an archive. The two rules
    that ask it read every line of a script and step over none: what writes
    an archive after a read (_shape_check_faults), and which steps of a job
    pack. A comment that names such a command counts there too. It does not
    count as the packing a script must do: that is asked of a line that does
    not start with `#` (_shape_check_faults)."""
    return bool(TAR_CREATES.search(line) or ARCHIVE_WRITERS.search(line))


# What a step's script must start with for a failed command to stop it
# whatever follows that command.
STRICT_MODE = "set -euo pipefail"
# The read of one archive as a build job runs it: the bare command, with
# nothing before `python3` and nothing after the archive argument. An
# operator, an `if`, an `echo` or a pipe around it would lose its failure or
# run nothing.
BARE_ARCHIVE_READ = re.compile(
    r"python3 (?:[A-Za-z0-9_./-]*"
    + re.escape(ARCHIVE_SHAPE_SCRIPT.split("/")[-1])
    + r'|"\$\{SHAPE_CHECK\}") "[^"\s]+"'
)


def _comment_lines(lines: list[str]) -> list[bool]:
    """For each line of a script, whether the rules that step over comments
    take it for a comment line: it starts with `#`, and the line before it
    is not continued. These rules read a script line by line and join
    nothing (_code_lines). For them a line is continued when it ends in a
    backslash and is no comment line itself: a comment line continues
    nothing, so a second line that starts with `#` after it is a comment
    line too, and right after a continued line a line that starts with `#`
    is read as the rest of that line, its own backslash continuing it in
    turn: bash joins the two before it looks for a comment. The helper reads
    a line's first character and the line before it, and nothing else of
    the script. Where a line it reads as joined holds a comment for bash
    after all, the line is still read whole: there the rules may judge words
    bash does not run. The two readers that join lines do not ask it: they
    join every line that ends in a backslash (_script_commands,
    _logical_command)."""
    comments: list[bool] = []
    continued = False
    for line in lines:
        comment = line.lstrip().startswith("#") and not continued
        comments.append(comment)
        continued = line.rstrip().endswith("\\") and not comment
    return comments


def _code_lines(lines: list[str]) -> list[tuple[int, str]]:
    """The lines of a script that _comment_lines does not take for comment
    lines, each with its index. The rules that read these are the ones whose
    words also stand in the workflow's comments: what names the read, a tar
    command of a runner's own, and a script from outside the workflow's
    checkout. The rules that read a name or count what writes an archive
    step over no line."""
    return [
        (index, line)
        for (index, line), comment in zip(enumerate(lines), _comment_lines(lines))
        if not comment
    ]


def _logical_command(lines: list[str], index: int) -> str:
    """The command line `index` is part of, as one line: the lines a trailing
    backslash joins it to, before and after. Every line that ends in a
    backslash is joined to the line after it, a line that starts with `#`
    too: read by lines, a script does not say whether bash takes such a line
    for a comment, so a read written right after one is not taken for the
    bare read."""
    first = index
    while first > 0 and lines[first - 1].rstrip().endswith("\\"):
        first -= 1
    last = index
    while last + 1 < len(lines) and lines[last].rstrip().endswith("\\"):
        last += 1
    return " ".join(line.strip().removesuffix("\\").strip() for line in lines[first : last + 1])


def _archive_read_lines(lines: list[str]) -> list[int]:
    """The lines of a packing script that name the archive check as a
    command. A comment or an `env` entry that names it runs nothing."""
    script = ARCHIVE_SHAPE_SCRIPT.split("/")[-1]
    return [
        index
        for index, line in _code_lines(lines)
        if (script in line or "${SHAPE_CHECK}" in line)
        and not re.match(r"\s*[A-Za-z_][A-Za-z0-9_]*:\s", line)
    ]


def _shape_check_faults(lines: list[str], where: str) -> list[str]:
    """What is wrong with one packing script's lines: every line that writes
    an archive must be followed by the shape check, with no loop ending in
    between (a check after the loop that packs reads one archive, not each),
    and none may follow the last check. The lines that write an archive are
    counted on every line, a comment included (_writes_archive), and one of
    them at least is a line that does not start with `#`: a script that
    names its packing commands only on such lines packs no archive. A line
    that only names the check's script (a comment line, an `env` entry) runs
    nothing and is no check, and each line that does name it as a command is
    the bare read (BARE_ARCHIVE_READ)."""
    writers = [index for index, line in enumerate(lines) if _writes_archive(line)]
    checks = _archive_read_lines(lines)
    faults = [
        f"{where} runs `{ARCHIVE_SHAPE_SCRIPT}` in a line that is not the bare command "
        f"(`{_logical_command(lines, index)}`): the read is `python3 <the script> \"<the archive>\"` and "
        "nothing else on its line, so that its failure fails the step"
        for index in checks
        if not BARE_ARCHIVE_READ.fullmatch(_logical_command(lines, index))
    ]
    if all(lines[index].lstrip().startswith("#") for index in writers):
        return faults + [
            f"{where} packs no archive"
            + (
                ": it names a packing command only on a line that starts with `#`, and such a line is not the "
                "packing a script must do"
                if writers
                else ""
            )
        ]
    if not checks:
        return [f"{where} does not run `{ARCHIVE_SHAPE_SCRIPT}` on each archive after it is packed"]
    if max(writers) > max(checks):
        return faults + [
            f"{where} writes an archive after `{ARCHIVE_SHAPE_SCRIPT}` has read it; the rule reads every line, so "
            "a comment after the read that names a packing command counts as one, and is reworded"
        ]
    for writer in writers:
        check = min(index for index in checks if index > writer)
        if any(re.match(r"\s*done\b", line) for line in lines[writer + 1 : check]):
            return faults + [
                f"{where} runs `{ARCHIVE_SHAPE_SCRIPT}` after the loop that packs has ended, "
                "so not on each archive"
            ]
    return faults


ACTION_STEP = re.compile(r"^(\s*)- ")


def _action_read_step_faults(lines: list[str], where: str) -> list[str]:
    """What is wrong with the composite action step that reads the archives:
    its script starts with the strict mode line, and the step does not
    continue on error."""
    faults: list[str] = []
    for index in _archive_read_lines(lines):
        start = next((i for i in range(index, -1, -1) if ACTION_STEP.match(lines[i])), None)
        run = None
        if start is not None:
            run = next((i for i in range(start, index) if re.match(r"\s*(?:- )?run:\s*[|>][+-]?\s*$", lines[i])), None)
        if start is None or run is None:
            faults.append(f"{where} runs `{ARCHIVE_SHAPE_SCRIPT}` outside a step's `run:` block")
            continue
        name = next(
            (match.group(1).strip() for match in (re.match(r"\s*(?:- )?name:(.*)$", line) for line in lines[start:run]) if match),
            "<unnamed step>",
        )
        if _script_commands("\n".join(lines[run + 1 : index + 1]))[:1] != [STRICT_MODE]:
            faults.append(
                f"{where} step `{name}` does not start with `{STRICT_MODE}`: a failed read must stop the step "
                "whatever follows it"
            )
        keys = _indent(lines[start]) + 2
        end = next(
            (i for i in range(start + 1, len(lines)) if ACTION_STEP.match(lines[i]) and _indent(lines[i]) <= _indent(lines[start])),
            len(lines),
        )
        # The dash line holds the step's first key, two columns in.
        first = " " * keys + lines[start].lstrip()[2:]
        if any(
            _indent(line) == keys and line.strip().startswith("continue-on-error:")
            for line in [first, *lines[start + 1 : end]]
        ):
            faults.append(
                f"{where} step `{name}` sets `continue-on-error`: a refused archive must fail the step, or the "
                "caller stamps, attests and uploads it"
            )
    return faults


# The path a release job gives its checkout of the workflow's own commit,
# which it runs its checks from; most jobs make that checkout sparse.
TOOLING_CHECKOUT = ".release-tooling"
ARCHIVE_SHAPE_READER = re.compile(r'^SDK_ARCHIVE_READER = Path\("([^"]+)"\)$', re.MULTILINE)


def _archive_shape_reader() -> str | None:
    """The SDK reader scripts/check-release-archive-shape loads, as the
    script itself names it (relative to the repository root)."""
    try:
        source = (REPO_ROOT / ARCHIVE_SHAPE_SCRIPT).read_text(encoding="utf-8")
    except OSError:
        return None
    match = ARCHIVE_SHAPE_READER.search(source)
    return match.group(1) if match else None


def _tooling_checkout_faults(job: str, steps: list[Step], needed: list[str]) -> list[str]:
    """What the job's checkout of the workflow's own commit lacks: it must
    hold every file of `needed`, whole or by naming each in its sparse list.
    A packing step that calls a script its sparse checkout left out fails
    only at the release, after the build."""
    tooling = [step for step in steps if step.nested("with").get("path") == TOOLING_CHECKOUT]
    if len(tooling) != 1:
        return [f"job `{job}` has {len(tooling)} checkouts at `{TOOLING_CHECKOUT}`; expected exactly one"]
    sparse = tooling[0].nested("with").get("sparse-checkout")
    if sparse is None:
        return []
    listed = sparse.split()
    return [
        f"job `{job}` does not check out `{path}` with its release tooling (`{TOOLING_CHECKOUT}`), "
        "which its packing step needs"
        for path in needed
        if path not in listed
    ]


# The two jobs that put archives on the release.
ARCHIVE_PUBLISH_JOBS = (CRITICAL_PUBLISH_JOB, ASSET_PUBLISH_JOB)
# How a release upload names archives so that the read before it can be held
# to the same files: every `.tar.gz` or `.zip` of one directory, which the
# release action and the shell expand alike.
ARCHIVE_UPLOAD_PATTERN = re.compile(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*/\*\.(?:tar\.gz|zip)")
ARCHIVE_EXTENSIONS = ("gz", "zip")
# What lets a step run after an earlier step of its job failed.
STATUS_FUNCTIONS = ("always()", "failure()", "cancelled()")
# The one job that attaches with `gh release upload` (the semver baseline, a
# `.tar.zst`); archives go up through the release action.
GH_UPLOAD_JOBS = (SEMVER_BASELINE_ATTACH_JOB,)
# The `gh release` subcommands the workflow runs: the two that read a
# release, and the baseline's upload. Any other (`create` with files, `edit`,
# `delete-asset`) can put or change a file on the release outside the step
# the read is held to. `list` reads too and is taken, though no step runs it.
GH_RELEASE_COMMAND = re.compile(r"\bgh\s+release\s+([A-Za-z-]+)")
GH_RELEASE_READS = ("download", "view")
GH_RELEASE_READ_ONLY = (*GH_RELEASE_READS, "list")
# What a publisher's steps may use: its checkout, the downloads of the
# archives, and the release action, which the read is held to.
PUBLISHER_ACTIONS = ("actions/checkout", "actions/download-artifact", GH_RELEASE_ACTION)
# The options of the checkout a publisher's read runs from: how much history,
# no stored credential, a sparse list, and a `ref` that names the workflow's
# own commit. Any other (another repository, a path, submodules, a token)
# changes whose files stand where the read runs.
PUBLISHER_CHECKOUT_OPTIONS = ("fetch-depth", "persist-credentials", "ref", "sparse-checkout", "sparse-checkout-cone-mode")
# Names that change what the shell or the interpreter of a read runs before
# the read: bash sources the file `BASH_ENV` names when it starts, takes a
# function from a `BASH_FUNC_<name>%%` variable (one named `python3` stands
# in for the interpreter) and its options from `SHELLOPTS` and `BASHOPTS`
# (`noexec` reads a script and runs nothing); Python takes its modules and
# its start from the `PYTHON*` variables; and the loader takes libraries
# from the `LD_*` and `DYLD_*` variables.
READ_ENVIRONMENT = re.compile(
    r"\b(BASH_ENV|BASHOPTS|SHELLOPTS|PYTHON[A-Z]+|LD_[A-Z_]+|DYLD_[A-Z_]+)\b|\b(BASH_FUNC_\w*)"
)
# What a publisher's steps leave as the runner made it: the search path, and
# the files the runner takes later steps' environment and search path from.
# A directory put first on the path can hold another `python3`.
PUBLISHER_ENVIRONMENT = re.compile(r"\b(GITHUB_ENV|GITHUB_PATH)\b|(?<![\w${])(PATH)\s*[:=]")
# The keys of a publisher's job. A list of the names to refuse would grow
# with every key that changes what the read runs or runs in (a container, a
# service, a matrix, a job-level `env`), so the keys a publisher may set are
# the ones named here; `continue-on-error` and `defaults` have rules of their
# own.
PUBLISHER_JOB_KEYS = (
    "name",
    "needs",
    "if",
    "runs-on",
    "permissions",
    "steps",
    "timeout-minutes",
    "concurrency",
    "environment",
    "outputs",
)
PUBLISHER_JOB_KEYS_RULED_ELSEWHERE = ("continue-on-error", "defaults")
# The keys of a publisher's step that uses an action. An `env` there is in
# the action's own process: node takes options from its environment, so the
# checkout the read's script comes from can fetch another tree, and the
# upload can name other files. A list of the names to refuse would grow with
# every such option, so the keys such a step may set are the ones named
# here.
PUBLISHER_ACTION_STEP_KEYS = ("name", "if", "uses", "with")
# The label a publisher runs under: the one that is there, that of an Ubuntu
# image GitHub hosts, whose `python3` the read runs. `ubuntu-latest` is
# another image after each move, so a publisher moved to another image
# changes this label in the same change. The check reads the label, not the
# runners the repository has registered.
PUBLISHER_RUNNER = "ubuntu-24.04"
# The names under the workflow's own `env`: each is in the environment of
# every job, the publishers' reads included, so a name added there is added
# here in the change that adds it.
WORKFLOW_ENV_NAMES = ("CARGO_TERM_COLOR", "MEERKAT_RELEASE_BUILDBUDDY")
# Where a job may take a reusable workflow from: this repository. What a
# workflow of another repository does with the release's token is read by
# no check here.
LOCAL_WORKFLOW_PREFIX = "./.github/workflows/"
# Each publisher's steps before its read of the archives, by name and in
# order. A step added there runs in the tree and the environment the read
# runs in, whatever it does, so it is refused until its name stands here: in
# the change that adds it, under that change's review. An edit inside one of
# these steps is not seen.
PUBLISHER_STEPS_BEFORE_READ = {
    CRITICAL_PUBLISH_JOB: (
        "Checkout",
        "Download this run's release archives",
        "Download the archives of the prebuild",
        "Select the critical archive set",
        "Verify exact-tag Linux and macOS arm64 build provenance",
        "Require the release version in every critical binary",
        "Require the registrations of every critical binary",
        "Require the release tree to gate its test hooks",
    ),
    ASSET_PUBLISH_JOB: (
        "Checkout workflow helpers",
        "Download all artifacts",
        "Wait for the prebuild's trailing lanes",
        "Download the archives of the prebuild",
        "Download the archives of the earlier release run",
        "Prepare and verify complete release asset set",
        "Require the release version in every published binary",
        "Verify exact-tag release build provenance",
        "Require the release tree to gate its test hooks",
    ),
}
# Each publisher's steps after its upload of the archives, by name and in
# order. The job's token writes to the release, and a step there can put a
# file on it with any command (a quoted or a computed `gh` is shell, which no
# rule here reads), so a step added there is refused until its name stands
# here. An edit inside one of these steps is not seen.
PUBLISHER_STEPS_AFTER_UPLOAD = {
    CRITICAL_PUBLISH_JOB: (
        "Describe the prebuilt commit of an earlier commit's prebuild",
        "Publish the prebuilt commit description",
    ),
    ASSET_PUBLISH_JOB: (
        "Download published release archives",
        "Check the published manifest",
        "Publish complete release manifest",
    ),
}
WORKFLOW_COMMIT = "${{ github.sha }}"


def _script_commands(script: str) -> list[str]:
    """A shell script's command lines: backslash continuations joined, blank
    and comment lines dropped.

    A comment line here is a line that starts with `#` and is a whole line
    by itself: it follows no continued line and does not end in a backslash.
    A line that ends in a backslash is joined to the line after it whatever
    it starts with, and the joined line is kept as a command, also when it
    starts with `#`: read by lines, a script does not say whether bash takes
    that first line for a comment. If it does, the line after it is a
    command of the step, and dropped with the comment it would run unread.
    If it does not, the two are one command. Either way the step has a
    command there, and a rule that holds a step to its commands sees it."""
    commands: list[str] = []
    pending: str | None = None
    for line in script.splitlines():
        line = line.strip()
        joined = pending is not None
        if joined:
            line = f"{pending} {line}".strip()
        pending = None
        if line.endswith("\\"):
            pending = line[:-1].rstrip()
        elif line and (joined or not line.startswith("#")):
            commands.append(line)
    if pending:
        commands.append(pending)
    return commands


def _archive_read(step: Step) -> list[str] | None:
    """The patterns a step reads with the archive check, when the step is
    that read and nothing else: the strict mode line, then one command,
    `python3 scripts/check-release-archive-shape` and patterns in the form
    an upload names archives by. An operator, a variable, a redirection or a
    second command makes it something else, so nothing in the step can skip
    the read or lose its failure."""
    commands = _script_commands(step.run)
    if commands[:1] != [STRICT_MODE] or len(commands) != 2:
        return None
    words = commands[1].split(" ")
    if words[:2] != ["python3", ARCHIVE_SHAPE_SCRIPT] or len(words) < 3:
        return None
    if not all(ARCHIVE_UPLOAD_PATTERN.fullmatch(word) for word in words[2:]):
        return None
    return words[2:]


def _publisher_checkout_faults(job: str, before: list[Step], needed: list[str]) -> list[str]:
    """What is wrong with the tree a job reads its archives from: its working
    tree, checked out once before the read (a checkout without a `path`), at
    the workflow's own commit (no `ref`: a recovery runs main's workflow
    against an earlier tag, whose tree may hold no check), and whole or
    listing every file of `needed`. Every checkout counts: one with a `path`
    can put another tree's files where the read runs them (`path: .`)."""
    checkouts = [step for step in before if "actions/checkout" in step.fields.get("uses", "")]
    own = [step for step in checkouts if "path" not in step.nested("with")]
    faults = [
        f"job `{job}` step `{step.name}` checks out again, at `path: {step.nested('with')['path']}`, before the "
        "archives are read; a publisher has the one checkout of its working tree, so that no other tree's files "
        "stand where the read runs"
        for step in checkouts
        if "path" in step.nested("with")
    ]
    if len(own) != 1:
        return faults + [
            f"job `{job}` checks out its working tree {len(own)} times before it reads the archives; "
            "expected exactly one checkout without a `path`"
        ]
    options = own[0].nested("with")
    if own[0].condition is not None:
        faults.append(
            f"job `{job}` step `{own[0].name}` checks out under `if`; the read runs from this checkout whatever "
            "else the job skips"
        )
    if "repository" in options:
        faults.append(
            f"job `{job}` reads the archives with the helpers of the repository `{options['repository']}`; the "
            "checkout the read runs from is of this repository, at the workflow's own commit"
        )
    extra = sorted(set(options) - set(PUBLISHER_CHECKOUT_OPTIONS) - {"repository"})
    if extra:
        faults.append(
            f"job `{job}` step `{own[0].name}` checks out with {', '.join(f'`{key}`' for key in extra)}; the "
            f"checkout the read runs from takes only {', '.join(f'`{key}`' for key in PUBLISHER_CHECKOUT_OPTIONS)}, "
            "so that what it holds is this repository's tree at the workflow's own commit"
        )
    if options.get("ref", WORKFLOW_COMMIT) != WORKFLOW_COMMIT:
        faults.append(
            f"job `{job}` reads the archives with the helpers of `{options['ref']}`, not of the workflow's "
            f"own commit (a checkout without `ref`): another tree may hold no `{ARCHIVE_SHAPE_SCRIPT}`"
        )
    sparse = options.get("sparse-checkout")
    if sparse is not None:
        listed = sparse.split()
        faults.extend(
            f"job `{job}` does not check out `{path}`, which its read of the archives needs"
            for path in needed
            if path not in listed
        )
    return faults


def _continues_on_error(text: str, job: str, step: Step | None = None) -> list[str]:
    """A job, or one of its steps, that sets `continue-on-error`: a refused
    archive must fail the step and the job that read it. A step that goes on
    leaves the archive to the steps that stamp, attest and upload it, and a
    job that goes on answers the gates as if it had passed."""
    if step is None:
        if "continue-on-error" in parse_mapping(job_block(text, job), 4):
            return [f"job `{job}` sets `continue-on-error`: a refused archive must fail the job that read it"]
        return []
    if "continue-on-error" in step.fields:
        return [
            f"job `{job}` step `{step.name}` sets `continue-on-error`: a refused archive must fail the step, or "
            "the steps after it stamp, attest and upload it"
        ]
    return []


def _read_environment_faults(lines: list[str], where: str) -> list[str]:
    """A text that names a variable which changes what a read's shell or
    interpreter runs before the read (READ_ENVIRONMENT), on any line: as an
    `env` key, in a script, or written to the file the runner takes later
    steps' environment from. The rule reads names, not commands, so it
    steps over no line: a comment that names one is refused with the rest,
    and no form of a line keeps a name from the rule."""
    names = sorted(
        {
            match.group(1) or match.group(2)
            for line in lines
            for match in READ_ENVIRONMENT.finditer(line)
        }
    )
    if not names:
        return []
    return [
        f"{where} names {', '.join(f'`{name}`' for name in names)}: bash sources the file `BASH_ENV` names when it "
        "starts, takes a function from a `BASH_FUNC_` variable and its options from `SHELLOPTS` and `BASHOPTS`, "
        "Python takes its modules and its start from the `PYTHON*` variables, and the loader takes libraries from "
        "the `LD_*` and `DYLD_*` variables, so each changes what a read of the archives runs before it reads; "
        "the rule reads every line, a comment included"
    ]


def _publisher_environment_faults(lines: list[str], where: str) -> list[str]:
    """A publisher that names one of the files the runner takes later steps'
    environment and search path from, or sets `PATH` (PUBLISHER_ENVIRONMENT),
    on any line. What a step writes there reaches the read of the archives:
    a directory first on the path can hold another `python3`. As in
    _read_environment_faults, no line is stepped over."""
    matches = [
        match
        for line in lines
        for match in PUBLISHER_ENVIRONMENT.finditer(line)
    ]
    faults: list[str] = []
    names = sorted({match.group(1) for match in matches if match.group(1)})
    if names:
        faults.append(
            f"{where} names {', '.join(f'`{name}`' for name in names)}: what a step writes to the file the runner "
            "takes later steps' environment or search path from reaches the read of the archives, so a publisher "
            "writes neither; the rule reads every line, a comment included"
        )
    if any(match.group(2) for match in matches):
        faults.append(
            f"{where} sets `PATH`: the read of the archives runs the `python3` the runner's own search path finds; "
            "the rule reads every line, a comment included"
        )
    return faults


def _publisher_step_faults(job: str, names: list[str]) -> list[str]:
    """How a publisher's steps before its read of the archives differ from
    the ones the check holds for it by name (PUBLISHER_STEPS_BEFORE_READ)."""
    held = PUBLISHER_STEPS_BEFORE_READ[job]
    faults = [
        f"job `{job}` runs `{name}` before its read of the archives, a step the check does not hold for that job: "
        "it runs in the tree and the environment the read runs in, so its name joins "
        "`PUBLISHER_STEPS_BEFORE_READ` in the change that adds it"
        for name in names
        if name not in held
    ]
    faults.extend(
        f"job `{job}` does not run `{name}` before its read of the archives, where the check holds it; a step "
        "that is renamed or removed changes `PUBLISHER_STEPS_BEFORE_READ` in the same change"
        for name in held
        if name not in names
    )
    if not faults and tuple(names) != held:
        faults.append(
            f"job `{job}` runs its steps before the read of the archives in another order than the check holds "
            f"({', '.join(f'`{name}`' for name in held)})"
        )
    return faults


def _publisher_later_step_faults(job: str, names: list[str]) -> list[str]:
    """How a publisher's steps after its upload of the archives differ from
    the ones the check holds for it by name (PUBLISHER_STEPS_AFTER_UPLOAD)."""
    held = PUBLISHER_STEPS_AFTER_UPLOAD[job]
    faults = [
        f"job `{job}` runs `{name}` after its upload of the archives, a step the check does not hold for that job: "
        "the job's token writes to the release and a step can put a file on it with any command, so its name joins "
        "`PUBLISHER_STEPS_AFTER_UPLOAD` in the change that adds it"
        for name in names
        if name not in held
    ]
    faults.extend(
        f"job `{job}` does not run `{name}` after its upload of the archives, where the check holds it; a step "
        "that is renamed or removed changes `PUBLISHER_STEPS_AFTER_UPLOAD` in the same change"
        for name in held
        if name not in names
    )
    if not faults and tuple(names) != held:
        faults.append(
            f"job `{job}` runs its steps after the upload of the archives in another order than the check holds "
            f"({', '.join(f'`{name}`' for name in held)})"
        )
    return faults


def _publisher_job_faults(text: str, job: str) -> list[str]:
    """A publisher's job keys other than the ones the check names
    (PUBLISHER_JOB_KEYS), and a `runs-on` other than the one label of an
    Ubuntu image GitHub hosts (PUBLISHER_RUNNER): either changes what the
    job's read of the archives runs, or what it runs in."""
    fields = parse_mapping(job_block(text, job), 4)
    faults: list[str] = []
    extra = [key for key in fields if key not in (*PUBLISHER_JOB_KEYS, *PUBLISHER_JOB_KEYS_RULED_ELSEWHERE)]
    if extra:
        faults.append(
            f"job `{job}` sets {', '.join(f'`{key}`' for key in extra)}; a publisher's job keys are "
            f"{', '.join(f'`{key}`' for key in PUBLISHER_JOB_KEYS)}: a container, a service, a matrix or a job-level "
            "`env` changes what its read of the archives runs or runs in"
        )
    # The label as YAML reads a scalar on one line. A quoted one is what
    # stands between its quotes (` #` there is part of it, and so are other
    # quotes), and only a comment may follow the closing quote; a plain one
    # ends before a comment. A value in another form (an unclosed quote, a
    # list) stays as it stands, which is no label the check holds.
    raw = fields.get("runs-on", "").strip()
    quoted = re.fullmatch(r"""(["'])(.*?)\1(?:\s+#.*)?""", raw)
    runner = quoted.group(2) if quoted else re.split(r"\s+#", raw, maxsplit=1)[0].strip()
    if runner != PUBLISHER_RUNNER:
        faults.append(
            f"job `{job}` runs on `{runner}`; a publisher's read of the archives runs on an Ubuntu image GitHub "
            f"hosts, under the one label the check holds (`runs-on: {PUBLISHER_RUNNER}`), with that image's "
            "`python3`; a publisher moved to another image changes `PUBLISHER_RUNNER` in the same change"
        )
    return faults


def _publisher_action_step_faults(text: str, job: str) -> list[str]:
    """Keys of a publisher's steps that use an action other than the ones
    the check names (PUBLISHER_ACTION_STEP_KEYS)."""
    faults: list[str] = []
    for step in job_steps(job_block(text, job)):
        if "uses" not in step.fields:
            continue
        extra = [key for key in step.fields if key not in PUBLISHER_ACTION_STEP_KEYS]
        if extra:
            faults.append(
                f"job `{job}` step `{step.name}` sets {', '.join(f'`{key}`' for key in extra)}; a publisher's step "
                f"that uses an action has the keys {', '.join(f'`{key}`' for key in PUBLISHER_ACTION_STEP_KEYS)}: "
                "an `env` there is in the action's own process, where it can change what a checkout fetches or "
                "an upload names, so a key added to such a step joins `PUBLISHER_ACTION_STEP_KEYS` in the change "
                "that adds it"
            )
    return faults


def _top_level_block(text: str, key: str) -> list[str]:
    """The lines under a top-level key of the workflow, wherever the key
    stands in the file."""
    block: list[str] = []
    inside = False
    for line in text.splitlines():
        if line.strip() and not line.lstrip().startswith("#") and _indent(line) == 0:
            inside = re.match(rf"^{re.escape(key)}:\s*(?:#.*)?$", line) is not None
            continue
        if inside:
            block.append(line)
    return block


def _workflow_env_faults(text: str) -> list[str]:
    """Names under the workflow's own `env` other than the ones the check
    holds (WORKFLOW_ENV_NAMES): each is in the environment of every job."""
    added = [name for name in parse_mapping(_top_level_block(text, "env"), 2) if name not in WORKFLOW_ENV_NAMES]
    if not added:
        return []
    return [
        f"the workflow sets {', '.join(f'`{name}`' for name in added)} for every job; the names under its `env` are "
        f"{', '.join(f'`{name}`' for name in WORKFLOW_ENV_NAMES)}: a name added there is in the environment of each "
        "publisher's read of the archives, so it joins `WORKFLOW_ENV_NAMES` in the change that adds it"
    ]


def _reusable_workflow_faults(text: str) -> list[str]:
    """Jobs that call a reusable workflow from outside this repository."""
    faults: list[str] = []
    for job in _job_names(text):
        called = parse_mapping(job_block(text, job), 4).get("uses")
        if called is not None and not called.startswith(LOCAL_WORKFLOW_PREFIX):
            faults.append(
                f"job `{job}` calls the workflow `{called}`; a job of the release workflow calls only a workflow of "
                f"this repository (`{LOCAL_WORKFLOW_PREFIX}`): what another repository's workflow does with the "
                "release's token is read by no check"
            )
    return faults


def _publisher_read_faults(text: str, needed: list[str]) -> list[str]:
    """What is wrong with how archives reach the release.

    Every step of the workflow that uploads archives to the release is held
    to the read: the step right before it starts with the strict mode line,
    runs the archive check on exactly the patterns the upload names and does
    nothing else, under no key but its name and its command, in a job that
    does not continue on error; the upload has no condition that lets it run
    after a failed step and no base directory of its own (the release
    action's `working_directory`), and the job sets no `defaults` for its
    steps, so the upload expands its patterns where the read did; and the
    job runs the check from its own checkout of the workflow's commit. An
    upload names archives only as
    `<directory>/*.tar.gz` or `<directory>/*.zip`, `gh release upload` stays
    with the semver baseline, and each publisher has such an upload (a
    publisher the rule cannot see would pass it unread). A `gh release`
    subcommand is read on every line of a step's script, a line that starts
    with `#` too: a comment that names one the rule refuses is refused with
    the rest."""
    violations: list[str] = []
    for job in _job_names(text):
        steps = _steps_of(text, job)
        uploads = 0
        for index, step in enumerate(steps):
            where = f"job `{job}` step `{step.name}`"
            # The commands as the reader of commands joins them, and each
            # line as it stands: a name is read on every line, as in
            # _read_environment_faults.
            subcommands = dict.fromkeys(
                match.group(1)
                for command in (*_script_commands(step.run), *step.run.splitlines())
                for match in GH_RELEASE_COMMAND.finditer(command)
            )
            for subcommand in subcommands:
                if subcommand in GH_RELEASE_READ_ONLY or (subcommand == "upload" and job in GH_UPLOAD_JOBS):
                    continue
                if subcommand == "upload":
                    violations.append(
                        f"{where} uploads with `gh release upload`; release archives go up through "
                        f"`{GH_RELEASE_ACTION}` in the step right after `{ARCHIVE_SHAPE_SCRIPT}` has read them, and "
                        f"only {', '.join(f'`{name}`' for name in GH_UPLOAD_JOBS)} attaches with `gh release upload`; "
                        "the rule reads every line of a step's script, a comment included"
                    )
                else:
                    violations.append(
                        f"{where} runs `gh release {subcommand}`; the workflow reads a release with "
                        f"{' and '.join(f'`gh release {name}`' for name in GH_RELEASE_READS)}, and a file reaches one "
                        f"only through `{GH_RELEASE_ACTION}`, in the step right after `{ARCHIVE_SHAPE_SCRIPT}` has read "
                        f"the archives, or through the `gh release upload` of "
                        f"{', '.join(f'`{name}`' for name in GH_UPLOAD_JOBS)}; "
                        "the rule reads every line of a step's script, a comment included"
                    )
            action = step.fields.get("uses", "").split("@", 1)[0].strip()
            if job in ARCHIVE_PUBLISH_JOBS and action and action not in PUBLISHER_ACTIONS:
                violations.append(
                    f"{where} uses `{action}`; a publisher uses only "
                    f"{', '.join(f'`{name}`' for name in PUBLISHER_ACTIONS)}, so that nothing but the release action, "
                    "which the read is held to, puts a file on the release"
                )
            if GH_RELEASE_ACTION not in step.fields.get("uses", ""):
                continue
            # The release action splits `files` on line ends and then on every
            # comma outside braces (`parseInputFiles` and `smartSplit` in its
            # src/util.ts at the pinned commit), never on white space. Taking
            # white space as a separator too, the check sees at least the
            # patterns the action sees.
            patterns = [pattern for pattern in re.split(r"[\s,]+", step.nested("with").get("files", "")) if pattern]
            archives = [pattern for pattern in patterns if ARCHIVE_UPLOAD_PATTERN.fullmatch(pattern)]
            for pattern in patterns:
                extension = re.search(r"\.([A-Za-z0-9]+)$", pattern.rsplit("/", 1)[-1])
                if pattern not in archives and (extension is None or extension.group(1) in ARCHIVE_EXTENSIONS):
                    violations.append(
                        f"{where} uploads by the pattern `{pattern}`, which can match a release archive without "
                        "naming one as `<directory>/*.tar.gz` or `<directory>/*.zip`, the form the read before "
                        "the upload is held to"
                    )
            if not archives:
                continue
            uploads += 1
            read = steps[index - 1] if index else None
            if read is None or sorted(_archive_read(read) or []) != sorted(archives):
                violations.append(
                    f"{where} uploads release archives, and the step before it is not the read of them: a step "
                    f"that starts with `{STRICT_MODE}`, runs `python3 {ARCHIVE_SHAPE_SCRIPT} {' '.join(archives)}` "
                    "and nothing else"
                )
                continue
            extra = sorted(set(read.fields) - {"name", "run"})
            if extra:
                violations.append(
                    f"job `{job}` step `{read.name}` reads the archives under "
                    f"{', '.join(f'`{key}`' for key in extra)}; the read is a step with a name and the one "
                    "command, so that nothing skips it, moves it or lets it fail"
                )
            if job in PUBLISHER_STEPS_BEFORE_READ and uploads == 1:
                violations.extend(_publisher_step_faults(job, [before.name for before in steps[: index - 1]]))
                violations.extend(_publisher_later_step_faults(job, [later.name for later in steps[index + 1 :]]))
            violations.extend(_continues_on_error(text, job))
            # The runner takes a status function's name in any case (it
            # compares the four names without regard to case).
            condition = "".join((step.condition or "").split()).lower()
            late = [function for function in STATUS_FUNCTIONS if function in condition]
            if late:
                violations.append(
                    f"{where} uploads release archives under a condition that lets it run after a failed step "
                    f"({', '.join(f'`{function}`' for function in late)})"
                )
            elif "success()" in condition:
                # The fourth status function is what a step without a
                # condition runs under; named in one, it can be negated or
                # compared, and the upload then runs after a failed read.
                violations.append(
                    f"{where} uploads release archives under a condition that names `success()`; negated or "
                    "compared it lets the upload run after a failed read, and a step without a status function "
                    "runs only when every step before it passed"
                )
            base = step.nested("with").get("working_directory")
            if base is not None:
                violations.append(
                    f"{where} uploads release archives from `working_directory: {base}`; the read before it runs "
                    "in the job's working tree, so the upload must take its archives from there"
                )
            if "defaults" in parse_mapping(job_block(text, job), 4) or re.search(r"^defaults:", text, re.MULTILINE):
                violations.append(
                    f"job `{job}` runs its steps under `defaults`; the read before `{step.name}` must run in the "
                    "job's working tree, where the upload expands its patterns"
                )
            violations.extend(_publisher_checkout_faults(job, steps[: index - 1], needed))
        if job in ARCHIVE_PUBLISH_JOBS and not uploads:
            violations.append(
                f"job `{job}` uploads no release archive the check can hold to the read (a `{GH_RELEASE_ACTION}` "
                "step whose `files` name `<directory>/*.tar.gz` or `<directory>/*.zip`)"
            )
    return violations


def check_archive_shape(text: str) -> list[str]:
    """Every archive a build job packs is one the SDKs install from, and is
    read back before it leaves the job; every archive a publisher uploads is
    read right before the upload.

    A published release archive is never replaced, and the SDK packages of
    its version pin its digest; the SDKs install only from an archive that
    holds the one binary and nothing else. An archive with a second member or
    an extension header (what the macOS tar writes beside a file that carries
    an extended attribute) would be published and could never be installed.
    So each build job runs scripts/check-release-archive-shape, which reads
    the archive with the SDKs' own reader, on every archive right after it is
    packed, in the packing step, before any step stamps, attests or uploads
    it; the Windows archives are packed and checked by the local action the
    Windows job uses. The two jobs whose packing step can run on a macOS
    runner pack through scripts/release-pack-archive (plain ustar, no macOS
    metadata) and with no tar command of their own. A job runs both scripts
    from its checkout of the workflow's own commit (an asset recovery builds
    an earlier tag's tree, which may hold neither), and that checkout holds
    them and the SDK reader the check loads.

    The read can fail its job. In each packing place the read's line is the
    bare command, with nothing before `python3` and nothing after the
    archive argument (`|| true`, an `if` around it or an `echo` before it
    would lose its failure or run nothing); the step's script starts with
    `set -euo pipefail`; and neither the step nor its job sets
    `continue-on-error`. The same holds for the Windows job's step that uses
    the action, and for the action's own step.

    The publishers read too. An archive this run did not build (a prebuild's,
    or an earlier run's in an asset recovery) passed no build job of this
    run, and one packed before the build jobs read their archives was never
    read at all. So the step right before each upload of archives to the
    release is the read of exactly those archives (_publisher_read_faults).
    A line of a script that starts with `#` is read in one of three ways.
    The two readers that join a script's lines join every line that ends in
    a backslash to the line after it, such a line too, and keep the joined
    line as a command (_script_commands, _logical_command): read by lines,
    a script does not say whether bash takes that line for a comment. So
    what stands after a comment that ends in a backslash is read, and the
    comment itself is refused where a step is held to its commands (a
    publisher's read step), before the strict mode line of a packing step,
    and right before a read. These readers drop a line that starts with `#`
    only when it is a whole line by itself. The rules that read a script
    line by line and whose words also stand in the workflow's comments step
    over such a line when the line before it is not continued
    (_comment_lines): the lines that name the read, the rule against a tar
    command of a runner's own, and the rule that both scripts run from the
    workflow's checkout. Right after a continued line a line that starts
    with `#` is the rest of that line for them, read like any other. The
    other rules read every line and step over none: what writes an archive
    after a read, the count of a job's packing steps, the three that read a
    name (a variable that changes what the read runs, a file the runner
    takes later steps' environment from, the action's variable for the
    check), and the rule that names a `gh release` subcommand. A comment
    that names a packing command, such a variable or a subcommand that rule
    refuses is refused there with the rest. It counts against a script
    only: the packing a script must do is a packing command on a line that
    does not start with `#`.

    The check judges what it reads. A line of the workflow, or of the
    Windows action's steps, in a form its parser does not read is refused
    before any other rule: a quoted key, a space before the colon, a flow
    mapping, an alias, a step whose dash is followed by more than one space,
    a job whose keys do not stand at column 4, a name under the workflow's
    or a job's `env` in another form or at another column, and an input
    under `with` that is named twice. The runner takes an input's name in
    any case, and the checks read it so: `Files` is the release action's
    `files`. YAML and the runner read such a line as the plain form,
    and a rule that stepped over it would answer for another workflow than
    the one that runs (_unread_workflow_lines, _unread_action_lines).

    An upload's condition and patterns are read as the runner and the
    release action read them: a status function's name in any case, and
    `files` split on commas as well as on line ends. The condition names
    none of the four status functions: `always()`, `failure()` and
    `cancelled()` run the upload after a failed read, and so does
    `success()` once it is negated or compared; a step that names none runs
    only when every step before it passed.

    Where a list of what to refuse kept growing, the check holds a list of
    what is there. A publisher's job keys are the ones it names
    (PUBLISHER_JOB_KEYS: no container, service, matrix or job-level `env`),
    and its `runs-on` is the one label that is there, that of an Ubuntu
    image GitHub hosts (PUBLISHER_RUNNER), read as YAML reads it: a quoted
    label is what stands between its quotes. A
    publisher's step that uses an action has the keys it names
    (PUBLISHER_ACTION_STEP_KEYS): an `env` there is in the action's own
    process, on the checkout the read's script comes from as on the upload.
    The names under the workflow's own `env`, which every job's environment
    holds, are the ones it names (WORKFLOW_ENV_NAMES). A publisher's steps
    before its read and after its upload are the ones it holds by name, in
    order (PUBLISHER_STEPS_BEFORE_READ, PUBLISHER_STEPS_AFTER_UPLOAD): a
    step before the read runs in the tree and the environment the read runs
    in, and a step after the upload runs with a token that writes to the
    release. A step, a key or a name added there is added to the list in
    the change that adds it.

    As far as a command's own words show it, a file reaches a release
    through the release action, or through the semver baseline's `gh release
    upload`: the workflow runs no other `gh release` subcommand but
    `download`, `view` and `list`, a publisher uses no action but its
    checkout, the artifact download and the release action, and a job calls
    no reusable workflow of another repository. The read runs the check of
    this repository at the workflow's own commit: every checkout before the
    read counts, the one there is has no `if` and takes only the options
    that leave it this repository's tree; and neither a held job, nor the
    workflow above its jobs, nor the action names a variable that changes
    what the shell, the interpreter or the loader runs before the read
    (READ_ENVIRONMENT: `BASH_ENV`, a `BASH_FUNC_` function, `SHELLOPTS`,
    `BASHOPTS`, the `PYTHON*`, `LD_*` and `DYLD_*` variables). No step of a
    publisher names `GITHUB_ENV` or `GITHUB_PATH` or sets `PATH`, through
    which a step reaches the environment and the search path of the steps
    after it. No archive is written again after its read, in any of tar's
    spellings or by `zip`, and the action's script does not assign the
    variable that names the check.

    What the check does not judge, so that a pass is read for no more than
    it is. A packing step that is skipped (`if: false`) packs nothing, so no
    unread archive leaves it. Inside a packing step the rules hold the
    read's line and the step's strict mode, not the shell around the read:
    a `set +e`, a condition, a function or a subshell around it, a read that
    names another archive, and a file copied over the archive after it are
    not seen. The lists of a publisher's step names see a step that is
    added, renamed or removed; they do not see an edit inside one of those
    steps, such as a line that rewrites the check before the read runs, or
    one that uploads with a quoted or a computed `gh` (shell, which no rule
    here reads). The publisher's read is the one held whole: its step is the
    strict mode line and the read, and nothing else. Of the semver
    baseline's attach job, the third job whose token writes to a release,
    the checks hold what `semver-baseline` names (when it runs and what it
    waits for, that it takes the artifact the build job uploaded, and that
    its `gh release upload` names no `--clobber`), not its steps, its
    runner, its environment or the words of its upload. An action is held
    by its name, not by its commit: that each `uses` names a full commit is
    the action pins check's (scripts/ci-action-pins.mjs), and which commit
    it names is no check's. Of the release action's inputs this check reads
    `files` and `working_directory`, and `trailing-platforms` reads
    `overwrite_files`; no list holds the others, which say where an upload
    goes and under which token. What a reusable
    workflow of this repository does is not read here. And the release
    action's patterns match dot-named files where the shell's do not: a
    dot-named archive in a publisher's directory would be uploaded and not
    read; the step before the read fills that directory with exactly the
    expected names.
    """
    violations: list[str] = []
    # A line the parser does not read is judged before any rule that would
    # read around it.
    unread = _unread_workflow_lines(text)
    try:
        unread.extend(
            _unread_action_lines((REPO_ROOT / WINDOWS_CROSS_ACTION).read_text(encoding="utf-8"), f"`{WINDOWS_CROSS_ACTION}`")
        )
    except OSError:
        pass
    if unread:
        return unread
    names = _job_names(text)
    for job in (*BINARY_BUILD_JOBS, *ARCHIVE_PUBLISH_JOBS):
        if job not in names:
            return [f"job `{job}` is not defined in the workflow"]
    violations.extend(
        _read_environment_faults(
            re.split(r"^jobs:", text, maxsplit=1, flags=re.MULTILINE)[0].splitlines(), "the workflow above its jobs"
        )
    )
    for job in (*BINARY_BUILD_JOBS, *ARCHIVE_PUBLISH_JOBS):
        violations.extend(_read_environment_faults(job_block(text, job), f"job `{job}`"))
    for job in ARCHIVE_PUBLISH_JOBS:
        violations.extend(_publisher_environment_faults(job_block(text, job), f"job `{job}`"))
        violations.extend(_publisher_job_faults(text, job))
        violations.extend(_publisher_action_step_faults(text, job))
    violations.extend(_workflow_env_faults(text))
    violations.extend(_reusable_workflow_faults(text))
    reader = _archive_shape_reader()
    violations.extend(_publisher_read_faults(text, [ARCHIVE_SHAPE_SCRIPT] + ([reader] if reader else [])))
    for job in BINARY_BUILD_JOBS:
        steps = job_steps(job_block(text, job))
        needed = [ARCHIVE_SHAPE_SCRIPT] + ([reader] if reader else [])
        violations.extend(_continues_on_error(text, job))
        if job == WINDOWS_CROSS_JOB:
            action = f"./{TOOLING_CHECKOUT}/{WINDOWS_CROSS_ACTION.rsplit('/', 1)[0]}"
            if not any(step.fields.get("uses", "") == action for step in steps):
                violations.append(
                    f"job `{job}` does not pack through `{WINDOWS_CROSS_ACTION}` of the workflow's own commit "
                    f"(`{action}`)"
                )
            for step in steps:
                if step.fields.get("uses", "") == action:
                    violations.extend(_continues_on_error(text, job, step))
            violations.extend(_tooling_checkout_faults(job, steps, [WINDOWS_CROSS_ACTION, *needed]))
            continue
        packing = [
            index for index, step in enumerate(steps) if any(_writes_archive(line) for line in step.run.splitlines())
        ]
        if len(packing) != 1:
            violations.append(
                f"job `{job}` packs release archives in {len(packing)} steps; expected exactly one; the count reads "
                "every line of a step's script, so a comment that names a packing command counts, and is reworded"
            )
            continue
        step = steps[packing[0]]
        lines = step.run.splitlines()
        violations.extend(_shape_check_faults(lines, f"job `{job}` step `{step.name}`"))
        violations.extend(_continues_on_error(text, job, step))
        if _script_commands(step.run)[:1] != [STRICT_MODE]:
            violations.append(
                f"job `{job}` step `{step.name}` does not start with `{STRICT_MODE}`: a failed read must stop the "
                "step whatever follows it"
            )
        early = [
            other.name
            for other in steps[: packing[0]]
            if any(consumer in other.fields.get("uses", "") for consumer in ARCHIVE_CONSUMERS)
        ]
        if early:
            violations.append(
                f"job `{job}` attests or uploads (`{early[0]}`) before its archives are packed and checked"
            )
        if job in MACOS_PACKING_JOBS:
            needed.append(ARCHIVE_PACK_SCRIPT)
            if any(TAR_CREATES.search(line) for _, line in _code_lines(lines)):
                violations.append(
                    f"job `{job}` step `{step.name}` packs with a tar command of its own on a runner that "
                    f"can be macOS; it must pack through `{ARCHIVE_PACK_SCRIPT}`"
                )
            if not any(ARCHIVE_PACK_SCRIPT.split("/")[-1] in line for line in lines):
                violations.append(f"job `{job}` step `{step.name}` does not pack through `{ARCHIVE_PACK_SCRIPT}`")
        for script in (ARCHIVE_SHAPE_SCRIPT, ARCHIVE_PACK_SCRIPT):
            if any(
                script.split("/")[-1] in line and f"{TOOLING_CHECKOUT}/{script}" not in line
                for _, line in _code_lines(lines)
            ):
                violations.append(
                    f"job `{job}` step `{step.name}` does not run `{script}` from `{TOOLING_CHECKOUT}`, "
                    "its checkout of the workflow's own commit"
                )
        violations.extend(_tooling_checkout_faults(job, steps, needed))
    try:
        action = (REPO_ROOT / WINDOWS_CROSS_ACTION).read_text(encoding="utf-8")
    except OSError:
        action = None
    if action is None:
        violations.append(f"`{WINDOWS_CROSS_ACTION}` is missing")
    else:
        lines = action.splitlines()
        violations.extend(_read_environment_faults(lines, f"`{WINDOWS_CROSS_ACTION}`"))
        violations.extend(_shape_check_faults(lines, f"`{WINDOWS_CROSS_ACTION}`"))
        violations.extend(_action_read_step_faults(lines, f"`{WINDOWS_CROSS_ACTION}`"))
        if not any(
            re.fullmatch(r"\s*SHAPE_CHECK:\s*\$\{\{ github\.action_path \}\}/\.\./\.\./\.\./" + re.escape(ARCHIVE_SHAPE_SCRIPT), line)
            for line in lines
        ):
            violations.append(
                f"`{WINDOWS_CROSS_ACTION}` does not take `{ARCHIVE_SHAPE_SCRIPT}` from the checkout it is loaded from"
            )
        # A name is read on every line, as in _read_environment_faults.
        if any(re.search(r"\bSHAPE_CHECK\+?=", line) for line in lines):
            violations.append(
                f"`{WINDOWS_CROSS_ACTION}` assigns `SHAPE_CHECK` in a script; the read runs the check the step's "
                "`env` names, from the checkout the action is loaded from; the rule reads every line, a comment "
                "included"
            )
    for path in (ARCHIVE_SHAPE_SCRIPT, ARCHIVE_PACK_SCRIPT):
        if not (REPO_ROOT / path).is_file():
            violations.append(f"`{path}` is missing")
    if (REPO_ROOT / ARCHIVE_SHAPE_SCRIPT).is_file():
        if reader is None:
            violations.append(
                f"`{ARCHIVE_SHAPE_SCRIPT}` does not name the SDK reader it loads (`SDK_ARCHIVE_READER = Path(...)`)"
            )
        elif not (REPO_ROOT / reader).is_file():
            violations.append(f"`{reader}`, the SDK reader `{ARCHIVE_SHAPE_SCRIPT}` loads, is missing")
    return violations


CHECKS: dict[str, Callable[[str], list[str]]] = {
    "semver-evidence": check_semver_evidence,
    "registry-slo": check_registry_slo,
    "dispatch-binding": check_dispatch_binding,
    "tag-validation": check_tag_validation,
    "prebuild": check_prebuild,
    "prebuild-non-inputs": check_prebuild_non_inputs,
    "buildbuddy-macos-x86": check_buildbuddy_macos_x86,
    "binary-registrations": check_binary_registrations,
    "archive-shape": check_archive_shape,
    "release-closures": check_release_closures,
    "semver-baseline": check_semver_baseline,
    "trailing-platforms": check_trailing_platforms,
    "token-permissions": check_token_permissions,
    "release-caches": check_release_caches,
    "web-sdk-tools": check_web_sdk_tools,
}

# Checks of release-semver-readiness.yml; run them by name with
# `--workflow .github/workflows/release-semver-readiness.yml`.
READINESS_CHECKS: dict[str, Callable[[str], list[str]]] = {
    "readiness-attestation": check_readiness_attestation,
}


def run_checks(text: str, names: Iterable[str]) -> list[str]:
    violations: list[str] = []
    for name in names:
        try:
            violations.extend({**CHECKS, **READINESS_CHECKS}[name](text))
        except ContractError as error:
            violations.append(f"{name}: {error}")
    return violations


def main(argv: list[str] | None = None) -> int:
    global REPO_ROOT
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--workflow",
        type=Path,
        default=DEFAULT_WORKFLOW,
        help=f"release workflow to inspect (default: {DEFAULT_WORKFLOW})",
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=REPO_ROOT,
        help="tree the local actions and the other workflows are read from (default: this checkout)",
    )
    parser.add_argument(
        "checks",
        nargs="*",
        choices=[*CHECKS, *READINESS_CHECKS, "all"],
        default=["all"],
        help="which contract checks to run (default: all release.yml checks)",
    )
    args = parser.parse_args(argv)
    REPO_ROOT = args.repo_root.resolve()
    names = list(CHECKS) if "all" in args.checks else args.checks
    try:
        text = args.workflow.read_text(encoding="utf-8")
    except OSError as error:
        print(f"cannot read {args.workflow}: {error}")
        return 2
    violations = run_checks(text, names)
    for violation in violations:
        print(violation)
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
