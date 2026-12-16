#!/usr/bin/env python3
"""Check a concrete Lean certificate for the bounded recovery label reduction.

Use Python 3.11+, the pinned TLC jar and the Lean version in proofs/recovery.
This script trusts the label-class verifier's source extraction, TLC evaluation
and the conversion below from bounded labels to finite indices. Lean checks
the supplied tables and the reduction theorem. No machine search is performed.
"""

import argparse
import hashlib
import itertools
import json
import re
import runpy
import subprocess
import tempfile
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
PROOF = HERE.parent / "proofs/recovery"
base = SimpleNamespace(**runpy.run_path(str(HERE / "verify-recovery-label-classes.py")))
require = base.require

# The same Pick and class expressions as in the census. ToString preserves
# the entire affected projection, including guards for disabled choices.
OBSERVATIONS = r"""
ASSUME
    \A r \in OptionInputAbandonReasonValues, n \in 0..2 :
        \A c \in AbandonClasses(r) : \A v \in c :
        PrintT(<<"CERT", "Abandon", r.value, n, v, Pick(c), ToString(Abandon(r,n,v))>>)
ASSUME
    \A p \in InputPhaseValues, s \in OptionU64Values :
        \A c \in AdmissionClasses(p,s) : \A v \in c :
        PrintT(<<"CERT", "Admission", p, s.value, v.value, Pick(c).value,
                ToString(Admission(p,s,v))>>)
ASSUME
    \A p \in InputPhaseValues, l \in OptionInputLaneValues, r \in OptionRunIdValues, n \in 0..2 :
        \A c \in DeliveryClasses(p,l,r,n) : \A v \in c :
        PrintT(<<"CERT", "Delivery", p, l.value, r.value, n, v.value, Pick(c).value,
                ToString(Delivery(p,l,r,n,v))>>)
"""

# The last coordinate indexes the original value. Others are fixed context.
AXES = {
    "Abandon": ("abandon_reason", "attempt_count", base.FIELDS[0]),
    "Admission": ("arg_phase", "admission_sequence", base.FIELDS[1]),
    "Delivery": ("arg_phase", "lane", "run_id", "attempt_count", base.FIELDS[2]),
}


def domains():
    """Use the pinned binder domains and config order as an index dictionary."""
    name = "exclusivity-deep.cfg"
    config = base.pinned(base.ROOT / name, base.PINS[name]).decode()
    result = {}
    for field in dict.fromkeys(itertools.chain(*AXES.values())):
        domain = dict(base.BINDINGS)[field]
        if domain == "0..2":
            result[field] = [0, 1, 2]
            continue
        key = domain.removeprefix("Option").replace("U64Values", "NatValues")
        (values,) = re.findall(rf"^  {key} = \{{(.+)\}}$", config, re.MULTILINE)
        labels = json.loads("[" + values + "]")
        if key != domain:
            labels.insert(0, "none")
        # None.value is "none", disjoint from all Some(x). Integers and
        # strings preserve their types through the TLC transcript.
        require(len(labels) == len(set(labels)), f"ambiguous labels for {field}")
        result[field] = labels
    return result


ROW = re.compile(r'^<<\s*"CERT",(.+?)>>$', re.MULTILINE | re.DOTALL)


def observations(output, labels):
    pending = {
        (axis, *row)
        for axis, fields in AXES.items()
        for row in itertools.product(*(labels[name] for name in fields))
    }
    require(output.count('"CERT"') == len(pending), "wrong observation count")
    rows = {}
    # TLC can wrap tuples over multiple lines. Their fields here consist
    # entirely of unsigned integers and quoted strings, including ToString.
    for match in ROW.finditer(output):
        axis, *context, value, rep, projection = json.loads("[" + match[1] + "]")
        key = (axis, *context, value)
        require(key in pending, f"duplicate or unexpected observation {key}")
        pending.remove(key)
        original = labels[AXES[axis][-1]]
        require(rep in original, f"unknown representative for {key}")
        require(
            isinstance(projection, str) and projection, f"missing projection for {key}"
        )
        rows[key] = (original.index(rep), projection)
    require(not pending, f"missing {len(pending)} observations")
    return rows


