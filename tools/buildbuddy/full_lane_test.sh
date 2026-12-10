#!/usr/bin/env bash
set -euo pipefail

lane="${1:?lane is required}"
runfiles_root="${TEST_SRCDIR:?}/${TEST_WORKSPACE:?}"
work_root="${TEST_TMPDIR:?}/workspace"

find_runfile() {
  local pattern="$1"
  find "${TEST_SRCDIR}" -path "${pattern}" \( -type f -o -type l \) | head -1
}

find_rust_tool() {
  local toolchain="$1"
  local name="$2"
  find_runfile "*${toolchain}*/bin/${name}"
}

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    host_triple="aarch64-apple-darwin"
    host_rust_toolchain="rust_macos_aarch64__aarch64-apple-darwin__stable_tools"
    nested_rustfmt_toolchain="rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools"
    wasm_rust_toolchain="rust_macos_aarch64__wasm32-unknown-unknown__stable_tools"
    node_repo="node_darwin_arm64"
    python_repo="python_darwin_arm64"
    cargo_deny_repo="cargo_deny_darwin_arm64"
    cargo_nextest_repo="cargo_nextest_darwin_arm64"
    wasm_pack_repo="wasm_pack_darwin_arm64"
    ;;
  Linux-x86_64)
    host_triple="x86_64-unknown-linux-gnu"
    host_rust_toolchain="rust_linux_x86_64__x86_64-unknown-linux-gnu__stable_tools"
    nested_rustfmt_toolchain="rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools"
    wasm_rust_toolchain="rust_linux_x86_64__wasm32-unknown-unknown__stable_tools"
    node_repo="node_linux_x86_64"
    python_repo="python_linux_x86_64"
    cargo_deny_repo="cargo_deny_linux_x86_64"
    cargo_nextest_repo="cargo_nextest_linux_x86_64"
    wasm_pack_repo="wasm_pack_linux_x86_64"
    ;;
  *)
    echo "unsupported BuildBuddy full lane host: $(uname -s)-$(uname -m)" >&2
    exit 127
    ;;
esac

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

prepend_path() {
  local dir="$1"
  if [[ -n "${dir}" ]]; then
    PATH="${dir}:${PATH:-/usr/bin:/bin:/usr/sbin:/sbin}"
  fi
}

append_rust_cfg() {
  local cfg="$1"
  if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    local unit_separator
    unit_separator=$'\x1f'
    case "${CARGO_ENCODED_RUSTFLAGS}" in
      *"${cfg}"*) ;;
      *)
        export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS}${unit_separator}--cfg${unit_separator}${cfg}"
        ;;
    esac
  else
    case " ${RUSTFLAGS:-} " in
      *" --cfg ${cfg} "* | *" --cfg=${cfg} "*) ;;
      *) export RUSTFLAGS="${RUSTFLAGS:-} --cfg ${cfg}" ;;
    esac
  fi
}

configure_rust() {
  local toolchain="$1"
  local cargo_bin rustc_bin rustdoc_bin rustfmt_bin rust_objcopy_bin rust_lld_bin
  cargo_bin="$(find_rust_tool "${toolchain}" cargo)"
  rustc_bin="$(find_rust_tool "${toolchain}" rustc)"
  rustdoc_bin="$(find_rust_tool "${toolchain}" rustdoc)"
  rustfmt_bin="$(find_rust_tool "${toolchain}" rustfmt)"
  rust_objcopy_bin="$(find_rust_tool "${toolchain}" rust-objcopy)"
  rust_lld_bin="$(find_rust_tool "${toolchain}" rust-lld)"
  if [[ -z "${cargo_bin}" || -z "${rustc_bin}" ]]; then
    echo "rules_rust cargo/rustc runfiles were not found for ${toolchain}" >&2
    exit 127
  fi

  export CARGO="${cargo_bin}"
  export RUSTC="${rustc_bin}"
  if [[ -n "${rustdoc_bin}" ]]; then
    export RUSTDOC="${rustdoc_bin}"
  fi
  if [[ -n "${rustfmt_bin}" ]]; then
    export RUSTFMT="${rustfmt_bin}"
  fi
  prepend_path "$(dirname "${cargo_bin}")"
  if [[ -n "${rust_objcopy_bin}" ]]; then
    prepend_path "$(dirname "${rust_objcopy_bin}")"
  fi
  if [[ -n "${rust_lld_bin}" ]]; then
    prepend_path "$(dirname "${rust_lld_bin}")"
  fi

  export CARGO_HOME="${MEERKAT_HOST_CARGO_HOME:-${TEST_TMPDIR}/cargo-home}"
  export CARGO_TARGET_DIR="${TEST_TMPDIR}/cargo-target"
  export CARGO_INCREMENTAL=0
  export CARGO_TERM_COLOR=always
}

