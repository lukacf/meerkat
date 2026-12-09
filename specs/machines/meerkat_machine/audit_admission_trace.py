#!/usr/bin/env python3
"""Check actual admission receipts in a TLC witness, and retain them as JSON."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil


def admission_aliases(source: str) -> set[str]:
    """A trace label must name the operator actually invoked by its wrapper."""
    calls = re.findall(
        r'Audit(?:RecordedAdmission|JobEndAdmit|Admit)\(\s*(ResolveAdmissionPlan\w+)\s*,\s*"(\w+)"',
        source,
    )
    if not calls or any(operator != label for operator, label in calls):
        raise ValueError("audit admission labels do not match their invoked operators")
    if re.search(r"\bResolveAdmissionPlan\w+\s*\(", source):
        raise ValueError("audit has an admission action without a receipt wrapper")
    return {operator for operator, _ in calls}


def admission_receipts(log: str, aliases: set[str] | None = None) -> list[dict]:
    states = re.split(r"(?m)^State (\d+):[^\n]*\n", log)
    receipts = []
    previous_phase = None
    for offset in range(1, len(states), 2):
        number, body = int(states[offset]), states[offset + 1]
        phase = re.search(r'(?m)^/\\ phase = "([^"]+)"\s*$', body)
        if phase is None:
            raise ValueError(f"state {number} has no generated machine phase")
        record = re.search(
            r"(?ms)^/\\ audit_admission = (.*?)(?=^/\\ |\Z)", body
        )
        if record is None:
            raise ValueError(f"state {number} has no admission receipt variable")
        value = record.group(1).strip()
        empty = re.match(
            r'^\[\s*tag\s*\|->\s*"none"\s*,\s*value\s*\|->\s*"none"\s*\]',
            value,
        )
        if not empty:
            arm = re.search(r'\barm\s*\|->\s*"([^"]+)"', value)
            before = re.search(r'\bphase\s*\|->\s*"([^"]+)"', value)
            running = re.search(r"\brunning\s*\|->\s*(TRUE|FALSE)\b", value)
            boundary = re.search(r"\bboundary\s*\|->\s*(TRUE|FALSE)\b", value)
            if not all((arm, before, running, boundary)):
                raise ValueError(f"state {number} has an incomplete admission receipt")
            assert arm and before and running and boundary
            if previous_phase != before.group(1):
                raise ValueError(f"state {number} receipt does not name its predecessor phase")
            if not arm.group(1).startswith("ResolveAdmissionPlan") or not arm.group(1).endswith(before.group(1)):
                raise ValueError(f"state {number} receipt arm disagrees with its source phase")
            if aliases is not None and arm.group(1) not in aliases:
                raise ValueError(f"state {number} receipt names no wrapped admission operator")
            runtime_running = running.group(1) == "TRUE"
            if runtime_running != (before.group(1) == "Running"):
                raise ValueError(f"state {number} admits a kernel-refused runtime/phase pair")
            receipts.append({
                "state": number,
                "arm": arm.group(1),
                "pre_phase": before.group(1),
                "runtime_running": runtime_running,
                "active_turn_boundary_available": boundary.group(1) == "TRUE",
                "raw_receipt": value,
            })
        previous_phase = phase.group(1)
    if not receipts:
        raise ValueError("witness contains no actual admission action receipt")
    return receipts


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--audit-source", type=Path)
    args = parser.parse_args()
    output_dir = args.output_dir or args.log.parent
    output_dir.mkdir(parents=True, exist_ok=True)
    archived_log = output_dir / args.log.name
    if archived_log.resolve() != args.log.resolve():
        shutil.copyfile(args.log, archived_log)
    try:
        aliases = admission_aliases(args.audit_source.read_text()) if args.audit_source else None
        receipts = admission_receipts(args.log.read_text(), aliases)
    except ValueError as error:
        parser.exit(1, f"error: {args.log}: {error}\n")
    output = archived_log.with_suffix(".admissions.json")
    output.write_text(json.dumps({
        "log_sha256": hashlib.sha256(args.log.read_bytes()).hexdigest(),
        "audit_source_sha256": hashlib.sha256(args.audit_source.read_bytes()).hexdigest() if args.audit_source else None,
        "admissions": receipts,
    }, indent=2) + "\n")
    print(f"verified {len(receipts)} actual admission receipts: {output}")


if __name__ == "__main__":
    main()
