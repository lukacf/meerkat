#!/usr/bin/env bash
# Bounded finite-admission audit of the actual generated invariant and actions.
# Retain logs/configs in TLC_AUDIT_OUTPUT_DIR when evidence is needed.
set -euo pipefail
max_steps="${1:?usage: finite_admission_audit.sh <max-steps> [--mutants] [extra tlc args...]}"
shift
mutants=false
if [[ "${1:-}" == --mutants ]]; then mutants=true; shift; fi
if ! [[ "$max_steps" =~ ^[0-9]+$ ]] || (( max_steps < 11 )); then
  echo 'error: max-steps must be >= 11 to cover Running, both finite turns and persistent settlement' >&2
  exit 2
fi
spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ -n "${TLC_AUDIT_OUTPUT_DIR:-}" ]]; then
  mkdir -p "$TLC_AUDIT_OUTPUT_DIR"
  work_dir="$(cd "$TLC_AUDIT_OUTPUT_DIR" && pwd)"
  [[ ! -e "$work_dir/safety.cfg" ]] || { echo 'error: evidence directory already used' >&2; exit 2; }
  retain=true
else
  work_dir="$(mktemp -d "${TMPDIR:-/tmp}/finite-admission-audit.XXXXXX")"
  retain=false
fi
cleanup() {
  if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi
  if [[ "$retain" == false ]]; then rm -rf "$work_dir"; fi
}
trap cleanup EXIT
invariant=finite_pending_switch_excludes_active_turn
# Refuse an old or hand-patched config: the source declaration must have been
# regenerated into both the actual model and its canonical invariant inventory.
grep -qx "  $invariant" "$spec_dir/ci.cfg"
grep -q "^$invariant ==" "$spec_dir/model.tla"
sha256sum "$spec_dir/model.tla" "$spec_dir/ci.cfg" "$spec_dir/finite_admission_audit.tla" "$spec_dir/finite_admission_audit.sh" > "$work_dir/source-sha256.txt"

write_cfg() {
  local name="$1" phase="${2:-Idle}" remaining="${3:-1}" witness="${4:-false}"
  python3 - "$spec_dir/ci.cfg" "$work_dir/$name.cfg" "$max_steps" "$phase" "$remaining" "$witness" <<'PY'
import pathlib, sys
src, dst, steps, phase, remaining, witness = sys.argv[1:]
s=pathlib.Path(src).read_text()
def replace(old,new):
    global s
    assert s.count(old)==1, (old,s.count(old))
    s=s.replace(old,new)
replace('SPECIFICATION Spec\n','SPECIFICATION AuditSpec\n')
replace('CONSTANTS\n',f'CONSTANTS\n  AuditMaxSteps = {steps}\n  AuditWitnessPhase = "{phase}"\n  AuditWitnessRemaining = {remaining}\n')
for field, value in [('AgentRuntimeIdValues','{"runtime"}'),('SessionIdValues','{"session"}'),('RunIdValues','{"run"}'),('StringValues','{"finite", "persistent", "baseline", "finite-target", "persistent-target"}')]:
    replace(f'  {field} = {{}}\n',f'  {field} = {value}\n')
replace('  NatValues = {1}\n','  NatValues = {1, 2}\n')
replace('  CiStateConstraint\n','  AuditStateConstraint\n')
if witness=='true': replace('INVARIANTS\n','INVARIANTS\n  NotAuditCoexistence\n')
s+='CHECK_DEADLOCK FALSE\n'
pathlib.Path(dst).write_text(s)
PY
}

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *' -Xss'* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *' -Xss'* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ $JDK_JAVA_OPTIONS}"
fi
# shellcheck source=tlc_run_cap.sh
source "$spec_dir/tlc_run_cap.sh"
run() {
  local name="$1" dir="$2"
  shift 2
  local previous_dir="$PWD" status=0
  cd "$dir"
  tlc_run_capped finite_admission_audit "$name" "$work_dir/$name.log" \
    -workers "${TLC_WORKERS:-4}" -metadir "$work_dir/$name-states" -noGenerateSpecTE \
    -config "$work_dir/$name.cfg" "$@" finite_admission_audit.tla || status=$?
  cd "$previous_dir"
  return "$status"
}
write_cfg safety
status=0
run safety "$spec_dir" "$@" || status=$?
cat "$work_dir/safety.log"
if [[ "$status" != 0 ]] || ! grep -q 'Model checking completed. No error has been found.' "$work_dir/safety.log"; then
  echo "error: finite admission safety failed/incomplete (exit $status)" >&2
  exit 1
