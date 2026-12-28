#!/usr/bin/env bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHECKER="$REPO_ROOT/scripts/check-rust-release-packaging.sh"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-release-packaging-isolation.XXXXXX")"
FIXTURE="$TEST_ROOT/workspace"
PACKAGE_COUNT=3

cleanup() {
  local pending_status=$?
  chmod -R u+rwx "$TEST_ROOT" 2>/dev/null || true
  rm -rf -- "$TEST_ROOT"
  exit "$pending_status"
}
trap cleanup EXIT

fail() {
  echo "release packaging isolation contract violated: $1" >&2
  shift
  for extra in "$@"; do
    echo "  $extra" >&2
  done
  exit 1
}

value_from_env() {
  local key="$1"
  local text="$2"
  printf '%s\n' "$text" | awk -F= -v key="$key" '$1 == key { print substr($0, length(key) + 2) }'
}

mkdir -p "$FIXTURE/scripts"
cat > "$FIXTURE/Cargo.toml" <<'EOF'
[workspace]
members = []

[workspace.package]
version = "0.0.0"
EOF

cat > "$FIXTURE/scripts/release-rust-crates.sh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' alpha beta gamma
EOF

cat > "$FIXTURE/scripts/check-rust-release-config.sh" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF

cat > "$FIXTURE/scripts/generate-patch-config.sh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' '[patch.crates-io]'
EOF

cat > "$FIXTURE/scripts/check-published-facade-link.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
: "${STATE_DIR:?}"
: "${MEERKAT_PUBLISHED_FACADE_PACKAGE_TARGET:?}"
for crate in alpha beta gamma; do
  archive="$MEERKAT_PUBLISHED_FACADE_PACKAGE_TARGET/package/$crate-0.0.0.crate"
  [[ -f "$archive" ]] || {
    echo "missing staged verified archive: $archive" >&2
    exit 1
  }
  # grep counts to the end of the listing: one that left at its first match
  # could end tar while it still lists, and pipefail would fail the check.
  tar -tzf "$archive" | grep -cx "$crate-0.0.0/Cargo.toml" >/dev/null || {
    echo "staged archive does not hold its manifest: $archive" >&2
    exit 1
  }
done
if [[ "${CHECK_SLOTS:-}" == 1 ]]; then
  while IFS= read -r worker; do
    [[ ! -e "$worker" ]] || { echo "worker survived into smoke"; exit 1; }
  done < "$STATE_DIR/workers"
