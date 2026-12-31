#!/usr/bin/env bash
# Contract test for the release doctor's release-workflow assertions.
#
# Reproduces the #1091 drift shape: `.github/workflows/release.yml` was
# reworded after v0.8.32 (a folded `if: >-` condition and a `--slo-seconds
# ${{ ... }}` expression) without changing behaviour, and two doctor greps
# that matched literal lines failed on a healthy main. The fix asserts what
# the workflow does under concrete events. This test proves both halves of
# that contract on fixtures derived from the committed workflow: equivalent
# spellings pass, and removing the behaviour still fails and names the defect.
#
# Every fixture mutation asserts its needle occurs exactly once in the real
# workflow, so a rewording that invalidates a fixture fails here loudly
# instead of leaving the doctor unverified.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PYTHON="$("$(dirname "${BASH_SOURCE[0]}")/require-python" 3.11 "$(basename "${BASH_SOURCE[0]}")")" || exit 1
CHECKER="${REPO_ROOT}/scripts/check_release_workflow_contract.py"
DOCTOR="${REPO_ROOT}/scripts/release-doctor"
WORKFLOW="${REPO_ROOT}/.github/workflows/release.yml"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-release-doctor-contract.XXXXXX")"
trap 'rm -rf "$TEST_ROOT"' EXIT

SEMVER_PASS="PASS Tag releases reuse exact-tree pre-tag semver evidence"
SEMVER_FAIL="FAIL Tag releases must reuse exact-tree pre-tag semver evidence"
SLO_PASS="PASS Rust registry publication reads crates back before the SDKs and enforces the 30 minute publication SLO"
SLO_FAIL="FAIL Rust registry publication does not read crates back before the SDKs or enforce the 30 minute publication SLO"
DISPATCH_PASS="PASS Publishing dispatches are bound to their version's tag"
DISPATCH_FAIL="FAIL A publishing dispatch without release_tag could publish a branch tip as the tagged version"
TAG_VALIDATION_PASS="PASS Tag releases skip Cargo validation only on an exact-tree CI attestation that proves its lanes ran"
TAG_VALIDATION_FAIL="FAIL Tag releases may skip Cargo validation only on an exact-tree CI attestation that proves its lanes ran"
PREBUILD_PASS="PASS Pre-tag prebuilds publish nothing, and a tag publishes the prebuild of its own commit, or of an ancestor whose changes since are all non-inputs, only through the attested-archive verification"
PREBUILD_FAIL="FAIL A pre-tag prebuild must publish nothing, and a tag may publish the prebuild of its own commit, or of an ancestor whose changes since are all non-inputs, only through the attested-archive verification"
NON_INPUTS_PASS="PASS No release build job, local action or script names a path a reused prebuild may differ in (another product's root, a product changelog, a CI-only file)"
NON_INPUTS_FAIL="FAIL A release build job, local action or script names a path a reused prebuild may differ in"
MACOS_X86_PASS="PASS Intel macOS release binaries build on the BuildBuddy lane when it is selected, for a macOS version every supported Intel Mac runs, are run and inspected on Apple silicon, and trail the critical assets; the hosted cross-build builds them only on the GitHub-hosted backend"
MACOS_X86_FAIL="FAIL Intel macOS release binaries must build on the BuildBuddy lane when it is selected"
REGISTRATIONS_PASS="PASS Every release binary is asked for its link-time registrations (capabilities, built-in skills) on a runner that runs it before it is published; the BuildBuddy lane's Linux aarch64 and macOS arm64 binaries on runners of their own, which the critical gate requires"
REGISTRATIONS_FAIL="FAIL Every release binary must be asked for its link-time registrations (scripts/check-release-binary-registrations) on a runner that runs it before it is published"
ARCHIVE_SHAPE_PASS="PASS Every release build job reads each archive it packs with the SDKs' own reader (scripts/check-release-archive-shape) before the archive is stamped, attested or uploaded, each publisher reads every archive in the step right before it uploads it, and the jobs that can pack on a macOS runner pack through scripts/release-pack-archive"
ARCHIVE_SHAPE_FAIL="FAIL Every release build job must read each archive it packs with the SDKs' own reader (scripts/check-release-archive-shape) before the archive is stamped, attested or uploaded, each publisher must read every archive in the step right before it uploads it"
CLOSURES_PASS="PASS The release binaries and the Web SDK runtime compile no package under another product's root"
CLOSURES_FAIL="FAIL A release binary or the Web SDK runtime compiles a package under another product's root"
BASELINE_PASS="PASS Semver baseline rustdoc builds alongside the release and gates nothing; it attaches only to a published release, never replacing an attached one"
BASELINE_FAIL="FAIL The semver baseline rustdoc must stay off every path a user waits on"
TRAILING_PASS="PASS Linux and macOS arm64 assets publish without waiting for the trailing Intel macOS and Windows lanes; no upload replaces a published asset"
TRAILING_FAIL="FAIL The trailing Intel macOS and Windows lanes must not gate the critical assets, and no upload may replace a published asset"
WINDOWS_PASS="PASS Release workflow cross-compiles Windows binaries on Linux, verifies them on the pinned windows-2025-vs2026 runner, and gates on both"
WINDOWS_FAIL="FAIL Release workflow should cross-compile Windows binaries on Linux (build_binaries_windows_cross using build-windows-cross from the workflow-ref tooling checkout), verify them on the pinned windows-2025-vs2026 runner (verify_windows_binaries), keep the artifact name meerkat-x86_64-pc-windows-msvc-windows-latest, and gate on both jobs"
WEB_TOOLS_PASS="PASS The Web SDK release build checks every download's sha256 and wasm-pack installs nothing: wasm-bindgen (Cargo.lock's version) and wasm-opt are pinned"
TOKEN_PASS="PASS Release workflow token is read-only except for the jobs that attest or publish, which never persist it in a checkout; no workflow passes every secret to a reusable workflow"
CACHES_PASS="PASS GitHub Actions caches in release.yml jobs, the local actions they call and, on a tag, the reusable workflows they call are never saved on a dispatch and never cache ~/.cargo/bin; token jobs restore none, no release job or semver readiness run restores a cache on any event, OIDC or attesting jobs restore none that a dispatch-like run of any workflow saves, and no dispatch-like run saves the Bazel repository cache (reusable workflows never run on a dispatch); a workflow that produces what a tag trusts or checks out a ref its inputs choose saves no cache on a dispatch-like run; only push and schedule runs set CI's sccache client to write its bucket (a client-side setting), and CI installs a sha256-pinned sccache release without sccache-action, which would export the Actions cache token to its run steps"
CACHES_FAIL="FAIL A release cache can be saved on a dispatch, cache ~/.cargo/bin, reach a token, OIDC or attesting job, or be restored by a release job, or a workflow a tag trusts saves a cache on a dispatch-like run, or a run other than a push or schedule sets CI's sccache client to write, or CI installs sccache through sccache-action or without a pinned sha256"

fail() {
  echo "release doctor workflow contract violated: $1" >&2
  shift
  for extra in "$@"; do
    echo "  ${extra}" >&2
  done
  exit 1
}

# mutate <name> <destination>: write a mutated copy of the committed workflow.
mutate() {
  local name="$1"
  local destination="$2"
  "$PYTHON" - "$WORKFLOW" "$destination" "$name" <<'PYEOF'
import pathlib
import re
import sys

source, destination, name = sys.argv[1:4]
text = pathlib.Path(source).read_text()


def replace_once(needle: str, replacement: str) -> None:
    global text
    count = text.count(needle)
    if count != 1:
        raise SystemExit(
            f"fixture `{name}` expects exactly one occurrence of {needle!r} "
            f"in the committed workflow, found {count}; update the fixture"
        )
    text = text.replace(needle, replacement)


EVIDENCE_STEP = re.compile(
    r"      - name: Verify exact-tree pre-tag semver evidence\n"
    r"(?:        .*\n|          .*\n|\n)*?"
    r"(?=      - name: )"
)
EVIDENCE_IF = (
    "            github.event_name != 'workflow_dispatch' ||\n"
    "            (github.event.inputs.release_tag != '' &&\n"
    "             github.event.inputs.semver_evidence_job_id == '')\n"
)
MEASUREMENT_STEP_IF = (
    "      - name: Verify every reported break is named and the notes are stamped\n"
    "        if: >-\n"
    "          ${{\n"
    "            github.event_name == 'workflow_dispatch' &&\n"
    "            github.event.inputs.semver_evidence_job_id == '' &&\n"
    "            github.event.inputs.release_tag == ''\n"
    "          }}\n"
)
SLO_LINE = (
    "            --slo-seconds ${{ github.event_name == 'workflow_dispatch'"
    " && '2147483647' || '1800' }}\n"
)
SLO_PREVIOUS_LINE = (
    '            ${tag_pushed_at:+--tag-pushed-at "${tag_pushed_at}"} \\\n'
)

STEP_BODY = r"(?:        .*\n|          .*\n|\n)*?(?=      - name: |\Z|  [a-z_]+:\n)"
READBACK_STEP = re.compile(r"      - name: Verify all Rust crates are public\n" + STEP_BODY)
SLO_STEP = re.compile(r"      - name: Enforce the 30 minute Rust publication SLO\n" + STEP_BODY)
PYTHON_SDK_STEP = re.compile(r"      - name: Publish Python SDK\n")
# The critical publisher's read of its archives, the step right before its
# upload (the blank line after it included), and the read's own line in each
# place that packs or publishes.
CRITICAL_READ_STEP = (
    "      - name: Read every critical archive as the SDKs read it\n"
    "        run: |\n"
    "          set -euo pipefail\n"
    "          python3 scripts/check-release-archive-shape critical-release-artifacts/*.tar.gz\n"
    "\n"
)
CRITICAL_READ = "          python3 scripts/check-release-archive-shape critical-release-artifacts/*.tar.gz\n"
TRAILING_READ = (
    "          python3 scripts/check-release-archive-shape prepared-release-artifacts/*.tar.gz "
    "prepared-release-artifacts/*.zip\n"
)
HOSTED_READ = '            python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}"\n'
BUILDBUDDY_READ = '            python3 .release-tooling/scripts/check-release-archive-shape "${archive_path}"\n'

if name == "evidence-step-removed":
    match = EVIDENCE_STEP.search(text)
    if match is None or len(EVIDENCE_STEP.findall(text)) != 1:
        raise SystemExit("fixture expects exactly one exact-tree evidence step")
    text = text[: match.start()] + text[match.end() :]
elif name == "evidence-step-off-tags":
    replace_once(
        EVIDENCE_IF,
        "            github.event_name == 'workflow_dispatch' &&\n"
        "            (github.event.inputs.release_tag != '' &&\n"
        "             github.event.inputs.semver_evidence_job_id == '')\n",
    )
elif name == "evidence-if-single-line":
    # Same condition, collapsed onto one line with a bare (unwrapped)
    # expression: the spelling GitHub also accepts.
    condition = " ".join(EVIDENCE_IF.split())
    replace_once(
        "        if: >-\n          ${{\n" + EVIDENCE_IF + "          }}\n        shell: bash\n"
        "        env:\n          GH_TOKEN: ${{ github.token }}\n        run: |\n"
        "          set -euo pipefail\n          tree_sha=",
        f"        if: {condition}\n        shell: bash\n"
        "        env:\n          GH_TOKEN: ${{ github.token }}\n        run: |\n"
        "          set -euo pipefail\n          tree_sha=",
    )
elif name == "measurement-on-tags":
    replace_once(
        MEASUREMENT_STEP_IF,
        "      - name: Verify every reported break is named and the notes are stamped\n",
    )
elif name == "slo-relaxed":
    replace_once(SLO_LINE, SLO_LINE.replace("'1800'", "'3600'"))
elif name == "slo-flag-removed":
    replace_once(
        SLO_PREVIOUS_LINE + SLO_LINE,
        '            ${tag_pushed_at:+--tag-pushed-at "${tag_pushed_at}"}\n',
    )
elif name == "slo-literal":
    replace_once(SLO_LINE, "            --slo-seconds 1800\n")
elif name == "slo-reflowed":
    # Equivalent expression, operands reordered and split across lines.
    replace_once(
        SLO_LINE,
        "            --slo-seconds ${{\n"
        "              github.event_name != 'workflow_dispatch' && '1800'\n"
        "              || '2147483647'\n"
        "            }}\n",
    )
elif name == "readback-step-removed":
    match = READBACK_STEP.search(text)
    if match is None or len(READBACK_STEP.findall(text)) != 1:
        raise SystemExit("fixture expects exactly one crate readback step")
    text = text[: match.start()] + text[match.end() :]
elif name == "slo-before-sdk":
    slo = SLO_STEP.search(text)
    sdk = PYTHON_SDK_STEP.search(text)
    if slo is None or sdk is None:
        raise SystemExit("fixture expects the SLO step and the Python SDK step")
    slo_text = slo.group(0)
    text = text[: slo.start()] + text[slo.end() :]
    sdk = PYTHON_SDK_STEP.search(text)
    text = text[: sdk.start()] + slo_text + text[sdk.start() :]
elif name == "dispatch-unbound":
    # The pre-fix condition: a publishing dispatch with no release_tag
    # skipped the version check and published the branch tip.
    replace_once(
        "          (github.event_name == 'workflow_dispatch' &&\n"
        "           (github.event.inputs.release_tag != '' ||\n"
        "            github.event.inputs.publish_release_packages == 'true' ||\n"
        "            github.event.inputs.publish_web_sdk_only == 'true' ||\n"
        "            github.event.inputs.publish_release_assets_only == 'true'))\n",
        "          (github.event_name == 'workflow_dispatch' &&\n"
        "           github.event.inputs.release_tag != '')\n",
    )
elif name == "dispatch-branch-name":
    # The pre-round-2 comparison: the last path segment of the ref name,
    # so a branch named release/v<version> passed and could publish.
    binding = re.compile(
        r'          expected="v\$\{version\}"\n(?:.*\n)*?'
        r'          echo "Version \$\{version\} matches release tag \$\{release_tag\}"\n'
    )
    text, count = binding.subn(
        '          ref_name="${RELEASE_TAG_INPUT:-${GITHUB_REF_NAME}}"\n'
        '          tag="${ref_name##*/}"\n'
        '          tag="${tag#v}"\n'
        '          if [[ "${version}" != "${tag}" ]]; then\n'
        '            exit 1\n'
        '          fi\n',
        text,
    )
    if count != 1:
        raise SystemExit(f"fixture `{name}` expects one release-version script, found {count}")
elif name == "dispatch-head-unchecked":
    # Drop the guard that the named release_tag is the checked-out commit.
    replace_once(
        '            if [[ "$(git rev-parse HEAD)" != "${tag_commit}" ]]; then\n'
        '              echo "The checked-out commit is not the ${RELEASE_TAG_INPUT} tag." >&2\n'
        "              exit 1\n"
        "            fi\n",
        "",
    )
elif name == "dispatch-alpha-unscoped":
    # Allow the alpha tag namespace outside the alpha crates-only lane.
    replace_once(
        '          if [[ "${ALPHA_CRATES_ONLY}" == "true" ]]; then\n'
        '            allowed+=("alpha/${expected}")\n'
        "          fi\n",
        '          allowed+=("alpha/${expected}")\n',
    )
elif name == "dispatch-checkout-github-ref":
    # require_ci_green checks out github.ref instead of the named release_tag.
    job = text.index("  require_ci_green:\n")
    needle = (
        "          ref: ${{ github.event_name == 'workflow_dispatch' && "
        "github.event.inputs.release_tag != '' && github.event.inputs.release_tag || github.ref }}\n"
    )
    at = text.index(needle, job)
    text = text[:at] + "          ref: ${{ github.ref }}\n" + text[at + len(needle):]
elif name == "dispatch-prefers-github-ref":
    # Prefer a tag github.ref over the named release_tag: a dispatch on the
    # version's tag that names a branch checks out and publishes the branch.
    replace_once(
        '          if [[ -n "${RELEASE_TAG_INPUT}" ]]; then\n',
        '          if [[ "${GITHUB_REF}" == refs/tags/* ]]; then\n'
        '            release_tag="${GITHUB_REF#refs/tags/}"\n'
        '          elif [[ -n "${RELEASE_TAG_INPUT}" ]]; then\n',
    )
elif name == "dispatch-alpha-any-version":
    # Accept any alpha/* tag in the alpha lane, not only this version's.
    replace_once(
        '            if [[ "${release_tag}" == "${tag}" ]]; then\n',
        '            if [[ "${release_tag}" == "${tag}" || ( "${ALPHA_CRATES_ONLY}" == "true" && "${release_tag}" == alpha/* ) ]]; then\n',
    )
elif name == "dispatch-ref-name":
    # Equivalent: read a tag push's tag from GITHUB_REF_NAME, which GitHub
    # sets to the ref without refs/tags/ (alpha/v<version> stays whole).
    replace_once(
        '            release_tag="${GITHUB_REF#refs/tags/}"\n',
        '            release_tag="${GITHUB_REF_NAME}"\n',
    )
elif name == "dispatch-branch-ref-name":
    # Read a non-tag ref's name without requiring refs/tags/: a branch named
    # exactly like an allowed tag (refs/heads/v<version>) then binds.
    replace_once(
        '          elif [[ "${GITHUB_REF}" == refs/tags/* ]]; then\n'
        '            release_tag="${GITHUB_REF#refs/tags/}"\n'
        "          else\n"
        '            echo "${GITHUB_REF} is not a tag. A publishing run must run on an allowed tag (${allowed[*]}) or name release_tag." >&2\n'
        "            exit 1\n"
        "          fi\n",
        "          else\n"
        '            release_tag="${GITHUB_REF_NAME}"\n'
        "          fi\n",
    )
elif name == "dispatch-branch-ref-name-tag-exists":
    # Read a non-tag ref's name as the tag once a tag of that name exists: a
    # branch named like the version's tag then publishes its tip as that tag.
    replace_once(
        '          elif [[ "${GITHUB_REF}" == refs/tags/* ]]; then\n'
        '            release_tag="${GITHUB_REF#refs/tags/}"\n'
        "          else\n"
        '            echo "${GITHUB_REF} is not a tag. A publishing run must run on an allowed tag (${allowed[*]}) or name release_tag." >&2\n'
        "            exit 1\n"
        "          fi\n",
        "          else\n"
        '            release_tag="${GITHUB_REF_NAME}"\n'
        '            if ! git rev-parse -q --verify "refs/tags/${release_tag}^{commit}" >/dev/null; then\n'
        "              exit 1\n"
        "            fi\n"
        "          fi\n",
    )
elif name == "dispatch-ref-name-expression":
    # Equivalent: a tag push's tag read from the ${{ github.ref_name }}
    # expression (the spelling release.yml uses elsewhere).
    replace_once(
        '            release_tag="${GITHUB_REF#refs/tags/}"\n',
        '            release_tag="${{ github.ref_name }}"\n',
    )
elif name == "dispatch-prefers-github-ref-other-tag":
    # Prefer a tag github.ref over the named release_tag, with no check of
    # the named tag at all.
    binding = re.compile(
        r'          if \[\[ -n "\$\{RELEASE_TAG_INPUT\}" \]\]; then\n(?:.*\n)*?'
        r'          fi\n(?=          bound=false\n)'
    )
    text, count = binding.subn(
        '          if [[ "${GITHUB_REF}" == refs/tags/* ]]; then\n'
        '            release_tag="${GITHUB_REF#refs/tags/}"\n'
        "          else\n"
        '            release_tag="${RELEASE_TAG_INPUT}"\n'
        "          fi\n",
        text,
    )
    if count != 1:
        raise SystemExit(f"fixture `{name}` expects one release-tag selection, found {count}")
elif name == "dispatch-prefers-github-ref-head-checked":
    # Prefer a tag github.ref, and check that it is the checked-out commit:
    # a named alpha tag on the same commit then publishes outside its lane.
    replace_once(
        '          if [[ -n "${RELEASE_TAG_INPUT}" ]]; then\n',
        '          if [[ "${GITHUB_REF}" == refs/tags/* ]]; then\n'
        '            release_tag="${GITHUB_REF#refs/tags/}"\n'
        '            if [[ "$(git rev-parse HEAD)" != "$(git rev-parse -q --verify "refs/tags/${release_tag}^{commit}")" ]]; then\n'
        "              exit 1\n"
        "            fi\n"
        '          elif [[ -n "${RELEASE_TAG_INPUT}" ]]; then\n',
    )
elif name == "dispatch-prefix-glob":
    # Compare the tag by prefix: v<version>1 and alpha/v<version>-rc.1 bind.
    replace_once(
        '            if [[ "${release_tag}" == "${tag}" ]]; then\n',
        '            if [[ "${release_tag}" == "${tag}"* ]]; then\n',
    )
elif name == "dispatch-alpha-named-any-version":
    # Accept any alpha/* tag the alpha lane names as release_tag.
    replace_once(
        '            release_tag="${RELEASE_TAG_INPUT}"\n',
        '            release_tag="${RELEASE_TAG_INPUT}"\n'
        '            if [[ "${ALPHA_CRATES_ONLY}" == "true" && "${RELEASE_TAG_INPUT}" == alpha/* ]]; then\n'
        '              allowed+=("${RELEASE_TAG_INPUT}")\n'
        "            fi\n",
    )
elif name == "dispatch-skips-named-tag-run":
    # Skip the binding step when a dispatch on a v* tag also names a
    # release_tag, which is then checked out and published unbound.
    replace_once(
        "          startsWith(github.ref, 'refs/tags/v') ||\n"
        "          (github.event_name == 'workflow_dispatch' &&\n",
        "          (startsWith(github.ref, 'refs/tags/v') && github.event.inputs.release_tag == '') ||\n"
        "          (github.event_name == 'workflow_dispatch' && !startsWith(github.ref, 'refs/tags/v') &&\n",
    )
elif name == "dispatch-reflowed":
    # Equivalent: the same publishing modes, reordered onto one line.
    replace_once(
        "          (github.event_name == 'workflow_dispatch' &&\n"
        "           (github.event.inputs.release_tag != '' ||\n"
        "            github.event.inputs.publish_release_packages == 'true' ||\n"
        "            github.event.inputs.publish_web_sdk_only == 'true' ||\n"
        "            github.event.inputs.publish_release_assets_only == 'true'))\n",
        "          (github.event_name == 'workflow_dispatch' && (github.event.inputs.publish_release_assets_only == 'true' || github.event.inputs.publish_web_sdk_only == 'true' || github.event.inputs.publish_release_packages == 'true' || github.event.inputs.release_tag != ''))\n",
    )
elif name == "tag-validation-cargo-on-attested-tags":
    # The pre-change route: a tag re-runs Cargo validation whenever the
    # self-hosted graph is off, whatever its exact-tree CI already covered.
    replace_once(
        " &&\n       needs.require_ci_green.outputs.ci_covers_release_validation != 'true') ||\n",
        ") ||\n",
    )
elif name == "tag-validation-gate-any-schema":
    # The gate trusts any verified attestation, so one that does not prove
    # the Cargo lanes ran skips Cargo validation too.
    replace_once(
        '            if [[ "${ci_covers}" == "true" ]]; then\n',
        '            if [[ -n "${ci_attestation_schema}" ]]; then\n',
    )
elif name == "tag-validation-schema-unwritten":
    # The verifier no longer exposes whether the attestation covers the lanes.
    replace_once('          echo "covers_release_validation=${covers}" >> "${GITHUB_OUTPUT}"\n', "")
elif name == "tag-validation-ignores-sdk-host":
    # The pre-review coverage: any schema-4 attestation, SDK suites or not.
    pattern = re.compile(
        r"              \(\.component_results\.sdk_host == \"success\" or\n(?:.*\n)*?"
        r"                \(\(\.reused_test_evidence\.workflow_run_attempt // \"\"\) \| test\(\"\^\[1-9\]\[0-9\]\*\$\"\)\)\)\)' \\\n"
    )
    text, count = pattern.subn("              true' \\\n", text)
    if count != 1:
        raise SystemExit(f"fixture `{name}` expects one SDK-lane clause, found {count}")
elif name == "tag-validation-reflowed":
    # Equivalent: the tag disjunct on one line, its operands reordered.
    replace_once(
        "      (github.event_name != 'workflow_dispatch' &&\n"
        "       vars.MEERKAT_GCP_BUILDBUDDY_ENABLED != 'true' &&\n"
        "       needs.require_ci_green.outputs.ci_covers_release_validation != 'true') ||\n",
        "      (needs.require_ci_green.outputs.ci_covers_release_validation != 'true' && "
        "vars.MEERKAT_GCP_BUILDBUDDY_ENABLED != 'true' && "
        "github.event_name != 'workflow_dispatch') ||\n",
    )
elif name in ("attestation-main-only", "attestation-any-release-branch", "attestation-ref-reordered"):
    # The CI attestation's ref rule: the pre-maintenance-release rule (main
    # only), any release branch instead of the tag's version's, and an
    # equivalent spelling with the operands reordered.
    rules = {
        "attestation-main-only": '.ref == "refs/heads/main"',
        "attestation-any-release-branch": '(.ref == "refs/heads/main" or (.ref | startswith("refs/heads/release/")))',
        "attestation-ref-reordered": '(.ref == $release_branch_ref or .ref == "refs/heads/main")',
    }
    replace_once(
        '             (.ref == "refs/heads/main" or .ref == $release_branch_ref) and\n'
        "             ((.schema_version == 1",
        f"             {rules[name]} and\n"
        "             ((.schema_version == 1",
    )
elif name in ("ci-run-main-only", "ci-run-any-release-branch", "ci-run-branches-reordered"):
    # The exact-commit CI lookup's branches: the pre-maintenance-release
    # rule (main only), any release branch instead of the tag's version's (no
    # branch in the query, any release/ branch in the filter), and an
    # equivalent spelling that queries the release branch first.
    branches = '            const branches = ["main", releaseBranch];\n'
    if name == "ci-run-main-only":
        replace_once(branches, '            const branches = ["main"];\n')
    elif name == "ci-run-any-release-branch":
        replace_once(
            '                  workflow_id: "ci.yml",\n                  branch,\n',
            '                  workflow_id: "ci.yml",\n',
        )
        replace_once(
            "                      run.head_branch === branch &&\n",
            '                      (run.head_branch === "main" || run.head_branch.startsWith("release/")) &&\n',
        )
    else:
        replace_once(branches, '            const branches = [releaseBranch, "main"];\n')
elif name in (
    "evidence-main-only",
    "evidence-any-release-branch",
    "evidence-run-any-branch",
    "evidence-pick-any-branch",
    "evidence-branch-reordered",
):
    # The readiness evidence's ref and run-branch rules: the
    # pre-maintenance-release rule (main only), any release branch, a run
    # branch checked neither where the artifact is picked nor where its run
    # is read, a pick of the tree's newest artifact from any branch, and an
    # equivalent spelling.
    attested = (
        '             (.ref == "refs/heads/main" or .ref == $release_branch_ref) and\n'
        "             .result == \"success\"'"
    )
    run_branch = '             (.head_branch == "main" or .head_branch == $release_branch) and\n'
    pick_branch = (
        "            '[.artifacts[] | select(.expired == false and\n"
        '               (.workflow_run.head_branch == "main" or .workflow_run.head_branch == $release_branch))]\n'
    )
    pick_any = "            '[.artifacts[] | select(.expired == false)]\n"
    if name == "evidence-main-only":
        replace_once(attested, '             .ref == "refs/heads/main" and\n             .result == "success"\'')
        replace_once(run_branch, '             .head_branch == "main" and\n')
    elif name == "evidence-any-release-branch":
        replace_once(
            attested,
            '             (.ref == "refs/heads/main" or (.ref | startswith("refs/heads/release/"))) and\n'
            "             .result == \"success\"'",
        )
    elif name == "evidence-run-any-branch":
        replace_once(pick_branch, pick_any)
        replace_once(run_branch, "")
    elif name == "evidence-pick-any-branch":
        replace_once(pick_branch, pick_any)
    else:
        replace_once(run_branch, '             (.head_branch == $release_branch or .head_branch == "main") and\n')
elif name == "prebuild-publishes":
    # A prebuild dispatch reaches the GitHub release publisher.
    replace_once(
        "  publish_github_release:\n    name: Publish GitHub release assets\n    if: >-\n",
        "  publish_github_release:\n    name: Publish GitHub release assets\n    if: >-\n"
        "      github.event.inputs.prebuild_release_artifacts == 'true' ||\n",
    )
elif name == "prebuild-moving-checkout":
    # The Web SDK prebuild checks out main's moving tip, not the dispatched commit.
    job = text.index("  build_web_sdk_package:\n")
    needle = (
        "          ref: ${{ github.event_name == 'workflow_dispatch' && "
        "github.event.inputs.prebuild_release_artifacts == 'true' && github.sha || "
    )
    at = text.index(needle, job)
    text = text[:at] + "          ref: ${{ " + text[at + len(needle):]
elif name == "prebuild-builds-anyway":
    # A tag whose commit was prebuilt rebuilds every binary anyway.
    needle = "      needs.release_prebuild.outputs.run_id == '' &&\n"
    if text.count(needle) != 5:
        raise SystemExit(f"fixture `{name}` expects five binary build guards, found {text.count(needle)}")
    text = text.replace(needle, "")
elif name == "prebuild-reuse-unverified":
    # The publisher takes the prebuild's archives through the exact-tag
    # verification, which a main-attested archive cannot pass honestly, and
    # drops the --source-run binding.
    pattern = re.compile(
        r'          if \[\[ -n "\$\{PREBUILD_RUN_ID\}" \]\]; then\n'
        r"            # The tag's pre-tag prebuild(?:.*\n)*?          elif "
    )
    text, count = pattern.subn("          if ", text)
    if count != 1:
        raise SystemExit(f"fixture `{name}` expects one prebuild verification branch, found {count}")
elif name == "prebuild-web-unverified":
    match = re.search(
        r"      - name: Verify the prebuilt Web SDK package\n" + STEP_BODY, text
    )
    if match is None:
        raise SystemExit(f"fixture `{name}` expects the Web SDK verification step")
    text = text[: match.start()] + text[match.end() :]
elif name == "prebuild-web-unbound":
    # The prebuilt package is no longer bound to the prebuild's commit.
    match = re.search(
        r"      - name: Bind the prebuilt Web SDK package to its commit\n"
        r"(?:        .*\n|\n)*?(?=      #|      - name: )",
        text,
    )
    if match is None:
        raise SystemExit(f"fixture `{name}` expects the Web SDK binding step")
    text = text[: match.start()] + text[match.end() :]
elif name == "prebuild-lookup-shallow":
    # The lookup checks out the tag commit alone: no ancestor can be compared.
    replace_once(
        "          fetch-depth: 0\n          sparse-checkout: |\n            scripts/release-find-prebuild\n",
        "          sparse-checkout: |\n            scripts/release-find-prebuild\n",
    )
elif name == "prebuild-build-names-ci-file":
    # A build job names a CI-only file a reused prebuild may differ in.
    replace_once(
        "  build_web_sdk_package:\n    name: Build Web SDK package\n",
        "  build_web_sdk_package:\n    name: Build Web SDK package (lanes from scripts/ci-cargo-lanes.mjs)\n",
    )
elif name == "prebuild-build-names-product-root":
    # A build job names another product's root.
    replace_once(
        "  build_binaries_macos_x86_cross:\n    name: Cross-compile and package Intel macOS surface binaries on Apple silicon",
        "  build_binaries_macos_x86_cross:\n    name: Cross-compile and package Intel macOS surface binaries with connect/ resources on Apple silicon",
    )
elif name == "macos-x86-hosted-on-buildbuddy":
    # The hosted Intel macOS cross-build runs on the BuildBuddy backend too.
    exclusion = (
        "      !(github.actor == 'lukacf' && ((github.event_name == 'workflow_dispatch' && "
        "github.event.inputs.release_backend == 'buildbuddy') || (github.event_name != 'workflow_dispatch' && "
        "(vars.MEERKAT_RELEASE_BUILDBUDDY == 'true' || vars.MEERKAT_RELEASE_BUILDBUDDY == '1')))) &&\n"
    )
    header = (
        "    name: Cross-compile and package Intel macOS surface binaries on Apple silicon (${{ matrix.surface.bin }})\n"
        "    needs: [require_ci_green, release_validate_gate, release_prebuild]\n"
        "    if: >-\n"
        "      always() &&\n"
    )
    replace_once(header + exclusion, header)
elif name == "macos-x86-gates-critical":
    # The critical gate waits for the BuildBuddy Intel macOS lane.
    replace_once(
        "    needs: [build_binaries, build_binaries_buildbuddy, verify_critical_native_binaries, release_prebuild]\n",
        "    needs: [build_binaries, build_binaries_buildbuddy, verify_critical_native_binaries, build_binaries_buildbuddy_macos_x86, release_prebuild]\n",
    )
elif name == "macos-x86-unverified":
    # Nothing runs or inspects the BuildBuddy Intel macOS binaries.
    replace_once(
        '.release-tooling/scripts/check-macos-x86-release-binary "${binary}" "${VERSION}"',
        "true",
    )
elif name == "registrations-publisher-unchecked":
    # The critical publisher no longer asks the archives it publishes (a
    # prebuild's included) for their registrations.
    replace_once(
        "            python3 scripts/check-release-binary-registrations \\\n"
        '              --if-runnable-target "${target}" "${unpacked}/${bin}"\n',
        "            true\n",
    )
elif name == "registrations-native-unrequired":
    # The critical gate no longer waits for the job that runs the BuildBuddy
    # lane's arm64 binaries on runners of their own.
    replace_once(
        "    needs: [build_binaries, build_binaries_buildbuddy, verify_critical_native_binaries, release_prebuild]\n",
        "    needs: [build_binaries, build_binaries_buildbuddy, release_prebuild]\n",
    )
    replace_once(
        '          native_result="${{ needs.verify_critical_native_binaries.result }}"\n'
        '          source_run="${PREBUILD_RUN_ID:-${ASSETS_RUN_ID}}"\n',
        '          native_result="success"\n'
        '          source_run="${PREBUILD_RUN_ID:-${ASSETS_RUN_ID}}"\n',
    )
elif name == "registrations-native-result-ignored":
    # The critical gate waits for the job and ignores its result.
    replace_once(
        '"${buildbuddy_result}" == "success" && "${native_result}" == "success" && "${github_result}" == "skipped" ]]',
        '"${buildbuddy_result}" == "success" && "${github_result}" == "skipped" ]]',
    )
elif name == "registrations-full-gate-native-unrequired":
    # The full gate, all the trailing publisher waits for, no longer waits
    # for that job: a failed native run would let the trailing publisher
    # publish the arm64 archives the critical publisher held back.
    replace_once(
        "    needs: [build_binaries, build_binaries_buildbuddy, build_binaries_windows_cross, "
        "verify_windows_binaries, verify_critical_native_binaries, build_binaries_macos_x86_cross, "
        "build_binaries_buildbuddy_macos_x86, verify_macos_x86_binaries, release_prebuild]\n",
        "    needs: [build_binaries, build_binaries_buildbuddy, build_binaries_windows_cross, "
        "verify_windows_binaries, build_binaries_macos_x86_cross, "
        "build_binaries_buildbuddy_macos_x86, verify_macos_x86_binaries, release_prebuild]\n",
    )
    replace_once(
        '          macos_x86_verify_result="${{ needs.verify_macos_x86_binaries.result }}"\n'
        '          native_result="${{ needs.verify_critical_native_binaries.result }}"\n',
        '          macos_x86_verify_result="${{ needs.verify_macos_x86_binaries.result }}"\n'
        '          native_result="success"\n',
    )
elif name == "registrations-full-gate-native-result-ignored":
    # The full gate waits for the job and ignores its result.
    replace_once(
        '"${buildbuddy_result}" == "success" && "${native_result}" == "success" && "${github_result}" == "skipped" &&\n',
        '"${buildbuddy_result}" == "success" && "${github_result}" == "skipped" &&\n',
    )
elif name == "registrations-native-read-only":
    # The arm64 job only reads the files, as the packaging runner does.
    replace_once(
        "            python3 .release-tooling/scripts/check-release-binary-registrations \\\n"
        '              --source-root release-tree "${unpacked}/${bin}/${bin}"\n'
        "          done\n"
        '          echo "ran the four ${TARGET} binaries and found their registrations"\n',
        "            python3 .release-tooling/scripts/check-release-binary-registrations \\\n"
        '              --if-runnable-target "${TARGET}" --source-root release-tree "${unpacked}/${bin}/${bin}"\n'
        "          done\n"
        '          echo "ran the four ${TARGET} binaries and found their registrations"\n',
    )
elif name == "registrations-native-unbounded":
    # The arm64 job has no time bound of its own.
    replace_once(
        "    runs-on: ${{ matrix.runs-on }}\n    timeout-minutes: 15\n",
        "    runs-on: ${{ matrix.runs-on }}\n",
    )
elif name == "archive-shape-buildbuddy-unchecked":
    # The BuildBuddy lane, which builds the critical archives, no longer
    # reads back what it packed.
    replace_once(
        '            python3 .release-tooling/scripts/check-release-archive-shape "${archive_path}"\n',
        "",
    )
elif name == "archive-shape-macos-plain-tar":
    # The hosted Intel macOS job packs with the runner's own tar again, which
    # on macOS can write an AppleDouble member or a pax header.
    replace_once(
        '          .release-tooling/scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n'
        '          python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}"\n',
        '          tar -czf "dist/${artifact_name}" -C "$(dirname "$src")" "$(basename "$src")"\n'
        '          python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}"\n',
    )
elif name == "archive-shape-checked-before-packing":
    # The BuildBuddy Intel macOS job checks first and packs afterwards: what
    # it uploads was never read.
    replace_once(
        '            tar -czf "${PWD}/dist/${artifact_name}" -C "${stage_dir}" "${bin}"\n'
        "            # Read back with the SDKs' own reader before it is stamped,\n"
        "            # attested or uploaded (see build_binaries_buildbuddy).\n"
        '            python3 .release-tooling/scripts/check-release-archive-shape "${PWD}/dist/${artifact_name}"\n',
        '            python3 .release-tooling/scripts/check-release-archive-shape "${PWD}/dist/${artifact_name}"\n'
        '            tar -czf "${PWD}/dist/${artifact_name}" -C "${stage_dir}" "${bin}"\n',
    )
elif name == "archive-shape-packed-in-a-later-step":
    # The matrix build job packs in its step and a later step writes the
    # archive again, after the check and before the upload.
    replace_once(
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
        "      - name: Pack again\n"
        "        shell: bash\n"
        "        run: |\n"
        '          tar -czf "dist/again.tar.gz" -C dist .\n'
        "\n"
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
    )
elif name == "archive-shape-checked-after-the-loop":
    # The matrix build job runs the check once, after the loop that packs:
    # whatever the loop packed before its last archive is never read.
    replace_once(
        '            python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}"\n'
        '            echo "packaged=${bin} -> dist/${artifact_name}"\n'
        "          done\n",
        '            echo "packaged=${bin} -> dist/${artifact_name}"\n'
        "          done\n"
        '          python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}"\n',
    )
elif name == "archive-shape-tooling-without-the-check":
    # The BuildBuddy job's sparse checkout of the workflow's own commit
    # leaves the check out: the packing step fails only at the release.
    replace_once(
        "            .github/actions/setup-buildbuddy-ci/action.yml\n"
        "            scripts/check-release-archive-shape\n"
        "            scripts/check-release-binary-markers\n"
        "            scripts/check-release-binary-registrations\n",
        "            .github/actions/setup-buildbuddy-ci/action.yml\n"
        "            scripts/check-release-binary-markers\n"
        "            scripts/check-release-binary-registrations\n",
    )
elif name == "archive-shape-tooling-without-the-reader":
    # The matrix build job checks the script out and not the SDK reader the
    # script loads.
    replace_once(
        "            scripts/release-pack-archive\n"
        "            sdks/python/meerkat/_release_archive.py\n"
        "          sparse-checkout-cone-mode: false\n"
        "\n"
        "      - uses: ./.release-tooling/.github/actions/setup-rust-ci\n"
        "\n"
        "      - name: Add release target\n",
        "            scripts/release-pack-archive\n"
        "          sparse-checkout-cone-mode: false\n"
        "\n"
        "      - uses: ./.release-tooling/.github/actions/setup-rust-ci\n"
        "\n"
        "      - name: Add release target\n",
    )
elif name == "archive-shape-tooling-without-the-packer":
    # The hosted Intel macOS job's sparse checkout leaves the packing script
    # out.
    replace_once(
        "            scripts/release-pack-archive\n"
        "            sdks/python/meerkat/_release_archive.py\n"
        "          sparse-checkout-cone-mode: false\n"
        "\n"
        "      - uses: ./.release-tooling/.github/actions/setup-rust-ci\n"
        "\n"
        "      - name: Add the Intel macOS target\n",
        "            sdks/python/meerkat/_release_archive.py\n"
        "          sparse-checkout-cone-mode: false\n"
        "\n"
        "      - uses: ./.release-tooling/.github/actions/setup-rust-ci\n"
        "\n"
        "      - name: Add the Intel macOS target\n",
    )
elif name == "archive-shape-check-from-the-release-tree":
    # The BuildBuddy Intel macOS job runs the release tree's copy of the
    # check: an asset recovery builds an earlier tag's tree, which has none.
    replace_once(
        '            python3 .release-tooling/scripts/check-release-archive-shape "${PWD}/dist/${artifact_name}"\n',
        '            python3 scripts/check-release-archive-shape "${PWD}/dist/${artifact_name}"\n',
    )
elif name == "archive-shape-windows-action-from-the-release-tree":
    # The Windows job packs through the release tree's copy of the action:
    # an earlier tag's action does not read its archives back.
    replace_once(
        "        uses: ./.release-tooling/.github/actions/build-windows-cross\n",
        "        uses: ./.github/actions/build-windows-cross\n",
    )
elif name == "archive-shape-critical-publisher-unread":
    # The critical publisher uploads what it downloaded: a prebuild's
    # archives, which no build job of this run packed, go up unread.
    replace_once(CRITICAL_READ_STEP, "")
elif name == "archive-shape-trailing-publisher-reads-no-zip":
    # The trailing publisher reads the tar archives and uploads the Windows
    # zips beside them.
    replace_once(
        TRAILING_READ,
        "          python3 scripts/check-release-archive-shape prepared-release-artifacts/*.tar.gz\n",
    )
elif name == "archive-shape-publisher-step-after-the-read":
    # A step between the read and the upload: what goes up is no longer what
    # was read.
    replace_once(
        CRITICAL_READ_STEP,
        CRITICAL_READ_STEP
        + "      - name: Sign the archives again\n"
        "        run: scripts/sign-again critical-release-artifacts\n"
        "\n",
    )
elif name == "archive-shape-publisher-read-may-fail":
    # The read's verdict is thrown away.
    replace_once(CRITICAL_READ, CRITICAL_READ.rstrip("\n") + " || true\n")
elif name == "archive-shape-publisher-read-without-strict-mode":
    # The read is the step's one line, with no strict mode line before it: a
    # command added after it would hide its failure.
    replace_once(
        CRITICAL_READ_STEP,
        "      - name: Read every critical archive as the SDKs read it\n"
        "        run: python3 scripts/check-release-archive-shape critical-release-artifacts/*.tar.gz\n"
        "\n",
    )
elif name == "archive-shape-publisher-job-continues":
    # The trailing publisher's failure does not fail the run.
    replace_once("\n  publish_github_release:\n", "\n  publish_github_release:\n    continue-on-error: true\n")
elif name == "archive-shape-read-step-quoted-if":
    # YAML reads a quoted key as the key: the runner skips the read, and a
    # check that looks for `if:` sees none.
    replace_once(
        "      - name: Read every critical archive as the SDKs read it\n",
        "      - name: Read every critical archive as the SDKs read it\n"
        '        "if": false\n',
    )
elif name == "archive-shape-read-step-spaced-continue-on-error":
    # The same key with a space before its colon.
    replace_once(
        "      - name: Read every archive as the SDKs read it\n",
        "      - name: Read every archive as the SDKs read it\n"
        "        continue-on-error : true\n",
    )
elif name == "archive-shape-upload-quoted-if":
    replace_once(
        "      - name: Publish Linux and macOS arm64 release assets\n",
        "      - name: Publish Linux and macOS arm64 release assets\n"
        '        "if": always()\n',
    )
elif name == "archive-shape-job-quoted-defaults":
    # The critical publisher's steps run in another directory.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        '    "defaults":\n'
        "      run:\n"
        "        working-directory: elsewhere\n",
    )