configure_rust_with_wasm_target() {
  local host_cargo_bin wasm_std_dir toolchain_root sandbox_toolchain
  host_cargo_bin="$(find_rust_tool "${host_rust_toolchain}" cargo)"
  wasm_std_dir="$(find "${TEST_SRCDIR}" -path "*wasm32-unknown-unknown__stable_tools*/lib/rustlib/wasm32-unknown-unknown" -type d | head -1)"
  if [[ -z "${host_cargo_bin}" || -z "${wasm_std_dir}" ]]; then
    echo "host Rust toolchain or wasm32 std runfiles were not found" >&2
    exit 127
  fi

  toolchain_root="$(cd "$(dirname "${host_cargo_bin}")/.." && pwd -P)"
  sandbox_toolchain="${TEST_TMPDIR}/rust-toolchain-host-plus-wasm"
  rm -rf "${sandbox_toolchain}"
  mkdir -p "${sandbox_toolchain}"
  cp -a "${toolchain_root}/." "${sandbox_toolchain}/"
  rm -rf "${sandbox_toolchain}/lib/rustlib/wasm32-unknown-unknown"
  mkdir -p "${sandbox_toolchain}/lib/rustlib"
  cp -a "${wasm_std_dir}" "${sandbox_toolchain}/lib/rustlib/"

  export CARGO="${sandbox_toolchain}/bin/cargo"
  export RUSTC="${sandbox_toolchain}/bin/rustc"
  export RUSTDOC="${sandbox_toolchain}/bin/rustdoc"
  export RUSTFMT="${sandbox_toolchain}/bin/rustfmt"
  # `cargo clippy` resolves the external `cargo-clippy` subcommand from
  # $CARGO_HOME/bin before PATH, and CARGO_HOME is the executor image's
  # /usr/local/cargo, whose rustup proxy runs the image toolchain. That mixed a
  # 1.94.1 clippy-driver into a 1.94.0 build (E0514 "compiled by an
  # incompatible version of rustc") on the 2026-09-22 wasm-check lane. Name the
  # sandbox binary and fail closed if the toolchain does not ship it.
  export CARGO_CLIPPY="${sandbox_toolchain}/bin/cargo-clippy"
  if [[ ! -x "${CARGO_CLIPPY}" || ! -x "${sandbox_toolchain}/bin/clippy-driver" ]]; then
    echo "rules_rust host toolchain runfiles lack cargo-clippy/clippy-driver at ${sandbox_toolchain}/bin" >&2
    exit 127
  fi
  prepend_path "${sandbox_toolchain}/bin"
  prepend_path "${sandbox_toolchain}/lib/rustlib/${host_triple}/bin"
  export CARGO_HOME="${MEERKAT_HOST_CARGO_HOME:-${TEST_TMPDIR}/cargo-home}"
  export CARGO_TARGET_DIR="${TEST_TMPDIR}/cargo-target"
  export CARGO_INCREMENTAL=0
  export CARGO_TERM_COLOR=always
}

configure_node() {
  local node_bin npm_cli wrapper_dir
  node_bin="$(find_runfile "*${node_repo}/bin/node")"
  npm_cli="$(find_runfile "*${node_repo}/lib/node_modules/npm/bin/npm-cli.js")"
  if [[ -z "${node_bin}" || -z "${npm_cli}" ]]; then
    echo "pinned Node/npm runfiles were not found" >&2
    exit 127
  fi
  wrapper_dir="${TEST_TMPDIR}/node-wrapper"
  mkdir -p "${wrapper_dir}"
  printf '#!/usr/bin/env bash\nexec %q %q "$@"\n' "${node_bin}" "${npm_cli}" >"${wrapper_dir}/npm"
  chmod +x "${wrapper_dir}/npm"
  prepend_path "$(dirname "${node_bin}")"
  prepend_path "${wrapper_dir}"
  export NODE="${node_bin}"
  export NPM_CONFIG_CACHE="${TEST_TMPDIR}/npm-cache"
}

