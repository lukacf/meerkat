#!/usr/bin/env python3
"""Witness every Live resolution with a replacement-channel ID and append replay.

Run with --jar /path/to/tla2tools.jar. This focused check does not supply
canonical Deep coverage. The checked modules remain byte-for-byte intact.
"""

import argparse
import hashlib
import json
import re
import runpy
import subprocess
import tempfile
from pathlib import Path
from string import Template
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
base = SimpleNamespace(**runpy.run_path(str(HERE / "verify-recovery-label-classes.py")))
require = base.require
TEMPLATE = HERE.parent / "proofs/recovery/replay/Replay.tla.in"
STEPS = {"Attached": 11, "Running": 12, "Idle": 13}
OUTCOMES = ("Delivered", "Rejected", "InterruptedByClose", "Ambiguous")
OFFSETS = {"Append": 0, "Revoked": 1, "Result": 5}
CASES = [
    (route, kind, observation)
    for route in STEPS
    for kind in OFFSETS
    for observation in OUTCOMES
    if kind != "Revoked" or observation == "Ambiguous"
]
SENTINEL = r'(StringValues \cup {""})'


def resolution_step(route, kind):
    return STEPS[route] + OFFSETS[kind]


def trace(route, kind, outcome):
    # One session, channel, append and row. String arguments deliberately
    # reuse the two Deep strings. No audit-only identifiers enter the state.
    session, channel, runtime = '"sessionid_1"', '"alpha"', '"agentruntimeid_1"'
    run = '"runid_1"'
    binding = (channel, runtime, "1", "1")
    append = (*binding, session, "0", "1")
    yield "Initialize", ()
    yield "RegisterSessionIdle", (session, "None", "{}")
    # PrepareBindingsIdle enters Attached. Preparing a run first instead
    # allows binding while Running and rolling back to Idle with that binding.
    if route != "Attached":
        yield "PrepareIdle", (session, run)
    source = "Idle" if route == "Attached" else "Running"
    yield (
        "PrepareBindings" + source,
        (runtime, "1", "Some(1)", "None", session, '"Session"'),
    )
    if route == "Idle":
        yield "RollbackRunRunningToIdle", (run,)
    yield (
        "ResolveLiveOpenAdmissionAccepted" + route,
        (session, channel, "ReplayIdentity", "None"),
    )
    yield (
        "ResolveLiveExecutionModeAdmission" + route,
        (session, channel, channel, '"FunctionBridge"', "TRUE", "FALSE"),
    )
    yield "StageExperimentalLiveExecution" + route, (session, *binding, "0", channel)
    yield (
        "RegisterLivePlaybackOwner" + route,
        (session, *binding, channel, channel, channel),
    )
    yield (
        "RecordLiveWebrtcAnswerAcceptedAndBindExecution" + route,
        (session, channel, "1", runtime, "1", "1", "0", channel),
    )
    if kind == "Result":
        operation = '"operationid_1"'
        worker = (*binding, session, operation, channel)
        yield (
            "AdmitLiveInteractionDelegation" + route,
            (session, *worker, "TRUE", "TRUE", "TRUE"),
        )
        yield (
            "ReconcileLiveDelegationTranscriptConfirmed" + route,
            (*worker, "TRUE", "TRUE"),
        )
        yield (
            "AuthorizeLiveDelegationWorkerStart" + route,
            (*worker, channel, '"ExistingMember"'),
        )
        yield "ResolveLiveDelegationWorkerStart" + route, (*worker, "TRUE")
        yield "RecordLiveDelegationWorkerTerminal" + route, (*worker, '"Completed"')
        yield "AuthorizeLiveDelegationResultRelease" + route, worker
        yield (
            "AuthorizeLiveDelegationResultDelivery" + route,
            (*worker, channel, '"OpenTurn"'),
        )
        yield (
            "ResolveLiveDelegationResultDelivery"
            + ("Ambiguous" if outcome == "Ambiguous" else "")
            + route,
            (
                *binding,
                operation,
                channel,
                "replacement_channel_id",
                "0",
                "replayOutcome",
            ),
        )
        return
    yield (
        "EnqueueLiveContextRow" + route,
        (
            *binding,
            session,
            "1",
            channel,
            channel,
            '"MirrorParentText"',
            '"Materializable"',
            '"Conversation"',
            '"User"',
            "None",
        ),
    )
    yield "AuthorizeLiveContextAppend" + route, append
    if kind == "Revoked":
        yield "RevokeLivePlaybackOwner" + route, (session, channel, channel, channel)
    yield (
        "ResolveLiveContextAppend"
        + outcome
        + ("Revoked" if kind == "Revoked" else "")
        + route,
        (
            *append,
            "replacement_channel_id",
            "1" if outcome == "Ambiguous" else "0",
            "replayOutcome",
        ),
    )
    if outcome == "Delivered":
        yield "AuthorizeLiveContextAppendDeliveredReplay" + route, append


