#!/usr/bin/env bash
# Check all fourteen scheduled Flow recovery inputs and require real
# successor coverage for each generated MobMachine recovery arm.
# usage: scheduled_flow_recovery_audit.sh [--mutants] [extra tlc args...]
set -euo pipefail

mutants=false
if [[ "${1:-}" == --mutants ]]; then
  mutants=true
  shift
fi
covered_actions=(
  ObserveExistingScheduledFlowRunning
  RedriveReplayableScheduledFlowRunning
  DeferUncertainScheduledFlowRunning
)

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/scheduled-flow-recovery-audit.XXXXXX")"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$spec_dir/../meerkat_machine/tlc_run_cap.sh"
trap 'tlc_run_cap_reap; rm -rf "$work_dir"' EXIT

# The generated MobMachine initial state requires a deep JVM stack.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC ${JAVA_TOOL_OPTIONS:-}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m ${JDK_JAVA_OPTIONS:-}"
fi

# Keep the generated invariants and state constraint. CI leaves RunIdValues
# empty, so bind one exact run. A changed anchor is an audit failure.
python3 - "$spec_dir" "$work_dir" "$mutants" <<'PY'
from pathlib import Path
import sys

source, work = map(Path, sys.argv[1:3])
cfg = (source / 'ci.cfg').read_text().splitlines()
for old, new in [
    ('SPECIFICATION Spec', 'SPECIFICATION AuditRecoverySpec'),
    ('  RunIdValues = {}', '  RunIdValues = {"scheduled-run"}'),
    ('INVARIANTS', 'INVARIANTS\n  AuditRecoveryTable\n  AuditObservedResult'),
]:
    if cfg.count(old) != 1:
        sys.exit(f'expected one line in ci.cfg: {old}')
    cfg[cfg.index(old)] = new
cfg = '\n'.join(cfg) + '\n'
(work / 'safety.cfg').write_text(cfg)

if sys.argv[3] == 'true':
    model = (source / 'model.tla').read_text()
    for slug, arm, old, new in [
        ('observe', 'ObserveExisting', 'status # None', 'TRUE'),
        ('redrive', 'RedriveReplayable', 'replay_safe = TRUE', 'TRUE'),
        ('defer', 'DeferUncertain', 'status = None', 'FALSE'),
    ]:
        name = f'mutant-{slug}'
        start = model.index(arm + 'ScheduledFlowRunning(run_id, status, replay_safe) ==')
        end = model.index('\n\n', start)
        body = model[start:end]
        if body.count(old) != 1:
            sys.exit(f'{name}: expected one guard {old}')
        target = work / name
        target.mkdir()
        (target / 'model.tla').write_text(model[:start] + body.replace(old, new) + model[end:])
        audit = 'scheduled_flow_recovery_audit.tla'
        (target / audit).write_bytes((source / audit).read_bytes())
        (work / f'{name}.cfg').write_text(cfg)
PY

run_audit() {
  local name="$1" dir="$2"
  shift 2
  tlc_status=0
  tlc_run_capped scheduled_flow_recovery_audit "$name" "$work_dir/$name.log" \
    -workers "${TLC_WORKERS:-auto}" -metadir "$work_dir/$name-states" -noGenerateSpecTE \
    -config "$work_dir/$name.cfg" "$@" "$dir/scheduled_flow_recovery_audit.tla" || tlc_status=$?
}

run_audit safety "$spec_dir" -coverage 1 "$@"
log="$work_dir/safety.log"
if [[ "$tlc_status" != 0 ]] || ! grep -q 'Model checking completed. No error has been found.' "$log"; then
  cat "$log" >&2
  exit 1
fi
grep 'states generated' "$log" || true

# Generated successor counts (the second number) include equal states.
# Read only the last coverage report, requiring the generated module.
for action in "${covered_actions[@]}"; do
  awk -v action="$action" '
    /^The coverage statistics at / { seen = 1; total = 0; next }
    seen && index($0, "<" action " line ") == 1 && / of module model( \([0-9 ]+\))?>: [0-9]+:[0-9]+$/ {
      split($NF, counts, ":"); total += counts[2]
    }
    END {
      if (total < 1) { print "no TLC successor for " action > "/dev/stderr"; exit 1 }
      print "covered " action ": " total " successor states"
    }' "$log"
done

if [[ "$mutants" == true ]]; then
  for name in mutant-observe mutant-redrive mutant-defer; do
    run_audit "$name" "$work_dir/$name" "$@"
    if [[ "$tlc_status" == 0 ]] || ! grep -q 'Error: Invariant AuditRecoveryTable is violated' "$work_dir/$name.log"; then
      cat "$work_dir/$name.log" >&2
      echo "error: $name escaped AuditRecoveryTable" >&2
      exit 1
    fi
    echo "rejected $name by AuditRecoveryTable"
  done
fi
