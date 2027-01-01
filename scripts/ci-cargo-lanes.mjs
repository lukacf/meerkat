#!/usr/bin/env node
// Changed-path classifier for the GitHub-hosted Cargo PR CI (ci.yml).
//
// Reads the changed paths of a push or pull request and emits the lane plan:
// which workspace packages get a clippy lane and a unit lane, how they are
// packed into parallel shards, the reverse-dependency closure for the
// closure-check lane, and the boolean flags for the conditional lanes.
//
// The plan fails closed. Any path that can change what Cargo compiles
// (Rust sources, manifests, the lock, Cargo/nextest configuration, the
// toolchain pin, the build wrapper scripts, this classifier, or ci.yml)
// yields at least one clippy and one unit lane. A Rust-relevant path that
// cannot be attributed to one workspace package, or a diff whose base cannot
// be established, escalates to the whole workspace instead of to nothing.
// The old `changed-paths` BuildBuddy mode reported unrun lanes as passed for
// three weeks; this script exits non-zero rather than emit an empty plan for
// a build-relevant change.
//
// usage:
//   ci-cargo-lanes.mjs [--base <rev> --head <rev>] [--max-shards N]
//                      [--workspace-shards N] [--closure-test-rows N]
//                      [--lib-row-runner LABEL]
//                      [--event pull_request|push|workflow_dispatch]
//                      [--candidate-only]
//                      [--base-lock FILE] [--base-tree DIR]
//                      [--reuse-release-evidence <commit>:<run id>:<attempt>]
//                      [--format json|github] [--] [changed-path ...]
//   ci-cargo-lanes.mjs --paths-from-stdin [...]
//
// Without explicit paths, --base/--head, or stdin, the plan is the whole
// workspace (no diff base means no evidence of what did not change).
//
// Pull request versus push. --event pull_request plans what a pull request
// runs; any other event (the default) plans the push lanes, which are the
// whole set. Every Rust-relevant pull request still lints and type-checks its
// changed packages (Clippy), runs their unit tests outside the meerkat-mob
// compile chain and the integration suites that do not compile meerkat-mob,
// and runs the ratchets, the TLC audits, the Bazel graph check and the web
// lanes whose own inputs changed. A pull request leaves to the push (to
// `main` or a `release/**` branch, whose CI must be green before a release
// tag) every lane that needs the meerkat-mob chain or a reverse-dependency
// sweep: the closure-tests rows, the closure check, the feature-combination
// checks, the integration suites whose package compiles meerkat-mob, the
// governed JSONL and confinement-positive lanes (unless it touches their own
// inputs, GUARD_LANE_INPUTS, or changes their definition,
// GUARD_LANE_DEFINITIONS, or its diff is unknown), the feature suites marked
// `pullRequest: false`, the test targets of the mob-chain packages (their
// pull-request Clippy lints lib and bin targets only; their tests run on
// main), the whole Clippy of the chain heads in MOB_CHAIN_CLIPPY_HEADS when
// the change invalidates meerkat-mob's build (always in workspace mode), and
// the browser example and WASM timer lanes that only the reverse-dependency
// closure selected (wasm-check runs for every crate the wasm build compiles).
// On 4-vCPU hosted runners each of those needs 9-30 minutes
// (meerkat-mob alone compiles for 5-11 minutes whenever it misses the cache),
// so no pull request fits the 20-minute cap from the start of the pre-push
// hook to a green CI gate with them. The plan lists what a pull request left
// to the push (deferred_to_push), and the push plan runs all of it.
// The workspace rustdoc (`doc --no-deps` with rustdoc's lints denied, over
// Core's members and the products' packages the change reaches) is left to
// the push the same way: it documents meerkat-mob and every crate built on it.
//
// Release candidates. With --candidate-only (ci.yml's change classification
// passes it) a pull request whose diff is known and holds neither file of
// RELEASE_CANDIDATE_PATHS is planned as a change of nothing: no lane, the
// reason says so, and `candidate` is false. The jobs that run on every event
// still run. Generation ratchets uses the original diff for advisory checks
// only. The CI gate reports on every pull request (it is not a
// required check: the required context is `Builder check`). A candidate's
// pull request, a pull request whose diff is unknown and every other event
// are planned as without the flag.
//
// A push runs no unit lane of its own: the rows a pull request's unit lane
// would run (the same shards, so the same `-p` sets, because Cargo unifies
// features across the packages of one run, and the same feature suites)
// run verbatim in the main unit lane, with the rest of the workspace packed
// around them (unit_rows_on_main). Both lanes run the same nextest command.
//
// Reader rows. Some tests read repository files that belong to no crate
// (scripts/ci-non-rust-readers.json, kept complete by its guard): docs/,
// .claude/skills/, CHANGELOG.md, specs/, fixtures. A change to such a file
// alone selects no package, so the plan adds the exact targets that read
// it (reader_rows, run in the integration lane): `-p` the reader with the
// inventory's features, its lib, bin, test or example target (the lib and
// bins for a reader in library, binary or build-script code, whose test
// targets are the push's closure-tests rows', as they are for a pull
// request's code change; the nested-Cargo canaries run only there too) and
// a filter on the tests the inventory names. A library row of a package
// whose library test binary compiles in parts (UNIT_SPLIT_PACKAGES) builds
// the parts that hold its tests, with the split and part features, never
// the whole binary; a row that cannot be placed keeps it and is named
// (reader_whole_library). A pull request plans them
// where no other lane of its plan runs them, except the readers that
// compile meerkat-mob (left to the push and named) and the readers keyed
// only by the whole checkout (live audits that every path selects, left
// to the push). A push runs its readers' test targets in the closure-tests
// rows, which build each package with the features a whole-workspace build
// resolves, and every package's lib and bins in the main unit lane; a test
// target that needs other features (Cargo drops a target whose required
// features are off) gets a reader row with them, and a push without a main
// unit lane (no Rust-relevant path) gets reader rows for the lib, bin and
// example targets. A reader that needs a live-provider feature
// (LIVE_ONLY_FEATURES) runs in no CI lane: the plan names it
// (reader_not_run) instead of planning or deferring it. So does a reader
// of a test target whose named tests are all #[ignore]d: nextest skips an
// ignored test and no lane passes a run-ignored setting for a reader row,
// so the row would select nothing. The plan names it with the attributes'
// reasons (reader_ignored) and plans, defers and leaves to the push no row
// for it. A reader that names no test (its whole target) is not judged.
// Documentation
// inside a crate directory is no build input, except documentation the
// crate compiles in (include_str!/include_bytes! in library, binary or
// build-script code, which the inventory lists): that selects the crate
// like its code.
//
// Long rows first. The rows of the Clippy, main unit, closure-tests and
// feature-check lanes take 1-50 minutes on hosted runners, and a
// whole-workspace push makes about 170 jobs ready within minutes for an
// account-wide pool of about 40 runners, which take queued jobs in no
// reliable order: a long row picked late set the run's wall time. Each of
// those lanes is planned in two waves (waves): the rows that took
// WAVE_FIRST_SECONDS or more on a green run, or were never measured, start
// right after this classification. On pushes and dispatches the rest wait
// for ci.yml's stagger job. Pull requests skip the wait entirely. The
// closure check's product parts (closure_check_rows), each a job of its
// own, start with the first wave too. The measurements are ROW_DURATIONS
// (--row-durations), regenerated from green runs with
// scripts/ci-row-durations.mjs; a stale entry only moves a row between
// waves, never out of the plan. A row is measured under its rowKey, its name
// without the member count of a packed row, so a repack that moves line
// counts keeps the row's measurement while its anchor stays the same.
//
// Cargo.lock. A lock change that is the only global path is scoped: the
// package entries the diff adds, removes or changes (version, source,
// checksum or dependency list) are walked up the head lock's own dependency
// lists (every feature, every target, the members' dev dependencies: wider
// than any one build), and the workspace members that reach one of them
// become the changed packages. A header change, a change to any other lock
// table, a dependency the lock cannot resolve, an unreadable or unparseable
// lock, or a diff with no changed entry fails closed into the whole
// workspace. The scope narrows push plans as well as pull requests, and the
// lock does not record one effect: Cargo's feature unification. A changed
// entry can turn on a feature of a dependency whose own entry is unchanged;
// in a build that unifies features across members (a `--workspace` build,
// such as the hook-parity rows below) that changes the dependency for every
// member, members that reach no changed entry included. Those members are
// not replanned; nightly's whole-workspace lanes test them. Measured on
// this lock, one external entry's change reaches 1
// to 52 of the 53 members. --base-lock names the base lock file for an
// explicit path list (self-tests); with --base/--head the base side is read
// from the base revision.
//
// Shards are packed by an estimated lane cost, not by crate count: a crate's
// Rust line count (its lib-test binary compiles every inline test) plus a
// term per workspace crate in its build closure (each top-level crate's
// test binary links the whole graph; the cold hosted-runner shards that
// bundled several such crates ran 18-25 minutes while the line-count
// balanced shards of leaf crates ran 7-9). --max-shards bounds a
// changed-package plan, --workspace-shards a whole-workspace plan.
//
// Budget model. A pull-request lane models at
//   minutes = 1 + (lines + 8000 * build_closure) / 35000
// The constants came from earlier hosted 4-vCPU runs. Those historical source
// sizes and recursive closures do not calibrate today's build-closure input;
// current estimates require comparison with hosted results. On d1dda1482 the
// runtime unit lane models 15.1 minutes, not a measured completion guarantee.
// The pull-request unit plan must stay under PR_UNIT_BUDGET_MINUTES, a
// surrogate packing cap and not a measured timing. It is 21, since the
// runtime lane models 20.1 minutes on the 0.9.11 release line (18.3 at
// 8ef2d8b939, when the cap became 20, and 17.1 when it became 18). Measured,
// the runtime lane alone took 790 and 839 s on the green
// release pull-request runs 40055499505 and 40073579948, about 0.78 of its
// modelled time at a model of about 18 minutes; earlier pull-request runs
// took 359-715 s (39337274765, 39360046041, 39388235216 and 39394366439).
// At that ratio a 19.5-minute lane (runtime+3 at 8ef2d8b939) projected to
// about 915-945 s of execution path, under the gate's 1080 s. The ratio did
// not hold for runtime: on pull request run 40399556131 its lane alone took
// 1114 and 1173 s at a model of 18.3 minutes (a ratio of 1.01-1.07),
// 448-488 s of it running tests the model does not count, and its execution
// path reached 1146 and 1207 s. Runtime's lane therefore runs as two hash
// partitions (PARTITIONED_UNIT_PACKAGES below). Every partition's row builds
// the whole crate, so each row models the lane's whole build, and another
// partition would not lower it. A partitioned lane therefore has a model
// cap of its own (`budgetMinutes` in PARTITIONED_UNIT_PACKAGES, beside the
// hosted row times it rests on), and PR_UNIT_BUDGET_MINUTES stays the cap
// of every other row and the packing threshold: with a cap of 21.2 or more
// a whole-workspace pull request packs Core's rows otherwise, its meerkat+5
// row then modelling 21.2 (18.9 at 21), and a row of that name took 1144 s
// on pull request run 45867331773, the execution path (1195 s) the gate
// failed that run on. The caps sit above
// the gate's 18-minute execution budget because they are model thresholds;
// the gate itself is unchanged.
// The enforced limits are the CI gate's: 1080 s of lane execution and 1200 s
// push-to-terminal, runner queue excluded (CI_MAX_EXEC_SECONDS and
// CI_MAX_TERMINAL_SECONDS in ci.yml); ordinary hosted runs supply the
// measured timing.
// Every unit lane that ever exceeded the push-to-terminal budget of its time
// (1200 s, since replaced by the gates above) compiled meerkat-mob's 442k
// lines: mob's own lane, and the lanes of crates
// that depend on mob and rebuild it under their own feature unification
// (rkat, rpc, rest, mcp-server, mob-mcp, mob-pack, ...). Those
// crates' unit tests therefore run on the push-to-main run (no budget) and
// on nightly; the chain is computed from cargo metadata, not listed here.
// The pull-request unit lane runs none of them. Clippy of a changed crate
// always runs in the pull request; for a mob-chain crate it lints the lib and
// bin targets there (run 38859112297: `--all-targets` of meerkat-mob took
// 1226 s, its 54 test targets and lib test most of it) and every target on
// the push.
//
// Hook-parity rows. The deterministic workspace lanes of
// scripts/pre-push-unit.sh (the whole workspace's lib and tests/*.rs
// binaries, HeadCanonical and e2e-fast) ran in the pre-push hook before
// every push; the hook now runs them only on demand (its `cargo-test` hook is
// in the manual stage), and the push runs that coverage as required rows
// (closure_test_rows, the closure-tests job) for the test scope: the
// reverse-dependency closure of the changed packages, every member when a
// global input changed. A pull request runs none of them (deferred_to_push).
// Every Core row but HeadCanonical
// selects Core's whole workspace (`--workspace` and an `--exclude` for every
// other product's package: the hook's own selection, from
// scripts/core-workspace-args.mjs) and names only its targets, so Cargo
// resolves every crate's features exactly as the hook's single build does
// and builds only those targets' graphs: the row compiles the hook's own
// units (cargo's unit graph: identical for `--workspace --test ...` and
// `--workspace --lib`; a package-scoped row compiled 31-39 dependency units
// with fewer features). A product's test binaries are out of the hook: their
// rows select exactly that product's packages (`-p` each), the product's own
// workspace resolution, and the coverage check credits them only there. The
// rows are
//   lib        one Core `--workspace --lib` row: it builds every Core
//              member's lib test (nothing narrower keeps the resolution) and
//              runs the scope's through a package() filter. Only with
//              --lib-row-runner, on that runner: a hosted 4-vCPU runner
//              needs about 64 min to build it (nightly's workspace unit
//              lane: 4940 s, 1071 s of it running the tests). Without one
//              the plan leaves the lane script's kind(lib) lane
//              (hook_retained_lanes): every member's lib tests run in the
//              push-to-main unit lanes (package-scoped features) and under
//              the workspace feature set in nightly's workspace unit lane
//              (`make test-unit`).
//   tests      every tests/*.rs target name the hook built, with every
//              member's target of that name, `--test NAME` by name, with
//              the hook's fast selection (ci-integration), split by
//              CLOSURE_TESTS_PER_ROW names
//   HeadCanonical and e2e-fast, from the hook's own lane commands
// Each row lists and runs one shared selection, and checks that nextest
// selects exactly the binaries the plan names before it runs.
// scripts/ci-hook-coverage.mjs reads the lanes from the lane script
// and the executing step from ci.yml, credits only whole-workspace rows (and
// HeadCanonical's own command), and the plan fails when any lane binary in
// scope has no row and is not a lib binary of a lane the plan leaves to the
// main and nightly unit lanes. A pull-request plan is checked the same way,
// against the rows its push runs.
// The test scope also holds the readers of changed non-Rust inputs
// (scripts/ci-non-rust-readers.json, kept complete by its guard): a test
// that reads docs/, specs/, sdks/, a fixture outside its crate or the whole
// checkout ran in the hook on every push, so a change to what it reads
// selects its package's rows, Rust change or not. Readers join the scope
// themselves; their dependents do not read the file.
//
// Release projections. A cargo-release version bump changes every crate's
// version, so the whole workspace is planned and every compile misses the
// cache: v0.9.1's main run took about 60 minutes plus a re-run. When the
// commit's diff from its first parent is only the forward patch projection
// scripts/release-hook.sh writes (scripts/release-projection-only.mjs, the
// pre-push hook's own fail-closed classifier) and the parent has a completed,
// successful, workspace-mode exact-main CI run (scripts/ci-release-evidence.mjs
// finds it from the parent's own copy; the change classification passes it as
// --reuse-release-evidence), the plan is mode "release-projection": no
// Clippy, unit, check, feature, wasm, SDK-suite or example lane, because the
// parent's run executed them over the whole workspace. What a projection can
// break still runs: format + governance (version parity, Cargo.lock and
// example lock consistency, MODULE.bazel.lock recorded inputs, release
// packaging and configuration, docs-check, the semver self-test, these
// classifier self-tests), the generation ratchets forced on (schema, SDK
// codegen and wrapper freshness: the schema emitter compiles meerkat-contracts
// at the new version), the Bazel graph check (BUILD files and the module lock
// changed), and the readers of the changed files: the hook-parity rows of
// every package scripts/ci-non-rust-readers.json names for them and the
// integration suites their paths select, exactly as an ordinary plan would
// run them, plus a unit row (`--lib --bins`) for each reader package and for
// meerkat-contracts, which owns ContractVersion::CURRENT: an ordinary plan
// leaves lib tests to the push-to-main unit lanes, which a projection does
// not run (it reuses the parent's run). The SDK and example suites are reused; what a
// version bump can break in them is a test or source that pins a version,
// and the evidence finder refuses reuse when anything outside the
// projection pins the old or new version (scripts/release-version-pins.mjs).
// No workspace compile check is planned: the bump changes no Rust
// source and no dependency selection, only version strings
// (CARGO_PKG_VERSION, ContractVersion::CURRENT), which version parity proves
// agree. The CI gate re-verifies the evidence before it passes and records it
// in the exact-tree attestation, and the release workflow's require_ci_green
// verifies it again. Without evidence, or for any other diff, the plan is the
// ordinary one.
//
// A commit whose message (or whose merged branch head's message) carries the
// trailer `CI-Plan: workspace` is planned as the whole workspace, whatever it
// changed: the explicit way to give a release's parent the workspace-mode
// evidence a release projection reuses. It only ever adds lanes.

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, statSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import {
  HOOK_SCRIPT,
  binaryId,
  checkHookCoverage,
  excludedTestsFilter,
  hookModel,
  laneSelections,
  parseFilter,
  profileFilter,
} from "./ci-hook-coverage.mjs";
import { loadNonRustReaders, readerPackagesFor, readerSelectionsFor, WHOLE_CHECKOUT } from "./ci-non-rust-readers.mjs";
import {
  CORE,
  PRODUCTS_PATH,
  defaultMembersProblem,
  loadProducts,
  productOfPath,
  productRootPrefixes,
  testFeaturesOf,
} from "./ci-products.mjs";
import {
  REUSE_CLASSIFIER,
  RELEASE_PROJECTION_MODE,
  attestationArtifactName,
  parseEvidenceArgument,
  releaseProjectionBase,
} from "./ci-release-evidence.mjs";
import {
  normalizePath,
  packageDir,
  packageDirs,
  packageForFile,
  packagesForFile,
  readMetadata,
  root,
  selectorCacheDir,
  testSourcePaths,
  workspacePackages,
} from "./rust-test-selector.mjs";

const NULL_SHA = "0000000000000000000000000000000000000000";
// Cost model constants (see the header comment).
const LINK_COST_PER_DEP = 8000;
const COST_UNITS_PER_MINUTE = 35000;
const LANE_SETUP_MINUTES = 1;
export const PR_UNIT_BUDGET_MINUTES = 21;
// Packages whose unit tests run long get a unit lane of their own, so their
// test time does not stack on other crates' builds; the line-and-closure
// model counts only the build. xtask's lib and bin tests (the governance
// audits over the live workspace) ran 298-441 s on runs 38859112297 and
// 38931641220, and the pull-request lane that packed xtask with three other
// crates took 933 s, 488 s of it building. The lane counts toward the
// plan's shard cap.
export const UNIT_SOLO_PACKAGES = ["xtask"];
// Packages whose unit lane of their own runs as `partitions` rows: each row
// builds what the one row would (the same `-p` set and targets) and runs one
// `--partition hash:k/n` share of its tests, so the rows together run every
// test once and the CI gate times each row as a lane. For these the test
// run, which the model does not count, put the lane over the gate's 1080 s:
// meerkat-runtime's lane alone took 1114 and 1173 s on pull request run
// 40399556131 (625-649 s of compile, then 2747 tests in 448-488 s), and
// 938 s on run 40354257839 before that change. Its test run waits on the
// five SQLite batch-bound rows of about 215 s each (.config/nextest.toml),
// which four test threads run in two rounds. A hash partition is fixed by
// the test name: of the five, two partitions take two and three, three
// partitions would put four in one. Every row compiles the crate itself: an
// ARCHIVED_UNIT_LANES archive builds it once, but runs on the push only and
// would add a second job's setup and an artifact transfer to the path. The
// lane counts once toward the plan's shard cap.
// `budgetMinutes` is the lane's own model cap, in place of
// PR_UNIT_BUDGET_MINUTES: its rows are never packed, each models the whole
// crate's build, and what bounds a row is the gate's 1080 s of execution
// path (the change classification plus the row). Measured on 24 rows of 12
// hosted runs of 2026-11-26 and 27 (pull requests 45860474734, 45867331773,
// 45928707258, 45967270975, 45987314961, 45990870692 and 46058072983;
// pushes 45999560148, 46006162682, 46041534647, 46069266100 and
// 46079049849), every one at 544,793 or 544,812 lines, a model of 20.9: on
// eleven of the runs a row took 404-825 s (build 231-389 s, 176-316 s of it
// meerkat-runtime's own compile; its share of the tests 126-381 s) after
// 42-71 s of classification, an execution path of 446-870 s. On
// 45867331773, whose critical path waited 6122 s for runners, the rows took
// 694 and 1067 s (build 484 and 647 s), paths of 745 and 1118 s, the second
// over the gate. One tree's build so varies by a factor of two between runners,
// while the model's minute (35,000 lines) stands for 11-20 s of the crate's
// own compile on the eleven: the lines the cap counts are not what moves a
// row across the gate. With a closure of 19, 24 holds up to 654,749
// lines. On 9edc9f0f942d the package had 654,742, including 58,222 in
// separate integration targets absent from both --lib builds. Charge the
// dedicated rows for the remaining 596,520 lines plus the full closure.
// PR run 52348785896 took 48 + 668/915 s and main run 52355694452 took
// 56 + 472/495 s. Runner variance still matters: PR run 52238247761
// took 29 + 818/1169 s, over the execution gate on the second row.
// When the lane models above its cap, measure the rows again
// before raising it. When the measured path has no room, split the crate's
// unit-test modules into parts built apart (UNIT_SPLIT_PACKAGES), which
// lowers each row's build; another hash partition does not.
// On run 50781230460 the packed meerkat+6 row spent 1020 s compiling
// and 258 s running 1690 tests. Build the facade separately and split its
// tests between two rows. Both rows retain the ordinary packing cap.
export const PARTITIONED_UNIT_PACKAGES = [
  { package: "meerkat-runtime", partitions: 2, budgetMinutes: 24 },
  { package: "meerkat", partitions: 2 },
];
// Packages whose unit tests never build in one row with a crate that builds
// `builds`: a packed row holding `keep` gives `builds` itself and every
// other member whose own unit build compiles `builds` (read from cargo's
// graph: the member's build closure) a row apart; the other rows stay as
// packed. `keep`'s own unit build must not compile `builds`, or the rule
// would guard nothing: the planner refuses that. The rule is on
// the graph and not on a list of names, because the packing regroups as
// line counts move: a merge that changed no planner file turned the
// pull-request row core+5 into core+3 on 2026-11-28.
// meerkat-comms' tests need meerkat-runtime, which compiled beside
// meerkat-core's unit test in the core+8 row: 14.4 GiB in two rustc
// processes; hosted runners (15 GiB) dropped that row on the 0.9.16 tree.
// meerkat-gemini's tests need it too. Measured on 2026-11-29 with four build
// jobs, each rustc under /usr/bin/time and the row's compilers summed every
// five seconds: the row core+3 (core, gemini, jobs, llm-core) held 14,211 MiB
// at once while meerkat_core's lib test (11,030 MiB) and meerkat_runtime's
// library (6,818 MiB) compiled together, on a runner of 15,983 MiB that adds
// no swap for it. Its first hosted run (pull request run 46267426034) was
// cancelled at the job's time limit, leaving no log; locally it passed in
// six minutes. With gemini in a row of its own, core's lib test compiles
// alone: 10,209 MiB in that phase. What stays in both rows is
// meerkat_machine_schema's library (9,408 to 9,605 MiB), which core's own
// tests need and which its row built before the regrouping too: 12,760 MiB
// at once in core's row and 13,266 MiB in gemini's while it compiles beside
// smaller crates.
export const UNIT_ROWS_APART = [{ keep: "meerkat-core", builds: "meerkat-runtime" }];
// Packages whose library test binary compiles in parts. A crate's lib test
// is one rustc of the whole crate with every unit test, and its memory
// follows the source it compiles. meerkat-meta (978,000 lines, 53% of them
// unit tests), measured on 2026-11-29 on the tree of f6a2f92164 with one
// build job, each rustc under /usr/bin/time: the whole lib test binary held
// 16.51 GiB (2900 s; 3.8 GiB after expansion, 7.6 after type checking, 12.8
// after borrow checking, 16.0 after monomorphization collection, code
// generation under two minutes), and the passed main push 46173421040 had
// 16.99 GiB in use on its runner of 15.61 GiB (15,983 MiB), 2.85 GiB of it
// in swap, a minute before that compile ended: a capacity warning for every
// row that builds it, whatever its features (the feature sets differ in a
// few dozen places). The test profile has no debug info to drop, one build
// job is already set, and the repository has no larger runner to name.
// In three parts each compile held 12.06, 12.14 and 12.08 GiB (2355, 2342
// and 2652 s): a part leaves out 30% of the crate, the other parts' test
// modules. What every part still compiles is the floor, about 9.9 GiB: the
// non-test half (454,000 lines) and the test modules that stay ungated
// (76,000 lines). A fourth part would save about 0.6 GiB more. The crate
// grows, and these figures with it: the unit jobs warn when a Meta row's
// memory in use passes 14 GiB; then raise `parts` here, in the list, in the
// crate's features and its lib.rs lint attribute and in Meta CI's part legs
// (meta-ci.yml), and run scripts/unit-test-parts.py apply --rebalance.
// The crate declares `split` and one `part<N>` feature per part, and a
// unit-test module of part N carries, under its `#[cfg(test)]`,
//   #[cfg(any(not(feature = "<split>"), feature = "<part>N"))]
// so a build without `split` and a build with every feature compile every
// test. Each unit row of such a package (its own row and each of its feature
// suites) becomes `parts` rows, `<row> part k of n`, that add
// `--features <split>,<part>k`: the parts together compile and run every
// unit test of that feature set, each in a smaller compile. Only the first
// part keeps the package's bin targets, so only it compiles the package's
// library a second time (for the bins); the others run `--lib` alone.
// A test module that stays ungated compiles in every part, so the first part
// runs every test it compiles and each other part runs the tests under its
// own modules (`list`, which scripts/unit-test-parts.py writes with the
// gates and checks against them): each test runs in one part.
// The features leave test modules out and add no code. The plan fails when
// one of them is in the package's default set, is forwarded by another of
// its features, or is requested by a workspace dependency, and the lanes
// self-test fails when a release workflow names one.
export const UNIT_SPLIT_PACKAGES = [
  { package: "meerkat-meta", parts: 3, split: "unit-split", part: "unit-part-", subsets: ["unit-voice", "unit-extension"], list: "ci/meerkat-meta-unit-parts.json" },
];
const HEAVY_ANCHOR = "meerkat-mob";

