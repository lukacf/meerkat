#!/usr/bin/env python3
"""Witness delivered append replay on three checked Meerkat paths.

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
STEPS = {"Attached": 12, "Running": 13, "Idle": 14}


def trace(route):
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
    yield (
        "ResolveLiveContextAppendDelivered" + route,
        (*append, "replacement_channel_id", "0", '"Delivered"'),
    )
    yield "AuthorizeLiveContextAppendDeliveredReplay" + route, append


def specialize(branch, name, values):
    """Restrict a checked disjunct to one label, retaining its domain checks."""
    if name == "Initialize":
        require(branch == "Checked_Initialize", name)
        return branch
    binder = re.compile(r"\\E (\w+) \\in (\w+|0\.\.2) : ")
    args = [m[1] for m in binder.finditer(branch)]
    require(branch.endswith(f" : Checked_{name}({', '.join(args)})"), name)
    labels = dict(zip(args, values, strict=True))

    def restrict(m):
        arg, domain = m.groups()
        if arg == "replacement_channel_id":
            require(name.startswith("ResolveLiveContextAppendDelivered"), name)
            require(domain == "StringValues" and labels[arg] == arg, name)
            return r"\E replacement_channel_id \in ReplayReplacements : "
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
    require(len(actions) == 3278, "checked action count")
    paths = []
    for route, length in STEPS.items():
        path = list(trace(route))
        require(len(path) == length, route)
        require(path[-2][0] == "ResolveLiveContextAppendDelivered" + route, "delivery")
        require(
            path[-1][0] == "AuthorizeLiveContextAppendDeliveredReplay" + route, "replay"
        )
        for n, (name, values) in enumerate(path):
            action = specialize(actions[name], name, values)
            paths.append(
                rf'    \/ replayRoute = "{route}" /\ model_step_count = {n} /\ {action}'
            )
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
    for route, last in STEPS.items():
        for profile, end in (
            ("original-horizon", 9),
            ("original-domain", last - 2),
            ("extended", last),
        ):
            for n in range(end + 1):
                expected.add(f'<<"REPLAY", "{profile}", "{route}", {n}>>')
    seen = [line for line in output.splitlines() if line.startswith('<<"REPLAY"')]
    require(
        len(seen) == len(expected) and set(seen) == expected,
        f"step census mismatch, missing {expected - set(seen)}, extra {set(seen) - expected}",
    )
    # Each long path closes with one stutter. The three outgoing steps
    # beyond the short bound are checked but never placed on the queue.
    count = len(expected)
    summary = (
        f"{count + 6} states generated, {count - 3} distinct states found, "
        "0 states left on queue."
    )
    require(summary in output, "unexpected state count")
    return summary


def controls(output):
    """Dropping one step, including a same-count substitution, must fail."""
    marker = '<<"REPLAY", "extended", "Idle", 14>>'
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
    require(result.returncode == 0, result.stdout[-3200:])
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
                "original_domain_last_pending_step": {
                    k: n - 2 for k, n in STEPS.items()
                },
                "focused_replay_step": STEPS,
                "paths": {route: [name for name, _ in trace(route)] for route in STEPS},
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
