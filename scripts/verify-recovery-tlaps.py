#!/usr/bin/env python3
"""Check safety and transition exclusivity in the generated Meerkat model with TLAPS."""

import argparse
import itertools
import re
import runpy
import shutil
import subprocess
import tempfile
from collections import defaultdict
from pathlib import Path
from string import Template
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
base = SimpleNamespace(**runpy.run_path(str(HERE / "verify-recovery-label-classes.py")))
require = base.require
TEMPLATE = HERE.parent / "proofs/recovery/tlaps/Recovery.tla.in"
MAPS = ("input_phases", "input_run_associations")
INVARIANT = "staged_inputs_have_run_association"
RUN_GUARD = '(IF (arg_phase # "Staged") THEN TRUE ELSE (run_id # None))'
FAMILY = "NormalizeRecoveredInput"


def next_arms(source, operator):
    """Require every disjunct to call one action, ignoring phase filters and binders."""
    _, marker, body = source.partition(f"\n{operator} ==\n")
    require(marker, f"missing {operator}")
    arms = {}
    for line in body.split("\n\n", 1)[0].splitlines():
        match = re.fullmatch(
            r'    \\/ (?:\(phase = "\w+"(?: \\/ phase = "\w+")*\) /\\ )?'
            r"(?:\\E \w+ \\in [\w.]+ : "
            r'|\\E replacement_channel_id \\in \(StringValues \\cup \{""\}\) : )*'
            r"(\w+)(?:\(([^()]*)\))?",
            line,
        )
        require(match and match[1] not in arms, f"unexpected {operator} arm {line}")
        arms[match[1]] = line
    require(len(arms) == 3288, f"unexpected {operator} cardinality")
    return arms


def definitions(source):
    """Index multiline operators with the pinned generator's indentation."""
    result = {}
    for name, params, body in re.findall(
        r"^(\w+)(?:\(([^)]*)\))? ==\n((?:    .*\n)+)", source, re.MULTILINE
    ):
        require(name not in result, f"duplicate {name}")
        result[name] = (params, body.splitlines())
    return result


def conjunction(lines):
    require(
        all(line.startswith("    /\\ ") for line in lines), "unexpected conjunction"
    )
    return [line[7:] for line in lines]


def project(model, actions, arms):
    frames = {
        name: set(fields.split(", "))
        for name, fields in re.findall(
            r"^(UnchangedFrame_\w+) == UNCHANGED << (.+) >>$", model, re.MULTILINE
        )
    }
    require("Spec == Init /\\ [][Next]_vars" in model.splitlines(), "unexpected Spec")
    (fields,) = re.findall(r"^vars == << (.+) >>$", model, re.MULTILINE)
    frames["UNCHANGED vars"] = set(fields.split(", "))
    require(set(MAPS) <= frames["UNCHANGED vars"], "stutter misses a map")

    groups = defaultdict(list)
    for name in arms:
        params, lines = actions[name]
        terms = conjunction(lines)
        (frame,) = [frames[t] for t in terms if t in frames]
        keep = []
        if name.startswith("RecoverInputLifecycle"):
            require(terms.count(RUN_GUARD) == 1, f"missing run guard in {name}")
            keep.append(RUN_GUARD)
        for field in MAPS:
            writes = [t for t in terms if t.startswith(f"{field}' = ")]
            require(
                len(writes) + (field in frame) == 1,
                f"write/frame mismatch {name} {field}",
            )
            keep.append(writes[0] if writes else f"UNCHANGED {field}")

        # Quantifying the action parameters without domain constraints widens
        # the relation, including arms specialized to constant actual arguments.
        words = set(re.findall(r"\b\w+\b", " ".join(keep)))
        bound = tuple(sorted(words.intersection(params.split(", "))))
        groups[bound, tuple(keep)].append(name)
    require(len(groups) == 14, "inspect changed projection")
    return groups


def action_body(params, terms):
    prefix = "    \\E " + ", ".join(params) + " :\n" if params else ""
    return prefix + "\n".join("        /\\ " + term for term in terms)


