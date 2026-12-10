#!/usr/bin/env bash
# Bounded TLC audit of durable in-turn Steer delivery.
#
# usage: durable_in_turn_steer_audit.sh <max-steps> [--part safety|safety-a|safety-b|capacity|capacity-a|capacity-b | --recovery-scene [--mutants]] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's finite
# model values, its three exactly-once invariants, its step bound and its
# deterministic-prefix constraint. Nothing is hand-copied, so a DSL change
# regenerates ci.cfg and the audit follows it; an anchor this script expects
# but cannot find fails the run instead of silently narrowing the check.
#
# The audit admits the late Steer input as every content input kind, and it
# makes each whole-space run twice, once per group of kinds: group a admits
# it as a Prompt, group b as each of the four other kinds (the safety runs
# safety-a and safety-b, and under a contributor bound of one the runs
# capacity-one-safety-a and capacity-one-safety-b). One run over the five
# kinds does not fit a lane shard beside its other runs, and the two of a
# pair together reach every state it reaches. That stands on four facts
# this script checks on the generated model and on the audit module before
# it runs TLC, and it fails if one stops holding:
# 1. The late admission writes a variable from the kind only in four
#    updates: the execution kind (the same for every content kind), the flag
#    input_is_prompt, and the two members of a peer message's Supersede plan,
#    which it writes only for an admission that offers an earlier input.
# 2. The late admission's two guards on the kind are the ones this script
#    names, which hold for every content kind alike.
# 3. The audit's late admission offers no earlier input and is not silent.
# 4. Nothing this audit can evaluate reads the flag's value, and the audit
#    module does not name the flag. TLC evaluates a definition of the
#    generated model only when the audit module or the derived config names
#    it, or a definition so reached names it: the audit's Next takes its own
#    list of actions, not the model's Next. Definitions outside that set do
#    read the flag (the stop verdict classifiers, which change no state but
#    the step count, and the urgent operator notice admissions, which this
#    audit does not take); the script lists them and fails by name if one
#    comes into the set.
# So a state this audit reaches differs by the late input's kind only in the
# flag, which no step of this audit reads, and an admission one kind may
# make every kind may make: a
# behaviour that admits the late input again under another kind reaches,
# apart from the flag, the states of a behaviour that admitted it under the
# last kind every time, and each run of a pair holds every such state for
# its value of the flag.
# That is a claim about states, and it covers what these runs check: state
# invariants. A step that admits the late input again under a kind of the
# other group leaves one run's states for the other's, and neither run
# takes it, so the pair would not cover an action property; the script
# fails if the audit's config names a property.
# DURABLE_STEER_AUDIT_ALL_KINDS=0 makes one safety run for a Prompt alone (by
# hand), and only when the kind is written into the flag and the execution
# kind alone: on today's model the plan's two updates read it too, so that
# mode stops before it runs TLC.
#
# After each safety run it runs TLC once per content kind of that run with
# the late input narrowed to that kind and AuditLateNeverJoins as an extra
# invariant, and requires TLC to report it violated: the admission lets
# every kind join within the bound, so the exactly-once invariants are not
# vacuous for any of them.
#
# Last, it substitutes a small run contributor bound for the generated 256:
# under a bound of one the late input never joins (the run's batch input
# fills it; one whole-space run per group of kinds) and TLC must reach it
# waiting for that refused join; under two it must join. Every such run
# keeps the audited run within the bound.
#
# With --part safety-a or --part safety-b the script makes that safety run
# and the join runs of its kinds and nothing else; with --part safety both.
# With --part capacity-a it makes the bound-of-one run of group a and the
# two goal runs (the refused join reached, the join under a bound of two);
# with --part capacity-b the bound-of-one run of group b; with --part
# capacity both. Without --part it makes all of them. The lane runs
# safety-a, safety-b, capacity-a and capacity-b in shards of their own.
#
# With --recovery-scene the script runs the recovery scene instead
# (AuditRecoverySpec in the audit module; the runs are in
# durable_in_turn_steer_recovery_scene.sh), so the lane can run the two as
# separate blocks: a start over the same store recovers the batch input bound
# to the run it resumes and the late input from one stored row. The row of a
# steer that never left the Steer lane must join the resumed run; a row with
# a stage attempt, a row that still names a run, a row in the Queue lane and
# a row that stores no class (one run over the four) and a governed row must
# hold no class after recovery and never join. With --mutants four defects
# are then seeded into a copy of the generated model and TLC must refuse
# each.
set -euo pipefail

