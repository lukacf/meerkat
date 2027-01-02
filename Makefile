# Meerkat CI/CD Makefile
# Single source of truth for all build, test, and lint commands

CRATE_NAME := meerkat
# Per-tree xtask build cache: a path-keyed suffix prevents sibling
# worktrees from serving each other stale codegen binaries (a shared
# /tmp cache once emitted another branch's DSL into clean main).
XTASK_TREE_KEY := $(shell printf '%s' "$(CURDIR)" | shasum | cut -c1-12)
XTASK_TARGET_DIR ?= /tmp/meerkat-xtask-target-$(XTASK_TREE_KEY)
XTASK_BIN := $(XTASK_TARGET_DIR)/debug/xtask
CARGO ?= ./scripts/repo-cargo
# Core's whole-workspace lanes select Core's members only: `--workspace` and an
# `--exclude` for every package of the other products (Meta, Connect), derived
# on each use by scripts/core-workspace-args.mjs from ci/products.json and cargo
# metadata. Cargo unifies features across the packages of one invocation, so a
# bare `--workspace` would compile Core's crates with the products' features.
# Each product's own lanes select its packages (`--product NAME`).
CORE_WORKSPACE = $(shell node scripts/core-workspace-args.mjs)
# A lane that builds test targets without --all-features also passes the
# selected members' test features (their [package.metadata.meerkat.standalone-tests]
# features and `workspace-tests`): no dev-dependency turns them on, and a test
# build without them fails to compile here. CORE_WORKSPACE_TESTS is Core's
# whole workspace, $(call TEST_PACKAGES,-p NAME ...) the named packages.
CORE_WORKSPACE_TESTS = $(shell node scripts/core-workspace-args.mjs --tests)
TEST_PACKAGES = $(shell node scripts/core-workspace-args.mjs --tests $(1))
# Python >= 3.11 for the repo's scripts and SDK tooling (tomllib,
# hashlib.file_digest). scripts/require-python prefers python3.13..3.11 over a
# PATH python3 (macOS can put Apple's 3.9 first). If none qualifies, any target
# that expands $(PYTHON) stops with that reason instead of failing mid-recipe.
PYTHON ?= $(shell scripts/require-python 3.11 make 2>/dev/null)
ifeq ($(strip $(PYTHON)),)
PYTHON = $(error $(shell scripts/require-python 3.11 make 2>&1 >/dev/null))
endif
# Package installs go into a venv: uv-, Homebrew- and distro-managed
# interpreters refuse pip installs (PEP 668).
SDK_PYTHON_VENV ?= $(CURDIR)/sdks/python/.venv

