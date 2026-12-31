# Contributing to Meta

Thank you for considering contributing to Meta.

## Development Setup

### Prerequisites

- Rust 1.97.0 via rustup, as pinned by `rust-toolchain.toml`; the crate's declared MSRV is also 1.97.0
- Python 3.11+ for the release tooling and repository scripts that import `tomllib`; the Python SDK supports Python 3.10+
- Node.js 18+ (for console and TypeScript SDK)

### Building

All Rust commands use `scripts/repo-cargo`, which isolates `CARGO_HOME` and `CARGO_TARGET_DIR` per repo/worktree. The Makefile calls it automatically.

```bash
# Via Makefile (preferred)
make check
make build

# Or directly
./scripts/repo-cargo check --workspace
./scripts/repo-cargo build --workspace

# Python (no build step — pure Python)
PYTHONPATH=sdk/python python3 -c "import meerkat_meta; print('OK')"
```

### Testing

```bash
# Via Makefile (preferred)
make test          # Rust tests
make test-python   # Python tests
make test-all      # Rust + Python + Flow Editor

# Or directly
./scripts/repo-cargo nextest run --workspace --no-fail-fast

# Python
PYTHONPATH=sdk/python python3 -m pytest sdk/python/tests/ -v

# TypeScript changes (typecheck, build, and tests)
npm --prefix sdk/typescript run validate
```

`make test-all` covers the local Rust, Python, and Flow Editor suites, not every
required hosted-CI gate. See the monorepo's
[`.github/workflows/meta-ci.yml`](../.github/workflows/meta-ci.yml) for the
console, voice, TypeScript, and other required hosted checks.

### Console MCP acceptance

Run the following from the monorepo root. The browser test exercises
the built Console against controlled responses and can save screenshots.
The gateway test uses the same UI to issue a personal credential, then
runs the official TypeScript MCP client against an isolated Rust fixture.
It checks discovery, image transfers, escalation, question sets, alert
acknowledgments, live access changes, agent and WorkGraph changes, goal
confirmation, work orders, revocation and a full process restart without
calling a provider. The default browser shards
include both scenarios in the `mcp` family. The Python SDK's production
gateway tests cover schedules and optional memory storage, which this
library-mode fixture does not mount.

```bash
./scripts/repo-cargo build --locked -p meerkat-meta --example console_acceptance_fixture
META_BROWSER_EVIDENCE=/tmp/console-mcp npm --prefix meta/console run test:mcp-access
META_EXAMPLE_BIN_DIR=/absolute/path/to/debug/examples npm --prefix meta/console run e2e:mcp
```

