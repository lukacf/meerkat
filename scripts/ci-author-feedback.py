#!/usr/bin/env python3
"""Advisory review hints from two Git trees. Never selects or runs a test.

Compare the ordinary change to its parent. For release preparation use the
last published tree as --base so changes already on main remain visible.
"""
import argparse
import re
import subprocess

GENERATED = "crates/meerkat-machine-kernels/src/generated/"
MOB = GENERATED + "mob.rs"
OCCURRENCE = GENERATED + "occurrence_lifecycle.rs"
OWNER = "crates/meerkat-machine-schema/tests/mob_machine_operation_owner_facts.rs"
RUNTIME = "crates/meerkat-mob/src/runtime/tests.rs"
HOST = "crates/meerkat-mob-mcp/src/schedule_host.rs"
SIBLINGS = "crates/meerkat-mob-mcp/src/tests/"


def git(*args):
    return subprocess.check_output(["git", *args], encoding="utf-8")


def tree(ref):
    return git("rev-parse", "--verify", "--end-of-options", ref + "^{tree}").strip()


def read(rev, path):
    return git("cat-file", "blob", f"{rev}:{path}")


def variants(source, kind):
    body, = re.findall(rf"^pub enum {kind} \{{\n(.*?)^\}}$", source, re.M | re.S)
    rows = [row for row in body.splitlines() if not row.strip().startswith("///")]
    names = re.findall(r"^    (\w+),$", body, re.M)
    if not names or len(names) != len(rows) or len(names) != len(set(names)):
        raise ValueError(f"unrecognized {kind} layout")
    return names


def positions(path, old, new):
    for kind in ("InputKind", "EffectKind", "TransitionId"):
        before = variants(old, kind)
        after = {name: i for i, name in enumerate(variants(new, kind))}
        shifted = [(i, name) for i, name in enumerate(before) if after.get(name) != i]
        if shifted:
            i, name = shifted[0]
            yield (f"{path} {kind} moved or removed {len(shifted)}/{len(before)} prior variants. "
                   f"First change {name} at {i} -> {after.get(name, 'missing')}. "
                   "Review meerkat-machine-codegen --test render_contracts.")


def mob_checks(head, kernel):
    # Read the existing owner's pin even on a release PR inheriting the change.
    owner = read(head, OWNER)
    name, = re.findall(r'^\s*let published_last = position\("(\w+)"\);', owner, re.M)
    index, = re.findall(r"assert_eq!\(\s*published_last,\s*(\d+),", owner)
    inputs = variants(kernel, "InputKind")
    actual = inputs.index(name) if name in inputs else "missing"
    if actual != int(index):
        yield "ordering", f"{OWNER} expects {name} at {index}, generated InputKind has {actual}."

    # A missing literal is a review hint. Only the runtime test exercises the evaluator.
    state, = re.findall(r"^pub struct State \{\n(.*?)^\}$", kernel, re.M | re.S)
    fields = set(re.findall(r"^    pub (\w+):", state, re.M)) - {"phase"}
    evaluator, = re.findall(r"^fn mob_runtime_parity_field_value\(.*?^\}", read(head, RUNTIME), re.M | re.S)
    if not fields:
        raise ValueError("unrecognized generated State")
    absent = fields - set(re.findall(r'"(\w+)"', evaluator))
    if absent:
        yield "parity", (f"{RUNTIME} check test_mob_runtime_parity_field_evaluator_covers_formal_state_fields. "
               "No evaluator literal for " + ", ".join(sorted(absent)))


def delivery_checks(base, head):
    # Search deletions, not the surviving file. A second path may still emit
    # the same message. A move or a refactor can also trigger this advice.
    diff = git("diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U0", base, head, "--", HOST)
    removed = re.findall(r'^-[^\n"]*"([^"\n]+)"', diff, re.M)
    if not removed:
        return
    for path in git("ls-tree", "--name-only", "-r", head, "--", SIBLINGS).splitlines():
        if not re.fullmatch(re.escape(SIBLINGS) + r"[\w/]+\.rs", path):
            continue
        text = read(head, path)
        for test in re.finditer(r"^(?:async )?fn (\w+)\(\) \{.*?^\}", text, re.M | re.S):
            for literal in re.findall(r'\.contains\(\s*"([^"\n]+)"', test[0]):
                if any(literal in line for line in removed):
                    yield (f"{HOST} removed text checked by {path} {test[1]}. "
                           "Review this case in meerkat-mob-mcp --lib.")
                    break


def inspect(base, head, preview=False):
    paths = set(git("diff", "--name-only", "--no-renames", base, head).splitlines())
    if HOST in paths:
        for message in delivery_checks(base, head):
            yield "delivery", message
    for path in (MOB, OCCURRENCE):
        if path in paths:
            for message in positions(path, read(base, path), read(head, path)):
                yield "ordering", message
    if preview or paths & {MOB, OWNER, RUNTIME}:
        yield from mob_checks(head, read(head, MOB))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--head", default="HEAD")
    parser.add_argument("--preview", action="store_true", help="also inspect inherited Mob assertions")
    parser.add_argument("--annotate", action="store_true", help="emit fixed GitHub Actions warnings")
    args = parser.parse_args()
    base, head = tree(args.base), tree(args.head)
    print(f"Author feedback on {head} against {base}")
    alerts = set()
    for key, message in inspect(base, head, args.preview):
        alerts.add(key)
        print(message)
    if args.annotate:
        warnings = {
            "delivery": ("Schedule delivery", "Removed diagnostic referenced by a sibling test."),
            "ordering": ("Published positions", "Generated positions changed or disagree with an owner assertion."),
            "parity": ("Runtime parity", "Review generated fields against the runtime evaluator."),
        }
        for key in sorted(alerts):
            title, message = warnings[key]
            print(f"::warning title={title}::{message} See Generation ratchets.")


if __name__ == "__main__":
    main()