# Colors for terminal output
GREEN := \033[0;32m
YELLOW := \033[0;33m
RED := \033[0;31m
NC := \033[0m

.PHONY: all install-build-deps build test test-unit test-mob-dense-topology test-mcp-confinement-positive test-int e2e-fast e2e-build e2e-system e2e-live e2e-copilot-live e2e-smoke e2e-auth test-int-real test-e2e test-all test-doc test-minimal test-feature-matrix-lib test-feature-matrix-surface test-feature-matrix test-surface-modularity test-sdk-python test-sdk-typescript test-sdk-web test-sdk-suites wasm-check lint lint-feature-matrix fmt fmt-check audit rust-lane-doctor buildbuddy-install buildbuddy-generate buildbuddy-lock-update buildbuddy-generate-check buildbuddy-doctor buildbuddy-build buildbuddy-check buildbuddy-clippy buildbuddy-lint buildbuddy-test buildbuddy-test-all buildbuddy-test-unit buildbuddy-test-int buildbuddy-e2e-fast buildbuddy-e2e-system buildbuddy-e2e-live buildbuddy-e2e-smoke buildbuddy-e2e-smoke-turbo-s buildbuddy-e2e-auth buildbuddy-agent-gate buildbuddy-ci-dispatch buildbuddy-fast buildbuddy-benchmark buildbuddy-ci buildbuddy-ci-warm buildbuddy-ci-full buildbuddy-ci-full-warm ci ci-smoke release-doctor release-preflight release-preflight-smoke release-workflow release-assets release-packages release-web-sdk release-prebuild publish-dry-run publish-dry-run-python publish-dry-run-typescript publish-dry-run-web release-dry-run release-dry-run-smoke clean doc docs-check docs-only-contract-gate docs-sync-meta release install-hooks coverage check help legacy-surface-gate legacy-surface-inventory session-control-gate deprecated-backend-gate deprecated-backend-inventory sync-meerkat-dogma-skill-docs verify-version-parity verify-schema-freshness verify-sdk-codegen-freshness verify-sdk-event-inventory verify-rpc-surface-alignment verify-rest-surface-alignment verify-sdk-wrapper-freshness verify-machine-poster-coverage verify-fixture-mint-generator check-rust-release-config check-crate-license-files check-published-crates-standalone-guard published-crates-standalone-selftest test-feature-canary-selftest published-crates-standalone-census check-rust-release-packaging check-rust-release-packaging-contract verify-lock-consistency verify-bazel-locks verify-bazel-locks-strict verify-bazel-module-lock-inputs verify-bazel-release-features release-test-code-guards-selftest check-published-facade-link bump-sdk-versions smoke-sdk-python-artifact smoke-sdk-typescript-artifact xtask-build machine-codegen machine-verify machine-verify-exclusivity machine-verify-deep-compositions machine-verify-full machine-check-drift machine-authority-docs-gate mobpack-docs-contract-gate runtime-authority-bypass storage-ambient-gate wrapper-forwarding-gate seam-inventory rmat-audit rmat-audit-effect-authority rmat-audit-ownership-ledger rmat-audit-strict audit-generated-headers semver-breaks semver-breaks-meta protocol-codegen protocol-check-drift semver-breaks-selftest path-classifier-selftest stack-budget-release turbo-s-oracle-gate

# Default target
all: ci

install-build-deps:
	@echo "$(GREEN)Installing local Rust build dependencies...$(NC)"
	@scripts/install-build-deps

# Build the project
build:
	@echo "$(GREEN)Building $(CRATE_NAME)...$(NC)"
	@scripts/run-build-backend-lane build

# Build release version
release:
	@echo "$(GREEN)Building release version...$(NC)"
	$(CARGO) build $(CORE_WORKSPACE) --release

# Fast test suite (unit + integration-fast, skips doctests and ignored)
test:
	@echo "$(GREEN)Running fast tests (unit + integration-fast)...$(NC)"
	@scripts/run-build-backend-lane test

# Unit tests only
test-unit:
	@echo "$(GREEN)Running unit tests...$(NC)"
	@scripts/run-build-backend-lane test-unit

# Exact high-blast Mob scalability case. The dedicated profile selects no
# neighboring tests and opts the Linux-hosted case back in explicitly.
test-mob-dense-topology:
	@echo "$(GREEN)Running dense Mob topology stress lane...$(NC)"
	$(CARGO) nextest run --profile mob-dense-topology $(call TEST_PACKAGES,-p meerkat-mob) --lib --run-ignored all --no-tests=fail

# Linux positive confinement acceptance. These cases need a host whose kernel
# policy allows the native backend, so on Linux they are ignored in ordinary
# test runs and selected here explicitly; a backend refusal (BackendUnavailable)
# fails. Each suite runs even when another fails, and each must select exactly
# its expected number of tests, so a zero, partial or missing selection fails
# the lane and a renamed or removed case cannot silently drop out. A fixture
# setup failure also fails the lane, and every suite is still attempted.
# Refusal controls and the subprocess probe entrypoints stay in the ordinary
# runs and are not selected here.
CONFINEMENT_MCP_POSITIVE := test(/^connection::process_confinement_tests::supported_native::/)
CONFINEMENT_MCP_POSITIVE_COUNT := 9
CONFINEMENT_HOOK_POSITIVE := test(=process_custody::tests::required_command_hook_enters_only_with_its_durable_custody_record) | test(=required_command_hook_enters_with_exact_argv_cwd_environment_and_custody)
CONFINEMENT_HOOK_POSITIVE_COUNT := 2
CONFINEMENT_SANDBOX_POSITIVE := test(=allowed_command_runs_but_outside_read_write_and_symlink_escape_fail) | test(=baseline_supports_declared_shell_commands_and_spawn_preserves_pid) | test(=child_has_only_explicit_environment) | test(=denial_does_not_prevent_a_later_permitted_launch) | test(=deny_ip_blocks_tcp_udp_and_proxy_environment_cannot_bypass_it) | test(=independent_agent_roots_remain_separate_in_simultaneous_launches) | test(=inherited_connected_socket_cannot_bypass_network_denial) | test(=inherited_descriptor_cannot_bypass_filesystem_denial) | test(=linux_a_reaping_host_is_left_nothing_of_an_ended_launch) | test(=linux_command_starts_with_sigpipe_at_its_default_action) | test(=linux_denies_host_signal_and_resource_mutation_equivalents) | test(=linux_denies_unix_connect_independently_of_ip_permission) | test(=linux_host_that_refuses_the_procfs_still_launches_without_proc) | test(=linux_init_reaps_orphans_while_the_command_runs) | test(=linux_initial_backend_compiles_a_supported_profile) | test(=linux_killing_the_custody_pid_ends_every_process_of_the_launch) | test(=linux_late_setup_failure_never_executes_and_reaps_the_failed_child) | test(=linux_launch_network_namespace_follows_its_ip_access) | test(=linux_launch_procfs_is_read_only_and_shows_no_host_state) | test(=linux_launch_reports_the_commands_own_exit_status) | test(=linux_launch_resolves_its_own_executable_through_its_procfs) | test(=linux_launch_runs_under_a_minimal_init_of_its_own_pid_namespace) | test(=linux_missing_confined_program_is_a_typed_spawn_error) | test(=linux_processes_the_command_leaves_running_end_with_it) | test(=linux_refuses_directory_and_non_stream_stdio_before_target_entry) | test(=linux_resolves_a_host_name_through_a_symlinked_resolv_conf) | test(=linux_rust_program_spawns_through_std_with_and_without_ip) | test(=linux_strict_paths_cover_metadata_and_namespace_escape) | test(=linux_unix_pair_cannot_bypass_unix_denial_when_ip_is_permitted) | test(=sparse_high_descriptor_is_closed_without_changing_parent_limits) | test(=cancelled_native_wait_retains_child_for_kill_and_cached_reaping) | test(=confined_custody_gate_eof_or_wrong_release_never_runs_target) | test(=confined_custody_gate_waits_for_release_and_preserves_pid) | test(=dropping_live_native_child_kills_and_reaps_the_exact_pid) | test(=one_compiled_profile_binds_distinct_launches_with_exact_capability_report)
CONFINEMENT_SANDBOX_POSITIVE_COUNT := 35
CONFINEMENT_SHELL_POSITIVE := test(/^builtin::shell::confinement_tests::platform::/)
CONFINEMENT_SHELL_POSITIVE_COUNT := 6

test-mcp-confinement-positive:
	@echo "$(GREEN)Running confinement positive acceptance lane...$(NC)"
	@group="$${CONFINEMENT_GROUP-all}"; \
	case "$$group" in all|native|hooks) ;; *) echo "Invalid confinement group: $$group" >&2; exit 2 ;; esac; \
	status=0; \
	MEERKAT_MCP_TEST_SERVER="$$(scripts/mcp-test-server-fixture)" || { \
		echo "confinement lane: mcp-test-server fixture setup failed" >&2; \
		status=1; \
	}; \
	export MEERKAT_MCP_TEST_SERVER; \
	exact_count() { \
		listed=$$($(CARGO) nextest list --locked --all-features $$1 --run-ignored all -E "$$2" --message-format oneline | grep -c .); \
		if [ "$$listed" -ne "$$3" ]; then \
			echo "confinement lane: $$1 selected $$listed test(s), expected $$3" >&2; \
			return 1; \
		fi; \
	}; \
	suite() { \
		[ "$$group" = all ] || [ "$$group" = "$$4" ] || return 0; \
		exact_count "$$1" "$$2" "$$3" || status=1; \
		$(CARGO) nextest run --locked --all-features $$1 --run-ignored all --no-tests=fail --no-fail-fast -E "$$2" || status=1; \
	}; \
	suite "-p meerkat-mcp --lib" '$(CONFINEMENT_MCP_POSITIVE)' $(CONFINEMENT_MCP_POSITIVE_COUNT) native; \
	suite "-p meerkat --lib --test command_hook_confinement" '$(CONFINEMENT_HOOK_POSITIVE)' $(CONFINEMENT_HOOK_POSITIVE_COUNT) hooks; \
	suite "-p meerkat-sandbox --test process_confinement --test compiled_confinement" '$(CONFINEMENT_SANDBOX_POSITIVE)' $(CONFINEMENT_SANDBOX_POSITIVE_COUNT) native; \
	suite "-p meerkat-tools --lib" '$(CONFINEMENT_SHELL_POSITIVE)' $(CONFINEMENT_SHELL_POSITIVE_COUNT) native; \
	exit $$status

.PHONY: test-macos-confinement
test-macos-confinement:
	@scripts/test-macos-confinement

# Integration-fast tests only (no unit tests). The `int` cargo alias excludes
# the dedicated e2e lane binaries since those have their own Makefile targets
# and scenario-test timeouts incompatible with the integration-fast lane's
# default nextest deadline.
test-int:
	@echo "$(GREEN)Running integration-fast tests...$(NC)"
	@scripts/run-build-backend-lane test-int

# Deterministic end-to-end lane (canonical integration harness)
e2e-fast:
	@echo "$(GREEN)Running e2e-fast lane...$(NC)"
	@scripts/run-build-backend-lane e2e-fast

e2e-build:
	@echo "$(YELLOW)Running e2e-build lane (ignored by default)...$(NC)"
	$(CARGO) e2e-build

# Real local resources only (binaries, sockets, filesystems; no live providers)
e2e-system:
	@echo "$(GREEN)Running e2e-system lane...$(NC)"
	@scripts/run-build-backend-lane e2e-system

# Targeted live-provider boundary checks
e2e-live:
	@echo "$(YELLOW)Running e2e-live lane (ignored by default)...$(NC)"
	@scripts/run-build-backend-lane e2e-live

# Local-only GitHub device-credential checks. Deliberately excluded from RBE.
e2e-copilot-live:
	@echo "$(YELLOW)Running local Copilot account live suite...$(NC)"
	@MEERKAT_STRICT_E2E_PREREQS=1 ./scripts/repo-cargo test -p meerkat-integration-tests --features integration-real-tests --test copilot_live_e2e -- --ignored --nocapture

# Compound live-provider smoke scenarios
e2e-smoke:
	@echo "$(YELLOW)Running e2e-smoke lane (ignored by default)...$(NC)"
	@TEST="$(TEST)" SCENARIO="$(SCENARIO)" SUITE="$(SUITE)" scripts/run-build-backend-lane e2e-smoke

# Release-grade auth smoke lane
e2e-auth:
	@echo "$(YELLOW)Running e2e-auth lane (ignored by default)...$(NC)"
	@scripts/run-build-backend-lane e2e-auth

# Live per-model catalog validation (ignored by default; on-demand / pre-release)
e2e-models:
	@echo "$(YELLOW)Running e2e-models lane (ignored by default)...$(NC)"
	$(CARGO) e2e-models

# Temporary compatibility shims during lane migration.
test-int-real: e2e-system

test-e2e:
	@echo "$(YELLOW)Running legacy e2e shim (e2e-live + e2e-smoke)...$(NC)"
	@$(MAKE) e2e-live
	@$(MAKE) e2e-smoke

# Full deterministic fast suite with all features. Dedicated e2e lanes remain
# explicit so broad workspace commands do not accidentally run local-resource or
# live-provider wrappers.
test-all:
	@echo "$(GREEN)Running all-feature fast suite...$(NC)"
	@scripts/run-build-backend-lane test-all

# Doctests of Core's library crates, in the workspace: the examples in doc
# comments and the `compile_fail` blocks that say what must not compile. The
# nextest targets here run no doctest. One invocation over Core's members with
# their default features; Cargo unifies features across the members of one
# invocation, so this is not a per-crate isolated build. The other place that
# runs doctests is `make published-crates-standalone-census` (daily and on
# dispatch): each release crate packaged, alone, with its own test features.
# Eight provider key names are unset for the run, so no doctest finds one of
# them in the environment.
test-doc:
	@echo "$(GREEN)Running doctests (Core's library crates, default features)...$(NC)"
	env -u ANTHROPIC_API_KEY -u RKAT_ANTHROPIC_API_KEY \
	    -u OPENAI_API_KEY -u RKAT_OPENAI_API_KEY \
	    -u GEMINI_API_KEY -u RKAT_GEMINI_API_KEY \
	    -u GOOGLE_API_KEY -u RKAT_GOOGLE_API_KEY \
	    $(CARGO) test --doc $(CORE_WORKSPACE) --locked

# Python SDK test suite
test-sdk-python:
	@echo "$(GREEN)Running Python SDK tests...$(NC)"
	@py="$$(PYTHON='$(PYTHON)' scripts/python-venv '$(SDK_PYTHON_VENV)' 3.11 test-sdk-python)" && \
		cd sdks/python && \
		"$$py" -m pip install -e ".[dev]" && \
		"$$py" -m pytest -q tests

# TypeScript SDK test suite
test-sdk-typescript:
	@echo "$(GREEN)Running TypeScript SDK tests...$(NC)"
	@(cd sdks/typescript && \
		npm install --ignore-scripts && \
		npm run build && \
		npm test)

# Web SDK test suite. test:packed smokes the package as npm ships it: the
# packed wasm's stack and one turn through the packed JS and wasm.
# wasm-pack runs plain `cargo`, so without CARGO_TARGET_DIR the release wasm
# build lands in the checkout's own target/, which the pre-push dispatcher's
# `git clean -ffdqx` deletes before every hook run: each push rebuilt it cold.
# Hand the build the repo-cargo lane target (an explicit CARGO_TARGET_DIR, as
# CI sets, wins) so its Rust artifacts survive between runs.
test-sdk-web:
	@echo "$(GREEN)Running Web SDK tests...$(NC)"
	@target_dir="$${CARGO_TARGET_DIR:-$$(./scripts/repo-cargo --print-env | sed -n 's/^CARGO_TARGET_DIR=//p')}"; \
	if [ -z "$$target_dir" ]; then echo "error: could not resolve the repo-cargo lane CARGO_TARGET_DIR" >&2; exit 1; fi; \
	echo "Web SDK wasm build target: $$target_dir"; \
	(cd sdks/web && \
		export CARGO_TARGET_DIR="$$target_dir" && \
		npm install --ignore-scripts && \
		npm run build && \
		npm test && \
		npm run test:packed)

# WASM runtime compile and lint gate. `cargo clippy` checks every crate
# `cargo check` does (clippy-driver runs the compiler's checks before its
# lints), so a separate `cargo check` of the same targets compiled the web
# runtime's closure twice: 5m20s-7m18s of the CI lane on pull request runs
# 40399556131, 40402047748 and 40411814108, whose changes missed the cache.
wasm-check:
	@echo "$(GREEN)Running WASM runtime check...$(NC)"
	@rustup target add wasm32-unknown-unknown
	RUSTFLAGS='--cfg getrandom_backend="wasm_js"' $(CARGO) clippy -p meerkat-web-runtime --target wasm32-unknown-unknown --all-targets -- -D warnings

# Combined SDK test suites
test-sdk-suites: test-sdk-python test-sdk-typescript test-sdk-web

# Minimal builds without optional features
test-minimal:
	@echo "$(GREEN)Running minimal build checks...$(NC)"
	$(CARGO) check -p meerkat-core
	$(CARGO) check -p meerkat-client --no-default-features
	$(CARGO) check -p meerkat-store --no-default-features
	$(CARGO) check -p meerkat-tools --no-default-features
	$(CARGO) check -p meerkat --no-default-features
	$(CARGO) check -p rkat --no-default-features
	$(CARGO) nextest run $(call TEST_PACKAGES,-p meerkat-core)

# Library crate feature combinations
test-feature-matrix-lib:
	@echo "$(GREEN)Running library feature matrix checks...$(NC)"
	$(CARGO) check -p meerkat-tools --no-default-features --features comms
	$(CARGO) check -p meerkat-tools --no-default-features --features mcp
	$(CARGO) check -p meerkat-tools --no-default-features --features comms,mcp
	$(CARGO) check -p meerkat --no-default-features --features openai,memory-store
	$(CARGO) check -p meerkat --no-default-features --features gemini,jsonl-store
	$(CARGO) check -p meerkat --no-default-features --features skills
	$(CARGO) check -p meerkat --no-default-features --features skills,comms
	$(CARGO) check -p meerkat --features all-providers,comms,mcp
	# Facade persistence without jsonl-store while meerkat-store/jsonl is on,
	# as feature unification from any sibling crate does: the backend match
	# must stay exhaustive with its typed refusal arm (E0004 otherwise).
	$(CARGO) check -p meerkat --no-default-features --features session-store,meerkat-store/jsonl
	$(CARGO) check -p meerkat-mob --no-default-features
	$(CARGO) check -p meerkat-mob --no-default-features --features runtime-adapter
	MEERKAT_MCP_TEST_SERVER="$$(scripts/mcp-test-server-fixture)" && \
		export MEERKAT_MCP_TEST_SERVER && \
		$(CARGO) nextest run $(call TEST_PACKAGES,-p meerkat) --features all-providers,comms,mcp

# Surface crate feature combinations
test-feature-matrix-surface:
	@echo "$(GREEN)Running surface feature matrix checks...$(NC)"
	CARGO="$(CARGO)" ./scripts/run-surface-feature-matrix
	$(CARGO) test -p rkat --no-default-features --features session-store,mcp tests::test_resolve_keep_alive_roundtrip -- --exact
	$(CARGO) test -p rkat --no-default-features --features session-store,comms,mcp tests::test_resolve_keep_alive_roundtrip -- --exact
	$(CARGO) test -p meerkat-rest --no-default-features tests::test_continue_session_rejects_inherited_persisted_keep_alive_without_comms -- --exact
	$(CARGO) test -p meerkat-mcp-server --no-default-features tests::test_meerkat_resume_rejects_inherited_persisted_keep_alive_without_comms -- --exact
	$(CARGO) nextest run -p rkat --no-default-features --features session-store,mcp --no-capture

# Session capability matrix (A-F builds from spec)
test-session-matrix:
	@echo "$(GREEN)Running session capability matrix...$(NC)"
	@echo "  Build A: no-default-features (ephemeral only)"
	$(CARGO) check -p meerkat-session --no-default-features
	$(CARGO) nextest run -p meerkat-session --no-default-features
	@echo "  Build B: session-store"
	$(CARGO) check -p meerkat-session --no-default-features --features session-store
	@echo "  Build C: (memory-store — Phase 6)"
	@echo "  Build D: session-compaction"
	$(CARGO) check -p meerkat-session --no-default-features --features session-compaction
	@echo "  Build E: session-store (Phase 6 combo)"
	@echo "  Build F: all session features"
	$(CARGO) check -p meerkat-session --no-default-features --features session-store,session-compaction

# Full feature matrix
test-feature-matrix: test-feature-matrix-lib test-feature-matrix-surface

# Surface modularity guardrail: minimal feature builds + binary smoke checks.
test-surface-modularity:
	@echo "$(GREEN)Running surface modularity checks...$(NC)"
	@scripts/check_surface_modularity.sh

# Run clippy linter
lint:
	@echo "$(GREEN)Running clippy...$(NC)"
	@scripts/run-build-backend-lane lint

# Run clippy across key feature combinations (not just --all-features)
lint-feature-matrix:
	@echo "$(GREEN)Running clippy feature matrix...$(NC)"
	$(CARGO) clippy -p meerkat-tools --no-default-features --features comms,mcp
	$(CARGO) clippy -p meerkat --no-default-features --features openai,memory-store
	$(CARGO) clippy -p meerkat --features all-providers,comms,mcp
	$(CARGO) clippy -p rkat --no-default-features --features session-store,mcp
	$(CARGO) clippy -p meerkat-rpc --no-default-features

# Check formatting. `cargo fmt` goes from each crate's root through `mod`
# declarations only: a Rust source that a crate mounts with `include!` is
# checked by scripts/fmt-included-sources.mjs, which names those sources and
# refuses to run when one is missing from its list.
fmt-check:
	@echo "$(GREEN)Checking formatting...$(NC)"
	$(CARGO) fmt --all -- --check
	node scripts/fmt-included-sources.mjs --check

# Fix formatting (the sources mounted with `include!` too, see fmt-check)
fmt:
	@echo "$(GREEN)Fixing formatting...$(NC)"
	$(CARGO) fmt --all
	node scripts/fmt-included-sources.mjs

# Security audit using cargo-deny, over every feature set the releases ship:
# the whole workspace with default features (each of Core's four binaries
# builds its own package with its defaults), Meta's gateways (meta-release.yml
# builds them with `--features openai-live`; meta/deny.toml, which cargo-deny
# reads beside meerkat-meta's manifest, audits every Meta feature) and
# Connect's binaries (connect/scripts/connect-candidate.py builds them with
# `--features console,toolkit-mobkit/native-host`; the root deny.toml). A
# default-feature audit alone never sees the crates those features bring in.
# All three commands run even when an earlier one fails. After each one the
# recipe prints `audit verdict: <name>: passed|failed|not run (exit N)` under
# the tool's own summary line ("not run" is exit 126 or 127: the command could
# not start), and it ends with one `audit aggregate:` line that counts the
# verdicts recorded and names the commands that failed or did not run; the
# target fails unless three verdicts were recorded and all three are passed.
# With GITHUB_STEP_SUMMARY set the same lines are also appended to that file;
# a failed append changes nothing.
audit:
	@echo "$(GREEN)Running security audit...$(NC)"
	@verdicts=0; bad=0; names=""; \
	say() { \
		echo "$$1"; \
		if [ -n "$${GITHUB_STEP_SUMMARY:-}" ]; then { echo "- $$1" >> "$$GITHUB_STEP_SUMMARY"; } 2>/dev/null || true; fi; \
	}; \
	verdict() { \
		verdicts=$$((verdicts + 1)); \
		case "$$2" in \
			0) state="passed" ;; \
			126|127) state="not run" ;; \
			*) state="failed" ;; \
		esac; \
		if [ "$$state" != "passed" ]; then bad=$$((bad + 1)); names="$$names$${names:+, }$$1"; fi; \
		say "audit verdict: $$1: $$state (exit $$2)"; \
	}; \
	( set -x; $(CARGO) deny check ); verdict "root" $$?; \
	( set -x; $(CARGO) deny --manifest-path meta/crates/meerkat-meta/Cargo.toml check ); verdict "Meta manifest" $$?; \
	( set -x; $(CARGO) deny --manifest-path connect/crates/meerkat-connect/Cargo.toml --features console,toolkit-mobkit/native-host check ); verdict "Connect manifest" $$?; \
	if [ "$$verdicts" -eq 3 ] && [ "$$bad" -eq 0 ]; then \
		say "audit aggregate: passed (3 of 3 verdicts, 0 failed or not run)"; \
	else \
		say "audit aggregate: FAILED ($$verdicts of 3 verdicts, $$bad failed or not run$${names:+: $$names})"; \
		exit 1; \
	fi

