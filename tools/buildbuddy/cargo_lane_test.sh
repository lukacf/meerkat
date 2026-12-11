#!/usr/bin/env bash
set -euo pipefail

lane="${1:?lane is required}"
runfiles_root="${TEST_SRCDIR:?}/${TEST_WORKSPACE:?}"
work_root="${TEST_TMPDIR:?}/workspace"

find_tool() {
  local name="$1"
  find "${TEST_SRCDIR}" -path "*${host_triple}__stable_tools*/bin/${name}" \( -type f -o -type l \) | head -1
}

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    host_triple="aarch64-apple-darwin"
    cargo_nextest_repo="cargo_nextest_darwin_arm64"
    node_repo="node_darwin_arm64"
    ;;
  Linux-x86_64)
    host_triple="x86_64-unknown-linux-gnu"
    cargo_nextest_repo="cargo_nextest_linux_x86_64"
    node_repo="node_linux_x86_64"
    ;;
  *)
    echo "unsupported BuildBuddy cargo lane host: $(uname -s)-$(uname -m)" >&2
    exit 127
    ;;
esac

cargo_bin="$(find_tool cargo)"
rustc_bin="$(find_tool rustc)"
rustdoc_bin="$(find_tool rustdoc)"
rustfmt_bin="$(find_tool rustfmt)"
rust_objcopy_bin="$(find_tool rust-objcopy)"
rust_lld_bin="$(find_tool rust-lld)"
if [[ -z "${cargo_bin}" || -z "${rustc_bin}" ]]; then
  echo "rules_rust cargo/rustc runfiles were not found" >&2
  exit 127
fi

copy_workspace() {
  local attempt log status statuses
  for attempt in 1 2 3; do
    rm -rf "${work_root}"
    mkdir -p "${work_root}"
    log="${TEST_TMPDIR}/workspace-copy-${attempt}.log"
    set +e
    (
      cd "${runfiles_root}"
      tar -chf - --exclude='.git' --exclude='bazel-*' --exclude='target' --exclude='target-*' .
    ) 2>"${log}" | tar -xf - -C "${work_root}" 2>>"${log}"
    statuses=("${PIPESTATUS[@]}")
    set -e
    if [[ "${statuses[0]}" == "0" && "${statuses[1]}" == "0" ]]; then
      return
    fi
    if grep -Fq 'file changed as we read it' "${log}" && [[ "${attempt}" -lt 3 ]]; then
      cat "${log}" >&2
      echo "workspace copy observed changing runfile; retrying (${attempt}/3)" >&2
      sleep "${attempt}"
      continue
    fi
    cat "${log}" >&2
    status="${statuses[0]}"
    if [[ "${status}" == "0" ]]; then
      status="${statuses[1]}"
    fi
    exit "${status}"
  done
}

copy_workspace

export CARGO="${cargo_bin}"
export RUSTC="${rustc_bin}"
if [[ -n "${rustdoc_bin}" ]]; then
  export RUSTDOC="${rustdoc_bin}"
fi
if [[ -n "${rustfmt_bin}" ]]; then
  export RUSTFMT="${rustfmt_bin}"
fi
tool_dirs=("$(dirname "${cargo_bin}")")
if [[ -n "${rust_objcopy_bin}" ]]; then
  tool_dirs+=("$(dirname "${rust_objcopy_bin}")")
fi
if [[ -n "${rust_lld_bin}" ]]; then
  tool_dirs+=("$(dirname "${rust_lld_bin}")")
fi
tool_path="$(IFS=:; printf '%s' "${tool_dirs[*]}")"
export PATH="${tool_path}:${PATH:-/usr/bin:/bin:/usr/sbin:/sbin}"
export CARGO_HOME="${MEERKAT_HOST_CARGO_HOME:-${TEST_TMPDIR}/cargo-home}"
export CARGO_TARGET_DIR="${TEST_TMPDIR}/cargo-target"
export CARGO_INCREMENTAL=0
export CARGO_TERM_COLOR=always