def siblings(actions, arms, companion, family, phase_count):
    checked = next_arms(companion, "ExclusivityNext")
    wrappers = definitions(companion)
    phases = defaultdict(list)
    (arguments,) = {actions[name][0] for name in arms if name.startswith(family)}
    guards_text = []
    for name, line in arms.items():
        if not name.startswith(family):
            continue
        require(
            checked["Checked_" + name] == line.replace(name, "Checked_" + name),
            f"binder mismatch {name}",
        )
        _, body = actions[name]
        guard = "GuardEnabled_" + name
        inputs, lines = wrappers[guard]
        # The original and checked steps must share the same guard prefix.
        require(
            body[: len(lines)] == lines
            and body[len(lines)].startswith("    /\\ phase' = "),
            f"guard mismatch {name}",
        )
        source = re.fullmatch(r'    /\\ phase = "(\w+)"', lines[0])[1]
        phases[source].append(f"{guard}({inputs})")
        guards_text.append(f"{guard}({inputs}) ==\n" + "\n".join(lines))
    require(len(phases) == phase_count, "unexpected source phases")
    for phase, guards in phases.items():
        require(len(guards) == 8, f"unexpected siblings {phase}")
        for guard in guards:
            name = guard.split("(")[0].removeprefix("GuardEnabled_")
            params, lines = wrappers["Checked_" + name]
            others = " \\/ ".join(f"({g})" for g in guards if g != guard)
            require(
                params == actions[name][0]
                and lines
                == [
                    f"    /\\ {guard}",
                    f"    /\\ IF ({others})",
                    "       THEN /\\ ambiguous_transition' = TRUE",
                    "            /\\ UNCHANGED vars",
                    f"       ELSE /\\ {name}({params})",
                    "            /\\ ambiguous_transition' = FALSE",
                ],
                f"checked ambiguity branch mismatch {name}",
            )
    return arguments, phases, guards_text


def normalization(actions, arms, companion):
    arguments, phases, proofs = siblings(actions, arms, companion, FAMILY, 6)
    for phase, guards in phases.items():
        proofs.append(f"THEOREM Disjoint{phase} == \\A {arguments} :")
        for left, right in itertools.combinations(guards, 2):
            proofs.append(f"    /\\ ~({left} /\\ {right})")
        proofs.append("  BY SMT DEF " + ", ".join(g.split("(")[0] for g in guards))
    return "\n".join(proofs)


def append_proof(model, actions, arms, companion):
    """Prove all sibling exclusions, including delivered replay, for arbitrary states."""
    family = "AuthorizeLiveContextAppend"
    params, phases, lines = siblings(actions, arms, companion, family, 3)
    require(set(phases) == {"Attached", "Running", "Idle"}, "append phases changed")
    for name, arm in arms.items():
        if name.startswith(family):
            require(r"\E previous_cursor \in 0..2 :" in arm, "inspect cursor type")
    definitions = "\n".join(lines)
    # TLAPS 1.5.0's SMT backend cannot discharge guards with an empty string
    # literal here. Generalize the six comparisons to ONE arbitrary constant.
    # Setting it to "" recovers every original guard at once.
    require(
        definitions.count('""') == 6 and "emptyId" not in definitions,
        "inspect ID comparisons",
    )
    definitions = definitions.replace('""', "emptyId")
    (fields,) = re.findall(r"^VARIABLES (.*)$", model, re.MULTILINE)
    used = set(re.findall(r"\b\w+\b", definitions))
    variables = [field for field in fields.split(", ") if field in used]
    helpers = [x for x in model.splitlines() if x.startswith(("None ==", "Some("))]
    require(len(helpers) == 2, "option helper drift")
    result = [
        "---- MODULE AppendGuards ----",
        "EXTENDS Integers, TLAPS",
        *helpers,
        "VARIABLES " + ", ".join(variables),
        "CONSTANTS emptyId, " + params,
        definitions,
    ]
    for phase, group in phases.items():
        for index, (left, right) in enumerate(itertools.combinations(group, 2)):
            require(
                all(g.endswith(f"({params})") for g in (left, right)),
                "append argument drift",
            )
            names = ", ".join(g.split("(")[0] for g in (left, right))
            result += [
                f"THEOREM Disjoint{phase}Pair{index} ==",
                rf"    (previous_cursor \in Nat) => ~({left} /\ {right})",
                f"  BY SMT DEF {names}, Some, None",
                "",
            ]
    return "\n".join(result + ["====", ""])


