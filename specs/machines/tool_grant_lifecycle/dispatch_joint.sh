#!/usr/bin/env bash
# Supplemental generated MeerkatMachine + two ToolGrantLifecycle checks.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
machine="$root/../meerkat_machine"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$machine/tlc_run_cap.sh"
# The full generated MeerkatMachine has a deep initial predicate.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
    export JAVA_TOOL_OPTIONS="-Xss32m${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
work="$(mktemp -d "${TMPDIR:-/tmp}/grant-dispatch.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$machine/model.tla" "$root/dispatch_joint.tla" "$work/"
cd "$work"
sed '1s/^---- MODULE model ----$/---- MODULE GrantLifecycle ----/' "$root/model.tla" >GrantLifecycle.tla
{
  sed -e 's/^SPECIFICATION Spec$/SPECIFICATION JointSpec/' \
      -e '/^INVARIANTS$/,$d' "$machine/ci.cfg"
  grep -E '^  ToolGrant[A-Za-z]+Values = ' "$root/ci.cfg"
  cat <<'CFG'
  ToolGrantRunIdValues = {"alpha", "beta"}
INVARIANTS
  running_has_current_run
  current_run_only_while_running_or_retired
  current_run_has_pre_run_phase
  tool_grant_open_names_are_gated
  tool_grant_not_mounted_are_not_gated
  tool_grant_ungated_servers_are_not_gated
  AInvariants
  BInvariants
  NoSplitEntry
  CheckedEarlier
  BoundRequired
  CalledRequired
  CurrentAtEntry
  GateAtEntry
  BeforeDeadline
  ScopeAtEntry
  SuccessorIntact
CHECK_DEADLOCK FALSE
CFG
} >base.cfg
run_case() {
    local name="$1" defect="$2" expected="$3" rc=0
    cp base.cfg "$name.cfg"
    echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
    if [[ -z "$expected" ]]; then echo "INVARIANT ProgressWitnesses" >>"$name.cfg"; fi
    tlc_run_capped dispatch_joint "$name" "$name.log" -workers "${TLC_WORKERS:-1}" \
        -difftrace -noGenerateSpecTE -metadir "$work/states-$name" -config "$name.cfg" dispatch_joint.tla || rc=$?
    if [[ -z "$expected" && "$rc" == 0 ]] &&
        grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
        grep -E '^[0-9]+ states generated|depth of the complete state graph' "$name.log"
    elif [[ -n "$expected" && "$rc" == 12 ]] &&
         grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
         grep -Eq '^State 2:' "$name.log"; then
        echo "dispatch_joint $name reached $expected"
    else
        grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -35 "$name.log" >&2
        grep -E '^State | (phase|aPhase|bPhase|callRun|result|wall|evidence) = ' "$name.log" | tail -34 >&2 || true
        echo "error: unexpected TLC result for $name (exit $rc)" >&2
        exit 1
    fi
    rm -rf "$work/states-$name"
}
run_case safety none ""
for witness in Both LateRevoke Cancelled Family NonOverlap Revoked After Delayed Forward Revision Stale ReplacedGate Due; do
    if ! grep -Fxq "\"dispatch_joint witness $witness\"" safety.log; then
        echo "error: missing dispatch_joint witness $witness" >&2
        exit 1
    fi
    echo "dispatch_joint reached $witness"
done
run_case split split NoSplitEntry
run_case staleVersion staleVersion CheckedEarlier
run_case omitCalled omitCalled CalledRequired
run_case omitBound omitBound BoundRequired
run_case oldClock oldClock BeforeDeadline
run_case oldGate oldGate GateAtEntry
run_case oldRevision oldRevision GateAtEntry
run_case phaseOnly phaseOnly CurrentAtEntry
run_case oldRun oldRun CurrentAtEntry
run_case endSuccessor endSuccessor SuccessorIntact
