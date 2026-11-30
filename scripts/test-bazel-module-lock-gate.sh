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

# 7. The attribute commented out is not an attribute: refused like 6.
commented_module="${TEST_ROOT}/commented-MODULE.bazel"
sed 's|^    cargo_lockfile = "//tools/bazel:meerkat_live_crates.Cargo.lock",$|    # cargo_lockfile = "//tools/bazel:meerkat_live_crates.Cargo.lock",|' \
  "${REPO_ROOT}/MODULE.bazel" > "$commented_module"
if cmp -s "${REPO_ROOT}/MODULE.bazel" "$commented_module"; then
  fail "the commented-out case did not change its copy of MODULE.bazel"
fi
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/commented.log" "$commented_module")"
if [[ "$status" -eq 0 ]]; then
  fail "a crate repository whose cargo_lockfile is commented out was accepted"
fi
if ! grep -q "crate repository \`meerkat_live_crates\` (crate.from_specs) names no cargo_lockfile" \
  "${TEST_ROOT}/commented.log"; then
  fail "the commented-out failure does not name the repository" \
    "$(cat "${TEST_ROOT}/commented.log")"
fi

# 8. A crate repository call the gate cannot read must not pass. The gate
#    reads a call only in the form this repository writes; a second set
#    declared on one line is a call it does not read, and it has no lockfile.
one_line_module="${TEST_ROOT}/one-line-MODULE.bazel"
cp "${REPO_ROOT}/MODULE.bazel" "$one_line_module"
printf 'crate.from_specs(name = "second_set")\n' >> "$one_line_module"
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/one-line.log" "$one_line_module")"
if [[ "$status" -eq 0 ]]; then
  fail "a crate repository declared on one line, which the gate cannot read, was accepted"
fi
if ! grep -q "3 crate repository call(s) (\`from_cargo(\` / \`from_specs(\` outside comment lines), of which this check can read 2" \
  "${TEST_ROOT}/one-line.log"; then
  fail "the unreadable-call failure does not count the calls and the ones read" \
    "$(cat "${TEST_ROOT}/one-line.log")"
fi

# 9. The same through a spelling with no such token: the module lock records
#    a crate repository, and the gate must have read every one it records.
unread_module="${TEST_ROOT}/unread-MODULE.bazel"
sed 's|^crate\.from_specs($|getattr(crate, "from_specs")(|' "${REPO_ROOT}/MODULE.bazel" > "$unread_module"
if cmp -s "${REPO_ROOT}/MODULE.bazel" "$unread_module"; then
  fail "the unread-call case did not change its copy of MODULE.bazel"
fi
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/unread.log" "$unread_module")"
if [[ "$status" -eq 0 ]]; then
  fail "a recorded crate repository whose call the gate did not read was accepted"
fi
if ! grep -q "records crate repository \`meerkat_live_crates\`, which this check did not read" \
  "${TEST_ROOT}/unread.log"; then
  fail "the unread-repository failure does not name the repository" \
    "$(cat "${TEST_ROOT}/unread.log")"
fi

# The refresh command (scripts/buildbuddy-module-lock-update, what
# `make buildbuddy-lock-update` runs) makes two passes, because the first
# evaluation that completes the dedicated lockfile rewrites it after its
# digest was recorded. The second pass may not hide an unstable result: on a
# lockfile that was already complete, one pass has to be final. And the
# command ends with the offline gate, so two files left out of step fail in
# the same command. A stubbed `bb` plays each case in a synthetic checkout
# that the gate can read; no network, no Bazel.
REFRESH="${REPO_ROOT}/scripts/buildbuddy-module-lock-update"

# The make target runs that command and nothing that would bypass it.
recipe="$(awk '/^buildbuddy-lock-update:/ { inside = 1; next } inside && /^\t/ { print; next } inside { exit }' "${REPO_ROOT}/Makefile")"
if ! grep -q 'scripts/buildbuddy-module-lock-update' <<<"$recipe" || grep -q 'lockfile_mode' <<<"$recipe"; then
  fail "make buildbuddy-lock-update does not run scripts/buildbuddy-module-lock-update alone" \
    "$recipe"
fi

