#!/usr/bin/env bash
# Public-API break gate against the published baselines.
#
# Measures only the publishable crates whose source directory or declared
# dependency specs differ from the published baseline release tag
# (scripts/semver_changed_crates.py). cargo-semver-checks reports on a crate's
# own items, which cannot differ when nothing the crate is built from differs,
# so baseline-identical crates are recorded as reached by equivalence rather
# than rebuilt.
#
# Neither side of a measurement is built inside cargo-semver-checks:
#   - the baseline side is the rustdoc JSON the release workflow attached to
#     the baseline's GitHub release (`semver-rustdoc-<version>.tar.zst`,
#     produced by scripts/semver-rustdoc-json.sh on the same pinned rustc);
#   - the candidate side is produced by the same script on this tree, in one
#     cargo invocation for every publishable library crate.
# The tool then compares JSON to JSON (`--baseline-rustdoc`,
# `--current-rustdoc`) in seconds per crate. Only when the baseline asset is
# missing or incompatible does Core regenerate from the tag. Meta first
# tries the tagged commit's main measurement, then uses crates.io.
#
# The baseline is the newest published release, except for a post-release
# tree whose `## [Unreleased]` notes follow the stamped workspace version: those
# are measured against the workspace version's own tag (scripts/semver-baseline.sh).
#
# Environment:
#   MEERKAT_SEMVER_BASELINE_VERSION      override the baseline version (default:
#                                        the newest meerkat-core version on crates.io,
#                                        or the workspace version after its release)
#   MEERKAT_SEMVER_REQUIRE_RELEASE_TREE  "1" refuses a post-release tree (the release
#                                        workflow's own measurement sets it)
#   MEERKAT_SEMVER_BASELINE_RUSTDOC_DIR  use this directory of baseline rustdoc
#                                        JSON (manifest.json + <crate>.json)
#                                        instead of downloading the release asset
#   MEERKAT_SEMVER_REPORT_OUT            copy the tool report to this path
#   MEERKAT_SEMVER_PRODUCT               core (default) or meta: which product's
#                                        crates, CHANGELOG, tag prefix and version
#                                        line the gate measures (independent
#                                        release lines in one repository)
set -euo pipefail
# Bash >= 4.4 (see scripts/lib/require-bash.sh).
. "$(dirname "${BASH_SOURCE[0]}")/lib/require-bash.sh"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PYTHON="$("$ROOT/scripts/require-python" 3.11 "$(basename "${BASH_SOURCE[0]}")")" || exit 1

# Only the optional reader needs Actions access.
meta_baseline_token="${MEERKAT_META_BASELINE_TOKEN:-}"
unset MEERKAT_META_BASELINE_TOKEN
selftest_log="$(mktemp)"
report_file="$(mktemp)"
classification_file="$(mktemp)"
baseline_dir=""
rustdoc_download_dir=""
current_rustdoc_dir=""
cleanup() {
    rm -f "$selftest_log" "$report_file" "$classification_file"
    if [[ -n "$baseline_dir" ]]; then
        git worktree remove --force "$baseline_dir" >/dev/null 2>&1 || rm -rf "$baseline_dir"
    fi
    if [[ -n "$rustdoc_download_dir" ]]; then
        rm -rf "$rustdoc_download_dir"
    fi
    if [[ -n "$current_rustdoc_dir" ]]; then
        rm -rf "$current_rustdoc_dir"
    fi
}
trap cleanup EXIT

if ! "$PYTHON" "$ROOT/scripts/test_check_semver_breaks.py" >"$selftest_log" 2>&1 \
    || ! "$PYTHON" "$ROOT/scripts/test_semver_changed_crates.py" >>"$selftest_log" 2>&1 \
    || ! PYTHON="$PYTHON" "$ROOT/scripts/test-semver-baseline.sh" >>"$selftest_log" 2>&1; then
    cat "$selftest_log" >&2
    echo "error: the semver-breaks analyser failed its own unit tests" >&2
    exit 1
