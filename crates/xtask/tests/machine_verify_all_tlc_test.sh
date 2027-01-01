#!/usr/bin/env bash
set -euo pipefail

# usage: machine_verify_all_tlc_test.sh <xtask-bin> [--part <part>]
#        machine_verify_all_tlc_test.sh --part audits-a|...|audits-o|audits-q|...|audits-z|audits-aa|audits-ab|audits-ac|audits-ad|audits-ae|audits-af|audits-ag|audits-ah|audits-ai|audits-aj|audits-ak|audits-al|audits-am|audits-an|audits-ao|audits-ap|audits-aq|audits-as|audits-at|audits-au|audits-av|audits-ax|audits-ay|audits-az|audits-ba|audits-bb|audits-bc|audits-bd
# The canonical TLC lane, split into parts so each fits a CI job limit:
#   machine-verify  the bounded adaptive witness plus `machine-verify --all`
#   audits-a        hand-written audit shard A
#   audits-b        hand-written audit shard B
#   audits-c        hand-written audit shard C
#   audits-d        hand-written audit shard D
#   audits-e        hand-written audit shard E
#   audits-f        hand-written audit shard F
#   audits-g        hand-written audit shard G
#   audits-h        hand-written audit shard H
#   audits-i        hand-written audit shard I
#   audits-j        hand-written audit shard J
#   audits-k        hand-written audit shard K
#   audits-l        hand-written audit shard L
#   audits-m        hand-written audit shard M
#   audits-n        hand-written audit shard N
#   audits-o        hand-written audit shard O
#   audits-q        hand-written audit shard Q
#   audits-r        hand-written audit shard R
#   audits-s        hand-written audit shard S
#   audits-t        hand-written audit shard T
#   audits-u        hand-written audit shard U
#   audits-v        hand-written audit shard V
#   audits-w        hand-written audit shard W
#   audits-x        hand-written audit shard X
#   audits-y        hand-written audit shard Y
#   audits-z        hand-written audit shard Z
#   audits-aa       hand-written audit shard AA
#   audits-ab       hand-written audit shard AB
#   audits-ac       hand-written audit shard AC
#   audits-ad       hand-written audit shard AD
#   audits-ae       hand-written audit shard AE
#   audits-af       hand-written audit shard AF
#   audits-ag       hand-written audit shard AG
#   audits-ah       hand-written audit shard AH
#   audits-ai       hand-written audit shard AI
#   audits-aj       hand-written audit shard AJ
#   audits-ak       hand-written audit shard AK
#   audits-al       hand-written audit shard AL
#   audits-am       hand-written audit shard AM
#   audits-an       hand-written audit shard AN
#   audits-ao       hand-written audit shard AO
#   audits-ap       hand-written audit shard AP
#   audits-aq       hand-written audit shard AQ
#   audits-as       hand-written audit shard AS
#   audits-at       hand-written audit shard AT
#   audits-au       hand-written audit shard AU
#   audits-av       hand-written audit shard AV
#   audits-ax       hand-written audit shard AX
#   audits-ay       hand-written audit shard AY
#   audits-az       hand-written audit shard AZ
#   audits-ba       hand-written audit shard BA
#   audits-bb       hand-written audit shard BB
#   audits-bc       hand-written audit shard BC
#   audits-bd       hand-written audit shard BD
#   all             every part (the default: `make machine-verify` without
#                   MACHINE_VERIFY_PART, and the release gate); the nightly
#                   bounded TLC job runs the machine-verify part only
# Bazel runs the fifty-four parts as separate targets
# (machine_verify_all_tlc_test, machine_verify_audits_a_tlc_test,
# machine_verify_audits_b_tlc_test, machine_verify_audits_c_tlc_test,
# machine_verify_audits_d_tlc_test, machine_verify_audits_e_tlc_test,
# machine_verify_audits_f_tlc_test, machine_verify_audits_g_tlc_test,
# machine_verify_audits_h_tlc_test, machine_verify_audits_i_tlc_test,
# machine_verify_audits_j_tlc_test, machine_verify_audits_k_tlc_test,
# machine_verify_audits_l_tlc_test, machine_verify_audits_m_tlc_test,
# machine_verify_audits_n_tlc_test, machine_verify_audits_o_tlc_test,
# machine_verify_audits_q_tlc_test, machine_verify_audits_r_tlc_test,
# machine_verify_audits_s_tlc_test, machine_verify_audits_t_tlc_test,
# machine_verify_audits_u_tlc_test, machine_verify_audits_v_tlc_test,
# machine_verify_audits_w_tlc_test, machine_verify_audits_x_tlc_test,
# machine_verify_audits_y_tlc_test, machine_verify_audits_z_tlc_test,
# machine_verify_audits_aa_tlc_test, machine_verify_audits_ab_tlc_test,
# machine_verify_audits_ac_tlc_test, machine_verify_audits_ad_tlc_test,
# machine_verify_audits_ae_tlc_test, machine_verify_audits_af_tlc_test,
# machine_verify_audits_ag_tlc_test, machine_verify_audits_ah_tlc_test,
# machine_verify_audits_ai_tlc_test, machine_verify_audits_aj_tlc_test,
# machine_verify_audits_ak_tlc_test, machine_verify_audits_al_tlc_test,
# machine_verify_audits_am_tlc_test, machine_verify_audits_an_tlc_test,
# machine_verify_audits_ao_tlc_test, machine_verify_audits_ap_tlc_test,
# machine_verify_audits_aq_tlc_test, machine_verify_audits_as_tlc_test,
# machine_verify_audits_at_tlc_test, machine_verify_audits_au_tlc_test,
# machine_verify_audits_av_tlc_test, machine_verify_audits_ax_tlc_test,
# machine_verify_audits_ay_tlc_test, machine_verify_audits_az_tlc_test,
# machine_verify_audits_ba_tlc_test, machine_verify_audits_bb_tlc_test,
# machine_verify_audits_bc_tlc_test, machine_verify_audits_bd_tlc_test) so the
# BuildBuddy machine-authority lane runs them in parallel; together they are
# exactly `all`. CI's tlc-audits job runs the fifty-three audit shards, one
# job each.
# The audit shards never execute xtask, so they alone may omit its path.
audit_shard() {
  case "$1" in
    audits-a|audits-b|audits-c|audits-d|audits-e|audits-f|audits-g|audits-h|audits-i|audits-j|audits-k|audits-l|audits-m|audits-n|audits-o|audits-q|audits-r|audits-s|audits-t|audits-u|audits-v|audits-w|audits-x|audits-y|audits-z|audits-aa|audits-ab|audits-ac|audits-ad|audits-ae|audits-af|audits-ag|audits-ah|audits-ai|audits-aj|audits-ak|audits-al|audits-am|audits-an|audits-ao|audits-ap|audits-aq|audits-as|audits-at|audits-au|audits-av|audits-ax|audits-ay|audits-az|audits-ba|audits-bb|audits-bc|audits-bd) return 0 ;;
    *) return 1 ;;
  esac
}
lane_part="all"
if [[ "${1:-}" == "--part" ]] && audit_shard "${2:-}"; then
  xtask_bin=""
  lane_part="$2"
else
  xtask_bin="${1:?xtask binary path is required (only --part audits-a..audits-o, audits-q..audits-z, audits-aa..audits-aq, audits-as..audits-av, audits-ax..audits-az or audits-ba..audits-bd may omit it)}"
  if [[ "${2:-}" == "--part" ]]; then
    lane_part="${3:?--part needs machine-verify, an audit shard (audits-a..audits-o, audits-q..audits-z, audits-aa..audits-aq, audits-as..audits-av, audits-ax..audits-az, audits-ba..audits-bd) or all}"
  fi
fi
if [[ "${lane_part}" != "machine-verify" && "${lane_part}" != "all" ]] && ! audit_shard "${lane_part}"; then
  echo "error: unknown lane part '${lane_part}' (machine-verify, audits-a..audits-o, audits-q..audits-z, audits-aa..audits-aq, audits-as..audits-av, audits-ax..audits-az, audits-ba..audits-bd, all)" >&2
  exit 2