STUB_SCRIPT="${TEST_ROOT}/stub_bb.py"
cat > "$STUB_SCRIPT" <<'PYEOF'
"""Stub of `bb mod deps --lockfile_mode=update` for the refresh contract.

STUB_MODE names the case; the pass number is counted in STUB_STATE/passes.
`record` writes a module lock that records the three files as they are at
that moment, which is what the crate extension does when it starts.
"""

import hashlib
import json
import os
import pathlib
import sys

if sys.argv[1:] != ["mod", "deps", "--lockfile_mode=update"]:
    print("stub bb: unexpected arguments: " + " ".join(sys.argv[1:]), file=sys.stderr)
    raise SystemExit(64)

state = pathlib.Path(os.environ["STUB_STATE"])
mode = os.environ["STUB_MODE"]
counter = state / "passes"
number = int(counter.read_text()) + 1 if counter.exists() else 1
counter.write_text(str(number))

LIVE = pathlib.Path("tools/bazel/meerkat_live_crates.Cargo.lock")
MODULE = pathlib.Path("MODULE.bazel.lock")
HUB_RULE = "@@rules_rust+//crate_universe:extensions.bzl%_generate_repo"


def record(answer=None):
    general = {
        "recordedInputs": [
            "FILE:@@//{} {}".format(path, hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest())
            for path in ("Cargo.toml", "Cargo.lock", LIVE.as_posix())
        ],
        "generatedRepoSpecs": {
            name: {"repoRuleId": HUB_RULE} for name in ("crates", "meerkat_live_crates")
        },
    }
    if answer is not None:
        general["answer"] = answer
    lock = {"moduleExtensions": {"@@rules_rust+//crate_universe:extensions.bzl%crate": {"general": general}}}
    MODULE.write_text(json.dumps(lock, indent=2) + "\n")


case = "{}:{}".format(mode, number)
if case in ("settled:1", "settled:2", "completing:2"):
    # A recorded input changed and the dedicated lockfile is complete (or was
    # completed by the pass before): record the files as they are.
    record()
elif case in ("completing:1", "out-of-step:1"):
    # The evaluation records the lockfile's digest, then completes the file.
    record()
    LIVE.write_text("complete\n")
elif case == "out-of-step:2":
    # A second pass that does not record the written file.
    pass
elif case == "unstable-module:1":
    record("first answer")
elif case == "unstable-module:2":
    record("second answer")
elif case == "unstable-live:1":
    LIVE.write_text("first resolution\n")
    record()
elif case == "unstable-live:2":
    LIVE.write_text("second resolution\n")
    record()
elif case == "failing:1":
    print("stub bb: evaluation failed", file=sys.stderr)
    raise SystemExit(1)
else:
    print("stub bb: no case " + case, file=sys.stderr)
    raise SystemExit(64)
print("<root> (meerkat@0.0.0)")
PYEOF

STUB_BB="${TEST_ROOT}/bb"
cat > "$STUB_BB" <<'STUBEOF'
#!/usr/bin/env bash
exec "${STUB_PYTHON}" "${STUB_SCRIPT}" "$@"
STUBEOF
chmod +x "$STUB_BB"

run_refresh() {
  local mode="$1"
  local refresh_root="${TEST_ROOT}/refresh-${mode}"
  mkdir -p "${refresh_root}/tools/bazel" "${refresh_root}/state"
  printf '[workspace]\nmembers = []\n' > "${refresh_root}/Cargo.toml"
  printf 'version = 4\n' > "${refresh_root}/Cargo.lock"
  printf 'crate.from_cargo(\n    name = "crates",\n    cargo_lockfile = "//:Cargo.lock",\n)\ncrate.from_specs(\n    name = "meerkat_live_crates",\n    cargo_lockfile = "//tools/bazel:meerkat_live_crates.Cargo.lock",\n)\n' \
    > "${refresh_root}/MODULE.bazel"
  printf '{"moduleExtensions": {}}\n' > "${refresh_root}/MODULE.bazel.lock"
  printf 'partial\n' > "${refresh_root}/tools/bazel/meerkat_live_crates.Cargo.lock"
  set +e
  BUILDBUDDY_BB="$STUB_BB" STUB_PYTHON="$PYTHON" STUB_SCRIPT="$STUB_SCRIPT" \
    STUB_MODE="$mode" STUB_STATE="${refresh_root}/state" \
    "$REFRESH" --root "$refresh_root" >"${refresh_root}/refresh.log" 2>&1
  local status=$?
  set -e
  printf '%s' "$status"
}