fi
echo "semver-breaks: analyser self-test passed"

if ! command -v cargo-semver-checks >/dev/null 2>&1; then
    echo "error: cargo-semver-checks is required for the semver-breaks gate" >&2
    echo "install: cargo install cargo-semver-checks --locked" >&2
    exit 1
fi

# The product's release line. Core inherits [workspace.package].version; a
# product's crates carry their own version, read from the crate that names
# the line. Each product has its own CHANGELOG, tag prefix and crate list, so
# a Meta measurement never reads Core's notes or tags, and the reverse.
semver_product="${MEERKAT_SEMVER_PRODUCT:-core}"
case "$semver_product" in
    core)
        semver_crate_list="$ROOT/scripts/release-rust-crates.sh"
        semver_changelog="$ROOT/CHANGELOG.md"
        semver_tag_prefix="v"
        semver_reference_crate="meerkat-core"
        semver_rustdoc_asset_prefix="semver-rustdoc"
        workspace_version="$(
            "$PYTHON" -c 'import pathlib,tomllib; print(tomllib.loads(pathlib.Path("Cargo.toml").read_text())["workspace"]["package"]["version"])'
        )"
        ;;
    meta)
        semver_crate_list="$ROOT/scripts/release-meta-crates.sh"
        semver_changelog="$ROOT/meta/CHANGELOG.md"
        semver_tag_prefix="meta-v"
        semver_reference_crate="meerkat-meta"
        semver_rustdoc_asset_prefix="meta-semver-rustdoc"
        workspace_version="$(
            "$PYTHON" -c 'import pathlib,tomllib; print(tomllib.loads(pathlib.Path("meta/crates/meerkat-meta/Cargo.toml").read_text())["package"]["version"])'
        )"
        ;;
    *)
        echo "error: MEERKAT_SEMVER_PRODUCT must be core or meta, got ${semver_product}" >&2
        exit 2
        ;;
esac
echo "semver-breaks: product ${semver_product}, version ${workspace_version}, notes ${semver_changelog#"$ROOT"/}"

# shellcheck source=scripts/semver-baseline.sh
source "$ROOT/scripts/semver-baseline.sh"
semver_analyser="$ROOT/scripts/check_semver_breaks.py"
baseline_version=""
post_release=false
resolve_semver_baseline || exit 1
baseline_tag="${semver_tag_prefix}${baseline_version}"
if [[ "$post_release" == true ]]; then
    echo "semver-breaks: baseline ${baseline_tag}, candidate the \`## [Unreleased]\` notes after ${workspace_version}"
else
    echo "semver-breaks: baseline ${baseline_tag}, candidate ${workspace_version}"
fi

baseline_tag_absent=false
if [[ "$semver_product" != core ]]; then
    # A product release cut before its tags lived here has no tag on
    # origin; resolve_product_baseline_tag reports that instead of failing.
    resolve_product_baseline_tag "$baseline_tag" || exit 1
    if [[ "$baseline_tag_absent" == true ]]; then
        echo "semver-breaks: origin has no ${baseline_tag}; measuring every ${semver_product} release crate against crates.io ${baseline_version}"
    fi
elif ! git rev-parse -q --verify "refs/tags/${baseline_tag}^{commit}" >/dev/null 2>&1; then
    echo "semver-breaks: fetching ${baseline_tag}"
    git fetch --no-tags --depth=1 origin "+refs/tags/${baseline_tag}:refs/tags/${baseline_tag}"
fi

release_crates=()

while IFS= read -r line; do release_crates+=("$line"); done < <("$semver_crate_list")
classify_args=()
for crate in "${release_crates[@]}"; do
    [[ -n "$crate" ]] || continue
    classify_args+=(--release-crate "$crate")
