#!/usr/bin/env bash
# Exhaust the finite adapter/host contract and require each witness and mutant
# to produce a trace violating just the intended invariant.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/stopped-writer.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/stopped_writer_dispatch.tla" "$work/"
cd "$work"
# Keep every generated invariant. The environment bounds all counters,
# including the generated step count, without the standalone CI cutoff.
sed -e 's/^SPECIFICATION Spec$/SPECIFICATION JointSpec/' \
    -e '/^CONSTRAINTS$/,$d' "$root/ci.cfg" >base.cfg
grep -Fxq 'SPECIFICATION JointSpec' base.cfg
cat >>base.cfg <<'CFG'
  DispatchAnswered
  StaleTokenDenied
  AuthorizedSend
  RefusalJustified
  PinnedDuringSettle
  OnlyLandedAccepted
  ScopeIsolation
CHECK_DEADLOCK FALSE
CFG

# Pin the joint check to the generated operators. Disabling any one of
# the three arms must leave a reachable dispatch unanswered. Weakening
# either live guard must grant a forbidden dispatch. Change only the
# private TLC input, always starting from the generated source.
prepare_model() {
  case "$1" in
    disableLive|disableStopped|disableStale|ignoreToken|ignoreClock) ;;
    *) cp "$root/model.tla" model.tla; return ;;
  esac
  python3 - "$root/model.tla" "$1" <<'PY'
from pathlib import Path
import sys

source, defect = sys.argv[1:]
text = Path(source).read_text()
arm = {"disableStopped": "DispatchBatchNotLiveStopped",
       "disableStale": "DispatchBatchStale"}.get(defect, "DispatchBatchLive")
header = "\n" + arm + "(pinned, in_window) ==\n"
if text.count(header) != 1:
    sys.exit(f"expected one generated {arm} action")
prefix, rest = text.split(header)
body, suffix = rest.split("\n\n", 1)
if defect.startswith("disable"):
    body = "    /\\ FALSE\n" + body
else:
    guard = r"    /\ ((token = pinned) /\ in_window)"
    if body.splitlines().count(guard) != 1:
        sys.exit("expected generated token and window guard")
    replacement = r"    /\ in_window" if defect == "ignoreToken" else r"    /\ (token = pinned)"
    body = body.replace(guard, replacement)
Path("model.tla").write_text(prefix + header + body + "\n\n" + suffix)
PY
}

run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  prepare_model "$defect"
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$defect\"" >>"$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "INVARIANT $expected" >>"$name.cfg"
  fi
  tlc_run_capped stopped_writer_dispatch "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" stopped_writer_dispatch.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep 'states generated' "$name.log"
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "stopped_writer_dispatch $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -E '^State | (phase|io|batch|token|clock|attempts|landed|last) = ' "$name.log" | tail -32 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}

run_case safety none ""
for witness in First Retry Inflight Publish Receipt Missed PreTakeover Extended LiveRetry Fenced Recovery Stale ClosedClock SuspendedHead; do
  run_case "$witness" none "Never$witness"
done
for defect in firstLostOnly retryLostOnly publishLostOnly eagerGrant; do
  run_case "$defect" "$defect" AuthorizedSend
done
run_case versionOnly versionOnly OnlyLandedAccepted
for defect in disableLive disableStopped disableStale; do
  run_case "$defect" "$defect" DispatchAnswered
done
run_case ignoreToken ignoreToken StaleTokenDenied
run_case ignoreClock ignoreClock AuthorizedSend
