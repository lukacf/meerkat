#!/usr/bin/env bash
# Contract test for scripts/ci-clippy-sccache-wrapper, the RUSTC_WRAPPER of
# the CI Clippy lanes and of the lanes that build or check meerkat-meta's
# library test target: only a crate Clippy does not lint (not a primary
# package, `--no-deps` in effect) reaches sccache as plain rustc; everything
# else keeps clippy-driver, so no lint is ever skipped; and that one target
# gets rustc's dependency graph, under Clippy and without it.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WRAPPER="$REPO_ROOT/scripts/ci-clippy-sccache-wrapper"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/ci-clippy-sccache-wrapper.XXXXXX")"
trap 'rm -rf "$TEST_ROOT"' EXIT

# A stand-in sccache that prints the command it was asked to run.
cat > "$TEST_ROOT/sccache" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*"
EOF
chmod +x "$TEST_ROOT/sccache"
export SCCACHE_PATH="$TEST_ROOT/sccache"

failures=0
check() {
  local label="$1" expected="$2"
  shift 2
  local actual
  actual="$(env "$@")"
  if [[ "$actual" == "$expected" ]]; then
    printf 'PASS %s\n' "$label"
  else
    printf 'FAIL %s: ran "%s", expected "%s"\n' "$label" "$actual" "$expected" >&2
    failures=$((failures + 1))
  fi
}

# cargo-clippy's own arguments, as it hands them to clippy-driver.
no_deps='--no-deps__CLIPPY_HACKERY__-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__'
deps='-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__'

check "a dependency crate under --no-deps compiles as rustc" \
  "rustc --crate-name dep src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs
check "a primary package keeps clippy-driver" \
  "/toolchain/bin/clippy-driver rustc --crate-name linted src/lib.rs" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name linted src/lib.rs
check "without --no-deps clippy-driver lints every workspace crate" \
  "/toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS="$deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs
check "without CLIPPY_ARGS nothing is rewritten" \
  "/toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE -u CLIPPY_ARGS \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs
check "a lint argument that merely contains --no-deps does not count" \
  "/toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS='-A__CLIPPY_HACKERY__--no-deps-please__CLIPPY_HACKERY__' \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs
check "--no-deps after other clippy arguments counts" \
  "rustc --crate-name dep src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS='-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__--no-deps__CLIPPY_HACKERY__' \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name dep src/lib.rs
check "a registry crate (no workspace wrapper) is unchanged" \
  "rustc --crate-name serde src/lib.rs" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" rustc --crate-name serde src/lib.rs
check "a lone clippy-driver argument is unchanged" \
  "/toolchain/bin/clippy-driver" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver

# The library test target of meerkat-meta is linted with rustc's dependency
# graph (see the wrapper's header): without it the compiler's 32-bit task
# index runs out. Nothing else gains the argument.
deps_dir="$TEST_ROOT/target/debug/deps"
graph_dir="$TEST_ROOT/target/debug/incremental"
check "meerkat-meta's library test target is linted with the dependency graph" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir -C incremental=$graph_dir" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir"
if [[ -d "$graph_dir" ]]; then
  printf 'PASS %s\n' "the dependency graph directory exists before the compiler starts"
else
  printf 'FAIL %s\n' "the dependency graph directory was not created" >&2
  failures=$((failures + 1))
fi
check "the same target with --out-dir=PATH gets the same directory" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir=$deps_dir -C incremental=$graph_dir" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test "--out-dir=$deps_dir"
check "meerkat-meta's library target keeps the lane's setting" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --out-dir $deps_dir" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --out-dir "$deps_dir"
check "another crate's library test target keeps the lane's setting" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_core src/lib.rs --test --out-dir $deps_dir" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_core src/lib.rs --test --out-dir "$deps_dir"
check "an integration test target of meerkat-meta keeps the lane's setting" \
  "/toolchain/bin/clippy-driver rustc --crate-name meta_identity_methods tests/meta_identity_methods.rs --test --out-dir $deps_dir" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meta_identity_methods tests/meta_identity_methods.rs --test --out-dir "$deps_dir"
check "an incremental argument Cargo passed is not doubled" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir -C incremental=/cargo/own" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir" -C incremental=/cargo/own
check "the joined form of Cargo's incremental argument is not doubled either" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir -Cincremental=/cargo/own" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir" -Cincremental=/cargo/own
check "meerkat-meta's test target as a dependency under --no-deps compiles as rustc, unchanged" \
  "rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir" \
  -u CARGO_PRIMARY_PACKAGE CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir"
check "without an output directory nothing is added" \
  "/toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test" \
  CARGO_PRIMARY_PACKAGE=1 CLIPPY_ARGS="$no_deps" \
  "$WRAPPER" /toolchain/bin/clippy-driver rustc --crate-name meerkat_meta src/lib.rs --test

# A build or a check of that target is the same compilation without Clippy
# (the unit rows build one part of it, the closure check checks it whole), so
# it meets the same limit and gets the graph as well. Nothing else does.
check "a build of meerkat-meta's library test target gets the dependency graph" \
  "/toolchain/bin/rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir -C incremental=$graph_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" /toolchain/bin/rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir"
check "a check of the same target gets it too" \
  "rustc --crate-name meerkat_meta src/lib.rs --emit=dep-info,metadata --test --out-dir=$deps_dir -C incremental=$graph_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meerkat_meta src/lib.rs --emit=dep-info,metadata --test "--out-dir=$deps_dir"
check "a build of meerkat-meta's library keeps the lane's setting" \
  "rustc --crate-name meerkat_meta src/lib.rs --out-dir $deps_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meerkat_meta src/lib.rs --out-dir "$deps_dir"
check "a build of another crate's library test target keeps the lane's setting" \
  "rustc --crate-name meerkat_core src/lib.rs --test --out-dir $deps_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meerkat_core src/lib.rs --test --out-dir "$deps_dir"
check "a build of an integration test target of meerkat-meta keeps the lane's setting" \
  "rustc --crate-name meta_identity_methods tests/meta_identity_methods.rs --test --out-dir $deps_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meta_identity_methods tests/meta_identity_methods.rs --test --out-dir "$deps_dir"
check "a build with Cargo's own incremental argument is not doubled" \
  "rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir -C incremental=/cargo/own" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir" -C incremental=/cargo/own
check "a build of the target for a package Cargo was not asked for is unchanged" \
  "rustc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir" \
  -u CLIPPY_ARGS -u CARGO_PRIMARY_PACKAGE \
  "$WRAPPER" rustc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir"
check "a build of the target without an output directory is unchanged" \
  "rustc --crate-name meerkat_meta src/lib.rs --test" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" rustc --crate-name meerkat_meta src/lib.rs --test
check "a program that is neither the compiler nor Clippy's driver is unchanged" \
  "/toolchain/bin/rustdoc --crate-name meerkat_meta src/lib.rs --test --out-dir $deps_dir" \
  -u CLIPPY_ARGS CARGO_PRIMARY_PACKAGE=1 \
  "$WRAPPER" /toolchain/bin/rustdoc --crate-name meerkat_meta src/lib.rs --test --out-dir "$deps_dir"

if [[ "$failures" -ne 0 ]]; then
  echo "${failures} ci-clippy-sccache-wrapper contract failures" >&2
  exit 1
fi
echo "ci-clippy-sccache-wrapper contracts hold"
