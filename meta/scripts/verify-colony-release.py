#!/usr/bin/env python3
"""Read-only checks of a single Connect and Forge companion download.

Inspect reads only the checkout and the local artifact. Candidate also calls
gh to verify its original provenance bundle. Release additionally checks
the owner's private receipt, exact run attempts and public tags. No mode
executes or extracts the archive, pushes a tag or writes a release.
"""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[2]
TARGETS = ("linux-x86_64", "linux-arm64", "macos-arm64", "macos-x86_64", "windows-x86_64")
BUNDLE = "provenance.jsonl"
CHECK = ROOT / "connect/scripts/release-upload-receipt-check.py"

# As in installer-release.py, give this workflow its own instance of the
# shared release verifier. It checks gh's verified certificate, invocation
# and subject for each file against this workflow at the selected SHA.
SPEC = importlib.util.spec_from_file_location("colony_candidate", Path(__file__).with_name("release-candidate.py"))
assert SPEC and SPEC.loader
rc = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rc)
rc.WORKFLOW = ".github/workflows/connect-forge-downloads.yml"
require = rc.require


def checkout_version(sha):
    rc.digest(sha, "source commit", 40)
    require(rc.git("rev-parse", "HEAD") == sha, "check out the selected commit")
    version = tomllib.loads(rc.git("show", f"{sha}:Cargo.toml"))["workspace"]["package"]["version"]
    require(version == rc.version_at(sha) == rc.declared_core_version(sha), "Core and Meta versions differ")
    return version


def inspect(folder, target, sha, version):
    require(target in TARGETS, "unsupported companion target")
    prefix = f"meerkat-connect-forge-{version}-{target}"
    archive = folder / (prefix + ".tar.gz")
    index = folder / (prefix + "-index.json")
    checksum = folder / (archive.name + ".sha256")
    bundle = folder / BUNDLE
    public = (archive, index, checksum)
    require(not folder.is_symlink() and set(folder.iterdir()) == {*public, bundle},
            "expected exactly one archive, index, checksum and original provenance bundle")
    for path, limit in ((archive, 2 << 30), (index, 65536), (checksum, 4096), (bundle, 32 << 20)):
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and 0 < info.st_size < limit,
                f"missing, linked, empty or oversized file: {path.name}")
    hashes = {p.name: rc.assets.sha256(p) for p in public}
    entry = rc.read_json(index)
    expected = {"schema": 1, "commit": sha, "version": version, "target": target,
                "archive": archive.name, "sha256": hashes[archive.name],
                "size": archive.stat().st_size, "python": "3.12"}
    require(entry == expected and type(entry["schema"]) is int and type(entry["size"]) is int,
            "index differs from selected source, platform or archive")
    lines = "".join(f"{hashes[p.name]}  {p.name}\n" for p in (archive, index))
    require(checksum.read_bytes() == lines.encode(), "expected checksums of archive then index")
    return public, hashes


def require_green(run_id, attempt, sha, ref, workflow, event):
    # The shared Meta run selector can reuse product-scoped CI on a failed
    # attempt and only covers main dispatches. Here both jobs must be green
    # and dispatch can be on a tag. The certificate binds the full ref.
    rc.integer(run_id, "run ID")
    rc.integer(attempt, "attempt")
    run = rc.api(rc.repo_endpoint(f"actions/runs/{run_id}/attempts/{attempt}"))
    require(run["id"] == run_id and run["run_attempt"] == attempt
            and run["repository"]["full_name"] == run["head_repository"]["full_name"] == rc.repository()
            and run["head_sha"] == sha and run["head_branch"] == ref.split("/", 2)[2]
            and run["path"] == workflow and run["event"] == event
            and run["status"] == "completed" and run["conclusion"] == "success",
            f"{workflow} run, attempt, source or result mismatch")


def release_checks(args, files, version):
    sha = args.sha
    core, meta, companion = f"v{version}", f"meta-v{version}", f"colony-v{version}"
    refs = {rc.MAIN, f"refs/tags/{core}", f"refs/tags/{meta}", f"refs/tags/{companion}"}
    require(args.ref in refs, "release requires main or an exact release tag")
    require(not rc.git("status", "--porcelain", "--untracked-files=no"), "use a clean release checkout")
    # The Connect checker reads pins and exceptions from this checkout,
    # checks the scanner commits and freshness, then hashes every file.
    rc.run([sys.executable, "-I", str(CHECK), "--companion", "--target", args.target,
            "--receipt", str(args.receipt), "--release-commit", sha, "--version", version,
            *(str(p) for p in files)])
    require_green(args.ci_run_id, args.ci_attempt, sha, rc.MAIN, ".github/workflows/ci.yml", "push")
    require_green(args.run_id, args.attempt, sha, args.ref, rc.WORKFLOW, "workflow_dispatch")
    for tag in (core, meta, companion):
        rc.verify_remote_tag(tag, sha)


def verify(args):
    version = checkout_version(args.sha)
    files, hashes = inspect(args.folder, args.target, args.sha, version)
    result = {"check": args.mode, "version": version, "commit": args.sha,
              "target": args.target, "sha256": hashes}
    if args.mode != "inspect":
        rc.integer(args.run_id, "run ID")
        rc.integer(args.attempt, "attempt")
        require(re.fullmatch(r"refs/(heads|tags)/.+", args.ref), "need a full branch or tag ref")
        rc.git("check-ref-format", args.ref)
        for path in files:
            rc.verify_provenance(path, args.folder / BUNDLE, args.sha, args.run_id, args.attempt, ref=args.ref)
        result.update(ref=args.ref, run_id=args.run_id, attempt=args.attempt)
    if args.mode == "release":
        release_checks(args, files, version)
        result.update(ci_run_id=args.ci_run_id, ci_attempt=args.ci_attempt, tag=f"colony-v{version}")
    if args.mode != "inspect":
        require(inspect(args.folder, args.target, args.sha, version)[1] == hashes,
                "candidate files changed during verification")
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    modes = cli.add_subparsers(dest="mode", required=True)
    for mode in ("inspect", "candidate", "release"):
        parser = modes.add_parser(mode, allow_abbrev=False)
        parser.add_argument("folder", type=Path, help="original downloaded Actions artifact directory")
        parser.add_argument("--target", choices=TARGETS, required=True)
        parser.add_argument("--sha", required=True, help="full SHA of the selected checkout")
        if mode != "inspect":
            parser.add_argument("--ref", required=True, help="full branch or tag ref of the dispatch")
            parser.add_argument("--run-id", type=int, required=True)
            parser.add_argument("--attempt", type=int, required=True)
        if mode == "release":
            parser.add_argument("--ci-run-id", type=int, required=True)
            parser.add_argument("--ci-attempt", type=int, required=True)
            parser.add_argument("--receipt", type=Path, required=True)
    args = cli.parse_args()
    args.folder = args.folder.absolute()
    if args.mode == "release":
        args.receipt = args.receipt.absolute()
    os.chdir(ROOT)
    os.environ["GH_HOST"] = "github.com"
    os.environ["GIT_NO_REPLACE_OBJECTS"] = "1"
    try:
        result = verify(args)
    except (rc.ProtocolError, OSError, KeyError, ValueError, TypeError, IndexError) as exc:
        cli.exit(1, f"Colony {args.mode} refused: {exc}\n")
    print(json.dumps(result, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
