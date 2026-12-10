#!/usr/bin/env bash
# Bounded TLC audit of the latest-wins rule for peer messages: a later peer
# message supersedes the earlier input its admission names only when, at the
# later message's acceptance, that input is tracked, still waits in a lane,
# is not joined to a live boundary and has the later message's batch key (the
# admission arms ResolveAdmissionPlanRequestedQueue,
# ResolveAdmissionPlanRequestedSteer and
# ResolveAdmissionPlanDefaultPeerMessageOrRequest write the plan; QueueAccepted
# and SteerAccepted apply and remove it; SupersedeInput is never enabled).
#
# usage: peer_message_supersede_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then gives the audit five
# input ids, one run, one session and the keys, adds its invariants, its
# properties and its step bound. An anchor this script expects but cannot
# find fails the run. It checks:
#   - safety, in seven configurations (an earlier message waiting in the
#     Steer lane or in the Queue lane beside a going run, or in an idle
#     session; a later message of the same key through every arm with every
#     offer; a later request; a later message of another key, also offering
#     the earlier input; a chain of three messages of one key): a Supersede
#     plan names only a tracked, waiting, unjoined input of the same key and
#     only for a peer message (AuditPlanOnlyForUnreadTracked); no plan is
#     written or stands for an input that is already tracked
#     (AuditNoPlanWrittenForTracked, AuditNoPlanForTracked); an input ends
#     as Superseded only while it waits in a lane under such a plan
#     (AuditSupersedeOnlyPlanned), never once a run has taken it
#     (AuditTakenNeverSuperseded) or a live boundary has joined it
#     (AuditJoinedNeverSuperseded), only in the step that makes tracked the
#     input whose plan named it and that it then names as its superseder
#     (AuditSupersededOnlyAtAccept) and only by an input that is then live
#     or delivered (AuditSupersederLiveAtStep); a Superseded input keeps its
#     terminal kind
#     and the input that superseded it (AuditSupersededEndsWhole), and no
#     tracked input is dropped (AuditNeverDropped); a request and a message
#     of another key supersede nothing (AuditNothingSuperseded), and a
#     message of another key that offers the earlier input is refused
#     (AuditLateNeverAdmitted);
#   - witnesses (TLC must report the goal violated): the supersede through
#     each arm beside a run and in an idle session; a later message admitted
#     beside an earlier one a run has taken, and beside one joined to a live
#     boundary; a request that offers the earlier input admitted; a message
#     of another key admitted when it offers nothing;
#   - stated limits, as witnesses: a replaced message stays ended when the
#     message that replaced it ends undelivered, for two messages and along
#     a chain of three (that run takes a bound of at least 15); a run takes
#     the later message of a key while the earlier one still waits in a
#     lane, for each pair of lanes;
#   - with --mutants, on a copy of the generated model, each seeded defect
#     must make its configuration fail. A removed runtime/phase guard must
#     still violate the receipt invariant with the safety view. In the arms:
#     the plan without its
#     kind test (a request is planned), without its lane test (an input a
#     run has taken is planned), without its lane and tracked tests (an id
#     the machine never admitted is planned), without its lane and
#     live-boundary tests (a joined input is planned), without the batch key
#     test of the offer (another key's input is planned), and without the
#     test that the admitted id is not yet tracked (a tracked input is
#     planned again). In the acceptance: without its lane test (a taken
#     input is superseded), with its lane test loosened to a test that no
#     run has taken the input (an input that ended while the later message
#     waited for its acceptance is superseded), without its lane and
#     live-boundary tests (a joined input is superseded), without its lane
#     and tracked tests under
#     arms that planned an id never admitted (that id gets a phase), without
#     its batch key test under arms that planned another key's input (it is
#     superseded), without the removal of the plan (a plan outlives its
#     planner's acceptance), and with another message of a chain of three
#     recorded as the superseder (a superseded input names a message that
#     did not supersede it). A test that a waiting input implies (tracked,
#     not joined) or that the arms already made (the batch key) changes an
#     outcome only with the other test gone, so each of those defects has a
#     control: the same copy with that one test left standing must pass.
#     SupersedeInput's guards carry no defect: no state enables the action.
# Each TLC run is held to the canonical lane's per-run cap
# (`TLC_RUN_CAP_SECS`, default 900 s, see tlc_run_cap.sh); a run that hits it
# fails closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: peer_message_supersede_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 14 )); then
  echo "error: max-steps must be an integer >= 14 (the deterministic prefix is up to 10 steps and the witnesses need up to four more)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/peer-message-supersede-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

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