def specialize(branch, name, values):
    """Restrict a checked disjunct to one label, retaining its domain checks."""
    if name == "Initialize":
        require(branch == "Checked_Initialize", name)
        return branch
    binder = re.compile(r"\\E (\w+) \\in (\w+|0\.\.2|" + re.escape(SENTINEL) + r") : ")
    args = [m[1] for m in binder.finditer(branch)]
    # The compiler substitutes trailing booleans forced true by a guard.
    fixed = values[len(args) :]
    require(all(literal == "TRUE" for literal in fixed), name)
    require(branch.endswith(f" : Checked_{name}({', '.join([*args, *fixed])})"), name)
    labels = dict(zip(args, values[: len(args)], strict=True))

    def restrict(m):
        arg, domain = m.groups()
        if arg == "replacement_channel_id":
            require(domain == SENTINEL and labels[arg] == arg, name)
            # The extended run uses the full generated binder. The negative
            # control restricts just this field to the legacy nonempty values.
            return rf'\E {arg} \in (IF replayProfile = "legacy-domain" THEN StringValues ELSE {domain}) : '
        return rf"\E {arg} \in ({{{labels[arg]}}} \cap {domain}) : "

    return binder.sub(restrict, branch)


def check_replay_frame(model, payload):
    """Each generated replay must preserve phase and all 520 other payload fields."""
    for route in STEPS:
        action = "AuthorizeLiveContextAppendDeliveredReplay" + route
        (body,) = re.findall(
            rf"^{action}\([^\n]*\) ==\n((?:    .*\n)+)", model, re.MULTILINE
        )
        lines = body.splitlines()
        require(lines[0] == f'    /\\ phase = "{route}"', f"{action} source")
        require(
            lines[-3:-1]
            == [
                f'    /\\ phase\' = "{route}"',
                "    /\\ model_step_count' = model_step_count + 1",
            ],
            f"{action} writes",
        )
        match = re.fullmatch(r"    /\\ (UnchangedFrame_\w+)", lines[-1])
        require(match, f"{action} frame")
        (fields,) = re.findall(
            rf"^{match[1]} == UNCHANGED << (.*) >>$", model, re.MULTILINE
        )
        require(
            sorted(fields.split(", ")) == sorted(set(payload) - {"phase"}),
            f"{action} frame fields",
        )


def module(model, companion):
    branches = companion.split("\nExclusivityNext ==\n")[1].split("\n\n", 1)[0]
    actions = {}
    for line in branches.splitlines():
        if line.strip().endswith("ExclusivityTerminalStutter"):
            continue
        name = line.split("Checked_")[1].split("(")[0]
        require(name not in actions, name)
        actions[name] = line.removeprefix(r"    \/ ")
    require(len(actions) == 3287, "checked action count")
    # Both generated Next relations must retain identical label domains.
    source = model.split("\nNext ==\n")[1].split("\n\n", 1)[0].splitlines()
    branches = {line.removeprefix(r"    \/ ") for line in source}
    paths = []
    targets = {name for name, branch in actions.items() if SENTINEL in branch}
    require(len(targets) == 21, "resolution domain census")
    seen = set()
    for route, kind, observation in CASES:
        resolution = resolution_step(route, kind)
        path = list(trace(route, kind, observation))
        replay = kind == "Append" and observation == "Delivered"
        require(len(path) == resolution + replay, route)
        target = path[resolution - 1][0]
        require(target in targets, target)
        seen.add(target)
        if replay:
            require(target == "ResolveLiveContextAppendDelivered" + route, "delivery")
            require(
                path[-1][0] == "AuthorizeLiveContextAppendDeliveredReplay" + route,
                "replay",
            )
        for n, (name, values) in enumerate(path):
            branch = actions[name]
            require(
                branch.replace("Checked_", "", 1) in branches,
                f"model mismatch: {name}",
            )
            action = specialize(branch, name, values)
            paths.append(
                rf'    \/ replayRoute = "{route}" /\ replayKind = "{kind}" /\ '
                rf'replayOutcome = "{observation}" /\ model_step_count = {n} /\ {action}'
            )
    require(seen == targets, f"unwitnessed resolutions: {targets - seen}")
    prefix = r"DeepStateConstraint == /\ model_step_count <= 8 /\ "
    (sizes,) = (
        s.removeprefix(prefix) for s in model.splitlines() if s.startswith(prefix)
    )
    require(sizes and "model_step_count" not in sizes, "size constraints")
    (fields,) = (
        line.removeprefix("VARIABLES ")
        for line in model.splitlines()
        if line.startswith("VARIABLES ")
    )
    payload = fields.split(", ")
    require(len(set(payload)) == len(payload) == 522, "state variables")
    payload.remove("model_step_count")
    check_replay_frame(model, payload)
    return Template(TEMPLATE.read_text()).substitute(
        paths="\n".join(paths), sizes=sizes, payload=", ".join(payload)
    )


