#!/usr/bin/env python3
"""Check a recovery edit cache against actual checked actions on a finite slice.

No canonical source, profile or coverage counter is changed here.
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
base = SimpleNamespace(**runpy.run_path(str(HERE / "verify-recovery-label-classes.py")))
require = base.require
PROOF = HERE.parent / "proofs/recovery/Predecessors.lean"

# These fields may be read when computing a recovery edit. All other
# predecessor-dependent operations are deferred until the edit is applied.
EARLY = (
    "model_step_count",
    "max_stage_attempts",
    "next_admission_seq",
    "recovered_admitted_inputs",
    "recovered_admitted_lanes",
)
HOLD = "input_controller_holds"
COUNTER = "model_step_count"
SEQ = "next_admission_seq"


def extract(model, companion):
    guards, updates = base.clauses(model, companion)
    (fields,) = (
        s[10:].split(", ") for s in model.splitlines() if s.startswith("VARIABLES ")
    )
    require(len(fields) == 522 and HOLD in fields, "unexpected variables")
    # Check full helper bodies. No implicit dependency through these operators.
    for helper in [
        'None == [tag |-> "none", value |-> "none"]',
        'Some(v) == [tag |-> "some", value |-> v]',
        r"MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]",
        r"MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]",
    ]:
        require(model.splitlines().count(helper) == 1, "unexpected helper")
    require(
        updates.pop(HOLD) == r"(input_controller_holds \ {input_id})",
        "controller release",
    )
    count = updates.pop(COUNTER)
    seq = updates.pop(SEQ)
    require(len(updates) == 21, "expected 21 recovery map updates")
    edits = []
    checks = []
    for name, expr in updates.items():
        # Replace only the leaf operations on this very map and input key.
        # Keep every conditional and value expression intact. Identity on
        # input_abandoned_from_phase is a separate operation from deletion.
        put = f"MapSet({name}, input_id, "
        remove = f"MapRemove({name}, input_id)"
        keep = "THEN input_abandoned_from_phase ELSE"
        edit = expr.replace(put, "PutCell(").replace(remove, "DropCell")
        if name == "input_abandoned_from_phase":
            edit = edit.replace(keep, "THEN KeepCell ELSE")
        require(
            edit.replace("PutCell(", put)
            .replace("DropCell", remove)
            .replace("THEN KeepCell ELSE", keep)
            == expr
            and not any(x in edit for x in ("MapSet", "MapRemove"))
            and any(x in edit for x in ("PutCell", "DropCell")),
            f"unsupported map operation {name}",
        )
        edits.append(edit)
        checks.append(f"{name}' = ApplyCell({name}, target, patch.cells[{len(edits)}])")
    # Include all model helpers, even unused ones, in the check for indirect
    # reads. Any new helper must be explicitly reviewed.
    formulas = "\n".join([*guards, count, seq, *edits])
    names = set(re.findall(r"\b\w+\b", formulas))
    operators = set(re.findall(r"^(\w+)(?:\(.*?\))? ==", model, re.MULTILINE))
    require(names & operators == {"Some", "None"}, "unknown helper")
    require(names & set(fields) == set(EARLY), "unexpected early read")
    # phase is an additional early read. It is fixed to Idle in this test.
    checks += [
        'phase\' = "Idle"',
        "ambiguous_transition' = FALSE",
        "model_step_count' = patch.tick",
        "next_admission_seq' = patch.seq",
        r"input_controller_holds' = (input_controller_holds \ {target})",
    ]
    frame = [k for k in fields if k not in {"phase", HOLD, COUNTER, SEQ, *updates}]
    require(len(frame) == 497, "frame size")
    checks.append("UNCHANGED <<" + ", ".join(frame) + ">>")
    formula = r" /\ ".join("(" + g + ")" for g in guards)
    args = ", ".join(k for k, _ in base.BINDINGS)
    inputs = ", ".join("saved_" + k for k in EARLY)
    body = (
        f"IF {formula} THEN [tick |-> {count}, seq |-> {seq}, cells |-> <<"
        + ", ".join(edits)
        + ">>] ELSE None"
    )
    for k in EARLY:
        body = re.sub(rf"\b{k}\b", f"saved_{k}", body)
    return f"Edit({args}, {inputs}) ==\n    {body}", checks


def batch(model, companion):
    edit, checks = extract(model, companion)
    values = (
        "Target(i)",
        "InputPhase(i)",
        'Some(IF i = 144 THEN "Superseded" ELSE InputPhase(i))',
        "None",
        "None",
        'IF i < 72 THEN None ELSE Some("Cancelled")',
        "0",
        "i % 3",
        "RunChoice(i)",
        "BoundaryChoice(i)",
        "None",
        "None",
        "None",
        "None",
        "None",
        "None",
        "None",
        "FALSE",
        "None",
    )
    require(len(values) == len(base.BINDINGS), "payload shape")
    domain = r" /\ ".join(
        rf"(({v}) \in {d})" for v, (_, d) in zip(values, base.BINDINGS, strict=True)
    )
    args = ", ".join(values)
    initial = []
    for k in EARLY:
        if k == COUNTER:
            initial.append("8")
        else:
            (value,) = re.findall(rf"^    /\\ {k} = (.+)$", model, re.MULTILINE)
            initial.append(value)
    agreement = r" /\ ".join(
        f"({k} = {v})" for k, v in zip(EARLY, initial, strict=True)
    )
    # Index every call, including overwrites and distinct input keys. The
    # observation is inside Next so it precedes destination deduplication
    # and filtering by DeepStateConstraint.
    return (
        r"""---- MODULE Batch ----
