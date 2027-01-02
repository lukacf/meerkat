---
title: "CD and distribution"
description: "How Meerkat release artifacts are validated, built, and published across Rust, binaries, Python, and TypeScript."
icon: "truck-fast"
---

Meerkat publishes one source project across several consumer surfaces:

| Artifact | Audience | Published as |
|----------|----------|--------------|
| Rust crates | Rust library users and surface binaries | crates.io |
| `rkat` | CLI users | Homebrew tap for macOS/Linux, GitHub Release binary, Rust crate binary |
| `rkat-rpc` | SDK backends and JSON-RPC hosts | GitHub Release binary, Homebrew tap |
| `rkat-rest` | HTTP/SSE service hosts | GitHub Release binary, Homebrew tap |
| `rkat-mcp` | MCP host integrations | GitHub Release binary, Homebrew tap |
| Python SDK | Python applications | `meerkat-sdk` on PyPI |
| TypeScript SDK | Node applications | `@rkat/sdk` on npm |
| Web SDK | Browser applications | `@rkat/web` on npm |

The public release path is GitHub Actions. Tag-triggered packaging of the
critical platforms (Linux x86_64 and aarch64, macOS arm64) selects BuildBuddy only for the literal actor `lukacf` when
`MEERKAT_RELEASE_BUILDBUDDY` is `true` or `1`; other actors use the hosted
fallback. Eligible manual dispatches select release validation and packaging
under the [BuildBuddy rules below](#buildbuddy). Both release backends still
require exact-main GitHub Actions CI (the Cargo-only pull-request lanes; for
a [maintenance release](#maintenance-releases), the same push CI on its
release branch),
and the tag path additionally runs the full BuildBuddy graph as its
validation gate while the self-hosted graph is enabled
(`MEERKAT_GCP_BUILDBUDDY_ENABLED` is `true`); otherwise the tag skips the
Cargo validation job only when its verified exact-tree CI attestation proves
that exact-main run ran every lane the job repeats (the generated-contract
ratchets, which main CI runs only when its plan selects them, and the SDK
suites); any other tag, and every eligible manual dispatch that selects it,
still validates with Cargo. Windows binaries are cross-compiled
and packaged on hosted Ubuntu, then verified on Windows; credentialed registry
publishing stays GitHub-hosted.

## Versioning and Compatibility

Meerkat is pre-1.0 and releases on a fast `0.x.y` patch train. The policy,
stated plainly so downstream embedders can build against it:

- **Patch releases may change public APIs.** A `0.8.x` to `0.8.(x+1)` bump can
  add required fields, change function signatures, or remove items. Cargo's
  default caret requirement (`meerkat = "0.8"`) treats the whole `0.8`
  family as compatible, which is stronger than this project guarantees.
- **Embedders must pin exact versions.** Libraries and applications that
  build against Meerkat crates should declare `=0.8.24`-style exact pins and
  move deliberately, reading the changelog for each hop.
- **The only supported crate combination is exact version parity.** All
  workspace crates (`meerkat`, `meerkat-core`, `meerkat-runtime`, …), the
  Python/TypeScript/Web SDKs, and `ContractVersion::CURRENT` are lock-stepped
  to one version per release. Mixing crate versions across releases is
  unsupported.
- **Breaking API changes are flagged in the changelog.** Public-signature and
  behavior-only compatibility breaks land under a `### Breaking` heading in
  `CHANGELOG.md` for the release that ships them. Non-breaking observable
  behavior changes land under `### Changed`. A release with neither heading
  is intended to be a drop-in replacement for the previous patch version.

### Downstream compatibility

This repository does not maintain a live cross-repository compatibility
matrix. Each downstream project owns its supported Meerkat version in its
release manifest and release notes. Downstream Rust projects should declare
that version as an exact pin in `Cargo.toml`, not only in `Cargo.lock`, so the
supported combination is visible without reconstructing historical lockfiles.

### In-repo products

Every product of this repository (Core, Meta, Connect, Forge and their SDKs)
consumes the others at the version this tree builds: in development and CI the
build of the same commit, in a release the same release's artifacts. A pin of
an in-repo package is a same-commit reference (a path, `file:` or workspace
dependency) or names exactly that package's version in the tree; only
upgrade-test fixtures and recorded history keep an older version, each listed
with its reason in `ci/inrepo-version-pins.json` (an entry that names, in
`removed_by`, the change that moves its pins is temporary and goes with that
change). `make verify-version-parity`
(CI's format and governance job, and the release hook) refuses any other pin
below the version in the tree with `scripts/check_inrepo_version_pins.py`, and
a version bump moves the pins on the packages it bumps in the same commit: the
release hook and Meta's `bump-sdk-versions.sh` run the check with `--write`,
and a Connect bump runs `python3 scripts/check_inrepo_version_pins.py --write`.
`--write` moves a range's floor to the new version, and a ceiling the new
version reaches to the next release that may break it (the next minor on the
0.x line, else the next major): at 0.10.0, `>=0.9.11 <0.10.0` becomes
`>=0.10.0 <0.11.0`. The check also refuses a requirement that shuts out the
version in the tree: a ceiling at or below it, a strict floor at it (`>0.9.11`
at 0.9.11), or a floor or an exact version above it. `--write` moves such a
floor or exact version down to the version in the tree and makes a strict
floor at it inclusive.
Files that record a published release (Forge's release inputs and the Meta
runtime the installer selects, listed under `published_release_inputs`) pin
that release's assets by digest: they can name a release only once it is
published, and move only after a publication. The check judges them together
instead: they all name one release (the one the version constant among them
names), and none names a release newer than the version in the tree; either
fails the check. A selected release older than the version in the tree is a
warning line with the number of pins and the release, and the check still
passes, while it is no older than the release before that version: a version
bump does not fail on records it cannot move. A selected release older than
the release before the version in the tree fails the check. The inputs are
therefore refreshed from each release once it is published
(`meta/installer/RELEASING.md` describes the refresh for a Meta release).
After a version bump that leaves them a second release behind, the check
fails where it runs. Core's release hook and Meta's
(`meta/scripts/release-hook.sh`) run it and stop at once, before a release
commit is made. Meta's bump script (`meta/scripts/bump-sdk-versions.sh`), run
by itself, goes on past a finding; such a bump then fails the format and
governance job of its pull request, and no tag follows until the refresh has
landed. The
release before a version is the newest release below it that the product's own
`CHANGELOG.md` stamps (`## [X.Y.Z] - YYYY-MM-DD`); neither the network nor a
tag is read, and where the changelog stamps none an older input fails the
check. Forge has no changelog of its own, so its older inputs stay a warning.
A release that is cut without the refresh says so in an allow entry held `at`
its version, with its reason. A pin in a
file beside them that the list does not name follows the ordinary rule.

A run of Meta's release hook that stops on the check stages nothing and leaves
the files its bump wrote modified. The bump has by then moved the pins that
other products' manifests hold on Meta's packages, and the bump of a second
run finds them moved and names none. The stopped run therefore keeps the
names of those manifests, each with the version, in
`meta/.release-hook-moved-pins`, a file Git ignores, beside the hook's
sentinel. Put right what the check lists and run the hook again for the same
version: that run stages the kept manifests with its own files and removes the
file. The same holds when the bump itself ends with an error after it has
moved some of them: the check names each manifest as it writes it, and the
hook keeps those names before it ends with the bump's status. A name kept for
another version is passed over, so the file of a release that was given up
changes nothing in a later one and can be deleted.

## Release Checks

Run the release gate before cutting a tag:

```bash
make release-preflight
```

This runs the release environment doctor, Cargo and Bazel lock checks, the
normal CI lane, schema freshness, Rust packaging checks, and the declared-break
gate. Use `make release-dry-run` for the larger no-upload rehearsal; it includes
the preflight plus Rust, Python, TypeScript, and Web SDK publish dry-runs and
package smoke tests.

Local preflight is not the only publication prerequisite. The independent
**Release semver readiness** workflow
(`.github/workflows/release-semver-readiness.yml`) must also supply the normal
tag path's exact-tree, exact-version evidence from a successful `main` push
(for a [maintenance release](#maintenance-releases), from a push to its
release branch).
Its artifact has 30-day configured retention. Wait for both CI and readiness
on the prepared release tree before tagging to avoid racing the release
gate's artifact lookup; the [release workflow](#release-workflow) below
describes the enforcement point and narrower manual recovery paths.

## Declared Breaks (`semver-breaks`)

0.x patch releases may break public API; every break must be declared. The
`semver-breaks` gate runs cargo-semver-checks against the published crates.io
baseline and fails the release unless all three hold. After a release, until
the next version bump, the workspace version is still the stamped release and
new notes gather under a non-empty `## [Unreleased]` above it; those notes
declare the breaks since that release, so once HEAD has moved past its tag
the gate measures against the workspace version's own tag instead
(`scripts/semver-baseline.sh`). That is also the state `make release-preflight`
checks. Such a tree is not evidence for the released version: Release semver
readiness measures it without uploading an attestation, and the release
workflow's own measurement (`MEERKAT_SEMVER_REQUIRE_RELEASE_TREE=1`) refuses
it outright. Separately, every publishing run is bound to an allowed tag of
its version: `v<version>` in every mode, and `alpha/v<version>` only for the
crates-only alpha canary (`alpha_crates_only`). That means a tag push of
exactly that ref, or a dispatch whose `release_tag` resolves to that tag and
is the checked-out commit, or a dispatch on that tag ref. `require_ci_green`
refuses anything else, including a branch named after the version (such as
`release/v<version>`), so a branch tip cannot publish under whatever version
its `Cargo.toml` carries.

1. **Measured.** Every crate the release publishes was either rebuilt and
   compared, or proven identical to the baseline release. Only crates whose
   source directory or declared dependency specs differ from the baseline tag
   are rebuilt (`scripts/semver_changed_crates.py` classifies them; generated
   Bazel files and test, bench, example and doc trees do not count). Neither
   side is built inside cargo-semver-checks: the baseline is the rustdoc JSON
   the release workflow attached to the baseline's GitHub release
   (`semver-rustdoc-<version>.tar.zst`), the candidate is generated once for
   every publishable library crate by the same `scripts/semver-rustdoc-json.sh`
   on the pinned rustc, and the tool compares the two files per crate
   (`--baseline-rustdoc`, `--current-rustdoc`). One cargo invocation documents
   all library crates on each side so workspace feature unification is
   identical across releases. Only if the asset is missing or was built by a
   different rustc is the baseline tag checked out and the generator run
   there. A release measurement is therefore a minutes-scale job. Identical
   crates are recorded as
   reached by equivalence because cargo-semver-checks reports on a crate's
   own items, which cannot differ when nothing it is built from differs. The
   tool's exit code must agree with its report; a run that died halfway, or
   failed for a reason other than a detected break, is a failure rather than
   a pass.
2. **Named.** Every finding the tool reports is named in the pending release
   section's `### Breaking` body, at the granularity of the finding. A type
   gaining a field and the same type losing a derive are two findings; naming
   one does not declare the other.
3. **Stamped.** The pending section is stamped `## [VERSION] - DATE` against
   the version being released. Notes still sitting under `## [Unreleased]`
   after the version bump has landed would publish as release notes titled
   "Unreleased", and that is a failure.

Behaviour-only breaks - a public signature that keeps its shape and changes
what it does - are invisible to cargo-semver-checks and therefore to this gate.
Declare them by hand in `### Breaking`.

Three published crates are outside what cargo-semver-checks looks at, and the
gate prints them on every run rather than hiding the gap: `meerkat-machine-derive`
and `meerkat-machine-dsl` are proc-macro crates (a `--workspace` run emits no
output for them at all), and `rkat` has no lib target. Breaks in those three are
declared by hand or not at all.

### Changelog stamping is part of the release commit

Write pending notes under `## [Unreleased]` and leave them there for
`make release-preflight`. When `./scripts/repo-cargo release` creates the version-bump commit,
its `scripts/release-hook.sh` pre-release hook:

1. stamps the pending section as `## [<version>] - <YYYY-MM-DD>`, creates a
   fresh `## [Unreleased]` stub, and advances the comparison links;
2. bumps SDK, documentation, and contract versions;
3. regenerates schemas, SDK wrappers, and Bazel metadata; and
4. verifies and stages those generated release files in the same commit.

Missing release notes or malformed comparison links fail the hook. Do not stamp the heading by hand before
the version bump: the hook is the authority that binds the notes and released
version in one commit. On the normal tag/explicit-tag package recovery path,
`release_semver_gate` requires separate semver-readiness evidence that
declared breaks and stamped notes were verified for that exact tree and
version. Asset-only and Web-SDK-only recovery paths skip this Rust semver gate.

Where it runs:

| Lane | Entry point |
|------|-------------|
| Local preflight | `make semver-breaks` (part of `make release-preflight`) |
| Release semver readiness | Separate workflow on `Cargo.toml`/`CHANGELOG.md` changes pushed to `main` or a `release/**` branch, or in PRs, plus manual dispatch; measures unpublished candidates and uploads push evidence or preview evidence |
| Release workflow | job `release_semver_gate`, required on tag publication and package recovery; normally consumes unexpired exact-tree, exact-version push readiness evidence from `main` (or from the release branch of the tag's version, for a maintenance release); asset-only and Web-SDK-only recovery explicitly accept a skipped gate |
| Parser self-test | `make semver-breaks-selftest`, included in local `make ci` and the separate reusable/manual Cargo workflow's `ratchets` job: unit-tests the report parser against committed real reports and the baseline selection against scratch repositories, without needing cargo-semver-checks installed |

The judgement lives in `scripts/check_semver_breaks.py`, which is a pure
function of (report, changelog, version, tool exit code) and has no environment
override that relaxes it. `scripts/check-semver-breaks.sh` only produces the
report and hands it over.

## Binary Artifacts

Release assets are built for these binaries:

- `rkat`
- `rkat-rpc`
- `rkat-rest`
- `rkat-mcp`

Standard targets:

- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`
- `aarch64-apple-darwin`
- `x86_64-apple-darwin`
- `x86_64-pc-windows-msvc`

Release assets include platform archives plus a checksum manifest:

- `checksums.sha256`
- `index.json`

From the 0.9.15 release on, every binary is asked for its link-time
registrations before it is published; no archive published through 0.9.14
was. Capabilities and built-in skills are registered by constructors that run
before `main`; a linker that leaves them out of the table the process runs at
start still links a working binary, which then reports no capabilities and
carries no built-in skill (the Linux x86_64 archives of 0.9.14 and of the
earlier releases that the
[known issue on the 0.9.14 release page](https://github.com/lukacf/meerkat/releases/tag/v0.9.14)
names, whose lane linked with gold from binutils 2.35.2; that lane now passes
`--linkopt=-fuse-ld=bfd`, and `scripts/check-bazel-release-features.py` fails
a Linux release build case without it).
`scripts/check-release-binary-registrations` starts the built binary in one
configuration that needs no provider secret (an empty home and state root,
the default configuration, a project with one skill that requires `sessions`)
and compares its answer with the checked-out source: the capability ids equal
the registered ones, every built-in skill registered with no required
capability is listed by name, no built-in is listed that the source does not
register, and the project skill is listed. On `rkat-rpc`, the server the SDKs
start, it also spawns one mob member (on a self-hosted model served by a
loopback port the check itself holds, with auth method `none`: no secret, and
no request leaves the runner) and requires the built-in `mob-communication-core`
skill (the member's profile enables comms only, so it holds no WorkGraph tool)
in the member's stored prompt: a member build drops a skill it cannot
resolve and goes on, so a binary without registrations spawns members that
work without their mob instructions and nothing fails. The other three
binaries get no member spawn: they link the same crates in the same lane, and
a member spawn there needs a host daemon or another call shape. Of an ELF
file the check also reads the dynamic section and refuses more than one
init-array table, which is all it can tell about a binary the runner cannot
run.

- Each build job runs the check on the targets its runner runs, and so do the
  jobs that run the Windows and Intel macOS archives.
- The BuildBuddy lane packages its Linux aarch64 and macOS arm64 binaries on an
  x86_64 Linux runner. `verify_critical_native_binaries` runs them on
  `ubuntu-24.04-arm` and `macos-15` (15 minutes at most per target), and both
  build gates require it: the critical gate, and the full gate, which is all
  the trailing publisher waits for while it publishes every archive the
  release still lacks.
- `publish_critical_release_assets` runs the check again on the Linux x86_64
  archives it is about to publish, whichever run built them (a
  [prebuild](#pre-tag-prebuild)'s included).
- Before a tag, three runs exercise parts of this, none of them publishing:
  `release-binaries-check.yml` runs the check in the two build lanes on a
  candidate commit and runs the BuildBuddy lane's arm64 binaries on runners of
  their own, with full checkouts and no Windows job;
  `windows-cross-validate.yml` runs the check on the Windows binaries on
  `windows-2025-vs2026`; and a prebuild dispatch (`make release-prebuild`) is
  the only one that runs `release.yml`'s own verify jobs, with their sparse
  checkouts of the release tree. Only a hosted run proves the Windows, macOS
  and Linux aarch64 legs.

The check has no version condition, and it reads the registrations it
expects from `crates/` of the checked-out release. Read from the workflow and
the script, not run: an asset recovery of 0.8.23 through 0.8.41, whose trees
have no `crates/` directory, gets no binary asked on either backend. On the
GitHub-hosted backend it stops in the check, which finds no `crates/`
directory to read. On the BuildBuddy backend it stops earlier in the
packaging step: the step looks for the built binaries under `crates/` in the
build output, finds none and fails before the check runs.

For 0.8.42 through 0.9.14, a recovery that reaches the Linux x86_64
build on BuildBuddy uses the tag's own launcher. Its old link settings can
produce binaries that fail the check even if the original archive came from
a different lane (as in 0.8.50). On the GitHub-hosted backend the
rebuilt binaries are built with Cargo and are not linked that way. Whether
the check then passes there is not established.

Every archive is read back before it leaves the job that packs it, and
again right before a publisher uploads it. A
published archive is never replaced, and the Python and TypeScript SDK
packages of its version pin its digest; the SDKs install only from an archive
that holds the one binary at its root and nothing else (see
[SDK Bootstrap](#sdk-bootstrap)). An archive with a second member or an
extension header would therefore be published and could never be installed by
an SDK of its version. Four things keep that from happening, in this order:

- The two jobs whose packing step can run on a macOS runner (the
  GitHub-hosted backend's matrix job and its Intel macOS job) pack through
  `scripts/release-pack-archive`: plain ustar, which has no room for a pax or
  GNU extension header, and no AppleDouble member, which the macOS tar
  otherwise writes beside a file that carries an extended attribute. The
  BuildBuddy lanes pack on Linux, and the Windows archives are zipped on
  Linux inside the cross-build action.
- Each build job runs `scripts/check-release-archive-shape` on every archive
  in the step that packs it, before the archive is stamped with its source
  commit, attested or uploaded. The script reads the archive with the SDKs'
  own reader and fails the job on anything but the one binary the asset is
  named for, and on an `rkat-rpc` archive larger than the 256 MiB the SDKs
  download at most. The Windows archives are read back inside the action.
- Each publisher runs the same script on every archive in the step right
  before the one that uploads them: `publish_critical_release_assets` on the
  twelve critical archives, `publish_github_release` on the complete set. A
  build job reads what its own run packs. A publisher also uploads archives
  of another run: a [prebuild's](#pre-tag-prebuild), or with
  `ASSETS_RUN_ID` an earlier run's, which can be from before the build jobs
  read their archives. For such a run's archives this is the only read
  before they are public.
- The digest stamp refuses to pin an archive that reader refuses (below).

Each build job runs both scripts from its checkout of the workflow's own
commit, which lists them and the reader, so an asset recovery of an earlier
tag packs and checks the same way; a publisher runs the check from its own
checkout of that commit, so a recovery run from `main` reads an earlier
tag's archives with `main`'s check. `make release-doctor` checks these lines
(check `archive-shape`): in every place, that the read can fail its job (its
line is the bare command, its step starts with `set -euo pipefail`, and
neither the step nor its job sets `continue-on-error`); for a publisher,
that the step right before each upload of archives is that read and nothing
else, under no condition. A comment in a step's script ends at its line's
end, as bash reads it: the line after a comment that ends in a backslash is
a command. The check joins the two and keeps the joined line as a command,
so what stands on the second line is read. It does not decide whether bash
takes the first line for a comment: such a line is refused where a step is
held to its commands, before a step's strict mode line and right before a
read, and a comment there is reworded so that it does not end in a
backslash. A line that starts with `#` right
after a continued line is the rest of that line, and the rules read it like
any other. Six rules step over no line at all, so a comment does not name
what they look for either: the three that read a name (a variable that
changes what a read runs, in the jobs that pack or publish, above the
workflow's jobs and in the Windows action; the files the runner takes later
steps' environment and search path from, and `PATH`, in a publisher; the
action's variable for the check), the two that count what writes an
archive (after the read in a packing step, and a build job's steps that
pack), and the one that names a `gh release` subcommand, in every step of
the workflow. A comment counts against a script there and not for it: the
packing a step must do stands on a line that does not start with `#`. The
stamp's self-test runs each job's commands in
a directory that holds exactly what the job checks out, and each publisher's
read over a set of archives. What the macOS tar
packs is shown only on a macOS runner: `sdk-installer-rows.yml` packs a file
that carries an extended attribute there and reads it back, and reports what
the plain command packed.

The check reads the workflow by lines, so it refuses a line it cannot read: a
quoted key, a space before a key's colon, a flow mapping, an alias, a step
whose dash is followed by more than one space, a job whose keys do not stand
at column 4, a name under the workflow's or a job's `env` in another form or
at another column, and an input under `with` that is named twice, in
`release.yml` and in the Windows action's steps. The runner takes an input's
name in any case, and the check reads it so: `Files` is the release action's
`files`. YAML reads `"if": false` as `if: false`; a check that
stepped over that line would pass a read the runner skips. It also holds what
else could put an unread archive on a release or change what the read runs.
Where a list of what to refuse kept growing, it holds a list of what is
there, and a step, a key or a name added to the workflow is added to the
check's list in the change that adds it:

- an upload's condition and patterns are read as the runner and the release
  action read them (a status function's name and an input's name in any
  case, `files` split on commas as well as on line ends), and the condition
  names none of the four status functions: `success()` too, negated or
  compared, runs the upload after a failed read;
- as far as a command's own words show it, a file reaches a release through
  the release action, or through the semver baseline's `gh release upload`;
  the workflow runs no other `gh release` subcommand but `download`, `view`
  and `list`, a publisher uses no action but its checkout, the artifact
  download and the release action, and a job calls no reusable workflow of
  another repository;
- every checkout before a publisher's read counts, and the one there is
  takes only the options that leave it this repository's tree at the
  workflow's own commit;
- a publisher's job keys are the ones the check names (no container, service,
  matrix or job-level `env`), its `runs-on` is the one label that is there
  (`ubuntu-24.04`, an Ubuntu image GitHub hosts; `ubuntu-latest` is another
  image after each move), and the names under the workflow's own `env`,
  which every job's environment holds, are the ones the check names;
- a publisher's step that uses an action (its checkout, a download, an
  upload) has the keys the check names and no `env`, which would be in the
  action's own process;
- a publisher's steps before its read and after its upload are the ones the
  check holds by name: a step before the read runs in the tree and the
  environment the read runs in, and a step after the upload runs with a
  token that writes to the release;
- neither a job that packs or publishes, nor the workflow above its jobs, nor
  the action names a variable that changes what the shell, the interpreter
  or the loader runs before the read (`BASH_ENV`, a `BASH_FUNC_` function,
  `SHELLOPTS`, `BASHOPTS`, the `PYTHON*`, `LD_*` and `DYLD_*` variables), and
  no step of a publisher names `GITHUB_ENV` or `GITHUB_PATH` or sets `PATH`;
- no archive is written again after its read, in any of tar's spellings or
  by `zip`.

A pass says no more than that. A packing step that is skipped packs nothing,
so no unread archive leaves it. Inside a packing step the check holds the
read's line and the step's strict mode, not the shell around the read (a
`set +e`, a condition or a subshell around it, a file copied over the
archive after it). The lists of a publisher's step names see a step that is
added, renamed or removed, not an edit inside one of them: a line that
rewrites the check before the read, or one that uploads with a quoted or a
computed `gh`, is shell, which no rule reads. The publisher's
read is the one held whole: its step is
the strict mode line and the read, and nothing else. Of the semver
baseline's attach job, the third job whose token writes to a release, the
checks hold when it runs and what it waits for, that it takes the artifact
the build job uploaded, and that its `gh release upload` names no `--clobber`
(check `semver-baseline`); they do not hold its steps, its runner, its
environment or the words of its upload. An action is held by its name, not
by its commit: that each `uses` names a full commit is the action pins
check's, and which commit it names is no check's. Of the release action's
inputs the checks read `files`, `working_directory` and `overwrite_files`;
no list holds the others, which say where an upload goes and under which
token. What a reusable
workflow of this repository does is not read by this check, and of where a
publisher runs it reads the `runs-on` label, not the runners the repository
has registered. The release action's
patterns also match dot-named files, which the shell's do not; the step
before each publisher's read fills its directory with exactly the expected
names.

A tag without a [prebuild](#pre-tag-prebuild) builds its binaries while its
crates publish, and crate publication does not wait for them: when a build
job refuses an archive at its packing step, the crates of that version can
already be public (and the `@rkat/web` package), while the release has no
binaries yet, or only the critical archives without a manifest when the
refusing job is a trailing one, and the Python and TypeScript SDK packages,
which wait for the manifest, are unpublished. The version is not reused and
its tag is not moved: repair the cause forward on `main` (a cause in the
release's own tree is repaired in the next version), publish the tag's
archives and manifest with an asset recovery (`VERSION=vX.Y.Z make
release-assets` builds the tag's tree again and packs and reads it with
`main`'s workflow and scripts), then the SDK packages with a package
recovery (`VERSION=vX.Y.Z make release-packages`).

## Homebrew Tap

On macOS or Linux, choose the bundle or individual binaries, not both.
The `rkat` formula installs all four executables together:

```bash
brew install lukacf/meerkat/rkat
```

**Need just one binary?** The 0.9.43 tap has only the bundle. For 0.9.44
and later, run `brew update` and check the [tap](https://github.com/lukacf/homebrew-meerkat)
for the formula and version you need before using the commands below.

| Use | Install instead of the bundle | Executable |
| --- | --- | --- |
| Command line | `brew install lukacf/meerkat/rkat-cli` | `rkat` |
| Python, TypeScript or JSON-RPC | `brew install lukacf/meerkat/rkat-rpc` | `rkat-rpc` |
| HTTP and SSE | `brew install lukacf/meerkat/rkat-rest` | `rkat-rest` |
| MCP server | `brew install lukacf/meerkat/rkat-mcp` | `rkat-mcp` |

Individual formulas can coexist. Each conflicts with the bundle because
both install the same executable. If you already have the bundle, keep it
unless you want to change the set of binaries. The CLI alone does not
include the RPC server. Match `rkat-rpc --version` to your SDK version.

For Linux setup, see [Homebrew on Linux](https://docs.brew.sh/Homebrew-on-Linux).

Reduced distributions are source builds of the same crates with a narrower
feature set, not separate public binaries.

## SDK Bootstrap

Python and TypeScript SDK users should not need a local Rust toolchain.

| SDK | Install | Runtime resolution |
|-----|---------|--------------------|
| Python | `pip install meerkat-sdk` | Runs `MEERKAT_BIN_PATH`, an explicit `rkat_path` or `rkat-rpc` on `PATH` as given; otherwise downloads the matching `rkat-rpc` release binary and verifies it against the digests the package pins |
| TypeScript | `npm install @rkat/sdk` | Runs `MEERKAT_BIN_PATH`, an explicit `rkatPath` or `rkat-rpc` on `PATH` as given; otherwise downloads the matching `rkat-rpc` release binary and verifies it against the digests the package pins |

The SDKs are clients. They start or connect to the JSON-RPC surface rather than
embedding a separate runtime implementation.

The digests are pinned when the package is built, from the release's
manifest, with each archive's build attestation verified; they are never
fetched at download time. Before either
SDK package builds, `publish_registries` waits for the release's complete
manifest (`checksums.sha256` and `index.json`;
`scripts/release-await-binary-manifest`), and
`scripts/release-stamp-sdk-binary-digests` re-hashes the five `rkat-rpc`
archives against it, verifies each archive's build attestation
(`gh attestation verify` with `--cert-identity-regex` for the repository's
`release.yml` run from `main` or the release tag,
`--deny-self-hosted-runners` and `--format json`, requiring a verified
subject that names the exact asset, version included, with the archive's
sha256; up to three attempts per archive), takes the digest of the binary
inside each verified archive, and stamps both SDKs. It reads each archive
through `scripts/check-release-archive-shape`, the check the build jobs run,
which uses the SDKs' own reader (`sdks/python/meerkat/_release_archive.py`),
so it refuses exactly what an SDK would refuse after downloading it: an
archive that holds anything but the one `rkat-rpc` binary at its root (a
second or nested member, a link, an extension header), or a binary over the
SDKs' 1 GiB cap. By then the archive is published, so this refusal is the
last of the four defences described under
[Binary Artifacts](#binary-artifacts), not the first. It also refuses an
incomplete
manifest, an archive that does not re-hash, carries no attestation that
passes or exceeds the SDKs' 256 MiB download cap, and SDK packages of
another version; nothing is stamped then and neither package publishes.
Before any crate publishes, the release preflight fails when
`MEERKAT_CI_RUNNER` (the runner the BuildBuddy build job attests on) names a
label that is not a GitHub-hosted Ubuntu label. It checks the label, not
where the runner is hosted: the stamp's `--deny-self-hosted-runners` stays
the enforcement. Each publish step then refuses a built package that does not pin
exactly those digests for its version. A source or git install pins nothing
and refuses to download (`BINARY_DIGEST_UNAVAILABLE`).

The residual: the pins are only as trustworthy as the release that produced
them. The attested identity names the workflow and its ref, and `main` names
no commit: the release version is bound by the attested subject name. The
GitHub-hosted runner is the job that attested; on a BuildBuddy release the
Linux (x86_64 and arm64) and macOS (arm64 and Intel) binaries are compiled by
BuildBuddy remote execution, so BuildBuddy's executors and cache are part of
what the pins trust. Anyone
able to run this repository's release workflow can produce attested
archives, and a package whose own files were replaced after it was built
pins whatever digests it then carries.

## Release Workflow

1. Prepare the release commit through cargo-release and its release hook, so
   version projections and stamped notes stay in one hook-owned tree. Do not
   manually edit versions or create tags to bypass that workflow.
2. Prefer waiting for both exact-main CI and **Release semver readiness** on
   that prepared tree before cargo-release publishes the tag. Ordinary CI and
   semver readiness produce separate artifacts; one cannot substitute for the
   other. Only a release candidate's push starts CI and Meta CI (see
   [CI Shape](/reference/build-and-ci#ci-shape)): the release commit
   does, because it moves the version stamp
   (`artifacts/schemas/version.json`); any other head that needs a run
   changes the one line of `ci/release-candidate` in the same change.
   Either file also triggers Core and Meta semver readiness. A replacement
   candidate needs fresh evidence even when both changelogs are unchanged.
   Use `ci/release-candidate` for a whole-workspace run on the release's
   parent and for any head to be tagged after the release commit.
   Otherwise `require_ci_green` finds no run. To keep the release
   commit's CI short, merge the release notes and
   fixes first with the trailer `CI-Plan: workspace` (in the merge commit's
   message or on the merged branch's head commit) and that declaration, so that `main` commit gets
   a whole-workspace CI run, then land the version bump as its own commit on
   top of it once that run succeeded. When the release commit differs from
   its first parent only by the hook's forward patch projection, CI runs the
   release checks (version parity, lock consistency, schema and SDK
   freshness, release packaging and configuration, docs and the Bazel graph)
   and the tests that read the changed files, and reuses the parent's
   whole-workspace run for everything else instead of rebuilding every crate
   at the new version.
   Dispatch the [pre-tag prebuild](#pre-tag-prebuild)
   (`make release-prebuild VERSION=vX.Y.Z`) as soon as the release commit is
   on `main`, so the binaries and the Web SDK package build while CI and
   readiness run, and wait for it too.
3. The tag path verifies the exact-tree CI attestation instead of recomputing
   the broad CI graph: with the self-hosted graph off, an attestation that
   records the generated-contract ratchets and a green `sdk-host` job (a
   release commit's normally does) passes `release_validate_gate` without
   `release_validate_cargo`, so publication starts minutes after the tag when
   CI is already green.
   After `require_ci_green`, `release_semver_gate` looks
   up `meerkat-semver-attestation-main-<tree_sha>` and requires unexpired
   evidence for that tree and version from a successful readiness `main` push
   (or, for a [maintenance release](#maintenance-releases), a push to its
   release branch).
4. In parallel, verify registry credentials, consume declared-break evidence,
   and either find a complete prebuild for the tag commit or build the
   platform binaries and the Web SDK package artifact.
5. Publish the critical Linux (x86_64, aarch64) and macOS arm64 archives as
   soon as their lane passes (`publish_critical_release_assets`), without
   waiting for the trailing Intel macOS and Windows lanes. Those archives
   follow when their lanes finish (`publish_github_release`): added to the
   release, never replacing an asset already on it, then `checksums.sha256`
   and `index.json` for the complete set, written once and never replaced (a
   rerun checks a published manifest instead of uploading it). Until then
   the release is public with the critical archives and no manifest: a few
   minutes when a prebuild's trailing lanes already finished, otherwise
   until the Intel macOS and Windows lanes finish (or an asset recovery adds
   them). Every archive carries a build attestation meanwhile.
6. Update the Homebrew tap from the complete release's published checksums.
7. Publish Rust crates plus the Python and TypeScript SDKs on GitHub-hosted
   runners. The Rust crates publish by dependency level, derived from the
   canonical order in `scripts/release-rust-crates.sh` and `cargo metadata`:
   a level's crates upload concurrently and the next level starts once all of
   them are in the crates.io index. The SDK publish jobs build and smoke-test
   their package artifacts before upload. Before they build, the job stamps
   the release's `rkat-rpc` digests into both SDKs (see
   [SDK Bootstrap](#sdk-bootstrap)): a tag run waits for the complete manifest
   (up to 150 minutes; with a prebuild it is usually there already) and fails
   at once if `publish_github_release` fails, and a package recovery needs the
   manifest already published. Crate publication never waits for it.
8. Publish the prebuilt Web SDK artifact on a GitHub-hosted runner.
9. Off the publication path, build the rustdoc JSON baseline the next
   release's semver gate compares against (`publish_semver_baseline`, which
   starts with the release) and attach it as
   `semver-rustdoc-<version>.tar.zst` once the GitHub release is published
   (`attach_semver_baseline`, add-only: a baseline already attached stays).
   No job waits for either; if it fails, the next measurement rebuilds the
   baseline from the tag instead.

### Pre-tag prebuild

`make release-prebuild VERSION=vX.Y.Z` dispatches `release.yml` on `main` with
`prebuild_release_artifacts=true`. The run refuses any other ref, any
publishing or recovery input, a version whose tag already exists, and a
`release_backend` other than the one its tag run will select (BuildBuddy for
the owner while `MEERKAT_RELEASE_BUILDBUDDY` is `true` or `1`): on the other
backend its critical lanes queue behind other runners and miss the tag run's
wait, as v0.9.3's GitHub-hosted prebuild did. `make release-prebuild` reads that
backend from the repository variable. It
does not wait for CI: it builds every release binary (the critical Linux and
macOS arm64 ones on BuildBuddy or the GitHub-hosted lane, Intel macOS on the
same backend: cross-compiled on BuildBuddy's Apple-silicon executors for
macOS 11.0 and then run and inspected on a hosted Apple silicon runner, or
cross-compiled on that runner on the GitHub-hosted backend; Windows
cross-compiled with cargo-xwin and verified on a Windows runner) and the Web
SDK package from exactly the
dispatched commit, stamps each archive with that commit, attests and uploads
everything, and publishes nothing. Its `Release prebuild gate` job passes
once the critical binaries and the Web SDK package succeeded; the trailing
Intel macOS and Windows lanes keep running in the same run.

The same command queues both Meta tiers (core then trailing) and four
independent Connect and Forge runs at the selected commit. The standard
run builds Linux x86_64 and Apple silicon. Linux ARM64, Intel Mac and
Windows x64 each get a separate run.

Set `RELEASE_WORKFLOW_DRY_RUN=1` to preview all seven requests, including
Core. If a download request is unconfirmed, the dispatcher still tries the
remaining sets. Check GitHub for the original runs before recovering only
a confirmed missing set. Never repeat the entire prebuild. Follow the
[Connect and Forge release guide](https://github.com/lukacf/meerkat/blob/main/meta/installer/release/COLONY-RELEASE.md)
to identify the runs, verify the five candidates and promote the tested files.

Meta's promotion refuses a candidate whose `crates/` tree differs from
the tree of Core's tag. A promotion
may be dispatched while Core still publishes: its published-floor check waits,
for at most 60 minutes, until the Core crates Meta's own crates depend on are
in the crates.io index (the crates cargo's dependency tree of the release
commit names, `scripts/published_crates_standalone.py floor-needs --product
meta`; every crate Core publishes when that tree cannot be read), and after
its build it says whether that tree named every crate the build resolved.
Told the trailing candidate's run (`TRAILING_CANDIDATE_RUN=<run id>` to
`make -C meta release-promote`, with `TRAILING_CANDIDATE_ATTEMPT=<n>` when it
is not the run's first attempt), the promotion also adds the trailing tier
once its core tier is public: it waits at most 20 minutes for that attempt
to succeed, reads no later attempt, and adds the tier by the add-only
recovery of `make -C meta release-assets-recover`, which stays the way to
add it whenever the promotion did not (its job says which run and attempt it
read, when it gave up and why, and fails nothing). While that job runs the
promotion's run is not over: a recovery or a registry retry dispatched for
the tag meanwhile starts once it has ended.

Connect is tagged on the commit the Core and Meta tags name, or on a later
commit of the default branch whose Core and Meta sources are identical to
that commit's. No workflow checks that equality: the release owner compares
the two commits before the Connect tag is pushed, and Connect's release
manifest and notes name both commits when they differ.

The tag run looks the prebuild up after `require_ci_green`
(`release_prebuild`, `scripts/release-find-prebuild`): a `release.yml`
dispatch on `main`, in this repository, started and triggered by the
repository owner, whose `Release prebuild gate` succeeded and whose critical
artifacts have not expired, at the tag commit or, failing a usable one, at an
ancestor whose prebuild serves it. A prebuild serves a later commit when every
path changed between the two is a non-input of Core's release artifacts
(`scripts/release-prebuild-equivalent`): a path under another product's root
(except a `Cargo.toml` there, which the workspace resolves and
`MODULE.bazel.lock` records), a product's changelog, or one of a short list of
files only CI reads (the CI planner and its data, each a `scripts/ci-*` file:
the helper refuses every prebuild while it lists another). A release fix that touches
only Connect, Meta, a changelog or the planner therefore reuses the prebuild
of the release merge instead of rebuilding Core; any other path, an unreadable
`ci/products.json` or a commit that is not an ancestor means a full build.
`make release-doctor` checks that no release build job, local action or
script it runs names such a path (following the scripts named there, the
local actions, a module's relative imports and the files the npm scripts a
build script runs execute with node; not a Make recipe or a cargo alias), and
that the normal and build dependencies of the release binaries and the Web
SDK runtime reach no package under a product's root. The lookup prefers a run of exactly the tag
commit: while one is still under way it waits for that run rather than take
an earlier commit's, and it never takes an earlier commit's run whose
Windows or Intel macOS lane or full binary build gate already failed, timed
out or was cancelled (the tag run could not publish the trailing archives).
The job summary lists every changed path with its reason;
the publishers verify the run
attempt the lookup examined and refuse it if the run was re-run since;
a gate that has not concluded yet is waited for, because the prebuild
finishes no later than a fresh build would, for up to 140 minutes from the
prebuild's start (`MEERKAT_PREBUILD_WAIT_SECONDS`, default 8400; v0.9.2's
BuildBuddy prebuild gate concluded after 94.7 minutes), unless a job the gate
needs (the request check, a critical build, the Web SDK package or the
critical binary build gate) already failed, timed out or was cancelled, so
the gate can no longer pass. When it finds one, the tag run
skips every build job and publishes that run's artifacts after the same
verification as an `--assets-run-id` recovery
(`verify-release-asset-provenance --source-run`: every archive and its stamp
attested by `release.yml` at that commit on `refs/heads/main`, the stamp
naming that commit, which must be the tag commit or serve it, every binary
embedding the release version; a prebuild run is accepted as a source only by
a tag run, never by an asset recovery, because a prebuild does not wait for
exact-main CI):
`publish_critical_release_assets` publishes the critical archives at once,
and `publish_github_release` adds the trailing ones after the prebuild's
`Release binary build gate` passed (if that run's trailing lanes failed, an
asset recovery publishes them). `publish_web_sdk` binds the package to the
prebuild's commit the same way and verifies its attestation and version
before publishing. Without a usable prebuild the tag
builds everything as before. The prebuild never relaxes a publication gate:
exact-main CI, semver evidence and registry credentials are still required by
the tag run itself.

The default `./scripts/repo-cargo release patch --execute` flow combines
bump, commit, tag, and push; that command summary alone does not establish
readiness. A combined push can succeed if readiness completes before the
semver artifact lookup, but it races that lookup. The gate checks evidence
availability then, not whether readiness completed before tag creation.
Readiness evidence is configured to expire after 30 days. PR and manually
dispatched readiness artifacts use the `meerkat-semver-attestation-preview-`
prefix and do not qualify for the normal tag path.

The current schema-4 CI attestation binds the repository, commit SHA, Git tree
SHA, CI workflow run and attempt, branch, and event to backend
`github-hosted-cargo`, its aggregate `validation_result`, the selected lane
`plan`, and every lane's `component_results`. The release gate downloads it
from the successful exact-main workflow run (for a maintenance release, the
push run on its release branch), or from a failed run of that kind whose
attestation's `product_evidence` shows every failure in rows Core does not
depend on (a row of the plan that the run's job listing lacks is in that
record as a row that did not run, and counts as a failure of its product),
and verifies every required field
before tag-triggered publication starts. Its `validation_result` is `success`
only when every step of the CI gate before the attestation succeeded. The
failed run is judged by the release commit's first parent's copy of
`scripts/ci-product-evidence.mjs`, told the commit's changes against that
parent (a renamed path under both names); a commit that changes that script,
the planner or a module it imports, `ci/products.json`, the non-Rust reader
inventory or `ci.yml`, or that adds or deletes a package manifest, needs a
green run, and so does every release whose product is Connect. A run that
concluded cancelled is judged the same way when it has that attestation (a
row that reached its time cap leaves such a run), while an attempt cancelled
before its gate wrote none and never counts; a later attempt whose gate ran
is judged on its own attestation. Meta's gate
and its candidate collection, promotion and recovery apply the same reader
for Meta, each on the CI attempt it bound.
A release-projection run (plan mode
`release-projection`) also records `reused_test_evidence`: the first-parent
commit and tree and the CI run and attempt it reused. The release gate then
runs the parent's own copies of the classifier and the evidence script to
check that the release commit is still a projection of that parent, and that
the recorded attempt is a completed, successful push run of `ci.yml` on
`main` at exactly that parent whose own attestation planned the whole
workspace, records every lane as successful and is not itself a reuse. The consumer also accepts the
supported legacy schema-1 Cargo, schema-2 BuildBuddy, and schema-3
BuildBuddy-plus-dense-Mob attestations; the current producer does not emit
those formats.
Manual recovery dispatches still require exact-main CI (for a
maintenance release, the push CI on its release branch) for the
selected release commit: a successful run, or a failed one, or one that
concluded cancelled at a row's time cap, that the product-scoped evidence
accepts for Core as above (a dispatch does not verify the retained
attestation again). When release validation applies, the dispatch runs
the selected validation lane directly rather than requiring a retained **CI**
attestation artifact. Narrow `assets`,
`packages`, `web-sdk`, and `web-sdk-publish` modes repair one publication
surface without rebuilding or republishing unrelated surfaces.

An `assets` recovery runs main's workflow against the tag, so its build
attestations name main's commit. Each build job therefore checks that its
checkout is the tag commit and attests a `<archive>.source-commit` stamp
naming it; the publisher requires every archive and stamp to be attested by
`release.yml` at the run's commit on `refs/heads/main`, and the stamp to name
the tag commit. When an earlier `assets` run built everything but failed to
publish, `--assets-run-id RUN_ID` (`ASSETS_RUN_ID=RUN_ID make
release-assets`) publishes that run's archives without rebuilding: the run
must be a `release.yml` dispatch on main at a commit in main's history whose
`Release binary build gate` succeeded, and every archive must be attested by
`release.yml` at that commit on `refs/heads/main`. A run from before archives
were stamped is accepted only if every path changed between the tag and its
commit is under `.github/` or `CHANGELOG.md`. Every published binary must
embed the release version in either case.

This CI-artifact exception does not bypass the semver gate. An ordinary
explicit-`release_tag` package recovery still consumes push readiness
evidence (`meerkat-semver-attestation-main-<tree>`, from `main` or the
release branch of the tag's version). When this gate applies, a manual
dispatch with neither `release_tag`
nor `semver_evidence_job_id` runs `make semver-breaks` directly. The separate
completed-measurement recovery path requires `release_tag`,
`semver_evidence_run_id`, and `semver_evidence_job_id`; its verifier checks
the exact completed measurement and amended declarations from the workflow
ref, while published source remains the release tag. It accepts only a
completed measurement on that exact immutable tag/SHA that failed solely for
missing breaking-change declarations, not an incomplete or failed setup.
A generic manual readiness preview is not that recovery path.

To inspect the exact GitHub CLI dispatch without starting a workflow, use:

```bash
RELEASE_WORKFLOW_DRY_RUN=true \
  RELEASE_BACKEND=github-hosted \
  make release-workflow VERSION=vX.Y.Z
```

`REGISTRY_DRY_RUN=true` changes registry publication inside a dispatched
workflow; it is not a workflow dry run and does not suppress binary, GitHub
Release, or Homebrew publication.

### Maintenance releases

A maintenance release ships a fix on top of an earlier release without the
unreleased changes on `main`. It is cut from that release's tag as the
branch `release/<version>`, named after the version it releases; the fix and
the cargo-release bump are merged there, and the tag goes on that branch's
head, which never reaches `main` before the tag.

- A push to `release/<version>` writes the exact-tree CI attestation and,
  for a `Cargo.toml` or `CHANGELOG.md` change, the readiness push evidence,
  as a push to `main` does. `require_ci_green` accepts a successful push run
  (or a failed one, or one that concluded cancelled at a row's time cap,
  that the product-scoped evidence accepts for Core)
  of `ci.yml` at exactly the release commit on `main` or on
  `release/<version>`, where `<version>` is the checked-out workspace version
  the tag is bound to, and requires the verified attestation's ref to be
  one of those two; `release_semver_gate` requires the same of the readiness
  evidence's ref and of its run's branch. No other branch qualifies, another
  version's release branch included, and pull-request, dispatch and preview
  runs never do.
- A release-branch push diffs against its payload base and never reuses a
  release projection's evidence, so give the release commit the trailer
  `CI-Plan: workspace` to plan the whole workspace.
- There is no pre-tag prebuild (`make release-prebuild` runs on `main` only),
  so the tag run builds every binary.
- The branch starts from a tag whose published release inputs name the
  release before the tag's: they move only after a publication (see
  [In-repo products](#in-repo-products)). A version bump of that product on
  the branch therefore leaves them a second release behind, and the pin check
  fails where it runs: at once in the product's release hook, Core's or
  Meta's, and in CI's format and governance job, so that no tag follows. Merge
  the refresh of the inputs from the tag's release into the branch first, as
  `main` takes it, or hold them for the maintenance version with an allow
  entry `at` it. A branch cut from a tag that is older than this rule carries
  that tag's copy of the check, which warns and passes, and of Meta's release
  hook, which does not run it.
- Recovery dispatches run as for any release: the default `main` ref
  carries these rules and accepts such a tag
  (`VERSION=vX.Y.Z make release-assets`, and likewise `release-packages`
  and `release-web-sdk`; inspect each first with
  `RELEASE_WORKFLOW_DRY_RUN=true`). `RELEASE_REF=vX.Y.Z` runs the tag's own
  workflow instead, which carries the same rules, and `ASSETS_RUN_ID` reuse
  is for `main` only.
- After publication, merge the tag into `main` by pull request, so that
  `main` carries the version, the stamped notes and the tag as an ancestor,
  which the next post-release semver baseline needs. Never set `main`'s
  version to the released one without that merge.

## BuildBuddy

Automatic tag packaging selects BuildBuddy only when `github.actor` is
literally `lukacf` and the repository variable
`MEERKAT_RELEASE_BUILDBUDDY` is `true` or `1`. For eligible manual dispatches,
explicit `release_backend=buildbuddy` selects BuildBuddy validation and
Linux and macOS (arm64 and Intel) packaging only for that same literal actor;
it does not also
require the automatic-selection variable. This is a named-actor condition,
not a general owner/admin permission check.

The following explicit BuildBuddy dispatch is for `lukacf`:

```bash
RELEASE_BACKEND=buildbuddy make release-workflow VERSION=vX.Y.Z
```

On eligible manual dispatches, other actors use GitHub-hosted Cargo validation
and Linux and macOS arm64 packaging even when they request
`release_backend=buildbuddy`. Intel macOS follows the selected backend: the
owner's BuildBuddy releases cross-compile it on BuildBuddy
(`release-build-macos-x86`, for macOS 11.0) and run and inspect it on a hosted
Apple silicon runner; every other release cross-compiles it on that runner.
The first Core release with that Intel deployment target in the BuildBuddy
launcher was 0.9.12. Older tags lack that pin. The BuildBuddy job
refuses a missing pin before building: the shared minimum of 13.0 is too
new for the inspection. Recover such assets
on the GitHub-hosted backend (`RELEASE_BACKEND=github-hosted VERSION=vX.Y.Z
make release-assets`). This avoids the Intel deployment-target issue only;
it does not guarantee the older tree passes the registration check described
under [Binary artifacts](#binary-artifacts).

Windows packaging and every
credentialed registry publish still run on GitHub-hosted runners, and the exact-main GitHub Actions CI requirement remains
in force. This release
backend selection is separate from per-push CI, which is Cargo-only on
GitHub-hosted runners; the full BuildBuddy graph runs nightly and on the tag
while `MEERKAT_GCP_BUILDBUDDY_ENABLED` is `true`.

The two backends do not build the same `rkat-rpc`. BuildBuddy builds the
Linux and macOS `rkat-rpc` with `live-webrtc`. The GitHub-hosted backend
builds every package with its default features, as the Windows cross-build
does on both backends, and `live-webrtc` is not among them. So a release
whose Linux and macOS binaries are built on the GitHub-hosted backend ships
`rkat-rpc` without `live-webrtc` on every platform (each serves `--live-ws`
only), and its release notes must say so: whoever cuts such a release writes
that into its notes.

For local Make commands, `MEERKAT_BUILDBUDDY=1` selects the optional BuildBuddy
developer backend:

```bash
MEERKAT_BUILDBUDDY=1 make release-preflight
MEERKAT_BUILDBUDDY=1 make release-assets VERSION=vX.Y.Z
```

Use `make buildbuddy-doctor` when the local BuildBuddy setup looks suspicious.
It checks the API key, pinned `bb` CLI, generated Bazel files, selector
behavior, and lane isolation without printing secrets.

## Credentials

Registry credentials are independent:

| Registry | Credential |
|----------|------------|
| Homebrew tap | `HOMEBREW_TAP_TOKEN` |
| crates.io | Cargo publish token |
| PyPI | `PYPI_API_TOKEN` |
| npm | `NPM_TOKEN` |

Keep tokens in CI secrets or a local secret store. Do not commit registry
tokens, private BuildBuddy endpoints, or enterprise infrastructure names.

The release workflow's own `GITHUB_TOKEN` is read-only by default: only the
build jobs may mint OIDC tokens and write build attestations, only the
release publishers may write the GitHub release, and neither the build nor
the publisher checkouts persist the token. The full-graph validation passes
`buildbuddy.yml` only the `MEERKAT_GCP_BUILDBUDDY_API_KEY` secret, and no
workflow in the repository uses `secrets: inherit`: the nightly full graph
lists the secrets `buildbuddy.yml` declares (`scripts/release-doctor` checks
all of this). No GitHub
Actions cache step in its jobs, or in the local actions they call (the
Windows SDK cache of `build-windows-cross`, the Bazel repository cache of
`setup-buildbuddy-ci`), is saved by a dispatch, which would write the `main`
scope every tag run restores from; no rust-cache stores `~/.cargo/bin`, so no
restored binary can shadow a tool on `PATH`; the jobs that hold registry or
publish tokens restore no cache at all; and the jobs that mint OIDC tokens or
attest artifacts restore only caches that no workflow in the repository saves
on a dispatch-like run (any trigger but `push`, `pull_request`, `schedule`
and `merge_group`). The workflows whose runs a tag trusts (`ci.yml`, which
writes the exact-tree attestation, and `release-semver-readiness.yml`,
which writes the semver attestation) and any workflow that checks out a
ref its inputs choose save no cache on a dispatch-like run either. No
release job restores a cache, on a tag or on a dispatch (a prebuild, a
recovery or the semver gate's measurement, which builds in a per-run
target directory), and neither does `release-semver-readiness.yml`'s
measurement, which builds the same way, on any of its triggers: the
release jobs run no
rust-cache step, `build-windows-cross` restores the Windows SDK cache only
for a caller that saves it (release.yml does not), the BuildBuddy release
jobs pass `repository-cache: "false"` and the full-graph validation
passes `buildbuddy.yml` `repository_cache: ${{ 'false' }}` (an expression,
so that the input, whose type is string, gets a string under every reading
of the value).
No workflow saves that cache on a dispatch-like run either
(`release-binaries-check.yml` and `release-turbo-s.yml` only restore it).
The doctor reads release.yml, the local actions it calls and, with the
caller's inputs, the reusable `buildbuddy.yml` that the full-graph
validation calls only on tag pushes; it does not cover the BuildBuddy remote
cache.
The macOS checks call the Apple tools by absolute path. The Web SDK package
job installs wasm-pack, wasm-bindgen (the version Cargo.lock locks) and
wasm-opt pinned by sha256 and runs wasm-pack with `--mode no-install`
(`MEERKAT_WEB_WASM_PACK_MODE`), so wasm-pack downloads nothing; a wasm-bindgen
bump in Cargo.lock must bump that pin (the doctor's `web-sdk-tools` check).

## Hard Rules

- Release only from tagged versions.
- Never publish mismatched Rust, Python, TypeScript, or contract versions.
- Never publish SDKs from a commit with stale generated schema artifacts.
- Keep public binary names stable: `rkat`, `rkat-rpc`, `rkat-rest`, `rkat-mcp`.
- Publish checksums and an index for release binary consumers.

## See Also

- [Build and CI](/reference/build-and-ci)
- [CLI commands](/cli/commands)
