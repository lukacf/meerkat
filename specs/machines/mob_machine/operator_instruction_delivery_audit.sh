#!/usr/bin/env bash
# TLC audit of the MobMachine operator-instruction region: the mob's desired
# records, the owed computation, each member's delivery facts and the fork
# lineage a record written for a member and its forks follows, checked on
# the generated model as the shell drives it.
#
# usage: operator_instruction_delivery_audit.sh [--mutants] [extra tlc args...]
#
# Derives the TLC configs from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's
# properties, its generation bounds and its VIEW, which leaves out the four
# counters no guard reads (model_step_count, topology_epoch and the identity
# life marker, identity_life_resets and identity_life_ends); each run
# explores its whole reachable space under its generation bound. It first
# checks that the generated model defines every arm the audit drives with the
# parameters it passes, the target predicate with the text two mutants
# replace, the lineage record's Stopped arm as its Running arm in the other
# phase, and still reads none of the counters anywhere else,
# so a renamed arm or field fails the run instead of a vacuous pass. Then:
# - the attempt run (AuditAttemptSpec), write run (AuditWriteSpec), seat
#   run (AuditSeatSpec) and fork run (AuditForkSpec) each over
#   their whole space with TLC coverage: each must finish without an error and
#   fire every action of its covered list (each generated at least one
#   successor state);
# - one run per reachability witness, with that witness's negation as an
#   extra invariant (a state goal) or action property (a step goal),
#   requiring TLC to report exactly that violation;
# - with --mutants, nineteen defects seeded into a copy of the generated
#   model: seventeen refused by the property each targets, checked as the
#   run's only property:
#     profile_check_dropped (the target predicate selects every member for a
#       profile target) by AuditWriteOwesExactlyTheSelected;
#     member_retarget_forgets_leaver (a member-targeted record that moves to
#       another member owes only the member it moves to) by
#       AuditWriteOwesExactlyTheSelected;
#     fork_not_owed, fork_not_owed_by_higher_revision, fork_not_owed_by_revoke
#       and fork_not_owed_by_replay (a new record, a higher revision, a
#       revoke and a replay of a record for a member and its forks owe only
#       the member it names: the walk of the lineage dropped) by
#       AuditWriteOwesExactlyTheSelected;
#     plain_member_record_leaks_to_forks (the target predicate's fork
#       disjunct ignores the kind, so a record for a member alone also
#       selects its forks) by AuditWriteOwesExactlyTheSelected;
#     fork_owed_stays_blocked (a higher revision owes a blocked fork and
#       leaves it blocked) by AuditOwedIsSeatedAndUnblocked;
#     lineage_record_forgets_to_owe (a lineage record owes its member
#       nothing) by AuditLineageRecordOwesTheGeneration;
#     lineage_recorded_after_snapshot (the lineage record's guard on a
#       recorded snapshot dropped) by AuditLineageOnlyBeforeASnapshot;
#     lineage_names_itself (the lineage record's guard on the root being
#       another name dropped) by the generated
#       invariant member_instruction_lineage_names_another_member;
#     lineage_root_looked_up_again (a lineage record whose root holds an
#       entry itself writes that entry's root instead of the root it was
#       given) by AuditLineageRecordWritesTheGivenRoot;
#     seat_drops_lineage (a seat removes the name's lineage entry, so a
#       second seat of a fork forgets its root) by
#       AuditLineageKeptUnlessRecordedOrEnded;
#     lineage_survives_identity_end (the end of an identity keeps its lineage
#       entry) by AuditIdentityEndLeavesNoLineage;
#     unborn_seat_delivered (the prepared delivery's born-session guard
#       dropped) by AuditDeliversOnlyToBoundBornMembers;
#     seat_forgets_to_owe (a replayed seat owes nothing) by
#       AuditSeatOwesTheGeneration;
#     unseat_keeps_owed (a replayed retirement keeps the obligation) by
#       AuditUnseatLeavesNoFact;
#   and two that must leave a witness unreachable: deliver_only_live (a
#   delivery prepared only for a Live member, as a shell that woke members
#   to deliver would need) the DormantDeliverable witness, and
#   release_ignores_retiring_session (the release verdict sees only a bound
#   session, so a releasing retire, which unbinds its member first, never
#   releases) the RetiringReleasable witness.
# No run uses -continue: a witness run stops at the first state that reaches
# its witness, and a mutant run, whose only property is its target, exactly
# when some reachable state or step of the mutant breaks the target. Each TLC
# run is held to the canonical lane's per-run cap (`TLC_RUN_CAP_SECS`,
# default 900 s, see tlc_run_cap.sh); a run that hits it fails closed as TLC
# INCOMPLETE (exit 3). An anchor this script expects but cannot find fails
# the run.
set -euo pipefail

run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi

# The mob generation bound of each run. The write run's writes and revokes on
# its one slot, at revisions 1 and 2, commit at most two generations (a write
# then a retarget, a re-owing write or a revoke); its bound of 3 only leaves
# room. The seat run and the fork run commit at most two. A deeper bound may
# be run by hand through the environment; the witnesses need at least these.
max_write_generation="${OPERATOR_INSTRUCTION_DELIVERY_AUDIT_MAX_WRITE_GENERATION:-3}"
max_seat_generation="${OPERATOR_INSTRUCTION_DELIVERY_AUDIT_MAX_SEAT_GENERATION:-2}"
max_fork_generation="${OPERATOR_INSTRUCTION_DELIVERY_AUDIT_MAX_FORK_GENERATION:-2}"
if ! [[ "${max_write_generation}" =~ ^[0-9]+$ ]] || (( max_write_generation < 3 )); then
  echo "error: the write run's generation bound must be an integer >= 3" >&2
  exit 2
