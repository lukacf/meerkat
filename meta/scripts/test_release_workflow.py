#!/usr/bin/env python3
"""Offline behavioral contracts for release protocol v1 and registry publication."""

import base64
import hashlib
import importlib.util
import io
import itertools
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
import uuid
import zipfile
from contextlib import contextmanager
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
RELEASE_WORKFLOW = ROOT / ".github/workflows/release.yml"
# The workflow GitHub runs for Meta's releases: the monorepo root's
# meta-release.yml. RELEASE_WORKFLOW above is Meta's earlier workflow, which
# GitHub no longer runs (nothing under meta/.github runs); the helpers below
# read it unless a test hands them this path.
META_RELEASE_WORKFLOW = ROOT.parent / ".github/workflows/meta-release.yml"
_CANDIDATE_SPEC = importlib.util.spec_from_file_location("release_candidate", ROOT / "scripts/release-candidate.py")
release_candidate = importlib.util.module_from_spec(_CANDIDATE_SPEC)
_CANDIDATE_SPEC.loader.exec_module(release_candidate)


@contextmanager
def fixture_directory():
    """Keep shell/Node fixtures inside the checkout, never in system scratch."""
    directory = ROOT / f".release-workflow-fixture-{uuid.uuid4().hex}"
    directory.mkdir()
    try:
        yield directory
    finally:
        shutil.rmtree(directory)


def typescript_publish_script() -> str:
    """Extract the TypeScript publication shell from the workflow verbatim."""
    script_lines = step_script("Publish TypeScript SDK", "publish_sdk_packages").splitlines()
    # GitHub resolves this expression before invoking the shell. Tests expose the
    # resolved value through an environment variable instead.
    script_lines = [
        'DRY_RUN="${REGISTRY_DRY_RUN:-false}"'
        if line.startswith('DRY_RUN="${{')
        else line
        for line in script_lines
    ]
    # Only replace scratch allocation, not registry/error handling. The real
    # workflow uses system mktemp; offline fixtures must stay in the checkout.
    script_lines = [
        '  VIEW_STDERR="$NPM_VIEW_STDERR"' if line.strip() == "VIEW_STDERR=$(mktemp)" else line
        for line in script_lines
    ]
    return "\n".join(script_lines)


def job_block(name: str, workflow: Path | None = None) -> str:
    """The workflow text for exactly one job, bounded by the next job header.

    Slicing to end-of-file is only safe for the last job. `publish_sdk_packages`
    is followed by `publish_registries`, whose `if` already contains the very
    strings this file asserts about the SDK gate, so an unbounded slice would
    pass against unmodified code.
    """
    lines = (workflow or RELEASE_WORKFLOW).read_text().splitlines()
    start = lines.index(f"  {name}:")
    for offset, line in enumerate(lines[start + 1 :], start=start + 1):
        if re.fullmatch(r"  [A-Za-z_][A-Za-z0-9_-]*:", line):
            return "\n".join(lines[start:offset])
    return "\n".join(lines[start:])


def job_condition(name: str, workflow: Path | None = None) -> str:
    """The raw `if:` expression of one job, with block scalar folding undone."""
    block = job_block(name, workflow).splitlines()
    matches = [i for i, line in enumerate(block) if line.startswith("    if:")]
    if not matches:
        return "true"
    if len(matches) != 1:
        raise AssertionError(f"multiple conditions for {name}")
    start = matches[0]
    value = block[start].split(":", 1)[1].strip()
    if value not in (">-", ">", "|", "|-"):
        return value
    body: list[str] = []
    for line in block[start + 1 :]:
        if not line.startswith("      "):
            break
        body.append(line.strip())
    return " ".join(body)


def evaluate_condition(expression: str, *, statuses=(), run_cancelled=False, **context) -> bool:
    """Evaluate a GitHub `if:` expression under an explicit context.

    String assertions cannot tell a conjunction from a disjunction, which is the
    entire defect class here, so the gate is exercised rather than pattern
    matched. Any name the expression uses that the caller did not supply raises,
    so a renamed input fails loudly instead of silently reading as falsey.
    `run_cancelled` models a run cancelled before the job starts. GitHub's
    cancelled() reads the run, not the needs ("Returns true if the workflow
    was canceled"), so a need cancelled on its own, by a timeout, does not
    make it true. A cancelled run makes success() false too; always() stays
    true.
    """
    expression = expression.strip()
    if expression.startswith("${{") and expression.endswith("}}"):
        expression = expression[3:-2].strip()
    functions = {
        "always": lambda: True,
        "success": lambda: not run_cancelled and all(status == "success" for status in statuses),
        "failure": lambda: "failure" in statuses,
        "cancelled": lambda: run_cancelled,
        "startsWith": lambda value, prefix: value.startswith(prefix),
        "contains": lambda value, part: part in value,
    }
    tokens = re.findall(
        r"\s+|'(?:[^']|'')*'|(?:github|needs|inputs|steps)(?:\.[A-Za-z_][A-Za-z0-9_-]*)+"
        r"|[A-Za-z_][A-Za-z0-9_]*|&&|\|\||==|!=|[!(),]", expression
    )
    if "".join(tokens) != expression:
        raise AssertionError(f"unsupported expression syntax: {expression}")
    translated = []
    operators = {"&&": " and ", "||": " or ", "!": " not ",
                 "true": "True", "false": "False"}
    for token in tokens:
        if token.startswith(("github.", "needs.", "inputs.", "steps.")):
            name = token.replace(".", "_").replace("-", "_")
            if name not in context:
                raise AssertionError(f"condition references unsupplied name: {name}")
            translated.append(name)
        elif re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", token):
            if token not in functions and token not in operators:
                raise AssertionError(f"unsupported expression identifier: {token}")
            translated.append(operators.get(token, token))
        else:
            translated.append(operators.get(token, token))
    return bool(eval("".join(translated).strip(), {"__builtins__": {}}, {**context, **functions}))


def job_needs(name: str, workflow: Path | None = None) -> list[str]:
    lines = [line for line in job_block(name, workflow).splitlines() if line.startswith("    needs:")]
    if not lines:
        return []
    if len(lines) != 1 or not re.fullmatch(r"    needs: \[[a-z_, ]+\]", lines[0]):
        raise AssertionError(f"unsupported needs declaration for {name}: {lines}")
    return [value.strip() for value in lines[0].split("[", 1)[1][:-1].split(",")]


def job_ancestors(name: str, workflow: Path | None = None, jobs: tuple | None = None) -> list[str]:
    """Every job upstream of `name` through `needs`, transitively, in workflow order.

    GitHub evaluates a job's status functions over this whole chain, not only
    over the declared needs, and so does the implicit success() of a condition
    without a status function. A job with no status function is skipped when
    any ancestor was skipped, failed or cancelled, even if every declared need
    succeeded: v0.9.2 promotion run 38983785773 skipped release_validate, and
    every job after it, because build_binaries (a need of require_ci_green,
    skipped outside candidate mode) is an ancestor, although both of
    release_validate's own needs succeeded.
    """
    order = jobs or JOBS
    seen: set[str] = set()
    pending = list(job_needs(name, workflow))
    while pending:
        job = pending.pop()
        if job not in seen:
            seen.add(job)
            pending.extend(job_needs(job, workflow))
    if name in seen:
        raise AssertionError(f"{name} depends on itself")
    return sorted(seen, key=lambda job: (order.index(job) if job in order else len(order), job))


def job_runs(name: str, *, run_cancelled=False, workflow: Path | None = None, jobs: tuple | None = None,
             **context) -> bool:
    """Apply GitHub's status semantics: status functions, explicit or the
    implicit success() of a condition without one, read every ancestor."""
    expression = job_condition(name, workflow)
    dependencies = job_needs(name, workflow)
    references = set(re.findall(r"\bneeds\.([A-Za-z_][A-Za-z0-9_]*)\.", expression))
    if references - set(dependencies):
        raise AssertionError(f"{name} references undeclared needs: {references - set(dependencies)}")
    statuses = []
    for dependency in job_ancestors(name, workflow, jobs):
        key = f"needs_{dependency}_result"
        if key not in context:
            raise AssertionError(f"unsupplied dependency status: {key}")
        statuses.append(context[key])
    # Evaluate first even if implicit success is false: missing contexts must
    # never disappear behind a skipped dependency or short-circuited branch.
    condition = evaluate_condition(expression, statuses=statuses, run_cancelled=run_cancelled, **context)
    explicit_status = re.search(r"\b(?:always|success|failure|cancelled)\s*\(", expression)
    return condition and (bool(explicit_status)
                          or (not run_cancelled and all(s == "success" for s in statuses)))


# Dependency order: a candidate's build legs overlap exact-main CI, so they
# precede the gate that collection waits on.
JOBS = (
    "resolve_release", "build_binaries", "require_ci_green", "release_validate",
    "collect_candidate", "verify_release_assets", "publish_github_release",
    "publish_sdk_packages", "verify_crate_packages", "publish_registries",
)
WORK_JOBS = (
    "build_binaries", "collect_candidate", "verify_release_assets", "publish_github_release",
    "publish_sdk_packages", "verify_crate_packages", "publish_registries",
)
# meta-release.yml's jobs in dependency order: the published-floor check
# needs the CI gate; collection needs the floor check and the crate
# checksums; the GitHub release and the crates need the floor check; the
# trailing tier's addition needs the GitHub release, and nothing needs it.
META_JOBS = (
    "resolve_release", "build_binaries", "require_ci_green", "release_validate", "floor_check",
    "verify_release_assets", "verify_crate_packages", "collect_candidate", "publish_github_release",
    "add_trailing_tier", "publish_sdk_packages", "publish_registries",
)
# Its jobs that publish something (to GitHub or a registry).
META_PUBLICATION_JOBS = (
    "publish_github_release", "publish_sdk_packages", "publish_registries",
)


def protocol_context(mode="promote", publish=True, dry=False, *, event="workflow_dispatch",
                     tag="v0.8.31", jobs: tuple | None = None):
    return {
        "github_event_name": event,
        "github_ref": "refs/tags/v0.8.31" if event == "push" else "refs/heads/main",
        "inputs_release_mode": mode,
        "inputs_publish_release_packages": publish,
        "inputs_registry_dry_run": dry,
        "inputs_release_tag": tag,
        "github_event_inputs_publish_release_packages": str(publish).lower(),
        "github_event_inputs_registry_dry_run": str(dry).lower(),
        "github_event_inputs_release_tag": tag,
        "needs_resolve_release_outputs_mode": mode,
        "needs_resolve_release_outputs_publish_packages": str(publish).lower(),
        "needs_resolve_release_outputs_dry_run": str(dry).lower(),
        "needs_resolve_release_outputs_tag": tag,
        **{f"needs_{job}_result": "success" for job in (jobs or JOBS)},
    }


def release_results(context, failures=None, *, workflow: Path | None = None, jobs: tuple | None = None):
    """Run the actual job DAG with successful steps unless explicitly refused."""
    context = dict(context)
    results = {}
    for job in jobs or JOBS:
        ran = job_runs(job, workflow=workflow, jobs=jobs, **context)
        result = (failures or {}).get(job, "success") if ran else "skipped"
        results[job] = result
        context[f"needs_{job}_result"] = result
    return results


def meta_context(mode="promote", publish=True, dry=False, *, event="workflow_dispatch", tier="core", record="",
                 trailing_run=""):
    """protocol_context for meta-release.yml's jobs and its meta-v tags: a
    candidate's tier, the floor record its floor check bound ('' for none),
    and the trailing candidate's run a promotion was told of ('' for none)."""
    context = protocol_context(mode, publish, dry, event=event, tag="meta-v0.8.31", jobs=META_JOBS)
    context.update(needs_resolve_release_outputs_tier=tier, needs_floor_check_outputs_record=record,
                   needs_resolve_release_outputs_trailing_candidate_run=trailing_run)
    return context


def meta_results(context, failures=None):
    """release_results over meta-release.yml."""
    return release_results(context, failures, workflow=META_RELEASE_WORKFLOW, jobs=META_JOBS)


def github_script_body(step_name: str, job: str, workflow: Path | None = None) -> str:
    """An actions/github-script step's `script: |` body, extracted verbatim."""
    lines = step_block(step_name, job, workflow).splitlines()
    start = lines.index("          script: |")
    body: list[str] = []
    for line in lines[start + 1 :]:
        if line and not line.startswith("            "):
            break
        body.append(line[12:] if line else "")
    return "\n".join(body)


def ci_gate_script() -> str:
    """The require_ci_green github-script body, extracted verbatim."""
    return github_script_body("Refuse unless exact-main CI is already green for this commit", "require_ci_green")


def run_ci_gate(runs, release_sha="deadbeef", *, ci_bypass="false", raw_env=None):
    """Execute the gate under node against a stubbed workflow-run listing.

    The gate's decision lives in JavaScript, so asserting on its source text
    cannot distinguish "requires success" from "requires completion" - exactly
    the mutation that a string assertion lets through. This runs the real body.
    """
    harness = """
const RUNS = %s;
const calls = [];
const core = {
  info() {},
  setFailed(message) { calls.push({ kind: "setFailed", message }); },
  setOutput(name, value) { calls.push({ kind: "setOutput", name, value }); },
};
const context = { repo: { owner: "lukacf", repo: "meerkat-meta" } };
const github = {
  rest: { actions: { listWorkflowRuns: async (args) => {
    calls.push({ kind: "listWorkflowRuns", args });
    return { data: { workflow_runs: RUNS } };
  } } },
};
process.env.RELEASE_SHA = %s;
process.env.CI_BYPASS = %s;
Object.assign(process.env, %s);
(async () => {
%s
})().then(() => console.log(JSON.stringify(calls)));
""" % (
        json.dumps(runs),
        json.dumps(release_sha),
        json.dumps(ci_bypass),
        json.dumps(raw_env or {}),
        ci_gate_script(),
    )
    with fixture_directory() as tmp:
        script = Path(tmp) / "gate.mjs"
        script.write_text(harness)
        out = subprocess.run(
            ["node", str(script)], capture_output=True, text=True, check=True
        )
    return json.loads(out.stdout.strip().splitlines()[-1])


def workflow_permissions_without_comments() -> str:
    """The permissions block with comment lines removed.

    Asserting on raw text matched the explanatory comment above the key, so
    deleting `actions: read` left the test green. The prose is not the config.
    """
    head = RELEASE_WORKFLOW.read_text().split("jobs:", 1)[0]
    return "\n".join(
        line for line in head.splitlines() if not line.strip().startswith("#")
    )


PORTABILITY_SCRIPT = ROOT / "scripts/check-linux-release-binary-portability.sh"

# glibc shipped by each Debian release the container expression may name. The
# gate's default floor must equal the entry for the image in use; an image move
# to a codename missing here fails the parity test until the map is extended,
# which is the moment to decide the new floor deliberately.
CONTAINER_GLIBC = {"bullseye": "2.31", "bookworm": "2.36", "trixie": "2.41"}

# readelf --dyn-syms output shapes. GLIBC_2.4 (__stack_chk_fail) is in nearly
# every binary and sorts ABOVE "2.31" as text, below it as a version.
DYNSYMS_WITHIN_FLOOR = """\
Symbol table '.dynsym' contains 3 entries:
   Num:    Value          Size Type    Bind   Vis      Ndx Name
     1: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND memcpy@GLIBC_2.14 (2)
     2: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND __stack_chk_fail@GLIBC_2.4 (3)
     3: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND gettid@GLIBC_2.30 (4)
"""
# The v0.8.30 shape: std's pidfd spawn path bound to the runner's glibc 2.39.
DYNSYMS_ABOVE_FLOOR = DYNSYMS_WITHIN_FLOOR + (
    "     4: 0000000000000000     0 FUNC    WEAK   DEFAULT  UND pidfd_spawnp@GLIBC_2.39 (5)\n"
)
DYNAMIC_RUSTLS = """\
Dynamic section at offset 0x1000 contains 3 entries:
  Tag        Type                         Name/Value
 0x0000000000000001 (NEEDED)             Shared library: [libgcc_s.so.1]
 0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]
 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]
"""
DYNAMIC_OPENSSL = DYNAMIC_RUSTLS + (
    " 0x0000000000000001 (NEEDED)             Shared library: [libssl.so.3]\n"
    " 0x0000000000000001 (NEEDED)             Shared library: [libcrypto.so.3]\n"
)


def step_block(step_name: str, job: str = "build_binaries", workflow: Path | None = None) -> str:
    """The text of exactly one step, bounded by the next `- name:`."""
    lines = job_block(job, workflow).splitlines()
    start = lines.index(f"      - name: {step_name}")
    for offset, line in enumerate(lines[start + 1 :], start=start + 1):
        if line.startswith("      - name: "):
            return "\n".join(lines[start:offset])
    return "\n".join(lines[start:])


def step_script(step_name: str, job: str = "build_binaries", workflow: Path | None = None) -> str:
    """One step's `run: |` body, de-indented, verbatim."""
    lines = step_block(step_name, job, workflow).splitlines()
    run = lines.index("        run: |")
    body: list[str] = []
    for line in lines[run + 1 :]:
        if line and not line.startswith("          "):
            break
        body.append(line[10:] if line else "")
    return "\n".join(body)


def scalar(block: str, key: str, indent: str) -> str:
    """The raw value of the single `<indent><key>: value` line in a block."""
    matches = [line for line in block.splitlines() if line.startswith(f"{indent}{key}: ")]
    if len(matches) != 1:
        raise AssertionError(f"expected exactly one `{key}` line, found {len(matches)}")
    return matches[0].split(": ", 1)[1]


def matrix_targets(job: str = "build_binaries") -> list[str]:
    """Every build leg's target: the resolver emits one tier's legs from
    release-candidate.py BUILD_LEGS as the build_binaries matrix."""
    assert job == "build_binaries"
    return [leg["target"] for leg in release_candidate.BUILD_LEGS]


def evaluate_expression(expression: str, **context):
    """Evaluate a GitHub expression that yields a VALUE, under an explicit context.

    `evaluate_condition` collapses to bool. The `container:` image and the cache
    `key:` are strings built with the `cond && 'a' || 'b'` idiom, whose result
    is an operand, and Python's `and`/`or` return operands the same way. Any
    `matrix.*` name the caller did not supply raises rather than reading as ''.
    """
    translated = expression.replace("&&", " and ").replace("||", " or ")
    translated = re.sub(
        r"\bmatrix\.([A-Za-z_][A-Za-z0-9_-]*)",
        lambda m: "matrix_" + m.group(1).replace("-", "_"),
        translated,
    )
    translated = re.sub(r"contains\(([^,]+),\s*('[^']*')\)", r"(\2 in \1)", translated)
    missing = {
        name for name in re.findall(r"\bmatrix_[A-Za-z0-9_]+", translated) if name not in context
    }
    if missing:
        raise AssertionError(f"expression references unsupplied names: {sorted(missing)}")
    return eval(translated, {"__builtins__": {}}, dict(context))


def render_template(template: str, **context) -> str:
    """Substitute every `${{ expr }}` in a YAML scalar with its evaluated value."""
    return re.sub(
        r"\$\{\{\s*(.*?)\s*\}\}",
        lambda m: str(evaluate_expression(m.group(1), **context)),
        template,
    )


def run_portability_check(dynsyms: str, dynamic: str, *, floor: str | None = None,
                          binaries: list[str] | None = None) -> subprocess.CompletedProcess[str]:
    """Run the real gate against a fake `readelf`.

    The ELF the gate reads is the release artifact, which no test can build,
    and macOS has no readelf at all, so the readelf OUTPUT is the fixture: the
    script's decision is under test, not binutils. Only `rpc_gateway` exists
    on disk; other names in `binaries` exercise the missing-file path.
    """
    with fixture_directory() as tmp:
        root = Path(tmp)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        fake = bin_dir / "readelf"
        fake.write_text(
            """#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  --dyn-syms) printf '%s' "$FAKE_READELF_DYNSYMS" ;;
  -d) printf '%s' "$FAKE_READELF_DYNAMIC" ;;
  *) echo "fake readelf: unexpected arguments: $*" >&2; exit 99 ;;
esac
"""
        )
        fake.chmod(0o755)
        (root / "rpc_gateway").write_bytes(b"\x7fELF fixture")
        env = os.environ.copy()
        env["PATH"] = f"{bin_dir}:{env['PATH']}"
        env["FAKE_READELF_DYNSYMS"] = dynsyms
        env["FAKE_READELF_DYNAMIC"] = dynamic
        env.pop("META_GLIBC_FLOOR", None)
        if floor is not None:
            env["META_GLIBC_FLOOR"] = floor
        names = ["rpc_gateway"] if binaries is None else binaries
        return subprocess.run(
            [str(PORTABILITY_SCRIPT), *(str(root / name) for name in names)],
            env=env,
            capture_output=True,
            text=True,
        )


def run_portability_step(target: str, *, gate_status: int) -> tuple[subprocess.CompletedProcess[str], list[str]]:
    """Execute the `Check Linux binary portability` step body under bash.

    A fake gate script records what it was asked to check and exits with
    `gate_status`, so the test observes which binaries the step covers and
    whether a refusal propagates, rather than pattern-matching the YAML.
    """
    with fixture_directory() as tmp:
        root = Path(tmp)
        scripts = root / "scripts"
        scripts.mkdir()
        log = root / "calls.log"
        fake = scripts / "check-linux-release-binary-portability.sh"
        fake.write_text(
            '#!/usr/bin/env bash\nprintf "%s\\n" "$@" >> "$FAKE_GATE_LOG"\nexit "$FAKE_GATE_STATUS"\n'
        )
        fake.chmod(0o755)
        env = os.environ.copy()
        env.update({"TARGET": target, "FAKE_GATE_LOG": str(log), "FAKE_GATE_STATUS": str(gate_status)})
        result = subprocess.run(
            ["bash", "-c", step_script("Check Linux binary portability")],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
        )
        checked = log.read_text().splitlines() if log.exists() else []
    return result, checked


class NpmReleaseWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.fixtures = fixture_directory()
        self.root = self.fixtures.__enter__()
        self.addCleanup(self.fixtures.__exit__, None, None, None)
        self.bin = self.root / "bin"
        self.sdk = self.root / "sdk/typescript"
        self.bin.mkdir()
        self.sdk.mkdir(parents=True)
        (self.sdk / "package.json").write_text(
            json.dumps({"name": "@rkat/meta-sdk", "version": "0.8.0"}) + "\n"
        )
        self.log = self.root / "npm.log"
        npm = self.bin / "npm"
        npm.write_text(
            """#!/usr/bin/env bash
set -euo pipefail
command="$1"
shift
printf '%s\\n' "$command $*" >> "$FAKE_NPM_LOG"
case "$command" in
  install|config|run)
    exit 0
    ;;
  view)
    case "$FAKE_NPM_VIEW" in
      exact)
        printf '%s\\n' "$FAKE_NPM_VERSION"
        ;;
      mismatch)
        printf '%s\\n' "9.9.9"
        ;;
      missing)
        echo "npm error code E404" >&2
        echo "npm error 404 No match found for version 0.8.0" >&2
        exit 1
        ;;
      auth)
        echo "npm error code E401" >&2
        echo "npm error Unable to authenticate" >&2
        exit 1
        ;;
      network)
        echo "npm error code EAI_AGAIN" >&2
        exit 1
        ;;
    esac
    ;;
  publish)
    if [[ "${FAKE_NPM_PUBLISH_STATUS:-0}" != "0" ]]; then
      echo "npm error publish failed" >&2
      exit "$FAKE_NPM_PUBLISH_STATUS"
    fi
    ;;
esac
"""
        )
        npm.chmod(0o755)

    def run_publish(
        self,
        view: str,
        *,
        dry_run: bool = False,
        publish_status: int = 0,
    ) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        env.update(
            {
                "PATH": f"{self.bin}:{env['PATH']}",
                "NODE_AUTH_TOKEN": "test-token",
                "REGISTRY_DRY_RUN": "true" if dry_run else "false",
                "FAKE_NPM_LOG": str(self.log),
                "FAKE_NPM_VIEW": view,
                "FAKE_NPM_VERSION": "0.8.0",
                "FAKE_NPM_PUBLISH_STATUS": str(publish_status),
                "NPM_VIEW_STDERR": str(self.root / "npm.stderr"),
            }
        )
        return subprocess.run(
            ["bash", "-c", typescript_publish_script()],
            cwd=self.sdk,
            env=env,
            capture_output=True,
            text=True,
        )

    def npm_commands(self) -> list[str]:
        return self.log.read_text().splitlines()

    def test_exact_published_version_is_skipped(self):
        result = self.run_publish("exact")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("@rkat/meta-sdk@0.8.0: already published, skipping", result.stdout)
        self.assertTrue(any(command.startswith("view ") for command in self.npm_commands()))
        self.assertFalse(any(command.startswith("publish ") for command in self.npm_commands()))

    def test_explicit_exact_version_404_publishes(self):
        result = self.run_publish("missing")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(any(command.startswith("publish ") for command in self.npm_commands()))

    def test_registry_auth_failure_is_not_treated_as_missing(self):
        result = self.run_publish("auth")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("E401", result.stderr)
        self.assertFalse(any(command.startswith("publish ") for command in self.npm_commands()))

    def test_network_failure_is_not_treated_as_missing(self):
        result = self.run_publish("network")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("EAI_AGAIN", result.stderr)
        self.assertFalse(any(command.startswith("publish ") for command in self.npm_commands()))

    def test_dry_run_never_queries_or_uploads_a_public_version(self):
        result = self.run_publish("auth", dry_run=True)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("publish --access public --dry-run", self.npm_commands())
        self.assertFalse(any(command.startswith("view ") for command in self.npm_commands()))
        self.assertNotIn("publish --access public", self.npm_commands())

    def test_unexpected_exact_query_response_fails_closed(self):
        result = self.run_publish("mismatch")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unexpected version", result.stderr)
        self.assertFalse(any(command.startswith("publish ") for command in self.npm_commands()))

    def test_genuine_publish_failure_is_preserved(self):
        result = self.run_publish("missing", publish_status=23)

        self.assertEqual(result.returncode, 23)
        self.assertIn("publish failed", result.stderr)


class RegistryReadbackWorkflowTests(unittest.TestCase):
    def test_exact_registry_readback_runs_after_all_publish_steps(self):
        workflow = RELEASE_WORKFLOW.read_text()
        verification = "      - name: Verify exact packages are public on every registry"

        self.assertIn(verification, workflow)
        self.assertLess(workflow.index("      - name: Publish Rust crate"), workflow.index(verification))
        self.assertLess(workflow.index("      - name: Publish Python SDK"), workflow.index(verification))
        self.assertLess(workflow.index("      - name: Publish TypeScript SDK"), workflow.index(verification))
        self.assertIn("python scripts/verify-published-registries.py --version", workflow)
        readback = step_block("Verify exact packages are public on every registry", "publish_registries")
        condition = scalar(readback, "if", "        ")
        for dry in ("false", "true", ""):
            with self.subTest(dry=dry):
                self.assertEqual(
                    evaluate_condition(condition, needs_resolve_release_outputs_dry_run=dry),
                    dry == "false",
                )
        self.assertIn("publish_sdk_packages", job_needs("publish_registries"))
        self.assertIn(
            "(needs.publish_sdk_packages.result == 'success' || "
            "needs.publish_sdk_packages.result == 'failure')",
            job_condition("publish_registries"),
        )
        # The crates no longer wait for SDK success, so this readback is what
        # keeps a missing registry failing the run: it stays in the crate job,
        # gated only on a real publication, and runs the all-registry verifier.
        self.assertEqual(condition, "needs.resolve_release.outputs.dry_run == 'false'")
        self.assertIn('python scripts/verify-published-registries.py --version "$VERSION"',
                      step_script("Verify exact packages are public on every registry",
                                  "publish_registries"))
        self.assertNotIn("continue-on-error:", job_block("publish_registries"))


