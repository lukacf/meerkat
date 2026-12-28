"""Optional reuse of Core's release-readiness rustdoc by the same commit's tag."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

REPO = "lukacf/meerkat"
WORKFLOW = "release-semver-readiness.yml"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def complete_listing(response, key):
    # One match on a partial page cannot establish uniqueness.
    rows = response[key]
    count = response.get("total_count")
    require(isinstance(rows, list) and type(count) is int and count == len(rows), f"incomplete {key}")
    return rows


def inputs():
    # The generator uses the checked-out lockfile. Decline reuse if Cargo
    # updated it or any tracked input differs from the resolved commit.
    subprocess.run(["git", "diff", "--quiet", "HEAD", "--"], check=True)
    sha, tree = subprocess.check_output(["git", "rev-parse", "HEAD", "HEAD^{tree}"], text=True).split()
    require(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_SHA"] == sha
            and os.environ["GITHUB_EVENT_NAME"] == "push", "unexpected checkout")
    return {
        "commit": sha, "tree": tree,
        "lock": hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest(),
        "compiler": subprocess.check_output(["rustc", "-Vv"], text=True),
    }


def record(directory):
    identity = inputs()
    identity.update(run=int(os.environ["GITHUB_RUN_ID"]), attempt=int(os.environ["GITHUB_RUN_ATTEMPT"]),
                    ref=os.environ["GITHUB_REF"])
    (directory / "inputs.json").write_text(json.dumps(identity))


def api(path, **kwargs):
    return subprocess.run(["gh", "api", f"repos/{REPO}/actions/{path}"], check=True, **kwargs)


def lookup(sha, version):
    # A tree match alone suffices for the separate semver gate. The published
    # rustdoc manifest also identifies the commit, so require that exact push.
    path = f"workflows/{WORKFLOW}/runs?event=push&head_sha={sha}&status=success"
    result = json.loads(api(path, stdout=subprocess.PIPE).stdout)
    # A second matching run on a later page would make this selection ambiguous.
    # Prefer normal generation over a paginated search on the release path.
    (run,) = [r for r in complete_listing(result, "workflow_runs")
              if r["repository"]["full_name"] == r["head_repository"]["full_name"] == REPO
              and r["path"] == f".github/workflows/{WORKFLOW}" and r["head_sha"] == sha
              and r["event"] == "push" and r["head_branch"] in ("main", f"release/{version}")
              and r["status"] == "completed" and r["conclusion"] == "success"]
    run_id, attempt = int(run["id"]), int(run["run_attempt"])
    name = f"core-semver-rustdoc-{sha}-{attempt}"
    listing = json.loads(api(f"runs/{run_id}/artifacts?name={name}", stdout=subprocess.PIPE).stdout)
    (artifact,) = complete_listing(listing, "artifacts")
    owner = artifact["workflow_run"]
    require(artifact["name"] == name and artifact["expired"] is False
            and owner["id"] == run_id and owner["head_sha"] == sha
            and owner["head_branch"] == run["head_branch"], "unexpected artifact")
    return artifact, dict(run=run_id, attempt=attempt, ref="refs/heads/" + run["head_branch"])


def unpack(archive, directory, identity, plan, version):
    crates, skipped = {}, {}
    for line in plan.splitlines():
        name, lib, features = line.split("\t")
        require(re.fullmatch(r"[\w-]+", name) and name not in crates and name not in skipped, "crate name")
        if lib == "-":
            skipped[name] = features
        else:
            crates[name] = features.split(",") if features else []
    names = ["inputs.json", "manifest.json", *(f"{name}.json" for name in crates)]
    require(crates and sorted(archive.namelist()) == sorted(names), "archive inventory")
    require(json.loads(archive.read("inputs.json")) == identity, "producer inputs")
    raw = archive.read("manifest.json")
    manifest = json.loads(raw)
    compiler = identity["compiler"].splitlines()
    hashes = [line.removeprefix("commit-hash: ") for line in compiler if line.startswith("commit-hash: ")]
    require(manifest["schema_version"] == 1 and manifest["version"] == version
            and manifest["commit_sha"] == identity["commit"]
            and manifest["rustc_version"] == compiler[0] and hashes == [manifest["rustc_commit_hash"]]
            and manifest["rustdoc_flags"] == ["--document-private-items", "--document-hidden-items", "--cap-lints allow"]
            and manifest["skipped"] == skipped and set(manifest["crates"]) == set(crates), "manifest mismatch")
    (format_version,) = {entry["format_version"] for entry in manifest["crates"].values()}
    require(isinstance(format_version, int) and format_version > 0, "rustdoc format")
    for name, features in crates.items():
        entry = manifest["crates"][name]
        filename = f"{name}.json"
        require(entry["file"] == filename and entry["features"] == features, "crate plan")
        with archive.open(filename) as src, (directory / filename).open("x+b") as dst:
            shutil.copyfileobj(src, dst)
            dst.seek(0)
            require(hashlib.file_digest(dst, "sha256").hexdigest() == entry["sha256"], "crate digest")
    (directory / "manifest.json").write_bytes(raw)


def restore(directory, plan, version):
    require(os.environ["GITHUB_REF"] == f"refs/tags/v{version}", "unexpected tag")
    identity = inputs()
    artifact, producer = lookup(identity["commit"], version)
    artifact_id = int(artifact["id"])
    with tempfile.TemporaryDirectory(dir=directory.parent) as tmp:
        stage = Path(tmp) / "verified"
        stage.mkdir()
        with tempfile.TemporaryFile(dir=tmp) as data:
            api(f"artifacts/{artifact_id}/zip", stdout=data)
            data.seek(0)
            require(artifact["digest"] == "sha256:" + hashlib.file_digest(data, "sha256").hexdigest(),
                    "artifact digest")
            with zipfile.ZipFile(data) as archive:
                unpack(archive, stage, identity | producer, plan.read_text(), version)
        # Replace the empty output directory only after checking the last file.
        stage.replace(directory)
    print(f"semver-rustdoc: reused {identity['commit']} run {producer['run']}/{producer['attempt']} "
          f"artifact {artifact_id} {artifact['digest']}")


if __name__ == "__main__":
    try:
        if sys.argv[1] == "record":
            record(Path(sys.argv[2]))
        elif sys.argv[1] == "restore":
            restore(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4])
        else:
            sys.exit(2)
    except (OSError, ValueError, TypeError, KeyError, subprocess.CalledProcessError, zipfile.BadZipFile) as exc:
        print(f"semver-rustdoc: optional {sys.argv[1]} unavailable ({type(exc).__name__})", file=sys.stderr)
        sys.exit(1)
