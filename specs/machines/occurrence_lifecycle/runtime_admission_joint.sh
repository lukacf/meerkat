#!/usr/bin/env bash
# Generated runtime and occurrence authorities, with the schedule authority
# for on-demand materialization and deletion.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
runtime="$root/../meerkat_machine"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$runtime/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/runtime-admission.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cd "$work"
cp "$root/runtime_admission_joint.tla" .
# Only rename generated module headers. Bind each complete vocabulary
# under a distinct namespace. Check all generated invariant lists without
# their standalone depth constraints, since this product has its own bounds.
python3 - "$root" <<'PY'
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
header = '---- MODULE model ----'
wrapper = ['---- MODULE AdmissionAuthorities ----', 'EXTENDS model']
def authority(folder, module, alias):
    source = (folder / 'model.tla').read_text()
    if not source.startswith(header):
        sys.exit('unexpected generated model header for ' + module)
    Path(module + '.tla').write_text(source.replace(header, '---- MODULE ' + module + ' ----', 1))
    prefix = alias.lower() + '_'
    bindings = []
    for declaration in ('CONSTANTS', 'VARIABLES'):
        names, = re.findall('^' + declaration + r' (.+)$', source, re.M)
        keys = names.split(', ')
        wrapper.append(declaration + ' ' + ', '.join(prefix + k for k in keys))
        bindings.extend(k + ' <- ' + prefix + k for k in keys)
    wrapper.append(module + 'Vars == << ' + ', '.join(prefix + k for k in keys) + ' >>')
    wrapper.append(alias + ' == INSTANCE ' + module + ' WITH ' + ',\n    '.join(bindings))
    constants, invariants = (folder / 'ci.cfg').read_text().split('CONSTANTS\n')[1].split('INVARIANTS\n')
    wrapper.append(module + 'Invariants ==')
    wrapper.extend('    /\\ ' + alias + '!' + k for k in invariants.split('CONSTRAINTS\n')[0].split())
    if module == 'Occurrence':
        # The sole generated occurrence sample override names an unused superseder.
        constants = constants.replace(' <- InputSamples_SupersedeByLaterDue_later_occurrence_idCi', ' = {"occurrence-1"}')
    if '<-' in constants:
        sys.exit('unexpected sample override for ' + module)
    return re.sub(r'^  (\w+) =', '  ' + prefix + r'\1 =', constants, flags=re.M)

constants = authority(root, 'Occurrence', 'O') + authority(root.parent / 'schedule_lifecycle', 'Schedule', 'S')
runtime = (root.parent / 'meerkat_machine' / 'ci.cfg').read_text().split('CONSTRAINTS\n')[0]
# The standalone Runtime Next includes thousands of unrelated actions.
# Copy the transitive operator closure of the joint actions and all runtime
# CI invariants verbatim. Keep the entire state, frames and Init. Unresolved
# references or a new declaration shape must fail before exploration.
source = (root.parent / 'meerkat_machine' / 'model.tla').read_text()
# Session B has its own runtime and idempotency map. Only constants are
# shared with A. Instantiate the same generated actions and CI invariants.
runtime_vars, = re.findall(r'^VARIABLES (.+)$', source, re.M)
b_names = runtime_vars.split(', ')
wrapper.append('VARIABLES ' + ', '.join('b_' + k for k in b_names))
wrapper.append("ReplacementVars == << " + ", ".join("b_" + k for k in b_names) + " >>")
wrapper.append('B == INSTANCE model WITH ' + ',\n    '.join(k + ' <- b_' + k for k in b_names))
wrapper.append('ReplacementInvariants ==')
wrapper.extend('    /\\ B!' + k for k in runtime.split('INVARIANTS\n')[1].split())
Path('AdmissionAuthorities.tla').write_text('\n'.join(wrapper + ['====', '']))
parts = []
name = None
for line in source.splitlines(keepends=True):
    match = re.match(r'^(\w+)(?:\([^)]*\))? ==', line)
    if match:
        name = match[1]
    elif line.startswith('RECURSIVE '):
        name = line.split()[1].split('(')[0]
    elif line.startswith(('----', 'EXTENDS ', 'CONSTANTS ', 'VARIABLES ', '====')):
        name = None
    elif line.startswith('THEOREM Spec => '):
        name = 'Spec'
    elif line.strip() and not line.startswith((' ', '\\*')):
        sys.exit('unexpected generated declaration ' + line[:80])
    parts.append((name, line))
def tokens(text):
    return set(re.findall(r'\b\w+\b', text))
