#!/usr/bin/env bash
# Pre-release hook for cargo-release.
#
# Called with the new version as $1. Performs:
#   1. Bump SDK, contract, and documentation versions, and move the other
#      products' pins on Core's packages to the new version
#   2. Stamp the pending CHANGELOG section for the release
#   3. Re-emit schemas, run SDK codegen, and refresh build metadata
#   4. Verify generated surfaces and stage the release commit
#
# cargo-release calls this from each crate directory (with shared-version,
# it runs once per crate). We cd to the workspace root and use a sentinel
# file to ensure the work only happens once.

set -euo pipefail
# Bash >= 4.4 (see scripts/lib/require-bash.sh).
. "$(dirname "${BASH_SOURCE[0]}")/lib/require-bash.sh"

VERSION="${1:?Usage: release-hook.sh <version>}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CARGO="${CARGO:-$ROOT/scripts/repo-cargo}"

case "${DRY_RUN:-}" in
    1|true|TRUE|yes|YES|on|ON)
        echo "==> Release hook: dry run detected; skipping mutating SDK/schema sync"
        exit 0
        ;;
esac

# cargo-release invokes this hook from individual crate directories. Resolve
# caller-provided relative interpreter paths and all later outputs from the
# workspace root.
cd "$ROOT"

# Keep the release path on the same Python floor as the SDK/codegen targets.
# macOS can place an older system `python3` ahead of Homebrew in PATH, so prefer
# the supported python3.11 interpreter unless the caller selected one explicitly.
PYTHON="$("$ROOT/scripts/require-python" 3.10 "release hook")" || exit 1

# cargo-release runs this hook per-crate. Only execute once.
SENTINEL="$ROOT/.release-hook-done"
if [[ -f "$SENTINEL" ]] && [[ "$(cat "$SENTINEL")" == "$VERSION" ]]; then
    exit 0
fi

echo "==> Release hook: syncing SDK versions to $VERSION"

# 1. Bump SDK package versions
"$ROOT/scripts/bump-sdk-versions.sh" "$VERSION"

# 1b. Stamp docs version projections (gated by verify-version-parity.sh)
"$ROOT/scripts/stamp-docs-contract-version.sh" "$VERSION"

# 1c. Stamp the pending CHANGELOG section (gated by scripts/check_semver_breaks.py).
# Must happen HERE and not by hand: the gate requires the section a release is
# declared in to name the version being released, so stamping before the bump
# fails ("declared against a different version") and stamping after the tag
# publishes notes titled "Unreleased". This hook is the only point where the
# stamp and the version bump are the same commit. Runs early so a release with
# missing notes aborts before the expensive schema/codegen work.
echo "==> Stamping CHANGELOG.md for $VERSION"
"$PYTHON" "$ROOT/scripts/stamp-changelog-release.py" "$ROOT/CHANGELOG.md" "$VERSION"

# 1d. Move the in-repo pins on the bumped packages. Every product consumes the
# others at the version this tree builds, so each plain-text pin of a
# dependency manifest on a Core package (Connect's TypeScript SDK accepts
# @rkat/sdk from this release) moves in this same commit. The check fails here
# on a pin it cannot move; verify-version-parity.sh below runs it again.
echo "==> Moving in-repo pins on Core's packages to $VERSION"
PIN_REPORT="$("$PYTHON" "$ROOT/scripts/check_inrepo_version_pins.py" --root "$ROOT" --write)"
printf '%s\n' "$PIN_REPORT"
mapfile -t MOVED_PIN_FILES < <(printf '%s\n' "$PIN_REPORT" | sed -n 's/^moved in-repo pins in //p')

# 2. Bump ContractVersion::CURRENT in version.rs to match package version
VERSION_RS="$ROOT/crates/meerkat-contracts/src/version.rs"
V_CORE="${VERSION%%-*}"
V_PRE=""
if [[ "$VERSION" == *-* ]]; then
    V_PRE="${VERSION#*-}"
