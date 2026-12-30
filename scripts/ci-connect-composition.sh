#!/usr/bin/env bash
# The matching unit job has already selected its Python and test fixtures.
# Compile the union in one graph so the integration binary and CLI can build
# alongside the unit harness. Run the composition without the unit filter.
set -euo pipefail

if [[ "$PACKAGES" != "-p meerkat-connect --features console" ||
      "$TARGETS" != "--lib --bins" || "$COMPOSITION_TESTS" != "--test mobkit_setup_member" ]]; then
  echo "::error::unexpected Connect composition selection" >&2
  exit 1
fi
read -r -a packages <<<"$PACKAGES"
read -r -a tests <<<"$COMPOSITION_TESTS"
./scripts/repo-cargo nextest run "${packages[@]}" --lib --bins "${tests[@]}" --profile ci-pr --no-run
./scripts/repo-cargo nextest run "${packages[@]}" "${tests[@]}" --profile ci-pr \
  --no-tests=fail --no-fail-fast --status-level slow --final-status-level slow
