#!/usr/bin/env bash
# Bounded TLC audit of the starter fact of a background job (op_starter_jobs).
#
# usage: operation_starter_job_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's four
# action properties and its step bound, and checks them over the whole
# bounded space. It then reruns the same space once per reachability witness,
# with that witness's negation as an extra action property, and requires TLC
# to report exactly that violation, so the properties are not vacuous. With
# --mutants it then seeds eight defects into a copy of the generated model (a
# declaration without its kind guard, without its not-ended guard or without
# its job guard, a withdrawal that removes after the end, a withdrawal that
# never removes, a recovery that writes the fact, an eviction that keeps it
# and a collect that drops it), checks each with the one audit property it
# breaks (and every generated invariant), and requires TLC to refuse it with
# that property. An anchor this script expects but cannot find fails the run.
# Each TLC run is held to the canonical lane's per-run cap (tlc_run_cap.sh)
# and fails closed as TLC INCOMPLETE.
set -euo pipefail

usage="usage: operation_starter_job_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 5 )); then
  echo "error: max-steps must be an integer >= 5 (the longest witness is 5 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/operation-starter-job-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

audit_properties="AuditDeclareOnlyForLiveBackgroundToolOperation
AuditOnlyDeclareWithdrawEvictWriteTheFact
AuditWithdrawRemovesOnlyBeforeTheEnd
AuditEvictRemovesTheFact"

replace_exact_line() {
  local from="$1" to="$2" file="$3"
  local count
  count="$(grep -cxF -- "${from}" "${file}" || true)"
  if [[ "${count}" != "1" ]]; then
    echo "error: expected exactly one line '${from}' in ${ci_cfg}, found ${count}" >&2
    exit 1
  fi
  FROM="${from}" TO="${to}" awk '$0 == ENVIRON["FROM"] { print ENVIRON["TO"]; next } { print }' \
    "${file}" > "${file}.next"
  mv "${file}.next" "${file}"
}

# usage: write_cfg <file> <property names, one per line>
write_cfg() {
  local cfg="$1" properties="$2"
  local property_lines=""
  local property
  while IFS= read -r property; do
    [[ -n "${property}" ]] && property_lines+="
  ${property}"
  done <<< "${properties}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES${property_lines}
INVARIANTS" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# The generated model's initial predicate needs a deep JVM stack on both the
# launcher (JDK_JAVA_OPTIONS) and the VM (JAVA_TOOL_OPTIONS); respect an
# explicit caller policy.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
workers="${TLC_WORKERS:-auto}"
# shellcheck source=tlc_run_cap.sh
source "${spec_dir}/tlc_run_cap.sh"
cd "${spec_dir}"

# usage: run_tlc <name> <cfg> [extra tlc args...]; runs in the current
# directory and leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2"
  shift 2
  local status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files into the spec directory.
  tlc_run_capped operation_starter_job_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" operation_starter_job_audit.tla || status=$?
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" "${audit_properties}"
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: operation starter job audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in FactDeclared FactWithdrawn WithdrawAfterEndKeepsFact FactEvicted \
  FactKeptThroughCollect RecoveredRecordHoldsNoFact DeclaredOperationEnds; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "${audit_properties}
NotAuditWitness${witness}"
  status=0
  run_tlc "witness-${witness}" "${cfg}" "$@" || status=$?
  log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Action property NotAuditWitness${witness} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # Shared edit helpers for the mutants: each mutant's python edit runs after
  # this prelude, rewrites the copied model.tla in place and must find each
  # anchor it names.
  read -r -d '' mutant_prelude <<'PY' || true
import os, re
path = os.environ["MODEL"]
text = open(path).read()

def _replace_body(arm, edit):
    global text
    found = list(re.finditer(r"^" + re.escape(arm) + r"(\([^)]*\))? ==\n.*?\n\n", text, re.S | re.M))
    assert len(found) == 1, f"expected one definition of {arm}, found {len(found)}"
    start, end = found[0].start(), found[0].end()
    text = text[:start] + edit(text[start:end]) + text[end:]

def set_update(arm, var, assignment):
    """The arm assigns `assignment` to `var` in place of its own update."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line.startswith("    /\\ " + var + "' = ")]
        assert len(hits) == 1, f"expected one update of {var} in {arm}, found {len(hits)}"
        lines[hits[0]] = "    /\\ " + var + "' = " + assignment
        return "\n".join(lines)
    _replace_body(arm, edit)

def keep_var(arm, var):
    """The arm leaves `var` as it was instead of updating it."""
    set_update(arm, var, var)

def frame_with(arm, var, assignment):
    """The arm assigns `var`, which it left unchanged; its frame keeps each
    other variable."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", line)]
        assert len(hits) == 1, f"expected one frame line in {arm}, found {len(hits)}"
        name = lines[hits[0]].split()[-1]
        definition = re.search(r"(?m)^" + name + r" == UNCHANGED << (.*) >>$", text)
        assert definition, f"frame {name} not found"
        listed = [v.strip() for v in definition.group(1).split(",")]
        kept = [v for v in listed if v != var]
        assert len(kept) + 1 == len(listed), f"{var} is not in frame {name}"
        lines[hits[0]] = ("    /\\ " + var + "' = " + assignment + "\n"
                          "    /\\ UNCHANGED << " + ", ".join(kept) + " >>")
        return "\n".join(lines)
    _replace_body(arm, edit)

