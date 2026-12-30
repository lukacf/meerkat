#!/usr/bin/env bash
# Pre-release hook for cargo-release.
# Called with the new version as the first argument.
# Bumps SDK versions and stages the changes for the release commit.

set -euo pipefail

VERSION="${1:?usage: release-hook.sh <version>}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# cargo-release runs this hook in its dry run too, with DRY_RUN=true (and
# DRY_RUN=false on --execute). A dry run must leave the worktree as it found
# it, so the hook only reports what an execute would do. Any other value, or
# none, is refused before anything is written: the hook runs under
# cargo-release, which always says which.
case "${DRY_RUN:-}" in
  true)
    echo "release-hook: dry run: would bump the SDK, Bazel and install-doc versions to $VERSION and stage them"
    exit 0
    ;;
  false) ;;
  *)
    echo "release-hook: DRY_RUN must be true or false (got '${DRY_RUN:-unset}')" >&2
    exit 2
    ;;
esac

# Prevent duplicate execution within the same release
SENTINEL="$ROOT/.release-hook-done"
if [ -f "$SENTINEL" ] && [ "$(cat "$SENTINEL")" = "$VERSION" ]; then
  echo "release-hook: already ran for $VERSION, skipping"
  exit 0
fi

# Standalone Meta versions its own module. In the monorepo the module is
# the workspace's, and this hook must neither bump nor stage it.
module_files=("$ROOT/MODULE.bazel")
if [[ ! -f "$ROOT/MODULE.bazel" ]]; then
    top="$(git -C "$ROOT" rev-parse --show-toplevel)"
    tracked="$(git -C "$ROOT" ls-files -- MODULE.bazel)"
    if [[ "$ROOT" != "$top/meta" || ! -f "$top/MODULE.bazel" || -n "$tracked" ]]; then
        echo "release-hook: expected Meta's MODULE.bazel; refusing to stage the release" >&2
        exit 1
    fi
    module_files=()
fi

TOPLEVEL="$(git -C "$ROOT" rev-parse --show-toplevel)"

# The other products' manifests whose pins on Meta's packages the bump moved:
# the pin check's --write names each one as it writes it, relative to the
# repository's top level. A run that ends below the bump leaves them moved, and
# the bump of the next run then names none of them. Their names are therefore
# kept beside the sentinel, each with the version, until a run completes and
# stages them.
MOVED_PINS="$ROOT/.release-hook-moved-pins"

# What the closing line of a run that ends early says about the kept list:
# nothing where the run kept none.
kept_note() {
  if [ -f "$MOVED_PINS" ]; then
    printf '%s' " The other products' manifests it moved are named in ${MOVED_PINS#"$TOPLEVEL/"}, which that run removes."
  fi
}

echo "release-hook: bumping SDK versions to $VERSION"
# A bump that fails has a report too: it names the manifests the bump had
# moved by then. The report is printed and its names are kept before the hook
# ends with the bump's status.
BUMP_STATUS=0
BUMP_REPORT="$("$ROOT/scripts/bump-sdk-versions.sh" "$VERSION")" || BUMP_STATUS=$?
printf '%s\n' "$BUMP_REPORT"
while IFS= read -r moved; do
  printf '%s\t%s\n' "$VERSION" "$moved" >> "$MOVED_PINS"
done < <(printf '%s\n' "$BUMP_REPORT" | sed -n 's/^moved in-repo pins in //p')
if [ "$BUMP_STATUS" -ne 0 ]; then
  echo "release-hook: the version bump ended with status $BUMP_STATUS; nothing is staged. Put right what it reports and run the hook again: the files it wrote are left modified, and the run that completes stages them.$(kept_note)" >&2
  exit "$BUMP_STATUS"
fi