cd "${work_root}"
# Parity with scripts/repo-cargo: source-level tests (meerkat's
# brain_swap_surface_parity reads other crates' files) resolve the workspace
# from this variable, falling back to the cwd only when it is the workspace.
# Cargo runs test binaries from the crate directory, whose Cargo.toml made the
# fallback pick `<workspace>/meerkat` and fail every read on the 09-16 lane.
export MEERKAT_WORKSPACE_ROOT="${work_root}"

# The pinned cargo-nextest from runfiles, invoked directly (`cargo-nextest
# nextest run ...`) as in full_lane_test.sh: `cargo nextest` would resolve the
# subcommand from $CARGO_HOME/bin first.
configure_cargo_nextest() {
  CARGO_NEXTEST="$(find "${TEST_SRCDIR}" -path "*${cargo_nextest_repo}/cargo-nextest" \( -type f -o -type l \) | head -1)"
  if [[ -z "${CARGO_NEXTEST}" ]]; then
    echo "pinned cargo-nextest runfile was not found" >&2
    exit 127
  fi
  export CARGO_NEXTEST
}

# A package's test selection as every Cargo test lane passes it: the package
# and its test features (scripts/core-workspace-args.mjs --tests -p NAME, run
# with the pinned Node from runfiles; the Makefile's TEST_PACKAGES is the same
# call). No dev-dependency turns those features on, and a test build without
# them does not compile in this repository (the crates' test-feature
# canaries, armed by .cargo/config.toml).
test_package_args=()
load_test_package_args() {
  local package="$1"
  local node_bin selection arg
  node_bin="$(find "${TEST_SRCDIR}" -path "*${node_repo}/bin/node" \( -type f -o -type l \) | head -1)"
  if [[ -z "${node_bin}" ]]; then
    echo "pinned Node runfile was not found" >&2
    exit 127
  fi
  selection="$(CARGO="${CARGO}" "${node_bin}" scripts/core-workspace-args.mjs --tests -p "${package}")" || {
    echo "cannot derive the test selection of ${package} (scripts/core-workspace-args.mjs)" >&2
    exit 1
  }
  test_package_args=()
  while IFS= read -r arg; do
    if [[ -n "${arg}" ]]; then
      test_package_args+=("${arg}")
    fi
  done <<<"${selection}"
  if [[ "${#test_package_args[@]}" -eq 0 ]]; then
    echo "scripts/core-workspace-args.mjs --tests -p ${package} printed no selection" >&2
    exit 1
  fi
}

# meerkat's MCP tests spawn the exact mcp-test-server binary named by
# MEERKAT_MCP_TEST_SERVER and fail without it (the Bazel-native targets set it
# from runfiles). Build it with the lane's cargo and target dir and name the
# artifact explicitly, as full_lane_test.sh does.
export_mcp_test_server_fixture() {
  "${CARGO}" build -p mcp-test-server --bin mcp-test-server --locked
  MEERKAT_MCP_TEST_SERVER="${CARGO_TARGET_DIR}/debug/mcp-test-server"
  if [[ ! -x "${MEERKAT_MCP_TEST_SERVER}" ]]; then
    echo "mcp-test-server fixture was not built at ${MEERKAT_MCP_TEST_SERVER}" >&2
    exit 1
  fi
  export MEERKAT_MCP_TEST_SERVER
}