class RegistryPublicationShellTests(unittest.TestCase):
    """No package tooling runs: the workflow shell drives recording stubs."""

    VERIFIED = {"VERIFIED_EXTENSION_SHA256": "e" * 64, "VERIFIED_META_SHA256": "f" * 64}

    def run_script(self, step, job, *, dry=False, status=0, output="published", verify_status=0):
        with fixture_directory() as root:
            bin_dir = root / "bin"
            scripts = root / "scripts"
            bin_dir.mkdir()
            scripts.mkdir()
            log = root / "commands.jsonl"
            stub = (
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                "with open(os.environ['COMMAND_LOG'], 'a') as stream:\n"
                "    stream.write(json.dumps(sys.argv) + '\\n')\n"
                "if sys.argv[1:2] == ['-c']:\n"
                "    print('0.8.31')\n"
                "elif sys.argv[1:2] == ['scripts/verify-published-registries.py']:\n"
                "    sys.exit(int(os.environ['VERIFY_STATUS']))\n"
                "else:\n"
                "    print(os.environ['COMMAND_OUTPUT'])\n"
                "    sys.exit(int(os.environ['COMMAND_STATUS']))\n"
            )
            for executable in (bin_dir / "python", scripts / "repo-cargo"):
                executable.write_text(stub)
                executable.chmod(0o755)
            script = step_script(step, job).replace(
                "${{ needs.resolve_release.outputs.dry_run }}", str(dry).lower()
            )
            result = subprocess.run(
                ["bash", "-c", script], cwd=root, capture_output=True, text=True,
                env={**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}",
                     "COMMAND_LOG": str(log), "COMMAND_STATUS": str(status),
                     "COMMAND_OUTPUT": output, "VERIFY_STATUS": str(verify_status),
                     "RELEASE_VERSION": "0.8.31", **self.VERIFIED},
            )
            commands = ([json.loads(line)[1:] for line in log.read_text().splitlines()]
                        if log.exists() else [])
            return result, commands

    def test_python_rehearsal_builds_and_checks_but_never_uploads(self):
        for dry in (False, True):
            with self.subTest(dry=dry):
                result, commands = self.run_script("Publish Python SDK", "publish_sdk_packages", dry=dry)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(["-m", "build"], commands)
                self.assertIn(["-m", "twine", "check", "dist/*"], commands)
                self.assertEqual(
                    ["-m", "twine", "upload", "--skip-existing", "dist/*"] in commands, not dry
                )

    def test_crate_rehearsal_passes_dry_run_and_locked_to_the_real_step(self):
        result, commands = self.run_script("Publish Rust crate", "publish_registries", dry=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(commands, [["publish", "-p", "meerkat-meta", "--locked", "--no-verify", "--dry-run"]])

    def test_crate_package_exists_is_success_but_other_errors_keep_their_status(self):
        for output, status, expected in (
            ("published", 0, 0), ("already exists", 101, 0),
            ("already uploaded", 101, 0), ("unauthorized", 23, 23), ("network unavailable", 7, 7),
        ):
            with self.subTest(output=output):
                result, commands = self.run_script(
                    "Publish Rust crate", "publish_registries", status=status, output=output
                )
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
                self.assertEqual(commands[0], ["publish", "-p", "meerkat-meta", "--locked", "--no-verify"])
                if output.startswith("already"):
                    # A version already on crates.io must be the verified bytes.
                    self.assertEqual(commands[1:], [[
                        "scripts/verify-published-registries.py", "--version", "0.8.31", "--only-crates",
                        "--crate-sha256", "meerkat-meta=" + "f" * 64]])
                else:
                    self.assertEqual(commands[1:], [])

    def test_an_already_published_crate_with_other_bytes_fails_the_step(self):
        for step, crate in (("Publish Rust crate", "meerkat-meta"),
                            ("Publish extension document crate", "meta-extension-state")):
            with self.subTest(step=step):
                result, commands = self.run_script(step, "publish_registries", status=101,
                                                   output="crate version already exists", verify_status=1)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("--only-crates", commands[-1])
                self.assertIn(crate, commands[-1][-1])

    def test_publication_packages_again_and_matches_the_verified_bytes_before_upload(self):
        bind = step_block("Bind the crates to the verified bytes", "publish_registries")
        block = job_block("publish_registries")
        self.assertLess(block.index("- name: Bind the crates to the verified bytes"),
                        block.index("- name: Publish extension document crate"))
        script = step_script("Bind the crates to the verified bytes", "publish_registries")
        self.assertIn("scripts/repo-cargo package -p meta-extension-state -p meerkat-meta --locked --no-verify",
                      script)
        for variable in ("VERIFIED_EXTENSION_SHA256: ${{ needs.verify_crate_packages.outputs.extension_sha256 }}",
                         "VERIFIED_META_SHA256: ${{ needs.verify_crate_packages.outputs.meta_sha256 }}"):
            self.assertIn(variable, block)
        self.assertNotIn("CARGO_REGISTRY_TOKEN", bind)
        with fixture_directory() as root:
            package = root / "target/package"
            package.mkdir(parents=True)
            scripts = root / "scripts"
            scripts.mkdir()
            (scripts / "repo-cargo").write_text("#!/usr/bin/env bash\nexit 0\n")
            (scripts / "repo-cargo").chmod(0o755)
            files = {}
            for crate in ("meta-extension-state", "meerkat-meta"):
                files[crate] = package / f"{crate}-0.8.31.crate"
                files[crate].write_bytes(crate.encode())
            sums = {crate: hashlib.sha256(path.read_bytes()).hexdigest() for crate, path in files.items()}
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target"), "RELEASE_VERSION": "0.8.31",
                   "VERIFIED_EXTENSION_SHA256": sums["meta-extension-state"],
                   "VERIFIED_META_SHA256": sums["meerkat-meta"]}
            ok = subprocess.run(["bash", "-c", script], cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            for name, value in (("VERIFIED_META_SHA256", "0" * 64), ("VERIFIED_EXTENSION_SHA256", "")):
                with self.subTest(mismatch=name):
                    bad = subprocess.run(["bash", "-c", script], cwd=root, env={**env, name: value},
                                         capture_output=True, text=True)
                    self.assertNotEqual(bad.returncode, 0)

    def test_crate_verification_records_the_verified_checksums(self):
        block = job_block("verify_crate_packages")
        self.assertIn("extension_sha256: ${{ steps.crates.outputs.extension_sha256 }}", block)
        self.assertIn("meta_sha256: ${{ steps.crates.outputs.meta_sha256 }}", block)
        verify = block.index("- name: Verify the packaged crates build")
        self.assertLess(verify, block.index("- name: Record the verified crate checksums"))

    def test_registry_readback_uses_workspace_version_and_preserves_refusals(self):
        for status in (0, 23):
            with self.subTest(status=status):
                result, commands = self.run_script(
                    "Verify exact packages are public on every registry", "publish_registries",
                    status=status, verify_status=status,
                )
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual(commands[-1],
                                 ["scripts/verify-published-registries.py", "--version", "0.8.31",
                                  "--crate-sha256", "meta-extension-state=" + "e" * 64,
                                  "--crate-sha256", "meerkat-meta=" + "f" * 64])
                self.assertIn('["workspace"]["package"]["version"]', commands[0][-1])


class DocsPublicationWorkflowTests(unittest.TestCase):
    """Documentation mirrors main; releases no longer publish docs."""

    def test_release_workflow_no_longer_dispatches_documentation(self):
        workflow = RELEASE_WORKFLOW.read_text()
        self.assertNotIn("publish_docs:", workflow)
        self.assertNotIn("meta-release-published", workflow)
        self.assertNotIn("repos/lukacf/meerkat/dispatches", workflow)

    def test_docs_are_mirrored_from_the_tree_without_a_dispatch(self):
        # Meta lives under meta/ in the Meerkat repository: the root workflow
        # publish-meta-docs.yml mirrors meta/docs on every push to main that
        # changes it, so Meta dispatches nothing.
        self.assertFalse(RELEASE_WORKFLOW.with_name("publish-docs.yml").exists())
        mirror = (ROOT.parent / ".github/workflows/publish-meta-docs.yml").read_text()
        self.assertIn('- "meta/docs/**"', mirror)
        self.assertNotIn("repository_dispatch", mirror)


class ReleaseProtocolConditionsTests(unittest.TestCase):
    """Exercise raw conditions and actual dependency skipping, without a resolver.

    The helper suite owns input rejection. Artificial outputs here deliberately
    bypass it to prove the workflow's separate event/mode publication boundary.
    """

    def test_complete_event_mode_boolean_dag_matrix(self):
        for event, mode, publish, dry, tag in itertools.product(
            ("push", "workflow_dispatch"),
            ("tag", "candidate", "promote", "existing", "assets", "unknown", ""),
            (False, True), (False, True), ("", "v0.8.31"),
        ):
            with self.subTest(event=event, mode=mode, publish=publish, dry=dry, tag=tag):
                results = release_results(protocol_context(mode, publish, dry, event=event, tag=tag))
                expected = set()
                if event == "workflow_dispatch":
                    if mode == "candidate":
                        expected = {"build_binaries", "collect_candidate"}
                    elif mode == "promote":
                        expected = {"verify_release_assets"}
                        if not dry:
                            expected.add("publish_github_release")
                        if publish:
                            expected.update(("publish_sdk_packages", "verify_crate_packages",
                                             "publish_registries"))
                    elif mode == "existing" and publish:
                        expected = {"publish_sdk_packages", "verify_crate_packages", "publish_registries"}
                        if not dry:
                            expected.add("verify_release_assets")
                    elif mode == "assets" and not publish and not dry:
                        expected = {"publish_github_release"}
                # Tag/input validity belongs to resolve_release's tests. Here
                # all resolver outputs are trusted artificial values, including
                # an empty tag, so this tests raw job conditions independently.
                actual = {job for job in WORK_JOBS if results[job] == "success"}
                self.assertEqual(actual, expected)

    def test_tag_events_cannot_reach_any_work_job_with_artificial_promotion_outputs(self):
        for mode, publish, dry in itertools.product(
            ("tag", "candidate", "promote", "existing", "assets"),
            ("", False, True), ("", False, True),
        ):
            context = protocol_context(mode, publish, dry, event="push")
            for job in WORK_JOBS:
                with self.subTest(job=job, mode=mode, publish=publish, dry=dry):
                    self.assertFalse(job_runs(job, **context))

    def test_candidate_cannot_publish_even_with_all_upstreams_success_and_any_flags(self):
        for publish, dry in itertools.product((False, True, ""), repeat=2):
            for job in WORK_JOBS[2:]:
                with self.subTest(job=job, publish=publish, dry=dry):
                    self.assertFalse(job_runs(job, **protocol_context("candidate", publish, dry)))

    def test_assets_mode_allows_only_false_false_and_never_packages_or_docs(self):
        for publish, dry in itertools.product((False, True, ""), repeat=2):
            context = protocol_context("assets", publish, dry)
            for job in WORK_JOBS:
                with self.subTest(job=job, publish=publish, dry=dry):
                    self.assertEqual(
                        job_runs(job, **context),
                        job == "publish_github_release" and publish is False and dry is False,
                    )

    def test_failed_or_skipped_gate_cascades_through_every_lane(self):
        for mode, publish, dry, upstream, status in itertools.product(
            ("candidate", "promote", "existing", "assets"),
            (False, True), (False, True),
            ("resolve_release", "require_ci_green", "release_validate"),
            ("failure", "skipped", "cancelled"),
        ):
            with self.subTest(mode=mode, publish=publish, dry=dry, upstream=upstream, status=status):
                results = release_results(
                    protocol_context(mode, publish, dry), failures={upstream: status}
                )
                # A candidate's legs build beside exact-main CI; a failed CI
                # gate or validation still binds, attests and publishes nothing.
                overlap = {"build_binaries"} if mode == "candidate" and upstream != "resolve_release" else set()
                self.assertEqual({job for job in WORK_JOBS if results[job] == "success"}, overlap)

    def test_candidate_builds_overlap_ci_and_collection_refuses_without_green_ci(self):
        """The legs need only the resolver; the CI gate runs after every leg
        succeeded and before validation and collection, and refuses rather
        than waits (ExactMainCiGateTests run its script)."""
        self.assertEqual(job_needs("build_binaries"), ["resolve_release"])
        self.assertEqual(job_needs("require_ci_green"), ["resolve_release", "build_binaries"])
        self.assertEqual(job_needs("collect_candidate"),
                         ["resolve_release", "require_ci_green", "release_validate", "build_binaries"])
        for gate in ("failure", "cancelled", "skipped"):
            with self.subTest(gate=gate):
                results = release_results(protocol_context("candidate"), {"require_ci_green": gate})
                self.assertEqual(results["build_binaries"], "success")
                self.assertEqual(results["collect_candidate"], "skipped")
        # A failed leg never reaches the gate, so nothing is bound either.
        results = release_results(protocol_context("candidate"), {"build_binaries": "failure"})
        self.assertEqual((results["require_ci_green"], results["collect_candidate"]), ("skipped", "skipped"))

    def test_the_ci_gate_runs_after_candidate_builds_and_first_in_every_other_mode(self):
        self.assertIn("!cancelled()", job_condition("require_ci_green"))
        for mode in ("candidate", "promote", "existing", "assets", "tag"):
            for resolved, built in itertools.product(("success", "failure", "skipped", "cancelled"), repeat=2):
                context = protocol_context(mode, event="push" if mode == "tag" else "workflow_dispatch")
                context.update(needs_resolve_release_result=resolved, needs_build_binaries_result=built)
                expected = resolved == "success" and built == ("success" if mode == "candidate" else "skipped")
                with self.subTest(mode=mode, resolved=resolved, built=built):
                    self.assertEqual(job_runs("require_ci_green", **context), expected)

    def test_full_publication_stops_at_each_failed_boundary(self):
        for upstream, downstream in (
            ("verify_release_assets", ("publish_github_release", "publish_sdk_packages",
                                       "publish_registries")),
            ("publish_github_release", ("publish_sdk_packages", "publish_registries")),
            ("publish_sdk_packages", ("publish_registries",)),
            ("verify_crate_packages", ("publish_registries",)),
        ):
            for status in ("failure", "skipped", "cancelled"):
                with self.subTest(upstream=upstream, status=status):
                    results = release_results(protocol_context(), {upstream: status})
                    # A failed SDK registry no longer stops the crates; a
                    # skipped or cancelled SDK job still does.
                    ran = (upstream, status) == ("publish_sdk_packages", "failure")
                    for job in downstream:
                        self.assertEqual(results[job], "success" if ran else "skipped", job)
                    self.assertEqual(results["build_binaries"], "skipped")

    def test_actual_condition_success_guards_across_all_dependency_results(self):
        scenarios = (
            ("publish_github_release", "promote", True, False,
             {"release_validate", "verify_release_assets"}),
            ("publish_github_release", "assets", False, False, {"release_validate"}),
            ("publish_sdk_packages", "promote", True, False,
             {"release_validate", "verify_release_assets", "publish_github_release"}),
            ("publish_sdk_packages", "promote", True, True,
             {"release_validate", "verify_release_assets"}),
            ("publish_sdk_packages", "existing", True, False,
             {"release_validate", "verify_release_assets"}),
            ("publish_sdk_packages", "existing", True, True, {"release_validate"}),
            ("publish_registries", "promote", True, False,
             {"release_validate", "verify_release_assets", "publish_github_release", "publish_sdk_packages",
              "verify_crate_packages"}),
            ("publish_registries", "promote", True, True,
             {"release_validate", "verify_release_assets", "publish_sdk_packages", "verify_crate_packages"}),
            ("publish_registries", "existing", True, False,
             {"release_validate", "verify_release_assets", "publish_sdk_packages", "verify_crate_packages"}),
            ("publish_registries", "existing", True, True,
             {"release_validate", "publish_sdk_packages", "verify_crate_packages"}),
        )
        # publish_registries follows an SDK job that ran, whether it succeeded
        # or failed; a skipped or cancelled SDK job still stops it.
        accepted = {("publish_registries", "publish_sdk_packages"): ("success", "failure")}
        for job, mode, publish, dry, required in scenarios:
            self.assertIn("!cancelled()", job_condition(job))
            # resolve_release is already required by validation (and by the
            # registry DAG for docs). Its failure cascade is tested above.
            dependencies = [need for need in job_needs(job) if need != "resolve_release"]
            for statuses in itertools.product(("success", "failure", "skipped", "cancelled"),
                                              repeat=len(dependencies)):
                context = protocol_context(mode, publish, dry)
                results = dict(zip(dependencies, statuses))
                context.update({f"needs_{need}_result": value for need, value in results.items()})
                with self.subTest(job=job, mode=mode, dry=dry, results=results):
                    self.assertEqual(
                        job_runs(job, **context),
                        all(results[need] in accepted.get((job, need), ("success",))
                            for need in required),
                    )

    def test_jobs_run_only_when_every_declared_need_succeeded(self):
        # build_binaries keeps the implicit success(): its only ancestor is the
        # resolver. Every other job has an ancestor that some mode skips, so it
        # states each need's result under !cancelled() (GitHubSkipPropagationTests).
        self.assertNotIn("always()", job_condition("build_binaries"))
        for job, mode in (("release_validate", "candidate"), ("release_validate", "promote"),
                          ("build_binaries", "candidate"), ("collect_candidate", "candidate"),
                          ("verify_release_assets", "promote"), ("verify_crate_packages", "promote")):
            if job != "build_binaries":
                self.assertIn("!cancelled()", job_condition(job))
            for statuses in itertools.product(("success", "failure", "skipped", "cancelled"),
                                              repeat=len(job_needs(job))):
                context = protocol_context(mode)
                context.update({f"needs_{need}_result": value
                                for need, value in zip(job_needs(job), statuses)})
                with self.subTest(job=job, mode=mode, statuses=statuses):
                    self.assertEqual(job_runs(job, **context), all(s == "success" for s in statuses))

    def test_tag_mode_stops_before_heavy_validation(self):
        results = release_results(protocol_context("tag", event="push"))
        self.assertEqual(results["require_ci_green"], "success")
        self.assertEqual(results["release_validate"], "skipped")
        self.assertTrue(all(results[job] == "skipped" for job in WORK_JOBS))

    def test_registry_retry_never_calls_the_github_publisher(self):
        for dry in (False, True):
            context = protocol_context("existing", True, dry)
            results = release_results(context)
            self.assertEqual(results["publish_github_release"], "skipped")
            self.assertEqual(results["publish_sdk_packages"], "success")
            self.assertEqual(results["publish_registries"], "success")
            self.assertEqual(results["verify_release_assets"], "skipped" if dry else "success")
            for status in ("failure", "skipped"):
                failed = release_results(context, {"verify_release_assets": status})
                self.assertEqual(failed["publish_sdk_packages"], "success" if dry else "skipped")

    def test_promotion_rehearsals_always_require_verified_candidate(self):
        for publish in (False, True):
            for status in ("failure", "skipped", "cancelled"):
                results = release_results(protocol_context("promote", publish, True),
                                          {"verify_release_assets": status})
                for job in ("publish_github_release", "publish_sdk_packages",
                            "publish_registries"):
                    self.assertEqual(results[job], "skipped", (publish, status, job))


class GitHubSkipPropagationTests(unittest.TestCase):
    """GitHub reads a job's status functions over every ancestor, not only its
    declared needs, and a condition without one gets an implicit success().
    A job below a skipped ancestor therefore skips unless it states its needs'
    results under an explicit status function. v0.9.2 promotion run 38983785773
    and asset recovery run 38984295785 ran nothing after the CI gate this way,
    while the declared-needs-only model here still passed.
    """

    # Each dispatch mode, and the tag event, with the exact jobs that run.
    # Both candidate tiers share one DAG: no job condition reads the tier.
    BASE = {"resolve_release", "require_ci_green"}
    MODES = (
        ("candidate core", "candidate", False, False, "workflow_dispatch",
         {"build_binaries", "release_validate", "collect_candidate"}),
        ("candidate trailing", "candidate", False, False, "workflow_dispatch",
         {"build_binaries", "release_validate", "collect_candidate"}),
        ("promote", "promote", True, False, "workflow_dispatch",
         {"release_validate", "verify_release_assets", "publish_github_release",
          "publish_sdk_packages", "verify_crate_packages", "publish_registries"}),
        ("promote without registries", "promote", False, False, "workflow_dispatch",
         {"release_validate", "verify_release_assets", "publish_github_release"}),
        ("promote rehearsal", "promote", True, True, "workflow_dispatch",
         {"release_validate", "verify_release_assets", "publish_sdk_packages",
          "verify_crate_packages", "publish_registries"}),
        ("assets", "assets", False, False, "workflow_dispatch",
         {"release_validate", "publish_github_release"}),
        ("existing registry retry", "existing", True, False, "workflow_dispatch",
         {"release_validate", "verify_release_assets", "publish_sdk_packages",
          "verify_crate_packages", "publish_registries"}),
        ("existing rehearsal", "existing", True, True, "workflow_dispatch",
         {"release_validate", "publish_sdk_packages", "verify_crate_packages",
          "publish_registries"}),
        ("tag", "tag", False, False, "push", set()),
    )

    def test_every_mode_runs_its_jobs_under_github_skip_propagation(self):
        for label, mode, publish, dry, event, expected in self.MODES:
            with self.subTest(mode=label):
                results = release_results(protocol_context(mode, publish, dry, event=event))
                self.assertEqual({job for job, result in results.items() if result == "success"},
                                 self.BASE | expected)
                self.assertEqual({job for job, result in results.items() if result == "skipped"},
                                 set(JOBS) - self.BASE - expected)

    def test_no_job_condition_reads_the_candidate_tier(self):
        for job in JOBS:
            with self.subTest(job=job):
                self.assertNotIn("outputs.tier", job_condition(job))

    def test_status_functions_read_every_ancestor_not_only_declared_needs(self):
        self.assertEqual(job_ancestors("release_validate"),
                         ["resolve_release", "build_binaries", "require_ci_green"])
        self.assertEqual(job_ancestors("build_binaries"), ["resolve_release"])
        # The facts of promotion run 38983785773: the resolver and the CI gate
        # succeeded, the candidate legs were skipped.
        context = protocol_context("promote")
        context.update(needs_build_binaries_result="skipped")
        statuses = [context[f"needs_{job}_result"] for job in job_ancestors("release_validate")]
        self.assertTrue(all(context[f"needs_{need}_result"] == "success"
                            for need in job_needs("release_validate")))
        # The v0.9.2 condition had no status function: GitHub skipped it.
        self.assertFalse(evaluate_condition(
            "success() && needs.resolve_release.outputs.mode != 'tag'", statuses=statuses, **context))
        self.assertTrue(job_runs("release_validate", **context))

    def test_jobs_below_a_skippable_ancestor_state_every_need_under_a_status_function(self):
        # Only the resolver can never be skipped; any other ancestor is skipped
        # in some mode (build_binaries outside candidate mode, and so on down).
        for job in JOBS:
            if not set(job_ancestors(job)) - {"resolve_release"}:
                continue
            condition = job_condition(job)
            with self.subTest(job=job):
                self.assertRegex(condition, r"\b(?:always|success|failure|cancelled)\s*\(")
                for need in job_needs(job):
                    self.assertIn(f"needs.{need}.result", condition)

    def test_a_cancelled_run_starts_no_job_after_its_cancellation(self):
        # always() starts a job whose needs succeeded even after the run was
        # cancelled, so a cancelled promotion could still publish. Every job
        # condition uses !cancelled() as its status function instead.
        for job in JOBS:
            with self.subTest(job=job):
                self.assertNotRegex(job_condition(job), r"\balways\s*\(")
        for label, mode, publish, dry, event, expected in self.MODES:
            context = protocol_context(mode, publish, dry, event=event)
            results = release_results(context)
            context.update({f"needs_{job}_result": result for job, result in results.items()})
            for job in sorted((self.BASE | expected) - {"resolve_release"}):
                with self.subTest(mode=label, job=job):
                    self.assertTrue(job_runs(job, **context))
                    self.assertFalse(job_runs(job, run_cancelled=True, **context))
        # The model is exercised, not assumed: always() ignores the cancel.
        context = protocol_context("promote")
        self.assertTrue(evaluate_condition("always() && true", run_cancelled=True, **context))
        self.assertFalse(evaluate_condition("!cancelled() && true", run_cancelled=True, **context))


class WorkflowExtractorTests(unittest.TestCase):
    def test_bounded_jobs_and_steps_cannot_borrow_guards_from_their_neighbors(self):
        block = job_block("publish_sdk_packages")
        self.assertNotIn("publish_registries:", block)
        self.assertNotIn("Publish Rust crate", block)
        step = step_block("Checkout immutable source", "verify_release_assets")
        self.assertNotIn("github.workflow_sha", step)
        self.assertNotIn("Checkout immutable workflow tools", step)
        with self.assertRaises(ValueError):
            step_script("Checkout immutable source", "verify_release_assets")

    def test_missing_context_fails_even_in_short_circuited_or_skipped_conditions(self):
        with self.assertRaisesRegex(AssertionError, "unsupplied"):
            evaluate_condition("false && needs.resolve_release.outputs.missing == 'true'")
        context = protocol_context()
        context.pop("needs_resolve_release_outputs_mode")
        context["needs_release_validate_result"] = "skipped"
        with self.assertRaisesRegex(AssertionError, "unsupplied"):
            job_runs("verify_release_assets", **context)
        with self.assertRaisesRegex(AssertionError, "unsupplied"):
            job_runs("require_ci_green")

    def test_boolean_inequality_and_status_functions_are_not_relaxed(self):
        self.assertTrue(evaluate_condition("!false && true != false && always()"))
        self.assertFalse(evaluate_condition("success()", statuses=("skipped",)))
        self.assertTrue(evaluate_condition("failure()", statuses=("failure",)))
        self.assertTrue(evaluate_condition("cancelled()", run_cancelled=True))
        self.assertFalse(evaluate_condition("cancelled()", statuses=("cancelled",)))
        self.assertFalse(evaluate_condition("success()", statuses=("success",), run_cancelled=True))
        with self.assertRaisesRegex(AssertionError, "unsupported"):
            evaluate_condition("unknownFunction()")
        with self.assertRaisesRegex(AssertionError, "unsupported"):
            evaluate_condition("1 + 1")


class ImmutableReleaseWorkflowTests(unittest.TestCase):
    def test_protocol_inputs_have_safe_compatibility_defaults(self):
        head = RELEASE_WORKFLOW.read_text().split("jobs:", 1)[0]
        self.assertIn("options: [existing, candidate, promote, assets]", head)
        self.assertIn("default: existing", head)
        for name in ("source_sha", "artifact_selection", "release_tag"):
            self.assertIn(f"      {name}:", head)
        for name in ("publish_release_packages", "registry_dry_run"):
            start = head.index(f"      {name}:")
            block = re.split(r"\n      \w+:", head[start:], maxsplit=1)[0]
            self.assertIn("default: false", block)
            self.assertIn("type: boolean", block)

    def test_resolver_is_the_only_authority_for_source_and_flags(self):
        resolve = job_block("resolve_release")
        for output in ("mode", "sha", "version", "tag", "publish_packages", "dry_run", "ci_bypass"):
            self.assertIn(f"      {output}: ${{{{ steps.resolve.outputs.{output} }}}}", resolve)
        self.assertIn("run: python3 scripts/release-candidate.py resolve", resolve)
        for variable, input_name in (
            ("RELEASE_MODE", "release_mode"), ("SOURCE_SHA", "source_sha"),
            ("RELEASE_TAG", "release_tag"), ("ARTIFACT_SELECTION", "artifact_selection"),
            ("PUBLISH_RELEASE_PACKAGES", "publish_release_packages"),
            ("REGISTRY_DRY_RUN", "registry_dry_run"),
        ):
            self.assertIn(f"{variable}: ${{{{ inputs.{input_name} }}}}", resolve)
        for job in JOBS[1:]:
            with self.subTest(job=job):
                block = job_block(job)
                self.assertNotRegex(
                    block,
                    r"(?:github\.event\.)?inputs\.(?:release_mode|source_sha|release_tag|"
                    r"publish_release_packages|registry_dry_run)\b",
                )
                self.assertNotIn("github.ref_name", block)
                self.assertNotIn("github.sha", block)

    def test_every_checkout_uses_the_immutable_source_or_separate_workflow_tools(self):
        for job in JOBS:
            lines = job_block(job).splitlines()
            for index, line in enumerate(lines):
                if "uses: actions/checkout@" not in line:
                    continue
                name = lines[index - 1].split("- name: ", 1)[1]
                block = step_block(name, job)
                with self.subTest(job=job, step=name):
                    expected = ("${{ github.workflow_sha }}"
                                if name == "Checkout immutable workflow tools"
                                else "${{ needs.resolve_release.outputs.sha }}")
                    self.assertEqual(scalar(block, "ref", "          "), expected)
                    if name == "Checkout immutable workflow tools" and job != "resolve_release":
                        self.assertEqual(scalar(block, "path", "          "), ".release-tools")
        self.assertIn("Checkout immutable workflow tools", job_block("resolve_release"))

    def test_old_source_verifiers_and_publisher_use_pinned_tools_not_source_scripts(self):
        for job in ("verify_release_assets", "publish_github_release"):
            block = job_block(job)
            self.assertIn("Checkout immutable source", block)
            self.assertIn("Checkout immutable workflow tools", block)
            commands = re.findall(r"python3 (\S*release-candidate\.py) (\S+)", block)
            self.assertTrue(commands)
            self.assertTrue(all(path == ".release-tools/scripts/release-candidate.py"
                                for path, _ in commands))
            for variable, output in (("RELEASE_MODE", "mode"), ("RELEASE_SHA", "sha"),
                                     ("RELEASE_VERSION", "version"), ("RELEASE_TAG", "tag"),
                                     ("REGISTRY_DRY_RUN", "dry_run")):
                self.assertIn(f"{variable}: ${{{{ needs.resolve_release.outputs.{output} }}}}", block)

    def test_candidate_preserves_full_locked_matrix_and_signs_before_archiving(self):
        self.assertEqual(set(matrix_targets()), {
            "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin",
            "x86_64-apple-darwin", "x86_64-pc-windows-msvc",
        })
        # Each candidate run builds exactly its tier's legs, from the resolver.
        self.assertIn("      matrix: ${{ fromJSON(needs.resolve_release.outputs.build_matrix) }}\n",
                      job_block("build_binaries") + "\n")
        self.assertIn("      build_matrix: ${{ steps.resolve.outputs.build_matrix }}\n", job_block("resolve_release"))
        self.assertIn("      tier: ${{ steps.resolve.outputs.tier }}\n", job_block("resolve_release"))
        self.assertIn("RELEASE_TIER: ${{ inputs.candidate_tier }}",
                      step_block("Resolve release mode and source", "resolve_release"))
        for tier, targets in release_candidate.assets.TIER_TARGETS.items():
            matrix = release_candidate.build_matrix(tier)
            self.assertEqual([leg["target"] for leg in matrix["include"]], list(targets))
            for leg in matrix["include"]:
                self.assertEqual(set(leg), {"runs-on", "target", "archive_ext"})
        script = step_script("Build gateway binaries")
        self.assertEqual(set(re.findall(r"--bin (\w+)", script)),
                         {"meta_gateway", "rpc_gateway", "meta_repair"})
        self.assertIn("--locked --release --target", script)
        self.assertRegex(script.replace("\\\n", " "),
                         r"cargo build [^\n]*--features openai-live --locked")
        packaging = step_block("Package artifacts")
        self.assertIn("VERSION: ${{ needs.resolve_release.outputs.version }}", packaging)
        self.assertNotIn("GITHUB_REF", packaging)
        self.assertIn('artifact="${prefix}-${VERSION}-${TARGET}.${ARCHIVE_EXT}"', packaging)
        signing = step_block("Ad-hoc codesign macOS binaries")
        self.assertEqual(scalar(signing, "if", "        "), "runner.os == 'macOS'")
        self.assertIn("for bin in meta_gateway rpc_gateway meta_repair", signing)
        self.assertIn('codesign --force --sign - "target/${{ matrix.target }}/release/${bin}"', signing)
        block = job_block("build_binaries")
        order = ("Apply release build profile overrides", "Build gateway binaries",
                 "Verify macOS binary architecture",
                 "Ad-hoc codesign macOS binaries", "Package artifacts", "Attest build provenance",
                 "Retain original provenance bundle", "Upload artifacts")
        positions = [block.index(f"      - name: {name}") for name in order]
        self.assertEqual(positions, sorted(positions))

    def test_original_bundles_are_retained_before_immutable_attempt_qualified_uploads(self):
        for job, attest, retain, upload, expected_name, directory in (
            ("build_binaries", "Attest build provenance", "Retain original provenance bundle",
             "Upload artifacts", "meta-gateway-binaries-${{ matrix.target }}-${{ github.run_attempt }}", "dist"),
            ("collect_candidate", "Attest candidate manifest", "Retain manifest provenance bundle",
             "Upload immutable candidate manifest", "meta-candidate-manifest-${{ github.run_attempt }}", "candidate"),
        ):
            with self.subTest(job=job):
                block = job_block(job)
                self.assertLess(block.index(f"- name: {attest}"), block.index(f"- name: {retain}"))
                self.assertLess(block.index(f"- name: {retain}"), block.index(f"- name: {upload}"))
                retained = step_block(retain, job)
                self.assertIn("BUNDLE_PATH: ${{ steps.provenance.outputs.bundle-path }}", retained)
                self.assertIn(f'run: cp "$BUNDLE_PATH" {directory}/provenance.jsonl', retained)
                artifact = step_block(upload, job)
                self.assertRegex(artifact, r"uses: actions/upload-artifact@[0-9a-f]{40} # v4\n")
                for field, value in (("name", expected_name), ("overwrite", "false"),
                                     ("retention-days", "90"), ("if-no-files-found", "error"),
                                     ("path", f"{directory}/*")):
                    self.assertEqual(scalar(artifact, field, "          "), value)
        manifest = step_block("Attest candidate manifest", "collect_candidate")
        # Either tier's manifest; a candidate run collects exactly one.
        self.assertEqual(scalar(manifest, "subject-path", "          "),
                         "candidate/candidate-manifest*.json")
        for tier in release_candidate.assets.TIERS:
            self.assertTrue(release_candidate.tier_proof_names(tier)[1].startswith("candidate-manifest"))

    def test_collection_binds_ci_and_upload_identity_before_emitting_acceptance(self):
        block = job_block("collect_candidate")
        self.assertEqual(job_needs("collect_candidate"),
                         ["resolve_release", "require_ci_green", "release_validate", "build_binaries"])
        self.assertIn("RELEASE_TIER: ${{ needs.resolve_release.outputs.tier }}", block)
        for field in ("run_id", "run_attempt"):
            self.assertIn(f"${{{{ needs.require_ci_green.outputs.{field} }}}}", block)
        collect = step_script("Collect verified original artifacts", "collect_candidate")
        self.assertIn('--ci-run-id "$CI_RUN_ID" --ci-run-attempt "$CI_RUN_ATTEMPT" --tier "$RELEASE_TIER"', collect)
        emit = step_script("Emit explicit acceptance selection", "collect_candidate")
        for tier in release_candidate.assets.TIERS:
            # The selection reads the manifest under its tier's release name.
            expected = release_candidate.tier_proof_names(tier)[1]
            result = subprocess.run(["bash", "-c", emit.replace("python3 scripts/release-candidate.py selection",
                                                                'echo "$manifest" #')],
                                    env={**os.environ, "RELEASE_TIER": tier, "ARTIFACT_ID": "1",
                                         "ARTIFACT_DIGEST": "a"}, capture_output=True, text=True)
            self.assertEqual(result.stdout.strip(), f"candidate/{expected}", result.stderr)
        selection = step_block("Emit explicit acceptance selection", "collect_candidate")
        self.assertIn("ARTIFACT_ID: ${{ steps.manifest.outputs.artifact-id }}", selection)
        self.assertIn("ARTIFACT_DIGEST: ${{ steps.manifest.outputs.artifact-digest }}", selection)
        self.assertIn('--artifact-id "$ARTIFACT_ID" --artifact-digest "$ARTIFACT_DIGEST"', selection)
        self.assertLess(block.index("- name: Upload immutable candidate manifest"),
                        block.index("- name: Emit explicit acceptance selection"))

    def test_publisher_requires_strict_restaging_in_its_own_job_before_any_publish(self):
        job = "publish_github_release"
        stage = step_block("Reverify original candidate before publication", job)
        publish = step_block("Publish exact original archives", job)
        self.assertEqual(scalar(stage, "if", "        "), "needs.resolve_release.outputs.mode == 'promote'")
        self.assertEqual(scalar(stage, "if", "        "), scalar(publish, "if", "        "))
        self.assertIn(" stage --output-dir release-assets --proof-dir release-proofs", stage)
        self.assertIn(" publish --assets-dir release-assets --proof-dir release-proofs", publish)
        self.assertLess(job_block(job).index(stage), job_block(job).index(publish))
        self.assertNotIn("continue-on-error:", job_block(job))
        self.assertNotIn("always()", scalar(publish, "if", "        "))
        recover = step_block("Recover explicitly selected missing original assets", job)
        self.assertEqual(scalar(recover, "if", "        "), "needs.resolve_release.outputs.mode == 'assets'")
        self.assertIn(".release-tools/scripts/release-candidate.py recover", recover)

    def test_registry_retry_uses_read_only_public_verification_not_candidate_selection(self):
        block = step_block("Verify existing published assets without writes", "verify_release_assets")
        self.assertEqual(scalar(block, "if", "        "), "needs.resolve_release.outputs.mode == 'existing'")
        self.assertIn("release-candidate.py verify-published", block)
        selected = step_block("Verify selected candidate", "verify_release_assets")
        self.assertEqual(scalar(selected, "if", "        "), "needs.resolve_release.outputs.mode == 'promote'")
        self.assertIn("stage --output-dir release-assets --proof-dir release-proofs", selected)

    def test_promotion_and_recovery_never_rebuild_resign_repack_or_reattest_binaries(self):
        for job in ("verify_release_assets", "publish_github_release", "publish_sdk_packages",
                    "publish_registries"):
            with self.subTest(job=job):
                block = job_block(job)
                self.assertNotRegex(block, r"(?m)^\s*(?:cargo|scripts/repo-cargo) build\b")
                self.assertNotRegex(block, r"\b(?:codesign|strip|7z)\b")
                self.assertNotRegex(block, r"\btar\s+-[cz]")
                self.assertNotIn("attest-build-provenance", block)
                self.assertNotIn("download-artifact@", block)
                self.assertNotIn("build_binaries", job_needs(job))

    def test_release_writes_are_serialized_by_explicit_tag_without_cancellation(self):
        head = RELEASE_WORKFLOW.read_text().split("jobs:", 1)[0]
        concurrency = head.split("concurrency:", 1)[1].split("\nenv:", 1)[0]
        self.assertIn("inputs.release_tag", scalar(concurrency, "group", "  "))
        self.assertIn("github.run_id", scalar(concurrency, "group", "  "))
        self.assertEqual(scalar(concurrency, "cancel-in-progress", "  "), "false")


class ReleasePermissionsTests(unittest.TestCase):
    @staticmethod
    def permissions(block, indent):
        lines = block.splitlines()
        marker = f"{indent}permissions:"
        if marker not in lines:
            return None
        grants = {}
        for line in lines[lines.index(marker) + 1:]:
            if not line.strip() or line.strip().startswith("#"):
                continue
            if not line.startswith(indent + "  "):
                break
            key, value = line.strip().split(": ", 1)
            grants[key] = value
        return grants

    def test_global_permissions_are_read_only(self):
        self.assertEqual(self.permissions(RELEASE_WORKFLOW.read_text(), ""),
                         {"actions": "read", "contents": "read"})

    def test_attestation_grants_are_candidate_only_and_contents_write_is_publisher_only(self):
        for job in JOBS:
            grants = self.permissions(job_block(job), "    ") or {}
            writes = {key for key, value in grants.items() if value == "write"}
            expected = ({"id-token", "attestations"} if job in ("build_binaries", "collect_candidate")
                        else {"contents"} if job == "publish_github_release" else set())
            with self.subTest(job=job):
                self.assertEqual(writes, expected)
                if job in ("build_binaries", "collect_candidate"):
                    self.assertEqual(grants.get("contents"), "read")
        self.assertEqual(self.permissions(job_block("collect_candidate"), "    ").get("actions"), "read")

    def test_no_registry_or_docs_credentials_reach_candidate_jobs(self):
        for job in ("resolve_release", "require_ci_green", "release_validate",
                    "build_binaries", "collect_candidate"):
            with self.subTest(job=job):
                self.assertNotIn("secrets.", job_block(job))
        for secret, owner in (("PYPI_API_TOKEN", "publish_sdk_packages"),
                              ("NPM_TOKEN", "publish_sdk_packages"),
                              ("CARGO_REGISTRY_TOKEN", "publish_registries")):
            for job in JOBS:
                self.assertEqual(f"secrets.{secret}" in job_block(job), job == owner, (secret, job))


class ExactMainCiGateTests(unittest.TestCase):
    """Execute the real JavaScript with a read-only Actions API stub."""

    GREEN_RUN = {
        "head_sha": "deadbeef", "head_branch": "main", "event": "push",
        "status": "completed", "conclusion": "success", "run_attempt": 2,
        "id": 42, "html_url": "https://example.invalid/actions/runs/42",
    }

    def assert_refused(self, calls):
        self.assertEqual([c["kind"] for c in calls], ["listWorkflowRuns", "setFailed"])

    def test_release_validate_waits_on_the_gate_rather_than_merely_coexisting(self):
        block = job_block("release_validate")
        self.assertEqual(job_needs("release_validate"), ["resolve_release", "require_ci_green"])
        # The gate waits on the candidate builds (which skip in every other
        # mode), never on validation.
        self.assertEqual(job_needs("require_ci_green"), ["resolve_release", "build_binaries"])
        self.assertIn("RELEASE_SHA: ${{ needs.resolve_release.outputs.sha }}",
                      job_block("require_ci_green"))
        self.assertIn("CI_BYPASS: ${{ needs.resolve_release.outputs.ci_bypass }}",
                      job_block("require_ci_green"))
        self.assertNotIn("inputs.", job_block("require_ci_green"))

    def test_the_gate_refuses_rather_than_polls(self):
        # A poll converts "this commit was never verified" into "this is taking
        # a while", and burns the release budget on a precondition that should
        # already hold. If someone reintroduces waiting, this should fail.
        block = job_block("require_ci_green")
        self.assertIn("Refuse unless exact-main CI is already green", block)
        self.assertNotIn("setTimeout", block)

    def test_the_gate_can_read_workflow_runs(self):
        # A `permissions:` block sets every unlisted scope to none, so without
        # `actions: read` the gate fails on an API 403 - a refusal for a reason
        # unrelated to CI, which reads identical to a real red at a glance.
        self.assertIn("actions: read", workflow_permissions_without_comments())

    def test_a_green_exact_main_run_is_accepted(self):
        calls = run_ci_gate([self.GREEN_RUN])
        self.assertEqual([c["kind"] for c in calls].count("setFailed"), 0)
        self.assertEqual(calls[0], {
            "kind": "listWorkflowRuns",
            "args": {"owner": "lukacf", "repo": "meerkat-meta", "workflow_id": "ci.yml",
                     "branch": "main", "event": "push", "head_sha": "deadbeef", "per_page": 100},
        })
        self.assertIn({"kind": "setOutput", "name": "run_id", "value": "42"}, calls)
        self.assertIn({"kind": "setOutput", "name": "run_attempt", "value": "2"}, calls)

    def test_a_completed_but_failed_run_is_refused(self):
        # THE assertion of the whole gate. Dropping `conclusion === "success"`
        # leaves a check that accepts any terminal state, including failure.
        for conclusion in ("failure", "cancelled", "skipped", "neutral", "timed_out", None):
            with self.subTest(conclusion=conclusion):
                self.assert_refused(run_ci_gate([{**self.GREEN_RUN, "conclusion": conclusion}]))

    def test_a_commit_with_no_exact_main_run_is_refused(self):
        self.assert_refused(run_ci_gate([]))

    def test_a_pull_request_run_on_the_same_sha_is_not_accepted(self):
        # The v0.8.26 shape: the PR head was green on pull_request and had zero
        # push-to-main runs. A merge-result run answers a different question.
        self.assert_refused(run_ci_gate([{**self.GREEN_RUN, "event": "pull_request"}]))

    def test_only_the_resolver_can_authorize_the_ci_bypass(self):
        calls = run_ci_gate([], ci_bypass="true")
        self.assertEqual(calls, [])

        for bypass, dispatch, dry, tag in itertools.product(
            ("false", "", "TRUE", "1"), ("true", "false"), ("true", "false"), ("", "v0.8.31"),
        ):
            with self.subTest(bypass=bypass, dispatch=dispatch, dry=dry, tag=tag):
                self.assert_refused(run_ci_gate([], ci_bypass=bypass, raw_env={
                    "IS_DISPATCH": dispatch, "REGISTRY_DRY_RUN": dry, "RELEASE_TAG_INPUT": tag,
                }))

    def test_wrong_source_and_wrong_main_are_rejected_independently(self):
        for changes in ({"head_sha": "wrong"}, {"head_branch": "feature"},
                        {"event": "workflow_dispatch"}):
            with self.subTest(changes=changes):
                self.assert_refused(run_ci_gate([{**self.GREEN_RUN, **changes}]))

    def test_resolved_source_not_dispatch_sha_is_the_ci_query_identity(self):
        calls = run_ci_gate([{**self.GREEN_RUN, "head_sha": "old-tag-source"}],
                            release_sha="old-tag-source",
                            raw_env={"GITHUB_SHA": "current-main"})
        self.assertEqual(calls[0]["args"]["head_sha"], "old-tag-source")
        self.assertFalse(any(c["kind"] == "setFailed" for c in calls))

    def test_an_in_flight_run_is_refused_rather_than_awaited(self):
        for status in ("in_progress", "queued", "waiting"):
            with self.subTest(status=status):
                self.assert_refused(run_ci_gate([{**self.GREEN_RUN, "status": status}]))

    def test_the_gate_requires_main_and_push_not_merely_the_sha(self):
        # A pull_request run on the same SHA is a different question: it tests
        # the merge result, not the commit as it lands on main.
        block = job_block("require_ci_green")
        self.assertIn('run.head_branch === "main"', block)
        self.assertIn('run.event === "push"', block)


class LinuxBinaryPortabilityGateTests(unittest.TestCase):
    """The gate reads the produced binary and refuses one the floor cannot load.

    A Linux GNU binary's glibc floor is whatever glibc it was linked against,
    and until this gate nothing read the result: the v0.8.30 gateways, built
    directly on ubuntu-latest, carried a hard GLIBC_2.39 version requirement
    (pidfd_spawnp/pidfd_getpid) and the loader refused them on Debian bookworm
    (2.36), Ubuntu 22.04 (2.35) and bullseye (2.31). Every job read green.
    """

    def test_a_glibc_reference_above_the_floor_is_refused(self):
        result = run_portability_check(DYNSYMS_ABOVE_FLOOR, DYNAMIC_RUSTLS)

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(
            "references GLIBC_2.39, above the declared floor GLIBC_2.31", result.stderr
        )

    def test_a_binary_within_the_floor_passes_and_names_its_maximum(self):
        result = run_portability_check(DYNSYMS_WITHIN_FLOOR, DYNAMIC_RUSTLS)

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("PASS", result.stdout)
        # The input also carries GLIBC_2.4, which a string sort would report as
        # the maximum and then compare above 2.31. Only a version sort names 2.30.
        self.assertIn("max glibc ref GLIBC_2.30, floor GLIBC_2.31", result.stdout)

    def test_the_floor_is_the_declared_parameter_not_a_constant(self):
        result = run_portability_check(DYNSYMS_ABOVE_FLOOR, DYNAMIC_RUSTLS, floor="2.39")

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("floor GLIBC_2.39", result.stdout)

    def test_a_dynamic_openssl_dependency_is_refused(self):
        # All first-party TLS is rustls; a NEEDED libssl means a dependency
        # regressed into native-tls, as meerkat v0.8.21 shipped via oai-rt-rs.
        result = run_portability_check(DYNSYMS_WITHIN_FLOOR, DYNAMIC_OPENSSL)

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("dynamically links OpenSSL", result.stderr)
        self.assertIn("libssl.so.3", result.stderr)

    def test_one_missing_binary_fails_the_whole_set(self):
        result = run_portability_check(
            DYNSYMS_WITHIN_FLOOR, DYNAMIC_RUSTLS, binaries=["rpc_gateway", "meta_gateway"]
        )

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("PASS", result.stdout)
        self.assertIn("meta_gateway: file not found", result.stderr)

    def test_the_gate_is_executable_from_a_checkout(self):
        # The workflow invokes it as ./scripts/...; a 644 file fails the step
        # with "Permission denied", which reads as a broken gate, not a floor.
        self.assertTrue(os.access(PORTABILITY_SCRIPT, os.X_OK))
        self.assertTrue(PORTABILITY_SCRIPT.read_text().startswith("#!/usr/bin/env bash\n"))


class LinuxReleaseContainerTests(unittest.TestCase):
    """Linux GNU release legs build inside a pinned-glibc container and every
    produced binary passes the portability gate before it is packaged.

    These evaluate the real `container:` and cache `key:` expressions per
    matrix target and execute the gate step's shell, rather than asserting
    that the word "bullseye" appears somewhere in the file.
    """

    def container_expression(self) -> str:
        return scalar(job_block("build_binaries"), "container", "    ")

    def linux_image(self) -> str:
        return render_template(self.container_expression(), matrix_target="x86_64-unknown-linux-gnu")

    def test_linux_gnu_legs_build_inside_the_pinned_container_and_others_do_not(self):
        targets = matrix_targets()
        self.assertEqual(len(targets), 5, targets)
        for target in targets:
            with self.subTest(target=target):
                image = render_template(self.container_expression(), matrix_target=target)
                if target.endswith("-unknown-linux-gnu"):
                    self.assertRegex(image, r"^docker\.io/library/buildpack-deps:bullseye@sha256:[0-9a-f]{64}$")
                else:
                    # macOS and Windows legs cannot run a Linux container; an
                    # empty string is how the expression opts them out.
                    self.assertEqual(image, "")

    def test_the_declared_floor_matches_the_container_image(self):
        # The floor is a fact about the image; the two are declared in two
        # files and this is the only thing that holds them together.
        codename = self.linux_image().split("@", 1)[0].rsplit(":", 1)[1]
        self.assertIn(
            codename, CONTAINER_GLIBC,
            f"unknown Debian codename {codename!r}: extend CONTAINER_GLIBC and decide the floor",
        )
        declared = re.search(
            r'^META_GLIBC_FLOOR="\$\{META_GLIBC_FLOOR:-([0-9.]+)\}"$',
            PORTABILITY_SCRIPT.read_text(),
            re.M,
        )
        self.assertIsNotNone(declared, "the gate must declare an overridable default floor")
        self.assertEqual(declared.group(1), CONTAINER_GLIBC[codename])

    def test_the_gate_runs_on_linux_after_the_build_and_before_anything_ships(self):
        block = job_block("build_binaries")
        gate = block.index("      - name: Check Linux binary portability")

        self.assertLess(block.index("      - name: Build gateway binaries"), gate)
        for later in ("Package artifacts", "Attest build provenance", "Upload artifacts"):
            with self.subTest(step=later):
                self.assertLess(gate, block.index(f"      - name: {later}"))
        step = step_block("Check Linux binary portability")
        self.assertIn("        if: runner.os == 'Linux'", step)
        self.assertIn("          TARGET: ${{ matrix.target }}", step)

    def test_the_gate_checks_every_binary_the_build_step_produces(self):
        built = re.findall(r"--bin (\w+)", step_script("Build gateway binaries"))
        self.assertTrue(built, "the build step names no --bin; the parser is wrong")
        target = "aarch64-unknown-linux-gnu"

        result, checked = run_portability_step(target, gate_status=0)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            sorted(checked), sorted(f"target/{target}/release/{name}" for name in built)
        )

    def test_a_refused_binary_fails_the_step(self):
        result, checked = run_portability_step("x86_64-unknown-linux-gnu", gate_status=1)

        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertTrue(checked, "the gate was never invoked")


