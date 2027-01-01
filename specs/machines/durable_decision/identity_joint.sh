#!/usr/bin/env bash
# Full bounded search with mandatory reachability marks and mutant controls.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
mob="$root/../mob_machine"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/identity-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/identity_joint.tla" "$mob/model.tla" "$work/"
cd "$work"

# Compose both generated models with disjoint state and all their local
# invariants. The mob starts afresh on a crash. Derive its reset action
# from Init so a new generated field cannot be missed during recovery.
python3 - "$root" "$mob" <<'PY'
from pathlib import Path
import re
import sys

decision, mob = map(Path, sys.argv[1:])
source = (decision / "model.tla").read_text()
header = "---- MODULE model ----"
if not source.startswith(header):
    sys.exit("expected generated decision module")
Path("Decision.tla").write_text(source.replace(header, "---- MODULE Decision ----", 1))
cfg = (mob / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
cfg = cfg.replace("SPECIFICATION Spec", "SPECIFICATION JointSpec")
cfg = cfg.replace("  AgentIdentityValues = {}", '  AgentIdentityValues = {"agentidentity_1"}')
cfg = cfg.replace("  StringValues = {}", '  StringValues = {"alpha"}')
dcfg = (decision / "ci.cfg").read_text()
constants, invariants = dcfg.split("CONSTANTS\n")[1].split("INVARIANTS\n")
invariants = invariants.split("CONSTRAINTS\n")[0].split()
for name in ("BooleanValues", "NatValues", "StringValues"):
    declaration, = re.findall(r"^  " + name + r" = .+\n", constants, re.M)
    if declaration not in cfg:
        sys.exit("incompatible shared constant: " + name)
    constants = constants.replace(declaration, "")
lines = ["---- MODULE IdentityFixture ----", "EXTENDS model"]
names, = re.findall(r"^VARIABLES (.+)$", source, re.M)
names = [dict(phase="decisionPhase", model_step_count="decisionSteps").get(n, n)
         for n in names.split(", ")]
lines.extend(["VARIABLES " + ", ".join(names),
              "decision == <<" + ", ".join(names) + ">>"])
lines.append("CONSTANTS " + ", ".join(re.findall(r"^  (\w+) ", constants, re.M)))
lines.append("D == INSTANCE Decision WITH phase <- decisionPhase, model_step_count <- decisionSteps")
for alias in re.findall(r"<- (\w+)", constants):
    lines.append(f"{alias} == D!{alias}")
lines.append("DecisionInvariants ==")
lines.extend("    /\\ D!" + n for n in invariants)
machine = Path("model.tla").read_text()
variables, = re.findall(r"^VARIABLES (.+)$", machine, re.M)
init = machine.split("\nInit ==\n")[1].split("\n\n")[0]
fields = re.findall(r"^    /\\ (\w+) = ", init, re.M)
if sorted(fields) != sorted(variables.split(", ")) or len(fields) != len(init.splitlines()):
    sys.exit("expected one initial assignment per MobMachine field")
lines.extend(["ResetMob ==", re.sub(r"^    /\\ (\w+) = ", r"    /\\ \1' = ", init, flags=re.M)])
Path("IdentityFixture.tla").write_text("\n".join(lines + ["====", ""]))
cfg = cfg.replace("INVARIANTS\n", constants + "INVARIANTS\n")
Path("base.cfg").write_text(cfg + """  DecisionInvariants
  PendingKeepsPermit
  WriteKeepsPermit
  ExecutionHasExactReceipt
  ExactReceiptSurvives
  EntryMatchesReceipt
  PermitAdmittedInTime
  Reachability
CHECK_DEADLOCK FALSE
""")
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi
run_case() {
  local name="$1" expected="$2" rc=0 witness
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >>"$name.cfg"
  tlc_run_capped identity_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" identity_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep 'states generated' "$name.log"
    # MobMachine is large. Check all reachability marks in one exhaustive
    # safety run rather than parsing the model again for every witness.
    for witness in QueuedRead LateWrite LostQueue Recovered PendingLate \
                   OtherDigest OtherDecision Policy Expired Refused Replay \
                   RestoredCommit RestoredAbsence LostCommit ReplacementMiss \
                   ReplacementHit StaleOperation; do
      if ! grep -Fxq "\"Reached$witness\"" "$name.log"; then
        echo "error: identity_joint did not reach $witness" >&2
        exit 1
      fi
      echo "identity_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "identity_joint $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -A12 -m1 '^Error: The error occurred' "$name.log" >&2 || true
  grep -E '^State | (decisionPhase|worker|queue|crash|clock) = ' "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}
run_case safety ""
run_case cachedClock PermitAdmittedInTime
run_case snapshot WriteKeepsPermit
run_case skipConsent ExecutionHasExactReceipt
run_case skipDigest ExecutionHasExactReceipt
run_case dropPending PendingKeepsPermit
run_case loseCommit PendingKeepsPermit
run_case forgetRestored PendingKeepsPermit
run_case acceptReplacement PendingKeepsPermit
run_case releaseReplacement PendingKeepsPermit
run_case relabelOperation PendingKeepsPermit
