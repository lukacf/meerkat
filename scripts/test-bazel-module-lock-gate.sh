#!/usr/bin/env bash
# Contract test for the offline MODULE.bazel.lock freshness gate.
#
# Reproduces the 0.8.22 shape: Cargo.lock changed (a one-line heal) without a
# module-lock refresh, so every BuildBuddy release-binary lane refused with
# "MODULE.bazel.lock is no longer up-to-date" after the tag already existed.
# The recorded input hashes make that decidable offline, with no `bb` CLI.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PYTHON="$("$(dirname "${BASH_SOURCE[0]}")/require-python" 3.11 "$(basename "${BASH_SOURCE[0]}")")" || exit 1
CHECKER="${REPO_ROOT}/scripts/check_bazel_module_lock_inputs.py"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-bazel-module-lock.XXXXXX")"
trap 'rm -rf "$TEST_ROOT"' EXIT

MUTATOR="${TEST_ROOT}/mutate_recorded_input.py"
cat > "$MUTATOR" <<'PYEOF'
"""Rewrite one recorded extension input (default Cargo.lock): `rehash` it or drop it."""

import json
import pathlib
import sys

source, destination, mode = sys.argv[1], sys.argv[2], sys.argv[3]
recorded_path = sys.argv[4] if len(sys.argv) > 4 else "Cargo.lock"
prefix = f"FILE:@@//{recorded_path} "
lock = json.loads(pathlib.Path(source).read_text())
mutated = False
for extension in lock["moduleExtensions"].values():
    for scope in extension.values():
        if not isinstance(scope, dict) or mutated:
            continue
        recorded = scope.get("recordedInputs")
        if not isinstance(recorded, list):
            continue
        for index, entry in enumerate(recorded):
            if not isinstance(entry, str) or not entry.startswith(prefix):
                continue
            if mode == "rehash":
                recorded[index] = prefix + "0" * 64
            else:
                del recorded[index]
            mutated = True
            break
if not mutated:
    raise SystemExit(f"MODULE.bazel.lock records no {recorded_path} input to mutate")
pathlib.Path(destination).write_text(json.dumps(lock, indent=2))
PYEOF

run_checker() {
  local module_lock="$1"
  local output_path="$2"
  local module_file="${3:-${REPO_ROOT}/MODULE.bazel}"
  set +e
  "$PYTHON" "$CHECKER" "$REPO_ROOT" "$module_lock" "$module_file" >"$output_path" 2>&1
  local status=$?
  set -e
  printf '%s' "$status"
}

fail() {
  echo "bazel module lock gate contract violated: $1" >&2
  shift
  for extra in "$@"; do
    echo "  ${extra}" >&2
  done
  exit 1
}

# 1. The committed module lock must match the committed workspace files.
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/committed.log")"
if [[ "$status" -ne 0 ]]; then
  fail "the committed MODULE.bazel.lock is reported stale" \
    "$(cat "${TEST_ROOT}/committed.log")"
fi

# 2. Stale recorded Cargo.lock hash: what a lock heal without a module-lock
#    refresh leaves behind.
stale_lock="${TEST_ROOT}/stale-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$stale_lock" rehash
status="$(run_checker "$stale_lock" "${TEST_ROOT}/stale.log")"
if [[ "$status" -eq 0 ]]; then
  fail "a stale recorded Cargo.lock hash was accepted"
fi
if ! grep -q "Cargo.lock: recorded 000000000000, on disk" "${TEST_ROOT}/stale.log"; then
  fail "the stale-hash failure does not name Cargo.lock and both digests" \
    "$(cat "${TEST_ROOT}/stale.log")"
fi

# 3. An unrecorded workspace input: what adding a crate without a module-lock
#    refresh leaves behind.
unrecorded_lock="${TEST_ROOT}/unrecorded-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$unrecorded_lock" drop
status="$(run_checker "$unrecorded_lock" "${TEST_ROOT}/unrecorded.log")"
if [[ "$status" -eq 0 ]]; then
  fail "an unrecorded workspace input was accepted"
fi
if ! grep -q "Cargo.lock: workspace file is not recorded as an extension input" \
  "${TEST_ROOT}/unrecorded.log"; then
  fail "the unrecorded-input failure does not name the missing file" \
    "$(cat "${TEST_ROOT}/unrecorded.log")"
fi

# The Bazel-only crate set (meerkat_live_crates) has a Cargo lockfile of its
# own. Before it had one, every evaluation of the crate extension resolved
# that set's transitive crates from the registry as it stood, and any module
# lock refresh carried the unrelated upgrades published since.
LIVE_LOCK="tools/bazel/meerkat_live_crates.Cargo.lock"

# 4. The dedicated lockfile changed without a module-lock refresh.
stale_live_lock="${TEST_ROOT}/stale-live-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$stale_live_lock" rehash "$LIVE_LOCK"
status="$(run_checker "$stale_live_lock" "${TEST_ROOT}/stale-live.log")"
if [[ "$status" -eq 0 ]]; then
  fail "a stale recorded digest of the Bazel-only set's Cargo lockfile was accepted"
fi
if ! grep -q "${LIVE_LOCK}: recorded 000000000000, on disk" "${TEST_ROOT}/stale-live.log"; then
  fail "the stale-digest failure does not name the Bazel-only set's Cargo lockfile" \
    "$(cat "${TEST_ROOT}/stale-live.log")"
fi

# 5. MODULE.bazel names the dedicated lockfile but the module lock does not
#    record it: the lock was written before the set had one.
unrecorded_live_lock="${TEST_ROOT}/unrecorded-live-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$unrecorded_live_lock" drop "$LIVE_LOCK"
status="$(run_checker "$unrecorded_live_lock" "${TEST_ROOT}/unrecorded-live.log")"
if [[ "$status" -eq 0 ]]; then
  fail "a module lock that does not record the Bazel-only set's Cargo lockfile was accepted"
fi
if ! grep -q "${LIVE_LOCK}: Cargo lockfile of crate repository \`meerkat_live_crates\` is not recorded as an extension input" \
  "${TEST_ROOT}/unrecorded-live.log"; then
  fail "the unrecorded-lockfile failure does not name the file and its repository" \
    "$(cat "${TEST_ROOT}/unrecorded-live.log")"
fi

# 6. A crate repository without a Cargo lockfile: the defect itself. Drop the
#    attribute from a copy of MODULE.bazel and the gate must refuse it.
unlocked_module="${TEST_ROOT}/unlocked-MODULE.bazel"
grep -v 'cargo_lockfile = "//tools/bazel:meerkat_live_crates.Cargo.lock",' \
  "${REPO_ROOT}/MODULE.bazel" > "$unlocked_module"
if cmp -s "${REPO_ROOT}/MODULE.bazel" "$unlocked_module"; then
  fail "MODULE.bazel does not give meerkat_live_crates its dedicated Cargo lockfile"
fi
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/unlocked.log" "$unlocked_module")"
if [[ "$status" -eq 0 ]]; then
  fail "a crate repository without a Cargo lockfile was accepted"
fi
if ! grep -q "crate repository \`meerkat_live_crates\` (crate.from_specs) names no cargo_lockfile" \
  "${TEST_ROOT}/unlocked.log"; then
  fail "the unlocked-repository failure does not name the repository" \
    "$(cat "${TEST_ROOT}/unlocked.log")"
fi

echo "bazel module lock gate contract holds"
