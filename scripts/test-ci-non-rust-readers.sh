#!/usr/bin/env bash
# Contract test for scripts/ci-non-rust-readers-guard.mjs, the guard that keeps
# scripts/ci-non-rust-readers.json (the Rust readers of non-Rust inputs) in
# step with the sources.
#
# GREEN: the committed inventory matches the scan of this checkout.
# RED:   an inventory with one reader row deleted fails, naming the reader's
#        file and line, also for an in-crate doc the crate compiles in; an
#        inventory with an invented row fails as stale; a row whose named
#        test its features compile out fails, naming the cfg gate; a library
#        row of a package whose library test binary compiles in parts fails
#        when it names a test of another part than its sources', naming the
#        part row that would select no test; a row may state its parts, and
#        fails when a stated part compiles its own test out (another module's
#        test of the same name does not stand in), when the split has no such
#        part, and on a library whose tests do not compile in parts; a part
#        row fails when its sources define no test of its name and several
#        other files do. In
#        a scratch copy of the checkout, each from the clean tree: a new,
#        unlisted reader target fails, naming its file and line; so does a
#        reader in a support file a test target reaches only through
#        include!(concat!(env!("CARGO_MANIFEST_DIR"), "...")); a test in a
#        module that an open and a feature-gated module path both reach
#        counts as compiled in (GREEN), and only through the gated path as
#        compiled out; and an
#        include!() or include_str!() the guard cannot resolve is refused.
#        The scratch copy is a throwaway clone; nothing synthetic touches this
#        checkout.
#
# How the controls run. Every control is a run of the guard of its own, as
# it always was, and one run scans every Rust source of the workspace, which
# is nearly all of its time. The runs are independent (each reads this
# checkout or the scratch copy and writes its own log), so they run ahead of
# the rows that judge them, two at a time: one stream runs three of the
# controls on this checkout and then the scratch controls, the other the
# rest. A row reads its run's recorded output and exit status, and waits for
# a run that is not through. The lines are printed in the order they always
# had.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
GUARD="${REPO_ROOT}/scripts/ci-non-rust-readers-guard.mjs"
INVENTORY="${REPO_ROOT}/scripts/ci-non-rust-readers.json"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-non-rust-readers.XXXXXX")"
# The stream that runs beside this shell, and what it is running when this
# shell ends early.
AHEAD_PID=""
cleanup() {
  if [[ -n "$AHEAD_PID" ]]; then
    local children
    children="$(pgrep -P "$AHEAD_PID" 2>/dev/null || true)"
    kill "$AHEAD_PID" 2>/dev/null || true
    # shellcheck disable=SC2086
    [[ -z "$children" ]] || kill $children 2>/dev/null || true
    wait "$AHEAD_PID" 2>/dev/null || true
  fi
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  printf 'test-ci-non-rust-readers: FAIL: %s\n' "$*" >&2
  exit 1
}

expect_red() {
  local label="$1" log="$2" needle="$3"
  shift 3
  local rc=0
  "$@" >"$log" 2>&1 || rc=$?
  [[ "$rc" -eq 1 ]] || { cat "$log" >&2; fail "${label}: guard exited ${rc}, expected 1"; }
  grep -qF -- "$needle" "$log" || { cat "$log" >&2; fail "${label}: output does not name ${needle}"; }
  # grep -m 1 stops at the first line itself: with `| head -1` after it, a
  # grep that had more to write would die of SIGPIPE.
  printf 'RED   %s: %s\n' "$label" "$(grep -m 1 -F -- "$needle" "$log")"
}

# guard_run <name> <guard arguments...>: one run of the guard on this
# checkout, its output in $RUNS/<name>.log and its exit status in
# $RUNS/<name>.rc.
RUNS="${TEST_ROOT}/runs"
mkdir -p "$RUNS"
guard_run() {
  local name="$1" rc=0
  shift
  node "$GUARD" "$@" >"${RUNS}/${name}.log" 2>&1 || rc=$?
  printf '%s\n' "$rc" >"${RUNS}/${name}.rc.tmp"
  mv "${RUNS}/${name}.rc.tmp" "${RUNS}/${name}.rc"
}
# recorded <name>: that run's output and its exit status, once the run is
# through (status 2, which no control expects, when the stream that should
# have run it ended without it).
recorded() {
  while [[ ! -f "${RUNS}/$1.rc" && -n "$AHEAD_PID" ]] && kill -0 "$AHEAD_PID" 2>/dev/null; do sleep 0.2; done
  if [[ ! -f "${RUNS}/$1.rc" ]]; then
    printf 'no run of the guard was recorded for %s\n' "$1"
    return 2
  fi
  cat "${RUNS}/$1.log"
  return "$(cat "${RUNS}/$1.rc")"
}