def configuration(config):
    require(config.startswith("SPECIFICATION ExclusivitySpec\n"), "spec")
    require(config.endswith("CONSTRAINTS\n  DeepStateConstraint\n"), "constraint")
    return config.replace(
        "SPECIFICATION ExclusivitySpec", "SPECIFICATION ReplaySpec"
    ).replace(
        "CONSTRAINTS\n  DeepStateConstraint\n",
        "  ReplaySizes\n  ReplayEvidence\nPROPERTY ReplayIdempotent\nCONSTRAINTS\n  ReplayBound\n",
    )


def evidence(output):
    """Require the exact step census including the outgoing horizon boundary."""
    require(
        "Model checking completed. No error has been found." in output, "TLC incomplete"
    )
    expected = set()
    for route, kind, observation in CASES:
        resolution = resolution_step(route, kind)
        last = resolution + (kind == "Append" and observation == "Delivered")
        for profile, end in (
            ("original-horizon", 9),
            ("legacy-domain", last if observation == "Ambiguous" else resolution - 1),
            ("extended", last),
        ):
            for n in range(end + 1):
                expected.add(
                    f'<<"REPLAY", "{profile}", "{route}", "{kind}", "{observation}", {n}>>'
                )
    seen = [line for line in output.splitlines() if line.startswith('<<"REPLAY"')]
    require(
        len(seen) == len(expected) and set(seen) == expected,
        f"step census mismatch, missing {expected - set(seen)}, extra {set(seen) - expected}",
    )
    # Each long path closes with one stutter. The outgoing steps
    # beyond the short bound are checked but never placed on the queue.
    count = len(expected)
    cases = len(CASES)
    # Revoked resolution ignores the replacement, producing one successor
    # twice in the legacy domain and three times in the extended domain.
    duplicates = len(STEPS) * (1 + 2)
    summary = (
        f"{count + 2 * cases + duplicates} states generated, {count - cases} distinct states found, "
        "0 states left on queue."
    )
    require(summary in output, "unexpected state count")
    return summary


def controls(output):
    """Dropping one step, including a same-count substitution, must fail."""
    marker = '<<"REPLAY", "extended", "Idle", "Append", "Delivered", 14>>'
    for substitute in ("", marker.replace("14", "13")):
        try:
            evidence(output.replace(marker, substitute))
        except ValueError as error:
            require("step census mismatch" in str(error), str(error))
        else:
            raise ValueError("accepted incomplete trace")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path)
    jar = parser.parse_args().jar.resolve()
    base.pinned(jar, base.JAR)
    model, companion, config = (
        base.pinned(base.ROOT / file, digest).decode()
        for file, digest in base.PINS.items()
    )
    text = module(model, companion)
    cfg = configuration(config)
    with tempfile.TemporaryDirectory(prefix="replay-") as tmp:
        path = Path(tmp)
        for file, contents in (
            ("model.tla", model),
            ("exclusivity.tla", companion),
            ("Replay.tla", text),
            ("Replay.cfg", cfg),
        ):
            (path / file).write_text(contents)
        result = subprocess.run(
            [
                "java",
                f"-Djava.io.tmpdir={path}",
                "-XX:ActiveProcessorCount=8",
                "-XX:+UseParallelGC",
                "-Xss512m",
                "-Xmx17g",
                "-cp",
                str(jar),
                "tlc2.TLC",
                "-workers",
                "1",
                "-noGenerateSpecTE",
                "Replay.tla",
            ],
            cwd=path,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=180,
            check=False,
        )
    if result.returncode:
        # TLC can print hundreds of fields after the first diagnostic.
        start = result.stdout.find("Error:")
        raise ValueError(
            result.stdout[start : start + 3200] if start >= 0 else result.stdout[-3200:]
        )
    summary = evidence(result.stdout)
    controls(result.stdout)
    print(
        json.dumps(
            {
                "source": base.PINS,
                "tlc": base.JAR,
                "module_sha256": hashlib.sha256(text.encode()).hexdigest(),
                "config_sha256": hashlib.sha256(cfg.encode()).hexdigest(),
                "states": summary,
                "idempotence": "all 521 non-clock variables and ambiguity flag unchanged",
                "census_mutations_rejected": 2,
                "original_horizon_last_outgoing_step": 9,
                "focused_resolution_steps": {
                    kind: {route: resolution_step(route, kind) for route in STEPS}
                    for kind in OFFSETS
                },
                "focused_replay_step": {route: n + 1 for route, n in STEPS.items()},
                "outcomes": OUTCOMES,
                "paths": {
                    "/".join(case): [name for name, _ in trace(*case)] for case in CASES
                },
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