needed = tokens(Path('runtime_admission_joint.tla').read_text() + runtime.split('CONSTANTS\n')[1])
needed.add(None)
while True:
    count = len(needed)
    for name, line in parts:
        if name in needed:
            needed.update(tokens(line))
    if count == len(needed):
        break
Path('model.tla').write_text(''.join(line for name, line in parts if name in needed))
cfg = runtime.replace('SPECIFICATION Spec', 'SPECIFICATION JointSpec')
cfg = cfg.replace('INVARIANTS\n', constants + 'INVARIANTS\n')
for name, values in {
    'SessionIdValues': '{"session", "session-B"}', 'AgentRuntimeIdValues': '{"runtime", "runtime-B"}',
    'StringValues': '{"input-A", "input-B", "input-C", "schedule:schedule-0:occurrence:occurrence-0", "wrong"}',
    'InputIdValues': '{"input-A", "input-B", "input-C"}', 'RunIdValues': '{"run"}',
    's_OccurrenceIdValues': '{"occurrence-0"}', 's_SetOfOccurrenceIdValues': '{{}, {"occurrence-0"}}',
    's_TargetBindingIdValues': '{"target-0", "target-session", "target-session-B"}',
    'o_TargetBindingIdValues': '{"target-0", "target-session", "target-session-B"}',
    'o_ClaimTokenValues': '{"token-A", "token-B", "token-C"}',
    'o_SessionIdValues': '{"session", "session-B"}',
    'o_CorrelationIdValues': '{"occurrence-0"}',
    'o_RuntimeOutcomeKeyValues': '{"runtimeoutcomekey_1", "completed", "abandoned"}',
}.items():
    cfg, count = re.subn('^  ' + name + ' = .*$', '  ' + name + ' = ' + values, cfg, flags=re.M)
    if count != 1:
        sys.exit('unexpected constant ' + name)
