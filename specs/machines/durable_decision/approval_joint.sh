#!/usr/bin/env bash
# Full bounded exploration, required traces and seeded defects.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
grant="$root/../grant_authority"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/approval-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/approval_joint.tla" "$grant/model.tla" "$work/"
cd "$work"

# Keep both generated models intact except for the duplicate module name.
# Import the grant audit's data constructors only, with no audit actions,
# state, spec, or depth constraints. Bind the decision's two overlapping
# variables separately. Keep all local invariants and CI constant bindings.
python3 - "$root" "$grant" <<'PY'
from pathlib import Path
import re
import sys

decision, grant = map(Path, sys.argv[1:])
model = (decision / "model.tla").read_text()
header = "---- MODULE model ----"
if not model.startswith(header) or "consent_digest" not in Path("model.tla").read_text():
    sys.exit("expected generated decision model and approval consent digest")
Path("Decision.tla").write_text(model.replace(header, "---- MODULE Decision ----", 1))
audit = (grant / "approval_grant_audit.tla").read_text()
fixture = audit[audit.index("AuditRoot =="):audit.index("\nVARIABLES\n")]
fixture += audit[audit.index("AuditRestrictions(edges, expires) =="):audit.index("AuditValidUse ==")]
if "consent_digest" not in fixture:
    sys.exit("expected approval fixture with recorded consent")
dcfg = (decision / "ci.cfg").read_text()
constants, invariants = dcfg.split("CONSTANTS\n")[1].split("INVARIANTS\n")
invariants = invariants.split("CONSTRAINTS\n")[0].split()
lines = ["---- MODULE ApprovalFixture ----", "EXTENDS model", fixture]
names, = re.findall(r"^VARIABLES (.+)$", model, re.M)
names = [dict(phase="decisionPhase", model_step_count="decisionSteps").get(n, n)
         for n in names.split(", ")]
lines.extend(["VARIABLES " + ", ".join(names),
              "decision == <<" + ", ".join(names) + ">>"])
constants = re.sub(r"^  (BooleanValues|NatValues) = .+\n", "", constants, flags=re.M)
lines.append("CONSTANTS " + ", ".join(re.findall(r"^  (\w+) ", constants, re.M)))
lines.append("D == INSTANCE Decision WITH phase <- decisionPhase, model_step_count <- decisionSteps")
for alias in re.findall(r"<- (\w+)", constants):
    lines.append(f"{alias} == D!{alias}")
lines.append("DecisionInvariants ==")
lines.extend("    /\\ D!" + n for n in invariants)
Path("ApprovalFixture.tla").write_text("\n".join(lines + ["====", ""]))
cfg = (grant / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
cfg = cfg.replace("SPECIFICATION Spec", "SPECIFICATION JointSpec")
cfg = cfg.replace("INVARIANTS\n", constants + "INVARIANTS\n")
Path("base.cfg").write_text(cfg + """  DecisionInvariants
  CleanupPrecedesEffects
  ExecutionRequiresChild
  IssuedChildSurvives
  UnreadableKeepsPermit
  LegacyIsUnknown
  SettledAfterUndo
CHECK_DEADLOCK FALSE
""")
PY

run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "INVARIANT $expected" >>"$name.cfg"
  fi
  tlc_run_capped approval_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" approval_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep 'states generated' "$name.log"
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "approval_joint $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -A20 -m1 '^Error: The error occurred' "$name.log" >&2 || true
  grep -E '^State | (decisionPhase|worker|cut|pending|clock|cleanup) = ' "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety none ""
for witness in Branch Controller Exact Revoked Late Other Legacy Undo; do
  run_case "$witness" none "Never$witness"
done
run_case skipDebt skipDebt CleanupPrecedesEffects
run_case controllerOnly controllerOnly ExecutionRequiresChild
run_case skipSubject skipSubject ExecutionRequiresChild
run_case usableOnly usableOnly IssuedChildSurvives
run_case earlySettlement earlySettlement SettledAfterUndo