def matrix_entries(job: str = "build_binaries", text: str | None = None) -> list[dict[str, str]]:
    """The build legs: the resolver's table for build_binaries, or a static
    `include:` matrix parsed from `text`, as `key: value` maps."""
    if text is None:
        assert job == "build_binaries"
        return [dict(leg) for leg in release_candidate.BUILD_LEGS]
    entries: list[dict[str, str]] = []
    for line in text.splitlines():
        start = re.fullmatch(r"          - ([a-z_-]+): (\S+)", line)
        field = re.fullmatch(r"            ([a-z_-]+): (\S+)", line)
        if start:
            entries.append({start.group(1): start.group(2)})
        elif field and entries:
            entries[-1][field.group(1)] = field.group(2)
    return entries


MACH_O_FILE_DESCRIPTIONS = {
    "arm64": "Mach-O 64-bit executable arm64",
    "x86_64": "Mach-O 64-bit executable x86_64",
}


def run_macos_arch_step(target: str, *, lipo: str, file: str,
                        overrides: dict[str, tuple[str, str]] | None = None,
                        libraries: dict[str, str] | None = None,
                        ) -> tuple[subprocess.CompletedProcess[str], list[str]]:
    """Execute the `Verify macOS binary architecture` step body under bash.

    Fake `lipo` and `file` print the given readings (per binary name when
    `overrides` names it) and record which paths were read, so the test
    observes the step's decisions on the binaries a cross build produced
    rather than pattern-matching the YAML. No macOS toolchain is needed.
    """
    with fixture_directory() as tmp:
        root = Path(tmp)
        bin_dir = root / "fake-bin"
        bin_dir.mkdir()
        log = root / "lipo.log"
        readings = {"*": (lipo, file), **(overrides or {})}
        (root / "readings.json").write_text(json.dumps(readings))
        for tool, index, flag in (("lipo", 0, "-archs"), ("file", 1, "-b")):
            record = 'printf "%s\\n" "$2" >> "$FAKE_LIPO_LOG"' if tool == "lipo" else ":"
            fake = bin_dir / tool
            fake.write_text(
                f"""#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == "{flag}" ]] || {{ echo "fake {tool}: unexpected arguments: $*" >&2; exit 99; }}
{record}
python3 - "$2" <<'PY'
import json, os, sys
readings = json.load(open(os.environ["FAKE_READINGS"]))
name = os.path.basename(sys.argv[1])
print(readings.get(name, readings["*"])[{index}])
PY
"""
            )
            fake.chmod(0o755)
        # The bundled C libraries a build leaves under target/<triple>/release/build.
        arch = {"x86_64-apple-darwin": "x86_64"}.get(target, "arm64")
        for relative, archs in (libraries if libraries is not None else {
            "audiopus_sys-1/out/lib/libopus.a": arch,
            "ring-2/out/libring_core_0_17_14_.a": arch,
            "libsqlite3-sys-3/out/libsqlite3.a": arch,
        }).items():
            library = root / "target" / target / "release" / "build" / relative
            library.parent.mkdir(parents=True, exist_ok=True)
            library.write_bytes(b"!<arch>\n")
            readings[library.name] = (archs, "current ar archive")
        (root / "readings.json").write_text(json.dumps(readings))
        env = os.environ.copy()
        env.update({
            "TARGET": target,
            "FAKE_LIPO_LOG": str(log),
            "FAKE_READINGS": str(root / "readings.json"),
        })
        # The step names its tools by absolute path; the fakes stand in.
        script = (step_script("Verify macOS binary architecture")
                  .replace("lipo=/usr/bin/lipo", f"lipo={bin_dir / 'lipo'}")
                  .replace("file=/usr/bin/file", f"file={bin_dir / 'file'}"))
        result = subprocess.run(
            ["bash", "-c", script],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
        )
        checked = log.read_text().splitlines() if log.exists() else []
    return result, checked