# Alternative audit using cargo-audit (if cargo-deny not available)
audit-alt:
	@echo "$(GREEN)Running cargo-audit...$(NC)"
	$(CARGO) audit

rust-lane-doctor:
	@echo "$(GREEN)Checking Rust lane isolation and test-lane shape...$(NC)"
	@scripts/rust-lane-doctor

# A self-test target whose scripts are independent runs them as groups, at
# once: one sub-make with a job per group. Each group is a target of its own
# below and runs its scripts in order; the target fails when a group does.
# Where this make can keep each group's output together it does.
SELFTEST_GROUP_OUTPUT := $(if $(filter output-sync,$(.FEATURES)),--output-sync=target)

# The lane classifier self-tests. Run in sequence they were 16 to 23 minutes
# of one CPU on a hosted runner, past the pull-request gate's whole budget.
# Three groups: the planner's own contracts (which share their sections out
# over worker processes, scripts/ci-selftest-sections.mjs), the release and
# gate evidence contracts, and the reader inventory (whose contract test
# runs two scans of the workspace's sources at a time, about 2 GB each).
# The release-projection self-test and the gate consistency check stay in
# one group, one after another: each fetches the release commits it reads
# into this repository when a shallow checkout lacks them, and two fetches
# at once can refuse each other.
.PHONY: ci-lanes-selftest ci-lanes-selftest-planner ci-lanes-selftest-evidence ci-lanes-selftest-readers
ci-lanes-selftest:
	@$(MAKE) --no-print-directory -j3 $(SELFTEST_GROUP_OUTPUT) ci-lanes-selftest-planner ci-lanes-selftest-evidence ci-lanes-selftest-readers

ci-lanes-selftest-planner:
	@echo "$(GREEN)Self-testing the CI lane classifier (fail-closed contracts)...$(NC)"
	@node scripts/ci-cargo-lanes-selftest.mjs

ci-lanes-selftest-evidence:
	@echo "$(GREEN)Checking that the exact-profile lanes' inputs cover every case they select...$(NC)"
	@node scripts/ci-guard-lane-inputs-selftest.mjs
	@echo "$(GREEN)Self-testing release-projection evidence reuse (classifier, plan, evidence, gate)...$(NC)"
	@scripts/test-release-projection-only.sh
	@node scripts/ci-release-projection-selftest.mjs
	@echo "$(GREEN)Checking that the CI gate requires exactly the lanes the job conditions run...$(NC)"
	@node scripts/ci-gate-consistency-selftest.mjs
	@echo "$(GREEN)Checking that every lane that runs the SDK suites builds and requires their WorkGraph named audiences rows and their skill resources rows...$(NC)"
	@node scripts/ci-sdk-workgraph-audience-rows-selftest.mjs
	@echo "$(GREEN)Checking that every Meta SDK test file that reaches a built gateway is a named case or listed with its reason...$(NC)"
	@$(PYTHON) meta/scripts/verify-sdk-gateway-rows.py --selftest
	@$(PYTHON) meta/scripts/verify-sdk-gateway-rows.py
	@echo "$(GREEN)Self-testing the product-scoped CI evidence the release gates read...$(NC)"
	@node scripts/ci-product-evidence-selftest.mjs
	@echo "$(GREEN)Self-testing the reasoning effort execution receipt (generator, schemas, row manifest)...$(NC)"
	@node scripts/reasoning-effort-receipt-selftest.mjs
	@echo "$(GREEN)Self-testing the main push's diff base (last green, attested main run)...$(NC)"
	@node scripts/ci-push-base-selftest.mjs
	@echo "$(GREEN)Self-testing the sections a self-test shares out over worker processes...$(NC)"
	@node scripts/ci-selftest-sections-selftest.mjs
	@echo "$(GREEN)Self-testing the format step for the Rust sources mounted with include! (its list fits the workspace; an unlisted mount stops it)...$(NC)"
	@node scripts/fmt-included-sources-selftest.mjs
	@scripts/test-ci-clippy-sccache-wrapper.sh
	@scripts/test-setup-sccache-ci.sh
	@scripts/test-ci-release-downloads.sh
	@scripts/test-install-ripgrep.sh
	@scripts/test-install-actionlint.sh

ci-lanes-selftest-readers:
	@echo "$(GREEN)Checking the non-Rust reader inventory against the Rust sources...$(NC)"
	@node scripts/ci-non-rust-readers-guard.mjs
	@node scripts/ci-non-rust-readers-selftest.mjs
	@scripts/test-ci-non-rust-readers.sh

# The reasoning effort execution receipt: one JSON document and its Markdown
# rendering, from the leg results recorded in RESULTS (one `<leg>.json` per
# leg of scripts/reasoning-effort-receipt-rows.json, written by the script's
# `record` command), into OUT. The version, the row manifest and the test
# sources are read from COMMIT (default HEAD), not from the working tree.
# CHECK=1 then judges the receipt it wrote (the script's --check): it fails
# on a failed entry and on a gap of the in-process and built-binary legs.
.PHONY: reasoning-effort-receipt
reasoning-effort-receipt:
	@test -n "$(RESULTS)" && test -n "$(OUT)" || { echo "usage: make reasoning-effort-receipt RESULTS=<leg results directory> OUT=<output directory> [COMMIT=<revision>] [CHECK=1]"; exit 2; }
	@node scripts/reasoning-effort-receipt.mjs generate --results "$(RESULTS)" --output-dir "$(OUT)" --commit "$(or $(COMMIT),HEAD)" $(if $(CHECK),--check)

.PHONY: native-cost-analysis-selftest
native-cost-analysis-selftest:
	@$(PYTHON) scripts/test_analyze_native_cost.py

# Path classifiers (machine-authority-changed, buildbuddy-edge-changes,
# the local affected-test selection) and gate wiring contracts. Pure shell
# and Node, no cargo build. Two groups at once: the gate rows of
# scripts/tests/xtask_scripts_dogma_gates.sh, and the other scripts.
#
# The gate rows that run the TLC lane over a stand-in tlc run the lane five
# times over (one run of the lane is two to three minutes of one CPU on a
# hosted runner), in two groups the script selects with --lane-rows. This
# target runs its `witness` group (two runs of the lane), tlc-lane-selftest
# its `parts` group (the lane three times over); every other row of the
# script runs in both. Together the two targets run every row; CI runs each
# in a job of its own, and `make ci` runs both.
.PHONY: path-classifier-selftest-gates path-classifier-selftest-classifiers tlc-lane-selftest
path-classifier-selftest:
	@echo "$(GREEN)Self-testing path classifiers and gate wiring...$(NC)"
	@$(MAKE) --no-print-directory -j2 $(SELFTEST_GROUP_OUTPUT) path-classifier-selftest-gates path-classifier-selftest-classifiers

path-classifier-selftest-gates:
	@bash scripts/tests/xtask_scripts_dogma_gates.sh --lane-rows witness

path-classifier-selftest-classifiers:
	@bash scripts/tests/ci_pr_classification_base_test.sh
	@bash scripts/tests/buildbuddy_launcher_env_test.sh
	@bash scripts/tests/buildbuddy_poc_exit_lag_test.sh
	@bash scripts/tests/require_python_test.sh
	@bash scripts/tests/require_bash_test.sh
	@bash scripts/tests/live_gate_selftest.sh
	@bash scripts/tests/catalog_rows_changed_selftest.sh
	@node scripts/ci-action-pins-selftest.mjs
	@node scripts/buildbuddy-edge-changes-selftest.mjs
	@node scripts/rust-source-text-selftest.mjs
	@node scripts/precommit-build-hook-selftest.mjs
	@node scripts/affected-tests-selftest.mjs

tlc-lane-selftest:
	@echo "$(GREEN)Self-testing the TLC lane's parts over a stand-in tlc...$(NC)"
	@bash scripts/tests/xtask_scripts_dogma_gates.sh --lane-rows parts
	@python3 scripts/tests/test_exclusivity_guard_prefix.py

buildbuddy-install:
	@echo "$(GREEN)Installing pinned BuildBuddy CLI...$(NC)"
	@scripts/install-buildbuddy-cli

# Optional BuildBuddy/remote-cache lanes. Cargo remains the default path.
buildbuddy-generate:
	@echo "$(GREEN)Regenerating optional Bazel BUILD files...$(NC)"
	@node scripts/generate-bazel-rust-builds.mjs

# Two passes, and a check that the second one hides nothing
# (scripts/buildbuddy-module-lock-update). The Bazel-only crate set's own
# Cargo lockfile (tools/bazel/meerkat_live_crates.Cargo.lock, see
# MODULE.bazel) is a recorded input of the crate extension and also its
# output: the first evaluation that completes it (a changed crate.spec)
# rewrites it after its digest was recorded, so the module lock then records
# the file as it was before. The second pass records the written file. When
# the first pass did not rewrite that lockfile it was already complete, one
# pass has to be final, and the command fails unless the second pass left
# both files byte-equal. It ends with the offline gate
# (scripts/check_bazel_module_lock_inputs.py), so a refresh that left the
# module lock and a file it records out of step fails here and not at the
# next push.
buildbuddy-lock-update:
	@echo "$(GREEN)Refreshing Bazel module lockfile...$(NC)"
	@scripts/buildbuddy-module-lock-update