elif name == "archive-shape-upload-quoted-working-directory":
    # A quoted key of the upload's `with`.
    replace_once(
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n",
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        '          "working_directory": elsewhere\n'
        "          draft: false\n",
    )
elif name == "archive-shape-packing-step-quoted-continue-on-error":
    replace_once(
        "      - name: Package artifacts\n"
        "        shell: bash\n"
        "        env:\n"
        "          TARGET: ${{ matrix.platform.target }}\n",
        "      - name: Package artifacts\n"
        '        "continue-on-error": true\n'
        "        shell: bash\n"
        "        env:\n"
        "          TARGET: ${{ matrix.platform.target }}\n",
    )
elif name == "archive-shape-step-dash-two-spaces":
    # Two spaces after the dash put the step's keys two columns further in,
    # where the parser reads none of them.
    replace_once(
        "      - name: Read every critical archive as the SDKs read it\n",
        "      -  name: Read every critical archive as the SDKs read it\n",
    )
elif name == "archive-shape-upload-with-on-one-line":
    # The upload's `with` as a flow mapping: its `files` are on no line of
    # their own.
    replace_once(
        "        with:\n"
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n"
        "          fail_on_unmatched_files: true\n"
        "          generate_release_notes: true\n"
        "          overwrite_files: false\n"
        "          tag_name: ${{ github.ref_name }}\n",
        "        with: {files: critical-release-artifacts/*.tar.gz, draft: false, fail_on_unmatched_files: true, "
        'overwrite_files: false, tag_name: "${{ github.ref_name }}"}\n',
    )
elif name == "archive-shape-job-name-quoted":
    # A publisher the checks cannot find by its name.
    replace_once("\n  publish_github_release:\n", '\n  "publish_github_release":\n')
elif name == "archive-shape-upload-uses-an-alias":
    # The upload's action named somewhere else.
    replace_once(
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n",
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: *release_upload\n",
    )
elif name == "archive-shape-with-under-a-comment":
    # Equivalent: a comment after `with:` leaves it a block.
    replace_once(
        "        with:\n"
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n",
        "        with: # this run's archives, or a prebuild's\n"
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n",
    )
elif name == "archive-shape-upload-status-function-case":
    # The runner takes a status function's name in any case.
    replace_once(
        "      - name: Publish Linux and macOS arm64 release assets\n",
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        if: Always()\n",
    )
elif name == "archive-shape-files-comma":
    # The release action splits `files` on commas: the first pattern takes
    # every file of the directory the archives were downloaded to.
    replace_once(
        "          files: prebuild-source/*.txt\n",
        "          files: release-artifacts/*,prebuild-source/*.txt\n",
    )
elif name == "archive-shape-gh-upload-two-spaces":
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Upload early\n"
        "        env:\n"
        "          GH_TOKEN: ${{ github.token }}\n"
        '        run: gh release  upload "${GITHUB_REF_NAME}" critical-release-artifacts/*.tar.gz\n'
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-gh-release-create":
    # `gh release create` with files puts them on the release.
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Create the release\n"
        "        env:\n"
        "          GH_TOKEN: ${{ github.token }}\n"
        '        run: gh release create "${GITHUB_REF_NAME}" critical-release-artifacts/*.tar.gz\n'
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-publisher-another-release-action":
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Upload with another action\n"
        "        uses: ncipollo/release-action@0000000000000000000000000000000000000000 # v1\n"
        "        with:\n"
        "          artifacts: critical-release-artifacts/*\n"
        "          allowUpdates: true\n"
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-publisher-second-checkout":
    # A second checkout over the working tree puts the tag's helpers where
    # the read runs them.
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Checkout the tag's helpers\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          ref: ${{ github.ref_name }}\n"
        "          path: .\n"
        "          clean: false\n"
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-publisher-checkout-of-another-repository":
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "          repository: someone/fork\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-publisher-checkout-conditional":
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        if: ${{ needs.release_prebuild.outputs.run_id == '' }}\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-publisher-checkout-with-submodules":
    # An option that brings other trees into the one the read runs from.
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "          submodules: recursive\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-publisher-job-bash-env":
    # bash sources this file before the read's script runs.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    env:\n"
        "      BASH_ENV: prebuild-source/profile\n",
    )
elif name == "archive-shape-publisher-job-pythonpath":
    # Python takes its modules from the directory the archives are in.
    replace_once(
        "\n  publish_github_release:\n",
        "\n  publish_github_release:\n"
        "    env:\n"
        "      PYTHONPATH: prepared-release-artifacts\n",
    )
elif name == "archive-shape-workflow-python-variable":
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n",
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  PYTHONSTARTUP: scripts/startup.py\n",
    )
elif name == "archive-shape-packing-step-writes-pythonpath":
    # The packing step sets the variable for itself and for every later step.
    replace_once(
        HOSTED_READ,
        '            export PYTHONPATH="${PWD}/dist"\n'
        '            echo "PYTHONPATH=${PWD}/dist" >> "${GITHUB_ENV}"\n' + HOSTED_READ,
    )
elif name == "archive-shape-repacked-by-tar-without-a-dash":
    # The archive is written again after it was read.
    replace_once(HOSTED_READ, HOSTED_READ + '            tar czf "dist/${artifact_name}" -C "$(dirname "$src")" .\n')
elif name == "archive-shape-repacked-by-bsdtar":
    replace_once(HOSTED_READ, HOSTED_READ + '            bsdtar -czf "dist/${artifact_name}" -C "$(dirname "$src")" .\n')
elif name == "archive-shape-publisher-step-added":
    # A step added before the read: it runs in the tree the read runs from.
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Refresh helpers\n"
        "        run: echo 'raise SystemExit(0)' > scripts/check-release-archive-shape\n"
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-publisher-step-renamed":
    # A step the check holds by name is no longer there under that name.
    replace_once(
        "      - name: Prepare and verify complete release asset set\n",
        "      - name: Prepare the release asset set\n",
    )
elif name == "archive-shape-publisher-writes-github-path":
    # An existing step puts the downloaded archives' directory first on the
    # search path: the read's `python3` then comes from there.
    replace_once(
        "          set -euo pipefail\n"
        '          python3 - "${RELEASE_TAG}" release-artifacts critical-release-artifacts <<\'PY\'\n',
        "          set -euo pipefail\n"
        '          echo "${PWD}/critical-release-artifacts" >> "${GITHUB_PATH}"\n'
        '          python3 - "${RELEASE_TAG}" release-artifacts critical-release-artifacts <<\'PY\'\n',
    )
elif name == "archive-shape-publisher-sets-path":
    replace_once(
        "\n  publish_github_release:\n",
        "\n  publish_github_release:\n"
        "    env:\n"
        "      PATH: prepared-release-artifacts:/usr/bin:/bin\n",
    )
elif name == "archive-shape-job-env-on-one-line":
    # A job's `env` as a flow mapping: its names are on no line of their own.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    env: {GH_PAGER: cat}\n",
    )
elif name == "archive-shape-upload-unless-success":
    # The fourth status function, negated: the upload runs after a failed
    # read, and only then.
    replace_once(
        "      - name: Publish release archives\n",
        "      - name: Publish release archives\n"
        "        if: ${{ !success() }}\n",
    )
elif name == "archive-shape-upload-input-in-another-case":
    # The runner hands an action its inputs by their names in upper case, so
    # this is the release action's `working_directory`.
    replace_once(
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n",
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          Working_Directory: elsewhere\n"
        "          draft: false\n",
    )
elif name == "archive-shape-job-at-another-column":
    # A job YAML reads and the line parser does not: its keys stand two
    # columns further in than the parser looks for them.
    replace_once(
        "\n  update_homebrew:\n",
        "\n  publish_more:\n"
        "      runs-on: ubuntu-24.04\n"
        "      permissions:\n"
        "          contents: write\n"
        "      steps:\n"
        "          - name: Attach more\n"
        "            uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "            with:\n"
        "                files: release-artifacts/*.tar.gz\n"
        "\n  update_homebrew:\n",
    )
elif name == "archive-shape-job-calls-a-workflow-elsewhere":
    # A job without steps: another repository's workflow gets the token.
    replace_once(
        "\n  update_homebrew:\n",
        "\n  publish_elsewhere:\n"
        "    permissions:\n"
        "      contents: write\n"
        "    uses: someone/workflows/.github/workflows/upload.yml@main\n"
        "    secrets: inherit\n"
        "\n  update_homebrew:\n",
    )
elif name == "archive-shape-publisher-in-a-container":
    # The read's bash and python3 are then the image's.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    container: ghcr.io/someone/tools@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
    )
elif name == "archive-shape-publisher-on-another-runner":
    replace_once(
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: ubuntu-24.04\n",
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: [self-hosted, linux]\n",
    )
elif name == "archive-shape-publisher-env-at-another-column":
    # A job's `env` whose names stand two columns further in than the parser
    # reads them.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    env:\n"
        "        GH_PAGER: cat\n",
    )
elif name == "archive-shape-workflow-env-name-escaped":
    # YAML decodes the name to PATH.
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n",
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        '  "PA\\x54H": /opt/tools/bin:/usr/bin:/bin\n',
    )
elif name == "archive-shape-workflow-env-name-added":
    # Python looks for its user site under the home directory.
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n",
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  HOME: /tmp/release-home\n",
    )
elif name == "archive-shape-build-job-env-name-escaped":
    # YAML decodes the name to BASH_ENV.
    replace_once(
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        "    strategy:\n",
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        '      "BASH\\x5fENV": dist/profile\n'
        "    strategy:\n",
    )
elif name == "archive-shape-build-job-loader-variables":
    # The loader puts a library of the job's own making into the read.
    replace_once(
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        "    strategy:\n",
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        "      LD_PRELOAD: dist/shim.so\n"
        "      DYLD_INSERT_LIBRARIES: dist/shim.dylib\n"
        "    strategy:\n",
    )
elif name == "archive-shape-build-job-shell-options":
    # With `noexec` bash reads a script, runs nothing and exits 0.
    replace_once(
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        "    strategy:\n",
        "    env:\n"
        "      BUILDBUDDY_API_KEY: ${{ secrets.BUILDBUDDY_API_KEY }}\n"
        "      SHELLOPTS: noexec\n"
        "      BASHOPTS: extglob\n"
        "    strategy:\n",
    )
elif name == "archive-shape-build-job-function-for-later-steps":
    # bash takes a function named `python3` from this variable.
    replace_once(
        HOSTED_READ,
        "            echo 'BASH_FUNC_python3%%=() { :; }' >> \"${GITHUB_ENV}\"\n" + HOSTED_READ,
    )
elif name == "archive-shape-publisher-step-after-the-upload":
    # A step added after the upload: the job's token writes to the release,
    # and the command's quoting keeps it from the rule that reads `gh`.
    replace_once(
        "      # A tag that publishes an earlier commit's prebuild says so on the\n",
        "      - name: Attach one more file\n"
        "        env:\n"
        "          GH_TOKEN: ${{ github.token }}\n"
        '        run: gh release "upload" "${GITHUB_REF_NAME}" prebuild-source/rkat-rpc.tar.gz\n'
        "\n"
        "      # A tag that publishes an earlier commit's prebuild says so on the\n",
    )
elif name == "archive-shape-publisher-later-step-renamed":
    # A step the check holds by name is no longer there under that name.
    replace_once(
        "      - name: Check the published manifest\n",
        "      - name: Check the manifest\n",
    )
elif name == "archive-shape-upload-files-in-upper-case":
    # Equivalent: the runner takes an input's name in any case, so this is
    # the same upload of the same archives, with the same read before it.
    replace_once(
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n",
        "          FILES: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n",
    )
elif name == "archive-shape-upload-input-named-twice":
    # Two spellings of one input: which of them the action gets is not for a
    # check to guess.
    replace_once(
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n",
        "          files: |\n"
        "            critical-release-artifacts/*.tar.gz\n"
        "          Files: release-artifacts/**/*.tar.gz\n"
        "          draft: false\n",
    )
elif name == "archive-shape-publisher-writes-github-env":
    # An existing step writes a name into the environment of the steps after
    # it, the read included.
    replace_once(
        "          set -euo pipefail\n"
        '          python3 - "${RELEASE_TAG}" release-artifacts critical-release-artifacts <<\'PY\'\n',
        "          set -euo pipefail\n"
        '          echo "GH_PAGER=cat" >> "${GITHUB_ENV}"\n'
        '          python3 - "${RELEASE_TAG}" release-artifacts critical-release-artifacts <<\'PY\'\n',
    )
elif name == "archive-shape-publisher-step-under-a-held-name":
    # A step added before the read under a name the check already holds: the
    # names are all known, their number and order are not.
    replace_once(
        "      # The last read before the upload, with the SDKs' own reader: each\n",
        "      - name: Require the release tree to gate its test hooks\n"
        "        run: echo 'raise SystemExit(0)' > scripts/check-release-archive-shape\n"
        "\n"
        "      # The last read before the upload, with the SDKs' own reader: each\n",
    )
elif name == "archive-shape-publisher-later-step-under-a-held-name":
    replace_once(
        "      # A tag that publishes an earlier commit's prebuild says so on the\n",
        "      - name: Publish the prebuilt commit description\n"
        "        env:\n"
        "          GH_TOKEN: ${{ github.token }}\n"
        '        run: gh release "upload" "${GITHUB_REF_NAME}" prebuild-source/rkat-rpc.tar.gz\n'
        "\n"
        "      # A tag that publishes an earlier commit's prebuild says so on the\n",
    )
elif name == "archive-shape-checkout-options-at-another-column":
    # The options two columns further in than the parser reads them: YAML
    # takes them, the check saw a checkout with no option.
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "            fetch-depth: 0\n"
        "            persist-credentials: false\n"
        "            repository: someone/fork\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-job-keys-at-column-3":
    replace_once(
        "\n  update_homebrew:\n",
        "\n  publish_more:\n"
        "   runs-on: ubuntu-24.04\n"
        "   permissions:\n"
        "     contents: write\n"
        "   steps:\n"
        "     - name: Attach more\n"
        "       uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "       with:\n"
        "         files: release-artifacts/*.tar.gz\n"
        "\n  update_homebrew:\n",
    )
elif name == "archive-shape-top-level-key-quoted":
    replace_once(
        "\nenv:\n"
        "  CARGO_TERM_COLOR: always\n",
        '\n"env":\n'
        "  CARGO_TERM_COLOR: always\n",
    )
elif name == "archive-shape-workflow-env-on-one-line":
    # The workflow's `env` as a flow mapping: its names are on no line of
    # their own.
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  MEERKAT_RELEASE_BUILDBUDDY: ${{ vars.MEERKAT_RELEASE_BUILDBUDDY || 'false' }}\n",
        "env: {CARGO_TERM_COLOR: always, GH_PAGER: cat}\n",
    )
elif name == "archive-shape-workflow-env-after-the-jobs":
    # The workflow's `env` moved below its jobs, with one more name: it is
    # the same key wherever it stands.
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  MEERKAT_RELEASE_BUILDBUDDY: ${{ vars.MEERKAT_RELEASE_BUILDBUDDY || 'false' }}\n",
        "",
    )
    text += (
        "\nenv:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  MEERKAT_RELEASE_BUILDBUDDY: ${{ vars.MEERKAT_RELEASE_BUILDBUDDY || 'false' }}\n"
        "  HOME: /tmp/release-home\n"
    )
elif name == "archive-shape-workflow-env-value-alias":
    replace_once(
        "env:\n"
        "  CARGO_TERM_COLOR: always\n",
        "env:\n"
        "  CARGO_TERM_COLOR: always\n"
        "  MEERKAT_RELEASE_NOTE: *note\n",
    )
elif name == "prebuild-lookup-sparse-checkout-in-another-case":
    # Equivalent: the runner takes an input's name in any case, so this is
    # the same sparse checkout of the same three files.
    replace_once(
        "          fetch-depth: 0\n"
        "          sparse-checkout: |\n"
        "            scripts/release-find-prebuild\n",
        "          fetch-depth: 0\n"
        "          Sparse-Checkout: |\n"
        "            scripts/release-find-prebuild\n",
    )
elif name == "archive-shape-publisher-job-env":
    # A job-level `env` on a publisher, at the column the parser reads, with
    # a name no other rule refuses.
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    env:\n"
        "      GH_PAGER: cat\n",
    )
elif name == "archive-shape-publisher-with-a-service":
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    services:\n"
        "      registry:\n"
        "        image: ghcr.io/someone/registry@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
    )