class MacosReleaseLegTests(unittest.TestCase):
    """Both macOS legs run on the free arm64 macos-15 label: x86_64 is a
    cross build there, and every produced binary's Mach-O architecture is
    read back before anything is signed, packaged, attested or uploaded."""

    def test_x86_64_macos_cross_compiles_on_the_free_arm64_label(self):
        runners = {entry["target"]: entry["runs-on"] for entry in matrix_entries()}
        self.assertEqual(set(runners), set(matrix_targets()))
        self.assertEqual(runners["aarch64-apple-darwin"], "macos-15")
        self.assertEqual(runners["x86_64-apple-darwin"], "macos-15")
        block = job_block("build_binaries")
        # Neither the slow Intel label nor a billed larger label comes back.
        self.assertNotRegex(block, r"(?m)^\s+- runs-on: macos-\S*(intel|large|xlarge)")
        # The toolchain step installs the cross standard library.
        toolchain = step_block("Install Rust")
        self.assertIn("uses: dtolnay/rust-toolchain@", toolchain)
        self.assertEqual(scalar(toolchain, "targets", "          "), "${{ matrix.target }}")
        self.assertIn('--release --target "${{ matrix.target }}"', step_script("Build gateway binaries"))

    def test_the_check_runs_on_macos_after_the_build_and_before_anything_ships(self):
        block = job_block("build_binaries")
        check = block.index("      - name: Verify macOS binary architecture")
        self.assertLess(block.index("      - name: Build gateway binaries"), check)
        for later in ("Ad-hoc codesign macOS binaries", "Package artifacts",
                      "Attest build provenance", "Upload artifacts"):
            with self.subTest(step=later):
                self.assertLess(check, block.index(f"      - name: {later}"))
        step = step_block("Verify macOS binary architecture")
        self.assertEqual(scalar(step, "if", "        "), "runner.os == 'macOS'")
        self.assertIn("          TARGET: ${{ matrix.target }}", step)
        self.assertNotIn("continue-on-error", step)

    def test_every_binary_the_build_step_produces_is_read_for_each_macos_target(self):
        built = re.findall(r"--bin (\w+)", step_script("Build gateway binaries"))
        self.assertTrue(built, "the build step names no --bin; the parser is wrong")
        for target, arch in (("aarch64-apple-darwin", "arm64"), ("x86_64-apple-darwin", "x86_64")):
            with self.subTest(target=target):
                result, checked = run_macos_arch_step(
                    target, lipo=arch, file=MACH_O_FILE_DESCRIPTIONS[arch])
                self.assertEqual(result.returncode, 0, result.stderr)
                binaries = [path for path in checked if "/build/" not in path]
                self.assertEqual(sorted(binaries),
                                 sorted(f"target/{target}/release/{name}" for name in built))
                # Each bundled C library's architecture is read and logged.
                self.assertEqual(len([path for path in checked if "/build/" in path]), 3)
                self.assertIn(f"libopus.a: configured for '{arch}'", result.stdout)

    def test_the_tools_are_named_by_absolute_path(self):
        script = step_script("Verify macOS binary architecture")
        self.assertIn("lipo=/usr/bin/lipo\n", script)
        self.assertIn("file=/usr/bin/file\n", script)
        self.assertNotRegex(script, r"(?m)^\s*(lipo|file) -")
        self.assertIn("/usr/bin/codesign --force --sign -", step_block("Ad-hoc codesign macOS binaries"))
        self.assertIn("/usr/bin/arch -x86_64", step_script("Smoke-run macOS gateways"))

    def test_a_host_architecture_c_library_or_a_missing_one_is_refused(self):
        for name, libraries in (
            ("host-architecture opus", {"audiopus_sys-1/out/lib/libopus.a": "arm64",
                                        "ring-2/out/libring_core_0_17_14_.a": "x86_64",
                                        "libsqlite3-sys-3/out/libsqlite3.a": "x86_64"}),
            ("missing sqlite", {"audiopus_sys-1/out/lib/libopus.a": "x86_64",
                                "ring-2/out/libring_core_0_17_14_.a": "x86_64"}),
        ):
            with self.subTest(case=name):
                result, _ = run_macos_arch_step("x86_64-apple-darwin", lipo="x86_64",
                                                file=MACH_O_FILE_DESCRIPTIONS["x86_64"], libraries=libraries)
                self.assertNotEqual(result.returncode, 0)

    def run_smoke(self, target: str, outputs: dict[str, str]) -> tuple[subprocess.CompletedProcess[str], list[str]]:
        with fixture_directory() as tmp:
            root = Path(tmp)
            log = root / "arch.log"
            fake_arch = root / "arch"
            fake_arch.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$*" >> "$FAKE_ARCH_LOG"\n'
                                 '[[ "$1" == "-x86_64" ]] || exit 98\nshift\nexec "$@"\n')
            fake_arch.chmod(0o755)
            for name, output in outputs.items():
                binary = root / "target" / target / "release" / name
                binary.parent.mkdir(parents=True, exist_ok=True)
                binary.write_text(f'#!/usr/bin/env bash\n[[ "$1" == "--version" ]] && echo "{output}"\n')
                binary.chmod(0o755)
            script = step_script("Smoke-run macOS gateways").replace("/usr/bin/arch", str(fake_arch)) \
                .replace("/usr/bin/true", "true")
            env = {**os.environ, "TARGET": target, "VERSION": "0.9.2", "FAKE_ARCH_LOG": str(log)}
            result = subprocess.run(["bash", "-c", script], cwd=root, env=env, capture_output=True, text=True)
            calls = log.read_text().splitlines() if log.exists() else []
        return result, calls

    def test_gateways_load_and_report_the_release_version_under_rosetta_or_natively(self):
        good = {"meta_gateway": "meta_gateway 0.9.2 (console)", "rpc_gateway": "rpc_gateway 0.9.2 (rpc)"}
        result, calls = self.run_smoke("x86_64-apple-darwin", good)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(any("release/meta_gateway --version" in call for call in calls), calls)
        result, calls = self.run_smoke("aarch64-apple-darwin", good)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse([call for call in calls if "--version" in call], "arm64 runs natively")
        result, _ = self.run_smoke("x86_64-apple-darwin", {**good, "rpc_gateway": "rpc_gateway 0.9.1 (rpc)"})
        self.assertNotEqual(result.returncode, 0)

    def test_host_architecture_code_from_a_cross_build_is_refused(self):
        result, _ = run_macos_arch_step(
            "x86_64-apple-darwin", lipo="arm64", file=MACH_O_FILE_DESCRIPTIONS["arm64"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("expected exactly 'x86_64'", result.stderr)

    def test_a_universal_binary_is_refused(self):
        result, _ = run_macos_arch_step(
            "x86_64-apple-darwin", lipo="x86_64 arm64",
            file="Mach-O universal binary with 2 architectures: [x86_64:Mach-O 64-bit executable x86_64]")
        self.assertNotEqual(result.returncode, 0)

    def test_one_wrong_binary_fails_the_whole_set(self):
        result, checked = run_macos_arch_step(
            "x86_64-apple-darwin", lipo="x86_64", file=MACH_O_FILE_DESCRIPTIONS["x86_64"],
            overrides={"meta_repair": ("arm64", MACH_O_FILE_DESCRIPTIONS["arm64"])})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("target/x86_64-apple-darwin/release/meta_repair", checked)

    def test_file_must_agree_with_lipo(self):
        for description in (
            MACH_O_FILE_DESCRIPTIONS["arm64"],
            "Mach-O 64-bit executable x86_64h",
            "Mach-O 64-bit dynamically linked shared library x86_64",
            "ELF 64-bit LSB pie executable, x86-64",
        ):
            with self.subTest(description=description):
                result, _ = run_macos_arch_step("x86_64-apple-darwin", lipo="x86_64", file=description)
                self.assertNotEqual(result.returncode, 0)

    def test_both_spellings_of_file_are_accepted(self):
        for description in (
            "Mach-O 64-bit executable x86_64",
            "Mach-O 64-bit x86_64 executable, flags:<NOUNDEFS|DYLDLINK|TWOLEVEL|PIE>",
        ):
            with self.subTest(description=description):
                result, _ = run_macos_arch_step("x86_64-apple-darwin", lipo="x86_64", file=description)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_target_without_a_known_architecture_is_refused(self):
        result, checked = run_macos_arch_step(
            "x86_64-unknown-linux-gnu", lipo="x86_64", file=MACH_O_FILE_DESCRIPTIONS["x86_64"])
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(checked, [])


def hashed_env(block: str, indent: str) -> dict[str, str]:
    """The variables rust-cache hashes into its key, from one `env:` level.

    rust-cache hashes every variable whose name starts with one of these
    prefixes, with the Rust version, into the key; the toolchain action sets
    CARGO_HOME and CARGO_INCREMENTAL the same way in both workflows.
    """
    pattern = re.compile(rf"(?m)^{indent}((?:CARGO|CC|CFLAGS|CXX|CMAKE|RUST)\w*): (.*)$")
    return dict(pattern.findall(block))


class ReleaseCacheReuseTests(unittest.TestCase):
    def test_release_runs_save_no_rust_cache(self):
        """Release jobs saved entries keyed on Cargo.lock that no later
        release restored (every v0.9.2 leg found "No cache found") while they
        took a third of the repository's cache budget. The only rust cache
        left is verify_crate_packages' read-only restore of main CI's entry,
        and it restores no ~/.cargo/bin executable."""
        source = RELEASE_WORKFLOW.read_text()
        self.assertNotIn("cache-on-failure", source)
        steps = re.findall(r"- (?:name: [^\n]+\n\s+)?uses: Swatinem/rust-cache@[0-9a-f]{40} # v2\n((?: {8}.*\n)*)",
                           source)
        self.assertEqual(len(steps), source.count("uses: Swatinem/rust-cache@"))
        self.assertEqual(len(steps), 1)
        self.assertIn("          save-if: false\n          cache-bin: false\n", steps[0])
        for job in ("build_binaries", "release_validate", "publish_registries"):
            with self.subTest(job=job):
                self.assertNotIn("rust-cache", job_block(job))
        self.assertFalse((ROOT / ".github/workflows/release-prewarm.yml").exists())

    def test_crate_verification_restores_the_exact_main_ci_dependency_build(self):
        """cargo package's verification build restores the meta-dev-bins
        entry, in a job that holds no secret, and restores no executable.

        In the monorepo no CI job saves that entry any more: Meta's CI
        (meta-ci.yml at the monorepo's root) builds through the root CI's
        sccache bucket and saves no rust-cache entry, so this restore finds
        nothing, and GitHub runs no workflow under meta/.github; the root's
        meta-release.yml replaces this one.
        """
        verify = job_block("verify_crate_packages")
        cache = step_block("Restore the exact-main CI dependency build", "verify_crate_packages")
        self.assertEqual(scalar(cache, "shared-key", "          "), "meta-dev-bins")
        self.assertEqual(scalar(cache, "save-if", "          "), "false")
        self.assertEqual(scalar(cache, "cache-bin", "          "), "false")
        release_header = RELEASE_WORKFLOW.read_text().split("\njobs:\n", 1)[0]
        release_env = {**hashed_env(release_header, "  "), **hashed_env(verify, "      ")}
        self.assertEqual(release_env["CARGO_TARGET_DIR"], "${{ github.workspace }}/target")
        meta_ci = (ROOT.parent / ".github/workflows/meta-ci.yml").read_text()
        self.assertNotIn("meta-dev-bins", meta_ci)
        self.assertIn("scripts/repo-cargo package -p meta-extension-state -p meerkat-meta --locked",
                      step_block("Verify the packaged crates build", "verify_crate_packages"))
        self.assertNotIn("secrets.", verify)
        self.assertNotIn("permissions:", verify)

    # Jobs that hold a secret or a write grant and still restore a cache, and
    # why that cache is trusted. None: the live lane, which restored without
    # saving, is the monorepo's meta-e2e-live.yml now and restores nothing.
    CACHE_HOLDER_ALLOWLIST: set = set()

    def test_no_job_holding_a_secret_or_write_grant_restores_a_cache(self):
        """A cache entry can carry a planted executable or object, so no job
        in any workflow that holds a secret or a write permission (id-token,
        attestations, contents, actions or any other scope) may restore one,
        except the allowlisted jobs above. Publication verifies with
        --no-verify only what the secret-free verification job built. The
        scan reads the workflows under meta/.github and Meta's live and
        installer workflows at the monorepo's root; meta-ci.yml, whose
        compile jobs hold the workload identity of the root CI's sccache
        bucket, is test_ci_workflow.py's."""
        holders_seen = set()
        relocated = [ROOT.parent / ".github/workflows" / name
                     for name in ("meta-e2e-live.yml", "meta-installer.yml", "meta-installer-release.yml")]
        for workflow in sorted((ROOT / ".github/workflows").glob("*.yml")) + relocated:
            source = workflow.read_text()
            code_lines = [line for line in source.splitlines() if not line.strip().startswith("#")]
            header = "\n".join(code_lines).split("\njobs:\n", 1)[0]
            jobs_text = "\n".join(code_lines).split("\njobs:\n", 1)[1]
            names = re.findall(r"(?m)^  ([A-Za-z_][A-Za-z0-9_-]*):$", jobs_text)
            for name in names:
                block = jobs_text.split(f"\n  {name}:\n", 1)[1] if not jobs_text.startswith(f"  {name}:") \
                    else jobs_text[len(f"  {name}:\n"):]
                block = re.split(r"(?m)^  [A-Za-z_][A-Za-z0-9_-]*:$", block, 1)[0]
                holds = ("secrets." in block or re.search(r"(?m)^\s+[a-z-]+: write$", block)
                         or re.search(r"(?m)^  [a-z-]+: write$", header))
                restores = ("rust-cache" in block or "actions/cache" in block
                            or re.search(r"(?m)^\s+cache(-dependency-path)?:", block))
                with self.subTest(workflow=workflow.name, job=name):
                    if holds and restores:
                        self.assertIn((workflow.name, name), self.CACHE_HOLDER_ALLOWLIST)
                    if holds:
                        holders_seen.add((workflow.name, name))
        # The scan sees the jobs it must (and the allowlist is no wider).
        for expected in (("release.yml", "publish_registries"), ("release.yml", "publish_sdk_packages"),
                         ("release.yml", "collect_candidate"), ("release.yml", "publish_github_release"),
                         ("meta-e2e-live.yml", "e2e-live")):
            self.assertIn(expected, holders_seen)
        self.assertLessEqual(self.CACHE_HOLDER_ALLOWLIST, holders_seen)
        e2e = (ROOT.parent / ".github/workflows/meta-e2e-live.yml").read_text()
        self.assertEqual(e2e.count("${{ secrets.ANTHROPIC_API_KEY }}"), 1)
        self.assertNotIn("rust-cache", e2e)
        self.assertIn("verify_crate_packages", job_needs("publish_registries"))
        self.assertIn("needs.verify_crate_packages.result == 'success'", job_condition("publish_registries"))
        for step in ("Publish extension document crate", "Publish Rust crate"):
            script = step_script(step, "publish_registries")
            self.assertEqual(script.count("--locked --no-verify"), 2, step)


class MetaReleaseJobGraphTests(unittest.TestCase):
    """meta-release.yml, the workflow GitHub runs for Meta's releases, under
    GitHub's status semantics: candidates build before Core's tag and run no
    floor check, and a promotion publishes nothing before the floor check
    succeeded."""

    TRACKED = ("build_binaries", "floor_check", "collect_candidate", "verify_release_assets",
               "publish_github_release", "publish_sdk_packages", "verify_crate_packages", "publish_registries")

    def needs(self, job):
        return job_needs(job, META_RELEASE_WORKFLOW)

    def condition(self, job):
        return job_condition(job, META_RELEASE_WORKFLOW)

    def test_every_event_and_mode_runs_exactly_its_jobs(self):
        for event, mode, publish, dry, tier in itertools.product(
            ("push", "workflow_dispatch"), ("tag", "candidate", "promote", "existing", "assets"),
            (False, True), (False, True), ("core", "trailing"),
        ):
            with self.subTest(event=event, mode=mode, publish=publish, dry=dry, tier=tier):
                results = meta_results(meta_context(mode, publish, dry, event=event, tier=tier))
                expected = set()
                floor = mode in ("promote", "existing") or (mode == "candidate" and tier == "core")
                if event == "push":
                    if floor:
                        expected = {"floor_check"}
                elif mode == "candidate":
                    expected = {"build_binaries", "collect_candidate"} | ({"floor_check"} if floor else set())
                elif mode == "promote":
                    expected = {"floor_check", "verify_release_assets"}
                    if not dry:
                        expected.add("publish_github_release")
                    if publish:
                        expected.update(("publish_sdk_packages", "verify_crate_packages", "publish_registries"))
                elif mode == "existing":
                    expected = {"floor_check"}
                    if publish:
                        expected.update(("publish_sdk_packages", "verify_crate_packages", "publish_registries"))
                        if not dry:
                            expected.add("verify_release_assets")
                elif mode == "assets" and not publish and not dry:
                    expected = {"publish_github_release"}
                self.assertEqual({job for job in self.TRACKED if results[job] == "success"}, expected)

    def test_a_candidates_core_tier_checks_the_floor_and_its_trailing_tier_does_not(self):
        """The core tier's floor check reads the index once (and builds only
        when Core's crates are published); the trailing tier, whose record
        nothing reads, runs none."""
        core = meta_results(meta_context("candidate", False, False, tier="core"))
        trailing = meta_results(meta_context("candidate", False, False, tier="trailing"))
        self.assertEqual((core["floor_check"], core["collect_candidate"]), ("success", "success"))
        self.assertEqual((trailing["floor_check"], trailing["collect_candidate"]), ("skipped", "success"))
        self.assertIn("floor_check", self.needs("collect_candidate"))
        for gate in ("require_ci_green", "release_validate", "build_binaries", "floor_check"):
            for status in ("failure", "cancelled", "skipped"):
                with self.subTest(gate=gate, status=status):
                    refused = meta_results(meta_context("candidate", False, False), {gate: status})
                    self.assertEqual(refused["collect_candidate"], "skipped")

    def test_collection_binds_a_record_only_with_the_crate_checksums(self):
        """A bound record makes verify_crate_packages run in candidate mode,
        and collection waits for its checksums; without a record it skips."""
        plain = meta_results(meta_context("candidate", False, False))
        self.assertEqual((plain["verify_crate_packages"], plain["collect_candidate"]), ("skipped", "success"))
        bound = meta_results(meta_context("candidate", False, False, record='{"core_version":"0.8.31"}'))
        self.assertEqual((bound["verify_crate_packages"], bound["collect_candidate"]), ("success", "success"))
        for status in ("failure", "cancelled", "skipped"):
            with self.subTest(status=status):
                refused = meta_results(meta_context("candidate", False, False, record="{}"),
                                       {"verify_crate_packages": status})
                self.assertEqual(refused["collect_candidate"], "skipped")
        collect = step_script("Collect verified original artifacts", "collect_candidate", META_RELEASE_WORKFLOW)
        self.assertIn('--floor-record-json "$FLOOR_RECORD"', collect)
        for crate, variable in (("meta-extension-state", "EXTENSION_SHA256"), ("meerkat-meta", "META_SHA256")):
            self.assertIn(f'--meta-crate-sha256 "{crate}=${variable}"', collect)
        block = job_block("collect_candidate", META_RELEASE_WORKFLOW)
        self.assertIn("FLOOR_RECORD: ${{ needs.floor_check.outputs.record }}", block)
        self.assertIn("EXTENSION_SHA256: ${{ needs.verify_crate_packages.outputs.extension_sha256 }}", block)
        self.assertIn("META_SHA256: ${{ needs.verify_crate_packages.outputs.meta_sha256 }}", block)
        self.assertIn("record: ${{ steps.bind.outputs.record }}", job_block("floor_check", META_RELEASE_WORKFLOW))

    def test_the_build_legs_no_longer_read_cores_tag(self):
        """The comparison of crates/ with Core's tag moved to promotion
        (release-candidate.py stage), so the legs need no tag."""
        legs = job_block("build_binaries", META_RELEASE_WORKFLOW)
        for text in ("refs/tags/v", "git diff", "git fetch", "Require the in-tree Core"):
            with self.subTest(text=text):
                self.assertNotIn(text, legs)

    def test_every_publication_of_a_promotion_waits_for_the_floor_check(self):
        self.assertIn("floor_check", self.needs("publish_github_release"))
        self.assertIn("needs.floor_check.result == 'success'", self.condition("publish_github_release"))
        published = meta_results(meta_context("promote", True, False))
        for job in (*META_PUBLICATION_JOBS, "verify_crate_packages"):
            self.assertEqual(published[job], "success", job)
        for status in ("failure", "cancelled", "skipped"):
            with self.subTest(status=status):
                results = meta_results(meta_context("promote", True, False), {"floor_check": status})
                self.assertEqual(results["verify_release_assets"], "success")
                for job in (*META_PUBLICATION_JOBS, "verify_crate_packages"):
                    self.assertEqual(results[job], "skipped", job)

    def test_asset_recovery_adds_to_a_published_release_without_a_floor_check(self):
        results = meta_results(meta_context("assets", False, False))
        self.assertEqual((results["floor_check"], results["publish_github_release"]), ("skipped", "success"))

    def test_only_a_real_promotion_told_its_trailing_run_adds_the_tier_and_only_after_the_core_tier_is_public(self):
        for event, mode, publish, dry, run in itertools.product(
            ("push", "workflow_dispatch"), ("tag", "candidate", "promote", "existing", "assets"),
            (False, True), (False, True), ("", "102"),
        ):
            with self.subTest(event=event, mode=mode, publish=publish, dry=dry, run=run):
                results = meta_results(meta_context(mode, publish, dry, event=event, trailing_run=run))
                told = event == "workflow_dispatch" and mode == "promote" and not dry and run != ""
                self.assertEqual(results["add_trailing_tier"], "success" if told else "skipped")
                if told:
                    self.assertEqual(results["publish_github_release"], "success")
        self.assertEqual(self.needs("add_trailing_tier"), ["resolve_release", "publish_github_release"])
        self.assertIn("!cancelled()", self.condition("add_trailing_tier"))
        for gate, status in itertools.product(
            ("require_ci_green", "release_validate", "floor_check", "verify_release_assets", "publish_github_release"),
            ("failure", "cancelled", "skipped"),
        ):
            with self.subTest(gate=gate, status=status):
                results = meta_results(meta_context("promote", True, False, trailing_run="102"), {gate: status})
                self.assertEqual(results["add_trailing_tier"], "skipped")
        # Each conjunct of its own condition, with every other one satisfied:
        # a rehearsal's publisher never runs today, and the job refuses a
        # rehearsal even if it did.
        told = meta_context("promote", True, False, trailing_run="102")

        def runs(**changes):
            return job_runs("add_trailing_tier", workflow=META_RELEASE_WORKFLOW, jobs=META_JOBS,
                            **{**told, **changes})

        self.assertTrue(runs())
        for changes in (
            {"github_event_name": "push"},
            {"needs_resolve_release_result": "failure"},
            {"needs_resolve_release_outputs_mode": "assets"},
            {"needs_resolve_release_outputs_mode": "existing"},
            {"needs_resolve_release_outputs_mode": "candidate"},
            {"needs_resolve_release_outputs_dry_run": "true"},
            {"needs_resolve_release_outputs_trailing_candidate_run": ""},
            {"needs_publish_github_release_result": "skipped"},
            {"needs_publish_github_release_result": "failure"},
            {"needs_publish_github_release_result": "cancelled"},
            {"run_cancelled": True},
        ):
            with self.subTest(changes=changes):
                self.assertFalse(runs(**changes))

    def test_no_job_waits_for_the_trailing_addition_and_its_outcome_changes_no_other_job(self):
        """The core publication neither waits for the trailing tier nor fails
        because of it: no job needs add_trailing_tier, it alone may fail
        without failing the run, and the registries publish whatever it did."""
        text = META_RELEASE_WORKFLOW.read_text().split("\njobs:\n", 1)[1]
        every = re.findall(r"(?m)^  ([A-Za-z_][A-Za-z0-9_-]*):$", text)
        self.assertEqual(sorted(every), sorted(META_JOBS))
        for job in every:
            with self.subTest(job=job):
                self.assertNotIn("add_trailing_tier", job_needs(job, META_RELEASE_WORKFLOW))
                self.assertEqual(bool(re.search(r"\n    continue-on-error: true\n", job_block(job, META_RELEASE_WORKFLOW))),
                                 job == "add_trailing_tier")
        expected = meta_results(meta_context("promote", True, False))
        for status in ("success", "failure", "cancelled", "skipped"):
            with self.subTest(status=status):
                results = meta_results(meta_context("promote", True, False, trailing_run="102"),
                                       {"add_trailing_tier": status})
                self.assertEqual(results["add_trailing_tier"], status)
                for job in META_JOBS:
                    if job != "add_trailing_tier":
                        self.assertEqual(results[job], expected[job], job)

    def test_the_trailing_addition_runs_the_workflow_tools_on_the_resolvers_word_inside_its_bound(self):
        block = job_block("add_trailing_tier", META_RELEASE_WORKFLOW) + "\n"
        step = step_block("Wait for the trailing candidate and add its tier", "add_trailing_tier",
                          META_RELEASE_WORKFLOW)
        self.assertIn("run: python3 .release-tools/meta/scripts/release-candidate.py add-trailing", step)
        self.assertEqual(block.count("scripts/release-candidate.py "), 1)
        # The job outlasts the script's wait and the addition itself, and is
        # cut before it could hold the tag's concurrency group for an hour.
        timeout = int(re.search(r"\n    timeout-minutes: (\d+)\n", block).group(1))
        self.assertEqual(release_candidate.TRAILING_WAIT_MINUTES, 20)
        self.assertGreaterEqual(timeout, release_candidate.TRAILING_WAIT_MINUTES + 20)
        self.assertLess(timeout, 60)
        # The step has a limit of its own under the job's: a step cut at its
        # limit is a failed step, which the job's `continue-on-error` covers,
        # while a job at its own limit is cancelled and the run with it. The
        # step's limit holds the counted wait, the re-reads of the selection
        # and the addition.
        self.assertRegex(block, r"\n    continue-on-error: true\n")
        limits = re.findall(r"(?m)^        timeout-minutes: (\d+)$", step)
        self.assertEqual(len(limits), 1, "the waiting step has one limit of its own")
        rereads = release_candidate.RUN_REREAD_ATTEMPTS * release_candidate.RUN_REREAD_DELAY // 60
        self.assertEqual(rereads, 10)
        self.assertGreaterEqual(int(limits[0]), release_candidate.TRAILING_WAIT_MINUTES + rereads + 10)
        self.assertLess(int(limits[0]), timeout)
        self.assertNotIn("continue-on-error", step)
        for line in (
            "GH_TOKEN: ${{ github.token }}",
            "RELEASE_MODE: ${{ needs.resolve_release.outputs.mode }}",
            "RELEASE_SHA: ${{ needs.resolve_release.outputs.sha }}",
            "RELEASE_VERSION: ${{ needs.resolve_release.outputs.version }}",
            "RELEASE_TAG: ${{ needs.resolve_release.outputs.tag }}",
            "REGISTRY_DRY_RUN: ${{ needs.resolve_release.outputs.dry_run }}",
            "TRAILING_CANDIDATE_RUN: ${{ needs.resolve_release.outputs.trailing_candidate_run }}",
            "TRAILING_CANDIDATE_ATTEMPT: ${{ needs.resolve_release.outputs.trailing_candidate_attempt }}",
        ):
            with self.subTest(line=line):
                self.assertIn(f"\n      {line}\n", block)
        # It reads no dispatch input, no selection and no secret: the run and
        # attempt it adds from are the ones the resolver validated.
        for text in ("inputs.", "secrets.", "ARTIFACT_SELECTION"):
            with self.subTest(text=text):
                self.assertNotIn(text, block)
        self.assertEqual(ReleasePermissionsTests.permissions(block, "    "), {"actions": "read", "contents": "write"})
        source = step_block("Checkout immutable source", "add_trailing_tier", META_RELEASE_WORKFLOW)
        self.assertIn("ref: ${{ needs.resolve_release.outputs.sha }}", source)
        self.assertIn("fetch-depth: 0", source)
        self.assertNotIn("persist-credentials", source)
        tools = step_block("Checkout immutable workflow tools", "add_trailing_tier", META_RELEASE_WORKFLOW)
        self.assertIn("ref: ${{ github.workflow_sha }}", tools)
        self.assertIn("path: .release-tools", tools)

    def test_the_resolver_alone_reads_the_trailing_candidate_inputs(self):
        text = META_RELEASE_WORKFLOW.read_text()
        resolver = job_block("resolve_release", META_RELEASE_WORKFLOW)
        script = (ROOT / "scripts/release-candidate.py").read_text()
        for name in ("trailing_candidate_run", "trailing_candidate_attempt"):
            with self.subTest(name=name):
                declared = text.split(f"\n      {name}:\n", 1)[1].split("\n      trailing_candidate_attempt:\n", 1)[0]
                declared = declared.split("\npermissions:", 1)[0]
                self.assertIn('required: false\n        default: ""\n        type: string\n', declared + "\n")
                self.assertEqual(text.count(f"inputs.{name}"), 1)
                self.assertIn(f"          {name.upper()}: ${{{{ inputs.{name} }}}}\n", resolver)
                self.assertIn(f"      {name}: ${{{{ steps.resolve.outputs.{name} }}}}\n", resolver)
                # What the dispatch facade sends is an input the workflow declares.
                self.assertIn(f'inputs["{name}"] = ', script)

    FLOOR_STEPS = (
        "Check once whether every Core crate is on crates.io",
        "Read the accepted candidate's floor record",
        "Re-resolve the packaged Meta crates against crates.io without building",
        "Package the Meta crates without a patch",
        "Reuse the candidate's floor record only if everything it binds still holds",
        "Wait until the Core crates Meta depends on are on crates.io at the declared version",
        "Build the packaged Meta crates against published Core",
        "Compare the wait's crates with the crates the floor check resolved",
        "Bind the floor record",
    )

    def floor_steps(self, mode, *, published="", present="", reuse=""):
        """The floor_check steps that run, under GitHub's step semantics with
        every earlier step successful, given the steps' outputs."""
        context = {"needs_resolve_release_outputs_mode": mode,
                   "steps_published_outputs_core_published": published,
                   "steps_record_outputs_present": present, "steps_reuse_outputs_reuse": reuse}
        ran = []
        for step in self.FLOOR_STEPS:
            block = step_block(step, "floor_check", META_RELEASE_WORKFLOW).splitlines()
            conditions = [i for i, line in enumerate(block) if line.startswith("        if:")]
            self.assertEqual(len(conditions), 1, step)
            value = block[conditions[0]].split(":", 1)[1].strip()
            if value == ">-":
                folded = []
                for line in block[conditions[0] + 1:]:
                    if not line.startswith("          "):
                        break
                    folded.append(line.strip())
                value = " ".join(folded)
            if evaluate_condition(value, **context):
                ran.append(step)
        return ran

    def test_a_candidate_builds_and_binds_only_when_cores_crates_are_published(self):
        published = self.floor_steps("candidate", published="true")
        self.assertEqual(published, ["Check once whether every Core crate is on crates.io",
                                     "Build the packaged Meta crates against published Core",
                                     "Compare the wait's crates with the crates the floor check resolved",
                                     "Bind the floor record"])
        self.assertEqual(self.floor_steps("candidate", published="false"),
                         ["Check once whether every Core crate is on crates.io"])

    def test_a_promotion_builds_unless_the_record_holds(self):
        full = ["Read the accepted candidate's floor record",
                "Wait until the Core crates Meta depends on are on crates.io at the declared version",
                "Build the packaged Meta crates against published Core",
                "Compare the wait's crates with the crates the floor check resolved"]
        checks = ["Re-resolve the packaged Meta crates against crates.io without building",
                  "Package the Meta crates without a patch",
                  "Reuse the candidate's floor record only if everything it binds still holds"]
        self.assertEqual(self.floor_steps("promote", present="false"), full)
        self.assertEqual(self.floor_steps("promote", present="true", reuse="false"),
                         [full[0], *checks, *full[1:]])
        self.assertEqual(self.floor_steps("promote", present="true", reuse="true"), [full[0], *checks])
        # A registry retry builds as before.
        self.assertEqual(self.floor_steps("existing"), full[1:])

    def test_the_floor_record_steps_run_the_workflow_tools_and_only_one_holds_the_token(self):
        block = job_block("floor_check", META_RELEASE_WORKFLOW)
        for command in ("floor-index", "floor-record --output", "floor-reuse", "floor-bind --floor-dir"):
            self.assertIn(f"python3 .release-tools/meta/scripts/release-candidate.py {command}", block)
        self.assertEqual(block.count("GH_TOKEN"), 1)
        self.assertIn("GH_TOKEN: ${{ github.token }}",
                      step_block("Read the accepted candidate's floor record", "floor_check", META_RELEASE_WORKFLOW))
        self.assertNotIn("secrets.", block)
        for step in ("Re-resolve the packaged Meta crates against crates.io without building",
                     "Package the Meta crates without a patch"):
            self.assertIn("continue-on-error: true", step_block(step, "floor_check", META_RELEASE_WORKFLOW))
        self.assertIn("--no-build", step_block("Re-resolve the packaged Meta crates against crates.io without building",
                                               "floor_check", META_RELEASE_WORKFLOW))

    def test_no_checksum_is_taken_of_a_crate_the_registry_would_refuse(self):
        """crates.io refuses a crate file above 10 MiB. Each step that takes
        the Meta crates' checksums first weighs the archives its job just
        packaged (no second packaging), so a promotion reuses no floor record
        for such a crate and no candidate or publisher is handed its
        checksum. The floor build weighs its own archives in the script."""
        weigh = ('python3 scripts/published_crates_standalone.py package-size --product meta '
                 '--package-dir "${CARGO_TARGET_DIR}/package"')
        for step, job in (("Package the Meta crates without a patch", "floor_check"),
                          ("Record the crate checksums", "verify_crate_packages")):
            with self.subTest(step=step):
                block = step_block(step, job, META_RELEASE_WORKFLOW)
                self.assertEqual(block.count(weigh), 1)
                self.assertLess(block.index("set -euo pipefail"), block.index(weigh))
                self.assertLess(block.index(weigh), block.index("sha256sum"))
                self.assertLess(block.index(weigh), block.index("GITHUB_OUTPUT"))
                self.assertEqual(job_block(job, META_RELEASE_WORKFLOW).count("repo-cargo package"), 1)

    def test_the_ci_gate_needs_only_the_resolver_and_runs_in_every_mode(self):
        """A candidate's legs no longer precede the gate: it polls beside them."""
        self.assertEqual(self.needs("require_ci_green"), ["resolve_release"])
        self.assertIn("!cancelled()", self.condition("require_ci_green"))
        for mode in ("candidate", "promote", "existing", "assets", "tag"):
            for resolved in ("success", "failure", "skipped", "cancelled"):
                context = meta_context(mode, event="push" if mode == "tag" else "workflow_dispatch")
                context["needs_resolve_release_result"] = resolved
                with self.subTest(mode=mode, resolved=resolved):
                    self.assertEqual(
                        job_runs("require_ci_green", workflow=META_RELEASE_WORKFLOW, jobs=META_JOBS, **context),
                        resolved == "success")

    def test_a_candidate_collects_only_with_green_ci_and_built_legs(self):
        for gate, status in itertools.product(("require_ci_green", "build_binaries"),
                                              ("failure", "cancelled", "skipped")):
            with self.subTest(gate=gate, status=status):
                results = meta_results(meta_context("candidate", False, False), {gate: status})
                other = "build_binaries" if gate == "require_ci_green" else "require_ci_green"
                self.assertEqual(results[other], "success")
                self.assertEqual(results["collect_candidate"], "skipped")

    def test_a_failed_ci_gate_publishes_nothing_in_any_mode(self):
        for mode, publish, dry, status in itertools.product(
            ("promote", "existing", "assets"), (False, True), (False, True), ("failure", "cancelled", "skipped"),
        ):
            with self.subTest(mode=mode, publish=publish, dry=dry, status=status):
                results = meta_results(meta_context(mode, publish, dry), {"require_ci_green": status})
                self.assertEqual({job for job in self.TRACKED if results[job] == "success"}, set())

    def test_publication_helpers_run_from_the_sparse_workflow_checkout(self):
        candidate = ["/meta/scripts/release-candidate.py", "/meta/scripts/verify-release-assets.py"]
        registry = ["/meta/scripts/verify-published-registries.py"]
        for jobs, source_step, paths in (
            (("verify_release_assets", "publish_github_release", "add_trailing_tier"),
             "Checkout immutable source", candidate),
            (("publish_sdk_packages", "publish_registries"), "Checkout", registry),
        ):
            for job in jobs:
                with self.subTest(job=job):
                    source = step_block(source_step, job, META_RELEASE_WORKFLOW)
                    self.assertIn("ref: ${{ needs.resolve_release.outputs.sha }}", source)
                    self.assertNotIn("sparse-checkout", source)
                    tools = step_block("Checkout immutable workflow tools", job, META_RELEASE_WORKFLOW)
                    self.assertIn("ref: ${{ github.workflow_sha }}", tools)
                    self.assertIn("path: .release-tools", tools)
                    self.assertIn("sparse-checkout-cone-mode: false", tools)
                    listed = tools.split("sparse-checkout: |", 1)[1].splitlines()
                    self.assertEqual([line.strip() for line in listed if line.startswith(" " * 12)], paths)
            # Catch a new sibling import missing from the workflow checkout.
            with tempfile.TemporaryDirectory() as tmp:
                for path in paths:
                    dest = Path(tmp) / path[1:]
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(ROOT.parent / path[1:], dest)
                subprocess.run([sys.executable, "-IB", paths[0][1:], "--help"],
                               cwd=tmp, check=True, stdout=subprocess.DEVNULL)

    def test_promotion_stages_through_a_checkout_that_can_fetch_cores_tag(self):
        """stage fetches Core's tag of the declared version from origin and
        compares the candidate's bound crates/ tree with it, in both jobs
        that stage a promotion; their source checkout keeps its credentials
        and full history for that fetch."""
        for job, step in (("verify_release_assets", "Verify selected candidate"),
                          ("publish_github_release", "Reverify original candidate before publication")):
            with self.subTest(job=job):
                block = step_block(step, job, META_RELEASE_WORKFLOW)
                self.assertIn("release-candidate.py stage --output-dir release-assets --proof-dir release-proofs",
                              block)
                self.assertIn("if: needs.resolve_release.outputs.mode == 'promote'", block)
                checkout = step_block("Checkout immutable source", job, META_RELEASE_WORKFLOW)
                self.assertIn("fetch-depth: 0", checkout)
                self.assertNotIn("persist-credentials", checkout)


class MetaRegistryReadbackWaitTests(unittest.TestCase):
    """meta-release.yml: a registry accepts an upload before it serves the
    version. The job that published the SDK packages ends only when PyPI and
    npm serve them, and the crate job's readback of every registry keeps the
    verifier's own wait."""

    WAIT = "Wait until PyPI and npm serve the exact SDK packages"
    READBACK = "Verify exact packages are public on every registry"
    TOOLS = "Checkout immutable workflow tools"
    # The workflow's own copy: the workflow file is always main's, the
    # checked-out source is the released commit, which can be older than
    # the verifier's flags.
    VERIFIER = ('python3 .release-tools/meta/scripts/verify-published-registries.py '
                '--version "${RELEASE_VERSION}"')
    SOURCE_COPY = " meta/scripts/verify-published-registries.py"

    def assert_runs_the_workflows_own_verifier(self, job_name: str, step: str):
        job = job_block(job_name, META_RELEASE_WORKFLOW)
        steps = [line[len("      - name: "):] for line in job.splitlines()
                 if line.startswith("      - name: ")]
        # The tools arrive after every publish step, right before the read.
        self.assertEqual(steps[-2:], [self.TOOLS, step])
        tools = step_block(self.TOOLS, job_name, META_RELEASE_WORKFLOW)
        self.assertEqual(scalar(tools, "ref", "          "), "${{ github.workflow_sha }}")
        self.assertEqual(scalar(tools, "path", "          "), ".release-tools")
        self.assertEqual(scalar(tools, "if", "        "),
                         "needs.resolve_release.outputs.dry_run == 'false'")
        self.assertNotIn(self.SOURCE_COPY, job)

    def test_the_sdk_job_ends_only_when_pypi_and_npm_serve_the_packages(self):
        job = job_block("publish_sdk_packages", META_RELEASE_WORKFLOW)
        steps = [line for line in job.splitlines() if line.startswith("      - name: ")]
        self.assertEqual(steps[-4:], [
            "      - name: Publish Python SDK",
            "      - name: Publish TypeScript SDK",
            f"      - name: {self.TOOLS}",
            f"      - name: {self.WAIT}",
        ])
        self.assert_runs_the_workflows_own_verifier("publish_sdk_packages", self.WAIT)
        block = step_block(self.WAIT, "publish_sdk_packages", META_RELEASE_WORKFLOW)
        condition = scalar(block, "if", "        ")
        for dry in ("false", "true", ""):
            with self.subTest(dry=dry):
                self.assertEqual(
                    evaluate_condition(condition, needs_resolve_release_outputs_dry_run=dry),
                    dry == "false",
                )
        self.assertIn("          RELEASE_VERSION: ${{ needs.resolve_release.outputs.version }}", block)
        script = step_script(self.WAIT, "publish_sdk_packages", META_RELEASE_WORKFLOW)
        self.assertEqual(
            [line.strip() for line in script.splitlines() if line.strip()],
            ["set -euo pipefail", f"{self.VERIFIER} \\", "--only-registry PyPI --only-registry npm"],
        )
        # A read of public registries: no credential reaches it, and its
        # failure fails the job.
        self.assertNotIn("secrets.", block)
        self.assertNotIn("continue-on-error:", job)

    def test_the_crate_jobs_readback_keeps_every_registry_and_the_verifiers_own_wait(self):
        script = step_script(self.READBACK, "publish_registries", META_RELEASE_WORKFLOW)
        self.assertIn(self.VERIFIER, script)
        self.assert_runs_the_workflows_own_verifier("publish_registries", self.READBACK)
        for flag in ("--only-registry", "--only-crates", "--attempts", "--deadline-seconds",
                     "--delay-seconds"):
            with self.subTest(flag=flag):
                self.assertNotIn(flag, script)
        # The crate job runs after a failed SDK job too, so its readback is
        # what fails the run when a registry never serves.
        self.assertIn(
            "(needs.publish_sdk_packages.result == 'success' ||\n"
            "       needs.publish_sdk_packages.result == 'failure')",
            job_block("publish_registries", META_RELEASE_WORKFLOW),
        )


# Runs a github-script body as actions/github-script does (an AsyncFunction of
# require, github, context and core) against a scenario: the ci.yml runs the
# runs API lists at each round (the last list stays), Meta CI's runs per event
# likewise, and each Meta CI run attempt's jobs, served a page at a time.
#
# The clock is fake and its timers can be cleared. A timer moves the clock
# when it FIRES, never when it is set: timers fire in the order of their due
# times, one at a time, each once everything that was ready has run, and a
# cleared timer never fires. So a gate that never finds what it needs reaches
# its deadline at once, and a bound that a read beats costs no time. `sleeps`
# counts the gate's own timers that fired: a poll's sleep, or a read's bound
# that no answer beat.
#
# An entry of a timeline (and of `job_pages` and `artifact_reads`) is the
# answer itself, or an object that says how the request behaves:
#   runs       the runs it answers with (a runs list only; default none)
#   answer     the response's `data`, verbatim (an answer of any shape)
#   bytes      the response's `data` as these bytes (base64): a download
#   error      thrown in place of an answer: status (an HTTP answer of that
#              status, which the error carries as its `response`; with
#              `response: false` a bare status with no answer behind it, as
#              the pinned client gives 500 to every failure that got none),
#              code, cause_code (a code on the error's cause), message,
#              type ("TypeError")
#   after_ms   the answer takes this long, in the clock's own order: a timer
#              due earlier fires first
#   stall_ms   the clock moves this far while the answer is on its way and the
#              answer is handed over before any timer fires: a starved runner
#   hang       no answer, ever
# No request of the harness ends on its signal: a request that the gate
# abandoned still answers, as a client that ignores the signal would have it.
#
# `calls` lists every request in order: its round (`poll`), the clock at its
# start (`at_ms`, from the gate's start), whether it carried a signal
# (`signal`) and whether that signal was already aborted (`aborted`), and for
# a jobs page whether the client's own pagination asked for it (`paginated`).
# A body that never finishes (a request hangs and nothing bounds it) leaves
# `error` saying so. Usage: node <harness> <script> <scenario.json> <result.json>.
POLLING_GATE_HARNESS = r"""
"use strict";
const fs = require("fs");
const [scriptPath, scenarioPath, resultPath] = process.argv.slice(2);
const body = fs.readFileSync(scriptPath, "utf8");
const scenario = JSON.parse(fs.readFileSync(scenarioPath, "utf8"));
const AsyncFunction = Object.getPrototypeOf(async () => {}).constructor;
const START = 1000000;
const clock = { now: START, sleeps: 0, round: -1 };
Date.now = () => clock.now;
const timers = new Map();
let nextTimer = 1;
let armed = false;
const arm = () => {
  if (!armed && timers.size > 0) {
    armed = true;
    setImmediate(fire);
  }
};
function fire() {
  armed = false;
  let next = null;
  for (const timer of timers.values()) {
    if (!next || timer.due < next.due) next = timer;
  }
  if (!next) return;
  timers.delete(next.id);
  clock.now = Math.max(clock.now, next.due);
  if (next.own) clock.sleeps += 1;
  next.callback(...next.args);
  arm();
}
const startTimer = (own, callback, ms, args) => {
  const id = nextTimer;
  nextTimer += 1;
  timers.set(id, { id, due: clock.now + (Number(ms) || 0), own, callback, args });
  arm();
  return id;
};
globalThis.setTimeout = (callback, ms, ...args) => startTimer(true, callback, ms, args);
globalThis.clearTimeout = (id) => { timers.delete(id); };
const after = (ms) => new Promise((resolve) => startTimer(false, resolve, ms, []));
const at = (timeline) => timeline[Math.min(Math.max(clock.round, 0), timeline.length - 1)];
const result = { outputs: {}, failed: null, warnings: [], infos: [], calls: [], error: null };
let count = 0;
const seen = (params, record) => {
  count += 1;
  if (count > 100000) throw new Error("no verdict after 100000 API calls");
  const signal = params && params.request && params.request.signal;
  result.calls.push({ poll: Math.max(clock.round, 0), at_ms: clock.now - START, signal: Boolean(signal),
    aborted: Boolean(signal && signal.aborted), ...record });
};
const failure = (spec) => {
  const text = spec.message || (spec.type === "TypeError" ? "boom" : "request failed");
  const error = spec.type === "TypeError" ? new TypeError(text) : new Error(text);
  for (const key of ["status", "code"]) {
    if (key in spec) error[key] = spec[key];
  }
  // A status is an HTTP answer, and the error carries that answer, as the
  // client's does; `response: false` is a status with no answer behind it.
  if ("status" in spec && spec.response !== false) {
    error.response = { status: spec.status, headers: {}, data: { message: text } };
  }
  if (spec.cause_code) error.cause = { code: spec.cause_code };
  return error;
};
// `entry` is an answer or a behaviour (an object that is not a list).
const respond = async (entry, answer) => {
  const behaviour = entry && typeof entry === "object" && !Array.isArray(entry) ? entry : {};
  if (behaviour.hang) await new Promise(() => {});
  if (behaviour.after_ms) await after(behaviour.after_ms);
  if (behaviour.stall_ms) clock.now += behaviour.stall_ms;
  if (behaviour.error) throw failure(behaviour.error);
  if ("bytes" in behaviour) return { data: Buffer.from(behaviour.bytes, "base64") };
  return "answer" in behaviour ? { data: behaviour.answer } : answer(behaviour);
};
// How a request of the attestation read behaves: one behaviour for every
// round, or a list of them by round (the last stays; null answers as usual).
const artifactRead = (which) => {
  const behaviour = (scenario.artifact_reads || {})[which];
  return Array.isArray(behaviour) ? at(behaviour) : behaviour;
};
const jobsPage = async (params, paginated) => {
  const key = `${params.run_id}/${params.attempt_number}`;
  const page = params.page || 1;
  const size = params.per_page || 30;
  seen(params, { jobs_of: key, page, per_page: size, paginated });
  const all = scenario.jobs[key] || [];
  return respond(((scenario.job_pages || {})[key] || {})[String(page)], () => ({
    data: { total_count: all.length, jobs: all.slice((page - 1) * size, page * size).map((job) => ({ ...job })) },
  }));
};
const listJobsForWorkflowRunAttempt = (params) => jobsPage(params, false);
const github = {
  rest: { actions: {
    listWorkflowRuns: async (params) => {
      if (params.workflow_id === "ci.yml") clock.round += 1;
      const { request, ...sent } = params;
      seen(params, sent);
      const timeline = params.workflow_id === "ci.yml" ? scenario.ci : (scenario.meta[params.event] || [[]]);
      const entry = at(timeline);
      if (entry && entry.fetch_error) {
        // Model the pinned client's treatment of a rejected fetch. It keeps
        // the request, drops the cause and supplies its own status of 500.
        const transport = request.fetch || listRuns.endpoint.DEFAULTS.request.fetch;
        try {
          await transport("/runs", { signal: request.signal });
        } catch (original) {
          if (original.name === "AbortError") throw original;
          const wrapped = failure({ status: 500, response: false, message: "fetch failed" });
          wrapped.request = { request: entry.unrelated ? {} : { fetch: transport } };
          throw wrapped;
        }
      }
      const runs = (behaviour) => (Array.isArray(entry) ? entry : behaviour.runs || []).map((run) => ({ ...run }));
      return respond(entry, (behaviour) => ({ data: { total_count: 0, workflow_runs: runs(behaviour) } }));
    },
    listJobsForWorkflowRunAttempt,
    // A ci.yml run's artifacts, each a zip (base64 in the scenario).
    listWorkflowRunArtifacts: async (params) => {
      seen(params, { artifacts_of: params.run_id, name: params.name });
      const artifacts = (scenario.artifacts || [])
        .filter((artifact) => artifact.run_id === params.run_id && artifact.name === params.name)
        .map(({ id, name, expired }) => ({ id, name, expired }));
      return respond(artifactRead("list"),
        () => ({ data: { total_count: artifacts.length, artifacts } }));
    },
    downloadArtifact: async (params) => {
      seen(params, { download_of: params.artifact_id });
      const artifact = (scenario.artifacts || []).find((candidate) => candidate.id === params.artifact_id);
      if (!artifact) throw new Error(`no artifact ${params.artifact_id}`);
      return respond(artifactRead("download"), () => ({ data: Buffer.from(artifact.zip, "base64") }));
    },
  } },
  // The client's own pagination: it asks for every page itself, and nothing
  // of the gate stands between two of its pages. The gate must not use it:
  // the rows refuse a jobs page that came this way.
  paginate: async (method, params) => {
    if (method !== listJobsForWorkflowRunAttempt) throw new Error("unexpected paginated method");
    const jobs = [];
    for (let page = 1; ; page += 1) {
      const { data } = await jobsPage({ ...params, page }, true);
      jobs.push(...data.jobs);
      if (data.jobs.length < (params.per_page || 30) || jobs.length >= data.total_count) return jobs;
    }
  },
};
const listRuns = github.rest.actions.listWorkflowRuns;
listRuns.endpoint = { DEFAULTS: { request: { fetch: async (path, options) => {
  if (path !== "/runs" || !options.signal) throw new Error("lost request arguments");
  const entry = at(scenario.ci);
  throw failure(entry.fetch_error);
} } } };
const core = {
  debug: () => {}, notice: () => {}, error: () => {},
  info: (message) => result.infos.push(String(message)),
  warning: (message) => result.warnings.push(String(message)),
  setFailed: (message) => { if (result.failed === null) result.failed = String(message); },
  setOutput: (name, value) => { result.outputs[name] = String(value); },
};
process.env.RELEASE_SHA = scenario.sha;
process.env.CI_BYPASS = scenario.bypass;
process.env.RUNNER_TEMP = scenario.runner_temp;
process.env.RELEASE_MODE = scenario.mode;
let finished = false;
const measure = () => {
  result.sleeps = clock.sleeps;
  result.rounds = clock.round + 1;
  result.elapsed_minutes = (clock.now - START) / 60000;
};
process.on("exit", () => {
  if (!finished) {
    result.error = "the gate never finished: a request hangs and nothing of the gate ends the wait for it";
    measure();
    fs.writeFileSync(resultPath, JSON.stringify(result));
  }
});
(async () => {
  try {
    await new AsyncFunction("require", "github", "context", "core", body)(
      require, github, { repo: { owner: "lukacf", repo: "meerkat" } }, core);
  } catch (error) {
    result.error = String((error && error.stack) || error);
  }
  measure();
  // What the gate abandoned may still answer: it is let to, so that a
  // request it then starts is in `calls`.
  while (timers.size > 0) {
    await new Promise((resolve) => setImmediate(resolve));
  }
  finished = true;
  fs.writeFileSync(resultPath, JSON.stringify(result));
})();
"""


def run_polling_gate(body, ci, *, meta_push=None, meta_dispatch=None, jobs=None, sha="deadbeef", bypass="false",
                     attestations=(), reader=False, parent_reader="real", changed=(), mode="promote",
                     job_pages=None, artifact_reads=None):
    """Run the gate in a scratch directory: `reader` gives the job the
    product-scoped evidence reader, both the checkout's own copy of
    scripts/ci-product-evidence.mjs (which must never judge: the release
    commit could edit it) and, as `parent_reader` says, the copy of the
    commit's first parent that the job writes under RUNNER_TEMP ("real";
    "refusing", a copy whose rule refuses every run; "throwing", a copy whose
    judge throws on every record; None, a parent without
    the reader), with `changed`, the commit's changed paths (None: unknown).
    `attestations` are the (run id, attempt, record) exact-tree attestations
    the ci.yml runs left. `job_pages` maps a run attempt ("77/1") and a page
    number ("2") to how that page's request behaves, and `artifact_reads`
    does the same for the attestation's two requests ("list", "download"),
    each one behaviour for every round or a list of them by round:
    see the harness for a behaviour's keys."""
    artifacts = []
    for number, (run_id, attempt, record) in enumerate(attestations, start=1):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
            bundle.writestr("attestation.json", json.dumps(record))
        artifacts.append({"id": number, "run_id": run_id, "name": f"meerkat-ci-attestation-{sha}-{attempt}",
                          "expired": False, "zip": base64.b64encode(archive.getvalue()).decode("ascii")})
    with fixture_directory() as tmp:
        runner_temp = tmp / "runner-temp"
        scenario = {"sha": sha, "bypass": bypass, "ci": ci,
                    "meta": {"push": meta_push or [[]], "workflow_dispatch": meta_dispatch or [[]]},
                    "jobs": jobs or {}, "artifacts": artifacts, "runner_temp": str(runner_temp), "mode": mode,
                    "job_pages": job_pages or {}, "artifact_reads": artifact_reads or {}}
        for name, text in (("harness.js", POLLING_GATE_HARNESS), ("gate.js", body),
                           ("scenario.json", json.dumps(scenario))):
            (tmp / name).write_text(text)
        source = ROOT.parent / "scripts" / "ci-product-evidence.mjs"
        parent = runner_temp / "ci-evidence-parent"
        parent.mkdir(parents=True)
        if reader:
            (tmp / "scripts").mkdir()
            shutil.copy(source, tmp / "scripts" / "ci-product-evidence.mjs")
            if parent_reader == "real":
                shutil.copy(source, parent / "ci-product-evidence.mjs")
            elif parent_reader == "refusing":
                shutil.copy(source, parent / "ci-product-evidence-real.mjs")
                (parent / "ci-product-evidence.mjs").write_text(
                    'export * from "./ci-product-evidence-real.mjs";\n'
                    'export function acceptance() { return { accepted: false, reasons: ["this copy refuses"] }; }\n')
            elif parent_reader == "throwing":
                # A copy whose judge has a fault of its own: it throws on
                # every record.
                shutil.copy(source, parent / "ci-product-evidence-real.mjs")
                (parent / "ci-product-evidence.mjs").write_text(
                    'export * from "./ci-product-evidence-real.mjs";\n'
                    'export function acceptance() { throw new Error("the judge broke"); }\n')
            elif parent_reader == "failing after the download":
                # A copy that reads the attestation to the end, download
                # and all, and then fails with a system's error.
                shutil.copy(source, parent / "ci-product-evidence-real.mjs")
                (parent / "ci-product-evidence.mjs").write_text(
                    'import { attestationOfRun as read } from "./ci-product-evidence-real.mjs";\n'
                    'export * from "./ci-product-evidence-real.mjs";\n'
                    'export async function attestationOfRun(github, options) {\n'
                    '  await read(github, options);\n'
                    '  throw Object.assign(new Error("ENOSPC: no space left on device, write"),\n'
                    '    { code: "ENOSPC", errno: -28, syscall: "write" });\n'
                    '}\n')
        if changed is not None:
            # As the parent-reader step lists them (`git diff --name-status
            # --no-renames`): a bare path here is a modified one.
            (parent / "changed-paths.txt").write_text(
                "".join(f"{path}\n" if "\t" in path else f"M\t{path}\n" for path in changed))
        subprocess.run(["node", str(tmp / "harness.js"), str(tmp / "gate.js"), str(tmp / "scenario.json"),
                        str(tmp / "result.json")], check=True, capture_output=True, text=True, cwd=tmp)
        return json.loads((tmp / "result.json").read_text())


# The copies of the evidence reader in the parent-reader step's scratch
# history, and the git identity it commits with.
PARENT_READER_COPIES = {
    "first parent's": "// the release commit's first parent's reader\n",
    "release commit's own": "// the release commit's own reader\n",
    "second parent's": "// the release commit's second parent's reader\n",
}
SCRATCH_GIT_ENV = {"GIT_AUTHOR_NAME": "parent-reader", "GIT_AUTHOR_EMAIL": "parent-reader@example.invalid",
                   "GIT_COMMITTER_NAME": "parent-reader", "GIT_COMMITTER_EMAIL": "parent-reader@example.invalid",
                   "GIT_CONFIG_NOSYSTEM": "1"}


def parent_reader_history(root):
    """A scratch history for the parent-reader step, by commit name: `base`
    has no reader and `no-reader` is its child; `parent` adds the reader to
    `base`; `linear`, a child of `parent`, edits the reader, the planner and
    a Core file; `rename`, another child, renames ci/products.json; `side`,
    another child, edits the reader and the planner, and `merge` merges it
    into `parent` (first parent `parent`)."""
    reader = "scripts/ci-product-evidence.mjs"
    env = {"PATH": os.environ["PATH"], "HOME": str(root), **SCRATCH_GIT_ENV}
    commits = {}

    def git(*args):
        return subprocess.run(["git", "-c", "commit.gpgsign=false", *args], cwd=root, env=env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def commit(name, files, removed=()):
        for path in removed:
            (root / path).unlink()
        for path, text in files.items():
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(text)
        git("add", "-A")
        git("commit", "-q", "-m", name)
        commits[name] = git("rev-parse", "HEAD")

    git("init", "-q", "-b", "main")
    commit("base", {"crates/core/src/lib.rs": "pub fn f() {}\n", "ci/products.json": "{}\n",
                    "scripts/ci-cargo-lanes.mjs": "// 1\n"})
    commit("no-reader", {"crates/core/src/lib.rs": "pub fn g() {}\n"})
    git("checkout", "-q", "--detach", commits["base"])
    commit("parent", {reader: PARENT_READER_COPIES["first parent's"]})
    commit("linear", {reader: PARENT_READER_COPIES["release commit's own"], "scripts/ci-cargo-lanes.mjs": "// 2\n",
                      "crates/core/src/lib.rs": "pub fn h() {}\n"})
    git("checkout", "-q", "--detach", commits["parent"])
    commit("rename", {"ci/products-moved.json": "{}\n"}, removed=("ci/products.json",))
    git("checkout", "-q", "--detach", commits["parent"])
    commit("side", {reader: PARENT_READER_COPIES["second parent's"], "scripts/ci-cargo-lanes.mjs": "// 3\n"})
    git("checkout", "-q", "--detach", commits["parent"])
    git("merge", "-q", "--no-ff", "-m", "merge", commits["side"])
    commits["merge"] = git("rev-parse", "HEAD")
    return commits


def run_parent_reader_step(checkout, release_sha, runner_temp):
    """Run require_ci_green's parent-reader step, verbatim, in `checkout`
    for the release commit `release_sha`: its result, the judge it wrote
    (None: none) and the paths of the changes it listed (None: no list)."""
    script = step_script("Read the CI evidence reader of the release commit's parent", "require_ci_green",
                         META_RELEASE_WORKFLOW)
    runner_temp.mkdir()
    result = subprocess.run(["bash", "-c", script], cwd=checkout, capture_output=True, text=True,
                            env={"PATH": os.environ["PATH"], "HOME": str(checkout), **SCRATCH_GIT_ENV,
                                 "RUNNER_TEMP": str(runner_temp), "RELEASE_SHA": release_sha})
    parent = runner_temp / "ci-evidence-parent"
    judge, changes = parent / "ci-product-evidence.mjs", parent / "changed-paths.txt"
    # One path a line, or a status and a tab before it.
    listed = ([line.split("\t")[-1] for line in changes.read_text().splitlines() if line.strip()]
              if changes.exists() else None)
    return result, judge.read_text() if judge.exists() else None, listed


class MetaCiGateTests(unittest.TestCase):
    """meta-release.yml's CI gate, its real JavaScript under a fake clock: it
    polls exact-main CI and Meta CI until both are green or 120 minutes
    elapsed, and a green re-run attempt counts. A read of GitHub that fails
    in a retried class is no answer and is read again inside the same
    deadline; no request begins at or after the deadline, and an answer in
    hand only then gives no credit."""

    CI = {"id": 42, "run_attempt": 1, "head_sha": "deadbeef", "head_branch": "main", "event": "push",
          "status": "completed", "conclusion": "success", "html_url": "https://example.invalid/runs/42"}
    META = {"id": 77, "run_attempt": 1, "head_sha": "deadbeef", "head_branch": "main", "event": "push",
            "status": "completed", "conclusion": "success", "html_url": "https://example.invalid/runs/77"}
    JOBS = {"77/1": [{"name": "warm-cache", "conclusion": "success"}, {"name": "meta-checks", "conclusion": "success"}]}
    MINUTE = 60 * 1000

    def run_gate(self, ci, *, meta_push=None, **kwargs):
        """The gate's result, whatever it is, after the two checks every row
        makes of its requests."""
        body = github_script_body("Wait for green exact-main CI and Meta CI at this commit", "require_ci_green",
                                  META_RELEASE_WORKFLOW)
        meta = [[self.META]] if meta_push is None else meta_push
        result = run_polling_gate(body, ci, meta_push=meta, jobs=kwargs.pop("jobs", self.JOBS), **kwargs)
        self.assert_asks_each_page(result)
        self.assert_no_request_begins_late(result, 240 if kwargs.get("mode") == "candidate" else 120)
        return result

    def gate(self, ci, **kwargs):
        result = self.run_gate(ci, **kwargs)
        self.assertIsNone(result["error"])
        return result

    def assert_asks_each_page(self, result):
        """The gate asks for each page of a jobs list itself, so that each
        page passes its start test: the client's own pagination would ask
        for the later pages with nothing of the gate in between."""
        self.assertEqual([call for call in result["calls"] if call.get("paginated")], [],
                         "the gate read a jobs page through the client's own pagination")

    def assert_no_request_begins_late(self, result, deadline_minutes):
        """No request begins at or after the deadline, none begins for a read
        that was abandoned at its bound, and every request carries its
        read's signal."""
        deadline = deadline_minutes * self.MINUTE
        for call in result["calls"]:
            self.assertLess(call["at_ms"], deadline, f"a request began at or after the deadline: {call}")
            self.assertFalse(call["aborted"], f"a request began for a read that was already abandoned: {call}")
            self.assertTrue(call["signal"], f"a request carried no signal: {call}")

    @staticmethod
    def requests(result, **match):
        """The requests of the result whose record has these values."""
        return [call for call in result["calls"] if all(call.get(key) == value for key, value in match.items())]

    def accepted(self, result, run_id="42", attempt="1"):
        self.assertIsNone(result["failed"])
        self.assertEqual(result["outputs"], {"run_id": run_id, "run_attempt": attempt})

    def test_green_ci_and_meta_ci_are_accepted_at_once(self):
        result = self.gate([[self.CI]])
        self.accepted(result)
        self.assertEqual(result["sleeps"], 0)
        first = result["calls"][0]
        self.assertEqual({key: first[key] for key in ("workflow_id", "branch", "event", "head_sha")},
                         {"workflow_id": "ci.yml", "branch": "main", "event": "push", "head_sha": "deadbeef"})

    def test_pending_ci_is_awaited_until_green(self):
        pending = {**self.CI, "status": "in_progress", "conclusion": None}
        for queued in ([], [{**self.CI, "status": "queued", "conclusion": None}], [pending]):
            with self.subTest(first=queued):
                result = self.gate([queued, [pending], [pending], [self.CI]])
                self.accepted(result)
                self.assertEqual(result["sleeps"], 3)

    def test_a_green_re_run_attempt_of_a_red_run_counts(self):
        red = {**self.CI, "conclusion": "failure"}
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        result = self.gate([[red], [red], [rerun], [{**self.CI, "run_attempt": 2}]])
        self.accepted(result, attempt="2")
        self.assertEqual(result["warnings"], [])

    def test_a_cancelled_run_is_reported_once_and_its_green_re_run_counts(self):
        cancelled = {**self.CI, "conclusion": "cancelled"}
        result = self.gate([[cancelled], [cancelled], [cancelled], [{**self.CI, "run_attempt": 2}]])
        self.accepted(result, attempt="2")
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("gh run rerun 42 --repo lukacf/meerkat", result["warnings"][0])

    def test_the_gate_fails_at_its_deadline_without_green_ci(self):
        for runs in ([], [{**self.CI, "status": "in_progress", "conclusion": None}],
                     [{**self.CI, "conclusion": "failure"}], [{**self.CI, "conclusion": "cancelled"}]):
            with self.subTest(runs=runs):
                result = self.gate([runs])
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                self.assertEqual(result["outputs"], {})
                self.assertEqual((result["elapsed_minutes"], result["sleeps"]), (120, 240))

    def test_meta_ci_is_awaited_and_its_deadline_names_the_dispatch(self):
        running = {**self.META, "status": "in_progress", "conclusion": None}
        result = self.gate([[self.CI]], meta_push=[[running], [running], [self.META]])
        self.accepted(result)
        self.assertEqual(result["sleeps"], 2)
        # A green Meta CI run that never ran Meta's lanes is no evidence.
        skipped = {"77/1": [{"name": "meta-checks", "conclusion": "skipped"}]}
        for meta, jobs in (([[running]], self.JOBS), ([[self.META]], skipped), ([[]], self.JOBS)):
            with self.subTest(meta=meta, jobs=jobs):
                result = self.gate([[self.CI]], meta_push=meta, jobs=jobs)
                self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
                self.assertIn("Dispatch meta-ci.yml on main at this commit", result["failed"])
                self.assertEqual(result["outputs"], {})

    def test_a_dispatched_meta_ci_run_on_main_counts(self):
        dispatched = {**self.META, "event": "workflow_dispatch"}
        result = self.gate([[self.CI]], meta_push=[[]], meta_dispatch=[[dispatched]])
        self.accepted(result)

    def test_runs_of_another_commit_branch_or_event_never_count(self):
        for change in ({"head_sha": "other"}, {"head_branch": "feature"}, {"event": "pull_request"}):
            with self.subTest(ci=change):
                result = self.gate([[{**self.CI, **change}]])
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
        # Meta CI runs are listed per event by the API; the gate itself
        # checks their commit and branch.
        for change in ({"head_sha": "other"}, {"head_branch": "feature"}):
            with self.subTest(meta=change):
                result = self.gate([[self.CI]], meta_push=[[{**self.META, **change}]])
                self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])

    def test_only_the_resolvers_bypass_skips_the_gate(self):
        result = self.gate([[]], bypass="true")
        self.assertEqual((result["calls"], result["failed"], result["outputs"]), ([], None, {}))
        for bypass in ("false", "", "TRUE", "1"):
            with self.subTest(bypass=bypass):
                self.assertIsNotNone(self.gate([[]], bypass=bypass)["failed"])

    @staticmethod
    def scoped(failed, conclusion="failure", extra=()):
        """A failed run's attestation whose product evidence shows only the
        `failed` jobs (name: product) unsuccessful, each with `conclusion`
        ("cancelled" for a row that reached its time cap); `extra` are
        further job records as the gate writes them."""
        jobs = [{"name": "Main unit tests (core)", "conclusion": "success", "product": "core", "downstream": False},
                *({"name": name, "conclusion": conclusion, "product": product, "downstream": False}
                  for name, product in failed.items()),
                *extra]
        return {"schema_version": 4, "validation_result": "failure", "plan": {"mode": "workspace"},
                "product_evidence": {"version": 2, "plan_errors": 0, "failed_lanes": ["Main unit tests"], "jobs": jobs}}

    def test_a_run_that_concluded_cancelled_counts_through_its_attestation(self):
        """A row that reaches its time cap is cancelled, and GitHub concludes
        the run cancelled although the run was not: its gate ran and attested
        every job. Such a run is judged by its attestation, as a red one is.
        An attempt cancelled before its gate (superseded, or cancelled by
        hand) left no attestation and keeps the gate waiting for a re-run."""
        capped = {**self.CI, "conclusion": "cancelled"}
        connect = {"Main unit tests (connect[console])": "connect"}
        result = self.gate([[capped]], attestations=((42, 1, self.scoped(connect, "cancelled")),), reader=True)
        self.accepted(result)
        self.assertEqual(result["sleeps"], 0)
        self.assertEqual(len(result["warnings"]), 1)
        # The warning of a red run, and why a cancelled run was taken: its
        # gate attested it, and the rows the attestation records as
        # cancelled.
        self.assertIn("Exact-main CI at deadbeef concluded cancelled (https://example.invalid/runs/42), "
                      "only in rows Meta does not depend on", result["warnings"][0])
        self.assertIn("Its gate ran and attested it; cancelled in the attestation, as a row at its time limit is: "
                      "Main unit tests (connect[console])", result["warnings"][0])
        self.assertNotIn("gh run rerun", result["warnings"][0])
        # The run-level word changes nothing the reader decides: a row that
        # failed, in a run that concluded cancelled, is judged the same way.
        result = self.gate([[capped]], attestations=((42, 1, self.scoped(connect)),), reader=True)
        self.accepted(result)
        self.assertIn("concluded cancelled", result["warnings"][0])
        self.assertIn("connect[console]", result["warnings"][0])
        self.assertIn("Its gate ran and attested it; the attestation records no cancelled row", result["warnings"][0])
        # A lane job listed without its rows is no row. GitHub lists it under
        # its name with the matrix expression still in it when its rows were
        # never made, and the record names the rows it stood for one by one
        # as rows that did not run. It ran nothing and reached no time limit,
        # so the warning does not name it among the rows cancelled.
        wave = ({"name": "Main unit tests (${{ matrix.name }})", "conclusion": "cancelled", "product": None,
                 "downstream": False},
                {"name": "Main unit tests (connect[host])", "conclusion": "not_run", "product": "connect",
                 "downstream": False})
        for case, conclusion, ends in (
                ("no row cancelled", "failure", "the attestation records no cancelled row"),
                ("a Connect row at its cap", "cancelled",
                 "cancelled in the attestation, as a row at its time limit is: Main unit tests (connect[console])")):
            with self.subTest(case=case):
                result = self.gate([[capped]], attestations=((42, 1, self.scoped(connect, conclusion, extra=wave)),),
                                   reader=True)
                self.accepted(result)
                self.assertEqual(len(result["warnings"]), 1)
                self.assertTrue(result["warnings"][0].endswith(f". Its gate ran and attested it; {ends}"),
                                result["warnings"][0])
        for case, failed in (("a Meta row at its cap", {"Main unit tests (meta)": "meta"}),
                             ("a Core row at its cap", {"Clippy (core)": "core"})):
            with self.subTest(case=case):
                result = self.gate([[capped]], attestations=((42, 1, self.scoped(failed, "cancelled")),), reader=True)
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                self.assertEqual(result["outputs"], {})
                self.assertEqual(len(result["warnings"]), 1)
                self.assertIn("gh run rerun 42 --repo lukacf/meerkat", result["warnings"][0])
        # No attestation: the run itself was cancelled.
        result = self.gate([[capped]], reader=True)
        self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
        self.assertEqual(result["outputs"], {})
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("gh run rerun 42 --repo lukacf/meerkat", result["warnings"][0])

    def test_a_run_that_concluded_cancelled_is_refused_wherever_a_red_one_is(self):
        """One path: the gate hands a run that concluded cancelled to the
        reader that judges a red one, so whatever refuses a red run refuses
        that run, and the verdict on the attempt is said in the same words.
        A red run that does not count stays silent; a cancelled one is also
        told how to re-run."""
        connect = {"Main unit tests (connect[console])": "connect"}
        good = ((42, 1, self.scoped(connect)),)
        # A job Meta depends on that had not concluded when the gate listed
        # the jobs, and a wave that never ran because the row it needs did
        # not succeed: GitHub lists it once, skipped, under its unexpanded
        # matrix name, which names no row, and the record holds each row the
        # plan gave the wave as one that did not run.
        pending = {"name": "Clippy (core)", "conclusion": "pending", "product": "core", "downstream": False}
        wave = ({"name": "Main unit tests (${{ matrix.name }})", "conclusion": "skipped", "product": None,
                 "downstream": False},
                {"name": "Main unit tests (core 1/2)", "conclusion": "not_run", "product": "core",
                 "downstream": False})
        bare = {key: value for key, value in self.scoped(connect).items() if key != "product_evidence"}
        for case, options, reason in (
                ("the parent's copy refuses", {"attestations": good, "parent_reader": "refusing"}, "this copy refuses"),
                ("the parent has no reader", {"attestations": good, "parent_reader": None},
                 "no product-scoped evidence reader"),
                ("the commit changes ci.yml", {"attestations": good, "changed": (".github/workflows/ci.yml",)},
                 "changes .github/workflows/ci.yml"),
                ("the commit's changes are unknown", {"attestations": good, "changed": None}, "are unknown"),
                ("the attestation says every lane succeeded",
                 {"attestations": ((42, 1, {**self.scoped(connect), "validation_result": "success"}),)},
                 "its attestation says every lane succeeded"),
                ("no product evidence", {"attestations": ((42, 1, bare),)}, "no product evidence"),
                ("a Meta row", {"attestations": ((42, 1, self.scoped({"Main unit tests (meta)": "meta"})),)},
                 "meta depends on job Main unit tests (meta)"),
                ("a Core row that had not concluded",
                 {"attestations": ((42, 1, self.scoped(connect, extra=(pending,))),)},
                 "meta depends on job Clippy (core) (pending)"),
                ("a wave skipped behind the row that did not succeed",
                 {"attestations": ((42, 1, self.scoped(connect, extra=wave)),)},
                 "meta depends on job Main unit tests (core 1/2) (not_run)"),
                ("an attestation of another attempt only", {"attestations": ((42, 2, self.scoped(connect)),)},
                 "the attempt has no exact-tree attestation"),
                ("no attestation", {}, "the attempt has no exact-tree attestation")):
            with self.subTest(case=case):
                answers = {}
                for conclusion in ("failure", "cancelled"):
                    result = self.gate([[{**self.CI, "conclusion": conclusion}]], reader=True, **options)
                    self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                    self.assertEqual(result["outputs"], {})
                    answers[conclusion] = (result["failed"], self.said(result))
                    hints = [warning for warning in result["warnings"]
                             if "gh run rerun 42 --repo lukacf/meerkat" in warning]
                    self.assertEqual(len(hints), 1 if conclusion == "cancelled" else 0)
                    self.assertEqual(len(result["warnings"]), len(hints))
                self.assertEqual(answers["cancelled"], answers["failure"])
                self.assertEqual(len(answers["failure"][1]), 1)
                self.assertIn(reason, answers["failure"][1][0])

    def test_a_red_run_counts_only_when_its_failures_are_rows_meta_does_not_depend_on(self):
        red = {**self.CI, "conclusion": "failure"}
        connect = {"Main unit tests (connect[console])": "connect"}
        result = self.gate([[red]], attestations=((42, 1, self.scoped(connect)),), reader=True)
        self.accepted(result)
        self.assertEqual(result["sleeps"], 0)
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("only in rows Meta does not depend on", result["warnings"][0])
        self.assertIn("connect[console]", result["warnings"][0])
        # Meta CI is still required.
        result = self.gate([[red]], meta_push=[[]], attestations=((42, 1, self.scoped(connect)),), reader=True)
        self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
        for case, failed, reader in (("a Meta row", {"Main unit tests (meta)": "meta"}, True),
                                     ("a Core row", {"Clippy (core)": "core"}, True),
                                     ("no reader in the checkout", connect, False)):
            with self.subTest(case=case):
                result = self.gate([[red]], attestations=((42, 1, self.scoped(failed)),), reader=reader)
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                self.assertEqual(result["outputs"], {})
        result = self.gate([[red]], reader=True)
        self.assertIn("has no green exact-main CI after 120 minutes", result["failed"], "no attestation")
        # The verdict is per attempt: a re-run whose only failure is a Connect
        # row counts once it completes.
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        result = self.gate([[red], [rerun], [{**red, "run_attempt": 2}]], reader=True,
                           attestations=((42, 1, self.scoped({"Clippy (core)": "core"})), (42, 2, self.scoped(connect))))
        self.accepted(result, attempt="2")

    def test_a_candidate_waits_longer_for_its_release_merges_ci(self):
        """A candidate starts at the release merge, beside that commit's own
        cold exact-main CI run, so its gate waits up to 240 minutes; every
        other mode starts after CI ran and waits up to 120."""
        pending = {**self.CI, "status": "in_progress", "conclusion": None}
        result = self.gate([[pending]], mode="candidate")
        self.assertIn("has no green exact-main CI after 240 minutes", result["failed"])
        self.assertGreaterEqual(result["elapsed_minutes"], 240)
        for mode in ("promote", "existing"):
            with self.subTest(mode=mode):
                result = self.gate([[pending]], mode=mode)
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                self.assertLess(result["elapsed_minutes"], 240)

    def test_the_floor_check_outlasts_its_wait_and_build(self):
        """floor_check waits up to 60 minutes for Core's crates, then binds a
        record and builds the floor (31 to 55 minutes from 0.9.13 to 0.9.20,
        81 minutes at 0.9.21, and now inside a memory limit, where a build
        that pages is slow): its runner timeout leaves room for both, so a
        late Core publication ends in the wait's own message."""
        self.assertRegex(job_block("floor_check", META_RELEASE_WORKFLOW), r"\n    timeout-minutes: 240\n")

    def test_only_the_floor_workflow_helpers_use_a_sparse_checkout(self):
        source = step_block("Checkout", "floor_check", META_RELEASE_WORKFLOW)
        self.assertIn("ref: ${{ needs.resolve_release.outputs.sha }}", source)
        self.assertNotIn("sparse-checkout", source)
        tools = step_block("Checkout immutable workflow tools", "floor_check", META_RELEASE_WORKFLOW)
        self.assertIn("ref: ${{ github.workflow_sha }}", tools)
        self.assertIn("path: .release-tools", tools)
        self.assertIn("sparse-checkout-cone-mode: false", tools)
        paths = tools.split("sparse-checkout: |", 1)[1].split("\n      - ", 1)[0]
        self.assertEqual(paths.split(), [
            "/meta/scripts/release-candidate.py",
            "/meta/scripts/verify-release-assets.py",
            "/scripts/published_crates_standalone.py",
            "/scripts/run-memory-limited",
            "/scripts/sample-build-memory",
        ])

    def test_the_floor_build_runs_inside_the_memory_limit(self):
        """The floor build once took its runner's memory and the runner with
        it. It runs through the workflow's own copy of
        scripts/run-memory-limited, which wraps the whole build command."""
        block = step_block("Build the packaged Meta crates against published Core", "floor_check",
                           META_RELEASE_WORKFLOW)
        self.assertIn('          bash .release-tools/scripts/run-memory-limited "Meta floor check"\n'
                      "          python3 scripts/published_crates_standalone.py floor --product meta --mode release ",
                      block)
        # No other step of the job builds the floor.
        builds = [line for line in job_block("floor_check", META_RELEASE_WORKFLOW).splitlines()
                  if "published_crates_standalone.py floor " in line and "--no-build" not in line]
        self.assertEqual(len(builds), 1, builds)

    def test_a_red_run_is_judged_by_the_release_commits_parent_never_by_the_commit_itself(self):
        """The release commit's first parent's copy of the reader judges a
        red run, told what the commit changed: never the checkout's own copy,
        which the commit could edit, and never a commit that changes what
        decides the evidence or whose changes are unknown."""
        red = {**self.CI, "conclusion": "failure"}
        connect = {"Main unit tests (connect[console])": "connect"}
        for case, options in (
                ("the parent's copy refuses", {"parent_reader": "refusing"}),
                ("the parent has no reader", {"parent_reader": None}),
                ("the commit changes the reader",
                 {"changed": ("crates/meerkat-core/src/lib.rs", "scripts/ci-product-evidence.mjs")}),
                ("the commit changes the planner", {"changed": ("scripts/ci-cargo-lanes.mjs",)}),
                ("the commit changes a module the planner imports", {"changed": ("scripts/ci-hook-coverage.mjs",)}),
                ("the commit changes ci.yml", {"changed": (".github/workflows/ci.yml",)}),
                ("the commit moves a Core package under Meta's root",
                 {"changed": ("D\tcrates/meerkat-moved/Cargo.toml", "A\tmeta/crates/meerkat-moved/Cargo.toml")}),
                ("the commit's changes are unknown", {"changed": None})):
            with self.subTest(case=case):
                result = self.gate([[red]], attestations=((42, 1, self.scoped(connect)),), reader=True, **options)
                self.assertIsNotNone(result["failed"], f"the gate accepted the red run: {result['outputs']}")
                self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
                self.assertEqual(result["outputs"], {})
        result = self.gate([[red]], attestations=((42, 1, self.scoped(connect)),), reader=True,
                           changed=("meta/README.md", "connect/README.md"))
        self.accepted(result)

    # A status here is an HTTP answer that the error carries (the harness
    # gives it a `response`); with "response": False it is a bare status, as
    # the pinned client makes of every failure that never got an answer.
    RETRIED = ({"status": 500}, {"status": 502}, {"status": 503}, {"status": 504},
               {"code": "ECONNRESET"}, {"code": "ETIMEDOUT"}, {"code": "EAI_AGAIN"},
               {"cause_code": "ECONNRESET"},
               {"status": 500, "response": False, "cause_code": "ETIMEDOUT"})
    NOT_RETRIED = ({"status": 400}, {"status": 401}, {"status": 403}, {"status": 404}, {"status": 422},
                   {"status": 429}, {"status": 501}, {"message": "boom"}, {"type": "TypeError", "message": "boom"},
                   {"code": "ENOTFOUND", "message": "boom"},
                   # The client's own 500 for a failure with no answer and no
                   # cause: not an HTTP answer, so not retried.
                   {"status": 500, "response": False, "message": "fetch failed"},
                   {"status": 502, "response": False},
                   {"status": 500, "response": False, "cause_code": "ENOTFOUND"},
                   # The words of a message are never the class.
                   {"message": "socket hang up"}, {"message": "read ECONNRESET"},
                   {"status": 500, "response": False, "message": "ETIMEDOUT"})
    COUNTED = "read(s) of GitHub failed and were not counted."
    CUT = "The deadline passed during the read of {}; it was not finished."

    def test_a_failed_read_of_a_retried_class_is_no_answer_and_is_read_again(self):
        """An HTTP answer of a server error and a transport failure whose
        cause has a named code say nothing about CI: one warning, and the
        next round reads again."""
        for error in self.RETRIED:
            with self.subTest(ci=error):
                result = self.gate([{"error": error}, [self.CI]])
                self.accepted(result)
                self.assertEqual((result["sleeps"], result["rounds"], len(result["warnings"])), (1, 2, 1))
                self.assertIn("Could not read the exact-main CI runs", result["warnings"][0])
                self.assertIn("failed read 1, not counted as an answer", result["warnings"][0])
        result = self.gate([[self.CI]], meta_push=[{"error": {"status": 502}}, [self.META]])
        self.accepted(result)
        self.assertEqual((result["sleeps"], len(result["warnings"])), (1, 1))
        self.assertIn("Could not read the Meta CI runs (HTTP 502", result["warnings"][0])

    def test_reads_that_fail_until_the_deadline_give_no_credit_and_the_expiry_counts_them(self):
        red = {**self.CI, "conclusion": "failure"}
        unavailable = {"error": {"status": 502}}
        for mode, minutes in (("promote", 120), ("candidate", 240)):
            with self.subTest(mode=mode):
                result = self.gate([unavailable], mode=mode)
                self.assertIn(f"has no green exact-main CI after {minutes} minutes (0 run(s) found)", result["failed"])
                self.assertIn(f"{2 * minutes} {self.COUNTED}", result["failed"])
                self.assertEqual(result["outputs"], {})
                self.assertEqual((result["elapsed_minutes"], result["sleeps"]), (minutes, 2 * minutes))
        # A failed read between two red answers changes nothing.
        result = self.gate([[red], unavailable, [red]])
        self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
        self.assertIn(f" 1 {self.COUNTED}", result["failed"])
        self.assertEqual(result["outputs"], {})
        # Green CI, and Meta CI never readable: its listing, or a jobs page.
        for case, options in (("the listing", {"meta_push": [unavailable]}),
                              ("a jobs page", {"job_pages": {"77/1": {"1": unavailable}}})):
            with self.subTest(meta=case):
                result = self.gate([[self.CI]], **options)
                self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes (0 run(s) found)",
                              result["failed"])
                self.assertIn(f"240 {self.COUNTED}", result["failed"])
                self.assertEqual((result["outputs"], result["elapsed_minutes"]), ({}, 120))

    def test_lost_fetch_cause_only_counts_for_the_same_unanswered_request(self):
        """Only an already allowed code on the underlying fetch can explain
        the client's otherwise unclassified 500."""
        for code in ("ECONNRESET", "EAI_AGAIN", "ETIMEDOUT"):
            with self.subTest(cause=code):
                result = self.gate([{"fetch_error": {"cause_code": code}}, [self.CI]])
                self.accepted(result)
                self.assertEqual((result["sleeps"], result["rounds"], len(result["warnings"])), (1, 2, 1))
                self.assertIn(code, result["warnings"][0])
        for entry in ({"fetch_error": {"cause_code": "ENOTFOUND"}},
                      {"fetch_error": {"message": "read ECONNRESET"}},
                      {"fetch_error": {"cause_code": "ETIMEDOUT"}, "unrelated": True},
                      {"fetch_error": {"status": 403, "cause_code": "ECONNRESET"}}):
            with self.subTest(entry=entry):
                result = self.run_gate([entry, [self.CI]])
                self.assertIn("fetch failed", result["error"] or "")
                self.assertEqual((result["sleeps"], result["rounds"], result["warnings"], result["outputs"]),
                                 (0, 1, [], {}))
        # A good retry does not make a later unknown failure retryable.
        result = self.run_gate([{"fetch_error": {"cause_code": "ECONNRESET"}},
                                {"error": {"status": 500, "response": False}}, [self.CI]])
        self.assertIn("request failed", result["error"] or "")
        self.assertEqual((result["sleeps"], result["rounds"], result["outputs"]), (1, 2, {}))

    def test_any_other_failed_read_fails_the_wait_at_once(self):
        """The retried classes are a closed list: any other status, a status
        with no HTTP answer behind it, and an error with no status outside
        the named codes, ends the wait in the round it happens, with no
        credit."""
        for error in self.NOT_RETRIED:
            for case, options in (("ci", {"ci": [{"error": error}, [self.CI]]}),
                                  ("meta", {"ci": [[self.CI]], "meta_push": [{"error": error}, [self.META]]}),
                                  ("jobs", {"ci": [[self.CI]], "job_pages": {"77/1": {"1": {"error": error}}}})):
                with self.subTest(error=error, read=case):
                    result = self.run_gate(**options)
                    self.assertIn(error.get("message", "request failed"), result["error"] or "")
                    self.assertEqual((result["sleeps"], result["rounds"], result["warnings"], result["outputs"]),
                                     (0, 1, [], {}))

    def test_an_answer_of_the_wrong_shape_fails_the_wait_at_once(self):
        """An answer that parses but is not a list of records is a wrong
        answer, never a failed read and never an empty list."""
        shapes = ({"total_count": 0}, {"workflow_runs": None}, {"workflow_runs": [None]},
                  {"workflow_runs": {"0": {}}}, None)
        for shape in shapes:
            for what, options in (("the ci.yml run list", {"ci": [{"answer": shape}, [self.CI]]}),
                                  ("the meta-ci.yml run list",
                                   {"ci": [[self.CI]], "meta_push": [{"answer": shape}, [self.META]]})):
                with self.subTest(shape=shape, read=what):
                    result = self.run_gate(**options)
                    self.assertIn(f"{what} is not a list of records", result["error"] or "")
                    self.assertEqual((result["sleeps"], result["warnings"], result["outputs"]), (0, [], {}))
        for shape in ({"total_count": 2}, {"total_count": 2, "jobs": None}, {"total_count": 2, "jobs": ["meta-checks"]},
                      None):
            with self.subTest(jobs=shape):
                result = self.run_gate([[self.CI]], job_pages={"77/1": {"1": {"answer": shape}}})
                self.assertIn("a page of the job list of a Meta CI run is not a list of records", result["error"] or "")
                self.assertEqual((result["sleeps"], result["warnings"], result["outputs"]), (0, [], {}))

    def test_a_read_with_no_answer_is_abandoned_at_its_bound(self):
        """A read gets 60 seconds, or what is left of the deadline when that
        is less: with no answer by then it is a failed read, and the wait
        never outlasts its deadline for it."""
        pending = {**self.CI, "status": "in_progress", "conclusion": None}
        result = self.gate([{"hang": True}, [self.CI]])
        self.accepted(result)
        self.assertEqual((result["elapsed_minutes"], result["rounds"], len(result["warnings"])), (1.5, 2, 1))
        self.assertIn("no answer within 60 s", result["warnings"][0])
        self.assertIn("failed read 1", result["warnings"][0])
        # No answer ever: a bound and a sleep a round, to the exact deadline.
        for mode, minutes in (("promote", 120), ("candidate", 240)):
            with self.subTest(mode=mode):
                result = self.gate([{"hang": True}], mode=mode)
                self.assertIn(f"has no green exact-main CI after {minutes} minutes (0 run(s) found)", result["failed"])
                self.assertIn(f"{minutes * 2 // 3} {self.COUNTED}", result["failed"])
                self.assertEqual((result["outputs"], result["elapsed_minutes"]), ({}, minutes))
        result = self.gate([[self.CI]], meta_push=[{"hang": True}])
        self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
        self.assertIn(f"80 {self.COUNTED}", result["failed"])
        self.assertEqual((result["outputs"], result["elapsed_minutes"]), ({}, 120))
        # Thirty seconds before the deadline the bound is thirty seconds.
        result = self.gate([[pending]] * 239 + [{"hang": True}])
        self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
        self.assertIn("no answer within 30 s", result["warnings"][-1])
        self.assertEqual((result["outputs"], result["elapsed_minutes"], result["rounds"]), ({}, 120, 240))

    def test_an_abandoned_read_starts_no_further_request(self):
        """The Meta listing answers 75 seconds on, after its read was
        abandoned at 60: the abandoned read goes no further (no second
        listing, no jobs page), and the next round reads afresh."""
        result = self.gate([[self.CI]], meta_push=[{"after_ms": 75 * 1000, "runs": [self.META]}, [self.META]])
        self.accepted(result)
        self.assertEqual((result["elapsed_minutes"], len(result["warnings"])), (1.5, 1))
        self.assertIn("Could not read the Meta CI runs (no answer within its bound: no answer within 60 s)",
                      result["warnings"][0])
        self.assertEqual([(call["poll"], call["event"]) for call in self.requests(result, workflow_id="meta-ci.yml")],
                         [(0, "push"), (1, "push"), (1, "workflow_dispatch")])
        self.assertEqual([(call["poll"], call["page"]) for call in self.requests(result, jobs_of="77/1")], [(1, 1)])

    def test_a_ci_answer_in_hand_only_after_the_deadline_gives_no_credit(self):
        """The clock passed the deadline while the CI answer was on its way:
        green is said, late is said, and the Meta read is not begun."""
        result = self.gate([{"stall_ms": 241 * self.MINUTE, "runs": [self.CI]}], mode="candidate")
        self.assertIn("has green exact-main CI, read only after the 240 minute deadline: "
                      "an answer that arrives late gives no credit", result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"]), ({}, []))
        self.assertEqual(self.requests(result, workflow_id="meta-ci.yml"), [])
        # The same for a red run that would count: its verdict's last
        # request answers late.
        red = {**self.CI, "conclusion": "failure"}
        connect = {"Main unit tests (connect[console])": "connect"}
        result = self.gate([[red]], attestations=((42, 1, self.scoped(connect)),), reader=True,
                           artifact_reads={"download": {"stall_ms": 121 * self.MINUTE}})
        self.assertIn("has exact-main CI that failed only in rows Meta does not depend on, "
                      "read only after the 120 minute deadline", result["failed"])
        self.assertEqual((result["outputs"], result["warnings"]), ({}, []))
        self.assertEqual(self.requests(result, workflow_id="meta-ci.yml"), [])

    def test_a_meta_answer_in_hand_only_after_the_deadline_gives_no_credit(self):
        """The last request of the Meta read (its jobs page) answers after
        the clock passed the deadline: both are green, and late."""
        result = self.gate([[self.CI]], job_pages={"77/1": {"1": {"stall_ms": 121 * self.MINUTE}}})
        self.assertIn("has green exact-main CI and green Meta CI, read only after the 120 minute deadline: "
                      "an answer that arrives late gives no credit", result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"]), ({}, []))

    def test_the_deadline_inside_the_meta_read_starts_no_further_request(self):
        """The first Meta listing answers after the clock passed the
        deadline: the second listing is not asked for, nothing is counted as
        a failed read, and the expiry says which read was cut."""
        result = self.gate([[self.CI]], meta_push=[{"stall_ms": 121 * self.MINUTE, "runs": [self.META]}])
        self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
        self.assertIn(self.CUT.format("the Meta CI runs"), result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"]), ({}, []))
        self.assertEqual([call["event"] for call in self.requests(result, workflow_id="meta-ci.yml")], ["push"])
        self.assertEqual(self.requests(result, jobs_of="77/1"), [])

    @staticmethod
    def many_jobs(count, meta_checks=None, conclusion="success"):
        """`count` jobs of run 77's first attempt, meta-checks at the index
        `meta_checks` (None: the run has no such job)."""
        jobs = [{"name": f"lane-{number}", "conclusion": "success"} for number in range(count)]
        if meta_checks is not None:
            jobs[meta_checks] = {"name": "meta-checks", "conclusion": conclusion}
        return {"77/1": jobs}

    def test_the_jobs_of_a_meta_run_are_read_page_by_page_to_the_last(self):
        """Every page is asked for by the gate itself, a hundred jobs a page,
        until a short page or the listing's total: meta-checks counts
        wherever it sits, and what never ran never counts."""
        for count, at, pages in ((250, 240, [1, 2, 3]), (250, 0, [1, 2, 3]), (200, 199, [1, 2]),
                                 (100, 99, [1]), (101, 100, [1, 2]), (2, 1, [1])):
            with self.subTest(jobs=count, meta_checks=at):
                result = self.gate([[self.CI]], jobs=self.many_jobs(count, at))
                self.accepted(result)
                self.assertEqual(result["sleeps"], 0)
                asked = self.requests(result, jobs_of="77/1")
                self.assertEqual([call["page"] for call in asked], pages)
                self.assertEqual({call["per_page"] for call in asked}, {100})
        for case, jobs in (("no meta-checks on any page", self.many_jobs(250)),
                           ("meta-checks skipped on the last page", self.many_jobs(250, 240, "skipped"))):
            with self.subTest(case=case):
                result = self.gate([[self.CI]], jobs=jobs)
                self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
                self.assertEqual(result["outputs"], {})

    def test_the_deadline_between_two_jobs_pages_stops_the_read(self):
        """Page 2 answers after the clock passed the deadline: page 3, where
        meta-checks sits, is not asked for; no credit, no failed read, and
        the expiry says which read was cut."""
        result = self.gate([[self.CI]], jobs=self.many_jobs(250, 240),
                           job_pages={"77/1": {"2": {"stall_ms": 121 * self.MINUTE}}})
        self.assertIn("no green Meta CI run that ran Meta's lanes after 120 minutes", result["failed"])
        self.assertIn(self.CUT.format("the Meta CI runs"), result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"]), ({}, []))
        self.assertEqual([call["page"] for call in self.requests(result, jobs_of="77/1")], [1, 2])

    def attested(self, failed=None):
        """Run 42's first attempt left an attestation whose only red rows are
        `failed` (default: a Connect row, which is enough for Meta), and the
        job has the parent's reader."""
        failed = failed or {"Main unit tests (connect[console])": "connect"}
        return {"attestations": ((42, 1, self.scoped(failed)),), "reader": True}

    @staticmethod
    def said(result):
        """The verdicts on attempts that the gate said (and so kept)."""
        return [info for info in result["infos"] if "enough for Meta" in info]

    def test_the_deadline_inside_the_attestation_read_is_said_and_caches_no_verdict(self):
        """The attestation's listing answers after the clock passed the
        deadline: the download is not asked for, the attempt gets no verdict
        (none is said and none is kept), and the expiry says which read was
        cut. A verdict that a completed read gave is said once and kept."""
        red = {**self.CI, "conclusion": "failure"}
        result = self.gate([[red]], **self.attested())
        self.accepted(result)
        self.assertEqual(len(self.said(result)), 1)
        self.assertIn("CI attempt 1 (https://example.invalid/runs/42) is enough for Meta", self.said(result)[0])
        self.assertEqual(len(self.requests(result, download_of=1)), 1)
        result = self.gate([[red]], artifact_reads={"list": {"stall_ms": 121 * self.MINUTE}}, **self.attested())
        self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
        self.assertIn(self.CUT.format("the attestation of CI attempt 1"), result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"], self.said(result)), ({}, [], []))
        self.assertEqual(len(self.requests(result, artifacts_of=42)), 1)
        self.assertEqual(self.requests(result, download_of=1), [])
        # A read that completed: "not enough" (a Core row is red) and "no
        # attestation" are verdicts, read once in 240 rounds.
        for case, options, reason in (
                ("a Core row", self.attested({"Clippy (core)": "core"}), "is not enough for Meta: "),
                ("no attestation", {"reader": True},
                 "is not enough for Meta: the attempt has no exact-tree attestation")):
            with self.subTest(verdict=case):
                result = self.gate([[red]], **options)
                self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
                self.assertNotIn(self.COUNTED, result["failed"])
                self.assertEqual((result["outputs"], result["warnings"], result["rounds"]), ({}, [], 240))
                self.assertEqual(len(self.said(result)), 1)
                self.assertIn(reason, self.said(result)[0])
                self.assertEqual(len(self.requests(result, artifacts_of=42)), 1)

    def test_an_attestation_not_readable_at_one_round_is_read_again_and_counts_when_it_is_valid(self):
        """A failed read of a retried class, or a read abandoned at its
        bound, is no verdict on the attempt: nothing is said or kept, one
        warning, and the next round reads the same attempt's attestation
        again. Valid then, it counts then."""
        red = {**self.CI, "conclusion": "failure"}
        unavailable = {"error": {"status": 502, "message": "bad gateway"}}
        bound = "no answer within its bound: no answer within 60 s"
        for case, reads, minutes, warned in (
                ("the listing answers 502", {"list": [unavailable, None]}, 0.5, "HTTP 502: bad gateway"),
                ("the download answers 503", {"download": [{"error": {"status": 503}}, None]}, 0.5, "HTTP 503"),
                ("the download fails in transport", {"download": [{"error": {"code": "ECONNRESET"}}, None]}, 0.5,
                 "ECONNRESET"),
                ("the listing never answers", {"list": [{"hang": True}, None]}, 1.5, bound),
                # The abandoned read's listing answers 75 seconds on: that
                # read asks for no download; the next round's read does.
                ("the listing answers after its read was abandoned", {"list": [{"after_ms": 75 * 1000}, None]}, 1.5,
                 bound),
                ("two rounds fail", {"list": [unavailable, unavailable, None]}, 1, "HTTP 502: bad gateway")):
            with self.subTest(case=case):
                result = self.gate([[red]], artifact_reads=reads, **self.attested())
                self.accepted(result)
                rounds = result["rounds"]
                self.assertEqual((result["elapsed_minutes"], rounds), (minutes, 3 if case == "two rounds fail" else 2))
                # Each failed read warned once; the last warning is the red
                # run's own, said with its credit.
                self.assertEqual(len(result["warnings"]), rounds)
                self.assertIn(f"Could not read the attestation of CI attempt 1 ({warned}", result["warnings"][0])
                self.assertIn("failed read 1, not counted as an answer", result["warnings"][0])
                self.assertIn("only in rows Meta does not depend on", result["warnings"][-1])
                self.assertEqual(len(self.said(result)), 1)
                self.assertIn("is enough for Meta", self.said(result)[0])
                self.assertEqual([call["poll"] for call in self.requests(result, artifacts_of=42)], list(range(rounds)))
                self.assertEqual([call["poll"] for call in self.requests(result, download_of=1)],
                                 list(range(rounds)) if "download" in reads else [rounds - 1])

    def test_an_attestation_never_readable_gives_no_credit_and_no_verdict(self):
        """The same attempt's attestation fails in a retried class at every
        round: it is read at every round, no verdict is ever said or kept,
        and the expiry at the deadline counts the failed reads. An error
        that is neither of a retried class nor a verdict on the attempt
        fails the wait at once: an authorization failure, a 404 of the
        listing, a status with no answer behind it, an error with no class,
        a fault of the reader's own code."""
        red = {**self.CI, "conclusion": "failure"}
        for case, reads, each_round in (
                ("the listing answers 502", {"list": {"error": {"status": 502}}}, 30),
                ("the download answers 504", {"download": {"error": {"status": 504}}}, 30),
                ("the listing never answers", {"list": {"hang": True}}, 90)):
            with self.subTest(case=case):
                result = self.gate([[red]], artifact_reads=reads, **self.attested())
                rounds = 120 * 60 // each_round
                self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
                self.assertIn(f" {rounds} {self.COUNTED}", result["failed"])
                self.assertNotIn("The deadline passed during the read", result["failed"])
                self.assertEqual((result["outputs"], result["elapsed_minutes"], result["rounds"]), ({}, 120, rounds))
                self.assertEqual((self.said(result), len(result["warnings"])), ([], rounds))
                self.assertEqual(len(self.requests(result, artifacts_of=42)), rounds)
        bare = {"status": 500, "response": False, "message": "fetch failed"}
        for case, reads, message in (
                ("the listing answers 403", {"list": {"error": {"status": 403, "message": "forbidden"}}}, "forbidden"),
                ("the listing answers 404", {"list": {"error": {"status": 404, "message": "not found"}}}, "not found"),
                ("the download answers 403", {"download": {"error": {"status": 403, "message": "forbidden"}}},
                 "forbidden"),
                ("the download fails with no class", {"download": {"error": {"message": "boom"}}}, "boom"),
                ("the listing gets the client's own 500", {"list": {"error": bare}}, "fetch failed"),
                ("the download gets the client's own 500", {"download": {"error": bare}}, "fetch failed"),
                # Gone is a verdict only as that artifact's own answer.
                ("the listing answers 410", {"list": {"error": {"status": 410, "message": "gone"}}}, "gone"),
                ("the download gets a bare 410",
                 {"download": {"error": {"status": 410, "response": False, "message": "gone"}}}, "gone"),
                ("the download carries no data, a fault in the reader", {"download": {"answer": None}}, "TypeError")):
            with self.subTest(case=case):
                result = self.run_gate([[red]], artifact_reads=reads, **self.attested())
                self.assertIn(message, result["error"] or "")
                # Never a raw error: the attempt is named, and that this is
                # no verdict on it.
                self.assertIn("the attestation of CI attempt 1 (https://example.invalid/runs/42): ", result["error"])
                self.assertIn("That is no verdict on the attempt; the wait ends.", result["error"])
                self.assertEqual((result["sleeps"], result["rounds"], result["warnings"], result["outputs"]),
                                 (0, 1, [], {}))
                self.assertEqual(self.said(result), [])

    def test_a_record_the_reader_cannot_judge_refuses_its_attempt_and_the_wait_goes_on(self):
        """The download completed, and the record in it is not one the
        reader can judge: its job list holds what is no job record, its
        product evidence is no object, or it has none. "Not enough" for
        that attempt, said once and kept; the wait goes on, and the same
        run green as attempt 2 is credited when it comes."""
        red = {**self.CI, "conclusion": "failure"}
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        good = self.scoped({"Main unit tests (connect[console])": "connect"})
        jobs = good["product_evidence"]["jobs"]

        def with_jobs(entries):
            return {**good, "product_evidence": {**good["product_evidence"], "jobs": entries}}

        shape = "the attempt's attestation is no record the reader can judge "
        no_job_record = shape + "(an entry of its job list is not a record with a name)"
        cases = (
            ("a job list holding null", with_jobs([*jobs, None]), no_job_record),
            ("a job with no name", with_jobs([*jobs, {"conclusion": "failure", "product": "connect"}]), no_job_record),
            ("a job that is a word", with_jobs([*jobs, "Clippy"]), no_job_record),
            ("product evidence that is no object", {**good, "product_evidence": "none"},
             shape + "(its product_evidence is not an object)"),
            ("a record that is a list", [good], shape + "(it is not a JSON object)"),
            # A part missing is the judge's own verdict, as before.
            ("no product evidence", {key: value for key, value in good.items() if key != "product_evidence"},
             "no product evidence of version 2"))
        for case, record, reason in cases:
            with self.subTest(case=case):
                result = self.gate([[red], [rerun], [{**self.CI, "run_attempt": 2}]],
                                   attestations=((42, 1, record),), reader=True)
                self.accepted(result, attempt="2")
                self.assertEqual((result["sleeps"], result["warnings"], len(self.said(result))), (2, [], 1))
                self.assertIn("CI attempt 1 (https://example.invalid/runs/42) is not enough for Meta: ",
                              self.said(result)[0])
                self.assertIn(reason, self.said(result)[0])
        # With no later attempt the negative is kept: read once, to the
        # ordinary expiry.
        result = self.gate([[red]], attestations=((42, 1, cases[0][1]),), reader=True)
        self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
        self.assertNotIn(self.COUNTED, result["failed"])
        self.assertEqual((result["outputs"], result["warnings"], result["rounds"]), ({}, [], 240))
        self.assertEqual((len(self.said(result)), len(self.requests(result, artifacts_of=42))), (1, 1))

    def test_a_fault_of_the_reader_while_judging_ends_the_wait_by_name(self):
        """The record has the right shape and the parent's reader throws
        while judging it: a fault of the reader, not a verdict on the
        attempt. The wait ends in that round with a message that names the
        attempt and the reader; nothing is said about the attempt, and the
        green attempt that would have followed is not waited for."""
        red = {**self.CI, "conclusion": "failure"}
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        result = self.run_gate([[red], [rerun], [{**self.CI, "run_attempt": 2}]], parent_reader="throwing",
                               **self.attested())
        self.assertIn("The evidence reader of the release commit's parent failed while judging the attestation of "
                      "CI attempt 1 (https://example.invalid/runs/42): Error: the judge broke. "
                      "That is no verdict on the attempt; the wait ends.", result["error"] or "")
        self.assertEqual((result["sleeps"], result["rounds"], result["warnings"], result["outputs"]), (0, 1, [], {}))
        self.assertEqual(self.said(result), [])

    @staticmethod
    def download(data):
        """A download that answers with these bytes."""
        return {"bytes": base64.b64encode(data).decode("ascii")}

    @staticmethod
    def archive(files):
        """The bytes of a zip archive of these files (name: text)."""
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w", zipfile.ZIP_DEFLATED) as bundle:
            for name, text in files.items():
                bundle.writestr(name, text)
        return data.getvalue()

    def test_an_attempt_without_a_usable_attestation_is_refused_for_good_and_the_wait_goes_on(self):
        """A 404 for the attempt's artifact, or a download that completed
        and whose own bytes are no valid archive of one attestation.json, is
        "not enough" for that attempt: said once and kept, for an attempt
        never changes. The verdict says what is wrong with the bytes. It is
        no failure of the wait: a later green attempt counts, and so does a
        later red attempt whose own attestation is enough."""
        red = {**self.CI, "conclusion": "failure"}
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        connect = self.scoped({"Main unit tests (connect[console])": "connect"})
        whole = self.archive({"attestation.json": json.dumps(connect)})
        invalid = "the attempt's attestation is no valid archive "
        for case, download, reason in (
                ("the artifact answers 404", {"error": {"status": 404, "message": "Not Found"}},
                 "the attempt's attestation artifact is gone (HTTP 404)"),
                ("the artifact answers 410", {"error": {"status": 410, "message": "Gone"}},
                 "the attempt's attestation artifact is gone (HTTP 410)"),
                # A complete body handed over as text, with no zip end record
                # in it: whatever was lost in decoding, it was no archive.
                ("a complete body of text that is no archive",
                 {"answer": "<html><body>Sign in to continue</body></html>"},
                 invalid + "(its complete body is text with no zip end record)"),
                ("bytes that are no archive", self.download(b"these bytes are words and no archive at all"),
                 invalid + "(it has no zip end record)"),
                ("an archive cut short", self.download(whole[:len(whole) // 2]),
                 invalid + "(it has no zip end record)"),
                ("an archive with another start", self.download(b"junk" + whole[4:]),
                 invalid + "(it does not start as a zip archive)"),
                ("an archive without the attestation", self.download(self.archive({"other.json": "{}"})),
                 invalid + "(it holds no attestation.json)"),
                ("an attestation that is not JSON", self.download(self.archive({"attestation.json": "no JSON"})),
                 invalid + "(its attestation.json is not JSON)")):
            with self.subTest(case=case, later="no other attempt"):
                result = self.gate([[red]], artifact_reads={"download": download}, **self.attested())
                self.assertIn("has no green exact-main CI after 120 minutes (1 run(s) found)", result["failed"])
                self.assertNotIn(self.COUNTED, result["failed"])
                self.assertEqual((result["outputs"], result["warnings"], result["rounds"]), ({}, [], 240))
                self.assertEqual(self.said(result),
                                 [f"CI attempt 1 (https://example.invalid/runs/42) is not enough for Meta: {reason}"])
                self.assertEqual(len(self.requests(result, artifacts_of=42)), 1)
                self.assertEqual(len(self.requests(result, download_of=1)), 1)
            with self.subTest(case=case, later="a green attempt"):
                result = self.gate([[red], [rerun], [{**self.CI, "run_attempt": 2}]],
                                   artifact_reads={"download": download}, **self.attested())
                self.accepted(result, attempt="2")
                self.assertEqual((result["sleeps"], result["warnings"], len(self.said(result))), (2, [], 1))
            with self.subTest(case=case, later="a red attempt with an attestation that is enough"):
                result = self.gate([[red], [rerun], [{**red, "run_attempt": 2}]], reader=True,
                                   attestations=((42, 1, connect), (42, 2, connect)),
                                   artifact_reads={"download": [download, None]})
                self.accepted(result, attempt="2")
                self.assertEqual(len(result["warnings"]), 1)
                self.assertIn("only in rows Meta does not depend on", result["warnings"][0])
                self.assertEqual([("is not" in line, line.split(" ")[2]) for line in self.said(result)],
                                 [(True, "1"), (False, "2")])

    def test_a_fault_of_the_reader_after_a_good_download_ends_the_wait_by_name(self):
        """The download completed, its bytes are a good archive, and the
        parent's reader then fails (here with a system's error, as when a
        write is refused): nothing in the bytes says they are wrong, so it
        is a fault of the reader and no verdict on the attempt. The wait
        ends in that round, by name; the same holds for a download that
        brought no bytes at all."""
        red = {**self.CI, "conclusion": "failure"}
        rerun = {**self.CI, "run_attempt": 2, "status": "in_progress", "conclusion": None}
        later = [[red], [rerun], [{**self.CI, "run_attempt": 2}]]
        for case, options, message in (
                ("a system's error after the download", {"parent_reader": "failing after the download"},
                 "Error: ENOSPC: no space left on device, write. "),
                ("a download with no bytes", {"artifact_reads": {"download": {"answer": None}}}, "TypeError"),
                # Text is no proof by itself: with a zip end record in it, it
                # may be an archive that lost bytes in decoding; empty, it is
                # no body.
                ("a text body that holds a zip end record",
                 {"artifact_reads": {"download": {"answer": "PK\u0003\u0004 words PK\u0005\u0006" + "\u0000" * 18}}},
                 "Error: attestation.json is not in the archive. "),
                ("an empty text body", {"artifact_reads": {"download": {"answer": ""}}},
                 "Error: not a zip archive. ")):
            with self.subTest(case=case):
                result = self.run_gate(later, **options, **self.attested())
                self.assertIn("The evidence reader of the release commit's parent failed while reading the "
                              "attestation of CI attempt 1 (https://example.invalid/runs/42): ", result["error"] or "")
                self.assertIn(message, result["error"])
                self.assertIn("That is no verdict on the attempt; the wait ends.", result["error"])
                self.assertEqual((result["sleeps"], result["rounds"], result["warnings"], result["outputs"]),
                                 (0, 1, [], {}))
                self.assertEqual((self.said(result), len(self.requests(result, download_of=1))), ([], 1))

    def test_the_last_sleep_is_cut_to_what_is_left_of_the_deadline(self):
        """Fifteen seconds before the deadline the sleep is fifteen seconds:
        the wait ends at its deadline, not a poll interval after it, and
        asks for nothing from then on, whatever would have been there."""
        pending = {**self.CI, "status": "in_progress", "conclusion": None}
        # The first answer comes 45 seconds on, so every later round begins
        # 15 seconds before a multiple of the interval: the 239th at 7185 s.
        slow_start = {"stall_ms": 45 * 1000, "runs": [pending]}
        result = self.gate([slow_start] + [[pending]] * 238 + [[self.CI]])
        self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
        self.assertEqual((result["outputs"], result["rounds"], result["elapsed_minutes"]), ({}, 239, 120))
        self.assertEqual(result["calls"][-1]["at_ms"], 120 * self.MINUTE - 15 * 1000)

    def test_the_deadlines_instant_is_not_read(self):
        """Evidence that turns green at the very instant of the deadline is
        not asked for; evidence green one round earlier counts."""
        pending = {**self.CI, "status": "in_progress", "conclusion": None}
        result = self.gate([[pending]] * 240 + [[self.CI]])
        self.assertIn("has no green exact-main CI after 120 minutes", result["failed"])
        self.assertEqual((result["outputs"], result["rounds"], result["elapsed_minutes"]), ({}, 240, 120))
        result = self.gate([[pending]] * 239 + [[self.CI]])
        self.accepted(result)
        self.assertEqual((result["rounds"], result["elapsed_minutes"]), (240, 119.5))

    def test_the_gates_job_is_cancelled_only_after_its_wait_and_a_margin(self):
        """The job's own limit is a backstop above the wait's deadline, by
        the same mode: the wait ends itself first (the rows above), and what
        the limit ends is a step that a request still holds, never the wait.
        A job ended so is no evidence: every job that needs this one takes
        only its success."""
        job = job_block("require_ci_green", META_RELEASE_WORKFLOW)
        limit = re.search(r"\n    timeout-minutes: \$\{\{ needs\.resolve_release\.outputs\.mode == 'candidate' "
                          r"&& (\d+) \|\| (\d+) \}\}\n", job)
        self.assertIsNotNone(limit, "require_ci_green has no limit of its own by mode")
        self.assertIn("          RELEASE_MODE: ${{ needs.resolve_release.outputs.mode }}\n", job)
        body = github_script_body("Wait for green exact-main CI and Meta CI at this commit", "require_ci_green",
                                  META_RELEASE_WORKFLOW)
        deadline = re.search(r'const timeoutMinutes = process\.env\.RELEASE_MODE === "candidate" \? (\d+) : (\d+);',
                             body)
        self.assertEqual([int(minutes) for minutes in deadline.groups()], [240, 120])
        self.assertEqual([int(minutes) for minutes in limit.groups()], [240 + 15, 120 + 15])
        text = META_RELEASE_WORKFLOW.read_text()
        dependants = [name for name in re.findall(r"^  ([a-z_]+):$", text, re.M)
                      if re.search(r"\n    needs: \[[^\]]*\brequire_ci_green\b",
                                   job_block(name, META_RELEASE_WORKFLOW))]
        self.assertEqual(dependants, ["release_validate", "floor_check", "collect_candidate"])
        for name in dependants:
            with self.subTest(job=name):
                self.assertIn("\n      needs.require_ci_green.result == 'success' &&\n",
                              job_block(name, META_RELEASE_WORKFLOW))

    def test_the_parent_reader_step_writes_the_first_parents_reader_and_the_commits_changes(self):
        """The step before the gate, run verbatim in a scratch history: it
        writes the release commit's FIRST PARENT's copy of the reader (never
        the commit's own, which it could edit, nor a merge's second
        parent's) and lists every path the commit changes against that
        parent, a renamed path under both its names, the inputs that decide
        the evidence included; for a commit whose parent has no reader it
        writes no judge, so only a green run counts."""
        with fixture_directory() as tmp:
            checkout = tmp / "checkout"
            checkout.mkdir()
            commits = parent_reader_history(checkout)
            reader = "scripts/ci-product-evidence.mjs"
            for name, judge, changed in (
                    ("linear", "first parent's", {reader, "scripts/ci-cargo-lanes.mjs", "crates/core/src/lib.rs"}),
                    ("merge", "first parent's", {reader, "scripts/ci-cargo-lanes.mjs"}),
                    ("rename", "first parent's", {"ci/products.json", "ci/products-moved.json"}),
                    ("no-reader", None, None)):
                with self.subTest(commit=name):
                    result, written, listed = run_parent_reader_step(checkout, commits[name], tmp / f"runner-{name}")
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(written, PARENT_READER_COPIES[judge] if judge else None,
                                     f"the judge of {name} is not the {judge or 'missing'} copy")
                    if changed is not None:
                        self.assertLessEqual(changed, set(listed or []), f"the changes of {name}: {listed}")


READINGS_START = "Start the build memory readings"
READINGS_REPORT = "Report the build memory readings"
# A stand-in for either sampler. `run` prints a reading at once and then one
# every tenth of a second until it is killed, as the samplers do every minute.
SAMPLER_STAND_IN = """#!/usr/bin/env bash
name="$(basename "$0")"
case "$1" in
  run)
    while true; do
      echo "memory reading by ${name} for $2 every $4 s"
      sleep 0.1
    done
    ;;
  once) echo "last reading by ${name} for $2" ;;
  summary) echo "### $2: summary by ${name}" ;;
esac
"""
# The same stand-in, ignoring the four signals that ask a process to end and
# that it may ignore.
SAMPLER_THAT_IGNORES_STOPS = SAMPLER_STAND_IN.replace("\n", "\ntrap '' TERM INT HUP QUIT\n", 1)


def process_runs(pid):
    """Whether a process is running: one that was killed and not yet
    collected by its parent still has a number, and is not running."""
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, IndexError):
        return False


def command_of(pid):
    try:
        return Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode().strip()
    except OSError:
        return ""


def end_leg_processes(root):
    """End whatever a leg's steps left running: every process whose working
    directory is the leg's own. The directory's name is made for one row, so
    no other process stands there, and none is ended by a number that an
    earlier process once had."""
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            directory = os.readlink(entry / "cwd")
        except OSError:
            continue
        if directory.removesuffix(" (deleted)") == str(root):
            try:
                os.kill(int(entry.name), signal.SIGKILL)
            except ProcessLookupError:
                pass


@contextmanager
def readings_leg(samplers=("sample-build-memory", "sample-build-memory-macos"), stand_in=SAMPLER_STAND_IN):
    """A build leg's directory: the checkout's samplers as stand-ins, the
    runner's temp directory and its step summary. Whatever a step left
    running there is ended with the fixture."""
    with fixture_directory() as root:
        (root / "scripts").mkdir()
        (root / "temp").mkdir()
        (root / "summary.md").write_text("")
        for name in samplers:
            (root / "scripts" / name).write_text(stand_in)
        try:
            yield root
        finally:
            end_leg_processes(root)


def run_readings_step(step, root, runner_os, target="x86_64-unknown-linux-gnu"):
    """Run one of the two readings steps of a build leg, verbatim. The
    step's streams are pipes that close with it, so a step that left
    something holding them does not return: the row then ends what the step
    started and fails."""
    script = step_script(step, "build_binaries", META_RELEASE_WORKFLOW)
    process = subprocess.Popen(
        ["bash", "-c", script], cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        env={**os.environ, "RUNNER_OS": runner_os, "RUNNER_TEMP": str(root / "temp"),
             "GITHUB_STEP_SUMMARY": str(root / "summary.md"), "TARGET": target},
    )
    try:
        stdout, stderr = process.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        end_leg_processes(root)
        process.communicate()
        raise AssertionError(f"the step `{step}` did not return: something it started holds its streams") from None
    return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)


def started_sampler(root):
    return int((root / "temp" / "gateway-memory.pid").read_text())


def wait_until(condition, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(0.05)
    return condition()


class MetaBuildMemoryReadingsTests(unittest.TestCase):
    """The gateway build legs read the build's memory beside the build step:
    one step starts a sampler and returns, the build step is as it was, and
    the step after it stops the sampler and prints what it read. Neither can
    fail a leg, and the Windows leg is not read."""

    LEGS = (("Linux", "sample-build-memory", "x86_64-unknown-linux-gnu"),
            ("macOS", "sample-build-memory-macos", "aarch64-apple-darwin"))

    def test_the_readings_stand_around_the_build_step_and_cannot_fail_a_leg(self):
        block = job_block("build_binaries", META_RELEASE_WORKFLOW)
        # Nothing stands between the build and either step: a step between
        # the build and the report could fail, and the readings of a failed
        # build would then follow that failure or never be printed.
        names = re.findall(r"^      - name: (.+)$", block, re.M)
        at = names.index("Build gateway binaries")
        self.assertEqual(names[at - 1:at + 2], [READINGS_START, "Build gateway binaries", READINGS_REPORT])
        build = step_block("Build gateway binaries", "build_binaries", META_RELEASE_WORKFLOW)
        # Neither step can fail the leg, and neither can hold it past its
        # own limit: a step that the runner ends at its limit has failed.
        for step, condition, minutes in ((READINGS_START, "runner.os != 'Windows'", "2"),
                                         (READINGS_REPORT, "always() && runner.os != 'Windows'", "5")):
            with self.subTest(step=step):
                text = step_block(step, "build_binaries", META_RELEASE_WORKFLOW)
                self.assertEqual(scalar(text, "if", "        "), condition)
                self.assertEqual(scalar(text, "continue-on-error", "        "), "true")
                self.assertEqual(scalar(text, "timeout-minutes", "        "), minutes)
                self.assertEqual(scalar(text, "TARGET", "          "), "${{ matrix.target }}")
                # GitHub substitutes nothing into either script.
                self.assertNotIn("${{", step_script(step, "build_binaries", META_RELEASE_WORKFLOW))
        # The build step neither knows of the readings nor may fail softly.
        for text in ("sample-build-memory", "gateway-memory", "continue-on-error"):
            self.assertNotIn(text, build)
        # No other step of the workflow touches the readings.
        workflow = META_RELEASE_WORKFLOW.read_text()
        both = (step_block(READINGS_START, "build_binaries", META_RELEASE_WORKFLOW)
                + step_block(READINGS_REPORT, "build_binaries", META_RELEASE_WORKFLOW))
        self.assertEqual(workflow.count("gateway-memory"), both.count("gateway-memory"))

    def test_the_start_step_leaves_the_legs_own_sampler_running_and_returns(self):
        for runner_os, sampler, target in self.LEGS:
            with self.subTest(runner_os=runner_os), readings_leg() as root:
                result = run_readings_step(READINGS_START, root, runner_os, target)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"scripts/{sampler} reads the memory every 60 seconds", result.stdout)
                pid = started_sampler(root)
                # The number is the sampler's own once the shell that was
                # given it has become nohup and then the sampler.
                command = f"bash scripts/{sampler} run Gateway build {target} {root}/temp/gateway-memory.samples 60"
                wait_until(lambda: command_of(pid) == command)
                self.assertEqual(command_of(pid), command)
                self.assertTrue(process_runs(pid))
                reading = f"memory reading by {sampler} for Gateway build {target} every 60 s\n"
                log = root / "temp" / "gateway-memory.log"
                self.assertTrue(wait_until(lambda: log.exists() and log.read_text().count(reading) >= 2))

    def test_the_report_step_stops_the_sampler_and_prints_and_summarises_its_readings(self):
        for runner_os, sampler, target in self.LEGS:
            with self.subTest(runner_os=runner_os), readings_leg() as root:
                run_readings_step(READINGS_START, root, runner_os, target)
                pid = started_sampler(root)
                log = root / "temp" / "gateway-memory.log"
                self.assertTrue(wait_until(lambda: log.exists() and "memory reading by" in log.read_text()))
                result = run_readings_step(READINGS_REPORT, root, runner_os, target)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(wait_until(lambda: not process_runs(pid)), "the sampler still runs")
                lines = result.stdout.splitlines()
                self.assertEqual(lines[0], f"memory reading by {sampler} for Gateway build {target} every 60 s")
                # The reading for the moment the build ended comes last.
                self.assertEqual(lines[-1], f"last reading by {sampler} for Gateway build {target}")
                self.assertEqual((root / "summary.md").read_text(),
                                 f"### Gateway build {target}: summary by {sampler}\n")
                # Nothing was read after the sampler was stopped.
                self.assertEqual(log.read_text(), result.stdout)

    def test_the_report_step_stops_a_sampler_that_ignores_what_it_may(self):
        """The stop is one a process cannot refuse. A sampler that went on
        after a signal it may ignore would read on beside the leg's later
        steps and be left running when the leg has ended."""
        with readings_leg(stand_in=SAMPLER_THAT_IGNORES_STOPS) as root:
            run_readings_step(READINGS_START, root, "Linux")
            pid = started_sampler(root)
            log = root / "temp" / "gateway-memory.log"

            def readings():
                return log.read_text().count("memory reading by") if log.exists() else 0

            self.assertTrue(wait_until(lambda: readings() >= 1))
            # The stand-in does ignore them: asked to end by each, it reads on.
            for ignored in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP, signal.SIGQUIT):
                os.kill(pid, ignored)
                taken = readings()
                self.assertTrue(wait_until(lambda: readings() >= taken + 2), f"no reading after {ignored.name}")
                self.assertTrue(process_runs(pid), f"the stand-in ended at {ignored.name}")
            result = run_readings_step(READINGS_REPORT, root, "Linux")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(wait_until(lambda: not process_runs(pid)), "the sampler still runs")

    def test_the_report_step_stops_nothing_but_the_sampler(self):
        """The sampler's number is an hour old when the build ends: the
        process that holds it then may be any other. It is ended only when
        its command line is the one the start step ran: not a process that
        names the sampler among its arguments, and not a sampler started
        for another target."""
        with readings_leg() as root:
            samples = root / "temp" / "gateway-memory.samples"
            others = {
                "another process": ["sleep", "30"],
                # (Two commands, so that bash stays and does not become sleep.)
                "a process that names the sampler": ["bash", "-c", "sleep 30; true", "scripts/sample-build-memory",
                                                     "run"],
                "another target's sampler": ["bash", "scripts/sample-build-memory", "run",
                                             "Gateway build aarch64-unknown-linux-gnu", str(samples), "60"],
            }
            for label, command in others.items():
                with self.subTest(holder=label):
                    other = subprocess.Popen(command, cwd=root, stdout=subprocess.DEVNULL)
                    try:
                        self.assertTrue(wait_until(lambda: command_of(other.pid) == " ".join(command)))
                        (root / "temp" / "gateway-memory.pid").write_text(f"{other.pid}\n")
                        result = run_readings_step(READINGS_REPORT, root, "Linux")
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertIsNone(other.poll(), f"the report step ended {label}")
                    finally:
                        other.kill()
                        other.wait(timeout=10)

    def test_the_report_step_fails_nothing_when_no_sampler_was_started(self):
        for pid_text in (None, "", "not a number\n", "1 2\n"):
            with self.subTest(pid=pid_text), readings_leg() as root:
                if pid_text is not None:
                    (root / "temp" / "gateway-memory.pid").write_text(pid_text)
                result = run_readings_step(READINGS_REPORT, root, "Linux")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, "last reading by sample-build-memory for Gateway build "
                                                "x86_64-unknown-linux-gnu\n")

    def test_a_checkout_without_the_sampler_reads_nothing_and_fails_nothing(self):
        """A leg builds the release commit's checkout: a commit from before
        the macOS sampler has no such script."""
        with readings_leg(samplers=("sample-build-memory",)) as root:
            started = run_readings_step(READINGS_START, root, "macOS", "aarch64-apple-darwin")
            self.assertEqual(started.returncode, 0, started.stderr)
            self.assertTrue(wait_until(lambda: not process_runs(started_sampler(root))))
            reported = run_readings_step(READINGS_REPORT, root, "macOS", "aarch64-apple-darwin")
            self.assertEqual(reported.returncode, 0, reported.stderr)
            self.assertIn("scripts/sample-build-memory-macos", reported.stdout)
            self.assertEqual((root / "summary.md").read_text(), "")


def run_floor_wait(crates, index, *, version="0.8.31", appear_after=None, needs=None):
    """Run floor_check's wait step, verbatim, with stub curl, date and sleep,
    a stand-in for the workflow's copy of the floor script and the real jq.
    `index` maps a crate name to the versions its sparse index file lists
    (absent: the file does not exist); `appear_after` maps a crate to the
    fake second from which `version` joins them; `needs` is what the
    dependency tree names (None: it cannot be read). Returns the process
    result, the index paths read, and the sleeps."""
    script = step_script("Wait until the Core crates Meta depends on are on crates.io at the declared version",
                         "floor_check", META_RELEASE_WORKFLOW)
    with fixture_directory() as root:
        bin_dir, scripts, tools = root / "bin", root / "scripts", root / ".release-tools" / "scripts"
        bin_dir.mkdir()
        scripts.mkdir()
        tools.mkdir(parents=True)
        state = root / "state.json"
        state.write_text(json.dumps({"now": 1000, "reads": [], "sleeps": []}))
        listing = scripts / "release-rust-crates.sh"
        listing.write_text("#!/usr/bin/env bash\n" + "".join(f"echo {name}\n" for name in crates))
        listing.chmod(0o755)
        (tools / "published_crates_standalone.py").write_text(
            "import json, os, sys\n"
            "assert sys.argv[1:] == ['floor-needs', '--product', 'meta', '--root', os.getcwd()], sys.argv\n"
            "needs = json.loads(os.environ['FLOOR_NEEDS'])\n"
            "if needs is None:\n"
            "    print('published_crates_standalone: `tree --locked` fails: no lock', file=sys.stderr)\n"
            "    sys.exit(2)\n"
            "print('\\n'.join(needs))\n"
        )
        stub = (
            f"#!{sys.executable}\n"
            "import json, os, sys\n"
            "state_path = os.environ['FLOOR_STATE']\n"
            "state = json.load(open(state_path))\n"
            "tool, args = os.path.basename(sys.argv[0]), sys.argv[1:]\n"
            "def save():\n"
            "    json.dump(state, open(state_path, 'w'))\n"
            "if tool == 'date':\n"
            "    assert args == ['+%s'], args\n"
            "    print(state['now'])\n"
            "elif tool == 'sleep':\n"
            "    state['now'] += int(args[0]); state['sleeps'].append(int(args[0])); save()\n"
            "else:\n"
            "    url = args[-1]\n"
            "    prefix = 'https://index.crates.io/'\n"
            "    assert url.startswith(prefix), url\n"
            "    path = url[len(prefix):]\n"
            "    state['reads'].append(path); save()\n"
            "    name = path.rsplit('/', 1)[1]\n"
            "    index = json.loads(os.environ['FLOOR_INDEX'])\n"
            "    after = json.loads(os.environ['FLOOR_AFTER'])\n"
            "    versions = list(index.get(name, []))\n"
            "    if name in after and state['now'] >= after[name]:\n"
            "        versions.append(os.environ['CORE_VERSION'])\n"
            "    if name not in index and not versions:\n"
            "        print('curl: (22) The requested URL returned error: 404', file=sys.stderr)\n"
            "        sys.exit(22)\n"
            "    for version in versions:\n"
            "        print(json.dumps({'name': name, 'vers': version, 'yanked': False}))\n"
        )
        for tool in ("curl", "date", "sleep"):
            (bin_dir / tool).write_text(stub)
            (bin_dir / tool).chmod(0o755)
        result = subprocess.run(
            ["bash", "-c", script], cwd=root, capture_output=True, text=True,
            env={**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}", "FLOOR_STATE": str(state),
                 "FLOOR_INDEX": json.dumps(index), "FLOOR_AFTER": json.dumps(appear_after or {}),
                 "FLOOR_NEEDS": json.dumps(needs), "CORE_VERSION": version},
        )
        recorded = json.loads(state.read_text())
        return result, recorded["reads"], recorded["sleeps"]


class MetaFloorWaitTests(unittest.TestCase):
    """floor_check waits, before it resolves against crates.io, for the Core
    crates Meta's own crates depend on, at the declared version: the crates
    the dependency tree of the checkout names, in the order of
    scripts/release-rust-crates.sh. Core publishes by dependency level,
    meerkat-core early and its servers and CLI last. A tree that cannot be
    read, or names no listed crate, waits for every listed crate."""

    CRATES = ["meerkat-sqlite", "meerkat-core", "meerkat-mob", "rkat"]
    # What the tree names, sorted as the floor script prints it: not rkat.
    NEEDS = ["meerkat-core", "meerkat-mob", "meerkat-sqlite"]

    def published(self, *, but=()):
        return {name: (["0.8.30"] if name in but else ["0.8.30", "0.8.31"]) for name in self.CRATES}

    def test_only_the_crates_meta_depends_on_are_awaited(self):
        """rkat, the last crate Core publishes, is not yet in the index."""
        result, reads, sleeps = run_floor_wait(self.CRATES, self.published(but={"rkat"}), needs=self.NEEDS)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(reads, ["me/er/meerkat-sqlite", "me/er/meerkat-core", "me/er/meerkat-mob"])
        self.assertEqual(sleeps, [])
        self.assertIn("Meta's crates depend on 3 of the 4 crates Core publishes: "
                      "meerkat-sqlite meerkat-core meerkat-mob", result.stdout)
        self.assertIn("every awaited Core crate (3 of 4) is on crates.io at 0.8.31", result.stdout)
        self.assertNotIn("::warning", result.stdout)

    def test_a_crate_meta_depends_on_is_awaited_until_it_is_published(self):
        result, reads, sleeps = run_floor_wait(self.CRATES, self.published(but={"meerkat-mob", "rkat"}),
                                               appear_after={"meerkat-mob": 1060}, needs=self.NEEDS)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sleeps, [30, 30])
        self.assertEqual(reads[3:], ["me/er/meerkat-mob", "me/er/meerkat-mob"])
        self.assertIn("waiting for 1 of the 3 awaited Core crates at 0.8.31 in the crates.io index: meerkat-mob",
                      result.stdout)

    def test_the_last_crate_after_progress_can_start_the_build_between_polls(self):
        result, reads, sleeps = run_floor_wait(
            self.CRATES, self.published(but={"meerkat-core", "meerkat-mob"}),
            appear_after={"meerkat-core": 1030, "meerkat-mob": 1031}, needs=self.NEEDS,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sleeps, [30, 10])
        self.assertEqual(reads[3:], ["me/er/meerkat-core", "me/er/meerkat-mob", "me/er/meerkat-mob"])

    def test_a_stuck_final_crate_returns_to_normal_polling_and_times_out(self):
        result, reads, sleeps = run_floor_wait(
            self.CRATES, self.published(but={"meerkat-core", "meerkat-mob"}),
            appear_after={"meerkat-core": 1030}, needs=self.NEEDS,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(sleeps, [30] + [10] * 18 + [30] * 113)
        self.assertEqual(sum(sleeps), 3600)
        self.assertEqual(set(reads[5:]), {"me/er/meerkat-mob"})
        self.assertIn("after 60 minutes (meerkat-mob)", result.stderr)

    def test_a_crate_meta_depends_on_that_never_appears_fails_the_wait(self):
        """The count is of the crates the wait reads (3), not of the crates
        Core publishes (4)."""
        result, _, sleeps = run_floor_wait(self.CRATES, self.published(but={"meerkat-mob"}), needs=self.NEEDS)
        self.assertEqual(result.returncode, 1)
        self.assertEqual((len(sleeps), sum(sleeps)), (120, 3600))
        self.assertIn("1 of the 3 awaited Core crates are not on crates.io at 0.8.31 after 60 minutes (meerkat-mob)",
                      result.stderr)

    def test_a_named_crate_core_does_not_publish_is_not_awaited(self):
        """The tree may name an in-repo crate outside Core's publish list (a
        development dependency by path alone): it is in no index."""
        result, reads, _ = run_floor_wait(self.CRATES, self.published(), needs=["meerkat-core", "meerkat-test-rows"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(reads, ["me/er/meerkat-core"])
        self.assertIn("every awaited Core crate (1 of 4) is on crates.io at 0.8.31", result.stdout)

    def test_a_tree_that_cannot_be_read_waits_for_every_crate(self):
        for needs in (None, [], ["meerkat-test-rows"]):
            with self.subTest(needs=needs):
                result, reads, sleeps = run_floor_wait(self.CRATES, self.published(), needs=needs)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("::warning title=Floor wait::the Core crates Meta depends on could not be read",
                              result.stdout)
                self.assertEqual(reads,
                                 ["me/er/meerkat-sqlite", "me/er/meerkat-core", "me/er/meerkat-mob", "rk/at/rkat"])
                self.assertEqual(sleeps, [])
                self.assertIn("every awaited Core crate (4 of 4) is on crates.io at 0.8.31", result.stdout)

    def test_every_crate_at_the_version_ends_the_wait_at_once(self):
        result, reads, sleeps = run_floor_wait(self.CRATES, self.published())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("every awaited Core crate (4 of 4) is on crates.io at 0.8.31", result.stdout)
        self.assertEqual(reads, ["me/er/meerkat-sqlite", "me/er/meerkat-core", "me/er/meerkat-mob", "rk/at/rkat"])
        self.assertEqual(sleeps, [])

    def test_a_crate_published_later_is_awaited_and_only_missing_ones_are_read_again(self):
        result, reads, sleeps = run_floor_wait(self.CRATES, self.published(but={"rkat"}),
                                               appear_after={"rkat": 1060})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sleeps, [30, 30])
        self.assertEqual(reads[4:], ["rk/at/rkat", "rk/at/rkat"])
        self.assertIn("waiting for 1 of the 4 awaited Core crates at 0.8.31 in the crates.io index: rkat",
                      result.stdout)

    def test_meerkat_core_alone_is_not_enough(self):
        """The old wait looked only for meerkat-core, the fifth crate Core publishes."""
        result, _, sleeps = run_floor_wait(self.CRATES, {"meerkat-core": ["0.8.31"]})
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(sleeps), 120)
        self.assertIn("3 of the 4 awaited Core crates are not on crates.io at 0.8.31 after 60 minutes "
                      "(meerkat-sqlite meerkat-mob rkat)", result.stderr)

    def test_the_wait_is_bounded(self):
        result, _, sleeps = run_floor_wait(self.CRATES, self.published(but={"meerkat-mob"}))
        self.assertEqual(result.returncode, 1)
        self.assertEqual((len(sleeps), sum(sleeps)), (120, 3600))
        self.assertIn("1 of the 4 awaited Core crates are not on crates.io at 0.8.31 after 60 minutes (meerkat-mob)",
                      result.stderr)

    def test_an_empty_crate_list_fails(self):
        result, reads, _ = run_floor_wait([], {})
        self.assertEqual(result.returncode, 1)
        self.assertIn("scripts/release-rust-crates.sh lists no crate", result.stderr)
        self.assertEqual(reads, [])

    def test_short_names_follow_the_sparse_index_layout(self):
        names = ["a", "ab", "abc", "Abcd"]
        result, reads, _ = run_floor_wait(names, {name.lower(): ["0.8.31"] for name in names})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(reads, ["1/a", "2/ab", "3/a/abc", "ab/cd/abcd"])


def run_floor_compare(status, verdict):
    """Run floor_check's comparison step, verbatim, with a stand-in for the
    workflow's copy of the floor script that prints `verdict` and exits with
    `status`. Returns the process result and the step summary's text."""
    script = step_script("Compare the wait's crates with the crates the floor check resolved", "floor_check",
                         META_RELEASE_WORKFLOW)
    with fixture_directory() as root:
        tools, temp = root / ".release-tools" / "scripts", root / "temp"
        tools.mkdir(parents=True)
        temp.mkdir()
        summary = root / "summary.md"
        summary.write_text("")
        (tools / "published_crates_standalone.py").write_text(
            "import os, sys\n"
            "report = os.path.join(os.environ['RUNNER_TEMP'], 'meta-floor', 'floor.json')\n"
            "assert sys.argv[1:] == ['floor-needs', '--product', 'meta', '--root', os.getcwd(),\n"
            "                        '--covers-report', report], sys.argv\n"
            "print(os.environ['FLOOR_VERDICT'], file=sys.stderr if os.environ['FLOOR_STATUS'] == '2' else sys.stdout)\n"
            "sys.exit(int(os.environ['FLOOR_STATUS']))\n"
        )
        result = subprocess.run(
            ["bash", "-c", script], cwd=root, capture_output=True, text=True,
            env={**os.environ, "RUNNER_TEMP": str(temp), "GITHUB_STEP_SUMMARY": str(summary),
                 "FLOOR_STATUS": str(status), "FLOOR_VERDICT": verdict},
        )
        return result, summary.read_text()


class MetaFloorCompareTests(unittest.TestCase):
    """After the floor build, floor_check compares the crates the wait read
    from the dependency tree with the crates the build's resolution lists.
    A tree that names them all is the script's own lines and nothing else,
    also when it names more. A crate the resolution lists and the tree does
    not name, or a tree that cannot be read, is a warning and a step
    summary, never a failure: the build has resolved and compiled by then."""

    def test_the_same_crates_are_one_line(self):
        verdict = "meta: the dependency tree names the 38 crates the floor resolution lists"
        result, summary = run_floor_compare(0, verdict)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, verdict + "\n")
        self.assertEqual(summary, "")

    def test_a_tree_that_names_more_is_printed_and_warns_nothing(self):
        verdict = ("meta: the dependency tree names the 38 crates the floor resolution lists, and 1 it does not list\n"
                   "  only the dependency tree names: meerkat-live")
        result, summary = run_floor_compare(0, verdict)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, verdict + "\n")
        self.assertNotIn("::warning", result.stdout)
        self.assertEqual(summary, "")

    def test_a_crate_the_tree_does_not_name_warns_and_fails_nothing(self):
        verdict = ("meta: the floor resolution lists crates the dependency tree does not name\n"
                   "  only the floor resolution lists: meerkat-atif")
        result, summary = run_floor_compare(1, verdict)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("only the floor resolution lists: meerkat-atif", result.stdout)
        self.assertIn("::warning title=Floor wait::", result.stdout)
        self.assertIn("only the floor resolution lists: meerkat-atif", summary)

    def test_a_tree_that_cannot_be_read_warns_and_fails_nothing(self):
        verdict = "published_crates_standalone: `tree --locked` fails: no lock"
        result, summary = run_floor_compare(2, verdict)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("::warning title=Floor wait::", result.stdout)
        self.assertIn(verdict, summary)

    def test_the_step_runs_where_the_build_ran_and_holds_no_secret(self):
        block = step_block("Compare the wait's crates with the crates the floor check resolved", "floor_check",
                           META_RELEASE_WORKFLOW)
        build = step_block("Build the packaged Meta crates against published Core", "floor_check",
                           META_RELEASE_WORKFLOW)
        condition = "(needs.resolve_release.outputs.mode == 'candidate' &&"
        self.assertIn(condition, block)
        self.assertIn(condition, build)
        self.assertNotIn("exit 1", block)
        self.assertNotIn("secrets.", block)
        self.assertNotIn("GH_TOKEN", block)