fi
for phase in Idle Attached Running; do
  for remaining in 1 2; do
    name="witness-$phase-$remaining"
    write_cfg "$name" "$phase" "$remaining" true
    status=0
    run "$name" "$spec_dir" "$@" || status=$?
    if [[ "$status" == 0 ]] || ! grep -q '^Error: Invariant NotAuditCoexistence is violated' "$work_dir/$name.log"; then
      cat "$work_dir/$name.log"
      echo "error: coexistence witness missing for $phase remaining=$remaining (exit $status)" >&2
      exit 1
    fi
    echo "coexistence reached: $phase remaining=$remaining ($(grep -cE '^State [0-9]+:' "$work_dir/$name.log") states)"
  done
done
if [[ "$mutants" == true ]]; then
  for mutation in stage_over_active activation_keeps_pending stronger_exclusion; do
    name="mutant-$mutation"
    dir="$work_dir/$name"
    mkdir -p "$dir"
    cp "$spec_dir/model.tla" "$spec_dir/finite_admission_audit.tla" "$dir/"
    # Generated model imports are copied unmodified; no source tree is edited.
    for dependency in "$spec_dir"/*.tla; do
      [[ -e "$dir/$(basename "$dependency")" ]] || cp "$dependency" "$dir/"
    done
    python3 - "$dir/model.tla" "$mutation" <<'PY'
import pathlib,re,sys
p=pathlib.Path(sys.argv[1]);s=p.read_text();mutation=sys.argv[2]
def edit_arm(name,old,new):
    global s
    pat=r'^'+name+r'(?:\([^\n]*\))? ==\n.*?(?=\n\n)'
    found=list(re.finditer(pat,s,re.M|re.S));assert len(found)==1,(name,len(found))
    m=found[0];body=m.group();assert body.count(old)==1,(name,old)
    s=s[:m.start()]+body.replace(old,new)+s[m.end():]
for phase in ['Idle','Attached','Running']:
    if mutation=='stage_over_active':
        edit_arm('RequestFiniteSwitchTurnAccepted'+phase,'(model_routing_turn_override_id = None)','TRUE')
    elif mutation=='activation_keeps_pending':
        edit_arm('AdmitPendingFiniteSwitchTurn'+phase,"model_routing_pending_switch_request_id' = None","model_routing_pending_switch_request_id' = model_routing_pending_switch_request_id")
        edit_arm('AdmitPendingFiniteSwitchTurn'+phase,"model_routing_pending_switch_turns' = None","model_routing_pending_switch_turns' = model_routing_pending_switch_turns")
if mutation=='stronger_exclusion':
    pat=r'(?m)^finite_pending_switch_excludes_active_turn ==.*$'
    assert len(re.findall(pat,s))==1
    s=re.sub(pat,lambda _: 'finite_pending_switch_excludes_active_turn == (model_routing_pending_switch_request_id = None) \\/ (model_routing_turn_override_id = None)',s)
p.write_text(s)
PY
    write_cfg "$name"
    status=0
    run "$name" "$dir" "$@" || status=$?
    if [[ "$status" == 0 ]] || ! grep -q "^Error: Invariant $invariant is violated" "$work_dir/$name.log"; then
      cat "$work_dir/$name.log"
      echo "error: $mutation did not violate the actual declared invariant (exit $status)" >&2
      exit 1
    fi
    echo "mutant $mutation refused by $invariant"
  done
fi
sha256sum "$work_dir"/*.cfg "$work_dir"/*.log > "$work_dir/result-sha256.txt"
echo "finite admission audit passed at model_step_count <= $max_steps"