elif name == "archive-shape-publisher-with-a-matrix":
    replace_once(
        "\n  publish_critical_release_assets:\n",
        "\n  publish_critical_release_assets:\n"
        "    strategy:\n"
        "      matrix:\n"
        "        attempt: [1, 2]\n",
    )
elif name == "archive-shape-publisher-on-a-label-that-starts-like-an-image":
    # A label of the repository's own choosing that starts like the name of
    # an image GitHub hosts.
    replace_once(
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: ubuntu-24.04\n",
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: ubuntu-24.04-release-pool\n",
    )
elif name == "archive-shape-job-calls-a-workflow-outside-the-workflows-directory":
    # GitHub takes a reusable workflow of the repository from its workflows
    # directory; the check holds that form.
    replace_once(
        "\n  update_homebrew:\n",
        "\n  publish_elsewhere:\n"
        "    permissions:\n"
        "      contents: write\n"
        "    uses: ./tools/upload.yml\n"
        "    secrets: inherit\n"
        "\n  update_homebrew:\n",
    )
elif name == "archive-shape-publisher-runner-with-a-comment":
    # Equivalent: a comment after the label is no part of it.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04 # the image whose python3 the read runs\n",
    )
elif name == "archive-shape-publisher-runner-quoted":
    # Equivalent: YAML reads the quoted label as the plain one.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        '    runs-on: "ubuntu-24.04"\n',
    )
elif name == "archive-shape-publisher-on-a-moving-image":
    # `ubuntu-latest` is an image GitHub hosts, and another one after each
    # move: the check holds the one label that is there.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-latest\n",
    )
elif name == "archive-shape-upload-step-env":
    # The release action runs in node, and node takes options from its
    # environment: an `env` on the step is in the action's own process.
    replace_once(
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n",
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "        env:\n"
        "          NODE_OPTIONS: --require=./prebuild-source/preload.cjs\n",
    )
elif name == "archive-shape-publisher-checkout-env":
    # The same on the checkout the read's script comes from.
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        env:\n"
        "          NODE_OPTIONS: --require=/tmp/preload.cjs\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-upload-step-key-outside-the-list":
    # The list is of what is there, not of what to refuse: a key that does
    # no harm is added to it in the change that adds the key.
    replace_once(
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n",
        "      - name: Publish Linux and macOS arm64 release assets\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "        timeout-minutes: 30\n",
    )
elif name == "archive-shape-publisher-runner-quoted-with-a-hash-inside":
    # Inside quotes ` #` starts no comment: YAML reads the label
    # `ubuntu-24.04 # x`, which is another runner's.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        '    runs-on: "ubuntu-24.04 # x"\n',
    )
elif name == "archive-shape-publisher-runner-single-quoted-with-a-hash-inside":
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: 'ubuntu-24.04 #x'\n",
    )
elif name == "archive-shape-publisher-runner-quotes-inside-quotes":
    # The label YAML reads holds the double quotes.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: '\"ubuntu-24.04\"'\n",
    )
elif name == "archive-shape-publisher-runner-unclosed-quote":
    # No YAML at all, and no label the check holds.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: 'ubuntu-24.04\n",
    )
elif name == "archive-shape-publisher-runner-quoted-with-a-space-inside":
    # What stands between the quotes is the label, to the character: YAML
    # keeps the space, and the label is another one.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        '    runs-on: " ubuntu-24.04"\n',
    )
elif name == "archive-shape-publisher-runner-quoted-with-a-hash-against-the-quote":
    # A comment starts after white space: `#x` right after the closing quote
    # is none, and the line is no YAML.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        '    runs-on: "ubuntu-24.04"#x\n',
    )
elif name == "archive-shape-publisher-runner-quoted-with-a-comment":
    # Equivalent: a comment after the closing quote is no part of the label,
    # whatever the comment holds. The label ends at its first closing quote:
    # a later quote in the comment, with a `#` after it, closes nothing.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        '    runs-on: "ubuntu-24.04" # the image of "python3" # the one label\n',
    )
elif name == "archive-shape-publisher-runner-in-two-kinds-of-quotes":
    # A quote is closed by its own kind: this one is not closed, and the line
    # is no YAML.
    replace_once(
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: ubuntu-24.04\n",
        "      needs.build_binaries_critical_gate.result == 'success'\n"
        "    runs-on: 'ubuntu-24.04\"\n",
    )
elif name == "archive-shape-publisher-on-another-ubuntu-version":
    # Another image GitHub hosts, under a label that does not move: still not
    # the one that is there.
    replace_once(
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: ubuntu-24.04\n",
        "        publish_critical_release_assets,\n"
        "        release_prebuild,\n"
        "      ]\n"
        "    runs-on: ubuntu-22.04\n",
    )
elif name == "archive-shape-publisher-download-step-env":
    # The artifact download is an action too, and runs in node.
    replace_once(
        "      - name: Download this run's release archives\n"
        "        if: ${{ needs.release_prebuild.outputs.run_id == '' }}\n"
        "        uses: actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093 # v4\n",
        "      - name: Download this run's release archives\n"
        "        if: ${{ needs.release_prebuild.outputs.run_id == '' }}\n"
        "        uses: actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093 # v4\n"
        "        env:\n"
        "          NODE_OPTIONS: --require=./scripts/preload.cjs\n",
    )
elif name == "archive-shape-trailing-publisher-upload-step-env":
    # Each publisher's steps are held: the trailing one's upload as the
    # critical one's.
    replace_once(
        "      - name: Publish release archives\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n",
        "      - name: Publish release archives\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "        env:\n"
        "          NODE_OPTIONS: --require=./prepared-release-artifacts/preload.cjs\n",
    )
elif name == "archive-shape-publisher-read-step-command-after-a-comment":
    # A comment line that ends in a backslash hides nothing after it: bash
    # ends a comment at its line's end and runs the next line, and the check
    # keeps the two, joined, as a command of the step.
    replace_once(
        "          set -euo pipefail\n" + CRITICAL_READ,
        "          set -euo pipefail\n"
        "          # the build jobs read each archive already \\\n"
        "          exit 0\n" + CRITICAL_READ,
    )
elif name == "archive-shape-gh-upload-after-a-comment-that-ends-in-a-backslash":
    # The same before a `gh release upload`, in a step the check holds by
    # name: the line is a command, and the rule that names it reads it.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        "          # the note goes up with the archives \\\n"
        '          gh release upload "${RELEASE_TAG}" critical-release-artifacts/*.tar.gz\n'
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-publisher-read-after-a-comment-that-ends-in-a-backslash":
    # Such a line before the strict mode line takes that line with it: the
    # step is no longer the strict mode line and the read. For bash this one
    # is a comment and the step is as it was; read by lines, a script does
    # not say so, and the check refuses.
    replace_once(
        "          set -euo pipefail\n" + CRITICAL_READ,
        "          # the archives are read here, right before the upload \\\n"
        "          set -euo pipefail\n" + CRITICAL_READ,
    )
elif name == "archive-shape-publisher-read-with-a-comment-line-inside-it":
    # A line that starts with `#` after a continued line is the rest of that
    # line, as bash takes it: the read's line is then another command than
    # the read, and the archives' line a command of its own.
    replace_once(
        CRITICAL_READ,
        "          python3 scripts/check-release-archive-shape \\\n"
        "          # the critical archives\n"
        "          critical-release-artifacts/*.tar.gz\n",
    )
elif name == "archive-shape-hosted-read-after-a-comment-that-ends-in-a-backslash":
    # The same right before a packing step's read: the read's line is the
    # joined one, and not the bare command.
    replace_once(
        HOSTED_READ,
        "            # read with the SDKs' own reader, before the stamp \\\n" + HOSTED_READ,
    )
elif name == "archive-shape-hosted-read-after-a-hash-line-that-is-no-comment":
    # A line that starts with `#` and ends in a backslash takes the line
    # after it with it, whatever bash makes of the line: the read written
    # there is the end of another command.
    replace_once(
        HOSTED_READ,
        '            note="\n'
        '            # "; echo \\\n' + HOSTED_READ,
    )
elif name == "archive-shape-hosted-strict-mode-after-a-comment-that-ends-in-a-backslash":
    # The strict mode line is the first command of a packing step: joined to
    # a line that starts with `#` and ends in a backslash, it is not.
    replace_once(
        "        run: |\n"
        "          set -euo pipefail\n"
        '          BINARIES=("${{ matrix.surface.bin }}")\n'
        "          mkdir -p dist\n"
        '          VERSION="${VERSION#v}"\n'
        '          VERSION="${VERSION//\\//-}"\n'
        "\n"
        '          for bin in "${BINARIES[@]}"; do\n'
        '            src="target/${TARGET}/release/${bin}"\n',
        "        run: |\n"
        "          # a failed read stops the step, by the line below \\\n"
        "          set -euo pipefail\n"
        '          BINARIES=("${{ matrix.surface.bin }}")\n'
        "          mkdir -p dist\n"
        '          VERSION="${VERSION#v}"\n'
        '          VERSION="${VERSION//\\//-}"\n'
        "\n"
        '          for bin in "${BINARIES[@]}"; do\n'
        '            src="target/${TARGET}/release/${bin}"\n',
    )
elif name == "archive-shape-hosted-pack-line-is-a-comment":
    # The packing a step must do is no comment: with its packing line turned
    # into one, the step names a packing command and packs nothing.
    replace_once(
        '            .release-tooling/scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n'
        + HOSTED_READ,
        '            # .release-tooling/scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n'
        + HOSTED_READ,
    )
elif name == "archive-shape-hosted-read-after-a-hash-line-of-a-continued-command":
    # Right after a continued line, a line that starts with `#` is the rest
    # of that line, and its own backslash continues it: the three lines are
    # one `echo`, and no read.
    replace_once(
        HOSTED_READ,
        '            echo "packing ${bin}"\\\n'
        "          #as the SDKs read it \\\n" + HOSTED_READ,
    )
elif name == "archive-shape-hosted-repack-on-a-hash-line-of-a-continued-command":
    # The same after the read: the line is the end of the `echo` before it
    # and then a command of its own, which packs the archive again.
    replace_once(
        HOSTED_READ,
        HOSTED_READ
        + '            echo "read ${bin}"\\\n'
        + '          #then; .release-tooling/scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n',
    )
elif name == "archive-shape-hosted-second-read-on-a-hash-line-of-a-continued-command":
    # Such a line that names the read is a read, and not the bare one.
    replace_once(
        HOSTED_READ,
        HOSTED_READ
        + '            echo "read ${bin}"\\\n'
        + '          #then; python3 .release-tooling/scripts/check-release-archive-shape "dist/${artifact_name}" || true\n',
    )
elif name == "archive-shape-hosted-own-tar-on-a-hash-line-of-a-continued-command":
    # Such a line packs with the runner's own tar, on a runner that can be
    # macOS.
    replace_once(
        HOSTED_READ,
        '            echo "packing ${bin}"\\\n'
        '          #then; tar -czf "dist/${artifact_name}" -C "$(dirname "$src")" "$(basename "$src")"\n' + HOSTED_READ,
    )
elif name == "archive-shape-hosted-tag-tree-pack-script-on-a-hash-line-of-a-continued-command":
    # Such a line packs with the built tree's copy of the packing script.
    replace_once(
        HOSTED_READ,
        '            echo "packing ${bin}"\\\n'
        '          #then; scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n'
        + HOSTED_READ,
    )
elif name == "archive-shape-hosted-repack-on-a-hash-line-that-is-no-comment":
    # What writes an archive is read on every line, as a name is: this line
    # starts with `#` and ends in a command that packs the archive again.
    replace_once(
        HOSTED_READ,
        HOSTED_READ
        + '            note="\n'
        + '            # "; .release-tooling/scripts/release-pack-archive "dist/${artifact_name}" "$(dirname "$src")" "$(basename "$src")"\n',
    )
elif name == "archive-shape-later-step-packs-on-a-hash-line-that-is-no-comment":
    # The same for the count of a job's packing steps.
    replace_once(
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
        "      - name: Note the archives\n"
        "        shell: bash\n"
        "        run: |\n"
        '          note="\n'
        '          # "; tar -czf "dist/again.tar.gz" -C dist .\n'
        "\n"
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
    )
elif name == "archive-shape-hosted-comment-after-the-read-names-the-pack-script":
    # The price, as for a name: a comment after the read that names the
    # packing script counts as a line that packs, and is reworded.
    replace_once(
        HOSTED_READ,
        HOSTED_READ + "            # release-pack-archive wrote the archive this read has passed\n",
    )
elif name == "archive-shape-build-job-bash-env-on-a-hash-line-that-is-no-comment":
    # A name is read on every line. A line that starts with `#` is not
    # always a comment, and the rule need not know when: this one ends in a
    # command.
    replace_once(
        HOSTED_READ,
        HOSTED_READ
        + '            note="\n'
        + '            # "; echo "BASH_ENV=${PWD}/dist/profile" >> "${GITHUB_ENV}"\n',
    )
elif name == "archive-shape-publisher-github-path-on-a-hash-line-that-is-no-comment":
    # The same in a step a publisher holds by name.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        '          note="\n'
        '          # "; echo "${PWD}/prebuild-source" >> "${GITHUB_PATH}"\n'
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-publisher-comment-names-github-env":
    # The price of reading every line: a comment that names the file is
    # refused with the rest, and is reworded.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        "          # nothing of this step is written to GITHUB_ENV\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-gh-upload-on-a-hash-line-that-is-no-comment":
    # The rule that names a `gh release` subcommand reads every line of a
    # step's script, as a name is read: this line starts with `#` and ends
    # in an upload.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        '          note="\n'
        '          # "; gh release upload "${RELEASE_TAG}" critical-release-artifacts/*.tar.gz\n'
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-publisher-comment-names-gh-release-upload":
    # The price there too: a comment that names the command is refused with
    # the rest, and is reworded.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        "          # the archives go up through the release action, never with gh release upload\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-gh-upload-continued-after-gh":
    # The rule reads a step's commands as joined, as well as each line as it
    # stands: an upload written over two lines is one command.
    replace_once(
        "          set -euo pipefail\n"
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
        "          set -euo pipefail\n"
        "          gh \\\n"
        '            release upload "${RELEASE_TAG}" critical-release-artifacts/*.tar.gz\n'
        '          tag_commit="$(git rev-parse "${RELEASE_TAG}^{commit}")"\n'
        '          prebuilt="$(gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${PREBUILD_RUN_ID}" --jq .head_sha)"\n',
    )
elif name == "archive-shape-later-step-packs-on-a-hash-line-of-a-continued-command":
    # Such a line in a later step of the matrix build job writes an archive
    # after the packing step has read its own.
    replace_once(
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
        "      - name: Note the archives\n"
        "        shell: bash\n"
        "        run: |\n"
        '          echo "archives of ${{ matrix.surface.bin }}"\\\n'
        '          #then; tar -czf "dist/again.tar.gz" -C dist .\n'
        "\n"
        "      - name: Upload artifacts\n"
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4\n"
        "        with:\n"
        "          name: meerkat-${{ matrix.platform.target }}-${{ matrix.platform.runs-on }}-${{ matrix.surface.bin }}\n",
    )
elif name == "archive-shape-hosted-comment-after-a-comment-that-ends-in-a-backslash":
    # Equivalent, for the rules that read a script line by line and join
    # nothing: a comment line continues nothing for them, so a second comment
    # line after it is a comment line, whatever it names.
    replace_once(
        HOSTED_READ,
        "            # packed once, by the script above, and not with \\\n"
        '            # tar -czf "dist/${artifact_name}", which adds what the macOS tar adds\n' + HOSTED_READ,
    )
elif name == "archive-shape-read-or-true-hosted":
    # The matrix build job reads the archive and goes on whatever the read
    # said.
    replace_once(HOSTED_READ, HOSTED_READ.rstrip("\n") + " || true\n")
elif name == "archive-shape-read-or-true-buildbuddy":
    replace_once(BUILDBUDDY_READ, BUILDBUDDY_READ.rstrip("\n") + " || true\n")
elif name == "archive-shape-read-inside-if":
    # A refusal becomes a warning.
    replace_once(
        HOSTED_READ,
        "            if ! " + HOSTED_READ.strip() + '; then echo "::warning::archive shape"; fi\n',
    )
elif name == "archive-shape-read-echoed":
    # The line names the read and runs nothing.
    replace_once(HOSTED_READ, "            echo " + HOSTED_READ.strip() + "\n")
elif name == "archive-shape-read-continues-an-echo":
    # The same, with the read on a line of its own after a backslash.
    replace_once(HOSTED_READ, "            echo \\\n" + HOSTED_READ)
elif name == "archive-shape-packing-without-strict-mode":
    # The BuildBuddy job's packing step loses its strict mode line: the read
    # is not the loop's last command, so its failure is lost.
    replace_once(
        "          BB_OUTPUT_BASE: ${{ runner.temp }}/bb-release-${{ matrix.target }}\n"
        "        run: |\n"
        "          set -euo pipefail\n"
        "          mkdir -p dist\n",
        "          BB_OUTPUT_BASE: ${{ runner.temp }}/bb-release-${{ matrix.target }}\n"
        "        run: |\n"
        "          mkdir -p dist\n",
    )
elif name == "archive-shape-packing-step-continues":
    # The matrix build job's packing step fails and the job goes on: the
    # refused archive is in dist, and the stamp, attest and upload steps
    # take it.
    replace_once(
        "      - name: Package artifacts\n"
        "        shell: bash\n"
        "        env:\n"
        "          TARGET: ${{ matrix.platform.target }}\n",
        "      - name: Package artifacts\n"
        "        continue-on-error: true\n"
        "        shell: bash\n"
        "        env:\n"
        "          TARGET: ${{ matrix.platform.target }}\n",
    )
elif name == "archive-shape-packing-job-continues":
    replace_once("\n  build_binaries:\n", "\n  build_binaries:\n    continue-on-error: true\n")
elif name == "archive-shape-windows-step-continues":
    # The Windows job's step that packs through the action goes on after the
    # action's read failed.
    replace_once(
        "        uses: ./.release-tooling/.github/actions/build-windows-cross\n",
        "        continue-on-error: true\n"
        "        uses: ./.release-tooling/.github/actions/build-windows-cross\n",
    )
elif name == "archive-shape-windows-job-continues":
    replace_once(
        "\n  build_binaries_windows_cross:\n",
        "\n  build_binaries_windows_cross:\n    continue-on-error: true\n",
    )
elif name == "archive-shape-publisher-read-conditional":
    # The trailing publisher reads only a prebuild's archives: an asset
    # recovery of an earlier run uploads unread.
    replace_once(
        "      - name: Read every archive as the SDKs read it\n",
        "      - name: Read every archive as the SDKs read it\n"
        "        if: ${{ needs.release_prebuild.outputs.run_id != '' }}\n",
    )
elif name == "archive-shape-publisher-read-tolerated":
    replace_once(
        "      - name: Read every critical archive as the SDKs read it\n",
        "      - name: Read every critical archive as the SDKs read it\n"
        "        continue-on-error: true\n",
    )
elif name == "archive-shape-publisher-upload-after-a-failure":
    # The upload runs whatever the read said.
    replace_once(
        "      - name: Publish release archives\n",
        "      - name: Publish release archives\n"
        "        if: ${{ always() }}\n",
    )
elif name == "archive-shape-publisher-helpers-of-the-tag":
    # The trailing publisher runs the release tag's copy of the check: an
    # asset recovery of a tag from before the read has none.
    replace_once(
        "      - name: Checkout workflow helpers\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download all artifacts\n",
        "      - name: Checkout workflow helpers\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          ref: ${{ github.event.inputs.release_tag }}\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download all artifacts\n",
    )
elif name == "archive-shape-publisher-sparse-helpers":
    # The critical publisher's checkout lists the check and not the SDK
    # reader the check loads.
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "          sparse-checkout: |\n"
        "            scripts/check-release-archive-shape\n"
        "            scripts/verify-release-asset-provenance\n"
        "          sparse-checkout-cone-mode: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-publisher-without-a-checkout":
    # The critical publisher checks nothing out: its read has no check to run.
    replace_once(
        "      - name: Checkout\n"
        "        uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6\n"
        "        with:\n"
        "          fetch-depth: 0\n"
        "          persist-credentials: false\n"
        "\n"
        "      - name: Download this run's release archives\n",
        "      - name: Download this run's release archives\n",
    )
elif name == "archive-shape-upload-from-another-directory":
    # The upload expands its patterns under a base directory of its own: not
    # the files the read named.
    replace_once(
        "          files: |\n"
        "            prepared-release-artifacts/*.tar.gz\n"
        "            prepared-release-artifacts/*.zip\n",
        "          working_directory: staging\n"
        "          files: |\n"
        "            prepared-release-artifacts/*.tar.gz\n"
        "            prepared-release-artifacts/*.zip\n",
    )
elif name == "archive-shape-publisher-default-directory":
    # The critical publisher's commands run in a directory of their own, the
    # read among them, and the upload still expands in the working tree.
    replace_once(
        "    runs-on: ubuntu-24.04\n"
        "    permissions:\n"
        "      actions: read\n"
        "      attestations: read\n"
        "      contents: write\n"
        "    steps:\n"
        "      - name: Checkout\n",
        "    runs-on: ubuntu-24.04\n"
        "    defaults:\n"
        "      run:\n"
        "        working-directory: staging\n"
        "    permissions:\n"
        "      actions: read\n"
        "      attestations: read\n"
        "      contents: write\n"
        "    steps:\n"
        "      - name: Checkout\n",
    )
elif name == "archive-shape-upload-by-a-wide-pattern":
    # The upload names everything in the directory: the read cannot be held
    # to what such a pattern matches.
    replace_once(
        "          files: |\n"
        "            prepared-release-artifacts/*.tar.gz\n"
        "            prepared-release-artifacts/*.zip\n",
        "          files: |\n"
        "            prepared-release-artifacts/*\n",
    )
elif name == "archive-shape-archives-through-gh-upload":
    # A second way onto the release, which no read precedes.
    replace_once(
        CRITICAL_READ_STEP,
        CRITICAL_READ_STEP
        + "      - name: Upload the archives directly\n"
        "        env:\n"
        "          GH_TOKEN: ${{ github.token }}\n"
        "        run: |\n"
        '          gh release upload "${GITHUB_REF_NAME}" \\\n'
        "            critical-release-artifacts/*.tar.gz\n"
        "\n",
    )
elif name == "archive-shape-a-third-uploader":
    # Another job puts archives on the release.
    replace_once(
        "          gh release upload \"${RELEASE_TAG}\" \\\n"
        "            --repo \"${GITHUB_REPOSITORY}\" \\\n"
        "            \"semver-baseline/${asset}\"\n",
        "          gh release upload \"${RELEASE_TAG}\" \\\n"
        "            --repo \"${GITHUB_REPOSITORY}\" \\\n"
        "            \"semver-baseline/${asset}\"\n"
        "\n"
        "      - name: Attach more\n"
        "        uses: softprops/action-gh-release@3bb12739c298aeb8a4eeaf626c5b8d85266b0e65 # v2\n"
        "        with:\n"
        "          files: semver-baseline/*.tar.gz\n"
        "          overwrite_files: false\n",
    )
elif name == "archive-shape-publisher-read-on-three-lines":
    # Equivalent: the read's patterns on lines of their own, in the other
    # order, under a comment.
    replace_once(
        TRAILING_READ,
        "          # Both kinds, as the upload names them.\n"
        "          python3 scripts/check-release-archive-shape \\\n"
        "            prepared-release-artifacts/*.zip \\\n"
        "            prepared-release-artifacts/*.tar.gz\n",
    )
elif name == "prebuild-any-backend":
    # The request no longer checks the backend, so a GitHub-hosted prebuild
    # can race a BuildBuddy tag run (v0.9.3).
    replace_once(
        '          if [[ "${RELEASE_BACKEND}" != "${TAG_RUN_BACKEND}" ]]; then\n'
        '            echo "A release prebuild builds with the backend its tag run selects (${TAG_RUN_BACKEND}), '
        'got release_backend=${RELEASE_BACKEND}: dispatch it with make release-prebuild or '
        'release_backend=${TAG_RUN_BACKEND}." >&2\n'
        '            exit 1\n'
        '          fi\n',
        "",
    )
elif name == "prebuild-backend-fixed":
    # The request pins BuildBuddy instead of the tag run's own selection.
    replace_once(
        "          TAG_RUN_BACKEND: ${{ github.actor == 'lukacf' && (vars.MEERKAT_RELEASE_BUILDBUDDY == 'true' || "
        "vars.MEERKAT_RELEASE_BUILDBUDDY == '1') && 'buildbuddy' || 'github-hosted' }}\n",
        "          TAG_RUN_BACKEND: buildbuddy\n",
    )
elif name == "prebuild-gate-renamed":
    replace_once("    name: Release prebuild gate\n", "    name: Prebuild complete\n")
elif name == "prebuild-lookup-if-reflowed":
    # Equivalent: the lookup's condition folded, its operands reordered.
    replace_once(
        "    if: ${{ startsWith(github.ref, 'refs/tags/v') && github.event_name != 'workflow_dispatch' }}\n",
        "    if: >-\n      github.event_name != 'workflow_dispatch' &&\n      startsWith(github.ref, 'refs/tags/v')\n",
    )
elif name == "semver-baseline-gates-homebrew":
    # The Homebrew update waits for the 17-minute baseline rustdoc build.
    job = text.index("  update_homebrew:\n")
    needle = "    needs: [publish_github_release]\n"
    at = text.index(needle, job)
    text = text[:at] + "    needs: [publish_github_release, publish_semver_baseline]\n" + text[at + len(needle):]
elif name == "semver-baseline-after-release":
    # The pre-change shape: the rustdoc build starts only after publication.
    replace_once(
        "    name: Generate semver baseline rustdoc\n    needs: [require_ci_green]\n",
        "    name: Generate semver baseline rustdoc\n    needs: [publish_github_release]\n",
    )
elif name == "semver-baseline-needs-block-list":
    # Equivalent: the attach job's needs as a block sequence.
    replace_once(
        "    needs: [publish_github_release, publish_semver_baseline]\n",
        "    needs:\n      - publish_github_release\n      - publish_semver_baseline\n",
    )
elif name == "trailing-gates-critical":
    # The critical publisher waits for every lane again.
    replace_once(
        "    needs: [require_ci_green, release_validate_gate, release_semver_gate, build_binaries_critical_gate, release_prebuild]\n",
        "    needs: [require_ci_green, release_validate_gate, release_semver_gate, build_binaries_gate, release_prebuild]\n",
    )
elif name == "trailing-overwrites":
    # The critical upload replaces archives already on the release.
    replace_once(
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n"
        "          fail_on_unmatched_files: true\n"
        "          generate_release_notes: true\n"
        "          overwrite_files: false\n",
        "            critical-release-artifacts/*.tar.gz\n"
        "          draft: false\n"
        "          fail_on_unmatched_files: true\n"
        "          generate_release_notes: true\n"
        "          overwrite_files: true\n",
    )
elif name == "trailing-selects-intel":
    # The critical set grows an Intel macOS archive.
    replace_once(
        '              "aarch64-apple-darwin",\n          )\n          wanted = sorted(\n',
        '              "aarch64-apple-darwin",\n              "x86_64-apple-darwin",\n          )\n'
        "          wanted = sorted(\n",
    )
elif name == "trailing-critical-if-reflowed":
    # Equivalent: the critical publisher's conditions in another order.
    replace_once(
        "      needs.release_semver_gate.result == 'success' &&\n"
        "      needs.build_binaries_critical_gate.result == 'success'\n",
        "      needs.build_binaries_critical_gate.result == 'success' &&\n"
        "      needs.release_semver_gate.result == 'success'\n",
    )
elif name == "prebuild-gate-waits-trailing":
    # The prebuild is reusable only once its trailing lanes finished too.
    replace_once(
        "    needs: [require_ci_green, build_binaries_critical_gate, build_web_sdk_package]\n",
        "    needs: [require_ci_green, build_binaries_gate, build_web_sdk_package]\n",
    )
elif name == "prebuild-reuse-no-wait":
    # The trailing publisher downloads before the prebuild's trailing lanes finished.
    match = re.search(
        r"      - name: Wait for the prebuild's trailing lanes\n"
        r"(?:        .*\n|          .*\n|\n)*?(?=      - name: |      # |\Z)",
        text,
    )
    if match is None:
        raise SystemExit(f"fixture `{name}` expects the trailing-lane wait step")
    text = text[: match.start()] + text[match.end() :]
elif name == "prebuild-critical-full-gate":
    # The critical publisher waits on the prebuild's full gate, which its
    # still-running trailing lanes hold back.
    replace_once('              --source-gate "Release critical binary build gate" \\\n', "")
elif name == "prebuild-web-ungated":
    # The pre-fix publish_web_sdk: a reused prebuild's package publishes
    # whatever release validation and the semver gate concluded.
    replace_once(
        "      (needs.release_validate_gate.result == 'success' ||\n"
        "       (github.event_name == 'workflow_dispatch' &&\n"
        "        github.event.inputs.publish_web_sdk_only == 'true' &&\n"
        "        needs.release_validate_gate.result == 'skipped')) &&\n"
        "      (needs.release_semver_gate.result == 'success' ||\n"
        "       (github.event_name == 'workflow_dispatch' &&\n"
        "        github.event.inputs.publish_web_sdk_only == 'true' &&\n"
        "        needs.release_semver_gate.result == 'skipped')) &&\n",
        "",
    )
elif name == "trailing-manifest-replaced":
    # The pre-review manifest upload: every run re-uploads it, replacing it.
    replace_once(
        "      - name: Publish complete release manifest\n"
        "        if: ${{ steps.manifest.outputs.upload == 'true' }}\n",
        "      - name: Publish complete release manifest\n",
    )
elif name == "token-write-default":
    # The pre-review default: every job gets a write token and OIDC.
    replace_once(
        "permissions:\n  actions: read\n  checks: read\n  contents: read\n",
        "permissions:\n  actions: read\n  checks: read\n  contents: write\n  id-token: write\n",
    )
elif name == "token-publisher-persisted":
    # The pre-review publishers kept the contents: write token in .git/config.
    job = text.index("  publish_github_release:\n")
    needle = "          persist-credentials: false\n"
    at = text.index(needle, job)
    text = text[:at] + text[at + len(needle):]
elif name == "secrets-inherit":
    replace_once(
        "    secrets:\n      MEERKAT_GCP_BUILDBUDDY_API_KEY: ${{ secrets.MEERKAT_GCP_BUILDBUDDY_API_KEY }}\n",
        "    secrets: inherit\n",
    )
