#!/usr/bin/env bash
# Generates [patch.crates-io] config for dry-run and CI publishing.
#
# The crate set is DERIVED from scripts/release-rust-crates.sh (which
# check_rust_release_packaging.py already gates against the publishable
# workspace members) and the directory for each crate is read from the
# manifests themselves. A hand-maintained copy of the crate list used to live
# here, so adding one workspace member silently produced a patch config missing
# that crate and the omission only surfaced during package verification.
#
# Usage: generate-patch-config.sh [ROOT_DIR] [EXCLUDE_CRATE]
#
# EXCLUDE_CRATE: omit this crate from the patch list (avoids lockfile
# collision when cargo publish verifies the package being published).
#
# MEERKAT_RELEASE_CRATE_LIST names the product's crate list script (default
# scripts/release-rust-crates.sh, Core's). A product's patch covers only its
# own crates, so its other dependencies (Core, for Meta) resolve from
# crates.io at the versions it declares, as its published-floor check proved.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="${1:-$(cd "${SCRIPT_DIR}/.." && pwd)}"
EXCLUDE="${2:-}"
CRATE_LIST="${MEERKAT_RELEASE_CRATE_LIST:-${SCRIPT_DIR}/release-rust-crates.sh}"

# The publisher requests a config per crate. Read the manifests in one awk
# process, then read the canonical list on stdin in the product's own order.
# Keep the first package match in glob order, ignoring bin target names.
manifests=()
for manifest in "${ROOT}"/*/Cargo.toml "${ROOT}"/crates/*/Cargo.toml "${ROOT}"/tests/integration/Cargo.toml "${ROOT}"/tests/fixtures/*/Cargo.toml \
    "${ROOT}"/meta/crates/*/Cargo.toml "${ROOT}"/connect/crates/*/Cargo.toml; do
  [[ -f "$manifest" ]] && manifests+=("$manifest")
done
manifests+=(-)

"$CRATE_LIST" | awk -v root="$ROOT" -v exclude="$EXCLUDE" '
  BEGIN { print "[patch.crates-io]" }
  FILENAME == "-" {
    if ($0 == "") next
    if (!($0 in dirs)) {
      printf "generate-patch-config.sh: no workspace directory under %s declares package \047%s\047\n", root, $0 > "/dev/stderr"
      print "Release crate list and workspace members disagree; run: make check-rust-release-config" > "/dev/stderr"
      exit 1
    }
    if ($0 != exclude) printf "%s = { path = \"%s\" }\n", $0, dirs[$0]
    next
  }
  FNR == 1 { in_package = found = 0 }
  /^[[:space:]]*\[/ { in_package = ($0 ~ /^[[:space:]]*\[package\][[:space:]]*$/) }
  in_package && !found && /^[[:space:]]*name[[:space:]]*=/ && match($0, /"[^"]*"/) {
    name = substr($0, RSTART + 1, RLENGTH - 2)
    dir = FILENAME
    sub(/\/+Cargo[.]toml$/, "", dir)
    if (!(name in dirs)) dirs[name] = dir
    found = 1
  }
' "${manifests[@]}"