Set `META_EXAMPLE_BIN_DIR` to the build's examples directory, or leave
it unset to let the fixture runner build the example. Set
`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to use an installed Chromium.
For a larger offline test, set `META_MCP_SCALE=1` to create 2,001
work items and page through them with the SDK. With the same setting,
`sdk/python/tests/test_console_mcp_real_gateway.py` provisions a 550-agent
roster for its pagination test. It normally uses 130 agents. Set
`META_GATEWAY_BIN` to the built `rpc_gateway` for that suite.
For an optional live conversation, set `META_MCP_LIVE=1`,
`META_FIXTURE_MODEL` and the matching provider credential in the environment.
This path makes billable calls for startup and one short turn. It omits
the administrative changes. Keep tracing and HTTP body recording off when
handling the one-time token.

## Branch Conventions

- `main` — stable, PRs merge here
- `feat/<name>` — new features
- `fix/<name>` — bug fixes
- `docs/<name>` — documentation
- `refactor/<name>` — non-functional refactoring

## Pull Requests

1. Create a feature branch from `main`
2. Make your changes with clear commit messages
3. Run the applicable local checks above (`make test-all` covers Rust + Python + Flow Editor; TypeScript changes also need `npm --prefix sdk/typescript run validate`)
4. Open a PR against `main` with a description of changes; ensure the required hosted-CI gates pass before merging

## Git Hooks and CI

`make install-hooks` installs the pre-commit and pre-push hooks. A commit runs
`cargo fmt` on Rust files. A push runs only fast local checks: the secret
scan, file hygiene, YAML and TOML syntax, conflict markers, large files,
`cargo fmt --check`, the generated Bazel BUILD files and decorator authority,
about 10 seconds on a warm checkout. The workspace clippy and the unit tests
run in CI; to run them before a push:

```bash
pre-commit run --hook-stage manual cargo-clippy --from-ref origin/main --to-ref HEAD
pre-commit run --hook-stage manual cargo-test --from-ref origin/main --to-ref HEAD
```

In the monorepo Meta's CI is two workflows. Only a release candidate runs
their lanes: a pull request or push that changes the version stamp
(`artifacts/schemas/version.json`, moved by the release hook) or
`ci/release-candidate` (edited to declare a head the candidate). Every other
change is carried by local validation: its push starts no run, and its pull
request starts only the root CI's jobs that run on every event, so that
`CI gate` reports; no lane runs for it. The one status check the rulesets on
`main` require of a pull request is `Builder check`
(`.github/workflows/builder-check.yml`), which checks formatting on a pull
request and compiles each product on the push to `main`. Edits confined to
Meta pages or their mirror can reuse the last verified full main build
when all intervening changes were also such edits. The root CI
(`.github/workflows/ci.yml`, planned by `scripts/ci-cargo-lanes.mjs`) runs
Meta's Rust rows: rustfmt with the root's fmt check, Clippy on every pull
request that changes Meta's crates, and on the push to main (or a release
branch) the lib, bin and integration tests and the `openai-live` and
`extension-state` feature suites; a pull request leaves those tests to the
push because `meerkat-meta` compiles the `meerkat-mob` chain. Meta CI
(`.github/workflows/meta-ci.yml`, aggregate check `Meta gate`) runs the rest
on every pull request and push of a release candidate, and on every
dispatch, that reaches Meta's paths
(`scripts/ci-changes.py --monorepo`): `meta-checks`, `test-typescript` and
lanes, of which a pull request runs only those its changed files reach:

- A Rust change runs `rust-unit-build` (the lib test harness, a part of the
  unit-test build per leg, each compiled once into a nextest archive; see
  "Unit-test modules and parts") and the `rust-unit` legs (the lib tests,
  two nextest partitions of each part, run from its archive without
  compiling),
  `rust-examples` (every example; on a pull request also
  the bin tests and the `meta-extension-state` suite), `rust-conformance`
  (the `meta-store-conformance` suite), the `rust-integration` shards (the
  integration tests, by test target name) and `rust-features-check` (the
  no-default-features check). `rust-unit-build`, `rust-unit`,
  `rust-conformance` and `rust-integration` run on pull requests only, and
  so do the voice and extension-state lanes' lib jobs: the root CI's push
  runs the same tests. Each job that compiles builds one configuration of
  `meerkat-meta`, sized for the root CI's budget (1080 s of execution on a
  pull request); the lib test harness alone compiles for longer than that
  on a hosted runner, so the unit lane's path (the build, then a leg)
  exceeds it.
- A change to the build configuration (the root's `Cargo.toml`,
  `Cargo.lock`, `rust-toolchain.toml`, `.cargo/`, and
  `crates/meerkat-meta/Cargo.toml`) runs every lane that compiles Rust.
- The voice and extension-state jobs, the Python SDK tests, the console jobs
  and the flow editor jobs compile the same crate in other configurations. A
  pull request leaves them to the push unless it changes one of their own
  inputs: code gated on the `openai-live` or `extension-state` feature, those
  features' modules and crate, the backend modules a lane drives end to end
  (the HTTP console and console aggregator, the flow editor binary, its HTTP
  surface and mobpack, the RPC gateway), the crate files a lane's tests read
  or its inputs embed (the console and flow editor bundles, contract-checked
  sources, fixtures), or their own directories (`sdk/python/`, `console/`,
  `flow-editor/`, `packages/`). `LANE_INPUTS` in `scripts/ci-changes.py`
  lists those crate files, and `scripts/test_ci_changes.py` fails on a read
  or embedded crate file it does not list. The `changes` job's log names the
  lanes a pull request left to the push.
- Docs reach no lane.

Pushes to main and release branches and dispatches run every lane, and a
release tag requires a green run for its exact commit, so every lane gates
every release. A lane a pull request left to the push reports its failures
on main, after the merge. Other branches get CI through their pull request;
dispatch the workflow on a branch for a full run without one.

Meta CI has the root CI's time limit: on a pull request the lanes' execution
path (each job's run time plus the jobs it waits for, the classification
included; runner queue excluded) may take 1080 seconds and the
push-to-terminal time without runner queue, and without the wait before the
attempt's first job was created, 1200; a push or a dispatch only
reports them. The `Meta gate` runs the root CI's own budget step. Every job
compiles Meta's crates only: Core's come from the root CI's sccache objects,
which its main push rows and Meta CI's `warm-cache` job (on a push that
reaches no Meta lane) keep current for Meta's configurations.

### Unit-test modules and parts

`meerkat-meta`'s library test binary is one compile of the whole crate with
every unit test, and its memory grows with the crate. CI therefore builds
the unit tests in parts. A test module is a `mod` whose `cfg` attribute
holds only in a test build (`#[cfg(test)]`, `#[cfg(all(test, unix))]`), and
the outermost one is the unit: what it declares belongs to it. A test
module that belongs to part N carries a part attribute under its test
attribute