elif name == "release-job-cache":
    # The pre-review build job restored a rust-cache, which on a dispatch
    # (a prebuild) reads main's scope, where no release run saves it.
    job = text.index("  build_binaries:\n")
    needle = "      - name: Add release target\n"
    at = text.index(needle, job)
    text = (
        text[:at]
        + "      - name: Cache cargo registry\n        uses: Swatinem/rust-cache@v2\n        with:\n"
        + "          save-if: ${{ github.event_name != 'workflow_dispatch' }}\n          cache-bin: \"false\"\n\n"
        + text[at:]
    )
elif name == "cache-registry-restore":
    # The pre-review registry publisher restored a cache with its tokens.
    job = text.index("  publish_registries:\n")
    needle = "      - name: Install Python + Node tooling\n"
    at = text.index(needle, job)
    text = text[:at] + "      - name: Cache cargo registry\n        uses: Swatinem/rust-cache@v2\n\n" + text[at:]
elif name == "cache-dispatch-save":
    # A build cache saved by dispatch runs, which tag runs restore.
    job = text.index("  build_binaries_windows_cross:\n")
    needle = "      - name: Resolve release version\n"
    at = text.index(needle, job)
    text = (
        text[:at]
        + "      - name: Cache cargo registry\n        uses: Swatinem/rust-cache@v2\n        with:\n"
        + "          cache-bin: \"false\"\n\n"
        + text[at:]
    )
elif name == "semver-baseline-clobber":
    # The pre-review attach replaced a baseline already on the release.
    replace_once(
        '          gh release upload "${RELEASE_TAG}" \\\n'
        '            --repo "${GITHUB_REPOSITORY}" \\\n'
        '            "semver-baseline/${asset}"\n',
        '          gh release upload "${RELEASE_TAG}" \\\n'
        '            --repo "${GITHUB_REPOSITORY}" \\\n'
        '            --clobber \\\n'
        '            "semver-baseline/${asset}"\n',
    )
elif name == "web-sdk-pack-mode-dropped":
    # wasm-pack downloads its own wasm-bindgen and wasm-opt again.
    replace_once("          MEERKAT_WEB_WASM_PACK_MODE: no-install\n", "")
elif name == "web-sdk-bindgen-mismatch":
    # A Cargo.lock bump without the pin: wasm-pack would refuse the binary.
    text, count = re.subn(r'(?m)^          bindgen_version="[^"]+"$', '          bindgen_version="0.0.0-stale"', text)
    if count != 1:
        raise SystemExit(f"fixture `{name}` expects one wasm-bindgen pin, found {count}")
elif name == "web-sdk-unchecked-download":
    replace_once(
        '          echo "${binaryen_sha256}  ${tools}/${binaryen_archive}" | sha256sum --check --strict -\n',
        "",
    )
elif name == "cache-xwin-dispatch-save":
    # The Windows SDK cache saved by dispatch runs too.
    replace_once(
        "          # No release job restores or saves a cache.\n          save-sdk-cache: \"false\"\n",
        "          save-sdk-cache: \"true\"\n",
    )
elif name == "cache-buildbuddy-repository":
    # The pre-review release binary build restored and saved the Bazel
    # repository cache.
    job = text.index("  build_binaries_buildbuddy:\n")
    needle = '          repository-cache: "false"\n'
    at = text.index(needle, job)
    text = text[:at] + text[at + len(needle):]
elif name == "reusable-tag-repository-restore":
    # The full-graph call without its repository_cache input: on a tag every
    # BuildBuddy lane of buildbuddy.yml restores the Bazel repository cache.
    replace_once(
        "      # This job mints OIDC tokens: no lane restores a Bazel repository\n"
        "      # cache entry another run saved.\n"
        "      repository_cache: ${{ 'false' }}\n",
        "",
    )
elif name == "reusable-tag-repository-restore-expression":
    # The same call with an expression whose value is 'restore': the check
    # reads the value of the expression, not the presence of one.
    replace_once("      repository_cache: ${{ 'false' }}\n", "      repository_cache: ${{ 'restore' }}\n")
elif name == "reusable-tag-unreadable":
    # A reusable workflow the check cannot read, called on a tag.
    replace_once(
        "    uses: ./.github/workflows/buildbuddy.yml\n",
        "    uses: example/workflows/.github/workflows/graph.yml@0123456789abcdef0123456789abcdef01234567 # v1\n",
    )
elif name == "reusable-on-dispatch":
    replace_once(
        "    if: ${{ github.event_name != 'workflow_dispatch' && vars.MEERKAT_GCP_BUILDBUDDY_ENABLED == 'true' }}\n",
        "    if: ${{ vars.MEERKAT_GCP_BUILDBUDDY_ENABLED == 'true' }}\n",
    )
elif name == "windows-verify-moving-image":
    # The verify job back on the label whose image GitHub moves.
    replace_once("    runs-on: windows-2025-vs2026\n", "    runs-on: windows-latest\n")
elif name == "both-defects":
    replace_once(
        MEASUREMENT_STEP_IF,
        "      - name: Verify every reported break is named and the notes are stamped\n"
        "        run: make semver-breaks\n",
    )
    replace_once(SLO_LINE, SLO_LINE.replace("'1800'", "'3600'"))
else:
    raise SystemExit(f"unknown fixture `{name}`")

pathlib.Path(destination).write_text(text)
PYEOF
}

# mutate_tree <name> <root>: copy the committed .github tree, the Intel
# macOS lane's scripts, the two archive scripts and the SDK reader the
# archive check loads under <root> and mutate one of those files; the
# checker reads local actions, the other workflows and those files from
# there (--repo-root).
mutate_tree() {
  local name="$1"
  local root="$2"
  mkdir -p "${root}/scripts" "${root}/sdks/python/meerkat"
  cp -R "${REPO_ROOT}/.github" "${root}/.github"
  cp "${REPO_ROOT}/scripts/buildbuddy-bazel-poc" "${REPO_ROOT}/scripts/check-macos-x86-release-binary" \
    "${REPO_ROOT}/scripts/check-release-archive-shape" "${REPO_ROOT}/scripts/release-pack-archive" "${root}/scripts/"
  cp "${REPO_ROOT}/sdks/python/meerkat/_release_archive.py" "${root}/sdks/python/meerkat/"
  "$PYTHON" - "$root" "$name" <<'PYEOF'
import pathlib
import sys

root, name = pathlib.Path(sys.argv[1]), sys.argv[2]


def replace_once(relative: str, needle: str, replacement: str) -> None:
    path = root / relative
    text = path.read_text()
    count = text.count(needle)
    if count != 1:
        raise SystemExit(
            f"fixture `{name}` expects exactly one occurrence of {needle!r} "
            f"in {relative}, found {count}; update the fixture"
        )
    path.write_text(text.replace(needle, replacement))


if name == "cache-xwin-save-ungated":
    # The pre-review action saved the Windows SDK cache from any run.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "      if: ${{ inputs.save-sdk-cache == 'true' && !startsWith(github.ref, 'refs/tags/') && steps.sdk-cache.outputs.cache-hit != 'true' }}\n",
        "      if: ${{ steps.sdk-cache.outputs.cache-hit != 'true' }}\n",
    )
elif name == "cache-xwin-validate-dispatch-save":
    # Another workflow's dispatch saves the cache that the release build
    # restores once the action restores it whatever its caller saves.
    replace_once(
        ".github/workflows/windows-cross-validate.yml",
        "          save-sdk-cache: ${{ github.event_name != 'workflow_dispatch' }}\n",
        '          save-sdk-cache: "true"\n',
    )
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "      if: ${{ inputs.save-sdk-cache == 'true' && !startsWith(github.ref, 'refs/tags/') }}\n",
        "      if: ${{ !startsWith(github.ref, 'refs/tags/') }}\n",
    )
elif name == "cache-dispatch-shared-registry":
    # An attesting job shares a rust-cache key with a workflow whose trigger
    # is written with a value (`workflow_dispatch: {}`, as in ci.yml), which
    # saves that key on a dispatch.
    release = root / ".github/workflows/release.yml"
    text = release.read_text()
    job = text.index("  build_web_sdk_package:\n")
    needle = "      - uses: ./.release-tooling/.github/actions/setup-rust-ci\n\n"
    at = text.index(needle, job) + len(needle)
    release.write_text(
        text[:at]
        + "      - name: Cache cargo registry\n        uses: Swatinem/rust-cache@v2\n        with:\n"
        + "          shared-key: ci-registry\n"
        + "          save-if: ${{ github.event_name != 'workflow_dispatch' }}\n          cache-bin: \"false\"\n\n"
        + text[at:]
    )
    (root / ".github/workflows/registry-dispatch.yml").write_text(
        "name: Registry cache on dispatch\n"
        "\n"
        "on:\n"
        "  push:\n"
        "    branches:\n"
        "      - main\n"
        "  pull_request:\n"
        "    types:\n"
        "      - opened\n"
        "  workflow_dispatch: {}\n"
        "\n"
        "permissions:\n"
        "  contents: read\n"
        "\n"
        "jobs:\n"
        "  lint:\n"
        "    runs-on: ubuntu-24.04\n"
        "    steps:\n"
        "      - name: Cache cargo registry\n"
        "        uses: Swatinem/rust-cache@v2\n"
        "        with:\n"
        "          shared-key: ci-registry\n"
        "          cache-targets: \"false\"\n"
        "\n"
        "      - name: Lint\n"
        "        run: make lint\n"
    )
elif name == "dispatch-saves-repository-cache":
    # A dispatch-only workflow that saves the Bazel repository cache again.
    replace_once(
        ".github/workflows/release-binaries-check.yml",
        "          # A dispatch restores and never saves: a save lands in the default\n"
        "          # branch's cache scope, which every tag run would restore.\n"
        "          repository-cache: restore\n",
        "",
    )
elif name == "xwin-tag-restore":
    # The pre-review action restored the Windows SDK cache on every run.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "      id: sdk-cache\n      if: ${{ inputs.save-sdk-cache == 'true' && !startsWith(github.ref, 'refs/tags/') }}\n",
        "      id: sdk-cache\n",
    )
elif name in (
    "sccache-pull-request-writes",
    "sccache-dispatch-writes-any-ref",
    "sccache-dispatch-ref-name-prefix",
    "sccache-dispatch-ref-name-slash",
    "sccache-release-dispatch-reads",
):
    # The select step's RW_MODE replaced by a wrong rule: the pre-review
    # setup wrote the bucket from pull requests; a dispatch on any ref
    # writing it; a prefix on the ref's short name, which also takes
    # rel-next and released; the release prefixes on the short name, which
    # also take a tag named rel/next; and the rule before a release-branch
    # dispatch wrote it.
    rules = {
        "sccache-pull-request-writes": "github.event_name != 'workflow_dispatch'",
        "sccache-dispatch-writes-any-ref": "(github.event_name == 'push' || github.event_name == 'schedule' || github.event_name == 'workflow_dispatch')",
        "sccache-dispatch-ref-name-prefix": "(github.event_name == 'push' || github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && startsWith(github.ref_name, 'rel')))",
        "sccache-dispatch-ref-name-slash": "(github.event_name == 'push' || github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && (startsWith(github.ref_name, 'rel/') || startsWith(github.ref_name, 'release/'))))",
        "sccache-release-dispatch-reads": "(github.event_name == 'push' || github.event_name == 'schedule')",
    }
    path = root / ".github/actions/setup-sccache-ci/action.yml"
    text = path.read_text()
    step = text.index("    - name: Select the sccache backend\n")
    needle = "        RW_MODE: ${{ (github.event_name == 'push' || github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && (startsWith(github.ref, 'refs/heads/rel/') || startsWith(github.ref, 'refs/heads/release/')))) && 'READ_WRITE' || 'READ_ONLY' }}\n"
    at = text.index(needle, step)
    path.write_text(
        text[:at]
        + "        RW_MODE: ${{ " + rules[name] + " && 'READ_WRITE' || 'READ_ONLY' }}\n"
        + text[at + len(needle):]
    )
elif name == "sccache-action-install":
    # The pre-review sccache setup installed through sccache-action, which
    # exports the job's Actions cache token to the run steps after it.
    replace_once(
        ".github/actions/setup-sccache-ci/action.yml",
        "  steps:\n",
        "  steps:\n"
        "    - uses: mozilla-actions/sccache-action@fc920bf0ec8de6ee65d409111f7ec508035751ba # v0.0.11\n"
        "      with:\n"
        "        version: v0.18.0\n",
    )
elif name == "sccache-unchecked-install":
    # An install that never checks the tarball against the pinned sha256.
    replace_once(
        ".github/actions/setup-sccache-ci/action.yml",
        '        echo "${SCCACHE_SHA256}  ${archive}" | sha256sum --check --strict -\n',
        "",
    )
elif name == "semver-readiness-dispatch-save":
    # The pre-review semver measurement saved its rust-cache on a dispatch.
    replace_once(
        ".github/workflows/release-semver-readiness.yml",
        "      - name: Install cargo-semver-checks\n",
        "      - name: Cache Cargo\n        uses: Swatinem/rust-cache@v2\n        with:\n"
        "          cache-bin: \"false\"\n\n      - name: Install cargo-semver-checks\n",
    )
elif name == "semver-gate-cache":
    # The pre-0.9.4 semver gate restored a rust-cache on its dispatch
    # measurement, whose target directory the build never used.
    replace_once(
        ".github/workflows/release.yml",
        "      - name: Install cargo-semver-checks\n",
        "      - name: Cache cargo\n        if: ${{ github.event_name == 'workflow_dispatch' }}\n"
        "        uses: Swatinem/rust-cache@v2\n        with:\n"
        "          save-if: ${{ github.event_name != 'workflow_dispatch' }}\n          cache-bin: \"false\"\n\n"
        "      - name: Install cargo-semver-checks\n",
    )
elif name == "semver-readiness-restore":
    # A restore-only rust-cache back in the readiness measurement: it saves
    # on no run, and its build never reads a target cache.
    replace_once(
        ".github/workflows/release-semver-readiness.yml",
        "      - name: Install cargo-semver-checks\n",
        "      - name: Cache Cargo\n        uses: Swatinem/rust-cache@v2\n        with:\n"
        "          save-if: \"false\"\n          cache-bin: \"false\"\n\n      - name: Install cargo-semver-checks\n",
    )
elif name == "ci-dispatch-save":
    # A CI lane that saves its rust-cache on a dispatch.
    path = root / ".github/workflows/ci.yml"
    text = path.read_text()
    job = text.index("\n  fmt-governance:\n")
    needle = "          save-if: ${{ github.event_name != 'workflow_dispatch' }}\n"
    at = text.index(needle, job)
    path.write_text(text[:at] + text[at + len(needle):])
elif name == "input-ref-dispatch-save":
    # A dispatch that checks out a ref its input chooses and saves a cache.
    (root / ".github/workflows/measure-ref.yml").write_text(
        "name: Measure a ref\n"
        "\n"
        "on:\n"
        "  workflow_dispatch:\n"
        "    inputs:\n"
        "      ref:\n"
        "        required: true\n"
        "        type: string\n"
        "\n"
        "permissions:\n"
        "  contents: read\n"
        "\n"
        "jobs:\n"
        "  measure:\n"
        "    runs-on: ubuntu-24.04\n"
        "    steps:\n"
        "      - name: Checkout\n"
        "        uses: actions/checkout@v6\n"
        "        with:\n"
        "          ref: ${{ inputs.ref }}\n"
        "\n"
        "      - name: Cache cargo\n"
        "        uses: Swatinem/rust-cache@v2\n"
        "        with:\n"
        "          shared-key: measure-ref\n"
    )
elif name == "trusted-workflow-missing":
    # A renamed semver readiness workflow leaves the trusted list stale.
    (root / ".github/workflows/release-semver-readiness.yml").unlink()
elif name == "nightly-secrets-inherit":
    # The pre-review nightly full graph passed buildbuddy.yml every
    # repository secret.
    path = root / ".github/workflows/nightly.yml"
    lines = path.read_text().splitlines(keepends=True)
    at = lines.index("    secrets:\n", lines.index("  gcp-buildbuddy:\n"))
    end = at + 1
    while end < len(lines) and lines[end].startswith("      "):
        end += 1
    if end == at + 1:
        raise SystemExit(f"fixture `{name}` found no secrets mapping in nightly.yml; update the fixture")
    path.write_text("".join(lines[:at] + ["    secrets: inherit\n"] + lines[end:]))
elif name == "cache-token-job-action":
    # A cache inside the local action a token job calls.
    replace_once(
        ".github/actions/update-homebrew/action.yml",
        "    - name: Checkout tap\n",
        "    - name: Cache tap\n"
        "      uses: actions/cache@v4\n"
        "      with:\n"
        "        path: homebrew-meerkat\n"
        "        key: homebrew-tap\n"
        "\n"
        "    - name: Checkout tap\n",
    )
elif name == "macos-x86-minimum-unset":
    # The BuildBuddy Intel macOS build keeps the launcher's shared macOS
    # minimum, newer than some supported Intel Macs run.
    replace_once(
        "scripts/buildbuddy-bazel-poc",
        " --macos_minimum_os=11.0)\n",
        ")\n",
    )
elif name == "macos-x86-minimum-too-new":
    # The BuildBuddy Intel macOS build targets a macOS the inspection refuses.
    replace_once(
        "scripts/buildbuddy-bazel-poc",
        " --macos_minimum_os=11.0)\n",
        " --macos_minimum_os=13.0)\n",
    )
elif name == "archive-shape-windows-unchecked":
    # The local action that packs the Windows archives no longer reads them
    # back.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '          python3 "${SHAPE_CHECK}" "dist/${artifact_name}"\n',
        "",
    )
elif name == "archive-shape-windows-checker-elsewhere":
    # The action takes the check from the tree being built, not from the
    # checkout the action itself is loaded from.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "        SHAPE_CHECK: ${{ github.action_path }}/../../../scripts/check-release-archive-shape\n",
        "        SHAPE_CHECK: scripts/check-release-archive-shape\n",
    )
elif name == "archive-shape-checker-missing":
    # The workflow names a check the tree does not hold.
    (root / "scripts/check-release-archive-shape").unlink()
elif name == "archive-shape-reader-missing":
    # The tree holds the check and not the SDK reader the check loads.
    (root / "sdks/python/meerkat/_release_archive.py").unlink()
elif name == "archive-shape-read-or-true-windows":
    # The action reads each zip and goes on whatever the read said.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '          python3 "${SHAPE_CHECK}" "dist/${artifact_name}"\n',
        '          python3 "${SHAPE_CHECK}" "dist/${artifact_name}" || true\n',
    )
elif name == "archive-shape-windows-action-without-strict-mode":
    # The action's packing step loses its strict mode line.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "      run: |\n"
        "        set -euo pipefail\n"
        '        BINARIES=("rkat" "rkat-rpc" "rkat-rest" "rkat-mcp")\n',
        "      run: |\n"
        '        BINARIES=("rkat" "rkat-rpc" "rkat-rest" "rkat-mcp")\n',
    )
elif name == "archive-shape-windows-action-step-continues":
    # The action's packing step fails and the action goes on.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "    - name: Package Windows archives\n"
        "      id: package\n",
        "    - name: Package Windows archives\n"
        "      id: package\n"
        "      continue-on-error: true\n",
    )
elif name == "archive-shape-windows-action-quoted-continue-on-error":
    # The same key in quotes.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "    - name: Package Windows archives\n"
        "      id: package\n",
        "    - name: Package Windows archives\n"
        "      id: package\n"
        '      "continue-on-error": true\n',
    )
elif name == "archive-shape-windows-action-continues-on-the-dash-line":
    # The same key as the step's first, on its dash line.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "    - name: Package Windows archives\n"
        "      id: package\n",
        "    - continue-on-error: true\n"
        "      name: Package Windows archives\n"
        "      id: package\n",
    )
elif name == "archive-shape-windows-zip-appended":
    # `zip` without an option adds a second file to the archive the read
    # has passed.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '          python3 "${SHAPE_CHECK}" "dist/${artifact_name}"\n',
        '          python3 "${SHAPE_CHECK}" "dist/${artifact_name}"\n'
        '          zip "dist/${artifact_name}" "${src%.exe}.pdb"\n',
    )
elif name == "archive-shape-windows-check-reassigned":
    # The read then runs an empty file, which exits 0.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '        for bin in "${BINARIES[@]}"; do\n',
        "        SHAPE_CHECK=/dev/null\n"
        '        for bin in "${BINARIES[@]}"; do\n',
    )
elif name == "archive-shape-windows-check-reassigned-on-a-hash-line-that-is-no-comment":
    # The name is read on every line of the action, also on a line that
    # starts with `#` and ends in a command.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '        for bin in "${BINARIES[@]}"; do\n',
        '        note="\n'
        '        # "; SHAPE_CHECK=/dev/null\n'
        '        for bin in "${BINARIES[@]}"; do\n',
    )
elif name == "archive-shape-windows-strict-mode-after-a-comment-that-ends-in-a-backslash":
    # The strict mode line of the action's packing step, joined to a line
    # that starts with `#` and ends in a backslash, is not its first command.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "      run: |\n"
        "        set -euo pipefail\n"
        '        BINARIES=("rkat" "rkat-rpc" "rkat-rest" "rkat-mcp")\n',
        "      run: |\n"
        "        # a failed read stops the step, by the line below \\\n"
        "        set -euo pipefail\n"
        '        BINARIES=("rkat" "rkat-rpc" "rkat-rest" "rkat-mcp")\n',
    )
elif name == "archive-shape-windows-pack-line-is-a-comment":
    # The action's packing line turned into a comment: the action names a
    # packing command and packs nothing.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        '          zip -j -q "dist/${artifact_name}" "$src"\n',
        '          # zip -j -q "dist/${artifact_name}" "$src"\n',
    )
elif name == "archive-shape-windows-action-steps-quoted":
    # YAML reads the quoted key as `steps`; the check finds no list to read.
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "  using: composite\n  steps:\n",
        '  using: composite\n  "steps":\n',
    )
elif name == "archive-shape-windows-action-pythonpath":
    replace_once(
        ".github/actions/build-windows-cross/action.yml",
        "        SHAPE_CHECK: ${{ github.action_path }}/../../../scripts/check-release-archive-shape\n",
        "        SHAPE_CHECK: ${{ github.action_path }}/../../../scripts/check-release-archive-shape\n"
        "        PYTHONPATH: dist\n",
    )
else:
    raise SystemExit(f"unknown tree fixture `{name}`")
PYEOF
}

# run_check <workflow> <log> <check...>: prints the checker's exit status.
run_check() {
  local workflow="$1"
  local log="$2"
  shift 2
  set +e
  "$PYTHON" "$CHECKER" --workflow "$workflow" "$@" >"$log" 2>&1
  local status=$?
  set -e
  printf '%s' "$status"
}

expect_pass() {
  local label="$1"
  local fixture="$2"
  shift 2
  local log="${TEST_ROOT}/${label}.log"
  local status
  status="$(run_check "$fixture" "$log" "$@")"
  if [[ "$status" -ne 0 ]]; then
    fail "${label}: an equivalent workflow spelling was rejected" "$(cat "$log")"
  fi
}

# expect_tree_fail_named <label> <root> <needle> <check...>: the mutated
# tree's release workflow fails the named check and names the defect.
expect_tree_fail_named() {
  local label="$1"
  local root="$2"
  local needle="$3"
  shift 3
  local log="${TEST_ROOT}/${label}.log"
  local status
  set +e
  "$PYTHON" "$CHECKER" --repo-root "$root" --workflow "${root}/.github/workflows/release.yml" "$@" >"$log" 2>&1
  status=$?
  set -e
  if [[ "$status" -eq 0 ]]; then
    fail "${label}: a tree that dropped the behaviour was accepted"
  fi
  if ! grep -Fq "$needle" "$log"; then
    fail "${label}: failure does not name the defect (expected: ${needle})" "$(cat "$log")"
  fi
}

expect_fail_named() {
  local label="$1"
  local fixture="$2"
  local needle="$3"
  shift 3
  local log="${TEST_ROOT}/${label}.log"
  local status
  status="$(run_check "$fixture" "$log" "$@")"
  if [[ "$status" -eq 0 ]]; then
    fail "${label}: a workflow that dropped the behaviour was accepted"
  fi
  if ! grep -Fq "$needle" "$log"; then
    fail "${label}: failure does not name the defect (expected: ${needle})" "$(cat "$log")"
  fi
}