// Hook-parity rows (see the header). Every row runs on the hook's test-thread
// stack: scripts/pre-push-unit.sh exports 8 MiB for all of its lanes, the
// workspace floor of .cargo/config.toml and the hosts' worker stack budget,
// which every closure-row test fits in a debug build (#301).
export const HOOK_TEST_STACK = 8 * 1024 * 1024;
export const CLOSURE_TESTS_PER_ROW = 12;
// Nested-Cargo canaries: the tests .config/nextest.toml puts in this test
// group each build a fixture crate with a nested `cargo` and run one at a time
// (max-threads = 1). In run 38859112297 the three of
// meerkat::agent_builder_policy_canary took 446.6, 79.7 and 376.3 s one after
// another: 903 s of the 1760 s row that held them. Their binary leaves the
// packed rows for rows of its own: one selection, run as count partitions,
// one per canary. A count partition deals a binary's tests round-robin in name
// order, and the canaries share a name prefix, so they are adjacent and each
// lands in its own partition, on its own runner. A miscount changes only how
// the canaries spread, never what runs: the partitions together run every
// test, and the coverage check credits the binary only when every partition
// is planned.
export const CANARY_TEST_GROUP = "downstream-cargo-canary";
// Test binaries no hosted runner can judge, keyed package::test-target: their
// assertion is calibrated on real hardware, so they run outside CI (the
// owning product's local lanes and release protocol). The plan gives them no
// closure-tests row and names them, with the reason, in
// `hosted_runner_excluded`, which the hook coverage check accepts in place
// of a row.
export const HOSTED_RUNNER_EXCLUDED_BINARIES = [
  {
    binary: "meerkat-meta::idle_cpu_gate",
    reason:
      "an absolute per-30-second CPU budget calibrated on real hardware: shared hosted runners read 3-4 s " +
      "where real machines read 0.5-2 s, even scheduled alone (Meta's own CI left it out the same way; " +
      "its release-gate protocol runs it)",
  },
];
// Tests no hosted runner can run, in a binary whose other tests run: each
// needs an environment no CI lane provides, and its reason says what that is
// and that no lane runs it. Keyed by the binary (package::test-target) and
// listed by exact name, with the reason.
// The closure-tests row that holds the binary runs it without them (the
// row's `filter`, ci-hook-coverage's excludedTestsFilter), the plan names them with the reason
// in `hosted_runner_excluded_tests`, and scripts/ci-verify-row-binaries.mjs
// accepts exactly these as filtered out of their binary. A renamed or
// removed test fails that check, so the list follows the binary.
export const HOSTED_RUNNER_EXCLUDED_TESTS = [
  {
    binary: "meerkat-connect::cli_paired_host",
    reason:
      "needs CONNECT_LAZY_SERVICES_FIXTURE_PREFIX, an assembled synthetic Connect resource prefix with a " +
      "meerkat-connect built against its resource pin; no workflow of this repository assembles one, so no " +
      "CI lane runs these tests and their acceptance stays owed",
    tests: [
      "actual_cli_combined_roles_preserve_inspection_choice_and_exact_approval",
      "actual_cli_configured_browser_login_precedes_pairing_and_uses_same_native_session",
      "actual_cli_configured_managed_api_key_is_hidden_and_reaches_native_model",
      "actual_cli_default_frontend_uses_the_pinned_reviewed_setup_helper",
      "actual_cli_denied_setup_helper_review_leaves_native_realm_unmaterialized",
      "actual_cli_denied_setup_model_review_retains_only_helper_effects_and_no_input",
      "actual_cli_device_cancel_before_start_sends_no_auth_request",
      "actual_cli_device_cancel_during_interval_stops_without_polling_or_pairing",
      "actual_cli_device_cancel_during_ready_poll_joins_storage_without_pairing",
      "actual_cli_device_login_paces_polls_persists_native_account_then_reaches_pairing",
      "actual_cli_explicit_memory_pairing_can_exit_after_retained_setup_before_request",
      "actual_cli_failed_read_turn_accepts_only_explicit_followup_in_same_session",
      "actual_cli_failed_uncertain_submission_allows_only_explicit_exact_status_turn",
      "actual_cli_names_new_realm_with_existing_inventory_and_preserves_old_realm",
      "actual_cli_new_realm_invalid_name_quit_eof_and_interrupt_leave_realms_unchanged",
      "actual_cli_pairs_without_os_store_and_submits_exact_review_after_supplied_setup",
      "actual_cli_provider_callback_cancel_joins_without_pairing_or_exchange",
      "actual_cli_provider_exchange_cancel_waits_for_native_settlement_without_pairing",
      "actual_cli_provider_exchange_failure_redacts_and_never_retries",
      "actual_cli_reads_service_recipes_without_resources_in_original_session",
      "actual_cli_refuses_private_document_and_keeps_original_conversation",
      "actual_cli_secret_intent_approval_hands_entry_only_to_terminal_and_reads_host_status",
      "actual_cli_startup_cancel_joins_native_refresh_and_closes_without_input",
      "actual_cli_startup_cancel_preserves_native_refresh_failure_without_input",
    ],
  },
];
const CLOSURE_TEST_PROFILE = "ci-integration";
const CLOSURE_LIB_PROFILE = "ci-unit";
// Compile and link of one tests/*.rs binary, in cost units. Uncalibrated:
// the first hosted closure runs measure it.
const TEST_TARGET_COST = 15000;
const LIB_TARGET_KINDS = new Set(["lib", "rlib", "dylib", "cdylib", "staticlib"]);

// Feature-gated unit suites. Every unit lane builds its packages with their
// default features, so a lib or bin test behind a non-default feature ran in
// no lane at all: measured on 58023fbd, 342 lib/bin tests exist only under
// --all-features, and main CI stayed green while #1304 broke one of the
// facade's GPT Live tests. Each suite below is one more lane,
//   nextest run -p <package> --features <features> --lib --bins
// on every push to main, and in the pull request when <package> itself
// changed and is outside the meerkat-mob compile chain. Feature names are
// checked against cargo metadata, so a renamed feature fails the plan
// instead of silently dropping the suite.
//
// 22 of the facade's GPT Live tests overflow the 8 MiB test-thread stack that
// .cargo/config.toml gives every lane (debug build, measured on 82fddfc33)
// and pass at 32 MiB. Their rows, like the --all-features test lane
// (scripts/run-build-backend-lane test-all), carry that stack until the
// frames fit 8 MiB.
//
// A suite with `pullRequest: false` runs on the push only: the facade's two
// GPT Live suites compile its lib test under the realtime features, 1089 s
// and 900 s on run 38859112297 (798 s and 621 s of it building), against
// 293 s for its default-feature row, which the pull request keeps.
const GPT_LIVE_TEST_STACK = 32 * 1024 * 1024;
// The known reds of the toolkit-mobkit[native-host] suite below. Each names
// its class: a heading anchor of the crate's test-debt page, which says what
// fails, why, and the fix. The plan checks this list and the page both ways
// (checkKnownRedsDoc), so neither can name a test the other does not. The
// suite runs without them, then runs the ones that fail every time and fails
// unless every one still fails, each within a minute (the ci-known-reds
// nextest profile): a fixed test leaves the list and the page in the same
// change. An intermittent one stays out of both runs.
export const TOOLKIT_MOBKIT_TEST_DEBT = "connect/crates/toolkit-mobkit/NATIVE-HOST-TEST-DEBT.md";
const COLD_RESTORE = "cold-restore-refusals";
const STALE = "stale-expectations";
const INTERMITTENT = "intermittent-races";
const SLOW_RUNNER = "slow-runner-timeouts";
export const TOOLKIT_MOBKIT_KNOWN_REDS = [
  ["installed_host::acquisition::continuation::owner_tests::cold_source_tests::cold_setup_a_historical_custody_cannot_validate_another_run_or_submission", COLD_RESTORE],
  ["installed_host::acquisition::continuation::owner_tests::cold_source_tests::durable_owner_reopen_drains_same_pending_completion_after_source_recovery", COLD_RESTORE],
  ["private_originals::governed_submit::tests::first_input_tests::approved_fixture::custody_recovery_helper_cold_tests::cold_pending_helper_settles_retired_input_without_resubmission", COLD_RESTORE],
  ["private_originals::governed_submit::tests::first_input_tests::approved_fixture::custody_recovery_helper_cold_tests::cold_promoted_helper_restores_exact_input_and_refuses_tampered_or_legacy_bytes", COLD_RESTORE],
  ["private_originals::service_approved_input::admission_tests::cold_service_tests::cold_b_restores_actual_admission_and_phase_without_replay_or_new_issuer", COLD_RESTORE],
  ["private_originals::service_approved_input::attachment::tests::native::batch::admitted_batch_target_independence_and_settled_cold_restore_after_alpha_revoke", COLD_RESTORE],
  ["installed_host::acquisition::enrollment::tests::production_leaves_reach_actual_bound_owner_but_not_missing_native_continuation", "interaction-lineage"],
  ["installed_host::tests::direct_rust_access_is_fenced_by_owner_close_or_selection_replacement", STALE],
  ["installed_host::tests::direct_rust_original_cancellation_is_fenced_and_does_not_revoke_standing_access", STALE],
  ["installed_host::operator_setup::tests::owner_tests::captured_answer_loss_during_child_admission_prevents_native_child_write", STALE],
  ["private_originals::service_approved_input::admission_tests::live_attachment_preparation_reopens_cancelled_task_and_never_submits_b", STALE],
  ["private_originals::service_approved_input::admission_tests::cold_service_tests::cold_b_requires_complete_reserved_selection_and_retained_input", STALE],
  ["private_originals::service_approved_input::admission_tests::source_status_tests::unrelated_publication_is_readable_but_terminal_bound_association_mismatch_refuses", STALE],
  ["private_originals::service_grants::mcp::tests::application_policy_pending_record_keeps_exact_provenance_without_reissue", STALE],
  ["private_originals::service_approved_input::admission_tests::application_policy_tests::application_task_cancellation_before_issue_keeps_only_native_a", STALE],
  ["private_originals::service_approved_input::admission_tests::application_policy_tests::invalidated_application_policy_keeps_only_native_a", STALE],
  ["private_originals::service_approved_input::admission_tests::service_recovery_tests::operator_recovery_preserves_new_publication_and_other_approval_child", STALE],
  ["private_originals::service_grants::mcp::tests::whole_set_replays_without_reissue_and_matches_only_its_access_bound_source", STALE],
  ["private_originals::governed_submit::tests::first_input_tests::acquisition_approved::reviewed_original_runs_enrolled_acquisition_and_one_controller_only_helper", STALE],
  ["private_host::tests::service_parent_controls::service_result_and_retire_cannot_supply_an_authorization_answer", "decision-source-unknown-field"],
  ["installed_host::acquisition::continuation::owner_tests::cold_source_tests::custody_recovery_wake_tests::terminal_census_wakes_existing_completion_after_native_source_restore", INTERMITTENT, { intermittent: true }],
  ["private_originals::service_approved_input::attachment::tests::native::actual_public_attachment_loads_catalog_calls_mapped_read_and_completes_exact_b_once_with_cancellation", INTERMITTENT, { intermittent: true }],
  ["private_originals::governed_submit::tests::first_input_tests::helper_entry_native::fresh_helper_reset_catalog_calls_require_explicit_successor_parent", INTERMITTENT, { intermittent: true }],
  ["private_originals::setup_workflow::launch::context_transfer::metadata::worker_stdio::actual_stdio_ready_runs_retained_metadata_page_and_joins_shutdown", SLOW_RUNNER, { intermittent: true }],
].map(([test, anchor, flags]) => ({ test, anchor, intermittent: flags?.intermittent === true }));

