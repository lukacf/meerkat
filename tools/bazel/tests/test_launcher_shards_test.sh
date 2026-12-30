#!/usr/bin/env bash
# The shards of tools/bazel/test_launcher.sh on a real libtest binary.
#
# A target with a shard_count runs once per shard, each run under the
# launcher with TEST_TOTAL_SHARDS and TEST_SHARD_INDEX. This test plays those
# runs for 1, 2, 3, 4 and 9 shards and requires that
#   * the shards together run exactly the tests the unsharded command line
#     runs, each once, with the target's own --skip still applied;
#   * every shard tells Bazel that it shards (TEST_SHARD_STATUS_FILE);
#   * a failing test fails its own shard and no other;
#   * a shard without a test passes without running the binary, while an
#     invalid shard index, an executable that cannot list its tests and a
#     binary without any test fail.
#
# usage: test_launcher_shards_test.sh <test_launcher.sh> <libtest binary>
set -uo pipefail

launcher="${1:?usage: test_launcher_shards_test.sh <test_launcher.sh> <libtest binary>}"
binary="${2:?usage: test_launcher_shards_test.sh <test_launcher.sh> <libtest binary>}"
case "${binary}" in
  /*) ;;
  *) binary="./${binary}" ;;
esac
scratch="${TEST_TMPDIR:-$(mktemp -d)}"
failures=0

fail() {
  echo "FAIL: $*" >&2
  failures=$((failures + 1))
}

# The names libtest reports as run or ignored, sorted.
ran() {
  sed -n -E 's/^test (.*) \.\.\. (ok|ignored)(, .*)?$/\1 \2/p' | sort
}

# This test may itself run in a sharded invocation: the runs below set their
# own shard variables.
unset TEST_TOTAL_SHARDS TEST_SHARD_INDEX TEST_SHARD_STATUS_FILE
export LAUNCHER_SHARD_FIXTURE_SKIP=1
command_line=("${binary}" --skip skipped::)

reference="$(bash "${launcher}" "${command_line[@]}" 2>&1 | ran)"
if [[ "$(printf '%s\n' "${reference}" | wc -l)" -ne 7 ]]; then
  fail "the unsharded command line runs these tests, not the fixture's seven: ${reference}"
fi
if bash "${launcher}" "${command_line[@]}" 2>&1 | grep -q '^test_launcher.sh: shard'; then
  fail "the launcher sharded a run without TEST_TOTAL_SHARDS"
fi

empty_shards=0
for total in 1 2 3 4 9; do
  merged=""
  for ((index = 0; index < total; index++)); do
    status_file="${scratch}/shard-status-${total}-${index}"
    rm -f "${status_file}"
    output="$(TEST_TOTAL_SHARDS="${total}" TEST_SHARD_INDEX="${index}" TEST_SHARD_STATUS_FILE="${status_file}" \
      bash "${launcher}" "${command_line[@]}" 2>&1)" ||
      fail "shard ${index} of ${total} failed: ${output}"
    [[ -e "${status_file}" ]] || fail "shard ${index} of ${total} did not write TEST_SHARD_STATUS_FILE"
    if printf '%s\n' "${output}" | grep -q '^test_launcher.sh: shard .* runs 0 of '; then
      empty_shards=$((empty_shards + 1))
      if printf '%s\n' "${output}" | grep -q '^running '; then
        fail "shard ${index} of ${total} has no test and ran the binary: ${output}"
      fi
    fi
    merged+="$(printf '%s\n' "${output}" | ran)"$'\n'
  done
  merged="$(printf '%s' "${merged}" | sed '/^$/d' | sort)"
  if [[ "${merged}" != "${reference}" ]]; then
    fail "${total} shard(s) together ran other tests than the unsharded command line:
unsharded:
${reference}
shards:
${merged}"
  fi
done
# Seven tests in nine shards leave at least two shards without one.
[[ "${empty_shards}" -ge 2 ]] || fail "${empty_shards} shard(s) had no test; nine shards of seven tests leave two or more"

failed_shards=0
for index in 0 1 2; do
  LAUNCHER_SHARD_FIXTURE_FAIL=1 TEST_TOTAL_SHARDS=3 TEST_SHARD_INDEX="${index}" \
    bash "${launcher}" "${command_line[@]}" >/dev/null 2>&1 || failed_shards=$((failed_shards + 1))
done
[[ "${failed_shards}" -eq 1 ]] || fail "one failing test failed ${failed_shards} of three shards, not one"

TEST_TOTAL_SHARDS=2 TEST_SHARD_INDEX=2 bash "${launcher}" "${command_line[@]}" >/dev/null 2>&1
[[ $? -eq 2 ]] || fail "shard index 2 of 2 shards was not refused"
TEST_TOTAL_SHARDS=2 TEST_SHARD_INDEX=0 bash "${launcher}" /bin/false >/dev/null 2>&1
[[ $? -eq 2 ]] || fail "an executable that cannot list its tests was not refused"
TEST_TOTAL_SHARDS=2 TEST_SHARD_INDEX=0 bash "${launcher}" "${binary}" no_test_has_this_name >/dev/null 2>&1
[[ $? -eq 2 ]] || fail "a sharded command line that selects no test was not refused"

if [[ "${failures}" -gt 0 ]]; then
  echo "test_launcher_shards_test: ${failures} failure(s)" >&2
  exit 1
fi
echo "test_launcher_shards_test: the shards of 1, 2, 3, 4 and 9 run the unsharded selection, each test once"