```rust
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-N"))]
mod my_tests;
```

and a CI unit row builds with `--features unit-split,unit-part-N`: it
compiles part N's modules and every module that carries no part attribute,
and leaves the other parts' modules out. Plain `cargo test` and a build with
every feature compile every test, so nothing changes for a local run or for
Clippy. The test attribute stays as it is: the source checks that know
a test module by it still do.

- A new test module can start with its test attribute alone: it compiles in
  every part, and its tests run in the first part's row. The ungated modules
  have a line budget (`ungated_lines_budget` in
  `ci/meerkat-meta-unit-parts.json`). A test module that holds no test of
  its own (test support) is never assigned to a part and counts toward that
  budget.
- `python3 scripts/unit-test-parts.py apply` (from the repository root)
  writes the gates and the list together: a module that must share a part
  moves to it, and past the budget (or with `--rebalance`) it assigns the
  unassigned modules to the lightest part. `check` (run by
  `make ci-lanes-selftest`) fails when a module names a module of another
  part, when an ungated module names a gated one, when the budget is
  exceeded, when the list and the gates differ, when a line names a part
  feature where the tool reads no part attribute, or when the crate holds a
  module the tool cannot read, and says which.
- Write a part attribute only in the form above, or let `apply` write it:
  a line of its own among the attributes of an outermost test module of the
  library. In any other place the module would compile in one part and run
  in no later part's row, so `check` refuses it.
- The tool reads every `mod` of the crate, whatever attributes, comments
  and blank lines stand above it. It stops on a module it cannot read: one
  declared inside a macro or a function body, a `mod NAME;` whose file it
  does not find or that a second `mod` loads, a source file no `mod`
  reaches, a module that an inner attribute or a `cfg_attr` makes
  test-only, an inline module with `#[path]`, and a test attribute that
  shares its line with other code. Such a module would compile in every
  part and be counted nowhere. Declare a test module with a plain `mod`
  under a test attribute on a line of its own.
- The package leaves every test module file out: only a test build reads
  one, and the registry limits the size of a crate file. `[package] exclude`
  in the crate's `Cargo.toml` names them by pattern: a file called
  `tests.rs`, `*_tests.rs` or `test_*.rs`, and everything in a directory
  called `tests` or `*_tests`, at any depth under `src/`. Name a new test
  module file that way and the manifest stays as it is. `check` fails on a
  test module file that nothing in the list covers (its own file or one
  declared inside it, whatever its test attribute says beside `test`).
  `apply` then writes a line for it, and because that rewrites the
  manifest, run `make buildbuddy-lock-update` and commit `MODULE.bazel.lock`
  with it: the Bazel module lock records every manifest by its digest, and
  a push with the old lock is refused.
- `check` also fails on a source that a build reads and that the list
  leaves out, since a build of the package would not find it: a product
  module called `something_tests.rs`, or one placed in a `tests` directory.
  Rename or move it. Where the name must stay, list it in the manifest as
  `!/src/its_path.rs` after the patterns. Code outside a test module must
  not `include_str!` a file the list leaves out, and writes the path of an
  include as one string: `check` stops there on a path built with `concat!`
  or `env!`, since it cannot tell which file a build reads. The manifest
  sets no `[package] include` (Cargo would then not read `exclude`), and an
  entry of `exclude` begins and ends without white space. A test module file
  the package must hold is stated, with its reason, in `packaged_test_files`
  of `ci/meerkat-meta-unit-parts.json`.