fi
# What the smoke starts beside: for each package job, whether the target
# directory cargo was given for it is still there.
: > "$STATE_DIR/package-dirs-at-smoke"
for call in "$STATE_DIR"/calls/*; do
  [[ -f "$call" ]] || continue
  package_dir="$(cut -d '|' -f 1 "$call")"
  package_dir_state=absent
  if [[ -e "$package_dir" || -L "$package_dir" ]]; then
    package_dir_state=present
  fi
  printf '%s %s\n' "$(basename "$call")" "$package_dir_state" >> "$STATE_DIR/package-dirs-at-smoke"
done
printf '%s\n' "$MEERKAT_PUBLISHED_FACADE_PACKAGE_TARGET" > "$STATE_DIR/facade-target"
if [[ "${FAIL_SMOKE:-}" == 1 ]]; then
  echo "error: intentional link smoke failure" >&2
  exit 1
fi
EOF

cat > "$FIXTURE/scripts/fake-cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
# `cargo metadata` feeds scripts/crate-license-files.sh. Every fixture crate
# is dual-licensed unless LICENSE_EXPR_CRATE names one whose expression is
# LICENSE_EXPR.
if [[ "${1:-}" == metadata ]]; then
  packages=""
  for name in alpha beta gamma; do
    expression="MIT OR Apache-2.0"
    [[ "${LICENSE_EXPR_CRATE:-}" == "$name" ]] && expression="${LICENSE_EXPR:?}"
    packages+="${packages:+,}{\"name\":\"$name\",\"license\":\"$expression\"}"
  done
  printf '{"packages":[%s]}\n' "$packages"
  exit 0
fi
: "${STATE_DIR:?}"
: "${EXPECTED_PACKAGES:?}"
: "${CARGO_TARGET_DIR:?}"
: "${RUST_LANE_ID:?}"

crate=""
while [[ "$#" -gt 0 ]]; do
  if [[ "$1" == -p ]]; then
    crate="$2"
    break
  fi
  shift
done
[[ -n "$crate" ]] || {
  echo "error: fake cargo did not receive -p" >&2
  exit 2
}

if [[ "${CHECK_SLOTS:-}" == 1 ]]; then
  build="${CARGO_BUILD_BUILD_DIR:?}"
  [[ "$build/package" -ef "$CARGO_TARGET_DIR/package" && -L "$build/package/meerkat-core" ]]
  # Hold the worker until this invocation exits, including the barrier below.
  mkdir "$build/busy"
  trap 'rmdir "$build/busy"' EXIT
  if [[ "$crate" == gamma ]]; then
    [[ -f "$build/warm" ]]
  fi
  touch "$build/warm"
  printf '%s\n' "$build" >> "$STATE_DIR/workers"
elif [[ -n "${CHECK_NO_SLOT:-}" ]]; then
  [[ -z "${MEERKAT_PACKAGE_SLOT:-}" && -z "${CARGO_BUILD_BUILD_DIR:-}" ]]
fi

# Archives already present when packaging starts were left by an earlier run.
for existing in "$CARGO_TARGET_DIR/package/"*.crate; do
  if [[ -e "$existing" ]]; then
    printf '%s\n' "$existing" >> "$STATE_DIR/preexisting-archives"
  fi
done

mkdir -p "$STATE_DIR/calls" "$STATE_DIR/call-tmp" "$CARGO_TARGET_DIR/package"
call_tmp="$(mktemp "$STATE_DIR/call-tmp/$crate.XXXXXX")"
printf '%s|%s\n' "$CARGO_TARGET_DIR" "$RUST_LANE_ID" > "$call_tmp"
mv "$call_tmp" "$STATE_DIR/calls/$crate"
printf '%s\n' "$crate" >> "$STATE_DIR/invocations"

for _ in $(seq 1 250); do
  started="$(find "$STATE_DIR/calls" -type f | wc -l | tr -d ' ')"
  [[ "$started" -ge "$EXPECTED_PACKAGES" ]] && break
  sleep 0.02
done

started="$(find "$STATE_DIR/calls" -type f | wc -l | tr -d ' ')"
if [[ "$started" -lt "$EXPECTED_PACKAGES" ]]; then
  echo "error: package jobs did not execute concurrently" >&2
  exit 90
fi

# A later wave can join while these counts run. Compare one snapshot.
calls=("$STATE_DIR"/calls/*)
expected="$EXPECTED_PACKAGES"
if [[ "${CHECK_SLOTS:-}" == 1 ]]; then
  expected="${#calls[@]}"
fi
unique_targets="$(cut -d '|' -f 1 "${calls[@]}" | sort -u | wc -l | tr -d ' ')"
unique_lanes="$(cut -d '|' -f 2 "${calls[@]}" | sort -u | wc -l | tr -d ' ')"
if [[ "$unique_targets" -ne "$expected" ]]; then
  echo "error: concurrent package jobs share CARGO_TARGET_DIR" >&2
  exit 91
fi
if [[ "$unique_lanes" -ne "$expected" ]]; then
  echo "error: concurrent package jobs share RUST_LANE_ID" >&2
  exit 92
fi

# A real gzip tarball with the layout cargo produces, so the packaging check's
# license-file and internal-requirement inspection reads it like a published
# archive. beta requires alpha, and gamma requires beta through a renamed
# target dev-dependency, as a normalized manifest writes them;
# CARET_INTERNAL_CRATE makes that crate's internal requirement caret.
archive_root="$call_tmp.archive/$crate-0.0.0"
mkdir -p "$archive_root"
internal_requirement="=0.0.0"
[[ "${CARET_INTERNAL_CRATE:-}" == "$crate" ]] && internal_requirement="0.0.0"
{
  printf '[package]\nname = "%s"\nversion = "0.0.0"\n' "$crate"
  case "$crate" in
    beta)
      printf '\n[dependencies.alpha]\nversion = "%s"\n' "$internal_requirement"
      ;;
    gamma)
      printf '\n[target."cfg(unix)".dev-dependencies.renamed-beta]\npackage = "beta"\nversion = "%s"\n' \
        "$internal_requirement"
      ;;
  esac
} > "$archive_root/Cargo.toml"
if [[ "${OMIT_MIT_CRATE:-}" != "$crate" ]]; then
  printf 'MIT\n' > "$archive_root/LICENSE-MIT"
fi
if [[ "${OMIT_LICENSE_CRATE:-}" != "$crate" ]]; then
  printf 'Apache-2.0\n' > "$archive_root/LICENSE-APACHE"
fi
# SKIP_ARCHIVE_CRATE packages that crate without an archive at the workspace
# version, as cargo does for a crate that sets its own version.
if [[ "${SKIP_ARCHIVE_CRATE:-}" != "$crate" ]]; then
  tar -czf "$CARGO_TARGET_DIR/package/$crate-0.0.0.crate" -C "$call_tmp.archive" "$crate-0.0.0"
fi
rm -rf "$call_tmp.archive"
# What a package build leaves beside its archive: the unpacked sources it
# compiled, its build output, and two files of cargo's own at the top.
mkdir -p "$CARGO_TARGET_DIR/package/$crate-0.0.0" "$CARGO_TARGET_DIR/debug/deps"
printf 'unpacked\n' > "$CARGO_TARGET_DIR/package/$crate-0.0.0/Cargo.toml"
printf 'object\n' > "$CARGO_TARGET_DIR/debug/deps/lib$crate.rlib"
printf 'tag\n' > "$CARGO_TARGET_DIR/CACHEDIR.TAG"
printf '{}\n' > "$CARGO_TARGET_DIR/.rustc_info.json"
if [[ "${FAIL_CRATE:-}" == "$crate" ]]; then
  echo "error: intentional package failure for $crate" >&2
  exit 42
fi
# LINK_CRATE: when that crate's package build ends, the directory cargo was
# given is a link to LINK_CRATE_TO, where everything the build left now lies.
if [[ "${LINK_CRATE:-}" == "$crate" ]]; then
  : "${LINK_CRATE_TO:?}"
  mv "$CARGO_TARGET_DIR" "$LINK_CRATE_TO"
  ln -s "$LINK_CRATE_TO" "$CARGO_TARGET_DIR"
fi
EOF

chmod +x "$FIXTURE/scripts/"*.sh "$FIXTURE/scripts/fake-cargo"

run_checker() {
  local checker="$1"
  local state_dir="$2"
  local output="$3"
  shift 3
  mkdir -p "$state_dir"
  set +e
  env \
    ROOT="$FIXTURE" \
    CARGO="$FIXTURE/scripts/fake-cargo" \
    CARGO_TARGET_DIR="$state_dir/target" \
    STATE_DIR="$state_dir" \
    EXPECTED_PACKAGES="$PACKAGE_COUNT" \
    MEERKAT_RELEASE_PACKAGING_JOBS="$PACKAGE_COUNT" \
    "$@" \
    "$checker" > "$output" 2>&1
  local status=$?
  set -e
  printf '%s' "$status"
}

run_checker_with_default_target() {
  local state_dir="$1"
  local output="$2"
  mkdir -p "$state_dir"
  env \
    -u CARGO_TARGET_DIR \
    ROOT="$FIXTURE" \
    CARGO="$FIXTURE/scripts/fake-cargo" \
    STATE_DIR="$state_dir" \
    EXPECTED_PACKAGES="$PACKAGE_COUNT" \
    MEERKAT_RELEASE_PACKAGING_JOBS="$PACKAGE_COUNT" \
    "$CHECKER" > "$output" 2>&1
}

wrapper_home="$TEST_ROOT/wrapper-home"
wrapper_a="$(
  CARGO_HOME="$wrapper_home" RUST_LANE_ID=release-package-alpha \
    "$REPO_ROOT/scripts/repo-cargo" --print-env
)"
wrapper_b="$(
  CARGO_HOME="$wrapper_home" RUST_LANE_ID=release-package-beta \
    "$REPO_ROOT/scripts/repo-cargo" --print-env
)"
toolchain_bin_a="$(value_from_env MEERKAT_RUST_TOOLCHAIN_BIN "$wrapper_a")"
toolchain_bin_b="$(value_from_env MEERKAT_RUST_TOOLCHAIN_BIN "$wrapper_b")"
if [[ -n "$toolchain_bin_a" || -n "$toolchain_bin_b" ]]; then
  if [[ -z "$toolchain_bin_a" || -z "$toolchain_bin_b" || "$toolchain_bin_a" == "$toolchain_bin_b" ]]; then
    fail "distinct package lanes share repo-cargo wrapper executables"
  fi
fi

success_state="$TEST_ROOT/success"
success_log="$TEST_ROOT/success.log"
status="$(run_checker "$CHECKER" "$success_state" "$success_log")"
if [[ "$status" -ne 0 ]]; then
  fail "isolated concurrent package verification failed" "$(cat "$success_log")"
fi
[[ -f "$success_state/facade-target" ]] ||
  fail "the facade smoke did not consume the verified package archives"

default_a_state="$TEST_ROOT/default-a"
default_b_state="$TEST_ROOT/default-b"
run_checker_with_default_target "$default_a_state" "$TEST_ROOT/default-a.log" &
default_a_pid=$!
run_checker_with_default_target "$default_b_state" "$TEST_ROOT/default-b.log" &
default_b_pid=$!
if ! wait "$default_a_pid"; then
  fail "the first default-target packaging invocation failed" \
    "$(cat "$TEST_ROOT/default-a.log")"
fi
if ! wait "$default_b_pid"; then
  fail "the second default-target packaging invocation failed" \
    "$(cat "$TEST_ROOT/default-b.log")"
fi
shared_default_targets="$(
  comm -12 \
    <(cut -d '|' -f 1 "$default_a_state"/calls/* | sort -u) \
    <(cut -d '|' -f 1 "$default_b_state"/calls/* | sort -u)
)"
if [[ -n "$shared_default_targets" ]]; then
  fail "concurrent packaging invocations share default Cargo targets" \
    "$shared_default_targets"
fi

mutated_checker="$TEST_ROOT/check-rust-release-packaging-shared-target.sh"
# The literal shell variables identify the mutation site.
# shellcheck disable=SC2016
sed 's|target_dir="$TARGET_ROOT/$crate"|target_dir="$TARGET_ROOT"|' \
  "$CHECKER" > "$mutated_checker"
chmod +x "$mutated_checker"
# The runner resolves its interpreter helper next to itself.
cp "$REPO_ROOT/scripts/require-python" "$TEST_ROOT/require-python"
if cmp -s "$CHECKER" "$mutated_checker"; then
  fail "the shared-target mutation did not modify the packaging runner"
fi

mutation_state="$TEST_ROOT/mutation"
mutation_log="$TEST_ROOT/mutation.log"
status="$(run_checker "$mutated_checker" "$mutation_state" "$mutation_log")"
if [[ "$status" -eq 0 ]]; then
  fail "a shared Cargo target mutation was accepted"
fi
grep -Fq "concurrent package jobs share CARGO_TARGET_DIR" "$mutation_log" ||
  fail "the shared-target mutation failed without naming the collision" "$(cat "$mutation_log")"

failure_state="$TEST_ROOT/failure"
failure_log="$TEST_ROOT/failure.log"
status="$(run_checker "$CHECKER" "$failure_state" "$failure_log" FAIL_CRATE=beta)"
if [[ "$status" -eq 0 ]]; then
  fail "an intentional package failure was hidden"
fi
grep -Fq "beta                              FAIL" "$failure_log" ||
  fail "the failing package was not named" "$(cat "$failure_log")"
grep -Fq "error: intentional package failure for beta" "$failure_log" ||
  fail "the package error was not surfaced" "$(cat "$failure_log")"
if [[ "$(grep -c '^beta$' "$failure_state/invocations")" -ne 1 ]]; then
  fail "the failing package was retried instead of reported"
fi

license_state="$TEST_ROOT/license"
license_log="$TEST_ROOT/license.log"
status="$(run_checker "$CHECKER" "$license_state" "$license_log" OMIT_LICENSE_CRATE=gamma)"
if [[ "$status" -eq 0 ]]; then
  fail "a package archive without LICENSE-APACHE was accepted"
fi
grep -Fq "package archive lacks LICENSE-APACHE" "$license_log" ||
  fail "the archive missing its license file was not named" "$(cat "$license_log")"
grep -Fq "gamma-0.0.0.crate" "$license_log" ||
  fail "the license failure did not name the archive" "$(cat "$license_log")"

# An Apache-2.0-only crate ships LICENSE-APACHE alone.
apache_state="$TEST_ROOT/apache-only"
apache_log="$TEST_ROOT/apache-only.log"
status="$(run_checker "$CHECKER" "$apache_state" "$apache_log" \
  LICENSE_EXPR_CRATE=gamma LICENSE_EXPR=Apache-2.0 OMIT_MIT_CRATE=gamma)"
if [[ "$status" -ne 0 ]]; then
  fail "an Apache-2.0-only archive with only LICENSE-APACHE was rejected" "$(cat "$apache_log")"
fi

# The same crate shipping LICENSE-MIT would misstate its licensing.
apache_mit_state="$TEST_ROOT/apache-only-mit"
apache_mit_log="$TEST_ROOT/apache-only-mit.log"
status="$(run_checker "$CHECKER" "$apache_mit_state" "$apache_mit_log" \
  LICENSE_EXPR_CRATE=gamma LICENSE_EXPR=Apache-2.0)"
if [[ "$status" -eq 0 ]]; then
  fail "an Apache-2.0-only archive shipping LICENSE-MIT was accepted"
fi
grep -Fq "package archive ships LICENSE-MIT, which its license (Apache-2.0) does not name" "$apache_mit_log" ||
  fail "the unexpected license text was not named" "$(cat "$apache_mit_log")"

# An expression the gate does not know fails closed.
unknown_state="$TEST_ROOT/unknown-expression"
unknown_log="$TEST_ROOT/unknown-expression.log"
status="$(run_checker "$CHECKER" "$unknown_state" "$unknown_log" \
  LICENSE_EXPR_CRATE=gamma LICENSE_EXPR=GPL-3.0-only)"
if [[ "$status" -eq 0 ]]; then
  fail "an unsupported license expression was accepted"
fi
grep -Fq "unsupported license expression for gamma: GPL-3.0-only" "$unknown_log" ||
  fail "the unsupported expression was not named" "$(cat "$unknown_log")"

# A packaged caret requirement on a sibling release crate fails, named by
# archive, table and dependency key.
caret_state="$TEST_ROOT/caret-internal"
caret_log="$TEST_ROOT/caret-internal.log"
status="$(run_checker "$CHECKER" "$caret_state" "$caret_log" CARET_INTERNAL_CRATE=gamma)"
if [[ "$status" -eq 0 ]]; then
  fail "a packaged caret requirement on a release crate was accepted"
fi
grep -Fq 'gamma-0.0.0.crate: [target.cfg(unix).dev-dependencies] `renamed-beta` requires `0.0.0`, not `=0.0.0`' \
  "$caret_log" ||
  fail "the inexact packaged requirement was not named" "$(cat "$caret_log")"
if grep -Fq 'beta-0.0.0.crate:' "$caret_log"; then
  fail "an exact packaged requirement was reported" "$(cat "$caret_log")"
fi
[[ ! -f "$caret_state/facade-target" ]] ||
  fail "the facade smoke ran after an inexact packaged requirement"

# A persistent CARGO_TARGET_DIR keeps the archives of earlier runs, here one
# at this version and one at a pre-release of it. A rerun checks only what it
# packaged itself: a crate whose rerun wrote no archive fails as missing,
# instead of passing on the earlier run's archive.
stale_target="$TEST_ROOT/stale-archive-target"
earlier_state="$TEST_ROOT/stale-archive-earlier"
status="$(run_checker "$CHECKER" "$earlier_state" "$TEST_ROOT/stale-archive-earlier.log" \
  CARGO_TARGET_DIR="$stale_target")"
if [[ "$status" -ne 0 ]]; then
  fail "the earlier packaging run failed" "$(cat "$TEST_ROOT/stale-archive-earlier.log")"
fi
earlier_archive="$stale_target/gamma/package/gamma-0.0.0.crate"
[[ -f "$earlier_archive" ]] ||
  fail "the earlier packaging run left no archive in the persistent target" "$earlier_archive"
cp "$earlier_archive" "$stale_target/gamma/package/gamma-0.0.0-rc.1.crate"

stale_state="$TEST_ROOT/stale-archive"
stale_log="$TEST_ROOT/stale-archive.log"
status="$(run_checker "$CHECKER" "$stale_state" "$stale_log" \
  CARGO_TARGET_DIR="$stale_target" SKIP_ARCHIVE_CRATE=gamma)"
if [[ "$status" -eq 0 ]]; then
  fail "a package archive left by an earlier run was checked as this run's" "$(cat "$stale_log")"
fi
grep -Fq "missing verified package archive: $earlier_archive" "$stale_log" ||
  fail "the crate without an archive from this run was not named" "$(cat "$stale_log")"
if [[ -f "$stale_state/preexisting-archives" ]]; then
  fail "package jobs started beside archives from an earlier run" \
    "$(cat "$stale_state/preexisting-archives")"
fi
[[ ! -f "$stale_state/facade-target" ]] ||
  fail "the facade smoke ran without this run's archives"

# The space readings are observation only, and the scripts' wait for every
# measurement in them is bounded. The rows below put their own `df` and `du`
# first on PATH, so no figure they assert comes from the host: tools that
# print fixed figures, tools that fail, and tools that never return.
#
# A bash older than 4.4 cannot bound a measurement and starts none: there
# each boundary prints one line that says so, and that line is what a row
# expects in place of its figures (expect_readings). The bash that runs this
# test decides which the rows expect, while each script runs under the bash
# its own first line finds. Started by its first line (the Makefile target,
# the hook, the workflow step) the two are the same bash; a test started by
# hand under another bash can expect the wrong lines.
readings_bounded=false
if [[ "${BASH_VERSINFO[0]}" -gt 4 || ("${BASH_VERSINFO[0]}" -eq 4 && "${BASH_VERSINFO[1]}" -ge 4) ]]; then
  readings_bounded=true
fi

# A directory $1 with a `df` and a `du` whose bodies are $2 and $3.
space_tools() {
  mkdir -p "$1"
  printf '%s\n' '#!/usr/bin/env bash' "$2" > "$1/df"
  printf '%s\n' '#!/usr/bin/env bash' "$3" > "$1/du"
  chmod +x "$1/df" "$1/du"
}
# 1024 MiB free of 2048 MiB, on one filesystem whatever the path.
fixed_df='printf "%s\n" "Filesystem 1024-blocks Used Available Capacity Mounted on" "/dev/fixed 2097152 1048576 1048576 50% /"'
# 3 MiB for the first directory named, 2 MiB for the second, 1 MiB for the
# third. The tool expands its variables when it runs.
# shellcheck disable=SC2016
fixed_du='size=4096; for arg in "$@"; do case "$arg" in -*) ;; *) size=$((size - 1024)); printf "%s\t%s\n" "$size" "$arg" ;; esac; done'
# The same figures for the first two directories named, then it fails.
# shellcheck disable=SC2016
partial_du='size=4096; seen=0; for arg in "$@"; do case "$arg" in -*) ;; *) seen=$((seen + 1)); [[ "$seen" -le 2 ]] || exit 1; size=$((size - 1024)); printf "%s\t%s\n" "$size" "$arg" ;; esac; done; exit 1'
fixed_tools="$TEST_ROOT/fixed-space-tools"
broken_tools="$TEST_ROOT/broken-space-tools"
partial_tools="$TEST_ROOT/partial-du"
hanging_du="$TEST_ROOT/hanging-du"
stubborn_df="$TEST_ROOT/stubborn-df"
stubborn_pids="$TEST_ROOT/stubborn-df.pids"
space_tools "$fixed_tools" "$fixed_df" "$fixed_du"
space_tools "$broken_tools" 'echo "broken space tool"; exit 1' 'echo "broken space tool"; exit 1'
space_tools "$partial_tools" "$fixed_df" "$partial_du"
# These never return within a row: the sleep is far past the bound and past
# the seconds a row is given. The `df` of the second also ignores SIGTERM,
# and first adds its own process id to a file: the sleep it becomes keeps
# that id, so a row can ask whether that very process is still there.
space_tools "$hanging_du" "$fixed_df" 'exec sleep 300'
space_tools "$stubborn_df" "trap \"\" TERM; echo \"\$\$\" >> \"$stubborn_pids\"; exec sleep 300" "$fixed_du"

# In log $1, under boundary $2, each further argument is a reading line that
# must be there; where the host cannot bound a measurement, the boundary's
# one line that says so must be there instead.
expect_readings() {
  local log="$1" boundary="$2" line
  shift 2
  if [[ "$readings_bounded" != true ]]; then
    set -- "skipped: no bounded measurement available"
  fi
  for line in "$@"; do
    grep -Fqx "space reading [$boundary]: $line" "$log" ||
      fail "a space reading line is missing" "space reading [$boundary]: $line" "$(cat "$log")"
  done
}

# What the rows with a tool that never returns allow one boundary, in
# seconds: the 2 of the copies' bound and the 1 of the grace before SIGKILL,
# plus a tolerance of 10. Besides the wait a boundary starts about ten short
# processes (the tool, the polls of the grace, the formatting of a line) and
# its clock counts whole seconds; the tolerance is for a host that stalls on
# those. A script that waited 20 seconds too long prints at least 22, which
# is 9 past the limit, so the limit tells that script from a slow host.
#
# The time read is the scripts' own "took N s" line of each boundary, which
# counts that boundary's readings alone. A facade row also takes its whole
# run on this test's clock: there the run is the trap's wait and a smoke
# that does nothing, so a wait added outside the readings' own count shows
# too. A packaging row's whole run holds the fixture's packaging as well and
# is not timed.
hanging_limit=13

# In log $1, boundary $2 printed how long its readings took, and that was at
# most hanging_limit seconds.
expect_took_within_limit() {
  local log="$1" boundary="$2" took
  if [[ "$readings_bounded" != true ]]; then
    return 0
  fi
  took="$(sed -n "s/^space reading \[$boundary\]: took \([0-9][0-9]*\) s\$/\1/p" "$log")"
  if [[ ! "$took" =~ ^[0-9]+$ ]]; then
    fail "a boundary did not print how long its readings took" "$boundary" "$(cat "$log")"
  fi
  if [[ "$took" -gt "$hanging_limit" ]]; then
    fail "a boundary waited past the bound, the grace and the tolerance for a tool that never returns" \
      "$boundary: took $took s, limit $hanging_limit s" "$(cat "$log")"
  fi
}

# Whether process $1 is still there (one that has ended and only waits to be
# collected is not).
tool_alive() {
  kill -0 "$1" 2>/dev/null && [[ "$(ps -o stat= -p "$1" 2>/dev/null)" != Z* ]]
}

# Every process the SIGTERM-ignoring `df` recorded in $stubborn_pids is gone
# once the script has gone on (case $1). The script sent its last signal
# before it returned; each process gets up to 5 seconds here to be taken
# away by the system, and those still there are ended before the row fails.
# This is the tool's own process, one per run of the tool: the row says
# nothing about a process a tool might start.
expect_stubborn_tools_gone() {
  local pid tries left_running=""
  if [[ "$readings_bounded" != true ]]; then
    return 0
  fi
  [[ -s "$stubborn_pids" ]] ||
    fail "the tool that ignores SIGTERM was never started ($1)"
  while read -r pid; do
    tries=0
    while tool_alive "$pid" && [[ "$tries" -lt 50 ]]; do
      sleep 0.1
      tries=$((tries + 1))
    done
    if tool_alive "$pid"; then
      kill -KILL "$pid" 2>/dev/null || true
      left_running="$left_running $pid"
    fi
  done < "$stubborn_pids"
  [[ -z "$left_running" ]] ||
    fail "a measuring tool that ignored SIGTERM was still running after the script went on ($1)" \
      "processes:$left_running"
}

# The process ids of $1 and of the processes pgrep finds below it.
process_tree() {
  local child
  printf '%s\n' "$1"
  for child in $(pgrep -P "$1" 2>/dev/null); do
    process_tree "$child"
  done
}

# Runs "$@" (a run_checker or run_facade call, which prints the status) for
# at most $1 seconds. A call still running then is ended with the processes
# found below it, and "overdue" is printed in place of a status: a script
# that waits for a measurement must fail its row, not hold this test.
within_seconds() {
  local limit="$1" started="$SECONDS" pid
  shift
  "$@" &
  pid=$!
  while kill -0 "$pid" 2>/dev/null; do
    if [[ $((SECONDS - started)) -ge "$limit" ]]; then
      # shellcheck disable=SC2046
      kill -KILL $(process_tree "$pid") 2>/dev/null || true
      printf 'overdue'
      return 0
    fi
    sleep 0.1
  done
}

# A directory $1 that holds the repository's scripts by link, so a script
# run from it finds its helpers, with the packaging script and the facade
# link script copied and their one line $2 changed to $3.
changed_scripts() {
  local dir="$1" script
  mkdir -p "$dir"
  ln -s "$REPO_ROOT"/scripts/* "$dir/"
  for script in check-rust-release-packaging.sh check-published-facade-link.sh; do
    rm -- "$dir/$script"
    awk -v old="$2" -v new="$3" '$0 == old { print new; next } { print }' \
      "$REPO_ROOT/scripts/$script" > "$dir/$script"
    chmod +x "$dir/$script"
    if cmp -s "$REPO_ROOT/scripts/$script" "$dir/$script"; then
      fail "the line to change is not in $script" "$2"
    fi
  done
}
# The same scripts with a bound of 2 seconds, and with no way to bound.
short_bound_scripts="$TEST_ROOT/scripts-short-bound"
unbounded_host_scripts="$TEST_ROOT/scripts-unbounded-host"
changed_scripts "$short_bound_scripts" 'SPACE_READING_BOUND=60' 'SPACE_READING_BOUND=2'
changed_scripts "$unbounded_host_scripts" 'space_bounded_available() {' 'space_bounded_available() { return 1'
short_bound_checker="$short_bound_scripts/check-rust-release-packaging.sh"
unbounded_host_checker="$unbounded_host_scripts/check-rust-release-packaging.sh"

# Fixed figures: every line of the three boundaries is what the tools said.
figures_state="$TEST_ROOT/fixed-readings"
figures_log="$TEST_ROOT/fixed-readings.log"
status="$(run_checker "$CHECKER" "$figures_state" "$figures_log" PATH="$fixed_tools:$PATH")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run with fixed space readings failed" "$(cat "$figures_log")"
fi
expect_readings "$figures_log" "packaging start" \
  "packaging target filesystem: 1024 MiB free of 2048 MiB" \
  "temporary directory filesystem: 1024 MiB free of 2048 MiB (same filesystem as packaging target)" \
  "root filesystem: 1024 MiB free of 2048 MiB (same filesystem as packaging target)"
expect_readings "$figures_log" "packaging end" \
  "packaging target filesystem: 1024 MiB free of 2048 MiB" \
  "packaging target, 3 of 3 per-crate directories of the release crates, whole contents: 6 MiB as reported by du (unverified)" \
  "crate 1 of 3 by size: alpha 3 MiB as reported by du (unverified)" \
  "crate 2 of 3 by size: beta 2 MiB as reported by du (unverified)" \
  "crate 3 of 3 by size: gamma 1 MiB as reported by du (unverified)"
expect_readings "$figures_log" "before the link smoke" \
  "packaging target filesystem: 1024 MiB free of 2048 MiB" \
  "staged archive copies: 3 MiB as reported by du (unverified)"

# A `du` that reports two of the three directories and then fails: the total
# is of those two and the line says how many were reported. The scripts do
# not read the tool's status, so the figure is the tool's report, unverified.
partial_state="$TEST_ROOT/partial-readings"
partial_log="$TEST_ROOT/partial-readings.log"
status="$(run_checker "$CHECKER" "$partial_state" "$partial_log" PATH="$partial_tools:$PATH")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run whose du reported part of its directories failed" "$(cat "$partial_log")"
fi
expect_readings "$partial_log" "packaging end" \
  "packaging target, 2 of 3 per-crate directories of the release crates, whole contents: 5 MiB as reported by du (unverified)" \
  "crate 1 of 2 by size: alpha 3 MiB as reported by du (unverified)" \
  "crate 2 of 2 by size: beta 2 MiB as reported by du (unverified)"

# A `df` and a `du` that both fail: each reading says it is unavailable and
# nothing else changes: the run still passes and the facade smoke still runs.
reading_state="$TEST_ROOT/unavailable-readings"
reading_log="$TEST_ROOT/unavailable-readings.log"
status="$(run_checker "$CHECKER" "$reading_state" "$reading_log" PATH="$broken_tools:$PATH")"
if [[ "$status" -ne 0 ]]; then
  fail "a space reading that could not be taken changed the exit status" "$(cat "$reading_log")"
fi
expect_readings "$reading_log" "packaging start" "packaging target filesystem: unavailable"
expect_readings "$reading_log" "packaging end" "packaging target: unavailable"
expect_readings "$reading_log" "before the link smoke" "staged archive copies: unavailable"
[[ -f "$reading_state/facade-target" ]] ||
  fail "the facade smoke did not run after space readings that could not be taken"

# A `df` that never returns and ignores SIGTERM: each boundary waits the
# bound for it, signals it, says so, skips what was left of the boundary,
# and the run goes on to pass. Each boundary's readings took no more than
# hanging_limit, and each of the tool's processes is gone afterwards. The
# run is given 120 seconds, so a script that waits 20 seconds too long at
# each of its three boundaries still ends and is told by its own lines.
hanging_state="$TEST_ROOT/hanging-readings"
hanging_log="$TEST_ROOT/hanging-readings.log"
: > "$stubborn_pids"
status="$(within_seconds 120 run_checker "$short_bound_checker" "$hanging_state" "$hanging_log" \
  PATH="$stubborn_df:$PATH")"
if [[ "$status" != 0 ]]; then
  fail "a space reading that never returns held the packaging run or changed its status" \
    "status: $status" "$(cat "$hanging_log")"
fi
for hanging_boundary in "packaging start" "packaging end" "before the link smoke"; do
  expect_readings "$hanging_log" "$hanging_boundary" \
    "packaging target filesystem: timed out after 2 s" \
    "root filesystem: skipped: the time bound is used up"
  expect_took_within_limit "$hanging_log" "$hanging_boundary"
done
expect_readings "$hanging_log" "packaging end" "packaging target: skipped: the time bound is used up"
[[ -f "$hanging_state/facade-target" ]] ||
  fail "the facade smoke did not run after space readings that never returned"
expect_stubborn_tools_gone "the packaging script"

# No way to bound a measurement: none is started, each boundary says so, and
# nothing else changes. The `df` here would never return if it were run, and
# would record its process: it records none.
unbounded_state="$TEST_ROOT/unbounded-host-readings"
unbounded_log="$TEST_ROOT/unbounded-host-readings.log"
: > "$stubborn_pids"
status="$(within_seconds 60 run_checker "$unbounded_host_checker" "$unbounded_state" "$unbounded_log" \
  PATH="$stubborn_df:$PATH")"
if [[ "$status" != 0 ]]; then
  fail "a host that cannot bound a measurement did not skip its space readings" \
    "status: $status" "$(cat "$unbounded_log")"
fi
for unbounded_boundary in "packaging start" "packaging end" "before the link smoke"; do
  grep -Fqx "space reading [$unbounded_boundary]: skipped: no bounded measurement available" "$unbounded_log" ||
    fail "a boundary that could not be bounded did not say it was skipped" "$unbounded_boundary" \
      "$(cat "$unbounded_log")"
done
[[ ! -s "$stubborn_pids" ]] ||
  fail "a script that cannot bound a measurement started one" "$(cat "$stubborn_pids")"
[[ -f "$unbounded_state/facade-target" ]] ||
  fail "the facade smoke did not run after skipped space readings"

# The facade link script's exit readings, on the real script with a fake cargo
# in place of the smoke's build. For a smoke that passes, one that fails and
# an exit before the smoke (no archive staged), each with fixed and with
# failing tools: the script exits with the status it has without the
# readings, removes its temporary directory, and prints its readings under
# that status.
FACADE="$REPO_ROOT/scripts/check-published-facade-link.sh"
short_bound_facade="$short_bound_scripts/check-published-facade-link.sh"
unbounded_host_facade="$unbounded_host_scripts/check-published-facade-link.sh"
mkdir -p "$FIXTURE/crates/meerkat/tests/fixtures/agent_builder_policy"
printf '%s\n' 'fn main() {}' \
  > "$FIXTURE/crates/meerkat/tests/fixtures/agent_builder_policy/downstream_public_facade_agentbuilder.rs"
cat > "$FIXTURE/scripts/fake-smoke-cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
# Stands in for `cargo run` of the downstream smoke: leaves a build output in
# its target directory, then prints the smoke's sentence, or fails without it.
: "${CARGO_TARGET_DIR:?}"
: "${FAKE_SMOKE:?}"
mkdir -p "$CARGO_TARGET_DIR/debug"
printf 'object\n' > "$CARGO_TARGET_DIR/debug/smoke"
if [[ "$FAKE_SMOKE" == pass ]]; then
  echo "public facade AgentBuilder constructed an agent"
  exit 0
fi
echo "error: intentional smoke failure" >&2
exit 101
EOF
chmod +x "$FIXTURE/scripts/fake-smoke-cargo"
facade_packages="$TEST_ROOT/facade-packages"
facade_no_packages="$TEST_ROOT/facade-no-packages"
mkdir -p "$facade_packages/package"
cp "$success_state"/target/*/package/*-0.0.0.crate "$facade_packages/package/"

# Runs facade link script $2 as case $1: smoke $3 (pass or fail), staged
# archives $4, PATH $5. Its temporary directory is created under a directory
# of the case's own. With a sixth argument its standard output is file
# descriptor 8 and the log holds its error output only. Prints its status.
run_facade() {
  local name="$1" script="$2" status
  local -a facade_env=(
    ROOT="$FIXTURE"
    CARGO="$FIXTURE/scripts/fake-smoke-cargo"
    FAKE_SMOKE="$3"
    MEERKAT_PUBLISHED_FACADE_PACKAGE_TARGET="$4"
    PATH="$5"
    TMPDIR="$TEST_ROOT/facade-$name-tmp"
  )
  mkdir -p "$TEST_ROOT/facade-$name-tmp"
  set +e
  if [[ "$#" -ge 6 ]]; then
    env "${facade_env[@]}" "$script" >&8 2> "$TEST_ROOT/facade-$name.log"
  else
    env "${facade_env[@]}" "$script" > "$TEST_ROOT/facade-$name.log" 2>&1
  fi
  status=$?
  set -e
  printf '%s' "$status"
}

# Case $1 ended with status $2 where $3 was expected, and left nothing in
# the directory its temporary directory was created in.
expect_facade_exit() {
  local name="$1" log="$TEST_ROOT/facade-$1.log"
  if [[ "$2" != "$3" ]]; then
    fail "the facade link script's exit status is not what it is without its readings ($name)" \
      "expected $3, got $2" "$(cat "$log")"
  fi
  if [[ "$(find "$TEST_ROOT/facade-$name-tmp" -mindepth 1 | wc -l | tr -d ' ')" -ne 0 ]]; then
    fail "the facade link script did not remove its temporary directory ($name)" "$(cat "$log")"
  fi
}

for facade_case in "pass pass 0" "fail fail 1" "early pass 1"; do
  read -r facade_scenario facade_smoke facade_expected <<< "$facade_case"
  facade_boundary="link smoke exit, status $facade_expected"
  facade_staged="$facade_packages"
  facade_size="smoke target: 3 MiB as reported by du (unverified)"
  if [[ "$facade_scenario" == early ]]; then
    facade_staged="$facade_no_packages"
    facade_size="smoke target: no such directory"
  fi

  status="$(run_facade "$facade_scenario-fixed" "$FACADE" "$facade_smoke" "$facade_staged" "$fixed_tools:$PATH")"
  expect_facade_exit "$facade_scenario-fixed" "$status" "$facade_expected"
  expect_readings "$TEST_ROOT/facade-$facade_scenario-fixed.log" "$facade_boundary" \
    "temporary directory filesystem: 1024 MiB free of 2048 MiB" \
    "root filesystem: 1024 MiB free of 2048 MiB (same filesystem as temporary directory)" \
    "$facade_size" \
    "unpacked registry directory: 3 MiB as reported by du (unverified)"

  if [[ "$facade_scenario" != early ]]; then
    facade_size="smoke target: unavailable"
  fi
  status="$(run_facade "$facade_scenario-failing" "$FACADE" "$facade_smoke" "$facade_staged" "$broken_tools:$PATH")"
  expect_facade_exit "$facade_scenario-failing" "$status" "$facade_expected"
  expect_readings "$TEST_ROOT/facade-$facade_scenario-failing.log" "$facade_boundary" \
    "temporary directory filesystem: unavailable" \
    "$facade_size" \
    "unpacked registry directory: unavailable"
done
grep -Fq "Published-style facade AgentBuilder link smoke passed" "$TEST_ROOT/facade-pass-fixed.log" ||
  fail "the passing facade smoke did not print its verdict" "$(cat "$TEST_ROOT/facade-pass-fixed.log")"
grep -Fq "error: intentional smoke failure" "$TEST_ROOT/facade-fail-fixed.log" ||
  fail "the failing facade smoke's error was not surfaced" "$(cat "$TEST_ROOT/facade-fail-fixed.log")"
grep -Fq "missing packaged crate archive" "$TEST_ROOT/facade-early-fixed.log" ||
  fail "the facade link script did not name the missing archive" "$(cat "$TEST_ROOT/facade-early-fixed.log")"

# A measurement that never returns in the exit trap: a failing smoke with a
# `df` that also ignores SIGTERM, and a passing smoke with a `du`. The trap
# waits the bound for it, signals it, says so, and still reaches the
# cleanup: the status is the script's own and the temporary directory is
# removed. The readings took no more than hanging_limit, and so did the
# whole run on this test's clock; the tool's own process is gone afterwards.
: > "$stubborn_pids"
facade_started="$SECONDS"
status="$(within_seconds 60 run_facade fail-hanging-df "$short_bound_facade" fail "$facade_packages" \
  "$stubborn_df:$PATH")"
facade_elapsed=$((SECONDS - facade_started))
expect_facade_exit fail-hanging-df "$status" 1
expect_readings "$TEST_ROOT/facade-fail-hanging-df.log" "link smoke exit, status 1" \
  "temporary directory filesystem: timed out after 2 s" \
  "root filesystem: skipped: the time bound is used up" \
  "smoke target: skipped: the time bound is used up"
expect_took_within_limit "$TEST_ROOT/facade-fail-hanging-df.log" "link smoke exit, status 1"
if [[ "$facade_elapsed" -gt "$hanging_limit" ]]; then
  fail "the facade link script's exit waited past the bound, the grace and the tolerance (fail-hanging-df)" \
    "the run took $facade_elapsed s, limit $hanging_limit s" "$(cat "$TEST_ROOT/facade-fail-hanging-df.log")"
fi
expect_stubborn_tools_gone "the facade link script"
facade_started="$SECONDS"
status="$(within_seconds 60 run_facade pass-hanging-du "$short_bound_facade" pass "$facade_packages" \
  "$hanging_du:$PATH")"
facade_elapsed=$((SECONDS - facade_started))
expect_facade_exit pass-hanging-du "$status" 0
expect_readings "$TEST_ROOT/facade-pass-hanging-du.log" "link smoke exit, status 0" \
  "temporary directory filesystem: 1024 MiB free of 2048 MiB" \
  "smoke target: timed out after 2 s" \
  "unpacked registry directory: skipped: the time bound is used up"
expect_took_within_limit "$TEST_ROOT/facade-pass-hanging-du.log" "link smoke exit, status 0"
if [[ "$facade_elapsed" -gt "$hanging_limit" ]]; then
  fail "the facade link script's exit waited past the bound, the grace and the tolerance (pass-hanging-du)" \
    "the run took $facade_elapsed s, limit $hanging_limit s" "$(cat "$TEST_ROOT/facade-pass-hanging-du.log")"
fi

# No way to bound a measurement in the exit trap: none is started, the trap
# says so and reaches the cleanup with the script's own status.
: > "$stubborn_pids"
status="$(within_seconds 60 run_facade fail-unbounded-host "$unbounded_host_facade" fail "$facade_packages" \
  "$stubborn_df:$PATH")"
expect_facade_exit fail-unbounded-host "$status" 1
grep -Fqx "space reading [link smoke exit, status 1]: skipped: no bounded measurement available" \
  "$TEST_ROOT/facade-fail-unbounded-host.log" ||
  fail "an exit trap that could not bound its readings did not say they were skipped" \
    "$(cat "$TEST_ROOT/facade-fail-unbounded-host.log")"
[[ ! -s "$stubborn_pids" ]] ||
  fail "an exit trap that cannot bound a measurement started one" "$(cat "$stubborn_pids")"

# With its standard output a pipe nobody reads, the script still exits with
# its own status and still removes its temporary directory: the shell that
# runs the exit trap writes nothing. The pipe's reader has exited before the
# script starts, so every write to it fails.
mkfifo "$TEST_ROOT/facade-dead-pipe"
(: < "$TEST_ROOT/facade-dead-pipe") &
facade_reader=$!
exec 8> "$TEST_ROOT/facade-dead-pipe"
wait "$facade_reader"
status="$(run_facade fail-dead-pipe "$FACADE" fail "$facade_packages" "$fixed_tools:$PATH" dead-pipe)"
expect_facade_exit fail-dead-pipe "$status" 1
status="$(run_facade early-dead-pipe "$FACADE" pass "$facade_no_packages" "$fixed_tools:$PATH" dead-pipe)"
expect_facade_exit early-dead-pipe "$status" 1
exec 8>&-

# The package build directories before the link smoke. Nightly run
# 46215863656 measured them: 47 per-crate directories of 82655 MiB beside
# 25 MiB of staged archives, 2308 MiB free when the smoke started, and the
# smoke ended for lack of space. A run that was given no CARGO_TARGET_DIR
# keeps them under its own temporary directory and removes that one directory
# once every archive is staged and checked. A run that was given one removes
# nothing from it. The rows below run the real script with the fixture's
# cargo; the fixture's link smoke records, when it starts, whether each
# directory cargo was given is still there.
mkdir -p "$FIXTURE/crates/meerkat-core"
printf 'source\n' > "$FIXTURE/crates/meerkat-core/kept-source"

# Runs packaging script $1 without a CARGO_TARGET_DIR, its temporary
# directory created under $4; further arguments are environment assignments.
# Prints its status.
run_checker_own_target() {
  local checker="$1" state_dir="$2" output="$3" tmp_parent="$4" status
  shift 4
  mkdir -p "$state_dir" "$tmp_parent"
  set +e
  env \
    -u CARGO_TARGET_DIR \
    ROOT="$FIXTURE" \
    CARGO="$FIXTURE/scripts/fake-cargo" \
    STATE_DIR="$state_dir" \
    EXPECTED_PACKAGES="$PACKAGE_COUNT" \
    MEERKAT_RELEASE_PACKAGING_JOBS="$PACKAGE_COUNT" \
    TMPDIR="$tmp_parent" \
    "$@" \
    "$checker" > "$output" 2>&1
  status=$?
  set -e
  printf '%s' "$status"
}

# Nightly uses GNU xargs. Two concurrent workers build three packages.
# The third must reuse intermediates and still verify its own archive.
if xargs --process-slot-var=slot -n1 true </dev/null 2>/dev/null; then
  slots="$TEST_ROOT/slots"
  slot_env=(MEERKAT_PACKAGE_BUILD_SLOTS=1 MEERKAT_RELEASE_PACKAGING_JOBS=2 EXPECTED_PACKAGES=2 CHECK_SLOTS=1)
  status="$(run_checker_own_target "$CHECKER" "$slots" "$slots.log" "$slots.tmp" "${slot_env[@]}")"
  [[ "$status" -eq 0 && -f "$slots/facade-target" ]] ||
    fail "worker reuse failed" "$(cat "$slots.log")"
  [[ "$(sort -u "$slots/workers" | wc -l)" -eq 2 && ! -e "$slots/preexisting-archives" ]] ||
    fail "expected two private workers and no stale archives"
  grep -q 'present' "$slots/package-dirs-at-smoke" && fail "worker targets survived until smoke"

  status="$(run_checker_own_target "$CHECKER" "$slots-fail" "$slots-fail.log" "$slots-fail.tmp" \
    "${slot_env[@]}" FAIL_CRATE=gamma)"
  [[ "$status" -ne 0 && ! -e "$slots-fail/facade-target" ]] &&
    grep -Fq 'intentional package failure for gamma' "$slots-fail.log" ||
    fail "a warm worker hid a failed package" "$(cat "$slots-fail.log")"

  status="$(run_checker "$CHECKER" "$slots-caller" "$slots-caller.log" \
    MEERKAT_PACKAGE_BUILD_SLOTS=1 MEERKAT_PACKAGE_SLOT=7 CHECK_NO_SLOT=1)"
  [[ "$status" -eq 0 ]] || fail "caller targets were not isolated" "$(cat "$slots-caller.log")"
fi

# The files below directory $1, each with its checksum.
files_with_checksums() {
  (cd "$1" && find . -type f -exec cksum {} + | sort)
}

# The link smoke of the run with state $1 started beside package directories
# that were all $2 (present or absent); $3 names the row, $4 is its log.
expect_package_dirs_at_smoke() {
  local state_dir="$1" expected="$2" crate recorded wanted=""
  for crate in alpha beta gamma; do
    wanted+="$crate $expected"$'\n'
  done
  [[ -f "$state_dir/package-dirs-at-smoke" ]] ||
    fail "the link smoke did not run ($3)" "$(cat "$4")"
  recorded="$(cat "$state_dir/package-dirs-at-smoke")"$'\n'
  if [[ "$recorded" != "$wanted" ]]; then
    fail "the link smoke did not start beside $expected package build directories ($3)" \
      "$recorded" "$(cat "$4")"
  fi
}

removed_line="package build directories: removed before the link smoke (this run's own, under its temporary directory)"
kept_line="package build directories: kept (they are in the caller's CARGO_TARGET_DIR, where this check removes only a crate's archives of earlier runs)"
not_own_line="package build directories: kept (not this run's own temporary directory)"
not_removed_line="package build directories: could not all be removed; the link smoke runs beside what is left"
# What a run says, before its first package build, of each crate's build
# output.
removed_output_line="package build output: each crate's is removed once its archive is written (this run's own, under its temporary directory)"
kept_output_line="package build output: kept (it is in the caller's CARGO_TARGET_DIR, where this check removes only a crate's archives of earlier runs)"
not_own_output_line="package build output: kept (not this run's own temporary directory)"

# Everything a package build of the fixture leaves in the directory cargo was
# given for crate $2 under target root $1 is there: its archive, the link
# into the checkout, the unpacked sources, the build output and cargo's own
# two files.
package_build_complete() {
  local dir="$1/$2"
  [[ -f "$dir/package/$2-0.0.0.crate" && -L "$dir/package/meerkat-core" &&
    -f "$dir/package/$2-0.0.0/Cargo.toml" && -f "$dir/debug/deps/lib$2.rlib" &&
    -f "$dir/CACHEDIR.TAG" && -f "$dir/.rustc_info.json" ]]
}

# No CARGO_TARGET_DIR: the directories cargo was given are under the run's
# own temporary directory, and they are gone when the smoke starts. The smoke
# still gets every archive, the reading before it comes after the removal,
# and the checkout the per-crate link names is untouched. Beside the run's
# temporary directory stands another job's, laid out like it: nothing of it
# changes, and the run leaves nothing else behind.
own_state="$TEST_ROOT/own-target"
own_log="$TEST_ROOT/own-target.log"
own_tmp="$TEST_ROOT/own-target-tmp"
mkdir -p "$own_tmp/tmp.another-job/targets/alpha/package" "$own_tmp/tmp.another-job/package-target/package"
printf 'another job\n' > "$own_tmp/tmp.another-job/targets/alpha/package/alpha-0.0.0.crate"
printf 'another job\n' > "$own_tmp/tmp.another-job/package-target/package/alpha-0.0.0.crate"
own_neighbours="$(files_with_checksums "$own_tmp")"
status="$(run_checker_own_target "$CHECKER" "$own_state" "$own_log" "$own_tmp" PATH="$fixed_tools:$PATH")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run without a CARGO_TARGET_DIR failed" "$(cat "$own_log")"
fi
for crate in alpha beta gamma; do
  own_package_dir="$(cut -d '|' -f 1 "$own_state/calls/$crate")"
  case "$own_package_dir" in
    "$own_tmp"/tmp.*/targets/"$crate") ;;
    *)
      fail "a package job without a CARGO_TARGET_DIR did not build under the run's temporary directory" \
        "$own_package_dir"
      ;;
  esac