# The safety properties and the safety invariants of every configuration.
base_properties="
  AuditPlanOnlyForUnreadTracked
  AuditSupersedeOnlyPlanned
  AuditTakenNeverSuperseded
  AuditJoinedNeverSuperseded
  AuditSupersederLiveAtStep
  AuditSupersededOnlyAtAccept
  AuditNoPlanWrittenForTracked
  AuditNeverDropped"
base_invariants="
  AuditAdmissionRuntimeMatchesPhase
  AuditSupersededEndsWhole
  AuditNoPlanForTracked"

# usage: write_cfg <file> <configuration> <extra invariant lines> [<properties>] [<view>]
#   a configuration is eight words: phase, the earlier input's lane, its key,
#   the later input's key, its kind, the arms, the offers, the chain
#   safety and mutant searches retain the receipt's phase check in their view;
#   witnesses pass an empty view to keep their complete admission receipts
write_cfg() {
  local cfg="$1" configuration="$2" extra="$3" properties="${4-${base_properties}}"
  local view="${5-AuditSafetyView}"
  local phase early_lane early_key late_key late_kind arm offer chain
  read -r phase early_lane early_key late_key late_kind arm offer chain <<<"${configuration}"
  if [[ -z "${chain}" ]]; then
    echo "error: a configuration is eight words, got '${configuration}'" >&2
    exit 1
  fi
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  InputIdValues = {}" '  InputIdValues = {"input_batch", "input_early", "input_late", "input_newest", "input_ghost"}' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "  StringValues = {}" '  StringValues = {"input_batch", "input_early", "input_late", "input_newest", "input_ghost", "key_a", "key_b"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${cfg_steps:-${max_steps}}
  AuditPhaseName = \"${phase}\"
  AuditEarlyLaneName = \"${early_lane}\"
  AuditEarlyKeyName = \"${early_key}\"
  AuditLateKeyName = \"${late_key}\"
  AuditLateKindName = \"${late_kind}\"
  AuditArmName = \"${arm}\"
  AuditOfferName = \"${offer}\"
  AuditChainName = \"${chain}\"" "${cfg}"
  if [[ -n "${properties}" ]]; then
    replace_exact_line "INVARIANTS" "PROPERTIES${properties}
INVARIANTS${base_invariants}${extra}" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "INVARIANTS${base_invariants}${extra}" "${cfg}"
  fi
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
  tlc_run_capped peer_message_supersede_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" peer_message_supersede_audit.tla || status=$?
  grep -E 'states generated|distinct states|is violated|Error:' "${work_dir}/${name}.log" \
    | sed "s/^/[${name}] /" || true
  return "${status}"
}

# The configurations: phase, the earlier input's lane, its key, the later
# input's key, its kind, the arms, the offers, the chain.
same_key_steer="running Steer key_a key_a PeerMessage all any two"
same_key_queue="running Queue key_a key_a PeerMessage all any two"
idle_no_key="idle Queue none none PeerMessage all any two"
request="running Queue key_a key_a PeerRequest all any two"
other_key="running Queue key_a key_b PeerMessage all any two"
other_key_offering="running Queue key_a key_b PeerMessage all early two"
chain_of_three="running Queue key_a key_a PeerMessage queue early three"

nothing_superseded="
  AuditNothingSuperseded"