- A module that other test modules use for helpers either shares their part
  or stays ungated. `apply` gates an ungated module to the part of the
  modules that use it; one that modules of more than one part use stays
  ungated, so that no module has to move. `apply` keeps a module in its part
  while that is consistent, so adding one does not move the others.
- The split features are for unit rows only. They are in no default set, the
  planner refuses them behind another feature or in a dependency, and no
  release workflow may name them.

#### Voice and extension-state library tests

The voice and extension-state pull request jobs each have a smaller
test harness. The split tool adds the harness feature to the gates of
matching modules and the helpers they use, recursively. Each test keeps
its numbered part. Shared tests still compile and run when they match.

| Lane | Feature set in addition to `unit-split` | Dedicated harness | Nextest filter |
| --- | --- | --- | --- |
| `voice` | `openai-live` | `unit-voice` | `test(console_voice) \| test(gateway_openai_live_registration)` |
| `extension` | `extension-state,announcement-test-faults,console-test-faults` | `unit-extension` | `test(extension_) \| test(document_mcp_child_supply)` |

`python3 -I scripts/unit-test-parts.py <lane>-eligible` checks the gates and
the lane's recorded exclusions. CI uses all three numbered parts if this check
fails or the PR changes the selector, module ownership map or inventory. An
edit to an omitted module or a local macro can generate a new test name
that a source scan would miss. The fast lane also checks the selected
names against the recorded union before running tests. A mismatch
fails the job. Both lists also require every match to be
runnable. Review any change to an ignore flag before updating evidence.

When any of those three inputs changes, each numbered job checks its own
fresh nextest list against the proposed inventory. Part 1 also owns shared
cases. A missing list or a mismatch fails the refresh even if the tests
pass. This prevents an old list from certifying a newly generated case
that the smaller harness would omit. A change to excluded source alone
can still use the numbered builds while the inventory awaits a refresh.

The numbered jobs also retain `<lane>-<GITHUB_SHA>-part<N>.json` with
their timing reports for seven days. Use `<lane>-inventory` to inspect
archived lists from the same tree and attempt. This command only confirms
an existing inventory. Use the refresh command to create a new one.
The explicitly ignored, billed voice latency probe stays outside CI.

Ordinary PRs do not start Meta CI. For a local refresh on Linux, run
`python3 -I scripts/unit-test-parts.py apply` from the repository root,
then run the command below for each affected lane. A gate change for
one harness can change the exclusions recorded for the other.

```bash
python3 -I scripts/unit-test-parts.py extension-refresh
python3 -I scripts/unit-test-parts.py voice-refresh
```

Each refresh calls nextest on the three numbered builds and on the
dedicated build. It replaces the inventory only when the fresh selections
agree and all matching tests are runnable. If a generated name is missing
from the dedicated build, put it under a matching module before
refreshing. Review the resulting diff and commit the inventory with the
change. Run the selected tests separately.

### Dependency builds for a Meerkat Core bump

Meta's CI runs from the monorepo root (`.github/workflows/meta-ci.yml`) and
builds through the root wrapper with the root CI's sccache bucket, so a
pull request that changes `Cargo.lock` takes every dependency the root CI
already compiled from that cache. The warm-dependency workflow of Meta's own
repository is retired.

## Code Style

- **Rust**: `make fmt` for formatting, `make lint` for clippy
- **Python**: Type annotations required on all public functions

Rust commands use `scripts/repo-cargo`, which defaults to repo/worktree-scoped
cache directories. Explicit `CARGO_HOME` and `CARGO_TARGET_DIR` values are
preserved for isolated build environments; `scripts/repo-cargo --print-env`
reports the selected roots and `--doctor` checks them. Keep custom roots outside
the checkout and use the same roots for validation and normal Git hooks.

## Releases: protocol v1

Repository development, CI and candidate builds use Rust `1.97.0`, pinned in
`rust-toolchain.toml` and the workflows. Floating `stable` selected Rust `1.98.1`
on hosted Linux and exceeded the query-depth limit while compiling the published
Meerkat `0.8.35` warm-revival future. The fixed toolchain keeps build inputs
reproducible without changing dependency bytes, features or recursion limits.
All required gates still run; upgrading the pin requires qualifying CI and the
complete candidate matrix together.

