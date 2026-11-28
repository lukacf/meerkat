#!/usr/bin/env bash
# Bounded TLC audit of the decision whether an owed attention turn may start,
# over the generated WorkAttentionLifecycleMachine model: a start commits
# only while the record's claim stands, only once per offered count and only
# from Active; exactly one classification verdict holds for every
# observation; a completion counts only for the revision its turn was
# started at and never moves the count.
#
# usage: attention_turn_start_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's step
# bound, its invariant and its five action properties, and checks them over
# the whole bounded space: one item (its claim, its lease, its revision) and
# a clock that only moves forward, stated by the audit module, with every
# observation handed to the generated arms read from them. It then reruns
# the space once per reachability witness, with that witness's negation as
# the only audit invariant, and requires TLC to report exactly that
# violation, so no property holds vacuously:
#   - a start commits under a live claim in the target's key
#     (StartUnderALiveClaim);
#   - the bound claim's lease lapses with no write and the verdict is
#     ClaimLost (LapsedLeaseReadAsClaimLost);
#   - the bound claim is released, nobody holds the item, and the verdict is
#     ClaimLost (ReleasedClaimReadAsClaimLost);
#   - the item is held under another owner key and the verdict is ClaimLost
#     (ClaimUnderAnotherKeyReadAsClaimLost);
#   - after one start the item moved: an offer under the passed count starts
#     nothing, the offer under the current count would
#     (PassedCountStartsNothing);
#   - an item never claimed under the target's key: the start commits and the
#     record stays unbound (UnclaimedStartStandsUnbound);
#   - a second start commits under the next count, at a newer revision
#     (SecondStartUnderTheNextCount).
# With --mutants it seeds seven defects, each into a copy of the generated
# model, and requires TLC to refuse each with the one property it names (the
# run checks the generated invariants and that property only):
#   - start_without_claim_guard: the start arm without its claim guard
#     (AuditStartOnlyWhileTheClaimStands);
#   - liveness_ignores_lease: the helper calls a claim live whatever its
#     lease (AuditStartOnlyWhileTheClaimStands);
#   - start_without_offer_guard: the start arm without "offer_is_current"
#     (AuditOneStartPerOfferedCount);
#   - two_verdicts_at_once: the no-record classification arm without its
#     record guard (AuditVerdictExactlyOne);
#   - start_without_active_guard: the start arm without its active guard
#     (AuditNoStartWhenNotActive);
#   - completion_raises_count: the completion arm raises the count
#     (AuditCompletionNeverMovesTheCount);
#   - completion_without_revision_guard: the completion arm without its
#     revision guard (AuditCompletionOnlyOfTheStartedRevision).
# A witness or mutant run uses one worker, so the violation TLC reports is
# the shallowest one and its trace is whole. An anchor this script expects
# but cannot find fails the run. Each TLC run is held to the canonical lane's
# per-run cap (`TLC_RUN_CAP_SECS`, default 900 s, see
# ../meerkat_machine/tlc_run_cap.sh); a run that hits it fails closed as TLC
# INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: attention_turn_start_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 4 )); then
  echo "error: max-steps must be an integer >= 4 (the deepest witness takes 3 machine steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/attention-turn-start-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

# The audit composes these generated arms and names these generated
# variables; each arm must be defined exactly once.
MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os
text = open(os.environ["MODEL"]).read()
arms = [
    "ClassifyWeighingNoRecord", "ClassifyWeighingClaimLost", "ClassifyWeighingClaimChanged",
    "ClassifyWeighingNeverWeighed", "ClassifyWeighingStartedBehind",
    "ClassifyWeighingStartedCurrent", "ClassifyWeighingBehind", "ClassifyWeighingCurrent",
    "ClassifyWeighingNotActivePaused", "ClassifyWeighingNotActiveSuperseded",
    "ClassifyWeighingNotActiveStopped",
    "MarkUnweighedClaimed", "MarkUnweighedUnclaimed", "BindClaimActive", "TurnStartFirst",
    "TurnCompletedActive", "PauseActive", "ResumePaused", "SupersedeActive",
]
for arm in arms:
    count = text.count("\n" + arm + "(")
    assert count == 1, f"expected one {arm} definition in model.tla, found {count}"