EXTENDS exclusivity
VARIABLE parentIndex
BatchVars == <<exclusivity_vars, parentIndex>>
PutCell(x) == [kind |-> "put", val |-> x]
DropCell == [kind |-> "drop", val |-> None]
KeepCell == [kind |-> "keep", val |-> None]
ApplyCell(old, target, cell) ==
    IF cell.kind = "put" THEN MapSet(old, target, cell.val)
    ELSE IF cell.kind = "drop" THEN MapRemove(old, target)
    ELSE old
InputPhase(i) == IF i < 72 THEN "Consumed" ELSE "Abandoned"
Target(i) == IF (i % 72) < 36 THEN "alpha" ELSE "sessionid_1"
RunChoice(i) == <<None, Some("runid_1"), Some("runid_2")>>[1 + ((i \div 3) % 3)]
BoundaryChoice(i) == <<None, Some(0), Some(1), Some(2)>>[1 + ((i \div 9) % 4)]
"""
        + edit
        + rf"""
Eligible(i) == {domain}
Edits == [i \in 0..144 |-> Edit({args}, {", ".join(initial)})]
Actual(i) == Checked_RecoverInputLifecycleIdle({args})
Equivalent(target,patch) ==
"""
        + "\n".join("    /\\ " + s for s in checks)
        + rf"""