done
expect_package_dirs_at_smoke "$own_state" absent "no CARGO_TARGET_DIR" "$own_log"
[[ -f "$own_state/facade-target" ]] ||
  fail "the link smoke did not get every staged archive after the removal" "$(cat "$own_log")"
grep -Fqx "$removed_line" "$own_log" ||
  fail "the run did not say it removed its package build directories" "$(cat "$own_log")"
own_removed_at="$(grep -Fnx "$removed_line" "$own_log" | cut -d : -f 1)"
# grep stops at the first reading itself (-m 1); nothing after it ends it
# early. A log without a reading leaves the value empty (`|| true`) for the
# check below to refuse; without it the assignment would end this test with
# no message.
own_reading_at="$(grep -n -m 1 '^space reading \[before the link smoke\]: ' "$own_log" | cut -d : -f 1 || true)"
if [[ ! "$own_reading_at" =~ ^[0-9]+$ || "$own_removed_at" -ge "$own_reading_at" ]]; then
  fail "the reading before the link smoke did not come after the removal" "$(cat "$own_log")"
fi
expect_readings "$own_log" "before the link smoke" \
  "packaging target filesystem: 1024 MiB free of 2048 MiB" \
  "staged archive copies: 3 MiB as reported by du (unverified)"
[[ "$(cat "$FIXTURE/crates/meerkat-core/kept-source")" == source ]] ||
  fail "the removal reached the checkout the per-crate link names"