usage="usage: durable_in_turn_steer_audit.sh <max-steps> [--part safety|safety-a|safety-b|capacity|capacity-a|capacity-b | --recovery-scene [--mutants]] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
recovery_scene=false
run_mutants=false
# The part of the audit to run: all of it, the two safety runs with the join
# run of each content kind (or one of the two, with its kinds' join runs), or
# the contributor bound runs (or one of their two parts). The parts share the
# checks made before TLC and nothing else, so the lane can run them apart.
part=all
if [[ "${1:-}" == "--recovery-scene" ]]; then
  recovery_scene=true
  shift
  if [[ "${1:-}" == "--mutants" ]]; then
    run_mutants=true
    shift
  fi
elif [[ "${1:-}" == "--part" ]]; then
  part="${2:-}"
  case "${part}" in
    safety | safety-a | safety-b | capacity | capacity-a | capacity-b) ;;
    *)
      echo "error: unknown part '${part}'" >&2
      echo "${usage}" >&2
      exit 2
      ;;
  esac
  shift 2
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 9 )); then
  echo "error: max-steps must be an integer >= 9 (the deterministic prefix is 8 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/durable-steer-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT
audit_cfg="${work_dir}/audit.cfg"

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

cp "${ci_cfg}" "${audit_cfg}"
replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${audit_cfg}"
replace_exact_line "  InputIdValues = {}" '  InputIdValues = {"input_batch", "input_late"}' "${audit_cfg}"
replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1"}' "${audit_cfg}"
replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${audit_cfg}"
replace_exact_line "  StringValues = {}" '  StringValues = {"input_batch", "input_late", "alpha"}' "${audit_cfg}"
content_kinds=(Prompt PeerMessage PeerRequest ExternalEvent FlowStep)
# The two groups of kinds a whole-space run is made for: together every
# content kind, each in one group.
group_a_kinds=(Prompt)
group_b_kinds=(PeerMessage PeerRequest ExternalEvent FlowStep)
if [[ "${DURABLE_STEER_AUDIT_ALL_KINDS:-1}" == "1" ]]; then
  safety_kinds="$(printf '"%s", ' "${content_kinds[@]}")"
  safety_kinds="${safety_kinds%, }"
else
  safety_kinds='"Prompt"'
fi
replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}
  AuditLateKinds = {${safety_kinds}}
  AuditRows <- AuditRowsThatNeverLeft
  AuditRowGoverned = FALSE" "${audit_cfg}"
replace_exact_line "INVARIANTS" "INVARIANTS
  AuditRetainedJoinNeverRequeued
  AuditPublishedJoinIsStaged
  AuditJoinedInputNotInAnyLane" "${audit_cfg}"
replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${audit_cfg}"
printf 'CHECK_DEADLOCK FALSE\n' >> "${audit_cfg}"

# The generated model's initial predicate needs a deep JVM stack on both the
# launcher (JDK_JAVA_OPTIONS) and the VM (JAVA_TOOL_OPTIONS); respect an
# explicit caller policy.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi

# The premises that let a safety run over some content kinds stand for the
# others (see the head of this script).
# 1. The late admission's updates read the kind only to set input_is_prompt
#    and the execution kind (which is "ContentTurn" for every content kind)
#    and, for an admission that offers an earlier input, the two members of
#    a peer message's Supersede plan.
# 2. Its guards on the kind hold for every content kind alike.
# 3. The audit's late admission offers no earlier input and is not silent.
# 4. Nothing this audit can evaluate reads input_is_prompt's values. TLC
#    evaluates a definition of the generated model only when the audit module
#    or the derived config names it, or a definition so reached names it: the
#    audit's Next takes its own list of actions, not the model's Next. In
#    those definitions the flag appears only in its own updates, Init, the
#    variable lists and the DOMAIN sizes of the state constraints; the audit
#    module names it in comments only. A definition outside that set cannot
#    change a state this audit reaches (the ClassifyStopInputDisposition
#    arms, verdict classifiers that change no state but the step count, and
#    the AdmitUrgentOperatorNotice arms read the flag and are outside it), so
#    one that reads the flag is left out of the scan; one inside the set that
#    reads it fails the run by name.
model="${spec_dir}/model.tla"
audit_module="${spec_dir}/durable_in_turn_steer_audit.tla"
# usage: admission_kind_lines; the lines of the late admission's body that
# name the kind, as the generated model prints them.
admission_kind_lines() {
  awk '/^ResolveAdmissionPlanRequestedSteerRunning\(/ { body = 1; next } body && /^$/ { exit } body' "${model}" \
    | grep -F 'input_kind' || true
}
# usage: admission_kind_updates; those of them that are updates.
admission_kind_updates() {
  admission_kind_lines | grep -E "^ +/\\\\ [a-z_]+' = " || true
}
# usage: admission_kind_guards; those of them that are guards.
admission_kind_guards() {
  admission_kind_lines | grep -v -E "^ +/\\\\ [a-z_]+' = " || true
}
flag_and_execution_kind_updates="$(printf '%s\n' \
  "    /\\ input_runtime_execution_kind' = MapSet(input_runtime_execution_kind, input_id, (IF (input_kind = \"Continuation\") THEN \"ResumePending\" ELSE \"ContentTurn\"))" \
  "    /\\ input_is_prompt' = MapSet(input_is_prompt, input_id, (input_kind = \"Prompt\"))")"
# Every content kind passes the first guard with a typed turn-append shape
# and the second with a silent intent match of FALSE.
content_kind_guards="$(printf '%s\n' \
  '    /\ (IF ((IF (input_kind = "Prompt") THEN TRUE ELSE (IF (input_kind = "PeerMessage") THEN TRUE ELSE (IF (input_kind = "PeerRequest") THEN TRUE ELSE (IF (input_kind = "ExternalEvent") THEN TRUE ELSE (input_kind = "FlowStep"))))) /\ (turn_append_shape # "Untyped")) THEN TRUE ELSE ((input_kind # "Prompt") /\ (input_kind # "PeerMessage") /\ (input_kind # "PeerRequest") /\ (input_kind # "ExternalEvent") /\ (input_kind # "FlowStep") /\ (turn_append_shape = "Untyped")))' \
  '    /\ ((requested_lane = Some("Steer")) /\ (input_kind # "PeerResponseProgress") /\ (input_kind # "PeerResponseTerminal") /\ (continuation_kind = "Ordinary") /\ (IF (silent_intent_match = FALSE) THEN TRUE ELSE (input_kind = "PeerRequest")))')"
# usage: require_flag_unread <what no longer stands>; fails unless nothing
# this audit can evaluate reads input_is_prompt.
require_flag_unread() {
  local consequence="$1"
  local scan_model="${work_dir}/model-as-this-audit-reads-it.tla"
  MODEL="${model}" OUT="${scan_model}" AUDIT="${audit_module}" CONFIG="${audit_cfg}" CONSEQUENCE="${consequence}" python3 - <<'PY'
import os, re
text = open(os.environ["MODEL"]).read()
audit = open(os.environ["AUDIT"]).read()
config = open(os.environ["CONFIG"]).read()
word = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# Every top-level definition starts a block, one-line definitions included.
blocks = re.split(r"(?m)^(?=[A-Za-z_][A-Za-z0-9_]*(?:\([^)\n]*\))? ==)", text)
bodies = {}
for block in blocks[1:]:
    name = word.match(block).group(0)
    if name in bodies:
        raise SystemExit(f"error: the generated model defines {name} twice; what this audit can evaluate cannot be read from it")
    for line in block.split("\n")[1:]:
        # Any other line at the margin would be a definition the split above does not see.
        if line[:1] not in ("", " ") and not re.match(r"THEOREM |RECURSIVE |VARIABLES |\\\*|====", line):
            raise SystemExit(f"error: the generated model has a top-level line this scan cannot place under a definition: {line[:80]}")
    bodies[name] = block

def named(text):
    # TLC evaluates no THEOREM, so a THEOREM names nothing for this audit.
    text = "\n".join(line for line in text.split("\n") if not line.startswith("THEOREM "))
    return [w for w in word.findall(text) if w in bodies]

def reads_flag(block):
    # The rules of the scan below, by definition.
    for line in block.split("\n"):
        if "input_is_prompt" not in line:
            continue
        if "input_is_prompt[" in line or re.search(r"Map(?!Set\(|Remove\()[A-Za-z]*\(input_is_prompt,", line):
            return True
        if re.match(r"UnchangedFrame_|VARIABLES |vars == |[A-Za-z]+StateConstraint == ", line):
            continue
        if re.match(r" +/\\ input_is_prompt' = ", line) or line == "    /\\ input_is_prompt = [x \\in {} |-> None]":
            continue
        return True
    return False

# What this audit can evaluate: every definition the audit module or the
# derived config names, and every definition one of those names.
named_by = {}
todo = [(w, "the audit module") for w in named(audit)] + [(w, "the audit config") for w in named(config)]
while todo:
    name, source = todo.pop()
    if name not in named_by:
        named_by[name] = source
        todo.extend((w, name) for w in named(bodies[name]) if w not in named_by)
kept, left_out = [blocks[0]], []
for name, block in bodies.items():
    if not reads_flag(block):
        kept.append(block)
    elif name not in named_by:
        left_out.append(name)
    else:
        path, source = [name], named_by[name]
        while source in named_by:
            path.append(source)
            source = named_by[source]
        raise SystemExit(
            f"error: this audit can evaluate {name}, which reads input_is_prompt ({', named by '.join(path)}, named by {source}); "
            + os.environ["CONSEQUENCE"]
        )
open(os.environ["OUT"], "w").write("".join(kept))
print(
    f"input_is_prompt premise: this audit can evaluate {len(named_by)} of the generated model's {len(bodies)} definitions "
    f"and none of them reads the flag; {len(left_out)} definitions that read it are outside them and left out of the scan:"
)
for name in left_out:
    print(f"  left out of the scan: {name}")
PY
  # The reader counts to the end of the module. One that left at its first
  # match would end the grep before it while a long module is still being
  # written, and under pipefail that reads here as no naming.
  if grep -v -E '^[[:space:]]*\\\*' "${audit_module}" | grep -c -F 'input_is_prompt' >/dev/null; then
    echo "error: the audit module now names input_is_prompt outside a comment; ${consequence}" >&2
    exit 1
  fi
  local flag_reads map_reads
  flag_reads="$(
    grep -n -F 'input_is_prompt' "${scan_model}" \
      | grep -v -E "^[0-9]+:(UnchangedFrame_|VARIABLES |vars == |[A-Za-z]+StateConstraint == )" \
      | grep -v -E "^[0-9]+: +/\\\\ input_is_prompt' = " \
      | grep -v -F -x "$(grep -n -F -x '    /\ input_is_prompt = [x \in {} |-> None]' "${scan_model}" || true)" \
      || true
  )"
  map_reads="$(grep -o -E 'Map[A-Za-z]*\(input_is_prompt,' "${scan_model}" | grep -v -E '^Map(Set|Remove)\(' || true)"
  if [[ -n "${flag_reads}" || -n "${map_reads}" ]] || grep -q -F 'input_is_prompt[' "${scan_model}"; then
    printf '%s\n' "${flag_reads}" "${map_reads}" >&2
    echo "error: the generated model reads input_is_prompt where this audit can evaluate it; ${consequence}" >&2
    exit 1
  fi
}
if [[ "${recovery_scene}" != "true" && "${DURABLE_STEER_AUDIT_ALL_KINDS:-1}" != "1" ]]; then
  # A Prompt alone: the kind may reach the state through the flag and the
  # execution kind only.
  if [[ "$(admission_kind_updates)" != "${flag_and_execution_kind_updates}" ]]; then
    admission_kind_updates >&2
    echo "error: ResolveAdmissionPlanRequestedSteerRunning now writes the input kind elsewhere; the Prompt safety run no longer stands for every content kind (run with DURABLE_STEER_AUDIT_ALL_KINDS=1 and widen the default)" >&2
    exit 1
  fi
  require_flag_unread "the Prompt safety run no longer stands for every content kind (run with DURABLE_STEER_AUDIT_ALL_KINDS=1 and widen the default)"