Container images are pinned by digest: the release build container in
`release.yml` and the Bazel platform images in
`tools/bazel/platforms/BUILD.bazel`. `renovate.json` proposes new digests for
review and never automerges them. At each release, compare Meta's pinned
container digests with Core's.

**Tag pushes validate only. They do not build or publish.** Publication requires
an explicit selection of accepted, immutable candidate artifacts. `make release`
still means a local optimized build; it is not a publication command.

Prepare the release-version/dependency changes in a PR and merge it
(`./scripts/repo-cargo release <version>` previews the version cut and changes
nothing; `--execute --no-tag --no-push` makes the release commit). Candidate
production must run from that final merged commit, not a PR head or an earlier
build. Candidate runs may start as soon as the commit is on main: their build
legs run beside the commit's `ci.yml` **push-to-main** run, and collection
waits (up to 240 minutes, since that run may start cold) until that run, and a
Meta CI run at the commit that
ran Meta's lanes, are green; a green re-run attempt counts. A red `ci.yml` run
counts too when its attestation shows every failure in rows Meta does not
depend on (Meta depends on Core's and Meta's rows; a Connect-only red row does
not hold Meta back; the root's `scripts/ci-product-evidence.mjs`, as the
release commit's first parent has it, judges it, and refuses a commit that
changes what decides that evidence). So does a run that concluded cancelled,
when it has that attestation (a row that reached its time cap leaves such a
run); an attempt cancelled before its gate wrote none and never counts.
Collection, promotion, recovery and the
published-release check re-check the bound CI run the same way, on the attempt
the candidate bound: re-running that run (as Connect's release needs a green
run at the same commit) changes nothing they read. A candidate that should use
a newer attempt is a new candidate, dispatched once that attempt counts.
A candidate whose wait runs out binds nothing; dispatch a new one once CI is
green.