if [[ "$(files_with_checksums "$own_tmp")" != "$own_neighbours" ]]; then
  fail "the run changed another job's files beside its temporary directory" \
    "$(files_with_checksums "$own_tmp")"
fi
if [[ "$(find "$own_tmp" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" -ne 1 ]]; then
  fail "the run left something beside the other job's directory" "$(find "$own_tmp" -mindepth 1 -maxdepth 1)"
fi
echo "release packaging rows: no CARGO_TARGET_DIR: own package build directories gone before the link smoke, every archive staged, neighbours untouched"

# A caller's CARGO_TARGET_DIR: neither removal runs in it. It holds another
# job's output, an earlier run's objects in a crate directory this run also
# uses, and afterwards this run's own crate directories with everything
# their package builds left: no crate's build output is removed as its
# archive is written, and none before the link smoke. (What the check does
# remove there is a crate's archives of earlier runs, before its package
# build: the stale-archive row above.)
caller_state="$TEST_ROOT/caller-target"
caller_log="$TEST_ROOT/caller-target.log"
caller_target="$TEST_ROOT/caller-target-dir"
mkdir -p "$caller_target/another-job/debug" "$caller_target/alpha/debug/deps"
printf 'another job\n' > "$caller_target/another-job/debug/artifact"
printf 'earlier run\n' > "$caller_target/alpha/debug/deps/earlier-run-object"
caller_planted="$(cd "$caller_target" && cksum another-job/debug/artifact alpha/debug/deps/earlier-run-object)"
status="$(run_checker "$CHECKER" "$caller_state" "$caller_log" CARGO_TARGET_DIR="$caller_target")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run with a caller's CARGO_TARGET_DIR failed" "$(cat "$caller_log")"
fi
expect_package_dirs_at_smoke "$caller_state" present "a caller's CARGO_TARGET_DIR" "$caller_log"
grep -Fqx "$kept_line" "$caller_log" ||
  fail "the run did not say it kept the caller's package build directories" "$(cat "$caller_log")"