elif [[ "${recovery_scene}" != "true" ]]; then
  # The runs made per group of kinds (the safety runs and the whole-space
  # contributor bound runs): beside the flag and the execution kind, the kind
  # may reach the state through the Supersede plan of an admission that offers
  # an earlier input, and the audit's late admission must offer none.
  plan_update_prefix="' = IF ((existing_superseded_input_id # None) /\\ (input_kind = \"PeerMessage\") /\\ "
  kind_updates="$(admission_kind_updates)"
  other_kind_updates="$(printf '%s\n' "${kind_updates}" \
    | grep -v -F -x "${flag_and_execution_kind_updates}" \
    | grep -v -F "    /\\ admission_authorized_existing_actions${plan_update_prefix}" \
    | grep -v -F "    /\\ admission_authorized_existing_targets${plan_update_prefix}" \
    || true)"
  if [[ "$(printf '%s\n' "${kind_updates}" | grep -c '')" != "4" || -n "${other_kind_updates}" ]]; then
    printf '%s\n' "${kind_updates}" | cut -c1-200 >&2
    echo "error: ResolveAdmissionPlanRequestedSteerRunning now writes the input kind elsewhere than the prompt flag, the execution kind and the plan of an offered input; the runs made per group of kinds no longer reach together what one run over every content kind reaches (make each of them one run again)" >&2
    exit 1
  fi
  if [[ "$(admission_kind_guards)" != "${content_kind_guards}" ]]; then
    admission_kind_guards | cut -c1-200 >&2
    echo "error: ResolveAdmissionPlanRequestedSteerRunning's guards on the input kind changed; read whether every content kind still passes them alike before the runs made per group of kinds stand for one run over every content kind" >&2
    exit 1
  fi
  late_admissions="$(grep -c -F 'ResolveAdmissionPlanRequestedSteerRunning(AuditLate, ' "${audit_module}" || true)"
  late_admissions_without_offer="$(grep -c -F 'ResolveAdmissionPlanRequestedSteerRunning(AuditLate, None, None, kind, Some("Steer"), "Ordinary", shape, FALSE, None, TRUE, TRUE, FALSE)' "${audit_module}" || true)"
  if [[ "${late_admissions}" != "1" || "${late_admissions_without_offer}" != "1" ]]; then
    echo "error: the audit's late admission is no longer the one admission that offers no earlier input (${late_admissions} admissions of the late input, ${late_admissions_without_offer} in the expected form); the runs made per group of kinds no longer reach together what one run over every content kind reaches (make each of them one run again)" >&2
    exit 1
  fi
  require_flag_unread "the runs made per group of kinds no longer reach together what one run over every content kind reaches (make each of them one run again)"
  # The pair covers states: a step between the two groups' states is in
  # neither run, so the config may name invariants only.
  if grep -q -E '^(PROPERTY|PROPERTIES)( |$)' "${audit_cfg}"; then
    echo "error: the audit's config names a property; the runs made per group of kinds cover state invariants only (a step that admits the late input again under a kind of the other group is in neither run): make each of them one run again, or show that the property holds across such a step" >&2
    exit 1
  fi
