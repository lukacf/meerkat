#!/usr/bin/env python3
"""Meta's installer release protocol: attested packages in their own release.

The installer ships beside Meta, not inside Meta's release: a
meta-installer-v<version> tag (the version in installer/pyproject.toml), its
own attested candidate manifest, and its own GitHub release in the monorepo,
published as a prerelease that is never the repository's latest (Core's
release stays the latest). Meta's meta-release.yml and release-candidate.py
are not involved. This script loads release-candidate.py read-only for its
strict JSON, GitHub API, artifact, attestation and release helpers, and
rebinds the copy it loaded to this protocol's workflow,
.github/workflows/meta-installer-release.yml.

Modes (workflow_dispatch only):
  candidate: build each target's package from the pinned inputs, verify it,
    attest it, and bind the set in an attested installer-candidate-manifest.json.
    Any branch can build one as a dry run. Only a main candidate whose exact
    main CI run is green can be published: publication verifies every run and
    attestation against main.
  publish: release an accepted candidate under its operator-pushed
    meta-installer-v<version> tag. It adds the exact attested bytes to a
    draft, reads them back, then publishes the draft as a prerelease that is
    not latest.

A candidate does not rerun the installer's own suite. It binds a green
dispatched run of the installer workflow (.github/workflows/meta-installer.yml,
jobs backend and frontend) that tested exactly the installer inputs at its
commit: the trees of meta/installer, meta/console, meta/packages/console-core,
meta/packages/console-components and meta/sdk/python, the workflow itself, the
lockfiles, installer requirements and vendored wheels, the gateway source whose
shutdown horizon an installer test pins, the shared Connect workbook encoder,
and a toolchain that fits the
workflow's declared versions. A pull request run never counts: it tests
GitHub's merge of its head into the base (refs/pull/N/merge), not its head
commit. If no dispatched run did, it refuses until the installer workflow is
dispatched for that commit. That run tested the commit's own meta/sdk/python,
while each package carries the published client wheel of the Guide's Meta
release, so the candidate and its publication also refuse unless that tree is
the one at the Guide's release commit (guide.meta_source in the inputs).

Paths: git reads at a commit name repository paths (Meta's tree under meta/);
checkout reads (ROOT) name paths under Meta's own directory.

Inputs (installer/release/forge-release-inputs.json, schema 1): per target,
every file the packager reads, each pinned by size and SHA-256 and taken
from this checkout (installer/release/inputs/) or from an allowlisted public
release or PyPI URL, plus the owner's product selection and the Guide's Meta
release: its version, which Core shares, and its release commit. The Guide
runs the workspace's own Meta release, so a target's gateway is that
release's rpc_gateway asset from the monorepo and its guide_sdk is that
release's meerkat-meta wheel on PyPI. A target's optional ordinary_gateway
names the pinned Meta rpc_gateway release asset of the selection's Meta
version; the package then also builds applications without a connection
setup helper.

Selections are strict JSON objects:
  forge-accepted-candidate: schema_version=1, kind, repository, run_id,
    run_attempt, manifest_artifact={id, digest, manifest_sha256}.
  The selection names only the candidate. Publication also takes Forge's
  candidate review projection, forge-candidate-review-v1: its exact bytes
  (base64) and their SHA-256, given separately. The projection is
  candidate={run_id, run_attempt, manifest_sha256, packages={target: sha256}},
  joins={a5_join, application_join, guide_join: sha256 of each original join
  record}, outcomes={the same three: "accepted"} and verdict "accepted".
  Before any tag or release write, publication hashes the decoded bytes
  against their SHA-256, parses them strictly, and derives the accepted
  candidate from them: its run, attempt and manifest must be the selection's,
  and its package map the candidate manifest's. Only the projection's SHA-256
  is printed; the projection is not published.
"""

import argparse
import base64
import importlib
import importlib.util
import itertools
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import sys
import tarfile
import time
import tomllib
import urllib.error
import urllib.request
import zipfile


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "release_candidate", Path(__file__).with_name("release-candidate.py")
)
assert SPEC is not None and SPEC.loader is not None
rc = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rc)

WORKFLOW = ".github/workflows/meta-installer-release.yml"
# release-candidate.py checks runs and attestations against its WORKFLOW.
# This process's copy of it checks the installer's release workflow instead;
# Meta's release runs never load this script, so their copy keeps
# meta-release.yml. Both name the monorepo, lukacf/meerkat.
rc.WORKFLOW = WORKFLOW
# Meta's directory in the repository. Git reads at a commit (inputs, the
# version, the evidence tuple) name repository paths; checkout reads (ROOT)
# name paths under Meta's directory.
META_DIR = "meta/"

require, ProtocolError = rc.require, rc.ProtocolError
MAIN = rc.MAIN
INPUTS = "installer/release/forge-release-inputs.json"
INPUTS_DIR = "installer/release/inputs/"
PYPROJECT = "installer/pyproject.toml"
TARGETS = ("linux-x86_64", "macos-arm64")
# Each Forge target's Meta native release asset triple.
GATEWAY_TRIPLES = {"linux-x86_64": "x86_64-unknown-linux-gnu", "macos-arm64": "aarch64-apple-darwin"}
TAG_PREFIX = "meta-installer-v"
MANIFEST = "installer-candidate-manifest.json"
MANIFEST_PROVENANCE = "installer-manifest-provenance.jsonl"
SELECTION = "installer-candidate-selection.json"
PRODUCT_SELECTION_FORMAT = "forge-meta-toolkit-runtime-selection-v1"
SELECTED_ARTIFACTS = ("assembly", "meta_wheel", "toolkit_wheel", "dependency_requirements", "model_catalog")
VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?")
# GitHub refuses a release asset of 2 GiB or more.
MAX_ASSET = 2 * 1024**3 - 1
MAX_INPUT = 2 * 1024**3 - 1
MAX_INPUT_FILES = 512
# The packager's own bounds (launchkit/product_distribution.py), plus its manifest.
MAX_PACKAGE_FILES = 8192 + 1
MAX_PACKAGE_TOTAL = 4 * 1024**3 + 64 * 1024**2
ALLOWED_URLS = (
    # The monorepo's releases (Meta's meta-v and Connect's connect-v tags),
    # and the standalone repositories' releases made before it.
    "https://github.com/lukacf/meerkat/releases/download/",
    "https://github.com/lukacf/meerkat-meta/releases/download/",
    "https://github.com/lukacf/meerkat-connect/releases/download/",
    "https://files.pythonhosted.org/packages/",
)
PYPI_FILES = "https://files.pythonhosted.org/packages/"
DOWNLOAD_ATTEMPTS = 3
# A release reuses the green run of the installer workflow (backend and
# frontend) that tested exactly the installer inputs at the release commit:
# these trees, files, lockfiles and vendored wheels, and the toolchain the
# workflow declares.
INSTALLER_CI = ".github/workflows/meta-installer.yml"
EVIDENCE_TREES = tuple(META_DIR + path for path in (
    "console", "installer", "packages/console-components", "packages/console-core", "sdk/python"))
# The Meta SDK the installer workflow tests: a release commit's must be the
# tree of the Guide's Meta release commit, whose published wheel a package carries.
GUIDE_SDK_TREE = META_DIR + "sdk/python"
WORKBOOK_ENCODER = "connect/crates/meerkat-connect/examples/workbook/xlsx.mjs"
# The backend tests read these from the same checkout as the installer.
# See test_installer_record_release, test_portable_team and test_game_studio_guide.
BACKEND_INPUTS = (
    ".github/workflows/meta-installer-record.yml",
    "connect/crates/meerkat-connect/tests/fixtures/portable/briefing.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/paired.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/studio.json",
    "connect/crates/meerkat-connect/tests/fixtures/portable/team.json",
    "connect/crates/meerkat-connect/tests/provisioning/studio.json",
)
EVIDENCE_FILES = (INSTALLER_CI, WORKBOOK_ENCODER, *BACKEND_INPUTS, *(META_DIR + path for path in (
    "console/package-lock.json", "installer/web/package-lock.json",
    # test_gateway_shutdown_horizon.py checks the gateway's advertised horizon.
    "crates/meerkat-meta/src/rpc_gateway.rs",
    # The macOS and Slack installer harnesses share this launcher.
    "scripts/colony-macos-live.py",
    # The launcher tests import the native download builder.
    "scripts/connect-forge-downloads.py",
)))
EVIDENCE_JOBS = ("backend", "frontend")
TOOLCHAIN_FILE = "installer-toolchain.json"
MAX_EVIDENCE_RUNS = 30
# GitHub's workflow run and artifact listings are eventually consistent: for
# minutes at a time a listing can omit a run or an artifact that exists, and a
# run can report a stale status. A candidate read that misses is read again,
# REREAD_DELAY seconds apart, for up to REREAD_ATTEMPTS reads (10 minutes)
# before it refuses. A refusal that is not a lagging read, such as a red
# exact-main CI run or a mismatched run identity, stays immediate.
REREAD_ATTEMPTS = 40
REREAD_DELAY = 15
# rc.api runs `gh api` once and raises on any failure: inside a re-read, a 5xx
# response or a broken connection is a miss as well.
TRANSIENT_API = re.compile(r"gh api failed: .*(?:\bHTTP 5[0-9][0-9]\b|error connecting to|connection reset|"
                           r"connection refused|timeout|timed out|deadline exceeded|\bEOF\b|GOAWAY|broken pipe)",
                           re.I | re.S)


