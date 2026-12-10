#!/usr/bin/env bash
# Bounded TLC audit of the AuthMachine's stored-publication adoption.
#
# usage: stored_publication_adoption_audit.sh <max-steps> [--mutants|--mutants-only] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds a second
# publication time, the audit's invariants, its three action properties and
# its step bound, and checks them over the whole bounded space. It then
# reruns the same space once per reachability witness, with that witness's
# negation as an extra invariant, and requires TLC to report exactly that
# violation, so the invariants are not vacuous. With --mutants it then seeds
# six defects, one at a time, into a copy of the generated model and requires
# TLC to refuse each by the one property the run names, so each of the five
# properties is shown to fail on a defect of its own:
#   the Take arm of ResolveStoredPublicationAdoption without its strict
#     order, so that a record published at the lease's own time is taken
#     (the invariant AuditRecordTakenAtMostOnce);
#   the Keep arm of a refused lease without the record published at the
#     lease's own time, so that no verdict answers such a record (the
#     invariant AuditAdoptionVerdict);
#   a restore that keeps the lease's own publication time (the action
#     property AuditRestoreSetsOwnTime);
#   a consumer's refusal that advances the lease's generation (the action
#     property AuditRefusalKeepsPublication);
#   a restore that keeps the lease's generation when the record is another
#     publication, so that a late refusal of the earlier publication would
#     withdraw the publication just restored (the action property
#     AuditReplacingRestoreAdvancesGeneration);
#   a restore that advances the generation over a held credential only, not
#     over the one the lease withdrew (the same action property, by its
#     withdrawn case alone).
# --mutants-only runs the six seeded defects without the whole-space run and
# the witnesses. An anchor this script expects but cannot find fails the run.
set -euo pipefail

usage="usage: stored_publication_adoption_audit.sh <max-steps> [--mutants|--mutants-only] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_safety=true
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
elif [[ "${1:-}" == "--mutants-only" ]]; then
  run_safety=false
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 4 )); then
  echo "error: max-steps must be an integer >= 4 (the longest witness is 4 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/stored-publication-adoption-audit.XXXXXX")"
trap 'rm -rf "${work_dir}"' EXIT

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

# usage: write_cfg <file> <invariant lines> [action property lines]
# The action properties are checked on every step of a run, so only the
# runs that need them name them: the whole-space run (all three) and the
# seeded defect one of them must refuse.
write_cfg() {
  local cfg="$1" invariants="$2" properties="${3:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  # Two publication times: a record can be earlier than, equal to or later
  # than the lease's own publication.
  replace_exact_line '  NatValues = {1}' '  NatValues = {1, 2}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  if [[ -n "${properties}" ]]; then
    replace_exact_line "INVARIANTS" "PROPERTIES${properties}
INVARIANTS${invariants}" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "INVARIANTS${invariants}" "${cfg}"
  fi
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
cd "${spec_dir}"

# usage: run_tlc <name> <cfg> [extra tlc args...]; runs in the current
# directory and leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2"
  shift 2
  set +e
  # Witness runs end in a violation by design: -noGenerateSpecTE keeps TLC
  # from writing trace-exploration files into the spec directory.
  tlc -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" \
    stored_publication_adoption_audit.tla > "${work_dir}/${name}.log" 2>&1
  local status=$?
  set -e
  return "${status}"
}

