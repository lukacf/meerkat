#!/usr/bin/env bash
# Bounded TLC audit of the starter fact of a background job (op_starter_jobs,
# op_starter_work) and of the three classifiers that answer from it.
#
# usage: operation_starter_job_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's eight
# invariants, its six action properties and its step bound, and checks them
# over the whole bounded space (AuditSpec, two operation ids), comparing
# states by the machine's variables alone (VIEW AuditMachineView; refused
# when the module reads one of its own variables unprimed). It then runs
# the audit's narrow space (AuditPathSpec, one operation id, whose steps are
# steps of the whole space) once per reachability witness, with that
# witness's negation as an extra action property (a step goal) or invariant
# (a state goal), and requires TLC to report exactly that violation, so the
# properties are not vacuous. With --mutants it then seeds twenty-six
# defects into a copy of the generated model:
# a declaration without its kind guard, without its status guard or
# without its job guard; a settlement that withdraws after the end, one
# that never removes, one that withdraws for an end its attempt observed,
# one that keeps the fact for a cancel entry, and a Keeps arm and an
# AfterEnd arm that remove the fact; a recovery that writes the fact; an
# eviction that
# keeps it; a collect that drops it; a rollback, a registration and a
# recovered record that keep a fact; a continuation classifier that answers
# yes without the fact and one that answers yes for any stored end; an
# outstanding classifier that answers yes without the fact, and one each
# that still answers yes after the wake or the boundary took the end; a
# declaration that records no work and a rollback that keeps it; a resume
# classifier that answers yes for Unbound work and one that still answers
# yes after the boundary took the end; a
# recovered feed entry that keeps the fact and a declaration over a feed
# entry. It checks each with the one audit property it breaks (and every
# generated invariant), in the narrow space but for the last two, which
# need a second operation id, and requires TLC to refuse it with that
# property. An anchor this script expects but cannot find fails the run.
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
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 6 )); then
  echo "error: max-steps must be an integer >= 6 (the deepest seeded defect is 6 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/operation-starter-job-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

audit_invariants="AuditFactNamesAHeldOperation
AuditSettleAnswersExactly
AuditOnlyTheWithdrawArmRemoves
AuditContinuationAnswersExactly
AuditContinuesOnlyForAnEndedOperation
AuditOutstandingAnswersExactly
AuditWorkFollowsTheFact
AuditResumeAnswersExactly"

