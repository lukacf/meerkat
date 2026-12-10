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

# holds_lines WHAT LOG: every line on standard input is a whole line of LOG.
# A printed sentence is held whole this way, not by its first words: a line
# that is cut, reworded or dropped fails the case that quotes it.
holds_lines() {
  local what="$1" log="$2" line
  while IFS= read -r line; do
    if ! grep -qxF -- "$line" "$log"; then
      fail "${what}: this line is not printed: ${line}" "$(cat "$log")"
    fi
  done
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
# The gate's exit status says which refusal it was: 4 = the module lock was
# judged not to record the workspace as it is, 3 = only generated rows that
# the Cargo lockfiles do not account for, 1 = any other refusal. Each caller
# treats every nonzero as a refusal; the refresh command reads the status to
# end with a sentence that is true of the case.
if [[ "$status" -ne 4 ]]; then
  fail "a stale recorded input does not exit 4 (got ${status})"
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
#    Status 4 is "the module lock does not record the workspace as it is":
#    a file it has to record and does not is the second kind of it.
if [[ "$status" -ne 4 ]]; then
  fail "a workspace file the module lock does not record does not exit 4 (got ${status})"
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
if [[ "$status" -ne 4 ]]; then
  fail "a crate repository's lockfile that the module lock does not record does not exit 4 (got ${status})"
fi

# 5a. The third unrecorded kind: MODULE.bazel declares a crate repository the
#     module lock does not record (a declaration added without a refresh).
undeclared_module="${TEST_ROOT}/third-set-MODULE.bazel"
cp "${REPO_ROOT}/MODULE.bazel" "$undeclared_module"
printf 'crate.from_specs(\n    name = "third_set",\n    cargo_lockfile = "//:Cargo.lock",\n)\n' >> "$undeclared_module"
status="$(run_checker "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/third-set.log" "$undeclared_module")"
if ! grep -q "crate repository \`third_set\` is declared in MODULE.bazel, but the module lock records no such repository" \
  "${TEST_ROOT}/third-set.log"; then
  fail "the failure for a declared crate repository the module lock does not record does not name it" \
    "$(cat "${TEST_ROOT}/third-set.log")"
fi
if [[ "$status" -ne 4 ]]; then
  fail "a declared crate repository that the module lock does not record does not exit 4 (got ${status})"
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
if [[ "$status" -ne 1 ]]; then
  fail "a crate repository without a Cargo lockfile, with every input recorded as it is, does not exit 1 (got ${status})"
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
#    The gate cannot tell a call it does not read from a repository that
#    MODULE.bazel no longer declares, and says so: status 1, under a heading
#    and an advice of its own. The heading and the advice for a repository
#    without a lockfile ("Give each one ...") cover neither case.
if [[ "$status" -ne 1 ]]; then
  fail "a recorded crate repository whose call the gate did not read does not exit 1 (got ${status})"
fi
holds_lines "the unread-repository failure" "${TEST_ROOT}/unread.log" <<EOF
${TEST_ROOT}/unread-MODULE.bazel: the module lock records a crate repository that this check did not read here:
  - MODULE.bazel.lock records crate repository \`meerkat_live_crates\`, which this check did not read in MODULE.bazel: its call is in a form this check cannot read, or MODULE.bazel does not declare it; which of the two was not judged
What it needs depends on which of the two it is. A call has to be written as
\`crate.from_cargo(\` or \`crate.from_specs(\` at the start of a line, one attribute per line,
closed by \`)\` at the start of a line. A repository that MODULE.bazel does not declare
needs a module lock written for MODULE.bazel as it is: make buildbuddy-lock-update
EOF
if grep -q "a crate repository has no Cargo lockfile, or its call cannot be read" "${TEST_ROOT}/unread.log" ||
  grep -q "Give each one" "${TEST_ROOT}/unread.log"; then
  fail "the unread-repository failure is put under the heading and advice of a repository without a lockfile" \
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
ARCHIVE_RULE = "@@bazel_tools//tools/build_defs/repo:http.bzl%http_archive"
# The synthetic Cargo.lock holds one package, demo 1.0.0+build.1, with this
# checksum. crate_universe names its repository with `-` for the `+`.
DEMO_CHECKSUM = "ab" * 32


def record(answer=None, crate_repositories=("crates__demo-1.0.0-build.1",), stale=None):
    specs = {name: {"repoRuleId": HUB_RULE} for name in ("crates", "meerkat_live_crates")}
    for name in crate_repositories:
        specs[name] = {"repoRuleId": ARCHIVE_RULE, "attributes": {"sha256": DEMO_CHECKSUM}}
    general = {
        "recordedInputs": [
            "FILE:@@//{} {}".format(
                path, "0" * 64 if path == stale else hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
            )
            for path in ("Cargo.toml", "Cargo.lock", LIVE.as_posix())
        ],
        "generatedRepoSpecs": specs,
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
elif case in ("unstable-module:1", "unstable-module:2"):
    record("same answer")
    if number == 2:
        # Equal parsed JSON is not byte equality.
        with MODULE.open("ab") as out:
            out.write(b"\n")
elif case in ("unstable-live:1", "unstable-live:2"):
    # Reading either file through plain shell substitution loses this change.
    LIVE.write_bytes(b"resolution" + b"\n" * number)
    record()
elif case == "failing:1":
    print("stub bb: evaluation failed", file=sys.stderr)
    raise SystemExit(1)
elif case in ("foreign-rows:1", "foreign-rows:2"):
    # Every recorded digest matches and the lockfile was complete, yet a
    # generated row names a version of demo that the Cargo lockfile does not
    # hold.
    record(crate_repositories=("crates__demo-2.0.0",))
elif case == "completing-foreign-rows:1":
    # The same row from a first pass that also completes the lockfile.
    record(crate_repositories=("crates__demo-2.0.0",))
    LIVE.write_text("complete\n")
elif case == "completing-foreign-rows:2":
    record(crate_repositories=("crates__demo-2.0.0",))
elif case in ("stale-record:1", "stale-record:2"):
    # Both passes record Cargo.lock with a digest that is not the file's,
    # and neither rewrites the dedicated lockfile.
    record(stale="Cargo.lock")
elif case == "completing-unread-lockfile:1":
    # A row of the Bazel-only set from a first pass that also rewrites its
    # lockfile, into a file that is still no Cargo lockfile.
    record(crate_repositories=("crates__demo-1.0.0-build.1", "meerkat_live_crates__demo-1.0.0"))
    LIVE.write_text("complete\n")
elif case == "completing-unread-lockfile:2":
    record(crate_repositories=("crates__demo-1.0.0-build.1", "meerkat_live_crates__demo-1.0.0"))
elif case in ("unread-lockfile:1", "unread-lockfile:2"):
    # A row of the Bazel-only set, whose lockfile in this checkout is not a
    # Cargo lockfile (the word `partial`): the gate cannot judge the row.
    record(crate_repositories=("crates__demo-1.0.0-build.1", "meerkat_live_crates__demo-1.0.0"))
elif case in ("twice-written:1", "twice-written:2"):
    # A module lock with one row written twice: the gate cannot read it.
    record()
    row = '"crates__demo-1.0.0-build.1": {'
    text = MODULE.read_text(encoding="utf-8")
    if text.count(row) != 1:
        raise SystemExit("stub bb: cannot write the row twice")
    MODULE.write_text(
        text.replace(row, row + '"repoRuleId": "' + ARCHIVE_RULE + '"},\n        ' + row), encoding="utf-8"
    )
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
  printf 'version = 4\n\n[[package]]\nname = "demo"\nversion = "1.0.0+build.1"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "%s"\n' \
    "$(printf 'ab%.0s' {1..32})" > "${refresh_root}/Cargo.lock"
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
#     end of the command refuses it there (status 4). The gate's advice for
#     that status is to run this command, so the closing says that it has
#     just run and that this is its result. It says what was done and what
#     the gate judged, and nothing about what another run would do: the
#     command judges no other run.
status="$(run_refresh out-of-step)"
if [[ "$status" -eq 0 ]]; then
  fail "a refresh that left MODULE.bazel.lock and the dedicated lockfile out of step was accepted"
fi
if ! grep -q "tools/bazel/meerkat_live_crates.Cargo.lock: recorded " \
  "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  ! grep -q "does not record the workspace as" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  ! grep -q "Two passes did not settle that" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  ! grep -q "it has just run, and this is its result" "${TEST_ROOT}/refresh-out-of-step/refresh.log"; then
  fail "the out-of-step failure does not name the file and say that two passes, just run, did not settle it" \
    "$(cat "${TEST_ROOT}/refresh-out-of-step/refresh.log")"
fi
if grep -q "will not" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  grep -q "running the refresh again" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  grep -q "another run" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  grep -q "still refuses" "${TEST_ROOT}/refresh-out-of-step/refresh.log"; then
  fail "the out-of-step closing says what another run would do, or that the gate refuses \"still\", neither of which the command judges" \
    "$(cat "${TEST_ROOT}/refresh-out-of-step/refresh.log")"
fi
#     The whole closing. The first pass of this run rewrote the dedicated
#     lockfile, so the closing names both files as not to be committed.
holds_lines "the closing after status 4, the dedicated lockfile rewritten" \
  "${TEST_ROOT}/refresh-out-of-step/refresh.log" <<'EOF'
buildbuddy-module-lock-update: the refresh made its two passes and the offline gate
  refuses the result (above): MODULE.bazel.lock does not record the workspace as it now
  is. Two passes did not settle that. The gate's advice above is to run this
  refresh; it has just run, and this is its result.
  Do not commit MODULE.bazel.lock or tools/bazel/meerkat_live_crates.Cargo.lock, which the first pass of this run rewrote.
EOF
#     Status 4 where neither pass rewrote the dedicated lockfile (both record
#     Cargo.lock with a digest that is not the file's): the closing names the
#     module lock alone.
status="$(run_refresh stale-record)"
if [[ "$status" -eq 0 ]] ||
  ! grep -q "Cargo.lock: recorded 000000000000, on disk" "${TEST_ROOT}/refresh-stale-record/refresh.log" ||
  grep -q "Cargo.lock, which the first pass" "${TEST_ROOT}/refresh-stale-record/refresh.log"; then
  fail "a refresh that left a stale record of Cargo.lock was accepted, or its closing names a file the run did not rewrite" \
    "$(cat "${TEST_ROOT}/refresh-stale-record/refresh.log")"
fi
holds_lines "the closing after status 4, the dedicated lockfile untouched" \
  "${TEST_ROOT}/refresh-stale-record/refresh.log" <<'EOF'
buildbuddy-module-lock-update: the refresh made its two passes and the offline gate
  refuses the result (above): MODULE.bazel.lock does not record the workspace as it now
  is. Two passes did not settle that. The gate's advice above is to run this
  refresh; it has just run, and this is its result.
  Do not commit MODULE.bazel.lock.
EOF

# 15. A failed first pass stops the command; no second pass runs.
status="$(run_refresh failing)"
if [[ "$status" -eq 0 || "$(refresh_passes failing)" != "1" ]]; then
  fail "a failed first pass was accepted or followed by a second pass" \
    "$(cat "${TEST_ROOT}/refresh-failing/refresh.log")"
fi

# The generated rows have to be rows of the Cargo lockfiles. The recorded
# digests say which files an evaluation read, not that the generated rows
# beside them belong to those files, and Bazel does not ask: while nothing
# it recorded for the extension differs, it takes the module lock as it
# stands. Each fixture of cases 16 to 19 is made
# here from the committed module lock: one row renamed to a version no
# lockfile holds (999.0.0), or one checksum replaced by zeros. No recorded
# digest is touched, and nothing else of the lock.
ROW_MUTATOR="${TEST_ROOT}/mutate_generated_row.py"
cat > "$ROW_MUTATOR" <<'PYEOF'
"""Change one generated crate repository of a hub: `version` renames it to a
version no lockfile holds, `checksum` replaces its recorded sha256. Recorded
inputs are not touched."""

import json
import pathlib
import re
import sys

source, destination, hub, mode = sys.argv[1:5]
prefix = hub + "__"
lock = json.loads(pathlib.Path(source).read_text(encoding="utf-8"))
mutated = None
for extension in lock["moduleExtensions"].values():
    for scope in extension.values():
        specs = scope.get("generatedRepoSpecs") if isinstance(scope, dict) else None
        if not isinstance(specs, dict) or hub not in specs or mutated:
            continue
        for name in sorted(specs):
            if not name.startswith(prefix):
                continue
            if mode == "checksum":
                specs[name]["attributes"]["sha256"] = "0" * 64
                mutated = name
            else:
                match = re.match(r"^(.+?)-\d+\.\d+\.\d+", name)
                if match is None:
                    continue
                mutated = match.group(1) + "-999.0.0"
                specs[mutated] = specs.pop(name)
            break
if mutated is None:
    raise SystemExit(f"MODULE.bazel.lock holds no crate repository of {hub} to mutate")
pathlib.Path(destination).write_text(json.dumps(lock, indent=2), encoding="utf-8")
print(mutated)
PYEOF

# 16. A generated row of the Bazel-only set names a version its lockfile does
#     not hold, with every recorded input matching. Status 3, and the gate
#     says how to put back a module lock that an evaluation wrote.
foreign_live="${TEST_ROOT}/foreign-live-MODULE.bazel.lock"
renamed="$("$PYTHON" "$ROW_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$foreign_live" meerkat_live_crates version)"
status="$(run_checker "$foreign_live" "${TEST_ROOT}/foreign-live.log")"
if [[ "$status" -eq 0 ]]; then
  fail "a module lock whose generated row names a version the Bazel-only set's lockfile does not hold was accepted" \
    "the row: ${renamed}"
fi
if ! grep -q "crate repository \`${renamed}\` has no row in ${LIVE_LOCK}" "${TEST_ROOT}/foreign-live.log"; then
  fail "the foreign-row failure does not name the repository and the lockfile" \
    "$(cat "${TEST_ROOT}/foreign-live.log")"
fi
if grep -q "is out of date" "${TEST_ROOT}/foreign-live.log" ||
  ! grep -q "generates rows that the Cargo lockfiles do not account for" "${TEST_ROOT}/foreign-live.log" ||
  ! grep -q "Every workspace file the module lock records matches" "${TEST_ROOT}/foreign-live.log" ||
  ! grep -q "git restore --source=<commit> MODULE.bazel.lock" "${TEST_ROOT}/foreign-live.log" ||
  ! grep -q "make buildbuddy-lock-update" "${TEST_ROOT}/foreign-live.log" ||
  ! grep -q "or origin/main" "${TEST_ROOT}/foreign-live.log"; then
  fail "the foreign-row failure calls the recorded inputs stale, or does not say how to put back an evaluated module lock" \
    "$(cat "${TEST_ROOT}/foreign-live.log")"
fi
if [[ "$status" -ne 3 ]]; then
  fail "the foreign-row refusal with every recorded input matching does not exit 3 (got ${status})"
fi
#     The whole of what status 3 says after its rows, line by line.
holds_lines "the lines of status 3" "${TEST_ROOT}/foreign-live.log" <<'EOF'
Every workspace file the module lock records matches the tree. While nothing else that
Bazel recorded for the crate extension differs either (its other inputs, the extension's
code, its use in MODULE.bazel), the refresh changes nothing in the module lock, and
Bazel takes this module lock as it stands, whatever its generated rows name.
A module lock changed as text, by hand or by a merge of two versions of it, can hold such
rows. Put back a module lock that an evaluation wrote, then refresh:
  git restore --source=<commit> MODULE.bazel.lock
  make buildbuddy-lock-update
<commit>: one whose module lock an evaluation wrote, such as the commit this branch
started from, a parent of a merge that changed the file, or origin/main.
Where something Bazel recorded for the extension differs between that commit and this
tree, the refresh evaluates the extension; where nothing does, that commit's module lock
is already the right one.
EOF

# 17. The same in the main set, against Cargo.lock.
foreign_main="${TEST_ROOT}/foreign-main-MODULE.bazel.lock"
renamed="$("$PYTHON" "$ROW_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$foreign_main" crates version)"
status="$(run_checker "$foreign_main" "${TEST_ROOT}/foreign-main.log")"
if [[ "$status" -ne 3 ]]; then
  fail "a module lock whose generated row names a version Cargo.lock does not hold does not exit 3 (got ${status})" \
    "the row: ${renamed}"
fi
if ! grep -q "crate repository \`${renamed}\` has no row in Cargo.lock" "${TEST_ROOT}/foreign-main.log"; then
  fail "the foreign-row failure in the main set does not name the repository and Cargo.lock" \
    "$(cat "${TEST_ROOT}/foreign-main.log")"
fi

# 18. A row of the right name and version whose archive checksum is not the
#     lockfile's.
foreign_checksum="${TEST_ROOT}/foreign-checksum-MODULE.bazel.lock"
changed="$("$PYTHON" "$ROW_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$foreign_checksum" meerkat_live_crates checksum)"
status="$(run_checker "$foreign_checksum" "${TEST_ROOT}/foreign-checksum.log")"
if [[ "$status" -ne 3 ]]; then
  fail "a generated row whose sha256 is not its lockfile row's checksum does not exit 3 (got ${status})" \
    "the row: ${changed}"
fi
if ! grep -q "crate repository \`${changed}\`: sha256 000000000000 is not the checksum ${LIVE_LOCK} holds" \
  "${TEST_ROOT}/foreign-checksum.log"; then
  fail "the checksum failure does not name the repository, the digest and the lockfile" \
    "$(cat "${TEST_ROOT}/foreign-checksum.log")"
fi

# 19. A stale recorded input beside a foreign row: a Cargo.lock change
#     without a refresh leaves both. Out of date (status 4), the row listed
#     after the out-of-date lines under a heading of its own. The refresh is
#     the advice for the out-of-date lines; of the row the gate says only
#     what was judged. The row is in the scope `general`, and that scope's
#     own record of Cargo.lock does not match: list A, the refresh evaluates
#     the extension of that scope and writes its rows anew. (Case 42 holds
#     the scopes for which that is not judged.)
stale_and_foreign="${TEST_ROOT}/stale-and-foreign-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "$foreign_main" "$stale_and_foreign" rehash
status="$(run_checker "$stale_and_foreign" "${TEST_ROOT}/stale-and-foreign.log")"
if ! grep -q "is out of date" "${TEST_ROOT}/stale-and-foreign.log" ||
  ! grep -q "has no row in Cargo.lock" "${TEST_ROOT}/stale-and-foreign.log" ||
  grep -q "(list B)" "${TEST_ROOT}/stale-and-foreign.log" ||
  grep -q "was not judged" "${TEST_ROOT}/stale-and-foreign.log" ||
  grep -q "Every workspace file the module lock records matches" "${TEST_ROOT}/stale-and-foreign.log"; then
  fail "a stale module lock with a foreign row is not reported as out of date with the row named and what the refresh does for it" \
    "$(cat "${TEST_ROOT}/stale-and-foreign.log")"
fi
holds_lines "status 4, a row in a scope whose own record is stale" "${TEST_ROOT}/stale-and-foreign.log" <<'EOF'
It also generates rows that the Cargo lockfiles do not account for (list A):
For the lines under "is out of date":
Refresh with: make buildbuddy-lock-update
For list A: these rows are in a `general` scope, and an input that this scope itself
records does not match the tree. The refresh evaluates the extension of such a scope,
and an evaluation writes its generated rows anew.
EOF
if [[ "$status" -ne 4 ]]; then
  fail "a stale module lock with a foreign row does not exit 4 (got ${status})"
fi
#     Where status 4 comes only from a file that is not recorded, no
#     recorded input differs: list B. Whether the refresh evaluates the
#     extension, and so writes the row anew, was not judged, and the gate
#     says so.
unrecorded_and_foreign="${TEST_ROOT}/unrecorded-and-foreign-MODULE.bazel.lock"
"$PYTHON" "$MUTATOR" "$foreign_main" "$unrecorded_and_foreign" drop
status="$(run_checker "$unrecorded_and_foreign" "${TEST_ROOT}/unrecorded-and-foreign.log")"
if [[ "$status" -ne 4 ]] ||
  ! grep -q "Cargo.lock: workspace file is not recorded as an extension input" "${TEST_ROOT}/unrecorded-and-foreign.log" ||
  ! grep -q "has no row in Cargo.lock" "${TEST_ROOT}/unrecorded-and-foreign.log" ||
  grep -q "(list A)" "${TEST_ROOT}/unrecorded-and-foreign.log" ||
  grep -q "For list A" "${TEST_ROOT}/unrecorded-and-foreign.log" ||
  grep -q "Every workspace file the module lock records matches" "${TEST_ROOT}/unrecorded-and-foreign.log"; then
  fail "an unrecorded file beside a foreign row does not exit 4 with the row named and its advice left unjudged (exit ${status})" \
    "$(cat "${TEST_ROOT}/unrecorded-and-foreign.log")"
fi
holds_lines "status 4, a row in a scope with no stale record of its own" "${TEST_ROOT}/unrecorded-and-foreign.log" <<'EOF'
It also generates rows that the Cargo lockfiles do not account for (list B):
For the lines under "is out of date":
Refresh with: make buildbuddy-lock-update
For list B: whether the refresh evaluates the extension of these rows' scope, and with
it writes them anew, was not judged. No input that their scope itself records was found
to differ, or their scope is not `general` and which scopes a refresh evaluates is not
known to this check.
The refresh ends with this check, which refuses rows that are still there.
EOF

# The refresh command ends with the gate, and its closing lines follow the
# gate's exit status. Each closing may say only what is true of every outcome
# it can follow.

# 20. Status 3 at the end of a refresh: every digest is recorded as it is,
#     so only the gate can refuse the result. (Cases 10 and 11 pass with a
#     row for demo 1.0.0+build.1, which crate_universe names
#     demo-1.0.0-build.1.) Two passes DID settle here, so the closing of
#     case 14 would be false. The closing says what the command did and what
#     the gate judged; it does not say that the two passes agree, which the
#     command compares only where the first pass left the dedicated lockfile
#     as it was. So the same closing follows both: the lockfile complete
#     before the first pass, and completed by it.
for mode in foreign-rows completing-foreign-rows; do
  status="$(run_refresh "$mode")"
  if [[ "$status" -eq 0 ]]; then
    fail "a refresh (${mode}) that settled on a generated row its Cargo lockfile does not hold was accepted" \
      "$(cat "${TEST_ROOT}/refresh-${mode}/refresh.log")"
  fi
  if ! grep -q "crate repository \`crates__demo-2.0.0\` has no row in Cargo.lock" \
    "${TEST_ROOT}/refresh-${mode}/refresh.log"; then
    fail "the refresh's (${mode}) foreign-row failure does not name the repository and the lockfile" \
      "$(cat "${TEST_ROOT}/refresh-${mode}/refresh.log")"
  fi
  if grep -q "Two passes did not settle that" "${TEST_ROOT}/refresh-${mode}/refresh.log" ||
    grep -q "did not accept the result (status" "${TEST_ROOT}/refresh-${mode}/refresh.log" ||
    grep -q "passes agree" "${TEST_ROOT}/refresh-${mode}/refresh.log" ||
    grep -q "another run" "${TEST_ROOT}/refresh-${mode}/refresh.log"; then
    fail "the refresh's (${mode}) closing lines after a foreign-row refusal say more than was done and judged" \
      "$(cat "${TEST_ROOT}/refresh-${mode}/refresh.log")"
  fi
  #   The whole closing. Its last line names what is not to be committed:
  #   the module lock, and the dedicated lockfile too where the first pass
  #   of the run rewrote it.
  if [[ "$mode" == "foreign-rows" ]]; then
    not_to_commit="  Do not commit MODULE.bazel.lock."
  else
    not_to_commit="  Do not commit MODULE.bazel.lock or tools/bazel/meerkat_live_crates.Cargo.lock, which the first pass of this run rewrote."
  fi
  holds_lines "the closing after status 3 (${mode})" "${TEST_ROOT}/refresh-${mode}/refresh.log" <<EOF
buildbuddy-module-lock-update: the refresh made its two passes and the offline gate
  refuses the result (above): MODULE.bazel.lock records the workspace as it is, yet it
  generates rows that the Cargo lockfiles do not account for.
  This refresh did not put that right. Put back a module lock that an evaluation wrote,
  as the gate says above, then run this command again.
${not_to_commit}
EOF
done
#     And case 14 (status 4) keeps its own closing.
if grep -q "This refresh did not put that right" "${TEST_ROOT}/refresh-out-of-step/refresh.log" ||
  grep -q "did not accept the result (status" "${TEST_ROOT}/refresh-out-of-step/refresh.log"; then
  fail "the out-of-step refresh is closed with another status's lines" \
    "$(cat "${TEST_ROOT}/refresh-out-of-step/refresh.log")"
fi

# The third closing follows every status but 0, 3 and 4: a refusal of another
# kind, and also a failure of the gate itself. It names neither a cause nor a
# cure and says nothing about another run: only that the gate did not accept
# the result, and what is not to be committed until it does.
refresh_closes_other_refusal() {
  local mode="$1" not_to_commit="$2"
  local log="${TEST_ROOT}/refresh-${mode}/refresh.log"
  if grep -q "Two passes did not settle" "$log" ||
    grep -q "This refresh did not put that right" "$log" ||
    grep -q "will not" "$log"; then
    fail "the refresh's closing lines after the ${mode} refusal claim more than the gate said" \
      "$(cat "$log")"
  fi
  holds_lines "the closing after another refusal (${mode})" "$log" <<EOF
buildbuddy-module-lock-update: the refresh made its two passes, and the offline gate
  did not accept the result (status 1; its lines are above).
  Until the gate accepts the result, do not commit ${not_to_commit}.
EOF
}

# 21. A Cargo lockfile the gate cannot read, recorded as it is: its rows
#     were not judged. That is status 1, not 3, and nothing calls the rows
#     foreign.
status="$(run_refresh unread-lockfile)"
if [[ "$status" -eq 0 ]]; then
  fail "a refresh whose result names a Cargo lockfile that cannot be read was accepted" \
    "$(cat "${TEST_ROOT}/refresh-unread-lockfile/refresh.log")"
fi
if ! grep -q "tools/bazel/meerkat_live_crates.Cargo.lock: Cargo lockfile of crate repository \`meerkat_live_crates\` cannot be read" \
  "${TEST_ROOT}/refresh-unread-lockfile/refresh.log" ||
  ! grep -q "so its generated rows were not checked" "${TEST_ROOT}/refresh-unread-lockfile/refresh.log" ||
  grep -q "generates rows that the Cargo lockfiles do not account" \
    "${TEST_ROOT}/refresh-unread-lockfile/refresh.log"; then
  fail "the unreadable-lockfile failure does not name the lockfile, or calls its rows foreign" \
    "$(cat "${TEST_ROOT}/refresh-unread-lockfile/refresh.log")"
fi
refresh_closes_other_refusal unread-lockfile "MODULE.bazel.lock"
#     The same where the first pass of the run rewrote the dedicated
#     lockfile (into a file that is still no Cargo lockfile): the closing
#     names both files.
status="$(run_refresh completing-unread-lockfile)"
if [[ "$status" -eq 0 ]] ||
  ! grep -q "so its generated rows were not checked" "${TEST_ROOT}/refresh-completing-unread-lockfile/refresh.log"; then
  fail "a refresh that rewrote the dedicated lockfile into a file that cannot be read was accepted" \
    "$(cat "${TEST_ROOT}/refresh-completing-unread-lockfile/refresh.log")"
fi
refresh_closes_other_refusal completing-unread-lockfile \
  "MODULE.bazel.lock or tools/bazel/meerkat_live_crates.Cargo.lock, which the first pass of this run rewrote"

# 22. A module lock the gate cannot read (a row written twice) at the end of
#     a refresh whose two passes agree.
status="$(run_refresh twice-written)"
if [[ "$status" -eq 0 ]]; then
  fail "a refresh that left a row written twice in the module lock was accepted" \
    "$(cat "${TEST_ROOT}/refresh-twice-written/refresh.log")"
fi
if ! grep -q "cannot be read as a module lock: JSON key 'crates__demo-1.0.0-build.1' is written twice in one object" \
  "${TEST_ROOT}/refresh-twice-written/refresh.log"; then
  fail "the refresh's failure on a row written twice does not name the key" \
    "$(cat "${TEST_ROOT}/refresh-twice-written/refresh.log")"
fi
refresh_closes_other_refusal twice-written "MODULE.bazel.lock"

# The other callers treat every nonzero status as a refusal.

# 23. The make target on a status 3: `make verify-bazel-module-lock-inputs`
#     over the checkout case 20 left. The recipe is this repository's; only
#     the scripts directory is lent to the synthetic checkout.
ln -s "${REPO_ROOT}/scripts" "${TEST_ROOT}/refresh-foreign-rows/scripts"
set +e
"$PYTHON" "${REPO_ROOT}/scripts/check_bazel_module_lock_inputs.py" "${TEST_ROOT}/refresh-foreign-rows" \
  >"${TEST_ROOT}/make-direct.log" 2>&1
direct_status=$?
make -C "${TEST_ROOT}/refresh-foreign-rows" -f "${REPO_ROOT}/Makefile" \
  verify-bazel-module-lock-inputs PYTHON="$PYTHON" >"${TEST_ROOT}/make-status-3.log" 2>&1
make_status=$?
set -e
if [[ "$direct_status" -ne 3 ]]; then
  fail "the checkout for the make target row is not a status 3 (got ${direct_status})" \
    "$(cat "${TEST_ROOT}/make-direct.log")"
fi
if [[ "$make_status" -eq 0 ]] ||
  ! grep -q "crate repository \`crates__demo-2.0.0\` has no row in Cargo.lock" "${TEST_ROOT}/make-status-3.log"; then
  fail "make verify-bazel-module-lock-inputs does not fail on a status 3, or does not show the gate's lines (exit ${make_status})" \
    "$(cat "${TEST_ROOT}/make-status-3.log")"
fi

# 24. scripts/pre-push-bazel-locks.sh closes every refusal of this gate with
#     a line of its own. It reads no status, so that line may claim nothing
#     that is false of one of the outcomes: not that the lock "no longer
#     matches the workspace files it recorded", and not that Bazel "fails
#     there instead" (both false of a status 3). The script runs four other
#     gates from the git top level and has no seam for a fixture, so this
#     row reads its text.
if grep -q "no longer matches the workspace files it recorded" "${REPO_ROOT}/scripts/pre-push-bazel-locks.sh" ||
  grep -q "it fails there instead" "${REPO_ROOT}/scripts/pre-push-bazel-locks.sh" ||
  ! grep -q "The module lock gate did not accept MODULE.bazel.lock; its lines are above." \
    "${REPO_ROOT}/scripts/pre-push-bazel-locks.sh"; then
  fail "scripts/pre-push-bazel-locks.sh closes a refusal of this gate with a claim that is false of some outcomes"
fi

# Status 1: what the gate cannot read. Each refusal has its own line and says
# what it needs; none ends in a traceback.

# 25. The four that end the run before anything is judged.
early_refusal() {
  local label="$1" lock="$2" module="$3" refusal="$4" cure="$5"
  status="$(run_checker "$lock" "${TEST_ROOT}/early-${label}.log" "$module")"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "${TEST_ROOT}/early-${label}.log" ||
    ! grep -qF "$refusal" "${TEST_ROOT}/early-${label}.log" ||
    ! grep -qF "$cure" "${TEST_ROOT}/early-${label}.log"; then
    fail "the refusal for ${label} does not exit 1 with its line and what it needs (exit ${status})" \
      "$(cat "${TEST_ROOT}/early-${label}.log")"
  fi
}
printf 'not a module lock\n' > "${TEST_ROOT}/not-json-MODULE.bazel.lock"
printf '{"moduleExtensions": {}}\n' > "${TEST_ROOT}/empty-MODULE.bazel.lock"
early_refusal "a missing module lock" "${TEST_ROOT}/no-such-MODULE.bazel.lock" "${REPO_ROOT}/MODULE.bazel" \
  "module lockfile is missing" "git restore MODULE.bazel.lock"
early_refusal "a module lock that is not JSON" "${TEST_ROOT}/not-json-MODULE.bazel.lock" "${REPO_ROOT}/MODULE.bazel" \
  "module lockfile is not valid JSON" "Put back a module lock that an evaluation wrote"
early_refusal "a module lock that records no input" "${TEST_ROOT}/empty-MODULE.bazel.lock" "${REPO_ROOT}/MODULE.bazel" \
  "records no main-repo file inputs" "Write the module lock anew: make buildbuddy-lock-update"
early_refusal "a missing MODULE.bazel" "${REPO_ROOT}/MODULE.bazel.lock" "${TEST_ROOT}/no-such-MODULE.bazel" \
  "module file is missing, so no crate repository was checked" "git restore MODULE.bazel"

# Cases 26 to 31 run the gate on a synthetic checkout: case 10's (settled:
# three files, each recorded as it is, one generated row), copied and then
# changed. `rerecord` writes the copy's module lock again so that it records
# the files as they then are (all three, or all but one named): that is how
# a file the gate cannot read stands ALONE, with no record out of step
# beside it.
run_checker_at() {
  local root="$1" output_path="$2"
  set +e
  "$PYTHON" "$CHECKER" "$root" >"$output_path" 2>&1
  local status=$?
  set -e
  printf '%s' "$status"
}
pair_root() {
  local label="$1"
  cp -R "${TEST_ROOT}/refresh-settled" "${TEST_ROOT}/pair-${label}"
  printf '%s' "${TEST_ROOT}/pair-${label}"
}
# pair_refused LABEL STATUS ROOT LINE...: the gate exits STATUS on ROOT,
# without a traceback, and prints every LINE.
pair_refused() {
  local label="$1" want="$2" root="$3"
  shift 3
  status="$(run_checker_at "$root" "${TEST_ROOT}/pair-${label}.log")"
  if [[ "$status" -ne "$want" ]] || grep -q "Traceback" "${TEST_ROOT}/pair-${label}.log"; then
    fail "${label}: the gate does not exit ${want} without a traceback (exit ${status})" \
      "$(cat "${TEST_ROOT}/pair-${label}.log")"
  fi
  local line
  for line in "$@"; do
    if ! grep -qF "$line" "${TEST_ROOT}/pair-${label}.log"; then
      fail "${label}: the gate does not print: ${line}" "$(cat "${TEST_ROOT}/pair-${label}.log")"
    fi
  done
}
# pair_silent_of LABEL LINE...: the last run for LABEL printed none of them.
pair_silent_of() {
  local label="$1"
  shift
  local line
  for line in "$@"; do
    if grep -qF "$line" "${TEST_ROOT}/pair-${label}.log"; then
      fail "${label}: the gate prints what was not judged: ${line}" "$(cat "${TEST_ROOT}/pair-${label}.log")"
    fi
  done
}
RERECORD="${TEST_ROOT}/rerecord.py"
cat > "$RERECORD" <<'PYEOF'
"""Record the three files of a synthetic checkout as they are, but for one left
out; with `--also PATH`, add a record of PATH (its backslash escapes are read,
so that a path can hold a character the shell cannot pass)."""

import hashlib
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
left_out = None
extra = None
if len(sys.argv) > 3 and sys.argv[2] == "--also":
    extra = sys.argv[3].encode("ascii").decode("unicode_escape")
elif len(sys.argv) > 2:
    left_out = sys.argv[2]
lock_path = root / "MODULE.bazel.lock"
lock = json.loads(lock_path.read_text(encoding="utf-8"))
general = lock["moduleExtensions"]["@@rules_rust+//crate_universe:extensions.bzl%crate"]["general"]
general["recordedInputs"] = [
    "FILE:@@//{} {}".format(path, hashlib.sha256((root / path).read_bytes()).hexdigest())
    for path in ("Cargo.toml", "Cargo.lock", "tools/bazel/meerkat_live_crates.Cargo.lock")
    if path != left_out
]
if extra is not None:
    general["recordedInputs"].append("FILE:@@//{} {}".format(extra, "0" * 64))
lock_path.write_text(json.dumps(lock, indent=2) + "\n", encoding="utf-8")
PYEOF
status="$(run_checker_at "${TEST_ROOT}/refresh-settled" "${TEST_ROOT}/pair-base.log")"
if [[ "$status" -ne 0 ]]; then
  fail "the settled checkout the synthetic cases start from is not accepted" "$(cat "${TEST_ROOT}/pair-base.log")"
fi

# 26. Two refusals together: status 4 whenever the module lock is judged not
#     to record the workspace as it is, whatever else is refused with it. A
#     file the gate cannot read beside a stale or missing record does not
#     lower the status, and is refused in its own lines.
root="$(pair_root markers)"
printf '<<<<<<< ours\n[workspace]\n=======\n[workspace]\n>>>>>>> theirs\n' >> "${root}/Cargo.toml"
pair_refused "Cargo.toml with conflict markers beside its stale record" 4 "$root" \
  "Cargo.toml: recorded " "the root manifest cannot be read as a workspace manifest (it is not TOML"
root="$(pair_root no-workspace)"
printf '[package]\nname = "demo"\n' > "${root}/Cargo.toml"
pair_refused "Cargo.toml without a workspace table beside its stale record" 4 "$root" \
  "Cargo.toml: recorded " "the root manifest cannot be read as a workspace manifest (it has no [workspace] table)"
root="$(pair_root gone)"
rm "${root}/Cargo.toml"
pair_refused "Cargo.toml gone, recorded" 4 "$root" \
  "Cargo.toml: recorded as an extension input but no longer exists" \
  "the root manifest cannot be read as a workspace manifest (it does not exist)"
root="$(pair_root gone-unrecorded)"
rm "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root" Cargo.toml
pair_refused "Cargo.toml gone, not recorded" 4 "$root" \
  "Cargo.toml: workspace file is not recorded as an extension input" \
  "the root manifest cannot be read as a workspace manifest (it does not exist)"
#     A record of a file under a path one part of which is a file names a
#     file that does not exist.
root="$(pair_root under-a-file)"
"$PYTHON" "$RERECORD" "$root" --also 'Cargo.lock/inner.toml'
pair_refused "a recorded input under a path one part of which is a file" 4 "$root" \
  "Cargo.lock/inner.toml: recorded as an extension input but no longer exists"
root="$(pair_root module-and-stale)"
rm "${root}/MODULE.bazel"
printf '\n' >> "${root}/Cargo.lock"
pair_refused "a missing MODULE.bazel beside a stale Cargo.lock" 4 "$root" \
  "Cargo.lock: recorded " "module file is missing, so no crate repository was checked"
root="$(pair_root module-and-unrecorded)"
mkdir -p "${root}/crates/extra"
printf '[package]\nname = "extra"\n' > "${root}/crates/extra/Cargo.toml"
printf '[workspace]\nmembers = ["crates/extra"]\n' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
rm "${root}/MODULE.bazel"
pair_refused "a missing MODULE.bazel beside an unrecorded member manifest" 4 "$root" \
  "crates/extra/Cargo.toml: workspace file is not recorded as an extension input" \
  "module file is missing, so no crate repository was checked"
#     A member found through a wildcard other than `*` has to be recorded
#     like any other: `?` and `[` make a pattern too.
root="$(pair_root member-by-one-character)"
mkdir -p "${root}/crates/extra"
printf '[package]\nname = "extra"\n' > "${root}/crates/extra/Cargo.toml"
printf '[workspace]\nmembers = ["crates/extr?"]\n' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "a member that a one-character wildcard matches and the lock does not record" 4 "$root" \
  "crates/extra/Cargo.toml: workspace file is not recorded as an extension input"

# 27. The same files alone, every record matching: status 1. A file that is
#     missing is told to be restored; one that is there and cannot be read
#     is not.
root="$(pair_root module-only)"
rm "${root}/MODULE.bazel"
pair_refused "a missing MODULE.bazel alone" 1 "$root" \
  "module file is missing, so no crate repository was checked" "git restore MODULE.bazel"
root="$(pair_root module-not-text)"
printf '\377\376\000\001' > "${root}/MODULE.bazel"
pair_refused "a MODULE.bazel that is not UTF-8 text" 1 "$root" \
  "module file cannot be read as text (it is not UTF-8), so no crate repository was checked"
pair_silent_of "a MODULE.bazel that is not UTF-8 text" "git restore"
root="$(pair_root module-directory)"
rm "${root}/MODULE.bazel"
mkdir "${root}/MODULE.bazel"
pair_refused "a MODULE.bazel that is a directory" 1 "$root" \
  "module file cannot be read as text (" "so no crate repository was checked"
pair_silent_of "a MODULE.bazel that is a directory" "git restore"
root="$(pair_root markers-alone)"
printf '<<<<<<< ours\n[workspace]\n=======\n[workspace]\n>>>>>>> theirs\n' >> "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "Cargo.toml with conflict markers, alone" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (it is not TOML"
root="$(pair_root no-workspace-alone)"
printf '[package]\nname = "demo"\n' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "Cargo.toml without a workspace table, alone" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (it has no [workspace] table)"
root="$(pair_root members-string)"
printf '[workspace]\nmembers = "crates/demo"\n' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "workspace.members written as one string, alone" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (\`workspace.members\` is not a list of strings)"
root="$(pair_root members-absolute)"
printf '[workspace]\nmembers = ["/nowhere/*"]\n' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "a member pattern that is not relative, alone" 1 "$root" \
  "the members of the workspace cannot be found (the member pattern '/nowhere/*' is not relative)"
#     A member pattern is read with one wildcard part, its last. One with a
#     wildcard in an earlier part, or with `**`, is matched through
#     directories that no handler reads: it is refused, not matched in part.
member_pattern_refused() {
  local label="$1" pattern="$2"
  root="$(pair_root "members-${label}")"
  printf '[workspace]\nmembers = ["%s"]\n' "$pattern" > "${root}/Cargo.toml"
  "$PYTHON" "$RERECORD" "$root"
  pair_refused "a member pattern with ${label}, alone" 1 "$root" \
    "the members of the workspace cannot be found (the member pattern '${pattern}' has a wildcard before its last part, or \`**\`"
}
member_pattern_refused "two wildcard parts" 'crates/*/sub/*'
member_pattern_refused "a one-character wildcard before its last part" 'cr?tes/*'
member_pattern_refused "a recursive wildcard" 'crates/**'
root="$(pair_root lock-directory)"
rm "${root}/MODULE.bazel.lock"
mkdir "${root}/MODULE.bazel.lock"
pair_refused "a module lock that is a directory" 1 "$root" \
  "module lockfile cannot be read" "It has to be a file this check can read"
pair_silent_of "a module lock that is a directory" "git restore"

# 28. A recorded input that is there and cannot be read was not judged: it is
#     not called out of date and gets no advice to refresh. Status 1. (A
#     recorded input that is not there WAS judged: case 26, status 4.) A
#     directory in the file's place is the form every host can make.
root="$(pair_root lockfile-directory)"
rm "${root}/Cargo.lock"
mkdir "${root}/Cargo.lock"
pair_refused "a recorded Cargo.lock that is a directory" 1 "$root" \
  "Cargo.lock: recorded as an extension input, and it cannot be read" \
  "so whether its record matches it was not judged" \
  "Cargo.lock: Cargo lockfile of crate repository \`crates\` cannot be read"
pair_silent_of "a recorded Cargo.lock that is a directory" "is out of date" "Refresh with"
root="$(pair_root manifest-directory)"
rm "${root}/Cargo.toml"
mkdir "${root}/Cargo.toml"
pair_refused "a recorded root Cargo.toml that is a directory" 1 "$root" \
  "Cargo.toml: recorded as an extension input, and it cannot be read" \
  "the root manifest cannot be read as a workspace manifest (it cannot be read"
pair_silent_of "a recorded root Cargo.toml that is a directory" "is out of date" "Refresh with"
#     Beside a row that its lockfile does not hold: the row is named, and
#     nothing is said that needs every recorded input to match (that Bazel
#     takes the lock as it stands, that a module lock has to be put back).
root="$(pair_root unread-input-and-row)"
printf 'version = 4\n\n[[package]]\nname = "demo"\nversion = "3.0.0"\n' > "${root}/Cargo.lock"
"$PYTHON" "$RERECORD" "$root" --also 'tools'
pair_refused "a recorded input that cannot be read beside a row its lockfile does not hold" 1 "$root" \
  "tools: recorded as an extension input, and it cannot be read" \
  "crate repository \`crates__demo-1.0.0-build.1\` has no row in Cargo.lock" \
  "Something else is refused with them" "What would put these rows right was not judged"
pair_silent_of "a recorded input that cannot be read beside a row its lockfile does not hold" \
  "Every workspace file the module lock records matches" "git restore" "is out of date" "Refresh with"

# 29. A Cargo lockfile that is TOML and whose `package` is no array of
#     tables cannot be read as one: status 1, whatever that value is. An
#     empty string and an empty table hold no row, and still the generated
#     rows are not called foreign (that would be status 3): they were not
#     judged.
package_form() {
  local label="$1" content="$2"
  root="$(pair_root "package-${label}")"
  printf 'version = 4\n%s\n' "$content" > "${root}/Cargo.lock"
  "$PYTHON" "$RERECORD" "$root"
  pair_refused "a Cargo lockfile whose package is ${label}" 1 "$root" \
    "Cargo.lock: Cargo lockfile of crate repository \`crates\` cannot be read: \`package\` is not an array of tables" \
    "so its generated rows were not checked"
  pair_silent_of "a Cargo lockfile whose package is ${label}" \
    "generates rows that the Cargo lockfiles do not account for" "has no row in Cargo.lock"
}
package_form "a string" 'package = "demo"'
package_form "an empty string" 'package = ""'
package_form "an empty table" '[package]'
package_form "an array of strings" 'package = ["demo"]'
#     A lockfile with no `package` at all is a lockfile with no row: its
#     generated rows ARE judged, and are foreign (status 3).
root="$(pair_root package-absent)"
printf 'version = 4\n' > "${root}/Cargo.lock"
"$PYTHON" "$RERECORD" "$root"
pair_refused "a Cargo lockfile with no package" 3 "$root" \
  "crate repository \`crates__demo-1.0.0-build.1\` has no row in Cargo.lock"

# 30. A name that cannot be a path. A recorded input with a NUL character,
#     or with a character no file name can hold (half of a surrogate pair,
#     which JSON can write), is a module lock that cannot be read. A Cargo
#     lockfile that MODULE.bazel names with a NUL character is one that
#     cannot be read, and that the module lock does not record (status 4).
root="$(pair_root nul-path)"
"$PYTHON" "$RERECORD" "$root" --also 'crates/de\x00mo/Cargo.toml'
pair_refused "a recorded path with a NUL character" 1 "$root" \
  "cannot be read as a module lock" "cannot be a path (it holds a NUL character)"
root="$(pair_root surrogate-path)"
"$PYTHON" "$RERECORD" "$root" --also 'crates/\ud800/Cargo.toml'
pair_refused "a recorded path with half of a surrogate pair" 1 "$root" \
  "cannot be read as a module lock" "cannot be a path (it holds a character that a file name cannot hold)"
root="$(pair_root nul-label)"
printf 'crate.from_cargo(\n    name = "crates",\n    cargo_lockfile = "//:Cargo\000.lock",\n)\ncrate.from_specs(\n    name = "meerkat_live_crates",\n    cargo_lockfile = "//tools/bazel:meerkat_live_crates.Cargo.lock",\n)\n' \
  > "${root}/MODULE.bazel"
pair_refused "a Cargo lockfile named with a NUL character" 4 "$root" \
  "Cargo lockfile of crate repository \`crates\` is not recorded as an extension input" \
  "Cargo lockfile of crate repository \`crates\` cannot be read: embedded null byte"

# 31. A directory that may not be listed or searched, and a file that may not
#     be read. The user that owns a file may still be refused by its mode;
#     root is not, so these three are left out when the test runs as root.
if [[ "$(id -u)" -eq 0 ]]; then
  echo "bazel module lock gate contract: case 31 (modes that refuse the owner) not run as root"
else
  root="$(pair_root member-unsearchable)"
  mkdir -p "${root}/crates/extra"
  printf '[package]\nname = "extra"\n' > "${root}/crates/extra/Cargo.toml"
  printf '[workspace]\nmembers = ["crates/*"]\n' > "${root}/Cargo.toml"
  "$PYTHON" "$RERECORD" "$root"
  chmod 000 "${root}/crates/extra"
  status="$(run_checker_at "$root" "${TEST_ROOT}/pair-member-unsearchable.log")"
  chmod 755 "${root}/crates/extra"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "${TEST_ROOT}/pair-member-unsearchable.log" ||
    ! grep -qF "the members of the workspace cannot be found (the member directory 'crates/extra' cannot be searched" \
      "${TEST_ROOT}/pair-member-unsearchable.log"; then
    fail "a member directory that may not be searched is not refused with its line (exit ${status})" \
      "$(cat "${TEST_ROOT}/pair-member-unsearchable.log")"
  fi
  chmod 000 "${root}/crates"
  status="$(run_checker_at "$root" "${TEST_ROOT}/pair-members-unlistable.log")"
  chmod 755 "${root}/crates"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "${TEST_ROOT}/pair-members-unlistable.log" ||
    ! grep -qF "the members of the workspace cannot be found (the directory that the member pattern 'crates/*' names cannot be listed" \
      "${TEST_ROOT}/pair-members-unlistable.log"; then
    fail "a directory of members that may not be listed is not refused with its line (exit ${status})" \
      "$(cat "${TEST_ROOT}/pair-members-unlistable.log")"
  fi
  root="$(pair_root input-unreadable)"
  chmod 000 "${root}/tools/bazel/meerkat_live_crates.Cargo.lock"
  status="$(run_checker_at "$root" "${TEST_ROOT}/pair-input-unreadable.log")"
  chmod 644 "${root}/tools/bazel/meerkat_live_crates.Cargo.lock"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "${TEST_ROOT}/pair-input-unreadable.log" ||
    ! grep -qF "meerkat_live_crates.Cargo.lock: recorded as an extension input, and it cannot be read" \
      "${TEST_ROOT}/pair-input-unreadable.log" ||
    grep -q "is out of date" "${TEST_ROOT}/pair-input-unreadable.log" ||
    grep -q "Refresh with" "${TEST_ROOT}/pair-input-unreadable.log"; then
    fail "a recorded input that may not be read is not refused as unread, or is called out of date (exit ${status})" \
      "$(cat "${TEST_ROOT}/pair-input-unreadable.log")"
  fi
fi

# 32. Every text file is read as UTF-8, whatever the locale. Python can be
#     told to treat a read of text that names no encoding as an error. Run
#     so on the committed tree, the gate reads each text file it ever reads
#     (the module lock, the root manifest, MODULE.bazel, both Cargo
#     lockfiles) and has to accept. (A reader that left the encoding to the
#     host would, in a one-byte locale, take case 27's MODULE.bazel that is
#     not UTF-8 as text, and refuse it by another line.)
set +e
"$PYTHON" -X warn_default_encoding -W error::EncodingWarning "$CHECKER" "$REPO_ROOT" \
  >"${TEST_ROOT}/encoding.log" 2>&1
encoding_status=$?
set -e
if [[ "$encoding_status" -ne 0 ]]; then
  fail "the gate leaves the encoding of a text file to the host, or does not accept the committed tree (exit ${encoding_status})" \
    "$(cat "${TEST_ROOT}/encoding.log")"
fi

# No row may pass because the gate did not look at it. Each form below is
# made here from the committed module lock.
SHAPE_MUTATOR="${TEST_ROOT}/mutate_lock_shape.py"
cat > "$SHAPE_MUTATOR" <<'PYEOF'
"""Write a copy of a module lock in one of the forms the gate must judge.

Prints the name of the row it added or changed, where there is one.
"""

import copy
import json
import pathlib
import sys

source, destination, mode = sys.argv[1:4]
text = pathlib.Path(source).read_text(encoding="utf-8")
lock = json.loads(text)
ARCHIVE_RULE = "@@bazel_tools//tools/build_defs/repo:http.bzl%http_archive"
extension_id = next(
    key for key in lock["moduleExtensions"] if key.endswith("//crate_universe:extensions.bzl%crate")
)
extension = lock["moduleExtensions"][extension_id]
general = extension["general"]
specs = general["generatedRepoSpecs"]
row = next(name for name in sorted(specs) if name.startswith("meerkat_live_crates__"))
named = ""

if mode == "orphan":
    # A row under no hub of its scope.
    named = "stray_crate-1.0.0"
    specs[named] = {"repoRuleId": ARCHIVE_RULE, "attributes": {"sha256": "0" * 64}}
elif mode == "second-scope-foreign":
    # A second scope that holds a row of the first under the same name with
    # another checksum, written BEFORE the intact scope, so that a reader
    # keeping the later row of that name sees nothing.
    named = row
    second = {name: spec for name, spec in specs.items() if "__" not in name}
    second[named] = copy.deepcopy(specs[row])
    second[named]["attributes"]["sha256"] = "0" * 64
    lock["moduleExtensions"][extension_id] = {
        "os:linux": {
            "recordedInputs": list(general["recordedInputs"]),
            "generatedRepoSpecs": second,
        },
        "general": general,
    }
elif mode == "second-scope-stale":
    # A second record of Cargo.lock with another digest, written BEFORE the
    # right one, so that a reader keeping the later record sees nothing.
    stale = [
        "FILE:@@//Cargo.lock " + "0" * 64 if entry.startswith("FILE:@@//Cargo.lock ") else entry
        for entry in general["recordedInputs"]
    ]
    lock["moduleExtensions"][extension_id] = {"os:linux": {"recordedInputs": stale}, "general": general}
elif mode == "duplicate-key":
    # The row written twice in one object, the foreign one first: a JSON
    # reader that keeps the later value never sees it.
    named = row
    marker = f'"{row}": {{'
    if text.count(marker) != 1:
        raise SystemExit(f"cannot place a duplicate of {row}")
    foreign = json.dumps({"repoRuleId": ARCHIVE_RULE, "attributes": {"sha256": "0" * 64}})
    pathlib.Path(destination).write_text(
        text.replace(marker, f'"{row}": {foreign},\n          {marker}'), encoding="utf-8"
    )
    print(named)
    raise SystemExit(0)
elif mode == "shape-top-list":
    lock = [lock]
elif mode == "shape-extensions-list":
    lock["moduleExtensions"] = [extension]
elif mode == "shape-extension-list":
    lock["moduleExtensions"][extension_id] = [general]
elif mode == "shape-scope-string":
    extension["os:linux"] = "general"
elif mode == "shape-specs-list":
    general["generatedRepoSpecs"] = list(specs)
elif mode == "shape-spec-string":
    named = row
    specs[row] = "http_archive"
elif mode == "shape-rule-number":
    named = row
    specs[row]["repoRuleId"] = 0
elif mode == "shape-attributes-list":
    named = row
    specs[row]["attributes"] = ["sha256"]
elif mode == "shape-sha-number":
    named = row
    specs[row]["attributes"]["sha256"] = 0
elif mode == "shape-inputs-string":
    general["recordedInputs"] = "FILE:@@//Cargo.lock"
elif mode in ("other-extension-sha-number", "other-extension-attributes-list"):
    # A repository of another extension, whose rule takes a `sha256` that is
    # no string, or whose `attributes` is no object. This gate reads no row
    # of that extension.
    named = "other_repository"
    attributes = {"sha256": 0} if mode == "other-extension-sha-number" else ["sha256"]
    lock["moduleExtensions"]["@@other+//:extensions.bzl%other"] = {
        "general": {
            "generatedRepoSpecs": {
                named: {"repoRuleId": "@@other+//:rules.bzl%thing", "attributes": attributes}
            }
        }
    }
elif mode == "second-extension-row":
    # A second extension that records the same hub and, in the same scope, a
    # row of the same name that states no checksum.
    named = row
    hub_rule = specs["meerkat_live_crates"]["repoRuleId"]
    lock["moduleExtensions"]["@@other+//:extensions.bzl%other"] = {
        "general": {
            "generatedRepoSpecs": {
                "meerkat_live_crates": {"repoRuleId": hub_rule},
                named: {"repoRuleId": ARCHIVE_RULE, "attributes": {}},
            }
        }
    }
else:
    raise SystemExit(f"no such form: {mode}")
pathlib.Path(destination).write_text(json.dumps(lock, indent=2), encoding="utf-8")
print(named)
PYEOF

# 33. A generated row under no crate repository of its scope: there is no
#     lockfile to hold it to. With every recorded input matching it is a
#     foreign row: status 3.
orphan_lock="${TEST_ROOT}/orphan-MODULE.bazel.lock"
named="$("$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$orphan_lock" orphan)"
status="$(run_checker "$orphan_lock" "${TEST_ROOT}/orphan.log")"
if ! grep -q "generated repository \`${named}\` is under no crate repository its scope records" \
  "${TEST_ROOT}/orphan.log"; then
  fail "the failure for a row under no crate repository does not name the row" \
    "$(cat "${TEST_ROOT}/orphan.log")"
fi
if [[ "$status" -ne 3 ]]; then
  fail "a row under no crate repository, with every recorded input matching, does not exit 3 (got ${status})"
fi
#     The same row beside a MODULE.bazel that is missing: status 1, the row
#     named, and none of status 3's lines, which hold only where every part
#     of the check was made (no crate repository was checked here).
status="$(run_checker "$orphan_lock" "${TEST_ROOT}/orphan-no-module.log" "${TEST_ROOT}/no-such-MODULE.bazel")"
if [[ "$status" -ne 1 ]] ||
  ! grep -q "generated repository \`${named}\` is under no crate repository its scope records" "${TEST_ROOT}/orphan-no-module.log" ||
  ! grep -q "module file is missing, so no crate repository was checked" "${TEST_ROOT}/orphan-no-module.log" ||
  ! grep -q "What would put these rows right was not judged" "${TEST_ROOT}/orphan-no-module.log" ||
  grep -q "Every workspace file the module lock records matches" "${TEST_ROOT}/orphan-no-module.log" ||
  grep -q "Bazel takes this module lock as it stands" "${TEST_ROOT}/orphan-no-module.log" ||
  grep -q "git restore --source" "${TEST_ROOT}/orphan-no-module.log"; then
  fail "a foreign row beside a MODULE.bazel that was not read is given lines that were not judged (exit ${status})" \
    "$(cat "${TEST_ROOT}/orphan-no-module.log")"
fi

# 34. The same name in two scopes. The committed module lock holds one scope
#     per extension, `general`; that an extension can have more, one per
#     operating system or architecture, is Bazel's lockfile format. So each
#     scope is read on its own: a row of the second scope (made here, named
#     `os:linux`) that its lockfile does not hold is refused though the row
#     of that name in the first scope is intact.
second_scope_lock="${TEST_ROOT}/second-scope-MODULE.bazel.lock"
named="$("$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$second_scope_lock" second-scope-foreign)"
status="$(run_checker "$second_scope_lock" "${TEST_ROOT}/second-scope.log")"
if [[ "$status" -ne 3 ]]; then
  fail "a foreign row in a second scope, under a name the first scope holds intact, does not exit 3 (got ${status})" \
    "the row: ${named}"
fi
if ! grep -q "crate repository \`${named}\`: sha256 000000000000 is not the checksum ${LIVE_LOCK} holds" \
  "${TEST_ROOT}/second-scope.log" ||
  ! grep -q "(scope \`os:linux\`)" "${TEST_ROOT}/second-scope.log"; then
  fail "the failure for a foreign row in a second scope does not name the row and its scope" \
    "$(cat "${TEST_ROOT}/second-scope.log")"
fi

# 35. A file recorded twice with two digests, the stale record first: each
#     record is held to the file, the later one does not stand in for it.
second_record_lock="${TEST_ROOT}/second-record-MODULE.bazel.lock"
"$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$second_record_lock" second-scope-stale >/dev/null
status="$(run_checker "$second_record_lock" "${TEST_ROOT}/second-record.log")"
if [[ "$status" -ne 4 ]]; then
  fail "a stale record of Cargo.lock beside a matching one does not exit 4 (got ${status})"
fi
if ! grep -q "Cargo.lock: recorded 000000000000, on disk" "${TEST_ROOT}/second-record.log"; then
  fail "the failure for a second, stale record does not name the file and both digests" \
    "$(cat "${TEST_ROOT}/second-record.log")"
fi

# 36. A key written twice in one object, the foreign row first.
duplicate_lock="${TEST_ROOT}/duplicate-MODULE.bazel.lock"
named="$("$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$duplicate_lock" duplicate-key)"
status="$(run_checker "$duplicate_lock" "${TEST_ROOT}/duplicate.log")"
if [[ "$status" -ne 1 ]]; then
  fail "a module lock with a row written twice in one object does not exit 1 (got ${status})" "the row: ${named}"
fi
if ! grep -q "cannot be read as a module lock: JSON key '${named}' is written twice in one object" \
  "${TEST_ROOT}/duplicate.log"; then
  fail "the duplicate-key failure does not name the key" "$(cat "${TEST_ROOT}/duplicate.log")"
fi

# 37. Valid JSON of another shape is a refusal with a message, never a
#     traceback and never a row skipped. Each shape has to be refused where
#     it is: the message names the place, so a shape caught by the wrong
#     branch does not pass, and no branch is without its shape. For a shape
#     of one row the mutator prints the row, and the place begins with it.
for expected in \
  'top-list=the top level is not a JSON object' \
  'extensions-list=`moduleExtensions` is not a JSON object' \
  "extension-list=extensions.bzl%crate' is not a JSON object" \
  "scope-string=scope 'os:linux' is not a JSON object" \
  "specs-list=scope 'general': \`generatedRepoSpecs\` is not a JSON object" \
  'spec-string= is not a JSON object' \
  'rule-number=: `repoRuleId` is not a string' \
  'attributes-list=: `attributes` is not a JSON object' \
  'sha-number=: `sha256` is not a string' \
  "inputs-string=scope 'general': \`recordedInputs\` is neither a list nor an object"; do
  shape="${expected%%=*}"
  place="${expected#*=}"
  shape_lock="${TEST_ROOT}/shape-${shape}-MODULE.bazel.lock"
  named="$("$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$shape_lock" "shape-${shape}")"
  if [[ -n "$named" ]]; then
    place="generated repository '${named}'${place}"
  fi
  status="$(run_checker "$shape_lock" "${TEST_ROOT}/shape-${shape}.log")"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "${TEST_ROOT}/shape-${shape}.log" ||
    ! grep -q "cannot be read as a module lock: " "${TEST_ROOT}/shape-${shape}.log"; then
    fail "valid JSON of another shape (${shape}) is not refused with a message (exit ${status})" \
      "$(cat "${TEST_ROOT}/shape-${shape}.log")"
  fi
  if ! grep -qF "$place" "${TEST_ROOT}/shape-${shape}.log"; then
    fail "the refusal of the shape ${shape} does not name its place (${place})" \
      "$(cat "${TEST_ROOT}/shape-${shape}.log")"
  fi
done

# 38. The shape rules reach only what this gate reads. A repository of
#     another extension whose rule takes a `sha256` that is no string, or
#     whose `attributes` is no object, is that extension's business: the
#     module lock is accepted.
for form in sha-number attributes-list; do
  other_extension_lock="${TEST_ROOT}/other-extension-${form}-MODULE.bazel.lock"
  "$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$other_extension_lock" "other-extension-${form}" >/dev/null
  status="$(run_checker "$other_extension_lock" "${TEST_ROOT}/other-extension-${form}.log")"
  if [[ "$status" -ne 0 ]]; then
    fail "a module lock was refused for an attribute (${form}) of a repository this gate does not read (exit ${status})" \
      "$(cat "${TEST_ROOT}/other-extension-${form}.log")"
  fi
done

# 39. Two rows that differ only in that one states no checksum (a second
#     extension recording the same hub, scope and row name) are read without
#     a traceback: the row without a checksum is held to its lockfile by
#     name, as every row is where one side states none.
second_extension_lock="${TEST_ROOT}/second-extension-MODULE.bazel.lock"
"$PYTHON" "$SHAPE_MUTATOR" "${REPO_ROOT}/MODULE.bazel.lock" "$second_extension_lock" second-extension-row >/dev/null
status="$(run_checker "$second_extension_lock" "${TEST_ROOT}/second-extension.log")"
if grep -q "Traceback" "${TEST_ROOT}/second-extension.log"; then
  fail "two rows that differ only in a missing checksum end in a traceback" \
    "$(cat "${TEST_ROOT}/second-extension.log")"
fi
if [[ "$status" -ne 0 ]]; then
  fail "a row that states no checksum and is a row of its lockfile by name was refused (exit ${status})" \
    "$(cat "${TEST_ROOT}/second-extension.log")"
fi

# 40. A file that its parser does not read through is a refusal with its
#     line, not a traceback: one nested deeper than the parser reads, or one
#     holding a number the parser does not convert (Python's JSON and TOML
#     parsers raise errors of other kinds than a syntax error for these). In
#     case 10's checkout, each file recorded as it is so that it stands
#     alone: status 1. Each line says in the gate's own words which of the
#     two it is, and ends with the parser's words. A file that is well
#     formed is not called "not TOML" or "not valid JSON".
UNPARSED="${TEST_ROOT}/write_unparsed.py"
cat > "$UNPARSED" <<'PYEOF'
"""Write a file that is well formed and that a parser does not read through:
`deep` nests arrays 100000 deep, `number` writes an integer of 5000 digits.
For `json` the value is one more member of an otherwise empty module lock;
for `toml` it is the value of the key `package`."""

import pathlib
import sys

path, form, kind = sys.argv[1:4]
value = "[" * 100000 + "]" * 100000 if kind == "deep" else "1" * 5000
if form == "json":
    text = '{"moduleExtensions": {}, "extra": ' + value + "}\n"
else:
    text = "package = " + value + "\n"
pathlib.Path(path).write_text(text, encoding="utf-8")
PYEOF
TOO_DEEP="it is nested deeper than this check's parser reads"
root="$(pair_root deep-lock)"
"$PYTHON" "$UNPARSED" "${root}/MODULE.bazel.lock" json deep
pair_refused "a module lock nested deeper than the parser reads" 1 "$root" \
  "MODULE.bazel.lock: cannot be read as a module lock: ${TOO_DEEP}"
root="$(pair_root number-lock)"
"$PYTHON" "$UNPARSED" "${root}/MODULE.bazel.lock" json number
pair_refused "a module lock with a number of 5000 digits" 1 "$root" \
  "MODULE.bazel.lock: cannot be read as a module lock: it holds a value the JSON parser does not convert ("
pair_silent_of "a module lock with a number of 5000 digits" "is not valid JSON"
root="$(pair_root deep-manifest)"
"$PYTHON" "$UNPARSED" "${root}/Cargo.toml" toml deep
"$PYTHON" "$RERECORD" "$root"
pair_refused "a root manifest nested deeper than the parser reads" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (${TOO_DEEP})"
root="$(pair_root number-manifest)"
"$PYTHON" "$UNPARSED" "${root}/Cargo.toml" toml number
"$PYTHON" "$RERECORD" "$root"
pair_refused "a root manifest with a number of 5000 digits" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (it holds a value the TOML parser does not convert ("
pair_silent_of "a root manifest with a number of 5000 digits" "it is not TOML" "conflict markers"
root="$(pair_root deep-lockfile)"
"$PYTHON" "$UNPARSED" "${root}/Cargo.lock" toml deep
"$PYTHON" "$RERECORD" "$root"
pair_refused "a Cargo lockfile nested deeper than the parser reads" 1 "$root" \
  "Cargo.lock: Cargo lockfile of crate repository \`crates\` cannot be read: ${TOO_DEEP}"
root="$(pair_root number-lockfile)"
"$PYTHON" "$UNPARSED" "${root}/Cargo.lock" toml number
"$PYTHON" "$RERECORD" "$root"
pair_refused "a Cargo lockfile with a number of 5000 digits" 1 "$root" \
  "Cargo.lock: Cargo lockfile of crate repository \`crates\` cannot be read: it holds a value the TOML parser does not convert ("
#     A root manifest that is not UTF-8 is called that, and not "not TOML".
root="$(pair_root manifest-not-text)"
printf '\377\376\000\001' > "${root}/Cargo.toml"
"$PYTHON" "$RERECORD" "$root"
pair_refused "a root manifest that is not UTF-8 text" 1 "$root" \
  "the root manifest cannot be read as a workspace manifest (it is not UTF-8 text: "
pair_silent_of "a root manifest that is not UTF-8 text" "it is not TOML" "conflict markers"
#     So is a module lock that is not UTF-8, and not "not valid JSON".
root="$(pair_root lock-not-text)"
printf '\377\376\000\001' > "${root}/MODULE.bazel.lock"
pair_refused "a module lock that is not UTF-8 text" 1 "$root" \
  "MODULE.bazel.lock: module lockfile is not UTF-8 text: " \
  "Nothing else was checked. Put back a module lock that an evaluation wrote"
pair_silent_of "a module lock that is not UTF-8 text" "is not valid JSON"

# 41. The accepted line names the module lock's path. A character of the
#     path that the output's encoding cannot write is printed as an escape;
#     the line is not lost to an error. The checkout's directory has a name
#     that is not ASCII, and Python's output is set to ASCII.
root="$(pair_root $'caf\303\251')"
set +e
PYTHONIOENCODING=ascii "$PYTHON" "$CHECKER" "$root" >"${TEST_ROOT}/ascii-output.log" 2>&1
ascii_status=$?
set -e
if [[ "$ascii_status" -ne 0 ]] || grep -q "Traceback" "${TEST_ROOT}/ascii-output.log" ||
  ! grep -q "3 recorded workspace inputs match on-disk content" "${TEST_ROOT}/ascii-output.log"; then
  fail "the accepted line is lost when the output cannot write a character of the path (exit ${ascii_status})" \
    "$(cat "${TEST_ROOT}/ascii-output.log")"
fi

# 42. Under status 4, what the refresh does for a row the lockfiles do not
#     account for is said only of a row in a `general` scope one of whose OWN
#     recorded inputs does not match the tree (list A; case 19 holds it). An
#     input that another extension records, or another scope of the same
#     extension, says nothing of the row's scope; and of a scope that is not
#     `general` the gate does not know whether a refresh evaluates it. Those
#     rows are list B, "was not judged".
SCOPE_MUTATOR="${TEST_ROOT}/mutate_lock_scopes.py"
cat > "$SCOPE_MUTATOR" <<'PYEOF'
"""Write a copy of a module lock with a record or a scope added.

  other-extension-stale  another extension records Cargo.lock with a digest
                         that is not the file's.
  other-scope-stale      a second scope of the crate extension, `os:linux`,
                         records Cargo.lock with such a digest and generates
                         nothing.
  platform-scope-rows    `os:linux` records what `general` records, but
                         Cargo.lock with such a digest, and generates the
                         crate repositories and one row renamed to a version
                         no lockfile holds.
  both-lists             `general` gets such a record of Cargo.lock, and
                         `os:linux`, every record matching, generates one
                         renamed row.

Prints the row it made, where it made one."""

import copy
import json
import pathlib
import sys

source, destination, mode = sys.argv[1:4]
lock = json.loads(pathlib.Path(source).read_text(encoding="utf-8"))
extension_id = next(
    key for key in lock["moduleExtensions"] if key.endswith("//crate_universe:extensions.bzl%crate")
)
extension = lock["moduleExtensions"][extension_id]
general = extension["general"]
specs = general["generatedRepoSpecs"]
STALE = "FILE:@@//Cargo.lock " + "0" * 64


def with_stale_record(inputs):
    return [STALE if entry.startswith("FILE:@@//Cargo.lock ") else entry for entry in inputs]


def second_scope_specs(version):
    """The crate repositories of `general`, and one of its rows under another version."""
    second = {
        name: spec
        for name, spec in specs.items()
        if spec.get("repoRuleId", "").endswith("%_generate_repo")
    }
    row = next(
        name
        for name in sorted(specs)
        if name.startswith("crates__") and not name.endswith(("-999.0.0", "-998.0.0"))
    )
    renamed = row.rsplit("-", 1)[0] + "-" + version
    second[renamed] = copy.deepcopy(specs[row])
    return second, renamed


named = ""
if mode == "other-extension-stale":
    lock["moduleExtensions"]["@@other+//:extensions.bzl%other"] = {"general": {"recordedInputs": [STALE]}}
elif mode == "other-scope-stale":
    extension["os:linux"] = {"recordedInputs": [STALE]}
elif mode == "platform-scope-rows":
    second, named = second_scope_specs("999.0.0")
    extension["os:linux"] = {
        "recordedInputs": with_stale_record(general["recordedInputs"]),
        "generatedRepoSpecs": second,
    }
elif mode == "both-lists":
    second, named = second_scope_specs("998.0.0")
    extension["os:linux"] = {
        "recordedInputs": list(general["recordedInputs"]),
        "generatedRepoSpecs": second,
    }
    general["recordedInputs"] = with_stale_record(general["recordedInputs"])
else:
    raise SystemExit(f"no such form: {mode}")
pathlib.Path(destination).write_text(json.dumps(lock, indent=2), encoding="utf-8")
print(named)
PYEOF
# rows_unjudged LABEL SOURCE MODE: the lock made from SOURCE in MODE exits 4
# with its rows in list B alone.
rows_unjudged() {
  local label="$1" source="$2" mode="$3"
  local made="${TEST_ROOT}/scopes-${mode}-MODULE.bazel.lock" log="${TEST_ROOT}/scopes-${mode}.log"
  "$PYTHON" "$SCOPE_MUTATOR" "$source" "$made" "$mode" >/dev/null
  status="$(run_checker "$made" "$log")"
  if [[ "$status" -ne 4 ]] || ! grep -q "Cargo.lock: recorded 000000000000, on disk" "$log" ||
    grep -q "(list A)" "$log" || grep -q "For list A" "$log"; then
    fail "${label}: the gate does not exit 4 with the stale record named, or says of the row what it judged of another scope (exit ${status})" \
      "$(cat "$log")"
  fi
  holds_lines "$label" "$log" <<'EOF'
It also generates rows that the Cargo lockfiles do not account for (list B):
For list B: whether the refresh evaluates the extension of these rows' scope, and with
it writes them anew, was not judged. No input that their scope itself records was found
to differ, or their scope is not `general` and which scopes a refresh evaluates is not
known to this check.
The refresh ends with this check, which refuses rows that are still there.
EOF
}
rows_unjudged "a stale input that only another extension records, beside a row" "$foreign_main" other-extension-stale
rows_unjudged "a stale input that only another scope records, beside a row" "$foreign_main" other-scope-stale
rows_unjudged "a row in a scope of one platform whose own record is stale" "${REPO_ROOT}/MODULE.bazel.lock" platform-scope-rows
#     Rows of both kinds in one lock: each in its list, each list with its
#     line.
both_lists="${TEST_ROOT}/scopes-both-lists-MODULE.bazel.lock"
second_row="$("$PYTHON" "$SCOPE_MUTATOR" "$foreign_main" "$both_lists" both-lists)"
status="$(run_checker "$both_lists" "${TEST_ROOT}/scopes-both-lists.log")"
if [[ "$status" -ne 4 ]] ||
  ! grep -q "crate repository \`${second_row}\` has no row in Cargo.lock (scope \`os:linux\`)" "${TEST_ROOT}/scopes-both-lists.log"; then
  fail "rows in a stale general scope and in a second scope do not exit 4 with the second scope's row named (exit ${status})" \
    "$(cat "${TEST_ROOT}/scopes-both-lists.log")"
fi
holds_lines "rows of both kinds" "${TEST_ROOT}/scopes-both-lists.log" <<'EOF'
It also generates rows that the Cargo lockfiles do not account for (list A):
It also generates rows that the Cargo lockfiles do not account for (list B):
For list A: these rows are in a `general` scope, and an input that this scope itself
records does not match the tree. The refresh evaluates the extension of such a scope,
and an evaluation writes its generated rows anew.
For list B: whether the refresh evaluates the extension of these rows' scope, and with
it writes them anew, was not judged. No input that their scope itself records was found
EOF

# 43. The lines of status 3 (every workspace file matches, how to put back a
#     module lock) hold only where every part of the check was made. Beside
#     any of the four things that leave a part unmade, the rows are listed
#     and the gate says that what would put them right was not judged.
#     Cases 28 and 33 hold a file that was not read; these hold the other
#     three, each beside one row its lockfile does not hold.
part_unmade() {
  local label="$1" log="$2"
  if [[ "$status" -ne 1 ]] || grep -q "Traceback" "$log" ||
    grep -q "Every workspace file the module lock records matches" "$log" ||
    grep -q "Bazel takes this module lock as it stands" "$log" ||
    grep -q "git restore --source" "$log"; then
    fail "${label}: the gate does not exit 1, or gives the row the lines of status 3 (exit ${status})" "$(cat "$log")"
  fi
  holds_lines "$label" "$log" <<'EOF'
Something else is refused with them (its lines are above or below), and a part of
this check was not made. What would put these rows right was not judged.
EOF
}
status="$(run_checker "$foreign_main" "${TEST_ROOT}/part-unlocked.log" "$unlocked_module")"
if ! grep -q "(crate.from_specs) names no cargo_lockfile" "${TEST_ROOT}/part-unlocked.log" ||
  ! grep -q "has no row in Cargo.lock" "${TEST_ROOT}/part-unlocked.log"; then
  fail "a crate repository without a lockfile beside a foreign row: one of the two is not named" \
    "$(cat "${TEST_ROOT}/part-unlocked.log")"
fi
part_unmade "a crate repository without a lockfile beside a foreign row" "${TEST_ROOT}/part-unlocked.log"
status="$(run_checker "$foreign_main" "${TEST_ROOT}/part-unread-call.log" "$unread_module")"
if ! grep -q "which this check did not read in MODULE.bazel" "${TEST_ROOT}/part-unread-call.log" ||
  ! grep -q "has no row in Cargo.lock" "${TEST_ROOT}/part-unread-call.log"; then
  fail "a recorded crate repository that was not read beside a foreign row: one of the two is not named" \
    "$(cat "${TEST_ROOT}/part-unread-call.log")"
fi
part_unmade "a recorded crate repository that was not read beside a foreign row" "${TEST_ROOT}/part-unread-call.log"
cp -R "${TEST_ROOT}/refresh-unread-lockfile" "${TEST_ROOT}/pair-part-unread-lockfile"
root="${TEST_ROOT}/pair-part-unread-lockfile"
printf 'version = 4\n\n[[package]]\nname = "demo"\nversion = "3.0.0"\n' > "${root}/Cargo.lock"
"$PYTHON" "$RERECORD" "$root"
status="$(run_checker_at "$root" "${TEST_ROOT}/part-unread-lockfile.log")"
if ! grep -q "so its generated rows were not checked" "${TEST_ROOT}/part-unread-lockfile.log" ||
  ! grep -q "crate repository \`crates__demo-1.0.0-build.1\` has no row in Cargo.lock" "${TEST_ROOT}/part-unread-lockfile.log"; then
  fail "a Cargo lockfile that cannot be read beside a foreign row of the other repository: one of the two is not named" \
    "$(cat "${TEST_ROOT}/part-unread-lockfile.log")"
fi
part_unmade "a Cargo lockfile that cannot be read beside a foreign row" "${TEST_ROOT}/part-unread-lockfile.log"

echo "bazel module lock gate contract holds"