buildbuddy-generate-check:
	@echo "$(GREEN)Checking generated optional Bazel BUILD files...$(NC)"
	@node scripts/generate-bazel-rust-builds.mjs --check

buildbuddy-doctor:
	@echo "$(GREEN)Checking optional BuildBuddy setup...$(NC)"
	@scripts/buildbuddy-doctor

buildbuddy-build:
	@echo "$(GREEN)Building workspace with BuildBuddy...$(NC)"
	@scripts/buildbuddy-dev build $(BUILDBUDDY_ARGS)

buildbuddy-check:
	@echo "$(GREEN)Checking workspace with BuildBuddy...$(NC)"
	@scripts/buildbuddy-dev check $(BUILDBUDDY_ARGS)

buildbuddy-clippy buildbuddy-lint:
	@echo "$(GREEN)Running BuildBuddy clippy...$(NC)"
	@scripts/buildbuddy-dev clippy $(BUILDBUDDY_ARGS)

buildbuddy-test:
	@echo "$(GREEN)Running BuildBuddy fast tests (unit + integration-fast)...$(NC)"
	@scripts/buildbuddy-dev test $(BUILDBUDDY_ARGS)

buildbuddy-test-all:
	@echo "$(GREEN)Running BuildBuddy all-feature fast tests...$(NC)"
	@scripts/buildbuddy-dev test-all $(BUILDBUDDY_ARGS)

buildbuddy-test-unit:
	@echo "$(GREEN)Running BuildBuddy unit tests...$(NC)"
	@scripts/buildbuddy-dev test-unit $(BUILDBUDDY_ARGS)

buildbuddy-test-int:
	@echo "$(GREEN)Running BuildBuddy integration-fast tests...$(NC)"
	@scripts/buildbuddy-dev test-int $(BUILDBUDDY_ARGS)

buildbuddy-e2e-fast:
	@echo "$(GREEN)Running BuildBuddy e2e-fast lane...$(NC)"
	@scripts/buildbuddy-dev e2e-fast $(BUILDBUDDY_ARGS)

buildbuddy-e2e-system:
	@echo "$(GREEN)Running BuildBuddy e2e-system lane...$(NC)"
	@scripts/buildbuddy-dev e2e-system $(BUILDBUDDY_ARGS)

buildbuddy-e2e-live:
	@echo "$(YELLOW)Running BuildBuddy e2e-live lane (requires provider keys)...$(NC)"
	@scripts/buildbuddy-dev e2e-live $(BUILDBUDDY_ARGS)

buildbuddy-e2e-smoke:
	@echo "$(YELLOW)Building BuildBuddy e2e-smoke foundation...$(NC)"
	@TEST="$(TEST)" SCENARIO="$(SCENARIO)" SUITE="$(SUITE)" scripts/buildbuddy-dev e2e-smoke $(BUILDBUDDY_ARGS)

buildbuddy-e2e-smoke-turbo-s:
	@echo "$(YELLOW)Running BuildBuddy e2e-smoke Turbo S shards...$(NC)"
	@scripts/buildbuddy-dev e2e-smoke-turbo-s $(BUILDBUDDY_ARGS)

buildbuddy-e2e-auth:
	@echo "$(YELLOW)Running BuildBuddy e2e-auth lane...$(NC)"
	@scripts/buildbuddy-dev e2e-auth $(BUILDBUDDY_ARGS)

buildbuddy-agent-gate: buildbuddy-doctor
	@echo "$(GREEN)Running BuildBuddy agent changed-path gate...$(NC)"
	@scripts/buildbuddy-agent-gate $(AGENT_GATE_ARGS)

buildbuddy-ci-dispatch: buildbuddy-doctor
	@echo "$(GREEN)Dispatching optional BuildBuddy CI gate...$(NC)"
	@scripts/buildbuddy-ci-dispatch $(BUILDBUDDY_CI_ARGS)

buildbuddy-fast: buildbuddy-doctor
	@echo "$(GREEN)Running BuildBuddy fast workspace test lane...$(NC)"
	@BUILDBUDDY_BAZEL_COMMAND=workspace-fast-rbe scripts/buildbuddy-bazel-poc --jobs=64

buildbuddy-benchmark:
	@echo "$(GREEN)Benchmarking Cargo and BuildBuddy fast lanes...$(NC)"
	@scripts/buildbuddy-benchmark-fast-lanes

buildbuddy-ci: buildbuddy-doctor
	@echo "$(GREEN)Running BuildBuddy workspace CI gate...$(NC)"
	@scripts/buildbuddy-ci-workspace --fresh

buildbuddy-ci-warm: buildbuddy-doctor
	@echo "$(GREEN)Running warmed BuildBuddy workspace CI gate...$(NC)"
	@scripts/buildbuddy-ci-workspace --warm

buildbuddy-ci-full: buildbuddy-doctor
	@echo "$(GREEN)Running full BuildBuddy CI gate...$(NC)"
	@scripts/buildbuddy-ci-full --fresh

buildbuddy-ci-full-warm: buildbuddy-doctor
	@echo "$(GREEN)Running warmed full BuildBuddy CI gate...$(NC)"
	@scripts/buildbuddy-ci-full --warm

# Full CI pipeline - runs the required deterministic lanes plus build policy checks
ci: docs-check fmt-check workflow-lint verify-lock-consistency verify-bazel-locks legacy-surface-gate session-control-gate turbo-s-oracle-gate deprecated-backend-gate bridge-no-responsestatus-gate sync-meerkat-dogma-skill-docs verify-version-parity verify-schema-freshness verify-sdk-codegen-freshness verify-sdk-event-inventory verify-rpc-surface-alignment verify-rest-surface-alignment verify-sdk-wrapper-freshness verify-machine-poster-coverage verify-fixture-mint-generator check-rust-release-packaging-contract check-rust-release-packaging machine-check-drift machine-authority-docs-gate runtime-authority-bypass storage-ambient-gate wrapper-forwarding-gate lint lint-feature-matrix test-unit test-int e2e-fast e2e-system test-minimal test-feature-matrix test-surface-modularity seam-inventory rmat-audit audit-generated-headers audit protocol-check-drift semver-breaks-selftest path-classifier-selftest tlc-lane-selftest release-test-code-guards-selftest
	@echo "$(GREEN)CI pipeline complete!$(NC)"

# Developer smoke CI pipeline for faster pre-release iteration.
# Keeps core validation, skips full feature matrix clippy/test expansion.
ci-smoke: docs-check fmt-check workflow-lint verify-lock-consistency verify-bazel-locks legacy-surface-gate session-control-gate turbo-s-oracle-gate deprecated-backend-gate bridge-no-responsestatus-gate sync-meerkat-dogma-skill-docs verify-version-parity verify-schema-freshness verify-sdk-codegen-freshness verify-sdk-event-inventory verify-rpc-surface-alignment verify-rest-surface-alignment verify-sdk-wrapper-freshness verify-machine-poster-coverage verify-fixture-mint-generator check-rust-release-packaging-contract check-rust-release-packaging machine-check-drift machine-authority-docs-gate runtime-authority-bypass storage-ambient-gate wrapper-forwarding-gate lint test-unit test-int e2e-fast e2e-system test-minimal seam-inventory rmat-audit audit-generated-headers audit protocol-check-drift semver-breaks-selftest path-classifier-selftest tlc-lane-selftest release-test-code-guards-selftest
	@echo "$(GREEN)CI smoke pipeline complete!$(NC)"

# Milestone 0 gate: ensure legacy public surface names are either removed
# or explicitly whitelisted during migration.
legacy-surface-gate:
	@echo "$(GREEN)Checking legacy public surface names...$(NC)"
	@scripts/m0_legacy_surface_scan.sh

# Capture or refresh the baseline inventory file used by the M0 gate.
legacy-surface-inventory:
	@echo "$(GREEN)Generating legacy surface inventory baseline...$(NC)"
	@scripts/m0_legacy_surface_scan.sh --no-fail --output=artifacts/m0_legacy_surface_inventory.txt

session-control-gate:
	@echo "$(GREEN)Checking retired session-control public names...$(NC)"
	@scripts/session_control_public_name_scan.sh

turbo-s-oracle-gate:
	@echo "$(GREEN)Checking Turbo S scenarios for soft checks...$(NC)"
	@scripts/turbo-s-oracle-gate

# The fixture test runs first: on scratch trees the scan must still pass over
# the credentials file a hosted run's sign-in step writes into the checkout
# root, and fail, listing file names and no line, on a reference in any other
# file.
deprecated-backend-gate:
	@echo "$(GREEN)Checking for deprecated backend references...$(NC)"
	@scripts/test-deprecated-backend-scan.sh
	@scripts/deprecated_backend_scan.sh

# Lint every workflow under .github/workflows, and through them the local
# actions they use (a step that takes one through the release tooling
# checkout included), with the pinned actionlint release: an expression that
# names a context its key does not have, an unknown key, a `needs` on a job
# that does not exist, an input a local action or a reusable workflow does not
# declare, a configuration variable .github/actionlint.yaml does not list.
# The lint's own checks fail what the linter passes over: a step whose local
# action the linter looked up and did not find (read from its debug output,
# however the step is written), a `uses` that holds an expression (read from
# the file's lines; scripts/workflow-lint.sh names the forms it reads), a
# local action the linter read for no workflow, an ignore in the lint's
# configuration, a workflow started by `pull_request_target`, an event of
# `on:` that is no plain name, a configuration line that is no plain key or
# item, and a step through the release tooling checkout that is not
# `uses: ./.release-tooling/<path>` on one line. Not read: the steps inside
# a composite action, the `run:` scripts, the inputs of another repository's
# action, and whether a `secrets.` name exists.
# The target is a step of the required `Builder check` and of ci.yml's
# Format + governance job.
# The fixture test runs first: the same command must still fail on each
# defect under scripts/tests/fixtures/workflow-lint. Without the pinned
# binary the target fails and says so, it never passes unrun:
# scripts/install-actionlint.sh installs it (sha256-checked), and ACTIONLINT
# names another binary of that version.
.PHONY: workflow-lint
workflow-lint:
	@echo "$(GREEN)Linting the GitHub Actions workflow files...$(NC)"
	@scripts/test-workflow-lint.sh
	@scripts/workflow-lint.sh

# W2-F bridge-classifier gate: supervisor_bridge / local_bridge / bridge
# wire types must not re-interpret `ResponseStatus`. Every terminal-vs-progress
# decision consumes the machine-classified `TerminalityClass` that generated
# machine authority emits (`response_terminality`), so the machine classifier
# stays the single source of truth (crates/xtask/src/bridge_classifier.rs).
bridge-no-responsestatus-gate:
	@echo "$(GREEN)Running W2-F bridge-classifier gate...$(NC)"
	@scripts/pre-push-bridge-no-responsestatus.sh

# Dogma doctrine mirror gate: the canonical dogma docs under docs/architecture
# are mirrored into the meerkat-dogma-inquisition skill package. This is a
# cmp-based drift gate (exits 1 if the mirror diverges from the canonical docs),
# so edits to docs/architecture/meerkat-dogma*.md must be re-synced and staged.
sync-meerkat-dogma-skill-docs:
	@echo "$(GREEN)Checking dogma skill doctrine mirror...$(NC)"
	@scripts/sync-meerkat-dogma-skill-docs.sh --check

deprecated-backend-inventory:
	@echo "$(GREEN)Generating deprecated backend inventory...$(NC)"
	@scripts/deprecated_backend_scan.sh --no-fail --output=artifacts/deprecated_backend_scan.txt

# Quick check - compile without producing output
check:
	@echo "$(GREEN)Running workspace check...$(NC)"
	@scripts/run-build-backend-lane check

# Build xtask in an isolated target dir so machine-authority commands do not
# block behind unrelated workspace cargo activity.
xtask-build:
	@echo "$(GREEN)Building xtask in $(XTASK_TARGET_DIR)...$(NC)"
	CARGO_TARGET_DIR="$(XTASK_TARGET_DIR)" $(CARGO) build -p xtask --features machine-authority

