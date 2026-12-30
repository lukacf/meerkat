"""Offline checks for reuse of the tagged Meta main measurement."""

import hashlib
import io
import json
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import meta_semver_baseline as baseline


class MetaBaseline(unittest.TestCase):
    def restore(self, dest, *, run=None, artifact=None, manifest=None, files=None,
                run_count=1, artifact_count=1):
        sha, rustc = "a" * 40, "b" * 40
        repo = {"full_name": baseline.REPO}
        producer = dict(repository=repo, head_repository=repo, head_sha=sha, head_branch="main",
                        event="push", path=".github/workflows/meta-semver-readiness.yml",
                        conclusion="success", id=43, run_attempt=2)
        crates = ["meta-extension-state", "meerkat-meta"]
        entries = {c: dict(file=c + ".json", sha256=hashlib.sha256(c.encode()).hexdigest()) for c in crates}
        doc = dict(schema_version=1, version="0.9.34", commit_sha=sha, rustc_commit_hash=rustc, crates=entries)
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w") as z:
            z.writestr("manifest.json", json.dumps(doc | (manifest or {})))
            for file, content in (files or {c + ".json": c for c in crates}).items():
                z.writestr(file, content)
        name = f"meta-semver-rustdoc-{sha}-2"
        record = dict(id=88, name=name, expired=False, digest="sha256:" + hashlib.sha256(archive.getvalue()).hexdigest())
        replies = {
            f"workflows/meta-semver-readiness.yml/runs?event=push&branch=main&head_sha={sha}&status=success":
                json.dumps({"total_count": run_count, "workflow_runs": [producer | (run or {})]}),
            f"runs/43/artifacts?name={name}": json.dumps({"total_count": artifact_count, "artifacts": [record | (artifact or {})]}),
            "artifacts/88/zip": archive.getvalue(),
        }
        with patch.object(baseline.subprocess, "check_output", return_value=sha) as git, \
                patch.object(baseline, "api", side_effect=replies.__getitem__):
            baseline.restore("0.9.34", rustc, dest, crates)
            git.assert_called_once_with(["git", "rev-parse", "--verify", "refs/tags/meta-v0.9.34^{commit}"], text=True)

    def test_exact_main(self):
        with tempfile.TemporaryDirectory() as temp:
            dest = Path(temp) / "main"
            self.restore(dest)
            self.assertEqual((dest / "meerkat-meta.json").read_bytes(), b"meerkat-meta")
            self.assertEqual((dest / "meta-extension-state.json").read_bytes(), b"meta-extension-state")

    def test_misses(self):
        for case in (
            dict(run_count=2), dict(artifact_count=2),
            dict(run_count=True), dict(artifact_count="1"),
            dict(run={"event": "pull_request"}), dict(run={"head_branch": "other"}),
            dict(run={"head_repository": {"full_name": "other/repo"}}),
            dict(run={"conclusion": "failure"}), dict(run={"head_sha": "d" * 40}),
            dict(run={"path": "other.yml"}), dict(artifact={"expired": True}),
            dict(artifact={"name": f"meta-semver-rustdoc-{'a' * 40}-1"}),
            dict(artifact={"digest": "sha256:" + "0" * 64}),
            dict(manifest={"version": "0.9.33"}), dict(manifest={"rustc_commit_hash": "e" * 40}),
            dict(manifest={"commit_sha": "f" * 40}), dict(manifest={"crates": {}}),
            dict(files={"meta-extension-state.json": "meta-extension-state"}),
            dict(files={"meta-extension-state.json": "meta-extension-state", "meerkat-meta.json": "wrong"}),
        ):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as temp:
                dest = Path(temp) / "main"
                with self.assertRaises(ValueError):
                    self.restore(dest, **case)
                self.assertFalse((dest / "manifest.json").exists())


if __name__ == "__main__":
    unittest.main()