def package_name(version, target):
    return f"meta-installer-{version}-{target}.zip"


def provenance_name(version, target):
    return f"meta-installer-{version}-{target}-provenance.jsonl"


def package_members(version, target):
    name = package_name(version, target)
    return [name, name + ".sha256", provenance_name(version, target)]


def package_artifact_name(target, attempt):
    return f"installer-package-{target}-{attempt}"


def manifest_artifact_name(attempt):
    return f"installer-candidate-manifest-{attempt}"


def toolchain_artifact_name(job, attempt):
    return f"installer-toolchain-{job}-{attempt}"


SHARD_PLAN = re.compile(r"installer-shard-plan-([0-9]+)-([0-9]+)")
SHARD_MATRIX = re.compile(r"(?m)^        shard: \[([0-9, ]*)\]$")


def joined_attempts(artifacts, attempt, shards):
    """Why the backend shards of a Forge run's attempt are not that one
    attempt's executions, or None.

    The installer workflow's backend job takes each backend shard's newest
    execution across the run's attempts, so after a retry of some jobs a
    green attempt can rest on shard executions of earlier attempts. That
    serves a pull request's gate. A release binds the backend shards, the
    frontend and the backend job of one attempt: every shard the workflow
    declares (SHARDS, its matrix) must have planned in this attempt (each
    uploads installer-shard-plan-<shard>-<the attempt it ran in>), which is
    then its newest and the one the backend job took. The shards are the
    workflow's, not the listing's: a listing that omits a shard's plan must
    not make the run look like one attempt's.

    Not covered, here or before: the agent-team-live job, and likewise the
    cli-team-live job. The backend job needs both, but nothing a release
    reads says which attempt either ran in."""
    planned = {}
    for name in artifacts:
        match = SHARD_PLAN.fullmatch(name)
        if match:
            planned.setdefault(int(match.group(1)), set()).add(int(match.group(2)))

    def named(some):
        return ", ".join(str(shard) for shard in some)

    reasons = []
    undeclared = sorted(set(planned) - set(shards))
    if undeclared:
        reasons.append(f"lists a plan of backend shard {named(undeclared)}, which the installer workflow does not "
                       "declare")
    unlisted = [shard for shard in shards if shard not in planned]
    if unlisted:
        reasons.append(f"lists no plan of backend shard {named(unlisted)}")
    others = [shard for shard in shards if shard in planned and attempt not in planned[shard]]
    if others:
        reasons.append(f"took the plan of another attempt for backend shard {named(others)}")
    return "; ".join(reasons) or None


def write_outputs(values):
    if os.environ.get("GITHUB_OUTPUT"):
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as handle:
            for key, value in values.items():
                handle.write(f"{key}={value}\n")
    print(json.dumps(values, sort_keys=True))


def safe_name(value, label):
    require(isinstance(value, str) and 0 < len(value) <= 512, f"invalid {label}")
    path = PurePosixPath(value)
    require(not path.is_absolute() and path.as_posix() == value and "\\" not in value
            and all(part not in ("", ".", "..") and not part.startswith(".") for part in path.parts),
            f"unsafe {label}: {value!r}")
    return value


def safe_url(value):
    require(isinstance(value, str) and value.isascii() and value.startswith(ALLOWED_URLS)
            and not any(character in value for character in "?#\\ ")
            and "/../" not in value and not value.endswith("/.."),
            f"input URL is not an allowlisted public release or PyPI file: {value!r}")
    return value


def forge_version(revision="HEAD"):
    value = tomllib.loads(rc.git("show", f"{revision}:{META_DIR}{PYPROJECT}"))["project"]["version"]
    require(isinstance(value, str) and VERSION.fullmatch(value), "invalid Forge version in installer/pyproject.toml")
    return value


def validate_pin(pin, name):
    require(isinstance(pin, dict), f"input {name} must be an object")
    if "path" in pin:
        rc.exact_keys(pin, "path size sha256", f"input {name}")
        safe_name(pin["path"], f"input {name} path")
        require(pin["path"].startswith(INPUTS_DIR), f"input {name} must live under {INPUTS_DIR}")
    elif "member" in pin:
        rc.exact_keys(pin, "url archive_size archive_sha256 member size sha256", f"input {name}")
        safe_url(pin["url"])
        require(pin["url"].endswith(".tar.gz"), f"input {name} extracts only from a .tar.gz archive")
        rc.integer(pin["archive_size"], f"input {name} archive size")
        require(pin["archive_size"] <= MAX_INPUT, f"input {name} archive exceeds the input bound")
        rc.digest(pin["archive_sha256"], f"input {name} archive SHA-256")
        safe_name(pin["member"], f"input {name} archive member")
    else:
        rc.exact_keys(pin, "url size sha256", f"input {name}")
        safe_url(pin["url"])
    rc.integer(pin["size"], f"input {name} size")
    require(pin["size"] <= MAX_INPUT, f"input {name} exceeds the input bound")
    rc.digest(pin["sha256"], f"input {name} SHA-256")


def validate_target(target, entry, guide):
    keys = "files gateway guide_sdk selection paths"
    rc.exact_keys(entry, keys + "".join(" " + key for key in ("ordinary_gateway", "native_programs")
        if isinstance(entry, dict) and key in entry),
        f"{target} inputs")
    files = entry["files"]
    require(isinstance(files, dict) and 0 < len(files) <= MAX_INPUT_FILES, f"{target} needs pinned input files")
    for name, pin in files.items():
        safe_name(name, f"{target} input name")
        validate_pin(pin, name)
    require(entry["gateway"] in files, f"{target} guide gateway must be a pinned input")
    require(isinstance(entry["guide_sdk"], str) and entry["guide_sdk"] in files,
            f"{target} guide_sdk must be a pinned input")
    selection = entry["selection"]
    require(isinstance(selection, dict) and selection.get("format") == PRODUCT_SELECTION_FORMAT
            and selection.get("target") == target, f"{target} needs the owner's product selection for {target}")
    names = SELECTED_ARTIFACTS + (("source_manifest",) if "source_manifest" in selection else ())
    paths = entry["paths"]
    rc.exact_keys(paths, " ".join(("artifact_root", "dependency_wheels") + names), f"{target} paths")
    root = safe_name(paths["artifact_root"], f"{target} artifact root")

    def bound(name, artifact, label):
        require(isinstance(name, str) and name in files and name.startswith(root + "/"),
                f"{target} {label} is not a pinned input under its artifact root")
        require(isinstance(artifact, dict) and artifact.get("size") == files[name]["size"]
                and artifact.get("sha256") == files[name]["sha256"],
                f"{target} {label} differs between the selection and its pinned input")

    for key in names:
        bound(paths[key], selection.get(key), key)
    wheels, selected = paths["dependency_wheels"], selection.get("dependency_wheels")
    require(isinstance(wheels, list) and isinstance(selected, list) and wheels and len(wheels) == len(selected),
            f"{target} dependency wheels differ between the selection and its paths")
    for name, artifact in zip(wheels, selected):
        bound(name, artifact, "dependency wheel")
    require(not entry["gateway"].startswith(root + "/"), f"{target} guide gateway must stay outside the product root")
    require(not entry["guide_sdk"].startswith(root + "/"), f"{target} guide_sdk must stay outside the product root")
    # The Guide runs the workspace's own Meta release: that release's
    # rpc_gateway asset from the monorepo and its meerkat-meta wheel on PyPI,
    # never a standalone repository's release or a vendored wheel.
    version = guide["version"]
    gateway, client = files[entry["gateway"]], files[entry["guide_sdk"]]
    asset = f"meta-rpc-gateway-{version}-{GATEWAY_TRIPLES[target]}.tar.gz"
    require("member" in gateway and gateway["url"] == meta_release_urls(version, asset)[0]
            and gateway["member"] == "rpc_gateway",
            f"{target} guide gateway must be the Meta {version} rpc_gateway release asset for {target}")
    require("url" in client and "member" not in client and client["url"].startswith(PYPI_FILES)
            and client["url"].endswith(f"/meerkat_meta-{version}-py3-none-any.whl"),
            f"{target} guide_sdk must be the published meerkat-meta {version} wheel")
    if "ordinary_gateway" in entry:
        # The application's ordinary Meta RPC gateway: the release asset of the
        # selected Meta SDK's own version, never the guide's or a product file.
        ordinary = entry["ordinary_gateway"]
        require(isinstance(ordinary, str) and ordinary in files and ordinary != entry["gateway"]
                and not ordinary.startswith(root + "/"),
                f"{target} ordinary gateway must be a separate pinned input outside the product root")
        pin, meta = files[ordinary], selection.get("meta")
        version = meta.get("version") if isinstance(meta, dict) else None
        asset = f"meta-rpc-gateway-{version}-{GATEWAY_TRIPLES[target]}.tar.gz" if isinstance(version, str) else ""
        require(isinstance(version, str) and VERSION.fullmatch(version) and "member" in pin
                and pin["url"] in meta_release_urls(version, asset) and pin["member"] == "rpc_gateway",
                f"{target} ordinary gateway must be the Meta {version} rpc_gateway release asset for {target}")

    if "native_programs" in entry:
        programs = entry["native_programs"]
        require(target == "linux-x86_64" and isinstance(programs, dict) and bool(programs)
                and programs.keys() <= {"collection", "provider"},
                "supplemental native programs must name a Linux collection or provider")
        used = {entry["gateway"], entry["guide_sdk"], entry.get("ordinary_gateway")}
        for role, pins in programs.items():
            rc.exact_keys(pins, "executable evidence", f"{target} native {role}")
            for kind, name in pins.items():
                require(isinstance(name, str) and name in files and name not in used
                        and not name.startswith(root + "/"),
                        f"{target} native {role} {kind} must be a separate pinned input outside the product root")
                used.add(name)