BatchInit == ExclusivityInit /\ parentIndex = 144
BatchNext ==
    \/ /\ model_step_count = 0
       /\ Checked_Initialize
       /\ UNCHANGED parentIndex
    \/ /\ model_step_count \in 1..6
       /\ "runid_1" \in RunIdValues
       /\ Checked_ObserveBoundaryCancellationInertIdle("runid_1")
       /\ UNCHANGED parentIndex
    \/ /\ model_step_count = 7
       /\ \E i \in 0..143 : Eligible(i) /\ Actual(i) /\ parentIndex' = i
    \/ /\ model_step_count = 8
       /\ phase = "Idle"
       /\ Assert({agreement}, "cache context")
       /\ Assert(Eligible(144) /\ Edits[144] = None /\ ~(ENABLED Actual(144)),
                 "inconsistent terminal kind must be disabled")
       /\ \E i \in 0..143 :
            /\ Eligible(i)
            /\ Actual(i)
            /\ UNCHANGED parentIndex
            /\ Assert(Edits[i] # None, "lost label")
            /\ Assert(Equivalent(Target(i), Edits[i]), "reconstruction mismatch")
            /\ IF i = 36
               THEN Assert(~Equivalent(Target(i), Edits[37]), "index control")
               ELSE TRUE
            /\ IF parentIndex = 0 /\ i = 36
               THEN Assert(input_attempt_counts' # MapSet([x \in {{}} |-> None], Target(i), 0),
                           "copied representative erased a prior key")
               ELSE TRUE
            /\ PrintT(<<"OBSERVED",parentIndex,i>>)
BatchSpec == BatchInit /\ [][BatchNext]_BatchVars
====
"""
    )


def census(output):
    markers = re.findall(r'^<<"OBSERVED", (\d+), (\d+)>>$', output, re.MULTILINE)
    expected = list(itertools.product(range(144), repeat=2))
    require(sorted((int(i), int(j)) for i, j in markers) == expected, "label census")
    return len(markers)


def controls(model, companion, output):
    def rejects(call, message):
        try:
            call()
        except ValueError as error:
            require(message in str(error), str(error))
        else:
            raise ValueError(f"missed mutation {message}")

    # Ignore the input hashes here so these controls challenge the extractor.
    key = "MapSet(input_attempt_counts, input_id, attempt_count)"
    require(key in model, "attempt update missing")
    for changed, reason in [
        (key.replace("input_id", '"alpha"'), "unsupported map operation"),
        (
            key.replace(
                "attempt_count)", "next_admission_seq + input_attempt_counts[input_id])"
            ),
            "unexpected early read",
        ),
    ]:
        rejects(
            lambda changed=changed: extract(model.replace(key, changed), companion),
            reason,
        )
    marker = '<<"OBSERVED", 72, 37>>'
    for substitute in ["", marker.replace("37", "38")]:
        rejects(
            lambda substitute=substitute: census(output.replace(marker, substitute)),
            "label census",
        )


def check_lean(lean):
    version = (PROOF.parent / "lean-toolchain").read_text().strip().split(":v")[1]
    info = subprocess.check_output([lean, "--version"], cwd=PROOF.parent, text=True)
    require(info.startswith(f"Lean (version {version},"), f"expected Lean {version}")
    result = subprocess.check_output(
        [lean, "-DwarningAsError=true", PROOF], cwd=PROOF.parent, text=True
    )
    expected = [
        f"'Predecessors.{name}' does not depend on any axioms"
        for name in ("Cell.compile_correct", "Plan.observed", "Plan.checks")
    ]
    require(result.splitlines() == expected, result)
    return result.splitlines()


def check(args):
    base.pinned(args.jar, base.JAR)
    model, companion, config = (
        base.pinned(base.ROOT / name, digest).decode()
        for name, digest in base.PINS.items()
    )
    base.check_manifest(
        json.loads((base.ROOT / "exclusivity-optimized.sha256.json").read_text())
    )
    module = batch(model, companion)
    require(
        config.startswith("SPECIFICATION ExclusivitySpec\n")
        and config.endswith("CONSTRAINTS\n  DeepStateConstraint\n"),
        "profile",
    )
    require(
        len(config.split("INVARIANTS\n")[1].split("CONSTRAINTS\n")[0].splitlines())
        == 90,
        "invariants",
    )
    with tempfile.TemporaryDirectory(prefix="batch-") as directory:
        path = Path(directory)
        for name, data in [
            ("model.tla", model),
            ("exclusivity.tla", companion),
            ("Batch.tla", module),
            (
                "Batch.cfg",
                config.replace(
                    "SPECIFICATION ExclusivitySpec", "SPECIFICATION BatchSpec"
                ),
            ),
        ]:
            (path / name).write_text(data)
        result = subprocess.run(
            [
                "java",
                f"-Djava.io.tmpdir={path}",
                "-XX:ActiveProcessorCount=8",
                "-XX:+UseParallelGC",
                "-Xss512m",
                "-Xmx17g",
                "-cp",
                str(args.jar.resolve()),
                "tlc2.TLC",
                "-workers",
                "1",
                "-noGenerateSpecTE",
                "Batch.tla",
            ],
            cwd=path,
            check=False,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
    output = result.stdout
    if args.log:
        args.log.write_text(output)
    require(
        result.returncode == 0
        and "Model checking completed. No error has been found." in output,
        output[-2000:],
    )
    n = census(output)
    controls(model, companion, output)
    summary = (
        "20888 states generated, 152 distinct states found, 0 states left on queue."
    )
    require(summary in output, "unexpected state count")
    axioms = check_lean(
        str(Path(args.lean).resolve()) if "/" in args.lean else args.lean
    )
    print(
        json.dumps(
            {
                "enabled_edges": n,
                "disabled_inputs": 144,
                "lean": axioms,
                "source": base.PINS,
                "sha256": hashlib.sha256(module.encode()).hexdigest(),
                "summary": summary,
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", type=Path, required=True)
    parser.add_argument("--lean", default="lean")
    parser.add_argument("--log", type=Path)
    check(parser.parse_args())
