#!/usr/bin/env bash
# Contract test for the lane retention contract test: it holds on a host it
# shares.
#
# scripts/test-pre-push-lane-retention.sh runs from the push hook, so it runs
# in whatever shell pushes, and beside whatever else the host is doing. Two
# things it may not depend on:
#
# - The caller's shell. The pruner takes its budget and its idle window from
#   MEERKAT_PRE_PUSH_KEEP_LANES and MEERKAT_PRE_PUSH_LANE_IDLE_SECS. A shell
#   that holds either gets the same verdict as one that holds neither.
# - Another run of itself. The pruner keeps a lane that any live process on
#   the host names, by its path or by its bare lane id. Two runs that named
#   their synthetic lanes alike would keep each other's lanes, and each would
#   then find a lane it expected to be pruned: two pushes at once on one host.
#
# The second is a race, so it is tried more than once: ROUNDS rounds of two
# runs at once (MEERKAT_LANE_RETENTION_AT_ONCE_ROUNDS, default 3). What the
# rounds meet only by chance has checks of its own: the test writes no lane
# id out, and the two runs of a round say which digits their lanes start
# with, which have to differ.
#
# Offline and file-only, like the test it runs.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONTRACT="${REPO_ROOT}/scripts/test-pre-push-lane-retention.sh"
ROUNDS="${MEERKAT_LANE_RETENTION_AT_ONCE_ROUNDS:-3}"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-lane-retention-shared.XXXXXX")"
trap 'rm -rf -- "$TEST_ROOT"' EXIT

if ! [[ "$ROUNDS" =~ ^[1-9][0-9]*$ ]]; then
  echo "MEERKAT_LANE_RETENTION_AT_ONCE_ROUNDS must be a count of rounds, not '${ROUNDS}'" >&2
  exit 2
fi

failures=0

# verdict <status> <log> <what>: one line for a run of the contract test, and
# the start of its output when it failed.
verdict() {
  local status="$1" log="$2" what="$3"
  if [[ "$status" -eq 0 ]]; then
    echo "PASS ${what}"
    return 0
  fi
  echo "FAIL ${what}: exit ${status}" >&2
  sed -n '1,8p' "$log" | cut -c1-240 | sed 's/^/  /' >&2
  failures=$((failures + 1))
}

# 1. A shell that holds both settings, with values that would change what the
#    pruner removes.
status=0
MEERKAT_PRE_PUSH_KEEP_LANES=1 MEERKAT_PRE_PUSH_LANE_IDLE_SECS=0 \
  "$CONTRACT" > "${TEST_ROOT}/settings.log" 2>&1 || status=$?
verdict "$status" "${TEST_ROOT}/settings.log" \
  "the contract holds in a shell that sets MEERKAT_PRE_PUSH_KEEP_LANES and MEERKAT_PRE_PUSH_LANE_IDLE_SECS"

# 2. The contract test writes no lane id out. An id that every run shares is
#    how two runs come to keep each other's lanes, and the rounds below meet
#    that only by chance: one lane named alike fails few of them.
literal="$(grep -n -E 'pre-push-[0-9a-f]{16}([^0-9a-f]|$)' "$CONTRACT" | grep -v -E '^[0-9]+:[[:space:]]*#' || true)"
if [[ -z "$literal" ]]; then
  echo "PASS the contract test writes no lane id out: each comes from the run's own digits"
else
  echo "FAIL the contract test writes a lane id out, which every run would share:" >&2
  printf '%s\n' "$literal" | cut -c1-200 | sed 's/^/  /' >&2
  failures=$((failures + 1))
fi

# lanes_of <log>: the digits a run of the contract test says its lanes start
# with, from its verdict line; nothing when the run printed none.
lanes_of() {
  sed -n 's/^pre-push lane retention contract holds (the lanes of this run: pre-push-\([0-9a-f]\{12\}\)\.\.\.)$/\1/p' "$1"
}

# 3. Two runs at once. Each holds, and the two name their lanes apart: that
#    they hold together is a matter of chance when they do not.
for round in $(seq 1 "$ROUNDS"); do
  "$CONTRACT" > "${TEST_ROOT}/round-${round}-first.log" 2>&1 &
  first_pid=$!
  "$CONTRACT" > "${TEST_ROOT}/round-${round}-second.log" 2>&1 &
  second_pid=$!
  first_status=0
  wait "$first_pid" || first_status=$?
  second_status=0
  wait "$second_pid" || second_status=$?
  verdict "$first_status" "${TEST_ROOT}/round-${round}-first.log" \
    "round ${round} of ${ROUNDS}: the contract holds in a run with another beside it (the first)"
  verdict "$second_status" "${TEST_ROOT}/round-${round}-second.log" \
    "round ${round} of ${ROUNDS}: the contract holds in a run with another beside it (the second)"
  first_lanes="$(lanes_of "${TEST_ROOT}/round-${round}-first.log")"
  second_lanes="$(lanes_of "${TEST_ROOT}/round-${round}-second.log")"
  if [[ -n "$first_lanes" && -n "$second_lanes" && "$first_lanes" != "$second_lanes" ]]; then
    echo "PASS round ${round} of ${ROUNDS}: the two runs name their lanes apart"
  else
    echo "FAIL round ${round} of ${ROUNDS}: the two runs do not name their lanes apart: the first says '${first_lanes}', the second '${second_lanes}'" >&2
    failures=$((failures + 1))
  fi
done

if [[ "$failures" -ne 0 ]]; then
  echo "pre-push lane retention contract test does not hold on a shared host: ${failures} check(s) failed" >&2
  exit 1
fi
echo "pre-push lane retention contract test holds on a shared host"
