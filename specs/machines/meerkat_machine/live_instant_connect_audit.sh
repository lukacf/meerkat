#!/usr/bin/env bash
# Run from any directory. Check signed and automatic setup on the generated
# machine, retaining all generated invariants. With --mutants, also verify
# that independently seeded faults violate the intended safety properties.
set -euo pipefail
if (( $# > 1 )) || [[ -n "${1:-}" && "$1" != --mutants ]]; then
  echo "usage: $0 [--mutants]" >&2
  exit 2
fi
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
    "INVARIANTS": "INVARIANTS\n  AuditExactHandoff\n  AuditModeSeparation\n  AuditRelease\n  AuditOrdinaryAuthority",
}.items():
    if lines.count(old) != 1:
        raise SystemExit(f"expected exactly one {old!r} in ci.cfg")
    lines[lines.index(old)] = new
lines.extend(["PROPERTIES", "  AuditNoReclaim", "  AuditSpent", "  AuditActivationRequiresAdmission", ""])
Path(sys.argv[2]).write_text("\n".join(lines))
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
    grep -m 8 -A 6 -E '^Error:|^Fatal errors|is violated|Parse Error' "$work/log" >&2 \
      || tail -30 "$work/log" >&2
    exit 1
  }
grep -F 'Model checking completed. No error has been found.' "$work/log"
grep -E 'states generated|depth of the complete state graph' "$work/log"
for goal in active_hook_first active_claim_first active_automatic active_empty seed_pending disabled verified mismatch replay_lost rejected dropped expired dropped_claim expired_claim; do
  if ! grep -Fq "slot |-> \\\"$goal\\\"" "$work/reachable.dot"; then
    echo "Unreached Instant Connect witness $goal" >&2
    exit 1
  fi
  echo "Reached $goal"
done

if [[ "${1:-}" == --mutants ]]; then
  # Each change is made to a private copy of only the handoff audit.
  # A parse error, JVM crash or timeout can never stand in for a witness.
  audit=live_instant_connect_audit.tla
  mkdir "$work/mutants"
  cp model.tla "$work/mutants/"
  mutate() {
    local name="$1" property="$2" log="$work/$1.log"
    python3 - "$audit" "$work/mutants/$audit" "$3" "$4" <<'PY'
from pathlib import Path
import sys

_, source, dest, old, new = sys.argv
text = Path(source).read_text()
if text.count(old) != 1:
    raise SystemExit(f"expected one mutation site for {old!r}")
Path(dest).write_text(text.replace(old, new))
PY
    local status=0
    (
      cd "$work/mutants"
      tlc_run_capped live_instant_connect_audit "$name" "$log" \
        -workers 1 -metadir "$work/$name" -noGenerateSpecTE -config "$work/audit.cfg" "$audit"
    ) || status=$?
    if [[ "$status" == 3 ]]; then exit 3; fi
    if [[ "$status" == 0 ]] || ! grep -Eq "(property|Invariant) $property is violated" "$log"; then
      echo "Expected $property to catch $name (TLC exit $status)" >&2
      grep -m 2 -A 3 '^Error:' "$log" >&2 || tail -15 "$log" >&2
      exit 1
    fi
    echo "Detected $name with $property"
  }
  mutate early_connect AuditModeSeparation 'model_step_count = 8 /\ ticket'\'' = [ticket EXCEPT !.automaticApplied' \
    'model_step_count >= 3 /\ ticket'\'' = [ticket EXCEPT !.automaticApplied'
  mutate downgrade AuditModeSeparation 'auditMode = "signed" /\ locator = ""' 'auditMode = "signed"'
  mutate early_history AuditModeSeparation 'THEN Some(AuditNeutral) ELSE None' \
    'THEN Some([AuditNeutral EXCEPT !.input = <<"history">>]) ELSE None'
  mutate browser_proof AuditRelease 'frame.via = "sideband"' 'TRUE'
  mutate mutable_update AuditRelease 'frame.event = "session.started"' 'TRUE'
  mutate wrong_marker AuditRelease 'frame.marker = AuditNeutral.marker' 'TRUE'
  mutate wrong_session AuditRelease 'frame.id = ticket.locator' 'TRUE'
  mutate wrong_model AuditRelease 'frame.model = AuditNeutral.model' 'TRUE'
  mutate unverified_close AuditRelease '!.closeSent = ticket.slot' \
    '!.closeSent = (auditMode = "automatic" /\ ticket.slot = "admitted") \/ ticket.slot'
  mutate early_seed AuditRelease '/\ ticket.receipt /\ ~ticket.privateSent' \
    '/\ (ticket.receipt \/ ticket.slot = "verified") /\ ~ticket.privateSent'
  mutate duplicate_start AuditModeSeparation '!.starts = IF auditMode = "signed" THEN @ + 1 ELSE @' '!.starts = @ + 1'
fi
