#!/usr/bin/env python3
"""Self-test for the SDK binary digest release tooling (#1739).

scripts/release-stamp-sdk-binary-digests, on synthetic releases and a stubbed
`gh` (no network): it writes nothing unless the manifest is the complete one
for the tag and every rkat-rpc archive is within the SDKs' 256 MiB cap,
re-hashes to its manifest entry, carries a build attestation from the
repository's release workflow and holds exactly one binary at its root, and
both SDK packages carry the tag's version. The pinned binary digest is the
binary's inside the verified archive. `verify`, which the release workflow runs
on each built package before publishing it, refuses an unstamped,
wrong-version, incomplete or different table. The committed modules are the
unstamped rendering, so a source tree pins nothing.

scripts/release-await-binary-manifest, on a stubbed `gh`: it proceeds once
the release carries checksums.sha256 and index.json, refuses a package
recovery whose release has none, fails at once when the trailing publisher
failed, counts a failed API call as "not yet", and gives up at its deadline.

scripts/check-release-archive-shape, which every release build job runs on
each archive it has packed, before the archive is stamped, attested or
uploaded: it fails an archive with an extra member and one with an extension
header, and an `rkat-rpc` archive larger than the SDKs download at most,
reaches the verdict of the SDK suites on every shared archive, and checks
nothing under a name that is no release asset. The stamp reads an archive
through the same function.

scripts/release-pack-archive, which the build jobs that can run on a macOS
runner pack with: one plain ustar member the check takes, and nothing packed
under a name that is not a plain file name or for what is no regular file.
And release.yml's sparse checkouts of the workflow's own commit: the files
each one lists are enough to run the check, and the packing script where the
job packs with it. And release.yml's two publishers: the step right before
each upload of archives, run as the workflow has it, reads every archive of
the set, stops at one the SDKs refuse and at a set that is empty. And the
trigger of sdk-installer-rows.yml: its paths filter is the list a row here
holds, the files the two SDKs' installers are written in and the rows' own
files, not every module the packages import.
"""

from __future__ import annotations

import gzip
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS.parent
STAMP = SCRIPTS / "release-stamp-sdk-binary-digests"
AWAIT = SCRIPTS / "release-await-binary-manifest"
SHAPE_CHECK = SCRIPTS / "check-release-archive-shape"
# The archives both SDK suites run their installers over (see its generate.py).
ARCHIVE_FIXTURES = REPO_ROOT / "sdks/test-fixtures/release-archives"
REPO = "example/meerkat"


def load_stamp():
    """The stamp script as a module, for the rows that call one of its functions."""
    loader = importlib.machinery.SourceFileLoader("release_stamp_under_test", str(STAMP))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module
# The release workflow run from main or from the tag, anchored at both ends.
IDENTITY = (
    r"^https://github\.com/example/meerkat/\.github/workflows/release\.yml"
    r"@refs/(heads/main|tags/v9\.9\.9)$"
)

# `gh attestation verify <file> --repo R --cert-identity-regex I
# --deny-self-hosted-runners --format json`: logs each call; answers the
# N-th call with the N-th word of STUB_GH_OUTCOMES ("transient": an HTTP 502,
# "refused": a policy refusal); refuses the files named in STUB_GH_UNATTESTED
# (HTTP 404); otherwise prints STUB_GH_STDOUT when set, else one verified
# statement whose subject is the file's name edited by STUB_GH_SUBJECT_SED,
# with its sha256 or STUB_GH_SUBJECT_SHA256.
GH_ATTESTATION_STUB = """#!/bin/sh
printf '%s\\n' "$*" >> "$STUB_GH_LOG"
[ "$1 $2" = "attestation verify" ] || { echo "stub gh: unsupported $*" >&2; exit 2; }
call="$(wc -l < "$STUB_GH_LOG")"
outcome="$(printf '%s\\n' $STUB_GH_OUTCOMES | sed -n "${call}p")"
case "$outcome" in
  transient) echo "Error: HTTP 502: Bad Gateway" >&2; exit 1 ;;
  refused) echo "Error: verifying with issuer \\"sigstore.dev\\": SAN does not match" >&2; exit 1 ;;
esac
for name in $STUB_GH_UNATTESTED; do
  case "$3" in */"$name") echo "Error: HTTP 404: Not Found" >&2; exit 1 ;; esac
done
if [ -n "${STUB_GH_STDOUT:-}" ]; then printf '%s\\n' "$STUB_GH_STDOUT"; exit 0; fi
subject="$(basename "$3" | sed -e "${STUB_GH_SUBJECT_SED:-s/^//}")"
digest="${STUB_GH_SUBJECT_SHA256:-$(python3 -I -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$3")}"
printf '[{"verificationResult": {"statement": {"subject": [{"name": "%s", "digest": {"sha256": "%s"}}]}}}]\\n' "$subject" "$digest"
"""
PYTHON_MODULE = Path("sdks/python/meerkat/_rkat_rpc_digests.py")
TYPESCRIPT_MODULE = Path("sdks/typescript/src/rkat-rpc-digests.ts")
TS_ASSIGNMENT = "export const RKAT_RPC_DIGESTS: RkatRpcDigests = "

VERSION = "9.9.9"
TAG = f"v{VERSION}"
PREFIXES = ("rkat", "rkat-mcp", "rkat-rest", "rkat-rpc")
TARGETS = (
    ("x86_64-unknown-linux-gnu", "tar.gz"),
    ("aarch64-unknown-linux-gnu", "tar.gz"),
    ("aarch64-apple-darwin", "tar.gz"),
    ("x86_64-apple-darwin", "tar.gz"),
    ("x86_64-pc-windows-msvc", "zip"),
)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def binary_name(target: str) -> str:
    return "rkat-rpc.exe" if "windows" in target else "rkat-rpc"


def binary_for(target: str) -> bytes:
    return f"rkat-rpc {VERSION} for {target}\n".encode()


def archive_bytes(extension: str, members: dict[str, bytes]) -> bytes:
    buffer = io.BytesIO()
    if extension == "tar.gz":
        with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
            for name, data in members.items():
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = 0o755
                archive.addfile(info, io.BytesIO(data))
    else:
        with zipfile.ZipFile(buffer, "w") as archive:
            for name, data in members.items():
                archive.writestr(name, data)
    return buffer.getvalue()


def all_archive_names() -> list[str]:
    return sorted(
        f"{prefix}-{VERSION}-{target}.{extension}"
        for prefix in PREFIXES
        for target, extension in TARGETS
    )


def rpc_asset(target: str, extension: str) -> str:
    return f"rkat-rpc-{VERSION}-{target}.{extension}"