configure_python() {
  local python_bin
  python_bin="$(find_runfile "*${python_repo}/python/bin/python3.14")"
  if [[ -z "${python_bin}" ]]; then
    echo "pinned Python 3.14 runfiles were not found" >&2
    exit 127
  fi
  prepend_path "$(dirname "${python_bin}")"
  export PYTHON="${python_bin}"
  export PIP_CACHE_DIR="${TEST_TMPDIR}/pip-cache"
}

configure_cargo_deny() {
  local cargo_deny_bin
  cargo_deny_bin="$(find_runfile "*${cargo_deny_repo}/cargo-deny")"
  if [[ -z "${cargo_deny_bin}" ]]; then
    echo "pinned cargo-deny runfile was not found" >&2
    exit 127
  fi
  export CARGO_DENY="${cargo_deny_bin}"
}

configure_cargo_nextest() {
  local cargo_nextest_bin
  cargo_nextest_bin="$(find_runfile "*${cargo_nextest_repo}/cargo-nextest")"
  if [[ -z "${cargo_nextest_bin}" ]]; then
    echo "pinned cargo-nextest runfile was not found" >&2
    exit 127
  fi
  # Invoked directly (`cargo-nextest nextest run ...`), never through `cargo
  # nextest`: Cargo resolves external subcommands from $CARGO_HOME/bin first,
  # and CARGO_HOME here is the executor image's rustup home.
  export CARGO_NEXTEST="${cargo_nextest_bin}"
}

# Core's members and every member's test features, as every Cargo test lane
# selects them (scripts/core-workspace-args.mjs --tests; scripts/pre-push-unit.sh
# and scripts/run-build-backend-lane read the same selection). A bare
# `--workspace` would add the other products' packages and their feature
# requests on Core's crates, and a test build without the test features does
# not compile in this repository (the crates' test-feature canaries, armed by
# .cargo/config.toml). Needs configure_rust and configure_node first.
core_workspace_tests=()
load_core_workspace_tests() {
  local selection arg
  selection="$(CARGO="${CARGO}" "${NODE}" scripts/core-workspace-args.mjs --tests)" || {
    echo "cannot derive Core's package selection (scripts/core-workspace-args.mjs)" >&2
    exit 1
  }
  core_workspace_tests=()
  while IFS= read -r arg; do
    if [[ -n "${arg}" ]]; then
      core_workspace_tests+=("${arg}")
    fi
  done <<<"${selection}"
  if [[ "${#core_workspace_tests[@]}" -eq 0 ]]; then
    echo "scripts/core-workspace-args.mjs --tests printed no package selection" >&2
    exit 1
  fi
}

# The integration test targets that selection builds, as `--test NAME` pairs
# (scripts/core-test-target-args.mjs: every target of kind test whose
# required features the selection enables; `--test '*'` would also name the
# others, and Cargo refuses a named target without its features). Needs
# configure_node and configure_nested_cargo_workspace first: the script asks
# the repository's own cargo wrapper, which asks git for the checkout.
core_test_targets=()
load_core_test_targets() {
  local targets arg
  targets="$("${NODE}" scripts/core-test-target-args.mjs)" || {
    echo "cannot derive Core's integration test targets (scripts/core-test-target-args.mjs)" >&2
    exit 1
  }
  core_test_targets=()
  while IFS= read -r arg; do
    if [[ -n "${arg}" ]]; then
      core_test_targets+=("${arg}")
    fi
  done <<<"${targets}"
  if [[ "${#core_test_targets[@]}" -eq 0 ]]; then
    echo "scripts/core-test-target-args.mjs printed no test target" >&2
    exit 1
  fi
}

