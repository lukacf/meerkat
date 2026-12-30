#!/usr/bin/env bash
# Starts a test in the environment a Cargo test run gives it. Every test of
# this graph runs under it (.bazelrc `test --run_under`), so the tests stay
# free of Bazel-specific handling.
#
# 1. Absolute program paths. Cargo and nextest hand a test absolute paths:
#    CARGO_BIN_EXE_<name> for the binaries of its package, and the fixture
#    binaries the Cargo lanes export (MEERKAT_MCP_TEST_SERVER,
#    RKAT_TEST_BIN_<NAME>). The generated targets set the same variables with
#    `$(rootpath ...)`, which is relative to the runfiles root: such a path
#    stops resolving as soon as a test starts the program from another
#    working directory (`Command::current_dir`), which the process tests of
#    the surface binaries do.
# 2. Sticky temporary directories. The remote executors' OCI isolation
#    unpacks the action image without the sticky bit of /tmp and /var/tmp
#    (1777 in the image, 0777 in an action, which runs as root there). No
#    other place the tests run has a world-writable directory in which any
#    user may replace another's entries, and the confinement tests of
#    meerkat-sandbox refuse a link below one. The bit is put back where this
#    process owns the directory; elsewhere nothing changes.
# 3. Shards. A target with a shard_count runs once per shard, each run with
#    TEST_TOTAL_SHARDS and TEST_SHARD_INDEX. A libtest binary knows neither,
#    so the launcher lists the tests the target's own arguments select and
#    gives shard K, by exact name, every test whose position in that listing
#    is K modulo the shard count. The shards of a target together run exactly
#    the tests the unsharded target runs, each in one process per shard, as
#    the unsharded target runs them in one process.
#    By position, so that neighbours in the listing go to different shards:
#    the slow tests of a binary are siblings (the three nested Cargo builds
#    of the facade's policy canary sit next to each other). A hash of the
#    name was tried and put two of those three on one shard. Families of
#    tests named alike repeat with a period, so a shard count that shares a
#    factor with it gathers each family's slow member on a few shards (six
#    shards and families of three: 526 s and 429 s against 84 s for
#    meerkat-runtime's unit tests on 2026-12-07): shard counts are primes.
#
# usage: test_launcher.sh <test executable> [argument...]
set -euo pipefail

if [[ $# -lt 1 ]]; then
  echo "usage: test_launcher.sh <test executable> [argument...]" >&2
  exit 2
fi

for directory in /tmp /var/tmp; do
  if [[ -d "${directory}" && -O "${directory}" && ! -k "${directory}" ]] &&
    [[ -n "$(find "${directory}" -maxdepth 0 -perm -0002 2>/dev/null)" ]]; then
    chmod +t "${directory}" 2>/dev/null || true
  fi
done

# Names such as CARGO_BIN_EXE_rkat-rpc are no shell identifiers: read them
# with printenv and set them through env.
overrides=()
while IFS= read -r name; do
  if [[ -z "${name}" ]]; then
    continue
  fi
  value="$(printenv "${name}" || true)"
  if [[ -n "${value}" && "${value}" != /* && -e "${value}" ]]; then
    overrides+=("${name}=${PWD}/${value}")
  fi
done < <(env | sed -n -E 's/^((CARGO_BIN_EXE_|RKAT_TEST_BIN_)[^=]*|MEERKAT_MCP_TEST_SERVER)=.*$/\1/p')

shard_tests=()
if [[ -n "${TEST_TOTAL_SHARDS:-}" ]]; then
  if ! [[ "${TEST_TOTAL_SHARDS}" =~ ^[1-9][0-9]*$ && "${TEST_SHARD_INDEX:-}" =~ ^[0-9]+$ ]] ||
    ((TEST_SHARD_INDEX >= TEST_TOTAL_SHARDS)); then
    echo "test_launcher.sh: invalid shard ${TEST_SHARD_INDEX:-} of ${TEST_TOTAL_SHARDS}" >&2
    exit 2
  fi
  # Tells Bazel that this runner shards; without it a sharded target fails.
  if [[ -n "${TEST_SHARD_STATUS_FILE:-}" ]]; then
    : >"${TEST_SHARD_STATUS_FILE}"
  fi
  if ! listing="$("$@" --list --format terse)"; then
    echo "test_launcher.sh: the test executable does not list its tests (--list --format terse): a shard_count belongs on a libtest target only" >&2
    exit 2
  fi
  position=0
  while IFS= read -r line; do
    case "${line}" in
      *": test") ;;
      *) continue ;;
    esac
    if ((position % TEST_TOTAL_SHARDS == TEST_SHARD_INDEX)); then
      shard_tests+=("${line%: test}")
    fi
    position=$((position + 1))
  done <<<"${listing}"
  listed="${position}"
  echo "test_launcher.sh: shard ${TEST_SHARD_INDEX} of ${TEST_TOTAL_SHARDS} runs ${#shard_tests[@]} of ${listed} tests"
  if [[ "${listed}" -eq 0 ]]; then
    # Every shard of a target without a listed test would pass without
    # running anything.
    echo "test_launcher.sh: the test executable lists no test: nothing to shard" >&2
    exit 2
  fi
  if [[ "${#shard_tests[@]}" -eq 0 ]]; then
    # More shards than tests: this shard has nothing to run. Without a name
    # the executable would run every test.
    exit 0
  fi
  set -- "$@" --exact "${shard_tests[@]}"
fi

if [[ "${#overrides[@]}" -gt 0 ]]; then
  exec env "${overrides[@]}" "$@"
fi
exec "$@"