# In the repository that holds Meta beside the other products, the bump ran the
# top level's in-repo pin check with --write and went on past a pin it could
# not move, as a bump made by hand must. A release does not go on: the check
# runs again here, on the tree as bumped and without --write, and a finding
# ends the hook before anything is staged. Published release inputs that are a
# second release behind are such a finding; they move only by a refresh from a
# published release. The bump has already printed what the check says, so a
# passing run prints nothing more; a failing run prints the check's lines
# again, so that the failure stands whole where the hook ends.
if [ -f "$TOPLEVEL/scripts/check_inrepo_version_pins.py" ]; then
  echo "release-hook: checking the in-repo version pins"
  PIN_STATUS=0
  PIN_CHECK="$(python3 "$TOPLEVEL/scripts/check_inrepo_version_pins.py" --root "$TOPLEVEL" 2>&1)" || PIN_STATUS=$?
  if [ "$PIN_STATUS" -ne 0 ]; then
    printf '%s\n' "$PIN_CHECK" >&2
    echo "release-hook: the in-repo pin check fails on the bumped tree; nothing is staged. Put right what it lists and run the hook again: the files the bump wrote are left modified, and the run that completes stages them.$(kept_note)" >&2
    exit "$PIN_STATUS"
  fi
fi

echo "release-hook: verifying version parity"
"$ROOT/scripts/verify-version-parity.sh"

echo "release-hook: staging SDK version files"
# The SDK manifests are a fixed set, matching what bump-sdk-versions.sh seds by
# name. The BUILD.bazel files are NOT: they are generated per workspace crate,
# so they are staged by PATHSPEC. Naming one of them here is what let
# crates/meta-store-conformance/BUILD.bazel drift a release behind even after the
# generator repaired it in the worktree, because the release commit simply did
# not include the file.
git add \
  "$ROOT/sdk/python/pyproject.toml" \
  "$ROOT/sdk/typescript/package.json" \
  "$ROOT/sdk/typescript/package-lock.json" \
  "${module_files[@]}" \
  "$ROOT/docs/quickstart.mdx" \
  "$ROOT/docs/sdks/rust.mdx"
# Meta Forge's Guide version and development Meta SDK pin, which
# bump-sdk-versions.sh moves with Meta's version.
for forge_file in "$ROOT/installer/launchkit/guide_sdk.py" "$ROOT/installer/pyproject.toml"; do
  if [ -f "$forge_file" ]; then
    git add "$forge_file"
  fi
done
# The other products' manifests whose pins on Meta's packages the bump moved,
# in this run or in an earlier run for this version that did not complete (the
# list kept above). Each is named relative to the repository's top level, so
# the hook stages exactly the files the bump changed.
moved_pin_files=()
if [ -f "$MOVED_PINS" ]; then
    while IFS=$'\t' read -r moved_version moved; do
        if [ "$moved_version" = "$VERSION" ] && [ -e "$TOPLEVEL/$moved" ]; then
            moved_pin_files+=("$moved")
        fi
    done < <(sort -u "$MOVED_PINS")
fi
if [ ${#moved_pin_files[@]} -gt 0 ]; then
    git -C "$TOPLEVEL" add -- "${moved_pin_files[@]}"
fi
# Collect the tracked BUILD.bazel paths first. A literal or glob pathspec that
# matches nothing is FATAL to `git add`, and the release-script test fixture is
# a synthetic repo that may carry none, so passing the pattern straight to git
# would fail the hook on an empty match rather than on a real problem.
bazel_build_files=()
while IFS= read -r tracked; do
    bazel_build_files+=("$tracked")
done < <(git -C "$ROOT" ls-files -- '*BUILD.bazel')

if [ ${#bazel_build_files[@]} -gt 0 ]; then
    git -C "$ROOT" add -- "${bazel_build_files[@]}"

    # A release must not leave a regenerated artifact behind unstaged. If
    # anything the generator touched is still dirty, the commit would ship a
    # version whose generated files disagree with it, which is the failure this
    # hook exists to prevent rather than cause.
    if ! git -C "$ROOT" diff --quiet -- "${bazel_build_files[@]}"; then
        echo "release-hook: generated Bazel files remain unstaged after staging:" >&2
        git -C "$ROOT" diff --name-only -- "${bazel_build_files[@]}" >&2
        exit 1
    fi
fi

rm -f "$MOVED_PINS"
echo "$VERSION" > "$SENTINEL"
echo "release-hook: done ($VERSION)"