fi
if ! [[ "${max_seat_generation}" =~ ^[0-9]+$ ]] || (( max_seat_generation < 2 )); then
  echo "error: the seat run's generation bound must be an integer >= 2" >&2
  exit 2
fi
if ! [[ "${max_fork_generation}" =~ ^[0-9]+$ ]] || (( max_fork_generation < 2 )); then
  echo "error: the fork run's generation bound must be an integer >= 2" >&2
  exit 2
fi

# One owed local member. Exercise both phases via the real stop ladder.
attempt_covered_actions=(
  BindMemberInstructionAttemptRunning
  BindMemberInstructionAttemptStopped
)

# Every region arm the write run's domains can enable; each must fire.
write_covered_actions=(
  SetOperatorInstructionNewRunning
  SetOperatorInstructionAdvanceRunning
  SetOperatorInstructionDuplicateRunning
  SetOperatorInstructionStaleRunning
  SetOperatorInstructionConflictRunning
  RevokeOperatorInstructionUnknownSlotRunning
  RevokeOperatorInstructionStaleRunning
  RevokeOperatorInstructionDuplicateRunning
  RevokeOperatorInstructionConflictRunning
  RevokeOperatorInstructionAdvanceRunning
  RecoverOperatorInstructionAppliedRunning
  RecordMemberInstructionLineageRunning
  PrepareMemberInstructionDeliveryNotOwedRunning
  PrepareMemberInstructionDeliveryDeliverRunning
  RecordMemberInstructionTargetNotOwedRunning
  RecordMemberInstructionTargetStaleSessionRunning
  RecordMemberInstructionTargetSupersededRunning
  RecordMemberInstructionTargetCurrentRunning
  RecordMemberInstructionTargetUnmintedRunning
  RefuseMemberInstructionTargetNotOwedRunning
  RefuseMemberInstructionTargetStaleSessionRunning
  RefuseMemberInstructionTargetSupersededRunning
  RefuseMemberInstructionTargetBlockedRunning
)

# The seat run's deferrals, its releasing retire, the release verdict, the
# lineage record and the end of an identity's life; each must fire.
seat_covered_actions=(
  PrepareMemberInstructionDeliveryUnbornRunning
  PrepareMemberInstructionDeliveryUnboundRunning
  PrepareMemberInstructionDeliveryRetiringRunning
  RetireRunningReleasingArchiveOnly
  ResolveMemberInstructionReleaseAuthorizedRunning
  ResolveMemberInstructionReleaseNotNeededRunning
  RecordMemberInstructionLineageRunning
  EndIdentityLifeRunning
)

# The fork run's lineage record, its writes, revoke and replay, and the end
# of an identity's life; each must fire.
fork_covered_actions=(
  RecordMemberInstructionLineageRunning
  EndIdentityLifeRunning
  SetOperatorInstructionNewRunning
  SetOperatorInstructionAdvanceRunning
  RevokeOperatorInstructionAdvanceRunning
  RecoverOperatorInstructionAppliedRunning
)

# A covered arm a run fires only through a named audit wrapper whose
# conjunct restricts it (the replay to the journal's order, the end of a
# life to an unseated identity): TLC's coverage names such an action after
# the wrapper (an action whose body is a conjunction is named after its
# operator), so in that run the arm's coverage is read under the wrapper's
# name. A closed table of <run>:<wrapper>:<arm>; never a match on a
# coverage line's location.
covered_aliases=(
  "write:AuditReplay:RecoverOperatorInstructionAppliedRunning"
  "fork:AuditReplay:RecoverOperatorInstructionAppliedRunning"
  "seat:AuditEndLife:EndIdentityLifeRunning"
  "fork:AuditEndLife:EndIdentityLifeRunning"
)

# The generated target predicate, as the regenerated model prints it: the
# premise requires this exact line, and two mutants replace it.
target_applies_line='operator_instruction_target_applies(kind, profile, member, member_profile, agent_identity, lineage_root) == (IF (kind = "Mob") THEN TRUE ELSE (IF ((kind = "Profile") /\ (member_profile = Some(profile))) THEN TRUE ELSE (IF ((IF (kind = "Member") THEN TRUE ELSE (kind = "MemberAndForks")) /\ (member = Some(agent_identity))) THEN TRUE ELSE ((kind = "MemberAndForks") /\ (lineage_root # None) /\ (lineage_root = member)))))'

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/operator-instruction-delivery-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

