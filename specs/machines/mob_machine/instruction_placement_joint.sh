#!/usr/bin/env bash
# Run the generated MobMachine and SessionDocumentMachine together.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
document="$root/../session_document"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/instruction-placement.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root"/{instruction_placement_joint,model}.tla "$work/"
cd "$work"

# Keep generated actions intact. Give the second 'model' a unique module
# name and namespace conflicting constants and variables at instantiation.
python3 - "$root" "$document" <<'PY'
from pathlib import Path
import re
import sys

mob, doc = map(Path, sys.argv[1:])
model, session = [(p / "model.tla").read_text() for p in (mob, doc)]
header = "---- MODULE model ----"
if not session.startswith(header) or "Generated semantic machine model for SessionDocumentMachine." not in session:
    sys.exit("expected the generated SessionDocumentMachine model")
Path("Document.tla").write_text(session.replace(header, "---- MODULE Document ----", 1))

def names(text, kind):
    fields, = re.findall(rf"^{kind} (.+)$", text, re.M)
    return fields.split(", ")

def config(path):
    values, checks = (path / "ci.cfg").read_text().split("CONSTANTS\n")[1].split("INVARIANTS\n")
    return values, checks.split("CONSTRAINTS\n")[0].split()

mc, mi = config(mob)
dc, di = config(doc)
declarations = ["---- MODULE PlacementFixture ----", "EXTENDS model"]
bindings = []
for kind in ("CONSTANTS", "VARIABLES"):
    shared = set(names(model, kind)) & set(names(session, kind))
    identifiers = []
    for name in names(session, kind):
        alias = "Document_" + name if name in shared else name
        if name in shared:
            bindings.append(f"{name} <- {alias}")
            if kind == "CONSTANTS":
                dc = re.sub(rf"^  {name} ", "  " + alias + " ", dc, flags=re.M)
        identifiers.append(alias)
    declarations.append(kind + " " + ", ".join(identifiers))
declarations.append("document == <<" + ", ".join(identifiers) + ">>")
declarations += ["D == INSTANCE Document WITH " + ", ".join(bindings),
                 "DocumentChecks == " + " /\\ ".join("D!" + name for name in di)]
# Count only semantic state. The two generated model step counters are used
# for the standalone CI depth limits and never read by participant actions.
for prefix, text in (("Mob", model), ("Document", session)):
    slot = names(text, "VARIABLES").index("model_step_count") + 1
    declarations.append(f"{prefix}Step == {slot}")
Path("PlacementFixture.tla").write_text("\n".join(declarations + ["====", ""]))
Path("base.cfg").write_text("SPECIFICATION JointSpec\nVIEW JointView\nCONSTANTS\n"
    + mc + dc + "INVARIANTS\n  " + "\n  ".join(mi) + """
  DocumentChecks
  ExactFeedback
  DebtConserved
  TargetReleased
  RunBoundary
CHECK_DEADLOCK FALSE
""")
PY

run_case() {
  local name="$1" defect="$2" goal="$3" expected="$4" rc=0
  # Deliberately weaken a generated verdict in the temporary module
  # only. Positive runs always use the original model. A changed clause
  # layout must fail loudly until these mutations are reviewed.
  python3 - "$root/model.tla" "$defect" <<'PYTHON'
from pathlib import Path
import sys

source, defect = sys.argv[1:]
model = Path(source).read_text()
if defect in {"Legacy", "OldAttempt", "OldSeat", "OldBinding", "Lower", "Higher", "Stale"}:
    verdict = "Stale" if defect == "Stale" else "Current"
    marker = f"AuthorizeMemberInstructionFeedback{verdict}Running("
    before, body = model.split("\n" + marker)
    signature, phase, guard, rest = body.split("\n", 3)
    if 'phase = "Running"' not in phase or "member_instruction_attempts" not in guard:
        sys.exit("missing generated authorization guard")
    if defect in {"Legacy", "Stale"}:
        guard = r'    /\ TRUE'
    else:
        # Edit exactly one conjunct, preserving the other conjuncts,
        # the action's updates and the original complementary verdict.
        lhs, carrier = guard.split(r" /\ (IF ((host_id = None)")
        clauses = lhs.split(r" /\ ")
        if defect == "OldBinding":
            if "mob_machine_placed_carrier_binding_active" not in carrier:
                sys.exit("missing carrier predicate")
            guard = lhs + ")"
        else:
            if defect == "OldAttempt":
                if "member_instruction_attempts" not in clauses[1]:
                    sys.exit("missing prepared attempt")
                clauses[1] = "(TRUE"
            elif defect == "OldSeat":
                pos, = [k for k,c in enumerate(clauses) if "member_state_markers" in c and "Retiring" in c]
                clauses[pos] = "TRUE"
            else:
                pos, = [k for k,c in enumerate(clauses) if "member_instruction_prepared_generations" in c]
                if "Some(generation)" not in clauses[pos]:
                    sys.exit("missing prepared generation")
                op = "<" if defect == "Lower" else ">"
                clauses[pos] = (f"({clauses[pos]} \\/ (agent_identity \\in DOMAIN member_instruction_prepared_generations "
                                f"/\\ generation {op} member_instruction_prepared_generations[agent_identity]))")
            guard = r" /\ ".join(clauses) + r" /\ (IF ((host_id = None)" + carrier
    model = before + "\n" + marker + "\n".join((signature, phase, guard, rest))
Path("model.tla").write_text(model)
PYTHON
  cp base.cfg "$name.cfg"
  printf 'CONSTANT Defect = "%s"\nCONSTANT Goal = "%s"\n' "$defect" "$goal" >>"$name.cfg"
  if [[ "$goal" != none ]]; then echo "INVARIANT Unreached" >>"$name.cfg"; fi
  tlc_run_capped instruction_placement_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" instruction_placement_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E '^[0-9]+ states generated|depth of the complete' "$name.log"
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "instruction_placement_joint $name reached $expected"
    return
  fi
  grep -A12 -m1 '^Error:' "$name.log" >&2 || tail -24 "$name.log" >&2
  grep -E '^State | (active|released|requests|receipt|restarted|fault|attempts) = ' "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety none none ""
for goal in Recorded Replaced Rebound Released Superseded Retry Lost Applied Revoked; do
  run_case "$goal" none "$goal" Unreached
done
for defect in Legacy OldSeat OldBinding OldAttempt Lower Higher StampCurrent Stale; do
  run_case "$defect" "$defect" none ExactFeedback
done
run_case Resume Resume none RunBoundary
