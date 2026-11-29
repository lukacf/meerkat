#!/usr/bin/env bash
# Run the held-question rows of both Meta SDKs, each on a seeded directory of
# its own.
#
# The rows (three per SDK) need a question set that is pending before a
# gateway starts. No SDK call opens one, so the ordinary suites skip them:
#
#   sdk/python/tests/test_held_question_at_opening_real_gateway.py
#   sdk/typescript/tests/held-question-at-opening-real-gateway.test.ts
#
# This script does the three steps their headers describe, once per SDK:
#
#   1. the seed step, the ignored Rust test
#      seed_a_pending_question_set_for_an_sdk_row of the Meta crate's
#      decision_notice_at_opening test target, run by name on a fresh
#      directory;
#   2. the gateway of the same build (rpc_gateway: every integration test
#      target of the crate builds the crate's binaries);
#   3. the SDK's file on that directory.
#
# A seeded directory serves one run of one file (the last row ends the set),
# so each SDK gets its own. Both live under one parent this script makes
# with mktemp in /tmp and removes when it ends. /tmp is named explicitly:
# the seed step refuses any path in the home directory's tree or in a state
# or configuration home, and a hosted runner's own temporary directory lies
# under its home. No provider key is needed: the seed step starts no
# process, and the rows give their gateway an environment built from an
# allow list.
#
# It prints, per SDK, `held-question rows <sdk>: executed=N skipped=M` from
# the test runner's own report, and fails unless N is the number of rows and
# M is 0: a skipped row here could only be a silent one.
#
# usage: scripts/run-sdk-held-question-rows.sh [--built-already]
#        scripts/run-sdk-held-question-rows.sh --count-compiled FILE
#
#   --built-already   the caller built the decision_notice_at_opening test
#                     target before (Meta CI's rust-integration shard that
#                     holds it): fail if Cargo compiles anything here.
#   --count-compiled  print how many units a log of Cargo's output says it
#                     compiled, and do nothing else. It is the count
#                     --built-already judges; the workflow's contract test
#                     feeds it Cargo's lines with and without color.
#
# Environment: CARGO (the cargo to use; default the repository's
# scripts/repo-cargo), PYTHON (default python3). The TypeScript rows need
# the SDK's installed dependencies (npm --prefix sdk/typescript ci).
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
meta_dir="$(cd -- "${script_dir}/.." && pwd)"
repo_root="$(cd -- "${meta_dir}/.." && pwd)"

# The units Cargo compiled, read from a log of its output: one `Compiling`
# status line each. With color forced (Meta CI sets CARGO_TERM_COLOR to
# always for every job) a status line starts with an escape sequence and its
# word is followed by one, so the sequences are removed before the lines are
# counted. Without that the count is 0 whatever Cargo compiles.
count_compiled() {
  local log="$1"
  sed $'s/\x1b\\[[0-9;]*[A-Za-z]//g' "${log}" | grep -c '^ *Compiling ' || true
}

if [[ "${1:-}" == "--count-compiled" ]]; then
  [[ $# -eq 2 && -f "$2" ]] || { echo "usage: ${0##*/} --count-compiled FILE" >&2; exit 2; }
  count_compiled "$2"
  exit 0
fi

built_already=false
for argument in "$@"; do
  case "${argument}" in
    --built-already) built_already=true ;;
    *)
      echo "usage: ${0##*/} [--built-already] | --count-compiled FILE" >&2
      exit 2
      ;;
  esac
done

if [[ -n "${CARGO:-}" ]]; then
  # A relative path is relative to where the caller stands (make test-python
  # CARGO=../scripts/repo-cargo is called from meta/).
  case "${CARGO}" in
    */*) cargo="$(cd -- "$(dirname -- "${CARGO}")" && pwd)/$(basename -- "${CARGO}")" ;;
    *) cargo="${CARGO}" ;;
  esac
else
  cargo="${repo_root}/scripts/repo-cargo"
fi
python="${PYTHON:-python3}"

seed_target="decision_notice_at_opening"
seed_step="seed_a_pending_question_set_for_an_sdk_row"
python_rows="sdk/python/tests/test_held_question_at_opening_real_gateway.py"
typescript_rows="tests/held-question-at-opening-real-gateway.test.ts"
# The rows of each file. A row added to a file is counted here too, or this
# script fails on the count it prints.
rows_per_sdk=3

fail() {
  echo "error: $*" >&2
  exit 1
}

# The parent of the two seeded directories, in its resolved form (the seed
# step refuses a path that holds a symbolic link).
parent=""
cleanup() {
  if [[ -n "${parent}" && "${parent}" == */meta-sdk-held-question.* && -d "${parent}" ]]; then
    # Rows that run a gateway leave directories without the write bit.
    chmod -R u+w -- "${parent}" 2>/dev/null || true
    rm -rf -- "${parent}"
  fi
}
trap cleanup EXIT

made="$(mktemp -d /tmp/meta-sdk-held-question.XXXXXX)"
parent="$(cd -- "${made}" && pwd -P)"
for name in HOME XDG_STATE_HOME XDG_CONFIG_HOME; do
  location="${!name:-}"
  [[ -n "${location}" && -d "${location}" ]] || continue
  resolved="$(cd -- "${location}" && pwd -P)"
  case "${parent}/" in
    "${resolved%/}/"*) fail "the fixture directory ${parent} lies in the tree of ${name} (${resolved}); the seed step refuses it" ;;
  esac
done
mkdir -- "${parent}/python" "${parent}/typescript"