# The premise: the generated model defines each arm the audit drives with the
# parameters, in the order, the audit passes them, the target predicate
# two mutants replace, and the lineage record's Stopped arm as its Running
# arm in the other phase (the reason the arm coverage list gives for it).
MODEL="${spec_dir}/model.tla" HELPER="${target_applies_line}" python3 - <<'PY'
import os, re
text = open(os.environ["MODEL"]).read()
write = "slot, revision, digest, body_bytes, target_kind, target_profile, target_member"
revoke = "slot, revision"
prepare = "agent_identity"
record = "agent_identity, session_id, generation"
refuse = "agent_identity, session_id, generation, block"
release = "agent_identity, session_id, disposal"
arms = {
    "RecoverRosterMemberRunning": "agent_identity, agent_runtime_id, fence_token, generation, profile_name, runtime_mode, external_addressable",
    "RecoverMemberSessionBindingFreshRunning": "agent_identity, agent_runtime_id, bridge_session_id, replacing",
    "RecoverMemberSeatSessionUnbornRunning": "agent_identity, agent_runtime_id, unborn",
    "RecoverMemberSeatSessionBornRunning": "agent_identity, agent_runtime_id, unborn",
    "RecoverRosterMemberRetiredRunning": "agent_identity, agent_runtime_id, generation, preserve_machine_topology, preservation_started, session_archived, hosted_incarnation",
    "RetireRunningReleasingArchiveOnly": "mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id",
    "RecordMemberInstructionLineageRunning": "agent_identity, root_identity",
    "RecordMemberInstructionLineageStopped": "agent_identity, root_identity",
    "EndIdentityLifeRunning": "agent_identity",
    "SetOperatorInstructionNewRunning": write,
    "SetOperatorInstructionAdvanceRunning": write,
    "SetOperatorInstructionDuplicateRunning": write,
    "SetOperatorInstructionStaleRunning": write,
    "SetOperatorInstructionConflictRunning": write,
    "RevokeOperatorInstructionUnknownSlotRunning": revoke,
    "RevokeOperatorInstructionStaleRunning": revoke,
    "RevokeOperatorInstructionDuplicateRunning": revoke,
    "RevokeOperatorInstructionConflictRunning": revoke,
    "RevokeOperatorInstructionAdvanceRunning": revoke,
    "RecoverOperatorInstructionAppliedRunning": "slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation",
    "PrepareMemberInstructionDeliveryNotOwedRunning": prepare,
    "PrepareMemberInstructionDeliveryUnbornRunning": prepare,
    "PrepareMemberInstructionDeliveryUnboundRunning": prepare,
    "PrepareMemberInstructionDeliveryRetiringRunning": prepare,
    "PrepareMemberInstructionDeliveryDeliverRunning": prepare,
    "PrepareMemberInstructionDeliveryDeliverStopped": prepare,
    "BindMemberInstructionAttemptRunning": "agent_identity, attempt",
    "BindMemberInstructionAttemptStopped": "agent_identity, attempt",
    "BeginPlacedCompletionLifecycleQuiesceFreshStop": "intent",
    "RecordMemberInstructionTargetNotOwedRunning": record,
    "RecordMemberInstructionTargetStaleSessionRunning": record,
    "RecordMemberInstructionTargetSupersededRunning": record,
    "RecordMemberInstructionTargetCurrentRunning": record,
    "RecordMemberInstructionTargetUnmintedRunning": record,
    "RefuseMemberInstructionTargetNotOwedRunning": refuse,
    "RefuseMemberInstructionTargetStaleSessionRunning": refuse,
    "RefuseMemberInstructionTargetSupersededRunning": refuse,
    "RefuseMemberInstructionTargetBlockedRunning": refuse,
    "ResolveMemberInstructionReleaseAuthorizedRunning": release,
    "ResolveMemberInstructionReleaseNotNeededRunning": release,
}
assert text.count("\nStopRunning ==\n") == 1, "expected generated StopRunning"
for arm, params in arms.items():
    heads = re.findall(r"(?m)^" + arm + r"\(([^)]*)\) ==$", text)
    assert heads == [params], f"expected {arm}({params}) in model.tla, found {heads}"
helper = [line for line in text.split("\n") if line.startswith("operator_instruction_target_applies(")]
assert helper == [os.environ["HELPER"]], (
    f"expected the operator_instruction_target_applies helper of the audit's runner in model.tla, found {helper}"
)

def arm_body(arm):
    start = text.index("\n" + arm + "(") + 1
    return text[start:text.index("\n\n", start)].split("\n")[1:]

running = arm_body("RecordMemberInstructionLineageRunning")
stopped = arm_body("RecordMemberInstructionLineageStopped")
assert [line.replace('"Running"', '"Stopped"') for line in running] == stopped, (
    "RecordMemberInstructionLineageStopped is not RecordMemberInstructionLineageRunning in the other phase"
)
variables = [line for line in text.split("\n") if line.startswith("VARIABLES ")]
assert len(variables) == 1, "expected one VARIABLES line in model.tla"
for name in (
    "operator_instruction_revision",
    "operator_instruction_effect",
    "operator_instruction_target_kind",
    "operator_instruction_target_profile",
    "operator_instruction_target_member",
    "operator_instruction_generation",
    "member_instruction_owed",
    "member_instruction_recorded",
    "member_instruction_blocked",
    "member_instruction_lineage",
    "runtime_retire_pending_sessions",
):
    assert re.search(r"\b" + name + r"\b", variables[0]), f"model.tla declares no variable {name}"
print("premise holds: the generated model defines every operator-instruction arm the audit drives")
PY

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

