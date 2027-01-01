"""Offline tests of the companion verification boundary. No downloads or uploads."""
import importlib.util
import json
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch


def load(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


check = load("verify-colony-release")
rc = check.rc
fixture = load("test_release_candidate")
SHA = "a" * 40
VERSION = "1.2.3"


class ColonyRelease(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(check, "checkout_version", return_value=VERSION))
        self.enterContext(patch.object(rc, "git", return_value=""))
        self.enterContext(patch.object(fixture.helper, "WORKFLOW", rc.WORKFLOW))
        self.enterContext(patch.object(rc, "run", side_effect=self.command))
        self.enterContext(patch.object(rc, "api", side_effect=self.api))
        self.stage("linux-x86_64")

    def stage(self, target):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.folder = Path(work.name) / "candidate"
        self.folder.mkdir()
        self.args = SimpleNamespace(folder=self.folder, target=target, sha=SHA,
                                    ref=rc.MAIN, run_id=101, attempt=2, mode="inspect",
                                    ci_run_id=100, ci_attempt=1, receipt=self.folder.parent / "receipt.json")
        base = f"meerkat-connect-forge-{VERSION}-{self.args.target}"
        self.archive = self.folder / (base + ".tar.gz")
        self.index = self.folder / (base + "-index.json")
        self.checksum = self.folder / (self.archive.name + ".sha256")
        self.bundle = self.folder / "provenance.jsonl"
        self.archive.write_bytes(b"inert bytes")
        self.entry = dict(schema=1, commit=SHA, version=VERSION, target=self.args.target,
                          archive=self.archive.name, sha256=rc.assets.sha256(self.archive),
                          size=self.archive.stat().st_size, python="3.12")
        self.index.write_text(json.dumps(self.entry))
        self.refresh_checksum()
        self.bundle.write_text("bundle")
        self.public = [self.archive, self.index, self.checksum]
        self.receipts = []
        self.calls = []
        self.tags = []
        self.fault = {}

    def refresh_checksum(self):
        self.checksum.write_bytes("".join(f"{rc.assets.sha256(p)}  {p.name}\n"
                                           for p in (self.archive, self.index)).encode())

    def command(self, argv):
        if argv[1] == "-I":
            self.receipts.append(argv)
            rc.require(self.args.receipt.exists(), "receipt refused")
            return b""
        self.assertEqual(argv[:3], ["gh", "attestation", "verify"])
        self.assertEqual(argv[argv.index("--bundle") + 1], str(self.bundle))
        path = Path(argv[3])
        self.calls.append(path)
        metadata = dict(sha=SHA, run_id=101, attempt=2, ref=self.args.ref)
        metadata.update(self.fault)
        digest = metadata.pop("digest", rc.assets.sha256(path))
        subject = metadata.pop("subject", path.name)
        return json.dumps(fixture.verified_fixture(subject, digest, **metadata)).encode()

    def api(self, endpoint):
        if "/git/ref/tags/" in endpoint:
            self.tags.append(endpoint.split("/")[-1])
            return {"object": {"type": "commit", "sha": SHA}}
        ci = endpoint.endswith("/100/attempts/1")
        if not ci:
            self.assertTrue(endpoint.endswith("/101/attempts/2"))
        return dict(id=100 if ci else 101, run_attempt=1 if ci else 2, head_sha=SHA,
                    repository=dict(full_name=rc.REPOSITORY), head_repository=dict(full_name=rc.REPOSITORY),
                    head_branch="main" if ci else self.args.ref.split("/", 2)[2],
                    path=".github/workflows/ci.yml" if ci else rc.WORKFLOW,
                    event="push" if ci else "workflow_dispatch", status="completed", conclusion="success")

    def test_inspect_reads_only_local_files(self):
        self.assertEqual(set(check.verify(self.args)["sha256"]), {p.name for p in self.public})
        self.assertFalse(self.calls or self.tags or self.receipts)

    def test_unknown_platform_rejected_even_with_matching_files(self):
        self.stage("windows-arm64")
        self.args.mode = "candidate"
        with self.assertRaisesRegex(rc.ProtocolError, "unsupported companion target"):
            check.verify(self.args)
        self.assertFalse(self.calls or self.tags or self.receipts)

    def test_rejects_incomplete_or_changed_files(self):
        for path in (*self.public, self.bundle):
            with self.subTest(path=path):
                content = path.read_bytes()
                path.unlink()
                with self.assertRaises(rc.ProtocolError):
                    check.verify(self.args)
                path.write_bytes(content)
        for path in self.public:
            content = path.read_bytes()
            path.write_bytes(content + b" ")
            with self.assertRaises(rc.ProtocolError):
                check.verify(self.args)
            path.write_bytes(content)
        (self.folder / "additional").touch()
        with self.assertRaises(rc.ProtocolError):
            check.verify(self.args)

    def test_refuses_a_link_to_matching_bytes(self):
        copy = self.bundle.rename(self.folder.parent / "elsewhere")
        self.bundle.symlink_to(copy)
        with self.assertRaises(rc.ProtocolError):
            check.verify(self.args)

    def test_changed_index_with_matching_checksum(self):
        for key, bad in (("schema", True), ("size", 11.0), ("python", "3.11"), ("commit", "b"*40),
                         ("target", "macos-arm64"), ("version", "9.8.7"), ("new", "extra")):
            with self.subTest(key=key):
                self.index.write_text(json.dumps({**self.entry, key: bad}))
                self.refresh_checksum()
                with self.assertRaises(rc.ProtocolError):
                    check.verify(self.args)
        self.index.write_text('{"schema":1,' + json.dumps(self.entry)[1:])
        self.refresh_checksum()
        with self.assertRaisesRegex(rc.ProtocolError, "duplicate"):
            check.verify(self.args)

    def test_cannot_swap_the_checksum_lines(self):
        self.checksum.write_bytes(b"".join(reversed(self.checksum.read_bytes().splitlines(True))))
        with self.assertRaisesRegex(rc.ProtocolError, "checksums"):
            check.verify(self.args)

    def test_windows_checksums_must_match_the_signers_lf_bytes(self):
        self.stage("windows-x86_64")
        self.args.mode = "candidate"
        self.checksum.write_bytes(self.checksum.read_bytes().replace(b"\n", b"\r\n"))
        with self.assertRaisesRegex(rc.ProtocolError, "checksums"):
            check.verify(self.args)
        self.assertFalse(self.calls or self.tags or self.receipts)

    def test_verified_evidence_must_match_attempt_and_subject(self):
        self.args.mode = "candidate"
        for key, value in (("attempt", 3), ("run_id", 99), ("sha", "c"*40), ("event", "push"),
                           ("ref", "refs/heads/other"), ("digest", "d"*64)):
            with self.subTest(key=key):
                self.fault = {key: value}
                with self.assertRaises(rc.ProtocolError):
                    check.verify(self.args)

    def test_candidate_only_branch_and_receipt_refusal(self):
        self.args.mode, self.args.ref = "candidate", "refs/heads/topic/a"
        check.verify(self.args)
        self.assertEqual(self.calls, self.public)
        self.args.mode = "release"
        with self.assertRaisesRegex(rc.ProtocolError, "release requires"):
            check.verify(self.args)
        self.args.ref = rc.MAIN
        with self.assertRaisesRegex(rc.ProtocolError, "receipt refused"):
            check.verify(self.args)
        self.assertFalse(self.tags)

    def test_same_digest_attested_for_other_platform_is_refused(self):
        for target, other in (("linux-arm64", "linux-x86_64"), ("macos-x86_64", "macos-arm64"),
                              ("windows-x86_64", "linux-x86_64")):
            with self.subTest(target=target):
                self.stage(target)
                self.args.mode = "release"
                self.fault = {"subject": self.archive.name.replace(target, other)}
                with self.assertRaisesRegex(rc.ProtocolError, "attestation subject mismatch"):
                    check.verify(self.args)
                self.assertFalse(self.receipts or self.tags)

    def test_release_bound_to_all_tags_and_three_scanned_files(self):
        for target in ("linux-x86_64", "linux-arm64", "macos-arm64", "macos-x86_64", "windows-x86_64"):
            with self.subTest(target=target):
                self.stage(target)
                self.args.mode, self.args.ref = "release", "refs/tags/v" + VERSION
                self.args.receipt.touch()
                result = check.verify(self.args)
                self.assertEqual(result["target"], target)
                self.assertEqual(self.calls, self.public)
                self.assertEqual(self.tags, [f"v{VERSION}", f"meta-v{VERSION}", f"colony-v{VERSION}"])
                self.assertEqual(result["tag"], self.tags[-1])
                self.assertEqual(self.receipts[0][2:], [str(check.CHECK), "--companion", "--target", target,
                                 "--receipt", str(self.args.receipt), "--release-commit", SHA, "--version", VERSION,
                                 *map(str, self.public)])

    def test_mismatched_tag_or_unsuccessful_run_refused(self):
        self.args.mode = "release"
        self.args.receipt.touch()
        for part in ("100/attempts/1", "101/attempts/2", "tags/meta-v"):
            def bad_read(endpoint):
                value = self.api(endpoint)
                if part in endpoint:
                    if "object" in value:
                        value["object"]["sha"] = "b" * 40
                    else:
                        value["conclusion"] = "failure"
                return value

            with self.subTest(part=part), patch.object(rc, "api", side_effect=bad_read):
                with self.assertRaises(rc.ProtocolError):
                    check.verify(self.args)


if __name__ == "__main__":
    unittest.main()