# Tests in the unit and integration lanes shell back into the workspace the
# way the pre-push hook's do: xtask's workflow tests run
# `scripts/repo-cargo run -p xtask ...`, which needs `git rev-parse` to work in
# the workspace and a writable Cargo cache root, and every nested repo-root
# lookup prefers Bazel's TEST_SRCDIR/TEST_WORKSPACE runfiles tree when those
# variables are set. The copied workspace is the one those children must see:
# make it a git repository, point the cache root into the test's scratch, and
# drop the Bazel test variables so nested processes resolve
# MEERKAT_WORKSPACE_ROOT like a plain Cargo run (run 35820182455 failed the
# xtask workflow test with "fatal: not a git repository" in the runfiles tree).
# meerkat-mcp's form-elicitation integration tests spawn the exact
# mcp-test-server binary named by MEERKAT_MCP_TEST_SERVER and fail without it
# (the Bazel-native targets set it from runfiles; scripts/run-build-backend-lane
# exports it for the local Cargo lanes). Build it with the lane's cargo and
# target dir and name the artifact explicitly.
export_mcp_test_server_fixture() {
  "${CARGO}" build -p mcp-test-server --bin mcp-test-server --locked
  MEERKAT_MCP_TEST_SERVER="${CARGO_TARGET_DIR}/debug/mcp-test-server"
  if [[ ! -x "${MEERKAT_MCP_TEST_SERVER}" ]]; then
    echo "mcp-test-server fixture was not built at ${MEERKAT_MCP_TEST_SERVER}" >&2
    exit 1
  fi
  export MEERKAT_MCP_TEST_SERVER
}

configure_nested_cargo_workspace() {
  if ! command -v git >/dev/null 2>&1; then
    echo "git is required for the nested repo-cargo children of the unit and integration lanes" >&2
    exit 127
  fi
  if [[ ! -d "${work_root}/.git" ]]; then
    git -C "${work_root}" init -q
  fi
  export XDG_CACHE_HOME="${TEST_TMPDIR}/xdg-cache"
  mkdir -p "${XDG_CACHE_HOME}"
  # The stable toolchain's rustfmt cannot load librustc_driver from the
  # runfiles tree (exit 127); xtask's drift child pipes generated source
  # through RUSTFMT. Hand the children the pinned nightly rustfmt the Bazel
  # xtask targets use, resolved while the runfiles variables still exist.
  local nested_rustfmt
  nested_rustfmt="$(find_runfile "*${nested_rustfmt_toolchain}*/bin/rustfmt")"
  if [[ -z "${nested_rustfmt}" ]]; then
    echo "pinned nightly rustfmt runfile was not found for nested cargo children" >&2
    exit 127
  fi
  if ! "${nested_rustfmt}" --version >/dev/null 2>&1; then
    echo "pinned nightly rustfmt does not run in this sandbox: ${nested_rustfmt}" >&2
    "${nested_rustfmt}" --version >&2 || true
    exit 127
  fi
  export RUSTFMT="${nested_rustfmt}"
  unset TEST_SRCDIR TEST_WORKSPACE RUNFILES_DIR RUNFILES_MANIFEST_FILE
  # repo-cargo consults rustup whenever it is on PATH: it swaps in the
  # rustup toolchain named by rust-toolchain.toml (1.94.1 on the executor
  # image, not the pinned 1.94.0 the lane built with) and exports that
  # toolchain's RUSTFMT. On 2026-09-23 the xtask drift child's rustfmt exited
  # at once and the write failed with a broken pipe. Pin the nested cargo to
  # the sandbox toolchain and hide rustup from the children.
  export CARGO_BIN="${CARGO}"
  local dir kept=()
  local IFS=:
  for dir in ${PATH}; do
    if [[ -n "${dir}" && ! -x "${dir}/rustup" ]]; then
      kept+=("${dir}")
    fi
  done
  unset IFS
  PATH="$(IFS=:; printf '%s' "${kept[*]}")"
  export PATH
  if command -v rustup >/dev/null 2>&1; then
    echo "rustup is still reachable by nested cargo children: ${PATH}" >&2
    exit 1
  fi
}

configure_wasm_pack() {
  local wasm_pack_bin
  wasm_pack_bin="$(find_runfile "*${wasm_pack_repo}/wasm-pack")"
  if [[ -z "${wasm_pack_bin}" ]]; then
    echo "pinned wasm-pack runfile was not found" >&2
    exit 127
  fi
  export WASM_PACK="${wasm_pack_bin}"
}

