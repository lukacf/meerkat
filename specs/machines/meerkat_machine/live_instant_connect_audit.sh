#!/usr/bin/env bash
# Run from any directory. Check both webhook orderings on the generated
# machine, retaining its full set of invariants and proving non-vacuity.
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source-path=SCRIPTDIR
source ./tlc_run_cap.sh
work=$(mktemp -d "${TMPDIR:-/tmp}/live-instant-connect.XXXXXX")
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT

python3 - ci.cfg "$work/audit.cfg" <<'PY'
from pathlib import Path
import sys

lines = Path(sys.argv[1]).read_text().splitlines()
for old, new in {
    "SPECIFICATION Spec": "SPECIFICATION AuditSpec",
    "  SessionIdValues = {}": '  SessionIdValues = {"sessionid_1"}',
    "  AgentRuntimeIdValues = {}": '  AgentRuntimeIdValues = {"runtime_1"}',
    "  SessionLlmIdentityValues <- SessionLlmIdentityValuesCi": "  SessionLlmIdentityValues <- AuditIdentityValues",
    "  StringValues = {}": '  StringValues = {"sessionid_1", "channel_a", "token", "profile", "pending", "owner", "ready", "activation"}',
    "  CiStateConstraint": "  AuditStateConstraint",
    "INVARIANTS": "INVARIANTS\n  AuditExactHandoff\n  AuditOrdinaryAuthority",
}.items():
    if lines.count(old) != 1:
        raise SystemExit(f"expected exactly one {old!r} in ci.cfg")
    lines[lines.index(old)] = new
Path(sys.argv[2]).write_text("\n".join(lines + ["PROPERTIES", "  AuditNoReclaim", "  AuditActivationRequiresAdmission", ""]))
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
tlc_run_capped live_instant_connect_audit safety "$work/log" \
  -workers "${TLC_WORKERS:-2}" -metadir "$work/states" -noGenerateSpecTE \
  -dump dot "$work/reachable" -config "$work/audit.cfg" live_instant_connect_audit.tla || {
    grep -m 8 -A 3 -E '^Error:|^Fatal errors|is violated|Parse Error' "$work/log" >&2 \
      || tail -30 "$work/log" >&2
    exit 1
  }
grep -F 'Model checking completed. No error has been found.' "$work/log"
grep -E 'states generated|depth of the complete state graph' "$work/log"
for goal in active_hook_first active_claim_first rejected dropped expired dropped_claim expired_claim; do
  if ! grep -Fq "slot |-> \\\"$goal\\\"" "$work/reachable.dot"; then
    echo "Unreached Instant Connect witness $goal" >&2
    exit 1
  fi
  echo "Reached $goal"
done