grep -Fqx "$kept_output_line" "$caller_log" ||
  fail "the run did not say it keeps each crate's build output in a caller's CARGO_TARGET_DIR" "$(cat "$caller_log")"
if grep -Fq "package build directories: removed" "$caller_log"; then
  fail "the run said it removed from a caller's CARGO_TARGET_DIR" "$(cat "$caller_log")"
fi
if [[ "$(cd "$caller_target" && cksum another-job/debug/artifact alpha/debug/deps/earlier-run-object)" != "$caller_planted" ]]; then
  fail "the run changed what a caller's CARGO_TARGET_DIR already held" "$(find "$caller_target" -type f)"
fi
for crate in alpha beta gamma; do
  package_build_complete "$caller_target" "$crate" ||
    fail "the run removed something of its own crate directory from a caller's CARGO_TARGET_DIR" "$crate" \
      "$(find "$caller_target" -mindepth 1)"
done
echo "release packaging rows: a caller's CARGO_TARGET_DIR: neither removal runs, another job's and an earlier run's files and everything this run's package builds left still there"

# The same script changed to call the caller's directory its own: the
# removal checks the path itself, refuses it and says so, and nothing in the
# caller's directory is removed.
not_own_scripts="$TEST_ROOT/scripts-caller-called-own"
mkdir -p "$not_own_scripts"
ln -s "$REPO_ROOT"/scripts/* "$not_own_scripts/"
rm -- "$not_own_scripts/check-rust-release-packaging.sh"
# The literal shell variables identify the mutation site.
# shellcheck disable=SC2016
awk -v old='[[ -n "${CARGO_TARGET_DIR:-}" ]] || own_target_root="$tmp_dir/targets"' \
  -v new='own_target_root="$TARGET_ROOT"' \
  '$0 == old { print new; next } { print }' \
  "$CHECKER" > "$not_own_scripts/check-rust-release-packaging.sh"
chmod +x "$not_own_scripts/check-rust-release-packaging.sh"
if cmp -s "$CHECKER" "$not_own_scripts/check-rust-release-packaging.sh"; then
  fail "the line that says which package build directories are the run's own is not in the packaging script"
fi
not_own_state="$TEST_ROOT/caller-called-own"
not_own_log="$TEST_ROOT/caller-called-own.log"
status="$(run_checker "$not_own_scripts/check-rust-release-packaging.sh" "$not_own_state" "$not_own_log" \
  CARGO_TARGET_DIR="$caller_target")"
if [[ "$status" -ne 0 ]]; then
  fail "a refused removal changed the exit status" "$(cat "$not_own_log")"
fi
expect_package_dirs_at_smoke "$not_own_state" present "a caller's directory called the run's own" "$not_own_log"
grep -Fqx "$not_own_line" "$not_own_log" ||
  fail "the removal did not refuse a directory that is not the run's own" "$(cat "$not_own_log")"
grep -Fqx "$not_own_output_line" "$not_own_log" ||
  fail "the run did not say it keeps each crate's build output in a directory that is not its own" "$(cat "$not_own_log")"
if [[ "$(cd "$caller_target" && cksum another-job/debug/artifact alpha/debug/deps/earlier-run-object)" != "$caller_planted" ]]; then
  fail "a script that called the caller's directory its own removed from it" "$(find "$caller_target" -type f)"
fi
for crate in alpha beta gamma; do
  package_build_complete "$caller_target" "$crate" ||
    fail "a script that called the caller's directory its own removed a crate's build output from it" "$crate" \
      "$(find "$caller_target" -mindepth 1)"
done
echo "release packaging rows: a caller's directory called the run's own: both removals refused, nothing removed"

# Two more paths the removal refuses, each put in place between the last
# archive check and the removal: this interpreter is the real one for every
# call, and after the archive requirement check, the script's last step
# before the removal, it changes the run's temporary directory as
# BEFORE_REMOVAL says. "link": the run's package build directory becomes a
# symbolic link to another job's directory. "gone": the temporary directory
# is no longer there. "record" changes nothing: it writes the names below
# the run's package build directory to RECORD_TO, which is what the package
# builds and the per-crate removals left there.
real_python="$("$REPO_ROOT/scripts/require-python" 3.11 "$(basename "$0")")"
changing_python="$TEST_ROOT/changing-python"
cat > "$changing_python" <<EOF
#!/usr/bin/env bash
case "\${1:-}" in
  */check_packaged_internal_requirements.py)
    run_tmp="\$(dirname "\$(dirname "\$3")")"
    "$real_python" "\$@" || exit "\$?"
    case "\${BEFORE_REMOVAL:?}" in
      link)
        rm -rf -- "\$run_tmp/targets"
        ln -s "\${LINK_TO:?}" "\$run_tmp/targets"
        ;;
      gone)
        rm -rf -- "\$run_tmp"
        ;;
      record)
        (cd "\$run_tmp/targets" && find . -mindepth 1 | LC_ALL=C sort) > "\${RECORD_TO:?}"
        ;;
    esac
    exit 0
    ;;
