#!/usr/bin/env bash
# Contract test for the deprecated backend scan
# (scripts/deprecated_backend_scan.sh, `make deprecated-backend-gate`).
#
# The scan reads every file under the repository root, tracked or not. On a
# hosted run the job's cloud sign-in step writes a short-lived credentials
# file, gha-creds-<random>.json, into the checkout root. Part of that file is
# random text, which now and then spells the backend's name: the gate then
# fails once, with nothing in the change to explain it, and passes when the
# job runs again. The failure named no file, so the log could not say why.
#
# This test copies the scan into scratch trees and asserts that:
#   1. a tree that does not name the backend passes;
#   2. the name inside the root-level credentials file is not read;
#   3. the name in any other file fails the gate: a source file, another
#      root-level JSON file whose name begins the same way, a file of the
#      credentials file's name below the root, and a root-level file of that
#      name's beginning with another ending. The failure lists each file that
#      matched once, and never a matching line: the output is a public job
#      log, and a matching line of an untracked file can be a line that must
#      not be printed there. The lines stay in the report file;
#   4. a line the scan's allowlist covers still passes, and its file is not
#      listed beside the files that fail.
#
# Every fixture is written here at run time, and the name is put together
# from two pieces as in the scan itself, so this file holds no reference.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCAN="${REPO_ROOT}/scripts/deprecated_backend_scan.sh"

if ! command -v rg >/dev/null 2>&1; then
  echo "deprecated backend scan contract: ripgrep (rg) is required; the scan refuses to run without it" >&2
  exit 2
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-deprecated-backend-scan.XXXXXX")"
trap 'rm -rf "$TEST_ROOT"' EXIT

lower="red"
lower+="b"
upper="Red"
upper+="b"

# The sign-in step names its file gha-creds-<16 hex digits>.json.
CREDENTIALS_NAME="gha-creds-0123456789abcdef.json"

failures=0

fail() {
  echo "deprecated backend scan contract violated: $1" >&2
  shift
  local extra
  for extra in "$@"; do
    echo "  ${extra}" >&2
  done
  failures=$((failures + 1))
}

# new_tree NAME: a scratch tree with a copy of the scan and one source file
# that does not name the backend. Prints the tree's path.
new_tree() {
  local tree="${TEST_ROOT}/$1"
  mkdir -p "${tree}/scripts" "${tree}/crates/demo/src" "${tree}/crates/demo/tests"
  cp "${SCAN}" "${tree}/scripts/deprecated_backend_scan.sh"
  chmod +x "${tree}/scripts/deprecated_backend_scan.sh"
  printf 'pub fn demo() -> u32 {\n    7\n}\n' > "${tree}/crates/demo/src/lib.rs"
  printf '%s' "${tree}"
}

# A stand-in for the file the sign-in step writes: its name's form, and
# made-up text that holds both spellings of the backend's name. It is no
# credential and has no credential's shape.
write_credentials_stand_in() {
  printf '{"stand_in": "made-up text, no credential: x%sx y%sy"}\n' "${lower}" "${upper}" > "$1"
}

# run_scan TREE: runs the tree's copy of the scan and prints its exit status.
# Its output (both streams) is TREE.log and its report TREE.report, both
# beside the tree, where the scan does not read.
run_scan() {
  local tree="$1"
  set +e
  "${tree}/scripts/deprecated_backend_scan.sh" --output="${tree}.report" >"${tree}.log" 2>&1
  local status=$?
  set -e
  printf '%s' "${status}"
}

# The failure lists one file to a line, relative to the root, indented by two
# spaces. Whole lines are compared, so a path that ends in another file's
# path is not taken for it.
expect_listed() {
  local label="$1"
  local log_path="$2"
  local listed="$3"
  if ! grep -Fxq -- "  ${listed}" "${log_path}"; then
    fail "${label}: the failure does not list ${listed}" "$(cat "${log_path}")"
  fi
}