if [[ "${run_safety}" == "true" ]]; then
  safety_cfg="${work_dir}/safety.cfg"
  write_cfg "${safety_cfg}" "
  AuditAdoptionVerdict
  AuditRecordTakenAtMostOnce" "
  AuditRestoreSetsOwnTime
  AuditRefusalKeepsPublication
  AuditReplacingRestoreAdvancesGeneration"
  safety_status=0
  run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
  cat "${work_dir}/safety.log"
  if [[ "${safety_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
    echo "error: stored-publication adoption audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
    exit 1
  fi

  for witness in LaterRecordTaken TakenRecordRefused; do
    cfg="${work_dir}/witness-${witness}.cfg"
    write_cfg "${cfg}" "
  NotAuditWitness${witness}"
    status=0
    run_tlc "witness-${witness}" "${cfg}" "$@" || status=$?
    log="${work_dir}/witness-${witness}.log"
    if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${log}"; then
      cat "${log}"
      echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
      exit 1
    fi
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "witness ${witness} reached in ${depth} states"
  done
fi

# usage: seed_defect <name> <generated action> <kind> [<from> <to> <count>]
# Copies the spec into a directory of its own and edits one generated action
# of the copy's model.tla. kind `replace` replaces <from> by <to> in the
# action's text, where <from> must occur exactly <count> times; kind
# `refusal-advances-generation` replaces the action's unchanged frame by one
# that advances the generation and leaves the rest unchanged.
seed_defect() {
  local name="$1" action="$2" kind="$3" from="${4:-}" to="${5:-}" count="${6:-0}"
  local dir="${work_dir}/mutant-${name}"
  mkdir -p "${dir}"
  cp "${spec_dir}"/*.tla "${dir}/"
  MODEL="${dir}/model.tla" ACTION="${action}" KIND="${kind}" FROM="${from}" TO="${to}" COUNT="${count}" python3 - <<'PY'
import os
import re

path = os.environ["MODEL"]
action = os.environ["ACTION"]
kind = os.environ["KIND"]
with open(path, encoding="utf-8") as handle:
    text = handle.read()
block = re.search(r"^" + re.escape(action) + r"\(.*?\n\n", text, re.S | re.M)
assert block, f"{action} not found"
body = block.group(0)
if kind == "replace":
    old, new, count = os.environ["FROM"], os.environ["TO"], int(os.environ["COUNT"])
    assert body.count(old) == count, f"expected {count} of {old!r} in {action}, found {body.count(old)}"
    mutated = body.replace(old, new)
elif kind == "refusal-advances-generation":
    frames = re.findall(r"^    /\\ (UnchangedFrame_[0-9a-f]+)$", body, re.M)
    assert len(frames) == 1, f"expected one unchanged frame in {action}, found {frames}"
    definition = re.search(
        r"^" + frames[0] + r" == UNCHANGED << (.*) >>$", text, re.M
    )
    assert definition, f"{frames[0]} is not defined as one UNCHANGED tuple"
    names = definition.group(1).split(", ")
    assert names.count("credential_generation") == 1, names
    names.remove("credential_generation")
    mutated = body.replace(
        "    /\\ " + frames[0],
        "    /\\ credential_generation' = credential_generation + 1\n"
        "    /\\ UNCHANGED << " + ", ".join(names) + " >>",
    )
else:
    raise SystemExit(f"unknown defect kind {kind}")
assert mutated != body, f"the defect changed nothing in {action}"
text = text[: block.start()] + mutated + text[block.end():]
with open(path, "w", encoding="utf-8") as handle:
    handle.write(text)
PY
}

# usage: require_refusal <name> <Invariant|Action property> <property> [extra tlc args...]
# Runs the seeded copy with that one property named and requires TLC's own
# line for its violation.
require_refusal() {
  local name="$1" kind="$2" property="$3"
  shift 3
  local dir="${work_dir}/mutant-${name}" cfg="${work_dir}/mutant-${name}.cfg"
  if [[ "${kind}" == "Invariant" ]]; then
    write_cfg "${cfg}" "
  ${property}"
  else
    write_cfg "${cfg}" "" "
  ${property}"
  fi
  local status=0
  (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
  local log="${work_dir}/mutant-${name}.log"
  if ! grep -q "Error: ${kind} ${property} is violated" "${log}"; then
    cat "${log}"
    echo "error: mutant ${name} was not refused by ${property} (tlc exit ${status})" >&2
    exit 1
  fi
  echo "mutant ${name} refused by ${property}"
}

if [[ "${run_mutants}" == "true" ]]; then
  # The Take arm's strict order relaxed: a record published at the lease's
  # own time is taken, so the record a lease was restored from would be taken
  # again after its credential is refused. AuditRecordTakenAtMostOnce alone
  # must refuse it (the run leaves out the verdict invariant, which the same
  # defect also breaks).
  seed_defect take-at-own-time ResolveStoredPublicationAdoptionTakeReauthRequired replace \
    " < stored_published_at_millis" " <= stored_published_at_millis" 1
  require_refusal take-at-own-time Invariant AuditRecordTakenAtMostOnce "$@"

  # The Keep arm of a refused lease no longer answers a record published at
  # the lease's own time: neither verdict is enabled for it, and a shell
  # that asks gets no answer. AuditAdoptionVerdict must refuse it (exactly
  # one verdict in every state, for every stored time).
  seed_defect keep-misses-own-time ResolveStoredPublicationAdoptionKeepRefusedReauthRequired replace \
    "(stored_published_at_millis <= (IF" "(stored_published_at_millis < (IF" 1
  require_refusal keep-misses-own-time Invariant AuditAdoptionVerdict "$@"

  # The restore keeps the lease's own publication time: the record a refused
  # lease took would stay later than the lease's time and be taken again
  # after its credential is refused. AuditRestoreSetsOwnTime must refuse it.
  seed_defect restore-keeps-own-time RestoreAuthoritySnapshotValid replace \
    "    /\\ credential_published_at_millis' = arg_credential_published_at_millis" \
    "    /\\ credential_published_at_millis' = credential_published_at_millis" 1
  require_refusal restore-keeps-own-time "Action property" AuditRestoreSetsOwnTime "$@"

  # A consumer's refusal of the publication a valid lease carries advances
  # the lease's generation: the refused publication would no longer be the
  # one the lease names. AuditRefusalKeepsPublication must refuse it.
  seed_defect refusal-advances-generation MarkPublicationRefusedFromValid refusal-advances-generation
  require_refusal refusal-advances-generation "Action property" AuditRefusalKeepsPublication "$@"

  # The restore keeps the lease's generation when the record is another
  # publication than the last the lease carried: the publication just
  # restored would carry the generation of the earlier one, and a refusal of
  # the earlier publication that arrives late would withdraw it untried. The
  # generated line reads the advanced generation twice: in the comparison
  # with the record's generation and as the value kept when the record's is
  # not higher. AuditReplacingRestoreAdvancesGeneration must refuse it.
  seed_defect restore-keeps-generation RestoreAuthoritySnapshotValid replace \
    "THEN (credential_generation + 1) ELSE credential_generation" \
    "THEN credential_generation ELSE credential_generation" 2
  require_refusal restore-keeps-generation "Action property" AuditReplacingRestoreAdvancesGeneration "$@"

  # The restore advances the generation only over a credential the lease
  # holds, not over the one it withdrew: a lease that withdrew its credential
  # and restores a later publication would keep its generation, and a late
  # refusal of the withdrawn publication would withdraw the restored one.
  # The withdrawn case is read three times: twice for the generation and
  # once for the marker generation the lease adopts. The same property must
  # refuse it, by its withdrawn case alone.
  seed_defect restore-keeps-generation-over-withdrawn RestoreAuthoritySnapshotValid replace \
    "ELSE ((credential_present = FALSE) /\\ (released_publication_at_millis # None) /\\ (released_publication_at_millis # arg_credential_published_at_millis))" \
    "ELSE FALSE" 3
  require_refusal restore-keeps-generation-over-withdrawn "Action property" AuditReplacingRestoreAdvancesGeneration "$@"
fi

echo "stored-publication adoption audit passed at bound ${max_steps}"
