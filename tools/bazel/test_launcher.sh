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

if [[ "${#overrides[@]}" -gt 0 ]]; then
  exec env "${overrides[@]}" "$@"
fi
exec "$@"
