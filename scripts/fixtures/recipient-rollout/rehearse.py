#!/usr/bin/env python3
"""Exercise two real readers with a disposable pair of SQLite stores."""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib


def digest(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def inventory(directory: Path) -> dict[str, str]:
    result = {}
    for path in directory.rglob("*"):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError(f"Unexpected fixture entry {path.name}")
        if path.is_file():
            result[str(path.relative_to(directory))] = digest(path)
    if not {"jobs.sqlite3", "runtime.sqlite3", "identity.json"} <= result.keys():
        raise ValueError("Missing database or job identity")
    return result


def clone(source: Path, target: Path, expected: dict[str, str]) -> None:
    # Each reader process has exited. Copy both databases and any sidecars
    # together, without opening the snapshot or relying on WAL checkpoints.
    if inventory(source) != expected:
        raise ValueError("Snapshot changed")
    shutil.copytree(source, target)
    if inventory(target) != expected:
        raise ValueError("Restore differs from the snapshot")


def run(binary: Path, version: str, state: Path, phase: str) -> None:
    result = subprocess.run(
        [binary, phase], cwd=state, check=True, timeout=120,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True,
    )
    expected = f"recipient-rollout {version} {phase} ok"
    if result.stdout.splitlines() != [expected]:
        raise ValueError(f"Expected {expected!r}, got {result.stdout!r}")
    print(state.name, expected, flush=True)


def rehearse(prior: Path, candidate: Path, version: str) -> None:
    prior = prior.resolve(strict=True)
    candidate = candidate.resolve(strict=True)
    if prior.samefile(candidate) or digest(prior) == digest(candidate):
        raise ValueError("Provide distinct prior and candidate reader builds")
    print("prior sha256", digest(prior))
    print("candidate sha256", digest(candidate))
    with tempfile.TemporaryDirectory(prefix="recipient-rollout-") as temp:
        root = Path(temp).resolve()
        upgrade = root / "upgrade"
        upgrade.mkdir(mode=0o700)
        (upgrade / ".recipient-rehearsal").write_bytes(b"disposable\n")
        # v0.9.40 commits [] rows into both real stores and loses the job
        # acknowledgements. The candidate must match the old bytes exactly.
        run(prior, "0.9.40", upgrade, "legacy")
        run(candidate, version, upgrade, "resume")
        run(prior, "0.9.40", upgrade, "reopen")

        # Snapshot an ordinary candidate write *before* first explicit empty.
        # Keep pending deliveries to demonstrate actual progress after restore.
        run(candidate, version, upgrade, "current")
        snapshot = root / "snapshot"
        baseline = inventory(upgrade)
        clone(upgrade, snapshot, baseline)
        run(candidate, version, upgrade, "resume")
        ready = inventory(upgrade)

        for case in ("empty-notification", "empty-terminal"):
            live_copy = root / case
            clone(upgrade, live_copy, ready)
            run(candidate, version, live_copy, case)
            # Only an isolated negative control gets an incompatible reader.
            rejected = root / f"reject-{case}"
            clone(live_copy, rejected, inventory(live_copy))
            run(prior, "0.9.40", rejected, "reject")
            run(candidate, version, live_copy, "resume")
            run(candidate, version, live_copy, "reopen")

        # Restore the exact compatible pair to a new location. Never point
        # the prior reader at a branch containing explicit-empty rows.
        restored = root / "rollback"
        clone(snapshot, restored, baseline)
        run(prior, "0.9.40", restored, "resume")
        run(prior, "0.9.40", restored, "reopen")
        run(candidate, version, restored, "reopen")
        if inventory(snapshot) != baseline:
            raise ValueError("Rehearsal changed the snapshot")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prior", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    manifest = Path(__file__).resolve().parents[3] / "Cargo.toml"
    release = tomllib.loads(manifest.read_text())["workspace"]["package"]["version"]
    rehearse(args.prior, args.candidate, release)