# The VIEW leaves out model_step_count, topology_epoch and the identity life
# marker (identity_life_resets, identity_life_ends), so the generated
# model must read them nowhere but in their own updates, Init, the UNCHANGED
# frames and the generated profiles' state constraints (which the audit does
# not use). Prints their positions in the `vars` tuple.
view_counter_positions() {
  MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os, re, sys
lines = open(os.environ["MODEL"]).read().split("\n")
allowed = {
    "model_step_count": [
        r"VARIABLES ",
        r"vars == << ",
        r"    /\\ model_step_count = 0$",
        r"    /\\ model_step_count' = model_step_count \+ 1$",
        r"CiStateConstraint == ",
        r"DeepStateConstraint == ",
    ],
    "topology_epoch": [
        r"VARIABLES ",
        r"vars == << ",
        r"    /\\ topology_epoch = 0$",
        r"    /\\ topology_epoch' = ",
        r"UnchangedFrame_[0-9a-f]+ == UNCHANGED << ",
    ],
    "identity_life_resets": [
        r"VARIABLES ",
        r"vars == << ",
        r"    /\\ identity_life_resets = 0$",
        r"    /\\ identity_life_resets' = ",
        r"UnchangedFrame_[0-9a-f]+ == UNCHANGED << ",
    ],
    "identity_life_ends": [
        r"VARIABLES ",
        r"vars == << ",
        r"    /\\ identity_life_ends = ",
        r"    /\\ identity_life_ends' = ",
        r"UnchangedFrame_[0-9a-f]+ == UNCHANGED << ",
        r"CiStateConstraint == ",
        r"DeepStateConstraint == ",
    ],
}
for name, patterns in allowed.items():
    word = re.compile(r"\b" + name + r"\b")
    for number, line in enumerate(lines, 1):
        if word.search(line) and not any(re.match(p, line) for p in patterns):
            sys.exit(f"error: the audit's VIEW leaves out {name}, but model.tla line {number} reads it: {line[:160]}")
tuples = [line for line in lines if line.startswith("vars == << ") and line.endswith(" >>")]
if len(tuples) != 1:
    sys.exit("error: expected one `vars == << ... >>` tuple in model.tla")
names = [name.strip() for name in tuples[0][len("vars == << "):-len(" >>")].split(",")]
for name in allowed:
    if names.count(name) != 1:
        sys.exit(f"error: expected {name} once in the vars tuple of model.tla")
print(" ".join(str(names.index(name) + 1) for name in allowed))
PY
}
view_positions="$(view_counter_positions)"
read -r step_index epoch_index life_resets_index life_ends_index <<<"${view_positions}"

audit_properties="  AuditWriteOwesExactlyTheSelected
  AuditSeatOwesTheGeneration
  AuditUnseatLeavesNoFact
  AuditLineageRecordWritesTheGivenRoot
  AuditLineageRecordOwesTheGeneration
  AuditIdentityEndLeavesNoLineage
  AuditLineageKeptUnlessRecordedOrEnded
  AuditRegionWakesNothing"
audit_invariants="  AuditRecordedWithinGeneration
  AuditOwedIsSeatedAndUnblocked
  AuditDeliversOnlyToBoundBornMembers
  AuditLineageOnlyBeforeASnapshot"

# usage: write_cfg <run> <file> <extra invariant lines> <extra property lines>
# where <run> is write (AuditWriteSpec under AuditWriteConstraint), seat
# (AuditSeatSpec under AuditSeatConstraint) or fork (AuditForkSpec under
# AuditForkConstraint).
write_cfg() {
  local run="$1" cfg="$2" invariants="$3" properties="$4"
  local spec constraint
  case "${run}" in
    attempt) spec="AuditAttemptSpec"; constraint="AuditAttemptConstraint" ;;
    write) spec="AuditWriteSpec"; constraint="AuditWriteConstraint" ;;
    seat) spec="AuditSeatSpec"; constraint="AuditSeatConstraint" ;;
    fork) spec="AuditForkSpec"; constraint="AuditForkConstraint" ;;
    *)
      echo "error: unknown audit run '${run}'" >&2
      exit 1
      ;;
  esac
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION ${spec}" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditStepIndex = ${step_index}
  AuditEpochIndex = ${epoch_index}
  AuditLifeResetsIndex = ${life_resets_index}
  AuditLifeEndsIndex = ${life_ends_index}
  AuditMaxWriteGeneration = ${max_write_generation}
  AuditMaxSeatGeneration = ${max_seat_generation}
  AuditMaxForkGeneration = ${max_fork_generation}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES
${audit_properties}${properties}
INVARIANTS
${audit_invariants}${invariants}" "${cfg}"
  replace_exact_line "CONSTRAINTS" "VIEW AuditView