done
if [[ "$baseline_tag_absent" == true ]]; then
    # No tree to compare with: every release crate is measured (fail
    # closed; a crate crates.io never published at the baseline version
    # then fails the measurement instead of passing unmeasured).
    "$PYTHON" -c '
import json, sys
tag, crates = sys.argv[1], [crate for crate in sys.argv[2:] if crate]
reason = f"origin has no {tag}; measured against the registry release"
print(json.dumps({"baseline_tag": tag, "changed": crates, "unchanged": [], "first_publish": [],
                  "reasons": {crate: reason for crate in crates}}, indent=2, sort_keys=True))
' "$baseline_tag" "${release_crates[@]}" >"$classification_file"
else
    "$PYTHON" "$ROOT/scripts/semver_changed_crates.py" \
        --repo-root "$ROOT" --baseline-tag "$baseline_tag" --head HEAD \
        "${classify_args[@]}" >"$classification_file"
fi

classified() {
    "$PYTHON" -c 'import json,sys; [print(c) for c in json.load(open(sys.argv[1]))[sys.argv[2]]]' "$classification_file" "$1"
}
changed_crates=()
while IFS= read -r line; do changed_crates+=("$line"); done < <(classified changed)
unchanged_crates=()
while IFS= read -r line; do unchanged_crates+=("$line"); done < <(classified unchanged)
first_publish_crates=()
while IFS= read -r line; do first_publish_crates+=("$line"); done < <(classified first_publish)
echo "semver-breaks: ${#changed_crates[@]} crate(s) differ from ${baseline_tag}, ${#unchanged_crates[@]} identical, ${#first_publish_crates[@]} first publication"
{
    echo "# semver-breaks classification against ${baseline_tag}"
    cat "$classification_file"
    echo
} >"$report_file"

# Published baseline rustdoc JSON. Left empty when unusable; the gate then
# generates the baseline itself from a checkout of the tag.
baseline_rustdoc_dir="${MEERKAT_SEMVER_BASELINE_RUSTDOC_DIR:-}"
baseline_rustdoc_note=""
local_rustc="$(rustc -Vv | awk '/^commit-hash:/ {print $2}')"
manifest_field() {
    "$PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$1" "$2"
}
manifest_has_crate() {
    "$PYTHON" -c 'import json,sys; sys.exit(0 if sys.argv[2] in json.load(open(sys.argv[1]))["crates"] else 1)' "$1" "$2"
}
if [[ -z "$baseline_rustdoc_dir" && "$baseline_tag_absent" == true ]]; then
    baseline_rustdoc_note="origin has no ${baseline_tag}, so no release carries its baseline rustdoc"