# Every Cargo call of this script, with its output kept for the count of
# compiled units.
cargo_log="${parent}/cargo.log"
: > "${cargo_log}"
run_cargo() {
  local status=0
  (cd -- "${repo_root}" && "${cargo}" "$@") 2>&1 | tee -a "${cargo_log}" || status=$?
  return "${status}"
}

started="${SECONDS}"
echo "== build: the ${seed_target} test target and the crate's binaries =="
run_cargo test -p meerkat-meta --test "${seed_target}" --locked --no-run
build_seconds=$((SECONDS - started))

target_dir="$( (cd -- "${repo_root}" && "${cargo}" --print-env 2>/dev/null) | awk -F= '$1 == "CARGO_TARGET_DIR" { print substr($0, index($0, "=") + 1) }')"
[[ -n "${target_dir}" ]] || target_dir="${CARGO_TARGET_DIR:-${repo_root}/target}"
gateway="${target_dir}/debug/rpc_gateway"
[[ -x "${gateway}" ]] || fail "no rpc_gateway at ${gateway} after building the ${seed_target} test target"

seed() {
  local sdk="$1"
  local state="${parent}/${sdk}/state"
  echo "== seed (${sdk}): ${seed_step} =="
  (
    export META_SDK_HELD_QUESTION_STATE="${state}"
    run_cargo test -p meerkat-meta --test "${seed_target}" --locked -- --ignored --exact "${seed_step}"
  )
  [[ -f "${state}.sdk-held-question-seed.json" ]] \
    || fail "the seed step left no carrier file beside ${state}"
}

# One attribute of the report's <testsuite> element.
junit_count() {
  local report="$1" attribute="$2"
  sed -n "s/.*<testsuite [^>]*${attribute}=\"\\([0-9][0-9]*\\)\".*/\\1/p" "${report}" | head -n 1
}

# One counter of the TAP summary (`# pass 3`).
tap_count() {
  local report="$1" counter="$2"
  sed -n "s/^# ${counter} \\([0-9][0-9]*\\)\$/\\1/p" "${report}" | tail -n 1
}

verdict() {
  local sdk="$1" executed="$2" skipped="$3" status="$4"
  echo "held-question rows ${sdk}: executed=${executed} skipped=${skipped}"
  [[ "${status}" -eq 0 ]] || fail "the ${sdk} rows failed (exit ${status})"
  [[ "${executed}" -eq "${rows_per_sdk}" && "${skipped}" -eq 0 ]] \
    || fail "the ${sdk} rows: expected executed=${rows_per_sdk} skipped=0"
}

started="${SECONDS}"
seed python
seed_python_seconds=$((SECONDS - started))

started="${SECONDS}"
echo "== rows (python): ${python_rows} =="
report="${parent}/python/report.xml"
status=0
(cd -- "${meta_dir}" \
  && META_GATEWAY_BIN="${gateway}" META_SDK_HELD_QUESTION_STATE="${parent}/python/state" \
    PYTHONPATH=sdk/python "${python}" -m pytest "${python_rows}" -q -rs \
    -p no:cacheprovider --junitxml="${report}") || status=$?
[[ -f "${report}" ]] || fail "pytest wrote no report (exit ${status})"
tests="$(junit_count "${report}" tests)"
skipped="$(junit_count "${report}" skipped)"
verdict python "$(( ${tests:-0} - ${skipped:-0} ))" "${skipped:-0}" "${status}"
rows_python_seconds=$((SECONDS - started))

started="${SECONDS}"
seed typescript
seed_typescript_seconds=$((SECONDS - started))

started="${SECONDS}"
echo "== rows (typescript): ${typescript_rows} =="
report="${parent}/typescript/report.tap"
status=0
(cd -- "${meta_dir}/sdk/typescript" \
  && META_RPC_GATEWAY_BIN="${gateway}" META_SDK_HELD_QUESTION_STATE="${parent}/typescript/state" \
    npx tsx --test --test-reporter=tap "${typescript_rows}") > "${report}" 2>&1 || status=$?
cat -- "${report}"
passed="$(tap_count "${report}" pass)"
failed="$(tap_count "${report}" fail)"
skipped="$(tap_count "${report}" skipped)"
executed="$(( ${passed:-0} + ${failed:-0} ))"
# The rows share one describe block. When it is skipped as a whole the
# runner counts no test at all (`# tests 0`, `# skipped 0`) and prints one
# `# SKIP` line for the suite: count its rows as skipped.
if [[ "${executed}" -lt "${rows_per_sdk}" ]] && grep -q ' # SKIP' "${report}"; then
  skipped="$(( rows_per_sdk - executed ))"
fi
verdict typescript "${executed}" "${skipped:-0}" "${status}"
rows_typescript_seconds=$((SECONDS - started))

compiled="$(count_compiled "${cargo_log}")"
echo "cargo compiled ${compiled} units in this script"
echo "seconds: build ${build_seconds}, seed python ${seed_python_seconds}, rows python ${rows_python_seconds}, seed typescript ${seed_typescript_seconds}, rows typescript ${rows_typescript_seconds}"
if [[ "${built_already}" == true && "${compiled}" -ne 0 ]]; then
  fail "--built-already: Cargo compiled ${compiled} units. The caller's own build was to leave nothing to compile: either it no longer builds the ${seed_target} test target, or an input changed after it (a source, or a variable a build script tracks)"
fi
echo "the held-question rows of both SDKs ran on seeded directories of their own"
