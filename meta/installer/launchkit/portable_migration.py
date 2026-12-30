"""Assess a local Forge installation or export a new portable design for review."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import uuid
import zipfile
import zlib

from . import deployment
from .application_inventory_source import selects_application_inventory
from .artifact_binding import proposal_hash
from .blueprint import Blueprint, parse_blueprint_json
from .connect_accepted_source import _identity, _open_directory, _read
from .deployment_sources import read_package_source
from .meta_host_startup import MAX_INPUT_BYTES, _json, _path, _same_json_value
from .ordinary_application_source import ordinary_installation
from .portable_team import export_team


def _installed(receipt_path, destination, pins):
    """Keep observations of the original selection, package and installed files."""
    def observe(path, limit=MAX_INPUT_BYTES, *, private=True, expected_mode=None):
        data, pin = _read(path, limit, private=private)
        if expected_mode is not None and stat.S_IMODE(path.lstat().st_mode) != expected_mode:
            raise ValueError
        pins.append(pin)
        return data

    directory = receipt_path.parent
    if receipt_path.name != "receipt.json":
        raise ValueError
    receipt = _json(observe(receipt_path))
    latest = _json(observe(directory.parent / "latest.json"))
    if (receipt["target"] != "local" or type(receipt.get("guide_version")) is not int
            or receipt["guide_id"] != directory.parent.name or receipt["deployment_id"] != directory.name
            or str(uuid.UUID(directory.parent.name)) != directory.parent.name
            or str(uuid.UUID(directory.name)) != directory.name
            or latest["deployment_id"] != receipt["deployment_id"]
            or str(destination) != receipt["destination"]):
        raise ValueError
    owner = _json(observe(destination / deployment.OWNER_FILE))
    if not _same_json_value(owner, deployment.ownership(receipt)):
        raise ValueError
    payload = observe(directory / "package.zip", deployment.MAX_PACKAGE_BYTES)
    if hashlib.sha256(payload).hexdigest() != receipt["package_sha256"]:
        raise ValueError
    files = deployment.package_files(payload)
    source = read_package_source(files, receipt)
    if source["source_kind"] == "application":
        # The historical application reader binds the report to the receipt.
        # Also check the actual blueprint before describing its design.
        _json(files["implementation-report.json"][0])
        if any(receipt.get(key) is not None and source[key] != receipt[key]
                for key in ("source_digest", "source_id", "brief_hash")):
            raise ValueError
    value = parse_blueprint_json(files["blueprint.json"][0])
    if proposal_hash(value) != source["blueprint_hash"]:
        raise ValueError
    for name, (content, mode) in files.items():
        expected_mode = mode if source["source_kind"] == "native-team" else None
        if observe(destination / name, len(content), private=False, expected_mode=expected_mode) != content:
            raise ValueError
    return receipt, files, Blueprint.model_validate(value)


def _route(receipt, files, spec):
    inventory = selects_application_inventory({name: row[0] for name, row in files.items()})
    if receipt.get("source_kind") == "native-team":
        definition = _json(files["deployment.json"][0])
        if (inventory or spec.acquisition or spec.requirements or "config/mob.toml" not in files
                or type(definition.get("schemaVersion")) is not int or definition["schemaVersion"] != 2
                or "runtimeCandidate" in definition
                or receipt.get("runtime_candidate") is not None):
            raise ValueError
        return "native_team"
    if spec.acquisition:
        return "acquisition_application"
    if inventory:
        return "inventory_application"
    if ordinary_installation(receipt, files):
        return "ordinary_application"
    return "application"


def _directory_id(path):
    descriptor = _open_directory(path)
    try:
        return _identity(os.fstat(descriptor))
    finally:
        os.close(descriptor)


def _publish(output, candidate, destination, deployments, current):
    output = _path(output.absolute(), fresh=True)
    protected = {_directory_id(destination), _directory_id(deployments)}
    parent_id = _directory_id(output.parent)

    def check_location():
        # On case-insensitive filesystems different spellings can identify
        # the same directory. Check the whole ancestry before staging and rename.
        if ({_directory_id(destination), _directory_id(deployments)} != protected
                or _directory_id(output.parent) != parent_id
                or any(_directory_id(path) in protected for path in output.parents)):
            raise ValueError

    def before_rename():
        current()
        check_location()

    check_location()
    deployment._publish_new_source(output, candidate, 0o600, exact_mode=True,
        require_current=before_rename)


def assess(receipt: Path, destination: Path, *, package_sha256=None, export=None):
    """Return only fixed labels and digests. Never echo source text or private paths."""
    result = {"schema_version": 1, "installed_source": "unverified", "route": "unknown",
        "package_sha256": None, "package_pin": "absent" if package_sha256 is None else "unchecked",
        "portable_design": "unknown", "candidate_sha256": None, "exported": False,
        "owner": "unchanged", "pending_effects": "unknown", "destination_approval": "required"}
    pins = []

    def current():
        for pin in pins:
            pin.require_current()

    try:
        receipt = _path(receipt.absolute())
        destination = _path(destination.absolute())
        record, files, spec = _installed(receipt, destination, pins)
        route = _route(record, files, spec)
        try:
            candidate = export_team(spec)
        except ValueError:
            candidate = None
        current()
    except (OSError, ValueError, TypeError, LookupError, AttributeError,
            OverflowError, RuntimeError, EOFError, zipfile.BadZipFile, zlib.error):
        return {**result, "blockers": ["unverified_installation"]}

    blockers = []
    result.update(installed_source="matched", route=route, package_sha256=record["package_sha256"],
        portable_design="supported" if candidate else "unsupported", blockers=blockers)
    if package_sha256 is not None:
        result["package_pin"] = "match" if package_sha256 == record["package_sha256"] else "mismatch"
        if result["package_pin"] == "mismatch":
            blockers.append("package_pin_mismatch")
    if record.get("update") is not None or record.get("status") not in ("stopped", "running"):
        blockers.append("review_installation_with_current_owner")
    if route != "native_team":
        blockers.append("application_requires_original_host")
    if not candidate:
        blockers.append("unsupported_portable_design")
    if not blockers:
        result["candidate_sha256"] = hashlib.sha256(candidate).hexdigest()
    if export is not None:
        if package_sha256 is None:
            blockers.append("package_pin_required")
        if not blockers:
            try:
                # The selected receipt lives in deployments/<guide>/<deployment>/.
                _publish(export, candidate, destination, receipt.parent.parent.parent, current)
                result["exported"] = True
            except (OSError, ValueError, RuntimeError):
                blockers.append("publication_refused")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
        epilog="Only a new design is exported. Keep the original owner, state and pending work.")
    parser.add_argument("--receipt", type=Path, required=True, help="Selected local deployment receipt.json")
    parser.add_argument("--destination", type=Path, required=True, help="Existing installed team directory")
    parser.add_argument("--package-sha256", help="Independent SHA-256 of the approved original package.zip")
    parser.add_argument("--export", type=Path, help="New file outside the installation and deployment records")
    args = parser.parse_args(argv)
    report = assess(**vars(args))
    print(json.dumps(report, indent=2))
    return 1 if report["blockers"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
