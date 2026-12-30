#!/usr/bin/env python3
"""Check a local reduction of Meerkat Deep recovery payloads.

This is a source-pinned feasibility study. It does not change Next, run the
canonical verification lane, sample states, or claim a smaller state space.
Run with Python 3.11+ and --jar pointing at the repository's pinned TLC.
"""

import argparse
import hashlib
import itertools
import json
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "specs/machines/meerkat_machine"
PINS = {
    "model.tla": "b7515336fc79b372f5d5217b04cb6cf6a18761a57585df154075f124d749a214",
    "exclusivity.tla": "1c3bdfd1334ce2e3280a428b2b91e6f48e3d87c97345040a1aca6dd1461bf8a0",
    "exclusivity-deep.cfg": "61a744f16928a345bcbd890dfa9e8b4cfb021195cca8d07dfd0be257a74887ce",
}
JAR = "c2fe4e56e43bde19f213b4a7e441d037297fda733e503579623e859b79348239"
PHASES = ("Idle", "Attached", "Running", "Retired", "Stopped")
# The symbolic census and the three partitions below condition on these
# original binders. Even a domain we do not group can affect their counts.
BINDINGS = (
    ("input_id", "StringValues"),
    ("arg_phase", "InputPhaseValues"),
    ("terminal_kind", "OptionInputTerminalKindValues"),
    ("superseded_by", "OptionStringValues"),
    ("aggregate_id", "OptionStringValues"),
    ("abandon_reason", "OptionInputAbandonReasonValues"),
    ("abandon_attempt_count", "0..2"),
    ("attempt_count", "0..2"),
    ("run_id", "OptionRunIdValues"),
    ("boundary_sequence", "OptionU64Values"),
    ("admission_sequence", "OptionU64Values"),
    ("admission_sequence_recovery", "OptionRecoveredInputNormalizationReasonKindValues"),
    ("recovery_lane", "OptionInputLaneValues"),
    ("lane", "OptionInputLaneValues"),
    ("runtime_boundary", "OptionRecoveredRunApplyBoundaryValues"),
    ("runtime_execution_kind", "OptionRecoveredRuntimeExecutionKindValues"),
    (
        "runtime_peer_response_terminal_apply_intent",
        "OptionRecoveredPeerResponseTerminalApplyIntentValues",
    ),
    ("is_prompt", "BOOLEAN"),
    ("live_boundary_delivery", "OptionLiveBoundaryDeliveryValues"),
)
FIELDS = (
    "abandon_attempt_count",
    "admission_sequence_recovery",
    "live_boundary_delivery",
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pinned(path, digest):
    data = path.read_bytes()
    require(
        hashlib.sha256(data).hexdigest() == digest, f"unreviewed input: {path.name}"
    )
    return data


def operator(text, name):
    marker = "\n" + name
    require(text.count(marker) == 1, f"missing or duplicate {name}")
    return text.split(marker)[1].split("\n\n", 1)[0].splitlines()


def check_frame(model, frame, writes):
    """No dropped, double-written or unaccounted-for state variables."""
    (variables,) = (s for s in model.splitlines() if s.startswith("VARIABLES "))
    fields = variables.removeprefix("VARIABLES ").split(", ")
    require(len(fields) == len(set(fields)) == 522, "state variables")
    require("vars == << " + ", ".join(fields) + " >>" in model.splitlines(), "vars")
    match = re.fullmatch(r"    /\\ (UnchangedFrame_\w+)", frame)
    require(match, "recovery frame invocation")
    prefix = match[1] + " == UNCHANGED << "
    (definition,) = (s for s in model.splitlines() if s.startswith(prefix))
    require(definition.endswith(" >>"), "recovery frame definition")
    unchanged = definition[len(prefix) : -3].split(", ")
    require(
        sorted(["phase", *writes, *unchanged]) == sorted(fields),
        "recovery assignments and frame do not partition the variables",
    )


def clauses(model, companion):
    """Check the complete support of each changing binding, including the wrapper."""
    arguments = ", ".join(field for field, _ in BINDINGS)
    bindings = "".join(rf"\E {field} \in {domain} : " for field, domain in BINDINGS)
    original = operator(model, "Next ==\n")
    checked = operator(companion, "ExclusivityNext ==\n")
    rows = []
    for phase in PHASES:
        name = "RecoverInputLifecycle" + phase
        call = f"{name}({arguments})"
        body = operator(model, call + " ==\n")
        wrapper = operator(companion, "Checked_" + call + " ==\n")
        require(
            wrapper == [f"    /\\ {call}", "    /\\ ambiguous_transition' = FALSE"],
            name,
        )
        prefix = rf'    \/ (phase = "{phase}") /\ {bindings}'
        for lines, action in ((original, call), (checked, "Checked_" + call)):
            require(
                [line for line in lines if name + "(" in line] == [prefix + action],
                f"unexpected recovery binder for {action}",
            )
        require(
            len(body) == 37
            and all(line.startswith("    /\\ ") for line in body)
            and body[0] == f'    /\\ phase = "{phase}"'
            and body[11] == f'    /\\ phase\' = "{phase}"',
            name,
        )
        rows.append((body[1:11], body[12:]))
    require(all(row == rows[0] for row in rows), "different payload relations")
    guards, updates = rows[0]
    guards = [line.removeprefix("    /\\ ") for line in guards]
    writes = [line.removeprefix("    /\\ ").split("' = ", 1) for line in updates[:-1]]
    by_field = dict(writes)
    require(len(writes) == len(by_field) == 24, "recovery assignments")
    check_frame(model, updates[-1], by_field)
    for field, indexes, targets in (
        (FIELDS[0], [7], ["input_abandon_attempt_count"]),
        (FIELDS[1], [3, 4], ["next_admission_seq", "input_admission_seq"]),
        (FIELDS[2], [], ["input_live_boundary_delivery"]),
    ):
        uses = re.compile(rf"\b{field}\b").search
        require([i for i, guard in enumerate(guards) if uses(guard)] == indexes, field)
        require([k for k, rhs in by_field.items() if uses(rhs)] == targets, field)
    require(model.count("    /\\ max_stage_attempts = 3\n") == 1, "attempt limit")
    require(
        len(re.findall(r"^Checked_\w+", companion, re.MULTILINE)) == 3287,
        "wrapper count",
    )
    return guards, by_field


def projection(guards, updates):
    # Compare symbolic writes, without choosing concrete values for the source
    # maps, input_id, or counter. MapRemove is a distinct operation even when
    # the key was absent. Both sequence updates inspect only presence. Keeping
    # that bit and the unchanged explicit sequence keeps the exact old RHS,
    # including its possible overflow, for every next_admission_seq.
    for field in ("next_admission_seq", "input_admission_seq"):
        rhs = updates[field]
        require(
            rhs.count(FIELDS[1])
            == rhs.count("(admission_sequence_recovery # None)")
            == 1,
            field,
        )

    def write(field):
        expr = updates[field]
        prefix = f"MapSet({field}, input_id, "
        suffix = f" ELSE MapRemove({field}, input_id)"
        require(expr.count(prefix) == 1 and expr.endswith(suffix), field)
        # Preserve the generated IF and complete value expression verbatim.
        return expr.removesuffix(suffix).replace(prefix, "Some(") + " ELSE None"

    return rf"""
Abandon(abandon_reason, attempt_count, abandon_attempt_count) ==
    << {guards[7]}, {write("input_abandon_attempt_count")} >>
Admission(arg_phase, admission_sequence, admission_sequence_recovery) ==
    << {guards[3]}, {guards[4]}, admission_sequence_recovery # None >>
Delivery(arg_phase, lane, run_id, attempt_count, live_boundary_delivery) ==
    {write("input_live_boundary_delivery")}
"""


PARTITIONS = r"""
Reasons == {Some("QueueAccepted"), Some("RollbackStaged"), Some("MissingBoundaryReceipt")}
Singles(values) == { {v} : v \in values }
AbandonClasses(reason) ==
    IF reason = None THEN {0..2} ELSE Singles(0..2)
AdmissionClasses(p, seq) ==
    IF p = "Queued" /\ seq = None
    THEN {Reasons} \cup Singles(OptionRecoveredInputNormalizationReasonKindValues \ Reasons)
    ELSE Singles(OptionRecoveredInputNormalizationReasonKindValues)
DeliveryClasses(p, l, r, n) ==
    IF p = "Queued" /\ l = Some("Steer") /\ r = None /\ n = 0
    THEN Singles(OptionLiveBoundaryDeliveryValues)
    ELSE {OptionLiveBoundaryDeliveryValues}

Partition(classes, domain) ==
    /\ UNION classes = domain
    /\ {} \notin classes
    /\ \A a, b \in classes : a = b \/ a \intersect b = {}

AbandonProof ==
    \A reason \in OptionInputAbandonReasonValues, n \in 0..2 :
        LET cs == AbandonClasses(reason) IN
        /\ Partition(cs, 0..2)
        /\ \A c \in cs : Cardinality({Abandon(reason, n, v) : v \in c}) = 1
AdmissionProof ==
    \A p \in InputPhaseValues, seq \in OptionU64Values :
        LET cs == AdmissionClasses(p, seq) IN
        /\ Partition(cs, OptionRecoveredInputNormalizationReasonKindValues)
        /\ \A c \in cs : Cardinality({Admission(p, seq, v) : v \in c}) = 1
DeliveryProof ==
    \A p \in InputPhaseValues, l \in OptionInputLaneValues, r \in OptionRunIdValues, n \in 0..2 :
        LET cs == DeliveryClasses(p, l, r, n) IN
        /\ Partition(cs, OptionLiveBoundaryDeliveryValues)
        /\ \A c \in cs : Cardinality({Delivery(p, l, r, n, v) : v \in c}) = 1
"""


def census(guards):
    """Evaluate the original guard factors in TLC. Only shared indices join them."""
    return (
        rf"""
max_stage_attempts == 3
LaneAllowed(arg_phase, lane, recovery_lane, admitted, recorded,
            input_id, other_admitted, other_recorded) ==
    LET other == CHOOSE i \in StringValues : i # input_id
        recovered_admitted_inputs == (IF admitted THEN {{input_id}} ELSE {{}})
                                      \cup (IF other_admitted THEN {{other}} ELSE {{}})
        keys == {{i \in StringValues :
                    (IF i = input_id THEN recorded ELSE other_recorded) # None}}
        recovered_admitted_lanes == [i \in keys |->
            IF i = input_id THEN recorded.value ELSE other_recorded.value]
    IN /\ {guards[0]}
       /\ {guards[1]}
       /\ {guards[2]}
LocalChoice(p, l, rl, a, r) == LaneAllowed(p,l,rl,a,r,"alpha",FALSE,None)
LaneLocality ==
    /\ StringValues = {{"alpha", "sessionid_1"}}
    /\ \A p \in InputPhaseValues, l, rl, r, other \in OptionInputLaneValues,
          a, oa \in BOOLEAN, id \in StringValues :
        LaneAllowed(p,l,rl,a,r,id,oa,other) = LocalChoice(p,l,rl,a,r)
RuntimeAllowed(arg_phase, runtime_boundary, runtime_execution_kind,
               runtime_peer_response_terminal_apply_intent, is_prompt) == {guards[5]}
TerminalAllowed(arg_phase, terminal_kind, superseded_by, aggregate_id, abandon_reason,
                abandon_attempt_count, attempt_count) ==
    /\ {guards[6]}
    /\ {guards[7]}
    /\ {guards[8]}
RunAllowed(arg_phase, run_id) == {guards[9]}
SequenceAllowed(arg_phase, admission_sequence, admission_sequence_recovery) ==
    /\ {guards[3]}
    /\ {guards[4]}
"""
        + r"""
Pick(c) == CHOOSE v \in c : TRUE
Terminals(p, n, reduce) ==
    Cardinality({t \in OptionInputTerminalKindValues \X OptionStringValues \X OptionStringValues
                 \X OptionInputAbandonReasonValues \X (Singles(0..2) \cup {{0,1,2}}) :
              /\ t[5] \in (IF reduce THEN AbandonClasses(t[4]) ELSE Singles(0..2))
              /\ TerminalAllowed(p, t[1], t[2], t[3], t[4], Pick(t[5]), n)})
Sequences(p, reduce) ==
    Cardinality({t \in OptionU64Values \X
                      (Singles(OptionRecoveredInputNormalizationReasonKindValues) \cup {Reasons}) :
        /\ t[2] \in (IF reduce THEN AdmissionClasses(p, t[1])
                       ELSE Singles(OptionRecoveredInputNormalizationReasonKindValues))
        /\ SequenceAllowed(p, t[1], Pick(t[2]))})
Runtimes(p) ==
    Cardinality({t \in OptionRecoveredRunApplyBoundaryValues \X OptionRecoveredRuntimeExecutionKindValues
                     \X OptionRecoveredPeerResponseTerminalApplyIntentValues \X BOOLEAN :
        RuntimeAllowed(p, t[1], t[2], t[3], t[4])})
LaneCount(p, l, admitted, recorded) ==
    Cardinality({rl \in OptionInputLaneValues : LocalChoice(p, l, rl, admitted, recorded)})

Census ==
    \A p \in InputPhaseValues, reduce \in BOOLEAN :
      LET common == Runtimes(p) * Sequences(p, reduce) * Cardinality(OptionU64Values)
      IN \A n \in 0..2 :
          LET prefix == common * Terminals(p, n, reduce)
          IN \A r \in OptionRunIdValues, l \in OptionInputLaneValues :
             LET choices == IF reduce THEN DeliveryClasses(p,l,r,n)
                            ELSE Singles(OptionLiveBoundaryDeliveryValues)
                 total == IF RunAllowed(p,r) THEN prefix * Cardinality(choices) ELSE 0
             IN \A admitted \in BOOLEAN, recorded \in OptionInputLaneValues :
                 PrintT(<<"LABELS", p, n, r.value, l.value, admitted, recorded.value, reduce,
                          total * LaneCount(p,l,admitted,recorded)>>)
ASSUME Census
"""
    )


def totals(output):
    """Match every joined guard factor once, even the zero-valued ones."""
    phases = (
        "Queued", "Staged", "Applied", "AppliedPendingConsumption",
        "Consumed", "Superseded", "Coalesced", "Abandoned",
    )
    flags = ("FALSE", "TRUE")
    lanes = ("Queue", "Steer", "none")
    pending = set(
        itertools.product(
            phases, ("0", "1", "2"), ("none", "runid_1", "runid_2"),
            lanes, flags, lanes, flags,
        )
    )
    counts = {}
    require(output.count('"LABELS"') == len(pending), "census row count")
    # TLC may pretty-print long tuples across several lines.
    pattern = (
        r'^<<\s*"LABELS",\s*"(\w+)",\s*(\d+),\s*"(\w+)",\s*"(\w+)",\s*'
        r'(TRUE|FALSE),\s*"(\w+)",\s*(TRUE|FALSE),\s*(\d+)\s*>>$'
    )
    for match in re.finditer(pattern, output, re.MULTILINE):
        *fields, value = match.groups()
        key = tuple(fields)
        require(key in pending, f"duplicate or unexpected census row {key}")
        pending.remove(key)
        admitted, lane, reduced = fields[-3:]
        row = counts.setdefault(f"{admitted}/{lane}", {"labels": 0, "classes": 0})
        row["classes" if reduced == "TRUE" else "labels"] += int(value)
    require(not pending, f"missing {len(pending)} census rows")
    for group, row in counts.items():
        expected = {
            "TRUE/Queue": (92736, 8880),
            "TRUE/Steer": (92736, 10032),
        }.get(group, (25920, 5040))
        require((row["labels"], row["classes"]) == expected, f"{group}: {row}")
    return dict(sorted(counts.items()))


def module(model, config, checks, counts):
    constants = []
    for name in (
        "InputAbandonReason",
        "RecoveredInputNormalizationReasonKind",
        "LiveBoundaryDelivery",
        "InputPhase",
        "InputLane",
        "RunId",
        "Nat",
        "InputTerminalKind",
        "String",
        "RecoveredRunApplyBoundary",
        "RecoveredRuntimeExecutionKind",
        "RecoveredPeerResponseTerminalApplyIntent",
    ):
        key = name + "Values"
        (row,) = (
            line.strip()
            for line in config.splitlines()
            if line.startswith("  " + key + " = ")
        )
        constants.append(row.replace(" = ", " == ", 1))
        if name != "InputPhase":
            opt = "Option" + ("U64" if name == "Nat" else name) + "Values"
            (row,) = (
                line for line in model.splitlines() if line.startswith(opt + " == ")
            )
            constants.append(row)
    constructors = [
        line
        for line in model.splitlines()
        if line.startswith(("None ==", "Some(v) =="))
    ]
    return (
        "\n".join(
            [
                "---- MODULE RecoveryClasses ----",
                "EXTENDS Naturals, FiniteSets, TLC",
                *constructors,
                *constants,
                checks,
                PARTITIONS,
                counts,
                r"""
ASSUME Assert(LaneLocality, "lane class")
ASSUME Assert(AbandonProof, "abandon class")
ASSUME Assert(AdmissionProof, "admission class")
ASSUME Assert(DeliveryProof, "delivery class")
VARIABLE done
Init == done = FALSE
Next == done' = TRUE
====""",
            ]
        )
        + "\n"
    )


def evaluate(jar, text):
    with tempfile.TemporaryDirectory() as work:
        Path(work, "RecoveryClasses.cfg").write_text("INIT Init\nNEXT Next\n")
        Path(work, "RecoveryClasses.tla").write_text(text)
        return subprocess.run(
            [
                "java",
                "-Xmx512m",
                "-cp",
                str(jar),
                "tlc2.TLC",
                "-workers",
                "1",
                "-cleanup",
                "RecoveryClasses",
            ],
            cwd=work,
            check=False,
            timeout=90,
            capture_output=True,
            text=True,
        )


def check_controls(jar, text):
    # Reject syntax and setup failures. Only the named failed assumption
    # from the pinned TLC counts as detection of a deliberate mutation.
    for expected, original, broken in [
        ("abandon", "IF reason = None THEN", "IF TRUE THEN"),
        (
            "admission",
            'Some("RollbackStaged"), Some("MissingBoundaryReceipt")}',
            'Some("RollbackStaged"), Some("MissingBoundaryReceipt"), Some("ResumableRun")}',
        ),
        ("delivery", 'l = Some("Steer")', r'l = Some("Steer") /\ n # 0'),
        ("lane", r"IN /\ (IF (arg_phase", r'IN /\ input_id = "alpha" /\ (IF (arg_phase'),
    ]:
        require(text.count(original) == 1, expected)
        result = evaluate(jar, text.replace(original, broken))
        diagnostic = (
            "The first argument of Assert evaluated to FALSE; "
            f'the second argument was:\n"{expected} class"'
        )
        require(
            result.returncode == 10
            and "Error: Evaluating assumption line " in result.stdout
            and diagnostic in result.stdout,
            f"undetected {expected} mutation: {result.stdout[-1000:]}",
        )


def check_manifest(manifest):
    """Check declared domains and argument names, without executing the optimizer."""
    deep = manifest["deep"]
    for field, path in (
        ("model_sha256", "model.tla"),
        ("config_sha256", "exclusivity-deep.cfg"),
        ("incoming_companion_sha256", "exclusivity.tla"),
    ):
        require(deep[field] == PINS[path], f"manifest disagrees on {path}")
    require(deep["disposition"] == "optimized", "unexpected Deep disposition")
    fields = sorted("phase" if name == "arg_phase" else name for name, _ in BINDINGS)
    for phase in PHASES:
        name = "RecoverInputLifecycle" + phase
        require(
            deep["admitted_transitions"][name] == [d for _, d in BINDINGS]
            and sorted(deep["binding_orders"][name]) == fields
            and not deep["dead_bindings"].get(name),
            f"unexpected optimized manifest entry for {name}",
        )


def check_input_controls(model, companion, output):
    """Test the extraction separately from the outer file digests."""

    def rejects(check, expected):
        try:
            check()
        except ValueError as error:
            require(expected in str(error), f"unexpected failure: {error}")
        else:
            raise ValueError(f"missed control: {expected}")

    binder = r"\E attempt_count \in 0..2 : "
    widened = r"\E attempt_count \in 0..3 : "
    # Change both Next relations together. Comparing them just to each
    # other would miss that the census still assumes three choices.
    rejects(
        lambda: clauses(
            model.replace(binder, widened), companion.replace(binder, widened)
        ),
        "unexpected recovery binder",
    )
    # Locate the frame through the action. Its generated name changes
    # when unrelated state is added or the fields are reordered.
    arguments = ", ".join(field for field, _ in BINDINGS)
    action = operator(model, f"RecoverInputLifecycleIdle({arguments}) ==\n")
    frame = action[-1].removeprefix("    /\\ ") + " == UNCHANGED << "
    head, fields = model.split("\n" + frame)
    unchanged, tail = fields.split(" >>\n", 1)
    names = unchanged.split(", ")
    names.remove("op_left_at_owner_reload")
    missing = head + "\n" + frame + ", ".join(names) + " >>\n" + tail
    rejects(
        lambda: clauses(missing, companion),
        "recovery assignments and frame",
    )
    # Substituting another cell with the same value preserves both the
    # number of printed rows and the totals for this predecessor.
    zero = '<<"LABELS", "Queued", 0, "none", "none", FALSE, "none", FALSE, 0>>'
    other = zero.replace('"Queued", 0', '"Queued", 1')
    require(zero in output and other in output, "census control inputs")
    rejects(lambda: totals(output.replace(zero, other)), "duplicate or unexpected")


def verify(jar, extra=""):
    """Run all checks and return the report and the successful TLC transcript."""
    pinned(jar, JAR)
    model, companion, config = (
        pinned(ROOT / file, digest).decode() for file, digest in PINS.items()
    )
    manifest = ROOT / "exclusivity-optimized.sha256.json"
    check_manifest(json.loads(manifest.read_text()))
    guards, updates = clauses(model, companion)
    text = module(model, config, projection(guards, updates), census(guards) + extra)
    result = evaluate(jar, text)
    require(
        result.returncode == 0
        and "Model checking completed. No error has been found." in result.stdout,
        result.stdout[-2400:] + result.stderr[-800:],
    )
    per_input = totals(result.stdout)
    check_input_controls(model, companion, result.stdout)
    check_controls(jar, text)
    return {
        "per_input_before_constraint": per_input,
        "tlc_mutations_rejected": 4,
        "input_mutations_rejected": 3,
        "census_cells": 2592,
        "tlc": JAR,
        "source": PINS,
        "arms": PHASES,
        "class_checks": "passed",
        "module_sha256": hashlib.sha256(text.encode()).hexdigest(),
    }, result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path)
    report, _ = verify(parser.parse_args().jar.resolve())
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