refresh_passes() {
  cat "${TEST_ROOT}/refresh-$1/state/passes"
}

# 10. A complete lockfile and a stable extension: one pass is final, the
#     second changes nothing, the gate accepts the result, the command accepts.
status="$(run_refresh settled)"
if [[ "$status" -ne 0 || "$(refresh_passes settled)" != "2" ]]; then
  fail "a settled refresh was refused or did not make two passes" \
    "$(cat "${TEST_ROOT}/refresh-settled/refresh.log")"
fi
if ! grep -q "settled in one pass; the second pass changed nothing" \
  "${TEST_ROOT}/refresh-settled/refresh.log"; then
  fail "a settled refresh does not say that the second pass changed nothing" \
    "$(cat "${TEST_ROOT}/refresh-settled/refresh.log")"
fi

# 11. The first pass completes the lockfile and records its old digest; the
#     second records the written file. This is why there are two passes.
status="$(run_refresh completing)"
if [[ "$status" -ne 0 ]]; then
  fail "a refresh that completed the dedicated lockfile was refused" \
    "$(cat "${TEST_ROOT}/refresh-completing/refresh.log")"
fi
if ! grep -q "The first pass completed tools/bazel/meerkat_live_crates.Cargo.lock" \
  "${TEST_ROOT}/refresh-completing/refresh.log"; then
  fail "a completing refresh does not say that the first pass completed the lockfile" \
    "$(cat "${TEST_ROOT}/refresh-completing/refresh.log")"
fi

# 12. The lockfile was complete, yet the second pass changed the module lock:
#     the two passes would hide an unstable extension. Refused.
status="$(run_refresh unstable-module)"
if [[ "$status" -eq 0 ]]; then
  fail "a second pass that changed MODULE.bazel.lock on a complete lockfile was accepted"
fi
if ! grep -q "was complete, yet the second pass" "${TEST_ROOT}/refresh-unstable-module/refresh.log"; then
  fail "the unstable-module-lock failure does not say what the second pass did" \
    "$(cat "${TEST_ROOT}/refresh-unstable-module/refresh.log")"
fi

# 13. The second pass rewrote the dedicated lockfile again: its resolution
#     does not settle. Refused.
status="$(run_refresh unstable-live)"
if [[ "$status" -eq 0 ]]; then
  fail "a second pass that rewrote the dedicated lockfile was accepted"
fi
if ! grep -q "the second pass rewrote tools/bazel/meerkat_live_crates.Cargo.lock" \
  "${TEST_ROOT}/refresh-unstable-live/refresh.log"; then
  fail "the unstable-lockfile failure does not name the dedicated lockfile" \
    "$(cat "${TEST_ROOT}/refresh-unstable-live/refresh.log")"
fi

# 14. Two passes that leave the module lock recording the lockfile as it was
#     before the first: the files are out of step. The offline gate at the
#     end of the command refuses it there, and says that another run of the
#     command will not help.
status="$(run_refresh out-of-step)"
if [[ "$status" -eq 0 ]]; then
  fail "a refresh that left MODULE.bazel.lock and the dedicated lockfile out of step was accepted"
fi
if ! grep -q "tools/bazel/meerkat_live_crates.Cargo.lock: recorded " \
  "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  ! grep -q "at a fixed point after two passes" "${TEST_ROOT}/refresh-out-of-step/refresh.log"; then
  fail "the out-of-step failure does not name the file and the missing fixed point" \
    "$(cat "${TEST_ROOT}/refresh-out-of-step/refresh.log")"
fi

# 15. A failed first pass stops the command; no second pass runs.
status="$(run_refresh failing)"
if [[ "$status" -eq 0 || "$(refresh_passes failing)" != "1" ]]; then
  fail "a failed first pass was accepted or followed by a second pass" \
    "$(cat "${TEST_ROOT}/refresh-failing/refresh.log")"
fi

echo "bazel module lock gate contract holds"
