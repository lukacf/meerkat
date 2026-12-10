#!/usr/bin/env bash
# TLC audit of the product-guidance region of the generated
# SessionDocumentMachine, driven as the shell drives it and checked on the
# machine's own per-session, per-guidance state: a text is given at a run
# start only by a fresh run start whose text resolved and on whose road it is
# due, and at birth only by a build that creates the session; a given text at
# the observed digest is kept on every road; a new digest is due on the open
# road; a closed road never defers and gives a session that existed before
# nothing; a session created without the text in its first prompt is owed it
# at its first run on every road, and no session that existed before is; a
# run start records its rendering only on delivery; a fold touches only a text given
# at a run start; a fork keeps what its rows hold and is owed once what they
# dropped; a replacement of the prompt a session was born with returns a text
# given at birth to due, and no other replacement changes anything; and no
# step touches another guidance.
#
# usage: guidance_region_audit.sh [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant, invariant and the step constraint, unchanged) and adds
# the audit's invariants. It first checks that the generated model defines
# every arm with the parameters the audit passes, so a renamed arm or field
# fails the run instead of a vacuous pass. It then checks the invariants
# (safety), and reruns once per reachability witness, with that witness's
# negation as an extra invariant, requiring TLC to report exactly that
# violation. With --mutants it seeds defects into a copy of the
# generated model and requires TLC to refuse each with the invariant it
# targets, checked as the run's only invariant:
#   - give on a run start that is not fresh;
#   - give a text that did not resolve;
#   - give a text but lose its rendering witness; recover a witness as absent;
#   - give a text that is not due (any recorded status);
#   - let a build give at a run start (the owed arm writes the status);
#   - fold a text given at birth;
#   - keep a given text at another digest (the held arm ignores the digest);
#   - defer on a governed road;
#   - let a build without the tools take a given text back;
#   - recover a version of zero, refused by the generated
#     guidance_state_maps_lockstep;
#   - recover another number of records than the shell states;
#   - let a fork take back a text its rows hold;
#   - leave a fork that dropped the text's rows as given;
#   - let a replacement of the birth prompt take back a text given at a run
#     start;
#   - let a replacement of another prompt take back a text given at birth;
#   - leave a text given at birth as given after its prompt was replaced;
#   - give a session that existed before its text on a road that is not open
#     (the give ignores the road);
#   - leave such a text due when a governed road is asked to close it;
#   - let a governed road close the first run of a session created under the
#     guidance;
#   - close a session created on a governed road at its build;
#   - owe a session that existed before a first run.
# Every mutant keeps the four guidance maps of the session over one key set,
# so no mutant leaves a map lookup outside its domain for TLC to abort on.
# No run uses -continue: a witness run stops at the first state that reaches
# the witness, and a mutant run, whose only invariant is its target, exactly
# when some reachable state of the mutant breaks the target.
# Each TLC run is held to the canonical lane's per-run cap
# (`TLC_RUN_CAP_SECS`, default 900 s, see tlc_run_cap.sh); a run that hits
# it fails closed as TLC INCOMPLETE (exit 3).
# An anchor this script expects but cannot find fails the run.
set -euo pipefail

run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/guidance-region-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

# The premise: the generated model defines every arm with the parameters, in
# the order, the audit passes them, and the helpers and the native they call.
MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os, re
text = open(os.environ["MODEL"]).read()
observe = "session_id, guidance, version, digest, applicable, born_with, road, creates"
give = "session_id, guidance, run_start, rendering, road"
close = "session_id, guidance, run_start, road"
arms = {
    "RecoverSessionGuidance": "session_id, records, version, digest, rendering, status",
    "ObserveGuidanceAtBuildBorn": observe,
    "ObserveGuidanceAtBuildHeld": observe,
    "ObserveGuidanceAtBuildOwedAfterFold": observe,
    "ObserveGuidanceAtBuildOwed": observe,
    "ObserveGuidanceAtBuildGovernedHost": observe,
    "ObserveGuidanceAtBuildSkillsUnavailable": observe,
    "ObserveGuidanceAtBuildNotApplicable": observe,
    "ObserveGuidanceAtBuildNothingDue": observe,
    "ObserveGuidanceAtBuildOwedAtFirstRun": observe,
    "GiveGuidanceAtRunStart": give,
    "GiveGuidanceAtRunStartUnresolved": give,
    "GiveGuidanceAtRunStartNothingDue": give,
    "CloseGuidanceAtRunStartGovernedHost": close,
    "CloseGuidanceAtRunStartSkillsUnavailable": close,
    "CloseGuidanceAtRunStartNothingClosed": close,
    "FoldGuidance": "session_id, guidance",
    "FoldGuidanceNothingFolded": "session_id, guidance",
    "CarryGuidanceAtForkOwed": "session_id, guidance, carried",
    "CarryGuidanceAtForkKept": "session_id, guidance, carried",
    "ReplaceGuidancePromptOwed": "session_id, guidance, birth_prompt",
    "ReplaceGuidancePromptKept": "session_id, guidance, birth_prompt",
}
for arm, params in arms.items():
    heads = re.findall(r"(?m)^" + arm + r"\(([^)]*)\) ==$", text)
    assert heads == [params], f"expected {arm}({params}) in model.tla, found {heads}"