esac
exec "$real_python" "\$@"
EOF
chmod +x "$changing_python"

# A link where the package build directory was: the removal refuses it and
# says so, the smoke still gets every archive and the run passes. The
# directory the link names is unchanged and is still there after the run,
# whose exit removes the link with the temporary directory, not what it
# names.
link_state="$TEST_ROOT/own-target-link"
link_log="$TEST_ROOT/own-target-link.log"
link_tmp="$TEST_ROOT/own-target-link-tmp"
mkdir -p "$link_tmp/another-job/alpha/package"
printf 'another job\n' > "$link_tmp/another-job/alpha/package/alpha-0.0.0.crate"
link_neighbours="$(files_with_checksums "$link_tmp")"
status="$(run_checker_own_target "$CHECKER" "$link_state" "$link_log" "$link_tmp" \
  PYTHON="$changing_python" BEFORE_REMOVAL=link LINK_TO="$link_tmp/another-job")"
if [[ "$status" -ne 0 ]]; then
  fail "a refused removal of a link changed the exit status" "$(cat "$link_log")"
fi
grep -Fqx "$not_own_line" "$link_log" ||
  fail "the removal did not refuse a symbolic link in place of the package build directory" "$(cat "$link_log")"
if grep -Fq "package build directories: removed" "$link_log"; then
  fail "the run said it removed a symbolic link's package build directories" "$(cat "$link_log")"