class Fixture:
    """A complete synthetic release plus a minimal SDK tree to stamp."""

    def __init__(self, root: Path):
        self.root = root
        self.release = root / "release"
        self.repo = root / "repo"
        self.bin = root / "bin"
        self.gh_log = root / "gh.log"
        self.unattested: list[str] = []
        self.outcomes: list[str] = []
        self.subject_sed = ""
        self.subject_sha256 = ""
        self.gh_stdout = ""
        self.release.mkdir()
        self.bin.mkdir()
        (self.bin / "gh").write_text(GH_ATTESTATION_STUB, encoding="utf-8")
        (self.bin / "gh").chmod(0o755)
        digests = {name: sha256(name.encode()) for name in all_archive_names()}
        for target, extension in TARGETS:
            asset = rpc_asset(target, extension)
            data = archive_bytes(extension, {binary_name(target): binary_for(target)})
            (self.release / asset).write_bytes(data)
            digests[asset] = sha256(data)
        self.write_checksums(digests)
        self.write_index(all_archive_names())
        for module in (PYTHON_MODULE, TYPESCRIPT_MODULE):
            (self.repo / module).parent.mkdir(parents=True)
            shutil.copyfile(REPO_ROOT / module, self.repo / module)
        self.set_versions(VERSION, VERSION)

    def write_checksums(self, digests: dict[str, str]) -> None:
        lines = "".join(f"{digests[name]}  {name}\n" for name in sorted(digests))
        (self.release / "checksums.sha256").write_text(lines, encoding="utf-8")

    def checksums(self) -> dict[str, str]:
        lines = (self.release / "checksums.sha256").read_text(encoding="utf-8").splitlines()
        return {name: digest for digest, name in (line.split("  ", 1) for line in lines)}

    def write_index(self, artifacts: list[str], tag: str = TAG) -> None:
        index = {
            "version": tag.lstrip("v"),
            "tag": tag,
            "artifacts": artifacts,
            "checksums": "checksums.sha256",
        }
        (self.release / "index.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")

    def set_versions(self, python: str, typescript: str) -> None:
        (self.repo / "sdks/python/pyproject.toml").write_text(
            f'[project]\nname = "meerkat-sdk"\nversion = "{python}"\n', encoding="utf-8"
        )
        (self.repo / "sdks/typescript/package.json").write_text(
            json.dumps({"name": "@rkat/sdk", "version": typescript}) + "\n", encoding="utf-8"
        )

    def replace_archive(self, target: str, extension: str, members: dict[str, bytes]) -> None:
        """Swap in a different archive and keep the manifest consistent with it."""
        asset = rpc_asset(target, extension)
        data = archive_bytes(extension, members)
        (self.release / asset).write_bytes(data)
        digests = self.checksums()
        digests[asset] = sha256(data)
        self.write_checksums(digests)

    def expected_table(self) -> dict:
        return {
            "version": VERSION,
            "archives": {
                target: {
                    "asset": rpc_asset(target, extension),
                    "archive_sha256": sha256((self.release / rpc_asset(target, extension)).read_bytes()),
                    "binary_sha256": sha256(binary_for(target)),
                }
                for target, extension in TARGETS
            },
        }

    def stamp(self, tag: str = TAG, *, with_gh: bool = True) -> subprocess.CompletedProcess:
        path = f"{self.bin}{os.pathsep}{os.environ.get('PATH', '')}" if with_gh else str(self.root)
        env = {
            **os.environ,
            "PATH": path,
            "STUB_GH_LOG": str(self.gh_log),
            "STUB_GH_UNATTESTED": " ".join(self.unattested),
            "STUB_GH_OUTCOMES": " ".join(self.outcomes),
            "STUB_GH_SUBJECT_SED": self.subject_sed,
            "STUB_GH_SUBJECT_SHA256": self.subject_sha256,
            "STUB_GH_STDOUT": self.gh_stdout,
            "RELEASE_ATTESTATION_RETRY_SECONDS": "0",
        }
        return run(
            "stamp",
            "--release-dir", str(self.release),
            "--release-tag", tag,
            "--repo", REPO,
            "--repo-root", str(self.repo),
            "--table-out", str(self.root / "table.json"),
            env=env,
        )

    def attestation_checks(self) -> list[str]:
        if not self.gh_log.exists():
            return []
        return self.gh_log.read_text(encoding="utf-8").splitlines()

    def python_table(self) -> dict:
        namespace: dict = {}
        exec(compile((self.repo / PYTHON_MODULE).read_text(encoding="utf-8"), "module", "exec"), namespace)
        return namespace["RKAT_RPC_DIGESTS"]

    def typescript_table(self) -> dict:
        text = (self.repo / TYPESCRIPT_MODULE).read_text(encoding="utf-8")
        assert text.count(TS_ASSIGNMENT) == 1 and text.endswith(";\n"), text
        return json.loads(text.split(TS_ASSIGNMENT, 1)[1][: -len(";\n")])

    def modules_unchanged(self) -> bool:
        return all(
            (self.repo / module).read_bytes() == (REPO_ROOT / module).read_bytes()
            for module in (PYTHON_MODULE, TYPESCRIPT_MODULE)
        )