fi
IFS='.' read -r V_MAJOR V_MINOR V_PATCH <<< "$V_CORE"
# Replace only the CURRENT const block (lines between "pub const CURRENT" and "};")
# Use temp file for portability (BSD sed -i '' vs GNU sed -i differ)
sed "/pub const CURRENT/,/};/{
    s/major: [0-9]*/major: $V_MAJOR/
    s/minor: [0-9]*/minor: $V_MINOR/
    s/patch: [0-9]*/patch: $V_PATCH/
}" "$VERSION_RS" > "${VERSION_RS}.tmp" && mv "${VERSION_RS}.tmp" "$VERSION_RS"
VERSION_PRERELEASE="$V_PRE" "$PYTHON" - "$VERSION_RS" <<'PY'
from pathlib import Path
import os
import re
import sys

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
pre = os.environ["VERSION_PRERELEASE"]
replacement = (
    f'pub const PRERELEASE: Option<&\'static str> = Some("{pre}");'
    if pre
    else "pub const PRERELEASE: Option<&'static str> = None;"
)
text = re.sub(
    r"pub const PRERELEASE: Option<&'static str> = .*;",
    replacement,
    text,
    count=1,
)
path.write_text(text, encoding="utf-8")
PY
echo "  Updated ContractVersion::CURRENT to $VERSION"

# 3. Regenerate schemas + SDK types
echo "==> Emitting schemas..."
"$CARGO" run -p meerkat-contracts --features schema --bin emit-schemas
"$CARGO" run -p meerkat-files --example emit-file-schemas

echo "==> Running SDK codegen..."
"$PYTHON" "$ROOT/tools/sdk-codegen/generate.py"

echo "==> Refreshing standalone example locks..."
CARGO="$CARGO" "$PYTHON" "$ROOT/scripts/example-locks.py" refresh --stage --root "$ROOT"

echo "==> Regenerating BuildBuddy BUILD files..."
make buildbuddy-generate

echo "==> Refreshing Bazel module lockfile..."
make buildbuddy-lock-update

# 3. Verify everything is in sync
echo "==> Verifying version parity..."
"$PYTHON" "$ROOT/scripts/sync_connect_forge_versions.py" --check "$VERSION"
"$PYTHON" "$ROOT/connect/scripts/render-docs-mirror.py" --check
"$ROOT/scripts/verify-version-parity.sh"

echo "==> Verifying RPC surface alignment..."
"$ROOT/scripts/verify-rpc-surface-alignment.sh"

echo "==> Verifying SDK wrapper freshness..."
"$ROOT/scripts/verify-sdk-wrapper-freshness.sh"

# 4. Stage SDK and artifact files for the release commit
git add \
    "$ROOT/Cargo.lock" \
    "$ROOT"/connect/crates/*/Cargo.toml \
    "$ROOT/connect/sdk/python/pyproject.toml" \
    "$ROOT/connect/sdk/typescript/package.json" \
    "$ROOT/connect/sdk/typescript/package-lock.json" \
    "$ROOT/meta/installer/pyproject.toml" \
    "$ROOT/README.md" \
    "$ROOT/CHANGELOG.md" \
    "$ROOT/.claude/skills/meerkat-platform/SKILL.md" \
    "$ROOT/docs/" \
    "$ROOT/MODULE.bazel.lock" \
    "$ROOT/crates/meerkat-contracts/src/version.rs" \
    "$ROOT/sdks/python/pyproject.toml" \
    "$ROOT/sdks/typescript/package.json" \
    "$ROOT/sdks/web/package.json" \
    "$ROOT/sdks/web/src/runtime.ts" \
    "$ROOT/sdks/web/src/generated/" \
    "$ROOT/sdks/python/meerkat/generated/" \
    "$ROOT/sdks/typescript/src/generated/" \
    "$ROOT/artifacts/schemas/"
git ls-files -z '*BUILD.bazel' | xargs -0 git add --
# The manifests whose in-repo pins step 1d moved (another product's files).
if [[ ${#MOVED_PIN_FILES[@]} -gt 0 ]]; then
    git add -- "${MOVED_PIN_FILES[@]/#/$ROOT/}"
fi

# 5. Mark as done for this version
echo "$VERSION" > "$SENTINEL"

echo "==> Release hook complete"