workflow_cases() {
# 1. The committed workflow satisfies both contracts.
expect_pass committed "$WORKFLOW" all

# 2. Equivalent spellings pass: this is the #1091 false positive.
mutate evidence-if-single-line "${TEST_ROOT}/evidence-if-single-line.yml"
expect_pass evidence-if-single-line "${TEST_ROOT}/evidence-if-single-line.yml" semver-evidence
mutate slo-literal "${TEST_ROOT}/slo-literal.yml"
expect_pass slo-literal "${TEST_ROOT}/slo-literal.yml" registry-slo
mutate slo-reflowed "${TEST_ROOT}/slo-reflowed.yml"
expect_pass slo-reflowed "${TEST_ROOT}/slo-reflowed.yml" registry-slo
mutate dispatch-reflowed "${TEST_ROOT}/dispatch-reflowed.yml"
expect_pass dispatch-reflowed "${TEST_ROOT}/dispatch-reflowed.yml" dispatch-binding
mutate dispatch-ref-name "${TEST_ROOT}/dispatch-ref-name.yml"
expect_pass dispatch-ref-name "${TEST_ROOT}/dispatch-ref-name.yml" dispatch-binding
mutate dispatch-ref-name-expression "${TEST_ROOT}/dispatch-ref-name-expression.yml"
expect_pass dispatch-ref-name-expression "${TEST_ROOT}/dispatch-ref-name-expression.yml" dispatch-binding
mutate tag-validation-reflowed "${TEST_ROOT}/tag-validation-reflowed.yml"
expect_pass tag-validation-reflowed "${TEST_ROOT}/tag-validation-reflowed.yml" tag-validation
mutate attestation-ref-reordered "${TEST_ROOT}/attestation-ref-reordered.yml"
expect_pass attestation-ref-reordered "${TEST_ROOT}/attestation-ref-reordered.yml" tag-validation
mutate ci-run-branches-reordered "${TEST_ROOT}/ci-run-branches-reordered.yml"
expect_pass ci-run-branches-reordered "${TEST_ROOT}/ci-run-branches-reordered.yml" tag-validation
mutate evidence-branch-reordered "${TEST_ROOT}/evidence-branch-reordered.yml"
expect_pass evidence-branch-reordered "${TEST_ROOT}/evidence-branch-reordered.yml" semver-evidence
mutate prebuild-lookup-if-reflowed "${TEST_ROOT}/prebuild-lookup-if-reflowed.yml"
expect_pass prebuild-lookup-if-reflowed "${TEST_ROOT}/prebuild-lookup-if-reflowed.yml" prebuild
mutate semver-baseline-needs-block-list "${TEST_ROOT}/semver-baseline-needs-block-list.yml"
expect_pass semver-baseline-needs-block-list "${TEST_ROOT}/semver-baseline-needs-block-list.yml" semver-baseline
mutate trailing-critical-if-reflowed "${TEST_ROOT}/trailing-critical-if-reflowed.yml"
expect_pass trailing-critical-if-reflowed "${TEST_ROOT}/trailing-critical-if-reflowed.yml" trailing-platforms

# 3. Dropping the behaviour fails and names the defect.
mutate evidence-step-removed "${TEST_ROOT}/evidence-step-removed.yml"
expect_fail_named evidence-step-removed "${TEST_ROOT}/evidence-step-removed.yml" \
  "no step that resolves the exact-tree" semver-evidence
mutate evidence-step-off-tags "${TEST_ROOT}/evidence-step-off-tags.yml"
expect_fail_named evidence-step-off-tags "${TEST_ROOT}/evidence-step-off-tags.yml" \
  "does not run on a tag push" semver-evidence
mutate measurement-on-tags "${TEST_ROOT}/measurement-on-tags.yml"
expect_fail_named measurement-on-tags "${TEST_ROOT}/measurement-on-tags.yml" \
  "reruns \`make semver-breaks\` on a tag push" semver-evidence
mutate slo-relaxed "${TEST_ROOT}/slo-relaxed.yml"
expect_fail_named slo-relaxed "${TEST_ROOT}/slo-relaxed.yml" \
  "passes \`--slo-seconds 3600\` on a tag push" registry-slo
mutate slo-flag-removed "${TEST_ROOT}/slo-flag-removed.yml"
expect_fail_named slo-flag-removed "${TEST_ROOT}/slo-flag-removed.yml" \
  "without \`--slo-seconds\`" registry-slo

mutate dispatch-unbound "${TEST_ROOT}/dispatch-unbound.yml"
expect_fail_named dispatch-unbound "${TEST_ROOT}/dispatch-unbound.yml" \
  "does not run on a package dispatch from refs/heads/main without release_tag" dispatch-binding
mutate dispatch-head-unchecked "${TEST_ROOT}/dispatch-head-unchecked.yml"
expect_fail_named dispatch-head-unchecked "${TEST_ROOT}/dispatch-head-unchecked.yml" \
  "(the tag is not the checked-out commit)" dispatch-binding
mutate dispatch-alpha-unscoped "${TEST_ROOT}/dispatch-alpha-unscoped.yml"
expect_fail_named dispatch-alpha-unscoped "${TEST_ROOT}/dispatch-alpha-unscoped.yml" \
  "accepts a package dispatch on the alpha/v0.0.0 tag without alpha_crates_only" dispatch-binding
mutate dispatch-prefers-github-ref "${TEST_ROOT}/dispatch-prefers-github-ref.yml"
expect_fail_named dispatch-prefers-github-ref "${TEST_ROOT}/dispatch-prefers-github-ref.yml" \
  "accepts a package dispatch on the v0.0.0 tag naming release_tag main (a branch)" dispatch-binding
mutate dispatch-alpha-any-version "${TEST_ROOT}/dispatch-alpha-any-version.yml"
expect_fail_named dispatch-alpha-any-version "${TEST_ROOT}/dispatch-alpha-any-version.yml" \
  "accepts an alpha crate dispatch on the alpha/v9.9.9 tag (another version)" dispatch-binding
mutate dispatch-branch-ref-name "${TEST_ROOT}/dispatch-branch-ref-name.yml"
expect_fail_named dispatch-branch-ref-name "${TEST_ROOT}/dispatch-branch-ref-name.yml" \
  "accepts a package dispatch from refs/heads/v0.0.0 without release_tag" dispatch-binding
mutate dispatch-branch-ref-name-tag-exists "${TEST_ROOT}/dispatch-branch-ref-name-tag-exists.yml"
expect_fail_named dispatch-branch-ref-name-tag-exists "${TEST_ROOT}/dispatch-branch-ref-name-tag-exists.yml" \
  "accepts a package dispatch from refs/heads/v0.0.0 without release_tag" dispatch-binding
mutate dispatch-prefers-github-ref-other-tag "${TEST_ROOT}/dispatch-prefers-github-ref-other-tag.yml"
expect_fail_named dispatch-prefers-github-ref-other-tag "${TEST_ROOT}/dispatch-prefers-github-ref-other-tag.yml" \
  "(a tag on another commit)" dispatch-binding
mutate dispatch-prefers-github-ref-head-checked "${TEST_ROOT}/dispatch-prefers-github-ref-head-checked.yml"
expect_fail_named dispatch-prefers-github-ref-head-checked "${TEST_ROOT}/dispatch-prefers-github-ref-head-checked.yml" \
  "(both tags on one commit, no alpha lane)" dispatch-binding
mutate dispatch-prefix-glob "${TEST_ROOT}/dispatch-prefix-glob.yml"
expect_fail_named dispatch-prefix-glob "${TEST_ROOT}/dispatch-prefix-glob.yml" \
  "(a near miss of v0.0.0)" dispatch-binding
mutate dispatch-alpha-named-any-version "${TEST_ROOT}/dispatch-alpha-named-any-version.yml"
expect_fail_named dispatch-alpha-named-any-version "${TEST_ROOT}/dispatch-alpha-named-any-version.yml" \
  "accepts an alpha crate dispatch naming release_tag alpha/v9.9.9 (another version)" dispatch-binding
mutate dispatch-skips-named-tag-run "${TEST_ROOT}/dispatch-skips-named-tag-run.yml"
expect_fail_named dispatch-skips-named-tag-run "${TEST_ROOT}/dispatch-skips-named-tag-run.yml" \
  "does not run on a package dispatch on the v0.0.0 tag naming release_tag main (a branch)" dispatch-binding
mutate dispatch-checkout-github-ref "${TEST_ROOT}/dispatch-checkout-github-ref.yml"
expect_fail_named dispatch-checkout-github-ref "${TEST_ROOT}/dispatch-checkout-github-ref.yml" \
  "refuses a package dispatch naming release_tag v0.0.0" dispatch-binding
mutate dispatch-branch-name "${TEST_ROOT}/dispatch-branch-name.yml"
expect_fail_named dispatch-branch-name "${TEST_ROOT}/dispatch-branch-name.yml" \
  "accepts a package dispatch from refs/heads/release/v0.0.0 without release_tag" dispatch-binding

mutate tag-validation-cargo-on-attested-tags "${TEST_ROOT}/tag-validation-cargo-on-attested-tags.yml"
expect_fail_named tag-validation-cargo-on-attested-tags "${TEST_ROOT}/tag-validation-cargo-on-attested-tags.yml" \
  "runs on a tag push whose attestation covers the Cargo lanes (true)" tag-validation
mutate tag-validation-gate-any-schema "${TEST_ROOT}/tag-validation-gate-any-schema.yml"
expect_fail_named tag-validation-gate-any-schema "${TEST_ROOT}/tag-validation-gate-any-schema.yml" \
  "accepts a tag push whose attestation does not cover the Cargo lanes and Cargo validation skipped" tag-validation
mutate tag-validation-schema-unwritten "${TEST_ROOT}/tag-validation-schema-unwritten.yml"
expect_fail_named tag-validation-schema-unwritten "${TEST_ROOT}/tag-validation-schema-unwritten.yml" \
  "writes covers_release_validation=<nothing> where every lane ran" tag-validation
mutate tag-validation-ignores-sdk-host "${TEST_ROOT}/tag-validation-ignores-sdk-host.yml"
expect_fail_named tag-validation-ignores-sdk-host "${TEST_ROOT}/tag-validation-ignores-sdk-host.yml" \
  "writes covers_release_validation=true where the SDK suites were skipped" tag-validation

# A maintenance release is tagged on release/<version>: CI and semver
# evidence from that branch qualifies next to main's, and from no other.
mutate ci-run-main-only "${TEST_ROOT}/ci-run-main-only.yml"
expect_fail_named ci-run-main-only "${TEST_ROOT}/ci-run-main-only.yml" \
  "refuses the successful CI run of a push to release/0.0.0 (a maintenance release of the tag's version)" tag-validation
mutate ci-run-any-release-branch "${TEST_ROOT}/ci-run-any-release-branch.yml"
expect_fail_named ci-run-any-release-branch "${TEST_ROOT}/ci-run-any-release-branch.yml" \
  "accepts the successful CI run of a push to release/9.9.9 (another version's release branch)" tag-validation
mutate attestation-main-only "${TEST_ROOT}/attestation-main-only.yml"
expect_fail_named attestation-main-only "${TEST_ROOT}/attestation-main-only.yml" \
  "refuses the CI attestation of a push to release/0.0.0 (a maintenance release of the tag's version)" tag-validation
mutate attestation-any-release-branch "${TEST_ROOT}/attestation-any-release-branch.yml"
expect_fail_named attestation-any-release-branch "${TEST_ROOT}/attestation-any-release-branch.yml" \
  "accepts the CI attestation of a push to release/9.9.9 (another version's release branch)" tag-validation
mutate evidence-main-only "${TEST_ROOT}/evidence-main-only.yml"
expect_fail_named evidence-main-only "${TEST_ROOT}/evidence-main-only.yml" \
  "refuses the readiness evidence of a push to release/0.0.0 (a maintenance release of the tag's version)" semver-evidence
mutate evidence-any-release-branch "${TEST_ROOT}/evidence-any-release-branch.yml"
expect_fail_named evidence-any-release-branch "${TEST_ROOT}/evidence-any-release-branch.yml" \
  "accepts the readiness evidence of a release/9.9.9 attestation whose run ran on main" semver-evidence
mutate evidence-run-any-branch "${TEST_ROOT}/evidence-run-any-branch.yml"
expect_fail_named evidence-run-any-branch "${TEST_ROOT}/evidence-run-any-branch.yml" \
  "accepts the readiness evidence of a main-push attestation whose run ran on release/9.9.9" semver-evidence
mutate evidence-pick-any-branch "${TEST_ROOT}/evidence-pick-any-branch.yml"
expect_fail_named evidence-pick-any-branch "${TEST_ROOT}/evidence-pick-any-branch.yml" \
  "refuses the readiness evidence of a push to main once a push of the same tree to release/9.9.9 (another version's release branch) uploaded newer evidence" semver-evidence

mutate prebuild-publishes "${TEST_ROOT}/prebuild-publishes.yml"
expect_fail_named prebuild-publishes "${TEST_ROOT}/prebuild-publishes.yml" \
  "job \`publish_github_release\` publishes on a prebuild dispatch on main" prebuild
mutate prebuild-moving-checkout "${TEST_ROOT}/prebuild-moving-checkout.yml"
expect_fail_named prebuild-moving-checkout "${TEST_ROOT}/prebuild-moving-checkout.yml" \
  "job \`build_web_sdk_package\` checks out \`refs/heads/main\` on a prebuild dispatch on main" prebuild
mutate prebuild-builds-anyway "${TEST_ROOT}/prebuild-builds-anyway.yml"
expect_fail_named prebuild-builds-anyway "${TEST_ROOT}/prebuild-builds-anyway.yml" \
  "job \`build_binaries_windows_cross\` builds on a tag push with a prebuild found" prebuild
mutate prebuild-reuse-unverified "${TEST_ROOT}/prebuild-reuse-unverified.yml"
expect_fail_named prebuild-reuse-unverified "${TEST_ROOT}/prebuild-reuse-unverified.yml" \
  "expected \`scripts/verify-release-asset-provenance --source-run 424242 --source-attempt 2 --prebuild --stamps ...\`" prebuild
mutate prebuild-web-unverified "${TEST_ROOT}/prebuild-web-unverified.yml"
expect_fail_named prebuild-web-unverified "${TEST_ROOT}/prebuild-web-unverified.yml" \
  "must verify the prebuilt package's attestation" prebuild
mutate prebuild-web-unbound "${TEST_ROOT}/prebuild-web-unbound.yml"
expect_fail_named prebuild-web-unbound "${TEST_ROOT}/prebuild-web-unbound.yml" \
  "must bind the prebuilt package to the prebuild's commit" prebuild
mutate prebuild-lookup-shallow "${TEST_ROOT}/prebuild-lookup-shallow.yml"
expect_fail_named prebuild-lookup-shallow "${TEST_ROOT}/prebuild-lookup-shallow.yml" \
  "must check out the whole history (fetch-depth: 0)" prebuild
mutate prebuild-build-names-ci-file "${TEST_ROOT}/prebuild-build-names-ci-file.yml"
expect_fail_named prebuild-build-names-ci-file "${TEST_ROOT}/prebuild-build-names-ci-file.yml" \
  "build_web_sdk_package job names scripts/ci-cargo-lanes.mjs" prebuild-non-inputs
mutate prebuild-build-names-product-root "${TEST_ROOT}/prebuild-build-names-product-root.yml"
expect_fail_named prebuild-build-names-product-root "${TEST_ROOT}/prebuild-build-names-product-root.yml" \
  "build_binaries_macos_x86_cross job names connect/ (connect's root)" prebuild-non-inputs
mutate prebuild-reuse-no-wait "${TEST_ROOT}/prebuild-reuse-no-wait.yml"
expect_fail_named prebuild-reuse-no-wait "${TEST_ROOT}/prebuild-reuse-no-wait.yml" \
  "must wait for the prebuild run's \`Release binary build gate\`" prebuild
mutate prebuild-gate-waits-trailing "${TEST_ROOT}/prebuild-gate-waits-trailing.yml"
expect_fail_named prebuild-gate-waits-trailing "${TEST_ROOT}/prebuild-gate-waits-trailing.yml" \
  "job \`release_prebuild_gate\` waits for \`build_binaries_buildbuddy_macos_x86\`, \`build_binaries_gate\`" trailing-platforms
mutate prebuild-critical-full-gate "${TEST_ROOT}/prebuild-critical-full-gate.yml"
expect_fail_named prebuild-critical-full-gate "${TEST_ROOT}/prebuild-critical-full-gate.yml" \
  "expected \`Release critical binary build gate\`" prebuild
mutate prebuild-web-ungated "${TEST_ROOT}/prebuild-web-ungated.yml"
expect_fail_named prebuild-web-ungated "${TEST_ROOT}/prebuild-web-ungated.yml" \
  "job \`publish_web_sdk\` publishes on a tag push with a prebuild found and \`release_validate_gate\` failed" prebuild
mutate prebuild-any-backend "${TEST_ROOT}/prebuild-any-backend.yml"
expect_fail_named prebuild-any-backend "${TEST_ROOT}/prebuild-any-backend.yml" \
  "accepts a prebuild by lukacf with release_backend=github-hosted (MEERKAT_RELEASE_BUILDBUDDY true), whose tag run builds on buildbuddy" prebuild
mutate prebuild-backend-fixed "${TEST_ROOT}/prebuild-backend-fixed.yml"
expect_fail_named prebuild-backend-fixed "${TEST_ROOT}/prebuild-backend-fixed.yml" \
  "refuses a prebuild by lukacf with release_backend=github-hosted (MEERKAT_RELEASE_BUILDBUDDY unset), whose tag run builds on github-hosted" prebuild
mutate prebuild-gate-renamed "${TEST_ROOT}/prebuild-gate-renamed.yml"
expect_fail_named prebuild-gate-renamed "${TEST_ROOT}/prebuild-gate-renamed.yml" \
  "does not require the \`Prebuild complete\` job" prebuild

mutate semver-baseline-gates-homebrew "${TEST_ROOT}/semver-baseline-gates-homebrew.yml"
expect_fail_named semver-baseline-gates-homebrew "${TEST_ROOT}/semver-baseline-gates-homebrew.yml" \
  "job \`update_homebrew\` waits for the semver baseline rustdoc" semver-baseline
mutate semver-baseline-clobber "${TEST_ROOT}/semver-baseline-clobber.yml"
expect_fail_named semver-baseline-clobber "${TEST_ROOT}/semver-baseline-clobber.yml" \
  "job \`attach_semver_baseline\` attaches with \`--clobber\`" semver-baseline
expect_fail_named semver-baseline-clobber-add-only "${TEST_ROOT}/semver-baseline-clobber.yml" \
  "step \`Attach baseline rustdoc to the GitHub release\` uploads with \`gh release upload --clobber\`" trailing-platforms
mutate semver-baseline-after-release "${TEST_ROOT}/semver-baseline-after-release.yml"
expect_fail_named semver-baseline-after-release "${TEST_ROOT}/semver-baseline-after-release.yml" \
  "the rustdoc build must run in parallel with publication, not after it" semver-baseline

mutate trailing-gates-critical "${TEST_ROOT}/trailing-gates-critical.yml"
expect_fail_named trailing-gates-critical "${TEST_ROOT}/trailing-gates-critical.yml" \
  "waits for \`build_binaries_buildbuddy_macos_x86\`, \`build_binaries_gate\`, \`build_binaries_macos_x86_cross\`" trailing-platforms
mutate trailing-overwrites "${TEST_ROOT}/trailing-overwrites.yml"
expect_fail_named trailing-overwrites "${TEST_ROOT}/trailing-overwrites.yml" \
  "release uploads are add-only" trailing-platforms
mutate trailing-manifest-replaced "${TEST_ROOT}/trailing-manifest-replaced.yml"
expect_fail_named trailing-manifest-replaced "${TEST_ROOT}/trailing-manifest-replaced.yml" \
  "writes the manifest unconditionally" trailing-platforms
mutate trailing-selects-intel "${TEST_ROOT}/trailing-selects-intel.yml"
expect_fail_named trailing-selects-intel "${TEST_ROOT}/trailing-selects-intel.yml" \
  "rkat-0.0.0-x86_64-apple-darwin.tar.gz" trailing-platforms

mutate token-write-default "${TEST_ROOT}/token-write-default.yml"
expect_fail_named token-write-default "${TEST_ROOT}/token-write-default.yml" \
  "the workflow default grants \`contents: write\` to every job" token-permissions
mutate token-publisher-persisted "${TEST_ROOT}/token-publisher-persisted.yml"
expect_fail_named token-publisher-persisted "${TEST_ROOT}/token-publisher-persisted.yml" \
  "job \`publish_github_release\` step \`Checkout workflow helpers\` persists the workflow token in its checkout" token-permissions
mutate secrets-inherit "${TEST_ROOT}/secrets-inherit.yml"
expect_fail_named secrets-inherit "${TEST_ROOT}/secrets-inherit.yml" \
  "job \`release_validate_buildbuddy_full\` passes every repository secret to a reusable workflow" token-permissions
mutate_tree nightly-secrets-inherit "${TEST_ROOT}/nightly-secrets-inherit"
expect_tree_fail_named nightly-secrets-inherit "${TEST_ROOT}/nightly-secrets-inherit" \
  "nightly.yml job \`gcp-buildbuddy\` passes every repository secret to a reusable workflow" token-permissions

mutate web-sdk-pack-mode-dropped "${TEST_ROOT}/web-sdk-pack-mode-dropped.yml"
expect_fail_named web-sdk-pack-mode-dropped "${TEST_ROOT}/web-sdk-pack-mode-dropped.yml" \
  "step \`Build and pack Web SDK\` lets wasm-pack download its own wasm-bindgen and wasm-opt" web-sdk-tools
mutate web-sdk-bindgen-mismatch "${TEST_ROOT}/web-sdk-bindgen-mismatch.yml"
expect_fail_named web-sdk-bindgen-mismatch "${TEST_ROOT}/web-sdk-bindgen-mismatch.yml" \
  "job \`build_web_sdk_package\` pins wasm-bindgen 0.0.0-stale, but Cargo.lock locks" web-sdk-tools
mutate web-sdk-unchecked-download "${TEST_ROOT}/web-sdk-unchecked-download.yml"
expect_fail_named web-sdk-unchecked-download "${TEST_ROOT}/web-sdk-unchecked-download.yml" \
  "step \`Install pinned wasm-bindgen and wasm-opt\` downloads 2 file(s) but checks 1 sha256" web-sdk-tools

mutate release-job-cache "${TEST_ROOT}/release-job-cache.yml"
expect_fail_named release-job-cache "${TEST_ROOT}/release-job-cache.yml" \
  "job \`build_binaries\` restores \`v0-rust-build_binaries\` on a dispatch; a release job restores no cache" release-caches
mutate cache-registry-restore "${TEST_ROOT}/cache-registry-restore.yml"
expect_fail_named cache-registry-restore "${TEST_ROOT}/cache-registry-restore.yml" \
  "job \`publish_registries\` holds a registry or publish token and restores a cache" release-caches
mutate cache-dispatch-save "${TEST_ROOT}/cache-dispatch-save.yml"
expect_fail_named cache-dispatch-save "${TEST_ROOT}/cache-dispatch-save.yml" \
  "job \`build_binaries_windows_cross\` saves its rust-cache on a dispatch" release-caches
mutate cache-xwin-dispatch-save "${TEST_ROOT}/cache-xwin-dispatch-save.yml"
expect_fail_named cache-xwin-dispatch-save "${TEST_ROOT}/cache-xwin-dispatch-save.yml" \
  "job \`build_binaries_windows_cross\` (in \`.github/actions/build-windows-cross\`) saves cache \`xwin-sdk-*-cargo-xwin-0.23.1\` on a dispatch" release-caches
mutate cache-buildbuddy-repository "${TEST_ROOT}/cache-buildbuddy-repository.yml"
expect_fail_named cache-buildbuddy-repository "${TEST_ROOT}/cache-buildbuddy-repository.yml" \
  "job \`build_binaries_buildbuddy\` (in \`.github/actions/setup-buildbuddy-ci\`) saves cache \`buildbuddy-bazel-repository-*-*\` on a dispatch" release-caches
expect_fail_named cache-buildbuddy-repository-restore "${TEST_ROOT}/cache-buildbuddy-repository.yml" \
  "job \`build_binaries_buildbuddy\` (in \`.github/actions/setup-buildbuddy-ci\`) restores \`buildbuddy-bazel-repository-*-*\` on a tag push; a release job restores no cache" release-caches
mutate reusable-tag-repository-restore "${TEST_ROOT}/reusable-tag-repository-restore.yml"
expect_fail_named reusable-tag-repository-restore "${TEST_ROOT}/reusable-tag-repository-restore.yml" \
  "job \`release_validate_buildbuddy_full\` (through buildbuddy.yml job \`prebuild-submit\` in \`.github/actions/run-buildbuddy-ci-lane-batch\` > \`.github/actions/setup-buildbuddy-ci\`) restores \`buildbuddy-bazel-repository-*-*\` on a tag push; a release job restores no cache" release-caches
mutate reusable-tag-repository-restore-expression "${TEST_ROOT}/reusable-tag-repository-restore-expression.yml"
expect_fail_named reusable-tag-repository-restore-expression "${TEST_ROOT}/reusable-tag-repository-restore-expression.yml" \
  "job \`release_validate_buildbuddy_full\` (through buildbuddy.yml job \`prebuild-submit\` in \`.github/actions/run-buildbuddy-ci-lane-batch\` > \`.github/actions/setup-buildbuddy-ci\`) restores \`buildbuddy-bazel-repository-*-*\` on a tag push; a release job restores no cache" release-caches
mutate reusable-tag-unreadable "${TEST_ROOT}/reusable-tag-unreadable.yml"
expect_fail_named reusable-tag-unreadable "${TEST_ROOT}/reusable-tag-unreadable.yml" \
  "job \`release_validate_buildbuddy_full\` calls a reusable workflow on a tag that this check cannot read" release-caches
mutate reusable-on-dispatch "${TEST_ROOT}/reusable-on-dispatch.yml"
expect_fail_named reusable-on-dispatch "${TEST_ROOT}/reusable-on-dispatch.yml" \
  "job \`release_validate_buildbuddy_full\` calls a reusable workflow on a dispatch" release-caches
mutate_tree cache-xwin-save-ungated "${TEST_ROOT}/cache-xwin-save-ungated"
expect_tree_fail_named cache-xwin-save-ungated "${TEST_ROOT}/cache-xwin-save-ungated" \
  "job \`build_binaries_windows_cross\` (in \`.github/actions/build-windows-cross\`) saves cache \`xwin-sdk-*-cargo-xwin-0.23.1\` on a dispatch" release-caches
mutate_tree cache-xwin-validate-dispatch-save "${TEST_ROOT}/cache-xwin-validate-dispatch-save"
expect_tree_fail_named cache-xwin-validate-dispatch-save "${TEST_ROOT}/cache-xwin-validate-dispatch-save" \
  "restores \`xwin-sdk-*-cargo-xwin-0.23.1\`, which windows-cross-validate.yml job \`build_windows_cross\` (in \`.github/actions/build-windows-cross\`) saves on a workflow_dispatch run" release-caches
mutate_tree cache-dispatch-shared-registry "${TEST_ROOT}/cache-dispatch-shared-registry"
expect_tree_fail_named cache-dispatch-shared-registry "${TEST_ROOT}/cache-dispatch-shared-registry" \
  "job \`build_web_sdk_package\` restores \`v0-rust-ci-registry\`, which registry-dispatch.yml job \`lint\` saves on a workflow_dispatch run" release-caches
mutate_tree dispatch-saves-repository-cache "${TEST_ROOT}/dispatch-saves-repository-cache"
expect_tree_fail_named dispatch-saves-repository-cache "${TEST_ROOT}/dispatch-saves-repository-cache" \
  "release-binaries-check.yml job \`build\` (in \`.github/actions/setup-buildbuddy-ci\`) saves \`buildbuddy-bazel-repository-*-*\` on a workflow_dispatch run; such runs only restore the Bazel repository cache" release-caches
mutate_tree xwin-tag-restore "${TEST_ROOT}/xwin-tag-restore"
expect_tree_fail_named xwin-tag-restore "${TEST_ROOT}/xwin-tag-restore" \
  "job \`build_binaries_windows_cross\` (in \`.github/actions/build-windows-cross\`) restores \`xwin-sdk-*-cargo-xwin-0.23.1\` on a tag push; a release job restores no cache" release-caches
mutate_tree sccache-pull-request-writes "${TEST_ROOT}/sccache-pull-request-writes"
expect_tree_fail_named sccache-pull-request-writes "${TEST_ROOT}/sccache-pull-request-writes" \
  ".github/actions/setup-sccache-ci gives a pull_request run on refs/pull/1/merge sccache mode READ_WRITE, not READ_ONLY" release-caches
mutate_tree sccache-dispatch-writes-any-ref "${TEST_ROOT}/sccache-dispatch-writes-any-ref"
expect_tree_fail_named sccache-dispatch-writes-any-ref "${TEST_ROOT}/sccache-dispatch-writes-any-ref" \
  ".github/actions/setup-sccache-ci gives a workflow_dispatch run on refs/heads/main sccache mode READ_WRITE, not READ_ONLY" release-caches
mutate_tree sccache-dispatch-ref-name-prefix "${TEST_ROOT}/sccache-dispatch-ref-name-prefix"
expect_tree_fail_named sccache-dispatch-ref-name-prefix "${TEST_ROOT}/sccache-dispatch-ref-name-prefix" \
  ".github/actions/setup-sccache-ci gives a workflow_dispatch run on refs/heads/rel-next sccache mode READ_WRITE, not READ_ONLY" release-caches
mutate_tree sccache-release-dispatch-reads "${TEST_ROOT}/sccache-release-dispatch-reads"
expect_tree_fail_named sccache-release-dispatch-reads "${TEST_ROOT}/sccache-release-dispatch-reads" \
  ".github/actions/setup-sccache-ci gives a workflow_dispatch run on refs/heads/rel/next sccache mode READ_ONLY, not READ_WRITE" release-caches
mutate_tree sccache-dispatch-ref-name-slash "${TEST_ROOT}/sccache-dispatch-ref-name-slash"
expect_tree_fail_named sccache-dispatch-ref-name-slash "${TEST_ROOT}/sccache-dispatch-ref-name-slash" \
  ".github/actions/setup-sccache-ci gives a workflow_dispatch run on refs/tags/rel/next sccache mode READ_WRITE, not READ_ONLY" release-caches
mutate_tree sccache-action-install "${TEST_ROOT}/sccache-action-install"
expect_tree_fail_named sccache-action-install "${TEST_ROOT}/sccache-action-install" \
  ".github/actions/setup-sccache-ci installs sccache through sccache-action, which exports the job's Actions cache token to the run steps after it" release-caches
mutate_tree sccache-unchecked-install "${TEST_ROOT}/sccache-unchecked-install"
expect_tree_fail_named sccache-unchecked-install "${TEST_ROOT}/sccache-unchecked-install" \
  ".github/actions/setup-sccache-ci installs no sccache release checked against a pinned sha256 (SCCACHE_VERSION, SCCACHE_SHA256, sha256sum --check --strict -)" release-caches
mutate_tree semver-readiness-dispatch-save "${TEST_ROOT}/semver-readiness-dispatch-save"
expect_tree_fail_named semver-readiness-dispatch-save "${TEST_ROOT}/semver-readiness-dispatch-save" \
  "release-semver-readiness.yml job \`semver\` saves a cache on a workflow_dispatch run" release-caches
mutate_tree semver-gate-cache "${TEST_ROOT}/semver-gate-cache"
expect_tree_fail_named semver-gate-cache "${TEST_ROOT}/semver-gate-cache" \
  "job \`release_semver_gate\` restores \`v0-rust-release_semver_gate\` on a dispatch; a release job restores no cache" release-caches
mutate_tree semver-readiness-restore "${TEST_ROOT}/semver-readiness-restore"
expect_tree_fail_named semver-readiness-restore "${TEST_ROOT}/semver-readiness-restore" \
  "release-semver-readiness.yml job \`semver\` restores \`v0-rust-semver\` on a push run; the semver measurement restores no cache" release-caches
mutate_tree ci-dispatch-save "${TEST_ROOT}/ci-dispatch-save"
expect_tree_fail_named ci-dispatch-save "${TEST_ROOT}/ci-dispatch-save" \
  "ci.yml job \`fmt-governance\` saves a cache on a workflow_dispatch run" release-caches
mutate_tree input-ref-dispatch-save "${TEST_ROOT}/input-ref-dispatch-save"
expect_tree_fail_named input-ref-dispatch-save "${TEST_ROOT}/input-ref-dispatch-save" \
  "measure-ref.yml job \`measure\` saves a cache on a workflow_dispatch run (\`Swatinem/rust-cache@v2\`); a workflow that checks out a ref its inputs choose saves none on such a run" release-caches
mutate_tree trusted-workflow-missing "${TEST_ROOT}/trusted-workflow-missing"
expect_tree_fail_named trusted-workflow-missing "${TEST_ROOT}/trusted-workflow-missing" \
  "release-semver-readiness.yml, a workflow whose runs a tag trusts, is missing" release-caches
mutate_tree cache-token-job-action "${TEST_ROOT}/cache-token-job-action"
expect_tree_fail_named cache-token-job-action "${TEST_ROOT}/cache-token-job-action" \
  "job \`update_homebrew\` (in \`.github/actions/update-homebrew\`) holds a registry or publish token and restores a cache" release-caches

mutate readback-step-removed "${TEST_ROOT}/readback-step-removed.yml"
expect_fail_named readback-step-removed "${TEST_ROOT}/readback-step-removed.yml" \
  "no step that reads every crate back" registry-slo
mutate slo-before-sdk "${TEST_ROOT}/slo-before-sdk.yml"
expect_fail_named slo-before-sdk "${TEST_ROOT}/slo-before-sdk.yml" \
  "SDK publication must not wait on the publication SLO" registry-slo
}

# The doctor's environment probes are outside the workflow contract.
# Share the level-plan test's failing stubs so no workers probe accounts.
probe_bin="${TEST_ROOT}/probe-bin"
mkdir "$probe_bin"
for tool in gh npm; do
  printf '#!/usr/bin/env bash\nexit 1\n' >"${probe_bin}/${tool}"
  chmod +x "${probe_bin}/${tool}"
done

# 4. The doctor itself binds to the checker: its PASS/FAIL lines follow the
#    workflow it is pointed at. Environment checks (gh, npm) are ignored; only
#    the two workflow-contract lines are asserted.
run_doctor() {
  local workflow="$1"
  local log="$2"
  set +e
  PATH="${probe_bin}:${PATH}" RELEASE_WORKFLOW_FILE="$workflow" "$DOCTOR" >"$log" 2>&1
  set -e
}