fi

workers="${TLC_WORKERS:-auto}"
# Each TLC run is held to the canonical lane's per-run cap (fails closed as
# TLC INCOMPLETE, exit 3).
# shellcheck source=tlc_run_cap.sh
source "${spec_dir}/tlc_run_cap.sh"
cd "${spec_dir}"

# run_tlc <name> <cfg> -> leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2"
  local log="${work_dir}/${name}.log"
  tlc_status=0
  # Goal runs end in a violation by design: -noGenerateSpecTE keeps TLC from
  # writing trace-explorer specs next to the model.
  tlc_run_capped durable_in_turn_steer_audit "${name}" "${log}" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE -config "${cfg}" "${extra_tlc_args[@]}" \
    durable_in_turn_steer_audit.tla || tlc_status=$?
  grep -E 'states generated|distinct states|is violated|Error:' "${log}" | sed "s/^/[${name}] /" || true
}
extra_tlc_args=("$@")

if [[ "${recovery_scene}" == "true" ]]; then
  # shellcheck source=durable_in_turn_steer_recovery_scene.sh
  source "${spec_dir}/durable_in_turn_steer_recovery_scene.sh"
  exit 0
fi

# usage: kinds_cfg <file> <kind>...; the audit config with the late input
# narrowed to the given kinds.
kinds_cfg() {
  local cfg="$1"
  shift
  local kinds
  kinds="$(printf '"%s", ' "$@")"
  kinds="${kinds%, }"
  if ! FROM="  AuditLateKinds = {${safety_kinds}}" TO="  AuditLateKinds = {${kinds}}" \
    awk '$0 == ENVIRON["FROM"] { print ENVIRON["TO"]; found = 1; next } { print } END { exit found ? 0 : 1 }' \
    "${audit_cfg}" > "${cfg}"; then
    echo "error: the audit config lost its AuditLateKinds line" >&2
    exit 1
  fi
}
# usage: join_goal <kind>; the kind must reach a durable join within the
# bound: TLC has to report AuditLateNeverJoins violated with the late input
# narrowed to it.
join_goal() {
  local kind="$1"
  local name="join-${kind}"
  local goal_cfg="${work_dir}/${name}.cfg"
  kinds_cfg "${goal_cfg}" "${kind}"
  printf 'INVARIANT\n  AuditLateNeverJoins\n' >> "${goal_cfg}"
  run_tlc "${name}" "${goal_cfg}"
  if ! grep -q "AuditLateNeverJoins is violated" "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: durable in-turn steer audit: a late ${kind} steer never joins within bound ${max_steps}" >&2
    exit 1
  fi
}
# usage: safety_run <name> <kind>...; the safety run with the late input
# admitted as each of the given kinds.
safety_run() {
  local name="$1"
  shift
  local cfg="${work_dir}/${name}.cfg"
  kinds_cfg "${cfg}" "$@"
  run_tlc "${name}" "${cfg}"
  if [[ "${tlc_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: durable in-turn steer audit failed in its ${name} run (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
}

if [[ "${DURABLE_STEER_AUDIT_ALL_KINDS:-1}" != "1" ]]; then
  # By hand: one whole-space run for a Prompt alone where two are made.
  group_a_kinds=(Prompt)
  group_b_kinds=()
fi
# usage: wants <part>...; whether the part asked for is one of those named.
wants() {
  local name
  for name in "$@"; do
    if [[ "${part}" == "${name}" ]]; then
      return 0
    fi
  done
  return 1
}

if wants all safety safety-a; then
  safety_run safety-a "${group_a_kinds[@]}"
  if (( ${#group_b_kinds[@]} == 0 )); then
    # By hand, a Prompt alone: every kind's join all the same.
    for kind in "${content_kinds[@]}"; do
      join_goal "${kind}"
    done
  else
    for kind in "${group_a_kinds[@]}"; do
      join_goal "${kind}"
    done
  fi
fi
if wants all safety safety-b && (( ${#group_b_kinds[@]} > 0 )); then
  safety_run safety-b "${group_b_kinds[@]}"
  for kind in "${group_b_kinds[@]}"; do
    join_goal "${kind}"
  done
fi

# Run contributor bound. The generated guard caps a run's staged
# contributors at meerkat_machine_run_contributor_limit (256), which no bounded
# run reaches, so these runs substitute a small bound for it: under a bound of
# one the late input must never join and must reach the refused join, and
# under two it must join once, every run keeping the audited run within the
# bound in force.
# usage: capacity_cfg <name> <bound operator> [<kind>...] -> ${work_dir}/<name>.cfg;
# with kinds, the late input is narrowed to them.
capacity_cfg() {
  local name="$1" bound="$2"
  shift 2
  local cfg="${work_dir}/${name}.cfg"
  if (( $# > 0 )); then
    kinds_cfg "${cfg}" "$@"
  else
    cp "${audit_cfg}" "${cfg}"
  fi
  printf 'CONSTANT\n  meerkat_machine_run_contributor_limit <- %s\nINVARIANT\n  AuditRunContributorsWithinBound\n' \
    "${bound}" >> "${cfg}"
}
# usage: capacity_one_safety <name> <kind>...; the whole-space run under a
# contributor bound of one with the late input admitted as each of the given
# kinds: it never joins, and the run stays within the bound.
capacity_one_safety() {
  local name="$1"
  shift
  capacity_cfg "${name}" AuditOneContributor "$@"
  printf 'INVARIANT\n  AuditLateNeverJoins\n' >> "${work_dir}/${name}.cfg"
  run_tlc "${name}" "${work_dir}/${name}.cfg"
  if [[ "${tlc_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: durable in-turn steer audit: under a contributor bound of one the late input joined or the run passed the bound in its ${name} run (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
}

if wants all capacity capacity-a; then
  capacity_one_safety capacity-one-safety-a "${group_a_kinds[@]}"

  capacity_cfg capacity-one-refusal AuditOneContributor
  printf 'INVARIANT\n  AuditCapacityRefusalNeverReached\n' >> "${work_dir}/capacity-one-refusal.cfg"
  run_tlc capacity-one-refusal "${work_dir}/capacity-one-refusal.cfg"
  if ! grep -q "AuditCapacityRefusalNeverReached is violated" "${work_dir}/capacity-one-refusal.log"; then
    cat "${work_dir}/capacity-one-refusal.log" >&2
    echo "error: durable in-turn steer audit: under a contributor bound of one the late input never waits for a refused join within bound ${max_steps}" >&2
    exit 1
  fi

  capacity_cfg capacity-two-join AuditTwoContributors
  printf 'INVARIANT\n  AuditLateNeverJoins\n' >> "${work_dir}/capacity-two-join.cfg"
  run_tlc capacity-two-join "${work_dir}/capacity-two-join.cfg"
  if ! grep -q "AuditLateNeverJoins is violated" "${work_dir}/capacity-two-join.log"; then
    cat "${work_dir}/capacity-two-join.log" >&2
    echo "error: durable in-turn steer audit: under a contributor bound of two the late input never joins within bound ${max_steps}" >&2
    exit 1
  fi
fi
if wants all capacity capacity-b && (( ${#group_b_kinds[@]} > 0 )); then
  capacity_one_safety capacity-one-safety-b "${group_b_kinds[@]}"
fi

if (( ${#group_b_kinds[@]} == 0 )); then
  groups="one group of kinds by hand: ${group_a_kinds[*]}"
else
  groups="two groups of kinds: ${group_a_kinds[*]}; ${group_b_kinds[*]}"
fi
case "${part}" in
  all)
    echo "durable in-turn steer audit passed at model_step_count <= ${max_steps} (${groups}; ${#content_kinds[@]} content kinds join; a contributor bound of one refuses the join, two takes it)"
    ;;
  safety)
    echo "durable in-turn steer audit part safety passed at model_step_count <= ${max_steps} (${groups}; ${#content_kinds[@]} content kinds join)"
    ;;
  safety-a)
    echo "durable in-turn steer audit part safety-a passed at model_step_count <= ${max_steps} (safety kinds: ${group_a_kinds[*]}; each joins)"
    ;;
  safety-b)
    echo "durable in-turn steer audit part safety-b passed at model_step_count <= ${max_steps} (safety kinds: ${group_b_kinds[*]}; each joins)"
    ;;
  capacity)
    echo "durable in-turn steer audit part capacity passed at model_step_count <= ${max_steps} (${groups}; a contributor bound of one refuses the join, two takes it)"
    ;;
  capacity-a)
    echo "durable in-turn steer audit part capacity-a passed at model_step_count <= ${max_steps} (late kinds under a bound of one: ${group_a_kinds[*]}; a contributor bound of one refuses the join, two takes it)"
    ;;
  capacity-b)
    echo "durable in-turn steer audit part capacity-b passed at model_step_count <= ${max_steps} (late kinds under a bound of one: ${group_b_kinds[*]}; a contributor bound of one refuses the join)"
    ;;
esac