# Generate all machine/composition authority artifacts.
machine-codegen: xtask-build
	@echo "$(GREEN)Running machine-codegen...$(NC)"
	$(XTASK_BIN) machine-codegen --all

# Verify all machine/composition authority artifacts through the canonical
# TLC lane (crates/xtask/tests/machine_verify_all_tlc_test.sh). That script owns the
# documented over-budget composition skips (meerkat_mob_seam,
# adaptive_mob_bundle and work_order_item_bundle full ci.cfg sweeps) plus the bounded adaptive witness
# proof; a bare `machine-verify --all` runs the full mob-seam sweep, which
# does not fit any local or CI budget. MACHINE_VERIFY_PART runs one part of
# the lane: machine-verify (the bounded adaptive witness, then
# `machine-verify --all` with those skips) or one audit shard
# (audits-a..audits-o, audits-q..audits-z, audits-aa..audits-aq, audits-as..audits-av,
# audits-ax..audits-az, audits-ba..audits-bd);
# without it every part runs.
# Nightly runs the machine-verify part, and ci.yml's tlc-audits job runs the
# audit shards on every machine-authority change.
machine-verify: xtask-build
	@echo "$(GREEN)Running machine-verify (canonical TLC lane)...$(NC)"
	./crates/xtask/tests/machine_verify_all_tlc_test.sh $(XTASK_BIN) $(if $(MACHINE_VERIFY_PART),--part $(MACHINE_VERIFY_PART))

# Every group validates the whole nightly partition before its model sweep.
# Generic semantic/enum/record-shape/OOM controls run once in session_document. Generic
# guard-prefix, permutation and dead-binding controls run once in workgraph;
# they are generic controls. With no group, every companion and control runs once.
machine-verify-exclusivity: xtask-build
	./scripts/repo-cargo test \
		$$(node scripts/core-workspace-args.mjs --tests -p meerkat-machine-schema) \
		--test transition_arm_exclusivity
	TLC_RUN_CAP_SECS=$${TLC_RUN_CAP_SECS:-3300} $(XTASK_BIN) machine-verify --exclusivity --skip-cargo-tests \
		$(if $(MACHINE_EXCLUSIVITY_GROUP),--exclusivity-group $(MACHINE_EXCLUSIVITY_GROUP),--all)
	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = session_document ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p meerkat-machine-codegen) \
			--test artifacts_semantic_model exclusivity_ && \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p meerkat-machine-codegen) \
			--test structural_enum_domains structural_enum_domains_preserve_values_and_reject_marker_erasure && \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p meerkat-machine-codegen) \
			--test operation_source_domains operation_source_domains_validate_complete_records_and_reject_field_erasure && \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p meerkat-machine-codegen) \
			--test operation_source_domains session_llm_generated_helpers_and_malformed_shape_controls && \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib exclusivity_tlc_oom_is_a_visible_failure; \
	fi
	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = workgraph ]; then \
		guard_prefix_root=; \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib workgraph_claim_witness_tlc_controls && \
		python3 scripts/tests/test_exclusivity_guard_prefix.py && \
		guard_prefix_root=$$(mktemp -d "$${TMPDIR:-/tmp}/meerkat-guard-prefix-controls.XXXXXX") && \
		MEERKAT_GUARD_PREFIX_CONTROLS="$$guard_prefix_root/exports" ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib guard_prefix_controls:: && \
		python3 scripts/verify-exclusivity-guard-prefix.py --suite guard-prefix \
			--exports "$$guard_prefix_root/exports" --output "$$guard_prefix_root/tlc"; \
		guard_prefix_status=$$?; \
		if [ -n "$${guard_prefix_root:-}" ]; then \
			if [ "$$guard_prefix_status" -eq 0 ]; then \
				rm -rf -- "$$guard_prefix_root" || exit $$?; \
			else \
				printf 'Guard-prefix controls failed (status %s); inputs and results retained at %s\n' "$$guard_prefix_status" "$$guard_prefix_root" >&2; \
			fi; \
		fi; \
		[ "$$guard_prefix_status" -eq 0 ] || exit "$$guard_prefix_status"; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = workgraph ]; then \
		guard_permutation_root=; \
		guard_permutation_root=$$(mktemp -d "$${TMPDIR:-/tmp}/meerkat-guard-permutation-controls.XXXXXX") && \
		MEERKAT_GUARD_PERMUTATION_CONTROLS="$$guard_permutation_root/exports" ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib guard_permutation_controls:: && \
		python3 scripts/verify-exclusivity-guard-prefix.py --suite guard-permutation \
			--exports "$$guard_permutation_root/exports" --output "$$guard_permutation_root/tlc"; \
		guard_permutation_status=$$?; \
		if [ -n "$${guard_permutation_root:-}" ]; then \
			if [ "$$guard_permutation_status" -eq 0 ]; then \
				rm -rf -- "$$guard_permutation_root" || exit $$?; \
			else \
				printf 'Guard-permutation controls failed (status %s); inputs and results retained at %s\n' "$$guard_permutation_status" "$$guard_permutation_root" >&2; \
			fi; \
		fi; \
		[ "$$guard_permutation_status" -eq 0 ] || exit "$$guard_permutation_status"; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = workgraph ]; then \
		dead_binding_root=; \
		dead_binding_root=$$(mktemp -d "$${TMPDIR:-/tmp}/meerkat-dead-binding-controls.XXXXXX") && \
		MEERKAT_DEAD_BINDING_CONTROLS="$$dead_binding_root/exports" ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib guard_dead_binding_controls:: && \
		python3 scripts/verify-exclusivity-guard-prefix.py --suite dead-binding \
			--exports "$$dead_binding_root/exports" --output "$$dead_binding_root/tlc"; \
		dead_binding_status=$$?; \
		if [ -n "$${dead_binding_root:-}" ]; then \
			if [ "$$dead_binding_status" -eq 0 ]; then \
				rm -rf -- "$$dead_binding_root" || exit $$?; \
			else \
				printf 'Dead-binding controls failed (status %s); inputs and results retained at %s\n' "$$dead_binding_status" "$$dead_binding_root" >&2; \
			fi; \
		fi; \
		[ "$$dead_binding_status" -eq 0 ] || exit "$$dead_binding_status"; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = mob ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib mob_kickoff_exclusivity_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib meerkat_rotation_witness_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib recovery_cancellation_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib image_terminal_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib image_admission_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib finite_switch_approval_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib deep_finite_switch_domain_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib live_token_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib run_start_release_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib routing_handoff_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib deep_handoff_domain_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib deep_operation_source_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = meerkat ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib deep_peer_overlay_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = mob ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib mob_member_removal_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = mob ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib submit_rejection_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = remaining ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib work_declared_release_tlc_controls; \
	fi

	@if [ -z "$(MACHINE_EXCLUSIVITY_GROUP)" ] || [ "$(MACHINE_EXCLUSIVITY_GROUP)" = remaining ]; then \
		MEERKAT_EXCLUSIVITY_TLC=1 ./scripts/repo-cargo nextest run --no-tests=fail --test-threads=1 \
			$$(node scripts/core-workspace-args.mjs --tests -p xtask) --features machine-authority \
			--lib actor_materialization_tlc_controls; \
	fi

# Deep-profile TLC (deep.cfg, -coverage 1, every witness with its completion
# proof, and the zero-hit route/scheduler audit) over the compositions whose
# Deep run completes inside the per-run cap. meerkat_mob_seam and
# adaptive_mob_bundle exceed it, and machine-level Deep targets are tracked in
# #1364. A run that hits the cap fails as TLC INCOMPLETE, never as a pass.
MACHINE_VERIFY_DEEP_COMPOSITIONS := auth_lease_bundle job_runtime_delivery schedule_bundle schedule_mob_bundle schedule_runtime_bundle workgraph_attention_bundle workgraph_flow_bundle
machine-verify-deep-compositions: xtask-build
	@echo "$(GREEN)Running Deep TLC over the bounded compositions...$(NC)"
	$(XTASK_BIN) machine-verify --profile deep --skip-cargo-tests --tlc-run-cap-secs 900 \
		$(foreach composition,$(MACHINE_VERIFY_DEEP_COMPOSITIONS),--composition $(composition))

# The full, budget-unbounded sweep — includes the mob-seam composition
# ci.cfg state space (hours). On-demand only; use the TLC cluster for it.
machine-verify-full: xtask-build
	@echo "$(GREEN)Running machine-verify (FULL sweep, unbounded budget)...$(NC)"
	$(XTASK_BIN) machine-verify --all

# Check generated machine/composition authority artifacts for drift.
machine-check-drift: xtask-build
	@echo "$(GREEN)Running machine-check-drift...$(NC)"
	$(XTASK_BIN) machine-check-drift --all

# Regenerate all protocol-codegen artifacts (handoff protocol helpers,
# terminal surface mapping, generated authority contracts).
protocol-codegen: xtask-build
	@echo "$(GREEN)Running protocol-codegen...$(NC)"
	$(XTASK_BIN) protocol-codegen

# Check generated protocol-codegen artifacts for drift. Non-mutating, so it is
# safe on a dirty developer tree: it re-renders the canonical emission set in
# memory and compares it with what is committed. Covers every artifact
# protocol-codegen emits, by construction, because both read the same set.
protocol-check-drift: xtask-build
	@echo "$(GREEN)Running protocol-check-drift...$(NC)"
	$(XTASK_BIN) protocol-check-drift

machine-authority-docs-gate:
	@echo "$(GREEN)Running machine-authority docs alignment gate...$(NC)"
	$(CARGO) test -p meerkat-machine-schema --test docs_machine_authority_alignment -- --quiet

# The integration test embeds active Mobpack docs at compile time. Keep the
# feature explicit so the gate cannot silently pass with zero tests if rkat's
# default feature set changes.
mobpack-docs-contract-gate:
	@echo "$(GREEN)Running Mobpack docs contract gate...$(NC)"
	$(CARGO) test -p rkat --features mob --test help_mobpack_contract -- --quiet

# Docs are load-bearing inputs to validation scripts and compiled integration
# tests. CI runs docs-check in its Format + governance job and, for a changed
# doc, the tests that read it (reader rows from scripts/ci-non-rust-readers.json;
# the readers that compile meerkat-mob run on the push). This target is the
# local check for a docs-only change.
docs-only-contract-gate: docs-check verify-rpc-surface-alignment mobpack-docs-contract-gate

runtime-authority-bypass:
	@echo "$(GREEN)Running runtime-authority-bypass audit...$(NC)"
	$(CARGO) run -p xtask -- runtime-authority-bypass

storage-ambient-gate:
	@echo "$(GREEN)Running storage-ambient gate...$(NC)"
	$(CARGO) run -p xtask -- storage-ambient-gate

# Every production wrapper of a trait declared in
# ci/trait-wrapper-forwarding.toml names every method of the trait, or lists
# the method there with the reason it keeps the trait's default. A provided
# method added to a declared trait fails this target until each wrapper
# forwards it or reasons it. Reads source only.
wrapper-forwarding-gate:
	@echo "$(GREEN)Running wrapper-forwarding gate...$(NC)"
	$(CARGO) run -p xtask -- wrapper-forwarding

# RMAT structural seam audit: protocol coverage, feedback constraints,
# terminal mapping, ownership-ledger drift, and structural authority hygiene checks.
# The three audits each read the tree on one thread and write nothing, so
# once xtask is built they run concurrently, each one's output printed whole
# when it ends: on a hosted 4-vCPU runner (run 40434437174) they took 50 s
# (effect-authority), 112 s (ownership-ledger) and 270 s (rmat-audit) one
# after another. The target fails when any of them fails.
RMAT_AUDIT_PARTS := rmat-audit-effect-authority rmat-audit-ownership-ledger rmat-audit-strict

rmat-audit:
	@echo "$(GREEN)Running RMAT structural seam audit...$(NC)"
	$(CARGO) build -p xtask
	@$(MAKE) --no-print-directory -j3 --output-sync=target $(RMAT_AUDIT_PARTS)

rmat-audit-effect-authority:
	$(CARGO) run -p xtask -- effect-authority

rmat-audit-ownership-ledger:
	$(CARGO) run -p xtask -- ownership-ledger --check-drift