fi
# run_part <part>: whether this invocation runs <part>.
run_part() {
  [[ "${lane_part}" == "all" || "${lane_part}" == "$1" ]]
}
if [[ -n "${xtask_bin}" && "${xtask_bin}" != /* ]]; then
  if [[ -x "${PWD}/${xtask_bin}" ]]; then
    xtask_bin="${PWD}/${xtask_bin}"
  else
    xtask_bin="${TEST_SRCDIR:?}/${TEST_WORKSPACE:?}/${xtask_bin}"
  fi
fi

if [[ -n "${RUSTFMT:-}" && "${RUSTFMT}" != /* ]]; then
  if [[ -x "${PWD}/${RUSTFMT}" ]]; then
    RUSTFMT="${PWD}/${RUSTFMT}"
  else
    RUSTFMT="${TEST_SRCDIR:?}/${TEST_WORKSPACE:?}/${RUSTFMT}"
  fi
  export RUSTFMT
fi

# Fail closed: this lane advertises TLC-backed verification (it is named
# `machine_verify_all_tlc_test` and blessed by buildbuddy-doctor as
# "machine-verify/TLC"). Silently degrading to a drift-only `machine-check-drift`
# pass when `tlc` is absent would launder a weaker check as TLC verification.
#
# If `tlc` is missing, the lane MUST fail unless a caller has explicitly opted
# into a drift-only run by exporting MACHINE_VERIFY_TLC_DRIFT_ONLY=1. That
# opt-in is deliberately off by default so the absence of `tlc` on a lane that
# claims TLC is treated as a hard failure, not a quiet downgrade.
if ! command -v tlc >/dev/null 2>&1; then
  if [[ "${MACHINE_VERIFY_TLC_DRIFT_ONLY:-0}" == "1" ]]; then
    echo "MACHINE_VERIFY_TLC_DRIFT_ONLY=1: tlc absent, running drift-only machine-check-drift (NOT TLC verification)"
    if [[ -z "${xtask_bin}" ]]; then
      echo "error: tlc is absent and drift-only needs the xtask binary; pass it before --part" >&2
      exit 1
    fi
    exec "${xtask_bin}" machine-check-drift --all
  fi
  echo "error: tlc not on PATH but this lane advertises TLC-backed verification." >&2
  echo "       Provision tlc on the lane, or set MACHINE_VERIFY_TLC_DRIFT_ONLY=1 to" >&2
  echo "       explicitly run the weaker drift-only check (which is NOT TLC)." >&2
  exit 1
fi

workspace_root="${PWD}"
if [[ -n "${TEST_SRCDIR:-}" && -n "${TEST_WORKSPACE:-}" && -d "${TEST_SRCDIR}/${TEST_WORKSPACE}" ]]; then
  workspace_root="${TEST_SRCDIR}/${TEST_WORKSPACE}"
fi

adaptive_model="${workspace_root}/specs/compositions/adaptive_mob_bundle/model.tla"
adaptive_witness="${workspace_root}/specs/compositions/adaptive_mob_bundle/witness-layer_terminal_feedback.cfg"
if [[ ! -f "${adaptive_model}" || ! -f "${adaptive_witness}" ]]; then
  echo "error: adaptive_mob_bundle bounded TLC witness files are missing from workspace runfiles." >&2
  echo "       model: ${adaptive_model}" >&2
  echo "       cfg:   ${adaptive_witness}" >&2
  exit 1
fi

tlc_workers="${TLC_WORKERS:-}"
if [[ -z "${tlc_workers}" ]]; then
  tlc_workers="$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 1)"
fi

# `xtask machine-verify` gives every TLC child a deep JVM stack through
# `merged_java_tool_options()`. The bounded adaptive witness below launches
# `tlc` directly, so apply that same policy here; otherwise GitHub's Java 21
# default stack overflows while evaluating the generated initial predicate.
tlc_java_tool_options="${JAVA_TOOL_OPTIONS:-}"
if [[ " ${tlc_java_tool_options} " != *" -Xss"* ]]; then
  tlc_java_tool_options="-Xss256m${tlc_java_tool_options:+ ${tlc_java_tool_options}}"
fi
if [[ " ${tlc_java_tool_options} " != *" -XX:+UseParallelGC "* ]]; then
  tlc_java_tool_options="-XX:+UseParallelGC${tlc_java_tool_options:+ ${tlc_java_tool_options}}"
fi
export JAVA_TOOL_OPTIONS="${tlc_java_tool_options}"

# JAVA_TOOL_OPTIONS reaches the JVM, not the launcher. The `java` binary sizes
# the main thread, where TLC parses the module and computes the initial
# states, only from its command line or JDK_JAVA_OPTIONS; `tlc` is a
# `java -jar` wrapper, so the stack flag has to travel through
# JDK_JAVA_OPTIONS as well. Without it the generated initial predicate
# overflows the launcher's default stack and TLC reports a StackOverflowError
# regardless of the -Xss above (observed on the 09-16 Governance lane and
# reproduced locally). An explicit caller stack policy governs both layers.
tlc_stack_flag="-Xss256m"
for flag in ${tlc_java_tool_options}; do
  if [[ "${flag}" == -Xss* ]]; then
    tlc_stack_flag="${flag}"
    break
  fi
done
tlc_jdk_java_options="${JDK_JAVA_OPTIONS:-}"
if [[ " ${tlc_jdk_java_options} " != *" -Xss"* ]]; then
  tlc_jdk_java_options="${tlc_stack_flag}${tlc_jdk_java_options:+ ${tlc_jdk_java_options}}"
fi
export JDK_JAVA_OPTIONS="${tlc_jdk_java_options}"

# The full adaptive composition includes two complete MobMachine instances and
# is too large for the CI TLC budget. Before applying that broad skip, prove the
# generated route that matters for the adaptive bundle: terminal layer-mob
# classification is emitted, delivered, and observed through the canonical
# `layer_terminal_reaches_adaptive_kernel` route.
#
# The witness runs through xtask rather than a bare `tlc` call: TLC exit 0 alone
# does not prove the scripted route ran (the witness state constraint can
# truncate the search, and every witness invariant is vacuous until the script
# completes). `machine-verify-witness` runs it with coverage and fails unless the
# witness's completion action fired.
if run_part machine-verify; then
  echo "running bounded adaptive_mob_bundle layer_terminal_feedback TLC witness"
  "${xtask_bin}" machine-verify-witness \
    --composition adaptive_mob_bundle \
    --witness layer_terminal_feedback \
    --workers "${tlc_workers}"
fi

# The canonical meerkat_machine ci.cfg sweep is structural (it stops after one
# step), so durable in-turn Steer delivery is model-checked by a hand-written
# bounded audit over the SAME generated model: admission, the durable join,
# every terminal resolution, input lifecycle actions and every run-ending arm
# of one runtime-loop run, under every generated invariant plus the audit's
# exactly-once invariants. Its TLC config is derived from the generated ci.cfg
# on each run, so it cannot drift from the model. 16 steps reach every
# resolution followed by every run-ending arm; deeper bounds run by hand. It
# then requires TLC to reach a durable join of the late Steer input once per
# content input kind (five short runs), so the invariants are not vacuous for
# any of them, and substitutes a small run contributor bound for the generated
# 256 (four runs), so the join the contributor guard refuses is explored.
# The audit admits the late input as every content kind, and makes each of
# its two whole-space runs (the safety run; the run under a contributor bound
# of one) once per group of kinds: as a Prompt, and as each of the four other
# kinds. The two runs of a pair together reach every state one run over the
# five kinds reaches (the runner checks what that stands on before it runs
# TLC), and the lane runs the audit as its four parts in shards of their own
# (--part safety-a and --part safety-b: one safety run and the join runs of
# its kinds; --part capacity-a: the bound-of-one run of the first group and
# the two contributor bound goal runs; --part capacity-b: the bound-of-one
# run of the second group); see the single-part block at the end of this
# script.
durable_steer_audit="${workspace_root}/specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh"
if [[ ! -x "${durable_steer_audit}" ]]; then
  echo "error: durable in-turn steer audit runner is missing from workspace runfiles: ${durable_steer_audit}" >&2
  exit 1
fi

# The same audit's recovery scene, as a block of its own (the audit's main
# runs fill most of their shard): a start over the same store recovers the
# run's batch input bound to the run it resumes and the late Steer input from
# one stored row, and resumes the run. A row that never left the Steer lane
# must join the resumed run; a row with a stage attempt, a row that still
# names a run, a row in the Queue lane, a row that stores no class and a
# governed row must hold no delivery class after recovery and never join. Four
# seeded defects (a recovery that ignores the attempts, the run or the lane,
# and a binding that keeps the class) must each be refused. Four runs and
# four mutant runs, four free steps after the scene's prefix.
if run_part audits-d; then
  echo "running bounded durable in-turn steer recovery scene TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_steer_audit}" "${DURABLE_STEER_AUDIT_MAX_STEPS:-16}" --recovery-scene --mutants
fi

# The live-context outbox invariants (no closed channel leaves a queued row;
# no queued row is one a channel's provider session already carries) are
# model-checked by a second bounded audit over the same generated model: one
# session's outbox across two channels through enqueue, staging and seed
# advance, bind, append authorization and resolution, close, abandoned
# admission and ambiguity recovery, under every generated invariant. It then
# requires TLC to reach each goal (a close ending a leftover, a recovery
# authorization ending the rows its seed carries, a row queued after the
# authorization reaching the replacement), so the invariants are not vacuous.
# 20 steps reach the deepest goal; deeper bounds run by hand.
live_context_outbox_audit="${workspace_root}/specs/machines/meerkat_machine/live_context_outbox_audit.sh"
if [[ ! -x "${live_context_outbox_audit}" ]]; then
  echo "error: live-context outbox audit runner is missing from workspace runfiles: ${live_context_outbox_audit}" >&2
  exit 1
fi

# The live delegation steer edges (authorize, delivery outcome, reconcile at
# commit) sit behind a long live-channel setup the ci sweep cannot reach, so a
# second hand-written audit over the same generated model drives a bound
# channel to a started delegation worker and explores every steer outcome
# under every generated invariant (including
# live_delegation_steer_records_are_authorized_and_single). It also proves
# each outcome reachable by requiring a counterexample to its negation. 16
# steps reach every outcome on two continuations; deeper bounds run by hand.
live_steer_audit="${workspace_root}/specs/machines/meerkat_machine/live_delegation_steer_audit.sh"
if [[ ! -x "${live_steer_audit}" ]]; then
  echo "error: live delegation steer audit runner is missing from workspace runfiles: ${live_steer_audit}" >&2
  exit 1
fi
if run_part audits-b; then
  echo "running bounded live delegation steer TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_steer_audit}" "${LIVE_STEER_AUDIT_MAX_STEPS:-16}"
fi

# The controller hold (a kept governed input that waits, held by the machine,
# for its host to supply its controller client again) and the destination a
# resumed run waits for and runs under are model-checked by a hand-written
# audit over the same generated model: one session recovers a queued input
# and an input staged into the run its registration marked resumable, both
# governed, the bound one with its destination, and explores in Idle,
# Attached and Running every hold and release, the start of the marked run
# and of a new one, the resume, settlement and release of the marked run,
# staging, rollback, apply, the abandon of either input as a refused resume,
# a document that comes to require a destination and the bind of that
# destination, under every generated invariant
# (input_controller_holds_are_kept_unstaged_governed_inputs among them) plus
# five action properties (a held input is never staged or applied and keeps
# its attempts; the marked run never resumes while its input is held; a hold
# or release changes only the holds, by exactly its input; the marked run
# never resumes while its document requires a destination never bound; a
# resumed run is the staged run under its inputs' destination and batch). It
# requires nine witnesses reached and refuses nine seeded defects
# (--mutants): a stage, an apply and a resume that ignore the hold, a
# settlement and an abandon that keep it, a hold that ignores the input's
# phase, a release that clears every hold, a resume that ignores the
# destination and a resume that keeps the previous staged run and context.
# 14 steps reach every witness. It runs in shard audits-aa.
input_controller_hold_audit="${workspace_root}/specs/machines/meerkat_machine/input_controller_hold_audit.sh"
if [[ ! -x "${input_controller_hold_audit}" ]]; then
  echo "error: input controller hold audit runner is missing from workspace runfiles: ${input_controller_hold_audit}" >&2
  exit 1
fi
if run_part audits-aa; then
  echo "running bounded input controller hold TLC audit"
  TLC_WORKERS="${tlc_workers}" "${input_controller_hold_audit}" "${INPUT_CONTROLLER_HOLD_AUDIT_MAX_STEPS:-14}" --mutants
fi

# The urgent operator notice and the acknowledgement of an input are
# model-checked by a hand-written audit over the same generated model: one
# session, one run and three queued inputs (an external event and two prompts)
# through the notice admission of every input under every origin, staging,
# apply, consumption, a staged rollback, the return of an applied input to the
# queue, the run's endings, the deferral of every queued input behind the
# backlog, the resolution of a staging refusal, a front-of-backlog token for
# every input, every answer of the acknowledgement while the runtime serves
# and after it was destroyed, and the recovery re-entry of both facts, under
# every generated invariant plus four invariants (a notice's origin is the
# operator's or the system's; every notice sorts before every other input; no
# "not told" answer for a told notice; a notice that stands in a lane stands
# in the Queue lane) and five action properties (a notice
# only off a prompt queued in the Queue lane; told only by an apply or an
# acknowledgement, and kept; acknowledged only while the runtime serves, for
# a taken input or a told notice, and kept; a notice's admission sequence
# never changes; a new notice sorts after the earlier ones). It requires
# eight witnesses reached and refuses eight seeded defects (--mutants): a
# notice admitted whatever its origin, an acknowledgement for an input no run
# took, a recovery that re-enters a told notice as pending, a recovery that
# drops the acknowledgement, a deferral and a staging refusal that move a
# notice behind the backlog, a "not told" answer for a told notice, and a
# lane change that takes a notice. 14 steps reach every witness. It runs in
# shard audits-an.
operator_notice_audit="${workspace_root}/specs/machines/meerkat_machine/operator_notice_audit.sh"
if [[ ! -x "${operator_notice_audit}" ]]; then
  echo "error: operator notice audit runner is missing from workspace runfiles: ${operator_notice_audit}" >&2
  exit 1
fi
if run_part audits-an; then
  echo "running bounded operator notice TLC audit"
  TLC_WORKERS="${tlc_workers}" "${operator_notice_audit}" "${OPERATOR_NOTICE_AUDIT_MAX_STEPS:-14}" --mutants
fi

# The bounded retention of the ScheduleLifecycleMachine's superseded_ack_ids
# (the set holds only the acknowledgements of the latest supersession) is
# model-checked by a hand-written audit over the generated schedule model:
# one schedule through revises and deletes from Active and Paused, the
# repeated delete, pause and resume, and acknowledgements of two occurrence
# ids for every revision the bound reaches and one past it, in every phase,
# under every generated invariant plus two history invariants (every recorded
# id was acknowledged at the current revision; every acknowledgement of the
# current revision is recorded). It requires three witnesses reached (a
# revise and a delete that drop an earlier acknowledgement while recording
# their own, a late acknowledgement of a dropped id accepted without effect)
# and refuses eight seeded defects (--mutants): each revise and delete arm
# keeping the old ids, the Active and Paused acknowledgement arms recording
# late acknowledgements, and the Paused and Deleted ones dropping current
# acknowledgements. 6 steps reach every witness and mutant with room to
# spare. It runs in shard audits-h.
superseded_ack_retention_audit="${workspace_root}/specs/machines/schedule_lifecycle/superseded_ack_retention_audit.sh"
if [[ ! -x "${superseded_ack_retention_audit}" ]]; then
  echo "error: superseded-ack retention audit runner is missing from workspace runfiles: ${superseded_ack_retention_audit}" >&2
  exit 1
fi
if run_part audits-h; then
  echo "running bounded superseded-ack retention TLC audit"
  TLC_WORKERS="${tlc_workers}" "${superseded_ack_retention_audit}" "${SUPERSEDED_ACK_RETENTION_AUDIT_MAX_STEPS:-6}" --mutants
fi

# The run-start hold (#1500: a mob Stop holds member run starts so an input
# admitted before the stop runs only after Resume) is model-checked by a
# hand-written audit over the same generated model: one session, one queued
# input and two runs through every hold and release arm, every arm that
# establishes a new run and its Held twin, one turn, the run endings and the
# retired queue drain, under every generated invariant plus two action
# properties (no new run while held; hold and release never touch the queue
# or the current run). It also requires a counterexample to each witness
# negation (refused while held, released then runs, a run that finishes while
# held then a refusal, the retired drain refused). It explores the MobStop
# and ToolsNotPublished reasons, and a second run registers, holds and
# releases every reason (a mob member's HostPreparation and a host's
# HostRecovery among them) with no input and no run, the reasons being alike
# in every other arm. 12 steps
# reach every witness; deeper bounds run by hand.
run_start_hold_audit="${workspace_root}/specs/machines/meerkat_machine/run_start_hold_audit.sh"
if [[ ! -x "${run_start_hold_audit}" ]]; then
  echo "error: run-start hold audit runner is missing from workspace runfiles: ${run_start_hold_audit}" >&2
  exit 1
fi
if run_part audits-q; then
  echo "running bounded run-start hold TLC audit"
  TLC_WORKERS="${tlc_workers}" "${run_start_hold_audit}" "${RUN_START_HOLD_AUDIT_MAX_STEPS:-12}"
fi

# A host's settle of the run its session retained (SettleRetainedRun: the run
# a restart left open and the registration marked resumable, settled without
# resuming it and without a model request) is model-checked by a hand-written
# audit over the same generated model: one session restarted with every
# subset of the host's HostRecovery and a mob Stop's MobStop held, its kept
# run marked, an input staged and bound to it and an input queued behind it,
# then every settle arm with the observation of no run, the kept run or
# another run, the attachment, the start and resume of the kept run or the
# start of a new one, the runtime's settlement of the kept run as cancelled or
# as a refused resume, a stop of it, the abandonment of an input, the holds
# and releases, the start of an unregister, a retire, a retired runtime's
# two drain starts and its recovery of an unresolved completion result, an
# executor exit and a destroy (and a run marked before the runtime
# initializes), under every generated invariant plus seven action properties
# (a settle changes nothing but the stop it records; an accepted settle
# records the stop of exactly the marked run, only with no run current; no
# settle is accepted while the registration drains; a refused settle records
# nothing; a run whose settle was accepted never resumes, and is never
# settled as a refused resume; a retired runtime starts a drain run only
# while no run is marked resumable) and one invariant (Running always has a
# run current). It requires fifteen witnesses reached and refuses ten seeded
# defects (--mutants): an accept of a run other than the marked one, an
# accept with no run marked, an accept with a run current, an accept while
# the registration drains, an accept that records no stop, a busy settle
# that records the stop, a resume that ignores the stop, a settlement of a
# stopped run as a refused resume, and each of the two retired drain starts
# taken while a run is marked. 11 steps reach every witness and mutant; the
# lane runs 11 (twenty-six TLC runs, 181-200 s locally with 8 TLC workers on a
# loaded host, against 138-146 s for the twenty runs at bound 10 before the
# drain starts were added; two readings under load 294 and 200 at their
# end, not counted). It runs in shard audits-b, the lighter of audits-b
# and audits-c; not yet measured on a hosted runner.
retained_run_settle_audit="${workspace_root}/specs/machines/meerkat_machine/retained_run_settle_audit.sh"
if [[ ! -x "${retained_run_settle_audit}" ]]; then
  echo "error: retained-run settle audit runner is missing from workspace runfiles: ${retained_run_settle_audit}" >&2
  exit 1
fi
if run_part audits-b; then
  echo "running bounded retained-run settle TLC audit"
  TLC_WORKERS="${tlc_workers}" "${retained_run_settle_audit}" "${RETAINED_RUN_SETTLE_AUDIT_MAX_STEPS:-11}" --mutants
fi

# Keeping queued inputs across a graceful stop: an unregister records the
# disposition it began with (Stop, or Requeue with a max age), and every
# runtime stop asks the generated ClassifyStopInputDisposition which
# non-terminal inputs it keeps. A hand-written audit over the same generated
# model explores two processes. One session stops with either disposition or
# none, its in-flight run cancelled or still running, with every kind,
# durability, directedness and objective binding of the queued input, a
# replayed stop transaction and the unregister drain. A new process (every
# variable at the generated Init) then recovers the durable rows through the
# generated recovery arms, settles each kept row's expiry before the serving
# gate and runs. Under every generated invariant it checks that a kept input
# never runs before the restart, never gets a stop's runless carrier while
# every input a stop ends gets one, runs at most once across the restart,
# never runs once expired or before its settlement, and is kept only under
# Requeue and only when eligible (never objective-bound), that exactly one
# verdict arm answers each input, and that the requeued wait-failure arm has
# no session guard and changes no state. A store fence gap suspends the
# in-flight run of the first process instead, outside any stop, with an
# executor attached or none: the audit checks that the run's turn returns to
# Ready, that its input stays staged and bound with its stage attempts, that
# no fence-gap suspension comes while the registration drains, that a cancel
# (the run's own or an ambient one) or stop the run accepted before the gap
# stands as its stop intent, as an ambient cancel of the suspended run does,
# that a run whose stop was asked never resumes and is settled only as
# cancelled, that a requeue stop keeps nothing of a run whose stop or
# ambient cancel was asked, and that no direct run (a conversation run or an
# immediate append) starts while the suspended run is marked resumable (each
# starts once it is settled), while the same process resumes any other
# suspended run and starts its turn again. It requires fifteen witnesses
# reached, a graceful end and a crash among them; its --mutants mode (by
# hand) refuses seventeen seeded defects against every invariant but the
# two stop-intent ones and twelve stop-intent, fence-gap and direct-start
# defects each against its target invariant alone. 32 steps reach the
# deepest witness.
requeue_across_stop_audit="${workspace_root}/specs/machines/meerkat_machine/requeue_across_stop_audit.sh"
if [[ ! -x "${requeue_across_stop_audit}" ]]; then
  echo "error: requeue-across-stop audit runner is missing from workspace runfiles: ${requeue_across_stop_audit}" >&2
  exit 1
fi
if run_part audits-f; then
  echo "running bounded requeue-across-stop TLC audit"
  TLC_WORKERS="${tlc_workers}" "${requeue_across_stop_audit}" "${REQUEUE_ACROSS_STOP_AUDIT_MAX_STEPS:-36}"
fi

# The Keep disposition: a materialization refused before it served (a durable
# tail held for recovery, a failed agent build) rolls its registration back
# with an unregister that keeps every input the registration recovered from
# the store, exactly as the store holds it, except the inputs bound to a run
# marked resumable whose stop was asked, and still stops an input admitted
# while the registration stood; so does the retirement of an executor
# attachment that never served, while a retire that meets one still stops;
# once the registration served live work (an admission, a deduplicated wait
# or a recycle) its unregister keeps nothing. A hand-written audit over the
# same generated model runs three processes: the first crashes with one
# input staged and one queued under a key, the second recovers both through
# the generated recovery arms, either marking the first's run resumable
# first (its staged input stays bound to it, and a stop of the run may be
# recorded) or not, then, unmarked, may admit a third, resolve a
# resubmission as a duplicate or take a recycle, and rolls back with Keep
# (or, as the control, Stop), or attaches an executor that never serves and
# unregisters it through the unserved-attachment arm with its abort's Keep
# or a retire's Stop, and the third recovers and serves. It checks that
# exactly one verdict arm answers each input, that the input bound to a
# stopped marked run is never kept, that Keep stops no other recovered input
# and keeps no admitted one, that only Keep keeps, that a kept input
# survives the rollback, that live work forfeits the keep and that a retire
# over the unserved attachment keeps nothing, and requires eleven witnesses
# reached; its --mutants mode refuses fourteen seeded defects, the machine
# without the Keep arm, an unregister begin that keeps after live work, the
# machine without the exception for a stopped marked run and a retire that
# requests Keep among them. 44 steps reach the deepest witness, and 50 the
# whole reachable space.
materialization_rollback_keep_audit="${workspace_root}/specs/machines/meerkat_machine/materialization_rollback_keep_audit.sh"
if [[ ! -x "${materialization_rollback_keep_audit}" ]]; then
  echo "error: materialization-rollback keep audit runner is missing from workspace runfiles: ${materialization_rollback_keep_audit}" >&2
  exit 1
fi
if run_part audits-c; then
  echo "running bounded materialization-rollback keep TLC audit"
  TLC_WORKERS="${tlc_workers}" "${materialization_rollback_keep_audit}" "${MATERIALIZATION_ROLLBACK_KEEP_AUDIT_MAX_STEPS:-50}" --mutants
fi

# The live-context result barrier: a delegation result on a channel with a
# late bootstrap summary is released once the summary has settled and only
# then, never held by queued context rows (S99). The summary settles by its
# provider acknowledgement or by a failed preparation: a failure is terminal
# for the channel, so a result held for the summary was held for the rest of
# the call, and a failed bootstrap forgoes its reserved history prefix so the
# rows queued during the call are delivered too. Readiness and the
# result-delivery authorization guard state the same rule; when they
# disagreed, the release task spun on refused authorizations. A hand-written
# audit over the same generated model drives one experimental channel's
# summary into delivery behind a queued row, with a released delegation
# result, and explores the summary's ACK, its rejected resolution, its failed
# preparation, the forgone prefix, the queued row's delivery and result
# authorization under every generated invariant plus "a result is authorized
# only after the summary settled" and "the queued row is delivered only
# across a closed prefix". It requires four goals: a result authorized while
# the row is still queued, a result authorized behind a failed summary, the
# forgone prefix, and the queued row delivered behind a failed summary. It
# also refuses three seeded defects (--mutants): restoring the old tail-drain
# conjuncts in the authorization guard must make the first goal unreachable,
# restoring the acknowledgement-only guard must make the second unreachable,
# and dropping the conjunct must break the settlement rule. 21 steps reach
# the deepest goal.
live_result_barrier_audit="${workspace_root}/specs/machines/meerkat_machine/live_context_result_barrier_audit.sh"
if [[ ! -x "${live_result_barrier_audit}" ]]; then
  echo "error: live-context result barrier audit runner is missing from workspace runfiles: ${live_result_barrier_audit}" >&2
  exit 1
fi
if run_part audits-d; then
  echo "running bounded live-context result barrier TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_result_barrier_audit}" "${LIVE_CONTEXT_RESULT_BARRIER_AUDIT_MAX_STEPS:-21}" --mutants
fi

# UnregisterSession against live channels (#1476): unregister is guarded on
# every live channel being closed and its close custody settled, and then
# clears the session's terminal context-preparation records. A third
# hand-written audit over the same generated model starts one channel of a
# registered session admitted, staged, bound, under a running run or with the
# session retired during that run, and explores its context preparation, its
# close transitions and the unregister drain in each phase under every
# generated invariant (including live_channel_state_requires_registered_session)
# plus the property that unregister never fires while a channel is bound. It
# requires unregister to be reachable from every start (no wedge) and to meet
# preparation records from the staged start. 16 steps reach every goal.
live_unregister_audit="${workspace_root}/specs/machines/meerkat_machine/live_unregister_cleanup_audit.sh"
if [[ ! -x "${live_unregister_audit}" ]]; then
  echo "error: live unregister cleanup audit runner is missing from workspace runfiles: ${live_unregister_audit}" >&2
  exit 1
fi
if run_part audits-a; then
  echo "running bounded live unregister cleanup TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_unregister_audit}" "${LIVE_UNREGISTER_AUDIT_MAX_STEPS:-16}"
fi

# The live media health edges (request at a channel's first output, the three
# judgements, the per-session reopen budget) guard an Active, exactly bound
# channel, which the ci sweep never reaches. A third hand-written audit over
# the same generated model binds one channel, explores requests, judgements,
# closed status, close and the second channel's open and bind on the same
# session, in Attached and (after a run starts) Running, under every
# generated invariant (including
# live_media_health_budget_and_verdicts_are_consistent) plus its own
# invariants and action properties (judged once, first output only). It
# proves every judgement reachable by requiring a counterexample to its
# negation (including a session earning its reopen again after its runtime
# stops and it resumes), and every new transition firing (each Never* action
# property must be violated). The re-earned reopen needs 20 steps; about 70 s.
live_media_health_audit="${workspace_root}/specs/machines/meerkat_machine/live_media_health_audit.sh"
if [[ ! -x "${live_media_health_audit}" ]]; then
  echo "error: live media health audit runner is missing from workspace runfiles: ${live_media_health_audit}" >&2
  exit 1
fi
if run_part audits-f; then
  echo "running bounded live media health TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_media_health_audit}" "${LIVE_MEDIA_HEALTH_AUDIT_MAX_STEPS:-20}"
fi

# The replay a live channel's close detaches (BeginLiveCloseReplay,
# EndLiveCloseReplay and the three state members they write) needs a bound
# live channel, which the ci sweep never reaches. A hand-written audit over
# the same generated model registers a session, binds its runtime, and
# explores, over two channels in Attached and (after a run starts) Running,
# the admitted open, the begin, the recorded close, the abandoned open and
# both arms of the end with each outcome, under every generated invariant
# (the replay's two among them) plus five action properties of its own.
# A replay starts only while bound. A new outcome requires a running replay.
# Outcomes are written once. An end keeps an outcome only for a gone channel.
# The subject is the channel admitted last. Counterexamples prove all seven
# goals reachable and all six arms firing. With --mutants the audit refuses
# six seeded defects. Twenty TLC runs over 757 distinct states at the
# default bound: 223 s locally with 4 TLC workers on a loaded host (load
# above 400), nearly all of it JVM starts and model parses; not yet measured
# on a hosted runner.
live_close_replay_audit="${workspace_root}/specs/machines/meerkat_machine/live_close_replay_audit.sh"
if [[ ! -x "${live_close_replay_audit}" ]]; then
  echo "error: live close replay audit runner is missing from workspace runfiles: ${live_close_replay_audit}" >&2
  exit 1
fi
if run_part audits-aa; then
  echo "running bounded live close replay TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_close_replay_audit}" "${LIVE_CLOSE_REPLAY_AUDIT_MAX_STEPS:-10}" --mutants
fi

# Two generated authorities share one saved playback target. Exercise the
# close task, both admission orders, a failed write and a cold registration.
if run_part audits-aa; then
  echo "running bounded live playback composition TLC audit"
  TLC_WORKERS="${tlc_workers}" "${workspace_root}/specs/machines/meerkat_machine/live_playback_composition.sh" --mutants
fi

# Bounded audit of a durable worker start that resolves after its channel
# closed (Turbo S S104 R7): from an authorized worker start it explores the
# close and close settlement, start resolution through the operation's own
# channel and a foreign never-bound one, terminal recording and every
# revoked-worker reconciliation arm, under every generated invariant plus
# AuditForeignChannelNeverResolves. Both goals (resolved after the close;
# settled through the revoked-worker reconciliation) must be reached.
live_worker_start_after_close_audit="${workspace_root}/specs/machines/meerkat_machine/live_delegation_worker_start_after_close_audit.sh"
if [[ ! -x "${live_worker_start_after_close_audit}" ]]; then
  echo "error: live worker start after close audit runner is missing from workspace runfiles: ${live_worker_start_after_close_audit}" >&2
  exit 1
fi
if run_part audits-c; then
  echo "running bounded live worker start after close TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_worker_start_after_close_audit}" "${LIVE_WORKER_START_AFTER_CLOSE_AUDIT_MAX_STEPS:-22}"
fi

# Bounded audit of a client delegation admitted before its channel closed
# whose worker starts after the close (Turbo S S107): from a bound channel it
# explores the delegation's admission (joined, or after the provider turn),
# the close of the channel's delegation intake, the close and close
# settlement, every transcript reconciliation outcome, worker-start
# authorization, consequential-effect authority, start resolution, the
# busy-source requeue and the steer of a continuation held for it
# (authorization, delivery and reconciliation) through the operation's own
# channel and a foreign never-bound one, the queued cancellation, terminal
# recording (blocked and cancelled included) and the revoked-worker
# reconciliation (restart recovery's completed turn behind a recorded
# classification included), under every generated invariant plus
# AuditForeignChannelNeverServes, AuditStaleBindingNeverServes,
# AuditClosedChannelHoldsNoWorkerCount, AuditRevokedBlockedIsCancelled and
# AuditNoAdmissionAfterIntakeClose. Its fourteen goals (each post-close arm
# fired, a worker started after the close settled, a blocked hand-back
# settled fresh and from bound custody, the intake closed while bound, a
# delegation admitted before it started after the close, and restart
# recovery settled each recorded classification) must be reached, and with
# --mutants its fourteen seeded defects refused.
live_admitted_start_after_close_audit="${workspace_root}/specs/machines/meerkat_machine/live_delegation_admitted_start_after_close_audit.sh"
if [[ ! -x "${live_admitted_start_after_close_audit}" ]]; then
  echo "error: live admitted start after close audit runner is missing from workspace runfiles: ${live_admitted_start_after_close_audit}" >&2
  exit 1
fi
if run_part audits-c; then
  echo "running bounded live admitted start after close TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_admitted_start_after_close_audit}" "${LIVE_ADMITTED_START_AFTER_CLOSE_AUDIT_MAX_STEPS:-19}" --mutants
fi

# The queued heard-speech replays behind a late summary are delivered as one
# causal-tail batch append over their exact cursor run (Turbo S S99). A
# hand-written audit over the same generated model explores the batch edge
# over every claimed tail set, the one-row edges, every resolve with every
# cursor pair, and the shell's re-enqueue of carried rows after a rejected
# batch; it requires a batch to cover only heard-speech replays and skip no
# queued row, every resolve to use the pending append's recorded cursors, no
# cursor to be delivered twice, and a batch authorized, delivered, rejected
# and re-delivered after rejection, and refuses four seeded defects
# (--mutants). 24 steps reach the deepest goal.
live_causal_tail_batch_audit="${workspace_root}/specs/machines/meerkat_machine/live_context_causal_tail_batch_audit.sh"
if [[ ! -x "${live_causal_tail_batch_audit}" ]]; then
  echo "error: live-context causal-tail batch audit runner is missing from workspace runfiles: ${live_causal_tail_batch_audit}" >&2
  exit 1
fi
if run_part audits-f; then
  echo "running bounded live-context causal-tail batch TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_causal_tail_batch_audit}" "${LIVE_CONTEXT_CAUSAL_TAIL_BATCH_AUDIT_MAX_STEPS:-24}" --mutants
fi

# The peer request identity maps (the addressee each outbound request was
# sent to; the requester each inbound request came from) are empty in the ci
# sweep, whose PeerCorrelationIdValues and PeerIdValues are {}, so their
# guards and invariants hold there only vacuously. A hand-written audit over
# the same generated model gives one registered session one correlation id
# and two peers and explores every arm that records, advances, answers,
# rejects, times out or fails an outbound request, every arm that records or
# answers an inbound request, and both verdict signals, in Idle and Attached,
# under every generated invariant plus: exactly one verdict of each kind is
# enabled, a progress, terminal or rejection step is taken only for the
# recorded addressee, and each verdict matches the record. It requires six
# witnesses reached (answered, progress then answered, NotAddressee,
# UnknownRequest after the answer, replied, NotRequester) and refuses five
# seeded defects (--mutants). 8 steps reach every witness.
peer_request_maps_audit="${workspace_root}/specs/machines/meerkat_machine/peer_request_maps_audit.sh"
if [[ ! -x "${peer_request_maps_audit}" ]]; then
  echo "error: peer request maps audit runner is missing from workspace runfiles: ${peer_request_maps_audit}" >&2
  exit 1
fi
if run_part audits-d; then
  echo "running bounded peer request maps TLC audit"
  TLC_WORKERS="${tlc_workers}" "${peer_request_maps_audit}" "${PEER_REQUEST_MAPS_AUDIT_MAX_STEPS:-8}" --mutants
fi

# The record a session keeps of its own peer sends (the addressee and the
# sent-at time of each send, the last state its addressee reported, in two
# generations) is empty in the ci sweep, whose PeerCorrelationIdValues and
# PeerIdValues are {}, so the four transition families of the record never
# fire there. A hand-written audit over the same generated model gives one
# registered session its ids and two peers and fires the Idle, Attached and
# Running forms of the four families, under every generated invariant plus:
# no id is on record in both generations, each generation is well formed
# and within its size, a state is taken only from the recorded addressee,
# an end is not walked back, an id's addressee and sent-at time do not
# change while it is on record, an id leaves the record only at a rollover
# and from the generation it empties, an observation writes its own id
# only, and a record or an observation keeps the phase. It checks two
# spaces (the generated model, and a copy with the generation size 2 in
# which both rollovers are reached by steps), requires nineteen witnesses
# reached and refuses eight seeded defects (--mutants).
# 8 steps reach every witness; the lane runs 9. It runs in shard audits-ay.
peer_send_record_audit="${workspace_root}/specs/machines/meerkat_machine/peer_send_record_audit.sh"
if [[ ! -x "${peer_send_record_audit}" ]]; then
  echo "error: peer send record audit runner is missing from workspace runfiles: ${peer_send_record_audit}" >&2
  exit 1
fi
if run_part audits-ay; then
  echo "running bounded peer send record TLC audit"
  TLC_WORKERS="${tlc_workers}" "${peer_send_record_audit}" "${PEER_SEND_RECORD_AUDIT_MAX_STEPS:-9}" --mutants
fi

# The record a registration keeps of the inputs its input recovery discarded
# while the stored cursor of the run it marked resumable still names them
# (recovery_discarded_cursor_inputs) is empty in the ci sweep, whose
# RunIdValues and StringValues are {}, so the three arms of
# RecordRecoveryDiscardedCursorInput never fire there. A hand-written audit
# over the same generated model gives one session two runs and two inputs
# and fires the Initializing, Idle and Attached arms among every order of
# the mark, its release and its settlement, the recovery of an input into
# the machine, the attachment and the start and resume of a marked run,
# under every generated invariant plus: a record is taken only for the
# marked run and only for an input the machine does not track, it keeps its
# phase, the mark, the current run and the tracked inputs, it puts its input
# on record, and no step takes an input off the record. It counts the arms
# that write the record (exactly the three), requires eleven witnesses
# reached and refuses eight seeded defects (--mutants).
# 6 steps reach every witness; the lane runs 7. It runs in shard audits-ax.
recovery_discarded_cursor_audit="${workspace_root}/specs/machines/meerkat_machine/recovery_discarded_cursor_audit.sh"
if [[ ! -x "${recovery_discarded_cursor_audit}" ]]; then
  echo "error: recovery discarded cursor audit runner is missing from workspace runfiles: ${recovery_discarded_cursor_audit}" >&2
  exit 1
fi
if run_part audits-ax; then
  echo "running bounded recovery discarded cursor TLC audit"
  TLC_WORKERS="${tlc_workers}" "${recovery_discarded_cursor_audit}" "${RECOVERY_DISCARDED_CURSOR_AUDIT_MAX_STEPS:-7}" --mutants
fi

# The owner reload audit walks two operations through five phases, covering
# all 130 reachable status and marker combinations. It checks each arm and
# the whole state after each record. Ten steps reach the last combination.
owner_reload_audit="${workspace_root}/specs/machines/meerkat_machine/owner_reload_audit.sh"
if [[ ! -x "${owner_reload_audit}" ]]; then
  echo "error: owner reload audit runner is missing from workspace runfiles: ${owner_reload_audit}" >&2
  exit 1
fi
if run_part audits-ax; then
  echo "running bounded owner reload TLC audit"
  TLC_WORKERS="${tlc_workers}" "${owner_reload_audit}" "${OWNER_RELOAD_AUDIT_MAX_STEPS:-10}" --mutants
fi

mob_operator_grant_audit="${workspace_root}/specs/machines/meerkat_machine/mob_operator_grant_audit.sh"
if [[ ! -x "${mob_operator_grant_audit}" ]]; then
  echo "error: mob operator grant audit runner is missing from workspace runfiles: ${mob_operator_grant_audit}" >&2
  exit 1
fi
if run_part audits-a; then
  echo "running bounded mob operator grant TLC audit"
  TLC_WORKERS="${tlc_workers}" "${mob_operator_grant_audit}" "${MOB_OPERATOR_GRANT_AUDIT_MAX_STEPS:-5}" --mutants
fi

# The scoped tool grant gate's server half (the gated servers, the
# unconfigured-servers mode, the ungated servers and the ignored names; the
# boundary's ExtendToolGrantGate and the grant path's SurfaceStageGatedAdd)
# is unreachable in the ci sweep, whose ToolNameValues and StringValues are
# {}, so its guards and invariants hold there only vacuously. A hand-written
# audit over the same generated model gives one registered session two tool
# names and two servers and explores every gate install, extension, open set
# and stage in Idle, under every generated invariant plus: only a gate
# install shrinks the gated names or changes the servers and the mode, an
# extension never opens a name and is taken only for a gated server, and the
# gated stage stages only a gated server. It requires ten witnesses reached
# and refuses nine seeded defects (--mutants). 5 steps reach every witness.
# It runs in shard audits-ab.
tool_grant_gate_audit="${workspace_root}/specs/machines/meerkat_machine/tool_grant_gate_audit.sh"
if [[ ! -x "${tool_grant_gate_audit}" ]]; then
  echo "error: tool grant gate audit runner is missing from workspace runfiles: ${tool_grant_gate_audit}" >&2
  exit 1
fi
if run_part audits-ab; then
  echo "running bounded tool grant gate TLC audit"
  TLC_WORKERS="${tlc_workers}" "${tool_grant_gate_audit}" "${TOOL_GRANT_GATE_AUDIT_MAX_STEPS:-5}" --mutants
fi

# no_action_declaration_audit.sh keeps the generated MeerkatMachine model
# unchanged and drives a conversation run through one tool round to its
# boundary and its end, for two runs and two reasons, with a turn's
# declaration of no action (DeclareNoActionRecorded) and the resumed run
# that goes past its model request (ResumeDeclaredNoActionToBoundary) offered
# for either run at every step, the run's three terminals (RunCancelled,
# RunFailed, RunCompleted), the commit, and the binding of the next run after
# it by a prepare or by a retired session's drain. The generated ci.cfg binds
# no run id, so the sweep enables none of
# these arms; this audit is where they are checked: a declared turn asks no
# model again and starts no extraction, the reason stands only while the
# round waits, at its boundary or beside a completed turn, a failed run and
# the next run's binding clear it, and it names the run that declared it (a
# history variable of the audit, no field of the machine). One round registers
# a barrier operation, so a declaration made while that operation is out is
# driven too, and the agent loop's own order (the declaration before the
# round's registration) is witnessed to its completion. The audit's header
# names the arms that write the reason and are not driven. It requires
# twenty-one witnesses reached and refuses eighteen seeded defects (--mutants).
# 8 steps reach every witness. It runs in shard audits-av.
no_action_declaration_audit="${workspace_root}/specs/machines/meerkat_machine/no_action_declaration_audit.sh"
if [[ ! -x "${no_action_declaration_audit}" ]]; then
  echo "error: no-action declaration audit runner is missing from workspace runfiles: ${no_action_declaration_audit}" >&2
  exit 1
fi
turn_boundary_audit="${workspace_root}/specs/machines/meerkat_machine/turn_boundary_audit.sh"
if [[ ! -x "${turn_boundary_audit}" ]]; then
  echo "error: turn boundary audit runner is missing from workspace runfiles: ${turn_boundary_audit}" >&2
  exit 1
fi
if run_part audits-av; then
  echo "running bounded turn boundary TLC audit"
  TLC_WORKERS="${tlc_workers}" "${turn_boundary_audit}" "${TURN_BOUNDARY_AUDIT_MAX_STEPS:-11}"
  echo "running bounded no-action declaration TLC audit"
  TLC_WORKERS="${tlc_workers}" "${no_action_declaration_audit}" "${NO_ACTION_DECLARATION_AUDIT_MAX_STEPS:-10}" --mutants
fi

# The empty-resume retirement verdict (a recovered registration whose resume
# found nothing to run retires only when it is Session-owned with nothing
# queued; a Composition-owned one, a mob member, keeps serving) reads the
# registration's residency owner, which no ci-sweep step sets. A registration
# whose agent still waits for the end of a job it started, or whose next run
# is owed a job end that a run carried and no completed run took, is asked
# with a keep input of its own in place of the verdict's (one input per
# verdict), whose arm has no guard and writes nothing. A hand-written
# audit over the same generated model drives one session and one runtime
# binding through the registration, the placement with either owner, the
# composition's claim, the verdict with and without queued input and the
# two keep inputs in Idle and Attached, under
# every generated invariant plus: exactly one verdict answers each
# queued-input observation, each keep input has an arm whoever owns the
# registration, Retire fires only for a Session-owned registration with
# nothing queued, a keep input leaves the phase and the owner as they
# were, and a Composition placement
# claims the registration while a Session placement never downgrades it. It
# requires six witnesses reached (a Session-owned retire, a
# Composition-owned keep, a queued keep, each keep input taken by a
# Session-owned registration and the claim) and refuses six seeded defects
# (--mutants).
# 4 steps reach every witness.
empty_resume_residency_audit="${workspace_root}/specs/machines/meerkat_machine/empty_resume_residency_audit.sh"
if [[ ! -x "${empty_resume_residency_audit}" ]]; then
  echo "error: empty-resume residency audit runner is missing from workspace runfiles: ${empty_resume_residency_audit}" >&2
  exit 1
fi
if run_part audits-as; then
  echo "running bounded empty-resume residency TLC audit"
  TLC_WORKERS="${tlc_workers}" "${empty_resume_residency_audit}" "${EMPTY_RESUME_RESIDENCY_AUDIT_MAX_STEPS:-6}" --mutants
fi

# The chain of job-end turns (the end of a background job the session's own
# agent started is admitted as a turn of its own; such turns are counted and
# bounded at eight in a row, until a content input whose origin is not the
# system resets the chain) is reached by no ci-sweep step: the sweep stops
# after one step, and the bound needs eight admissions. A hand-written audit
# over the same generated model
# drives one session through the initialization, the registration, the
# placement and the start of a run, and in every phase the five arms of the
# job-end admission input with a job-end continuation (with and without a
# run in flight and an active turn boundary), every other admission arm of
# the machine with a second input of every admission
# input kind, the reservation of a governed starter's turn, and the chain
# reset for a prompt of an operator, a prompt of the system and a
# continuation, under every generated invariant plus eight
# invariants and twelve action properties: the chain is never above eight; the
# turn arm answers a job-end request exactly in Idle and Attached, below the
# bound, with no run in flight and no active turn boundary, and the withheld
# arm exactly at the bound (the job-end admission is an input of its own, so
# no other admission arm can be asked it);
# a job-end turn adds one to the chain and nothing but it and a
# reservation adds to it; the reservation's Reserved arm is enabled exactly
# in Idle and Attached, below the bound, with no run in flight, its
# Withheld arm exactly at the bound, and a reservation adds one; a
# job-end continuation is staged as a content turn only below the bound and
# only while no turn is active; it is admitted without a turn of its own
# only at the bound; a reservation opens and takes the next serial, and a
# settle is taken only for the open reservation asked last: committed it
# keeps the place (one governed job-end turn), not committed it gives the
# place back, and any other settle has no arm; at every state the chain is
# the job-end turns since the last reset plus the open reservation's place
# plus the places of the reservations left unsettled since then, so there
# is no ninth job-end turn in a row before a content input's reset; only
# the reset and a released settle lower the chain, the reset to the open
# reservation's place and the release by one, never below zero; for every
# input kind and origin the reset's restarting arms are enabled exactly for
# an admitted input of a content kind whose origin is not the system (to
# zero with no reservation open, to its one place with one open) and its
# Kept arm exactly for an admitted input otherwise, none for an input that
# was not admitted; a restarting arm is taken only for such an input and
# the Kept arm leaves the chain as it is. The runner first requires that
# the audit names every admission arm of the model. It requires twelve
# witnesses reached, in the audit's narrow space (one job-end request and a
# prompt as the second input: its steps are steps of the whole space), and
# refuses twenty-seven seeded defects (--mutants). 12 steps reach every
# witness. Its whole-space run compares states by the machine's variables
# without the reservation serial and by the sum of the audit's two counts.
# It runs in shard audits-ad.
starter_continuation_chain_audit="${workspace_root}/specs/machines/meerkat_machine/starter_continuation_chain_audit.sh"
if [[ ! -x "${starter_continuation_chain_audit}" ]]; then
  echo "error: starter continuation chain audit runner is missing from workspace runfiles: ${starter_continuation_chain_audit}" >&2
  exit 1
fi
if run_part audits-ad; then
  echo "running bounded starter continuation chain TLC audit"
  TLC_WORKERS="${tlc_workers}" "${starter_continuation_chain_audit}" "${STARTER_CONTINUATION_CHAIN_AUDIT_MAX_STEPS:-12}" --mutants
fi

# The starter fact of a background job (op_starter_jobs: the shell declares
# the job on the operation it registered for the agent's own start, and
# before every end it applies states the end's kind and who applies it; an
# end the job's live attempt did not observe withdraws the fact), the
# starter's work, which is held with the fact, and
# the three classifiers that answer from it (whether an end continues the
# agent that started the job; whether a job is still owed its end's turn;
# whether an end may resume the starter's retained work)
# are reached by no ci-sweep step: the sweep's operation ids are empty and
# it stops after one step. A hand-written audit over the same generated
# model drives two operation ids, in Idle, through the registration of a
# background tool operation or a job wait, the start, the retire request,
# every end, the rollback of an unreturned registration, the declaration
# with a named and with an empty job, the settlement that withdraws, the
# eviction and its Held arm, the release of a delivery, the collect and its
# Held arm, the recovery of an operation record and of a
# completion-feed entry, and the advance of either completion cursor, under
# every generated invariant plus twelve invariants and twelve action properties:
# every fact names an operation the instance holds or whose feed entry it
# keeps; for an end kind and an applier the settlement's Keeps arm is
# enabled exactly for an end its attempt observed, its Withdraws arm
# exactly for another end of an operation that has not ended and its
# AfterEnd arm exactly for another end of one that has; the Keeps and the
# AfterEnd arm cannot change the starter facts; the
# fact and a completed, failed or cancelled stored end are held together
# only for an operation that has ended; the
# continuation classifier's Continues arm is enabled exactly for the fact
# with a completed, failed or cancelled stored end and its Declines arm
# exactly otherwise; the outstanding classifier's Owed arm is enabled
# exactly for the fact of an operation that has not ended, or has ended so
# with a feed sequence above both cursors, and its Settled arm exactly
# otherwise; the starter's work is held for exactly the operations that
# hold the fact; the resume classifier's Admissible arm is enabled exactly
# for the fact with Retained work and such a stored end above the
# boundary's cursor, and its Refused arm exactly otherwise;
# a declaration is taken only for a registered background tool
# operation that has not ended and holds no feed entry, and for a named
# job; only a declaration writes a fact; a fact goes only with a step on
# its own operation (a withdrawal, an eviction, a collect, a rollback, a
# recovered feed entry: an end keeps it, and a registration and a recovered
# record never meet one); the Withdraws arm is taken only before the end
# and removes exactly that fact; an eviction and a collect
# remove their own operation's fact and no other; a rollback, a
# registration, a recovered record and a recovered feed entry begin without
# a fact; for an ended operation the eviction's Held arm is enabled exactly
# while its resume is owed and its delivery was not refused, and the
# eviction exactly otherwise; a refused mark exists only for an ended
# operation that holds the fact and a feed entry; the release is enabled
# for every operation in every state; an eviction is never taken while the
# resume is owed and not refused and takes the mark with it, and the Held
# arm changes no variable an eviction assigns, nor a completion cursor; the
# collect (a host's drain) answers by the same hold, its Held arm exactly
# while the resume is owed and not refused and the collect exactly
# otherwise, and a collect is never taken for an owed end, takes the mark
# with it and changes no completion-feed entry; only
# the release adds a mark, for its own operation, and it changes no other
# of those variables; a mark goes only with its own operation's eviction or
# collect; an owed end that was not refused stays resumable until the
# agent's own boundary takes it. It requires sixteen witnesses
# reached and refuses forty-one seeded defects (--mutants). 6 steps reach
# every witness and every seeded defect.
# Its whole-space run compares states by the machine's variables alone.
# It runs in shard audits-ah.
operation_starter_job_audit="${workspace_root}/specs/machines/meerkat_machine/operation_starter_job_audit.sh"
if [[ ! -x "${operation_starter_job_audit}" ]]; then
  echo "error: operation starter job audit runner is missing from workspace runfiles: ${operation_starter_job_audit}" >&2
  exit 1
fi
if run_part audits-ah; then
  echo "running bounded operation starter job TLC audit"
  TLC_WORKERS="${tlc_workers}" "${operation_starter_job_audit}" "${OPERATION_STARTER_JOB_AUDIT_MAX_STEPS:-6}" --mutants
fi

# The carry of job ends (a job end a model boundary placed in a request is
# carried by that boundary's run and taken only when that run commits as
# completed; a run that fails, is cancelled or never commits leaves it for
# the next run) reads three members: the applied cursor, the carried
# cursor and the run that carries. Three of its inputs name a run, and the
# ci sweep draws no run id, so those arms never fire there. A hand-written
# audit over the same generated model drives one registered session, two
# runs and three feed sequences in Idle and Attached through both
# told-through arms, both carry arms, both commit arms, both
# outstanding-carry arms, the direct advance and the recovery of stored
# cursors, under every generated invariant plus: each question is answered
# by exactly one arm; a run that does not carry lists from the applied
# cursor, so an end no completed run has taken is listed to it; the run
# that carries lists each end once; the applied cursor rises only by the
# carrying run's commit, the direct advance or the recovery; no step lowers
# a cursor; a carry takes nothing; the taking commit closes the carry;
# another run's commit moves nothing; the carrier changes only by a carry
# or its own commit; the owed arm answers exactly while the carried cursor
# is above the applied cursor, and neither outstanding-carry arm moves a
# member. It requires seven witnesses reached and refuses nine seeded
# defects (--mutants). 6 steps reach every witness.
# It runs in shard audits-as.
completion_carry_audit="${workspace_root}/specs/machines/meerkat_machine/completion_carry_audit.sh"
if [[ ! -x "${completion_carry_audit}" ]]; then
  echo "error: completion carry audit runner is missing from workspace runfiles: ${completion_carry_audit}" >&2
  exit 1
fi
if run_part audits-as; then
  echo "running bounded completion carry TLC audit"
  TLC_WORKERS="${tlc_workers}" "${completion_carry_audit}" "${COMPLETION_CARRY_AUDIT_MAX_STEPS:-6}" --mutants
fi

# The settlement of an until-changed switch-turn (the shell releases the
# session mutation gate while the LLM reconfigure runs; on a failure
# AbortUntilChangedSwitchTurnReconfigure withdraws the request, and on a
# success CompleteUntilChangedSwitchTurnReconfigure completes it) is reached by
# no ci-sweep step that also admits an input or stops the runtime in that gap.
# A hand-written audit over the same generated model drives one session, one
# input and two requests through the accepted until-changed request, its
# refusal while another one is pending, the refusal of a finite request while
# a switch is pending, the denial of a request of either duration whose
# target refuses the reasoning effort level the session holds, the input's
# admission, the stop and the input's
# abandonment, and the completion and the abort in every phase each declares
# (only their Idle and Stopped arms fire, since nothing attaches, runs or
# retires the session; all phases of an arm share one generated body), under
# every generated invariant plus one invariant and six action properties:
# the pending switch's id holds no denial; an abort withdraws exactly the
# pending switch and its request's approval entries (no terminal; the phase
# and every input's facts unchanged), and fires only for the request still
# pending; a pending switch ends only through its own request; a completion
# clears it, records it as applied and makes its target the baseline; a
# request is staged only on evidence that admits its target, taken on the
# identity the session holds; a denial for the level fires only on a
# refusal and records the capability denial alone. It
# requires seven witnesses reached (an approved request withdrawn while
# another input is queued, one withdrawn in Stopped after a stop abandoned
# that input, a request refused while another one is pending, a finite
# request refused while the other one is pending, one completed in Stopped,
# one denied for the level while another one is pending, one staged on
# the evidence that the target's levels could not be read)
# and refuses fifteen seeded defects (--mutants): an abort that records a
# terminal, one that erases the inputs' phases, one without its
# pending-request guard, one that keeps its request's approval entry, an
# accept without its pending-switch guard, a completion that keeps the old
# baseline, an accept without its denied-request guard, a finite refusal
# without its pending-request guard, an accept without each of its three
# evidence guards, a level denial without its refusal guard, without its
# identity witness guard and without its pending-request guard, a level
# denial that fires on unreadable levels as on a refusal.
# 9 steps reach every witness.
switch_turn_withdrawal_audit="${workspace_root}/specs/machines/meerkat_machine/switch_turn_withdrawal_audit.sh"
if [[ ! -x "${switch_turn_withdrawal_audit}" ]]; then
  echo "error: switch-turn withdrawal audit runner is missing from workspace runfiles: ${switch_turn_withdrawal_audit}" >&2
  exit 1
fi
if run_part audits-aj; then
  echo "running bounded switch-turn withdrawal TLC audit"
  TLC_WORKERS="${tlc_workers}" "${switch_turn_withdrawal_audit}" "${SWITCH_TURN_WITHDRAWAL_AUDIT_MAX_STEPS:-10}" --mutants
fi

# Finite admission's actual declared exclusion: all three phases, remaining
# one and two, until-changed coexistence, and three expected invariant mutants.
finite_admission_audit="${workspace_root}/specs/machines/meerkat_machine/finite_admission_audit.sh"
if [[ ! -x "${finite_admission_audit}" ]]; then
  echo "error: finite admission audit runner is missing from workspace runfiles: ${finite_admission_audit}" >&2
  exit 1
fi
if run_part audits-ap; then
  echo "running bounded finite admission TLC audit"
  TLC_WORKERS="${tlc_workers}" "${finite_admission_audit}" "${FINITE_ADMISSION_AUDIT_MAX_STEPS:-12}" --mutants
fi

# The member generation high-water (resume recovers each identity's highest
# generation from the whole log, every reset epoch included, then seals the
# window; minting reads it) is empty in the MobMachine ci sweep, whose
# AgentIdentityValues are {}, so next_generation_above_highwater holds there
# only vacuously. A hand-written audit over the same generated model gives
# one identity generations 0..2 and explores the high-water recovery, the
# seal, and the roster and member reset recoveries, which replay any
# ascending generation, under every generated invariant plus two action
# properties (the seal closes recovery; recovery never lowers). It requires
# its six witnesses reached and refuses four seeded defects (--mutants): a
# mint helper that ignores the high-water, a recovery without its seal
# guard, a recovery without its not-lowered guard, and the exact-successor
# replay rule, which must leave both replay witnesses unreachable. Its reset
# run adds the retirement of the recovered member and the mob reset
# (ResetToRunning folds each retained generation into the high-water and
# drops the retained history, as a restart after the reset does), checks
# that the machine retains a generation only for the current reset epoch and
# mints above every generation seated, requires its witness reached, and
# refuses two seeded defects, each by its target invariant alone: a reset
# that keeps the retained history, and one that drops it without the fold.
# 4 steps reach every witness.
generation_highwater_audit="${workspace_root}/specs/machines/mob_machine/generation_highwater_audit.sh"
if [[ ! -x "${generation_highwater_audit}" ]]; then
  echo "error: generation high-water audit runner is missing from workspace runfiles: ${generation_highwater_audit}" >&2
  exit 1
fi
if run_part audits-aa; then
  echo "running bounded generation high-water TLC audit"
  TLC_WORKERS="${tlc_workers}" "${generation_highwater_audit}" "${GENERATION_HIGHWATER_AUDIT_MAX_STEPS:-4}" --mutants
fi

# The GrantAuthorityMachine custody end (the host's close, ReleaseCustody,
# into the terminal Released; an append whose outcome is unknown,
# RecordUncertainAppend, into Uncertain, which a later close releases) is
# model-checked by a hand-written audit over the same generated model: every
# generated arm over the generated domains, the spend of an approval-carried
# use included, under every generated invariant
# plus three invariants (an ended custody accepts no input but a release; a
# release ends in Released; an uncertain append ends the custody until a
# release) and two action properties (an ended custody never returns to
# Active and Released never changes; the ending step and every later step
# keep the owner's identity, revision, records, revocations, spent uses and
# carried decisions). It requires its four witnesses reached and refuses
# fourteen seeded defects (--mutants), each by its target property alone.
# 6 steps reach every witness and mutant.
# It runs in shard audits-aa.
grant_custody_end_audit="${workspace_root}/specs/machines/grant_authority/custody_end_audit.sh"
if [[ ! -x "${grant_custody_end_audit}" ]]; then
  echo "error: grant custody end audit runner is missing from workspace runfiles: ${grant_custody_end_audit}" >&2
  exit 1
fi
if run_part audits-aa; then
  echo "running bounded grant custody end TLC audit"
  TLC_WORKERS="${tlc_workers}" "${grant_custody_end_audit}" "${GRANT_CUSTODY_END_AUDIT_MAX_STEPS:-6}" --mutants
fi

# The AuthMachine stored-publication adoption (a shell that read the
# credential's stored record asks ResolveStoredPublicationAdoption with the
# record's publication time and restores the lease from the record only on
# Take) needs two publication times to tell a later record from the lease's
# own, which the auth ci sweep (one time) never has. A hand-written audit
# over the same generated model explores every AuthMachine action over two
# times, OAuth flow membership left out, under every generated invariant plus
# two invariants: exactly one verdict is enabled, and it is Take exactly for
# a lease that requires a new sign-in for a credential it holds that was
# published strictly earlier; and no record published at or before the
# lease's own time is taken. Three action properties complete "a record is
# taken at most once" and bind the restore: a restore of a refused lease
# makes the record's time the lease's own; a refusal keeps the lease's
# publication; and a restore that gives a lease another publication than the
# last one it carried (the credential it holds, or the one it withdrew)
# advances the lease's generation, so a late refusal of the earlier
# publication names a superseded one. It requires its two witnesses reached
# (a refused lease restored from a later record by a restore arm; a lease
# that took a later publication and was refused again) and with --mutants
# refuses six seeded defects, each by one named property, so every property
# fails on a defect of its own: the Take arm without its strict order, the
# Keep arm that misses the record at the lease's own time, a restore that
# keeps the lease's own time, a refusal that advances the generation, a
# restore that keeps the generation, and a restore that advances it only
# over a held credential. 4 steps reach every witness and every mutant.
# It runs alone in shard audits-ac.
stored_publication_adoption_audit="${workspace_root}/specs/machines/auth/stored_publication_adoption_audit.sh"
if [[ ! -x "${stored_publication_adoption_audit}" ]]; then
  echo "error: stored-publication adoption audit runner is missing from workspace runfiles: ${stored_publication_adoption_audit}" >&2
  exit 1
fi
if run_part audits-ac; then
  echo "running bounded AuthMachine stored-publication adoption TLC audit"
  TLC_WORKERS="${tlc_workers}" "${stored_publication_adoption_audit}" "${STORED_PUBLICATION_ADOPTION_AUDIT_MAX_STEPS:-4}" --mutants
fi

# The requester batch rule (inputs of different requesters never share a
# run: each run stages one batch key, which includes an ungoverned input's
# requester, and a live-boundary join must carry the key the run staged) and
# the Steer lane's order across requesters (no Steer input is staged or
# joined while a Steer input admitted before it waits with another key) are
# structural in the MeerkatMachine ci sweep, which takes one step. A
# hand-written audit over the same generated model runs one runtime-loop run
# whose batch input carries one key and a late Steer input of another key
# (or none), through admission, the durable join and its resolutions,
# normalization, receipts, staging into the running run or a follow-up run,
# every run-ending arm, and a fence gap's suspension and resume, under every
# generated invariant plus two safety invariants (a run's bound inputs share
# one key; the late input never joins the batch input's run), once per pair
# of different keys. It then runs an earlier Steer input of another key ahead
# of a late one of the batch input's key under the order property, once per
# such pair. It requires four witnesses reached (a late input of the same key
# joins; one of another key runs in a run of its own; an earlier input of
# another key runs first; the late input joins once that one left the lane)
# and refuses five seeded defects (--mutants): the join without its
# live_join_same_requester guard, admission that records a batch key only
# for a governed binding, ResumeRun staging no key, and the join and
# StageForRun without the order guard. 14 steps reach every witness and
# mutant; deeper bounds run by hand.
requester_batch_audit="${workspace_root}/specs/machines/meerkat_machine/requester_batch_audit.sh"
if [[ ! -x "${requester_batch_audit}" ]]; then
  echo "error: requester batch audit runner is missing from workspace runfiles: ${requester_batch_audit}" >&2
  exit 1
fi
if run_part audits-s; then
  echo "running bounded requester batch TLC audit"
  TLC_WORKERS="${tlc_workers}" "${requester_batch_audit}" "${REQUESTER_BATCH_AUDIT_MAX_STEPS:-14}" --mutants
fi

# Several durable Steer inputs of one requester at one model boundary. The
# durable in-turn steer audit above explores one late Steer input and the
# requester batch audit pairs Steer inputs of different requesters, so
# neither takes two inputs of one requester through one boundary. A
# hand-written audit over the same generated model admits two or three Steer
# inputs of the run's own requester, in order, at the run's first model
# boundary, and explores for each the durable join, its three resolutions and
# normalization, a tool round that leaves the boundary and returns to it, a
# recall of any of them and one more Steer input admitted later, under every
# generated invariant plus six safety invariants (the three exactly-once
# invariants over every joined input; a retained join is never undone or
# joined again; a recalled input holds no join and was never retained; no
# input joins a stay at the boundary earlier than the first it may join) and
# two action properties (a recalled input stays abandoned; a recall changes
# no other input's place, delivery or join). It requires six witnesses
# reached (two and three inputs all joined in the first stay and retained;
# the first of three recalled, and the middle one, with the other two
# retained; three joins of one stay each resolved on its own; a later input
# joined in the next stay) and refuses three seeded defects (--mutants): the
# join without its model-boundary guard, the recall without its Queued guard
# and a recall that drops every delivery. 20 steps reach every witness and
# mutant; deeper bounds run by hand.
durable_multi_steer_audit="${workspace_root}/specs/machines/meerkat_machine/durable_multi_steer_audit.sh"
if [[ ! -x "${durable_multi_steer_audit}" ]]; then
  echo "error: durable multi-steer audit runner is missing from workspace runfiles: ${durable_multi_steer_audit}" >&2
  exit 1
fi
if run_part audits-d; then
  echo "running bounded durable multi-steer TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_multi_steer_audit}" "${DURABLE_MULTI_STEER_AUDIT_MAX_STEPS:-20}" --mutants
fi

# The AuthMachine source-credential publication (a publisher that re-reads
# its credential value from a source asks ResolveSourceCredentialPublication
# with the value's fingerprint and fires Acquire naming it only on Publish)
# needs two values to tell a new value from the recorded one, which the auth
# ci sweep (one string, three steps) never has. A hand-written audit over the
# same generated model explores every AuthMachine action over two values,
# OAuth flow membership left out, under every generated invariant plus two
# action properties (a refused or logged-out value is never published again
# while the lease records it; the lease generation never goes back, also when
# a restore adopts a record another process published at a lower generation)
# and two invariants (the classifier's verdict is Publish exactly when an
# Acquire arm naming the value is enabled; a MarkPublicationRefused arm
# withdraws the lease exactly when the refusal names the publication the
# lease carries in a live phase). It requires its nine witnesses reached (a
# refusal and a logout healed by another value, a run-out window renewing
# the same value, a refused and a logged-out value whose Acquire is disabled
# while another's is enabled, a newer publication a late refusal of the
# earlier one leaves valid, a refusal of the current publication withdrawing
# it, a lease that records a marker generation below its own, a lease that
# withdrew its credential and keeps its publication time). Its --mutants
# mode (by hand) refuses the Acquire guard removed, the renewal arms
# AcquireFromExpiring and AcquireFromExpired disabled, the refusal's
# correlation guard removed, a restore that takes the record's generation,
# and a publication that keeps the withdrawn publication time. 4 steps reach
# every witness. Its config is derived from the auth ci.cfg, whose profile
# samples a restore's last_refresh and refresh_attempt: they set only the
# state fields of those names, which nothing reads, and their whole domains
# made the audit's bounded space generate 140 million states (797 s locally
# with 4 TLC workers) instead of 13 million (87 s). Its --whole-domain mode,
# which nightly's machine-verify-deep job runs with --mutants, explores their
# whole domains, reaches the same witnesses and refuses the same mutants.
source_credential_publication_audit="${workspace_root}/specs/machines/auth/source_credential_publication_audit.sh"
if [[ ! -x "${source_credential_publication_audit}" ]]; then
  echo "error: source-credential publication audit runner is missing from workspace runfiles: ${source_credential_publication_audit}" >&2
  exit 1
fi
if run_part audits-s; then
  echo "running bounded AuthMachine source-credential publication TLC audit"
  TLC_WORKERS="${tlc_workers}" "${source_credential_publication_audit}" "${SOURCE_CREDENTIAL_PUBLICATION_AUDIT_MAX_STEPS:-5}"
fi

# Scoped tool grant expiry and run scope (the ToolGrantLifecycleMachine
# deadline and run guards, the deadline timer, the boundary that shows a gated
# name, the dispatch gate's fresh admission and the end it writes after a
# refusal or loses, revocation and a grant's end with its subject, reads that
# settle a due grant without loading the session, two runs and the runtime's
# signal of their ends, crash, restart, recovery of the interrupted run and
# one bounded clock rollback) spans the shell's use of the machine, which the
# machine's own ci sweep cannot see. A hand-written audit over the same
# generated model drives one grant with deadline 2 on a clock in 0..3, under
# every generated invariant plus seven invariants and one action property (no
# call handed on at or after the deadline or after the grant ended; a
# persisted end is latched across crash, restart and rollback; expiry is
# never early; revocation precedes the deadline; a visible name was shown
# before the deadline; a run-scoped grant hands on calls of its own run only;
# it never ends with its run while that run is current). It requires its
# fifteen witnesses reached (among them a grant ended with its subject
# refusing a call, the subject's end at the deadline recording expiry, and
# the subject's end of a grant whose run ended changing nothing) and refuses
# ten seeded defects (--mutants): an early expiry guard, an inclusive
# admission guard, an admission guard that ignores the run scope, a dispatch
# that reuses the boundary's verdict, a restart that revives an ended grant,
# a revoked grant handed on, a grant ended with its subject handed on, a
# boundary that trusts the stored phase, a call of another run handed on,
# and a run end signalled while the run is current. 6 steps reach every
# witness.
tool_grant_expiry_audit="${workspace_root}/specs/machines/tool_grant_lifecycle/tool_grant_expiry_audit.sh"
if [[ ! -x "${tool_grant_expiry_audit}" ]]; then
  echo "error: tool grant expiry audit runner is missing from workspace runfiles: ${tool_grant_expiry_audit}" >&2
  exit 1
fi
if run_part audits-u; then
  echo "running bounded tool grant expiry TLC audit"
  TLC_WORKERS="${tlc_workers}" "${tool_grant_expiry_audit}" "${TOOL_GRANT_EXPIRY_AUDIT_MAX_STEPS:-6}" --mutants
fi

# A host store realm's writer fence (the HostStoreWriterFenceMachine) is
# driven by a store and by other writers, which the machine's own ci sweep
# cannot see. A hand-written audit over the same generated model runs in five
# parts. Its fence part adds a store that grants tokens in order and records
# one holder's lease, acquires the writer gave up on that the store still
# decides later, a second writer that takes the fence over once, renews,
# commits and stops, and a waited-out end that comes before the store's own
# (a store that answers the remaining lease rounded down). Its scopes and
# chunks parts drive the scope classifications instead (the quarantine set,
# the poison map) and an open whose listing may fail, the scopes part with
# two conflicted incarnations of one key, the chunks part with a chunk's
# conflict met under its own name and its owner's. Its recovery part drives
# the requests to recover a poisoned scope, over an open whose listing
# passes, one conflicted incarnation and a poison map in which one key may
# hold a cause no reload lifts. Under every generated invariant each of these parts
# checks eight invariants (the realm is lost only to another writer or to the
# documented residual; a live writer resumed through a clean listing; no
# grant installed over an unseen foreign batch; no holder that renews is
# waited out again; the token never above the store's; no re-acquire after a
# failed open listing; no scope quarantined and poisoned; every request to
# recover a scope answered by an arm) and four action properties (the
# classifications only grow, and a poison leaves only in a step that
# advances its scope's generation; a poison leaves only in a step that asked
# to recover that scope, while its writer is live, for a cause a reload
# lifts, under a token above the one recorded at its poison, and a request
# that meets all of that is not refused; a scope's generation changes by
# exactly one, at its own recovery alone; the token recorded with a poison
# is the writer's in that step and stands with the poison). The frames part
# checks the exact recovery arm and every state field after a request in
# each phase. Together the five parts require seventeen reachable witnesses
# and reject twenty-four seeded defects
# (--mutants). 15 machine steps reach every witness.
writer_fence_audit="${workspace_root}/specs/machines/host_store_writer_fence/writer_fence_audit.sh"
if [[ ! -x "${writer_fence_audit}" ]]; then
  echo "error: writer fence audit runner is missing from workspace runfiles: ${writer_fence_audit}" >&2
  exit 1
fi
if run_part audits-u; then
  echo "running bounded host store writer fence TLC audit"
  TLC_WORKERS="${tlc_workers}" "${writer_fence_audit}" "${WRITER_FENCE_AUDIT_MAX_STEPS:-15}" --mutants
fi

# The dispatch contract uses the generated writer fence. Keep both on
# audits-u so affected-tests selects them together for fence changes.
stopped_writer_audit="${workspace_root}/specs/machines/host_store_writer_fence/stopped_writer_dispatch.sh"
if [[ ! -x "${stopped_writer_audit}" ]]; then
  echo "error: stopped writer dispatch runner is missing from workspace runfiles: ${stopped_writer_audit}" >&2
  exit 1
fi
if run_part audits-u; then
  echo "running bounded stopped writer dispatch TLC audit"
  TLC_WORKERS="${tlc_workers}" "${stopped_writer_audit}"
fi

dormant_demand_audit="${workspace_root}/specs/machines/mob_store_restore_lifecycle/dormant_demand.sh"
if [[ ! -f "${dormant_demand_audit}" || ! -x "${dormant_demand_audit}" ]]; then
  echo "error: dormant demand runner is missing from workspace runfiles: ${dormant_demand_audit}" >&2
  exit 1
fi
if run_part audits-u; then
  echo "running bounded dormant Mob demand TLC audit"
  TLC_WORKERS="${tlc_workers}" "${dormant_demand_audit}"
fi

# The MobMachine member lifecycle (roster recovery and reset, session
# binding, progress observations, the local Retire arms, RetireMember, the
# session ingress detach, the runtime retirement, destroy and archive
# observations, the resume path's replay arms, stop and resume) is empty in
# the MobMachine ci sweep, whose AgentIdentityValues are {}, and deep.cfg,
# which has identities, does not finish within the per-run cap: the spawn arms'
# parameters give a state millions of successors. A hand-written audit over
# the same generated model gives one identity two runtime ids, two fence
# tokens, generations 0..1 and two sessions, and drives every one of those
# arms its domains enable without spawning, under every generated invariant
# plus action properties (a member's recorded observation time never
# decreases; a new incarnation keeps no predecessor's health or failure
# record; a member runtime destroyed removes only that runtime; the mob is
# Destroyed only through a destroy it admitted; a cancel of the member's
# work, by a force cancel or a cancel of all work of its runtime, keeps the
# mob's phase and its active runs) and three
# invariants: two check why the remaining member arms cannot fire, and one
# that a resume's replay of a respawn's abandonment of a generation the
# identity has moved past (a later incarnation ended) is answered by exactly
# one arm, the stale arm, which answers no other marker. It
# explores the whole reachable space, with no step bound: its TLC VIEW
# leaves out the four counters no guard reads (model_step_count,
# topology_epoch and the identity life marker, identity_life_resets and
# identity_life_ends), which it checks first. It runs with
# TLC coverage and requires every listed arm to fire and a floor of distinct
# states, requires its seven witnesses reached (one recovers an archived
# identity's next incarnation, one replays a delayed final of an older
# generation, one replays a stale abandonment), and refuses twelve seeded
# defects (--mutants): a progress arm
# without its observation guard, that guard rendered as a plain `<=` between
# option records, which TLC cannot evaluate, a peer-only retirement-start
# replay that drops a releasing retirement's session while its ingress
# detach is pending, the stale-incarnation Retired replay with its old
# guard, which prunes the Retiring runtime of an identity held for a
# respawn, a roster recovery that keeps its predecessor's execution health,
# a runtime destroy observation that ends the mob, one that leaves its
# runtime live, and one that resets the mob's run count (the audit also starts
# and finishes one mob-level run, so the count is not always zero), a force
# cancel of the member and a cancel of all work of its runtime that reset
# the mob's run count, the
# stale abandonment arm dropped, and that arm without its
# later_generation_recorded guard.
# A second run of the same audit drops the progress observations, adds the
# mob's completion and destruction (DestroyMob, and the destroy admission,
# after which a member runtime destroyed still removes only that runtime),
# and drives every
# RetireAtScope verdict arm over every scope its domains name. It checks
# that exactly one verdict arm is enabled for every scope, and that a
# Current verdict names the identity's current runtime and fence and admits
# a Retire of that incarnation; it requires two more witnesses and refuses
# two more defects: the Current arm without its runtime and fence guards,
# and the StaleFenceToken arm overlapping NoCurrentIncarnation. It also
# fires the RetireAbsent arms of a completed and a destroyed mob, checks
# that in every phase a RetireAbsent arm is enabled exactly when the
# identity maps to no runtime, and refuses two more defects: a completed
# mob without that arm, and the arm without its identity_absent guard.
member_lifecycle_audit="${workspace_root}/specs/machines/mob_machine/member_lifecycle_audit.sh"
if [[ ! -x "${member_lifecycle_audit}" ]]; then
  echo "error: member lifecycle audit runner is missing from workspace runfiles: ${member_lifecycle_audit}" >&2
  exit 1
fi
if run_part audits-e; then
  echo "running member lifecycle TLC audit"
  TLC_WORKERS="${tlc_workers}" "${member_lifecycle_audit}" --mutants
fi

# Exercise the generated observation, replay and deferral arms before
# counting them in the MobMachine arm coverage gate on the same shard.
scheduled_flow_recovery_audit="${workspace_root}/specs/machines/mob_machine/scheduled_flow_recovery_audit.sh"
if [[ ! -f "${scheduled_flow_recovery_audit}" || ! -x "${scheduled_flow_recovery_audit}" ]]; then
  echo "error: scheduled flow recovery runner is missing or not executable: ${scheduled_flow_recovery_audit}" >&2
  exit 1
fi
if run_part audits-e; then
  echo "running scheduled flow recovery TLC audit"
  TLC_WORKERS="${tlc_workers}" "${scheduled_flow_recovery_audit}" --mutants
fi

# MobMachine member residency (Dormant, Waking, Live) is empty in the ci
# sweep, whose AgentIdentityValues are {}, so the residency invariants hold
# there only vacuously. A hand-written audit over the same generated model
# checks eleven small runs over their whole reachable space, each under a cap
# of minted wake attempts and the member lifecycle audit's VIEW
# (model_step_count and topology_epoch left out, checked first): one identity
# through the build seed, the boot plan, the seal and the host carry-out; one
# identity through every WakeMember arm, every attempt-fenced resolution (the
# fresh create of an unborn seat's session among them) and its stale twin in
# Running and Stopped, the seat session replay, the runtime-ready observation,
# every release shape, the drift and terminal classifications, the peer notice
# classification, the release verdict and the mob's stop and resume; one
# identity woken, released, retired (routed or archive-only), rotated, seated
# again on its first seat's session and destroyed; one identity in the
# Completed and Destroyed phases; one identity through an explicit resume; two
# identities and one wiring edge; two identities from the spawn ladder's
# Opened phase through the dormant seat, the embodied spawn, the release and
# the rotation; two identities woken beside each other; one identity, an
# identity entry or not and host-pending or not, rotated onto its own session
# (a respawn) beside its retirement starts, archives, wake, scoped release
# verdict and the mob's destroy; one identity whose retirement start and
# rotation are replayed and finished by the rotation's own terminal; and two
# identities, wired and with an external peer, whose committed same-session
# rotation's rows are replayed. Under every generated invariant plus the
# audit's own properties (no recovery or seat arm overwrites a phase, an open
# attempt is never replaced and ends only Live, Dormant or without a phase,
# every Waking member has an enabled closing arm of every kind, a Lifecycle
# input never wakes), WakeMember totality, a local wake that owes an endpoint
# closes Live only with it (and one owing no endpoint cause always can), a
# boot plan that never leaves a member blocking the seal, the release verdict
# helper and its agreement with the Released arm, the attempt fence on the
# routed binding refusal, the fresh create only for an unborn seat's session,
# the release epoch fence, no runtime retire routed for a member with no
# registration, a settled retirement that can always archive (under an
# admitted destroy no rotation or host carry-out holds it), no rotation under
# an admitted destroy, a resume seat unborn exactly when no build created its
# session, a rotation's terminal that records its next incarnation exempt from
# the definition's wiring rules exactly when its own input says so, a seat
# that records its member exempt exactly when its own input says so, no
# exemption after the seal but a seat's, an explicit resume that can always
# join a wake in flight before its topology whatever readiness it settled,
# holds no member work in its readiness or topology stages and reserves the
# members it rebuilds only before its readiness, a same-session terminal that
# keeps the member's session, endpoint, entry and host preparation mark and
# never unseats it, a scoped release that answers Stale for any incarnation
# but the current one, a replayed rotation its own terminal can always
# finish, a replay that keeps the edges a same-session terminal records
# again, a closed registration's report that leaves the member whose
# release was closing Dormant, and no runtime retire routed for a member
# whose release is closing, with the ASSUME over the wake refusal helper. It
# runs with TLC coverage and requires every listed arm to fire and a floor of
# distinct states per run, and requires its fifty-one witnesses reached. With
# --mutants it refuses seventy-six seeded defects, one per residency invariant
# and property (a same-session start or replay that records no started
# role, and a terminal that keeps it, among them). The lane runs it in
# three parts, each with --mutants: its whole-space runs in shard audits-g
# (--part spaces), its witness runs in shard audits-i (--part witnesses)
# and its seeded defects in shard audits-at (--part mutants).
member_residency_audit="${workspace_root}/specs/machines/mob_machine/member_residency_audit.sh"
if [[ ! -x "${member_residency_audit}" ]]; then
  echo "error: member residency audit runner is missing from workspace runfiles: ${member_residency_audit}" >&2
  exit 1
fi
if run_part audits-g; then
  echo "running bounded member residency whole-space TLC audit"
  TLC_WORKERS="${tlc_workers}" "${member_residency_audit}" --mutants --part spaces
fi
if run_part audits-i; then
  echo "running bounded member residency witness TLC audit"
  TLC_WORKERS="${tlc_workers}" "${member_residency_audit}" --mutants --part witnesses
fi
if run_part audits-at; then
  echo "running bounded member residency mutants TLC audit"
  TLC_WORKERS="${tlc_workers}" "${member_residency_audit}" --mutants --part mutants
fi

# MobMachine identity entries (an identity the host declared as its own,
# as opposed to a worker member) are reached only with identities, which the
# ci profile has none of. A hand-written audit over the same generated model
# checks ten runs over their whole reachable space, in eight parts, each in
# a shard of its own. Its two entry runs drive a replayed member and a member
# seated by the spawn ladder with or without entry custody, the replay of
# entry rows, every legacy adoption arm over the shell's sixteen raw
# observations, the admission probe, the agent lane's member admission, the
# worker reconcile and ensure, Stop and Resume, under every generated
# invariant (the entry ones among them: every entry is seated or unseated
# with a typed cause, no worker reconcile spawns or retires an entry, entry
# custody belongs to an open ladder), three ENABLED-form invariants (exactly
# one probe, agent-lane and adoption arm answers each input), the probe's
# refusal of an entry's name and three action properties (an entry only by
# the declared apply, a custody commit, an adoption from qualifying legacy
# marks or a replayed row; an adoption records an entry only from qualifying
# marks; the retirement without an adoption answers only the member it
# names). A single run over all sixteen observations reached the 900 s
# per-run cap on a hosted runner (1,575,121 states generated, 544 s locally
# with 4 TLC workers), so the two runs split them by the roster's listing:
# the listed run (--part listed, shard audits-w) drives the eight of a
# listed identity, the unlisted run (--part unlisted, shard audits-x) the
# eight of an unlisted one, 953,041 states generated each. Each reaches the
# single run's whole space (12,960 distinct states) and the two check every
# state and step it checked: identity_entry_audit.tla says why, and the
# runner checks the generated model's shape that makes it so. Their
# witnesses and mutants run in the entry part (--part entry, shard
# audits-l), with the lifecycle run. The
# lifecycle run takes the member residency audit's retire run with its
# member made an entry (the replay of its row, or its reseat's ladder opened
# with entry custody) through the dormant seat, the live and the
# archive-only retirement to its archive terminal (which keeps the entry,
# unseated and owed its seat, with its archived session recorded) and the
# reseat on that session, the rotation, the legacy fresh-life respawn and its
# refusal of an entry (in Running and Stopped), the legacy respawn's
# topology-preserving archive terminals, and the mob's destroy (DestroyMob
# and DestroyFromAny), under every generated invariant (a destroyed mob holds
# no entry and no entry custody), the retire run's own properties and five
# action properties (a seat records an entry exactly when its ladder holds
# entry custody, a rotation keeps the entry, an entry only by a custody seat
# or a replayed row; the legacy fresh-life respawn admitted only for a member
# that is no entry, and its topology-preserving archive never taking an
# entry). All three run with TLC coverage and require every listed arm to
# fire and a floor of distinct states; the entry part reaches their
# twenty-five witnesses, and --mutants refuses fourteen seeded defects: a
# reconcile that retires an entry, a probe that answers an entry's name as a
# plain duplicate, an adoption without the observation, the replay of an
# entry row on an unseated identity (in the listed run), an unlisted
# adoption that takes one legacy mark, a retirement without an adoption that
# ignores the host's intent row (in the unlisted run), an archive that drops
# the kept entry's unseated cause, a destroy's member archive that keeps the
# entry, a DestroyMob that keeps the entries, a DestroyFromAny that keeps an
# open ladder's entry custody, a rotation that drops the entry, a seat that
# ignores its ladder's entry custody, a fresh-life respawn admitted for an
# entry and a topology-preserving archive that takes an entry. Its declared
# apply runs
# (identity_entry_apply_audit.tla) make the other four parts. --part apply
# (shard audits-k): a declared member seated by its custody ladder, retired
# unlisted or not, declared again under the role its archived session was
# built under or another (with the migration from it declared or not),
# revived on its archived session or seated fresh once a forget let its
# record go, under the seal (refused while an unseated entry it does not
# list remains) and the one-entry unlist, the unmark on listing, a candidate
# composition and the forced destroy. --part legacy (shard audits-m): a
# legacy member
# adopted, unlisted and retired to every copy of the plain end (live, after
# its runtime retired, stopped, or replayed with its session archived or
# not and its incarnation local or hosted elsewhere), the replay of its
# start row (stale or not), Stop, Resume and Complete, and the mob's reset
# from each phase it leaves (its preflight with a member seated, its commit
# on an empty roster); the witnesses and mutants of its unlisted end (four
# witnesses of the end on each copy and the five mutants that keep its mark
# there) run in --part legacy-end (shard audits-y). --part roles (shard
# audits-n): a seated entry
# declared under another role or mode, a first-boot preparation, every
# WakeMember cause and a same-session rotation under another role that
# names the member's key under the new role's comms name or no endpoint,
# its terminal seating the role it started with whatever its grant; and a
# role-held member's declared migration, its same-session and fresh-session
# rotations under another role or its own, and a first-boot Resume request.
# --part hosted (shard audits-o): held creation, the held spawn and entries
# hosted on their first use, the seal that leaves a member whose spawn is in
# flight unmarked and the one-entry unlist, with Stop, Resume, Complete and
# the forced destroy (which
# ends the held spawn's ladder whether its membership committed or not), and
# the declared apply's open fact; one bound host and the placed spawn ladder,
# its remote commit, its retirement and the placed end; and an explicit
# resume over a member, Dormant or Live, whose host preparation is owed or
# not, probed while the mob is still stopped and again once it runs. They
# check every generated invariant (the declared apply's among them),
# exactly one arm answering every declaration, seal, mark replay and apply
# opening, and the declared apply's action properties
# (identity_entry_apply_audit.tla names them); they require every listed
# arm to fire, a floor of distinct states and their fifty-nine witnesses
# reached, and --mutants refuses sixty-one seeded defects: one per declared
# apply invariant and property, one per guard of the declared apply that a
# reachable state needs, two forced destroys, one that keeps a spawn ladder
# whose membership committed and one that keeps the startup binding request
# that commit recorded, and a seal that marks a member whose spawn is in
# flight, refused by its target invariant alone.
identity_entry_audit="${workspace_root}/specs/machines/mob_machine/identity_entry_audit.sh"
if [[ ! -x "${identity_entry_audit}" ]]; then
  echo "error: identity entry audit runner is missing from workspace runfiles: ${identity_entry_audit}" >&2
  exit 1
fi
if run_part audits-l; then
  echo "running bounded identity entry TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part entry
fi
if run_part audits-w; then
  echo "running bounded identity entry listed adoption TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part listed
fi
if run_part audits-x; then
  echo "running bounded identity entry unlisted adoption TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part unlisted
fi
if run_part audits-k; then
  echo "running bounded identity entry declared apply TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part apply
fi
if run_part audits-m; then
  echo "running bounded identity entry declared apply legacy TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part legacy
fi
if run_part audits-y; then
  echo "running bounded identity entry declared apply legacy end TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part legacy-end
fi
if run_part audits-n; then
  echo "running bounded identity entry declared apply roles TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part roles
fi
if run_part audits-o; then
  echo "running bounded identity entry declared apply hosted TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_entry_audit}" --mutants --part hosted
fi

# Share the apply shard with identity_entry_audit so affected-tests runs
# this composition for changes to either durable_decision or mob_machine.
identity_joint_audit="${workspace_root}/specs/machines/durable_decision/identity_joint.sh"
if [[ ! -f "${identity_joint_audit}" || ! -x "${identity_joint_audit}" ]]; then
  echo "error: decision and identity joint runner is missing from workspace runfiles: ${identity_joint_audit}" >&2
  exit 1
fi
if run_part audits-k; then
  echo "running bounded decision and identity joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${identity_joint_audit}"
fi

# The SessionDocumentMachine operator-instruction region: a hand-written
# audit drives the generated arms as the shell does (one session, two
# slots, revisions 1..2, a small and a budget-sized body, two mobs, every
# run start, all lowerings, folds at and after a run's first request,
# session writes, mob records, rebinds and releases) within the ci.cfg step
# bound, and checks the machine's own per-slot state: the slots in effect
# change only at a FreshRun start or a run-start fold and hold only Active
# slots, an application reaches the target with one entry per run start, an
# applied revoke holds, a mid-run fold keeps what is in effect, a session
# write never lowers a revision, a leading-prefix-only model applies only on
# a leading System prefix, a mob-owned target changes owner only by its own
# mob's release, a release empties the target and the next fresh run start
# revokes what the released mob had in effect, a rebind starts from the
# right target, the target stays within the active budget, a mob member's
# session takes no write or adoption of its own host, and a mob record takes
# over a session-owned target only on a member's session (an attach). It
# first checks that the generated model defines every arm it drives, and
# requires its six witnesses reached, one run each. --mutants refuses twelve
# seeded defects, each by the invariant it targets, run as the only
# invariant. No run uses -continue, which prints a trace for every violating
# state TLC checks: one run of the five witnesses hit the 900 s per-run cap
# in this shard. Not yet measured on a hosted runner; it joins this shard as
# the lightest one measured locally.
instruction_boundary_audit="${workspace_root}/specs/machines/session_document/instruction_boundary_audit.sh"
if [[ ! -x "${instruction_boundary_audit}" ]]; then
  echo "error: instruction boundary audit runner is missing from workspace runfiles: ${instruction_boundary_audit}" >&2
  exit 1
fi
if run_part audits-h; then
  echo "running bounded instruction boundary TLC audit"
  TLC_WORKERS="${tlc_workers}" "${instruction_boundary_audit}" --mutants
fi

# The MobMachine operator-instruction region (the mob's desired records, the
# owed computation, each member's delivery facts: owed, recorded,
# blocked, and the fork lineage a record written for a member and its forks
# follows) is empty in the MobMachine ci sweep, whose AgentIdentityValues
# are {}, so its member arms and member invariants hold there only
# vacuously. A hand-written audit over the same generated model
# (operator_instruction_delivery_audit.tla) checks three runs over their whole
# reachable space under a mob generation bound and a VIEW without the step
# and topology counters and the identity life marker: the write run (two
# bound Dormant members under two
# profiles; every write, revoke, preparation, record and refusal arm its
# domains reach for a mob, a profile, each of the two members as a member
# target and each as a member-and-forks target, so a record also moves from
# one member to the other, the replay of a record or its revoke, and either
# member's fork lineage recorded with the other as its root), the seat run
# (two identities seated, bound, made unborn seats, born, retired by a
# releasing retire and unseated around writes, with the release verdict of
# their sessions, their fork lineage and the end of an unseated identity's
# life) and the fork run (three identities seated, unseated and seated again
# as a second incarnation around a
# member target and two member-and-forks targets, any of them recorded as a
# fork of any other, so two forks of one member, a root that itself holds an
# entry and a member that is neither the
# record's member nor its fork). Beside every generated invariant it checks
# that a committed write, revoke or replay owes the new generation to exactly
# the members the slot's old or new target selects (a record for a member
# and its forks selects the member and every member whose lineage root it
# is), a seat owes the mob's generation, an unseat
# leaves no delivery fact, a delivery is prepared only for an owed, bound,
# born member (a placed member as a local one), a lineage record writes the
# root it is given and no other entry (a repeated one changes nothing), owes
# its member the mob's generation and is admitted
# only before the member's session recorded a snapshot, the end of an
# identity leaves it no lineage entry, no other step (a second seat of the
# same name among them) changes an entry, and no region step touches
# residency or wakes. It
# first checks that the generated model defines every arm it drives,
# requires each run's covered arms to fire and its twenty-four witnesses
# reached
# (among them a retiring member's release, after its retire unbound it,
# a member-to-member retarget that owes both members, a fork owed while
# the member it descends from is not seated, and a fork seated again that a
# record for its root owes), one
# run each, and with --mutants refuses seventeen seeded defects, each by the
# property it targets run as the only property, and requires a live-only
# delivery and a bound-only release verdict to leave their witnesses
# unreachable. No run uses -continue.
operator_instruction_delivery_audit="${workspace_root}/specs/machines/mob_machine/operator_instruction_delivery_audit.sh"
if [[ ! -x "${operator_instruction_delivery_audit}" ]]; then
  echo "error: operator-instruction delivery audit runner is missing from workspace runfiles: ${operator_instruction_delivery_audit}" >&2
  exit 1
fi
if run_part audits-h; then
  echo "running bounded operator-instruction delivery TLC audit"
  TLC_WORKERS="${tlc_workers}" "${operator_instruction_delivery_audit}" --mutants
fi

# MobMachine created identity entries (an identity an agent created, as
# opposed to one the host declared) are recorded by the boot's scan of the
# identity store's created entry rows, which the ci profile cannot reach
# either. A hand-written audit over the same generated model
# (created_identity_audit.tla, shards audits-q, audits-r, audits-t
# through audits-v and audits-ab) checks
# eighteen runs over their whole reachable space, in three parts. Its
# recovery part's scan run
# replays a seated member with or without its Declared entry's row (before
# or after the scan of its rows: no replay turns a Created entry Declared;
# its own replay never after the scan of its pending row, the boot's order)
# beside an identity without a member, and scans a row of either with every
# presence and revival record, in a running and a stopped mob, until the
# boot plan's seal: a Present row of a seated local member records a Created
# entry, one of an identity without a member an entry owed its seat (with
# its revival record), a row pending its host's preparation an entry
# awaiting it, a
# removed row the name's tombstone, and an unreadable or contradicted row (a
# Declared entry of the name, a member where the row says none, a placed
# member, the name's tombstone, a spawn ladder open for it) reserves the
# name. The reseat run scans the rows of two identities without a member and
# opens, aborts and seats their spawn ladders with every pair of custodies:
# created custody seats a Created entry owed its seat again, on its revival
# record, and a ladder opened before its name was reserved seats no member
# and is aborted; then the worker ensure, the worker reconcile and the forced
# destroy. The names run scans the rows and then drives the declarations, the
# seal over every desired set, the legacy adoption, the agent lane and the
# admission probe in a running and a stopped mob; the placed run scans the
# row of a member
# seated on a member host, before or after its remote commit. They check
# every generated invariant (the created entries' among them: only a
# store-owned entry is archived, a removed entry's name is never an entry
# or a member again, created custody belongs to an open ladder of a Created
# entry and never beside entry custody, no worker reconcile spawns a
# reserved name or retires an unreadable one, a destroyed mob holds no
# entry, custody or reserved name),
# exactly one arm answering every row, declaration, seal, adoption,
# agent-lane admission and admission probe, and four action properties (no
# spawn ladder opens for a reserved name, and no ladder close seats a member
# under one; a ladder's custody matches its name's origin, and a seat under
# created custody binds the entry's revival record; the seal never touches a
# Created entry or an unreadable name's). Its changes part (0.9.9) drives a
# change's admission (in a run of its own over the only facts it reads: it
# changes nothing) and a store-owned entry's record (exactly one arm
# answering each, a new entry taking only a free name, its cause the
# declared apply's precedence over its facts, an entry held for its
# creation never seated Dormant), a store-owned update beside a roster's
# change of the same spec (the same verdict for the same facts, seated or
# not), the removal of either custody (every removal's end but the
# destroy's tombstoning its name, the destroy ending its mark), the archive
# and unarchive (an archived identity keeping its name and never seated, an
# identity awaiting its preparation never archived, the update of either
# changing its row only), the host's preparation and its held
# constructions (an entry awaiting its preparation seated only by its
# accepted activation, an accepted activation ended only by its
# publication, a `constructed` preparation never settled without an
# attempt, at most one attempt held or activating, a removal ending a held
# attempt) with their verdicts in a run of their own, the placed and
# peer-only spawns of a store-owned identity hosted on its first use, the
# one-entry unlist (exactly one arm answering it, deciding on its identity
# alone, a record taking no name an entry or the unlisted identity's
# archived session record holds) and the replay of a removal or an archive
# in flight carried to its terminal, its one row scanned before or after
# the journal replay (no replay seats a member under an archived entry, and
# the boot plan's seal keeps an archived identity's standing), and (0.9.11)
# the owned edges an identity change declares (exactly one arm answering
# each declaration, end, plain unwire's admission and recovery, an owned
# edge ending only by its owner's end or an end's removal, keeping its
# owner while owned, and no end naming another identity ending it) and an
# adoption into store custody (exactly one arm answering each, keeping
# its member's incarnation, and taking a settled member only) and the
# downgrade cycle (exactly one arm answering each purge, each start's
# pass of a name without a row, each import and the admission after a
# purge; a purge changing nothing of the machine but its own fact; an
# import restoring a record only over no row of its name and binding a
# member in place on its incarnation; a Created entry whose row was
# purged reserved). Its doors
# part (0.9.11) drives work of either origin to a Declared entry, a Created
# entry, a reserved name and a worker, each bound to its session or
# reachable by its peer: no external work is admitted to an entry or a
# reserved name, at most one arm answers every piece of work, and an
# entry's external work is refused as an identity member. They require every
# listed arm to fire, a floor of
# distinct states (the changes part's printed until its
# first green run sets them) and their witnesses reached, and --mutants
# refuses the seeded defects named in the runner: the created entries'
# invariants and properties and the new guards a reachable state needs (a
# removal's end that leaves no tombstone or keeps its mark, a destroy that
# keeps a mark, a removal that marks an unseated entry, a store-owned
# update that skips its declared migration or its RecordOnly or swaps two
# verdicts, an archive that frees its name or takes a pending entry, a
# roster-owned identity archived, an archived entry seated or replayed, a
# tombstoned name seated, a Declared row's replay over a Created entry, a
# record over an entry's name, a new entry's cause out of precedence, an
# unlist of a Created entry, a created custody kept local, which leaves the
# placed witness unreachable, an owned edge ended by another identity, by a
# third identity's removal or not by its end's removal, a second
# declaration taking custody, a plain unwire of an owned edge admitted, an
# adoption that rotates its member, runs beside an open declared apply or
# takes an entry its unlisting retires, a purge that drops the archived
# session records, a start's pass that leaves a purged row's name
# readable, external work admitted to an entry or a reserved name, an
# identity member refusal of a worker's work, an entry's external work
# answered by no arm).
created_identity_audit="${workspace_root}/specs/machines/mob_machine/created_identity_audit.sh"
if [[ ! -x "${created_identity_audit}" ]]; then
  echo "error: created identity audit runner is missing from workspace runfiles: ${created_identity_audit}" >&2
  exit 1
fi
# Its runs are split over six shards (sized below): the recovery part's
# scan and placed runs in audits-q and its reseat and names runs in
# audits-v; the changes part's admit, commit, update and adoption runs and
# the doors part's doors run in audits-r, its archive, unlist, placement,
# recovered and edges runs in audits-t, its removal, preparation and
# prepverdicts runs in audits-u, and its cycle run in audits-ab.
if run_part audits-q; then
  echo "running bounded created identity scans TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part scan,placed
fi
if run_part audits-v; then
  echo "running bounded created identity reseats and names TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part reseat,names
fi
if run_part audits-r; then
  echo "running bounded created identity admissions, records, adoptions and doors TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part admit,commit,update,adoption,doors
fi
if run_part audits-u; then
  echo "running bounded created identity removals TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part removal
fi
if run_part audits-t; then
  echo "running bounded created identity archives, unlists and owned edges TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part archive,unlist,placement,recovered,edges
fi
if run_part audits-u; then
  echo "running bounded created identity preparations TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part preparation,prepverdicts
fi
if run_part audits-ab; then
  echo "running bounded created identity downgrade cycle TLC audit"
  TLC_WORKERS="${tlc_workers}" "${created_identity_audit}" --mutants --part cycle
fi

# The SessionDocumentMachine activation-body retirement region: a hand-written
# audit drives the generated recovery and decision arms as the shell does
# (one session, two keys, up to three rows per key, own and copied heads; a
# first recovery from any projection, torn ones included, an own activation
# as a recovery with one more row, a fork as a recovery of a prefix with
# every head copied, and the decision) within the ci.cfg step bound, and
# checks the machine's own per-key state: only the decision retires a body,
# it retires every superseded row, never lowers a recovered count and
# changes nothing else, and an own newest row keeps its body. It first
# checks that the generated model defines both arms it drives, and requires
# its three witnesses reached, each in a capped run of its own without
# -continue. --mutants refuses eight seeded defects, each run with the
# invariant it targets as its only invariant. Not yet measured; it joins the
# shard of the other session-document audit as a small one.
activation_body_retirement_audit="${workspace_root}/specs/machines/session_document/activation_body_retirement_audit.sh"
if [[ ! -x "${activation_body_retirement_audit}" ]]; then
  echo "error: activation body retirement audit runner is missing from workspace runfiles: ${activation_body_retirement_audit}" >&2
  exit 1
fi
if run_part audits-h; then
  echo "running bounded activation body retirement TLC audit"
  TLC_WORKERS="${tlc_workers}" "${activation_body_retirement_audit}" --mutants
fi

# The MobMachine arm-coverage gate: every arm of the generated model's Next
# relation is either in a hand-written audit runner's covered_actions array
# (each runner checks with TLC coverage that every listed arm fires) or named
# in specs/machines/mob_machine/arm_coverage_not_covered.txt with the reason
# no audit drives it. A stale, contradictory or reasonless entry fails it too.
# It reads model.tla and the runners only and runs no TLC, so it costs
# seconds in the shard of the member lifecycle audit it reads.
mob_arm_coverage_gate="${workspace_root}/specs/machines/mob_machine/arm_coverage_gate.sh"
if [[ ! -x "${mob_arm_coverage_gate}" ]]; then
  echo "error: MobMachine arm-coverage gate is missing from workspace runfiles: ${mob_arm_coverage_gate}" >&2
  exit 1
fi
if run_part audits-e; then
  echo "running MobMachine arm coverage gate"
  "${mob_arm_coverage_gate}"
fi

# The SessionDocumentMachine durable-tail classification (Completed,
# Repairable, Ambiguous, by the store's durable head relation, the tail's
# run-id count, terminal stop reason, dangling tool uses, orphan results and
# messages after the terminal) has three arms whose guards must partition the
# observations: the DSL declares state invariants only and the generated Next
# is a disjunction, so the ci sweep never checks it. A hand-written audit over
# the same generated model checks, with ENABLED at the initial state over all
# 1296 observation tuples, that exactly one arm answers each tuple, that a
# store-proven rewrite descendant classifies exactly like a strict one, and
# that it holds as Ambiguous without exactly one run id. It first checks on
# the generated model that the three arms read no state but phase, so the
# initial state stands for every state, and requires its witness reached.
# --mutants refuses fourteen seeded defects, each by the invariant it
# targets. It needs no step bound.
durable_tail_classification_audit="${workspace_root}/specs/machines/session_document/durable_tail_classification_audit.sh"
if [[ ! -x "${durable_tail_classification_audit}" ]]; then
  echo "error: durable-tail classification audit runner is missing from workspace runfiles: ${durable_tail_classification_audit}" >&2
  exit 1
fi
if run_part audits-as; then
  echo "running bounded durable-tail classification TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_tail_classification_audit}" --mutants
fi

# The MobMachine member dispatch admission verdict
# (ResolveMemberDispatchAdmission*: AskHost, Inherit, Refused, NoneRequired,
# by the build's observed lineage and the host's answer) has four arms in
# each phase whose guards must partition the observations, a lineage that
# runs under a host's tool dispatch admission must never be built without
# one, and an Unknown lineage (a fork-derived member whose spawn row records
# none) only once the host derived none: the DSL declares state invariants
# only and the generated Next
# is a disjunction, so the ci sweep never checks it. A hand-written audit
# over the same generated model checks, with ENABLED at the initial state
# over all 21 observation pairs, that exactly one arm answers each pair with
# the verdict the shell mirrors. It first checks on the generated model that
# the arms read no state but phase, and that each arm's copies in the
# Stopped, Completed and Destroyed phases have its Running guards, so the
# initial state stands for every state; then requires every Running arm to
# fire in a one-step run (TLC coverage) and its witness reached. --mutants
# refuses one seeded defect per verdict arm and two for the Unknown lineage,
# each by the invariant it targets. It needs no step bound; hosted it took
# 94-141 s on the main pushes of 2026-11-25 to 2026-11-29.
member_dispatch_admission_audit="${workspace_root}/specs/machines/mob_machine/member_dispatch_admission_audit.sh"
if [[ ! -x "${member_dispatch_admission_audit}" ]]; then
  echo "error: member dispatch admission audit runner is missing from workspace runfiles: ${member_dispatch_admission_audit}" >&2
  exit 1
fi
if run_part audits-as; then
  echo "running member dispatch admission TLC audit"
  TLC_WORKERS="${tlc_workers}" "${member_dispatch_admission_audit}" --mutants
fi

# The MeerkatMachine durable-tail recovery authorization
# (AuthorizeDurableTailRecovery*, Idle and Retired) over the drive's
# store-proven ownership (NotProven, ExclusiveHost, ExclusiveWriter): a
# hand-written audit over the same generated model checks, with ENABLED in
# each state of a short walk (Idle and Retired, with no terminal run, the
# candidate's run terminal, or another run terminal) over all 2160
# observation tuples, that exactly one arm answers each tuple, that an
# unproven drive gates on the persisted facts as before, that ownership never
# admits another run or an undecodable row, that a host decides as a restart
# does over the row read as quiescent, and that a writer decides as for a
# retired runtime and never continues a run. It first checks on the
# generated model that the arms read no state but phase, the current run and
# the terminal run, so the walk stands for every state without a current
# run, and requires its four witnesses reached. --mutants refuses eleven
# seeded defects, each by the invariant it targets.
durable_tail_recovery_ownership_audit="${workspace_root}/specs/machines/meerkat_machine/durable_tail_recovery_ownership_audit.sh"
if [[ ! -x "${durable_tail_recovery_ownership_audit}" ]]; then
  echo "error: durable-tail recovery ownership audit runner is missing from workspace runfiles: ${durable_tail_recovery_ownership_audit}" >&2
  exit 1
fi
if run_part audits-d; then
  echo "running bounded durable-tail recovery ownership TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_tail_recovery_ownership_audit}" --mutants
fi

# The ApprovalLifecycleMachine entered state of a reviewed effect (a spent
# attempt stays Used while its admitting dispatch is live or a step admitted
# under it is in flight; AdmitEnteredStep and FinishEnteredStep never spend;
# the dispatch end releases the attempt, or closes its effect until the last
# admitted step finishes) needs two attempts, a step count and a dispatch
# end with steps in flight, which the ci sweep (one id, six steps) never
# reaches. A hand-written audit over the same generated model drives a
# model-reviewed and a consented attempt through their spends, step
# admissions and finishes requested at any time, and the dispatch end with
# zero, one or more steps in flight, under every generated invariant plus six
# history invariants and one action property. It requires every new arm to
# fire (TLC coverage), three scenario witnesses reached (the dispatch
# cancelled while a step is in flight, a step refused after the release, the
# helper graph admission and two children under one consent spend) and
# refuses ten seeded defects (--mutants). 16 steps reach both attempts
# entered with two steps each and both dispatches ending with steps in
# flight.
entered_step_audit="${workspace_root}/specs/machines/approval_lifecycle/entered_step_audit.sh"
if [[ ! -x "${entered_step_audit}" ]]; then
  echo "error: approval entered-step audit runner is missing from workspace runfiles: ${entered_step_audit}" >&2
  exit 1
fi
if run_part audits-c; then
  echo "running bounded approval entered-step TLC audit"
  TLC_WORKERS="${tlc_workers}" "${entered_step_audit}" "${ENTERED_STEP_AUDIT_MAX_STEPS:-16}" --mutants
fi

# The durable decision record (DurableDecisionMachine: one decision's sealed
# binding, its attested decision, the execution permit and the executed
# fact, expiry, withdrawal, the requester notice an ended decision owes, and
# an executed decision's cleanup and its one reply) is model-checked by a
# hand-written audit over the generated model: every input in every phase,
# through one wrapper per arm, under every generated invariant plus eighteen
# step properties (terminals latch; approvals and rejections attested;
# execution only from Approved with the held binding; expiry only at the
# deadline and, for an approved decision, only without an outstanding permit
# or by its release; withdrawal only while open by the requester or the
# host; the sealed binding never changes; the notice owed once at the end;
# no permit at or after the deadline; a release clears the permit; a human
# decision decided only when observed at or after its first presentation,
# and refused for the order only before it; a permit only for an approver
# still current; a cleanup opened only under a permit and settled only after
# the end; one reply settled; planning and unavailable receipts preserve
# state) and four state invariants (a commit stays settleable, the earliest
# presentation wins, the exact executor step is enabled and an outstanding
# permit prevents retry). The audit requires every wrapper to fire,
# reaches 28 witnesses and rejects 45 defects (46 from 7 steps). 6
# steps reach every witness. The lane runs it in three parts, each run in
# exactly one of them: its whole-space run in shard audits-j (--part space),
# its witness runs in shard audits-z (--part witnesses) and its seeded
# defects in shard audits-a (--part mutants).
durable_decision_audit="${workspace_root}/specs/machines/durable_decision/durable_decision_audit.sh"
if [[ ! -x "${durable_decision_audit}" ]]; then
  echo "error: durable decision audit runner is missing from workspace runfiles: ${durable_decision_audit}" >&2
  exit 1
fi
if run_part audits-j; then
  echo "running bounded durable decision whole-space TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_decision_audit}" "${DURABLE_DECISION_AUDIT_MAX_STEPS:-6}" --part space
fi
if run_part audits-z; then
  echo "running bounded durable decision witness TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_decision_audit}" "${DURABLE_DECISION_AUDIT_MAX_STEPS:-6}" --part witnesses
fi
if run_part audits-a; then
  echo "running bounded durable decision seeded-defect TLC audit"
  TLC_WORKERS="${tlc_workers}" "${durable_decision_audit}" "${DURABLE_DECISION_AUDIT_MAX_STEPS:-6}" --part mutants
fi

# Check permit settlement against the actual tool grant model. The joint
# runner checks safety, reaches its witnesses and rejects the seeded defects.
# Share the expiry shard so affected-tests selects this joint check for
# edits to either durable_decision or tool_grant_lifecycle.
tool_grant_joint_audit="${workspace_root}/specs/machines/durable_decision/tool_grant_joint.sh"
if [[ ! -x "${tool_grant_joint_audit}" ]]; then
  echo "error: decision and tool grant joint runner is missing from workspace runfiles: ${tool_grant_joint_audit}" >&2
  exit 1
fi
if run_part audits-u; then
  echo "running bounded decision and tool grant joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${tool_grant_joint_audit}"
fi

# The host's continuity witness of one attention weighing ledger
# (WorkAttentionContinuityWitnessMachine: a reading is carried only on a
# ledger that holds every start the witness confirmed, every resolution the
# ledger committed after announcing it and no resolution that was never
# announced; the witness is unseated only after a mismatch or after a kill
# between a resolution's announcement and its commit, and is seated again by
# the declared restore only) is model-checked by a hand-written audit over
# the generated model: one ledger, the process that writes it under the
# witness's protocol and may be killed between any two steps, one older copy
# of the root that may be put back, one declared restore and one write the
# witness never heard of, under every generated invariant plus seven state
# invariants and five step properties of its own. It requires twenty-one
# witnesses reached and refuses thirteen seeded defects (--mutants), each by
# the one property it names; a witness or seeded-defect run counts only with
# exactly one whole violation line for its own name and a TLC exit status
# that is neither 0 nor the cap's 3. The step bound is the runner's required
# first argument, 12 or more (the deepest witness takes 11 machine steps,
# the deepest seeded defect 12); the lane gives 20. The runner keeps every
# config, log and trace and removes nothing, so the lane names it a
# directory of the lane's own and removes that after a run that passed (a
# failed run's directory stays, with its logs).
continuity_witness_audit="${workspace_root}/specs/machines/work_attention_continuity_witness/continuity_witness_audit.sh"
if [[ ! -x "${continuity_witness_audit}" ]]; then
  echo "error: continuity witness audit runner is missing from workspace runfiles: ${continuity_witness_audit}" >&2
  exit 1
fi
if run_part audits-k; then
  echo "running bounded continuity witness TLC audit"
  continuity_witness_kept="$(mktemp -d "${TMPDIR:-/tmp}/continuity-witness-audit.XXXXXX")"
  CONTINUITY_WITNESS_AUDIT_OUT="${continuity_witness_kept}/kept" TLC_WORKERS="${tlc_workers}" \
    "${continuity_witness_audit}" "${CONTINUITY_WITNESS_AUDIT_MAX_STEPS:-20}" --mutants
  rm -rf "${continuity_witness_kept}"
fi

# Approval-carried child grants (GrantAuthorityMachine: a grant under a child
# rule has children only through a person's decision for the rule's approver
# id, and such a child serves its own requester, work and operation, at most
# its uses) are model-checked by a hand-written audit over the generated
# model: a parent without a rule or under one of two rules, children with
# the valid approval or one defect, uses with the valid facts or one defect
# at a clock in 0..3, revocations, an uncertain journal write, one restart
# from the journal and two concurrent attempts, under every generated
# invariant plus eight step properties (a use names its leaf's exact
# operation, requester and work; a child under a rule meets it, with an
# assurance it accepts; an approval child only under a rule, with the
# approved request's terms, depth 0, a window and a use; nothing spent for
# an approver no longer current; a spend advances the revision) and three
# state invariants (no use beyond the uses; one grant per decision; every
# entered use spent in the journal). It requires every wrapper to fire,
# fourteen witnesses reached and refuses thirteen seeded defects
# (--mutants). 6 steps reach every witness.
approval_grant_audit="${workspace_root}/specs/machines/grant_authority/approval_grant_audit.sh"
if [[ ! -x "${approval_grant_audit}" ]]; then
  echo "error: approval grant audit runner is missing from workspace runfiles: ${approval_grant_audit}" >&2
  exit 1
fi
if run_part audits-b; then
  echo "running bounded approval grant TLC audit"
  TLC_WORKERS="${tlc_workers}" "${approval_grant_audit}" "${APPROVAL_GRANT_AUDIT_MAX_STEPS:-6}" --mutants
fi

# Keep this with approval_grant_audit so affected-tests selects the joint
# check on changes to either durable_decision or grant_authority.
approval_joint_audit="${workspace_root}/specs/machines/durable_decision/approval_joint.sh"
if [[ ! -x "${approval_joint_audit}" ]]; then
  echo "error: decision and approval grant joint runner is missing from workspace runfiles: ${approval_joint_audit}" >&2
  exit 1
fi
if run_part audits-b; then
  echo "running bounded decision and approval grant joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${approval_joint_audit}"
fi

# The latest-wins rule for peer messages (a later peer message supersedes
# the earlier input its admission names only at its own acceptance, and only
# when that input is still tracked, still waits in a lane, is not joined to a
# live boundary and has the later message's batch key) is model-checked by a
# hand-written audit over the generated MeerkatMachine model: an earlier peer
# message beside a going run or in an idle session, a later input through
# the three admission arms with every offer the driver could make, also
# after it is tracked, its acceptance, SupersedeInput in both directions, a
# run taking a message and giving it back, the live-boundary join and the
# abandonment of a message, for two messages and for a chain of three, under
# every generated invariant plus eight step properties and two state
# invariants. It requires sixteen witnesses reached, three stated limits
# among them (a replaced message stays ended when its replacer ends
# undelivered, also along a chain of three; a run takes the later message of
# a key first, for each pair of lanes), and refuses thirteen seeded defects
# with three controls (--mutants). 14 steps reach every witness but the
# chain's, which the runner makes at 15.
peer_message_supersede_audit="${workspace_root}/specs/machines/meerkat_machine/peer_message_supersede_audit.sh"
if [[ ! -x "${peer_message_supersede_audit}" ]]; then
  echo "error: peer message supersede audit runner is missing from workspace runfiles: ${peer_message_supersede_audit}" >&2
  exit 1
fi
if run_part audits-az; then
  echo "running bounded peer message supersede TLC audit"
  TLC_WORKERS="${tlc_workers}" "${peer_message_supersede_audit}" "${PEER_MESSAGE_SUPERSEDE_AUDIT_MAX_STEPS:-14}" --mutants
fi

# Whether an owed attention turn may start, and what a start, its end, a
# write and a reconciliation leave of the weighing record
# (WorkAttentionLifecycleMachine), is model-checked by a hand-written audit
# over the generated model: one item (its claim, its lease, its revision), a
# clock, the host's switch and a ledger's row, with every observation handed
# to the generated arms. It checks every generated invariant plus
# twenty-two invariants and forty-eight action properties over the whole
# bounded space, in three runs that each explore it under a view and check
# each property in exactly one of them, and every property again one machine
# step past the bound in a quiet world; it requires 112
# witnesses reached (eighty-one states and thirty-one steps) and refuses
# 254 seeded defects, each by the one property it names (--mutants).
# 6 steps reach every witness but one, which the runner makes at 7. The
# lane runs it in nine parts over eight shards, each run in exactly one of
# them: its three whole-space runs in audits-ae, audits-af and audits-ag
# (--part space-a, space-b, space-c), its quiet-world run and the first
# group of its witnesses in audits-ai (--part quiet, --part witnesses-a),
# the second group in audits-aj (--part witnesses-b) and its three groups
# of seeded defects in audits-ak, audits-al and audits-am (--part
# mutants-a, mutants-b, mutants-c).
attention_turn_start_audit="${workspace_root}/specs/machines/work_attention_lifecycle/attention_turn_start_audit.sh"
if [[ ! -x "${attention_turn_start_audit}" ]]; then
  echo "error: attention turn start audit runner is missing from workspace runfiles: ${attention_turn_start_audit}" >&2
  exit 1
fi
# usage: attention_turn_start_part <runner> <part>; one part of that
# audit, the runner named by the part's own block. The
# runner keeps every config, log and copy of the model it makes and removes
# nothing: the lane gives it a directory, removes it when the part passed
# and leaves it, named in the runner's first line, when the part failed.
attention_turn_start_part() {
  local kept
  kept="$(mktemp -d "${TMPDIR:-/tmp}/attention-turn-start-audit.XXXXXX")"
  ATTENTION_TURN_START_AUDIT_OUT="${kept}/kept" TLC_WORKERS="${tlc_workers}" \
    "$1" "${ATTENTION_TURN_START_AUDIT_MAX_STEPS:-6}" --mutants --part "$2"
  rm -rf "${kept}"
}
if run_part audits-ae; then
  echo "running bounded attention turn start space-a TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" space-a
fi
if run_part audits-af; then
  echo "running bounded attention turn start space-b TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" space-b
fi
if run_part audits-ag; then
  echo "running bounded attention turn start space-c TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" space-c
fi
if run_part audits-ai; then
  echo "running bounded attention turn start quiet TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" quiet
  echo "running bounded attention turn start witnesses-a TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" witnesses-a
fi
if run_part audits-aj; then
  echo "running bounded attention turn start witnesses-b TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" witnesses-b
fi
if run_part audits-ak; then
  echo "running bounded attention turn start mutants-a TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" mutants-a
fi
if run_part audits-al; then
  echo "running bounded attention turn start mutants-b TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" mutants-b
fi
if run_part audits-am; then
  echo "running bounded attention turn start mutants-c TLC audit"
  attention_turn_start_part "${attention_turn_start_audit}" mutants-c
fi

# One work order's lifecycle (WorkOrderLifecycleMachine: who may offer,
# accept, decline, withdraw, replace, close and sever an order, at which
# version and in which phase; on which facts an offer is admitted, an offer
# runs out, a holder lapses and a holder whose seat ended is severed; what a
# read is told) is model-checked by a hand-written audit over the generated
# model: every generated invariant and the audit's own over the whole space
# within the step bound, then one run per reachability witness, each of which
# TLC must report violated, so that no property holds because nothing happens.
# It first checks that the generated model defines every arm it composes and
# has no moving arm it leaves out. The deepest witness takes 4 steps; the lane
# runs the audit at 5. The lane runs the plain run only, in three parts cut by
# the witnesses' position in the runner's list, each run in exactly one of
# them (sized below; a part's last line gives its witnesses by number): the
# whole-space run and the first part of the witnesses in shard audits-au
# (--part 1/3), the second part of the witnesses in shard audits-ao (--part
# 2/3) and the third part of the witnesses in shard audits-ap (--part 3/3).
# The runner's seeded defects (--mutants) are in no shard and are run by hand.
work_order_lifecycle_audit="${workspace_root}/specs/machines/work_order_lifecycle/work_order_lifecycle_audit.sh"
if [[ ! -x "${work_order_lifecycle_audit}" ]]; then
  echo "error: work order lifecycle audit runner is missing from workspace runfiles: ${work_order_lifecycle_audit}" >&2
  exit 1
fi
if run_part audits-au; then
  echo "running bounded work order lifecycle whole-space and witness part 1 of 3 TLC audit"
  TLC_WORKERS="${tlc_workers}" "${work_order_lifecycle_audit}" "${WORK_ORDER_LIFECYCLE_AUDIT_MAX_STEPS:-5}" --part 1/3
fi
if run_part audits-ao; then
  echo "running WorkGraph manual hold recovery and conditional progress TLC audit"
  "${workspace_root}/specs/machines/work_graph_lifecycle/manual_hold_audit.sh"
  echo "running bounded work order lifecycle witness part 2 of 3 TLC audit"
  TLC_WORKERS="${tlc_workers}" "${work_order_lifecycle_audit}" "${WORK_ORDER_LIFECYCLE_AUDIT_MAX_STEPS:-5}" --part 2/3
fi
if run_part audits-ap; then
  echo "running bounded work order lifecycle witness part 3 of 3 TLC audit"
  TLC_WORKERS="${tlc_workers}" "${work_order_lifecycle_audit}" "${WORK_ORDER_LIFECYCLE_AUDIT_MAX_STEPS:-5}" --part 3/3
fi

# The product-guidance region of the SessionDocumentMachine (when a session
# is given a guidance text: at birth by the build that creates it, at a
# fresh run start whose text resolved and is due on the road, and never on a
# closed road to a session that existed before; what a fold, a fork, a
# recovery and a replacement of the birth prompt keep and return to due) is
# model-checked by a hand-written audit over the generated model, driven as
# the shell drives it: every generated invariant and the audit's own over
# the whole space, then one run per reachability witness, each of which TLC
# must report violated. It first checks that the generated model defines
# every arm with the parameters the audit passes. --mutants refuses each
# seeded defect with the invariant it targets, as that run's only invariant.
# It runs alone in shard audits-aq (sized below).
guidance_region_audit="${workspace_root}/specs/machines/session_document/guidance_region_audit.sh"
if [[ ! -x "${guidance_region_audit}" ]]; then
  echo "error: guidance region audit runner is missing from workspace runfiles: ${guidance_region_audit}" >&2
  exit 1
fi
if run_part audits-aq; then
  echo "running bounded session guidance region TLC audit"
  TLC_WORKERS="${tlc_workers}" "${guidance_region_audit}" --mutants
fi

# Joint audits include their safety sweep, reachability checks and seeded
# defects in one invocation. Keep the literal assignments and run_part
# blocks visible to scripts/affected-tests.mjs.
recovery_joint_audit="${workspace_root}/specs/machines/meerkat_machine/recovery_joint.sh"
if [[ ! -f "${recovery_joint_audit}" || ! -x "${recovery_joint_audit}" ]]; then
  echo "error: recovery_joint runner is missing or not executable: ${recovery_joint_audit}" >&2
  exit 1
fi
if run_part audits-ax; then
  echo "running bounded recovery_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${recovery_joint_audit}"
fi

job_recipient_joint_audit="${workspace_root}/specs/machines/runtime_delivery/job_recipient_joint.sh"
if [[ ! -f "${job_recipient_joint_audit}" || ! -x "${job_recipient_joint_audit}" ]]; then
  echo "error: job_recipient_joint runner is missing or not executable: ${job_recipient_joint_audit}" >&2
  exit 1
fi
if run_part audits-an; then
  echo "running bounded job_recipient_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${job_recipient_joint_audit}"
fi

runtime_admission_joint_audit="${workspace_root}/specs/machines/occurrence_lifecycle/runtime_admission_joint.sh"
if [[ ! -f "${runtime_admission_joint_audit}" || ! -x "${runtime_admission_joint_audit}" ]]; then
  echo "error: runtime_admission_joint runner is missing or not executable: ${runtime_admission_joint_audit}" >&2
  exit 1
fi
if run_part audits-as; then
  echo "running bounded runtime_admission_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${runtime_admission_joint_audit}"
fi

dispatch_joint_audit="${workspace_root}/specs/machines/tool_grant_lifecycle/dispatch_joint.sh"
if [[ ! -f "${dispatch_joint_audit}" || ! -x "${dispatch_joint_audit}" ]]; then
  echo "error: dispatch_joint runner is missing or not executable: ${dispatch_joint_audit}" >&2
  exit 1
fi
if run_part audits-ab; then
  echo "running bounded dispatch_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${dispatch_joint_audit}"
fi

council_fork_joint_audit="${workspace_root}/specs/machines/temporary_council_lifecycle/council_fork_joint.sh"
if [[ ! -f "${council_fork_joint_audit}" || ! -x "${council_fork_joint_audit}" ]]; then
  echo "error: council_fork_joint runner is missing or not executable: ${council_fork_joint_audit}" >&2
  exit 1
fi
if run_part audits-ao; then
  echo "running bounded council_fork_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${council_fork_joint_audit}"
fi

flow_joint_audit="${workspace_root}/specs/machines/work_execution_lifecycle/flow_joint.sh"
if [[ ! -f "${flow_joint_audit}" || ! -x "${flow_joint_audit}" ]]; then
  echo "error: flow_joint runner is missing or not executable: ${flow_joint_audit}" >&2
  exit 1
fi
if run_part audits-au; then
  echo "running bounded flow_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${flow_joint_audit}"
fi

attention_retry_joint_audit="${workspace_root}/specs/machines/work_attention_lifecycle/attention_retry_joint.sh"
if [[ ! -f "${attention_retry_joint_audit}" || ! -x "${attention_retry_joint_audit}" ]]; then
  echo "error: attention_retry_joint runner is missing or not executable: ${attention_retry_joint_audit}" >&2
  exit 1
fi
if run_part audits-ae; then
  echo "running bounded attention_retry_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${attention_retry_joint_audit}"
fi

wait_timer_joint_audit="${workspace_root}/specs/machines/work_wait_lifecycle/wait_timer_joint.sh"
if [[ ! -f "${wait_timer_joint_audit}" || ! -x "${wait_timer_joint_audit}" ]]; then
  echo "error: wait_timer_joint runner is missing or not executable: ${wait_timer_joint_audit}" >&2
  exit 1
fi
if run_part audits-ay; then
  echo "running bounded wait_timer_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${wait_timer_joint_audit}"
fi

order_seat_joint_audit="${workspace_root}/specs/machines/work_order_lifecycle/order_seat_joint.sh"
if [[ ! -f "${order_seat_joint_audit}" || ! -x "${order_seat_joint_audit}" ]]; then
  echo "error: order_seat_joint runner is missing or not executable: ${order_seat_joint_audit}" >&2
  exit 1
fi
if run_part audits-ap; then
  echo "running bounded order_seat_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${order_seat_joint_audit}"
fi

instruction_placement_joint_audit="${workspace_root}/specs/machines/mob_machine/instruction_placement_joint.sh"
if [[ ! -f "${instruction_placement_joint_audit}" || ! -x "${instruction_placement_joint_audit}" ]]; then
  echo "error: instruction_placement_joint runner is missing or not executable: ${instruction_placement_joint_audit}" >&2
  exit 1
fi
if run_part audits-aq; then
  echo "running bounded instruction_placement_joint TLC audit"
  TLC_WORKERS="${tlc_workers}" "${instruction_placement_joint_audit}"
fi

# Broad composition full-TLC skips are CI-time/memory-budget exceptions, NOT
# codegen defects. `machine-verify` still validates drift and the generated
# ci.cfg structural-invariant contract before honoring these skips. The earlier
# "Unknown operator" gap (mob
# coordination temporal predicates referenced but not emitted) was RESOLVED by
# the LUC-524 machine-authority work: the generated composition model
# (specs/compositions/meerkat_mob_seam/model.tla) now parses cleanly under SANY
# (zero unknown-operator/semantic errors). What remains is scale — the emitted
# model is very large and a full ci.cfg state-space sweep does not yet fit the
# CI budget. The per-machine specs still model-check, and `machine-check-drift`
# (below + on the default cargo CI lane) keeps the generated kernels honest.
# The skip covers only the full ci.cfg sweep: each skipped composition's
# scripted witnesses still run with the completion proof (the meerkat_mob_seam
# runtime-binding, retire and destroy round trips, and adaptive's
# layer_terminal_feedback, which is also proven directly above).
#
# `adaptive_mob_bundle` has a canonical route for layer-terminal feedback,
# generated driver, checked-in witness config, ci.cfg structural invariant, and
# the bounded witness TLC proof above. It still composes two full MobMachine
# instances, so the full composition TLC sweep exceeds the required CI budget.
#
# `work_order_item_bundle` declares no entry input, so its ci.cfg state
# space is its initial state: no arm fires without a pending input, and
# what the sweep checks there is the structural route invariants, which
# `machine-verify` validates before honoring the skip. Finding that out
# costs TLC one pass over the order machine's raw-fact product for each of
# its arms (its inputs carry every fact a decision reads), which does not
# fit the per-run cap (killed at 900 s, TLC INCOMPLETE, on a loaded host
# with 4 workers). Its five scripted witnesses still run with the
# completion proof: an accepted assignment creates and claims the item, a
# holder's closure closes it each way and the item's close stops its
# attention, a sever at a seat end releases it and stops its attention.
#
# The live delegation steer and live media health audits above run on their
# own first (on the main pushes of 2026-11-25 to 2026-11-29 the live
# delegation steer audit took 34-52 s hosted and the live media health
# audit 112-177 s).
#
# Scheduling: the two audits and `machine-verify` are independent TLC work.
# With a total budget of at least four 4-worker shares (TLC_WORKERS, or the
# core count), the audits run concurrently with `machine-verify`, which itself
# runs its TLC jobs concurrently within the remaining workers. Below that,
# `machine-verify` would keep a single 4-worker share and its longest sweep
# would set the lane time (a 12-worker budget took 688 s that way, slower than
# an 8-worker budget running everything in sequence), so it runs sequentially. Each concurrent
# audit JVM gets 4 workers, GC threads capped to match, and a heap share
# proportional to its workers; `machine-verify` gets the rest of both budgets,
# so the totals are never exceeded. Outputs are captured and printed in the
# fixed lane order below, and the lane fails if any part fails. A smaller
# budget runs everything sequentially, exactly as before.
audit_workers=4
run_machine_verify() {
  "${xtask_bin}" machine-verify --all --skip-cargo-tests \
    --skip-tlc-composition meerkat_mob_seam \
    --skip-tlc-composition adaptive_mob_bundle \
    --skip-tlc-composition work_order_item_bundle
}

# Shard assignment balances measured audit cost on hosted 4-vCPU CI runners
# (4 TLC workers, default bounds), where each TLC run's JVM start and model
# parse is most of a small audit. Hosted seconds per audit are the lowest and
# highest of the 0.9.9 release runs (pull requests 41473326233 and
# 41581056376, main pushes 41594713659, 41605379855 and 41608949055,
# 2026-11-02 and 2026-11-03), and each shard's job time is its range on the
# three pushes, 7-26 s of it checkout and TLC setup:
# audits-a = live unregister cleanup 238-341, mob operator grant with
# --mutants 158-240: 414-602 s (500 s at the median of the 42 pull-request
# runs of 2026-11-09 to 2026-11-20, 637 s at most), and the durable decision
# audit's seeded defects (--part mutants; thirty-five runs, 139 s and 184 s
# of audits-j on pull-request runs 44399170268 and 44819129634; 73 s locally
# with 4 TLC workers): about 640-820 s;
# audits-b = durable in-turn steer with its per-kind goal runs 348-610, live
# delegation steer 34-51: 514-685 s, and the retained-run settle audit with
# --mutants (0.9.11), from audits-r, which it joined as the lighter of
# audits-b and audits-c: 114 s locally with 4 TLC workers, not yet measured
# on a hosted runner, about 140-215 s at audits-r's 1.24-1.88x, so about
# 655-900 s; 878 s on pull-request run 46604490683. The durable in-turn steer
# audit then moved to audits-ba, audits-bb, audits-bc and audits-bd, with its
# whole-space runs over every content kind: the two audits left took
# 181-207 s locally with 8 TLC workers, about 175-270 s hosted by the figures
# above (an estimate); with the retired drain starts the retained-run settle
# audit runs twenty-six TLC runs at bound 11 where it ran twenty at bound 10:
# 181-200 s alone locally with 8 TLC workers on a loaded host, against
# 138-146 s before (two readings under load 294 and 200 at their end, not
# counted), 43-54 s more; the two audits then take about 225-260 s locally,
# about 220-340 s hosted at the same factors (an estimate, not a measurement).
# The approval grant audit moves here from audits-c with its new joint
# decision audit. They took 17 and 11 s locally with four workers. At the
# historical upper factor of 3.8, that adds about 106 s to this estimate;
# audits-c = materialization-rollback keep with --mutants 267-309, live
# worker start after close 25-29, approval entered-step with --mutants
# 20-24: 656-663 s with the run-start hold audit (242-293), which moved to
# audits-q, so about 370-375 s; and the live admitted start after close audit
# with --mutants (twenty-nine runs, 237 s on eight local workers, not yet
# measured hosted; the live worker start after close audit's three runs take
# 25-29 s): about 600-700 s;
# audits-d = durable-tail recovery ownership with --mutants 143-238,
# live-context outbox 100-146, peer request maps with --mutants 87-134,
# live-context result barrier with --mutants 25-39: 383-555 s, and the
# durable in-turn steer audit's recovery scene with --mutants (eight runs,
# 60 s locally with 4 TLC workers, not yet measured on a hosted runner,
# about 70-230 s at the 1.2-3.8x below): about 455-785 s, whose upper end
# is past the 720 s target below;
# audits-e = member lifecycle and scheduled flow recovery with --mutants,
# plus MobMachine arm coverage. Job 156708661629 spent 815 s on lifecycle and
# under 1 s on arm coverage. The three audits moved to audits-as took
# another 338 s, taking the old shard past the pull request budget.
# audits-f = requeue-across-stop 222-303, live media health 125-176,
# live-context causal-tail batch with --mutants 86-125: 618-742 s with the
# generation high-water audit with --mutants (102-126), which moved to
# audits-r, so about 516-616 s. On the 0.9.9 release branch the shard also
# ran the AuthMachine source-credential publication audit and the tool grant
# expiry audit, and a pull request's run passed its 20-minute job timeout
# (20m18s on 41581056376); those two moved to audits-s and audits-u;
# audits-g = member residency's whole-space runs (--part spaces), alone: the
# audit 473-627, the shard 605-630 s;
# audits-h = input controller hold with --mutants 126-192, the MobMachine
# operator-instruction delivery audit with --mutants 269 with its fork
# run (90207 states, about 66 s of it), its lineage witnesses and mutants
# (measured once locally with 8 TLC workers on a loaded host; 82-134 before
# them), the
# SessionDocumentMachine instruction boundary audit with --mutants 41-70 and
# activation-body retirement audit with --mutants 15-23, and the
# ScheduleLifecycleMachine superseded-ack retention audit with --mutants
# 7-11: 389-445 s before the delivery audit's fork run, which adds about
# 135-190 s. On pull-request runs 44819129634 and 44838991962 the shard
# took 756 s and 1062 s: the delivery audit 515 s and 737 s, the input
# controller hold audit 142 s and 196 s, the other three 68 s and 100 s.
# The input controller hold audit moved to audits-aa: about 610-865 s, and
# about 890 s at the pace of the shard's slowest run (1089 s);
# audits-i = member residency's witness runs (--part witnesses), alone: the
# audit 346-542, the shard 357-565 s;
# audits-j = the durable decision audit's whole-space run (--part space),
# alone. The whole audit with --mutants ran here alone: 182-372 s (the shard
# 206-398 s) on those 0.9.9 runs, then 833-1598 s (1180 s at the median) on
# the 42 pull-request runs of 2026-11-09 to 2026-11-20, after its space grew
# from 42729 to 81907 distinct states (10.3 to 25.1 million generated), its
# witnesses from 17 to 22 and its seeded defects from 27 to 35. On
# pull-request runs 44399170268 and 44819129634 (1160 s and 1490 s) the
# whole-space run took 477 s and 607 s, the witness runs 532 s and 670 s
# and the seeded defects 139 s and 184 s: about 500-630 s for this shard
# (191 s locally with 4 TLC workers);
# audits-z = its witness runs (--part witnesses), alone: about 555-695 s
# from those runs' times (252 s locally). Eight of the
# twenty-two witnesses are 7 or 8 states deep and search most of the space
# (38-176 s each); the others take 2-7 s;
# audits-aa = the generation high-water audit and the GrantAuthorityMachine
# custody end audit, from audits-r, and the input controller hold audit,
# from audits-h: 387 s and 499 s of those shards on pull-request runs
# 44819129634 and 44838991962, so about 410-520 s, and about 605 s at the
# pace of those shards' slowest runs (298 s locally with 4 TLC
# workers), and the live close replay audit with --mutants (twenty small
# runs, 223 s locally with 4 TLC workers on a loaded host, not yet measured
# hosted). The four audits together: 449-517 s locally with 8 TLC workers
# on a loaded host. An estimate, not a measurement: about 495-955 s at
# 1.1-1.85x. The top of that range is above the 720 s a shard is sized
# to; they are short runs, none near the 900 s per-run cap: the shard
# stays one, and if its first hosted run passes 720 s the live close
# replay audit moves to a shard of its own; that run replaces the
# estimate;
# audits-ab = the created identity runner's downgrade cycle run, from
# audits-u, and the scoped tool grant gate audit, from audits-s: 429 s
# and 461 s of those shards on those runs, so about 450-480 s, and about
# 680 s at the pace of those shards' slowest runs (337 s locally);
# audits-ac = the AuthMachine stored-publication adoption audit with
# --mutants, alone (nine runs: 227 s locally with 4 TLC workers on a
# loaded host, 200 s of it the whole-space run; not yet measured on a
# hosted runner);
# audits-ad = the starter continuation chain audit with --mutants
# (forty-two runs of the MeerkatMachine model; its whole-space run, which
# compares states without the reservation serial and by the sum of the
# audit's two counts, finds 7462 states in 63 s, 18831 in 313 s
# with the two counts compared apart), alone: 453 s locally with 4 TLC
# workers, not yet measured on a hosted runner. The empty-resume residency
# audit's seven runs of the same model take 52-64 s hosted, about what they
# take here; this shard's witness runs search twelve steps deep and take
# longer, so from the local time about 450-560 s is expected;
# audits-ah = the operation starter job audit with --mutants
# (fifty-six runs of the same model; its whole-space run, under the same
# kind of view, finds 10123 states in 67 s, 27436 in 194 s without it, and
# two seeded defects search that space without it), alone: 453 s locally
# with 4 TLC workers, not yet measured on a hosted runner; about 450-700 s
# by the same reckoning. Both local times are of a loaded host. The
# two audits shared audits-ad (242 s locally, thirty-one runs) until the
# classifiers they read became guarded arms and they grew to forty-five
# runs, about 500-880 s hosted in one shard;
# audits-an = the operator notice audit with --mutants, alone: one
# whole-space run (202598 distinct states, 3.28 million generated), eight
# witness runs and eight seeded defects; 224 s locally with 4 TLC workers
# when it had seven seeded defects (the whole-space run about 75 s, the
# fifteen other runs about 150 s, most of it JVM start and model parse;
# the eighth defect adds one such run), not yet measured on a hosted
# runner. An estimate, not a measurement: about 370-530 s, the whole-space
# run at the 2.5-3.2x the durable decision audit's whole-space run took
# hosted (477 s and 607 s against 191 s locally) and the other runs at
# audits-r's 1.24-1.88x;
# audits-au, audits-ao and audits-ap = the work order lifecycle audit's
# plain run at 5 steps in three parts (--part 1/3, 2/3 and 3/3: the
# whole-space run with the first twenty-two witness runs, then twenty-two
# and twenty-two). On run 50807193620 the three jobs took 410, 285
# and 295 s. The third part now shares audits-ap with finite admission
# (--mutants), which took 244 s in audits-t, about 539 s together.
# The work order lifecycle audit's seeded defects (--mutants) are in no shard;
# audits-aq = the session guidance audit: the whole space, the reachability
# witnesses, and each seeded defect with its target invariant (--mutants).
# audits-as = empty-resume residency, completion carry, durable-tail
# classification and member dispatch admission, all with --mutants.
# On run 50781230460, job 156708662413 spent 145 s on completion carry.
# The other three took 142, 47 and 148 s respectively in job 156708661629.
# Together that projects to about 483 s of audits before runner setup.
# audits-at = member residency's seeded defects (--mutants --part mutants),
# alone: seventy-two TLC runs, 400 s locally with 4 TLC workers on a loaded
# host. It has not run on a hosted runner. An estimate, not a measurement:
# about 440-740 s at 1.1-1.85x (the instruction boundary audit with --mutants
# took 38 s on that host and 41-70 s hosted). The top of that range is above
# the 720 s a shard is sized to and under the pull request budget: the shard
# stays one, and if its first hosted run passes 720 s the seeded defects are
# cut over two shards; that run replaces the estimate;
# audits-av = the turn boundary audit and the no-action declaration audit
# with --mutants. The latter accounts for forty TLC runs, 315 s locally with 8 TLC workers on a loaded host.
# It has not run on a hosted runner. An estimate, not a measurement: about
# 350-580 s at 1.1-1.85x; the shard's first hosted run replaces the estimate;
# audits-ax = the recovery discarded cursor and owner reload audits, both
# with --mutants. The latter adds twelve TLC runs (87 s locally at bound
# 10 with one worker). The cursor audit took twenty TLC runs, 179 s locally at bound 7 with 8 TLC workers on a loaded
# host. It has not run on a hosted runner. An estimate from one local run,
# not a measurement: about 200-330 s at 1.1-1.85x; the shard's first hosted
# run replaces the estimate;
# audits-ay = the peer send record audit with --mutants, alone:
# twenty-nine TLC runs, 267 s locally at bound 9 with 8 TLC workers on a
# loaded host. It has not run on a hosted runner. An estimate from one
# local run, not a measurement: about 295-495 s at 1.1-1.85x; the shard's
# first hosted run replaces the estimate;
# audits-az = the peer message supersede audit with --mutants, alone:
# thirty-nine TLC runs, 358-423 s locally with 8 TLC workers on a loaded
# host. It has not run on a hosted runner. An estimate, not a measurement:
# about 395-785 s at that 1.1-1.85x. The top of that range is above the
# 720 s a shard is sized to; they are short runs, none near the 900 s
# per-run cap: the shard stays one, and if its first hosted run passes
# 720 s the seeded defects move to a shard of their own; that run replaces
# the estimate;
# audits-ba = the durable in-turn steer audit's safety run that admits the
# late input as a Prompt, with that kind's join run (--part safety-a), alone:
# 621198 distinct states (8.2 million generated), 99-130 s locally with 8 TLC
# workers on a loaded host. It has not run on a hosted runner. An estimate,
# not a measurement: about 190-345 s at 1.93-2.66x (audits-b took 878 s
# hosted and 456 s locally with the Prompt-only safety run in it);
# audits-bb = its run under a contributor bound of one for a Prompt, with
# the two contributor bound goal runs (--part capacity-a), alone: 556452
# distinct states (7.0 million generated), 91-116 s locally; about
# 175-310 s at that factor, an estimate, not yet measured on a hosted
# runner;
# audits-bc = its safety run over the four other content kinds, with their
# join runs (--part safety-b), alone: 621198 distinct states (10.3 million
# generated), 160-225 s locally; about 310-600 s at that factor, an
# estimate, not yet measured on a hosted runner;
# audits-bd = its run under a contributor bound of one for the four other
# content kinds (--part capacity-b), alone: 556452 distinct states (8.8
# million generated), 105-143 s locally; about 205-380 s at that factor, an
# estimate, not yet measured on a hosted runner. Each of the two pairs was
# one run over the five kinds (the safety run 1114612 distinct states, the
# bound-of-one run 985120; with the other runs of their parts 280-338 s and
# 219-314 s locally, about 540-900 s and 420-835 s at that factor, past the
# 720 s a shard is sized to, each one TLC run under the 900 s per-run cap),
# cut by group of kinds: the two runs of a pair share the 127784 states
# reached without the late admission, and 2 x 621198 - 127784 = 1114612,
# 2 x 556452 - 127784 = 985120;
# audits-ae, audits-af and audits-ag = the attention turn start audit's
# three whole-space runs (--part space-a, space-b, space-c), one each and
# alone: each explores 1274304 distinct states
# (9.6 million generated); 183-232 s locally with 4 TLC workers, on
# a host on which the durable decision audit's whole-space run took
# 241 s at the time (one reading; 191 s in the entry of audits-j), not yet
# measured on a hosted runner. An estimate, not a measurement: about
# 360-585 s each, at the 1.98-2.52x that run took hosted (477 s and
# 607 s) against its time on that host. The third run also checks the
# three invariants on the store's part of the continuity answer, and the
# continuity answer under ten readings: in one reading of the three runs
# with those (192, 185 and 262 s, no reference run beside it) it took
# about 1.4 times the others, so about 520-660 s for audits-ag at that
# factor;
# audits-ai = its quiet-world run and the first group of its witnesses
# (--part quiet, --part witnesses-a; 57 runs): 173 s locally, about
# 325-405 s estimated; audits-aj = the second group (--part
# witnesses-b; 56 runs) and switch-turn withdrawal (--mutants). On run
# 50807193620 the witnesses' job took 232 s and switch-turn withdrawal
# took 246 s in audits-t, about 478 s together.
# audits-ak, audits-al and audits-am = its three groups of seeded defects
# (--part mutants-a, mutants-b, mutants-c; 85, 85 and 84 runs):
# 255, 211 and 221 s locally, about 475-600, 410-515 and 445-560 s
# estimated. The estimates take a run of 5 s or more locally at that
# factor and every other run at 4-5 s;
# audits-k, audits-m, audits-n and audits-o = the identity entry audit's
# declared apply parts with --mutants, each then alone: apply 384-460 (the shard
# 396-484 s), legacy 596-726 (605-751 s), roles 563-740 (604-745 s, and
# 776 s on a pull request's runner) and hosted 353-623 (366-640 s). The
# legacy part then took 1171 s (the shard 1182 s) on a pull request's run
# 42057238243: its whole space 260, 13 witnesses 401 and 16 mutants 510.
# The 4 witnesses and 5 mutants of its unlisted end, 562 s of it, moved to
# audits-y, so about 620 s for audits-m (256 s locally with 4 TLC
# workers), from those runs' times there;
# audits-y = the legacy run's unlisted end (--part legacy-end), alone:
# about 575 s from those runs' times there (227 s locally; this run
# class's hosted factor was 1.7-2.7x on that runner);
# audits-l = the identity entry audit's entry part with --mutants (--part
# entry), alone: the audit 404-715, the shard 588-741 s while the part also
# held the single entry run (101 s of main's 0.9.10 release run
# 41976604006); now the lifecycle run with its witnesses and mutants and
# the two entry runs' 11 witnesses and 6 mutants: 685 s on a pull
# request's run 42096156511 and 418 s on run 42271560144 before the
# identity entry takeover, which grew the lifecycle run from 12024 to
# 17964 states (54 s to 109 s of TLC locally) and added 4 witnesses and 2
# mutants to it: about 911 s on the first of those runners and 556 s on
# the second, past the 720 s target below (to be rebalanced);
# audits-w = the identity entry audit's listed run (--part listed), alone:
# 726 s on run 42096156511 (2.61x its 278 s local TLC time, this run
# class's hosted factor there) and 525 s on run 42271560144 before the
# takeover: about 816 s and 590 s with it, past the 720 s target (to be
# rebalanced), and its one run about 10 percent under the 900 s per-run
# cap on the first runner;
# audits-x = its unlisted run (--part unlisted), alone: 652 s and 497 s on
# those runs before the takeover, about 702 s and 535 s with it. The
# single entry run they split took 544 s locally and reached the 900 s
# per-run cap on a pull request's run 42057238243 (1.29x on main);
# audits-q = the created identity audit's scan and placed runs 170-272 (the
# shard 183-277 s) and the run-start hold audit, from audits-c: about
# 471-568 s;
# audits-r = its admit, commit and update runs 135-231 (the shard
# 146-249 s) and the generation high-water audit, from audits-f: about
# 248-375 s (200 s locally with 4 TLC workers), its adoption run (0.9.11;
# 114 s locally with 4 TLC workers, about 130-190 s at the 1.13-1.66x its
# archive, unlist, placement and recovered runs took hosted over their
# 202 s there), the GrantAuthorityMachine custody end audit with
# --mutants (nineteen runs over the spend arms too, not yet measured
# hosted; 109 s locally with 4 TLC workers, about 250 s at 2.3x) and the
# doors run with --mutants (52 s locally with 4 TLC workers, up to about
# 200 s hosted): about 740-1015 s (475 s locally), past the 720 s target
# below. The retained-run settle audit and the scoped tool grant gate
# audit (0.9.11) moved to audits-b and audits-s. On pull-request runs
# 44819129634, 44838991962 and 43650149872 the shard took 842 s, 1010 s
# and 1271 s: its created identity runs 561 s, 670 s and 868 s, the custody
# end audit 148 s, 188 s and 240 s, the generation high-water audit 97 s,
# 115 s and 138 s. Those two audits moved to audits-aa: about 580-890 s;
# audits-s = the AuthMachine source-credential publication audit, 250-479
# hosted (168 s locally): 712-719 s with the created identity removal run
# (158-233), which moved to audits-u, so about 479-489 s, plus the requester
# batch audit with --mutants (0.9.11; 90 s locally with 4 workers at 14
# steps, about 210 s at 2.3x), moved from audits-r: about 570-700 s, and
# the scoped tool grant gate audit with --mutants (0.9.11), from audits-r:
# 136 s locally with 4 TLC workers, not yet measured on a hosted runner,
# about 170-255 s at audits-r's 1.24-1.88x, so about 740-955 s (394 s
# locally), past the 720 s target below. The 0.9.11 lease fixes grew the
# source-credential publication audit to 797 s locally (the shard 1111 s,
# and 3072 s on main push 42552143103) until the auth CI profile sampled
# the restores' unread fields: 87 s, the shard 396 s locally. On
# pull-request runs 44819129634 and 44838991962 the shard took 681 s and
# 826 s: the requester batch audit 308 s and 390 s, the tool grant gate
# audit 193 s and 223 s, the source-credential publication audit 145 s and
# 190 s. The tool grant gate audit moved to audits-ab: about 490-605 s,
# and about 750 s at the pace of the shard's slowest run since that
# sampling (1049 s);
# audits-t = its archive, unlist, placement, recovered and owned edges runs.
# On run 50807193620 job 156796340512 took 1131 s. Moving switch-turn
# withdrawal and finite admission to audits-aj and audits-ap respectively
# leaves about 641 s including setup.
# audits-u = its preparation and prepverdicts runs 161-237 and the tool
# grant expiry audit with --mutants 13-16 (the shard 228-264 s), and the
# removal run, from audits-s: about 454-497 s, and its downgrade cycle run
# (0.9.11; 97 s locally with 4 TLC workers, about 110-160 s at that
# factor): about 565-660 s. On pull-request runs 44819129634 and
# 44838991962 the shard took 752 s and 742 s: the downgrade cycle run
# 236 s and 238 s, the preparation runs 177 s and 179 s, the removal run
# 173 s and 177 s, the host store writer fence audit 81 s and 79 s, the
# tool grant expiry audit 47 s and 46 s. The downgrade cycle run moved to
# audits-ab: about 505-515 s, and about 790 s at the pace of the shard's
# slowest run (1152 s). The writer fence audit's recovery part (four parts,
# fourteen witnesses, twenty-two seeded defects) took that audit from 64 s
# to 137-185 s locally with 4 TLC workers, on a host that other builds
# loaded; it has not run on a hosted runner. An estimate, not a
# measurement: about 170-230 s at the 1.25x its earlier hosted runs took
# over that local time, so about 595-665 s for the shard before adding the
# decision and tool grant joint audit (twelve TLC runs, 8 s locally with
# four workers, about 30 s at the historical upper factor of 3.8) and the
# stopped writer dispatch check (23 TLC runs, 14 s locally with four workers);
# audits-v = its reseat and names runs: 500-665, the shard 525-690 s;
# audits-d also runs the durable multi-steer audit with --mutants (eleven
# runs of the MeerkatMachine model: 75 s locally with 4 TLC workers, beside
# the part's other audits' 288 s in the same local run; not yet measured on
# a hosted runner).
# audits-k also runs the continuity witness audit with --mutants at 20 steps
# (thirty-five TLC runs: one whole-space run, twenty-one witnesses, thirteen
# seeded defects), which joined it as the lightest shard by the figures
# above: 28 s locally with 4 TLC workers, its whole-space run 6 s of that
# (2924313 states generated, 1633714 distinct). It has not run on a hosted
# runner. An estimate, not a measurement: about 53-71 s at the 1.90-2.52x
# the durable decision audit's seeded defects, also thirty-five runs, took
# hosted over their local time (139 s and 184 s against 73 s), so about
# 450-555 s for the shard before the joint identity audit. Its six runs
# took 24 s locally with four workers, adding about 91 s at the historical
# upper factor of 3.8.
# The "about" figures are those runs' job times with the moved audit's own
# time added or taken away, not yet measured as one job. Hosted time ran
# about 1.2-3.8x the local times with 4 TLC workers recorded for these
# audits, so size a new audit by a hosted run. The job times out at 60
# minutes, since a shard has run past 30 hosted (audits-az was cancelled at
# 30 on main push 48390316746, with about 35 needed, once the peer message
# supersede audit generated four to eight times the states; before that
# audits-r took 1271 s on a pull
# request's run 43650149872; the durable decision audit 1598 s while it ran
# whole in audits-j); each shard is still sized
# to stay within about 720 s hosted. audits-n, one audit part, reaches
# 745-776 s and gets shorter only when its part splits. A new audit
# joins the lightest shard, or a new shard when it would take that shard
# past about 720 s hosted. Shards of the two audits the
# `all` lane runs concurrently with machine-verify below (the durable
# in-turn steer audit runs as its four parts, a shard each). The readers of
# this file take a `<name>_shard` assignment as the shard of the runner
# `<name>_audit`, so the steer runner stands here under the name of each of
# its four parts:
durable_steer_safety_a_audit="${workspace_root}/specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh"
durable_steer_safety_b_audit="${workspace_root}/specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh"
durable_steer_capacity_a_audit="${workspace_root}/specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh"
durable_steer_capacity_b_audit="${workspace_root}/specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh"
durable_steer_safety_a_shard="audits-ba"
durable_steer_capacity_a_shard="audits-bb"
durable_steer_safety_b_shard="audits-bc"
durable_steer_capacity_b_shard="audits-bd"
live_context_outbox_shard="audits-d"
# usage: durable_steer_part <part> <workers>; one part of the durable in-turn
# steer audit (safety-a: the safety run that admits the late input as a
# Prompt, and that kind's join run; safety-b: the safety run over the four
# other content kinds, and their join runs; capacity-a: the run under a
# contributor bound of one for a Prompt, and the two contributor bound goal
# runs; capacity-b: the run under a contributor bound of one for the four
# other content kinds).
durable_steer_part() {
  case "$1" in
    safety-a)
      TLC_WORKERS="$2" "${durable_steer_safety_a_audit}" "${DURABLE_STEER_AUDIT_MAX_STEPS:-16}" --part safety-a
      ;;
    safety-b)
      TLC_WORKERS="$2" "${durable_steer_safety_b_audit}" "${DURABLE_STEER_AUDIT_MAX_STEPS:-16}" --part safety-b
      ;;
    capacity-a)
      TLC_WORKERS="$2" "${durable_steer_capacity_a_audit}" "${DURABLE_STEER_AUDIT_MAX_STEPS:-16}" --part capacity-a
      ;;
    capacity-b)
      TLC_WORKERS="$2" "${durable_steer_capacity_b_audit}" "${DURABLE_STEER_AUDIT_MAX_STEPS:-16}" --part capacity-b
      ;;
    *)
      echo "error: unknown durable in-turn steer part '$1'" >&2
      return 2
      ;;
  esac
}

# A single part runs on its own (Bazel gives each part its own executor):
# machine-verify takes every worker, and an audit shard runs its scheduled
# audits in sequence. Only `all` shares one budget below.
if [[ "${lane_part}" != "all" ]]; then
  if [[ "${lane_part}" == "machine-verify" ]]; then
    TLC_WORKERS="${tlc_workers}" run_machine_verify
    exit $?
  fi
  # Each of the steer audit's blocks names its shard in words too
  # (`run_part <shard>`, as every other block of this script: the
  # machine-authority lane's row looks for that text for every shard) and
  # runs only where that is the shard its variable above assigns.
  if run_part audits-ba && [[ "${lane_part}" == "${durable_steer_safety_a_shard}" ]]; then
    echo "running bounded durable in-turn steer Prompt safety TLC audit"
    durable_steer_part safety-a "${tlc_workers}"
  fi
  if run_part audits-bc && [[ "${lane_part}" == "${durable_steer_safety_b_shard}" ]]; then
    echo "running bounded durable in-turn steer other-kinds safety TLC audit"
    durable_steer_part safety-b "${tlc_workers}"
  fi
  if run_part audits-bb && [[ "${lane_part}" == "${durable_steer_capacity_a_shard}" ]]; then
    echo "running bounded durable in-turn steer Prompt capacity TLC audit"
    durable_steer_part capacity-a "${tlc_workers}"
  fi
  if run_part audits-bd && [[ "${lane_part}" == "${durable_steer_capacity_b_shard}" ]]; then
    echo "running bounded durable in-turn steer other-kinds capacity TLC audit"
    durable_steer_part capacity-b "${tlc_workers}"
  fi
  if [[ "${lane_part}" == "${live_context_outbox_shard}" ]]; then
    echo "running bounded live-context outbox TLC audit"
    TLC_WORKERS="${tlc_workers}" "${live_context_outbox_audit}" "${LIVE_CONTEXT_OUTBOX_AUDIT_MAX_STEPS:-20}"
  fi
  echo "machine-verify lane part ${lane_part} passed"
  exit 0
fi

total_heap_mb="${TLC_HEAP_BUDGET_MB:-}"
if [[ -z "${total_heap_mb}" ]]; then
  if [[ -r /proc/meminfo ]]; then
    total_heap_mb="$(awk '/^MemTotal:/ {print int($2 / 1024 / 2)}' /proc/meminfo)"
  else
    total_heap_mb="$(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1024 / 1024 / 2 ))"
  fi
fi
# Each concurrent TLC JVM needs a heap floor (the audits extend the
# meerkat_machine model, which SANY needs 4 GiB to process at full speed;
# matches MIN_HEAP_MB_PER_PARALLEL_JOB in crates/xtask/src/machines.rs);
# without three floors of heap budget, run sequentially.
min_heap_mb_per_job=4096
if (( tlc_workers < 4 * audit_workers )) \
  || (( total_heap_mb > 0 && total_heap_mb < 3 * min_heap_mb_per_job )); then
  echo "running bounded durable in-turn steer Prompt safety TLC audit"
  durable_steer_part safety-a "${tlc_workers}"
  echo "running bounded durable in-turn steer other-kinds safety TLC audit"
  durable_steer_part safety-b "${tlc_workers}"
  echo "running bounded durable in-turn steer Prompt capacity TLC audit"
  durable_steer_part capacity-a "${tlc_workers}"
  echo "running bounded durable in-turn steer other-kinds capacity TLC audit"
  durable_steer_part capacity-b "${tlc_workers}"
  echo "running bounded live-context outbox TLC audit"
  TLC_WORKERS="${tlc_workers}" "${live_context_outbox_audit}" "${LIVE_CONTEXT_OUTBOX_AUDIT_MAX_STEPS:-20}"
  TLC_WORKERS="${tlc_workers}" run_machine_verify
  exit $?
fi

audit_java_tool_options="${JAVA_TOOL_OPTIONS}"
machine_verify_heap_mb=""
if [[ " ${audit_java_tool_options} " != *" -XX:ParallelGCThreads="* ]]; then
  audit_java_tool_options+=" -XX:ParallelGCThreads=${audit_workers} -XX:ConcGCThreads=1"
fi
if (( total_heap_mb > 0 )); then
  audit_heap_mb=$(( total_heap_mb * audit_workers / tlc_workers ))
  (( audit_heap_mb < min_heap_mb_per_job )) && audit_heap_mb=${min_heap_mb_per_job}
  if [[ " ${audit_java_tool_options} " != *" -Xmx"* ]]; then
    audit_java_tool_options+=" -Xmx${audit_heap_mb}m"
  fi
  machine_verify_heap_mb="$(( total_heap_mb - 2 * audit_heap_mb ))"
fi

lane_logs="$(mktemp -d "${TMPDIR:-/tmp}/machine-verify-lane.XXXXXX")"
trap 'rm -rf "${lane_logs}"' EXIT
echo "machine-verify lane: audits run concurrently (${audit_workers} workers each), machine-verify gets $(( tlc_workers - 2 * audit_workers )) workers"
# The steer audit's four parts run one after the other in one job; each
# starts only when the one before it passed, and its log exists only then.
(
  export JAVA_TOOL_OPTIONS="${audit_java_tool_options}"
  durable_steer_part safety-a "${audit_workers}" >"${lane_logs}/steer-safety-a.log" 2>&1 \
    && durable_steer_part safety-b "${audit_workers}" >"${lane_logs}/steer-safety-b.log" 2>&1 \
    && durable_steer_part capacity-a "${audit_workers}" >"${lane_logs}/steer-capacity-a.log" 2>&1 \
    && durable_steer_part capacity-b "${audit_workers}" >"${lane_logs}/steer-capacity-b.log" 2>&1
) &
steer_pid=$!
TLC_WORKERS="${audit_workers}" JAVA_TOOL_OPTIONS="${audit_java_tool_options}" \
  "${live_context_outbox_audit}" "${LIVE_CONTEXT_OUTBOX_AUDIT_MAX_STEPS:-20}" >"${lane_logs}/live.log" 2>&1 &
live_pid=$!
machine_verify_status=0
(
  export TLC_WORKERS="$(( tlc_workers - 2 * audit_workers ))"
  if [[ -n "${machine_verify_heap_mb}" ]]; then
    export TLC_HEAP_BUDGET_MB="${machine_verify_heap_mb}"
  fi
  run_machine_verify
) >"${lane_logs}/machine-verify.log" || machine_verify_status=$?
steer_status=0
wait "${steer_pid}" || steer_status=$?
live_status=0
wait "${live_pid}" || live_status=$?

echo "running bounded durable in-turn steer Prompt safety TLC audit"
cat "${lane_logs}/steer-safety-a.log"
if [[ -e "${lane_logs}/steer-safety-b.log" ]]; then
  echo "running bounded durable in-turn steer other-kinds safety TLC audit"
  cat "${lane_logs}/steer-safety-b.log"
fi
if [[ -e "${lane_logs}/steer-capacity-a.log" ]]; then
  echo "running bounded durable in-turn steer Prompt capacity TLC audit"
  cat "${lane_logs}/steer-capacity-a.log"
fi
if [[ -e "${lane_logs}/steer-capacity-b.log" ]]; then
  echo "running bounded durable in-turn steer other-kinds capacity TLC audit"
  cat "${lane_logs}/steer-capacity-b.log"
fi
echo "running bounded live-context outbox TLC audit"
cat "${lane_logs}/live.log"
cat "${lane_logs}/machine-verify.log"

lane_status=0
for part in "durable in-turn steer audit:${steer_status}" \
  "live-context outbox audit:${live_status}" \
  "machine-verify:${machine_verify_status}"; do
  if [[ "${part##*:}" != "0" ]]; then
    echo "error: ${part%:*} failed (exit ${part##*:})" >&2
    lane_status=1
  fi
done
exit "${lane_status}"