def meta_release_urls(version, asset):
    """Where Meta's release of `version` publishes `asset`: the monorepo
    (meta-v tags) and, for releases made before it, the standalone
    repository (v tags)."""
    return (f"https://github.com/lukacf/meerkat/releases/download/meta-v{version}/{asset}",
            f"https://github.com/lukacf/meerkat-meta/releases/download/v{version}/{asset}")


def validate_inputs(value):
    rc.exact_keys(value, "schema_version kind guide targets", "Forge inputs")
    require(value["schema_version"] == 1 and value["kind"] == "forge-release-inputs", "unsupported Forge inputs")
    guide = value["guide"]
    rc.exact_keys(guide, "version core_version meta_source core_source", "guide inputs")
    for key in ("version", "core_version"):
        require(isinstance(guide[key], str) and VERSION.fullmatch(guide[key]), f"invalid guide {key}")
    for key in ("meta_source", "core_source"):
        rc.digest(guide[key], f"guide {key}", 40)
    # Meta and Core release together: one version from one release commit.
    require(guide["core_version"] == guide["version"] and guide["core_source"] == guide["meta_source"],
            "the guide's Meta and Core must be one release: the same version and release commit")
    targets = value["targets"]
    require(isinstance(targets, dict) and set(targets) <= set(TARGETS), "unknown Forge target")
    for target, entry in targets.items():
        validate_target(target, entry, guide)
    return value


def load_inputs(revision="HEAD"):
    return validate_inputs(rc.parse_json(rc.git("show", f"{revision}:{META_DIR}{INPUTS}")))


def target_inputs(target):
    targets = load_inputs()["targets"]
    require(target in targets, f"no pinned inputs for {target}")
    return targets[target]


REVIEW_SCHEMA = "forge-candidate-review-v1"
REVIEW_JOINS = ("a5_join", "application_join", "guide_join")
MAX_REVIEW_BYTES = 64 * 1024


def candidate_review():
    """Forge's candidate review projection for publication, from the two publish-only inputs:
    the projection's exact bytes (base64) and their separately given SHA-256. This proves only
    that the dispatch carried accepted projection bytes naming this candidate. The original join
    records behind joins and outcomes are read and checked by the dispatcher
    (meta/scripts/installer-publish-dispatch.py); a dispatch made by hand carries only what its caller
    supplied."""
    expected = rc.digest(os.environ.get("CANDIDATE_REVIEW_SHA256", ""), "candidate review SHA-256")
    encoded = os.environ.get("CANDIDATE_REVIEW", "")
    require(0 < len(encoded) <= 2 * MAX_REVIEW_BYTES, "publication needs the candidate review bytes")
    try:
        data = base64.b64decode(encoded, validate=True)
    except ValueError:
        raise ProtocolError("the candidate review is not base64") from None
    return parse_candidate_review(data, expected), expected