rmat-audit-strict:
	bash -lc 'ulimit -s unlimited 2>/dev/null || ulimit -s 65520; exec "$$@"' _ $(CARGO) run -p xtask -- rmat-audit --strict

# Seam inventory (strict): every Local/External effect must have an
# explicit classification and every routed effect must resolve via
# the typed Route table in the composition schema.
seam-inventory:
	@echo "$(GREEN)Running seam inventory (strict)...$(NC)"
	bash -lc 'ulimit -s unlimited 2>/dev/null || ulimit -s 65520; exec "$$@"' _ $(CARGO) run -p xtask -- seam-inventory --strict

# Strict `@generated` header truthfulness audit: every `@generated` marker
# must correspond to a codegen-emit path, and every codegen-emit path must
# carry the marker. No exceptions, no allowlist.
audit-generated-headers:
	@echo "$(GREEN)Running audit-generated-headers...$(NC)"
	$(CARGO) run -p xtask -- audit-generated-headers

# Generate documentation
doc:
	@echo "$(GREEN)Generating documentation...$(NC)"
	$(CARGO) doc $(CORE_WORKSPACE) --no-deps --all-features

docs-check:
	@echo "$(GREEN)Checking Mintlify docs...$(NC)"
	@$(PYTHON) scripts/validate-mintlify-docs.py
	@$(PYTHON) scripts/test_validate_mintlify_docs.py
	@$(PYTHON) scripts/test_sync_meta_docs.py
	@$(PYTHON) scripts/test_publish_meta_docs.py
	@$(PYTHON) scripts/test_report_meta_docs_publication_failure.py
	@$(PYTHON) scripts/test_check_meta_docs_lag.py
	@$(PYTHON) scripts/test_usage_accounting_docs.py

# Meta's docs source: meta/ in this repository (a standalone meerkat-meta
# checkout still works). The mirror tracks main; no release tag is involved.
META_DOCS_SOURCE ?= meta
META_DOCS_REF ?= main

docs-sync-meta:
	@echo "$(GREEN)Syncing Meta docs from $(META_DOCS_SOURCE) ($(META_DOCS_REF))...$(NC)"
	@$(PYTHON) scripts/sync-meta-docs.py "$(META_DOCS_SOURCE)" --source-ref "$(META_DOCS_REF)" --require-clean

# Open documentation in browser
doc-open:
	@echo "$(GREEN)Opening documentation...$(NC)"
	$(CARGO) doc $(CORE_WORKSPACE) --no-deps --all-features --open

# Test coverage using cargo-tarpaulin
coverage:
	@echo "$(GREEN)Generating test coverage...$(NC)"
	$(CARGO) tarpaulin $(CORE_WORKSPACE) --all-features --timeout 120 --out Html

# Clean build artifacts
clean:
	@echo "$(YELLOW)Cleaning build artifacts...$(NC)"
	$(CARGO) clean

# Install pre-commit hooks
install-hooks:
	@echo "$(GREEN)Installing repository-owned Git hooks...$(NC)"
	@command -v pre-commit >/dev/null || { \
		echo "pre-commit is required; install it before installing hooks" >&2; \
		exit 1; \
	}
	@hooks="$$(git rev-parse --git-path hooks)"; \
	mkdir -p "$$hooks"; \
	install -m 0755 scripts/git-hooks/pre-commit "$$hooks/pre-commit"; \
	install -m 0755 scripts/git-hooks/pre-push "$$hooks/pre-push"
	@echo "$(GREEN)Hooks installed successfully!$(NC)"

# Uninstall pre-commit hooks
uninstall-hooks:
	@echo "$(YELLOW)Uninstalling repository-owned Git hooks...$(NC)"
	@hooks="$$(git rev-parse --git-path hooks)"; \
	if cmp -s scripts/git-hooks/pre-commit "$$hooks/pre-commit"; then rm -f "$$hooks/pre-commit"; fi; \
	if cmp -s scripts/git-hooks/pre-push "$$hooks/pre-push"; then rm -f "$$hooks/pre-push"; fi

# Run pre-commit on all files (useful for testing hooks)
pre-commit-all:
	@echo "$(GREEN)Running pre-commit on all files...$(NC)"
	pre-commit run --all-files

# Update dependencies
update:
	@echo "$(GREEN)Updating dependencies...$(NC)"
	$(CARGO) update

# Show outdated dependencies
outdated:
	@echo "$(GREEN)Checking for outdated dependencies...$(NC)"
	$(CARGO) outdated

# Run benchmarks (if you have benches/)
bench:
	@echo "$(GREEN)Running benchmarks...$(NC)"
	$(CARGO) bench $(CORE_WORKSPACE_TESTS)

# ── Version parity & release targets ────────────────────────────────────────

# Hard gate: Rust workspace, Python SDK, TypeScript SDK, and contract versions must match
verify-version-parity:
	@$(PYTHON) scripts/test_sync_connect_forge_versions.py
	@$(PYTHON) scripts/test_check_inrepo_version_pins.py
	@$(PYTHON) scripts/test_check_reasoning_effort_gate.py
	@scripts/verify-version-parity.sh

# Verify committed schema artifacts match freshly emitted ones
verify-schema-freshness:
	@scripts/verify-schema-freshness.sh

# Verify generated SDK artifacts match the schema/code generator
verify-sdk-codegen-freshness:
	@scripts/verify-sdk-codegen-freshness

# Verify every schema-known event type has a generated inventory entry in each
# SDK (drives the fail-closed event parsers). Fails closed when a new wire event
# type is added without regenerating the SDK inventories.
verify-sdk-event-inventory:
	@python3 scripts/verify_sdk_event_inventory.py

# Verify router/catalog/docs method discoverability alignment
verify-rpc-surface-alignment:
	@scripts/verify-rpc-surface-alignment.sh

# Verify REST OpenAPI catalog and the production axum router stay aligned
verify-rest-surface-alignment:
	@scripts/verify-rest-surface-alignment.sh

# Verify both SDK source trees cover canonical app-facing RPC wrappers
verify-sdk-wrapper-freshness:
	@scripts/verify-sdk-wrapper-freshness.sh

# Verify the hand-authored machine posters cover every canonical machine
# (or list it as an explicit known gap) AND only advertise states/triggers
# that exist in the canonical machine alphabet. The alphabet is emitted at
# check time from the compiled `canonical_machine_schemas()` catalog
# (`xtask machine-alphabet`), so the content gate can never go stale.
verify-machine-poster-coverage:
	@echo "$(GREEN)Checking machine poster coverage + content...$(NC)"
	@alphabet="$$(mktemp "$${TMPDIR:-/tmp}/machine-alphabet.XXXXXX")" && \
	trap 'rm -f "$$alphabet"' EXIT && \
	$(CARGO) run -q -p xtask -- machine-alphabet --emit "$$alphabet" && \
	node scripts/machine-posters/generate-machine-posters.mjs --check --alphabet "$$alphabet"

# Verify the pre-ledger 0.7.x corpus generator drops the transient capture
# artifacts `.gitignore` also drops. Repairing that in the minted manifest
# instead of in the generator (0.8.23) left the next `--capture` free to bind a
# path no clean checkout can have.
verify-fixture-mint-generator:
	@echo "$(GREEN)Checking pre-ledger corpus generator exclusions...$(NC)"
	@$(PYTHON) scripts/test_mint_pre_ledger_fixture.py

# Verify the publishable Rust workspace surface matches the release list and
# release binary metadata matches the workspace version.
check-rust-release-config:
	@scripts/check-rust-release-config.sh
	@$(PYTHON) scripts/test_release_crate_levels.py

# Verify every release crate's `cargo package --list` ships LICENSE-MIT and
# LICENSE-APACHE (cargo never packages the workspace-root license files).
check-crate-license-files:
	@scripts/check-crate-license-files.sh

# Published crates' tests pass standalone: plain `cargo test` in each
# unpacked package, with no repository files and no sibling feature
# unification. The guard is static (the packaged sources and
# ci/standalone-workspace-only.toml) and runs on every pull request; the
# census packages, unpacks and tests every release crate one at a time and
# compares its test names with the workspace's (nightly and before a release).
# Both run `cargo` from PATH, or the binary CARGO_BIN names. CARGO_BIN must be
# a real cargo: scripts/repo-cargo itself execs CARGO_BIN.
check-published-crates-standalone-guard:
	@$(PYTHON) scripts/published_crates_standalone.py guard

published-crates-standalone-selftest:
	@$(PYTHON) scripts/test_published_crates_standalone.py

# The test-feature canary in each Core crate's lib.rs trips a test binary
# built without the crate's test features and nothing else: a fixture crate
# with the same canary, built on the pinned toolchain in a scratch directory.
test-feature-canary-selftest:
	@scripts/test-feature-canary-selftest.sh

# Outside the repository: the standalone builds run in it, and must not read
# the repository's Cargo configuration (the census refuses such a directory).
STANDALONE_CENSUS_OUT ?= $(or $(TMPDIR),/tmp)/meerkat-published-crates-standalone
published-crates-standalone-census:
	@$(PYTHON) scripts/published_crates_standalone.py census --out $(STANDALONE_CENSUS_OUT) $(STANDALONE_CENSUS_ARGS)

# Verify Cargo.lock is internally consistent and resolves under --locked. A
# textual merge can leave a branch-only crate referencing a version the merged
# lock no longer contains; only --locked refuses it, and cargo publish is the
# first place that happens.
verify-lock-consistency:
	@echo "$(GREEN)Checking Cargo.lock consistency...$(NC)"
	@scripts/verify-lock-consistency.sh

# Verify generated Bazel BUILD files and MODULE.bazel.lock are fresh. The
# recorded-input half is offline; the bb half needs the pinned CLI and is
# skipped honestly without it.
verify-bazel-locks:
	@echo "$(GREEN)Checking Bazel BUILD + module lock freshness...$(NC)"
	@scripts/pre-push-bazel-locks.sh

# Just the offline half: no node, no cargo, no bb CLI. Usable anywhere,
# including release-validation lanes that have only Python available.
verify-bazel-module-lock-inputs:
	@echo "$(GREEN)Checking MODULE.bazel.lock recorded inputs...$(NC)"
	@$(PYTHON) scripts/check_bazel_module_lock_inputs.py .

# Bazel release builds of the shipped binaries must compile no test-only code:
# each passes --define=meerkat_release_build=1, under which no target the
# binaries link enables a feature from scripts/non-shipping-features.json.
# Offline and Python-only; verify-bazel-locks runs it too.
verify-bazel-release-features:
	@echo "$(GREEN)Checking Bazel release builds exclude test-only features...$(NC)"
	@$(PYTHON) scripts/check-bazel-release-features.py .

# The release feature gate above, the packaged-binary marker scan
# (scripts/check-release-binary-markers) and the release tree's test-hook
# check (scripts/check-release-source-test-hooks) must each still fail on the
# defects they exist for.
release-test-code-guards-selftest:
	@echo "$(GREEN)Self-testing the release test-code guards...$(NC)"
	@scripts/test-release-test-code-guards.sh

# Release form of the same gate: the bb lockfile_mode=error check may not be
# skipped, because a stale module lock fails every BuildBuddy release-binary
# lane after the tag already exists.
verify-bazel-locks-strict:
	@echo "$(GREEN)Checking Bazel BUILD + module lock freshness (bb required)...$(NC)"
	@scripts/pre-push-bazel-locks.sh --require-bb

# Verify every released crate packages cleanly before we ever talk to crates.io.
check-rust-release-packaging:
	@scripts/check-rust-release-packaging.sh

check-rust-release-packaging-contract:
	@scripts/test-release-packaging-isolation.sh
	@scripts/test-release-publish-rust-crates.sh

check-published-facade-link:
	@scripts/check-published-facade-link.sh

# Bump Python + TypeScript SDK versions to match Cargo workspace version
bump-sdk-versions:
	@scripts/bump-sdk-versions.sh

# Re-emit schemas and regenerate SDK types from Rust source of truth
regen-schemas:
	@echo "$(GREEN)Emitting schemas...$(NC)"
	$(CARGO) run -p meerkat-contracts --features schema --bin emit-schemas
	$(CARGO) run -p meerkat-files --example emit-file-schemas
	@echo "$(GREEN)Running SDK codegen...$(NC)"
	$(PYTHON) tools/sdk-codegen/generate.py
	@echo "$(GREEN)Syncing Bazel package-version metadata...$(NC)"
	@scripts/sync-bazel-package-version.sh
	@echo "$(GREEN)Schemas and SDK types regenerated$(NC)"

