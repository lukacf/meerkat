#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/dormant-demand.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/dormant_demand.tla" "$root/model.tla" "$work/"
# Give the generated hosted set its own module name for INSTANCE.
sed '1s/MODULE model/MODULE hosted/' "$root/../mob_hosted_set_lifecycle/model.tla" >"$work/hosted.tla"
cd "$work"
sed -e 's/^SPECIFICATION Spec$/SPECIFICATION JointSpec/' \
    -e '/^CONSTRAINTS$/,$d' "$root/ci.cfg" >base.cfg
grep -Fxq 'SPECIFICATION JointSpec' base.cfg
sed -n 's/^  MobHostedSetRefusalValues/CONSTANT MobHostedSetRefusalValues/p' \
    "$root/../mob_hosted_set_lifecycle/ci.cfg" >hosted.cfg
cat >>base.cfg <<'CFG'
  HostedInvariants
  ListedBeforeWork
  CanProgress
  DemandRespected
  AnswersExist
  RefusalExact
  UnknownRetained
  PendingHolds
  SettlementEnabled
  ExitFirst
  ReadIsCurrent
CHECK_DEADLOCK FALSE
CFG

run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  cat base.cfg hosted.cfg >"$name.cfg"
  echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "INVARIANT $expected" >>"$name.cfg"
  fi
  tlc_run_capped dormant_demand "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" dormant_demand.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E '^[0-9,]+ states generated' "$name.log"
  elif [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fxq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "dormant_demand $name reached $expected"
  else
    tail -85 "$name.log" >&2
    echo "unexpected TLC result for $name (exit $rc)" >&2
    exit 1
  fi
}
run_case safety none ""
for witness in Unknown Retry Stopped Lookup Race Lost Recovered Served Retired Discarded OldActor OldAttempt Relisted; do
  run_case "$witness" none "Never$witness"
done
run_case substitute substitute DemandRespected
run_case assumeRunning assumeRunning ReadIsCurrent
run_case timeoutBusy timeoutBusy PendingHolds
run_case earlyRetire earlyRetire ExitFirst
run_case skipCensus skipCensus ListedBeforeWork
run_case stall stall CanProgress
run_case ignoreActor ignoreActor PendingHolds
run_case ignoreAttempt ignoreAttempt PendingHolds
run_case pathOnly pathOnly ReadIsCurrent
# Removing a generated answer must make the adapter contract fail.
sed '/^RequestLoadDormantStopped(trigger, arg_begin) ==$/a\
    /\\ FALSE
' "$root/model.tla" >model.tla
run_case disableStopped none AnswersExist
