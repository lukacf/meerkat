#!/usr/bin/env python3
"""Compare the two private release scans of one Connect and Forge candidate with its committed pins.

Save verify-colony-release.py candidate stdout as --candidate. Use that same
download folder, target, SHA, ref, run and attempt here after both scans.
Keep this output private. Exit 1 with the observed digests for owner review
when pins differ or are absent. After changing pins, build and scan again
at the new commit. This offline comparison cannot authenticate provenance,
issue a receipt or authorize upload. Run the normal release checks in full.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import sys


def load(path):
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


HERE = Path(__file__).resolve().parent
writer = load(HERE / "release-upload-receipt-write.py")
colony = load(HERE.parents[1] / "meta/scripts/verify-colony-release.py")
require = colony.require


def compare(args):
    problems = []
    check, checkout = writer.checkout_of_this_tool(problems, companion=True)
    require(not problems and checkout.commit == args.sha, "expected the selected companion checkout")
    require(args.target in check.COMPANION_TARGETS, "unsupported companion target")
    version = colony.checkout_version(args.sha)
    require(check.VERSION.fullmatch(version), "unsupported receipt version")
    files, hashes = colony.inspect(args.folder, args.target, args.sha, version)
    candidate = colony.rc.read_json(args.candidate)
    require(isinstance(candidate, dict), "expected candidate verification output")
    for field in ("run_id", "attempt"):
        colony.rc.integer(candidate.get(field), field)
    require(args.ref.startswith(("refs/heads/", "refs/tags/")), "expected full source ref")
    colony.rc.git("check-ref-format", args.ref)
    require(candidate == {"check": "candidate", "target": args.target, "commit": args.sha, "version": version,
                          "ref": args.ref, "run_id": args.run_id, "attempt": args.attempt, "sha256": hashes},
            "candidate output differs from selection or downloaded files")

    scans, privacy, credential = writer.read_scans(
        args.privacy_report, args.credential_report, checkout, dict.fromkeys(writer.BINDINGS), problems,
        pairs_hook=check.unique)
    require(not problems, "private scan reports failed receipt writer checks")
    require(privacy == credential == {p.name: (p.stat().st_size, hashes[p.name]) for p in files},
            "both reports must cover exactly the candidate public files")
    for label, fields in (("privacy", check.PRIVACY), ("credential", check.CREDENTIAL)):
        check.scan(label, scans[label], fields, args.sha, check.MAX_AGE_HOURS * 3600, problems)
    require(not problems, "scan timestamp or release commit invalid")
    fields = scans["privacy"] | scans["credential"]
    observed = {key: fields[key] for key in check.PINS}
    require(observed["detector_pinned_sha256"] != observed["detector_current_sha256"], "expected two detector builds")
    try:
        exceptions = checkout.committed(check.EXCEPTIONS_FILE)
        sections, digest = checkout.sections()
    except check.Refused as exc:
        raise colony.rc.ProtocolError("invalid committed companion policy or coverage exceptions") from exc
    require(hashlib.sha256(exceptions).hexdigest() == scans["privacy"]["coverage_exceptions_sha256"],
            "coverage exceptions differ from the selected checkout")
    section = sections.get(args.target, {})
    if section:
        names = check.Names({target: row["names"] for target, row in sections.items()})
        require(all(names.homes(p.name, args.target, version) == {args.target} for p in files),
                "candidate names differ from committed companion rules")
    unmatched = [key for key in check.PINS if section.get(key) != observed[key]]
    require(colony.inspect(args.folder, args.target, args.sha, version)[1] == hashes,
            "candidate files changed during input comparison")
    return {"purpose": "private owner review only", "candidate": candidate, "pins_file_sha256": digest,
            "observed": observed, "missing_or_different": unmatched}


def main():
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("folder", type=Path)
    cli.add_argument("--target", choices=colony.TARGETS, required=True)
    cli.add_argument("--sha", required=True)
    cli.add_argument("--ref", required=True)
    cli.add_argument("--run-id", type=int, required=True)
    cli.add_argument("--attempt", type=int, required=True)
    cli.add_argument("--candidate", type=Path, required=True)
    cli.add_argument("--privacy-report", type=Path, required=True)
    cli.add_argument("--credential-report", type=Path, required=True)
    args = cli.parse_args()
    for field in ("folder", "candidate", "privacy_report", "credential_report"):
        setattr(args, field, getattr(args, field).absolute())
    os.chdir(colony.ROOT)
    os.environ["GIT_NO_REPLACE_OBJECTS"] = "1"
    try:
        result = compare(args)
    except (colony.rc.ProtocolError, OSError, KeyError, ValueError, TypeError, IndexError) as exc:
        cli.exit(1, f"Companion input comparison refused: {exc}\n")
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(bool(result["missing_or_different"]))


if __name__ == "__main__":
    sys.exit(main())
