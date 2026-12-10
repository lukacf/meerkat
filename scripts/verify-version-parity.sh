#!/usr/bin/env bash
# Verify version parity across Rust workspace, Python SDK, TypeScript SDK,
# Web SDK, contract version, and generated schema artifacts, and that no
# in-repo product pins another below its version in this tree.
#
# Exit 0 if everything is in sync, exit 1 with diagnostics on any mismatch.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CARGO="${CARGO:-$ROOT/scripts/repo-cargo}"
FAIL=0

red()    { printf '\033[0;31m%s\033[0m\n' "$*"; }
green()  { printf '\033[0;32m%s\033[0m\n' "$*"; }
yellow() { printf '\033[0;33m%s\033[0m\n' "$*"; }

# ── 1. Package version parity ──────────────────────────────────────────────

CARGO_VER=$("$CARGO" metadata --manifest-path "$ROOT/Cargo.toml" \
    --no-deps --format-version 1 \
    | jq -r '.packages[] | select(.name == "meerkat") | .version')

PY_VER=$(python3 -c "
import pathlib
try:
    import tomllib  # py311+
except ModuleNotFoundError:
    import tomli as tomllib  # py310 fallback
d = tomllib.loads(pathlib.Path('$ROOT/sdks/python/pyproject.toml').read_text())
print(d['project']['version'])
")

TS_VER=$(node -p "require('$ROOT/sdks/typescript/package.json').version")

WEB_VER=""
if [ -f "$ROOT/sdks/web/package.json" ]; then
    WEB_VER=$(node -p "require('$ROOT/sdks/web/package.json').version")
fi

echo "Package versions:"
echo "  Cargo (meerkat):  $CARGO_VER"
echo "  Python SDK:       $PY_VER"
echo "  TypeScript SDK:   $TS_VER"
echo "  Web SDK:          ${WEB_VER:-<missing>}"

PKG_OK=true
if [ "$CARGO_VER" != "$PY_VER" ]; then
    red "FAIL: Python SDK version mismatch ($PY_VER != $CARGO_VER)"
    PKG_OK=false
    FAIL=1
fi
if [ "$CARGO_VER" != "$TS_VER" ]; then
    red "FAIL: TypeScript SDK version mismatch ($TS_VER != $CARGO_VER)"
    PKG_OK=false
    FAIL=1
fi
if [ -n "$WEB_VER" ] && [ "$CARGO_VER" != "$WEB_VER" ]; then
    red "FAIL: Web SDK version mismatch ($WEB_VER != $CARGO_VER)"
    PKG_OK=false
    FAIL=1
fi
if $PKG_OK; then
    green "  Package versions: OK"
fi

# ── 2. Contract version parity ─────────────────────────────────────────────
# Source of truth: ContractVersion::CURRENT in crates/meerkat-contracts/src/version.rs

RUST_CONTRACT=$(sed -n '/pub const CURRENT/,/};/{
    s/.*major: \([0-9]*\).*/\1/p
    s/.*minor: \([0-9]*\).*/\1/p
    s/.*patch: \([0-9]*\).*/\1/p
}' "$ROOT/crates/meerkat-contracts/src/version.rs" | paste -sd. -)
RUST_CONTRACT_PRE=$(sed -n 's/.*pub const PRERELEASE: Option<&'\''static str> = Some("\([^"]*\)").*/\1/p' \
    "$ROOT/crates/meerkat-contracts/src/version.rs")
if [ -n "$RUST_CONTRACT_PRE" ]; then
    RUST_CONTRACT="${RUST_CONTRACT}-${RUST_CONTRACT_PRE}"
fi

ARTIFACT_CONTRACT=""
if [ -f "$ROOT/artifacts/schemas/version.json" ]; then
    ARTIFACT_CONTRACT=$(jq -r '.contract_version' "$ROOT/artifacts/schemas/version.json")
fi

PY_CONTRACT=$(sed -n 's/^CONTRACT_VERSION = "\(.*\)"/\1/p' \
    "$ROOT/sdks/python/meerkat/generated/types.py" 2>/dev/null || echo "")

TS_CONTRACT=$(sed -n 's/^export const CONTRACT_VERSION = "\(.*\)";/\1/p' \
    "$ROOT/sdks/typescript/src/generated/types.ts" 2>/dev/null || echo "")

echo ""
echo "Contract versions:"
echo "  Rust (version.rs):          $RUST_CONTRACT"
echo "  Artifact (version.json):    ${ARTIFACT_CONTRACT:-<missing>}"
echo "  Python SDK (generated):     ${PY_CONTRACT:-<missing>}"
echo "  TypeScript SDK (generated): ${TS_CONTRACT:-<missing>}"

CONTRACT_OK=true
if [ -n "$ARTIFACT_CONTRACT" ] && [ "$RUST_CONTRACT" != "$ARTIFACT_CONTRACT" ]; then
    red "FAIL: artifacts/schemas/version.json is stale (run: ./scripts/repo-cargo run -p meerkat-contracts --features schema --bin emit-schemas)"
    CONTRACT_OK=false
    FAIL=1
fi
if [ -n "$PY_CONTRACT" ] && [ "$RUST_CONTRACT" != "$PY_CONTRACT" ]; then
    red "FAIL: Python SDK CONTRACT_VERSION is stale (run: python3 tools/sdk-codegen/generate.py)"
    CONTRACT_OK=false
    FAIL=1
fi
if [ -n "$TS_CONTRACT" ] && [ "$RUST_CONTRACT" != "$TS_CONTRACT" ]; then
    red "FAIL: TypeScript SDK CONTRACT_VERSION is stale (run: python3 tools/sdk-codegen/generate.py)"
    CONTRACT_OK=false
    FAIL=1
fi
if [ "$RUST_CONTRACT" != "$CARGO_VER" ]; then
    red "FAIL: contract version ($RUST_CONTRACT) != package version ($CARGO_VER)"
    red "  Run: scripts/release-hook.sh or manually update crates/meerkat-contracts/src/version.rs"
    CONTRACT_OK=false
    FAIL=1
fi
if $CONTRACT_OK; then
    green "  Contract versions: OK"
fi

# ── 3. Internal crate dep versions ─────────────────────────────────────────
# All internal deps in workspace Cargo.toml must require exactly
# workspace.package.version (`=X.Y.Z`): 0.x patch releases may break API, so a
# published crate must resolve exactly the sibling crates it shipped with.
# scripts/check_rust_release_packaging.py holds every packaged requirement to
# the same rule.

# The other products (ci/products.json: meta/, connect/) are workspace members
# on version lines of their own; their entries and crates are their own
# product's parity checks, not Core's.
PRODUCT_ROOTS=$(jq -r '.products[] | select(.root != "") | .root' "$ROOT/ci/products.json")
is_product_path() {
    local path="$1" product_root
    for product_root in $PRODUCT_ROOTS; do
        case "$path" in "$product_root"/*|"$ROOT/$product_root"/*) return 0 ;; esac
    done
    return 1
}

echo ""
echo "Internal dependency versions:"
INTERNAL_OK=true
while IFS= read -r line; do
    dep_path=$(echo "$line" | sed -n 's/.*path = "\([^"]*\)".*/\1/p')
    if [ -n "$dep_path" ] && is_product_path "$dep_path"; then
        continue
    fi
    # Extract: crate-name = { version = "=X.Y.Z", ... }
    dep_name=$(echo "$line" | sed 's/ *=.*//')
    dep_ver=$(echo "$line" | sed -n 's/.*version = "\([^"]*\)".*/\1/p')
    if [ -n "$dep_ver" ] && [ "$dep_ver" != "=$CARGO_VER" ]; then
        red "  FAIL: $dep_name has version \"$dep_ver\", expected \"=$CARGO_VER\""
        INTERNAL_OK=false
        FAIL=1
    fi
done < <(grep -E '^meerkat' "$ROOT/Cargo.toml" | grep 'version = ')

if $INTERNAL_OK; then
    green "  Internal deps: OK"
fi

# ── 4. Per-crate package version inheritance ───────────────────────────────
# Every workspace member crate must inherit the workspace version via
# `version.workspace = true` rather than hardcoding a literal version string.
# A hardcoded literal (even one that currently matches) is a second source of
# truth that silently drifts on the next bump. `cargo metadata --no-deps` only
# lists THIS workspace's members, so standalone example workspaces are excluded.

echo ""
echo "Per-crate package version inheritance:"
PER_CRATE_OK=true
while IFS= read -r manifest; do
    if is_product_path "$manifest"; then
        continue
    fi
    if grep -qE '^version[[:space:]]*=[[:space:]]*"' "$manifest"; then
        ver=$(grep -E '^version[[:space:]]*=[[:space:]]*"' "$manifest" \
            | sed -n 's/.*"\([^"]*\)".*/\1/p')
        crate=$(basename "$(dirname "$manifest")")
        red "  FAIL: $crate/Cargo.toml hardcodes version = \"$ver\" (use version.workspace = true)"
        PER_CRATE_OK=false
        FAIL=1
    fi
done < <("$CARGO" metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 \
    | jq -r '.packages[].manifest_path')

if $PER_CRATE_OK; then
    green "  Per-crate versions: OK"
fi

# ── 5. WASM runtime EXPECTED_VERSION ───────────────────────────────────────
# `sdks/web/src/runtime.ts` hardcodes EXPECTED_VERSION and THROWS on a WASM
# runtime version mismatch at init. It is written by bump-sdk-versions.sh but
# was previously ungated, so it could silently drift if the bump step was
# skipped. Bind it to the workspace version here (the gate that runs in CI).

echo ""
echo "WASM runtime EXPECTED_VERSION:"
RUNTIME_TS="$ROOT/sdks/web/src/runtime.ts"
if [ -f "$RUNTIME_TS" ]; then
    EXPECTED_VERSION=$(grep -E "const EXPECTED_VERSION" "$RUNTIME_TS" \
        | sed -n "s/.*'\([^']*\)'.*/\1/p")
    echo "  runtime.ts EXPECTED_VERSION:  ${EXPECTED_VERSION:-<missing>}"
    echo "  workspace version:            $CARGO_VER"
    if [ "$EXPECTED_VERSION" != "$CARGO_VER" ]; then
        red "FAIL: web SDK runtime.ts EXPECTED_VERSION ($EXPECTED_VERSION) != workspace version ($CARGO_VER)"
        red "  Run: scripts/bump-sdk-versions.sh"
        FAIL=1
    else
        green "  WASM EXPECTED_VERSION: OK"
    fi
fi

# ── 6. Bazel package-version metadata ──────────────────────────────────────
# Generated `BUILD.bazel` files hardcode `CARGO_PKG_VERSION` in rust_* targets'
# rustc_env (Bazel does not read it from Cargo.toml the way `cargo` does).
# Bind every occurrence in the repository to the workspace version here.

echo ""
echo "Bazel CARGO_PKG_VERSION metadata:"
BAZEL_BUILDS=$(
    find "$ROOT" \
        \( -path "$ROOT/.git" \
        -o -path "$ROOT/target" \
        -o -path "$ROOT/.claude/worktrees" \
        -o -path "$ROOT/.codex/worktrees" \) -prune \
        -o -type f -name BUILD.bazel \
        -exec grep -l '"CARGO_PKG_VERSION":' {} + |
        sort
)
BAZEL_OK=true
if [ -z "$BAZEL_BUILDS" ]; then
    red "FAIL: no BUILD.bazel files contain CARGO_PKG_VERSION"
    BAZEL_OK=false
    FAIL=1
else
    while IFS= read -r bazel_build; do
        bazel_versions=$(grep -E '"CARGO_PKG_VERSION":' "$bazel_build" \
            | sed -n 's/.*"CARGO_PKG_VERSION": *"\([^"]*\)".*/\1/p' | sort -u)
        if [ -z "$bazel_versions" ]; then
            red "FAIL: ${bazel_build#"$ROOT"/} has no parseable CARGO_PKG_VERSION entries"
            BAZEL_OK=false
            FAIL=1
            continue
        fi
        while IFS= read -r bazel_ver; do
            [ -n "$bazel_ver" ] || continue
            if [ "$bazel_ver" != "$CARGO_VER" ]; then
                red "FAIL: ${bazel_build#"$ROOT"/} CARGO_PKG_VERSION ($bazel_ver) != workspace version ($CARGO_VER)"
                BAZEL_OK=false
                FAIL=1
            fi
        done <<EOF
$bazel_versions
EOF
    done <<EOF
$BAZEL_BUILDS
EOF
fi
if $BAZEL_OK; then
    bazel_count=$(printf '%s\n' "$BAZEL_BUILDS" | wc -l | tr -d ' ')
    green "  Bazel CARGO_PKG_VERSION: OK across $bazel_count files"
fi

# ── 7. Docs version projections ────────────────────────────────────────────
# Public docs carry version strings only as stamped projections (rewritten by
# scripts/stamp-docs-contract-version.sh in the release hook). Fail closed on
# any hand-maintained drift so docs cannot publish a stale contract version.

echo ""
echo "Docs version projections:"
if "$ROOT/scripts/stamp-docs-contract-version.sh" --check "$CARGO_VER"; then
    green "  Docs version projections: OK"
else
    red "FAIL: docs version projections are stale"
    red "  Run: ./scripts/stamp-docs-contract-version.sh"
    FAIL=1
fi

# ── 8. In-repo product pins ────────────────────────────────────────────────
# Every product of this repository (Core, Meta, Connect, Forge and the SDKs)
# consumes the others at the version this tree builds: in development and CI
# the build of the same commit, in a release the same release's artifacts.
# A pin of an in-repo package anywhere in the tree (manifests, locks,
# requirements, release inputs, documented install commands, version
# constants) is a same-commit reference or names that package's version here;
# ci/inrepo-version-pins.json allows upgrade fixtures and recorded history,
# each with its reason. The sections above check Core's own projections;
# this one covers the products' pins on each other, meta/ and connect/
# included.

echo ""
echo "In-repo product pins:"
if python3 "$ROOT/scripts/check_inrepo_version_pins.py" --root "$ROOT"; then
    green "  In-repo product pins: OK"
else
    red "FAIL: an in-repo package is pinned below its version in this tree"
    red "  Run: python3 scripts/check_inrepo_version_pins.py --write (moves the plain-text pins of dependency manifests)"
    red "  A published release input moves only by a refresh from a published release, never by --write."
    FAIL=1
fi

# ── 9. SDK gate of the reasoning effort option ─────────────────────────────
# The Python and TypeScript SDKs send `reasoning_effort` only to a server
# whose contract is at least the release that carries the option, and each
# names that release in one constant. Both must name the version of the
# CHANGELOG section that holds the option's Added entry: the next patch
# release while the entry is under Unreleased, so a release cut that leaves
# the entry there turns this red until the constants move.

echo ""
echo "Reasoning effort SDK gate:"
if python3 "$ROOT/scripts/check_reasoning_effort_gate.py" --root "$ROOT"; then
    green "  Reasoning effort SDK gate: OK"
else
    red "FAIL: an SDK's reasoning effort gate does not name the option's release"
    red "  Move _REASONING_EFFORT_MIN_CONTRACT (sdks/python/meerkat/client.py) and"
    red "  REASONING_EFFORT_MIN_CONTRACT (sdks/typescript/src/client.ts) to the expected version"
    FAIL=1
fi

# ── Summary ─────────────────────────────────────────────────────────────────

echo ""
if [ $FAIL -ne 0 ]; then
    red "Version parity check FAILED"
    exit 1
else
    green "All version parity checks passed"
fi