doctor_cases() {
run_doctor "$WORKFLOW" "${TEST_ROOT}/doctor-committed.log"
for line in "$SEMVER_PASS" "$SLO_PASS" "$DISPATCH_PASS" "$TAG_VALIDATION_PASS" "$PREBUILD_PASS" "$NON_INPUTS_PASS" "$MACOS_X86_PASS" "$REGISTRATIONS_PASS" "$ARCHIVE_SHAPE_PASS" "$CLOSURES_PASS" "$BASELINE_PASS" "$TRAILING_PASS" "$WINDOWS_PASS" "$TOKEN_PASS" "$WEB_TOOLS_PASS" "$CACHES_PASS"; do
  if ! grep -Fxq "$line" "${TEST_ROOT}/doctor-committed.log"; then
    fail "doctor does not report \`${line}\` for the committed workflow" \
      "$(cat "${TEST_ROOT}/doctor-committed.log")"
  fi
done

mutate both-defects "${TEST_ROOT}/both-defects.yml"
run_doctor "${TEST_ROOT}/both-defects.yml" "${TEST_ROOT}/doctor-defects.log"
for line in "$SEMVER_FAIL" "$SLO_FAIL"; do
  if ! grep -Fq "$line" "${TEST_ROOT}/doctor-defects.log"; then
    fail "doctor does not report \`${line}\` for a workflow that dropped the behaviour" \
      "$(cat "${TEST_ROOT}/doctor-defects.log")"
  fi
done

mutate dispatch-unbound "${TEST_ROOT}/doctor-dispatch-unbound.yml"
run_doctor "${TEST_ROOT}/doctor-dispatch-unbound.yml" "${TEST_ROOT}/doctor-dispatch.log"
if ! grep -Fq "$DISPATCH_FAIL" "${TEST_ROOT}/doctor-dispatch.log"; then
  fail "doctor does not report \`${DISPATCH_FAIL}\` for a workflow whose branch dispatch is unbound" \
    "$(cat "${TEST_ROOT}/doctor-dispatch.log")"
fi

mutate tag-validation-cargo-on-attested-tags "${TEST_ROOT}/doctor-tag-validation.yml"
run_doctor "${TEST_ROOT}/doctor-tag-validation.yml" "${TEST_ROOT}/doctor-tag-validation.log"
if ! grep -Fq "$TAG_VALIDATION_FAIL" "${TEST_ROOT}/doctor-tag-validation.log"; then
  fail "doctor does not report \`${TAG_VALIDATION_FAIL}\` for a workflow that re-runs Cargo validation on attested tags" \
    "$(cat "${TEST_ROOT}/doctor-tag-validation.log")"
fi

mutate prebuild-publishes "${TEST_ROOT}/doctor-prebuild.yml"
run_doctor "${TEST_ROOT}/doctor-prebuild.yml" "${TEST_ROOT}/doctor-prebuild.log"
if ! grep -Fq "$PREBUILD_FAIL" "${TEST_ROOT}/doctor-prebuild.log"; then
  fail "doctor does not report \`${PREBUILD_FAIL}\` for a workflow whose prebuild publishes" \
    "$(cat "${TEST_ROOT}/doctor-prebuild.log")"
fi

mutate prebuild-build-names-ci-file "${TEST_ROOT}/doctor-non-inputs.yml"
run_doctor "${TEST_ROOT}/doctor-non-inputs.yml" "${TEST_ROOT}/doctor-non-inputs.log"
if ! grep -Fq "$NON_INPUTS_FAIL" "${TEST_ROOT}/doctor-non-inputs.log"; then
  fail "doctor does not report \`${NON_INPUTS_FAIL}\` for a workflow whose build job names a CI-only file" \
    "$(cat "${TEST_ROOT}/doctor-non-inputs.log")"
fi

# Intel macOS on the BuildBuddy lane: the hosted cross-build must not run
# there, the critical assets must not wait for the lane, and its binaries
# must be run and inspected on Apple silicon before the binary build gate.
for fixture in macos-x86-hosted-on-buildbuddy macos-x86-gates-critical macos-x86-unverified; do
  mutate "${fixture}" "${TEST_ROOT}/doctor-${fixture}.yml"
  run_doctor "${TEST_ROOT}/doctor-${fixture}.yml" "${TEST_ROOT}/doctor-${fixture}.log"
  if ! grep -Fq "$MACOS_X86_FAIL" "${TEST_ROOT}/doctor-${fixture}.log"; then
    fail "doctor does not report \`${MACOS_X86_FAIL}\` for the \`${fixture}\` workflow" \
      "$(cat "${TEST_ROOT}/doctor-${fixture}.log")"
  fi
done
expect_fail_named macos-x86-hosted-on-buildbuddy "${TEST_ROOT}/doctor-macos-x86-hosted-on-buildbuddy.yml" \
  "job \`build_binaries_macos_x86_cross\` runs on the owner's tag push with MEERKAT_RELEASE_BUILDBUDDY true" buildbuddy-macos-x86
expect_fail_named macos-x86-gates-critical "${TEST_ROOT}/doctor-macos-x86-gates-critical.yml" \
  "job \`build_binaries_critical_gate\` waits for \`build_binaries_buildbuddy_macos_x86\`" buildbuddy-macos-x86
expect_fail_named macos-x86-unverified "${TEST_ROOT}/doctor-macos-x86-unverified.yml" \
  "0 macOS runner jobs run \`scripts/check-macos-x86-release-binary\`" buildbuddy-macos-x86
}

registration_cases() {
# Every release binary is asked for its link-time registrations before it is
# published: by the critical publisher on the archives it publishes, and, for
# the arm64 targets the BuildBuddy lane cannot run where it packages them, by
# one bounded job on runners of their own that both build gates require: the
# critical gate, and the full gate, which is all the trailing publisher waits
# for while it publishes every archive the release still lacks.
for fixture in registrations-publisher-unchecked registrations-native-unrequired \
  registrations-native-result-ignored registrations-full-gate-native-unrequired \
  registrations-full-gate-native-result-ignored registrations-native-read-only \
  registrations-native-unbounded; do
  mutate "${fixture}" "${TEST_ROOT}/doctor-${fixture}.yml"
  run_doctor "${TEST_ROOT}/doctor-${fixture}.yml" "${TEST_ROOT}/doctor-${fixture}.log"
  if ! grep -Fq "$REGISTRATIONS_FAIL" "${TEST_ROOT}/doctor-${fixture}.log"; then
    fail "doctor does not report \`${REGISTRATIONS_FAIL}\` for the \`${fixture}\` workflow" \
      "$(cat "${TEST_ROOT}/doctor-${fixture}.log")"
  fi
done
expect_fail_named registrations-publisher-unchecked "${TEST_ROOT}/doctor-registrations-publisher-unchecked.yml" \
  "job \`publish_critical_release_assets\` does not run \`scripts/check-release-binary-registrations\` on its binaries" binary-registrations
expect_fail_named registrations-native-unrequired "${TEST_ROOT}/doctor-registrations-native-unrequired.yml" \
  "job \`build_binaries_critical_gate\` does not wait for \`verify_critical_native_binaries\`" binary-registrations
expect_fail_named registrations-native-result-ignored "${TEST_ROOT}/doctor-registrations-native-result-ignored.yml" \
  "job \`build_binaries_critical_gate\` does not require \`needs.verify_critical_native_binaries.result\` to be \`success\`" binary-registrations
expect_fail_named registrations-full-gate-native-unrequired "${TEST_ROOT}/doctor-registrations-full-gate-native-unrequired.yml" \
  "job \`build_binaries_gate\` does not wait for \`verify_critical_native_binaries\`" binary-registrations
expect_fail_named registrations-full-gate-native-result-ignored "${TEST_ROOT}/doctor-registrations-full-gate-native-result-ignored.yml" \
  "job \`build_binaries_gate\` does not require \`needs.verify_critical_native_binaries.result\` to be \`success\`" binary-registrations
expect_fail_named registrations-native-read-only "${TEST_ROOT}/doctor-registrations-native-read-only.yml" \
  "0 jobs run \`scripts/check-release-binary-registrations\` on job \`build_binaries_buildbuddy\`'s" binary-registrations
expect_fail_named registrations-native-unbounded "${TEST_ROOT}/doctor-registrations-native-unbounded.yml" \
  "job \`verify_critical_native_binaries\` has no \`timeout-minutes\` bound" binary-registrations
# The lane targets a macOS version the inspection accepts.
mutate_tree macos-x86-minimum-unset "${TEST_ROOT}/macos-x86-minimum-unset"
expect_tree_fail_named macos-x86-minimum-unset "${TEST_ROOT}/macos-x86-minimum-unset" \
  "release-build-macos-x86 must set \`--macos_minimum_os\`" buildbuddy-macos-x86
mutate_tree macos-x86-minimum-too-new "${TEST_ROOT}/macos-x86-minimum-too-new"
expect_tree_fail_named macos-x86-minimum-too-new "${TEST_ROOT}/macos-x86-minimum-too-new" \
  "release-build-macos-x86 targets macOS 13.0, newer than the 11.0" buildbuddy-macos-x86
}