# The whole-space run compares states by the machine's variables alone
# (AuditMachineView). That is sound only while the audit's own variables are
# read primed (they name the step a state was reached by): refuse the view
# when the module reads one unprimed outside its declaration and AuditInit.
unprimed_reads="$(sed -e 's/\\\*.*$//' "${spec_dir}/operation_starter_job_audit.tla" \
  | grep -nE "audit_step(_op|_work)?([^'_a-z]|\$)" \
  | grep -vE "^[0-9]+:(    audit_step[_a-z]*,? *\$|auditVars == |    /\\\\ audit_step[_a-z]* = \"(init|none)\"\$)" || true)"
if [[ -n "${unprimed_reads}" ]]; then
  echo "error: the audit reads one of its own variables unprimed, so its whole-space view is not sound:" >&2
  printf '%s\n' "${unprimed_reads}" >&2
  exit 1
fi
audit_properties="AuditDeclareOnlyForLiveBackgroundToolOperation
AuditOnlyADeclarationWritesAFact
AuditFactGoesOnlyWithItsOperation
AuditWithdrawRemovesOnlyBeforeTheEnd
AuditEvictRemovesTheFact
AuditOperationBeginsWithoutAFact"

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

# usage: indented_lines <names, one per line>; prints each as a config line
indented_lines() {
  local name
  while IFS= read -r name; do
    [[ -n "${name}" ]] && printf '\n  %s' "${name}"
  done <<< "$1"
  return 0
}

# usage: write_cfg <file> <AuditSpec|AuditPathSpec> <property names> <invariant names> [view]
# (names one per line)
write_cfg() {
  local cfg="$1" spec="$2" properties="$3" invariants="$4" view="${5:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION ${spec}" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES$(indented_lines "${properties}")
INVARIANTS$(indented_lines "${invariants}")" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
  if [[ -n "${view}" ]]; then
    printf 'VIEW %s\n' "${view}" >> "${cfg}"
  fi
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
write_cfg "${safety_cfg}" AuditSpec "${audit_properties}" "${audit_invariants}" AuditMachineView
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: operation starter job audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

# usage: witness <"Action property"|"Invariant"> <name>
witness() {
  local kind="$1" name="$2"
  shift 2
  local cfg="${work_dir}/witness-${name}.cfg"
  if [[ "${kind}" == "Invariant" ]]; then
    write_cfg "${cfg}" AuditPathSpec "${audit_properties}" "${audit_invariants}
NotAuditWitness${name}"
  else
    write_cfg "${cfg}" AuditPathSpec "${audit_properties}
NotAuditWitness${name}" "${audit_invariants}"
  fi
  local status=0
  run_tlc "witness-${name}" "${cfg}" "$@" || status=$?
  local log="${work_dir}/witness-${name}.log"
  if ! grep -q "Error: ${kind} NotAuditWitness${name} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${name} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  local depth
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${name} reached in ${depth} states"
}

for name in FactDeclared FactWithdrawn FactEvicted FactKeptThroughCollect; do
  witness "Action property" "${name}" "$@"
done
for name in ContinuesForADeclaredEnd OwedBeforeTheEnd OwedUntilTheEndIsTaken \
  SettledOnceTheWakeTookTheEnd SettledOnceTheBoundaryTookTheEnd \
  ResumeAdmissibleForRetainedWork; do
  witness "Invariant" "${name}" "$@"
done

if [[ "${run_mutants}" == "true" ]]; then
  # Shared edit helpers for the mutants: each mutant's python edit runs after
  # this prelude, rewrites the copied model.tla in place and must find each
  # anchor it names.
  read -r -d '' mutant_prelude <<'PY' || true
import os, re
path = os.environ["MODEL"]
text = open(path).read()
DECLARE = "DeclareOperationStarterJobIdle"
KEEPS = "SettleOperationStarterJobKeepsIdle"
WITHDRAWS = "SettleOperationStarterJobWithdrawsIdle"
AFTER_END = "SettleOperationStarterJobAfterEndIdle"
CONTINUES = "ClassifyOperationStarterContinuationContinuesIdle"
OWED = "ClassifyOperationStarterOutstandingOwedIdle"
RESUME = "ClassifyOperationStarterResumeAdmissibleIdle"
HOLDS_FACT = "(operation_id \\in DOMAIN op_starter_jobs)"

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

def _guard(arm, needle, rewrite):
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if line.startswith("    /\\ ") and "'" not in line and needle in line]
        assert len(hits) == 1, f"expected one guard with {needle!r} in {arm}, found {len(hits)}"
        lines[hits[0]:hits[0] + 1] = rewrite(lines[hits[0]])
        return "\n".join(lines)
    _replace_body(arm, edit)

def drop_guard(arm, needle):
    """Delete the one guard line of the arm that contains `needle`."""
    _guard(arm, needle, lambda line: [])

def drop_exact_guard(arm, guard):
    """Delete the guard line of the arm that is exactly `guard`."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line == "    /\\ " + guard]
        assert len(hits) == 1, f"expected one guard {guard!r} in {arm}, found {len(hits)}"
        del lines[hits[0]]
        return "\n".join(lines)
    _replace_body(arm, edit)

def replace_guard(arm, needle, replacement):
    """Put `replacement` in place of the one guard of the arm that contains `needle`."""
    _guard(arm, needle, lambda line: ["    /\\ " + replacement])

def replace_in_guard(arm, needle, old, new):
    """Replace every `old` by `new` inside the one guard of the arm that contains `needle`."""
    def rewrite(line):
        assert old in line, f"{old!r} is not in the guard with {needle!r} of {arm}"
        return [line.replace(old, new)]
    _guard(arm, needle, rewrite)

def save():
    open(path, "w").write(text)
PY

  # usage: mutate <name> <"Invariant"|"Action property"> <audit property> <python edit> [extra tlc args...]
  # Checks the mutated model in ${mutant_spec} (the narrow space unless a
  # defect says otherwise) with that one audit property (and every generated
  # invariant) and requires TLC to refuse it with that property.
  mutant_spec=AuditPathSpec
  mutate() {
    local name="$1" kind="$2" property="$3" edit="$4"
    shift 4
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    printf '%s\n%s\nsave()\n' "${mutant_prelude}" "${edit}" | MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    if [[ "${kind}" == "Invariant" ]]; then
      write_cfg "${cfg}" "${mutant_spec}" "" "${property}"
    else
      write_cfg "${cfg}" "${mutant_spec}" "${property}" ""
    fi
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: ${kind} ${property} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${property} (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused by ${kind} ${property} (tlc exit ${status})"
  }

  # A declaration without its kind guard: a job wait would name a starter.
  mutate declare_ignores_kind "Action property" AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard(DECLARE, "Some(\"BackgroundToolOp\")")' "$@"
  # A declaration without its status guard: an operation that is being
  # retired would be given a starter (one that has ended is still refused by
  # its feed entry).
  mutate declare_ignores_status "Action property" AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard(DECLARE, "Some(\"Provisioning\")")' "$@"
  # A declaration without its job guard: the fact would name no job.
  mutate declare_unnamed_job "Action property" AuditDeclareOnlyForLiveBackgroundToolOperation \
    'drop_guard(DECLARE, "(job_id # \"\")")' "$@"
  # The Withdraws arm without its status guard: a late settlement would
  # change the answer for an end already stored.
  mutate withdraw_after_the_end "Action property" AuditWithdrawRemovesOnlyBeforeTheEnd \
    'drop_guard(WITHDRAWS, "Some(\"Provisioning\")")' "$@"
  # The Withdraws arm that never removes: an end no live attempt observed
  # would still continue the agent.
  mutate withdraw_never_removes "Action property" AuditWithdrawRemovesOnlyBeforeTheEnd \
    'keep_var(WITHDRAWS, "op_starter_jobs")' "$@"
  # The Withdraws arm without its end guard: an end the job's own attempt
  # observed would lose the fact, and the agent its turn.
  mutate withdraw_for_an_observed_end "Invariant" AuditSettleAnswersExactly \
    'drop_guard(WITHDRAWS, "end_kind")' "$@"
  # The Keeps arm for any cancelled end: a cancel entry that ended a job no
  # attempt was running would keep the fact.
  mutate cancel_entry_keeps_the_fact "Invariant" AuditSettleAnswersExactly \
    'replace_in_guard(KEEPS, "end_kind", "((end_kind = \"Cancelled\") /\\ (applied_by = \"LiveAttempt\"))", "(end_kind = \"Cancelled\")")' "$@"
  # The Keeps arm that removes the fact: an end its attempt observed would
  # continue nothing.
  mutate keeps_arm_removes_the_fact "Invariant" AuditOnlyTheWithdrawArmRemoves \
    'frame_with(KEEPS, "op_starter_jobs", "MapRemove(op_starter_jobs, operation_id)")' "$@"
  # The AfterEnd arm that removes the fact: a late settlement would change
  # the answer for an end already stored.
  mutate after_end_arm_removes_the_fact "Invariant" AuditOnlyTheWithdrawArmRemoves \
    'frame_with(AFTER_END, "op_starter_jobs", "MapRemove(op_starter_jobs, operation_id)")' "$@"
  # A recovery that writes the fact: a record read back after a restart
  # would name a starter.
  mutate recovery_writes_the_fact "Action property" AuditOnlyADeclarationWritesAFact \
    'set_update("RecoverOpRecordIdle", "op_starter_jobs", "MapSet(op_starter_jobs, operation_id, \"job_1\")")' "$@"
  # An eviction that keeps the fact.
  mutate evict_keeps_the_fact "Action property" AuditEvictRemovesTheFact \
    'keep_var("EvictCompletedOpIdle", "op_starter_jobs")' "$@"
  # A collect that drops the fact: the end of a collected operation would no
  # longer continue the agent.
  mutate collect_drops_the_fact "Action property" AuditFactGoesOnlyWithItsOperation \
    'frame_with("CollectCompletedOpIdle", "op_starter_jobs", "MapRemove(op_starter_jobs, operation_id)")' "$@"
  # A rollback that keeps the fact: it would name an operation the instance
  # no longer holds, and no step could remove it.
  mutate rollback_keeps_the_fact "Invariant" AuditFactNamesAHeldOperation \
    'keep_var("RollbackUnreturnedOpIdle", "op_starter_jobs")' "$@"
  # A registration that keeps a fact: a later operation of the same id would
  # begin with an earlier operation's starter.
  mutate registration_keeps_a_kept_fact "Action property" AuditOperationBeginsWithoutAFact \
    'keep_var("RegisterOpAcceptedIdle", "op_starter_jobs")' "$@"
  # A recovered record that keeps a fact: a record read back would name a
  # starter.
  mutate recovery_keeps_a_kept_fact "Action property" AuditOperationBeginsWithoutAFact \
    'keep_var("RecoverOpRecordIdle", "op_starter_jobs")' "$@"
  # A continuation classifier that answers yes without the fact: the end of
  # an operation nobody declared would continue the agent.
  mutate continues_without_the_fact "Invariant" AuditContinuationAnswersExactly \
    'drop_exact_guard(CONTINUES, HOLDS_FACT)' "$@"
  # A continuation classifier that answers yes for any stored end: an end
  # the registry made itself (aborted, retired, terminated) would continue
  # the agent.
  mutate continues_for_any_stored_end "Invariant" AuditContinuationAnswersExactly \
    'replace_guard(CONTINUES, "Some(\"Completed\")", "(operation_id \\in DOMAIN completion_feed_terminal_outcomes)")' "$@"
  # An outstanding classifier that answers yes without the fact: an
  # operation nobody declared would keep the registration serving.
  mutate owed_without_the_fact "Invariant" AuditOutstandingAnswersExactly \
    'drop_exact_guard(OWED, HOLDS_FACT)' "$@"
  # An outstanding classifier that ignores the wake's cursor: an end the
  # wake has taken would keep the registration serving for ever.
  mutate owed_after_the_wake_took_the_end "Invariant" AuditOutstandingAnswersExactly \
    'replace_in_guard(OWED, "completion_runtime_injected_cursor", "> completion_runtime_injected_cursor", "> 0")' "$@"
  # The same for the agent's own boundary.
  mutate owed_after_the_boundary_took_the_end "Invariant" AuditOutstandingAnswersExactly \
    'replace_in_guard(OWED, "completion_agent_applied_cursor", "> completion_agent_applied_cursor", "> 0")' "$@"
  # A declaration that records no work: a fact whose starter's work the
  # machine does not know.
  mutate declare_records_no_work "Invariant" AuditWorkFollowsTheFact \
    'keep_var(DECLARE, "op_starter_work")' "$@"
  # A rollback that keeps the work: work held for an operation that holds
  # no fact.
  mutate rollback_keeps_the_work "Invariant" AuditWorkFollowsTheFact \
    'keep_var("RollbackUnreturnedOpIdle", "op_starter_work")' "$@"
  # A resume classifier without its work guard: an end would resume work
  # the starter did not keep.
  mutate resume_for_unbound_work "Invariant" AuditResumeAnswersExactly \
    'drop_guard(RESUME, "Some(\"Retained\")")' "$@"
  # A resume classifier that ignores the boundary's cursor: an end the
  # agent's own boundary has taken would resume the work once more.
  mutate resume_after_the_boundary_took_the_end "Invariant" AuditResumeAnswersExactly \
    'replace_in_guard(RESUME, "completion_agent_applied_cursor", "> completion_agent_applied_cursor", "> 0")' "$@"
  # The next two defects need a completion sequence that another operation
  # raised, so they are checked in the whole space.
  mutant_spec=AuditSpec
  # A recovered feed entry that keeps the fact: an operation that has not
  # ended would hold the fact beside a completed stored end, and Continues
  # would answer for it.
  mutate feed_entry_recovery_keeps_the_fact "Invariant" AuditContinuesOnlyForAnEndedOperation \
    'keep_var("RecoverCompletionFeedEntryIdle", "op_starter_jobs")' "$@"
  # A declaration for an id that already has a feed entry: the same pair,
  # built the other way round.
  mutate declare_over_a_feed_entry "Invariant" AuditContinuesOnlyForAnEndedOperation \
    'drop_guard(DECLARE, "DOMAIN completion_feed_sequences")' "$@"
fi
echo "operation starter job audit passed at model_step_count <= ${max_steps}"