The five targets form two tiers, each built and bound by its own candidate run
from the same commit. The core tier (Linux x86_64 and aarch64, macOS arm64) is
what the release waits for; the trailing tier (macOS x86_64 and Windows, the
slowest legs) is added to the published release afterwards. A release
dispatches no candidate by hand: the root's `make release-prebuild
VERSION=vX.Y.Z` (Core's release tag) dispatches both tiers of the release
commit, core then trailing, right after Core's prebuild, and refuses unless
`main`'s head carries that version. Dispatch a tier again only for a
candidate that failed or whose wait ran out, while `main`'s head is still the
release commit: from `meta/`, `make release-candidate
SOURCE_SHA=<full-merged-commit-sha> TIER=core` (or `TIER=trailing`), which
refuses when GitHub's dispatch SHA differs from `SOURCE_SHA`.

Each candidate run builds its tier's targets and all three executables, checks
Linux portability, checks every macOS binary's architecture, signs macOS
executables, and packages them once. Candidate mode never runs GitHub release or
registry publishers. Archive versions come from the pinned workspace, not the
branch name.

Each completed candidate run's summary contains a versioned JSON selection.
Save it unchanged outside the repository, for example as
`accepted-core.json` and `accepted-trailing.json`. It binds the repository, run
and attempt, tier, immutable manifest artifact ID and ZIP digest, and manifest
file hash. The attested manifest binds the exact source, version, CI evidence,
the tier's target artifact identities, its archive and inner-executable
hashes, the tree of `crates/` at the source commit (the in-tree Core the
gateways embed), and for the core tier the published-floor record when its
floor check ran. The manifest's own artifact identity is outside the manifest
to avoid a self-referential hash.

Inner members follow the producer: Unix archives contain the executable
basename, and Windows ZIPs contain exactly
`target/<exact-target>/release-meta/<exact-binary>.exe` (the `release-meta`
profile meta-release.yml builds with). These paths are derived from
the supported target/binary inventory, never chosen by the manifest. Other nested
paths, links, duplicate members, and extra files are refused.

Every archive is packed by `scripts/package-release-archive.py` and depends
on the binary's bytes, not on the build that made them. Its one time is the
release commit's committer time, which the resolver reads from the commit and
hands to the legs as `SOURCE_DATE_EPOCH`; the member has mode 0755 and owner
and group 0 with no names, and nothing of the build's clock, account or
directory is in it. A rebuilt candidate whose binaries are the same bytes
therefore has the same archives, as long as the same deflate library packs
them: the compressed bytes are that library's, the interpreter's own, and
another one (zlib-ng in place of zlib, say) can compress the same binary to
other bytes around the same member. Two attempts of one candidate run on one
runner image and share it. They still differ in each leg's
`provenance.jsonl`, which names the attempt, and in the archive of any binary
that is not itself the same bytes.

The selection has this strict shape (use the actual values emitted by the run,
not placeholders). IDs are integers; digests are 64 lowercase hex characters:

```json
{
  "schema_version": 4,
  "kind": "accepted-candidate",
  "repository": "lukacf/meerkat",
  "run_id": 123,
  "run_attempt": 1,
  "tier": "core",
  "manifest_artifact": {
    "id": 456,
    "digest": "<artifact ZIP SHA-256>",
    "manifest_sha256": "<candidate-manifest.json SHA-256>"
  }
}
```

Promotion accepts only the core selection. It publishes the core archives with
`index.json` and `checksums.sha256` listing them, the receipt, manifest and
provenance, then the registries. Add the trailing tier to the published release
with its selection; this is add-only, bound to the published core receipt and
the same tag and source, and refuses any existing file with different bytes:

```bash
make release-assets-recover RELEASE_TAG=meta-vX.Y.Z ARTIFACT_SELECTION=accepted-trailing.json
```

It adds the trailing archives, `index-trailing.json`,
`checksums-trailing.sha256`, `candidate-selection-trailing.json`,
`candidate-manifest-trailing.json` and its provenance. Verification and
registry retry require the core tier only. Schema 1 selections and releases (up
to v0.9.1) bind all five targets in one candidate and keep verifying as before.

Give consumers the selected artifacts and hashes for acceptance. Acceptance is
external to this workflow; the workflow does not claim to have performed consumer
tests. If the source, run, attempt, archives, or signed executable bytes change,
obtain a new candidate selection and repeat acceptance.

After acceptance, the release owner creates `meta-vX.Y.Z` on the **same merged source
SHA**. Its automatic workflow validates the tag and exact-main CI only. The owner
then explicitly promotes the accepted selection:

```bash
make release-promote RELEASE_TAG=meta-vX.Y.Z \
  ARTIFACT_SELECTION=/absolute/path/accepted-candidate.json

# Asset-only promotion (no registries):
make release-promote RELEASE_TAG=meta-vX.Y.Z \
  ARTIFACT_SELECTION=/absolute/path/accepted-candidate.json \
  PUBLISH_RELEASE_PACKAGES=false

# Verify the selected candidate and exercise package dry-runs; publish nothing:
make release-promote RELEASE_TAG=meta-vX.Y.Z \
  ARTIFACT_SELECTION=/absolute/path/accepted-candidate.json \
  REGISTRY_DRY_RUN=true
```

`TIER` is for `release-candidate` only. `release-promote`,
`release-assets-recover` and `release-registry-retry` take the tier from the
selection (or the published release) and refuse `TIER` with "TIER is only valid
for candidate". Leave it off, and unset it if your shell still exports it from
the candidate step: make reads `TIER` from the environment too.

A promotion can add the trailing tier itself, so that no second dispatch is
needed when the trailing candidate ends shortly after the core one. Name the
trailing candidate's run, and its attempt when it is not the first:

```bash
make release-promote RELEASE_TAG=meta-vX.Y.Z \
  ARTIFACT_SELECTION=/absolute/path/accepted-candidate.json \
  TRAILING_CANDIDATE_RUN=<run id of the trailing candidate> \
  TRAILING_CANDIDATE_ATTEMPT=<attempt; 1 when left out>
