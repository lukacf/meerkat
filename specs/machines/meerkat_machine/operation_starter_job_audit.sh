#!/usr/bin/env bash
# Bounded TLC audit of the starter fact of a background job (op_starter_jobs,
# op_starter_work), of the three classifiers that answer from it and of the
# hold on the eviction of an owed end (op_starter_delivery_refused).
#
# usage: operation_starter_job_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's twelve
# invariants, its twelve action properties and its step bound, and checks them
# over the whole bounded space (AuditSpec, two operation ids), comparing
# states by the machine's variables alone (VIEW AuditMachineView; refused
# when the module reads one of its own variables unprimed). It then runs
# the audit's narrow space (AuditPathSpec, one operation id, whose steps are
# steps of the whole space) once per reachability witness, with that
# witness's negation as an extra action property (a step goal) or invariant
# (a state goal), and requires TLC to report exactly that violation, so the
# properties are not vacuous. With --mutants it then seeds forty-three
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
# entry; for the hold: an eviction without its hold guard and one that
# keeps the mark, a Held arm that answers for a refused end, for Unbound
# work or after the boundary took the end, a collect without its hold
# guard, a collect's Held arm that answers for a refused end and one that
# drops the work, a release
# that marks before the
# end or without the fact, one with a guard and one that drops the work, an
# end that marks, a collect that drops the mark and one that drops the
# work, and a registration and a recovered record that keep the mark. It
# checks each with the one audit property it breaks
# (and every generated invariant), in the narrow space but for two (a
# recovered feed entry that keeps the fact, a declaration over a feed
# entry), which need a second operation id, and requires TLC to refuse it
# with that property. The two defects that keep the mark need one step
# more than the bound (an end, a release, a collect and then the step under
# test) and are checked at the bound plus one. An anchor this script expects
# but cannot find fails the run.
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
  echo "error: max-steps must be an integer >= 6 (the deepest witness is 6 steps; two seeded defects are checked at the bound plus one)" >&2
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
AuditResumeAnswersExactly
AuditEvictionAnswersExactly
AuditCollectAnswersExactly
AuditARefusedMarkNamesAnEndedStarter
AuditReleaseAnswersForEveryOperation"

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
AuditOperationBeginsWithoutAFact
AuditNoEvictionOfAnOwedEnd
AuditNoCollectOfAnOwedEnd
AuditOnlyTheReleaseMarks
AuditTheReleaseOnlyMarks
AuditAMarkGoesOnlyWithItsOperation
AuditAnOwedEndStaysResumable"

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
# (names one per line). The step bound is ${cfg_steps}: the run's bound, but
# for the seeded defects that say they need one step more.
cfg_steps="${max_steps}"
write_cfg() {
  local cfg="$1" spec="$2" properties="$3" invariants="$4" view="${5:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION ${spec}" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${cfg_steps}" "${cfg}"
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

for name in FactDeclared FactWithdrawn FactEvicted FactKeptThroughCollect \
  EvictionHeldForAnOwedEnd CollectHeldForAnOwedEnd RefusalMarked \
  RefusalBeforeTheEndMarksNothing \
  RefusedEndEvicted TakenEndEvicted; do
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
EVICT = "EvictCompletedOpIdle"
HELD = "EvictCompletedOpHeldIdle"
RELEASE = "ReleaseOperationStarterDeliveryIdle"
COLLECT = "CollectCompletedOpIdle"
COLLECT_HELD = "CollectCompletedOpHeldIdle"
MARK = "op_starter_delivery_refused"
HOLDS_FACT = "(operation_id \\in DOMAIN op_starter_jobs)"
HAS_FEED_ENTRY = "(operation_id \\in DOMAIN completion_feed_sequences)"
MARKED = "(op_starter_delivery_refused \\cup {operation_id})"
UNMARKED = "(op_starter_delivery_refused \\ {operation_id})"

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

def add_guard(arm, guard):
    # Give the arm one more guard, after its phase guard.
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line == "    /\\ phase = \"Idle\""]
        assert len(hits) == 1, f"expected one phase guard in {arm}, found {len(hits)}"
        lines.insert(hits[0] + 1, "    /\\ " + guard)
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
  # The hold on the eviction of an owed end.
  # An eviction without its hold guard: an end whose resume is owed would
  # be evicted, and its turn lost.
  mutate evict_ignores_the_hold "Action property" AuditNoEvictionOfAnOwedEnd \
    'drop_guard(EVICT, MARK)' "$@"
  # An eviction that keeps the mark: a later operation of the same id
  # would begin refused.
  mutate evict_keeps_the_mark "Action property" AuditNoEvictionOfAnOwedEnd \
    'keep_var(EVICT, MARK)' "$@"
  # A Held arm that answers for a refused end: both arms would answer.
  mutate held_arm_for_a_refused_end "Invariant" AuditEvictionAnswersExactly \
    'drop_exact_guard(HELD, "~((operation_id \\in op_starter_delivery_refused))")' "$@"
  # A Held arm without its work guard: an end that resumes nothing would be
  # reported held while it is evicted.
  mutate held_arm_for_unbound_work "Invariant" AuditEvictionAnswersExactly \
    'drop_guard(HELD, "Some(\"Retained\")")' "$@"
  # A Held arm that ignores the boundary's cursor: an end the agent's own
  # boundary has taken would be reported held.
  mutate held_arm_after_the_boundary_took_the_end "Invariant" AuditEvictionAnswersExactly \
    'replace_in_guard(HELD, "completion_agent_applied_cursor", "> completion_agent_applied_cursor", "> 0")' "$@"
  # A collect without its hold guard: a host's drain would remove the
  # record of an end whose resume is owed.
  mutate collect_ignores_the_hold "Action property" AuditNoCollectOfAnOwedEnd \
    'drop_guard(COLLECT, MARK)' "$@"
  # A collect's Held arm that answers for a refused end: both arms would
  # answer, and a drain could leave a refused end in place for good.
  mutate collect_held_arm_for_a_refused_end "Invariant" AuditCollectAnswersExactly \
    'drop_exact_guard(COLLECT_HELD, "~((operation_id \\in op_starter_delivery_refused))")' "$@"
  # A release that marks before the end: a refusal said early would free
  # the end's hold before the end exists.
  mutate release_marks_before_the_end "Invariant" AuditARefusedMarkNamesAnEndedStarter \
    'set_update(RELEASE, MARK, "IF " + HOLDS_FACT + " THEN " + MARKED + " ELSE " + MARK)' "$@"
  # A release that marks an operation nobody declared.
  mutate release_marks_without_the_fact "Invariant" AuditARefusedMarkNamesAnEndedStarter \
    'set_update(RELEASE, MARK, "IF " + HAS_FEED_ENTRY + " THEN " + MARKED + " ELSE " + MARK)' "$@"
  # A release with a guard: a second refusal of the same end is one the
  # machine does not answer. Only a state that holds a mark shows it.
  mutate release_refuses_a_marked_operation "Invariant" AuditReleaseAnswersForEveryOperation \
    'add_guard(RELEASE, "~((operation_id \\in op_starter_delivery_refused))")' "$@"
  # A release that drops the starter's work: the refusal would change what
  # the classifiers answer.
  mutate release_drops_the_work "Action property" AuditTheReleaseOnlyMarks \
    'frame_with(RELEASE, "op_starter_work", "MapRemove(op_starter_work, operation_id)")' "$@"
  # An end that marks: an end would arrive refused, and never be held.
  mutate end_marks_the_delivery_refused "Action property" AuditOnlyTheReleaseMarks \
    'frame_with("CompleteOpIdle", MARK, MARKED)' "$@"
  # A collect that drops the mark: a refusal would be forgotten.
  mutate collect_drops_the_mark "Action property" AuditAMarkGoesOnlyWithItsOperation \
    'frame_with(COLLECT, MARK, UNMARKED)' "$@"
  # A collect that drops the work: a collected operation's fact would stay
  # without the work its declaration named. (A collect is never taken for an
  # owed end, so this no longer costs an owed end its resume.)
  mutate collect_drops_the_work "Invariant" AuditWorkFollowsTheFact \
    'frame_with(COLLECT, "op_starter_work", "MapRemove(op_starter_work, operation_id)")' "$@"
  # A collect's Held arm that drops the work: a drain that leaves an owed
  # end in place would still cost it its resume.
  mutate collect_held_arm_drops_the_work "Action property" AuditAnOwedEndStaysResumable \
    'frame_with(COLLECT_HELD, "op_starter_work", "MapRemove(op_starter_work, operation_id)")' "$@"
  # The next two defects keep a mark for an operation that begins again.
  # A mark needs an end and a release, and the operation must be collected
  # before its id is used again: one step more than the bound.
  cfg_steps="$((max_steps + 1))"
  # A registration that keeps the mark: a later operation of the same id
  # would begin refused.
  mutate registration_keeps_the_mark "Invariant" AuditARefusedMarkNamesAnEndedStarter \
    'keep_var("RegisterOpAcceptedIdle", MARK)' "$@"
  # A recovered record that keeps the mark.
  mutate recovery_keeps_the_mark "Invariant" AuditARefusedMarkNamesAnEndedStarter \
    'keep_var("RecoverOpRecordIdle", MARK)' "$@"
  cfg_steps="${max_steps}"
  # No defect is seeded for the three other arms that remove a mark: a
  # withdrawal and a rollback are taken only before the end and a recovered
  # feed entry only for an operation without a feed entry, and a mark names
  # an ended operation with a feed entry (AuditARefusedMarkNamesAnEndedStarter),
  # so none of them ever meets one.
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
if [[ "${run_mutants}" == "true" ]]; then
  echo "operation starter job audit passed at model_step_count <= ${max_steps} (two seeded defects at $((max_steps + 1)))"
else
  echo "operation starter job audit passed at model_step_count <= ${max_steps}"
fi