release-doctor:
	@echo "$(GREEN)Checking release environment...$(NC)"
	@scripts/test-release-npm-publish-preflight.sh
	@$(PYTHON) -I scripts/test_release_registry_preflight.py
	@scripts/test-release-doctor-workflow-contract.sh
	@scripts/test-release-find-prebuild.sh
	@scripts/test-release-require-standalone-green.sh
	@scripts/test-verify-release-asset-provenance.sh
	@$(PYTHON) scripts/test_release_stamp_sdk_binary_digests.py
	@scripts/test-check-macos-x86-release-binary.sh
	@scripts/test-check-release-binary-sqlite-profile.sh
	@scripts/test-gcp-buildbuddy-workflow-gate.sh
	@scripts/release-doctor

# Semver-break detection (M3 policy: exact-pin + break detection). 0.x patch
# releases may break public API, but every break must be declared under a
# '### Breaking' changelog heading; this gate enforces the declaration.
semver-breaks:
	@echo "$(GREEN)Checking public-API breaks vs published baselines...$(NC)"
	@scripts/check-semver-breaks.sh

# The same gate for Meta's release line: meta-extension-state and
# meerkat-meta (scripts/release-meta-crates.sh) against Meta's newest
# crates.io release, with the breaks named in meta/CHANGELOG.md and the
# baseline tag meta-v<version>.
semver-breaks-meta:
	@echo "$(GREEN)Checking Meta public-API breaks vs published Meta baselines...$(NC)"
	@MEERKAT_SEMVER_PRODUCT=meta scripts/check-semver-breaks.sh

# The analyser and immutable-tag recovery verifier, unit-tested without the
# cargo-semver-checks tool so they can run on every PR. A parser that has
# drifted from the report grammar reports "no breaks" for the same reason a
# clean release does.
# Release codegen colours stack slots, so this measures the property the
# shipped rkat-rpc actually has: the router harness on 1 MiB worker stacks.
# Debug bloat is caught earlier and cheaper by the in-tree canary
# `rpc_dispatch_path_fits_debug_worker_stack_budget` (4 MiB at opt-level 0).
# Nightly only: a release build of meerkat-rpc's tests is minutes of runner
# time that must not land on the release path.
# The router tests live in the library. Filter at Cargo target selection
# in both phases so nextest never builds unrelated integration binaries.
# The nightly job supplies the MCP fixture separately before this target.
stack-budget-release:
	@echo "$(GREEN)Measuring the RPC dispatch path on 1 MiB release worker stacks...$(NC)"
	$(CARGO) nextest run --release -p meerkat-rpc --all-features --lib --no-run
	@# RUST_MIN_STACK sizes every spawned thread of every process it reaches,
	@# rustc's included (it segfaults at 1 MiB), so build first and only run
	@# the test binaries under the budget.
	RUST_MIN_STACK=1048576 $(CARGO) nextest run --release -p meerkat-rpc --all-features --lib --no-fail-fast -E 'test(/router::tests::/)'

semver-breaks-selftest:
	@echo "$(GREEN)Self-testing the semver-breaks gates...$(NC)"
	@$(PYTHON) scripts/test_check_semver_breaks.py
	@$(PYTHON) scripts/test_semver_changed_crates.py
	@$(PYTHON) scripts/test_meta_semver_baseline.py
	@$(PYTHON) scripts/test_core_semver_baseline.py
	@$(PYTHON) scripts/test_verify_semver_recovery_evidence.py
	@PYTHON=$(PYTHON) scripts/test-semver-baseline.sh
	@PYTHON=$(PYTHON) scripts/test-semver-readiness-workflow-contract.sh

# Full pre-release checklist
release-preflight: release-doctor verify-lock-consistency verify-bazel-locks-strict ci verify-schema-freshness check-rust-release-packaging semver-breaks
	@echo ""
	@echo "$(GREEN)Pre-release checklist:$(NC)"
	@echo "  1. CHANGELOG.md [Unreleased] section populated?"
	@grep -q '## \[Unreleased\]' CHANGELOG.md && echo "     [Unreleased] section exists" || echo "     $(RED)WARNING: no [Unreleased] section$(NC)"
	@if git diff --quiet CHANGELOG.md 2>/dev/null; then \
		echo "  $(YELLOW)   WARNING: CHANGELOG.md has no uncommitted changes$(NC)"; \
	else \
		echo "     CHANGELOG.md has pending changes"; \
	fi
	@echo "  2. All CI checks passed (above)"
	@echo "  3. Schema artifacts are fresh (above)"
	@echo ""
	@echo "$(YELLOW)  4. LEAVE THE NOTES UNDER [Unreleased].$(NC)"
	@echo "     cargo-release invokes scripts/release-hook.sh in the version-bump"
	@echo "     commit. The hook stamps the pending section as"
	@echo "     '## [<next version>] - <YYYY-MM-DD>' and leaves a fresh empty"
	@echo "     '## [Unreleased]' stub above it. Do not stamp it by hand first."
	@echo "     0.8.23 shipped with ~420 lines of notes still titled"
	@echo "     'Unreleased'; the release_semver_gate job now fails the tag"
	@echo "     for exactly that."
	@echo ""
	@echo "$(GREEN)Ready to release. Run:$(NC)"
	@echo "  $(CARGO) release <patch|minor|major>"

# Smoke pre-release checklist.
# Useful for local iteration; skips full feature-matrix expansion.
release-preflight-smoke: release-doctor verify-lock-consistency verify-bazel-locks-strict ci-smoke verify-schema-freshness check-rust-release-packaging
	@echo ""
	@echo "$(GREEN)Pre-release checklist (smoke):$(NC)"
	@echo "  1. CHANGELOG.md [Unreleased] section populated?"
	@grep -q '## \[Unreleased\]' CHANGELOG.md && echo "     [Unreleased] section exists" || echo "     $(RED)WARNING: no [Unreleased] section$(NC)"
	@if git diff --quiet CHANGELOG.md 2>/dev/null; then \
		echo "  $(YELLOW)   WARNING: CHANGELOG.md has no uncommitted changes$(NC)"; \
	else \
		echo "     CHANGELOG.md has pending changes"; \
	fi
	@echo "  2. Core preflight checks passed (smoke)"
	@echo "  3. Schema artifacts are fresh (above)"
	@echo ""
	@echo "$(GREEN)Ready for smoke dry-run. Use release-preflight for full checks.$(NC)"

release-workflow:
	@echo "$(GREEN)Dispatching full release workflow...$(NC)"
	@scripts/release-workflow-dispatch --mode full

release-assets:
	@echo "$(GREEN)Dispatching release asset workflow...$(NC)"
	@scripts/release-workflow-dispatch --mode assets

release-packages:
	@echo "$(GREEN)Dispatching release package workflow...$(NC)"
	@scripts/release-workflow-dispatch --mode packages

release-web-sdk:
	@echo "$(GREEN)Dispatching Web SDK release recovery workflow...$(NC)"
	@scripts/release-workflow-dispatch --mode web-sdk

# Pre-tag prebuild of the release commit already on main (VERSION=vX.Y.Z):
# Start Core, both Meta tiers and the Connect and Forge downloads together.
# Each product verifies its candidates before publication.
release-prebuild:
	@echo "$(GREEN)Dispatching release prebuild workflow...$(NC)"
	@scripts/release-workflow-dispatch --mode prebuild