run_parallel_job() {
  local name="$1"
  shift
  local log_file="${TEST_TMPDIR}/${name}.log"
  (
    set -euo pipefail
    "$@"
  ) >"${log_file}" 2>&1 &
  echo "$! ${name} ${log_file}" >>"${parallel_jobs_file}"
}

wait_parallel_jobs() {
  local failed=0
  local pid name log_file
  while read -r pid name log_file; do
    if wait "${pid}"; then
      echo "PASS ${name}"
      continue
    fi
    failed=1
    echo "FAIL ${name}; log follows:" >&2
    # Keep the head (tool versions, install output) and always the tail: the
    # failing compiler error or test summary of a long build sits at the end,
    # and the 09-16 web-sdk failure was undiagnosable from the head alone.
    local total_lines
    total_lines="$(wc -l <"${log_file}" || echo 0)"
    if ((total_lines <= 340)); then
      cat "${log_file}" >&2 || true
    else
      sed -n '1,220p' "${log_file}" >&2 || true
      echo "... (${total_lines} lines total; last 120 follow)" >&2
      tail -n 120 "${log_file}" >&2 || true
    fi
  done <"${parallel_jobs_file}"
  return "${failed}"
}

copy_workspace
cd "${work_root}"
# Parity with scripts/repo-cargo: source-level tests resolve the workspace
# from this variable instead of the crate directory Cargo runs them from.
export MEERKAT_WORKSPACE_ROOT="${work_root}"

# The browser contract links the 8 MiB wasm stack sdks/web/scripts/build-wasm.mjs
# asks for. At the 1 MiB default the unoptimized test build overflows the
# stack in its first turn ("RuntimeError: memory access out of bounds").
# No published @rkat/web has ever shipped this stack. Releases before 0.7.0
# never asked for it, and every release since the flag was introduced (0.7.0)
# through 0.8.44 lost it to an ambient RUSTFLAGS and shipped 1 MiB (#1211
# fixes the release build).
WASM_STACK_LINK_ARG="link-arg=-zstack-size=8388608"

append_wasm_stack_size() {
  if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    local unit_separator
    unit_separator=$'\x1f'
    case "${CARGO_ENCODED_RUSTFLAGS}" in
      *"${WASM_STACK_LINK_ARG}"*) ;;
      *)
        export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS}${unit_separator}-C${unit_separator}${WASM_STACK_LINK_ARG}"
        ;;
    esac
  else
    case " ${RUSTFLAGS:-} " in
      *" -C ${WASM_STACK_LINK_ARG} "*) ;;
      *) export RUSTFLAGS="${RUSTFLAGS:-} -C ${WASM_STACK_LINK_ARG}" ;;
    esac
  fi
}

run_wasm_contract_test() {
  local test_name="$1"
  local runner="$2"
  append_wasm_stack_size
  "${CARGO}" test -p meerkat-web-runtime --target wasm32-unknown-unknown --test "${test_name}" --no-run
  case "${runner}" in
    chrome)
      "${WASM_PACK}" test --headless --chrome crates/meerkat-web-runtime --test "${test_name}"
      ;;
    node)
      "${WASM_PACK}" test --node crates/meerkat-web-runtime --test "${test_name}"
      ;;
    *)
      echo "unknown wasm contract runner: ${runner}" >&2
      exit 2
      ;;
  esac
}

