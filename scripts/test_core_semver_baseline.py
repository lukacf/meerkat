"""Offline producer/run binding, inventory and atomic fallback for Core rustdoc."""

import hashlib
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import core_semver_baseline as baseline


class CoreBaseline(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name)
        self.dest = root / "out"
        self.dest.mkdir()
        self.plan = root / "plan"
        self.plan.write_text("a\ta\tf,g\nb\tb\t\ncli\t-\tno library target\n")

    def restore(self, branch="main", *, run=None, artifact=None, inputs=None, manifest=None,
                last=None, files=None, duplicate=False, run_count=None, artifact_count=1):
        sha, rustc = "a" * 40, "b" * 40
        repo = {"full_name": baseline.REPO}
        producer = dict(repository=repo, head_repository=repo, head_sha=sha, head_branch=branch,
                        path=".github/workflows/release-semver-readiness.yml", status="completed",
                        conclusion="success", event="push", id=5, run_attempt=2)
        identity = dict(commit=sha, tree="tree", lock="lock", compiler=f"rustc v\ncommit-hash: {rustc}\n")
        receipt = dict(identity, run=5, attempt=2, ref=f"refs/heads/{branch}")
        crates = {n: dict(file=n + ".json", features=f, format_version=42,
                          sha256=hashlib.sha256(n.encode()).hexdigest()) for n, f in (("a", ["f", "g"]), ("b", []))}
        crates["b"].update(last or {})
        index = dict(schema_version=1, version="1.2.3", commit_sha=sha, rustc_version="rustc v",
                     rustc_commit_hash=rustc, skipped={"cli": "no library target"}, crates=crates,
                     rustdoc_flags=["--document-private-items", "--document-hidden-items", "--cap-lints allow"])
        payload = {"inputs.json": json.dumps(receipt | (inputs or {})),
                   "manifest.json": json.dumps(index | (manifest or {})), "a.json": "a", "b.json": "b"}
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as archive:
            for name, data in (payload | (files or {})).items():
                if data is not None:
                    archive.writestr(name, data)
        name = f"core-semver-rustdoc-{sha}-2"
        item = dict(name=name, id=9, expired=False, digest="sha256:" + hashlib.sha256(buf.getvalue()).hexdigest(),
                    workflow_run=dict(id=5, head_sha=sha, head_branch=branch))
        responses = {
            f"workflows/release-semver-readiness.yml/runs?event=push&head_sha={sha}&status=success":
                {"total_count": run_count if run_count is not None else (2 if duplicate else 1),
                 "workflow_runs": [producer | (run or {})] * (2 if duplicate else 1)},
            f"runs/5/artifacts?name={name}": {"total_count": artifact_count, "artifacts": [item | (artifact or {})]},
        }

        def api(path, *, stdout):
            if path == "artifacts/9/zip":
                stdout.write(buf.getvalue())
            else:
                return baseline.subprocess.CompletedProcess([], 0, stdout=json.dumps(responses[path]))

        with patch.dict(os.environ, GITHUB_REF="refs/tags/v1.2.3"), \
                patch.object(baseline, "inputs", return_value=identity), patch.object(baseline, "api", api):
            baseline.restore(self.dest, self.plan, "1.2.3")

    def test_main_and_matching_maintenance_push(self):
        for branch in ("main", "release/1.2.3"):
            self.restore(branch)
            self.assertEqual(sorted(p.name for p in self.dest.iterdir()), ["a.json", "b.json", "manifest.json"])
            self.assertEqual((self.dest / "b.json").read_bytes(), b"b")
            self.dest = self.dest.parent / "other"
            self.dest.mkdir(exist_ok=True)

    def test_refusals_leave_the_generation_directory_empty(self):
        for args in (
            dict(run_count=2), dict(artifact_count=2),
            dict(run_count=True), dict(artifact_count=True),
            dict(run_count=1.0), dict(artifact_count=1.0),
            dict(run_count="1"), dict(artifact_count="1"),
            dict(duplicate=True), dict(branch="release/1.2.4"), dict(run=dict(event="pull_request")),
            dict(run=dict(path="other")), dict(run=dict(conclusion="failure")), dict(run=dict(head_sha="other")),
            dict(run=dict(head_repository=dict(full_name="fork"))), dict(artifact=dict(expired=True)),
            dict(artifact=dict(digest="wrong")), dict(artifact=dict(name="wrong")),
            dict(artifact=dict(workflow_run=dict(id=6))), dict(inputs=dict(attempt=1)), dict(inputs=dict(tree="old")),
            dict(inputs=dict(lock="old")), dict(inputs=dict(compiler="other")), dict(inputs=dict(run=4)),
            dict(manifest=dict(version="1.2.2")), dict(manifest=dict(skipped={})), dict(manifest=dict(crates={})),
            dict(manifest=dict(rustdoc_flags=[])), dict(manifest=dict(commit_sha="old")),
            dict(manifest=dict(rustc_commit_hash="old")), dict(last=dict(features=["extra"])),
            dict(last=dict(file="other.json")), dict(last=dict(format_version=3)),
            dict(files={"b.json": None}), dict(files={"extra.json": "other"}), dict(files={"b.json": "changed"}),
        ):
            with self.subTest(args=args), self.assertRaises(ValueError):
                self.restore(**args)
            self.assertEqual(list(self.dest.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