def run(*args: str, env: dict | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(STAMP), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


class StampTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.fixture = Fixture(Path(self.tmp.name))

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def assert_refused(self, result: subprocess.CompletedProcess, reason: str) -> None:
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(reason, result.stderr)
        self.assertTrue(self.fixture.modules_unchanged(), "a refused stamp writes nothing")
        self.assertFalse((self.fixture.root / "table.json").exists())

    def test_stamps_both_sdks_from_a_complete_release(self) -> None:
        result = self.fixture.stamp()

        self.assertEqual(result.returncode, 0, result.stderr)
        expected = self.fixture.expected_table()
        self.assertEqual(self.fixture.python_table(), expected)
        self.assertEqual(self.fixture.typescript_table(), expected)
        table = json.loads((self.fixture.root / "table.json").read_text(encoding="utf-8"))
        self.assertEqual(table, expected)
        # The binary digest is the binary's inside the verified archive, not
        # the archive's.
        linux = expected["archives"]["x86_64-unknown-linux-gnu"]
        self.assertEqual(linux["binary_sha256"], sha256(binary_for("x86_64-unknown-linux-gnu")))
        self.assertNotEqual(linux["binary_sha256"], linux["archive_sha256"])

    def test_refuses_a_manifest_that_lists_fewer_archives(self) -> None:
        self.fixture.write_index(
            [name for name in all_archive_names() if not name.startswith("rkat-mcp-")]
        )
        self.assert_refused(self.fixture.stamp(), "is not the complete v9.9.9 manifest")

    def test_refuses_checksums_missing_an_archive(self) -> None:
        digests = self.fixture.checksums()
        del digests[f"rkat-rest-{VERSION}-aarch64-apple-darwin.tar.gz"]
        self.fixture.write_checksums(digests)
        self.assert_refused(self.fixture.stamp(), "checksums.sha256 entries mismatch")

    def test_refuses_a_release_without_its_manifest(self) -> None:
        (self.fixture.release / "index.json").unlink()
        self.assert_refused(self.fixture.stamp(), "cannot read index.json")

    def test_refuses_another_tags_manifest(self) -> None:
        self.assert_refused(self.fixture.stamp("v9.9.8"), "is not the complete v9.9.8 manifest")

    def test_refuses_an_archive_that_does_not_rehash(self) -> None:
        asset = rpc_asset("aarch64-apple-darwin", "tar.gz")
        (self.fixture.release / asset).write_bytes(
            archive_bytes("tar.gz", {"rkat-rpc": b"tampered\n"})
        )
        self.assert_refused(self.fixture.stamp(), f"{asset} does not match checksums.sha256")

    def test_refuses_a_missing_archive(self) -> None:
        asset = rpc_asset("x86_64-pc-windows-msvc", "zip")
        (self.fixture.release / asset).unlink()
        self.assert_refused(self.fixture.stamp(), f"{asset} is missing")

    def test_refuses_an_archive_without_one_root_binary(self) -> None:
        for members in (
            {"bin/rkat-rpc": b"nested\n"},
            {"rkat": b"another binary\n"},
            {"rkat-rpc": b"one\n", "docs/rkat-rpc": b"two\n"},
        ):
            with self.subTest(members=sorted(members)):
                self.fixture.replace_archive("x86_64-unknown-linux-gnu", "tar.gz", members)
                self.assert_refused(
                    self.fixture.stamp(), "must hold exactly one regular file 'rkat-rpc' at its root"
                )
        linux = "x86_64-unknown-linux-gnu"
        self.fixture.replace_archive(linux, "tar.gz", {"rkat-rpc": binary_for(linux)})
        self.fixture.replace_archive("x86_64-pc-windows-msvc", "zip", {"rkat-rpc": b"no .exe\n"})
        self.assert_refused(
            self.fixture.stamp(), "must hold exactly one regular file 'rkat-rpc.exe' at its root"
        )

    def test_reads_an_archive_as_the_sdks_do(self) -> None:
        # The archives the two SDK suites run their installers over, with the
        # verdict each must reach: the stamp reaches the same one, so a
        # release cannot pin an archive an SDK would refuse to install from.
        stamp = load_stamp()
        manifest = json.loads((ARCHIVE_FIXTURES / "manifest.json").read_text(encoding="utf-8"))
        rows = manifest["archives"]
        self.assertEqual(
            {(row["kind"], row["verdict"]) for row in rows},
            {(kind, verdict) for kind in ("tar.gz", "zip") for verdict in ("accepted", "refused")},
        )
        targets = {"tar.gz": "x86_64-unknown-linux-gnu", "zip": "x86_64-pc-windows-msvc"}
        for row in rows:
            with self.subTest(archive=row["file"]):
                data = (ARCHIVE_FIXTURES / row["file"]).read_bytes()
                self.assertEqual(sha256(data), row["sha256"], "the fixture the manifest names")
                target = targets[row["kind"]]
                self.assertEqual(binary_name(target), row["binary_name"])
                asset = self.fixture.root / rpc_asset(target, row["kind"])
                asset.write_bytes(data)
                # The cap is the build jobs' check's; the stamp reads through it.
                stamp.archive_shape.BINARY_MAX_BYTES = row["member_cap"]
                if row["verdict"] == "accepted":
                    self.assertEqual(
                        stamp.archived_binary_sha256(asset, target), row["binary_sha256"]
                    )
                    continue
                with self.assertRaises(stamp.StampError) as refused:
                    stamp.archived_binary_sha256(asset, target)
                self.assertIn(
                    f"must hold exactly one regular file {row['binary_name']!r} at its root",
                    str(refused.exception),
                )

    def test_the_stamp_reads_an_archive_through_the_build_jobs_check(self) -> None:
        # One implementation: the function the build jobs run on each archive
        # they pack is the one the stamp asks before it pins an archive.
        stamp = load_stamp()
        self.assertEqual(Path(stamp.archive_shape.__file__), SHAPE_CHECK)
        asked: list[tuple[str, str, str]] = []

        def recorded(archive: Path, binary: str, kind: str) -> str:
            asked.append((archive.name, binary, kind))
            return "f" * 64

        stamp.archive_shape.archived_binary_sha256 = recorded
        windows = "x86_64-pc-windows-msvc"
        asset = self.fixture.root / rpc_asset(windows, "zip")
        self.assertEqual(stamp.archived_binary_sha256(asset, windows), "f" * 64)
        self.assertEqual(asked, [(asset.name, "rkat-rpc.exe", "zip")])

    def test_the_sdk_reader_the_stamp_loads_needs_only_the_standard_library(self) -> None:
        # The stamp runs where the SDK package is not installed and loads the
        # reader by path, so the reader may import nothing of the package.
        source = (REPO_ROOT / "sdks/python/meerkat/_release_archive.py").read_text(encoding="utf-8")
        imported = re.findall(r"^(?:from|import) +([\w.]+)", source, flags=re.MULTILINE)
        self.assertEqual(
            sorted(set(imported)), ["__future__", "hashlib", "pathlib", "struct", "typing", "zlib"]
        )

    def test_verifies_every_archive_attestation_against_the_release_workflow(self) -> None:
        self.assertEqual(self.fixture.stamp().returncode, 0)
        self.assertEqual(
            sorted(self.fixture.attestation_checks()),
            sorted(
                f"attestation verify {self.fixture.release / rpc_asset(target, extension)} "
                f"--repo {REPO} --cert-identity-regex {IDENTITY} --deny-self-hosted-runners "
                "--format json"
                for target, extension in TARGETS
            ),
        )

    def test_the_signer_identity_admits_the_release_workflow_on_main_or_the_tag_only(
        self,
    ) -> None:
        identity = re.compile(IDENTITY)
        workflow = "https://github.com/example/meerkat/.github/workflows/release.yml"
        for admitted in (f"{workflow}@refs/heads/main", f"{workflow}@refs/tags/{TAG}"):
            self.assertIsNotNone(identity.fullmatch(admitted), admitted)
        for refused in (
            f"{workflow}@refs/heads/feature",
            f"{workflow}@refs/tags/v9.9.90",
            f"{workflow}@refs/tags/v9.9.9-evil",
            f"{workflow}@refs/tags/v9x9x9",
            f"{workflow}@refs/heads/main/x",
            "https://github.com/example/meerkat/.github/workflows/ci.yml@refs/heads/main",
            "https://github.com/example/meerkat-fork/.github/workflows/release.yml@refs/heads/main",
        ):
            self.assertIsNone(identity.fullmatch(refused), refused)

    def test_refuses_an_archive_without_a_build_attestation(self) -> None:
        asset = rpc_asset("aarch64-apple-darwin", "tar.gz")
        self.fixture.unattested = [asset]
        self.assert_refused(
            self.fixture.stamp(),
            f"{asset} has no build attestation that passes from {REPO}'s release workflow "
            f"(main or {TAG}, GitHub-hosted runner, subject {asset}) after 3 attempts: "
            "attempt 1: Error: HTTP 404: Not Found; attempt 2: Error: HTTP 404: Not Found; "
            "attempt 3: Error: HTTP 404: Not Found",
        )
        checks = [line for line in self.fixture.attestation_checks() if asset in line]
        self.assertEqual(len(checks), 3, "a real refusal fails every attempt")

    def assert_refused_for_subject(self, result: subprocess.CompletedProcess) -> None:
        """Refused because no attested subject names the archive (its exact
        asset name, version included) with the archive's own sha256."""
        self.assert_refused(result, "no verified attestation subject names rkat-rpc-")
        named = re.search(
            r"no verified attestation subject names (\S+) with sha256 ([0-9a-f]{64})",
            result.stderr,
        )
        self.assertIsNotNone(named, result.stderr)
        asset, digest = named.groups()
        self.assertTrue(asset.startswith(f"rkat-rpc-{VERSION}-"), asset)
        self.assertEqual(digest, sha256((self.fixture.release / asset).read_bytes()))

    def test_refuses_an_attestation_whose_subject_names_another_version(self) -> None:
        self.fixture.subject_sed = f"s/{VERSION}/9.9.8/"
        self.assert_refused_for_subject(self.fixture.stamp())

    def test_refuses_an_attestation_whose_subject_digest_differs(self) -> None:
        self.fixture.subject_sha256 = "0" * 64
        self.assert_refused_for_subject(self.fixture.stamp())

    def test_runner_preflight_accepts_only_github_hosted_ubuntu(self) -> None:
        def preflight(value: str | None) -> subprocess.CompletedProcess:
            env = {key: item for key, item in os.environ.items() if key != "MEERKAT_CI_RUNNER"}
            if value is not None:
                env["MEERKAT_CI_RUNNER"] = value
            return run("require-hosted-runner", env=env)

        for value in (None, "", '"ubuntu-24.04"', '"ubuntu-latest"', '"ubuntu-24.04-arm"'):
            result = preflight(value)
            self.assertEqual(result.returncode, 0, f"{value!r}: {result.stderr}")
        for value in (
            '"self-hosted"',
            '["self-hosted", "linux"]',
            '{"group": "release", "labels": ["linux"]}',
            '"linux-large"',
            '"ubuntu-24.04-evil"',
            "ubuntu-24.04",
        ):
            result = preflight(value)
            self.assertEqual(result.returncode, 1, f"{value!r}: {result.stdout}")
            self.assertIn(
                "names a label that is not a GitHub-hosted Ubuntu label", result.stderr
            )

    def test_refuses_gh_output_that_is_not_json(self) -> None:
        self.fixture.gh_stdout = "Loaded digest sha256:abc for file://archive"
        self.assert_refused(self.fixture.stamp(), "gh printed no JSON verification result")

    def test_refuses_gh_json_that_is_not_a_list(self) -> None:
        for stdout in ('{"verificationResult": {}}', "7", '"verified"'):
            self.fixture.gh_stdout = stdout
            self.assert_refused(self.fixture.stamp(), "gh printed no JSON verification result")

    def test_retries_a_transient_attestation_failure(self) -> None:
        self.fixture.outcomes = ["transient", "transient"]
        result = self.fixture.stamp()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        checks = self.fixture.attestation_checks()
        self.assertEqual(len(checks), len(TARGETS) + 2, checks)
        self.assertEqual(len(set(checks[:3])), 1, "the first archive is retried, then verified")

    def test_gives_up_when_every_attempt_fails_transiently(self) -> None:
        self.fixture.outcomes = ["transient", "transient", "transient"]
        self.assert_refused(
            self.fixture.stamp(), "after 3 attempts: attempt 1: Error: HTTP 502"
        )
        self.assertEqual(len(self.fixture.attestation_checks()), 3)

    def test_reports_a_policy_refusal_that_transient_errors_followed(self) -> None:
        self.fixture.outcomes = ["refused", "transient", "transient"]
        result = self.fixture.stamp()
        self.assert_refused(
            result,
            'attempt 1: Error: verifying with issuer "sigstore.dev": SAN does not match; '
            "attempt 2: Error: HTTP 502: Bad Gateway; attempt 3: Error: HTTP 502: Bad Gateway",
        )

    def test_the_sdk_download_caps_equal_the_stamp_cap(self) -> None:
        def cap(path: Path, pattern: str) -> int:
            text = (REPO_ROOT / path).read_text(encoding="utf-8")
            found = re.findall(pattern, text, flags=re.MULTILINE)
            self.assertEqual(len(found), 1, f"{path}: {found}")
            factors = [factor.strip() for factor in found[0].split("*")]
            self.assertTrue(all(factor.isdecimal() for factor in factors), found[0])
            return math.prod(int(factor) for factor in factors)

        mib_256 = 256 * 1024 * 1024
        self.assertEqual(
            cap(Path("scripts/release-stamp-sdk-binary-digests"), r"^ARCHIVE_MAX_BYTES = ([0-9 *]+)$"),
            mib_256,
        )
        self.assertEqual(
            cap(
                Path("sdks/python/meerkat/client.py"),
                r"^_RKAT_RPC_ARCHIVE_MAX_BYTES = ([0-9 *]+)$",
            ),
            mib_256,
        )
        self.assertEqual(
            cap(
                Path("sdks/typescript/src/client.ts"),
                r"^const RELEASE_ARCHIVE_MAX_BYTES = ([0-9 *]+);$",
            ),
            mib_256,
        )
        # The check that every build job and each publisher runs holds the
        # same number: an `rkat-rpc` archive over it would pass every read
        # before the upload, and no SDK could download it.
        self.assertEqual(
            cap(Path("scripts/check-release-archive-shape"), r"^SDK_DOWNLOAD_MAX_BYTES = ([0-9 *]+)$"),
            mib_256,
        )
        # And the cap on the binary inside the archive: neither a build job
        # nor the stamp may take an archive whose binary an SDK would stop
        # reading. The check the build jobs run holds it; the stamp has none
        # of its own.
        gib = 1024 * 1024 * 1024
        self.assertEqual(
            cap(Path("scripts/check-release-archive-shape"), r"^BINARY_MAX_BYTES = ([0-9 *]+)$"),
            gib,
        )
        self.assertNotIn(
            "BINARY_MAX_BYTES =",
            (REPO_ROOT / "scripts/release-stamp-sdk-binary-digests").read_text(encoding="utf-8"),
        )
        self.assertEqual(
            cap(
                Path("sdks/python/meerkat/client.py"),
                r"^_RKAT_RPC_BINARY_MAX_BYTES = ([0-9 *]+)$",
            ),
            gib,
        )
        self.assertEqual(
            cap(
                Path("sdks/typescript/src/client.ts"),
                r"^const RELEASE_BINARY_MAX_BYTES = ([0-9 *]+);$",
            ),
            gib,
        )

    def test_the_sdk_glibc_floor_equals_the_release_gate_floor(self) -> None:
        # The release refuses a Linux binary that needs a newer glibc than
        # MEERKAT_GLIBC_FLOOR, and the SDKs refuse a host below the same
        # number before they download. A floor raised in one place alone would
        # let an SDK download a binary its host cannot start.
        def floor(path: Path, pattern: str) -> tuple[int, int]:
            text = (REPO_ROOT / path).read_text(encoding="utf-8")
            found = re.findall(pattern, text, flags=re.MULTILINE)
            self.assertEqual(len(found), 1, f"{path}: {found}")
            return int(found[0][0]), int(found[0][1])

        gate = floor(
            Path("scripts/check-linux-release-binary-portability.sh"),
            r'^MEERKAT_GLIBC_FLOOR="\$\{MEERKAT_GLIBC_FLOOR:-([0-9]+)\.([0-9]+)\}"$',
        )
        self.assertEqual(
            floor(
                Path("sdks/python/meerkat/client.py"),
                r"^_RKAT_RPC_GLIBC_FLOOR = \(([0-9]+), ([0-9]+)\)$",
            ),
            gate,
        )
        self.assertEqual(
            floor(
                Path("sdks/typescript/src/client.ts"),
                r"^const RELEASE_GLIBC_FLOOR: readonly \[number, number\] = \[([0-9]+), ([0-9]+)\];$",
            ),
            gate,
        )

    def test_refuses_without_the_github_cli(self) -> None:
        self.assert_refused(self.fixture.stamp(with_gh=False), "the GitHub CLI (gh) is required")

    def test_refuses_an_archive_over_the_sdk_download_cap(self) -> None:
        asset = rpc_asset("x86_64-unknown-linux-gnu", "tar.gz")
        with (self.fixture.release / asset).open("wb") as sparse:
            sparse.truncate(256 * 1024 * 1024 + 1)
        self.assert_refused(self.fixture.stamp(), f"{asset} is larger than 256 MiB")
        self.assertEqual(self.fixture.attestation_checks(), [], "refused before any check")

    def test_refuses_sdk_packages_of_another_version(self) -> None:
        self.fixture.set_versions("9.9.8", VERSION)
        self.assert_refused(self.fixture.stamp(), "sdks/python/pyproject.toml is version '9.9.8'")
        self.fixture.set_versions(VERSION, "9.9.8")
        self.assert_refused(self.fixture.stamp(), "sdks/typescript/package.json is version '9.9.8'")


class ArchiveShapeCheckTests(unittest.TestCase):
    """`check-release-archive-shape` is what a release build job runs on each
    archive it has packed, before the archive is stamped, attested or
    uploaded. The archives are the ones both SDK suites install from
    (sdks/test-fixtures/release-archives), under release asset names."""

    VERSION = "9.9.9"
    TARGETS = {"tar.gz": "x86_64-unknown-linux-gnu", "zip": "x86_64-pc-windows-msvc"}

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        manifest = json.loads((ARCHIVE_FIXTURES / "manifest.json").read_text(encoding="utf-8"))
        # The rows whose verdict holds under the SDKs' own binary cap, which
        # the command line uses; the two over-cap archives are judged under a
        # small cap, in the SDK suites and in the stamp's row above.
        self.rows = {
            row["file"]: row for row in manifest["archives"] if row["member_cap"] == 1024 * 1024
        }

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def asset(self, fixture: str, binary: str = "rkat-rpc", directory: str = "dist") -> Path:
        """The fixture under the name a build job gives the archive it packs."""
        row = self.rows[fixture]
        target = self.TARGETS[row["kind"]]
        path = self.root / directory / f"{binary}-{self.VERSION}-{target}.{row['kind']}"
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ARCHIVE_FIXTURES / fixture, path)
        return path

    def check(self, *archives: Path | str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(SHAPE_CHECK), *(str(archive) for archive in archives)],
            capture_output=True,
            text=True,
            check=False,
            cwd=self.root,
        )

    def test_takes_an_archive_that_holds_the_one_binary(self) -> None:
        for fixture in ("tar-root-member.tar.gz", "tar-root-member-gnu.tar.gz", "zip-root-member.zip"):
            with self.subTest(archive=fixture):
                asset = self.asset(fixture, directory=fixture)
                result = self.check(asset)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"ok {asset.name}: ", result.stdout)
                self.assertIn(self.rows[fixture]["binary_sha256"], result.stdout)

    def test_fails_an_archive_with_an_extra_member(self) -> None:
        for fixture in (
            "tar-two-members.tar.gz",
            "tar-same-name-twice.tar.gz",
            "tar-apple-double.tar.gz",
            "zip-two-members.zip",
        ):
            with self.subTest(archive=fixture):
                asset = self.asset(fixture, directory=fixture)
                result = self.check(asset)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"REFUSED {asset.name} must hold exactly one regular file", result.stderr)
                self.assertIn("not ones the SDKs install from", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_fails_an_archive_with_an_extension_header(self) -> None:
        for fixture in ("tar-pax-header.tar.gz", "tar-gnu-long-name.tar.gz"):
            with self.subTest(archive=fixture):
                asset = self.asset(fixture, directory=fixture)
                result = self.check(asset)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"REFUSED {asset.name} must hold exactly one regular file", result.stderr)
                self.assertIn("an extension header, a link or a directory comes first", result.stderr)

    def test_reaches_the_sdk_suites_verdict_on_every_shared_archive(self) -> None:
        self.assertGreater(len(self.rows), 40)
        for fixture, row in self.rows.items():
            with self.subTest(archive=fixture):
                result = self.check(self.asset(fixture, directory=fixture))
                expected = 0 if row["verdict"] == "accepted" else 1
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)

    def test_checks_every_archive_it_is_given_and_fails_when_one_is_refused(self) -> None:
        good = self.asset("tar-root-member.tar.gz", directory="linux")
        bad = self.asset("tar-two-members.tar.gz", directory="linux-with-a-readme")
        also_good = self.asset("zip-root-member.zip", directory="windows")
        result = self.check(good, bad, also_good)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertEqual(result.stderr.count("REFUSED "), 1, result.stderr)
        self.assertIn(f"REFUSED {bad.name} ", result.stderr)
        self.assertEqual(
            [line.split(":")[0] for line in result.stdout.splitlines()],
            [f"ok {good.name}", f"ok {also_good.name}"],
        )
        self.assertIn("1 of 3 archive(s)", result.stderr)

    def test_refuses_an_rpc_archive_over_the_sdk_download_cap(self) -> None:
        # The archive the SDKs download is `rkat-rpc`'s, and they stop at
        # 256 MiB. A larger one has a shape every read takes and no SDK can
        # fetch it, so it is refused for its size before it is opened. One of
        # exactly the cap is read, and so is a larger archive of a binary the
        # SDKs do not download. The files are sparse: nothing is written.
        cap = 256 * 1024 * 1024
        over = "over the 256 MiB the SDKs download at most"

        def sparse(name: str, size: int) -> Path:
            path = self.root / "dist" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("wb") as file:
                file.truncate(size)
            return path

        for name in (
            f"rkat-rpc-{self.VERSION}-x86_64-unknown-linux-gnu.tar.gz",
            f"rkat-rpc-{self.VERSION}-x86_64-pc-windows-msvc.zip",
        ):
            with self.subTest(archive=name):
                result = self.check(sparse(name, cap + 1))
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"REFUSED {name} is {cap + 1} bytes, {over}", result.stderr)
        for name, size in (
            (f"rkat-rpc-{self.VERSION}-aarch64-unknown-linux-gnu.tar.gz", cap),
            (f"rkat-{self.VERSION}-x86_64-unknown-linux-gnu.tar.gz", cap + 1),
        ):
            with self.subTest(archive=name, size=size):
                result = self.check(sparse(name, size))
                # Zero bytes are no archive: it is read, and refused for that.
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertNotIn(over, result.stderr)
                self.assertIn(f"REFUSED {name} must hold exactly one regular file", result.stderr)

    def test_reads_the_binary_the_asset_is_named_for(self) -> None:
        # The archive holds `rkat-rpc`; under another binary's asset name it
        # is not the archive that asset must be. Each published binary's
        # archive is checked the same way.
        for binary in ("rkat", "rkat-mcp", "rkat-rest"):
            with self.subTest(binary=binary):
                asset = self.asset("tar-root-member.tar.gz", binary=binary, directory=binary)
                result = self.check(asset)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(f"exactly one regular file {binary!r} at its root", result.stderr)
        windows = self.asset("tar-root-member.tar.gz", directory="windows")
        mislabelled = windows.with_name(f"rkat-rpc-{self.VERSION}-x86_64-pc-windows-msvc.zip")
        windows.rename(mislabelled)
        result = self.check(mislabelled)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("exactly one regular file 'rkat-rpc.exe' at its root", result.stderr)

    def test_checks_nothing_under_a_name_that_is_no_release_asset(self) -> None:
        source = ARCHIVE_FIXTURES / "tar-root-member.tar.gz"
        for name in (
            "rkat-rpc.tar.gz",
            "rkat-rpc-x86_64-unknown-linux-gnu.tar.gz",
            f"rkat-rpc-{self.VERSION}-x86_64-unknown-linux-gnu.zip",
            f"rkat-rpc-{self.VERSION}-x86_64-unknown-linux-musl.tar.gz",
            f"rkat-other-{self.VERSION}-x86_64-unknown-linux-gnu.tar.gz",
        ):
            with self.subTest(name=name):
                path = self.root / name
                shutil.copyfile(source, path)
                result = self.check(path)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn("is not named as a release archive", result.stderr)
                self.assertIn("nothing was checked", result.stderr)

    def test_checks_nothing_without_an_archive(self) -> None:
        result = self.check()
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("nothing was checked", result.stderr)

    def test_fails_an_archive_that_is_not_there(self) -> None:
        missing = self.root / f"rkat-rpc-{self.VERSION}-x86_64-unknown-linux-gnu.tar.gz"
        result = self.check(missing)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(f"REFUSED {missing.name} ", result.stderr)

    def test_leaves_no_bytecode_beside_the_reader_it_loads(self) -> None:
        # The check runs from a tooling checkout in a release job; loading the
        # SDK's reader must not write into that tree.
        cache = REPO_ROOT / "sdks/python/meerkat/__pycache__"
        before = sorted(path.name for path in cache.glob("_release_archive.*")) if cache.is_dir() else []
        result = self.check(self.asset("tar-root-member.tar.gz"))
        self.assertEqual(result.returncode, 0, result.stderr)
        after = sorted(path.name for path in cache.glob("_release_archive.*")) if cache.is_dir() else []
        self.assertEqual(after, before)

    def test_runs_from_a_checkout_that_holds_only_the_check_and_the_reader(self) -> None:
        # A release job checks out a few files of the workflow's commit and
        # runs the check from there: the script and the SDK reader it loads
        # are all it needs.
        tooling = self.root / ".release-tooling"
        for path in ("scripts/check-release-archive-shape", "sdks/python/meerkat/_release_archive.py"):
            (tooling / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / path, tooling / path)
        asset = self.asset("tar-root-member.tar.gz")
        command = [sys.executable, ".release-tooling/scripts/check-release-archive-shape", f"dist/{asset.name}"]
        result = subprocess.run(command, capture_output=True, text=True, check=False, cwd=self.root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(self.rows["tar-root-member.tar.gz"]["binary_sha256"], result.stdout)
        # Without the reader the check fails the archive and says why.
        (tooling / "sdks/python/meerkat/_release_archive.py").unlink()
        result = subprocess.run(command, capture_output=True, text=True, check=False, cwd=self.root)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("cannot load the SDKs' archive reader sdks/python/meerkat/_release_archive.py", result.stderr)


PACK = SCRIPTS / "release-pack-archive"
RELEASE_WORKFLOW = REPO_ROOT / ".github/workflows/release.yml"
WORKFLOW_JOB = re.compile(r"^  ([A-Za-z0-9_-]+):[ \t]*$", re.MULTILINE)
# A checkout step's `path: .release-tooling` and, in the same `with:` block,
# its `sparse-checkout: |` list.
SPARSE_TOOLING_CHECKOUT = re.compile(
    r"^          path: \.release-tooling\n(?:          \S[^\n]*\n)*?          sparse-checkout: \|\n((?:            \S[^\n]*\n)+)",
    re.MULTILINE,
)
TOOLING_SHAPE_CHECK = ".release-tooling/scripts/check-release-archive-shape"
TOOLING_PACK = ".release-tooling/scripts/release-pack-archive"


def packing_jobs() -> dict[str, tuple[list[str] | None, bool]]:
    """release.yml's jobs that run the archive check from their checkout of
    the workflow's own commit: what that checkout lists (None when it is
    whole), and whether the job packs through the packing script."""
    jobs = RELEASE_WORKFLOW.read_text(encoding="utf-8").split("\njobs:\n", 1)[1]
    parts = WORKFLOW_JOB.split(jobs)
    found: dict[str, tuple[list[str] | None, bool]] = {}
    for name, block in zip(parts[1::2], parts[2::2]):
        if TOOLING_SHAPE_CHECK not in block:
            continue
        sparse = SPARSE_TOOLING_CHECKOUT.search(block)
        found[name] = (sparse.group(1).split() if sparse else None, TOOLING_PACK in block)
    return found


class ReleasePackArchiveTests(unittest.TestCase):
    """`release-pack-archive` is how a release build job that can run on a
    macOS runner packs a binary: one plain ustar member and nothing else,
    which `check-release-archive-shape` then reads back. What the macOS tar
    does with it is shown where a macOS runner packs (the build job's own
    check, and the macOS row of the SDK installer workflow)."""

    NAME = f"rkat-rpc-{VERSION}-x86_64-apple-darwin.tar.gz"
    BINARY = b"\x7fELF release-pack-archive row\n" * 4096

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.stage = self.root / "target" / "release"
        self.stage.mkdir(parents=True)
        (self.stage / "rkat-rpc").write_bytes(self.BINARY)
        (self.stage / "rkat-rpc").chmod(0o755)
        # What else a build leaves beside the binary must not be packed.
        (self.stage / "rkat-rpc.d").write_text("dependency list\n", encoding="utf-8")
        (self.stage / "._rkat-rpc").write_bytes(b"\x00\x05\x16\x07")
        (self.root / "dist").mkdir()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def pack(self, *arguments: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [str(PACK), *arguments], capture_output=True, text=True, check=False, cwd=self.root
        )

    def test_packs_the_one_binary_as_a_plain_ustar_member_the_check_takes(self) -> None:
        result = self.pack(f"dist/{self.NAME}", "target/release", "rkat-rpc")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        archive = self.root / "dist" / self.NAME
        with tarfile.open(archive, mode="r:gz") as packed:
            members = packed.getmembers()
            self.assertEqual([member.name for member in members], ["rkat-rpc"])
            self.assertTrue(members[0].isreg())
            self.assertEqual(members[0].mode & 0o111, 0o111)
            self.assertEqual(packed.extractfile(members[0]).read(), self.BINARY)
        header = gzip.decompress(archive.read_bytes())[:512]
        # POSIX ustar: magic "ustar\0", version "00", a regular-file typeflag,
        # so no pax ("x", "g") and no GNU long-name ("L", "K") header precedes.
        self.assertEqual(header[257:265], b"ustar\x0000")
        self.assertEqual(header[156:157], b"0")
        self.assertEqual(header[:100].rstrip(b"\x00"), b"rkat-rpc")
        checked = subprocess.run(
            [sys.executable, str(SHAPE_CHECK), f"dist/{self.NAME}"],
            capture_output=True,
            text=True,
            check=False,
            cwd=self.root,
        )
        self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)
        self.assertIn(f"ok {self.NAME}: the one rkat-rpc, sha256 {sha256(self.BINARY)}", checked.stdout)

    def test_refuses_a_member_name_that_is_not_a_plain_file_name(self) -> None:
        for name in ("release/rkat-rpc", "../release/rkat-rpc", "._rkat-rpc", ".", ""):
            with self.subTest(name=name):
                result = self.pack(f"dist/{self.NAME}", "target", name)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn("the member name must be a plain file name", result.stderr)
                self.assertEqual(list((self.root / "dist").iterdir()), [])

    def test_refuses_what_is_not_a_regular_file(self) -> None:
        (self.stage / "linked").symlink_to("rkat-rpc")
        (self.stage / "directory").mkdir()
        for name in ("linked", "directory", "absent"):
            with self.subTest(name=name):
                result = self.pack(f"dist/{self.NAME}", "target/release", name)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn(f"target/release/{name} is not a regular file", result.stderr)
                self.assertEqual(list((self.root / "dist").iterdir()), [])

    def test_refuses_an_archive_name_that_is_not_a_tar_gz_and_a_wrong_argument_count(self) -> None:
        result = self.pack("dist/rkat-rpc.zip", "target/release", "rkat-rpc")
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("is not a .tar.gz", result.stderr)
        result = self.pack(f"dist/{self.NAME}", "target/release")
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("usage: release-pack-archive ARCHIVE DIRECTORY NAME", result.stderr)
        self.assertEqual(list((self.root / "dist").iterdir()), [])