CONSTRAINTS" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  ${constraint}" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# usage: write_target_cfg <run> <file> <kind> <target>; the run's config with
# <target> as its only invariant (kind Invariant) or only property (kind
# "Action property"), every other invariant and property left out.
write_target_cfg() {
  local run="$1" cfg="$2" kind="$3" target="$4"
  write_cfg "${run}" "${cfg}" "" ""
  CFG="${cfg}" KIND="${kind}" TARGET="${target}" python3 - <<'PY'
import os, re
path, kind, target = os.environ["CFG"], os.environ["KIND"], os.environ["TARGET"]
lines = open(path).read().split("\n")
kept = []
skipping = False
for line in lines:
    if line in ("PROPERTIES", "INVARIANTS"):
        skipping = True
        continue
    if skipping and line.startswith("  "):
        continue
    skipping = False
    kept.append(line)
assert "VIEW AuditView" in kept, f"no VIEW in {path}"
section = {"Invariant": "INVARIANTS", "Action property": "PROPERTIES"}[kind]
at = kept.index("VIEW AuditView")
kept[at:at] = [section, "  " + target]
for keyword in ("SPECIFICATION", "CONSTANTS", "CONSTRAINTS"):
    assert any(re.fullmatch(keyword + r"( .*)?", line) for line in kept), f"{keyword} missing from {path}"
open(path, "w").write("\n".join(kept))
PY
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
extra_tlc_args=("$@")
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "${spec_dir}/../meerkat_machine/tlc_run_cap.sh"

# usage: run_tlc <name> <cfg> <dir> [tlc args...]; leaves the log at
# ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2" dir="$3"
  shift 3
  tlc_status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files next to the specs.
  tlc_run_capped operator_instruction_delivery_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" ${extra_tlc_args[@]+"${extra_tlc_args[@]}"} \
    "${dir}/operator_instruction_delivery_audit.tla" || tlc_status=$?
}

