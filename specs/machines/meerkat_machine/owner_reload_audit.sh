#!/usr/bin/env bash
# Check the generated record-at-reload actions with two named operations.
# Keep the normal invariants and require all reachable combinations, even
# repeated observations. The optional controls run on disposable copies.
set -euo pipefail

max_steps="${1:-10}"
if (( $# > 0 )); then shift; fi
if ! [[ "$max_steps" =~ ^[1-9][0-9]*$ ]] || (( max_steps < 10 )); then
  echo 'owner reload audit requires an integer step bound >= 10' >&2
  exit 2
fi
mutants=false
if [[ "${1:-}" == --mutants ]]; then
  mutants=true
  shift
fi
spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/owner-reload-audit.XXXXXX")"
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "$work_dir"' EXIT
# shellcheck source=tlc_run_cap.sh
source "$spec_dir/tlc_run_cap.sh"
cd "$spec_dir"

python3 - "$work_dir" "$max_steps" "$mutants" > "$work_dir/controls" <<'PY'
import re
import sys
from pathlib import Path

out = Path(sys.argv[1])
model = Path("model.tla").read_text()
cfg = Path("ci.cfg").read_text()
audit = Path("owner_reload_audit.tla").read_text()
deep = Path("deep.cfg").read_text()
phases = ("Idle", "Attached", "Running", "Retired", "Stopped")
# Direct action calls must also be wired to the generated Next relation.
dispatch = [line.strip() for line in model.splitlines() if ": RecordOperationLeftAtOwnerReload" in line]
expected = [
    rf'\/ (phase = "{phase}") /\ \E operation_id \in StringValues : RecordOperationLeftAtOwnerReload{phase}(operation_id)'
    for phase in phases
]
if sorted(dispatch) != sorted(expected):
    raise SystemExit("unexpected generated owner reload dispatch in Next")

# Other operations must leave this historical marker alone, even along
# lifecycle paths that the bounded action harness does not explore.
if model.count("op_left_at_owner_reload'") != len(phases):
    raise SystemExit("unexpected writer of the owner reload marker")
for phase in phases:
    prefix = f"RecordOperationLeftAtOwnerReload{phase}(operation_id) ==\n"
    if model.count(prefix) != 1 or model.split(prefix, 1)[1].split("\n\n", 1)[0].count("op_left_at_owner_reload'") != 1:
        raise SystemExit(f"expected a single marker update in {phase}")

# The CI profile has no operation, session or run IDs. Only widen the
# inputs this harness calls directly. Keep all generated invariants.
for field in ("StringValues", "SessionIdValues", "RunIdValues", "OpTerminalPayloadValues"):
    before = [line for line in cfg.splitlines() if line.startswith(f"  {field} ")]
    after = [line for line in deep.splitlines() if line.startswith(f"  {field} ")]
    if len(before) != 1 or len(after) != 1:
        raise SystemExit(f"expected a single declaration of {field} in each profile")
    cfg = cfg.replace(before[0], after[0])

variables = re.findall(r"^vars == << (.*) >>$", model, re.MULTILINE)
if len(variables) != 1:
    raise SystemExit("expected exactly one generated vars tuple")
names = [name.strip() for name in variables[0].split(",")]

def index(name):
    if names.count(name) != 1:
        raise SystemExit(f"expected exactly one generated {name} field")
    return names.index(name) + 1

for before, after in (
    ("SPECIFICATION Spec", "SPECIFICATION AuditSpec"),
    ("CONSTANTS", f"""CONSTANTS
  AuditMaxSteps = {sys.argv[2]}
  AuditStepIndex = {index("model_step_count")}
  AuditMarkerIndex = {index("op_left_at_owner_reload")}"""),
    ("INVARIANTS", """PROPERTIES
  AuditExactUpdate
INVARIANTS
  AuditInputs
  AuditExactGuard
  AuditWitness"""),
    ("  CiStateConstraint", "  AuditBound\nCHECK_DEADLOCK FALSE"),
):
    if cfg.splitlines().count(before) != 1:
        raise SystemExit(f"expected exactly one {before!r} in the generated config")
    cfg = "\n".join(after if line == before else line for line in cfg.splitlines()) + "\n"
(out / "audit.cfg").write_text(cfg)
if sys.argv[3] != "true":
    sys.exit(0)


def body(phase):
    header = f"RecordOperationLeftAtOwnerReload{phase}(operation_id) ==\n"
    return model.split(header, 1)[1].split("\n\n", 1)[0]


def control(name, mutated, expected):
    if mutated == model:
        raise SystemExit(f"unchanged mutant {name}")
    dest = out / name
    dest.mkdir()
    (dest / "model.tla").write_text(mutated)
    (dest / "owner_reload_audit.tla").write_text(audit)
    print(name, expected)


def replace_arm(phase, old, new):
    original = body(phase)
    if original.count(old) != 1 or model.count(original) != 1:
        raise SystemExit(f"expected one {old!r} in the {phase} arm")
    return model.replace(original, original.replace(old, new))


def guard(name, phase, change):
    lines = [line for line in body(phase).splitlines() if "DOMAIN op_statuses" in line]
    prefix = "    /\\ "
    if len(lines) != 1 or not lines[0].startswith(prefix):
        raise SystemExit(f"unexpected guard in {phase}")
    condition = lines[0][len(prefix):]
    new = f"{prefix}(({condition}) {change})"
    control(name, replace_arm(phase, lines[0], new), "AuditExactGuard")


guard("absent", "Idle", r"\/ operation_id \notin DOMAIN op_statuses")
guard("completed", "Attached", r'\/ (operation_id \in DOMAIN op_statuses /\ op_statuses[operation_id] = "Completed")')
for status, phase in (("Retiring", "Retired"), ("Provisioning", "Running"), ("Running", "Stopped")):
    guard(f"skip_{status.lower()}", phase,
          rf'/\ (operation_id \notin DOMAIN op_statuses \/ op_statuses[operation_id] # "{status}")')
guard("repeated", "Stopped", r"/\ operation_id \notin op_left_at_owner_reload")

# A disjunction-only guard check would miss a swap of two entire bodies.
idle, attached = body("Idle"), body("Attached")
swapped = model.replace(idle, "SWAP_BODY").replace(attached, idle).replace("SWAP_BODY", attached)
control("swapped_phases", swapped, "AuditExactGuard")

update = r"(op_left_at_owner_reload \cup {operation_id})"
for name, phase, change in (
    ("overwrite_peer", "Attached", "{operation_id}"),
    ("silently_skip", "Stopped", "op_left_at_owner_reload"),
    ("misattribute", "Retired", r'(op_left_at_owner_reload \cup {"sessionid_1"})'),
):
    control(name, replace_arm(phase, update, change), "AuditExactUpdate")
control("change_phase", replace_arm("Retired", "phase' = \"Retired\"", "phase' = \"Idle\""), "AuditExactUpdate")
PY

# Use the same stack policy as the other MeerkatMachine audits.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi

run_check() {
  local name="$1"
  shift
  tlc_run_capped owner_reload_audit "$name" "$work_dir/$name.log" \
    -workers "${TLC_WORKERS:-1}" -metadir "$work_dir/$name-states" \
    -noGenerateSpecTE -config "$work_dir/audit.cfg" "$@" owner_reload_audit.tla
}
result=0
run_check safety "$@" || result=$?
if (( result != 0 )) || ! grep -Fq 'Model checking completed. No error has been found.' "$work_dir/safety.log"; then
  cat "$work_dir/safety.log" >&2
  echo "owner reload audit failed (TLC exit $result)" >&2
  exit 1
fi

python3 - "$work_dir/safety.log" <<'PY'
import itertools
import re
import sys
from pathlib import Path

log = Path(sys.argv[1]).read_text()
seen = set(re.findall(r'<<"RELOAD", "(\w+)", "(\w+)", (TRUE|FALSE), (TRUE|FALSE)>>', log))
open_states = {"Provisioning", "Running", "Retiring"}
states = open_states | {"Absent", "Completed", "Failed", "Aborted", "Cancelled", "Retired", "Terminated"}
phases = {"Idle", "Attached", "Running", "Retired", "Stopped"}
bits = ["TRUE", "FALSE"]
expected = {
    (phase, state, a, b)
    for phase, state, a, b in itertools.product(phases, states, bits, bits)
    if a == "FALSE" or state in open_states
}
if seen != expected:
    raise SystemExit(f"bad reload coverage, missing {sorted(expected - seen)}, unexpected {sorted(seen - expected)}")
print(f"owner reload audit checked all {len(seen)} phase, status and marker combinations")
PY

while read -r name expected; do
  cd "$work_dir/$name"
  result=0
  run_check "$name" "$@" || result=$?
  case "$expected" in
    AuditExactGuard) code=12; kind=Invariant ;;
    AuditExactUpdate) code=13; kind='Action property' ;;
    *) echo "unknown mutant check $expected" >&2; exit 1 ;;
  esac
  if (( result != code )) || ! grep -Fxq "Error: $kind $expected is violated." "$work_dir/$name.log"; then
    cat "$work_dir/$name.log" >&2
    echo "$name must fail $expected (TLC exit $result, expected $code)" >&2
    exit 1
  fi
  echo "owner reload audit detected $name with $expected"
done < "$work_dir/controls"