```

Once the core tier is public, the job `add_trailing_tier` reads that attempt
for at most 20 minutes, every 30 seconds, until it has completed
successfully. It then forms the selection that attempt printed (the id, ZIP
digest and manifest hash of its manifest artifact, all read from the run),
forming it again for at most 10 minutes when GitHub fails transiently
meanwhile, and adds the tier by the same add-only recovery as
`release-assets-recover`, with every check of that recovery. What authorizes
the trailing bytes here
is the run and attempt you named and the manifest's attestation by that
attempt, not a selection file you saved: name them only if you would have
accepted that selection. Only the named attempt is read. If the run is
re-run after the dispatch, the newer attempt is never read and its bytes are
never added: a named attempt that had failed adds nothing, and one whose
artifacts the re-run removed adds nothing. No other job waits for this one
and it never fails the run. If the candidate is late, did not succeed, or is
not this release's trailing candidate, the job's warning and summary name
the run and attempt it read, the time it gave up and why, and the tier is
added as before with `release-assets-recover` and the trailing selection.
While the job runs, the promotion's run is not over and holds the tag's
release group: a recovery or a registry retry dispatched for the tag
meanwhile starts once that run has ended, and GitHub keeps only the latest
such dispatch waiting.
`TRAILING_CANDIDATE_RUN` is refused by every other target, and a
`REGISTRY_DRY_RUN=true` promotion skips the job.

Promotion verifies the original signed provenance, including the certificate's
source digest and workflow identity, run/attempt, artifact ZIP digests, archive
hashes, and every inner executable hash. It also fetches Core's tag of the
version the workspace pins (`v<Core>`) and refuses a candidate whose bound
`crates/` tree differs from that tag's, so a candidate may build before Core's
tag exists but never publishes unreleased Core; promotion then publishes
nothing until Meta's published-floor check against crates.io Core succeeded.
A core candidate dispatched once Core's crates are already on crates.io (a
Meta-only release, or a candidate after Core's publication) runs that floor
check itself and binds its record in the manifest; the promotion reuses the
record instead of building again only while everything it binds still holds
(the declared Core version, each Core crate's index checksum with none
yanked, the re-resolved lock, the Meta crates' packaged bytes and the
toolchain), and builds otherwise.
It copies the original archives, index, and checksums without rebuilding,
signing, stripping, or recompressing anything.
A tag mismatch, missing/expired artifact, changed attempt, or failed verification
refuses publication; there is no fallback build. Do not rerun an accepted
candidate's jobs and assume the old selection still applies.

Real publication proceeds in order: verified public binary assets, Python and
TypeScript packages, the Rust crates (`meta-extension-state`, then
`meerkat-meta`), then exact registry readback. If an SDK registry upload
fails, the crates still publish, but the readback then fails the run while any
registry lacks the exact version. Releases do not publish
documentation: the `Publish docs` workflow asks the docs site to mirror `docs/`
on every push to `main` that touches `docs/`.
New releases retain the original candidate manifest, selection, and provenance
proofs of each tier. The core tier's flat `index.json` and `checksums.sha256`
list only the Linux x86_64 and aarch64 and macOS arm64 archives; the trailing
tier, which may arrive later, adds `index-trailing.json` and
`checksums-trailing.sha256` for the macOS x86_64 and Windows archives. Releases
up to v0.9.1 keep one `index.json` and `checksums.sha256` for all five targets.

Only the candidate manifest's attestation implies green exact-main CI: the
build legs run beside CI and attest their archives whatever CI concludes, and
collection, which attests the manifest, waits for green CI and binds nothing
without it.

### Recovery without replacing published bytes

```bash
# Registry-only retry against an explicit existing tag:
make release-registry-retry RELEASE_TAG=meta-vX.Y.Z

# Registry-only dry-run; no GitHub asset mutation:
make release-registry-retry RELEASE_TAG=meta-vX.Y.Z REGISTRY_DRY_RUN=true

# Add explicitly selected missing ORIGINAL assets to an existing release:
make release-assets-recover RELEASE_TAG=meta-vX.Y.Z \
  ARTIFACT_SELECTION=/absolute/path/original-artifacts.json
