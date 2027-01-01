#!/usr/bin/env bash
# One complete search plus independent defects in the observations and handoff.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
runtime="$root/../meerkat_machine"
witness="$root/../work_attention_continuity_witness"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$runtime/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/attention-retry.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/attention_retry_joint.tla" "$runtime/model.tla" "$work/"
cd "$work"
python3 - "$root" "$witness" "$runtime" <<'PY'
from pathlib import Path
import re
import sys

attention, witness, runtime = map(Path, sys.argv[1:])
# Use each generated model and its CI invariant list. Compose with disjoint
# state and omit the three standalone Next relations and CI depth filters.
cfg = (runtime / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
cfg = cfg.replace("SPECIFICATION Spec", "SPECIFICATION JointSpec")
fixture = ["---- MODULE AttentionRetryFixture ----", "EXTENDS model"]
for path, module, alias in [(attention, "Attention", "A"), (witness, "Witness", "W")]:
    source = (path / "model.tla").read_text()
    header = "---- MODULE model ----"
    if not source.startswith(header):
        sys.exit("expected generated module: " + module)
    Path(module + ".tla").write_text(source.replace(header, "---- MODULE " + module + " ----", 1))
    constants, invariants = (path / "ci.cfg").read_text().split("CONSTANTS\n")[1].split("INVARIANTS\n")
    invariants = invariants.split("CONSTRAINTS\n")[0].split()
    for name in ("NatValues", "BooleanValues"):
        line, = re.findall(r"^  " + name + r" = .+\n", constants, re.M)
        if line not in cfg:
            sys.exit("incompatible shared constant: " + name)
        constants = constants.replace(line, "")
    cfg = cfg.replace("INVARIANTS\n", constants + "INVARIANTS\n")
    fields, = re.findall(r"^VARIABLES (.+)$", source, re.M)
    fields = [dict(phase=alias+"Phase", model_step_count=alias+"Steps").get(n,n)
              for n in fields.split(", ")]
    fixture += ["VARIABLES " + ", ".join(fields),
                alias + "Vars == <<" + ", ".join(fields) + ">>",
                "CONSTANTS " + ", ".join(re.findall(r"^  (\w+) ", constants, re.M)),
                f"{alias} == INSTANCE {module} WITH phase <- {alias}Phase, model_step_count <- {alias}Steps"]
    fixture += [f"{name} == {alias}!{name}" for name in re.findall(r"<- (\w+)", constants)]
    fixture += [alias + "Invariants =="] + ["    /\\ " + alias + "!" + n for n in invariants]
    cfg += "  " + alias + "Invariants\n"

# Like occurrence_lifecycle/runtime_admission_joint, keep the generated
# transitive operator closure verbatim. The whole standalone runtime Next
# exceeds small TLC heaps during semantic analysis. Keep recursive headers
# with their own definition and reject new declaration forms or duplicates.
source = Path("model.tla").read_text()
parts = []
name = recursive = None
definitions = set()
for line in source.splitlines(keepends=True):
    match = re.match(r'^(\w+)(?:\([^)]*\))? ==', line)
    if recursive and (not match or match[1] != recursive):
        sys.exit("unpaired recursive declaration " + recursive)
    if match:
        name = match[1]
        if name in definitions:
            sys.exit("duplicate generated operator " + name)
        definitions.add(name)
        recursive = None
    elif match := re.fullmatch(r'RECURSIVE (\w+)\(_(?:, _)*\)\n', line):
        name = recursive = match[1]
    elif line.startswith(('----', 'EXTENDS ', 'CONSTANTS ', 'VARIABLES ', '====')):
        name = None
    elif line.startswith('THEOREM Spec => '):
        name = 'Spec'
    elif line.strip() and not line.startswith((' ', '\\*')):
        sys.exit("unexpected generated declaration " + line[:80])
    parts.append((name, line))
if recursive:
    sys.exit("incomplete recursive declaration " + recursive)

def tokens(text):
    return set(re.findall(r'\b\w+\b', text))

needed = tokens(Path("attention_retry_joint.tla").read_text() + cfg.split("CONSTANTS\n")[1])
needed.update([None, "Init", "vars"])
while True:
    count = len(needed)
    for name, line in parts:
        if name in needed:
            needed.update(tokens(line))
    if count == len(needed):
        break
Path("model.tla").write_text(''.join(line for name, line in parts if name in needed))

# TLC cannot bind the primed fields by evaluating the whole predicate Init'.
# Require constant RHSs before lifting each assignment. The safety check
# independently evaluates generated Init after each cold reset.
init, = re.findall(r"^Init ==\n([\s\S]*?)\n\n", source, re.M)
names, = re.findall(r"^VARIABLES (.+)$", source, re.M)
if 'None == [tag |-> "none", value |-> "none"]' not in source.splitlines():
    sys.exit("unexpected runtime None")
fresh = []
for name, line in zip(names.split(", "), init.splitlines(), strict=True):
    prefix = "    /\\ " + name
    rhs = line.removeprefix(prefix + " = ")
    if not line.startswith(prefix + " = ") or not re.fullmatch(r'None|TRUE|FALSE|\d+|"[\w]+"|\{\}|\[x \\in \{\} \|-> None\]|'
                        r'\[__meerkat_enum_variant_\w+ \|-> TRUE, tag \|-> "\w+"\]', rhs):
        sys.exit("unexpected runtime initial assignment: " + line)
    fresh.append(prefix + "' = " + rhs)
fixture += ["FreshRuntime ==", *fresh, "===="]
Path("AttentionRetryFixture.tla").write_text("\n".join(fixture) + "\n")
Path("base.cfg").write_text(cfg + """  SameHistory
  RetainedOnly
  ConfirmedStart
  ColdStart
  NoRetarget
  NoBorrowedApproval
  OneInput
  ReplayIsExact
  Reachability
CHECK_DEADLOCK FALSE
""")
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss256m${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi

run_case() {
  local name="$1" expected="$2" rc=0 mark
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >>"$name.cfg"
  tlc_run_capped attention_retry_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" attention_retry_joint.tla || rc=$?
  if [[ "$rc" == 0 && -z "$expected" ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete state graph' "$name.log"
    for mark in Confirmed Repaired Missed LostReply Readers Fresh Retained OtherSession Memory Legacy Unreadable Moved Absent \
                ReplacedPending ReplacedAtDoor ReopenedAtDoor; do
      if ! grep -Fxq "\"Reached$mark\"" "$name.log"; then
        echo "error: attention_retry_joint did not reach $mark" >&2
        exit 1
      fi
      echo "attention_retry_joint reached $mark"
    done
    return
  fi
  if [[ "$rc" == 12 && -n "$expected" ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "attention_retry_joint $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -20 "$name.log" >&2
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}
run_case safety ""
run_case sessionOnly SameHistory
run_case storePresent RetainedOnly
run_case bypassWitness ConfirmedStart
run_case newKey OneInput
run_case wrongReceipt ReplayIsExact
run_case followWake NoRetarget
run_case carryApproval NoBorrowedApproval