# The scratch controls, as one unit: a new reader in a scratch copy. Clone
# the committed tree, overlay this checkout's guard files (so an uncommitted
# guard is what runs), and add a test target that reads docs/docs.json from
# outside its crate.
scratch_controls() {
SCRATCH="${TEST_ROOT}/scratch"
git clone --quiet --shared --no-checkout "$REPO_ROOT" "$SCRATCH"
git -C "$SCRATCH" checkout --quiet --detach "$(git -C "$REPO_ROOT" rev-parse HEAD)"
# The guard reads the planner's split of a library test binary into parts, so
# the planner, the modules it loads and the part list are guard files too.
for file in scripts/ci-non-rust-readers.json scripts/ci-non-rust-readers.mjs scripts/ci-non-rust-readers-guard.mjs scripts/rust-test-selector.mjs scripts/ci-products.mjs ci/products.json \
  scripts/ci-cargo-lanes.mjs scripts/ci-hook-coverage.mjs scripts/ci-release-evidence.mjs scripts/release-projection-only.mjs scripts/release-version-pins.mjs ci/meerkat-meta-unit-parts.json; do
  mkdir -p "$(dirname "${SCRATCH}/${file}")"
  cp "${REPO_ROOT}/${file}" "${SCRATCH}/${file}"
done
SCRATCH_GUARD="${SCRATCH}/scripts/ci-non-rust-readers-guard.mjs"
# The scratch copy is a clone with a git directory of its own, so the cargo
# wrapper would derive a new Cargo home for it, empty on every run, and the
# scratch guard's `cargo metadata` could only answer by downloading every
# locked crate. The scratch guard takes this checkout's Cargo home and lane
# name instead (the home the guard's run on this checkout uses for the same
# lock file) and runs offline: a crate missing there fails the control and
# nothing asks the registry, whatever the caller exported. The scratch
# copy's target directory and the wrapper's and the selector's caches for it
# are set under the test directory and go with it, so on every host a run
# leaves no home, lane or metadata file behind.
checkout_cargo_env="$("${REPO_ROOT}/scripts/repo-cargo" --print-env)"
CARGO_HOME="$(sed -n 's/^CARGO_HOME=//p' <<<"$checkout_cargo_env")"
RUST_LANE_ID="$(sed -n 's/^lane_key=//p' <<<"$checkout_cargo_env")"
[[ -n "$CARGO_HOME" && -n "$RUST_LANE_ID" ]] || fail "scripts/repo-cargo names no Cargo home and lane for this checkout"
export CARGO_HOME RUST_LANE_ID CARGO_NET_OFFLINE=true XDG_CACHE_HOME="${TEST_ROOT}/cache" CARGO_TARGET_DIR="${TEST_ROOT}/target"
# Each control starts from the committed crates/ tree.
reset_scratch_crates() {
  git -C "$SCRATCH" checkout --quiet -- crates
  git -C "$SCRATCH" clean -fdq -- crates
}

SYNTHETIC="crates/meerkat-machine-schema/tests/synthetic_non_rust_reader.rs"
cat >"${SCRATCH}/${SYNTHETIC}" <<'RUST'
#[test]
fn synthetic_reader_of_the_docs_navigation() {
    let navigation = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/docs.json"));
    assert!(navigation.is_ok());
}
RUST
expect_red "new unlisted reader in a scratch copy" "${TEST_ROOT}/synthetic.log" \
  "missing reader: ${SYNTHETIC}:3 reads docs/docs.json (meerkat-machine-schema test:synthetic_non_rust_reader" \
  node "$SCRATCH_GUARD"

# A reader in a support file that is no Cargo target of its own: the
# hooks_contracts test target reaches it only through a manifest-relative
# include!. The walk must follow it and name the reader.
reset_scratch_crates
HOOKS="crates/meerkat-core/tests/hooks_contracts.rs"
H1_SUPPORT="crates/meerkat-core/tests/support/h1_reader.rs"
mkdir -p "${SCRATCH}/crates/meerkat-core/tests/support"
cat >"${SCRATCH}/${H1_SUPPORT}" <<'RUST'
#[test]
fn h1_reader_reads_the_docs_navigation() {
    let navigation = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/docs.json"));
    assert!(navigation.is_ok());
}
RUST
printf '%s\n' 'include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/h1_reader.rs"));' >>"${SCRATCH}/${HOOKS}"
expect_red "reader reached through include!(concat!(env!(CARGO_MANIFEST_DIR), ...))" "${TEST_ROOT}/include.log" \
  "missing reader: ${H1_SUPPORT}:3 reads docs/docs.json (meerkat-core test:hooks_contracts" \
  node "$SCRATCH_GUARD"

# A module file two module paths reach with different cfg gates: the modules
# it declares inherit both. meerkat-store's lib gets an open and a
# feature-gated path to one module; the gated one, declared last, is walked
# first. The reader test in that module's child is compiled in through the
# open path (GREEN); with the open path gone it is compiled out (RED).
reset_scratch_crates
STORE_LIB="crates/meerkat-store/src/lib.rs"
PROBE="crates/meerkat-store/src/gates_probe"
mkdir -p "${SCRATCH}/${PROBE}"
printf '%s\n' 'mod inner;' >"${SCRATCH}/${PROBE}/mod.rs"
cat >"${SCRATCH}/${PROBE}/inner.rs" <<'RUST'
#[cfg(test)]
mod tests {
    #[test]
    fn gates_probe_reads_the_docs_navigation() {
        let navigation = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/docs.json"));
        assert!(navigation.is_ok());
    }
}
RUST
node - "${SCRATCH}/scripts/ci-non-rust-readers.json" "${TEST_ROOT}/gates-probe.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
doc.paths["docs/docs.json"].push({
  package: "meerkat-store",
  target: "lib",
  scope: "target",
  tests: ["gates_probe_reads_the_docs_navigation"],
  sources: ["crates/meerkat-store/src/gates_probe/inner.rs"],
});
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE
cp "${SCRATCH}/${STORE_LIB}" "${TEST_ROOT}/store-lib.rs"
printf '%s\n' '#[path = "gates_probe/mod.rs"]' 'mod gates_probe_open;' '#[cfg(feature = "gates-probe-off")]' '#[path = "gates_probe/mod.rs"]' 'mod gates_probe_gated;' >>"${SCRATCH}/${STORE_LIB}"
node "$SCRATCH_GUARD" --inventory "${TEST_ROOT}/gates-probe.json" >"${TEST_ROOT}/gates-probe.log" 2>&1 \
  || { cat "${TEST_ROOT}/gates-probe.log" >&2; fail "a test reached through an open module path counted as compiled out"; }
printf 'GREEN test reached through an open and a gated module path: %s\n' "$(grep -F 'ci-non-rust-readers: OK' "${TEST_ROOT}/gates-probe.log")"
cp "${TEST_ROOT}/store-lib.rs" "${SCRATCH}/${STORE_LIB}"
printf '%s\n' '#[cfg(feature = "gates-probe-off")]' '#[path = "gates_probe/mod.rs"]' 'mod gates_probe_gated;' >>"${SCRATCH}/${STORE_LIB}"
expect_red "test reached only through a gated module path" "${TEST_ROOT}/gates-probe-red.log" \
  'names test gates_probe_reads_the_docs_navigation, which its build (default features) compiles out: cfg(feature = "gates-probe-off")' \
  node "$SCRATCH_GUARD" --inventory "${TEST_ROOT}/gates-probe.json"

# An include the guard cannot resolve is refused, not skipped: an include!
# of generated source under OUT_DIR, and an include_str! of a path from the
# environment.
reset_scratch_crates
UNRESOLVED_LINE=$(($(wc -l <"${SCRATCH}/${HOOKS}") + 1))
printf '%s\n' \
  'include!(concat!(env!("OUT_DIR"), "/h1_generated.rs"));' \
  'const H1_DATA: &str = include_str!(env!("H1_DATA_PATH"));' >>"${SCRATCH}/${HOOKS}"
expect_red "unresolvable include! refused" "${TEST_ROOT}/unresolved.log" \
  "unresolved include: ${HOOKS}:${UNRESOLVED_LINE} include!(concat!(env!(\"OUT_DIR\"),\"/h1_generated.rs\")) (meerkat-core test:hooks_contracts)" \
  node "$SCRATCH_GUARD"
NEEDLE="unresolved include: ${HOOKS}:$((UNRESOLVED_LINE + 1)) include_str!(env!(\"H1_DATA_PATH\")) (meerkat-core test:hooks_contracts)"
grep -qF -- "$NEEDLE" "${TEST_ROOT}/unresolved.log" || { cat "${TEST_ROOT}/unresolved.log" >&2; fail "unresolvable include_str! is not refused: ${NEEDLE}"; }
printf 'RED   unresolvable include_str! refused: %s\n' "$(grep -m 1 -F -- "$NEEDLE" "${TEST_ROOT}/unresolved.log")"
}