fi
[[ -f "$link_state/facade-target" ]] ||
  fail "the link smoke did not get every staged archive after a refused removal" "$(cat "$link_log")"
if [[ "$(files_with_checksums "$link_tmp")" != "$link_neighbours" ]]; then
  fail "the run changed the directory a link in its temporary directory names" \
    "$(files_with_checksums "$link_tmp")"
fi
if [[ "$(find "$link_tmp" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" -ne 1 ]]; then
  fail "the run left something beside the directory the link named" "$(find "$link_tmp" -mindepth 1 -maxdepth 1)"
fi

# No temporary directory any more: the removal says it removed nothing (an
# `rm -rf` of a path that is not there succeeds, and would have said
# "removed"), and the run fails at the smoke, which has no archive left.
gone_state="$TEST_ROOT/own-target-gone"
gone_log="$TEST_ROOT/own-target-gone.log"
status="$(run_checker_own_target "$CHECKER" "$gone_state" "$gone_log" "$TEST_ROOT/own-target-gone-tmp" \
  PYTHON="$changing_python" BEFORE_REMOVAL=gone)"
if [[ "$status" -eq 0 ]]; then
  fail "a run whose temporary directory was gone before the smoke passed" "$(cat "$gone_log")"
fi
grep -Fqx "$not_own_line" "$gone_log" ||
  fail "the removal did not refuse a temporary directory that is no longer there" "$(cat "$gone_log")"
if grep -Fq "package build directories: removed" "$gone_log"; then
  fail "the run said it removed package build directories that were not there" "$(cat "$gone_log")"
fi
grep -Fq "missing staged verified archive" "$gone_log" ||
  fail "the smoke's missing archive was not surfaced after a refused removal" "$(cat "$gone_log")"
echo "release packaging rows: a link in place of the package build directory, and no temporary directory: removal refused, the smoke's verdict stands"

# A removal that fails: this `rm` refuses the run's package build directory
# and is the real one for everything else. The run says the directories are
# still there, goes on to the smoke with every archive and keeps the status
# its checks give it: 0 when the smoke passes, not 0 when it fails.
real_rm="$(command -v rm)"
failing_rm="$TEST_ROOT/failing-rm"
mkdir -p "$failing_rm"
cat > "$failing_rm/rm" <<EOF
#!/usr/bin/env bash
for arg in "\$@"; do
  case "\$arg" in
    */targets)
      echo "rm: intentional failure on the package build directory" >&2
      exit 1
      ;;
  esac
done
exec "$real_rm" "\$@"
EOF
chmod +x "$failing_rm/rm"

failed_removal_state="$TEST_ROOT/failed-removal"
failed_removal_log="$TEST_ROOT/failed-removal.log"
failed_removal_tmp="$TEST_ROOT/failed-removal-tmp"
status="$(run_checker_own_target "$CHECKER" "$failed_removal_state" "$failed_removal_log" "$failed_removal_tmp" \
  PATH="$failing_rm:$PATH")"
if [[ "$status" -ne 0 ]]; then
  fail "a removal that failed turned a passing packaging run red" "$(cat "$failed_removal_log")"
fi
grep -Fqx "$not_removed_line" "$failed_removal_log" ||
  fail "a removal that failed was not reported" "$(cat "$failed_removal_log")"
grep -Fq "rm: intentional failure on the package build directory" "$failed_removal_log" ||
  fail "the error of the removal that failed was not surfaced" "$(cat "$failed_removal_log")"
expect_package_dirs_at_smoke "$failed_removal_state" present "a removal that failed" "$failed_removal_log"
[[ -f "$failed_removal_state/facade-target" ]] ||
  fail "the link smoke did not get every staged archive after a removal that failed" "$(cat "$failed_removal_log")"
if [[ "$(find "$failed_removal_tmp" -mindepth 1 | wc -l | tr -d ' ')" -ne 0 ]]; then
  fail "the run whose removal failed left its temporary directory behind" "$(find "$failed_removal_tmp" -mindepth 1)"
fi

failed_both_state="$TEST_ROOT/failed-removal-failed-smoke"
failed_both_log="$TEST_ROOT/failed-removal-failed-smoke.log"
status="$(run_checker_own_target "$CHECKER" "$failed_both_state" "$failed_both_log" \
  "$TEST_ROOT/failed-removal-failed-smoke-tmp" PATH="$failing_rm:$PATH" FAIL_SMOKE=1)"
if [[ "$status" -eq 0 ]]; then
  fail "a removal that failed hid a failing link smoke" "$(cat "$failed_both_log")"
fi
grep -Fqx "$not_removed_line" "$failed_both_log" ||
  fail "a removal that failed before a failing smoke was not reported" "$(cat "$failed_both_log")"
grep -Fq "error: intentional link smoke failure" "$failed_both_log" ||
  fail "the failing link smoke's error was not surfaced" "$(cat "$failed_both_log")"
echo "release packaging rows: a removal that fails: reported, a passing run stays 0 with every archive staged, a failing smoke still fails"

# A removal that succeeds changes no verdict either: a smoke that fails
# after it still fails the run, and a check that fails before it ends the
# run before anything is removed and before the smoke.
failed_smoke_state="$TEST_ROOT/own-target-failed-smoke"
failed_smoke_log="$TEST_ROOT/own-target-failed-smoke.log"
status="$(run_checker_own_target "$CHECKER" "$failed_smoke_state" "$failed_smoke_log" \
  "$TEST_ROOT/own-target-failed-smoke-tmp" FAIL_SMOKE=1)"
if [[ "$status" -eq 0 ]]; then
  fail "a failing link smoke after the removal was hidden" "$(cat "$failed_smoke_log")"
fi
expect_package_dirs_at_smoke "$failed_smoke_state" absent "a failing smoke after the removal" "$failed_smoke_log"
grep -Fq "error: intentional link smoke failure" "$failed_smoke_log" ||
  fail "the failing link smoke's error was not surfaced after the removal" "$(cat "$failed_smoke_log")"

failed_check_state="$TEST_ROOT/own-target-failed-check"
failed_check_log="$TEST_ROOT/own-target-failed-check.log"
status="$(run_checker_own_target "$CHECKER" "$failed_check_state" "$failed_check_log" \
  "$TEST_ROOT/own-target-failed-check-tmp" CARET_INTERNAL_CRATE=gamma)"
if [[ "$status" -eq 0 ]]; then
  fail "an inexact packaged requirement was accepted without a CARGO_TARGET_DIR" "$(cat "$failed_check_log")"
fi
# The backquotes are the check's own text.
# shellcheck disable=SC2016
grep -Fq 'gamma-0.0.0.crate: [target.cfg(unix).dev-dependencies] `renamed-beta` requires `0.0.0`, not `=0.0.0`' \
  "$failed_check_log" ||
  fail "the archive check did not read the staged archives without a CARGO_TARGET_DIR" "$(cat "$failed_check_log")"
if grep -Fq "package build directories:" "$failed_check_log"; then
  fail "package build directories were handled before every archive check had passed" "$(cat "$failed_check_log")"
fi
[[ ! -f "$failed_check_state/facade-target" ]] ||
  fail "the link smoke ran after a failed archive check without a CARGO_TARGET_DIR"
echo "release packaging rows: a failing smoke after the removal still fails, a failing archive check ends the run before the removal"

# Each crate's build output goes as soon as its archive is written, when the
# package build directories are the run's own. Nightly run 47021155144 ended
# its last package build with "No space left on device": 366 MiB free of
# 147718 MiB and 84596 MiB in the 47 per-crate directories. The rows below
# read what the run's package build directory holds after the last archive
# check, which is before the whole directory is removed (the interpreter's
# "record"). The fixture's cargo leaves beside each archive the unpacked
# sources, a build output and two files of its own, and the caller's row
# above found them all in a caller's directory.

# The names a record holds when each crate's directory holds its archive and
# nothing else.
only_archives_left=""
for crate in alpha beta gamma; do
  only_archives_left+="./$crate"$'\n'"./$crate/package"$'\n'"./$crate/package/$crate-0.0.0.crate"$'\n'
done

# No CARGO_TARGET_DIR: each crate's directory holds its archive and nothing
# else, the smoke still gets every archive, and the checkout the per-crate
# link names is untouched.
per_crate_state="$TEST_ROOT/per-crate-removal"
per_crate_log="$TEST_ROOT/per-crate-removal.log"
per_crate_left="$TEST_ROOT/per-crate-removal.left"
status="$(run_checker_own_target "$CHECKER" "$per_crate_state" "$per_crate_log" "$TEST_ROOT/per-crate-removal-tmp" \
  PYTHON="$changing_python" BEFORE_REMOVAL=record RECORD_TO="$per_crate_left")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run that removes each crate's build output failed" "$(cat "$per_crate_log")"
fi
[[ -f "$per_crate_left" ]] ||
  fail "the run's package build directory was not recorded after the last archive check" "$(cat "$per_crate_log")"
if [[ "$(cat "$per_crate_left")"$'\n' != "$only_archives_left" ]]; then
  fail "a crate's package build directory held more than its archive after the last package build" \
    "$(cat "$per_crate_left")" "$(cat "$per_crate_log")"