# usage: safety <name> <configuration> <extra invariants> [extra tlc args...]
safety() {
  local name="$1" configuration="$2" extra="$3"
  shift 3
  local cfg="${work_dir}/${name}.cfg"
  write_cfg "${cfg}" "${configuration}" "${extra}"
  local status=0
  run_tlc "${name}" "${cfg}" "$@" || status=$?
  if [[ "${status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: peer message supersede audit ${name} failed (tlc exit ${status}, bound ${max_steps})" >&2
    exit 1
  fi
}

safety safety-same-key-steer "${same_key_steer}" "" "$@"
safety safety-same-key-queue "${same_key_queue}" "" "$@"
safety safety-idle-no-key "${idle_no_key}" "" "$@"
safety safety-request "${request}" "${nothing_superseded}" "$@"
safety safety-other-key "${other_key}" "${nothing_superseded}" "$@"
safety safety-other-key-offering "${other_key_offering}" "${nothing_superseded}
  AuditLateNeverAdmitted" "$@"
safety safety-chain-of-three "${chain_of_three}" "" "$@"

# usage: witness <name> <configuration> <goal invariant> [extra tlc args...]
witness() {
  local name="$1" configuration="$2" goal="$3"
  shift 3
  local cfg="${work_dir}/${name}.cfg"
  write_cfg "${cfg}" "${configuration}" "
  ${goal}" "" ""
  local status=0
  run_tlc "${name}" "${cfg}" "$@" || status=$?
  if ! grep -q "Error: Invariant ${goal} is violated" "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: peer message supersede audit witness ${name} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  python3 "${spec_dir}/audit_admission_trace.py" "${work_dir}/${name}.log" \
    --output-dir "${MACHINE_AUDIT_TRACE_DIR:-${work_dir}}/peer_message_supersede" \
    --audit-source "${spec_dir}/peer_message_supersede_audit.tla"
  local depth
  depth="$(grep -cE '^State [0-9]+:' "${work_dir}/${name}.log" || true)"
  echo "witness ${name} reached in ${depth} states"
}

for arm in queue steer default; do
  witness "witness-supersedes-unread-running-${arm}" \
    "running Steer key_a key_a PeerMessage ${arm} early two" AuditEarlyNeverSuperseded "$@"
  witness "witness-supersedes-unread-idle-${arm}" \
    "idle Queue none none PeerMessage ${arm} early two" AuditEarlyNeverSuperseded "$@"
done
witness witness-later-beside-taken "${same_key_queue}" AuditLateNeverBesideTakenEarly "$@"
witness witness-later-beside-joined "${same_key_steer}" AuditLateNeverBesideJoinedEarly "$@"
witness witness-request-offering-admitted \
  "running Queue key_a key_a PeerRequest all early two" AuditLateNeverQueued "$@"
witness witness-other-key-admitted "running Queue key_a key_b PeerMessage all none two" \
  AuditLateNeverQueued "$@"

# Stated limits, shown reachable. A replaced message is not given back when
# the message that replaced it ends undelivered, for two messages and along
# a chain of three (two steps deeper than the lane's bound needs otherwise).
witness witness-replaced-lost-with-its-replacer \
  "running Queue key_a key_a PeerMessage queue early two" AuditNeverBothLost "$@"
cfg_steps=$(( max_steps > 15 ? max_steps : 15 )) witness witness-chain-of-three-all-lost \
  "${chain_of_three}" AuditChainNeverAllLost "$@"
# The machine orders the taking of two messages only across keys: a run takes
# the later message of a key while the earlier one still waits, for each
# pair of lanes (the later message offers nothing, so no plan is in play).
for early_lane in Queue Steer; do
  for late_arm in queue steer; do
    witness "witness-later-taken-first-${early_lane,,}-${late_arm}" \
      "running ${early_lane} key_a key_a PeerMessage ${late_arm} none two" \
      AuditLateNeverTakenBesideWaitingEarly "$@"
  done
done

if [[ "${run_mutants}" == "true" ]]; then
  arm_names='^ResolveAdmissionPlan(RequestedQueue|RequestedSteer|DefaultPeerMessageOrRequest)(Idle|Attached|Running)\('
  # One test of the plan's condition, as the generated model prints it.
  offered='(IF "value" \in DOMAIN existing_superseded_input_id THEN existing_superseded_input_id["value"] ELSE None)'
  kind_test=' /\ (input_kind = "PeerMessage")'
  untracked_test=' /\ ~((input_id \in DOMAIN input_phases))'
  tracked_test=" /\\ (${offered} \\in DOMAIN input_phases)"
  lane_test=" /\\ (${offered} \\in DOMAIN input_lane)"
  join_test=" /\\ ~((${offered} \\in DOMAIN input_live_boundary_join_run))"

  # The acceptance forms that apply the plan, and the four tests of the
  # planned target they make, as the generated model prints them.
  accept_names='^(Queue|Steer)Accepted(Idle|Attached|Running|Retired|Stopped)\('
  planned='(IF "value" \in DOMAIN (IF (input_id \in DOMAIN admission_authorized_existing_targets) THEN Some((IF input_id \in DOMAIN admission_authorized_existing_targets THEN admission_authorized_existing_targets[input_id] ELSE "None")) ELSE None) THEN (IF (input_id \in DOMAIN admission_authorized_existing_targets) THEN Some((IF input_id \in DOMAIN admission_authorized_existing_targets THEN admission_authorized_existing_targets[input_id] ELSE "None")) ELSE None)["value"] ELSE None)'
  accept_tracked_test="(${planned} \\in DOMAIN MapSet(input_phases, input_id, \"Queued\")) /\\ "
  accept_lane_test_queue="(${planned} \\in DOMAIN MapSet(input_lane, input_id, \"Queue\")) /\\ "
  accept_lane_test_steer="(${planned} \\in DOMAIN MapSet(input_lane, input_id, \"Steer\")) /\\ "
  accept_join_test="~((${planned} \\in DOMAIN input_live_boundary_join_run)) /\\ "
  accept_key_test=" /\\ ((IF (${planned} \\in DOMAIN input_authority_batch_keys) THEN Some((IF ${planned} \\in DOMAIN input_authority_batch_keys THEN input_authority_batch_keys[${planned}] ELSE \"None\")) ELSE None) = (IF (input_id \\in DOMAIN input_authority_batch_keys) THEN Some((IF input_id \\in DOMAIN input_authority_batch_keys THEN input_authority_batch_keys[input_id] ELSE \"None\")) ELSE None))"

  # usage: [ALSO=<awk program>] [PROPS=<property lines>] [MUST=green]
  #   mutate <name> <configuration> <extra invariants> <expected violation
  #   regex> <awk program> [extra tlc args...]; each awk program rewrites a
  #   copy of model.tla (ALSO after the first) and exits non-zero when an
  #   anchor it expects is missing. The configuration's run must then fail
  #   with the expected violation. PROPS replaces the properties of the run.
  #   With MUST=green the run is a control: it must pass, which shows that
  #   the tests left standing still hold the outcome.
  mutate() {
    local name="$1" configuration="$2" extra="$3" expected="$4" program="$5"
    shift 5
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    if ! ARMS="${arm_names}" ACCEPTS="${accept_names}" awk "${program}" "${spec_dir}/model.tla" > "${dir}/model.tla"; then
      echo "error: mutant ${name}: an anchor of the generated model is missing" >&2
      exit 1
    fi
    if [[ -n "${ALSO:-}" ]]; then
      if ! ARMS="${arm_names}" ACCEPTS="${accept_names}" awk "${ALSO}" "${dir}/model.tla" > "${dir}/model.next"; then
        echo "error: mutant ${name}: an anchor of the generated model is missing (second edit)" >&2
        exit 1
      fi
      if cmp -s "${dir}/model.tla" "${dir}/model.next"; then
        echo "error: mutant ${name}: its second edit changed nothing" >&2
        exit 1
      fi
      mv "${dir}/model.next" "${dir}/model.tla"
    fi
    if cmp -s "${spec_dir}/model.tla" "${dir}/model.tla"; then
      echo "error: mutant ${name} changed nothing" >&2
      exit 1
    fi
    local cfg="${work_dir}/mutant-${name}.cfg"
    if [[ -n "${PROPS+set}" ]]; then
      write_cfg "${cfg}" "${configuration}" "${extra}" "${PROPS}"
    else
      write_cfg "${cfg}" "${configuration}" "${extra}"
    fi
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    if [[ "${MUST:-red}" == "green" ]]; then
      if [[ "${status}" != "0" ]] \
        || ! grep -q "Model checking completed. No error has been found." "${work_dir}/mutant-${name}.log"; then
        cat "${work_dir}/mutant-${name}.log" >&2
        echo "error: control ${name} did not pass (tlc exit ${status}): the tests left standing do not hold ${expected}" >&2
        exit 1
      fi
      echo "control ${name} passed"
      return 0
    fi
    if ! grep -qE "Error: (Invariant|Action property) (${expected}) is violated" \
      "${work_dir}/mutant-${name}.log"; then
      cat "${work_dir}/mutant-${name}.log" >&2
      echo "error: mutant ${name} was not refused by ${expected} (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused"
  }

  # A receipt with a runtime observation the source phase refuses must remain
  # visible with VIEW enabled, even when its generated machine successor is
  # also reachable with a valid observation. This cuts only the Running
  # queue arm's runtime/phase guard; the invariant must name that defect.
  mutate admission-runtime-phase-guard-removed "${same_key_queue}" "" \
    'AuditAdmissionRuntimeMatchesPhase' '
    /^ResolveAdmissionPlanRequestedQueueRunning\(/ { in_arm = 1; arms++ }
    in_arm && /^$/ { in_arm = 0 }
    in_arm && $0 == "    /\\ (runtime_running = TRUE)" {
      edits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit (arms == 1 && edits == 1) ? 0 : 1 }
  ' "$@"

  # Cuts the tests named by CUT_A and CUT_B (the second may be empty) from
  # the plan's two condition lines in each of the nine arm forms.
  cut_plan_tests='
    function cut(text, piece,   at) {
      if (piece == "") return text
      at = index(text, piece)
      if (at == 0) { missing++; return text }
      edits++
      return substr(text, 1, at - 1) substr(text, at + length(piece))
    }
    $0 ~ ENVIRON["ARMS"] { in_arm = 1; arms++ }
    in_arm && /^$/ { in_arm = 0 }
    in_arm && (index($0, "    /\\ admission_authorized_existing_actions'"'"' = IF ") == 1 \
        || index($0, "    /\\ admission_authorized_existing_targets'"'"' = IF ") == 1) {
      $0 = cut($0, ENVIRON["CUT_A"])
      $0 = cut($0, ENVIRON["CUT_B"])
      lines++
    }
    { print }
    END { exit (arms == 9 && lines == 18 && missing == 0 && edits >= 18) ? 0 : 1 }
  '

  # A request supersedes: the plan without its kind test.
  CUT_A="${kind_test}" CUT_B="" mutate kind-test-removed "${request}" "${nothing_superseded}" \
    'AuditPlanOnlyForUnreadTracked|AuditNothingSuperseded' "${cut_plan_tests}" "$@"

  # An input a run has taken is planned: the plan without its lane test.
  CUT_A="${lane_test}" CUT_B="" mutate lane-test-removed "${same_key_queue}" "" \
    'AuditPlanOnlyForUnreadTracked|AuditTakenNeverSuperseded' "${cut_plan_tests}" "$@"

  # An id the machine never admitted is planned: the plan without its lane
  # and tracked tests.
  CUT_A="${lane_test}" CUT_B="${tracked_test}" mutate lane-and-tracked-tests-removed \
    "${idle_no_key}" "" 'AuditPlanOnlyForUnreadTracked' "${cut_plan_tests}" "$@"

  # An input joined to a live boundary is planned: the plan without its lane
  # and live-boundary tests.
  CUT_A="${lane_test}" CUT_B="${join_test}" mutate lane-and-live-boundary-tests-removed \
    "${same_key_steer}" "" 'AuditPlanOnlyForUnreadTracked' "${cut_plan_tests}" "$@"

  # Another key's input is planned: the arms without the batch key test of
  # the offer (its one guard line becomes TRUE in each of the nine forms).
  cut_offer_key_test='
    $0 ~ ENVIRON["ARMS"] { in_arm = 1; arms++ }
    in_arm && /^$/ { in_arm = 0 }
    in_arm && index($0, "    /\\ (IF (existing_superseded_input_id = None) THEN TRUE ELSE ") == 1 {
      edits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit (arms == 9 && edits == 9) ? 0 : 1 }
  '
  mutate offer-key-test-removed "${other_key}" "${nothing_superseded}" \
    'AuditPlanOnlyForUnreadTracked|AuditNothingSuperseded' "${cut_offer_key_test}" "$@"

  # A tracked input is planned again: the plan without the test that the
  # admitted id is not yet tracked. No acceptance follows such an admission,
  # so the plan would stand and SupersedeInput would be enabled.
  CUT_A="${untracked_test}" CUT_B="" mutate untracked-test-removed "${same_key_steer}" "" \
    'AuditNoPlanWrittenForTracked|AuditNoPlanForTracked' "${cut_plan_tests}" "$@"

  # The acceptance applies the plan only to a target that is still tracked,
  # still waits in a lane, is not joined to a live boundary and has the
  # accepted input's batch key. Cuts the tests named by CUT_TRACKED,
  # CUT_LANE, CUT_JOIN and CUT_KEY from the plan's condition on each of its
  # eleven lines in each of the ten acceptance forms.
  cut_accept_tests='
    function cut(text, piece,   at) {
      at = index(text, piece)
      if (at == 0) { missing++; return text }
      edits++
      return substr(text, 1, at - 1) substr(text, at + length(piece))
    }
    $0 ~ ENVIRON["ACCEPTS"] {
      in_accept = 1; forms++
      lane = (index($0, "Queue") == 1) ? ENVIRON["LANE_QUEUE"] : ENVIRON["LANE_STEER"]
    }
    in_accept && /^$/ { in_accept = 0 }
    in_accept && index($0, ENVIRON["PLANNED"]) > 0 {
      if (ENVIRON["CUT_TRACKED"] == "1") $0 = cut($0, ENVIRON["TRACKED"])
      if (ENVIRON["CUT_LANE"] == "1") $0 = cut($0, lane)
      if (ENVIRON["CUT_JOIN"] == "1") $0 = cut($0, ENVIRON["JOIN"])
      if (ENVIRON["CUT_KEY"] == "1") $0 = cut($0, ENVIRON["KEY"])
      lines++
    }
    { print }
    END { exit (forms == 10 && lines == 110 && missing == 0 && edits >= 110) ? 0 : 1 }
  '
  export PLANNED="${planned}" TRACKED="${accept_tracked_test}" LANE_QUEUE="${accept_lane_test_queue}" \
    LANE_STEER="${accept_lane_test_steer}" JOIN="${accept_join_test}" KEY="${accept_key_test}"
  only_dropped="
  AuditNeverDropped"
  only_planned="
  AuditSupersedeOnlyPlanned"
  only_joined="
  AuditJoinedNeverSuperseded"

  # An input a run has taken is superseded: the acceptance without its lane
  # test (the arm planned it while it still waited).
  CUT_LANE=1 mutate accept-lane-test-removed "${same_key_queue}" "" \
    'AuditTakenNeverSuperseded|AuditSupersedeOnlyPlanned' "${cut_accept_tests}" "$@"

  # An input that ended while the later message waited for its acceptance is
  # superseded: the acceptance with its lane test loosened to a test that no
  # run has taken the planned input (Staged, Applied or
  # AppliedPendingConsumption). An input that was abandoned or delivered
  # after the arm planned it waits in no lane, and only the lane test keeps
  # its end.
  loosen_accept_lane_test='
    function swap(text, piece, by,   at) {
      at = index(text, piece)
      if (at == 0) { missing++; return text }
      edits++
      return substr(text, 1, at - 1) by substr(text, at + length(piece))
    }
    $0 ~ ENVIRON["ACCEPTS"] {
      in_accept = 1; forms++
      lane = (index($0, "Queue") == 1) ? ENVIRON["LANE_QUEUE"] : ENVIRON["LANE_STEER"]
    }
    in_accept && /^$/ { in_accept = 0 }
    in_accept && index($0, ENVIRON["PLANNED"]) > 0 {
      $0 = swap($0, lane, ENVIRON["NOT_TAKEN"])
      lines++
    }
    { print }
    END { exit (forms == 10 && lines == 110 && missing == 0 && edits == 110) ? 0 : 1 }
  '
  PROPS="${only_planned}" \
    NOT_TAKEN="(IF (${planned} \\in DOMAIN input_phases) THEN (input_phases[${planned}] \\notin {\"Staged\", \"Applied\", \"AppliedPendingConsumption\"}) ELSE FALSE) /\\ " \
    mutate accept-lane-test-loosened "${idle_no_key}" "" \
    'AuditSupersedeOnlyPlanned' "${loosen_accept_lane_test}" "$@"

  # An input joined to a live boundary is superseded: the acceptance without
  # its lane and live-boundary tests. A joined input waits in no lane, so the
  # live-boundary test changes an outcome only once the lane test is gone:
  # the control cuts the lane test alone and no joined input is superseded.
  # The generated model's own invariant on a published join may refuse the
  # pair before the audit's property does.
  PROPS="${only_joined}" MUST=green CUT_LANE=1 mutate accept-live-boundary-test-control \
    "${same_key_steer}" "" 'AuditJoinedNeverSuperseded' "${cut_accept_tests}" "$@"
  PROPS="${only_joined}" CUT_LANE=1 CUT_JOIN=1 mutate accept-lane-and-live-boundary-tests-removed \
    "${same_key_steer}" "" 'AuditJoinedNeverSuperseded|live_boundary_published_join_is_recoverable' \
    "${cut_accept_tests}" "$@"

  # An id the machine never admitted gets a phase: the acceptance without its
  # lane and tracked tests, under arms that planned it (their lane and
  # tracked tests cut). The control keeps the acceptance's tracked test.
  ghost_never_tracked="
  AuditGhostNeverTracked"
  PROPS="${only_dropped}" MUST=green CUT_A="${lane_test}" CUT_B="${tracked_test}" \
    ALSO="${cut_accept_tests}" CUT_LANE=1 mutate accept-tracked-test-control \
    "${idle_no_key}" "${ghost_never_tracked}" 'AuditGhostNeverTracked' "${cut_plan_tests}" "$@"
  PROPS="${only_dropped}" CUT_A="${lane_test}" CUT_B="${tracked_test}" \
    ALSO="${cut_accept_tests}" CUT_LANE=1 CUT_TRACKED=1 mutate accept-lane-and-tracked-tests-removed \
    "${idle_no_key}" "${ghost_never_tracked}" 'AuditGhostNeverTracked' "${cut_plan_tests}" "$@"

  # Another key's input is superseded: the acceptance without its batch key
  # test, under arms that planned it (their offer's key test cut). The
  # control keeps the acceptance's test.
  PROPS="${only_dropped}" MUST=green mutate accept-key-test-control \
    "${other_key}" "${nothing_superseded}" 'AuditNothingSuperseded' "${cut_offer_key_test}" "$@"
  PROPS="${only_dropped}" ALSO="${cut_accept_tests}" CUT_KEY=1 mutate accept-key-test-removed \
    "${other_key}" "${nothing_superseded}" 'AuditNothingSuperseded' "${cut_offer_key_test}" "$@"

  # A plan outlives the acceptance of its planner: the acceptance without the
  # removal of the plan (its two lines keep the maps in each of the ten
  # forms).
  mutate accept-plan-removal-removed "${same_key_queue}" "" \
    'AuditNoPlanForTracked' '
    $0 ~ ENVIRON["ACCEPTS"] { in_accept = 1; forms++ }
    in_accept && /^$/ { in_accept = 0 }
    in_accept && index($0, "    /\\ admission_authorized_existing_actions'"'"' = IF ") == 1 {
      edits++
      print "    /\\ admission_authorized_existing_actions'"'"' = admission_authorized_existing_actions"
      next
    }
    in_accept && index($0, "    /\\ admission_authorized_existing_targets'"'"' = IF ") == 1 {
      edits++
      print "    /\\ admission_authorized_existing_targets'"'"' = admission_authorized_existing_targets"
      next
    }
    { print }
    END { exit (forms == 10 && edits == 20) ? 0 : 1 }
  ' "$@"

  # A superseded input names a message that did not supersede it: the
  # acceptance of the newest of three messages, which supersedes the earliest,
  # records the middle one as its superseder while that one is tracked and
  # waits (so it is live and of the same key).
  only_at_accept="
  AuditSupersededOnlyAtAccept"
  PROPS="${only_at_accept}" mutate accept-records-another-superseder \
    "idle Queue key_a key_a PeerMessage queue any three" "" \
    'AuditSupersededOnlyAtAccept' '
    $0 ~ ENVIRON["ACCEPTS"] { in_accept = 1; forms++ }
    in_accept && /^$/ { in_accept = 0 }
    in_accept && index($0, "    /\\ input_superseded_by'"'"' = IF ") == 1 {
      piece = "MapSet(input_superseded_by, " ENVIRON["PLANNED"] ", input_id)"
      at = index($0, piece)
      if (at == 0) {
        missing++
      } else {
        edits++
        $0 = substr($0, 1, at - 1) "MapSet(input_superseded_by, " ENVIRON["PLANNED"] ", (IF ((input_id = \"input_newest\") /\\ (\"input_late\" \\in DOMAIN input_phases) /\\ (input_phases[\"input_late\"] = \"Queued\") /\\ (" ENVIRON["PLANNED"] " # \"input_late\")) THEN \"input_late\" ELSE input_id))" substr($0, at + length(piece))
      }
    }
    { print }
    END { exit (forms == 10 && edits == 10 && missing == 0) ? 0 : 1 }
  ' "$@"
fi

echo "peer message supersede audit passed at model_step_count <= ${max_steps} (seven configurations safe; a later message supersedes an unread earlier one through each arm, idle and running, only at its acceptance; it is admitted beside a taken and beside a joined one; a request and another key supersede nothing; the stated limits are reachable: a replaced message stays ended when its replacer ends undelivered, also along a chain of three, and a run takes the later message of a key first in each pair of lanes$([[ "${run_mutants}" == "true" ]] && echo '; every seeded defect refused and every control passed'))"