# usage: check_space <run> <covered action...>; runs <run> over its whole
# space with coverage and checks the outcome and the covered actions.
check_space() {
  local run="$1"
  shift
  local cfg="${work_dir}/${run}.cfg"
  local properties=""
  if [[ "${run}" == attempt ]]; then
    properties=$'\n  AuditAttemptSealed'
  fi
  write_cfg "${run}" "${cfg}" "" "${properties}"
  run_tlc "${run}" "${cfg}" "${spec_dir}" -coverage 1
  local log="${work_dir}/${run}.log"
  cat "${log}"
  if [[ "${tlc_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${log}"; then
    echo "error: operator-instruction delivery audit ${run} run failed (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  local distinct
  distinct="$(sed -nE 's/^[0-9]+ states generated, ([0-9]+) distinct states found, 0 states left on queue\.$/\1/p' \
    "${log}" | tail -1)"
  if [[ -z "${distinct}" ]]; then
    echo "error: the ${run} run reported no final distinct-state count" >&2
    exit 1
  fi
  echo "${run} distinct states: ${distinct}"

  # TLC prints a coverage block every minute and one at the end; read the
  # last. An action's line is
  # `<Action line L, col C to line L, col C of module model>: D:T`, with D the
  # new distinct states it found and T the successor states it generated; an
  # arm that changes nothing the VIEW keeps (a verdict) finds no new state,
  # so T counts. An arm of covered_aliases is read under its wrapper's name.
  local coverage="${work_dir}/${run}-coverage.txt"
  awk '/^The coverage statistics at / { block = ""; next } { block = block $0 "\n" } END { printf "%s", block }' \
    "${log}" > "${coverage}"
  local action generated named alias
  for action in "$@"; do
    named="${action}"
    for alias in "${covered_aliases[@]}"; do
      if [[ "${alias%%:*}" == "${run}" && "${alias##*:}" == "${action}" ]]; then
        named="${alias#*:}"
        named="${named%%:*}"
      fi
    done
    generated="$(awk -v head="<${named} line " '
      index($0, head) == 1 && $0 ~ / of module (model|operator_instruction_delivery_audit)( \([0-9 ]+\))?>: [0-9]+:[0-9]+$/ {
        split($NF, counts, ":"); total += counts[2]; found = 1
      }
      END { if (found) print total }' "${coverage}")"
    if [[ -z "${generated}" || "${generated}" == "0" ]]; then
      echo "error: ${run} run: ${action} never fired (coverage of ${named}: '${generated:-absent}')" >&2
      exit 1
    fi
    if [[ "${named}" == "${action}" ]]; then
      echo "covered ${action}: ${generated} successor states"
    else
      echo "covered ${action} through ${named}: ${generated} successor states"
    fi
  done
}

check_space attempt "${attempt_covered_actions[@]}"
check_space write "${write_covered_actions[@]}"
check_space seat "${seat_covered_actions[@]}"
check_space fork "${fork_covered_actions[@]}"

# Each witness is <run>:<kind>:<name>: a state goal's negation joins the
# invariants, a step goal's negation ([][~step]_vars) joins the properties.
# The whole-space runs showed every property holds, so a witness run stops
# at the first state or step that reaches its witness.
for witness in \
  "write:Action property:ProfileWriteOwesOne" \
  "write:Action property:RetargetOwesLeaver" \
  "write:Action property:MemberRetargetOwesBoth" \
  "write:Action property:RecordedReowed" \
  "write:Action property:BlockedThenUnblocked" \
  "write:Action property:RecordCloses" \
  "write:Action property:ForkWriteOwesFork" \
  "write:Action property:MemberWriteSkipsFork" \
  "write:Action property:LineageRecordOwes" \
  "write:Invariant:DormantDeliverable" \
  "seat:Action property:SeatAfterWriteOwed" \
  "seat:Action property:UnseatDropsFacts" \
  "seat:Action property:IdentityEndDropsLineage" \
  "seat:Action property:ForkOwedWithoutSeatedRoot" \
  "seat:Invariant:UnbornOwedDeferred" \
  "seat:Invariant:UnboundOwedDeferred" \
  "seat:Invariant:RetiringReleasable" \
  "fork:Invariant:RootHoldsAnEntry" \
  "fork:Action property:ForkOfForkFollowsTheFirstMember" \
  "fork:Action property:ForkRecordSkipsSiblingFork" \
  "fork:Action property:ReseatKeepsLineage" \
  "fork:Action property:ReseatedForkOwedByRootRecord" \
  "fork:Action property:LineageRecordRepeated" \
  "fork:Action property:ForkWriteSkipsBystander"; do
  run="${witness%%:*}"
  rest="${witness#*:}"
  kind="${rest%%:*}"
  name="${rest#*:}"
  cfg="${work_dir}/witness-${name}.cfg"
  if [[ "${kind}" == "Invariant" ]]; then
    write_cfg "${run}" "${cfg}" "
  NotAuditWitness${name}" ""
  else
    write_cfg "${run}" "${cfg}" "" "
  NotAuditWitness${name}"
  fi
  run_tlc "witness-${name}" "${cfg}" "${spec_dir}"
  log="${work_dir}/witness-${name}.log"
  if ! grep -q "Error: ${kind} NotAuditWitness${name} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${name} is not reachable (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${name} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # usage: seed_mutant <name> <arm> <anchor> <new line> [<anchor> <new line>...]
  # Copies the specs into the mutant's directory and replaces the one line of
  # <arm> (an action or a helper operator of the generated model) that
  # contains each <anchor> with its <new line>.
  seed_mutant() {
    local name="$1" arm="$2"
    shift 2
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/operator_instruction_delivery_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" ARM="${arm}" python3 - "$@" <<'PY'
import os, sys
path, arm = os.environ["MODEL"], os.environ["ARM"]
edits = sys.argv[1:]
assert edits and len(edits) % 2 == 0, "edits come in (anchor, new line) pairs"
text = open(path).read()
start = text.index("\n" + arm + "(") + 1
end = text.index("\n\n", start)
lines = text[start:end].split("\n")
for anchor, line in zip(edits[0::2], edits[1::2]):
    hits = [i for i, current in enumerate(lines) if anchor in current]
    assert len(hits) == 1, f"expected one line with {anchor!r} in {arm}, found {len(hits)}"
    lines[hits[0]] = line
text = text[:start] + "\n".join(lines) + text[end:]
open(path, "w").write(text)
PY
  }

  # usage: refuse_mutant <run> <name> <kind> <target>
  # Runs <run> over the seeded mutant <name> with <target> as its only
  # invariant or property, and requires TLC to report it violated.
  refuse_mutant() {
    local run="$1" name="$2" kind="$3" target="$4"
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_target_cfg "${run}" "${cfg}" "${kind}" "${target}"
    run_tlc "mutant-${name}" "${cfg}" "${work_dir}/mutant-${name}"
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: ${kind} ${target} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${target} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    local depth
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "mutant ${name} refused by ${target} in ${depth} states"
  }

  # usage: mutate <run> <name> <kind> <target> <arm> <anchor> <new line>...
  # Seeds the mutant, runs <run> with <target> as its only invariant or
  # property, and requires TLC to report it violated.
  mutate() {
    local run="$1" name="$2" kind="$3" target="$4"
    shift 4
    seed_mutant "${name}" "$@"
    refuse_mutant "${run}" "${name}" "${kind}" "${target}"
  }

  # usage: mutate_unreachable <run> <name> <witness> <arm> <anchor> <new line>...
  # Seeds the mutant and requires the state goal <witness> to be unreachable
  # in it: TLC finishes without an error with the witness's negation as an
  # extra invariant.
  mutate_unreachable() {
    local run="$1" name="$2" witness="$3"
    shift 3
    seed_mutant "${name}" "$@"
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${run}" "${cfg}" "
  NotAuditWitness${witness}" ""
    run_tlc "mutant-${name}" "${cfg}" "${work_dir}/mutant-${name}"
    local log="${work_dir}/mutant-${name}.log"
    if [[ "${tlc_status}" != "0" ]] \
      || ! grep -q "Model checking completed. No error has been found." "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} still reaches witness ${witness} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    echo "mutant ${name} makes witness ${witness} unreachable"
  }

  # The target predicate selects every member for a profile target.
  mutate write profile_check_dropped "Action property" AuditWriteOwesExactlyTheSelected \
    operator_instruction_target_applies 'member_profile = Some(profile)' \
    'operator_instruction_target_applies(kind, profile, member, member_profile, agent_identity, lineage_root) == (IF (kind = "Mob") THEN TRUE ELSE (IF (kind = "Profile") THEN TRUE ELSE (IF ((IF (kind = "Member") THEN TRUE ELSE (kind = "MemberAndForks")) /\ (member = Some(agent_identity))) THEN TRUE ELSE ((kind = "MemberAndForks") /\ (lineage_root # None) /\ (lineage_root = member)))))'
  # The target predicate's fork disjunct ignores the kind: a record for a
  # member alone also selects the members forked from it. A member record
  # retargeted to a profile searches the seats with the predicate, so a fork
  # of the member under another profile would be owed the slot's revoke.
  mutate write plain_member_record_leaks_to_forks "Action property" AuditWriteOwesExactlyTheSelected \
    operator_instruction_target_applies 'lineage_root = member' \
    'operator_instruction_target_applies(kind, profile, member, member_profile, agent_identity, lineage_root) == (IF (kind = "Mob") THEN TRUE ELSE (IF ((kind = "Profile") /\ (member_profile = Some(profile))) THEN TRUE ELSE (IF ((IF (kind = "Member") THEN TRUE ELSE (kind = "MemberAndForks")) /\ (member = Some(agent_identity))) THEN TRUE ELSE ((lineage_root # None) /\ (lineage_root = member)))))'
  # A member-targeted record that moves to another member owes only the
  # member it moves to: the lookup of the member it leaves is dropped, so
  # that member's session would keep the record. The arm looks its two
  # members up instead of searching the seats; the edit replaces the four
  # places where it owes the record's earlier member (one per branch on
  # whether the new member is seated, with and without the walk of the
  # lineage for a target that includes forks).
  seed_mutant_owed_lookup() {
    local name="$1" arm="$2"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/operator_instruction_delivery_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" ARM="${arm}" python3 - <<'PY'
import os, re
path, arm = os.environ["MODEL"], os.environ["ARM"]
text = open(path).read()
start = text.index("\n" + arm + "(") + 1
end = text.index("\n\n", start)
body = text[start:end]
earlier_member_owed = re.compile(
    r'MapSet\(member_instruction_owed, \(IF "value" \\in DOMAIN \(IF \(slot \\in DOMAIN operator_instruction_target_member\)'
    r'(?:(?!MapSet\().)*?\["value"\] ELSE None\), \(operator_instruction_generation \+ 1\)\)'
)
body, count = earlier_member_owed.subn("member_instruction_owed", body)
assert count == 4, f"expected the earlier member owed in four places of {arm}, found {count}"
open(path, "w").write(text[:start] + body + text[end:])
PY
  }
  seed_mutant_owed_lookup member_retarget_forgets_leaver SetOperatorInstructionAdvanceRunning
  refuse_mutant write member_retarget_forgets_leaver "Action property" AuditWriteOwesExactlyTheSelected
  # A record for a member and its forks owes (or unblocks) only the member
  # it names: the arm's walk of the lineage map, the generated loop helper
  # of <arm> over the lineage's keys for <fact> (owed or blocked), returns
  # what it was given.
  seed_mutant_lineage_walk_dropped() {
    local name="$1" arm="$2" fact="$3"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/operator_instruction_delivery_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" ARM="${arm}" FACT="${fact}" python3 - <<'PY'
import os, re
path, arm, fact = os.environ["MODEL"], os.environ["ARM"], os.environ["FACT"]
text = open(path).read()
walk = re.compile(
    r"(?m)^(" + re.escape(arm) + r"_ForEach[0-9]+_member_instruction_" + re.escape(fact)
    + r"\(acc, remaining[^)]*\)) == IF remaining = \{\} THEN acc ELSE LET item == CHOOSE x \\in remaining : TRUE IN LET child_id == item IN .*member_instruction_lineage\[child_id\].*$"
)
text, count = walk.subn(lambda found: found.group(1) + " == acc", text)
assert count == 1, f"expected one walk of the lineage for {fact} in {arm}, found {count}"
open(path, "w").write(text)
PY
  }
  seed_mutant_lineage_walk_dropped fork_not_owed SetOperatorInstructionNewRunning owed
  refuse_mutant write fork_not_owed "Action property" AuditWriteOwesExactlyTheSelected
  seed_mutant_lineage_walk_dropped fork_not_owed_by_higher_revision SetOperatorInstructionAdvanceRunning owed
  refuse_mutant write fork_not_owed_by_higher_revision "Action property" AuditWriteOwesExactlyTheSelected
  seed_mutant_lineage_walk_dropped fork_not_owed_by_revoke RevokeOperatorInstructionAdvanceRunning owed
  refuse_mutant write fork_not_owed_by_revoke "Action property" AuditWriteOwesExactlyTheSelected
  seed_mutant_lineage_walk_dropped fork_not_owed_by_replay RecoverOperatorInstructionAppliedRunning owed
  refuse_mutant write fork_not_owed_by_replay "Action property" AuditWriteOwesExactlyTheSelected
  # A higher revision that owes a blocked fork leaves it blocked.
  seed_mutant_lineage_walk_dropped fork_owed_stays_blocked SetOperatorInstructionAdvanceRunning blocked
  refuse_mutant write fork_owed_stays_blocked Invariant AuditOwedIsSeatedAndUnblocked
  # A lineage record owes its member nothing.
  mutate write lineage_record_forgets_to_owe "Action property" AuditLineageRecordOwesTheGeneration \
    RecordMemberInstructionLineageRunning "member_instruction_owed' =" \
    "    /\\ member_instruction_owed' = member_instruction_owed"
  # A lineage is recorded for a member whose session recorded a snapshot: the
  # guard dropped.
  mutate write lineage_recorded_after_snapshot Invariant AuditLineageOnlyBeforeASnapshot \
    RecordMemberInstructionLineageRunning 'DOMAIN member_instruction_recorded' \
    '    /\ TRUE'
  # A lineage is recorded with the member itself as its root: the guard on
  # the root being another name dropped.
  mutate write lineage_names_itself Invariant member_instruction_lineage_names_another_member \
    RecordMemberInstructionLineageRunning '(agent_identity # root_identity)' \
    '    /\ TRUE'
  # A lineage record whose root holds an entry itself looks that root up
  # again and writes its root: the entry is no longer the root the record
  # was given, so a replay could differ from the live record.
  mutate fork lineage_root_looked_up_again "Action property" AuditLineageRecordWritesTheGivenRoot \
    RecordMemberInstructionLineageRunning "member_instruction_lineage' =" \
    "    /\\ member_instruction_lineage' = IF root_identity \\in DOMAIN member_instruction_lineage THEN MapSet(member_instruction_lineage, agent_identity, member_instruction_lineage[root_identity]) ELSE MapSet(member_instruction_lineage, agent_identity, root_identity)"
  # A seat removes the name's lineage entry: a fork seated again after an
  # unseat that kept its identity forgets its root. The seat arm leaves the
  # lineage to its frame, so the edit takes the variable out of the arm's
  # frame and adds the removal.
  seed_mutant_frame_variable() {
    local name="$1" arm="$2" variable="$3" line="$4"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/operator_instruction_delivery_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" ARM="${arm}" VARIABLE="${variable}" LINE="${line}" python3 - <<'PY'
import os, re
path, arm, variable, line = (os.environ[key] for key in ("MODEL", "ARM", "VARIABLE", "LINE"))
text = open(path).read()
start = text.index("\n" + arm + "(") + 1
end = text.index("\n\n", start)
lines = text[start:end].split("\n")
frames = [i for i, current in enumerate(lines) if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", current)]
assert len(frames) == 1, f"expected one frame line in {arm}, found {len(frames)}"
assert not any(variable + "'" in current for current in lines), f"{arm} already updates {variable}"
frame = lines[frames[0]][len("    /\\ "):]
definitions = re.findall(r"(?m)^" + frame + r" == UNCHANGED << (.*) >>$", text)
assert len(definitions) == 1, f"expected one definition of {frame}, found {len(definitions)}"
names = [name.strip() for name in definitions[0].split(",")]
assert names.count(variable) == 1, f"{frame} does not hold {variable} once"
names.remove(variable)
lines[frames[0]:frames[0] + 1] = [line, "    /\\ UNCHANGED << " + ", ".join(names) + " >>"]
open(path, "w").write(text[:start] + "\n".join(lines) + text[end:])
PY
  }
  seed_mutant_frame_variable seat_drops_lineage RecoverRosterMemberRunning member_instruction_lineage \
    "    /\\ member_instruction_lineage' = MapRemove(member_instruction_lineage, agent_identity)"
  refuse_mutant fork seat_drops_lineage "Action property" AuditLineageKeptUnlessRecordedOrEnded
  # The end of an identity keeps its lineage entry.
  mutate seat lineage_survives_identity_end "Action property" AuditIdentityEndLeavesNoLineage \
    EndIdentityLifeRunning "member_instruction_lineage' =" \
    "    /\\ member_instruction_lineage' = member_instruction_lineage"
  # A delivery is prepared for an unborn seat: the born-session guard dropped.
  mutate seat unborn_seat_delivered Invariant AuditDeliversOnlyToBoundBornMembers \
    PrepareMemberInstructionDeliveryDeliverRunning 'member_seat_session_unborn' \
    '    /\ TRUE'
  # A replayed seat owes the member nothing.
  mutate seat seat_forgets_to_owe "Action property" AuditSeatOwesTheGeneration \
    RecoverRosterMemberRunning "member_instruction_owed' =" \
    "    /\\ member_instruction_owed' = MapRemove(member_instruction_owed, agent_identity)"
  # A replayed retirement keeps the member's obligation.
  mutate seat unseat_keeps_owed "Action property" AuditUnseatLeavesNoFact \
    RecoverRosterMemberRetiredRunning "member_instruction_owed' =" \
    "    /\\ member_instruction_owed' = member_instruction_owed"
  # A delivery is prepared only for a Live member, as a shell that woke a
  # member to deliver to it would need: no Dormant member's delivery remains.
  mutate_unreachable write deliver_only_live DormantDeliverable \
    PrepareMemberInstructionDeliveryDeliverRunning 'member_session_bindings' \
    '    /\ ((agent_identity \in DOMAIN member_session_bindings) /\ (agent_identity \in DOMAIN member_materialization) /\ (member_materialization[agent_identity] = "Live"))'
  # The release verdict sees only a bound session: a releasing retire unbinds
  # its member before the member's session is disposed of, so its session
  # is never released.
  mutate_unreachable seat release_ignores_retiring_session RetiringReleasable \
    ResolveMemberInstructionReleaseAuthorizedRunning 'runtime_retire_pending_sessions' \
    '    /\ ((IF (agent_identity \in DOMAIN member_session_bindings) THEN Some(member_session_bindings[agent_identity]) ELSE None) = Some(session_id))'
fi
echo "operator-instruction delivery audit passed"
