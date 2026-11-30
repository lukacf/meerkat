#!/usr/bin/env bash
# The shell tool's ignored real-shell rows, run to a verdict against the one
# Nushell release the tree pins.
#
#   bash scripts/ci-nightly-nushell-rows.sh DIR
#
# DIR is where the pinned archive is fetched and its binary unpacked
# (scripts/fetch-pinned-nushell.py, which verifies the archive's sha256
# against ci/nushell-pin.json first); a relative DIR is taken from the
# directory this script is called from. No Nushell is installed: the binary's
# directory is put in front of PATH for the one Cargo command below, because
# the shell tool and its rows find `nu` by name.
#
# The rows are the ignored tests of meerkat-tools that the filter names. Its
# library's, behind the feature integration-real-tests:
#   - the shell tool's own rows (builtin::shell::tool::tests::integration_real_):
#     most run the default shell, Nushell; the ones that set the shell to `sh`
#     need no Nushell and run here too;
#   - the job tools' rows (the same prefix under job_cancel_tool,
#     job_status_tool and jobs_list_tool): they launch `sh` on a job manager
#     with durable stores and need no Nushell;
#   - the composite tests' Nushell launches
#     (builtin::composite::shell_beside_file_tools_tests::a_nushell_launch_).
# And the ignored rows of its integration target integration_shell_jobs
# (integration_real_), which launch `sh` through a dispatcher with durable
# stores and carry no feature gate.
# The contracts print how many rows of each kind the sources hold; a part of
# the filter without rows selects nothing, and nothing else says so here:
# --no-tests=fail fails only a run that selects no row at all.
#
# MEERKAT_REQUIRE_NUSHELL=1 makes a row that needs Nushell fail where no `nu`
# is on PATH. Without the variable such a row of the shell tool's own tests
# passes without running Nushell: it prints that it skips, or runs on the
# shell the tool falls back to. That is right on a developer's host and wrong
# for a run that asked for these rows. The composite tests' launches fail
# where no `nu` is on PATH with or without the variable.
#
# The nightly job nushell-rows runs exactly this command; no gate reads its
# result. Its contracts: node scripts/ci-nightly-nushell-selftest.mjs
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
  echo "usage: bash scripts/ci-nightly-nushell-rows.sh DIR" >&2
  exit 2
fi
case "$1" in
  /*) dir="$1" ;;
  *) dir="${PWD}/$1" ;;
esac
cd "$(dirname "${BASH_SOURCE[0]}")/.."

nu="$(python3 -I scripts/fetch-pinned-nushell.py "${dir}")"
nu_dir="$(dirname "${nu}")"
echo "pinned Nushell: ${nu} (version $("${nu}" --version))"

filter='test(/^builtin::shell::(tool|job_cancel_tool|job_status_tool|jobs_list_tool)::tests::integration_real_/) | test(/^builtin::composite::shell_beside_file_tools_tests::a_nushell_launch_/) | (binary(integration_shell_jobs) & test(/^integration_real_/))'
PATH="${nu_dir}:${PATH}" MEERKAT_REQUIRE_NUSHELL=1 ./scripts/repo-cargo nextest run \
  -p meerkat-tools --lib --test integration_shell_jobs --features integration-real-tests \
  --run-ignored ignored-only -E "${filter}" \
  --locked --no-tests=fail --no-fail-fast \
  --status-level all --final-status-level fail --success-output immediate
