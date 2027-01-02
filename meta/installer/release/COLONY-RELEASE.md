# Release the Connect and Forge companion

From 0.9.44 onward, ship Connect and Forge with every Core and Meta
release. Use one version and one source commit across all four products.
Publish the companion assets on the matching non-latest GitHub release
under `colony-vVERSION`. Keep the existing Core and Meta asset inventories
and the prior releases intact.

[Build and sign](../../../.github/workflows/connect-forge-downloads.yml)
produces candidates. A green PR, an Actions artifact and a published
download are three different things. The
[verifier](../../scripts/verify-colony-release.py) makes no changes to GitHub
or the checkout. Its JSON records which check passed. The release owner verifies the complete set
of downloads and install links before announcing availability.

## Find the candidate

The normal Meerkat prebuild (`make release-prebuild VERSION=vX.Y.Z`)
starts Connect and Forge alongside Core and both Meta tiers. It requests
four independent runs of `connect-forge-downloads.yml` at the same commit.
A prebuild never publishes downloads.

| Selection (`native_set`) | Native builds |
| --- | --- |
| `standard` | Linux x86_64 and Apple silicon |
| `linux-arm64` | Linux ARM64 |
| `macos-x86_64` | Intel Mac |
| `windows-x86_64` | Windows x64 |

PRs rehearse only the standard pair. Each additional target builds and
attests independently of the other runs. Keep each selection's run ID,
attempt, ref, files and receipt together under the same private workspace.
Verify native installation and the target's reviewed scan pins before
publishing. An ad hoc Mac signature does not establish Developer ID
signing or notarization.

For Windows x64 the download workflow calls
`meta/scripts/forge-windows-native.py package`. This builds the three
MSVC tools from the selected commit, packages Forge and its Python
dependencies and runs the included unpacker. It checks the extracted
launcher version, worker imports and preparation in a disposable home.
These checks leave Start menu installation, browser reopening, live
deployment, recovery and upgrade to the desktop journey. The separate
Windows import job produces no package. GitHub artifact provenance and
Windows publisher signatures are separate checks.

For 0.9.44 collect all five targets from four selections at the same
commit. Exercise the full journeys on one Linux host, Apple silicon and
Windows x64. Retain separate results for each platform.

Use Bash, Python 3.12, Git and a GitHub CLI with attestation support in a
clean, trusted checkout of the chosen commit at the repository root. Use
a private working directory outside the repository. Set `VERSION` to the
Core version without the leading v. Select the official release commit
with the cut owner. Use the ref on which the candidate was built, even
if main has since advanced.

```bash
set -euo pipefail
umask 077
repo=lukacf/meerkat
sha=$(git rev-parse HEAD)
tag="colony-v${VERSION:?}"
REF=refs/heads/main
work=$(mktemp -d)
targets=()
tool=meta/scripts/verify-colony-release.py
gh run list --repo "$repo" --workflow connect-forge-downloads.yml \
  --event workflow_dispatch --commit "$sha" --json databaseId,attempt,headBranch,status,conclusion,url
```

Keep the same shell and workspace for the whole release. If all four runs
are present, skip recovery and verify each run below.

**Recovery only.** An `unconfirmed` request may have reached GitHub even
if the CLI lost the response. The dispatcher continues with the other sets
and reports the first error. Never repeat the whole prebuild.

1. Match the commit and ref to the runs above. Inspect the build job names
   with `gh run view "$RUN" --repo "$repo" --json jobs --jq '.jobs[].name'`
   to identify each set. Retain accepted requests and existing runs.
2. If a request is still uncertain, wait for the run records and reconcile
   with the release owner. A queued run without job names or a single empty
   listing does not establish absence. A failed build already has a run.
3. Only after confirming a set is missing, set `NATIVE_SET` to that selection
   and run the following command once. If main has advanced, use an
   existing paired tag on the selected commit and set `REF` to its full
   ref, for example `refs/tags/v$VERSION`.

```bash
gh workflow run connect-forge-downloads.yml --repo "$repo" \
  --ref "${REF#refs/*/}" -f source_sha="$sha" -f native_set="${NATIVE_SET:?}"
```