class ReleaseToolingCheckoutTests(unittest.TestCase):
    """A release build job runs the archive check, and on a runner that can
    be macOS the packing script, from its checkout of the workflow's own
    commit, which is sparse in the jobs that pack in a step of their own.
    What such a checkout lists must be enough to run what the job runs: the
    rows run the job's commands in a directory that holds exactly the listed
    files. (A job whose list leaves one out fails only at the release, after
    the build.)"""

    BINARY = b"release tooling checkout row\n" * 1024

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.jobs = packing_jobs()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def job(self, name: str, listed: list[str]) -> Path:
        """A job's working directory: `.release-tooling` holding exactly the
        files its sparse checkout lists, and an empty `dist`."""
        work = self.root / name
        for path in listed:
            (work / ".release-tooling" / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / path, work / ".release-tooling" / path)
        (work / "dist").mkdir(parents=True)
        return work

    def test_the_jobs_that_pack_in_a_step_of_their_own_are_the_four_known_ones(self) -> None:
        # The Windows job packs through a local action, from a whole checkout.
        # Another job that runs the check gets its row by being found here.
        self.assertEqual(
            sorted(self.jobs),
            [
                "build_binaries",
                "build_binaries_buildbuddy",
                "build_binaries_buildbuddy_macos_x86",
                "build_binaries_macos_x86_cross",
            ],
        )
        self.assertEqual(
            sorted(name for name, (_listed, packs) in self.jobs.items() if packs),
            ["build_binaries", "build_binaries_macos_x86_cross"],
        )

    def test_each_jobs_tooling_checkout_holds_what_the_check_runs_with(self) -> None:
        for name, (listed, _packs) in self.jobs.items():
            if listed is None:
                continue
            with self.subTest(job=name):
                work = self.job(name, listed)
                asset = f"rkat-rpc-{VERSION}-aarch64-unknown-linux-gnu.tar.gz"
                shutil.copyfile(ARCHIVE_FIXTURES / "tar-root-member-gnu.tar.gz", work / "dist" / asset)
                result = subprocess.run(
                    [sys.executable, TOOLING_SHAPE_CHECK, f"dist/{asset}"],
                    capture_output=True,
                    text=True,
                    check=False,
                    cwd=work,
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(f"ok {asset}: the one rkat-rpc, sha256 ", result.stdout)

    def test_each_job_that_packs_through_the_script_checks_it_out(self) -> None:
        for name, (listed, packs) in self.jobs.items():
            if listed is None or not packs:
                continue
            with self.subTest(job=name):
                work = self.job(name, listed)
                (work / "target").mkdir()
                (work / "target" / "rkat-rpc").write_bytes(self.BINARY)
                asset = f"rkat-rpc-{VERSION}-aarch64-apple-darwin.tar.gz"
                try:
                    packed = subprocess.run(
                        [TOOLING_PACK, f"dist/{asset}", "target", "rkat-rpc"],
                        capture_output=True,
                        text=True,
                        check=False,
                        cwd=work,
                    )
                except OSError as error:
                    self.fail(f"the job cannot run {TOOLING_PACK} from what it checks out: {error}")
                self.assertEqual(packed.returncode, 0, packed.stdout + packed.stderr)
                result = subprocess.run(
                    [sys.executable, TOOLING_SHAPE_CHECK, f"dist/{asset}"],
                    capture_output=True,
                    text=True,
                    check=False,
                    cwd=work,
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(f"sha256 {sha256(self.BINARY)}", result.stdout)


WORKFLOW_STEP = re.compile(r"^      - ", re.MULTILINE)
RELEASE_UPLOAD = "uses: softprops/action-gh-release@"
UPLOADED_ARCHIVES = re.compile(r"^\s+(?:files:\s+)?(\S+\.(?:tar\.gz|zip))\s*$", re.MULTILINE)
STEP_RUN_LINE = re.compile(r"^        run: (?![|>])(.+)$", re.MULTILINE)
STEP_RUN_BLOCK = re.compile(r"^        run: \|[+-]?\n((?:(?:          [^\n]*)?\n)+)", re.MULTILINE)


def archive_uploads() -> dict[str, list[tuple[str, str, list[str]]]]:
    """release.yml's uploads of archives to the release, by job: the name of
    the uploading step, the shell script of the step right before it (empty
    when that step runs none) and the patterns the upload names."""
    jobs = RELEASE_WORKFLOW.read_text(encoding="utf-8").split("\njobs:\n", 1)[1]
    parts = WORKFLOW_JOB.split(jobs)
    found: dict[str, list[tuple[str, str, list[str]]]] = {}
    for name, block in zip(parts[1::2], parts[2::2]):
        steps = WORKFLOW_STEP.split(block.split("\n    steps:\n", 1)[-1])[1:]
        for index, step in enumerate(steps):
            patterns = UPLOADED_ARCHIVES.findall(step) if RELEASE_UPLOAD in step else []
            if not patterns:
                continue
            before = steps[index - 1] if index else ""
            line, block_run = STEP_RUN_LINE.search(before), STEP_RUN_BLOCK.search(before)
            script = line.group(1) if line else (block_run.group(1) if block_run else "")
            found.setdefault(name, []).append((step.splitlines()[0].removeprefix("name: "), script, patterns))
    return found


# What each publisher uploads: the critical one the twelve archives of the
# Linux and macOS arm64 targets, the trailing one the complete set.
CRITICAL_TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin")
PUBLISHED_SETS = {
    "publish_critical_release_assets": sorted(
        f"{prefix}-{VERSION}-{target}.tar.gz" for prefix in PREFIXES for target in CRITICAL_TARGETS
    ),
    "publish_github_release": all_archive_names(),
}


class PublisherArchiveReadTests(unittest.TestCase):
    """A publisher uploads archives this run may not have built: a
    prebuild's, or an earlier run's in an asset recovery, which passed no
    build job of this run. So the step right before each upload of archives
    reads them with the archive check. The rows take that step's script from
    release.yml as it stands and run it, as the runner's default shell does,
    in a directory that holds the check, the SDK reader and archives under
    release asset names where the upload's patterns look for them."""

    SETS = PUBLISHED_SETS

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.uploads = archive_uploads()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def publisher(self, job: str, label: str) -> tuple[Path, str, dict[str, Path]]:
        """A publisher's working directory before its upload: its checkout
        (the check and the reader) and its set of archives, each a well-formed
        one, in the directory of the upload pattern that matches its name.
        Answers the directory, the script of the step before the upload and
        where each archive is."""
        uploads = self.uploads.get(job, [])
        self.assertEqual(len(uploads), 1, f"{job} uploads archives in {len(uploads)} steps")
        step, script, patterns = uploads[0]
        self.assertIn(
            "scripts/check-release-archive-shape",
            script,
            f"the step before `{step}` of {job} does not read the archives it uploads",
        )
        work = self.root / f"{job}-{label}"
        for path in ("scripts/check-release-archive-shape", "sdks/python/meerkat/_release_archive.py"):
            (work / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / path, work / path)
        placed: dict[str, Path] = {}
        for name in self.SETS[job]:
            extension = "zip" if name.endswith(".zip") else "tar.gz"
            directories = [pattern.rsplit("/", 1)[0] for pattern in patterns if pattern.endswith(f"/*.{extension}")]
            self.assertEqual(len(directories), 1, f"{job} uploads {name} by {len(directories)} of {patterns}")
            binary = name.split(f"-{VERSION}-")[0] + (".exe" if extension == "zip" else "")
            placed[name] = work / directories[0] / name
            placed[name].parent.mkdir(parents=True, exist_ok=True)
            placed[name].write_bytes(archive_bytes(extension, {binary: f"{name} holds {binary}\n".encode()}))
        return work, script, placed

    def read(self, work: Path, script: str) -> subprocess.CompletedProcess:
        # A `run:` step without a `shell:` runs under `bash -e`.
        return subprocess.run(
            ["bash", "-e", "-c", script], capture_output=True, text=True, check=False, cwd=work
        )

    def test_the_publishers_are_the_two_jobs_that_upload_archives(self) -> None:
        self.assertEqual(sorted(self.uploads), sorted(self.SETS))

    def test_each_publisher_reads_every_archive_it_uploads(self) -> None:
        for job, names in self.SETS.items():
            with self.subTest(job=job):
                work, script, _placed = self.publisher(job, "whole")
                result = self.read(work, script)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(
                    sorted(line.split(":")[0] for line in result.stdout.splitlines()),
                    sorted(f"ok {name}" for name in names),
                )

    def test_each_publisher_stops_at_an_archive_the_sdks_refuse(self) -> None:
        # What the macOS tar packs beside a file that carries an extended
        # attribute, and a zip with a second entry: each under the name of an
        # archive the publisher uploads.
        refused = {
            f"rkat-rpc-{VERSION}-aarch64-apple-darwin.tar.gz": "tar-apple-double.tar.gz",
            f"rkat-rpc-{VERSION}-x86_64-pc-windows-msvc.zip": "zip-two-members.zip",
        }
        ran = 0
        for job, names in self.SETS.items():
            for name, fixture in refused.items():
                if name not in names:
                    continue
                with self.subTest(job=job, archive=name):
                    work, script, placed = self.publisher(job, fixture)
                    shutil.copyfile(ARCHIVE_FIXTURES / fixture, placed[name])
                    result = self.read(work, script)
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    self.assertIn(f"REFUSED {name} must hold exactly one regular file", result.stderr)
                    self.assertEqual(result.stderr.count("REFUSED "), 1, result.stderr)
                    self.assertEqual(len(result.stdout.splitlines()), len(names) - 1, result.stdout)
                    ran += 1
        self.assertEqual(ran, 3)

    def test_each_publisher_stops_when_an_upload_pattern_matches_nothing(self) -> None:
        # An empty set is not a set that was read.
        for job in self.SETS:
            with self.subTest(job=job):
                work, script, placed = self.publisher(job, "empty")
                for path in placed.values():
                    path.unlink()
                result = self.read(work, script)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn("nothing was checked", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_each_publisher_stops_without_the_reader_in_its_checkout(self) -> None:
        for job in self.SETS:
            with self.subTest(job=job):
                work, script, _placed = self.publisher(job, "no-reader")
                (work / "sdks/python/meerkat/_release_archive.py").unlink()
                result = self.read(work, script)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("cannot load the SDKs' archive reader", result.stderr)


INSTALLER_ROWS_WORKFLOW = REPO_ROOT / ".github/workflows/sdk-installer-rows.yml"
# What the installer rows of the two SDKs read, and so what a pull request
# must touch for the workflow to run them on Windows and macOS: the files of
# each SDK that install the binary (the client, the archive reader, the pinned
# digests, the errors an install raises), its package manifest, the two test
# files with the helper they import, the shared archives, the release's
# packing script and archive check, and the workflow itself. Nothing wider:
# the generated types and the package's index change at every release.
INSTALLER_ROW_INPUTS = (
    ".github/workflows/sdk-installer-rows.yml",
    "sdks/python/meerkat/client.py",
    "sdks/python/meerkat/_release_archive.py",
    "sdks/python/meerkat/_rkat_rpc_digests.py",
    "sdks/python/meerkat/errors.py",
    "sdks/python/pyproject.toml",
    "sdks/python/tests/test_binary_integrity.py",
    "sdks/python/tests/test_release_archive.py",
    "sdks/typescript/src/client.ts",
    "sdks/typescript/src/release-archive.ts",
    "sdks/typescript/src/rkat-rpc-digests.ts",
    "sdks/typescript/src/binary-errors.ts",
    "sdks/typescript/package.json",
    "sdks/typescript/tsconfig.json",
    "sdks/typescript/tests/binary_integrity.test.js",
    "sdks/typescript/tests/release_archive.test.js",
    "sdks/typescript/tests/support/release_archive.mjs",
    "sdks/test-fixtures/release-archives/**",
    "scripts/release-pack-archive",
    "scripts/check-release-archive-shape",
)


class InstallerRowsWorkflowTests(unittest.TestCase):
    """`sdk-installer-rows.yml` runs the two SDKs' installer rows on Windows
    and macOS for a pull request that touches a file those rows read. Its
    `paths` filter is that list. A file the rows read and the filter does not
    name changes them unseen on the two systems; a wider filter starts hosted
    Windows and macOS jobs for changes that cannot move a row."""

    def setUp(self) -> None:
        self.text = INSTALLER_ROWS_WORKFLOW.read_text(encoding="utf-8")
        block = re.search(r"^    paths:\n((?:      - [^\n]+\n)+)", self.text, re.MULTILINE)
        self.assertIsNotNone(block, "the workflow's pull_request trigger has no paths filter")
        self.paths = [line.split("- ", 1)[1].strip().strip("'\"") for line in block.group(1).splitlines()]

    def test_the_filter_names_what_the_rows_read_and_nothing_wider(self) -> None:
        self.assertEqual(sorted(self.paths), sorted(INSTALLER_ROW_INPUTS))
        for path in self.paths:
            if "*" not in path:
                self.assertTrue((REPO_ROOT / path).is_file(), f"the filter names {path}, which is no file")

    def test_the_filter_names_every_test_file_a_step_runs_and_every_helper_it_imports(self) -> None:
        # The test files as the workflow's steps name them, and what each
        # imports by a relative path: a helper beside the tests is read by the
        # rows as much as the test file is.
        ran = {
            ("sdks/python" if name.endswith(".py") else "sdks/typescript") + "/" + name
            for name in re.findall(r"(?<= )tests/[A-Za-z0-9_]+(?:\.test\.js|\.py)\b", self.text)
        }
        self.assertEqual(len(ran), 4, sorted(ran))
        read = set(ran)
        for path in sorted(ran):
            source = (REPO_ROOT / path).read_text(encoding="utf-8")
            directory = path.rsplit("/", 1)[0]
            if path.endswith(".py"):
                read.update(f"{directory}/{module}.py" for module in re.findall(r"^from \.(\w+) import ", source, re.MULTILINE))
            else:
                read.update(
                    os.path.normpath(f"{directory}/{relative}")
                    for relative in re.findall(r"""from ["'](\./[^"']+)["']""", source)
                )
        self.assertGreater(len(read), len(ran), "the installer test files import no helper")
        self.assertEqual(sorted(read - set(self.paths)), [], "read by the rows and not named in the filter")


class VerifyTests(unittest.TestCase):
    """`verify` is the publish steps' gate on each built package."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        fixture = Fixture(self.root)
        result = fixture.stamp()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.expected_path = self.root / "table.json"
        self.table = json.loads(self.expected_path.read_text(encoding="utf-8"))

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def verify(self, contract_version: str, digests: object) -> subprocess.CompletedProcess:
        actual = self.root / "actual.json"
        actual.write_text(
            json.dumps({"contract_version": contract_version, "digests": digests}),
            encoding="utf-8",
        )
        return run(
            "verify",
            "--release-tag", TAG,
            "--expected", str(self.expected_path),
            "--actual", str(actual),
        )

    def assert_refused(self, result: subprocess.CompletedProcess, reason: str) -> None:
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(reason, result.stderr)

    def test_accepts_a_package_that_pins_the_stamped_table(self) -> None:
        result = self.verify(VERSION, self.table)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_refuses_an_unstamped_package(self) -> None:
        self.assert_refused(self.verify(VERSION, {"version": "", "archives": {}}), "is unstamped")

    def test_refuses_a_package_stamped_for_another_version(self) -> None:
        other = dict(self.table, version="9.9.8")
        self.assert_refused(self.verify(VERSION, other), "is stamped for '9.9.8', not '9.9.9'")

    def test_refuses_a_package_of_another_version(self) -> None:
        self.assert_refused(self.verify("9.9.8", self.table), "CONTRACT_VERSION '9.9.8'")

    def test_refuses_a_package_missing_a_target(self) -> None:
        archives = dict(self.table["archives"])
        del archives["x86_64-apple-darwin"]
        self.assert_refused(
            self.verify(VERSION, dict(self.table, archives=archives)), "targets mismatch"
        )

    def test_refuses_a_package_with_a_different_digest(self) -> None:
        archives = json.loads(json.dumps(self.table["archives"]))
        archives["aarch64-unknown-linux-gnu"]["binary_sha256"] = "0" * 64
        self.assert_refused(
            self.verify(VERSION, dict(self.table, archives=archives)), "differ from the ones stamped"
        )


class UnstampedTests(unittest.TestCase):
    def test_the_committed_modules_pin_nothing(self) -> None:
        result = run("check-unstamped", "--repo-root", str(REPO_ROOT))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_stamped_module_is_not_the_unstamped_rendering(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fixture = Fixture(Path(tmp))
            self.assertEqual(fixture.stamp().returncode, 0)
            result = run("check-unstamped", "--repo-root", str(fixture.repo))
        self.assertEqual(result.returncode, 1)
        self.assertIn("is not the unstamped rendering", result.stderr)



# `gh release view ... --jq ...` and `gh api ... --jq ...` for the wait
# script: the Nth call of a kind prints ${STUB_DIR}/<kind>.N, else
# <kind>.last; with neither it fails like an API error.
GH_MANIFEST_STUB = """#!/bin/sh
case "$1 $2" in
  "release view") kind=release ;;
  "api --paginate") kind=api ;;
  *) echo "stub gh: unsupported $*" >&2; exit 2 ;;