def drop_guard(arm, needle):
    """Delete the one guard line of the arm that contains `needle`."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if line.startswith("    /\\ ") and "'" not in line and needle in line]
        assert len(hits) == 1, f"expected one guard with {needle!r} in {arm}, found {len(hits)}"
        del lines[hits[0]]
        return "\n".join(lines)
    _replace_body(arm, edit)

def save():
    open(path, "w").write(text)
PY

  # usage: mutate <name> <audit property> <python edit> [extra tlc args...]
  # Checks the mutated model with that one audit property (and every
  # generated invariant) and requires TLC to refuse it with that property.
  mutate() {
    local name="$1" property="$2" edit="$3"
    shift 3
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    printf '%s\n%s\nsave()\n' "${mutant_prelude}" "${edit}" | MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${property}"
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: Action property ${property} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${property} (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused by Action property ${property} (tlc exit ${status})"
  }

  # A declaration without its kind guard: a job wait would name a starter.
  mutate declare_ignores_kind AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard("DeclareOperationStarterJobIdle", "Some(\"BackgroundToolOp\")")' "$@"
  # A declaration without its not-ended guard: an operation that has ended
  # would be given a starter after its end.
  mutate declare_after_the_end AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard("DeclareOperationStarterJobIdle", "Some(\"Provisioning\")")' "$@"
  # A declaration without its job guard: the fact would name no job.
  mutate declare_unnamed_job AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard("DeclareOperationStarterJobIdle", "(job_id # \"\")")' "$@"
  # A withdrawal that removes the fact whatever the operation's status: a
  # late withdrawal would change the answer for an end already stored.
  mutate withdraw_after_the_end AuditWithdrawRemovesOnlyBeforeTheEnd \
    'set_update("WithdrawOperationStarterJobIdle", "op_starter_jobs", "MapRemove(op_starter_jobs, operation_id)")' "$@"
  # A withdrawal that never removes: an end no live attempt observed would
  # still continue the agent.
  mutate withdraw_never_removes AuditWithdrawRemovesOnlyBeforeTheEnd \
    'keep_var("WithdrawOperationStarterJobIdle", "op_starter_jobs")' "$@"
  # A recovery that writes the fact: a record read back after a restart
  # would name a starter.
  mutate recovery_writes_the_fact AuditOnlyDeclareWithdrawEvictWriteTheFact \
    'frame_with("RecoverOpRecordIdle", "op_starter_jobs", "MapSet(op_starter_jobs, operation_id, \"job_1\")")' "$@"
  # An eviction that keeps the fact.
  mutate evict_keeps_the_fact AuditEvictRemovesTheFact \
    'keep_var("EvictCompletedOpIdle", "op_starter_jobs")' "$@"
  # A collect that drops the fact: the end of a collected operation would no
  # longer continue the agent.
  mutate collect_drops_the_fact AuditOnlyDeclareWithdrawEvictWriteTheFact \
    'frame_with("CollectCompletedOpIdle", "op_starter_jobs", "MapRemove(op_starter_jobs, operation_id)")' "$@"
fi
echo "operation starter job audit passed at model_step_count <= ${max_steps}"