Repeat the following block once for each selected run. Set `RUN`,
`ATTEMPT`, `NATIVE_SET` and `REF` for that run. Use `refs/heads/main` for
main or `refs/tags/<headBranch>` for an existing tag dispatch.
A pull request build cannot sign the files. For a new attempt rerun all
jobs, including the builds. The workflow's attestation proves where the
candidate came from. Release requires the private owner checks below.

```bash
gh run view "${RUN:?}" --attempt "${ATTEMPT:?}" --repo "$repo"
case "${NATIVE_SET:?}" in
  standard) batch=(linux-x86_64 macos-arm64) ;; # Keep only owner-selected targets.
  linux-arm64|macos-x86_64|windows-x86_64) batch=("$NATIVE_SET") ;;
  *) exit 1 ;;
esac
common=(--sha "$sha" --ref "$REF" --run-id "$RUN" --attempt "$ATTEMPT")
for target in "${batch[@]}"; do
  dir="$work/$target"
  mkdir -m 700 "$dir"
  gh run download "$RUN" --repo "$repo" --dir "$dir" \
    --name "connect-forge-$target-$sha-$RUN-$ATTEMPT"
  python3 -IB "$tool" inspect "$dir" --target "$target" --sha "$sha"
  python3 -IB "$tool" candidate "$dir" --target "$target" "${common[@]}"
  printf '%s %s %s\n' "$REF" "$RUN" "$ATTEMPT" > "$work/$target.source"
  targets+=("$target")
done
```

`inspect` works offline. It checks the exact four-file artifact, the
archive size and digest against its index, and the exact archive and
index checksum lines. It does not authenticate the bytes. `candidate` also
uses `gh attestation verify` with the original bundle on each of the three
public files. Meta's verifier checks the signer workflow and commit, hosted
runner, source ref, invocation including the attempt and file digest. Keep
`provenance.jsonl` with the acceptance evidence. Never run an unverified
candidate.

## Scan the exact public files

