"""Read a prior Meta main measurement. A miss leaves the crates.io path intact."""

import hashlib
import io
import json
import re
import subprocess
import sys
import zipfile
from pathlib import Path

REPO = "lukacf/meerkat"
WORKFLOW = "meta-semver-readiness.yml"


def api(path):
    return subprocess.check_output(["gh", "api", f"repos/{REPO}/actions/{path}"])


def require(ok, message):
    if not ok:
        raise ValueError(message)


def complete_listing(response, key):
    # One match on a partial page cannot establish uniqueness.
    rows = response[key]
    count = response.get("total_count")
    require(isinstance(rows, list) and type(count) is int and count == len(rows), f"incomplete {key}")
    return rows


def restore(version, rustc, dest, crates):
    require(re.fullmatch(r"\d+\.\d+\.\d+", version) and re.fullmatch("[0-9a-f]{40}", rustc),
            "missing version or compiler identity")
    require(crates and all(re.fullmatch("[a-zA-Z0-9_-]+", c) for c in crates), "crate names")
    sha = subprocess.check_output(
        ["git", "rev-parse", "--verify", f"refs/tags/meta-v{version}^{{commit}}"], text=True
    ).strip()
    require(re.fullmatch("[0-9a-f]{40}", sha), "invalid tag")
    runs = json.loads(api(f"workflows/{WORKFLOW}/runs?event=push&branch=main&head_sha={sha}&status=success"))
    (run,) = [r for r in complete_listing(runs, "workflow_runs")
            if r["repository"]["full_name"] == r["head_repository"]["full_name"] == REPO
            and r["path"] == f".github/workflows/{WORKFLOW}" and r["head_sha"] == sha
            and r["event"] == "push" and r["head_branch"] == "main" and r["conclusion"] == "success"]
    run_id, attempt = int(run["id"]), int(run["run_attempt"])
    name = f"meta-semver-rustdoc-{sha}-{attempt}"
    artifacts = json.loads(api(f"runs/{run_id}/artifacts?name={name}"))
    (artifact,) = [a for a in complete_listing(artifacts, "artifacts")
                   if a["name"] == name and not a["expired"]]
    artifact_id = int(artifact["id"])
    data = api(f"artifacts/{artifact_id}/zip")
    require(artifact["digest"] == "sha256:" + hashlib.sha256(data).hexdigest(), "archive digest")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        names = ["manifest.json", *(f"{c}.json" for c in crates)]
        require(sorted(archive.namelist()) == sorted(names), "crate inventory")
        raw = archive.read("manifest.json")
        manifest = json.loads(raw)
        require(manifest["schema_version"] == 1 and manifest["version"] == version
                and manifest["commit_sha"] == sha and manifest["rustc_commit_hash"] == rustc
                and set(manifest["crates"]) == set(crates), "incompatible manifest")
        dest.mkdir()
        for crate in crates:
            filename = f"{crate}.json"
            entry = manifest["crates"][crate]
            content = archive.read(filename)
            require(entry["file"] == filename and entry["sha256"] == hashlib.sha256(content).hexdigest(),
                    "crate digest")
            (dest / filename).write_bytes(content)
        (dest / "manifest.json").write_bytes(raw)
    print(f"semver-breaks: Meta baseline {sha} run {run_id}/{attempt} artifact {artifact_id} {artifact['digest']}")


if __name__ == "__main__":
    try:
        restore(sys.argv[1], sys.argv[2], Path(sys.argv[3]), sys.argv[4:])
    except (OSError, ValueError, TypeError, KeyError, subprocess.CalledProcessError, zipfile.BadZipFile) as exc:
        print(f"semver-breaks: no compatible Meta main artifact ({type(exc).__name__})", file=sys.stderr)
        sys.exit(1)