// The known reds of the connect[console] suite below, under the same rules:
// each names its class on meerkat-connect's console test-debt page, which the
// plan checks against this list both ways. They fail in some runs only, so
// the row excludes them without requiring them to fail.
export const CONNECT_CONSOLE_TEST_DEBT = "connect/crates/meerkat-connect/CONSOLE-TEST-DEBT.md";
const SETUP_CONTENTION = "setup-contention";
const CONSENT_LEASE_HELD = "consent-lease-held";
export const CONNECT_CONSOLE_KNOWN_REDS = [
  ["resources::shared_setup::native_case::two_sdk_children_share_one_preparation_and_cancel_independently", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::observe_controls::owner_change_at_a_finds_helper_observation_is_waited_out_and_observed_again", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::two_sdk_originals_admit_one_fresh_dedicated_planning_input", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::console_consent_case::installed_console_consent_rechecks_human_login_and_selected_policy", CONSENT_LEASE_HELD, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::console_consent_case::entered_operation::registered_r2_find_enters_once_per_call_and_commits_real_context_graphs", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::context_delivery_tests::closed_workflow_refuses_context_replay_after_automatic_admission", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::context_delivery_tests::committed_waiter_context_is_delivered_automatically_once_and_survives_departure", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::context_transfer_tests::sdk_completed_context_survives_a_departure_and_refuses_closed_recipient", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::planning_admission::context_transfer_tests::sdk_completed_context_validates_mutable_payload_without_replaying_find", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::a_fresh_install_pending_at_its_members_cancel_keeps_its_proofs", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::owner_change_at_the_check_after_the_join_is_waited_out_once", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::owner_change_at_the_check_after_the_release_is_waited_out_once", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::owner_change_at_the_install_check_is_refused_certified_and_installed_fresh", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::owner_change_outlasting_the_check_after_the_join_ends_typed_without_replay", SETUP_CONTENTION, { intermittent: true }],
  ["resources::shared_setup::native_case::post_effect_controls::owner_change_outlasting_the_install_reservation_is_refused_certified_and_installed_fresh", SETUP_CONTENTION, { intermittent: true }],
].map(([test, anchor, flags]) => ({ test, anchor, intermittent: flags?.intermittent === true }));

export const FEATURE_UNIT_SUITES = [
  // The shipping public GPT Live path (experimental_gpt_live::tests,
  // session_runtime::live_summary, service_factory) plus the realtime
  // credential and projection tests of the facade.
  { package: "meerkat", id: "openai-live", features: ["openai-live", "openai-realtime", "memory-store", "test-realtime-fixtures"], rustMinStack: GPT_LIVE_TEST_STACK, pullRequest: false },
  // The deprecated private broker adds its admission and broker tests.
  { package: "meerkat", id: "experimental-gpt-live", features: ["experimental-gpt-live", "openai-realtime", "memory-store", "test-realtime-fixtures"], rustMinStack: GPT_LIVE_TEST_STACK, pullRequest: false },
  { package: "meerkat-openai", id: "live", features: ["live", "experimental-gpt-live-gate0-harness", "test-realtime-fixtures"] },
  // The realtime adapter (live.rs, text_adapter.rs) is behind `realtime`,
  // which neither the default features nor the `live` suite enable: without
  // this row its tests ran only in nightly's workspace lane.
  { package: "meerkat-openai", id: "realtime", features: ["realtime"] },
  { package: "meerkat-live", id: "webrtc", features: ["webrtc"] },
  { package: "meerkat-session", id: "live", features: ["live", "session-store"] },
  // DefaultCompactor (compactor.rs) is behind `session-compaction`, which
  // neither the default features nor the `live` suite enable.
  { package: "meerkat-session", id: "compaction", features: ["session-compaction"] },
  { package: "meerkat-auth-core", id: "cloud", features: ["aws-sigv4", "gcp-auth", "azure-ad"] },
  { package: "meerkat-anthropic", id: "cloud", features: ["bedrock", "vertex", "foundry"] },
  // The schema tests (emit.rs, a module behind `schema`, and the schema rows
  // of wire/config.rs, wire/live.rs, wire/mob.rs and wire/result.rs) compile
  // only under `schema`, which the package's own unit row leaves off. Without
  // this row they ran only where another member of the same build turned the
  // feature on (nightly's workspace unit lane), never in the rows of a change
  // to meerkat-contracts itself.
  { package: "meerkat-contracts", id: "schema", features: ["schema"] },
  // Three packages whose unit tests behind a non-default feature no row
  // built by name: meerkat-schedule's schema test (types.rs, schema_tests),
  // meerkat-workgraph's (types.rs, the manual work item schema) and
  // meerkat-store's SQLite stores (sqlite_store.rs and
  // schedule_sqlite_store.rs, 104 tests on 2026-11-29). Each package's own
  // unit row leaves the feature off, so these tests ran only where Cargo's
  // feature unification turned it on for the packed row the package sat in,
  // through another member of that row: in most plans, not in the package's
  // own pull request, and for schedule and workgraph not in a
  // whole-workspace push. A repacking moved them in and out with every plan
  // key equal (UNIT_ROWS_APART took them out of several single-package
  // pushes). Each suite builds its package under the feature by name and
  // runs the whole lib under it, so the package's other lib tests run a
  // second time there.
  { package: "meerkat-schedule", id: "schema", features: ["schema"] },
  { package: "meerkat-workgraph", id: "schema", features: ["schema"] },
  { package: "meerkat-store", id: "sqlite", features: ["sqlite"] },
  { package: "meerkat-mob", id: "openai-live", features: ["experimental-gpt-live", "schema"] },
  { package: "meerkat-mob-mcp", id: "openai-live", features: ["experimental-gpt-live-gate0-harness"] },
  { package: "meerkat-rpc", id: "openai-live", features: ["experimental-gpt-live"] },
  { package: "xtask", id: "machine-authority", features: ["machine-authority"] },
  // Kernels' standalone test metadata enables test-oracle in its ordinary
  // unit row, so a separate feature suite would repeat the same lib tests.
  // Meta (meta/): the openai-live and extension-state code its default
  // features compile out, which Meta's own CI tested in jobs of their own.
  // Its rows carry Meta's test stack (ci/products.json).
  { package: "meerkat-meta", id: "openai-live", features: ["openai-live"] },
  { package: "meerkat-meta", id: "extension-state", features: ["extension-state", "announcement-test-faults", "console-test-faults"] },
  // Connect (connect/): the Console code its default features compile out
  // (the application gateway, the installed account, public service and
  // credential requests and their presenters). meerkat-connect builds
  // meerkat-mob through toolkit-mobkit's native host, so like its default
  // unit lane this suite runs on the push only. Its process controls
  // (resources::local_round) run under TOOLKIT_SHARED_TEST_PYTHON, which
  // the unit jobs export. It runs without its intermittent known reds
  // (CONNECT_CONSOLE_KNOWN_REDS).
  {
    package: "meerkat-connect",
    id: "console",
    features: ["console"],
    knownReds: { doc: CONNECT_CONSOLE_TEST_DEBT, tests: CONNECT_CONSOLE_KNOWN_REDS },
  },
  // toolkit-mobkit's native host (its installed host, private originals,
  // private host and original ingress) compiles only under `native-host`,
  // which meerkat-connect turns on, so the package's own unit lane runs a
  // few dozen of its tests. This suite builds it with meerkat-connect (`with`),
  // the form those tests were written for, and runs toolkit-mobkit's tests
  // only, without its known reds (TOOLKIT_MOBKIT_KNOWN_REDS). Push only, like
  // meerkat-connect's own lanes.
  {
    package: "toolkit-mobkit",
    id: "native-host",
    features: ["native-host"],
    with: ["meerkat-connect"],
    knownReds: { doc: TOOLKIT_MOBKIT_TEST_DEBT, tests: TOOLKIT_MOBKIT_KNOWN_REDS },
    pullRequest: false,
  },
];

// Integration-test suites. Every unit lane runs `--lib --bins`, so a crate's
// tests/*.rs binaries ran in no pull-request lane: #1349 merged with three
// failures there (runtime_alphabet_parity in meerkat-machine-codegen,
// gpt_live_generated_authority in meerkat-runtime). Each suite below is one
// lane,
//   nextest run -p <package> --test '*'
// on a pull request or main push whose directly changed packages include any
// of its triggers (a workspace-mode plan changes every package, so it runs
// every suite). The codegen parity tests compare the machine catalog with the
// runtime's and meerkat-mob's generated manifests, so the machine schema and
// DSL crates, the kernels, the runtime and meerkat-mob trigger them. Lane
// cost on 4 cores (measured on e20cc9ad9 after a meerkat-runtime change, deps
// cached): runtime 168 s, machine-codegen 396 s (meerkat-mob is compiled as
// a plain library, not its lib-test). Over the last 60 merges to main the
// runtime suite would have run on 17 and the codegen suite on 25.
// A suite whose package compiles meerkat-mob (the heavy chain) runs on the
// push only: on run 38859112297 machine-codegen took 838 s, gpt-live-replay
// 974 s and rpc-configured-turn-limit 1409 s, against 84-387 s for the
// suites outside the chain, which a pull request keeps.
const MACHINE_AUTHORITY_PACKAGES = [
  "meerkat-machine-schema",
  "meerkat-machine-dsl",
  "meerkat-machine-dsl-core",
  "meerkat-machine-derive",
  "meerkat-machine-kernels",
];
//
// A suite may also name `features` (a target behind a required feature
// makes `--test '*'` fail without it) and `paths`: changed-path prefixes
// that select it even when no Rust package changed. xtask's integration
// tests (ci_gate_requires_rmat and friends) pin the workflow files, so a
// workflow-only edit runs them; twice on 2026-10-01 a change merged that
// broke one with no PR lane running it. 163 tests, 169 s on 4 cores.
export const INTEGRATION_SUITES = [
  // These intentionally bypass the fixture's normal test-feature selection.
  // Each runs an actual no-op binary, including the otherwise compiled-out
  // lazy-guard regression, in the consuming crate's requested debug mode.
  ...["feature-off", "debug-assertions-off"].map((mode) => ({
    package: "machine-dsl-tests",
    name: `transition-exclusivity-${mode}`,
    features: mode === "feature-off" ? [] : ["transition-exclusivity-checks"],
    tests: ["transition_exclusivity"],
    triggers: ["meerkat-machine-dsl-core", "meerkat-machine-dsl", "machine-dsl-tests"],
    // Test-target-only edits do not seed package triggers in affected-tests.
    // Select this fixture explicitly without selecting generated BUILD.bazel,
    // which release bumps only re-stamp.
    paths: ["tests/fixtures/machine-dsl-tests/tests/transition_exclusivity.rs", "scripts/check-transition-exclusivity-mode", ".github/workflows/ci.yml"],
    transition_exclusivity_mode: mode,
  })),
  { package: "meerkat-runtime", triggers: [...MACHINE_AUTHORITY_PACKAGES, "meerkat-runtime"] },
  {
    package: "meerkat-machine-codegen",
    triggers: [...MACHINE_AUTHORITY_PACKAGES, "meerkat-runtime", "meerkat-mob", "meerkat-machine-codegen"],
    paths: ["crates/meerkat-files/src/"],
  },
  // buildbuddy_static_lanes also reads the SDK manifests and generated types
  // and walks sdks/ (version parity, generated-type and banned-name checks).
  { package: "xtask", features: ["machine-authority"], triggers: ["xtask"], paths: [".github/workflows/", "sdks/"] },
  // kernel_typed_round_trip drives the generated kernels with hand-built
  // inputs, so any machine DSL change can break it; it needs `test-oracle`.
  { package: "meerkat-machine-kernels", triggers: MACHINE_AUTHORITY_PACKAGES },
  // The facade's store and cold-restart suites, with the Bazel target's
  // features. No other lane ran them before a release tag: the Bazel graph
  // runs only nightly (on main) and at the tag, so a compaction plus
  // cold-restart store corruption reached a green release/0.8.51 (#1673).
  {
    package: "meerkat",
    name: "meerkat-store-restart",
    features: [
      "anthropic", "atif", "comms", "copilot", "gemini", "integration-real-tests", "jsonl-store", "live",
      "live-webrtc", "mcp", "memory-store", "memory-store-session", "openai", "openai-live", "openai-realtime",
      "schedule", "session-compaction", "session-store", "skills", "test-mcp-oauth-fixtures",
      "test-realtime-fixtures", "workgraph",
    ],
    tests: [
      "cold_restart_resume_after_compaction",
      "cold_restart_resume",
      "compaction_context_window",
      "persistence_contract",
      "storage_provider_seam",
      "brain_swap_surface_parity",
    ],
    triggers: ["meerkat", "meerkat-core", "meerkat-store", "meerkat-session", "meerkat-runtime", "meerkat-sqlite"],
  },
  // A governed realm's composition: posture, restored grant owner, stock
  // composition and the realm's persisted MCP installations (the connection
  // control spawns the mcp-test-server fixture).
  {
    package: "meerkat",
    name: "meerkat-governed-realm",
    features: ["session-store", "local-authorization", "mcp"],
    tests: ["governed_realm"],
    triggers: ["meerkat", "meerkat-core", "meerkat-store", "meerkat-runtime", "meerkat-mcp"],
  },
  // These no-provider regressions exercise configured limits through the
  // factory and the RPC realm path. Select only their named test binaries.
  {
    package: "meerkat",
    name: "standalone-turn-lifecycle",
    tests: ["standalone_turn_lifecycle"],
    triggers: ["meerkat", "meerkat-core"],
  },
  {
    package: "meerkat-rpc",
    name: "rpc-configured-turn-limit",
    tests: ["configured_turn_limit"],
    triggers: ["meerkat-rpc", "meerkat", "meerkat-core"],
  },
  // Deterministic replays of recorded Turbo S gpt-live-1 provider streams
  // (tests/integration/fixtures/gpt_live_replay): the S104/S106 voice
  // contracts without a provider or a key. `tests` names the one target, so
  // the lane does not build every integration binary. Triggered by the
  // packages on the public Live path, its fixtures and its harness.
  {
    package: "meerkat-integration-tests",
    name: "gpt-live-replay",
    features: ["gpt-live-replay"],
    tests: ["gpt_live_replay"],
    triggers: [
      "meerkat",
      "meerkat-core",
      "meerkat-openai",
      "meerkat-live",
      "meerkat-runtime",
      "meerkat-session",
      "meerkat-mob",
      "meerkat-mob-mcp",
      "meerkat-rpc",
      "meerkat-integration-tests",
    ],
    paths: ["tests/integration/fixtures/gpt_live_replay/"],
  },
  // The ordinary native governed loops and cost correctness controls live in
  // tests/*.rs; unit rows only select lib/bin tests. Keep real/perf opt-ins.
  {
    package: "meerkat-authorization",
    triggers: [
      ...MACHINE_AUTHORITY_PACKAGES,
      "meerkat-authorization", "meerkat-authorization-contracts", "meerkat-core", "meerkat-runtime",
      "meerkat", "meerkat-tools", "meerkat-llm-core", "meerkat-anthropic", "meerkat-auth-core", "meerkat-models",
    ],
  },
  // meerkat-connect's stock Console composition (tests/mobkit_setup_member.rs:
  // Meta's Console routes with the setup customizer, the research hook,
  // recipe discovery and a paired host) requires `console`. The closure-tests
  // rows build the package's tests/*.rs targets with its default features,
  // so Cargo drops this one there and no other row ran it. Triggered by the
  // packages whose items it uses and the Connect crates it composes; it
  // compiles meerkat-mob, so it runs on the push.
  {
    package: "meerkat-connect",
    name: "connect-console-composition",
    features: ["console"],
    tests: ["mobkit_setup_member"],
    triggers: ["meerkat-connect", "toolkit-mobkit", "meerkat-toolkit", "toolkit-package", "meerkat-meta", "meerkat", "meerkat-core"],
  },
];

// Packages whose own lib-test binary dominates their push-to-main lane. On
// the hosted 4-vCPU runners meerkat-mob's lanes took 12.5-20 min: 7.7-14.5
// min of cargo compile (one rustc unit, sccache-dependent) plus 4-5 min of
// nextest (measured on 6b2095989 and fe7fc7295). A single crate's compile
// cannot be split and nextest partitions that each rebuild it all miss the
// cache at once, so these packages build a nextest archive once (per
// default-feature lane and per feature suite) and fan the run out over
// `partitions` jobs that execute the archive with `--partition hash:k/n`.
export const ARCHIVED_UNIT_LANES = [{ package: "meerkat-mob", partitions: 2 }];

// Long rows first (see the header): a row measured at this many seconds or
// more, or never measured, is in the first wave. 900 since the 0.9.9
// release. Its green runs measured 75 of 127 rows at 480 s or more and 52 at
// 900 s or more: of the 114 two-wave rows of its release push, 73 or 51
// start first, beside about 33 single first-wave jobs (the TLC shards among
// them), for an account-wide pool of about 40 runners. Replaying the jobs
// and the free runners of the 0.9.9 main pushes 41594713659 and 41608949055
// through a queue model, the closure check's parts in the first wave and
// this table finished the runs about 3-10 percent sooner at 900 s than they
// did, and about 2-3 percent sooner than at 480 s.
export const WAVE_FIRST_SECONDS = 900;
export const ROW_DURATIONS = "scripts/ci-row-durations.json";
// The lanes planned in two waves, by their key in ROW_DURATIONS. A main
// unit row may carry a unit row's measurement: a push runs the unit lane's
// rows there.
export const WAVE_LANES = ["clippy", "main-unit", "closure-tests", "feature-check"];
const MEASURED_LANES = ["unit", ...WAVE_LANES];

// The measured row durations, `<lane>:<rowKey>` to whole seconds.
export function readRowDurations(path) {
  return checkRowDurations(JSON.parse(readFileSync(path, "utf8")), path);
}

// A row-duration table's rows, or an error: schema 2, every key a measured
// lane and a rowKey, whole positive seconds. The generator checks the table
// it writes with this too, so it cannot write one the planner refuses.
export function checkRowDurations(data, label) {
  if (data?.schema_version !== 2 || !data.rows || typeof data.rows !== "object" || Array.isArray(data.rows)) {
    throw new Error(`${label} is not a schema-2 row-duration table`);
  }
  for (const [key, seconds] of Object.entries(data.rows)) {
    if (!MEASURED_LANES.includes(key.slice(0, key.indexOf(":"))) || !Number.isInteger(seconds) || seconds <= 0) {
      throw new Error(`${label}: row ${JSON.stringify(key)} has no measured lane or no whole positive seconds`);
    }
    const row = key.slice(key.indexOf(":") + 1);
    if (rowKey(row) !== row) {
      throw new Error(`${label}: row ${JSON.stringify(key)} carries a member count, so it matches no row; regenerate the table with scripts/ci-row-durations.mjs`);
    }
  }
  return data.rows;
}

// The key a row is measured under: its name without the member count of a
// packed row ("+N" after the anchor that names it). Packing is by Rust line
// count, so a merge that moves line counts changes N but not the anchor:
// "core+12" is "core", "openai+8 bazel set" is "openai bazel set", and
// "tests meerkat 1/5+3" is "tests meerkat 1/5". A lane's rows have disjoint
// members, so their anchors, and their keys, differ.
export function rowKey(name) {
  return name.replace(/\+\d+(?= |$)/, "");
}

// A lane's rows in their two waves, by name.
export function waveOf(lane, rows, durations) {
  const names = rows.map((row) => row.name);
  if (new Set(names).size !== names.length) throw new Error(`internal error: ${lane} rows repeat a name`);
  const named = new Map();
  for (const name of names) {
    const key = rowKey(name);
    if (named.has(key)) {
      throw new Error(`internal error: ${lane} rows ${JSON.stringify(named.get(key))} and ${JSON.stringify(name)} share the measurement key ${JSON.stringify(key)}`);
    }
    named.set(key, name);
  }
  const lookup = lane === "main-unit" ? [lane, "unit"] : [lane];
  const wave = { first: [], rest: [] };
  for (const row of rows) {
    const seconds = lookup.map((name) => durations[`${name}:${rowKey(row.name)}`]).find((value) => value !== undefined);
    wave[seconds === undefined || seconds >= WAVE_FIRST_SECONDS ? "first" : "rest"].push(row.name);
  }
  return wave;
}

// No package of the chain runs its unit tests in the pull request.
// meerkat-rpc's default-feature row (its lib tests carry the MCP restart
// controls, governed_jsonl::tests::stock_governed_*) ran there as the one
// exception: alone it took 1801 s on run 38859112297 (1313 s of it building
// meerkat-mob and the rpc lib test), more than the whole pull-request
// budget. It runs in the push-to-main unit lanes with the rest of the chain.

// Feature-combination checks (#1687). Every Cargo lane builds a package with
// its default features (plus FEATURE_UNIT_SUITES and --all-features), but the
// Bazel graph builds each crate with the feature set the generated BUILD.bazel
// gives it, and the nightly feature matrix checks further combinations. That
// graph runs only nightly on main and at the release tag, so a break under one
// of those sets reached release/0.8.51 three times: meerkat-mob-mcp's lib tests
// under `openai-live` alone (#1595) and `meerkat-mob --no-default-features`
// (#1558) among them. For each changed package the plan adds compile-only
// checks under:
//   - its Bazel test feature set (every rust_test of a package carries the
//     same set), in one `check --lib --bins --tests` per clippy shard over the
//     shard's packages, as Bazel's own unified graph builds them;
//   - every other Bazel library or binary feature set it has (production
//     variants that strip `test-support`, the surface feature variants);
//   - the `$(CARGO) check` rows of the Make feature-matrix targets below.
// The rows follow the clippy shards, whose packing is already sized for a
// pull-request lane; each shard gives a Bazel-set job and a matrix job.
// They run on the push only: on run 38859112297 the 16 jobs of a
// whole-workspace plan took 119-1303 s, nine of them over 850 s, and a
// pull request leaves them to the push (deferred_to_push).
// Feature names come from the generated BUILD.bazel (kept fresh by the
// bazel-locks-freshness gate) and the Makefile, and are validated against
// cargo metadata, so a renamed feature fails the plan.
export const MAKE_FEATURE_MATRIX_TARGETS = ["test-minimal", "test-feature-matrix-lib"];

// Whole-workspace Clippy shards. A Clippy lane checks the workspace chain
// below its packages (from sccache since scripts/ci-clippy-sccache-wrapper)
// and lints its own packages. The long chains end in a few heads: measured
// on runs 38471093009, 38415750191 and 38020614570 and main push
// 38473833907, tools -> meerkat-mob -> mob-mcp -> rpc -> rkat finished
// 1169-1363 s into a lane. Packed by weight, those heads shared shards with
// other crates, and the pole was a shard that linted meerkat-mob's lib and
// its 55 test targets after the chain. In a whole-workspace plan each group
// below gets a shard of its own, so the pole is one head, and a head's
// dependencies are checked under the same feature set on every run (stable
// sccache keys); the other packages pack into CLIPPY_PACKED_SHARDS more. A
// changed-package plan keeps one shard per changed package up to
// --max-shards. Names are checked against cargo metadata, so a renamed head
// fails the plan instead of falling back to packing. In a pull-request plan
// the mob-chain packages lint their lib and bin targets only (their tests
// run on the push), so a group or a packing never mixes them with packages
// that lint every target: a mixed group splits in two, and the chain
// packages pack apart from the others.
export const CLIPPY_HEAD_SHARDS = [
  ["rkat"],
  ["meerkat-rpc"],
  ["meerkat-mob"],
  ["meerkat"],
  ["meerkat-mob-mcp", "meerkat-mob-pack", "meerkat-mob-adaptive"],
  ["meerkat-rest", "meerkat-mcp-server", "meerkat-web-runtime"],
  ["meerkat-integration-tests", "surface-build-fixtures"],
];

// The chain heads whose Clippy a pull request leaves to the push when it
// invalidates meerkat-mob's build: a workspace-mode plan, or a change to
// meerkat-mob or to a crate its library compiles. meerkat-mob then misses the
// cache, and each of these lanes compiles the whole chain below its package
// first: on runs 38859112297 and 38931641220, every target, rkat took
// 719-1114 s, meerkat-rpc 745-1158 s and meerkat-integration-tests (with
// surface-build-fixtures) 945-1057 s, and their lib targets alone sit on the
// same chain. A pull request that leaves meerkat-mob's build alone lints them
// (lib and bin targets), since the chain below them is cached. The push
// lints them in every case. Names are checked against cargo metadata.
export const MOB_CHAIN_CLIPPY_HEADS = ["rkat", "meerkat-integration-tests", "meerkat-rpc"];
export const MOB_CHAIN_INVALIDATED = "mob chain invalidated";
export const CLIPPY_PACKED_SHARDS = 5;
// The main unit rows of a product other than Core: its packages pack into at
// most this many rows (a product's integration tests are closure-tests rows
// of their own, CLOSURE_TESTS_PER_ROW targets each).
export const PRODUCT_MAIN_UNIT_SHARDS = 2;

// The inputs of the two exact-profile lanes, which select exact lists of
// tests (the governed JSONL step in ci.yml, the CONFINEMENT_* filters and
// counts of `make test-mcp-confinement-positive`): the files that define the
// selected cases and the manifests whose features compile them in or out.
// A pull request that touches one runs that lane, so an added or removed
// case fails its exact selection there, not on the push after the merge (the
// v0.9.3 release merge added cases both push-only guards then refused). An
// entry ending in "/" is a directory. scripts/ci-guard-lane-inputs-selftest.mjs
// maps every selected case to the file defining it and fails when that file
// is missing here.
export const GUARD_LANE_INPUTS = {
  governed_jsonl: [
    "crates/meerkat-rpc/Cargo.toml",
    "crates/meerkat-rpc/src/governed_jsonl.rs",
    "crates/meerkat-rpc/src/governed_jsonl/",
  ],
  mcp_confinement_positive: [
    "crates/meerkat-mcp/Cargo.toml",
    "crates/meerkat-mcp/src/process_confinement_tests.rs",
    "crates/meerkat-sandbox/Cargo.toml",
    "crates/meerkat-sandbox/tests/compiled_confinement.rs",
    "crates/meerkat-sandbox/tests/process_confinement.rs",
    "crates/meerkat-tools/Cargo.toml",
    "crates/meerkat-tools/src/builtin/shell/confinement_tests.rs",
    "crates/meerkat/Cargo.toml",
    "crates/meerkat/src/process_custody.rs",
    "crates/meerkat/tests/command_hook_confinement.rs",
  ],
};

export function touchesGuardLane(lane, paths) {
  const inputs = GUARD_LANE_INPUTS[lane];
  if (!inputs) throw new Error(`unknown exact-profile lane ${lane}`);
  return paths.some((path) =>
    inputs.some((input) => (input.endsWith("/") ? path.startsWith(input) : path === input)),
  );
}

// The two lanes' definitions, beside their inputs: each lane's job in ci.yml,
// the confinement lane's CONFINEMENT_* assignments and recipe in the
// Makefile and the selection of the default nextest profile it runs, and the
// module declarations (the `mod` item and its attributes) that compile the
// selected cases in. A pull request that changes one
// between its base and head runs that lane. [path, extract]: extract(text) is
// the part of the file that defines the lane.
// scripts/ci-guard-lane-inputs-selftest.mjs reads the selections from these
// extracts and pins the declarations.
export const GUARD_LANE_DEFINITIONS = {
  governed_jsonl: [
    [".github/workflows/ci.yml", (text) => workflowJob(text, "governed-jsonl")],
    ["crates/meerkat-rpc/src/lib.rs", (text) => moduleDeclarations(text, "governed_jsonl")],
  ],
  mcp_confinement_positive: [
    [".github/workflows/ci.yml", (text) => workflowJob(text, "mcp-confinement-positive")],
    ["Makefile", confinementMakeDefinition],
    [".config/nextest.toml", nextestDefaultSelection],
    ["crates/meerkat-mcp/src/connection.rs", (text) => moduleDeclarations(text, "process_confinement_tests")],
    ["crates/meerkat-tools/src/builtin/shell/mod.rs", (text) => moduleDeclarations(text, "confinement_tests")],
    ["crates/meerkat/src/lib.rs", (text) => moduleDeclarations(text, "process_custody")],
  ],
};

// A workflow job: its `  id:` line up to the next job or top-level key,
// without blank lines and comment lines (those of its run scripts included),
// so an edit to a comment alone changes no definition.
export function workflowJob(text, id) {
  const lines = text.split("\n");
  const start = lines.indexOf(`  ${id}:`);
  if (start < 0) return null;
  const end = lines.findIndex((line, index) => index > start && /^ {0,2}\S/.test(line));
  return lines
    .slice(start, end < 0 ? lines.length : end)
    .filter((line) => !/^\s*(#.*)?$/.test(line))
    .join("\n");
}

// The confinement lane in the Makefile: every CONFINEMENT_* assignment and
// the test-mcp-confinement-positive rule with its recipe.
export function confinementMakeDefinition(text) {
  const lines = text.split("\n");
  const start = lines.findIndex((line) => line.startsWith("test-mcp-confinement-positive:"));
  if (start < 0) return null;
  const end = lines.findIndex((line, index) => index > start && !line.startsWith("\t"));
  const assignments = lines.filter((line) => /^CONFINEMENT_\w+\s*[:?+]?=/.test(line));
  return [...assignments, ...lines.slice(start, end < 0 ? lines.length : end)].join("\n");
}

// What decides the default nextest profile's selection: its
// [profile.default] table, every default override that sets a (platform)
// default-filter, and the whole [profile] table or top-level section once
// one of its keys reaches the default profile (so a dotted key's multi-line
// string or array keeps its continuation lines), whatever the spelling
// (whitespace or quotes in headers and keys, indented keys), without comment
// and blank lines.
export function nextestDefaultSelection(text) {
  const bare = (part) => part.replace(/#.*/, "").replace(/["'\s]/g, "");
  const key = (line) => bare(line.split("=")[0]);
  const sections = [{ header: "", lines: [] }];
  for (const line of text.split("\n")) {
    if (/^\s*\[\[?[\w.\s"'-]+\]\]?\s*(#.*)?$/.test(line)) sections.push({ header: bare(line), lines: [line] });
    else sections.at(-1).lines.push(line);
  }
  const reachesDefault = { "[profile]": /^default(\.|$)/, "": /^profile(\.default(\.|$)|$)/ };
  return sections
    .flatMap(({ header, lines }) => {
      if (header === "[profile.default]") return lines;
      if (header === "[[profile.default.overrides]]") return lines.some((line) => key(line) === "default-filter") ? lines : [];
      if (Object.hasOwn(reachesDefault, header)) return lines.some((line) => reachesDefault[header].test(key(line))) ? lines : [];
      return [];
    })
    .filter((line) => !/^\s*(#.*)?$/.test(line))
    .join("\n");
}

// Every declaration of module `name` in a Rust source: the `mod` line and the
// attribute lines directly above it (up to a blank or comment line, or a line
// that ends an item or opens a block).
export function moduleDeclarations(text, name) {
  const lines = text.split("\n");
  const item = new RegExp(`^\\s*(pub(\\([^)]*\\))?\\s+)?mod\\s+${name}\\b`);
  return lines
    .flatMap((line, at) => {
      if (!item.test(line)) return [];
      let start = at;
      while (start > 0 && !/^\s*(\/\/.*)?$|[;{}]\s*$/.test(lines[start - 1])) start -= 1;
      return [lines.slice(start, at + 1).join("\n")];
    })
    .join("\n");
}

// The exact-profile lanes whose definition differs between the diff's base
// and head; a side that cannot be read differs. An explicit path list
// compares --base-tree's copy (without one, every listed definition file
// differs) with the working tree.
function changedGuardDefinitions(args, changedPaths) {
  const read = (side, path) => {
    if (args.explicitPaths) {
      const file = side === "head" ? resolve(root, path) : args.baseTree && resolve(args.baseTree, path);
      return file && existsSync(file) ? readFileSync(file, "utf8") : null;
    }
    const result = spawnSync("git", ["show", `${args[side]}:${path}`], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    return result.status === 0 ? result.stdout : null;
  };
  return Object.entries(GUARD_LANE_DEFINITIONS)
    .filter(([, parts]) =>
      parts.some(([path, extract]) => {
        if (!changedPaths.includes(path)) return false;
        const [base, head] = [read("base", path), read("head", path)];
        return base === null || head === null || extract(base) !== extract(head);
      }),
    )
    .map(([lane]) => lane);
}

function parseBazelFeatureSets(pkg) {
  const buildPath = resolve(root, packageDir(pkg), "BUILD.bazel");
  if (!existsSync(buildPath)) {
    throw new Error(`no generated BUILD.bazel for ${pkg.name} (${relative(root, buildPath)})`);
  }
  const text = readFileSync(buildPath, "utf8");
  const known = new Set(Object.keys(pkg.features ?? {}));
  const testSets = new Set();
  const variants = new Map();
  for (const [, rule, body] of text.matchAll(/^(rust_test|rust_library|rust_binary)\(\n([\s\S]*?)^\)/gm)) {
    // A production target selects its release feature set (no test-only
    // features) under //tools/bazel:release_build; each select branch is a
    // feature set the Bazel graph builds, so each is checked.
    const value = body.match(/^ {4}crate_features = (\[[\s\S]*?\]|select\(\{[\s\S]*?\}\)),?$/m)?.[1];
    const lists = !value
      ? [[]]
      : value.startsWith("select(")
      ? [...value.matchAll(/"[^"]+":\s*\[([\s\S]*?)\]/g)].map((branch) => branch[1])
      : [value.slice(1, -1)];
    if (value?.startsWith("select(") && lists.length < 2) {
      throw new Error(`${relative(root, buildPath)} has a crate_features select() without two feature sets`);
    }
    for (const list of lists) {
      // Weak dependency features (`dep?/feature`) are rustc cfgs the generator
      // passes through; Cargo enables them from the package's own features.
      const features = [...list.matchAll(/"([^"]+)"/g)].map((match) => match[1]).filter((name) => !name.includes("/"));
      for (const feature of features) {
        if (!known.has(feature)) {
          throw new Error(`${relative(root, buildPath)} enables ${feature}, which ${pkg.name} does not declare`);
        }
      }
      const key = [...new Set(features)].sort().join(",");
      if (rule === "rust_test") {
        testSets.add(key);
      } else {
        const variant = variants.get(key) ?? { lib: false, bins: false };
        if (rule === "rust_library") variant.lib = true;
        if (rule === "rust_binary") variant.bins = true;
        variants.set(key, variant);
      }
    }
  }
  if (testSets.size > 1) {
    throw new Error(
      `${relative(root, buildPath)} gives ${pkg.name}'s tests ${testSets.size} feature sets; the feature-combination check expects one`,
    );
  }
  const testSet = testSets.size === 1 ? [...testSets][0] : null;
  if (testSet !== null) variants.delete(testSet);
  const split = (key) => (key === "" ? [] : key.split(","));
  return {
    test: testSet === null ? null : split(testSet),
    variants: [...variants]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([key, variant]) => ({ features: split(key), ...variant })),
  };
}

function parseMakeFeatureMatrix(byName) {
  const text = readFileSync(resolve(root, "Makefile"), "utf8");
  const rows = [];
  for (const target of MAKE_FEATURE_MATRIX_TARGETS) {
    const start = text.match(new RegExp(`^${target}:.*\\n((?:\\t.*\\n|#.*\\n)*)`, "m"));
    if (!start) throw new Error(`Makefile has no ${target} target`);
    let count = 0;
    for (const line of start[1].split("\n")) {
      const check = line.match(/^\t\$\(CARGO\) check (.+)$/);
      if (!check) continue;
      const args = check[1].trim();
      const pkgName = args.match(/(?:^|\s)-p (\S+)/)?.[1];
      if (!pkgName || !byName.has(pkgName)) {
        throw new Error(`Makefile ${target} row names no known package: ${args}`);
      }
      const features = args.match(/--features (\S+)/)?.[1]?.split(",") ?? [];
      for (const feature of features) {
        const [owner, name] = feature.includes("/") ? feature.split("/", 2) : [pkgName, feature];
        const ownerPkg = byName.get(owner);
        if (!ownerPkg || !Object.hasOwn(ownerPkg.features, name)) {
          throw new Error(`Makefile ${target} row enables unknown feature ${feature}: ${args}`);
        }
      }
      rows.push({ target, package: pkgName, args });
      count += 1;
    }
    if (count === 0) throw new Error(`Makefile ${target} has no $(CARGO) check rows`);
  }
  return rows;
}

const LIBRARY_KINDS = ["lib", "rlib", "cdylib", "dylib", "staticlib", "proc-macro"];
// These targets build test harnesses but have no lib/bin cases. Keep
// building them. A zero is only expected for a whole row of these IDs,
// and the job checks the actual compiled inventory before accepting it.
const EMPTY_UNIT_BINARIES = new Set([
  "mcp-test-server",
  "mcp-test-server::bin/mcp-test-server",
  "meerkat-agent-build-authority",
  "meerkat-client",
  "meerkat-machine-derive",
  "meerkat-machine-dsl",
  "meerkat-mob-adaptive",
  "meerkat-providers",
  "meta-store-conformance",
  "surface-build-fixtures::bin/embedded_min",
  "surface-build-fixtures::bin/runtime_backed_min",
  "surface-build-fixtures::bin/workgraph_audience_scene",
]);

export function emptyUnitBinaries(ids) {
  return ids.length > 0 && ids.every((id) => EMPTY_UNIT_BINARIES.has(id));
}

export const LIVE_ROUNDTRIP = "surface-build-fixtures::live_roundtrip";

export function closureNoTests(ids) {
  return emptyUnitBinaries(ids) || (ids.length === 1 && ids[0] === LIVE_ROUNDTRIP) ? "warn" : "fail";
}

function plannedEmptyUnits(row, byName) {
  if (row.filter || row.partition || row.unit_part || row.known_reds) return {};
  const ids = row.packages.flatMap((name) => {
    const pkg = byName.get(name);
    return pkg.targets
      .filter((target) => target.test !== false && target.kind.some((kind) => kind === "bin" || LIBRARY_KINDS.includes(kind)))
      .map((target) => binaryId(pkg, target));
  });
  return emptyUnitBinaries(ids) ? { empty_units: ids.join(" ") } : {};
}

function targetFlags(pkgs, { tests }) {
  const kinds = new Set(pkgs.flatMap((pkg) => pkg.targets.flatMap((target) => target.kind)));
  const flags = [];
  if (LIBRARY_KINDS.some((kind) => kinds.has(kind))) flags.push("--lib");
  if (kinds.has("bin")) flags.push("--bins");
  if (tests) flags.push("--tests");
  return flags;
}

function bazelTestRow(pkgs, sets) {
  const withTests = pkgs.filter((pkg) => sets.get(pkg.name).test !== null);
  if (withTests.length === 0) return null;
  const features = withTests.flatMap((pkg) => sets.get(pkg.name).test.map((feature) => `${pkg.name}/${feature}`));
  return [
    ...withTests.map((pkg) => `-p ${pkg.name}`),
    "--no-default-features",
    ...(features.length > 0 ? [`--features ${features.join(",")}`] : []),
    ...targetFlags(withTests, { tests: true }),
  ].join(" ");
}

function featureChecks(shards, byName) {
  const changedNames = shards.flatMap((shard) => shard.packages);
  const sets = new Map(changedNames.map((name) => [name, parseBazelFeatureSets(byName.get(name))]));
  const makeRows = parseMakeFeatureMatrix(byName);
  // Each shard gives two jobs that run in parallel: its Bazel test-set check
  // (one invocation over the shard, 534-796 s cold on #1763's workspace run)
  // and its other rows (variants and Make matrix rows, up to ~1000 s cold).
  // In one job they reached 1568 s, over the pull-request lane budget.
  // The widest Bazel library or binary feature set of a Clippy chain head
  // (MOB_CHAIN_CLIPPY_HEADS) is a third job of its own (`<head> widest set`),
  // one command: it compiles the whole meerkat-mob chain under the head's
  // production features and was most of its shard's matrix job. meerkat-rpc's
  // took 25m02s of the rpc+9 matrix job's 46m23s on main push 41594713659
  // (930 s of its 1159 s on 41608949055), and rkat's 22m08s of the rkat+5
  // matrix job's 29m40s on 41608949055 (1290-1436 s on main pushes
  // 41279425443 and 41308182453, whose rkat+5 matrix jobs took 53-59 of
  // their 60 minutes).
  return shards.flatMap((shard) => {
    const pkgs = shard.packages.map((name) => byName.get(name));
    const bazel = bazelTestRow(pkgs, sets);
    const commands = [];
    const add = (args) => {
      if (args && !commands.includes(args)) commands.push(args);
    };
    const widestJobs = [];
    for (const pkg of pkgs) {
      const variants = sets.get(pkg.name).variants;
      const widest = MOB_CHAIN_CLIPPY_HEADS.includes(pkg.name)
        ? variants.reduce((best, variant) => (best === null || variant.features.length > best.features.length ? variant : best), null)
        : null;
      for (const variant of variants) {
        const args = [
          `-p ${pkg.name}`,
          "--no-default-features",
          ...(variant.features.length > 0 ? [`--features ${variant.features.join(",")}`] : []),
          ...(variant.lib ? ["--lib"] : []),
          ...(variant.bins ? ["--bins"] : []),
        ].join(" ");
        if (variant === widest && variant.features.length > 0) {
          widestJobs.push({ name: `${shortName(pkg.name)} widest set`, packages: [pkg.name], commands: [args] });
        } else {
          add(args);
        }
      }
      for (const row of makeRows) {
        if (row.package === pkg.name && !widestJobs.some((job) => job.commands.includes(row.args))) add(row.args);
      }
    }
    return [
      { name: `${shard.name} bazel set`, packages: shard.packages, commands: bazel ? [bazel] : [] },
      { name: `${shard.name} matrix`, packages: shard.packages, commands },
      ...widestJobs,
    ].filter((job) => job.commands.length > 0);
  });
}

function estimatedMinutes(cost) {
  return Math.round((LANE_SETUP_MINUTES + cost / COST_UNITS_PER_MINUTE) * 10) / 10;
}

function parseArgs(argv) {
  const args = {
    base: "",
    head: "HEAD",
    maxShards: 6,
    workspaceShards: 8,
    closureTestRows: 12,
    libRowRunner: "",
    format: "json",
    pathsFromStdin: false,
    paths: [],
    explicitPaths: false,
    changedPathsOnly: false,
    releaseEvidence: "",
    workspacePlanRequested: false,
    event: "push",
    candidateOnly: false,
    baseLock: "",
    baseTree: "",
    rowDurations: "",
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--base") {
      args.base = argv[++i] ?? "";
    } else if (arg === "--head") {
      args.head = argv[++i] ?? "HEAD";
    } else if (arg === "--event") {
      // A pull request plans its own lanes; every other event (a push, a
      // manual dispatch) plans the push lanes, which are the whole set.
      const event = argv[++i] ?? "";
      if (!["pull_request", "push", "workflow_dispatch"].includes(event)) {
        throw new Error("--event must be pull_request, push or workflow_dispatch");
      }
      args.event = event === "pull_request" ? "pull_request" : "push";
    } else if (arg === "--candidate-only") {
      args.candidateOnly = true;
    } else if (arg === "--row-durations") {
      args.rowDurations = argv[++i] ?? "";
      if (!args.rowDurations) throw new Error("--row-durations requires a file");
    } else if (arg === "--base-lock") {
      args.baseLock = argv[++i] ?? "";
      if (!args.baseLock) throw new Error("--base-lock requires a file");
    } else if (arg === "--base-tree") {
      args.baseTree = argv[++i] ?? "";
      if (!args.baseTree) throw new Error("--base-tree requires a directory");
    } else if (arg === "--max-shards") {
      args.maxShards = Number.parseInt(argv[++i] ?? "", 10);
      if (!Number.isInteger(args.maxShards) || args.maxShards < 1) {
        throw new Error("--max-shards requires a positive integer");
      }
    } else if (arg === "--workspace-shards") {
      args.workspaceShards = Number.parseInt(argv[++i] ?? "", 10);
      if (!Number.isInteger(args.workspaceShards) || args.workspaceShards < 1) {
        throw new Error("--workspace-shards requires a positive integer");
      }
    } else if (arg === "--closure-test-rows") {
      args.closureTestRows = Number.parseInt(argv[++i] ?? "", 10);
      if (!Number.isInteger(args.closureTestRows) || args.closureTestRows < 1) {
        throw new Error("--closure-test-rows requires a positive integer");
      }
    } else if (arg === "--lib-row-runner") {
      args.libRowRunner = argv[++i] ?? "";
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(args.libRowRunner)) {
        throw new Error("--lib-row-runner requires a runner label");
      }
    } else if (arg === "--format") {
      args.format = argv[++i] ?? "";
      if (!["json", "github"].includes(args.format)) {
        throw new Error("--format must be json or github");
      }
    } else if (arg === "--changed-paths-only") {
      args.changedPathsOnly = true;
    } else if (arg === "--reuse-release-evidence") {
      args.releaseEvidence = argv[++i] ?? "";
      parseEvidenceArgument(args.releaseEvidence);
    } else if (arg === "--workspace-plan-requested") {
      args.workspacePlanRequested = true;
    } else if (arg === "--paths-from-stdin") {
      args.pathsFromStdin = true;
      args.explicitPaths = true;
    } else if (arg === "--") {
      args.paths.push(...argv.slice(i + 1));
      args.explicitPaths = true;
      break;
    } else if (arg === "--help" || arg === "-h") {
      process.stdout.write(
        "usage: ci-cargo-lanes.mjs [--base <rev> --head <rev>] [--max-shards N] [--workspace-shards N] [--closure-test-rows N] [--lib-row-runner LABEL] [--event pull_request|push|workflow_dispatch] [--candidate-only] [--base-lock FILE] [--base-tree DIR] [--reuse-release-evidence <commit>:<run id>:<attempt>] [--workspace-plan-requested] [--format json|github] [--paths-from-stdin] [--changed-paths-only] [--] [changed-path ...]\n",
      );
      process.exit(0);
    } else if (arg.startsWith("-")) {
      throw new Error(`unknown argument: ${arg}`);
    } else {
      args.paths.push(arg);
      args.explicitPaths = true;
    }
  }
  return args;
}

function git(argsList, options = {}) {
  return execFileSync("git", argsList, { cwd: root, encoding: "utf8", ...options });
}

function revisionExists(rev) {
  const result = spawnSync("git", ["cat-file", "-e", `${rev}^{commit}`], { cwd: root });
  return result.status === 0;
}

// Returns { paths, reason }. `paths` is null when the diff cannot be
// established, which the caller treats as "everything changed".
function collectChangedPaths(args) {
  if (args.pathsFromStdin) {
    const text = readFileSync(0, "utf8");
    const paths = text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
    const all = [...paths, ...args.paths];
    return { paths: all, removed: explicitRemoved(all), reason: "explicit path list" };
  }
  if (args.explicitPaths) {
    return { paths: args.paths, removed: explicitRemoved(args.paths), reason: "explicit path list" };
  }
  if (!args.base || args.base === NULL_SHA) {
    return { paths: null, reason: "no diff base supplied" };
  }
  if (!revisionExists(args.base)) {
    const fetched = spawnSync("git", ["fetch", "--no-tags", "--depth=1", "origin", args.base], {
      cwd: root,
      stdio: "inherit",
    });
    if (fetched.status !== 0 || !revisionExists(args.base)) {
      return { paths: null, reason: `diff base ${args.base} is not available` };
    }
  }
  if (!revisionExists(args.head)) {
    return { paths: null, reason: `diff head ${args.head} is not available` };
  }
  // --no-renames lists both sides of a rename (its old side as a deletion),
  // and T keeps type-only changes, such as a source file turned symlink.
  // Either can be the only path that names a package: a test moved from
  // crate A to crate B must still select A, and a source file renamed into
  // docs/ must still select its crate. -z keeps every name exact.
  const output = git([
    "diff", "--no-renames", "--name-only", "-z", "--diff-filter=ACMRDT", args.base, args.head, "--",
  ]);
  // Deleted paths and the old side of renames: a moved or removed source file
  // changes the generated Bazel data dependencies even when no BUILD file is
  // in the diff.
  const statusOutput = git(["diff", "--name-status", "--find-renames", "--diff-filter=RD", args.base, args.head, "--"]);
  const removed = [];
  for (const line of statusOutput.split(/\r?\n/)) {
    const fields = line.split("\t");
    if (fields.length >= 2 && fields[0].startsWith("D")) removed.push(fields[1].trim());
    if (fields.length >= 3 && fields[0].startsWith("R")) removed.push(fields[1].trim());
  }
  return {
    paths: output.split("\0").filter(Boolean),
    removed,
    reason: `git diff ${args.base}..${args.head}`,
  };
}

// For an explicit path list (self-test fixtures, local dry runs) a listed path
// that no longer exists in the working tree is a deletion or the old side of a
// move.
function explicitRemoved(paths) {
  return paths.filter((path) => !existsSync(resolve(root, path)));
}

// A Cargo.lock as written by Cargo: header lines (`version = N` and
// comments) before the first table, then `[[package]]` tables of `key =
// "string"` and `key = [ "string", ... ]` lines. Entries are keyed by name,
// version and source (a path package has none). Any other table is kept as
// raw text, so a change to it can be refused rather than read. Anything the
// parser does not recognize throws.
export function parseCargoLock(text) {
  const header = [];
  const others = [];
  const entries = new Map();
  let table = null;
  let array = null;
  const finish = () => {
    if (table?.kind !== "package") return;
    const entry = table.fields;
    if (typeof entry.name !== "string" || typeof entry.version !== "string") {
      throw new Error("a [[package]] entry has no name or version");
    }
    const key = lockEntryKey(entry);
    if (entries.has(key)) throw new Error(`duplicate lock entry ${key}`);
    entries.set(key, entry);
  };
  for (const raw of text.split("\n")) {
    const line = raw.replace(/\r$/, "");
    if (array) {
      if (/^\]$/.test(line.trim())) {
        array = null;
        continue;
      }
      const item = /^\s*"([^"]*)",?$/.exec(line);
      if (!item) throw new Error(`unreadable lock array line: ${JSON.stringify(line)}`);
      array.push(item[1]);
      continue;
    }
    const tableHeader = /^\[\[?([A-Za-z0-9_.-]+)\]\]?$/.exec(line);
    if (tableHeader) {
      finish();
      table = tableHeader[1] === "package" && line.startsWith("[[")
        ? { kind: "package", fields: {} }
        : { kind: "other", text: [line] };
      if (table.kind === "other") others.push(table.text);
      continue;
    }
    if (table === null) {
      if (line.trim() !== "") header.push(line);
      continue;
    }
    if (table.kind === "other") {
      table.text.push(line);
      continue;
    }
    if (line.trim() === "") continue;
    const scalar = /^([a-z_-]+) = "([^"]*)"$/.exec(line);
    if (scalar) {
      table.fields[scalar[1]] = scalar[2];
      continue;
    }
    const inline = /^([a-z_-]+) = \[(.*)\]$/.exec(line);
    if (inline) {
      table.fields[inline[1]] = inline[2].trim() === ""
        ? []
        : inline[2].split(",").map((item) => item.trim()).filter(Boolean).map((item) => {
          const quoted = /^"([^"]*)"$/.exec(item);
          if (!quoted) throw new Error(`unreadable lock array item: ${JSON.stringify(item)}`);
          return quoted[1];
        });
      continue;
    }
    const open = /^([a-z_-]+) = \[$/.exec(line);
    if (open) {
      array = [];
      table.fields[open[1]] = array;
      continue;
    }
    throw new Error(`unreadable lock line: ${JSON.stringify(line)}`);
  }
  if (array) throw new Error("the lock ends inside an array");
  finish();
  return { header: header.join("\n"), others: others.map((lines) => lines.join("\n").trimEnd()), entries };
}

function lockEntryKey(entry) {
  return `${entry.name} ${entry.version}${entry.source ? ` (${entry.source})` : ""}`;
}

// The workspace members a Cargo.lock change can reach (see the header):
// every entry the diff added, removed or changed, walked up the head lock's
// own dependency lists (all features, all targets, the members' dev
// dependencies) to the members that depend on it. Throws when the change
// cannot be scoped; the caller then plans the whole workspace.
export function lockScope(baseText, headText, memberNames) {
  const base = parseCargoLock(baseText);
  const head = parseCargoLock(headText);
  if (base.header !== head.header) throw new Error("the lock header changed");
  if (JSON.stringify(base.others) !== JSON.stringify(head.others)) {
    throw new Error("a lock table other than [[package]] changed");
  }
  const body = (entry) => JSON.stringify(entry, Object.keys(entry).sort());
  const changed = [];
  for (const [key, entry] of head.entries) {
    const before = base.entries.get(key);
    if (!before || body(before) !== body(entry)) changed.push(key);
  }
  const removed = [...base.entries.keys()].filter((key) => !head.entries.has(key));
  if (changed.length === 0 && removed.length === 0) {
    throw new Error("the lock changed bytes but no package entry");
  }
  // A dependency is written as `name`, `name version` or `name version
  // (source)`, whichever is unique in the lock.
  const byName = new Map();
  for (const [key, entry] of head.entries) byName.set(entry.name, [...(byName.get(entry.name) ?? []), key]);
  const resolveDependency = (reference) => {
    const match = /^(\S+)(?: (\S+))?(?: \((.+)\))?$/.exec(reference);
    const candidates = (match ? byName.get(match[1]) ?? [] : []).filter((key) => {
      const entry = head.entries.get(key);
      return (!match[2] || entry.version === match[2]) && (!match[3] || entry.source === match[3]);
    });
    if (candidates.length !== 1) throw new Error(`lock dependency ${JSON.stringify(reference)} names ${candidates.length} entries`);
    return candidates[0];
  };
  const dependents = new Map();
  for (const [key, entry] of head.entries) {
    for (const reference of entry.dependencies ?? []) {
      const dependency = resolveDependency(reference);
      dependents.set(dependency, [...(dependents.get(dependency) ?? []), key]);
    }
  }
  // A removed entry is reached through the entries whose dependency lists
  // dropped it, which changed with it.
  const seen = new Set(changed);
  const queue = [...changed];
  for (let i = 0; i < queue.length; i += 1) {
    for (const dependent of dependents.get(queue[i]) ?? []) {
      if (!seen.has(dependent)) {
        seen.add(dependent);
        queue.push(dependent);
      }
    }
  }
  const members = [...seen]
    .map((key) => head.entries.get(key))
    .filter((entry) => !entry.source && memberNames.has(entry.name))
    .map((entry) => entry.name);
  if (members.length === 0) throw new Error("no workspace member depends on a changed lock entry");
  return { members: [...new Set(members)].sort(), changed: changed.sort(), removed: removed.sort() };
}

// The lock text on each side of the diff: the base revision's (or
// --base-lock's) and the head revision's (or the working tree's, for an
// explicit path list). Null when a side cannot be read.
function lockTexts(args) {
  const read = (rev) => {
    const result = spawnSync("git", ["show", `${rev}:Cargo.lock`], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    return result.status === 0 ? result.stdout : null;
  };
  const fromFile = (path) => {
    try {
      return readFileSync(resolve(root, path), "utf8");
    } catch {
      return null;
    }
  };
  if (args.baseLock) return { base: fromFile(args.baseLock), head: args.explicitPaths ? fromFile("Cargo.lock") : read(args.head) };
  if (args.explicitPaths || !args.base) return null;
  return { base: read(args.base), head: read(args.head) };
}

// The CI workflow and its classifier define every lane, so a change to them
// runs every lane they define, as the Rust lanes do through isGlobalPath.
function isLaneDefinitionPath(path) {
  return (
    path === ".github/workflows/ci.yml" ||
    path === "scripts/ci-cargo-lanes.mjs" ||
    path === "scripts/ci-cargo-lanes-selftest.mjs" ||
    path === "scripts/ci-hook-coverage.mjs" ||
    path === "scripts/ci-connect-composition.sh" ||
    path === "scripts/ci-verify-row-binaries.mjs" ||
    path === "scripts/ci-non-rust-readers.mjs" ||
    path === "scripts/ci-release-evidence.mjs" ||
    path === "scripts/ci-release-projection-selftest.mjs" ||
    path === "scripts/ci-push-base.mjs" ||
    path === "scripts/ci-push-plan-base.mjs" ||
    path === "scripts/ci-push-base-selftest.mjs" ||
    path === "scripts/release-projection-only.mjs" ||
    path === "scripts/release-version-pins.mjs" ||
    path === PRODUCTS_PATH ||
    path === "scripts/ci-products.mjs"
  );
}

// Paths whose change can alter the Bazel graph without touching Rust code:
// generated or hand-written BUILD files, Starlark, module and lock inputs,
// the BUILD generator and the modules and lists it reads, the Bazel
// toolchain and lane definitions, and every Cargo manifest and the lockfile
// (crate_universe reads them).
function isBazelGraphPath(path) {
  const base = path.split("/").pop();
  return (
    isLaneDefinitionPath(path) ||
    base === "BUILD.bazel" ||
    base === "BUILD" ||
    path.endsWith(".bzl") ||
    path === "MODULE.bazel" ||
    path === "MODULE.bazel.lock" ||
    path === ".bazelrc" ||
    path === ".bazelversion" ||
    path === ".bazelignore" ||
    path === "Cargo.lock" ||
    base === "Cargo.toml" ||
    path === "scripts/generate-bazel-rust-builds.mjs" ||
    path === "scripts/rust-source-text.mjs" ||
    path === "scripts/rust-test-selector.mjs" ||
    path === "scripts/non-shipping-features.json" ||
    path.startsWith("tools/bazel/") ||
    path.startsWith("tools/buildbuddy/")
  );
}

// Node-only example suites: examples/037-live-webrtc-web (Playwright
// Chromium) and the examples SDK suite, which links sdks/typescript and runs
// the Python SDK examples against a fake host. Markdown is not an input.
function isExamplesBrowserPath(path) {
  if (isLaneDefinitionPath(path)) return true;
  if (path.startsWith("sdks/typescript/") || path.startsWith("sdks/python/")) return true;
  return path.startsWith("examples/") && !/\.(md|mdx)$/.test(path);
}

// Example web suites: examples 031, 032 and 033 execute the sdks/web wasm
// runtime in Chromium, so the runtime build and its inputs select them along
// with the example sources. Markdown is not an input.
const EXAMPLE_WEB_DIRS = [
  "examples/031-wasm-mini-diplomacy-sh/",
  "examples/032-wasm-webcm-agent/",
  "examples/033-the-office-demo-sh/",
];
function isExampleWebPath(path) {
  if (isLaneDefinitionPath(path)) return true;
  if (
    path.startsWith("sdks/web/") ||
    path.startsWith("crates/meerkat-web-runtime/") ||
    path.startsWith("crates/meerkat-contracts/")
  ) {
    return true;
  }
  return EXAMPLE_WEB_DIRS.some((dir) => path.startsWith(dir)) && !/\.(md|mdx)$/.test(path);
}

// The typed governance gates (effect-authority, ownership-ledger, strict
// RMAT, strict seam inventory, machine-authority docs) run on the agent
// gate's governance paths (scripts/buildbuddy-agent-gate, is_governance_path):
// the machine-authority paths and these dogma documents; the runtime
// authority bypass audit runs on them too, and on every Rust change. The
// self-test keeps the two lists equal.
export const GOVERNANCE_DOC_PATTERNS = [
  ".claude/skills/meerkat-dogma-inquisition/*",
  "docs/architecture/meerkat-dogma.md",
  "docs/architecture/meerkat-dogma-commentary.md",
  "docs/internal/dogma-audits/*",
];
function isGovernanceDocPath(path) {
  return GOVERNANCE_DOC_PATTERNS.some((pattern) =>
    pattern.endsWith("/*") ? path.startsWith(pattern.slice(0, -1)) : path === pattern,
  );
}

// Paths whose change alters the compile graph of every package.
function isGlobalPath(path) {
  if (
    path === "Cargo.toml" ||
    path === "Cargo.lock" ||
    path === "rust-toolchain.toml" ||
    path === "rust-toolchain" ||
    path === "Makefile" ||
    path === ".config/nextest.toml" ||
    path === "scripts/repo-cargo" ||
    path === "scripts/rust-lane-doctor" ||
    path === "scripts/ci-cargo-lanes.mjs" ||
    path === "scripts/ci-cargo-lanes-selftest.mjs" ||
    path === "scripts/ci-hook-coverage.mjs" ||
    path === "scripts/ci-connect-composition.sh" ||
    path === "scripts/ci-verify-row-binaries.mjs" ||
    path === "scripts/ci-non-rust-readers.mjs" ||
    path === "scripts/ci-release-evidence.mjs" ||
    path === "scripts/ci-release-projection-selftest.mjs" ||
    path === "scripts/ci-push-base.mjs" ||
    path === "scripts/ci-push-plan-base.mjs" ||
    path === "scripts/ci-push-base-selftest.mjs" ||
    path === "scripts/release-projection-only.mjs" ||
    path === "scripts/release-version-pins.mjs" ||
    path === "scripts/rust-test-selector.mjs" ||
    path === "scripts/ci-pin-rust-toolchain-env" ||
    path === "scripts/ci-clippy-sccache-wrapper" ||
    path === "scripts/ci-release-asset-download" ||
    path === ".github/workflows/ci.yml" ||
    path === PRODUCTS_PATH ||
    path === "scripts/ci-products.mjs"
  ) {
    return true;
  }
  return (
    path.startsWith(".cargo/") ||
    path.startsWith("scripts/cargo-") ||
    // The setup every Rust lane runs: the toolchain, sccache, the mold linker
    // and the cargo tools (the last two fetch their releases with
    // scripts/ci-release-asset-download, above).
    path.startsWith(".github/actions/setup-rust-ci/") ||
    path.startsWith(".github/actions/setup-sccache-ci/") ||
    path.startsWith(".github/actions/setup-mold-ci/") ||
    path.startsWith(".github/actions/setup-cargo-tool-ci/")
  );
}

// A product's own build configuration: the files at its root that Clippy,
// rustfmt, Cargo or rustup read for a build of its crates (they read the
// file nearest to the crate or the working directory).
const PRODUCT_BUILD_CONFIG_FILES = ["clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml", "rust-toolchain.toml", "rust-toolchain"];
function isProductBuildConfigPath(path, products) {
  return products.some(
    (product) =>
      product.name !== CORE &&
      (PRODUCT_BUILD_CONFIG_FILES.some((file) => path === `${product.root}/${file}`) || path.startsWith(`${product.root}/.cargo/`)),
  );
}

function isRustSourcePath(path) {
  return path.endsWith(".rs") || path.endsWith("/Cargo.toml") || path === "Cargo.toml";
}

function runClassifier(script, paths) {
  if (paths.length === 0) return false;
  const result = spawnSync(join(root, script), ["--", ...paths], {
    cwd: root,
    encoding: "utf8",
  });
  if (result.status === 0) return true;
  if (result.status === 1) return false;
  throw new Error(
    `${script} failed (status ${result.status}): ${result.stderr || result.stdout || "no output"}`,
  );
}

// These warnings belong to the existing ratchets job. Never feed them into
// the release flags: a poster edit must not select TLC or a Rust build.
function ordinaryPrWarnings(paths) {
  function affected(script) {
    try {
      return runClassifier(script, paths);
    } catch {
      // A missing or broken classifier must not fail an ordinary PR's plan.
      // Run the advisory check. Required lanes still use runClassifier directly.
      console.error(`::warning::Could not classify with ${script}. Selecting its advisory check.`);
      return true;
    }
  }
  return {
    sdk:
      affected("scripts/generated-contract-ratchet-changed") ||
      paths.includes("scripts/verify-sdk-codegen-freshness") ||
      paths.includes("scripts/test_sdk_codegen_duplicate_names.py"),
    // Keep the trait sources and the scanned directory aligned with
    // TRAIT_SPECS and SRC in the verifier. Dependencies can enable methods
    // through feature unification, even from another crate's manifest.
    decorators: paths.some((p) =>
      p === "crates/meerkat-core/src/service/mod.rs" ||
      p === "crates/meerkat-mob/src/runtime/session_service.rs" ||
      p === "crates/meerkat-runtime/src/store/mod.rs" ||
      p === "meta/scripts/verify-session-service-decorators.py" ||
      (p.startsWith("meta/crates/meerkat-meta/src/") && p.endsWith(".rs")) ||
      p === "Cargo.toml" || p.endsWith("/Cargo.toml") || p === "Cargo.lock"),
    posters: affected("scripts/machine-posters-changed") || affected("scripts/machine-authority-changed"),
  };
}

// The `.rs` files under `dir`, in no particular order: `target`,
// `node_modules` and dot entries are skipped, and a directory that cannot be
// listed holds none.
function rustSourceFiles(dir) {
  const files = [];
  const stack = [dir];
  while (stack.length) {
    const current = stack.pop();
    let entries;
    try {
      entries = readdirSync(current, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      if (entry.name === "target" || entry.name === "node_modules" || entry.name.startsWith(".")) continue;
      const full = join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (entry.isFile() && entry.name.endsWith(".rs")) {
        files.push(full);
      }
    }
  }
  return files;
}

// The lines of one file: one more than its line feeds, counted in its bytes.
// That is the number of pieces its text splits into at "\n" (a line feed is
// one byte in UTF-8 and part of no other character), without decoding the
// file. Null for a file that cannot be read: rustc reports an unreadable
// source, not the planner.
function rustFileLines(path) {
  let bytes;
  try {
    bytes = readFileSync(path);
  } catch {
    return null;
  }
  let count = 1;
  for (let at = bytes.indexOf(10); at !== -1; at = bytes.indexOf(10, at + 1)) count += 1;
  return count;
}

// Only subtract standalone Cargo integration targets under tests/. Keep
// inline tests, build.rs and shared helpers in both hash partitions. Count
// each regular source once even when several targets use the same path.
function integrationTargetLines(pkg) {
  const dir = resolve(root, packageDir(pkg));
  const tests = new Set(
    pkg.targets
      .filter((target) => target.kind.includes("test") && normalizePath(relative(dir, target.src_path)).startsWith("tests/"))
      .map((target) => target.src_path),
  );
  for (const target of pkg.targets) {
    if (!target.kind.includes("test")) tests.delete(target.src_path);
  }
  let lines = 0;
  for (const file of rustSourceFiles(dir)) {
    if (tests.has(file)) lines += rustFileLines(file) ?? 0;
  }
  return lines;
}

const LINE_COUNT_CACHE_VERSION = 1;

// The file that keeps this checkout's line counts between plans.
function lineCountCachePath() {
  return resolve(selectorCacheDir("rust-line-counts"), `${createHash("sha256").update(root).digest("hex")}.json`);
}

// The Rust lines under each directory of `dirs` (pairs of a name and an
// absolute directory), by name. A count reads every Rust source under its
// directory, 252 MB over the combined workspace, and was half of a plan's
// time when every plan counted afresh. The counts are therefore kept in
// `cachePath` (the selectors' cache directory, one file per checkout), each
// under the listing it was taken from: every `.rs` file's path, size and
// modification and change times. A directory whose listing is unchanged is
// not read again; any other is counted and stored. Like the metadata cache,
// an entry is trusted by those file attributes. A count feeds the cost
// estimate that packs shards, never the selection of a lane. A directory
// with a file whose attributes or bytes cannot be read is counted every
// time, and a cache that cannot be read or written costs only the counting.
export function rustLineCounts(dirs, cachePath = lineCountCachePath()) {
  let stored = {};
  try {
    const cache = JSON.parse(readFileSync(cachePath, "utf8"));
    if (cache?.version === LINE_COUNT_CACHE_VERSION && cache.directories && typeof cache.directories === "object") {
      stored = cache.directories;
    }
  } catch {
    // No cache yet, or one that does not parse: every directory is counted.
  }
  const counts = new Map();
  const kept = {};
  let changed = false;
  for (const [name, dir] of dirs) {
    const files = rustSourceFiles(dir).sort();
    const listing = createHash("sha256");
    let listed = true;
    for (const file of files) {
      let stat;
      try {
        stat = statSync(file);
      } catch {
        listed = false;
        break;
      }
      listing.update(`${relative(dir, file)}\0${stat.size}\0${stat.mtimeMs}\0${stat.ctimeMs}\n`);
    }
    const key = listed ? listing.digest("hex") : null;
    const entry = Object.hasOwn(stored, dir) ? stored[dir] : undefined;
    if (key !== null && entry?.listing === key && Number.isInteger(entry.lines)) {
      counts.set(name, entry.lines);
      kept[dir] = entry;
      continue;
    }
    let lines = 0;
    let complete = key !== null;
    for (const file of files) {
      const count = rustFileLines(file);
      if (count === null) complete = false;
      else lines += count;
    }
    counts.set(name, lines);
    if (complete) kept[dir] = { listing: key, lines };
    changed = true;
  }
  if (changed || Object.keys(kept).length !== Object.keys(stored).length) {
    try {
      mkdirSync(resolve(cachePath, ".."), { recursive: true });
      const tmpPath = `${cachePath}.${process.pid}.tmp`;
      writeFileSync(tmpPath, JSON.stringify({ version: LINE_COUNT_CACHE_VERSION, directories: kept }));
      renameSync(tmpPath, cachePath);
    } catch {
      // The counts stand without the cache.
    }
  }
  return counts;
}

function shortName(name) {
  return name.startsWith("meerkat-") ? name.slice("meerkat-".length) : name;
}

// A feature suite's package flags: its package with its features, or, for a
// suite built `with` other packages, all of them and its features named by
// package (`--features <package>/<feature>`); then each selected member's
// test features (withTestFeatures). `byName` maps package names to cargo
// metadata packages (by default the workspace's own).
export function featureSuiteFlags(suite, byName = workspaceByName()) {
  const companions = suite.with ?? [];
  if (companions.length === 0) return withTestFeatures(`-p ${suite.package} --features ${suite.features.join(",")}`, byName);
  const packages = [suite.package, ...companions].map((name) => `-p ${name}`).join(" ");
  return withTestFeatures(
    `${packages} --features ${suite.features.map((feature) => `${suite.package}/${feature}`).join(",")}`,
    byName,
  );
}

// The workspace's packages by name, from cargo metadata, read once.
let workspaceByNameCache = null;
function workspaceByName() {
  workspaceByNameCache ??= new Map(workspacePackages(readMetadata()).map((pkg) => [pkg.name, pkg]));
  return workspaceByNameCache;
}

// A test row's package flags (`-p NAME ...`, an optional
// `--no-default-features` and `--features LIST`) with each selected
// member's test features (scripts/ci-products.mjs testFeaturesOf: its
// [package.metadata.meerkat.standalone-tests] features and `workspace-tests`
// when it declares that feature), which no dev-dependency turns on. They join
// the row's own list: bare beside a single `-p` whose list is bare, named by
// package otherwise (a bare name would reach every selected member that
// declares it). A row whose members have none is returned unchanged.
// Whole-workspace rows take the lane selection's test flags instead
// (ci-hook-coverage.mjs laneSelections).
export function withTestFeatures(flags, byName) {
  const tokens = flags.split(/\s+/).filter(Boolean);
  const names = [];
  let at = -1;
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if ((token === "-p" || token === "--package") && tokens[index + 1]) {
      names.push(tokens[++index]);
    } else if ((token === "--features" || token === "-F") && tokens[index + 1] && at < 0) {
      at = ++index;
    } else if (token !== "--no-default-features") {
      throw new Error(`test row flags hold ${token}, which withTestFeatures does not read: ${JSON.stringify(flags)}`);
    }
  }
  if (names.length === 0) throw new Error(`test row flags select no package: ${JSON.stringify(flags)}`);
  const list = at < 0 ? [] : tokens[at].split(",").filter(Boolean);
  const bare = names.length === 1 && list.every((feature) => !feature.includes("/"));
  const merged = [...list];
  for (const name of names) {
    const pkg = byName.get(name);
    if (!pkg) throw new Error(`test row selects unknown package ${name}`);
    for (const feature of testFeaturesOf(pkg)) {
      const spelled = bare ? feature : `${name}/${feature}`;
      if (!merged.includes(spelled)) merged.push(spelled);
    }
  }
  if (merged.length === list.length) return flags;
  if (at < 0) return [...tokens, "--features", merged.join(",")].join(" ");
  tokens[at] = merged.join(",");
  return tokens.join(" ");
}

// A feature suite's nextest filters: a suite built `with` other packages runs
// its own package's tests only, and a suite with known reds runs without
// them (`filter`), then runs the ones that are not intermittent on their own
// (`known_reds`), all of which must fail (`known_red_count` of them).
export function featureSuiteFilters(suite) {
  const scope = suite.with?.length ? `package(${suite.package})` : null;
  const tests = suite.knownReds?.tests ?? [];
  if (!scope && tests.length === 0) return {};
  const any = (entries) => entries.map((entry) => `test(=${entry.test})`).join(" | ");
  const within = (expression) => (scope ? `${scope} and ${expression}` : expression);
  if (tests.length === 0) return { filter: scope };
  const steady = tests.filter((entry) => !entry.intermittent);
  return {
    filter: within(`not (${any(tests)})`),
    ...(steady.length ? { known_reds: within(`(${any(steady)})`), known_red_count: steady.length } : {}),
  };
}

// A known-red list against its test-debt page: every entry names a test
// once, under a class heading of the page (its anchor), and every test the
// page lists (a bullet or a table row that opens with the test's path in
// backticks) is an entry under the same anchor. Throws on the first drift.
export function checkKnownRedsDoc(text, tests, docPath) {
  const listed = new Map();
  let anchor = null;
  for (const line of text.split("\n")) {
    const heading = /^## (.+)$/.exec(line);
    if (heading) {
      anchor = heading[1].trim().toLowerCase().replaceAll(/[^a-z0-9 -]/g, "").replaceAll(" ", "-");
      continue;
    }
    const named = /^(?:- |\| )`([a-z0-9_]+(?:::[a-z0-9_]+)+)`/.exec(line);
    if (!named) continue;
    if (anchor === null) throw new Error(`${docPath}: ${named[1]} is listed outside a class heading`);
    if (listed.has(named[1])) throw new Error(`${docPath}: ${named[1]} is listed twice`);
    listed.set(named[1], anchor);
  }
  const seen = new Set();
  for (const entry of tests) {
    if (seen.has(entry.test)) throw new Error(`known reds: ${entry.test} is listed twice`);
    seen.add(entry.test);
    const at = listed.get(entry.test);
    if (at === undefined) throw new Error(`known reds: ${entry.test} is not on ${docPath}`);
    if (at !== entry.anchor) {
      throw new Error(`known reds: ${entry.test} names #${entry.anchor}, but ${docPath} lists it under #${at}`);
    }
  }
  for (const [test, at] of listed) {
    if (!seen.has(test)) throw new Error(`${docPath}: ${test} (#${at}) is not a known red of its suite`);
  }
}

// In-crate documentation a crate compiles in (see the header): a reader of
// package scope whose .md or .mdx input lies in the reader's own crate
// directory. Another crate's reader of the same file is an ordinary reader.
export function compiledInDocKeys(entries, ownerOf) {
  return new Set(
    entries
      .filter((entry) => entry.scope === "package" && /\.(md|mdx)$/.test(entry.path) && ownerOf(entry.path) === entry.package)
      .map((entry) => `${entry.path}\0${entry.package}`),
  );
}

// Features whose tests need live-provider credentials: the live gates run
// them on demand, no CI lane does.
export const LIVE_ONLY_FEATURES = ["integration-real-tests", "openai-live-e2e"];

// The tests a reader row of a test target names that are #[ignore]d.
// `tests` are the names the inventory gives the reader, `texts` the target's
// sources. Returns { tests, reasons } (the number of named tests and their
// ignore reasons: the attribute's string, else a comment after it on its
// line, else "") when every named test is declared there with a test
// attribute and an ignore attribute of its own right above it, so the row
// would run nothing; null otherwise. It answers null wherever it cannot
// tell: a reader that names no test (a test made by a macro, or declared
// through an attribute this reading does not know, leaves no line it could
// count, so a whole target is never judged), a named test the sources do not
// declare, a function of that name without a test attribute right above it
// (one written over several lines included), an ignore under cfg_attr. A
// module the source walk does not reach is not read. A row that is not
// judged is planned as before.
const READER_TEST_ATTRIBUTE = /^[ \t]*#\[(?:[A-Za-z_][A-Za-z0-9_]*::)*(?:test|rstest|test_case)\b/;
const READER_IGNORE_ATTRIBUTE = /^[ \t]*#\[ignore(?:\s*=\s*"((?:[^"\\]|\\.)*)")?\s*\][ \t]*(?:\/\/+[ \t]*(.*?))?[ \t]*$/;
const READER_FN = /^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?(?:unsafe[ \t]+)?fn[ \t]+([A-Za-z_][A-Za-z0-9_]*)/;
export function readerRowIgnored(tests, texts) {
  if (!tests?.length) return null;
  const wanted = new Set(tests.map((test) => test.split("::").pop()));
  const judged = new Set();
  const reasons = [];
  let selected = 0;
  for (const text of texts) {
    const lines = text.split("\n");
    for (let index = 0; index < lines.length; index += 1) {
      const name = READER_FN.exec(lines[index])?.[1];
      if (!name || !wanted.has(name)) continue;
      // The attributes right above the function, with the comments between.
      let isTest = false;
      let ignored = null;
      for (let back = index - 1; back >= 0; back -= 1) {
        if (/^[ \t]*\/\//.test(lines[back])) continue;
        if (!/^[ \t]*#\[/.test(lines[back])) break;
        if (READER_TEST_ATTRIBUTE.test(lines[back])) isTest = true;
        const ignore = READER_IGNORE_ATTRIBUTE.exec(lines[back]);
        if (ignore) ignored = ignore[1] ?? ignore[2] ?? "";
      }
      // A function of a named test that this reading cannot call a test,
      // or a named test that runs.
      if (!isTest || ignored === null) return null;
      selected += 1;
      judged.add(name);
      reasons.push(ignored);
    }
  }
  if ([...wanted].some((name) => !judged.has(name))) return null;
  return { tests: selected, reasons: [...new Set(reasons)].sort() };
}

// The reader rows of a plan (see the header): for each reader selection
// (scripts/ci-non-rust-readers.mjs) the targets no other lane of the plan
// runs, as one integration-lane row. A pull request leaves the readers that
// compile meerkat-mob to the push (named in `deferred.reader_rows`). The
// push integration lane waits for ci.yml's stagger job (the rest wave), so a
// reader row, such as the whole-checkout one every push plans, never takes
// a runner before the long rows.
// `targetTexts(pkg, target)` gives a test target's sources (none when the
// caller cannot read them: no reader is then judged ignored).
export function readerRows({ selections, result, byName, heavyChain, deferToPush, deferred, compiledInDocs, unified, canary = null, entries = [], targetTexts = () => [] }) {
  const mainUnit = result.main_unit_shards.length > 0;
  // The unit lane of this plan runs the package's lib and bins (default
  // features): a pull request's unit lane, a push's main unit lane (every
  // package) or a release projection's reader unit rows.
  const unitRuns = (name) =>
    deferToPush
      ? result.unit_packages.includes(name)
      : mainUnit || result.unit_shards.some((shard) => shard.packages.includes(name));
  // A selected integration suite runs the package's test targets (all, or
  // the ones it names) with its features.
  const suiteRuns = (name, test, features) =>
    result.integration_suites.some((suite) => {
      if (suite.packages[0] !== name) return false;
      const words = suite.package_flags.split(" ");
      const suiteFeatures = words.includes("--features") ? words[words.indexOf("--features") + 1].split(",") : [];
      if (!features.every((feature) => suiteFeatures.includes(feature))) return false;
      const named = (suite.test_flags ?? "").split(" ").filter((_, i, all) => all[i - 1] === "--test");
      return named.length === 0 || (test !== null && named.includes(test));
    });
  // The push's closure-tests rows build each test-scope package with the
  // features a whole-workspace build resolves; Cargo drops a target whose
  // required features are off.
  const closureBuilds = (selection) => selection.features.every((feature) => unified.get(selection.package)?.has(feature));
  const notRun = [];
  const ignoredReaders = [];
  const wholeLibrary = [];
  const rows = [];
  for (const selection of selections) {
    // Documentation the package compiles in selects the package like its
    // code (see the header): its own lanes run it.
    if (selection.reads.every((key) => compiledInDocs.has(`${key}\0${selection.package}`))) continue;
    const pkg = byName.get(selection.package);
    const colon = selection.target.indexOf(":");
    const kind = colon < 0 ? selection.target : selection.target.slice(0, colon);
    const name = colon < 0 ? null : selection.target.slice(colon + 1);
    if (name !== null && !pkg.targets.some((target) => target.name === name && target.kind.includes(kind))) {
      throw new Error(`the non-Rust reader inventory names unknown target ${selection.target} of ${selection.package}`);
    }
    // Cargo refuses --lib for a package without a library.
    if (kind === "lib" && !targetFlags([pkg], { tests: false }).includes("--lib")) {
      throw new Error(`the non-Rust reader inventory names the library of ${selection.package}, which has none`);
    }
    // Library, binary or build-script code is reached by every test.
    const whole = selection.scope === "package" || kind === "build";
    const label = `${shortName(selection.package)}:${whole ? "package" : selection.target}`;
    // A reader keyed only by the whole checkout is a live audit that every
    // path selects: a pull request leaves it to the push, whose
    // closure-tests rows run its package's test targets with the features
    // they build. A test target that needs other features gets a row there.
    if (selection.reads.every((key) => key === WHOLE_CHECKOUT || compiledInDocs.has(`${key}\0${selection.package}`))) {
      if (deferToPush || kind !== "test" || closureBuilds(selection) || suiteRuns(selection.package, name, selection.features)) continue;
    }
    if (selection.features.some((feature) => LIVE_ONLY_FEATURES.includes(feature))) {
      notRun.push(label);
      continue;
    }
    // Every test the reader names is #[ignore]d (readerRowIgnored):
    // no row here, on the push or in its closure-tests rows runs it, so
    // the plan names the reader instead of planning or deferring it.
    if (!whole && kind === "test") {
      const target = pkg.targets.find((entry) => entry.name === name && entry.kind.includes("test"));
      const ignored = readerRowIgnored(selection.tests, target ? targetTexts(pkg, target) : []);
      if (ignored) {
        ignoredReaders.push(`${label} (ignored: ${ignored.reasons.map((reason) => reason || "no reason given").join("; ")})`);
        continue;
      }
    }
    const unitCovered = selection.features.length === 0 && unitRuns(selection.package);
    let targets;
    let testsDeferred = false;
    let tests = selection.tests;
    if (whole) {
      // Its lib and bins run here (the unit lanes' targets: only the kinds
      // the package has, since Cargo refuses --lib for a package without a
      // library). Its test targets run in the push's closure-tests rows,
      // which run them the way the hook does (the canary partitions, the
      // profile, the stack), when they build the reader's features; a pull
      // request leaves them there and names them, unless a selected
      // integration suite runs them. A push whose closure-tests rows do not
      // build the reader's features runs them here (Cargo's --tests skips a
      // target whose required features are off).
      const testsRun = suiteRuns(selection.package, null, selection.features) || (!deferToPush && closureBuilds(selection));
      if (deferToPush) testsDeferred = !testsRun;
      targets = testsRun || deferToPush ? (unitCovered ? [] : targetFlags([pkg], { tests: false })) : ["--tests"];
    } else if (kind === "lib") {
      targets = unitCovered ? [] : ["--lib"];
    } else if (kind === "bin") {
      targets = unitCovered ? [] : ["--bin", name];
    } else if (kind === "test") {
      const testRuns = suiteRuns(selection.package, name, selection.features) || (!deferToPush && closureBuilds(selection));
      targets = testRuns ? [] : ["--test", name];
      // The nested-Cargo canaries (CANARY_TEST_GROUP) outlast a reader row's
      // hung-test kill: they run only in the push's closure-tests rows, one
      // count partition each. A reader row runs the binary's other named
      // tests; a pull request names the canaries as left to the push.
      if (targets.length > 0 && canary && name === canary.binary) {
        const others = (tests ?? []).filter((test) => !test.startsWith(canary.prefix));
        if (tests === null || others.length < tests.length) {
          if (deferToPush) deferred.reader_rows.push(`${label} canaries`);
          tests = others;
          if (others.length === 0) targets = [];
        }
      }
    } else if (kind === "example") {
      // An example program reads its inputs when run, which no CI lane does;
      // only the tests an example target holds run here.
      targets = tests?.length ? ["--example", name] : [];
    } else {
      throw new Error(`internal error: reader target ${selection.target} of ${selection.package}`);
    }
    if (deferToPush && heavyChain.has(selection.package)) {
      if (targets.length > 0 || testsDeferred) deferred.reader_rows.push(label);
      continue;
    }
    if (testsDeferred) deferred.reader_rows.push(`${label} test targets`);
    if (targets.length === 0) continue;
    const flags = `-p ${selection.package}${selection.features.length ? ` --features ${selection.features.join(",")}` : ""}`;
    // A row that builds the library test binary of a package whose library
    // tests compile in parts (UNIT_SPLIT_PACKAGES) builds parts of it, as
    // that package's unit rows do, never the whole binary: a row with named
    // tests the parts its inventory entries' sources are placed in, each
    // with the tests of the entries placed there; a row without (its whole
    // target) every part, as the unit lane's own part rows. A row that
    // cannot be placed keeps the whole binary and the plan names it
    // (reader_whole_library).
    const mine = entries.filter((entry) => entry.package === selection.package && entry.target === selection.target && selection.reads.includes(entry.path));
    const planned = readerSplitRows({ packageName: selection.package, pkg, targets, tests, entries: mine });
    if (planned?.whole) {
      wholeLibrary.push(`${label} (${planned.whole})`);
    } else if (planned) {
      for (const row of planned.rows) {
        rows.push({
          name: `reader ${label} part ${row.part} of ${planned.split.parts}`,
          packages: [selection.package],
          package_flags: withTestFeatures(withRowFeatures(flags, row.features), byName),
          test_flags: [...row.targets, ...(row.filter ? ["-E", row.filter] : [])].join(" "),
          targets: row.targets,
          filtered: row.filter !== null,
          reads: selection.paths,
        });
      }
      continue;
    }
    const filter = tests?.length ? ["-E", `test(/(^|::)(${tests.join("|")})$/)`] : [];
    rows.push({
      name: `reader ${label}`,
      packages: [selection.package],
      package_flags: withTestFeatures(flags, byName),
      test_flags: [...targets, ...filter].join(" "),
      targets,
      filtered: filter.length > 0,
      reads: selection.paths,
    });
  }
  // A row without a filter that runs a package's lib, bins or tests subsumes
  // the narrower rows of the same package and features.
  const runs = (targets) => {
    const set = new Set();
    targets.forEach((word, index) => {
      if (word === "--tests") ["--lib", "--bins", "--tests"].forEach((target) => set.add(target));
      else if (["--lib", "--bins"].includes(word)) set.add(word);
      else if (["--bin", "--test", "--example"].includes(targets[index - 1])) set.add(`${targets[index - 1]} ${word}`);
    });
    return set;
  };
  const coveredBy = (target, wide) =>
    wide.has(target) ||
    (target.startsWith("--bin ") && wide.has("--bins")) ||
    (target.startsWith("--test ") && wide.has("--tests"));
  result.reader_not_run = [...new Set(notRun)].sort();
  result.reader_ignored = [...new Set(ignoredReaders)].sort();
  result.reader_whole_library = [...new Set(wholeLibrary)].sort();
  const unique = [...new Map(rows.map((row) => [`${row.package_flags}\0${row.test_flags}`, row])).values()];
  return unique
    .filter((row) => {
      const mine = runs(row.targets);
      return !unique.some((wide) => {
        if (wide === row || wide.filtered || wide.package_flags !== row.package_flags) return false;
        const theirs = runs(wide.targets);
        const widerOrEqual = [...mine].every((target) => coveredBy(target, theirs));
        const narrowerOrEqual = [...theirs].every((target) => coveredBy(target, mine));
        return widerOrEqual && (row.filtered || !narrowerOrEqual);
      });
    })
    .map(({ targets, filtered, ...row }) => row);
}

// Longest-processing-time first bin packing of packages into at most
// `maxShards` lanes by Rust line count. Deterministic: ties break by name.
function packShards(pkgs, weights, maxShards, model = null) {
  const sorted = [...pkgs].sort((a, b) => weights.get(b) - weights.get(a) || a.localeCompare(b));
  const shardCount = Math.min(maxShards, sorted.length);
  const bins = Array.from({ length: shardCount }, () => ({ packages: [], weight: 0 }));
  for (const pkg of sorted) {
    bins.sort((a, b) => a.weight - b.weight || a.packages.length - b.packages.length);
    bins[0].packages.push(pkg);
    bins[0].weight += weights.get(pkg);
  }
  return bins
    .filter((bin) => bin.packages.length > 0)
    .map((bin) => {
      const names = [...bin.packages].sort();
      // Label by the heaviest member so a lane reads as what dominates it.
      const heaviest = [...names].sort((a, b) => weights.get(b) - weights.get(a) || a.localeCompare(b))[0];
      const label = names.length === 1
        ? shortName(names[0])
        : `${shortName(heaviest)}+${names.length - 1}`;
      const shard = {
        name: label,
        packages: names,
        package_flags: names.map((name) => `-p ${name}`).join(" "),
        estimated_cost: bin.weight,
      };
      if (model) {
        // A lane compiles each dependency once, so the graph term uses the
        // union of the shard's dependency closures, not their sum.
        const union = new Set();
        let lines = 0;
        for (const name of names) {
          lines += model.lines.get(name);
          for (const dep of model.closures.get(name)) union.add(dep);
        }
        shard.estimated_minutes = estimatedMinutes(lines + LINK_COST_PER_DEP * union.size);
      }
      return shard;
    })
    .sort((a, b) => b.estimated_cost - a.estimated_cost || a.name.localeCompare(b.name));
}

// The members of a UNIT_ROWS_APART rule: `builds` itself and every package
// other than `keep` whose unit lane's build closure holds `builds` (a
// package's closure does not hold the package).
function unitRowsApartMembers(rule, names, closures) {
  return names.filter((name) => name !== rule.keep && (name === rule.builds || closures.get(name)?.has(rule.builds)));
}

// A UNIT_ROWS_APART rule names two workspace packages, and `keep`'s own unit
// build does not compile `builds`: if it did, `builds` would compile beside
// `keep`'s unit test in every row, and keeping the members out of that row
// would guard nothing while the plan still looked guarded.
export function checkUnitRowsApart(names, closures) {
  for (const rule of UNIT_ROWS_APART) {
    for (const name of [rule.keep, rule.builds]) {
      if (!names.includes(name)) throw new Error(`UNIT_ROWS_APART names unknown package ${name}`);
    }
    if (closures.get(rule.keep)?.has(rule.builds)) {
      throw new Error(
        `UNIT_ROWS_APART: ${rule.keep}'s own unit build compiles ${rule.builds}, so keeping other packages out of its row guards nothing`,
      );
    }
  }
}

// The packed unit rows with each UNIT_ROWS_APART rule applied: a row holding
// `keep` and members that build `builds` becomes the row without them and
// the members' own row (one row while it models under the packing cap: they
// all build `builds`, once together).
function unitRowsApart(shards, weights, model) {
  return shards.flatMap((shard) => {
    for (const rule of UNIT_ROWS_APART) {
      if (!shard.packages.includes(rule.keep)) continue;
      const apart = unitRowsApartMembers(rule, shard.packages, model.closures);
      if (apart.length === 0) continue;
      const rest = shard.packages.filter((name) => !apart.includes(name));
      return [
        ...unitRowsApart(packShards(rest, weights, 1, model), weights, model),
        ...packWithinBudget(apart, weights, 1, model),
      ];
    }
    return [shard];
  });
}

// A unit row's package flags with more features of its one package: joined
// to the row's own `--features` list, or added as one.
function withRowFeatures(flags, features) {
  const tokens = flags.split(/\s+/).filter(Boolean);
  const at = tokens.indexOf("--features");
  if (at < 0) return [...tokens, "--features", features.join(",")].join(" ");
  tokens[at + 1] = [...tokens[at + 1].split(",").filter(Boolean), ...features].join(",");
  return tokens.join(" ");
}

// The unit rows with each UNIT_SPLIT_PACKAGES package in parts: a packed row
// holding one becomes the row without it and its part rows; a row of the
// package alone (its own row, or one of its feature suites) becomes its part
// rows. A part row is the row with `--features <split>,<part>k` added; its
// name holds no slash (see partitionRows). `unit_part` is the part's number:
// the rows after the first leave the package's bin targets to the first.
function unitRowsSplit(rows, weights, model) {
  return rows.flatMap((row) => {
    const split = UNIT_SPLIT_PACKAGES.find((entry) => row.packages.includes(entry.package));
    if (!split) return [row];
    if (row.packages.length > 1) {
      const rest = row.packages.filter((name) => name !== split.package);
      return [
        ...unitRowsSplit(packShards(rest, weights, 1, model), weights, model),
        ...unitRowsSplit(packShards([split.package], weights, 1, model), weights, model),
      ];
    }
    if (row.partition) throw new Error(`unit row ${row.name} is partitioned and split: ${split.package} is in both lists`);
    return Array.from({ length: split.parts }, (_, index) => {
      const features = [split.split, `${split.part}${index + 1}`];
      const own = unitPartFilter(split, index + 1);
      const filter = own && row.filter ? `(${row.filter}) and (${own})` : own ?? row.filter;
      return {
        ...row,
        name: `${row.name} part ${index + 1} of ${split.parts}`,
        package_flags: withRowFeatures(row.package_flags, features),
        ...(row.features ? { features: [...row.features, ...features] } : {}),
        ...(filter ? { filter } : {}),
        unit_part: index + 1,
      };
    });
  });
}

// A split package's part list (its `list` file, written and checked by
// scripts/unit-test-parts.py): the module paths of the unit-test modules
// gated to each part. It must describe the split the planner runs.
const unitPartLists = new Map();
export function unitPartList(split) {
  if (!unitPartLists.has(split.package)) {
    const list = JSON.parse(readFileSync(resolve(root, split.list), "utf8"));
    const said = [list.package, list.split_feature, list.part_feature_prefix, list.parts];
    const planned = [split.package, split.split, split.part, split.parts];
    if (JSON.stringify(said) !== JSON.stringify(planned)) {
      throw new Error(`${split.list} describes ${JSON.stringify(said)}; the planner splits ${JSON.stringify(planned)}`);
    }
    const parts = Array.from({ length: split.parts }, (_, index) => String(index + 1));
    if (JSON.stringify(Object.keys(list.modules ?? {})) !== JSON.stringify(parts)) {
      throw new Error(`${split.list} must list modules for exactly the parts ${parts.join(", ")}`);
    }
    const seen = new Set();
    for (const part of parts) {
      const modules = list.modules[part];
      if (!Array.isArray(modules) || modules.length === 0) throw new Error(`${split.list} lists no module for part ${part}`);
      for (const module of modules) {
        if (typeof module !== "string" || !/^[A-Za-z_][A-Za-z0-9_]*(::[A-Za-z_][A-Za-z0-9_]*)*$/.test(module)) {
          throw new Error(`${split.list} part ${part} holds ${JSON.stringify(module)}, which is not a module path`);
        }
        if (seen.has(module)) throw new Error(`${split.list} lists ${module} twice`);
        seen.add(module);
      }
    }
    unitPartLists.set(split.package, list);
  }
  return unitPartLists.get(split.package);
}

// The tests a part row runs. An ungated test module compiles in every part,
// so its tests would run once per part: the first part runs every test it
// compiles (its own modules and everything ungated, no filter), and each
// other part runs the tests under its own modules only. Together the parts
// run each unit test once.
function unitPartFilter(split, part) {
  if (part === 1) return null;
  return `test(/^(${unitPartList(split).modules[String(part)].join("|")})::/)`;
}

// The parts of a split package's library test binary that hold the tests
// reading through `sources` (repository paths of Rust files: a reader
// inventory entry's). A source file stands for a module (src/a/b.rs and
// src/a/b/mod.rs are a::b; the library's root file is the crate): its parts
// are the parts whose listed modules lie at or under that module, or over it
// (a listed module over the file gates all of it). Failing those, the parts
// of a listed module that carries the file's name (a module declared
// elsewhere with `#[path]`). A source with none of these
// holds only ungated tests, which every part compiles and the first
// part's rows run: part 1. The module is read from the file's path and name
// alone, not from the declarations: the reader guard
// (scripts/ci-non-rust-readers-guard.mjs), which walks the crate's modules,
// checks every named test against the parts this returns, and fails a row
// placed where its tests do not compile.
// Returns { parts: [k, ...] } in order, or { whole: <reason> } when a source
// cannot be placed (it lies outside the library's source directory): a row
// for it keeps the whole binary.
export function readerLibraryParts(split, pkg, sources) {
  const lib = pkg.targets.find((target) => LIBRARY_KINDS.some((kind) => target.kind.includes(kind)));
  if (!lib?.src_path) return { whole: `${split.package} has no library source` };
  const rootFile = normalizePath(relative(root, lib.src_path));
  const dir = rootFile.slice(0, rootFile.lastIndexOf("/"));
  if (sources.length === 0) return { whole: "its inventory entry lists no source" };
  const listed = Object.entries(unitPartList(split).modules);
  const parts = new Set();
  for (const source of sources) {
    if (!source.startsWith(`${dir}/`) || !source.endsWith(".rs")) return { whole: `${source} is outside ${dir}` };
    const words = source === rootFile ? [] : source.slice(dir.length + 1, -".rs".length).split("/");
    if (words.at(-1) === "mod") words.pop();
    const module = words.join("::");
    const partsOf = (holds) => listed.filter(([, modules]) => modules.some(holds)).map(([part]) => Number(part));
    let own = partsOf((name) => module === "" || name === module || name.startsWith(`${module}::`) || module.startsWith(`${name}::`));
    // A module declared elsewhere with `#[path = "<file>"]` is listed under
    // the module that declares it, and keeps the file's name (src/x_tests.rs
    // as a::x_tests): a listed module with a name of its path equal to the
    // file's.
    if (own.length === 0 && words.length > 0) own = partsOf((name) => name.split("::").includes(words.at(-1)));
    for (const part of own.length > 0 ? own : [1]) parts.add(part);
  }
  return { parts: [...parts].sort((a, b) => a - b) };
}

// The parts of a split package's library test binary that hold an inventory
// entry's named tests: the parts the entry states (`parts`, for a source the
// path reading below cannot place: the parent of gated modules of several
// parts, say), else the parts its sources are read into
// (readerLibraryParts). The reader guard checks either against the gates.
export function readerEntryParts(split, pkg, entry) {
  if (!entry.parts?.length) return readerLibraryParts(split, pkg, entry.sources);
  const beyond = entry.parts.find((part) => part > split.parts);
  if (beyond !== undefined) {
    throw new Error(`the non-Rust reader inventory row "${entry.path}" states part ${beyond} of ${split.package}, whose library tests compile in ${split.parts} parts`);
  }
  return { parts: [...entry.parts].sort((a, b) => a - b) };
}

// The part rows of a reader row that builds a split package's library test
// binary (`targets` hold --lib): Map of part to the test names its row
// selects, or to null for a row that runs the part's whole share (the unit
// lane's own filter). `tests` are the row's named tests (null or empty: the
// whole target), `entries` the inventory entries that selected the row.
// Returns { parts } or { whole: <reason> } (see readerLibraryParts): a row
// is never given a part its tests were not placed in.
function readerPartRows(split, pkg, targets, tests, entries) {
  if (targets.includes("--tests")) return { whole: "its test targets run in the same row" };
  if (!tests?.length) return { parts: new Map(Array.from({ length: split.parts }, (_, index) => [index + 1, null])) };
  const parts = new Map();
  for (const entry of entries) {
    if (!entry.tests?.length) continue;
    const placed = readerEntryParts(split, pkg, entry);
    if (placed.whole) return placed;
    for (const part of placed.parts) parts.set(part, [...new Set([...(parts.get(part) ?? []), ...entry.tests])].sort());
  }
  const named = new Set([...parts.values()].flat());
  const unplaced = tests.filter((test) => !named.has(test));
  if (unplaced.length > 0) return { whole: `no inventory entry names the test ${unplaced.join(", ")}` };
  return { parts: new Map([...parts].sort(([a], [b]) => a - b)) };
}

// What a reader row that would build a package's library test binary runs
// instead when that binary compiles in parts (UNIT_SPLIT_PACKAGES): null for
// any other row; { whole: <reason> } for one that keeps the whole binary;
// else { split, rows }, one row per part: its number, the features it adds
// (the split's and the part's), its targets (only the first part keeps the
// package's bin targets, see unitRowsSplit) and its nextest filter (the
// named tests placed in the part, or the part's own share, or none). The
// planner's reader rows and the local selection (scripts/affected-tests.mjs)
// both read it, so they run the same builds.
export function readerSplitRows({ packageName, pkg, targets, tests, entries }) {
  const split = UNIT_SPLIT_PACKAGES.find((entry) => entry.package === packageName);
  if (!split || !targets.some((word) => word === "--lib" || word === "--tests")) return null;
  const placed = readerPartRows(split, pkg, targets, tests, entries);
  if (placed.whole) return placed;
  return {
    split,
    rows: [...placed.parts].map(([part, names]) => ({
      part,
      features: [split.split, `${split.part}${part}`],
      targets: part === 1 ? targets : ["--lib"],
      filter: names ? `test(/(^|::)(${names.join("|")})$/)` : unitPartFilter(split, part),
    })),
  };
}

// A split package's features leave test modules out of a test build and must
// reach no other build: the package declares exactly `split` and `part1` to
// `part<parts>`, none of them in its default set or forwarded by another
// feature, and no workspace package requests one through a dependency.
export function checkUnitSplitPackages(byName, packages) {
  for (const split of UNIT_SPLIT_PACKAGES) {
    const pkg = byName.get(split.package);
    if (!pkg) throw new Error(`unit split names unknown package ${split.package}`);
    if (!Number.isInteger(split.parts) || split.parts < 2) throw new Error(`unit split of ${split.package} needs at least two parts`);
    // A subset is a filtered harness. It must be as inert as a numbered
    // part and never leak into ordinary rows through feature unification.
    // The planner also reads older checkouts (e.g. the scratch worktree
    // in the cross-crate link test). The lanes self-test requires every
    // declared subset in this checkout, the planner guards any it sees.
    const subsets = (split.subsets ?? []).filter((feature) => Object.hasOwn(pkg.features, feature));
    const wanted = [split.split, ...Array.from({ length: split.parts }, (_, index) => `${split.part}${index + 1}`), ...subsets];
    const declared = Object.keys(pkg.features).filter((feature) => feature === split.split || feature.startsWith(split.part) || subsets.includes(feature));
    if (declared.sort().join(",") !== [...wanted].sort().join(",")) {
      throw new Error(`unit split of ${split.package} needs exactly the features ${wanted.join(", ")}; the package declares ${declared.join(", ") || "none of them"}`);
    }
    const names = new Set(wanted);
    for (const [feature, enables] of Object.entries(pkg.features)) {
      if (names.has(feature)) {
        if (enables.length > 0) throw new Error(`${split.package} feature ${feature} must enable nothing (it only leaves test modules out); it enables ${enables.join(", ")}`);
        continue;
      }
      const forwarded = enables.filter((entry) => names.has(entry));
      if (forwarded.length > 0) {
        throw new Error(`${split.package} feature ${feature} enables ${forwarded.join(", ")}: a unit split feature is named by a unit row only${feature === "default" ? ", never by the default set" : ""}`);
      }
    }
    for (const other of packages) {
      for (const dep of other.dependencies) {
        const requested = dep.name === split.package ? (dep.features ?? []).filter((feature) => names.has(feature)) : [];
        if (requested.length > 0) {
          throw new Error(`${other.name} requests ${split.package}/${requested.join(",")} through a dependency: a unit split feature is named by a unit row only`);
        }
      }
    }
  }
}

// The lane script's kind(lib) lane: the one a plan without a lib row leaves
// to the push-to-main and nightly unit lanes.
function hookLibLane(hook) {
  const lanes = hook.lanes.filter((lane) => lane.filter === "kind(lib)");
  if (lanes.length !== 1) {
    throw new Error(`${HOOK_SCRIPT}: expected one kind(lib) lane to leave the lib tests to, found ${lanes.length}`);
  }
  return lanes[0];
}

// The canary test group's binary and test-name prefix, from the one
// `[[profile.default.overrides]]` entry that assigns CANARY_TEST_GROUP (the
// default profile's overrides apply to every profile). Its filter must be
// `binary(NAME) and test(/^PREFIX/)`; any other shape fails the plan rather
// than splitting the wrong tests. No such entry: no canary rows.
function canaryGroup(nextestText) {
  const entries = [];
  let section = null;
  let entry = null;
  for (const raw of nextestText.split("\n")) {
    const line = raw.trim();
    const header = /^\[\[?([^\]]+)\]\]?$/.exec(line);
    if (header) {
      section = header[1];
      entry = section === "profile.default.overrides" ? {} : null;
      if (entry) entries.push(entry);
      continue;
    }
    const pair = /^(filter|test-group)\s*=\s*'([^']*)'\s*(#.*)?$/.exec(line);
    if (entry && pair) entry[pair[1]] = pair[2];
  }
  const assigned = entries.filter((candidate) => candidate["test-group"] === CANARY_TEST_GROUP);
  if (assigned.length === 0) return null;
  if (assigned.length > 1) throw new Error(`${assigned.length} default overrides assign test group ${CANARY_TEST_GROUP}; expected one`);
  const shape = /^binary\(([A-Za-z0-9_]+)\) and test\(\/\^([A-Za-z0-9_]+)\/\)$/.exec(assigned[0].filter ?? "");
  if (!shape) {
    throw new Error(`test group ${CANARY_TEST_GROUP} filter ${JSON.stringify(assigned[0].filter)} is not binary(NAME) and test(/^PREFIX/)`);
  }
  return { binary: shape[1], prefix: shape[2] };
}

// The number of #[test] / #[tokio::test] functions in a test source whose
// names start with `prefix`.
function countCanaryTests(source, prefix) {
  const pattern = new RegExp(
    `#\\[(?:tokio::)?test(?:\\([^)]*\\))?\\]\\s*(?:#\\[[^\\]]*\\]\\s*)*(?:async\\s+)?fn\\s+${prefix}[A-Za-z0-9_]*\\s*\\(`,
    "g",
  );
  return (source.match(pattern) ?? []).length;
}

// The hook-parity rows for the test scope (see the header). Every Core row
// but HeadCanonical selects Core's whole workspace (`--workspace` and an
// `--exclude` for every other product's package, the hook's own selection)
// and names only its own targets: Cargo then resolves features exactly as
// the hook's single build does, and builds only those targets' graphs, so a
// row's compilation units are the hook's own. Measured with cargo's unit
// graph on b45c8e60 (Core alone): `--workspace --test ...` rows 472/472 and
// 380/380 units identical to the hook's, `--workspace --lib` 572/572;
// package-scoped rows differed in 31-39 units (dependency features). A
// product's rows select exactly that product's packages (`-p` each), its own
// workspace's resolution. `laneFeatures` holds each member's features under
// its own product's selection; `selections` the selections' flags.
function hookParityRows({ scope, byName, laneFeatures, selections, model, maxTestRows, nextestText, hook, libRowRunner, productOf = () => "core", productStack = () => null, excluded = new Set(), excludedTests = [] }) {
  const rows = [];
  // A row's selection: its product's lane selection with that selection's
  // test features (the members' test features, which every test build passes).
  const flagsOf = (product) => {
    const selection = selections.selections.get(product);
    if (!selection) throw new Error(`no lane selection for product ${product}`);
    return selection.testFlags;
  };
  const testTargets = (name) =>
    byName.get(name).targets.filter((target) => target.kind.length === 1 && target.kind[0] === "test");
  const hookBuilt = (name, target) =>
    target.test !== false && (target["required-features"] ?? []).every((feature) => laneFeatures.get(name)?.has(feature));
  const hasLib = (name) =>
    byName.get(name).targets.some((target) => target.test !== false && target.kind.some((kind) => LIB_TARGET_KINDS.has(kind)));

  // Lib tests: one row, on the runner that can build it in time (none
  // given: the plan leaves the kind(lib) lane to the unit lanes). Core's
  // `--workspace --lib` builds every Core member's lib test; no stable
  // selection builds fewer under the same resolution, so the scope narrows
  // what runs, not what builds. The filter keeps the hook's own kind(lib)
  // (proc-macro crates' tests are not in it) and the scope's packages. The
  // products' lib tests run in the main unit lane's product rows.
  const libPackages = libRowRunner ? scope.filter((name) => productOf(name) === "core" && hasLib(name)) : [];
  if (libPackages.length > 0) {
    const everyLib = [...byName.keys()].filter((name) => productOf(name) === "core" && hasLib(name));
    const filter = libPackages.length === everyLib.length
      ? "kind(lib)"
      : `kind(lib) & (${libPackages.map((name) => `package(${name})`).join(" | ")})`;
    rows.push({
      name: "lib",
      lane: "lib",
      product: "core",
      runner: libRowRunner,
      packages: libPackages,
      package_flags: flagsOf("core"),
      test_flags: "--lib",
      profile: CLOSURE_LIB_PROFILE,
      filter,
      binaries: [...libPackages],
      no_tests: closureNoTests(libPackages),
      rust_min_stack: HOOK_TEST_STACK,
    });
  }

  // Integration tests: every hook-built tests/*.rs target name in scope that
  // the fast selection keeps. Under --workspace, `--test NAME` selects that
  // name in every member, so a name is one unit with all of its binaries;
  // a name a member cannot build would make Cargo refuse the row.
  const keep = parseFilter(profileFilter(nextestText, CLOSURE_TEST_PROFILE));
  const allNames = [...byName.keys()].sort();
  const home = new Map();
  for (const name of scope) {
    for (const target of testTargets(name)) {
      if (!hookBuilt(name, target) || !keep({ kind: "test", binary: target.name, package: name })) continue;
      // A binary no hosted runner can judge gets no row (the plan names it).
      if (excluded.has(`${name}::${target.name}`)) continue;
      if (!home.has(target.name)) home.set(target.name, name);
    }
  }
  const binariesOf = (test) => {
    const owners = allNames.filter((name) => {
      const target = testTargets(name).find((candidate) => candidate.name === test);
      if (!target) return false;
      if (!hookBuilt(name, target)) {
        throw new Error(`test target name ${test} is hook-built in ${home.get(test)} but not in ${name}; --test ${test} would make Cargo refuse the row`);
      }
      return true;
    });
    // `--workspace --test NAME` runs every member's target of that name, so
    // a name two products share would put both in one row.
    const owningProducts = [...new Set(owners.map(productOf))];
    if (owningProducts.length > 1) {
      throw new Error(`test target name ${test} belongs to ${owningProducts.join(" and ")} (${owners.join(", ")}); one row would run both products' binaries, so rename one`);
    }
    return owners.map((name) => `${name}::${test}`);
  };
  const byHome = new Map();
  for (const [test, name] of home) byHome.set(name, [...(byHome.get(name) ?? []), test]);
  // The nested-Cargo canaries' binary (CANARY_TEST_GROUP) leaves the packed
  // units for count-partitioned rows of its own, one per canary.
  const canary = canaryGroup(nextestText);
  let canaryRows = null;
  if (canary && home.has(canary.binary)) {
    const owner = home.get(canary.binary);
    const target = testTargets(owner).find((candidate) => candidate.name === canary.binary);
    const source = target?.src_path && existsSync(target.src_path) ? readFileSync(target.src_path, "utf8") : "";
    const count = countCanaryTests(source, canary.prefix);
    if (count >= 2) {
      byHome.set(owner, byHome.get(owner).filter((test) => test !== canary.binary));
      if (byHome.get(owner).length === 0) byHome.delete(owner);
      canaryRows = { owner, test: canary.binary, count };
    }
  }
  const units = [];
  for (const [name, tests] of [...byHome].sort(([a], [b]) => a.localeCompare(b))) {
    tests.sort();
    const parts = Math.ceil(tests.length / CLOSURE_TESTS_PER_ROW);
    for (let index = 0; index < parts; index += 1) {
      const slice = tests.slice(
        Math.floor((index * tests.length) / parts),
        Math.floor(((index + 1) * tests.length) / parts),
      );
      units.push({
        package: name,
        product: productOf(name),
        part: parts > 1 ? ` ${index + 1}/${parts}` : "",
        tests: slice,
        weight: model.lines.get(name) + LINK_COST_PER_DEP * model.closures.get(name).size + TEST_TARGET_COST * slice.length,
      });
    }
  }
  // Two parts of one package never share a row, or the split would not
  // parallelize; a target name lives in exactly one unit.
  units.sort((a, b) => b.weight - a.weight || a.package.localeCompare(b.package) || a.part.localeCompare(b.part));
  // A row never mixes products, and each product packs into at most
  // maxTestRows rows of its own.
  const bins = [];
  for (const unit of units) {
    const mine = bins.filter((bin) => bin.product === unit.product);
    const open = mine.filter((bin) => !bin.units.some((other) => other.package === unit.package));
    let bin;
    if (mine.length < maxTestRows || open.length === 0) {
      bin = { units: [], weight: 0, product: unit.product };
      bins.push(bin);
    } else {
      bin = open.sort((a, b) => a.weight - b.weight || a.units.length - b.units.length)[0];
    }
    bin.units.push(unit);
    bin.weight += unit.weight;
  }
  for (const bin of bins) {
    const tests = bin.units.flatMap((unit) => unit.tests).sort();
    const binaries = tests.flatMap(binariesOf);
    const packages = [...new Set(binaries.map((binary) => binary.split("::")[0]))].sort();
    const union = new Set();
    let lines = 0;
    for (const name of packages) {
      lines += model.lines.get(name);
      for (const dep of model.closures.get(name)) union.add(dep);
    }
    // Label by the heaviest part, which the packing placed first.
    const [heaviest] = bin.units;
    // A binary with planned test exclusions runs without them.
    const filter = excludedTestsFilter(binaries, excludedTests);
    rows.push({
      name: `tests ${shortName(heaviest.package)}${heaviest.part}${bin.units.length > 1 ? `+${bin.units.length - 1}` : ""}`,
      lane: "tests",
      product: bin.product,
      packages,
      package_flags: flagsOf(bin.product),
      test_flags: tests.map((test) => `--test ${test}`).join(" "),
      profile: CLOSURE_TEST_PROFILE,
      ...(filter ? { filter } : {}),
      binaries,
      no_tests: closureNoTests(binaries),
      rust_min_stack: productStack(bin.product) ?? HOOK_TEST_STACK,
      estimated_minutes: estimatedMinutes(lines + LINK_COST_PER_DEP * union.size + TEST_TARGET_COST * binaries.length),
    });
  }
  if (canaryRows) {
    const binaries = binariesOf(canaryRows.test);
    const packages = [...new Set(binaries.map((binary) => binary.split("::")[0]))].sort();
    const union = new Set();
    let lines = 0;
    for (const name of packages) {
      lines += model.lines.get(name);
      for (const dep of model.closures.get(name)) union.add(dep);
    }
    for (let index = 1; index <= canaryRows.count; index += 1) {
      rows.push({
        name: `tests ${shortName(canaryRows.owner)} canaries ${index}/${canaryRows.count}`,
        lane: "tests",
        product: productOf(canaryRows.owner),
        packages,
        package_flags: flagsOf(productOf(canaryRows.owner)),
        test_flags: `--test ${canaryRows.test}`,
        profile: CLOSURE_TEST_PROFILE,
        binaries,
        // Every partition of a binary with more tests than canaries holds
        // tests; an empty one means the binary lost its tests.
        no_tests: "fail",
        rust_min_stack: HOOK_TEST_STACK,
        partition: `count:${index}/${canaryRows.count}`,
        estimated_minutes: estimatedMinutes(lines + LINK_COST_PER_DEP * union.size + TEST_TARGET_COST * binaries.length),
      });
    }
  }

  // The hook's two named lanes: HeadCanonical with the hook's own
  // package-scoped flags, e2e-fast from the workspace build (both read from
  // the hook script by hookModel).
  const headCanonical = hook.headCanonical;
  if (scope.includes(headCanonical.package)) {
    if (!testTargets(headCanonical.package).some((target) => target.name === headCanonical.test)) {
      throw new Error(`HeadCanonical target ${headCanonical.test} is missing from ${headCanonical.package}`);
    }
    rows.push({
      name: "HeadCanonical",
      lane: "headcanonical",
      product: productOf(headCanonical.package),
      packages: [headCanonical.package],
      package_flags: `-p ${headCanonical.package} --features ${headCanonical.features.map((feature) => `${headCanonical.package}/${feature}`).join(",")}`,
      test_flags: `--test ${headCanonical.test}`,
      profile: CLOSURE_TEST_PROFILE,
      filter: `binary(${headCanonical.test})`,
      binaries: [`${headCanonical.package}::${headCanonical.test}`],
      no_tests: "fail",
      rust_min_stack: HOOK_TEST_STACK,
    });
  }
  const e2eOwners = allNames.filter((name) => testTargets(name).some((target) => target.name === hook.e2eFast.binary));
  if (e2eOwners.length !== 1) {
    throw new Error(`e2e-fast target ${hook.e2eFast.binary} belongs to ${e2eOwners.length} workspace packages`);
  }
  if (scope.includes(e2eOwners[0])) {
    rows.push({
      name: "e2e-fast",
      lane: "e2e-fast",
      product: productOf(e2eOwners[0]),
      packages: [e2eOwners[0]],
      package_flags: flagsOf(productOf(e2eOwners[0])),
      test_flags: `--test ${hook.e2eFast.binary}`,
      profile: CLOSURE_LIB_PROFILE,
      filter: `binary(${hook.e2eFast.binary})`,
      binaries: [`${e2eOwners[0]}::${hook.e2eFast.binary}`],
      no_tests: "fail",
      rust_min_stack: HOOK_TEST_STACK,
    });
  }
  const rowNames = rows.map((row) => row.name);
  if (new Set(rowNames).size !== rowNames.length) {
    throw new Error(`internal error: duplicate closure test row names: ${rowNames.join(", ")}`);
  }
  return rows;
}

// Clippy shards: per changed package (packed past the cap) for a
// changed-package plan, the fixed head groups plus packed shards for a
// whole-workspace plan (see CLIPPY_HEAD_SHARDS). Every shard names the
// targets it lints (`targets`): all of them, except in a pull-request plan,
// where `prChain` (the mob chain) lints only its lib and bin targets. Chain
// packages then never share a shard with the others: a mixed head group
// keeps its chain packages as the head, and its other packages pack with the
// rest. A chain package with neither a lib nor a bin target lints all of its
// targets, as on the push.
function clippyShards(pkgs, weights, mode, shardCap, byName, prChain = null) {
  for (const name of CLIPPY_HEAD_SHARDS.flat()) {
    if (!byName.has(name)) throw new Error(`Clippy head shard names unknown package ${name}`);
  }
  const allTargets = (shard) => ({ ...shard, targets: "--all-targets" });
  if (prChain === null) return headAndPackedShards(pkgs, weights, mode, shardCap, CLIPPY_HEAD_SHARDS).map(allTargets);
  const chain = pkgs.filter((name) => prChain.has(name));
  const others = pkgs.filter((name) => !prChain.has(name));
  const chainHeads = CLIPPY_HEAD_SHARDS.map((group) => group.filter((name) => prChain.has(name)));
  const otherHeads = CLIPPY_HEAD_SHARDS.filter((group) => group.every((name) => !prChain.has(name)));
  const libAndBins = (shard) => {
    const flags = targetFlags(shard.packages.map((name) => byName.get(name)), { tests: false });
    return { ...shard, targets: flags.length > 0 ? flags.join(" ") : "--all-targets" };
  };
  return [
    ...headAndPackedShards(chain, weights, mode, shardCap, chainHeads).map(libAndBins),
    ...headAndPackedShards(others, weights, mode, shardCap, otherHeads).map(allTargets),
  ].sort((a, b) => b.estimated_cost - a.estimated_cost || a.name.localeCompare(b.name));
}

function headAndPackedShards(pkgs, weights, mode, shardCap, headGroups) {
  if (pkgs.length === 0) return [];
  if (mode !== "workspace") return packShards(pkgs, weights, shardCap);
  const heads = headGroups.map((group) => group.filter((name) => pkgs.includes(name))).filter((group) => group.length > 0);
  const inHeads = new Set(heads.flat());
  const headShards = heads.map((group) => packShards(group, weights, 1)[0]);
  const rest = packShards(pkgs.filter((name) => !inHeads.has(name)), weights, CLIPPY_PACKED_SHARDS);
  return [...headShards, ...rest].sort((a, b) => b.estimated_cost - a.estimated_cost || a.name.localeCompare(b.name));
}

function plan(args) {
  const metadata = readMetadata();
  const packages = workspacePackages(metadata);
  const byName = new Map(packages.map((pkg) => [pkg.name, pkg]));
  const byId = new Map(packages.map((pkg) => [pkg.id, pkg]));
  const dirs = packageDirs(packages);
  const allNames = packages.map((pkg) => pkg.name).sort();
  // Each package's product (ci/products.json): Core, or the product whose
  // root holds its manifest. No row below mixes products.
  const products = loadProducts();
  const productOf = new Map(packages.map((pkg) => [pkg.name, productOfPath(packageDir(pkg), products)]));
  const productPackages = (product) => allNames.filter((name) => productOf.get(name) === product);
  // The lane selections (scripts/ci-hook-coverage.mjs laneSelections): Core's
  // whole-workspace rows select `--workspace` with an `--exclude` for every
  // other product's package, each product's rows `-p` each of its packages,
  // and each member is compiled with the features of its own product's
  // selection. A bare cargo command and the workspace aliases build the
  // default members, so they must be exactly Core's.
  const selections = laneSelections(metadata, { products });
  const defaultsProblem = defaultMembersProblem(metadata, selections.byProduct);
  if (defaultsProblem) throw new Error(defaultsProblem);
  const laneFeatures = new Map();
  for (const selection of selections.selections.values()) {
    for (const [name, features] of selection.features) laneFeatures.set(name, features);
  }
  // Names grouped by product, Core first, then the registry's order.
  const byProduct = (names) =>
    products
      .map((product) => [product.name, names.filter((name) => productOf.get(name) === product.name)])
      .filter(([, group]) => group.length > 0);
  // A row of one product, with that product's test-thread stack when it
  // sets one (ci/products.json test_stack; Core's is .cargo/config.toml's).
  const withProduct = (row, product) => {
    const stack = products.find((candidate) => candidate.name === product)?.testStack;
    return { ...row, product, ...(stack && !row.rust_min_stack ? { rust_min_stack: stack } : {}) };
  };

  const reverse = new Map(packages.map((pkg) => [pkg.id, new Set()]));
  for (const pkg of packages) {
    for (const dep of pkg.dependencies) {
      if (dep.source !== null) continue;
      const depPkg = byName.get(dep.name);
      if (depPkg) reverse.get(depPkg.id)?.add(pkg.id);
    }
  }

  const { paths: rawPaths, removed: allRemoved = [], reason: pathReason } = collectChangedPaths(args);
  const diffPaths = rawPaths === null ? null : [...new Set(rawPaths.map(normalizePath))].sort();
  // Only a release candidate's pull request runs lanes (--candidate-only):
  // a pull request whose diff is known and holds neither candidate file is
  // planned as a change of nothing.
  const ordinaryPullRequest =
    args.candidateOnly &&
    args.event === "pull_request" &&
    diffPaths !== null &&
    !diffPaths.some((path) => RELEASE_CANDIDATE_PATHS.includes(path));
  const changed = ordinaryPullRequest ? [] : diffPaths;
  const rawRemoved = ordinaryPullRequest ? [] : allRemoved;
  const releaseProjection = releaseProjectionPlan(args, changed, pathReason);
  const readerInventory = loadNonRustReaders();
  const compiledInDocs = compiledInDocKeys(readerInventory.entries, (path) => packageForFile(path, dirs)?.name);

  const result = {
    schema_version: 1,
    event: args.event,
    // Under --candidate-only: whether a pull request is a release
    // candidate's (false: no lane is planned for it); null when no pull
    // request is judged.
    candidate: args.candidateOnly && args.event === "pull_request" ? !ordinaryPullRequest : null,
    pr_warnings: ordinaryPullRequest ? ordinaryPrWarnings(diffPaths) : null,
    diff: pathReason,
    changed_paths: changed ?? [],
    rust_changed: false,
    mode: "none",
    reason: "",
    packages: [],
    closure: [],
    shards: [],
    unmapped_rust_paths: [],
    lock_scope: null,
    generated_contract: false,
    machine_authority: false,
    machine_posters: false,
    governance_gates: false,
    wasm: false,
    sdk_host: false,
    bazel_graph: false,
    examples_browser: false,
    example_web: false,
    example_web_wasm: false,
    docs_only: false,
    release_projection: releaseProjection,
    // Per product (see productPlan): the products whose roots hold changed
    // paths, the changed packages per product, a product-wide selection for
    // an unowned Rust path or a product's own build configuration, the
    // published-floor checks, the downstream type-check rows and the
    // products' non-Rust lanes.
    products: null,
  };
  const productEscalations = {};

  let workspaceReason = "";
  const seeds = new Set();

  const requestedBy =
    !ordinaryPullRequest && !args.explicitPaths && args.base && changed !== null ? workspacePlanRequested(args.head) : null;
  if (requestedBy) {
    workspaceReason = `commit ${requestedBy} requests a workspace plan (CI-Plan: workspace)`;
  }
  if (releaseProjection) {
    // Every changed path is a version projection (checked above): nothing
    // selects a package, and nothing is global.
  } else if (changed === null) {
    workspaceReason = pathReason;
  } else {
    // A Cargo.lock change that is the only global path selects the members
    // whose resolved dependencies it changed (see the header); any doubt
    // plans the whole workspace.
    if (changed.includes("Cargo.lock") && changed.filter(isGlobalPath).length === 1) {
      const texts = lockTexts(args);
      try {
        if (!texts) throw new Error("no base lock to compare (an explicit path list without --base-lock)");
        if (texts.base === null || texts.head === null) throw new Error("a side of the lock diff is unreadable");
        result.lock_scope = lockScope(texts.base, texts.head, new Set(allNames));
      } catch (error) {
        result.lock_scope = { error: error.message };
      }
    }
    for (const path of changed) {
      if (path === "Cargo.lock" && result.lock_scope?.members) {
        for (const name of result.lock_scope.members) seeds.add(name);
        continue;
      }
      if (isGlobalPath(path)) {
        workspaceReason ||= `global build configuration changed: ${path}${
          path === "Cargo.lock" && result.lock_scope?.error ? ` (not scoped: ${result.lock_scope.error})` : ""
        }`;
        continue;
      }
      // A product's own build configuration (its clippy.toml, rustfmt.toml,
      // Cargo configuration or toolchain file) changes what every package of
      // that product compiles or lints, and nothing of Core's: the product's
      // packages, never the whole workspace.
      const owner = productOfPath(path, products);
      if (owner !== CORE && isProductBuildConfigPath(path, products)) {
        productEscalations[owner] ||= `${owner} build configuration changed: ${path}`;
        for (const name of productPackages(owner)) seeds.add(name);
        continue;
      }
      if (!isRustSourcePath(path)) {
        // Non-Rust paths can still select a package: fixtures, SQL, TOML,
        // JSON and snapshot data a crate reads at test time, and the
        // embedded inputs (for example the platform skill sources the facade
        // compiles in through include macros) that the selector maps to a
        // package from outside its directory. Only documentation that lives
        // inside the crate directory is not a build input, unless the crate
        // compiles it in (the reader inventory lists it). A file another crate
        // links into its own directory selects that crate as well.
        for (const pkg of packagesForFile(path, dirs)) {
          const insidePackage = path.startsWith(`${packageDir(pkg)}/`);
          const isDoc = /\.(md|mdx)$/.test(path);
          const compiledIn = compiledInDocs.has(`${path}\0${pkg.name}`);
          if (!insidePackage || !isDoc || compiledIn) seeds.add(pkg.name);
        }
        continue;
      }
      const pathPackages = packagesForFile(path, dirs);
      if (pathPackages.length > 0) {
        for (const pkg of pathPackages) seeds.add(pkg.name);
      } else if (owner !== CORE) {
        // A Rust path inside a product's root that no package owns (an
        // example or fixture source outside the crate directories) selects
        // that product's packages: the fail-closed escalation stays inside
        // the product and never reaches Core's lanes.
        productEscalations[owner] ||= `Rust path outside any ${owner} package: ${path}`;
        for (const name of productPackages(owner)) seeds.add(name);
      } else {
        result.unmapped_rust_paths.push(path);
      }
    }
    if (result.unmapped_rust_paths.length > 0) {
      workspaceReason ||= `Rust path outside any workspace package: ${result.unmapped_rust_paths[0]}`;
    }
  }

  if (releaseProjection) {
    // What a version projection can break: the generated contract surfaces
    // (schemas, SDK types and wrappers carry the version) and the Bazel
    // graph (BUILD files and the module lock). It cannot change machine
    // authority, the web runtime, the SDK suites or the examples.
    result.generated_contract = true;
    result.machine_authority = false;
    result.machine_posters = false;
    result.governance_gates = false;
    result.sdk_host = false;
    result.wasm = false;
    result.removed_paths = [];
    result.bazel_graph = true;
    result.examples_browser = false;
    result.example_web = false;
  } else if (changed !== null) {
    // A candidate correction can move the marker without touching generated files.
    // Run freshness checks on that push so the tag can verify full CI coverage.
    result.generated_contract =
      runClassifier("scripts/generated-contract-ratchet-changed", changed) ||
      (args.event === "push" && changed.includes("ci/release-candidate"));
    result.machine_authority = runClassifier("scripts/machine-authority-changed", changed);
    result.machine_posters = runClassifier("scripts/machine-posters-changed", changed);
    result.governance_gates = result.machine_authority || changed.some(isGovernanceDocPath);
    result.sdk_host = changed.some(
      (path) =>
        path.startsWith("sdks/python/") ||
        path.startsWith("sdks/typescript/") ||
        path.startsWith("sdks/test-fixtures/") ||
        path.startsWith("tools/sdk-codegen/") ||
        path.startsWith("tools/sdk-builder/"),
    );
    result.wasm = changed.some(
      (path) =>
        path.startsWith("crates/meerkat-web-runtime/") ||
        path.startsWith("crates/meerkat-contracts/") ||
        path.startsWith("crates/meerkat-cli/src/web_runtime_template/"),
    );
    const removed = rawRemoved.map(normalizePath);
    result.removed_paths = removed;
    result.bazel_graph =
      changed.some(isBazelGraphPath) || removed.some((path) => path.endsWith(".rs"));
    result.examples_browser = changed.some(isExamplesBrowserPath);
    result.example_web = changed.some(isExampleWebPath);
  } else {
    result.generated_contract = true;
    result.machine_authority = true;
    result.machine_posters = true;
    result.governance_gates = true;
    result.sdk_host = true;
    result.wasm = true;
    result.bazel_graph = true;
    result.examples_browser = true;
    result.example_web = true;
  }

  // A unit lane compiles the package's dependencies of every kind (its
  // dev-dependencies build its lib-test), then only normal and build
  // dependencies below that. Cargo never builds a dependency's dev fixtures.
  // Reuse this graph for both the link-cost estimate and the heavy chain.
  // Following nested dev edges put xtask in the mob chain (#1362) and priced
  // runtime as though it built authorization's native facade test fixtures.
  const buildClosure = (pkg) => {
    const seen = new Set();
    const queue = [];
    const visit = (dep) => {
      if (dep.source !== null) return;
      const depPkg = byName.get(dep.name);
      if (depPkg && !seen.has(depPkg.name)) {
        seen.add(depPkg.name);
        queue.push(depPkg);
      }
    };
    for (const dep of pkg.dependencies) visit(dep);
    while (queue.length) {
      for (const dep of queue.pop().dependencies) {
        if (dep.kind !== "dev") visit(dep);
      }
    }
    return seen;
  };
  // Estimated lane cost per package: Rust lines (the lib-test binary
  // compiles every inline test) plus a link term per compiled workspace crate.
  const closures = new Map(packages.map((pkg) => [pkg.name, buildClosure(pkg)]));
  const lineCounts = rustLineCounts(packages.map((pkg) => [pkg.name, resolve(root, packageDir(pkg))]));
  const weights = new Map(
    packages.map((pkg) => [pkg.name, lineCounts.get(pkg.name) + LINK_COST_PER_DEP * closures.get(pkg.name).size]),
  );
  const model = { lines: lineCounts, closures };
  // Crates whose unit lane compiles meerkat-mob still run their unit tests
  // on push to main, with no pull-request budget. Their clippy always runs.
  const heavyChain = new Set(
    packages
      .filter((pkg) => pkg.name === HEAVY_ANCHOR || closures.get(pkg.name).has(HEAVY_ANCHOR))
      .map((pkg) => pkg.name),
  );
  result.unit_deferred_chain = [...heavyChain].sort();
  result.package_model = Object.fromEntries(
    allNames.map((name) => [name, {
      lines: lineCounts.get(name),
      dependency_closure: closures.get(name).size,
      estimated_minutes: estimatedMinutes(weights.get(name)),
      heavy_chain: heavyChain.has(name),
      product: productOf.get(name),
    }]),
  );
  result.pr_unit_budget_minutes = PR_UNIT_BUDGET_MINUTES;
  // Each UNIT_ROWS_APART rule with the packages it keeps out of `keep`'s
  // row, from this workspace's graph.
  checkUnitRowsApart(allNames, closures);
  result.unit_rows_apart = UNIT_ROWS_APART.map((rule) => ({ ...rule, apart: unitRowsApartMembers(rule, allNames, closures).sort() }));
  checkUnitSplitPackages(byName, packages);
  // A split package's suites are rows of its parts (UNIT_SPLIT_PACKAGES).
  const featureSuites = unitRowsSplit(FEATURE_UNIT_SUITES.map((suite) => {
    const pkg = byName.get(suite.package);
    if (!pkg) throw new Error(`feature unit suite names unknown package ${suite.package}`);
    for (const feature of suite.features) {
      if (!Object.hasOwn(pkg.features, feature)) {
        throw new Error(`feature unit suite ${suite.package}[${suite.id}] names unknown feature ${feature}`);
      }
    }
    for (const companion of suite.with ?? []) {
      if (!byName.has(companion)) {
        throw new Error(`feature unit suite ${suite.package}[${suite.id}] builds with unknown package ${companion}`);
      }
    }
    if (suite.knownReds) {
      checkKnownRedsDoc(readFileSync(suite.knownReds.doc, "utf8"), suite.knownReds.tests, suite.knownReds.doc);
    }
    const row = {
      name: `${shortName(suite.package)}[${suite.id}]`,
      packages: [suite.package],
      features: [...suite.features],
      package_flags: featureSuiteFlags(suite, byName),
      estimated_minutes: estimatedMinutes(weights.get(suite.package)),
      pull_request: suite.pullRequest !== false,
      ...(suite.rustMinStack ? { rust_min_stack: suite.rustMinStack } : {}),
      ...featureSuiteFilters(suite),
    };
    // A suite names its product; a product's suite runs on its test stack.
    return withProduct(row, productOf.get(suite.package) ?? CORE);
  }), weights, model);
  // What a pull-request plan leaves to the push (see the header); the push
  // itself runs everything, and a release projection keeps its own plan.
  const deferToPush = args.event === "pull_request" && !releaseProjection;
  const deferred = {
    closure_test_rows: 0,
    closure_check: false,
    rustdoc: false,
    feature_check_jobs: 0,
    integration_suites: [],
    unit_feature_suites: [],
    clippy_packages: [],
    clippy_packages_reason: "",
    clippy_test_targets: [],
    governed_jsonl: false,
    mcp_confinement_positive: false,
    reader_rows: [],
    example_web_wasm: false,
    downstream_type_check: [],
  };
  const downstreamRows = [];
  result.reader_not_run = [];
  result.reader_ignored = [];
  result.reader_whole_library = [];

  const archivedPackages = new Map(
    ARCHIVED_UNIT_LANES.map((lane) => {
      if (!byName.has(lane.package)) {
        throw new Error(`archived unit lane names unknown package ${lane.package}`);
      }
      if (!Number.isInteger(lane.partitions) || lane.partitions < 2) {
        throw new Error(`archived unit lane ${lane.package} needs at least two partitions`);
      }
      return [lane.package, lane];
    }),
  );
  const partitionedUnits = new Map(
    PARTITIONED_UNIT_PACKAGES.map((lane) => {
      if (!byName.has(lane.package)) {
        throw new Error(`partitioned unit lane names unknown package ${lane.package}`);
      }
      if (!Number.isInteger(lane.partitions) || lane.partitions < 2) {
        throw new Error(`partitioned unit lane ${lane.package} needs at least two partitions`);
      }
      if (lane.budgetMinutes !== undefined && !(Number.isFinite(lane.budgetMinutes) && lane.budgetMinutes > PR_UNIT_BUDGET_MINUTES)) {
        throw new Error(`partitioned unit lane ${lane.package}: budgetMinutes must be a number above the ${PR_UNIT_BUDGET_MINUTES} min packing cap`);
      }
      return [lane.package, lane.partitions];
    }),
  );
  // A partitioned lane's own model cap; every other row has the packing cap.
  const unitLaneBudgets = new Map(
    PARTITIONED_UNIT_PACKAGES.filter((lane) => lane.budgetMinutes !== undefined).map((lane) => [lane.package, lane.budgetMinutes]),
  );
  const unitRowBudget = (row) =>
    (row.partition !== undefined ? unitLaneBudgets.get(row.packages[0]) : undefined) ?? PR_UNIT_BUDGET_MINUTES;
  result.pr_unit_lane_budget_minutes = Object.fromEntries(unitLaneBudgets);

  // A dedicated unit budget models the lib/bin build. Keep the original
  // package totals for packing, integration, feature and hook-parity rows.
  const soloLines = new Map(lineCounts);
  const soloWeights = new Map(weights);
  for (const name of unitLaneBudgets.keys()) {
    const lines = lineCounts.get(name) - integrationTargetLines(byName.get(name));
    const cost = lines + LINK_COST_PER_DEP * closures.get(name).size;
    soloLines.set(name, lines);
    soloWeights.set(name, cost);
    result.package_model[name].unit_lines = lines;
    result.package_model[name].unit_estimated_minutes = estimatedMinutes(cost);
  }

  if (releaseProjection) {
    result.mode = RELEASE_PROJECTION_MODE;
    result.reason =
      `release projection ${releaseProjection.from_version} -> ${releaseProjection.to_version}: ` +
      `tests reuse exact-main CI run ${releaseProjection.evidence.workflow_run_id} ` +
      `(attempt ${releaseProjection.evidence.workflow_run_attempt}) of ${releaseProjection.base_commit}`;
  } else if (workspaceReason) {
    result.rust_changed = true;
    result.mode = "workspace";
    result.reason = workspaceReason;
    result.packages = allNames;
    result.closure = allNames;
    // A push runs every wasm lane; a pull request runs wasm-check (below),
    // and the example lanes for their own inputs only.
    if (!deferToPush) result.wasm = true;
  } else if (seeds.size > 0) {
    result.rust_changed = true;
    result.mode = "packages";
    result.reason = result.lock_scope?.members
      ? `${seeds.size} workspace package(s) own changed paths or resolve a changed Cargo.lock entry (${result.lock_scope.changed.length} changed, ${result.lock_scope.removed.length} removed)`
      : `${seeds.size} workspace package(s) own changed paths`;
    result.packages = [...seeds].sort();
    const seen = new Set(result.packages.map((name) => byName.get(name).id));
    const queue = [...seen];
    for (let i = 0; i < queue.length; i += 1) {
      for (const dependent of reverse.get(queue[i]) ?? []) {
        if (!seen.has(dependent)) {
          seen.add(dependent);
          queue.push(dependent);
        }
      }
    }
    result.closure = [...seen].map((id) => byId.get(id).name).sort();
  } else {
    result.mode = "none";
    result.reason = ordinaryPullRequest
      ? `not a release candidate: ${diffPaths.length} changed path(s), none of them ${RELEASE_CANDIDATE_PATHS.join(" or ")}; no lane runs`
      : "no Rust build-relevant paths changed";
    result.docs_only = !ordinaryPullRequest && changed !== null && changed.every(
      (path) => /^(docs\/|docs\/internal\/|CHANGELOG\.md|README\.md|AGENTS\.md|CLAUDE\.md|.*\.mdx?$)/.test(path),
    );
  }
  // Core's own lanes (its whole-workspace unit sweep and feature suites, the
  // exact-profile guard lanes, the wasm and SDK lanes of a push) run when the
  // plan reaches a Core package: a Core package changed, by path or through
  // the lock, or the plan is the whole workspace. Core depends on no
  // product, so a change inside a product's root reaches that product and
  // its dependents only, and plans none of them.
  result.core_changed =
    result.rust_changed && (result.mode === "workspace" || result.packages.some((name) => productOf.get(name) === CORE));
  // A changed path in Core's tree (outside every product root), or an
  // unknown diff: the push's path-selected Core lanes (the example web
  // suites and WASM timers, which every Core push runs) need one.
  result.core_paths_changed = changed === null || changed.some((path) => productOfPath(path, products) === CORE);

  // The browser examples and WASM timer tests execute this runtime. The push
  // selects them for any changed package that reaches it through the same
  // reverse dependency closure, including a whole-workspace build change; a
  // pull request selects them only for their own inputs (the paths above):
  // on run 38859112297 the three lanes took 619, 256 and 247 s on every
  // pull request whose closure held the web runtime, nearly every Rust change.
  if (!deferToPush && result.closure.includes("meerkat-web-runtime")) {
    result.wasm = true;
    result.example_web = true;
  }
  // wasm-check compiles the web runtime and every workspace crate it links
  // (its dependency closure, which the wasm32 target does not narrow), so a
  // pull request that changes one of them runs it too (#1108): a provider
  // crate that stops compiling for wasm32 fails before the merge.
  const wasmBuild = closures.get("meerkat-web-runtime");
  if (result.packages.some((name) => name === "meerkat-web-runtime" || wasmBuild?.has(name))) {
    result.wasm = true;
  }
  // The example web suites build that closure for wasm32 at the release
  // profile, and a change to any crate in it misses sccache from that crate
  // up: the build step took 1181 s of pull request 39209102985's 1329 s lane
  // after a meerkat-core change (114 s with the closure cached; the lane
  // budget is 1080 s). The web runtime compiles meerkat-mob, so a pull
  // request that changes a crate it builds on, or plans the whole workspace,
  // leaves the wasm build and the browser suites to the push, like the
  // meerkat-mob chain's lanes. It keeps the Web SDK's type and unit tests,
  // which need no wasm. The push builds the wasm whenever the lane runs, and
  // a release projection builds none: it reuses its parent's run.
  const wasmClosureChanged =
    result.mode === "workspace" || [...seeds].some((name) => name !== "meerkat-web-runtime" && wasmBuild?.has(name));
  result.example_web_wasm = !releaseProjection && (!deferToPush || (result.example_web && !wasmClosureChanged));
  deferred.example_web_wasm = deferToPush && result.example_web && !result.example_web_wasm;

  if (result.rust_changed) {
    const shardCap = result.mode === "workspace" ? args.workspaceShards : args.maxShards;
    // Clippy lanes: every changed package. A pull request lints the
    // mob-chain packages' lib and bin targets only, and leaves the Clippy of
    // MOB_CHAIN_CLIPPY_HEADS to the push when it invalidates meerkat-mob's
    // build: in workspace mode, or when meerkat-mob or a crate its library
    // compiles (normal and build dependencies, transitively) changed.
    for (const name of [...MOB_CHAIN_CLIPPY_HEADS, HEAVY_ANCHOR]) {
      if (!byName.has(name)) throw new Error(`mob-chain Clippy deferral names unknown package ${name}`);
    }
    const mobBuild = new Set([HEAVY_ANCHOR]);
    const mobQueue = [byName.get(HEAVY_ANCHOR)];
    while (mobQueue.length) {
      for (const dep of mobQueue.pop().dependencies) {
        if (dep.source !== null || dep.kind === "dev") continue;
        const depPkg = byName.get(dep.name);
        if (depPkg && !mobBuild.has(depPkg.name)) {
          mobBuild.add(depPkg.name);
          mobQueue.push(depPkg);
        }
      }
    }
    const mobInvalidated = result.mode === "workspace" || result.packages.some((name) => mobBuild.has(name));
    // A product's packages in the meerkat-mob chain (their library compiles
    // meerkat-mob) are chain heads of their own: a pull request that
    // invalidates meerkat-mob's build leaves their Clippy to the push too, or
    // their lane would compile the whole chain uncached first.
    deferred.clippy_packages = deferToPush && mobInvalidated
      ? result.packages.filter(
        (name) => MOB_CHAIN_CLIPPY_HEADS.includes(name) || (productOf.get(name) !== CORE && heavyChain.has(name)),
      )
      : [];
    deferred.clippy_packages_reason = deferred.clippy_packages.length > 0 ? MOB_CHAIN_INVALIDATED : "";
    const clippyPackages = result.packages.filter((name) => !deferred.clippy_packages.includes(name));
    // Per product: Core's packages pack with Core's head groups up to the
    // shard cap; each other product lints its packages in one shard (its
    // crates build on each other, so one invocation checks the shared
    // dependencies once), or two in a pull request that splits the mob
    // chain's lib and bin targets from the rest.
    result.shards = byProduct(clippyPackages)
      .flatMap(([product, names]) =>
        clippyShards(
          names,
          weights,
          product === CORE ? result.mode : "packages",
          product === CORE ? shardCap : 1,
          byName,
          deferToPush ? heavyChain : null,
        ).map((shard) => ({ ...shard, product })),
      )
      .sort((a, b) => b.estimated_cost - a.estimated_cost || a.name.localeCompare(b.name));
    deferred.clippy_test_targets = deferToPush ? clippyPackages.filter((name) => heavyChain.has(name)) : [];
    // Downstream type-check rows (pull requests). A product whose packages
    // the change reaches only through another product's or Core's packages
    // (the reverse-dependency closure) gets one Clippy row over those
    // packages, every target, so an API break fails the pull request that
    // causes it rather than the product's next build. When the change
    // invalidates meerkat-mob's build, a product package in the mob chain
    // would compile the whole chain uncached first, as the chain heads
    // would: that product's row is left to the push (deferred_to_push),
    // whose closure check and closure tests compile it. A push needs no such
    // row for the same reason.
    if (deferToPush) {
      const changedProducts = new Set(result.packages.map((name) => productOf.get(name)));
      const downstream = byProduct(
        result.closure.filter((name) => productOf.get(name) !== CORE && !changedProducts.has(productOf.get(name))),
      );
      for (const [product, names] of downstream) {
        if (mobInvalidated && names.some((name) => heavyChain.has(name))) {
          deferred.downstream_type_check.push(product);
          continue;
        }
        for (const shard of clippyShards(names, weights, "packages", 1, byName, null)) {
          result.shards.push({ ...shard, name: `downstream ${shard.name}`, product, downstream: true });
        }
        downstreamRows.push({ product, packages: names });
      }
      result.shards.sort((a, b) => b.estimated_cost - a.estimated_cost || a.name.localeCompare(b.name));
    }
    if (result.shards.length === 0) {
      throw new Error("internal error: Rust-relevant change produced no lanes");
    }
    const covered = new Set(result.shards.flatMap((shard) => shard.packages));
    for (const name of clippyPackages) {
      if (!covered.has(name)) throw new Error(`internal error: package ${name} not covered by any shard`);
    }
    // Pull-request unit lanes: the changed packages outside the heavy chain,
    // packed so that no lane models over the budget; the chain is deferred
    // to the push-to-main run and reported. A partitioned package's lane of
    // its own is one row per partition.
    const runsInPullRequest = (name) => !heavyChain.has(name);
    result.unit_deferred = result.packages.filter((name) => !runsInPullRequest(name));
    result.unit_packages = result.packages.filter(runsInPullRequest).sort();
    const soloUnits = result.unit_packages.filter(
      (name) => UNIT_SOLO_PACKAGES.includes(name) || partitionedUnits.has(name),
    );
    result.unit_shards = [
      ...byProduct(result.unit_packages.filter((name) => !soloUnits.includes(name))).flatMap(([product, names]) =>
        unitRowsSplit(unitRowsApart(packWithinBudget(names, weights, Math.max(1, shardCap - soloUnits.length), model), weights, model), weights, model).map((shard) => withProduct(shard, product)),
      ),
      ...soloUnits.flatMap((name) =>
        partitionRows(
          withProduct(packShards([name], soloWeights, 1, { lines: soloLines, closures })[0], productOf.get(name)),
          partitionedUnits.get(name),
        ),
      ),
    ];
    for (const shard of result.unit_shards) {
      const budget = unitRowBudget(shard);
      if (shard.estimated_minutes > budget) {
        throw new Error(
          `internal error: pull-request unit lane ${shard.name} models ${shard.estimated_minutes} min, over the ${budget} min budget`,
        );
      }
    }
    // Push-to-main unit lanes: the whole workspace, no budget. Archived
    // packages leave the packed shards for their build-once lanes. A push
    // runs the unit lane's shards here verbatim and packs the rest of the
    // workspace around them (see the header).
    const unitOnMain = !deferToPush;
    const unitOnMainPackages = new Set(unitOnMain ? result.unit_packages : []);
    // The main unit sweep covers the whole workspace when the plan reaches
    // Core, and only the changed products' closure otherwise.
    const mainUnitScope = result.core_changed ? allNames : result.closure;
    result.main_unit_shards = [
      ...(unitOnMain ? result.unit_shards : []),
      ...byProduct(mainUnitScope.filter((name) => !archivedPackages.has(name) && !unitOnMainPackages.has(name))).flatMap(
        ([product, names]) =>
          unitRowsSplit(unitRowsApart(packShards(names, weights, product === CORE ? args.workspaceShards : Math.min(PRODUCT_MAIN_UNIT_SHARDS, names.length), model), weights, model), weights, model)
            .map((shard) => withProduct(shard, product)),
      ),
    ];
    const archived = result.core_changed ? archivedLanes(archivedPackages, featureSuites, byName) : { builds: [], runs: [] };
    result.main_archive_builds = archived.builds;
    result.main_archive_runs = archived.runs;
    // Feature-gated suites: all of them on main (an archived package's
    // suites run as archived lanes); with the unit lanes, those of a changed
    // package outside the heavy chain, but in a pull request only the suites
    // not marked `pullRequest: false`.
    // Without a Core change, the suites of the changed products' closure.
    const mainUnitScopeSet = new Set(mainUnitScope);
    result.main_feature_unit_shards = featureSuites.filter(
      (suite) => !archivedPackages.has(suite.packages[0]) && mainUnitScopeSet.has(suite.packages[0]),
    );
    const changedSuites = featureSuites.filter(
      (suite) => result.unit_packages.includes(suite.packages[0]) && !heavyChain.has(suite.packages[0]),
    );
    result.unit_feature_shards = changedSuites.filter(
      (suite) => !deferToPush || suite.pull_request,
    );
    deferred.unit_feature_suites = changedSuites
      .filter((suite) => !result.unit_feature_shards.includes(suite))
      .map((suite) => suite.name);
    for (const suite of result.unit_feature_shards) {
      if (suite.estimated_minutes > PR_UNIT_BUDGET_MINUTES) {
        throw new Error(
          `internal error: pull-request feature suite ${suite.name} models ${suite.estimated_minutes} min, over the ${PR_UNIT_BUDGET_MINUTES} min budget`,
        );
      }
    }
    // The push's unit rows move to the main unit lane, the same row objects:
    // nothing is rebuilt or repacked on the way.
    result.unit_rows_on_main = [];
    if (unitOnMain) {
      const mainRows = [...result.main_unit_shards, ...result.main_feature_unit_shards];
      const names = mainRows.map((row) => row.name);
      if (new Set(names).size !== names.length) {
        throw new Error(`internal error: main unit rows repeat a name (${names.join(", ")})`);
      }
      for (const row of [...result.unit_shards, ...result.unit_feature_shards]) {
        if (!mainRows.includes(row)) throw new Error(`internal error: unit row ${row.name} is not a main unit row`);
        result.unit_rows_on_main.push(row.name);
      }
      result.unit_shards = [];
      result.unit_feature_shards = [];
    }
    // Feature checks keep the weight-packed shards: they compile one Bazel
    // set and a few matrix rows per shard, and the head split would only
    // multiply their jobs. A pull request leaves them to the push.
    // Core's packages only: the checks replay the feature sets Core's Bazel
    // graph builds, and no Bazel target builds a product's crates.
    result.feature_check_shards = packShards(result.packages.filter((name) => productOf.get(name) === CORE), weights, shardCap);
    const featureJobs = featureChecks(result.feature_check_shards, byName);
    result.feature_check_jobs = deferToPush ? [] : featureJobs;
    deferred.feature_check_jobs = featureJobs.length - result.feature_check_jobs.length;
  } else {
    result.unit_deferred = [];
    result.unit_packages = [];
    result.unit_shards = [];
    result.unit_rows_on_main = [];
    result.main_unit_shards = [];
    result.main_feature_unit_shards = [];
    result.unit_feature_shards = [];
    result.main_archive_builds = [];
    result.main_archive_runs = [];
    result.feature_check_shards = [];
    result.feature_check_jobs = [];
  }

  // Integration suites of the directly changed packages' triggers. Package
  // names are checked against cargo metadata, so a rename fails the plan
  // instead of silently dropping a suite.
  for (const suite of INTEGRATION_SUITES) {
    for (const name of [suite.package, ...suite.triggers]) {
      if (!byName.has(name)) throw new Error(`integration suite ${suite.package} names unknown package ${name}`);
    }
    for (const feature of suite.features ?? []) {
      if (!Object.hasOwn(byName.get(suite.package).features, feature)) {
        throw new Error(`integration suite ${suite.package} names unknown feature ${feature}`);
      }
    }
    for (const test of suite.tests ?? []) {
      const known = byName
        .get(suite.package)
        .targets.some((target) => target.kind.includes("test") && target.name === test);
      if (!known) throw new Error(`integration suite ${suite.package} names unknown test target ${test}`);
    }
  }
  // A release projection keeps the suites its changed paths select (their
  // tests read those files); the trigger-selected ones need a Rust change.
  // A pull request leaves the suites whose package compiles meerkat-mob to
  // the push.
  const changedPaths = changed ?? [];
  const selectedSuites = INTEGRATION_SUITES.filter(
    (suite) =>
      (result.rust_changed && suite.triggers.some((name) => result.packages.includes(name))) ||
      (suite.paths ?? []).some((prefix) => changedPaths.some((path) => path.startsWith(prefix))),
  ).map((suite) => ({
    name: suite.name ?? shortName(suite.package),
    packages: [suite.package],
    package_flags: suite.transition_exclusivity_mode
      ? `-p ${suite.package} --no-default-features${suite.features?.length ? ` --features ${suite.features.join(",")}` : ""}`
      : withTestFeatures(
      `-p ${suite.package}${suite.features?.length ? ` --features ${suite.features.join(",")}` : ""}`,
      byName,
    ),
    ...(suite.tests?.length ? { test_flags: suite.tests.map((test) => `--test ${test}`).join(" ") } : {}),
    ...(suite.transition_exclusivity_mode ? { transition_exclusivity_mode: suite.transition_exclusivity_mode } : {}),
  }));
  result.integration_suites = selectedSuites.filter((suite) => !deferToPush || !heavyChain.has(suite.packages[0]));
  deferred.integration_suites = selectedSuites
    .filter((suite) => !result.integration_suites.includes(suite))
    .map((suite) => suite.name);

  // The closure check compiles each product's part of the closure in an
  // invocation of its own (` ; ` separates them, Core's first): one cargo
  // invocation unifies features across its packages, and a product's feature
  // requests must not change what Core's crates compile.
  result.closure_flags = byProduct(result.closure)
    .map(([, names]) => names.map((name) => `-p ${name}`).join(" "))
    .join(" ; ");
  // Each part is a job of its own (closure_check_rows, the closure-check
  // job's matrix), and the parts run in parallel. Each part checks the
  // workspace crates it reaches under its own features, so one job that ran
  // the parts one after another shared only the external crates whose
  // features matched (sccache serves those to a part's own job in its first
  // few minutes); it was the longest job of a workspace push, Core's,
  // Meta's and Connect's parts taking 5m44s, 15m02s and 18m25s on main push
  // 41594713659 (cancelled at its 40-minute timeout five seconds after the
  // last part finished) and 7m24s, 18m51s and 24m46s on 41608949055 (51m49s
  // in all, 86 percent of its 60-minute timeout, and the end of that run).
  // When the plan reaches Core, a product's part checks every target
  // (`targets: "all"`): a Core change can break a product's test code alone,
  // and when it invalidates meerkat-mob's build no pull-request row checks
  // that (the `downstream <product>` Clippy row goes to the push, which runs
  // none). Each part is checked with every feature (`features: "all"`), and
  // a product's part after a Core change a second time, in a row of its own,
  // with the product's default features (`features: "default"`, what its own
  // unit and test rows build): --all-features never compiles the code a
  // product builds only without one of its features (meerkat-meta calls
  // Core's precheck_identity only without openai-live). These are the
  // downstream rows Core's product-scoped evidence depends on. Core's own
  // part, and a product's part without a Core change, check lib and bin
  // targets with every feature.
  result.closure_check_rows = byProduct(result.closure).flatMap(([product, names]) => {
    const downstream = result.core_changed && product !== CORE;
    const row = {
      name: `${product}, ${names.length} crates`,
      product,
      packages: names,
      package_flags: names.map((name) => `-p ${name}`).join(" "),
      targets: downstream ? "all" : "lib",
      features: "all",
    };
    return downstream ? [row, { ...row, name: `${row.name}, default features`, features: "default" }] : [row];
  });
  result.closure_beyond_packages = result.closure.filter((name) => !result.packages.includes(name));
  // The compile-only checks of the closure, and the two exact-profile lanes
  // (governed JSONL compiles meerkat-rpc's lib test, the confinement lane
  // the facade's lib test under every feature: 866 and 863 s on run
  // 38859112297), run on the push. A pull request also runs an exact-profile
  // lane when it touches that lane's own inputs (GUARD_LANE_INPUTS) or
  // changes its definition (GUARD_LANE_DEFINITIONS), so a case added or
  // removed there meets the lane's exact selection before the merge rather
  // than on the push after it. Without a diff every definition may have
  // changed.
  result.guard_definitions_changed = !deferToPush
    ? []
    : changed === null
      ? Object.keys(GUARD_LANE_DEFINITIONS)
      : changedGuardDefinitions(args, changedPaths);
  // Why each exact-profile lane runs, typed: the one predicate that plans
  // the lane, so a lane runs exactly when it has a reason. The CI gate reads
  // the reasons for its pull-request budget, which leaves out a lane that
  // runs only because the change touches its inputs (inputs_changed) or
  // changes its definition (definition_changed): its own cold build takes
  // 27-33 minutes (ci.yml's mcp-confinement-positive job), and the gate names
  // it in a warning instead. Every other reason keeps the lane in the
  // budget: a plan that runs it on every Rust change (every_rust_change: a
  // push, a dispatch or a release projection), and a pull request whose diff
  // is unknown (diff_unknown), where any definition only may have changed;
  // that plan carries no other reason.
  const guardReasons = (lane) => {
    if (!result.rust_changed) return [];
    if (!result.core_changed) return [];
    if (!deferToPush) return ["every_rust_change"];
    if (changed === null) return ["diff_unknown"];
    return [
      ...(result.guard_definitions_changed.includes(lane) ? ["definition_changed"] : []),
      ...(touchesGuardLane(lane, changedPaths) ? ["inputs_changed"] : []),
    ];
  };
  result.guard_lane_reasons = Object.fromEntries(
    Object.keys(GUARD_LANE_DEFINITIONS)
      .map((lane) => [lane, guardReasons(lane)])
      .filter(([, reasons]) => reasons.length > 0),
  );
  const guardRuns = (lane) => Object.hasOwn(result.guard_lane_reasons, lane);
  result.closure_check = result.rust_changed && !deferToPush;
  // Every crate's documentation, with rustdoc's lints denied: the push
  // runs it on a Rust change, like the closure check.
  result.rustdoc = result.rust_changed && !deferToPush;
  // What the rustdoc lane documents (rustdoc_rows; no row mixes products,
  // as one cargo invocation unifies features across its packages): Core's
  // members (every workspace member but the products') when the plan
  // reaches Core, and each product's packages in the reverse-dependency
  // closure. A product's docs link into Core's crates, so a Core change that
  // renames, removes or hides an item they link to breaks the product's
  // documentation: the product's rows document exactly the packages the
  // change reaches, and a product it does not reach gets no row. Cargo
  // documents each bin into a directory named after it and refuses two bins
  // of one name in one invocation ("document output filename collision"),
  // and the all-features leg builds every bin (Connect's two
  // toolkit_gateway bins, in meerkat-connect and toolkit-mobkit), so a
  // product's packages fill as few rows as hold no bin name twice, in
  // order. `key` names a row's artifacts and `features` its legs: Core's
  // members are documented with default features and with --all-features,
  // a product's rows with --all-features only, which compiles every
  // feature-gated doc of the product and so every link it makes into Core
  // (a doc that only a build without some feature compiles is outside it).
  const binNames = (name) =>
    byName.get(name).targets.filter((target) => target.kind.includes("bin")).map((target) => target.name);
  const docGroups = (names) => {
    const groups = [];
    for (const name of names) {
      const bins = binNames(name);
      const group = groups.find((candidate) => bins.every((bin) => !candidate.bins.has(bin)));
      if (group) {
        group.names.push(name);
        for (const bin of bins) group.bins.add(bin);
      } else {
        groups.push({ names: [name], bins: new Set(bins) });
      }
    }
    return groups.map((group) => group.names);
  };
  result.rustdoc_rows = !result.rustdoc
    ? []
    : [
      ...(result.core_changed
        ? [{ name: CORE, key: CORE, product: CORE, flags: selections.selections.get(CORE).flags, features: ["default", "all"] }]
        : []),
      ...byProduct(result.closure)
        .filter(([product]) => product !== CORE)
        .flatMap(([product, names]) => {
          const groups = docGroups(names);
          return groups.map((group, index) => {
            const part = groups.length > 1 ? ` ${index + 1}/${groups.length}` : "";
            return {
              name: `${product}${part}, ${group.length} ${group.length === 1 ? "crate" : "crates"}`,
              key: groups.length > 1 ? `${product}-${index + 1}` : product,
              product,
              flags: group.map((name) => `-p ${name}`).join(" "),
              features: ["all"],
            };
          });
        }),
    ];
  result.governed_jsonl = guardRuns("governed_jsonl");
  result.mcp_confinement_positive = guardRuns("mcp_confinement_positive");
  deferred.closure_check = result.rust_changed && deferToPush;
  deferred.rustdoc = result.rust_changed && deferToPush;
  // The guard lanes are Core's: a plan that does not reach Core leaves
  // nothing of theirs to the push.
  deferred.governed_jsonl = result.core_changed && !result.governed_jsonl;
  deferred.mcp_confinement_positive = result.core_changed && !result.mcp_confinement_positive;

  // Hook-parity rows for the test scope. scripts/ci-hook-coverage.mjs checks
  // them against the hook's own selection; a gap fails the plan.
  const nextestText = readFileSync(resolve(root, ".config/nextest.toml"), "utf8");
  const hookText = readFileSync(resolve(root, HOOK_SCRIPT), "utf8");
  // A release projection keeps the readers of its changed files, as any
  // plan does: their tests ran on the parent's bytes, not these.
  const readerOptions = { excludedRoots: productRootPrefixes(products) };
  result.reader_packages = changed === null ? [] : readerPackagesFor(changed, readerInventory, readerOptions);
  for (const name of result.reader_packages) {
    if (!byName.has(name)) throw new Error(`the non-Rust reader inventory names unknown package ${name}`);
  }
  if (releaseProjection) {
    // The readers' own lib and bin unit tests (an ordinary plan leaves lib
    // tests to the push-to-main unit lanes, which a projection does not run)
    // and meerkat-contracts', the owner of
    // ContractVersion::CURRENT. No budget split: these are release lanes.
    if (!byName.has(RELEASE_PROJECTION_UNIT_PACKAGE)) {
      throw new Error(`release-projection unit package ${RELEASE_PROJECTION_UNIT_PACKAGE} is not a workspace package`);
    }
    result.unit_packages = [...new Set([...result.reader_packages, RELEASE_PROJECTION_UNIT_PACKAGE])].sort();
    result.unit_shards = unitRowsSplit(packWithinBudget(result.unit_packages, weights, args.maxShards, model), weights, model);
  }
  result.test_scope = [...new Set([...result.closure, ...result.reader_packages])].sort();
  result.reader_rows = readerRows({
    selections: changed === null ? [] : readerSelectionsFor(changed, readerInventory, readerOptions),
    result,
    byName,
    heavyChain,
    deferToPush,
    deferred,
    compiledInDocs,
    unified: laneFeatures,
    canary: canaryGroup(nextestText),
    entries: readerInventory.entries,
    targetTexts: (pkg, target) => [...testSourcePaths(target, pkg)].map((path) => readFileSync(resolve(root, path), "utf8")),
  });
  // A product's published-floor check runs when its own packages changed
  // (by path, by a scoped lock entry or by its build configuration), or
  // when an input of every floor check changed: the root manifest or lock
  // (its declared and locked dependencies), the toolchain, the floor
  // script, or the plan's definition. A workspace-mode plan for any other
  // global path changes no product's published dependencies.
  const floorAll = changed === null || changed.some((path) => FLOOR_CHECK_INPUTS.includes(path) || isLaneDefinitionPath(path));
  result.products = productPlan({
    products,
    changed,
    packages: result.packages,
    productOf,
    escalations: productEscalations,
    downstream: downstreamRows,
    floor: products
      .map((product) => product.name)
      .filter((name) => name !== CORE && productPackages(name).length > 0)
      .filter((name) => floorAll || [...seeds].some((pkg) => productOf.get(pkg) === name)),
  });
  const hook = hookModel(hookText);
  // The `--workspace --lib` row runs only on a runner that can build it in
  // time; without one the plan leaves the lane script's kind(lib) lane to
  // the main and nightly unit lanes.
  result.lib_row_runner = args.libRowRunner || null;
  result.hook_retained_lanes = result.lib_row_runner ? [] : [hookLibLane(hook).label];
  result.hosted_runner_excluded = HOSTED_RUNNER_EXCLUDED_BINARIES.filter(({ binary }) => {
    const [name, test] = binary.split("::");
    if (!byName.has(name)) throw new Error(`hosted-runner exclusion names unknown package ${name}`);
    if (!byName.get(name).targets.some((target) => target.kind.includes("test") && target.name === test)) {
      throw new Error(`hosted-runner exclusion names unknown test target ${binary}`);
    }
    return result.test_scope.includes(name);
  });
  result.hosted_runner_excluded_tests = HOSTED_RUNNER_EXCLUDED_TESTS.filter(({ binary, tests }) => {
    const [name, test] = binary.split("::");
    if (!byName.has(name)) throw new Error(`hosted-runner test exclusion names unknown package ${name}`);
    if (!byName.get(name).targets.some((target) => target.kind.includes("test") && target.name === test)) {
      throw new Error(`hosted-runner test exclusion names unknown test target ${binary}`);
    }
    if (tests.length === 0 || new Set(tests).size !== tests.length) {
      throw new Error(`hosted-runner test exclusion of ${binary} lists no test or a test twice`);
    }
    if (HOSTED_RUNNER_EXCLUDED_BINARIES.some((entry) => entry.binary === binary)) {
      throw new Error(`${binary} is excluded both whole and by test`);
    }
    return result.test_scope.includes(name);
  });
  const rows = result.test_scope.length > 0
    ? hookParityRows({
      scope: result.test_scope,
      byName,
      laneFeatures,
      selections,
      model,
      maxTestRows: args.closureTestRows,
      nextestText,
      hook,
      libRowRunner: result.lib_row_runner,
      productOf: (name) => productOf.get(name) ?? CORE,
      productStack: (product) => products.find((candidate) => candidate.name === product)?.testStack ?? null,
      excluded: new Set(result.hosted_runner_excluded.map(({ binary }) => binary)),
      excludedTests: result.hosted_runner_excluded_tests,
    })
    : [];
  // A pull-request plan is checked against the rows its push runs.
  const coverage = checkHookCoverage({ ...result, closure_test_rows: rows }, { metadata, nextestText, hookText, products });
  result.closure_test_rows = deferToPush ? [] : rows;
  deferred.closure_test_rows = rows.length - result.closure_test_rows.length;
  result.deferred_to_push = deferToPush ? deferred : null;
  result.hook_coverage = {
    scope_packages: coverage.scope_packages,
    hook_binaries: coverage.hook_binaries,
    hook_retained: coverage.hook_retained,
    product_binaries: coverage.product_binaries,
    by_lane: coverage.by_lane,
    missing: coverage.missing,
    errors: coverage.errors,
  };
  if (coverage.missing.length > 0 || coverage.errors.length > 0) {
    throw new Error(
      `the plan does not cover the workspace test lanes for its scope: missing ${coverage.missing.join(", ") || "none"}; errors ${coverage.errors.join("; ") || "none"}`,
    );
  }
  // The targets each unit-lane row runs: its packages' lib and bin targets.
  // Cargo refuses --lib when no package of a run has a library (rkat and
  // surface-build-fixtures are binaries only), so a row names only the
  // kinds its packages have. Its package flags carry its members' test
  // features (a feature suite's already do). A split package's parts after
  // the first run its lib tests alone (UNIT_SPLIT_PACKAGES).
  for (const key of ["unit_shards", "unit_feature_shards", "main_unit_shards", "main_feature_unit_shards"]) {
    result[key] = result[key].map((row) => {
      const flags = targetFlags(row.packages.map((name) => byName.get(name)), { tests: false })
        .filter((flag) => !(row.unit_part > 1 && flag === "--bins"));
      if (flags.length === 0) throw new Error(`unit row ${row.name} has no lib or bin target`);
      const empty = key === "unit_shards" || key === "main_unit_shards" ? plannedEmptyUnits(row, byName) : {};
      return { ...row, ...empty, package_flags: withTestFeatures(row.package_flags, byName), targets: flags.join(" ") };
    });
  }
  pairConnectConsole(result);
  // Long rows first (see the header).
  const durations = readRowDurations(args.rowDurations || resolve(root, ROW_DURATIONS));
  result.waves = {
    clippy: waveOf("clippy", result.shards, durations),
    main_unit: waveOf("main-unit", [...result.main_unit_shards, ...result.main_feature_unit_shards], durations),
    closure_tests: waveOf("closure-tests", result.closure_test_rows, durations),
    feature_check: waveOf("feature-check", result.feature_check_jobs, durations),
  };
  // Each planned row's product, per lane, for the CI gate's product
  // evidence (scripts/ci-product-evidence.mjs): a row's own product, else
  // the one product of its packages; null when its packages span products or
  // name none, which the evidence treats as unknown. The archived lanes take
  // their package's product. The downstream type-check rows say so: a pull
  // request's `downstream <product>` Clippy rows and, when the plan reaches
  // Core, the products' closure-check rows, which type-check every target of
  // them against the changed Core, with every feature and with the
  // product's default features (a push runs no downstream Clippy row), and
  // the products' rustdoc rows, which document their links into Core items.
  const rowProduct = (row) => {
    if (row.product) return row.product;
    const names = row.packages ?? [...String(row.package_flags ?? "").matchAll(/(?:^|\s)-p\s+(\S+)/g)].map((match) => match[1]);
    const found = new Set(names.map((name) => productOf.get(name) ?? null));
    return found.size === 1 ? [...found][0] : null;
  };
  const rowsOf = (rows, downstream = (row) => row.downstream === true) =>
    rows.map((row) => ({ name: row.name, product: rowProduct(row), ...(downstream(row) ? { downstream: true } : {}) }));
  const archiveProducts = new Map(result.main_archive_builds.map((row) => [row.archive, rowProduct(row)]));
  const downstreamOfCore = (row) => result.core_changed && rowProduct(row) !== CORE;
  result.row_products = {
    clippy: rowsOf(result.shards),
    unit: rowsOf([...result.unit_shards, ...result.unit_feature_shards]),
    main_unit: rowsOf([...result.main_unit_shards, ...result.main_feature_unit_shards]),
    main_archive_build: rowsOf(result.main_archive_builds),
    main_archive_run: result.main_archive_runs.map((row) => ({ name: row.name, product: archiveProducts.get(row.archive) ?? null })),
    integration: rowsOf(integrationJobs(result)),
    closure_tests: rowsOf(result.closure_test_rows),
    feature_check: rowsOf(result.feature_check_jobs),
    closure_check: rowsOf(result.closure_check_rows ?? [], downstreamOfCore),
    rustdoc: (result.rustdoc_rows ?? []).flatMap((row) =>
      row.features.map((features) => ({
        name: row.name,
        features,
        product: rowProduct(row),
        ...(downstreamOfCore(row) ? { downstream: true } : {}),
      }))),
  };
  return result;
}

// Non-Rust lanes of the products (ported from their own workflows): a
// changed path under one of `paths` selects the lane. Connect's checks are
// its script, SDK and docs checks (connect/.github/workflows/checks.yml, run
// by ci.yml's connect-checks job); every Connect path selects them, since
// the docs check reads the whole tree, and so does a change to Meta's
// Python SDK, which Connect's installed acceptance controls import, or to
// the Core and Meta TypeScript SDKs, which Connect's TypeScript SDK links
// from the same commit for its build and tests.
// Meta's console, Flow Editor and SDK lanes keep Meta's own classifier
// (meta/scripts/ci-changes.py) in the transition workflow meta-ci.yml.
export const PRODUCT_LANES = [{
  product: "connect",
  lane: "connect_checks",
  paths: ["connect/", "meta/sdk/python/", "sdks/typescript/", "meta/sdk/typescript/"],
}];

// The plan's product section (see the header of ci-products.mjs):
//   changed       the products whose roots hold a changed path (every
//                 product when the diff is unknown);
//   packages      the plan's changed packages, by product;
//   escalations   why a product's packages were all selected (an unowned
//                 Rust path or the product's own build configuration);
//   floor_checks  the products whose published-floor check runs: their
//                 crates built against crates.io at the versions they declare
//                 (scripts/published_crates_standalone.py floor), when their
//                 own packages or an input of every floor check changed.
//                 Core changes need none: published Core did not change.
//                 Advisory on pull requests and main pushes, required on a
//                 product's release branch;
//   downstream    the downstream type-check rows the plan added;
//   lanes         the product non-Rust lanes the changed paths select.
export const FLOOR_CHECK_INPUTS = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "scripts/published_crates_standalone.py"];
export function productPlan({ products, changed, packages, productOf, escalations, downstream, floor }) {
  const names = products.map((product) => product.name);
  const touched = changed === null ? names : [...new Set(changed.map((path) => productOfPath(path, products)))];
  const byProductNames = Object.fromEntries(
    names.map((name) => [name, packages.filter((pkg) => (productOf.get(pkg) ?? CORE) === name)]).filter(([, group]) => group.length > 0),
  );
  const allLanes = changed === null || changed.some(isLaneDefinitionPath);
  return {
    changed: names.filter((name) => touched.includes(name)),
    packages: byProductNames,
    escalations: { ...escalations },
    floor_checks: floor,
    downstream,
    lanes: PRODUCT_LANES.filter(
      (lane) => allLanes || (changed ?? []).some((path) => lane.paths.some((prefix) => path.startsWith(prefix))),
    ).map((lane) => lane.lane),
  };
}

// The package whose lib tests every release-projection plan runs: it owns
// ContractVersion::CURRENT and the schema version the bump rewrites.
const RELEASE_PROJECTION_UNIT_PACKAGE = "meerkat-contracts";

// `CI-Plan: workspace` in the head commit's message or in the message of a
// merged branch head (a parent after the first), as git trailers are
// written: alone on its line.
export const WORKSPACE_PLAN_TRAILER = /^CI-Plan:[ \t]*workspace[ \t]*$/im;

// The two files whose change declares a release candidate: the version stamp
// only the release hook moves, and the one-line declaration a change edits
// for a head that is to be tagged or to get a whole-workspace run. They are
// the paths of the push filters of ci.yml and meta-ci.yml and of meta-ci.yml's
// pull request filter (the xtask row
// only_a_release_candidate_starts_ci_and_meta_ci pins both lists).
export const RELEASE_CANDIDATE_PATHS = ["artifacts/schemas/version.json", "ci/release-candidate"];
function workspacePlanRequested(head) {
  const parents = spawnSync("git", ["rev-list", "--parents", "-n", "1", head], { cwd: root, encoding: "utf8" });
  if (parents.status !== 0) return null;
  const [commit, , ...merged] = parents.stdout.trim().split(/\s+/);
  for (const revision of [commit, ...merged]) {
    const message = spawnSync("git", ["log", "-1", "--format=%B", revision], { cwd: root, encoding: "utf8" });
    if (message.status === 0 && WORKSPACE_PLAN_TRAILER.test(message.stdout)) return revision;
  }
  return null;
}

// The release-projection plan's evidence (see the header): only with
// --reuse-release-evidence, only for a --base/--head diff whose head's first
// parent is the base and whose diff is a release projection, and only for
// evidence that names that base. Anything else is an error, never a plan
// with fewer lanes.
function releaseProjectionPlan(args, changed, pathReason) {
  if (!args.releaseEvidence) return null;
  if (args.explicitPaths || !args.base) {
    throw new Error("--reuse-release-evidence needs a --base/--head diff, not a path list");
  }
  if (changed === null) throw new Error(`--reuse-release-evidence needs the diff, but ${pathReason}`);
  const evidence = parseEvidenceArgument(args.releaseEvidence);
  // An explicit workspace request outranks reuse.
  if (workspacePlanRequested(args.head)) return null;
  const projection = releaseProjectionBase({ base: args.base, head: args.head, cwd: root });
  if (projection.baseSha !== evidence.commit) {
    throw new Error(`release evidence names ${evidence.commit}, but the diff base is ${projection.baseSha}`);
  }
  return {
    classifier: REUSE_CLASSIFIER,
    from_version: projection.fromVersion,
    to_version: projection.toVersion,
    base_commit: projection.baseSha,
    base_tree: projection.baseTree,
    evidence: {
      workflow_run_id: evidence.runId,
      workflow_run_attempt: evidence.runAttempt,
      attestation_artifact: attestationArtifactName(projection.baseSha, evidence.runAttempt),
    },
  };
}

// Build-once lanes for ARCHIVED_UNIT_LANES: one archive build per package
// default-feature lane and per feature suite of that package, and
// `partitions` run rows per archive that execute it with
// `--partition hash:k/n`.
function archivedLanes(archivedPackages, featureSuites, byName) {
  const builds = [];
  const runs = [];
  const add = (archive, name, packageFlags, partitions, rustMinStack) => {
    builds.push({
      name,
      archive,
      package_flags: packageFlags,
      partitions,
      ...(rustMinStack ? { rust_min_stack: rustMinStack } : {}),
    });
    for (let index = 1; index <= partitions; index += 1) {
      runs.push({
        name: `${name} ${index}/${partitions}`,
        archive,
        partition: `hash:${index}/${partitions}`,
        ...(rustMinStack ? { rust_min_stack: rustMinStack } : {}),
      });
    }
  };
  for (const [pkg, lane] of [...archivedPackages].sort(([a], [b]) => a.localeCompare(b))) {
    add(shortName(pkg), shortName(pkg), withTestFeatures(`-p ${pkg}`, byName), lane.partitions, null);
    for (const suite of featureSuites.filter((candidate) => candidate.packages[0] === pkg)) {
      add(
        suite.name.replaceAll(/[^A-Za-z0-9_-]+/g, "-").replace(/-+$/, ""),
        suite.name,
        suite.package_flags,
        lane.partitions,
        suite.rust_min_stack,
      );
    }
  }
  return { builds, runs };
}

// A unit lane's rows: the lane, or for a PARTITIONED_UNIT_PACKAGES lane one
// copy per `--partition hash:k/n`. The row name holds no slash: the unit
// jobs name the row's sccache log artifact after it, and an artifact name
// cannot hold one.
function partitionRows(lane, partitions) {
  if (partitions === undefined) return [lane];
  return Array.from({ length: partitions }, (_, index) => ({
    ...lane,
    name: `${lane.name} ${index + 1} of ${partitions}`,
    partition: `hash:${index + 1}/${partitions}`,
  }));
}

// Pack, then widen the shard count until every shard models under the
// pull-request unit budget (a single package over budget cannot be split and
// is reported by the caller).
function packWithinBudget(pkgs, weights, maxShards, model) {
  if (pkgs.length === 0) return [];
  let count = Math.min(maxShards, pkgs.length);
  for (;;) {
    const shards = packShards(pkgs, weights, count, model);
    const over = shards.some((shard) => shard.estimated_minutes > PR_UNIT_BUDGET_MINUTES && shard.packages.length > 1);
    if (!over || count >= pkgs.length) return shards;
    count += 1;
  }
}

// A consumer job that runs is guarded by `if:` on the corresponding count,
// so an empty plan gets a placeholder only where GitHub would otherwise
// reject an empty matrix on a job that still runs (never for the
// push-to-main unit lanes, which are skipped outright for a plan with no
// Rust-relevant change; run 35939276400 failed a "none" shard there).
function archiveMatrixOf(rows) {
  return JSON.stringify({
    include: rows.map((row) => ({
      name: row.name,
      archive: row.archive,
      ...(row.package_flags ? { packages: row.package_flags } : {}),
      ...(row.partitions ? { partitions: String(row.partitions) } : {}),
      ...(row.partition ? { partition: row.partition } : {}),
      ...(row.rust_min_stack ? { rust_min_stack: String(row.rust_min_stack) } : {}),
    })),
  });
}

// RC2 52120610289 spent 93m31 and 85m30 building on two runners for
// 41s of tests. Pair only independently selected suites with the exact
// same Cargo features. Preserve the logical suite for affected-tests and
// reader coverage. The matrix and product evidence use integrationJobs.
export function pairConnectConsole(result) {
  if (result.event !== "push" || !result.rust_changed) return;
  const composition = result.integration_suites.find((row) => row.name === "connect-console-composition");
  if (composition?.test_flags !== "--test mobkit_setup_member" || composition.transition_exclusivity_mode) return;
  const units = result.main_feature_unit_shards.filter((row) => row.name === "connect[console]");
  if (units.length !== 1) return;
  const unit = units[0];
  if (unit.package_flags !== "-p meerkat-connect --features console" || unit.package_flags !== composition.package_flags ||
      unit.targets !== "--lib --bins" || unit.partition || unit.rust_min_stack || unit.known_reds) return;
  unit.composition_tests = composition.test_flags;
  composition.paired_with = unit.name;
}

function integrationJobs(result) {
  return [...result.integration_suites.filter((suite) => !suite.paired_with), ...result.reader_rows];
}

function matrixOf(shards, { placeholder = true } = {}) {
  const include = shards.map((shard) => ({
    name: shard.name,
    packages: shard.package_flags,
    ...(shard.targets ? { targets: shard.targets } : {}),
    ...(shard.empty_units ? { empty_units: shard.empty_units } : {}),
    ...(shard.test_flags ? { tests: shard.test_flags } : {}),
    ...(shard.composition_tests ? { composition_tests: shard.composition_tests } : {}),
    ...(shard.transition_exclusivity_mode ? { transition_exclusivity_mode: shard.transition_exclusivity_mode } : {}),
    ...(shard.rust_min_stack ? { rust_min_stack: String(shard.rust_min_stack) } : {}),
    ...(shard.partition ? { partition: shard.partition } : {}),
    ...(shard.filter ? { filter: shard.filter } : {}),
    ...(shard.known_reds ? { known_reds: shard.known_reds, known_red_count: String(shard.known_red_count) } : {}),
  }));
  if (include.length === 0 && placeholder) include.push({ name: "none", packages: "" });
  return JSON.stringify({ include });
}

// The closure-tests job's rows: package and target flags, the nextest
// profile, an optional filter, the binaries the row must list before it runs,
// its no-tests policy and its test-thread stack.
function closureMatrixOf(rows) {
  const include = rows.map((row) => ({
    name: row.name,
    packages: row.package_flags,
    tests: row.test_flags,
    profile: row.profile,
    filter: row.filter ?? "",
    binaries: row.binaries.join(" "),
    no_tests: row.no_tests,
    rust_min_stack: String(row.rust_min_stack),
    partition: row.partition ?? "",
  }));
  if (include.length === 0) include.push({ name: "none", packages: "" });
  return JSON.stringify({ include });
}

// One line naming what a pull-request plan left to the push, for the gate's
// notice; empty when nothing was left.
function deferredSummary(deferred) {
  if (!deferred) return "";
  const parts = [];
  if (deferred.closure_test_rows > 0) parts.push(`${deferred.closure_test_rows} closure-tests rows`);
  if (deferred.closure_check) parts.push("the closure check");
  if (deferred.feature_check_jobs > 0) parts.push(`${deferred.feature_check_jobs} feature-combination jobs`);
  if (deferred.integration_suites.length > 0) parts.push(`integration suites ${deferred.integration_suites.join(", ")}`);
  if (deferred.reader_rows.length > 0) parts.push(`reader rows ${deferred.reader_rows.join(", ")}`);
  if (deferred.unit_feature_suites.length > 0) parts.push(`feature suites ${deferred.unit_feature_suites.join(", ")}`);
  if (deferred.clippy_packages.length > 0) {
    parts.push(`the Clippy of ${deferred.clippy_packages.join(", ")} (${deferred.clippy_packages_reason})`);
  }
  if (deferred.clippy_test_targets.length > 0) parts.push(`the test targets' Clippy of ${deferred.clippy_test_targets.join(", ")}`);
  if (deferred.governed_jsonl) parts.push("governed JSONL");
  if (deferred.mcp_confinement_positive) parts.push("MCP confinement positive");
  if (deferred.example_web_wasm) parts.push("the web wasm build and browser suites");
  if (deferred.rustdoc) parts.push("the workspace rustdoc");
  if (deferred.downstream_type_check?.length > 0) {
    parts.push(`the downstream type-check of ${deferred.downstream_type_check.join(", ")} (${MOB_CHAIN_INVALIDATED})`);
  }
  return parts.join("; ");
}

function githubOutput(result) {
  const lines = [];
  const scalar = (key, value) => lines.push(`${key}=${value}`);
  scalar("event", result.event);
  scalar("rust_changed", String(result.rust_changed));
  scalar("mode", result.mode);
  scalar("reason", result.reason.replaceAll("\n", " "));
  for (const key of ["sdk", "decorators", "posters"]) {
    scalar("warn_" + key, String(result.pr_warnings?.[key] ?? false));
  }
  scalar("generated_contract", String(result.generated_contract));
  scalar("machine_authority", String(result.machine_authority));
  scalar("machine_posters", String(result.machine_posters));
  scalar("governance_gates", String(result.governance_gates));
  scalar("wasm", String(result.wasm));
  scalar("sdk_host", String(result.sdk_host));
  scalar("bazel_graph", String(result.bazel_graph));
  scalar("examples_browser", String(result.examples_browser));
  scalar("example_web", String(result.example_web));
  scalar("example_web_wasm", String(result.example_web_wasm));
  scalar("docs_only", String(result.docs_only));
  const projection = result.release_projection;
  scalar("release_projection", String(projection !== null));
  scalar("release_projection_versions", projection ? `${projection.from_version} -> ${projection.to_version}` : "");
  scalar("release_evidence_commit", projection?.base_commit ?? "");
  scalar("release_evidence_run_id", projection?.evidence.workflow_run_id ?? "");
  scalar("release_evidence_run_attempt", projection?.evidence.workflow_run_attempt ?? "");
  scalar("package_count", String(result.packages.length));
  scalar("closure_count", String(result.closure.length));
  scalar("closure_flags", result.closure_flags);
  scalar("closure_check", String(result.closure_check));
  // One closure-check job per product's part; a placeholder keeps fromJSON
  // well-formed for a plan without a closure, whose job `if:` skips it.
  const closureCheckRows = result.closure_check_rows ?? [];
  scalar("closure_check_count", String(closureCheckRows.length));
  scalar(
    "closure_check_matrix",
    JSON.stringify({
      include: closureCheckRows.length > 0
        ? closureCheckRows.map((row) => ({
            name: row.name,
            product: row.product,
            packages: row.package_flags,
            targets: row.targets,
            features: row.features,
          }))
        : [{ name: "none", product: "none", packages: "" }],
    }),
  );
  scalar("rustdoc", String(result.rustdoc));
  // The rustdoc job's matrix: one entry per row and leg. A placeholder keeps
  // fromJSON well-formed for a plan without rustdoc, whose job `if:` skips
  // it.
  const rustdocLegs = (result.rustdoc_rows ?? []).flatMap(({ features, ...row }) =>
    features.map((leg) => ({ ...row, features: leg })));
  scalar(
    "rustdoc_matrix",
    JSON.stringify({
      include: rustdocLegs.length > 0
        ? rustdocLegs
        : [{ name: "none", key: "none", product: "none", flags: "", features: "default" }],
    }),
  );
  scalar("core_changed", String(result.core_changed));
  scalar("core_paths_changed", String(result.core_paths_changed));
  scalar("governed_jsonl", String(result.governed_jsonl));
  scalar("mcp_confinement_positive", String(result.mcp_confinement_positive));
  scalar("guard_lane_reasons", JSON.stringify(result.guard_lane_reasons));
  scalar("deferred_to_push", deferredSummary(result.deferred_to_push));
  // Each two-wave lane's first wave keeps the lane's matrix name; its rest
  // is the _rest matrix of the twin job that waits for the stagger job. The
  // counts without a wave are the lane's whole.
  const inWave = (rows, names) => rows.filter((row) => names.includes(row.name));
  const clippyFirst = inWave(result.shards, result.waves.clippy.first);
  const clippyRest = inWave(result.shards, result.waves.clippy.rest);
  scalar("shard_count", String(result.shards.length));
  scalar("shard_first_count", String(clippyFirst.length));
  scalar("shard_rest_count", String(clippyRest.length));
  // A matrix must never be empty when the lanes are conditioned on it; keep a
  // placeholder so `fromJSON` stays well-formed and the consumer job's `if:`
  // decides whether it runs.
  scalar("shard_matrix", matrixOf(clippyFirst));
  scalar("shard_rest_matrix", matrixOf(clippyRest));
  // The feature-gated suites run in the same unit jobs as extra matrix rows.
  const unitLanes = [...result.unit_shards, ...result.unit_feature_shards];
  const mainUnitLanes = [...result.main_unit_shards, ...result.main_feature_unit_shards];
  scalar("unit_shard_count", String(unitLanes.length));
  scalar("unit_shard_matrix", matrixOf(unitLanes));
  scalar("unit_deferred", result.unit_deferred.join(" "));
  scalar("unit_rows_on_main", result.unit_rows_on_main.join(" "));
  scalar("unit_rows_on_main_count", String(result.unit_rows_on_main.length));
  scalar("unit_deferred_count", String(result.unit_deferred.length));
  const mainUnitFirst = inWave(mainUnitLanes, result.waves.main_unit.first);
  const mainUnitRest = inWave(mainUnitLanes, result.waves.main_unit.rest);
  scalar("main_unit_shard_count", String(mainUnitLanes.length));
  scalar("main_unit_first_count", String(mainUnitFirst.length));
  scalar("main_unit_rest_count", String(mainUnitRest.length));
  scalar("main_unit_shard_matrix", matrixOf(mainUnitFirst, { placeholder: false }));
  scalar("main_unit_rest_shard_matrix", matrixOf(mainUnitRest, { placeholder: false }));
  scalar("main_archive_build_count", String(result.main_archive_builds.length));
  scalar("main_archive_build_matrix", archiveMatrixOf(result.main_archive_builds));
  scalar("main_archive_run_count", String(result.main_archive_runs.length));
  scalar("main_archive_run_matrix", archiveMatrixOf(result.main_archive_runs));
  // The integration lane runs the selected suites and the reader rows.
  const integrationRows = integrationJobs(result);
  scalar("integration_count", String(integrationRows.length));
  scalar("reader_not_run", result.reader_not_run.join(" "));
  // The reader rows that keep a split library's whole test binary, each with
  // its reason: the gate prints them.
  scalar("reader_whole_library", result.reader_whole_library.join("; "));
  scalar("integration_matrix", matrixOf(integrationRows));
  scalar("test_scope_count", String(result.test_scope.length));
  scalar("hook_binary_count", String(result.hook_coverage.hook_binaries));
  scalar("hook_retained_count", String(result.hook_coverage.hook_retained));
  scalar("hook_retained_lanes", result.hook_retained_lanes.join(","));
  const closureFirst = inWave(result.closure_test_rows, result.waves.closure_tests.first);
  const closureRest = inWave(result.closure_test_rows, result.waves.closure_tests.rest);
  scalar("closure_test_count", String(result.closure_test_rows.length));
  scalar("closure_test_first_count", String(closureFirst.length));
  scalar("closure_test_rest_count", String(closureRest.length));
  scalar("closure_test_matrix", closureMatrixOf(closureFirst));
  scalar("closure_test_rest_matrix", closureMatrixOf(closureRest));
  const featureMatrixOf = (jobs) =>
    JSON.stringify({
      include: jobs.length > 0
        ? jobs.map((job) => ({ name: job.name, commands: job.commands.join("\n") }))
        : [{ name: "none", commands: "" }],
    });
  const featureFirst = inWave(result.feature_check_jobs, result.waves.feature_check.first);
  const featureRest = inWave(result.feature_check_jobs, result.waves.feature_check.rest);
  scalar("feature_check_count", String(result.feature_check_jobs.length));
  scalar("feature_check_first_count", String(featureFirst.length));
  scalar("feature_check_rest_count", String(featureRest.length));
  scalar("feature_check_matrix", featureMatrixOf(featureFirst));
  scalar("feature_check_rest_matrix", featureMatrixOf(featureRest));
  // Products (ci/products.json): the published-floor checks, one row per
  // product, and the products' non-Rust lanes.
  const productSection = result.products ?? { changed: [], floor_checks: [], lanes: [], downstream: [] };
  scalar("products_changed", productSection.changed.join(" "));
  scalar("floor_check_count", String(productSection.floor_checks.length));
  scalar(
    "floor_check_matrix",
    JSON.stringify({
      include: productSection.floor_checks.length > 0
        ? productSection.floor_checks.map((product) => ({ product }))
        : [{ product: "none" }],
    }),
  );
  scalar("downstream_products", productSection.downstream.map((row) => row.product).join(" "));
  scalar("connect_checks", String(productSection.lanes.includes("connect_checks")));
  // Every planned row's product per lane, for the gate's product evidence.
  scalar("row_products", JSON.stringify(result.row_products ?? {}));
  return `${lines.join("\n")}\n`;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.workspacePlanRequested) {
    // For the change classification: exit 0 when the head commit (or a
    // merged branch head) carries `CI-Plan: workspace`, so it skips the
    // evidence finder and its wait.
    const requestedBy = workspacePlanRequested(args.head);
    process.stdout.write(requestedBy ? `CI-Plan: workspace on ${requestedBy}\n` : "");
    process.exit(requestedBy ? 0 : 1);
  }
  if (args.changedPathsOnly) {
    // The path collection alone, without Cargo metadata, for the actual-commit
    // controls in scripts/test-release-projection-pre-push.sh.
    const { paths, removed = [], reason } = collectChangedPaths(args);
    process.stdout.write(`${JSON.stringify({ diff: reason, changed_paths: paths, removed_paths: removed })}\n`);
    return;
  }
  const result = plan(args);
  if (args.format === "github") {
    process.stdout.write(githubOutput(result));
  } else {
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  }
  process.stderr.write(
    `ci-cargo-lanes: event=${result.event} mode=${result.mode} release_projection=${result.release_projection !== null} packages=${result.packages.length} closure=${result.closure.length} clippy_shards=${result.shards.length} unit_shards=${result.unit_shards.length} feature_suites=${result.unit_feature_shards.length}/${result.main_feature_unit_shards.length} unit_deferred=${result.unit_deferred.length} unit_rows_on_main=${result.unit_rows_on_main.length} integration=${result.integration_suites.length} reader_rows=${result.reader_rows.length} reader_not_run=${result.reader_not_run.length} reader_ignored=[${result.reader_ignored.join("; ")}] reader_whole_library=[${result.reader_whole_library.join("; ")}] feature_check_jobs=${result.feature_check_jobs.length} test_scope=${result.test_scope.length} closure_tests=${result.closure_test_rows.length} first_wave=${Object.values(result.waves).reduce((sum, wave) => sum + wave.first.length, 0)} rest_wave=${Object.values(result.waves).reduce((sum, wave) => sum + wave.rest.length, 0)} hook_binaries=${result.hook_coverage.hook_binaries} hook_retained=${result.hook_coverage.hook_retained} products=[${result.products?.changed.join(",") ?? ""}] floor_checks=[${result.products?.floor_checks.join(",") ?? ""}] downstream=[${result.products?.downstream.map((row) => row.product).join(",") ?? ""}] product_lanes=[${result.products?.lanes.join(",") ?? ""}] deferred_to_push=[${deferredSummary(result.deferred_to_push)}] (${result.reason})\n`,
  );
}

// Run as a script; imported (the self-test reads the lock scoping), nothing
// runs.
if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`ci-cargo-lanes: ${error?.message ?? error}\n`);
    process.exit(1);
  }
}