elif [[ -z "$baseline_rustdoc_dir" && ${#changed_crates[@]} -gt 0 ]]; then
    asset="${semver_rustdoc_asset_prefix}-${baseline_version}.tar.zst"
    asset_url="https://github.com/lukacf/meerkat/releases/download/${baseline_tag}/${asset}"
    rustdoc_download_dir="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-semver-rustdoc.XXXXXX")"
    if curl -fsSL --retry 3 -o "$rustdoc_download_dir/$asset" "$asset_url" \
        && tar --zstd -xf "$rustdoc_download_dir/$asset" -C "$rustdoc_download_dir"; then
        baseline_rustdoc_dir="$rustdoc_download_dir"
        echo "semver-breaks: baseline rustdoc asset ${asset} downloaded"
    else
        baseline_rustdoc_note="no baseline rustdoc asset at ${asset_url}"
        # Meta releases have a closed asset inventory. Reuse the exact
        # main measurement when retained, otherwise keep the registry path.
        if [[ "$semver_product" == meta && -n "$meta_baseline_token" ]] &&
            GH_TOKEN="$meta_baseline_token" timeout 90s "$PYTHON" "$ROOT/scripts/meta_semver_baseline.py" \
                "$baseline_version" "$local_rustc" "$rustdoc_download_dir/main" "${release_crates[@]}"; then
            baseline_rustdoc_dir="$rustdoc_download_dir/main"
            baseline_rustdoc_note="Meta main measurement of ${baseline_tag}"
        fi
    fi
fi
if [[ -n "$baseline_rustdoc_dir" ]]; then
    if [[ ! -f "$baseline_rustdoc_dir/manifest.json" ]]; then
        baseline_rustdoc_note="baseline rustdoc directory ${baseline_rustdoc_dir} has no manifest.json"
        baseline_rustdoc_dir=""
    else
        manifest_version="$(manifest_field "$baseline_rustdoc_dir/manifest.json" version)"
        manifest_rustc="$(manifest_field "$baseline_rustdoc_dir/manifest.json" rustc_commit_hash)"
        if [[ "$manifest_version" != "$baseline_version" ]]; then
            echo "error: baseline rustdoc manifest is for ${manifest_version}, expected ${baseline_version}" >&2
            exit 1
        fi
        if [[ "$manifest_rustc" != "$local_rustc" ]]; then
            baseline_rustdoc_note="baseline rustdoc was built by rustc ${manifest_rustc}, this run uses ${local_rustc}"
            baseline_rustdoc_dir=""
        fi
    fi
fi

tool_exit=0
tool_skipped=false
run_tool() {
    local status=0
    "$ROOT/scripts/repo-cargo" semver-checks check-release --release-type patch "$@" \
        >>"$report_file" 2>&1 || status=$?
    if [[ "$status" -ne 0 ]]; then
        tool_exit="$status"
    fi
}
if [[ ${#changed_crates[@]} -eq 0 ]]; then
    tool_skipped=true
    echo "semver-breaks: every publishable crate is identical to ${baseline_tag}; nothing to measure"
else
    # Candidate side: one build for every publishable library crate, so the
    # feature unification matches the published baseline's.
    current_rustdoc_dir="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-semver-current.XXXXXX")"
    echo "semver-breaks: generating candidate rustdoc JSON"
    rustdoc_crate_args=(--version-crate "$semver_reference_crate")
    for crate in "${release_crates[@]}"; do
        [[ -n "$crate" ]] || continue
        rustdoc_crate_args+=(--crate "$crate")
    done
    "$ROOT/scripts/semver-rustdoc-json.sh" --source-root "$ROOT" --out "$current_rustdoc_dir" \
        "${rustdoc_crate_args[@]}" >/dev/null

    # Only library crates are measurable; the analyser already knows that
    # proc-macro and binary-only crates never appear in a report.
    measured_crates=()
    for crate in "${changed_crates[@]}"; do
        [[ -n "$crate" ]] || continue
        if manifest_has_crate "$current_rustdoc_dir/manifest.json" "$crate"; then
            measured_crates+=("$crate")
        else
            echo "# ${crate}: not a library crate, nothing for cargo-semver-checks to measure" >>"$report_file"
        fi
    done

    if [[ -n "$baseline_rustdoc_dir" ]]; then
        for crate in "${measured_crates[@]}"; do
            if [[ ! -f "$baseline_rustdoc_dir/${crate}.json" ]]; then
                baseline_rustdoc_note="published baseline rustdoc has no ${crate}.json"
                baseline_rustdoc_dir=""
                break
            fi
        done
    fi
    registry_baseline=false
    if [[ -z "$baseline_rustdoc_dir" && "$semver_product" != core ]]; then
        # A product's tags before its first monorepo release name commits of
        # the product's own repository, whose layout this tree's generator
        # cannot document. crates.io holds exactly what was published, so
        # cargo-semver-checks builds that baseline from the registry.
        registry_baseline=true
        echo "semver-breaks: ${baseline_rustdoc_note}; measuring against the published ${baseline_version} crates on crates.io" >&2
        echo "# ${baseline_rustdoc_note}; baseline: crates.io ${baseline_version}" >>"$report_file"
    elif [[ -z "$baseline_rustdoc_dir" ]]; then
        echo "semver-breaks: warning: ${baseline_rustdoc_note}; generating the baseline from a ${baseline_tag} checkout" >&2
        echo "# ${baseline_rustdoc_note}; baseline generated from a ${baseline_tag} checkout" >>"$report_file"
        baseline_dir="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-semver-baseline.XXXXXX")"
        git worktree add --detach --force "$baseline_dir" "${baseline_tag}" >/dev/null
        baseline_rustdoc_dir="$baseline_dir/.semver-rustdoc"
        "$ROOT/scripts/semver-rustdoc-json.sh" --source-root "$baseline_dir" --out "$baseline_rustdoc_dir" >/dev/null
    else
        echo "# baseline: ${baseline_rustdoc_note:-published rustdoc JSON of ${baseline_tag}}" >>"$report_file"
    fi

    for crate in "${measured_crates[@]}"; do
        echo "semver-breaks: measuring ${crate}"
        if [[ "$registry_baseline" == true ]]; then
            run_tool --package "$crate" --baseline-version "$baseline_version"
        else
            run_tool --package "$crate" \
                --baseline-rustdoc "$baseline_rustdoc_dir/${crate}.json" \
                --current-rustdoc "$current_rustdoc_dir/${crate}.json"
        fi
    done
fi

release_args=()
for crate in "${release_crates[@]}"; do
    [[ -n "$crate" ]] || continue
    release_args+=(--release-crate "$crate")
done
for crate in "${unchanged_crates[@]}"; do
    [[ -n "$crate" ]] || continue
    release_args+=(--unchanged-crate "$crate")
done
for crate in "${first_publish_crates[@]}"; do
    [[ -n "$crate" ]] || continue
    release_args+=(--first-publish-crate "$crate")
done
if [[ "$tool_skipped" == true ]]; then
    release_args+=(--tool-skipped)
fi

analyser_exit=0
"$PYTHON" "$ROOT/scripts/check_semver_breaks.py" \
    --report "$report_file" \
    --changelog "$semver_changelog" \
    --repo-root "$ROOT" \
    --version "$workspace_version" \
    --baseline-tag "$baseline_tag" \
    --tool-exit-code "$tool_exit" \
    "${release_args[@]}" || analyser_exit=$?

if [[ -n "${MEERKAT_SEMVER_REPORT_OUT:-}" ]]; then
    mkdir -p "$(dirname "$MEERKAT_SEMVER_REPORT_OUT")"
    cp "$report_file" "$MEERKAT_SEMVER_REPORT_OUT"
fi

if [[ "$analyser_exit" -ne 0 ]]; then
    echo >&2
    echo "cargo-semver-checks exited ${tool_exit}; last 40 report lines:" >&2
    tail -40 "$report_file" >&2
fi
# Transfer cleanup to the ephemeral main runner only on successful measurement.
if [[ "$semver_product" == meta && "$analyser_exit" == 0 && -n "$current_rustdoc_dir" &&
      "${MEERKAT_KEEP_META_RUSTDOC:-}" == true && -n "${GITHUB_OUTPUT:-}" ]]; then
    if echo "rustdoc_dir=$current_rustdoc_dir" >>"$GITHUB_OUTPUT"; then
        current_rustdoc_dir=""
    fi
fi
# Core also needs the exact producer inputs for the tag's optional fast path.
if [[ "$semver_product" == core && "$analyser_exit" == 0 && -n "$current_rustdoc_dir" &&
      "${MEERKAT_KEEP_CORE_RUSTDOC:-}" == true && -n "${GITHUB_OUTPUT:-}" ]]; then
    if "$PYTHON" "$ROOT/scripts/core_semver_baseline.py" record "$current_rustdoc_dir" &&
        echo "rustdoc_dir=$current_rustdoc_dir" >>"$GITHUB_OUTPUT"; then
        current_rustdoc_dir=""
    fi
fi
exit "$analyser_exit"