Path('base.cfg').write_text(cfg + '''  OccurrenceInvariants
  ScheduleInvariants
  ReplacementInvariants
  PendingBinding
  ClaimedBinding
  AdmissionTarget
  PairedBinding
  BindClaim
  BoundWaiter
  AbsencePreservesSweep
  NoReceiptOnNoop
  PendingAdmission
  AwaitAfterSweep
  PinnedRefusal
  CompletionAvailable
  SingleTerminalReceipt
  BoundMissingCustody
  StartedMissingCustody
  AcceptedMissingCustody
  NoResidentRetarget
  NoForeignAbsence
  LegacyUnproven
  OneAdmission
  NoLateRetry
  ExactAcknowledgement
  CurrentTicket
  OriginalTicket
  CurrentLease
  TerminalReceipt
  NoPrematureTerminal
  ProvenAbsence
  UnavailableDefers
CHECK_DEADLOCK FALSE
''')
PY
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss128m ${JAVA_TOOL_OPTIONS:-}"
fi
# Each stripped-guard control starts from the same private generated copy.
# Fail closed on a changed action shape. The checked-in model stays intact.
cp Occurrence.tla Occurrence.original
run_case() {
  local defect="$1" expected="$2" rc=0
  local name="${expected:-safety}"
  cp base.cfg "$name.cfg"
  cp Occurrence.original Occurrence.tla
  if [[ "$defect" == stripPendingGuard || "$defect" == stripClaimedGuard ]]; then
    python3 - "$defect" <<'PY'
from pathlib import Path
import sys

phase = {'stripPendingGuard': 'Pending', 'stripClaimedGuard': 'Claimed'}[sys.argv[1]]
path = Path('Occurrence.tla')
lines = path.read_text().splitlines(keepends=True)
start, = [i for i, line in enumerate(lines) if line.startswith('SyncTargetSnapshot' + phase + '(')]
end = lines.index('\n', start)
guard, = [i for i in range(start, end)
          if lines[i].startswith(r'    /\ (IF (target_materialized_session_id = None)')
          and 'arg_target_materialized_session_id' in lines[i] and 'arg_target_binding_key' in lines[i]]
del lines[guard]
path.write_text(''.join(lines))
PY
  fi
  # Exhaust all paths for safety. The trace runs seek a counterexample
  # in just the relevant path, with the same transitions and invariants.
  local paths
  case "$name" in
    safety) paths='"direct", "resident", "legacy", "missing", "legacyStarted", "legacyAccepted", "pinned", "pinnedReplay", "materialize", "replyBind", "competing"' ;;
    NeverCompetingRecovery|PendingBinding|ClaimedBinding) paths='"competing"' ;;
    NeverReplyBind*) paths='"replyBind"' ;;
    NeverMaterialized*|PairedBinding|BindClaim|BoundWaiter) paths='"materialize"' ;;
    NeverSweepOnAbsence|AbsencePreservesSweep) paths='"direct"' ;;
    NeverSweepOnReplay|NoReceiptOnNoop) paths='"pinnedReplay"' ;;
    NeverSweep*|NeverFastRefusal|NeverLateRefusal|PendingAdmission|AwaitAfterSweep|PinnedRefusal|SingleTerminalReceipt) paths='"pinned"' ;;
    NeverResident*|NoResidentRetarget|NoForeignAbsence) paths='"resident"' ;;
    NeverLegacyHeld|LegacyUnproven) paths='"legacy"' ;;
    NeverMissingBound|BoundMissingCustody) paths='"missing"' ;;
    NeverLegacyStartedMissing|NeverLegacyLateMissing|StartedMissingCustody) paths='"legacyStarted"' ;;
    NeverLegacyAcceptedMissing|AcceptedMissingCustody) paths='"legacyAccepted"' ;;
    *) paths='"direct"' ;;
  esac
  echo "CONSTANT Cases = {$paths}" >>"$name.cfg"
  echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "INVARIANT $expected" >>"$name.cfg"
  fi
  tlc_run_capped runtime_admission_joint "$name" "$name.log" \
      -workers "${TLC_WORKERS:-2}" -noGenerateSpecTE -metadir "$work/$name-states" \
      -config "$name.cfg" runtime_admission_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete' "$name.log"
  elif [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "runtime_admission_joint $defect reached $expected"
  else
    grep -A12 -m1 '^Error:' "$name.log" >&2 || tail -30 "$name.log" >&2
    tail -30 "$name.log" >&2
    grep -E '^State | (stage|clock|o_phase|history) = ' "$name.log" | tail -35 >&2 || true
    echo "unexpected TLC result for $defect $name (exit $rc)" >&2
    exit 1
  fi
  rm -rf "$work/$name-states"
}
run_case none ""
run_case none NeverRecovered
run_case none NeverDeadlineReplay
run_case none NeverMisfired
run_case none NeverKnownReplay
run_case none NeverStaleRecovery
run_case none NeverRejected
run_case none NeverRenewedInFlight
run_case none NeverReclaimedInFlight
run_case none NeverResidentReplay
run_case none NeverResidentLate
run_case none NeverLegacyHeld
run_case none NeverMissingBound
run_case none NeverLegacyStartedMissing
run_case none NeverLegacyLateMissing
run_case none NeverLegacyAcceptedMissing
run_case none NeverSweepBeforeReceipt
run_case none NeverSweepOnReplay
run_case none NeverSweepBeforeAwait
run_case none NeverSweepWithWaiter
run_case none NeverSweepAtCommit
run_case none NeverFastRefusal
run_case none NeverLateRefusal
run_case none NeverSweepOnAbsence
run_case none NeverMaterializedSuccess
run_case none NeverMaterializedDeleted
run_case none NeverMaterializedReceiptRace
run_case none NeverMaterializedWithheld
run_case none NeverMaterializedReclaimed
run_case none NeverReplyBindDeleted
run_case none NeverReplyBindSuccess
run_case none NeverCompetingRecovery
run_case staleReply CurrentTicket
run_case staleClock NoLateRetry
run_case unavailableAsFailure UnavailableDefers
run_case unavailableAsAbsent ProvenAbsence
run_case secondKey OneAdmission
run_case wrongInput ExactAcknowledgement
run_case acceptIsCompletion NoPrematureTerminal
run_case retagCall OriginalTicket
run_case oldExpiry CurrentLease
run_case retargetFresh NoResidentRetarget
run_case retargetLate NoForeignAbsence
run_case rebindLegacy LegacyUnproven
run_case missingIsAbsent BoundMissingCustody
run_case startedNotResident StartedMissingCustody
run_case acceptedNotResident AcceptedMissingCustody
run_case dropAccepted PendingAdmission
run_case dropAwait AwaitAfterSweep
run_case stalePin PinnedRefusal
run_case lateReceipt SingleTerminalReceipt
run_case receiptOnNoop NoReceiptOnNoop
run_case absenceAsFailure AbsencePreservesSweep
run_case splitBind PairedBinding
run_case staleBind BindClaim
run_case requirePublication BoundWaiter
run_case stripPendingGuard PendingBinding
run_case stripClaimedGuard ClaimedBinding