run_feature_matrix_lane() {
  local feature_lane="$1"
  case "${feature_lane}" in
    test-feature-matrix-tools-comms)
      "${CARGO}" check -p meerkat-tools --no-default-features --features comms
      ;;
    test-feature-matrix-tools-mcp)
      "${CARGO}" check -p meerkat-tools --no-default-features --features mcp
      ;;
    test-feature-matrix-tools-comms-mcp)
      "${CARGO}" check -p meerkat-tools --no-default-features --features comms,mcp
      ;;
    test-feature-matrix-meerkat-openai-memory)
      "${CARGO}" check -p meerkat --no-default-features --features openai,memory-store
      ;;
    test-feature-matrix-meerkat-gemini-jsonl)
      "${CARGO}" check -p meerkat --no-default-features --features gemini,jsonl-store
      ;;
    test-feature-matrix-meerkat-skills)
      "${CARGO}" check -p meerkat --no-default-features --features skills
      "${CARGO}" check -p meerkat --no-default-features --features skills,comms
      ;;
    test-feature-matrix-meerkat-all-providers-check)
      "${CARGO}" check -p meerkat --features all-providers,comms,mcp
      ;;
    # Facade persistence without jsonl-store while meerkat-store/jsonl is on,
    # as feature unification from any sibling crate does: the backend match
    # must stay exhaustive with its typed refusal arm (E0004 otherwise).
    test-feature-matrix-meerkat-session-store-jsonl)
      "${CARGO}" check -p meerkat --no-default-features --features session-store,meerkat-store/jsonl
      ;;
    test-feature-matrix-mob-minimal)
      "${CARGO}" check -p meerkat-mob --no-default-features
      ;;
    test-feature-matrix-mob-runtime-adapter)
      "${CARGO}" check -p meerkat-mob --no-default-features --features runtime-adapter
      ;;
    # As `make test-feature-matrix-lib` runs it: nextest, one process per
    # test (see the Native unit lanes in BUILD.bazel), with the facade's test
    # features. Run as one `cargo test` process, the 0.9 graph failed tests
    # that pass in isolation (a reviewed connector's grant refused as
    # ConfigurationUnavailable, head-canonical brain-swap turns past their
    # 5 s settle budget), and local single-process runs failed a different
    # set each time; the cause is not established. Under nextest the whole
    # selection passed locally.
    test-feature-matrix-meerkat-all-providers-tests)
      configure_cargo_nextest
      load_test_package_args meerkat
      export_mcp_test_server_fixture
      "${CARGO_NEXTEST}" nextest run "${test_package_args[@]}" \
        --features all-providers,comms,mcp --no-fail-fast
      ;;
    *)
      echo "unknown cargo-equivalent feature-matrix lane: ${feature_lane}" >&2
      exit 2
      ;;
  esac
}

case "${lane}" in
  # As `make test-minimal` runs it.
  test-minimal)
    "${CARGO}" check -p meerkat-core
    "${CARGO}" check -p meerkat-client --no-default-features
    "${CARGO}" check -p meerkat-store --no-default-features
    "${CARGO}" check -p meerkat-tools --no-default-features
    "${CARGO}" check -p meerkat --no-default-features
    "${CARGO}" check -p rkat --no-default-features
    configure_cargo_nextest
    load_test_package_args meerkat-core
    "${CARGO_NEXTEST}" nextest run "${test_package_args[@]}"
    ;;
  test-feature-matrix-lib)
    for feature_lane in \
      test-feature-matrix-tools-comms \
      test-feature-matrix-tools-mcp \
      test-feature-matrix-tools-comms-mcp \
      test-feature-matrix-meerkat-openai-memory \
      test-feature-matrix-meerkat-gemini-jsonl \
      test-feature-matrix-meerkat-skills \
      test-feature-matrix-meerkat-all-providers-check \
      test-feature-matrix-meerkat-session-store-jsonl \
      test-feature-matrix-mob-minimal \
      test-feature-matrix-mob-runtime-adapter \
      test-feature-matrix-meerkat-all-providers-tests; do
      run_feature_matrix_lane "${feature_lane}"
    done
    ;;
  test-feature-matrix-*)
    run_feature_matrix_lane "${lane}"
    ;;
  *)
    echo "unknown cargo-equivalent BuildBuddy lane: ${lane}" >&2
    exit 2
    ;;
esac