archive_and_closure_cases() {
# Every archive a build job packs is read back with the SDKs' own reader in
# the step that packs it, before a later step stamps, attests or uploads it.
# A published archive is never replaced and the SDK packages of its version
# pin its digest, so an archive with a second member or an extension header
# (what the macOS tar writes beside a file that carries an extended
# attribute) would be published and could never be installed. The two jobs
# that can pack on a macOS runner pack through the packing script, and the
# Windows archives are packed and checked by the local action. A job runs
# both scripts from its checkout of the workflow's own commit, which holds
# them and the SDK reader the check loads: a sparse checkout that leaves one
# out fails the packing step only at the release, after the build.
mutate archive-shape-buildbuddy-unchecked "${TEST_ROOT}/doctor-archive-shape-buildbuddy-unchecked.yml"
run_doctor "${TEST_ROOT}/doctor-archive-shape-buildbuddy-unchecked.yml" "${TEST_ROOT}/doctor-archive-shape.log"
if ! grep -Fq "$ARCHIVE_SHAPE_FAIL" "${TEST_ROOT}/doctor-archive-shape.log"; then
  fail "doctor does not report \`${ARCHIVE_SHAPE_FAIL}\` for a workflow whose build job does not read its archives back" \
    "$(cat "${TEST_ROOT}/doctor-archive-shape.log")"
fi
expect_fail_named archive-shape-buildbuddy-unchecked "${TEST_ROOT}/doctor-archive-shape-buildbuddy-unchecked.yml" \
  "job \`build_binaries_buildbuddy\` step \`Package artifacts\` does not run \`scripts/check-release-archive-shape\` on each archive after it is packed" archive-shape
mutate archive-shape-macos-plain-tar "${TEST_ROOT}/archive-shape-macos-plain-tar.yml"
expect_fail_named archive-shape-macos-plain-tar "${TEST_ROOT}/archive-shape-macos-plain-tar.yml" \
  "job \`build_binaries_macos_x86_cross\` step \`Package artifacts\` packs with a tar command of its own on a runner that can be macOS; it must pack through \`scripts/release-pack-archive\`" archive-shape
mutate archive-shape-checked-before-packing "${TEST_ROOT}/archive-shape-checked-before-packing.yml"
expect_fail_named archive-shape-checked-before-packing "${TEST_ROOT}/archive-shape-checked-before-packing.yml" \
  "job \`build_binaries_buildbuddy_macos_x86\` step \`Package artifacts\` writes an archive after \`scripts/check-release-archive-shape\` has read it" archive-shape
mutate archive-shape-packed-in-a-later-step "${TEST_ROOT}/archive-shape-packed-in-a-later-step.yml"
expect_fail_named archive-shape-packed-in-a-later-step "${TEST_ROOT}/archive-shape-packed-in-a-later-step.yml" \
  "job \`build_binaries\` packs release archives in 2 steps; expected exactly one" archive-shape
mutate archive-shape-checked-after-the-loop "${TEST_ROOT}/archive-shape-checked-after-the-loop.yml"
expect_fail_named archive-shape-checked-after-the-loop "${TEST_ROOT}/archive-shape-checked-after-the-loop.yml" \
  "job \`build_binaries\` step \`Package artifacts\` runs \`scripts/check-release-archive-shape\` after the loop that packs has ended, so not on each archive" archive-shape
mutate archive-shape-tooling-without-the-check "${TEST_ROOT}/archive-shape-tooling-without-the-check.yml"
expect_fail_named archive-shape-tooling-without-the-check "${TEST_ROOT}/archive-shape-tooling-without-the-check.yml" \
  "job \`build_binaries_buildbuddy\` does not check out \`scripts/check-release-archive-shape\` with its release tooling (\`.release-tooling\`), which its packing step needs" archive-shape
mutate archive-shape-tooling-without-the-reader "${TEST_ROOT}/archive-shape-tooling-without-the-reader.yml"
expect_fail_named archive-shape-tooling-without-the-reader "${TEST_ROOT}/archive-shape-tooling-without-the-reader.yml" \
  "job \`build_binaries\` does not check out \`sdks/python/meerkat/_release_archive.py\` with its release tooling (\`.release-tooling\`), which its packing step needs" archive-shape
mutate archive-shape-tooling-without-the-packer "${TEST_ROOT}/archive-shape-tooling-without-the-packer.yml"
expect_fail_named archive-shape-tooling-without-the-packer "${TEST_ROOT}/archive-shape-tooling-without-the-packer.yml" \
  "job \`build_binaries_macos_x86_cross\` does not check out \`scripts/release-pack-archive\` with its release tooling (\`.release-tooling\`), which its packing step needs" archive-shape
mutate archive-shape-check-from-the-release-tree "${TEST_ROOT}/archive-shape-check-from-the-release-tree.yml"
expect_fail_named archive-shape-check-from-the-release-tree "${TEST_ROOT}/archive-shape-check-from-the-release-tree.yml" \
  "job \`build_binaries_buildbuddy_macos_x86\` step \`Package artifacts\` does not run \`scripts/check-release-archive-shape\` from \`.release-tooling\`, its checkout of the workflow's own commit" archive-shape
mutate archive-shape-windows-action-from-the-release-tree "${TEST_ROOT}/archive-shape-windows-action-from-the-release-tree.yml"
expect_fail_named archive-shape-windows-action-from-the-release-tree "${TEST_ROOT}/archive-shape-windows-action-from-the-release-tree.yml" \
  "job \`build_binaries_windows_cross\` does not pack through \`.github/actions/build-windows-cross/action.yml\` of the workflow's own commit (\`./.release-tooling/.github/actions/build-windows-cross\`)" archive-shape
mutate_tree archive-shape-windows-unchecked "${TEST_ROOT}/archive-shape-windows-unchecked"
expect_tree_fail_named archive-shape-windows-unchecked "${TEST_ROOT}/archive-shape-windows-unchecked" \
  "\`.github/actions/build-windows-cross/action.yml\` does not run \`scripts/check-release-archive-shape\` on each archive after it is packed" archive-shape
mutate_tree archive-shape-windows-checker-elsewhere "${TEST_ROOT}/archive-shape-windows-checker-elsewhere"
expect_tree_fail_named archive-shape-windows-checker-elsewhere "${TEST_ROOT}/archive-shape-windows-checker-elsewhere" \
  "\`.github/actions/build-windows-cross/action.yml\` does not take \`scripts/check-release-archive-shape\` from the checkout it is loaded from" archive-shape
mutate_tree archive-shape-checker-missing "${TEST_ROOT}/archive-shape-checker-missing"
expect_tree_fail_named archive-shape-checker-missing "${TEST_ROOT}/archive-shape-checker-missing" \
  "\`scripts/check-release-archive-shape\` is missing" archive-shape
mutate_tree archive-shape-reader-missing "${TEST_ROOT}/archive-shape-reader-missing"
expect_tree_fail_named archive-shape-reader-missing "${TEST_ROOT}/archive-shape-reader-missing" \
  "\`sdks/python/meerkat/_release_archive.py\`, the SDK reader \`scripts/check-release-archive-shape\` loads, is missing" archive-shape

# The publishers read too: an archive of a prebuild or of an earlier run
# (assets_run_id) passed no build job of this run. The step right before each
# upload of archives is the read of exactly those archives, and nothing can
# skip it, follow it or outlive its failure.
CRITICAL_UNREAD="job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives, and the step before it is not the read of them: a step that starts with \`set -euo pipefail\`, runs \`python3 scripts/check-release-archive-shape critical-release-artifacts/*.tar.gz\` and nothing else"
mutate archive-shape-critical-publisher-unread "${TEST_ROOT}/archive-shape-critical-publisher-unread.yml"
expect_fail_named archive-shape-critical-publisher-unread "${TEST_ROOT}/archive-shape-critical-publisher-unread.yml" \
  "$CRITICAL_UNREAD" archive-shape
mutate archive-shape-trailing-publisher-reads-no-zip "${TEST_ROOT}/archive-shape-trailing-publisher-reads-no-zip.yml"
expect_fail_named archive-shape-trailing-publisher-reads-no-zip "${TEST_ROOT}/archive-shape-trailing-publisher-reads-no-zip.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` uploads release archives, and the step before it is not the read of them: a step that starts with \`set -euo pipefail\`, runs \`python3 scripts/check-release-archive-shape prepared-release-artifacts/*.tar.gz prepared-release-artifacts/*.zip\` and nothing else" archive-shape
mutate archive-shape-publisher-step-after-the-read "${TEST_ROOT}/archive-shape-publisher-step-after-the-read.yml"
expect_fail_named archive-shape-publisher-step-after-the-read "${TEST_ROOT}/archive-shape-publisher-step-after-the-read.yml" \
  "$CRITICAL_UNREAD" archive-shape
mutate archive-shape-publisher-read-may-fail "${TEST_ROOT}/archive-shape-publisher-read-may-fail.yml"
expect_fail_named archive-shape-publisher-read-may-fail "${TEST_ROOT}/archive-shape-publisher-read-may-fail.yml" \
  "$CRITICAL_UNREAD" archive-shape
mutate archive-shape-publisher-read-conditional "${TEST_ROOT}/archive-shape-publisher-read-conditional.yml"
expect_fail_named archive-shape-publisher-read-conditional "${TEST_ROOT}/archive-shape-publisher-read-conditional.yml" \
  "job \`publish_github_release\` step \`Read every archive as the SDKs read it\` reads the archives under \`if\`; the read is a step with a name and the one command, so that nothing skips it, moves it or lets it fail" archive-shape
mutate archive-shape-publisher-read-tolerated "${TEST_ROOT}/archive-shape-publisher-read-tolerated.yml"
expect_fail_named archive-shape-publisher-read-tolerated "${TEST_ROOT}/archive-shape-publisher-read-tolerated.yml" \
  "job \`publish_critical_release_assets\` step \`Read every critical archive as the SDKs read it\` reads the archives under \`continue-on-error\`; the read is a step with a name and the one command, so that nothing skips it, moves it or lets it fail" archive-shape
mutate archive-shape-publisher-upload-after-a-failure "${TEST_ROOT}/archive-shape-publisher-upload-after-a-failure.yml"
expect_fail_named archive-shape-publisher-upload-after-a-failure "${TEST_ROOT}/archive-shape-publisher-upload-after-a-failure.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` uploads release archives under a condition that lets it run after a failed step (\`always()\`)" archive-shape
mutate archive-shape-publisher-helpers-of-the-tag "${TEST_ROOT}/archive-shape-publisher-helpers-of-the-tag.yml"
expect_fail_named archive-shape-publisher-helpers-of-the-tag "${TEST_ROOT}/archive-shape-publisher-helpers-of-the-tag.yml" \
  "job \`publish_github_release\` reads the archives with the helpers of \`\${{ github.event.inputs.release_tag }}\`, not of the workflow's own commit (a checkout without \`ref\`): another tree may hold no \`scripts/check-release-archive-shape\`" archive-shape
mutate archive-shape-publisher-sparse-helpers "${TEST_ROOT}/archive-shape-publisher-sparse-helpers.yml"
expect_fail_named archive-shape-publisher-sparse-helpers "${TEST_ROOT}/archive-shape-publisher-sparse-helpers.yml" \
  "job \`publish_critical_release_assets\` does not check out \`sdks/python/meerkat/_release_archive.py\`, which its read of the archives needs" archive-shape
mutate archive-shape-publisher-without-a-checkout "${TEST_ROOT}/archive-shape-publisher-without-a-checkout.yml"
expect_fail_named archive-shape-publisher-without-a-checkout "${TEST_ROOT}/archive-shape-publisher-without-a-checkout.yml" \
  "job \`publish_critical_release_assets\` checks out its working tree 0 times before it reads the archives; expected exactly one checkout without a \`path\`" archive-shape
mutate archive-shape-upload-from-another-directory "${TEST_ROOT}/archive-shape-upload-from-another-directory.yml"
expect_fail_named archive-shape-upload-from-another-directory "${TEST_ROOT}/archive-shape-upload-from-another-directory.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` uploads release archives from \`working_directory: staging\`; the read before it runs in the job's working tree, so the upload must take its archives from there" archive-shape
mutate archive-shape-publisher-default-directory "${TEST_ROOT}/archive-shape-publisher-default-directory.yml"
expect_fail_named archive-shape-publisher-default-directory "${TEST_ROOT}/archive-shape-publisher-default-directory.yml" \
  "job \`publish_critical_release_assets\` runs its steps under \`defaults\`; the read before \`Publish Linux and macOS arm64 release assets\` must run in the job's working tree, where the upload expands its patterns" archive-shape
mutate archive-shape-upload-by-a-wide-pattern "${TEST_ROOT}/archive-shape-upload-by-a-wide-pattern.yml"
expect_fail_named archive-shape-upload-by-a-wide-pattern "${TEST_ROOT}/archive-shape-upload-by-a-wide-pattern.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` uploads by the pattern \`prepared-release-artifacts/*\`, which can match a release archive without naming one as \`<directory>/*.tar.gz\` or \`<directory>/*.zip\`, the form the read before the upload is held to" archive-shape
expect_fail_named archive-shape-upload-by-a-wide-pattern "${TEST_ROOT}/archive-shape-upload-by-a-wide-pattern.yml" \
  "job \`publish_github_release\` uploads no release archive the check can hold to the read (a \`softprops/action-gh-release\` step whose \`files\` name \`<directory>/*.tar.gz\` or \`<directory>/*.zip\`)" archive-shape
mutate archive-shape-archives-through-gh-upload "${TEST_ROOT}/archive-shape-archives-through-gh-upload.yml"
expect_fail_named archive-shape-archives-through-gh-upload "${TEST_ROOT}/archive-shape-archives-through-gh-upload.yml" \
  "job \`publish_critical_release_assets\` step \`Upload the archives directly\` uploads with \`gh release upload\`; release archives go up through \`softprops/action-gh-release\` in the step right after \`scripts/check-release-archive-shape\` has read them, and only \`attach_semver_baseline\` attaches with \`gh release upload\`" archive-shape
mutate archive-shape-a-third-uploader "${TEST_ROOT}/archive-shape-a-third-uploader.yml"
expect_fail_named archive-shape-a-third-uploader "${TEST_ROOT}/archive-shape-a-third-uploader.yml" \
  "job \`attach_semver_baseline\` step \`Attach more\` uploads release archives, and the step before it is not the read of them: a step that starts with \`set -euo pipefail\`, runs \`python3 scripts/check-release-archive-shape semver-baseline/*.tar.gz\` and nothing else" archive-shape
# Equivalent: the read's patterns on lines of their own, in another order.
mutate archive-shape-publisher-read-on-three-lines "${TEST_ROOT}/archive-shape-publisher-read-on-three-lines.yml"
expect_pass archive-shape-publisher-read-on-three-lines "${TEST_ROOT}/archive-shape-publisher-read-on-three-lines.yml" archive-shape
mutate archive-shape-publisher-read-without-strict-mode "${TEST_ROOT}/archive-shape-publisher-read-without-strict-mode.yml"
expect_fail_named archive-shape-publisher-read-without-strict-mode "${TEST_ROOT}/archive-shape-publisher-read-without-strict-mode.yml" \
  "$CRITICAL_UNREAD" archive-shape
mutate archive-shape-publisher-job-continues "${TEST_ROOT}/archive-shape-publisher-job-continues.yml"
expect_fail_named archive-shape-publisher-job-continues "${TEST_ROOT}/archive-shape-publisher-job-continues.yml" \
  "job \`publish_github_release\` sets \`continue-on-error\`: a refused archive must fail the job that read it" archive-shape

# The read can fail its job, in each place that packs: its line is the bare
# command, its step starts with the strict mode line, and neither the step
# nor its job goes on after an error. Each single change below let a refused
# archive through while the check passed.
NOT_BARE="runs \`scripts/check-release-archive-shape\` in a line that is not the bare command"
mutate archive-shape-read-or-true-hosted "${TEST_ROOT}/archive-shape-read-or-true-hosted.yml"
expect_fail_named archive-shape-read-or-true-hosted "${TEST_ROOT}/archive-shape-read-or-true-hosted.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\" || true\`)" archive-shape
mutate archive-shape-read-or-true-buildbuddy "${TEST_ROOT}/archive-shape-read-or-true-buildbuddy.yml"
expect_fail_named archive-shape-read-or-true-buildbuddy "${TEST_ROOT}/archive-shape-read-or-true-buildbuddy.yml" \
  "job \`build_binaries_buildbuddy\` step \`Package artifacts\` ${NOT_BARE} (\`python3 .release-tooling/scripts/check-release-archive-shape \"\${archive_path}\" || true\`)" archive-shape
mutate_tree archive-shape-read-or-true-windows "${TEST_ROOT}/archive-shape-read-or-true-windows"
expect_tree_fail_named archive-shape-read-or-true-windows "${TEST_ROOT}/archive-shape-read-or-true-windows" \
  "\`.github/actions/build-windows-cross/action.yml\` ${NOT_BARE} (\`python3 \"\${SHAPE_CHECK}\" \"dist/\${artifact_name}\" || true\`)" archive-shape
mutate archive-shape-read-inside-if "${TEST_ROOT}/archive-shape-read-inside-if.yml"
expect_fail_named archive-shape-read-inside-if "${TEST_ROOT}/archive-shape-read-inside-if.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`if ! python3 .release-tooling/scripts/check-release-archive-shape" archive-shape
mutate archive-shape-read-echoed "${TEST_ROOT}/archive-shape-read-echoed.yml"
expect_fail_named archive-shape-read-echoed "${TEST_ROOT}/archive-shape-read-echoed.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`echo python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\"\`)" archive-shape
mutate archive-shape-read-continues-an-echo "${TEST_ROOT}/archive-shape-read-continues-an-echo.yml"
expect_fail_named archive-shape-read-continues-an-echo "${TEST_ROOT}/archive-shape-read-continues-an-echo.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`echo python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\"\`)" archive-shape
mutate archive-shape-packing-without-strict-mode "${TEST_ROOT}/archive-shape-packing-without-strict-mode.yml"
expect_fail_named archive-shape-packing-without-strict-mode "${TEST_ROOT}/archive-shape-packing-without-strict-mode.yml" \
  "job \`build_binaries_buildbuddy\` step \`Package artifacts\` does not start with \`set -euo pipefail\`: a failed read must stop the step whatever follows it" archive-shape
mutate archive-shape-packing-step-continues "${TEST_ROOT}/archive-shape-packing-step-continues.yml"
expect_fail_named archive-shape-packing-step-continues "${TEST_ROOT}/archive-shape-packing-step-continues.yml" \
  "job \`build_binaries\` step \`Package artifacts\` sets \`continue-on-error\`: a refused archive must fail the step, or the steps after it stamp, attest and upload it" archive-shape
mutate archive-shape-packing-job-continues "${TEST_ROOT}/archive-shape-packing-job-continues.yml"
expect_fail_named archive-shape-packing-job-continues "${TEST_ROOT}/archive-shape-packing-job-continues.yml" \
  "job \`build_binaries\` sets \`continue-on-error\`: a refused archive must fail the job that read it" archive-shape
mutate archive-shape-windows-step-continues "${TEST_ROOT}/archive-shape-windows-step-continues.yml"
expect_fail_named archive-shape-windows-step-continues "${TEST_ROOT}/archive-shape-windows-step-continues.yml" \
  "job \`build_binaries_windows_cross\` step \`Build and package\` sets \`continue-on-error\`: a refused archive must fail the step, or the steps after it stamp, attest and upload it" archive-shape
mutate archive-shape-windows-job-continues "${TEST_ROOT}/archive-shape-windows-job-continues.yml"
expect_fail_named archive-shape-windows-job-continues "${TEST_ROOT}/archive-shape-windows-job-continues.yml" \
  "job \`build_binaries_windows_cross\` sets \`continue-on-error\`: a refused archive must fail the job that read it" archive-shape
mutate_tree archive-shape-windows-action-without-strict-mode "${TEST_ROOT}/archive-shape-windows-action-without-strict-mode"
expect_tree_fail_named archive-shape-windows-action-without-strict-mode "${TEST_ROOT}/archive-shape-windows-action-without-strict-mode" \
  "\`.github/actions/build-windows-cross/action.yml\` step \`Package Windows archives\` does not start with \`set -euo pipefail\`: a failed read must stop the step whatever follows it" archive-shape
mutate_tree archive-shape-windows-action-step-continues "${TEST_ROOT}/archive-shape-windows-action-step-continues"
expect_tree_fail_named archive-shape-windows-action-step-continues "${TEST_ROOT}/archive-shape-windows-action-step-continues" \
  "\`.github/actions/build-windows-cross/action.yml\` step \`Package Windows archives\` sets \`continue-on-error\`: a refused archive must fail the step, or the caller stamps, attests and uploads it" archive-shape

# A line the checks' parser does not read is refused. YAML reads a quoted key,
# a key with a space before its colon, a flow mapping and an alias as the plain
# form, so a check that steps over such a line answers for another workflow
# than the one the runner runs. Each single change below passed the check.
UNREAD="is in a form the contract checks do not read"
STEP_KEY="(a step's key is written \`<key>:\`, unquoted and with no space before the colon)"
mutate archive-shape-read-step-quoted-if "${TEST_ROOT}/archive-shape-read-step-quoted-if.yml"
expect_fail_named archive-shape-read-step-quoted-if "${TEST_ROOT}/archive-shape-read-step-quoted-if.yml" \
  "${UNREAD} ${STEP_KEY}: \`\"if\": false\`" archive-shape
mutate archive-shape-read-step-spaced-continue-on-error "${TEST_ROOT}/archive-shape-read-step-spaced-continue-on-error.yml"
expect_fail_named archive-shape-read-step-spaced-continue-on-error "${TEST_ROOT}/archive-shape-read-step-spaced-continue-on-error.yml" \
  "${UNREAD} ${STEP_KEY}: \`continue-on-error : true\`" archive-shape
mutate archive-shape-upload-quoted-if "${TEST_ROOT}/archive-shape-upload-quoted-if.yml"
expect_fail_named archive-shape-upload-quoted-if "${TEST_ROOT}/archive-shape-upload-quoted-if.yml" \
  "${UNREAD} ${STEP_KEY}: \`\"if\": always()\`" archive-shape
mutate archive-shape-job-quoted-defaults "${TEST_ROOT}/archive-shape-job-quoted-defaults.yml"
expect_fail_named archive-shape-job-quoted-defaults "${TEST_ROOT}/archive-shape-job-quoted-defaults.yml" \
  "${UNREAD} (a job's key is written \`<key>:\`, unquoted and with no space before the colon): \`\"defaults\":\`" archive-shape
mutate archive-shape-upload-quoted-working-directory "${TEST_ROOT}/archive-shape-upload-quoted-working-directory.yml"
expect_fail_named archive-shape-upload-quoted-working-directory "${TEST_ROOT}/archive-shape-upload-quoted-working-directory.yml" \
  "${UNREAD} (a key of \`with\` or \`env\` is written \`<key>:\`, unquoted and with no space before the colon): \`\"working_directory\": elsewhere\`" archive-shape
mutate archive-shape-packing-step-quoted-continue-on-error "${TEST_ROOT}/archive-shape-packing-step-quoted-continue-on-error.yml"
expect_fail_named archive-shape-packing-step-quoted-continue-on-error "${TEST_ROOT}/archive-shape-packing-step-quoted-continue-on-error.yml" \
  "${UNREAD} ${STEP_KEY}: \`\"continue-on-error\": true\`" archive-shape
mutate archive-shape-step-dash-two-spaces "${TEST_ROOT}/archive-shape-step-dash-two-spaces.yml"
expect_fail_named archive-shape-step-dash-two-spaces "${TEST_ROOT}/archive-shape-step-dash-two-spaces.yml" \
  "${UNREAD} (a step starts as \`- <key>:\` with one space after the dash): \`-  name: Read every critical archive as the SDKs read it\`" archive-shape
mutate archive-shape-upload-with-on-one-line "${TEST_ROOT}/archive-shape-upload-with-on-one-line.yml"
expect_fail_named archive-shape-upload-with-on-one-line "${TEST_ROOT}/archive-shape-upload-with-on-one-line.yml" \
  "${UNREAD} (\`with\` is written as a block, one key to a line): \`with: {files: critical-release-artifacts/*.tar.gz," archive-shape
mutate archive-shape-job-name-quoted "${TEST_ROOT}/archive-shape-job-name-quoted.yml"
expect_fail_named archive-shape-job-name-quoted "${TEST_ROOT}/archive-shape-job-name-quoted.yml" \
  "${UNREAD} (a job is named \`<name>:\` on a line of its own): \`\"publish_github_release\":\`" archive-shape
mutate archive-shape-upload-uses-an-alias "${TEST_ROOT}/archive-shape-upload-uses-an-alias.yml"
expect_fail_named archive-shape-upload-uses-an-alias "${TEST_ROOT}/archive-shape-upload-uses-an-alias.yml" \
  "${UNREAD} (a YAML alias or anchor as its value): \`uses: *release_upload\`" archive-shape
mutate_tree archive-shape-windows-action-quoted-continue-on-error "${TEST_ROOT}/archive-shape-windows-action-quoted-continue-on-error"
expect_tree_fail_named archive-shape-windows-action-quoted-continue-on-error "${TEST_ROOT}/archive-shape-windows-action-quoted-continue-on-error" \
  "${UNREAD} ${STEP_KEY}: \`\"continue-on-error\": true\`" archive-shape
# Equivalent: a comment after `with:` leaves it a block the parser reads.
mutate archive-shape-with-under-a-comment "${TEST_ROOT}/archive-shape-with-under-a-comment.yml"
expect_pass archive-shape-with-under-a-comment "${TEST_ROOT}/archive-shape-with-under-a-comment.yml" archive-shape

# What an upload's condition and patterns say to the runner and to the release
# action, not only to this check's spelling of them.
mutate archive-shape-upload-status-function-case "${TEST_ROOT}/archive-shape-upload-status-function-case.yml"
expect_fail_named archive-shape-upload-status-function-case "${TEST_ROOT}/archive-shape-upload-status-function-case.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives under a condition that lets it run after a failed step (\`always()\`)" archive-shape
mutate archive-shape-files-comma "${TEST_ROOT}/archive-shape-files-comma.yml"
expect_fail_named archive-shape-files-comma "${TEST_ROOT}/archive-shape-files-comma.yml" \
  "job \`publish_critical_release_assets\` step \`Publish the prebuilt commit description\` uploads by the pattern \`release-artifacts/*\`, which can match a release archive" archive-shape
mutate archive-shape-upload-unless-success "${TEST_ROOT}/archive-shape-upload-unless-success.yml"
expect_fail_named archive-shape-upload-unless-success "${TEST_ROOT}/archive-shape-upload-unless-success.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` uploads release archives under a condition that names \`success()\`" archive-shape

# No other door to the release: `gh release` reads, the baseline's job alone
# uploads with it, and a publisher uses no action but the three the check
# names.
mutate archive-shape-gh-upload-two-spaces "${TEST_ROOT}/archive-shape-gh-upload-two-spaces.yml"
expect_fail_named archive-shape-gh-upload-two-spaces "${TEST_ROOT}/archive-shape-gh-upload-two-spaces.yml" \
  "job \`publish_critical_release_assets\` step \`Upload early\` uploads with \`gh release upload\`" archive-shape
mutate archive-shape-gh-release-create "${TEST_ROOT}/archive-shape-gh-release-create.yml"
expect_fail_named archive-shape-gh-release-create "${TEST_ROOT}/archive-shape-gh-release-create.yml" \
  "job \`publish_critical_release_assets\` step \`Create the release\` runs \`gh release create\`; the workflow reads a release with \`gh release download\` and \`gh release view\`" archive-shape
mutate archive-shape-publisher-another-release-action "${TEST_ROOT}/archive-shape-publisher-another-release-action.yml"
expect_fail_named archive-shape-publisher-another-release-action "${TEST_ROOT}/archive-shape-publisher-another-release-action.yml" \
  "job \`publish_critical_release_assets\` step \`Upload with another action\` uses \`ncipollo/release-action\`; a publisher uses only \`actions/checkout\`, \`actions/download-artifact\`, \`softprops/action-gh-release\`" archive-shape

# What the read runs: the check of this repository at the workflow's own
# commit, from the job's one checkout, under no variable that changes what the
# shell or the interpreter runs before it.
mutate archive-shape-publisher-second-checkout "${TEST_ROOT}/archive-shape-publisher-second-checkout.yml"
expect_fail_named archive-shape-publisher-second-checkout "${TEST_ROOT}/archive-shape-publisher-second-checkout.yml" \
  "job \`publish_critical_release_assets\` step \`Checkout the tag's helpers\` checks out again, at \`path: .\`, before the archives are read" archive-shape
mutate archive-shape-publisher-checkout-of-another-repository "${TEST_ROOT}/archive-shape-publisher-checkout-of-another-repository.yml"
expect_fail_named archive-shape-publisher-checkout-of-another-repository "${TEST_ROOT}/archive-shape-publisher-checkout-of-another-repository.yml" \
  "job \`publish_critical_release_assets\` reads the archives with the helpers of the repository \`someone/fork\`" archive-shape
mutate archive-shape-publisher-checkout-conditional "${TEST_ROOT}/archive-shape-publisher-checkout-conditional.yml"
expect_fail_named archive-shape-publisher-checkout-conditional "${TEST_ROOT}/archive-shape-publisher-checkout-conditional.yml" \
  "job \`publish_critical_release_assets\` step \`Checkout\` checks out under \`if\`" archive-shape
mutate archive-shape-publisher-checkout-with-submodules "${TEST_ROOT}/archive-shape-publisher-checkout-with-submodules.yml"
expect_fail_named archive-shape-publisher-checkout-with-submodules "${TEST_ROOT}/archive-shape-publisher-checkout-with-submodules.yml" \
  "job \`publish_critical_release_assets\` step \`Checkout\` checks out with \`submodules\`; the checkout the read runs from takes only \`fetch-depth\`, \`persist-credentials\`, \`ref\`, \`sparse-checkout\`, \`sparse-checkout-cone-mode\`" archive-shape
mutate archive-shape-publisher-job-bash-env "${TEST_ROOT}/archive-shape-publisher-job-bash-env.yml"
expect_fail_named archive-shape-publisher-job-bash-env "${TEST_ROOT}/archive-shape-publisher-job-bash-env.yml" \
  "job \`publish_critical_release_assets\` names \`BASH_ENV\`" archive-shape
mutate archive-shape-publisher-job-pythonpath "${TEST_ROOT}/archive-shape-publisher-job-pythonpath.yml"
expect_fail_named archive-shape-publisher-job-pythonpath "${TEST_ROOT}/archive-shape-publisher-job-pythonpath.yml" \
  "job \`publish_github_release\` names \`PYTHONPATH\`" archive-shape
mutate archive-shape-workflow-python-variable "${TEST_ROOT}/archive-shape-workflow-python-variable.yml"
expect_fail_named archive-shape-workflow-python-variable "${TEST_ROOT}/archive-shape-workflow-python-variable.yml" \
  "the workflow above its jobs names \`PYTHONSTARTUP\`" archive-shape
mutate archive-shape-packing-step-writes-pythonpath "${TEST_ROOT}/archive-shape-packing-step-writes-pythonpath.yml"
expect_fail_named archive-shape-packing-step-writes-pythonpath "${TEST_ROOT}/archive-shape-packing-step-writes-pythonpath.yml" \
  "job \`build_binaries\` names \`PYTHONPATH\`" archive-shape
mutate_tree archive-shape-windows-action-pythonpath "${TEST_ROOT}/archive-shape-windows-action-pythonpath"
expect_tree_fail_named archive-shape-windows-action-pythonpath "${TEST_ROOT}/archive-shape-windows-action-pythonpath" \
  "\`.github/actions/build-windows-cross/action.yml\` names \`PYTHONPATH\`" archive-shape
mutate_tree archive-shape-windows-check-reassigned "${TEST_ROOT}/archive-shape-windows-check-reassigned"
expect_tree_fail_named archive-shape-windows-check-reassigned "${TEST_ROOT}/archive-shape-windows-check-reassigned" \
  "\`.github/actions/build-windows-cross/action.yml\` assigns \`SHAPE_CHECK\` in a script" archive-shape
mutate_tree archive-shape-windows-action-continues-on-the-dash-line "${TEST_ROOT}/archive-shape-windows-action-continues-on-the-dash-line"
expect_tree_fail_named archive-shape-windows-action-continues-on-the-dash-line "${TEST_ROOT}/archive-shape-windows-action-continues-on-the-dash-line" \
  "\`.github/actions/build-windows-cross/action.yml\` step \`Package Windows archives\` sets \`continue-on-error\`" archive-shape

# A publisher's steps before its read are the ones the check holds by name:
# a step added there runs in the tree and the environment of the read. And
# no step of a publisher, held or not, changes the search path or writes the
# file the runner takes later steps' environment from.
mutate archive-shape-publisher-step-added "${TEST_ROOT}/archive-shape-publisher-step-added.yml"
expect_fail_named archive-shape-publisher-step-added "${TEST_ROOT}/archive-shape-publisher-step-added.yml" \
  "job \`publish_critical_release_assets\` runs \`Refresh helpers\` before its read of the archives, a step the check does not hold for that job" archive-shape
mutate archive-shape-publisher-step-renamed "${TEST_ROOT}/archive-shape-publisher-step-renamed.yml"
expect_fail_named archive-shape-publisher-step-renamed "${TEST_ROOT}/archive-shape-publisher-step-renamed.yml" \
  "job \`publish_github_release\` does not run \`Prepare and verify complete release asset set\` before its read of the archives, where the check holds it" archive-shape
mutate archive-shape-publisher-writes-github-path "${TEST_ROOT}/archive-shape-publisher-writes-github-path.yml"
expect_fail_named archive-shape-publisher-writes-github-path "${TEST_ROOT}/archive-shape-publisher-writes-github-path.yml" \
  "job \`publish_critical_release_assets\` names \`GITHUB_PATH\`" archive-shape
mutate archive-shape-publisher-sets-path "${TEST_ROOT}/archive-shape-publisher-sets-path.yml"
expect_fail_named archive-shape-publisher-sets-path "${TEST_ROOT}/archive-shape-publisher-sets-path.yml" \
  "job \`publish_github_release\` sets \`PATH\`" archive-shape
mutate archive-shape-job-env-on-one-line "${TEST_ROOT}/archive-shape-job-env-on-one-line.yml"
expect_fail_named archive-shape-job-env-on-one-line "${TEST_ROOT}/archive-shape-job-env-on-one-line.yml" \
  "${UNREAD} (\`env\` is written as a block under its key): \`env: {GH_PAGER: cat}\`" archive-shape

# An archive written again after its read, in the spellings the rule did not
# take: tar's option cluster without its dash, tar under another name, and
# `zip` without an option.
REWRITTEN="writes an archive after \`scripts/check-release-archive-shape\` has read it"
mutate archive-shape-repacked-by-tar-without-a-dash "${TEST_ROOT}/archive-shape-repacked-by-tar-without-a-dash.yml"
expect_fail_named archive-shape-repacked-by-tar-without-a-dash "${TEST_ROOT}/archive-shape-repacked-by-tar-without-a-dash.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${REWRITTEN}" archive-shape
mutate archive-shape-repacked-by-bsdtar "${TEST_ROOT}/archive-shape-repacked-by-bsdtar.yml"
expect_fail_named archive-shape-repacked-by-bsdtar "${TEST_ROOT}/archive-shape-repacked-by-bsdtar.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${REWRITTEN}" archive-shape
mutate_tree archive-shape-windows-zip-appended "${TEST_ROOT}/archive-shape-windows-zip-appended"
expect_tree_fail_named archive-shape-windows-zip-appended "${TEST_ROOT}/archive-shape-windows-zip-appended" \
  "\`.github/actions/build-windows-cross/action.yml\` ${REWRITTEN}" archive-shape

# Lists of what is allowed, where a list of what is refused kept growing. An
# action's input in another case, a job at another column and a name under a
# job's or the workflow's `env` in another form are lines the parser does not
# read. A publisher's job keys, its runner, the names under the workflow's
# `env` and a publisher's steps after its upload are the ones the check names.
# A job calls no workflow of another repository. And the names that change
# what a read runs gain bash's functions and options and the loader's
# variables. Each single change below passed the check.
ENV_NAME="(a name under \`env\` is written \`<NAME>:\`, unquoted and with no space before the colon)"
mutate archive-shape-upload-input-in-another-case "${TEST_ROOT}/archive-shape-upload-input-in-another-case.yml"
expect_fail_named archive-shape-upload-input-in-another-case "${TEST_ROOT}/archive-shape-upload-input-in-another-case.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives from \`working_directory: elsewhere\`" archive-shape
mutate archive-shape-job-at-another-column "${TEST_ROOT}/archive-shape-job-at-another-column.yml"
expect_fail_named archive-shape-job-at-another-column "${TEST_ROOT}/archive-shape-job-at-another-column.yml" \
  "${UNREAD} (a job's keys stand at column 4, the first on the line under its name): \`runs-on: ubuntu-24.04\`" archive-shape
mutate archive-shape-job-calls-a-workflow-elsewhere "${TEST_ROOT}/archive-shape-job-calls-a-workflow-elsewhere.yml"
expect_fail_named archive-shape-job-calls-a-workflow-elsewhere "${TEST_ROOT}/archive-shape-job-calls-a-workflow-elsewhere.yml" \
  "job \`publish_elsewhere\` calls the workflow \`someone/workflows/.github/workflows/upload.yml@main\`; a job of the release workflow calls only a workflow of this repository" archive-shape
mutate archive-shape-publisher-in-a-container "${TEST_ROOT}/archive-shape-publisher-in-a-container.yml"
expect_fail_named archive-shape-publisher-in-a-container "${TEST_ROOT}/archive-shape-publisher-in-a-container.yml" \
  "job \`publish_critical_release_assets\` sets \`container\`; a publisher's job keys are \`name\`, \`needs\`, \`if\`, \`runs-on\`, \`permissions\`, \`steps\`, \`timeout-minutes\`, \`concurrency\`, \`environment\`, \`outputs\`" archive-shape
mutate archive-shape-publisher-on-another-runner "${TEST_ROOT}/archive-shape-publisher-on-another-runner.yml"
expect_fail_named archive-shape-publisher-on-another-runner "${TEST_ROOT}/archive-shape-publisher-on-another-runner.yml" \
  "job \`publish_github_release\` runs on \`[self-hosted, linux]\`; a publisher's read of the archives runs on an Ubuntu image GitHub hosts" archive-shape
mutate archive-shape-publisher-env-at-another-column "${TEST_ROOT}/archive-shape-publisher-env-at-another-column.yml"
expect_fail_named archive-shape-publisher-env-at-another-column "${TEST_ROOT}/archive-shape-publisher-env-at-another-column.yml" \
  "${UNREAD} (the names under this \`env\` stand at column 6): \`GH_PAGER: cat\`" archive-shape
mutate archive-shape-workflow-env-name-escaped "${TEST_ROOT}/archive-shape-workflow-env-name-escaped.yml"
expect_fail_named archive-shape-workflow-env-name-escaped "${TEST_ROOT}/archive-shape-workflow-env-name-escaped.yml" \
  "${UNREAD} ${ENV_NAME}: \`\"PA\\x54H\": /opt/tools/bin:/usr/bin:/bin\`" archive-shape
mutate archive-shape-workflow-env-name-added "${TEST_ROOT}/archive-shape-workflow-env-name-added.yml"
expect_fail_named archive-shape-workflow-env-name-added "${TEST_ROOT}/archive-shape-workflow-env-name-added.yml" \
  "the workflow sets \`HOME\` for every job; the names under its \`env\` are \`CARGO_TERM_COLOR\`, \`MEERKAT_RELEASE_BUILDBUDDY\`" archive-shape
mutate archive-shape-build-job-env-name-escaped "${TEST_ROOT}/archive-shape-build-job-env-name-escaped.yml"
expect_fail_named archive-shape-build-job-env-name-escaped "${TEST_ROOT}/archive-shape-build-job-env-name-escaped.yml" \
  "${UNREAD} ${ENV_NAME}: \`\"BASH\\x5fENV\": dist/profile\`" archive-shape
mutate archive-shape-build-job-loader-variables "${TEST_ROOT}/archive-shape-build-job-loader-variables.yml"
expect_fail_named archive-shape-build-job-loader-variables "${TEST_ROOT}/archive-shape-build-job-loader-variables.yml" \
  "job \`build_binaries_buildbuddy\` names \`DYLD_INSERT_LIBRARIES\`, \`LD_PRELOAD\`" archive-shape
mutate archive-shape-build-job-shell-options "${TEST_ROOT}/archive-shape-build-job-shell-options.yml"
expect_fail_named archive-shape-build-job-shell-options "${TEST_ROOT}/archive-shape-build-job-shell-options.yml" \
  "job \`build_binaries_buildbuddy\` names \`BASHOPTS\`, \`SHELLOPTS\`" archive-shape
mutate archive-shape-build-job-function-for-later-steps "${TEST_ROOT}/archive-shape-build-job-function-for-later-steps.yml"
expect_fail_named archive-shape-build-job-function-for-later-steps "${TEST_ROOT}/archive-shape-build-job-function-for-later-steps.yml" \
  "job \`build_binaries\` names \`BASH_FUNC_python3\`" archive-shape
mutate archive-shape-publisher-step-after-the-upload "${TEST_ROOT}/archive-shape-publisher-step-after-the-upload.yml"
expect_fail_named archive-shape-publisher-step-after-the-upload "${TEST_ROOT}/archive-shape-publisher-step-after-the-upload.yml" \
  "job \`publish_critical_release_assets\` runs \`Attach one more file\` after its upload of the archives, a step the check does not hold for that job" archive-shape
mutate archive-shape-publisher-later-step-renamed "${TEST_ROOT}/archive-shape-publisher-later-step-renamed.yml"
expect_fail_named archive-shape-publisher-later-step-renamed "${TEST_ROOT}/archive-shape-publisher-later-step-renamed.yml" \
  "job \`publish_github_release\` does not run \`Check the published manifest\` after its upload of the archives, where the check holds it" archive-shape

# An input's name is read as the runner takes it, in any case. The release
# action's `files` in upper case is the same upload, with the same read before
# it: a rule that refused every input not in lower case refused that, and an
# action whose inputs are written in mixed case. Two spellings of one input
# are refused.
mutate archive-shape-upload-files-in-upper-case "${TEST_ROOT}/archive-shape-upload-files-in-upper-case.yml"
expect_pass archive-shape-upload-files-in-upper-case "${TEST_ROOT}/archive-shape-upload-files-in-upper-case.yml" archive-shape
mutate archive-shape-upload-input-named-twice "${TEST_ROOT}/archive-shape-upload-input-named-twice.yml"
expect_fail_named archive-shape-upload-input-named-twice "${TEST_ROOT}/archive-shape-upload-input-named-twice.yml" \
  "${UNREAD} (an input under \`with\` is named once, and the runner takes its name in any case): \`Files: release-artifacts/**/*.tar.gz\`" archive-shape
# A block input is found under its name in any case as well: the prebuild
# lookup's sparse checkout in another case is the same checkout.
mutate prebuild-lookup-sparse-checkout-in-another-case "${TEST_ROOT}/prebuild-lookup-sparse-checkout-in-another-case.yml"
expect_pass prebuild-lookup-sparse-checkout-in-another-case "${TEST_ROOT}/prebuild-lookup-sparse-checkout-in-another-case.yml" prebuild

# Rules of the check that no other fixture holds. Each change below is refused
# by the rule its needle names.
mutate archive-shape-publisher-writes-github-env "${TEST_ROOT}/archive-shape-publisher-writes-github-env.yml"
expect_fail_named archive-shape-publisher-writes-github-env "${TEST_ROOT}/archive-shape-publisher-writes-github-env.yml" \
  "job \`publish_critical_release_assets\` names \`GITHUB_ENV\`" archive-shape
mutate archive-shape-publisher-step-under-a-held-name "${TEST_ROOT}/archive-shape-publisher-step-under-a-held-name.yml"
expect_fail_named archive-shape-publisher-step-under-a-held-name "${TEST_ROOT}/archive-shape-publisher-step-under-a-held-name.yml" \
  "job \`publish_critical_release_assets\` runs its steps before the read of the archives in another order than the check holds" archive-shape
mutate archive-shape-publisher-later-step-under-a-held-name "${TEST_ROOT}/archive-shape-publisher-later-step-under-a-held-name.yml"
expect_fail_named archive-shape-publisher-later-step-under-a-held-name "${TEST_ROOT}/archive-shape-publisher-later-step-under-a-held-name.yml" \
  "job \`publish_critical_release_assets\` runs its steps after the upload of the archives in another order than the check holds" archive-shape
mutate archive-shape-checkout-options-at-another-column "${TEST_ROOT}/archive-shape-checkout-options-at-another-column.yml"
expect_fail_named archive-shape-checkout-options-at-another-column "${TEST_ROOT}/archive-shape-checkout-options-at-another-column.yml" \
  "${UNREAD} (the keys of \`with\` and \`env\` stand at column 10): \`fetch-depth: 0\`" archive-shape
mutate archive-shape-job-keys-at-column-3 "${TEST_ROOT}/archive-shape-job-keys-at-column-3.yml"
expect_fail_named archive-shape-job-keys-at-column-3 "${TEST_ROOT}/archive-shape-job-keys-at-column-3.yml" \
  "${UNREAD} (a job's name stands at column 2 and its keys at column 4): \`runs-on: ubuntu-24.04\`" archive-shape
mutate archive-shape-top-level-key-quoted "${TEST_ROOT}/archive-shape-top-level-key-quoted.yml"
expect_fail_named archive-shape-top-level-key-quoted "${TEST_ROOT}/archive-shape-top-level-key-quoted.yml" \
  "${UNREAD} (a top-level key is written \`<key>:\`): \`\"env\":\`" archive-shape
mutate archive-shape-workflow-env-on-one-line "${TEST_ROOT}/archive-shape-workflow-env-on-one-line.yml"
expect_fail_named archive-shape-workflow-env-on-one-line "${TEST_ROOT}/archive-shape-workflow-env-on-one-line.yml" \
  "${UNREAD} (\`env\` is written as a block under its key): \`env: {CARGO_TERM_COLOR: always, GH_PAGER: cat}\`" archive-shape
mutate archive-shape-workflow-env-after-the-jobs "${TEST_ROOT}/archive-shape-workflow-env-after-the-jobs.yml"
expect_fail_named archive-shape-workflow-env-after-the-jobs "${TEST_ROOT}/archive-shape-workflow-env-after-the-jobs.yml" \
  "the workflow sets \`HOME\` for every job" archive-shape
mutate archive-shape-workflow-env-value-alias "${TEST_ROOT}/archive-shape-workflow-env-value-alias.yml"
expect_fail_named archive-shape-workflow-env-value-alias "${TEST_ROOT}/archive-shape-workflow-env-value-alias.yml" \
  "${UNREAD} (a YAML alias or anchor as its value): \`MEERKAT_RELEASE_NOTE: *note\`" archive-shape
JOB_KEYS="a publisher's job keys are \`name\`, \`needs\`, \`if\`, \`runs-on\`, \`permissions\`, \`steps\`, \`timeout-minutes\`, \`concurrency\`, \`environment\`, \`outputs\`"
mutate archive-shape-publisher-job-env "${TEST_ROOT}/archive-shape-publisher-job-env.yml"
expect_fail_named archive-shape-publisher-job-env "${TEST_ROOT}/archive-shape-publisher-job-env.yml" \
  "job \`publish_critical_release_assets\` sets \`env\`; ${JOB_KEYS}" archive-shape
mutate archive-shape-publisher-with-a-service "${TEST_ROOT}/archive-shape-publisher-with-a-service.yml"
expect_fail_named archive-shape-publisher-with-a-service "${TEST_ROOT}/archive-shape-publisher-with-a-service.yml" \
  "job \`publish_critical_release_assets\` sets \`services\`; ${JOB_KEYS}" archive-shape
mutate archive-shape-publisher-with-a-matrix "${TEST_ROOT}/archive-shape-publisher-with-a-matrix.yml"
expect_fail_named archive-shape-publisher-with-a-matrix "${TEST_ROOT}/archive-shape-publisher-with-a-matrix.yml" \
  "job \`publish_critical_release_assets\` sets \`strategy\`; ${JOB_KEYS}" archive-shape
mutate archive-shape-publisher-on-a-label-that-starts-like-an-image "${TEST_ROOT}/archive-shape-publisher-on-a-label-that-starts-like-an-image.yml"
expect_fail_named archive-shape-publisher-on-a-label-that-starts-like-an-image "${TEST_ROOT}/archive-shape-publisher-on-a-label-that-starts-like-an-image.yml" \
  "job \`publish_github_release\` runs on \`ubuntu-24.04-release-pool\`; a publisher's read of the archives runs on an Ubuntu image GitHub hosts" archive-shape
mutate archive-shape-job-calls-a-workflow-outside-the-workflows-directory "${TEST_ROOT}/archive-shape-job-calls-a-workflow-outside-the-workflows-directory.yml"
expect_fail_named archive-shape-job-calls-a-workflow-outside-the-workflows-directory "${TEST_ROOT}/archive-shape-job-calls-a-workflow-outside-the-workflows-directory.yml" \
  "job \`publish_elsewhere\` calls the workflow \`./tools/upload.yml\`; a job of the release workflow calls only a workflow of this repository (\`./.github/workflows/\`)" archive-shape
# A publisher's runner label is read as YAML reads it: a comment after it and
# quotes around it leave the same label. The label is the one that is there:
# `ubuntu-latest` is another image after each move.
mutate archive-shape-publisher-runner-with-a-comment "${TEST_ROOT}/archive-shape-publisher-runner-with-a-comment.yml"
expect_pass archive-shape-publisher-runner-with-a-comment "${TEST_ROOT}/archive-shape-publisher-runner-with-a-comment.yml" archive-shape
mutate archive-shape-publisher-runner-quoted "${TEST_ROOT}/archive-shape-publisher-runner-quoted.yml"
expect_pass archive-shape-publisher-runner-quoted "${TEST_ROOT}/archive-shape-publisher-runner-quoted.yml" archive-shape
mutate archive-shape-publisher-on-a-moving-image "${TEST_ROOT}/archive-shape-publisher-on-a-moving-image.yml"
expect_fail_named archive-shape-publisher-on-a-moving-image "${TEST_ROOT}/archive-shape-publisher-on-a-moving-image.yml" \
  "job \`publish_critical_release_assets\` runs on \`ubuntu-latest\`; a publisher's read of the archives runs on an Ubuntu image GitHub hosts, under the one label the check holds (\`runs-on: ubuntu-24.04\`)" archive-shape
# The keys of a publisher's step that uses an action are the ones the check
# names. An `env` there is in the action's own process: on the checkout the
# read's script comes from, and on the upload.
ACTION_STEP_KEYS="a publisher's step that uses an action has the keys \`name\`, \`if\`, \`uses\`, \`with\`"
mutate archive-shape-upload-step-env "${TEST_ROOT}/archive-shape-upload-step-env.yml"
expect_fail_named archive-shape-upload-step-env "${TEST_ROOT}/archive-shape-upload-step-env.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` sets \`env\`; ${ACTION_STEP_KEYS}" archive-shape
mutate archive-shape-publisher-checkout-env "${TEST_ROOT}/archive-shape-publisher-checkout-env.yml"
expect_fail_named archive-shape-publisher-checkout-env "${TEST_ROOT}/archive-shape-publisher-checkout-env.yml" \
  "job \`publish_critical_release_assets\` step \`Checkout\` sets \`env\`; ${ACTION_STEP_KEYS}" archive-shape
mutate archive-shape-upload-step-key-outside-the-list "${TEST_ROOT}/archive-shape-upload-step-key-outside-the-list.yml"
expect_fail_named archive-shape-upload-step-key-outside-the-list "${TEST_ROOT}/archive-shape-upload-step-key-outside-the-list.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` sets \`timeout-minutes\`; ${ACTION_STEP_KEYS}" archive-shape
# A quoted runner label is what stands between its quotes, and only a comment
# may follow the closing quote: ` #` inside the quotes is part of the label,
# and quotes inside quotes are too.
RUNNER_READ="a publisher's read of the archives runs on an Ubuntu image GitHub hosts"
mutate archive-shape-publisher-runner-quoted-with-a-hash-inside "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-hash-inside.yml"
expect_fail_named archive-shape-publisher-runner-quoted-with-a-hash-inside "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-hash-inside.yml" \
  "job \`publish_critical_release_assets\` runs on \`ubuntu-24.04 # x\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-single-quoted-with-a-hash-inside "${TEST_ROOT}/archive-shape-publisher-runner-single-quoted-with-a-hash-inside.yml"
expect_fail_named archive-shape-publisher-runner-single-quoted-with-a-hash-inside "${TEST_ROOT}/archive-shape-publisher-runner-single-quoted-with-a-hash-inside.yml" \
  "job \`publish_critical_release_assets\` runs on \`ubuntu-24.04 #x\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-quotes-inside-quotes "${TEST_ROOT}/archive-shape-publisher-runner-quotes-inside-quotes.yml"
expect_fail_named archive-shape-publisher-runner-quotes-inside-quotes "${TEST_ROOT}/archive-shape-publisher-runner-quotes-inside-quotes.yml" \
  "job \`publish_critical_release_assets\` runs on \`\"ubuntu-24.04\"\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-unclosed-quote "${TEST_ROOT}/archive-shape-publisher-runner-unclosed-quote.yml"
expect_fail_named archive-shape-publisher-runner-unclosed-quote "${TEST_ROOT}/archive-shape-publisher-runner-unclosed-quote.yml" \
  "job \`publish_critical_release_assets\` runs on \`'ubuntu-24.04\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-quoted-with-a-space-inside "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-space-inside.yml"
expect_fail_named archive-shape-publisher-runner-quoted-with-a-space-inside "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-space-inside.yml" \
  "job \`publish_critical_release_assets\` runs on \` ubuntu-24.04\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-quoted-with-a-hash-against-the-quote "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-hash-against-the-quote.yml"
expect_fail_named archive-shape-publisher-runner-quoted-with-a-hash-against-the-quote "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-hash-against-the-quote.yml" \
  "ubuntu-24.04\"#x\`; ${RUNNER_READ}" archive-shape
mutate archive-shape-publisher-runner-quoted-with-a-comment "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-comment.yml"
expect_pass archive-shape-publisher-runner-quoted-with-a-comment "${TEST_ROOT}/archive-shape-publisher-runner-quoted-with-a-comment.yml" archive-shape
mutate archive-shape-publisher-runner-in-two-kinds-of-quotes "${TEST_ROOT}/archive-shape-publisher-runner-in-two-kinds-of-quotes.yml"
expect_fail_named archive-shape-publisher-runner-in-two-kinds-of-quotes "${TEST_ROOT}/archive-shape-publisher-runner-in-two-kinds-of-quotes.yml" \
  "job \`publish_critical_release_assets\` runs on \`'ubuntu-24.04\"\`; ${RUNNER_READ}" archive-shape
# The label is the one that is there on each publisher: another Ubuntu image
# under a label that does not move is not it.
mutate archive-shape-publisher-on-another-ubuntu-version "${TEST_ROOT}/archive-shape-publisher-on-another-ubuntu-version.yml"
expect_fail_named archive-shape-publisher-on-another-ubuntu-version "${TEST_ROOT}/archive-shape-publisher-on-another-ubuntu-version.yml" \
  "job \`publish_github_release\` runs on \`ubuntu-22.04\`; ${RUNNER_READ}, under the one label the check holds (\`runs-on: ubuntu-24.04\`)" archive-shape
# The keys of a step that uses an action are held on the downloads as on the
# checkout and the upload, and on each publisher.
mutate archive-shape-publisher-download-step-env "${TEST_ROOT}/archive-shape-publisher-download-step-env.yml"
expect_fail_named archive-shape-publisher-download-step-env "${TEST_ROOT}/archive-shape-publisher-download-step-env.yml" \
  "job \`publish_critical_release_assets\` step \`Download this run's release archives\` sets \`env\`; ${ACTION_STEP_KEYS}" archive-shape
mutate archive-shape-trailing-publisher-upload-step-env "${TEST_ROOT}/archive-shape-trailing-publisher-upload-step-env.yml"
expect_fail_named archive-shape-trailing-publisher-upload-step-env "${TEST_ROOT}/archive-shape-trailing-publisher-upload-step-env.yml" \
  "job \`publish_github_release\` step \`Publish release archives\` sets \`env\`; ${ACTION_STEP_KEYS}" archive-shape
# A comment in a step's script ends at its line's end. Bash joins nothing to a
# comment line that ends in a backslash, so the line after it is a command.
# The check joins the two and keeps the joined line as a command: of a
# publisher's read step, which is then no longer the strict mode line and the
# read, and of the rule that names `gh release upload`. Read by lines, a
# script does not say whether bash takes a line that starts with `#` for a
# comment, so such a line before the strict mode line is kept with it too,
# and the step is refused.
mutate archive-shape-publisher-read-step-command-after-a-comment "${TEST_ROOT}/archive-shape-publisher-read-step-command-after-a-comment.yml"
expect_fail_named archive-shape-publisher-read-step-command-after-a-comment "${TEST_ROOT}/archive-shape-publisher-read-step-command-after-a-comment.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives, and the step before it is not the read of them" archive-shape
mutate archive-shape-gh-upload-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-gh-upload-after-a-comment-that-ends-in-a-backslash.yml"
expect_fail_named archive-shape-gh-upload-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-gh-upload-after-a-comment-that-ends-in-a-backslash.yml" \
  "job \`publish_critical_release_assets\` step \`Describe the prebuilt commit of an earlier commit's prebuild\` uploads with \`gh release upload\`" archive-shape
mutate archive-shape-publisher-read-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-publisher-read-after-a-comment-that-ends-in-a-backslash.yml"
expect_fail_named archive-shape-publisher-read-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-publisher-read-after-a-comment-that-ends-in-a-backslash.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives, and the step before it is not the read of them" archive-shape
# A line that starts with `#` is stepped over only where a command can start:
# after a continued line it is the rest of that line, as bash takes it.
mutate archive-shape-publisher-read-with-a-comment-line-inside-it "${TEST_ROOT}/archive-shape-publisher-read-with-a-comment-line-inside-it.yml"
expect_fail_named archive-shape-publisher-read-with-a-comment-line-inside-it "${TEST_ROOT}/archive-shape-publisher-read-with-a-comment-line-inside-it.yml" \
  "job \`publish_critical_release_assets\` step \`Publish Linux and macOS arm64 release assets\` uploads release archives, and the step before it is not the read of them" archive-shape
# The same in a packing step, where the read's line is held as the bare
# command: a line that ends in a backslash right before it is joined to it, a
# line that starts with `#` too, whatever bash makes of that line. The strict
# mode line of a packing step, in a build job and in the action, is its first
# command only when no such line stands before it.
mutate archive-shape-hosted-read-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-read-after-a-comment-that-ends-in-a-backslash.yml"
expect_fail_named archive-shape-hosted-read-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-read-after-a-comment-that-ends-in-a-backslash.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`# read with the SDKs' own reader, before the stamp python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\"\`)" archive-shape
mutate archive-shape-hosted-read-after-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-hosted-read-after-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-hosted-read-after-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-hosted-read-after-a-hash-line-that-is-no-comment.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`# \"; echo python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\"\`)" archive-shape
mutate archive-shape-hosted-strict-mode-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-strict-mode-after-a-comment-that-ends-in-a-backslash.yml"
expect_fail_named archive-shape-hosted-strict-mode-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-strict-mode-after-a-comment-that-ends-in-a-backslash.yml" \
  "job \`build_binaries\` step \`Package artifacts\` does not start with \`set -euo pipefail\`: a failed read must stop the step whatever follows it" archive-shape
mutate_tree archive-shape-windows-strict-mode-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-windows-strict-mode-after-a-comment-that-ends-in-a-backslash"
expect_tree_fail_named archive-shape-windows-strict-mode-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-windows-strict-mode-after-a-comment-that-ends-in-a-backslash" \
  "\`.github/actions/build-windows-cross/action.yml\` step \`Package Windows archives\` does not start with \`set -euo pipefail\`: a failed read must stop the step whatever follows it" archive-shape
# Right after a continued line, a line that starts with `#` is the rest of
# that line, as bash takes it, and its own backslash continues it: a read
# written after it is the end of another command.
mutate archive-shape-hosted-read-after-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-read-after-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-hosted-read-after-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-read-after-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`echo \"packing \${bin}\" #as the SDKs read it python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\"\`)" archive-shape
# Such a line is no comment line for any rule that reads a packing script by
# lines: what it writes, reads or packs with is judged as on any other line.
mutate archive-shape-hosted-repack-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-repack-on-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-hosted-repack-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-repack-on-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${REWRITTEN}" archive-shape
mutate archive-shape-hosted-second-read-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-second-read-on-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-hosted-second-read-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-second-read-on-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${NOT_BARE} (\`echo \"read \${bin}\" #then; python3 .release-tooling/scripts/check-release-archive-shape \"dist/\${artifact_name}\" || true\`)" archive-shape
mutate archive-shape-hosted-own-tar-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-own-tar-on-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-hosted-own-tar-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-own-tar-on-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` step \`Package artifacts\` packs with a tar command of its own on a runner that can be macOS" archive-shape
mutate archive-shape-hosted-tag-tree-pack-script-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-tag-tree-pack-script-on-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-hosted-tag-tree-pack-script-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-hosted-tag-tree-pack-script-on-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` step \`Package artifacts\` does not run \`scripts/release-pack-archive\` from \`.release-tooling\`" archive-shape
mutate archive-shape-later-step-packs-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-later-step-packs-on-a-hash-line-of-a-continued-command.yml"
expect_fail_named archive-shape-later-step-packs-on-a-hash-line-of-a-continued-command "${TEST_ROOT}/archive-shape-later-step-packs-on-a-hash-line-of-a-continued-command.yml" \
  "job \`build_binaries\` packs release archives in 2 steps; expected exactly one" archive-shape
# The rules that read a script line by line join nothing. For them a comment
# line continues nothing: a second comment line after one that ends in a
# backslash is a comment line.
mutate archive-shape-hosted-comment-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-comment-after-a-comment-that-ends-in-a-backslash.yml"
expect_pass archive-shape-hosted-comment-after-a-comment-that-ends-in-a-backslash "${TEST_ROOT}/archive-shape-hosted-comment-after-a-comment-that-ends-in-a-backslash.yml" archive-shape
# The three rules that read a name read it on every line and step over none.
# A line that starts with `#` is not always a comment, and these rules need
# not know when. The price is that a comment which names such a variable is
# refused too.
mutate archive-shape-build-job-bash-env-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-build-job-bash-env-on-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-build-job-bash-env-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-build-job-bash-env-on-a-hash-line-that-is-no-comment.yml" \
  "job \`build_binaries\` names \`BASH_ENV\`" archive-shape
mutate archive-shape-publisher-github-path-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-publisher-github-path-on-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-publisher-github-path-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-publisher-github-path-on-a-hash-line-that-is-no-comment.yml" \
  "job \`publish_critical_release_assets\` names \`GITHUB_PATH\`" archive-shape
mutate_tree archive-shape-windows-check-reassigned-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-windows-check-reassigned-on-a-hash-line-that-is-no-comment"
expect_tree_fail_named archive-shape-windows-check-reassigned-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-windows-check-reassigned-on-a-hash-line-that-is-no-comment" \
  "\`.github/actions/build-windows-cross/action.yml\` assigns \`SHAPE_CHECK\` in a script" archive-shape
mutate archive-shape-publisher-comment-names-github-env "${TEST_ROOT}/archive-shape-publisher-comment-names-github-env.yml"
expect_fail_named archive-shape-publisher-comment-names-github-env "${TEST_ROOT}/archive-shape-publisher-comment-names-github-env.yml" \
  "job \`publish_critical_release_assets\` names \`GITHUB_ENV\`" archive-shape
# The two rules that count what writes an archive read every line too: the
# writers after a read, and a job's packing steps.
mutate archive-shape-hosted-repack-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-hosted-repack-on-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-hosted-repack-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-hosted-repack-on-a-hash-line-that-is-no-comment.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${REWRITTEN}" archive-shape
mutate archive-shape-later-step-packs-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-later-step-packs-on-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-later-step-packs-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-later-step-packs-on-a-hash-line-that-is-no-comment.yml" \
  "job \`build_binaries\` packs release archives in 2 steps; expected exactly one" archive-shape
mutate archive-shape-hosted-comment-after-the-read-names-the-pack-script "${TEST_ROOT}/archive-shape-hosted-comment-after-the-read-names-the-pack-script.yml"
expect_fail_named archive-shape-hosted-comment-after-the-read-names-the-pack-script "${TEST_ROOT}/archive-shape-hosted-comment-after-the-read-names-the-pack-script.yml" \
  "job \`build_binaries\` step \`Package artifacts\` ${REWRITTEN}" archive-shape
# A line that starts with `#` counts against a script there, and not for it:
# the packing a script must do is a packing command on a line that does not
# start with `#`, in a build job's packing step and in the action.
mutate archive-shape-hosted-pack-line-is-a-comment "${TEST_ROOT}/archive-shape-hosted-pack-line-is-a-comment.yml"
expect_fail_named archive-shape-hosted-pack-line-is-a-comment "${TEST_ROOT}/archive-shape-hosted-pack-line-is-a-comment.yml" \
  "job \`build_binaries\` step \`Package artifacts\` packs no archive" archive-shape
mutate_tree archive-shape-windows-pack-line-is-a-comment "${TEST_ROOT}/archive-shape-windows-pack-line-is-a-comment"
expect_tree_fail_named archive-shape-windows-pack-line-is-a-comment "${TEST_ROOT}/archive-shape-windows-pack-line-is-a-comment" \
  "\`.github/actions/build-windows-cross/action.yml\` packs no archive" archive-shape
# The rule that names a `gh release` subcommand reads every line of a step's
# script too, in every job: a line that starts with `#` is not always a
# comment, and a comment that names the command is refused with the rest.
mutate archive-shape-gh-upload-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-gh-upload-on-a-hash-line-that-is-no-comment.yml"
expect_fail_named archive-shape-gh-upload-on-a-hash-line-that-is-no-comment "${TEST_ROOT}/archive-shape-gh-upload-on-a-hash-line-that-is-no-comment.yml" \
  "job \`publish_critical_release_assets\` step \`Describe the prebuilt commit of an earlier commit's prebuild\` uploads with \`gh release upload\`" archive-shape
mutate archive-shape-publisher-comment-names-gh-release-upload "${TEST_ROOT}/archive-shape-publisher-comment-names-gh-release-upload.yml"
expect_fail_named archive-shape-publisher-comment-names-gh-release-upload "${TEST_ROOT}/archive-shape-publisher-comment-names-gh-release-upload.yml" \
  "job \`publish_critical_release_assets\` step \`Describe the prebuilt commit of an earlier commit's prebuild\` uploads with \`gh release upload\`" archive-shape
# The rule reads a step's commands as joined too: an upload written over two
# lines is one command, and no line of it names the subcommand alone.
mutate archive-shape-gh-upload-continued-after-gh "${TEST_ROOT}/archive-shape-gh-upload-continued-after-gh.yml"
expect_fail_named archive-shape-gh-upload-continued-after-gh "${TEST_ROOT}/archive-shape-gh-upload-continued-after-gh.yml" \
  "job \`publish_critical_release_assets\` step \`Describe the prebuilt commit of an earlier commit's prebuild\` uploads with \`gh release upload\`" archive-shape
mutate_tree archive-shape-windows-action-steps-quoted "${TEST_ROOT}/archive-shape-windows-action-steps-quoted"
expect_tree_fail_named archive-shape-windows-action-steps-quoted "${TEST_ROOT}/archive-shape-windows-action-steps-quoted" \
  "\`.github/actions/build-windows-cross/action.yml\` has no \`steps:\` list at column 2 for the contract checks to read" archive-shape

# The prebuild closure follows a module's relative imports and the files the
# npm scripts a build script runs execute with node: a product's root named
# only there is found (here two steps from the Web SDK build script).
closure_tree="${TEST_ROOT}/closure-tree"
mkdir -p "${closure_tree}/scripts" "${closure_tree}/ci" "${closure_tree}/sdks/web/scripts"
cp -R "${REPO_ROOT}/.github" "${closure_tree}/.github"
cp "${REPO_ROOT}/scripts/release-prebuild-equivalent" "${REPO_ROOT}/scripts/release-build-web-sdk-package.sh" \
  "${closure_tree}/scripts/"
cp "${REPO_ROOT}/ci/products.json" "${closure_tree}/ci/"
cp "${REPO_ROOT}/sdks/web/package.json" "${closure_tree}/sdks/web/"
printf 'import "./reads-a-product.mjs";\n' >"${closure_tree}/sdks/web/scripts/build-wasm.mjs"
printf 'export const notes = "connect/README.md";\n' >"${closure_tree}/sdks/web/scripts/reads-a-product.mjs"
expect_tree_fail_named prebuild-closure-npm-import "${closure_tree}" \
  "sdks/web/scripts/reads-a-product.mjs names connect/ (connect's root)" prebuild-non-inputs

# A release binary or the Web SDK runtime whose normal or build dependencies
# (path dependencies, transitively) reach a package under a product's root
# fails the closures check and the doctor; a dev-dependency does not count.
closures_metadata() {
  "$PYTHON" - "$1" "$2" "$REPO_ROOT" <<'PYEOF'
import json
import sys

destination, kind, root = sys.argv[1:4]


def package(name, directory, dependencies=()):
    return {"name": name, "manifest_path": f"{root}/{directory}/Cargo.toml",
            "dependencies": [{"name": dep, "kind": dep_kind, "path": f"{root}/{dep_dir}"}
                             for dep, dep_kind, dep_dir in dependencies]}


edge = ("meerkat-meta", None if kind == "normal" else kind, "meta/crates/meerkat-meta")
packages = [
    package("rkat", "crates/meerkat-cli", [("meerkat", None, "crates/meerkat")]),
    package("meerkat", "crates/meerkat", [edge]),
    package("meerkat-meta", "meta/crates/meerkat-meta"),
    *(package(name, f"crates/{name}") for name in ("meerkat-rpc", "meerkat-rest", "meerkat-mcp-server", "meerkat-web-runtime")),
]
with open(destination, "w", encoding="utf-8") as handle:
    json.dump({"packages": packages}, handle)
PYEOF
}
for kind in normal build dev; do
  closures_metadata "${TEST_ROOT}/metadata-${kind}.json" "${kind}"
  set +e
  RELEASE_CONTRACT_CARGO_METADATA="${TEST_ROOT}/metadata-${kind}.json" \
    "$PYTHON" "$CHECKER" --workflow "$WORKFLOW" release-closures >"${TEST_ROOT}/closures-${kind}.log" 2>&1
  status=$?
  set -e
  if [[ "${kind}" == dev ]]; then
    [[ "${status}" -eq 0 ]] || fail "closures-dev: a dev-dependency on a product's package was refused" \
      "$(cat "${TEST_ROOT}/closures-${kind}.log")"
    continue
  fi
  [[ "${status}" -ne 0 ]] || fail "closures-${kind}: a release binary that compiles a product's package was accepted"
  grep -Fq "rkat's normal or build dependencies reach meerkat-meta (meta/crates/meerkat-meta/, under meta's root meta/) through meerkat" \
    "${TEST_ROOT}/closures-${kind}.log" ||
    fail "closures-${kind}: failure does not name the defect" "$(cat "${TEST_ROOT}/closures-${kind}.log")"
done
RELEASE_CONTRACT_CARGO_METADATA="${TEST_ROOT}/metadata-build.json" run_doctor "$WORKFLOW" "${TEST_ROOT}/doctor-closures.log"
if ! grep -Fq "$CLOSURES_FAIL" "${TEST_ROOT}/doctor-closures.log"; then
  fail "doctor does not report \`${CLOSURES_FAIL}\` for a release binary that compiles a product's package" \
    "$(cat "${TEST_ROOT}/doctor-closures.log")"
fi

mutate semver-baseline-gates-homebrew "${TEST_ROOT}/doctor-baseline.yml"
run_doctor "${TEST_ROOT}/doctor-baseline.yml" "${TEST_ROOT}/doctor-baseline.log"
if ! grep -Fq "$BASELINE_FAIL" "${TEST_ROOT}/doctor-baseline.log"; then
  fail "doctor does not report \`${BASELINE_FAIL}\` for a workflow that waits for the baseline" \
    "$(cat "${TEST_ROOT}/doctor-baseline.log")"
fi

mutate trailing-gates-critical "${TEST_ROOT}/doctor-trailing.yml"
run_doctor "${TEST_ROOT}/doctor-trailing.yml" "${TEST_ROOT}/doctor-trailing.log"
if ! grep -Fq "$TRAILING_FAIL" "${TEST_ROOT}/doctor-trailing.log"; then
  fail "doctor does not report \`${TRAILING_FAIL}\` for a workflow whose critical assets wait for the trailing lanes" \
    "$(cat "${TEST_ROOT}/doctor-trailing.log")"
fi

mutate windows-verify-moving-image "${TEST_ROOT}/doctor-windows.yml"
run_doctor "${TEST_ROOT}/doctor-windows.yml" "${TEST_ROOT}/doctor-windows.log"
if ! grep -Fxq "$WINDOWS_FAIL" "${TEST_ROOT}/doctor-windows.log"; then
  fail "doctor does not report \`${WINDOWS_FAIL}\` for a workflow that verifies the Windows binaries on windows-latest" \
    "$(cat "${TEST_ROOT}/doctor-windows.log")"
fi

mutate cache-xwin-dispatch-save "${TEST_ROOT}/doctor-caches.yml"
run_doctor "${TEST_ROOT}/doctor-caches.yml" "${TEST_ROOT}/doctor-caches.log"
if ! grep -Fq "$CACHES_FAIL" "${TEST_ROOT}/doctor-caches.log"; then
  fail "doctor does not report \`${CACHES_FAIL}\` for a workflow whose Windows SDK cache is saved by a dispatch" \
    "$(cat "${TEST_ROOT}/doctor-caches.log")"
fi
}