arm_names = re.findall(r"(?m)^((?:Recover|Observe|Give|Fold|Carry|Replace|Close)[A-Za-z]*Guidance[A-Za-z]*)\(", text)
assert sorted(set(arm_names)) == sorted(arms), (
    f"the model's guidance arms are {sorted(set(arm_names))}; the audit drives {sorted(arms)}"
)
for name in (
    "guidance_maps_consistent(",
    "guidance_status_given(",
    "guidance_status_closable(",
    "guidance_due_on_road(",
    "session_document_instruction_slot_after_set(",
    "guidance_state_maps_lockstep",
):
    assert name in text, f"model.tla declares no {name}"
print("premise holds: the generated model defines the twenty-two guidance arms the audit drives")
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

audit_invariants="  AuditGivenAtARunStartOnlyByAFreshResolvedRunStart
  AuditADueTextIsGivenAtAFreshResolvedRunStart
  AuditAClosedRoadGivesAnOldSessionNothing
  AuditGivenAtBirthOnlyByABornBuild
  AuditAGivenTextIsKept
  AuditANewTextIsDueOnTheOpenRoad
  AuditAClosedRoadNeverDefers
  AuditACreatedSessionIsOwedAtItsFirstRun
  AuditFirstRunIsOwedOnlyToACreatedSession
  AuditABuildWritesTheObservedText
  AuditARunStartKeepsVersionAndDigest
  AuditARunStartRecordsItsRendering
  AuditARecoveryKeepsItsRecords
  AuditAClosedRoadClosesWhatIsDueToAnOldSession
  AuditACloseKeepsEverythingElse
  AuditAFoldTouchesOnlyARunStartGiven
  AuditOneGuidanceAtATime
  AuditARecoveryHoldsTheStatedCount
  AuditAForkKeepsWhatItsRowsHold
  AuditAForkIsOwedOnceWhatItsRowsDropped
  AuditAReplacementKeepsWhatThePromptDidNotHold
  AuditAReplacedBirthTextIsOwedOnce"

witnesses="RecoveredLegacyGiven RecoveredTwoRenderings BornWithTheText GivenAtARunStart GivenAgainAfterAFold NewTextDueAgain KeptOnAClosedRoad FoldKeptAcrossABuild GovernedHostUnavailable SkillsUnavailable NotApplicable Unresolved ResumedRunGivenNothing Folded BirthGivenNotFolded ForkOwedOnce ForkKeptGiven ReplacedBirthTextOwedOnce RunStartGivenKeptAcrossAReplacement CreatedOwedAtFirstRunOnAGovernedRoad FirstRunKeptAcrossAGovernedBuild FirstRunGivenOnAGovernedRoad ClosedOnAGovernedRoad FirstRunKeptOnAGovernedRoad"

