#!/usr/bin/env bash
# Contract test for the live gate's three scripts: scripts/live-gate-changed
# (which pull requests run the GPT Live scenarios), scripts/live-gate-test-only
# (which Rust sources are in no program a scenario runs; the first asks it)
# and scripts/live-gate-verdict (GREEN / RED / VOID from one single-attempt
# Bazel run), and for the structure of the gate's two row jobs in
# .github/workflows/live-gate.yml (which catalog rows a pull request touches,
# and one live request to each of them), with what starts that workflow and
# what its token may do.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
classifier="${ROOT}/scripts/live-gate-changed"
verdict="${ROOT}/scripts/live-gate-verdict"
work="$(mktemp -d "${TMPDIR:-/tmp}/live-gate-selftest.XXXXXX")"
trap 'rm -rf "$work"' EXIT
repo="${work}/repo"
mkdir -p "$repo"

g() { git -C "$repo" -c user.name=Meerkat -c user.email=meerkat@example.invalid "$@"; }
g init -q -b main
mkdir -p "$repo/crates/meerkat-live/src" "$repo/crates/meerkat-core/src" "$repo/docs"
echo "pub fn a() {}" > "$repo/crates/meerkat-core/src/lib.rs"
echo "pub fn b() {}" > "$repo/crates/meerkat-live/src/lib.rs"
echo "doc" > "$repo/docs/guide.md"

# Two packages for the rows on what a scenario's programs hold (below): a
# library with modules under each kind of declaration, and the harness.
put() { mkdir -p "$(dirname "$repo/$1")"; printf '%s\n' "${@:2}" > "$repo/$1"; }
runtime=crates/meerkat-runtime
put "$runtime/Cargo.toml" '[package]' 'name = "meerkat-runtime"' 'build = "src/build/child_rows.rs"' \
  '[[bin]]' 'name = "probe"' 'path = "src/probe/stored_rows.rs"'
put "$runtime/src/lib.rs" \
  'mod machine;' \
  'mod channel;' \
  'mod becoming_rows;' \
  '#[cfg(test)]' \
  'mod rows;' \
  '#[cfg(all(test, feature = "sqlite-store"))]' \
  'mod stored_rows;' \
  '#[cfg(any(test, feature = "test-support"))]' \
  'mod test_support;' \
  'mod twice;' \
  '#[path = "mounted_tests.rs"]' \
  'mod mounted;' \
  '#[cfg(test)]' \
  'mod included_rows;' \
  'pub const ROWS: &str = include_str!("included_rows.rs");' \
  'include!("../tests/embedded.rs");' \
  '#[cfg(test)]' \
  'mod tests {' \
  '    mod inline_rows;' \
  '}' \
  'mod plain {' \
  '    mod plain_rows;' \
  '}' \
  '#[cfg(test)]' \
  'mod suite;' \
  '#[path = r"../tests/raw_rows.rs"]' \
  'mod raw_rows;' \
  '#[path = r#"../tests/hashed_rows.rs"#]' \
  'mod hashed_rows;' \
  '#[cfg(feature = "test-support")]' \
  '#[path = "../tests/support/mod.rs"]' \
  'pub mod support;' \
  'mod kit;'
put "$runtime/src/machine/mod.rs" \
  'pub fn machine() {}' \
  '#[cfg(test)]' \
  '#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]' \
  '#[path = "../machine_tests.rs"]' \
  'mod tests;' \
  '#[cfg(test)]' \
  'mod twice;'
put "$runtime/src/machine_tests.rs" 'mod child_rows;' 'fn machine_row() {}'
for module in child_rows rows stored_rows test_support twice mounted_tests included_rows becoming_rows \
  unmounted_tests tests/inline_rows plain/plain_rows; do
  put "$runtime/src/${module}.rs" 'fn row() {}'
done
put "$runtime/src/suite/mod.rs" 'fn row() {}'
# The roots of a binary Cargo finds by its place, of one the manifest names
# and of the build script. Each carries the name of a module that the
# library declares for its tests only.
for root in bin/rows probe/stored_rows build/child_rows; do
  put "$runtime/src/${root}.rs" 'fn main() {}'
done
put "$runtime/src/channel.rs" 'pub fn live_channel_count() -> usize { 0 }'
put "$runtime/tests/rows.rs" 'fn row() {}'
put "$runtime/tests/shared.rs" 'pub fn shared() {}' 'mod shared_child;'
# Files of the package's tests directory that compiled code mounts, each
# declaring a module of its own: one the library mounts by a path attribute
# (a directory module and its child), one it includes, one another package's
# manifest names as its library, and (above) one the harness mounts. And a
# test root that nothing mounts, with a module of its own.
put "$runtime/tests/support/mod.rs" 'pub mod helper;'
put "$runtime/tests/support/helper.rs" 'pub mod deep;'
put "$runtime/tests/embedded.rs" 'mod embedded_child;'
put "$runtime/tests/kit_root.rs" 'mod kit_child;'
put "$runtime/tests/it/main.rs" 'mod it_helper;'
put crates/meerkat-kit/Cargo.toml '[package]' 'name = "meerkat-kit"' '[lib]' 'path = "../meerkat-runtime/tests/kit_root.rs"'
for module in shared_child support/helper/deep embedded_child kit_child it/it_helper live_plane config_rows \
  raw_rows hashed_rows; do
  put "$runtime/tests/${module}.rs" 'fn row() {}'
done
# A library file that the scenario test mounts, with a module under a test cfg.
put "$runtime/src/kit.rs" '#[cfg(test)]' 'mod kit_rows;'
put "$runtime/src/kit_rows.rs" 'fn row() {}'
put tests/integration/Cargo.toml '[package]' 'name = "meerkat-integration-tests"'
put tests/integration/src/lib.rs '#[cfg(test)]' 'mod unit_rows;'
put tests/integration/src/unit_rows.rs 'fn row() {}'
put tests/integration/tests/other.rs 'mod support;' 'fn row() {}' \
  '#[cfg(test)]' \
  '#[path = "../../../crates/meerkat-runtime/tests/live_plane.rs"]' \
  'mod live_support;' \
  '#[cfg(test)]' \
  'mod config_tests {' \
  '    #[path = "../../../../crates/meerkat-runtime/tests/config_rows.rs"]' \
  '    mod config_rows;' \
  '}' \
  '#[path = "../../../crates/meerkat-runtime/src/kit.rs"]' \
  'mod kit;'
put tests/integration/tests/support/mod.rs \
  '#[path = "../../../../crates/meerkat-runtime/tests/shared.rs"]' \
  'mod shared;'
put crates/meerkat-live/Cargo.toml '[package]' 'name = "meerkat-live"'
put crates/meerkat-live/src/lib.rs 'pub fn b() {}' '#[cfg(test)]' 'mod unit_tests;'
put crates/meerkat-live/src/unit_tests.rs 'fn row() {}'
g add -A && g commit -qm base
base="$(g rev-parse HEAD)"

classify() {
  local head="$1" from="${2:-$base}"
  set +e
  (cd "$repo" && "$classifier" "$from" "$head" >/dev/null 2>&1)
  local status=$?
  set -e
  echo "$status"
}

fail() { echo "live_gate_selftest: $*" >&2; exit 1; }

# A docs-only change is not live.
g checkout -qb docs
echo "more" >> "$repo/docs/guide.md"; g commit -qam docs
[[ "$(classify "$(g rev-parse HEAD)")" == 1 ]] || fail "a docs-only change classified live"

# A Rust change that names no live state is not live.
g checkout -q "$base" && g checkout -qb plain
echo "pub fn c() {}" >> "$repo/crates/meerkat-core/src/lib.rs"; g commit -qam plain
[[ "$(classify "$(g rev-parse HEAD)")" == 1 ]] || fail "a non-live Rust change classified live"