def certificate(labels, rows):
    """Bind every context to a checked axis, sharing only identical vectors."""

    def vector(items):
        return "#v[" + ", ".join(items) + "]"

    lines = ["namespace Recovery", "-- Original labels in zero-based index order"]
    for field, values in labels.items():
        lines.append(f"-- {field} = {json.dumps(values)}")
    distinct = {}
    lookups = []
    # Each field that is fixed for this axis is mapped by name. Leave every
    # unrelated field arbitrary. A lane/run transposition would typecheck
    # (both are Fin 3) and invalidate the link to the TLC observations.
    context_names = {
        "abandon_reason": "reason",
        "attempt_count": "attempts",
        "arg_phase": "phase",
        "admission_sequence": "sequence",
        "lane": "lane",
        "run_id": "run",
    }

    def table(key, fields):
        field, *rest = fields
        values = labels[field]
        if rest:
            return vector(table((*key, v), rest) for v in values)
        axis = tuple(rows[(*key, v)] for v in values)
        if axis not in distinct:
            i = len(distinct)
            distinct[axis] = f"checked{i}"
            reps = vector(str(rep) for rep, _ in axis)
            obs = vector(json.dumps(proj) for _, proj in axis)
            lines.append(f"def axis{i} : Axis {len(axis)} := ⟨{reps}, {obs}⟩")
            lines.append(
                f"def checked{i} : Checked {len(axis)} := ⟨axis{i}, by decide⟩"
            )
        name, *fixed = key
        fields = AXES[name][:-1]
        updates = ", ".join(
            f"{context_names[field]} := {labels[field].index(value)}"
            for field, value in zip(fields, fixed, strict=True)
        )
        lookups.append(
            f"example (x : Context) : (source.block {{ x with {updates} }})."
            f"{name.lower()} = {distinct[axis]} := rfl"
        )
        return distinct[axis]

    tables = [table((axis,), fields) for axis, fields in AXES.items()]
    require(len(lookups) == 284, "incomplete context lookup checks")
    lines.extend(
        [
            "def source : Tables := ⟨\n  " + ",\n  ".join(tables) + "⟩",
            *lookups,
            "theorem source_lossless : Lossless source := Tables.lossless source",
            "#print axioms source_lossless",
            "end Recovery",
        ]
    )
    return "\n".join(lines) + "\n"


def lean(executable, source):
    with tempfile.TemporaryDirectory() as work:
        path = Path(work, "Certificate.lean")
        path.write_text(source)
        return subprocess.run(
            [executable, "-DwarningAsError=true", str(path)],
            cwd=PROOF,
            timeout=90,
            check=False,
            capture_output=True,
            text=True,
        )


def controls(executable, proof, labels, rows, output):
    """Try dropping a label and corrupting one representative per axis."""
    # Replace one row by a duplicate without changing the observation count.
    first, second = itertools.islice(ROW.finditer(output), 2)
    altered = output[: second.start()] + first[0] + output[second.end() :]
    try:
        observations(altered, labels)
    except ValueError as error:
        require(str(error).startswith("duplicate or unexpected"), str(error))
    else:
        raise ValueError("missed duplicate label")

    # Require the specific failed decision, so a parse error or unavailable
    # tool never counts as rejection.
    for key, wrong in (
        # 0 → 1 → 0. Equal observations alone do not establish idempotence.
        (("Abandon", "none", 0, 0), 1),
        # An out-of-range index must not wrap.
        (("Admission", "Queued", "none", "ResumableRun"), 6),
        # This Steer context writes the delivery, so None changes the result.
        (("Delivery", "Queued", "Steer", "none", 0, "FollowUpOnly"), 0),
    ):
        bad = rows.copy()
        bad[key] = (wrong, rows[key][1])
        result = lean(executable, proof + certificate(labels, bad))
        require(
            result.returncode == 1
            and result.stdout.count("error:") == 1
            and re.search(
                r"error: Tactic `decide` proved that the proposition\n  axis\d+\.Valid\nis false",
                result.stdout,
            ),
            f"unexpected result for {key}: {result.stdout}{result.stderr}",
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path)
    parser.add_argument("--lean", default="lean")
    parser.add_argument(
        "--emit", type=Path, help="write a new standalone Lean file on success"
    )
    args = parser.parse_args()
    executable = str(Path(args.lean).resolve()) if "/" in args.lean else args.lean
    version = (PROOF / "lean-toolchain").read_text().strip().split(":v")[1]
    info = subprocess.check_output([executable, "--version"], cwd=PROOF, text=True)
    require(
        info.startswith(f"Lean (version {version},"),
        f"expected Lean {version}, got {info}",
    )
    report, output = base.verify(args.jar.resolve(), OBSERVATIONS)
    labels = domains()
    rows = observations(output, labels)
    proof = (PROOF / "Recovery.lean").read_text() + "\n"
    fragment = certificate(labels, rows)
    # Swapping two otherwise valid tables between contexts could pass a
    # generic losslessness theorem. Pin the entire concrete instantiation,
    # including its original label dictionary and every context lookup.
    require(
        hashlib.sha256(fragment.encode()).hexdigest()
        == "b05224a4bcf176a212edc1d4f37ebdf95ff11360a745431e0eed60c0f958a05d",
        "unreviewed recovery certificate",
    )
    source = proof + fragment
    result = lean(executable, source)
    require(
        result.returncode == 0
        and result.stdout.strip()
        == "'Recovery.source_lossless' does not depend on any axioms",
        result.stdout + result.stderr,
    )
    controls(executable, proof, labels, rows, output)
    if args.emit:
        with args.emit.open("x") as file:
            file.write(source)
    report.update(
        observations=len(rows),
        context_lookups=284,
        observation_mutations_rejected=1,
        lean_mutations_rejected=3,
        lean=version,
        certificate_sha256=hashlib.sha256(source.encode()).hexdigest(),
        theorem=result.stdout.strip(),
    )
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