# usage: write_cfg <file> <extra invariant lines>
write_cfg() {
  local cfg="$1" extra="$2"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "INVARIANTS" "INVARIANTS
${audit_invariants}${extra}" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# usage: write_target_cfg <file> <invariant>; the generated constants and
# step constraint, unchanged, with <invariant> as the only invariant.
write_target_cfg() {
  local cfg="$1" target="$2"
  write_cfg "${cfg}" ""
  CFG="${cfg}" TARGET="${target}" python3 - <<'PY'
import os, re
path, target = os.environ["CFG"], os.environ["TARGET"]
lines = open(path).read().split("\n")
start = lines.index("INVARIANTS") + 1
end = start
while end < len(lines) and lines[end].startswith("  "):
    end += 1
assert end < len(lines) and re.fullmatch(r"[A-Z_]+", lines[end]), f"no section follows the invariants in {path}"
lines[start:end] = ["  " + target]
open(path, "w").write("\n".join(lines))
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
# Each TLC run is held to the canonical lane's per-run cap (fails closed as
# TLC INCOMPLETE, exit 3).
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
  tlc_run_capped guidance_region_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" "${extra_tlc_args[@]}" "${dir}/guidance_region_audit.tla" \
    || tlc_status=$?
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
run_tlc safety "${safety_cfg}" "${spec_dir}"
cat "${work_dir}/safety.log"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: guidance region audit failed (tlc exit ${tlc_status})" >&2
  exit 1
fi

# One run per witness: the safety run showed that every other invariant
# holds, so the run stops at the first state it finds that reaches the
# witness.
for witness in ${witnesses}; do
  witness_cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${witness_cfg}" "
  NotAuditWitness${witness}"
  run_tlc "witness-${witness}" "${witness_cfg}" "${spec_dir}"
  witness_log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${witness_log}"; then
    cat "${witness_log}"
    echo "error: witness ${witness} is not reached (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${witness_log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <target invariant> <arm> <anchor> <new line>
  #          [<anchor> <new line>...]
  # Copies the specs, replaces the one line of <arm> that contains each
  # <anchor> with its <new line>, runs the target as the only invariant, and
  # requires TLC to report it violated.
  mutate() {
    local name="$1" target="$2" arm="$3"
    shift 3
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/guidance_region_audit.tla" "${dir}/"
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
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_target_cfg "${cfg}" "${target}"
    run_tlc "mutant-${name}" "${cfg}" "${dir}"
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: Invariant ${target} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${target} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    local depth
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "mutant ${name} refused by ${target} in ${depth} states"
  }

  # The session's record of the guidance, read where the arm's own guard
  # has shown the session and the guidance to be there.
  held='(session_id \in DOMAIN session_guidance_status) /\ (guidance \in DOMAIN session_guidance_status[session_id])'
  status_of='session_guidance_status[session_id][guidance]'
  # usage: writes_status <status>: the arm's status update, writing <status>.
  writes_status() {
    printf '    /\\ session_guidance_status'"'"' = MapSet(session_guidance_status, session_id, session_document_instruction_slot_after_set(session_guidance_status[session_id], guidance, "%s"))' "$1"
  }

  mutate give_on_a_run_start_that_is_not_fresh AuditGivenAtARunStartOnlyByAFreshResolvedRunStart \
    GiveGuidanceAtRunStart '/\ (run_start = "FreshRun")' '    /\ TRUE'
  mutate give_a_text_that_did_not_resolve AuditGivenAtARunStartOnlyByAFreshResolvedRunStart \
    GiveGuidanceAtRunStart 'rendering # None' '    /\ TRUE'
  mutate give_without_its_rendering AuditARunStartRecordsItsRendering \
    GiveGuidanceAtRunStart "session_guidance_rendering' =" \
    "    /\\ session_guidance_rendering' = session_guidance_rendering"
  mutate discard_the_recovered_rendering AuditARecoveryKeepsItsRecords \
    RecoverSessionGuidance "session_guidance_rendering' =" \
    "    /\\ session_guidance_rendering' = MapSet(session_guidance_rendering, session_id, [n \\in DOMAIN rendering |-> None])"
  mutate demote_a_legacy_run_start_receipt AuditARecoveryKeepsItsRecords \
    RecoverSessionGuidance "session_guidance_status' =" \
    "    /\\ session_guidance_status' = MapSet(session_guidance_status, session_id, [n \\in DOMAIN status |-> IF status[n] = \"GivenAtRunStart\" /\\ rendering[n] = None THEN \"DeferredAwaitingRunStart\" ELSE status[n]])"
  mutate give_a_text_that_is_not_due AuditGivenAtARunStartOnlyByAFreshResolvedRunStart \
    GiveGuidanceAtRunStart 'guidance_due_on_road(' "    /\\ ${held}"
  mutate a_build_gives_at_a_run_start AuditGivenAtARunStartOnlyByAFreshResolvedRunStart \
    ObserveGuidanceAtBuildOwed '"DeferredAwaitingRunStart"))' "$(writes_status GivenAtRunStart)"
  mutate fold_a_text_given_at_birth AuditAFoldTouchesOnlyARunStartGiven \
    FoldGuidance '= "GivenAtRunStart")))' \
    "    /\\ ${held} /\\ (${status_of} \\in {\"GivenAtRunStart\", \"GivenAtBirth\"})"
  mutate keep_a_given_text_at_another_digest AuditANewTextIsDueOnTheOpenRoad \
    ObserveGuidanceAtBuildHeld 'guidance_status_given(' \
    "    /\\ ${held} /\\ applicable /\\ (born_with = FALSE) /\\ guidance_status_given(${status_of})"
  mutate defer_on_a_governed_road AuditAClosedRoadNeverDefers \
    ObserveGuidanceAtBuildGovernedHost '"UnavailableGovernedHost"))' \
    "$(writes_status DeferredAwaitingRunStart)"
  mutate a_build_without_the_tools_takes_a_given_text_back AuditAGivenTextIsKept \
    ObserveGuidanceAtBuildNotApplicable 'guidance_status_given(' \
    "    /\\ ${held} /\\ (applicable = FALSE) /\\ (${status_of} # \"NotApplicable\")"
  mutate recover_a_version_of_zero guidance_state_maps_lockstep \
    RecoverSessionGuidance 'guidance_maps_consistent(' \
    '    /\ (Cardinality(DOMAIN version) = records) /\ guidance_maps_consistent([n \in DOMAIN version |-> 1], digest, rendering, status)'
  mutate recover_another_number_of_records AuditARecoveryHoldsTheStatedCount \
    RecoverSessionGuidance 'guidance_maps_consistent(' \
    '    /\ guidance_maps_consistent(version, digest, rendering, status)'
  mutate ignore_the_count_only_for_a_witnessed_record AuditARecoveryHoldsTheStatedCount \
    RecoverSessionGuidance 'guidance_maps_consistent(' \
    '    /\ ((Cardinality(DOMAIN version) = records) \/ (\E n \in DOMAIN rendering : rendering[n] # None)) /\ guidance_maps_consistent(version, digest, rendering, status)'
  mutate a_fork_takes_back_a_text_its_rows_hold AuditAForkKeepsWhatItsRowsHold \
    CarryGuidanceAtForkOwed 'guidance_status_given(' \
    "    /\\ ${held} /\\ guidance_status_given(${status_of})"
  mutate a_fork_that_dropped_the_text_stays_given AuditAForkIsOwedOnceWhatItsRowsDropped \
    CarryGuidanceAtForkKept 'guidance_status_given(' \
    "    /\\ (session_id \\in DOMAIN session_guidance_status)"
  mutate a_replacement_takes_back_a_text_given_at_a_run_start \
    AuditAReplacementKeepsWhatThePromptDidNotHold \
    ReplaceGuidancePromptOwed '= "GivenAtBirth"' \
    "    /\\ ${held} /\\ birth_prompt /\\ guidance_status_given(${status_of})"
  mutate a_replacement_of_another_prompt_takes_a_birth_text_back \
    AuditAReplacementKeepsWhatThePromptDidNotHold \
    ReplaceGuidancePromptOwed '= "GivenAtBirth"' \
    "    /\\ ${held} /\\ (${status_of} = \"GivenAtBirth\")"
  mutate a_replaced_birth_prompt_leaves_the_text_given AuditAReplacedBirthTextIsOwedOnce \
    ReplaceGuidancePromptKept '# "GivenAtBirth"' \
    "    /\\ (session_id \\in DOMAIN session_guidance_status)"
  # Every deferred status, whatever the road.
  any_deferred="(${status_of} \\in {\"DeferredAwaitingRunStart\", \"DeferredFolded\", \"DeferredAwaitingFirstRun\"})"
  # The line of an arm that writes the status.
  status_update="session_guidance_status' ="
  mutate give_an_old_session_its_text_on_a_closed_road AuditAClosedRoadGivesAnOldSessionNothing \
    GiveGuidanceAtRunStart 'guidance_due_on_road(' "    /\\ ${held} /\\ ${any_deferred}"
  mutate a_governed_road_leaves_a_text_due AuditAClosedRoadClosesWhatIsDueToAnOldSession \
    CloseGuidanceAtRunStartNothingClosed 'guidance_status_closable(' \
    "    /\\ (session_id \\in DOMAIN session_guidance_status)"
  mutate a_governed_road_closes_a_first_run AuditACloseKeepsEverythingElse \
    CloseGuidanceAtRunStartGovernedHost 'guidance_status_closable(' \
    "    /\\ ${held} /\\ (run_start = \"FreshRun\") /\\ (road = \"GovernedHost\") /\\ ${any_deferred}"
  mutate a_created_session_is_closed_at_its_build AuditACreatedSessionIsOwedAtItsFirstRun \
    ObserveGuidanceAtBuildOwedAtFirstRun "${status_update}" \
    "$(writes_status UnavailableGovernedHost)"
  mutate an_old_session_is_owed_a_first_run AuditFirstRunIsOwedOnlyToACreatedSession \
    ObserveGuidanceAtBuildOwed '"DeferredAwaitingRunStart"))' \
    "$(writes_status DeferredAwaitingFirstRun)"
fi
echo "guidance region audit passed"
