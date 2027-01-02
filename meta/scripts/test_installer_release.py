#!/usr/bin/env python3
"""Offline contracts for Meta's installer release workflow and scripts/installer-release.py.

The workflow is read as text and its job conditions are evaluated, as
test_release_workflow.py does for release.yml. The script runs against git
fixtures in the checkout and in-process doubles for GitHub; nothing here
reaches the network.
"""

import base64
import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import urllib.error
import uuid
import zipfile


ROOT = Path(__file__).resolve().parents[1]
# Meta lives under meta/ in the monorepo; its workflows run from the
# repository root (.github/workflows/meta-*.yml), the installer's release
# included.
REPO_ROOT = ROOT.parent
WORKFLOW = REPO_ROOT / ".github/workflows/meta-installer-release.yml"
FORGE_CI = REPO_ROOT / ".github/workflows/meta-installer.yml"
META_CI = REPO_ROOT / ".github/workflows/meta-ci.yml"
META_RELEASE = REPO_ROOT / ".github/workflows/meta-release.yml"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


forge = load("installer_release", ROOT / "scripts/installer-release.py")
release_tests = load("release_workflow_tests", ROOT / "scripts/test_release_workflow.py")
REPO = "lukacf/meerkat"
SHA = "a" * 40
OTHER = "b" * 40
VERSION = "0.2.0"
TAG = "meta-installer-v0.2.0"
RUN, ATTEMPT, CI_RUN, FORGE_RUN = 501, 1, 77, 610
JOBS = ("resolve", "build_package", "require_ci_green", "collect", "publish")
# The installer workflow's pull_request paths that a release does not bind:
# Meta's README and license files. No installer test or package build reads
# them; the installer ships and tests its own copies under installer/.
FORGE_PATHS_NOT_BOUND = ("meta/README.md", "meta/LICENSE-MIT", "meta/LICENSE-APACHE")


def text(path=WORKFLOW):
    return path.read_text()


def job_block(name, path=WORKFLOW):
    lines = text(path).splitlines()
    start = lines.index(f"  {name}:")
    for offset, line in enumerate(lines[start + 1:], start=start + 1):
        if re.fullmatch(r"  [A-Za-z_][A-Za-z0-9_-]*:", line):
            return "\n".join(lines[start:offset])
    return "\n".join(lines[start:])


def job_condition(name):
    block = job_block(name).splitlines()
    matches = [i for i, line in enumerate(block) if line.startswith("    if:")]
    if not matches:
        return "true"
    body = []
    for line in block[matches[0] + 1:]:
        if not line.startswith("      "):
            break
        body.append(line.strip())
    return " ".join(body)


def job_needs(name):
    lines = [line for line in job_block(name).splitlines() if line.startswith("    needs:")]
    return [] if not lines else [item.strip() for item in lines[0].split("[", 1)[1].rstrip("]").split(",")]


def run_blocks(block):
    """Every `run:` script of a block, continuation lines joined."""
    lines, scripts = block.splitlines(), []
    for index, line in enumerate(lines):
        match = re.match(r"(\s*)(?:- )?run: (.*)$", line)
        if not match:
            continue
        if match.group(2).strip() != "|":
            scripts.append(match.group(2))
            continue
        indent, body = None, []
        for following in lines[index + 1:]:
            if following.strip() and indent is None:
                indent = len(following) - len(following.lstrip())
            if following.strip() and len(following) - len(following.lstrip()) < (indent or 0):
                break
            body.append(following.strip())
        scripts.append("\n".join(body))
    return scripts


def context(mode="candidate", publishable="true", **results):
    value = {"needs_resolve_outputs_mode": mode, "needs_resolve_outputs_publishable": publishable}
    for job in JOBS:
        value[f"needs_{job}_result"] = results.get(job, "success")
    return value


def outcomes(mode="candidate", publishable="true", failures=None, run_cancelled=False):
    """Walk the job graph: a job runs when its condition holds; it then
    succeeds unless listed in failures."""
    current, results = context(mode, publishable), {}
    for job in JOBS:
        runs = release_tests.evaluate_condition(job_condition(job), run_cancelled=run_cancelled, **current)
        result = (failures or {}).get(job, "success") if runs else "skipped"
        results[job] = result
        current[f"needs_{job}_result"] = result
    return results


@contextlib.contextmanager
def fixture_directory():
    directory = ROOT / f".forge-release-fixture-{uuid.uuid4().hex}"
    directory.mkdir()
    try:
        yield directory
    finally:
        shutil.rmtree(directory)


@contextlib.contextmanager
def working_directory(path):
    previous = Path.cwd()
    os.chdir(path)
    try:
        yield
    finally:
        os.chdir(previous)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def gateway_archive(member=b"guide gateway bytes", name="rpc_gateway"):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        info = tarfile.TarInfo(name)
        info.size = len(member)
        archive.addfile(info, io.BytesIO(member))
    return buffer.getvalue()


ARCHIVE = gateway_archive()
GATEWAY = b"guide gateway bytes"
PRODUCT = {
    "product/assembly.json": b'{"assembly": true}',
    "product/build-record.json": b'{"build": true}',
    "product/meerkat-connect-gateway.tar.gz": b"connect product bytes",
    "product/meta.whl": b"meta wheel",
    "product/connect.whl": b"connect wheel",
    "product/requirements.txt": b"dependency==1\n",
    "product/dependency.whl": b"dependency wheel",
    "product/catalog.json": b'{"models": []}',
    "product/source-manifest.json": b'{"source": true}',
}
URL = "https://github.com/lukacf/meerkat-connect/releases/download/v0.9.0/"
# The Guide runs one Meta release: its rpc_gateway asset from the monorepo and
# its meerkat-meta wheel on PyPI.
GUIDE_VERSION = "0.9.0"


def guide_url(target="linux-x86_64", version=GUIDE_VERSION):
    return (f"https://github.com/lukacf/meerkat/releases/download/meta-v{version}/"
            f"meta-rpc-gateway-{version}-{forge.GATEWAY_TRIPLES[target]}.tar.gz")


GATEWAY_URL = guide_url()
GUIDE_WHEEL = b"guide client wheel bytes"
GUIDE_WHEEL_NAME = f"guide/meerkat_meta-{GUIDE_VERSION}-py3-none-any.whl"
GUIDE_WHEEL_URL = f"https://files.pythonhosted.org/packages/0f/1e/fixture/meerkat_meta-{GUIDE_VERSION}-py3-none-any.whl"


def pin(data, **source):
    return {**source, "size": len(data), "sha256": sha256(data)}


def artifact(name):
    data = PRODUCT[name]
    return {"path": "/producer/" + name, "size": len(data), "sha256": sha256(data)}


def target_inputs(target="linux-x86_64"):
    files = {name: pin(data, url=URL + name.rsplit("/", 1)[1]) for name, data in PRODUCT.items()}
    files["product/assembly.json"] = pin(PRODUCT["product/assembly.json"],
                                         path="installer/release/inputs/linux-x86_64/assembly.json")
    files["guide/rpc_gateway"] = {"url": guide_url(target), "archive_size": len(ARCHIVE),
                                  "archive_sha256": sha256(ARCHIVE), "member": "rpc_gateway",
                                  **pin(GATEWAY)}
    files[GUIDE_WHEEL_NAME] = pin(GUIDE_WHEEL, url=GUIDE_WHEEL_URL)
    selection = {"format": forge.PRODUCT_SELECTION_FORMAT, "artifact_root": "/producer/product",
                 "target": target, "meta": {}, "toolkit": {},
                 "assembly": artifact("product/assembly.json"),
                 "meta_wheel": artifact("product/meta.whl"),
                 "toolkit_wheel": artifact("product/connect.whl"),
                 "dependency_requirements": artifact("product/requirements.txt"),
                 "dependency_wheels": [artifact("product/dependency.whl")],
                 "model_catalog": artifact("product/catalog.json"),
                 "source_manifest": artifact("product/source-manifest.json")}
    paths = {"artifact_root": "product", "assembly": "product/assembly.json", "meta_wheel": "product/meta.whl",
             "toolkit_wheel": "product/connect.whl", "dependency_requirements": "product/requirements.txt",
             "dependency_wheels": ["product/dependency.whl"], "model_catalog": "product/catalog.json",
             "source_manifest": "product/source-manifest.json"}
    return {"files": files, "gateway": "guide/rpc_gateway", "guide_sdk": GUIDE_WHEEL_NAME,
            "selection": selection, "paths": paths}


ORDINARY = b"ordinary meta gateway bytes"
ORDINARY_ARCHIVE = gateway_archive(ORDINARY)


def ordinary_url(version="0.9.4", triple="x86_64-unknown-linux-gnu"):
    return (f"https://github.com/lukacf/meerkat-meta/releases/download/v{version}/"
            f"meta-rpc-gateway-{version}-{triple}.tar.gz")


def with_ordinary(entry, version="0.9.4", name="ordinary/rpc_gateway", triple=None):
    """Select the application's ordinary gateway: the selected Meta's rpc_gateway release."""
    entry["selection"]["meta"] = {"version": "0.9.4"}
    triple = triple or {"linux-x86_64": "x86_64-unknown-linux-gnu",
                        "macos-arm64": "aarch64-apple-darwin"}[entry["selection"]["target"]]
    entry["files"][name] = {"url": ordinary_url(version, triple), "archive_size": len(ORDINARY_ARCHIVE),
                            "archive_sha256": sha256(ORDINARY_ARCHIVE), "member": "rpc_gateway", **pin(ORDINARY)}
    entry["ordinary_gateway"] = name
    return entry


def inputs(targets=("linux-x86_64",)):
    return {"schema_version": 1, "kind": "forge-release-inputs",
            "guide": {"version": GUIDE_VERSION, "core_version": GUIDE_VERSION,
                      "meta_source": "c" * 40, "core_source": "c" * 40},
            "targets": {target: target_inputs(target) for target in targets}}


def git(directory, *args):
    return subprocess.run(["git", "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
                           "-c", "commit.gpgsign=false", *args], cwd=directory, check=True,
                          capture_output=True, text=True).stdout.strip()


def meta_root(directory):
    """Meta's directory in a fixture repository, as in the monorepo."""
    return directory / forge.META_DIR


def git_fixture(directory, value=None, version=VERSION):
    """A repository whose HEAD holds the Forge version and inputs files under meta/."""
    meta = meta_root(directory)
    (meta / "installer/release/inputs/linux-x86_64").mkdir(parents=True)
    (meta / "installer/pyproject.toml").write_text(f'[project]\nname = "meta-forge"\nversion = "{version}"\n')
    (meta / forge.INPUTS).write_text(json.dumps(inputs() if value is None else value, indent=2))
    (meta / "installer/release/inputs/linux-x86_64/assembly.json").write_bytes(PRODUCT["product/assembly.json"])
    git(directory, "init", "-q")
    git(directory, "add", "-A")
    git(directory, "commit", "-q", "-m", "fixture")
    return git(directory, "rev-parse", "HEAD")


def environment(**values):
    base = {"GITHUB_REPOSITORY": REPO, "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": forge.MAIN}
    base.update(values)
    return mock.patch.dict(os.environ, base, clear=False)


def read_outputs(path):
    return dict(line.split("=", 1) for line in path.read_text().splitlines())


@contextlib.contextmanager
def settling_clock():
    """Re-reads without waiting: the re-read sleep only advances a fake clock.
    Yields the sleeps and the captured stderr, where each miss logs a line."""
    sleeps, now = [], [0.0]

    def sleep(seconds):
        sleeps.append(seconds)
        now[0] += seconds

    with mock.patch.object(forge.time, "sleep", sleep), mock.patch.object(forge.time, "monotonic", lambda: now[0]), \
            contextlib.redirect_stderr(io.StringIO()) as log:
        yield sleeps, log