# The inventories of the controls on this checkout.

# RED: delete the help_mobpack_contract row for docs/docs.json.
node - "$INVENTORY" "${TEST_ROOT}/deleted.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
const rows = doc.paths["docs/docs.json"];
const kept = (rows ?? []).filter((row) => !(row.package === "rkat" && row.target === "test:help_mobpack_contract"));
if (!rows || kept.length === rows.length) throw new Error("fixture: docs/docs.json has no rkat test:help_mobpack_contract row");
if (kept.length) doc.paths["docs/docs.json"] = kept;
else delete doc.paths["docs/docs.json"];
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE

# RED: delete the row of an in-crate doc its crate compiles in
# (include_str! of a skill body): the planner selects the crate from it.
node - "$INVENTORY" "${TEST_ROOT}/compiled-in.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
const key = "crates/meerkat-hooks/skills/hook-authoring/SKILL.md";
if (!doc.paths[key]) throw new Error(`fixture: no ${key} row`);
delete doc.paths[key];
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE

# RED: an invented row no source produces.
node - "$INVENTORY" "${TEST_ROOT}/stale.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
doc.paths["docs/index.mdx"] = [
  { package: "rkat", target: "test:help_mobpack_contract", scope: "target", sources: ["crates/meerkat-cli/tests/help_mobpack_contract.rs"] },
];
doc.paths = Object.fromEntries(Object.entries(doc.paths).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE

# RED: a row whose named test its build compiles out. meerkat-store's
# release-corpus test sits in the sqlite module (cfg(feature = "sqlite"),
# not a default feature); a row naming it without the feature runs no test.
# The row replaces the corpus copy's byte-identity row for the same corpus.
node - "$INVENTORY" "${TEST_ROOT}/compiled-out.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
const rows = doc.paths["crates/meerkat-runtime/tests/fixtures/v0_8_10_released_realm/corpus/realm/sessions.sqlite3"] ?? [];
const row = rows.find((candidate) => candidate.package === "meerkat-store" && candidate.target === "test:released_0810_corpus_copy");
if (!row) throw new Error("fixture: no meerkat-store corpus copy row for the released corpus");
row.target = "lib";
row.tests = ["exact_released_0810_corpus_imports_and_fully_loads_current_session"];
row.sources = ["crates/meerkat-store/src/sqlite_store.rs"];
delete row.features;
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE

# RED: a library row of a package whose library test binary compiles in parts
# (the planner's UNIT_SPLIT_PACKAGES) naming a test of another part. The
# planner gives such a row the part that holds its sources' modules:
# meerkat-meta's memory/distiller.rs holds a test module of part 2, and the
# named test is defined in a module of part 1, so the part 2 row would select
# no test. Without parts the row would pass: the library defines the test and
# its default features compile it.
node - "$INVENTORY" "${TEST_ROOT}/other-part.json" <<'NODE'
const fs = require("node:fs");
const [from, to] = process.argv.slice(2);
const doc = JSON.parse(fs.readFileSync(from, "utf8"));
const rows = doc.paths["meta/tests/memory-evals/profiles/distiller-v0.toml"] ?? [];
const row = rows.find((candidate) => candidate.package === "meerkat-meta" && candidate.target === "lib");
if (!row) throw new Error("fixture: no meerkat-meta lib row for the distiller profile");
if (row.sources.join() !== "meta/crates/meerkat-meta/src/memory/distiller.rs") throw new Error("fixture: the distiller profile row has other sources");
row.tests = ["writes_the_console_sandbox_sources_over_stale_copies"];
fs.writeFileSync(to, JSON.stringify(doc, null, 2));
NODE

# A row may state its parts ("parts"), checked like the planner's own
# placement. RED: a row that states a part which compiles its own test out,
# while another module's test of the same name compiles there. meerkat-meta's
# memory/hygienist.rs defines embedded_prompt_matches_calibration_bundle in a
# test module of part 3; memory/distiller.rs defines a test of that name in
# a test module of part 2. Judged by the name alone the part 2 row would
# pass, and run the other module's test.
# RED: a stated part the split does not have, and stated parts on a library
# whose tests do not compile in parts. GREEN: the same row stating part 3.
node - "$INVENTORY" "${TEST_ROOT}" <<'NODE'
const fs = require("node:fs");
const [from, dir] = process.argv.slice(2);
const key = "meta/tests/memory-evals/prompts/hygienist-v0.md";
const write = (name, change) => {
  const doc = JSON.parse(fs.readFileSync(from, "utf8"));
  change(doc);
  fs.writeFileSync(`${dir}/${name}.json`, JSON.stringify(doc, null, 2));
};
const hygienist = (doc) => {
  const row = (doc.paths[key] ?? []).find((candidate) => candidate.package === "meerkat-meta" && candidate.target === "lib");
  if (!row) throw new Error("fixture: no meerkat-meta lib row for the hygienist prompt");
  if (row.sources.join() !== "meta/crates/meerkat-meta/src/memory/hygienist.rs") throw new Error("fixture: the hygienist prompt row has other sources");
  if (row.tests.join() !== "embedded_prompt_matches_calibration_bundle") throw new Error("fixture: the hygienist prompt row names other tests");
  return row;
};
write("stated-wrong-part", (doc) => { hygienist(doc).parts = [2]; });
write("stated-right-part", (doc) => { hygienist(doc).parts = [3]; });
write("stated-part-beyond", (doc) => { hygienist(doc).parts = [4]; });
// A row whose sources define no test of the name it gives, while several
// other files of the library do: nothing says which of them reads the file.
write("name-of-several-files", (doc) => {
  const row = (doc.paths["meta/console/"] ?? []).find((candidate) => candidate.package === "meerkat-meta" && candidate.target === "lib");
  if (!row) throw new Error("fixture: no meerkat-meta lib row for meta/console/");
  if (row.sources.join() !== "meta/crates/meerkat-meta/src/mcp_apps_sandbox.rs") throw new Error("fixture: the Console row has other sources");
  row.tests = ["embedded_prompt_matches_calibration_bundle"];
});
write("stated-on-unsplit", (doc) => {
  const rows = doc.paths["scripts/buildbuddy-bazel-poc"] ?? [];
  const row = rows.find((candidate) => candidate.package === "meerkat-integration-tests" && candidate.target === "lib" && candidate.tests?.length);
  if (!row) throw new Error("fixture: no meerkat-integration-tests lib row with named tests for scripts/buildbuddy-bazel-poc");
  row.parts = [1];
});
NODE

# The runs, two at a time. One stream, in a shell of its own (what the
# scratch controls export for their guard stays theirs): three of the
# controls on this checkout, then the scratch controls, whose lines are kept
# for the end.
(
  guard_run compiled-out --inventory "${TEST_ROOT}/compiled-out.json"
  guard_run other-part --inventory "${TEST_ROOT}/other-part.json"
  guard_run stated-wrong-part --inventory "${TEST_ROOT}/stated-wrong-part.json"
  scratch_controls
) >"${TEST_ROOT}/scratch-controls.out" 2>"${TEST_ROOT}/scratch-controls.err" &
AHEAD_PID=$!
# And this shell: the committed inventory and the other controls.
guard_run green
guard_run deleted --inventory "${TEST_ROOT}/deleted.json"
guard_run compiled-in --inventory "${TEST_ROOT}/compiled-in.json"
guard_run stale --inventory "${TEST_ROOT}/stale.json"
guard_run stated-right-part --inventory "${TEST_ROOT}/stated-right-part.json"
guard_run stated-part-beyond --inventory "${TEST_ROOT}/stated-part-beyond.json"
guard_run stated-on-unsplit --inventory "${TEST_ROOT}/stated-on-unsplit.json"
guard_run name-of-several-files --inventory "${TEST_ROOT}/name-of-several-files.json"

# The rows, each over its own run.

# GREEN on this checkout.
recorded green >"${TEST_ROOT}/green.log" 2>&1 || { cat "${TEST_ROOT}/green.log" >&2; fail "guard is red on the committed inventory"; }
printf 'GREEN %s\n' "$(grep -F 'ci-non-rust-readers: OK' "${TEST_ROOT}/green.log")"

expect_red "deleted inventory row" "${TEST_ROOT}/deleted.log" \
  "missing reader: crates/meerkat-cli/tests/help_mobpack_contract.rs:6 reads docs/docs.json" \
  recorded deleted

expect_red "deleted compiled-in doc row" "${TEST_ROOT}/compiled-in.log" \
  "missing reader: crates/meerkat-hooks/src/lib.rs:27 reads crates/meerkat-hooks/skills/hook-authoring/SKILL.md (meerkat-hooks lib, scope package)" \
  recorded compiled-in

expect_red "stale inventory row" "${TEST_ROOT}/stale.log" \
  'stale inventory entry: "docs/index.mdx" lists rkat test:help_mobpack_contract' \
  recorded stale

expect_red "named test compiled out by the row's features" "${TEST_ROOT}/compiled-out.log" \
  'names test exact_released_0810_corpus_imports_and_fully_loads_current_session, which its build (default features) compiles out: cfg(all(feature = "sqlite"' \
  recorded compiled-out

expect_red "named test of another part of a split library" "${TEST_ROOT}/other-part.log" \
  'names test writes_the_console_sandbox_sources_over_stale_copies, which none of its part rows compiles (part 2: --features unit-split,unit-part-2): cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))' \
  recorded other-part
grep -qF 'gets a row of part 2 (--features unit-split,unit-part-2)' "${TEST_ROOT}/other-part.log" \
  || { cat "${TEST_ROOT}/other-part.log" >&2; fail "named test of another part: the guard does not say that the part 2 row would select no test"; }
printf 'RED   a part row that would select no test: %s\n' "$(grep -m 1 -F 'gets a row of part 2' "${TEST_ROOT}/other-part.log")"

expect_red "stated part that compiles the row's own test out, masked by another module's test of the same name" "${TEST_ROOT}/stated-wrong-part.log" \
  'names test embedded_prompt_matches_calibration_bundle, which none of its part rows compiles (part 2: --features unit-split,unit-part-2): cfg(any(not(feature = "unit-split"), feature = "unit-part-3")); the row states those parts' \
  recorded stated-wrong-part
recorded stated-right-part >"${TEST_ROOT}/stated-right-part.log" 2>&1 \
  || { cat "${TEST_ROOT}/stated-right-part.log" >&2; fail "a row that states the part of its own test is refused"; }
printf 'GREEN a row that states the part of its own test: %s\n' "$(grep -F 'ci-non-rust-readers: OK' "${TEST_ROOT}/stated-right-part.log")"
expect_red "stated part the split does not have" "${TEST_ROOT}/stated-part-beyond.log" \
  'states part 4, and the library tests of meerkat-meta compile in 3 parts' \
  recorded stated-part-beyond
expect_red "stated parts on a library whose tests do not compile in parts" "${TEST_ROOT}/stated-on-unsplit.log" \
  '(meerkat-integration-tests lib) states parts, and the library tests of meerkat-integration-tests do not compile in parts' \
  recorded stated-on-unsplit
# RED: a part row whose sources define no test of its name, which several
# other files of the library define, in modules of other parts: the row
# would run whichever its part compiles.
expect_red "named test its sources do not define and several other files do" "${TEST_ROOT}/name-of-several-files.log" \
  'names test embedded_prompt_matches_calibration_bundle, which none of its sources (meta/crates/meerkat-meta/src/mcp_apps_sandbox.rs) defines and 3 files of the target do' \
  recorded name-of-several-files

# The scratch controls' lines, once their stream is through.
ahead_rc=0
wait "$AHEAD_PID" || ahead_rc=$?
AHEAD_PID=""
cat "${TEST_ROOT}/scratch-controls.err" >&2
cat "${TEST_ROOT}/scratch-controls.out"
[[ "$ahead_rc" -eq 0 ]] || exit 1

printf 'test-ci-non-rust-readers: OK\n'
