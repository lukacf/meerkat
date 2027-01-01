#!/usr/bin/env bash
# Exhaust the joint graph, require concrete progress, then break each adapter guard.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
fork="$root/../forked_participant_lifecycle"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/council-fork-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root"/{model,council_fork_joint}.tla "$work/"
cd "$work"
# Rename the second generated module header only. The generated TLA models
# retain the transition guards and state but omit effect names. Take the
# replay effect from the same generated contract as the transition.
sed '1s/^---- MODULE model ----$/---- MODULE ForkLifecycle ----/' \
  "$fork/model.tla" >ForkLifecycle.tla
replay="$(awk -F'`' '
  /^### / { active = ($2 == "RevokeRevocationPendingReplay") }
  active && /^- Emits:/ { print $2 }
' "$fork/contract.md")"
case "$replay" in
  RevocationPendingRecorded|RevocationConverged) ;;
  *) echo "error: missing or unexpected generated revoke replay effect" >&2; exit 1 ;;
esac
{
  # Include the local invariants, replacing the standalone depth limits with
  # the finite joint event bounds. Both machines use the same scalar domains.
  sed -e 's/^SPECIFICATION Spec$/SPECIFICATION JointSpec/' \
      -e '/^CONSTRAINTS$/,$d' "$root/ci.cfg"
  cat <<'CFG'
  ForkInvariants
  OtherForkInvariants
  LocalReplayEnabled
  StoredBeforeDestroy
  ForeignReservationIntact
  ExactHostReceipt
  ExactDestroy
  ExactRelease
  ClaimFenced
  SettlementHasEvidence
  StableOutcome
  ExactDelivery
  TruthfulPromise
  ExactAdmission
  JoinHasNoJob
  JoinCanAnswer
  CanPublish
  CancellationKeepsOwner
  Reachability
CHECK_DEADLOCK FALSE
CONSTANTS
CFG
  grep -E '^  ForkedParticipant[A-Za-z]+Values = ' "$fork/ci.cfg"
  echo "  PendingReplayEffect = \"$replay\""
} >base.cfg

run_case() {
  local name="$1" expected="$2" rc=0 witness
  cp base.cfg "$name.cfg"
  echo "  Defect = \"$name\"" >>"$name.cfg"
  tlc_run_capped council_fork_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" council_fork_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete state graph' "$name.log"
    for witness in FencedRetry BoundJob LostCreate ReplacedAfterCheck PendingReplay ReleaseAfterDebt SealedDebt OriginalDigest \
        LostHostReply LostHostWrite PersistedHost UnavailableHost SuccessorStillAttached MissingReference BothSlots RetiredLocalReplay \
        RegisteredReply CancelledDelivery CancelledClaim ReservedJoin AbsentInsert RecoveredInsert RecoveredClaim \
        LoserExecutes LoserDenied SealDuringClaim InlineReplay; do
      if ! grep -Fxq "\"Reached$witness\"" "$name.log"; then
        echo "error: council_fork_joint did not reach $witness" >&2
        exit 1
      fi
      echo "council_fork_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "council_fork_joint $name reached $expected"
    return
  fi
  grep -A15 -m1 '^Error:' "$name.log" >&2 || tail -32 "$name.log" >&2
  grep -E '^State | (phase|forkPhase|created|live|selected|frozen|forkReceipt|terminal|delivered) = ' "$name.log" | tail -25 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety ""
run_case roster ExactDestroy
run_case skipFence ExactDestroy
run_case pendingReplay ExactRelease
run_case wrongRelease ExactRelease
run_case rebindClaim ClaimFenced
run_case ignoreDebt SettlementHasEvidence
run_case earlyTerminal StableOutcome
run_case taskError StableOutcome
run_case otherJob ExactDelivery
run_case resnapshot ExactDelivery
run_case prematureDestroy StoredBeforeDestroy
run_case foreignReservation ForeignReservationIntact
run_case creditSuccessor SettlementHasEvidence
run_case omitSlot SettlementHasEvidence
run_case wrongScope ExactHostReceipt
run_case requireBinding LocalReplayEnabled
run_case earlyPromise TruthfulPromise
run_case afterClaim TruthfulPromise
run_case promiseAmbiguous TruthfulPromise
run_case omitRetryId ExactAdmission
run_case promiseJoin JoinHasNoJob
run_case promiseLoser JoinHasNoJob
run_case waitForSeal JoinCanAnswer
run_case waitRival JoinCanAnswer
run_case waitPublished CanPublish
run_case cancelDrops CancellationKeepsOwner
run_case abandonDelivery CancellationKeepsOwner