Run the following in the private release environment. The required inputs
are the owner's blocking rules, empty exemptions, withheld member list,
and both pinned detector builds with their default rules. Set the uppercase
variables to the private absolute paths for this target. If they differ by
platform, run the body separately for each. Use the existing
[scan procedure](../../../connect/release/CONNECT-CANDIDATE.md#scan-the-release-payload-for-private-text)
to resolve findings. Keep all inputs, reports, receipts and logs private.

The [companion pins](../../../connect/release/colony/upload-receipt-pins.json)
govern each target. The writer and checker both require `--companion` for
this release. The receipt identifies the platform as `colony-` followed by
the exact target name. A standalone Connect receipt cannot authorize this
download, even if the same operator scanned both products.

Derive the withheld member list from the companion's actual inputs for each
platform. The packager's committed empty list applies only after verifying
that the selected inputs omit no private members. Record the reviewed
digests of the name list, its generated rules, the withheld list, both
detector builds and their corresponding default rules. Keep the underlying
inputs private. A missing pin blocks that target. Have the owner land
the correct reviewed pins before selecting the release commit. Never borrow
another target's pins. Scan the exact three files listed below for each
target. Each target gets one compact receipt. Receipts expire within 24
hours. Repeat both scans in new private directories if the receipt expires.

```bash
select_files() {
  dir="$work/$1"
  base="$dir/meerkat-connect-forge-$VERSION-$1"
  files=("$base.tar.gz" "$base-index.json" "$base.tar.gz.sha256")
}
for target in "${targets[@]}"; do
  select_files "$target"
  private="$work/owner-$target"
  mkdir -m 700 "$private"
  python3 -IB connect/scripts/connect-candidate.py privacy-scan \
    --rules "${RULES:?}" --exemptions "${EXEMPTIONS:?}" \
    --non-published-list "${WITHHELD:?}" --output "$private/privacy" "${files[@]}"
  python3 -IB connect/scripts/connect-candidate.py credential-scan \
    --gitleaks-pinned "${PINNED:?}" --gitleaks-current "${CURRENT:?}" \
    --output "$private/credential" "${files[@]}"
  python3 -IB connect/scripts/release-upload-receipt-write.py --companion \
    --privacy-report "$private/privacy/report.json" \
    --credential-report "$private/credential/report.json" \
    --version "$VERSION" --target "$target" --receipt "$private/receipt.json"
  python3 -IB connect/scripts/release-upload-receipt-check.py --companion \
    --target "$target" --receipt "$private/receipt.json" \
    --release-commit "$sha" --version "$VERSION" "${files[@]}"
done
```

## Tag and publish as release owner

Wait for the exact commit's successful main push to `ci.yml`. Record its
`CI_RUN` and `CI_ATTEMPT`. Confirm both official remote tags peel to the
selected commit with the cut owner before pushing the companion tag.
The preflight will check those tags again. Never move an existing tag.
If the companion tag already exists on that commit, skip creation.

```bash
git tag -a "$tag" "$sha" -m "Connect and Forge companion for $VERSION"
git push origin "refs/tags/$tag:refs/tags/$tag"
```

Prepare a reviewed, public Markdown file at `$NOTES`. Include the full source
commit, paired release tags, supported targets, CPython 3.12 prerequisite,
candidate run and attempt for each target, and a link to the
[verification and startup instructions](colony/README.md) at that commit.
Describe platform limitations including signing or notarization status.
Do not promise a platform until its own checks have passed.

The owner runs this preflight immediately before uploading. It checks the
same bytes and original attestations again, verifies the private receipt,
requires green CI and candidate attempts, and checks all three remote tags.
Use the same private directory throughout. If any file changes, stop.
Keep the public inventory limited to the selected archive, index and
checksum per target.

```bash
[[ ${#targets[@]} -gt 0 ]]
assets=()
for target in "${targets[@]}"; do
  select_files "$target"
  read -r ref run attempt < "$work/$target.source"
  python3 -IB "$tool" release "$dir" --target "$target" --sha "$sha" \
    --ref "$ref" --run-id "$run" --attempt "$attempt" \
    --receipt "$work/owner-$target/receipt.json" \
    --ci-run-id "${CI_RUN:?}" --ci-attempt "${CI_ATTEMPT:?}" \
    > "$work/owner-$target/verified.json"
  assets+=("${files[@]}")
done
gh release create "$tag" --repo "$repo" --verify-tag --draft --latest=false \
  --title "Connect and Forge companion for $VERSION" \
  --notes-file "${NOTES:?}" "${assets[@]}"
```

Only the release owner publishes. Read the draft back with authenticated
access and compare it with the accepted bytes first. Resolve a partial
upload or existing release with the owner. Never replace an asset.

```bash
check_downloads() {
  local dest=$1 file
  mkdir -m 700 "$dest"
  gh release download "$tag" --repo "$repo" --dir "$dest"
  local fetched=("$dest"/*)
  [[ ${#fetched[@]} == ${#assets[@]} ]]
  for file in "${assets[@]}"; do
    cmp "$file" "$dest/${file##*/}"
  done
}
check_downloads "$work/readback"
```

### Check first launch from the draft

For each advertised desktop, record the OS, CPU, CPython version and
archive digest. Start with a clean user profile. Download the three draft files
from the authenticated release page in a browser. Match their digests to
the accepted files. Follow [the download guide](colony/README.md) through
verification and shortcut installation. Open **Meerkat Forge** from the
applications menu. Check that the
browser shows the first setup screen without sending a prompt. Close the
tab and open the shortcut again. Record the result and any system prompt.
Check the packaged `bin/meerkat-connect agent --help` separately.
Compare the installed Connect CLI and Forge launcher `--version` output
with the selected release, including the Windows executables and launch
command in the download guide. Stop on any mismatch.

On Mac, keep the browser's download protections in place. If the system
refuses to open a program, record which step failed and stop. The package
job checks native signatures and installs the shortcut in a temporary
home. Neither that job nor a GitHub attestation establishes that a desktop
user can open the browser download.

### Publish and check the public files

After the owner confirms the draft checks, continue in the same shell.

```bash
gh release edit "$tag" --repo "$repo" --draft=false --latest=false
check_downloads "$work/published"
gh release view "$tag" --repo "$repo" --json url,isDraft,tagName,assets
```

Verify the public link and smoke-test each advertised download as a user
with [the download guide](colony/README.md). Only then send the verified
URL to the owner of the paired release notes. Check the rendered
installation pages and mirrors against those public URLs, the release
version and the corresponding verification instructions. Retain the accepted digests,
source, run and attempt IDs and readback results with the release evidence.
