#!/usr/bin/env bash
# Compose the checked-in generated models. The search has no witness script.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/flow-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/flow_joint.tla" "$root/../mob_machine/model.tla" "$work/"
cd "$work"

# Keep every generated action and local invariant. Rename the two Work
# modules at import and give each its own variables and step counter.
python3 - "$root" <<'PY'
from pathlib import Path
import re
import sys

execution = Path(sys.argv[1])
mob = execution.parent / "mob_machine"
cfg = (mob / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
cfg = cfg.replace("SPECIFICATION Spec", "SPECIFICATION JointSpec")
for key, domain in [("RunId", '{"original", "other"}'),
                    ("StepId", '{"step"}'), ("String", '{"alpha"}')]:
    old = f"  {key}Values = {{}}\n"
    if cfg.count(old) != 1:
        sys.exit("unexpected Mob domain for " + key)
    cfg = cfg.replace(old, f"  {key}Values = {domain}\n")
lines = ["---- MODULE FlowFixture ----", "EXTENDS model"]
for path, name, label, prefix in [
        (execution, "Execution", "E", "attempt"),
        (execution.parent / "work_graph_lifecycle", "Item", "G", "item")]:
    source = (path / "model.tla").read_text()
    header = "---- MODULE model ----"
    if not source.startswith(header):
        sys.exit("unexpected generated module for " + name)
    Path(name + ".tla").write_text(source.replace(header, f"---- MODULE {name} ----", 1))
    names, = re.findall(r"^VARIABLES (.+)$", source, re.M)
    names = names.split(", ")
    constants, checks = (path / "ci.cfg").read_text().split("CONSTANTS\n")[1].split("INVARIANTS\n")
    for key in ("BooleanValues", "NatValues", "StringValues"):
        shared = re.findall(r"^  " + key + r" = .+\n", constants, re.M)
        for declaration in shared:
            if declaration not in cfg:
                sys.exit("incompatible shared constant " + key)
            constants = constants.replace(declaration, "")
    constants = constants.replace("WorkOwnerKeyValuesCi", "WorkOwnerKeyValuesDeep")
    cfg = cfg.replace("INVARIANTS\n", constants + "INVARIANTS\n")
    lines.append("CONSTANTS " + ", ".join(re.findall(r"^  (\w+) ", constants, re.M)))
    lines.append("VARIABLES " + ", ".join(prefix + "_" + n for n in names))
    lines.append(f"{label} == INSTANCE {name} WITH " +
                 ", ".join(f"{n} <- {prefix}_{n}" for n in names))
    lines.append(f"{prefix} == <<" + ", ".join(prefix + "_" + n for n in names) + ">>")
    for alias in re.findall(r"<- (\w+)", constants):
        lines.append(f"{alias} == {label}!{alias}")
    lines.append(name + "Invariants ==")
    lines.extend("    /\\ " + label + "!" + inv
                 for inv in checks.split("CONSTRAINTS\n")[0].split())
    cfg += "  " + name + "Invariants\n"
Path("FlowFixture.tla").write_text("\n".join(lines + ["====", ""]))
Path("base.cfg").write_text(cfg + """  BoundAttempt
  OneRealizer
  FailureFenced
  ExactFailure
  ExactRun
  RecoveryEnabled
  ExactEvidence
  FreshClose
  GraphOwnsClosure
  Reachability
CHECK_DEADLOCK FALSE
""")
PY

export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$work ${JAVA_TOOL_OPTIONS:-}"
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss128m${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi
run_case() {
  local name="$1" expected="$2" rc=0 witness
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >> "$name.cfg"
  tlc_run_capped flow_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" flow_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete' "$name.log"
    for witness in Unavailable ForeignFailure ForeignRun MissingRun StaleAbandon Fenced \
                   RecoveredFailure LateRun ReplacedAfterEvidence ReplacedBeforeAbandon \
                   FreshRetry PolicyRefusal IndependentClose RecoveredClosure \
                   FenceWon PendingFailure Compensating Compensated PersistedLate; do
      if ! grep -Fxq "\"Reached$witness\"" "$name.log"; then
        echo "error: flow_joint did not reach $witness" >&2
        exit 1
      fi
      echo "flow_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "flow_joint $name reached $expected"
    return
  fi
  grep -A15 -m1 '^Error:' "$name.log" >&2 || tail -30 "$name.log" >&2
  tail -25 "$name.log" >&2
  grep -E '^State | (attempt_phase|item_phase|ledger|sample|crash) = ' "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}
run_case safety ""
run_case secondBegin OneRealizer
run_case staleAbandon ExactFailure
run_case missingMeansFailed ExactFailure
run_case foreignFailure ExactFailure
run_case omitRecovery RecoveryEnabled
run_case otherRun ExactRun
run_case missingRun ExactRun
run_case otherEvidence ExactEvidence
run_case staleClose FreshClose
run_case bypassPolicy GraphOwnsClosure
run_case dispatchAbandoned FailureFenced
run_case dropRunFailure RecoveryEnabled
run_case preferRun ExactFailure