# A file of the live stack is live by path.
g checkout -q "$base" && g checkout -qb livepath
echo "pub fn d() {}" >> "$repo/crates/meerkat-live/src/lib.rs"; g commit -qam livepath
[[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] || fail "a live-stack path classified not live"

# A shared Rust file whose changed lines name live state is live by content.
g checkout -q "$base" && g checkout -qb livecontent
echo "pub fn e(live_channel_id: u32) -> u32 { live_channel_id }" >> "$repo/crates/meerkat-core/src/lib.rs"
g commit -qam livecontent
[[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] || fail "a Rust change naming live state classified not live"

# xtask builds into no live gate target: its change is not live, even when
# its changed lines name live state.
g checkout -q "$base" && g checkout -qb xtask
mkdir -p "$repo/crates/xtask/src"
echo "pub fn live_docs_carry_no_stale_language() -> bool { true }" > "$repo/crates/xtask/src/audit.rs"
g add -A && g commit -qm xtask
[[ "$(classify "$(g rev-parse HEAD)")" == 1 ]] || fail "an xtask change classified live"

# One changed line: a branch off the base that appends <line> to <path>; its
# classification is left in $line_status. With "removed" the classified
# change is the commit that takes the line out again.
changed_line() {
  local name="$1" path="$2" line="$3" mode="${4:-added}" from="$base"
  g checkout -q "$base"
  g checkout -qb "$name"
  mkdir -p "$repo/$(dirname "$path")"
  printf '%s\n' "$line" >> "$repo/$path"
  g add -A
  g commit -qm "$name"
  if [[ "$mode" == removed ]]; then
    from="$(g rev-parse HEAD)"
    g revert --no-edit HEAD >/dev/null
  fi
  line_status="$(classify "$(g rev-parse HEAD)" "$from")"
}
# expect_line <status> <failure text> <branch> <path> <line> [removed]
expect_line() {
  local expected="$1" what="$2"
  shift 2
  changed_line "$@" </dev/null
  [[ "$line_status" == "$expected" ]] || fail "${what}: $3"
}

# Each name the content rule reads as live state classifies a shared Rust
# file live on its own, in a line that is added and in one that is removed.
rows=0
while IFS= read -r line; do
  rows=$((rows + 1))
  expect_line 0 "a Rust change naming live state classified not live" \
    "names-live-${rows}" crates/meerkat-core/src/lib.rs "$line"
done <<'LINES'
pub fn g(channel: LiveChannelId) {}
pub mod gpt_live;
pub struct GptLive;
pub const TRANSPORT: &str = "realtime";
pub struct RealtimeSession;
LINES
expect_line 0 "a Rust change removing a line that names live state classified not live" \
  names-live-removed crates/meerkat-core/src/lib.rs 'pub fn h(live_channel_id: u32) {}' removed

# The work order store calls the slot an open order holds on its item "live":
# the column live_slot, the identifiers built on that name and the type
# WorkOrderLiveSlot. Inside the WorkGraph crate they name no live state, so a
# change that names nothing else is not live (one changed line of the store's
# test SQL started the scenarios on every push).
rows=0
while IFS= read -r line; do
  rows=$((rows + 1))
  expect_line 1 "a WorkGraph change naming only the work order slot classified live" \
    "order-slot-${rows}" crates/meerkat-workgraph/src/order_store_sqlite.rs "$line"
done <<'LINES'
                (realm_id, namespace, order_id, version, state, item_id, live_slot,
            live_slot TEXT CHECK (live_slot IS NULL OR item_id IS NOT NULL),
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_orders_live_slot
/// is the subject item once there is one; `live_slot` is `offered` or
        if let Some(holder) = live_slot_holder(&tx, &realm_id, &namespace, item_id, slot, &written)?
        release_live_slots(&tx, &realm_id, &namespace, &[&second.order.id, &order.id])?;
    let slot = WorkOrderLiveSlot::of(order).map(|(_, slot)| slot.as_str());
LINES
expect_line 1 "a change to the work order store's test SQL naming only the slot classified live" \
  order-slot-test-sql crates/meerkat-workgraph/src/order_store_tests/sqlite_rows.rs \
  "        \"UPDATE workgraph_orders SET live_slot = NULL WHERE order_id = 'order-2'\","
expect_line 1 "a WorkGraph change removing a line that names only the work order slot classified live" \
  order-slot-removed crates/meerkat-workgraph/src/order_store_sqlite.rs \
  '            WHERE live_slot IS NOT NULL;' removed

# Whatever else the crate names still counts: a line that names live state
# beside the slot, and every other line of the crate (its dispatcher forwards
# the live bridge's effect kind).
rows=0
while IFS= read -r line; do
  rows=$((rows + 1))
  expect_line 0 "a WorkGraph change naming live state classified not live" \
    "workgraph-live-${rows}" crates/meerkat-workgraph/src/current_session.rs "$line"
done <<'LINES'
    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
                .with_live_authority(0, 0)
        let live_slot = live_channel.slot();
    fn held(slot: WorkOrderLiveSlot, channel: LiveChannelId) {}
LINES
expect_line 0 "a WorkGraph change removing a line that names live state classified not live" \
  workgraph-live-removed crates/meerkat-workgraph/src/current_session.rs \
  '                .with_live_authority(0, 0)' removed

# Outside the WorkGraph crate the same letters are read as before: the
# runtime calls a member's live host its live slot.
rows=0
while IFS= read -r line; do
  rows=$((rows + 1))
  expect_line 0 "a change outside the WorkGraph crate naming a live slot classified not live" \
    "member-slot-${rows}" crates/meerkat-runtime/src/comms_drain.rs "$line"
done <<'LINES'
    async fn absent_member_live_slot_rejects_an_absent_host() {
        let live_slot = host.slot();
LINES

# The Console retires active mob members. Exercise both sides of the
# change from the old boolean to typed retirement results.
meta_src=meta/crates/meerkat-meta/src
expect_line 1 "removing the Console retirement flag classified live" \
  retire-flag "$meta_src/console_aggregator/mod.rs" '        Ok(live_retired_any)' removed
expect_line 1 "a member retirement call classified live" \
  retire-call "$meta_src/console_aggregator/mod.rs" '    retirement::retire_live_member(handle, id)'
expect_line 1 "a member retirement declaration classified live" \
  retire-decl "$meta_src/console_aggregator/retirement.rs" 'pub(crate) async fn retire_live_member('
expect_line 1 "a member retirement import classified live" \
  retire-import "$meta_src/http_console.rs" 'use crate::console_aggregator::retirement::{RetireOutcome, retire_live_member};'
expect_line 1 "a member retirement error classified live" \
  retire-error "$meta_src/http_console.rs" '    Err(err) => live_retire_error(id, &err),'
expect_line 1 "the Console retirement route test classified live" \
  retire-test "$meta_src/http_console/tests/retirement.rs" \
  'async fn console_retire_keeps_typed_live_errors_through_every_console_route()'

# Keep Live references beside those names, including removed lines,
# other identifiers, runfile names and the same spelling in other files.
expect_line 0 "retirement hid a Live argument" \
  retire-live "$meta_src/http_console.rs" '    live_retire_error(id, &live_session.error)'
expect_line 0 "retirement hid a removed Live type" \
  retire-removed "$meta_src/console_aggregator/retirement.rs" 'fn retire_live_member(id: LiveChannelId) {}' removed
expect_line 0 "retirement hid a longer name" \
  retire-longer "$meta_src/http_console.rs" '    retire_live_member_channel(id);'
expect_line 0 "retirement hid a runfile" \
  retire-runfile "$meta_src/http_console.rs" '    include_bytes!("retire_live_member");'
expect_line 0 "retirement hid a name outside its module" \
  retire-elsewhere "$meta_src/voice.rs" '    retire_live_member(id);'

# A scenario runs the harness's artifact runner and its test, each with the
# libraries it links, built as dependencies. A file that is compiled only
# into its own package's tests is in neither program, so the names on its
# lines decide nothing: a parity audit that names the realtime and live
# fields of machine commands in a unit test file of the runtime started the
# scenarios on five pushes of one tests-only change.
rows=0
while IFS= read -r line; do
  rows=$((rows + 1))
  expect_line 1 "a change to a test file declared under cfg(test) through a path attribute classified live" \
    "test-fields-${rows}" "$runtime/src/machine_tests.rs" "$line"
done <<'LINES'
            target_realtime_capable: true,
            realtime_detach_allowed: false,
        assert!(after.registration_live_input_seen);
        let command = MeerkatMachineCommand::ObserveLiveProviderTurnStarted { channel_id };
LINES
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 1 "a change to a file that only tests compile classified live (${path})" \
    "test-only-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/src/rows.rs
$runtime/src/stored_rows.rs
$runtime/src/child_rows.rs
$runtime/src/tests/inline_rows.rs
$runtime/tests/rows.rs
$runtime/src/suite/mod.rs
$runtime/tests/it/it_helper.rs
LINES
expect_line 1 "a change removing a line from a file that only tests compile classified live" \
  test-only-removed "$runtime/src/rows.rs" 'fn live_channel_rows() {}' removed

# Every doubt keeps a file under the content rule: a module that a feature
# can bring into a dependent's build, one that is also declared without a
# test cfg, one that a plain path attribute mounts, one that compiled code
# includes, one that nothing declares, one inside an inline module without a
# test cfg, library code, a test file that the harness mounts, and every
# source of the harness itself.
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 0 "a change to a file that a scenario's programs may hold classified not live (${path})" \
    "compiled-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/src/test_support.rs
$runtime/src/twice.rs
$runtime/src/mounted_tests.rs
$runtime/src/included_rows.rs
$runtime/src/unmounted_tests.rs
$runtime/src/plain/plain_rows.rs
$runtime/src/machine/mod.rs
$runtime/tests/shared.rs
tests/integration/src/unit_rows.rs
tests/integration/tests/other.rs
LINES
# The root of a binary or of a build script is compiled, whatever else in its
# package carries its name: nothing mounts a root, so the test module that
# the library declares under the same name says nothing about it.
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 0 "a change to the root of a binary or build script classified not live (${path})" \
    "target-root-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/src/bin/rows.rs
$runtime/src/probe/stored_rows.rs
$runtime/src/build/child_rows.rs
LINES
# A file of a package's tests directory that compiled code mounts brings the
# modules it declares with it: the child of a file the harness mounts, the
# child and the grandchild of a directory module the library mounts by a path
# attribute, the child of a file the library includes, and the child of a
# file that another package's manifest names as its library.
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 0 "a change to a module of a test file that compiled code mounts classified not live (${path})" \
    "mounted-child-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/tests/shared_child.rs
$runtime/tests/support/helper.rs
$runtime/tests/support/helper/deep.rs
$runtime/tests/embedded_child.rs
$runtime/tests/kit_child.rs
LINES
# The scenario test is a test target of the harness, so cfg(test) is set in
# it and a test cfg in a file that a harness test holds keeps nothing out:
# another package's file that a test's root mounts under a test cfg, one that
# an inline test module of it mounts, and a module under a test cfg inside a
# library file that it mounts.
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 0 "a change to a file that a harness test holds under a test cfg classified not live (${path})" \
    "scenario-test-cfg-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/tests/live_plane.rs
$runtime/tests/config_rows.rs
$runtime/src/kit_rows.rs
LINES
# A path attribute may write its string raw, with or without hashes.
rows=0
while IFS= read -r path; do
  rows=$((rows + 1))
  expect_line 0 "a change to a file mounted by a raw string path attribute classified not live (${path})" \
    "raw-path-${rows}" "$path" 'fn live_channel_rows(channel: LiveChannelId) {}'
done <<LINES
$runtime/tests/raw_rows.rs
$runtime/tests/hashed_rows.rs
LINES
# The path rule is not narrowed: a test file of the live stack is live.
expect_line 0 "a test file under a live-stack path classified not live" \
  live-stack-test crates/meerkat-live/src/unit_tests.rs 'fn row_two() {}'

# The file must be out of the build on both sides of the change. One that the
# same change puts under a test cfg was compiled before it, and one whose
# test cfg the change takes away is compiled after it.
lib="$repo/$runtime/src/lib.rs"
rewrite_lib() { awk "$1" "$lib" > "$lib.new" && mv "$lib.new" "$lib"; }
g checkout -q "$base" && g checkout -qb becomes-test-only
rewrite_lib '$0 == "mod becoming_rows;" { print "#[cfg(test)]" } { print }'
echo 'fn live_channel_rows() {}' >> "$repo/$runtime/src/becoming_rows.rs"
g commit -qam becomes-test-only
[[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] \
  || fail "a change to a file that it puts under a test cfg itself classified not live"
g checkout -q "$base" && g checkout -qb stops-being-test-only
rewrite_lib 'NR > 1 && !(held == "#[cfg(test)]" && $0 == "mod rows;") { print held } { held = $0 } END { print held }'
echo 'fn live_channel_rows() {}' >> "$repo/$runtime/src/rows.rs"
g commit -qam stops-being-test-only
[[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] \
  || fail "a change to a file whose test cfg it takes away classified not live"

# A rename is a removal and an addition: live state that moves out of a
# compiled file into a test file is still read where it was compiled.
g checkout -q "$base" && g checkout -qb moved-into-tests
g mv "$runtime/src/channel.rs" "$runtime/src/channel_rows.rs"
rewrite_lib '$0 == "mod channel;" { print "#[cfg(test)]"; print "mod channel_rows;"; next } { print }'
g commit -qam moved-into-tests
[[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] \
  || fail "live state renamed out of a compiled file into a test file classified not live"

# A tree that mounts a file in a way the reading of `mod` items and path
# strings does not show gets no answer, and every file is then read under the
# content rule again: a path attribute that names a directory (here the
# package's tests directory, mounted into the library), one that names a
# mod.rs without its directory, a macro that declares a module from a
# variable, and a source that is a symbolic link. In each tree the changed
# test file is compiled into the library by that way.
# tree_row <branch> <changed test file> <what the tree holds>
tree_row() {
  local name="$1" changed="$2" what="$3"
  mkdir -p "$(dirname "$repo/$changed")"
  echo 'fn live_channel_rows() {}' >> "$repo/$changed"
  g add -A
  g commit -qm "$name"
  [[ "$(classify "$(g rev-parse HEAD)")" == 0 ]] \
    || fail "a change to a test file classified not live in a tree where ${what}"
}
g checkout -q "$base" && g checkout -qb mounts-tests-directory
printf '%s\n' '#[path = "../tests"]' 'mod from_tests {' '    mod rows;' '}' >> "$lib"
tree_row mounts-tests-directory "$runtime/tests/rows.rs" "a path attribute names a directory"
g checkout -q "$base" && g checkout -qb mounts-bare-mod
printf '%s\n' '#[path = "suite/host.rs"]' 'mod suite_host;' >> "$lib"
put "$runtime/src/suite/host.rs" '#[path = "mod.rs"]' 'mod suite_again;'
tree_row mounts-bare-mod "$runtime/src/suite/mod.rs" "a path attribute names a mod.rs without its directory"
g checkout -q "$base" && g checkout -qb macro-module
printf '%s\n' 'macro_rules! declare {' '    ($name:ident) => {' '        mod $name;' '    };' '}' 'declare!(rows);' >> "$lib"
tree_row macro-module "$runtime/src/rows.rs" "a macro declares a module from a variable"
g checkout -q "$base" && g checkout -qb linked-source
ln -s rows.rs "$repo/$runtime/src/linked.rs"
echo 'mod linked;' >> "$lib"
tree_row linked-source "$runtime/src/rows.rs" "a Rust source is a symbolic link"

# An include can name a mod.rs without its directory too. Its string is
# always read from the directory of the file that holds it, so it names one
# file: the tree is read, and the included module is compiled.
g checkout -q "$base" && g checkout -qb includes-bare-mod
printf '%s\n' '#[path = "suite/host.rs"]' 'mod suite_host;' >> "$lib"
put "$runtime/src/suite/host.rs" 'include!("mod.rs");'
tree_row includes-bare-mod "$runtime/src/suite/mod.rs" "compiled code includes a mod.rs by its bare name"
g checkout -q "$base" && g checkout -qb includes-parent-mod
printf '%s\n' '#[path = "../tests/outer/inner/host.rs"]' 'mod outer_host;' >> "$lib"
put "$runtime/tests/outer/inner/host.rs" 'include!("../mod.rs");'
tree_row includes-parent-mod "$runtime/tests/outer/mod.rs" "compiled code includes the mod.rs of the directory above"

# A manifest can name a target's root in more spellings than one line of
# `path = "..."` under a table. Each of these is a root that Cargo builds, and
# a tree with one gets no answer.
# manifest_row <branch> <the root, changed> <the spelling> <manifest line>...
manifest_row() {
  local name="$1" root="$2" what="$3"
  shift 3
  g checkout -q "$base" && g checkout -qb "$name"
  put "$runtime/Cargo.toml" "$@"
  tree_row "$name" "$root" "a manifest names a target's root as ${what}"
}
package_table=('[package]' 'name = "meerkat-runtime"')
manifest_row lib-single-quotes "$runtime/tests/root_rows.rs" "a string in single quotes" \
  "${package_table[@]}" '[lib]' "path = 'tests/root_rows.rs'"
manifest_row lib-inline-table "$runtime/tests/root_rows.rs" "an inline table" \
  'lib = { path = "tests/root_rows.rs" }' "${package_table[@]}"
manifest_row lib-dotted-key "$runtime/tests/root_rows.rs" "a dotted key" \
  'lib.path = "tests/root_rows.rs"' "${package_table[@]}"
manifest_row lib-quoted-key "$runtime/tests/root_rows.rs" "a quoted key" \
  "${package_table[@]}" '[lib]' '"path" = "tests/root_rows.rs"'
manifest_row lib-long-string "$runtime/tests/root_rows.rs" "a string in three quotes" \
  "${package_table[@]}" '[lib]' 'path = """tests/root_rows.rs"""'
manifest_row bin-single-quotes "$runtime/tests/tool_rows.rs" "a binary's string in single quotes" \
  "${package_table[@]}" '[[bin]]' 'name = "tool"' "path = 'tests/tool_rows.rs'"
manifest_row bin-inline-array "$runtime/tests/tool_rows.rs" "an inline array of binaries" \
  'bin = [{ name = "tool", path = "tests/tool_rows.rs" }]' "${package_table[@]}"
manifest_row build-single-quotes "$runtime/tests/build_rows.rs" "a build script in single quotes" \
  "${package_table[@]}" "build = 'tests/build_rows.rs'"
# TOML's escape for a slash, written in two pieces so that nothing that
# handles this file can take it for an escape of its own.
slash_escape='\'"u002F"
manifest_row build-escaped-string "$runtime/tests/build_rows.rs" "a build script in a string with an escape" \
  "${package_table[@]}" "build = \"tests${slash_escape}build_rows.rs\""

# The harness's manifest names the root of each of its tests. A test that it
# roots in another package's tests directory makes three kinds of file there
# the scenario test's own source: the root, a module the root declares, and a
# module it declares under a test cfg (the test is a test build). A root in a
# spelling that is not read refuses the tree here too.
# scenario_root_row <branch> <changed file> <what the tree holds> <harness manifest line>...
scenario_root_row() {
  local name="$1" changed="$2" what="$3"
  shift 3
  g checkout -q "$base" && g checkout -qb "$name"
  put tests/integration/Cargo.toml "$@"
  put "$runtime/tests/scenario_root.rs" 'mod scenario_child;' '#[cfg(test)]' 'mod scenario_rows;'
  put "$runtime/tests/scenario_child.rs" 'fn row() {}'
  put "$runtime/tests/scenario_rows.rs" 'fn row() {}'
  tree_row "$name" "$changed" "$what"
}
harness_table=('[package]' 'name = "meerkat-integration-tests"')
scenario_table=('[[test]]' 'name = "gpt_live_public_e2e"')
scenario_root='../../crates/meerkat-runtime/tests/scenario_root.rs'
rooted="the harness's manifest roots a test in another package"
scenario_root_row scenario-root "$runtime/tests/scenario_root.rs" "${rooted} (the root)" \
  "${harness_table[@]}" "${scenario_table[@]}" "path = \"${scenario_root}\""
scenario_root_row scenario-root-module "$runtime/tests/scenario_child.rs" "${rooted} (a module of the root)" \
  "${harness_table[@]}" "${scenario_table[@]}" "path = \"${scenario_root}\""
scenario_root_row scenario-root-test-module "$runtime/tests/scenario_rows.rs" "${rooted} (a module of the root under a test cfg)" \
  "${harness_table[@]}" "${scenario_table[@]}" "path = \"${scenario_root}\""
scenario_root_row scenario-root-single-quotes "$runtime/tests/scenario_root.rs" "${rooted}, as a string in single quotes" \
  "${harness_table[@]}" "${scenario_table[@]}" "path = '${scenario_root}'"
scenario_root_row scenario-root-inline-array "$runtime/tests/scenario_root.rs" "${rooted}, as an inline array of tests" \
  "test = [{ name = \"gpt_live_public_e2e\", path = \"${scenario_root}\" }]" "${harness_table[@]}"

# A file that is no .rs file can hold Rust that a program includes, and
# nothing shows which program does. A module that such a file declares under a
# test cfg is therefore read as compiled: here a harness test includes the
# file, and cfg(test) is set in it.
g checkout -q "$base" && g checkout -qb included-fragment
put "$runtime/src/fragment.inc" '#[cfg(test)]' 'mod fragment_rows;'
echo 'include!("../../../crates/meerkat-runtime/src/fragment.inc");' >> "$repo/tests/integration/tests/other.rs"
tree_row included-fragment "$runtime/src/fragment_rows.rs" \
  "a harness test includes a file that is no .rs file, which declares a module under a test cfg"

# A symbolic link that leads to Rust sources can mount them under another
# name, so a tree with one gets no answer: a linked directory with a module
# behind it, a link with another ending that compiled code includes, and a
# link to the tree's root, which leads to every source.
g checkout -q "$base" && g checkout -qb linked-directory
ln -s tests/linked_suite "$repo/$runtime/shared"
printf '%s\n' '#[path = "../shared/mod.rs"]' 'mod shared_suite;' >> "$lib"
tree_row linked-directory "$runtime/tests/linked_suite/mod.rs" "a symbolic link leads to a directory of Rust sources"
g checkout -q "$base" && g checkout -qb linked-include
mkdir -p "$repo/$runtime/gen"
ln -s ../tests/rows.rs "$repo/$runtime/gen/rows.inc"
echo 'include!("../gen/rows.inc");' >> "$lib"
tree_row linked-include "$runtime/tests/rows.rs" "a symbolic link with another ending leads to a Rust source"
g checkout -q "$base" && g checkout -qb linked-root
ln -s ../.. "$repo/$runtime/top"
tree_row linked-root "$runtime/tests/rows.rs" "a symbolic link leads to the tree's root"

# The helper reads the rows `git grep` prints. The caller's git configuration
# can change their form (a column after the line number, colour codes), and
# must not change the answer: here a binary rooted in the tests directory.
g checkout -q "$base" && g checkout -qb configured-grep
put "$runtime/Cargo.toml" "${package_table[@]}" '[[bin]]' 'name = "tool"' 'path = "tests/tool_rows.rs"'
g config grep.column true
g config color.grep always
tree_row configured-grep "$runtime/tests/tool_rows.rs" "the caller's git configuration changes the rows git grep prints"
g config --unset grep.column
g config --unset color.grep

# The same question asked of this checkout: the file whose names started
# those runs is in no program a scenario runs; the module that declares it
# and the scenarios' own source are. The helper refuses a tree it cannot
# read, so this row also fails for a change that brings into the tree one of
# the ways of mounting a file that the rows above name.
test_only="${ROOT}/scripts/live-gate-test-only"
if git -C "$ROOT" rev-parse --verify --quiet HEAD >/dev/null 2>&1; then
  out_of_build="$(cd "$ROOT" && "$test_only" HEAD \
    crates/meerkat-runtime/src/meerkat_machine_tests.rs \
    crates/meerkat-runtime/src/meerkat_machine/mod.rs \
    tests/integration/tests/gpt_live_public_e2e.rs)" \
    || fail "scripts/live-gate-test-only gave no answer for this checkout (its error is above)"
  [[ "$out_of_build" == crates/meerkat-runtime/src/meerkat_machine_tests.rs ]] \
    || fail "of the runtime's machine tests, the module that declares them and the scenarios' source, only the first should be in no program a scenario runs; got: ${out_of_build}"
else
  echo "live_gate_selftest: ${ROOT} is no git checkout; the row that asks about this checkout did not run" >&2
fi

# An unknown revision is an error, never "not live".
[[ "$(classify deadbeefdeadbeef)" == 2 ]] || fail "an unknown revision did not fail closed"

# The workflow hands the verdict its log through a secret filter, so every
# verdict case reads its log through that same filter.
workflow="${ROOT}/.github/workflows/live-gate.yml"
# sed takes the first filter and reads the others to the end: a `head -n 1`
# between the two would leave grep to die of SIGPIPE on a workflow with more.
gate_filter="$(grep -o "grep -v -E '[^']*'" "$workflow" | sed -n -e '1{' -e "s/^grep -v -E '//" -e "s/'\$//" -e 'p' -e '}' || true)"
[[ -n "$gate_filter" ]] || fail "live-gate.yml no longer filters the gate log with grep -v -E"
filtered() { grep -v -E "$gate_filter" "$1" > "$work/filtered.log" || true; }
run_verdict() {
  filtered "$1"
  set +e
  python3 "$verdict" "$work/filtered.log" "$2" >/dev/null 2>&1
  local status=$?
  set -e
  echo "$status"
}
section() { printf '==================== Test output for //:e2e_smoke_turbo_s_s%s (run 1 of 1):\n%s\n%s\n' "$1" "$2" "$(printf '=%.0s' $(seq 1 80))"; }

: > "$work/green.log"
[[ "$(run_verdict "$work/green.log" 0)" == 0 ]] || fail "a clean run was not GREEN"
[[ "$(run_verdict "$work/green.log" 1)" == 1 ]] || fail "a Bazel failure without test output did not fail the gate"
unfinished="$(python3 "$verdict" "$work/green.log" 1 || true)"
[[ "$unfinished" == *'BUILD/INFRASTRUCTURE NOT FINISHED'* && "$unfinished" != *RED* ]] \
  || fail "an unfinished build was assigned a scenario verdict"

# Execute the workflow's actual shell blocks with a stand-in launcher. The
# build's exit (including timeout 124) must survive logging, and its separate
# report must never manufacture a failed scenario. No provider or Bazel runs.
workflow_run() {
  awk -v id="$1" '
    $0 == "        id: " id { step = 1; next }
    step && /^      - / { exit }
    step && /^        run: \|/ { run = 1; next }
    run && /^          / { print substr($0, 11); next }
    run { exit }
  ' "$workflow"
}
fixture="$work/workflow"
mkdir -p "$fixture/scripts" "$fixture/out/live-gate"
cp "$verdict" "$fixture/scripts/live-gate-verdict"
cat > "$fixture/scripts/buildbuddy-dev" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$RUNNER_TEMP/argv"
printf 'ordinary build output\nAPI_KEY=fixture-only\nBearer fixture-only\n'
exit "${FIXTURE_EXIT:-0}"
SH
chmod +x "$fixture/scripts/buildbuddy-dev"
for step in build build_report scenarios; do
  workflow_run "$step" > "$fixture/$step.sh"
  [[ -s "$fixture/$step.sh" ]] || fail "missing workflow run block: $step"
done
run_workflow_block() {
  (cd "$fixture" && env -i PATH="$PATH" RUNNER_TEMP="$fixture/out" \
    GITHUB_STEP_SUMMARY="$fixture/summary" "$@" \
    bash --noprofile --norc -eo pipefail "$fixture/$workflow_step.sh")
}
workflow_step=build
for expected in 0 1 124; do
  actual=0
  run_workflow_block FIXTURE_EXIT="$expected" > "$fixture/output" 2>&1 || actual=$?
  [[ "$actual" == "$expected" ]] || fail "build exit $expected became $actual"
  [[ "$(head -n 1 "$fixture/out/argv")" == e2e-smoke-turbo-s-build ]] \
    || fail "build step did not use the build-only cohort"
  [[ "$(wc -l < "$fixture/out/argv" | tr -d ' ')" == 12 ]] || fail "build cohort changed"
  ! grep -Eq 'API_KEY|Bearer' "$fixture/out/live-gate/build.log" || fail "build log leaked fixture credentials"
done
cp "$fixture/out/argv" "$fixture/build-argv"
workflow_step=build_report
for outcome in failure cancelled skipped; do
  run_workflow_block BUILD_OUTCOME="$outcome" > "$fixture/output" 2>&1 \
    || fail "build outcome $outcome could not be reported"
  grep -q "BUILD NOT FINISHED ($outcome); scenarios NOT RUN; no scenario verdict" "$fixture/output" \
    || fail "build outcome $outcome was not distinguished from a scenario failure"
  ! grep -q RED "$fixture/output" || fail "build outcome $outcome was reported as RED"
done
workflow_step=scenarios
run_workflow_block OPENAI_API_KEY=fixture-only > "$fixture/output" 2>&1 \
  || fail "successful scenario workflow block failed"
[[ "$(head -n 1 "$fixture/out/argv")" == e2e-smoke-turbo-s ]] || fail "scenario launcher changed"
[[ "$(tail -n 1 "$fixture/out/argv")" == --check_up_to_date ]] || fail "scenario phase can rebuild artifacts"
sed '1d' "$fixture/build-argv" > "$fixture/build-targets"
sed '1d;$d' "$fixture/out/argv" > "$fixture/test-targets"
cmp -s "$fixture/build-targets" "$fixture/test-targets" || fail "build and scenario cohorts differ"
for scenario in 97 98 99 100 101 102 103 104 105 106 107; do
  grep -qxF "//:e2e_smoke_turbo_s_s${scenario}" "$fixture/test-targets" || fail "missing scenario S${scenario}"
done
section 104 "GPT_LIVE_VERDICT scenario=S104 verdict=provider_degraded exchange=e2" > "$work/void.log"
[[ "$(run_verdict "$work/void.log" 3)" == 3 ]] || fail "a provider-degraded-only run was not VOID"
{ section 104 "GPT_LIVE_VERDICT scenario=S104 verdict=provider_degraded exchange=e2"; section 101 "S101 deterministic checks failed"; } > "$work/red.log"
[[ "$(run_verdict "$work/red.log" 3)" == 1 ]] || fail "a real failure next to a void was not RED"
# The gate runs each target once, and Bazel then prints the bare target with
# no "(run N of M)" suffix (#1544's first full run reported its four real
# failures as "Bazel exited 3 without test output").
bare() { printf '==================== Test output for //:e2e_smoke_turbo_s_s%s:\n%s\n%s\n' "$1" "$2" "$(printf '=%.0s' $(seq 1 80))"; }
bare 103 "S103 deterministic checks failed" > "$work/bare-red.log"
[[ "$(run_verdict "$work/bare-red.log" 3)" == 1 ]] || fail "a single-run failure section was not parsed as RED"
bare_out="$(python3 "$verdict" "$work/bare-red.log" 3 2>/dev/null || true)"
grep -q '^RED  //:e2e_smoke_turbo_s_s103 run 1$' <<<"$bare_out" \
  || fail "a single-run failure section was not attributed to its target"
bare 104 "GPT_LIVE_VERDICT scenario=S104 verdict=provider_degraded exchange=e2" > "$work/bare-void.log"
[[ "$(run_verdict "$work/bare-void.log" 3)" == 3 ]] || fail "a single-run provider-degraded section was not VOID"

# The provider stalled after it started speaking: the recorded S98 section of
# run 39209102955 is VOID, and each near miss of its signature is RED.
stall="${ROOT}/scripts/tests/fixtures/live-gate/s98-provider-stall.log"
[[ "$(run_verdict "$stall" 3)" == 3 ]] || fail "the recorded S98 provider stall was not VOID"
filtered "$stall"
stall_out="$(python3 "$verdict" "$work/filtered.log" 3 2>/dev/null || true)"
grep -q '^VOID //:e2e_smoke_turbo_s_s98 run 1 (provider stalled after it started speaking)$' <<<"$stall_out" \
  || fail "the recorded S98 provider stall was not attributed to its target and reason"
{ cat "$stall"; section 101 "S101 deterministic checks failed"; } > "$work/stall-red.log"
[[ "$(run_verdict "$work/stall-red.log" 3)" == 1 ]] || fail "a real failure next to a provider stall was not RED"
{ cat "$stall"; section 104 "GPT_LIVE_VERDICT scenario=S104 verdict=provider_degraded exchange=e2"; } > "$work/stall-void.log"
[[ "$(run_verdict "$work/stall-void.log" 3)" == 3 ]] || fail "a provider stall next to a provider-degraded run was not VOID"

# A near miss is the recorded section with one edit: an awk program over the
# fixture, read twice so that `answer` holds the line of the last turn_started
# (the answer that stalled). An edit that changes nothing fails here rather
# than passing as RED for an unrelated reason. A control is an edit that keeps
# the signature, so it stays VOID.
edited() {
  local name="$1" program="$2" add="${3:-}"
  awk -v add="$add" 'NR == FNR { if (index($0, "kind: \"turn_started\"")) answer = FNR; next } '"$program" \
    "$stall" "$stall" > "$work/near-${name}.log"
  ! cmp -s "$stall" "$work/near-${name}.log" || fail "near miss ${name} left the recorded section unchanged"
}
near_miss() {
  edited "$1" "$3" "${4:-}"
  [[ "$(run_verdict "$work/near-$1.log" 3)" == 1 ]] || fail "near miss $1 was not RED: $2"
}
control() {
  edited "$1" "$3" "${4:-}"
  [[ "$(run_verdict "$work/near-$1.log" 3)" == 3 ]] || fail "control $1 was not VOID: $2"
}
# Insert `add` after everything the stalled answer logged, or at the start.
late='/ \.\.\. FAILED$/ { print add } { print }'
early='FNR == 2 { print add } { print }'
logged() { printf '2026-10-19T06:21:39.000000Z DEBUG %s: %s' "$1" "$2"; }
broker_target=meerkat_openai::public_live
observed() {
  logged "$broker_target" "public Live lowered a sideband observation observation=GptLiveBrokerObservation { kind: \"$1\", payload: \"<redacted>\" }"
}

# After the answer started, a provider that stalled leaves only the answer's
# transcript and snapshot deltas and its input clock. Any other observation
# the broker lowers is RED. The kinds are read from the broker's Debug arms,
# so a kind added later is covered when it is added.
broker=crates/meerkat-openai/src/gpt_live_broker.rs
pinned() { grep -qF -- "$2" "${ROOT}/$1" || fail "$1 no longer contains: $2 (update scripts/live-gate-verdict)"; }
pinned "$broker" '.debug_struct("GptLiveBrokerObservation")'
pinned "$broker" '.field("kind", &kind)'
arms="$(awk '/let kind = match self \{/ { f = 1; next } f && /^ *\};$/ { exit } f' "${ROOT}/${broker}")"
kinds="$(grep -o '"[a-z_]*"' <<<"$arms" | tr -d '"' || true)"
[[ -n "$kinds" && "$(wc -l <<<"$kinds")" -eq "$(grep -c 'Self::' <<<"$arms")" ]] \
  || fail "${broker}: expected one kind per GptLiveBrokerObservation arm (update this selftest)"
for kind in turn_started assistant_transcript_fragment turn_snapshot_delta provider_input_latency \
  user_speech_over_assistant assistant_playback_restorable; do
  grep -qx "$kind" <<<"$kinds" || fail "${broker} no longer lowers ${kind} (update scripts/live-gate-verdict)"
done
while read -r kind; do
  case "$kind" in
    assistant_transcript_fragment | turn_snapshot_delta | provider_input_latency)
      control "kind-${kind}" "the broker lowered ${kind} after the answer started" "$late" "$(observed "$kind")" ;;
    *) near_miss "kind-${kind}" "the broker lowered ${kind} after the answer started" "$late" "$(observed "$kind")" ;;
  esac
done <<<"$kinds"

# Any other line the broker logs after the answer started is RED too (a send,
# hold, release, acknowledgement, notice, transcription or input latency),
# except its reflected output audio. The messages are read from the broker's
# literals. The verdict knows a broker line by its tracing target or by its
# message prefix; each is checked without the other.
public_live=crates/meerkat-openai/src/public_live.rs
! grep -q 'target: "' "${ROOT}/${public_live}" \
  || fail "${public_live} sets a tracing target; its lines no longer carry ${broker_target} (update scripts/live-gate-verdict)"
messages="$(grep -o '"[^"]*public Live [^"]*"' "${ROOT}/${public_live}" | tr -d '"' | sed 's/{}/session context append/' | sort -u || true)"
[[ "$(wc -l <<<"$messages")" -ge 30 ]] || fail "${public_live}: fewer broker messages than expected (update this selftest)"
grep -qx 'public Live sideband reflected output audio' <<<"$messages" \
  || fail "${public_live} no longer logs reflected output audio (update scripts/live-gate-verdict)"
index=0
while read -r message; do
  index=$((index + 1))
  if [[ "$message" == "public Live sideband reflected output audio" ]]; then
    control "message-${index}" "$message" "$late" "$(logged "$broker_target" "$message frames=300")"
  else
    near_miss "message-${index}" "the broker logged after the answer started: $message" "$late" \
      "$(logged "$broker_target" "$message token=7")"
  fi
done <<<"$messages"
near_miss broker-target "a broker line without the message prefix" "$late" "$(logged "$broker_target" "a notice sent token=7")"
near_miss broker-prefix "a broker message from another module" "$late" \
  "$(logged "${broker_target}::notices" "public Live result cue sent token=7")"

# The answer itself: one fragment of it on the broker's own target, while the
# provider's reflected output kept arriving.
near_miss no-answer "the provider never started the answer" '!(FNR > answer && /kind: "assistant_transcript_fragment"/)'
near_miss answer-elsewhere "the answer's transcript was not the broker's" \
  'FNR > answer && /kind: "assistant_transcript_fragment"/ { sub(/ meerkat_openai::public_live: /, " meerkat_openai::public_live::replay: ") } { print }'
near_miss no-turn "the provider started no turn" '!/kind: "turn_started"/'
near_miss no-output-audio "no provider output audio after the answer started" \
  '!(FNR > answer && /public Live sideband reflected output audio /)'
near_miss ducked-before "the answer started into an unrestored duck" '!/kind: "assistant_playback_restorable"/'

# Anywhere in the run: a text-chat hold or release means the product measured
# the model's response as audible.
pinned "$public_live" "\"public Live text-chat context held: the model's response is audible\""
pinned "$public_live" '"public Live held text-chat context released"'
near_miss held-earlier "the product held text chat earlier in the run" "$early" \
  "$(logged "$broker_target" "public Live text-chat context held: the model's response is audible token=7")"
near_miss released-earlier "the product released held text chat earlier in the run" "$early" \
  "$(logged "$broker_target" "public Live held text-chat context released token=7")"

# The channel neither closed nor ended its observation stream. The run must log
# the adapter's target, and each scenario that enables it enables the close
# target too, so either end would show.
pinned crates/meerkat-live/src/lib.rs 'pub const LIVE_CLOSE_TRACE_TARGET: &str = "meerkat::live_close";'
pinned crates/meerkat/src/experimental_gpt_live.rs '"experimental live adapter observation stream ended"'
near_miss stream-ended "the observation stream ended during the answer" "$late" \
  "$(logged meerkat::experimental_gpt_live "experimental live adapter observation stream ended")"
near_miss closed "the channel closed during the answer" "$late" \
  "$(logged meerkat::live_close 'live close drain slice observed step="drain_slice"')"
near_miss no-adapter "the run does not log the adapter's target" '!/ meerkat::experimental_gpt_live: /'
filters="$(grep -o '"[^"]*meerkat::experimental_gpt_live=[^"]*"' "${ROOT}/tests/integration/tests/gpt_live_public_e2e.rs" || true)"
[[ -n "$filters" ]] || fail "gpt_live_public_e2e.rs: no scenario enables meerkat::experimental_gpt_live (update this selftest)"
! grep -v 'meerkat::live_close=' <<<"$filters" \
  || fail "gpt_live_public_e2e.rs: a scenario enables meerkat::experimental_gpt_live without meerkat::live_close"

# The browser's evidence: packets kept arriving and decoded to silence with a
# working track processor. Decoded frames are counted on the raw remote track,
# ahead of the playback gate, so a duck cannot silence them.
pinned tests/integration/tests/support/gpt_live_e2e.rs \
  '"timed out waiting for spoken output; decoded_frames={decoded_frames}, decoded_non_silent_frames={decoded_non_silent_frames}, max_decoded_rms={max_decoded_rms:.6}, processor_supported={processor_supported}, processor_errors={processor_errors}, sampled_frames={sampled_frames}, non_silent_frames={non_silent_frames}, max_rms={max_rms:.6}, bytes_received={bytes_received}, packets_received={packets_received}, total_audio_energy={total_audio_energy:?}, total_samples_received={total_samples_received:?}"'
harness=tests/live_smoke/browser/harness/gpt-live-peer-e2e.mjs
pinned "$harness" 'new MediaStreamTrackProcessor({ track: event.track })'
pinned "$harness" 'remoteAudio.decodedNonSilentFrames += audioData.numberOfFrames;'
pinned "$harness" 'inboundAudio.packets_received += Number(report.packetsReceived || 0);'
pinned "$harness" "['total_audio_energy', report.totalAudioEnergy],"
pinned "$harness" 'inboundAudio[key] = (inboundAudio[key] ?? 0) + value;'
near_miss audible "the browser decoded audible frames" '{ sub(/ decoded_non_silent_frames=0,/, " decoded_non_silent_frames=7200,"); print }'
near_miss audible-gated "the gated analyser heard audible frames" '{ sub(/ non_silent_frames=0,/, " non_silent_frames=3,"); print }'
near_miss no-processor "the browser could not decode the track" '{ sub(/ processor_supported=true,/, " processor_supported=false,"); print }'
near_miss processor-errors "the track processor failed" '{ sub(/ processor_errors=0,/, " processor_errors=1,"); print }'
near_miss no-track "the remote track delivered no frame" '{ sub(/ decoded_frames=[0-9]+,/, " decoded_frames=0,"); print }'
near_miss no-packets "no RTP packet arrived" '{ sub(/ packets_received=[0-9]+,/, " packets_received=0,"); print }'
near_miss energy "the received audio carried energy" \
  '{ sub(/ total_audio_energy=Some\(0\.0\),/, " total_audio_energy=Some(0.25),"); print }'
near_miss energy-unmeasured "the browser reported no audio energy" \
  '{ sub(/ total_audio_energy=Some\(0\.0\),/, " total_audio_energy=None,"); print }'
near_miss other-timeout "a timeout other than spoken output" \
  '{ sub(/timed out waiting for spoken output;/, "timed out waiting for provider events;"); print }'

# The setup-buildbuddy-ci composite action reads BUILDBUDDY_API_KEY from the
# job environment; a step-level env never reaches it (#1544's first runs
# failed at "Require BuildBuddy API key" with the secret configured).
job_env="$(awk '/^    env:$/{f=1; next} f && /^    [a-z]/{exit} f' "$workflow")"
grep -q '^      BUILDBUDDY_API_KEY: \${{ secrets.BUILDBUDDY_API_KEY }}$' <<<"$job_env" \
  || fail "live-gate.yml must set BUILDBUDDY_API_KEY in the job env for setup-buildbuddy-ci"

# Gate outputs live outside the workspace: the turbo-s targets take workspace
# files as inputs, and a log growing while Bazel hashes it failed every target
# with Exit 34 (#1544, digest mismatch on live-gate.log). Every redirect or
# tee in the workflow writes under $RUNNER_TEMP, and the runfiles glob never
# takes a log.
if grep -nE '(>>?|tee)[[:space:]]+"?[^"$[:space:]|]' "$workflow" | grep -v 'GITHUB_OUTPUT\|GITHUB_STEP_SUMMARY\|/dev/null' ; then
  fail "live-gate.yml writes a file outside \$RUNNER_TEMP (inside the workspace)"
fi
grep -q 'tee "\$out/live-gate.log"' "$workflow" \
  || fail "live-gate.yml must tee the gate log to \$RUNNER_TEMP/live-gate"
grep -q 'out="\${RUNNER_TEMP}/live-gate"' "$workflow" \
  || fail "live-gate.yml must root its outputs at \$RUNNER_TEMP/live-gate"
# runfiles_exclude_logs <BUILD file>: whether its workspace_runfiles rule
# excludes logs. The awk reads the rule and decides, and nothing reads the
# rule after it on a pipe. A `grep -q` there left at the first match while
# the awk was still writing the rule, the awk died of SIGPIPE, and under
# `set -o pipefail` that failed the check on a rule that does exclude logs:
# now and then on the rule in BUILD.bazel, every time on a longer one.
runfiles_exclude_logs() {
  awk '
    /name = "workspace_runfiles"/ { in_rule = 1 }
    in_rule && /^\)/ { exit }
    in_rule && index($0, "\"**/*.log\"") { found = 1 }
    END { exit found ? 0 : 1 }
  ' "$1"
}
runfiles_exclude_logs "${ROOT}/BUILD.bazel" \
  || fail "workspace_runfiles must exclude logs so a stray log is never a test input"

# The check on rules of its own making. The rule in BUILD.bazel is one label
# for every package and grows with the workspace, so a rule that excludes
# logs must pass at any length: this one is longer than a pipe holds (64 KiB
# on Linux), with the log line near its start. A rule without the line is
# refused, and so is one whose only log line stands in another rule.
# write_runfiles_rule <file> <log line: yes|no> <labels>
write_runfiles_rule() {
  local file="$1" logs="$2" labels="$3" label
  {
    printf 'filegroup(\n    name = "workspace_runfiles",\n    srcs = ["BUILD.bazel"] + glob(\n        ["**/*"],\n        exclude = [\n            ".git/**",\n'
    if [[ "$logs" == yes ]]; then printf '            "**/*.log",\n'; fi
    printf '            "**/BUILD.bazel",\n        ],\n    ) + [\n'
    for ((label = 0; label < labels; label++)); do
      printf '        "//crates/crate-%05d:package_runfiles",\n' "$label"
    done
    printf '    ],\n)\n'
  } > "$file"
}
write_runfiles_rule "$work/long-rule-with-logs.bazel" yes 4000
[[ "$(wc -c < "$work/long-rule-with-logs.bazel")" -gt 131072 ]] \
  || fail "the long workspace_runfiles rule of this test is not longer than two pipe buffers"
runfiles_exclude_logs "$work/long-rule-with-logs.bazel" \
  || fail "a workspace_runfiles rule longer than a pipe holds was refused although it excludes logs"
write_runfiles_rule "$work/long-rule-without-logs.bazel" no 4000
! runfiles_exclude_logs "$work/long-rule-without-logs.bazel" \
  || fail "a workspace_runfiles rule that does not exclude logs was accepted"
{
  cat "$work/long-rule-without-logs.bazel"
  printf 'filegroup(\n    name = "other_files",\n    srcs = glob(["**/*"], exclude = [\n            "**/*.log",\n    ]),\n)\n'
} > "$work/logs-in-another-rule.bazel"
! runfiles_exclude_logs "$work/logs-in-another-rule.bazel" \
  || fail "a log exclusion that stands in another rule was read as workspace_runfiles' own"

# The row jobs. A pull request that adds or changes an OpenAI row of the
# model catalog gets two more jobs: catalog-rows names the rows and is given
# no secret, and catalog-row-requests sends each of them one live request.
# Both are read by their structure: the lines of the job, and of the step,
# that a rule is about, without comment lines. A line that stands only in a
# comment, or in another job, satisfies nothing.
# job_lines <workflow> <job id>
job_lines() {
  awk -v job="  $2:" '
    $0 == job { inside = 1; next }
    inside && $0 ~ /^[[:space:]]*(#.*)?$/ { next }
    inside && (/^[^ ]/ || /^ [^ ]/ || /^  [^ ]/) { exit }
    inside { print }
  ' "$1"
}
# step_lines <workflow> <job id> <step name>: the lines of one step of a job
# after the line that names it. Nothing reads the job's lines on a pipe (see
# runfiles_exclude_logs above).
step_lines() {
  job_lines "$1" "$2" > "$work/job-lines.txt"
  awk -v step="      - name: $3" '
    $0 == step { inside = 1; next }
    inside && /^      - / { exit }
    inside { print }
  ' "$work/job-lines.txt"
}
# has_line <lines> <line>: one of the lines is this line, whole.
has_line() { grep -q -x -F -- "$2" <<<"$1"; }
# has_part <lines> <words>: one of the lines holds these words.
has_part() { grep -q -F -- "$2" <<<"$1"; }
# job_keys <job's lines>: the keys of the job and of its steps, in order: a
# line indented four or eight spaces that begins a key, and a step's first
# line, each cut after its key.
job_keys() {
  awk '
    match($0, /^(    |        )[A-Za-z_-]+:/) || match($0, /^      - [A-Za-z_-]+:/) { print substr($0, 1, RLENGTH) }
  ' <<<"$1"
}
# top_block <workflow> <key>: the workflow's block of that key at its top
# level: the line at the first column that begins the key and the lines
# under it, up to the next line at the first column, without comment and
# blank lines.
top_block() {
  awk -v key="$2:" '
    /^[[:space:]]*(#.*)?$/ { next }
    /^[^[:space:]]/ { inside = (index($0, key) == 1) }
    inside { print }
  ' "$1"
}
lane="${ROOT}/tests/integration/tests/e2e_models_lane.rs"
# row_jobs_defect <workflow>: the first rule of the row jobs that the
# workflow breaks, in words, or nothing. Every rule is one `|| { echo ...;
# return; }`, and every rule is held by an edited workflow below: with the
# rule taken out, that workflow is accepted and this self-test fails.
# shellcheck disable=SC2016
row_jobs_defect() {
  local file="$1" rows requests step lines words row_filter sample
  rows="$(job_lines "$file" catalog-rows)"
  requests="$(job_lines "$file" catalog-row-requests)"

  # What starts the workflow and what its token may do. The block `on` at
  # the workflow's top level is a pull request's four events. The word
  # `permissions` stands on one line of the file, comment lines aside, the
  # one at the top level, and the block under it is `contents: read` alone:
  # no job has a block of its own.
  [[ "$(top_block "$file" on)" == $'on:\n  pull_request:\n    types:\n      - opened\n      - synchronize\n      - reopened\n      - ready_for_review' ]] \
    || { echo "the workflow is not started by pull_request with the four types the self-test holds"; return; }
  lines="$(grep -F -- 'permissions' "$file" | grep -v -E '^[[:space:]]*#' || true)"
  [[ "$lines" == 'permissions:' && "$(top_block "$file" permissions)" == $'permissions:\n  contents: read' ]] \
    || { echo "the workflow's permissions are not contents: read alone, in one block at its top level"; return; }

  # The word `secrets`, in any case and in any form of an expression, stands
  # on these lines of the file and on no other, comment lines aside: a key
  # given to the workflow, to another job or to another step adds a line.
  lines="$(grep -i -F -- 'secrets' "$file" | grep -v -E '^[[:space:]]*#' || true)"
  [[ "$lines" == $'      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n          OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}\n              echo "::error::The live gate needs repository secret ${key}; a pull request from a fork has no secrets, so a maintainer must run the gate from a branch of this repository."\n          OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}\n          HAS_OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY != \'\' }}\n            echo "::error::The live gate needs repository secret OPENAI_API_KEY; a pull request from a fork has no secrets, so a maintainer must run the gate from a branch of this repository."\n          OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}' ]] \
    || { echo "the workflow names a secret on a line that is not one of the lines the self-test holds"; return; }
  # The steps of the two jobs, by their first lines and in order: a step
  # that is added, renamed, removed or moved changes these lists, and so
  # does a job that is not there.
  [[ "$(grep -E '^      - ' <<<"$rows")" == $'      - name: Checkout pull request head\n      - name: Name the catalog rows the change touches' ]] \
    || { echo "the steps of catalog-rows are not the ones the self-test holds"; return; }
  [[ "$(grep -E '^      - ' <<<"$requests")" == $'      - name: Checkout pull request head\n      - name: Require credentialed inputs\n      - name: Setup Rust\n      - name: Install nextest\n      - name: Build the per-model lane\n      - name: Check the row selection without a key\n      - name: Send each row one live request\n      - name: Say what the requests proved\n      - name: Upload the row request log' ]] \
    || { echo "the steps of catalog-row-requests are not the ones the self-test holds"; return; }
  # The keys of the two jobs and of their steps: an `if` or a
  # `continue-on-error` on a job or a step would turn a script that failed
  # or did not run into "no row", or a failed request into a green job.
  [[ "$(job_keys "$rows")" == $'    name:\n    runs-on:\n    timeout-minutes:\n    outputs:\n    steps:\n      - name:\n        uses:\n        with:\n      - name:\n        id:\n        shell:\n        env:\n        run:' ]] \
    || { echo "the keys of catalog-rows or of its steps are not the ones the self-test holds"; return; }
  [[ "$(job_keys "$requests")" == $'    name:\n    needs:\n    if:\n    runs-on:\n    timeout-minutes:\n    env:\n    steps:\n      - name:\n        uses:\n      - name:\n        shell:\n        env:\n        run:\n      - name:\n        uses:\n      - name:\n        uses:\n        with:\n        env:\n      - name:\n        shell:\n        run:\n      - name:\n        shell:\n        run:\n      - name:\n        timeout-minutes:\n        shell:\n        env:\n        run:\n      - name:\n        if:\n        shell:\n        env:\n        run:\n      - name:\n        if:\n        uses:\n        with:' ]] \
    || { echo "the keys of catalog-row-requests or of its steps are not the ones the self-test holds"; return; }

  # The job that names the rows: a timeout of its own, the row list as its
  # output, read off scripts/catalog-rows-changed, and a script that fails
  # is never "no row".
  grep -q -E '^    timeout-minutes: [0-9]+$' <<<"$rows" || { echo "catalog-rows has no timeout of its own"; return; }
  has_line "$rows" '      rows: ${{ steps.rows.outputs.rows }}' \
    || { echo "catalog-rows does not give the row list as its output"; return; }
  step="$(step_lines "$file" catalog-rows 'Name the catalog rows the change touches')"
  has_line "$step" '        id: rows' || { echo "the step that names the rows is not the step the output reads"; return; }
  has_part "$step" 'scripts/catalog-rows-changed --plan openai "$BASE_SHA" "$HEAD_SHA" > "$out/plan.txt"' \
    || { echo "catalog-rows does not read the changed rows off scripts/catalog-rows-changed"; return; }
  has_line "$step" '          rows="$(scripts/catalog-rows-changed --to-send openai "$BASE_SHA" "$HEAD_SHA")"' \
    || { echo "catalog-rows does not read the rows to send off scripts/catalog-rows-changed"; return; }
  has_line "$step" '          echo "rows=${rows}" >> "$GITHUB_OUTPUT"' \
    || { echo "catalog-rows does not write the rows to send as its output"; return; }
  has_part "$step" 'refusing to say that the change touches no row' \
    || { echo "catalog-rows does not say that rows it cannot read are not no row"; return; }
  has_line "$step" '            exit 1' || { echo "catalog-rows does not fail when the rows cannot be read"; return; }

  # The job that sends them: after the first, only with a row to answer for,
  # under a name and a timeout of its own.
  has_line "$requests" '    needs: catalog-rows' || { echo "catalog-row-requests does not wait for catalog-rows"; return; }
  has_line "$requests" "    if: \${{ needs.catalog-rows.outputs.rows != '' }}" \
    || { echo "catalog-row-requests can start without a row to answer for"; return; }
  grep -q -E '^    name: .+$' <<<"$requests" && ! has_line "$requests" '    name: Live gate' \
    || { echo "catalog-row-requests has no name of its own"; return; }
  grep -q -E '^    timeout-minutes: [0-9]+$' <<<"$requests" || { echo "catalog-row-requests has no timeout of its own"; return; }

  # The guard against a pull request from a fork: it is told only whether
  # the secret is set (the line is one of the secrets lines above), and it
  # fails the job when it is not.
  step="$(step_lines "$file" catalog-row-requests 'Require credentialed inputs')"
  has_line "$step" '          if [[ "$HAS_OPENAI_API_KEY" != "true" ]]; then' \
    || { echo "the guard against a pull request from a fork does not ask whether the secret is set"; return; }
  has_line "$step" '            exit 1' || { echo "the guard against a pull request from a fork does not fail the job"; return; }

  # The request step: the key, the row list in the lane's variable, a timeout
  # of its own, the lane's chat roundtrip alone, once, and a log without a
  # line that could carry a credential, whole or masked.
  step="$(step_lines "$file" catalog-row-requests 'Send each row one live request')"
  has_line "$step" '          OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}' \
    || { echo "the request step is not given the provider key"; return; }
  has_line "$step" '          MEERKAT_E2E_MODELS_ROWS: ${{ needs.catalog-rows.outputs.rows }}' \
    || { echo "the request step does not give the lane its row list"; return; }
  grep -q -E '^        timeout-minutes: [0-9]+$' <<<"$step" || { echo "the request step has no timeout of its own"; return; }
  for words in '-p meerkat-integration-tests --test e2e_models_lane' '--run-ignored ignored-only' \
    "-E 'test(=chat_roundtrip_all_models)'" '--no-tests=fail' '--retries 0' '--no-capture'; do
    has_part "$step" "$words" || { echo "the request step does not run the lane with ${words}"; return; }
  done
  has_part "$step" '| tee "$out/rows.log"' || { echo "the request step does not keep its log"; return; }
  has_line "$step" '          echo "$status" > "$out/exit.txt"' || { echo "the request step does not keep its exit status"; return; }
  has_line "$step" '          exit "$status"' || { echo "the request step does not end with the lane's exit status"; return; }
  # The filter of the step, if it has one: no filter lets every line through.
  row_filter="$(sed -n "s/.*grep --line-buffered -v -E '\([^']*\)'.*/\1/p" <<<"$step")"
  for sample in 'the key sk-test-0123 was refused' 'Authorization: Bearer abc' \
    'Incorrect key provided: ab12*********cd34.' 'the variable OPENAI_API_KEY is unset' 'flag --secret-env=NAME'; do
    [[ -n "$row_filter" ]] && ! grep -q -v -E -- "$row_filter" <<<"$sample" \
      || { echo "the request step's filter lets through: ${sample}"; return; }
  done
  for sample in 'SENT model=gpt-5.5 provider=openai result=passed' \
    'NOT SENT model=gpt-5.5 provider=openai reason=missing_api_key' 'ROWS named=1 sent=1'; do
    grep -q -v -E -- "$row_filter" <<<"$sample" || { echo "the request step's filter drops the lane's line: ${sample}"; return; }
  done

  # The lane's rows on its own row list run first and without a key, and
  # the verdict is read off the lane's lines by scripts/catalog-rows-verdict,
  # also when the request step failed or was cut.
  step="$(step_lines "$file" catalog-row-requests 'Check the row selection without a key')"
  has_part "$step" "-E 'test(/^named_rows_/)'" || { echo "catalog-row-requests does not run the lane's rows on its row list"; return; }
  has_part "$step" '--no-tests=fail' || { echo "the lane's rows on its row list may be no row at all"; return; }
  step="$(step_lines "$file" catalog-row-requests 'Say what the requests proved')"
  has_line "$step" '        if: ${{ always() }}' || { echo "the verdict is not said when the request step failed or was cut"; return; }
  has_line "$step" '          ROWS: ${{ needs.catalog-rows.outputs.rows }}' \
    || { echo "the verdict is not asked about the rows the first job named"; return; }
  has_part "$step" 'scripts/catalog-rows-verdict "$ROWS" "$out/rows.log" "$status" | tee "$out/verdict.txt"' \
    || { echo "catalog-row-requests is not decided by the lane's lines"; return; }
  has_line "$step" '          exit "$verdict_exit"' || { echo "the verdict does not decide the job"; return; }

  # A workflow expression stands in the value of one of these keys, and
  # never in a line of a `run` block, whatever that line begins with: the
  # row list is read off the pull request's own files.
  lines="$(grep -F -- '${{' <<<"${rows}"$'\n'"${requests}" | grep -v -E '^ +(if|rows|name|path|[A-Z][A-Z0-9_]*): ' || true)"
  [[ -z "$lines" ]] || { echo "a workflow expression stands under a key that is none of the listed ones: ${lines}"; return; }
  lines="$(awk '
    /^        run: \|/ { in_run = 1; next }
    in_run && match($0, /^ */) && RLENGTH <= 8 { in_run = 0 }
    in_run && index($0, "${{") { print }
  ' <<<"${rows}"$'\n'"${requests}")"
  [[ -z "$lines" ]] || { echo "a line of a run block of a row job holds a workflow expression: ${lines}"; return; }
}
defect="$(row_jobs_defect "$workflow")"
[[ -z "$defect" ]] || fail "live-gate.yml: ${defect}"

# What the workflow names in the lane is in the lane: the variable the row
# list goes into, the test the request step runs, and rows for the keyless
# step to select.
grep -q -x -F 'const ROWS_VAR: &str = "MEERKAT_E2E_MODELS_ROWS";' "$lane" \
  || fail "the per-model lane no longer reads its row list from MEERKAT_E2E_MODELS_ROWS"
grep -q -x -F 'async fn chat_roundtrip_all_models() {' "$lane" \
  || fail "the per-model lane no longer has the test chat_roundtrip_all_models"
grep -q -E '^fn named_rows_[a-z_]+\(\) \{$' "$lane" \
  || fail "the per-model lane has no test whose name starts with named_rows_"

# Each rule on a workflow that breaks it: the file with one edit is refused.
# refused <what the edit does> <a command that prints the edited workflow>
refused() {
  local what="$1"
  shift
  "$@" "$workflow" > "$work/edited.yml"
  ! cmp -s "$workflow" "$work/edited.yml" || fail "the edit that ${what} changed nothing"
  [[ -n "$(row_jobs_defect "$work/edited.yml")" ]] || fail "a live-gate.yml that ${what} was accepted"
}
# add_after <line> <lines to add, a backslash and n between them> <workflow>
add_after() { awk -v line="$1" -v added="$2" '{ print } $0 == line { print added }' "$3"; }
# add_before <line> <lines to add, a backslash and n between them> <workflow>
add_before() { awk -v line="$1" -v added="$2" '$0 == line { print added } { print }' "$3"; }
# in_job <job id> <awk statement> <workflow>: the statement, run on each line
# of that job.
in_job() {
  awk -v job="  $1:" '
    /^  [a-z][a-z-]*:$/ { at_job = $0 }
    at_job == job { '"$2"' }
    { print }
  ' "$3"
}
# in_step <job id> <step name> <awk statement> <workflow>: the statement, run
# on each line of that step of that job.
in_step() {
  awk -v job="  $1:" -v step="      - name: $2" '
    /^  [a-z][a-z-]*:$/ { at_job = $0; at_step = "" }
    /^      - name: / { at_step = $0 }
    at_job == job && at_step == step { '"$3"' }
    { print }
  ' "$4"
}
names='Name the catalog rows the change touches'
guard='Require credentialed inputs'
request='Send each row one live request'
keyless='Check the row selection without a key'
verdict_step='Say what the requests proved'
# shellcheck disable=SC2016
key_line='          OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}'

# What starts the workflow and what its token may do.
refused "starts the workflow on another event" \
  sed -e 's/^  pull_request:$/  pull_request_target:/'
refused "gives the workflow's token one more permission" \
  add_after '  contents: read' '  id-token: write'
refused "gives the scenarios job a permissions block of its own" \
  add_after '    name: Live gate' "    permissions:\n      contents: write"

# The word `secrets` in every place of the file and in every form an
# expression can take.
refused "gives the provider key to the whole workflow" \
  add_after '  contents: read' "\nenv:\n${key_line:8}"
refused "gives the provider key to another job" \
  awk -v key="$key_line" '
    { print }
    END {
      print ""; print "  catalog-extra:"; print "    name: Catalog extra"; print "    runs-on: ubuntu-24.04"
      print "    timeout-minutes: 5"; print "    steps:"; print "      - name: One step"; print "        shell: bash"
      print "        env:"; print key; print "        run: echo done"
    }
  '
refused "gives the provider key to the whole row job" \
  add_after '      CARGO_TERM_COLOR: never' "${key_line:4}"
refused "gives the provider key to the build step too" \
  add_after '      - name: Build the per-model lane' "        env:\n${key_line}"
refused "gives a secret to the job that names the rows" \
  add_after '        id: rows' "        env:\n${key_line}"
refused "names the secret by an index" \
  add_after '        id: rows' "        env:\n          OPENAI_API_KEY: \${{ secrets['OPENAI_API_KEY'] }}"
refused "names the secrets in capitals" \
  add_after '        id: rows' "        env:\n          OPENAI_API_KEY: \${{ SECRETS.OPENAI_API_KEY }}"
refused "gives every secret to the build step" \
  add_after '      - name: Build the per-model lane' "        env:\n          ALL_SECRETS: \${{ toJSON(secrets) }}"
refused "gives the guard the key itself" \
  sed -e "s|HAS_OPENAI_API_KEY: \${{ secrets.OPENAI_API_KEY != '' }}|HAS_OPENAI_API_KEY: \${{ secrets.OPENAI_API_KEY }}|"

# The steps of the two jobs: a step that is none of the listed ones (one
# before the verdict could write the log and the exit status itself, one
# before the build could put another program in the wrapper's place), a
# listed step under another name, and steps in another order.
refused "adds a step before the verdict" \
  add_before "      - name: ${verdict_step}" "      - name: Tidy the log\n        shell: bash\n        run: echo tidy\n"
refused "adds a step before the build" \
  add_before '      - name: Build the per-model lane' "      - name: Prepare the wrapper\n        shell: bash\n        run: echo wrapper\n"
refused "adds a step to the job that names the rows" \
  add_before "      - name: ${names}" "      - name: One more step\n        shell: bash\n        run: echo more\n"
refused "gives the first job's checkout another name" \
  in_job catalog-rows 'sub(/- name: Checkout pull request head$/, "- name: Checkout")'
refused "gives the row job's upload another name" \
  in_job catalog-row-requests 'sub(/- name: Upload the row request log$/, "- name: Upload the log")'
refused "gives the verdict step another name" \
  sed -e "s|^      - name: ${verdict_step}\$|      - name: Say what was proved|"
# The row job's toolchain step, moved above its guard.
refused "builds before the guard against a pull request from a fork" \
  awk '
    { lines[NR] = $0 }
    $0 == "  catalog-row-requests:" { job = NR }
    job && !guard && $0 == "      - name: Require credentialed inputs" { guard = NR }
    job && !setup && $0 == "      - name: Setup Rust" { setup = NR }
    END {
      for (at = 1; at <= NR; at++) {
        if (at == guard) { print lines[setup]; print lines[setup + 1]; print "" }
        if (setup && (at == setup || at == setup + 1)) continue
        print lines[at]
      }
    }
  '

# The keys of the two jobs and of their steps: a key that is none of the
# listed ones, and a listed key that is gone.
refused "lets the step that names the rows fail without failing the job" \
  add_after '        id: rows' '        continue-on-error: true'
refused "lets the job that names the rows fail without failing the run" \
  add_after '    name: Catalog rows changed' '    continue-on-error: true'
refused "skips the step that names the rows" \
  add_after '        id: rows' "        if: \${{ false }}"
refused "skips the job that names the rows" \
  add_after '    name: Catalog rows changed' "    if: \${{ false }}"
refused "lets the request step fail without failing the job" \
  add_after "      - name: ${request}" '        continue-on-error: true'
refused "starts the row job whatever the first job named" \
  sed -e "/^    if: \${{ needs.catalog-rows.outputs.rows != '' }}\$/d"

# The job that names the rows.
refused "gives the first job a timeout that is no number" \
  in_job catalog-rows 'sub(/^    timeout-minutes: [0-9]+$/, "    timeout-minutes: none")'
refused "keeps the row list out of the first job's output" \
  sed -e '/^      rows: \${{ steps.rows.outputs.rows }}$/d'
refused "gives the step that names the rows another id" \
  in_step catalog-rows "$names" 'sub(/^        id: rows$/, "        id: list")'
refused "reads the changed rows of another provider" \
  in_step catalog-rows "$names" 'sub(/--plan openai/, "--plan gemini")'
refused "reads the rows to send of another provider" \
  in_step catalog-rows "$names" 'sub(/--to-send openai/, "--to-send gemini")'
refused "writes the rows to send under another output name" \
  in_step catalog-rows "$names" 'sub(/echo "rows=/, "echo \"list=")'
refused "no longer says that rows it cannot read are not no row" \
  in_step catalog-rows "$names" 'sub(/refusing to say that the change touches no row/, "the change touches no row")'
refused "goes on when the rows cannot be read" \
  in_step catalog-rows "$names" 'sub(/^            exit 1$/, "            exit 0")'

# The job that sends them.
refused "lets the row job wait for another job" \
  in_job catalog-row-requests 'sub(/^    needs: catalog-rows$/, "    needs: live-gate")'
refused "starts the row job when there is no row to answer for" \
  in_job catalog-row-requests 'sub(/rows != \047\047/, "rows == \047\047")'
refused "gives the row job the scenarios job's name" \
  in_job catalog-row-requests 'sub(/^    name: Catalog row live requests$/, "    name: Live gate")'
refused "gives the row job a timeout that is no number" \
  in_job catalog-row-requests 'sub(/^    timeout-minutes: [0-9]+$/, "    timeout-minutes: none")'
refused "lets the guard pass without the secret" \
  in_step catalog-row-requests "$guard" 'sub(/!= "true"/, "== \"never\"")'
refused "lets the guard only warn" \
  in_step catalog-row-requests "$guard" 'sub(/^            exit 1$/, "            exit 0")'

# The request step.
refused "gives the provider key to the verdict step and not to the request step" \
  awk -v key="$key_line" '
    /^  [a-z][a-z-]*:$/ { at_job = $0 }
    at_job == "  catalog-row-requests:" && $0 == key { next }
    { print }
    at_job == "  catalog-row-requests:" && $0 == "          ROWS: ${{ needs.catalog-rows.outputs.rows }}" { print key }
  '
refused "names the lane's row list only in a comment" \
  sed -e 's|^          MEERKAT_E2E_MODELS_ROWS: |          # MEERKAT_E2E_MODELS_ROWS: |'
refused "gives the request step a timeout that is no number" \
  in_step catalog-row-requests "$request" 'sub(/^        timeout-minutes: [0-9]+$/, "        timeout-minutes: none")'
refused "runs another lane's target" \
  in_step catalog-row-requests "$request" 'sub(/--test e2e_models_lane/, "--test e2e_live_lane")'
refused "runs no ignored test, so none of the lane" \
  in_step catalog-row-requests "$request" 'sub(/ --run-ignored ignored-only/, "")'
refused "runs another test of the lane" \
  in_step catalog-row-requests "$request" 'sub(/test[(]=chat_roundtrip_all_models[)]/, "test(=effort_levels_accepted)")'
refused "lets a run of no test pass" \
  in_step catalog-row-requests "$request" 'sub(/ --no-tests=fail/, "")'
refused "lets a request be sent a second time" \
  in_step catalog-row-requests "$request" 'sub(/ --retries 0/, "")'
refused "captures the lane's lines" \
  in_step catalog-row-requests "$request" 'sub(/--no-capture /, "")'
refused "keeps no log of the requests" \
  in_step catalog-row-requests "$request" 'sub(/ [|] tee "[$]out\/rows.log"/, "")'
refused "keeps no exit status of the requests" \
  in_step catalog-row-requests "$request" 'sub(/echo "[$]status" > "[$]out\/exit.txt"/, "true")'
refused "ends the request step green whatever the lane said" \
  in_step catalog-row-requests "$request" 'sub(/^          exit "[$]status"$/, "          exit 0")'
refused "writes the row log unfiltered" \
  in_step catalog-row-requests "$request" 'sub(/[|] grep --line-buffered -v -E [^|]*[|][^|]*[|][^|]*[|][^|]*[|][^|]*[|] tee/, "| tee")'
refused "leaves a key in the row log" \
  in_step catalog-row-requests "$request" 'sub(/sk-[|]/, "")'
refused "leaves a bearer token in the row log" \
  in_step catalog-row-requests "$request" 'sub(/Bearer[|]/, "")'
refused "leaves a key's variable in the row log" \
  in_step catalog-row-requests "$request" 'sub(/API_KEY[|]/, "")'
refused "leaves a secret flag in the row log" \
  in_step catalog-row-requests "$request" 'sub(/secret-env[|]/, "")'
refused "leaves a masked key in the row log" \
  in_step catalog-row-requests "$request" 'sub(/[|]\[[*]\]\[[*]\]\[[*]\]/, "")'
refused "drops the lane's own lines from the row log" \
  in_step catalog-row-requests "$request" 'sub(/secret-env[|]/, "secret-env|SENT|")'
refused "drops from the row log the lane's line for a row that was sent" \
  in_step catalog-row-requests "$request" 'sub(/secret-env[|]/, "secret-env|result=|")'
refused "drops from the row log the lane's line for a row that was not sent" \
  in_step catalog-row-requests "$request" 'sub(/secret-env[|]/, "secret-env|reason=|")'
refused "drops from the row log the lane's count of rows" \
  in_step catalog-row-requests "$request" 'sub(/secret-env[|]/, "secret-env|ROWS named|")'

# The keyless step and the verdict step.
refused "runs other rows than the lane's rows on its row list" \
  in_step catalog-row-requests "$keyless" 'sub(/named_rows_/, "other_rows_")'
refused "lets the keyless step pass with no row" \
  in_step catalog-row-requests "$keyless" 'sub(/ --no-tests=fail/, "")'
refused "says no verdict when the request step failed" \
  in_step catalog-row-requests "$verdict_step" 'sub(/always[(][)]/, "success()")'
refused "asks the verdict about other rows than the first job named" \
  in_step catalog-row-requests "$verdict_step" 'sub(/^          ROWS: .*$/, "          ROWS: openai:gpt-5.5")'
refused "decides the row job without the lane's lines" \
  in_step catalog-row-requests "$verdict_step" 'sub(/scripts\/catalog-rows-verdict "[$]ROWS" "[$]out\/rows.log" "[$]status"/, "true")'
refused "ends the verdict step green whatever the verdict" \
  in_step catalog-row-requests "$verdict_step" 'sub(/^          exit "[$]verdict_exit"$/, "          exit 0")'

# A workflow expression where the pull request's own text could reach it.
refused "puts a workflow expression under a key that is none of the listed ones" \
  in_step catalog-row-requests 'Install nextest' 'sub(/^          tool: nextest$/, "          tool: ${{ github.event.pull_request.title }}")'
refused "puts a workflow expression into a script line that begins like a key" \
  add_after '          set +e' "          ROWS: \${{ needs.catalog-rows.outputs.rows }}"

echo "live gate selftest: ok"