esac
calls=$(( $(cat "$STUB_DIR/$kind.calls" 2>/dev/null || echo 0) + 1 ))
echo "$calls" > "$STUB_DIR/$kind.calls"
for answer in "$STUB_DIR/$kind.$calls" "$STUB_DIR/$kind.last"; do
  [ -f "$answer" ] && { cat "$answer"; exit 0; }
done
echo "HTTP 502: Bad Gateway" >&2
exit 1
"""
ARCHIVES_ONLY = "\n".join(all_archive_names()) + "\n"
COMPLETE = ARCHIVES_ONLY + "checksums.sha256\nindex.json\n"


class AwaitManifestTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "bin").mkdir()
        (self.root / "bin" / "gh").write_text(GH_MANIFEST_STUB, encoding="utf-8")
        (self.root / "bin" / "gh").chmod(0o755)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def answer(self, name: str, text: str) -> None:
        (self.root / name).write_text(text, encoding="utf-8")

    def calls(self, kind: str) -> int:
        path = self.root / f"{kind}.calls"
        return int(path.read_text(encoding="utf-8")) if path.exists() else 0

    def wait(self, *, tag_run: bool = True, deadline: int = 9000) -> subprocess.CompletedProcess:
        env = {
            **os.environ,
            "PATH": f"{self.root / 'bin'}{os.pathsep}{os.environ.get('PATH', '')}",
            "STUB_DIR": str(self.root),
            "GITHUB_REPOSITORY": REPO,
            "GITHUB_RUN_ID": "1234",
            "GITHUB_RUN_ATTEMPT": "1",
            "WAIT_FOR_MANIFEST": "true" if tag_run else "false",
            "RELEASE_MANIFEST_DEADLINE_SECONDS": str(deadline),
            "RELEASE_MANIFEST_POLL_SECONDS": "0",
        }
        return subprocess.run(
            [str(AWAIT), TAG], capture_output=True, text=True, check=False, env=env, timeout=60
        )

    def assert_waited(self, result: subprocess.CompletedProcess, rc: int, text: str) -> None:
        self.assertEqual(result.returncode, rc, result.stdout + result.stderr)
        self.assertIn(text, result.stdout + result.stderr)

    def test_proceeds_once_the_manifest_is_published(self) -> None:
        self.answer("release.1", COMPLETE)
        self.assert_waited(self.wait(), 0, "carries its complete binary manifest")
        self.assertEqual(self.calls("api"), 0, "no job lookup when the manifest is there")

    def test_a_package_recovery_needs_the_manifest_already_published(self) -> None:
        self.answer("release.last", ARCHIVES_ONLY)
        self.assert_waited(self.wait(tag_run=False), 1, "publish its assets first")
        self.assertEqual(self.calls("release"), 1)

    def test_fails_at_once_when_the_trailing_publisher_failed(self) -> None:
        self.answer("release.last", ARCHIVES_ONLY)
        self.answer("api.last", "failure\n")
        self.assert_waited(self.wait(), 1, "Publish GitHub release assets failure")
        self.assertEqual(self.calls("release"), 1)

    def test_a_failed_api_call_counts_as_not_yet(self) -> None:
        # No release yet and no job listing: both calls fail, then the
        # manifest appears.
        self.answer("release.3", COMPLETE)
        self.assert_waited(self.wait(), 0, "carries its complete binary manifest")
        self.assertEqual(self.calls("release"), 3)
        self.assertEqual(self.calls("api"), 2)

    def test_waits_while_the_publisher_runs_or_has_just_succeeded(self) -> None:
        self.answer("release.1", ARCHIVES_ONLY)
        self.answer("api.1", "pending\n")
        self.answer("release.2", ARCHIVES_ONLY)
        self.answer("api.2", "success\n")
        self.answer("release.3", COMPLETE)
        self.assert_waited(self.wait(), 0, "carries its complete binary manifest")

    def test_gives_up_at_the_deadline(self) -> None:
        self.answer("release.last", ARCHIVES_ONLY)
        self.answer("api.last", "pending\n")
        self.assert_waited(self.wait(deadline=0), 1, f"no complete {TAG} manifest after 0 minutes")


if __name__ == "__main__":
    unittest.main()