def render():
    model = base.pinned(base.ROOT / "model.tla", base.PINS["model.tla"]).decode()
    actions = definitions(model)
    arms = next_arms(model, "Next")
    groups = project(model, actions, arms)
    helpers = [
        line
        for line in model.splitlines()
        if line.startswith(
            ("None ==", "Some(", "MapSet(", "MapRemove(", INVARIANT + " ==")
        )
    ]
    require(len(helpers) == 5, "unexpected helper definitions")
    initial = [
        line
        for line in actions["Init"][1]
        if line.startswith(tuple(f"    /\\ {field} = " for field in MAPS))
    ]
    require(len(initial) == 2, "missing initial map")
    clauses = []
    names = []
    steps = []
    guardless = []
    for (bound, terms), members in groups.items():
        name = "Projected" + members[0]
        step = "Preserves" + members[0]
        names.append(name)
        steps.append(step)
        if RUN_GUARD in terms:
            require(len(members) == 5, "unexpected recovery actions")
            guardless.append(action_body(bound, terms[1:]))
        clauses.append(
            f"\\* {len(members)} source disjunct(s) represented by {members[0]}\n"
            f"{name} ==\n{action_body(bound, terms)}\n"
            f"THEOREM {step} == {INVARIANT} /\\ {name} => {INVARIANT}'\n"
            f"  BY SMT DEF {INVARIANT}, {name}, MapSet, MapRemove\n"
        )
    (control,) = guardless
    companion = base.pinned(
        base.ROOT / "exclusivity.tla", base.PINS["exclusivity.tla"]
    ).decode()
    recovery = Template(TEMPLATE.read_text()).substitute(
        definitions="\n".join(helpers),
        initial="\n".join(initial),
        actions="\n".join(clauses),
        next="\n    \\/ ".join(names),
        steps=",\n     ".join(steps),
        guardless=control,
        normalization=normalization(actions, arms, companion),
    )

    return recovery, append_proof(model, actions, arms, companion)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tlapm", default="tlapm", help="TLAPS 1.5.0 executable")
    parser.add_argument(
        "--emit", type=Path, help="also save the generated module for review"
    )
    parser.add_argument(
        "--emit-append", type=Path, help="also save the append guards module"
    )
    args = parser.parse_args()
    executable = shutil.which(args.tlapm)
    if not executable:
        parser.error("TLAPS 1.5.0 is required, pass --tlapm /path/to/tlapm")
    tlapm = Path(executable).resolve()
    version = subprocess.check_output([tlapm, "--version"], text=True).strip()
    require(version == "1.5.0", f"unreviewed TLAPS version {version}")
    recovery, append = render()
    for name, module, output, expected in (
        ("Recovery", recovery, args.emit, 63),
        ("AppendGuards", append, args.emit_append, 168),
    ):
        if output:
            with output.open("x") as f:
                f.write(module)
        check_module(tlapm, name, module, expected)
        print(f"TLAPS {version} proved all {expected} obligations in {name}.tla")
    print("Staged run association across 14 projections of 3,288 Next arms")
    print(
        "Guardless counterexample, 168 normalization and 84 append pair exclusions proved"
    )


def check_module(tlapm, name, module, expected):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / f"{name}.tla"
        path.write_text(module)
        result = subprocess.run(
            [tlapm, "--nofp", "--threads", "8", "-k", str(path)],
            cwd=directory,
            check=False,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        # TLAPS also reports zero obligations in the imported TLAPS module.
        # Require the full proof count in each proof, even on exit code zero.
        success = result.stdout.rstrip().endswith(
            f"[INFO]: All {expected} obligations proved."
        )
        if result.returncode or not success:
            print(result.stdout, end="")
            result.check_returncode()
            raise ValueError(f"incomplete {name} proof")


if __name__ == "__main__":
    main()
