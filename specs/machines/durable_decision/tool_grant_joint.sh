#!/usr/bin/env bash
# Run the generated decision and grant models together, including negative
# reachability checks and deliberate errors in the receipt adapter.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
grant="$root/../tool_grant_lifecycle"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/tool-grant-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root"/{model,tool_grant_joint}.tla "$work/"
cd "$work"
# Both generators use MODULE model. Rename only the grant module header.
sed '1s/^---- MODULE model ----$/---- MODULE GrantLifecycle ----/' \
    "$grant/model.tla" >GrantLifecycle.tla
{
  # Reuse the decision invariant list, omitting the standalone depth bound.
  sed -e 's/^SPECIFICATION Spec$/SPECIFICATION JointSpec/' \
      -e '/^CONSTRAINTS$/,$d' "$root/ci.cfg"
  cat <<'CFG'
  GrantInvariants
  ExecutionHasReceipt
  UnreadableKeepsPermit
  ReceiptNeverLost
  IssueInWindow
  WorkerOwnsPermit
  NoticeFollowsOutcome
CHECK_DEADLOCK FALSE
CONSTANTS
  ToolGrantRunIdValues = {"alpha"}
CFG
  grep -E '^  ToolGrant[A-Za-z]+Values = ' "$grant/ci.cfg"
} >base.cfg

run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  cp base.cfg "$name.cfg"
  echo "  Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "INVARIANT $expected" >>"$name.cfg"
  fi
  tlc_run_capped tool_grant_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" tool_grant_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep 'states generated' "$name.log"
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "tool_grant_joint $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -E '^State | (phase|grantPhase|worker|cut|pending|clock) = ' "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety none ""
for witness in Retry Late Revoked Conflict Other Withheld Expired Renotify; do
  run_case "$witness" none "Never$witness"
done
run_case idOnly idOnly ExecutionHasReceipt
run_case activeOnly activeOnly ReceiptNeverLost
run_case dropPending dropPending UnreadableKeepsPermit
