#!/usr/bin/env bash
# Each positive run must exhaust its graph. Each negative run must reach
# the named invariant through a transition, never an initialization error.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/wait-timer.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/wait_timer_joint.tla" "$work/"
cd "$work"

# Distinct module names, state variables and CI constants for the three
# generated lifecycles. Keep every local invariant and remove the standalone
# exploration cutoffs. The joint environment itself bounds all counters.
python3 - "$root/.." <<'PY'
from pathlib import Path
import re
import sys

machines = Path(sys.argv[1])
fixture = ["---- MODULE TimerFixture ----", "EXTENDS TLC, Naturals, Sequences, FiniteSets"]
config = ["SPECIFICATION JointSpec", "CONSTANTS"]
checks = []
for participant, directory in (("W", "work_wait"), ("S", "schedule"), ("O", "occurrence")):
    folder = machines / (directory + "_lifecycle")
    model = (folder / "model.tla").read_text()
    module = "Generated" + participant
    header = "---- MODULE model ----"
    if not model.startswith(header):
        sys.exit("expected generated " + directory + " model")
    Path(module + ".tla").write_text(model.replace(header, f"---- MODULE {module} ----", 1))
    constants, invariants = (folder / "ci.cfg").read_text().split("CONSTANTS\n")[1].split("INVARIANTS\n")
    prefix = participant.lower() + "_"
    bindings = {}
    for kind in ("CONSTANTS", "VARIABLES"):
        names, = re.findall("^" + kind + " (.+)$", model, re.M)
        renamed = {name: prefix + name for name in names.split(", ")}
        fixture.append(kind + " " + ", ".join(renamed.values()))
        bindings.update(renamed)
    fixture.append(directory.removeprefix("work_") + " == <<" + ", ".join(renamed.values()) + ">>")
    aliases = []
    for line in constants.splitlines():
        name, op, value = line.strip().split(maxsplit=2)
        if op == "<-":
            aliases.append(f"{prefix}{value} == {participant}!{value}")
            value = prefix + value
        config.append(f"  {bindings[name]} {op} {value}")
    def instance(name, variables):
        args = ", ".join(f"{key} <- {value}" for key, value in variables.items())
        return f"{name} == INSTANCE {module} WITH {args}"
    fixture.append(instance(participant, bindings))
    fixture.extend(aliases)
    if participant == "W":
        # The host classifies evidence on a transient Waiting authority.
        fixture.append("VARIABLE probePhase")
        fixture.append(instance("Probe", dict(bindings, phase="probePhase")))
    checks.extend(participant + "!" + n for n in invariants.split("CONSTRAINTS\n")[0].split())
fixture.append("ParticipantInvariants ==")
fixture.extend("    /\\ " + check for check in checks)
Path("TimerFixture.tla").write_text("\n".join(fixture + ["====", ""]))
Path("base.cfg").write_text("\n".join(config) + "\n")
PY
cat >>base.cfg <<'CFG'
INVARIANTS
  ParticipantInvariants
  OneVerdict
  EvidenceRequired
  PaidOnlyOnce
  CarrierRequiresBinding
  CarrierRequiresSettlement
  PositiveOrphanEvidence
  WaitDebtProtected
  NoRunningDeletion
  NoReplacementDeletion
  CanRecover
CHECK_DEADLOCK FALSE
CFG

run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then echo "INVARIANT $expected" >>"$name.cfg"; fi
  tlc_run_capped wait_timer_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" wait_timer_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete state graph' "$name.log"
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "wait_timer_joint $name reached $expected"
    return
  fi
  grep -B50 -A14 -m1 '^Error:' "$name.log" >&2 || tail -30 "$name.log" >&2
  grep -E '^State | (w_phase|s_phase|o_phase|host|sample|screen|receipts) = ' "$name.log" | tail -35 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety none ""
for witness in TimeoutFirst CloseFirst Recovery Redrive LostOutage Reduced EarlyDenied AgedDenied AgedAbsent DispatchRace GuardedFinish ClaimedDelete Orphan Replacement ReleasedCarrier UnknownCarrier StaleUnpaid StaleSettled DuplicateUnpaid DuplicateSettled; do
  run_case "$witness" none "Never$witness"
done
run_case guessGranted guessGranted EvidenceRequired
run_case guessDenied guessDenied EvidenceRequired
run_case staleAbsence staleAbsence EvidenceRequired
run_case loseRetry loseRetry CanRecover
run_case skipLost skipLost CanRecover
run_case dropReduced dropReduced CanRecover
run_case rekey rekey PaidOnlyOnce
run_case dropOwner dropOwner WaitDebtProtected
run_case staleCensus staleCensus NoRunningDeletion
run_case ignoreRevision ignoreRevision NoReplacementDeletion
run_case guessOrphan guessOrphan PositiveOrphanEvidence
run_case assumeReleased assumeReleased CarrierRequiresBinding
run_case pointerMismatch pointerMismatch CarrierRequiresSettlement
