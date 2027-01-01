#!/usr/bin/env bash
# Run the complete finite search, verify reachability and kill each seeded defect.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
job="$root/../detached_job"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/job-recipient-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/job_recipient_joint.tla" "$root/model.tla" "$work/"
cd "$work"

# Keep all three machine instances intact. Rename only the module header of
# DetachedJob. Derive both variable substitutions and the local invariants
# from the generated participants, without their individual depth cutoffs.
python3 - "$job" "$root" <<'PY'
from pathlib import Path
import re
import sys

job, runtime = map(Path, sys.argv[1:])
source = (job / 'model.tla').read_text()
header = '---- MODULE model ----'
if not source.startswith(header):
    sys.exit("expected generated DetachedJob module")
Path('Job.tla').write_text(source.replace(header, '---- MODULE Job ----', 1))
cfg = (runtime / 'ci.cfg').read_text().split('CONSTRAINTS\n')[0]
cfg = cfg.replace('SPECIFICATION Spec', 'SPECIFICATION JointSpec')
constants, checks = (job / 'ci.cfg').read_text().split('CONSTANTS\n')[1].split('INVARIANTS\n')
checks = checks.split('CONSTRAINTS\n')[0].split()
shared = set(re.findall(r'^  (\w+) = ', cfg, re.M))
for line in constants.splitlines(keepends=True):
    if line.split()[0] in shared:
        if line not in cfg:
            sys.exit("incompatible shared constant: " + line)
        constants = constants.replace(line, '')
names, = re.findall(r'^VARIABLES (.+)$', source, re.M)
names = names.split(', ')
lines = ['---- MODULE DeliveryFixture ----', 'EXTENDS model',
         'CONSTANTS ' + ', '.join(re.findall(r'^  (\w+) = ', constants, re.M))]
for machine, prefix in [('Left', 'left'), ('Right', 'right')]:
    state = ', '.join(f'{prefix}_{name}' for name in names)
    lines.extend(['VARIABLES ' + state, f'{prefix}Vars == <<{state}>>',
                  f'{machine} == INSTANCE Job WITH ' +
                  ', '.join(f'{n} <- {prefix}_{n}' for n in names)])
lines.append('JobInvariants ==')
lines.extend('    /\\ ' + machine + '!' + n for machine in ['Left', 'Right'] for n in checks)
Path('DeliveryFixture.tla').write_text('\n'.join(lines + ['====', '']))
cfg = cfg.replace('INVARIANTS\n', constants + 'INVARIANTS\n')
Path('base.cfg').write_text(cfg + """  JobInvariants
  AcknowledgedOnlyAfterCommit
  ExactAudience
  EmptyCanAdvance
  OnlyGroupsAdvance
  OneSessionPerEffect
  KnownSessionOnly
  ExactBoundSession
  ValidatedPreparation
  CurrentAtEntry
  SettlementHasEvidence
  Reachability
CHECK_DEADLOCK FALSE
""")
PY

run_case() {
  local name="$1" expected="$2" rc=0 witness
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >> "$name.cfg"
  tlc_run_capped job_recipient_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" job_recipient_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep 'states generated' "$name.log"
    for witness in EmptyThenOrigin LegacyOrigin DistinctJobs LostInsert LostEffect \
                   LostThenRefused LostThenUnavailable HoldBeforeBind \
                   RepointBeforeBind RepointAfterLoss ReturnToOriginal PeerFirst OriginFirst Mixed LegacyHeld; do
      if ! grep -Fxq "\"Reached$witness\"" "$name.log"; then
        echo "error: job_recipient_joint did not reach $witness" >&2
        exit 1
      fi
      echo "job_recipient_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "job_recipient_joint $name reached $expected"
    return
  fi
  grep -A13 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -E '^State | (outbox|inbox|replies|effects|lostSink|moves|route) = ' "$name.log" | tail -25 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety ""
run_case inventOrigin ExactAudience
run_case dropLegacy ExactAudience
run_case skipEmpty EmptyCanAdvance
run_case crossAck AcknowledgedOnlyAfterCommit
run_case producerAdvance OnlyGroupsAdvance
run_case retrySuccessor OneSessionPerEffect
run_case movePeer ExactBoundSession
run_case staleRoute CurrentAtEntry
run_case falseReceipt SettlementHasEvidence
run_case creditPrior SettlementHasEvidence
run_case skipPreCheck ValidatedPreparation
run_case allowLegacy KnownSessionOnly
