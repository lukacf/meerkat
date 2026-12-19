#!/usr/bin/env bash
# One bounded run against the generated actions. All generated invariants
# remain enabled. Positive action coverage is required for each scenario.
set -euo pipefail

max_steps="${1:?usage: turn_boundary_audit.sh <max-steps> [extra tlc args...]}"
shift
if ! [[ "$max_steps" =~ ^[0-9]+$ ]] || (( max_steps < 8 )); then
  echo 'error: max-steps must be an integer >= 8' >&2
  exit 2
fi
cd "$(dirname "${BASH_SOURCE[0]}")"
source ./tlc_run_cap.sh
work="$(mktemp -d "${TMPDIR:-/tmp}/turn-boundary.XXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cfg="$work/boundary.cfg"
log="$work/boundary.log"

# Fail on a changed anchor instead of silently checking the stock profile.
awk -v steps="$max_steps" '
  /^SPECIFICATION Spec$/ { spec++; print "SPECIFICATION AuditSpec"; next }
  /^CONSTANTS$/ { bound++; print; print "  AuditMaxSteps = " steps; next }
  /^  RunIdValues = [{][}]$/ { ids++; print "  RunIdValues = {\"alpha\", \"beta\"}"; next }
  /^INVARIANTS$/ {
    invariants++; print; print "  BoundaryDecisionTotal\n  NeverOwnAnotherRun\n  SettledResult"; next
  }
  /^  CiStateConstraint$/ { constraint++; print "  AuditBound"; next }
  { print }
  END {
    if (spec!=1 || bound!=1 || ids!=1 || invariants!=1 || constraint!=1) exit 1
    print "CHECK_DEADLOCK FALSE"
  }
' ci.cfg >"$cfg" || { echo 'turn boundary audit: generated profile changed' >&2; exit 1; }

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi

status=0
tlc_run_capped turn_boundary_audit boundary "$log" \
  -workers "${TLC_WORKERS:-auto}" -metadir "$work/states" -noGenerateSpecTE \
  -coverage 30 -config "$cfg" "$@" turn_boundary_audit.tla || status=$?
if (( status != 0 )) || ! grep -qF 'Model checking completed. No error has been found.' "$log"; then
  cat "$log"
  echo "turn boundary audit failed (tlc exit $status)" >&2
  exit 1
fi

# In the two action counts, the second is generated states. A guard may
# be evaluated with no state produced. Never credit those evaluations.
for action in Plan StaleObservation CancelAfterPlan CancelledAnswer CancelledDeclaration \
    CancelledExtraction ContinueRound OtherAnswer OtherExtraction; do
  if ! grep -Eq "^<${action} line [^>]+ of module turn_boundary_audit>: [0-9]+:[1-9][0-9]*$" "$log"; then
    echo "turn boundary audit: $action never fired" >&2
    exit 1
  fi
done
grep -E 'states generated,|depth of the complete state graph' "$log" || true
echo "turn boundary audit passed at bound $max_steps"