def parse_candidate_review(data, expected):
    """The projection's bytes match their expected SHA-256 before they are parsed; the parsed
    projection is strict at every level: exact keys, no duplicate keys, positive integer run
    identities, lowercase hex digests, and every outcome and the verdict "accepted"."""
    require(0 < len(data) <= MAX_REVIEW_BYTES, "the candidate review exceeds 64 KiB")
    require(rc.hash_bytes(data) == expected, "the candidate review bytes differ from their SHA-256")
    try:
        review = rc.parse_json(data.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        raise ProtocolError("the candidate review is not strict JSON") from None
    rc.exact_keys(review, "schema candidate joins outcomes verdict", "candidate review")
    require(review["schema"] == REVIEW_SCHEMA, f"the candidate review is not {REVIEW_SCHEMA}")
    candidate = review["candidate"]
    rc.exact_keys(candidate, "run_id run_attempt manifest_sha256 packages", "candidate review candidate")
    rc.integer(candidate["run_id"], "candidate review run ID")
    rc.integer(candidate["run_attempt"], "candidate review run attempt")
    rc.digest(candidate["manifest_sha256"], "candidate review manifest SHA-256")
    packages = candidate["packages"]
    require(isinstance(packages, dict) and packages and set(packages) <= set(TARGETS),
            "the candidate review packages must name Forge targets")
    for target, value in packages.items():
        rc.digest(value, f"candidate review {target} package SHA-256")
    rc.exact_keys(review["joins"], " ".join(REVIEW_JOINS), "candidate review joins")
    rc.exact_keys(review["outcomes"], " ".join(REVIEW_JOINS), "candidate review outcomes")
    for name in REVIEW_JOINS:
        rc.digest(review["joins"][name], f"candidate review {name} SHA-256")
        require(review["outcomes"][name] == "accepted", f"the candidate review's {name} outcome is not accepted")
    require(review["verdict"] == "accepted", "the candidate review verdict is not accepted")
    return review


def manifest_packages(manifest):
    """The candidate manifest's package map: target to package SHA-256."""
    return {item["target"]: item["sha256"] for item in manifest["packages"]}


def review_names_selection(review, selection):
    candidate = review["candidate"]
    require((candidate["run_id"], candidate["run_attempt"], candidate["manifest_sha256"])
            == (selection["run_id"], selection["run_attempt"], selection["manifest_artifact"]["manifest_sha256"]),
            "the candidate review accepts another candidate than the selection")


def validate_selection(value):
    rc.exact_keys(value, "schema_version kind repository run_id run_attempt manifest_artifact", "selection")
    require(value["schema_version"] == 1 and value["kind"] == "forge-accepted-candidate",
            "forge-accepted-candidate selection required")
    require(value["repository"] == rc.repository(), "selection repository mismatch")
    rc.integer(value["run_id"], "run ID")
    rc.integer(value["run_attempt"], "run attempt")
    rc.exact_keys(value["manifest_artifact"], "id digest manifest_sha256", "manifest artifact")
    rc.integer(value["manifest_artifact"]["id"], "manifest artifact ID")
    rc.digest(value["manifest_artifact"]["digest"], "manifest artifact digest")
    rc.digest(value["manifest_artifact"]["manifest_sha256"], "manifest SHA-256")
    return value


def validate_forge_ci(value):
    rc.exact_keys(value, "run_id run_attempt head_sha event tuple toolchain", "manifest Forge run")
    rc.integer(value["run_id"], "Forge run ID")
    rc.integer(value["run_attempt"], "Forge run attempt")
    rc.digest(value["head_sha"], "Forge run SHA", 40)
    require(value["event"] == "workflow_dispatch", "Forge evidence must be a dispatched installer workflow run")
    rc.exact_keys(value["tuple"], "trees files", "Forge inputs tuple")
    trees, files = value["tuple"]["trees"], value["tuple"]["files"]
    require(isinstance(trees, dict) and set(trees) == set(EVIDENCE_TREES)
            and isinstance(files, dict) and set(EVIDENCE_FILES) <= set(files), "incomplete Forge inputs tuple")
    for path, sha in [*trees.items(), *files.items()]:
        rc.digest(sha, f"{path} object ID", 40)
    toolchain = value["toolchain"]
    rc.exact_keys(toolchain, "declared " + " ".join(EVIDENCE_JOBS), "Forge toolchain")
    for name, versions in toolchain.items():
        rc.exact_keys(versions, "python node", f"{name} toolchain")
    require(toolchain_fits(toolchain["declared"], toolchain), "the Forge run's toolchain differs from the installer workflow")
    return value


def validate_manifest(value):
    rc.exact_keys(value, "schema_version kind repository source_sha version tag run_id run_attempt "
                  "workflow ci forge_ci inputs_sha256 packages", "Forge candidate manifest")
    require(value["schema_version"] == 1 and value["kind"] == "forge-candidate-manifest",
            "unsupported Forge candidate manifest")
    require(value["repository"] == rc.repository(), "manifest repository mismatch")
    rc.digest(value["source_sha"], "manifest source", 40)
    require(isinstance(value["version"], str) and VERSION.fullmatch(value["version"])
            and value["tag"] == TAG_PREFIX + value["version"], "manifest version/tag mismatch")
    rc.integer(value["run_id"], "run ID")
    attempt = rc.integer(value["run_attempt"], "run attempt")
    rc.exact_keys(value["workflow"], "path sha ref", "manifest workflow")
    require(value["workflow"]["path"] == WORKFLOW and value["workflow"]["sha"] == value["source_sha"]
            and isinstance(value["workflow"]["ref"], str) and value["workflow"]["ref"].startswith("refs/heads/"),
            "manifest workflow identity mismatch")
    if value["ci"] is not None:
        rc.exact_keys(value["ci"], "run_id run_attempt", "manifest CI run")
        rc.integer(value["ci"]["run_id"], "CI run ID")
        rc.integer(value["ci"]["run_attempt"], "CI run attempt")
    require((value["ci"] is None) == (value["workflow"]["ref"] != MAIN), "a main candidate binds its green CI run")
    validate_forge_ci(value["forge_ci"])
    rc.digest(value["inputs_sha256"], "inputs SHA-256")
    packages = value["packages"]
    require(isinstance(packages, list) and packages, "manifest names no packages")
    targets = []
    for package in packages:
        rc.exact_keys(package, "target name size sha256 artifact", "manifest package")
        target = package["target"]
        require(target in TARGETS and package["name"] == package_name(value["version"], target),
                "manifest package name/target mismatch")
        size = rc.integer(package["size"], "package size")
        require(size <= MAX_ASSET, "package exceeds GitHub's release asset limit")
        rc.digest(package["sha256"], "package SHA-256")
        rc.exact_keys(package["artifact"], "id name digest", "package artifact")
        rc.integer(package["artifact"]["id"], "package artifact ID")
        require(package["artifact"]["name"] == package_artifact_name(target, attempt), "package artifact name mismatch")
        rc.digest(package["artifact"]["digest"], "package artifact digest")
        targets.append(target)
    require(targets == sorted(set(targets)), "manifest packages must be unique and sorted by target")
    return value


def resolve():
    rc.repository()
    event, ref = os.environ.get("GITHUB_EVENT_NAME"), os.environ.get("GITHUB_REF", "")
    require(event == "workflow_dispatch", "Forge releases are dispatched, never pushed")
    mode = os.environ.get("RELEASE_MODE", "")
    require(mode in ("candidate", "publish"), "unknown Forge release mode")
    source, selected = os.environ.get("SOURCE_SHA", ""), os.environ.get("ARTIFACT_SELECTION", "")
    head = rc.digest(rc.git("rev-parse", "HEAD"), "checkout SHA", 40)
    require(head == os.environ.get("GITHUB_SHA") == os.environ.get("GITHUB_WORKFLOW_SHA"),
            "checkout/event/workflow SHA mismatch")
    if mode == "candidate":
        require(ref.startswith("refs/heads/"), "a candidate is dispatched from a branch")
        require(not selected, "a selection is only valid for publish")
        require(not os.environ.get("CANDIDATE_REVIEW") and not os.environ.get("CANDIDATE_REVIEW_SHA256"),
                "a candidate review is only valid for publish")
        require(rc.digest(source, "SOURCE_SHA", 40) == head, "SOURCE_SHA must be the dispatched commit")
        targets = sorted(load_inputs()["targets"])
        require(targets, f"no Forge target has pinned inputs in {INPUTS}")
        version = forge_version()
        tag = TAG_PREFIX + version
    else:
        # Publication reads only the accepted candidate, never main's current inputs.
        require(ref == MAIN, "publication is dispatched from main")
        require(not source, "SOURCE_SHA is only valid for candidate")
        selection = validate_selection(rc.parse_json(selected))
        review_names_selection(candidate_review()[0], selection)
        targets, version, tag = [], "", ""
    # build_package skips outside candidate mode before reading its matrix;
    # it still receives a valid one.
    matrix = {"include": [{"target": target} for target in targets] or [{"target": "none"}]}
    write_outputs({
        "mode": mode, "sha": head, "version": version, "tag": tag,
        "publishable": str(mode == "candidate" and ref == MAIN).lower(),
        "matrix": json.dumps(matrix, separators=(",", ":"), sort_keys=True),
    })


class Miss(Exception):
    """A read GitHub may not have settled yet. reread() reads again, and after
    its last read refuses with `refusal`, the text a single read refused with."""

    def __init__(self, reason, refusal):
        super().__init__(reason)
        self.reason, self.refusal = reason, refusal


def reread(label, endpoint, read):
    """The first read() that does not miss: a miss, or a transient gh api
    failure, is read again REREAD_DELAY seconds later, for up to
    REREAD_ATTEMPTS reads. Each miss logs one line to stderr. Any other
    refusal propagates at once."""
    started = time.monotonic()
    for attempt in range(1, REREAD_ATTEMPTS + 1):
        try:
            return read()
        except Miss as miss:
            reason, refusal = miss.reason, miss.refusal
        except ProtocolError as error:
            if not TRANSIENT_API.match(str(error)):
                raise
            reason, refusal = f"transient API failure: {error}", str(error)
        elapsed = f"{time.monotonic() - started:.0f}"
        print(f"{label}: {endpoint}: read {attempt}/{REREAD_ATTEMPTS} missed at {elapsed} s: "
              + " ".join(reason.split()), file=sys.stderr)
        if attempt < REREAD_ATTEMPTS:
            time.sleep(REREAD_DELAY)
    raise ProtocolError(f"{refusal} (after {REREAD_ATTEMPTS} reads over {elapsed} s)")


def ci_green():
    sha = rc.digest(os.environ.get("RELEASE_SHA"), "RELEASE_SHA", 40)
    endpoint = rc.repo_endpoint(f"actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={sha}&per_page=100")

    def read():
        runs = [run for run in rc.api(endpoint)["workflow_runs"] if run.get("head_sha") == sha
                and run.get("head_branch") == "main" and run.get("event") == "push"]
        if not runs:
            raise Miss("no exact-main ci.yml run listed",
                       f"no exact-main CI run exists for {sha}; push it to main and let ci.yml finish")
        green = [run for run in runs if run.get("status") == "completed" and run.get("conclusion") == "success"]
        if green:
            return green
        states = ", ".join(f"{run.get('id')}/{run.get('status')}/{run.get('conclusion')}" for run in runs)
        refusal = f"exact-main CI for {sha} is not green: {states}"
        # Every listed run finished and none succeeded: a red CI, not a
        # lagging listing, so it refuses at once.
        require(any(run.get("status") != "completed" for run in runs), refusal)
        raise Miss(f"no listed exact-main run is green yet: {states}", refusal)

    green = reread("exact-main CI", endpoint, read)
    chosen = max(green, key=lambda run: (run["id"], run["run_attempt"]))
    rc.verify_run(chosen["id"], chosen["run_attempt"], sha, ci=True)
    write_outputs({"run_id": chosen["id"], "run_attempt": chosen["run_attempt"]})


class GitObjects:
    """Read-only tree walks through the git data API, for any commit in the
    repository (pull request heads included), cached by object SHA."""

    def __init__(self):
        self.commits, self.trees = {}, {}

    def entries(self, tree):
        if tree not in self.trees:
            value = rc.api(rc.repo_endpoint(f"git/trees/{rc.digest(tree, 'tree SHA', 40)}"))
            require(value.get("truncated") is False, f"git tree {tree} listing truncated")
            self.trees[tree] = {item["path"]: (item["type"], item["sha"]) for item in value["tree"]}
        return self.trees[tree]

    def lookup(self, commit, path):
        if commit not in self.commits:
            value = rc.api(rc.repo_endpoint(f"git/commits/{rc.digest(commit, 'commit SHA', 40)}"))
            self.commits[commit] = rc.digest(value["tree"]["sha"], "commit tree", 40)
        kind, sha = "tree", self.commits[commit]
        for part in PurePosixPath(path).parts:
            if kind != "tree" or part not in self.entries(sha):
                return None
            kind, sha = self.entries(sha)[part]
        return kind, sha

    def blob_text(self, sha):
        value = rc.api(rc.repo_endpoint(f"git/blobs/{rc.digest(sha, 'blob SHA', 40)}"))
        require(value.get("encoding") == "base64", "unexpected git blob encoding")
        return base64.b64decode(value["content"]).decode()


class MissingForgeInput(ProtocolError):
    """A historical dispatch may predate a required path."""

    def __init__(self, member, message):
        super().__init__(message)
        self.member = member


def evidence_tuple(objects, commit):
    """The Forge inputs at one commit, as git object IDs. The trees already
    contain the lockfiles, requirements and wheels; they are listed as well
    so a mismatch names the file that changed."""
    trees, files = {}, {}
    for path in EVIDENCE_TREES:
        found = objects.lookup(commit, path)
        if found is None or found[0] != "tree":
            raise MissingForgeInput(f"trees:{path}", f"{path} is not a directory at {commit}")
        trees[path] = found[1]
    for path in EVIDENCE_FILES:
        found = objects.lookup(commit, path)
        if found is None or found[0] != "blob":
            raise MissingForgeInput(f"files:{path}", f"{path} is not a file at {commit}")
        files[path] = found[1]
    for name, (kind, sha) in objects.entries(trees[META_DIR + "installer"]).items():
        if kind == "blob" and re.fullmatch(r"requirements[A-Za-z0-9_.-]*\.txt", name):
            files[f"{META_DIR}installer/{name}"] = sha
    pending = [(f"{META_DIR}installer/vendor", objects.lookup(commit, f"{META_DIR}installer/vendor"))]
    while pending:
        path, found = pending.pop()
        if found is None or found[0] != "tree":
            continue
        for name, (kind, sha) in objects.entries(found[1]).items():
            if kind == "tree":
                pending.append((f"{path}/{name}", (kind, sha)))
            elif kind == "blob" and name.endswith(".whl"):
                files[f"{path}/{name}"] = sha
    return {"trees": trees, "files": dict(sorted(files.items()))}


def tuple_differences(wanted, observed):
    return sorted(f"{group}:{path}" for group in ("trees", "files")
                  for path in set(wanted[group]) | set(observed[group])
                  if wanted[group].get(path) != observed[group].get(path))


def require_guide_release_sdk(objects, commit, tested):
    """The Meta SDK the installer workflow tested, this commit's sdk/python,
    must be the Guide client a package carries: the published wheel of the
    Guide's Meta release. Refuse unless `tested` is that release commit's tree."""
    found = objects.lookup(commit, META_DIR + INPUTS)
    require(found is not None and found[0] == "blob", f"{META_DIR}{INPUTS} is not a file at {commit}")
    value = rc.parse_json(objects.blob_text(found[1]))
    require(isinstance(value, dict) and isinstance(value.get("guide"), dict),
            f"{META_DIR}{INPUTS} at {commit} names no Guide release")
    source = rc.digest(value["guide"].get("meta_source"), "guide meta_source", 40)
    released = objects.lookup(source, GUIDE_SDK_TREE)
    require(released is not None and released[0] == "tree" and released[1] == tested,
            f"{GUIDE_SDK_TREE} at {commit} differs from the Guide's Meta release at {source}: the installer "
            "workflow tests this commit's Meta SDK, while the package carries that release's published client. "
            f"Release Forge from a commit whose {GUIDE_SDK_TREE} is the release's")


def declared_toolchain(text):
    """The Python and Node versions the installer workflow (its TEXT) declares."""
    pythons = set(re.findall(r"python-version:\s*['\"]?([0-9][0-9.]*)['\"]?", text))
    nodes = set(re.findall(r"node-version:\s*['\"]?([0-9][0-9.]*)['\"]?", text))
    require(len(pythons) == 1 and len(nodes) == 1,
            "the installer workflow must declare exactly one Python and one Node version")
    return {"python": pythons.pop(), "node": nodes.pop()}


def declared_shards(text):
    """The backend shards the installer workflow (its TEXT) declares: its
    matrix, 0 to the count less one. The same blob as the toolchain, read once."""
    matrices = SHARD_MATRIX.findall(text)
    shards = [int(shard) for shard in matrices[0].split(",") if shard.strip()] if len(matrices) == 1 else []
    require(shards and shards == list(range(len(shards))),
            "the installer workflow must declare exactly one backend shard matrix, numbered from 0")
    return shards


def version_fits(observed, pattern, declared):
    match = re.fullmatch(pattern, observed) if isinstance(observed, str) else None
    return match is not None and (match.group(1) == declared or match.group(1).startswith(declared + "."))


def run_toolchain(run_info, work, artifacts=None):
    """The versions each job of a Forge run recorded, from its toolchain artifacts."""
    run_id, attempt = run_info["id"], run_info["run_attempt"]
    artifacts = run_artifacts(run_id) if artifacts is None else artifacts
    recorded = {}
    for job in EVIDENCE_JOBS:
        name = toolchain_artifact_name(job, attempt)
        item = artifacts.get(name)
        if item is None or not str(item.get("digest", "")).startswith("sha256:"):
            return None
        identity = {"id": item["id"], "name": name, "digest": rc.digest(item["digest"].removeprefix("sha256:"))}
        packed = rc.download_artifact(identity, run_info, work)
        folder = rc.unpack_artifact(packed, work / f"toolchain-{run_id}-{attempt}-{job}", [TOOLCHAIN_FILE])
        value = rc.read_json(folder / TOOLCHAIN_FILE)
        rc.exact_keys(value, "python node", f"{job} toolchain")
        recorded[job] = value
    return recorded


def toolchain_fits(declared, recorded):
    return (version_fits(recorded["backend"]["python"], r"Python ([0-9]+\.[0-9]+\.[0-9]+)", declared["python"])
            and all(version_fits(recorded[job]["node"], r"v([0-9]+\.[0-9]+\.[0-9]+)", declared["node"])
                    for job in EVIDENCE_JOBS))


def run_jobs_green(run_id, attempt):
    jobs = rc.api(rc.repo_endpoint(f"actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"))["jobs"]
    conclusions = {}
    for job in jobs:
        conclusions.setdefault(job["name"], []).append(job["conclusion"])
    return all(conclusions.get(name) == ["success"] for name in EVIDENCE_JOBS)


def forge_ci_evidence(sha, work, objects=None):
    """The newest green dispatched Forge run that tested exactly this
    commit's Forge inputs, preferring a run of this commit itself. A pull
    request run tested a merge commit, not its head_sha, so it never counts.
    Refuses when no dispatched run did, after re-listing the runs: the
    listing can omit a run for minutes. Refuses at once when the Meta SDK
    those runs test is not the Guide's release SDK."""
    objects = objects or GitObjects()
    wanted = evidence_tuple(objects, sha)
    require_guide_release_sdk(objects, sha, wanted["trees"][GUIDE_SDK_TREE])
    workflow = objects.blob_text(wanted["files"][INSTALLER_CI])
    declared, shards = declared_toolchain(workflow), declared_shards(workflow)
    endpoint = rc.repo_endpoint(
        f"actions/workflows/{PurePosixPath(INSTALLER_CI).name}/runs?event=workflow_dispatch&status=success"
        f"&per_page={MAX_EVIDENCE_RUNS}")
    listing = itertools.count(1)

    def read():
        # Every listing reads the same object cache, and downloads toolchain
        # records into a folder of its own.
        folder = work / f"forge-evidence-{next(listing)}"
        folder.mkdir()
        runs = [run for run in rc.api(endpoint)["workflow_runs"] if run.get("event") == "workflow_dispatch"
                and run.get("path") == INSTALLER_CI and run.get("status") == "completed"
                and run.get("conclusion") == "success" and run["repository"]["full_name"] == rc.repository()]
        nearest = joined = None
        for run in sorted(runs, key=lambda run: (run["head_sha"] != sha, -run["id"])):
            try:
                observed = evidence_tuple(objects, rc.digest(run["head_sha"], "Forge run SHA", 40))
            except MissingForgeInput as error:
                # The run cannot match. Keep looking, including on the next listing.
                differences = [error.member]
            else:
                differences = tuple_differences(wanted, observed)
            if differences:
                nearest = nearest or (run["id"], differences)
                continue
            if not run_jobs_green(run["id"], run["run_attempt"]):
                continue
            artifacts = run_artifacts(run["id"])
            reason = joined_attempts(artifacts, run["run_attempt"], shards)
            if reason:
                joined = joined or f"run {run['id']} attempt {run['run_attempt']} {reason}"
                continue
            toolchain = run_toolchain(run, folder, artifacts)
            if toolchain is None or not toolchain_fits(declared, toolchain):
                continue
            return {"run_id": run["id"], "run_attempt": run["run_attempt"], "head_sha": run["head_sha"],
                    "event": run["event"], "tuple": wanted, "toolchain": {"declared": declared, **toolchain}}
        detail = (f"; the newest green run {nearest[0]} differs in {', '.join(nearest[1])}" if nearest else "")
        detail += (f"; {joined}; a release binds the backend shards, the frontend and the backend job of one attempt"
                   if joined else "")
        raise Miss(f"none of {len(runs)} listed green dispatched run(s) tested these Forge inputs",
                   f"no green dispatched Forge run (backend and frontend) tested the Forge inputs at "
                   f"{sha}{detail}. "
                   f"Dispatch {PurePosixPath(INSTALLER_CI).name} for this commit, then rerun the candidate")

    return reread("Forge evidence", endpoint, read)


def recheck_forge_ci(manifest):
    """Publication rechecks the reused run against the candidate's commit, on
    the attempt the candidate bound: the record of exactly that attempt
    (actions/runs/<id>/attempts/<attempt>) and its jobs, never the run's own
    record, which answers its latest attempt. Re-running the run (failed jobs
    routinely are) changes nothing this reads; a candidate that should use
    the newer attempt binds it."""
    record, objects = manifest["forge_ci"], GitObjects()
    wanted = evidence_tuple(objects, manifest["source_sha"])
    require(record["tuple"] == wanted and evidence_tuple(objects, record["head_sha"]) == wanted,
            "the bound Forge run no longer tested this candidate's Forge inputs")
    require_guide_release_sdk(objects, manifest["source_sha"], wanted["trees"][GUIDE_SDK_TREE])
    run = rc.api(rc.repo_endpoint(f"actions/runs/{rc.integer(record['run_id'], 'Forge run ID')}"
                                  f"/attempts/{rc.integer(record['run_attempt'], 'Forge run attempt')}"))
    require(run["id"] == record["run_id"] and run["run_attempt"] == record["run_attempt"]
            and run["head_sha"] == record["head_sha"] and run["path"] == INSTALLER_CI
            and run["event"] == "workflow_dispatch"
            and run["status"] == "completed" and run["conclusion"] == "success"
            and run_jobs_green(record["run_id"], record["run_attempt"]), "the bound Forge run is no longer green")


def check_bytes(path, size, sha256, label):
    require(path.is_file() and not path.is_symlink(), f"{label} is not a regular file")
    require(path.stat().st_size == size and rc.assets.sha256(path) == sha256,
            f"{label} differs from its pinned size/SHA-256")


def download(url, destination, limit):
    """Fetch one pinned public file; the caller checks its bytes."""
    for attempt in range(1, DOWNLOAD_ATTEMPTS + 1):
        try:
            request = urllib.request.Request(safe_url(url), headers={"User-Agent": "meta-installer-release"})
            with urllib.request.urlopen(request, timeout=120) as response, destination.open("xb") as handle:
                received = 0
                while block := response.read(1024 * 1024):
                    received += len(block)
                    require(received <= limit, f"{url} exceeds its pinned size")
                    handle.write(block)
            return
        except (urllib.error.URLError, TimeoutError, ConnectionError) as error:
            destination.unlink(missing_ok=True)
            require(attempt < DOWNLOAD_ATTEMPTS, f"download failed after {attempt} attempts: {url}: {error}")
            time.sleep(5 * attempt)


def extract_member(archive, member, destination, limit):
    with tarfile.open(archive, "r:gz") as source:
        found = [info for info in source.getmembers() if info.name == member]
        require(len(found) == 1 and found[0].isfile() and 0 < found[0].size <= limit,
                f"archive member {member} is missing, duplicated or not a bounded regular file")
        with source.extractfile(found[0]) as stream, destination.open("xb") as handle:
            shutil.copyfileobj(stream, handle, 1024 * 1024)


def copy_checkout_file(name, destination, limit):
    source = ROOT / name
    require(source.is_file() and not source.is_symlink() and source.resolve().is_relative_to(ROOT)
            and source.stat().st_size <= limit, f"checkout input {name} is not a bounded regular file")
    with source.open("rb") as stream, destination.open("xb") as handle:
        shutil.copyfileobj(stream, handle, 1024 * 1024)


def fetch_inputs(args):
    entry = target_inputs(args.target)
    output = args.output_dir
    require(not output.exists() and not output.is_symlink(), "the inputs directory must be new")
    output.mkdir(mode=0o700)
    downloads = output.with_name(output.name + "-downloads")
    downloads.mkdir(mode=0o700)
    try:
        for name, pin in sorted(entry["files"].items()):
            destination = output.joinpath(*PurePosixPath(name).parts)
            destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            if "path" in pin:
                copy_checkout_file(pin["path"], destination, pin["size"])
            elif "member" in pin:
                archive = downloads / pin["archive_sha256"]
                if not archive.exists():
                    download(pin["url"], archive, pin["archive_size"])
                    check_bytes(archive, pin["archive_size"], pin["archive_sha256"], pin["url"])
                extract_member(archive, pin["member"], destination, pin["size"])
            else:
                download(pin["url"], destination, pin["size"])
            check_bytes(destination, pin["size"], pin["sha256"], name)
            executables = {entry["gateway"], entry.get("ordinary_gateway")} | {
                pins["executable"] for pins in entry.get("native_programs", {}).values()}
            destination.chmod(0o700 if name in executables else 0o600)
    finally:
        shutil.rmtree(downloads)
    print(f"fetched {len(entry['files'])} pinned inputs for {args.target} into {output}")


def launchkit_module(name):
    installer = str(ROOT / "installer")
    if installer not in sys.path:
        sys.path.insert(0, installer)
    return importlib.import_module(f"launchkit.{name}")


def package(args):
    """Compose the package through the Forge owner's own selection and packager."""
    inputs = load_inputs()
    require(args.target in inputs["targets"], f"no pinned inputs for {args.target}")
    entry, guide = inputs["targets"][args.target], inputs["guide"]
    # The guide runs on this Forge's own Meta release. Inputs that select
    # another release are refused here, with both named: the packager's own
    # refusal names only its side.
    selected = launchkit_module("guide_sdk").SELECTED_VERSION
    require(guide["version"] == selected,
            f"Forge {forge_version()} runs its guide on Meta {selected}; the release inputs select the guide of "
            f"Meta {guide['version']}. Record Meta {selected}'s pins in {INPUTS} before packaging.")
    root = args.inputs_dir.resolve(strict=True)
    target = launchkit_module("packaged_runtime").relocate_selection(entry["selection"], entry["paths"], root)
    gateway = launchkit_module("connect_installer_caller").ExactFile(
        root.joinpath(*PurePosixPath(entry["gateway"]).parts), entry["files"][entry["gateway"]]["sha256"])
    selected_guide = launchkit_module("bootstrap").SelectedGuideRuntime(
        gateway=gateway, version=guide["version"], core_version=guide["core_version"],
        meta_source=guide["meta_source"], core_source=guide["core_source"])
    artifact_file = launchkit_module("runtime_candidates").ArtifactFile
    client = entry["files"][entry["guide_sdk"]]
    guide_wheel = artifact_file(root.joinpath(*PurePosixPath(entry["guide_sdk"]).parts),
        client["size"], client["sha256"])
    ordinary = None
    if "ordinary_gateway" in entry:
        ordinary = launchkit_module("connect_installer_caller").ExactFile(
            root.joinpath(*PurePosixPath(entry["ordinary_gateway"]).parts),
            entry["files"][entry["ordinary_gateway"]]["sha256"])
    require(args.output.name == package_name(forge_version(), args.target), "unexpected package name")
    options = {"ordinary_gateway": ordinary} if ordinary is not None else {}
    if "native_programs" in entry:
        options["native_programs"] = {role: {kind: artifact_file(
            root.joinpath(*PurePosixPath(name).parts), entry["files"][name]["size"], entry["files"][name]["sha256"])
            for kind, name in pins.items()} for role, pins in entry["native_programs"].items()}
    result = launchkit_module("product_distribution").package(ROOT / "installer", target, selected_guide, args.output,
        guide_wheel=guide_wheel, **options)
    require(result["native_target"] == args.target, "the package was built for another target")
    print(json.dumps(result, sort_keys=True))


def safe_member(value):
    """A package member path. Checker dependencies may hold dotfiles, so only
    absolute, empty, dot and parent parts are refused."""
    path = PurePosixPath(value)
    require(isinstance(value, str) and 0 < len(value) <= 4096 and not path.is_absolute()
            and path.as_posix() == value and "\\" not in value
            and all(part not in ("", ".", "..") for part in path.parts), f"unsafe package member: {value!r}")
    return value


def unpack_package(archive, destination):
    """Extract a package without trusting its member names or modes."""
    destination.mkdir(mode=0o700)
    with zipfile.ZipFile(archive) as source:
        infos = source.infolist()
        names = [info.filename for info in infos]
        require(0 < len(infos) <= MAX_PACKAGE_FILES and len(names) == len(set(names)), "invalid package inventory")
        require(sum(info.file_size for info in infos) <= MAX_PACKAGE_TOTAL, "package exceeds its expanded bound")
        for info in infos:
            safe_member(info.filename)
            mode = info.external_attr >> 16
            require(not info.is_dir() and stat.S_IFMT(mode) in (0, stat.S_IFREG) and not info.flag_bits & 1,
                    f"package member {info.filename} is not a plain file")
            target = destination.joinpath(*PurePosixPath(info.filename).parts)
            target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with source.open(info) as stream, target.open("xb") as handle:
                shutil.copyfileobj(stream, handle, 1024 * 1024)


def check_package(args):
    archive = args.package
    require(archive.name == package_name(args.version, args.target), "unexpected package name")
    require(archive.is_file() and not archive.is_symlink() and 0 < archive.stat().st_size <= MAX_ASSET,
            "the package must be a regular file under GitHub's 2 GiB release asset limit")
    extracted = archive.with_name(archive.name + ".verify")
    try:
        unpack_package(archive, extracted)
        data = launchkit_module("product_distribution").verify(extracted)
        require(data["support"]["native_target"] == args.target, "the package was built for another target")
    finally:
        shutil.rmtree(extracted, ignore_errors=True)
    checksum = archive.with_name(archive.name + ".sha256")
    rc.write_new(checksum, f"{rc.assets.sha256(archive)}  {archive.name}\n".encode())
    print(f"verified {archive.name} ({archive.stat().st_size} bytes) for {args.target}")
    # What this package pairs, as its own manifest records it.
    print("pairing " + json.dumps(data["pairing"], sort_keys=True))


def verify_package_files(folder, version, target, sha, run_id, attempt, ref):
    archive = folder / package_name(version, target)
    require(archive.is_file() and not archive.is_symlink(), "missing package file")
    size, hashed = archive.stat().st_size, rc.assets.sha256(archive)
    require(0 < size <= MAX_ASSET, "the package exceeds GitHub's release asset limit")
    checksum = folder / (archive.name + ".sha256")
    require(checksum.read_bytes() == f"{hashed}  {archive.name}\n".encode(), "package checksum file mismatch")
    rc.verify_provenance(archive, folder / provenance_name(version, target), sha, run_id, attempt, ref=ref)
    return {"target": target, "name": archive.name, "size": size, "sha256": hashed}


def candidate_context():
    rc.repository()
    sha = rc.digest(os.environ.get("RELEASE_SHA"), "RELEASE_SHA", 40)
    version, tag = os.environ.get("RELEASE_VERSION", ""), os.environ.get("RELEASE_TAG", "")
    require(rc.git("rev-parse", "HEAD") == sha and forge_version() == version and tag == TAG_PREFIX + version,
            "resolved source/version/tag differs from the checkout")
    ref = os.environ.get("GITHUB_REF", "")
    require(os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and ref.startswith("refs/heads/")
            and os.environ.get("GITHUB_SHA") == sha == os.environ.get("GITHUB_WORKFLOW_SHA"),
            "collection runs in its own dispatched candidate run")
    return sha, version, tag, ref


def current_run(run_id, attempt, sha, ref):
    endpoint = rc.repo_endpoint(f"actions/runs/{run_id}")

    def read():
        value = rc.api(endpoint)
        require(value["id"] == run_id and value["run_attempt"] == attempt, "run identity/attempt changed")
        require(value["repository"]["full_name"] == rc.repository()
                and value["head_repository"]["full_name"] == rc.repository(), "run repository mismatch")
        require(value["head_sha"] == sha and value["head_branch"] == ref.removeprefix("refs/heads/")
                and value["event"] == "workflow_dispatch" and value["path"] == WORKFLOW,
                "run source/workflow/event/ref mismatch")
        # The reported status can lag behind the running job.
        if value["status"] != "in_progress":
            raise Miss(f"status={value['status']}", "collection requires its in-progress candidate run")
        return value

    return reread("candidate run", endpoint, read)


def artifacts_endpoint(run_id):
    return rc.repo_endpoint(f"actions/runs/{run_id}/artifacts?per_page=100")


def run_artifacts(run_id):
    pages = rc.api(artifacts_endpoint(run_id), pages=True)
    items = [item for page in pages for item in page["artifacts"]]
    names = [item["name"] for item in items]
    require(len(names) == len(set(names)), "duplicate artifact names in the candidate run")
    return {item["name"]: item for item in items}


def candidate_artifacts(run_id, names):
    """The candidate run's artifacts, once the listing names every package.
    Every build_package leg has finished before collect starts, so a name
    still missing is a listing that has not caught up."""
    def read():
        artifacts = run_artifacts(run_id)
        missing = [name for name in names if name not in artifacts]
        if missing:
            raise Miss(f"{', '.join(missing)} not listed", f"missing package artifact {missing[0]}")
        return artifacts

    return reread("candidate artifacts", artifacts_endpoint(run_id), read)


def ci_run_from_env():
    run_id, attempt = os.environ.get("CI_RUN_ID", ""), os.environ.get("CI_RUN_ATTEMPT", "")
    if not run_id and not attempt:
        return None
    return {"run_id": rc.env_int("CI_RUN_ID"), "run_attempt": rc.env_int("CI_RUN_ATTEMPT")}


def collect(args):
    sha, version, tag, ref = candidate_context()
    run_id, attempt = rc.env_int("GITHUB_RUN_ID"), rc.env_int("GITHUB_RUN_ATTEMPT")
    run_info = current_run(run_id, attempt, sha, ref)
    ci = ci_run_from_env()
    if ref == MAIN:
        require(ci is not None, "a main candidate binds its green exact-main CI run")
        rc.verify_run(ci["run_id"], ci["run_attempt"], sha, ci=True)
    else:
        require(ci is None, "a branch dry run binds no CI run")
    targets = sorted(load_inputs()["targets"])
    require(targets, "no Forge target has pinned inputs")
    artifacts = candidate_artifacts(run_id, [package_artifact_name(target, attempt) for target in targets])
    packages = []
    with rc.workspace() as work:
        forge_ci = forge_ci_evidence(sha, work)
        for target in targets:
            name = package_artifact_name(target, attempt)
            item = artifacts[name]
            require(isinstance(item.get("digest"), str) and item["digest"].startswith("sha256:"),
                    f"package artifact {name} has no digest")
            identity = {"id": item["id"], "name": name, "digest": rc.digest(item["digest"].removeprefix("sha256:"))}
            packed = rc.download_artifact(identity, run_info, work)
            folder = rc.unpack_artifact(packed, work / target, package_members(version, target))
            record = verify_package_files(folder, version, target, sha, run_id, attempt, ref)
            packages.append({**record, "artifact": identity})
    manifest = validate_manifest({
        "schema_version": 1, "kind": "forge-candidate-manifest", "repository": rc.repository(),
        "source_sha": sha, "version": version, "tag": tag, "run_id": run_id, "run_attempt": attempt,
        "workflow": {"path": WORKFLOW, "sha": sha, "ref": ref}, "ci": ci, "forge_ci": forge_ci,
        "inputs_sha256": rc.hash_bytes(rc.run(["git", "show", f"{sha}:{META_DIR}{INPUTS}"])),
        "packages": packages,
    })
    args.output_dir.mkdir()
    rc.write_new(args.output_dir / MANIFEST, rc.json_bytes(manifest))
    state = "publishable main candidate" if ref == MAIN else f"dry run from {ref} (never publishable)"
    print(f"collected {len(packages)} attested Forge package(s) for {tag}: {state}; no release or tag writes")


def selection(args):
    require(args.manifest_file.name == MANIFEST, "unexpected manifest file name")
    manifest = validate_manifest(rc.read_json(args.manifest_file))
    value = validate_selection({
        "schema_version": 1, "kind": "forge-accepted-candidate", "repository": manifest["repository"],
        "run_id": manifest["run_id"], "run_attempt": manifest["run_attempt"],
        "manifest_artifact": {"id": args.artifact_id, "digest": rc.digest(args.artifact_digest),
                              "manifest_sha256": rc.assets.sha256(args.manifest_file)},
    })
    require(args.artifact_id not in {package["artifact"]["id"] for package in manifest["packages"]},
            "manifest artifact ID duplicates a package artifact")
    encoded = rc.json_bytes(value).decode()
    print(encoded, end="")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as handle:
            if manifest["workflow"]["ref"] == MAIN:
                handle.write("## Installer candidate selection\n\n")
            else:
                handle.write(f"## Installer dry run from {manifest['workflow']['ref']}: not publishable\n\n")
            handle.write(f"```json\n{encoded}```\n\n")
            handle.write("Publication authorizes these exact attested bytes, not a rebuild.\n")


def release_notes(manifest):
    targets = ", ".join(package["target"] for package in manifest["packages"])
    return (
        f"Meta installer {manifest['version']} developer alpha ({targets}), built from {manifest['source_sha']}. "
        "Unpack a package into a new folder and run `bash start.sh` there. "
        "Each package has a .sha256 file and a GitHub build attestation: "
        f"`gh attestation verify <package> --repo {rc.repository()} "
        f"--signer-workflow {rc.repository()}/{WORKFLOW} --source-ref {MAIN} "
        f"--source-digest {manifest['source_sha']}`. "
        f"{MANIFEST} binds the packages; {SELECTION} records the accepted candidate. "
        "This prerelease is separate from Core's and Meta's own releases."
    )


def meta_latest():
    """The repository's latest release, which must stay Core's (a v tag): in
    the monorepo, Meta's and the installer's releases are never latest."""
    tag = rc.api(rc.repo_endpoint("releases/latest")).get("tag_name")
    require(isinstance(tag, str) and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", tag),
            f"the repository's latest release is not a Core release: {tag!r}")
    return tag


def publish(_args):
    require(os.environ.get("RELEASE_MODE") == "publish" and os.environ.get("GITHUB_REF") == MAIN
            and os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch",
            "publication runs from main in publish mode")
    selected = validate_selection(rc.parse_json(os.environ.get("ARTIFACT_SELECTION", "")))
    # The candidate acceptance gate: everything it derives comes from the verified review bytes,
    # and it completes below before anything writes a tag or a release.
    review, review_sha = candidate_review()
    review_names_selection(review, selected)
    run_id, attempt = selected["run_id"], selected["run_attempt"]
    sha = rc.digest(rc.api(rc.repo_endpoint(f"actions/runs/{run_id}")).get("head_sha"), "candidate SHA", 40)
    run_info = rc.verify_run(run_id, attempt, sha)
    with rc.workspace() as work:
        identity = {"id": selected["manifest_artifact"]["id"], "name": manifest_artifact_name(attempt),
                    "digest": selected["manifest_artifact"]["digest"]}
        packed = rc.download_artifact(identity, run_info, work)
        folder = rc.unpack_artifact(packed, work / "manifest", [MANIFEST, MANIFEST_PROVENANCE])
        manifest_path = folder / MANIFEST
        require(rc.assets.sha256(manifest_path) == selected["manifest_artifact"]["manifest_sha256"],
                "manifest bytes differ from the accepted selection")
        manifest = validate_manifest(rc.read_json(manifest_path))
        require(manifest["source_sha"] == sha and manifest["run_id"] == run_id and manifest["run_attempt"] == attempt
                and manifest["workflow"]["ref"] == MAIN, "only a main candidate can be published")
        require(review["candidate"]["packages"] == manifest_packages(manifest),
                "the candidate review accepts other package digests than the candidate manifest's")
        print(f"candidate acceptance gate passed: review {review_sha}")
        rc.verify_provenance(manifest_path, folder / MANIFEST_PROVENANCE, sha, run_id, attempt)
        rc.verify_run(manifest["ci"]["run_id"], manifest["ci"]["run_attempt"], sha, ci=True)
        recheck_forge_ci(manifest)
        version, tag = manifest["version"], manifest["tag"]
        receipt = work / SELECTION
        rc.write_new(receipt, rc.json_bytes(selected))
        expected = {SELECTION: receipt, MANIFEST: manifest_path, MANIFEST_PROVENANCE: folder / MANIFEST_PROVENANCE}
        for item in manifest["packages"]:
            packed = rc.download_artifact(item["artifact"], run_info, work)
            members = package_members(version, item["target"])
            unpacked = rc.unpack_artifact(packed, work / item["target"], members)
            record = verify_package_files(unpacked, version, item["target"], sha, run_id, attempt, MAIN)
            require(record == {key: item[key] for key in ("target", "name", "size", "sha256")},
                    f"package {item['name']} differs from its manifest record")
            expected.update({name: unpacked / name for name in members})
        rc.verify_remote_tag(tag, sha)
        latest = meta_latest()
        release = rc.release_for_tag(tag)
        inventory, original = {}, {}
        if release is not None:
            require(release["draft"] is True, f"{tag} is already published; nothing is replaced")
            inventory = rc.release_inventory(release)
            unexpected = sorted(set(inventory) - set(expected))
            require(not unexpected, f"unrecognized assets on the {tag} draft: {', '.join(unexpected)}; "
                    "operator cleanup required")
            existing = work / "existing"
            rc.download_release_inventory(inventory, existing)
            for name in inventory:
                require(rc.assets.sha256(existing / name) == rc.assets.sha256(expected[name]),
                        f"existing draft asset conflict: {name}; operator cleanup required")
            original = rc.snapshot_hashes(inventory, existing)
            require(rc.release_inventory(release) == inventory, "release changed before write")
        else:
            rc.run(["gh", "release", "create", tag, "--repo", rc.repository(), "--verify-tag", "--draft",
                    "--prerelease", "--latest=false", "--title", f"Meta installer {version}",
                    "--notes", release_notes(manifest)])
            release = rc.newly_created_release_for_tag(tag)
            require(release is not None and release["draft"] is True, "new draft release missing")
            require(not rc.release_inventory(release), "new draft unexpectedly contains assets")
        # Bind first: a later attempt refuses a draft that carries another receipt.
        for name in [SELECTION] + sorted(set(expected) - {SELECTION}):
            if name not in inventory:
                rc.verify_remote_tag(tag, sha)
                rc.upload(tag, expected[name])
        rc.readback(release, expected, original, work, sha, tag)
        rc.run(["gh", "api", "--method", "PATCH", rc.repo_endpoint(f"releases/{rc.integer(release['id'], 'release ID')}"),
                "-F", "draft=false", "-F", "prerelease=true", "-f", "make_latest=false"])
        final = rc.release_for_tag(tag)
        require(final is not None and final["id"] == release["id"] and final["draft"] is False
                and final["prerelease"] is True, "release was not published as a prerelease")
        rc.readback(final, expected, original, work, sha, tag)
        require(meta_latest() == latest, f"the repository's latest release changed from {latest} while publishing")
    print(f"published {tag} from {sha} as a prerelease; {latest} stays the latest release")


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("resolve")
    commands.add_parser("ci-green")
    fetch_parser = commands.add_parser("fetch-inputs")
    fetch_parser.add_argument("--target", choices=TARGETS, required=True)
    fetch_parser.add_argument("--output-dir", type=Path, required=True)
    package_parser = commands.add_parser("package")
    package_parser.add_argument("--target", choices=TARGETS, required=True)
    package_parser.add_argument("--inputs-dir", type=Path, required=True)
    package_parser.add_argument("--output", type=Path, required=True)
    check_parser = commands.add_parser("check-package")
    check_parser.add_argument("--target", choices=TARGETS, required=True)
    check_parser.add_argument("--version", required=True)
    check_parser.add_argument("package", type=Path)
    collect_parser = commands.add_parser("collect")
    collect_parser.add_argument("--output-dir", type=Path, required=True)
    select_parser = commands.add_parser("selection")
    select_parser.add_argument("--manifest-file", type=Path, required=True)
    select_parser.add_argument("--artifact-id", type=int, required=True)
    select_parser.add_argument("--artifact-digest", required=True)
    commands.add_parser("publish")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    handlers = {"resolve": lambda _: resolve(), "ci-green": lambda _: ci_green(), "fetch-inputs": fetch_inputs,
                "package": package, "check-package": check_package, "collect": collect,
                "selection": selection, "publish": publish}
    try:
        handlers[args.command](args)
    except (ProtocolError, rc.assets.ReleaseAssetError, OSError, ValueError, KeyError, TypeError,
            tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"installer release error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