expect_not_listed() {
  local label="$1"
  local log_path="$2"
  local listed="$3"
  if grep -Fxq -- "  ${listed}" "${log_path}"; then
    fail "${label}: the failure lists ${listed}" "$(cat "${log_path}")"
  fi
}

# 1. A tree that does not name the backend passes.
tree="$(new_tree clean)"
status="$(run_scan "${tree}")"
if [[ "${status}" -ne 0 ]]; then
  fail "a tree that does not name the backend was rejected (exit ${status})" "$(cat "${tree}.log")"
fi

# 2. The name inside the root-level credentials file is not read.
tree="$(new_tree credentials-at-root)"
write_credentials_stand_in "${tree}/${CREDENTIALS_NAME}"
status="$(run_scan "${tree}")"
if [[ "${status}" -ne 0 ]]; then
  fail "the name inside the root-level credentials file failed the gate (exit ${status})" \
    "$(cat "${tree}.log")"
fi

# 3. The name in any other file fails the gate, and the failure lists the
#    files, each once, and no line.
tree="$(new_tree named-in-other-files)"
write_credentials_stand_in "${tree}/${CREDENTIALS_NAME}"
write_credentials_stand_in "${tree}/crates/demo/${CREDENTIALS_NAME}"
write_credentials_stand_in "${tree}/gha-creds-notes.txt"
printf 'const MARKER_LINE_TEXT: &str = "%s";\nconst SECOND_LINE: &str = "%s";\n' "${lower}" "${upper}" \
  > "${tree}/crates/demo/src/store.rs"
printf '{"store_kind": "%sStore"}\n' "${upper}" > "${tree}/gha-settings.json"
printf 'fn rejects_unsupported_%s_backend() {}\n' "${lower}" > "${tree}/crates/demo/tests/rejects.rs"
status="$(run_scan "${tree}")"
if [[ "${status}" -ne 1 ]]; then
  fail "the name in a source file did not fail the gate (exit ${status}, expected 1)" \
    "$(cat "${tree}.log")"
fi
expect_listed "a source file" "${tree}.log" "crates/demo/src/store.rs"
expect_listed "another root-level JSON file" "${tree}.log" "gha-settings.json"
expect_listed "the credentials file's name below the root" "${tree}.log" "crates/demo/${CREDENTIALS_NAME}"
expect_listed "a root-level file of that name's beginning with another ending" "${tree}.log" "gha-creds-notes.txt"
expect_not_listed "the root-level credentials file" "${tree}.log" "${CREDENTIALS_NAME}"
expect_not_listed "a file whose only line the allowlist covers" "${tree}.log" "crates/demo/tests/rejects.rs"
listed_times="$(grep -Fxc -- "  crates/demo/src/store.rs" "${tree}.log" || true)"
if [[ "${listed_times}" -gt 1 ]]; then
  fail "a file with two matching lines is listed ${listed_times} times" "$(cat "${tree}.log")"
fi
if grep -Eq -- "${lower}|${upper}|MARKER_LINE_TEXT" "${tree}.log"; then
  fail "the failure prints a matching line; the log may hold file names only" "$(cat "${tree}.log")"
fi
if ! grep -Fq -- "MARKER_LINE_TEXT" "${tree}.report"; then
  fail "the report no longer holds the matching lines" "$(cat "${tree}.report")"
fi

# 4. A line the allowlist covers still passes.
tree="$(new_tree allowlisted-only)"
printf 'fn rejects_unsupported_%s_backend() {}\n' "${lower}" > "${tree}/crates/demo/tests/rejects.rs"
status="$(run_scan "${tree}")"
if [[ "${status}" -ne 0 ]]; then
  fail "a line the allowlist covers failed the gate (exit ${status})" "$(cat "${tree}.log")"
fi

if [[ "${failures}" -ne 0 ]]; then
  echo "deprecated backend scan contract: ${failures} violation(s)" >&2
  exit 1
fi

echo "deprecated backend scan contract holds"