class WorkflowShapeTests(unittest.TestCase):
    def test_only_a_dispatch_starts_it_with_exactly_five_inputs(self):
        source = text()
        on_block = source.split("\non:\n", 1)[1].split("\npermissions:\n", 1)[0]
        self.assertIn("  workflow_dispatch:\n", on_block)
        for trigger in ("push:", "pull_request", "schedule:", "tags:", "workflow_run", "release:"):
            self.assertNotIn(trigger, on_block)
        self.assertEqual(re.findall(r"^      ([a-z_0-9]+):$", on_block, re.M),
                         ["release_mode", "source_sha", "artifact_selection", "candidate_review",
                          "candidate_review_sha256"])
        self.assertIn("        options: [candidate, publish]\n", on_block)

    def test_the_candidate_review_reaches_only_resolve_and_publish_through_env(self):
        for job in JOBS:
            block = job_block(job)
            expected = 1 if job in ("resolve", "publish") else 0
            self.assertEqual(block.count("          CANDIDATE_REVIEW: ${{ inputs.candidate_review }}\n"), expected, job)
            self.assertEqual(block.count("          CANDIDATE_REVIEW_SHA256: ${{ inputs.candidate_review_sha256 }}\n"),
                             expected, job)

    def test_no_job_reads_a_secret_and_tokens_are_the_run_token(self):
        source = text()
        self.assertNotIn("secrets.", source)
        tokens = re.findall(r"GH_TOKEN: (.*)", source)
        self.assertTrue(tokens)
        self.assertEqual(set(tokens), {"${{ github.token }}"})

    def test_every_action_is_pinned_like_the_rest_of_the_repository(self):
        pins = {}
        for other in (META_RELEASE, META_CI):
            for action, sha in re.findall(r"uses: ([\w./-]+)@([0-9a-f]{40}) #", other.read_text()):
                pins.setdefault(action, set()).add(sha)
        uses = re.findall(r"^\s*(?:- )?uses: (\S+)(.*)$", text(), re.M)
        self.assertTrue(uses)
        for reference, comment in uses:
            action, _, sha = reference.partition("@")
            self.assertRegex(sha, r"^[0-9a-f]{40}$", reference)
            self.assertRegex(comment, r"^ # v\d+$", reference)
            self.assertIn(sha, pins.get(action, set()), f"{action} differs from the repository's pin")

    def test_permissions_grant_writes_only_where_they_are_used(self):
        top = text().split("\npermissions:\n", 1)[1].split("\n\n", 1)[0]
        self.assertEqual([line for line in top.splitlines() if not line.strip().startswith("#")],
                         ["  actions: read", "  contents: read"])
        expected = {
            "resolve": None, "require_ci_green": None,
            "build_package": ["contents: read", "id-token: write", "attestations: write"],
            "collect": ["actions: read", "contents: read", "id-token: write", "attestations: write"],
            "publish": ["actions: read", "contents: write"],
        }
        for job, grants in expected.items():
            block = job_block(job)
            if grants is None:
                self.assertNotIn("    permissions:", block, job)
                continue
            listed = block.split("    permissions:\n", 1)[1].splitlines()
            self.assertEqual([line.strip() for line in listed[:len(grants)]], grants, job)
            self.assertFalse(listed[len(grants)].startswith("      "), job)
        self.assertEqual(text().count("contents: write"), 1)
        self.assertEqual(text().count("id-token: write"), 2)

    def test_checkouts_keep_no_credentials_and_scripts_get_inputs_through_env(self):
        for job in JOBS:
            block = job_block(job)
            self.assertEqual(block.count("uses: actions/checkout@"), block.count("persist-credentials: false"), job)
            for script in run_blocks(block):
                self.assertNotIn("${{", script, f"{job}: expressions reach scripts only through env")

    def test_the_package_build_runs_no_dependency_lifecycle_script(self):
        installs = [line for script in run_blocks(job_block("build_package"))
                    for line in script.splitlines() if "npm" in line and " ci" in line]
        self.assertEqual(len(installs), 2)
        for line in installs:
            self.assertIn("--ignore-scripts", line)
        self.assertIn("umask 077", job_block("build_package"))

    def test_every_script_command_parses(self):
        values = {"$INSTALLER_TARGET": "linux-x86_64", "$INSTALLER_VERSION": VERSION, "${INSTALLER_VERSION}": VERSION,
                  "${INSTALLER_TARGET}": "linux-x86_64", "$RUNNER_TEMP": "/runner", "$ARTIFACT_ID": "9",
                  "$ARTIFACT_DIGEST": "e" * 64}
        commands = []
        for job in JOBS:
            for script in run_blocks(job_block(job)):
                joined = script.replace("\\\n", " ")
                commands += [line for line in joined.splitlines() if "scripts/installer-release.py" in line]
        self.assertEqual(len(commands), 8)
        for command in commands:
            for name, value in values.items():
                command = command.replace(name, value)
            argv = shlex.split(command)
            self.assertEqual(argv[:2], ["python3", "scripts/installer-release.py"])
            forge.parse_args(argv[2:])

    def test_artifact_attestation_and_bundle_names_match_the_script(self):
        build, collect = job_block("build_package"), job_block("collect")
        self.assertIn("name: installer-package-${{ matrix.target }}-${{ github.run_attempt }}", build)
        self.assertEqual(forge.package_artifact_name("linux-x86_64", 3), "installer-package-linux-x86_64-3")
        self.assertIn("subject-path: meta/dist/meta-installer-*.zip", build)
        self.assertEqual(forge.package_name(VERSION, "linux-x86_64"), "meta-installer-0.2.0-linux-x86_64.zip")
        self.assertIn('"dist/meta-installer-${INSTALLER_VERSION}-${INSTALLER_TARGET}-provenance.jsonl"', build)
        self.assertEqual(forge.provenance_name(VERSION, "linux-x86_64"),
                         "meta-installer-0.2.0-linux-x86_64-provenance.jsonl")
        self.assertIn("name: installer-candidate-manifest-${{ github.run_attempt }}", collect)
        self.assertEqual(forge.manifest_artifact_name(3), "installer-candidate-manifest-3")
        self.assertIn(f"subject-path: meta/candidate/{forge.MANIFEST}", collect)
        self.assertIn(f"candidate/{forge.MANIFEST_PROVENANCE}", collect)
        self.assertIn("        id: manifest\n", collect)
        self.assertIn("ARTIFACT_ID: ${{ steps.manifest.outputs.artifact-id }}", collect)
        self.assertIn("ARTIFACT_DIGEST: ${{ steps.manifest.outputs.artifact-digest }}", collect)
        for block in (build, collect):
            self.assertIn("overwrite: false", block)
            self.assertIn("if-no-files-found: error", block)
            self.assertIn("retention-days: ${{ needs.resolve.outputs.publishable == 'true' && 90 || 7 }}", block)

    def test_the_release_build_and_forge_ci_declare_one_toolchain(self):
        """Forge CI declares its toolchain as the release build does: Python
        3.12 and Node 22, and no other, wherever a job writes a version out.
        The backend shards write none: they set up the two exact versions the
        run's toolchain job set up under that declaration. The release reads
        the declaration, and holds the run's recorded versions to it."""
        build = job_block("build_package")
        self.assertIn("python-version: '3.12'", build)
        self.assertIn("node-version: '22'", build)
        source = text(FORGE_CI)
        self.assertEqual(set(re.findall(r"python-version: '([0-9.]+)'", source)), {"3.12"})
        self.assertEqual(set(re.findall(r"node-version: '([0-9.]+)'", source)), {"22"})
        # What the release reads of the workflow is that one declaration.
        self.assertEqual(forge.declared_toolchain(source), {"python": "3.12", "node": "22"})
        resolved, shard = job_block("toolchain", FORGE_CI), job_block("backend-shard", FORGE_CI)
        # The run's toolchain job looks the newest of each up once.
        self.assertEqual(re.findall(r"(?m)^ {10}(python-version|node-version|check-latest): (.+)$", resolved),
                         [("python-version", "'3.12'"), ("check-latest", "true"),
                          ("node-version", "'22'"), ("check-latest", "true")])
        self.assertIn("      python: ${{ steps.versions.outputs.python }}\n"
                      "      node: ${{ steps.versions.outputs.node }}\n", resolved)
        # A shard takes those two and looks nothing up: an exact version is set up or the step fails.
        self.assertIn("\n    needs: toolchain\n", shard)
        self.assertEqual(re.findall(r"(?m)^ {10}(python-version|node-version|check-latest): (.+)$", shard),
                         [("python-version", "${{ needs.toolchain.outputs.python }}"),
                          ("node-version", "${{ needs.toolchain.outputs.node }}")])

    def test_forge_ci_can_be_dispatched_and_records_each_jobs_toolchain(self):
        source = text(FORGE_CI)
        self.assertIn("\n  workflow_dispatch:\n", source.split("\npermissions:", 1)[0])
        self.assertIn("group: meta-installer-${{ github.event.pull_request.number || github.run_id }}", source)
        for job in forge.EVIDENCE_JOBS:
            block = job_block(job, FORGE_CI)
            self.assertIn("name: installer-toolchain-${{ github.job }}-${{ github.run_attempt }}", block)
            self.assertIn(f"> {forge.TOOLCHAIN_FILE}", block)
            self.assertIn(f"path: meta/{forge.TOOLCHAIN_FILE}", block)
        self.assertEqual(forge.toolchain_artifact_name("backend", 2), "installer-toolchain-backend-2")

    def test_every_forge_ci_artifact_name_carries_the_run_attempt(self):
        """Artifact names are unique within a run, so a rerun attempt that
        uploads a fixed name fails with a conflict; a shard's names also
        carry its shard."""
        names = {job: re.findall(r"^ {10}name: (.+)$", job_block(job, FORGE_CI), re.M)
                 for job in ("frontend", "backend-shard", "backend")}
        self.assertEqual(names, {
            "frontend": ["installer-toolchain-${{ github.job }}-${{ github.run_attempt }}"],
            "backend-shard": ["installer-shard-plan-${{ matrix.shard }}-${{ github.run_attempt }}",
                              "installer-toolchain-${{ github.job }}-${{ matrix.shard }}-${{ github.run_attempt }}",
                              "installer-pytest-${{ matrix.shard }}-${{ github.run_attempt }}"],
            "backend": ["installer-toolchain-${{ github.job }}-${{ github.run_attempt }}"]})
        shard = job_block("backend-shard", FORGE_CI)
        self.assertIn("      - name: Retain test results\n        if: always()\n", shard)
        self.assertIn("          path: meta/installer-pytest.xml\n", shard)
        self.assertNotIn("overwrite:", text(FORGE_CI))

    def test_the_backend_job_runs_only_after_every_shard_passed_and_binds_their_toolchain(self):
        """forge-release.py binds the job named backend. It needs the shard
        matrix with the default success() condition, so a failed, cancelled or
        skipped shard leaves it unrun, and it records the one toolchain every
        shard recorded."""
        source = text(FORGE_CI)
        self.assertEqual(re.findall(r"(?m)^  ([A-Za-z_][A-Za-z0-9_-]*):$", source.split("\njobs:\n", 1)[1]),
                         ["frontend", "agent-team-live", "cli-team-live", "toolchain", "backend-shard", "backend"])
        shard, backend = job_block("backend-shard", FORGE_CI), job_block("backend", FORGE_CI)
        self.assertIn("\n    needs: [backend-shard, agent-team-live, cli-team-live]\n", backend)
        self.assertNotRegex(backend, r"(?m)^    if:")
        legs = [int(leg) for leg in re.search(r"(?m)^        shard: \[([0-9, ]+)\]$", shard).group(1).split(", ")]
        self.assertEqual(legs, list(range(len(legs))))
        self.assertIn("\n      fail-fast: false\n", shard)
        self.assertIn(f"        run: python installer/tests/installer_shards.py ${{{{ matrix.shard }}}} {len(legs)} "
                      "installer-shard-files.txt\n", shard)
        self.assertIn("        run: python -m pytest -vv --tb=short --durations=20 --junitxml=installer-pytest.xml "
                      "$(cat installer-shard-files.txt)\n", shard)
        self.assertIn("      - name: Isolated controller subprocess checks\n        if: matrix.shard == 0\n", shard)
        self.assertNotIn("--maxfail", source)
        # Each shard retains its run list with its own record of the execution
        # that planned it, and the same record beside its toolchain; backend
        # fails unless together they ran every test file once.
        self.assertIn("          name: installer-shard-plan-${{ matrix.shard }}-${{ github.run_attempt }}\n"
                      "          path: |\n"
                      "            meta/installer-shard-files.txt\n"
                      "            meta/installer-shard-identity.json\n"
                      "          if-no-files-found: error\n", shard)
        self.assertIn("          name: installer-toolchain-${{ github.job }}-${{ matrix.shard }}-${{ github.run_attempt }}\n"
                      "          path: |\n"
                      "            meta/installer-toolchain.json\n"
                      "            meta/installer-shard-identity.json\n"
                      "          if-no-files-found: error\n", shard)
        steps = [line.strip() for line in backend.splitlines() if line.startswith("      - ")]
        self.assertEqual(steps, ["- uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6",
            "- name: Collect the shards' plans", "- name: Check that every test file is in exactly one shard's plan",
            "- name: Collect the shards' toolchains", "- name: Record the toolchain", "- name: Retain the toolchain"])
        # The run's plans and records of every attempt are collected: a shard
        # that was not rerun left its own under the attempt it ran in. The
        # script chooses among them by what each one says of itself.
        self.assertIn("          pattern: installer-shard-plan-*\n          path: meta/plans\n", backend)
        self.assertIn(f"        run: python3 installer/tests/installer_shards.py verify {len(legs)} plans\n", backend)
        self.assertIn("          pattern: installer-toolchain-backend-shard-*\n          path: meta/shards\n", backend)
        self.assertIn(f"        run: python3 installer/tests/installer_shards.py toolchain {len(legs)} plans shards "
                      f"> {forge.TOOLCHAIN_FILE}\n", backend)
        self.assertNotRegex(backend, r"(?m)^ +pattern: .*run_attempt")
        self.assertNotIn("<<", backend)

    RUN_ENV = {"GITHUB_RUN_ID": str(FORGE_RUN), "GITHUB_SHA": SHA, "BACKEND_SHARD_RESULT": "success"}
    SHARD_TOOLCHAIN = {"python": "Python 3.12.13", "node": "v22.22.2"}

    def shard_executions(self, shards, executions, collected=None, **environ):
        """The folders the backend job collects from a run in which these
        (shard, attempt) executions each planned and passed: one plan and one
        toolchain record per execution, named as the workflow names them."""
        files = shards.test_files()
        collected = collected or "".join(f"tests/{name}: {index % 7 + 1}\n" for index, name in enumerate(files))
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "plans").mkdir()
        (root / "shards").mkdir()
        self.add_executions(shards, root, executions, collected, **environ)
        return root

    def add_executions(self, shards, root, executions, collected=None, passed=True, packages="pytest==8.3.4\n",
                       locks="c" * 64, **environ):
        """PACKAGES is what the execution's environment has installed, as pip
        lists it, and LOCKS the name of the npm lock files it installed from."""
        files = shards.test_files()
        collected = collected or "".join(f"tests/{name}: {index % 7 + 1}\n" for index, name in enumerate(files))
        for shard, attempt in executions:
            plan = root / "plans" / f"installer-shard-plan-{shard}-{attempt}"
            plan.mkdir()
            with mock.patch.dict(os.environ, {**self.RUN_ENV, **environ, "GITHUB_RUN_ATTEMPT": str(attempt)}), \
                    mock.patch.object(shards, "installed_packages", return_value=packages, create=True), \
                    mock.patch.object(shards, "lock_files_digest", return_value=locks, create=True), \
                    mock.patch.object(shards.subprocess, "run",
                                      return_value=subprocess.CompletedProcess([], 0, collected, "")):
                shards.main([str(shard), "12", str(plan / "installer-shard-files.txt")])
            if passed:
                record = root / "shards" / f"installer-toolchain-backend-shard-{shard}-{attempt}"
                record.mkdir()
                shutil.copy(plan / "installer-shard-identity.json", record)
                (record / "installer-toolchain.json").write_text(json.dumps(self.SHARD_TOOLCHAIN) + "\n")

    def backend_job(self, shards, root, environ=None):
        """What the backend job's two script steps answer for the collected
        folders: the check's line and the toolchain, or the refusal."""
        environ = self.RUN_ENV if environ is None else environ
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            try:
                shards.verify(12, root / "plans", environ=environ)
                shards.toolchain(12, root / "plans", root / "shards", environ=environ)
            except SystemExit as refusal:
                return "REFUSED " + str(refusal)
        return printed.getvalue()

    @staticmethod
    def job_graph_faults(source):
        """Why the installer workflow's job graph would let the backend job
        run after a shard whose newest execution did not pass, or would let a
        shard pass without its tests; empty for a graph that does neither."""
        def block(name):
            rest = source.split(f"\n  {name}:\n", 1)[1]
            return re.split(r"(?m)^  [A-Za-z_][A-Za-z0-9_-]*:$", rest, maxsplit=1)[0]

        faults = []
        shard, backend = block("backend-shard"), block("backend")
        needs = re.search(r"(?m)^    needs: \[([^\]]*)\]$", backend)
        if needs is None or "backend-shard" not in [name.strip() for name in needs.group(1).split(",")]:
            faults.append("backend does not need backend-shard")
        if re.search(r"(?m)^    if:", backend):
            faults.append("backend has a condition of its own")
        if "continue-on-error" in shard:
            faults.append("a shard, or a step of it, may fail without failing the job")
        steps = re.split(r"(?m)^      - ", shard.split("\n    steps:\n", 1)[1])[1:]
        names = [re.match(r"name: (.+)", step).group(1) if step.startswith("name: ") else "" for step in steps]
        chain = ["Select this shard's test files", "Retain this shard's plan", "Backend regression tests",
                 "Record the toolchain", "Retain the toolchain"]
        if not any(names[at:at + len(chain)] == chain for at in range(len(names))):
            faults.append("the shard does not plan, upload the plan, test, write and upload the toolchain in order")
        for name, step in zip(names, steps):
            if name in chain and re.search(r"(?m)^        if:", step):
                faults.append(f"the shard's step {name!r} has a condition")
        return faults

    def test_the_backend_job_relies_on_the_job_graph_for_a_shard_that_left_nothing(self):
        """A shard execution that fails before it uploads a plan leaves
        nothing, so installer_shards.py cannot see it: with an older passed
        execution of the shard in the run it takes that one. The job graph is
        what refuses the case: backend needs every shard job and has no
        condition, so it does not run while a shard's newest result is not a
        success. This row fails when the graph stops saying so."""
        source = text(FORGE_CI)
        self.assertEqual(self.job_graph_faults(source), [])
        self.assertIn("\n    needs: [backend-shard, agent-team-live, cli-team-live]\n", job_block("backend", FORGE_CI))
        self.assertNotIn("continue-on-error", source)
        changes = {
            "backend has a condition of its own": (
                "\n    needs: [backend-shard, agent-team-live, cli-team-live]\n",
                "\n    needs: [backend-shard, agent-team-live, cli-team-live]\n    if: ${{ !cancelled() }}\n"),
            "backend does not need backend-shard": (
                "\n    needs: [backend-shard, agent-team-live, cli-team-live]\n",
                "\n    needs: [agent-team-live, cli-team-live]\n"),
            "a shard, or a step of it, may fail without failing the job": (
                "      - name: Backend regression tests\n",
                "      - name: Backend regression tests\n        continue-on-error: true\n"),
            "the shard's step 'Record the toolchain' has a condition": (
                "      # from the execution whose plan it took.\n      - name: Record the toolchain\n",
                "      # from the execution whose plan it took.\n      - name: Record the toolchain\n"
                "        if: always()\n"),
            "the shard does not plan, upload the plan, test, write and upload the toolchain in order": (
                "      - name: Backend regression tests\n", "      - name: Backend regression tests later\n"),
        }
        for fault, (old, new) in changes.items():
            with self.subTest(fault):
                self.assertEqual(source.count(old), 1)
                self.assertIn(fault, self.job_graph_faults(source.replace(old, new)))
        # The script is told the shard jobs' result by both backend steps
        # that run it, from the workflow's own context.
        backend = job_block("backend", FORGE_CI)
        told = "        env:\n          BACKEND_SHARD_RESULT: ${{ needs.backend-shard.result }}\n"
        self.assertIn("      - name: Check that every test file is in exactly one shard's plan\n" + told
                      + "        run: python3 installer/tests/installer_shards.py verify 12 plans\n", backend)
        self.assertIn("      - name: Record the toolchain\n" + told
                      + "        run: python3 installer/tests/installer_shards.py toolchain 12 plans shards "
                      "> installer-toolchain.json\n", backend)
        self.assertEqual(source.count("BACKEND_SHARD_RESULT"), 2)
        self.assertEqual(load("installer_shards", ROOT / "installer/tests/installer_shards.py").SHARDS_RESULT,
                         "BACKEND_SHARD_RESULT")

    def test_the_backend_job_refuses_unless_the_shard_jobs_passed(self):
        """The folders alone: shard 5 passed in attempt 1 and its rerun in
        attempt 2 failed before it uploaded anything. An older passed plan
        and toolchain file exist for the shard and nothing newer, so among the
        folders the older execution is its newest. The script is therefore
        told the shard jobs' result, and anything but success refuses, in
        the check and in the toolchain step alike."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)])
        known = {name: value for name, value in self.RUN_ENV.items() if name != "BACKEND_SHARD_RESULT"}
        reason = ("a shard's newest execution may have left no plan, and an older plan of that shard is never "
                  "taken in its place")
        cases = {"failure": "the shard jobs' result is 'failure', not 'success': " + reason,
                 "cancelled": "the shard jobs' result is 'cancelled', not 'success': " + reason,
                 "skipped": "the shard jobs' result is 'skipped', not 'success': " + reason,
                 "Success": "the shard jobs' result is 'Success', not 'success': " + reason,
                 "": "the shard jobs' result was not passed in (BACKEND_SHARD_RESULT is unset or empty): " + reason,
                 None: "the shard jobs' result was not passed in (BACKEND_SHARD_RESULT is unset or empty): " + reason}
        for result, refusal in cases.items():
            environ = dict(known) if result is None else {**known, "BACKEND_SHARD_RESULT": result}
            for step in ("verify", "toolchain"):
                with self.subTest(result=result, step=step), contextlib.redirect_stdout(io.StringIO()) as printed, \
                        self.assertRaises(SystemExit) as refused:
                    if step == "verify":
                        shards.verify(12, root / "plans", environ=environ)
                    else:
                        shards.toolchain(12, root / "plans", root / "shards", environ=environ)
                self.assertIn(refusal, str(refused.exception))
                self.assertEqual(printed.getvalue(), "")
        # With the result success the same folders are the ordinary first
        # attempt, and the line says what it rests on.
        answer = self.backend_job(shards, root)
        self.assertIn("Plans taken: attempt 1: shards 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11.", answer)
        self.assertIn("and the shard jobs' result is success", answer)
        # Through the command line, with the environment the workflow gives.
        for step in (["verify", "12", str(root / "plans")], ["toolchain", "12", str(root / "plans"), str(root / "shards")]):
            with self.subTest(step=step[0]), mock.patch.dict(os.environ, {**known, "BACKEND_SHARD_RESULT": "failure"}), \
                    self.assertRaises(SystemExit) as refused:
                shards.main(step)
            self.assertIn("the shard jobs' result is 'failure', not 'success'", str(refused.exception))

    def test_the_backend_job_refuses_executions_that_ran_against_different_packages(self):
        """Each execution names the Python packages installed where its tests
        run (pip's own list) and the npm lock files its job installed from.
        They are compared when the taken executions span more than one
        attempt: a retry long after the first attempt is the case that can
        join executions that resolved different packages. The shards of one
        attempt installed theirs separately before this check existed, so an
        ordinary run is not refused for it, and its line says they were not
        compared."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        others = [(shard, 1) for shard in range(12) if shard != 5]
        compared = "of one collection, one set of installed Python packages and one set of npm lock files"
        # One attempt, different packages and lock files in one shard: the
        # run passes as it does without this check, and says what it did not
        # compare and how many sets the executions name.
        for attempt in (1, 2):
            root = self.shard_executions(shards, [(shard, attempt) for shard in range(12) if shard != 5])
            self.add_executions(shards, root, [(5, attempt)], packages="pytest==8.3.5\n", locks="d" * 64)
            answer = self.backend_job(shards, root)
            self.assertFalse(answer.startswith("REFUSED "), answer)
            self.assertIn("Their collections, installed Python packages and npm lock files were not compared, "
                          f"because all ran in attempt {attempt}: they name 1 collection, 2 sets of installed Python "
                          "packages and 2 sets of npm lock files.", answer)
            self.assertNotIn(compared, answer)
            self.assertEqual(json.loads(answer.splitlines()[-1]), self.SHARD_TOOLCHAIN)
        # One attempt, equal: the same line, with one set of each.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)])
        self.assertIn("were not compared, because all ran in attempt 1: they name 1 collection, 1 set of installed "
                      "Python packages and 1 set of npm lock files.", self.backend_job(shards, root))
        # Two attempts, equal: the join passes and says what was compared.
        root = self.shard_executions(shards, others + [(5, 2)])
        answer = self.backend_job(shards, root)
        self.assertIn(compared, answer)
        self.assertNotIn("not compared", answer)
        identity = json.loads((root / "plans/installer-shard-plan-5-2/installer-shard-identity.json").read_text())
        self.assertEqual(identity["packages"], hashlib.sha256(b"pytest==8.3.4\n").hexdigest())
        self.assertEqual(identity["locks"], "c" * 64)
        # Different Python packages in the retried execution.
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], packages="pytest==8.3.5\n")
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED "), answer)
        self.assertIn("plans of more than one set of installed Python packages: installer-shard-plan-5-2 has "
                      + hashlib.sha256(b"pytest==8.3.5\n").hexdigest()[:12] + "; the other 11 have "
                      + hashlib.sha256(b"pytest==8.3.4\n").hexdigest()[:12], answer)
        # Different npm lock files.
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], locks="d" * 64)
        self.assertIn("plans of more than one set of npm lock files: installer-shard-plan-5-2 has dddddddddddd; "
                      "the other 11 have cccccccccccc", self.backend_job(shards, root))
        # Missing or malformed: an execution that does not say is refused,
        # in a join of attempts and in one attempt alike (a later retry must
        # find every execution's digests).
        for attempt in (2, 1):
            unreadable = f"installer-shard-plan-5-{attempt} has an unreadable installer-shard-identity.json"
            path = f"plans/installer-shard-plan-5-{attempt}/installer-shard-identity.json"
            for change in (lambda value: value.pop("packages"), lambda value: value.pop("locks"),
                           lambda value: value.pop("collection"), lambda value: value.update(packages=""),
                           lambda value: value.update(packages="unknown"), lambda value: value.update(locks="C" * 64),
                           lambda value: value.update(collection="0" * 63)):
                root = self.shard_executions(shards, others + [(5, attempt)])
                value = json.loads((root / path).read_text())
                change(value)
                (root / path).write_text(json.dumps(value) + "\n")
                with self.subTest(attempt=attempt, value=sorted(value.items())):
                    self.assertIn(unreadable, self.backend_job(shards, root))
        # What the shard asks pip: the list is sorted, so its order does not
        # matter; a failed or empty answer is no list.
        def pip(code, output):
            return mock.patch.object(shards.subprocess, "run",
                                     return_value=subprocess.CompletedProcess([], code, output, ""))
        with pip(0, "b==2\n\na==1\n") as asked:
            self.assertEqual(shards.installed_packages(), "a==1\nb==2\n")
        self.assertEqual(asked.call_args.args[0][1:], ["-m", "pip", "--disable-pip-version-check", "freeze", "--all"])
        self.assertEqual(asked.call_args.args[0][0], sys.executable)
        for code, output in ((1, "a==1\n"), (0, ""), (0, "\n")):
            with self.subTest(code=code, output=output), pip(code, output):
                self.assertIsNone(shards.installed_packages())
        with mock.patch.object(shards.subprocess, "run", side_effect=OSError("no interpreter")):
            self.assertIsNone(shards.installed_packages())
        # The lock files are the two the shard job's `npm ci` steps read.
        self.assertEqual([path.relative_to(ROOT).as_posix() for path in shards.LOCKS],
                         ["console/package-lock.json", "installer/web/package-lock.json"])
        shard = job_block("backend-shard", FORGE_CI)
        self.assertIn("          npm --prefix console ci --ignore-scripts\n", shard)
        self.assertIn("      - run: npm --prefix installer/web ci\n", shard)
        self.assertRegex(shards.lock_files_digest(), r"\A[0-9a-f]{64}\Z")
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        (folder / "a.json").write_text("{}")
        one = shards.lock_files_digest((folder / "a.json",))
        (folder / "a.json").write_text("{ }")
        self.assertNotEqual(shards.lock_files_digest((folder / "a.json",)), one)
        with self.assertRaises(SystemExit) as refused:
            shards.lock_files_digest((folder / "a.json", folder / "missing.json"))
        self.assertIn("missing.json is missing", str(refused.exception))
        # A shard that cannot list its packages still plans, as it did before
        # this check existed, and writes that the list is not available.
        collected = "".join(f"tests/{name}: 1\n" for name in shards.test_files())
        with mock.patch.object(shards.subprocess, "run", side_effect=[
                subprocess.CompletedProcess([], 0, collected, ""), subprocess.CompletedProcess([], 1, "", "no pip")]):
            shards.main(["0", "12", str(folder / "installer-shard-files.txt")])
        self.assertEqual(sorted(path.name for path in folder.iterdir()),
                         ["a.json", "installer-shard-files.txt", "installer-shard-identity.json"])
        self.assertEqual(json.loads((folder / "installer-shard-identity.json").read_text())["packages"],
                         "not available")
        # In one attempt that is reported in the not-compared line and
        # refuses nothing.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12) if shard not in (5, 7)])
        self.add_executions(shards, root, [(5, 1), (7, 1)], packages=None)
        answer = self.backend_job(shards, root)
        self.assertFalse(answer.startswith("REFUSED "), answer)
        self.assertIn("they name 1 collection, 1 set of installed Python packages (2 executions could not list "
                      "theirs: installer-shard-plan-5-1, installer-shard-plan-7-1) and 1 set of npm lock files.", answer)
        # In a join of attempts it refuses, naming the plan: there the
        # packages are compared, and this execution has none to compare.
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], packages=None)
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED "), answer)
        self.assertIn("installer-shard-plan-5-2 could not list its installed Python packages, and a join of attempts "
                      "compares them", answer)
        self.assertNotIn("plans of more than one set of installed Python packages", answer)
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12) if shard != 5], packages=None)
        self.add_executions(shards, root, [(5, 2)])
        answer = self.backend_job(shards, root)
        self.assertIn("installer-shard-plan-0-1, installer-shard-plan-1-1, installer-shard-plan-2-1, ", answer)
        self.assertIn("installer-shard-plan-11-1 could not list their installed Python packages, and a join of "
                      "attempts compares them", answer)

    def test_the_backend_job_refuses_every_folder_that_is_not_one_execution(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        others = [(shard, 1) for shard in range(12) if shard != 5]

        def changed(change, executions=None):
            root = self.shard_executions(shards, executions or others + [(5, 2)])
            change(root)
            answer = self.backend_job(shards, root)
            self.assertTrue(answer.startswith("REFUSED "), answer)
            return answer

        def rewrite(folder, **fields):
            def change(root):
                path = root / folder / "installer-shard-identity.json"
                path.write_text(json.dumps({**json.loads(path.read_text()), **fields}) + "\n")
            return change

        # A plan of another shard count, and a shard outside the count.
        self.assertIn("installer-shard-plan-5-2 is shard 5 of 13, not one of 12",
                      changed(rewrite("plans/installer-shard-plan-5-2", shards=13)))

        def thirteenth(root):
            (root / "plans/installer-shard-plan-5-2").rename(root / "plans/installer-shard-plan-12-2")
            rewrite("plans/installer-shard-plan-12-2", shard=12)(root)
        answer = changed(thirteenth)
        self.assertIn("installer-shard-plan-12-2 is shard 12 of 12, not one of 12", answer)
        self.assertIn("no plan of shard 5", answer)
        # The identity's fields: integers where the order is decided, text elsewhere.
        unreadable = "installer-shard-plan-5-2 has an unreadable installer-shard-identity.json"
        for fields in ({"run_attempt": "2"}, {"run_attempt": True}, {"run_attempt": 2.0}, {"run_attempt": 0},
                       {"shard": -1}, {"shard": "5"}, {"shards": 0}, {"run_id": FORGE_RUN}, {"commit": ""},
                       {"collection": None}, {"collection": "xyz"}, {"extra": 1}):
            with self.subTest(fields=fields):
                self.assertIn(unreadable, changed(rewrite("plans/installer-shard-plan-5-2", **fields)))
        for content in ("not json\n", "[]\n", "", '{"run_id": \n'):
            with self.subTest(content=content):
                self.assertIn(unreadable, changed(lambda root: (
                    root / "plans/installer-shard-plan-5-2/installer-shard-identity.json").write_text(content)))
        # A superseded plan is still one of the folders: a malformed one refuses the job.
        answer = changed(lambda root: (
            root / "plans/installer-shard-plan-5-1/installer-shard-identity.json").write_text("{}\n"),
            [(shard, 1) for shard in range(12)] + [(5, 2)])
        self.assertIn("installer-shard-plan-5-1 has an unreadable installer-shard-identity.json", answer)
        # The download layouts the script does not accept. One match lands
        # without a folder of its own (the files sit in the folder itself):
        def flat(root):
            for path in sorted((root / "plans").iterdir()):
                if path.name != "installer-shard-plan-5-2":
                    shutil.rmtree(path)
            for path in sorted((root / "plans/installer-shard-plan-5-2").iterdir()):
                path.rename(root / "plans" / path.name)
            (root / "plans/installer-shard-plan-5-2").rmdir()
        answer = changed(flat)
        self.assertIn("plans holds installer-shard-files.txt, installer-shard-identity.json outside a folder: "
                      "one folder per execution is expected", answer)
        self.assertIn("0 shard plans instead of 12", answer)

        # and files one level deeper than the artifact's folder:
        def nested(root):
            folder = root / "plans/installer-shard-plan-5-2"
            (folder / "meta").mkdir()
            for name in ("installer-shard-files.txt", "installer-shard-identity.json"):
                (folder / name).rename(folder / "meta" / name)
        answer = changed(nested)
        self.assertIn("installer-shard-plan-5-2 has no installer-shard-identity.json", answer)
        self.assertIn("11 shard plans instead of 12", answer)

        # The same two layouts of the toolchain folders.
        def flat_toolchains(root):
            for path in sorted((root / "shards").iterdir()):
                if path.name != "installer-toolchain-backend-shard-5-2":
                    shutil.rmtree(path)
            for path in sorted((root / "shards/installer-toolchain-backend-shard-5-2").iterdir()):
                path.rename(root / "shards" / path.name)
            (root / "shards/installer-toolchain-backend-shard-5-2").rmdir()
        answer = changed(flat_toolchains)
        self.assertIn("The shards' toolchain folders are not this run's executions. shards holds "
                      "installer-shard-identity.json, installer-toolchain.json outside a folder", answer)

        def nested_toolchains(root):
            folder = root / "shards/installer-toolchain-backend-shard-5-2"
            (folder / "meta").mkdir()
            for name in ("installer-toolchain.json", "installer-shard-identity.json"):
                (folder / name).rename(folder / "meta" / name)
        self.assertIn("installer-toolchain-backend-shard-5-2 has no installer-shard-identity.json",
                      changed(nested_toolchains))

    def test_the_backend_job_never_skips_the_comparison_with_its_own_run_inside_actions(self):
        """A hosted job has GITHUB_RUN_ID and GITHUB_SHA. Without one of them
        the comparison of the plans with this run would be skipped, so inside
        Actions the script refuses; a shard refuses to write an identity it
        does not know."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)])
        hosted = {"GITHUB_ACTIONS": "true", **self.RUN_ENV}
        answer = self.backend_job(shards, root, hosted)
        self.assertIn("is in exactly one of the 12 taken plans", answer)
        self.assertIn("The 12 executions are of this run and commit, and the shard jobs' result is success.", answer)
        for variable, label in (("GITHUB_RUN_ID", "run id"), ("GITHUB_SHA", "tested commit")):
            for value in (None, ""):
                with self.subTest(variable=variable, value=value):
                    environ = {name: held for name, held in hosted.items() if name != variable}
                    if value is not None:
                        environ[variable] = value
                    answer = self.backend_job(shards, root, environ)
                    self.assertTrue(answer.startswith("REFUSED "), answer)
                    self.assertIn(f"inside Actions without {variable}: this run's {label} is unknown", answer)
        # Outside Actions (a developer's shell) the plans are still compared
        # with each other; there is no run to compare them with.
        answer = self.backend_job(shards, root, {"BACKEND_SHARD_RESULT": "success"})
        self.assertIn("is in exactly one of the 12 taken plans", answer)
        self.assertIn("The 12 executions are of one run and one commit (not compared with this job's own: its run "
                      "id or commit is not in the environment), and the shard jobs' result is success.", answer)
        self.assertNotIn("of this run and commit", answer)
        # One of the two is not enough to say "this run and commit".
        self.assertNotIn("of this run and commit", self.backend_job(
            shards, root, {"BACKEND_SHARD_RESULT": "success", "GITHUB_RUN_ID": str(FORGE_RUN)}))
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        collected = "".join(f"tests/{name}: 1\n" for name in shards.test_files())
        for variable in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SHA"):
            environ = {"GITHUB_ACTIONS": "true", **self.RUN_ENV, "GITHUB_RUN_ATTEMPT": "1"}
            environ[variable] = ""
            with self.subTest(variable=variable), mock.patch.dict(os.environ, environ), \
                    mock.patch.object(shards.subprocess, "run",
                                      return_value=subprocess.CompletedProcess([], 0, collected, "")), \
                    self.assertRaises(SystemExit) as refused:
                shards.main(["0", "12", str(folder / "installer-shard-files.txt")])
            self.assertIn(f"Inside Actions without {variable}", str(refused.exception))
            self.assertEqual(list(folder.iterdir()), [])

    def test_the_backend_job_takes_the_plans_of_one_attempt_when_every_shard_ran_once(self):
        """ALL-ONCE: twelve shards planned and passed in attempt 1."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)])
        answer = self.backend_job(shards, root)
        self.assertIn(f"Every one of {len(shards.tracked_test_files())} test files is in exactly one of the 12 taken plans", answer)
        self.assertIn("attempt 1: shards 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11", answer)
        self.assertNotIn("superseded", answer)
        self.assertEqual(json.loads(answer.splitlines()[-1]), self.SHARD_TOOLCHAIN)
        identity = json.loads((root / "plans/installer-shard-plan-3-1/installer-shard-identity.json").read_text())
        self.assertEqual({key: identity[key] for key in ("run_id", "run_attempt", "commit", "shard", "shards")},
                         {"run_id": str(FORGE_RUN), "run_attempt": 1, "commit": SHA, "shard": 3, "shards": 12})
        self.assertRegex(identity["collection"], r"\A[0-9a-f]{64}\Z")

    def test_the_backend_job_takes_a_retried_shards_plan_from_the_attempt_that_ran_it(self):
        """RETRY-ONE: shard 5 failed in attempt 1 and passed in a retry of
        that one job. The eleven other shards were not rerun: their plans and
        records are attempt 1's, and attempt 2 has only shard 5's."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        others = [(shard, 1) for shard in range(12) if shard != 5]
        # Shard 5's first execution failed before it planned: it left nothing.
        root = self.shard_executions(shards, others + [(5, 2)])
        answer = self.backend_job(shards, root)
        self.assertIn(f"Every one of {len(shards.tracked_test_files())} test files is in exactly one of the 12 taken plans", answer)
        self.assertIn("attempt 1: shards 0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11; attempt 2: shard 5", answer)
        self.assertEqual(json.loads(answer.splitlines()[-1]), self.SHARD_TOOLCHAIN)
        # Or its first execution planned and then failed its tests: that plan
        # is superseded, and it has no toolchain record to take.
        root = self.shard_executions(shards, others + [(5, 2)])
        self.add_executions(shards, root, [(5, 1)], passed=False)
        answer = self.backend_job(shards, root)
        self.assertIn("attempt 2: shard 5", answer)
        self.assertIn("superseded: installer-shard-plan-5-1", answer)
        self.assertEqual(json.loads(answer.splitlines()[-1]), self.SHARD_TOOLCHAIN)

    def test_the_backend_job_takes_the_newest_of_two_executions_of_one_shard(self):
        """DUPLICATE: a shard that passed twice (a rerun of every job, or of a
        job that had passed) is counted once, by its newest execution: the
        run's own job list answers each job by its newest result too. The
        superseded plan is not read for the suite, so a file in it is neither
        missed nor counted twice."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)] + [(5, 2)])
        old = root / "plans/installer-shard-plan-5-1/installer-shard-files.txt"
        old.write_text(old.read_text() + "installer/tests/test_not_in_this_tree.py\n")
        answer = self.backend_job(shards, root)
        self.assertIn(f"Every one of {len(shards.tracked_test_files())} test files is in exactly one of the 12 taken plans", answer)
        self.assertIn("attempt 2: shard 5", answer)
        self.assertIn("superseded: installer-shard-plan-5-1", answer)
        # The newest execution must be the one that passed. One that planned
        # and has no toolchain record did not pass its tests; an older record
        # of the shard is not taken in its place.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)])
        self.add_executions(shards, root, [(5, 2)], passed=False)
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED "), answer)
        self.assertIn("shard 5 (attempt 2)", answer)
        self.assertIn("only after its tests passed", answer)

    def test_the_backend_job_refuses_a_shard_without_a_plan(self):
        """MISSING: a shard with no plan in any attempt."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12) if shard != 7])
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED The taken plans do not hold every test file exactly once."), answer)
        self.assertIn("11 shard plans instead of 12", answer)
        self.assertIn("no plan of shard 7", answer)
        # A retry of shard 5 alone, read as before by the retry's attempt only.
        root = self.shard_executions(shards, [(5, 2)])
        answer = self.backend_job(shards, root)
        self.assertIn("1 shard plans instead of 12", answer)
        self.assertIn("no plan of shard 0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11", answer)

    def test_the_backend_job_refuses_plans_of_different_suites(self):
        """MISMATCH: every plan taken must be of this run, of one tested
        commit and of one collection; the refusal names the plan that is not."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        others = [(shard, 1) for shard in range(12) if shard != 5]
        files = shards.test_files()
        # Another collection: one shard collected one more item in a file
        # whose recorded seconds decide its place, so the twelve lists still
        # hold every file once. In a join of attempts that is refused.
        timed = next(name for name in files if name in shards.recorded_seconds())
        other = "".join(f"tests/{name}: {index % 7 + (2 if name == timed else 1)}\n"
                        for index, name in enumerate(files))
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], collected=other)
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED "), answer)
        self.assertIn("plans of more than one collection: installer-shard-plan-5-2 has ", answer)
        self.assertIn("the other 11 have ", answer)
        self.assertNotIn("in no plan", answer)
        # In one attempt it is not compared, as before this check existed: a
        # dependency published between two shards' installs can change a
        # collected count. The line says so and how many collections there are.
        for attempt in (1, 2):
            root = self.shard_executions(shards, [(shard, attempt) for shard in range(12) if shard != 5])
            self.add_executions(shards, root, [(5, attempt)], collected=other)
            answer = self.backend_job(shards, root)
            self.assertFalse(answer.startswith("REFUSED "), answer)
            self.assertIn("Their collections, installed Python packages and npm lock files were not compared, "
                          f"because all ran in attempt {attempt}: they name 2 collections, 1 set of installed "
                          "Python packages and 1 set of npm lock files.", answer)
        # A collection that moved a file is refused in one attempt too, by
        # the lists themselves: a file in no plan or in two.
        untimed = next(name for name in files if name not in shards.recorded_seconds())
        moved = "".join(f"tests/{name}: {index % 7 + (500 if name == untimed else 1)}\n"
                        for index, name in enumerate(files))
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12) if shard != 5])
        self.add_executions(shards, root, [(5, 1)], collected=moved)
        answer = self.backend_job(shards, root)
        self.assertTrue(answer.startswith("REFUSED The taken plans do not hold every test file exactly once."), answer)
        self.assertRegex(answer, r"in no plan: |in more than one plan: ")
        self.assertNotIn("plans of more than one collection", answer)
        # Another tested commit.
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], GITHUB_SHA=OTHER)
        answer = self.backend_job(shards, root)
        self.assertIn(f"plans of more than one tested commit: installer-shard-plan-5-2 has {OTHER[:12]}", answer)
        self.assertIn(f"not this run's tested commit {SHA[:12]}: installer-shard-plan-5-2", answer)
        # Another run.
        root = self.shard_executions(shards, others)
        self.add_executions(shards, root, [(5, 2)], GITHUB_RUN_ID=str(FORGE_RUN + 1))
        answer = self.backend_job(shards, root)
        self.assertIn(f"plans of more than one run id: installer-shard-plan-5-2 has {FORGE_RUN + 1}", answer)
        self.assertIn(f"not this run's run id {FORGE_RUN}: installer-shard-plan-5-2", answer)
        # Twelve plans that agree with each other and are another run's.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)], GITHUB_RUN_ID=str(FORGE_RUN + 1))
        self.assertIn(f"not this run's run id {FORGE_RUN}: installer-shard-plan-0-1, ", self.backend_job(shards, root))
        # And twelve that agree and are of another commit than this run tests.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)], GITHUB_SHA=OTHER)
        answer = self.backend_job(shards, root)
        self.assertIn(f"not this run's tested commit {SHA[:12]}: installer-shard-plan-0-1, ", answer)
        self.assertNotIn("plans of more than one", answer)
        # A plan is known by its own record, never by its folder's name alone.
        root = self.shard_executions(shards, others + [(5, 2)])
        (root / "plans/installer-shard-plan-5-2").rename(root / "plans/installer-shard-plan-5-3")
        self.assertIn("installer-shard-plan-5-3 says it is shard 5 of attempt 2", self.backend_job(shards, root))
        root = self.shard_executions(shards, others + [(5, 2)])
        (root / "plans/installer-shard-plan-5-2/installer-shard-identity.json").unlink()
        answer = self.backend_job(shards, root)
        self.assertIn("installer-shard-plan-5-2 has no installer-shard-identity.json", answer)
        self.assertIn("no plan of shard 5", answer)
        root = self.shard_executions(shards, others + [(5, 2)])
        (root / "plans/installer-shard-plan-5-2/installer-shard-identity.json").write_text("{}\n")
        self.assertIn("installer-shard-plan-5-2 has an unreadable installer-shard-identity.json",
                      self.backend_job(shards, root))

    def test_the_backend_job_binds_the_toolchains_of_the_executions_it_took(self):
        """The toolchain file taken for a shard is the one whose identity is
        the taken plan's; all twelve must say the same versions; and every
        folder among the toolchains must be an execution that planned in this
        run, as the inline script this replaced refused any count but twelve."""
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        others = [(shard, 1) for shard in range(12) if shard != 5]
        root = self.shard_executions(shards, others + [(5, 2)])
        (root / "shards/installer-toolchain-backend-shard-3-1/installer-toolchain.json").write_text(
            json.dumps({**self.SHARD_TOOLCHAIN, "python": "Python 3.12.12"}) + "\n")
        # The refusal names each kind with the shards that wrote it.
        self.assertEqual(
            self.backend_job(shards, root),
            "REFUSED Expected 12 identical shard toolchains, found 12 records of 2 kinds: "
            + json.dumps(self.SHARD_TOOLCHAIN) + " on shards 0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11; "
            + json.dumps({**self.SHARD_TOOLCHAIN, "python": "Python 3.12.12"}) + " on shards 3.")
        # Three shards that set up another Node: the kinds stand in the order of their first shard.
        root = self.shard_executions(shards, others + [(5, 2)])
        for shard in (4, 10, 11):
            (root / f"shards/installer-toolchain-backend-shard-{shard}-1/installer-toolchain.json").write_text(
                json.dumps({**self.SHARD_TOOLCHAIN, "node": "v22.22.1"}) + "\n")
        self.assertEqual(
            self.backend_job(shards, root),
            "REFUSED Expected 12 identical shard toolchains, found 12 records of 2 kinds: "
            + json.dumps(self.SHARD_TOOLCHAIN) + " on shards 0, 1, 2, 3, 5, 6, 7, 8, 9; "
            + json.dumps({**self.SHARD_TOOLCHAIN, "node": "v22.22.1"}) + " on shards 4, 10, 11.")

        def refused(change, executions=None):
            root = self.shard_executions(shards, executions or others + [(5, 2)])
            change(root)
            answer = self.backend_job(shards, root)
            self.assertTrue(answer.startswith("REFUSED "), answer)
            return answer

        records = "shards/installer-toolchain-backend-shard-"
        # The file of the execution that planned is the only one that counts.
        self.assertIn("No toolchain file of the execution that planned: shard 3 (attempt 1). A shard writes it "
                      "only after its tests passed.", refused(lambda root: shutil.rmtree(root / f"{records}3-1")))
        # A folder that is not one execution's is refused, never passed over.
        self.assertIn("installer-toolchain-backend-shard-3-1 has no installer-toolchain.json",
                      refused(lambda root: (root / f"{records}3-1/installer-toolchain.json").unlink()))
        self.assertIn("installer-toolchain-backend-shard-3-1 has no installer-shard-identity.json",
                      refused(lambda root: (root / f"{records}3-1/installer-shard-identity.json").unlink()))
        self.assertIn("installer-toolchain-backend-shard-3-1 has an unreadable installer-shard-identity.json",
                      refused(lambda root: (root / f"{records}3-1/installer-shard-identity.json").write_text("{")))
        # A toolchain file that is not the two versions is unreadable, also
        # when all twelve were to say the same.
        for content in ("not json", "[]", '{"python": "Python 3.12.13"}', '{"python": "Python 3.12.13", "node": ""}',
                        '{"python": "Python 3.12.13", "node": 22}',
                        '{"python": "Python 3.12.13", "node": "v22.22.2", "pip": "25.0"}'):
            with self.subTest(content=content):
                self.assertIn("installer-toolchain-backend-shard-3-1 has an unreadable installer-toolchain.json",
                              refused(lambda root: (root / f"{records}3-1/installer-toolchain.json").write_text(content)))

        def all_unreadable(root):
            for path in sorted((root / "shards").iterdir()):
                (path / "installer-toolchain.json").write_text("{}\n")
        self.assertIn("installer-toolchain-backend-shard-0-1 has an unreadable installer-toolchain.json",
                      refused(all_unreadable))
        # A folder that carries another execution's identity: its name says so.
        self.assertIn("installer-toolchain-backend-shard-5-2 says it is shard 4 of attempt 1", refused(
            lambda root: shutil.copy(root / "plans/installer-shard-plan-4-1/installer-shard-identity.json",
                                     root / f"{records}5-2/installer-shard-identity.json")))
        # One file per taken plan: a second folder with a taken plan's identity
        # cannot have that execution's name.
        self.assertIn("installer-toolchain-backend-shard-4-9 says it is shard 4 of attempt 1", refused(
            lambda root: shutil.copytree(root / f"{records}4-1", root / f"{records}4-9")))

        # A thirteenth folder of an execution that never planned in this run.
        def stray(root):
            folder = root / f"{records}5-7"
            folder.mkdir()
            identity = json.loads((root / "plans/installer-shard-plan-5-2/installer-shard-identity.json").read_text())
            (folder / "installer-shard-identity.json").write_text(json.dumps({**identity, "run_attempt": 7}) + "\n")
            (folder / "installer-toolchain.json").write_text(json.dumps(self.SHARD_TOOLCHAIN) + "\n")
        self.assertIn("The shards' toolchain folders are not this run's executions. "
                      "installer-toolchain-backend-shard-5-7 is of no plan of this run", refused(stray))
        # The file of a superseded execution that had passed is one of this
        # run's executions: it is not taken and it refuses nothing.
        root = self.shard_executions(shards, [(shard, 1) for shard in range(12)] + [(5, 2)])
        self.assertTrue((root / f"{records}5-1/installer-toolchain.json").is_file())
        (root / f"{records}5-1/installer-toolchain.json").write_text('{"python": "Python 2.7.18", "node": "v8.0.0"}\n')
        answer = self.backend_job(shards, root)
        self.assertIn("Not counted, superseded: installer-shard-plan-5-1.", answer)
        self.assertEqual(json.loads(answer.splitlines()[-1]), self.SHARD_TOOLCHAIN)
        # Through the command line, as the workflow calls it.
        root = self.shard_executions(shards, others + [(5, 2)])
        with mock.patch.dict(os.environ, self.RUN_ENV), contextlib.redirect_stdout(io.StringIO()) as printed:
            shards.main(["toolchain", "12", str(root / "plans"), str(root / "shards")])
        self.assertEqual(json.loads(printed.getvalue()), self.SHARD_TOOLCHAIN)

    def test_the_shard_plan_runs_every_file_exactly_once_and_balances_them(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        files = shards.test_files()
        self.assertGreater(len(files), 100)
        weighted = {name: float((index * 37) % 101) for index, name in enumerate(files)}
        plan = shards.plan(weighted, 12)
        ran = [name for mine in plan for name in mine]
        self.assertEqual(sorted(ran), files)
        loads = [sum(weighted[name] for name in mine) for mine in plan]
        self.assertLessEqual(max(loads) - min(loads), max(weighted.values()))
        self.assertEqual(shards.plan(weighted, 12), plan)

    def test_weights_use_recorded_seconds_and_fall_back_to_items_at_the_median_rate(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        counts = {"test_a.py": 10, "test_b.py": 4, "test_c.py": 6, "test_new.py": 3, "test_empty.py": 0}
        recorded = {"test_a.py": 20.0, "test_b.py": 40.0, "test_c.py": 6.0, "test_gone.py": 99.0}
        # Median recorded rate: 2 s per item, from 2, 10 and 1 s per item.
        weighted = shards.weights(counts, recorded)
        self.assertEqual(weighted, {"test_a.py": 20.0, "test_b.py": 40.0, "test_c.py": 6.0, "test_new.py": 6.0,
                                    "test_empty.py": 0.0})
        self.assertEqual(shards.weights({"test_x.py": 5}, {}), {"test_x.py": 5.0})
        # Heaviest first, each file goes to the shard with the least load so far.
        self.assertEqual(shards.plan(weighted, 2),
                         [["test_b.py"], ["test_a.py", "test_c.py", "test_empty.py", "test_new.py"]])
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        (folder / "seconds.json").write_text('{"test_a.py": "slow"}')
        with self.assertRaises(SystemExit):
            shards.recorded_seconds(folder / "seconds.json")
        junit = folder / "junit.xml"
        junit.write_text('<testsuites><testsuite>'
                         '<testcase classname="tests.test_a" name="one" time="1.25"/>'
                         '<testcase classname="tests.test_a" name="two" time="2"/>'
                         '<testcase classname="tests.test_b" name="one" time="0.5"/>'
                         '<testcase classname="tests.test_b.ContractTests" name="two" time="1"/>'
                         '</testsuite></testsuites>')
        shards.record([junit], folder / "seconds.json")
        self.assertEqual(json.loads((folder / "seconds.json").read_text()), {"test_a.py": 3.2, "test_b.py": 1.5})
        committed = shards.recorded_seconds()
        self.assertGreater(len(committed), 100)
        self.assertTrue(all(re.fullmatch(r"test_[A-Za-z0-9_]+\.py", name) for name in committed))

    def test_the_gate_check_fails_unless_the_shards_ran_every_file_once(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        files = shards.test_files()
        output = "".join(f"tests/{name}: {index % 7 + 1}\n" for index, name in enumerate(files))
        plans = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, plans)
        for shard in range(12):
            folder = plans / f"installer-shard-plan-{shard}-1"
            folder.mkdir()
            with mock.patch.dict(os.environ, {**self.RUN_ENV, "GITHUB_RUN_ATTEMPT": "1"}), \
                    mock.patch.object(shards.subprocess, "run",
                                      return_value=subprocess.CompletedProcess([], 0, output, "")):
                shards.main([str(shard), "12", str(folder / "installer-shard-files.txt")])
        with mock.patch.dict(os.environ, self.RUN_ENV), contextlib.redirect_stdout(io.StringIO()) as printed:
            shards.main(["verify", "12", str(plans)])
        self.assertIn(f"Every one of {len(shards.tracked_test_files())} test files is in exactly one of the 12 taken plans", printed.getvalue())
        self.assertEqual(shards.tracked_test_files(), files)

        def refused(change):
            copy = Path(tempfile.mkdtemp())
            self.addCleanup(shutil.rmtree, copy)
            shutil.copytree(plans, copy, dirs_exist_ok=True)
            change(copy)
            with self.assertRaises(SystemExit) as refusal:
                shards.verify(12, copy, environ=self.RUN_ENV)
            return str(refusal.exception)

        def edit(name, shard, transform):
            def change(copy):
                path = copy / f"installer-shard-plan-{shard}-1" / name
                path.write_text(transform(path.read_text()))
            return change

        first = lambda text: text.splitlines(keepends=True)[0]
        dropped = refused(edit("installer-shard-files.txt", 3, lambda text: "".join(text.splitlines(keepends=True)[1:])))
        self.assertIn("in no plan", dropped)
        self.assertIn(first((plans / "installer-shard-plan-3-1/installer-shard-files.txt").read_text()).strip()
                      .removeprefix("installer/tests/"), dropped)
        twice = (plans / "installer-shard-plan-4-1/installer-shard-files.txt").read_text()
        self.assertIn("in more than one plan", refused(edit("installer-shard-files.txt", 5, lambda text: text + first(twice))))
        self.assertIn("in a plan but not expected", refused(edit("installer-shard-files.txt", 6,
            lambda text: text + "installer/tests/test_not_in_this_tree.py\n")))
        self.assertIn("has no installer-shard-files.txt", refused(
            lambda copy: (copy / "installer-shard-plan-2-1" / "installer-shard-files.txt").unlink()))
        self.assertIn("11 shard plans instead of 12", refused(lambda copy: shutil.rmtree(copy / "installer-shard-plan-7-1")))
        # A test file at any depth counts: one in a subdirectory is in no plan.
        with self.assertRaises(SystemExit) as hidden:
            shards.verify(12, plans, files + ["test_nested/test_hidden.py"], environ=self.RUN_ENV)
        self.assertIn("in no plan: test_nested/test_hidden.py", str(hidden.exception))

    def test_a_collected_file_no_shard_can_place_fails_every_shard(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        files = shards.test_files()
        nested = subprocess.CompletedProcess([], 0, f"tests/{files[0]}: 3\ntests/sub/test_nested.py: 2\n", "")
        with mock.patch.object(shards.subprocess, "run", return_value=nested), self.assertRaises(SystemExit) as refused:
            shards.main(["0", "12", str(folder / "files.txt")])
        self.assertIn("tests/sub/test_nested.py: 2", str(refused.exception))
        self.assertFalse((folder / "files.txt").exists())

    def test_a_failed_collection_runs_no_shard(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        failed = subprocess.CompletedProcess([], 2, "ERROR tests/test_broken.py\n", "")
        with mock.patch.object(shards.subprocess, "run", return_value=failed), \
                contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as refused:
            shards.main(["0", "12", str(folder / "files.txt")])
        self.assertIn("collection failed (exit 2)", str(refused.exception))
        self.assertFalse((folder / "files.txt").exists())
        listed = subprocess.CompletedProcess([], 0, "tests/test_unknown_elsewhere.py: 3\n", "")
        with mock.patch.object(shards.subprocess, "run", return_value=listed), self.assertRaises(SystemExit):
            shards.main(["0", "12", str(folder / "files.txt")])

    def test_the_shards_run_every_test_file_once(self):
        shards = load("installer_shards", ROOT / "installer/tests/installer_shards.py")
        files = shards.test_files()
        output = "".join(f"tests/{name}: {index % 7 + 1}\n" for index, name in enumerate(files))
        folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, folder)
        seen = []
        for shard in range(12):
            with mock.patch.object(shards.subprocess, "run",
                                   return_value=subprocess.CompletedProcess([], 0, output, "")):
                shards.main([str(shard), "12", str(folder / "files.txt")])
            mine = (folder / "files.txt").read_text().splitlines()
            self.assertTrue(all(line.startswith("installer/tests/test_") for line in mine))
            seen += mine
        self.assertEqual(sorted(seen), [f"installer/tests/{name}" for name in files])
        with self.assertRaises(SystemExit):
            shards.main(["0", "12", str(folder / "files.txt"), str(folder / "startup.txt")])

    def test_single_line_run_values_stay_plain_yaml_scalars(self):
        """A plain scalar cannot hold ": " or " #", nor start with a YAML
        indicator: forge.yml once carried a printf of JSON that way and no
        longer parsed. Multi-line scripts use a block scalar."""
        for path in (WORKFLOW, FORGE_CI):
            for line in text(path).splitlines():
                match = re.match(r"\s*(?:- )?run: (.*)$", line)
                if not match or match.group(1) in ("|", "|-", ">", ">-"):
                    continue
                value = match.group(1)
                self.assertNotIn(": ", value, f"{path.name}: {line}")
                self.assertNotIn(" #", value, f"{path.name}: {line}")
                self.assertFalse(value[:1] in "'\"{[&*!|>%@`", f"{path.name}: {line}")

    @unittest.skipUnless(importlib.util.find_spec("yaml"), "PyYAML is not installed")
    def test_the_forge_workflows_parse_as_yaml(self):
        import yaml

        release = yaml.safe_load(text(WORKFLOW))
        self.assertEqual(sorted(release["jobs"]), sorted(JOBS))
        forge_ci = yaml.safe_load(text(FORGE_CI))
        # The jobs that ran the tests record their own versions; the backend
        # job binds the shards' (see the shard test above).
        for job in ("frontend", "backend-shard"):
            steps = {step.get("name"): step for step in forge_ci["jobs"][job]["steps"]}
            self.assertEqual(steps["Record the toolchain"]["run"],
                             "printf '{\"python\": \"%s\", \"node\": \"%s\"}\\n' \"$(python3 --version 2>&1)\" "
                             "\"$(node --version)\" > installer-toolchain.json\n")

    @unittest.skipUnless(importlib.util.find_spec("yaml"), "PyYAML is not installed")
    def test_forge_pull_request_paths_and_the_release_binding_agree(self):
        """The PR suite covers the release inputs except the operator guide.
        Dispatch evidence still binds the entire installer tree."""
        import yaml

        workflow = yaml.safe_load(text(FORGE_CI))
        # Repository paths on both sides: the root workflow names Meta's paths
        # under meta/ and itself by its root path, as the release's evidence does.
        paths = workflow.get("on", workflow.get(True))["pull_request"]["paths"]
        guide = "meta/installer/release/COLONY-RELEASE.md"
        self.assertEqual([path for path in paths if path.startswith("!") or path == "meta/installer/**"],
                         ["meta/installer/**", "!" + guide])
        self.assertIn("meta/installer", forge.EVIDENCE_TREES)
        self.assertNotIn(guide, forge.EVIDENCE_FILES)
        paths.remove("!" + guide)
        self.assertIn(forge.INSTALLER_CI, paths)
        trees = {path[:-3] for path in paths if path.endswith("/**")}
        unbound = [path for path in paths if not (path.endswith("/**") and path[:-3] in forge.EVIDENCE_TREES)
                   and path not in forge.EVIDENCE_FILES and path not in FORGE_PATHS_NOT_BOUND]
        self.assertEqual(unbound, [])
        self.assertLessEqual(set(forge.EVIDENCE_TREES), trees)
        unselected = [path for path in forge.EVIDENCE_FILES
                      if path not in paths and not any(path.startswith(f"{tree}/") for tree in trees)]
        self.assertEqual(unselected, [])

    def test_the_guide_says_a_partial_rerun_is_not_evidence(self):
        guide = (ROOT / "installer/RELEASING.md").read_text()
        self.assertIn("A rerun of only the\nfailed jobs", guide)
        self.assertIn("rerun all jobs, when the run must count", guide)

    def test_ci_runs_these_tests_and_meta_release_stays_separate(self):
        self.assertIn("      - run: python3 scripts/test_installer_release.py\n", META_CI.read_text())
        self.assertNotIn("forge", META_RELEASE.read_text().lower())
        self.assertNotIn("forge", (ROOT / "scripts/release-candidate.py").read_text().lower())

    def test_the_ci_gate_and_collection_start_after_every_package_leg(self):
        """GUARD: a job that needs the build_package matrix starts only after
        every leg finished, and sees success only when every leg succeeded.
        collect re-reads the artifact listing while a package name is missing,
        which is a listing that has not caught up only if no leg still runs."""
        self.assertIn("      matrix: ${{ fromJSON(needs.resolve.outputs.matrix) }}\n", job_block("build_package"))
        self.assertIn("build_package", job_needs("require_ci_green"))
        self.assertIn("needs.build_package.result == 'success'", job_condition("require_ci_green"))
        self.assertTrue({"build_package", "require_ci_green"} <= set(job_needs("collect")))
        self.assertIn("needs.build_package.result == 'success'", job_condition("collect"))
        self.assertIn("needs.require_ci_green.result == 'success'", job_condition("collect"))
        for publishable in ("true", "false"):
            for result in ("failure", "cancelled", "skipped"):
                current = context(publishable=publishable, build_package=result)
                for job in ("require_ci_green", "collect"):
                    self.assertFalse(release_tests.evaluate_condition(job_condition(job), **current),
                                     (job, publishable, result))


class WorkflowGraphTests(unittest.TestCase):
    def test_every_job_after_resolve_sets_its_own_status_check(self):
        for job in JOBS[1:]:
            self.assertTrue(job_condition(job).startswith("!cancelled() &&"), job)
        self.assertEqual(job_needs("build_package"), ["resolve"])
        self.assertEqual(job_needs("require_ci_green"), ["resolve", "build_package"])
        self.assertEqual(job_needs("collect"), ["resolve", "build_package", "require_ci_green"])
        self.assertEqual(job_needs("publish"), ["resolve"])

    def test_a_main_candidate_binds_only_after_exact_main_ci(self):
        self.assertEqual(outcomes(), {"resolve": "success", "build_package": "success",
                                      "require_ci_green": "success", "collect": "success", "publish": "skipped"})
        refused = outcomes(failures={"require_ci_green": "failure"})
        self.assertEqual(refused["collect"], "skipped")

    def test_a_branch_dry_run_binds_without_the_main_ci_gate(self):
        self.assertEqual(outcomes(publishable="false"), {
            "resolve": "success", "build_package": "success", "require_ci_green": "skipped",
            "collect": "success", "publish": "skipped"})

    def test_a_failed_build_binds_nothing(self):
        for publishable in ("true", "false"):
            results = outcomes(publishable=publishable, failures={"build_package": "failure"})
            self.assertEqual((results["require_ci_green"], results["collect"]), ("skipped", "skipped"))

    def test_publish_mode_builds_nothing(self):
        self.assertEqual(outcomes(mode="publish", publishable="false"), {
            "resolve": "success", "build_package": "skipped", "require_ci_green": "skipped",
            "collect": "skipped", "publish": "success"})

    def test_a_cancelled_run_starts_nothing_after_resolve(self):
        results = outcomes(run_cancelled=True)
        self.assertEqual({job for job, result in results.items() if result != "skipped"}, {"resolve"})

    def test_a_main_candidate_never_binds_with_a_skipped_gate(self):
        current = context(require_ci_green="skipped")
        self.assertFalse(release_tests.evaluate_condition(job_condition("collect"), **current))


# The targets the committed inputs pin: a target without pins is not built, so these are the
# packages this release builds.
COMMITTED_TARGETS = ("linux-x86_64",)  # macOS arm64 follows in Forge 0.3.2


class InputsTests(unittest.TestCase):
    def test_the_committed_inputs_file_is_valid(self):
        value = forge.validate_inputs(json.loads((ROOT / forge.INPUTS).read_text()))
        skeleton = json.loads((ROOT / forge.INPUTS_DIR / "forge-release-inputs.skeleton.json").read_text())
        # The Guide is the skeleton's published release, and the inputs pin exactly the targets
        # this release builds.
        self.assertEqual(value["guide"], skeleton["guide"])
        self.assertEqual(sorted(value["targets"]), sorted(COMMITTED_TARGETS))
        # Every committed input file is the file its pin names.
        for target, entry in value["targets"].items():
            for name, pinned in entry["files"].items():
                if "path" in pinned:
                    with self.subTest(target=target, name=name):
                        data = (ROOT / pinned["path"]).read_bytes()
                        self.assertEqual((len(data), sha256(data)), (pinned["size"], pinned["sha256"]))

    def test_a_partially_pinned_target_is_refused(self):
        committed = json.loads((ROOT / forge.INPUTS).read_text())
        guide = next(iter(committed["targets"].values()))
        # A target that holds only its guide gateway and client, as the skeleton does before the
        # owner's selection, is refused, whichever target it is.
        for target in forge.TARGETS:
            with self.subTest(target=target, partial="guide gateway and client only"):
                value = copy.deepcopy(committed)
                value["targets"][target] = {"files": {name: guide["files"][name]
                                                      for name in (guide["gateway"], guide["guide_sdk"])},
                                            "gateway": guide["gateway"], "guide_sdk": guide["guide_sdk"],
                                            "selection": None, "paths": None}
                with self.assertRaisesRegex(forge.ProtocolError, "owner's product selection"):
                    forge.validate_inputs(value)
        # A committed target that loses any pin its selection, its gateways, its guide client or
        # its native programs name is refused.
        for target, entry in committed["targets"].items():
            paths = entry["paths"]
            named = [paths[key] for key in paths if key not in ("artifact_root", "dependency_wheels")]
            named += paths["dependency_wheels"] + [entry["gateway"], entry["guide_sdk"]]
            named += [entry["ordinary_gateway"]] if "ordinary_gateway" in entry else []
            named += [name for pins in entry.get("native_programs", {}).values() for name in pins.values()]
            for name in named:
                with self.subTest(target=target, missing=name):
                    value = copy.deepcopy(committed)
                    del value["targets"][target]["files"][name]
                    with self.assertRaises(forge.ProtocolError):
                        forge.validate_inputs(value)

    def test_the_guide_skeleton_is_refused_until_every_pending_value_is_filled(self):
        skeleton = json.loads((ROOT / forge.INPUTS_DIR / "forge-release-inputs.skeleton.json").read_text())
        guide = skeleton["guide"]
        selected = guide["version"]
        # Meta and Core of the Guide's release share its version and its release commit.
        self.assertEqual((guide["core_version"], guide["core_source"]), (selected, guide["meta_source"]))
        self.assertTrue(re.fullmatch("[0-9a-f]{40}", guide["meta_source"]))
        self.assertEqual(list(skeleton["targets"]), ["linux-x86_64"])
        entry = skeleton["targets"]["linux-x86_64"]
        self.assertEqual((sorted(entry["files"]), entry["selection"], entry["paths"]),
                         (sorted([entry["gateway"], entry["guide_sdk"]]), None, None))
        # The Guide's gateway and client are that release's own assets: the monorepo's
        # rpc_gateway archive and the meerkat-meta wheel on PyPI.
        self.assertEqual(entry["files"][entry["gateway"]]["url"], guide_url(version=selected))
        self.assertTrue(entry["files"][entry["guide_sdk"]]["url"].startswith(forge.PYPI_FILES))
        self.assertTrue(entry["files"][entry["guide_sdk"]]["url"].endswith(f"/meerkat_meta-{selected}-py3-none-any.whl"))
        # Only the product owner's selection, its paths and their files are pending.
        with self.assertRaisesRegex(forge.ProtocolError, "owner's product selection"):
            forge.validate_inputs(skeleton)
        # With a fixture owner selection, every value the skeleton already holds is valid.
        product = target_inputs()
        filled = copy.deepcopy(skeleton)
        target = filled["targets"]["linux-x86_64"]
        target["files"].update({name: pin for name, pin in product["files"].items()
                                if name not in (product["gateway"], product["guide_sdk"])})
        target.update(selection=product["selection"], paths=product["paths"])
        forge.validate_inputs(filled)

        def pinned_value(name, key):
            return lambda value: value["targets"]["linux-x86_64"]["files"][name].__setitem__(key, None)

        pending = {
            "meta source": lambda value: value["guide"].__setitem__("meta_source", None),
            "core source": lambda value: value["guide"].__setitem__("core_source", None),
            "selection": lambda value: value["targets"]["linux-x86_64"].__setitem__("selection", None),
            "paths": lambda value: value["targets"]["linux-x86_64"].__setitem__("paths", None),
            "product files": lambda value: value["targets"]["linux-x86_64"].__setitem__(
                "files", {name: value["targets"]["linux-x86_64"]["files"][name]
                          for name in (entry["gateway"], entry["guide_sdk"])}),
            **{f"gateway {key}": pinned_value(entry["gateway"], key)
               for key in ("archive_size", "archive_sha256", "size", "sha256")},
            **{f"guide client {key}": pinned_value(entry["guide_sdk"], key) for key in ("size", "sha256")},
        }
        for label, reset in pending.items():
            with self.subTest(label):
                value = copy.deepcopy(filled)
                reset(value)
                with self.assertRaises(forge.ProtocolError):
                    forge.validate_inputs(value)

    def test_the_guide_runs_one_monorepo_meta_release(self):
        """The Guide's gateway is its Meta release's rpc_gateway asset from the monorepo,
        for the target's own triple, and its client that release's meerkat-meta wheel on
        PyPI. Meta and Core are one release: one version and one release commit."""
        standalone = ("https://github.com/lukacf/meerkat-meta/releases/download/v0.9.0/"
                      "meta-rpc-gateway-0.9.0-x86_64-unknown-linux-gnu.tar.gz")
        gateway = "guide gateway must be the Meta 0.9.0 rpc_gateway release asset for linux-x86_64"
        for label, url in (("standalone repository", standalone), ("another release", guide_url(version="0.9.1")),
                           ("another target", guide_url("macos-arm64"))):
            with self.subTest(label):
                self.refused(lambda entry, _, url=url: entry["files"]["guide/rpc_gateway"].__setitem__("url", url),
                             gateway)
        self.refused(lambda entry, _: entry["files"]["guide/rpc_gateway"].__setitem__("member", "meta_gateway"),
                     gateway)
        client = "guide_sdk must be the published meerkat-meta 0.9.0 wheel"
        for label, url in (("another release", GUIDE_WHEEL_URL.replace("0.9.0", "0.9.1")),
                           ("a release asset", f"https://github.com/lukacf/meerkat/releases/download/meta-v0.9.0/"
                                               f"meerkat_meta-0.9.0-py3-none-any.whl")):
            with self.subTest(label):
                self.refused(lambda entry, _, url=url: entry["files"][GUIDE_WHEEL_NAME].__setitem__("url", url), client)
        self.refused(lambda entry, _: entry.__setitem__("guide_sdk", "guide/rpc_gateway"), client)
        self.refused(lambda entry, _: entry.__setitem__("guide_sdk", "guide/missing.whl"), "guide_sdk must be a pinned input")
        self.refused(lambda entry, _: entry.pop("guide_sdk"), "fields")
        self.refused(lambda entry, _: entry.__setitem__("guide_sdk", "product/meta.whl"), "outside the product root")
        one_release = "Meta and Core must be one release"
        self.refused(lambda _, value: value["guide"].__setitem__("core_version", "0.9.1"), one_release)
        self.refused(lambda _, value: value["guide"].__setitem__("core_source", "d" * 40), one_release)
        for target in forge.TARGETS:
            with self.subTest(target=target):
                forge.validate_inputs(inputs((target,)))

    def test_a_complete_target_is_valid(self):
        forge.validate_inputs(inputs(("linux-x86_64", "macos-arm64")))

    def refused(self, mutate, message):
        value = inputs()
        mutate(value["targets"]["linux-x86_64"], value)
        with self.assertRaisesRegex(forge.ProtocolError, message):
            forge.validate_inputs(value)

    def test_unsafe_names_and_sources_are_refused(self):
        def rename(name):
            return lambda entry, _: entry["files"].__setitem__(name, entry["files"].pop("product/catalog.json"))
        self.refused(rename("../catalog.json"), "unsafe")
        self.refused(rename("/catalog.json"), "unsafe")
        self.refused(rename("product/.catalog.json"), "unsafe")
        for url in ("https://example.com/x", "http://github.com/lukacf/meerkat-meta/releases/download/x",
                    URL + "x?y", URL + "x#sha256=1", URL + "../x", "https://github.com/lukacf/other-repository/x"):
            self.refused(lambda entry, _, url=url: entry["files"]["product/catalog.json"].__setitem__("url", url),
                         "allowlisted")
        self.refused(lambda entry, _: entry["files"]["product/assembly.json"].__setitem__("path", "installer/x.json"),
                     "must live under")
        self.refused(lambda entry, _: entry["files"]["guide/rpc_gateway"].__setitem__("url", URL + "x.zip"),
                     "tar.gz")

    def test_pins_must_be_exact(self):
        self.refused(lambda entry, _: entry["files"]["product/meta.whl"].__setitem__("size", 0), "positive")
        self.refused(lambda entry, _: entry["files"]["product/meta.whl"].__setitem__("sha256", "A" * 64), "SHA-256")
        self.refused(lambda entry, _: entry["files"]["product/meta.whl"].__setitem__("extra", 1), "fields")
        self.refused(lambda entry, _: entry.__setitem__("gateway", "guide/missing"), "gateway")
        self.refused(lambda entry, _: entry.__setitem__("gateway", "product/meta.whl"), "outside the product root")

    def test_the_selection_and_its_pins_must_agree(self):
        self.refused(lambda entry, _: entry["selection"].__setitem__("target", "macos-arm64"), "selection")
        self.refused(lambda entry, _: entry["selection"]["model_catalog"].__setitem__("sha256", "f" * 64),
                     "model_catalog differs")
        self.refused(lambda entry, _: entry["selection"]["dependency_wheels"][0].__setitem__("size", 1),
                     "dependency wheel differs")
        self.refused(lambda entry, _: entry["paths"].__setitem__("model_catalog", "guide/rpc_gateway"),
                     "not a pinned input under its artifact root")
        self.refused(lambda entry, _: entry["paths"].__setitem__("dependency_wheels", []), "dependency wheels")
        self.refused(lambda entry, _: entry["paths"].pop("source_manifest"), "paths fields")
        self.refused(lambda _, value: value["targets"].__setitem__("windows-x86_64", {}), "unknown Forge target")
        self.refused(lambda _, value: value["guide"].__setitem__("meta_source", "c" * 39), "guide")


    def test_an_ordinary_gateway_is_the_selected_meta_rpc_gateway_release(self):
        for version in ("0.9.4", "0.9.5"):
            with self.subTest(version=version):
                value = inputs(("linux-x86_64", "macos-arm64"))
                for entry in value["targets"].values():
                    with_ordinary(entry, version=version)
                    entry["selection"]["meta"]["version"] = version
                forge.validate_inputs(value)
                value["targets"]["linux-x86_64"]["selection"]["meta"]["version"] = "0.9.3"
                with self.assertRaisesRegex(forge.ProtocolError, "ordinary gateway must be the Meta 0.9.3"):
                    forge.validate_inputs(value)
        message = "ordinary gateway must be the Meta 0.9.4 rpc_gateway release asset for linux-x86_64"
        self.refused(lambda entry, _: with_ordinary(entry, version="0.9.3"), message)
        self.refused(lambda entry, _: with_ordinary(entry, triple="aarch64-apple-darwin"), message)
        self.refused(lambda entry, _: with_ordinary(entry)["files"]["ordinary/rpc_gateway"].__setitem__(
            "member", "meta_gateway"), message)
        self.refused(lambda entry, _: with_ordinary(entry)["selection"].__setitem__("meta", {}), "ordinary gateway")
        separate = "separate pinned input outside the product root"
        self.refused(lambda entry, _: with_ordinary(entry).__setitem__("ordinary_gateway", "guide/rpc_gateway"),
                     separate)
        self.refused(lambda entry, _: with_ordinary(entry).__setitem__("ordinary_gateway", "ordinary/missing"),
                     separate)
        self.refused(lambda entry, _: with_ordinary(entry, name="product/rpc_gateway"), separate)

    def test_an_ordinary_gateway_from_the_monorepo_release_is_accepted(self):
        """Meta releases from the monorepo under meta-v tags; releases made
        before it stay in the standalone repository under v tags. Either
        names the selected version's asset; another repository or tag form
        does not."""
        asset = "meta-rpc-gateway-0.9.4-x86_64-unknown-linux-gnu.tar.gz"

        def pointed(url):
            def mutate(entry, _):
                with_ordinary(entry)["files"]["ordinary/rpc_gateway"]["url"] = url
            return mutate

        value = inputs()
        pointed(f"https://github.com/lukacf/meerkat/releases/download/meta-v0.9.4/{asset}")(
            value["targets"]["linux-x86_64"], value)
        forge.validate_inputs(value)
        message = "ordinary gateway must be the Meta 0.9.4 rpc_gateway release asset for linux-x86_64"
        self.refused(pointed(f"https://github.com/lukacf/meerkat/releases/download/v0.9.4/{asset}"), message)
        self.refused(pointed(f"https://github.com/lukacf/meerkat-meta/releases/download/meta-v0.9.4/{asset}"), message)
        self.refused(pointed(f"https://github.com/lukacf/meerkat-connect/releases/download/v0.9.4/{asset}"), message)


class ResolveTests(unittest.TestCase):
    def resolve(self, directory, head, **env):
        output = directory / f"output-{uuid.uuid4().hex}"
        values = {"GITHUB_SHA": head, "GITHUB_WORKFLOW_SHA": head, "RELEASE_MODE": "candidate", "SOURCE_SHA": head,
                  "ARTIFACT_SELECTION": "", "CANDIDATE_REVIEW": "", "CANDIDATE_REVIEW_SHA256": "",
                  "GITHUB_OUTPUT": str(output)}
        values.update(env)
        with environment(**values), working_directory(directory), contextlib.redirect_stdout(io.StringIO()):
            forge.resolve()
        return read_outputs(output)

    def test_a_main_candidate_is_publishable_and_a_branch_one_is_not(self):
        with fixture_directory() as directory:
            head = git_fixture(directory)
            main = self.resolve(directory, head)
            self.assertEqual((main["mode"], main["sha"], main["version"], main["tag"], main["publishable"]),
                             ("candidate", head, VERSION, TAG, "true"))
            self.assertEqual(json.loads(main["matrix"]), {"include": [{"target": "linux-x86_64"}]})
            branch = self.resolve(directory, head, GITHUB_REF="refs/heads/ci/forge-dry-run")
            self.assertEqual(branch["publishable"], "false")

    def test_candidate_refusals(self):
        with fixture_directory() as directory:
            head = git_fixture(directory)
            for env, message in (({"GITHUB_EVENT_NAME": "push"}, "dispatched"),
                                 ({"SOURCE_SHA": OTHER}, "SOURCE_SHA"),
                                 ({"GITHUB_SHA": OTHER}, "checkout/event/workflow"),
                                 ({"ARTIFACT_SELECTION": "{}"}, "selection"),
                                 ({"CANDIDATE_REVIEW": "e30="}, "candidate review is only valid for publish"),
                                 ({"CANDIDATE_REVIEW_SHA256": "0" * 64}, "candidate review is only valid for publish"),
                                 ({"GITHUB_REF": "refs/tags/forge-v0.2.0"}, "branch"),
                                 ({"RELEASE_MODE": "promote"}, "mode")):
                with self.subTest(env=env), self.assertRaisesRegex(forge.ProtocolError, message):
                    self.resolve(directory, head, **env)

    def test_a_candidate_needs_a_pinned_target_and_a_valid_version(self):
        with fixture_directory() as directory:
            head = git_fixture(directory, inputs(()))
            with self.assertRaisesRegex(forge.ProtocolError, "no Forge target"):
                self.resolve(directory, head)
        with fixture_directory() as directory:
            head = git_fixture(directory, version="0.2")
            with self.assertRaisesRegex(forge.ProtocolError, "invalid Forge version"):
                self.resolve(directory, head)

    def test_publish_reads_only_the_selection_and_its_review_from_main(self):
        selected = selection_value()
        selection = json.dumps(selected)
        review = review_env(json.dumps(projection_value(selected, manifest_value())).encode())
        other = selection_value("ab" * 32)
        with fixture_directory() as directory:
            head = git_fixture(directory, {"broken": True})
            outputs = self.resolve(directory, head, RELEASE_MODE="publish", SOURCE_SHA="",
                                   ARTIFACT_SELECTION=selection, **review)
            self.assertEqual((outputs["mode"], outputs["version"], outputs["tag"], outputs["publishable"]),
                             ("publish", "", "", "false"))
            for env, message in (({"GITHUB_REF": "refs/heads/ci/x"}, "from main"),
                                 ({"SOURCE_SHA": head}, "SOURCE_SHA"),
                                 ({"ARTIFACT_SELECTION": "{}"}, "selection"),
                                 ({"CANDIDATE_REVIEW": "", "CANDIDATE_REVIEW_SHA256": ""}, "candidate review SHA-256"),
                                 ({"ARTIFACT_SELECTION": json.dumps(other)}, "another candidate")):
                with self.subTest(env=env), self.assertRaisesRegex(forge.ProtocolError, message):
                    self.resolve(directory, head, RELEASE_MODE="publish",
                                 **{"SOURCE_SHA": "", "ARTIFACT_SELECTION": selection, **review, **env})


class FetchTests(unittest.TestCase):
    def fetch(self, directory, served, target="linux-x86_64"):
        def download(url, destination, limit):
            data = served[url]
            forge.require(len(data) <= limit, f"{url} exceeds its pinned size")
            destination.write_bytes(data)

        output = directory / "inputs"
        with working_directory(directory), mock.patch.object(forge, "ROOT", meta_root(directory)), \
                mock.patch.object(forge, "download", download), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(forge.main(["fetch-inputs", "--target", target, "--output-dir", str(output)]), 0)
        return output

    def served(self):
        value = {URL + name.rsplit("/", 1)[1]: data for name, data in PRODUCT.items()}
        value[GATEWAY_URL] = ARCHIVE
        value[GUIDE_WHEEL_URL] = GUIDE_WHEEL
        return value

    def test_inputs_land_pinned_with_private_modes(self):
        with fixture_directory() as directory:
            git_fixture(directory)
            output = self.fetch(directory, self.served())
            for name, data in PRODUCT.items():
                self.assertEqual((output / name).read_bytes(), data)
                self.assertEqual((output / name).stat().st_mode & 0o777, 0o600)
            self.assertEqual((output / "guide/rpc_gateway").read_bytes(), GATEWAY)
            self.assertEqual((output / "guide/rpc_gateway").stat().st_mode & 0o777, 0o700)
            self.assertEqual((output / GUIDE_WHEEL_NAME).read_bytes(), GUIDE_WHEEL)
            self.assertEqual((output / GUIDE_WHEEL_NAME).stat().st_mode & 0o777, 0o600)
            self.assertFalse((directory / "inputs-downloads").exists())

    def test_the_ordinary_gateway_lands_pinned_and_executable(self):
        value = inputs()
        with_ordinary(value["targets"]["linux-x86_64"])
        with fixture_directory() as directory:
            git_fixture(directory, value)
            served = {**self.served(), ordinary_url(): ORDINARY_ARCHIVE}
            output = self.fetch(directory, served)
            self.assertEqual((output / "ordinary/rpc_gateway").read_bytes(), ORDINARY)
            self.assertEqual((output / "ordinary/rpc_gateway").stat().st_mode & 0o777, 0o700)
            self.assertEqual((output / "product/meta.whl").stat().st_mode & 0o777, 0o600)

    def test_changed_or_missing_bytes_are_refused(self):
        cases = {"changed product bytes": (URL + "catalog.json", b'{"models": [1]}'),
                 "changed archive": (GATEWAY_URL, gateway_archive(b"other gateway bytes")),
                 "missing member": (GATEWAY_URL, gateway_archive(name="other"))}
        for label, (url, data) in cases.items():
            with self.subTest(label), fixture_directory() as directory:
                git_fixture(directory)
                served = self.served()
                served[url] = data
                with working_directory(directory), mock.patch.object(forge, "ROOT", meta_root(directory)), \
                        mock.patch.object(forge, "download", lambda u, d, _l, s=served: d.write_bytes(s[u])), \
                        self.assertRaises((forge.ProtocolError, tarfile.TarError)):
                    forge.fetch_inputs(forge.parse_args(["fetch-inputs", "--target", "linux-x86_64",
                                                         "--output-dir", str(directory / "inputs")]))

    def test_an_existing_inputs_directory_is_refused(self):
        with fixture_directory() as directory:
            git_fixture(directory)
            (directory / "inputs").mkdir()
            with working_directory(directory), self.assertRaisesRegex(forge.ProtocolError, "must be new"):
                forge.fetch_inputs(forge.parse_args(["fetch-inputs", "--target", "linux-x86_64",
                                                     "--output-dir", str(directory / "inputs")]))


class DownloadTests(unittest.TestCase):
    class Response(io.BytesIO):
        def __enter__(self):
            return self

        def __exit__(self, *_):
            self.close()

    def test_download_stops_at_the_pinned_size_and_retries_only_network_errors(self):
        with fixture_directory() as directory:
            with mock.patch.object(forge.urllib.request, "urlopen", return_value=self.Response(b"x" * 11)), \
                    self.assertRaisesRegex(forge.ProtocolError, "exceeds its pinned size"):
                forge.download(URL + "a", directory / "a", 10)
            calls = []

            def flaky(request, timeout):
                calls.append(request.full_url)
                if len(calls) < 3:
                    raise urllib.error.URLError("reset")
                return self.Response(b"ok")

            with mock.patch.object(forge.urllib.request, "urlopen", flaky), mock.patch.object(forge.time, "sleep"):
                forge.download(URL + "b", directory / "b", 10)
            self.assertEqual(((directory / "b").read_bytes(), len(calls)), (b"ok", 3))
            with mock.patch.object(forge.urllib.request, "urlopen", side_effect=urllib.error.URLError("down")), \
                    mock.patch.object(forge.time, "sleep"), self.assertRaisesRegex(forge.ProtocolError, "3 attempts"):
                forge.download(URL + "c", directory / "c", 10)
            self.assertFalse((directory / "c").exists())
            with self.assertRaisesRegex(forge.ProtocolError, "allowlisted"):
                forge.download("https://example.com/d", directory / "d", 10)


def package_zip(path, members=None, *, mode=0o644, link=False):
    members = members or {"start.sh": b"#!/bin/sh\n", "checker-dependencies/node_modules/x/.npmignore": b"x"}
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in members.items():
            info = zipfile.ZipInfo(name)
            info.external_attr = ((0o120000 if link else 0o100000) | mode) << 16
            archive.writestr(info, data)
    return path


class CheckPackageTests(unittest.TestCase):
    PAIRING = {"forge": VERSION, "guide": {"version": GUIDE_VERSION}, "trailing": ["application"]}

    def check(self, archive, target="linux-x86_64", native="linux-x86_64", printed=None):
        seen = []
        pairing = self.PAIRING

        class Distribution:
            @staticmethod
            def verify(root):
                seen.append(sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()))
                return {"support": {"native_target": native}, "pairing": pairing}

        output = io.StringIO()
        with mock.patch.object(forge, "launchkit_module", lambda name: Distribution), \
                contextlib.redirect_stdout(output):
            forge.check_package(forge.parse_args(["check-package", "--target", target, "--version", VERSION,
                                                  str(archive)]))
        if printed is not None:
            printed.extend(output.getvalue().splitlines())
        return seen

    def test_a_verified_package_gets_its_checksum_file(self):
        with fixture_directory() as directory:
            archive = package_zip(directory / forge.package_name(VERSION, "linux-x86_64"))
            printed = []
            seen = self.check(archive, printed=printed)
            self.assertEqual(seen, [["checker-dependencies/node_modules/x/.npmignore", "start.sh"]])
            checksum = archive.with_name(archive.name + ".sha256").read_text()
            self.assertEqual(checksum, f"{sha256(archive.read_bytes())}  {archive.name}\n")
            self.assertFalse(archive.with_name(archive.name + ".verify").exists())
            # The run's log shows what the package pairs, as its manifest records it.
            self.assertEqual(printed[1:], ["pairing " + json.dumps(self.PAIRING, sort_keys=True)])
            self.assertTrue(printed[0].startswith(f"verified {archive.name} "))

    def test_unsafe_or_foreign_packages_are_refused(self):
        name = forge.package_name(VERSION, "linux-x86_64")
        cases = {
            "parent member": ({"../escape": b"x"}, {}, "unsafe package member"),
            "absolute member": ({"/etc/x": b"x"}, {}, "unsafe package member"),
            "link member": (None, {"link": True}, "plain file"),
            "other target": (None, {}, "another target"),
        }
        for label, (members, options, message) in cases.items():
            with self.subTest(label), fixture_directory() as directory:
                archive = package_zip(directory / name, members, **options)
                native = "macos-arm64" if label == "other target" else "linux-x86_64"
                with self.assertRaisesRegex(forge.ProtocolError, message):
                    self.check(archive, native=native)
                self.assertFalse(archive.with_name(name + ".sha256").exists())
        with fixture_directory() as directory:
            archive = package_zip(directory / "meta-installer-0.2.0-macos-arm64.zip")
            with self.assertRaisesRegex(forge.ProtocolError, "unexpected package name"):
                self.check(archive)
            archive = package_zip(directory / name)
            with mock.patch.object(forge, "MAX_ASSET", 10), self.assertRaisesRegex(forge.ProtocolError, "2 GiB"):
                self.check(archive)


def evidence_record(head=SHA, run_id=FORGE_RUN):
    return {"run_id": run_id, "run_attempt": 1, "head_sha": head, "event": "workflow_dispatch",
            "tuple": {"trees": {path: "1" * 40 for path in forge.EVIDENCE_TREES},
                      "files": {path: "2" * 40 for path in forge.EVIDENCE_FILES}},
            "toolchain": {"declared": {"python": "3.12", "node": "22"},
                          "backend": {"python": "Python 3.12.12", "node": "v22.21.1"},
                          "frontend": {"python": "Python 3.12.3", "node": "v22.21.1"}}}


def package_record(target="linux-x86_64", data=b"package bytes", artifact_id=11, attempt=ATTEMPT):
    return {"target": target, "name": forge.package_name(VERSION, target), "size": len(data),
            "sha256": sha256(data), "artifact": {"id": artifact_id, "name": forge.package_artifact_name(target, attempt),
                                                 "digest": "e" * 64}}


def manifest_value(ref=forge.MAIN, ci=None, packages=None):
    return {"schema_version": 1, "kind": "forge-candidate-manifest", "repository": REPO, "source_sha": SHA,
            "version": VERSION, "tag": TAG, "run_id": RUN, "run_attempt": ATTEMPT,
            "workflow": {"path": forge.WORKFLOW, "sha": SHA, "ref": ref},
            "ci": ({"run_id": CI_RUN, "run_attempt": 1} if ref == forge.MAIN else None) if ci is None else ci,
            "forge_ci": evidence_record(), "inputs_sha256": "f" * 64,
            "packages": packages or [package_record()]}


def selection_value(manifest_sha="9" * 64):
    return {"schema_version": 1, "kind": "forge-accepted-candidate", "repository": REPO, "run_id": RUN,
            "run_attempt": ATTEMPT, "manifest_artifact": {"id": 90, "digest": "8" * 64, "manifest_sha256": manifest_sha}}


JOIN_DIGESTS = {"a5_join": "1a" * 32, "application_join": "2b" * 32, "guide_join": "3c" * 32}


def projection_value(selection, manifest):
    """Forge's accepted candidate review projection for this exact candidate."""
    return {"schema": forge.REVIEW_SCHEMA,
            "candidate": {"run_id": selection["run_id"], "run_attempt": selection["run_attempt"],
                          "manifest_sha256": selection["manifest_artifact"]["manifest_sha256"],
                          "packages": {item["target"]: item["sha256"] for item in manifest["packages"]}},
            "joins": dict(JOIN_DIGESTS), "outcomes": {name: "accepted" for name in JOIN_DIGESTS}, "verdict": "accepted"}


def review_env(data, digest=None):
    """The two publish-only inputs: the projection's exact bytes (base64) and their SHA-256."""
    return {"CANDIDATE_REVIEW": base64.b64encode(data).decode(), "CANDIDATE_REVIEW_SHA256": digest or sha256(data)}


class ManifestTests(unittest.TestCase):
    def test_valid_manifests_and_selections(self):
        with environment():
            forge.validate_manifest(manifest_value())
            forge.validate_manifest(manifest_value(ref="refs/heads/ci/dry-run"))
            forge.validate_selection(selection_value())

    def test_manifest_refusals(self):
        def mutated(change):
            value = manifest_value()
            change(value)
            return value

        cases = {
            "tag": (lambda v: v.__setitem__("tag", "v0.2.0"), "version/tag"),
            "workflow": (lambda v: v["workflow"].__setitem__("path", ".github/workflows/release.yml"), "workflow identity"),
            "main without CI": (lambda v: v.__setitem__("ci", None), "green CI"),
            "branch with CI": (lambda v: v["workflow"].__setitem__("ref", "refs/heads/x"), "green CI"),
            "package name": (lambda v: v["packages"][0].__setitem__("name", "forge.zip"), "name/target"),
            "artifact name": (lambda v: v["packages"][0]["artifact"].__setitem__("name", "installer-package-linux-x86_64-9"),
                              "artifact name"),
            "duplicate target": (lambda v: v["packages"].append(copy.deepcopy(v["packages"][0])), "unique"),
            "oversize": (lambda v: v["packages"][0].__setitem__("size", 2 * 1024**3), "release asset limit"),
            "tuple": (lambda v: v["forge_ci"]["tuple"]["trees"].pop(M + "sdk/python"), "incomplete"),
            "pull request evidence": (lambda v: v["forge_ci"].__setitem__("event", "pull_request"),
                                      "dispatched installer workflow run"),
            "toolchain": (lambda v: v["forge_ci"]["toolchain"]["backend"].__setitem__("python", "Python 3.11.9"),
                          "toolchain differs"),
            "unknown key": (lambda v: v.__setitem__("extra", 1), "fields"),
        }
        for label, (change, message) in cases.items():
            with self.subTest(label), environment(), self.assertRaisesRegex(forge.ProtocolError, message):
                forge.validate_manifest(mutated(change))

    def test_selection_refusals(self):
        for change, message in ((lambda v: v.__setitem__("kind", "accepted-candidate"), "forge-accepted-candidate"),
                                (lambda v: v.__setitem__("repository", "lukacf/meerkat-meta"), "repository"),
                                (lambda v: v["manifest_artifact"].__setitem__("id", 0), "positive"),
                                (lambda v: v.__setitem__("tier", "core"), "fields")):
            value = selection_value()
            change(value)
            with environment(), self.assertRaisesRegex(forge.ProtocolError, message):
                forge.validate_selection(value)


M = forge.META_DIR
# The Guide's Meta release commit the inputs name: its sdk/python is the
# source of the published client wheel a package carries.
GUIDE_RELEASE = "9" * 40
# Installer tests read these files outside the Meta source directories.
BACKEND_FIXTURES = (
    ".github/workflows/meta-installer-record.yml",
    "connect/crates/meerkat-connect/tests/fixtures/portable/briefing.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/paired.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/studio.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/team.json",
    "connect/crates/meerkat-connect/tests/provisioning/studio.json",
)
BASE_TREE = {
    **{path: "backend fixture" for path in BACKEND_FIXTURES},
    forge.INSTALLER_CI: "python-version: '3.12'\nnode-version: '22'\n"
                        "        shard: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]\n",
    ".github/workflows/ci.yml": "ci",
    forge.WORKBOOK_ENCODER: "Excel writer",
    M + "scripts/colony-macos-live.py": "colony launcher",
    M + "scripts/connect-forge-downloads.py": "download builder",
    M + "console/package-lock.json": "console lock",
    M + "console/src/app.ts": "console",
    M + "crates/meerkat-meta/src/lib.rs": "rust",
    M + "crates/meerkat-meta/src/rpc_gateway.rs": "gateway",
    M + "installer/launchkit/server.py": "server",
    M + forge.INPUTS: json.dumps({"guide": {"version": "0.9.11", "meta_source": GUIDE_RELEASE}}),
    M + "installer/requirements-guide-sdk.txt": "guide requirements",
    M + "installer/requirements-standalone.txt": "standalone requirements",
    M + "installer/vendor/guide/meerkat_meta-0.9.2-py3-none-any.whl": "guide wheel",
    M + "installer/web/package-lock.json": "web lock",
    M + "packages/console-components/index.ts": "components",
    M + "packages/console-core/index.ts": "core",
    M + "sdk/python/meerkat_meta/__init__.py": "sdk",
}


class FakeGitHub:
    """Git objects, Forge runs, jobs and artifacts behind rc.api."""

    def __init__(self):
        self.trees, self.blobs, self.commits = {}, {}, {}
        self.runs, self.jobs, self.artifacts, self.downloads = [], {}, {}, {}
        self.listings = []
        self.extra = {}
        # Run ID -> how many more forge.yml listings omit it, as GitHub's can.
        self.hidden = {}
        self.calls = []
        # The Guide's release commit, with the same Meta SDK as BASE_TREE.
        self.commit(GUIDE_RELEASE, {path: content for path, content in BASE_TREE.items()
                                    if path.startswith(M + "sdk/python/")})

    def tree(self, node):
        entries = []
        for name, child in sorted(node.items()):
            if isinstance(child, dict):
                entries.append({"path": name, "type": "tree", "sha": self.tree(child)})
            else:
                sha = hashlib.sha1(b"blob:" + child.encode()).hexdigest()
                self.blobs[sha] = child
                entries.append({"path": name, "type": "blob", "sha": sha})
        sha = hashlib.sha1(json.dumps(entries, sort_keys=True).encode()).hexdigest()
        self.trees[sha] = entries
        return sha

    def commit(self, sha, files):
        root = {}
        for path, content in files.items():
            node = root
            parts = path.split("/")
            for part in parts[:-1]:
                node = node.setdefault(part, {})
            node[parts[-1]] = content
        self.commits[sha] = self.tree(root)

    def forge_run(self, run_id, head, *, jobs=None, toolchain=None, attempt=1, event="workflow_dispatch", plans=None):
        self.runs.append({"id": run_id, "run_attempt": attempt, "head_sha": head, "path": forge.INSTALLER_CI,
                          "status": "completed", "conclusion": "success", "event": event,
                          "repository": {"full_name": REPO, "id": 1}, "head_repository": {"full_name": REPO, "id": 1}})
        self.jobs[(run_id, attempt)] = [{"name": name, "conclusion": conclusion}
                                        for name, conclusion in (jobs or {"backend": "success",
                                                                          "frontend": "success"}).items()]
        recorded = toolchain if toolchain is not None else {
            "backend": {"python": "Python 3.12.12", "node": "v22.21.1"},
            "frontend": {"python": "Python 3.12.3", "node": "v22.21.1"}}
        items = []
        for job, value in recorded.items():
            artifact_id = run_id * 10 + len(items)
            items.append({"id": artifact_id, "name": forge.toolchain_artifact_name(job, attempt),
                          "digest": "sha256:" + "7" * 64})
            self.downloads[artifact_id] = json.dumps(value).encode()
        # The backend shards' plans, as (shard, attempt): by default every
        # shard planned in the run's own attempt.
        for shard, planned in ([(shard, attempt) for shard in range(12)] if plans is None else plans):
            items.append({"id": run_id * 1000 + len(items), "name": f"installer-shard-plan-{shard}-{planned}",
                          "digest": "sha256:" + "8" * 64})
        self.artifacts[run_id] = items

    def api(self, endpoint, *, pages=False):
        prefix = f"repos/{REPO}/"
        assert endpoint.startswith(prefix), endpoint
        path = endpoint[len(prefix):]
        self.calls.append(path)
        if path in self.extra:
            return copy.deepcopy(self.extra[path])
        if match := re.fullmatch(r"git/commits/([0-9a-f]{40})", path):
            return {"tree": {"sha": self.commits[match.group(1)]}}
        if match := re.fullmatch(r"git/trees/([0-9a-f]{40})", path):
            return {"tree": copy.deepcopy(self.trees[match.group(1)]), "truncated": False}
        if match := re.fullmatch(r"git/blobs/([0-9a-f]{40})", path):
            return {"encoding": "base64", "content": base64.b64encode(self.blobs[match.group(1)].encode()).decode()}
        if path.startswith("actions/workflows/meta-installer.yml/runs?"):
            self.listings.append(path)
            listed = [run for run in self.runs if not self.hidden.get(run["id"])]
            self.hidden = {run_id: count - 1 for run_id, count in self.hidden.items() if count > 1}
            return {"workflow_runs": copy.deepcopy(listed)}
        if match := re.fullmatch(r"actions/runs/(\d+)/attempts/(\d+)/jobs\?per_page=100", path):
            return {"jobs": copy.deepcopy(self.jobs[(int(match.group(1)), int(match.group(2)))])}
        if match := re.fullmatch(r"actions/runs/(\d+)/artifacts\?per_page=100", path):
            assert pages
            return [{"artifacts": copy.deepcopy(self.artifacts.get(int(match.group(1)), []))}]
        raise AssertionError(f"unexpected API call: {endpoint}")

    def download_artifact(self, identity, run_info, directory):
        path = directory / f"artifact-{identity['id']}.zip"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr(forge.TOOLCHAIN_FILE, self.downloads[identity["id"]])
        return path

    @contextlib.contextmanager
    def installed(self):
        with mock.patch.object(forge.rc, "api", self.api), \
                mock.patch.object(forge.rc, "download_artifact", self.download_artifact), environment():
            yield


class EvidenceTests(unittest.TestCase):
    def github(self, release_files=None, run_files=None, **run):
        github = FakeGitHub()
        github.commit(SHA, release_files or BASE_TREE)
        github.commit(OTHER, run_files or BASE_TREE)
        github.forge_run(FORGE_RUN, OTHER, **run)
        return github

    def evidence(self, github):
        with fixture_directory() as directory, github.installed(), settling_clock():
            return forge.forge_ci_evidence(SHA, directory)

    def test_a_run_of_identical_forge_inputs_is_reused(self):
        changed = {**BASE_TREE, M + "crates/meerkat-meta/src/lib.rs": "other rust", ".github/workflows/ci.yml": "x"}
        record = self.evidence(self.github(run_files=changed))
        self.assertEqual((record["run_id"], record["head_sha"]), (FORGE_RUN, OTHER))
        self.assertEqual(set(record["tuple"]["trees"]), set(forge.EVIDENCE_TREES))
        self.assertEqual(set(record["tuple"]["files"]), {
            *forge.EVIDENCE_FILES, M + "installer/requirements-guide-sdk.txt", M + "installer/requirements-standalone.txt",
            M + "installer/vendor/guide/meerkat_meta-0.9.2-py3-none-any.whl"})
        self.assertEqual(record["toolchain"]["declared"], {"python": "3.12", "node": "22"})
        with environment():
            forge.validate_forge_ci(record)

    def test_a_run_of_the_release_commit_itself_is_preferred(self):
        github = self.github()
        github.forge_run(FORGE_RUN - 5, SHA)
        self.assertEqual(self.evidence(github)["head_sha"], SHA)

    def test_each_changed_tuple_member_refuses_reuse(self):
        members = {
            f"trees:{M}installer": (M + "installer/launchkit/server.py", "changed server"),
            f"trees:{M}console": (M + "console/src/app.ts", "changed console"),
            f"trees:{M}packages/console-core": (M + "packages/console-core/index.ts", "changed core"),
            f"trees:{M}packages/console-components": (M + "packages/console-components/index.ts", "changed components"),
            f"trees:{M}sdk/python": (M + "sdk/python/meerkat_meta/__init__.py", "changed sdk"),
            f"files:{forge.INSTALLER_CI}": (forge.INSTALLER_CI, BASE_TREE[forge.INSTALLER_CI] + "# changed\n"),
            f"files:{forge.WORKBOOK_ENCODER}": (forge.WORKBOOK_ENCODER, "new Excel writer"),
            f"files:{M}scripts/colony-macos-live.py": (M + "scripts/colony-macos-live.py", "new launcher"),
            f"files:{M}scripts/connect-forge-downloads.py": (M + "scripts/connect-forge-downloads.py", "changed builder"),
            f"files:{M}console/package-lock.json": (M + "console/package-lock.json", "changed console lock"),
            f"files:{M}installer/web/package-lock.json": (M + "installer/web/package-lock.json", "changed web lock"),
            f"files:{M}installer/requirements-standalone.txt": (M + "installer/requirements-standalone.txt", "changed"),
            f"files:{M}installer/vendor/guide/meerkat_meta-0.9.2-py3-none-any.whl": (
                M + "installer/vendor/guide/meerkat_meta-0.9.2-py3-none-any.whl", "changed wheel"),
        }
        members.update({f"files:{path}": (path, "changed fixture") for path in BACKEND_FIXTURES})
        for member, (path, content) in members.items():
            with self.subTest(member):
                github = self.github(run_files={**BASE_TREE, path: content})
                with self.assertRaises(forge.ProtocolError) as refusal:
                    self.evidence(github)
                self.assertIn(member, str(refusal.exception))
                self.assertIn("Dispatch meta-installer.yml", str(refusal.exception))

    def test_the_pr_guide_exclusion_does_not_allow_release_evidence_reuse(self):
        path = M + "installer/release/COLONY-RELEASE.md"
        with self.assertRaisesRegex(forge.ProtocolError, "trees:meta/installer"):
            self.evidence(self.github(run_files={**BASE_TREE, path: "previous guide"}))

    def test_a_run_that_tested_another_gateway_source_is_not_reused(self):
        """installer/tests/test_gateway_shutdown_horizon.py pins the shutdown
        horizon the gateway source advertises, so the bound run must have
        tested the candidate's own copy of that source."""
        path = M + "crates/meerkat-meta/src/rpc_gateway.rs"
        github = self.github(run_files={**BASE_TREE, path: "another horizon"})
        with self.assertRaises(forge.ProtocolError) as refusal:
            self.evidence(github)
        self.assertIn(f"files:{path}", str(refusal.exception))
        self.assertIn("Dispatch meta-installer.yml", str(refusal.exception))

    def test_a_new_requirements_file_or_wheel_refuses_reuse(self):
        for path in (M + "installer/requirements-extra.txt", M + "installer/vendor/guide/extra-1.0-py3-none-any.whl"):
            with self.subTest(path), self.assertRaisesRegex(forge.ProtocolError, re.escape(f"files:{path}")):
                self.evidence(self.github(release_files={**BASE_TREE, path: "new"}))

    def test_a_run_without_both_green_jobs_or_a_fitting_toolchain_is_not_evidence(self):
        cases = {
            "backend failed": {"jobs": {"backend": "failure", "frontend": "success"}},
            "frontend missing": {"jobs": {"backend": "success"}},
            "no toolchain record": {"toolchain": {"backend": {"python": "Python 3.12.12", "node": "v22.21.1"}}},
            "other Python": {"toolchain": {"backend": {"python": "Python 3.13.1", "node": "v22.21.1"},
                                           "frontend": {"python": "Python 3.12.3", "node": "v22.21.1"}}},
            "other Node": {"toolchain": {"backend": {"python": "Python 3.12.12", "node": "v22.21.1"},
                                         "frontend": {"python": "Python 3.12.3", "node": "v20.19.0"}}},
        }
        for label, run in cases.items():
            with self.subTest(label), self.assertRaisesRegex(forge.ProtocolError, "no green dispatched Forge run"):
                self.evidence(self.github(**run))

    def test_a_run_that_joined_shard_executions_of_several_attempts_is_not_release_evidence(self):
        """The installer workflow's backend job takes each backend shard's
        newest execution, so after a retry of some jobs a green attempt can
        rest on shard executions of several attempts. That serves a pull
        request's gate. A release binds the backend shards, the frontend and
        the backend job of one attempt: every backend shard the workflow
        declares must have planned in the attempt the evidence binds. (The
        attempt of the agent-team-live job is not read, here or before, and
        neither is the cli-team-live job's.)"""
        one_attempt = "; a release binds the backend shards, the frontend and the backend job of one attempt"
        retried = [(shard, 1) for shard in range(12) if shard != 5] + [(5, 2)]
        with self.assertRaises(forge.ProtocolError) as refusal:
            self.evidence(self.github(attempt=2, plans=retried))
        self.assertIn("no green dispatched Forge run", str(refusal.exception))
        self.assertIn(f"run {FORGE_RUN} attempt 2 took the plan of another attempt for backend shard "
                      "0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11" + one_attempt, str(refusal.exception))
        self.assertIn("Dispatch meta-installer.yml", str(refusal.exception))
        # A rerun of every job: all twelve planned again in the bound attempt;
        # the first attempt's plans are still listed and are superseded.
        everything = [(shard, attempt) for attempt in (1, 2) for shard in range(12)]
        record = self.evidence(self.github(attempt=2, plans=everything))
        self.assertEqual((record["run_id"], record["run_attempt"]), (FORGE_RUN, 2))
        # A run that lists no shard plan says nothing about its shards.
        with self.assertRaises(forge.ProtocolError) as refusal:
            self.evidence(self.github(plans=[]))
        self.assertIn(f"run {FORGE_RUN} attempt 1 lists no plan of backend shard "
                      "0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11" + one_attempt, str(refusal.exception))
        # The shards are the workflow's matrix, not whatever the listing
        # names. A listing that omits the only plan of a shard that was not
        # rerun leaves eleven plans of the bound attempt: still refused.
        with self.assertRaises(forge.ProtocolError) as refusal:
            self.evidence(self.github(attempt=2, plans=[(shard, 2) for shard in range(12) if shard != 3]))
        self.assertIn(f"run {FORGE_RUN} attempt 2 lists no plan of backend shard 3" + one_attempt,
                      str(refusal.exception))
        # A plan of a shard the workflow does not declare.
        with self.assertRaises(forge.ProtocolError) as refusal:
            self.evidence(self.github(plans=[(shard, 1) for shard in range(13)]))
        self.assertIn(f"run {FORGE_RUN} attempt 1 lists a plan of backend shard 12, which the installer workflow "
                      "does not declare", str(refusal.exception))
        # An older run of one attempt is taken when the newest joined attempts.
        github = self.github(attempt=2, plans=retried)
        github.forge_run(FORGE_RUN - 5, OTHER)
        self.assertEqual(self.evidence(github)["run_id"], FORGE_RUN - 5)
        self.assertEqual(forge.joined_attempts({"installer-shard-plan-0-1": {}, "installer-shard-plan-1-1": {},
                                                "installer-shard-plan-1-2": {}, "installer-pytest-0-2": {}}, 2, [0, 1]),
                         "took the plan of another attempt for backend shard 0")
        self.assertEqual(forge.joined_attempts({"installer-shard-plan-0-1": {}, "installer-shard-plan-1-2": {}}, 2,
                                               [0, 1, 2]),
                         "lists no plan of backend shard 2; took the plan of another attempt for backend shard 0")
        self.assertIsNone(forge.joined_attempts({"installer-shard-plan-0-2": {}, "installer-shard-plan-1-1": {},
                                                 "installer-shard-plan-1-2": {}}, 2, [0, 1]))

    def test_the_shards_a_release_asks_for_are_the_installer_workflows_matrix(self):
        """The matrix is read from the workflow blob of the candidate's
        commit, the one whose Python and Node versions are read."""
        github = self.github()
        with github.installed():
            objects = forge.GitObjects()
            files = forge.evidence_tuple(objects, SHA)["files"]
            workflow = objects.blob_text(files[forge.INSTALLER_CI])
            self.assertEqual(forge.declared_shards(workflow), list(range(12)))
            self.assertEqual(forge.declared_toolchain(workflow), {"python": "3.12", "node": "22"})
        for matrix in ("", "        shard: [0, 1]\n        shard: [0, 1]\n", "        shard: [0, 0]\n",
                       "        shard: [1, 2]\n", "        shard: []\n"):
            with self.subTest(matrix=matrix):
                workflow = "python-version: '3.12'\nnode-version: '22'\n" + matrix
                with self.assertRaisesRegex(forge.ProtocolError, "exactly one backend shard matrix"):
                    self.evidence(self.github(release_files={**BASE_TREE, forge.INSTALLER_CI: workflow},
                                              run_files={**BASE_TREE, forge.INSTALLER_CI: workflow}))
        # The fixture's line is the real workflow's.
        legs = re.findall(r"(?m)^        shard: \[([0-9, ]+)\]$", text(FORGE_CI))
        self.assertEqual(legs, [", ".join(str(shard) for shard in range(12))])
        self.assertIn(f"        shard: [{legs[0]}]\n", BASE_TREE[forge.INSTALLER_CI])

    def test_only_dispatched_runs_are_listed_and_counted(self):
        github = self.github()
        self.evidence(github)
        self.assertEqual(len(github.listings), 1)
        self.assertIn("event=workflow_dispatch", github.listings[0])
        self.assertIn("status=success", github.listings[0])

    def test_a_pull_request_run_is_never_evidence(self):
        """It tested refs/pull/N/merge, not its head_sha, so even a run whose
        head has the release commit's exact Forge inputs is refused."""
        for head in (OTHER, SHA):
            with self.subTest(head=head):
                github = FakeGitHub()
                github.commit(SHA, BASE_TREE)
                github.commit(OTHER, BASE_TREE)
                github.forge_run(FORGE_RUN, head, event="pull_request")
                with self.assertRaisesRegex(forge.ProtocolError, "no green dispatched Forge run"):
                    self.evidence(github)

    def test_dispatch_without_a_required_input_cannot_hide_an_older_complete_match(self):
        for path in BACKEND_FIXTURES:
            with self.subTest(path):
                github = self.github(run_files={p: v for p, v in BASE_TREE.items() if p != path})
                github.commit(THIRD, BASE_TREE)
                github.forge_run(FORGE_RUN - 1, THIRD)
                record = self.evidence(github)
                self.assertEqual((record["run_id"], record["head_sha"]), (FORGE_RUN - 1, THIRD))
                self.assertEqual(len(github.listings), 1)

    def test_missing_bound_input_or_incomplete_manifest_still_refuses_publication(self):
        github = self.github()
        record = self.evidence(github)
        manifest = {"source_sha": SHA, "forge_ci": record}
        github.commit(OTHER, {p: v for p, v in BASE_TREE.items() if p != BACKEND_FIXTURES[0]})
        with github.installed(), self.assertRaisesRegex(forge.ProtocolError, "is not a file at " + OTHER):
            forge.recheck_forge_ci(manifest)
        del record["tuple"]["files"][BACKEND_FIXTURES[0]]
        with self.assertRaisesRegex(forge.ProtocolError, "incomplete Forge inputs tuple"):
            forge.validate_forge_ci(record)

    def test_publication_rechecks_the_bound_run(self):
        github = self.github()
        record = self.evidence(github)
        manifest = {"source_sha": SHA, "forge_ci": record}
        # The record of the bound attempt (the run's own record answers its
        # latest attempt, which publication never reads).
        bound = f"actions/runs/{FORGE_RUN}/attempts/{record['run_attempt']}"
        github.extra[bound] = github.runs[0]
        with github.installed():
            forge.recheck_forge_ci(manifest)
        github.commit(SHA, {**BASE_TREE, M + "sdk/python/meerkat_meta/__init__.py": "changed"})
        with github.installed(), self.assertRaisesRegex(forge.ProtocolError, "no longer tested"):
            forge.recheck_forge_ci(manifest)
        github.commit(SHA, BASE_TREE)
        for change in ({"conclusion": "failure"}, {"event": "pull_request"}, {"run_attempt": 2}, {"id": FORGE_RUN + 1}):
            github.extra[bound] = {**github.runs[0], **change}
            with self.subTest(change), github.installed(), \
                    self.assertRaisesRegex(forge.ProtocolError, "no longer green"):
                forge.recheck_forge_ci(manifest)

    def test_publication_stays_on_the_attempt_it_bound_when_the_run_is_re_run(self):
        """The shape of ci.yml run 42570473155: once a run is re-run, its own
        record answers the newer attempt. A candidate bound to attempt 1 is
        re-checked on attempt 1, whatever the re-run is doing, so re-running
        the run (failed jobs routinely are) refuses no stage already bound to
        it. A stage that wants the newer attempt binds it explicitly."""
        github = self.github()
        record = self.evidence(github)
        self.assertEqual(record["run_attempt"], 1)
        manifest = {"source_sha": SHA, "forge_ci": record}
        github.extra[f"actions/runs/{FORGE_RUN}/attempts/1"] = github.runs[0]
        for rerun in ({"status": "in_progress", "conclusion": None}, {"conclusion": "failure"}, {}):
            github.extra[f"actions/runs/{FORGE_RUN}"] = {**github.runs[0], "run_attempt": 2, **rerun}
            github.calls.clear()
            with self.subTest(rerun=rerun), github.installed():
                forge.recheck_forge_ci(manifest)
                self.assertIn(f"actions/runs/{FORGE_RUN}/attempts/1", github.calls)
                self.assertIn(f"actions/runs/{FORGE_RUN}/attempts/1/jobs?per_page=100", github.calls)
                self.assertNotIn(f"actions/runs/{FORGE_RUN}", github.calls,
                                 "publication read the run's latest attempt instead of the bound one")
        # Attempt 2, bound explicitly, is judged on its own record and jobs.
        github.extra[f"actions/runs/{FORGE_RUN}/attempts/2"] = {**github.runs[0], "run_attempt": 2}
        github.jobs[(FORGE_RUN, 2)] = copy.deepcopy(github.jobs[(FORGE_RUN, 1)])
        github.calls.clear()
        with github.installed():
            forge.recheck_forge_ci({"source_sha": SHA, "forge_ci": {**record, "run_attempt": 2}})
        self.assertIn(f"actions/runs/{FORGE_RUN}/attempts/2", github.calls)
        self.assertIn(f"actions/runs/{FORGE_RUN}/attempts/2/jobs?per_page=100", github.calls)

    def test_the_tested_meta_sdk_must_be_the_guide_release_sdk(self):
        """The installer workflow tests the commit's own sdk/python, while the
        package carries the published client of the Guide's Meta release: a
        commit whose Meta SDK differs from that release's is never released."""
        github = self.github()
        github.commit(GUIDE_RELEASE, {M + "sdk/python/meerkat_meta/__init__.py": "unreleased sdk"})
        with self.assertRaisesRegex(forge.ProtocolError, "differs from the Guide's Meta release"):
            self.evidence(github)

    def test_publication_rechecks_the_guide_release_sdk(self):
        github = self.github()
        record = self.evidence(github)
        manifest = {"source_sha": SHA, "forge_ci": record}
        # Publication reads the bound attempt's record, green here: only the Meta SDK differs.
        github.extra[f"actions/runs/{FORGE_RUN}/attempts/{record['run_attempt']}"] = github.runs[0]
        github.commit(GUIDE_RELEASE, {M + "sdk/python/meerkat_meta/__init__.py": "unreleased sdk"})
        with github.installed(), self.assertRaisesRegex(forge.ProtocolError, "differs from the Guide's Meta release"):
            forge.recheck_forge_ci(manifest)


def artifact_zip(path, members):
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in members.items():
            archive.writestr(name, data)
    return path


def package_members(target="linux-x86_64", data=b"package bytes"):
    name = forge.package_name(VERSION, target)
    return {name: data, name + ".sha256": f"{sha256(data)}  {name}\n".encode(),
            forge.provenance_name(VERSION, target): b"bundle"}


class CollectTests(unittest.TestCase):
    def collect(self, directory, head, *, ref=forge.MAIN, ci=True, members=None, artifacts=None, statuses=(),
                unlisted=0, reads=None):
        """statuses: what the candidate run reports before in_progress;
        unlisted: how many artifact listings come back empty first."""
        packages = {11: members or package_members()}
        run = {"id": RUN, "run_attempt": ATTEMPT, "head_sha": head, "head_branch": ref.removeprefix("refs/heads/"),
               "event": "workflow_dispatch", "path": forge.WORKFLOW, "status": "in_progress",
               "repository": {"full_name": REPO, "id": 1}, "head_repository": {"full_name": REPO, "id": 1}}
        listed = artifacts if artifacts is not None else [
            {"id": 11, "name": forge.package_artifact_name("linux-x86_64", ATTEMPT), "digest": "sha256:" + "e" * 64}]
        provenance, runs, statuses = [], [], list(statuses)
        reads = [] if reads is None else reads

        def api(endpoint, *, pages=False):
            reads.append(endpoint.removeprefix(f"repos/{REPO}/"))
            if endpoint.endswith(f"actions/runs/{RUN}"):
                return {**run, "status": statuses.pop(0) if statuses else "in_progress"}
            if endpoint.endswith(f"actions/runs/{RUN}/artifacts?per_page=100"):
                if reads.count(reads[-1]) <= unlisted:
                    return [{"artifacts": []}]
                return [{"artifacts": listed}]
            raise AssertionError(endpoint)

        def download(identity, run_info, work):
            return artifact_zip(work / f"artifact-{identity['id']}.zip", packages[identity["id"]])

        env = {"RELEASE_SHA": head, "RELEASE_VERSION": VERSION, "RELEASE_TAG": TAG, "GITHUB_SHA": head,
               "GITHUB_WORKFLOW_SHA": head, "GITHUB_REF": ref, "GITHUB_RUN_ID": str(RUN),
               "GITHUB_RUN_ATTEMPT": str(ATTEMPT), "CI_RUN_ID": str(CI_RUN) if ci else "",
               "CI_RUN_ATTEMPT": "1" if ci else ""}
        with environment(**env), working_directory(directory), mock.patch.object(forge.rc, "api", api), \
                mock.patch.object(forge.rc, "download_artifact", download), \
                mock.patch.object(forge.rc, "verify_provenance", lambda *a, **k: provenance.append((a, k))), \
                mock.patch.object(forge.rc, "verify_run", lambda *a, **k: runs.append((a, k))), \
                mock.patch.object(forge, "forge_ci_evidence", lambda sha, work: evidence_record(sha)), \
                contextlib.redirect_stdout(io.StringIO()), settling_clock():
            forge.collect(forge.parse_args(["collect", "--output-dir", str(directory / "candidate")]))
        return json.loads((directory / "candidate" / forge.MANIFEST).read_text()), provenance, runs

    def test_a_main_candidate_binds_packages_ci_and_forge_evidence(self):
        with fixture_directory() as directory:
            head = git_fixture(directory)
            manifest, provenance, runs = self.collect(directory, head)
            with environment():
                forge.validate_manifest(manifest)
            self.assertEqual((manifest["source_sha"], manifest["tag"], manifest["ci"]),
                             (head, TAG, {"run_id": CI_RUN, "run_attempt": 1}))
            self.assertEqual(manifest["forge_ci"]["head_sha"], head)
            self.assertEqual(manifest["packages"][0]["sha256"], sha256(b"package bytes"))
            self.assertEqual(manifest["inputs_sha256"], sha256((meta_root(directory) / forge.INPUTS).read_bytes()))
            self.assertEqual(runs, [((CI_RUN, 1, head), {"ci": True})])
            (args, kwargs), = provenance
            self.assertEqual((args[0].name, args[1].name, args[2:], kwargs),
                             (forge.package_name(VERSION, "linux-x86_64"), forge.provenance_name(VERSION, "linux-x86_64"),
                              (head, RUN, ATTEMPT), {"ref": forge.MAIN}))

    def test_a_branch_dry_run_binds_no_ci_and_verifies_against_its_branch(self):
        with fixture_directory() as directory:
            head = git_fixture(directory)
            manifest, provenance, runs = self.collect(directory, head, ref="refs/heads/ci/dry", ci=False)
            self.assertIsNone(manifest["ci"])
            self.assertEqual(runs, [])
            self.assertEqual(provenance[0][1], {"ref": "refs/heads/ci/dry"})

    def test_collect_refusals(self):
        bad_checksum = package_members()
        bad_checksum[forge.package_name(VERSION, "linux-x86_64") + ".sha256"] = b"0" * 64 + b"  x\n"
        cases = {
            "main without CI": ({"ci": False}, "binds its green exact-main CI run"),
            "branch with CI": ({"ref": "refs/heads/x", "ci": True}, "binds no CI run"),
            "missing artifact": ({"artifacts": []}, "missing package artifact"),
            "checksum file": ({"members": bad_checksum}, "checksum file mismatch"),
        }
        for label, (options, message) in cases.items():
            with self.subTest(label), fixture_directory() as directory:
                head = git_fixture(directory)
                with self.assertRaisesRegex(forge.ProtocolError, message):
                    self.collect(directory, head, **options)

    def test_collect_re_reads_its_run_until_it_reports_in_progress(self):
        """GitHub reported the running candidate as queued for a while."""
        with fixture_directory() as directory:
            head = git_fixture(directory)
            reads = []
            manifest, _, _ = self.collect(directory, head, statuses=("queued", "waiting"), reads=reads)
            self.assertEqual(manifest["run_id"], RUN)
            self.assertEqual(reads, [f"actions/runs/{RUN}"] * 3 + [f"actions/runs/{RUN}/artifacts?per_page=100"])

    def test_collect_re_reads_the_artifact_listing_until_it_names_every_package(self):
        """GitHub listed none of the finished build's artifacts for a while."""
        with fixture_directory() as directory:
            head = git_fixture(directory)
            reads = []
            manifest, _, _ = self.collect(directory, head, unlisted=2, reads=reads)
            self.assertEqual(manifest["packages"][0]["artifact"]["id"], 11)
            self.assertEqual(reads, [f"actions/runs/{RUN}"] + [f"actions/runs/{RUN}/artifacts?per_page=100"] * 3)


THIRD = "c" * 40
CI_LISTING = f"actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={SHA}&per_page=100"


def ci_run(run_id=CI_RUN, status="completed", conclusion="success", **changes):
    return {"id": run_id, "run_attempt": 1, "head_sha": SHA, "head_branch": "main", "event": "push",
            "status": status, "conclusion": conclusion, **changes}


def candidate_run(status="in_progress", **changes):
    return {"id": RUN, "run_attempt": ATTEMPT, "head_sha": SHA, "head_branch": "main", "event": "workflow_dispatch",
            "path": forge.WORKFLOW, "status": status, "repository": {"full_name": REPO, "id": 1},
            "head_repository": {"full_name": REPO, "id": 1}, **changes}


def package_artifact(target="linux-x86_64", artifact_id=11):
    return {"id": artifact_id, "name": forge.package_artifact_name(target, ATTEMPT), "digest": "sha256:" + "e" * 64}


class RereadTests(unittest.TestCase):
    """GitHub's run and artifact listings are eventually consistent. A
    candidate read that misses is re-read REREAD_DELAY seconds later, for at
    most REREAD_ATTEMPTS reads, each miss logged; the last refuses with the
    text a single read refused with. A refusal no read can change is
    immediate."""

    def outcome(self, call, *responses, **env):
        """call() against an rc.api that answers each read with the next
        response, the last one repeating, and raises an exception response."""
        reads = []

        def api(endpoint, *, pages=False):
            reads.append(endpoint.removeprefix(f"repos/{REPO}/"))
            response = responses[min(len(reads), len(responses)) - 1]
            if isinstance(response, Exception):
                raise response
            return copy.deepcopy(response)

        with environment(**env), mock.patch.object(forge.rc, "api", api), settling_clock() as (sleeps, log):
            try:
                result = call()
            except forge.ProtocolError as error:
                result = error
        return result, reads, sleeps, log.getvalue().splitlines()

    def test_the_budget_is_forty_reads_fifteen_seconds_apart(self):
        self.assertEqual((forge.REREAD_ATTEMPTS, forge.REREAD_DELAY), (40, 15))

    def test_a_miss_is_re_read_and_logged_until_a_read_settles(self):
        read = mock.Mock(side_effect=[*(forge.Miss(f"not listed yet ({n})", "never listed") for n in (1, 2, 3)),
                                      "settled"])
        with settling_clock() as (sleeps, log):
            self.assertEqual(forge.reread("label", "repos/o/r/path?x=1", read), "settled")
        self.assertEqual((read.call_count, sleeps), (4, [15, 15, 15]))
        self.assertEqual(log.getvalue().splitlines(), [
            f"label: repos/o/r/path?x=1: read {n}/40 missed at {15 * (n - 1)} s: not listed yet ({n})"
            for n in (1, 2, 3)])

    def test_a_read_that_never_settles_refuses_after_forty_reads(self):
        read = mock.Mock(side_effect=forge.Miss("not listed", "never listed"))
        with settling_clock() as (sleeps, log), \
                self.assertRaisesRegex(forge.ProtocolError, r"^never listed \(after 40 reads over 585 s\)$"):
            forge.reread("label", "path", read)
        lines = log.getvalue().splitlines()
        self.assertEqual((read.call_count, sleeps, len(lines)), (40, [15] * 39, 40))
        self.assertEqual(lines[-1], "label: path: read 40/40 missed at 585 s: not listed")

    def test_any_other_refusal_is_never_re_read(self):
        for text in ("run identity/attempt changed", "gh api failed: gh: Not Found (HTTP 404)",
                     "gh api failed: gh: Resource not accessible by integration (HTTP 403)"):
            read = mock.Mock(side_effect=forge.ProtocolError(text))
            with self.subTest(text), settling_clock() as (sleeps, log), \
                    self.assertRaisesRegex(forge.ProtocolError, f"^{re.escape(text)}$"):
                forge.reread("label", "path", read)
            self.assertEqual((read.call_count, sleeps, log.getvalue()), (1, [], ""))

    def test_a_transient_api_failure_is_a_miss(self):
        failures = ("gh api failed: gh: HTTP 502", "gh api failed: gh: Server Error (HTTP 500)",
                    "gh api failed: error connecting to api.github.com\n"
                    "check your internet connection or https://githubstatus.com",
                    'gh api failed: Get "https://api.github.com/x": read tcp 10.0.0.1:443: connection reset by peer',
                    'gh api failed: Get "https://api.github.com/x": net/http: TLS handshake timeout',
                    'gh api failed: Get "https://api.github.com/x": unexpected EOF')
        read = mock.Mock(side_effect=[*map(forge.ProtocolError, failures), "settled"])
        with settling_clock() as (sleeps, log):
            self.assertEqual(forge.reread("label", "path", read), "settled")
        lines = log.getvalue().splitlines()
        self.assertEqual((read.call_count, sleeps, len(lines)), (7, [15] * 6, 6))
        self.assertEqual(lines[2], "label: path: read 3/40 missed at 30 s: transient API failure: gh api failed: "
                                   "error connecting to api.github.com check your internet connection or "
                                   "https://githubstatus.com")
        with settling_clock(), self.assertRaisesRegex(
                forge.ProtocolError, r"^gh api failed: gh: HTTP 503 \(after 40 reads over 585 s\)$"):
            forge.reread("label", "path", mock.Mock(side_effect=forge.ProtocolError("gh api failed: gh: HTTP 503")))

    def test_the_classification_matches_the_failure_text_of_rc_api(self):
        results = [subprocess.CompletedProcess(["gh"], 1, b"", b"gh: HTTP 502\n"),
                   subprocess.CompletedProcess(["gh"], 0, b'{"ok": true}', b"")]
        with mock.patch.object(forge.rc.subprocess, "run", side_effect=results) as run, \
                settling_clock() as (sleeps, log):
            self.assertEqual(forge.reread("label", "path", lambda: forge.rc.api("repos/o/r/x")), {"ok": True})
        self.assertEqual((run.call_count, sleeps), (2, [15]))
        self.assertIn("missed at 0 s: transient API failure: gh api failed: gh: HTTP 502", log.getvalue())

    def ci_green(self, *listings):
        """ci-green against one ci.yml listing per read, the last repeating."""
        verified = []
        with fixture_directory() as directory, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(forge.rc, "verify_run", lambda *a, **k: verified.append((a, k))):
            result, reads, sleeps, log = self.outcome(
                forge.ci_green, *({"workflow_runs": item} if isinstance(item, list) else item for item in listings),
                RELEASE_SHA=SHA, GITHUB_OUTPUT=str(directory / "outputs"), GH_TOKEN="ghs_never_logged")
            if not isinstance(result, Exception):
                result = read_outputs(directory / "outputs")
        self.assertEqual(set(reads), {CI_LISTING})
        self.assertNotIn("ghs_never_logged", "\n".join(log))
        return result, len(reads), sleeps, log, verified

    def test_ci_green_re_reads_until_the_exact_main_run_is_listed(self):
        result, reads, sleeps, log, verified = self.ci_green([], [ci_run(head_branch="feature")], [ci_run()])
        self.assertEqual((result, reads, sleeps), ({"run_id": str(CI_RUN), "run_attempt": "1"}, 3, [15, 15]))
        self.assertEqual(verified, [((CI_RUN, 1, SHA), {"ci": True})])
        self.assertEqual(log, [f"exact-main CI: repos/{REPO}/{CI_LISTING}: read {n}/40 missed at {15 * (n - 1)} s: "
                               "no exact-main ci.yml run listed" for n in (1, 2)])

    def test_ci_green_re_reads_while_no_listed_run_is_green_yet(self):
        red = ci_run(CI_RUN - 1, conclusion="failure")
        result, reads, sleeps, log, verified = self.ci_green(
            [ci_run(status="queued", conclusion=None)], [ci_run(status="in_progress", conclusion=None), red],
            [ci_run(), red])
        self.assertEqual((result, reads, sleeps), ({"run_id": str(CI_RUN), "run_attempt": "1"}, 3, [15, 15]))
        self.assertTrue(log[0].endswith(f"missed at 0 s: no listed exact-main run is green yet: {CI_RUN}/queued/None"))
        self.assertTrue(log[1].endswith(f": {CI_RUN}/in_progress/None, {CI_RUN - 1}/completed/failure"))
        self.assertEqual(verified, [((CI_RUN, 1, SHA), {"ci": True})])

    def test_ci_green_refuses_at_once_when_every_listed_run_finished_without_success(self):
        result, reads, sleeps, log, verified = self.ci_green(
            [ci_run(conclusion="failure"), ci_run(CI_RUN + 1, conclusion="cancelled")], [ci_run()])
        self.assertEqual(str(result), f"exact-main CI for {SHA} is not green: "
                                      f"{CI_RUN}/completed/failure, {CI_RUN + 1}/completed/cancelled")
        self.assertEqual((reads, sleeps, log, verified), (1, [], [], []))

    def test_ci_green_refuses_after_the_budget_with_the_text_of_one_read(self):
        for listing, refusal in (
                ([], f"no exact-main CI run exists for {SHA}; push it to main and let ci.yml finish"),
                ([ci_run(status="in_progress", conclusion=None)],
                 f"exact-main CI for {SHA} is not green: {CI_RUN}/in_progress/None")):
            with self.subTest(refusal):
                result, reads, sleeps, log, verified = self.ci_green(listing)
                self.assertEqual(str(result), f"{refusal} (after 40 reads over 585 s)")
                self.assertEqual((reads, sleeps, len(log), verified), (40, [15] * 39, 40, []))

    def test_ci_green_reads_through_a_transient_failure_but_not_a_refusal(self):
        result, reads, sleeps, _, _ = self.ci_green(forge.ProtocolError("gh api failed: gh: HTTP 502"), [ci_run()])
        self.assertEqual((result, reads, sleeps), ({"run_id": str(CI_RUN), "run_attempt": "1"}, 2, [15]))
        result, reads, sleeps, log, _ = self.ci_green(
            forge.ProtocolError("gh api failed: gh: Not Found (HTTP 404)"), [ci_run()])
        self.assertEqual((str(result), reads, sleeps, log), ("gh api failed: gh: Not Found (HTTP 404)", 1, [], []))

    def current_run(self, *values):
        return self.outcome(lambda: forge.current_run(RUN, ATTEMPT, SHA, forge.MAIN), *values)

    def test_the_candidate_run_is_re_read_until_it_reports_in_progress(self):
        result, reads, sleeps, log = self.current_run(candidate_run("queued"), candidate_run("pending"),
                                                      candidate_run())
        self.assertEqual((result, reads, sleeps), (candidate_run(), [f"actions/runs/{RUN}"] * 3, [15, 15]))
        self.assertEqual(log, [f"candidate run: repos/{REPO}/actions/runs/{RUN}: read 1/40 missed at 0 s: "
                               "status=queued",
                               f"candidate run: repos/{REPO}/actions/runs/{RUN}: read 2/40 missed at 15 s: "
                               "status=pending"])

    def test_a_candidate_run_never_in_progress_refuses_after_the_budget(self):
        result, reads, sleeps, log = self.current_run(candidate_run("queued"))
        self.assertEqual(str(result), "collection requires its in-progress candidate run (after 40 reads over 585 s)")
        self.assertEqual((len(reads), sleeps, len(log)), (40, [15] * 39, 40))

    def test_a_mismatched_candidate_run_refuses_at_once(self):
        """Even while it is not yet reported in progress."""
        cases = (({"run_attempt": 2}, "run identity/attempt changed"),
                 ({"head_repository": {"full_name": "someone/meerkat-meta", "id": 2}}, "run repository mismatch"),
                 ({"head_sha": OTHER}, "run source/workflow/event/ref mismatch"),
                 ({"head_branch": "feature"}, "run source/workflow/event/ref mismatch"),
                 ({"path": ".github/workflows/release.yml"}, "run source/workflow/event/ref mismatch"))
        for change, message in cases:
            with self.subTest(change):
                result, reads, sleeps, log = self.current_run(candidate_run("queued", **change), candidate_run())
                self.assertEqual((str(result), len(reads), sleeps, log), (message, 1, [], []))

    def evidence(self, github):
        with fixture_directory() as directory, github.installed(), settling_clock() as (sleeps, log):
            try:
                result = forge.forge_ci_evidence(SHA, directory)
            except forge.ProtocolError as error:
                result = error
        return result, sleeps, log.getvalue().splitlines()

    def evidence_github(self):
        """The matching Forge run, and an older one of other Forge inputs."""
        github = FakeGitHub()
        github.commit(SHA, BASE_TREE)
        github.commit(OTHER, BASE_TREE)
        github.commit(THIRD, {**BASE_TREE, M + "console/src/app.ts": "older console"})
        github.forge_run(FORGE_RUN, OTHER)
        github.forge_run(FORGE_RUN - 1, THIRD)
        return github

    def test_forge_evidence_re_lists_until_the_matching_run_is_listed(self):
        github = self.evidence_github()
        github.hidden = {FORGE_RUN: 3}
        result, sleeps, log = self.evidence(github)
        self.assertEqual((result["run_id"], result["head_sha"]), (FORGE_RUN, OTHER))
        self.assertEqual((len(github.listings), sleeps, len(log)), (4, [15, 15, 15], 3))
        self.assertTrue(log[0].startswith(
            f"Forge evidence: repos/{REPO}/{github.listings[0]}: read 1/40 missed at 0 s"))
        self.assertTrue(all(line.endswith(": none of 1 listed green dispatched run(s) tested these Forge inputs")
                            for line in log))
        # One object cache spans the listings: no git object is read twice.
        objects = [call for call in github.calls if call.startswith("git/")]
        self.assertEqual(len(objects), len(set(objects)))
        self.assertEqual(objects.count(f"git/commits/{THIRD}"), 1)

    def test_dispatch_before_a_required_input_existed_cannot_mask_a_late_match(self):
        for path in (forge.WORKBOOK_ENCODER, M + "console/"):
            with self.subTest(path):
                github = self.evidence_github()
                github.commit(THIRD, {p: v for p, v in BASE_TREE.items() if not p.startswith(path)})
                github.hidden = {FORGE_RUN: 1}
                result, sleeps, _ = self.evidence(github)
                self.assertEqual(sleeps, [15])
                self.assertEqual((result["run_id"], result["head_sha"]), (FORGE_RUN, OTHER))

    def test_missing_input_at_the_release_commit_still_refuses_before_listing(self):
        github = self.evidence_github()
        github.commit(SHA, {p: v for p, v in BASE_TREE.items() if p != forge.WORKBOOK_ENCODER})
        result, sleeps, _ = self.evidence(github)
        self.assertIsInstance(result, forge.ProtocolError)
        self.assertIn(f"{forge.WORKBOOK_ENCODER} is not a file at {SHA}", str(result))
        self.assertEqual((len(github.listings), sleeps), (0, []))

    def test_failed_historical_tree_read_cannot_be_treated_as_an_absent_input(self):
        for failure in ("listing truncated", "access denied"):
            with self.subTest(failure):
                github = self.evidence_github()
                github.hidden = {FORGE_RUN: 1}
                tree = f"git/trees/{github.commits[THIRD]}"
                original = github.api

                def api(endpoint, **kwargs):
                    if endpoint.endswith(tree):
                        if failure == "access denied":
                            raise forge.ProtocolError(failure)
                        return {"tree": [], "truncated": True}
                    return original(endpoint, **kwargs)

                with mock.patch.object(github, "api", api):
                    result, sleeps, _ = self.evidence(github)
                self.assertIsInstance(result, forge.ProtocolError)
                self.assertIn(failure, str(result))
                self.assertEqual((len(github.listings), sleeps), (1, []))

    def test_incomplete_history_never_counts_as_green_evidence(self):
        github = self.evidence_github()
        github.commit(THIRD, {p: v for p, v in BASE_TREE.items() if p != forge.WORKBOOK_ENCODER})
        github.hidden = {FORGE_RUN: 1000}
        result, sleeps, _ = self.evidence(github)
        self.assertIsInstance(result, forge.ProtocolError)
        self.assertIn(f"files:{forge.WORKBOOK_ENCODER}", str(result))
        self.assertIn("Dispatch meta-installer.yml", str(result))
        self.assertEqual(len(sleeps), 39)

    def test_forge_evidence_never_listed_refuses_after_the_budget_with_the_text_of_one_read(self):
        github = self.evidence_github()
        github.hidden = {FORGE_RUN: 1000}
        result, sleeps, log = self.evidence(github)
        self.assertEqual(str(result), "no green dispatched Forge run (backend and frontend) tested the Forge inputs at "
                                      f"{SHA}; the newest green run {FORGE_RUN - 1} differs in trees:{M}console. "
                                      "Dispatch meta-installer.yml for this commit, then rerun the candidate "
                                      "(after 40 reads over 585 s)")
        self.assertEqual((len(github.listings), sleeps, len(log)), (40, [15] * 39, 40))

    def test_a_run_evaluated_on_every_listing_downloads_into_a_folder_per_listing(self):
        github = FakeGitHub()
        github.commit(SHA, BASE_TREE)
        github.commit(OTHER, BASE_TREE)
        github.forge_run(FORGE_RUN, OTHER, toolchain={"backend": {"python": "Python 3.13.1", "node": "v22.21.1"},
                                                      "frontend": {"python": "Python 3.12.3", "node": "v22.21.1"}})
        github.forge_run(FORGE_RUN + 1, SHA)
        github.hidden = {FORGE_RUN + 1: 2}
        result, sleeps, _ = self.evidence(github)
        self.assertEqual((result["run_id"], result["head_sha"], sleeps), (FORGE_RUN + 1, SHA, [15, 15]))

    def artifacts(self, *listings, names=None):
        names = names or [forge.package_artifact_name(target, ATTEMPT) for target in forge.TARGETS]
        return self.outcome(lambda: forge.candidate_artifacts(RUN, names),
                            *([{"artifacts": listing}] for listing in listings))

    def test_the_artifact_listing_is_re_read_until_every_package_is_listed(self):
        linux, macos = package_artifact("linux-x86_64", 11), package_artifact("macos-arm64", 12)
        result, reads, sleeps, log = self.artifacts([], [linux], [linux, macos])
        self.assertEqual((result, sleeps), ({linux["name"]: linux, macos["name"]: macos}, [15, 15]))
        self.assertEqual(reads, [f"actions/runs/{RUN}/artifacts?per_page=100"] * 3)
        self.assertEqual(log, [
            f"candidate artifacts: repos/{REPO}/actions/runs/{RUN}/artifacts?per_page=100: read 1/40 missed at 0 s: "
            f"{linux['name']}, {macos['name']} not listed",
            f"candidate artifacts: repos/{REPO}/actions/runs/{RUN}/artifacts?per_page=100: read 2/40 missed at 15 s: "
            f"{macos['name']} not listed"])

    def test_a_package_never_listed_refuses_after_the_budget_with_the_text_of_one_read(self):
        result, reads, sleeps, log = self.artifacts([package_artifact("macos-arm64", 12)])
        self.assertEqual(str(result),
                         "missing package artifact installer-package-linux-x86_64-1 (after 40 reads over 585 s)")
        self.assertEqual((len(reads), sleeps, len(log)), (40, [15] * 39, 40))

    def test_duplicate_artifact_names_refuse_at_once(self):
        result, reads, sleeps, log = self.artifacts([package_artifact(), package_artifact()], [package_artifact()],
                                                    names=[package_artifact()["name"]])
        self.assertEqual((str(result), len(reads), sleeps, log),
                         ("duplicate artifact names in the candidate run", 1, [], []))


class PublishTests(unittest.TestCase):
    def publish(self, directory, *, manifest=None, existing=None, latest_after="v0.9.3", selection_sha=None,
                review=None, observed=None):
        """review(selected, manifest) returns the dispatch's review env; default: the exact candidate's."""
        manifest = manifest or manifest_value()
        manifest_bytes = json.dumps(manifest).encode()
        selected = selection_value(selection_sha or sha256(manifest_bytes))
        review_inputs = (review or (lambda s, m: review_env(json.dumps(projection_value(s, m)).encode())))(
            selected, manifest)
        artifacts = {90: {forge.MANIFEST: manifest_bytes, forge.MANIFEST_PROVENANCE: b"manifest bundle"},
                     11: package_members()}
        calls, uploads, latest = [], [], ["v0.9.3", latest_after]
        published, readbacks, stdout = {}, [], io.StringIO()
        if observed is not None:
            observed.update(calls=calls, uploads=uploads, published=published, readbacks=readbacks,
                            selected=selected, review=review_inputs)
        state = {"release": existing}

        def upload(tag, path):
            uploads.append(path.name)
            published[path.name] = path.read_bytes()

        def readback(release, expected, *_):
            calls.append(["readback"])
            readbacks.append({name: path.read_bytes() for name, path in expected.items() if name == forge.SELECTION})

        def api(endpoint, *, pages=False):
            if endpoint.endswith(f"actions/runs/{RUN}"):
                return {"head_sha": SHA}
            if endpoint.endswith("releases/latest"):
                return {"tag_name": latest.pop(0)}
            raise AssertionError(endpoint)

        def run(argv, **_):
            calls.append(argv)
            if argv[:3] == ["gh", "release", "create"]:
                state["release"] = {"id": 700, "draft": True, "prerelease": True}
            elif argv[:2] == ["gh", "api"]:
                state["release"] = {"id": 700, "draft": False, "prerelease": True}
            return b""

        def download(identity, run_info, work):
            return artifact_zip(work / f"artifact-{identity['id']}.zip", artifacts[identity["id"]])

        inventory = {} if existing is None else existing.get("inventory", {})
        patches = [
            mock.patch.object(forge.rc, "api", api), mock.patch.object(forge.rc, "run", run),
            mock.patch.object(forge.rc, "verify_run", lambda *a, **k: {"id": RUN}),
            mock.patch.object(forge.rc, "download_artifact", download),
            mock.patch.object(forge.rc, "verify_provenance", lambda *a, **k: None),
            mock.patch.object(forge.rc, "verify_remote_tag", lambda tag, sha: calls.append(["tag", tag, sha])),
            mock.patch.object(forge.rc, "release_for_tag", lambda tag: state["release"]),
            mock.patch.object(forge.rc, "newly_created_release_for_tag", lambda tag: state["release"]),
            mock.patch.object(forge.rc, "release_inventory", lambda release: dict(inventory) if release is existing else {}),
            mock.patch.object(forge.rc, "download_release_inventory",
                              lambda inv, folder: (folder.mkdir(), [(folder / n).write_bytes(existing["bytes"][n])
                                                                    for n in inv])),
            mock.patch.object(forge.rc, "upload", upload),
            mock.patch.object(forge.rc, "readback", readback),
            mock.patch.object(forge, "recheck_forge_ci", lambda value: calls.append(["forge_ci"])),
        ]
        env = {"RELEASE_MODE": "publish", "ARTIFACT_SELECTION": json.dumps(selected), **review_inputs}
        with contextlib.ExitStack() as stack:
            for patch in patches:
                stack.enter_context(patch)
            stack.enter_context(environment(**env))
            stack.enter_context(working_directory(directory))
            stack.enter_context(contextlib.redirect_stdout(stdout))
            try:
                forge.publish(None)
            finally:
                if observed is not None:
                    observed["stdout"] = stdout.getvalue()
        return calls, uploads

    def test_publication_is_a_bound_prerelease_that_never_becomes_latest(self):
        with fixture_directory() as directory:
            calls, uploads = self.publish(directory)
        create = next(call for call in calls if call[:3] == ["gh", "release", "create"])
        for flag in ("--verify-tag", "--draft", "--prerelease", "--latest=false"):
            self.assertIn(flag, create)
        self.assertEqual(create[3], TAG)
        patch = next(call for call in calls if call[:2] == ["gh", "api"])
        self.assertEqual(patch[2:5], ["--method", "PATCH", f"repos/{REPO}/releases/700"])
        self.assertEqual(patch[5:], ["-F", "draft=false", "-F", "prerelease=true", "-f", "make_latest=false"])
        self.assertEqual(uploads[0], forge.SELECTION)
        self.assertEqual(sorted(uploads), sorted([forge.SELECTION, forge.MANIFEST, forge.MANIFEST_PROVENANCE,
                                                  *package_members()]))
        self.assertIn(["forge_ci"], calls)
        self.assertEqual(calls.count(["readback"]), 2)
        self.assertLess(calls.index(create), calls.index(patch))

    def test_publication_refusals(self):
        branch = manifest_value(ref="refs/heads/ci/dry")
        cases = {
            "branch candidate": ({"manifest": branch}, "only a main candidate"),
            "selection bytes": ({"selection_sha": "0" * 64}, "differ from the accepted selection"),
            "published release": ({"existing": {"id": 5, "draft": False}}, "already published"),
            "foreign draft asset": ({"existing": {"id": 5, "draft": True, "inventory": {"other.zip": {}},
                                                  "bytes": {"other.zip": b"x"}}}, "unrecognized assets"),
            "latest moved": ({"latest_after": "v0.9.4"}, "latest release changed from v0.9.3"),
            "latest became the installer": ({"latest_after": TAG}, "not a Core release"),
        }
        for label, (options, message) in cases.items():
            with self.subTest(label), fixture_directory() as directory, \
                    self.assertRaisesRegex(forge.ProtocolError, message):
                self.publish(directory, **options)

    def test_the_candidate_review_gate_passes_and_the_selection_stays_identity_only(self):
        observed = {}
        with fixture_directory() as directory:
            self.publish(directory, observed=observed)
        digest = observed["review"]["CANDIDATE_REVIEW_SHA256"]
        self.assertIn(f"candidate acceptance gate passed: review {digest}\n", observed["stdout"])
        # The public SELECTION asset: its serialized bytes and their readback are the identity-only selection.
        identity = forge.rc.json_bytes(observed["selected"])
        self.assertEqual(observed["published"][forge.SELECTION], identity)
        self.assertEqual(observed["readbacks"], [{forge.SELECTION: identity}] * 2)
        self.assertEqual(set(json.loads(identity)), {"schema_version", "kind", "repository", "run_id", "run_attempt",
                                                     "manifest_artifact"})
        # The projection is neither published nor printed; only its SHA-256 is.
        printed = observed["stdout"] + json.dumps(observed["calls"])
        projection = base64.b64decode(observed["review"]["CANDIDATE_REVIEW"])
        for secret in (*JOIN_DIGESTS.values(), forge.REVIEW_SCHEMA, observed["review"]["CANDIDATE_REVIEW"]):
            self.assertNotIn(secret, printed)
        for data in observed["published"].values():
            self.assertNotIn(projection, data)
            for value in JOIN_DIGESTS.values():
                self.assertNotIn(value.encode(), data)
        self.assertEqual(sorted(observed["uploads"]), sorted([forge.SELECTION, forge.MANIFEST, forge.MANIFEST_PROVENANCE,
                                                              *package_members()]))

    def test_the_candidate_review_gate_refuses_before_any_write(self):
        def changed(change, raw=None):
            def review(selected, manifest):
                value = projection_value(selected, manifest)
                change(value)
                return review_env(raw(value) if raw else json.dumps(value).encode())
            return review

        def other_candidate(selected, manifest):
            # Forge's counterexample: a genuinely accepted projection for candidate A, dispatched
            # with a selection for candidate B that is otherwise consistent.
            accepted_for_a = projection_value({**selected, "run_id": RUN + 7,
                                               "manifest_artifact": {**selected["manifest_artifact"],
                                                                     "manifest_sha256": "ab" * 32}}, manifest)
            return review_env(json.dumps(accepted_for_a).encode())

        def nested(*keys, value):
            def change(projection):
                item = projection
                for key in keys[:-1]:
                    item = item[key]
                item[keys[-1]] = value
            return change

        cases = {
            "another candidate": (other_candidate, "accepts another candidate"),
            "another attempt": (changed(nested("candidate", "run_attempt", value=ATTEMPT + 1)), "another candidate"),
            "another manifest": (changed(nested("candidate", "manifest_sha256", value="6f" * 32)), "another candidate"),
            "sha mismatch": (lambda s, m: review_env(json.dumps(projection_value(s, m)).encode(), "0" * 64),
                             "differ from their SHA-256"),
            "no review": (lambda s, m: {}, "candidate review SHA-256"),
            "not base64": (lambda s, m: {"CANDIDATE_REVIEW": "!not base64!", "CANDIDATE_REVIEW_SHA256": "0" * 64},
                           "not base64"),
            "not JSON": (lambda s, m: review_env(b"{\"schema\":"), "not strict JSON"),
            "duplicate key": (changed(lambda v: None, raw=lambda v: json.dumps(v).encode()[:-1] + b', "verdict": "accepted"}'),
                              "duplicate JSON key"),
            "outcome failed": (changed(nested("outcomes", "a5_join", value="failed")), "a5_join outcome is not accepted"),
            "outcome unresolved": (changed(nested("outcomes", "guide_join", value="unresolved")),
                                   "guide_join outcome is not accepted"),
            "verdict failed": (changed(nested("verdict", value="failed")), "verdict is not accepted"),
            "missing join": (changed(lambda v: v["joins"].pop("guide_join")), "joins fields"),
            "package mismatch": (changed(nested("candidate", "packages", "linux-x86_64", value="7a" * 32)),
                                 "other package digests"),
            "package target": (changed(lambda v: v["candidate"].__setitem__("packages", {"macos-arm64": "7a" * 32})),
                               "other package digests"),
            "extra key": (changed(lambda v: v.__setitem__("note", "x")), "candidate review fields"),
            "uppercase digest": (changed(nested("joins", "a5_join", value="1A" * 32)), "a5_join SHA-256"),
            "bool run id": (changed(nested("candidate", "run_id", value=True)), "positive integer"),
            "nonpositive run id": (changed(nested("candidate", "run_id", value=0)), "positive integer"),
            "oversize": (lambda s, m: review_env(b" " * (forge.MAX_REVIEW_BYTES + 1)), "exceeds 64 KiB"),
        }
        for label, (review, message) in cases.items():
            observed = {}
            with self.subTest(label), fixture_directory() as directory:
                with self.assertRaisesRegex(forge.ProtocolError, message):
                    self.publish(directory, review=review, observed=observed)
                self.assertFalse([call for call in observed["calls"]
                                  if call[:3] == ["gh", "release", "create"] or call[:2] == ["gh", "api"]
                                  or call[:1] in (["tag"], ["readback"])])
                self.assertEqual(observed["uploads"], [])
                self.assertNotIn("candidate acceptance gate passed", observed["stdout"])

    def test_the_candidate_selection_is_still_emitted_identity_only(self):
        manifest = manifest_value()
        with fixture_directory() as directory:
            path = directory / forge.MANIFEST
            path.write_bytes(forge.rc.json_bytes(manifest))
            out = io.StringIO()
            args = forge.parse_args(["selection", "--manifest-file", str(path), "--artifact-id", "90",
                                     "--artifact-digest", "8" * 64])
            with environment(GITHUB_STEP_SUMMARY=""), contextlib.redirect_stdout(out):
                forge.selection(args)
            emitted = forge.validate_selection(forge.rc.parse_json(out.getvalue()))
        self.assertEqual(emitted, selection_value(sha256(forge.rc.json_bytes(manifest))))

    def test_the_published_verify_command_pins_main_and_the_source(self):
        notes = forge.release_notes(manifest_value())
        self.assertIn(f"--signer-workflow {REPO}/{forge.WORKFLOW} --source-ref refs/heads/main "
                      f"--source-digest {SHA}`", notes)
        guide = (ROOT / "installer/RELEASING.md").read_text()
        self.assertIn("  --source-ref refs/heads/main\n", guide)
        self.assertIn("`git push origin meta-installer-v<version>`", guide)
        self.assertIn("--signer-workflow lukacf/meerkat/.github/workflows/meta-installer-release.yml", guide)

    def test_a_draft_holding_another_candidates_receipt_is_refused(self):
        existing = {"id": 5, "draft": True, "inventory": {forge.SELECTION: {}},
                    "bytes": {forge.SELECTION: json.dumps(selection_value("1" * 64)).encode()}}
        with fixture_directory() as directory, self.assertRaisesRegex(forge.ProtocolError, "draft asset conflict"):
            self.publish(directory, existing=existing)


class RebindingTests(unittest.TestCase):
    def test_only_this_scripts_copy_of_release_candidate_checks_forge_release(self):
        self.assertEqual(forge.rc.WORKFLOW, ".github/workflows/meta-installer-release.yml")
        self.assertEqual(forge.rc.REPOSITORY, "lukacf/meerkat")
        meta = load(f"release_candidate_{uuid.uuid4().hex}", ROOT / "scripts/release-candidate.py")
        self.assertEqual(meta.WORKFLOW, ".github/workflows/meta-release.yml")
        self.assertEqual(meta.REPOSITORY, "lukacf/meerkat")
        self.assertEqual(release_tests.release_candidate.WORKFLOW, ".github/workflows/meta-release.yml")

    def test_verify_package_files_binds_the_checksum_and_the_attestation_ref(self):
        with fixture_directory() as directory:
            folder = directory / "package"
            folder.mkdir()
            for name, data in package_members().items():
                (folder / name).write_bytes(data)
            seen = []
            with mock.patch.object(forge.rc, "verify_provenance", lambda *a, **k: seen.append((a[2:], k))):
                record = forge.verify_package_files(folder, VERSION, "linux-x86_64", SHA, RUN, ATTEMPT, "refs/heads/x")
            self.assertEqual(record, {"target": "linux-x86_64", "name": forge.package_name(VERSION, "linux-x86_64"),
                                      "size": len(b"package bytes"), "sha256": sha256(b"package bytes")})
            self.assertEqual(seen, [((SHA, RUN, ATTEMPT), {"ref": "refs/heads/x"})])
            (folder / (forge.package_name(VERSION, "linux-x86_64") + ".sha256")).write_text("0" * 64 + "  x\n")
            with mock.patch.object(forge.rc, "verify_provenance", lambda *a, **k: None), \
                    self.assertRaisesRegex(forge.ProtocolError, "checksum file mismatch"):
                forge.verify_package_files(folder, VERSION, "linux-x86_64", SHA, RUN, ATTEMPT, "refs/heads/x")




def with_native_programs(entry):
    programs = {}
    for role in ("collection", "provider"):
        programs[role] = {"executable": f"native/{role}/program", "evidence": f"native/{role}/evidence.json"}
        for kind, name in programs[role].items():
            entry["files"][name] = pin((role + " " + kind).encode(), url=URL + role + "-" + kind)
    entry["native_programs"] = programs
    return entry


class NativeProgramInputTests(unittest.TestCase):
    def test_native_roles_are_explicit_separate_linux_inputs(self):
        guide = inputs()["guide"]
        forge.validate_target("linux-x86_64", with_native_programs(target_inputs()), guide)
        for defect in ("mac", "unknown", "missing", "alias", "product", "guide", "guide client", "empty"):
            with self.subTest(defect=defect):
                target = "macos-arm64" if defect == "mac" else "linux-x86_64"
                entry = with_native_programs(target_inputs(target))
                programs = entry["native_programs"]
                if defect == "unknown":
                    programs["unknown"] = programs["collection"]
                elif defect == "missing":
                    programs["collection"].pop("evidence")
                elif defect == "alias":
                    programs["provider"]["executable"] = programs["collection"]["executable"]
                elif defect in {"guide", "product"}:
                    programs["collection"]["executable"] = "guide/rpc_gateway" if defect == "guide" else "product/catalog.json"
                elif defect == "guide client":
                    programs["collection"]["evidence"] = GUIDE_WHEEL_NAME
                elif defect == "empty":
                    entry["native_programs"] = {}
                with self.assertRaises(forge.ProtocolError):
                    forge.validate_target(target, entry, guide)

    def test_package_command_passes_exact_native_pins_to_owner_packager(self):
        from types import SimpleNamespace
        value = inputs()
        entry = with_native_programs(value["targets"]["linux-x86_64"])
        artifact_type = forge.launchkit_module("runtime_candidates").ArtifactFile
        exact_type = forge.launchkit_module("connect_installer_caller").ExactFile
        packager = mock.Mock(return_value={"native_target": "linux-x86_64"})
        modules = {
            "runtime_candidates": SimpleNamespace(ArtifactFile=artifact_type),
            "connect_installer_caller": SimpleNamespace(ExactFile=exact_type),
            "bootstrap": SimpleNamespace(SelectedGuideRuntime=lambda **kwargs: SimpleNamespace(**kwargs)),
            "guide_sdk": SimpleNamespace(SELECTED_VERSION=GUIDE_VERSION),
            "packaged_runtime": SimpleNamespace(relocate_selection=lambda *_: object()),
            "product_distribution": SimpleNamespace(package=packager)}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            args = SimpleNamespace(target="linux-x86_64", inputs_dir=root,
                output=root / forge.package_name("0.3.0", "linux-x86_64"))
            with mock.patch.object(forge, "load_inputs", return_value=value), \
                    mock.patch.object(forge, "forge_version", return_value="0.3.0"), \
                    mock.patch.object(forge, "launchkit_module", side_effect=modules.__getitem__), \
                    contextlib.redirect_stdout(io.StringIO()):
                forge.package(args)
            passed = packager.call_args.kwargs["native_programs"]
            self.assertEqual(set(passed), {"collection", "provider"})
            for role, pins in entry["native_programs"].items():
                for kind, name in pins.items():
                    self.assertEqual(passed[role][kind], artifact_type(root / name,
                        entry["files"][name]["size"], entry["files"][name]["sha256"]))
            # The Guide's client is the release's pinned wheel among the fetched inputs.
            client = entry["files"][entry["guide_sdk"]]
            self.assertEqual(packager.call_args.kwargs["guide_wheel"],
                             artifact_type(root / entry["guide_sdk"], client["size"], client["sha256"]))

    def test_package_command_refuses_inputs_of_another_release_with_both_releases_named(self):
        from types import SimpleNamespace
        value = inputs()

        def unused(name):
            self.assertEqual(name, "guide_sdk", "inputs of another release are refused before anything is selected")
            return SimpleNamespace(SELECTED_VERSION="0.9.1")

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            args = SimpleNamespace(target="linux-x86_64", inputs_dir=root,
                output=root / forge.package_name("0.3.0", "linux-x86_64"))
            with mock.patch.object(forge, "load_inputs", return_value=value), \
                    mock.patch.object(forge, "forge_version", return_value="0.3.0"), \
                    mock.patch.object(forge, "launchkit_module", side_effect=unused), \
                    self.assertRaises(forge.ProtocolError) as refused:
                forge.package(args)
            self.assertEqual(str(refused.exception),
                f"Forge 0.3.0 runs its guide on Meta 0.9.1; the release inputs select the guide of Meta "
                f"{GUIDE_VERSION}. Record Meta 0.9.1's pins in installer/release/forge-release-inputs.json before "
                "packaging.")
            self.assertEqual(list(root.iterdir()), [])

    def test_fetch_preserves_native_bytes_and_separate_modes(self):
        value = inputs()
        entry = with_native_programs(value["targets"]["linux-x86_64"])
        helper = FetchTests()
        served = helper.served()
        for role, pins in entry["native_programs"].items():
            for kind, name in pins.items():
                served[entry["files"][name]["url"]] = (role + " " + kind).encode()
        with fixture_directory() as directory:
            git_fixture(directory, value)
            output = helper.fetch(directory, served)
            for role, pins in entry["native_programs"].items():
                for kind, name in pins.items():
                    self.assertEqual((output / name).read_bytes(), (role + " " + kind).encode())
                    self.assertEqual((output / name).stat().st_mode & 0o777, 0o700 if kind == "executable" else 0o600)

if __name__ == "__main__":
    unittest.main()