declared = [line for line in text.split("\n") if line.startswith("VARIABLES ")]
assert len(declared) == 1, "VARIABLES line not found in model.tla"
variables = sorted(name.strip() for name in declared[0][len("VARIABLES "):].split(","))
expected = sorted(["phase", "model_step_count", "revision", "paused_until_utc_ms",
                   "superseded_by_binding_key", "terminal_at_utc_ms", "weighing_record",
                   "weighed_item_revision", "bound_claimed_at_utc_ms", "weighing_starts"])
assert variables == expected, f"the audit names the generated variables {expected}, model.tla declares {variables}"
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

audit_invariants=(
  AuditVerdictExactlyOne
)
audit_action_properties=(
  AuditStartOnlyWhileTheClaimStands
  AuditOneStartPerOfferedCount
  AuditNoStartWhenNotActive
  AuditCompletionNeverMovesTheCount
  AuditCompletionOnlyOfTheStartedRevision
)

# usage: write_cfg <file> <only>
# <only> is "" (every audit property), one audit property (that property
# alone), or "NotAuditWitness<name>" (that witness's negation alone). The
# generated invariants are checked in every run.
write_cfg() {
  local cfg="$1" only="$2"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  local properties="" listed="" name
  if [[ -z "${only}" ]]; then
    for name in "${audit_action_properties[@]}"; do
      properties+="${properties:+
}  ${name}"
    done
    for name in "${audit_invariants[@]}"; do
      listed+="${listed:+
}  ${name}"
    done
  elif [[ " ${audit_action_properties[*]} " == *" ${only} "* ]]; then
    properties="  ${only}"
  elif [[ " ${audit_invariants[*]} " == *" ${only} "* || "${only}" == NotAuditWitness* ]]; then
    listed="  ${only}"
  else
    echo "error: unknown audit property ${only}" >&2
    exit 1
  fi
  local invariants_line="INVARIANTS"
  if [[ -n "${listed}" ]]; then
    invariants_line+="
${listed}"
  fi
  if [[ -n "${properties}" ]]; then
    replace_exact_line "INVARIANTS" "PROPERTIES
${properties}
${invariants_line}" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "${invariants_line}" "${cfg}"
  fi
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# Respect an explicit caller stack and GC policy on both JVM layers.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
safety_workers="${TLC_WORKERS:-auto}"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "${spec_dir}/../meerkat_machine/tlc_run_cap.sh"

# The scratch spec directory: the generated model and this audit.
model_dir="${work_dir}/specs"
mkdir -p "${model_dir}"
cp "${spec_dir}/model.tla" "${spec_dir}/attention_turn_start_audit.tla" "${model_dir}/"

# usage: run_tlc <name> <cfg> <dir> <workers> [extra tlc args...]; leaves
# the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2" dir="$3" workers="$4"
  shift 4
  tlc_status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files next to the specs.
  tlc_run_capped attention_turn_start_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" "${dir}/attention_turn_start_audit.tla" || tlc_status=$?
}

extra_tlc_args=("$@")

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
run_tlc safety "${safety_cfg}" "${model_dir}" "${safety_workers}" \
  "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