# The packer of one release binary: the archive depends on the binary's bytes,
# the member name and the release commit's time, and on nothing of the file,
# the clock or the account that packs it.
ARCHIVE_PACKER = ROOT / "scripts/package-release-archive.py"
# A commit time on an even second: a zip entry keeps two-second steps.
COMMIT_TIME = 1765180800


def pack_archive(source, member, output, *, epoch=COMMIT_TIME):
    """Run the packer as the Package step does: the time comes from
    SOURCE_DATE_EPOCH (None leaves it out)."""
    environment = {key: value for key, value in os.environ.items() if key != "SOURCE_DATE_EPOCH"}
    if epoch is not None:
        environment["SOURCE_DATE_EPOCH"] = str(epoch)
    return subprocess.run([sys.executable, str(ARCHIVE_PACKER), "--source", str(source), "--member", member,
                           "--output", str(output)], env=environment, capture_output=True, text=True, check=False)


def binary_bytes(size=300_000):
    """Bytes that do not compress to nothing and are the same every time."""
    block, out = b"release binary", bytearray()
    while len(out) < size:
        block = hashlib.sha256(block).digest()
        out += block
    return bytes(out[:size])


class ReproducibleArchiveTests(unittest.TestCase):
    """A rebuilt candidate whose binaries are the same bytes gets the same
    archives. `tar -czf` and `7z a` wrote the binary's own modification time
    into each archive (bsdtar the packing time into the gzip header as well,
    7z an access and a creation time), so two attempts of one candidate
    differed in every archive although their binaries were identical."""

    WINDOWS = "x86_64-pc-windows-msvc"
    LINUX = "x86_64-unknown-linux-gnu"

    def two_copies(self, tmp, name):
        """The same bytes twice, as two builds leave them: other directories,
        other times, other permissions."""
        copies = []
        for index, (mode, when) in enumerate(((0o755, 1700000000), (0o700, 1800000001))):
            path = tmp / f"build-{index}" / name
            path.parent.mkdir()
            path.write_bytes(binary_bytes())
            path.chmod(mode)
            os.utime(path, (when + 7, when))
            copies.append(path)
        return copies

    def test_the_same_binary_packs_to_the_same_archive_whatever_its_file_says(self):
        for target, name, archive in ((self.LINUX, "meta_repair", "meta-repair.tar.gz"),
                                      (self.WINDOWS, "meta_repair.exe", "meta-repair.zip")):
            with self.subTest(target=target), fixture_directory() as tmp:
                member = release_candidate.binary_member_name("meta_repair", target)
                packed = []
                for index, source in enumerate(self.two_copies(tmp, name)):
                    output = tmp / f"out-{index}" / archive
                    output.parent.mkdir()
                    result = pack_archive(source, member, output)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    packed.append(output.read_bytes())
                self.assertEqual(hashlib.sha256(packed[0]).hexdigest(), hashlib.sha256(packed[1]).hexdigest())
                # The one time in it is the release commit's: another commit
                # time is another archive.
                later = tmp / "later" / archive
                later.parent.mkdir()
                self.assertEqual(pack_archive(tmp / "build-0" / name, member, later, epoch=COMMIT_TIME + 2).returncode, 0)
                self.assertNotEqual(later.read_bytes(), packed[0])

    def test_a_tar_archive_holds_the_commit_time_and_nothing_of_the_host(self):
        with fixture_directory() as tmp:
            source = self.two_copies(tmp, "meta_repair")[1]
            output = tmp / "meta-repair.tar.gz"
            self.assertEqual(pack_archive(source, "meta_repair", output).returncode, 0)
            raw = output.read_bytes()
            # gzip: no flags (no file name), no time.
            self.assertEqual((raw[:4], raw[4:8]), (b"\x1f\x8b\x08\x00", b"\x00\x00\x00\x00"))
            with tarfile.open(output, "r:gz") as archive:
                members = archive.getmembers()
                self.assertEqual(len(members), 1)
                member = members[0]
                self.assertEqual((member.name, member.isfile(), member.mode, member.mtime),
                                 ("meta_repair", True, 0o755, COMMIT_TIME))
                self.assertEqual((member.uid, member.gid, member.uname, member.gname), (0, 0, "", ""))
                self.assertEqual(archive.extractfile(member).read(), binary_bytes())

    def test_a_zip_archive_holds_the_commit_time_and_nothing_of_the_host(self):
        with fixture_directory() as tmp:
            source = self.two_copies(tmp, "meta_repair.exe")[1]
            member = release_candidate.binary_member_name("meta_repair", self.WINDOWS)
            output = tmp / "meta-repair.zip"
            self.assertEqual(pack_archive(source, member, output).returncode, 0)
            with zipfile.ZipFile(output) as archive:
                entries = archive.infolist()
                self.assertEqual(len(entries), 1)
                entry = entries[0]
                self.assertEqual((entry.filename, entry.date_time), (member, time.gmtime(COMMIT_TIME)[:6]))
                # No extra field (7z wrote NTFS times there), no data
                # descriptor, no host attributes.
                self.assertEqual((entry.extra, entry.flag_bits & 0x08, entry.create_system, entry.external_attr >> 16),
                                 (b"", 0, 0, 0))
                self.assertEqual(entry.compress_type, zipfile.ZIP_DEFLATED)
                self.assertEqual(archive.read(entry), binary_bytes())

    def test_the_candidate_verifier_reads_both_forms(self):
        """The members are the ones collection and promotion expect: the
        bare name in a tar archive, the build-tree path in the Windows zip."""
        version = "9.9.9"
        for target in (self.LINUX, self.WINDOWS):
            extension = dict(release_candidate.assets.TARGET_ARCHIVES)[target]
            with self.subTest(target=target), fixture_directory() as tmp:
                source = tmp / "meta_repair"
                source.write_bytes(binary_bytes())
                output = tmp / f"meta-repair-{version}-{target}.{extension}"
                member = release_candidate.binary_member_name("meta_repair", target)
                self.assertEqual(pack_archive(source, member, output).returncode, 0)
                record = release_candidate.describe_archive(output, version, target)
                self.assertEqual(record["inner"], {"name": member, "size": len(binary_bytes()),
                                                   "sha256": hashlib.sha256(binary_bytes()).hexdigest()})

    def test_the_packer_refuses_what_it_cannot_pack_the_same_way_twice(self):
        with fixture_directory() as tmp:
            source = tmp / "meta_repair"
            source.write_bytes(binary_bytes(1000))
            for case, arguments, options, words in (
                    ("no commit time", (source, "meta_repair", tmp / "a.tar.gz"), {"epoch": None}, "SOURCE_DATE_EPOCH"),
                    ("a commit time that is no number", (source, "meta_repair", tmp / "b.tar.gz"), {"epoch": "today"},
                     "SOURCE_DATE_EPOCH"),
                    ("a time a zip entry cannot hold", (source, "meta_repair.exe", tmp / "c.zip"), {"epoch": 1000},
                     "1980"),
                    ("no binary", (tmp / "absent", "meta_repair", tmp / "d.tar.gz"), {}, "absent"),
                    ("an empty binary", (tmp / "empty", "meta_repair", tmp / "e.tar.gz"), {}, "empty"),
                    ("a member that leaves the archive's root", (source, "../meta_repair", tmp / "f.tar.gz"), {},
                     "member"),
                    ("an absolute member", (source, "/meta_repair", tmp / "g.tar.gz"), {}, "member"),
                    ("an archive of another kind", (source, "meta_repair", tmp / "h.tar.xz"), {}, ".tar.gz or .zip")):
                with self.subTest(case=case):
                    (tmp / "empty").write_bytes(b"")
                    result = pack_archive(*arguments, **options)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(words, result.stderr)
                    self.assertFalse(arguments[2].exists(), "a refused call left an archive behind")
            # An archive that is there already is never replaced.
            kept = tmp / "kept.tar.gz"
            self.assertEqual(pack_archive(source, "meta_repair", kept).returncode, 0)
            before = kept.read_bytes()
            result = pack_archive(source, "meta_repair", kept)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("exists", result.stderr)
            self.assertEqual(kept.read_bytes(), before)

    def test_an_archive_that_appears_while_the_packer_works_is_not_replaced(self):
        """The packer looks for the archive before it packs, and packing and
        reading back take time. An archive that was given that name in
        between is found whole afterwards: the packer gives its own the name
        only by a call that fails when the name is taken."""
        for ending in (".tar.gz", ".zip"):
            with self.subTest(ending=ending), fixture_directory() as tmp:
                spec = importlib.util.spec_from_file_location("package_release_archive", ARCHIVE_PACKER)
                packer = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(packer)
                source = tmp / "meta_repair"
                source.write_bytes(binary_bytes(1000))
                output = tmp / f"meta-repair{ending}"

                def while_another_packing_ends(read):
                    def reading(partial, member):
                        answer = read(partial, member)
                        output.write_bytes(b"the archive of another packing")
                        return answer
                    return reading

                packer.KINDS = tuple((kind, write, while_another_packing_ends(read)) for kind, write, read in packer.KINDS)
                with mock.patch.dict(os.environ, {"SOURCE_DATE_EPOCH": str(COMMIT_TIME)}):
                    with self.assertRaises(packer.Refused) as refusal:
                        packer.pack(str(source), "meta_repair", str(output))
                self.assertIn("exists", str(refusal.exception))
                self.assertEqual(output.read_bytes(), b"the archive of another packing")
                self.assertEqual(sorted(path.name for path in tmp.iterdir()), ["meta-repair" + ending, "meta_repair"])

    def test_a_file_at_the_partial_name_is_refused_and_left_as_it_was(self):
        """The packer writes ARCHIVE.partial first. A file that is there
        already is not its own: it refuses, and it removes only what it
        created."""
        for ending in (".tar.gz", ".zip"):
            with self.subTest(ending=ending), fixture_directory() as tmp:
                source = tmp / "meta_repair"
                source.write_bytes(binary_bytes(1000))
                output = tmp / f"meta-repair{ending}"
                partial = tmp / f"meta-repair{ending}.partial"
                partial.write_bytes(b"another packing, under way")
                result = pack_archive(source, "meta_repair", output)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(".partial", result.stderr)
                self.assertFalse(output.exists())
                self.assertTrue(partial.exists(), "the packer removed a file it did not create")
                self.assertEqual(partial.read_bytes(), b"another packing, under way")
                # Once that file is gone the packer packs, and leaves none of its own.
                partial.unlink()
                self.assertEqual(pack_archive(source, "meta_repair", output).returncode, 0)
                self.assertEqual(sorted(path.name for path in tmp.iterdir()), ["meta-repair" + ending, "meta_repair"])

    def package_step(self, tmp, target, extension, runner_os, when):
        """Run the Package step's own shell on scratch binaries that carry
        the file time `when`, as build_binaries runs it; its archives."""
        release = tmp / "target" / target / "release-meta"
        release.mkdir(parents=True)
        suffix = ".exe" if runner_os == "Windows" else ""
        for name in ("meta_gateway", "rpc_gateway", "meta_repair"):
            path = release / f"{name}{suffix}"
            path.write_bytes(binary_bytes(50_000) + name.encode())
            os.utime(path, (when, when))
        (tmp / "meta/scripts").mkdir(parents=True)
        shutil.copy(ARCHIVE_PACKER, tmp / "meta/scripts" / ARCHIVE_PACKER.name)
        # The step names the interpreter `python` on Windows; this host may
        # only have `python3`.
        (tmp / "bin").mkdir()
        for name in ("python", "python3"):
            shim = tmp / "bin" / name
            shim.write_text(f'#!/bin/sh\nexec "{sys.executable}" "$@"\n')
            shim.chmod(0o755)
        script = step_script("Package artifacts", "build_binaries", META_RELEASE_WORKFLOW)
        self.assertNotIn("${{", script)
        environment = {**os.environ, "TARGET": target, "VERSION": "9.9.9", "ARCHIVE_EXT": extension,
                       "RUNNER_OS": runner_os, "SOURCE_DATE_EPOCH": str(COMMIT_TIME),
                       "PATH": f"{tmp / 'bin'}{os.pathsep}{os.environ['PATH']}"}
        result = subprocess.run(["bash", "-c", script], cwd=tmp, env=environment, capture_output=True, text=True,
                                check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return {path.name: path.read_bytes() for path in sorted((tmp / "dist").iterdir())}

    def test_the_package_step_gives_two_builds_of_the_same_binaries_the_same_archives(self):
        for target, extension, runner_os in ((self.LINUX, "tar.gz", "Linux"), ("aarch64-apple-darwin", "tar.gz", "macOS"),
                                             (self.WINDOWS, "zip", "Windows")):
            with self.subTest(target=target):
                builds = []
                for when in (1700000000, 1800000001):
                    with fixture_directory() as tmp:
                        builds.append(self.package_step(tmp, target, extension, runner_os, when))
                self.assertEqual(sorted(builds[0]), [f"{prefix}-9.9.9-{target}.{extension}"
                                                     for prefix in ("meta-gateway", "meta-repair", "meta-rpc-gateway")])
                self.assertEqual(builds[0], builds[1])

    def test_the_package_step_takes_the_release_commits_time_from_the_resolver(self):
        block = step_block("Package artifacts", "build_binaries", META_RELEASE_WORKFLOW)
        self.assertIn("          SOURCE_DATE_EPOCH: ${{ needs.resolve_release.outputs.source_date_epoch }}\n", block + "\n")
        self.assertIn("meta/scripts/package-release-archive.py", block)
        # The tools that wrote the build's clock into each archive.
        for tool in ("tar -c", "7z a", "zip -"):
            self.assertNotIn(tool, step_script("Package artifacts", "build_binaries", META_RELEASE_WORKFLOW))
        self.assertIn("      source_date_epoch: ${{ steps.resolve.outputs.source_date_epoch }}\n",
                      job_block("resolve_release", META_RELEASE_WORKFLOW) + "\n")


if __name__ == "__main__":
    unittest.main()