# Dry-run publish for Python SDK (build + twine check only)
publish-dry-run-python:
	@echo "$(GREEN)Checking Python SDK publish readiness...$(NC)"
	@py="$$(PYTHON='$(PYTHON)' scripts/python-venv '$(SDK_PYTHON_VENV)' 3.11 publish-dry-run-python)" && \
		cd sdks/python && \
		"$$py" -m pip install --upgrade build twine && \
		rm -rf dist *.egg-info && \
		"$$py" -m build && \
		"$$py" -m twine check dist/* && \
		rm -rf dist *.egg-info build

# Dry-run publish for TypeScript SDK (npm --dry-run)
publish-dry-run-typescript:
	@echo "$(GREEN)Checking TypeScript SDK publish readiness...$(NC)"
	@(cd sdks/typescript && \
		npm install --ignore-scripts && \
		npm run build && \
		npm publish --access public --dry-run && \
		rm -rf dist)

# Dry-run publish for Web SDK (npm --dry-run)
publish-dry-run-web:
	@echo "$(GREEN)Checking Web SDK publish readiness...$(NC)"
	@(cd sdks/web && \
		npm install --ignore-scripts && \
		npm publish --access public --dry-run && \
		rm -rf dist)

smoke-sdk-python-artifact:
	@echo "$(GREEN)Running Python SDK artifact smoke test...$(NC)"
	@py="$$(PYTHON='$(PYTHON)' scripts/python-venv '$(SDK_PYTHON_VENV)' 3.11 smoke-sdk-python-artifact)" && \
		cd sdks/python && \
		"$$py" -m pip install --upgrade build twine && \
		rm -rf dist *.egg-info build && \
		"$$py" -m build && \
		"$$py" -m twine check dist/* && \
		VENV_DIR=$$(mktemp -d) && \
		"$$py" -m venv "$$VENV_DIR" && \
		"$$VENV_DIR/bin/python" -m pip install --upgrade pip && \
		"$$VENV_DIR/bin/python" -m pip install dist/*.whl && \
		"$$VENV_DIR/bin/python" -c "from meerkat import CONTRACT_VERSION, MeerkatClient; print(CONTRACT_VERSION); print(MeerkatClient.__name__)" && \
		rm -rf "$$VENV_DIR"

smoke-sdk-typescript-artifact:
	@echo "$(GREEN)Running TypeScript SDK artifact smoke test...$(NC)"
	@(cd sdks/typescript && \
		npm install --ignore-scripts && \
		npm run build && \
		PACKFILE=$$(npm pack | tail -n 1) && \
		SMOKE_DIR=$$(mktemp -d) && \
		cd "$$SMOKE_DIR" && \
		npm init -y >/dev/null 2>&1 && \
		npm install "$$OLDPWD/$$PACKFILE" >/dev/null 2>&1 && \
		node --input-type=module -e "const sdk = await import('@rkat/sdk'); if (!sdk.MeerkatClient || !sdk.CONTRACT_VERSION) throw new Error('missing expected exports');" && \
		rm -rf "$$SMOKE_DIR" "$$OLDPWD/$$PACKFILE")

# Full dry-run release path: all validation + dry-run publish checks (no actual uploads)
release-dry-run: release-preflight
	@echo "$(GREEN)Running full registry dry-run (no uploads)...$(NC)"
	+@$(MAKE) -j4 publish-dry-run publish-dry-run-python publish-dry-run-typescript publish-dry-run-web
	+@$(MAKE) -j2 smoke-sdk-python-artifact smoke-sdk-typescript-artifact

# Smoke dry-run path for local iteration.
release-dry-run-smoke: release-preflight-smoke
	@echo "$(GREEN)Running smoke registry dry-run (no uploads)...$(NC)"
	+@$(MAKE) -j4 publish-dry-run publish-dry-run-python publish-dry-run-typescript publish-dry-run-web
	+@$(MAKE) -j2 smoke-sdk-python-artifact smoke-sdk-typescript-artifact

# Dry-run cargo publish for all publishable crates
publish-dry-run:
	@echo "$(GREEN)Checking publish readiness...$(NC)"; \
	MEERKAT_PUBLISH_DRY_RUN_JOBS=$${MEERKAT_PUBLISH_DRY_RUN_JOBS:-4} scripts/publish-dry-run.sh

# Verify version matches tag (for release validation)
verify-version:
	@echo "$(GREEN)Verifying version...$(NC)"
	@VERSION=$$($(CARGO) metadata --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "meerkat") | .version'); \
	TAG=$$(git describe --tags --exact-match --match 'v[0-9]*' 2>/dev/null | sed 's/^v//'); \
	if [ -z "$$TAG" ]; then \
		echo "$(YELLOW)No tag found on current commit$(NC)"; \
	elif [ "$$VERSION" != "$$TAG" ]; then \
		echo "$(RED)Version mismatch: Cargo.toml has $$VERSION but tag is $$TAG$(NC)"; \
		exit 1; \
	else \
		echo "$(GREEN)Version $$VERSION matches tag$(NC)"; \
	fi

# Help target
help:
	@echo "Available targets:"
	@echo "  $(YELLOW)Cargo is the default backend. Set MEERKAT_BUILDBUDDY=1 to route supported local lanes through BuildBuddy.$(NC)"
	@echo "  $(GREEN)build$(NC)         - Build the project (debug)"
	@echo "  $(GREEN)install-build-deps$(NC) - Install the pinned Rust toolchain for local builds"
	@echo "  $(GREEN)release$(NC)       - Build optimized release version"
	@echo "  $(GREEN)test$(NC)          - Run fast tests (unit + integration-fast)"
	@echo "  $(GREEN)test-unit$(NC)     - Run unit tests only"
	@echo "  $(GREEN)test-int$(NC)      - Run integration-fast tests only"
	@echo "  $(GREEN)e2e-fast$(NC)      - Run deterministic end-to-end lane"
	@echo "  $(GREEN)e2e-build$(NC)     - Run build-composition e2e lane (ignored)"
	@echo "  $(GREEN)e2e-system$(NC)    - Run real-binary / real-local-resource lane"
	@echo "  $(GREEN)e2e-live$(NC)      - Run targeted live-provider lane (ignored)"
	@echo "  $(GREEN)e2e-copilot-live$(NC)- Run local GitHub Copilot account suite (requires login)"
	@echo "  $(GREEN)e2e-smoke$(NC)     - Run kitchen-sink live smoke lane (ignored)"
	@echo "                  Select with TEST=..., SCENARIO=..., or SUITE=...; set MEERKAT_E2E_EXECUTION_MODE=prebuilt for materialized artifacts"
	@echo "  $(GREEN)e2e-auth$(NC)      - Run release-grade auth smoke lane (ignored)"
	@echo "  $(GREEN)test-int-real$(NC) - Legacy alias for e2e-system"
	@echo "  $(GREEN)test-e2e$(NC)      - Legacy alias for e2e-live + e2e-smoke"
	@echo "  $(GREEN)test-all$(NC)      - Run all-feature fast suite"
	@echo "  $(GREEN)test-doc$(NC)      - Run the doctests of Core's library crates in the workspace (default features)"
	@echo "  $(GREEN)test-sdk-python$(NC)- Run Python SDK test suite"
	@echo "  $(GREEN)test-sdk-typescript$(NC)- Run TypeScript SDK test suite"
	@echo "  $(GREEN)test-sdk-suites$(NC)- Run both SDK suites"
	@echo "  $(GREEN)test-surface-modularity$(NC) - Minimal surface build + binary smoke checks"
	@echo "  $(GREEN)lint$(NC)          - Run clippy linter"
	@echo "  $(GREEN)lint-feature-matrix$(NC)- Run clippy across key feature combinations"
	@echo "  $(GREEN)fmt$(NC)           - Fix code formatting"
	@echo "  $(GREEN)fmt-check$(NC)     - Check code formatting"
	@echo "  $(GREEN)workflow-lint$(NC) - Lint the GitHub Actions workflow files with the pinned actionlint"
	@echo "  $(GREEN)audit$(NC)         - Run security audit (cargo-deny)"
	@echo "  $(GREEN)rust-lane-doctor$(NC)- Check Rust lane isolation and filtered test lanes"
	@echo "  $(GREEN)buildbuddy-install$(NC)- Install pinned optional BuildBuddy CLI"
	@echo "  $(GREEN)buildbuddy-generate$(NC)- Regenerate optional Bazel BUILD files"
	@echo "  $(GREEN)buildbuddy-lock-update$(NC)- Refresh Bazel module lockfile"
	@echo "  $(GREEN)buildbuddy-generate-check$(NC)- Check optional Bazel BUILD freshness"
	@echo "  $(GREEN)buildbuddy-doctor$(NC)- Check optional BuildBuddy setup"
	@echo "  $(GREEN)buildbuddy-build$(NC)- Build workspace with BuildBuddy"
	@echo "  $(GREEN)buildbuddy-check$(NC)- Check/build workspace with BuildBuddy"
	@echo "  $(GREEN)buildbuddy-clippy$(NC)- Run BuildBuddy clippy"
	@echo "  $(GREEN)buildbuddy-test$(NC)- Run BuildBuddy unit + integration-fast lanes"
	@echo "  $(GREEN)buildbuddy-test-unit$(NC)- Run BuildBuddy unit tests"
	@echo "  $(GREEN)buildbuddy-test-int$(NC)- Run BuildBuddy integration-fast tests"
	@echo "  $(GREEN)buildbuddy-e2e-fast$(NC)- Run BuildBuddy e2e-fast lane"
	@echo "  $(GREEN)buildbuddy-e2e-system$(NC)- Run BuildBuddy e2e-system lane"
	@echo "  $(GREEN)buildbuddy-e2e-live$(NC)- Run BuildBuddy e2e-live lane (requires provider keys)"
	@echo "  $(GREEN)buildbuddy-e2e-smoke$(NC)- Build BuildBuddy e2e-smoke foundation"
	@echo "  $(GREEN)buildbuddy-e2e-smoke-turbo-s$(NC)- Run sharded BuildBuddy e2e-smoke lane"
	@echo "  $(GREEN)buildbuddy-e2e-auth$(NC)- Run BuildBuddy e2e-auth lane"
	@echo "  $(GREEN)buildbuddy-agent-gate$(NC)- Run BuildBuddy gate for changed agent files (AGENT_GATE_ARGS=...)"
	@echo "  $(GREEN)buildbuddy-ci-dispatch$(NC)- Dispatch optional BuildBuddy CI mode (BUILDBUDDY_CI_ARGS=...)"
	@echo "  $(GREEN)buildbuddy-fast$(NC)- Run optional BuildBuddy fast test lane"
	@echo "  $(GREEN)buildbuddy-benchmark$(NC)- Compare Cargo and BuildBuddy fast lanes"
	@echo "  $(GREEN)buildbuddy-ci$(NC) - Run optional BuildBuddy workspace CI gate"
	@echo "  $(GREEN)buildbuddy-ci-warm$(NC) - Run warmed BuildBuddy workspace CI gate"
	@echo "  $(GREEN)buildbuddy-ci-full$(NC) - Run full optional BuildBuddy CI gate"
	@echo "  $(GREEN)buildbuddy-ci-full-warm$(NC) - Run warmed full BuildBuddy CI gate"
	@echo "  $(GREEN)ci$(NC)            - Run full CI pipeline"
	@echo "  $(GREEN)check$(NC)         - Quick compilation check"
	@echo "  $(GREEN)doc$(NC)           - Generate documentation"
	@echo "  $(GREEN)docs-check$(NC)    - Validate Mintlify docs navigation and links"
	@echo "  $(GREEN)docs-sync-meta$(NC) - Refresh docs.rkat.ai's Meta mirror from a clean meta/docs"
	@echo "  $(GREEN)coverage$(NC)      - Generate test coverage report"
	@echo "  $(GREEN)clean$(NC)         - Remove build artifacts"
	@echo "  $(GREEN)install-hooks$(NC) - Install git hooks"
	@echo "  $(GREEN)ci-smoke$(NC)       - Run CI smoke pipeline (no full feature matrices)"
	@echo "  $(GREEN)machine-verify$(NC)- Verify machine/composition authority artifacts"
	@echo "  $(GREEN)machine-check-drift$(NC)- Check generated authority artifacts for drift"
	@echo "  $(GREEN)runtime-authority-bypass$(NC)- Audit runtime queue/stage capability bypasses"
	@echo "  $(GREEN)rmat-audit$(NC)    - Run RMAT + ownership-ledger audit gates (strict mode)"
	@echo "  $(GREEN)verify-version$(NC)- Verify Cargo.toml version matches git tag"
	@echo ""
	@echo "Release targets:"
	@echo "  $(GREEN)verify-version-parity$(NC) - Check Rust/Python/TS version + contract parity"
	@echo "  $(GREEN)verify-schema-freshness$(NC)- Check committed schemas match Rust source"
	@echo "  $(GREEN)verify-rpc-surface-alignment$(NC)- Check router/catalog/docs method parity"
	@echo "  $(GREEN)verify-sdk-wrapper-freshness$(NC)- Check SDK wrapper coverage for catalog methods"
	@echo "  $(GREEN)verify-sdk-event-inventory$(NC)- Check generated SDK event inventories cover schema event types"
	@echo "  $(GREEN)verify-machine-poster-coverage$(NC)- Check posters cover every canonical machine and advertise only canonical states/triggers"
	@echo "  $(GREEN)path-classifier-selftest$(NC)- Check the shell path classifiers still route gate inputs"
	@echo "  $(GREEN)tlc-lane-selftest$(NC)      - Check the TLC lane's parts over a stand-in tlc"
	@echo "  $(GREEN)reasoning-effort-receipt$(NC)- Write the reasoning effort execution receipt from recorded leg results (RESULTS=, OUT=; CHECK=1 judges it)"
	@echo "  $(GREEN)check-rust-release-config$(NC)- Verify release Rust crate list and binary metadata"
	@echo "  $(GREEN)check-crate-license-files$(NC)- Verify every release crate packages exactly the license texts its license field names"
	@echo "  $(GREEN)verify-lock-consistency$(NC)- Verify Cargo.lock resolves under --locked (merge danglers)"
	@echo "  $(GREEN)verify-bazel-locks$(NC)    - Verify generated BUILD files + MODULE.bazel.lock freshness"
	@echo "  $(GREEN)verify-bazel-locks-strict$(NC)- Same, with the bb lockfile check required"
	@echo "  $(GREEN)verify-bazel-release-features$(NC)- Verify Bazel release builds exclude test-only features"
	@echo "  $(GREEN)check-rust-release-packaging$(NC)- Verify release Rust crates package cleanly"
	@echo "  $(GREEN)bump-sdk-versions$(NC)     - Bump Python + TS versions to match Cargo"
	@echo "  $(GREEN)regen-schemas$(NC)         - Re-emit schemas + run SDK codegen"
	@echo "  $(GREEN)release-doctor$(NC)        - Check release GitHub/npm/BuildBuddy settings"
	@echo "  $(GREEN)release-preflight$(NC)     - Full pre-release checklist (CI + freshness)"
	@echo "  $(GREEN)release-preflight-smoke$(NC)- Smoke pre-release checklist"
	@echo "  $(GREEN)release-workflow$(NC)      - Dispatch full release workflow (VERSION=vX.Y.Z; MEERKAT_BUILDBUDDY=1 selects BB)"
	@echo "  $(GREEN)release-assets$(NC)        - Dispatch binary asset release/recovery workflow"
	@echo "  $(GREEN)release-packages$(NC)      - Dispatch registry package release/recovery workflow"
	@echo "  $(GREEN)release-web-sdk$(NC)       - Dispatch Web SDK package recovery workflow"
	@echo "  $(GREEN)release-prebuild$(NC)      - Prebuild Core, Meta, Connect and Forge together on main"
	@echo "  $(GREEN)publish-dry-run$(NC)       - Dry-run cargo publish for all crates"
	@echo "  $(GREEN)publish-dry-run-python$(NC) - Dry-run Python SDK publish check (build + twine check)"
	@echo "  $(GREEN)publish-dry-run-typescript$(NC)- Dry-run TypeScript SDK publish check (npm publish --dry-run)"
	@echo "  $(GREEN)smoke-sdk-python-artifact$(NC)- Build + install Python wheel smoke test"
	@echo "  $(GREEN)smoke-sdk-typescript-artifact$(NC)- Pack + install npm tarball smoke test"
	@echo "  $(GREEN)release-dry-run$(NC)       - Full preflight + dry-run registry checks (no uploads)"
	@echo "  $(GREEN)release-dry-run-smoke$(NC)  - Smoke preflight + registry dry-run checks (no uploads)"
	@echo "  $(GREEN)help$(NC)          - Show this help message"