```

Registry retries read back the complete published asset set and never invoke the
GitHub asset publisher. Complete candidate-era releases retain sufficient public
proof for registry retries after Actions artifact expiry. Legacy releases are not
retroactively assigned candidate receipts.

Asset recovery accepts the original accepted-candidate selection, or a versioned
`original-assets` selection for a legacy release. Legacy selections explicitly
name the source/version, original run/attempt and artifact IDs/ZIP digests, and
missing archive names with outer/inner hashes. Their signed source provenance must
match the existing tag and original release index/checksums. This is not permission
to create a release or rebuild a historical binary.

Legacy ZIPs may omit a retained provenance bundle. Only that legacy recovery path
can retrieve the original signed attestation from GitHub instead. An invalid
retained bundle does not trigger fallback, and accepted candidates always require
their retained original bundles.

The legacy selection uses the following shape. `metadata` hashes identify the
existing release metadata; `artifacts` identifies original Actions ZIPs, not
GitHub release asset IDs. List only the archives explicitly authorized for
addition, even when the original ZIP also contains sibling binaries:

```json
{
  "schema_version": 1,
  "kind": "original-assets",
  "repository": "lukacf/meerkat-meta",
  "source_sha": "<full tagged source SHA>",
  "version": "0.8.31",
  "tag": "v0.8.31",
  "run_id": 123,
  "run_attempt": 1,
  "metadata": {
    "index.json": "<original SHA-256>",
    "checksums.sha256": "<original SHA-256>"
  },
  "artifacts": [{
    "id": 456,
    "name": "<original Actions artifact name>",
    "digest": "<original artifact ZIP SHA-256>",
    "target": "x86_64-pc-windows-msvc",
    "archives": [{
      "name": "meta-rpc-gateway-0.8.31-x86_64-pc-windows-msvc.zip",
      "target": "x86_64-pc-windows-msvc",
      "binary": "rpc_gateway",
      "size": 1234,
      "sha256": "<original archive SHA-256>",
      "inner": {
        "name": "target/x86_64-pc-windows-msvc/release/rpc_gateway.exe",
        "size": 5678,
        "sha256": "<original executable SHA-256>"
      }
    }]
  }]
}
```

Uploads are add-only: a matching existing file is a no-op; any conflicting hash
refuses before writes. Never delete or replace published assets, including the
existing `v0.8.31` Windows archives. Missing originals, absent original provenance,
or missing legacy index/checksums with no original-byte source require explicit
operator intervention, not regeneration. A partial draft with no matching
selection receipt similarly requires explicit owner cleanup.

After creating a new draft, the publisher allows up to 30 successful list reads
for GitHub's draft visibility to settle. It never repeats creation or retries
API errors. If visibility still fails, the empty unbound draft is retained for
explicit owner cleanup; the tag and accepted candidate bytes remain unchanged.

All supported recovery runs use the current workflow on `main`, with the old tag
as an explicit input. **Do not rerun historical release jobs or re-push old tags.**
GitHub reruns historical workflow code; the new safeguards cannot rewrite those
old snapshots.

### Dispatch modes and publication booleans

The workflow's safe default mode is `existing`. `release_tag` by itself no longer
builds or publishes assets. `P` means `publish_release_packages`, and `D` means
`registry_dry_run`. Any required-field/schema/source validation failure refuses.

| Event / mode | Inputs | Result |
|---|---|---|
| Tag push | All dispatch inputs ignored | Validation only; no binary/package builds or publication |
| `candidate` | Exact source; P=false, D=false | Candidate build only |
| `candidate` | P=true or D=true | Refuse contradictory publication inputs |
| `promote` | Tag + selection; P=false, D=false | Publish original assets only |
| `promote` | Tag + selection; P=true, D=false | Assets, then registries |
| `promote` | Tag + selection; P=false, D=true | Candidate verification only |
| `promote` | Tag + selection; P=true, D=true | Candidate verification + package dry-runs; no publication |
| `existing` | Tag; P=true, D=false | Registry retry after public asset verification |
| `existing` | Tag; P=true, D=true | Tagged package dry-runs only |
| `existing` | P=false, either D | Validation only |
| `existing` | No tag; P=true, D=true | Pure package dry-run; the only exact-main CI exemption |
| `existing` | No tag; P=true, D=false | Refuse untagged publication |
| `assets` | Existing release/tag + original selection; P=false, D=false | Add selected missing original assets only |
| `assets` | P=true or D=true | Refuse ambiguous recovery inputs |

Facade commands use the owner's `gh` authentication, with `GH_TOKEN` and
`GITHUB_API_TOKEN` removed from the local dispatch subprocess environment. Workflow
jobs use their scoped GitHub token. No facade command creates a tag or selects a
candidate by "latest successful" run.

## License

By contributing, you agree that your contributions will be dual-licensed
under the MIT and Apache 2.0 licenses.