cat "${work_dir}/safety.log"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: attention turn start audit failed (tlc exit ${tlc_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in StartUnderALiveClaim LapsedLeaseReadAsClaimLost ReleasedClaimReadAsClaimLost \
  ClaimUnderAnotherKeyReadAsClaimLost PassedCountStartsNothing UnclaimedStartStandsUnbound \
  SecondStartUnderTheNextCount; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "NotAuditWitness${witness}"
  # One worker: TLC explores breadth first in order and prints the whole
  # trace of the shallowest state that reaches the witness.
  run_tlc "witness-${witness}" "${cfg}" "${model_dir}" 1 \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # Shared by every mutant edit: each helper rewrites the copied generated
  # model in place and requires exactly one match.
  mutate_prelude='
import os, re
model_path = os.environ["MODEL"]
model = open(model_path).read()

def arm_block(arm):
    found = re.compile(r"^" + re.escape(arm) + r"\(.*?\n\n", re.S | re.M).search(model)
    assert found, f"{arm} not found"
    return found

def replace_arm_line(arm, needle, new, whole_line=False):
    """Replace the one line of the arm that contains (or equals) needle."""
    global model
    found = arm_block(arm)
    lines = found.group(0).split("\n")
    if whole_line:
        hits = [index for index, line in enumerate(lines) if line == needle]
    else:
        hits = [index for index, line in enumerate(lines) if needle in line]
    assert len(hits) == 1, f"expected one line with {needle!r} in {arm}, found {len(hits)}"
    lines[hits[0]] = new
    model = model[: found.start()] + "\n".join(lines) + model[found.end():]

def replace_definition(name, new):
    """Replace the one single-line definition that starts with name and an open parenthesis."""
    global model
    lines = model.split("\n")
    hits = [index for index, line in enumerate(lines)
            if line.startswith(name + "(") and " == " in line]
    assert len(hits) == 1, f"expected one definition of {name}, found {len(hits)}"
    head = lines[hits[0]].split(" == ", 1)[0]
    lines[hits[0]] = head + " == " + new
    model = "\n".join(lines)

def frame_variables(arm):
    """The variables the one named UNCHANGED frame of the arm leaves unchanged, and its line."""
    found = arm_block(arm)
    frames = [line for line in found.group(0).split("\n")
              if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", line)]
    assert len(frames) == 1, f"expected one named frame in {arm}, found {len(frames)}"
    name = frames[0].split()[-1]
    definitions = [line for line in model.split("\n") if line.startswith(name + " == UNCHANGED << ")]
    assert len(definitions) == 1, f"expected one definition of {name}, found {len(definitions)}"
    inner = definitions[0].split("<<", 1)[1].rsplit(">>", 1)[0]
    return frames[0], [variable.strip() for variable in inner.split(",")]
'

  # usage: mutate <name> <property> <expected violation>; reads a python
  # edit on stdin (run after the prelude above) that rewrites the copied
  # generated model in place, then checks the one property and requires TLC
  # to report the expected violation.
  mutate() {
    local name="$1" property="$2" expected="$3"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${model_dir}"/*.tla "${dir}/"
    {
      printf '%s\n' "${mutate_prelude}"
      cat
      printf '%s\n' 'open(model_path, "w").write(model)'
    } | MODEL="${dir}/model.tla" python3 -
    if cmp -s "${model_dir}/model.tla" "${dir}/model.tla"; then
      echo "error: mutant ${name} left the generated model unchanged" >&2
      exit 1
    fi
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${property}"
    # One worker: the violation reported is the shallowest one.
    run_tlc "mutant-${name}" "${cfg}" "${dir}" 1 \
      "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: ${expected} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${expected} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused: ${expected}"
  }

  mutate start_without_claim_guard AuditStartOnlyWhileTheClaimStands \
    "Action property AuditStartOnlyWhileTheClaimStands" <<'PY'
replace_arm_line("TurnStartFirst", "attention_claim_stands(", "    /\\ TRUE")
PY

  mutate liveness_ignores_lease AuditStartOnlyWhileTheClaimStands \
    "Action property AuditStartOnlyWhileTheClaimStands" <<'PY'
replace_definition("attention_claim_live", "(claimed_at_utc_ms > 0)")
PY

  mutate start_without_offer_guard AuditOneStartPerOfferedCount \
    "Action property AuditOneStartPerOfferedCount" <<'PY'
replace_arm_line("TurnStartFirst", "weighing_starts = offered_starts", "    /\\ TRUE")
PY

  mutate two_verdicts_at_once AuditVerdictExactlyOne \
    "Invariant AuditVerdictExactlyOne" <<'PY'
replace_arm_line("ClassifyWeighingNoRecord", 'weighing_record = "NoRecord"', "    /\\ TRUE")
PY

  mutate start_without_active_guard AuditNoStartWhenNotActive \
    "Action property AuditNoStartWhenNotActive" <<'PY'
replace_arm_line("TurnStartFirst", '    /\\ phase = "Active"', "    /\\ TRUE", whole_line=True)
PY

  mutate completion_raises_count AuditCompletionNeverMovesTheCount \
    "Action property AuditCompletionNeverMovesTheCount" <<'PY'
frame, variables = frame_variables("TurnCompletedActive")
assert "weighing_starts" in variables, f"the completion's frame does not hold the count: {variables}"
kept = ", ".join(variable for variable in variables if variable != "weighing_starts")
replace_arm_line(
    "TurnCompletedActive",
    frame,
    "    /\\ weighing_starts' = weighing_starts + 1\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  mutate completion_without_revision_guard AuditCompletionOnlyOfTheStartedRevision \
    "Action property AuditCompletionOnlyOfTheStartedRevision" <<'PY'
replace_arm_line("TurnCompletedActive", "weighed_item_revision = item_revision", "    /\\ TRUE")
PY
fi
echo "attention turn start audit passed at model_step_count <= ${max_steps}"
