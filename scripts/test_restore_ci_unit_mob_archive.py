#!/usr/bin/env python3
import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

SPEC = importlib.util.spec_from_file_location(
    "restore_archive", Path(__file__).with_name("restore-ci-unit-mob-archive.py")
)
RESTORE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RESTORE)
COMMIT = "a" * 40


class ArchiveReuseTests(unittest.TestCase):
    def run_row(self):
        return {
            "id": 10,
            "head_sha": COMMIT,
            "event": "push",
            "status": "completed",
            "conclusion": "success",
            "path": ".github/workflows/ci.yml",
            "head_repository": {"full_name": "owner/repo"},
        }

    def artifact(self):
        return {
            "id": 20,
            "name": f"nextest-unit-mob-{COMMIT}",
            "expired": False,
            "digest": "sha256:" + "b" * 64,
            "workflow_run": {"id": 10, "head_sha": COMMIT},
        }

    def test_only_completed_successful_exact_commit_trusted_ci_is_reusable(self):
        row = self.run_row()
        self.assertEqual(
            RESTORE.candidate_runs([row], "owner/repo", COMMIT, 11), [10]
        )
        self.assertEqual(
            RESTORE.candidate_runs(
                [{**row, "event": "workflow_dispatch"}], "owner/repo", COMMIT, 11
            ),
            [10],
        )
        for field, value in [
            ("id", 11),
            ("id", -1),
            ("head_sha", "b" * 40),
            ("event", "pull_request"),
            ("event", "pull_request_target"),
            ("event", "workflow_run"),
            ("status", "in_progress"),
            ("conclusion", "failure"),
            ("path", ".github/workflows/untrusted.yml"),
            ("head_repository", None),
            ("head_repository", {"full_name": "fork/repo"}),
        ]:
            with self.subTest(field=field, value=value):
                self.assertEqual(
                    RESTORE.candidate_runs(
                        [{**row, field: value}], "owner/repo", COMMIT, 11
                    ),
                    [],
                )

    def test_dispatched_ci_retains_every_provenance_requirement(self):
        row = {**self.run_row(), "event": "workflow_dispatch"}
        for field, value in [
            ("head_sha", "b" * 40),
            ("status", "in_progress"),
            ("conclusion", "cancelled"),
            ("path", ".github/workflows/untrusted.yml"),
            ("head_repository", {"full_name": "fork/repo"}),
        ]:
            with self.subTest(field=field):
                self.assertEqual(
                    RESTORE.candidate_runs(
                        [{**row, field: value}], "owner/repo", COMMIT, 11
                    ),
                    [],
                )

    def test_discovery_includes_dispatched_runs(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            with patch.object(
                RESTORE, "github_json", return_value={"workflow_runs": []}
            ) as request:
                RESTORE.restore("owner/repo", COMMIT, 11, Path("unused.tar.zst"))
        endpoint = request.call_args.args[0]
        self.assertNotIn("event=", endpoint)
        self.assertIn(f"head_sha={COMMIT}", endpoint)
        self.assertIn("status=success", endpoint)
        # The build action reads this line to decide whether to build.
        self.assertEqual(stdout.getvalue(), "reused=false\n")
        self.assertIn("building from source", stderr.getvalue())

    def test_artifact_identity_digest_and_uniqueness_are_required(self):
        row = self.artifact()
        self.assertEqual(RESTORE.select_artifact([row], COMMIT, 10), row)
        self.assertIsNone(RESTORE.select_artifact([row, row], COMMIT, 10))
        for field, value in [
            ("name", "nextest-unit-mob-wrong"),
            ("expired", True),
            ("digest", None),
            ("digest", "sha256:bad"),
            ("id", True),
            ("workflow_run", {"id": 12, "head_sha": COMMIT}),
            ("workflow_run", {"id": 10, "head_sha": "b" * 40}),
        ]:
            with self.subTest(field=field):
                self.assertIsNone(
                    RESTORE.select_artifact([{**row, field: value}], COMMIT, 10)
                )

    def test_default_mob_archive_on_later_page_uses_consumers_filename(self):
        row = {**self.artifact(), "name": "nextest-mob-10"}
        with tempfile.TemporaryDirectory() as directory:
            destination = Path(directory) / "nextest-unit-mob.tar.zst"
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as archive:
                archive.writestr("nextest-mob.tar.zst", b"main unit mob")
            row["digest"] = "sha256:" + hashlib.sha256(data.getvalue()).hexdigest()

            def api(command, **kwargs):
                endpoint = command[2]
                if "/workflows/ci.yml/runs?" in endpoint:
                    result = {"workflow_runs": [self.run_row()]}
                elif "/runs/10/artifacts?" in endpoint:
                    self.assertEqual(command[3:], ["--paginate", "--slurp"])
                    result = [
                        {"artifacts": [{**row, "name": "nextest-mob-openai-live-10"}]},
                        {"artifacts": [row]},
                    ]
                else:
                    self.assertEqual(endpoint, "repos/owner/repo/actions/artifacts/20/zip")
                    kwargs["stdout"].write(data.getvalue())
                    return subprocess.CompletedProcess(command, 0)
                return subprocess.CompletedProcess(command, 0, json.dumps(result))

            with patch.object(RESTORE.subprocess, "run", side_effect=api):
                stdout = io.StringIO()
                with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(io.StringIO()):
                    RESTORE.restore("owner/repo", COMMIT, 11, destination)
            self.assertEqual(destination.read_bytes(), b"main unit mob")
            self.assertEqual(stdout.getvalue(), "reused=true\nsource_run_id=10\nsource_artifact_id=20\n")

    def test_run_key_does_not_admit_variants_wrong_run_or_ambiguous_archives(self):
        row = {**self.artifact(), "name": "nextest-mob-10"}
        for name in ["nextest-mob-openai-live-10", "nextest-mob-11", "nextest-mob-10-extra"]:
            self.assertIsNone(RESTORE.select_artifact([{**row, "name": name}], COMMIT, 10))
        self.assertIsNone(RESTORE.select_artifact([row, self.artifact()], COMMIT, 10))
        self.assertIsNone(RESTORE.select_artifact([row, row], COMMIT, 10))
        wrong = {**row, "workflow_run": {"id": 10, "head_sha": "b" * 40}}
        self.assertIsNone(RESTORE.select_artifact([wrong], COMMIT, 10))

    def test_run_key_rejects_legacy_or_extra_zip_members(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for members in [["nextest-unit-mob.tar.zst"], ["nextest-mob.tar.zst", "extra"]]:
                download = root / "archive.zip"
                with zipfile.ZipFile(download, "w") as archive:
                    for member in members:
                        archive.writestr(member, b"content")
                digest = "sha256:" + hashlib.sha256(download.read_bytes()).hexdigest()
                with self.assertRaisesRegex(ValueError, "expected unit archive"):
                    RESTORE.extract_verified_archive(download, digest, root / "out", "nextest-mob.tar.zst")
                self.assertFalse((root / "out").exists())

    def test_verified_zip_extracts_only_the_expected_nonempty_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            download = root / "download.zip"
            destination = root / "archive.tar.zst"
            with zipfile.ZipFile(download, "w") as archive:
                archive.writestr("nextest-unit-mob.tar.zst", b"exact archive")
            digest = "sha256:" + hashlib.sha256(download.read_bytes()).hexdigest()
            RESTORE.extract_verified_archive(download, digest, destination)
            self.assertEqual(destination.read_bytes(), b"exact archive")
            with self.assertRaisesRegex(ValueError, "digest"):
                RESTORE.extract_verified_archive(download, "sha256:" + "0" * 64, destination)
            self.assertEqual(destination.read_bytes(), b"exact archive")

    def test_unexpected_zip_paths_and_empty_archives_fail_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, content in [
                ("../escape", b"bad"),
                ("nextest-unit-mob.tar.zst", b""),
            ]:
                with self.subTest(name=name):
                    download = root / "download.zip"
                    destination = root / "archive.tar.zst"
                    with zipfile.ZipFile(download, "w") as archive:
                        archive.writestr(name, content)
                    digest = "sha256:" + hashlib.sha256(download.read_bytes()).hexdigest()
                    with self.assertRaises(ValueError):
                        RESTORE.extract_verified_archive(download, digest, destination)
                    self.assertFalse(destination.exists())
                    self.assertFalse((root.parent / "escape").exists())

    def test_api_failure_is_not_reported_as_successful_reuse(self):
        with patch.object(
            RESTORE.subprocess,
            "run",
            side_effect=subprocess.CalledProcessError(1, ["gh", "api"]),
        ):
            with self.assertRaises(subprocess.CalledProcessError):
                RESTORE.github_json("repos/owner/repo/actions/runs")


if __name__ == "__main__":
    unittest.main()