fi
grep -Fqx "$removed_output_line" "$per_crate_log" ||
  fail "the run did not say it removes each crate's build output" "$(cat "$per_crate_log")"
if grep -Fq "BUILD OUTPUT NOT ALL REMOVED" "$per_crate_log"; then
  fail "a run that removed each crate's build output said one was left" "$(cat "$per_crate_log")"
fi
[[ -f "$per_crate_state/facade-target" ]] ||
  fail "the link smoke did not get every staged archive after the per-crate removals" "$(cat "$per_crate_log")"
[[ "$(cat "$FIXTURE/crates/meerkat-core/kept-source")" == source ]] ||
  fail "a per-crate removal reached the checkout the per-crate link names"

# The same script without the per-crate removal: the record then holds what
# the fixture's cargo left, so the row above reads a removal and not an
# empty fixture.
no_per_crate_scripts="$TEST_ROOT/scripts-no-per-crate-removal"
mkdir -p "$no_per_crate_scripts"
ln -s "$REPO_ROOT"/scripts/* "$no_per_crate_scripts/"
rm -- "$no_per_crate_scripts/check-rust-release-packaging.sh"
# The literal shell variables identify the mutation site.
# shellcheck disable=SC2016
awk -v old='        drop_own_package_build "$crate" "$target_dir"' \
  '$0 == old { next } { print }' \
  "$CHECKER" > "$no_per_crate_scripts/check-rust-release-packaging.sh"
chmod +x "$no_per_crate_scripts/check-rust-release-packaging.sh"
if cmp -s "$CHECKER" "$no_per_crate_scripts/check-rust-release-packaging.sh"; then
  fail "the line that removes a crate's build output is not in the packaging script"
fi
no_per_crate_log="$TEST_ROOT/no-per-crate-removal.log"
no_per_crate_left="$TEST_ROOT/no-per-crate-removal.left"
status="$(run_checker_own_target "$no_per_crate_scripts/check-rust-release-packaging.sh" \
  "$TEST_ROOT/no-per-crate-removal" "$no_per_crate_log" "$TEST_ROOT/no-per-crate-removal-tmp" \
  PYTHON="$changing_python" BEFORE_REMOVAL=record RECORD_TO="$no_per_crate_left")"
if [[ "$status" -ne 0 ]]; then
  fail "the packaging script without its per-crate removal failed" "$(cat "$no_per_crate_log")"
fi
for crate in alpha beta gamma; do
  for left in "./$crate/debug/deps/lib$crate.rlib" "./$crate/package/$crate-0.0.0/Cargo.toml" \
    "./$crate/package/meerkat-core" "./$crate/CACHEDIR.TAG" "./$crate/.rustc_info.json"; do
    grep -Fqx "$left" "$no_per_crate_left" ||
      fail "the fixture's cargo left no such file for a per-crate removal to remove" "$left" \
        "$(cat "$no_per_crate_left")"
  done
done
echo "release packaging rows: no CARGO_TARGET_DIR: each crate's directory holds its archive alone after the last package build, every archive staged, the checkout untouched"

# A per-crate removal that fails: this `rm` refuses a crate's build output
# and is the real one for everything else. The run names each crate whose
# build output is still there, goes on, stages every archive and keeps the
# status its checks give it.
failing_output_rm="$TEST_ROOT/failing-output-rm"
mkdir -p "$failing_output_rm"
cat > "$failing_output_rm/rm" <<EOF
#!/usr/bin/env bash
for arg in "\$@"; do
  case "\$arg" in
    */debug)
      echo "rm: intentional failure on a crate's build output" >&2
      exit 1
      ;;
  esac
done
exec "$real_rm" "\$@"
EOF
chmod +x "$failing_output_rm/rm"
failed_output_state="$TEST_ROOT/failed-output-removal"
failed_output_log="$TEST_ROOT/failed-output-removal.log"
failed_output_left="$TEST_ROOT/failed-output-removal.left"
failed_output_tmp="$TEST_ROOT/failed-output-removal-tmp"
status="$(run_checker_own_target "$CHECKER" "$failed_output_state" "$failed_output_log" "$failed_output_tmp" \
  PATH="$failing_output_rm:$PATH" PYTHON="$changing_python" BEFORE_REMOVAL=record RECORD_TO="$failed_output_left")"
if [[ "$status" -ne 0 ]]; then
  fail "a per-crate removal that failed turned a passing packaging run red" "$(cat "$failed_output_log")"
fi
for crate in alpha beta gamma; do
  grep -Eq "^  $crate +BUILD OUTPUT NOT ALL REMOVED\$" "$failed_output_log" ||
    fail "a crate whose build output could not be removed was not named" "$crate" "$(cat "$failed_output_log")"
  grep -Fqx "./$crate/debug/deps/lib$crate.rlib" "$failed_output_left" ||
    fail "the row's rm did not leave the crate's build output in place" "$crate" "$(cat "$failed_output_left")"
done
grep -Fq "rm: intentional failure on a crate's build output" "$failed_output_log" ||
  fail "the error of the per-crate removal that failed was not surfaced" "$(cat "$failed_output_log")"
[[ -f "$failed_output_state/facade-target" ]] ||
  fail "the link smoke did not get every staged archive after a per-crate removal that failed" \
    "$(cat "$failed_output_log")"
if [[ "$(find "$failed_output_tmp" -mindepth 1 | wc -l | tr -d ' ')" -ne 0 ]]; then
  fail "the run whose per-crate removals failed left its temporary directory behind" \
    "$(find "$failed_output_tmp" -mindepth 1)"
fi
echo "release packaging rows: a per-crate removal that fails: each crate named, a passing run stays 0 with every archive staged"

# A crate's directory that is a link when its package build ends: the
# per-crate removal leaves it alone. The removal's first step would not enter
# the link, but its second starts in the `package` directory below it and so
# would reach the directory the link names and remove everything there but
# the archive. The run itself goes on: its checks read the archive through
# the link, and the removal before the smoke removes the link and not what
# it names.
linked_crate_state="$TEST_ROOT/per-crate-linked-directory"
linked_crate_log="$TEST_ROOT/per-crate-linked-directory.log"
linked_crate_elsewhere="$TEST_ROOT/per-crate-linked-directory-elsewhere"
mkdir -p "$linked_crate_elsewhere"
status="$(run_checker_own_target "$CHECKER" "$linked_crate_state" "$linked_crate_log" \
  "$TEST_ROOT/per-crate-linked-directory-tmp" LINK_CRATE=beta LINK_CRATE_TO="$linked_crate_elsewhere/beta")"
if [[ "$status" -ne 0 ]]; then
  fail "a packaging run in which one crate's directory became a link failed" "$(cat "$linked_crate_log")"
fi
package_build_complete "$linked_crate_elsewhere" beta ||
  fail "a per-crate removal reached through a link into the directory it names" \
    "$(find "$linked_crate_elsewhere" | sort)" "$(cat "$linked_crate_log")"
if grep -Fq "BUILD OUTPUT NOT ALL REMOVED" "$linked_crate_log"; then
  fail "a crate whose directory the removal left alone was named as not removed" "$(cat "$linked_crate_log")"
fi
echo "release packaging rows: a crate's directory that is a link when its package build ends is left alone"

# A package build that fails without a CARGO_TARGET_DIR: the failure is named
# and the run fails, as with one.
failed_build_state="$TEST_ROOT/per-crate-failed-build"
failed_build_log="$TEST_ROOT/per-crate-failed-build.log"
status="$(run_checker_own_target "$CHECKER" "$failed_build_state" "$failed_build_log" \
  "$TEST_ROOT/per-crate-failed-build-tmp" FAIL_CRATE=beta)"
if [[ "$status" -eq 0 ]]; then
  fail "an intentional package failure was hidden without a CARGO_TARGET_DIR" "$(cat "$failed_build_log")"
fi
grep -Fq "beta                              FAIL" "$failed_build_log" ||
  fail "the failing package was not named without a CARGO_TARGET_DIR" "$(cat "$failed_build_log")"
grep -Fq "error: intentional package failure for beta" "$failed_build_log" ||
  fail "the package error was not surfaced without a CARGO_TARGET_DIR" "$(cat "$failed_build_log")"
echo "release packaging rows: a package build that fails without a CARGO_TARGET_DIR is still named and still fails the run"

# The Nightly's packaging job gives the check no CARGO_TARGET_DIR. The
# workflow sets one for all its jobs, and with it the check keeps the
# per-crate directories and their build output (the caller's row above): the
# job's step unsets it on the line before the check, so there the
# directories belong to the run. Each worker reuses its own build output
# until the check drops both directories before the link smoke. The
# step runs the check through scripts/run-memory-limited, which runs its
# command in the environment it was started in.
nightly_packaging_job="$(awk '
  /^  release-packaging:[[:space:]]*$/ { in_job = 1; next }
  in_job && /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { in_job = 0 }
  in_job { print }
' "$REPO_ROOT/.github/workflows/nightly.yml")"
[[ -n "$nightly_packaging_job" ]] ||
  fail "nightly.yml has no release-packaging job"
awk '
  /^      - name:/ { packaging = ($0 == "      - name: Check Rust release packaging"); env = 0 }
  packaging && /^        [^ ]/ { env = ($0 == "        env:") }
  env && /^          MEERKAT_PACKAGE_BUILD_SLOTS: "1"$/ { found = 1 }
  END { exit !found }
' <<< "$nightly_packaging_job" ||
  fail "Nightly does not enable temporary build slots"
nightly_packaging_run="$(printf '%s\n' "$nightly_packaging_job" | awk '
  { line = $0; sub(/^[[:space:]]+/, "", line) }
  line == "bash scripts/run-memory-limited \"Release packaging\" make check-rust-release-packaging" { print last }
  { last = line }
')"
if [[ "$nightly_packaging_run" != 'unset CARGO_TARGET_DIR' ]]; then
  fail "the Nightly's packaging step does not unset CARGO_TARGET_DIR on the line before the check" \
    "$nightly_packaging_run"
fi
if printf '%s\n' "$nightly_packaging_job" | grep -Eq '^[[:space:]]*make check-rust-release-packaging[[:space:]]*$'; then
  fail "the Nightly's packaging job also runs the check outside the memory limit"
fi
echo "release packaging rows: the Nightly's packaging step gives the check no CARGO_TARGET_DIR"

echo "release packaging isolation contract holds"
