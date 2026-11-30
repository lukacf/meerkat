#!/usr/bin/env bash
# The shell tool's rows that launch a real Nushell, run to a verdict against
# the one Nushell release the tree pins.
#
#   bash scripts/ci-nightly-nushell-rows.sh DIR
#
# DIR is where the pinned archive is fetched and its binary unpacked
# (scripts/fetch-pinned-nushell.py, which verifies the archive's sha256
# against ci/nushell-pin.json first). Nothing is installed: the binary's
# directory is put in front of PATH for the one Cargo command below, because
# the shell tool and its rows find `nu` by name.
#
# The rows are the ignored lib tests of meerkat-tools behind the feature
# integration-real-tests that the filter names. MEERKAT_REQUIRE_NUSHELL=1
# makes a row that finds no `nu` fail: without it such a row prints that it
# skips and passes, which is right on a developer's host and wrong for a run
# that asked for these rows. A run that selects no row fails too
# (--no-tests=fail).
#
# The nightly job nushell-rows runs exactly this command; it gates nothing.
# Its contracts: node scripts/ci-nightly-nushell-selftest.mjs
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
  echo "usage: bash scripts/ci-nightly-nushell-rows.sh DIR" >&2
  exit 2
fi
dir="$1"
cd "$(dirname "${BASH_SOURCE[0]}")/.."

nu="$(python3 -I scripts/fetch-pinned-nushell.py "${dir}")"
nu_dir="$(dirname "${nu}")"
echo "pinned Nushell: ${nu} (version $("${nu}" --version))"

filter='test(/^builtin::shell::tool::tests::integration_real_/) | test(/^builtin::composite::shell_beside_file_tools_tests::a_nushell_launch_/)'
PATH="${nu_dir}:${PATH}" MEERKAT_REQUIRE_NUSHELL=1 ./scripts/repo-cargo nextest run \
  -p meerkat-tools --lib --features integration-real-tests \
  --run-ignored ignored-only -E "${filter}" \
  --locked --no-tests=fail --no-fail-fast \
  --status-level all --final-status-level fail --success-output immediate
