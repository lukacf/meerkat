"""Explicit offline patch upgrades of a Docker team's already-current Meta stores."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import stat
import tarfile

from storage_setup import current_storage, migration, project_lock, write_private


def _patch(value):
    if not isinstance(value, str) or not re.fullmatch(r"0\.9\.(0|[1-9][0-9]*)", value):
        raise ValueError("Expected a Meta patch version.")
    return int(value.rsplit(".", 1)[1])


def check_marker(root: Path, spec: dict, *, upgrade=False):
    """Never change settings on a wrong project or start it as another release."""
    marker = root / ".mobkit/launch-storage.json"
    try:
        info = marker.lstat()
    except FileNotFoundError:
        state = marker.parent / "state"
        if not upgrade and not (state.exists() and any(state.iterdir())):
            return None
        raise ValueError("No storage marker for this team. Check the export and volumes.") from None
    if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
            or info.st_nlink != 1 or info.st_mode & 0o077 or not 0 < info.st_size <= 65536):
        raise ValueError("Check the private Forge storage marker.")
    binding = json.loads(marker.read_bytes())
    if (not isinstance(binding, dict) or set(binding) != {"format", "project", "version", "phase"}
            or type(binding["format"]) is not int or binding["format"] != 1
            or binding["project"] != spec["slug"]
            or binding["phase"] not in ({"ready"} if upgrade else {"preparing", "ready"})):
        raise ValueError("This volume does not hold a matching Forge project. Check the export and volumes.")
    if upgrade:
        if _patch(binding["version"]) >= _patch(spec["mobkitVersion"]):
            raise ValueError("Only forward Meta patch upgrades are supported. Use --start for the same version.")
    elif binding["version"] != spec["mobkitVersion"]:
        raise ValueError("Different runtime version. Keep the old export and use sh deploy.sh --upgrade.")
    return binding


def require_current(report, state):
    # No schema rewrite here. Defer stores needing any native work to Meta.
    rows = report.get("ledger")
    backfill = report.get("head_canonical_backfill")
    if (report.get("mode") != "dry_run" or report.get("state_dir") != str(state)
            or report.get("errors") != [] or report.get("renames") != [] or report.get("twins") != []
            or not isinstance(rows, list)
            or not all(isinstance(row, dict) and row.get("action") in {"recorded", "report-only"}
                       and type(row.get("before")) is int and row["before"] > 0 for row in rows)
            or not current_storage(report, "meta-continuity")
            or not isinstance(backfill, dict) or backfill.get("applied") is not False
            or any(backfill.get(key) != [] for key in (
                "converted", "reconverted", "vanished", "failures", "skipped_unparseable"))
            or not isinstance(report.get("findings"), list)
            or any(row.get("severity") != "info" for row in report["findings"])):
        raise ValueError("Storage needs native review. Keep the backup and inspect the upgrade report.")


def upgrade(root: Path, spec: dict):
    """Run with a fresh, separate backup volume. Never start agents under this lease."""
    with project_lock(root) as lease:
        binding = check_marker(root, spec, upgrade=True)
        marker = root / ".mobkit/launch-storage.json"
        backup = root / "recovery/volumes.tar"
        if not os.path.ismount(backup.parent):
            raise ValueError("Mount a separate recovery volume with sh deploy.sh --upgrade.")
        with backup.open("xb") as stream:
            with tarfile.open(mode="w", fileobj=stream) as archive:
                for name in (".mobkit", "data", "workspace"):
                    archive.add(root / name, arcname=name)
            stream.flush()
            os.fsync(stream.fileno())
        lease.require_current()
        report = migration(root, apply=False, report_path=marker.parent / "docker-upgrade-report.json")
        require_current(report, marker.parent / "state")
        lease.require_current()
        if check_marker(root, spec, upgrade=True) != binding:
            raise ValueError("The project changed during upgrade. Preserve the backup.")
        write_private(marker, {**binding, "version": spec["mobkitVersion"]})
        print(f"Checked Meta storage for {binding['version']} to {spec['mobkitVersion']}.")