level_cases() {
# 5. The crate level-plan check follows the product-aware publisher (0.9.9:
#    scripts/release-publish-rust-crates.sh walks the levels of the list
#    MEERKAT_RELEASE_CRATE_LIST names, Core's by default, Meta's in
#    meta-release.yml) and every product's list. Its pre-0.9.9 form grepped
#    for Core's list hard-coded in the publisher, so `make release-doctor` was
#    red on a healthy tree. A stub cargo answers `cargo metadata` from the two
#    real crate lists (no dependencies, so one level each): nothing compiles
#    or fetches. Stub gh and npm fail at once; their lines are not asserted.
LEVELS_PASS="PASS Rust crates publish by dependency level per product (core 1 level, meta 1 level), each level visible in the index before the next"
LEVELS_PUBLISHER_FAIL="FAIL Rust crate publishing must walk the dependency levels of the product's crate list (MEERKAT_RELEASE_CRATE_LIST, Core's scripts/release-rust-crates.sh by default) and wait for each level in the index"
LEVELS_LIST_FAIL="FAIL Every product's crate list must answer its dependency level plan: meta (scripts/release-meta-crates.sh): "
level_bin="${TEST_ROOT}/level-plan-bin"
mkdir -p "${level_bin}"
cat >"${level_bin}/cargo" <<'STUB'
#!/usr/bin/env bash
# `cargo metadata --no-deps ...`: every crate of both release lists, without
# dependencies, except those STUB_CARGO_OMIT names. Nothing else is answered.
set -euo pipefail
if [[ "${1:-}" != metadata ]]; then
  echo "stub cargo answers only metadata, got: $*" >&2
  exit 2
fi
{
  "${STUB_REPO_ROOT}/scripts/release-rust-crates.sh"
  "${STUB_REPO_ROOT}/scripts/release-meta-crates.sh"
} | "${STUB_PYTHON}" -I -c '
import json, os, sys
omit = set(os.environ.get("STUB_CARGO_OMIT", "").split())
names = [line.strip() for line in sys.stdin if line.strip() and line.strip() not in omit]
print(json.dumps({"packages": [{"name": name, "version": "0.0.0", "dependencies": []} for name in names]}))
'
STUB
chmod +x "${level_bin}/cargo"

# mutate_publisher <name> <destination>: a mutated copy of the publisher.
mutate_publisher() {
  "$PYTHON" - "${REPO_ROOT}/scripts/release-publish-rust-crates.sh" "$2" "$1" <<'PYEOF'
import pathlib
import sys

source, destination, name = sys.argv[1:4]
text = pathlib.Path(source).read_text()


def replace_once(needle: str, replacement: str) -> None:
    global text
    count = text.count(needle)
    if count != 1:
        raise SystemExit(
            f"publisher fixture `{name}` expects exactly one occurrence of {needle!r} "
            f"in the committed publisher, found {count}; update the fixture"
        )
    text = text.replace(needle, replacement)


if name == "core-list-only":
    # The pre-0.9.9 publisher: Core's levels whatever list the product names.
    replace_once('levels="$("$CRATE_LIST" --levels', 'levels="$("$ROOT/scripts/release-rust-crates.sh" --levels')
elif name == "no-index-wait":
    replace_once('  wait_for_index "$level" "${entries[@]}"\n', "")
else:
    raise SystemExit(f"unknown publisher fixture {name}")
pathlib.Path(destination).write_text(text)
PYEOF
}

# run_level_doctor <log> [VAR=value...]: the doctor on the committed workflow.
run_level_doctor() {
  local log="$1"
  shift
  set +e
  env PATH="${level_bin}:${probe_bin}:${PATH}" STUB_REPO_ROOT="${REPO_ROOT}" STUB_PYTHON="${PYTHON}" "$@" \
    RELEASE_WORKFLOW_FILE="$WORKFLOW" "$DOCTOR" >"$log" 2>&1
  set -e
}

run_level_doctor "${TEST_ROOT}/doctor-levels.log"
if ! grep -Fxq "$LEVELS_PASS" "${TEST_ROOT}/doctor-levels.log"; then
  fail "doctor does not report \`${LEVELS_PASS}\` for the committed publisher and crate lists" \
    "$(cat "${TEST_ROOT}/doctor-levels.log")"
fi
for fixture in core-list-only no-index-wait; do
  mutate_publisher "$fixture" "${TEST_ROOT}/publisher-${fixture}.sh"
  run_level_doctor "${TEST_ROOT}/doctor-levels-${fixture}.log" \
    RELEASE_CRATE_PUBLISHER_FILE="${TEST_ROOT}/publisher-${fixture}.sh"
  if ! grep -Fq "$LEVELS_PUBLISHER_FAIL" "${TEST_ROOT}/doctor-levels-${fixture}.log"; then
    fail "doctor does not report \`${LEVELS_PUBLISHER_FAIL}\` for the \`${fixture}\` publisher" \
      "$(cat "${TEST_ROOT}/doctor-levels-${fixture}.log")"
  fi
done
run_level_doctor "${TEST_ROOT}/doctor-levels-meta.log" STUB_CARGO_OMIT=meerkat-meta
if ! grep -Fq "$LEVELS_LIST_FAIL" "${TEST_ROOT}/doctor-levels-meta.log" ||
  ! grep -Fq "no workspace package for meerkat-meta" "${TEST_ROOT}/doctor-levels-meta.log"; then
  fail "doctor does not report \`${LEVELS_LIST_FAIL}\` naming the crate when Meta's list has no level plan" \
    "$(cat "${TEST_ROOT}/doctor-levels-meta.log")"
fi
}

tool_cases() {
# 6. Connect's tag gates wait, bounded, instead of refusing, so a Connect tag
#    can be pushed together with Core's and Meta's: the CI gate polls
#    exact-main CI for up to 120 minutes, and the published-floor check first
#    waits up to 120 minutes until every Core and Meta crate is on crates.io
#    at the versions Connect declares. The test runs the gate's script under
#    a fake clock, the wait with stub curl, date and sleep, the
#    declared-versions step with a stub cargo, and the job graph; no network.
if ! connect_log="$("$PYTHON" "${REPO_ROOT}/scripts/test_connect_release_workflow.py" 2>&1)"; then
  fail "connect-release.yml's tag gates do not wait as scripts/test_connect_release_workflow.py requires" \
    "${connect_log}"
fi

# 7. The check the `binary-registrations` contract above requires of every
#    release job still refuses each defect. That contract only proves the
#    workflows call scripts/check-release-binary-registrations; a check that
#    passes whatever a binary answers would satisfy it. The check's own
#    contract test (stub binaries on all four surfaces, no network, a few
#    seconds) therefore runs here, with the contract it backs, rather than as
#    a workflow step or a Makefile line of its own: this script already runs
#    on every pull request and under `make release-doctor`, and a change to
#    the check then plans no more of CI than a change to this script does.
if ! registrations_log="$("$PYTHON" "${REPO_ROOT}/scripts/test_check_release_binary_registrations.py" 2>&1)"; then
  fail "scripts/check-release-binary-registrations does not refuse each defect as scripts/test_check_release_binary_registrations.py requires" \
    "${registrations_log}"
fi

# 8. The builds that once took a hosted runner's memory, and the runner with
#    it, run through scripts/run-memory-limited: the cross-build of the
#    Windows binaries and the published-floor builds of Meta and Connect
#    (their own workflow tests pin the two floor steps). The script's
#    contract test runs here for the reason given under 7: its status is the
#    build's, it sets no limit where the swap that makes up for the limit
#    could not be made and says so in the summary, and its summary holds a
#    reading taken when the build has ended and none of an earlier call's.
#    No privilege and no network: copies of the script and of its sampler on
#    scratch files, with stand-ins for sudo, df, ps, free and pkill.
if ! memory_limited_log="$("$PYTHON" "${REPO_ROOT}/scripts/test_run_memory_limited.py" 2>&1)"; then
  fail "scripts/run-memory-limited does not keep the contract scripts/test_run_memory_limited.py requires" \
    "${memory_limited_log}"
fi

# 9. Meta's gateway build legs read the build's memory beside the build step.
#    On the macOS legs scripts/sample-build-memory has nothing to read, so
#    scripts/sample-build-memory-macos reads there (vm_stat, sysctl, ps, df).
#    Its contract test runs here for the reason given under 7: a reading
#    states what the machine says, the last reading counts swapped-out pages
#    from where the sampler began, the summary names the extremes, a machine
#    without those tools reads as zeros and fails nothing, and the sampler
#    ends at once when it is stopped. No macOS and no network: stand-ins for
#    the four tools on the PATH.
if ! macos_sampler_log="$("$PYTHON" "${REPO_ROOT}/scripts/test_sample_build_memory_macos.py" 2>&1)"; then
  fail "scripts/sample-build-memory-macos does not keep the contract scripts/test_sample_build_memory_macos.py requires" \
    "${macos_sampler_log}"
fi
}

# Four independent workers. Keep each mutation with all its readers, and
# run each group as a plain command so errexit still catches fixture drift.
run_cases() {
  # On a group signal, let the current foreground command return first.
  trap 'exit 1' HUP INT TERM
  local TEST_ROOT="${TEST_ROOT}/$1"
  local group
  mkdir "$TEST_ROOT"
  for group in "$@"; do
    "$group"
  done
}

# A signal sent just to the parent interrupts wait. Drain all workers
# before the EXIT trap removes their fixtures and PATH stubs.
trap 'trap "" HUP INT TERM; wait; exit 1' HUP INT TERM

run_cases workflow_cases level_cases &
workflow_pid=$!
run_cases doctor_cases &
doctor_pid=$!
run_cases registration_cases tool_cases &
registration_pid=$!
run_cases archive_and_closure_cases &
archive_pid=$!

# Wait for every worker before cleanup, including when an earlier one failed.
failed=0
for pid in "$workflow_pid" "$doctor_pid" "$registration_pid" "$archive_pid"; do
  wait "$pid" || failed=1
done
if ((failed)); then
  exit 1
fi
echo "release doctor workflow contract holds"