case "${lane}" in
  security-audit)
    configure_rust "${host_rust_toolchain}"
    configure_cargo_deny
    # `make audit`'s three graphs: the workspace's default features, Meta's
    # (meta/deny.toml, every Meta feature) and Connect's shipped features.
    "${CARGO_DENY}" check
    "${CARGO_DENY}" --manifest-path meta/crates/meerkat-meta/Cargo.toml check
    "${CARGO_DENY}" --manifest-path connect/crates/meerkat-connect/Cargo.toml \
      --features console,toolkit-mobkit/native-host check
    ;;
  # The Native unit and integration-fast lanes: the same nextest invocations
  # scripts/pre-push-unit.sh runs (Core's members with their test features,
  # kind(lib) for units, profile fast + kind(test) for integration), one
  # process per test, with the hook's RUST_MIN_STACK. The workspace root and
  # the `fast` profile in .config/nextest.toml come with the copied workspace.
  # The hook builds every lib and test binary once and runs both lanes on
  # that build. Each lane here is an action of its own with its own target
  # directory, so it names the targets it runs (`--lib`; every integration
  # test target by name, core-test-target-args.mjs): without that each lane
  # built all 633 test binaries of the selection (over 52 minutes of its
  # 3600 s on 2026-12-07) to run its own part, 49 of them in the unit lane.
  test-unit)
    configure_rust "${host_rust_toolchain}"
    configure_cargo_nextest
    configure_node
    configure_nested_cargo_workspace
    export RUST_MIN_STACK="${RUST_MIN_STACK:-8388608}"
    load_core_workspace_tests
    export_mcp_test_server_fixture
    # Profile ci-unit, not default: the default profile has no slow-timeout,
    # so a lib test that hung in the remote sandbox ran until the 3000 s GCP
    # SLO watchdog killed the whole batch and named nothing (v0.8.50 run
    # 36941270028: still running after 2680 s remote, while the same command
    # takes 356 s of tests locally and the lane took about 1200 s through
    # v0.8.47). ci-unit inherits default (overrides included) and kills a test
    # after four slow periods (the xtask workflow test has eight), so a hang
    # fails as a named TIMEOUT that the submitter log prints; status level
    # slow keeps the slow tests visible in that output.
    "${CARGO_NEXTEST}" nextest run "${core_workspace_tests[@]}" --lib \
      --profile ci-unit -E 'kind(lib)' --no-tests=fail --no-fail-fast \
      --show-progress none --status-level slow --final-status-level slow
    ;;
  integration-fast)
    configure_rust "${host_rust_toolchain}"
    configure_cargo_nextest
    configure_node
    configure_nested_cargo_workspace
    export RUST_MIN_STACK="${RUST_MIN_STACK:-8388608}"
    load_core_workspace_tests
    load_core_test_targets
    export_mcp_test_server_fixture
    # Profile ci-integration: `fast` plus a kill bound (see .config/nextest.toml),
    # so a hang fails as a named TIMEOUT instead of eating the SLO; status level
    # slow keeps the slow tests visible in the submitter log.
    "${CARGO_NEXTEST}" nextest run "${core_workspace_tests[@]}" "${core_test_targets[@]}" \
      --profile ci-integration -E 'kind(test)' --no-tests=fail --no-fail-fast \
      --show-progress none --status-level slow --final-status-level slow
    ;;
  release-validate)
    configure_rust "${host_rust_toolchain}"
    configure_node
    configure_python
    "${CARGO}" build -p meerkat-rpc
    # The release workflow runs packaged-crate validation after this BB lane so
    # the registry-layout smoke stays outside the remote Bazel test sandbox.
    parallel_jobs_file="${TEST_TMPDIR}/release-validate-jobs.tsv"
    : >"${parallel_jobs_file}"
    run_parallel_job release-contracts bash -lc '
      export CARGO_TARGET_DIR="${TEST_TMPDIR}/cargo-target-release-contracts"
      make verify-version-parity CARGO="${CARGO}"
      make verify-rpc-surface-alignment CARGO="${CARGO}"
      make verify-sdk-wrapper-freshness CARGO="${CARGO}" PYTHON="${PYTHON}"
      make verify-schema-freshness CARGO="${CARGO}"
    '
    run_parallel_job python-sdk bash -lc '
      cd sdks/python
      "${PYTHON}" -m pip install --upgrade pip
      "${PYTHON}" -m pip install -e ".[dev]"
      "${PYTHON}" -m pytest -q tests
    '
    run_parallel_job typescript-sdk bash -lc '
      cd sdks/typescript
      npm install --ignore-scripts
      npm run build
      npm test
    '
    wait_parallel_jobs
    ;;
  sdk-suites)
    configure_rust_with_wasm_target
    configure_node
    configure_python
    configure_wasm_pack
    "${CARGO}" build -p meerkat-rpc
    parallel_jobs_file="${TEST_TMPDIR}/sdk-suites-jobs.tsv"
    : >"${parallel_jobs_file}"
    run_parallel_job python-sdk bash -lc '
      export PIP_CACHE_DIR="${TEST_TMPDIR}/pip-cache-python-sdk"
      cd sdks/python &&
      "${PYTHON}" -m pip install --upgrade pip &&
      "${PYTHON}" -m pip install -e ".[dev]" &&
      "${PYTHON}" -m pytest -q tests
    '
    run_parallel_job typescript-sdk bash -lc '
      export NPM_CONFIG_CACHE="${TEST_TMPDIR}/npm-cache-typescript-sdk"
      cd sdks/typescript &&
      npm install --ignore-scripts &&
      npm run build &&
      npm test
    '
    run_parallel_job web-sdk bash -lc '
      export NPM_CONFIG_CACHE="${TEST_TMPDIR}/npm-cache-web-sdk"
      cd sdks/web &&
      npm install --ignore-scripts &&
      npm run build &&
      npm test &&
      npm run test:packed
    '
    wait_parallel_jobs
    make verify-sdk-wrapper-freshness CARGO="${CARGO}" PYTHON="${PYTHON}"
    ;;
  # The three suites below are the `sdk-suites` lane split one suite per
  # remote action (see SDK_SUITE_CARGO_EQUIVALENT_TESTS in BUILD.bazel). Each
  # keeps exactly the steps the combined lane ran for that suite: the Python
  # and TypeScript suites resolve the rkat-rpc binary, so they build it; the
  # Web suite builds the wasm bundle and never spawns rkat-rpc; the wrapper
  # freshness check needs cargo and python and rides with the Python suite.
  sdk-python)
    configure_rust "${host_rust_toolchain}"
    configure_python
    "${CARGO}" build -p meerkat-rpc
    (
      cd sdks/python &&
      "${PYTHON}" -m pip install --upgrade pip &&
      "${PYTHON}" -m pip install -e ".[dev]" &&
      "${PYTHON}" -m pytest -q tests
    )
    make verify-sdk-wrapper-freshness CARGO="${CARGO}" PYTHON="${PYTHON}"
    ;;
  sdk-typescript)
    configure_rust "${host_rust_toolchain}"
    configure_node
    "${CARGO}" build -p meerkat-rpc
    (
      cd sdks/typescript &&
      npm install --ignore-scripts &&
      npm run build &&
      npm test
    )
    ;;
  sdk-web)
    configure_rust_with_wasm_target
    configure_node
    configure_wasm_pack
    (
      cd sdks/web &&
      npm install --ignore-scripts &&
      npm run build &&
      npm test &&
      npm run test:packed
    )
    ;;
  # As `make wasm-check` runs it: clippy alone. clippy-driver runs the
  # compiler's checks before its lints, so a separate `cargo check` of the
  # same targets compiled the web runtime's closure twice.
  wasm-check)
    configure_rust_with_wasm_target
    append_rust_cfg 'getrandom_backend="wasm_js"'
    "${CARGO_CLIPPY}" clippy -p meerkat-web-runtime --target wasm32-unknown-unknown --all-targets -- -D warnings
    ;;
  wasm-contract-tests)
    configure_rust_with_wasm_target
    configure_node
    configure_wasm_pack
    append_rust_cfg 'getrandom_backend="wasm_js"'
    run_wasm_contract_test browser_contract chrome
    run_wasm_contract_test release_targets chrome
    run_wasm_contract_test wasm_external_resolver node
    ;;
  wasm-contract-browser-contract)
    configure_rust_with_wasm_target
    configure_node
    configure_wasm_pack
    append_rust_cfg 'getrandom_backend="wasm_js"'
    run_wasm_contract_test browser_contract chrome
    ;;
  wasm-contract-release-targets)
    configure_rust_with_wasm_target
    configure_node
    configure_wasm_pack
    append_rust_cfg 'getrandom_backend="wasm_js"'
    run_wasm_contract_test release_targets chrome
    ;;
  wasm-contract-external-resolver)
    configure_rust_with_wasm_target
    configure_node
    configure_wasm_pack
    append_rust_cfg 'getrandom_backend="wasm_js"'
    run_wasm_contract_test wasm_external_resolver node
    ;;
  *)
    echo "unknown full BuildBuddy lane: ${lane}" >&2
    exit 2
    ;;
esac
